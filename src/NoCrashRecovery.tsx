import { ShieldAlert } from 'lucide-react';

export const NoCrashRecoveryMark = ({ className, label }: { className: string; label: string }) => <span className={className} role="img" aria-label={label} title={label}><ShieldAlert size={14} /></span>;

/** Always mounted, so a screen reader hears it change: the notice of the PDF on screen, and the names of the others under what their mark says. */
export default function NoCrashRecoveryStatus({ notice, others, className, hiddenClassName }: { notice?: string; others: { label: string; names: string[] }[]; className: string; hiddenClassName: string }) {
  return <div aria-live="polite" aria-atomic="true">
    {notice && <div className={className} data-no-crash-recovery data-pen-passthrough=""><span>{notice}</span></div>}
    {others.map(({ label, names }) => names.length > 0 && <span key={label} className={hiddenClassName}>{`${label}: ${names.join(', ')}`}</span>)}
  </div>;
}
