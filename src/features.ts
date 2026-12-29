/**
 * The one list of what works. Every in-app "what can this do" text comes from here, and
 * features.test.tsx fails when it and the feature bullets in docs/features.md disagree.
 */
type Feature = {
  name: string;
  /** Titles of the docs/features.md bullets this entry covers. */
  docs: string[];
  /** The All tools entry that launches it, when there is one. */
  tool?: string;
  /** Present only in builds that carry the OCR engine. */
  ocr?: boolean;
};

export const features: Feature[] = [
  { name: 'reading', docs: ['Reading', 'Drop to open', 'Open with', 'Pages sidebar', 'Page labels', 'Bookmarks', 'Passwords', 'Document properties'] },
  { name: 'text selection and search', docs: ['Page text', 'On-page text selection', 'Search'] },
  { name: 'saving attachments', docs: ['Attachments'] },
  { name: 'printing', docs: ['Printing'] },
  { name: 'Create a PDF', tool: 'Create a PDF', docs: ['Create a PDF from an image', 'Create a PDF from multiple images'] },
  { name: 'Combine files', tool: 'Combine files', docs: ['Combining'] },
  { name: 'Organize pages', tool: 'Organize pages', docs: ['Organizing pages', 'Saving'] },
  { name: 'Export page as image', tool: 'Export a PDF', docs: ['Export page as image'] },
  { name: 'Comment', tool: 'Comment', docs: ['Comments and highlights'] },
  { name: 'Draw', docs: ['Draw'] },
  { name: 'Shapes', docs: ['Shapes'] },
  { name: 'Compare files (page text only)', tool: 'Compare files', docs: ['Compare files'] },
  { name: 'Text boxes', docs: ['Text boxes'] },
  { name: 'Fill forms (supported fields only)', tool: 'Fill forms', docs: ['Fill forms'] },
  { name: 'Fill & Sign', tool: 'Fill & Sign', docs: ['Fill & Sign'] },
  { name: 'raster redaction', tool: 'Redact a PDF', docs: ['Raster redaction'] },
  { name: 'strict text and image replacement', docs: ['Replace strict text in a new copy', 'Replace a strict full-page image in a new copy'] },
  { name: 'OCR', tool: 'Scan & OCR', ocr: true, docs: ['Current-page OCR', 'Searchable OCR copy', 'OCR changes since 0.3.1', 'Searchable OCR copy of a large document', 'Searchable copy that keeps the pages'] },
  { name: 'themes and recent files', docs: ['Workspace'] },
];

const working = (ocrAvailable: boolean) => features.filter(feature => ocrAvailable || !feature.ocr);
const sentence = (names: string[]) => `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;

export const toolWorks = (tool: string, ocrAvailable: boolean) => working(ocrAvailable).some(feature => feature.tool === tool);
/** No build has it. OCR left out of a build is unavailable, not planned. */
export const toolPlanned = (tool: string) => !toolWorks(tool, true);
export const workingTools = (ocrAvailable: boolean) => sentence(working(ocrAvailable).flatMap(feature => feature.tool ? [feature.name] : []));
export const workingSummary = (ocrAvailable: boolean) =>
  `Working now: ${working(ocrAvailable).map(feature => feature.name).join('; ')}.${ocrAvailable ? '' : ' OCR is not available in this build.'}`;
/** Added to "About this build" when the desktop side could not switch WebView2's autofill off. */
export const autofillWarning = 'Warning: autofill and password saving could not be switched off.';
export const buildSummary = (ocrAvailable: boolean) =>
  `${workingSummary(ocrAvailable)} Save a Copy writes a new file and preserves your original. General text editing and certificate signatures are not implemented yet.`;
