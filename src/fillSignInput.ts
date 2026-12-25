import type { CommentRect, MarkChange, MarkInput, PlacedMark, ShapePoint } from './bridge';

export type FillTool = 'text' | 'date' | 'tick' | 'cross' | 'dot' | 'signature';
export const FILL_TOOLS: readonly { tool: FillTool; name: string }[] = [{ tool: 'text', name: 'Text' }, { tool: 'date', name: 'Date' }, { tool: 'tick', name: 'Tick' }, { tool: 'cross', name: 'Cross' }, { tool: 'dot', name: 'Dot' }, { tool: 'signature', name: 'Signature' }];

/** A signature made in the dialog, ready to place. It lives only in this window's memory. */
export type SignatureToPlace =
  | { kind: 'text'; text: string }
  /** `strokes` are shares of the drawing's own box, y down; `aspect` is its width over its height. */
  | { kind: 'drawing'; strokes: ShapePoint[][]; aspect: number }
  | { kind: 'picture'; picture: string; aspect: number; url: string };

export type SignatureSize = 'small' | 'medium' | 'large';
/** The size of a typed signature and the width of a drawn one or a picture, in points. A tall one is at most half as high. */
export const SIGNATURE_SIZES: Record<SignatureSize, { text: number; width: number }> = { small: { text: 16, width: 100 }, medium: { text: 24, width: 150 }, large: { text: 36, width: 240 } };
export const MARK_SIZES: readonly number[] = [8, 10, 12, 14, 18, 24, 36];
export type FillStyle = { colour: number[]; textSize: number; markSize: number; signatureSize: SignatureSize };
export const FILL_DEFAULT_STYLE: FillStyle = { colour: [0, 0, 0], textSize: 12, markSize: 14, signatureSize: 'medium' };

/** The writer's line height as a multiple of the size. */
export const LINE_HEIGHT = 1.156;
/** The native limits for one drawn signature. */
export const MAX_SIGNATURE_STROKES = 128;
export const MAX_SIGNATURE_POINTS = 8_192;
const DRAWN_LINE = 1.5;

type Page = { width: number; height: number };
const usable = (point: ShapePoint, page: Page) => [...point, page.width, page.height].every(Number.isFinite) && page.width > 0 && page.height > 0;
const lineWidth = (size: number) => Math.max(.75, Math.min(6, size / 9));

/** Today as people here write it. Direction marks some locales add are left out. */
export const today = (now = new Date(), locale?: string) => new Intl.DateTimeFormat(locale, { year: 'numeric', month: '2-digit', day: '2-digit' }).format(now).replace(/[\u200e\u200f]/g, '');

/** The upper-left corner of a line of text whose left end is clicked at half its height. */
export function textCorner(point: ShapePoint, page: Page, size: number): ShapePoint | null {
  if (!usable(point, page)) return null;
  const height = Math.min(1, size * LINE_HEIGHT / page.height);
  return [Math.max(0, Math.min(1, point[0])), Math.max(0, Math.min(1 - height, point[1] - height / 2))];
}

/** How wide `text` is in Helvetica, whose widths Arial shares. Without a canvas, an average. */
const textWidth = (text: string, size: number) => {
  const context = typeof OffscreenCanvas === 'undefined' ? null : new OffscreenCanvas(1, 1).getContext('2d');
  if (!context) return text.length * size * .55;
  context.font = '100px Arial, Helvetica'; return context.measureText(text).width * size / 100;
};

/** Where Place on page puts something: the middle. A typed signature is centred there; a line still to be typed starts near the left edge, so that it has room. */
export function keyboardPoint(tool: FillTool, page: Page, style: FillStyle, signature: SignatureToPlace | null): ShapePoint {
  if (tool === 'text' || tool === 'date') return [.1, .5];
  if (tool !== 'signature' || signature?.kind !== 'text') return [.5, .5];
  return [Math.max(0, .5 - textWidth(signature.text, SIGNATURE_SIZES[style.signatureSize].text) / page.width / 2), .5];
}

/** The box of `width` by `height` points around `point`, made smaller to fit the page and kept on it. */
export function boxAround(point: ShapePoint, page: Page, width: number, height: number): CommentRect | null {
  if (!usable(point, page) || !(width > 0) || !(height > 0)) return null;
  const scale = Math.min(1, page.width * .9 / width, page.height * .9 / height);
  const w = Math.max(1, width * scale) / page.width, h = Math.max(1, height * scale) / page.height;
  const at = (centre: number, side: number) => Math.max(0, Math.min(1 - side, centre - side / 2));
  return { x: at(point[0], w), y: at(point[1], h), width: w, height: h };
}

/** What a click at `point` places with a tool that takes no typing. */
export function markAt(tool: FillTool, point: ShapePoint, page: Page, style: FillStyle, signature: SignatureToPlace | null): MarkInput | null {
  const { colour } = style;
  if (tool === 'tick' || tool === 'cross' || tool === 'dot') {
    const side = tool === 'dot' ? style.markSize / 2 : style.markSize;
    const box = boxAround(point, page, side, side);
    return box && { ...box, colour, kind: tool === 'dot' ? { dot: {} } : tool === 'tick' ? { tick: { width: lineWidth(side) } } : { cross: { width: lineWidth(side) } } };
  }
  if (tool !== 'signature' || !signature) return null;
  const size = SIGNATURE_SIZES[style.signatureSize];
  if (signature.kind === 'text') {
    const corner = textCorner(point, page, size.text);
    return corner && { x: corner[0], y: corner[1], colour, kind: { signatureText: { text: signature.text, size: size.text } } };
  }
  const width = Math.min(size.width, size.width / 2 * signature.aspect);
  const box = boxAround(point, page, width, width / signature.aspect);
  return box && { ...box, colour, kind: signature.kind === 'drawing' ? { signatureDrawing: { strokes: signature.strokes, width: DRAWN_LINE } } : { signaturePicture: { picture: signature.picture } } };
}

/** The strokes drawn on the pad, cut to their own box with a little room for the line. */
export function drawnSignature(strokes: readonly (readonly ShapePoint[])[]): SignatureToPlace | null {
  const points = strokes.flat();
  if (!points.length || !points.flat().every(Number.isFinite)) return null;
  const limits = points.reduce((box, [x, y]) => [Math.min(box[0], x), Math.min(box[1], y), Math.max(box[2], x), Math.max(box[3], y)], [Infinity, Infinity, -Infinity, -Infinity]);
  const room = Math.max(3, Math.max(limits[2] - limits[0], limits[3] - limits[1]) * .02);
  const [left, top] = [limits[0] - room, limits[1] - room], width = limits[2] - left + room, height = limits[3] - top + room;
  return { kind: 'drawing', aspect: width / height, strokes: strokes.filter(stroke => stroke.length).map(stroke => stroke.map(([x, y]): ShapePoint => [(x - left) / width, (y - top) / height])) };
}

/** Adds a point of the pen to the last stroke, unless it hardly moved. False when the stroke is full. */
export function addPoint(strokes: ShapePoint[][], point: ShapePoint): boolean {
  const stroke = strokes[strokes.length - 1];
  if (!stroke) return false;
  const last = stroke[stroke.length - 1];
  if (last && Math.hypot(point[0] - last[0], point[1] - last[1]) < 1) return true;
  if (stroke.length >= MAX_SIGNATURE_POINTS || strokes.reduce((sum, item) => sum + item.length, 0) >= MAX_SIGNATURE_POINTS) return false;
  stroke.push(point);
  return true;
}

export const isText = (mark: PlacedMark) => mark.kind === 'text' || mark.kind === 'signatureText';
export const isSignature = (mark: PlacedMark) => mark.kind.startsWith('signature');
export const markName = (mark: PlacedMark) => isSignature(mark) ? 'Signature' : { text: 'Text', tick: 'Tick', cross: 'Cross', dot: 'Dot', line: 'Line', box: 'Box' }[mark.kind as 'text'];

/** A move by displayed fractions. The mark keeps its size, so only its corner is sent. */
export const moved = (mark: PlacedMark, dx: number, dy: number): MarkChange | null => mark.rect && { x: mark.rect.x + dx, y: mark.rect.y + dy };

/** `mark`'s box scaled around its centre, kept on the page; null when it cannot change further. */
export function scaled(mark: PlacedMark, factor: number, page: Page): MarkChange | null {
  const { rect } = mark;
  if (!rect || isText(mark)) return null;
  const limit = Math.min(1 / rect.width, 1 / rect.height, factor);
  const width = rect.width * limit, height = rect.height * limit;
  if (width * page.width < 2 && factor < 1 || height * page.height < 2 && factor < 1 || limit === 1) return null;
  const at = (start: number, side: number, next: number) => Math.max(0, Math.min(1 - next, start + (side - next) / 2));
  return { x: at(rect.x, rect.width, width), y: at(rect.y, rect.height, height), width, height };
}
