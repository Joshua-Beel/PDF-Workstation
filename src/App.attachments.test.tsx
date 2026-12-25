import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import { documentAttachments, documentPageLabels, openDocument, saveAttachment } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ native: false, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), createPdfFromImage: vi.fn(), documentPageLabels: vi.fn(), documentBookmarks: vi.fn(), documentAttachments: vi.fn(), saveAttachment: vi.fn() }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));

const document: DocumentInfo = { id: 1, name: 'book.pdf', path: 'C:/book.pdf', pages: [{ width: 612, height: 792 }], revision: 0, dirty: false, can_undo: false, can_redo: false };
beforeEach(() => {
  vi.clearAllMocks(); const storage = new Map();
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
});
afterEach(() => vi.unstubAllGlobals());

it('opens the Attachments panel from Pages, asks for nothing before that, and blocks other work while saving', async () => {
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document });
  vi.mocked(documentPageLabels).mockResolvedValue({ documentId: 1, revision: 0, status: 'none' as const, reason: null, labels: [] });
  vi.mocked(documentAttachments).mockResolvedValue({ items: [{ id: '0-7-0', name: 'notes.txt', extension: 'txt', risky: false, size: 13, sizeStated: false, description: null, modified: null, page: null, annotation: false, unavailable: null }], truncated: false });
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  const button = (text: string) => ui.root.findAllByType('button').find(item => item.children.includes(text))!;
  const panels = (label: string) => ui.root.findAllByProps({ 'aria-label': label }).filter(item => item.type === 'aside');
  await act(async () => button('Open a file').props.onClick());
  await act(async () => ui.root.findByProps({ 'aria-label': 'Pages' }).props.onClick());
  expect(documentAttachments).not.toHaveBeenCalled();
  await act(async () => button('Attachments').props.onClick());
  expect(documentAttachments).toHaveBeenCalledWith(1, 0);
  expect(panels('Attachments')).toHaveLength(1); expect(panels('Pages')).toHaveLength(0);

  let finish!: (value: null) => void;
  vi.mocked(saveAttachment).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  await act(async () => { button('Save attachment as…').props.onClick(); });
  expect(button('Save attachment as…').props.disabled).toBe(true);
  await act(async () => finish(null));
  expect(button('Save attachment as…').props.disabled).toBe(false);

  await act(async () => ui.root.findByProps({ 'aria-label': 'Close attachments' }).props.onClick());
  expect(panels('Pages')).toHaveLength(1);
  act(() => ui.unmount());
});
