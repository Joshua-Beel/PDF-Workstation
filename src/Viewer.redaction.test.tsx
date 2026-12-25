import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import Viewer from './Viewer';
import { renderPage } from './bridge';
import { currentPageAt, pageLayout, type DocumentInfo } from './model';

vi.mock('./bridge', () => ({ renderPage: vi.fn(), retryPdfEngine: vi.fn() }));
vi.mock('./TextLayer', () => ({ default: () => null }));

const letter = { width: 612, height: 792 };
const info: DocumentInfo = { id: 3, revision: 0, name: 'a.pdf', path: 'C:/a.pdf', pages: [letter, letter, { width: 792, height: 612 }], dirty: false, can_undo: false, can_redo: false };
const mark = (x: number) => ({ x, y: 10, width: 30, height: 40 });
const page = { left: 0, top: 0, width: 400, height: 300 };
const node = { scrollTop: 0, scrollLeft: 0, scrollTo: vi.fn(), setPointerCapture: vi.fn(), getBoundingClientRect: () => page };

beforeEach(() => {
  vi.useFakeTimers(); vi.clearAllMocks();
  vi.mocked(renderPage).mockResolvedValue('blob:test');
  vi.stubGlobal('window', { devicePixelRatio: 1, setTimeout, clearTimeout });
  vi.stubGlobal('URL', { revokeObjectURL: vi.fn() });
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
});
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

const flush = () => act(async () => { vi.advanceTimersByTime(35); await Promise.resolve(); await Promise.resolve(); });
const layerOf = (ui: ReactTestRenderer, number: number) => ui.root.find(item => item.type === 'div' && item.props['aria-label'] === `Page ${number}`).find(item => item.type === 'div' && item.props['data-testid'] === 'comment-layer');

it('shows and takes marks on every page on screen, also a short last page that never becomes the current one', async () => {
  const scale = 50 / 100 * 96 / 72, layout = pageLayout(info.pages, scale), end = layout.height - 800;
  expect(currentPageAt(layout, end + 80)).toBe(1);
  const onPage = vi.fn(), onRedactionCreate = vi.fn(); let ui!: ReactTestRenderer;
  const view = (redactions: Record<number, ReturnType<typeof mark>[]> | null) => <Viewer document={info} zoom={50} fit="none" target={{ page: 0, token: 0 }} onPage={onPage} hand={false} redactions={redactions} onRedactionCreate={onRedactionCreate} />;
  act(() => { ui = create(view({ 1: [mark(5)], 2: [mark(79.2), mark(200)] }), { createNodeMock: () => node }); });
  act(() => ui.root.findAll(item => typeof item.props.onScroll === 'function')[0].props.onScroll({ currentTarget: { scrollTop: end } }));
  await flush();
  for (const image of ui.root.findAllByType('img')) act(() => image.props.onLoad());
  expect(onPage).toHaveBeenLastCalledWith(1);
  expect(layerOf(ui, 2).findAllByType('span')).toHaveLength(1);
  const last = layerOf(ui, 3).findAllByType('span');
  expect(last).toHaveLength(2);
  expect(last[0].props.style.left).toBe('10%');
  const at = (clientX: number, clientY: number) => { const layer = layerOf(ui, 3), target = { setPointerCapture: vi.fn() }; return { layer, event: { button: 0, pointerId: 1, clientX, clientY, target, currentTarget: target } }; };
  act(() => { const { layer, event } = at(40, 30); layer.props.onPointerDown(event); });
  act(() => { const { layer, event } = at(80, 90); layer.props.onPointerUp(event); });
  expect(onRedactionCreate).toHaveBeenCalledOnce();
  const [drawnOn, rect] = onRedactionCreate.mock.calls[0];
  expect(drawnOn).toBe(2);
  expect([rect.x, rect.y, rect.width, rect.height].map(value => Math.round(value * 10) / 10)).toEqual([79.2, 61.2, 79.2, 122.4]);
  onRedactionCreate.mockClear();
  act(() => ui.update(view(null)));
  expect(layerOf(ui, 3).findAllByType('span')).toHaveLength(0);
  act(() => { const { layer, event } = at(40, 30); layer.props.onPointerDown(event); });
  act(() => { const { layer, event } = at(80, 90); layer.props.onPointerUp(event); });
  expect(onRedactionCreate).not.toHaveBeenCalled();
  act(() => ui.unmount());
});
