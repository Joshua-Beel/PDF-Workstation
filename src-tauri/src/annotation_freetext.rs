//! FreeText (SM3 P2-8 commit 1, groundwork; not wired to editing, the editing plan or the recovery journal): the
//! model of a text box, its limits, the strict `/DA` parser and builder, and the appearance generator, built to
//! SM7's ruling `sm7-ruling-annot-p2-8-freetext` (2026-12-05). Latin text in the 12 Latin standard fonts only;
//! everything that needs another script or an embedded font is held on Joshua's Q4.
//! - T1: the font is one of the 14 standard names or their Acrobat aliases, matched as exact bytes. The appearance
//!   names a font resource built from constants only (`/Type1`, the standard name, `/WinAnsiEncoding`). Symbol and
//!   ZapfDingbats are recognised but refused by the generator: they do not use WinAnsi.
//! - T3: rotation is 0, 90, 180 or 270 and is done only by the form's `/Matrix`, from a fixed table, with the
//!   translation computed from `/Rect` so that the rotated `/BBox` is exactly `/Rect`. There is no `cm`.
//! - Content: only `q Q re W n f S g rg G RG w BT ET Tf Td Tj`, plus, when the opacity is below 1, exactly one
//!   `/GS0 gs` right after the opening `q`, naming the one app-made ExtGState (`/Type /CA /ca`, no `/BM`; ruling
//!   addendum). Text is written as hex strings of WinAnsi bytes. Text rendering mode stays 0. The content stays at
//!   or below 256 KiB. Colours have 0, 1 or 3 components: `k` and `K` are not used (addendum).
//! - `/DA` is read by a strict tokenizer (an optional `g` or `rg` and one `Tf`) and written from typed values only.
//! - Layout uses the compiled-in AFM metrics: lines break and align by advance width, and each line's ink is known
//!   from the glyph boxes. Text is clipped to the box inside the border.
//! - J3: when the clip cuts any ink, the generator reports overflow so the caller can warn. The box is never resized
//!   and the text never shrunk. The ink is Adobe's, not the viewer's: a substitute font can pass it slightly (1.27
//!   points at most in the PDFium tests), so a box that only just fits can lose a sliver unreported.
#![allow(dead_code, reason = "groundwork: wired to FreeText editing in a later P2-8 slice")]
use crate::annotation_font_metrics::{standard_metrics, FontMetrics};
use crate::editor::CropBox;
use lopdf::{dictionary, Dictionary, Object};
use std::fmt::Write as _;

pub const MAX_FREETEXT_COORDINATE: f32 = 1.0e7;
pub const MAX_FREETEXT_CHARS: usize = 4_096;
pub const MAX_FREETEXT_LINES: usize = 256;
pub const MIN_FREETEXT_SIZE: f32 = 4.0;
pub const MAX_FREETEXT_SIZE: f32 = 144.0;
pub const MAX_FREETEXT_BORDER: f32 = 100.0;
pub const MAX_FREETEXT_APPEARANCE_BYTES: usize = 256 * 1024;
/// The longest `/DA` string the parser reads.
pub const MAX_DA_BYTES: usize = 256;
/// The gap between the border and the text, in points.
pub const TEXT_PADDING: f32 = 2.0;
/// Line spacing as a multiple of the font size.
pub const LEADING: f32 = 1.2;
/// How far a line may pass the text width before it counts as too wide (rounding only).
const FIT_SLACK: f32 = 0.001;
/// How far ink may pass the clip before it counts as cut, in points: rounding at page coordinates, never visible.
const INK_SLACK: f32 = 0.05;

/// The 14 standard fonts (ISO 32000-1 9.6.2.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandardFont {
    Helvetica, HelveticaBold, HelveticaOblique, HelveticaBoldOblique,
    TimesRoman, TimesBold, TimesItalic, TimesBoldItalic,
    Courier, CourierBold, CourierOblique, CourierBoldOblique,
    Symbol, ZapfDingbats,
}

impl StandardFont {
    pub const ALL: [Self; 14] = [
        Self::Helvetica, Self::HelveticaBold, Self::HelveticaOblique, Self::HelveticaBoldOblique,
        Self::TimesRoman, Self::TimesBold, Self::TimesItalic, Self::TimesBoldItalic,
        Self::Courier, Self::CourierBold, Self::CourierOblique, Self::CourierBoldOblique,
        Self::Symbol, Self::ZapfDingbats,
    ];
    /// The standard PostScript name, also the `/BaseFont` of the constant font resource.
    pub fn name(self) -> &'static str {
        match self {
            Self::Helvetica => "Helvetica", Self::HelveticaBold => "Helvetica-Bold", Self::HelveticaOblique => "Helvetica-Oblique", Self::HelveticaBoldOblique => "Helvetica-BoldOblique",
            Self::TimesRoman => "Times-Roman", Self::TimesBold => "Times-Bold", Self::TimesItalic => "Times-Italic", Self::TimesBoldItalic => "Times-BoldItalic",
            Self::Courier => "Courier", Self::CourierBold => "Courier-Bold", Self::CourierOblique => "Courier-Oblique", Self::CourierBoldOblique => "Courier-BoldOblique",
            Self::Symbol => "Symbol", Self::ZapfDingbats => "ZapfDingbats",
        }
    }
    /// Acrobat's short resource name for the font in `/AcroForm /DR`.
    pub fn alias(self) -> &'static str {
        match self {
            Self::Helvetica => "Helv", Self::HelveticaBold => "HeBo", Self::HelveticaOblique => "HeOb", Self::HelveticaBoldOblique => "HeBO",
            Self::TimesRoman => "TiRo", Self::TimesBold => "TiBo", Self::TimesItalic => "TiIt", Self::TimesBoldItalic => "TiBI",
            Self::Courier => "Cour", Self::CourierBold => "CoBo", Self::CourierOblique => "CoOb", Self::CourierBoldOblique => "CoBO",
            Self::Symbol => "Symb", Self::ZapfDingbats => "ZaDb",
        }
    }
    /// Whether the font draws WinAnsi text; Symbol and ZapfDingbats have their own built-in encodings.
    pub fn is_latin(self) -> bool { !matches!(self, Self::Symbol | Self::ZapfDingbats) }
}

/// A `/DA` font token: a standard font, spelt as its standard name or as its Acrobat alias. A style edit keeps the
/// spelling it read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DaFont { pub font: StandardFont, pub alias: bool }

impl DaFont {
    /// Matches a `/DA` font name (without the slash) as exact bytes against the 14 names and the 14 aliases.
    pub fn from_name(name: &[u8]) -> Option<Self> {
        StandardFont::ALL.into_iter().find_map(|font| {
            if font.name().as_bytes() == name { Some(Self { font, alias: false }) }
            else if font.alias().as_bytes() == name { Some(Self { font, alias: true }) }
            else { None }
        })
    }
    pub fn token(self) -> &'static str { if self.alias { self.font.alias() } else { self.font.name() } }
}

/// Text alignment, `/Q` 0, 1 or 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align { Left, Centre, Right }

impl Align {
    pub fn from_q(value: i64) -> Option<Self> { match value { 0 => Some(Self::Left), 1 => Some(Self::Centre), 2 => Some(Self::Right), _ => None } }
    pub fn q(self) -> i64 { match self { Self::Left => 0, Self::Centre => 1, Self::Right => 2 } }
}

/// The text box's rotation, from the annotation's `/Rotate` (a direct 0, 90, 180 or 270, T3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation { R0, R90, R180, R270 }

impl Rotation {
    pub fn from_degrees(value: i64) -> Option<Self> { match value { 0 => Some(Self::R0), 90 => Some(Self::R90), 180 => Some(Self::R180), 270 => Some(Self::R270), _ => None } }
    pub fn degrees(self) -> i64 { match self { Self::R0 => 0, Self::R90 => 90, Self::R180 => 180, Self::R270 => 270 } }
    /// The four rotation entries of `/Matrix` (T3's fixed table): the text turns counter-clockwise by the angle, so
    /// it reads upright on a page shown turned clockwise by the same angle. The same table as pdf.js uses.
    pub fn table(self) -> [f32; 4] {
        match self { Self::R0 => [1.0, 0.0, 0.0, 1.0], Self::R90 => [0.0, 1.0, -1.0, 0.0], Self::R180 => [-1.0, 0.0, 0.0, -1.0], Self::R270 => [0.0, -1.0, 1.0, 0.0] }
    }
    fn quarter(self) -> bool { matches!(self, Self::R90 | Self::R270) }
}

/// A text box as typed values. `rect` is `/Rect` and `inset` is `/RD` (left, bottom, right, top, in page space).
/// `text` is the plain text, lines separated by `\n`. `text_colour` is the `/DA` colour (0, 1 or 3 components;
/// empty: black). `fill` is `/C` and `border_colour` the border's colour (0, 1 or 3 components; empty: none).
/// `opacity` is `/CA`, 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub struct FreeText {
    pub rect: CropBox,
    pub inset: [f32; 4],
    pub text: String,
    pub font: DaFont,
    pub size: f32,
    pub text_colour: Vec<f32>,
    pub fill: Vec<f32>,
    pub border_colour: Vec<f32>,
    pub border_width: f32,
    pub opacity: f32,
    pub align: Align,
    pub rotation: Rotation,
}

/// The generated appearance: the form dictionary, its content, and whether the clip cuts any text (J3: warn, keep
/// the edit, never resize or shrink).
#[derive(Debug)]
pub struct FreeTextAppearance { pub form: Dictionary, pub content: Vec<u8>, pub overflow: bool }

fn finite_coordinate(value: f32) -> bool { value.is_finite() && value.abs() <= MAX_FREETEXT_COORDINATE }

fn valid_colour(colour: &[f32]) -> bool { matches!(colour.len(), 0 | 1 | 3) && colour.iter().all(|value| value.is_finite() && (0.0..=1.0).contains(value)) }

/// The WinAnsi code of a character (ISO 32000-1 annex D), or `None`. Printable ASCII and U+00A0 to U+00FF keep
/// their code points; 27 characters map into 0x80 to 0x9F.
pub fn winansi(character: char) -> Option<u8> {
    let code = u32::from(character);
    if (0x20..=0x7e).contains(&code) || (0xa0..=0xff).contains(&code) { return u8::try_from(code).ok(); }
    Some(match character {
        '\u{20ac}' => 0x80, '\u{201a}' => 0x82, '\u{0192}' => 0x83, '\u{201e}' => 0x84, '\u{2026}' => 0x85, '\u{2020}' => 0x86, '\u{2021}' => 0x87,
        '\u{02c6}' => 0x88, '\u{2030}' => 0x89, '\u{0160}' => 0x8a, '\u{2039}' => 0x8b, '\u{0152}' => 0x8c, '\u{017d}' => 0x8e,
        '\u{2018}' => 0x91, '\u{2019}' => 0x92, '\u{201c}' => 0x93, '\u{201d}' => 0x94, '\u{2022}' => 0x95, '\u{2013}' => 0x96, '\u{2014}' => 0x97,
        '\u{02dc}' => 0x98, '\u{2122}' => 0x99, '\u{0161}' => 0x9a, '\u{203a}' => 0x9b, '\u{0153}' => 0x9c, '\u{017e}' => 0x9e, '\u{0178}' => 0x9f,
        _ => return None,
    })
}

/// The text as WinAnsi bytes, one entry per `\n`-separated paragraph. Refuses a control character other than
/// `\n` (NUL and tab included), a character with no WinAnsi code (Q4: held), and text over 4,096 characters or
/// 256 paragraphs.
pub fn encode_text(text: &str) -> Result<Vec<Vec<u8>>, String> {
    if text.chars().count() > MAX_FREETEXT_CHARS { return Err("A text box holds at most 4,096 characters.".into()); }
    let mut paragraphs = vec![Vec::new()];
    for character in text.chars() {
        if character == '\n' {
            if paragraphs.len() == MAX_FREETEXT_LINES { return Err("A text box holds at most 256 lines.".into()); }
            paragraphs.push(Vec::new());
            continue;
        }
        if character.is_control() { return Err("Text boxes can't hold control characters such as tabs.".into()); }
        let Some(code) = winansi(character) else { return Err("This text box can't hold characters outside Western European text yet.".into()) };
        paragraphs.last_mut().expect("starts with one paragraph").push(code);
    }
    Ok(paragraphs)
}

/// Checks every typed value against the ruling's limits: geometry, `/RD` (the shapes rule), text, font, size,
/// colours and border width. Does not lay out the text; `freetext_appearance` also checks the fit and the size.
pub fn validate_freetext(freetext: &FreeText) -> Result<(), String> {
    let rect = freetext.rect;
    if ![rect.left, rect.bottom, rect.right, rect.top].into_iter().all(finite_coordinate) || rect.right <= rect.left || rect.top <= rect.bottom { return Err("The text box has an invalid rectangle.".into()); }
    if freetext.inset.iter().any(|value| !(value.is_finite() && *value >= 0.0)) { return Err("The text box has an invalid /RD.".into()); }
    let [left, bottom, right, top] = freetext.inset;
    if left + right > (rect.right - rect.left) / 2.0 || bottom + top > (rect.top - rect.bottom) / 2.0 { return Err("The text box's /RD insets take more than half of its rectangle.".into()); }
    if !freetext.font.font.is_latin() { return Err("Symbol and ZapfDingbats text boxes can't be redrawn.".into()); }
    if !(freetext.size.is_finite() && (MIN_FREETEXT_SIZE..=MAX_FREETEXT_SIZE).contains(&freetext.size)) { return Err("The text size must be 4 through 144 points.".into()); }
    if !valid_colour(&freetext.text_colour) || !valid_colour(&freetext.fill) || !valid_colour(&freetext.border_colour) { return Err("The text box colour is out of range.".into()); }
    if !(freetext.border_width.is_finite() && (0.0..=MAX_FREETEXT_BORDER).contains(&freetext.border_width)) { return Err("The border width is out of range.".into()); }
    if !(freetext.opacity.is_finite() && (0.0..=1.0).contains(&freetext.opacity)) { return Err("The text box opacity is out of range.".into()); }
    encode_text(&freetext.text)?;
    Ok(())
}

/// The box size in form space (width, height): `/Rect`'s size, swapped for 90 and 270.
fn form_size(freetext: &FreeText) -> (f32, f32) {
    let (width, height) = (freetext.rect.right - freetext.rect.left, freetext.rect.top - freetext.rect.bottom);
    if freetext.rotation.quarter() { (height, width) } else { (width, height) }
}

/// `/RD` in form space (left, bottom, right, top): the page-space insets turned with the text.
fn form_inset(freetext: &FreeText) -> [f32; 4] {
    let [left, bottom, right, top] = freetext.inset;
    match freetext.rotation { Rotation::R0 => [left, bottom, right, top], Rotation::R90 => [bottom, right, top, left], Rotation::R180 => [right, top, left, bottom], Rotation::R270 => [top, left, bottom, right] }
}

/// `/Matrix` for a turned box: the fixed rotation entries, and the translation that maps the form's `/BBox`
/// (0, 0, form width, form height) exactly onto `/Rect`.
fn matrix(freetext: &FreeText) -> [f32; 6] {
    let rect = freetext.rect;
    let [a, b, c, d] = freetext.rotation.table();
    let (e, f) = match freetext.rotation { Rotation::R0 => (rect.left, rect.bottom), Rotation::R90 => (rect.right, rect.bottom), Rotation::R180 => (rect.right, rect.top), Rotation::R270 => (rect.left, rect.top) };
    [a, b, c, d, e, f]
}

/// The boxes the appearance draws, in form space: `inner` is the box inside `/RD` (filled), `border` the path the
/// border stroke runs along (half the width inside `inner`), `clip` the clip for the text (the full border width
/// inside `inner`), and `text` the area lines are laid out in (the padding inside `clip`; the ink of an italic or
/// accented letter may reach into the padding). For an unturned box form space is page space.
struct Boxes { inner: CropBox, border: CropBox, clip: CropBox, text: CropBox }

fn boxes(freetext: &FreeText) -> Result<Boxes, String> {
    let (width, height) = form_size(freetext);
    let (x, y) = if freetext.rotation == Rotation::R0 { (freetext.rect.left, freetext.rect.bottom) } else { (0.0, 0.0) };
    let [left, bottom, right, top] = form_inset(freetext);
    let inner = CropBox { left: x + left, bottom: y + bottom, right: x + width - right, top: y + height - top };
    let shrink = |by: f32| CropBox { left: inner.left + by, bottom: inner.bottom + by, right: inner.right - by, top: inner.top - by };
    let drawn = if freetext.border_colour.is_empty() { 0.0 } else { freetext.border_width };
    let (border, clip, text) = (shrink(drawn / 2.0), shrink(drawn), shrink(drawn + TEXT_PADDING));
    if text.right <= text.left || text.top <= text.bottom { return Err("The text box is too small for its border.".into()); }
    Ok(Boxes { inner, border, clip, text })
}

/// One laid-out line: its WinAnsi bytes and its width in points.
type Line = (Vec<u8>, f32);

/// Breaks the paragraphs into lines no wider than `available`, greedily, in time linear in the text. Refuses a
/// character the font has no glyph for, and more than 256 lines.
/// - A break takes the whole run of spaces, and spaces at a paragraph's end hang on its last line: neither indents a
///   line nor starts one.
/// - A word breaks between characters only when it is wider than a line. Spaces that open a paragraph indent it; a
///   word that fits a line but not beside that indent goes to the next line whole.
fn wrap(paragraphs: &[Vec<u8>], metrics: &FontMetrics, size: f32, available: f32) -> Result<Vec<Line>, String> {
    let advance = |code: u8| f32::from(metrics.widths[usize::from(code)]) * size / 1000.0;
    if paragraphs.iter().flatten().any(|code| metrics.widths[usize::from(*code)] == 0) { return Err("The font has no glyph for a character in this text.".into()); }
    let measure = |bytes: &[u8]| { let end = bytes.iter().rposition(|code| *code != b' ').map_or(0, |at| at + 1); bytes[..end].iter().map(|code| advance(*code)).sum::<f32>() };
    let mut lines: Vec<Line> = Vec::new();
    let push = |bytes: &[u8], lines: &mut Vec<Line>| -> Result<(), String> {
        if lines.len() == MAX_FREETEXT_LINES { return Err("The text would wrap to more than 256 lines.".into()); }
        lines.push((bytes.to_vec(), measure(bytes)));
        Ok(())
    };
    for paragraph in paragraphs {
        // `gap` is the last run of spaces on the line before the word being placed.
        let (mut start, mut width, mut gap, mut at) = (0usize, 0.0f32, None::<(usize, usize)>, 0usize);
        while at < paragraph.len() {
            let code = paragraph[at];
            if code == b' ' {
                let end = at + paragraph[at..].iter().take_while(|code| **code == b' ').count();
                gap = Some((at, end));
                width += advance(code) * (end - at) as f32;
                at = end;
                continue;
            }
            if width + advance(code) > available + FIT_SLACK && at > start {
                // Only a paragraph's own indent can open a line with spaces, so this looks ahead once a paragraph.
                let fits = |word: usize| paragraph[word..].iter().take_while(|code| **code != b' ').map(|code| advance(*code)).sum::<f32>() <= available + FIT_SLACK;
                let (end, next) = match gap { Some((from, to)) if from > start || fits(to) => (from, to), _ => (at, at) };
                push(&paragraph[start..end], &mut lines)?;
                (start, gap) = (next, None);
                width = paragraph[start..at].iter().map(|code| advance(*code)).sum();
                continue;
            }
            width += advance(code);
            at += 1;
        }
        push(&paragraph[start..], &mut lines)?;
    }
    Ok(lines)
}

/// The box of a line's ink from the line's origin, in points, or `None` when the line draws nothing. A glyph whose
/// AFM box is empty though it draws (the euro sign) counts as its advance by the ascender, with an allowance for a
/// slant and for a curve below the baseline.
fn line_ink(bytes: &[u8], metrics: &FontMetrics, size: f32) -> Option<CropBox> {
    let (mut x, mut ink) = (0.0f32, None::<CropBox>);
    for code in bytes {
        let width = metrics.widths[usize::from(*code)];
        if !matches!(*code, b' ' | 0xa0) {
            let [left, bottom, right, top] = match metrics.boxes[usize::from(*code)] { [0, 0, 0, 0] => [-50.0, -50.0, f32::from(width) + 100.0, f32::from(metrics.ascender)], glyph => glyph.map(f32::from) }.map(|value| value * size / 1000.0);
            let glyph = CropBox { left: x + left, bottom, right: x + right, top };
            ink = Some(ink.map_or(glyph, |ink| CropBox { left: ink.left.min(glyph.left), bottom: ink.bottom.min(glyph.bottom), right: ink.right.max(glyph.right), top: ink.top.max(glyph.top) }));
        }
        x += f32::from(width) * size / 1000.0;
    }
    ink
}

fn colour_operator(colour: &[f32], stroke: bool) -> Option<String> {
    let operator = match (colour.len(), stroke) { (1, true) => "G", (3, true) => "RG", (1, false) => "g", (3, false) => "rg", _ => return None };
    let mut text = String::new();
    for value in colour { let _ = write!(text, "{value:.6} "); }
    text.push_str(operator);
    Some(text)
}

/// A string as a PDF hex string of its bytes.
pub fn hex_string(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2 + 2);
    text.push('<');
    for byte in bytes { let _ = write!(text, "{byte:02X}"); }
    text.push('>');
    text
}

/// The constant font resource (T1): never a font from the file.
fn font_resource(font: StandardFont) -> Dictionary {
    dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => font.name(), "Encoding" => "WinAnsiEncoding" }
}

/// The appearance of a text box from its typed values and the font's metrics. `/BBox` is `/Rect` with no
/// `/Matrix` when unturned; when turned it is (0, 0, form width, form height) and `/Matrix` maps it onto `/Rect`.
/// Refused when `validate_freetext` refuses, a glyph is missing, the text wraps to more than 256 lines, or the
/// content would pass 256 KiB.
pub fn freetext_appearance_with(freetext: &FreeText, metrics: &FontMetrics) -> Result<FreeTextAppearance, String> {
    validate_freetext(freetext)?;
    let paragraphs = encode_text(&freetext.text)?;
    let boxes = boxes(freetext)?;
    let available = boxes.text.right - boxes.text.left;
    let lines = wrap(&paragraphs, metrics, freetext.size, available)?;
    let size = freetext.size;
    let leading = size * LEADING;
    let (text, clip) = (&boxes.text, &boxes.clip);
    // The first baseline sits one ascender below the text area, or lower when an accented capital on the first line
    // would otherwise pass the clip.
    let ascent = f32::from(metrics.ascender) * size / 1000.0;
    let tallest = lines.first().and_then(|(bytes, _)| line_ink(bytes, metrics, size)).map_or(0.0, |ink| ink.top);
    let first = (text.top - ascent).min(clip.top - tallest);
    let mut overflow = false;

    let mut content = String::from("q\n");
    let translucent = freetext.opacity < 1.0;
    if translucent { content.push_str("/GS0 gs\n"); }
    if let Some(operator) = colour_operator(&freetext.fill, false) {
        let inner = &boxes.inner;
        let _ = writeln!(content, "{operator}\n{:.6} {:.6} {:.6} {:.6} re\nf", inner.left, inner.bottom, inner.right - inner.left, inner.top - inner.bottom);
    }
    if freetext.border_width > 0.0 {
        if let Some(operator) = colour_operator(&freetext.border_colour, true) {
            let border = &boxes.border;
            let _ = writeln!(content, "{operator}\n{:.6} w\n{:.6} {:.6} {:.6} {:.6} re\nS", freetext.border_width, border.left, border.bottom, border.right - border.left, border.top - border.bottom);
        }
    }
    let _ = writeln!(content, "{:.6} {:.6} {:.6} {:.6} re\nW\nn", clip.left, clip.bottom, clip.right - clip.left, clip.top - clip.bottom);
    let _ = writeln!(content, "BT\n/F1 {size:.6} Tf");
    // No colour means black, and must say so: the fill's colour is still the current one here.
    content.push_str(&colour_operator(&freetext.text_colour, false).unwrap_or_else(|| "0 g".into()));
    content.push('\n');
    let (mut x, mut y) = (0.0f32, 0.0f32);
    for (index, (bytes, width)) in lines.iter().enumerate() {
        let mut left = match freetext.align { Align::Left => text.left, Align::Centre => text.left + (available - width) / 2.0, Align::Right => text.right - width };
        let baseline = first - leading * index as f32;
        if let Some(ink) = line_ink(bytes, metrics, size) {
            // A line whose first or last letter leans past the clip shifts by just that much; the left edge wins.
            left = left.min(clip.right - ink.right).max(clip.left - ink.left);
            overflow |= left + ink.right > clip.right + INK_SLACK || baseline + ink.bottom < clip.bottom - INK_SLACK || baseline + ink.top > clip.top + INK_SLACK;
        }
        let _ = writeln!(content, "{:.6} {:.6} Td", left - x, baseline - y);
        (x, y) = (left, baseline);
        let end = bytes.iter().rposition(|code| *code != b' ').map_or(0, |at| at + 1);
        if end > 0 { let _ = writeln!(content, "{} Tj", hex_string(&bytes[..end])); }
        if content.len() > MAX_FREETEXT_APPEARANCE_BYTES { return Err("The text box appearance would exceed 256 KiB.".into()); }
    }
    content.push_str("ET\nQ\n");
    if content.len() > MAX_FREETEXT_APPEARANCE_BYTES { return Err("The text box appearance would exceed 256 KiB.".into()); }

    let mut resources = dictionary! { "Font" => dictionary! { "F1" => font_resource(freetext.font.font) } };
    if translucent { resources.set("ExtGState", dictionary! { "GS0" => dictionary! { "Type" => "ExtGState", "CA" => Object::Real(freetext.opacity), "ca" => Object::Real(freetext.opacity) } }); }
    let rect = freetext.rect;
    let mut form = dictionary! { "Type" => "XObject", "Subtype" => "Form", "Resources" => resources };
    if freetext.rotation == Rotation::R0 {
        form.set("BBox", vec![Object::Real(rect.left), Object::Real(rect.bottom), Object::Real(rect.right), Object::Real(rect.top)]);
    } else {
        let (width, height) = form_size(freetext);
        form.set("BBox", vec![Object::Real(0.0), Object::Real(0.0), Object::Real(width), Object::Real(height)]);
        form.set("Matrix", matrix(freetext).iter().map(|value| Object::Real(*value)).collect::<Vec<_>>());
    }
    Ok(FreeTextAppearance { form, content: content.into_bytes(), overflow })
}

/// The appearance with the compiled-in metrics of the box's font. Refused for Symbol and ZapfDingbats.
pub fn freetext_appearance(freetext: &FreeText) -> Result<FreeTextAppearance, String> {
    let metrics = standard_metrics(freetext.font.font).ok_or("Symbol and ZapfDingbats text boxes can't be redrawn.")?;
    freetext_appearance_with(freetext, metrics)
}

/// The typed content of a `/DA` string: the font token, the size and the colour (0, 1 or 3 components).
#[derive(Clone, Debug, PartialEq)]
pub struct DefaultAppearance { pub font: DaFont, pub size: f32, pub colour: Vec<f32> }

/// A PDF number as `/DA` may hold it: an optional sign, digits and at most one point, no exponent, at most 32
/// characters, finite.
fn da_number(token: &[u8]) -> Option<f32> {
    if token.is_empty() || token.len() > 32 { return None; }
    let digits = token.strip_prefix(b"+").or_else(|| token.strip_prefix(b"-")).unwrap_or(token);
    if digits.is_empty() || digits == b"." || digits.iter().filter(|byte| **byte == b'.').count() > 1 || !digits.iter().all(|byte| byte.is_ascii_digit() || *byte == b'.') { return None; }
    std::str::from_utf8(token).ok()?.parse::<f32>().ok().filter(|value| value.is_finite())
}

/// Parses `/DA` strictly: exactly one `/<font> <size> Tf`, where the font is a standard name or alias in exact
/// bytes, and at most one colour, `<gray> g` or `<r> <g> <b> rg`, each in 0 to 1, in either order. Any other token,
/// operator, escape or byte refuses, which makes the annotation move-only. The size is returned as read; the edit
/// limits are checked by `validate_freetext`.
pub fn parse_default_appearance(bytes: &[u8]) -> Result<DefaultAppearance, String> {
    const REFUSED: &str = "The text box's default appearance (/DA) is not one this app can redraw.";
    if bytes.len() > MAX_DA_BYTES || !bytes.iter().all(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0c) || (0x21..=0x7e).contains(byte)) { return Err(REFUSED.into()); }
    let (mut font, mut colour): (Option<(DaFont, f32)>, Option<Vec<f32>>) = (None, None);
    let mut operands: Vec<&[u8]> = Vec::new();
    for token in bytes.split(|byte| matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0c)).filter(|token| !token.is_empty()) {
        match token {
            b"Tf" => {
                let [name, size] = operands[..] else { return Err(REFUSED.into()) };
                let font_name = name.strip_prefix(b"/").ok_or(REFUSED)?;
                let parsed = DaFont::from_name(font_name).ok_or(REFUSED)?;
                let size = da_number(size).ok_or(REFUSED)?;
                if font.replace((parsed, size)).is_some() { return Err(REFUSED.into()); }
                operands.clear();
            }
            b"g" | b"rg" => {
                let want = if token == b"g" { 1 } else { 3 };
                if operands.len() != want { return Err(REFUSED.into()); }
                let values = operands.iter().map(|operand| da_number(operand).filter(|value| (0.0..=1.0).contains(value))).collect::<Option<Vec<_>>>().ok_or(REFUSED)?;
                if colour.replace(values).is_some() { return Err(REFUSED.into()); }
                operands.clear();
            }
            _ if token.starts_with(b"/") || da_number(token).is_some() => {
                if operands.len() == 3 { return Err(REFUSED.into()); }
                operands.push(token);
            }
            _ => return Err(REFUSED.into()),
        }
    }
    if !operands.is_empty() { return Err(REFUSED.into()); }
    let (font, size) = font.ok_or(REFUSED)?;
    Ok(DefaultAppearance { font, size, colour: colour.unwrap_or_default() })
}

/// Writes `/DA` from typed values only (never copied from the file): `/<token> <size> Tf` and the colour, if any.
pub fn default_appearance_string(appearance: &DefaultAppearance) -> Result<String, String> {
    if !(appearance.size.is_finite() && (MIN_FREETEXT_SIZE..=MAX_FREETEXT_SIZE).contains(&appearance.size)) { return Err("The text size must be 4 through 144 points.".into()); }
    if !valid_colour(&appearance.colour) { return Err("The text colour is out of range.".into()); }
    let mut text = format!("/{} {} Tf", appearance.font.token(), appearance.size);
    if let Some(operator) = colour_operator(&appearance.colour, false) { text.push(' '); text.push_str(&operator); }
    Ok(text)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Synthetic test metrics (not any real font's): every printable WinAnsi code is 500 units wide, a space 250,
    /// with no glyph at the control codes 0x00 to 0x1F, 0x7F, or at 0x81, 0x8D, 0x8F, 0x90 and 0x9D (unassigned in
    /// WinAnsi). Each letter's ink is its advance wide, from 250 below the baseline to 750 above.
    pub(crate) fn metrics() -> FontMetrics {
        let mut widths = [500u16; 256];
        for code in (0..0x20).chain([0x7f, 0x81, 0x8d, 0x8f, 0x90, 0x9d]) { widths[code] = 0; }
        widths[usize::from(b' ')] = 250;
        let boxes = widths.map(|width| if width == 500 { [0, -250, 500, 750] } else { [0; 4] });
        FontMetrics { widths, boxes, ascender: 750 }
    }

    pub(crate) fn sample() -> FreeText {
        FreeText {
            rect: CropBox { left: 100.0, bottom: 500.0, right: 300.0, top: 560.0 }, inset: [0.0; 4], text: "Hello world".into(),
            font: DaFont { font: StandardFont::Helvetica, alias: true }, size: 10.0, text_colour: vec![0.0], fill: Vec::new(), border_colour: Vec::new(),
            border_width: 0.0, opacity: 1.0, align: Align::Left, rotation: Rotation::R0,
        }
    }

    fn draw(freetext: &FreeText) -> (FreeTextAppearance, String) {
        let appearance = freetext_appearance_with(freetext, &metrics()).unwrap();
        let text = String::from_utf8(appearance.content.clone()).unwrap();
        (appearance, text)
    }

    /// Every operator in the content, by splitting on whitespace and skipping numbers, names and hex strings.
    fn operators(content: &str) -> Vec<String> {
        content.split_ascii_whitespace().filter(|token| !(token.starts_with('/') || token.starts_with('<') || da_number(token.as_bytes()).is_some())).map(str::to_owned).collect()
    }

    fn sorted_keys(dictionary: &Dictionary) -> Vec<String> {
        let mut keys = dictionary.iter().map(|(key, _)| String::from_utf8_lossy(key).into_owned()).collect::<Vec<_>>();
        keys.sort();
        keys
    }

    #[test]
    fn every_appearance_uses_only_the_ruled_operators_and_hex_strings() {
        const ALLOWED: &[&str] = &["q", "Q", "re", "W", "n", "f", "S", "g", "rg", "G", "RG", "w", "BT", "ET", "Tf", "Td", "Tj"];
        for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
            for (align, opacity) in [(Align::Left, 1.0), (Align::Centre, 0.5), (Align::Right, 0.0)] {
                let mut freetext = sample();
                (freetext.rotation, freetext.align, freetext.fill, freetext.border_colour, freetext.border_width, freetext.opacity) = (rotation, align, vec![1.0, 1.0, 0.8], vec![1.0, 0.0, 0.0], 1.5, opacity);
                freetext.text = "Caf\u{e9} \u{2014} \u{201c}quoted\u{201d}\nsecond (line) \\ with <brackets>".into();
                let (_, content) = draw(&freetext);
                // `gs` is allowed only as one `/GS0 gs` right after the opening `q`, and only below opacity 1.
                let rest = if opacity < 1.0 { content.strip_prefix("q\n/GS0 gs\n").map(|rest| format!("q\n{rest}")).expect("gs right after q") } else { content.clone() };
                assert_eq!(content.matches("gs").count(), usize::from(opacity < 1.0), "{content}");
                for operator in operators(&rest) { assert!(ALLOWED.contains(&operator.as_str()), "{operator} in {content}"); }
                assert!(!content.contains('(') && !content.contains(')'), "no literal strings: {content}");
                assert!(content.contains("436166E9") && content.contains("286C696E6529"), "WinAnsi bytes as hex: {content}");
            }
        }
    }

    #[test]
    fn the_form_has_fixed_keys_and_a_constant_font_resource() {
        let (appearance, _) = draw(&sample());
        assert_eq!(sorted_keys(&appearance.form), ["BBox", "Resources", "Subtype", "Type"], "no /Matrix when unturned");
        let bbox = appearance.form.get(b"BBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
        assert_eq!(bbox, [100.0, 500.0, 300.0, 560.0]);
        let resources = appearance.form.get(b"Resources").unwrap().as_dict().unwrap();
        assert_eq!(sorted_keys(resources), ["Font"]);
        let fonts = resources.get(b"Font").unwrap().as_dict().unwrap();
        assert_eq!(sorted_keys(fonts), ["F1"]);
        let font = fonts.get(b"F1").unwrap().as_dict().unwrap();
        assert_eq!(sorted_keys(font), ["BaseFont", "Encoding", "Subtype", "Type"]);
        assert_eq!(font.get(b"BaseFont").unwrap().as_name().unwrap(), b"Helvetica", "the alias Helv draws as the standard name");
        assert_eq!(font.get(b"Encoding").unwrap().as_name().unwrap(), b"WinAnsiEncoding");
        let mut faint = sample(); faint.opacity = 0.4;
        let (appearance, content) = draw(&faint);
        let resources = appearance.form.get(b"Resources").unwrap().as_dict().unwrap();
        assert_eq!(sorted_keys(resources), ["ExtGState", "Font"]);
        let states = resources.get(b"ExtGState").unwrap().as_dict().unwrap();
        assert_eq!(sorted_keys(states), ["GS0"]);
        let state = states.get(b"GS0").unwrap().as_dict().unwrap();
        assert_eq!(sorted_keys(state), ["CA", "Type", "ca"], "no /BM");
        assert_eq!((state.get(b"CA").unwrap().as_float().unwrap(), state.get(b"ca").unwrap().as_float().unwrap()), (0.4, 0.4));
        assert!(content.starts_with("q\n/GS0 gs\n") && content.matches(" gs").count() == 1);
        let mut times = sample(); times.font = DaFont { font: StandardFont::TimesBoldItalic, alias: false };
        let (appearance, _) = draw(&times);
        let base = appearance.form.get(b"Resources").unwrap().as_dict().unwrap().get(b"Font").unwrap().as_dict().unwrap().get(b"F1").unwrap().as_dict().unwrap().get(b"BaseFont").unwrap().as_name().unwrap().to_vec();
        assert_eq!(base, b"Times-BoldItalic");
    }

    fn apply(matrix: [f32; 6], (x, y): (f32, f32)) -> (f32, f32) { (matrix[0] * x + matrix[2] * y + matrix[4], matrix[1] * x + matrix[3] * y + matrix[5]) }

    fn turned_box(matrix: [f32; 6], area: &CropBox) -> CropBox {
        let corners = [(area.left, area.bottom), (area.right, area.bottom), (area.left, area.top), (area.right, area.top)].map(|corner| apply(matrix, corner));
        CropBox {
            left: corners.iter().map(|c| c.0).fold(f32::MAX, f32::min), bottom: corners.iter().map(|c| c.1).fold(f32::MAX, f32::min),
            right: corners.iter().map(|c| c.0).fold(f32::MIN, f32::max), top: corners.iter().map(|c| c.1).fold(f32::MIN, f32::max),
        }
    }

    #[test]
    fn a_turned_box_maps_its_bbox_exactly_onto_rect_with_the_fixed_table() {
        for rotation in [Rotation::R90, Rotation::R180, Rotation::R270] {
            let mut freetext = sample(); freetext.rotation = rotation; freetext.inset = [1.0, 2.0, 3.0, 4.0];
            (freetext.border_colour, freetext.border_width) = (vec![0.0], 2.0);
            let (appearance, content) = draw(&freetext);
            assert_eq!(sorted_keys(&appearance.form), ["BBox", "Matrix", "Resources", "Subtype", "Type"]);
            let matrix: [f32; 6] = appearance.form.get(b"Matrix").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>().try_into().unwrap();
            assert_eq!(matrix[..4], rotation.table(), "{rotation:?}");
            assert!(matrix[..4].iter().all(|value| [0.0, 1.0, -1.0].contains(value)));
            let bbox = appearance.form.get(b"BBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
            let (width, height) = if matches!(rotation, Rotation::R180) { (200.0, 60.0) } else { (60.0, 200.0) };
            assert_eq!(bbox, [0.0, 0.0, width, height], "{rotation:?}");
            assert_eq!(turned_box(matrix, &CropBox { left: 0.0, bottom: 0.0, right: width, top: height }), freetext.rect, "{rotation:?}: /BBox lands exactly on /Rect");
            // The filled box inside /RD, once turned, is /Rect inset by /RD in page space.
            let filled = boxes(&freetext).unwrap().inner;
            assert_eq!(turned_box(matrix, &filled), CropBox { left: 101.0, bottom: 502.0, right: 297.0, top: 556.0 }, "{rotation:?}: /RD turns with the text");
            assert!(!content.contains(" cm"), "no cm");
        }
    }

    #[test]
    fn lines_wrap_at_spaces_and_long_words_break_between_characters() {
        // Text box width: 200 - 2 * 2 padding = 196 points; at 10 pt each letter is 5 points, a space 2.5.
        let paragraphs = encode_text(&format!("{} {}\n\n{}", "a".repeat(30), "b".repeat(20), "c".repeat(50))).unwrap();
        let lines = wrap(&paragraphs, &metrics(), 10.0, 196.0).unwrap();
        let text = lines.iter().map(|(bytes, _)| String::from_utf8(bytes.clone()).unwrap()).collect::<Vec<_>>();
        assert_eq!(text, ["a".repeat(30), "b".repeat(20), String::new(), "c".repeat(39), "c".repeat(11)]);
        assert_eq!(lines[0].1, 150.0);
    }

    /// Courier 10 in 30 points: five characters a line.
    #[test]
    fn spaces_at_a_break_or_a_paragraph_end_never_indent_split_or_add_a_line() {
        let courier = standard_metrics(StandardFont::Courier).unwrap();
        for (text, expected) in [
            ("hello\nB", vec!["hello", "B"]), ("hello \nB", vec!["hello", "B"]), ("hello              ", vec!["hello"]), ("ab cd              \nB", vec!["ab cd", "B"]),
            ("hello abc", vec!["hello", "abc"]), ("hello  abc", vec!["hello", "abc"]), ("hello  world", vec!["hello", "world"]), ("hi    world", vec!["hi", "world"]),
            ("a  b c", vec!["a  b", "c"]), ("  abc", vec!["  abc"]), (" hello", vec!["", "hello"]), ("          hello", vec!["", "hello"]),
            (" helloworld", vec![" hell", "oworl", "d"]), ("hi helloworld", vec!["hi", "hello", "world"]), ("      ", vec![""]), ("", vec![""]), ("a\n\nb", vec!["a", "", "b"]),
        ] {
            let lines = wrap(&encode_text(text).unwrap(), courier, 10.0, 30.0).unwrap();
            let drawn = lines.iter().map(|(bytes, _)| String::from_utf8(bytes.clone()).unwrap().trim_end_matches(' ').to_owned()).collect::<Vec<_>>();
            assert_eq!(drawn, expected, "{text:?}");
            assert!(lines.iter().all(|line| line.1 <= 30.0 + FIT_SLACK), "{text:?}");
        }
        let mut freetext = sample();
        (freetext.font, freetext.rect.right, freetext.rect.bottom) = (DaFont { font: StandardFont::Courier, alias: false }, 134.0, 530.0);
        for text in ["hello\nB", "hello \nB"] {
            freetext.text = text.into();
            assert!(!real(&freetext).0, "{text:?}: a trailing space is no reason to warn");
        }
    }

    #[test]
    fn text_with_no_colour_of_its_own_is_black_and_never_the_fill_colour() {
        for fill in [Vec::new(), vec![0.9], vec![1.0, 1.0, 0.0]] {
            let mut freetext = sample();
            (freetext.text_colour, freetext.fill) = (Vec::new(), fill);
            let (_, content) = draw(&freetext);
            assert!(content.contains("BT\n/F1 10.000000 Tf\n0 g\n"), "{content}");
        }
    }

    #[test]
    fn alignment_positions_each_line_inside_the_text_box() {
        for (align, x) in [(Align::Left, "102.000000"), (Align::Centre, "173.750000"), (Align::Right, "245.500000")] {
            let mut freetext = sample(); freetext.align = align;
            let (_, content) = draw(&freetext);
            // "Hello world": 10 letters * 5 + 2.5 = 52.5 points; the text box runs from 102 to 298.
            assert!(content.contains(&format!("{x} 550.500000 Td\n")), "{align:?}: {content}");
        }
    }

    #[test]
    fn overflow_is_reported_and_the_text_is_clipped_inside_the_border() {
        let (appearance, content) = draw(&sample());
        assert!(!appearance.overflow);
        assert!(content.contains("100.000000 500.000000 200.000000 60.000000 re\nW\nn\nBT"), "{content}");
        let mut tall = sample(); tall.text = "line\n".repeat(5) + "line";
        assert!(draw(&tall).0.overflow, "six lines of 12 points do not fit 60 points");
        tall.text = "line\n".repeat(5);
        assert!(!draw(&tall).0.overflow, "five lines fit, and a blank sixth hides nothing");
        let mut wide = sample(); wide.size = 144.0; wide.text = "W".into(); wide.rect.right = 150.0;
        assert!(draw(&wide).0.overflow, "a glyph wider than the box");
        let mut narrow = sample(); narrow.rect.right = 104.5; narrow.text = "W".into();
        let (appearance, content) = draw(&narrow);
        assert!(appearance.overflow, "a 5-point glyph is cut by a 4.5-point box though its one 10-point line fits the height");
        assert_eq!(content.matches(" Tj").count(), 1, "{content}");
        narrow.rect.right = 106.0;
        assert!(!draw(&narrow).0.overflow, "in a 6-point box the glyph reaches into the padding, and nothing is cut");
        let mut lines = sample(); lines.text = "Hello\nworld".into();
        assert!(!draw(&lines).0.overflow, "two short lines fit both ways");
    }

    #[test]
    fn fill_border_and_text_colour_use_only_gray_and_rgb() {
        let mut freetext = sample();
        (freetext.fill, freetext.border_colour, freetext.border_width, freetext.text_colour) = (vec![0.9], vec![0.0, 0.0, 1.0], 2.0, vec![1.0, 0.0, 0.0]);
        let (_, content) = draw(&freetext);
        assert!(content.starts_with("q\n0.900000 g\n100.000000 500.000000 200.000000 60.000000 re\nf\n0.000000 0.000000 1.000000 RG\n2.000000 w\n101.000000 501.000000 198.000000 58.000000 re\nS\n102.000000 502.000000 196.000000 56.000000 re\nW\nn\nBT\n/F1 10.000000 Tf\n1.000000 0.000000 0.000000 rg\n"), "{content}");
        for colour in [vec![0.0, 0.0, 0.0, 1.0], vec![0.0, 0.0], vec![1.5], vec![f32::NAN]] {
            for field in 0..3 {
                let mut bad = sample();
                match field { 0 => bad.fill = colour.clone(), 1 => bad.border_colour = colour.clone(), _ => bad.text_colour = colour.clone() }
                assert!(freetext_appearance_with(&bad, &metrics()).is_err(), "{colour:?} in field {field}");
            }
        }
    }

    #[test]
    fn hostile_and_out_of_range_values_refuse() {
        type Change = Box<dyn Fn(&mut FreeText)>;
        let cases: Vec<(&str, Change)> = vec![
            ("NUL", Box::new(|f: &mut FreeText| f.text = "a\u{0}b".into())),
            ("tab", Box::new(|f: &mut FreeText| f.text = "a\tb".into())),
            ("carriage return", Box::new(|f: &mut FreeText| f.text = "a\r\nb".into())),
            ("C1 control", Box::new(|f: &mut FreeText| f.text = "a\u{85}b".into())),
            ("Greek (Q4)", Box::new(|f: &mut FreeText| f.text = "\u{3b1}".into())),
            ("CJK (Q4)", Box::new(|f: &mut FreeText| f.text = "\u{4e2d}".into())),
            ("4,097 characters", Box::new(|f: &mut FreeText| f.text = "a".repeat(4_097))),
            ("257 paragraphs", Box::new(|f: &mut FreeText| f.text = "\n".repeat(256))),
            ("size 3.9", Box::new(|f: &mut FreeText| f.size = 3.9)),
            ("size 145", Box::new(|f: &mut FreeText| f.size = 145.0)),
            ("size NaN", Box::new(|f: &mut FreeText| f.size = f32::NAN)),
            ("border 101", Box::new(|f: &mut FreeText| { f.border_width = 101.0; f.border_colour = vec![0.0]; })),
            ("border negative", Box::new(|f: &mut FreeText| f.border_width = -1.0)),
            ("opacity 1.1", Box::new(|f: &mut FreeText| f.opacity = 1.1)),
            ("opacity negative", Box::new(|f: &mut FreeText| f.opacity = -0.1)),
            ("opacity NaN", Box::new(|f: &mut FreeText| f.opacity = f32::NAN)),
            ("rect past 1e7", Box::new(|f: &mut FreeText| f.rect.right = 2.0e7)),
            ("rect reversed", Box::new(|f: &mut FreeText| f.rect.right = 50.0)),
            ("rect infinite", Box::new(|f: &mut FreeText| f.rect.top = f32::INFINITY)),
            ("negative /RD", Box::new(|f: &mut FreeText| f.inset = [-1.0, 0.0, 0.0, 0.0])),
            ("/RD over half", Box::new(|f: &mut FreeText| f.inset = [60.0, 0.0, 41.0, 0.0])),
            ("Symbol", Box::new(|f: &mut FreeText| f.font = DaFont { font: StandardFont::Symbol, alias: false })),
            ("ZapfDingbats", Box::new(|f: &mut FreeText| f.font = DaFont { font: StandardFont::ZapfDingbats, alias: true })),
            ("border fills the box", Box::new(|f: &mut FreeText| { f.border_colour = vec![0.0]; f.border_width = 30.0; })),
        ];
        for (label, change) in cases {
            let mut freetext = sample();
            change(&mut freetext);
            assert!(freetext_appearance_with(&freetext, &metrics()).is_err(), "{label}");
        }
        let mut missing = sample(); missing.text = "\u{a0}".into();
        let mut gaps = metrics(); gaps.widths[0xa0] = 0;
        assert!(freetext_appearance_with(&missing, &gaps).is_err(), "a character the font has no glyph for");
        let mut many = sample(); many.text = "a ".repeat(300); many.rect.right = 106.5;
        assert!(freetext_appearance_with(&many, &metrics()).is_err(), "more than 256 lines after wrapping");
    }

    #[test]
    fn the_largest_text_stays_under_the_content_cap() {
        let mut freetext = sample();
        freetext.text = format!("{}\n", "\u{2014}".repeat(15)).repeat(256).trim_end().to_owned();
        freetext.text.truncate(freetext.text.char_indices().nth(MAX_FREETEXT_CHARS).map_or(freetext.text.len(), |(at, _)| at));
        freetext.rect.top = 10_000.0;
        let (appearance, _) = draw(&freetext);
        assert!(appearance.content.len() < MAX_FREETEXT_APPEARANCE_BYTES / 4, "{}", appearance.content.len());
    }

    #[test]
    fn winansi_maps_latin_1_and_the_27_specials_and_nothing_else() {
        assert_eq!(winansi('A'), Some(0x41));
        assert_eq!(winansi('\u{e9}'), Some(0xe9));
        assert_eq!(winansi('\u{a0}'), Some(0xa0));
        assert_eq!(winansi('\u{20ac}'), Some(0x80));
        assert_eq!(winansi('\u{2019}'), Some(0x92));
        assert_eq!(winansi('\u{178}'), Some(0x9f));
        let specials = (0x80u32..=0x10ffff).filter_map(char::from_u32).filter(|character| winansi(*character).is_some_and(|code| (0x80..0xa0).contains(&code))).count();
        assert_eq!(specials, 27);
        for character in ['\u{0}', '\t', '\u{7f}', '\u{85}', '\u{100}', '\u{3b1}', '\u{fffd}'] { assert_eq!(winansi(character), None, "{character:?}"); }
    }

    #[test]
    fn hex_strings_are_upper_case_and_bracketed() {
        assert_eq!(hex_string(b"(a)\\\x00\xff"), "<2861295C00FF>");
        assert_eq!(hex_string(b""), "<>");
        assert_eq!(hex_string(b"(a)"), "<286129>");
    }

    #[test]
    fn the_compiled_in_metrics_draw_the_12_latin_fonts_and_refuse_the_other_two() {
        for font in StandardFont::ALL {
            let mut freetext = sample(); freetext.font = DaFont { font, alias: false };
            match freetext_appearance(&freetext) {
                Ok(appearance) => { assert!(font.is_latin()); assert!(!appearance.overflow, "{}", font.name()); }
                Err(error) => { assert!(!font.is_latin()); assert!(error.contains("Symbol"), "{error}"); }
            }
        }
    }

    /// The `Td` operands and the hex string of each drawn line, with the moves summed to absolute positions.
    fn drawn_lines(content: &str) -> Vec<(f32, f32, String)> {
        let (mut x, mut y, mut lines) = (0.0f32, 0.0f32, Vec::new());
        for line in content.lines() {
            if let Some(operands) = line.strip_suffix(" Td") {
                let (dx, dy) = operands.split_once(' ').unwrap();
                (x, y) = (x + dx.parse::<f32>().unwrap(), y + dy.parse::<f32>().unwrap());
            } else if let Some(string) = line.strip_suffix(" Tj") {
                let bytes = (1..string.len() - 1).step_by(2).map(|at| u8::from_str_radix(&string[at..at + 2], 16).unwrap()).collect::<Vec<_>>();
                lines.push((x, y, bytes.iter().map(|byte| char::from(*byte)).collect()));
            }
        }
        lines
    }

    fn real(freetext: &FreeText) -> (bool, Vec<(f32, f32, String)>) {
        let appearance = freetext_appearance(freetext).unwrap();
        (appearance.overflow, drawn_lines(std::str::from_utf8(&appearance.content).unwrap()))
    }

    fn near(actual: f32, expected: f32) { assert!((actual - expected).abs() < 0.01, "{actual} is not {expected}"); }

    /// Hand-worked from the AFM widths: Helvetica W 944, i 222, space 278; Times-Roman W 944, i 278, space 250;
    /// Courier 600 throughout.
    #[test]
    fn real_widths_decide_where_lines_break_and_where_they_start() {
        // Text area 50 points at 10 pt: "iiiiiiiiii iiiiiiiiii" is 22.2 + 2.78 + 22.2 = 47.18 in Helvetica (one line),
        // 27.8 + 2.5 + 27.8 = 58.1 in Times and 126 in Courier.
        let mut freetext = sample();
        freetext.rect.right = 154.0;
        freetext.text = "iiiiiiiiii iiiiiiiiii".into();
        for (font, lines) in [(StandardFont::Helvetica, vec!["iiiiiiiiii iiiiiiiiii"]), (StandardFont::TimesRoman, vec!["iiiiiiiiii", "iiiiiiiiii"]), (StandardFont::Courier, vec!["iiiiiiii", "ii", "iiiiiiii", "ii"])] {
            freetext.font = DaFont { font, alias: false };
            assert_eq!(real(&freetext).1.into_iter().map(|line| line.2).collect::<Vec<_>>(), lines, "{}", font.name());
        }
        freetext.font = DaFont { font: StandardFont::Helvetica, alias: false };
        freetext.text = "WWW".into();
        for (align, x) in [(Align::Left, 102.0), (Align::Centre, 102.0 + (50.0 - 28.32) / 2.0), (Align::Right, 152.0 - 28.32)] {
            freetext.align = align;
            let (overflow, lines) = real(&freetext);
            assert!(!overflow);
            near(lines[0].0, x);
            near(lines[0].1, 558.0 - 7.18);
        }
    }

    #[test]
    fn a_letter_that_leans_or_rises_past_the_clip_moves_its_line_and_does_not_count_as_overflow() {
        let mut freetext = sample();
        (freetext.font, freetext.size) = (DaFont { font: StandardFont::TimesItalic, alias: false }, 20.0);
        // Times-Italic f reaches 147 units left of its origin and 424 right of it (advance 278).
        for (align, x) in [(Align::Left, 100.0 + 2.94), (Align::Right, 300.0 - 8.48)] {
            (freetext.text, freetext.align) = ("f".into(), align);
            let (overflow, lines) = real(&freetext);
            near(lines[0].0, x);
            assert!(!overflow, "{align:?}");
        }
        // Helvetica Eacute is 929 units tall against an ascender of 718: at 20 pt the baseline drops to 560 - 18.58.
        (freetext.font, freetext.align) = (DaFont { font: StandardFont::Helvetica, alias: false }, Align::Left);
        for (text, y) in [("E", 558.0 - 14.36), ("\u{c9}", 560.0 - 18.58), ("E\n\u{c9}", 558.0 - 14.36)] {
            freetext.text = text.into();
            let (overflow, lines) = real(&freetext);
            near(lines[0].1, y);
            assert!(!overflow, "{text:?}");
        }
    }

    #[test]
    fn overflow_is_reported_exactly_when_the_clip_cuts_ink_and_never_changes_the_text_or_size() {
        let mut freetext = sample();
        // One 20-point Helvetica line in a box H points tall: the baseline is 16.36 below the top; g reaches 4.4 lower
        // (its box ends at -220) and E ends on the baseline.
        freetext.size = 20.0;
        for (text, height, cut) in [("E", 16.5, false), ("E", 16.2, true), ("g", 20.9, false), ("g", 20.6, true), ("E\n\n\n", 16.5, false), ("E\n\nE", 60.0, true)] {
            freetext.text = text.into();
            freetext.rect.bottom = freetext.rect.top - height;
            let appearance = freetext_appearance(&freetext).unwrap();
            assert_eq!(appearance.overflow, cut, "{text:?} in {height}");
            let content = String::from_utf8(appearance.content).unwrap();
            assert!(content.contains("/F1 20.000000 Tf"), "the text is never shrunk");
            assert_eq!(drawn_lines(&content).len(), text.split('\n').filter(|line| !line.is_empty()).count(), "every line is still written");
            assert_eq!(appearance.form.get(b"BBox").unwrap().as_array().unwrap()[1].as_float().unwrap(), freetext.rect.bottom, "the box is never resized");
        }
        // The euro sign has no box in the AFM files; it counts as a little more than its advance by the ascender.
        (freetext.text, freetext.rect.bottom) = ("\u{20ac}".into(), 550.0);
        assert!(real(&freetext).0, "a 14-point euro in a 10-point box");
        // The baseline is 16.36 below the top, and the allowance reaches 1 point lower.
        for (height, cut) in [(17.5, false), (17.2, true)] {
            freetext.rect.bottom = freetext.rect.top - height;
            assert_eq!(real(&freetext).0, cut, "a euro in {height}");
        }
        (freetext.text, freetext.rect.bottom) = ("\u{a0} ".into(), 550.0);
        assert!(!real(&freetext).0, "spaces draw nothing");
    }

    #[test]
    fn da_parses_exact_names_and_aliases_with_an_optional_colour_in_either_order() {
        let parsed = parse_default_appearance(b"0 g /Helv 12 Tf").unwrap();
        assert_eq!(parsed, DefaultAppearance { font: DaFont { font: StandardFont::Helvetica, alias: true }, size: 12.0, colour: vec![0.0] });
        let parsed = parse_default_appearance(b"/Times-Bold 9.5 Tf 1 0 .5 rg").unwrap();
        assert_eq!(parsed, DefaultAppearance { font: DaFont { font: StandardFont::TimesBold, alias: false }, size: 9.5, colour: vec![1.0, 0.0, 0.5] });
        assert_eq!(parse_default_appearance(b"\r\n/Cour\t0 Tf ").unwrap().colour, Vec::<f32>::new(), "no colour; size 0 parses (and later fails the edit limits)");
        for font in StandardFont::ALL {
            assert_eq!(parse_default_appearance(format!("/{} 10 Tf", font.name()).as_bytes()).unwrap().font, DaFont { font, alias: false });
            assert_eq!(parse_default_appearance(format!("/{} 10 Tf", font.alias()).as_bytes()).unwrap().font, DaFont { font, alias: true });
        }
    }

    #[test]
    fn da_refuses_anything_outside_the_strict_grammar() {
        for da in [
            "", "0 g", "/helv 12 Tf", "/HELV 12 Tf", "/Helvetica-bold 12 Tf", "/Arial 12 Tf", "/He#6Cv 12 Tf", "/Helv 1e2 Tf", "/Helv 12 Tf /Helv 12 Tf",
            "0 g 0 g /Helv 12 Tf", "0 0 0 1 k /Helv 12 Tf", "0 G /Helv 12 Tf", "/Helv 12 Tf 2 g", "/Helv 12 Tf -0.1 g", "/Helv 12 Tf 0 0 rg",
            "/Helv Tf", "12 /Helv Tf", "/Helv 12 Tf 0", "/Helv 12 Tf 3 Tr", "/Helv 12 Tf BT", "(x) Tj /Helv 12 Tf", "/Helv 12 Tf 0 g\u{0}",
            "/Helv 12.0.0 Tf", "/Helv . Tf", "/Helv +- Tf", "/Helv 12 Tf \u{e9}",
        ] {
            assert!(parse_default_appearance(da.as_bytes()).is_err(), "{da:?}");
        }
        assert!(parse_default_appearance(format!("/Helv 12 Tf{}", " ".repeat(MAX_DA_BYTES)).as_bytes()).is_err(), "over 256 bytes");
    }

    #[test]
    fn da_refuses_every_byte_outside_printable_ascii_and_pdf_whitespace() {
        let valid = b"/Helv 12 Tf 0 0 1 rg";
        assert!(parse_default_appearance(valid).is_ok());
        let separators = [b' ', b'\t', b'\r', b'\n', 0x0c];
        for byte in (0u8..=0xff).filter(|byte| !(0x21..=0x7e).contains(byte) && !separators.contains(byte)) {
            for at in [0, 1, 5, 6, 8, 9, 11, valid.len()] {
                let mut da = valid.to_vec();
                da.insert(at, byte);
                assert!(parse_default_appearance(&da).is_err(), "byte {byte:#04x} at {at}");
            }
            assert!(parse_default_appearance(&[b"/Helv 12 Tf ".as_slice(), &[byte]].concat()).is_err(), "byte {byte:#04x} as its own token");
        }
        assert!(parse_default_appearance(&[b"/Helv".as_slice(), &[0xa0], b"12 Tf"].concat()).is_err(), "a no-break space is not a separator");
    }

    #[test]
    fn da_is_rebuilt_from_typed_values_and_reads_back_the_same() {
        let appearance = DefaultAppearance { font: DaFont { font: StandardFont::CourierBoldOblique, alias: true }, size: 11.5, colour: vec![0.25, 0.5, 1.0] };
        let text = default_appearance_string(&appearance).unwrap();
        assert_eq!(text, "/CoBO 11.5 Tf 0.250000 0.500000 1.000000 rg");
        assert_eq!(parse_default_appearance(text.as_bytes()).unwrap(), appearance);
        assert!(default_appearance_string(&DefaultAppearance { size: 0.0, ..appearance.clone() }).is_err());
        assert!(default_appearance_string(&DefaultAppearance { colour: vec![0.0, 0.0, 0.0, 1.0], ..appearance }).is_err());
    }
}
