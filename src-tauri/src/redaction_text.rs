//! The invisible text layer of a redacted copy, recognised from the page picture that is already blacked.
//!
//! The only input is a `BlackedPage`: there is no document, page number or revision here, so nothing in this file can
//! ask the source PDF for its text, forms, comments or another render. The engine reads the very pixels the copy
//! stores. What it reads is then thinned: a word is dropped when the box the engine found, or the taller box the writer
//! draws, comes near a mark, and when ink inside its box runs on into a mark. A dropped word never reaches the writer,
//! so its characters are not in the font's character map either. Losing a neighbour is acceptable; keeping a piece of a
//! covered word is not. Letters spaced as widely as words are followed from the mark as well, but only for as far as
//! the pixels show the spacing, so the app says that a piece of such a word can remain.
//!
//! `KeptText` has private fields and `page_text` is the only thing that makes one, so the writer cannot be given text
//! from anywhere else.

use crate::ocr_preprocess::{map_words_to_page, Skew};
use crate::ocr_process::{OcrCancellation, OcrOperation, OcrProcessError, OcrProcessRunner, OCR_INPUT_LIMIT, OCR_MAX_EDGE};
use crate::raster_redaction::{BlackedPage, RedactionPage};
use crate::searchable_ocr::{map_words_to_display, parse_tesseract_tsv, OcrWord};
use crate::searchable_pdf::SearchableWord;

/// A word this close to a mark, in pixels, is dropped.
const MARGIN: f64 = 3.0;
/// The margin grows with the text: a letter left over beside a mark stands a letter gap away from it.
const MARGIN_ACROSS: f64 = 0.25;
const MARGIN_DOWN: f64 = 0.1;
/// A leftover piece can be much smaller than its line, so a mark's own height counts too, up to this many pixels.
const MARK_HEIGHT: f64 = 60.0;
/// Letters spaced so widely that each looks like a word of its own are followed too: over gaps up to this many times
/// the size of the text, and blocks of ink up to this many times as wide. A longer block is taken for an ordinary word, unless gaps over this part
/// of the margin cut it into short ones: ordinary letters stand closer together than that.
const SPACED_GAP: f64 = 1.5;
const SPACED_BLOCK: f64 = 2.0;
const SPACED_LETTERS: f64 = 0.5;
/// A pixel this far from the page's paper colour, in any channel, counts as ink.
const INK: u8 = 24;

/// Why recognition stopped. `Failed` is shown to the user and never holds anything the engine printed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TextStop { Cancelled, Failed(&'static str) }

pub(crate) const UNAVAILABLE: &str = "Text recognition is not available in this build.";
pub(crate) const BUSY: &str = "Text recognition is busy with another job.";
const TIMED_OUT: &str = "Text recognition took too long.";
const STOPPED: &str = "Text recognition stopped.";
const REFUSED: &str = "The recognised text could not be used.";

pub(crate) trait Recognizer {
    /// Recognises one binary PPM picture and returns the engine's table and the rotation it was read under.
    fn table(&self, picture: &[u8]) -> Result<(String, Skew), TextStop>;
}

/// The app's OCR engine, held for one whole job.
pub(crate) struct Engine { runner: OcrProcessRunner, operation: OcrOperation }

impl Engine {
    pub(crate) fn begin(runner: OcrProcessRunner, cancellation: &OcrCancellation) -> Result<Self, TextStop> {
        let operation = OcrOperation::try_begin(cancellation).map_err(stop)?;
        Ok(Self { runner, operation })
    }
}

fn stop(error: OcrProcessError) -> TextStop {
    match error {
        OcrProcessError::Cancelled => TextStop::Cancelled,
        OcrProcessError::Busy => TextStop::Failed(BUSY),
        OcrProcessError::TimedOut => TextStop::Failed(TIMED_OUT),
        _ => TextStop::Failed(STOPPED),
    }
}

impl Recognizer for Engine {
    fn table(&self, picture: &[u8]) -> Result<(String, Skew), TextStop> {
        self.runner.recognize_p6_tsv_background(picture, &self.operation).map(|output| (output.text, output.skew)).map_err(stop)
    }
}

fn header(width: u32, height: u32) -> String { format!("P6\n{width} {height}\n255\n") }

/// Whether a page's picture is larger than the engine takes. Known from the plan, before anything is rendered.
pub(crate) fn over_limit(page: &RedactionPage) -> bool {
    let bytes = header(page.image_width, page.image_height).len() as u64 + u64::from(page.image_width) * u64::from(page.image_height) * 3;
    bytes > OCR_INPUT_LIMIT as u64 || page.image_width as usize > OCR_MAX_EDGE || page.image_height as usize > OCR_MAX_EDGE
}

/// The words of one page that stay clear of its marks. Only `page_text` makes one.
pub(crate) struct KeptText { words: Vec<SearchableWord>, left_out: u32, blocked: Vec<[f64; 4]> }

impl KeptText {
    pub(crate) fn words(&self) -> &[SearchableWord] { &self.words }
    /// How many recognised words were dropped near marks. The words themselves are gone.
    pub(crate) fn left_out(&self) -> u32 { self.left_out }
    /// Whether a box (left, top, width, height in points) stays off every mark.
    pub(crate) fn clear(&self, left: f64, top: f64, width: f64, height: f64) -> bool {
        self.blocked.iter().all(|&[x0, y0, x1, y1]| left + width <= x0 || left >= x1 || top + height <= y0 || top >= y1)
    }
}

/// Recognises one blacked page and keeps the words that are clear of its marks.
pub(crate) fn page_text(page: &BlackedPage, recognizer: &dyn Recognizer) -> Result<KeptText, TextStop> {
    let refused = |_: String| TextStop::Failed(REFUSED);
    let (width, height) = page.image_size();
    let (page_width, page_height) = page.page_size();
    let mut picture = header(width, height).into_bytes();
    picture.extend_from_slice(page.rgb());
    let (table, skew) = recognizer.table(&picture)?;
    drop(picture);
    let (read_width, read_height) = skew.recognition_size(width, height);
    let mut parsed = parse_tesseract_tsv(table.as_bytes(), read_width, read_height).map_err(refused)?;
    drop(table);
    map_words_to_page(&mut parsed, skew, width, height);

    let marks = page.marked_pixels();
    let ink = Ink::of(page.rgb(), width as usize, height as usize, &marks);
    let found = parsed.words.len();
    parsed.words.retain(|word| marks.iter().all(|mark| !near(word, *mark) && !ink.runs_on(word, *mark) && !ink.spaced_out(word, *mark)) && !ink.joins(word));
    let left_out = (found - parsed.words.len()) as u32;
    parsed.extracted_text = String::new();
    let words = map_words_to_display(&parsed, f64::from(page_width), f64::from(page_height)).map_err(refused)?.into_iter()
        .map(|word| {
            // The last bit of a scaled box may reach past the page; the writer refuses that.
            let (x, y) = (word.x.min(f64::from(page_width)), word.y.min(f64::from(page_height)));
            SearchableWord { x, y, width: word.width.min(f64::from(page_width) - x), height: word.height.min(f64::from(page_height) - y), text: word.text }
        }).collect::<Vec<_>>();
    if words.iter().any(|word| word.width <= 0.0 || word.height <= 0.0) { return Err(TextStop::Failed(REFUSED)); }
    let (across, down) = (f64::from(page_width) / f64::from(width), f64::from(page_height) / f64::from(height));
    let blocked = marks.iter().map(|[left, top, right, bottom]| [*left as f64 * across, *top as f64 * down, *right as f64 * across, *bottom as f64 * down]).collect();
    Ok(KeptText { words, left_out, blocked })
}

/// Whether the word's own box or the box the writer draws (the whole line's height) meets the mark grown on every side.
fn near(word: &OcrWord, mark: [usize; 4]) -> bool {
    let [left, top, right, bottom] = mark;
    let (across, down) = margins(word, mark);
    let (x0, x1) = (f64::from(word.left), f64::from(word.left + word.width));
    let y0 = f64::from(word.top.min(word.line_top));
    let y1 = f64::from((word.top + word.height).max(word.line_top + word.line_height));
    x0 <= right as f64 + across && x1 >= left as f64 - across && y0 <= bottom as f64 + down && y1 >= top as f64 - down
}

/// How large the text at a mark is: the word's line, or the mark when that is higher.
fn size(word: &OcrWord, [_, top, _, bottom]: [usize; 4]) -> f64 { f64::from(word.line_height.max(word.height)).max(((bottom - top) as f64).min(MARK_HEIGHT)) }

/// How far a word must be from a mark, sideways and up or down, in pixels.
fn margins(word: &OcrWord, mark: [usize; 4]) -> (f64, f64) {
    let size = size(word, mark);
    ((size * MARGIN_ACROSS).max(MARGIN), (size * MARGIN_DOWN).max(MARGIN))
}

/// The ink outside the marks: all of it, and what is joined to a mark. Both are empty when the page has no marks.
struct Ink { width: usize, height: usize, all: Vec<bool>, reached: Vec<bool> }

impl Ink {
    fn of(rgb: &[u8], width: usize, height: usize, marks: &[[usize; 4]]) -> Self {
        let (all, reached) = ink_reached(rgb, width, height, marks);
        Self { width, height, all, reached }
    }

    /// Whether ink that is joined to a mark lies inside the word's box.
    fn joins(&self, word: &OcrWord) -> bool {
        if self.reached.is_empty() { return false; }
        (word.top as usize..(word.top + word.height) as usize).any(|y| self.reached[y * self.width + word.left as usize..y * self.width + (word.left + word.width) as usize].iter().any(|ink| *ink))
    }

    /// The rows of the word's line, if a mark lies on that line.
    fn line(&self, word: &OcrWord, [_, top, _, bottom]: [usize; 4], down: f64) -> Option<std::ops::Range<usize>> {
        let first = word.top.min(word.line_top) as usize;
        let last = ((word.top + word.height).max(word.line_top + word.line_height) as usize).min(self.height);
        (first as f64 <= bottom as f64 + down && last as f64 >= top as f64 - down).then_some(first..last)
    }

    /// Whether the word is on the same line as a mark, with no gap as wide as a space between them. The engine can read
    /// what is left of one word as several, so a piece further along is found by following the letters from the mark.
    fn runs_on(&self, word: &OcrWord, mark: [usize; 4]) -> bool {
        let [left, _, right, _] = mark;
        let (across, down) = margins(word, mark);
        let Some(line) = self.line(word, mark, down) else { return false };
        let (start, end) = (word.left as usize, (word.left + word.width) as usize);
        let between = if start >= right { right..start } else if end <= left { end..left } else { return false };
        let mut blank = 0;
        for x in between {
            if line.clone().any(|y| self.all[y * self.width + x]) { blank = 0; } else { blank += 1; }
            if f64::from(blank) > across { return false; }
        }
        true
    }

    /// Whether the word belongs to widely spaced letters that lead away from a mark. The line's ink is taken in blocks,
    /// parted by gaps wider than the margin, and followed outwards for as long as the gaps and the blocks stay small.
    fn spaced_out(&self, word: &OcrWord, mark: [usize; 4]) -> bool {
        let [left, _, right, _] = mark;
        let ((across, down), size) = (margins(word, mark), size(word, mark));
        let Some(line) = self.line(word, mark, down) else { return false };
        let (start, end) = (word.left as usize, (word.left + word.width) as usize);
        // Columns are counted outwards from the mark's edge, to either side.
        let (rightwards, start, end, limit) = if start >= right { (true, start - right, end - right, self.width - right) } else if end <= left { (false, left - end, left - start, left) } else { return false };
        let inked = |at: usize| { let x = if rightwards { right + at } else { left - 1 - at }; line.clone().any(|y| self.all[y * self.width + x]) };
        let mut at = 0;
        while at < end {
            let from = at;
            while at < limit && !inked(at) { at += 1; }
            if at == limit { return false; }
            let (block, mut block_end, gap) = (at, at + 1, (at - from) as f64);
            // The widest stretch of the block without a gap between spaced letters.
            let (mut stretch, mut widest) = (block, 1);
            at = block_end;
            while at < limit && (at - block_end) as f64 <= across {
                if inked(at) {
                    if (at - block_end) as f64 > across * SPACED_LETTERS { stretch = at; }
                    block_end = at + 1;
                    widest = widest.max(block_end - stretch);
                }
                at += 1;
            }
            at = block_end;
            // Ink within the margin of the mark is part of the covered word, however long it is.
            let beside = from == 0 && gap <= across;
            if gap > size * SPACED_GAP || !beside && widest as f64 > size * SPACED_BLOCK { return false; }
            if block < end && block_end > start { return true; }
        }
        false
    }
}

/// Every ink pixel outside the marks, and those of them that are joined, pixel to pixel, to a mark.
fn ink_reached(rgb: &[u8], width: usize, height: usize, marks: &[[usize; 4]]) -> (Vec<bool>, Vec<bool>) {
    if marks.is_empty() { return (Vec::new(), Vec::new()); }
    let mut marked = vec![false; width * height];
    for &[left, top, right, bottom] in marks { for y in top..bottom { marked[y * width + left..y * width + right].fill(true); } }
    let paper = paper(rgb, &marked);
    let ink = rgb.chunks_exact(3).zip(&marked).map(|(pixel, marked)| !marked && pixel.iter().zip(paper).any(|(value, paper)| value.abs_diff(paper) > INK)).collect::<Vec<_>>();
    let mut reached = vec![false; width * height];
    let mut open = Vec::new();
    let mut visit = |x: usize, y: usize, open: &mut Vec<(usize, usize)>| {
        for y in y.saturating_sub(1)..(y + 2).min(height) { for x in x.saturating_sub(1)..(x + 2).min(width) {
            let at = y * width + x;
            if !reached[at] && ink[at] { reached[at] = true; open.push((x, y)); }
        } }
    };
    for &[left, top, right, bottom] in marks {
        for x in left..right { visit(x, top, &mut open); visit(x, bottom - 1, &mut open); }
        for y in top..bottom { visit(left, y, &mut open); visit(right - 1, y, &mut open); }
    }
    while let Some((x, y)) = open.pop() { visit(x, y, &mut open); }
    (ink, reached)
}

/// The page's most usual colour outside the marks: the median of each channel.
fn paper(rgb: &[u8], marked: &[bool]) -> [u8; 3] {
    let mut counts = [[0_u32; 256]; 3];
    let mut total = 0_u32;
    for (pixel, marked) in rgb.chunks_exact(3).zip(marked) {
        if *marked { continue; }
        total += 1;
        for (channel, value) in pixel.iter().enumerate() { counts[channel][usize::from(*value)] += 1; }
    }
    counts.map(|counts| {
        let mut left = total / 2;
        counts.iter().position(|count| { if *count > left { return true; } left -= count; false }).unwrap_or(255) as u8
    })
}

#[cfg(test)]
#[path = "redaction_text_tests.rs"]
mod tests;
