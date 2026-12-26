import { useEffect, useRef, useState } from 'react';
import type { MarkChange } from './bridge';
import { clampMove } from './drawingInput';
import { SIGNATURE_LINE, type FillSignState } from './FillSignTool';
import { isSignature, isText, markName, scaled } from './fillSignInput';
import { ColourSwatches } from './ShapeStylePanel';
import { blankText } from './textBoxInput';
import { SizeSelect } from './TextBoxTool';
import s from './PenTool.module.css';

const NUDGE = 5;
const LARGER = 1.15;
type Changes = { text?: string; size?: number; colour?: number[] };

/** One placed mark: its text, size and colour, its place, and delete. */
export default function FillSignPanel({ fill, pageSize }: { fill: FillSignState; pageSize: (page: number) => { width: number; height: number } | null }) {
  const mark = fill.selected;
  const dialog = useRef<HTMLDialogElement>(null);
  const [changes, setChanges] = useState<Changes>({});
  const [error, setError] = useState('');
  const [working, setWorking] = useState(false);
  const [leaving, setLeaving] = useState(false);
  const inFlight = useRef(false);
  const id = mark?.id ?? null;
  useEffect(() => { if (id) { setChanges({}); setError(''); setLeaving(false); dialog.current?.showModal?.(); } }, [id]);
  if (!mark) return null;
  const size = pageSize(mark.page);
  const busy = fill.busy || working;
  const run = async (action: () => Promise<void>, close: boolean) => {
    if (busy || inFlight.current) return;
    inFlight.current = true; setWorking(true); setError('');
    try { await action(); if (close) fill.closeEditor(); }
    catch (reason) { setError(String(reason)); }
    finally { inFlight.current = false; setWorking(false); }
  };
  const nudge = (x: number, y: number) => {
    if (!size) return;
    const [dx, dy] = clampMove(mark.rect, x * NUDGE / size.width, y * NUDGE / size.height);
    if (dx !== 0 || dy !== 0) void run(() => fill.move(mark, dx, dy), false);
  };
  const resize = (factor: number) => { const next = size && scaled(mark, factor, size); if (next) void run(() => fill.change(mark, next), false); };
  const pending: MarkChange = {
    ...(changes.text !== undefined && changes.text.trim() !== mark.text && { text: changes.text.trim() }),
    ...(changes.size !== undefined && changes.size !== mark.size && { size: changes.size }),
    ...(changes.colour && changes.colour.some((value, index) => Math.abs(value - mark.colour[index]) > 1 / 510) && { colour: changes.colour }),
  };
  const changed = Object.keys(pending).length > 0;
  const set = (change: Changes) => { setLeaving(false); setError(''); setChanges(current => ({ ...current, ...change })); };
  const apply = () => { if (pending.text !== undefined && blankText(pending.text)) setError('Enter some text, or delete it.'); else void run(() => fill.change(mark, pending), true); };
  const leave = () => { if (working) return; if (changed && !leaving) setLeaving(true); else fill.closeEditor(); };
  const name = markName(mark);
  return <dialog ref={dialog} className={s.dialog} aria-labelledby="mark-title" onCancel={event => { event.preventDefault(); leave(); }}>
    <h2 id="mark-title">{name} on page {mark.page + 1}</h2>
    {!mark.rect && <p>This is outside the visible page area.</p>}
    {isText(mark) && <>
      <input className={s.signatureText} style={mark.kind === 'text' ? { fontStyle: 'normal' } : undefined} type="text" autoComplete="off" spellCheck={false} aria-label="Text" maxLength={1000} value={changes.text ?? mark.text ?? ''} disabled={busy} onChange={event => set({ text: event.target.value })} />
      <fieldset><SizeSelect label="Text size" value={changes.size ?? mark.size ?? 12} disabled={busy} change={value => set({ size: value })} /></fieldset>
    </>}
    {mark.kind !== 'signaturePicture' && <fieldset><legend>Colour</legend><ColourSwatches legend="Colour" custom="Custom colour" value={changes.colour ?? mark.colour} disabled={busy} change={colour => set({ colour })} /></fieldset>}
    {!isText(mark) && <fieldset><legend>Size</legend><button type="button" disabled={busy || !size || !scaled(mark, 1 / LARGER, size)} onClick={() => resize(1 / LARGER)}>Smaller</button><button type="button" disabled={busy || !size || !scaled(mark, LARGER, size)} onClick={() => resize(LARGER)}>Larger</button></fieldset>}
    {mark.rect && <fieldset><legend>Move by {NUDGE} pt</legend>
      <button type="button" disabled={busy || !size} onClick={() => nudge(-1, 0)}>Move left</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(1, 0)}>Move right</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(0, -1)}>Move up</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(0, 1)}>Move down</button>
    </fieldset>}
    {isSignature(mark) && <p>{SIGNATURE_LINE}</p>}
    {error && <p role="alert">{error}</p>}
    {working && <p role="status">Updating…</p>}
    {leaving && <p role="alert">Your changes are not applied and will be lost. Choose Discard changes to close, or Apply to keep them.</p>}
    <div className={s.actions}>
      <button type="button" className={s.delete} disabled={busy} onClick={() => void run(() => fill.remove(mark), true)}>Delete {name.toLowerCase()}</button>
      <span />
      <button type="button" disabled={working} onClick={leave}>{leaving ? 'Discard changes' : 'Close'}</button>
      <button type="button" className={s.confirm} disabled={busy || !changed} onClick={apply}>Apply</button>
    </div>
  </dialog>;
}
