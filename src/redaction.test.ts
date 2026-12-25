import { expect, it } from 'vitest';
import { addMark, applyToPages, clampMark, markCount, markedPages, newRedactionDraft, pageList, redactionRequest, removeMark, suggestedRedactionName, type RedactionDraft } from './redaction';
import type { DocumentInfo, PageSize } from './model';
import cases from './redactionClampCases.json';

const letter: PageSize = { width: 612, height: 792 };
const documentWith = (pages: PageSize[]): DocumentInfo => ({ id: 1, revision: 2, name: 'source.pdf', path: 'C:/source.pdf', pages, dirty: false, can_undo: false, can_redo: false });
const mark = { x: 10, y: 20, width: 30, height: 40 };
const many = (count: number) => Array.from({ length: count }, (_, index) => ({ x: index / 10, y: 2, width: 3, height: 4 }));

it('cuts marks at the page edge by the rule shared with the Rust side', () => {
  expect(cases.length).toBeGreaterThanOrEqual(10);
  for (const { name, page: [width, height], mark: [x, y, w, h], clamped } of cases) {
    const actual = clampMark({ width, height }, { x, y, width: w, height: h });
    expect(actual && [actual.x, actual.y, actual.x + actual.width, actual.y + actual.height], name).toEqual(clamped);
  }
  for (const bad of [Number.NaN, Infinity, -Infinity]) expect(clampMark(letter, { ...mark, x: bad })).toBeNull();
});

it('keeps marks by page and says why an area was not added', () => {
  const document = documentWith([letter, letter]);
  let draft = newRedactionDraft(document);
  draft = addMark(draft, document, 1, mark)!;
  draft = addMark(draft, document, 0, mark)!;
  draft = addMark(draft, document, 1, { ...mark, y: 100 })!;
  expect([markedPages(draft), markCount(draft), draft.notice]).toEqual([[0, 1], 3, '']);
  expect(redactionRequest(draft)).toEqual({ id: 1, revision: 2, pages: [{ page: 0, rectangles: [mark] }, { page: 1, rectangles: [mark, { ...mark, y: 100 }] }] });
  for (const [target, page, rect] of [[document, 0, { ...mark, x: -1 }], [document, 0, { ...mark, width: 0 }], [document, 2, mark], [{ ...document, revision: 3 }, 0, mark], [undefined, 0, mark]] as const) {
    const refused = addMark(draft, target, page, rect)!;
    expect(refused.notice).toContain('That area was not added');
    expect(refused.pages).toBe(draft.pages);
  }
  expect(addMark(null, document, 0, mark)).toBeNull();
  const removed = removeMark(removeMark(draft, 0, 0), 1, 0);
  expect(redactionRequest(removed).pages).toEqual([{ page: 1, rectangles: [{ ...mark, y: 100 }] }]);
});

it('stops at 256 areas on a page and 4,096 in all', () => {
  const document = documentWith(Array.from({ length: 17 }, () => letter));
  const page: RedactionDraft = { ...newRedactionDraft(document), pages: { 0: many(255) } };
  const full = addMark(page, document, 0, mark)!;
  expect([markCount(full), full.notice]).toEqual([256, '']);
  const over = addMark(full, document, 0, mark)!;
  expect(markCount(over)).toBe(256);
  expect(over.notice).toContain('256 areas on a page and 4,096');
  const all: RedactionDraft = { ...page, pages: Object.fromEntries(Array.from({ length: 16 }, (_, index) => [index, many(256)])) };
  const refused = addMark(all, document, 16, mark)!;
  expect([markCount(refused), refused.pages]).toEqual([4096, all.pages]);
  expect(refused.notice).toContain('not added');
});

it('repeats an area only on pages of the same displayed size and lists the skipped ones', () => {
  const document = documentWith([letter, { width: 612.009, height: 792 }, { width: 612.02, height: 792 }, { width: 792, height: 612 }, letter, letter]);
  let draft: RedactionDraft = { ...newRedactionDraft(document), pages: { 0: [mark], 5: many(256) } };
  draft = applyToPages(draft, document, 0, 0, [0, 1, 2, 3, 4, 4, 5]);
  expect([draft.pages[1], draft.pages[2], draft.pages[3], draft.pages[4], draft.pages[5].length]).toEqual([[mark], undefined, undefined, [mark], 256]);
  expect(draft.skipped).toEqual([2, 3, 5]);
  expect(draft.notice).toBe('Same position marked on 2 more pages. Skipped (another page size, or full): 3–4, 6. Check each page: the content there can differ.');
  expect(draft.notice).not.toContain('same content');
  const again = applyToPages(draft, document, 0, 0, [1, 4]);
  expect([again.pages, again.skipped]).toEqual([draft.pages, [2, 3, 5]]);
  expect(applyToPages(draft, { ...document, revision: 9 }, 0, 0, [1])).toBe(draft);
});

it('writes page lists and the suggested name the way people read them', () => {
  expect(pageList([0, 1, 2, 6, 8, 9])).toBe('1–3, 7, 9–10');
  expect([suggestedRedactionName('a.b.pdf'), suggestedRedactionName('plain'), suggestedRedactionName('')]).toEqual(['a.b-redacted.pdf', 'plain-redacted.pdf', 'document-redacted.pdf']);
});
