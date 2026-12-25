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
    { key: 'other:7.0', page: 0, kind: 'square', object: { number: 7, generation: 0 }, rect, move: offer, style: offer },
    { key: 'other:8.0', page: 0, kind: 'circle', object: { number: 8, generation: 0 }, rect, move: { allowed: false, reason: { code: 'locked', text: 'Locked.' } }, style: offer },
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
