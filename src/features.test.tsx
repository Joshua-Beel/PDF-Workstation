import { act, create, type ReactTestRenderer } from 'react-test-renderer';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import App from './App';
import { buildSummary, features, toolPlanned, toolWorks, workingSummary, workingTools } from './features';
import { toolGroups } from './model';

vi.mock('./bridge', () => ({ native: false, openDocument: vi.fn(), reopenDocument: vi.fn(), closeDocument: vi.fn(), editPages: vi.fn(), saveCopy: vi.fn(), createPdfFromImage: vi.fn(), documentPageLabels: vi.fn() }));
vi.mock('./Viewer', () => ({ default: () => <div /> }));

const fsModule = 'node:fs';
let ui: ReactTestRenderer | undefined;
beforeEach(() => vi.stubGlobal('window', { localStorage: { getItem: () => null, setItem: vi.fn() }, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
afterEach(() => { if (ui) act(() => ui!.unmount()); ui = undefined; vi.unstubAllGlobals(); });

it('covers every feature bullet in docs/features.md exactly once, and nothing that is not there', async () => {
  const { readFileSync } = await import(/* @vite-ignore */ fsModule);
  const doc: string = readFileSync(new URL('../docs/features.md', import.meta.url), 'utf8');
  const sections = doc.slice(doc.indexOf('## Reading and navigation'), doc.indexOf('## Release and signing status'));
  const documented = [...sections.matchAll(/^- \*\*(.+?):\*\*/gm)].map(match => match[1].replace(/ \(.*\)$/, ''));
  expect(documented.length).toBeGreaterThan(20);
  expect(features.flatMap(feature => feature.docs).sort()).toEqual(documented.sort());
});

it('names only real All tools entries', () => {
  const tools = toolGroups.flatMap(group => group.tools);
  for (const feature of features) if (feature.tool) expect(tools).toContain(feature.tool);
  expect(toolWorks('Comment', false)).toBe(true);
  expect(toolWorks('Scan & OCR', false)).toBe(false);
  expect(toolWorks('Scan & OCR', true)).toBe(true);
  expect(toolWorks('Edit a PDF', true)).toBe(false);
  expect(workingTools(true)).toMatch(/Fill forms \(supported fields only\), Fill & Sign, raster redaction and OCR$/);
  expect(workingSummary(true)).not.toContain('not available');
});

it('shows the same list on the home page, All tools, the help button and About this build', async () => {
  await act(async () => { ui = create(<App />); });
  const text = () => ui!.root.findAll(node => typeof node.type === 'string').flatMap(node => node.children.filter(child => typeof child === 'string')).join('');
  const press = (label: string) => act(async () => ui!.root.findAllByType('button').find(button => button.children.includes(label))!.props.onClick());
  const banner = () => ui!.root.findByProps({ role: 'status' }).findByType('span').children.join('');
  expect(text()).toContain(`Working now: ${workingTools(false)}`);
  await act(async () => ui!.root.findByProps({ 'aria-label': 'Build information' }).props.onClick());
  expect(banner()).toBe(buildSummary(false));
  await act(async () => ui!.root.findByProps({ 'aria-label': 'Dismiss message' }).props.onClick());
  await act(async () => ui!.root.findAllByType('button').find(button => button.props['aria-controls'] === 'app-menu')!.props.onClick());
  await press('About this build');
  expect(banner()).toBe(buildSummary(false));
  await press('All tools');
  expect(text()).toContain(workingSummary(false));
  const planned = toolGroups.flatMap(group => group.tools).filter(toolPlanned);
  expect(planned).toContain('Edit a PDF');
  expect(planned).not.toContain('Scan & OCR');
  for (const tool of toolGroups.flatMap(group => group.tools)) {
    const buttons = ui!.root.findAllByType('button').filter(button => button.findAllByType('span').some(span => span.children.includes(tool === 'Export a PDF' ? 'Export page as image' : tool)));
    expect(buttons.length, tool).toBe(planned.includes(tool) ? 0 : 1);
  }
  const list = ui!.root.findByProps({ 'aria-labelledby': 'planned-tools' });
  expect(list.type).toBe('ul');
  expect(list.findAllByType('li').map(item => item.children.join(''))).toEqual(planned);
  expect(list.findAll(node => node.type === 'button' || node.props.tabIndex !== undefined)).toEqual([]);
  expect(ui!.root.findByProps({ id: 'planned-tools' }).children).toEqual(['Planned']);
  expect(ui!.root.findAllByType('h2').map(heading => heading.children.join(''))).not.toContain('Customize');
  await act(async () => ui!.root.findByProps({ 'aria-label': 'Search tools' }).props.onChange({ target: { value: 'measure' } }));
  expect(ui!.root.findAllByType('li').map(item => item.children.join(''))).toEqual(['Measure']);
  expect(ui!.root.findAllByType('h2').map(heading => heading.children.join(''))).toEqual(['Planned']);
});
