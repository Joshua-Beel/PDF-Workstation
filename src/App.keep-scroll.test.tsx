import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import Viewer from './Viewer';
import { createShape, documentAnnotations, editPages, moveOtherShape, moveOtherTextBox, openDocument, saveCopy } from './bridge';
import { pageLayout, type DocumentInfo } from './model';

vi.mock('./bridge', () => ({ native: false, documentMarks: async () => ({ marks: [] }), openDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), createShape: vi.fn(), moveOtherShape: vi.fn(), moveOtherTextBox: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), documentPageLabels: vi.fn(() => new Promise(() => {})), renderPage: vi.fn(() => new Promise(() => {})) }));
vi.mock('./BookmarksPanel', () => ({ default: ({ onDocument }: { onDocument: typeof panel.changed }) => { panel.changed = onDocument; return null; } }));
vi.mock('./Organizer', () => ({ default: ({ close, edit }: { close: () => void; edit: (action: object) => void }) => <><button aria-label="Close organizer" onClick={close} /><button aria-label="Delete first page" onClick={() => edit({ kind: 'delete', pages: [0] })} /></> }));

const panel = vi.hoisted(() => ({ changed: null as null | ((document: DocumentInfo) => void) }));

const W = 1200, H = 900, letter = { width: 612, height: 792 };
const info = (revision = 0, pages = Array(3).fill(letter), id = 1): DocumentInfo => ({ id, name: `file${id}.pdf`, path: `C:/file${id}.pdf`, pages, revision, dirty: revision > 0, can_undo: true, can_redo: true });
let ui: ReactTestRenderer; let top = 0; let content = 0; let moved = false; let mounts = 0;
let observers: (() => void)[] = [];
const body = {};
let active: object = body;
const viewport = { scrollLeft: 0, get scrollTop() { return top; }, set scrollTop(value: number) { top = Math.max(0, Math.min(content - H, value)); moved = true; }, scrollTo(to: { top: number }) { this.scrollTop = to.top; }, isConnected: true, matches: () => false, closest: () => null, focus: vi.fn(() => { active = viewport; }) };
beforeEach(() => {
  vi.clearAllMocks(); top = 0; content = 0; moved = false; mounts = 0; observers = []; active = body; const storage = new Map<string, string>();
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: vi.fn(), removeEventListener: vi.fn(), setTimeout, clearTimeout, devicePixelRatio: 1 });
  vi.stubGlobal('document', { body, get activeElement() { return active; }, querySelector: (selector: string) => selector.includes('Document pages') ? viewport : null, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.stubGlobal('ResizeObserver', class { constructor(private readonly run: (entries: unknown[]) => void) {} observe() { mounts++; observers.push(() => this.run([{ contentRect: { width: W, height: H } }])); } disconnect() {} });
  vi.mocked(documentAnnotations).mockImplementation(async (documentId, revision) => ({ documentId, revision, status: 'supported', reason: null, annotations: [], drawings: [], shapes: [], viewOnly: [], viewOnlyTruncated: 0 }) as never);
});
afterEach(() => { act(() => ui.unmount()); vi.unstubAllGlobals(); });

const labelled = (label: string) => ui.root.findByProps({ 'aria-label': label });
const press = (label: string) => act(async () => { labelled(label).props.onClick(); });
const region = () => ui.root.findAllByProps({ 'aria-label': 'Document pages' })[0];
/** Lets the browser lay out: sizes arrive, the content height follows and scroll events go out. */
const settle = async () => {
  for (let round = 0; round < 4; round++) {
    await act(async () => { observers.splice(0).forEach(run => run()); });
    if (!region()) return;
    content = region().findAll(node => typeof node.props.style?.minWidth === 'number')[0].props.style.height;
    viewport.scrollTop = top;
    if (moved) { moved = false; await act(async () => region().props.onScroll({ currentTarget: viewport })); }
  }
};
async function open(document = info()) {
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document });
  if (!ui || !mounts) await act(async () => { ui = create(<App />, { createNodeMock: element => (element.props as Record<string, unknown>)['aria-label'] === 'Document pages' ? viewport : { focus() {}, showModal() {}, scrollTo() {}, getBoundingClientRect: () => ({}) } }); });
  await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick());
  await settle();
}
const scrollTo = async (value: number) => { viewport.scrollTop = value; await settle(); };
const change = async (document: DocumentInfo, kind: 'Undo' | 'Redo' = 'Undo') => { vi.mocked(editPages).mockResolvedValueOnce(document); await press(kind); await settle(); };
const layout = (pages = info().pages) => pageLayout(pages, (W - 144) / Math.max(...pages.map(page => page.width)));

it.each([['part-way down page 1', 700], ['part-way down page 2', 2000], ['at the very end', 1e9]])('stays in place after an edit, undo and redo %s', async (_, start) => {
  await open(); await scrollTo(start);
  const before = top, opened = mounts;
  expect(before).toBeGreaterThan(0);
  await press('Draw shapes (S)');
  vi.mocked(createShape).mockResolvedValueOnce(info(1) as never);
  await act(async () => ui.root.findByType(Viewer).props.shapes.onCreate(2, [.1, .1], [.4, .4], 612, 792)); await settle();
  expect(createShape).toHaveBeenCalledOnce();
  expect(top).toBe(before);
  await change(info(2)); expect(top).toBe(before);
  await change(info(3), 'Redo'); expect(top).toBe(before);
  vi.mocked(saveCopy).mockResolvedValueOnce({ path: 'C:/copy.pdf', document: { ...info(3), dirty: false } } as never);
  await press('Save a copy'); await settle();
  expect(saveCopy).toHaveBeenCalledOnce(); expect(top).toBe(before);
  expect(ui.root.findByType(Viewer).props.document.revision).toBe(3);
  expect(mounts, 'the view is not rebuilt').toBe(opened);
});

it('keeps the place on the page when another page changes size', async () => {
  await open(); const into = 300;
  await scrollTo(layout().offsets[1] + into);
  await change(info(1, [{ width: 612, height: 400 }, letter, letter]));
  expect(top).toBeCloseTo(layout([{ width: 612, height: 400 }, letter, letter]).offsets[1] + into);
});

it('lands on the top of the same page number, or the last page, when pages come or go', async () => {
  await open(); await scrollTo(layout().offsets[2] + 200);
  await change(info(1, [letter, letter]));
  expect(top).toBe(Math.min(layout([letter, letter]).offsets[1] - 24, content - H));
  await change(info(2, Array(5).fill(letter)));
  expect(top).toBeCloseTo(layout(Array(5).fill(letter)).offsets[1] - 24);
});

it('copes with a new scale when wide pages are deleted', async () => {
  const wide = { width: 1224, height: 792 };
  await open(info(0, [letter, wide, wide])); await scrollTo(1e9);
  await change(info(1, [letter]));
  expect(Number.isFinite(top)).toBe(true);
  expect(top).toBe(0);
});

it('returns from Organize pages to the page last read', async () => {
  await open(); await scrollTo(layout().offsets[2] - 24);
  await change(info(1));
  await act(async () => { ui.root.findByProps({ 'aria-controls': 'app-menu' }).props.onClick(); });
  await act(async () => { ui.root.findAllByType('button').find(item => item.children.includes('Organize pages'))!.props.onClick(); });
  top = 0;
  await press('Close organizer'); await settle();
  // A view that is built anew first lays out at a default width, so the gap above the page is a few pixels larger.
  expect(Math.abs(top - (layout().offsets[2] - 24))).toBeLessThan(12);
});

it('stays in place when bookmarks change, in this tab or another', async () => {
  await open(); await open(info(0, undefined, 2)); await scrollTo(2000);
  await press('Pages'); await press('Bookmarks'); await settle();
  const before = top, changed = panel.changed!;
  for (const id of [1, 2]) { await act(async () => changed(info(0, undefined, id))); await settle(); expect(top).toBe(before); }
  await act(async () => changed(info(0, undefined, 2))); await settle();
  expect(top).toBe(before);
});

it('puts focus back where an edit took it from, or on the document', async () => {
  await open(); await scrollTo(700);
  const control = { isConnected: true, disabled: false, matches: () => control.disabled, closest: () => null, focus: vi.fn(() => { active = control; }) };
  let finish!: (value: DocumentInfo) => void;
  const edit = async (revision: number) => {
    active = control; vi.mocked(editPages).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    await press('Undo'); active = body; await act(async () => finish(info(revision)));
    await vi.waitFor(() => expect(active).not.toBe(body));
  };
  await edit(1);
  expect(control.focus).toHaveBeenCalledWith({ preventScroll: true });
  control.disabled = true; await edit(2);
  expect(viewport.focus).toHaveBeenCalledWith({ preventScroll: true });
  expect(control.focus).toHaveBeenCalledOnce();
  expect(top).toBe(700);
});

it.each([['shape', 'shapes', moveOtherShape], ['text box', 'texts', moveOtherTextBox]] as const)('leaves the focus to a %s moved with an arrow key, so the next arrow key does not scroll the page', async (_, layer, sent) => {
  await open(); await scrollTo(700);
  await press('Add comment'); await settle(); viewport.focus.mockClear();
  // What moved is off the page until the page is drawn again, and then takes the focus back.
  const target = { isConnected: false, matches: () => false, closest: () => null, focus: vi.fn() };
  const view = () => ui.root.findByType(Viewer).props[layer];
  const move = async (revision: number, waiting: string | null) => {
    let finish!: (value: DocumentInfo) => void; vi.mocked(sent as typeof moveOtherShape).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    active = target; view().refocus.current = waiting;
    await act(async () => { view().onMove({ type: 'other', key: 'other:7.0', [layer === 'shapes' ? 'shape' : 'box']: { page: 0, object: [7, 0] } }, 0, .01); });
    active = body; await act(async () => finish(info(revision)));
    await act(async () => { await new Promise(resolve => setTimeout(resolve, 30)); });
    expect(ui.root.findByType(Viewer).props.document.revision).toBe(revision);
  };
  await move(1, 'other:7.0');
  expect(viewport.focus).not.toHaveBeenCalled();
  await move(2, null);
  expect(viewport.focus).toHaveBeenCalledOnce();
});
