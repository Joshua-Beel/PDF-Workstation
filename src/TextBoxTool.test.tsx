import { act, create } from 'react-test-renderer';
import { beforeEach, expect, it, vi } from 'vitest';
import { createTextBox } from './bridge';
import type { DocumentInfo } from './model';
import { useTextBoxTool, type TextBoxSelection, type TextBoxToolState } from './TextBoxTool';

vi.mock('./bridge', () => ({ createTextBox: vi.fn(), deleteTextBox: vi.fn(), editOtherTextBox: vi.fn(), moveOtherTextBox: vi.fn(), otherTextBox: vi.fn(), updateTextBox: vi.fn() }));
const pdf = (id: number): DocumentInfo => ({ id, name: `${id}.pdf`, path: `C:/${id}.pdf`, pages: [{ width: 612, height: 792 }], revision: 0, dirty: false, can_undo: false, can_redo: false });
const rect = { x: .1, y: .1, width: .3, height: .1 };
const elsewhere = { x: .5, y: .5, width: .3, height: .1 };
const box = { id: 'mine', page: 0, rect, text: 'Hello', font: 'Helvetica', size: 12, textColour: [0, 0, 0], fill: [], opacity: 1, align: 'left' as const, rotation: 0, overflow: false };
const selection: TextBoxSelection = { type: 'app', key: 'text:mine', box };
type Props = Parameters<typeof useTextBoxTool>[0];

/** The tool alone, with the state App gives it under the test's control. */
function tool() {
  const first = pdf(1), second = pdf(2);
  let state!: TextBoxToolState;
  let props: Props = {
    doc: first, busy: false, active: true, setActive: vi.fn(), otherToolActive: false, selecting: false, report: vi.fn(), notify: vi.fn(), lost: vi.fn(), locked: new Set<number>(), openDocuments: [first, second],
    annotations: { documentId: 1, revision: 0, status: 'supported', reason: null, annotations: [], drawings: [], shapes: [], viewOnly: [], viewOnlyTruncated: 0, textBoxes: [box] },
    mutate: async (operation: Parameters<Props['mutate']>[0]) => { await operation(props.doc!, 0); },
  } as unknown as Props;
  const Harness = (given: Props) => { state = useTextBoxTool(given); return null; };
  let ui!: ReturnType<typeof create>;
  act(() => { ui = create(<Harness {...props} />); });
  return {
    first, second, get state() { return state; }, get props() { return props; },
    set: (change: Partial<Props>) => act(async () => { props = { ...props, ...change }; ui.update(<Harness {...props} />); }),
    type: (text: string) => act(async () => { state.view!.onPlace(0, rect); state.view!.onText(text); }),
    finish: () => act(async () => state.finish()),
    close: () => act(() => ui.unmount()),
  };
}
beforeEach(() => { vi.clearAllMocks(); vi.mocked(createTextBox).mockResolvedValue({ ...pdf(1), revision: 1 }); });

it('places no other box and opens none while text is held', async () => {
  const t = tool();
  await t.type('Note');
  await act(async () => t.state.view!.onPlace(0, elsewhere));
  expect(t.state.draft).toMatchObject({ rect, text: 'Note' });
  await act(async () => t.state.view!.onSelect(selection));
  expect(t.state.draft).toMatchObject({ rect, text: 'Note' });
  expect(t.state.selected).toBeNull();
  t.close();
});

it('takes no more text while the box is being added', async () => {
  const t = tool();
  let done!: (info: DocumentInfo) => void;
  vi.mocked(createTextBox).mockReturnValue(new Promise(resolve => { done = resolve; }));
  await t.type('Note');
  await act(async () => { void t.state.finish(); });
  await act(async () => t.state.view!.onText('Note, and more'));
  expect(t.state.draft).toMatchObject({ text: 'Note' });
  await t.finish();
  expect(createTextBox).toHaveBeenCalledOnce();
  await act(async () => done({ ...pdf(1), revision: 1 }));
  expect(t.state.draft).toBeNull();
  t.close();
});

it.each([['while the app is busy', { busy: true }, { busy: false }], ['while the PDF takes no edits', { locked: new Set([1]) }, { locked: new Set<number>() }]])('keeps the text %s, and adds it afterwards', async (_, blocked, free) => {
  const t = tool();
  await t.type('Note');
  await t.set(blocked);
  await t.finish();
  expect(createTextBox).not.toHaveBeenCalled();
  expect(t.state.draft).toMatchObject({ text: 'Note' });
  await t.set(free); await t.finish();
  expect(createTextBox).toHaveBeenCalledOnce();
  t.close();
});

it('never adds the text to another PDF, and drops a blank box there', async () => {
  const t = tool();
  await t.type('Note');
  await t.set({ doc: t.second });
  await t.finish();
  expect(createTextBox).not.toHaveBeenCalled();
  expect(t.state.unsavedIn).toBe(1);
  await t.set({ doc: t.first });
  expect(t.state.draft).toMatchObject({ text: 'Note' });
  await act(async () => { t.state.discard(); });
  await t.type(' ');
  await t.set({ doc: t.second, active: false });
  await t.set({ doc: t.first });
  expect(t.state.draft).toBeNull();
  t.close();
});

it('says when typed text is lost because its PDF was closed, and only then', async () => {
  const t = tool();
  await t.type('Note');
  await t.set({ openDocuments: [t.first] });
  expect(t.props.lost).not.toHaveBeenCalled();
  await t.set({ doc: t.second, openDocuments: [t.second] });
  expect(t.props.lost).toHaveBeenCalledExactlyOnceWith('The unfinished text box was not added because the PDF was closed.');
  expect(t.state.unsavedIn).toBeNull();
  await t.set({ doc: t.first, openDocuments: [t.first, t.second] });
  await t.type(' ');
  await t.set({ doc: t.second, openDocuments: [t.second] });
  expect(t.props.lost).toHaveBeenCalledOnce();
  t.close();
});
