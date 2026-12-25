import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import type { Drawing, DrawingPoint, DrawingStyle } from './bridge';
import { appendPoint, clampMove, pagePoint } from './drawingInput';
import s from './PenTool.module.css';

export type PenView = {
  active: boolean;
  style: DrawingStyle;
  pending: { page: number; strokes: DrawingPoint[][]; style: DrawingStyle } | null;
  /** Ended drawings that are not saved yet, oldest first. */
  queued?: NonNullable<PenView['pending']>[];
  drawings: Drawing[];
  selectable: boolean;
  onStroke: (page: number, stroke: DrawingPoint[], pageWidth: number, pageHeight: number) => void;
  onSelect: (drawing: Drawing) => void;
  onMove: (drawing: Drawing, dx: number, dy: number) => void;
  /** Whether a stroke or a move drag is under way on a page. */
  onStroking?: (stroking: boolean) => void;
};

const positioned = (rect: { x: number; y: number; width: number; height: number }) => ({ left: `${rect.x * 100}%`, top: `${rect.y * 100}%`, width: `${rect.width * 100}%`, height: `${rect.height * 100}%` });
const colour = (style: DrawingStyle) => `rgb(${style.color.map(value => Math.round(value * 255)).join(' ')})`;
const MAX_PAGE_DRAWING_TARGETS = 512;
const DRAG_THRESHOLD = 3;

function Strokes({ strokes, style, pageWidth, pageHeight }: { strokes: DrawingPoint[][]; style: DrawingStyle; pageWidth: number; pageHeight: number }) {
  return <g stroke={colour(style)} strokeOpacity={style.opacity} strokeWidth={style.width} strokeLinecap="round" strokeLinejoin="round" fill="none">
    {strokes.map((stroke, index) => <polyline key={index} points={(stroke.length === 1 ? [stroke[0], stroke[0]] : stroke).map(([x, y]) => `${x * pageWidth},${y * pageHeight}`).join(' ')} />)}
  </g>;
}

type Live = { pointerId: number; bounds: DOMRect; points: DrawingPoint[] };
type Drag = { drawing: Drawing; pointerId: number; bounds: DOMRect; start: { x: number; y: number }; moved: boolean };

export default function PenLayer({ page, pageWidth, pageHeight, view, imageBounds, layoutKey }: { page: number; pageWidth: number; pageHeight: number; view: PenView; imageBounds: () => DOMRect | null; layoutKey: string }) {
  const live = useRef<Live | null>(null);
  const drag = useRef<Drag | null>(null);
  const dragged = useRef(false);
  const [, setFrame] = useState(0);
  const [offset, setOffset] = useState<{ id: string; dx: number; dy: number } | null>(null);
  const redraw = () => setFrame(value => value + 1);
  const cancel = () => { live.current = null; drag.current = null; setOffset(null); redraw(); };
  useEffect(() => { cancel(); }, [view.active, view.selectable, layoutKey]);
  const stroking = live.current !== null || offset !== null;
  useEffect(() => {
    if (!stroking) return;
    view.onStroking?.(true);
    return () => view.onStroking?.(false);
  }, [stroking]);
  const at = (event: { clientX: number; clientY: number }, bounds: DOMRect) => pagePoint((event.clientX - bounds.left) / bounds.width, (event.clientY - bounds.top) / bounds.height);
  const down = (event: PointerEvent<HTMLDivElement>) => {
    if (!view.active || event.button !== 0 || live.current) return;
    const bounds = imageBounds();
    if (!bounds || bounds.width <= 0 || bounds.height <= 0) return;
    const point = at(event, bounds);
    if (!point) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    live.current = { pointerId: event.pointerId, bounds, points: [point] };
    redraw();
  };
  const refresh = (stroke: Live) => { const bounds = imageBounds(); if (bounds && bounds.width > 0 && bounds.height > 0) stroke.bounds = bounds; };
  const move = (event: PointerEvent<HTMLDivElement>) => {
    const stroke = live.current;
    if (!stroke || stroke.pointerId !== event.pointerId) return;
    refresh(stroke);
    const events = typeof event.nativeEvent?.getCoalescedEvents === 'function' ? event.nativeEvent.getCoalescedEvents() : [];
    let changed = false;
    for (const sample of events.length ? events : [event]) {
      const point = at(sample, stroke.bounds);
      if (point && appendPoint(stroke.points, point, pageWidth, pageHeight)) changed = true;
    }
    if (changed) redraw();
  };
  const up = (event: PointerEvent<HTMLDivElement>) => {
    const stroke = live.current;
    if (!stroke || stroke.pointerId !== event.pointerId) return;
    refresh(stroke);
    const point = at(event, stroke.bounds);
    if (point) appendPoint(stroke.points, point, pageWidth, pageHeight);
    live.current = null; redraw();
    view.onStroke(page, stroke.points, pageWidth, pageHeight);
  };
  const dragDown = (drawing: Drawing) => (event: PointerEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    if (event.button !== 0 || drag.current) return;
    const bounds = imageBounds();
    if (!bounds || bounds.width <= 0 || bounds.height <= 0) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    dragged.current = false;
    drag.current = { drawing, pointerId: event.pointerId, bounds, start: { x: event.clientX, y: event.clientY }, moved: false };
  };
  const delta = (current: Drag, event: { clientX: number; clientY: number }) => clampMove(current.drawing.rect, (event.clientX - current.start.x) / current.bounds.width, (event.clientY - current.start.y) / current.bounds.height);
  const dragMove = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    if (!current.moved && Math.hypot(event.clientX - current.start.x, event.clientY - current.start.y) < DRAG_THRESHOLD) return;
    current.moved = true;
    const [dx, dy] = delta(current, event);
    setOffset({ id: current.drawing.id, dx, dy });
  };
  const dragUp = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    drag.current = null; setOffset(null);
    if (!current.moved) return;
    dragged.current = true;
    event.preventDefault();
    const [dx, dy] = delta(current, event);
    if (dx !== 0 || dy !== 0) view.onMove(current.drawing, dx, dy);
  };
  const click = (drawing: Drawing) => () => { if (dragged.current) { dragged.current = false; return; } view.onSelect(drawing); };
  const nudge = (drawing: Drawing) => (event: KeyboardEvent<HTMLButtonElement>) => {
    const step = event.shiftKey ? 10 : 1;
    const directions: Record<string, [number, number]> = { ArrowLeft: [-step / pageWidth, 0], ArrowRight: [step / pageWidth, 0], ArrowUp: [0, -step / pageHeight], ArrowDown: [0, step / pageHeight] };
    const direction = directions[event.key];
    if (!direction) return;
    event.preventDefault(); event.stopPropagation();
    const [dx, dy] = clampMove(drawing.rect, direction[0], direction[1]);
    if (dx !== 0 || dy !== 0) view.onMove(drawing, dx, dy);
  };
  const unsaved = [...view.queued ?? [], ...view.pending ? [view.pending] : []].filter(group => group.page === page);
  const stroke = live.current;
  const targets = view.selectable && !view.active ? view.drawings.filter(drawing => drawing.page === page && drawing.rect && [drawing.rect.x, drawing.rect.y, drawing.rect.width, drawing.rect.height].every(Number.isFinite) && drawing.rect.width > 0 && drawing.rect.height > 0) : [];
  const tooManyTargets = targets.length > MAX_PAGE_DRAWING_TARGETS;
  return <div className={`${s.layer} ${view.active ? s.drawing : ''}`} data-pen-surface="" data-testid="pen-layer" onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={cancel} onLostPointerCapture={() => { if (live.current) cancel(); }}>
    {(unsaved.length > 0 || stroke) && <svg className={s.ink} viewBox={`0 0 ${pageWidth} ${pageHeight}`} preserveAspectRatio="none" aria-hidden="true">
      {unsaved.map((group, index) => <Strokes key={index} strokes={group.strokes} style={group.style} pageWidth={pageWidth} pageHeight={pageHeight} />)}
      {stroke && <Strokes strokes={[stroke.points]} style={view.style} pageWidth={pageWidth} pageHeight={pageHeight} />}
    </svg>}
    {tooManyTargets ? <p className={s.targetFallback} role="status">Use Comments to edit drawings on this page.</p> : targets.map(drawing => {
      const shift = offset?.id === drawing.id ? offset : null;
      const rect = drawing.rect!;
      return <button key={drawing.id} type="button" className={`${s.target} ${shift ? s.dragging : ''}`} aria-label={`Edit drawing on page ${page + 1}. Arrow keys move it.`} title="Edit drawing (drag to move)" style={positioned(shift ? { ...rect, x: rect.x + shift.dx, y: rect.y + shift.dy } : rect)} onPointerDown={dragDown(drawing)} onPointerMove={dragMove} onPointerUp={dragUp} onPointerCancel={() => { drag.current = null; setOffset(null); }} onClick={click(drawing)} onKeyDown={nudge(drawing)} />;
    })}
  </div>;
}
