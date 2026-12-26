import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import { openDocument, type OpenResult } from './bridge';
import type { DocumentInfo } from './model';
import { failureText, typing } from './useWaitingFiles';
import { waitingText } from './WaitingFilesNotice';
import { cancelWaitingFiles, checkWaitingFile, openWaitingFile, stopTakingFiles, waitingFiles, type WaitingFile } from './waitingFilesBridge';

type CloseEvent = { preventDefault: () => void };
const app = vi.hoisted(() => ({ close: null as null | ((event: CloseEvent) => void), destroy: vi.fn(), started: null as null | (() => void), holdStart: false, look: null as null | (() => void) }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ destroy: app.destroy, onCloseRequested: vi.fn((handler: (event: CloseEvent) => void) => { app.close = handler; return Promise.resolve(() => {}); }) }) }));
vi.mock('./bridge', () => ({ native: true, engineStarted: vi.fn(() => app.holdStart ? new Promise<void>(done => { app.started = done; }) : Promise.resolve()), openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), cancelPasswordRequest: vi.fn(), openOriginal: vi.fn(), documentPageLabels: vi.fn(), createPdfFromImage: vi.fn(), ocrCapability: vi.fn().mockRejectedValue(new Error('none')) }));
vi.mock('./waitingFilesBridge', () => ({ waitingFiles: vi.fn(), checkWaitingFile: vi.fn(), openWaitingFile: vi.fn(), cancelWaitingFiles: vi.fn(), stopTakingFiles: vi.fn(), takeFilesAgain: vi.fn(), onFilesFromWindows: vi.fn(async (look: () => void) => { app.look = look; return () => {}; }) }));
vi.mock('./Viewer', () => ({ default: ({ document }: { document: DocumentInfo }) => <div data-viewed-document={document.id} /> }));
vi.mock('./LargeOcrPanel', () => ({ default: () => null }));
vi.mock('./PasswordDialog', () => ({ default: ({ onClose }: { onClose: () => void }) => <button onClick={onClose}>Cancel password</button> }));
vi.mock('./RecoveryOfferDialog', () => ({ default: ({ name }: { name: string }) => <p>{`Recovery question: ${name}`}</p> }));
vi.mock('./CreatePdfDialog', () => ({ default: ({ close }: { close: () => void }) => <button onClick={close}>Close create dialog</button> }));

const pdf = (id: number, dirty = false): DocumentInfo => ({ id, name: `${id}.pdf`, path: `C:/docs/${id}.pdf`, pages: [{ width: 612, height: 792 }], revision: 0, dirty, can_undo: false, can_redo: false });
const opens = (id: number, extra: Partial<Extract<OpenResult, { status: 'opened' }>> = {}): OpenResult => ({ status: 'opened', document: pdf(id), ...extra });
let ui: ReactTestRenderer;
const waits = (...ids: number[]): WaitingFile[] => ids.map(id => ({ id, name: `${id}.pdf` }));
const list = (files: WaitingFile[], refused: string[] = [], tooMany: string[] = [], unnamed = 0) => vi.mocked(waitingFiles).mockResolvedValue({ files, refused, tooMany, unnamed });
const pass = (time: number) => act(async () => { await vi.advanceTimersByTimeAsync(time); });
const text = () => JSON.stringify(ui.toJSON());
const button = (label: string) => ui.root.findAllByType('button').find(item => item.children.includes(label));
const shown = () => ui.root.findAll(node => node.type === 'div' && node.props['data-viewed-document'] !== undefined).map(node => node.props['data-viewed-document']);
const order = () => vi.mocked(openWaitingFile).mock.calls.map(([id]) => id);
async function mount() { await act(async () => { ui = create(<App />); await vi.advanceTimersByTimeAsync(1); }); }

beforeEach(() => {
  vi.useFakeTimers(); vi.clearAllMocks(); app.close = null; app.holdStart = false;
  vi.stubGlobal('window', { localStorage: { getItem: () => null, setItem: vi.fn() }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.mocked(checkWaitingFile).mockResolvedValue({ state: 'ready' });
  vi.mocked(openWaitingFile).mockImplementation(async id => opens(id));
  vi.mocked(cancelWaitingFiles).mockResolvedValue();
  vi.mocked(stopTakingFiles).mockResolvedValue(true);
});
afterEach(() => { act(() => ui?.unmount()); vi.useRealTimers(); vi.unstubAllGlobals(); });

it('opens each file in its own tab, in order, and shows the last one', async () => {
  list(waits(1, 2, 3)); await mount(); await pass(3000);
  expect(order()).toEqual([1, 2, 3]);
  expect(shown()).toEqual([3]);
  expect(ui.root.findAllByProps({ 'aria-label': 'Close 1.pdf' }).length).toBeGreaterThan(0);
  expect(text()).not.toContain('from Windows');
});

it('waits until the engine has started', async () => {
  app.holdStart = true; list(waits(1)); await mount(); await pass(5000);
  expect(checkWaitingFile).not.toHaveBeenCalled();
  expect(text()).toContain('1 PDF from Windows is waiting: 1.pdf. It opens as soon as it can be read.');
  const preventDefault = vi.fn();
  act(() => app.close!({ preventDefault }));
  expect(preventDefault).toHaveBeenCalled();
  act(() => button('Cancel')!.props.onClick());
  await act(async () => { app.started!(); }); await pass(600);
  expect(order()).toEqual([1]);
});

it('shows the tab of a file that is open already', async () => {
  list(waits(1, 2, 9)); vi.mocked(checkWaitingFile).mockImplementation(async id => id === 9 ? { state: 'open', document: 1 } : { state: 'ready' });
  await mount(); await pass(3000);
  expect(order()).toEqual([1, 2]);
  expect(cancelWaitingFiles).toHaveBeenCalledWith([9]);
  expect(shown()).toEqual([1]);
});

it('shows the tab of a file that was opened after the check, and says so when that tab is gone', async () => {
  list(waits(1, 2, 3));
  vi.mocked(openWaitingFile).mockImplementation(async id => id === 1 ? opens(1) : { state: 'open', document: id === 2 ? 1 : 77 });
  await mount(); await pass(3000);
  expect(order()).toEqual([1, 2, 3]);
  expect(shown()).toEqual([1]);
  expect(ui.root.findAll(node => node.type === 'button' && String(node.props['aria-label']).startsWith('Close '))).toHaveLength(1);
  expect(text()).toContain('A file from Windows could not be opened. 3.pdf: Its tab is closed. Open it again.');
});

it('names every file that failed until the user dismisses the message', async () => {
  list([]); await mount(); await pass(500);
  vi.mocked(openWaitingFile).mockImplementation(async id => { if (id !== 3) throw `Reason ${id}.`; return opens(id); });
  const arrive = async (id: number) => { list(waits(id)); await act(async () => { app.look!(); }); list([]); await pass(1000); };
  await arrive(1);
  expect(text()).toContain('"A file from Windows could not be opened. 1.pdf: Reason 1."');
  await arrive(2); await arrive(3);
  const both = '"2 files from Windows could not be opened. 1.pdf: Reason 1. 2.pdf: Reason 2."';
  expect(shown()).toEqual([3]);
  expect(text()).toContain(both);
  // The user goes on working, and something else fails.
  vi.mocked(openDocument).mockRejectedValueOnce('Another error.');
  await act(async () => { button('Open a file')!.props.onClick(); });
  expect(text()).toContain('"Another error."');
  expect(text()).toContain(both);
  act(() => ui.root.findAllByProps({ 'aria-label': 'Dismiss message about files from Windows' })[0].props.onClick());
  expect(text()).not.toContain('from Windows');
  await arrive(4);
  expect(text()).toContain('"A file from Windows could not be opened. 4.pdf: Reason 4."');
});

it('keeps an error the user may not have read beside its own', async () => {
  list([]); await mount(); await pass(500);
  vi.mocked(openDocument).mockRejectedValueOnce('The copy could not be saved.');
  await act(async () => { button('Open a file')!.props.onClick(); });
  list(waits(1, 2, 3)); vi.mocked(openWaitingFile).mockImplementation(async id => { if (id > 1) throw 'Damaged.'; return opens(id); });
  await act(async () => { app.look!(); }); await pass(3000);
  expect(shown()).toEqual([1]);
  expect(text()).toContain('"The copy could not be saved."');
  expect(text()).toContain('"2 files from Windows could not be opened. 2.pdf, 3.pdf: Damaged."');
});

it('says when the list of waiting files cannot be read', async () => {
  vi.stubGlobal('isTauri', true); vi.mocked(waitingFiles).mockRejectedValue('No answer.');
  await mount(); await pass(500);
  expect(text()).toContain('PDFs from Windows could not be opened. No answer.');
});

it('lists the files that failed together and opens the others', async () => {
  list(waits(1, 2, 3, 4), ['notes.txt']);
  vi.mocked(checkWaitingFile).mockImplementation(async id => { if (id === 1) throw 'Missing.'; return { state: 'ready' }; });
  vi.mocked(openWaitingFile).mockImplementation(async id => { if (id !== 3) throw id === 2 ? 'Damaged.' : 'Missing.'; return opens(3); });
  await mount(); await pass(4000);
  expect(shown()).toEqual([3]);
  expect(text()).toContain('4 files from Windows could not be opened. notes.txt: Only PDF files with a full path can be opened from Windows. 1.pdf, 4.pdf: Missing. 2.pdf: Damaged.');
});

it('waits for a password question and never answers it', async () => {
  list(waits(1, 2)); vi.mocked(openWaitingFile).mockResolvedValueOnce({ status: 'password_required', request_id: 5, name: '1.pdf', incorrect: false });
  await mount(); await pass(5000);
  expect(order()).toEqual([1]);
  expect(checkWaitingFile).not.toHaveBeenCalledWith(2);
  expect(text()).toContain(waitingText(waits(2)));
  act(() => button('Cancel password')!.props.onClick()); await pass(1000);
  expect(order()).toEqual([1, 2]);
});

it('asks the recovery question of one file before the next one opens', async () => {
  list(waits(1, 2)); vi.mocked(openWaitingFile).mockResolvedValueOnce(opens(1, { recovery: { revision: 1, currentPage: 0 } }));
  await mount(); await pass(5000);
  expect(text()).toContain('Recovery question: 1.pdf');
  expect(order()).toEqual([1]);
});

it('waits while a dialog is open, says so, and can be cancelled', async () => {
  let answer!: (value: { files: WaitingFile[]; refused: string[]; tooMany: string[]; unnamed: number }) => void;
  vi.mocked(waitingFiles).mockImplementation(() => new Promise(done => { answer = done; }));
  await mount();
  await act(async () => { ui.root.findAllByType('button').find(item => item.props.title === 'Create a PDF from an image')!.props.onClick(); });
  await act(async () => { answer({ files: waits(1, 2), refused: [], tooMany: [], unnamed: 0 }); }); await pass(3000);
  expect(checkWaitingFile).not.toHaveBeenCalled();
  expect(text()).toContain('2 PDFs from Windows are waiting: 1.pdf, 2.pdf.');
  await act(async () => { button('Do not open them')!.props.onClick(); });
  expect(cancelWaitingFiles).toHaveBeenCalledWith([1, 2]);
  await act(async () => { button('Close create dialog')!.props.onClick(); }); await pass(3000);
  expect(openWaitingFile).not.toHaveBeenCalled();
  expect(text()).not.toContain('waiting');
});

it('lets the next file go first when a server is slow, and keeps the app usable', async () => {
  let answer!: (value: { state: 'ready' }) => void;
  list(waits(1, 2)); vi.mocked(checkWaitingFile).mockImplementation(id => id === 1 ? new Promise(done => { answer = done; }) : Promise.resolve({ state: 'ready' }));
  await mount(); await pass(1000);
  expect(order()).toEqual([]);
  expect(button('Open a file')!.props.disabled).toBeFalsy();
  await pass(3000);
  expect(order()).toEqual([2]);
  expect(text()).toContain('1 PDF from Windows is waiting: 1.pdf. It opens as soon as it can be read.');
  await act(async () => { answer({ state: 'ready' }); }); await pass(600);
  expect(order()).toEqual([2, 1]);
  expect(checkWaitingFile).toHaveBeenCalledTimes(2);
});

it('asks before the window closes with files waiting', async () => {
  vi.mocked(checkWaitingFile).mockImplementation(() => new Promise(() => {}));
  list(waits(1)); await mount(); await pass(300);
  const preventDefault = vi.fn();
  act(() => app.close!({ preventDefault }));
  expect(preventDefault).toHaveBeenCalled();
  expect(text()).toContain('They will not be opened.');
  act(() => button('Cancel')!.props.onClick());
  expect(app.destroy).not.toHaveBeenCalled();
  act(() => app.close!({ preventDefault }));
  // One more file comes before the answer: the user has not been asked about it.
  vi.mocked(stopTakingFiles).mockResolvedValueOnce(false); list(waits(1, 2));
  await act(async () => { button('Close')!.props.onClick(); });
  expect(stopTakingFiles).toHaveBeenLastCalledWith([1]);
  expect(app.destroy).not.toHaveBeenCalled();
  expect(text()).toContain('They will not be opened.');
  await act(async () => { button('Close')!.props.onClick(); });
  expect(stopTakingFiles).toHaveBeenLastCalledWith([1, 2]);
  expect(app.destroy).toHaveBeenCalledOnce();
});

it('opens a file that comes while the app runs, and keeps the window open for one that comes as it closes', async () => {
  list([]); await mount(); await pass(500);
  list(waits(1)); await act(async () => { app.look!(); }); await pass(600);
  expect(order()).toEqual([1]);
  list([]); const preventDefault = vi.fn();
  await act(async () => { await app.close!({ preventDefault }); });
  expect(preventDefault).not.toHaveBeenCalled();
  vi.mocked(checkWaitingFile).mockImplementation(() => new Promise(() => {}));
  vi.mocked(stopTakingFiles).mockResolvedValueOnce(false); list(waits(2));
  await act(async () => { await app.close!({ preventDefault }); });
  expect(preventDefault).toHaveBeenCalledOnce();
  expect(text()).toContain('They will not be opened.');
});

it('says that waiting files will not open when unsaved edits are discarded too', async () => {
  list(waits(1, 2)); vi.mocked(openWaitingFile).mockResolvedValueOnce({ status: 'opened', document: pdf(1, true) });
  vi.mocked(checkWaitingFile).mockImplementation(id => id === 1 ? Promise.resolve({ state: 'ready' }) : new Promise(() => {}));
  await mount(); await pass(1500);
  act(() => app.close!({ preventDefault: vi.fn() }));
  expect(text()).toContain('Your original PDF has not been modified. PDFs from Windows are still waiting. They will not be opened.');
});

it('does not open while something is being typed', () => {
  const field = (label: string, value: string) => vi.stubGlobal('document', { querySelector: () => null, activeElement: { matches: () => true, getAttribute: () => label, value } });
  field('Find in document', 'word'); expect(typing(1e15)).toBe(false);
  field('Bookmark title', 'word'); expect(typing(1e15)).toBe(true);
  field('Bookmark title', ''); expect(typing(1e15)).toBe(false);
  vi.stubGlobal('document', { querySelector: () => ({}), activeElement: null }); expect(typing(1e15)).toBe(true);
  vi.stubGlobal('document', { querySelector: () => null, activeElement: null }); expect(typing(1e15)).toBe(false);
});

it('counts the files it does not name', () => {
  expect(failureText([])).toBe('');
  expect(failureText([{ name: 'a.pdf', reason: 'No.' }])).toBe('A file from Windows could not be opened. a.pdf: No.');
  expect(failureText([{ name: 'a.pdf', reason: 'No.' }, { name: 'b.pdf', reason: 'No.' }], 6)).toBe('8 files from Windows could not be opened. a.pdf, b.pdf: No. and 6 more.');
});
