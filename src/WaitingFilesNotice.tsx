import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import type { WaitingFile } from './waitingFilesBridge';
import s from './Workspace.module.css';

/** A file that opens at once needs no notice. */
const SHOW_AFTER = 600;

export function waitingText(files: WaitingFile[], reading = false): string {
  const names = files.map(file => file.name).join(', ');
  return files.length === 1
    ? `1 PDF from Windows is waiting: ${names}. It opens ${reading ? 'as soon as it can be read' : 'when you finish what you are doing'}.`
    : `${files.length} PDFs from Windows are waiting: ${names}. They open ${reading ? 'as soon as they can be read' : 'when you finish what you are doing'}.`;
}

/** Says what waits, and cancels it. Inside an open dialog while there is one, because the page behind it cannot be used. */
export default function WaitingFilesNotice({ files, reading, cancel }: { files: WaitingFile[]; reading: boolean; cancel: () => void }) {
  const [shown, setShown] = useState(false);
  const [dialog, setDialog] = useState<Element | null>(null);
  const some = files.length > 0;
  useEffect(() => {
    if (!some) { setShown(false); setDialog(null); return; }
    const look = () => { const open = globalThis.document?.querySelectorAll?.('dialog[open]'); setDialog(open?.length ? open[open.length - 1] : null); };
    look();
    const timer = setTimeout(() => setShown(true), SHOW_AFTER);
    const looking = setInterval(look, 250);
    return () => { clearTimeout(timer); clearInterval(looking); };
  }, [some]);
  if (!some) return null;
  // The live region is there before its text, so that a screen reader announces it.
  const notice = <div className={!shown ? undefined : dialog ? `${s.banner} ${s.waitingInDialog}` : s.banner} data-pen-passthrough="">
    <span role="status">{shown ? waitingText(files, reading) : ''}</span>
    {shown && <button type="button" onClick={cancel}>{files.length === 1 ? 'Do not open it' : 'Do not open them'}</button>}
  </div>;
  return dialog ? createPortal(notice, dialog) : notice;
}
