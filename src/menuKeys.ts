import { useEffect, useRef, type KeyboardEvent, type RefObject } from 'react';

const items = (menu: HTMLElement) => Array.from(menu.querySelectorAll?.<HTMLButtonElement>('button:not(:disabled)') ?? []);

/** The index to focus after a menu navigation key, or null when the key is not one. */
export function menuStep(key: string, current: number, count: number): number | null {
  if (!count) return null;
  if (key === 'Home') return 0;
  if (key === 'End') return count - 1;
  if (key === 'ArrowDown') return current < 0 ? 0 : (current + 1) % count;
  if (key === 'ArrowUp') return current < 0 ? count - 1 : (current - 1 + count) % count;
  return null;
}

/**
 * Keyboard handling for the app Menu. Focus moves to the first enabled item on open and back to the
 * Menu button when the menu closes without something else (such as a dialog) taking it.
 */
export function useMenuKeys(open: boolean, button: RefObject<HTMLButtonElement | null>) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const menu = ref.current;
    if (!open || !menu) return;
    items(menu)[0]?.focus();
    return () => {
      if (typeof document === 'undefined') return;
      const active = document.activeElement;
      if (!active || active === document.body || menu.contains(active)) button.current?.focus();
    };
  }, [open, button]);
  const onKeyDown = (event: KeyboardEvent) => {
    if (!ref.current) return;
    const enabled = items(ref.current);
    const next = menuStep(event.key, enabled.indexOf(document.activeElement as HTMLButtonElement), enabled.length);
    if (next === null) return;
    // Keep the arrows, Home and End from also turning pages behind the menu.
    event.preventDefault();
    event.stopPropagation();
    enabled[next].focus();
  };
  return { ref, onKeyDown };
}
