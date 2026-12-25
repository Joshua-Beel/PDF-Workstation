import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import CommentsPanel from './CommentsPanel';
import Viewer from './Viewer';
import { closeDocument, createTextBox, deleteTextBox, documentAnnotations, editOtherTextBox, moveOtherTextBox, openDocument, otherTextBox, saveCopy, startLargeOcr, updateTextBox, type DocumentAnnotations } from './bridge';
import type { DocumentInfo } from './model';
import type { TextBoxView } from './TextBoxLayer';
import { TEXT_REDRAW_NOTICE, TEXT_WOULD_CUT } from './TextBoxPanel';
import { TEXT_CUT, TEXT_CUT_OTHER } from './TextBoxTool';

type CloseRequest = { preventDefault: () => void };
const shell = vi.hoisted(() => ({ close: undefined as ((event: CloseRequest) => void) | undefined, drop: undefined as ((event: unknown) => void) | undefined, destroy: vi.fn() }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ onCloseRequested: async (handler: typeof shell.close) => { shell.close = handler; return () => {}; }, onDragDropEvent: async (handler: typeof shell.drop) => { shell.drop = handler; return () => {}; }, destroy: shell.destroy }) }));
vi.mock('./bridge', () => ({ native: true, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(async () => {}), editPages: vi.fn(), saveCopy: vi.fn(), documentAnnotations: vi.fn(), documentPageLabels: vi.fn(async () => null), startLargeOcr: vi.fn(), ocrCapability: vi.fn(async () => ({ available: true, reason: null, language: 'eng', searchablePdfAvailable: true, searchablePdfReason: null, searchablePdfDpi: 150, searchablePdfMaxPages: 32, searchablePdfMaxPixels: 33_554_432, searchablePdfMaxWords: 100_000, searchablePdfMaxTextBytes: 8_388_608, searchablePdfCharacters: 'Unicode words without control or whitespace characters' })), recoveryOffers: vi.fn(async () => []), createTextBox: vi.fn(), updateTextBox: vi.fn(), deleteTextBox: vi.fn(), moveOtherTextBox: vi.fn(), editOtherTextBox: vi.fn(), otherTextBox: vi.fn() }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));
vi.mock('./Organizer', () => ({ default: () => <div /> }));
vi.mock('./LargeOcrPanel', () => ({ default: () => null }));

const document = (revision = 0, id = 1): DocumentInfo => ({ id, name: `typed${id}.pdf`, path: `C:/typed${id}.pdf`, pages: [{ width: 612, height: 792 }, { width: 612, height: 792 }], revision, dirty: revision > 0, can_undo: revision > 0, can_redo: false });
const offer = { allowed: true, reason: null };
const rect = { x: .1, y: .1, width: .3, height: .1 };
const values = { text: 'Hello', font: 'Helvetica', size: 12, textColour: [0, 0, 0], fill: [], opacity: 1, align: 'left' as const, rotation: 0, overflow: false };
const annotations = (documentId = 1, revision = 0): DocumentAnnotations => ({ documentId, revision, status: 'supported', reason: null, annotations: [], drawings: [], shapes: [], viewOnlyTruncated: 0,
  textBoxes: [{ id: 'mine', page: 0, rect, ...values }],
  viewOnly: [{ page: 1, subtype: 'FreeText', author: 'Reviewer', subject: null, contents: 'Theirs', modified: null, reply: false, textBox: { object: { number: 7, generation: 0 }, rect, move: offer, edit: offer, textColour: offer } }] });
class FakeElement {
  constructor(private readonly within: string[] = [], private readonly text = false) {}
  matches() { return this.text; }
  closest(selector: string) { return selector.split(',').some(part => this.within.includes(part)) ? this : null; }
}
const captured = new Map<string, (event: unknown) => void>();
let keydown: ((event: unknown) => void) | undefined;
beforeEach(() => {
  vi.clearAllMocks(); captured.clear(); keydown = undefined; const storage = new Map<string, string>();
  vi.stubGlobal('window', { localStorage: { getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => storage.set(key, value) }, addEventListener: (type: string, listener: (event: unknown) => void) => { if (type === 'keydown') keydown = listener; }, removeEventListener: vi.fn() });
  vi.stubGlobal('Element', FakeElement);
  vi.stubGlobal('document', { querySelector: () => null, addEventListener: (type: string, listener: (event: unknown) => void) => captured.set(type, listener), removeEventListener: (type: string) => captured.delete(type) });
  vi.mocked(documentAnnotations).mockImplementation(async (id, revision) => annotations(id, revision));
  vi.mocked(createTextBox).mockResolvedValue({ ...document(1), text_overflow: false });
});
afterEach(() => vi.unstubAllGlobals());

const labelled = (ui: ReactTestRenderer, label: string) => ui.root.findByProps({ 'aria-label': label });
const named = (ui: ReactTestRenderer, text: string) => ui.root.findAllByType('button').find(item => item.children.join('') === text)!;
const press = (ui: ReactTestRenderer, text: string) => act(async () => named(ui, text).props.onClick());
const shown = (ui: ReactTestRenderer) => JSON.stringify(ui.toJSON());
const view = (ui: ReactTestRenderer) => ui.root.findByType(Viewer).props.texts as TextBoxView | undefined;
const appKey = (key: string) => act(async () => keydown!({ key, ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, preventDefault: vi.fn(), target: new FakeElement() }));
async function open(id = 1, ui?: ReactTestRenderer) {
  if (!ui) await act(async () => { ui = create(<App />); });
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: document(0, id) });
  await act(async () => ui!.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick());
  return ui!;
}
async function type(ui: ReactTestRenderer, text: string, page = 0) {
  if (!view(ui)?.active) await act(async () => labelled(ui, 'Add text box (X)').props.onClick());
  await act(async () => view(ui)!.onPlace(page, rect));
  await act(async () => view(ui)!.onText(text));
}
const send = async (kind: 'click' | 'keydown', event: object, target = new FakeElement()) => {
  const sent = { key: '', ctrlKey: false, altKey: false, metaKey: false, shiftKey: false, target, preventDefault: vi.fn(), stopPropagation: vi.fn(), ...event };
  await act(async () => captured.get(kind)?.(sent));
  return sent.stopPropagation.mock.calls.length > 0;
};
const field = new FakeElement(['[data-text-surface]'], true);
const closeWindow = async () => { const event = { preventDefault: vi.fn() }; await act(async () => shell.close!(event)); return event.preventDefault.mock.calls.length > 0; };

it('starts from the toolbar and X with the ruled defaults, places a box, takes the text and adds it once', async () => {
  const ui = await open();
  await appKey('x');
  expect(labelled(ui, 'Add text box (X)').props['aria-pressed']).toBe(true);
  expect(labelled(ui, 'Text size').props.value).toBe('12');
  expect(labelled(ui, 'Text colour: Black').props['aria-pressed']).toBe(true);
  await type(ui, 'First line\nSecond', 1);
  expect(createTextBox).not.toHaveBeenCalled();
  await press(ui, 'Add text box');
  expect(createTextBox).toHaveBeenCalledExactlyOnceWith(1, 0, 1, { rect, text: 'First line\nSecond', size: 12, textColour: [0, 0, 0] }, 0);
  expect(view(ui)!.draft).toBeNull();
  await appKey('d');
  expect(labelled(ui, 'Add text box (X)').props['aria-pressed']).toBe(false);
  act(() => ui.unmount());
});

it('uses the size and colour chosen while typing', async () => {
  const ui = await open();
  await type(ui, 'Note');
  await act(async () => labelled(ui, 'Text size').props.onChange({ target: { value: '18' } }));
  await act(async () => labelled(ui, 'Text colour: Red').props.onClick());
  await press(ui, 'Add text box');
  expect(vi.mocked(createTextBox).mock.calls[0][3]).toEqual({ rect, text: 'Note', size: 18, textColour: [1, 0, 0] });
  act(() => ui.unmount());
});

it('places a box from the keyboard on the page shown', async () => {
  const ui = await open();
  await act(async () => labelled(ui, 'Add text box (X)').props.onClick());
  await press(ui, 'Place on page 1');
  expect(view(ui)!.draft).toMatchObject({ page: 0, text: '' });
  act(() => ui.unmount());
});

it('drops a blank box without asking, and lets every click and key through', async () => {
  const ui = await open();
  await type(ui, '  \n');
  expect(captured.has('click')).toBe(false);
  expect(await closeWindow()).toBe(false);
  await press(ui, 'Discard');
  expect(view(ui)!.draft).toBeNull();
  expect(shown(ui)).not.toContain('Discard this text box?');
  await type(ui, '');
  await act(async () => view(ui)!.onFinish());
  expect(view(ui)!.draft).toBeNull();
  expect(createTextBox).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('adds the typed box on a click outside it, and swallows that click', async () => {
  const ui = await open();
  await type(ui, 'Note');
  expect(await send('click', {}, new FakeElement(['[data-text-surface]']))).toBe(false);
  expect(createTextBox).not.toHaveBeenCalled();
  expect(await send('click', {})).toBe(true);
  expect(createTextBox).toHaveBeenCalledOnce();
  expect(captured.has('click')).toBe(false);
  act(() => ui.unmount());
});

it.each(['s', 'w', 'Tab', 'p', 'o'])('adds the typed box on Ctrl+%s instead of running the shortcut', async key => {
  const ui = await open();
  await type(ui, 'Note');
  expect(await send('keydown', { key, ctrlKey: true }, field)).toBe(true);
  expect(createTextBox).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('leaves typing, editing and word-move keys to the text field, and page keys outside it add the box', async () => {
  const ui = await open();
  await type(ui, 'Note');
  for (const event of [{ key: 'x' }, { key: 'Enter' }, { key: 'PageDown' }, { key: 'z', ctrlKey: true }, { key: 'ArrowLeft', ctrlKey: true }, { key: 'Backspace', ctrlKey: true }, { key: 's', ctrlKey: true, altKey: true }, { key: '3', altKey: true }]) expect(await send('keydown', event, field)).toBe(false);
  expect(createTextBox).not.toHaveBeenCalled();
  expect(await send('keydown', { key: 'Tab' })).toBe(false);
  expect(await send('keydown', { key: 'PageDown' })).toBe(true);
  expect(createTextBox).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('counts typed text as unsaved when closing the window or tab, saving, changing tab, dropping a file and running OCR', async () => {
  const ui = await open(1); await open(2, ui);
  await type(ui, 'Note');
  expect(shown(ui)).toContain('Unsaved changes');
  expect(await closeWindow()).toBe(true);
  expect(shown(ui)).toContain('Finish or discard the text box in progress before closing.');
  const waits = 'Finish or discard the text box in progress first.';
  const refuses = async (action: () => unknown) => { await act(async () => labelled(ui, 'Dismiss message').props.onClick()); await act(async () => { action(); }); expect(shown(ui)).toContain(waits); };
  await refuses(() => labelled(ui, 'Save a copy').props.onClick());
  expect(saveCopy).not.toHaveBeenCalled();
  await refuses(() => ui.root.findAllByType('button').find(item => item.findAllByType('span').some(span => span.children[0] === 'typed1.pdf'))!.props.onClick());
  expect(ui.root.findByType(Viewer).props.document.id).toBe(2);
  await refuses(() => ui.root.findAllByType('button').find(item => item.props.title === 'Recognize text on the current page in English')!.props.onClick());
  await act(async () => ui.root.findByProps({ 'aria-controls': 'app-menu' }).props.onClick());
  await refuses(() => { named(ui, 'Create searchable OCR copy\u2026').props.onClick(); });
  await act(async () => shell.drop!({ payload: { type: 'drop', paths: ['C:/other.pdf'] } }));
  expect(shown(ui)).toContain('before opening a dropped PDF');
  await act(async () => labelled(ui, 'Close typed2.pdf').props.onClick());
  expect(shown(ui)).toContain('Discard unsaved edits?');
  expect(closeDocument).not.toHaveBeenCalled();
  expect(view(ui)!.draft).toMatchObject({ text: 'Note' });
  await press(ui, 'Discard and close');
  expect(closeDocument).toHaveBeenCalledExactlyOnceWith(2);
  expect(await closeWindow()).toBe(false);
  act(() => ui.unmount());
});

it('does not start OCR of a large document while text is being typed', async () => {
  const ui = await open();
  const pages = Array.from({ length: 33 }, () => ({ width: 612, height: 792 }));
  vi.mocked(openDocument).mockResolvedValue({ status: 'opened', document: { ...document(0, 2), pages } });
  await act(async () => ui.root.findAllByType('button').find(item => item.children.includes('Open a file'))!.props.onClick());
  await type(ui, 'Note');
  await act(async () => ui.root.findByProps({ 'aria-controls': 'app-menu' }).props.onClick());
  await press(ui, 'Create searchable OCR copy (large document)\u2026');
  expect(startLargeOcr).not.toHaveBeenCalled();
  expect(shown(ui)).toContain('Finish or discard the text box in progress first.');
  act(() => ui.unmount());
});

it.each(['Redact', 'Print', 'Export page as image\u2026'])('does not start %s while text is typed', async action => {
  const ui = await open();
  await type(ui, 'Note');
  if (action === 'Redact') await act(async () => ui.root.findAllByType('button').find(item => item.children.some(child => typeof child !== 'string' && child.children.join('') === 'Redact a PDF'))!.props.onClick());
  else if (action === 'Print') { await act(async () => labelled(ui, 'Print').props.onClick()); }
  else { await act(async () => ui.root.findByProps({ 'aria-controls': 'app-menu' }).props.onClick()); await press(ui, action); }
  expect(shown(ui)).toContain('Finish or discard the text box in progress first.');
  expect(view(ui)!.draft).toMatchObject({ text: 'Note' });
  expect(ui.root.findAllByProps({ 'aria-label': 'Redact a PDF' })).toHaveLength(0);
  act(() => ui.unmount());
});

it('asks to discard a refused text on Ctrl+W from its own field, and not before it was refused', async () => {
  vi.mocked(createTextBox).mockRejectedValue('Refused.');
  const ui = await open();
  await type(ui, 'Note');
  const closeKey = () => act(async () => keydown!({ key: 'w', ctrlKey: true, altKey: false, metaKey: false, shiftKey: false, preventDefault: vi.fn(), target: field }));
  await closeKey();
  expect(shown(ui)).not.toContain('Discard unsaved edits?');
  await press(ui, 'Add text box');
  expect(await send('keydown', { key: 'w', ctrlKey: true }, field)).toBe(false);
  await closeKey();
  expect(shown(ui)).toContain('Discard unsaved edits?');
  expect(closeDocument).not.toHaveBeenCalled();
  await press(ui, 'Discard and close');
  expect(closeDocument).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('asks before typed text is discarded', async () => {
  const ui = await open();
  await type(ui, 'Note');
  await press(ui, 'Discard');
  expect(shown(ui)).toContain('Discard this text box?');
  await press(ui, 'Cancel');
  expect(view(ui)!.draft).toMatchObject({ text: 'Note' });
  await press(ui, 'Discard');
  await press(ui, 'Discard text box');
  expect(view(ui)!.draft).toBeNull();
  expect(createTextBox).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('counts the typed-text question as a dialog of the app, so focus returns to where it was opened', async () => {
  const ui = await open();
  await type(ui, 'Note');
  const opener = { isConnected: true, focus: vi.fn(), closest: () => null, matches: () => false };
  act(() => ui.root.find(node => node.type === 'div' && !!node.props.onFocusCapture).props.onFocusCapture({ target: opener }));
  await press(ui, 'Discard');
  expect(opener.focus).not.toHaveBeenCalled();
  await press(ui, 'Cancel');
  expect(opener.focus).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('keeps a refused text on screen with the reason, tries again, and offers to discard it on closing', async () => {
  const reason = 'This text box can\u2019t hold characters outside Western European text yet.';
  vi.mocked(createTextBox).mockRejectedValueOnce(reason).mockRejectedValueOnce(reason);
  const ui = await open();
  await type(ui, '\u4f60\u597d');
  await press(ui, 'Add text box');
  expect(ui.root.findByProps({ id: 'text-box-status' }).props.role).toBe('alert');
  expect(shown(ui)).toContain(reason);
  expect(view(ui)!.draft).toMatchObject({ text: '\u4f60\u597d', refusals: 1 });
  expect(await send('keydown', { key: 'w', ctrlKey: true }, field)).toBe(false);
  expect(await send('click', {}, new FakeElement(['[data-pen-close]']))).toBe(false);
  expect(await closeWindow()).toBe(true);
  expect(shown(ui)).toContain('Discard unsaved edits?');
  await press(ui, 'Cancel');
  expect(shell.destroy).not.toHaveBeenCalled();
  await press(ui, 'Add text box');
  expect(view(ui)!.draft).toMatchObject({ refusals: 2 });
  await act(async () => view(ui)!.onText('Hello'));
  expect(shown(ui)).not.toContain(reason);
  await press(ui, 'Add text box');
  expect(view(ui)!.draft).toBeNull();
  act(() => ui.unmount());
});

it('adds the typed box when the tool is left', async () => {
  const ui = await open();
  await type(ui, 'Note');
  await act(async () => labelled(ui, 'Draw shapes (S)').props.onClick());
  expect(createTextBox).toHaveBeenCalledOnce();
  act(() => ui.unmount());
});

it('says when the added text is cut off', async () => {
  vi.mocked(createTextBox).mockResolvedValue({ ...document(1), text_overflow: true });
  vi.mocked(documentAnnotations).mockImplementation(async (id, revision) => { const list = annotations(id, revision); return { ...list, textBoxes: [{ ...list.textBoxes![0], overflow: true }] }; });
  const ui = await open();
  await type(ui, 'Too long');
  await press(ui, 'Add text box');
  expect(shown(ui)).toContain(TEXT_CUT);
  await act(async () => labelled(ui, 'Comments').props.onClick());
  expect(shown(ui)).toContain('Some of this text is cut off.');
  await act(async () => ui.root.findByType(CommentsPanel).props.onSelectTextBox('text:mine', 0));
  expect(ui.root.findByProps({ id: 'text-box-cut' }).children.join('')).toBe(TEXT_CUT);
  act(() => ui.unmount());
});

const edit = async (ui: ReactTestRenderer, key: string) => { await act(async () => labelled(ui, 'Comments').props.onClick()); await act(async () => ui.root.findByType(CommentsPanel).props.onSelectTextBox(key, 0)); };
const write = (ui: ReactTestRenderer, text: string) => act(async () => labelled(ui, 'Text').props.onChange({ target: { value: text } }));

it('edits, moves and deletes the app\u2019s own box, sending only what changed', async () => {
  vi.mocked(updateTextBox).mockResolvedValueOnce(document(1)).mockResolvedValueOnce({ ...document(2), text_overflow: false });
  vi.mocked(deleteTextBox).mockResolvedValue(document(3));
  const ui = await open();
  await edit(ui, 'text:mine');
  expect(labelled(ui, 'Text').props.value).toBe('Hello');
  expect(shown(ui)).not.toContain(TEXT_REDRAW_NOTICE);
  expect(named(ui, 'Apply').props.disabled).toBe(true);
  await press(ui, 'Move right');
  const [, , id, moved] = vi.mocked(updateTextBox).mock.calls[0];
  expect(id).toBe('mine'); expect(moved.text).toBe('Hello'); expect(moved.rect.x).toBeCloseTo(.1 + 5 / 612);
  await write(ui, 'Changed');
  await act(async () => ui.root.findAllByProps({ 'aria-label': 'Text size' }).at(-1)!.props.onChange({ target: { value: '18' } }));
  await press(ui, 'Apply');
  expect(updateTextBox).toHaveBeenLastCalledWith(1, 1, 'mine', { rect, text: 'Changed', size: 18 }, 0);
  expect(ui.root.findAllByProps({ id: 'text-box-title' })).toHaveLength(0);
  await act(async () => ui.root.findByType(CommentsPanel).props.onSelectTextBox('text:mine', 0));
  await press(ui, 'Delete text box');
  expect(deleteTextBox).toHaveBeenCalledExactlyOnceWith(1, 2, 'mine', 0);
  act(() => ui.unmount());
});

it('keeps the window open with the warning when the changed text is cut off', async () => {
  vi.mocked(updateTextBox).mockResolvedValue({ ...document(1), text_overflow: true });
  const ui = await open();
  await edit(ui, 'text:mine');
  await write(ui, 'Much longer');
  await press(ui, 'Apply');
  expect(ui.root.findByProps({ id: 'text-box-cut' }).props.role).toBe('alert');
  expect(labelled(ui, 'Text').props.value).toBe('Much longer');
  act(() => ui.unmount());
});

it('asks before changes that are not applied are lost, and blocks the window meanwhile', async () => {
  const ui = await open();
  await edit(ui, 'text:mine');
  await write(ui, 'Changed');
  expect(await closeWindow()).toBe(true);
  await press(ui, 'Close');
  expect(shown(ui)).toContain('will be lost');
  await write(ui, 'Changed again');
  await press(ui, 'Close');
  await press(ui, 'Discard changes');
  expect(ui.root.findAllByProps({ id: 'text-box-title' })).toHaveLength(0);
  expect(updateTextBox).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('changes only text, text colour and fill of another app\u2019s box, with the redraw notice', async () => {
  vi.mocked(otherTextBox).mockResolvedValue({ ...values, text: 'Theirs', overflow: true });
  vi.mocked(editOtherTextBox).mockResolvedValueOnce({ ...document(1), text_overflow: true }).mockResolvedValueOnce({ ...document(2), text_overflow: false });
  vi.mocked(moveOtherTextBox).mockResolvedValue(document(3));
  const ui = await open();
  await edit(ui, 'other-text:7.0');
  expect(otherTextBox).toHaveBeenCalledWith(1, 0, 1, { number: 7, generation: 0 });
  expect(shown(ui)).toContain(TEXT_REDRAW_NOTICE);
  expect(shown(ui)).toContain(TEXT_WOULD_CUT);
  expect(ui.root.findAllByProps({ 'aria-label': 'Text size' })).toHaveLength(0);
  expect(named(ui, 'Delete text box')).toBeUndefined();
  await write(ui, 'Theirs, longer');
  await press(ui, 'Apply');
  expect(editOtherTextBox).toHaveBeenLastCalledWith(1, 0, 1, { number: 7, generation: 0 }, { text: 'Theirs, longer' }, 0);
  expect(ui.root.findByProps({ id: 'text-box-cut' }).children.join('')).toBe(TEXT_CUT_OTHER);
  await act(async () => labelled(ui, 'Fill: Yellow').props.onClick());
  await press(ui, 'Move down');
  expect(moveOtherTextBox).toHaveBeenCalledWith(1, 1, 1, { number: 7, generation: 0 }, 0, expect.closeTo(5 / 792), 0);
  act(() => ui.unmount());
});

it('shows why another app\u2019s box is move only, without reading its text', async () => {
  const refused = { allowed: false, reason: { code: 'rich', text: 'This text box has rich text.' } };
  vi.mocked(documentAnnotations).mockImplementation(async (id, revision) => { const list = annotations(id, revision); return { ...list, viewOnly: [{ ...list.viewOnly[0], textBox: { ...list.viewOnly[0].textBox!, edit: refused, textColour: refused } }] }; });
  const ui = await open();
  await edit(ui, 'other-text:7.0');
  expect(shown(ui).split('This text box has rich text.')).toHaveLength(2);
  expect(ui.root.findAllByProps({ 'aria-label': 'Text' })).toHaveLength(0);
  expect(named(ui, 'Apply')).toBeUndefined();
  expect(named(ui, 'Move left').props.disabled).toBe(false);
  expect(otherTextBox).not.toHaveBeenCalled();
  act(() => ui.unmount());
});

it('says in the list and the window why a box that something else refers to cannot be deleted', async () => {
  const held = { code: 'text_box_held', text: 'Another comment or part of this PDF refers to this text box, so it cannot be deleted here.' };
  vi.mocked(otherTextBox).mockResolvedValue(values);
  vi.mocked(documentAnnotations).mockImplementation(async (id, revision) => { const list = annotations(id, revision); return { ...list, viewOnly: [{ ...list.viewOnly[0], textBox: { ...list.viewOnly[0].textBox!, held } }] }; });
  const ui = await open();
  await act(async () => labelled(ui, 'Comments').props.onClick());
  const list = JSON.stringify(ui.root.findByType(CommentsPanel).findAllByType('li').map(item => item.findAllByType('small').map(small => small.children.join(''))));
  expect(list).toContain(held.text);
  expect(shown(ui)).toContain('came with the file. A text box with an Edit button can be changed; anything else is kept as saved.');
  expect(shown(ui)).not.toContain('earlier session');
  await act(async () => ui.root.findByType(CommentsPanel).props.onSelectTextBox('other-text:7.0', 1));
  expect(ui.root.findByType('dialog').findAllByType('p').map(item => item.children.join(''))).toContain(held.text);
  expect(named(ui, 'Delete text box')).toBeUndefined();
  act(() => ui.unmount());
});

it('says why text boxes are unavailable', async () => {
  vi.mocked(documentAnnotations).mockImplementation(async (id, revision) => ({ ...annotations(id, revision), status: 'unsupported', reason: 'This PDF is signed.' }));
  const ui = await open();
  await appKey('x');
  expect(shown(ui)).toContain('Text boxes are unavailable. This PDF is signed.');
  expect(view(ui)).toBeUndefined();
  act(() => ui.unmount());
});
