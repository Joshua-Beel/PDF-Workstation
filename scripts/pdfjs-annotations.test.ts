// Independent-reader check (annotation interchange design F1, slice P2-5): pdf.js, a second PDF reader with
// its own parser, reads the annotations this app writes and the other apps' annotations it keeps. It reads only
// the committed synthetic fixtures under src-tauri/tests/fixtures/annotations (written by the Rust test
// `write_interchange_fixtures`), never real work PDFs. Dev-only: pdfjs-dist is a devDependency and is not shipped.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { getDocument } from 'pdfjs-dist/legacy/build/pdf.mjs';

type Annotation = { subtype: string; id: string; rect: number[]; contentsObj?: { str: string }; titleObj?: { str: string }; quadPoints?: ArrayLike<number>; popupRef?: string | null; inReplyTo?: string; url?: string; creationDate?: string | null; modificationDate?: string | null };

const fixture = (name: string) => new Uint8Array(readFileSync(join(import.meta.dirname, '..', 'src-tauri', 'tests', 'fixtures', 'annotations', name)));

async function annotations(name: string): Promise<Annotation[][]> {
  const task = getDocument({ data: fixture(name), isEvalSupported: false, enableXfa: false, disableFontFace: true, useSystemFonts: false, stopAtErrors: true });
  const pdf = await task.promise;
  try {
    const pages: Annotation[][] = [];
    for (let number = 1; number <= pdf.numPages; number++) pages.push(await (await pdf.getPage(number)).getAnnotations() as Annotation[]);
    return pages;
  } finally { await task.destroy(); }
}

const near = (actual: ArrayLike<number>, expected: number[]) => { expect(actual.length).toBe(expected.length); expected.forEach((value, index) => expect(actual[index]).toBeCloseTo(value, 3)); };

describe('pdf.js reads the annotations the app writes', () => {
  it('reads the sticky note, its popup and both highlights with their geometry, text and dates', async () => {
    const [page] = await annotations('app-annotations.pdf');
    // pdf.js lists popups after every other annotation (so they draw on top); the file order is note, popup, ...
    expect(page.map(annotation => annotation.subtype)).toEqual(['Text', 'Highlight', 'Highlight', 'Popup']);
    const [note, area, text, popup] = page;
    expect(note.contentsObj?.str).toBe('App note');
    near(note.rect, [20, 150, 40, 170]);
    expect(note.popupRef).toBe(popup.id);
    near(popup.rect, [20, 50, 200, 170]);
    // The committed fixture's dates, written when it was generated.
    for (const annotation of [note, area, text]) {
      expect(annotation.creationDate).toBe('D:20261107192834Z');
      expect(annotation.modificationDate).toBe('D:20261107192834Z');
    }
    expect(note.titleObj?.str ?? '').toBe('');
    expect(area.contentsObj?.str).toBe('Area');
    near(area.rect, [60, 100, 140, 130]);
    near(area.quadPoints ?? [], [60, 130, 140, 130, 60, 100, 140, 100]);
    expect(text.contentsObj?.str).toBe('Text');
    near(text.rect, [20, 40, 120, 72]);
    near(text.quadPoints ?? [], [20, 72, 120, 72, 20, 60, 120, 60, 20, 52, 80, 52, 20, 40, 80, 40]);
  });

  it('still reads the other apps\' annotations, links and threads after the app adds a note beside them', async () => {
    const [first, second] = await annotations('foreign-plus-app.pdf');
    expect(first.map(annotation => annotation.subtype)).toEqual(['Text', 'Text', 'Link', 'Square', 'Text', 'Popup', 'Popup']);
    const [foreignNote, reply, link, square, mine] = first;
    const popupOf = (annotation: Annotation) => first.find(candidate => candidate.subtype === 'Popup' && candidate.id === annotation.popupRef);
    const [foreignPopup, minePopup] = [popupOf(foreignNote), popupOf(mine)];
    expect(Boolean(foreignPopup && minePopup && foreignPopup !== minePopup)).toBe(true);
    expect(foreignNote.titleObj?.str).toBe('Reviewer');
    expect(foreignNote.contentsObj?.str).toBe('Check this');
    expect(reply.inReplyTo).toBe(foreignNote.id);
    expect(reply.contentsObj?.str).toBe('Agreed');
    expect(link.url).toBe('https://example.invalid/');
    expect(square.titleObj?.str).toBe('Inline');
    expect(mine.contentsObj?.str).toBe('Mine');
    expect(second.map(annotation => [annotation.subtype, annotation.titleObj?.str])).toEqual([['Highlight', 'Other app']]);
  });
});

type InkAnnotation = Annotation & { inkLists?: ArrayLike<ArrayLike<number> | { x: number; y: number }[]>; color?: ArrayLike<number> | null; borderStyle?: { width: number } };

/** pdf.js has given ink strokes both as flat number arrays and as lists of points; this reads either. */
const strokes = (annotation: InkAnnotation) => Array.from(annotation.inkLists ?? [], stroke => Array.from(stroke as ArrayLike<number | { x: number; y: number }>).flatMap(point => typeof point === 'number' ? [point] : [point.x, point.y]));

describe('pdf.js reads drawings (P2-7g groundwork)', () => {
  it('reads the app drawing, the moved drawing and the restyled one with their strokes, colours and widths', async () => {
    const [page] = await annotations('ink.pdf') as InkAnnotation[][];
    expect(page.map(annotation => annotation.subtype)).toEqual(['Ink', 'Ink', 'Ink', 'Ink']);
    const [app, moved, restyled, highlighter] = page;
    const appStrokes = strokes(app);
    expect(appStrokes.length).toBe(2);
    near(appStrokes[0], [60, 700, 120, 740, 180, 710]);
    near(appStrokes[1], [70, 690]);
    expect(Array.from(app.color ?? [])).toEqual([0, 102, 255]);
    expect(app.borderStyle?.width).toBeCloseTo(3, 3);
    expect(app.titleObj?.str ?? '').toBe('');
    near(moved.rect, [110, 180, 210, 240]);
    near(strokes(moved)[0], [120, 190, 160, 220, 200, 230]);
    expect(Array.from(moved.color ?? [])).toEqual([0, 0, 255]);
    near(restyled.rect, [100, 200, 200, 260]);
    expect(Array.from(restyled.color ?? [])).toEqual([255, 0, 0]);
    expect(restyled.borderStyle?.width).toBeCloseTo(2, 3);
    expect(restyled.titleObj?.str).toBe('Reviewer');
    near(highlighter.rect, [100, 200, 200, 260]);
    near(strokes(highlighter)[0], [110, 210, 150, 240, 190, 250]);
    expect(Array.from(highlighter.color ?? [])).toEqual([255, 230, 0]);
    expect(highlighter.borderStyle?.width).toBeCloseTo(8, 3);
    expect(highlighter.titleObj?.str).toBe('Reviewer');
  });
});

type ShapeAnnotation = Annotation & { color?: ArrayLike<number> | null; borderStyle?: { width: number }; lineCoordinates?: ArrayLike<number>; lineEndings?: ArrayLike<string>; vertices?: ArrayLike<number> | { x: number; y: number }[] };

/** pdf.js has given polygon vertices both as a flat number array and as a list of points; this reads either. */
const vertices = (annotation: ShapeAnnotation) => Array.from((annotation.vertices ?? []) as ArrayLike<number | { x: number; y: number }>).flatMap(point => typeof point === 'number' ? [point] : [point.x, point.y]);

describe('pdf.js reads shapes (P2-10 groundwork)', () => {
  it('reads the app arrow, each restyled shape and the moved polygon with their geometry, colours, widths and endings', async () => {
    const [page] = await annotations('shapes.pdf') as ShapeAnnotation[][];
    expect(page.map(annotation => annotation.subtype)).toEqual(['Line', 'Square', 'Circle', 'Line', 'Polygon', 'PolyLine', 'Polygon']);
    const [app, square, circle, line, polygon, polyline, moved] = page;
    near(app.lineCoordinates ?? [], [300, 300, 400, 350]);
    expect(Array.from(app.lineEndings ?? [])).toEqual(['None', 'OpenArrow']);
    expect(Array.from(app.color ?? [])).toEqual([0, 102, 255]);
    expect(app.borderStyle?.width).toBeCloseTo(2, 3);
    expect(app.titleObj?.str ?? '').toBe('');
    near(square.rect, [100, 500, 200, 560]);
    expect(Array.from(square.color ?? [])).toEqual([255, 0, 0]);
    expect(square.borderStyle?.width).toBeCloseTo(3, 3);
    expect(square.titleObj?.str).toBe('Reviewer');
    expect(Array.from(circle.color ?? [])).toEqual([0, 0, 255]);
    expect(circle.borderStyle?.width).toBeCloseTo(1, 3);
    near(line.lineCoordinates ?? [], [110, 510, 190, 550]);
    expect(Array.from(line.lineEndings ?? [])).toEqual(['ClosedArrow', 'None']);
    expect(Array.from(line.color ?? [])).toEqual([255, 0, 0]);
    near(vertices(polygon), [110, 510, 190, 510, 150, 550]);
    expect(polygon.borderStyle?.width).toBeCloseTo(3, 3);
    near(vertices(polyline), [110, 510, 190, 510, 150, 550]);
    expect(Array.from(polyline.lineEndings ?? [])).toEqual(['None', 'OpenArrow']);
    expect(Array.from(polyline.color ?? [])).toEqual([0, 102, 0]);
    near(moved.rect, [100, 650, 200, 710]);
    near(vertices(moved), [110, 660, 190, 660, 150, 700]);
    expect(moved.borderStyle?.width).toBeCloseTo(2, 3);
  });
});

type FreeTextAnnotation = Annotation & { rotation?: number; textContent?: string[]; defaultAppearanceData?: { fontSize: number; fontName: string; fontColor: ArrayLike<number> } };

describe('pdf.js reads text boxes (P2-8 groundwork)', () => {
  it('reads each redrawn box with its size, text, font, colour and rotation, and the lines the app broke it into', async () => {
    const [page] = await annotations('freetext.pdf') as FreeTextAnnotation[][];
    expect(page.map(annotation => annotation.subtype)).toEqual(Array(9).fill('FreeText'));
    const [left, centred, right, italic, turned90, turned180, turned270, overflowing, moved] = page;
    near(left.rect, [50, 700, 250, 750]);
    expect(left.contentsObj?.str).toBe('\u00c9tude caf\u00e9 \u2014 \u201cone half\u201d of the minerals\nto the heirs');
    expect(left.textContent).toEqual(['\u00c9tude caf\u00e9 \u2014 \u201cone half\u201d of the', 'minerals', 'to the heirs']);
    expect(centred.defaultAppearanceData).toMatchObject({ fontName: 'Times-Roman', fontSize: 14 });
    expect(Array.from(centred.defaultAppearanceData?.fontColor ?? [])).toEqual([0, 0, 255]);
    expect(centred.textContent).toEqual(['Centred line of text', 'short']);
    expect(right.textContent).toEqual(['Right aligned (Courier)', '100.25']);
    expect(italic.textContent).toEqual(['fjord of half']);
    expect([left, turned90, turned180, turned270].map(annotation => annotation.rotation ?? 0)).toEqual([0, 90, 180, 270]);
    // Overflow keeps the box, the size and the whole text; the colour change after it kept them too.
    near(overflowing.rect, [150, 400, 330, 440]);
    expect(overflowing.contentsObj?.str).toMatch(/^This text is longer than its box.*keeps its size too\.$/);
    expect(overflowing.defaultAppearanceData?.fontSize).toBe(12);
    expect(Array.from(overflowing.defaultAppearanceData?.fontColor ?? [])).toEqual([255, 0, 0]);
    near(moved.rect, [100, 300, 300, 360]);
    expect(moved.contentsObj?.str).toBe('Hello world');
    expect(moved.titleObj?.str).toBe('Reviewer');
  });
});
