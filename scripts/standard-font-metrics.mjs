// Generates src-tauri/src/annotation_font_tables.rs: the WinAnsi advance widths, glyph boxes and ascenders of the 12
// Latin standard fonts, from Adobe's Core 14 AFM files. The AFM files are not in the repository; this script accepts
// only files that match the SHA-256 values below, and never changes a value.
//   node scripts/standard-font-metrics.mjs --fetch <folder>            download the pinned AFM files (network)
//   node scripts/standard-font-metrics.mjs --afm <folder>              write the tables
//   node scripts/standard-font-metrics.mjs --afm <folder> --check      fail unless the checked-in tables match
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const source = {
  repository: 'https://github.com/apache/pdfbox',
  commit: '804cc824f1a19bcce85a3d0d60a8f10e98188e52',
  tag: '3.0.5',
  folder: 'pdfbox/src/main/resources/org/apache/pdfbox/resources/afm',
};

export const fonts = [
  { name: 'Helvetica', sha256: '5654761eab868ccb3080122accf13b4fb79edf37af09e1c57a881c35c334ee03' },
  { name: 'Helvetica-Bold', sha256: '59ac93091bc7e76eb6baf60210526a4df88fe107dd5e13eb0ae70c9fc6d91fb9' },
  { name: 'Helvetica-Oblique', sha256: '8c00ac46ca5963df22d4fc1153ea1246c8778475820378640c8d54d4fd3a46fe' },
  { name: 'Helvetica-BoldOblique', sha256: '1f848276efd76c0e5020ef98ccb459005f5a022f56cb8579e52c98e33ffab03b' },
  { name: 'Times-Roman', sha256: 'b6dbde33196ff61f051f8468fb81a0dece63997a80b7fba058e8295f49480026' },
  { name: 'Times-Bold', sha256: '37efa084183acfb06f45ad73bd75f6dd09b20d1e498c66ce1b9aa72b00db4ac7' },
  { name: 'Times-Italic', sha256: '2f34d3bc49530532daa690aec165b68368162d4c27d24fbe6a3fb24aae49a74a' },
  { name: 'Times-BoldItalic', sha256: '1bf83cee5300d4de1ce90681a2a2d70fd1876c664e91c1c4c6b6b5b12873b6da' },
  { name: 'Courier', sha256: 'e72833dda79161e3aaf385adfeb59c61c89a4a3e184f27d21c178056eea30e17' },
  { name: 'Courier-Bold', sha256: '1e86f0a949e316c08df32adc2fc2e2a92ed9902ffd54e3516e5a66a32db856da' },
  { name: 'Courier-Oblique', sha256: '9e3494b4abb127a6586c095a377924514dd6956973f8f3b0bd7d6d00fcc89ea6' },
  { name: 'Courier-BoldOblique', sha256: 'e1349f5f306b16338972eaf7f43d7913535cc075a15189b5f3efc841aee3d02e' },
];

/** SHA-256 of the generated file with LF line ends: an offline check that nobody edited the tables by hand. */
export const tablesSha256 = '04bb933cbb32df34bedcaa2688babd8c0278f529106b1259115bdb412c787513';
export const tablesPath = 'src-tauri/src/annotation_font_tables.rs';

/** Glyph names of WinAnsiEncoding (ISO 32000-1 annex D.2) from code 0x20; '-' marks an unassigned code. */
export const winAnsiNames = `space exclam quotedbl numbersign dollar percent ampersand quotesingle parenleft parenright asterisk plus comma hyphen period slash
zero one two three four five six seven eight nine colon semicolon less equal greater question
at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore
grave a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde -
Euro - quotesinglbase florin quotedblbase ellipsis dagger daggerdbl circumflex perthousand Scaron guilsinglleft OE - Zcaron -
- quoteleft quoteright quotedblleft quotedblright bullet endash emdash tilde trademark scaron guilsinglright oe - zcaron Ydieresis
space exclamdown cent sterling currency yen brokenbar section dieresis copyright ordfeminine guillemotleft logicalnot hyphen registered macron
degree plusminus twosuperior threesuperior acute mu paragraph periodcentered cedilla onesuperior ordmasculine guillemotright onequarter onehalf threequarters questiondown
Agrave Aacute Acircumflex Atilde Adieresis Aring AE Ccedilla Egrave Eacute Ecircumflex Edieresis Igrave Iacute Icircumflex Idieresis
Eth Ntilde Ograve Oacute Ocircumflex Otilde Odieresis multiply Oslash Ugrave Uacute Ucircumflex Udieresis Yacute Thorn germandbls
agrave aacute acircumflex atilde adieresis aring ae ccedilla egrave eacute ecircumflex edieresis igrave iacute icircumflex idieresis
eth ntilde ograve oacute ocircumflex otilde odieresis divide oslash ugrave uacute ucircumflex udieresis yacute thorn ydieresis`.split(/\s+/);
if (winAnsiNames.length !== 224) throw new Error(`WinAnsi needs 224 names, found ${winAnsiNames.length}`);

export const sha256 = data => createHash('sha256').update(data).digest('hex');

/** One AFM file as the values the tables hold; refuses a file that is not the pinned one. */
export function readAfm(font, bytes) {
  if (sha256(bytes) !== font.sha256) throw new Error(`${font.name}.afm does not match its pinned SHA-256.`);
  const text = bytes.toString('latin1');
  const line = pattern => { const found = text.match(pattern); if (!found) throw new Error(`${font.name}.afm: missing ${pattern}`); return found[1].trim(); };
  if (line(/^FontName (.+)$/m) !== font.name) throw new Error(`${font.name}.afm names another font.`);
  const glyphs = new Map();
  for (const [, width, name, box] of text.matchAll(/^C -?\d+ ; WX (\d+) ; N (\S+) ; B (-?\d+ -?\d+ -?\d+ -?\d+) ;/gm)) glyphs.set(name, { width: Number(width), box: box.split(' ').map(Number) });
  if (glyphs.size !== Number(line(/^StartCharMetrics (\d+)$/m))) throw new Error(`${font.name}.afm: unread glyph lines.`);
  const codes = Array.from({ length: 256 }, (_, code) => {
    const name = code < 0x20 ? '-' : winAnsiNames[code - 0x20];
    if (name === '-') return { width: 0, box: [0, 0, 0, 0] };
    const glyph = glyphs.get(name);
    if (!glyph || glyph.width === 0) throw new Error(`${font.name}.afm has no usable glyph ${name}.`);
    return glyph;
  });
  return { copyright: line(/^Comment (Copyright .+)$/m), ascender: Number(line(/^Ascender (-?\d+)$/m)), codes };
}

const rows = (values, size) => Array.from({ length: Math.ceil(values.length / size) }, (_, row) => `        ${values.slice(row * size, (row + 1) * size).join(', ')},`).join('\n');

/** The generated Rust source; `read(name)` returns the bytes of `<name>.afm`. */
export function generateTables(read) {
  const tables = fonts.map(font => {
    const { copyright, ascender, codes } = readAfm(font, read(font.name));
    return `
/// ${font.name}.afm: ${copyright}
/// Metrics extracted from the AFM file, values unchanged; the notice is in THIRD-PARTY-NOTICES.txt.
/// AFM file SHA-256 ${font.sha256}.
pub(super) static ${font.name.toUpperCase().replace('-', '_')}: FontMetrics = FontMetrics {
    ascender: ${ascender},
    widths: [
${rows(codes.map(code => code.width), 16)}
    ],
    boxes: [
${rows(codes.map(code => `[${code.box.join(', ')}]`), 8)}
    ],
};
`;
  });
  return `//! Generated by scripts/standard-font-metrics.mjs; do not edit. WinAnsi advance widths, glyph boxes (left, bottom,
//! right, top) and ascenders of the 12 Latin standard fonts, in 1/1000 of the font size, extracted from Adobe's Core
//! 14 AFM files. The AFM files are not included. Source: ${source.repository}, tag ${source.tag},
//! commit ${source.commit},
//! folder ${source.folder}.
use super::FontMetrics;
${tables.join('')}`;
}

async function main() {
  const root = join(dirname(fileURLToPath(import.meta.url)), '..');
  const option = name => { const at = process.argv.indexOf(name); return at < 0 ? undefined : process.argv[at + 1]; };
  const fetchTo = option('--fetch');
  if (fetchTo) {
    mkdirSync(fetchTo, { recursive: true });
    for (const font of fonts) {
      const url = `${source.repository.replace('github.com', 'raw.githubusercontent.com')}/${source.commit}/${source.folder}/${font.name}.afm`;
      const response = await fetch(url);
      if (!response.ok) throw new Error(`Cannot retrieve ${url}: HTTP ${response.status}`);
      const bytes = Buffer.from(await response.arrayBuffer());
      readAfm(font, bytes);
      writeFileSync(join(fetchTo, `${font.name}.afm`), bytes);
    }
    console.log(`Retrieved ${fonts.length} AFM files; every SHA-256 matches.`);
    return;
  }
  const folder = option('--afm');
  if (!folder) throw new Error('Use --fetch <folder>, or --afm <folder> [--check].');
  const generated = generateTables(name => readFileSync(join(folder, `${name}.afm`)));
  const path = join(root, tablesPath);
  if (process.argv.includes('--check')) {
    if (!existsSync(path) || readFileSync(path, 'utf8').replace(/\r\n/g, '\n') !== generated) throw new Error(`${tablesPath} does not match the AFM files.`);
    console.log(`${tablesPath} matches the ${fonts.length} pinned AFM files.`);
  } else {
    writeFileSync(path, generated, 'utf8');
    console.log(`Wrote ${tablesPath}; LF SHA-256 ${sha256(generated)}`);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) await main();
