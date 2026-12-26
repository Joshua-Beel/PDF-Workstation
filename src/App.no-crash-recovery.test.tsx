import { act, create, type ReactTestInstance, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import DocumentProperties from './DocumentProperties';
import { checkpointRecovery, closeDocument, discardRecovery, editPages, ocrCapability, openDocument, ownerUnlockDocument, documentProperties, saveCopy, setAsideRecovery, type OpenResult } from './bridge';
import type { DocumentInfo } from './model';
import { NO_CRASH_RECOVERY, PARTLY_NO_CRASH_RECOVERY, OWNER_UNLOCKED_NOTICE, withoutCrashRecovery } from './recoveryNotices';

const nativeWindow = vi.hoisted(() => ({ close: null as null | ((event: { preventDefault: () => void }) => void), destroy: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({
  onCloseRequested: vi.fn((handler: (event: { preventDefault: () => void }) => void) => { nativeWindow.close = handler; return Promise.resolve(vi.fn()); }),
  destroy: nativeWindow.destroy,
}) }));
vi.mock('./bridge', () => ({
  native: true, documentMarks: async () => ({ marks: [] }), openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), discardRecovery: vi.fn(), checkpointRecovery: vi.fn(),
  ownerUnlockDocument: vi.fn(), documentProperties: vi.fn(), setAsideRecovery: vi.fn(), showQuarantineFolder: vi.fn(),
  editPages: vi.fn(), saveCopy: vi.fn(), createPdfFromImage: vi.fn(), documentPageLabels: vi.fn(), documentFormFields: vi.fn(),
  ocrCapability: vi.fn().mockResolvedValue({ available: false, reason: 'Unavailable.', language: null, searchablePdfAvailable: false, searchablePdfReason: 'Unavailable.', searchablePdfDpi: null, searchablePdfMaxPages: 32, searchablePdfMaxPixels: 33_554_432, searchablePdfMaxWords: 100_000, searchablePdfMaxTextBytes: 8_388_608, searchablePdfCharacters: null }),
}));
const panel = vi.hoisted(() => ({ reply: null as null | ((document: object) => void) }));
vi.mock('./BookmarksPanel', () => ({ default: ({ onDocument }: { onDocument: (document: object) => void }) => { panel.reply = onDocument; return null; } }));
vi.mock('./Viewer', () => ({ default: ({ document, textAccess }: { document: DocumentInfo; textAccess: number }) => <div data-viewed-document={document.id} data-text-access={textAccess}>{document.name}</div> }));

const first: DocumentInfo = { id: 1, name: 'a.pdf', path: 'C:/a.pdf', pages: [{ width: 612, height: 792 }], revision: 3, dirty: true, can_undo: true, can_redo: false };
const second: DocumentInfo = { ...first, id: 2, name: 'b.pdf', path: 'C:/b.pdf', revision: 5 };
const clean = (document: DocumentInfo): DocumentInfo => ({ ...document, revision: 0, dirty: false, can_undo: false });
const HELD = 'Recovery data for this PDF is in use elsewhere.';
let ui: ReactTestRenderer;

beforeEach(() => {
  vi.resetAllMocks(); nativeWindow.close = null; nativeWindow.destroy.mockResolvedValue(undefined);
  vi.stubGlobal('window', { localStorage: { getItem: () => null, setItem: vi.fn() }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.mocked(ocrCapability).mockResolvedValue({ available: false, reason: 'Unavailable.', language: null, searchablePdfAvailable: false, searchablePdfReason: 'Unavailable.', searchablePdfDpi: null, searchablePdfMaxPages: 32, searchablePdfMaxPixels: 33_554_432, searchablePdfMaxWords: 100_000, searchablePdfMaxTextBytes: 8_388_608, searchablePdfCharacters: null });
  vi.mocked(closeDocument).mockResolvedValue(undefined);
  vi.mocked(discardRecovery).mockImplementation(async (id, revision) => ({ documentId: id, revision }));
  vi.mocked(checkpointRecovery).mockImplementation(async (id, revision, currentPage) => ({ documentId: id, revision, currentPage }));
});
afterEach(() => { if (ui) act(() => ui.unmount()); vi.unstubAllGlobals(); });

const buttons = () => ui.root.findAllByType('button');
const labelled = (label: string) => buttons().find(button => button.props['aria-label'] === label)!;
const press = async (text: string) => { await act(async () => buttons().find(button => button.children.includes(text))!.props.onClick()); };
const tab = (name: string) => buttons().find(button => button.findAllByType('span').some(span => span.children.includes(name) || span.children.includes(name + ' *')) || button.children.includes(name))!;
const marked = (name: string) => tab(name).findAllByProps({ role: 'img', 'aria-label': NO_CRASH_RECOVERY }).length > 0;
const partly = (name: string) => tab(name).findAllByProps({ role: 'img', 'aria-label': PARTLY_NO_CRASH_RECOVERY }).length > 0;
const text = (node: ReactTestInstance | string): string => typeof node === 'string' ? node : node.children.map(text).join('');
const banner = () => ui.root.findAllByProps({ 'data-no-crash-recovery': true }).map(text).join('');
const spoken = () => ui.root.findAllByProps({ 'aria-live': 'polite', 'aria-atomic': 'true' }).map(text).join('|');
async function mount(...results: OpenResult[]) {
  for (const result of results) vi.mocked(openDocument).mockResolvedValueOnce(result);
  await act(async () => { ui = create(<App />); await Promise.resolve(); });
  for (const _ of results) await press('Open a file');
}
const opened = (document: DocumentInfo, extra: object = {}): OpenResult => ({ status: 'opened', document, ...extra } as OpenResult);
async function failWindowClose() {
  nativeWindow.destroy.mockRejectedValueOnce(new Error('window stayed open'));
  act(() => nativeWindow.close!({ preventDefault: vi.fn() }));
  await press('Discard and close');
}

it('keeps the notice with the PDF it is about, marks its tab and keeps it through other work', async () => {
  await mount(opened(clean(first), { notice: HELD }), opened(clean(second)));
  expect(banner()).toBe('');
  expect(marked('a.pdf')).toBe(true); expect(marked('b.pdf')).toBe(false);
  expect(spoken()).toContain(`${NO_CRASH_RECOVERY}: a.pdf`);
  await act(async () => tab('a.pdf').props.onClick());
  expect(banner()).toBe(HELD); expect(spoken()).toContain(HELD);
  vi.mocked(editPages).mockRejectedValueOnce('Another window owns recovery for this PDF.');
  await act(async () => labelled('Undo').props.onClick());
  expect(editPages).toHaveBeenCalledOnce();
  expect(banner()).toBe(HELD); expect(marked('a.pdf')).toBe(true);
  await act(async () => tab('b.pdf').props.onClick());
  expect(banner()).toBe('');
});

it('clears the notice and the mark once an edit in that tab is protected again', async () => {
  await mount(opened(clean(first), { notice: HELD }));
  expect(banner()).toBe(HELD);
  vi.mocked(editPages).mockResolvedValueOnce({ ...first, revision: 1 });
  await act(async () => labelled('Undo').props.onClick());
  expect(banner()).toBe(''); expect(marked('a.pdf')).toBe(false); expect(spoken()).not.toContain(NO_CRASH_RECOVERY);
});

it('says so in the tab that lost crash recovery when the window could not close', async () => {
  await mount(opened(first), opened(second));
  vi.mocked(checkpointRecovery).mockRejectedValueOnce('The source PDF changed outside the app; recovery was not updated.');
  await failWindowClose();
  expect(marked('a.pdf')).toBe(true); expect(marked('b.pdf')).toBe(false);
  expect(banner()).toBe('');
  await act(async () => tab('a.pdf').props.onClick());
  expect(banner()).toBe(withoutCrashRecovery(['a.pdf']));
  act(() => labelled('Dismiss message').props.onClick());
  expect(banner()).toBe(withoutCrashRecovery(['a.pdf']));
  await failWindowClose();
  expect(banner()).toBe(''); expect(marked('a.pdf')).toBe(false);
});

it('creates crash recovery again when a single tab was discarded but could not close', async () => {
  await mount(opened(first));
  vi.mocked(closeDocument).mockRejectedValueOnce('PDF worker unavailable');
  await act(async () => labelled('Close a.pdf').props.onClick());
  await press('Discard and close');
  expect(vi.mocked(checkpointRecovery).mock.calls).toEqual([[1, 3, 0]]);
  expect(JSON.stringify(ui.toJSON())).toContain('PDF worker unavailable');
  expect(marked('a.pdf')).toBe(false); expect(banner()).toBe('');
});

it('says so when a single tab was discarded, could not close and could not be protected again', async () => {
  await mount(opened(first));
  vi.mocked(closeDocument).mockRejectedValueOnce('PDF worker unavailable');
  vi.mocked(checkpointRecovery).mockRejectedValueOnce('Recovery is unavailable.');
  await act(async () => labelled('Close a.pdf').props.onClick());
  await press('Discard and close');
  expect(marked('a.pdf')).toBe(true); expect(banner()).toBe(withoutCrashRecovery(['a.pdf']));
  await act(async () => labelled('Close a.pdf').props.onClick());
  await press('Discard and close');
  expect(ui.root.findAllByProps({ 'aria-label': NO_CRASH_RECOVERY })).toHaveLength(0);
  expect(spoken()).not.toContain(NO_CRASH_RECOVERY);
});

it('marks bookmark and page-label edits, says when page edits beside them are covered, and stops once they are saved', async () => {
  const only: DocumentInfo = { ...first, revision: 0, outside_recovery: 'only' };
  await mount(opened(only), opened(clean(second)));
  expect(marked('a.pdf')).toBe(true); expect(partly('a.pdf')).toBe(false); expect(marked('b.pdf')).toBe(false); expect(banner()).toBe('');
  expect(spoken()).toContain(`${NO_CRASH_RECOVERY}: a.pdf`);
  await act(async () => tab('a.pdf').props.onClick());
  vi.mocked(editPages).mockResolvedValueOnce({ ...first, revision: 1, outside_recovery: 'also' });
  await act(async () => labelled('Undo').props.onClick());
  expect(marked('a.pdf')).toBe(false); expect(partly('a.pdf')).toBe(true);
  await act(async () => tab('b.pdf').props.onClick());
  expect(spoken()).toContain(`${PARTLY_NO_CRASH_RECOVERY}: a.pdf`); expect(spoken()).not.toContain(`${NO_CRASH_RECOVERY}: a.pdf`);
  await act(async () => tab('a.pdf').props.onClick());
  vi.mocked(editPages).mockResolvedValueOnce({ ...first, revision: 2, outside_recovery: 'only' });
  await act(async () => labelled('Undo').props.onClick());
  expect(marked('a.pdf')).toBe(true); expect(partly('a.pdf')).toBe(false);
  vi.mocked(saveCopy).mockResolvedValueOnce({ path: 'C:/copy.pdf', document: { ...first, revision: 2 } });
  await act(async () => { buttons().find(button => text(button).includes('Save a copy') || button.props['aria-label'] === 'Save a copy')!.props.onClick(); });
  expect(saveCopy).toHaveBeenCalledOnce(); expect(marked('a.pdf')).toBe(false); expect(partly('a.pdf')).toBe(false);
});

it('keeps the mark for a bookmark edit whose reply came before that of an earlier save', async () => {
  const before: DocumentInfo = { ...first, outside_recovery: 'also', overlay_version: 1 };
  await mount(opened(before));
  await act(async () => labelled('Bookmarks').props.onClick());
  let finish: (saved: { path: string; document: DocumentInfo }) => void = () => {};
  vi.mocked(saveCopy).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  await act(async () => { buttons().find(button => text(button).includes('Save a copy') || button.props['aria-label'] === 'Save a copy')!.props.onClick(); });
  act(() => panel.reply!({ ...before, overlay_version: 2 }));
  await act(async () => finish({ path: 'C:/copy.pdf', document: { ...first, overlay_version: 1 } }));
  expect(partly('a.pdf')).toBe(true); expect(JSON.stringify(ui.toJSON())).toContain('Saved a copy to C:/copy.pdf');
  act(() => panel.reply!({ ...first, overlay_version: 1 }));
  expect(partly('a.pdf')).toBe(true);
  act(() => panel.reply!({ ...first, overlay_version: 3 }));
  expect(partly('a.pdf')).toBe(false);
});

it('shows the full mark when nothing in the tab has crash recovery', async () => {
  await mount(opened({ ...clean(first), outside_recovery: 'also' }, { notice: HELD }));
  expect(marked('a.pdf')).toBe(true); expect(partly('a.pdf')).toBe(false);
});

it.each(['Bookmark', 'Page-label'])('keeps the mark and adds no failure notice when a tab with only %s edits could not close', async kind => {
  await mount(opened({ ...first, outside_recovery: 'only' }));
  vi.mocked(closeDocument).mockRejectedValueOnce('PDF worker unavailable');
  vi.mocked(checkpointRecovery).mockRejectedValueOnce(`${kind} edits are not included in recovery points. Save a copy to keep them.`);
  await act(async () => labelled('Close a.pdf').props.onClick());
  await press('Discard and close');
  expect(checkpointRecovery).toHaveBeenCalledOnce();
  expect(marked('a.pdf')).toBe(true); expect(banner()).toBe('');
  expect(JSON.stringify(ui.toJSON())).toContain('PDF worker unavailable');
});

it('does not touch recovery when the discard itself was refused', async () => {
  await mount(opened(first));
  vi.mocked(discardRecovery).mockRejectedValueOnce('Recovery is unavailable.');
  await act(async () => labelled('Close a.pdf').props.onClick());
  await press('Discard and close');
  expect(checkpointRecovery).not.toHaveBeenCalled(); expect(closeDocument).not.toHaveBeenCalled();
  expect(marked('a.pdf')).toBe(false);
});

it('marks a tab whose recovery data is blocked until that data is set aside', async () => {
  await mount(opened(clean(first), { blocked: { kind: 'newer', notice: 'Blocked.' } }));
  expect(marked('a.pdf')).toBe(true);
  vi.mocked(setAsideRecovery).mockResolvedValue([1]);
  await press('Set aside…'); await press('Set aside');
  expect(marked('a.pdf')).toBe(false);
});

it('keeps saying that a PDF unlocked with the owner password has no crash recovery', async () => {
  await mount(opened(clean(first)));
  vi.mocked(documentProperties).mockReturnValue(new Promise(() => {})); vi.mocked(ownerUnlockDocument).mockResolvedValue(undefined);
  act(() => ui.root.findByProps({ 'aria-expanded': false }).props.onClick());
  await press('Document properties… ');
  act(() => ui.root.findByType(DocumentProperties).props.onUnlocked());
  act(() => ui.root.findByType(DocumentProperties).props.close());
  expect(marked('a.pdf')).toBe(true); expect(banner()).toBe(OWNER_UNLOCKED_NOTICE);
  vi.mocked(editPages).mockResolvedValueOnce({ ...first, revision: 1 });
  await act(async () => labelled('Undo').props.onClick());
  expect(marked('a.pdf')).toBe(true); expect(banner()).toBe(OWNER_UNLOCKED_NOTICE);
});

it('says as it opens that a PDF is for viewing only, without calling it unprotected', async () => {
  const reason = 'This PDF cannot be edited or saved safely.';
  await mount(opened(clean(first), { view_only: reason }));
  expect(text(ui.root)).toContain(reason);
  expect(marked('a.pdf')).toBe(false); expect(banner()).toBe('');
});

it('tells the viewer to ask for text again after an owner unlock', async () => {
  vi.mocked(documentProperties).mockReturnValue(new Promise(() => {}));
  await mount(opened(clean(first)));
  const access = () => ui.root.find(node => node.type === 'div' && node.props['data-viewed-document'] === 1).props['data-text-access'];
  const before = access();
  act(() => ui.root.findByProps({ 'aria-expanded': false }).props.onClick());
  await press('Document properties… ');
  act(() => ui.root.findByType(DocumentProperties).props.onUnlocked());
  expect(access()).toBe(before + 1);
});

it('shows a viewing-only reason with its own PDF, not over the next one', async () => {
  const reason = 'This PDF cannot be edited or saved safely.';
  await mount(opened(clean(first), { view_only: reason }), opened(clean(second)));
  expect(text(ui.root)).not.toContain(reason);
  await act(async () => tab('a.pdf').props.onClick());
  expect(text(ui.root)).toContain(reason);
});
