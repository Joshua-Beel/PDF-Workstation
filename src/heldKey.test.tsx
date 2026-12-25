import { act, create } from 'react-test-renderer';
import { afterEach, expect, it, vi } from 'vitest';
import { useHeldKeyGuard } from './heldKey';

const Guarded = () => { useHeldKeyGuard(); return null; };
afterEach(() => vi.unstubAllGlobals());

function mount() {
  const listeners = new Map<string, { run: (event: unknown) => void; capture: unknown }>();
  vi.stubGlobal('window', {
    addEventListener: (type: string, run: (event: unknown) => void, capture: unknown) => listeners.set(type, { run, capture }),
    removeEventListener: (type: string, run: unknown) => { if (listeners.get(type)?.run === run) listeners.delete(type); },
  });
  let ui!: ReturnType<typeof create>;
  act(() => { ui = create(<Guarded />); });
  const press = (key: string, target: object, repeat = false) => {
    const event = { key, target, repeat, preventDefault: vi.fn(), stopPropagation: vi.fn() };
    listeners.get('keydown')!.run(event);
    expect(event.stopPropagation.mock.calls.length).toBe(event.preventDefault.mock.calls.length);
    return event.preventDefault.mock.calls.length > 0;
  };
  return { ui, listeners, press, release: (key: string) => listeners.get('keyup')!.run({ key }), blur: () => listeners.get('blur')?.run({}) };
}
const [item, closeButton, menuButton] = [{}, {}, {}];

it('listens before any control and stops when unmounted', () => {
  const { ui, listeners } = mount();
  expect(listeners.get('keydown')!.capture).toBe(true);
  expect(listeners.get('keyup')!.capture).toBe(true);
  act(() => ui.unmount());
  expect(listeners.size).toBe(0);
});

it.each(['Enter', ' '])('a held %j presses nothing that takes focus after the item it began on', key => {
  const { press, release } = mount();
  expect(press(key, item)).toBe(false);
  expect(press(key, closeButton, true)).toBe(true);
  expect(press(key, menuButton, true)).toBe(true);
  release(key);
  expect(press(key, closeButton)).toBe(false);
});

it('keeps repeating where the key was first pressed', () => {
  const { press } = mount();
  expect(press('Enter', item)).toBe(false);
  expect(press('Enter', item, true)).toBe(false);
});

it('refuses a repeat whose first press or release it did not see', () => {
  const { press, release } = mount();
  expect(press('Enter', menuButton, true)).toBe(true);
  press('Enter', item);
  release('Enter');
  expect(press('Enter', item, true)).toBe(true);
});

it('forgets the first press when the window loses focus, as the release may go elsewhere', () => {
  const { press, blur } = mount();
  press('Enter', item);
  blur();
  expect(press('Enter', item, true)).toBe(true);
});

it('leaves other keys and other releases alone', () => {
  const { press, release } = mount();
  press('Enter', item);
  expect(press('ArrowDown', closeButton, true)).toBe(false);
  release('Shift');
  expect(press('Enter', item, true)).toBe(false);
  expect(press('Enter', closeButton, true)).toBe(true);
});
