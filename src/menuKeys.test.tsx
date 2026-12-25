import { act, create } from 'react-test-renderer';
import { expect, it, vi } from 'vitest';
import { menuStep, useMenuKeys } from './menuKeys';

it('wraps the arrows, jumps with Home and End, and ignores other keys', () => {
  expect(menuStep('ArrowDown', -1, 3)).toBe(0);
  expect(menuStep('ArrowDown', 2, 3)).toBe(0);
  expect(menuStep('ArrowUp', 0, 3)).toBe(2);
  expect(menuStep('ArrowUp', -1, 3)).toBe(2);
  expect(menuStep('Home', 2, 3)).toBe(0);
  expect(menuStep('End', 0, 3)).toBe(2);
  expect(menuStep('Enter', 0, 3)).toBeNull();
  expect(menuStep('ArrowDown', 0, 0)).toBeNull();
});

it('focuses the first item on open, moves with the arrows and returns focus to the Menu button', () => {
  const dom = { activeElement: null as unknown, body: {} };
  vi.stubGlobal('document', dom);
  const element = () => { const node = { focus: vi.fn(() => { dom.activeElement = node; }) }; return node; };
  const first = element(), second = element(), button = element();
  const popover = { querySelectorAll: () => [first, second], contains: (node: unknown) => node === first || node === second };
  const buttonRef = { current: button as unknown as HTMLButtonElement };
  function Probe({ open }: { open: boolean }) { const keys = useMenuKeys(open, buttonRef, () => {}); return open ? <div {...keys} /> : null; }
  let ui!: ReturnType<typeof create>;
  act(() => { ui = create(<Probe open />, { createNodeMock: () => popover }); });
  expect(dom.activeElement).toBe(first);
  const event = { key: 'ArrowDown', preventDefault: vi.fn(), stopPropagation: vi.fn() };
  act(() => ui.root.findByType('div').props.onKeyDown(event));
  expect(dom.activeElement).toBe(second);
  expect(event.stopPropagation).toHaveBeenCalledOnce();
  act(() => ui.update(<Probe open={false} />));
  expect(dom.activeElement).toBe(button);
  act(() => ui.unmount());
  vi.unstubAllGlobals();
});
