import type { ComparedFile, ComparisonProgress, TextComparison } from './bridge';
import { pageList } from './redaction';

const count = (value: number, one: string, many = `${one}s`) => `${value.toLocaleString('en-US')} ${value === 1 ? one : many}`;
const same = (a: number[], b: number[]) => a.length === b.length && a.every((page, index) => page === b[index]);

/** "3 pages have …" when it is the same pages in both files, otherwise each file with its own number. */
function pagesThat(old: number[], next: number[], one: string, many: string): string {
  if (!old.length && !next.length) return '';
  if (same(old, next)) return `${count(old.length, 'page')} ${old.length === 1 ? one : many}.`;
  const parts = [old.length && `${count(old.length, 'page')} of the old file`, next.length && `${count(next.length, 'page')} of the new file`].filter(Boolean);
  return `${parts.join(' and ')} ${old.length + next.length === 1 ? one : many}.`;
}

/** What was found and, always with it, what was not compared. It never says that two files are identical. */
export function comparisonSummary({ old, new: next, hasText, changeCount, coarse }: TextComparison): string {
  const where = old.compared.length === next.compared.length ? count(old.compared.length, 'compared page') : `${count(old.compared.length, 'compared page')} of the old file and ${next.compared.length.toLocaleString('en-US')} of the new file`;
  const reliable = old.compared.length > 0 && next.compared.length > 0;
  const empty = old.compared.length + old.unreliable.length ? 'the new file' : next.compared.length + next.unreliable.length ? 'the old file' : 'either file';
  const found = changeCount ? count(changeCount, 'text difference') : 'No text differences';
  // A character that was not read can hide a difference, so such a result never says that there are none.
  const unread = !changeCount && old.unreliable.length + next.unreliable.length > 0;
  return [
    !hasText ? `Nothing was compared: no text was read in ${empty}.` : unread ? `Some characters could not be read, so there can be differences that are not shown. ${reliable ? `None were found on ${where}.` : 'No page could be compared reliably.'}` : reliable ? `${found} found on ${where}.` : `${found} found, but no page could be compared reliably.`,
    hasText && 'Where text is on a page was not compared: for example, an X moved to another box may not show.',
    pagesThat(old.noText, next.noText, 'has no text and was not compared', 'have no text and were not compared'),
    pagesThat(old.unreliable, next.unreliable, 'could not be read reliably, so differences there can be missing or wrong', 'could not be read reliably, so differences there can be missing or wrong'),
    pagesThat(old.unreadable, next.unreadable, 'could not be read and was not compared', 'could not be read and were not compared'),
    pagesThat(old.overLimit, next.overLimit, 'was over the limit and was not compared', 'were over the limit and were not compared'),
    'Only the text of the pages was compared, including text typed with Fill & Sign. Comments, text boxes, other marks added on top, pictures, drawings and form entries were not. Differences in spacing were ignored.',
    coarse && 'Some differences are shown larger than they are, because finding the exact words took too long.',
  ].filter(Boolean).join(' ');
}

const LIMITS = { pages: 'The comparison stopped at 2,000 pages.', text: 'Some pages were left out because of the limit for text.', time: 'The comparison stopped at the time limit.' };
export const limitNote = ({ limit }: TextComparison): string => limit ? LIMITS[limit] : '';

/** In steps of ten percent, so that a screen reader is not kept talking. */
export const progressText = (progress: ComparisonProgress | null): string => !progress ? 'Starting…' : progress.comparing ? 'Comparing the text…' : `Reading the pages: ${Math.floor(10 * progress.pagesDone / Math.max(1, progress.pageCount)) * 10}%`;

/** Every page of a file by what happened to it, for example "Compared: 1–40. No text: 41, 42." */
export const pageStates = (file: ComparedFile): string => ([
  ['Compared', file.compared], ['No text', file.noText], ['Not read reliably', file.unreliable], ['Could not be read', file.unreadable], ['Over the limit', file.overLimit],
] as const).filter(([, pages]) => pages.length).map(([label, pages]) => `${label}: ${pageList([...pages])}.`).join(' ');

export const pageRange = ([first, last]: [number, number]): string => first === last ? `page ${first + 1}` : `pages ${first + 1}–${last + 1}`;
