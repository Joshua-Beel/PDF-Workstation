import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import RedactPanel from './RedactPanel';
import { cancelRedaction, redactionProgress, type RedactionReview } from './bridge';
import type { DocumentInfo } from './model';
import { EDGE_WARNING, SEARCHABLE_NOTE, WIDTH_WARNING, type RedactionDraft } from './redaction';

vi.mock('./bridge', () => ({ cancelRedaction: vi.fn(), redactionProgress: vi.fn() }));

const letter = { width: 612, height: 792 };
const source: DocumentInfo = { id: 1, revision: 2, name: 'Smith-divorce.pdf', path: 'C:/Smith-divorce.pdf', pages: [letter, letter, { width: 792, height: 612 }, letter], dirty: false, can_undo: false, can_redo: false };
const mark = { x: 10, y: 20, width: 30, height: 40 };
const draft = (pages: RedactionDraft['pages'] = {}): RedactionDraft => ({ id: 1, revision: 2, pages, skipped: [], notice: '' });
const handlers = () => ({ review: null as RedactionReview | null, textFailure: '', startReview: vi.fn(), back: vi.fn(), change: vi.fn(), go: vi.fn(), apply: vi.fn(), close: vi.fn() });
const reviewed = (changes: Partial<RedactionReview> = {}): RedactionReview => ({ edges: [], tooLarge: [], unclear: [], textAvailable: false, ...changes });
const read = (node: unknown): string => typeof node === 'string' ? node : Array.isArray(node) ? node.map(read).join('') : node && typeof node === 'object' ? read((node as { children: unknown }).children ?? '') : '';
const text = (ui: ReactTestRenderer) => read(ui.toJSON());
const button = (ui: ReactTestRenderer, name: string) => ui.root.findAllByType('button').find(item => item.children.join('') === name || item.props['aria-label'] === name)!;

beforeEach(() => { vi.useFakeTimers(); vi.mocked(redactionProgress).mockResolvedValue(null); vi.mocked(cancelRedaction).mockResolvedValue(true); });
afterEach(() => { vi.useRealTimers(); vi.clearAllMocks(); });

it('lists every marked page and says that unmarked pages keep everything visible', () => {
  const calls = handlers(); let ui!: ReactTestRenderer;
  act(() => { ui = create(<RedactPanel document={source} draft={draft({ 0: [mark, mark], 3: [mark] })} page={0} busy={false} {...calls} />); });
  expect(text(ui)).toContain('Page 1 · 2 areas');
  expect(text(ui)).toContain('Page 4 · 1 area');
  expect(text(ui)).toContain('Pages without marks keep everything visible: 2–3.');
  expect(text(ui)).toContain('source PDF stays unchanged');
  act(() => button(ui, 'Show page 4').props.onClick());
  expect(calls.go).toHaveBeenCalledWith(3);
  act(() => button(ui, 'Remove area 2').props.onClick());
  expect(calls.change.mock.lastCall![0].pages).toEqual({ 0: [mark], 3: [mark] });
  act(() => button(ui, 'Clear all').props.onClick());
  expect(calls.change.mock.lastCall![0].pages).toEqual({});
  act(() => button(ui, 'Close redaction').props.onClick());
  expect(calls.close).toHaveBeenCalledOnce();
});

it('opens the areas of a marked page that is not the current page, as a short last page never is', () => {
  const calls = handlers(); let ui!: ReactTestRenderer;
  act(() => { ui = create(<RedactPanel document={source} draft={draft({ 3: [mark, { ...mark, x: 50 }] })} page={2} busy={false} {...calls} />); });
  expect(button(ui, 'Remove area 2 of page 4')).toBeUndefined();
  act(() => button(ui, 'Show page 4').props.onClick());
  act(() => button(ui, 'Remove area 2 of page 4').props.onClick());
  expect(calls.change.mock.lastCall![0].pages).toEqual({ 3: [mark] });
  act(() => ui.root.findByType('input').props.onChange({ target: { value: '1' } }));
  act(() => button(ui, 'Repeat area 1 of page 4 on pages').props.onClick());
  expect(calls.change.mock.lastCall![0].pages[0]).toEqual([mark]);
});

it('repeats an area on the chosen pages and keeps the skipped ones listed in the review', () => {
  const calls = handlers(); let ui!: ReactTestRenderer;
  const show = (value: RedactionDraft) => <RedactPanel document={source} draft={value} page={0} busy={false} {...calls} />;
  act(() => { ui = create(show(draft({ 0: [mark] }))); });
  act(() => ui.root.findByType('input').props.onChange({ target: { value: '9' } }));
  act(() => button(ui, 'Repeat area 1 on pages').props.onClick());
  expect(calls.change).not.toHaveBeenCalled();
  expect(text(ui)).toContain('Choose pages between 1 and 4.');
  act(() => ui.root.findByType('input').props.onChange({ target: { value: '2-3' } }));
  act(() => button(ui, 'Repeat area 1 on pages').props.onClick());
  const next: RedactionDraft = calls.change.mock.lastCall![0];
  expect([Object.keys(next.pages), next.skipped]).toEqual([['0', '1'], [2]]);
  act(() => ui.update(show(next)));
  expect(text(ui)).toContain('Same position marked on 1 more page. Skipped');
  act(() => button(ui, 'Review…').props.onClick());
  expect(calls.startReview).toHaveBeenCalledOnce();
  calls.review = reviewed();
  act(() => ui.update(show({ ...next, notice: '' })));
  expect(text(ui)).toContain('Skipped when an area was repeated: 3.');
});

it('asks for a review that shows the width warning, the suggested name and refused areas', () => {
  const calls = handlers(); let ui!: ReactTestRenderer;
  act(() => { ui = create(<RedactPanel document={source} draft={draft()} page={0} busy={false} {...calls} />); });
  expect(button(ui, 'Review…').props.disabled).toBe(true);
  expect(text(ui)).toContain(WIDTH_WARNING);
  act(() => ui.update(<RedactPanel document={source} draft={draft({ 1: [mark] })} page={0} busy={false} {...calls} />));
  expect(button(ui, 'Create redacted copy…')).toBeUndefined();
  act(() => button(ui, 'Review…').props.onClick());
  expect(calls.startReview).toHaveBeenCalledOnce();
  calls.review = reviewed();
  act(() => ui.update(<RedactPanel document={source} draft={draft({ 1: [mark] })} page={0} busy={false} {...calls} />));
  expect(text(ui)).toContain('1 area on 1 of 4 pages');
  expect(text(ui)).toContain(WIDTH_WARNING);
  expect(text(ui)).toContain('Smith-divorce-redacted.pdf');
  expect(text(ui)).toContain('Pages without marks keep everything visible: 1, 3–4.');
  act(() => ui.update(<RedactPanel document={source} draft={{ ...draft({ 1: [mark] }), notice: 'That area was not added: reason' }} page={0} busy={false} {...calls} />));
  expect(text(ui)).toContain('That area was not added: reason');
  act(() => button(ui, 'Create redacted copy…').props.onClick());
  expect(calls.apply).toHaveBeenCalledExactlyOnceWith(null);
  expect(text(ui)).toContain('The copy will not be searchable');
  act(() => button(ui, 'Back').props.onClick());
  expect(calls.back).toHaveBeenCalledOnce();
});

const box = (ui: ReactTestRenderer, label: string) => ui.root.findAllByType('label').find(item => item.children.includes(label))?.findByType('input');
const tick = (ui: ReactTestRenderer, label: string, checked = true) => act(() => box(ui, label)!.props.onChange({ target: { checked } }));

it('lists each box that something continues past, and waits until they were looked at', () => {
  const calls = { ...handlers(), review: reviewed({ edges: [{ page: 0, mark: 1 }, { page: 3, mark: 0 }] }) }; let ui!: ReactTestRenderer;
  act(() => { ui = create(<RedactPanel document={source} draft={draft({ 0: [mark, mark], 3: [mark] })} page={0} busy={false} {...calls} />); });
  expect(text(ui).split(EDGE_WARNING)).toHaveLength(3);
  expect(text(ui)).toContain('Page 1, area 2:'); expect(text(ui)).toContain('Page 4, area 1:');
  act(() => button(ui, 'Look at area 1 of page 4').props.onClick());
  expect(calls.go).toHaveBeenCalledWith(3);
  expect(button(ui, 'Create redacted copy…').props.disabled).toBe(true);
  tick(ui, 'I looked at these boxes');
  expect(button(ui, 'Create redacted copy…').props.disabled).toBe(false);
  // Another look starts over.
  act(() => ui.update(<RedactPanel document={source} draft={draft({ 0: [mark, mark], 3: [mark] })} page={0} busy={false} {...calls} review={reviewed({ edges: [{ page: 0, mark: 0 }] })} />));
  expect(button(ui, 'Create redacted copy…').props.disabled).toBe(true);
});

const LIMIT = "Lines touched by a box are left out of the searchable text. Part of a word can still remain, for example on another line or in tilted text. Anything outside a box stays visible and may be searchable. Make sure each box covers the whole word.";

it('states what can remain in the text whenever the copy is to be searchable, with or without boxes to check', () => {
  for (const edges of [[], [{ page: 0, mark: 0 }]]) {
    const calls = { ...handlers(), review: reviewed({ textAvailable: true, edges }) }; let ui!: ReactTestRenderer;
    act(() => { ui = create(<RedactPanel document={source} draft={draft({ 0: [mark] })} page={0} busy={false} {...calls} />); });
    expect(text(ui)).toContain(LIMIT);
    act(() => ui.unmount());
  }
});

it('makes the copy searchable unless that is switched off, and asks about pages too large for it', () => {
  const calls = { ...handlers(), review: reviewed({ textAvailable: true, tooLarge: [2, 3], unclear: [4] }) }; let ui!: ReactTestRenderer;
  act(() => { ui = create(<RedactPanel document={source} draft={draft({ 0: [mark] })} page={0} busy={false} {...calls} />); });
  expect(box(ui, 'Make the copy searchable')!.props.checked).toBe(true);
  expect(text(ui)).toContain(SEARCHABLE_NOTE);
  expect(text(ui)).toContain('Too large to be made searchable: page 3–4.');
  expect(text(ui)).toContain('Too tilted or too dark to be made searchable safely: page 5.');
  const create_ = () => button(ui, 'Create redacted copy…');
  expect(create_().props.disabled).toBe(true);
  tick(ui, 'Leave these pages as pictures without text');
  act(() => create_().props.onClick());
  expect(calls.apply).toHaveBeenLastCalledWith([2, 3]);
  tick(ui, 'Leave these pages as pictures without text', false);
  tick(ui, 'Make the copy searchable', false);
  expect(text(ui)).not.toContain(SEARCHABLE_NOTE);
  expect(text(ui)).not.toContain(LIMIT);
  act(() => create_().props.onClick());
  expect(calls.apply).toHaveBeenLastCalledWith(null);
});

it('asks about pages that are too tilted, also when none is too large', () => {
  const calls = { ...handlers(), review: reviewed({ textAvailable: true, unclear: [0] }) }; let ui!: ReactTestRenderer;
  act(() => { ui = create(<RedactPanel document={source} draft={draft({ 0: [mark] })} page={0} busy={false} {...calls} />); });
  expect(text(ui)).not.toContain('Too large to be made searchable');
  expect(button(ui, 'Create redacted copy…').props.disabled).toBe(true);
  tick(ui, 'Leave these pages as pictures without text');
  act(() => button(ui, 'Create redacted copy…').props.onClick());
  expect(calls.apply).toHaveBeenLastCalledWith([]);
});

it('offers the copy without text as a choice of its own when recognition failed', () => {
  const calls = { ...handlers(), review: reviewed({ textAvailable: true }), textFailure: 'It took too long. (Page 2.)' }; let ui!: ReactTestRenderer;
  act(() => { ui = create(<RedactPanel document={source} draft={draft({ 0: [mark] })} page={0} busy={false} {...calls} />); });
  expect(text(ui)).toContain('The copy could not be made searchable. It took too long. (Page 2.) Nothing was saved.');
  expect(calls.apply).not.toHaveBeenCalled();
  act(() => button(ui, 'Create a copy without searchable text…').props.onClick());
  expect(calls.apply).toHaveBeenCalledExactlyOnceWith(null);
});

it('shows progress with the projected size and leaves only Cancel enabled while it runs', async () => {
  const calls = handlers(); let ui!: ReactTestRenderer;
  vi.mocked(redactionProgress).mockResolvedValue({ phase: 'pages', pagesDone: 3, pageCount: 98, bytesWritten: 5 * 1048576, projectedBytes: 160 * 1048576 });
  act(() => { ui = create(<RedactPanel document={source} draft={draft({ 0: [mark] })} page={0} busy {...calls} />); });
  expect(ui.root.findAllByType('button').every(item => item.props.disabled)).toBe(true);
  await act(async () => { await vi.advanceTimersByTimeAsync(400); });
  expect(text(ui)).toContain('Redacting: page 3 of 98 · 5 MB written, about 160 MB expected');
  expect(ui.root.findAllByType('button').filter(item => !item.props.disabled).map(item => item.children.join(''))).toEqual(['Cancel']);
  await act(async () => button(ui, 'Cancel').props.onClick());
  expect(cancelRedaction).toHaveBeenCalledOnce();
  expect(button(ui, 'Cancelling…').props.disabled).toBe(true);
  act(() => ui.update(<RedactPanel document={source} draft={draft({ 0: [mark] })} page={0} busy={false} {...calls} />));
  expect(text(ui)).not.toContain('Redacting: page');
  act(() => ui.unmount());
});

it('offers Cancel again when cancelling did not reach the job', async () => {
  const calls = handlers(); let ui!: ReactTestRenderer;
  vi.mocked(redactionProgress).mockResolvedValue({ phase: 'pages', pagesDone: 1, pageCount: 4, bytesWritten: 1, projectedBytes: null });
  vi.mocked(cancelRedaction).mockRejectedValue('unreachable');
  act(() => { ui = create(<RedactPanel document={source} draft={draft({ 0: [mark] })} page={0} busy {...calls} />); });
  await act(async () => { await vi.advanceTimersByTimeAsync(400); });
  await act(async () => button(ui, 'Cancel').props.onClick());
  expect(button(ui, 'Cancel').props.disabled).toBe(false);
  act(() => ui.unmount());
});
