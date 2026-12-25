/** The keys that reload the page in WebView2: F5 and Ctrl+R, with or without Shift. */
export const isReload = (event: Pick<KeyboardEvent, 'key' | 'ctrlKey' | 'metaKey' | 'altKey'>) => event.key === 'F5' || event.key === 'BrowserRefresh' || ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === 'r');

const writable = (target: EventTarget | null) => !!(target as Element | null)?.closest?.('input,textarea,[contenteditable="true"]');
const selected = (target: EventTarget | null) => {
  const selection = globalThis.getSelection?.();
  return !!selection && !selection.isCollapsed && !!target && selection.containsNode(target as Node, true);
};

/**
 * Stops the page from reloading. A reload would close every tab and drop typed text and drawings without a question.
 * The page's right-click menu has a Refresh entry, so it opens only on a text field or on selected text.
 */
export function blockReload(page: Pick<Window, 'addEventListener' | 'removeEventListener'>) {
  const key = (event: KeyboardEvent) => { if (isReload(event)) { event.preventDefault(); event.stopPropagation(); } };
  const menu = (event: MouseEvent) => { if (!writable(event.target) && !selected(event.target)) event.preventDefault(); };
  page.addEventListener('keydown', key, true);
  page.addEventListener('contextmenu', menu, true);
  return () => { page.removeEventListener('keydown', key, true); page.removeEventListener('contextmenu', menu, true); };
}
