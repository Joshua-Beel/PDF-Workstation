import { expect, it } from 'vitest';
import type { AppShape, ViewOnlyAnnotation } from './bridge';
import { createInput, moveBounds, otherShape, SHAPE_DEFAULT_STYLE, updateInput } from './shapeInput';

const box: AppShape = { id: 'a', page: 0, kind: 'square', rect: { x: .1, y: .2, width: .3, height: .4 }, points: [], stroke: [1, 0, 0], interior: [], width: 1, opacity: 1, dash: [3, 1], endings: ['None', 'None'] };
const line: AppShape = { ...box, id: 'b', kind: 'line', points: [[.5, .5], [.75, .25]], dash: null, endings: ['None', 'OpenArrow'] };

it('makes each tool a shape with red, 1 pt, no fill, 100% defaults', () => {
  const make = (tool: Parameters<typeof createInput>[0]) => createInput(tool, [.5, .6], [.1, .2], SHAPE_DEFAULT_STYLE, 612, 792)!;
  const base = { stroke: [1, 0, 0], interior: [], width: 1, opacity: 1 };
  expect(make('rectangle')).toMatchObject({ kind: 'square', ...base });
  expect(make('rectangle').rect).toEqual({ x: .1, y: .2, width: .4, height: expect.closeTo(.4) });
  expect(make('oval')).toMatchObject({ kind: 'circle', ...base });
  expect(make('line')).toEqual({ kind: 'line', points: [[.5, .6], [.1, .2]], ...base, endings: ['None', 'None'] });
  expect(make('arrow').endings).toEqual(['None', 'OpenArrow']);
});

it('adds nothing for a click, a slip or a box thinner than its stroke', () => {
  expect(createInput('line', [.5, .5], [.501, .501], SHAPE_DEFAULT_STYLE, 612, 792)).toBeNull();
  expect(createInput('rectangle', [.1, .5], [.9, .501], SHAPE_DEFAULT_STYLE, 612, 792)).toBeNull();
  expect(createInput('oval', [.1, .1], [.12, .12], { ...SHAPE_DEFAULT_STYLE, width: 20 }, 612, 792)).toBeNull();
  expect(createInput('line', [.1, .5], [.9, .5], SHAPE_DEFAULT_STYLE, 612, 792)).not.toBeNull();
});

it('sends every value back when a shape moves or is restyled, keeping its dash', () => {
  expect(updateInput(box, { dx: .1, width: 4 })).toEqual({ kind: 'square', rect: { x: .2, y: .2, width: expect.closeTo(.3), height: expect.closeTo(.4) }, stroke: [1, 0, 0], interior: [], width: 4, opacity: 1, dash: [3, 1] });
  expect(updateInput(line, { dy: .25, stroke: [0, 0, 1] })).toEqual({ kind: 'line', points: [[.5, .75], [.75, .5]], stroke: [0, 0, 1], interior: [], width: 1, opacity: 1, endings: ['None', 'OpenArrow'] });
  expect(updateInput({ ...box, rect: null })).toBeNull();
});

it('puts a value a round trip left just past a page edge back on it', () => {
  expect(updateInput({ ...line, points: [[-1e-6, 0], [1.000001, 1]] })!.points).toEqual([[0, 0], [1, 1]]);
  const rect = updateInput({ ...box, rect: { x: .7000001, y: -1e-7, width: .3, height: .5 } })!.rect!;
  expect(rect.x + rect.width).toBeLessThanOrEqual(1);
  expect(rect.y).toBe(0);
});

it('bounds a line by its points, and offers only the shape subtypes of another app', () => {
  expect(moveBounds(line)).toEqual({ x: .5, y: .25, width: .25, height: .25 });
  const offer = { allowed: true, reason: null };
  const item: ViewOnlyAnnotation = { page: 2, subtype: 'PolyLine', author: null, subject: null, contents: null, modified: null, reply: false, shape: { object: { number: 9, generation: 0 }, rect: null, move: offer, style: offer } };
  expect(otherShape(item)).toMatchObject({ key: 'other:9.0', page: 2, kind: 'polyline' });
  expect(otherShape({ ...item, subtype: 'Ink' })).toBeNull();
  expect(otherShape({ ...item, shape: { ...item.shape!, object: null } })).toBeNull();
});
