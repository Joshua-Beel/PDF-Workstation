import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { expect, it, vi } from 'vitest';
import type { AppTextBox } from './bridge';
import TextBoxLayer, { type TextBoxView } from './TextBoxLayer';
import { TEXT_BOX_DEFAULT_STYLE } from './textBoxInput';

const offer = { allowed: true, reason: null };
const rect = { x: .1, y: .1, width: .2, height: .2 };
const mine: AppTextBox = { id: 'mine', page: 0, rect, text: 'Hello', font: 'Helvetica', size: 12, textColour: [0, 0, 0], fill: [], opacity: 1, align: 'left', rotation: 0, overflow: false };
const draft = { docId: 1, page: 0, rect, text: 'Hi', error: '', refusals: 0 };
const view = (change: Partial<TextBoxView> = {}): TextBoxView => ({ active: true, style: TEXT_BOX_DEFAULT_STYLE, draft: null, sending: false, boxes: [], others: [], selectable: true, onPlace: vi.fn(), onText: vi.fn(), onFinish: vi.fn(), onSelect: vi.fn(), onMove: vi.fn(), onDragging: vi.fn(), ...change });
const bounds = () => ({ left: 0, top: 0, width: 100, height: 200 }) as DOMRect;
const render = (texts: TextBoxView) => { let ui!: ReactTestRenderer; act(() => { ui = create(<TextBoxLayer page={0} pageWidth={612} pageHeight={792} scale={1.5} view={texts} imageBounds={bounds} layoutKey="1" />); }); return ui; };
const pointer = (x: number, y: number) => ({ button: 0, pointerId: 1, clientX: x, clientY: y, preventDefault: vi.fn(), stopPropagation: vi.fn(), currentTarget: { setPointerCapture: vi.fn() } });
const layer = (ui: ReactTestRenderer) => ui.root.findByProps({ 'data-testid': 'text-box-layer' });

it('places a box by dragging or by a click', () => {
  const texts = view();
  const ui = render(texts);
  act(() => layer(ui).props.onPointerDown(pointer(10, 20)));
  expect(texts.onDragging).toHaveBeenLastCalledWith(true);
  act(() => layer(ui).props.onPointerMove(pointer(60, 120)));
  act(() => layer(ui).props.onPointerUp(pointer(60, 120)));
  expect(texts.onPlace).toHaveBeenLastCalledWith(0, { x: .1, y: .1, width: .5, height: .5 });
  expect(texts.onDragging).toHaveBeenLastCalledWith(false);
  act(() => layer(ui).props.onPointerDown(pointer(10, 20)));
  act(() => layer(ui).props.onPointerUp(pointer(10, 20)));
  expect(texts.onPlace).toHaveBeenCalledTimes(2);
  act(() => ui.unmount());
});

it('shows the text being typed at the writer\u2019s size, and a press outside it ends it without placing another', () => {
  const texts = view({ draft, boxes: [mine] });
  const ui = render(texts);
  const field = ui.root.findByProps({ 'aria-label': 'Text of the new text box on page 1' });
  expect(field.props.value).toBe('Hi');
  expect(field.props.style).toMatchObject({ fontSize: 18, lineHeight: 1.2, padding: 3, color: '#000000' });
  expect(ui.root.findAllByType('button')).toHaveLength(0);
  act(() => layer(ui).props.onPointerDown(pointer(90, 190)));
  act(() => layer(ui).props.onPointerUp(pointer(90, 190)));
  expect(texts.onFinish).toHaveBeenCalledOnce();
  expect(texts.onPlace).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('marks a refused text as invalid, and holds it still while it is sent', () => {
  const ui = render(view({ draft: { ...draft, error: 'Refused.', refusals: 1 }, sending: true }));
  const field = ui.root.findByType('textarea');
  expect(field.props['aria-invalid']).toBe(true);
  expect(field.props.readOnly).toBe(true);
  act(() => ui.unmount());
});

it('takes presses only on the outline with Comment on, so a note or highlight on the box stays in reach', async () => {
  const fsModule = 'node:fs';
  const { readFileSync } = await import(/* @vite-ignore */ fsModule);
  const texts = view({ active: false, boxes: [mine] });
  const ui = render(texts);
  const target = ui.root.findByType('button');
  expect(target.props.className).toContain('shapeTarget');
  expect(target.props.className).not.toContain('textTarget');
  const outline = target.findByProps({ 'data-hit': '' });
  expect(outline.props.className).toMatch(/hit/);
  const css = readFileSync(new URL('./PenTool.module.css', import.meta.url), 'utf8') as string;
  expect(css).toMatch(/\.shapeTarget\{pointer-events:none\}/);
  expect(css).toMatch(/\.hit\{fill:none;[^}]*pointer-events:stroke/);
  const pressed = { setPointerCapture: vi.fn() };
  const press = { ...pointer(10, 10), target: pressed };
  act(() => target.props.onPointerDown(press));
  expect(pressed.setPointerCapture).toHaveBeenCalledOnce();
  expect(press.currentTarget.setPointerCapture).not.toHaveBeenCalled();
  act(() => target.props.onPointerUp(press));
  act(() => target.props.onClick());
  expect(texts.onSelect).toHaveBeenCalledOnce();
  act(() => ui.update(<TextBoxLayer page={0} pageWidth={612} pageHeight={792} scale={1.5} view={{ ...texts, active: true }} imageBounds={bounds} layoutKey="1" />));
  expect(ui.root.findByType('button').props.className).toContain('textTarget');
  expect(ui.root.findAllByProps({ 'data-hit': '' })).toHaveLength(0);
  act(() => ui.unmount());
});

it('offers targets that move by drag or arrow keys, and only selects a box that cannot move', () => {
  const locked = { allowed: false, reason: { code: 'locked', text: 'Locked.' } };
  const other = { key: 'other-text:8.0', page: 0, object: { number: 8, generation: 0 }, rect, move: locked, edit: offer, textColour: offer, unseen: false };
  const texts = view({ boxes: [mine], others: [other, { ...other, key: 'other-text:9.0', unseen: true }, { ...other, key: 'other-text:10.0', edit: locked, textColour: locked }] });
  const ui = render(texts);
  expect(ui.root.findAllByType('button')).toHaveLength(2);
  const movable = ui.root.findByProps({ 'aria-label': 'Edit text box on page 1: Hello. Arrow keys move it.' });
  act(() => movable.props.onPointerDown(pointer(10, 10)));
  act(() => movable.props.onPointerMove(pointer(20, 30)));
  act(() => movable.props.onPointerUp(pointer(20, 30)));
  act(() => movable.props.onClick());
  expect(texts.onMove).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ key: 'text:mine' }), expect.closeTo(.1), expect.closeTo(.1));
  expect(texts.onSelect).not.toHaveBeenCalled();
  act(() => movable.props.onKeyDown({ key: 'ArrowRight', shiftKey: true, preventDefault: vi.fn(), stopPropagation: vi.fn() }));
  expect(texts.onMove).toHaveBeenLastCalledWith(expect.anything(), expect.closeTo(10 / 612), 0);
  const fixed = ui.root.findByProps({ 'aria-label': 'Edit text box on page 1.' });
  act(() => fixed.props.onKeyDown({ key: 'ArrowRight', preventDefault: vi.fn(), stopPropagation: vi.fn() }));
  act(() => fixed.props.onClick());
  expect(texts.onMove).toHaveBeenCalledTimes(2);
  expect(texts.onSelect).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ key: 'other-text:8.0' }));
  act(() => ui.unmount());
});
