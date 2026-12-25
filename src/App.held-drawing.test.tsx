import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import Viewer from './Viewer';
import { closeDocument, createDrawing, documentAnnotations, documentBookmarks, editBookmarks, editPageLabels, openDocument, saveCopy } from './bridge';
import type { PenView } from './PenLayer';
import type { DocumentInfo } from './model';

type CloseRequest = { preventDefault: () => void };
const shell = vi.hoisted(() => ({ close: undefined as ((event: CloseRequest) => void) | undefined, destroy: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({
  onCloseRequested: vi.fn((handler: (event: CloseRequest) => void) => { shell.close = handler; return Promise.resolve(() => {}); }),
  onDragDropEvent: vi.fn(() => Promise.resolve(() => {})),
  destroy: shell.destroy,
}) }));
vi.mock('./bridge', () => ({ native: true, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), createDrawing: vi.fn(), documentPageLabels: vi.fn(), editPageLabels: vi.fn(), documentBookmarks: vi.fn(), editBookmarks: vi.fn(), documentFormFields: vi.fn(), ocrCapability: vi.fn().mockResolvedValue({ available: false, reason: 'OCR is unavailable in this build.', language: null }) }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));
vi.mock('./LargeOcrPanel', () => ({ default: () => null }));

const document = (revision = 0): DocumentInfo => ({ id: 1, name: 'drawn.pdf', path: 'C:/drawn.pdf', pages: [{ width: 612, height: 792 }, { width: 612, height: 792 }], revision, dirty: revision > 0, can_undo: revision > 0, can_redo: false });
class FakeElement {
  constructor(private readonly within: string[] = []) {}
  matches() { return false; }
  closest(selector: string) { return selector.split(',').some(part => this.within.includes(part)) ? this : null; }
}
const captured = new Map<string, (event: unknown) => void>();
beforeEach(() => {
  vi.clearAllMocks(); captured.clear(); shell.close = undefined; const storage = new Map<string, string>();
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.stubGlobal('Element', FakeElement);
  vi.stubGlobal('document', { querySelector: () => null, addEventListener: (type: string, listener: (event: unknown) => void) => captured.set(type, listener), removeEventListener: (type: string) => captured.delete(type) });
  vi.mocked(documentAnnotations).mockImplementation(async (_id, revision) => ({ documentId: 1, revision, status: 'supported' as const, reason: null, annotations: [], drawings: [], viewOnly: [], viewOnlyTruncated: 0 }));
  vi.mocked(closeDocument).mockResolvedValue(undefined);
});
afterEach(() => vi.unstubAllGlobals());

const button = (ui: ReactTestRenderer, label: string) => ui.root.findByProps({ 'aria-label': label });
const named = (ui: ReactTestRenderer, text: string) => ui.root.findAllByType('button').find(item => item.children.join('') === text)!;
const press = (ui: ReactTestRenderer, text: string) => act(async () => named(ui, text).props.onClick());
const viewer = (ui: ReactTestRenderer) => ui.root.findByType(Viewer);
const pen = (ui: ReactTestRenderer) => viewer(ui).props.pen as PenView | undefined;
const stroke = (ui: ReactTestRenderer, page: number, at = 0.1) => act(async () => pen(ui)!.onStroke(page, [[at, at], [at + 0.1, at + 0.1]], 612, 792));
const shown = (ui: ReactTestRenderer) => JSON.stringify(ui.toJSON());
async function start(draw = true) {
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: document() });
  let ui!: ReactTestRenderer; await act(async () => { ui = create(<App />); });
  await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick());
  if (draw) await act(async () => button(ui, 'Draw (D)').props.onClick());
  return ui;
}
async function refused(ui: ReactTestRenderer) {
  vi.mocked(createDrawing).mockRejectedValue('Refused.');
  await stroke(ui, 0);
  await press(ui, 'Finish drawing');
}
const click = async (within: string[]) => {
  const event = { target: new FakeElement(within), preventDefault: vi.fn(), stopPropagation: vi.fn() };
  await act(async () => captured.get('click')?.(event));
  return event.stopPropagation.mock.calls.length > 0;
};
const escape = async (within: string[]) => {
  const event = { key: 'Escape', ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, target: new FakeElement(within), preventDefault: vi.fn(), stopPropagation: vi.fn() };
  await act(async () => captured.get('keydown')?.(event));
  return event.stopPropagation.mock.calls.length > 0;
};
const closeWindow = async () => {
  const event = { preventDefault: vi.fn() };
  await act(async () => shell.close!(event));
  return event.preventDefault.mock.calls.length > 0;
};

it('leaves dialogs, the recovery banner and close buttons clickable while a drawing is refused', async () => {
  const ui = await start(); await refused(ui);
  expect(await click(['dialog'])).toBe(false);
  expect(await escape(['dialog'])).toBe(false);
  expect(await click(['[data-pen-passthrough]'])).toBe(false);
  expect(await click(['[data-pen-close]'])).toBe(false);
  expect(createDrawing).toHaveBeenCalledOnce();
  expect(await click([])).toBe(true);
  expect(createDrawing).toHaveBeenCalledTimes(2);
  act(() => ui.unmount());
});

it('asks before closing a tab with a refused drawing, and discards only when told to', async () => {
  const ui = await start(); await refused(ui);
  await act(async () => button(ui, 'Close drawn.pdf').props.onClick());
  expect(closeDocument).not.toHaveBeenCalled();
  await press(ui, 'Cancel');
  expect(pen(ui)!.pending?.strokes).toHaveLength(1);
  await act(async () => button(ui, 'Close drawn.pdf').props.onClick());
  await press(ui, 'Discard and close');
  expect(closeDocument).toHaveBeenCalledExactlyOnceWith(1);
  expect(createDrawing).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('asks before closing the window with a refused drawing', async () => {
  const ui = await start(); await refused(ui);
  expect(await closeWindow()).toBe(true);
  expect(shell.destroy).not.toHaveBeenCalled();
  await press(ui, 'Discard and close');
  expect(shell.destroy).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('saves a good drawing queued behind a refused one', async () => {
  vi.mocked(createDrawing).mockImplementation(async (_id, _revision, page) => { if (page === 0) throw 'Refused.'; return document(1); });
  const ui = await start();
  await stroke(ui, 0);
  await stroke(ui, 1, 0.3);
  await press(ui, 'Finish drawing');
  // Finishing also retries the refused one first.
  expect(vi.mocked(createDrawing).mock.calls.map(call => call[2])).toEqual([0, 0, 1]);
  expect(viewer(ui).props.document).toMatchObject({ revision: 1 });
  expect(pen(ui)!.pending).toMatchObject({ page: 0 });
  act(() => ui.unmount());
});

it('warns before the window closes over unapplied redaction marks', async () => {
  const ui = await start(false);
  await act(async () => ui.root.findByProps({ title: 'Permanently blank marked areas in a rasterized copy' }).props.onClick());
  act(() => viewer(ui).props.onRedactionCreate(0, { x: 0.1, y: 0.1, width: 0.2, height: 0.2 }));
  expect(await closeWindow()).toBe(true);
  expect(shown(ui)).toContain('Unapplied redaction marks would be lost.');
  expect(ui.root.findAllByType('button').find(item => item.children.includes('View all tools '))!.props.disabled).toBe(true);
  act(() => ui.unmount());
});

it('keeps the window open over marks that are only on a page other than the current one, and asks once', async () => {
  const ui = await start(false);
  await act(async () => ui.root.findByProps({ title: 'Permanently blank marked areas in a rasterized copy' }).props.onClick());
  act(() => viewer(ui).props.onRedactionCreate(1, { x: 0.1, y: 0.1, width: 0.2, height: 0.2 }));
  expect(shown(ui)).toContain('No areas on this page.');
  expect(await closeWindow()).toBe(true);
  expect(shown(ui)).toContain('Unapplied redaction marks would be lost.');
  expect(shown(ui)).not.toContain('Discard unsaved edits?');
  expect(viewer(ui).props.redactions[1]).toHaveLength(1);
  await act(async () => button(ui, 'Close redaction').props.onClick());
  expect(ui.root.findAllByType('h2').filter(item => item.children.join('') === 'Discard unsaved edits?')).toHaveLength(1);
  await press(ui, 'Discard and close');
  expect(shown(ui)).not.toContain('Discard unsaved edits?');
  expect(await closeWindow()).toBe(false);
  act(() => ui.unmount());
});

it('does not drop marks, or ask about them under another question, when a refused drawing is discarded with the window', async () => {
  const ui = await start(); await refused(ui);
  vi.mocked(createDrawing).mockResolvedValue(document(1));
  await act(async () => ui.root.findByProps({ title: 'Permanently blank marked areas in a rasterized copy' }).props.onClick());
  act(() => viewer(ui).props.onRedactionCreate(1, { x: 0.1, y: 0.1, width: 0.2, height: 0.2 }));
  expect(await closeWindow()).toBe(true);
  await press(ui, 'Discard and close');
  expect(shown(ui)).toContain('Unapplied redaction marks would be lost.');
  expect(shown(ui)).not.toContain('Discard unsaved edits?');
  expect(viewer(ui).props.redactions[1]).toHaveLength(1);
  expect(shell.destroy).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('lets the quarantine button in the error banner through while a drawing is refused', async () => {
  const ui = await start(); await refused(ui);
  expect(ui.root.findByProps({ role: 'alert' }).props['data-pen-passthrough']).toBe('');
  act(() => ui.unmount());
});

it('says that unfinished drawings are lost too when asking to discard', async () => {
  const ui = await start(); await refused(ui);
  await stroke(ui, 1, 0.3);
  await act(async () => button(ui, 'Close drawn.pdf').props.onClick());
  expect(shown(ui)).toContain('including any you have not finished');
  act(() => ui.unmount());
});

it('saves a copy past a refused drawing and says it is left out', async () => {
  vi.mocked(saveCopy).mockResolvedValue({ document: document(), path: 'C:/copy.pdf' });
  const ui = await start(); await refused(ui);
  expect(await click(['[data-pen-saves]'])).toBe(false);
  await act(async () => button(ui, 'Save a copy').props.onClick());
  expect(shown(ui)).toContain('The drawing that has not been saved is not in it.');
  act(() => ui.unmount());
});

async function expectCloseRefused(ui: ReactTestRenderer) {
  expect(await closeWindow()).toBe(true);
  await act(async () => button(ui, 'Close drawn.pdf').props.onClick());
  expect(closeDocument).not.toHaveBeenCalled();
  expect(shown(ui)).toContain('Finish the current operation or dialog before closing.');
}

it('refuses to close the window or tab before a bookmark reply arrives', async () => {
  const view = { editable: true, reason: null, version: 0, entries: [], can_undo: false, can_redo: false, changed: false };
  vi.mocked(documentBookmarks).mockResolvedValue({ items: [], truncated: false });
  vi.mocked(editBookmarks).mockResolvedValueOnce({ view, document: document() });
  const ui = await start(false);
  await act(async () => button(ui, 'Bookmarks').props.onClick());
  await press(ui, 'Edit bookmarks');
  act(() => button(ui, 'Add bookmark at current page').props.onClick());
  let reply!: () => void;
  vi.mocked(editBookmarks).mockImplementationOnce(() => new Promise(done => { reply = () => done({ view: { ...view, version: 1, changed: true }, document: { ...document(), dirty: true } }); }));
  await act(async () => ui.root.findByType('form').props.onSubmit({ preventDefault() {} }));
  await expectCloseRefused(ui);
  await act(async () => reply());
  await act(async () => button(ui, 'Close drawn.pdf').props.onClick());
  expect(shown(ui)).toContain('Discard unsaved edits?');
  act(() => ui.unmount());
});

it('refuses to close the window or tab before a page-label reply arrives', async () => {
  const view = { editable: true, reason: null, version: 0, ranges: [], page_count: 2, labels: ['1', '2'], can_undo: true, can_redo: false, changed: false };
  vi.mocked(editPageLabels).mockResolvedValueOnce({ view, document: document() });
  const ui = await start(false);
  await act(async () => button(ui, 'Pages').props.onClick());
  await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Page labels'))!.props.onClick());
  vi.mocked(editPageLabels).mockImplementationOnce(() => new Promise(() => {}));
  await act(async () => button(ui, 'Undo page label change').props.onClick());
  await expectCloseRefused(ui);
  act(() => ui.unmount());
});

async function lockWithQueuedDrawing() {
  let fail!: (reason: unknown) => void;
  vi.mocked(createDrawing).mockImplementationOnce(() => new Promise((_done, reject) => { fail = reject; }));
  const ui = await start();
  await stroke(ui, 0);
  await stroke(ui, 1, 0.3);
  await press(ui, 'Finish drawing');
  await act(async () => fail({ code: 'recoveryCommittedReopenRequired', documentId: 1, requestedRevision: 0, committedRevision: 1 }));
  return ui;
}

it('keeps the reopen instruction when a queued drawing is dropped with the locked tab', async () => {
  const ui = await lockWithQueuedDrawing();
  expect(shown(ui)).toContain('Reopen this PDF and choose Keep recovered edits or Open original.');
  expect(shown(ui)).toContain('The unfinished drawing was not added because the PDF was closed. Draw it again after reopening.');
  expect(createDrawing).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('sends nothing to a locked PDF and lets its dialog close the tab', async () => {
  vi.mocked(closeDocument).mockRejectedValueOnce('Busy.').mockResolvedValue(undefined);
  const ui = await lockWithQueuedDrawing();
  expect(createDrawing).toHaveBeenCalledOnce();
  expect(shown(ui)).toContain('Retry closing this tab');
  expect(await click(['dialog'])).toBe(false);
  await press(ui, 'Retry closing tab');
  expect(closeDocument).toHaveBeenCalledTimes(2);
  expect(shown(ui)).toContain('Reopen this PDF');
  act(() => ui.unmount());
});
