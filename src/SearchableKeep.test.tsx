import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { expect, it, vi } from 'vitest';
import SearchableKeepPanel, { age, SearchableKeepDialog, type SearchableKeepApi } from './SearchableKeep';
import type { SearchableKeepStatus } from './bridge';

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
  expect(calls.discard).toHaveBeenCalledWith('a');
  expect(ui.toJSON()).toBeNull();
});

it('reports what a saved copy left without text and opens it', async () => {
  const calls = api(status({ job: { id: 'a', sourceName: 'scan.pdf', destination: 'E:/out.pdf', progress: { state: 'saved', summary: { pages: 3, withText: 2, leftOutWords: 1, notDone: [{ page: 2, reason: 'already searchable' }], notDoneCount: 1 } } } }));
  const { ui, openCopy } = await mount(calls);
  expect(text(ui)).toContain('2 of 3 pages received searchable text. No text was added to page 3 (already searchable). 1 covered or marked words were left out.');
  await act(async () => { button(ui, 'Open copy').props.onClick(); });
  expect(openCopy).toHaveBeenCalledWith('E:/out.pdf');
});

it('pauses or discards a running job', async () => {
  const calls = api(status({ job: { id: 'a', sourceName: 'scan.pdf', destination: 'E:/out.pdf', progress: { state: 'running', phase: 'reading', done: 1, total: 3 } } }));
  const { ui } = await mount(calls);
  expect(text(ui)).toContain('Reading pages — 1 of 3 pages');
  await act(async () => { button(ui, 'Pause').props.onClick(); });
  await act(async () => { button(ui, 'Cancel and discard').props.onClick(); });
  expect([calls.pause.mock.calls.length, calls.cancel.mock.calls.length]).toEqual([1, 1]);
  await act(async () => { ui.unmount(); });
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
