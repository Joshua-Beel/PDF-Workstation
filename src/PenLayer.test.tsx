import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { describe, expect, it, vi } from 'vitest';
import PenLayer, { type PenView } from './PenLayer';
import { PEN_DEFAULT_STYLE } from './drawingInput';
import type { Drawing } from './bridge';

const bounds = { left: 10, top: 20, width: 612, height: 792 } as DOMRect;
const imageBounds = () => bounds;
const drawing: Drawing = { id: 'd1', page: 1, rect: { x: 0.1, y: 0.1, width: 0.2, height: 0.1 }, color: [0, 0, 1], width: 2, opacity: 0.5 };
const view = (overrides: Partial<PenView> = {}): PenView => ({ active: true, style: PEN_DEFAULT_STYLE, pending: null, drawings: [], selectable: false, onStroke: vi.fn(), onSelect: vi.fn(), onMove: vi.fn(), ...overrides });
const render = (pen: PenView) => { let ui!: ReactTestRenderer; act(() => { ui = create(<PenLayer page={1} pageWidth={612} pageHeight={792} view={pen} imageBounds={imageBounds} layoutKey="k" />); }); return ui; };
const pointer = (x: number, y: number, extra: object = {}) => ({ button: 0, pointerId: 4, clientX: bounds.left + x, clientY: bounds.top + y, preventDefault: vi.fn(), stopPropagation: vi.fn(), currentTarget: { setPointerCapture: vi.fn() }, nativeEvent: {}, ...extra });

describe('PenLayer', () => {
  it('captures one stroke as displayed page fractions and hands it over on pointer up', () => {
    const pen = view();
    const ui = render(pen);
    const layer = ui.root.findByProps({ 'data-testid': 'pen-layer' });
    act(() => layer.props.onPointerDown(pointer(61.2, 79.2)));
    act(() => layer.props.onPointerMove(pointer(122.4, 79.2)));
    act(() => layer.props.onPointerMove(pointer(122.5, 79.2)));
    expect(ui.root.findAllByType('polyline')).toHaveLength(1);
    act(() => layer.props.onPointerUp(pointer(183.6, 158.4)));
    expect(pen.onStroke).toHaveBeenCalledOnce();
    const [page, points, width, height] = vi.mocked(pen.onStroke).mock.calls[0];
    expect([page, width, height]).toEqual([1, 612, 792]);
    expect(points).toHaveLength(3);
    expect(points[0][0]).toBeCloseTo(0.1); expect(points[0][1]).toBeCloseTo(0.1);
    expect(points[2][0]).toBeCloseTo(0.3); expect(points[2][1]).toBeCloseTo(0.2);
    expect(ui.root.findAllByType('polyline')).toHaveLength(0);
  });

  it('uses coalesced pointer samples and clamps points that leave the page', () => {
    const pen = view();
    const ui = render(pen);
    const layer = ui.root.findByProps({ 'data-testid': 'pen-layer' });
    act(() => layer.props.onPointerDown(pointer(0, 0)));
    act(() => layer.props.onPointerMove(pointer(0, 0, { nativeEvent: { getCoalescedEvents: () => [{ clientX: bounds.left + 50, clientY: bounds.top }, { clientX: bounds.left + 900, clientY: bounds.top - 40 }] } })));
    act(() => layer.props.onPointerUp(pointer(900, -40)));
    expect(vi.mocked(pen.onStroke).mock.calls[0][1]).toEqual([[0, 0], [50 / 612, 0], [1, 0]]);
  });

  it('reads the page position again on every move, so scrolling mid-stroke does not skew the rest of it', () => {
    const pen = view();
    let current = { left: 10, top: 20, width: 612, height: 792 } as DOMRect;
    let ui!: ReactTestRenderer;
    act(() => { ui = create(<PenLayer page={1} pageWidth={612} pageHeight={792} view={pen} imageBounds={() => current} layoutKey="k" />); });
    const layer = ui.root.findByProps({ 'data-testid': 'pen-layer' });
    const at = (x: number, y: number) => ({ button: 0, pointerId: 4, clientX: x, clientY: y, preventDefault: vi.fn(), currentTarget: { setPointerCapture: vi.fn() }, nativeEvent: {} });
    act(() => layer.props.onPointerDown(at(10 + 61.2, 20 + 79.2)));
    current = { left: 10, top: -380, width: 612, height: 792 } as DOMRect;
    act(() => layer.props.onPointerMove(at(10 + 122.4, -380 + 158.4)));
    current = { left: 10, top: -780, width: 612, height: 792 } as DOMRect;
    act(() => layer.props.onPointerUp(at(10 + 183.6, -780 + 237.6)));
    const points = vi.mocked(pen.onStroke).mock.calls[0][1];
    expect(points.map(([x, y]) => [Number(x.toFixed(6)), Number(y.toFixed(6))])).toEqual([[0.1, 0.1], [0.2, 0.2], [0.3, 0.3]]);
  });

  it('does not draw while the pen is not active, and cancels a stroke on pointer cancel', () => {
    const idle = view({ active: false });
    const ui = render(idle);
    const layer = ui.root.findByProps({ 'data-testid': 'pen-layer' });
    act(() => layer.props.onPointerDown(pointer(10, 10)));
    act(() => layer.props.onPointerUp(pointer(20, 20)));
    expect(idle.onStroke).not.toHaveBeenCalled();
    const pen = view();
    const live = render(pen);
    const surface = live.root.findByProps({ 'data-testid': 'pen-layer' });
    act(() => surface.props.onPointerDown(pointer(10, 10)));
    act(() => surface.props.onPointerCancel());
    act(() => surface.props.onPointerUp(pointer(20, 20)));
    expect(pen.onStroke).not.toHaveBeenCalled();
  });

  it('shows the held strokes of this page only, in their own style', () => {
    const style = { color: [0, 0.5, 0] as [number, number, number], width: 3, opacity: 0.5 };
    const here = render(view({ pending: { page: 1, strokes: [[[0.1, 0.1], [0.2, 0.2]], [[0.5, 0.5]]], style } }));
    const group = here.root.findByType('g');
    expect(group.props).toMatchObject({ stroke: 'rgb(0 128 0)', strokeOpacity: 0.5, strokeWidth: 3, strokeLinecap: 'round' });
    expect(here.root.findAllByType('polyline').map(line => line.props.points)).toEqual(['61.2,79.2 122.4,158.4', '306,396 306,396']);
    const elsewhere = render(view({ pending: { page: 0, strokes: [[[0.1, 0.1]]], style } }));
    expect(elsewhere.root.findAllByType('polyline')).toHaveLength(0);
  });

  it('offers named targets for this page\'s drawings only while selecting and not drawing', () => {
    const others = { ...drawing, id: 'd2', page: 0 };
    expect(render(view({ active: true, selectable: true, drawings: [drawing] })).root.findAllByType('button')).toHaveLength(0);
    expect(render(view({ active: false, selectable: false, drawings: [drawing] })).root.findAllByType('button')).toHaveLength(0);
    const ui = render(view({ active: false, selectable: true, drawings: [drawing, others, { ...drawing, id: 'hidden', rect: null }] }));
    const targets = ui.root.findAllByType('button');
    expect(targets).toHaveLength(1);
    expect(targets[0].props['aria-label']).toBe('Edit drawing on page 2. Arrow keys move it.');
    expect(targets[0].props.style).toEqual({ left: '10%', top: '10%', width: '20%', height: '10%' });
  });

  it('selects on click, moves on drag without selecting, and nudges with arrow keys', () => {
    const pen = view({ active: false, selectable: true, drawings: [drawing] });
    const ui = render(pen);
    const target = () => ui.root.findByType('button');
    act(() => target().props.onClick());
    expect(pen.onSelect).toHaveBeenCalledWith(drawing);
    act(() => target().props.onPointerDown(pointer(100, 100)));
    act(() => target().props.onPointerMove(pointer(100 + 61.2, 100)));
    expect(target().props.style.left).toBe('20%');
    act(() => target().props.onPointerUp(pointer(100 + 61.2, 100 - 79.2 * 3)));
    act(() => target().props.onClick());
    expect(pen.onSelect).toHaveBeenCalledOnce();
    const [moved, dx, dy] = vi.mocked(pen.onMove).mock.calls[0];
    expect(moved).toBe(drawing); expect(dx).toBeCloseTo(0.1); expect(dy).toBeCloseTo(-0.1);
    const key = (value: string, shiftKey = false) => ({ key: value, shiftKey, preventDefault: vi.fn(), stopPropagation: vi.fn() });
    act(() => target().props.onKeyDown(key('ArrowRight')));
    act(() => target().props.onKeyDown(key('ArrowDown', true)));
    act(() => target().props.onKeyDown(key('a')));
    expect(vi.mocked(pen.onMove).mock.calls.slice(1)).toEqual([[drawing, 1 / 612, 0], [drawing, 0, 10 / 792]]);
  });

  it('drops a move drag, and reports no stroke, when drawings stop being selectable', () => {
    const onStroking = vi.fn();
    const pen = view({ active: false, selectable: true, drawings: [drawing], onStroking });
    const ui = render(pen);
    const target = ui.root.findByType('button');
    act(() => target.props.onPointerDown(pointer(100, 100)));
    act(() => target.props.onPointerMove(pointer(160, 100)));
    expect(onStroking).toHaveBeenLastCalledWith(true);
    act(() => { ui.update(<PenLayer page={1} pageWidth={612} pageHeight={792} view={{ ...pen, selectable: false }} imageBounds={imageBounds} layoutKey="k" />); });
    expect(onStroking).toHaveBeenLastCalledWith(false);
    expect(pen.onMove).not.toHaveBeenCalled();
  });
});
