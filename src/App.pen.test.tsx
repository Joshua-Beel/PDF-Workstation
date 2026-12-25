import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import Viewer from './Viewer';
import { createDrawing, documentAnnotations, openDocument } from './bridge';
import type { PenView } from './PenLayer';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ native: false, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), createPdfFromImage: vi.fn(), documentPageLabels: vi.fn(), createComment: vi.fn(), updateComment: vi.fn(), deleteComment: vi.fn(), createHighlight: vi.fn(), createTextHighlight: vi.fn(), updateHighlight: vi.fn(), deleteHighlight: vi.fn(), createDrawing: vi.fn(), deleteDrawing: vi.fn(), moveDrawing: vi.fn(), restyleDrawing: vi.fn() }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));
vi.mock('./Organizer', () => ({ default: () => <div aria-label="Organize pages workspace" /> }));

const document = (revision = 0): DocumentInfo => ({ id: 1, name: 'drawn.pdf', path: 'C:/drawn.pdf', pages: [{ width: 612, height: 792 }, { width: 612, height: 792 }], revision, dirty: revision > 0, can_undo: revision > 0, can_redo: false });
const annotations = (revision = 0, status: 'supported' | 'unsupported' = 'supported') => ({ documentId: 1, revision, status, reason: status === 'supported' ? null : 'The PDF is signed.', annotations: [], drawings: [], viewOnly: [], viewOnlyTruncated: 0 });
let keydown: ((event: KeyboardEvent) => void) | undefined;
beforeEach(() => {
  vi.clearAllMocks(); const storage = new Map(); keydown = undefined;
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: (type: string, listener: (event: KeyboardEvent) => void) => { if (type === 'keydown') keydown = listener; }, removeEventListener: vi.fn() });
  vi.mocked(documentAnnotations).mockImplementation(async (_id, revision) => annotations(revision));
});
afterEach(() => vi.unstubAllGlobals());
const button = (ui: ReactTestRenderer, label: string) => ui.root.findByProps({ 'aria-label': label });
const key = (value: string, extra: object = {}) => act(() => keydown!({ key: value, ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, preventDefault: vi.fn(), target: { matches: () => false }, ...extra } as unknown as KeyboardEvent));
const pen = (ui: ReactTestRenderer) => ui.root.findByType(Viewer).props.pen as PenView | undefined;
const stroke = async (ui: ReactTestRenderer, page: number, points: [number, number][]) => { await act(async () => pen(ui)!.onStroke(page, points, 612, 792)); };
async function open(ui: ReactTestRenderer) {
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: document() });
  await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick());
}
async function start() {
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  await open(ui);
  await act(async () => button(ui, 'Draw (D)').props.onClick());
  return ui;
}

it('starts the pen from the toolbar and the D shortcut, with red, 1 pt, 100% defaults', async () => {
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  await open(ui);
  expect(button(ui, 'Draw (D)').props['aria-pressed']).toBeFalsy();
  key('d');
  await act(async () => {});
  expect(button(ui, 'Draw (D)').props['aria-pressed']).toBe(true);
  expect(pen(ui)).toMatchObject({ active: true, style: { color: [1, 0, 0], width: 1, opacity: 1 } });
  expect(button(ui, 'Red').props['aria-pressed']).toBe(true);
  expect(button(ui, 'Pen width').props.value).toBe('1');
  expect(button(ui, 'Pen opacity').props.value).toBe('1');
  expect(button(ui, 'Custom pen colour').props.value).toBe('#ff0000');
  key('d');
  expect(button(ui, 'Draw (D)').props['aria-pressed']).toBe(false);
  expect(ui.root.findAllByProps({ 'aria-label': 'Pen options' })).toHaveLength(0);
  key('d', { altKey: true });
  expect(button(ui, 'Draw (D)').props['aria-pressed']).toBe(false);
  key('d', { target: { matches: () => true } });
  expect(button(ui, 'Draw (D)').props['aria-pressed']).toBe(false);
  act(() => ui.unmount());
});

it('groups strokes drawn without leaving the pen into one drawing, added when the pen is left', async () => {
  vi.mocked(createDrawing).mockResolvedValue(document(1));
  const ui = await start();
  await stroke(ui, 1, [[0.1, 0.1], [0.2, 0.2]]);
  await stroke(ui, 1, [[0.3, 0.3], [0.4, 0.5]]);
  expect(createDrawing).not.toHaveBeenCalled();
  expect(pen(ui)!.pending?.strokes).toHaveLength(2);
  expect(JSON.stringify(ui.toJSON())).toContain('2 strokes on page 2');
  key('Escape');
  await act(async () => {});
  expect(createDrawing).toHaveBeenCalledExactlyOnceWith(1, 0, 1, [[[0.1, 0.1], [0.2, 0.2]], [[0.3, 0.3], [0.4, 0.5]]], { color: [1, 0, 0], width: 1, opacity: 1 }, 0);
  expect(ui.root.findByType(Viewer).props.document).toMatchObject({ revision: 1 });
  act(() => ui.unmount());
});

it('adds the drawing with Finish and keeps the pen for a new drawing', async () => {
  vi.mocked(createDrawing).mockResolvedValue(document(1));
  const ui = await start();
  await stroke(ui, 0, [[0.1, 0.1], [0.2, 0.2]]);
  await act(async () => ui.root.findAllByType('button').find(item => item.children.join('') === 'Finish drawing')!.props.onClick());
  expect(createDrawing).toHaveBeenCalledOnce();
  expect(button(ui, 'Draw (D)').props['aria-pressed']).toBe(true);
  act(() => ui.unmount());
});

it('starts a new drawing for a stroke on another page or in another style', async () => {
  vi.mocked(createDrawing).mockResolvedValueOnce(document(1)).mockResolvedValueOnce(document(2)).mockResolvedValueOnce(document(3));
  const ui = await start();
  await stroke(ui, 0, [[0.1, 0.1], [0.2, 0.2]]);
  await stroke(ui, 1, [[0.3, 0.3], [0.4, 0.4]]);
  expect(createDrawing).toHaveBeenCalledExactlyOnceWith(1, 0, 0, [[[0.1, 0.1], [0.2, 0.2]]], expect.anything(), 0);
  expect(pen(ui)!.pending).toMatchObject({ page: 1, strokes: [[[0.3, 0.3], [0.4, 0.4]]] });
  await act(async () => button(ui, 'Blue').props.onClick());
  expect(createDrawing).toHaveBeenLastCalledWith(1, 1, 1, [[[0.3, 0.3], [0.4, 0.4]]], { color: [1, 0, 0], width: 1, opacity: 1 }, 0);
  await act(async () => button(ui, 'Pen width').props.onChange({ target: { value: '4' } }));
  await act(async () => button(ui, 'Pen opacity').props.onChange({ target: { value: '0.5' } }));
  await stroke(ui, 1, [[0.5, 0.5], [0.6, 0.6]]);
  key('Escape');
  await act(async () => {});
  expect(createDrawing).toHaveBeenLastCalledWith(1, 2, 1, [[[0.5, 0.5], [0.6, 0.6]]], { color: [0, 0x60 / 255, 1], width: 4, opacity: 0.5 }, 0);
  expect(createDrawing).toHaveBeenCalledTimes(3);
  act(() => ui.unmount());
});

it('takes a custom colour from the picker', async () => {
  vi.mocked(createDrawing).mockResolvedValue(document(1));
  const ui = await start();
  await act(async () => button(ui, 'Custom pen colour').props.onChange({ target: { value: '#123456' } }));
  expect(pen(ui)!.style.color).toEqual([0x12 / 255, 0x34 / 255, 0x56 / 255]);
  expect(ui.root.findAllByProps({ 'aria-pressed': true }).filter(node => typeof node.type === 'string' && PALETTE_NAMES.includes(node.props['aria-label']))).toHaveLength(0);
  act(() => ui.unmount());
});
const PALETTE_NAMES = ['Red', 'Orange', 'Yellow', 'Green', 'Blue', 'Purple', 'Black', 'White'];

it('shows the native refusal text when a drawing is refused', async () => {
  vi.mocked(createDrawing).mockRejectedValue('A drawing is limited to 131,072 points.');
  const ui = await start();
  await stroke(ui, 0, [[0.1, 0.1], [0.2, 0.2]]);
  key('Escape');
  await act(async () => {});
  expect(ui.root.findByProps({ role: 'alert' }).findAllByType('span')[0].children.join('')).toBe('The drawing was not added. A drawing is limited to 131,072 points.');
  act(() => ui.unmount());
});

it('splits a group that would pass the native stroke limit instead of sending it', async () => {
  vi.mocked(createDrawing).mockResolvedValue(document(1));
  const ui = await start();
  for (let index = 0; index < 1024; index++) await act(async () => pen(ui)!.onStroke(0, [[index / 2048, 0.5]], 612, 792));
  expect(createDrawing).not.toHaveBeenCalled();
  await stroke(ui, 0, [[0.9, 0.9]]);
  expect(createDrawing).toHaveBeenCalledOnce();
  expect(vi.mocked(createDrawing).mock.calls[0][3]).toHaveLength(1024);
  expect(pen(ui)!.pending?.strokes).toEqual([[[0.9, 0.9]]]);
  act(() => ui.unmount());
});

it('leaves the pen for another tool and offers no drawing where commenting is refused', async () => {
  const ui = await start();
  await act(async () => button(ui, 'Add comment').props.onClick());
  expect(button(ui, 'Draw (D)').props['aria-pressed']).toBe(false);
  await act(async () => button(ui, 'Draw (D)').props.onClick());
  key('h');
  await act(async () => {});
  expect(button(ui, 'Draw (D)').props['aria-pressed']).toBe(false);
  act(() => ui.unmount());
  vi.mocked(documentAnnotations).mockImplementation(async (_id, revision) => annotations(revision, 'unsupported'));
  const refused = await start();
  expect(pen(refused)).toBeUndefined();
  expect(JSON.stringify(refused.toJSON())).toContain('Drawing is unavailable. The PDF is signed.');
  act(() => refused.unmount());
});

it('leaves D and H to editable fields, including contenteditable, and ignores D in Organize', async () => {
  let ui!: ReactTestRenderer; act(() => { ui = create(<App />); });
  await open(ui);
  await act(async () => button(ui, 'Select text on page').props.onClick());
  for (const target of [{ matches: () => true }, { matches: () => false, isContentEditable: true }]) {
    const preventDefault = vi.fn();
    key('d', { target, preventDefault });
    key('h', { target });
    expect(preventDefault).not.toHaveBeenCalled();
    expect(button(ui, 'Draw (D)').props['aria-pressed']).toBeFalsy();
    expect(button(ui, 'Pan document').props['aria-pressed']).toBeFalsy();
  }
  act(() => ui.root.findByProps({ 'aria-expanded': false }).props.onClick());
  await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Organize pages'))!.props.onClick());
  expect(ui.root.findByProps({ 'aria-label': 'Organize pages workspace' })).toBeTruthy();
  key('d');
  await act(async () => {});
  expect(ui.root.findByProps({ 'aria-label': 'Organize pages workspace' })).toBeTruthy();
  expect(ui.root.findAllByProps({ 'aria-label': 'Draw (D)' })).toHaveLength(0);
  act(() => ui.unmount());
});

it('takes back the last held stroke with the toolbar Undo, as Ctrl+Z does, without adding the drawing', async () => {
  vi.mocked(createDrawing).mockResolvedValue(document(1));
  const ui = await start();
  expect(button(ui, 'Undo').props.disabled).toBe(true);
  await stroke(ui, 0, [[0.1, 0.1], [0.2, 0.2]]);
  await stroke(ui, 0, [[0.3, 0.3], [0.4, 0.4]]);
  expect(button(ui, 'Undo').props.disabled).toBe(false);
  expect(button(ui, 'Undo').props['data-pen-surface']).toBe('');
  await act(async () => button(ui, 'Undo').props.onClick());
  expect(pen(ui)!.pending?.strokes).toHaveLength(1);
  await act(async () => button(ui, 'Undo').props.onClick());
  expect(pen(ui)!.pending).toBeNull();
  expect(button(ui, 'Undo').props['data-pen-surface']).toBeUndefined();
  expect(createDrawing).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

const later = () => { let resolve!: (value: DocumentInfo) => void, reject!: (reason: unknown) => void; const promise = new Promise<DocumentInfo>((done, fail) => { resolve = done; reject = fail; }); return { promise, resolve, reject }; };
const finish = (ui: ReactTestRenderer) => act(async () => ui.root.findAllByType('button').find(item => item.children.join('') === 'Finish drawing')!.props.onClick());

it('queues a drawing finished while the previous one is still saving, and saves it afterwards', async () => {
  const first = later();
  vi.mocked(createDrawing).mockReturnValueOnce(first.promise).mockResolvedValueOnce(document(2));
  let capture: ((event: KeyboardEvent) => void) | undefined;
  vi.stubGlobal('document', { addEventListener: (type: string, listener: (event: KeyboardEvent) => void) => { if (type === 'keydown') capture = listener; }, removeEventListener: (type: string) => { if (type === 'keydown') capture = undefined; } });
  const ui = await start();
  await stroke(ui, 0, [[0.1, 0.1], [0.2, 0.2]]);
  await stroke(ui, 1, [[0.3, 0.3], [0.4, 0.4]]);
  await act(async () => capture!({ key: 'Escape', ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, target: null, preventDefault: vi.fn(), stopPropagation: vi.fn() } as unknown as KeyboardEvent));
  expect(createDrawing).toHaveBeenCalledOnce();
  await act(async () => first.resolve(document(1)));
  expect(createDrawing).toHaveBeenCalledTimes(2);
  expect(createDrawing).toHaveBeenLastCalledWith(1, 1, 1, [[[0.3, 0.3], [0.4, 0.4]]], expect.anything(), 0);
  expect(pen(ui)!.pending).toBeNull();
  act(() => ui.unmount());
});

it('keeps the strokes on screen when the save fails, and saves them on retry', async () => {
  vi.mocked(createDrawing).mockRejectedValueOnce('Disk is full.').mockResolvedValueOnce(document(1));
  const ui = await start();
  await stroke(ui, 0, [[0.1, 0.1], [0.2, 0.2]]);
  key('Escape');
  await act(async () => {});
  expect(createDrawing).toHaveBeenCalledOnce();
  expect(pen(ui)!.pending?.strokes).toEqual([[[0.1, 0.1], [0.2, 0.2]]]);
  expect(JSON.stringify(ui.toJSON())).toContain('Not saved yet');
  await finish(ui);
  expect(createDrawing).toHaveBeenCalledTimes(2);
  expect(createDrawing).toHaveBeenLastCalledWith(1, 0, 0, [[[0.1, 0.1], [0.2, 0.2]]], expect.anything(), 0);
  expect(pen(ui)?.pending ?? null).toBeNull();
  act(() => ui.unmount());
});

it('lets Undo remove strokes that could not be saved, even after leaving the pen', async () => {
  vi.mocked(createDrawing).mockRejectedValue('Refused.');
  const ui = await start();
  await stroke(ui, 0, [[0.1, 0.1], [0.2, 0.2]]);
  await act(async () => button(ui, 'Draw (D)').props.onClick());
  expect(createDrawing).toHaveBeenCalledOnce();
  expect(ui.root.findAllByProps({ 'aria-label': 'Pen options' }).length).toBeGreaterThan(0);
  await act(async () => button(ui, 'Undo').props.onClick());
  expect(pen(ui)?.pending ?? null).toBeNull();
  expect(ui.root.findAllByProps({ 'aria-label': 'Pen options' })).toHaveLength(0);
  expect(createDrawing).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});
