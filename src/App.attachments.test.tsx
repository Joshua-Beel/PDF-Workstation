import { useEffect, type ComponentProps } from 'react';
import { act, create, type ReactTestInstance, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import type AttachmentsPanel from './AttachmentsPanel';
import { documentAttachments, documentPageLabels, documentProperties, openDocument, ownerUnlockDocument, saveAttachment, type AttachmentInfo } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ native: false, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), createPdfFromImage: vi.fn(), documentPageLabels: vi.fn(), documentBookmarks: vi.fn(), documentAttachments: vi.fn(), saveAttachment: vi.fn(), documentProperties: vi.fn(), ownerUnlockDocument: vi.fn() }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));

const mounted = vi.hoisted(() => vi.fn());
vi.mock('./AttachmentsPanel', async importActual => {
  const { default: Panel } = await importActual<{ default: typeof AttachmentsPanel }>();
  return { default: (props: ComponentProps<typeof AttachmentsPanel>) => { useEffect(() => { mounted(props.document.id); }, []); return <Panel {...props} />; } };
});

const document: DocumentInfo = { id: 1, name: 'book.pdf', path: 'C:/book.pdf', pages: [{ width: 612, height: 792 }], revision: 0, dirty: false, can_undo: false, can_redo: false };
beforeEach(() => {
  vi.clearAllMocks(); const storage = new Map();
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
});
afterEach(() => vi.unstubAllGlobals());

const item = (name: string): AttachmentInfo => ({ id: '0-7-0', name, extension: 'txt', risky: false, size: 13, sizeStated: false, description: null, modified: null, page: null, annotation: false, unavailable: null });
const button = (ui: ReactTestRenderer, text: string) => ui.root.findAllByType('button').find(entry => entry.children.join('').includes(text))!;
const labelled = (ui: ReactTestRenderer, label: string) => ui.root.findAllByType('button').find(entry => entry.props['aria-label'] === label)!;
const press = (target: ReactTestInstance) => act(async () => { target.props.onClick(); });
const text = (ui: ReactTestRenderer) => JSON.stringify(ui.toJSON());
const openPanel = async () => {
  vi.mocked(documentPageLabels).mockResolvedValue({ documentId: 1, revision: 0, status: 'none' as const, reason: null, labels: [] });
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  await press(button(ui, 'Open a file')); await press(ui.root.findByProps({ 'aria-label': 'Pages' })); await press(button(ui, 'Attachments'));
  return ui;
};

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
  expect(ui.root.findAllByType('button').find(entry => entry.props['aria-label'] === 'Find text')!.props.disabled).toBe(true);
  await act(async () => finish(null));
  expect(button('Save attachment as…').props.disabled).toBe(false);
  expect(ui.root.findAllByType('button').find(entry => entry.props['aria-label'] === 'Find text')!.props.disabled).toBe(false);

  await act(async () => ui.root.findByProps({ 'aria-label': 'Close attachments' }).props.onClick());
  expect(panels('Pages')).toHaveLength(1);
  act(() => ui.unmount());
});

it('starts a fresh panel for each document', async () => {
  vi.mocked(openDocument).mockResolvedValueOnce({ status: 'opened', document }).mockResolvedValueOnce({ status: 'opened', document: { ...document, id: 2, name: 'other.pdf', path: 'C:/other.pdf' } });
  vi.mocked(documentAttachments).mockImplementation(async id => ({ items: [item(`from-${id}.txt`)], truncated: false }));
  const ui = await openPanel();
  expect(text(ui)).toContain('from-1.txt'); expect(mounted.mock.calls).toEqual([[1]]);
  await press(button(ui, 'Open'));
  expect(documentAttachments).toHaveBeenLastCalledWith(2, 0);
  expect(text(ui)).toContain('from-2.txt'); expect(text(ui)).not.toContain('from-1.txt'); expect(mounted.mock.calls).toEqual([[1], [2]]);
  act(() => ui.unmount());
});

it('lists again after the owner password lifts the security', async () => {
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document });
  vi.mocked(documentAttachments).mockRejectedValueOnce('This PDF does not allow text and graphics extraction.').mockResolvedValue({ items: [item('notes.txt')], truncated: false });
  vi.mocked(documentProperties).mockResolvedValue({ version: null, source_size_bytes: 1, page_count: 1, metadata: [], page_dimensions: [], page_dimensions_truncated: false, security: { encrypted: true, handler_revision: 4, print_high_quality: null, print_low_quality_only: null, modify_contents: null, assemble_document: null, fill_existing_forms: null }, reported_signature_count: 0, signature_validation: 'not_performed' });
  vi.mocked(ownerUnlockDocument).mockResolvedValue();
  const ui = await openPanel();
  expect(text(ui)).toContain('does not allow');
  await press(ui.root.findAllByType('button').find(entry => entry.props['aria-controls'] === 'app-menu')!);
  await press(button(ui, 'Document properties')); await press(button(ui, 'Unlock with owner password'));
  act(() => ui.root.findByProps({ type: 'password' }).props.onChange({ target: { value: 'owner' } }));
  await act(async () => { ui.root.findByProps({ type: 'password' }).parent!.parent!.props.onSubmit({ preventDefault() {} }); });
  expect(documentAttachments).toHaveBeenCalledTimes(2);
  expect(text(ui)).toContain('notes.txt'); expect(text(ui)).not.toContain('does not allow');
  act(() => ui.unmount());
});

it.each([['a saved file', async () => ({ fileName: 'mine.txt', bytes: 13, marked: true, statedBytes: null }), 'Saved mine.txt', 'status'], ['a refusal', async () => { throw 'The disk is full. Nothing was saved.'; }, 'The disk is full', 'alert']])('shows the result of %s in the banner when the panel was closed during the save', async (_, outcome, message, role) => {
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document });
  vi.mocked(documentAttachments).mockResolvedValue({ items: [item('notes.txt')], truncated: false });
  const ui = await openPanel();
  let finish!: () => void; const gate = new Promise<void>(resolve => { finish = resolve; });
  vi.mocked(saveAttachment).mockReturnValueOnce(gate.then(outcome));
  await press(button(ui, 'Save attachment as…')); await press(ui.root.findByProps({ 'aria-label': 'Close attachments' }));
  await act(async () => finish());
  expect(ui.root.findAllByProps({ role }).some(entry => entry.findAllByType('span').some(span => span.children.join('').includes(message)))).toBe(true);
  expect(labelled(ui, 'Find text').props.disabled).toBe(false);
  act(() => ui.unmount());
});
