import { ShieldAlert } from 'lucide-react';
import { NO_CRASH_RECOVERY, PARTLY_NO_CRASH_RECOVERY } from './recoveryNotices';

export const NoCrashRecoveryMark = ({ className, partly }: { className: string; partly: boolean }) => <span className={className} role="img" aria-label={partly ? PARTLY_NO_CRASH_RECOVERY : NO_CRASH_RECOVERY} title={partly ? PARTLY_NO_CRASH_RECOVERY : NO_CRASH_RECOVERY}><ShieldAlert size={14} /></span>;

/** Always mounted, so a screen reader hears it change: the notice of the PDF on screen, and the names of the others. */
export default function NoCrashRecoveryStatus({ notice, others, partly, className, hiddenClassName }: { notice?: string; others: string[]; partly: string[]; className: string; hiddenClassName: string }) {
  return <div aria-live="polite" aria-atomic="true">
    {notice && <div className={className} data-no-crash-recovery data-pen-passthrough=""><span>{notice}</span></div>}
    {others.length > 0 && <span className={hiddenClassName}>{`${NO_CRASH_RECOVERY}: ${others.join(', ')}`}</span>}
    {partly.length > 0 && <span className={hiddenClassName}>{`${PARTLY_NO_CRASH_RECOVERY}: ${partly.join(', ')}`}</span>}
  </div>;
}
