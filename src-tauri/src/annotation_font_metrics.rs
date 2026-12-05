//! Advance widths for the standard 14 fonts, for laying out FreeText (SM3 P2-8). The tables are compiled-in
//! constants with no runtime font loading (SM7 P2-8 ruling). They are not in the repository yet: the licence
//! question on Adobe's core-14 AFM data is with SM6. Until SM6 clears it, `standard_metrics` returns `None` and the
//! FreeText generator refuses with a plain message. When the tables land, only this file changes: one
//! `FontMetrics` constant per Latin font, returned by `standard_metrics`.
#![allow(dead_code, reason = "groundwork: used by the FreeText generator, wired in a later P2-8 slice")]
use crate::annotation_freetext::StandardFont;

/// Width and vertical metrics of one font under WinAnsiEncoding, in 1/1000 of the font size. `widths[code]` is the
/// advance of the glyph at WinAnsi code `code`; 0 means the font has no glyph there, and the generator refuses that
/// character.
#[derive(Debug)]
pub struct FontMetrics {
    pub widths: [u16; 256],
    pub ascender: i16,
    pub descender: i16,
}

/// The metrics of a standard font, or `None` while the tables wait for SM6's licence answer.
pub fn standard_metrics(font: StandardFont) -> Option<&'static FontMetrics> {
    let _ = font;
    None
}
