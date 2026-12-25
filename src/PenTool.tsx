import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createDrawing, deleteDrawing, moveDrawing, restyleDrawing, type DocumentAnnotations, type Drawing, type DrawingPoint, type DrawingStyle } from './bridge';
import type { DocumentInfo } from './model';
import { clampMove, colorToHex, hexToColor, PEN_DEFAULT_STYLE, PEN_OPACITIES, PEN_PALETTE, PEN_WIDTHS, pointCount, strokeFits, thinStroke, validStyle } from './drawingInput';
import type { PenView } from './PenLayer';
import s from './PenTool.module.css';

type Mutate = (operation: (document: DocumentInfo, currentPage: number) => Promise<DocumentInfo>) => Promise<void>;
type Group = { docId: number; page: number; size: { width: number; height: number }; strokes: DrawingPoint[][]; style: DrawingStyle; refused?: boolean };
export type PenTool = ReturnType<typeof usePenTool>;

const near = (first: number, second: number, tolerance: number) => Math.abs(first - second) <= tolerance;
/** Equal within the native f32 round trip: half an 8-bit colour step, and 1e-4 for width and opacity. */
export const sameStyle = (first: DrawingStyle, second: DrawingStyle) => near(first.width, second.width, 1e-4) && near(first.opacity, second.opacity, 1e-4) && first.color.every((value, index) => near(value, second.color[index], 1 / 510));
// A held drawing's PDF can only close under it when recovery locks it.
const CLOSED = 'The unfinished drawing was not added because the PDF was closed. Draw it again after reopening.';
export const MODIFIER_KEYS = new Set(['Control', 'Meta', 'Alt', 'Shift', 'AltGraph', 'OS']);
const TEXT_EDIT_KEYS = new Set(['a', 'c', 'v', 'x', 'y', 'z']);
const TEXT_FIELD = 'textarea,input:not([type]),input[type=text],input[type=search],input[type=url],input[type=tel],input[type=email],input[type=password],input[type=number]';
export const textField = (target: EventTarget | null) => target instanceof Element && (target.matches(TEXT_FIELD) || (target as HTMLElement).isContentEditable === true);
export const altGraph = (event: KeyboardEvent) => (event.ctrlKey && event.altKey) || event.getModifierState?.('AltGraph') === true;
const widthLabel = (width: number) => `${Number(width.toFixed(2))} pt`;

/**
 * The pen tool's state (P2-7b, Joshua 170). Strokes drawn without leaving the pen are held here and become one
 * drawing (one `create_drawing`, so one undo and one delete) when the group ends: Escape or Finish, leaving the
 * pen, a stroke on another page, a style change, or the next stroke not fitting the native limits. While strokes
 * are held, any click or shortcut outside the pages and the pen options first adds the drawing and is swallowed.
 * Ended groups wait in a queue and are saved one at a time. A refused group stays on screen, without holding back
 * the others, until the next Finish (or other group end) retries it, Undo removes its strokes, or the user agrees to
 * discard it while closing. Dialogs and `data-pen-passthrough` areas are never intercepted. Nothing is sent to a
 * recovery-locked document, and a group whose document has closed is dropped with a message.
 */
export function usePenTool({ doc, busy, annotations, active, setActive, otherToolActive, selecting, mutate, report, lost, locked, openDocuments }: { doc: DocumentInfo | undefined; busy: boolean; annotations: DocumentAnnotations | null; active: boolean; setActive: (active: boolean) => void; otherToolActive: boolean; selecting: boolean; mutate: Mutate; report: (message: string) => void; lost?: (message: string) => void; locked?: ReadonlySet<number>; openDocuments?: DocumentInfo[] }) {
  const [style, setStyleState] = useState<DrawingStyle>(PEN_DEFAULT_STYLE);
  const [pending, setPending] = useState<Group | null>(null);
  const [queue, setQueue] = useState<Group[]>([]);
  const failed = queue.some(group => group.refused);
  const queueRef = useRef<Group[]>([]);
  const sending = useRef<Group | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [stroking, setStroking] = useState(false);
  const pendingRef = useRef<Group | null>(null);
  const latest = useRef({ doc, mutate, report, lost: lost ?? report, style, setActive, openDocuments });
  latest.current = { doc, mutate, report, lost: lost ?? report, style, setActive, openDocuments };
  const supported = annotations?.status === 'supported';
  const drawings = useMemo(() => supported ? annotations?.drawings ?? [] : [], [annotations, supported]);
  const selectedRef = useRef<Drawing | null>(null);
  const selected = selectedId === null ? null : drawings.find(drawing => drawing.id === selectedId) ?? (selectedRef.current?.id === selectedId ? selectedRef.current : null);
  selectedRef.current = selected;

  const hold = (group: Group | null) => { pendingRef.current = group; setPending(group); };
  const keep = (next: Group[]) => { queueRef.current = next; setQueue(next); };
  const commit = useCallback(async (group: Group) => {
    const { doc: current, mutate: run, report: tell, lost: drop, openDocuments: open } = latest.current;
    const page = current?.pages[group.page];
    const done = () => keep(queueRef.current.filter(item => item !== group));
    if (!current || current.id !== group.docId || !page || page.width !== group.size.width || page.height !== group.size.height) { done(); drop(open && !open.some(item => item.id === group.docId) ? CLOSED : 'The unfinished drawing was not added because the document changed.'); return; }
    sending.current = group;
    try {
      await run((document, currentPage) => createDrawing(document.id, document.revision, group.page, group.strokes, group.style, currentPage));
      sending.current = null; done();
    } catch (reason) { sending.current = null; keep(queueRef.current.map(item => item === group ? { ...group, refused: true } : item)); tell(`The drawing was not added. ${String(reason)}`); }
  }, []);
  useEffect(() => {
    if (busy || sending.current) return;
    const next = queueRef.current.find(group => !group.refused && !locked?.has(group.docId));
    if (next) void commit(next);
  }, [queue, busy, locked, commit]);
  useEffect(() => {
    if (!openDocuments) return;
    const gone = (group: Group) => group !== sending.current && !openDocuments.some(item => item.id === group.docId);
    const waiting = !!pendingRef.current && gone(pendingRef.current);
    if (!waiting && !queueRef.current.some(gone)) return;
    if (waiting) hold(null);
    keep(queueRef.current.filter(group => !gone(group)));
    latest.current.lost(CLOSED);
  }, [openDocuments, queue]);
  const flush = useCallback(() => {
    const group = pendingRef.current;
    if (group) hold(null);
    keep([...queueRef.current.map(item => item.refused ? { ...item, refused: false } : item), ...group ? [group] : []]);
  }, []);
  const holds = useCallback((docId?: number) => [pendingRef.current, ...queueRef.current].some(group => !!group && (docId === undefined || group.docId === docId)), []);
  const discard = useCallback((docId?: number) => {
    const other = (group: Group) => docId !== undefined && group.docId !== docId;
    if (pendingRef.current && !other(pendingRef.current)) hold(null);
    keep(queueRef.current.filter(other));
  }, []);
  const undoStroke = useCallback(() => {
    const less = (group: Group) => group.strokes.length > 1 ? { ...group, strokes: group.strokes.slice(0, -1) } : null;
    if (pendingRef.current) { hold(less(pendingRef.current)); return; }
    const newest = queueRef.current.filter(group => group !== sending.current).at(-1);
    if (!newest) return;
    const shorter = less(newest);
    keep(queueRef.current.flatMap(group => group !== newest ? [group] : shorter ? [shorter] : []));
  }, []);
  const onStroke = useCallback((page: number, raw: DrawingPoint[], pageWidth: number, pageHeight: number) => {
    const current = latest.current.doc;
    const size = current?.pages[page];
    if (!current || !size) return;
    const stroke = thinStroke(raw, pageWidth, pageHeight);
    if (!stroke.length) return;
    let group = pendingRef.current;
    if (group && (group.page !== page || group.docId !== current.id || !sameStyle(group.style, latest.current.style) || !strokeFits(group.strokes, stroke))) { flush(); group = null; }
    hold(group ? { ...group, strokes: [...group.strokes, stroke] } : { docId: current.id, page, size: { width: size.width, height: size.height }, strokes: [stroke], style: latest.current.style });
  }, [flush]);
  const setStyle = useCallback((next: DrawingStyle) => {
    if (!validStyle(next)) return;
    flush();
    setStyleState(next);
  }, [flush]);
  const move = useCallback((drawing: Drawing, dx: number, dy: number) => {
    void latest.current.mutate((document, currentPage) => moveDrawing(document.id, document.revision, drawing.id, dx, dy, currentPage)).catch(reason => latest.current.report(`The drawing was not moved. ${String(reason)}`));
  }, []);
  const select = useCallback((drawing: Drawing) => { selectedRef.current = drawing; setSelectedId(drawing.id); }, []);

  useEffect(() => { if (otherToolActive) setActive(false); }, [otherToolActive]);
  useEffect(() => { setActive(false); setSelectedId(null); }, [doc?.id]);
  useEffect(() => { if (!active && pendingRef.current && !busy) flush(); }, [active, busy, flush]);
  const unsaved = pending ?? queue.filter(group => group !== sending.current).at(-1) ?? null;
  const held = unsaved !== null;
  // Saving a copy leaves refused drawings out and says so; a drawing not yet tried still holds it back.
  const onlyRefused = failed && !pending && queue.every(group => group.refused);
  useEffect(() => {
    if (!held || typeof document === 'undefined') return;
    const within = (target: EventTarget | null, selector: string) => !!(target as Element | null)?.closest?.(selector);
    const inside = (target: EventTarget | null) => within(target, '[data-pen-surface]');
    // While a drawing is refused, closing must reach the app so that it can offer to discard the drawing.
    const passes = (target: EventTarget | null) => !!document.querySelector?.('dialog[open]') || within(target, 'dialog,[data-pen-passthrough]') || (failed && within(target, '[data-pen-close]')) || (onlyRefused && within(target, '[data-pen-saves]'));
    const click = (event: MouseEvent) => { if (inside(event.target) || passes(event.target)) return; event.preventDefault(); event.stopPropagation(); flush(); };
    const key = (event: KeyboardEvent) => {
      if (MODIFIER_KEYS.has(event.key) || passes(event.target)) return;
      if (altGraph(event) && (event.key.length === 1 || event.key === 'Dead') && textField(event.target)) return;
      const command = event.ctrlKey || event.metaKey;
      if (failed && command && event.key.toLowerCase() === 'w') return;
      if (onlyRefused && command && event.key.toLowerCase() === 's') return;
      if (command && !event.altKey && TEXT_EDIT_KEYS.has(event.key.toLowerCase()) && textField(event.target)) return;
      if (command && !event.shiftKey && event.key.toLowerCase() === 'z') { event.preventDefault(); event.stopPropagation(); undoStroke(); return; }
      if (event.key === 'Escape' || command || event.altKey || ((event.key === 'Enter' || event.key === ' ') && !inside(event.target))) { event.preventDefault(); event.stopPropagation(); flush(); }
    };
    document.addEventListener('click', click, true);
    document.addEventListener('keydown', key, true);
    return () => { document.removeEventListener('click', click, true); document.removeEventListener('keydown', key, true); };
  }, [held, failed, onlyRefused, flush, undoStroke]);

  const available = active && !!doc && supported;
  const view = useMemo<PenView | undefined>(() => !doc || (!supported && !pending && !queue.length) ? undefined : { active: available && !busy, style, pending: pending ?? queue.at(-1) ?? null, queued: pending ? queue : queue.slice(0, -1), drawings, selectable: selecting && !busy, onStroke, onSelect: select, onMove: move, onStroking: setStroking }, [doc, supported, available, busy, style, pending, queue, drawings, selecting, onStroke, select, move]);
  return {
    active, available, busy, style, setStyle, view, flush, undoStroke, stroking, failed, holds, discard,
    pending: unsaved ? { page: unsaved.page, strokes: unsaved.strokes.length, points: pointCount(unsaved.strokes) } : null,
    reason: !active || !doc || !annotations || supported ? null :`Drawing is unavailable. ${annotations.reason || 'This PDF has annotations or structure this build does not change.'}`,
    selected, select, closeEditor: () => setSelectedId(null),
    restyle: (drawing: Drawing, next: DrawingStyle) => latest.current.mutate((document, currentPage) => restyleDrawing(document.id, document.revision, drawing.id, next, currentPage)),
    moveBy: (drawing: Drawing, dx: number, dy: number) => latest.current.mutate((document, currentPage) => moveDrawing(document.id, document.revision, drawing.id, dx, dy, currentPage)),
    remove: (drawing: Drawing) => latest.current.mutate((document, currentPage) => deleteDrawing(document.id, document.revision, drawing.id, currentPage)),
  };
}

function StyleControls({ style, change, disabled, prefix }: { style: DrawingStyle; change: (style: DrawingStyle) => void; disabled: boolean; prefix: 'Pen' | 'Drawing' }) {
  const hex = colorToHex(style.color);
  const widths = PEN_WIDTHS.includes(style.width) ? PEN_WIDTHS : [...PEN_WIDTHS, style.width].sort((a, b) => a - b);
  const opacities = PEN_OPACITIES.includes(style.opacity) ? PEN_OPACITIES : [...PEN_OPACITIES, style.opacity].sort((a, b) => b - a);
  return <>
    <fieldset className={s.swatches}><legend>{prefix} colour</legend>
      {PEN_PALETTE.map(entry => <button key={entry.hex} type="button" className={s.swatch} style={{ background: entry.hex }} aria-label={entry.name} title={entry.name} aria-pressed={entry.hex === hex} disabled={disabled} onClick={() => change({ ...style, color: hexToColor(entry.hex)! })} />)}
      <label className={s.custom}>Custom <input type="color" aria-label={`Custom ${prefix.toLowerCase()} colour`} value={hex} disabled={disabled} onChange={event => { const color = hexToColor(event.target.value); if (color) change({ ...style, color }); }} /></label>
    </fieldset>
    <label className={s.field}>Width <select aria-label={`${prefix} width`} value={String(style.width)} disabled={disabled} onChange={event => change({ ...style, width: Number(event.target.value) })}>{widths.map(width => <option key={width} value={String(width)}>{widthLabel(width)}</option>)}</select></label>
    <label className={s.field}>Opacity <select aria-label={`${prefix} opacity`} value={String(style.opacity)} disabled={disabled} onChange={event => change({ ...style, opacity: Number(event.target.value) })}>{opacities.map(opacity => <option key={opacity} value={String(opacity)}>{Math.round(opacity * 100)}%</option>)}</select></label>
  </>;
}

/** The pen's options bar, shown while the pen is the active tool. */
export function PenOptions({ pen }: { pen: PenTool }) {
  if (!pen.active && !pen.failed) return null;
  const count = pen.pending?.strokes ?? 0;
  return <div className={s.options} role="toolbar" aria-label="Pen options" data-pen-surface="">
    {pen.reason ? <p role="status">{pen.reason}</p> : <>
      <StyleControls style={pen.style} change={pen.setStyle} disabled={pen.busy} prefix="Pen" />
      <p role="status">{pen.failed && count ? `Not saved yet: ${count} ${count === 1 ? 'stroke' : 'strokes'} on page ${pen.pending!.page + 1}. Finish drawing tries again. Undo removes the last stroke.` : count ? `${count} ${count === 1 ? 'stroke' : 'strokes'} on page ${pen.pending!.page + 1}. Esc or Finish adds them as one drawing.` : 'Draw on a page. Strokes drawn without leaving the pen become one drawing.'}</p>
      <button type="button" className={s.done} disabled={!count || pen.busy} onClick={pen.flush}>Finish drawing</button>
    </>}
  </div>;
}

const NUDGE = 5;

/** Select, move, restyle and delete one of the app's own drawings. */
export function DrawingEditor({ pen, pageSize }: { pen: PenTool; pageSize: (page: number) => { width: number; height: number } | null }) {
  const drawing = pen.selected;
  const dialog = useRef<HTMLDialogElement>(null);
  const [style, setStyle] = useState<DrawingStyle | null>(null);
  const [error, setError] = useState('');
  const [working, setWorking] = useState(false);
  const inFlight = useRef(false);
  const id = drawing?.id ?? null;
  useEffect(() => { if (id) { setStyle(null); setError(''); dialog.current?.showModal?.(); } }, [id]);
  if (!drawing) return null;
  const current = style ?? { color: drawing.color, width: drawing.width, opacity: drawing.opacity };
  const size = pageSize(drawing.page);
  const busy = pen.busy || working;
  const run = async (action: () => Promise<void>, close: boolean) => {
    if (busy || inFlight.current) return;
    inFlight.current = true; setWorking(true); setError('');
    try { await action(); if (close) pen.closeEditor(); }
    catch (reason) { setError(String(reason)); }
    finally { inFlight.current = false; setWorking(false); }
  };
  const nudge = (x: number, y: number) => {
    if (!size) return;
    const [dx, dy] = clampMove(drawing.rect, x * NUDGE / size.width, y * NUDGE / size.height);
    if (dx !== 0 || dy !== 0) void run(() => pen.moveBy(drawing, dx, dy), false);
  };
  const changed = style !== null && !sameStyle(style, { color: drawing.color, width: drawing.width, opacity: drawing.opacity });
  return <dialog ref={dialog} className={s.dialog} aria-labelledby="drawing-title" onCancel={event => { event.preventDefault(); if (!busy) pen.closeEditor(); }}>
    <h2 id="drawing-title">Drawing on page {drawing.page + 1}</h2>
    {!drawing.rect && <p>This drawing is outside the visible page area.</p>}
    <fieldset><legend>Style</legend><StyleControls style={current} change={setStyle} disabled={busy} prefix="Drawing" /></fieldset>
    <fieldset><legend>Move by {NUDGE} pt</legend>
      <button type="button" disabled={busy || !size} onClick={() => nudge(-1, 0)}>Move left</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(1, 0)}>Move right</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(0, -1)}>Move up</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(0, 1)}>Move down</button>
    </fieldset>
    {error && <p role="alert">{error}</p>}
    {working && <p role="status">Updating drawing…</p>}
    <div className={s.actions}><button className={s.delete} disabled={busy} onClick={() => void run(() => pen.remove(drawing), true)}>Delete drawing</button><span /><button disabled={busy} onClick={pen.closeEditor}>Close</button><button className={s.confirm} disabled={busy || !changed} onClick={() => void run(() => pen.restyle(drawing, current), true)}>Apply style</button></div>
  </dialog>;
}
