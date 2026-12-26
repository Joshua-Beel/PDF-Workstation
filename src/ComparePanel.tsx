import { useEffect, useRef, useState } from 'react';
import { cancelComparison, compareDocuments, comparisonProgress, type ComparisonProgress, type TextComparison } from './bridge';
import { comparisonSummary, limitNote, pageRange, pageStates, progressText } from './comparison';
import type { DocumentInfo } from './model';
import s from './RedactPanel.module.css';
import c from './ComparePanel.module.css';

type Result = { old: DocumentInfo; next: DocumentInfo; comparison: TextComparison };

/** Compares the text of two open PDFs. It only reads, so the rest of the app stays usable while it runs. */
export default function ComparePanel({ documents, activeId, blocked, waiting, show, close }: { documents: DocumentInfo[]; activeId: number | null; blocked: boolean; /** Says so and returns true while typed text would be left out. */ waiting?: () => boolean; show: (id: number, page: number) => void; close: () => void }) {
  const [newId, setNewId] = useState(() => (documents.find(document => document.id === activeId) ?? documents[0])?.id ?? -1);
  const [oldId, setOldId] = useState(() => documents.find(document => document.id !== newId)?.id ?? -1);
  const [result, setResult] = useState<Result | null>(null);
  const [error, setError] = useState('');
  const [running, setRunning] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [progress, setProgress] = useState<ComparisonProgress | null>(null);
  const job = useRef<{ cancelled: boolean } | null>(null);
  const panel = useRef<HTMLElement>(null);
  useEffect(() => { panel.current?.focus(); }, []);
  useEffect(() => () => { if (job.current) { job.current.cancelled = true; job.current = null; void cancelComparison().catch(() => undefined); } }, []);
  useEffect(() => {
    if (!running) return;
    let current = true;
    const timer = setInterval(() => { comparisonProgress().then(value => { if (current) setProgress(value); }, () => undefined); }, 400);
    return () => { current = false; clearInterval(timer); setProgress(null); };
  }, [running]);

  const open = (id: number) => documents.find(document => document.id === id);
  const unchanged = (document: DocumentInfo) => open(document.id)?.revision === document.revision;
  const stale = !!result && !(unchanged(result.old) && unchanged(result.next));
  useEffect(() => { if (stale) { setResult(null); setError('One of these files was changed or closed, so the result was discarded. Compare again.'); } }, [stale]);

  const choose = (set: (id: number) => void, value: string) => { set(Number(value)); setResult(null); setError(''); };
  const compare = async () => {
    const old = open(oldId), next = open(newId);
    if (job.current || blocked || waiting?.()) return;
    if (!old || !next || old.id === next.id) { setError('Choose two different open PDFs.'); return; }
    const mine = { cancelled: false };
    job.current = mine; setRunning(true); setResult(null); setError('');
    try {
      const comparison = await compareDocuments({ id: old.id, revision: old.revision }, { id: next.id, revision: next.revision });
      if (job.current === mine && !mine.cancelled) setResult({ old, next, comparison });
    } catch (reason) { if (job.current === mine && !mine.cancelled) setError(String(reason)); }
    finally { if (job.current === mine) { job.current = null; setRunning(false); setCancelling(false); } }
  };
  const cancel = () => {
    if (!job.current) return;
    job.current.cancelled = true; setCancelling(true);
    void cancelComparison().catch(() => { if (job.current) job.current.cancelled = false; setCancelling(false); });
  };

  const picker = (label: string, value: number, set: (id: number) => void) => <label>{label}<select aria-label={label} value={value} disabled={running} onChange={event => choose(set, event.target.value)}>{!open(value) && <option value={value}>Choose an open PDF</option>}{documents.map(document => <option key={document.id} value={document.id}>{document.name}{document.dirty ? ' *' : ''}</option>)}</select></label>;
  const shown = stale ? null : result;
  const states = shown && [['Old file', shown.old, shown.comparison.old], ['New file', shown.next, shown.comparison.new]] as const;
  return <aside ref={panel} tabIndex={-1} className={`${s.panel} ${c.panel}`} aria-label="Compare files">
    <div className={s.heading}><h2>Compare files</h2><button aria-label="Close compare" onClick={close}>×</button></div>
    <p>Compares the text of the pages in two open PDFs, with unsaved page changes and text typed with Fill &amp; Sign, typed signatures included. Comments, text boxes and other marks added on top, such as ticks, crosses, dots and drawn or picture signatures, are not compared. Nothing is saved or changed.</p>
    {picker('Old file', oldId, setOldId)}
    {picker('New file', newId, setNewId)}
    <div className={s.actions}>{running ? <button onClick={cancel} disabled={cancelling}>{cancelling ? 'Cancelling…' : 'Cancel'}</button> : <button className={s.apply} onClick={() => void compare()} disabled={blocked || documents.length < 2}>Compare text</button>}</div>
    <p className={c.summary} role="status">{running ? progressText(progress) : shown ? comparisonSummary(shown.comparison) : ''}</p>
    {error && <p className={s.warning} role="alert">{error}</p>}
    {shown && <>
      {limitNote(shown.comparison) && <p className={s.warning} role="note">{limitNote(shown.comparison)}</p>}
      {states!.map(([label, document, file]) => <p key={label}><strong>{label}:</strong> <bdi>{document.name}</bdi>. {file.unsaved && 'Its unsaved page changes are included, and so is text typed with Fill & Sign, but not unsaved comments, text boxes, ticks, crosses, dots, or drawn or picture signatures. '}{pageStates(file)}</p>)}
      <p role="note">A page can look different from the text stored in it. Check important pages yourself.</p>
      {shown.comparison.changeCount > shown.comparison.changes.length && <p role="note">Showing the first {shown.comparison.changes.length.toLocaleString('en-US')} of {shown.comparison.changeCount.toLocaleString('en-US')} differences.</p>}
      {!!shown.comparison.changes.length && <ol className={c.changes} aria-label="Text differences">{shown.comparison.changes.map((change, index) => <li key={index}>
        <strong>{!change.oldText ? 'Added' : !change.newText ? 'Removed' : 'Changed'}</strong>
        {change.before && <p className={c.context}>… <bdi>{change.before}</bdi></p>}
        {change.oldText && <p><span className={c.label}>Old:</span> <del><bdi>{change.oldText}</bdi></del></p>}
        {change.newText && <p><span className={c.label}>New:</span> <ins><bdi>{change.newText}</bdi></ins></p>}
        {change.after && <p className={c.context}><bdi>{change.after}</bdi> …</p>}
        {change.uncertain && <p>Pages that were not compared, or characters that could not be read, may be the reason.</p>}
        <span className={s.row}><button aria-label={`Difference ${index + 1}: show ${pageRange(change.oldPages)} of the old file`} disabled={blocked} onClick={() => show(shown.old.id, change.oldPages[0])}>Old, {pageRange(change.oldPages)}</button><button aria-label={`Difference ${index + 1}: show ${pageRange(change.newPages)} of the new file`} disabled={blocked} onClick={() => show(shown.next.id, change.newPages[0])}>New, {pageRange(change.newPages)}</button></span>
      </li>)}</ol>}
    </>}
  </aside>;
}
