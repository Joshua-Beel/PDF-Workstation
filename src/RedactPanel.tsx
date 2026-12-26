import { Fragment, useEffect, useState } from 'react';
import { cancelRedaction, redactionProgress, type RedactionProgress, type RedactionReview } from './bridge';
import { parsePageRange, type DocumentInfo } from './model';
import { applyToPages, EDGE_WARNING, markCount, markedPages, NO_MARKS, pageList, removeMark, SEARCHABLE_NOTE, suggestedRedactionName, WIDTH_WARNING, type RedactionDraft } from './redaction';
import s from './RedactPanel.module.css';

const megabytes = (bytes: number) => `${Math.max(1, Math.round(bytes / 1048576)).toLocaleString('en-US')} MB`;
const areas = (count: number) => `${count} ${count === 1 ? 'area' : 'areas'}`;

function progressText({ phase, pagesDone, pageCount, bytesWritten, projectedBytes }: RedactionProgress) {
  if (phase === 'reviewing') return `Looking at the marked pages: ${pagesDone} of ${pageCount}`;
  if (phase === 'checking') return `Checking the copy: page ${pagesDone} of ${pageCount}`;
  if (phase === 'saving') return 'Saving the copy…';
  return `Redacting: page ${pagesDone} of ${pageCount} · ${megabytes(bytesWritten)} written${projectedBytes === null ? '' : `, about ${megabytes(projectedBytes)} expected`}`;
}

/** `review` is null until the marks as they are now have been looked at. `textFailure` says why the last try had no text; then nothing was saved. `apply` takes null for pictures only, otherwise the pages to leave without text. */
export default function RedactPanel({ document, draft, page, busy, review, textFailure, startReview, back, change, go, apply, close }: { document: DocumentInfo; draft: RedactionDraft; page: number; busy: boolean; review: RedactionReview | null; textFailure: string; startReview: () => void; back: () => void; change: (draft: RedactionDraft) => void; go: (page: number) => void; apply: (searchable: number[] | null) => void; close: () => void }) {
  const reviewing = review !== null;
  const [searchable, setSearchable] = useState(true);
  const [edgesSeen, setEdgesSeen] = useState(false);
  const [leaveLarge, setLeaveLarge] = useState(false);
  useEffect(() => { setEdgesSeen(false); setLeaveLarge(false); }, [review]);
  const [range, setRange] = useState('');
  const [rangeError, setRangeError] = useState('');
  const [progress, setProgress] = useState<RedactionProgress | null>(null);
  const [cancelling, setCancelling] = useState(false);
  useEffect(() => {
    if (!busy) return;
    let current = true;
    const poll = () => { redactionProgress().then(value => { if (current) setProgress(value); }, () => undefined); };
    const timer = setInterval(poll, 400);
    return () => { current = false; clearInterval(timer); setProgress(null); setCancelling(false); };
  }, [busy]);

  const marked = markedPages(draft), total = markCount(draft), marks = draft.pages[page] ?? NO_MARKS;
  const unmarked = document.pages.map((_, index) => index).filter(index => !marked.includes(index));
  // The page whose areas are open in the list. A short last page can be on screen without ever being the current page.
  const [opened, setOpened] = useState<number | null>(null);
  const listed = !reviewing && opened !== null && opened !== page ? draft.pages[opened] ?? NO_MARKS : NO_MARKS;
  const repeat = (from: number, index: number) => {
    try { change(applyToPages(draft, document, from, index, range.trim() ? parsePageRange(range, document.pages.length) : document.pages.map((_, target) => target))); setRangeError(''); }
    catch (reason) { setRangeError(reason instanceof Error ? reason.message : String(reason)); }
  };
  const areaRows = (from: number, marks: typeof NO_MARKS, of: string) => marks.map((_, index) => <div key={`${from}:${index}`}><span>Area {index + 1}{of}</span><span className={s.row}><button aria-label={`Repeat area ${index + 1}${of} on pages`} onClick={() => repeat(from, index)} disabled={busy || document.pages.length < 2}>Repeat</button><button aria-label={`Remove area ${index + 1}${of}`} onClick={() => change(removeMark(draft, from, index))} disabled={busy}>Remove</button></span></div>);
  const pages = <div className={s.list} aria-label="Marked pages">
    {!marked.length ? <p>No areas marked yet.</p> : marked.map(index => <Fragment key={index}><div><span>Page {index + 1} · {areas(draft.pages[index].length)}</span><button aria-label={`Show page ${index + 1}`} onClick={() => { setOpened(index); go(index); }} disabled={busy || index === page}>{index === page ? 'Shown' : 'Show'}</button></div>{index === opened && areaRows(index, listed, ` of page ${index + 1}`)}</Fragment>)}
  </div>;
  const notes = <>
    {!!marked.length && <p role="note">{unmarked.length ? <><strong>Pages without marks keep everything visible:</strong> {pageList(unmarked)}.</> : 'Every page has at least one marked area. Everything outside the areas stays visible.'}</p>}
    {!!draft.skipped.length && <p role="note"><strong>Skipped when an area was repeated:</strong> {pageList(draft.skipped)}.</p>}
  </>;

  const withText = !!review?.textAvailable && searchable;
  const noText = !!review && (!!review.tooLarge.length || !!review.unclear.length);
  const ready = !!review && (!review.edges.length || edgesSeen);
  const edges = !!review?.edges.length && <div className={s.warning} role="group" aria-label="Boxes to check">
    {review.edges.map(({ page: at, mark }) => <div key={`${at}:${mark}`} className={s.edge}><span><strong>Page {at + 1}, area {mark + 1}:</strong> {EDGE_WARNING}</span><button aria-label={`Look at area ${mark + 1} of page ${at + 1}`} onClick={() => go(at)} disabled={busy || at === page}>{at === page ? 'Shown' : 'Show'}</button></div>)}
    <label className={s.check}><input type="checkbox" checked={edgesSeen} onChange={event => setEdgesSeen(event.target.checked)} disabled={busy} />I looked at these boxes</label>
  </div>;
  const text = review && (review.textAvailable ? <>
    <label className={s.check}><input type="checkbox" checked={searchable} onChange={event => setSearchable(event.target.checked)} disabled={busy} />Make the copy searchable</label>
    {searchable && <p role="note">{SEARCHABLE_NOTE} Lines touched by a box are left out of the searchable text. Part of a word can still remain, for example on another line or in tilted text. Anything outside a box stays visible and may be searchable. Make sure each box covers the whole word.</p>}
    {searchable && noText && <div className={s.warning} role="group" aria-label="Pages without searchable text">{!!review.tooLarge.length && <p>Too large to be made searchable: page {pageList(review.tooLarge)}.</p>}{!!review.unclear.length && <p>Too tilted or too dark to be made searchable safely: page {pageList(review.unclear)}.</p>}<label className={s.check}><input type="checkbox" checked={leaveLarge} onChange={event => setLeaveLarge(event.target.checked)} disabled={busy} />Leave these pages as pictures without text</label></div>}
  </> : <p role="note">The copy will not be searchable: text recognition is not available in this build.</p>);

  return <aside className={s.panel} aria-label="Redact a PDF">
    <div className={s.heading}><h2>{reviewing ? 'Review redaction' : 'Redact a PDF'}</h2><button aria-label="Close redaction" onClick={close} disabled={busy}>×</button></div>
    {reviewing ? <>
      <p>{areas(total)} on {marked.length} of {document.pages.length} {document.pages.length === 1 ? 'page' : 'pages'}. Look at each marked page before you create the copy.</p>
      {pages}{edges}{notes}{text}
      <p role="note">Suggested filename: <strong>{suggestedRedactionName(document.name)}</strong>. If the name itself gives something away, change it in the next step.</p>
    </> : <>
      <p>Go to a page and drag rectangles over what must go. The new copy holds one picture per page at 150 DPI, with the marked areas black.</p>
      <h3>Page {page + 1}</h3>
      <div className={s.list} aria-label="Areas on this page">
        {!marks.length ? <p>No areas on this page.</p> : areaRows(page, marks, '')}
      </div>
      {!!(marks.length || listed.length) && document.pages.length > 1 && <label>Repeat at the same position on pages<input autoComplete="off" value={range} placeholder="All pages, or 1-3, 5" onChange={event => setRange(event.target.value)} disabled={busy} /></label>}
      {rangeError && <p className={s.warning} role="alert">{rangeError}</p>}
      <h3>All marked pages</h3>
      {pages}{notes}
    </>}
    {draft.notice && <p className={s.warning} role="status">{draft.notice}</p>}
    <p className={s.warning} role="note">{WIDTH_WARNING}</p>
    <p className={s.warning} role="note"><strong>The new copy loses {withText ? 'the original text' : 'searchable text'}, vectors, forms, annotations, metadata, bookmarks, and attachments.</strong> Your source PDF stays unchanged.</p>
    {reviewing && textFailure && <div className={s.warning} role="alert"><p>The copy could not be made searchable. {textFailure} Nothing was saved.</p><button className={s.plain} onClick={() => apply(null)} disabled={busy || !total || !ready}>Create a copy without searchable text…</button></div>}
    {busy && progress && <div role="status" className={s.progress}><progress max={progress.pageCount || 1} value={progress.phase === 'saving' ? progress.pageCount || 1 : progress.pagesDone} aria-label="Redaction progress" /><p>{progressText(progress)}</p><button onClick={() => { setCancelling(true); void cancelRedaction().catch(() => setCancelling(false)); }} disabled={cancelling}>{cancelling ? 'Cancelling…' : 'Cancel'}</button></div>}
    <div className={s.actions}>{reviewing
      ? <><button onClick={back} disabled={busy}>Back</button><button className={s.apply} onClick={() => apply(withText ? review.tooLarge : null)} disabled={busy || !total || !ready || withText && noText && !leaveLarge}>{busy ? 'Creating copy…' : 'Create redacted copy…'}</button></>
      : <><button onClick={() => change({ ...draft, pages: {}, skipped: [], notice: '' })} disabled={busy || !total}>Clear all</button><button className={s.apply} onClick={() => { change({ ...draft, notice: '' }); startReview(); }} disabled={busy || !total}>{busy ? 'Looking…' : 'Review…'}</button></>}</div>
  </aside>;
}
