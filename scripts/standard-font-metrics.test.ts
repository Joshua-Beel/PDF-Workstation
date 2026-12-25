import { readFileSync } from 'node:fs';
import { getDocument, OPS } from 'pdfjs-dist/legacy/build/pdf.mjs';
import { describe, expect, it } from 'vitest';
import { fonts, readAfm, sha256, source, tablesPath, tablesSha256, winAnsiNames } from './standard-font-metrics.mjs';

const generated = readFileSync(tablesPath, 'utf8').replace(/\r\n/g, '\n');
const tables = [...generated.matchAll(/^\/\/\/ (\S+)\.afm: (.+)\n(?:\/\/\/ .+\n)*?\/\/\/ AFM file SHA-256 ([0-9a-f]{64})\.\npub\(super\) static \w+: FontMetrics = FontMetrics \{\n {4}ascender: (\d+),\n {4}widths: \[([^\]]+)\],\n {4}boxes: \[([\s\S]*?)\n {4}\],?\n/gm)]
  .map(([, name, copyright, hash, ascender, widths, boxes]) => ({
    name, copyright, hash, ascender: Number(ascender), widths: widths.split(',').map(value => value.trim()).filter(Boolean).map(Number),
    boxes: [...boxes.matchAll(/\[([^\]]+)\]/g)].map(([, box]) => box.split(',').map(Number)),
  }));

/** The widths pdf.js gives one line per string, set at 1000 units in a standard font with no /Widths in the file. */
async function pdfjsWidths(font: string, strings: string[]): Promise<number[]> {
  const content = `BT /F1 1000 Tf\n${strings.map(string => `1 0 0 1 0 0 Tm <${string}> Tj`).join('\n')}\nET`;
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 5000 5000] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>',
    `<< /Length ${content.length} >>\nstream\n${content}\nendstream`,
    `<< /Type /Font /Subtype /Type1 /BaseFont /${font} /Encoding /WinAnsiEncoding >>`,
  ];
  let pdf = '%PDF-1.7\n';
  const offsets = objects.map((object, index) => { const at = pdf.length; pdf += `${index + 1} 0 obj\n${object}\nendobj\n`; return at; });
  const start = pdf.length;
  pdf += `xref\n0 6\n0000000000 65535 f \n${offsets.map(at => `${String(at).padStart(10, '0')} 00000 n \n`).join('')}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n${start}\n%%EOF\n`;
  const task = getDocument({ data: new TextEncoder().encode(pdf), isEvalSupported: false, disableFontFace: true, useSystemFonts: false, stopAtErrors: true });
  try {
    const page = await (await task.promise).getPage(1);
    const { fnArray, argsArray } = await page.getOperatorList();
    // Every showText operation carries its glyphs with the width pdf.js advances by.
    return argsArray.flatMap((args, index) => fnArray[index] === OPS.showText ? [(args[0] as { width?: number }[]).reduce((sum, glyph) => sum + (glyph.width ?? 0), 0)] : []);
  } finally { await task.destroy(); }
}

describe('the standard font metrics compiled into the app', () => {
  it('are the generated file, one table per pinned AFM file, each with its Adobe copyright line', () => {
    expect(sha256(generated)).toBe(tablesSha256);
    expect(tables.map(table => [table.name, table.hash])).toEqual(fonts.map(font => [font.name, font.sha256]));
    expect(generated).toContain(source.commit);
    const notice = readFileSync('scripts/notice-supplements/adobe-core14-afm-NOTICE.txt', 'utf8');
    for (const table of tables) {
      expect(notice).toContain(`${table.name}.afm: ${table.copyright}\n`);
      expect(table.widths).toHaveLength(256);
    }
  });

  it('refuses an AFM file that is not the pinned one', () => {
    expect(() => readAfm(fonts[0], Buffer.from('StartFontMetrics 4.1\nFontName Helvetica\n'))).toThrow('pinned SHA-256');
  });

  it.each(fonts.map(font => font.name))('%s has the widths pdf.js uses, at every WinAnsi code', async name => {
    const table = tables.find(candidate => candidate.name === name)!;
    const codes = winAnsiNames.flatMap((glyph, index) => glyph === '-' ? [] : [index + 0x20]);
    expect(codes).toHaveLength(218);
    const widths = await pdfjsWidths(name, codes.map(code => code.toString(16).padStart(2, '0')));
    expect(widths).toEqual(codes.map(code => table.widths[code]));
  });

  it.each(fonts.map(font => font.name))('%s has a sound glyph box at every WinAnsi code that draws', name => {
    const { boxes, widths, ascender } = tables.find(candidate => candidate.name === name)!;
    expect(boxes).toHaveLength(256);
    // Adobe gives no box to the space, the euro sign and the no-break space; unassigned codes have no width either.
    expect(boxes.flatMap((box, code) => widths[code] > 0 && box.every(value => value === 0) ? [code] : [])).toEqual([0x20, 0x80, 0xa0]);
    for (const [code, [left, bottom, right, top]] of boxes.entries()) {
      if (widths[code] === 0) expect([left, bottom, right, top]).toEqual([0, 0, 0, 0]);
      else if (![0x20, 0x80, 0xa0].includes(code)) {
        expect(left < right && bottom < top, `code ${code}`).toBe(true);
        expect(left > -250 && right < widths[code] + 300 && bottom > -300 && top < 1000, `code ${code}`).toBe(true);
      }
    }
    // The ascender is about the height of d; capitals stand on the baseline, and an accent only adds height.
    expect(Math.abs(boxes[0x64][3] - ascender)).toBeLessThanOrEqual(20);
    expect(boxes[0x48][1]).toBe(0);
    for (const [plain, accented] of [[0x45, 0xc9], [0x65, 0xe9], [0x6f, 0xf6]]) expect(boxes[accented][3]).toBeGreaterThan(boxes[plain][3]);
  });

  it('gives Helvetica the widths the form fields already use', () => {
    const forms = readFileSync('src-tauri/src/forms.rs', 'utf8');
    const values = (name: string) => forms.match(new RegExp(`const ${name}: \\[u16; \\d+\\] = \\[([^\\]]+)\\]`))![1].split(',').map(Number);
    const helvetica = tables[0].widths;
    expect(values('WIDTHS')).toEqual(helvetica.slice(0x20, 0x7f));
    expect(values('LATIN1_WIDTHS')).toEqual(helvetica.slice(0xa0));
  });
});
