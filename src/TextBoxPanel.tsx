import { useEffect, useRef, useState } from 'react';
import type { TextBoxValues } from './bridge';
import { clampMove } from './drawingInput';
import { ColourSwatches } from './ShapeStylePanel';
import { blankText, textBoxUpdate } from './textBoxInput';
import { SizeSelect, TEXT_CUT, TEXT_CUT_OTHER, type TextBoxToolState } from './TextBoxTool';
import s from './PenTool.module.css';

export const TEXT_REDRAW_NOTICE = 'A redrawn text box may look slightly different. Undo restores the original.';
/** An untouched box of another app: its own lines can differ from ours, so this says what a change would do. */
export const TEXT_WOULD_CUT = 'If you change this text box, some of its text will not fit and will be cut off. Shorten the text to avoid this.';
const NUDGE = 5;

type Changes = { text?: string; size?: number; textColour?: number[]; fill?: number[] };

/** One selected text box: its text and colours, its size when it is the app's own, move, and delete for the app's own. */
export default function TextBoxPanel({ texts, pageSize }: { texts: TextBoxToolState; pageSize: (page: number) => { width: number; height: number } | null }) {
  const selection = texts.selected;
  const dialog = useRef<HTMLDialogElement>(null);
  const [changes, setChanges] = useState<Changes>({});
  const [error, setError] = useState('');
  const [working, setWorking] = useState(false);
  const [leaving, setLeaving] = useState(false);
  const [cut, setCut] = useState<boolean | null>(null);
  const [loaded, setLoaded] = useState<TextBoxValues | null>(null);
  const [loadError, setLoadError] = useState('');
  const inFlight = useRef(false);
  const key = selection?.key ?? null;
  const other = selection?.type === 'other' ? selection.box : null;
  const mine = selection?.type === 'app' ? selection.box : null;
  const canEdit = !!mine || !!other?.edit.allowed;
  const canColour = !!mine || !!other?.textColour.allowed;
  useEffect(() => { if (key) { setChanges({}); setError(''); setLeaving(false); setCut(null); setLoaded(null); dialog.current?.showModal?.(); } }, [key]);
  useEffect(() => {
    if (!other || !(canEdit || canColour)) return;
    let disposed = false;
    setLoadError('');
    texts.values(other).then(values => { if (!disposed) setLoaded(values); }).catch(reason => { if (!disposed) setLoadError(String(reason)); });
    return () => { disposed = true; };
  }, [key, texts.revision]);
  if (!selection) return null;
  const { box } = selection;
  const saved = mine ?? loaded;
  const size = pageSize(box.page);
  const busy = texts.busy || working;
  const fields = busy || !saved;
  const canMove = !other || other.move.allowed;
  const reasons = other ? [...new Set([other.move, other.edit, other.textColour].flatMap(offer => !offer.allowed && offer.reason ? [offer.reason.text] : []))] : [];
  const run = async (action: () => Promise<boolean>) => {
    if (busy || inFlight.current) return;
    inFlight.current = true; setWorking(true); setError('');
    try { if (await action()) texts.closeEditor(); }
    catch (reason) { setError(String(reason)); }
    finally { inFlight.current = false; setWorking(false); }
  };
  const nudge = (x: number, y: number) => {
    if (!size) return;
    const [dx, dy] = clampMove(box.rect, x * NUDGE / size.width, y * NUDGE / size.height);
    if (dx !== 0 || dy !== 0) void run(async () => { await texts.move(selection, dx, dy); return false; });
  };
  const same = (first: number[], second: number[]) => first.length === second.length && first.every((value, index) => Math.abs(value - second[index]) <= 1 / 510);
  const pending: Changes = !saved ? {} : {
    ...(changes.text !== undefined && changes.text !== saved.text && { text: changes.text }),
    ...(changes.size !== undefined && changes.size !== saved.size && { size: changes.size }),
    ...(changes.textColour && !same(changes.textColour, saved.textColour) && { textColour: changes.textColour }),
    ...(changes.fill && !same(changes.fill, saved.fill) && { fill: changes.fill }),
  };
  const changed = Object.keys(pending).length > 0;
  const text = changes.text ?? saved?.text ?? '';
  const apply = () => {
    if (blankText(text)) { setError(mine ? 'Enter some text, or delete the text box.' : 'Enter some text.'); return; }
    // A cut text keeps the dialog open, so the warning stays until the text fits or the user closes it.
    const settle = async (change: Promise<boolean>) => { const isCut = await change; setCut(isCut); return !isCut; };
    if (mine) {
      const input = textBoxUpdate(mine, pending);
      if (input) void run(() => settle(texts.update(mine, input)));
      else setError('This text box cannot be read on this page.');
    } else if (other) void run(() => settle(texts.editOther(other, pending)));
  };
  const leave = () => { if (working) return; if (changed && !leaving) setLeaving(true); else texts.closeEditor(); };
  const set = (change: Changes) => { setLeaving(false); setError(''); setChanges(current => ({ ...current, ...change })); };
  const isCut = cut ?? saved?.overflow ?? false;
  return <dialog ref={dialog} className={s.dialog} aria-labelledby="text-box-title" onCancel={event => { event.preventDefault(); leave(); }}>
    <h2 id="text-box-title">Text box on page {box.page + 1}</h2>
    {!box.rect && <p>This text box is outside the visible page area.</p>}
    {reasons.map(reason => <p key={reason}>{reason}</p>)}
    {other?.held && <p>{other.held.text}</p>}
    {other && (canEdit || canColour) && <p>{TEXT_REDRAW_NOTICE}</p>}
    {loadError ? <p role="alert">{loadError}</p> : (canEdit || canColour) && !saved && <p role="status">Loading the text…</p>}
    {canEdit && <textarea autoComplete="off" className={s.textField} aria-label="Text" aria-describedby={isCut ? 'text-box-cut' : undefined} spellCheck value={text} disabled={fields} onChange={event => set({ text: event.target.value })} />}
    {isCut && <p id="text-box-cut" className={s.cut} role="alert">{mine ? TEXT_CUT : cut ? TEXT_CUT_OTHER : TEXT_WOULD_CUT}</p>}
    {mine && <fieldset><SizeSelect label="Text size" value={changes.size ?? mine.size} disabled={fields} change={value => set({ size: value })} /></fieldset>}
    {canColour && <fieldset><legend>Text colour</legend><ColourSwatches legend="Text colour" custom="Custom text colour" value={changes.textColour ?? saved?.textColour} disabled={fields} change={textColour => set({ textColour })} /></fieldset>}
    {canEdit && <fieldset><legend>Fill</legend><ColourSwatches legend="Fill" custom="Custom fill" value={changes.fill ?? saved?.fill} disabled={fields} none="No fill" change={fill => set({ fill })} /></fieldset>}
    {canMove && <fieldset><legend>Move by {NUDGE} pt</legend>
      <button type="button" disabled={busy || !size} onClick={() => nudge(-1, 0)}>Move left</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(1, 0)}>Move right</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(0, -1)}>Move up</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(0, 1)}>Move down</button>
    </fieldset>}
    {error && <p role="alert">{error}</p>}
    {working && <p role="status">Updating text box…</p>}
    {leaving && <p role="alert">Your changes to this text box are not applied and will be lost. Choose Discard changes to close, or Apply to keep them.</p>}
    <div className={s.actions}>
      {mine && <button className={s.delete} disabled={busy} onClick={() => void run(async () => { await texts.remove(mine); return true; })}>Delete text box</button>}
      <span />
      <button disabled={working} onClick={leave}>{leaving ? 'Discard changes' : 'Close'}</button>
      {(canEdit || canColour) && <button className={s.confirm} disabled={fields || !changed} onClick={apply}>Apply</button>}
    </div>
  </dialog>;
}
