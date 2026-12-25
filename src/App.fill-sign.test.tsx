import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import Viewer from './Viewer';
import { compareDocuments, checkMarks, closeDocument, deleteMark, documentMarks, forgetSignaturePicture, openDocument, placeMark, saveCopy, splitDocument, startLargeOcr, updateMark, type MarkList, type PlacedMark } from './bridge';
import type { FillSignView } from './FillSignLayer';
import { SIGNATURE_LINE, UNPROTECTED } from './FillSignTool';
import { today } from './fillSignInput';
import type { DocumentInfo } from './model';
import Organizer from './Organizer';
import { NO_CRASH_RECOVERY, PARTLY_NO_CRASH_RECOVERY } from './recoveryNotices';

type CloseRequest = { preventDefault: () => void };
const shell = vi.hoisted(() => ({ close: undefined as ((event: CloseRequest) => void) | undefined, drop: undefined as ((event: unknown) => void) | undefined, destroy: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onCloseRequested: async (handler: typeof shell.close) => { shell.close = handler; return () => {}; }, onDragDropEvent: async (handler: typeof shell.drop) => { shell.drop = handler; return () => {}; }, destroy: shell.destroy }) }));
vi.mock('./bridge', () => ({ native: true, compareDocuments: vi.fn(), comparisonProgress: vi.fn(async () => null), cancelComparison: vi.fn(async () => {}), openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(async () => {}), editPages: vi.fn(), saveCopy: vi.fn(), splitDocument: vi.fn(), documentAnnotations: vi.fn(() => new Promise(() => {})), documentPageLabels: vi.fn(async () => null), startLargeOcr: vi.fn(), ocrCapability: vi.fn(async () => ({ available: true, reason: null, language: 'eng', searchablePdfAvailable: true, searchablePdfReason: null, searchablePdfDpi: 150, searchablePdfMaxPages: 32, searchablePdfMaxPixels: 33_554_432, searchablePdfMaxWords: 100_000, searchablePdfMaxTextBytes: 8_388_608, searchablePdfCharacters: 'Unicode words without control or whitespace characters' })), recoveryOffers: vi.fn(async () => []), documentMarks: vi.fn(), checkMarks: vi.fn(), placeMark: vi.fn(), updateMark: vi.fn(), deleteMark: vi.fn(), forgetSignaturePicture: vi.fn(async () => {}), chooseSignaturePicture: vi.fn(), signaturePicturePreview: vi.fn() }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));
vi.mock('./Organizer', () => ({ default: () => <div /> }));
vi.mock('./LargeOcrPanel', () => ({ default: () => null }));

const document = (revision = 0, id = 1): DocumentInfo => ({ id, name: `filled${id}.pdf`, path: `C:/filled${id}.pdf`, pages: [{ width: 600, height: 800 }, { width: 600, height: 800 }], revision, dirty: revision > 0, can_undo: revision > 0, can_redo: false });
const rect = { x: .1, y: .1, width: .3, height: .1 };
const mark = (extra: Partial<PlacedMark> = {}): PlacedMark => ({ id: 'mine', page: 0, rect, turned: 0, kind: 'text', text: 'Hello', size: 12, colour: [0, 0, 0], ...extra });
let marks: PlacedMark[] = [];
const list = (extra: Partial<MarkList> = {}) => vi.mocked(documentMarks).mockImplementation(async (documentId, revision) => ({ documentId, revision, reason: null, unprotected: false, marks, ...extra }));
class FakeElement {
  constructor(private readonly within: string[] = [], private readonly text = false) {}
  matches() { return this.text; }
  closest(selector: string) { return selector.split(',').some(part => this.within.includes(part)) ? this : null; }
}
const captured = new Map<string, (event: unknown) => void>();
let keydown: ((event: unknown) => void) | undefined;
beforeEach(() => {
  vi.clearAllMocks(); captured.clear(); keydown = undefined; marks = []; const storage = new Map<string, string>();
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: (type: string, listener: (event: unknown) => void) => { if (type === 'keydown') keydown = listener; }, removeEventListener: vi.fn() });
  vi.stubGlobal('Element', FakeElement);
  vi.stubGlobal('document', { querySelector: () => null, addEventListener: (type: string, listener: (event: unknown) => void) => captured.set(type, listener), removeEventListener: (type: string) => captured.delete(type) });
  list(); vi.mocked(placeMark).mockResolvedValue(document(1));
});
afterEach(() => vi.unstubAllGlobals());

const labelled = (ui: ReactTestRenderer, label: string) => ui.root.findByProps({ 'aria-label': label });
const named = (ui: ReactTestRenderer, text: string) => ui.root.findAllByType('button').find(item => item.children.join('') === text)!;
const press = (ui: ReactTestRenderer, text: string) => act(async () => named(ui, text).props.onClick());
const shown = (ui: ReactTestRenderer) => JSON.stringify(ui.toJSON());
const view = (ui: ReactTestRenderer) => ui.root.findByType(Viewer).props.fill as FillSignView | undefined;
async function open(id = 1, ui?: ReactTestRenderer, revision = 0) {
  if (!ui) await act(async () => { ui = create(<App />); });
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: document(revision, id) });
  await act(async () => ui!.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick());
  return ui!;
}
const start = async (revision = 0) => { const ui = await open(1, undefined, revision); await act(async () => labelled(ui, 'Fill & Sign').props.onClick()); return ui; };
const click = (ui: ReactTestRenderer, page = 0) => act(async () => view(ui)!.onPlace(page, [.5, .5]));
async function type(ui: ReactTestRenderer, text: string) { await click(ui); await act(async () => view(ui)!.onText(text)); }
const send = async (kind: 'click' | 'keydown', event: object, target = new FakeElement()) => {
  const sent = { key: '', ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, target, preventDefault: vi.fn(), stopPropagation: vi.fn(), ...event };
  await act(async () => captured.get(kind)?.(sent));
  return sent.stopPropagation.mock.calls.length > 0;
};
const field = new FakeElement(['[data-fill-surface]'], true);
const closeWindow = async () => { const event = { preventDefault: vi.fn() }; await act(async () => shell.close!(event)); return event.preventDefault.mock.calls.length > 0; };

it('types a line of text and adds it once, trimmed, in the chosen size and colour', async () => {
  const ui = await start();
  await type(ui, ' Paid '); expect(placeMark).not.toHaveBeenCalled();
  await act(async () => labelled(ui, 'Text size').props.onChange({ target: { value: '18' } }));
  await act(async () => labelled(ui, 'Colour: Blue').props.onClick());
  await press(ui, 'Add text');
  const [id, revision, page, sent, current] = vi.mocked(placeMark).mock.calls[0];
  expect([id, revision, page, current]).toEqual([1, 0, 0, 0]); expect(sent.kind).toEqual({ text: { text: 'Paid', size: 18 } }); expect(sent.colour[2]).toBeGreaterThan(sent.colour[0]);
  expect('width' in sent).toBe(false); expect(placeMark).toHaveBeenCalledOnce(); expect(view(ui)!.draft).toBeNull();
  act(() => ui.unmount());
});

it('starts a date with today, which can be changed before it is added', async () => {
  const ui = await start();
  await press(ui, 'Date'); await click(ui, 1);
  expect(view(ui)!.draft).toMatchObject({ page: 1, tool: 'date', text: today() }); expect(placeMark).not.toHaveBeenCalled();
  await act(async () => view(ui)!.onText('1 May 2027')); await press(ui, 'Add date');
  expect(vi.mocked(placeMark).mock.calls[0][3].kind).toEqual({ text: { text: '1 May 2027', size: 12 } });
  act(() => ui.unmount());
});

it('shows a mark as pending while the app waits for it, blocks saving and closing meanwhile, then lists it', async () => {
  let settle!: (info: DocumentInfo) => void;
  vi.mocked(placeMark).mockImplementation(() => new Promise(resolve => { settle = resolve; }));
  const ui = await start(); await press(ui, 'Tick'); await click(ui);
  expect(view(ui)!.pending).toMatchObject({ page: 0 }); expect(view(ui)!.active).toBe(false);
  expect(labelled(ui, 'Save a copy').props.disabled).toBe(true); expect(await closeWindow()).toBe(true);
  marks = [mark({ id: 'new', kind: 'tick', text: undefined })];
  await act(async () => settle(document(1)));
  expect(view(ui)!.pending).toBeNull(); expect(view(ui)!.marks).toHaveLength(1); expect(view(ui)!.refocus!.current).toBe('new');
  act(() => ui.unmount());
});

it('takes a refused mark away again and says why', async () => {
  vi.mocked(placeMark).mockRejectedValue('Signed or certified PDFs cannot take marks.');
  const ui = await start(); await press(ui, 'Cross'); await click(ui);
  expect(view(ui)!.pending).toBeNull(); expect(shown(ui)).toContain('The cross was not added. Signed or certified PDFs cannot take marks.');
  act(() => ui.unmount());
});

it('says before anything is placed why a PDF cannot take marks, or that its copy is unprotected', async () => {
  list({ reason: 'This PDF is signed.' });
  const ui = await start(); expect(shown(ui)).toContain('Fill & Sign is unavailable. This PDF is signed.'); expect(view(ui)).toBeUndefined();
  act(() => ui.unmount());
  list({ unprotected: true });
  const other = await start(); expect(shown(other)).toContain(UNPROTECTED); expect(view(other)!.active).toBe(true);
  act(() => other.unmount());
});

it('asks for a signature first, keeps it for more than one place, and shows what it is not', async () => {
  const ui = await start(); await press(ui, 'Signature');
  expect(shown(ui)).toContain(SIGNATURE_LINE); expect(named(ui, 'Place on page 1').props.disabled).toBe(true);
  await click(ui); expect(placeMark).not.toHaveBeenCalled();
  await act(async () => labelled(ui, 'Name to sign with').props.onChange({ target: { value: 'A Name' } })); expect(await closeWindow()).toBe(true);
  await press(ui, 'Use signature');
  await click(ui); await click(ui);
  expect(vi.mocked(placeMark).mock.calls.map(call => call[3].kind)).toEqual(Array(2).fill({ signatureText: { text: 'A Name', size: 24 } }));
  await press(ui, 'Remove signature'); expect(forgetSignaturePicture).toHaveBeenCalled(); expect(named(ui, 'Place on page 1').props.disabled).toBe(true);
  act(() => ui.unmount());
});

it('counts typed text as unsaved for this PDF only, and everything that needs it waits', async () => {
  const ui = await open(1); await open(2, ui); await act(async () => labelled(ui, 'Fill & Sign').props.onClick());
  await type(ui, 'Note');
  expect(shown(ui)).toContain('Unsaved changes'); expect(await closeWindow()).toBe(true); expect(shown(ui)).toContain('Finish or discard the text in progress before closing.');
  const refuses = async (action: () => unknown) => { await act(async () => labelled(ui, 'Dismiss message').props.onClick()); await act(async () => { action(); }); expect(shown(ui)).toContain('Finish or discard the text in progress first.'); expect(view(ui)!.draft).toMatchObject({ text: 'Note' }); };
  const tool = (name: string) => ui.root.findAllByType('button').find(item => item.children.some(child => typeof child !== 'string' && child.children.join('') === name))!;
  await refuses(() => labelled(ui, 'Save a copy').props.onClick());
  await refuses(() => labelled(ui, 'Print').props.onClick());
  await refuses(() => tool('Redact a PDF').props.onClick());
  await refuses(() => tool('Export page as image').props.onClick());
  await refuses(() => ui.root.findAllByType('button').find(item => item.props.title === 'Recognize text on the current page in English')!.props.onClick());
  await refuses(() => tool('filled1.pdf').props.onClick());
  await act(async () => ui.root.findByProps({ 'aria-controls': 'app-menu' }).props.onClick());
  await refuses(() => named(ui, 'Create searchable OCR copy\u2026').props.onClick());
  await act(async () => shell.drop!({ payload: { type: 'drop', paths: ['C:/other.pdf'] } })); expect(shown(ui)).toContain('before opening a dropped PDF');
  expect(saveCopy).not.toHaveBeenCalled(); expect(startLargeOcr).not.toHaveBeenCalled();
  await act(async () => labelled(ui, 'Close filled1.pdf').props.onClick()); expect(closeDocument).toHaveBeenLastCalledWith(1);
  await act(async () => labelled(ui, 'Close filled2.pdf').props.onClick()); expect(closeDocument).toHaveBeenCalledOnce();
  await press(ui, 'Discard and close'); expect(closeDocument).toHaveBeenLastCalledWith(2); expect(await closeWindow()).toBe(false);
  act(() => ui.unmount());
});

it('adds the typed text on a click or an app shortcut elsewhere, which does nothing else, and when the tool is left', async () => {
  const ui = await start();
  await type(ui, 'One');
  expect(await send('click', {}, field)).toBe(false); for (const event of [{ key: 'a' }, { key: 'z', ctrlKey: true }, { key: 's', ctrlKey: true, altKey: true }]) expect(await send('keydown', event, field)).toBe(false);
  expect(placeMark).not.toHaveBeenCalled(); expect(await send('click', {})).toBe(true); expect(placeMark).toHaveBeenCalledOnce();
  await type(ui, 'Two'); expect(await send('keydown', { key: 's', ctrlKey: true }, field)).toBe(true); expect(placeMark).toHaveBeenCalledTimes(2); expect(saveCopy).not.toHaveBeenCalled();
  await type(ui, 'Three'); await act(async () => labelled(ui, 'Draw shapes (S)').props.onClick()); expect(placeMark).toHaveBeenCalledTimes(3);
  act(() => ui.unmount());
});

it('keeps refused text with the reason, places nothing over it, and offers to discard it on Ctrl+W', async () => {
  vi.mocked(placeMark).mockRejectedValue('This text does not fit on the page here.');
  const ui = await start(); await type(ui, 'Too long'); await press(ui, 'Add text');
  expect(ui.root.findByProps({ id: 'fill-status' }).props.role).toBe('alert'); expect(view(ui)!.draft).toMatchObject({ text: 'Too long', refusals: 1 });
  await click(ui); await act(async () => view(ui)!.onSelect(mark())); expect(view(ui)!.draft).toMatchObject({ text: 'Too long' });
  expect(await send('keydown', { key: 'w', ctrlKey: true }, field)).toBe(false);
  await act(async () => keydown!({ key: 'w', ctrlKey: true, altKey: false, metaKey: false, shiftKey: false, preventDefault: vi.fn(), target: field }));
  expect(shown(ui)).toContain('Discard unsaved edits?'); await press(ui, 'Cancel');
  await press(ui, 'Discard'); await press(ui, 'Discard text'); expect(view(ui)!.draft).toBeNull();
  act(() => ui.unmount());
});

it('does not combine, insert, replace or split while refused text would be left out', async () => {
  vi.mocked(placeMark).mockRejectedValue('This text does not fit on the page here.');
  const ui = await open(2); await open(1, ui, 1); await act(async () => labelled(ui, 'Fill & Sign').props.onClick());
  await type(ui, 'Too long'); await press(ui, 'Add text');
  await act(async () => ui.root.findByProps({ title: 'Combine files' }).props.onClick());
  expect(ui.root.findAllByProps({ 'aria-label': 'First PDF' })).toHaveLength(0); expect(shown(ui)).toContain('Finish or discard the text in progress first.');
  await act(async () => ui.root.findByProps({ title: 'Organize pages' }).props.onClick());
  const { insert, replace, split } = ui.root.findByType(Organizer).props;
  await act(async () => { insert(); replace([1]); }); expect(ui.root.findAllByProps({ 'aria-label': 'Donor PDF' })).toHaveLength(0);
  await act(async () => expect(await split(1)).toBeNull()); expect(splitDocument).not.toHaveBeenCalled();
  act(() => ui.root.findByType(Organizer).props.close()); expect(view(ui)!.draft).toMatchObject({ text: 'Too long' });
  act(() => ui.unmount());
});

it('does not compare while refused text would be left out, whether the panel is open or not', async () => {
  vi.mocked(placeMark).mockRejectedValue('This text does not fit on the page here.');
  const ui = await open(2); await open(1, ui, 1); const compare = () => act(async () => ui.root.findByProps({ title: 'Compare files' }).props.onClick());
  const panel = () => ui.root.findAllByProps({ 'aria-label': 'Old file' });
  await compare(); expect(panel()).not.toHaveLength(0);
  await act(async () => labelled(ui, 'Fill & Sign').props.onClick()); await type(ui, 'Too long'); await press(ui, 'Add text');
  await press(ui, 'Compare text'); expect(compareDocuments).not.toHaveBeenCalled(); expect(shown(ui)).toContain('Finish or discard the text in progress first.');
  await act(async () => labelled(ui, 'Close compare').props.onClick()); await compare(); expect(panel()).toHaveLength(0);
  expect(view(ui)!.draft).toMatchObject({ text: 'Too long' });
  act(() => ui.unmount());
});

it('drops blank text without asking', async () => {
  const ui = await start(); await type(ui, '  '); expect(captured.has('click')).toBe(false); expect(await closeWindow()).toBe(false);
  await act(async () => view(ui)!.onFinish()); expect(view(ui)!.draft).toBeNull(); expect(placeMark).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('changes, moves, resizes and deletes a mark, sending only what changed', async () => {
  marks = [mark(), mark({ id: 'sign', kind: 'signaturePicture', text: undefined, size: undefined })];
  vi.mocked(updateMark).mockResolvedValueOnce(document(1)).mockResolvedValueOnce(document(2)).mockResolvedValueOnce(document(3)); vi.mocked(deleteMark).mockResolvedValue(document(4));
  const ui = await start();
  await act(async () => view(ui)!.onSelect(marks[0]));
  await press(ui, 'Move right'); expect(vi.mocked(updateMark).mock.calls[0].slice(2)).toEqual(['mine', { x: expect.closeTo(.1 + 5 / 600), y: .1 }, 0]);
  await act(async () => labelled(ui, 'Text').props.onChange({ target: { value: 'Changed' } }));
  expect(named(ui, 'Smaller')).toBeUndefined(); await press(ui, 'Close'); expect(shown(ui)).toContain('will be lost'); await press(ui, 'Apply');
  expect(vi.mocked(updateMark).mock.calls[1].slice(1, 4)).toEqual([1, 'mine', { text: 'Changed' }]);
  await act(async () => view(ui)!.onSelect(marks[1])); expect(shown(ui)).toContain(SIGNATURE_LINE);
  expect(ui.root.findAllByProps({ 'aria-label': 'Text' })).toHaveLength(0);
  await press(ui, 'Larger'); expect(vi.mocked(updateMark).mock.calls[2][3]).toMatchObject({ width: expect.closeTo(.345), height: expect.closeTo(.115) });
  await press(ui, 'Delete signature'); expect(deleteMark).toHaveBeenCalledExactlyOnceWith(1, 3, 'sign', 0); expect(ui.root.findAllByProps({ id: 'mark-title' })).toHaveLength(0);
  act(() => ui.unmount());
});

it('says that a saved copy fixes the marks, and asks first when one is hidden or covered', async () => {
  marks = [mark()]; vi.mocked(checkMarks).mockResolvedValue({ marks: 1, notices: [] });
  vi.mocked(saveCopy).mockResolvedValue({ path: 'C:/copy.pdf', document: document(1) });
  const ui = await start(1);
  await act(async () => labelled(ui, 'Save a copy').props.onClick());
  expect(saveCopy).toHaveBeenCalledOnce(); expect(shown(ui)).toContain('cannot be moved or deleted there');
  vi.mocked(checkMarks).mockResolvedValue({ marks: 1, notices: [{ page: 0, id: 'mine', kind: 'hidden' }, { page: 1, id: 'x', kind: 'covered' }] });
  await act(async () => { void labelled(ui, 'Save a copy').props.onClick(); });
  expect(saveCopy).toHaveBeenCalledOnce(); expect(shown(ui)).toContain('On page 1, something you added is outside the cropped area.'); expect(shown(ui)).toContain('On page 2'); expect(await closeWindow()).toBe(true);
  // The question holds the keyboard like every other dialog.
  const find = { key: 'f', ctrlKey: true, altKey: false, metaKey: false, shiftKey: false, preventDefault: vi.fn(), target: null }; await act(async () => keydown!(find)); expect(find.preventDefault).not.toHaveBeenCalled();
  await press(ui, 'Cancel'); expect(saveCopy).toHaveBeenCalledOnce(); expect(labelled(ui, 'Save a copy').props.disabled).toBe(false);
  await act(async () => { void labelled(ui, 'Save a copy').props.onClick(); }); await press(ui, 'Save anyway'); expect(saveCopy).toHaveBeenCalledTimes(2);
  // Only the pages that go into the copy count, and splitting asks too.
  await act(async () => ui.root.findAllByType('button').find(item => item.children.some(child => typeof child !== 'string' && child.children.join('') === 'Organize pages'))!.props.onClick());
  await act(async () => ui.root.findByType(Organizer).props.save([1])); expect(saveCopy).toHaveBeenCalledTimes(3); expect(checkMarks).toHaveBeenCalledTimes(3);
  await act(async () => { void ui.root.findByType(Organizer).props.split(1); }); expect(splitDocument).not.toHaveBeenCalled(); await press(ui, 'Cancel'); expect(splitDocument).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('takes over from Select, and marks a tab as without crash recovery only for edits recovery does not hold', async () => {
  const ui = await start(); expect(ui.root.findByType(Viewer).props.hand).toBe(false);
  await press(ui, 'Tick'); await click(ui);
  expect(placeMark).toHaveBeenCalledOnce(); expect(ui.root.findAllByProps({ 'aria-label': NO_CRASH_RECOVERY })).toHaveLength(0); expect(ui.root.findAllByProps({ 'aria-label': PARTLY_NO_CRASH_RECOVERY })).toHaveLength(0);
  vi.mocked(placeMark).mockResolvedValue({ ...document(2), outside_recovery: 'also', overlay_version: 1 }); await click(ui);
  expect(ui.root.findAllByProps({ 'aria-label': PARTLY_NO_CRASH_RECOVERY })).not.toHaveLength(0); expect(ui.root.findAllByProps({ 'aria-label': NO_CRASH_RECOVERY })).toHaveLength(0);
  await act(async () => labelled(ui, 'Pan document').props.onClick()); expect(view(ui)).toBeUndefined(); expect(ui.root.findByType(Viewer).props.hand).toBe(true);
  await act(async () => labelled(ui, 'Fill & Sign').props.onClick()); expect(ui.root.findByType(Viewer).props.hand).toBe(false); expect(view(ui)!.active).toBe(true);
  act(() => ui.unmount());
});

it('turns the tool off when another tab is chosen', async () => {
  const ui = await open(1); await open(2, ui); await act(async () => labelled(ui, 'Fill & Sign').props.onClick());
  await act(async () => ui.root.findAllByType('button').find(item => item.children.some(child => typeof child !== 'string' && child.children.join('') === 'filled1.pdf'))!.props.onClick());
  expect(labelled(ui, 'Fill & Sign').props['aria-pressed']).toBe(false); expect(view(ui)).toBeUndefined();
  act(() => ui.unmount());
});
