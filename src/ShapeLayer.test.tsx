import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { expect, it, vi } from 'vitest';
import ShapeLayer, { type ShapeView } from './ShapeLayer';
import { SHAPE_DEFAULT_STYLE } from './shapeInput';

const offer = { allowed: true, reason: null };
const view = (change: Partial<ShapeView> = {}): ShapeView => ({ active: true, tool: 'rectangle', style: SHAPE_DEFAULT_STYLE, shapes: [], others: [], selectable: false, onCreate: vi.fn(), onSelect: vi.fn(), onMove: vi.fn(), onDrawing: vi.fn(), ...change });
const bounds = () => ({ left: 0, top: 0, width: 100, height: 200 }) as DOMRect;
const render = (shapes: ShapeView) => { let ui!: ReactTestRenderer; act(() => { ui = create(<ShapeLayer page={0} pageWidth={612} pageHeight={792} view={shapes} imageBounds={bounds} layoutKey="1" />); }); return ui; };
const pointer = (x: number, y: number) => ({ button: 0, pointerId: 1, clientX: x, clientY: y, preventDefault: vi.fn(), stopPropagation: vi.fn(), currentTarget: { setPointerCapture: vi.fn() } });
const layer = (ui: ReactTestRenderer) => ui.root.findByProps({ 'data-testid': 'shape-layer' });

it('draws by dragging, with a preview, and reports that a drawing is in progress', () => {
  const shapes = view();
  const ui = render(shapes);
  act(() => layer(ui).props.onPointerDown(pointer(10, 20)));
  expect(shapes.onDrawing).toHaveBeenLastCalledWith(true);
  act(() => layer(ui).props.onPointerMove(pointer(60, 120)));
  expect(ui.root.findAllByType('rect')).toHaveLength(1);
  act(() => layer(ui).props.onPointerUp(pointer(60, 120)));
  expect(shapes.onCreate).toHaveBeenCalledExactlyOnceWith(0, [.1, .1], [.6, .6], 612, 792);
  expect(shapes.onDrawing).toHaveBeenLastCalledWith(false);
  expect(ui.root.findAllByType('rect')).toHaveLength(0);
  act(() => ui.unmount());
});

it('drops a cancelled drag', () => {
  const shapes = view();
  const ui = render(shapes);
  act(() => layer(ui).props.onPointerDown(pointer(10, 20)));
  act(() => layer(ui).props.onPointerCancel(pointer(10, 20)));
  act(() => layer(ui).props.onPointerUp(pointer(60, 120)));
  expect(shapes.onCreate).not.toHaveBeenCalled();
  expect(shapes.onDrawing).toHaveBeenLastCalledWith(false);
  act(() => ui.unmount());
});

it('offers targets that move by drag or arrow keys, and only selects a shape that cannot move', () => {
  const rect = { x: .1, y: .1, width: .2, height: .2 };
  const shapes = view({ active: false, selectable: true, others: [
    { key: 'other:7.0', page: 0, kind: 'square', object: { number: 7, generation: 0 }, rect, move: offer, style: offer, unseen: false },
    { key: 'other:8.0', page: 0, kind: 'circle', object: { number: 8, generation: 0 }, rect, move: { allowed: false, reason: { code: 'locked', text: 'Locked.' } }, style: offer, unseen: false },
  ] });
  const ui = render(shapes);
  const target = (label: string) => ui.root.findByProps({ 'aria-label': label });
  const movable = target('Edit rectangle on page 1. Arrow keys move it.');
  act(() => movable.props.onPointerDown(pointer(10, 10)));
  act(() => movable.props.onPointerMove(pointer(20, 30)));
  act(() => movable.props.onPointerUp(pointer(20, 30)));
  act(() => movable.props.onClick());
  expect(shapes.onMove).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ key: 'other:7.0' }), expect.closeTo(.1), expect.closeTo(.1));
  expect(shapes.onSelect).not.toHaveBeenCalled();
  act(() => movable.props.onKeyDown({ key: 'ArrowRight', shiftKey: true, preventDefault: vi.fn(), stopPropagation: vi.fn() }));
  expect(shapes.onMove).toHaveBeenLastCalledWith(expect.anything(), expect.closeTo(10 / 612), 0);
  const fixed = target('Edit oval on page 1.');
  act(() => fixed.props.onKeyDown({ key: 'ArrowRight', preventDefault: vi.fn(), stopPropagation: vi.fn() }));
  act(() => fixed.props.onClick());
  expect(shapes.onMove).toHaveBeenCalledTimes(2);
  expect(shapes.onSelect).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ key: 'other:8.0' }));
  act(() => ui.unmount());
});

// Regression (code review P2-1): a page-sized shape must not take the click that places a comment on it.
it('takes presses on a shape\u2019s outline only, and gives no target to a shape that cannot be edited or is not shown', () => {
  const page = { x: 0, y: 0, width: 1, height: 1 };
  const refused = { allowed: false, reason: { code: 'locked', text: 'Locked.' } };
  const other = (number: number, change: object) => ({ key: `other:${number}.0`, page: 0, kind: 'square' as const, object: { number, generation: 0 }, rect: page, move: offer, style: offer, unseen: false, ...change });
  const line = { id: 'mine', page: 0, kind: 'line' as const, rect: page, points: [[0, 0], [1, 1]] as [number, number][], stroke: [1, 0, 0], interior: [], width: 1, opacity: 1, dash: null, endings: ['None', 'None'] as [string, string] };
  const ui = render(view({ active: false, selectable: true, shapes: [line], others: [other(1, {}), other(2, { kind: 'circle' }), other(3, { move: refused, style: refused }), other(4, { unseen: true })] }));
  expect(ui.root.findAllByType('button')).toHaveLength(3);
  expect(ui.root.findAllByProps({ 'data-hit': '' }).map(node => node.type)).toEqual(['rect', 'ellipse', 'line']);
  expect(ui.root.findByType('line').props).toMatchObject({ x1: '0%', y1: '0%', x2: '100%', y2: '100%' });
  // The CSS that keeps the box itself out of hit testing is pinned in scripts/shape-hit-area.test.ts.
  act(() => ui.unmount());
});

it('counts a move drag as a drawing in progress and drops it when the shapes stop being selectable', () => {
  const shapes = view({ active: false, selectable: true, others: [{ key: 'other:7.0', page: 0, kind: 'square', object: { number: 7, generation: 0 }, rect: { x: .1, y: .1, width: .2, height: .2 }, move: offer, style: offer, unseen: false }] });
  const ui = render(shapes);
  const target = () => ui.root.findByType('button');
  act(() => target().props.onPointerDown(pointer(10, 10)));
  expect(shapes.onDrawing).not.toHaveBeenCalled();
  act(() => target().props.onPointerMove(pointer(30, 30)));
  expect(shapes.onDrawing).toHaveBeenLastCalledWith(true);
  act(() => { ui.update(<ShapeLayer page={0} pageWidth={612} pageHeight={792} view={{ ...shapes, selectable: false }} imageBounds={bounds} layoutKey="1" />); });
  expect(shapes.onDrawing).toHaveBeenLastCalledWith(false);
  act(() => { ui.update(<ShapeLayer page={0} pageWidth={612} pageHeight={792} view={shapes} imageBounds={bounds} layoutKey="1" />); });
  act(() => target().props.onPointerMove(pointer(60, 60)));
  act(() => target().props.onPointerUp(pointer(60, 60)));
  expect(shapes.onMove).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('gives a shape moved by keyboard the focus again when its page is shown', () => {
  const refocus = { current: null as string | null };
  const shapes = view({ active: false, selectable: true, refocus, others: [{ key: 'other:7.0', page: 0, kind: 'square', object: { number: 7, generation: 0 }, rect: { x: .1, y: .1, width: .2, height: .2 }, move: offer, style: offer, unseen: false }] });
  const focus = vi.fn();
  const mount = () => { let ui!: ReactTestRenderer; act(() => { ui = create(<ShapeLayer page={0} pageWidth={612} pageHeight={792} view={shapes} imageBounds={bounds} layoutKey="1" />, { createNodeMock: element => element.type === 'button' ? { focus } : null }); }); return ui; };
  const first = mount();
  act(() => first.root.findByType('button').props.onKeyDown({ key: 'ArrowRight', preventDefault: vi.fn(), stopPropagation: vi.fn() }));
  expect(refocus.current).toBe('other:7.0');
  act(() => first.unmount());
  const second = mount();
  expect(focus).toHaveBeenCalledExactlyOnceWith({ preventScroll: true });
  expect(refocus.current).toBeNull();
  act(() => second.unmount());
});

it('previews an arrow head at the size the writer draws', () => {
  const ui = render(view({ tool: 'arrow' }));
  act(() => layer(ui).props.onPointerDown(pointer(0, 100)));
  act(() => layer(ui).props.onPointerMove(pointer(50, 100)));
  const [[x1, y1], tip] = ui.root.findByType('polyline').props.points.split(' ').map((point: string) => point.split(',').map(Number));
  expect([tip[0] - x1, y1 - tip[1]]).toEqual([expect.closeTo(3 * Math.cos(Math.PI / 6)), expect.closeTo(1.5)]);
  act(() => ui.unmount());
});

// Trial of 2026-12-25: a saved line is listed with its ends, so a press on its middle picks it, not only its box.
it('takes presses along a listed line, and calls an arrow an arrow', () => {
  const rect = { x: .2, y: .2, width: .4, height: .4 };
  const other = { key: 'other:7.0', page: 0, kind: 'line' as const, object: { number: 7, generation: 0 }, rect, line: [[.2, .6], [.6, .2]] as [[number, number], [number, number]], arrow: true, move: offer, style: offer, unseen: false };
  const ui = render(view({ active: false, selectable: true, others: [other] }));
  expect(ui.root.findAllByProps({ 'data-hit': '' }).map(node => node.type)).toEqual(['line']);
  const hit = ui.root.findByType('line').props;
  expect([hit.x1, hit.y1, hit.x2, hit.y2].map(value => Math.round(parseFloat(value)))).toEqual([0, 100, 100, 0]);
  expect(ui.root.findByType('button').props['aria-label']).toMatch(/^Edit arrow on page 1\./);
  act(() => ui.unmount());
});
