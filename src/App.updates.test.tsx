import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import Viewer from './Viewer';
import { createDrawing, documentAnnotations, documentBookmarks, editBookmarks, openDocument, saveCopy } from './bridge';
import type { DocumentInfo } from './model';
import type { PenView } from './PenLayer';

const update = vi.hoisted(() => ({ version: '9.9.9', body: '', download: vi.fn(), install: vi.fn(), close: vi.fn() }));
vi.mock('./updateCommands', async importOriginal => ({ ...await importOriginal<typeof import('./updateCommands')>(), checkForUpdate: vi.fn(async () => update) }));
vi.mock('./updateAttempt', () => ({ readUpdateAttempt: vi.fn(async () => null), writeUpdateAttempt: vi.fn(async () => {}), clearUpdateAttempt: vi.fn(async () => {}) }));
vi.mock('@tauri-apps/api/app', () => ({ getVersion: async () => '0.3.1' }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onCloseRequested: vi.fn(async () => () => {}), onDragDropEvent: vi.fn(async () => () => {}), destroy: vi.fn() }) }));
vi.mock('./bridge', () => ({ native: true, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), createDrawing: vi.fn(), documentPageLabels: vi.fn(), documentBookmarks: vi.fn(), editBookmarks: vi.fn(), documentFormFields: vi.fn(), ocrCapability: vi.fn().mockResolvedValue({ available: false, reason: 'OCR is unavailable in this build.', language: null }) }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));
vi.mock('./LargeOcrPanel', () => ({ default: () => null }));

const page = { width: 612, height: 792 };
const document = (revision = 0): DocumentInfo => ({ id: 1, name: 'a.pdf', path: 'C:/a.pdf', pages: [page, page], revision, dirty: revision > 0, can_undo: revision > 0, can_redo: false });
beforeEach(() => {
  vi.clearAllMocks(); const storage = new Map<string, string>();
  update.download.mockResolvedValue(undefined); update.install.mockResolvedValue('cancelled'); update.close.mockResolvedValue(undefined);
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.stubGlobal('Element', class {});
  vi.stubGlobal('document', { querySelector: () => null, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.mocked(documentAnnotations).mockImplementation(async (_id, revision) => ({ documentId: 1, revision, status: 'supported' as const, reason: null, annotations: [], drawings: [], viewOnly: [], viewOnlyTruncated: 0 }));
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: document() });
});
afterEach(() => vi.unstubAllGlobals());

const button = (ui: ReactTestRenderer, label: string) => ui.root.find(item => item.type === 'button' && item.props['aria-label'] === label);
const named = (ui: ReactTestRenderer, text: string) => ui.root.findAllByType('button').find(item => item.children.includes(text))!;
const press = (ui: ReactTestRenderer, text: string) => act(async () => named(ui, text).props.onClick());
const viewer = (ui: ReactTestRenderer) => ui.root.findByType(Viewer);
const stroke = (ui: ReactTestRenderer) => act(async () => (viewer(ui).props.pen as PenView).onStroke(0, [[0.1, 0.1], [0.2, 0.2]], 612, 792));
async function start() {
  let ui!: ReactTestRenderer; await act(async () => { ui = create(<App />, { createNodeMock: () => ({ showModal() {}, focus() {}, querySelector: () => null }) }); });
  await press(ui, 'Open a file');
  return ui;
}
/** Opens Software updates and asks for the install, also past a disabled button. */
async function install(ui: ReactTestRenderer) {
  await act(async () => ui.root.findByProps({ 'aria-controls': 'app-menu' }).props.onClick());
  await press(ui, 'Check for updates…');
  await press(ui, 'Install update and restart');
}
const shown = (ui: ReactTestRenderer) => JSON.stringify(ui.toJSON());
const expectRefused = (ui: ReactTestRenderer, reason: string) => {
  expect(update.download).not.toHaveBeenCalled(); expect(update.install).not.toHaveBeenCalled();
  expect(shown(ui)).toContain(reason);
  act(() => ui.unmount());
};

it('installs when nothing would be lost', async () => {
  const ui = await start(); await install(ui);
  expect(update.download).toHaveBeenCalledOnce(); expect(update.install).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('refuses an update while any page has redaction marks, and keeps them', async () => {
  const ui = await start();
  await act(async () => ui.root.findByProps({ title: 'Permanently blank marked areas in a rasterized copy' }).props.onClick());
  act(() => viewer(ui).props.onRedactionCreate(1, { x: 1, y: 1, width: 20, height: 20 }));
  await install(ui);
  expect(viewer(ui).props.redactions[1]).toHaveLength(1);
  expectRefused(ui, 'Unapplied redaction marks would be lost.');
});

it('refuses an update while a drawing is held', async () => {
  const ui = await start(); await act(async () => button(ui, 'Draw (D)').props.onClick());
  await stroke(ui); await install(ui);
  expectRefused(ui, 'Finish or undo the drawing in progress before updating.');
});

it.each([['pen stroke', 'Draw (D)', 'pen', 'onStroking'], ['shape', 'Draw shapes (S)', 'shapes', 'onDrawing']])('refuses an update while a %s is under the pointer', async (_name, tool, view, report) => {
  const ui = await start(); await act(async () => button(ui, tool).props.onClick());
  await act(async () => viewer(ui).props[view][report](true));
  await install(ui);
  expectRefused(ui, 'Finish or undo the drawing in progress before updating.');
});

it('refuses an update while a drawing could not be saved', async () => {
  vi.mocked(createDrawing).mockRejectedValue('Refused.');
  const ui = await start(); await act(async () => button(ui, 'Draw (D)').props.onClick());
  await stroke(ui); await press(ui, 'Finish drawing'); await install(ui);
  expectRefused(ui, 'A drawing could not be saved.');
});

it('refuses an update while a bookmark edit is still being sent', async () => {
  const view = { editable: true, reason: null, version: 0, entries: [], can_undo: false, can_redo: false, changed: false };
  vi.mocked(documentBookmarks).mockResolvedValue({ items: [], truncated: false });
  vi.mocked(editBookmarks).mockResolvedValueOnce({ view, document: document() });
  const ui = await start();
  await act(async () => button(ui, 'Bookmarks').props.onClick());
  await press(ui, 'Edit bookmarks');
  act(() => button(ui, 'Add bookmark at current page').props.onClick());
  vi.mocked(editBookmarks).mockImplementationOnce(() => new Promise(() => {}));
  await act(async () => ui.root.findByType('form').props.onSubmit({ preventDefault() {} }));
  await install(ui);
  expectRefused(ui, 'Finish the current operation or dialog before updating.');
});

it('refuses an update over unsaved edits', async () => {
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: document(1) });
  const ui = await start();
  await install(ui);
  expect(named(ui, 'Install update and restart').props.disabled).toBe(true);
  expectRefused(ui, 'Save a copy of every edited document or discard those edits before updating.');
});

it('refuses an update while a save or redaction job is running', async () => {
  const ui = await start();
  await act(async () => ui.root.findByProps({ 'aria-controls': 'app-menu' }).props.onClick());
  await press(ui, 'Check for updates…');
  vi.mocked(saveCopy).mockImplementationOnce(() => new Promise(() => {}));
  await act(async () => { void button(ui, 'Save a copy').props.onClick(); });
  await press(ui, 'Install update and restart');
  expectRefused(ui, 'Finish the current operation or dialog before updating.');
});

it('looks again before the installer starts, because an edit can arrive during the download', async () => {
  const view = { editable: true, reason: null, version: 0, entries: [], can_undo: false, can_redo: false, changed: false };
  vi.mocked(documentBookmarks).mockResolvedValue({ items: [], truncated: false });
  vi.mocked(editBookmarks).mockResolvedValueOnce({ view, document: document() });
  const ui = await start();
  await act(async () => button(ui, 'Bookmarks').props.onClick());
  await press(ui, 'Edit bookmarks');
  act(() => button(ui, 'Add bookmark at current page').props.onClick());
  update.download.mockImplementation(async () => {
    vi.mocked(editBookmarks).mockResolvedValueOnce({ view: { ...view, version: 1, changed: true }, document: { ...document(), dirty: true } });
    await act(async () => ui.root.findByType('form').props.onSubmit({ preventDefault() {} }));
  });
  await install(ui);
  expect(update.download).toHaveBeenCalledOnce(); expect(update.install).not.toHaveBeenCalled();
  expect(shown(ui)).toContain('Save a copy of every edited document or discard those edits before updating.');
  act(() => ui.unmount());
});
