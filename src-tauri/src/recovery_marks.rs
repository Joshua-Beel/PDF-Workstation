//! Marks and signatures placed on pages (`fill_items.rs`), as a recovery record holds them: one block, encrypted for
//! the Windows user, for the whole record. Outside the block a record says only that it has one.
//!
//! Windows encrypts the same data differently each time. The block is therefore kept as it was read, so a record
//! still encodes to its own bytes, and two records are compared by what their blocks hold (SM7 rule 6).
//!
//! The plain form is a 4-byte length, that many bytes of JSON (`Index`), the points of every drawn signature and the
//! data of every picture. A signature placed several times is stored once.
//!
//! This keeps a copied recovery folder, or another user of the computer, from showing a signature. It does not stop
//! other programs that run as the same user.

use super::{annotation_uuid, bounded, bounded_rect, RecoveryPage, RecoveryRect, SourceIdentity};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{de::Visitor, Deserialize, Deserializer, Serialize, Serializer};
use std::collections::HashSet;
use windows::Win32::{
    Foundation::{LocalFree, HLOCAL},
    Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
};

/// The model's limits, restated because `recovery_journal.rs` is also compiled alone. `fill_journal` tests assert that
/// they are equal.
pub const MAX_MARKS: usize = 1_000;
pub const MAX_MARK_TEXT: usize = 1_000;
pub const MARK_TEXT_SIZE: (f32, f32) = (2.0, 300.0);
pub const MARK_LINE_WIDTH: (f32, f32) = (0.1, 24.0);
pub const MAX_MARK_COORDINATE: f32 = 1.0e6;
pub const MAX_SIGNATURE_STROKES: usize = 128;
pub const MAX_SIGNATURE_POINTS: usize = 8_192;
pub const MAX_RECORD_SIGNATURE_POINTS: usize = 131_072;
pub const MAX_PICTURE_SIDE: u32 = 2_000;
pub const MAX_PICTURE_PIXELS: u64 = 1_000_000;
pub const MAX_PICTURE_BYTES: usize = 1024 * 1024;
pub const MAX_RECORD_PICTURE_BYTES: usize = 4 * 1024 * 1024;

/// More than any plan within those limits needs, and what Windows adds when it encrypts.
const MAX_PLAIN: usize = 12 * 1024 * 1024;
const MAX_SEALED: usize = MAX_PLAIN + 4_096;
const PURPOSE: &[u8] = b"PDF Workstation recovery marks\0";

const INVALID: &str = "Recovery mark state is invalid.";
const TOO_LARGE: &str = "Recovery record is too large.";
/// The error when Windows does not decrypt the block; it is also the notice the user sees. Draft wording, for Joshua
/// to confirm.
pub const PROTECTED_RECORD_NOTICE: &str = "This PDF's crash-recovery data includes marks or signatures that Windows could not unlock, so it's open for viewing only. They can be unlocked only in the Windows account that made them. To keep editing here instead, choose Set aside: the data is moved to the quarantine folder, not deleted.";

/// The encrypted block. `content` is `None` only between parsing and `open`.
#[derive(Clone)]
pub struct RecoveryMarks { sealed: String, content: Option<MarkContent> }

#[derive(Clone, Default, PartialEq)]
pub struct MarkContent { pub pages: Vec<MarkedPage>, pub drawings: Vec<MarkDrawing>, pub pictures: Vec<MarkPicture> }

/// The marks of one page of the record, named by its source page. Pages come in the record's order.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MarkedPage {
    pub source: u32,
    #[serde(deserialize_with = "marks_seq")]
    pub items: Vec<RecoveryMark>,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryMark { pub id: String, pub rect: RecoveryRect, pub turns: u8, pub color: [f32; 3], pub kind: RecoveryMarkKind }

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum RecoveryMarkKind {
    Text { text: String, size: f32 },
    Tick { width: f32 },
    Cross { width: f32 },
    Dot { width: f32 },
    Line { width: f32 },
    Box { width: f32 },
    SignatureText { text: String, size: f32 },
    /// A place in `MarkContent::drawings` and `pictures`. Both are numbered in the order the marks first use them.
    SignatureDrawing(u32),
    SignaturePicture(u32),
}

#[derive(Clone, PartialEq)]
pub struct MarkDrawing { pub strokes: Vec<Vec<(f32, f32)>>, pub width: f32 }
#[derive(Clone, PartialEq)]
pub struct MarkPicture { pub width: u32, pub height: u32, pub rgb: Vec<u8>, pub alpha: Option<Vec<u8>> }

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Index {
    #[serde(deserialize_with = "pages_seq")]
    pages: Vec<MarkedPage>,
    #[serde(deserialize_with = "drawings_seq")]
    drawings: Vec<DrawingIndex>,
    #[serde(deserialize_with = "pictures_seq")]
    pictures: Vec<PictureIndex>,
}
/// `strokes` is the number of points of each stroke.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DrawingIndex {
    width: f32,
    #[serde(deserialize_with = "strokes_seq")]
    strokes: Vec<u32>,
}
/// `rgb` and `alpha` are lengths in bytes.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PictureIndex { width: u32, height: u32, rgb: u32, alpha: Option<u32> }

fn marks_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryMark>, D::Error> { bounded(deserializer, MAX_MARKS) }
fn pages_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<MarkedPage>, D::Error> { bounded(deserializer, MAX_MARKS) }
fn drawings_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<DrawingIndex>, D::Error> { bounded(deserializer, MAX_MARKS) }
fn pictures_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<PictureIndex>, D::Error> { bounded(deserializer, MAX_MARKS) }
fn strokes_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u32>, D::Error> { bounded(deserializer, MAX_SIGNATURE_STROKES) }

impl PartialEq for RecoveryMarks {
    /// By content; a block that was not opened equals nothing.
    fn eq(&self, other: &Self) -> bool { self.content.is_some() && self.content == other.content }
}
impl std::fmt::Debug for RecoveryMarks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("RecoveryMarks").field("count", &self.content.as_ref().map(MarkContent::count)).finish_non_exhaustive() }
}
impl Serialize for RecoveryMarks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> { serializer.serialize_str(&self.sealed) }
}
impl<'de> Deserialize<'de> for RecoveryMarks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Block;
        impl Visitor<'_> for Block {
            type Value = RecoveryMarks;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("a base64 block") }
            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> {
                if text.len() > MAX_SEALED.div_ceil(3) * 4 { return Err(E::custom("the block is too long")); }
                Ok(RecoveryMarks { sealed: text.to_owned(), content: None })
            }
        }
        deserializer.deserialize_str(Block)
    }
}

impl RecoveryMarks {
    /// Checks `content` against the limits and encrypts it for the current Windows user, for a record of `source`.
    pub fn seal(content: MarkContent, source: SourceIdentity) -> Result<Self, String> {
        content.validate()?;
        let sealed = crypt(&content.to_plain()?, &entropy(source), true).ok_or("Windows could not encrypt the marks and signatures for crash recovery.")?;
        if sealed.len() > MAX_SEALED { return Err(TOO_LARGE.into()); }
        Ok(Self { sealed: STANDARD.encode(sealed), content: Some(content) })
    }
    /// Decrypts and checks a block that was just parsed.
    pub(super) fn open(&mut self, source: SourceIdentity) -> Result<(), String> {
        let sealed = STANDARD.decode(&self.sealed).map_err(|_| INVALID)?;
        let plain = crypt(&sealed, &entropy(source), false).ok_or(PROTECTED_RECORD_NOTICE)?;
        let content = MarkContent::from_plain(&plain)?;
        content.validate()?;
        self.content = Some(content);
        Ok(())
    }
    pub fn content(&self) -> Option<&MarkContent> { self.content.as_ref() }

    /// What only the whole record shows: every marked page is one of its pages, in the same order, and no ID is used
    /// twice. `ids` holds the record's other IDs.
    pub(super) fn validate_within<'a>(&'a self, pages: &[RecoveryPage], ids: &mut HashSet<&'a str>) -> Result<(), String> {
        let content = self.content.as_ref().ok_or(INVALID)?;
        let mut order = pages.iter();
        if !content.pages.iter().all(|marked| order.any(|page| page.source == marked.source)) { return Err(INVALID.into()); }
        if !content.pages.iter().flat_map(|page| &page.items).all(|item| ids.insert(&item.id)) { return Err(INVALID.into()); }
        Ok(())
    }
}

/// Ties a block to its use and its PDF, so a block moved into another PDF's record does not open. It is not a secret.
fn entropy(source: SourceIdentity) -> Vec<u8> { [PURPOSE, source.sha256.as_slice()].concat() }

/// Encrypts or decrypts `data` with the current Windows user's key, never showing a prompt.
pub(crate) fn crypt(data: &[u8], entropy: &[u8], protect: bool) -> Option<Vec<u8>> {
    let blob = |bytes: &[u8]| Some(CRYPT_INTEGER_BLOB { cbData: u32::try_from(bytes.len()).ok()?, pbData: bytes.as_ptr().cast_mut() });
    let (input, entropy, mut output) = (blob(data)?, blob(entropy)?, CRYPT_INTEGER_BLOB::default());
    // SAFETY: Windows only reads the two inputs, which outlive the call. On success it returns `cbData` bytes at
    // `pbData`, allocated with LocalAlloc; they are copied, cleared and freed once.
    unsafe {
        let result = if protect { CryptProtectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output) } else { CryptUnprotectData(&input, None, Some(&entropy), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output) };
        if result.is_err() || output.pbData.is_null() { return None; }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        std::ptr::write_bytes(output.pbData, 0, output.cbData as usize);
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        Some(bytes)
    }
}

fn within(value: f32, range: (f32, f32)) -> bool { (range.0..=range.1).contains(&value) }

impl MarkContent {
    fn count(&self) -> usize { self.pages.iter().map(|page| page.items.len()).sum() }

    fn validate(&self) -> Result<(), String> {
        let refuse_unless = |holds: bool| if holds { Ok(()) } else { Err(INVALID.to_owned()) };
        refuse_unless((1..=MAX_MARKS).contains(&self.count()) && self.pages.iter().all(|page| !page.items.is_empty()))?;
        let (mut drawings, mut pictures) = (0usize, 0usize);
        // An index names one already used, or the next one.
        let used = |index: u32, seen: &mut usize| { let index = index as usize; if index == *seen { *seen += 1; } index < *seen };
        let text = |text: &str, size: f32| !text.trim().is_empty() && text.chars().count() <= MAX_MARK_TEXT && !text.chars().any(char::is_control) && within(size, MARK_TEXT_SIZE);
        for item in self.pages.iter().flat_map(|page| &page.items) {
            let rect = item.rect;
            refuse_unless(annotation_uuid(&item.id) && item.turns <= 3 && bounded_rect(rect) && [rect.left, rect.bottom, rect.right, rect.top].iter().all(|value| value.abs() <= MAX_MARK_COORDINATE) && item.color.iter().all(|value| (0.0..=1.0).contains(value)))?;
            refuse_unless(match &item.kind {
                RecoveryMarkKind::Text { text: value, size } | RecoveryMarkKind::SignatureText { text: value, size } => text(value, *size),
                RecoveryMarkKind::Tick { width } | RecoveryMarkKind::Cross { width } | RecoveryMarkKind::Dot { width } | RecoveryMarkKind::Line { width } | RecoveryMarkKind::Box { width } => within(*width, MARK_LINE_WIDTH),
                RecoveryMarkKind::SignatureDrawing(index) => used(*index, &mut drawings),
                RecoveryMarkKind::SignaturePicture(index) => used(*index, &mut pictures),
            })?;
        }
        refuse_unless(drawings == self.drawings.len() && pictures == self.pictures.len())?;
        let mut points = 0usize;
        for drawing in &self.drawings {
            let own: usize = drawing.strokes.iter().map(Vec::len).sum();
            points = points.saturating_add(own);
            refuse_unless((1..=MAX_SIGNATURE_STROKES).contains(&drawing.strokes.len()) && drawing.strokes.iter().all(|stroke| !stroke.is_empty()) && own <= MAX_SIGNATURE_POINTS && points <= MAX_RECORD_SIGNATURE_POINTS && within(drawing.width, MARK_LINE_WIDTH)
                && drawing.strokes.iter().flatten().all(|(x, y)| (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y)))?;
        }
        let mut bytes = 0usize;
        for picture in &self.pictures {
            let own = picture.rgb.len().saturating_add(picture.alpha.as_ref().map_or(0, Vec::len));
            bytes = bytes.saturating_add(own);
            refuse_unless((1..=MAX_PICTURE_SIDE).contains(&picture.width) && (1..=MAX_PICTURE_SIDE).contains(&picture.height) && u64::from(picture.width) * u64::from(picture.height) <= MAX_PICTURE_PIXELS && own <= MAX_PICTURE_BYTES && bytes <= MAX_RECORD_PICTURE_BYTES)?;
        }
        Ok(())
    }

    fn to_plain(&self) -> Result<Vec<u8>, String> {
        let length = |value: usize| u32::try_from(value).map_err(|_| TOO_LARGE.to_owned());
        let index = Index {
            pages: self.pages.clone(),
            drawings: self.drawings.iter().map(|drawing| Ok(DrawingIndex { width: drawing.width, strokes: drawing.strokes.iter().map(|stroke| length(stroke.len())).collect::<Result<_, String>>()? })).collect::<Result<_, String>>()?,
            pictures: self.pictures.iter().map(|picture| Ok(PictureIndex { width: picture.width, height: picture.height, rgb: length(picture.rgb.len())?, alpha: picture.alpha.as_ref().map(|alpha| length(alpha.len())).transpose()? })).collect::<Result<_, String>>()?,
        };
        let index = serde_json::to_vec(&index).map_err(|_| "Recovery state could not be encoded.")?;
        let mut plain = length(index.len())?.to_le_bytes().to_vec();
        plain.extend(index);
        for (x, y) in self.drawings.iter().flat_map(|drawing| &drawing.strokes).flatten() { plain.extend(x.to_le_bytes()); plain.extend(y.to_le_bytes()); }
        for picture in &self.pictures { plain.extend(&picture.rgb); plain.extend(picture.alpha.iter().flatten()); }
        if plain.len() > MAX_PLAIN { return Err(TOO_LARGE.into()); }
        Ok(plain)
    }

    /// The inverse of `to_plain`. Only the bytes `to_plain` would write are accepted.
    fn from_plain(plain: &[u8]) -> Result<Self, String> {
        let mut rest = plain;
        let mut take = |length: usize| { let (taken, after) = rest.split_at_checked(length).ok_or(INVALID)?; rest = after; Ok::<_, String>(taken) };
        if plain.len() > MAX_PLAIN { return Err(INVALID.into()); }
        let length = u32::from_le_bytes(take(4)?.try_into().map_err(|_| INVALID)?);
        let json = take(length as usize)?;
        let index: Index = serde_json::from_slice(json).map_err(|_| INVALID)?;
        if serde_json::to_vec(&index).map_err(|_| INVALID)? != json { return Err(INVALID.into()); }
        let mut drawings = Vec::with_capacity(index.drawings.len());
        for drawing in index.drawings {
            let mut strokes = Vec::with_capacity(drawing.strokes.len());
            for points in drawing.strokes {
                let bytes = take((points as usize).checked_mul(8).ok_or(INVALID)?)?;
                let value = |bytes: &[u8]| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                strokes.push(bytes.chunks_exact(8).map(|point| (value(&point[..4]), value(&point[4..]))).collect());
            }
            drawings.push(MarkDrawing { strokes, width: drawing.width });
        }
        let mut pictures = Vec::with_capacity(index.pictures.len());
        for picture in index.pictures {
            pictures.push(MarkPicture { width: picture.width, height: picture.height, rgb: take(picture.rgb as usize)?.to_vec(), alpha: picture.alpha.map(|length| take(length as usize).map(<[u8]>::to_vec)).transpose()? });
        }
        if !rest.is_empty() { return Err(INVALID.into()); }
        Ok(Self { pages: index.pages, drawings, pictures })
    }

    /// The bytes a record would encrypt, for tests that alter them.
    #[cfg(test)]
    pub fn plain_for_test(&self) -> Vec<u8> { self.to_plain().unwrap() }
}

/// A block with any plain bytes, for tests of what decoding refuses.
#[cfg(test)]
pub fn seal_for_test(plain: &[u8], source: SourceIdentity) -> String { STANDARD.encode(crypt(plain, &entropy(source), true).unwrap()) }
