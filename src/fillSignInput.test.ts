import { expect, it } from 'vitest';
import type { PlacedMark, ShapePoint } from './bridge';
import { addPoint, boxAround, drawnSignature, FILL_DEFAULT_STYLE, keyboardPoint, LINE_HEIGHT, markAt, MAX_SIGNATURE_POINTS, moved, scaled, textCorner, today } from './fillSignInput';

const page = { width: 600, height: 800 };
const mark = (extra: Partial<PlacedMark> = {}): PlacedMark => ({ id: 'a', page: 0, rect: { x: .5, y: .5, width: .1, height: .05 }, turned: 0, kind: 'tick', colour: [0, 0, 0], ...extra });

it('writes the date as the locale does, without direction marks', () => {
  const day = new Date(2026, 11, 5);
  expect(today(day, 'en-US')).toBe('12/05/2026');
  expect(today(day, 'de-DE')).toBe('05.12.2026');
  expect(today(day, 'he')).not.toMatch(/[\u200e\u200f]/);
});

it('starts text at the click, half a line up, and keeps the line on the page', () => {
  const half = 12 * LINE_HEIGHT / 800 / 2;
  expect(textCorner([.25, .5], page, 12)).toEqual([.25, .5 - half]);
  expect(textCorner([.25, 0], page, 12)![1]).toBe(0);
  expect(textCorner([.25, 1], page, 12)![1]).toBeCloseTo(1 - 2 * half);
  expect(textCorner([NaN, 0], page, 12)).toBeNull();
});

it('puts a mark around the click, on the page and small enough for it', () => {
  expect(boxAround([.5, .5], page, 60, 80)).toEqual({ x: .45, y: .45, width: .1, height: .1 });
  expect(boxAround([1, 0], page, 60, 80)).toEqual({ x: .9, y: 0, width: .1, height: .1 });
  const large = boxAround([.5, .5], page, 6000, 800)!;
  expect(large.width).toBeCloseTo(.9); expect(large.height * 800 / (large.width * 600)).toBeCloseTo(800 / 6000);
  expect(boxAround([.5, .5], page, 0, 1)).toBeNull();
});

it('sends each kind as the native side takes it', () => {
  const at: ShapePoint = [.5, .5], style = FILL_DEFAULT_STYLE;
  expect(markAt('tick', at, page, style, null)).toMatchObject({ colour: [0, 0, 0], kind: { tick: { width: 14 / 9 } } });
  expect(markAt('dot', at, page, style, null)).toMatchObject({ width: 7 / 600, height: 7 / 800, kind: { dot: {} } });
  expect(markAt('signature', at, page, style, null)).toBeNull();
  expect(markAt('text', at, page, style, null)).toBeNull();
  const typed = markAt('signature', at, page, style, { kind: 'text', text: 'A Name' })!;
  expect(typed.kind).toEqual({ signatureText: { text: 'A Name', size: 24 } }); expect('width' in typed).toBe(false);
  const picture = markAt('signature', at, page, style, { kind: 'picture', picture: 'token', aspect: 3, url: 'blob:x' })!;
  expect(picture.kind).toEqual({ signaturePicture: { picture: 'token' } }); expect(picture.width! * 600 / (picture.height! * 800)).toBeCloseTo(3);
  expect(JSON.stringify(picture)).not.toContain('blob');
});

it('cuts a drawing to its own box and keeps its shape', () => {
  const signature = drawnSignature([[[100, 50], [300, 100]], [], [[200, 60]]]);
  if (signature?.kind !== 'drawing') throw new Error('no drawing');
  expect(signature.strokes).toHaveLength(2);
  expect(signature.aspect).toBeCloseTo(208 / 58);
  expect(signature.strokes.flat(2).every(value => value > 0 && value < 1)).toBe(true);
  const dot = drawnSignature([[[10, 10]]]); expect(dot).toMatchObject({ aspect: 1, strokes: [[[.5, .5]]] });
  expect(drawnSignature([])).toBeNull(); expect(drawnSignature([[]])).toBeNull();
});

it('skips points that hardly moved and stops at the native limit', () => {
  const strokes: ShapePoint[][] = [[]];
  expect(addPoint(strokes, [0, 0]) && addPoint(strokes, [.5, 0])).toBe(true); expect(strokes[0]).toHaveLength(1);
  strokes[0] = Array.from({ length: MAX_SIGNATURE_POINTS }, (_, index): ShapePoint => [index * 2, 0]);
  strokes.push([]); expect(addPoint(strokes, [5, 50])).toBe(false);
  expect(addPoint([], [0, 0])).toBe(false);
});

it('moves by the corner alone and resizes around the middle', () => {
  expect(moved(mark(), .1, -.1)).toEqual({ x: .6, y: .4 });
  expect(moved(mark({ rect: null }), .1, 0)).toBeNull();
  const larger = scaled(mark(), 2, page)!; expect(larger.x).toBeCloseTo(.45); expect(larger.y).toBeCloseTo(.475); expect(larger).toMatchObject({ width: .2, height: .1 });
  const wide = scaled(mark({ rect: { x: .2, y: .5, width: .8, height: .1 } }), 2, page)!; expect(wide.width).toBeCloseTo(1); expect(wide.height).toBeCloseTo(.125);
  expect(scaled(mark({ rect: { x: 0, y: 0, width: 1, height: .1 } }), 2, page)).toBeNull();
  expect(scaled(mark({ rect: { x: 0, y: 0, width: .004, height: .003 } }), .5, page)).toBeNull();
  expect(scaled(mark({ kind: 'text' }), 2, page)).toBeNull();
});

it('keeps a tall signature to half its chosen width in height, in its own proportions', () => {
  const letter = { width: 612, height: 792 };
  for (const aspect of [.06, .4, 1, 2, 7.5]) {
    for (const signature of [{ kind: 'drawing' as const, strokes: [[[0, 0], [1, 1]] as [number, number][]], aspect }, { kind: 'picture' as const, picture: 'token', aspect, url: 'blob:x' }]) {
      const mark = markAt('signature', [.5, .5], letter, FILL_DEFAULT_STYLE, signature)!, width = mark.width! * 612, height = mark.height! * 792;
      expect(width).toBeLessThanOrEqual(150.001); expect(height).toBeLessThanOrEqual(75.001); expect(width / height).toBeCloseTo(aspect);
      expect(Math.max(width / 150, height / 75)).toBeCloseTo(1);
    }
  }
});

it('leaves room for text that is placed from the keyboard', () => {
  const letter = { width: 612, height: 792 }, sign = (text: string) => keyboardPoint('signature', letter, FILL_DEFAULT_STYLE, { kind: 'text', text });
  expect(keyboardPoint('text', letter, FILL_DEFAULT_STYLE, null)).toEqual([.1, .5]); expect(keyboardPoint('date', letter, FILL_DEFAULT_STYLE, null)).toEqual([.1, .5]);
  expect(keyboardPoint('tick', letter, FILL_DEFAULT_STYLE, null)).toEqual([.5, .5]);
  expect(sign('A'.repeat(33))[0]).toBeCloseTo(.5 - 33 * 24 * .55 / 612 / 2); expect(sign('A'.repeat(33))[0]).toBeGreaterThan(0); expect(sign('A'.repeat(200))[0]).toBe(0);
});
