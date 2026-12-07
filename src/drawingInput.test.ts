import { describe, expect, it } from 'vitest';
import type { DrawingPoint } from './bridge';
import { appendPoint, clampMove, colorToHex, hexToColor, MAX_DRAWING_POINTS, MAX_DRAWING_STROKES, PEN_DEFAULT_STYLE, PEN_PALETTE, pagePoint, paletteName, strokeFits, thinStroke, validStyle } from './drawingInput';

describe('drawingInput', () => {
  it('defaults to red, 1 pt, fully opaque, and the default is in the palette', () => {
    expect(PEN_DEFAULT_STYLE).toEqual({ color: [1, 0, 0], width: 1, opacity: 1 });
    expect(paletteName(PEN_DEFAULT_STYLE.color)).toBe('Red');
    expect(new Set(PEN_PALETTE.map(entry => entry.hex)).size).toBe(PEN_PALETTE.length);
    expect(validStyle(PEN_DEFAULT_STYLE)).toBe(true);
  });

  it('converts colours both ways and refuses malformed hex', () => {
    expect(hexToColor('#0060FF')).toEqual([0, 0x60 / 255, 1]);
    expect(colorToHex([0, 0x60 / 255, 1])).toBe('#0060ff');
    expect(colorToHex([2, -1, Number.NaN])).toBe('#ff0000');
    for (const bad of ['', '#fff', '0060ff', '#0060fg', '#0060ff00']) expect(hexToColor(bad)).toBeNull();
  });

  it('accepts only the native style ranges', () => {
    expect(validStyle({ color: [0, 0, 0], width: 0.1, opacity: 0.01 })).toBe(true);
    expect(validStyle({ color: [0, 0, 0], width: 100, opacity: 1 })).toBe(true);
    expect(validStyle({ color: [0, 0, 0], width: 0.09, opacity: 1 })).toBe(false);
    expect(validStyle({ color: [0, 0, 0], width: 101, opacity: 1 })).toBe(false);
    expect(validStyle({ color: [0, 0, 0], width: 1, opacity: 0 })).toBe(false);
    expect(validStyle({ color: [0, 1.1, 0], width: 1, opacity: 1 })).toBe(false);
    expect(validStyle({ color: [0, 0, Number.NaN], width: 1, opacity: 1 })).toBe(false);
  });

  it('clamps page points onto the page and drops non-finite ones', () => {
    expect(pagePoint(-0.2, 1.3)).toEqual([0, 1]);
    expect(pagePoint(Number.NaN, 0.5)).toBeNull();
    expect(pagePoint(0.5, Number.POSITIVE_INFINITY)).toBeNull();
  });

  it('skips points closer than 0.35 pt while drawing and stops at the point limit', () => {
    const stroke: DrawingPoint[] = [[0.5, 0.5]];
    expect(appendPoint(stroke, [0.5 + 0.2 / 612, 0.5], 612, 792)).toBe(false);
    expect(appendPoint(stroke, [0.5 + 1 / 612, 0.5], 612, 792)).toBe(true);
    expect(stroke).toHaveLength(2);
    const full = Array.from({ length: MAX_DRAWING_POINTS }, (_, index): DrawingPoint => [index / MAX_DRAWING_POINTS, 0]);
    expect(appendPoint(full, [1, 1], 612, 792)).toBe(false);
    expect(full).toHaveLength(MAX_DRAWING_POINTS);
  });

  it('thins a straight run to its ends and keeps the corners of a bend', () => {
    const straight = Array.from({ length: 200 }, (_, index): DrawingPoint => [0.1 + index * 0.004, 0.2]);
    expect(thinStroke(straight, 612, 792)).toEqual([straight[0], straight[199]]);
    const bend: DrawingPoint[] = [...Array.from({ length: 50 }, (_, index): DrawingPoint => [0.1 + index * 0.004, 0.2]), ...Array.from({ length: 50 }, (_, index): DrawingPoint => [0.296, 0.2 + (index + 1) * 0.004])];
    const thinned = thinStroke(bend, 612, 792);
    expect(thinned).toEqual([bend[0], bend[49], bend[99]]);
    expect(thinStroke([[0.5, 0.5]], 612, 792)).toEqual([[0.5, 0.5]]);
    expect(thinStroke([[Number.NaN, 0.5], [0.2, 1.5]], 612, 792)).toEqual([[0.2, 1]]);
  });

  it('keeps detail above the 0.2 pt tolerance', () => {
    const zigzag = Array.from({ length: 40 }, (_, index): DrawingPoint => [0.1 + index / 612, 0.5 + (index % 2 ? 1 : 0) / 792]);
    expect(thinStroke(zigzag, 612, 792)).toHaveLength(40);
  });

  it('checks the native per-drawing stroke and point limits before adding a stroke', () => {
    const one: DrawingPoint[] = [[0.5, 0.5]];
    expect(strokeFits(Array.from({ length: MAX_DRAWING_STROKES - 1 }, () => one), one)).toBe(true);
    expect(strokeFits(Array.from({ length: MAX_DRAWING_STROKES }, () => one), one)).toBe(false);
    const big = Array.from({ length: MAX_DRAWING_POINTS - 1 }, (): DrawingPoint => [0.5, 0.5]);
    expect(strokeFits([big], one)).toBe(true);
    expect(strokeFits([big], [[0, 0], [1, 1]])).toBe(false);
  });

  it('limits a move so the drawing box stays on the page', () => {
    const rect = { x: 0.1, y: 0.2, width: 0.3, height: 0.1 };
    expect(clampMove(rect, 0.05, -0.05)).toEqual([0.05, -0.05]);
    expect(clampMove(rect, -0.5, 0.9)[0]).toBeCloseTo(-0.1);
    expect(clampMove(rect, -0.5, 0.9)[1]).toBeCloseTo(0.7);
    expect(clampMove(null, 3, -3)).toEqual([1, -1]);
    expect(clampMove(rect, Number.NaN, 0.1)).toEqual([0, 0]);
  });
});
