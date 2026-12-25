import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import { engineStarted, openDocument, saveCopy } from './bridge';

const shell = vi.hoisted(() => ({ close: null as null | ((event: { preventDefault: () => void }) => void) }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onCloseRequested: async (handler: typeof shell.close) => { shell.close = handler; return () => {}; }, onDragDropEvent: async () => () => {}, destroy: vi.fn() }) }));
vi.mock('./bridge', () => ({ native: true, engineStarted: vi.fn(), openDocument: vi.fn(), saveCopy: vi.fn(), documentPageLabels: vi.fn(() => new Promise(() => {})), ocrCapability: vi.fn().mockRejectedValue('none') }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));

const WAIT = 'Getting crash recovery ready. This usually takes less than 15 seconds.';
const FINISH = 'Finish the current operation or dialog before closing.';
const opened = { status: 'opened' as const, document: { id: 1, name: 'book.pdf', path: 'C:/book.pdf', pages: [{ width: 612, height: 792 }], revision: 0, dirty: false, can_undo: false, can_redo: false } };
const listeners = new Map<string, unknown>();
let ui: ReactTestRenderer;
beforeEach(() => {
  vi.useFakeTimers(); listeners.clear();
  vi.stubGlobal('window', { localStorage: { getItem: () => null, setItem: vi.fn() }, addEventListener: (type: string, listener: unknown, capture?: unknown) => { if (capture === true) listeners.set(type, listener); }, removeEventListener: vi.fn() });
});
afterEach(() => { act(() => ui.unmount()); vi.useRealTimers(); vi.unstubAllGlobals(); });
const text = () => JSON.stringify(ui.toJSON());
const press = (label: string) => act(async () => { ui.root.findAllByType('button').find(button => button.props['aria-label'] === label || button.children.includes(label))!.props.onClick(); });
const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });

it('says why a PDF is waiting while crash recovery starts, and stops when it opens', async () => {
  let ready!: () => void; let finish!: (value: typeof opened) => void;
  vi.mocked(engineStarted).mockReturnValue(new Promise<void>(resolve => { ready = resolve; }));
  vi.mocked(openDocument).mockReturnValue(new Promise(resolve => { finish = resolve; }));
  await act(async () => { ui = create(<App />); });
  await wait(5000);
  expect(text()).not.toContain(WAIT);
  await press('Open a file');
  expect(text()).not.toContain(WAIT);
  await wait(900);
  expect(text()).not.toContain(WAIT);
  await wait(100);
  expect(ui.root.findAll(node => node.props.role === 'status' && node.children.includes(WAIT))).toHaveLength(1);
  await act(async () => ready());
  expect(text()).not.toContain(WAIT);
  await act(async () => finish(opened));
  expect(text()).toContain('book.pdf');
});

it('says nothing about recovery once it has started, however long an open takes', async () => {
  vi.mocked(engineStarted).mockResolvedValue(undefined);
  vi.mocked(openDocument).mockReturnValue(new Promise(() => {}));
  await act(async () => { ui = create(<App />); });
  await press('Open a file'); await wait(20_000);
  expect(text()).not.toContain(WAIT);
});

it('stops saying it when the start cannot be asked about', async () => {
  vi.mocked(engineStarted).mockRejectedValue('gone');
  vi.mocked(openDocument).mockReturnValue(new Promise(() => {}));
  await act(async () => { ui = create(<App />); });
  await press('Open a file'); await wait(20_000);
  expect(text()).not.toContain(WAIT);
});

it('drops the finish-first message when the operation it named ends', async () => {
  vi.mocked(engineStarted).mockResolvedValue(undefined);
  vi.mocked(openDocument).mockResolvedValue(opened);
  await act(async () => { ui = create(<App />); });
  await press('Open a file');
  let finish!: (value: null) => void;
  vi.mocked(saveCopy).mockReturnValue(new Promise(resolve => { finish = resolve; }) as never);
  await press('Save a copy');
  const preventDefault = vi.fn();
  act(() => shell.close!({ preventDefault }));
  expect(preventDefault).toHaveBeenCalledOnce();
  expect(text()).toContain(FINISH);
  await act(async () => finish(null));
  expect(text()).not.toContain(FINISH);
});

it('keeps the finish-first message while an app dialog holds the close', async () => {
  vi.mocked(engineStarted).mockResolvedValue(undefined);
  await act(async () => { ui = create(<App />); });
  await press(' Create');
  act(() => shell.close!({ preventDefault: vi.fn() }));
  expect(text()).toContain(FINISH);
  await press('Cancel');
  expect(ui.root.findAllByType('dialog')).toHaveLength(0);
  expect(text()).not.toContain(FINISH);
});

it('drops the finish-first message when a dialog that App does not know about leaves the page', async () => {
  let dialogs = 1; let changed: (() => void) | null = null; const watched = vi.fn();
  vi.stubGlobal('document', { body: {}, activeElement: null, addEventListener: vi.fn(), removeEventListener: vi.fn(), querySelector: (selector: string) => selector === 'dialog[open]' && dialogs ? {} : null });
  vi.stubGlobal('MutationObserver', class { constructor(run: () => void) { changed = run; } observe = watched; disconnect() { changed = null; } });
  vi.mocked(engineStarted).mockResolvedValue(undefined);
  await act(async () => { ui = create(<App />); });
  expect(changed).toBeNull();
  act(() => shell.close!({ preventDefault: vi.fn() }));
  expect(text()).toContain(FINISH);
  expect(watched).toHaveBeenCalledWith(document.body, { childList: true, subtree: true, attributeFilter: ['open'] });
  act(() => changed!());
  expect(text()).toContain(FINISH);
  dialogs = 0;
  act(() => changed!());
  expect(text()).not.toContain(FINISH);
  expect(changed).toBeNull();
});

it('guards the whole window against a key held since the control before', async () => {
  vi.mocked(engineStarted).mockResolvedValue(undefined);
  await act(async () => { ui = create(<App />); });
  const event = { key: 'Enter', target: {}, repeat: true, preventDefault: vi.fn(), stopPropagation: vi.fn() };
  (listeners.get('keydown') as (value: unknown) => void)(event);
  expect(event.preventDefault).toHaveBeenCalledOnce();
});
