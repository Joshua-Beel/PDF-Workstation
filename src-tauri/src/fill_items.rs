//! The model of marks placed on a page: typed text, ticks and other simple marks, and pictures of a signature. They
//! become page content when a copy is saved (`fill_write.rs`), not annotations and not digital signatures.
//!
//! The items live in the page plan next to the annotations, so undo, crop, rotation and page moves cover them, and
//! `fill_journal.rs` keeps them for crash recovery. `fill_input.rs` reads what the window sends.
//!
//! What a signature looks like and what was typed is personal. `Debug` prints only a tag for them, and no error
//! message here repeats them.

use crate::{editor::{CropBox, PageSpec}, forms, pdf_engine::PageFrame};
use std::{collections::HashSet, sync::Arc};

pub(crate) const MAX_ITEMS: usize = 1_000;
pub(crate) const MAX_TEXT_CHARS: usize = 1_000;
pub(crate) const MIN_TEXT_SIZE: f32 = 2.0;
pub(crate) const MAX_TEXT_SIZE: f32 = 300.0;
pub(crate) const MAX_LINE_WIDTH: f32 = 24.0;
/// Thinner lines may not show.
pub(crate) const MIN_LINE_WIDTH: f32 = 0.1;
/// How far from the origin an item may be, in points.
pub(crate) const MAX_COORDINATE: f32 = 1.0e6;
/// The largest side of an item, in points.
pub(crate) const MAX_SIDE: f32 = 14_400.0;
/// A drawn signature: far below the pen tool's limits.
pub(crate) const MAX_STROKES: usize = 128;
pub(crate) const MAX_STROKE_POINTS: usize = 8_192;
/// All drawn signatures of a document, each counted once, so a recovery record can hold them.
pub(crate) const MAX_STROKE_POINTS_PER_DOCUMENT: usize = 131_072;
/// A stored signature picture. Larger pictures are scaled down before they get here.
pub(crate) const MAX_IMAGE_SIDE: u32 = 2_000;
pub(crate) const MAX_IMAGE_PIXELS: u64 = 1_000_000;
pub(crate) const MAX_IMAGE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_IMAGE_BYTES_PER_DOCUMENT: usize = 4 * 1024 * 1024;

/// How far Helvetica reaches above and below the baseline, over its whole character set (the AFM font box).
pub(crate) const ASCENT: f32 = 0.931;
pub(crate) const DESCENT: f32 = 0.225;
/// Room for glyphs that reach past their own advance width, left and right, as a share of the size.
const REGULAR_BEARING: (f32, f32) = (0.03, 0.03);
const OBLIQUE_BEARING: (f32, f32) = (0.09, 0.22);

#[derive(Clone, PartialEq)]
pub struct FillItem {
    /// A random UUID, unique in the session.
    pub id: String,
    /// The item's place in the source page's own coordinates.
    pub rect: CropBox,
    /// The clockwise quarter turns the page was shown at when the item was placed (0 to 3), so it stands upright
    /// as the user saw it. A later rotation turns it with the page.
    pub turns: u8,
    /// Red, green and blue, 0 to 1. A picture keeps its own colours.
    pub colour: [f32; 3],
    pub kind: FillKind,
}

#[derive(Clone, PartialEq)]
pub enum FillKind {
    Text(FillText),
    Mark { mark: Mark, width: f32 },
    Signature(Signature),
}

/// One line of Latin text. It never wraps or shrinks: a box it does not fit is refused.
#[derive(Clone, PartialEq)]
pub struct FillText { pub text: String, pub size: f32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark { Tick, Cross, Dot, Line, Box }

#[derive(Clone, PartialEq)]
pub enum Signature {
    Strokes(Arc<Strokes>),
    Text(FillText),
    Image(Arc<FillImage>),
}

/// A drawn signature. Points are shares of the item's box, from its lower-left corner as the user sees it.
#[derive(PartialEq)]
pub struct Strokes { strokes: Vec<Vec<(f32, f32)>>, width: f32 }

/// A signature picture, already reduced to plain pixels: no file name, colour profile or other metadata.
#[derive(PartialEq)]
pub struct FillImage { width: u32, height: u32, rgb: Vec<u8>, alpha: Option<Vec<u8>> }

impl Strokes {
    pub(crate) fn new(strokes: Vec<Vec<(f32, f32)>>, width: f32) -> Result<Self, String> {
        if strokes.is_empty() || strokes.iter().any(Vec::is_empty) { return Err("Draw the signature first.".into()); }
        if strokes.len() > MAX_STROKES || strokes.iter().map(Vec::len).sum::<usize>() > MAX_STROKE_POINTS { return Err("The drawn signature has too many strokes. Clear it and draw it again.".into()); }
        if !strokes.iter().flatten().all(|(x, y)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y)) { return Err("The drawn signature has a point outside its box.".into()); }
        check_width(width)?;
        Ok(Self { strokes, width })
    }
    pub(crate) fn strokes(&self) -> &[Vec<(f32, f32)>] { &self.strokes }
    pub(crate) fn width(&self) -> f32 { self.width }
    fn heap(&self) -> usize { self.strokes.capacity() * std::mem::size_of::<Vec<(f32, f32)>>() + self.strokes.iter().map(|stroke| stroke.capacity() * std::mem::size_of::<(f32, f32)>()).sum::<usize>() }
}

impl FillImage {
    /// A picture from plain red, green, blue and alpha bytes (`signature_picture.rs` reads the file). The colour under a fully transparent pixel is dropped: it does
    /// not show, but anyone could read it from the saved file.
    pub(crate) fn from_rgba(width: u32, height: u32, pixels: &[u8]) -> Result<Self, String> {
        let count = u64::from(width) * u64::from(height);
        if width == 0 || height == 0 || width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE || count > MAX_IMAGE_PIXELS { return Err("The signature picture is too large.".into()); }
        if pixels.len() as u64 != count * 4 { return Err("The signature picture is incomplete.".into()); }
        let rgb = deflate(pixels.chunks_exact(4).flat_map(|pixel| if pixel[3] == 0 { [255; 3] } else { [pixel[0], pixel[1], pixel[2]] }).collect())?;
        let alpha = if pixels.chunks_exact(4).all(|pixel| pixel[3] == 255) { None } else { Some(deflate(pixels.chunks_exact(4).map(|pixel| pixel[3]).collect())?) };
        let image = Self { width, height, rgb, alpha };
        if image.stored_bytes() > MAX_IMAGE_BYTES { return Err("The signature picture is too detailed to store.".into()); }
        Ok(image)
    }
    /// A picture as `rgb` and `alpha` gave it, from a recovery record. It must be what `from_rgba` could have made: whole,
    /// of the right length, with nothing under clear pixels. Its pixels are compressed again, so saved files never carry
    /// bytes from the record.
    pub(crate) fn from_stored(width: u32, height: u32, rgb: &[u8], alpha: Option<&[u8]>) -> Result<Self, String> {
        let damaged = || "The signature picture is damaged.".to_owned();
        let count = u64::from(width) * u64::from(height);
        if width == 0 || height == 0 || width > MAX_IMAGE_SIDE || height > MAX_IMAGE_SIDE || count > MAX_IMAGE_PIXELS || rgb.len() + alpha.map_or(0, <[u8]>::len) > MAX_IMAGE_BYTES { return Err("The signature picture is too large.".into()); }
        let plain = |data: &[u8], length: u64| crate::fill_content::inflate(data, length as usize).ok().filter(|plain| plain.len() as u64 == length).ok_or_else(damaged);
        let colours = plain(rgb, count * 3)?;
        let opacity = alpha.map(|alpha| plain(alpha, count)).transpose()?;
        if let Some(opacity) = &opacity {
            if opacity.iter().all(|value| *value == 255) || colours.chunks_exact(3).zip(opacity).any(|(colour, opacity)| *opacity == 0 && colour != [255; 3]) { return Err(damaged()); }
        }
        let image = Self { width, height, rgb: deflate(colours)?, alpha: opacity.map(deflate).transpose()? };
        if image.stored_bytes() > MAX_IMAGE_BYTES { return Err(damaged()); }
        Ok(image)
    }
    pub(crate) fn size(&self) -> (u32, u32) { (self.width, self.height) }
    /// Zlib data: 8-bit RGB, and 8-bit grey opacity when any pixel is not opaque.
    pub(crate) fn rgb(&self) -> &[u8] { &self.rgb }
    pub(crate) fn alpha(&self) -> Option<&[u8]> { self.alpha.as_deref() }
    pub(crate) fn stored_bytes(&self) -> usize { self.rgb.capacity() + self.alpha.as_ref().map_or(0, Vec::capacity) }
}

/// Zlib data for `plain`, compressed when that makes it shorter.
fn deflate(plain: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut stream = lopdf::Stream::new(lopdf::Dictionary::new(), plain);
    stream.compress().map_err(|_| "The signature picture could not be stored.")?;
    if stream.dict.has(b"Filter") { stream.content.shrink_to_fit(); return Ok(stream.content); }
    Ok(stored_zlib(&stream.content))
}

/// Zlib data that holds `plain` uncompressed, for bytes that compression would not shorten.
fn stored_zlib(plain: &[u8]) -> Vec<u8> {
    let blocks = plain.len().div_ceil(65_535).max(1);
    // Made at its final length: the size limit counts what the picture holds in memory.
    let mut output = Vec::with_capacity(plain.len() + blocks * 5 + 6);
    output.extend([0x78, 0x01]);
    for index in 0..blocks {
        let block = &plain[index * 65_535..plain.len().min((index + 1) * 65_535)];
        output.push(u8::from(index + 1 == blocks));
        output.extend((block.len() as u16).to_le_bytes()); output.extend((!(block.len() as u16)).to_le_bytes());
        output.extend_from_slice(block);
    }
    output.extend(crate::fill_content::adler32(plain).to_be_bytes());
    output
}

fn check_width(width: f32) -> Result<(), String> { if width.is_finite() && (MIN_LINE_WIDTH..=MAX_LINE_WIDTH).contains(&width) { Ok(()) } else { Err("The line width is out of range.".into()) } }

impl FillText {
    fn validate(&self) -> Result<(), String> {
        if self.text.trim().is_empty() { return Err("Type some text first.".into()); }
        if self.text.chars().count() > MAX_TEXT_CHARS { return Err(format!("Text is limited to {MAX_TEXT_CHARS} characters.")); }
        if !self.text.chars().all(forms::latin_char) { return Err("Text can use Latin letters, digits and common symbols only, on one line.".into()); }
        if !self.size.is_finite() || !(MIN_TEXT_SIZE..=MAX_TEXT_SIZE).contains(&self.size) { return Err("The text size is out of range.".into()); }
        Ok(())
    }
    /// The smallest box that holds the text, as width and height in points.
    pub(crate) fn extent(&self, oblique: bool) -> (f32, f32) {
        let (left, right) = bearing(oblique);
        let width = self.text.chars().map(forms::advance).sum::<f32>() / 1000.0;
        ((width + left + right) * self.size, (ASCENT + DESCENT) * self.size)
    }
}

/// The smallest upright box for a mark that is text, after checking the text; `None` for other marks.
pub(crate) fn text_extent(kind: &FillKind) -> Result<Option<(f32, f32)>, String> {
    let (text, oblique) = match kind { FillKind::Text(text) => (text, false), FillKind::Signature(Signature::Text(text)) => (text, true), _ => return Ok(None) };
    text.validate()?;
    Ok(Some(text.extent(oblique)))
}

/// The space kept free at the left and right of a line of text, as a share of its size.
pub(crate) fn bearing(oblique: bool) -> (f32, f32) { if oblique { OBLIQUE_BEARING } else { REGULAR_BEARING } }

impl FillItem {
    /// The box's width and height as the user saw them when placing the item.
    pub(crate) fn upright_size(&self) -> (f32, f32) {
        let (width, height) = (self.rect.right - self.rect.left, self.rect.top - self.rect.bottom);
        if self.turns % 2 == 0 { (width, height) } else { (height, width) }
    }

    fn validate(&self) -> Result<(), String> {
        if !crate::comments::is_uuid(&self.id) { return Err("The mark's identifier is invalid.".into()); }
        let rect = self.rect;
        if ![rect.left, rect.bottom, rect.right, rect.top].iter().all(|value| value.is_finite() && value.abs() <= MAX_COORDINATE) || self.turns > 3 { return Err("The mark's position is invalid.".into()); }
        let (width, height) = self.upright_size();
        if !(1.0..=MAX_SIDE).contains(&width) || !(1.0..=MAX_SIDE).contains(&height) { return Err("The mark is too small or too large.".into()); }
        if !self.colour.iter().all(|value| (0.0..=1.0).contains(value)) { return Err("The mark's colour is invalid.".into()); }
        let line = |line: f32| { check_width(line)?; if line * 2.0 > width.max(height) || line > width.min(height) { Err("The line is too wide for the mark's box.".to_owned()) } else { Ok(()) } };
        let fits = |text: &FillText, oblique: bool| {
            text.validate()?;
            let needed = text.extent(oblique);
            // A hundredth of a point covers rounding when a box is made exactly as large as the text.
            if needed.0 > width + 0.01 || needed.1 > height + 0.01 { Err("The text does not fit its box. Make the box larger or the text smaller.".to_owned()) } else { Ok(()) }
        };
        match &self.kind {
            FillKind::Text(text) => fits(text, false),
            FillKind::Signature(Signature::Text(text)) => fits(text, true),
            FillKind::Mark { width, .. } => line(*width),
            FillKind::Signature(Signature::Strokes(strokes)) => line(strokes.width),
            FillKind::Signature(Signature::Image(_)) => Ok(()),
        }
    }

    fn text_heap(&self) -> usize {
        self.id.capacity() + match &self.kind { FillKind::Text(text) | FillKind::Signature(Signature::Text(text)) => text.text.capacity(), _ => 0 }
    }

    /// The payload this item shares with other snapshots of the plan: where it is, and its size.
    fn shared(&self) -> Option<(usize, usize)> {
        match &self.kind {
            FillKind::Signature(Signature::Image(image)) => Some((Arc::as_ptr(image) as usize, image.stored_bytes())),
            FillKind::Signature(Signature::Strokes(strokes)) => Some((Arc::as_ptr(strokes) as usize, strokes.heap())),
            _ => None,
        }
    }

    /// A value that changes whenever the item's private content does. The content is hashed together with the item's
    /// random ID, but `Debug` prints that ID too, so a short text could be guessed from it: do not log the print.
    fn tag(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(self.id.as_bytes());
        match &self.kind {
            FillKind::Text(text) | FillKind::Signature(Signature::Text(text)) => { hash.update(text.size.to_be_bytes()); hash.update(text.text.as_bytes()); }
            FillKind::Mark { mark, width } => { hash.update([*mark as u8]); hash.update(width.to_be_bytes()); }
            FillKind::Signature(Signature::Strokes(strokes)) => {
                hash.update(strokes.width.to_be_bytes());
                for stroke in &strokes.strokes { hash.update((stroke.len() as u64).to_be_bytes()); for (x, y) in stroke { hash.update(x.to_be_bytes()); hash.update(y.to_be_bytes()); } }
            }
            FillKind::Signature(Signature::Image(image)) => { hash.update(image.width.to_be_bytes()); hash.update((image.rgb.len() as u64).to_be_bytes()); hash.update(&image.rgb); if let Some(alpha) = &image.alpha { hash.update(alpha); } }
        }
        hash.finalize()[..8].iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

impl std::fmt::Debug for FillItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match &self.kind { FillKind::Text(_) => "text", FillKind::Mark { .. } => "mark", FillKind::Signature(Signature::Strokes(_)) => "drawn signature", FillKind::Signature(Signature::Text(_)) => "typed signature", FillKind::Signature(Signature::Image(_)) => "signature picture" };
        f.debug_struct("FillItem").field("id", &self.id).field("rect", &self.rect).field("turns", &self.turns).field("colour", &self.colour).field("kind", &kind).field("tag", &self.tag()).finish()
    }
}

/// The source box and the turns of an item whose upright box is `x`, `y`, `width`, `height`, as shares of the page
/// as shown (y down from the top).
pub(crate) fn place(frame: &PageFrame, x: f64, y: f64, width: f64, height: f64) -> Result<(CropBox, u8), String> {
    let (a, b) = (frame.displayed_point(x, y)?, frame.displayed_point(x + width, y + height)?);
    let rect = CropBox { left: a.0.min(b.0), bottom: a.1.min(b.1), right: a.0.max(b.0), top: a.1.max(b.1) };
    Ok((rect, frame.turns()))
}

/// Checks every item of a plan and the limits over the whole document.
pub(crate) fn validate_plan(plan: &[PageSpec]) -> Result<(), String> {
    let mut ids = HashSet::new();
    let (mut shared, mut image_bytes, mut points) = (HashSet::new(), 0usize, 0usize);
    for item in plan.iter().flat_map(|spec| &spec.fills) {
        item.validate()?;
        if !ids.insert(item.id.as_str()) { return Err("Two marks have the same identifier.".into()); }
        if ids.len() > MAX_ITEMS { return Err(format!("A document can have at most {MAX_ITEMS} marks.")); }
        if let FillKind::Signature(Signature::Image(image)) = &item.kind { if shared.insert(Arc::as_ptr(image) as usize) { image_bytes += image.stored_bytes(); } }
        if let FillKind::Signature(Signature::Strokes(strokes)) = &item.kind { if shared.insert(Arc::as_ptr(strokes) as usize) { points += strokes.strokes.iter().map(Vec::len).sum::<usize>(); } }
        if points > MAX_STROKE_POINTS_PER_DOCUMENT { return Err("The drawn signatures in this document have too many strokes together.".into()); }
        if image_bytes > MAX_IMAGE_BYTES_PER_DOCUMENT { return Err("The signature pictures in this document are too large together.".into()); }
    }
    Ok(())
}

/// The heap one snapshot holds for its items alone. Pictures and drawn strokes are shared between snapshots and are
/// counted once by `shared_bytes`.
pub(crate) fn own_bytes(items: &Vec<FillItem>) -> usize { items.capacity() * std::mem::size_of::<FillItem>() + items.iter().map(FillItem::text_heap).sum::<usize>() }

/// The bytes of every picture and drawn signature the snapshots hold, each counted once.
pub(crate) fn shared_bytes<'a>(snapshots: impl Iterator<Item = &'a Vec<PageSpec>>) -> usize {
    let mut seen = HashSet::new();
    snapshots.flatten().flat_map(|spec| &spec.fills).filter_map(FillItem::shared).filter(|(address, _)| seen.insert(*address)).map(|(_, bytes)| bytes).sum()
}
