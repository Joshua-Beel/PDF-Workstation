import { expect, it } from 'vitest';
import type { ComparedFile, TextComparison } from './bridge';
import { comparisonSummary, limitNote, pageRange, pageStates, progressText } from './comparison';

const pages = (count: number, from = 0) => Array.from({ length: count }, (_, index) => index + from);
const file = (value: Partial<ComparedFile> = {}): ComparedFile => ({ pageCount: 45, unsaved: false, compared: pages(42), noText: [], unreliable: [], unreadable: [], overLimit: [], ...value });
const comparison = (value: Partial<TextComparison> = {}): TextComparison => ({ old: file(), new: file(), hasText: true, changes: [], changeCount: 0, coarse: false, limit: null, ...value });
const PLACE = 'Where text is on a page was not compared: for example, an X moved to another box may not show.';
const ALWAYS = 'Only the text of the pages was compared, including text typed with Fill & Sign. Comments, text boxes, other marks added on top, pictures, drawings and form entries were not. Differences in spacing were ignored.';

it('says exactly what was compared and what was not (SM7 C1-6)', () => {
  const scans = file({ noText: pages(3, 42) });
  expect(comparisonSummary(comparison({ old: scans, new: scans }))).toBe(`No text differences found on 42 compared pages. ${PLACE} 3 pages have no text and were not compared. ${ALWAYS}`);
  expect(comparisonSummary(comparison({ old: file({ compared: [0] }), new: file({ compared: [0] }), changeCount: 1 }))).toBe(`1 text difference found on 1 compared page. ${PLACE} ${ALWAYS}`);
});

it('gives each file its own numbers when they differ', () => {
  const text = comparisonSummary(comparison({ old: file({ noText: [42], unreadable: [43], overLimit: [44] }), new: file({ compared: pages(40), noText: [40, 41], unreliable: [43] }), changeCount: 1_200, coarse: true }));
  expect(text).toContain('1,200 text differences found on 42 compared pages of the old file and 40 of the new file.');
  expect(text).toContain('1 page of the old file and 2 pages of the new file have no text and were not compared.');
  expect(text).toContain('1 page of the new file could not be read reliably, so differences there can be missing or wrong.');
  expect(text).toContain('1 page of the old file could not be read and was not compared.');
  expect(text).toContain('1 page of the old file was over the limit and was not compared.');
  expect(text).toContain('Some differences are shown larger than they are');
  expect(text).toContain(ALWAYS); expect(text).toContain(PLACE);
});

it('never reports a file without text, or only with unreliable text, as compared', () => {
  const none = file({ compared: [], noText: pages(45) });
  expect(comparisonSummary(comparison({ new: none, hasText: false }))).toMatch(/^Nothing was compared: no text was read in the new file\. 45 pages of the new file have no text/);
  expect(comparisonSummary(comparison({ old: none, hasText: false }))).toMatch(/^Nothing was compared: no text was read in the old file\./);
  expect(comparisonSummary(comparison({ old: none, new: none, hasText: false }))).toMatch(/^Nothing was compared: no text was read in either file\. 45 pages have no text/);
  expect(comparisonSummary(comparison({ new: file({ compared: [], unreliable: [0] }) }))).toMatch(/^Some characters could not be read, so there can be differences that are not shown\. No page could be compared reliably\. Where text is on a page was not compared/);
  expect(comparisonSummary(comparison({ new: none, hasText: false }))).not.toContain(PLACE);
});

it('never says that nothing differs while a character is unread', () => {
  const unread = file({ compared: pages(41), unreliable: [41] });
  for (const value of [{ old: unread, new: unread }, { old: unread }, { new: unread }]) {
    const text = comparisonSummary(comparison(value));
    expect(text).toMatch(/^Some characters could not be read, so there can be differences that are not shown\. None were found on 4[12] compared pages/);
    expect(text).not.toMatch(/no (text )?differences/i);
    expect(text).toContain('could not be read reliably');
  }
  expect(comparisonSummary(comparison({ new: unread, changeCount: 1 }))).toMatch(/^1 text difference found/);
});

it('never claims that files are identical or unchanged', () => {
  for (const hasText of [true, false]) for (const changeCount of [0, 2]) for (const limit of ['pages', 'text', 'time', null] as const) {
    const value = comparison({ hasText, changeCount, limit });
    expect(comparisonSummary(value) + limitNote(value)).not.toMatch(/identical|no changes|unchanged|the same|match/i);
  }
});

it('gives progress in steps of ten percent', () => {
  const at = (pagesDone: number, comparing = false) => progressText({ comparing, pagesDone, pageCount: 1_500 });
  expect([progressText(null), at(0), at(149), at(150), at(1_499), at(1_500, true)]).toEqual(['Starting…', 'Reading the pages: 0%', 'Reading the pages: 0%', 'Reading the pages: 10%', 'Reading the pages: 90%', 'Comparing the text…']);
});

it('names the pages of each state', () => {
  expect(pageStates(file({ compared: [0, 1, 2, 5], noText: [3], unreliable: [4], unreadable: [6], overLimit: [7, 8] }))).toBe('Compared: 1–3, 6. No text: 4. Not read reliably: 5. Could not be read: 7. Over the limit: 8–9.');
  expect([pageRange([0, 0]), pageRange([1, 3])]).toEqual(['page 1', 'pages 2–4']);
});
