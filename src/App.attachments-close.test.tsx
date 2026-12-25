import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, expect, it, vi } from 'vitest';
import App from './App';
import { closeDocument, documentAttachments, documentPageLabels, openDocument, saveAttachment } from './bridge';

const shell = vi.hoisted(() => ({ close: null as null | ((event: { preventDefault: () => void }) => void) }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onCloseRequested: async (handler: typeof shell.close) => { shell.close = handler; return () => {}; }, onDragDropEvent: async () => () => {}, destroy: vi.fn() }) }));
vi.mock('./bridge', () => ({ native: true, openDocument: vi.fn(), closeDocument: vi.fn(), documentPageLabels: vi.fn(), documentAttachments: vi.fn(), saveAttachment: vi.fn(), ocrCapability: vi.fn().mockRejectedValue('none') }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));
afterEach(() => vi.unstubAllGlobals());

it('holds the window and the tab open while an attachment is being saved', async () => {
  vi.stubGlobal('window', { localStorage: { getItem: () => null, setItem: vi.fn() }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: { id: 1, name: 'book.pdf', path: 'C:/book.pdf', pages: [{ width: 612, height: 792 }], revision: 0, dirty: false, can_undo: false, can_redo: false } });
  vi.mocked(documentPageLabels).mockResolvedValue({ documentId: 1, revision: 0, status: 'none', reason: null, labels: [] });
  vi.mocked(documentAttachments).mockResolvedValue({ items: [{ id: '0-7-0', name: 'notes.txt', extension: 'txt', risky: false, size: 13, sizeStated: false, description: null, modified: null, page: null, annotation: false, unavailable: null }], truncated: false });
  let ui!: ReactTestRenderer; await act(async () => { ui = create(<App />); });
  const press = (match: string) => act(async () => { ui.root.findAllByType('button').find(button => button.props['aria-label'] === match || button.children.includes(match))!.props.onClick(); });
  const closeWindow = () => { const preventDefault = vi.fn(); act(() => shell.close!({ preventDefault })); return preventDefault; };
  await press('Open a file'); await press('Pages'); await press('Attachments');
  let finish!: (value: null) => void;
  vi.mocked(saveAttachment).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  await press('Save attachment as…');
  await press('Close attachments');
  expect(closeWindow()).toHaveBeenCalledOnce();
  expect(JSON.stringify(ui.toJSON())).toContain('Finish the current operation or dialog before closing.');
  await press('Close book.pdf');
  expect(closeDocument).not.toHaveBeenCalled();
  await act(async () => finish(null));
  expect(closeWindow()).not.toHaveBeenCalled();
  act(() => ui.unmount());
});
