import { expect, it } from 'vitest';
import type { AppTextBox } from './bridge';
import { blankText, otherTextBoxOf, placedBox, textBoxUpdate } from './textBoxInput';

const box: AppTextBox = { id: 'mine', page: 0, rect: { x: .1, y: .2, width: .3, height: .1 }, text: 'Hello', font: 'Helvetica', size: 12, textColour: [0, 0, 0], fill: [], opacity: 1, align: 'left', rotation: 0, overflow: false };

it('places the dragged box, and a usual-sized one for a click', () => {
  expect(placedBox([.5, .5], [.1, .2], 600, 800)).toEqual({ x: .1, y: .2, width: .4, height: .3 });
  const clicked = placedBox([.1, .1], [.1, .1], 600, 800)!;
  expect([clicked.x, clicked.y]).toEqual([.1, .1]);
  expect(clicked.width * 600).toBeCloseTo(200); expect(clicked.height * 800).toBeCloseTo(60);
});

it('keeps a placed box on the page, however small the page or close the edge', () => {
  const edge = placedBox([.99, 1], [.99, 1], 600, 800)!;
  expect(edge.x + edge.width).toBeLessThanOrEqual(1); expect(edge.y + edge.height).toBeLessThanOrEqual(1);
  expect(placedBox([.5, .5], [.5, .5], 100, 40)).toEqual({ x: 0, y: 0, width: 1, height: 1 });
  expect(placedBox([NaN, 0], [1, 1], 600, 800)).toBeNull();
});

it('sends the listed rectangle back untouched unless the box moves, and only changed values', () => {
  expect(textBoxUpdate(box)).toEqual({ rect: box.rect, text: 'Hello' });
  expect(textBoxUpdate(box)!.rect).toBe(box.rect);
  expect(textBoxUpdate(box, { text: 'New', size: 18, fill: [] })).toEqual({ rect: box.rect, text: 'New', size: 18, fill: [] });
  expect(textBoxUpdate(box, { dx: .1 })!.rect.x).toBeCloseTo(.2);
  expect(textBoxUpdate({ ...box, rect: null }, { text: 'New' })).toBeNull();
});

it('reads what the list offers for another app\u2019s text box', () => {
  const allowed = { allowed: true, reason: null };
  const item = { page: 2, subtype: 'FreeText', author: null, subject: null, contents: 'Hi', modified: null, reply: false };
  expect(otherTextBoxOf(item)).toBeNull();
  expect(otherTextBoxOf({ ...item, textBox: { object: null, rect: null, move: allowed, edit: allowed, textColour: allowed } })).toBeNull();
  expect(otherTextBoxOf({ ...item, textBox: { object: { number: 9, generation: 1 }, rect: box.rect, move: allowed, edit: allowed, textColour: allowed } })).toMatchObject({ key: 'other-text:9.1', page: 2, unseen: false });
});

it('takes white space alone as blank', () => { expect(blankText(' \n\t')).toBe(true); expect(blankText(' a')).toBe(false); });
