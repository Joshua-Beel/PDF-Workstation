import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { heldRefusal } from './heldRefusal';
import { deleteMark, documentMarks, forgetSignaturePicture, placeMark, updateMark, type CommentRect, type MarkChange, type MarkInput, type MarkList, type PlacedMark, type ShapePoint } from './bridge';
import type { DocumentInfo } from './model';
import type { FillSignView } from './FillSignLayer';
import { FILL_DEFAULT_STYLE, FILL_TOOLS, keyboardPoint, LINE_HEIGHT, markAt, MARK_SIZES, markName, moved, textCorner, today, type FillStyle, type FillTool, type SignatureSize, type SignatureToPlace } from './fillSignInput';
import { altGraph, MODIFIER_KEYS, textField } from './PenTool';
import { ColourSwatches } from './ShapeStylePanel';
import { SizeSelect } from './TextBoxTool';
import { blankText } from './textBoxInput';
import s from './PenTool.module.css';

type Mutate = (operation: (document: DocumentInfo, currentPage: number) => Promise<DocumentInfo>) => Promise<void>;
/** A line of text being typed on a page. `refusals` counts the tries the native side refused, `error` is the last reason. */
export type FillDraft = { docId: number; page: number; corner: ShapePoint; tool: 'text' | 'date'; text: string; error: string; refusals: number };
export type FillSignState = ReturnType<typeof useFillSignTool>;

/** SM7 A-23: shown wherever a signature is made, placed or changed. */
export const SIGNATURE_LINE = 'This adds a picture of a signature. It does not prove who signed or protect the file from changes.';
export const UNPROTECTED = 'This PDF was unlocked with its owner password. A copy with your additions has no password, and they are not kept for crash recovery.';
const CLOSED = 'The unfinished text was not added because the PDF was closed.';
const APP_KEYS = new Set(['o', 'f', 'p', 'd', 's', 'w', 'tab']);

/**
 * The Fill & Sign tool's state. A click places a tick, cross, dot or signature at once: it is shown as pending, and the
 * app stays busy, until the native side has taken it into the document or refused it with a reason. Text and dates are
 * typed on the page and held here until they end, by the same rules as a text box: Escape, Enter, Add, leaving the tool,
 * or a click or app shortcut elsewhere only adds the text. Nothing here is kept after the app closes.
 */
export function useFillSignTool({ doc, busy, active, setActive, otherToolActive, mutate, report, lost, locked, openDocuments }: { doc: DocumentInfo | undefined; busy: boolean; active: boolean; setActive: (active: boolean) => void; otherToolActive: boolean; mutate: Mutate; report: (message: string) => void; lost: (message: string) => void; locked: ReadonlySet<number>; openDocuments: DocumentInfo[] }) {
  const [tool, setTool] = useState<FillTool>('text');
  const [style, setStyle] = useState<FillStyle>(FILL_DEFAULT_STYLE);
  const [signature, setSignature] = useState<SignatureToPlace | null>(null);
  const [signing, setSigning] = useState(false);
  const [draft, setDraft] = useState<FillDraft | null>(null);
  const [sending, setSending] = useState(false);
  const [pending, setPending] = useState<{ page: number; rect: CommentRect } | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [load, setLoad] = useState<{ list: MarkList | null; error: string; key: string }>({ list: null, error: '', key: '' });
  const draftRef = useRef<FillDraft | null>(null);
  const sendingRef = useRef(false);
  const refocus = useRef<string | null>(null);
  /** The marks before one was added, so that the new one gets the focus once it is listed. */
  const before = useRef<ReadonlySet<string> | null>(null);
  const latest = useRef({ doc, busy, mutate, report, lost, style, locked, tool, signature, marks: [] as PlacedMark[] });

  const key = doc ? `${doc.id}:${doc.revision}` : '';
  useEffect(() => {
    if (!doc || !active) return;
    let disposed = false;
    documentMarks(doc.id, doc.revision, true)
      .then(list => {
        if (disposed || list.documentId !== doc.id || list.revision !== doc.revision) return;
        const added = before.current && list.marks.find(mark => !before.current!.has(mark.id));
        if (added) refocus.current = added.id;
        before.current = null;
        setLoad({ list, error: '', key });
      })
      .catch(reason => { if (!disposed) setLoad({ list: null, error: String(reason), key }); });
    return () => { disposed = true; };
  }, [key, active]);
  const list = load.key === key ? load.list : null;
  const loadError = load.key === key ? load.error : '';
  const supported = !!list && !list.reason;
  const marks = useMemo(() => list?.marks ?? [], [list]);
  latest.current = { doc, busy, mutate, report, lost, style, locked, tool, signature, marks };
  const selectedRef = useRef<PlacedMark | null>(null);
  const selected = selectedId === null ? null : marks.find(mark => mark.id === selectedId) ?? (selectedRef.current?.id === selectedId ? selectedRef.current : null);
  selectedRef.current = selected;

  const hold = (next: FillDraft | null) => { draftRef.current = next; setDraft(next); };
  const typed = (docId?: number) => { const current = draftRef.current; return !!current && !blankText(current.text) && (docId === undefined || current.docId === docId); };
  const holds = useCallback((docId?: number) => typed(docId), []);
  const discard = useCallback((docId?: number) => { if (draftRef.current && (docId === undefined || draftRef.current.docId === docId)) hold(null); }, []);
  const add = (page: number, mark: MarkInput) => latest.current.mutate((document, currentPage) => {
    before.current = new Set(latest.current.marks.map(item => item.id));
    return placeMark(document.id, document.revision, page, mark, currentPage);
  }).catch(reason => { before.current = null; throw reason; });
  const finish = useCallback(async () => {
    const current = draftRef.current;
    const { doc: shown, busy: working, style: chosen, locked: closed } = latest.current;
    if (!current || sendingRef.current) return;
    if (blankText(current.text)) { hold(null); return; }
    if (!shown || shown.id !== current.docId || working || closed.has(current.docId)) return;
    sendingRef.current = true; setSending(true);
    try {
      await add(current.page, { x: current.corner[0], y: current.corner[1], colour: chosen.colour, kind: { text: { text: current.text.trim(), size: chosen.textSize } } });
      hold(null);
    } catch (reason) { if (draftRef.current) hold({ ...draftRef.current, error: heldRefusal('The text was not added.', String(reason)), refusals: current.refusals + 1 }); }
    finally { sendingRef.current = false; setSending(false); }
  }, []);
  const place = useCallback(async (page: number, point: ShapePoint) => {
    const { doc: shown, busy: working, tool: chosen, style: look, signature: sign, report: tell } = latest.current;
    const size = shown?.pages[page];
    if (!shown || !size || working || sendingRef.current || typed()) return;
    setSelectedId(null);
    if (chosen === 'text' || chosen === 'date') {
      const corner = textCorner(point, size, look.textSize);
      if (corner) hold({ docId: shown.id, page, corner, tool: chosen, text: chosen === 'date' ? today() : '', error: '', refusals: 0 });
      return;
    }
    if (chosen === 'signature' && !sign) { setSigning(true); return; }
    const mark = markAt(chosen, point, size, look, sign);
    if (!mark) return;
    const line = look.textSize * LINE_HEIGHT / size.height;
    setPending({ page, rect: { x: mark.x, y: mark.y, width: mark.width ?? .2, height: mark.height ?? line } });
    sendingRef.current = true; setSending(true);
    try { await add(page, mark); }
    catch (reason) { tell(`The ${chosen} was not added. ${String(reason)}`); }
    finally { sendingRef.current = false; setSending(false); setPending(null); }
  }, []);
  const write = useCallback((text: string) => { if (draftRef.current && !sendingRef.current) hold({ ...draftRef.current, text, error: '' }); }, []);
  const select = useCallback((mark: PlacedMark) => { if (typed()) return; hold(null); selectedRef.current = mark; setSelectedId(mark.id); }, []);
  const change = (mark: PlacedMark, next: MarkChange) => latest.current.mutate((document, currentPage) => updateMark(document.id, document.revision, mark.id, next, currentPage));
  const shift = (mark: PlacedMark, dx: number, dy: number) => { const next = moved(mark, dx, dy); return next ? change(mark, next) : Promise.reject(new Error('It is outside the visible page area.')); };
  const remove = (mark: PlacedMark) => latest.current.mutate((document, currentPage) => deleteMark(document.id, document.revision, mark.id, currentPage));
  const move = useCallback((mark: PlacedMark, dx: number, dy: number) => { void shift(mark, dx, dy).catch(reason => latest.current.report(`${markName(mark)} was not moved. ${String(reason)}`)); }, []);
  const erase = useCallback((mark: PlacedMark) => { void remove(mark).catch(reason => latest.current.report(`${markName(mark)} was not deleted. ${String(reason)}`)); }, []);

  const here = !!draft && draft.docId === doc?.id;
  const held = here && !blankText(draft.text);
  const refused = held && !!draft.error;
  useEffect(() => { if (otherToolActive) setActive(false); }, [otherToolActive]);
  useEffect(() => { setActive(false); setSelectedId(null); setDragging(false); refocus.current = null; before.current = null; }, [doc?.id]);
  useEffect(() => { if (!active) { refocus.current = null; setSigning(false); } }, [active]);
  useEffect(() => { if (!active && !busy && draftRef.current && !draftRef.current.error) void finish(); }, [active, busy, finish]);
  useEffect(() => {
    if (!draftRef.current || sendingRef.current || openDocuments.some(item => item.id === draftRef.current!.docId)) return;
    const wasTyped = typed();
    hold(null);
    if (wasTyped) latest.current.lost(CLOSED);
  }, [openDocuments, draft, sending]);
  useEffect(() => {
    if (!held || typeof document === 'undefined') return;
    const within = (target: EventTarget | null, selector: string) => !!(target as Element | null)?.closest?.(selector);
    const inside = (target: EventTarget | null) => within(target, '[data-fill-surface]');
    const passes = (target: EventTarget | null) => !!document.querySelector?.('dialog[open]') || within(target, 'dialog,[data-pen-passthrough]') || (refused && within(target, '[data-pen-close]'));
    const end = (event: Event) => { event.preventDefault(); event.stopPropagation(); void finish(); };
    const click = (event: MouseEvent) => { if (!inside(event.target) && !passes(event.target)) end(event); };
    const press = (event: KeyboardEvent) => {
      if (MODIFIER_KEYS.has(event.key) || event.isComposing || passes(event.target)) return;
      if (event.key === 'Escape') { end(event); return; }
      const command = event.ctrlKey || event.metaKey;
      if (refused && command && event.key.toLowerCase() === 'w') return;
      if (textField(event.target) && inside(event.target)) {
        if (!altGraph(event) && command && APP_KEYS.has(event.key.toLowerCase())) end(event);
        return;
      }
      if (command || (event.key !== 'Tab' && !inside(event.target))) end(event);
    };
    document.addEventListener('click', click, true);
    document.addEventListener('keydown', press, true);
    return () => { document.removeEventListener('click', click, true); document.removeEventListener('keydown', press, true); };
  }, [held, refused, finish]);
  // The picture's preview is a copy in this window's memory; it goes when another signature takes its place.
  const url = signature?.kind === 'picture' ? signature.url : null;
  useEffect(() => url ? () => URL.revokeObjectURL(url) : undefined, [url]);

  const available = active && !!doc && supported;
  const view = useMemo<FillSignView | undefined>(() => !doc || (!available && !here) ? undefined : { active: available && !busy, style, draft: here ? draft : null, sending, pending, marks, selectable: available && !busy, onPlace: (page, point) => void place(page, point), onText: write, onFinish: () => void finish(), onSelect: select, onMove: move, onDelete: erase, onDragging: setDragging, refocus }, [doc, available, here, busy, style, draft, sending, pending, marks, place, write, finish, select, move, erase]);
  return {
    active, busy: busy || !supported, tool, setTool, style, setStyle, view, dragging, selected, finish, discard, holds, sending, signature, signing, setSigning,
    draft: here ? draft : null,
    unsaved: !draft || blankText(draft.text) ? null : draft.error ? 'refused' as const : 'held' as const,
    unsavedIn: draft && !blankText(draft.text) ? draft.docId : null,
    unprotected: active && !!list?.unprotected,
    waiting: !active || !doc || list ? null : loadError ? `Fill & Sign is unavailable. ${loadError}` : 'Checking this PDF\u2026',
    reason: active && list?.reason ? `Fill & Sign is unavailable. ${list.reason}` : null,
    /** Places the chosen kind halfway down `page`, for the keyboard. */
    placeOn: (page: number) => { const size = doc?.pages[page]; if (size) void place(page, keyboardPoint(tool, size, style, signature)); },
    sign: (next: SignatureToPlace) => { setSignature(next); setSigning(false); if (next.kind !== 'picture') void forgetSignaturePicture().catch(() => {}); },
    /** `replaced` says that a picture chosen in the dialog took the place of the one held natively. */
    cancelSigning: (replaced: boolean) => { setSigning(false); if (!replaced) return; setSignature(current => current?.kind === 'picture' ? null : current); void forgetSignaturePicture().catch(() => {}); },
    forget: () => { setSignature(null); void forgetSignaturePicture().catch(() => {}); },
    closeEditor: () => setSelectedId(null),
    move: shift, change, remove,
  };
}

const HINTS: Record<FillTool, string> = {
  text: 'Click a page where the text starts, then type.', date: 'Click a page where the date starts. You can change it before it is added.',
  tick: 'Click a page to place a tick.', cross: 'Click a page to place a cross.', dot: 'Click a page to place a dot.', signature: 'Click a page to place the signature.',
};

/** The options bar, shown while the tool is active or typed text waits. */
export function FillSignOptions({ fill, page, discard }: { fill: FillSignState; page: number; discard: () => void }) {
  const { draft, tool, style, setStyle, signature } = fill;
  if (!fill.active && !draft) return null;
  const busy = fill.busy || fill.sending;
  const typing = tool === 'text' || tool === 'date' || !!draft;
  const status = fill.sending ? 'Adding\u2026' : draft ? `Type the ${draft.tool} for page ${draft.page + 1}. Enter, Esc or Add adds it.` : fill.waiting ?? (tool === 'signature' && !signature ? 'Create a signature first.' : `${HINTS[tool]} Click something you added to change it.`);
  return <div className={s.options} role="toolbar" aria-label="Fill and sign options" data-fill-surface="">
    {fill.reason && !draft ? <p role="status">{fill.reason}</p> : <>
      {!draft && <div role="group" aria-label="What to add">{FILL_TOOLS.map(entry => <button key={entry.tool} type="button" className={`${s.done} ${entry.tool === tool ? s.chosen : ''}`} aria-pressed={entry.tool === tool} disabled={busy} onClick={() => fill.setTool(entry.tool)}>{entry.name}</button>)}</div>}
      {typing ? <SizeSelect label="Text size" value={style.textSize} disabled={busy} change={textSize => setStyle({ ...style, textSize })} />
        : tool === 'signature' ? <label className={s.field}>Size <select aria-label="Signature size" value={style.signatureSize} disabled={busy} onChange={event => setStyle({ ...style, signatureSize: event.target.value as SignatureSize })}><option value="small">Small</option><option value="medium">Medium</option><option value="large">Large</option></select></label>
          : <label className={s.field}>Size <select aria-label="Mark size" value={String(style.markSize)} disabled={busy} onChange={event => setStyle({ ...style, markSize: Number(event.target.value) })}>{MARK_SIZES.map(size => <option key={size} value={String(size)}>{size} pt</option>)}</select></label>}
      {!(tool === 'signature' && !draft && signature?.kind === 'picture') && <ColourSwatches legend="Colour" custom="Custom colour" value={style.colour} disabled={busy} change={colour => setStyle({ ...style, colour })} />}
      {tool === 'signature' && !draft && <>
        <button type="button" className={s.done} disabled={busy} onClick={() => fill.setSigning(true)}>{signature ? 'Change signature\u2026' : 'Create signature\u2026'}</button>
        {signature && <button type="button" className={s.done} disabled={busy} onClick={fill.forget}>Remove signature</button>}
      </>}
      {draft ? <>
        <button type="button" className={s.done} disabled={busy || blankText(draft.text)} onClick={() => void fill.finish()}>Add {draft.tool}</button>
        <button type="button" className={s.done} disabled={fill.sending} onClick={discard}>Discard</button>
      </> : <button type="button" className={s.done} disabled={busy || tool === 'signature' && !signature} onClick={() => fill.placeOn(page)}>Place on page {page + 1}</button>}
      {draft?.error ? <p id="fill-status" role="alert">{draft.error}</p> : <p id="fill-status" role="status">{status}</p>}
      {tool === 'signature' && !draft && <p>{SIGNATURE_LINE}</p>}
      {fill.unprotected && <p>{UNPROTECTED}</p>}
    </>}
  </div>;
}
