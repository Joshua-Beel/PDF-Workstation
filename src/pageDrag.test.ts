import { describe, expect, it, vi } from 'vitest';
import { autoScrollSpeed, boundaryFor, dropPosition, planMove } from './pageDrag';

const reorder = (count: number, pages: number[], before: number) => {
  const all = Array.from({ length: count }, (_, index) => index), rest = (page: number) => !pages.includes(page);
  return [...all.slice(0, before).filter(rest), ...pages, ...all.slice(before).filter(rest)];
};

describe('planMove', () => {
  it('agrees with the resulting page order for every selection and boundary of a five-page document', () => {
    for (let mask = 1; mask < 32; mask++) for (let before = 0; before <= 5; before++) {
      const pages = [0, 1, 2, 3, 4].filter(page => mask & (1 << page));
      const order = reorder(5, pages, before), { start, changed } = planMove(pages, before);
      expect(order.slice(start, start + pages.length)).toEqual(pages);
      expect(changed).toBe(order.some((page, index) => page !== index));
      expect(reorder(5, pages, boundaryFor(5, pages, start))).toEqual(order);
    }
  });
});

describe('dropPosition', () => {
  const columns = 4;
  const card = (index: number) => { const left = (index % columns) * 200, top = Math.floor(index / columns) * 300; return { left, top, right: left + 180, bottom: top + 200 + (index % 3) * 30 }; };

  it('finds the boundary beside the card under the pointer', () => {
    expect(dropPosition(10, card, 10, 50)).toEqual({ before: 0, card: 0, after: false });
    expect(dropPosition(10, card, 170, 50)).toEqual({ before: 1, card: 1, after: false });
    expect(dropPosition(10, card, 790, 50)).toEqual({ before: 4, card: 3, after: true });
    expect(dropPosition(10, card, 10, 350)).toEqual({ before: 4, card: 4, after: false });
    expect(dropPosition(10, card, 790, 650)).toEqual({ before: 10, card: 9, after: true });
  });

  it('clamps above the first row, takes blank space below the last row as the end, and needs at least one page', () => {
    expect(dropPosition(10, card, 10, -500)?.before).toBe(0);
    expect(dropPosition(10, card, 10, 9999)).toEqual({ before: 10, card: 9, after: true });
    expect(dropPosition(3, card, 10, 270)?.before).toBe(3);
    expect(dropPosition(10, card, 10, 290)?.before).toBe(0);
    expect(dropPosition(0, card, 0, 0)).toBeNull();
  });

  it('reads only a few rectangles in a very long document', () => {
    const rect = vi.fn(card);
    expect(dropPosition(100_000, rect, 210, 300 * 20_000 + 10)?.before).toBe(80_001);
    expect(rect.mock.calls.length).toBeLessThan(60);
  });
});

describe('autoScrollSpeed', () => {
  it('is zero in the middle, signed at the edges, faster outside and faster when held', () => {
    expect(autoScrollSpeed(400, 0, 800)).toBe(0);
    expect(autoScrollSpeed(20, 0, 800)).toBeLessThan(0);
    expect(autoScrollSpeed(780, 0, 800)).toBeGreaterThan(0);
    expect(autoScrollSpeed(900, 0, 800)).toBeGreaterThan(autoScrollSpeed(760, 0, 800));
    expect(autoScrollSpeed(900, 0, 800, 100)).toBe(autoScrollSpeed(900, 0, 800) * 4);
    expect(autoScrollSpeed(10, 0, 0)).toBe(0);
  });
});
