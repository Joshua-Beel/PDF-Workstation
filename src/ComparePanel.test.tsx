import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import ComparePanel from './ComparePanel';
import { cancelComparison, compareDocuments, comparisonProgress, type TextComparison } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ compareDocuments: vi.fn(), comparisonProgress: vi.fn(), cancelComparison: vi.fn() }));

const document = (id: number, revision = id): DocumentInfo => ({ id, name: `file-${id}.pdf`, path: `C:/file-${id}.pdf`, pages: [{ width: 612, height: 792 }, { width: 612, height: 792 }], revision, dirty: false, can_undo: false, can_redo: false });
const file = { pageCount: 2, unsaved: false, compared: [0, 1], noText: [], unreliable: [], unreadable: [], overLimit: [] };
const comparison = (value: Partial<TextComparison> = {}): TextComparison => ({ old: file, new: file, hasText: true, changes: [], changeCount: 0, coarse: false, limit: null, ...value });
const change = { oldPages: [0, 0] as [number, number], newPages: [1, 1] as [number, number], before: 'Pay', oldText: '$1,250', newText: '$1,350', after: 'by May', uncertain: false };

let ui: ReactTestRenderer | undefined;
beforeEach(() => { vi.clearAllMocks(); vi.useFakeTimers(); vi.mocked(comparisonProgress).mockResolvedValue(null); vi.mocked(cancelComparison).mockResolvedValue(undefined); });
afterEach(() => { if (ui) act(() => ui!.unmount()); ui = undefined; vi.useRealTimers(); });

const panel = (documents: DocumentInfo[], props: { blocked?: boolean; show?: (id: number, page: number) => void } = {}) => <ComparePanel documents={documents} activeId={2} blocked={props.blocked ?? false} show={props.show ?? vi.fn()} close={vi.fn()} />;
const mount = async (documents = [document(1), document(2)], props = {}) => { await act(async () => { ui = create(panel(documents, props)); }); };
const text = () => ui!.root.findAll(node => typeof node.type === 'string').flatMap(node => node.children.filter(child => typeof child === 'string')).join('');
const button = (label: string) => ui!.root.findAllByType('button').find(item => item.children.join('') === label)!;
const press = (label: string) => act(async () => { button(label).props.onClick(); });

it('compares the active PDF as New with the other as Old, at the revisions on screen, and links each difference to its pages', async () => {
  const show = vi.fn();
  vi.mocked(compareDocuments).mockResolvedValue(comparison({ old: { ...file, unsaved: true }, changes: [change, { ...change, oldText: '', uncertain: true }], changeCount: 2 }));
  await mount(undefined, { show });
  await press('Compare text');
  expect(compareDocuments).toHaveBeenCalledWith({ id: 1, revision: 1 }, { id: 2, revision: 2 });
  for (const part of ['2 text differences found on 2 compared pages.', 'Changed', '$1,250', '$1,350', 'Added', 'may be the reason', 'Its unsaved page changes are included, and so is text typed with Fill & Sign, but not unsaved comments, text boxes, ticks, crosses, dots, or drawn or picture signatures.', 'Compares the text of the pages in two open PDFs, with unsaved page changes and text typed with Fill & Sign, typed signatures included. Comments, text boxes and other marks added on top, such as ticks, crosses, dots and drawn or picture signatures, are not compared.', 'Compared: 1–2.']) expect(text()).toContain(part);
  act(() => ui!.root.findByProps({ 'aria-label': 'Difference 1: show page 1 of the old file' }).props.onClick());
  act(() => ui!.root.findByProps({ 'aria-label': 'Difference 1: show page 2 of the new file' }).props.onClick());
  expect(show.mock.calls).toEqual([[1, 0], [2, 1]]);
});

it('shows text from a file as text and names a limit', async () => {
  const hostile = '<img src=x onerror=alert(1)>[U+202E]';
  vi.mocked(compareDocuments).mockResolvedValue(comparison({ changes: [{ ...change, newText: hostile }], changeCount: 1_500, limit: 'time', new: { ...file, compared: [0], overLimit: [1] } }));
  await mount(); await press('Compare text');
  expect(ui!.root.findByType('ins').findByType('bdi').children).toEqual([hostile]);
  expect(ui!.root.findAllByType('img')).toHaveLength(0);
  for (const part of ['stopped at the time limit', 'Over the limit: 2.', 'Showing the first 1 of 1,500 differences.']) expect(text()).toContain(part);
});

it('discards the result when either file changes or closes', async () => {
  for (const next of [[document(1, 9), document(2)], [document(1), document(2, 9)], [document(1), document(3)]]) {
    vi.mocked(compareDocuments).mockResolvedValue(comparison());
    await mount(); await press('Compare text');
    expect(text()).toContain('No text differences found');
    await act(async () => { ui!.update(panel(next)); });
    expect(text()).not.toContain('No text differences found');
    expect(ui!.root.findByProps({ role: 'alert' }).children.join('')).toContain('the result was discarded');
    act(() => ui!.unmount()); ui = undefined;
  }
});

it('refuses the same file twice, and a new choice clears an old result', async () => {
  vi.mocked(compareDocuments).mockResolvedValue(comparison());
  await mount([document(1), document(2), document(3)]); await press('Compare text');
  act(() => ui!.root.findByProps({ 'aria-label': 'Old file' }).props.onChange({ target: { value: '2' } }));
  expect(text()).not.toContain('No text differences found');
  await press('Compare text');
  expect(ui!.root.findByProps({ role: 'alert' }).children.join('')).toContain('two different');
  expect(compareDocuments).toHaveBeenCalledOnce();
});

it('shows progress, cancels, and drops an answer that still comes', async () => {
  let finish!: (value: TextComparison) => void;
  vi.mocked(compareDocuments).mockReturnValue(new Promise(resolve => { finish = resolve; }));
  vi.mocked(comparisonProgress).mockResolvedValue({ comparing: false, pagesDone: 700, pageCount: 1_500 });
  await mount(); await press('Compare text');
  await act(async () => { await vi.advanceTimersByTimeAsync(450); });
  expect(text()).toContain('Reading the pages: 40%');
  await press('Cancel');
  expect(cancelComparison).toHaveBeenCalledOnce();
  await act(async () => finish(comparison()));
  expect(text()).not.toContain('No text differences found');
  expect(button('Compare text').props.disabled).toBe(false);
});

it('cancels when the panel closes, shows an error, and is off while the app is busy', async () => {
  vi.mocked(compareDocuments).mockReturnValue(new Promise(() => undefined));
  await mount(); await press('Compare text');
  act(() => ui!.unmount()); ui = undefined;
  expect(cancelComparison).toHaveBeenCalledOnce();
  vi.mocked(compareDocuments).mockRejectedValue('Old file: This PDF does not allow text and graphics extraction.');
  await mount(); await press('Compare text');
  expect(ui!.root.findByProps({ role: 'alert' }).children.join('')).toBe('Old file: This PDF does not allow text and graphics extraction.');
  await act(async () => { ui!.update(panel([document(1), document(2)], { blocked: true })); });
  expect(button('Compare text').props.disabled).toBe(true);
});
