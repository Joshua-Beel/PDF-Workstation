import { useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent, type PointerEvent } from 'react';
import { ArrowDownToLine, ArrowLeft, ArrowRight, CheckSquare, Crop, Files, RotateCcw, RotateCw, Scissors, Trash2, Undo2, Redo2, X } from 'lucide-react';
import type { SplitOutput } from './bridge';
import type { DocumentInfo, PageEdit } from './model';
import { parsePageRange } from './model';
import { pageLabelDescription, pageLabelFor, type DocumentPageLabels } from './pageLabels';
import { renderPage } from './bridge';
import s from './Organizer.module.css';
import ConfirmDialog from './ConfirmDialog';
import SplitDialog from './SplitDialog';
import CropDialog, { type CropPage } from './CropDialog';
import type { CropInsets } from './bridge';
import { restoreModalFocus } from './modalFocus';
import { DRAG_THRESHOLD, autoScrollSpeed, boundaryFor, dropPosition, planMove } from './pageDrag';

const clampPage = (page: number, pageCount: number) => Math.min(Math.max(page, 0), Math.max(pageCount - 1, 0));
const pageCountText = (count: number) => `${count} ${count === 1 ? 'page' : 'pages'}`;

type PageDrag = { pointer: number; page: number; pages: number[]; id: number; revision: number; startX: number; startY: number; x: number; y: number; active: boolean; before: number | null; frame: number; frameTime: number; edgeSince: number; stop: () => void };
type DropMark = { left: number; top: number; height: number };
type PlaceMark = { current: (update: (mark: DropMark | null) => DropMark | null) => void };

// It keeps its own position, and sits beside the grid rather than in it, so following the pointer never renders or lays out the page cards again.
function DropMarker({ count, place }: { count: number; place: PlaceMark }) {
  const [mark, setMark] = useState<DropMark | null>(null);
  place.current = setMark;
  return mark && count > 0 ? <div className={s.dropMark} data-testid="drop-mark" aria-hidden="true" style={mark}>{count > 1 && <span>{count} pages</span>}</div> : null;
}

function Thumbnail({ document, index }: { document: DocumentInfo; index: number }) {
  const element = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(false);
  const [url, setUrl] = useState('');
  const [error, setError] = useState('');
  useEffect(() => {
    const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting), { rootMargin: '200px' });
    observer.observe(element.current!); return () => observer.disconnect();
  }, []);
  useEffect(() => {
    if (!visible) { setUrl(''); return; }
    let disposed = false, objectUrl = '';
    setUrl(''); setError('');
    renderPage(document.id, index, 260).then(value => {
      objectUrl = value; if (disposed) URL.revokeObjectURL(value); else setUrl(value);
    }).catch(e => { if (!disposed) setError(String(e)); });
    return () => { disposed = true; if (objectUrl) URL.revokeObjectURL(objectUrl); };
  }, [visible, document.id, document.revision, index]);
  const size = document.pages[index];
  return <div ref={element} className={s.thumbnail} style={{ aspectRatio: `${size.width}/${size.height}` }}>{url ? <img src={url} alt={`Page ${index + 1} preview`} draggable={false} /> : <span>{error ? 'Preview unavailable' : 'Loading…'}</span>}</div>;
}

export default function Organizer({ document, currentPage = 0, pageLabels = null, labelEditsPending = false, busy, edit, save, split, crop, resetCrop = async () => {}, insert = () => {}, replace = () => {}, close }: { document: DocumentInfo; currentPage?: number; pageLabels?: DocumentPageLabels | null; labelEditsPending?: boolean; busy: boolean; edit: (action: PageEdit) => Promise<boolean>; save: (pages?: number[]) => Promise<void>; split: (pagesPerFile: number) => Promise<SplitOutput | null>; crop: (target: { id: number; revision: number; pages: number[] }, insets: CropInsets) => Promise<void>; resetCrop?: (target: { id: number; revision: number; pages: number[] }) => Promise<void>; insert?: () => void; replace?: (pages: number[]) => void; close: () => void }) {
  const [selected, setSelected] = useState<number[]>(() => [clampPage(currentPage, document.pages.length)]);
  const [range, setRange] = useState(() => String(clampPage(currentPage, document.pages.length) + 1));
  const [destination, setDestination] = useState('');
  const [error, setError] = useState('');
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [splitOpen, setSplitOpen] = useState(false);
  const [cropTarget, setCropTarget] = useState<{ id: number; revision: number; pages: CropPage[] } | null>(null);
  const closeButton = useRef<HTMLButtonElement | null>(null);
  const lastWorkspaceFocus = useRef<HTMLElement | null>(null);
  const modalReturnFocus = useRef<HTMLElement | null>(null);
  const modalWasOpen = useRef(false);
  const lastClicked = useRef(clampPage(currentPage, document.pages.length));
  const resetInFlight = useRef(false);
  const grid = useRef<HTMLDivElement>(null);
  const drag = useRef<PageDrag | null>(null);
  const suppressClick = useRef(false);
  const [dragged, setDragged] = useState<number[] | null>(null);
  const placeMark: PlaceMark = useRef<PlaceMark['current']>(() => {});
  const [announcement, setAnnouncement] = useState('');
  const [focusAfterEdit, setFocusAfterEdit] = useState<{ page: number; control: HTMLElement | null } | null>(null);
  useEffect(() => {
    const fallback = clampPage(lastClicked.current, document.pages.length);
    const bounded = selected.filter(index => index >= 0 && index < document.pages.length);
    lastClicked.current = fallback;
    if (selected.length > 0 && !bounded.length) { setSelected([fallback]); setRange(String(fallback + 1)); }
    else if (bounded.length !== selected.length) setSelected(bounded);
  }, [document.pages.length, selected]);
  const labelHold = labelEditsPending ? 'Unavailable while page-label edits are pending. Save a copy or discard the label edits first.' : undefined;
  const modalOpen = confirmDelete || splitOpen || cropTarget !== null;
  useLayoutEffect(() => {
    if (modalOpen && !modalWasOpen.current) modalReturnFocus.current = lastWorkspaceFocus.current;
    else if (!modalOpen && modalWasOpen.current) {
      restoreModalFocus(modalReturnFocus.current, closeButton.current);
      modalReturnFocus.current = null;
    }
    modalWasOpen.current = modalOpen;
  }, [modalOpen]);
  const moveOne = async (from: number, to: number) => {
    const control = globalThis.document?.activeElement as HTMLElement | null ?? null;
    if (!await edit({ kind: 'move', from, to })) return false;
    setSelected([to]); setRange(String(to + 1)); lastClicked.current = to;
    setAnnouncement(from === to ? 'The page order did not change.' : `Moved page ${from + 1} to position ${to + 1}.`); setFocusAfterEdit({ page: to, control });
    return true;
  };
  const moveSeveral = async (pages: number[], before: number, focusPage: number, control: HTMLElement | null) => {
    const { start, changed } = planMove(pages, before);
    if (!changed) { setAnnouncement('The page order did not change.'); return; }
    if (!await edit(pages.length === 1 ? { kind: 'move', from: pages[0], to: start } : { kind: 'move_pages', pages, before })) {
      setAnnouncement('The move reported a problem. Check the message in the window.'); setFocusAfterEdit({ page: focusPage, control }); return;
    }
    const last = start + pages.length, focus = start + pages.indexOf(focusPage);
    setSelected(pages.map((_, offset) => start + offset)); setRange(pages.length === 1 ? String(last) : `${start + 1}-${last}`); lastClicked.current = focus;
    setAnnouncement(pages.length === 1 ? `Moved page ${focusPage + 1} to position ${last}.` : `Moved ${pages.length} pages to positions ${start + 1} to ${last}.`);
    setFocusAfterEdit({ page: focus, control });
  };
  const lastDestination = document.pages.length - Math.max(selected.length, 1) + 1;
  const canMoveTo = selected.length === 1 || (selected.length > 1 && selected.length < document.pages.length);
  const moveTo = async () => {
    if (busy || labelEditsPending || !canMoveTo) return;
    const position = Number(destination);
    if (!/^\d+$/.test(destination.trim()) || !Number.isSafeInteger(position) || position < 1 || position > lastDestination) {
      setError(`Enter a destination between 1 and ${lastDestination}.`); return;
    }
    setError('');
    if (selected.length === 1) { await moveOne(selected[0], position - 1); return; }
    const pages = [...selected].sort((a, b) => a - b);
    await moveSeveral(pages, boundaryFor(document.pages.length, pages, position - 1), pages[0], globalThis.document?.activeElement as HTMLElement | null ?? null);
  };
  const change = async (action: PageEdit) => {
    if (await edit(action)) { setSelected([]); setRange(''); }
  };
  const select = (index: number, shift: boolean, additive: boolean) => {
    if (shift) {
      const start = Math.min(lastClicked.current, index), end = Math.max(lastClicked.current, index);
      setSelected(Array.from({ length: end - start + 1 }, (_, i) => start + i));
    } else if (additive) setSelected(list => list.includes(index) ? list.filter(i => i !== index) : [...list, index].sort((a, b) => a - b));
    else setSelected([index]);
    lastClicked.current = index;
  };
  const count = selected.length;
  const openCrop = () => {
    if (busy || !count) return;
    setCropTarget({ id: document.id, revision: document.revision, pages: selected.map(page => ({ page, width: document.pages[page].width, height: document.pages[page].height })) });
  };
  const resetSelectedCrops = () => {
    if (busy || resetInFlight.current || !count) return;
    const pages = [...new Set(selected)].filter(page => page >= 0 && page < document.pages.length).sort((left, right) => left - right);
    if (!pages.length) return;
    resetInFlight.current = true; setError('');
    void resetCrop({ id: document.id, revision: document.revision, pages }).finally(() => { resetInFlight.current = false; });
  };
  const endDrag = () => {
    const current = drag.current;
    drag.current = null;
    if (!current?.active) return;
    current.stop(); setDragged(null); placeMark.current(() => null);
  };
  const cancelDrag = (message: string) => { if (drag.current?.active) setAnnouncement(message); endDrag(); };
  const trackDrag = () => {
    const current = drag.current, element = grid.current;
    if (!current?.active || !element) return;
    const position = dropPosition(document.pages.length, index => element.children[index].getBoundingClientRect(), current.x, current.y);
    if (!position) return;
    current.before = position.before;
    const card = element.children[position.card].getBoundingClientRect(), box = element.getBoundingClientRect();
    const next = { left: (position.after ? card.right + 11 : card.left - 11) - box.left, top: card.top - box.top, height: card.height };
    placeMark.current(value => value && value.left === next.left && value.top === next.top && value.height === next.height ? value : next);
  };
  const scrollDrag = (time: number) => {
    const current = drag.current, element = grid.current;
    if (!current?.active || !element) return;
    current.frame = requestAnimationFrame(scrollDragRef.current);
    const elapsed = Math.min(Math.max(time - current.frameTime, 0), 100) / 1000;
    current.frameTime = time;
    const box = element.getBoundingClientRect();
    if (!autoScrollSpeed(current.y, box.top, box.bottom)) { current.edgeSince = time; return; }
    const top = element.scrollTop;
    element.scrollTop = top + autoScrollSpeed(current.y, box.top, box.bottom, (time - current.edgeSince) / 1000) * elapsed;
    if (element.scrollTop !== top) trackDrag();
  };
  const scrollDragRef = useRef(scrollDrag);
  scrollDragRef.current = scrollDrag;
  const pressPage = (event: PointerEvent<HTMLDivElement>) => {
    if (drag.current?.active) return;
    suppressClick.current = false;
    if (busy || modalOpen || event.button !== 0 || event.pointerType === 'touch' || event.shiftKey || event.ctrlKey || event.metaKey) return;
    const page = Number((event.target as Element).closest('[data-page-index]')?.getAttribute('data-page-index') ?? NaN);
    if (!Number.isInteger(page) || page < 0 || page >= document.pages.length) return;
    drag.current = { pointer: event.pointerId, page, pages: selected.includes(page) ? [...selected].sort((a, b) => a - b) : [page], id: document.id, revision: document.revision, startX: event.clientX, startY: event.clientY, x: event.clientX, y: event.clientY, active: false, before: null, frame: 0, frameTime: 0, edgeSince: 0, stop: () => {} };
  };
  const dragPage = (event: PointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (!current || event.pointerId !== current.pointer) return;
    if (!(event.buttons & 1)) { cancelDrag('Move canceled.'); return; }
    current.x = event.clientX; current.y = event.clientY;
    if (!current.active) {
      if (Math.hypot(current.x - current.startX, current.y - current.startY) < DRAG_THRESHOLD) return;
      if (labelHold) { drag.current = null; suppressClick.current = true; setError(labelHold); return; }
      const element = event.currentTarget, pointer = current.pointer;
      const escape = (key: KeyboardEvent) => { if (key.key === 'Escape') { key.preventDefault(); key.stopImmediatePropagation(); cancelDrag('Move canceled.'); } };
      window.addEventListener('keydown', escape, true);
      element.setPointerCapture(pointer);
      current.active = true; suppressClick.current = true;
      current.frameTime = current.edgeSince = performance.now();
      current.frame = requestAnimationFrame(scrollDragRef.current);
      current.stop = () => { cancelAnimationFrame(current.frame); window.removeEventListener('keydown', escape, true); if (element.hasPointerCapture(pointer)) element.releasePointerCapture(pointer); };
      setError(''); setDragged(current.pages);
      setAnnouncement(`Moving ${pageCountText(current.pages.length)}. Press Escape to cancel.`);
    }
    trackDrag();
  };
  const dropPages = async (event: PointerEvent<HTMLDivElement>) => {
    const current = drag.current;
    if (!current || event.pointerId !== current.pointer) return;
    current.x = event.clientX; current.y = event.clientY;
    trackDrag(); endDrag();
    if (!current.active || current.before === null) return;
    if (busy || modalOpen || labelEditsPending || current.id !== document.id || current.revision !== document.revision) { setAnnouncement('Move canceled because the document changed.'); return; }
    await moveSeveral(current.pages, current.before, current.page, null);
  };
  useLayoutEffect(() => {
    const current = drag.current;
    if (current && (busy || modalOpen || labelEditsPending || current.id !== document.id || current.revision !== document.revision)) cancelDrag('Move canceled because the document changed.');
  }, [busy, modalOpen, labelEditsPending, document.id, document.revision]);
  useEffect(() => () => { const current = drag.current; drag.current = null; current?.stop(); }, []);
  useEffect(() => {
    if (busy || !focusAfterEdit) return;
    setFocusAfterEdit(null);
    const { control, page } = focusAfterEdit, active = globalThis.document?.activeElement;
    if (!globalThis.document || modalOpen || (active && active !== globalThis.document.body && active !== control && !grid.current?.contains(active))) return;
    if (control && control !== globalThis.document.body && !control.matches(':disabled')) control.focus();
    else (grid.current?.children[page] as HTMLElement | undefined)?.focus();
  }, [busy, focusAfterEdit, modalOpen]);
  const cards = useMemo(() => {
    const chosen = new Set(selected), moving = new Set(dragged);
    return document.pages.map((_, index) => {
      const label = pageLabelFor(pageLabels, index), on = chosen.has(index);
      return <button key={index} data-page-index={index} disabled={busy} aria-label={`Select page ${index + 1}`} aria-pressed={on} className={`${s.card} ${on ? s.selected : ''} ${moving.has(index) ? s.moving : ''}`} onClick={e => select(index, e.shiftKey, e.ctrlKey || e.metaKey)}><Thumbnail document={document} index={index} /><span className={s.pageLabel}><span className={s.checkbox}>{on ? '✓' : ''}</span><span style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' }}>Page {index + 1}{label !== null && <small style={{ color: 'var(--muted)', fontSize: 10, whiteSpace: 'pre-wrap' }}>Label: {pageLabelDescription(label)}</small>}</span></span></button>;
    });
  }, [document, pageLabels, busy, selected, dragged]);
  return <section className={s.organizer} aria-label="Organize pages workspace" onFocusCapture={event => { if (!event.target.closest('dialog')) lastWorkspaceFocus.current = event.target; }}>
    <div className={s.heading}><div><h1>Organize pages</h1><p>Rotate, reorder, or extract pages. Save your changes as a new PDF.</p></div><button ref={closeButton} onClick={close} disabled={busy}><X size={17} /> Close tool</button></div>
    <div className={s.toolbar}>
      <label>Pages <input aria-label="Page selection range" placeholder="1-3, 5" value={range} onChange={e => setRange(e.target.value)} onKeyDown={e => { if (e.key === 'Enter') { try { setSelected(parsePageRange(range, document.pages.length)); setError(''); } catch (e) { setError(String(e)); } } }} disabled={busy} /></label>
      <button disabled={busy} onClick={() => { try { setSelected(parsePageRange(range, document.pages.length)); setError(''); } catch (e) { setError(String(e)); } }}>Select</button>
      <button title="Select all pages" aria-label="Select all pages" disabled={busy} onClick={() => setSelected(document.pages.map((_, i) => i))}><CheckSquare size={17} /></button>
      <span className={s.separator} />
      <button aria-label="Rotate selected pages counterclockwise" disabled={busy || !count} onClick={() => void edit({ kind: 'rotate', pages: selected, clockwise: false })}><RotateCcw size={17} /></button>
      <button aria-label="Rotate selected pages clockwise" disabled={busy || !count} onClick={() => void edit({ kind: 'rotate', pages: selected, clockwise: true })}><RotateCw size={17} /></button>
      <button title={labelHold} disabled={busy || labelEditsPending || !count || count === document.pages.length} onClick={() => setConfirmDelete(true)}><Trash2 size={16} /> Delete</button>
      <button disabled={busy || !count} onClick={() => void save(selected)}><ArrowDownToLine size={16} /> Extract</button>
      <span className={s.separator} />
      <button aria-label="Move selected page earlier" title={labelHold} disabled={busy || labelEditsPending || count !== 1 || selected[0] === 0} onClick={() => void moveOne(selected[0], selected[0] - 1)}><ArrowLeft size={17} /></button>
      <button aria-label="Move selected page later" title={labelHold} disabled={busy || labelEditsPending || count !== 1 || selected[0] === document.pages.length - 1} onClick={() => void moveOne(selected[0], selected[0] + 1)}><ArrowRight size={17} /></button>
      <label>Move to page <input aria-label="Destination page position" inputMode="numeric" placeholder={`1-${lastDestination}`} value={destination} title={labelHold ?? (count > 1 ? 'The first selected page lands here, with the others after it.' : undefined)} disabled={busy || labelEditsPending || !canMoveTo} onChange={event => setDestination(event.target.value)} onKeyDown={event => { if (event.key === 'Enter') { event.preventDefault(); void moveTo(); } }} /></label>
      <button title={labelHold} disabled={busy || labelEditsPending || !canMoveTo} onClick={() => void moveTo()}>Move</button>
      <button aria-label="Undo page edit" disabled={busy || !document.can_undo} onClick={() => void change({ kind: 'undo' })}><Undo2 size={17} /></button>
      <button aria-label="Redo page edit" disabled={busy || !document.can_redo} onClick={() => void change({ kind: 'redo' })}><Redo2 size={17} /></button>
      <button disabled={busy} onClick={insert}><Files size={16} /> Insert pages</button>
      <button disabled={busy || !count} onClick={() => replace(selected)}><Files size={16} /> Replace pages</button>
      <button disabled={busy || !count} onClick={openCrop}><Crop size={16} /> Crop</button>
      <button aria-label="Reset crop on selected pages" title="Remove crop edits made in this open session. Original PDF crop and page boxes stay unchanged." disabled={busy || !count} onClick={resetSelectedCrops}>Reset crop</button>
      <button disabled={busy} onClick={() => setSplitOpen(true)}><Scissors size={16} /> Split</button>
      <button className={s.save} disabled={busy} onClick={() => void save()}>Save a copy</button>
    </div>
    <div className={s.selectionInfo}><span>{count} selected · {document.pages.length} pages{document.dirty ? ' · Unsaved changes' : ''}</span><span>Drag to reorder · Ctrl+click to add · Shift+click for a range</span></div>
    {error && <p className={s.error} role="alert">{error}</p>}
    <p className={s.srOnly} role="status" aria-live="polite">{announcement}</p>
    <div className={s.gridArea}><div ref={grid} className={`${s.grid} ${dragged ? s.dragging : ''}`} onPointerDown={pressPage} onPointerMove={dragPage} onPointerUp={event => void dropPages(event)} onPointerCancel={() => cancelDrag('Move canceled.')} onLostPointerCapture={() => cancelDrag('Move canceled.')} onScroll={trackDrag} onClickCapture={(event: MouseEvent) => { if (suppressClick.current && event.detail !== 0) { event.preventDefault(); event.stopPropagation(); } suppressClick.current = false; }}>{cards}</div><DropMarker count={dragged?.length ?? 0} place={placeMark} /></div>
    {confirmDelete && <ConfirmDialog title={`Delete ${count} selected ${count === 1 ? 'page' : 'pages'}?`} message="This changes the working document. You can undo it. Your original file stays unchanged." confirmLabel="Delete pages" onCancel={() => setConfirmDelete(false)} onConfirm={() => { setConfirmDelete(false); void change({ kind: 'delete', pages: selected }); }} />}
    {splitOpen && <SplitDialog pageCount={document.pages.length} busy={busy} split={split} close={() => setSplitOpen(false)} />}
    {cropTarget && <CropDialog pages={cropTarget.pages} busy={busy} crop={insets => crop({ id: cropTarget.id, revision: cropTarget.revision, pages: cropTarget.pages.map(page => page.page) }, insets)} close={() => setCropTarget(null)} />}
  </section>;
}
