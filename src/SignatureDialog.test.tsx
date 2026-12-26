import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { chooseSignaturePicture, signaturePicturePreview } from './bridge';
import { SIGNATURE_LINE } from './FillSignTool';
import SignatureDialog from './SignatureDialog';

vi.mock('./bridge', () => ({ chooseSignaturePicture: vi.fn(), signaturePicturePreview: vi.fn(async () => new ArrayBuffer(4)) }));
const urls = { made: 0, revoked: [] as string[] };
beforeEach(() => { vi.clearAllMocks(); urls.made = 0; urls.revoked = []; vi.spyOn(URL, 'createObjectURL').mockImplementation(() => `blob:${++urls.made}`); vi.spyOn(URL, 'revokeObjectURL').mockImplementation(url => { urls.revoked.push(url); }); });
afterEach(() => vi.restoreAllMocks());
const open = () => { const use = vi.fn(), cancel = vi.fn(); let ui!: ReactTestRenderer; act(() => { ui = create(<SignatureDialog use={use} cancel={cancel} />); }); return { ui, use, cancel }; };
const named = (ui: ReactTestRenderer, text: string) => ui.root.findAllByType('button').find(item => item.children.join('') === text)!;
const press = (ui: ReactTestRenderer, text: string) => act(async () => named(ui, text).props.onClick());
const shown = (ui: ReactTestRenderer) => JSON.stringify(ui.toJSON());
const pen = (x: number, y: number) => ({ button: 0, pointerId: 1, clientX: x, clientY: y, preventDefault: vi.fn(), currentTarget: { getBoundingClientRect: () => ({ left: 0, top: 0, width: 440, height: 150 }), setPointerCapture: vi.fn() } });
const pad = (ui: ReactTestRenderer) => ui.root.findByType('svg');
const line = (ui: ReactTestRenderer, y = 50) => { act(() => pad(ui).props.onPointerDown(pen(100, y))); act(() => pad(ui).props.onPointerMove(pen(200, y + 20))); act(() => pad(ui).props.onPointerUp(pen(300, y))); };

it('makes a typed signature, always with the plain line about what it is', async () => {
  const { ui, use } = open();
  expect(shown(ui)).toContain(SIGNATURE_LINE); expect(named(ui, 'Use signature').props.disabled).toBe(true);
  await act(async () => ui.root.findByProps({ 'aria-label': 'Name to sign with' }).props.onChange({ target: { value: ' A Name ' } }));
  await press(ui, 'Use signature'); expect(use).toHaveBeenCalledExactlyOnceWith({ kind: 'text', text: 'A Name' });
  expect(shown(ui)).not.toMatch(/digital|certified|verified|secure/i);
  act(() => ui.unmount());
});

it('draws, undoes a line and clears', async () => {
  const { ui, use } = open();
  await press(ui, 'Draw'); expect(shown(ui)).toContain(SIGNATURE_LINE);
  line(ui); line(ui, 80); expect(ui.root.findAllByType('path')).toHaveLength(2);
  await press(ui, 'Undo line'); expect(ui.root.findAllByType('path')).toHaveLength(1);
  await press(ui, 'Clear'); expect(named(ui, 'Use signature').props.disabled).toBe(true);
  line(ui); await press(ui, 'Use signature');
  expect(use.mock.calls[0][0]).toMatchObject({ kind: 'drawing' }); expect(use.mock.calls[0][0].strokes[0]).toHaveLength(3);
  act(() => ui.unmount());
});

it('asks before a drawing or a typed name is lost', async () => {
  const { ui, cancel } = open();
  await press(ui, 'Draw'); line(ui);
  const escape = { preventDefault: vi.fn() }; await act(async () => ui.root.findByType('dialog').props.onCancel(escape));
  expect(escape.preventDefault).toHaveBeenCalled(); expect(cancel).not.toHaveBeenCalled(); expect(shown(ui)).toContain('will be lost');
  await press(ui, 'Discard signature'); expect(cancel).toHaveBeenCalledExactlyOnceWith(false);
  act(() => ui.unmount());
});

it('previews a picture, hands it over, and never knows its file', async () => {
  vi.mocked(chooseSignaturePicture).mockResolvedValueOnce({ picture: 'one', width: 300, height: 100 }).mockResolvedValueOnce({ picture: 'two', width: 200, height: 100 });
  const { ui, use } = open();
  await press(ui, 'Picture'); await press(ui, 'Choose picture\u2026');
  expect(signaturePicturePreview).toHaveBeenCalledWith('one'); expect(ui.root.findByType('img').props.src).toBe('blob:1');
  await press(ui, 'Choose another picture\u2026'); expect(urls.revoked).toEqual(['blob:1']);
  await press(ui, 'Use signature'); expect(use).toHaveBeenCalledExactlyOnceWith({ kind: 'picture', picture: 'two', aspect: 2, url: 'blob:2' });
  act(() => ui.unmount()); expect(urls.revoked).toEqual(['blob:1']);
});

it('says the held picture was replaced even when the new one could not be shown', async () => {
  vi.mocked(chooseSignaturePicture).mockResolvedValueOnce({ picture: 'one', width: 3, height: 1 }); vi.mocked(signaturePicturePreview).mockRejectedValueOnce('No preview.');
  const { ui, cancel } = open();
  await press(ui, 'Picture'); await press(ui, 'Choose picture\u2026'); expect(shown(ui)).toContain('No preview.');
  await press(ui, 'Cancel'); expect(cancel).toHaveBeenCalledExactlyOnceWith(true);
  act(() => ui.unmount());
});

it('shows why a picture was refused, and says on cancel that the held one was replaced', async () => {
  vi.mocked(chooseSignaturePicture).mockRejectedValueOnce('Choose a PNG or JPEG picture.').mockResolvedValueOnce(null).mockResolvedValueOnce({ picture: 'one', width: 3, height: 1 });
  const { ui, cancel } = open();
  await press(ui, 'Picture'); await press(ui, 'Choose picture\u2026'); expect(shown(ui)).toContain('Choose a PNG or JPEG picture.');
  await press(ui, 'Choose picture\u2026'); expect(ui.root.findAllByType('img')).toHaveLength(0);
  await press(ui, 'Choose picture\u2026'); await press(ui, 'Cancel'); expect(cancel).toHaveBeenCalledExactlyOnceWith(true);
  act(() => ui.unmount()); expect(urls.revoked).toEqual(['blob:1']);
});
