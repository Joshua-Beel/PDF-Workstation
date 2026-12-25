import { act, create } from 'react-test-renderer';
import { beforeEach, expect, it, vi } from 'vitest';
import { documentMarks, forgetSignaturePicture, placeMark, type PlacedMark } from './bridge';
import { useFillSignTool, type FillSignState } from './FillSignTool';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ documentMarks: vi.fn(), placeMark: vi.fn(), updateMark: vi.fn(), deleteMark: vi.fn(), forgetSignaturePicture: vi.fn(async () => {}) }));
const pdf = (id: number): DocumentInfo => ({ id, name: `${id}.pdf`, path: `C:/${id}.pdf`, pages: [{ width: 612, height: 792 }], revision: 0, dirty: false, can_undo: false, can_redo: false });
const mark: PlacedMark = { id: 'mine', page: 0, rect: { x: .1, y: .1, width: .3, height: .1 }, turned: 0, kind: 'text', text: 'Hello', size: 12, colour: [0, 0, 0] };
type Props = Parameters<typeof useFillSignTool>[0];

async function tool() {
  const first = pdf(1), second = pdf(2);
  let state!: FillSignState;
  let props: Props = { doc: first, busy: false, active: true, setActive: vi.fn(), otherToolActive: false, mutate: async operation => { await operation(props.doc!, 0); }, report: vi.fn(), lost: vi.fn(), locked: new Set<number>(), openDocuments: [first, second] };
  const Harness = (given: Props) => { state = useFillSignTool(given); return null; };
  let ui!: ReturnType<typeof create>;
  await act(async () => { ui = create(<Harness {...props} />); });
  return {
    first, second, get state() { return state; }, get props() { return props; },
    set: (change: Partial<Props>) => act(async () => { props = { ...props, ...change }; ui.update(<Harness {...props} />); }),
    type: (text: string) => act(async () => { state.view!.onPlace(0, [.2, .2]); state.view!.onText(text); }),
    close: () => act(() => ui.unmount()),
  };
}
beforeEach(() => { vi.clearAllMocks(); vi.mocked(documentMarks).mockImplementation(async (documentId, revision) => ({ documentId, revision, reason: null, unprotected: false, marks: [mark] })); vi.mocked(placeMark).mockResolvedValue({ ...pdf(1), revision: 1 }); });

it('says when typed text is lost because its PDF was closed, and only then', async () => {
  const t = await tool();
  await t.type('  '); await t.set({ doc: t.second, openDocuments: [t.second] }); expect(t.props.lost).not.toHaveBeenCalled(); expect(t.state.draft).toBeNull();
  await t.set({ doc: t.first, openDocuments: [t.first, t.second] });
  await t.type('Note'); await t.set({ openDocuments: [t.first] }); expect(t.props.lost).not.toHaveBeenCalled();
  await t.set({ doc: undefined, openDocuments: [] });
  expect(t.props.lost).toHaveBeenCalledExactlyOnceWith('The unfinished text was not added because the PDF was closed.'); expect(placeMark).not.toHaveBeenCalled(); expect(t.state.unsaved).toBeNull();
  t.close();
});

it('keeps text for its own PDF: it is not shown, counted or added in another', async () => {
  const t = await tool(); await t.type('Note');
  await t.set({ doc: t.second }); expect(t.state.draft).toBeNull(); expect(t.state.unsavedIn).toBe(1); expect(t.state.holds(2)).toBe(false); expect(t.state.holds()).toBe(true);
  await act(async () => t.state.finish()); expect(placeMark).not.toHaveBeenCalled(); expect(t.state.holds(1)).toBe(true);
  t.close();
});

it('adds nothing twice while the first try runs, and nothing while the app is busy or recovery waits', async () => {
  const t = await tool(); await t.type('Note');
  await t.set({ busy: true }); await act(async () => t.state.finish()); await t.set({ busy: false, locked: new Set([1]) }); await act(async () => t.state.finish()); expect(placeMark).not.toHaveBeenCalled();
  let done!: (info: DocumentInfo) => void; vi.mocked(placeMark).mockImplementationOnce(() => new Promise(resolve => { done = resolve; }));
  await t.set({ locked: new Set() });
  await act(async () => { void t.state.finish(); void t.state.finish(); }); await act(async () => { void t.state.finish(); t.state.view!.onText('Changed'); });
  expect(placeMark).toHaveBeenCalledOnce(); expect(t.state.draft).toMatchObject({ text: 'Note' });
  await act(async () => done({ ...pdf(1), revision: 1 })); expect(t.state.draft).toBeNull();
  t.close();
});

it('drops a picture that another one replaced natively, and keeps a signature when the window is only closed', async () => {
  const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
  const t = await tool(); const picture = { kind: 'picture' as const, picture: 'one', aspect: 3, url: 'blob:1' };
  await act(async () => t.state.sign(picture)); expect(forgetSignaturePicture).not.toHaveBeenCalled();
  await act(async () => t.state.cancelSigning(false)); expect(t.state.signature).toEqual(picture);
  await act(async () => t.state.cancelSigning(true)); expect(t.state.signature).toBeNull(); expect(forgetSignaturePicture).toHaveBeenCalledOnce(); expect(revoke).toHaveBeenCalledExactlyOnceWith('blob:1');
  await act(async () => t.state.sign({ kind: 'text', text: 'A Name' })); expect(forgetSignaturePicture).toHaveBeenCalledTimes(2);
  await act(async () => t.state.cancelSigning(true)); expect(t.state.signature).toEqual({ kind: 'text', text: 'A Name' });
  t.close(); revoke.mockRestore();
});

it('is off when another tool is on or another PDF is shown', async () => {
  const t = await tool(); vi.mocked(t.props.setActive).mockClear();
  await t.set({ otherToolActive: true }); expect(t.props.setActive).toHaveBeenCalledExactlyOnceWith(false);
  await t.set({ otherToolActive: false, doc: t.second }); expect(t.props.setActive).toHaveBeenCalledTimes(2);
  t.close();
});
