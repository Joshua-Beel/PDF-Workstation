import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import Organizer from './Organizer';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ renderPage: vi.fn() }));

const COLUMNS = 3, WIDTH = 200, ROW = 300, VIEW = 600;
const pages = (count: number) => Array.from({ length: count }, () => ({ width: 612, height: 792 }));
const base: DocumentInfo = { id: 1, name: 'test.pdf', path: 'test.pdf', pages: pages(6), revision: 0, dirty: false, can_undo: false, can_redo: false };
let frames: Map<number, (time: number) => void>, nextFrame: number, keys: Set<(event: any) => void>, now: number;

beforeEach(() => {
  frames = new Map(); nextFrame = 1; keys = new Set(); now = 1000;
  vi.stubGlobal('IntersectionObserver', class { observe() {} disconnect() {} });
  vi.stubGlobal('requestAnimationFrame', (run: (time: number) => void) => { frames.set(nextFrame, run); return nextFrame++; });
  vi.stubGlobal('cancelAnimationFrame', (id: number) => { frames.delete(id); });
  vi.stubGlobal('performance', { now: () => now });
  vi.stubGlobal('window', { addEventListener: (_: string, listener: any) => keys.add(listener), removeEventListener: (_: string, listener: any) => keys.delete(listener) });
});
afterEach(() => vi.unstubAllGlobals());

function mount(overrides: Record<string, unknown> = {}, count = 6) {
  const box = { scrollTop: 0, scrollLeft: 0, captured: null as number | null, focused: [] as number[] };
  const element = {
    get scrollTop() { return box.scrollTop; }, set scrollTop(value: number) { box.scrollTop = Math.max(0, Math.min(value, Math.ceil(count / COLUMNS) * ROW - VIEW)); }, scrollLeft: 0,
    contains: () => false,
    getBoundingClientRect: () => ({ left: 0, top: 0, right: COLUMNS * WIDTH, bottom: VIEW }),
    children: new Proxy([], { get: (_, key) => { const index = Number(key), left = (index % COLUMNS) * WIDTH, top = Math.floor(index / COLUMNS) * ROW - box.scrollTop; return { focus: () => { box.focused.push(index); }, getBoundingClientRect: () => ({ left, top, right: left + 180, bottom: top + 250, height: 250 }) }; } }),
    setPointerCapture: (id: number) => { box.captured = id; }, hasPointerCapture: (id: number) => box.captured === id, releasePointerCapture: () => { box.captured = null; }
  };
  const props = { document: { ...base, pages: pages(count) } as DocumentInfo, busy: false, edit: vi.fn().mockResolvedValue(true), save: vi.fn(), split: vi.fn(), crop: vi.fn(), close: vi.fn(), ...overrides };
  let ui!: ReactTestRenderer;
  act(() => { ui = create(<Organizer {...props} />, { createNodeMock: node => (node.props as any).onPointerDown ? element : null }); });
  const grid = () => ui.root.find(node => node.type === 'div' && !!node.props.onPointerDown);
  const event = (x: number, y: number, extra: object = {}) => ({ button: 0, buttons: 1, pointerId: 4, pointerType: 'mouse', clientX: x, clientY: y, currentTarget: element, ...extra });
  const at = (page: number, side: 'left' | 'right' = 'left') => [((page - 1) % COLUMNS) * WIDTH + (side === 'left' ? 20 : 160), Math.floor((page - 1) / COLUMNS) * ROW - box.scrollTop + 100] as const;
  return {
    ui, props, box, at,
    card: (page: number) => ui.root.findByProps({ 'aria-label': `Select page ${page}` }),
    selected: () => ui.root.findAll(node => node.type === 'button' && node.props['aria-pressed'] === true).map(node => node.props['data-page-index'] + 1),
    status: () => ui.root.findByProps({ role: 'status' }).findByType('span').children.join(''),
    statusKey: () => (ui.root.findByProps({ role: 'status' }).findByType('span') as any)._fiber.key,
    scroll: () => act(() => grid().props.onScroll()),
    marks: () => ui.root.findAllByProps({ 'data-testid': 'drop-mark' }),
    update: (next: object) => act(() => ui.update(<Organizer {...props} {...next} />)),
    press: (page: number, extra: object = {}) => act(() => grid().props.onPointerDown(event(...at(page), { target: { closest: () => ({ getAttribute: () => String(page - 1) }) }, ...extra }))),
    move: (x: number, y: number, extra: object = {}) => act(() => grid().props.onPointerMove(event(x, y, extra))),
    drop: (x: number, y: number) => act(async () => { grid().props.onPointerUp(event(x, y, { buttons: 0 })); }),
    interrupt: () => act(() => grid().props.onPointerCancel()),
    loseCapture: () => act(() => grid().props.onLostPointerCapture()),
    click: (detail: number) => { const click = { detail, preventDefault: vi.fn(), stopPropagation: vi.fn() }; act(() => grid().props.onClickCapture(click)); return click.stopPropagation.mock.calls.length > 0; },
    frame: (time: number) => act(() => { now = time; const run = [...frames.values()]; frames.clear(); run.forEach(callback => callback(time)); })
  };
}
const escape = () => { const event = { key: 'Escape', preventDefault: vi.fn(), stopImmediatePropagation: vi.fn() }; act(() => [...keys].forEach(listener => listener(event))); return event; };
const pick = (view: ReturnType<typeof mount>, list: number[]) => list.forEach((page, index) => act(() => view.card(page).props.onClick({ shiftKey: false, ctrlKey: index > 0, metaKey: false })));

it('drags one page forwards with a marker, then selects and announces its new position', async () => {
  const view = mount();
  view.press(2); view.move(...view.at(5, 'right'));
  expect(view.marks()).toHaveLength(1);
  expect(view.marks()[0].props.style).toEqual({ left: WIDTH * 2 - 11, top: ROW, height: 250 });
  expect(view.status()).toBe('Moving 1 page. Press Escape to cancel.');
  expect(view.box.captured).toBe(4);
  await view.drop(...view.at(5, 'right'));
  expect(view.props.edit.mock.calls).toEqual([[{ kind: 'move', from: 1, to: 4 }]]);
  expect(view.selected()).toEqual([5]); expect(view.marks()).toHaveLength(0); expect(view.box.captured).toBeNull();
  expect(view.status()).toBe('Moved page 2 to position 5.');
  expect(frames.size).toBe(0); expect(keys.size).toBe(0);
  act(() => view.ui.unmount());
});

it('drags one page backwards, to the front', async () => {
  const view = mount();
  view.press(6); view.move(...view.at(1)); await view.drop(...view.at(1));
  expect(view.props.edit.mock.calls).toEqual([[{ kind: 'move', from: 5, to: 0 }]]);
  expect(view.selected()).toEqual([1]);
  act(() => view.ui.unmount());
});

it('moves a non-contiguous selection with one edit and keeps it selected', async () => {
  const view = mount();
  pick(view, [1, 3, 6]);
  view.press(3); view.move(...view.at(5));
  expect(view.marks()[0].findByType('span').children.join('')).toBe('3 pages');
  await view.drop(...view.at(5));
  expect(view.props.edit.mock.calls).toEqual([[{ kind: 'move_pages', pages: [0, 2, 5], before: 4 }]]);
  expect(view.selected()).toEqual([3, 4, 5]);
  expect(view.ui.root.findByProps({ 'aria-label': 'Page selection range' }).props.value).toBe('3-5');
  expect(view.status()).toBe('Moved 3 pages to positions 3 to 5.');
  act(() => view.ui.unmount());
});

it('drags only the grabbed page when it is outside the selection, and keeps the selection if the edit fails', async () => {
  const view = mount({ edit: vi.fn().mockResolvedValue(false) });
  pick(view, [1, 2]);
  view.press(5); view.move(...view.at(1)); await view.drop(...view.at(1));
  expect(view.props.edit.mock.calls).toEqual([[{ kind: 'move', from: 4, to: 0 }]]);
  expect(view.selected()).toEqual([1, 2]); expect(view.status()).toBe('The move reported a problem. Check the message in the window.');
  act(() => view.ui.unmount());
});

it('makes no edit for a drop that keeps the order, or for a press that never travels', async () => {
  const view = mount();
  pick(view, [2, 3]);
  for (const place of [view.at(2), view.at(3), view.at(4)]) { view.press(2); view.move(300, 500); view.move(...place); await view.drop(...place); }
  expect(view.status()).toBe('The page order did not change.');
  view.press(1); view.move(22, 101); expect(view.marks()).toHaveLength(0); await view.drop(22, 101);
  expect(view.click(1)).toBe(false);
  expect(view.props.edit).not.toHaveBeenCalled(); expect(view.selected()).toEqual([2, 3]);
  act(() => view.ui.unmount());
});

it('cancels on Escape before the app sees the key, on pointer cancel, and on a lost button release', async () => {
  const view = mount();
  view.press(1); view.move(...view.at(6));
  const key = escape();
  expect(key.stopImmediatePropagation).toHaveBeenCalledOnce();
  expect(view.marks()).toHaveLength(0); expect(view.status()).toBe('Move canceled.');
  await view.drop(...view.at(6));
  expect(view.click(1)).toBe(true); expect(view.click(1)).toBe(false);
  view.press(1); view.move(...view.at(6)); view.interrupt(); await view.drop(...view.at(6));
  view.press(1); view.move(...view.at(6)); view.move(...view.at(6), { buttons: 0 }); await view.drop(...view.at(6));
  expect(view.props.edit).not.toHaveBeenCalled(); expect(view.selected()).toEqual([1]); expect(keys.size).toBe(0); expect(frames.size).toBe(0);
  act(() => view.ui.unmount());
});

it('never swallows a keyboard click after a drag', async () => {
  const view = mount();
  view.press(1); view.move(...view.at(6)); escape();
  expect(view.click(0)).toBe(false);
  act(() => view.ui.unmount());
});

it('scrolls near the edges of a long document and drops where the pages scrolled to', async () => {
  const view = mount({}, 6000);
  view.press(1); view.move(20, VIEW - 5);
  let time = now;
  for (let step = 0; step < 200; step++) view.frame(time += 50);
  const reached = view.box.scrollTop;
  expect(reached).toBeGreaterThan(20_000);
  const row = Math.floor((reached + VIEW - 5) / ROW);
  await view.drop(20, VIEW - 5);
  expect(view.props.edit.mock.calls).toEqual([[{ kind: 'move', from: 0, to: row * COLUMNS - 1 }]]);
  view.press(Math.floor(reached / ROW) * COLUMNS + 4); view.move(20, 5);
  for (let step = 0; step < 5; step++) view.frame(time += 50);
  expect(view.box.scrollTop).toBeLessThan(reached);
  view.move(20, 300); const still = view.box.scrollTop; view.frame(time += 50); expect(view.box.scrollTop).toBe(still);
  escape(); expect(frames.size).toBe(0);
  act(() => view.ui.unmount());
});

it('drops nothing after the revision, document, busy state or page-label state changes mid-drag', async () => {
  for (const change of [{ document: { ...base, revision: 1 } }, { document: { ...base, id: 2 } }, { busy: true }, { labelEditsPending: true }]) {
    const view = mount();
    view.press(1); view.move(...view.at(6)); view.update(change);
    expect(view.marks()).toHaveLength(0); expect(view.status()).toBe('Move canceled because the document changed.');
    await view.drop(...view.at(6));
    expect(view.props.edit).not.toHaveBeenCalled(); expect(frames.size).toBe(0);
    act(() => view.ui.unmount());
  }
});

it('ignores touch, other buttons, modifier clicks and a second pointer', async () => {
  const view = mount();
  for (const extra of [{ pointerType: 'touch' }, { button: 2 }, { ctrlKey: true }, { shiftKey: true }]) { view.press(1, extra); view.move(...view.at(6)); await view.drop(...view.at(6)); }
  view.press(1); view.move(...view.at(6), { pointerId: 9 }); expect(view.marks()).toHaveLength(0);
  expect(view.props.edit).not.toHaveBeenCalled();
  act(() => view.ui.unmount());
});

it('explains why pages cannot be dragged while page-label edits are pending', () => {
  const view = mount({ labelEditsPending: true });
  view.press(1); view.move(...view.at(6));
  expect(view.marks()).toHaveLength(0);
  expect(view.ui.root.findByProps({ role: 'alert' }).children.join('')).toContain('page-label edits are pending');
  act(() => view.ui.unmount());
});

it('undoes and redoes a drop as one step, and stops cleanly when unmounted mid-drag', async () => {
  const view = mount();
  pick(view, [1, 2]);
  view.press(1); view.move(...view.at(6, 'right')); await view.drop(...view.at(6, 'right'));
  view.update({ document: { ...base, revision: 1, dirty: true, can_undo: true } });
  await act(async () => view.ui.root.findByProps({ 'aria-label': 'Undo page edit' }).props.onClick());
  view.update({ document: { ...base, revision: 2, can_redo: true } });
  await act(async () => view.ui.root.findByProps({ 'aria-label': 'Redo page edit' }).props.onClick());
  expect(view.props.edit.mock.calls.map(([action]: any) => action)).toEqual([{ kind: 'move_pages', pages: [0, 1], before: 6 }, { kind: 'undo' }, { kind: 'redo' }]);
  view.press(3); view.move(...view.at(6)); act(() => view.ui.unmount());
  expect(frames.size).toBe(0); expect(keys.size).toBe(0);
});

it('announces moves made with the buttons', async () => {
  const view = mount();
  await act(async () => view.ui.root.findByProps({ 'aria-label': 'Move selected page later' }).props.onClick());
  expect(view.props.edit).toHaveBeenCalledWith({ kind: 'move', from: 0, to: 1 });
  expect(view.selected()).toEqual([2]); expect(view.status()).toBe('Moved page 1 to position 2.');
  act(() => view.ui.unmount());
});

const destination = (view: ReturnType<typeof mount>) => view.ui.root.findByProps({ 'aria-label': 'Destination page position' });
const moveToPage = async (view: ReturnType<typeof mount>, value: string) => { act(() => destination(view).props.onChange({ target: { value } })); await act(async () => destination(view).props.onKeyDown({ key: 'Enter', preventDefault: vi.fn() })); };

it('moves a multi-page selection from the keyboard, landing its first page at the typed position', async () => {
  for (const [value, before, selected] of [['1', 1, [1, 2, 3]], ['2', 3, [2, 3, 4]], ['4', 6, [4, 5, 6]]] as const) {
    const view = mount(); pick(view, [1, 3, 6]);
    expect(destination(view).props.placeholder).toBe('1-4');
    await moveToPage(view, value);
    expect(view.props.edit.mock.calls).toEqual([[{ kind: 'move_pages', pages: [0, 2, 5], before }]]);
    expect(view.selected()).toEqual(selected);
    expect(view.status()).toBe(`Moved 3 pages to positions ${selected[0]} to ${selected[2]}.`);
    act(() => view.ui.unmount());
  }
});

it('puts the first selected page at the typed position, for every position, also moving forward past itself', async () => {
  for (const chosen of [[1, 2], [1, 3, 6]]) for (let position = 1; position <= 8 - chosen.length; position++) {
    const view = mount({}, 7); pick(view, chosen);
    await moveToPage(view, String(position));
    const pages = chosen.map(page => page - 1), call = view.props.edit.mock.calls[0]?.[0];
    const order = [0, 1, 2, 3, 4, 5, 6];
    if (call) {
      const rest = (page: number) => !pages.includes(page);
      order.splice(0, 7, ...order.slice(0, call.before).filter(rest), ...pages, ...order.slice(call.before).filter(rest));
    }
    expect(order.indexOf(pages[0])).toBe(position - 1);
    act(() => view.ui.unmount());
  }
});

it('refuses a position the selection cannot fit, ignores a no-op, and needs a page left to move past', async () => {
  const view = mount(); pick(view, [2, 3]);
  for (const value of ['', '0', '6', '1.5']) { await moveToPage(view, value); expect(view.ui.root.findByProps({ role: 'alert' }).children.join('')).toContain('between 1 and 5'); }
  await moveToPage(view, '2');
  expect(view.status()).toBe('The page order did not change.'); expect(view.props.edit).not.toHaveBeenCalled();
  pick(view, [1, 2, 3, 4, 5, 6]); expect(destination(view).props.disabled).toBe(true);
  act(() => view.ui.unmount());
});

it('keeps the selection when a multi-page move to a position fails', async () => {
  const view = mount({ edit: vi.fn().mockResolvedValue(false) }); pick(view, [1, 2]); await moveToPage(view, '3');
  expect(view.selected()).toEqual([1, 2]); expect(view.status()).toContain('reported a problem');
  act(() => view.ui.unmount());
});

it('does not scroll or move for a press that slips inside the edge zone', async () => {
  for (const [y, slip] of [[20, [6, 0]], [VIEW - 20, [6, 0]], [20, [0, -8]], [VIEW - 20, [0, 8]], [20, [0, 8]]] as const) {
    const view = mount({}, 200); view.box.scrollTop = 1530;
    const page = Math.floor((1530 + y) / ROW) * COLUMNS + 1;
    view.press(page, { clientX: 20, clientY: y }); view.move(20 + slip[0], y + slip[1]);
    let time = now; for (let step = 0; step < 20; step++) view.frame(time += 50);
    expect(view.box.scrollTop).toBe(1530);
    await view.drop(20 + slip[0], y + slip[1]);
    expect(view.props.edit).not.toHaveBeenCalled();
    act(() => view.ui.unmount());
  }
});

it('scrolls after a press in the edge zone once the pointer heads for the edge or has left the zone', () => {
  const view = mount({}, 200); view.box.scrollTop = 1530; let time = now;
  view.press(16, { clientX: 20, clientY: 50 }); view.move(20, 20); view.frame(time += 50); view.frame(time += 50);
  expect(view.box.scrollTop).toBeLessThan(1530); escape();
  view.box.scrollTop = 1530;
  view.press(16, { clientX: 20, clientY: 20 }); view.move(20, 200); view.frame(time += 50); view.move(20, 20); view.frame(time += 50);
  expect(view.box.scrollTop).toBeLessThan(1530); escape();
  act(() => view.ui.unmount());
});

it('cancels a release outside the grid and hides the marker there', async () => {
  for (const [x, y] of [[20, -10], [20, VIEW + 10], [-10, 100], [COLUMNS * WIDTH + 10, 100]] as const) {
    const view = mount();
    view.press(2); view.move(...view.at(6)); expect(view.marks()).toHaveLength(1);
    view.move(x, y); expect(view.marks()).toHaveLength(0);
    await view.drop(x, y);
    expect(view.props.edit).not.toHaveBeenCalled(); expect(view.status()).toBe('Move canceled.'); expect(view.selected()).toEqual([1]);
    act(() => view.ui.unmount());
  }
});

it('takes the blank space below the last row as the end', async () => {
  const view = mount({}, 3);
  view.press(1); view.move(20, 400); await view.drop(20, 400);
  expect(view.props.edit.mock.calls).toEqual([[{ kind: 'move', from: 0, to: 2 }]]);
  act(() => view.ui.unmount());
});

it('turns the count badge inwards after the last column and keeps it in view', () => {
  const view = mount({}, 60); pick(view, [1, 2]);
  const badge = () => view.marks()[0].findByType('span').props;
  view.press(1); view.move(...view.at(6)); const plain = badge().className;
  view.move(...view.at(6, 'right')); expect(badge().className).not.toBe(plain);
  view.box.scrollTop = 320; view.scroll(); view.move(20, 5); expect(badge().style.top).toBe(20);
  escape(); act(() => view.ui.unmount());
});

it('cancels when pointer capture is lost, and follows a wheel scroll', async () => {
  const view = mount({}, 60);
  view.press(1); view.move(...view.at(5)); view.loseCapture();
  expect(view.marks()).toHaveLength(0); expect(view.status()).toBe('Move canceled.');
  await view.drop(...view.at(5)); expect(view.props.edit).not.toHaveBeenCalled();
  view.press(1); view.move(220, 400); const before = view.marks()[0].props.style.top;
  view.box.scrollTop = 150; view.scroll(); expect(view.marks()[0].props.style.top).toBe(before - 150);
  view.box.scrollTop = 300; view.scroll(); await view.drop(220, 400);
  expect(view.props.edit.mock.calls).toEqual([[{ kind: 'move', from: 0, to: 6 }]]);
  act(() => view.ui.unmount());
});

it('focuses the moved page after a drop, but not when focus is elsewhere', async () => {
  const body = {}; const page = { body, activeElement: body as unknown };
  vi.stubGlobal('document', page);
  const view = mount();
  view.press(2); view.move(...view.at(5, 'right')); await view.drop(...view.at(5, 'right'));
  expect(view.box.focused).toEqual([4]);
  page.activeElement = { outside: true };
  view.press(1); view.move(...view.at(5, 'right')); await view.drop(...view.at(5, 'right'));
  expect(view.box.focused).toEqual([4]);
  act(() => view.ui.unmount());
});

it('clears the selection when the document changes without this workspace asking', async () => {
  const view = mount();
  pick(view, [1, 2, 3]);
  view.press(1); view.move(...view.at(6, 'right')); await view.drop(...view.at(6, 'right'));
  view.update({ busy: true });
  view.update({ document: { ...base, revision: 1, dirty: true, can_undo: true } });
  expect(view.selected()).toEqual([4, 5, 6]);
  view.update({ busy: true, document: { ...base, revision: 1, dirty: true, can_undo: true } });
  view.update({ document: { ...base, revision: 2, can_redo: true } });
  expect(view.selected()).toEqual([]);
  expect(view.ui.root.findByProps({ 'aria-label': 'Page selection range' }).props.value).toBe('');
  expect(view.status()).toBe('The document changed. No pages are selected.');
  act(() => view.ui.unmount());
});

it('does not take a later undo for its own edit after an edit that changed nothing or failed', async () => {
  for (const result of [true, false]) {
    const view = mount({ edit: vi.fn().mockResolvedValue(result) });
    await act(async () => view.ui.root.findByProps({ 'aria-label': 'Rotate selected pages clockwise' }).props.onClick());
    view.update({ busy: true }); view.update({});
    view.update({ document: { ...base, revision: 1 } });
    expect(view.selected()).toEqual([]);
    act(() => view.ui.unmount());
  }
});

it('clears the selection when a move is applied but reports a failure', async () => {
  let finish!: (done: boolean) => void;
  const view = mount({ edit: vi.fn(() => new Promise<boolean>(resolve => { finish = resolve; })) });
  pick(view, [1, 2]); view.press(1); view.move(...view.at(6, 'right')); await view.drop(...view.at(6, 'right'));
  view.update({ busy: true }); view.update({ document: { ...base, revision: 1, dirty: true, can_undo: true } });
  await act(async () => finish(false));
  expect(view.selected()).toEqual([]); expect(view.status()).toContain('reported a problem');
  act(() => view.ui.unmount());
});

it('keeps the selection through its own rotation, and replaces the status text after its own undo', async () => {
  const view = mount(); const press = (label: string) => act(async () => view.ui.root.findByProps({ 'aria-label': label }).props.onClick());
  await press('Move selected page later'); view.update({ document: { ...base, revision: 1, can_undo: true } });
  await press('Rotate selected pages clockwise'); view.update({ document: { ...base, revision: 2, can_undo: true } });
  expect(view.selected()).toEqual([2]); expect(view.status()).toBe('');
  await press('Undo page edit'); view.update({ document: { ...base, revision: 3, can_undo: true } });
  expect(view.selected()).toEqual([]); expect(view.status()).toBe('Undid the last change. No pages are selected.');
  act(() => view.ui.unmount());
});

it('renews the status element when the same message repeats', async () => {
  const view = mount();
  await moveToPage(view, '1'); const first = view.statusKey(); await moveToPage(view, '1');
  expect(view.status()).toBe('The page order did not change.'); expect(view.statusKey()).not.toBe(first);
  act(() => view.ui.unmount());
});
