import { useCallback, useEffect, useRef, useState } from 'react';
import { cancelSearchableKeep, discardSearchableKeep, dismissSearchableKeep, pauseSearchableKeep, resumeSearchableKeep, searchableKeepStatus, type SearchableKeepJob, type SearchableKeepSummary, type SearchableKept, type SearchableKeepStatus } from './bridge';
import d from './CombineDialog.module.css';
import s from './LargeOcrPanel.module.css';
import k from './SearchableKeep.module.css';

export type SearchableKeepApi = {
  status: () => Promise<SearchableKeepStatus>;
  resume: (id: string, name: string | null) => Promise<SearchableKeepStatus | null>;
  pause: () => Promise<SearchableKeepStatus>;
  cancel: () => Promise<SearchableKeepStatus>;
  dismiss: () => Promise<SearchableKeepStatus>;
  discard: (id: string) => Promise<SearchableKeepStatus>;
};

const defaultApi: SearchableKeepApi = { status: () => searchableKeepStatus(), resume: (id, name) => resumeSearchableKeep(id, name), pause: () => pauseSearchableKeep(), cancel: () => cancelSearchableKeep(), dismiss: () => dismissSearchableKeep(), discard: id => discardSearchableKeep(id) };

const message = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);
const phases = { reading: 'Reading pages', writing: 'Adding the text', checking: 'Checking the copy', saving: 'Saving' };

export function age(takenAt: number | null, now: number): string {
  if (takenAt === null) return '';
  const days = Math.floor((now / 1000 - takenAt) / 86_400);
  return days < 1 ? 'from today' : days === 1 ? 'from yesterday' : `from ${days} days ago`;
}

export function SearchableKeepDialog({ start, close }: { start: () => Promise<boolean>; close: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [working, setWorking] = useState(false), [error, setError] = useState('');
  useEffect(() => { dialog.current?.showModal(); }, []);
  const submit = async () => {
    setWorking(true); setError('');
    try { if (await start()) close(); }
    catch (reason) { setError(message(reason)); }
    finally { setWorking(false); }
  };
  return <dialog ref={dialog} className={d.dialog} aria-labelledby="searchable-keep-title" onCancel={event => { event.preventDefault(); if (!working) close(); }}>
    <h2 id="searchable-keep-title">Make a searchable copy</h2>
    <p>Saves a new copy that keeps the pages as they are and adds invisible text to scanned words, using the local English OCR engine. Bookmarks, links, comments, forms and attachments are kept. The document you have open is not changed, and changes you make after starting are not in the copy.</p>
    <p className={d.preview}>This is not a redaction: hidden, covered and cropped-away content stays in the copy. To remove content, use Redact. If you are making a redacted copy, choose searchable text there instead of running OCR on it later.</p>
    <p className={d.preview}>Scripts and open actions in the document are kept; the flattened picture copy removes them. In a tagged document the added text is not tagged.</p>
    <p className={d.preview}>While the copy is being made or is paused, this computer keeps a full copy of the document, unsaved edits included. That kept copy is encrypted for your Windows account; the document's name and the chosen file's path are not, and neither is the finished file while it is written to the chosen folder. After a crash, a whole unencrypted copy may be left there, readable by others if the folder is shared, until the app next starts. A paused copy is not a backup: a Windows password reset or a new profile may make it unreadable. It is deleted when the copy is saved or discarded. A paused one is deleted when the app next starts after 7 days.</p>
    {error && <p role="alert">{error}</p>}{working && <p role="status">Choosing a file and taking the document…</p>}
    <div className={d.actions}><button disabled={working} onClick={close}>Close</button><button className={d.confirm} disabled={working} onClick={() => void submit()}>Choose file and start</button></div>
  </dialog>;
}

function summaryText(summary: SearchableKeepSummary): string {
  const named = summary.notDone.map(page => `page ${page.page + 1} (${page.reason})`).join(', ');
  const more = summary.notDoneCount - summary.notDone.length;
  return `${summary.withText.toLocaleString()} of ${summary.pages.toLocaleString()} pages received searchable text.`
    + (summary.notDoneCount ? ` No text was added to ${named}${more > 0 ? `, and ${more.toLocaleString()} more` : ''}.` : '')
    + (summary.leftOutWords ? ` ${summary.leftOutWords.toLocaleString()} covered or marked ${summary.leftOutWords === 1 ? 'word was' : 'words were'} left out.` : '');
}

export default function SearchableKeepPanel({ refresh, openCopy, api = defaultApi, now = Date.now }: { refresh: number; openCopy: (path: string) => void; api?: SearchableKeepApi; now?: () => number }) {
  const [status, setStatus] = useState<SearchableKeepStatus | null>(null);
  const [error, setError] = useState('');
  const [hidden, setHidden] = useState(false);
  // What a Discard button has asked about and not yet been told to do.
  const [asking, setAsking] = useState<string | null>(null);
  // A failed query is silent only while no copy has been started or found: not for someone who never used this.
  const atStart = useRef(refresh);
  const quiet = useRef(true);
  quiet.current = refresh === atStart.current && !status?.job && !status?.kept.length;
  const poll = useCallback(async () => {
    try { setStatus(await api.status()); } catch (reason) { if (!quiet.current) setError(message(reason)); }
  }, [api]);
  const job = status?.job ?? null;
  const running = job?.progress.state === 'running';
  useEffect(() => {
    void poll();
    if (!running) return;
    const timer = setInterval(() => void poll(), 700);
    return () => clearInterval(timer);
  }, [poll, refresh, running]);
  // Another window may have finished a copy, or let one go, while this one was in the background.
  useEffect(() => {
    const read = () => void poll();
    window.addEventListener('focus', read);
    return () => window.removeEventListener('focus', read);
  }, [poll]);
  // A copy that has just paused is in the list again, whatever was said to the list before.
  const state = job?.progress.state;
  useEffect(() => { if (state === 'paused') setHidden(false); }, [state]);
  const act = async (action: () => Promise<SearchableKeepStatus | null>) => {
    setError(''); setAsking(null);
    try { const next = await action(); if (next) setStatus(next); }
    catch (reason) { setError(message(reason)); void poll(); }
  };
  // A paused job is offered in the list, with its reason above it.
  const kept = (status?.kept ?? []).filter(entry => !running || entry.id !== job?.id);
  if (!job && !kept.length && !error) return null;

  const body = (current: SearchableKeepJob) => {
    const progress = current.progress;
    if (progress.state === 'running') return <>
      <p>Searchable copy of <strong>{current.sourceName || 'this document'}</strong>: {progress.phase ? phases[progress.phase] : 'Starting'}{progress.phase === 'reading' || progress.phase === 'checking' ? ` — ${progress.done.toLocaleString()} of ${progress.total.toLocaleString()} pages` : ''}…</p>
      <progress max={progress.total || 1} value={progress.done} aria-label="Searchable copy progress" />
      {asking === 'running'
        ? <Ask yes={() => void act(api.cancel)} no={() => setAsking(null)} />
        : <div className={s.actions}><button onClick={() => void act(api.pause)}>Pause</button><button onClick={() => setAsking('running')}>Cancel and discard</button></div>}
    </>;
    const close = <button onClick={() => void act(api.dismiss)}>Close</button>;
    if (progress.state === 'saved') return <><p>Saved <strong>{current.destination}</strong>. {summaryText(progress.summary)}</p><div className={s.actions}><button onClick={() => openCopy(current.destination)}>Open copy</button>{close}</div></>;
    const text = progress.state === 'paused' ? (progress.reason === 'Paused.' ? 'Paused.' : `Paused: ${progress.reason}`) : progress.state === 'failed' ? `No copy was saved. ${progress.reason}` : `Cancelled. No file was saved. ${progress.note ?? ''}`;
    return <><p>{text}</p><div className={s.actions}>{close}</div></>;
  };

  return <section className={`${s.panel} ${k.panel}`} aria-label="Searchable copy">
    {job && body(job)}
    {kept.length > 0 && (hidden
      ? <div className={s.actions}><button onClick={() => { setHidden(false); void poll(); }}>Unfinished searchable copies ({kept.length})</button></div>
      : <>
        <p>Unfinished searchable copies. Each is deleted when the app starts after {status!.keptDays} days.</p>
        <ul className={k.list}>{kept.map(entry => <KeptRow key={entry.id} entry={entry} busy={running} now={now()} act={act} api={api} asking={asking === entry.id} ask={setAsking} />)}</ul>
        <div className={s.actions}><button onClick={() => setHidden(true)}>Not now</button></div>
      </>)}
    {error && <><p role="alert">{error}</p>{!job && !kept.length && <div className={s.actions}><button onClick={() => setError('')}>Close</button></div>}</>}
  </section>;
}

function Ask({ yes, no }: { yes: () => void; no: () => void }) {
  return <>
    <p role="alert">Discard this searchable copy? The pages read so far are deleted.</p>
    <div className={s.actions}><button onClick={no}>Keep it</button><button onClick={yes}>Discard it</button></div>
  </>;
}

function KeptRow({ entry, busy, now, act, api, asking, ask }: { entry: SearchableKept; busy: boolean; now: number; act: (action: () => Promise<SearchableKeepStatus | null>) => Promise<void>; api: SearchableKeepApi; asking: boolean; ask: (id: string | null) => void }) {
  const usable = entry.sourceName !== null;
  const name = entry.sourceName ?? (entry.tryAgain ? 'Could not be read just now; it is kept' : 'Damaged or from another version');
  return <li>
    <span><strong>{name}</strong> {age(entry.takenAt, now)}</span>
    {asking ? <Ask yes={() => void act(() => api.discard(entry.id))} no={() => ask(null)} /> : <span className={s.actions}>
      {entry.tryAgain && <button onClick={() => void act(api.status)}>Try again</button>}
      {usable && <button disabled={busy} onClick={() => void act(() => api.resume(entry.id, null))}>Continue</button>}
      {usable && <button disabled={busy} onClick={() => void act(() => api.resume(entry.id, entry.sourceName))}>Continue to another file…</button>}
      <button onClick={() => ask(entry.id)}>Discard</button>
    </span>}
  </li>;
}
