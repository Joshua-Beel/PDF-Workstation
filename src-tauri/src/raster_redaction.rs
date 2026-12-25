//! The blacking step for redacted copies, and the one rule for where a mark may lie.
//!
//! `render_blacked` is the only owner of a page's unblacked pixels: it renders, blacks every marked pixel and
//! returns a `BlackedPage`, or returns an error and drops the pixels. A `BlackedPage` cannot be made any other way,
//! and the encoder, the hash and the job accept nothing else, so no code path can write a page that skipped this.

#[cfg(test)]
use crate::sanitization::{build_clean_raster_pdf, CleanRasterPage};
use serde::Deserialize;

const MAX_PAGE_PIXELS: u64 = 32_000_000;
/// How far a mark may reach past the page edge and still be accepted (cut at the edge). Screen coordinates come from
/// a fraction times the page size, so a mark drawn to the edge can overshoot by rounding. `src/redaction.ts` applies
/// the same rule; `src/redactionClampCases.json` holds the cases both are tested on.
pub const EDGE_TOLERANCE: f64 = 0.01;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RasterRedactionRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One page of a redacted copy: its displayed size in points (after crop and rotation), the size of its picture, and
/// its marks, measured in points from the displayed page's top left.
#[derive(Clone, Debug)]
pub struct RedactionPage {
    pub page_width: f32,
    pub page_height: f32,
    pub image_width: u32,
    pub image_height: u32,
    pub marks: Vec<RasterRedactionRect>,
}

/// A mark cut to its page, as edges in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClampedMark {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// Cuts a mark to its page. Anything further outside than `EDGE_TOLERANCE`, empty or not a number is refused.
pub fn clamp_mark(page_width: f32, page_height: f32, mark: RasterRedactionRect) -> Result<ClampedMark, String> {
    let RasterRedactionRect { x, y, width, height } = mark;
    let (page_width, page_height) = (f64::from(page_width), f64::from(page_height));
    let (left, top) = (f64::from(x), f64::from(y));
    let (right, bottom) = (left + f64::from(width), top + f64::from(height));
    let clamped = ClampedMark { left: left.max(0.0), top: top.max(0.0), right: right.min(page_width), bottom: bottom.min(page_height) };
    let valid = [left, top, right, bottom].iter().all(|edge| edge.is_finite())
        && width > 0.0 && height > 0.0
        && left >= -EDGE_TOLERANCE && top >= -EDGE_TOLERANCE
        && right <= page_width + EDGE_TOLERANCE && bottom <= page_height + EDGE_TOLERANCE
        && clamped.left < clamped.right && clamped.top < clamped.bottom;
    if valid { Ok(clamped) } else { Err("a marked area is empty or outside the page.".into()) }
}

struct PixelRect { left: usize, top: usize, right: usize, bottom: usize }

/// Every pixel the mark touches, rounded outwards.
fn map_mark(page: &RedactionPage, mark: RasterRedactionRect) -> Result<PixelRect, String> {
    let clamped = clamp_mark(page.page_width, page.page_height, mark)?;
    let across = f64::from(page.image_width) / f64::from(page.page_width);
    let down = f64::from(page.image_height) / f64::from(page.page_height);
    let rect = PixelRect {
        left: (clamped.left * across).floor() as usize,
        top: (clamped.top * down).floor() as usize,
        right: (clamped.right * across).ceil().min(f64::from(page.image_width)) as usize,
        bottom: (clamped.bottom * down).ceil().min(f64::from(page.image_height)) as usize,
    };
    if rect.left >= rect.right || rect.top >= rect.bottom { return Err("a marked area covers no pixels.".into()); }
    Ok(rect)
}

#[allow(unused_imports)] // the tests in `tests/` include this file and do not name `BlackedPage`
pub use blacked::{render_blacked, BlackedPage};

/// A module of its own, so that the compiler refuses a `BlackedPage` made anywhere else, this file included.
mod blacked {
    use super::{map_mark, PixelRect, RedactionPage, MAX_PAGE_PIXELS};
    use sha2::{Digest, Sha256};

    /// A page's picture with every marked pixel black. Only `render_blacked` makes one.
    pub struct BlackedPage {
        page_width: f32,
        page_height: f32,
        image_width: u32,
        image_height: u32,
        rgb: Vec<u8>,
        marks: Vec<PixelRect>,
        continues: Vec<bool>,
    }

    impl BlackedPage {
        pub fn page_size(&self) -> (f32, f32) { (self.page_width, self.page_height) }
        pub fn image_size(&self) -> (u32, u32) { (self.image_width, self.image_height) }
        pub fn rgb(&self) -> &[u8] { &self.rgb }
        pub fn pixels_sha256(&self) -> [u8; 32] { Sha256::digest(&self.rgb).into() }
        /// The blacked pixels of each mark: left, top, right, bottom (the last two exclusive).
        #[allow(dead_code)] // the tests in `tests/` include this file and do not read it
        pub fn marked_pixels(&self) -> Vec<[usize; 4]> { self.marks.iter().map(|mark| [mark.left, mark.top, mark.right, mark.bottom]).collect() }
        /// For each mark, whether something crosses its edge. The only thing kept from the page before blacking.
        #[allow(dead_code)]
        pub fn continues(&self) -> &[bool] { &self.continues }
    }

    /// Renders one page through `render` (which returns its complete RGB pixels) and blacks its marks.
    pub fn render_blacked(page: &RedactionPage, render: impl FnOnce() -> Result<Vec<u8>, String>) -> Result<BlackedPage, String> {
        if ![page.page_width, page.page_height].iter().all(|size| size.is_finite() && *size > 0.0) { return Err("the page has an invalid size.".into()); }
        let pixels = u64::from(page.image_width) * u64::from(page.image_height);
        if pixels == 0 || pixels > MAX_PAGE_PIXELS { return Err("the page image exceeds the 32 megapixel page limit.".into()); }
        let marks = page.marks.iter().map(|mark| map_mark(page, *mark)).collect::<Result<Vec<_>, _>>()?;
        let mut rgb = render()?;
        if rgb.len() as u64 != pixels * 3 { return Err("the page's RGB byte count does not match its dimensions.".into()); }
        let continues = marks.iter().map(|mark| crosses_edge(&rgb, page.image_width as usize, page.image_height as usize, mark, &marks)).collect();
        black(&mut rgb, page.image_width as usize, &marks);
        Ok(BlackedPage { page_width: page.page_width, page_height: page.page_height, image_width: page.image_width, image_height: page.image_height, rgb, marks, continues })
    }

    /// A pixel this far from the paper around it, in any channel, counts as ink.
    const INK: u8 = 24;

    /// Whether ink just inside the mark touches ink just outside it (also diagonally). The paper is the median of the
    /// pixels just outside. The page's own edge has no outside, and a pixel under another mark is not outside.
    fn crosses_edge(rgb: &[u8], width: usize, height: usize, mark: &PixelRect, marks: &[PixelRect]) -> bool {
        let pixel = |x: usize, y: usize| { let at = (y * width + x) * 3; [rgb[at], rgb[at + 1], rgb[at + 2]] };
        // Pairs of a pixel outside and the nearest one inside; the inner neighbours lie one step along the edge.
        let mut around = Vec::new();
        for x in mark.left..mark.right {
            if mark.top > 0 { around.push(((x, mark.top - 1), (x, mark.top), true)); }
            if mark.bottom < height { around.push(((x, mark.bottom), (x, mark.bottom - 1), true)); }
        }
        for y in mark.top..mark.bottom {
            if mark.left > 0 { around.push(((mark.left - 1, y), (mark.left, y), false)); }
            if mark.right < width { around.push(((mark.right, y), (mark.right - 1, y), false)); }
        }
        // Outside the four corners, where only the corner pixel itself is a neighbour.
        for (inside_y, outside_y) in [(mark.top, mark.top.checked_sub(1)), (mark.bottom - 1, Some(mark.bottom).filter(|y| *y < height))] {
            for (inside_x, outside_x) in [(mark.left, mark.left.checked_sub(1)), (mark.right - 1, Some(mark.right).filter(|x| *x < width))] {
                if let (Some(x), Some(y)) = (outside_x, outside_y) { around.push(((x, y), (inside_x, inside_y), true)); }
            }
        }
        around.retain(|((x, y), _, _)| !marks.iter().any(|other| (other.left..other.right).contains(x) && (other.top..other.bottom).contains(y)));
        if around.is_empty() { return false; }
        let paper: [u8; 3] = std::array::from_fn(|channel| {
            let mut values = around.iter().map(|((x, y), _, _)| pixel(*x, *y)[channel]).collect::<Vec<_>>();
            let middle = values.len() / 2;
            *values.select_nth_unstable(middle).1
        });
        let ink = |x: usize, y: usize| pixel(x, y).iter().zip(paper).any(|(value, paper)| value.abs_diff(paper) > INK);
        around.iter().any(|&((x, y), (inside_x, inside_y), along)| {
            if !ink(x, y) { return false; }
            let (from, to, low, high) = if along { (inside_x.saturating_sub(1), inside_x + 1, mark.left, mark.right) } else { (inside_y.saturating_sub(1), inside_y + 1, mark.top, mark.bottom) };
            (from.max(low)..=to.min(high - 1)).any(|at| if along { ink(at, inside_y) } else { ink(inside_x, at) })
        })
    }

    fn black(rgb: &mut [u8], image_width: usize, marks: &[PixelRect]) {
        for mark in marks {
            for y in mark.top..mark.bottom { rgb[(y * image_width + mark.left) * 3..(y * image_width + mark.right) * 3].fill(0); }
        }
    }
}

/// The whole-document form the extraction tests in `tests/` use: the same blacking step as the app, written with the
/// small in-memory writer in `sanitization.rs` instead of the streaming one.
#[cfg(test)]
#[allow(dead_code)]
#[derive(Debug)]
pub struct RasterRedactionPage {
    pub page_width: f32,
    pub page_height: f32,
    pub image_width: u32,
    pub image_height: u32,
    pub rgb: Vec<u8>,
    pub rectangles: Vec<RasterRedactionRect>,
}

#[cfg(test)]
#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq)]
pub struct PreparedRasterRedaction {
    pub bytes: Vec<u8>,
    pub pages: usize,
    pub rectangles: usize,
    pub covered_pixels: u64,
}

#[cfg(test)]
#[allow(dead_code)]
pub fn redact_raster_pages(pages: Vec<RasterRedactionPage>) -> Result<PreparedRasterRedaction, String> {
    let page_count = pages.len();
    let rectangles = pages.iter().map(|page| page.rectangles.len()).sum();
    if rectangles == 0 { return Err("Raster redaction requires at least one rectangle.".into()); }
    let mut covered_pixels = 0;
    let mut clean = Vec::with_capacity(page_count);
    for (index, page) in pages.into_iter().enumerate() {
        let RasterRedactionPage { page_width, page_height, image_width, image_height, rgb, rectangles } = page;
        let page = RedactionPage { page_width, page_height, image_width, image_height, marks: rectangles };
        let blacked = render_blacked(&page, || Ok(rgb)).map_err(|problem| format!("Page {}: {problem}", index + 1))?;
        let mut covered = std::collections::HashSet::new();
        for mark in &page.marks {
            let rect = map_mark(&page, *mark)?;
            covered.extend((rect.top..rect.bottom).flat_map(|y| (rect.left..rect.right).map(move |x| (x, y))));
        }
        covered_pixels += covered.len() as u64;
        clean.push(CleanRasterPage { page_width, page_height, image_width, image_height, rgb: blacked.rgb().to_vec() });
    }
    let bytes = build_clean_raster_pdf(clean)?;
    Ok(PreparedRasterRedaction { bytes, pages: page_count, rectangles, covered_pixels })
}
