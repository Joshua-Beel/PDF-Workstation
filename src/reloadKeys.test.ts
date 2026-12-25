import { afterEach, expect, it, vi } from 'vitest';
import { blockReload } from './reloadKeys';

afterEach(() => vi.unstubAllGlobals());
function page() {
  const listeners = new Map<string, { listener: (event: unknown) => void; capture: unknown }>();
  const stop = blockReload({ addEventListener: (type: string, listener: (event: unknown) => void, capture: unknown) => listeners.set(type, { listener, capture }), removeEventListener: (type: string) => listeners.delete(type) } as unknown as Window);
  const send = (type: string, event: object) => {
    const sent = { key: '', ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, target: null, preventDefault: vi.fn(), stopPropagation: vi.fn(), ...event };
    listeners.get(type)!.listener(sent);
    return sent.preventDefault.mock.calls.length > 0;
  };
  return { listeners, send, stop };
}

it('stops every key that reloads the page before anything else sees it, and no other key', () => {
  const { listeners, send, stop } = page();
  expect(listeners.get('keydown')!.capture).toBe(true);
  for (const event of [{ key: 'F5' }, { key: 'F5', ctrlKey: true }, { key: 'F5', shiftKey: true }, { key: 'r', ctrlKey: true }, { key: 'R', ctrlKey: true, shiftKey: true }, { key: 'BrowserRefresh' }]) expect(send('keydown', event)).toBe(true);
  for (const event of [{ key: 'r' }, { key: 'r', ctrlKey: true, altKey: true }, { key: 'F4' }, { key: 'z', ctrlKey: true }]) expect(send('keydown', event)).toBe(false);
  stop();
  expect(listeners.size).toBe(0);
});

it('opens the right-click menu, which can reload, only on a text field or selected text', () => {
  const { send } = page();
  const element = (field: boolean) => ({ closest: () => field ? {} : null });
  const inside = element(false), outside = element(false);
  expect(send('contextmenu', { target: outside })).toBe(true);
  expect(send('contextmenu', { target: element(true) })).toBe(false);
  vi.stubGlobal('getSelection', () => ({ isCollapsed: false, containsNode: (node: unknown) => node === inside }));
  expect(send('contextmenu', { target: inside })).toBe(false);
  expect(send('contextmenu', { target: outside })).toBe(true);
  vi.stubGlobal('getSelection', () => ({ isCollapsed: true, containsNode: () => true }));
  expect(send('contextmenu', { target: inside })).toBe(true);
});

it('is on before the app starts', async () => {
  const fsModule = 'node:fs';
  const { readFileSync } = await import(/* @vite-ignore */ fsModule);
  const main = readFileSync(new URL('./main.tsx', import.meta.url), 'utf8') as string;
  expect(main.indexOf('blockReload(window)')).toBeGreaterThan(0);
  expect(main.indexOf('blockReload(window)')).toBeLessThan(main.indexOf('createRoot'));
});
