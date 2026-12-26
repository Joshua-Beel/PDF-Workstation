import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import CommentsPanel from './CommentsPanel';
import Viewer from './Viewer';
import { createShape, deleteShape, documentAnnotations, moveOtherShape, openDocument, restyleOtherShape, updateShape, type DocumentAnnotations } from './bridge';
import type { ShapeView } from './ShapeLayer';
import { REDRAW_NOTICE } from './ShapeStylePanel';
import type { DocumentInfo } from './model';

const closing = vi.hoisted(() => ({ handler: undefined as ((event: { preventDefault: () => void }) => void) | undefined }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onCloseRequested: async (handler: typeof closing.handler) => { closing.handler = handler; return () => {}; }, destroy: vi.fn() }) }));
vi.mock('@tauri-apps/api/webview', () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock('./bridge', () => ({ native: true, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), documentPageLabels: vi.fn(async () => null), ocrCapability: vi.fn(async () => null), recoveryOffers: vi.fn(async () => []), createShape: vi.fn(), updateShape: vi.fn(), deleteShape: vi.fn(), moveOtherShape: vi.fn(), restyleOtherShape: vi.fn() }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));
vi.mock('./Organizer', () => ({ default: () => <div /> }));

const document = (revision = 0): DocumentInfo => ({ id: 1, name: 'drawn.pdf', path: 'C:/drawn.pdf', pages: [{ width: 612, height: 792 }], revision, dirty: revision > 0, can_undo: revision > 0, can_redo: false });
const offer = { allowed: true, reason: null };
const annotations = (revision = 0): DocumentAnnotations => ({ documentId: 1, revision, status: 'supported', reason: null, annotations: [], drawings: [], viewOnlyTruncated: 0,
  shapes: [{ id: 'mine', page: 0, kind: 'square', rect: { x: .1, y: .1, width: .2, height: .2 }, points: [], stroke: [1, 0, 0], interior: [], width: 1, opacity: 1, dash: null, endings: ['None', 'None'] }],
  viewOnly: [{ page: 0, subtype: 'Line', author: 'Reviewer', subject: null, contents: null, modified: null, reply: false, shape: { object: { number: 7, generation: 0 }, rect: { x: .4, y: .4, width: .2, height: .1 }, move: offer, style: offer } }] });
let keydown: ((event: KeyboardEvent) => void) | undefined;
beforeEach(() => {
  vi.clearAllMocks(); const storage = new Map(); keydown = undefined; closing.handler = undefined;
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: (type: string, listener: (event: KeyboardEvent) => void) => { if (type === 'keydown') keydown = listener; }, removeEventListener: vi.fn() });
  vi.mocked(documentAnnotations).mockImplementation(async (_id, revision) => annotations(revision));
});
afterEach(() => vi.unstubAllGlobals());
const labelled = (ui: ReactTestRenderer, label: string) => ui.root.findByProps({ 'aria-label': label });
const named = (ui: ReactTestRenderer, text: string) => ui.root.findAllByType('button').find(item => item.children.join('') === text)!;
const key = (value: string, extra: object = {}) => act(async () => keydown!({ key: value, ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, preventDefault: vi.fn(), target: { matches: () => false }, ...extra } as unknown as KeyboardEvent));
const view = (ui: ReactTestRenderer) => ui.root.findByType(Viewer).props.shapes as ShapeView | undefined;
async function open() {
  let ui!: ReactTestRenderer; await act(async () => { ui = create(<App />); });
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: document() });
  await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick());
  return ui;
}
async function comments() {
  const ui = await open();
  await act(async () => labelled(ui, 'Add comment').props.onClick());
  return ui;
}

it('names a saved arrow as an arrow in the list and the dialog, without calling it another app\u2019s', async () => {
  const saved = annotations();
  vi.mocked(documentAnnotations).mockResolvedValue({ ...saved, viewOnly: [{ ...saved.viewOnly![0], shape: { ...saved.viewOnly![0].shape!, arrow: true } }] });
  const ui = await comments();
  expect(JSON.stringify(ui.toJSON())).toContain('This annotation came with the file. A shape with an Edit button');
  await act(async () => labelled(ui, 'Edit arrow on page 1').props.onClick());
  expect(ui.root.findByProps({ id: 'shape-title' }).children.join('')).toBe('Arrow on page 1');
  act(() => ui.unmount());
});

it('says why a shape something else refers to cannot be deleted, and offers no delete for it', async () => {
  const saved = annotations(); const held = { code: 'held', text: 'Another comment or part of this PDF refers to this shape, so it cannot be deleted here.' };
  vi.mocked(documentAnnotations).mockResolvedValue({ ...saved, viewOnly: [{ ...saved.viewOnly![0], shape: { ...saved.viewOnly![0].shape!, held } }] });
  const ui = await comments();
  expect(JSON.stringify(ui.toJSON())).toContain(held.text);
  await act(async () => labelled(ui, 'Edit line on page 1').props.onClick());
  expect(JSON.stringify(ui.root.findByType('dialog').findAllByType('p').map(item => item.children.join('')))).toContain(held.text);
  expect(named(ui, 'Delete shape')).toBeUndefined();
  act(() => ui.unmount());
});

it('lists a shape the app wrote by its name, without claiming who made it', async () => {
  const ui = await comments();
  const list = JSON.stringify(ui.root.findByProps({ 'aria-label': 'Shapes' }).findAllByType('span').map(item => item.children.join('')));
  expect(list).toBe('["Shape"]');
  act(() => ui.unmount());
});

it('starts the shape tools from the toolbar and S, with the ruled defaults, and draws through create_shape', async () => {
  vi.mocked(createShape).mockResolvedValue(document(1));
  const ui = await open();
  await key('s');
  expect(labelled(ui, 'Draw shapes (S)').props['aria-pressed']).toBe(true);
  expect(view(ui)).toMatchObject({ active: true, tool: 'rectangle', style: { stroke: [1, 0, 0], interior: [], width: 1, opacity: 1 } });
  expect(labelled(ui, 'Shape width').props.value).toBe('1');
  expect(named(ui, 'No fill').props['aria-pressed']).toBe(true);
  await act(async () => named(ui, 'Arrow').props.onClick());
  expect(ui.root.findAllByProps({ 'aria-label': 'Custom fill colour' })).toHaveLength(0);
  await act(async () => view(ui)!.onCreate(0, [.1, .1], [.5, .5], 612, 792));
  expect(createShape).toHaveBeenCalledExactlyOnceWith(1, 0, 0, { kind: 'line', points: [[.1, .1], [.5, .5]], stroke: [1, 0, 0], interior: [], width: 1, opacity: 1, endings: ['None', 'OpenArrow'] }, 0);
  await key('d');
  expect(labelled(ui, 'Draw shapes (S)').props['aria-pressed']).toBe(false);
  await key('s');
  expect(labelled(ui, 'Draw (D)').props['aria-pressed']).toBe(false);
  await key('Escape');
  expect(labelled(ui, 'Draw shapes (S)').props['aria-pressed']).toBe(false);
  act(() => ui.unmount());
});

it('refuses to close the window or the tab with the ruled text while a shape is being dragged', async () => {
  const ui = await open();
  await key('s');
  await act(async () => view(ui)!.onDrawing(true));
  const preventDefault = vi.fn();
  await act(async () => closing.handler!({ preventDefault }));
  expect(preventDefault).toHaveBeenCalledOnce();
  expect(JSON.stringify(ui.toJSON())).toContain('Finish or undo the drawing in progress before closing.');
  await act(async () => labelled(ui, 'Dismiss message').props.onClick());
  await key('w', { ctrlKey: true });
  expect(ui.root.findByType(Viewer).props.document.id).toBe(1);
  expect(JSON.stringify(ui.toJSON())).toContain('Finish or undo the drawing in progress before closing.');
  await act(async () => view(ui)!.onDrawing(false));
  preventDefault.mockClear();
  await act(async () => closing.handler!({ preventDefault }));
  expect(preventDefault).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

const closeRefusedText = 'Finish or undo the drawing in progress before closing.';
const closeWindow = async () => {
  const preventDefault = vi.fn();
  await act(async () => closing.handler!({ preventDefault }));
  return preventDefault.mock.calls.length > 0;
};

it('keeps a tab and window open over the first pen stroke while it is still under the pointer', async () => {
  const ui = await open();
  await act(async () => labelled(ui, 'Draw (D)').props.onClick());
  await act(async () => ui.root.findByType(Viewer).props.pen.onStroking(true));
  await key('w', { ctrlKey: true });
  expect(ui.root.findByType(Viewer).props.document.id).toBe(1);
  expect(JSON.stringify(ui.toJSON())).toContain(closeRefusedText);
  expect(await closeWindow()).toBe(true);
  act(() => ui.unmount());
});

it('stops the window and asks before closing the tab while pen strokes are held', async () => {
  const ui = await open();
  await act(async () => labelled(ui, 'Draw (D)').props.onClick());
  await act(async () => ui.root.findByType(Viewer).props.pen.onStroke(0, [[.1, .1], [.2, .2]], 612, 792));
  expect(await closeWindow()).toBe(true);
  expect(JSON.stringify(ui.toJSON())).toContain(closeRefusedText);
  await key('w', { ctrlKey: true });
  expect(ui.root.findByType(Viewer).props.document.id).toBe(1);
  expect(JSON.stringify(ui.toJSON())).toContain('Discard unsaved edits?');
  act(() => ui.unmount());
});

it('moves, restyles and deletes the app\u2019s own shape, with no redraw notice', async () => {
  vi.mocked(updateShape).mockResolvedValueOnce(document(1)).mockResolvedValueOnce(document(2));
  vi.mocked(deleteShape).mockResolvedValue(document(3));
  const ui = await comments();
  const select = () => act(async () => ui.root.findByType(CommentsPanel).props.onSelectShape('app:mine', 0));
  await select();
  expect(JSON.stringify(ui.toJSON())).not.toContain(REDRAW_NOTICE);
  await act(async () => named(ui, 'Move right').props.onClick());
  expect(updateShape).toHaveBeenLastCalledWith(1, 0, 'mine', expect.objectContaining({ rect: { x: expect.closeTo(.1 + 5 / 612), y: .1, width: expect.closeTo(.2), height: expect.closeTo(.2) } }), 0);
  await act(async () => labelled(ui, 'Line width').props.onChange({ target: { value: '4' } }));
  await act(async () => named(ui, 'Apply style').props.onClick());
  expect(updateShape).toHaveBeenLastCalledWith(1, 1, 'mine', expect.objectContaining({ width: 4, stroke: [1, 0, 0], opacity: 1 }), 0);
  await select();
  await act(async () => named(ui, 'Delete shape').props.onClick());
  expect(deleteShape).toHaveBeenCalledExactlyOnceWith(1, 2, 'mine', 0);
  act(() => ui.unmount());
});

it('moves and restyles another app\u2019s shape with only the changed values, the notice, and no delete or opacity', async () => {
  vi.mocked(moveOtherShape).mockResolvedValue(document(1));
  vi.mocked(restyleOtherShape).mockRejectedValue('The new width does not fit inside this shape.');
  const ui = await comments();
  await act(async () => labelled(ui, 'Edit line on page 1').props.onClick());
  expect(JSON.stringify(ui.toJSON())).toContain(REDRAW_NOTICE);
  expect(named(ui, 'Delete shape')).toBeUndefined();
  expect(ui.root.findAllByProps({ 'aria-label': 'Opacity' })).toHaveLength(0);
  expect(named(ui, 'Apply style').props.disabled).toBe(true);
  await act(async () => named(ui, 'Move down').props.onClick());
  expect(moveOtherShape).toHaveBeenCalledExactlyOnceWith(1, 0, 0, { number: 7, generation: 0 }, 0, expect.closeTo(5 / 792), 0);
  await act(async () => labelled(ui, 'Start arrowhead').props.onChange({ target: { value: 'None' } }));
  expect(named(ui, 'Apply style').props.disabled).toBe(true);
  await act(async () => labelled(ui, 'End arrowhead').props.onChange({ target: { value: 'ClosedArrow' } }));
  await act(async () => labelled(ui, 'Line width').props.onChange({ target: { value: '12' } }));
  await act(async () => named(ui, 'Apply style').props.onClick());
  expect(restyleOtherShape).toHaveBeenCalledExactlyOnceWith(1, 1, 0, { number: 7, generation: 0 }, { width: 12, endings: ['None', 'ClosedArrow'] }, 0);
  expect(ui.root.findByProps({ role: 'alert' }).children.join('')).toContain('The new width does not fit inside this shape.');
  act(() => ui.unmount());
});

it('refuses to close the window while a pen stroke is still under the pointer, and says why nothing draws while the list loads or fails', async () => {
  const ui = await open();
  await act(async () => labelled(ui, 'Draw (D)').props.onClick());
  await act(async () => ui.root.findByType(Viewer).props.pen.onStroking(true));
  const preventDefault = vi.fn();
  await act(async () => closing.handler!({ preventDefault }));
  expect(preventDefault).toHaveBeenCalledOnce();
  expect(JSON.stringify(ui.toJSON())).toContain('Finish or undo the drawing in progress before closing.');
  act(() => ui.unmount());
  vi.mocked(documentAnnotations).mockRejectedValue('The list could not be read.');
  const failed = await open();
  await key('s');
  expect(JSON.stringify(failed.toJSON())).toContain('Drawing is unavailable. The list could not be read.');
  act(() => failed.unmount());
  vi.mocked(documentAnnotations).mockImplementation(() => new Promise(() => {}));
  const loading = await open();
  await key('s');
  expect(JSON.stringify(loading.toJSON())).toContain('Loading this page\u2019s annotations');
  act(() => loading.unmount());
});
