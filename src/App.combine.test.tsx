import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import Viewer from './Viewer';
import { checkMarks, combineDocuments, copyLosses, documentMarks, openDocument } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ native: false, copyLosses: vi.fn(async () => [{ question: [], note: [] }, { question: [], note: [] }]), documentMarks: vi.fn(async () => ({ marks: [] })), checkMarks: vi.fn(), openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), splitDocument: vi.fn(), cropPage: vi.fn(), cropPages: vi.fn(), combineDocuments: vi.fn(), createPdfFromImage: vi.fn(), documentPageLabels: vi.fn() }));
vi.mock('./Viewer', () => ({ default: () => <div>Viewer</div> }));
const document = (id: number, revision: number): DocumentInfo => ({ id, name: `file-${id}.pdf`, path: `C:/file-${id}.pdf`, pages: Array.from({ length: id + 1 }, () => ({ width: 612, height: 792 })), revision, dirty: true, can_undo: true, can_redo: false });
beforeEach(() => { vi.clearAllMocks(); const storage = new Map(); vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: vi.fn(), removeEventListener: vi.fn() }); });
afterEach(() => vi.unstubAllGlobals());
async function open(ui: ReactTestRenderer, info: DocumentInfo) { vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: info }); await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick()); }

it('combines the selected current revisions into a clean active tab without changing dirty source tabs', async () => {
  const first = document(1, 4), second = document(2, 7), combined: DocumentInfo = { ...document(3, 0), name: 'combined.pdf', path: 'C:/combined.pdf', dirty: false, can_undo: false, can_redo: false };
  vi.mocked(combineDocuments).mockResolvedValue({ path: combined.path, document: combined });
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  await open(ui, first); await open(ui, second);
  if (!ui.root.findAllByProps({ title: 'Combine files' }).length) act(() => ui.root.findAllByType('button').find(item => item.children.includes('All tools'))!.props.onClick());
  act(() => ui.root.findByProps({ title: 'Combine files' }).props.onClick());
  act(() => ui.root.findByProps({ 'aria-label': 'First PDF' }).props.onChange({ target: { value: '1' } }));
  act(() => ui.root.findByProps({ 'aria-label': 'Second PDF' }).props.onChange({ target: { value: '2' } }));
  await act(async () => ui.root.findAllByType('button').find(item => item.children.join('') === 'Combine PDFs')!.props.onClick());
  expect(combineDocuments).toHaveBeenCalledWith({ id: 1, revision: 4 }, { id: 2, revision: 7 }, [[], []]);
  expect(ui.root.findByType(Viewer).props.document).toMatchObject({ id: 3, dirty: false, revision: 0 });
  for (const name of ['file-1.pdf', 'file-2.pdf']) expect(ui.root.findAllByType('span').some(item => item.children.includes(name) && item.children.includes(' *'))).toBe(true);
  act(() => ui.unmount());
});

const marked = (byDocument: Record<number, { page: number; kind: string }[]>) => {
  vi.mocked(documentMarks).mockImplementation(async id => ({ marks: (byDocument[id] ?? []).map(({ page }) => ({ page })) }) as never);
  vi.mocked(checkMarks).mockImplementation(async id => ({ marks: 1, notices: (byDocument[id] ?? []).map(notice => ({ ...notice, id: 'mark' })) }) as never);
};
const press = (ui: ReactTestRenderer, name: string) => act(async () => { void ui.root.findAllByType('button').find(item => item.children.join('') === name)!.props.onClick(); });

it('asks first when either PDF has something added that a crop hides, and names the file', async () => {
  vi.mocked(combineDocuments).mockResolvedValue(null); marked({ 1: [{ page: 1, kind: 'covered' }], 2: [{ page: 0, kind: 'hidden' }] });
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  await open(ui, document(1, 4)); await open(ui, document(2, 7));
  if (!ui.root.findAllByProps({ title: 'Combine files' }).length) act(() => ui.root.findAllByType('button').find(item => item.children.includes('All tools'))!.props.onClick());
  for (const [answer, calls] of [['Cancel', 0], ['Save anyway', 1]] as const) {
    act(() => ui.root.findByProps({ title: 'Combine files' }).props.onClick());
    await press(ui, 'Combine PDFs');
    const message = JSON.stringify(ui.toJSON());
    for (const part of ['file-1.pdf: On page 2, something you added touches', 'file-2.pdf: On page 1, something you added is outside the cropped area.']) expect(message).toContain(part);
    expect(combineDocuments).not.toHaveBeenCalled();
    const question = ui.root.findAllByType('dialog').find(item => JSON.stringify(item.findAllByType('button').map(button => button.children)).includes('Save anyway'))!;
    await act(async () => question.findAllByType('button').find(item => item.children.join('') === answer)!.props.onClick());
    expect(combineDocuments).toHaveBeenCalledTimes(calls);
  }
  act(() => ui.unmount());
});

it('asks once about what would be left out, sends what was agreed to, and notes the rest after saving', async () => {
  const combined: DocumentInfo = { ...document(3, 0), name: 'combined.pdf', dirty: false, can_undo: false, can_redo: false };
  vi.mocked(combineDocuments).mockResolvedValue({ path: combined.path, document: combined });
  marked({ 1: [{ page: 0, kind: 'hidden' }] });
  vi.mocked(copyLosses).mockResolvedValue([{ question: ['Question about one.'], note: [] }, { question: ['Question about two.'], note: ['Note about two.'] }]);
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  await open(ui, document(1, 4)); await open(ui, document(2, 7));
  if (!ui.root.findAllByProps({ title: 'Combine files' }).length) act(() => ui.root.findAllByType('button').find(item => item.children.includes('All tools'))!.props.onClick());
  act(() => ui.root.findByProps({ title: 'Combine files' }).props.onClick());
  act(() => ui.root.findByProps({ 'aria-label': 'First PDF' }).props.onChange({ target: { value: '1' } }));
  act(() => ui.root.findByProps({ 'aria-label': 'Second PDF' }).props.onChange({ target: { value: '2' } }));
  await press(ui, 'Combine PDFs');
  const asked = JSON.stringify(ui.toJSON());
  for (const part of ['file-1.pdf: On page 1', 'file-1.pdf: Question about one.', 'file-2.pdf: Question about two.']) expect(asked).toContain(part);
  expect(asked).not.toContain('Note about two.');
  expect(combineDocuments).not.toHaveBeenCalled();
  await press(ui, 'Save anyway');
  expect(vi.mocked(combineDocuments).mock.calls[0][2]).toEqual([['Question about one.'], ['Question about two.']]);
  expect(JSON.stringify(ui.toJSON())).toContain('file-2.pdf: Note about two.');
  act(() => ui.unmount());
});

it('says first and second in every line when both files have the same name', async () => {
  vi.mocked(combineDocuments).mockResolvedValue(null);
  marked({ 1: [{ page: 0, kind: 'hidden' }] });
  vi.mocked(copyLosses).mockResolvedValue([{ question: [], note: [] }, { question: ['Question about two.'], note: [] }]);
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  await open(ui, { ...document(1, 4), name: 'same.pdf' }); await open(ui, { ...document(2, 7), name: 'same.pdf' });
  if (!ui.root.findAllByProps({ title: 'Combine files' }).length) act(() => ui.root.findAllByType('button').find(item => item.children.includes('All tools'))!.props.onClick());
  act(() => ui.root.findByProps({ title: 'Combine files' }).props.onClick());
  act(() => ui.root.findByProps({ 'aria-label': 'First PDF' }).props.onChange({ target: { value: '1' } }));
  act(() => ui.root.findByProps({ 'aria-label': 'Second PDF' }).props.onChange({ target: { value: '2' } }));
  await press(ui, 'Combine PDFs');
  const asked = JSON.stringify(ui.toJSON());
  for (const part of ['First file: On page 1', 'Second file: Question about two.']) expect(asked).toContain(part);
  expect(asked).not.toContain('same.pdf: On page 1');
  act(() => ui.unmount());
});
