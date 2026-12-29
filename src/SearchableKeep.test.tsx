import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import SearchableKeepPanel, { age, SearchableKeepDialog, type SearchableKeepApi } from './SearchableKeep';
import type { SearchableKeepStatus } from './bridge';

const listeners: (() => void)[] = [];
beforeEach(() => { listeners.length = 0; vi.stubGlobal('window', { addEventListener: (_: string, listener: () => void) => listeners.push(listener), removeEventListener: vi.fn() }); });
afterEach(() => { vi.unstubAllGlobals(); });
const status = (overrides: Partial<SearchableKeepStatus> = {}): SearchableKeepStatus => ({ available: true, job: null, kept: [], keptDays: 7, ...overrides });
const api = (current: SearchableKeepStatus) => ({
  status: vi.fn().mockResolvedValue(current), resume: vi.fn().mockResolvedValue(null), pause: vi.fn().mockResolvedValue(current),
  cancel: vi.fn().mockResolvedValue(current), dismiss: vi.fn().mockResolvedValue(status()), discard: vi.fn().mockResolvedValue(status()),
}) satisfies SearchableKeepApi;
const flatten = (node: unknown): string => typeof node === 'string' ? node : Array.isArray(node) ? node.map(flatten).join('') : node && typeof node === 'object' && 'children' in node ? flatten((node as { children: unknown }).children) : '';
const text = (ui: ReactTestRenderer) => flatten(ui.toJSON());
const button = (ui: ReactTestRenderer, label: string) => ui.root.findAllByType('button').find(item => item.children.join('') === label)!;

async function mount(value: SearchableKeepApi) {
  const openCopy = vi.fn();
  let ui!: ReactTestRenderer;
  await act(async () => { ui = create(<SearchableKeepPanel refresh={0} openCopy={openCopy} api={value} now={() => 10 * 86_400_000} />); });
  return { ui, openCopy };
}

it('says nothing when there is no job and nothing is kept', async () => {
  expect((await mount(api(status()))).ui.toJSON()).toBeNull();
});

it('lists kept copies with name, age and Discard, and Continue only for a readable one', async () => {
  const calls = api(status({ kept: [
    { id: 'a', sourceName: 'scan.pdf', takenAt: 7 * 86_400, tryAgain: false },
    { id: 'b', sourceName: null, takenAt: null, tryAgain: true },
  ] }));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain('scan.pdf from 3 days ago');
  expect(text(ui)).toContain('Could not be read just now; it is kept');
  expect(ui.root.findAllByType('button').filter(item => item.children.join('') === 'Continue')).toHaveLength(1);
  await act(async () => { button(ui, 'Continue').props.onClick(); });
  expect(calls.resume).toHaveBeenCalledWith('a', null);
  await act(async () => { button(ui, 'Discard').props.onClick(); });
  expect(calls.discard).not.toHaveBeenCalled();
  await act(async () => { button(ui, 'Keep it').props.onClick(); });
  await act(async () => { button(ui, 'Discard').props.onClick(); });
  await act(async () => { button(ui, 'Discard it').props.onClick(); });
  expect(calls.discard).toHaveBeenCalledWith('a');
  expect(ui.toJSON()).toBeNull();
});

it('reports what a saved copy left without text and opens it', async () => {
  const calls = api(status({ job: { id: 'a', sourceName: 'scan.pdf', destination: 'E:/out.pdf', progress: { state: 'saved', summary: { pages: 3, withText: 2, leftOutWords: 1, notDone: [{ page: 2, reason: 'already searchable' }], notDoneCount: 1 } } } }));
  const { ui, openCopy } = await mount(calls);
  expect(text(ui)).toContain('2 of 3 pages received searchable text. No text was added to page 3 (already searchable). 1 covered or marked word was left out.');
  await act(async () => { button(ui, 'Open copy').props.onClick(); });
  expect(openCopy).toHaveBeenCalledWith('E:/out.pdf');
});

it('pauses or discards a running job', async () => {
  const calls = api(status({ job: { id: 'a', sourceName: 'scan.pdf', destination: 'E:/out.pdf', progress: { state: 'running', phase: 'reading', done: 1, total: 3 } } }));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain('Reading pages — 1 of 3 pages');
  await act(async () => { button(ui, 'Pause').props.onClick(); });
  await act(async () => { button(ui, 'Cancel and discard').props.onClick(); });
  expect(calls.cancel).not.toHaveBeenCalled();
  await act(async () => { button(ui, 'Discard it').props.onClick(); });
  expect([calls.pause.mock.calls.length, calls.cancel.mock.calls.length]).toEqual([1, 1]);
  await act(async () => { ui.unmount(); });
});

it('brings the list back after Not now, by its button and when a copy pauses', async () => {
  const kept = [{ id: 'a', sourceName: 'scan.pdf', takenAt: 0, tryAgain: false }];
  const calls = api(status({ kept }));
  const { ui, openCopy } = await mount(calls);
  await act(async () => { button(ui, 'Not now').props.onClick(); });
  expect(text(ui)).not.toContain('scan.pdf');
  await act(async () => { button(ui, 'Unfinished searchable copies (1)').props.onClick(); });
  expect(text(ui)).toContain('scan.pdf');
  await act(async () => { button(ui, 'Not now').props.onClick(); });
  calls.status.mockResolvedValue(status({ kept, job: { id: 'a', sourceName: 'scan.pdf', destination: 'E:/out.pdf', progress: { state: 'paused', reason: 'Paused.' } } }));
  await act(async () => { ui.update(<SearchableKeepPanel refresh={1} openCopy={openCopy} api={calls} now={() => 0} />); });
  expect(button(ui, 'Continue')).toBeDefined();
});

it('says why a Discard failed when nothing is left to list', async () => {
  const calls = api(status({ kept: [{ id: 'a', sourceName: 'scan.pdf', takenAt: 0, tryAgain: false }] }));
  const { ui } = await mount(calls);
  calls.discard.mockRejectedValue(new Error('Some files could not be removed.'));
  calls.status.mockResolvedValue(status());
  await act(async () => { button(ui, 'Discard').props.onClick(); });
  await act(async () => { button(ui, 'Discard it').props.onClick(); });
  expect(text(ui)).toContain('Some files could not be removed.');
  await act(async () => { button(ui, 'Close').props.onClick(); });
  expect(ui.toJSON()).toBeNull();
});

it('tells before starting what is kept, and stays open on a refusal', async () => {
  const close = vi.fn(), start = vi.fn().mockRejectedValue(new Error('Save an unlocked copy first.'));
  let ui!: ReactTestRenderer;
  await act(async () => { ui = create(<SearchableKeepDialog start={start} close={close} />, { createNodeMock: () => ({ showModal: () => {} }) }); });
  for (const said of ['not a redaction', 'Scripts and open actions', 'keeps a full copy of the document', 'after 7 days']) expect(text(ui)).toContain(said);
  await act(async () => { button(ui, 'Choose file and start').props.onClick(); });
  expect(text(ui)).toContain('Save an unlocked copy first.');
  expect(close).not.toHaveBeenCalled();
});

it('gives the age of a kept copy in days', () => {
  expect([age(null, 0), age(86_400, 86_400_000), age(0, 86_400_000)]).toEqual(['', 'from today', 'from yesterday']);
});

it('reads the list again when the window gets the focus and when the list is opened', async () => {
  const calls = api(status());
  const { ui } = await mount(calls);
  calls.status.mockResolvedValue(status({ kept: [{ id: 'a', sourceName: 'scan.pdf', takenAt: 0, tryAgain: false }] }));
  await act(async () => { listeners.forEach(listener => listener()); });
  expect(text(ui)).toContain('scan.pdf');
  await act(async () => { button(ui, 'Not now').props.onClick(); });
  calls.status.mockResolvedValue(status());
  await act(async () => { button(ui, 'Unfinished searchable copies (1)').props.onClick(); });
  expect(ui.toJSON()).toBeNull();
});

it('stays silent when the query at start fails, and tells of a failure while a copy runs', async () => {
  const silent = api(status());
  silent.status.mockRejectedValue(new Error('no answer'));
  expect((await mount(silent)).ui.toJSON()).toBeNull();

  vi.useFakeTimers();
  const running = api(status({ job: { id: 'a', sourceName: 'scan.pdf', destination: 'E:/out.pdf', progress: { state: 'running', phase: 'reading', done: 1, total: 3 } } }));
  const { ui } = await mount(running);
  running.status.mockRejectedValue(new Error('no answer'));
  await act(async () => { await vi.advanceTimersByTimeAsync(700); });
  expect(text(ui)).toContain('no answer');
  act(() => ui.unmount());
  vi.useRealTimers();
});

it('tells of a failed query once a copy has been started', async () => {
  const calls = api(status());
  calls.status.mockRejectedValue(new Error('no answer'));
  const { ui } = await mount(calls);
  expect(ui.toJSON()).toBeNull();
  await act(async () => { ui.update(<SearchableKeepPanel refresh={1} openCopy={vi.fn()} api={calls} />); });
  expect(text(ui)).toContain('no answer');
});

it('takes its own room between the top bar and the page, so it covers nothing', async () => {
  const fsModule = 'node:fs';
  const { readFileSync } = await import(/* @vite-ignore */ fsModule) as { readFileSync: (url: URL, encoding: string) => string };
  const read = (name: string) => readFileSync(new URL(name, import.meta.url), 'utf8');
  const rule = /\.panel\.panel\{([^}]*)\}/.exec(read('./SearchableKeep.module.css'))![1];
  expect(rule).toContain('position:static');
  expect(rule).not.toMatch(/position:(fixed|absolute)/);
  const app = read('./App.tsx');
  const at = app.indexOf('<SearchableKeepPanel ');
  expect(at).toBeGreaterThan(app.indexOf('className={s.globalbar}'));
  expect(at).toBeLessThan(app.indexOf('<main className={s.main}>'));
});
