import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createDrawing, deleteDrawing, moveDrawing, restyleDrawing, type DocumentAnnotations, type Drawing } from './bridge';
import { DrawingEditor, PenOptions, sameStyle, usePenTool, type PenTool } from './PenTool';
import { hexToColor } from './drawingInput';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ createDrawing: vi.fn(), deleteDrawing: vi.fn(), moveDrawing: vi.fn(), restyleDrawing: vi.fn() }));

const doc: DocumentInfo = { id: 3, name: 'drawn.pdf', path: 'C:/drawn.pdf', pages: [{ width: 612, height: 792 }, { width: 400, height: 200 }], revision: 5, dirty: true, can_undo: true, can_redo: false };
const drawing: Drawing = { id: 'd1', page: 1, rect: { x: 0.1, y: 0.2, width: 0.2, height: 0.1 }, color: [0, 0, 1], width: 2, opacity: 0.5 };
const annotations: DocumentAnnotations = { documentId: 3, revision: 5, status: 'supported', reason: null, annotations: [], drawings: [drawing], viewOnly: [], viewOnlyTruncated: 0 };

type Props = { active?: boolean; selecting?: boolean; busy?: boolean };
function harness(props: Props = {}) {
  const tool: { current: PenTool | null } = { current: null };
  const mutate = vi.fn(async (operation: (document: DocumentInfo, currentPage: number) => Promise<DocumentInfo>) => { await operation(doc, 1); });
  const report = vi.fn();
  const setActive = vi.fn();
  function Harness({ active = true, selecting = false, busy = false }: Props) {
    const pen = usePenTool({ doc, busy, annotations, active, setActive, otherToolActive: false, selecting, mutate, report });
    tool.current = pen;
    return <><PenOptions pen={pen} /><DrawingEditor pen={pen} pageSize={index => doc.pages[index] ?? null} /></>;
  }
  let ui!: ReactTestRenderer;
  act(() => { ui = create(<Harness {...props} />); });
  return { ui, tool, mutate, report, setActive, rerender: (next: Props) => act(() => ui.update(<Harness {...next} />)) };
}

type Listener = (event: object) => void;
let listeners: Map<string, Listener>;
// A field is a tag with an optional type: 'input' is a text input, 'control' the pen's width select, 'colour' its
// colour input. `matches` reads the comma list of simple selectors (tag, tag:not([type]), tag[type=x]) as a browser would.
const FIELDS = { input: { tag: 'input', type: 'text' }, control: { tag: 'select', type: null }, colour: { tag: 'input', type: 'color' } } as const;
class FakeElement {
  constructor(private surface: boolean, private field: keyof typeof FIELDS | 'editable' | null = null) {}
  get isContentEditable() { return this.field === 'editable'; }
  matches(selector: string) {
    if (this.field === null || this.field === 'editable') return false;
    const { tag, type } = FIELDS[this.field];
    return selector.split(',').map(part => part.trim()).some(part => part === tag || (part === `${tag}:not([type])` && type === null) || (type !== null && part === `${tag}[type=${type}]`));
  }
  closest(selector: string) { return selector === '[data-pen-surface]' && this.surface ? this : null; }
}
beforeEach(() => {
  vi.clearAllMocks(); listeners = new Map();
  vi.stubGlobal('Element', FakeElement);
  vi.stubGlobal('document', { addEventListener: (type: string, listener: Listener, capture: boolean) => { if (capture) listeners.set(type, listener); }, removeEventListener: (type: string, listener: Listener) => { if (listeners.get(type) === listener) listeners.delete(type); } });
  for (const command of [createDrawing, deleteDrawing, moveDrawing, restyleDrawing]) vi.mocked(command).mockResolvedValue(doc);
});
afterEach(() => vi.unstubAllGlobals());
const event = (extra: object) => ({ preventDefault: vi.fn(), stopPropagation: vi.fn(), ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, key: '', target: new FakeElement(false), ...extra });

describe('usePenTool', () => {
  it('holds strokes and, while it does, adds the drawing before any click outside the pages and swallows that click', async () => {
    const { tool } = harness();
    expect(listeners.size).toBe(0);
    act(() => tool.current!.view!.onStroke(0, [[0.1, 0.1], [0.2, 0.2]], 612, 792));
    expect(listeners.has('click')).toBe(true);
    const inside = event({ target: new FakeElement(true) });
    act(() => listeners.get('click')!(inside));
    expect(inside.stopPropagation).not.toHaveBeenCalled();
    expect(createDrawing).not.toHaveBeenCalled();
    const outside = event({});
    await act(async () => listeners.get('click')!(outside));
    expect(outside.preventDefault).toHaveBeenCalled();
    expect(outside.stopPropagation).toHaveBeenCalled();
    expect(createDrawing).toHaveBeenCalledExactlyOnceWith(3, 5, 0, [[[0.1, 0.1], [0.2, 0.2]]], { color: [1, 0, 0], width: 1, opacity: 1 }, 1);
    expect(listeners.size).toBe(0);
  });

  it('takes back the last held stroke with Ctrl+Z and adds the drawing with Escape or another shortcut', async () => {
    const { tool } = harness();
    act(() => tool.current!.view!.onStroke(1, [[0.1, 0.1], [0.2, 0.2]], 400, 200));
    act(() => tool.current!.view!.onStroke(1, [[0.3, 0.3], [0.4, 0.4]], 400, 200));
    const undo = event({ key: 'z', ctrlKey: true });
    act(() => listeners.get('keydown')!(undo));
    expect(undo.stopPropagation).toHaveBeenCalled();
    expect(tool.current!.pending).toMatchObject({ strokes: 1 });
    const save = event({ key: 's', ctrlKey: true });
    await act(async () => listeners.get('keydown')!(save));
    expect(save.stopPropagation).toHaveBeenCalled();
    expect(createDrawing).toHaveBeenCalledExactlyOnceWith(3, 5, 1, [[[0.1, 0.1], [0.2, 0.2]]], expect.anything(), 1);
    act(() => tool.current!.view!.onStroke(1, [[0.5, 0.5]], 400, 200));
    const plain = event({ key: 'PageDown' });
    act(() => listeners.get('keydown')!(plain));
    expect(plain.stopPropagation).not.toHaveBeenCalled();
    await act(async () => listeners.get('keydown')!(event({ key: 'Escape' })));
    expect(createDrawing).toHaveBeenCalledTimes(2);
    act(() => tool.current!.view!.onStroke(1, [[0.5, 0.5]], 400, 200));
    act(() => listeners.get('keydown')!(event({ key: 'z', ctrlKey: true })));
    expect(tool.current!.pending).toBeNull();
    expect(createDrawing).toHaveBeenCalledTimes(2);
  });

  it('ignores a modifier key pressed on its own, so a real Ctrl+Z (Control, then z) takes back one held stroke', async () => {
    const { tool } = harness();
    act(() => tool.current!.view!.onStroke(1, [[0.1, 0.1], [0.2, 0.2]], 400, 200));
    act(() => tool.current!.view!.onStroke(1, [[0.3, 0.3], [0.4, 0.4]], 400, 200));
    for (const modifier of ['Control', 'Meta', 'Alt', 'Shift', 'AltGraph']) {
      const down = event({ key: modifier, ctrlKey: modifier === 'Control' || modifier === 'AltGraph', metaKey: modifier === 'Meta', altKey: modifier === 'Alt' || modifier === 'AltGraph', shiftKey: modifier === 'Shift' });
      await act(async () => listeners.get('keydown')!(down));
      expect(down.preventDefault).not.toHaveBeenCalled();
      expect(down.stopPropagation).not.toHaveBeenCalled();
    }
    expect(tool.current!.pending).toMatchObject({ strokes: 2 });
    const undo = event({ key: 'z', ctrlKey: true });
    await act(async () => listeners.get('keydown')!(undo));
    expect(undo.stopPropagation).toHaveBeenCalled();
    expect(tool.current!.pending).toMatchObject({ strokes: 1 });
    expect(createDrawing).not.toHaveBeenCalled();
  });

  it('leaves text-editing shortcuts in an editable field to that field and keeps the strokes held', async () => {
    const { tool } = harness();
    act(() => tool.current!.view!.onStroke(1, [[0.1, 0.1], [0.2, 0.2]], 400, 200));
    for (const field of ['input', 'editable'] as const) {
      for (const letter of ['z', 'y', 'a', 'c', 'v', 'x']) {
        const typed = event({ key: letter, ctrlKey: true, target: new FakeElement(false, field) });
        await act(async () => listeners.get('keydown')!(typed));
        expect(typed.preventDefault).not.toHaveBeenCalled();
        expect(typed.stopPropagation).not.toHaveBeenCalled();
      }
    }
    expect(tool.current!.pending).toMatchObject({ strokes: 1 });
    expect(createDrawing).not.toHaveBeenCalled();
    const find = event({ key: 'f', ctrlKey: true, target: new FakeElement(false, 'input') });
    await act(async () => listeners.get('keydown')!(find));
    expect(find.stopPropagation).toHaveBeenCalled();
    expect(createDrawing).toHaveBeenCalledOnce();
  });

  it('leaves a printable AltGr character in a text field to that field, and adds the drawing for one typed anywhere else', async () => {
    const { tool } = harness();
    act(() => tool.current!.view!.onStroke(1, [[0.1, 0.1], [0.2, 0.2]], 400, 200));
    for (const field of ['input', 'editable'] as const) {
      for (const typed of [event({ key: '@', ctrlKey: true, altKey: true, target: new FakeElement(false, field) }), event({ key: '{', getModifierState: (name: string) => name === 'AltGraph', target: new FakeElement(false, field) }), event({ key: 'Dead', ctrlKey: true, altKey: true, target: new FakeElement(false, field) })]) {
        await act(async () => listeners.get('keydown')!(typed));
        expect(typed.preventDefault).not.toHaveBeenCalled();
        expect(typed.stopPropagation).not.toHaveBeenCalled();
      }
    }
    expect(tool.current!.pending).toMatchObject({ strokes: 1 });
    expect(createDrawing).not.toHaveBeenCalled();
    const outside = event({ key: '@', ctrlKey: true, altKey: true });
    await act(async () => listeners.get('keydown')!(outside));
    expect(outside.stopPropagation).toHaveBeenCalled();
    expect(createDrawing).toHaveBeenCalledOnce();
  });

  it("takes back a held stroke with Ctrl+Z while focus is on the pen's own width select or colour input", async () => {
    const { tool } = harness();
    act(() => tool.current!.view!.onStroke(1, [[0.1, 0.1], [0.2, 0.2]], 400, 200));
    act(() => tool.current!.view!.onStroke(1, [[0.3, 0.3], [0.4, 0.4]], 400, 200));
    for (const [field, left] of [['control', 1], ['colour', 0]] as const) {
      const undo = event({ key: 'z', ctrlKey: true, target: new FakeElement(false, field) });
      await act(async () => listeners.get('keydown')!(undo));
      expect(undo.stopPropagation).toHaveBeenCalled();
      expect(tool.current!.pending?.strokes ?? 0).toBe(left);
    }
    expect(createDrawing).not.toHaveBeenCalled();
  });

  it('treats a style read back through f32 as the same style', () => {
    const picked = { color: hexToColor('#0060ff')!, width: 1, opacity: 0.75 };
    const listed = { color: picked.color.map(value => Math.fround(value)) as [number, number, number], width: Math.fround(1), opacity: Math.fround(0.75) };
    expect(listed.color).not.toEqual(picked.color);
    expect(sameStyle(picked, listed)).toBe(true);
    expect(sameStyle(picked, { ...listed, color: hexToColor('#0061ff')! })).toBe(false);
    expect(sameStyle(picked, { ...listed, width: 1.5 })).toBe(false);
  });

  it('waits until the app is not busy to add a group held when the pen is left', async () => {
    const { tool, rerender } = harness();
    act(() => tool.current!.view!.onStroke(0, [[0.1, 0.1]], 612, 792));
    rerender({ active: false, busy: true });
    expect(createDrawing).not.toHaveBeenCalled();
    await act(async () => rerender({ active: false, busy: false }));
    expect(createDrawing).toHaveBeenCalledOnce();
  });

  it('refuses to add held strokes to a different document', async () => {
    const { tool, report } = harness();
    act(() => tool.current!.view!.onStroke(0, [[0.1, 0.1]], 612, 792));
    act(() => { (tool.current!.view!.pending as { docId?: number }).docId = 99; });
    await act(async () => tool.current!.flush());
    expect(createDrawing).not.toHaveBeenCalled();
    expect(report).toHaveBeenCalledWith('The unfinished drawing was not added because the document changed.');
  });

  it('labels every pen control for assistive technology', () => {
    const { ui } = harness();
    const toolbar = ui.root.findByProps({ role: 'toolbar' });
    expect(toolbar.props['aria-label']).toBe('Pen options');
    const buttons = toolbar.findAllByType('button');
    expect(buttons.map(button => button.props['aria-label'] ?? button.children.join(''))).toEqual(['Red', 'Orange', 'Yellow', 'Green', 'Blue', 'Purple', 'Black', 'White', 'Finish drawing']);
    expect(toolbar.findAllByType('select').map(select => select.props['aria-label'])).toEqual(['Pen width', 'Pen opacity']);
    expect(toolbar.findByType('input').props['aria-label']).toBe('Custom pen colour');
    expect(toolbar.findByType('legend').children.join('')).toBe('Pen colour');
  });
});

describe('drawing selection', () => {
  it('offers on-page targets for the app\'s own drawings only while selecting, and moves them by drag or arrow keys', () => {
    const { tool, rerender, mutate } = harness({ active: false, selecting: false });
    expect(tool.current!.view!.selectable).toBe(false);
    rerender({ active: false, selecting: true });
    const view = tool.current!.view!;
    expect(view.selectable).toBe(true);
    expect(view.drawings).toEqual([drawing]);
    act(() => view.onMove(drawing, 0.05, -0.02));
    expect(mutate).toHaveBeenCalledOnce();
    expect(moveDrawing).toHaveBeenCalledWith(3, 5, 'd1', 0.05, -0.02, 1);
  });

  it('restyles, moves and deletes the selected drawing and shows the native refusal text', async () => {
    const { ui, tool } = harness({ active: false, selecting: true });
    act(() => tool.current!.select(drawing));
    expect(ui.root.findByType('h2').children.join('')).toBe('Drawing on page 2');
    expect(ui.root.findByProps({ 'aria-label': 'Drawing width' }).props.value).toBe('2');
    expect(ui.root.findByProps({ 'aria-label': 'Drawing opacity' }).props.value).toBe('0.5');
    expect(ui.root.findByProps({ 'aria-label': 'Custom drawing colour' }).props.value).toBe('#0000ff');
    const apply = () => ui.root.findAllByType('button').find(button => button.children.join('') === 'Apply style')!;
    expect(apply().props.disabled).toBe(true);
    act(() => ui.root.findByProps({ 'aria-label': 'Drawing opacity' }).props.onChange({ target: { value: '1' } }));
    expect(apply().props.disabled).toBe(false);
    await act(async () => ui.root.findAllByType('button').find(button => button.children.join('') === 'Move right')!.props.onClick());
    expect(moveDrawing).toHaveBeenCalledWith(3, 5, 'd1', 5 / 400, 0, 1);
    await act(async () => ui.root.findAllByType('button').find(button => button.children.join('') === 'Move up')!.props.onClick());
    expect(moveDrawing).toHaveBeenLastCalledWith(3, 5, 'd1', 0, -5 / 200, 1);
    vi.mocked(restyleDrawing).mockRejectedValueOnce('The drawing width is out of range.');
    await act(async () => apply().props.onClick());
    expect(ui.root.findByProps({ role: 'alert' }).children.join('')).toBe('The drawing width is out of range.');
    expect(restyleDrawing).toHaveBeenCalledWith(3, 5, 'd1', { color: [0, 0, 1], width: 2, opacity: 1 }, 1);
    await act(async () => apply().props.onClick());
    expect(ui.root.findAllByType('dialog')).toHaveLength(0);
    act(() => tool.current!.select(drawing));
    await act(async () => ui.root.findAllByType('button').find(button => button.children.join('') === 'Delete drawing')!.props.onClick());
    expect(deleteDrawing).toHaveBeenCalledWith(3, 5, 'd1', 1);
    expect(ui.root.findAllByType('dialog')).toHaveLength(0);
  });

  it('keeps a drawing hidden by the crop editable from the list', () => {
    const { ui, tool } = harness({ active: false });
    act(() => tool.current!.select({ ...drawing, id: 'gone', rect: null }));
    expect(JSON.stringify(ui.toJSON())).toContain('outside the visible page area');
    expect(ui.root.findAllByType('button').find(button => button.children.join('') === 'Delete drawing')!.props.disabled).toBe(false);
  });
});
