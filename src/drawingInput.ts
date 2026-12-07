import type { CommentRect, DrawingPoint, DrawingStyle } from './bridge';

export const MAX_DRAWING_STROKES = 1_024;
export const MAX_DRAWING_POINTS = 131_072;
export const MIN_DRAWING_WIDTH = 0.1;
export const MAX_DRAWING_WIDTH = 100;
export const TOO_MANY_POINTS = 'A drawing is limited to 131,072 points.';

export const PEN_DEFAULT_STYLE: DrawingStyle = { color: [1, 0, 0], width: 1, opacity: 1 };
export const PEN_PALETTE: readonly { name: string; hex: string }[] = [
  { name: 'Red', hex: '#ff0000' },
  { name: 'Orange', hex: '#ff8000' },
  { name: 'Yellow', hex: '#ffd800' },
  { name: 'Green', hex: '#00a000' },
  { name: 'Blue', hex: '#0060ff' },
  { name: 'Purple', hex: '#8000c0' },
  { name: 'Black', hex: '#000000' },
  { name: 'White', hex: '#ffffff' },
];
export const PEN_WIDTHS: readonly number[] = [0.5, 1, 2, 3, 4, 6, 8, 12];
export const PEN_OPACITIES: readonly number[] = [1, 0.75, 0.5, 0.25];

const THIN_DISTANCE = 0.35;
const THIN_TOLERANCE = 0.2;

export function hexToColor(hex: string): [number, number, number] | null {
  const match = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(hex.trim());
  if (!match) return null;
  return [parseInt(match[1], 16) / 255, parseInt(match[2], 16) / 255, parseInt(match[3], 16) / 255];
}

export function colorToHex(color: readonly number[]): string {
  return `#${color.slice(0, 3).map(value => Math.round(Math.max(0, Math.min(1, Number.isFinite(value) ? value : 0)) * 255).toString(16).padStart(2, '0')).join('')}`;
}

export function paletteName(color: readonly number[]): string | null {
  const hex = colorToHex(color);
  return PEN_PALETTE.find(entry => entry.hex === hex)?.name ?? null;
}

export function validStyle(style: DrawingStyle): boolean {
  return style.color.length === 3 && style.color.every(value => Number.isFinite(value) && value >= 0 && value <= 1)
    && Number.isFinite(style.width) && style.width >= MIN_DRAWING_WIDTH && style.width <= MAX_DRAWING_WIDTH
    && Number.isFinite(style.opacity) && style.opacity > 0 && style.opacity <= 1;
}

const clamp01 = (value: number) => Math.max(0, Math.min(1, value));

/** A displayed-page fraction point, clamped onto the page; null when it is not a finite number. */
export function pagePoint(x: number, y: number): DrawingPoint | null {
  return Number.isFinite(x) && Number.isFinite(y) ? [clamp01(x), clamp01(y)] : null;
}

/** Adds `point` to a live stroke unless it is within 0.35 pt of the last kept point, or the stroke is full. */
export function appendPoint(stroke: DrawingPoint[], point: DrawingPoint, pageWidth: number, pageHeight: number): boolean {
  if (stroke.length >= MAX_DRAWING_POINTS) return false;
  const last = stroke[stroke.length - 1];
  if (last && Math.hypot((point[0] - last[0]) * pageWidth, (point[1] - last[1]) * pageHeight) < THIN_DISTANCE) return false;
  stroke.push(point);
  return true;
}

/** Ramer-Douglas-Peucker in page points (0.2 pt tolerance), iterative, keeping both ends. */
export function thinStroke(stroke: readonly DrawingPoint[], pageWidth: number, pageHeight: number): DrawingPoint[] {
  const points = stroke.filter(point => point.length === 2 && point.every(Number.isFinite)).map(([x, y]) => [clamp01(x), clamp01(y)] as DrawingPoint);
  if (points.length <= 2) return points;
  const keep = new Uint8Array(points.length);
  keep[0] = 1; keep[points.length - 1] = 1;
  const spans: [number, number][] = [[0, points.length - 1]];
  while (spans.length) {
    const [first, last] = spans.pop()!;
    const ax = points[first][0] * pageWidth, ay = points[first][1] * pageHeight;
    const bx = points[last][0] * pageWidth, by = points[last][1] * pageHeight;
    const length = Math.hypot(bx - ax, by - ay);
    let worst = -1, index = -1;
    for (let at = first + 1; at < last; at++) {
      const px = points[at][0] * pageWidth, py = points[at][1] * pageHeight;
      const distance = length === 0 ? Math.hypot(px - ax, py - ay) : Math.abs((bx - ax) * (ay - py) - (ax - px) * (by - ay)) / length;
      if (distance > worst) { worst = distance; index = at; }
    }
    if (worst > THIN_TOLERANCE) { keep[index] = 1; spans.push([first, index], [index, last]); }
  }
  return points.filter((_, index) => keep[index] === 1);
}

export const pointCount = (strokes: readonly (readonly DrawingPoint[])[]) => strokes.reduce((total, stroke) => total + stroke.length, 0);

/** Whether one more stroke fits the native per-drawing limits (1,024 strokes, 131,072 points). */
export function strokeFits(strokes: readonly (readonly DrawingPoint[])[], stroke: readonly DrawingPoint[]): boolean {
  return strokes.length + 1 <= MAX_DRAWING_STROKES && pointCount(strokes) + stroke.length <= MAX_DRAWING_POINTS;
}

/** A displayed move limited so the drawing's box stays on the page (and within the native 1.0 bound). */
export function clampMove(rect: CommentRect | null, dx: number, dy: number): [number, number] {
  if (!Number.isFinite(dx) || !Number.isFinite(dy)) return [0, 0];
  if (!rect) return [Math.max(-1, Math.min(1, dx)), Math.max(-1, Math.min(1, dy))];
  const x = Math.max(Math.min(0, -rect.x), Math.min(dx, Math.max(0, 1 - rect.x - rect.width)));
  const y = Math.max(Math.min(0, -rect.y), Math.min(dy, Math.max(0, 1 - rect.y - rect.height)));
  return [Math.max(-1, Math.min(1, x)), Math.max(-1, Math.min(1, y))];
}
