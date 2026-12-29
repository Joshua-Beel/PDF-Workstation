import { useEffect, useRef, useState, type KeyboardEvent, type RefObject, type SyntheticEvent } from 'react';
import ConfirmDialog from './ConfirmDialog';
import { restoreModalFocus } from './modalFocus';

/**
 * For a dialog that holds typed work: leaving it asks first when something was changed. Escape is taken at the key
 * press, because a browser may close a dialog by itself on a second Escape whose `cancel` was refused before.
 */
export function useDiscardQuestion({ dialog, changed, working, close, title, message, confirmLabel }: { dialog: RefObject<HTMLDialogElement>; changed: boolean; working: boolean; close: () => void; title: string; message: string; confirmLabel: string }) {
  const [asking, setAsking] = useState(false);
  const from = useRef<HTMLElement | null>(null);
  const leave = () => {
    if (working) return;
    if (!changed) { close(); return; }
    from.current = typeof document === 'undefined' ? null : document.activeElement as HTMLElement | null;
    setAsking(true);
  };
  // The question is gone by now, so the field or button that was left can take focus again.
  useEffect(() => { if (!asking && from.current) { restoreModalFocus(from.current, dialog.current); from.current = null; } }, [asking]);
  return {
    leave,
    escape: {
      onCancel: (event: SyntheticEvent) => { event.preventDefault(); leave(); },
      onKeyDown: (event: KeyboardEvent) => {
        if (event.key !== 'Escape' || event.nativeEvent?.isComposing) return;
        event.preventDefault();
        if (!event.repeat) leave();
      },
    },
    question: asking ? <ConfirmDialog title={title} message={message} confirmLabel={confirmLabel} onCancel={() => setAsking(false)} onConfirm={() => { setAsking(false); close(); }} /> : null,
  };
}
