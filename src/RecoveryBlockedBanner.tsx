import { useState } from 'react';
import ConfirmDialog from './ConfirmDialog';
import { SET_ASIDE_CONFIRMATION } from './recoveryNotices';

export default function RecoveryBlockedBanner({ notice, busy, className, setAside, showFolder }: { notice: string; busy: boolean; className: string; setAside: () => void; showFolder: () => void }) {
  const [confirming, setConfirming] = useState(false);
  return <div className={className} role="status" data-pen-passthrough="">
    <span>{notice}</span>
    <span>
      <button disabled={busy} onClick={() => setConfirming(true)}>Set aside…</button>{' '}
      <button disabled={busy} onClick={showFolder}>Show quarantine folder</button>
    </span>
    {confirming && <ConfirmDialog title={SET_ASIDE_CONFIRMATION.title} message={SET_ASIDE_CONFIRMATION.message} confirmLabel={SET_ASIDE_CONFIRMATION.confirmLabel} onCancel={() => setConfirming(false)} onConfirm={() => { setConfirming(false); setAside(); }} />}
  </div>;
}
