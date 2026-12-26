import { useEffect, useRef, useState, type KeyboardEvent, type MutableRefObject, type PointerEvent } from 'react';
import type { AppTextBox, CommentRect, ShapePoint } from './bridge';
import { clampMove, colorToHex, pagePoint } from './drawingInput';
import { onPage } from './shapeInput';
import { canChange, placedBox, TEXT_BOX_LEADING, TEXT_BOX_PADDING, textBoxKey, type OtherTextBox, type TextBoxStyle } from './textBoxInput';
import type { TextBoxSelection, TextDraft } from './TextBoxTool';
import s from './PenTool.module.css';

export type TextBoxView = {
  active: boolean;
  style: TextBoxStyle;
  /** The box being typed, when it is on this document. */
  draft: TextDraft | null;
  sending: boolean;
  boxes: AppTextBox[];
  others: OtherTextBox[];
  selectable: boolean;
  onPlace: (page: number, rect: CommentRect) => void;
  onText: (text: string) => void;
  /** Adds the typed box; a blank one is dropped. */
  onFinish: () => void;
  onSelect: (selection: TextBoxSelection) => void;
  onMove: (selection: TextBoxSelection, dx: number, dy: number) => void;
  onDragging: (dragging: boolean) => void;
  refocus?: MutableRefObject<string | null>;
};

const MAX_PAGE_TEXT_TARGETS = 512;
const DRAG_THRESHOLD = 3;
const firstWords = (text: string) => { const line = text.trim().replace(/\s+/g, ' '); return line.length > 40 ? `${line.slice(0, 40).trimEnd()}\u2026` : line; };

const positioned = (rect: CommentRect) => ({ left: `${rect.x * 100}%`, top: `${rect.y * 100}%`, width: `${rect.width * 100}%`, height: `${rect.height * 100}%` });

type Live = { pointerId: number; bounds: DOMRect; start: ShapePoint; end: ShapePoint };
type Target = { selection: TextBoxSelection; rect: CommentRect; bounds: CommentRect | null; movable: boolean };
type Drag = { target: Target; pointerId: number; bounds: DOMRect; start: { x: number; y: number }; moved: boolean };

function targetsOn(page: number, view: TextBoxView): Target[] {
  const mine = view.boxes.filter(box => box.page === page).flatMap(box => {
    const rect = onPage(box.rect);
    return rect ? [{ selection: { type: 'app' as const, key: textBoxKey(box.id), box }, rect, bounds: box.rect, movable: true }] : [];
  });
  const others = view.others.filter(box => box.page === page && !box.unseen && canChange(box)).flatMap(box => {
    const rect = onPage(box.rect);
    return rect ? [{ selection: { type: 'other' as const, key: box.key, box }, rect, bounds: box.rect, movable: box.move.allowed }] : [];
  });
  return [...others, ...mine];
}

/** The box being typed, on the page at its place. Size, line height and padding are the writer's; the lines it breaks are the browser's until the page is drawn again. */
function DraftEditor({ page, scale, draft, view }: { page: number; scale: number; draft: TextDraft; view: TextBoxView }) {
  const field = useRef<HTMLTextAreaElement>(null);
  useEffect(() => { field.current?.focus({ preventScroll: true }); }, [draft.refusals]);
  return <textarea autoComplete="off" ref={field} className={s.textDraft} data-text-surface="" aria-label={`Text of the new text box on page ${page + 1}`} aria-describedby="text-box-status" aria-invalid={draft.error ? true : undefined} spellCheck value={draft.text} readOnly={view.sending} style={{ ...positioned(draft.rect), fontSize: view.style.size * scale, lineHeight: TEXT_BOX_LEADING, padding: TEXT_BOX_PADDING * scale, color: colorToHex(view.style.textColour) }} onChange={event => view.onText(event.target.value)} onPointerDown={event => event.stopPropagation()} onKeyDown={event => { if (event.key === 'Escape' && !event.nativeEvent?.isComposing) { event.preventDefault(); event.stopPropagation(); view.onFinish(); } }} />;
}

export default function TextBoxLayer({ page, pageWidth, pageHeight, scale, view, imageBounds, layoutKey }: { page: number; pageWidth: number; pageHeight: number; scale: number; view: TextBoxView; imageBounds: () => DOMRect | null; layoutKey: string }) {
  const live = useRef<Live | null>(null);
  const drag = useRef<Drag | null>(null);
  const dragged = useRef(false);
  const [, setFrame] = useState(0);
  const [dragging, setDragging] = useState(false);
  const [offset, setOffset] = useState<{ key: string; dx: number; dy: number } | null>(null);
  const redraw = () => setFrame(value => value + 1);
  const cancel = () => { live.current = null; if (drag.current?.moved) dragged.current = true; drag.current = null; setDragging(false); setOffset(null); redraw(); };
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
  const at = (event: { clientX: number; clientY: number }, bounds: DOMRect) => pagePoint((event.clientX - bounds.left) / bounds.width, (event.clientY - bounds.top) / bounds.height);
  const usable = () => { const bounds = imageBounds(); return bounds && bounds.width > 0 && bounds.height > 0 ? bounds : null; };
  const down = (event: PointerEvent<HTMLDivElement>) => {
    if (!view.active || event.button !== 0 || live.current) return;
    // A press outside a typed box ends it, and places nothing yet.
    if (view.draft?.text.trim()) { event.preventDefault(); view.onFinish(); return; }
    const bounds = usable();
    const point = bounds && at(event, bounds);
    if (!bounds || !point) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    live.current = { pointerId: event.pointerId, bounds, start: point, end: point };
    setDragging(true); redraw();
  };
  const track = (event: PointerEvent<HTMLDivElement>) => {
    const current = live.current;
    if (!current || current.pointerId !== event.pointerId) return null;
    current.bounds = usable() ?? current.bounds;
    current.end = at(event, current.bounds) ?? current.end;
    return current;
  };
  const up = (event: PointerEvent<HTMLDivElement>) => {
    const current = track(event);
    if (!current) return;
    live.current = null; setDragging(false); redraw();
    const rect = placedBox(current.start, current.end, pageWidth, pageHeight);
    if (rect) view.onPlace(page, rect);
  };
  const dragDown = (target: Target) => (event: PointerEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    if (!target.movable || event.button !== 0 || drag.current) return;
    const bounds = usable();
    if (!bounds) return;
    // With only the outline taking presses, the button itself takes no pointer events.
    ((outlineOnly ? event.target : event.currentTarget) as Element).setPointerCapture?.(event.pointerId);
    dragged.current = false;
    drag.current = { target, pointerId: event.pointerId, bounds, start: { x: event.clientX, y: event.clientY }, moved: false };
  };
  const delta = (current: Drag, event: { clientX: number; clientY: number }) => clampMove(current.target.bounds, (event.clientX - current.start.x) / current.bounds.width, (event.clientY - current.start.y) / current.bounds.height);
  const dragMove = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    if (!current.moved && Math.hypot(event.clientX - current.start.x, event.clientY - current.start.y) < DRAG_THRESHOLD) return;
    current.moved = true;
    setDragging(true);
    const [dx, dy] = delta(current, event);
    setOffset({ key: current.target.selection.key, dx, dy });
  };
  const dragUp = (event: PointerEvent<HTMLButtonElement>) => {
    const current = drag.current;
    if (!current || current.pointerId !== event.pointerId) return;
    drag.current = null; setOffset(null); setDragging(false);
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
    if (dx === 0 && dy === 0) return;
    view.onMove(target.selection, dx, dy);
    if (view.refocus) view.refocus.current = target.selection.key;
  };
  const focusAgain = (key: string) => (node: HTMLButtonElement | null) => {
    if (!node || view.refocus?.current !== key) return;
    view.refocus.current = null;
    node.focus({ preventScroll: true });
  };
  const placing = live.current && placedBox(live.current.start, live.current.end, pageWidth, pageHeight);
  const draft = view.draft?.page === page ? view.draft : null;
  const targets = view.selectable && !view.draft?.text.trim() ? targetsOn(page, view) : [];
  // With Comment on, only the outline takes a press, as for shapes, so notes and highlights on a text box stay in reach.
  const outlineOnly = !view.active;
  const tooManyTargets = targets.length > MAX_PAGE_TEXT_TARGETS;
  return <div className={`${s.layer} ${view.active ? s.drawing : ''}`} data-testid="text-box-layer" onPointerDown={down} onPointerMove={event => { if (track(event)) redraw(); }} onPointerUp={up} onPointerCancel={cancel} onLostPointerCapture={() => { if (live.current) cancel(); }}>
    {placing && <div className={s.textPlacing} style={positioned(placing)} aria-hidden="true" />}
    {tooManyTargets ? <p className={s.targetFallback} role="status">Use Comments to edit text boxes on this page.</p> : targets.map(target => {
      const { selection, rect, movable } = target;
      const shift = offset?.key === selection.key ? offset : null;
      const named = selection.type === 'app' ? `: ${firstWords(selection.box.text)}` : '';
      return <button key={selection.key} type="button" className={`${s.target} ${outlineOnly ? s.shapeTarget : s.textTarget} ${movable ? '' : s.fixed} ${shift ? s.dragging : ''}`} aria-label={`Edit text box on page ${page + 1}${named}.${movable ? ' Arrow keys move it.' : ''}`} title={movable ? 'Edit text box (drag to move)' : 'Edit text box'} style={positioned(shift ? { ...rect, x: rect.x + shift.dx, y: rect.y + shift.dy } : rect)} onPointerDown={dragDown(target)} onPointerMove={dragMove} onPointerUp={dragUp} onPointerCancel={cancel} onLostPointerCapture={() => { if (drag.current) cancel(); }} onClick={click(target)} onKeyDown={nudge(target)} ref={focusAgain(selection.key)}>
        {outlineOnly && <svg className={s.hitArea} aria-hidden="true"><rect data-hit="" className={s.hit} x="0" y="0" width="100%" height="100%" /></svg>}
      </button>;
    })}
    {draft && <DraftEditor page={page} scale={scale} draft={draft} view={view} />}
  </div>;
}
