import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import Viewer from './Viewer';
import { closeDocument, createDrawing, documentAnnotations, documentBookmarks, documentMarks, editBookmarks, openDocument, reopenDocument, saveCopy } from './bridge';
import type { DocumentInfo } from './model';
import { checkWaitingFile, openWaitingFile, waitingFiles } from './waitingFilesBridge';

/* Every state in which a file from Windows waits. In each, the app is left as it is. */
type Drop = (event: { payload: { type: string; paths: string[] } }) => void;
const app = vi.hoisted(() => ({ look: null as null | (() => void), drop: null as null | Drop }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onCloseRequested: vi.fn(async () => () => {}), onDragDropEvent: vi.fn(async (handler: Drop) => { app.drop = handler; return () => {}; }), destroy: vi.fn() }) }));
vi.mock('./bridge', () => ({ native: true, engineStarted: vi.fn(async () => {}), openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), documentMarks: vi.fn(), createDrawing: vi.fn(), documentPageLabels: vi.fn(), documentBookmarks: vi.fn(), editBookmarks: vi.fn(), documentFormFields: vi.fn(), ocrCapability: vi.fn().mockResolvedValue({ available: false, reason: 'None.', language: null }) }));
vi.mock('./waitingFilesBridge', () => ({ waitingFiles: vi.fn(), checkWaitingFile: vi.fn(), openWaitingFile: vi.fn(), cancelWaitingFiles: vi.fn(async () => {}), stopTakingFiles: vi.fn(async () => true), takeFilesAgain: vi.fn(), onFilesFromWindows: vi.fn(async (look: () => void) => { app.look = look; return () => {}; }) }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));
vi.mock('./LargeOcrPanel', () => ({ default: () => null }));

const page = { width: 612, height: 792 };
const pdf = (id: number): DocumentInfo => ({ id, name: `${id}.pdf`, path: `C:/${id}.pdf`, pages: [page, page], revision: 0, dirty: false, can_undo: false, can_redo: false });
const rect = { x: .1, y: .1, width: .3, height: .1 };
const never = () => new Promise<never>(() => {});
let ui: ReactTestRenderer;
let focused: object | null;
let draft: boolean;
const labelled = (label: string) => ui.root.find(item => item.type === 'button' && item.props['aria-label'] === label);
const press = (label: string) => act(async () => { void labelled(label).props.onClick(); });
const named = (text: string) => act(async () => { void ui.root.findAllByType('button').find(item => item.children.includes(text))!.props.onClick(); });
const titled = (title: string) => act(async () => { ui.root.findByProps({ title }).props.onClick(); });
const viewer = () => ui.root.findByType(Viewer).props;
const pass = (time: number) => act(async () => { await vi.advanceTimersByTimeAsync(time); });

beforeEach(() => {
  vi.useFakeTimers(); vi.clearAllMocks(); focused = null; draft = false;
  vi.stubGlobal('window', { localStorage: { getItem: () => null, setItem: vi.fn() }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.stubGlobal('Element', class {});
  vi.stubGlobal('document', { querySelector: (selector: string) => selector.includes('data-draft') && draft ? {} : null, get activeElement() { return focused; }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.mocked(documentAnnotations).mockImplementation(async (documentId, revision) => ({ documentId, revision, status: 'supported' as const, reason: null, annotations: [], drawings: [], shapes: [], textBoxes: [], viewOnly: [], viewOnlyTruncated: 0 }));
  vi.mocked(documentMarks).mockImplementation(async (documentId, revision) => ({ documentId, revision, reason: null, unprotected: false, marks: [] }));
  vi.mocked(documentBookmarks).mockResolvedValue({ items: [], truncated: false });
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: pdf(1) });
  vi.mocked(waitingFiles).mockResolvedValue({ files: [], refused: [], tooMany: [], unnamed: 0 });
  vi.mocked(checkWaitingFile).mockResolvedValue({ state: 'ready' });
  vi.mocked(openWaitingFile).mockImplementation(async id => ({ status: 'opened', document: pdf(id) }));
});
afterEach(() => { act(() => ui.unmount()); vi.useRealTimers(); vi.unstubAllGlobals(); });

async function start() {
  await act(async () => { ui = create(<App />, { createNodeMock: () => ({ showModal() {}, focus() {}, querySelector: () => null }) }); await vi.advanceTimersByTimeAsync(1); });
  await named('Open a file');
}
async function arrive() {
  vi.mocked(waitingFiles).mockResolvedValue({ files: [{ id: 2, name: '2.pdf' }], refused: [], tooMany: [], unnamed: 0 });
  await act(async () => { app.look!(); }); await pass(5000);
}

it('opens at once when nothing is going on', async () => {
  await start(); await arrive();
  expect(openWaitingFile).toHaveBeenCalledExactlyOnceWith(2);
});

const redact = 'Permanently blank marked areas in a rasterized copy';
const cases: [string, () => Promise<unknown>][] = [
  ['work is running', async () => { vi.mocked(saveCopy).mockImplementationOnce(never); await press('Save a copy'); }],
  ['a tab is being closed', async () => { vi.mocked(closeDocument).mockImplementationOnce(never); await press('Close 1.pdf'); }],
  ['a dropped file is opening', async () => { vi.mocked(reopenDocument).mockImplementationOnce(never); await act(async () => app.drop!({ payload: { type: 'drop', paths: ['C:/3.pdf'] } })); }],
  ['the redaction tool is open', () => titled(redact)],
  ['redaction marks are not applied', async () => { await titled(redact); act(() => viewer().onRedactionCreate(1, { x: 1, y: 1, width: 20, height: 20 })); }],
  ['a drawing is held', async () => { await press('Draw (D)'); await act(async () => viewer().pen!.onStroke(0, [[.1, .1], [.2, .2]], 612, 792)); }],
  ['a drawing could not be saved', async () => { vi.mocked(createDrawing).mockRejectedValue('Refused.'); await press('Draw (D)'); await act(async () => viewer().pen!.onStroke(0, [[.1, .1], [.2, .2]], 612, 792)); await named('Finish drawing'); }],
  ['a stroke is under the pointer', async () => { await press('Draw (D)'); await act(async () => viewer().pen!.onStroking(true)); }],
  ['a shape is under the pointer', async () => { await press('Draw shapes (S)'); await act(async () => viewer().shapes!.onDrawing(true)); }],
  ['a text box is being written', async () => { await press('Add text box (X)'); await act(async () => viewer().texts!.onPlace(0, rect)); await act(async () => viewer().texts!.onText('Note')); }],
  ['a Fill & Sign entry is being written', async () => { await press('Fill & Sign'); await act(async () => viewer().fill!.onPlace(0, [.5, .5])); await act(async () => viewer().fill!.onText('Note')); }],
  ['an edit is being sent', async () => {
    const view = { editable: true, reason: null, version: 0, entries: [], can_undo: false, can_redo: false, changed: false };
    vi.mocked(editBookmarks).mockResolvedValueOnce({ view, document: pdf(1) }).mockImplementationOnce(never);
    await press('Bookmarks'); await named('Edit bookmarks'); act(() => labelled('Add bookmark at current page').props.onClick());
    await act(async () => { ui.root.findByType('form').props.onSubmit({ preventDefault() {} }); });
  }],
  ['a panel holds typed text', async () => { draft = true; }],
  ['the user is typing', async () => { focused = { matches: () => true, getAttribute: () => 'Bookmark title', value: 'Word' }; }],
];
it.each(cases)('waits while %s', async (_name, enter) => {
  await start(); await enter(); await arrive();
  expect(checkWaitingFile).not.toHaveBeenCalled();
  expect(openWaitingFile).not.toHaveBeenCalled();
  expect(JSON.stringify(ui.toJSON())).toContain('1 PDF from Windows is waiting: 2.pdf. It opens when you finish what you are doing.');
});

it('opens once the text is typed', async () => {
  focused = { matches: () => true, getAttribute: () => 'Bookmark title', value: 'Word' };
  await start(); await arrive();
  focused = null; await pass(600);
  expect(openWaitingFile).toHaveBeenCalledExactlyOnceWith(2);
});
