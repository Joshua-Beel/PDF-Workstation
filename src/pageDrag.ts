export type CardRect = { left: number; top: number; right: number; bottom: number };
export type DropPosition = { before: number; card: number; after: boolean };

export const DRAG_THRESHOLD = 5;
const EDGE = 64;
const MIN_SPEED = 240;
const MAX_SPEED = 2400;

/** Where a set of pages lands when dropped at boundary `before` (0 = before the first page), and whether that changes the order. */
export function planMove(pages: number[], before: number): { start: number; changed: boolean } {
  const start = before - pages.filter(page => page < before).length;
  return { start, changed: pages.some((page, offset) => page !== start + offset) };
}

/** The boundary that makes the first of `pages` land at index `start` of the new order; the inverse of `planMove`. */
export function boundaryFor(count: number, pages: number[], start: number): number {
  const moving = new Set(pages);
  let before = 0;
  for (let kept = 0; before < count; before++) if (!moving.has(before) && kept++ === start) break;
  return before;
}

/** The grid is in reading order, so the row under the pointer is found by bisection: a 10,000-page document reads about 30 rectangles. */
export function dropPosition(count: number, rect: (index: number) => CardRect, x: number, y: number): DropPosition | null {
  if (count < 1) return null;
  const first = (matches: (index: number) => boolean) => {
    let start = 0, end = count;
    while (start < end) { const middle = (start + end) >> 1; if (matches(middle)) end = middle; else start = middle + 1; }
    return start;
  };
  const below = first(index => rect(index).top > y);
  const rowTop = rect(Math.max(below - 1, 0)).top;
  const start = first(index => rect(index).top > rowTop - 1);
  let bottom = rowTop;
  for (let index = start; index < count; index++) {
    const card = rect(index);
    if (card.top > rowTop + 1) break;
    bottom = Math.max(bottom, card.bottom);
    if (index === count - 1 && y > bottom) return { before: count, card: index, after: true };
  }
  for (let index = start; index < count; index++) {
    const card = rect(index);
    if (card.top > rowTop + 1) return { before: index, card: index - 1, after: true };
    if (x < (card.left + card.right) / 2) return { before: index, card: index, after: false };
  }
  return { before: count, card: count - 1, after: true };
}

/** Pixels per second, negative upwards. It rises towards and past the edge, and up to four times more while the pointer stays there. */
export function autoScrollSpeed(y: number, top: number, bottom: number, heldSeconds = 0): number {
  const edge = Math.min(EDGE, (bottom - top) / 4);
  if (!(edge > 0)) return 0;
  const depth = y < top + edge ? y - (top + edge) : y > bottom - edge ? y - (bottom - edge) : 0;
  if (!depth) return 0;
  const speed = MIN_SPEED + (MAX_SPEED - MIN_SPEED) * Math.min(Math.abs(depth) / edge, 1);
  return Math.sign(depth) * speed * Math.min(1 + heldSeconds / 2, 4);
}
