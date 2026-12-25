//! Metrics of the 12 Latin standard fonts under WinAnsiEncoding, for laying out FreeText (SM3 P2-8). The tables are
//! compiled-in constants with no runtime font loading (SM7 P2-8 ruling), generated from Adobe's Core 14 AFM files by
//! `scripts/standard-font-metrics.mjs`, which pins the source files by SHA-256. Symbol and ZapfDingbats have none:
//! they do not use WinAnsi, and the FreeText generator refuses them.
#![allow(dead_code, reason = "groundwork: used by the FreeText generator, wired in a later P2-8 slice")]
use crate::annotation_freetext::StandardFont;

#[path = "annotation_font_tables.rs"]
mod tables;

/// Metrics of one font, in 1/1000 of the font size. `widths[code]` is the advance of the glyph at WinAnsi code
/// `code`; 0 means the font has no glyph there, and the generator refuses that character. `boxes[code]` is the
/// glyph's box from its origin (left, bottom, right, top), which can pass the advance; all zeros for a space, and
/// for the euro sign, whose box Adobe's files leave empty. `ascender` places the first baseline.
#[derive(Debug)]
pub struct FontMetrics {
    pub widths: [u16; 256],
    pub boxes: [[i16; 4]; 256],
    pub ascender: i16,
}

/// The metrics of a standard font, or `None` for Symbol and ZapfDingbats.
pub fn standard_metrics(font: StandardFont) -> Option<&'static FontMetrics> {
    Some(match font {
        StandardFont::Helvetica => &tables::HELVETICA, StandardFont::HelveticaBold => &tables::HELVETICA_BOLD,
        StandardFont::HelveticaOblique => &tables::HELVETICA_OBLIQUE, StandardFont::HelveticaBoldOblique => &tables::HELVETICA_BOLDOBLIQUE,
        StandardFont::TimesRoman => &tables::TIMES_ROMAN, StandardFont::TimesBold => &tables::TIMES_BOLD,
        StandardFont::TimesItalic => &tables::TIMES_ITALIC, StandardFont::TimesBoldItalic => &tables::TIMES_BOLDITALIC,
        StandardFont::Courier => &tables::COURIER, StandardFont::CourierBold => &tables::COURIER_BOLD,
        StandardFont::CourierOblique => &tables::COURIER_OBLIQUE, StandardFont::CourierBoldOblique => &tables::COURIER_BOLDOBLIQUE,
        StandardFont::Symbol | StandardFont::ZapfDingbats => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_latin_font_has_a_width_at_exactly_the_assigned_winansi_codes() {
        let assigned = (0x20u32..=0x2122).filter_map(char::from_u32).filter_map(crate::annotation_freetext::winansi).map(usize::from).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(assigned.len(), 95 + 27 + 96);
        for font in StandardFont::ALL {
            let Some(metrics) = standard_metrics(font) else { assert!(!font.is_latin()); continue };
            assert!(font.is_latin());
            for code in 0..256 {
                assert_eq!(metrics.widths[code] > 0, assigned.contains(&code), "{} {code:#04x}", font.name());
                let empty = metrics.boxes[code] == [0; 4];
                assert_eq!(empty, !assigned.contains(&code) || matches!(code, 0x20 | 0x80 | 0xa0), "{} {code:#04x}: only spaces and the euro have no box", font.name());
            }
        }
    }

    /// Each font returns its own table: these values, read from the AFM files, tell the 12 apart.
    #[test]
    fn each_font_returns_its_own_table() {
        for (font, a, a_box, ascender) in [
            (StandardFont::Helvetica, 667, [14, 0, 654, 718], 718),
            (StandardFont::Courier, 600, [3, 0, 597, 562], 629),
            (StandardFont::TimesItalic, 611, [-51, 0, 564, 668], 683),
        ] {
            let metrics = standard_metrics(font).unwrap();
            assert_eq!((metrics.widths[usize::from(b'A')], metrics.boxes[usize::from(b'A')], metrics.ascender), (a, a_box, ascender), "{}", font.name());
        }
        let tables = StandardFont::ALL.into_iter().filter_map(standard_metrics).map(|metrics| metrics.boxes).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(tables.len(), 12, "no two fonts share a table");
    }
}
