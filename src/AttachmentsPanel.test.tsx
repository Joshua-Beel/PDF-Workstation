import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { beforeEach, expect, it, vi } from 'vitest';
import AttachmentsPanel, { describeSize } from './AttachmentsPanel';
import { documentAttachments, saveAttachment, type AttachmentInfo } from './bridge';
import type { DocumentInfo } from './model';

vi.mock('./bridge', () => ({ documentAttachments: vi.fn(), saveAttachment: vi.fn() }));

const document: DocumentInfo = { id: 3, name: 'a.pdf', path: 'C:/a.pdf', pages: [{ width: 10, height: 10 }], revision: 2, dirty: false, can_undo: false, can_redo: false };
const item = (extra: Partial<AttachmentInfo> = {}): AttachmentInfo => ({ id: '0-7-0', name: 'notes.txt', extension: 'txt', risky: false, size: 13, sizeStated: false, description: null, modified: null, page: null, annotation: false, unavailable: null, ...extra });
const words = (ui: ReactTestRenderer) => { const read = (node: unknown): string => typeof node === 'string' ? node : Array.isArray(node) ? node.map(read).join('') : node ? read((node as { children: unknown }).children) : ''; return read(ui.toJSON()); };
const show = async (items: AttachmentInfo[], truncated = false, onBusy = vi.fn(), onClosedResult = vi.fn()) => {
  vi.mocked(documentAttachments).mockResolvedValue({ items, truncated });
  let ui!: ReactTestRenderer; await act(async () => { ui = create(<AttachmentsPanel document={document} close={vi.fn()} onBusy={onBusy} onClosedResult={onClosedResult} />); });
  return ui;
};
const saveButtons = (ui: ReactTestRenderer) => ui.root.findAllByType('button').filter(button => button.children.includes('Save attachment as…'));
beforeEach(() => { vi.clearAllMocks(); });

it('shows name, type, size, description, date and page, and offers only saving', async () => {
  const ui = await show([item({ description: 'Meeting notes', modified: '2026-01-02 03:04', page: 1, annotation: true }), item({ id: '1-8-0', name: 'none', extension: null, size: null }), item({ id: '2-9-0', size: 5000, sizeStated: true })]);
  expect(documentAttachments).toHaveBeenCalledWith(3, 2);
  const text = words(ui);
  for (const part of ['notes.txt', 'Meeting notes', 'Type: .txt · Size: 13 bytes · Modified: 2026-01-02 03:04 · On page 2', 'Type: none · Size: unknown', 'Size: 5 KB (stated by the PDF)']) expect(text).toContain(part);
  expect(ui.root.findAllByType('button').map(button => button.children.join(''))).toEqual(['×', 'Save attachment as…', 'Save attachment as…', 'Save attachment as…']);
  expect(ui.root.findAllByType('a')).toHaveLength(0);
  expect(text).not.toMatch(/\b(open|run|preview|view)\b/i);
  expect(saveAttachment).not.toHaveBeenCalled();
});

it('shows hostile text as text, isolates its direction, and warns about programs', async () => {
  const ui = await show([item({ name: 'invoice.pdf.exe', extension: 'exe', risky: true, description: '<img src=x onerror=alert(1)>' })]);
  expect(ui.root.findAllByType('bdi').map(node => node.children)).toEqual([['invoice.pdf.exe'], ['<img src=x onerror=alert(1)>']]);
  expect(ui.root.findAllByType('img')).toHaveLength(0);
  expect(words(ui)).toContain('Type: .exe');
  expect(words(ui)).toContain('can run programs');
});

it('offers no save for a file that is not stored in the PDF and says when the list was cut', async () => {
  const ui = await show([item({ unavailable: 'This file is not stored in the PDF.' })], true);
  expect(saveButtons(ui)).toHaveLength(0);
  expect(words(ui)).toContain('This file is not stored in the PDF.');
  expect(words(ui)).toContain('more attachments than can be shown');
});

it('saves one file at a time by its id and reports the result', async () => {
  const onBusy = vi.fn(); const ui = await show([item(), item({ id: '1-7-0' })], false, onBusy);
  let finish!: (value: Awaited<ReturnType<typeof saveAttachment>>) => void;
  vi.mocked(saveAttachment).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  const second = saveButtons(ui)[1];
  await act(async () => { second.props.onClick(); second.props.onClick(); });
  expect(saveAttachment).toHaveBeenCalledTimes(1); expect(saveAttachment).toHaveBeenCalledWith(3, 2, '1-7-0');
  expect(saveButtons(ui).every(button => button.props.disabled)).toBe(true); expect(onBusy).toHaveBeenLastCalledWith(true);
  await act(async () => finish({ fileName: 'mine.txt', bytes: 13, marked: true, statedBytes: null }));
  expect(words(ui)).toContain('Saved mine.txt (13 bytes). Windows will treat it as a file from the internet.');
  expect(onBusy).toHaveBeenLastCalledWith(false); expect(saveButtons(ui).some(button => button.props.disabled)).toBe(false);
});

it('says when the drive could not mark the file and when the PDF gave a wrong size', async () => {
  const ui = await show([item()]);
  vi.mocked(saveAttachment).mockResolvedValueOnce({ fileName: 'a.txt', bytes: 4, marked: false, statedBytes: 9_000_000 });
  await act(async () => saveButtons(ui)[0].props.onClick());
  expect(words(ui)).toContain('This drive cannot mark files as coming from the internet');
  expect(words(ui)).toContain('The PDF gave a different size (8.6 MB).');
});

it('says nothing after a cancelled dialog and shows a refusal', async () => {
  const ui = await show([item()]);
  vi.mocked(saveAttachment).mockResolvedValueOnce(null);
  await act(async () => saveButtons(ui)[0].props.onClick());
  expect(words(ui)).not.toContain('Saved');
  vi.mocked(saveAttachment).mockRejectedValueOnce('That file is a PDF open in PDF Workstation.');
  await act(async () => saveButtons(ui)[0].props.onClick());
  expect(ui.root.findByProps({ role: 'alert' }).children).toEqual(['That file is a PDF open in PDF Workstation.']);
});

it.each([
  ['a cancelled dialog', async () => null, []],
  ['a saved file', async () => ({ fileName: 'mine.txt', bytes: 13, marked: true, statedBytes: null }), [['Saved mine.txt (13 bytes). Windows will treat it as a file from the internet.', false]]],
  ['a refusal', async () => { throw 'Nothing was saved.'; }, [['Nothing was saved.', true]]],
])('hands on the result of %s and releases the busy state when the panel closes during a save', async (_, outcome, reported) => {
  const onBusy = vi.fn(); const onClosedResult = vi.fn(); const ui = await show([item()], false, onBusy, onClosedResult);
  let finish!: () => void; const gate = new Promise<void>(resolve => { finish = resolve; });
  vi.mocked(saveAttachment).mockReturnValueOnce(gate.then(outcome));
  await act(async () => { saveButtons(ui)[0].props.onClick(); });
  act(() => ui.unmount());
  await act(async () => finish());
  expect(onClosedResult.mock.calls).toEqual(reported);
  expect(onBusy).toHaveBeenLastCalledWith(false);
});

it('asks again after an edit and never shows the list of an earlier revision', async () => {
  const ui = await show([item()]);
  const answers: ((names: string[]) => void)[] = [];
  vi.mocked(documentAttachments).mockImplementation(() => new Promise(resolve => { answers.push(names => resolve({ items: names.map((name, index) => item({ id: `${index}-7-0`, name })), truncated: false })); }));
  const edit = (revision: number) => act(async () => ui.update(<AttachmentsPanel document={{ ...document, revision }} close={vi.fn()} />));
  await edit(3);
  expect(documentAttachments).toHaveBeenLastCalledWith(3, 3);
  expect(saveButtons(ui)).toHaveLength(0); expect(words(ui)).toContain('Loading attachments…');
  await edit(4);
  await act(async () => answers[1](['current.txt'])); await act(async () => answers[0](['stale.txt']));
  expect(words(ui)).toContain('current.txt'); expect(words(ui)).not.toContain('stale.txt');
  await act(async () => saveButtons(ui)[0].props.onClick());
  expect(saveAttachment).toHaveBeenLastCalledWith(3, 4, '0-7-0');
});

it('shows an empty list and a listing refusal', async () => {
  expect(words(await show([]))).toContain('This document has no attachments.');
  vi.mocked(documentAttachments).mockRejectedValueOnce('This PDF does not allow text and graphics extraction.');
  let ui!: ReactTestRenderer; await act(async () => { ui = create(<AttachmentsPanel document={document} close={vi.fn()} />); });
  expect(ui.root.findByProps({ role: 'alert' }).children).toEqual(['This PDF does not allow text and graphics extraction.']);
  expect(words(ui)).not.toContain('no attachments');
});

it('formats sizes', () => {
  expect([0, 1, 1023, 1024, 500_000, 33_554_432].map(describeSize)).toEqual(['0 bytes', '1 byte', '1023 bytes', '1 KB', '488 KB', '32.0 MB']);
});
