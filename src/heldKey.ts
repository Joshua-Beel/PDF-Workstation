import { useEffect } from 'react';

/**
 * A held Enter or Space repeats, and the repeats go to whatever has focus by then. This drops every repeat that
 * reaches a control other than the one the key was first pressed on, so a key held on a Menu item cannot press the
 * dialog it opens or the button that gets focus back. Repeats on the same control still work, until the window loses
 * focus: the key may be released in another window, such as a file dialog.
 */
export function useHeldKeyGuard() {
  useEffect(() => {
    let first: { key: string; target: EventTarget | null } | null = null;
    const down = (event: KeyboardEvent) => {
      if (event.key !== 'Enter' && event.key !== ' ') return;
      if (!event.repeat) { first = { key: event.key, target: event.target }; return; }
      if (first?.key === event.key && first.target === event.target) return;
      event.preventDefault();
      event.stopPropagation();
    };
    const up = (event: KeyboardEvent) => { if (first?.key === event.key) first = null; };
    const forget = () => { first = null; };
    window.addEventListener('keydown', down, true);
    window.addEventListener('keyup', up, true);
    window.addEventListener('blur', forget);
    return () => { window.removeEventListener('keydown', down, true); window.removeEventListener('keyup', up, true); window.removeEventListener('blur', forget); };
  }, []);
}
