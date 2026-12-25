import type { AnnotationRef, AppTextBox, CommentRect, ShapeOffer, ShapePoint, ShapeReason, TextBoxInput, ViewOnlyAnnotation } from './bridge';
import { snappedBox } from './shapeInput';

export type TextBoxStyle = { size: number; textColour: number[] };
/** Sent with every new box; the font (Helvetica), no fill and no border are the native defaults. */
export const TEXT_BOX_DEFAULT_STYLE: TextBoxStyle = { size: 12, textColour: [0, 0, 0] };
export const TEXT_BOX_SIZES: readonly number[] = [8, 9, 10, 11, 12, 14, 16, 18, 20, 24, 28, 36, 48, 72];
/** The native layout's space around the text, in points, and its line height as a multiple of the size. */
export const TEXT_BOX_PADDING = 2;
export const TEXT_BOX_LEADING = 1.2;
/** The box a click places, in points; a drag narrower or lower than the smallest takes that side from here too. */
export const TEXT_BOX_DEFAULT_BOX = { width: 200, height: 60 };
const SMALLEST = 8;

/** Text the native side takes as blank: a box is not made for it, and nothing is lost by dropping it. */
export const blankText = (text: string) => !text.trim();

/** The new box a click or drag from `start` to `end` (displayed fractions) places, kept on the page. */
export function placedBox(start: ShapePoint, end: ShapePoint, pageWidth: number, pageHeight: number): CommentRect | null {
  if (![...start, ...end, pageWidth, pageHeight].every(Number.isFinite) || pageWidth <= 0 || pageHeight <= 0) return null;
  const side = (from: number, to: number, page: number, usual: number): [number, number] => {
    const drawn = Math.abs(to - from);
    const length = drawn * page < SMALLEST ? Math.min(1, usual / page) : drawn;
    return [Math.max(0, Math.min(from, to, 1 - length)), length];
  };
  const [x, width] = side(start[0], end[0], pageWidth, TEXT_BOX_DEFAULT_BOX.width);
  const [y, height] = side(start[1], end[1], pageHeight, TEXT_BOX_DEFAULT_BOX.height);
  return { x, y, width, height };
}

/**
 * `update_text_box` input for the app's own box. Values left out stay as they are, and the listed rectangle is sent
 * back untouched unless the box moves, so that a box a later crop cut can still be edited.
 */
export function textBoxUpdate(box: AppTextBox, change: { dx?: number; dy?: number; text?: string; size?: number; textColour?: number[]; fill?: number[] } = {}): TextBoxInput | null {
  if (!box.rect) return null;
  const { dx = 0, dy = 0, text = box.text, size, textColour, fill } = change;
  const rect = dx || dy ? snappedBox({ ...box.rect, x: box.rect.x + dx, y: box.rect.y + dy }) : box.rect;
  return { rect, text, ...(size !== undefined && { size }), ...(textColour && { textColour }), ...(fill && { fill }) };
}

/** Another app's text box as the annotation list offers it. */
export type OtherTextBox = { key: string; page: number; object: AnnotationRef; rect: CommentRect | null; move: ShapeOffer; edit: ShapeOffer; textColour: ShapeOffer; unseen: boolean; held?: ShapeReason };

export const textBoxKey = (id: string) => `text:${id}`;

export function otherTextBoxOf(item: ViewOnlyAnnotation): OtherTextBox | null {
  const box = item.textBox;
  if (!box?.object) return null;
  return { key: `other-text:${box.object.number}.${box.object.generation}`, page: item.page, object: box.object, rect: box.rect, move: box.move, edit: box.edit, textColour: box.textColour, unseen: !!box.unseen, held: box.held };
}

export const canChange = (box: OtherTextBox) => box.move.allowed || box.edit.allowed || box.textColour.allowed;
