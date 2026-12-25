import { useEffect, useRef, useState } from 'react';
import { clampMove, colorToHex, hexToColor, PEN_OPACITIES, PEN_PALETTE, PEN_WIDTHS } from './drawingInput';
import { ARROWHEADS, hasFill, hasHead, isOpenKind, shapeName, moveBounds, partlyOffPage, updateInput } from './shapeInput';
import type { ShapeToolState } from './ShapeTool';
import s from './PenTool.module.css';

/** Shown where another app's shape can be restyled (Joshua 168; SM7 S19). */
export const REDRAW_NOTICE = 'Redrawn shapes may look slightly different. Undo restores the original.';

const NUDGE = 5;

const hexOf = (colour: readonly number[] | undefined) => colour?.length === 3 ? colorToHex(colour) : colour?.length === 1 ? colorToHex([colour[0], colour[0], colour[0]]) : null;

/** The preset palette and a custom picker. `value` undefined keeps the saved colour; `[]` is no colour. */
export function ColourSwatches({ legend, custom, value, disabled, none, change }: { legend: string; custom: string; value: number[] | undefined; disabled: boolean; none?: string; change: (colour: number[]) => void }) {
  const hex = hexOf(value);
  return <fieldset className={s.swatches}><legend>{legend}</legend>
    {none && <button type="button" className={`${s.done} ${value?.length === 0 ? s.chosen : ''}`} aria-pressed={value?.length === 0} disabled={disabled} onClick={() => change([])}>{none}</button>}
    {PEN_PALETTE.map(entry => <button key={entry.hex} type="button" className={s.swatch} style={{ background: entry.hex }} aria-label={`${legend}: ${entry.name}`} title={entry.name} aria-pressed={entry.hex === hex} disabled={disabled} onClick={() => change(hexToColor(entry.hex)!)} />)}
    <label className={s.custom}>Custom <input type="color" aria-label={custom} value={hex ?? '#000000'} disabled={disabled} onChange={event => { const colour = hexToColor(event.target.value); if (colour) change(colour); }} /></label>
  </fieldset>;
}

const listed = (values: readonly number[], value: number | undefined) => value === undefined || values.includes(value) ? values : [...values, value].sort((a, b) => a - b);

export function WidthSelect({ label, value, disabled, keep = false, change }: { label: string; value: number | undefined; disabled: boolean; keep?: boolean; change: (width: number | undefined) => void }) {
  return <label className={s.field}>Width <select aria-label={label} value={value === undefined ? '' : String(value)} disabled={disabled} onChange={event => change(event.target.value === '' ? undefined : Number(event.target.value))}>
    {keep && <option value="">Keep current</option>}
    {listed(PEN_WIDTHS, value).map(width => <option key={width} value={String(width)}>{`${Number(width.toFixed(2))} pt`}</option>)}
  </select></label>;
}

export function OpacitySelect({ label, value, disabled, change }: { label: string; value: number; disabled: boolean; change: (opacity: number) => void }) {
  return <label className={s.field}>Opacity <select aria-label={label} value={String(value)} disabled={disabled} onChange={event => change(Number(event.target.value))}>
    {listed(PEN_OPACITIES, value).map(opacity => <option key={opacity} value={String(opacity)}>{Math.round(opacity * 100)}%</option>)}
  </select></label>;
}

function ArrowheadSelect({ label, value, disabled, keep = false, change }: { label: string; value: string | undefined; disabled: boolean; keep?: boolean; change: (ending: string) => void }) {
  const known = value === undefined || ARROWHEADS.some(entry => entry.value === value);
  return <label className={s.field}>{label} <select aria-label={label} value={value ?? ''} disabled={disabled} onChange={event => change(event.target.value)}>
    {keep && <option value="">Keep current</option>}
    {ARROWHEADS.map(entry => <option key={entry.value} value={entry.value}>{entry.name}</option>)}
    {!known && <option value={value}>{value}</option>}
  </select></label>;
}

type Changes = { stroke?: number[]; interior?: number[]; width?: number; opacity?: number; start?: string; end?: string };

/** The properties of one selected shape: style, move and, for the app's own, delete. */
export default function ShapeStylePanel({ shapes, pageSize }: { shapes: ShapeToolState; pageSize: (page: number) => { width: number; height: number } | null }) {
  const selection = shapes.selected;
  const dialog = useRef<HTMLDialogElement>(null);
  const [changes, setChanges] = useState<Changes>({});
  const [error, setError] = useState('');
  const [working, setWorking] = useState(false);
  const inFlight = useRef(false);
  const key = selection?.key ?? null;
  useEffect(() => { if (key) { setChanges({}); setError(''); dialog.current?.showModal?.(); } }, [key]);
  if (!selection) return null;
  const { shape } = selection;
  const mine = selection.type === 'app' ? selection.shape : null;
  const other = selection.type === 'other' ? selection.shape : null;
  const size = pageSize(shape.page);
  const busy = shapes.busy || working;
  const canStyle = !other || other.style.allowed;
  const canMove = !other || other.move.allowed;
  const reasons = other ? [...new Set([other.move, other.style].flatMap(offer => !offer.allowed && offer.reason ? [offer.reason.text] : []))] : [];
  const run = async (action: () => Promise<void>, close: boolean) => {
    if (busy || inFlight.current) return;
    inFlight.current = true; setWorking(true); setError('');
    try { await action(); if (close) shapes.closeEditor(); }
    catch (reason) { setError(String(reason)); }
    finally { inFlight.current = false; setWorking(false); }
  };
  const nudge = (x: number, y: number) => {
    if (!size) return;
    const bounds = mine ? moveBounds(mine) : shape.rect;
    const [dx, dy] = clampMove(bounds, x * NUDGE / size.width, y * NUDGE / size.height);
    if (dx !== 0 || dy !== 0) void run(() => shapes.move(selection, dx, dy), false);
  };
  const endings = (): [string, string] | undefined => {
    if (mine) return changes.start === undefined && changes.end === undefined ? undefined : [changes.start ?? mine.endings[0], changes.end ?? mine.endings[1]];
    // Another app's saved ends are not listed, so both are chosen together.
    return changes.start && changes.end ? [changes.start, changes.end] : undefined;
  };
  const halfEndings = !!other && !changes.start !== !changes.end;
  const changed = !halfEndings && Object.values(changes).some(value => value !== undefined && value !== '');
  const apply = () => {
    const ends = endings();
    if (mine) {
      const input = updateInput(mine, { stroke: changes.stroke, interior: changes.interior, width: changes.width, opacity: changes.opacity, endings: ends });
      if (input) void run(() => shapes.update(mine, input), true);
      else setError('This shape cannot be read on this page.');
      return;
    }
    if (!other) return;
    void run(() => shapes.restyleOther(other, { ...(changes.stroke && { stroke: changes.stroke }), ...(changes.interior && { interior: changes.interior }), ...(changes.width !== undefined && { width: changes.width }), ...(ends && { endings: ends }) }), true);
  };
  const set = (change: Changes) => setChanges(current => ({ ...current, ...change }));
  return <dialog ref={dialog} className={s.dialog} aria-labelledby="shape-title" onCancel={event => { event.preventDefault(); if (!busy) shapes.closeEditor(); }}>
    <h2 id="shape-title">{shapeName(shape.kind, mine ? hasHead(mine.endings) : !!other?.arrow)} on page {shape.page + 1}</h2>
    {!shape.rect && <p>This shape is outside the visible page area.</p>}
    {reasons.map(reason => <p key={reason}>{reason}</p>)}
    {other?.held && <p>{other.held.text}</p>}
    {mine && partlyOffPage(mine) && <p>Part of this shape is outside the visible page. Its style can be changed; a move works only if it brings the whole shape onto the page.</p>}
    {canStyle && <fieldset><legend>Style</legend>
      {other && <p>{REDRAW_NOTICE}</p>}
      <ColourSwatches legend="Line colour" custom="Custom line colour" value={changes.stroke ?? mine?.stroke} disabled={busy} change={stroke => set({ stroke })} />
      {hasFill(shape.kind) && <ColourSwatches legend="Fill" custom="Custom fill" value={changes.interior ?? mine?.interior} disabled={busy} none="No fill" change={interior => set({ interior })} />}
      <WidthSelect label="Line width" value={changes.width ?? mine?.width} disabled={busy} keep={!mine} change={width => set({ width })} />
      {mine && <OpacitySelect label="Opacity" value={changes.opacity ?? mine.opacity} disabled={busy} change={opacity => set({ opacity })} />}
      {isOpenKind(shape.kind) && <>
        <ArrowheadSelect label="Start arrowhead" value={changes.start ?? mine?.endings[0]} disabled={busy} keep={!mine} change={start => set({ start: start || undefined })} />
        <ArrowheadSelect label="End arrowhead" value={changes.end ?? mine?.endings[1]} disabled={busy} keep={!mine} change={end => set({ end: end || undefined })} />
      </>}
      {halfEndings && <p>Choose both arrowheads to change them.</p>}
    </fieldset>}
    {canMove && <fieldset><legend>Move by {NUDGE} pt</legend>
      <button type="button" disabled={busy || !size} onClick={() => nudge(-1, 0)}>Move left</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(1, 0)}>Move right</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(0, -1)}>Move up</button>
      <button type="button" disabled={busy || !size} onClick={() => nudge(0, 1)}>Move down</button>
    </fieldset>}
    {error && <p role="alert">{error}</p>}
    {working && <p role="status">Updating shape…</p>}
    <div className={s.actions}>
      {mine && <button className={s.delete} disabled={busy} onClick={() => void run(() => shapes.remove(mine), true)}>Delete shape</button>}
      <span />
      <button disabled={working} onClick={shapes.closeEditor}>Close</button>
      {canStyle && <button className={s.confirm} disabled={busy || !changed} onClick={apply}>Apply style</button>}
    </div>
  </dialog>;
}
