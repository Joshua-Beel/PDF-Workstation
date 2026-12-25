import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import type { AppShape, CommentRect, ShapePoint } from './bridge';
import { clampMove, colorToHex, pagePoint } from './drawingInput';
import { appKey, createInput, KIND_NAMES, moveBounds, type OtherShape, type ShapeStyle, type ShapeTool } from './shapeInput';
import type { ShapeSelection } from './ShapeTool';
import s from './PenTool.module.css';

export type ShapeView = {
  active: boolean;
  tool: ShapeTool;
  style: ShapeStyle;
  shapes: AppShape[];
  others: OtherShape[];
  selectable: boolean;
  onCreate: (page: number, start: ShapePoint, end: ShapePoint, pageWidth: number, pageHeight: number) => void;
  onSelect: (selection: ShapeSelection) => void;
  onMove: (selection: ShapeSelection, dx: number, dy: number) => void;
  onDrawing: (drawing: boolean) => void;
};

const MAX_PAGE_SHAPE_TARGETS = 512;
const DRAG_THRESHOLD = 3;

/** The part of `rect` on the page, or null when none of it is. A thin line keeps its zero size. */
function onPage(rect: CommentRect | null): CommentRect | null {
  if (!rect || ![rect.x, rect.y, rect.width, rect.height].every(Number.isFinite)) return null;
  const x = Math.max(0, rect.x), y = Math.max(0, rect.y);
  const width = Math.min(1, rect.x + rect.width) - x, height = Math.min(1, rect.y + rect.height) - y;
  return width >= 0 && height >= 0 ? { x, y, width, height } : null;
}
const positioned = (rect: CommentRect) => ({ left: `${rect.x * 100}%`, top: `${rect.y * 100}%`, width: `${rect.width * 100}%`, height: `${rect.height * 100}%` });
const paint = (colour: number[]) => colour.length === 3 ? colorToHex(colour) : 'none';

/** The shape being dragged, drawn as the writer draws it: a box's stroke inside the box. */
function Preview({ tool, style, start, end, pageWidth, pageHeight }: { tool: ShapeTool; style: ShapeStyle; start: ShapePoint; end: ShapePoint; pageWidth: number; pageHeight: number }) {
  const input = createInput(tool, start, end, style, pageWidth, pageHeight);
  if (!input) return null;
  const stroke = { stroke: paint(input.stroke), strokeWidth: input.width, opacity: input.opacity };
  if (input.points) {
    const [[x1, y1], [x2, y2]] = input.points.map(([x, y]) => [x * pageWidth, y * pageHeight]);
    const length = Math.hypot(x2 - x1, y2 - y1);
    const ux = (x2 - x1) / length, uy = (y2 - y1) / length, head = Math.max(6, input.width * 4);
    return <g {...stroke} fill="none">
      <line x1={x1} y1={y1} x2={x2} y2={y2} />
      {tool === 'arrow' && <polyline points={`${x2 - ux * head - uy * head / 2},${y2 - uy * head + ux * head / 2} ${x2},${y2} ${x2 - ux * head + uy * head / 2},${y2 - uy * head - ux * head / 2}`} />}
    </g>;
  }
  const rect = input.rect!;
  const inset = input.width / 2;
  const x = rect.x * pageWidth + inset, y = rect.y * pageHeight + inset;
  const width = Math.max(0, rect.width * pageWidth - input.width), height = Math.max(0, rect.height * pageHeight - input.width);
  return input.kind === 'circle'
    ? <ellipse cx={x + width / 2} cy={y + height / 2} rx={width / 2} ry={height / 2} {...stroke} fill={paint(input.interior)} />
    : <rect x={x} y={y} width={width} height={height} {...stroke} fill={paint(input.interior)} />;
}

type Live = { pointerId: number; bounds: DOMRect; start: ShapePoint; end: ShapePoint };
type Target = { selection: ShapeSelection; rect: CommentRect; bounds: CommentRect | null; movable: boolean };
type Drag = { target: Target; pointerId: number; bounds: DOMRect; start: { x: number; y: number }; moved: boolean };

function targetsOn(page: number, view: ShapeView): Target[] {
  const mine = view.shapes.filter(shape => shape.page === page).flatMap(shape => {
    const rect = onPage(shape.rect);
    return rect ? [{ selection: { type: 'app' as const, key: appKey(shape.id), shape }, rect, bounds: moveBounds(shape), movable: true }] : [];
  });
  const others = view.others.filter(shape => shape.page === page).flatMap(shape => {
    const rect = onPage(shape.rect);
    return rect ? [{ selection: { type: 'other' as const, key: shape.key, shape }, rect, bounds: shape.rect, movable: shape.move.allowed }] : [];
  });
  return [...others, ...mine];
}

export default function ShapeLayer({ page, pageWidth, pageHeight, view, imageBounds, layoutKey }: { page: number; pageWidth: number; pageHeight: number; view: ShapeView; imageBounds: () => DOMRect | null; layoutKey: string }) {
  const live = useRef<Live | null>(null);
  const drag = useRef<Drag | null>(null);
  const dragged = useRef(false);
  const [, setFrame] = useState(0);
  const [drawing, setDrawing] = useState(false);
  const [offset, setOffset] = useState<{ key: string; dx: number; dy: number } | null>(null);
  const redraw = () => setFrame(value => value + 1);
  const stop = () => { live.current = null; setDrawing(false); };
  const cancel = () => { stop(); drag.current = null; setOffset(null); redraw(); };
  useEffect(() => { cancel(); }, [view.active, view.tool, layoutKey]);
  useEffect(() => {
    if (!drawing) return;
    view.onDrawing(true);
    const key = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape' && !((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'z')) return;
      event.preventDefault(); event.stopPropagation(); cancel();
    };
    globalThis.document?.addEventListener('keydown', key, true);
    return () => { globalThis.document?.removeEventListener('keydown', key, true); view.onDrawing(false); };
  }, [drawing]);
  const at = (event: { clientX: number; clientY: number }, bounds: DOMRect) => pagePoint((event.clientX - bounds.left) / bounds.width, (event.clientY - bounds.top) / bounds.height);
  const usable = () => { const bounds = imageBounds(); return bounds && bounds.width > 0 && bounds.height > 0 ? bounds : null; };
  const down = (event: PointerEvent<HTMLDivElement>) => {
    if (!view.active || event.button !== 0 || live.current) return;
    const bounds = usable();
    const point = bounds && at(event, bounds);
    if (!bounds || !point) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    live.current = { pointerId: event.pointerId, bounds, start: point, end: point };
    setDrawing(true); redraw();
  };
  const track = (event: PointerEvent<HTMLDivElement>) => {
    const current = live.current;
    if (!current || current.pointerId !== event.pointerId) return null;
    current.bounds = usable() ?? current.bounds;
    current.end = at(event, current.bounds) ?? current.end;
    return current;
  };
  const move = (event: PointerEvent<HTMLDivElement>) => { if (track(event)) redraw(); };
  const up = (event: PointerEvent<HTMLDivElement>) => {
    const current = track(event);
    if (!current) return;
    stop(); redraw();
    view.onCreate(page, current.start, current.end, pageWidth, pageHeight);
  };
  const dragDown = (target: Target) => (event: PointerEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    if (!target.movable || event.button !== 0 || drag.current) return;
    const bounds = usable();
    if (!bounds) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    dragged.current = false;
    drag.current = { target, pointerId: event.pointerId, bounds, start: { x: event.clientX, y: event.clientY }, moved: false };
  };
  const delta = (current: Drag, event: { clientX: number; clientY: number }) => clampMove(current.target.bounds, (event.clientX - current.start.x) / current.bounds.width, (event.clientY - current.start.y) / current.bounds.height);
  const dragMove = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    if (!current.moved && Math.hypot(event.clientX - current.start.x, event.clientY - current.start.y) < DRAG_THRESHOLD) return;
    current.moved = true;
    const [dx, dy] = delta(current, event);
    setOffset({ key: current.target.selection.key, dx, dy });
  };
  const dragUp = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    drag.current = null; setOffset(null);
    if (!current.moved) return;
    dragged.current = true;
    event.preventDefault();
    const [dx, dy] = delta(current, event);
    if (dx !== 0 || dy !== 0) view.onMove(current.target.selection, dx, dy);
  };
  const click = (target: Target) => () => { if (dragged.current) { dragged.current = false; return; } view.onSelect(target.selection); };
  const nudge = (target: Target) => (event: KeyboardEvent<HTMLButtonElement>) => {
    const step = event.shiftKey ? 10 : 1;
    const directions: Record<string, [number, number]> = { ArrowLeft: [-step / pageWidth, 0], ArrowRight: [step / pageWidth, 0], ArrowUp: [0, -step / pageHeight], ArrowDown: [0, step / pageHeight] };
    const direction = directions[event.key];
    if (!direction || !target.movable) return;
    event.preventDefault(); event.stopPropagation();
    const [dx, dy] = clampMove(target.bounds, direction[0], direction[1]);
    if (dx !== 0 || dy !== 0) view.onMove(target.selection, dx, dy);
  };
  const stroke = live.current;
  const targets = view.selectable && !view.active ? targetsOn(page, view) : [];
  const tooManyTargets = targets.length > MAX_PAGE_SHAPE_TARGETS;
  return <div className={`${s.layer} ${view.active ? s.drawing : ''}`} data-testid="shape-layer" onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={cancel} onLostPointerCapture={() => { if (live.current) cancel(); }}>
    {stroke && <svg className={s.ink} viewBox={`0 0 ${pageWidth} ${pageHeight}`} preserveAspectRatio="none" aria-hidden="true">
      <Preview tool={view.tool} style={view.style} start={stroke.start} end={stroke.end} pageWidth={pageWidth} pageHeight={pageHeight} />
    </svg>}
    {tooManyTargets ? <p className={s.targetFallback} role="status">Use Comments to edit shapes on this page.</p> : targets.map(target => {
      const { selection, rect, movable } = target;
      const shift = offset?.key === selection.key ? offset : null;
      const name = KIND_NAMES[selection.shape.kind].toLowerCase();
      return <button key={selection.key} type="button" className={`${s.target} ${s.shapeTarget} ${movable ? '' : s.fixed} ${shift ? s.dragging : ''}`} aria-label={`Edit ${name} on page ${page + 1}.${movable ? ' Arrow keys move it.' : ''}`} title={movable ? `Edit ${name} (drag to move)` : `Edit ${name}`} style={positioned(shift ? { ...rect, x: rect.x + shift.dx, y: rect.y + shift.dy } : rect)} onPointerDown={dragDown(target)} onPointerMove={dragMove} onPointerUp={dragUp} onPointerCancel={() => { drag.current = null; setOffset(null); }} onClick={click(target)} onKeyDown={nudge(target)} />;
    })}
  </div>;
}
