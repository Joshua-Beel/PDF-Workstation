import { expect, it } from 'vitest';

const fsModule = 'node:fs';

async function css(name: string): Promise<string> {
  const { readFileSync } = await import(/* @vite-ignore */ fsModule);
  return readFileSync(new URL(name, import.meta.url), 'utf8');
}

function variables(sheet: string, selector: RegExp): Record<string, string> {
  const block = sheet.match(selector)?.[1] ?? '';
  return Object.fromEntries([...block.matchAll(/--([a-z-]+):(#[0-9a-f]{3,6})/gi)].map(match => [match[1], match[2]]));
}

function luminance(colour: string): number {
  const hex = colour.length === 4 ? [...colour.slice(1)].map(digit => digit + digit) : colour.slice(1).match(/../g)!;
  const [r, g, b] = hex.map(part => parseInt(part, 16) / 255).map(v => v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string, b: string): number {
  const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (high + 0.05) / (low + 0.05);
}

it('keeps muted, error and button text at 4.5:1 or better in both themes', async () => {
  const sheet = await css('./Workspace.module.css');
  const light = variables(sheet, /\.app\{([^}]*)\}/);
  const dark = { ...light, ...variables(sheet, /\.dark\{([^}]*)\}/) };
  for (const theme of [light, dark]) {
    for (const background of ['bg', 'panel', 'hover', 'selected']) {
      for (const text of ['text', 'muted', 'danger']) {
        expect(contrast(theme[text], theme[background]), `${theme[text]} on ${theme[background]}`).toBeGreaterThanOrEqual(4.5);
      }
    }
    expect(contrast(theme['on-blue'], theme.blue)).toBeGreaterThanOrEqual(4.5);
  }
});

it('has no 10px text and no theme-blind reds left in the shared stylesheets', async () => {
  for (const name of ['Workspace', 'PageList', 'Organizer', 'CombineDialog', 'InsertPagesDialog', 'SplitDialog', 'LargeOcrPanel', 'FillFormsDialog']) {
    const sheet = await css(`./${name}.module.css`);
    expect(sheet, name).not.toContain('font-size:10px');
    expect(sheet, name).not.toMatch(/[{;]color:#a33\b/);
  }
});

it('never puts fixed white text on the theme blue, which is light in the dark theme', async () => {
  const { readdirSync } = await import(/* @vite-ignore */ fsModule);
  const sheets = (readdirSync(new URL('.', import.meta.url)) as string[]).filter(name => name.endsWith('.module.css'));
  expect(sheets.length).toBeGreaterThan(10);
  for (const name of sheets) {
    const rules = (await css(`./${name}`)).match(/[^{}]+\{[^{}]*\}/g) ?? [];
    for (const rule of rules) {
      if (!/background:var\(--blue\)/.test(rule) || !/[{;]color:#fff\b/.test(rule)) continue;
      expect(rule, name).toMatch(/^\s*\.openButton\{/);
    }
  }
  expect(await css('./Workspace.module.css')).toContain('.dark .openButton{color:#16243a}');
});
