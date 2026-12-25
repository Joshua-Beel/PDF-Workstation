import { useEffect, useRef, useState } from 'react';
import { documentAttachments, saveAttachment, type AttachmentInfo, type AttachmentList } from './bridge';
import type { DocumentInfo } from './model';
import s from './SearchPanel.module.css';
import a from './AttachmentsPanel.module.css';

export const describeSize = (bytes: number) => {
  if (bytes < 1024) return bytes === 1 ? '1 byte' : `${bytes} bytes`;
  const megabytes = bytes / (1024 * 1024);
  return megabytes < 0.95 ? `${Math.max(1, Math.round(bytes / 1024))} KB` : `${megabytes.toFixed(1)} MB`;
};
const details = (item: AttachmentInfo) => [
  item.extension ? `Type: .${item.extension}` : 'Type: none',
  item.size === null ? 'Size: unknown' : `Size: ${describeSize(item.size)}${item.sizeStated ? ' (stated by the PDF)' : ''}`,
  item.modified && `Modified: ${item.modified}`,
  item.page !== null && `On page ${item.page + 1}`,
].filter(Boolean).join(' · ');

export default function AttachmentsPanel({ document, blocked = false, close, onBusy, onClosedResult }: { document: DocumentInfo; blocked?: boolean; close: () => void; onBusy?: (busy: boolean) => void; onClosedResult?: (message: string, failed: boolean) => void }) {
  const [list, setList] = useState<AttachmentList | null>(null);
  const [error, setError] = useState('');
  const [status, setStatus] = useState('');
  const [saving, setSaving] = useState(false);
  const working = useRef(false);
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);

  useEffect(() => {
    let disposed = false;
    setList(null); setError(''); setStatus('');
    documentAttachments(document.id, document.revision)
      .then(result => { if (!disposed) setList(result); })
      .catch(reason => { if (!disposed) setError(String(reason)); });
    return () => { disposed = true; };
  }, [document.id, document.revision]);

  const save = async (item: AttachmentInfo) => {
    if (working.current || blocked) return;
    working.current = true; setSaving(true); setStatus(''); setError(''); onBusy?.(true);
    try {
      const saved = await saveAttachment(document.id, document.revision, item.id);
      if (!saved) return;
      const message = [
        `Saved ${saved.fileName} (${describeSize(saved.bytes)}).`,
        saved.marked ? 'Windows will treat it as a file from the internet.' : 'This drive cannot mark files as coming from the internet, so Windows may not warn you when the file is opened.',
        saved.statedBytes !== null && `The PDF gave a different size (${describeSize(saved.statedBytes)}).`,
      ].filter(Boolean).join(' ');
      if (mounted.current) setStatus(message); else onClosedResult?.(message, false);
    } catch (reason) { if (mounted.current) setError(String(reason)); else onClosedResult?.(String(reason), true); }
    finally { working.current = false; if (mounted.current) setSaving(false); onBusy?.(false); }
  };

  return <aside className={s.panel} aria-label="Attachments">
    <div className={s.heading}><h2>Attachments</h2><button aria-label="Close attachments" onClick={close}>×</button></div>
    {error && <p role="alert">{error}</p>}
    {!list && !error && <p role="status">Loading attachments…</p>}
    {list && !list.items.length && <p>This document has no attachments.</p>}
    {!!list?.items.length && <p role="note">Attachments can carry harmful content. Save only files you expect from someone you trust.</p>}
    {list?.truncated && <p role="note">This document has more attachments than can be shown here.</p>}
    {status && <p role="status">{status}</p>}
    {!!list?.items.length && <ul className={a.items} aria-label="Attached files">{list.items.map(item => <li key={item.id}>
      <p className={a.name}><bdi>{item.name}</bdi></p>
      <p>{details(item)}</p>
      {item.description && <p className={a.description}><bdi>{item.description}</bdi></p>}
      {item.risky && <p className={a.warning}>This type of file can run programs or change settings on your computer, or can hold files that do.</p>}
      {item.unavailable ? <p>{item.unavailable}</p>
        : <button type="button" aria-label={`Save attachment ${item.name} as`} disabled={saving || blocked} onClick={() => void save(item)}>Save attachment as…</button>}
    </li>)}</ul>}
  </aside>;
}
