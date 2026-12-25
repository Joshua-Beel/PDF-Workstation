import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import { closeDocument, documentFormFields, editPages, openDocument, saveCopy } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ native: false, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), documentFormFields: vi.fn(), createPdfFromImage: vi.fn(), documentPageLabels: vi.fn(), renderPage: vi.fn(() => new Promise(() => {})) }));
vi.mock('./Viewer', () => ({ default: () => <div>Viewer</div> }));

const info: DocumentInfo = { id: 1, name: 'kept.pdf', path: 'C:/kept.pdf', pages: [{ width: 612, height: 792 }, { width: 612, height: 792 }], revision: 2, dirty: false, can_undo: true, can_redo: true };
let ui: ReactTestRenderer;
let keydown: (event: KeyboardEvent) => void;
beforeEach(() => {
  vi.clearAllMocks(); const storage = new Map<string, string>();
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: (type: string, listener: (event: KeyboardEvent) => void) => { if (type === 'keydown') keydown = listener; }, removeEventListener: vi.fn() });
  vi.stubGlobal('document', { querySelector: (selector: string) => selector === 'dialog[open]' && ui.root.findAllByType('dialog').length ? {} : null, addEventListener: vi.fn(), removeEventListener: vi.fn(), activeElement: null });
  vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} });
  vi.mocked(documentFormFields).mockImplementation(() => new Promise(() => {}));
});
afterEach(() => { act(() => ui.unmount()); vi.unstubAllGlobals(); });

const button = (text: string) => ui.root.findAllByType('button').find(item => item.children.includes(text))!;
async function open() {
  act(() => { ui = create(<App />); });
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: info });
  await act(async () => button('Open a file').props.onClick());
}
async function shortcuts() {
  for (const key of ['w', 'z', 'y', 's', 'o']) await act(async () => keydown({ key, ctrlKey: true, altKey: false, metaKey: false, shiftKey: false, preventDefault: vi.fn(), target: { matches: () => false, closest: () => null } } as unknown as KeyboardEvent));
}
function expectNothingDone() {
  expect(closeDocument).not.toHaveBeenCalled();
  expect(editPages).not.toHaveBeenCalled();
  expect(saveCopy).not.toHaveBeenCalled();
  expect(openDocument).toHaveBeenCalledOnce();
}

it('ignores document shortcuts while Fill forms is open, even when the key comes from outside it', async () => {
  await open();
  await act(async () => ui.root.findByProps({ 'aria-label': 'Fill existing fields' }).props.onClick());
  expect(ui.root.findAllByType('dialog')).toHaveLength(1);
  await shortcuts();
  expectNothingDone();
});

it('ignores document shortcuts behind a dialog the app state does not list', async () => {
  await open();
  act(() => ui.root.findByProps({ 'aria-expanded': false }).props.onClick());
  await act(async () => button('Organize pages').props.onClick());
  await act(async () => button(' Delete').props.onClick());
  expect(ui.root.findAllByType('dialog')).toHaveLength(1);
  await shortcuts();
  expectNothingDone();
});
