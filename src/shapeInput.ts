import type { AppShape, CommentRect, ShapeInput, ShapeKind, ShapePoint, ViewOnlyAnnotation, AnnotationRef, ShapeOffer, ShapeReason } from './bridge';

export type ShapeTool = 'rectangle' | 'oval' | 'line' | 'arrow';
export const SHAPE_TOOLS: readonly { tool: ShapeTool; name: string }[] = [
  { tool: 'rectangle', name: 'Rectangle' },
  { tool: 'oval', name: 'Oval' },
  { tool: 'line', name: 'Line' },
  { tool: 'arrow', name: 'Arrow' },
];
export type ShapeStyle = { stroke: number[]; interior: number[]; width: number; opacity: number };
export const SHAPE_DEFAULT_STYLE: ShapeStyle = { stroke: [1, 0, 0], interior: [], width: 1, opacity: 1 };
export const ARROWHEADS: readonly { value: string; name: string }[] = [
  { value: 'None', name: 'None' },
  { value: 'OpenArrow', name: 'Open arrow' },
  { value: 'ClosedArrow', name: 'Closed arrow' },
];
export const KIND_NAMES: Record<ShapeKind, string> = { square: 'Rectangle', circle: 'Oval', line: 'Line', polygon: 'Polygon', polyline: 'Polygon line' };
/** A line with a head at either end is what the Arrow tool draws, so it is named as one. */
export const shapeName = (kind: ShapeKind, arrow: boolean) => kind === 'line' && arrow ? 'Arrow' : KIND_NAMES[kind];
export const hasHead = (endings: readonly string[]) => endings.some(ending => ending !== 'None');
const SUBTYPE_KINDS: Record<string, ShapeKind> = { Square: 'square', Circle: 'circle', Line: 'line', Polygon: 'polygon', PolyLine: 'polyline' };

export const isOpenKind = (kind: ShapeKind) => kind === 'line' || kind === 'polyline';
export const hasFill = (kind: ShapeKind) => kind === 'square' || kind === 'circle' || kind === 'polygon';

/** The shortest drag, in points, that makes a shape: a click or a slip adds nothing. */
export const MIN_SHAPE_SIZE = 4;
/** A value this close to a page edge is on it: the native round trip goes through single precision. */
const EDGE = 1e-4;

const snap = (value: number) => value < 0 && value > -EDGE ? 0 : value > 1 && value < 1 + EDGE ? 1 : value;

export function snappedBox(rect: CommentRect): CommentRect {
  const x = snap(rect.x), y = snap(rect.y);
  return { x, y, width: snap(x + rect.width) - x, height: snap(y + rect.height) - y };
}

/** The shape a drag from `start` to `end` (displayed fractions) makes, or null when it is too small. */
export function createInput(tool: ShapeTool, start: ShapePoint, end: ShapePoint, style: ShapeStyle, pageWidth: number, pageHeight: number): ShapeInput | null {
  if (![...start, ...end, pageWidth, pageHeight].every(Number.isFinite)) return null;
  const across = Math.abs(end[0] - start[0]) * pageWidth, down = Math.abs(end[1] - start[1]) * pageHeight;
  const base = { stroke: style.stroke, width: style.width, opacity: style.opacity };
  if (tool === 'line' || tool === 'arrow') {
    if (Math.hypot(across, down) < MIN_SHAPE_SIZE) return null;
    return { kind: 'line', points: [start, end], interior: [], ...base, endings: ['None', tool === 'arrow' ? 'OpenArrow' : 'None'] };
  }
  const smallest = Math.max(MIN_SHAPE_SIZE, style.width);
  if (across < smallest || down < smallest) return null;
  return { kind: tool === 'oval' ? 'circle' : 'square', rect: { x: Math.min(start[0], end[0]), y: Math.min(start[1], end[1]), width: Math.abs(end[0] - start[0]), height: Math.abs(end[1] - start[1]) }, interior: style.interior, ...base };
}

/** Every value of `shape` as `update_shape` takes it, optionally moved and restyled; null when it has no geometry. */
export function updateInput(shape: AppShape, change: { dx?: number; dy?: number; stroke?: number[]; interior?: number[]; width?: number; opacity?: number; endings?: [string, string] } = {}): ShapeInput | null {
  const { dx = 0, dy = 0 } = change;
  const input: ShapeInput = { kind: shape.kind, stroke: change.stroke ?? shape.stroke, interior: change.interior ?? shape.interior, width: change.width ?? shape.width, opacity: change.opacity ?? shape.opacity };
  if (shape.dash) input.dash = shape.dash;
  if (shape.kind === 'square' || shape.kind === 'circle') {
    if (!shape.rect) return null;
    input.rect = snappedBox({ ...shape.rect, x: shape.rect.x + dx, y: shape.rect.y + dy });
    return input;
  }
  if (!shape.points.length) return null;
  input.points = shape.points.map(([x, y]) => [snap(x + dx), snap(y + dy)]);
  if (isOpenKind(shape.kind)) input.endings = change.endings ?? shape.endings;
  return input;
}

/** The box a move keeps on the page: the points of a line (its arrowheads may reach past them), else the box. */
export function moveBounds(shape: AppShape): CommentRect | null {
  if (!shape.points.length) return shape.rect;
  const xs = shape.points.map(point => point[0]), ys = shape.points.map(point => point[1]);
  const x = Math.min(...xs), y = Math.min(...ys);
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y };
}

/** The part of `rect` on the page, or null when none of it is. A thin line keeps its zero size. */
export function onPage(rect: CommentRect | null): CommentRect | null {
  if (!rect || ![rect.x, rect.y, rect.width, rect.height].every(Number.isFinite)) return null;
  const x = Math.max(0, rect.x), y = Math.max(0, rect.y);
  const width = Math.min(1, rect.x + rect.width) - x, height = Math.min(1, rect.y + rect.height) - y;
  return width >= 0 && height >= 0 ? { x, y, width, height } : null;
}

/** Whether any part of the box a move keeps on the page is off it (a later crop). */
export function partlyOffPage(shape: AppShape): boolean {
  const bounds = moveBounds(shape);
  return !!bounds && (bounds.x < -EDGE || bounds.y < -EDGE || bounds.x + bounds.width > 1 + EDGE || bounds.y + bounds.height > 1 + EDGE);
}

/** Another app's shape as the annotation list offers it. */
export type OtherShape = { key: string; page: number; kind: ShapeKind; object: AnnotationRef; rect: CommentRect | null; move: ShapeOffer; style: ShapeOffer; unseen: boolean; line?: ShapePoint[]; arrow?: boolean; held?: ShapeReason };

export const appKey = (id: string) => `app:${id}`;
export const otherKey = (object: AnnotationRef) => `other:${object.number}.${object.generation}`;

export function otherShape(item: ViewOnlyAnnotation): OtherShape | null {
  const kind = SUBTYPE_KINDS[item.subtype];
  const object = item.shape?.object;
  if (!kind || !item.shape || !object) return null;
  return { key: otherKey(object), page: item.page, kind, object, rect: item.shape.rect, move: item.shape.move, style: item.shape.style, unseen: !!item.shape.unseen, line: item.shape.line, arrow: !!item.shape.arrow, held: item.shape.held };
}
