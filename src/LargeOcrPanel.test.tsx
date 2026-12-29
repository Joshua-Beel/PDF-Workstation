import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, expect, it, vi } from 'vitest';
import LargeOcrPanel, { fileName, partRange, pauseText, timeLeft, type LargeOcrApi } from './LargeOcrPanel';
import type { LargeOcrJob, LargeOcrStatus } from './bridge';

const job = (overrides: Partial<LargeOcrJob> = {}, progress: Partial<LargeOcrJob['progress']> = {}): LargeOcrJob => ({
  job: 'abc', sourceName: 'big.pdf', destination: 'E:/out/big-searchable.pdf', running: true, pauseReason: null, report: [], interrupted: false, discardOnly: false, partsUnknown: false, parts: [],
  progress: { state: 'running', pagesDone: 411, pageCount: 1000, workers: 4, issues: 0, bytesWritten: 1, projectedBytes: null, sizeWarning: false, secondsLeft: 300, inParts: false, part: 1, ...progress },
  ...overrides,
});
const status = (value: LargeOcrJob | null, leftover: LargeOcrStatus['leftover'] = null): LargeOcrStatus => ({ available: true, reason: null, maxPages: 10_000, job: value, leftover });
const api = (current: LargeOcrStatus): LargeOcrApi & { [key: string]: ReturnType<typeof vi.fn> } => ({
  status: vi.fn().mockResolvedValue(current), pause: vi.fn().mockResolvedValue(current), cancel: vi.fn().mockResolvedValue(status(null)),
  resume: vi.fn().mockResolvedValue(current), dismiss: vi.fn().mockResolvedValue(status(null)), relocate: vi.fn().mockResolvedValue(null),
  closeLeftover: vi.fn().mockResolvedValue(status(null)), saveInParts: vi.fn().mockResolvedValue(current),
});
const flatten = (node: unknown): string => typeof node === 'string' ? node : Array.isArray(node) ? node.map(flatten).join('') : node && typeof node === 'object' && 'children' in node ? flatten((node as { children: unknown }).children) : '';
const text = (ui: ReactTestRenderer) => flatten(ui.toJSON());
const button = (ui: ReactTestRenderer, label: string) => ui.root.findAllByType('button').find(item => item.children.join('') === label)!;

afterEach(() => { vi.useRealTimers(); });

async function mount(value: LargeOcrApi, document: { id: number; revision: number } | null = { id: 3, revision: 9 }) {
  const openCopy = vi.fn();
  let ui!: ReactTestRenderer;
  await act(async () => { ui = create(<LargeOcrPanel document={document} refresh={0} openCopy={openCopy} api={value} />); });
  return { ui, openCopy };
}

it('renders nothing without a job', async () => {
  const { ui } = await mount(api(status(null)));
  expect(ui.toJSON()).toBeNull();
});

it('shows progress, pauses, and asks before cancelling', async () => {
  const calls = api(status(job()));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain('Page 412 of 1,000');
  expect(text(ui)).toContain('about 5 minutes left');
  await act(async () => { button(ui, 'Pause').props.onClick(); });
  expect(calls.pause).toHaveBeenCalledOnce();
  await act(async () => { button(ui, 'Cancel').props.onClick(); });
  expect(calls.cancel).not.toHaveBeenCalled();
  expect(text(ui)).toContain('finished pages will be discarded');
  await act(async () => { button(ui, 'Cancel OCR').props.onClick(); });
  expect(calls.cancel).toHaveBeenCalledOnce();
});

it('says Pausing until the job has stopped', async () => {
  vi.useFakeTimers();
  const calls = api(status(job()));
  const { ui } = await mount(calls);
  await act(async () => { button(ui, 'Pause').props.onClick(); });
  await act(async () => { await vi.advanceTimersByTimeAsync(1500); });
  expect(button(ui, 'Pausing…').props.disabled).toBe(true);
  expect(flatten(ui.root.findByProps({ role: 'status' }).children)).toBe('Pausing…');
  vi.mocked(calls.status).mockResolvedValue(status(job({ running: false, pauseReason: { kind: 'user' } }, { state: 'paused' })));
  await act(async () => { await vi.advanceTimersByTimeAsync(500); });
  expect(button(ui, 'Resume')).toBeDefined();
  vi.mocked(calls.status).mockResolvedValue(status(job()));
  await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
  expect(button(ui, 'Pause').props.disabled).toBe(false);
});

it('offers Pause again when the pause request fails', async () => {
  const calls = api(status(job()));
  vi.mocked(calls.pause).mockRejectedValue(new Error('no answer'));
  const { ui } = await mount(calls);
  await act(async () => { button(ui, 'Pause').props.onClick(); });
  expect(button(ui, 'Pause').props.disabled).toBe(false);
  expect(text(ui)).toContain('no answer');
});

it('warns about a projected size over 1 GiB and offers to save in parts while running', async () => {
  const calls = api(status(job({}, { sizeWarning: true })));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain('larger than 1 GiB');
  await act(async () => { button(ui, 'Save in parts').props.onClick(); });
  expect(calls.saveInParts).toHaveBeenCalledWith('abc', null, null);
});

it('says when a running job is saving in parts', async () => {
  const { ui } = await mount(api(status(job({}, { inParts: true, part: 3 }))));
  expect(text(ui)).toContain('Saving in parts of up to 1 GiB each; writing part 3.');
  expect(ui.root.findAllByType('button').map(item => item.children.join(''))).not.toContain('Save in parts');
});

it('offers Save in parts when paused at the size cap, with the open document', async () => {
  const paused = job({ running: false, pauseReason: { kind: 'sizeLimit' } }, { state: 'paused', pagesDone: 3021, pageCount: 9000 });
  const calls = api(status(paused));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain('page 3,021 of 9,000');
  expect(text(ui)).toContain('(part 1 of N)');
  expect(ui.root.findAllByType('button').map(item => item.children.join(''))).toEqual(['Save in parts', 'Discard progress']);
  await act(async () => { button(ui, 'Save in parts').props.onClick(); });
  expect(calls.saveInParts).toHaveBeenCalledWith('abc', 3, 9);
  const { ui: closed } = await mount(api(status(paused)), null);
  expect(button(closed, 'Save in parts').props.disabled).toBe(true);
});

it('shows parts already saved on a paused job and confirms before discarding the rest', async () => {
  const paused = job({ running: false, pauseReason: { kind: 'publish', message: '"big (part 2 of 3).pdf" already exists' }, parts: [
    { path: 'E:\\out\\big (part 1 of 3).pdf', firstPage: 0, pages: 412, bytes: 1_000 },
  ] }, { state: 'paused', pagesDone: 818, pageCount: 818, inParts: true, part: 3 });
  const calls = api(status(paused));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain('Already saved:');
  expect(text(ui)).toContain('big (part 1 of 3).pdf — pages 1–412');
  expect(ui.root.findAllByType('button').map(item => item.children.join(''))).not.toContain('Save elsewhere…');
  await act(async () => { button(ui, 'Discard progress').props.onClick(); });
  expect(calls.cancel).not.toHaveBeenCalled();
  expect(text(ui)).toContain('will stay as an incomplete set: big (part 1 of 3).pdf');
  await act(async () => { button(ui, 'Discard anyway').props.onClick(); });
  expect(calls.cancel).toHaveBeenCalledWith('abc', true);
});

it('discards a paused job with nothing saved without asking', async () => {
  const calls = api(status(job({ running: false }, { state: 'paused' })));
  const { ui } = await mount(calls);
  await act(async () => { button(ui, 'Discard progress').props.onClick(); });
  expect(calls.cancel).toHaveBeenCalledWith('abc', false);
});

it('lists each saved part with its page range and opens any part', async () => {
  const saved = job({ running: false, parts: [
    { path: 'E:\\out\\big (part 1 of 3).pdf', firstPage: 0, pages: 412, bytes: 1_000 },
    { path: 'E:\\out\\big (part 2 of 3).pdf', firstPage: 412, pages: 405, bytes: 1_000 },
    { path: 'E:\\out\\big (part 3 of 3).pdf', firstPage: 817, pages: 1, bytes: 1_000 },
  ] }, { state: 'published', pagesDone: 818, pageCount: 818, inParts: true, part: 3 });
  const { ui, openCopy } = await mount(api(status(saved)));
  expect(text(ui)).toContain('Saved in 3 parts (818 pages)');
  expect(text(ui)).toContain('big (part 1 of 3).pdf — pages 1–412');
  expect(text(ui)).toContain('big (part 2 of 3).pdf — pages 413–817');
  expect(text(ui)).toContain('big (part 3 of 3).pdf — page 818');
  await act(async () => { button(ui, 'Open part 2').props.onClick(); });
  expect(openCopy).toHaveBeenCalledWith('E:\\out\\big (part 2 of 3).pdf');
  expect(fileName('E:/a/b.pdf')).toBe('b.pdf');
  expect(partRange({ path: '', firstPage: 9, pages: 2, bytes: 0 })).toBe('pages 10–11');
});

it('resumes a paused job with the open document and offers discard', async () => {
  const paused = job({ running: false, pauseReason: { kind: 'engineFailing', message: '5 pages in a row could not be read' } }, { state: 'paused', pagesDone: 640 });
  const calls = api(status(paused));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain('5 pages in a row could not be read');
  await act(async () => { button(ui, 'Resume').props.onClick(); });
  expect(calls.resume).toHaveBeenCalledWith('abc', 3, 9);
  expect(text(ui)).toContain('The copy will be saved as E:/out/big-searchable.pdf.');
  await act(async () => { button(ui, 'Save elsewhere…').props.onClick(); });
  expect(calls.relocate).toHaveBeenCalledWith('abc', 3, 9);
  await act(async () => { button(ui, 'Discard progress').props.onClick(); });
  expect(calls.cancel).toHaveBeenCalledOnce();
});

it('says when a discard could not remove everything, and lets it be tried again', async () => {
  const message = 'Some files of this OCR job could not be removed.';
  const calls = api(status(job({ running: false, pauseReason: { kind: 'user' } }, { state: 'paused' })));
  vi.mocked(calls.cancel).mockRejectedValueOnce(message);
  const { ui } = await mount(calls);
  vi.mocked(calls.status).mockResolvedValue(status(job({ running: false, interrupted: true, pauseReason: { kind: 'publish', message } }, { state: 'paused', pagesDone: 0 })));
  await act(async () => { button(ui, 'Discard progress').props.onClick(); });
  expect(ui.root.findByProps({ role: 'alert' }).children.join('')).toBe(message);
  await act(async () => { button(ui, 'Discard progress').props.onClick(); });
  expect(calls.cancel).toHaveBeenCalledTimes(2);
  expect(ui.toJSON()).toBeNull();
});

it('says where a temporary copy is left, with or without a job, and asks how to close that', async () => {
  const leftover = { folders: ['a1', 'b2'], message: 'A temporary copy could not be removed and is still at E:/out/.tmpAB12cd.' };
  for (const [shown, answer, stop] of [[null, 'Stop trying', true], [job({ running: false }, { state: 'published' }), 'Keep trying', false]] as const) {
    const calls = api(status(shown, leftover));
    const { ui } = await mount(calls);
    expect(ui.root.findByProps({ role: 'alert' }).children.join('')).toBe(leftover.message);
    await act(async () => { button(ui, 'Close message').props.onClick(); });
    expect(text(ui)).toContain('it then tries again each time it starts. If you stop that, the file stays where it is, if it still exists');
    expect(calls.closeLeftover).not.toHaveBeenCalled();
    await act(async () => { button(ui, answer).props.onClick(); });
    expect(calls.closeLeftover).toHaveBeenCalledWith(['a1', 'b2'], stop);
    expect(ui.toJSON()).toBeNull();
  }
});

it('says that a full disk kept a job from starting', async () => {
  const { ui } = await mount(api(status(job({ running: false, discardOnly: true, pauseReason: { kind: 'disk', message: 'There is not enough space on the disk.' } }, { state: 'paused', pagesDone: 0 }))));
  expect(text(ui)).toContain('OCR could not start: its files could not be written (There is not enough space on the disk.). Free some space');
  expect(ui.root.findAllByType('button').map(item => item.children.join(''))).toEqual(['Discard progress']);
});

it('offers only Discard for what is left of a job, and only once while it is at work', async () => {
  const message = 'Some files of an OCR job are left over.';
  const calls = api(status(job({ running: false, discardOnly: true, pauseReason: { kind: 'publish', message } }, { state: 'paused', pagesDone: 0 })));
  let finish!: (value: LargeOcrStatus) => void;
  vi.mocked(calls.cancel).mockReturnValue(new Promise(resolve => { finish = resolve; }));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain(message);
  expect(text(ui)).not.toContain('will be saved as');
  expect(ui.root.findAllByType('button').map(item => item.children.join(''))).toEqual(['Discard progress']);
  await act(async () => { button(ui, 'Discard progress').props.onClick(); });
  expect(button(ui, 'Discarding…').props.disabled).toBe(true);
  vi.mocked(calls.status).mockResolvedValue(status(null));
  await act(async () => { finish(status(null)); });
  expect(ui.toJSON()).toBeNull();
});

it('holds Resume and Save elsewhere while a discard is at work', async () => {
  const calls = api(status(job({ running: false }, { state: 'paused' })));
  vi.mocked(calls.cancel).mockReturnValue(new Promise(() => {}));
  const { ui } = await mount(calls);
  await act(async () => { button(ui, 'Discard progress').props.onClick(); });
  for (const label of ['Resume', 'Save elsewhere…', 'Discarding…']) expect(button(ui, label).props.disabled).toBe(true);
});

it('asks before a discard when it cannot tell which parts are saved', async () => {
  const calls = api(status(job({ running: false, partsUnknown: true }, { state: 'paused' })));
  const { ui } = await mount(calls);
  await act(async () => { button(ui, 'Discard progress').props.onClick(); });
  expect(calls.cancel).not.toHaveBeenCalled();
  expect(text(ui)).toContain('Parts that are already saved will stay as an incomplete set.');
  await act(async () => { button(ui, 'Discard anyway').props.onClick(); });
  expect(calls.cancel).toHaveBeenCalledWith('abc', true);
});

it('cannot resume without an open document', async () => {
  const { ui } = await mount(api(status(job({ running: false, interrupted: true }, { state: 'paused' }))), null);
  expect(button(ui, 'Resume').props.disabled).toBe(true);
  expect(text(ui)).toContain('when PDF Workstation closed');
});

it('lists unread and reduced pages when the copy is saved, and opens it', async () => {
  const saved = job({ running: false, report: [
    { page: 36, outcome: 'imageOnly', issue: 'timedOut', reducedResolution: false, droppedWords: 0 },
    { page: 87, outcome: 'placeholder', issue: 'renderFailed', reducedResolution: false, droppedWords: 0 },
    { page: 200, outcome: 'text', issue: 'none', reducedResolution: true, droppedWords: 0 },
  ] }, { state: 'published', pagesDone: 1000 });
  const { ui, openCopy } = await mount(api(status(saved)));
  expect(text(ui)).toContain('998 of 1,000 pages have searchable text');
  expect(text(ui)).toContain('page 37 (timed out)');
  expect(text(ui)).toContain('page 88 (could not be displayed and is blank in the copy)');
  expect(text(ui)).toContain('page 201 (reduced resolution)');
  await act(async () => { button(ui, 'Open copy').props.onClick(); });
  expect(openCopy).toHaveBeenCalledWith('E:/out/big-searchable.pdf');
});

it('words time left and pause reasons plainly', () => {
  expect(timeLeft(null)).toBe('');
  expect(timeLeft(20)).toBe('less than a minute left');
  expect(timeLeft(61)).toBe('about 1 minute left');
  expect(timeLeft(4 * 3600)).toBe('about 4 hours left');
  expect(pauseText({ kind: 'sizeLimit' }, job())).toContain('larger than 1 GiB');
  expect(pauseText({ kind: 'disk', message: 'There is not enough space on the disk.' }, job())).toContain('Free some space');
});
