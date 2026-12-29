import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { heldRefusal } from './heldRefusal';
import { createTextBox, deleteTextBox, editOtherTextBox, moveOtherTextBox, otherTextBox, updateTextBox, type AppTextBox, type CommentRect, type DocumentAnnotations, type TextBoxEditInput, type TextBoxInput } from './bridge';
import type { DocumentInfo } from './model';
import { altGraph, MODIFIER_KEYS, textField } from './PenTool';
import { ColourSwatches } from './ShapeStylePanel';
import { blankText, otherTextBoxOf, placedBox, TEXT_BOX_DEFAULT_BOX, TEXT_BOX_DEFAULT_STYLE, TEXT_BOX_SIZES, textBoxKey, textBoxUpdate, type OtherTextBox, type TextBoxStyle } from './textBoxInput';
import type { TextBoxView } from './TextBoxLayer';
import s from './PenTool.module.css';

type Mutate = (operation: (document: DocumentInfo, currentPage: number) => Promise<DocumentInfo>) => Promise<void>;
export type TextBoxSelection = { type: 'app'; key: string; box: AppTextBox } | { type: 'other'; key: string; box: OtherTextBox };
/** A new box being typed. `refusals` counts the tries the native side refused, `error` is the last reason. */
export type TextDraft = { docId: number; page: number; rect: CommentRect; text: string; error: string; refusals: number };
export type TextBoxToolState = ReturnType<typeof useTextBoxTool>;

export const TEXT_CUT = 'Some of this text does not fit in the box and is cut off. Shorten the text or choose a smaller size.';
export const TEXT_CUT_OTHER = 'Some of this text does not fit in the box and is cut off. Shorten the text.';
const CLOSED = 'The unfinished text box was not added because the PDF was closed.';
// The app's own Ctrl shortcuts; every other one (word moves, copy, undo) belongs to the text field.
const APP_KEYS = new Set(['o', 'f', 'p', 'd', 's', 'w', 'tab']);

/**
 * The text box tool's state (P2-8, SM7 W20). A press or drag places a box and the text is typed on the page. The
 * typed box is held here until it ends: Escape, Add text box, leaving the tool, or any click or app shortcut outside
 * the box and its options, which only adds the box and is swallowed. So saving, closing, OCR, and changing the tab
 * or page always act on a document that has the text. A refused box stays on screen with the reason. A box of another
 * document is kept until that document is shown again; closing the window or its tab asks first. A blank box is
 * dropped. The app's own boxes, saved ones included, can be edited, moved and deleted; other apps' boxes as far as the
 * list offers it.
 */
export function useTextBoxTool({ doc, busy, annotations, active, setActive, otherToolActive, selecting, loadError = '', mutate, report, notify, lost, locked, openDocuments }: { doc: DocumentInfo | undefined; busy: boolean; annotations: DocumentAnnotations | null; active: boolean; setActive: (active: boolean) => void; otherToolActive: boolean; selecting: boolean; loadError?: string; mutate: Mutate; report: (message: string) => void; notify: (message: string) => void; lost: (message: string) => void; locked: ReadonlySet<number>; openDocuments: DocumentInfo[] }) {
  const [style, setStyle] = useState<TextBoxStyle>(TEXT_BOX_DEFAULT_STYLE);
  const [draft, setDraft] = useState<TextDraft | null>(null);
  const [sending, setSending] = useState(false);
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const draftRef = useRef<TextDraft | null>(null);
  const sendingRef = useRef(false);
  const refocus = useRef<string | null>(null);
  const latest = useRef({ doc, busy, mutate, report, notify, lost, style, locked });
  latest.current = { doc, busy, mutate, report, notify, lost, style, locked };
  const supported = annotations?.status === 'supported';
  const own = useMemo(() => supported ? annotations?.textBoxes ?? [] : [], [annotations, supported]);
  const others = useMemo(() => supported ? (annotations?.viewOnly ?? []).map(otherTextBoxOf).filter((box): box is OtherTextBox => box !== null) : [], [annotations, supported]);
  const find = (key: string): TextBoxSelection | null => {
    const mine = own.find(box => textBoxKey(box.id) === key);
    if (mine) return { type: 'app', key, box: mine };
    const other = others.find(box => box.key === key);
    return other ? { type: 'other', key, box: other } : null;
  };
  const selectedRef = useRef<TextBoxSelection | null>(null);
  const selected = selectedKey === null ? null : find(selectedKey) ?? (selectedRef.current?.key === selectedKey ? selectedRef.current : null);
  selectedRef.current = selected;

  const hold = (next: TextDraft | null) => { draftRef.current = next; setDraft(next); };
  const typed = (docId?: number) => { const current = draftRef.current; return !!current && !blankText(current.text) && (docId === undefined || current.docId === docId); };
  const holds = useCallback((docId?: number) => typed(docId), []);
  const discard = useCallback((docId?: number) => { if (draftRef.current && (docId === undefined || draftRef.current.docId === docId)) hold(null); }, []);
  const finish = useCallback(async () => {
    const current = draftRef.current;
    const { doc: shown, busy: working, mutate: run, notify: tell, style: chosen, locked: closed } = latest.current;
    if (!current || sendingRef.current) return;
    if (blankText(current.text)) { hold(null); return; }
    if (!shown || shown.id !== current.docId) return;
    if (working || closed.has(current.docId)) return;
    sendingRef.current = true; setSending(true);
    let cut = false;
    try {
      await run(async (document, currentPage) => {
        const info = await createTextBox(document.id, document.revision, current.page, { rect: current.rect, text: current.text, size: chosen.size, textColour: chosen.textColour }, currentPage);
        cut = info.text_overflow === true;
        return info;
      });
      hold(null);
      if (cut) tell(TEXT_CUT);
    } catch (reason) { if (draftRef.current) hold({ ...draftRef.current, error: heldRefusal('The text box was not added.', String(reason)), refusals: current.refusals + 1 }); }
    finally { sendingRef.current = false; setSending(false); }
  }, []);
  const place = useCallback((page: number, rect: CommentRect) => {
    const shown = latest.current.doc;
    if (!shown || typed()) return;
    setSelectedKey(null);
    hold({ docId: shown.id, page, rect, text: '', error: '', refusals: 0 });
  }, []);
  const write = useCallback((text: string) => { if (draftRef.current && !sendingRef.current) hold({ ...draftRef.current, text, error: '' }); }, []);
  const select = useCallback((selection: TextBoxSelection) => { if (typed()) return; hold(null); selectedRef.current = selection; setSelectedKey(selection.key); }, []);
  const shift = (selection: TextBoxSelection, dx: number, dy: number) => latest.current.mutate((document, currentPage) => {
    if (selection.type === 'other') return moveOtherTextBox(document.id, document.revision, selection.box.page, selection.box.object, dx, dy, currentPage);
    const input = textBoxUpdate(selection.box, { dx, dy });
    return input ? updateTextBox(document.id, document.revision, selection.box.id, input, currentPage) : Promise.reject(new Error('This text box cannot be read on this page.'));
  });
  const move = useCallback((selection: TextBoxSelection, dx: number, dy: number) => { void shift(selection, dx, dy).catch(reason => latest.current.report(`The text box was not moved. ${String(reason)}`)); }, []);
  /** Runs a text or colour change; the result says whether the text is cut. */
  const changed = async (operation: (document: DocumentInfo, currentPage: number) => Promise<DocumentInfo>) => {
    let cut = false;
    await latest.current.mutate(async (document, currentPage) => { const info = await operation(document, currentPage); cut = info.text_overflow === true; return info; });
    return cut;
  };

  const here = !!draft && draft.docId === doc?.id;
  const held = here && !blankText(draft.text);
  const refused = held && !!draft.error;
  useEffect(() => { if (otherToolActive) setActive(false); }, [otherToolActive]);
  useEffect(() => { setActive(false); setSelectedKey(null); setDragging(false); refocus.current = null; }, [doc?.id]);
  useEffect(() => { if (!selecting && !active) refocus.current = null; }, [selecting, active]);
  // Leaving the tool ends the typed box. A refused one waits for the next try.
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
    const inside = (target: EventTarget | null) => within(target, '[data-text-surface]');
    // While the box is refused, closing must reach the app so that it can offer to discard the text.
    const passes = (target: EventTarget | null) => !!document.querySelector?.('dialog[open]') || within(target, 'dialog,[data-pen-passthrough]') || (refused && within(target, '[data-pen-close]'));
    const end = (event: Event) => { event.preventDefault(); event.stopPropagation(); void finish(); };
    const click = (event: MouseEvent) => { if (!inside(event.target) && !passes(event.target)) end(event); };
    const key = (event: KeyboardEvent) => {
      if (MODIFIER_KEYS.has(event.key) || event.isComposing || passes(event.target)) return;
      if (event.key === 'Escape') { end(event); return; }
      const command = event.ctrlKey || event.metaKey;
      if (textField(event.target) && inside(event.target)) {
        if (altGraph(event) || !command) return;
        if (refused && event.key.toLowerCase() === 'w') return;
        if (APP_KEYS.has(event.key.toLowerCase())) end(event);
        return;
      }
      if (refused && command && event.key.toLowerCase() === 'w') return;
      if (command || (event.key !== 'Tab' && !inside(event.target))) end(event);
    };
    document.addEventListener('click', click, true);
    document.addEventListener('keydown', key, true);
    return () => { document.removeEventListener('click', click, true); document.removeEventListener('keydown', key, true); };
  }, [held, refused, finish]);

  const available = active && !!doc && supported;
  const view = useMemo<TextBoxView | undefined>(() => !doc || (!supported && !here) ? undefined : { active: available && !busy, style, draft: here ? draft : null, sending, boxes: own, others, selectable: (selecting || active) && !busy, onPlace: place, onText: write, onFinish: () => void finish(), onSelect: select, onMove: move, onDragging: setDragging, refocus }, [doc, supported, here, available, busy, style, draft, sending, own, others, selecting, active, place, write, finish, select, move]);
  return {
    active, available, busy: busy || !supported, style, setStyle, view, dragging, selected, finish, discard, holds, sending,
    draft: here ? draft : null,
    unsaved: !draft || blankText(draft.text) ? null : draft.error ? 'refused' as const : 'held' as const,
    unsavedIn: draft && !blankText(draft.text) ? draft.docId : null,
    waiting: !active || !doc || annotations ? null : loadError ? `Text boxes are unavailable. ${loadError}` : 'Loading this page\u2019s annotations\u2026',
    reason: !active || !doc || !annotations || supported ? null : `Text boxes are unavailable. ${annotations.reason || 'This PDF has annotations or structure this build does not change.'}`,
    /** Places a usual-sized box in the middle of `page`, for the keyboard. */
    placeOn: (page: number) => {
      const size = latest.current.doc?.pages[page];
      if (!size) return;
      const x = Math.max(0, .5 - TEXT_BOX_DEFAULT_BOX.width / size.width / 2), y = Math.max(0, .5 - TEXT_BOX_DEFAULT_BOX.height / size.height / 2);
      const rect = placedBox([x, y], [x, y], size.width, size.height);
      if (rect) place(page, rect);
    },
    selectKey: (key: string) => { const found = find(key); if (found) select(found); },
    closeEditor: () => setSelectedKey(null),
    /** Whether a text box moved with the keyboard still has to take focus back. */
    refocusing: () => refocus.current !== null,
    move: shift,
    values: (box: OtherTextBox) => doc ? otherTextBox(doc.id, doc.revision, box.page, box.object) : Promise.reject(new Error('The document is closed.')),
    revision: doc?.revision,
    update: (box: AppTextBox, input: TextBoxInput) => changed((document, currentPage) => updateTextBox(document.id, document.revision, box.id, input, currentPage)),
    editOther: (box: OtherTextBox, change: TextBoxEditInput) => changed((document, currentPage) => editOtherTextBox(document.id, document.revision, box.page, box.object, change, currentPage)),
    remove: (box: AppTextBox) => latest.current.mutate((document, currentPage) => deleteTextBox(document.id, document.revision, box.id, currentPage)),
  };
}

export function SizeSelect({ label, value, disabled, change }: { label: string; value: number; disabled: boolean; change: (size: number) => void }) {
  const sizes = TEXT_BOX_SIZES.includes(value) ? TEXT_BOX_SIZES : [...TEXT_BOX_SIZES, value].sort((a, b) => a - b);
  return <label className={s.field}>Size <select aria-label={label} value={String(value)} disabled={disabled} onChange={event => change(Number(event.target.value))}>
    {sizes.map(size => <option key={size} value={String(size)}>{`${Number(size.toFixed(2))} pt`}</option>)}
  </select></label>;
}

/** The text box tool's options bar, shown while the tool is active or a typed box waits. */
export function TextBoxOptions({ texts, page, discard }: { texts: TextBoxToolState; page: number; discard: () => void }) {
  const { draft, style, setStyle } = texts;
  if (!texts.active && !draft) return null;
  const busy = texts.busy || texts.sending;
  const typed = !!draft && !blankText(draft.text);
  return <div className={s.options} role="toolbar" aria-label="Text box options" data-text-surface="">
    {texts.reason && !draft ? <p role="status">{texts.reason}</p> : <>
      <SizeSelect label="Text size" value={style.size} disabled={busy} change={size => setStyle({ ...style, size })} />
      <ColourSwatches legend="Text colour" custom="Custom text colour" value={style.textColour} disabled={busy} change={textColour => setStyle({ ...style, textColour })} />
      {draft ? <>
        <button type="button" className={s.done} disabled={busy || !typed} onClick={() => void texts.finish()}>Add text box</button>
        <button type="button" className={s.done} disabled={texts.sending} onClick={discard}>Discard</button>
      </> : <button type="button" className={s.done} disabled={busy} onClick={() => texts.placeOn(page)}>Place on page {page + 1}</button>}
      {draft?.error ? <p id="text-box-status" role="alert">{draft.error}</p>
        : <p id="text-box-status" role="status">{texts.sending ? 'Adding text box\u2026' : draft ? `Type the text for page ${draft.page + 1}. Esc or Add text box adds it.` : texts.waiting ?? 'Click or drag on a page to place a text box. Click a text box to edit it.'}</p>}
    </>}
  </div>;
}
