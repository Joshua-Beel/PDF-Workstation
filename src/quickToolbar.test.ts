import { expect, it } from 'vitest';

it('keeps the quick toolbar inside the page area, where it scrolls, and never lets focus scroll the app frame', async () => {
  const fsModule = 'node:fs';
  const { readFileSync } = await import(/* @vite-ignore */ fsModule) as { readFileSync: (url: URL, encoding: string) => string };
  const css = readFileSync(new URL('./Workspace.module.css', import.meta.url), 'utf8');
  const rule = (selector: string) => new RegExp(`(?:^|\\})\\${selector}\\{([^}]*)\\}`, 'm').exec(css)![1];
  expect(rule('.app')).toContain('overflow:clip');
  const toolbar = rule('.quickToolbar');
  expect(toolbar).toMatch(/max-height:calc\(100% - \d+px\)/);
  expect(toolbar).toContain('overflow:hidden auto');
  expect(css).toContain('.quickToolbar>*{flex-shrink:0}');
});
