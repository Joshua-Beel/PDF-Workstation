//! The invisible text layer of a redacted copy, recognised from the page picture that is already blacked.
//!
//! The only input is a `BlackedPage`: there is no document, page number or revision here, so nothing in this file can
//! ask the source PDF for its text, forms, comments or another render. The engine reads the very pixels the copy
//! stores. What it reads is then thinned: every word on a line that a mark touches is dropped, however far from the
//! mark, and so is a word just above or below a mark or joined to one by ink. Text that runs up or down the page is
//! treated the same way, turned. A dropped word never reaches the writer,
//! so its characters are not in the font's character map either. Losing a whole line is acceptable; keeping a piece of
//! a covered word is not, and no distance along the line tells the two apart. A marked page that is tilted too far to
//! be straightened is not read at all.
//!
//! `KeptText` has private fields and `page_text` is the only thing that makes one, so the writer cannot be given text
//! from anywhere else.

use std::collections::HashMap;

use crate::ocr_preprocess::{map_words_to_page, tilt_beside, Skew, Tilt, MIN_DESKEW_DEGREES};
use crate::ocr_process::{OcrCancellation, OcrOperation, OcrProcessError, OcrProcessRunner, OCR_INPUT_LIMIT, OCR_MAX_EDGE};
use crate::raster_redaction::{BlackedPage, RedactionPage};
use crate::searchable_ocr::{map_words_to_display, parse_tesseract_tsv, OcrWord};
use crate::searchable_pdf::SearchableWord;

/// A word this close to a mark, in pixels, is dropped: what is left above or below a mark can be read a little off.
const MARGIN: f64 = 3.0;
/// The margin grows with the text.
const MARGIN_OF_SIZE: f64 = 0.1;
/// A leftover piece can be much smaller than its line, so a mark's own height counts too, up to this many pixels.
const MARK_HEIGHT: f64 = 60.0;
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
    /// Recognises one binary PPM picture and returns the engine's table and the rotation it was read under. `tilt`: the
    /// page's tilt where it was measured.
    fn table(&self, picture: &[u8], tilt: Option<f64>) -> Result<(String, Skew), TextStop>;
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
    fn table(&self, picture: &[u8], tilt: Option<f64>) -> Result<(String, Skew), TextStop> {
        self.runner.recognize_p6_tsv_tilted(picture, tilt, &self.operation).map(|output| (output.text, output.skew)).map_err(stop)
    }
}

fn header(width: u32, height: u32) -> String { format!("P6\n{width} {height}\n255\n") }

/// Whether a page's picture is larger than the engine takes. Known from the plan, before anything is rendered.
pub(crate) fn over_limit(page: &RedactionPage) -> bool {
    let bytes = header(page.image_width, page.image_height).len() as u64 + u64::from(page.image_width) * u64::from(page.image_height) * 3;
    bytes > OCR_INPUT_LIMIT as u64 || page.image_width as usize > OCR_MAX_EDGE || page.image_height as usize > OCR_MAX_EDGE
}

/// The words of one page that stay clear of its marks. Only `page_text` makes one.
pub(crate) struct KeptText { words: Vec<SearchableWord>, left_out: u32, blocked: Vec<[f64; 4]>, unclear: bool }

impl KeptText {
    pub(crate) fn words(&self) -> &[SearchableWord] { &self.words }
    /// How many recognised words were dropped because of the marks. The words themselves are gone.
    pub(crate) fn left_out(&self) -> u32 { self.left_out }
    /// Whether the page was not read because of its tilt (see `tilt`).
    pub(crate) fn unclear(&self) -> bool { self.unclear }
    /// Whether a box (left, top, width, height in points) stays off every mark.
    pub(crate) fn clear(&self, left: f64, top: f64, width: f64, height: f64) -> bool {
        self.blocked.iter().all(|&[x0, y0, x1, y1]| left + width <= x0 || left >= x1 || top + height <= y0 || top >= y1)
    }
}

fn picture(page: &BlackedPage) -> Vec<u8> {
    let (width, height) = page.image_size();
    let mut picture = header(width, height).into_bytes();
    picture.extend_from_slice(page.rgb());
    picture
}

/// The tilt of a page near its marks, or none for a page without marks: the engine's own estimate will do there.
/// `Unclear` means that lines cannot be followed on this page, so none of its text may be kept.
fn tilt(page: &BlackedPage, picture: &[u8]) -> Result<Option<Tilt>, TextStop> {
    let marks = page.marked_pixels();
    if marks.is_empty() { return Ok(None); }
    tilt_beside(picture, &marks).map(Some).map_err(|_| TextStop::Failed(STOPPED))
}

/// Whether a marked page would get no text because of its tilt. For the review, before anything is recognised.
pub(crate) fn unclear(page: &BlackedPage) -> Result<bool, TextStop> { Ok(tilt(page, &picture(page))? == Some(Tilt::Unclear)) }

/// Recognises one blacked page and keeps the words that are clear of its marks.
pub(crate) fn page_text(page: &BlackedPage, recognizer: &dyn Recognizer) -> Result<KeptText, TextStop> {
    let refused = |_: String| TextStop::Failed(REFUSED);
    let (width, height) = page.image_size();
    let (page_width, page_height) = page.page_size();
    let picture = picture(page);
    let marks = page.marked_pixels();
    let (across, down) = (f64::from(page_width) / f64::from(width), f64::from(page_height) / f64::from(height));
    let blocked = marks.iter().map(|[left, top, right, bottom]| [*left as f64 * across, *top as f64 * down, *right as f64 * across, *bottom as f64 * down]).collect();
    let (tilt, drift) = match tilt(page, &picture)? {
        Some(Tilt::Unclear) => return Ok(KeptText { words: Vec::new(), left_out: 0, blocked, unclear: true }),
        Some(Tilt::Degrees { degrees, drift }) => (Some(degrees), drift),
        None => (None, MIN_DESKEW_DEGREES),
    };
    let (table, skew) = recognizer.table(&picture, tilt)?;
    drop(picture);
    let (read_width, read_height) = skew.recognition_size(width, height);
    let mut parsed = parse_tesseract_tsv(table.as_bytes(), read_width, read_height).map_err(refused)?;
    drop(table);
    let lines = lines(&parsed.words);
    map_words_to_page(&mut parsed, skew, width, height);

    let reached = ink_reached(page.rgb(), width as usize, height as usize, &marks);
    let straight = marks.iter().map(|mark| straightened(*mark, skew)).collect::<Vec<_>>();
    let found = parsed.words.len();
    let mut lines = lines.into_iter();
    parsed.words.retain(|word| {
        let on_a_marked_line = lines.next().is_none_or(|line| straight.iter().any(|mark| touches(line, *mark, drift)));
        !on_a_marked_line && !marks.iter().any(|mark| near(word, *mark)) && !joined(word, &reached, width as usize)
    });
    let left_out = (found - parsed.words.len()) as u32;
    parsed.extracted_text = String::new();
    let words = map_words_to_display(&parsed, f64::from(page_width), f64::from(page_height)).map_err(refused)?.into_iter()
        .map(|word| {
            // The last bit of a scaled box may reach past the page; the writer refuses that.
            let (x, y) = (word.x.min(f64::from(page_width)), word.y.min(f64::from(page_height)));
            SearchableWord { x, y, width: word.width.min(f64::from(page_width) - x), height: word.height.min(f64::from(page_height) - y), text: word.text }
        }).collect::<Vec<_>>();
    if words.iter().any(|word| word.width <= 0.0 || word.height <= 0.0) { return Err(TextStop::Failed(REFUSED)); }
    Ok(KeptText { words, left_out, blocked, unclear: false })
}

/// The line of each word, as the engine read it, before a tilted page is put back: left, top, right, bottom. It holds all
/// words of the line and the line's own height.
fn lines(words: &[OcrWord]) -> Vec<[f64; 4]> {
    let line = |word: &OcrWord| (word.block, word.paragraph, word.line);
    let mut found = HashMap::<_, [f64; 4]>::new();
    for word in words {
        let [left, top, right, bottom] = [word.left, word.top.min(word.line_top), word.left + word.width, (word.top + word.height).max(word.line_top + word.line_height)].map(f64::from);
        found.entry(line(word)).and_modify(|all| *all = [all[0].min(left), all[1].min(top), all[2].max(right), all[3].max(bottom)]).or_insert([left, top, right, bottom]);
    }
    words.iter().map(|word| found[&line(word)]).collect()
}

/// The upright box around a mark on the picture the engine read, where lines of text run level.
fn straightened([left, top, right, bottom]: [usize; 4], skew: Skew) -> [f64; 4] {
    let corners = [(left, top), (right, top), (left, bottom), (right, bottom)].map(|(x, y)| skew.from_page(x as f64, y as f64));
    corners.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |all, (x, y)| [all[0].min(*x), all[1].min(*y), all[2].max(*x), all[3].max(*y)])
}

/// Whether a mark lies at the height of a line, anywhere along it or beyond its ends: the engine can split one line of
/// the page into several. The engine also reads text that runs up or down the page, as lines that are taller than wide;
/// for those a mark anywhere above or below counts too.
fn touches(line: [f64; 4], mark: [f64; 4], drift: f64) -> bool {
    let turned = |[left, top, right, bottom]: [f64; 4]| [top, left, bottom, right];
    level_with(line, mark, drift) || (line[3] - line[1] > line[2] - line[0] && level_with(turned(line), turned(mark), drift))
}

/// How far the edge of a box or of a line can be off after rounding and straightening, in pixels.
const ROUNDED: f64 = 2.0;

/// A line can still be tilted by `drift` degrees, which moves its far parts up or down. The covered word can lie at the
/// far end of a long mark.
fn level_with([left, top, right, bottom]: [f64; 4], mark: [f64; 4], drift: f64) -> bool {
    let apart = (left - mark[0]).max(mark[2] - right).max(0.0);
    let drift = apart * drift.to_radians().tan() + ROUNDED;
    top <= mark[3] + drift && bottom >= mark[1] - drift
}

/// Whether the word's own box or the box the writer draws (the whole line's height) meets the mark grown on every side.
fn near(word: &OcrWord, [left, top, right, bottom]: [usize; 4]) -> bool {
    let size = f64::from(word.line_height.max(word.height)).max(((bottom - top) as f64).min(MARK_HEIGHT));
    let margin = (size * MARGIN_OF_SIZE).max(MARGIN);
    let (x0, x1) = (f64::from(word.left), f64::from(word.left + word.width));
    let y0 = f64::from(word.top.min(word.line_top));
    let y1 = f64::from((word.top + word.height).max(word.line_top + word.line_height));
    x0 <= right as f64 + margin && x1 >= left as f64 - margin && y0 <= bottom as f64 + margin && y1 >= top as f64 - margin
}

/// Whether ink that is joined to a mark lies inside the word's box.
fn joined(word: &OcrWord, reached: &[bool], width: usize) -> bool {
    !reached.is_empty() && (word.top as usize..(word.top + word.height) as usize).any(|y| reached[y * width + word.left as usize..y * width + (word.left + word.width) as usize].iter().any(|ink| *ink))
}

/// The ink outside the marks that is joined, pixel to pixel, to a mark. Empty when the page has no marks.
fn ink_reached(rgb: &[u8], width: usize, height: usize, marks: &[[usize; 4]]) -> Vec<bool> {
    if marks.is_empty() { return Vec::new(); }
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
    reached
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
