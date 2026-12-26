import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const read = (path: string) => readFileSync(path, 'utf8');

function screens(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return screens(path);
    return entry.name.endsWith('.tsx') && !entry.name.endsWith('.test.tsx') ? [path] : [];
  });
}

/** Every `<input …>` and `<textarea …>` opening tag, braces in attribute values included. */
function fields(source: string): string[] {
  return [...source.matchAll(/<(?:input|textarea)\b/g)].map(match => {
    let end = match.index + match[0].length;
    for (let depth = 0; end < source.length && (depth > 0 || source[end] !== '>'); end += 1) {
      if (source[end] === '{') depth += 1;
      if (source[end] === '}') depth -= 1;
    }
    return source.slice(match.index, end + 1);
  });
}

describe('typed text is not kept by the webview', () => {
  it('turns general autofill off in every configured window', () => {
    const { app } = JSON.parse(read('src-tauri/tauri.conf.json')) as { app: { windows: { generalAutofillEnabled?: boolean }[] } };
    expect(app.windows.length).toBeGreaterThan(0);
    for (const window of app.windows) expect(window.generalAutofillEnabled).toBe(false);
  });

  it('turns general autofill and password autosave off in every webview the app creates', () => {
    expect(read('src-tauri/src/main.rs')).toMatch(/^[^/\n]*\.plugin\(no_autofill::plugin\(\)\)/m);
    const plugin = read('src-tauri/src/no_autofill.rs');
    expect(plugin).toContain('.on_webview_ready(');
    expect(plugin).toMatch(/^\s*settings\.SetIsGeneralAutofillEnabled\(false\)/m);
    expect(plugin).toMatch(/^\s*settings\.SetIsPasswordAutosaveEnabled\(false\)/m);
  });

  it('shows a failure in About this build', () => {
    expect(read('src-tauri/src/no_autofill.rs')).toContain('{ failed(error); }');
    expect(read('src-tauri/src/main.rs')).toContain('no_autofill::autofill_off_failed');
    expect(read('src/App.tsx')).toContain('autofillOffFailed().then(');
  });

  it('sets autocomplete off on every field that takes typed text', () => {
    const typed = screens('src').flatMap(path => fields(read(path)).map(tag => ({ path, tag })))
      .filter(({ tag }) => !/\stype="(checkbox|radio|range|color|file|button)"/.test(tag));
    expect(typed.length).toBeGreaterThan(20);
    expect(typed.filter(({ tag }) => !tag.includes('autoComplete="off"'))).toEqual([]);
  });

  it('keeps the spelling checker off the fields that can hold a signature', () => {
    const tags = ['src/FillSignLayer.tsx', 'src/FillSignPanel.tsx', 'src/SignatureDialog.tsx'].flatMap(path => fields(read(path)).filter(tag => tag.includes('type="text"')));
    expect(tags).toHaveLength(3);
    for (const tag of tags) expect(tag).toContain('spellCheck={false}');
  });
});
