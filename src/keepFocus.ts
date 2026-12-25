import { useLayoutEffect, useRef } from 'react';

const focused = () => globalThis.document?.activeElement as HTMLElement | null | undefined;
const free = () => !focused() || focused() === globalThis.document?.body;

/**
 * While a change runs, `busy` disables or removes the control that started it, and the browser drops its focus. Once the
 * change to this document is done, focus goes back to that control, or to the document when it can no longer take it.
 * It never takes focus from anything that has it by then. `waiting` says that a page layer will take focus back itself
 * once the page is drawn again; the document must not have it until then, because arrow keys would scroll it.
 */
export function useKeepFocus(busy: boolean, id: number | undefined, revision: number | undefined, waiting: () => boolean) {
  const wasBusy = useRef(false);
  const start = useRef<{ element: HTMLElement; id: number | undefined; revision: number | undefined } | null>(null);
  // Read while rendering: once this render reaches the page, the control may be gone.
  if (busy && !wasBusy.current) { const element = focused(); start.current = element && !free() && !element.closest?.('dialog') ? { element, id, revision } : null; }
  wasBusy.current = busy;
  useLayoutEffect(() => {
    const from = start.current;
    if (busy || !from) return;
    start.current = null;
    if (from.id !== id || from.revision === revision) return;
    const timer = setTimeout(() => {
      if (!free()) return;
      if (from.element.isConnected && !from.element.matches(':disabled')) from.element.focus({ preventScroll: true });
      if (free() && !waiting()) globalThis.document?.querySelector<HTMLElement>('[aria-label="Document pages"]')?.focus({ preventScroll: true });
    }, 0);
    return () => clearTimeout(timer);
  }, [busy, id, revision]);
}
