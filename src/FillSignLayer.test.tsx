import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { expect, it, vi } from 'vitest';
import type { PlacedMark } from './bridge';
import FillSignLayer, { type FillSignView } from './FillSignLayer';
import { FILL_DEFAULT_STYLE } from './fillSignInput';

const mark = (extra: Partial<PlacedMark> = {}): PlacedMark => ({ id: 'a', page: 0, rect: { x: .1, y: .1, width: .2, height: .1 }, turned: 0, kind: 'text', text: 'Hello there', size: 12, colour: [0, 0, 0], ...extra });
const draft = { docId: 1, page: 0, corner: [.25, .5] as [number, number], tool: 'text' as const, text: 'Hi', error: '', refusals: 0 };
const view = (change: Partial<FillSignView> = {}): FillSignView => ({ active: true, style: FILL_DEFAULT_STYLE, draft: null, sending: false, pending: null, marks: [], selectable: true, onPlace: vi.fn(), onText: vi.fn(), onFinish: vi.fn(), onSelect: vi.fn(), onMove: vi.fn(), onDelete: vi.fn(), onDragging: vi.fn(), refocus: { current: null }, ...change });
const bounds = () => ({ left: 0, top: 0, width: 100, height: 200 }) as DOMRect;
const render = (fill: FillSignView, focus = vi.fn()) => { let ui!: ReactTestRenderer; act(() => { ui = create(<FillSignLayer page={0} pageWidth={600} pageHeight={800} scale={2} view={fill} imageBounds={bounds} layoutKey="1" />, { createNodeMock: () => ({ focus }) }); }); return ui; };
const layer = (ui: ReactTestRenderer) => ui.root.findByProps({ 'data-testid': 'fill-sign-layer' });
const pointer = (x: number, y: number) => ({ button: 0, pointerId: 1, clientX: x, clientY: y, preventDefault: vi.fn(), stopPropagation: vi.fn(), currentTarget: { setPointerCapture: vi.fn() } });
const key = (name: string, shiftKey = false) => ({ key: name, shiftKey, preventDefault: vi.fn(), stopPropagation: vi.fn() });
const click = (ui: ReactTestRenderer, x: number, y: number) => { const target = {}; act(() => layer(ui).props.onClick({ clientX: x, clientY: y, target, currentTarget: target })); };

it('places on a click of the page itself, not of something on it', () => {
  const fill = view(); const ui = render(fill);
  const press = pointer(10, 20); act(() => layer(ui).props.onPointerDown(press));
  expect(press.preventDefault).toHaveBeenCalled(); expect(fill.onPlace).not.toHaveBeenCalled();
  click(ui, 10, 20); expect(fill.onPlace).toHaveBeenCalledExactlyOnceWith(0, [.1, .1]);
  act(() => layer(ui).props.onClick({ clientX: 10, clientY: 20, target: {}, currentTarget: {} })); expect(fill.onPlace).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('shows typed text at the writer\u2019s size; Enter or Escape ends it, and a click elsewhere places nothing', () => {
  const fill = view({ draft, marks: [mark()] }); const ui = render(fill);
  const field = ui.root.findByProps({ 'aria-label': 'Text to add on page 1' });
  expect(field.props.style).toMatchObject({ left: '25%', top: '50%', maxWidth: '75%', fontSize: 24, color: '#000000' });
  expect(ui.root.findAllByType('button')).toHaveLength(0);
  act(() => field.props.onKeyDown(key('a'))); expect(fill.onFinish).not.toHaveBeenCalled();
  act(() => field.props.onKeyDown(key('Enter'))); act(() => field.props.onKeyDown(key('Escape'))); expect(fill.onFinish).toHaveBeenCalledTimes(2);
  act(() => field.props.onKeyDown({ ...key('Enter'), nativeEvent: { isComposing: true } })); expect(fill.onFinish).toHaveBeenCalledTimes(2);
  click(ui, 90, 190); expect(fill.onFinish).toHaveBeenCalledTimes(3); expect(fill.onPlace).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('names every mark differently and says what the keys do', () => {
  const ui = render(view({ marks: [mark(), mark({ id: 'b', kind: 'tick', text: undefined }), mark({ id: 'c', kind: 'tick', text: undefined }), mark({ id: 'd', kind: 'signatureDrawing', text: undefined }), mark({ id: 'g', kind: 'signaturePicture', text: undefined }), mark({ id: 'h' }), mark({ id: 'e', page: 1 }), mark({ id: 'f', rect: null })] }));
  expect(ui.root.findAllByType('button').map(button => button.props['aria-label'].split(',')[0])).toEqual(['Text: Hello there', 'Tick 1', 'Tick 2', 'Signature 1', 'Signature 2', 'Text: Hello there 2']);
  expect(ui.root.findAllByType('button')[0].props['aria-label']).toContain('Enter changes it, arrow keys move it, Delete removes it');
  act(() => ui.unmount());
});

it('drags, moves and deletes with the keyboard, and stops at the page edge', () => {
  const focus = vi.fn(); const fill = view({ marks: [mark()] }); const ui = render(fill, focus); const target = () => ui.root.findByType('button');
  act(() => target().props.onPointerDown(pointer(15, 25))); act(() => target().props.onPointerMove(pointer(25, 45)));
  expect(fill.onDragging).toHaveBeenLastCalledWith(true); expect(parseFloat(target().props.style.left)).toBeCloseTo(20);
  act(() => target().props.onPointerUp(pointer(25, 45)));
  expect(vi.mocked(fill.onMove).mock.calls[0]).toEqual([mark(), expect.closeTo(.1), expect.closeTo(.1)]); expect(fill.onDragging).toHaveBeenLastCalledWith(false); expect(focus).toHaveBeenCalledOnce();
  act(() => target().props.onClick()); expect(fill.onSelect).not.toHaveBeenCalled();
  act(() => target().props.onClick()); expect(fill.onSelect).toHaveBeenCalledOnce();
  act(() => target().props.onPointerDown(pointer(15, 25))); act(() => target().props.onPointerMove(pointer(25, 45))); act(() => target().props.onPointerUp(pointer(25, 45)));
  act(() => { target().props.onKeyDown(key('Enter')); target().props.onClick(); }); expect(fill.onSelect).toHaveBeenCalledTimes(2);
  act(() => target().props.onKeyDown(key('ArrowRight', true))); expect(fill.onMove).toHaveBeenLastCalledWith(mark(), expect.closeTo(10 / 600), 0); expect(fill.refocus!.current).toBe('a');
  act(() => target().props.onKeyDown(key('Delete'))); expect(fill.onDelete).toHaveBeenCalledExactlyOnceWith(mark());
  act(() => ui.unmount());
  const edge = view({ marks: [mark({ rect: { x: .8, y: 0, width: .2, height: .1 } })] }); const other = render(edge);
  act(() => other.root.findByType('button').props.onKeyDown(key('ArrowRight'))); act(() => other.root.findByType('button').props.onKeyDown(key('ArrowUp'))); expect(edge.onMove).not.toHaveBeenCalled();
  act(() => other.unmount());
});

it('focuses the mark that was added or moved, once it is listed', () => {
  const focus = vi.fn(); const refocus = { current: 'b' as string | null };
  const ui = render(view({ marks: [mark(), mark({ id: 'b', kind: 'dot' })], refocus }), focus);
  expect(focus).toHaveBeenCalledOnce(); expect(refocus.current).toBeNull();
  act(() => ui.unmount());
});

it('shows a mark the document does not have yet as pending, without a target', () => {
  const ui = render(view({ active: false, selectable: false, pending: { page: 0, rect: { x: 0, y: 0, width: .1, height: .1 } }, marks: [mark()] }));
  expect(ui.root.findAllByProps({ 'data-testid': 'fill-pending' })).toHaveLength(1); expect(ui.root.findAllByType('button')).toHaveLength(0);
  act(() => ui.unmount());
});
