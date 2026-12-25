import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import Viewer from './Viewer';
import { closeDocument, compareDocuments, openDocument } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ native: false, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), createPdfFromImage: vi.fn(), documentPageLabels: vi.fn(), compareDocuments: vi.fn(), comparisonProgress: vi.fn(), cancelComparison: vi.fn().mockResolvedValue(undefined) }));
vi.mock('./Viewer', () => ({ default: () => <div>Viewer</div> }));
const document = (id: number, revision: number): DocumentInfo => ({ id, name: `file-${id}.pdf`, path: `C:/file-${id}.pdf`, pages: Array.from({ length: 5 }, () => ({ width: 612, height: 792 })), revision, dirty: false, can_undo: false, can_redo: false });
beforeEach(() => { vi.stubGlobal('window', { localStorage: { getItem: () => null, setItem: vi.fn() }, addEventListener: vi.fn(), removeEventListener: vi.fn() }); });
afterEach(() => vi.unstubAllGlobals());

it('opens from All tools with two PDFs, and a difference opens its page in the right tab with the list still there', async () => {
  const file = { pageCount: 5, unsaved: false, compared: [0, 1, 2, 3, 4], noText: [], unreliable: [], unreadable: [], overLimit: [] };
  vi.mocked(compareDocuments).mockResolvedValue({ old: file, new: file, hasText: true, changes: [{ oldPages: [3, 3], newPages: [2, 2], before: '', oldText: 'one', newText: 'two', after: '', uncertain: false }], changeCount: 1, coarse: false, limit: null });
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  const open = async (info: DocumentInfo) => { vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: info }); await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick()); };
  const tool = (title: string) => ui.root.findAllByProps({ title }).filter(node => node.type === 'button');
  await open(document(1, 4));
  if (!tool('Combine files').length && !tool('Open two PDFs to combine them').length) act(() => ui.root.findAllByType('button').find(item => item.children.includes('All tools'))!.props.onClick());
  expect(tool('Open two PDFs to compare them')[0].props.disabled).toBe(true);
  await open(document(2, 7));
  if (!tool('Compare files').length) act(() => ui.root.findAllByType('button').find(item => item.children.includes('All tools'))!.props.onClick());
  act(() => tool('Compare files')[0].props.onClick());
  await act(async () => ui.root.findAllByType('button').find(item => item.children.join('') === 'Compare text')!.props.onClick());
  expect(compareDocuments).toHaveBeenCalledWith({ id: 1, revision: 4 }, { id: 2, revision: 7 });
  const shown = () => { const { document, target } = ui.root.findByType(Viewer).props; return [document.id, target.page]; };
  act(() => ui.root.findByProps({ 'aria-label': 'Difference 1: show page 4 of the old file' }).props.onClick());
  expect(shown()).toEqual([1, 3]);
  act(() => ui.root.findByProps({ 'aria-label': 'Difference 1: show page 3 of the new file' }).props.onClick());
  expect(shown()).toEqual([2, 2]);
  act(() => ui.root.findByProps({ 'aria-label': 'Close compare' }).props.onClick());
  expect(ui.root.findAllByProps({ 'aria-label': 'Compare files' })).toHaveLength(0);
  expect(closeDocument).not.toHaveBeenCalled();
  act(() => ui.unmount());
});
