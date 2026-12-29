import { expect, it } from 'vitest';
import { heldRefusal } from './heldRefusal';

const changed = 'The source PDF changed outside the app; recovery was not updated.';

it('names the discard step before the save while the refused text is still open', () => {
  expect(heldRefusal('The text box was not added.', `${changed} Save a copy of any unsaved edits, then close this tab and open the file again.`))
    .toBe(`The text box was not added. ${changed} A saved copy will not include this text: copy it if you need it, choose Discard, then save a copy of any unsaved edits, close this tab and open the file again.`);
  expect(heldRefusal('The text was not added.', 'The source PDF changed or became unavailable; recovery was not updated. Save a copy to keep your unsaved edits.'))
    .toBe('The text was not added. The source PDF changed or became unavailable; recovery was not updated. A saved copy will not include this text: copy it if you need it, choose Discard, then save a copy of any unsaved edits.');
});

it('leaves other refusals as they are', () => {
  expect(heldRefusal('The text was not added.', 'Signed or certified PDFs cannot take marks.')).toBe('The text was not added. Signed or certified PDFs cannot take marks.');
});

it('is what the text box and Fill & Sign show under refused text', async () => {
  const fsModule = 'node:fs';
  const { readFileSync } = await import(/* @vite-ignore */ fsModule) as { readFileSync: (url: URL, encoding: string) => string };
  for (const [file, what] of [['./TextBoxTool.tsx', 'The text box was not added.'], ['./FillSignTool.tsx', 'The text was not added.']]) {
    expect(readFileSync(new URL(file, import.meta.url), 'utf8')).toContain(`error: heldRefusal('${what}', String(reason))`);
  }
});

it('still recognises the sentences the native side builds', async () => {
  const fsModule = 'node:fs';
  const { readFileSync } = await import(/* @vite-ignore */ fsModule) as { readFileSync: (url: URL, encoding: string) => string };
  const service = readFileSync(new URL('../src-tauri/src/service.rs', import.meta.url), 'utf8');
  const source = /fn source_refusal\([\s\S]*?\n}/.exec(service)![0];
  const [, there, gone] = /is_file\(\) \{ "([^"]+)" \} else \{ "([^"]+)" \};/.exec(source)!;
  const format = /format!\("([^"]+)"\)/.exec(source)![1];
  const whats = [...service.matchAll(/source_refusal\("([^"]+)"/g)].map(match => match[1]);
  expect(whats.length).toBeGreaterThan(0);
  for (const what of whats) for (const next of [there, gone]) {
    const shown = heldRefusal('The text was not added.', format.replace('{what}', what).replace('{next}', next));
    expect(shown).toContain('choose Discard, then save a copy');
    expect(shown.includes('open the file again')).toBe(next === there);
  }
});
