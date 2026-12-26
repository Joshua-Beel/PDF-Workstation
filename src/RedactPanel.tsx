import { Fragment, useEffect, useState } from 'react';
import { cancelRedaction, redactionProgress, type RedactionProgress } from './bridge';
import { parsePageRange, type DocumentInfo } from './model';
import { applyToPages, markCount, markedPages, NO_MARKS, pageList, removeMark, suggestedRedactionName, WIDTH_WARNING, type RedactionDraft } from './redaction';
import s from './RedactPanel.module.css';

const megabytes = (bytes: number) => `${Math.max(1, Math.round(bytes / 1048576)).toLocaleString('en-US')} MB`;
const areas = (count: number) => `${count} ${count === 1 ? 'area' : 'areas'}`;

function progressText({ phase, pagesDone, pageCount, bytesWritten, projectedBytes }: RedactionProgress) {
  if (phase === 'checking') return `Checking the copy: page ${pagesDone} of ${pageCount}`;
  if (phase === 'saving') return 'Saving the copy…';
  return `Redacting: page ${pagesDone} of ${pageCount} · ${megabytes(bytesWritten)} written${projectedBytes === null ? '' : `, about ${megabytes(projectedBytes)} expected`}`;
}

export default function RedactPanel({ document, draft, page, busy, change, go, apply, close }: { document: DocumentInfo; draft: RedactionDraft; page: number; busy: boolean; change: (draft: RedactionDraft) => void; go: (page: number) => void; apply: () => void; close: () => void }) {
  const [reviewing, setReviewing] = useState(false);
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

  return <aside className={s.panel} aria-label="Redact a PDF">
    <div className={s.heading}><h2>{reviewing ? 'Review redaction' : 'Redact a PDF'}</h2><button aria-label="Close redaction" onClick={close} disabled={busy}>×</button></div>
    {reviewing ? <>
      <p>{areas(total)} on {marked.length} of {document.pages.length} {document.pages.length === 1 ? 'page' : 'pages'}. Look at each marked page before you create the copy.</p>
      {pages}{notes}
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
    <p className={s.warning} role="note"><strong>The new copy loses searchable text, vectors, forms, annotations, metadata, bookmarks, and attachments.</strong> Your source PDF stays unchanged.</p>
    {busy && progress && <div role="status" className={s.progress}><progress max={progress.pageCount || 1} value={progress.phase === 'saving' ? progress.pageCount || 1 : progress.pagesDone} aria-label="Redaction progress" /><p>{progressText(progress)}</p><button onClick={() => { setCancelling(true); void cancelRedaction().catch(() => setCancelling(false)); }} disabled={cancelling}>{cancelling ? 'Cancelling…' : 'Cancel'}</button></div>}
    <div className={s.actions}>{reviewing
      ? <><button onClick={() => setReviewing(false)} disabled={busy}>Back</button><button className={s.apply} onClick={apply} disabled={busy || !total}>{busy ? 'Creating copy…' : 'Create redacted copy…'}</button></>
      : <><button onClick={() => change({ ...draft, pages: {}, skipped: [], notice: '' })} disabled={busy || !total}>Clear all</button><button className={s.apply} onClick={() => { change({ ...draft, notice: '' }); setReviewing(true); }} disabled={busy || !total}>Review…</button></>}</div>
  </aside>;
}
