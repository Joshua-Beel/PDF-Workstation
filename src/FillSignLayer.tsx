import { useEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type MutableRefObject, type PointerEvent } from 'react';
import type { CommentRect, PlacedMark, ShapePoint } from './bridge';
import { clampMove, colorToHex, pagePoint } from './drawingInput';
import type { FillDraft } from './FillSignTool';
import { LINE_HEIGHT, markName, type FillStyle } from './fillSignInput';
import { onPage } from './shapeInput';
import s from './PenTool.module.css';

export type FillSignView = {
  active: boolean;
  style: FillStyle;
  /** The text being typed, when it is on this document. */
  draft: FillDraft | null;
  sending: boolean;
  /** A mark the native side has not taken yet. */
  pending: { page: number; rect: CommentRect } | null;
  marks: PlacedMark[];
  selectable: boolean;
  onPlace: (page: number, point: ShapePoint) => void;
  onText: (text: string) => void;
  /** Adds the typed text; blank text is dropped. */
  onFinish: () => void;
  onSelect: (mark: PlacedMark) => void;
  onMove: (mark: PlacedMark, dx: number, dy: number) => void;
  onDelete: (mark: PlacedMark) => void;
  onDragging: (dragging: boolean) => void;
  refocus?: MutableRefObject<string | null>;
};

const MAX_TARGETS = 512;
const DRAG_THRESHOLD = 3;
const firstWords = (text: string) => { const line = text.trim().replace(/\s+/g, ' '); return line.length > 40 ? `${line.slice(0, 40).trimEnd()}\u2026` : line; };
const positioned = (rect: CommentRect) => ({ left: `${rect.x * 100}%`, top: `${rect.y * 100}%`, width: `${rect.width * 100}%`, height: `${rect.height * 100}%` });
type Drag = { mark: PlacedMark; pointerId: number; bounds: DOMRect; start: { x: number; y: number }; moved: boolean };

function DraftLine({ page, scale, draft, view }: { page: number; scale: number; draft: FillDraft; view: FillSignView }) {
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => { field.current?.focus({ preventScroll: true }); }, [draft.refusals]);
  const [x, y] = draft.corner, size = view.style.textSize * scale;
  return <input ref={field} type="text" autoComplete="off" spellCheck={false} className={s.textDraft} data-fill-surface="" aria-label={`${draft.tool === 'date' ? 'Date' : 'Text'} to add on page ${page + 1}`} aria-describedby="fill-status" aria-invalid={draft.error ? true : undefined} maxLength={1000} value={draft.text} readOnly={view.sending} style={{ left: `${x * 100}%`, top: `${y * 100}%`, width: `calc(${Math.max(8, draft.text.length + 2)}ch)`, maxWidth: `${(1 - x) * 100}%`, height: size * LINE_HEIGHT, minWidth: 24, fontSize: size, lineHeight: LINE_HEIGHT, padding: 0, color: colorToHex(view.style.colour) }} onChange={event => view.onText(event.target.value)} onPointerDown={event => event.stopPropagation()} onKeyDown={event => { if ((event.key === 'Escape' || event.key === 'Enter') && !event.nativeEvent?.isComposing) { event.preventDefault(); event.stopPropagation(); view.onFinish(); } }} />;
}

export default function FillSignLayer({ page, pageWidth, pageHeight, scale, view, imageBounds, layoutKey }: { page: number; pageWidth: number; pageHeight: number; scale: number; view: FillSignView; imageBounds: () => DOMRect | null; layoutKey: string }) {
  const drag = useRef<Drag | null>(null);
  const dragged = useRef(false);
  const [dragging, setDragging] = useState(false);
  const [offset, setOffset] = useState<{ id: string; dx: number; dy: number } | null>(null);
  const cancel = () => { if (drag.current?.moved) dragged.current = true; drag.current = null; setDragging(false); setOffset(null); };
  useEffect(() => { cancel(); }, [view.active, view.selectable, layoutKey]);
  useEffect(() => {
    if (!dragging) return;
    view.onDragging(true);
    const key = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape' && !((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'z')) return;
      event.preventDefault(); event.stopPropagation(); cancel();
    };
    globalThis.document?.addEventListener('keydown', key, true);
    return () => { globalThis.document?.removeEventListener('keydown', key, true); view.onDragging(false); };
  }, [dragging]);
  const usable = () => { const bounds = imageBounds(); return bounds && bounds.width > 0 && bounds.height > 0 ? bounds : null; };
  const typed = !!view.draft?.text.trim();
  // Keeps the focus, and a typed line, where they are.
  const down = (event: PointerEvent<HTMLDivElement>) => { if (view.active && event.button === 0) event.preventDefault(); };
  // On the click and not the press: a date is typed text at once, and the click that placed it must not end it.
  const click = (event: MouseEvent<HTMLDivElement>) => {
    if (!view.active || event.target !== event.currentTarget) return;
    if (typed) { view.onFinish(); return; }
    const bounds = usable();
    const point = bounds && pagePoint((event.clientX - bounds.left) / bounds.width, (event.clientY - bounds.top) / bounds.height);
    if (point) view.onPlace(page, point);
  };
  const delta = (current: Drag, event: { clientX: number; clientY: number }) => clampMove(current.mark.rect, (event.clientX - current.start.x) / current.bounds.width, (event.clientY - current.start.y) / current.bounds.height);
  const dragDown = (mark: PlacedMark) => (event: PointerEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    const bounds = usable();
    if (event.button !== 0 || drag.current || !bounds) return;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    dragged.current = false;
    drag.current = { mark, pointerId: event.pointerId, bounds, start: { x: event.clientX, y: event.clientY }, moved: false };
  };
  const dragMove = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    if (!current.moved && Math.hypot(event.clientX - current.start.x, event.clientY - current.start.y) < DRAG_THRESHOLD) return;
    current.moved = true; setDragging(true);
    const [dx, dy] = delta(current, event);
    setOffset({ id: current.mark.id, dx, dy });
  };
  const dragUp = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    drag.current = null; setOffset(null); setDragging(false);
    if (!current.moved) return;
    dragged.current = true;
    event.preventDefault();
    const [dx, dy] = delta(current, event);
    if (dx === 0 && dy === 0) return;
    if (view.refocus) view.refocus.current = current.mark.id;
    view.onMove(current.mark, dx, dy);
  };
  const press = (mark: PlacedMark) => (event: KeyboardEvent<HTMLButtonElement>) => {
    // The click that ends a drag may never come, because the target goes away; Enter afterwards is a new click.
    dragged.current = false;
    if (event.key === 'Delete') { event.preventDefault(); event.stopPropagation(); view.onDelete(mark); return; }
    const step = event.shiftKey ? 10 : 1;
    const directions: Record<string, [number, number]> = { ArrowLeft: [-step / pageWidth, 0], ArrowRight: [step / pageWidth, 0], ArrowUp: [0, -step / pageHeight], ArrowDown: [0, step / pageHeight] };
    const direction = directions[event.key];
    if (!direction) return;
    event.preventDefault(); event.stopPropagation();
    const [dx, dy] = clampMove(mark.rect, direction[0], direction[1]);
    if (dx === 0 && dy === 0) return;
    if (view.refocus) view.refocus.current = mark.id;
    view.onMove(mark, dx, dy);
  };
  const focusAgain = (id: string) => (node: HTMLButtonElement | null) => {
    if (!node || node.disabled || view.refocus?.current !== id) return;
    view.refocus.current = null;
    node.focus({ preventScroll: true });
  };
  const draft = view.draft?.page === page ? view.draft : null;
  const called = (mark: PlacedMark) => mark.text ? `${markName(mark)}: ${firstWords(mark.text)}` : markName(mark);
  // Every target on a page has a name of its own, also two signatures of different kinds or two equal lines of text.
  const targets = view.selectable && !typed ? view.marks.flatMap((mark, index) => { const rect = mark.page === page ? onPage(mark.rect) : null; return rect ? [{ mark, rect, number: view.marks.slice(0, index + 1).filter(item => item.page === page && called(item) === called(mark)).length }] : []; }) : [];
  return <div className={`${s.layer} ${view.active ? s.drawing : ''}`} data-testid="fill-sign-layer" onPointerDown={down} onClick={click}>
    {targets.length > MAX_TARGETS ? <p className={s.targetFallback} role="status">There are too many marks on this page to change them here. Undo removes the last one.</p> : targets.map(({ mark, rect, number }) => {
      const shift = offset?.id === mark.id ? offset : null;
      const name = mark.text && number === 1 ? called(mark) : `${called(mark)} ${number}`;
      return <button key={mark.id} type="button" className={`${s.target} ${s.textTarget} ${shift ? s.dragging : ''}`} aria-label={`${name}, page ${page + 1}. Enter changes it, arrow keys move it, Delete removes it.`} title={`${markName(mark)} (drag to move, click to change)`} style={positioned(shift ? { ...rect, x: rect.x + shift.dx, y: rect.y + shift.dy } : rect)} onPointerDown={dragDown(mark)} onPointerMove={dragMove} onPointerUp={dragUp} onPointerCancel={cancel} onLostPointerCapture={() => { if (drag.current) cancel(); }} onClick={() => { if (dragged.current) { dragged.current = false; return; } view.onSelect(mark); }} onKeyDown={press(mark)} ref={focusAgain(mark.id)} />;
    })}
    {view.pending?.page === page && <div className={s.textPlacing} data-testid="fill-pending" style={positioned(view.pending.rect)} aria-hidden="true" />}
    {draft && <DraftLine page={page} scale={scale} draft={draft} view={view} />}
  </div>;
}
