import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import { createDrawing, createShape, documentAnnotations, openDocument, reopenDocument } from './bridge';
import type { PenView } from './PenLayer';
import type { ShapeView } from './ShapeLayer';
import type { DocumentInfo } from './model';

type DropEvent = { payload: { type: string; paths?: string[] } };
const shell = vi.hoisted(() => ({ drop: undefined as ((event: DropEvent) => void) | undefined }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({
  onCloseRequested: vi.fn(async () => () => {}),
  onDragDropEvent: vi.fn(async (handler: (event: DropEvent) => void) => { shell.drop = handler; return () => {}; }),
}) }));
vi.mock('./bridge', () => ({ native: true, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), documentAnnotations: vi.fn(), createDrawing: vi.fn(), createShape: vi.fn(), documentPageLabels: vi.fn(async () => null), ocrCapability: vi.fn(async () => null), recoveryOffers: vi.fn(async () => []) }));
// The real drawing layers, so that the stroke and the drag are under way exactly as with a pointer.
vi.mock('./Viewer', async () => {
  const { default: PenLayer } = await import('./PenLayer');
  const { default: ShapeLayer } = await import('./ShapeLayer');
  const bounds = () => ({ left: 0, top: 0, width: 612, height: 792 }) as DOMRect;
  const page = { page: 0, pageWidth: 612, pageHeight: 792, imageBounds: bounds, layoutKey: 'one' };
  return { default: ({ pen, shapes }: { pen?: PenView; shapes?: ShapeView }) => <>{pen && <PenLayer {...page} view={pen} />}{shapes && <ShapeLayer {...page} view={shapes} />}</> };
});

const document = (revision = 0): DocumentInfo => ({ id: 1, name: 'drawn.pdf', path: 'C:/drawn.pdf', pages: [{ width: 612, height: 792 }], revision, dirty: revision > 0, can_undo: revision > 0, can_redo: false });
beforeEach(() => {
  vi.clearAllMocks(); shell.drop = undefined; const storage = new Map<string, string>();
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: vi.fn(), removeEventListener: vi.fn() });
  vi.mocked(documentAnnotations).mockImplementation(async (_id, revision) => ({ documentId: 1, revision, status: 'supported' as const, reason: null, annotations: [], drawings: [], shapes: [], viewOnly: [], viewOnlyTruncated: 0 }));
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: document() });
});
afterEach(() => vi.unstubAllGlobals());

async function start(tool: string) {
  let ui!: ReactTestRenderer; await act(async () => { ui = create(<App />); });
  await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick());
  await act(async () => ui.root.findByProps({ 'aria-label': tool }).props.onClick());
  return ui;
}
const pointer = (ui: ReactTestRenderer, layer: string, handler: 'onPointerDown' | 'onPointerMove' | 'onPointerUp', clientX: number, clientY: number) =>
  act(async () => ui.root.findByProps({ 'data-testid': layer }).props[handler]({ button: 0, pointerId: 1, clientX, clientY, preventDefault: vi.fn(), currentTarget: {} }));
async function dropThenRelease(ui: ReactTestRenderer, layer: string) {
  await pointer(ui, layer, 'onPointerDown', 100, 100);
  await pointer(ui, layer, 'onPointerMove', 200, 120);
  await act(async () => shell.drop!({ payload: { type: 'drop', paths: ['C:/docs/other.pdf'] } }));
  expect(reopenDocument).not.toHaveBeenCalled();
  expect(JSON.stringify(ui.toJSON())).toContain('Finish the current operation or dialog before opening a dropped PDF.');
  expect(ui.root.findByProps({ 'data-testid': layer }).findAllByType('svg')).toHaveLength(1);
  await pointer(ui, layer, 'onPointerUp', 300, 300);
}

it('keeps a pen stroke that is under way when a file is dropped, and does not open the file', async () => {
  vi.mocked(createDrawing).mockResolvedValue(document(1));
  const ui = await start('Draw (D)');
  await dropThenRelease(ui, 'pen-layer');
  await act(async () => ui.root.findAllByType('button').find(item => item.children.join('') === 'Finish drawing')!.props.onClick());
  expect(createDrawing).toHaveBeenCalledOnce();
  // Both points from before the drop and the one after it.
  expect(vi.mocked(createDrawing).mock.calls[0][3][0]).toHaveLength(3);
  expect(reopenDocument).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('keeps a shape that is being dragged out when a file is dropped, and does not open the file', async () => {
  vi.mocked(createShape).mockResolvedValue(document(1));
  const ui = await start('Draw shapes (S)');
  await dropThenRelease(ui, 'shape-layer');
  expect(createShape).toHaveBeenCalledOnce();
  expect(reopenDocument).not.toHaveBeenCalled();
  act(() => ui.unmount());
});
