import type { RasterRedactionRect, RedactionOutcome } from './bridge';
import type { DocumentInfo, PageSize } from './model';

// Wording to be approved by Joshua.
export const WIDTH_WARNING = 'The width of a box can help someone guess what was under it. For sensitive words, cover the whole line. Anything that sticks out past a box stays visible.';
export const EDGE_WARNING = 'Something continues past the edge of this box.';
export const SEARCHABLE_NOTE = 'Searchable by OCR. Some words may be wrong or missing.';

/** What is said about the text of a copy that was just saved; empty for a copy of pictures only that nobody asked to be more. */
export function outcomeNotice({ searchable, leftOut, imageOnly }: Extract<RedactionOutcome, { kind: 'saved' }>, asked: boolean): string {
  if (!asked) return '';
  const left = leftOut ? ` ${leftOut.toLocaleString('en-US')} ${leftOut === 1 ? 'word' : 'words'} on or near marked lines ${leftOut === 1 ? 'was' : 'were'} left out.` : '';
  const pictures = imageOnly.length ? ` Pages without searchable text: ${pageList(imageOnly)}.` : '';
  return `${searchable ? SEARCHABLE_NOTE : 'No searchable text was added to the redacted copy.'}${left}${pictures}`;
}

export const MAX_MARKS_PER_PAGE = 256;
export const MAX_MARKS = 4096;
/** A mark may reach this far past the page edge (screen rounding) and is cut there. Same rule and test cases as clamp_mark in raster_redaction.rs. */
const EDGE_TOLERANCE = 0.01;
const SIZE_TOLERANCE = 0.01;
export const NO_MARKS: RasterRedactionRect[] = [];

/** Marks by page index in the current page order. `skipped` holds pages an area could not be repeated on; `notice` is what the last action has to tell. */
export type RedactionDraft = { id: number; revision: number; pages: Record<number, RasterRedactionRect[]>; skipped: number[]; notice: string };

export const newRedactionDraft = (document: Pick<DocumentInfo, 'id' | 'revision'>): RedactionDraft => ({ id: document.id, revision: document.revision, pages: {}, skipped: [], notice: '' });

export const markedPages = (draft: RedactionDraft): number[] => Object.keys(draft.pages).map(Number).filter(page => draft.pages[page].length > 0).sort((a, b) => a - b);
export const markCount = (draft: RedactionDraft): number => Object.values(draft.pages).reduce((sum, marks) => sum + marks.length, 0);

/** The mark cut to its page, or null when it is empty, not a number or further outside than the tolerance. */
export function clampMark(size: PageSize, { x, y, width, height }: RasterRedactionRect): RasterRedactionRect | null {
  const right = x + width, bottom = y + height;
  if (![x, y, right, bottom].every(Number.isFinite) || !(width > 0) || !(height > 0)) return null;
  if (x < -EDGE_TOLERANCE || y < -EDGE_TOLERANCE || right > size.width + EDGE_TOLERANCE || bottom > size.height + EDGE_TOLERANCE) return null;
  if (x >= 0 && y >= 0 && right <= size.width && bottom <= size.height) return { x, y, width, height };
  const left = Math.max(0, x), top = Math.max(0, y);
  const clamped = { x: left, y: top, width: Math.min(right, size.width) - left, height: Math.min(bottom, size.height) - top };
  return clamped.width > 0 && clamped.height > 0 ? clamped : null;
}

const fits = (draft: RedactionDraft, page: number) => (draft.pages[page]?.length ?? 0) < MAX_MARKS_PER_PAGE && markCount(draft) < MAX_MARKS;
const withMark = (draft: RedactionDraft, page: number, mark: RasterRedactionRect): RedactionDraft => ({ ...draft, pages: { ...draft.pages, [page]: [...(draft.pages[page] ?? []), mark] } });

/** Adds a drawn area. An area that is not added is always said so in `notice`. */
export function addMark(draft: RedactionDraft | null, document: DocumentInfo | undefined, page: number, rect: RasterRedactionRect): RedactionDraft | null {
  if (!draft) return null;
  const refused = (reason: string) => ({ ...draft, notice: `That area was not added: ${reason}` });
  if (!document || draft.id !== document.id || draft.revision !== document.revision || !document.pages[page]) return refused('the document changed. Start redaction again.');
  const mark = clampMark(document.pages[page], rect);
  if (!mark) return refused('it is empty or reaches outside the page.');
  if (!fits(draft, page)) return refused(`the limit is ${MAX_MARKS_PER_PAGE} areas on a page and ${MAX_MARKS.toLocaleString('en-US')} in one copy.`);
  return { ...withMark(draft, page, mark), notice: '' };
}

export function removeMark(draft: RedactionDraft, page: number, index: number): RedactionDraft {
  return { ...draft, notice: '', pages: { ...draft.pages, [page]: (draft.pages[page] ?? []).filter((_, current) => current !== index) } };
}

/** Repeats one area at the same position on other pages of the same displayed size. Pages of another size, or that are full, are skipped and listed. */
export function applyToPages(draft: RedactionDraft, document: DocumentInfo, page: number, index: number, targets: number[]): RedactionDraft {
  const mark = draft.pages[page]?.[index], size = document.pages[page];
  if (!mark || !size || draft.id !== document.id || draft.revision !== document.revision) return draft;
  let next = draft, added = 0;
  const skipped: number[] = [];
  for (const target of [...new Set(targets)].sort((a, b) => a - b)) {
    const other = document.pages[target];
    if (target === page || !other || next.pages[target]?.some(({ x, y, width, height }) => x === mark.x && y === mark.y && width === mark.width && height === mark.height)) continue;
    const sameSize = Math.abs(other.width - size.width) <= SIZE_TOLERANCE && Math.abs(other.height - size.height) <= SIZE_TOLERANCE;
    const clamped = sameSize ? clampMark(other, mark) : null;
    if (!clamped || !fits(next, target)) { skipped.push(target); continue; }
    next = withMark(next, target, clamped); added++;
  }
  const notice = `Same position marked on ${added} more ${added === 1 ? 'page' : 'pages'}.${skipped.length ? ` Skipped (another page size, or full): ${pageList(skipped)}.` : ''} Check each page: the content there can differ.`;
  return { ...next, skipped: [...new Set([...draft.skipped, ...skipped])].sort((a, b) => a - b), notice };
}

/** Page indexes as people read them: 0,1,2,6 is "1–3, 7". */
export function pageList(pages: number[]): string {
  const runs: [number, number][] = [];
  for (const page of pages) { const last = runs[runs.length - 1]; if (last && page === last[1] + 1) last[1] = page; else runs.push([page, page]); }
  return runs.map(([from, to]) => from === to ? `${from + 1}` : `${from + 1}–${to + 1}`).join(', ');
}

export const suggestedRedactionName = (name: string): string => `${name.replace(/(?<=.)\.[^.]*$/, '') || 'document'}-redacted.pdf`;

export const redactionRequest = (draft: RedactionDraft) => ({ id: draft.id, revision: draft.revision, pages: markedPages(draft).map(page => ({ page, rectangles: draft.pages[page] })) });
