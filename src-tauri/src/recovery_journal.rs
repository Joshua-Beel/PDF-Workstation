use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::marker::PhantomData;

pub(crate) const MAGIC: &[u8; 8] = b"SMACREC\0";
/// The newest record version this build reads. A record is written at the lowest version that can hold its
/// content (`record_version`): 2 for plain page edits and numbered notes, 3 when an annotation carries dates or a
/// UUID ID or a page names deleted annotations, 4 when a page holds an app drawing, an app shape or a patch to another app's object, 5 when a page
/// holds an app text box or a patch to another app's text box (SM7 W14 to W16), `MARKS_VERSION` when the record holds marks placed on
/// pages, `OVERLAY_VERSION` when it holds edited bookmarks or page labels. A higher version may hold everything a lower one can. Versions follow merge order with no gap.
const VERSION: u16 = OVERLAY_VERSION;
/// The version for marks and signatures (SM7 A-17). The number is fixed when this reaches master.
pub const MARKS_VERSION: u16 = 6;
/// The newest record version this build reads; a record stamped higher was written by a newer build. It is
/// raised only together with code that restores everything such a record holds (SM7 B2).
pub const NEWEST_VERSION: u16 = VERSION;
/// The fixed header every version shares: magic, version, generation, revision, page, page count, source, length.
pub const HEADER_BYTES: usize = 78;
const DIGEST_BYTES: usize = 32;
#[path = "recovery_marks.rs"]
#[allow(dead_code)]
mod marks;
#[allow(unused_imports)]
pub use marks::*;
#[path = "recovery_overlays.rs"]
#[allow(dead_code)]
mod overlays;
#[allow(unused_imports)]
pub use overlays::*;

const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
const MAX_PAGES: usize = 65_536;
pub const MAX_TEXT_BYTES: usize = 8 * 1024;
pub const MAX_TOTAL_TEXT_BYTES: usize = 1024 * 1024;
/// The most characters in one text box, and the most text redrawn from other apps' text boxes in one record (SM7 W7, W17).
pub const MAX_BOX_CHARS: usize = 4_096;
pub const MAX_REDRAWN_TEXT_BYTES: usize = 1024 * 1024;
pub const MIN_TEXT_SIZE: f32 = 4.0;
pub const MAX_TEXT_SIZE: f32 = 144.0;
const MAX_QUADS: usize = 256;
const MAX_TOTAL_QUADS: usize = 4_096;

/// The journal's share of the editing budget (SM7 J1). These restate the model's limits, because this file is
/// also compiled alone by `tests/recovery_journal.rs`; `recovery_commands` tests assert they equal the model's.
/// App objects: notes, highlights, drawings, shapes and text boxes together.
pub const MAX_APP_OBJECTS: usize = 1_000;
pub const MAX_DRAWING_STROKES: usize = 1_024;
pub const MAX_DRAWING_POINTS: usize = 131_072;
pub const MAX_SHAPE_VERTICES: usize = 4_096;
/// Drawing points plus shape vertices in one record: 2 M points is about 21.3 MiB of base64, inside the 32 MiB frame.
pub const MAX_RECORD_POINTS: usize = 2_097_152;
/// Patches to other apps' objects, text box patches included.
pub const MAX_PATCHES: usize = 4_096;
pub const MAX_DASH_ENTRIES: usize = 8;
pub const MAX_DASH_VALUE: f32 = 1_000.0;
pub const MAX_COORDINATE: f32 = 1.0e7;
/// A net move can carry a point from -1e7 to 1e7.
pub const MAX_MOVE: f32 = 2.0e7;
pub const MAX_WIDTH: f32 = 100.0;
pub const MIN_DRAWING_WIDTH: f32 = 0.1;
const MAX_COLOUR_COMPONENTS: usize = 4;
const MAX_TEXT_COLOUR_COMPONENTS: usize = 3;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SourceIdentity { pub bytes: u64, pub sha256: [u8; 32] }

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRect { pub left: f32, pub bottom: f32, pub right: f32, pub top: f32 }

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAnnotationKind { Note, AreaHighlight, TextHighlight }

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryAnnotation {
    pub id: String,
    pub kind: RecoveryAnnotationKind,
    pub rect: RecoveryRect,
    pub contents: String,
    #[serde(deserialize_with = "quads_seq")]
    pub quads: Vec<RecoveryRect>,
    /// `/CreationDate` and `/M` of the app's annotation (SM3 P2-4), in the app's PDF date form. Absent in
    /// version 1 and 2 records and for notes that never had them; omitted when absent, so those records
    /// stay byte-identical (the canonical-encoding check).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
}

/// Points as one base64 string (standard alphabet, canonical padding) of consecutive little-endian f32 pairs, so
/// they round-trip bit for bit. `MIN` and `MAX` bound how many points the field may hold; a longer string is
/// refused before it is decoded, and a shorter one while it is parsed (SM7 J3, J4). A stroke needs at least one
/// point, so an empty stroke costs no memory before `validate` runs (SM7 P2-1 on `38ad467`: 3 bytes of JSON
/// became a 24-byte list entry). Shape points may be empty (rectangles and ovals have none).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointBlob<const MIN: usize, const MAX: usize>(pub Vec<(f32, f32)>);
pub type StrokePoints = PointBlob<1, MAX_DRAWING_POINTS>;
pub type ShapePoints = PointBlob<0, MAX_SHAPE_VERTICES>;

impl<const MIN: usize, const MAX: usize> Serialize for PointBlob<MIN, MAX> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut bytes = Vec::with_capacity(self.0.len().saturating_mul(8));
        for &(x, y) in &self.0 { bytes.extend_from_slice(&x.to_le_bytes()); bytes.extend_from_slice(&y.to_le_bytes()); }
        serializer.serialize_str(&STANDARD.encode(bytes))
    }
}

/// The longest base64 text for `points` points: 8 bytes a point, 4 characters per 3 bytes, padded.
fn blob_text_limit(points: usize) -> Option<usize> { points.checked_mul(8)?.checked_add(2).map(|bytes| bytes / 3)?.checked_mul(4) }

fn finite_coordinate(value: f32) -> bool { value.is_finite() && value.abs() <= MAX_COORDINATE }

fn decode_points(text: &str, min: usize, max: usize) -> Result<Vec<(f32, f32)>, &'static str> {
    if text.len() > blob_text_limit(max).ok_or("point limit overflows")? { return Err("too many points"); }
    if text.len() < blob_text_limit(min).ok_or("point limit overflows")? { return Err("too few points"); }
    let bytes = STANDARD.decode(text).map_err(|_| "points are not canonical base64")?;
    if bytes.len() % 8 != 0 { return Err("points are not whole f32 pairs"); }
    let points = bytes.chunks_exact(8).map(|pair| {
        let x = f32::from_le_bytes([pair[0], pair[1], pair[2], pair[3]]);
        let y = f32::from_le_bytes([pair[4], pair[5], pair[6], pair[7]]);
        (x, y)
    }).collect::<Vec<_>>();
    if points.len() > max || points.len() < min { return Err("wrong number of points"); }
    if points.iter().any(|&(x, y)| !(finite_coordinate(x) && finite_coordinate(y))) { return Err("a point is out of range"); }
    Ok(points)
}

impl<'de, const MIN: usize, const MAX: usize> Deserialize<'de> for PointBlob<MIN, MAX> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BlobVisitor<const MIN: usize, const MAX: usize>;
        impl<const MIN: usize, const MAX: usize> Visitor<'_> for BlobVisitor<MIN, MAX> {
            type Value = PointBlob<MIN, MAX>;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("base64 points") }
            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> { decode_points(text, MIN, MAX).map(PointBlob).map_err(E::custom) }
        }
        deserializer.deserialize_str(BlobVisitor::<MIN, MAX>)
    }
}

/// A list that refuses its `max + 1`th element while it is parsed, so a hostile frame cannot make millions of
/// small values before `validate` runs (SM7 J3).
struct Bounded<T>(Vec<T>);
struct BoundedVisitor<T> { max: usize, marker: PhantomData<T> }
impl<'de, T: Deserialize<'de>> Visitor<'de> for BoundedVisitor<T> {
    type Value = Bounded<T>;
    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { write!(formatter, "a list of at most {} entries", self.max) }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element()? {
            if values.len() >= self.max { return Err(A::Error::custom("list is too long")); }
            values.push(value);
        }
        Ok(Bounded(values))
    }
}
fn bounded<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D, max: usize) -> Result<Vec<T>, D::Error> {
    deserializer.deserialize_seq(BoundedVisitor { max, marker: PhantomData }).map(|list| list.0)
}
/// An optional bounded list: `null` is `None`.
fn bounded_option<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D, max: usize) -> Result<Option<Vec<T>>, D::Error> {
    struct OptionVisitor<T> { max: usize, marker: PhantomData<T> }
    impl<'de, T: Deserialize<'de>> Visitor<'de> for OptionVisitor<T> {
        type Value = Option<Vec<T>>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { write!(formatter, "null or a list of at most {} entries", self.max) }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> { Ok(None) }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> { Ok(None) }
        fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> { bounded(deserializer, self.max).map(Some) }
    }
    deserializer.deserialize_option(OptionVisitor { max, marker: PhantomData })
}
fn pages_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryPage>, D::Error> { bounded(deserializer, MAX_PAGES) }
fn annotations_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryAnnotation>, D::Error> { bounded(deserializer, MAX_APP_OBJECTS) }
fn deleted_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> { bounded(deserializer, MAX_APP_OBJECTS) }
fn quads_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryRect>, D::Error> { bounded(deserializer, MAX_QUADS) }
fn drawings_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryDrawing>, D::Error> { bounded(deserializer, MAX_APP_OBJECTS) }
fn shapes_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryShape>, D::Error> { bounded(deserializer, MAX_APP_OBJECTS) }
fn patches_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryPatch>, D::Error> { bounded(deserializer, MAX_PATCHES) }
fn strokes_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<StrokePoints>, D::Error> { bounded(deserializer, MAX_DRAWING_STROKES) }
fn colour_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<f32>, D::Error> { bounded(deserializer, MAX_COLOUR_COMPONENTS) }
fn colour_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<f32>>, D::Error> { bounded_option(deserializer, MAX_COLOUR_COMPONENTS) }
fn text_boxes_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryTextBox>, D::Error> { bounded(deserializer, MAX_APP_OBJECTS) }
fn text_patches_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryTextPatch>, D::Error> { bounded(deserializer, MAX_PATCHES) }
fn text_colour_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<f32>, D::Error> { bounded(deserializer, MAX_TEXT_COLOUR_COMPONENTS) }
fn text_colour_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<f32>>, D::Error> { bounded_option(deserializer, MAX_TEXT_COLOUR_COMPONENTS) }
/// Text box text, refused past 8 KiB or 4,096 characters before it is copied out of the frame (SM7 W17).
fn box_text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    struct TextVisitor;
    impl Visitor<'_> for TextVisitor {
        type Value = String;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("text of at most 4,096 characters") }
        fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<String, E> { if valid_box_text(text) { Ok(text.to_owned()) } else { Err(E::custom("text is too long or holds a control character")) } }
    }
    deserializer.deserialize_str(TextVisitor)
}
fn box_text_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    struct OptionVisitor;
    impl<'de> Visitor<'de> for OptionVisitor {
        type Value = Option<String>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("null or text of at most 4,096 characters") }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> { Ok(None) }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> { Ok(None) }
        fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> { box_text(deserializer).map(Some) }
    }
    deserializer.deserialize_option(OptionVisitor)
}
fn dash_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Vec<f32>>, D::Error> { bounded_option(deserializer, MAX_DASH_ENTRIES) }

/// An app drawing (Ink, SM3 P2-7b). `/Rect` is not stored: restore derives it from the strokes and width.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryDrawing {
    pub id: String,
    #[serde(deserialize_with = "strokes_seq")]
    pub strokes: Vec<StrokePoints>,
    pub width: f32,
    pub color: [f32; 3],
    pub opacity: f32,
    pub created: String,
    pub modified: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryShapeKind { Square, Circle, Line, Polygon, Polyline }

/// `/LE` names, spelled as in the PDF.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RecoveryLineEnding { None, Square, Circle, Diamond, OpenArrow, ClosedArrow, Butt, ROpenArrow, RClosedArrow, Slash }

/// An app shape (SM3 P2-10 `AppShape`). `inset` is `/RD`, `points` is `/L` or `/Vertices`, `stroke` `/C`,
/// `interior` `/IC`, `dash` `/BS /D` (`None` for solid), `endings` `/LE`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryShape {
    pub id: String,
    pub kind: RecoveryShapeKind,
    pub rect: RecoveryRect,
    pub inset: [f32; 4],
    pub points: ShapePoints,
    #[serde(deserialize_with = "colour_seq")]
    pub stroke: Vec<f32>,
    #[serde(deserialize_with = "colour_seq")]
    pub interior: Vec<f32>,
    pub width: f32,
    pub opacity: f32,
    #[serde(deserialize_with = "dash_option")]
    pub dash: Option<Vec<f32>>,
    pub endings: [RecoveryLineEnding; 2],
    pub created: String,
    pub modified: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryPatchSubtype { Ink, Square, Circle, Line, Polygon, Polyline }

/// The net move and restyle of another app's Ink or shape, keyed by its object id in the source bytes. `before`
/// is the source object's `/Rect` as the strict read normalised it (a fingerprint, compared by f32 bits at
/// restore). Each `Some` style field replaces that value; `interior: Some([])` removes `/IC`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryPatch {
    pub number: u32,
    pub generation: u16,
    pub subtype: RecoveryPatchSubtype,
    pub before: RecoveryRect,
    pub dx: f32,
    pub dy: f32,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "colour_option")]
    pub stroke: Option<Vec<f32>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "colour_option")]
    pub interior: Option<Vec<f32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endings: Option<[RecoveryLineEnding; 2]>,
    pub modified: String,
}

/// The 12 Latin standard fonts a text box can use, spelled as in the PDF.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RecoveryFont {
    Helvetica,
    #[serde(rename = "Helvetica-Bold")] HelveticaBold,
    #[serde(rename = "Helvetica-Oblique")] HelveticaOblique,
    #[serde(rename = "Helvetica-BoldOblique")] HelveticaBoldOblique,
    #[serde(rename = "Times-Roman")] TimesRoman,
    #[serde(rename = "Times-Bold")] TimesBold,
    #[serde(rename = "Times-Italic")] TimesItalic,
    #[serde(rename = "Times-BoldItalic")] TimesBoldItalic,
    Courier,
    #[serde(rename = "Courier-Bold")] CourierBold,
    #[serde(rename = "Courier-Oblique")] CourierOblique,
    #[serde(rename = "Courier-BoldOblique")] CourierBoldOblique,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryAlign { Left, Centre, Right }

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum RecoveryRotation {
    #[serde(rename = "0")] R0,
    #[serde(rename = "90")] R90,
    #[serde(rename = "180")] R180,
    #[serde(rename = "270")] R270,
}

/// An app text box (FreeText, SM3 P2-8). `fill` is `/C`, empty for none; it never has a border (SM7 W11).
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryTextBox {
    pub id: String,
    pub rect: RecoveryRect,
    #[serde(deserialize_with = "box_text")]
    pub text: String,
    pub font: RecoveryFont,
    pub size: f32,
    #[serde(deserialize_with = "text_colour_seq")]
    pub text_colour: Vec<f32>,
    #[serde(deserialize_with = "text_colour_seq")]
    pub fill: Vec<f32>,
    pub opacity: f32,
    pub align: RecoveryAlign,
    pub rotation: RecoveryRotation,
    pub created: String,
    pub modified: String,
}

/// The source text a redraw starts from (SM7 W5): its length in UTF-8 bytes, which W7 counts, and its SHA-256 as 64
/// lowercase hex digits. The text itself is never stored for a box whose text did not change.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoverySourceText { pub bytes: u32, pub sha256: String }

/// The net change to another app's text box, keyed by its object id in the source bytes. `before` is the source
/// `/Rect`, compared by f32 bits at restore. `source_text` is present exactly when a colour or the text changes.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryTextPatch {
    pub number: u32,
    pub generation: u16,
    pub before: RecoveryRect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_text: Option<RecoverySourceText>,
    pub dx: f32,
    pub dy: f32,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "text_colour_option")]
    pub fill: Option<Vec<f32>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "text_colour_option")]
    pub text_colour: Option<Vec<f32>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "box_text_option")]
    pub text: Option<String>,
    pub modified: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryPage {
    pub source: u32,
    pub turns: u8,
    pub crop: Option<RecoveryRect>,
    #[serde(deserialize_with = "annotations_seq")]
    pub annotations: Vec<RecoveryAnnotation>,
    /// The IDs of saved notes, drawings and shapes on this source page that the user deleted, in source order; omitted when
    /// empty. Restore treats any other saved annotation missing from the page as unexplained and refuses, so the
    /// record says what its writer knew (SM7 R8). 0.3.x refuses the version it needs (3 and up).
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "deleted_seq")]
    pub deleted: Vec<String>,
    /// Version 4 lists, omitted when empty so earlier records stay byte-identical.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "drawings_seq")]
    pub drawings: Vec<RecoveryDrawing>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "shapes_seq")]
    pub shapes: Vec<RecoveryShape>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "patches_seq")]
    pub patches: Vec<RecoveryPatch>,
    /// Version 5 lists, omitted when empty so earlier records stay byte-identical (SM7 W16).
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "text_boxes_seq")]
    pub text_boxes: Vec<RecoveryTextBox>,
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "text_patches_seq")]
    pub text_patches: Vec<RecoveryTextPatch>,
}

impl RecoveryPage {
    /// True when the page holds content that needs at least version 5.
    pub fn has_v5_content(&self) -> bool { !self.text_boxes.is_empty() || !self.text_patches.is_empty() }
    /// True when the page holds content that needs at least a version 4 record.
    pub fn has_v4_content(&self) -> bool { !self.drawings.is_empty() || !self.shapes.is_empty() || !self.patches.is_empty() }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryEditState {
    #[serde(deserialize_with = "pages_seq")]
    pub pages: Vec<RecoveryPage>,
    /// The marks and signatures placed on these pages, encrypted; omitted when there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marks: Option<RecoveryMarks>,
    /// The edited bookmarks and page labels (version 7); omitted when they are not edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<RecoveryOutline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<RecoveryLabels>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryRecord {
    pub active: bool,
    pub generation: u64,
    pub revision: u64,
    pub current_page: u32,
    pub source_pages: u32,
    pub source: SourceIdentity,
    pub edit_state: RecoveryEditState,
}

/// The annotation date form `D:YYYYMMDDHHmmSSZ` (SM3), checked as a real calendar date: the day must exist in
/// that month (leap years included), hours 0-23, minutes and seconds 0-59. This is the only implementation;
/// `comments::valid_pdf_date` calls it. It lives here because this file is also compiled alone by
/// `tests/recovery_journal.rs`.
pub fn valid_annotation_date(value: &str) -> bool {
    let Some(digits) = value.strip_prefix("D:").and_then(|rest| rest.strip_suffix('Z')) else { return false };
    if digits.len() != 14 || !digits.bytes().all(|byte| byte.is_ascii_digit()) { return false; }
    let field = |range: std::ops::Range<usize>| digits[range].parse::<u32>().unwrap_or(u32::MAX);
    let (year, month, day) = (field(0..4), field(4..6), field(6..8));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month { 1 | 3 | 5 | 7 | 8 | 10 | 12 => 31, 4 | 6 | 9 | 11 => 30, 2 if leap => 29, 2 => 28, _ => return false };
    (1..=9999).contains(&year) && (1..=days).contains(&day) && field(8..10) <= 23 && field(10..12) <= 59 && field(12..14) <= 59
}

/// The lowest version that can hold `state`: `OVERLAY_VERSION` when it holds edited bookmarks or page labels, whatever
/// else it holds; `MARKS_VERSION` when it holds marks, whatever else it holds, deleted saved items too; 5 when any page
/// holds a text box or a text box patch; 4 when any page holds a drawing, shape or patch; 3 when any
/// annotation carries dates or a UUID ID (0.3.x reads only numbered IDs, SM7 M-1 on 684b33e) or a page names
/// deleted annotations, so 0.3.x refuses the record instead of losing that; 2 otherwise, which
/// is byte-identical to what 0.3.x writes.
fn record_version(state: &RecoveryEditState) -> u16 {
    if state.outline.is_some() || state.labels.is_some() { return OVERLAY_VERSION; }
    if state.marks.is_some() { return MARKS_VERSION; }
    if state.pages.iter().any(RecoveryPage::has_v5_content) { return 5; }
    if state.pages.iter().any(RecoveryPage::has_v4_content) { return 4; }
    if state.pages.iter().any(|page| !page.deleted.is_empty()) { return 3; }
    if state.pages.iter().flat_map(|page| &page.annotations).any(|annotation| annotation.created.is_some() || annotation.modified.is_some() || annotation_uuid(&annotation.id)) { 3 } else { 2 }
}

/// True when 0.3.x could have written `state`: it holds nothing newer than version 2.
pub fn released_content(state: &RecoveryEditState) -> bool { record_version(state) == 2 }

fn positive_rect(rect: RecoveryRect) -> bool {
    [rect.left, rect.bottom, rect.right, rect.top].iter().all(|value| value.is_finite())
        && (rect.right - rect.left).is_finite() && (rect.top - rect.bottom).is_finite()
        && rect.right > rect.left && rect.top > rect.bottom
}

fn bounded_rect(rect: RecoveryRect) -> bool {
    positive_rect(rect) && [rect.left, rect.bottom, rect.right, rect.top].into_iter().all(finite_coordinate)
}

fn valid_crop(rect: RecoveryRect) -> bool {
    positive_rect(rect) && rect.right - rect.left >= 1.0 && rect.top - rect.bottom >= 1.0
}

/// 0 (none), 1 (gray), 3 (RGB) or 4 (CMYK) components, each 0 to 1.
fn valid_colour(colour: &[f32]) -> bool { matches!(colour.len(), 0 | 1 | 3 | 4) && colour.iter().all(|value| (0.0..=1.0).contains(value)) }

/// 0 (none), 1 (gray) or 3 (RGB) components, each 0 to 1: a text box never holds CMYK.
fn valid_text_colour(colour: &[f32]) -> bool { colour.len() <= MAX_TEXT_COLOUR_COMPONENTS && valid_colour(colour) }

/// Text a text box can hold: at most 8 KiB and 4,096 characters, with no control character except the line break.
fn valid_box_text(text: &str) -> bool {
    text.len() <= MAX_TEXT_BYTES && text.chars().count() <= MAX_BOX_CHARS && !text.chars().any(|character| character.is_control() && character != '\n')
}

fn valid_width(width: f32) -> bool { width.is_finite() && (0.0..=MAX_WIDTH).contains(&width) }

/// An annotation ID of the given kind: a random UUID v4 (lowercase, dashed; SM3 P2-4) for any kind, or the
/// numbered form with the kind's prefix (the journal's form of `comments::id_matches_kind`). `annotation_uuid`
/// is the only UUID check; `comments::is_uuid` calls it, since this file is also compiled alone by
/// `tests/recovery_journal.rs`.
fn annotation_number(id: &str, prefix: &str) -> bool {
    annotation_uuid(id) || id.strip_prefix(prefix).and_then(|suffix| suffix.parse::<u64>().ok().map(|value| (suffix, value)))
        .is_some_and(|(suffix, value)| value > 0 && suffix == value.to_string())
}
pub fn annotation_uuid(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36 && bytes.iter().enumerate().all(|(index, byte)| match index { 8 | 13 | 18 | 23 => *byte == b'-', 14 => *byte == b'4', 19 => matches!(byte, b'8' | b'9' | b'a' | b'b'), _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f') })
}

fn union(quads: &[RecoveryRect]) -> Option<RecoveryRect> {
    let mut bounds = *quads.first()?;
    for rect in quads {
        if !positive_rect(*rect) { return None; }
        bounds.left = bounds.left.min(rect.left); bounds.bottom = bounds.bottom.min(rect.bottom);
        bounds.right = bounds.right.max(rect.right); bounds.top = bounds.top.max(rect.top);
    }
    positive_rect(bounds).then_some(bounds)
}

fn add_points(total: &mut usize, count: usize) -> Result<(), String> {
    *total = total.checked_add(count).ok_or("Recovery drawing geometry is invalid.")?;
    if *total > MAX_RECORD_POINTS { return Err("Recovery drawing geometry is invalid.".into()); }
    Ok(())
}

/// An app drawing: a UUID, 1 to 1,024 non-empty strokes of at most 131,072 points together, every point finite
/// and within 1e7, a width of 0.1 to 100, an RGB colour and an opacity above 0 up to 1, and both dates.
fn validate_drawing(drawing: &RecoveryDrawing, points: &mut usize) -> Result<(), String> {
    const INVALID: &str = "Recovery drawing state is invalid.";
    if !annotation_uuid(&drawing.id) || !valid_annotation_date(&drawing.created) || !valid_annotation_date(&drawing.modified) { return Err(INVALID.into()); }
    if drawing.strokes.is_empty() || drawing.strokes.len() > MAX_DRAWING_STROKES { return Err(INVALID.into()); }
    let mut own = 0usize;
    for stroke in &drawing.strokes {
        if stroke.0.is_empty() || stroke.0.iter().any(|&(x, y)| !(finite_coordinate(x) && finite_coordinate(y))) { return Err(INVALID.into()); }
        own = own.checked_add(stroke.0.len()).ok_or(INVALID)?;
        if own > MAX_DRAWING_POINTS { return Err(INVALID.into()); }
    }
    if !(drawing.width.is_finite() && (MIN_DRAWING_WIDTH..=MAX_WIDTH).contains(&drawing.width)) { return Err(INVALID.into()); }
    if !drawing.color.iter().all(|value| (0.0..=1.0).contains(value)) || !(drawing.opacity > 0.0 && drawing.opacity <= 1.0) { return Err(INVALID.into()); }
    add_points(points, own)
}

/// An app shape, structurally (the fit inside `/Rect` and the dash period are checked again by the model's
/// `validate_shape` at restore).
fn validate_app_shape(shape: &RecoveryShape, points: &mut usize) -> Result<(), String> {
    const INVALID: &str = "Recovery shape state is invalid.";
    if !annotation_uuid(&shape.id) || !valid_annotation_date(&shape.created) || !valid_annotation_date(&shape.modified) || !bounded_rect(shape.rect) { return Err(INVALID.into()); }
    let count = shape.points.0.len();
    let boxed = matches!(shape.kind, RecoveryShapeKind::Square | RecoveryShapeKind::Circle);
    let points_ok = match shape.kind {
        RecoveryShapeKind::Square | RecoveryShapeKind::Circle => count == 0,
        RecoveryShapeKind::Line => count == 2,
        RecoveryShapeKind::Polygon => (3..=MAX_SHAPE_VERTICES).contains(&count),
        RecoveryShapeKind::Polyline => (2..=MAX_SHAPE_VERTICES).contains(&count),
    };
    if !points_ok || shape.points.0.iter().any(|&(x, y)| !(finite_coordinate(x) && finite_coordinate(y))) { return Err(INVALID.into()); }
    if boxed { if shape.inset.iter().any(|value| !(value.is_finite() && *value >= 0.0)) { return Err(INVALID.into()); } }
    else if shape.inset != [0.0; 4] { return Err(INVALID.into()); }
    if !valid_colour(&shape.stroke) || !valid_colour(&shape.interior) || !valid_width(shape.width) || !(0.0..=1.0).contains(&shape.opacity) { return Err(INVALID.into()); }
    if let Some(dash) = &shape.dash {
        if dash.is_empty() || dash.len() > MAX_DASH_ENTRIES || dash.iter().any(|value| !(value.is_finite() && (0.0..=MAX_DASH_VALUE).contains(value))) || !dash.iter().any(|value| *value > 0.0) { return Err(INVALID.into()); }
    }
    let ends = matches!(shape.kind, RecoveryShapeKind::Line | RecoveryShapeKind::Polyline);
    if !ends && shape.endings != [RecoveryLineEnding::None; 2] { return Err(INVALID.into()); }
    add_points(points, count)
}

/// A patch to another app's object: a real object id, a bounded fingerprint, a finite net move, style fields only
/// where that subtype has them, a valid date, and some change (an empty patch has one encoding: absence).
fn validate_patch(patch: &RecoveryPatch) -> Result<(), String> {
    const INVALID: &str = "Recovery patch state is invalid.";
    if patch.number == 0 || !bounded_rect(patch.before) || !valid_annotation_date(&patch.modified) { return Err(INVALID.into()); }
    if !(patch.dx.is_finite() && patch.dy.is_finite() && patch.dx.abs() <= MAX_MOVE && patch.dy.abs() <= MAX_MOVE) { return Err(INVALID.into()); }
    if patch.stroke.as_deref().is_some_and(|colour| !valid_colour(colour)) || patch.interior.as_deref().is_some_and(|colour| !valid_colour(colour)) || patch.width.is_some_and(|width| !valid_width(width)) { return Err(INVALID.into()); }
    let ends = matches!(patch.subtype, RecoveryPatchSubtype::Line | RecoveryPatchSubtype::Polyline);
    if patch.subtype == RecoveryPatchSubtype::Ink && patch.interior.is_some() || !ends && patch.endings.is_some() { return Err(INVALID.into()); }
    let styled = patch.stroke.is_some() || patch.interior.is_some() || patch.width.is_some() || patch.endings.is_some();
    if patch.dx == 0.0 && patch.dy == 0.0 && !styled { return Err(INVALID.into()); }
    Ok(())
}

/// An app text box: a UUID, both dates, a bounded rectangle, text that is not blank, a size of 4 to 144, a gray or RGB
/// text colour, an optional gray or RGB fill and an opacity above 0. The model checks the encoding, the lines and the
/// layout again at restore.
fn validate_text_box(text_box: &RecoveryTextBox) -> Result<(), String> {
    let valid = annotation_uuid(&text_box.id) && valid_annotation_date(&text_box.created) && valid_annotation_date(&text_box.modified) && bounded_rect(text_box.rect)
        && valid_box_text(&text_box.text) && !text_box.text.trim().is_empty() && (MIN_TEXT_SIZE..=MAX_TEXT_SIZE).contains(&text_box.size)
        && !text_box.text_colour.is_empty() && valid_text_colour(&text_box.text_colour) && valid_text_colour(&text_box.fill) && text_box.opacity > 0.0 && text_box.opacity <= 1.0;
    if valid { Ok(()) } else { Err("Recovery text box state is invalid.".into()) }
}

/// A patch to another app's text box, as `validate_patch`; the source text is there exactly when the box is redrawn.
/// Returns the redrawn text's length (SM7 W7): the new text, or the source text a colour change redraws.
fn validate_text_patch(patch: &RecoveryTextPatch) -> Result<usize, String> {
    const INVALID: &str = "Recovery text box patch state is invalid.";
    if patch.number == 0 || !bounded_rect(patch.before) || !valid_annotation_date(&patch.modified) { return Err(INVALID.into()); }
    if !(patch.dx.is_finite() && patch.dy.is_finite() && patch.dx.abs() <= MAX_MOVE && patch.dy.abs() <= MAX_MOVE) { return Err(INVALID.into()); }
    if [&patch.fill, &patch.text_colour].into_iter().flatten().any(|colour| !valid_text_colour(colour)) || patch.text.as_deref().is_some_and(|text| !valid_box_text(text)) { return Err(INVALID.into()); }
    let redrawn = patch.fill.is_some() || patch.text_colour.is_some() || patch.text.is_some();
    if redrawn != patch.source_text.is_some() || !redrawn && patch.dx == 0.0 && patch.dy == 0.0 { return Err(INVALID.into()); }
    let Some(source) = &patch.source_text else { return Ok(0) };
    let bytes = usize::try_from(source.bytes).map_err(|_| INVALID)?;
    if bytes > MAX_TEXT_BYTES || source.sha256.len() != 64 || !source.sha256.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')) { return Err(INVALID.into()); }
    Ok(patch.text.as_ref().map_or(bytes, String::len))
}

fn validate(record: &RecoveryRecord) -> Result<(), String> {
    if record.generation == 0 || record.source.bytes == 0 { return Err("Recovery identity is invalid.".into()); }
    let source_pages = usize::try_from(record.source_pages).map_err(|_| "Recovery page count is invalid.")?;
    if !record.active {
        if source_pages == 0 || !record.edit_state.pages.is_empty() || record.edit_state.marks.is_some() || record.edit_state.outline.is_some() || record.edit_state.labels.is_some() || record.current_page != 0 { return Err("Recovery tombstone is invalid.".into()); }
        return Ok(());
    }
    if record.revision == 0 { return Err("Recovery identity is invalid.".into()); }
    if source_pages == 0 || source_pages > MAX_PAGES || record.edit_state.pages.is_empty() || record.edit_state.pages.len() > source_pages || record.current_page as usize >= record.edit_state.pages.len() { return Err("Recovery page count is invalid.".into()); }
    let mut sources = HashSet::new();
    let mut objects = 0usize;
    let mut text_bytes = 0usize;
    let mut geometry_slots = 0usize;
    let mut points = 0usize;
    let mut patches = 0usize;
    let mut redrawn = 0usize;
    let mut ids = HashSet::new();
    let mut deleted = HashSet::new();
    let mut patched = HashSet::new();
    for page in &record.edit_state.pages {
        if page.source as usize >= source_pages || !sources.insert(page.source) || page.turns > 3 || page.crop.is_some_and(|rect| !valid_crop(rect)) { return Err("Recovery page state is invalid.".into()); }
        objects = objects.checked_add(page.annotations.len()).and_then(|value| value.checked_add(page.drawings.len())).and_then(|value| value.checked_add(page.shapes.len())).and_then(|value| value.checked_add(page.text_boxes.len())).ok_or("Recovery annotation count is invalid.")?;
        if objects > MAX_APP_OBJECTS { return Err("Recovery annotation count is invalid.".into()); }
        for annotation in &page.annotations {
            if [&annotation.created, &annotation.modified].into_iter().flatten().any(|date| !valid_annotation_date(date)) { return Err("Recovery annotation state is invalid.".into()); }
            if !ids.insert(annotation.id.as_str()) || !positive_rect(annotation.rect) || annotation.contents.contains('\0') || annotation.contents.len() > MAX_TEXT_BYTES { return Err("Recovery annotation state is invalid.".into()); }
            text_bytes = text_bytes.checked_add(annotation.contents.len()).ok_or("Recovery annotation text is invalid.")?;
            if text_bytes > MAX_TOTAL_TEXT_BYTES { return Err("Recovery annotation text is invalid.".into()); }
            let slots = match annotation.kind {
                RecoveryAnnotationKind::Note if annotation_number(&annotation.id, "pdf-workstation-note-") && annotation.quads.is_empty() && !annotation.contents.trim().is_empty() => 1,
                RecoveryAnnotationKind::AreaHighlight if annotation_number(&annotation.id, "pdf-workstation-highlight-") && annotation.quads.is_empty() && (annotation.contents.is_empty() || !annotation.contents.trim().is_empty()) => 1,
                RecoveryAnnotationKind::TextHighlight if annotation_number(&annotation.id, "pdf-workstation-highlight-") && !annotation.quads.is_empty() && annotation.quads.len() <= MAX_QUADS && (annotation.contents.is_empty() || !annotation.contents.trim().is_empty()) && union(&annotation.quads) == Some(annotation.rect) => annotation.quads.len(),
                _ => return Err("Recovery annotation state is invalid.".into()),
            };
            geometry_slots = geometry_slots.checked_add(slots).ok_or("Recovery annotation geometry is invalid.")?;
            if geometry_slots > MAX_TOTAL_QUADS { return Err("Recovery annotation geometry is invalid.".into()); }
        }
        for id in &page.deleted {
            let known = annotation_number(id, "pdf-workstation-note-") || annotation_number(id, "pdf-workstation-highlight-");
            if !known || !deleted.insert(id.as_str()) || deleted.len() > MAX_APP_OBJECTS { return Err("Recovery deletion state is invalid.".into()); }
        }
        for drawing in &page.drawings {
            if !ids.insert(drawing.id.as_str()) { return Err("Recovery drawing state is invalid.".into()); }
            validate_drawing(drawing, &mut points)?;
        }
        for shape in &page.shapes {
            if !ids.insert(shape.id.as_str()) { return Err("Recovery shape state is invalid.".into()); }
            validate_app_shape(shape, &mut points)?;
        }
        for text_box in &page.text_boxes {
            if !ids.insert(text_box.id.as_str()) { return Err("Recovery text box state is invalid.".into()); }
            validate_text_box(text_box)?;
            text_bytes += text_box.text.len();
            if text_bytes > MAX_TOTAL_TEXT_BYTES { return Err("Recovery annotation text is invalid.".into()); }
        }
        patches = patches.checked_add(page.patches.len()).and_then(|value| value.checked_add(page.text_patches.len())).ok_or("Recovery patch state is invalid.")?;
        if patches > MAX_PATCHES { return Err("Recovery patch state is invalid.".into()); }
        if page.patches.windows(2).any(|pair| (pair[0].number, pair[0].generation) >= (pair[1].number, pair[1].generation)) { return Err("Recovery patch state is invalid.".into()); }
        for patch in &page.patches {
            if !patched.insert((patch.number, patch.generation)) { return Err("Recovery patch state is invalid.".into()); }
            validate_patch(patch)?;
        }
        if page.text_patches.windows(2).any(|pair| (pair[0].number, pair[0].generation) >= (pair[1].number, pair[1].generation)) { return Err("Recovery text box patch state is invalid.".into()); }
        for patch in &page.text_patches {
            // One patch per object across both lists (SM7 W3).
            if !patched.insert((patch.number, patch.generation)) { return Err("Recovery text box patch state is invalid.".into()); }
            redrawn += validate_text_patch(patch)?;
            text_bytes += patch.text.as_ref().map_or(0, String::len);
            if redrawn > MAX_REDRAWN_TEXT_BYTES || text_bytes > MAX_TOTAL_TEXT_BYTES { return Err("Recovery annotation text is invalid.".into()); }
        }
    }
    if let Some(marks) = &record.edit_state.marks { marks.validate_within(&record.edit_state.pages, &mut ids)?; }
    if deleted.iter().any(|id| ids.contains(id)) { return Err("Recovery deletion state is invalid.".into()); }
    if let Some(outline) = &record.edit_state.outline { outline.validate(source_pages)?; }
    if let Some(labels) = &record.edit_state.labels { labels.validate(&record.edit_state.pages, source_pages)?; }
    Ok(())
}

pub fn encode_recovery(record: &RecoveryRecord) -> Result<Vec<u8>, String> {
    validate(record)?;
    let payload = serde_json::to_vec(&record.edit_state).map_err(|_| "Recovery state could not be encoded.")?;
    let total = HEADER_BYTES.checked_add(payload.len()).and_then(|value| value.checked_add(DIGEST_BYTES)).ok_or("Recovery record is too large.")?;
    if total > MAX_FRAME_BYTES || payload.len() > u32::MAX as usize { return Err("Recovery record is too large.".into()); }
    let mut output = Vec::with_capacity(total);
    output.extend_from_slice(MAGIC);
    output.extend_from_slice(&record_version(&record.edit_state).to_le_bytes());
    output.extend_from_slice(&record.generation.to_le_bytes());
    output.extend_from_slice(&record.revision.to_le_bytes());
    output.extend_from_slice(&record.current_page.to_le_bytes());
    output.extend_from_slice(&record.source_pages.to_le_bytes());
    output.extend_from_slice(&record.source.bytes.to_le_bytes());
    output.extend_from_slice(&record.source.sha256);
    output.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    output.extend_from_slice(&payload);
    output.extend_from_slice(&Sha256::digest(&output));
    Ok(output)
}

/// An `io::Write` that accepts only bytes equal to the next bytes of `expected`, so a re-encoding can be compared
/// with the payload without being stored.
struct CanonicalWriter<'a> { expected: &'a [u8], matched: usize }
impl std::io::Write for CanonicalWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let end = self.matched.checked_add(bytes.len()).filter(|end| *end <= self.expected.len());
        match end {
            Some(end) if &self.expected[self.matched..end] == bytes => { self.matched = end; Ok(bytes.len()) }
            _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not canonical")),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

/// The version stamped in a record's first bytes, or `None` when they do not start with the record magic. Reads
/// only the first 10 bytes, so a caller can classify an unreadable record from its header alone (SM7 J10).
pub fn header_version(prefix: &[u8]) -> Option<u16> {
    (prefix.len() >= 10 && &prefix[..8] == MAGIC).then(|| u16::from_le_bytes([prefix[8], prefix[9]]))
}

/// The source identity a record's header names, or `None` when the header is cut short or has no record magic. It is
/// only a claim until `decode_recovery` accepts the whole record for it.
pub(crate) fn header_source(prefix: &[u8]) -> Option<SourceIdentity> {
    if prefix.len() < HEADER_BYTES || &prefix[..8] != MAGIC { return None; }
    Some(SourceIdentity { bytes: u64::from_le_bytes(prefix[34..42].try_into().ok()?), sha256: prefix[42..74].try_into().ok()? })
}

fn take<const N: usize>(bytes: &[u8], offset: &mut usize) -> Result<[u8; N], String> {
    let end = offset.checked_add(N).ok_or("Recovery record is truncated.")?;
    let value: [u8; N] = bytes.get(*offset..end).ok_or("Recovery record is truncated.")?.try_into().map_err(|_| "Recovery record is truncated.")?;
    *offset = end;
    Ok(value)
}

pub fn decode_recovery(bytes: &[u8], expected_source: SourceIdentity, prior_generation: Option<u64>, minimum_revision: u64) -> Result<RecoveryRecord, String> {
    decode_up_to(VERSION, bytes, expected_source, prior_generation, minimum_revision)
}

/// Tests only: reads versions up to `newest`, so an earlier build's limit can be stood in for.
#[cfg(test)]
#[allow(dead_code)]
pub fn decode_format(bytes: &[u8], expected_source: SourceIdentity, newest: u16) -> Result<RecoveryRecord, String> {
    decode_up_to(newest, bytes, expected_source, None, 0)
}

fn decode_up_to(newest: u16, bytes: &[u8], expected_source: SourceIdentity, prior_generation: Option<u64>, minimum_revision: u64) -> Result<RecoveryRecord, String> {
    if bytes.len() < HEADER_BYTES + DIGEST_BYTES || bytes.len() > MAX_FRAME_BYTES { return Err("Recovery record length is invalid.".into()); }
    let mut offset = 0usize;
    if &take::<8>(bytes, &mut offset)? != MAGIC { return Err("Recovery record header is invalid.".into()); }
    let version = u16::from_le_bytes(take(bytes, &mut offset)?);
    if !(1..=newest).contains(&version) { return Err("Recovery record version is unsupported.".into()); }
    let generation = u64::from_le_bytes(take(bytes, &mut offset)?);
    let revision = u64::from_le_bytes(take(bytes, &mut offset)?);
    let current_page = u32::from_le_bytes(take(bytes, &mut offset)?);
    let source_pages = u32::from_le_bytes(take(bytes, &mut offset)?);
    let source = SourceIdentity { bytes: u64::from_le_bytes(take(bytes, &mut offset)?), sha256: take(bytes, &mut offset)? };
    let payload_bytes = u32::from_le_bytes(take(bytes, &mut offset)?) as usize;
    let expected = HEADER_BYTES.checked_add(payload_bytes).and_then(|value| value.checked_add(DIGEST_BYTES)).ok_or("Recovery record length is invalid.")?;
    if expected != bytes.len() { return Err("Recovery record length is invalid.".into()); }
    let payload_end = HEADER_BYTES + payload_bytes;
    if Sha256::digest(&bytes[..payload_end]).as_slice() != &bytes[payload_end..] { return Err("Recovery record integrity check failed.".into()); }
    if source != expected_source { return Err("Recovery source identity does not match.".into()); }
    if prior_generation.is_some_and(|prior| generation <= prior) { return Err("Recovery generation is stale or duplicated.".into()); }
    if revision < minimum_revision { return Err("Recovery revision is stale.".into()); }
    let payload = &bytes[HEADER_BYTES..payload_end];
    let mut edit_state: RecoveryEditState = serde_json::from_slice(payload).map_err(|_| "Recovery state is malformed.")?;
    // The canonical check, streamed: the re-encoding is compared with the payload as it is written, so it needs no
    // second copy of the payload in memory (SM7 J3, P2-1 on 38ad467).
    let mut canonical = CanonicalWriter { expected: payload, matched: 0 };
    if serde_json::to_writer(&mut canonical, &edit_state).is_err() || canonical.matched != payload.len() { return Err("Recovery state is not canonical.".into()); }
    // Each version holds exactly the content `record_version` gives it; version 1 is read as 2.
    if version.max(2) != record_version(&edit_state) { return Err("Recovery record version does not match its contents.".into()); }
    if let Some(marks) = &mut edit_state.marks { marks.open(source)?; }
    let active = if version == 1 { true } else { !edit_state.pages.is_empty() };
    let record = RecoveryRecord { active, generation, revision, current_page, source_pages, source, edit_state };
    validate(&record)?;
    Ok(record)
}
