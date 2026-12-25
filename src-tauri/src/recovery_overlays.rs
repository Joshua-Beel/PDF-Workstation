//! Edited bookmarks and page labels as a recovery record holds them: record version 7 (SM7 ruling B1 to B20).
//!
//! Both lists refer to what the PDF already has and store only what the user made. A bookmark of the PDF is an object
//! number, a label range of the PDF is its start page, and neither brings its text along (B3, B4). What the user
//! removed is listed, so something the writer never saw is not taken for a deletion (B6).
//!
//! Format only: no edit writes these fields yet, and `decode_recovery` still reads version 7 as newer (B2).

use super::{bounded, RecoveryPage};
use serde::de::{Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::marker::PhantomData;

/// The version of a record that holds either list. The number is fixed when this reaches master.
pub const OVERLAY_VERSION: u16 = 7;

/// The editors' limits, restated because `recovery_journal.rs` is also compiled alone. `recovery_commands` tests assert
/// that they are equal.
pub const MAX_BOOKMARKS: usize = 1_000;
pub const MAX_BOOKMARK_DEPTH: usize = 32;
pub const MAX_BOOKMARK_TITLE: usize = 512;
pub const MAX_BOOKMARK_TITLE_BYTES: usize = 1024 * 1024;
pub const MAX_LABEL_RANGES: usize = 4_096;
/// Bytes of one prefix as the PDF would hold it, and of all prefixes in UTF-8 (the editor's limit on all labels).
pub const MAX_LABEL_PREFIX: usize = 512;
pub const MAX_LABEL_PREFIX_BYTES: usize = 1024 * 1024;
pub const MAX_LABEL_FIRST: u64 = 1_000_000_000;

const OUTLINE_INVALID: &str = "Recovery bookmark state is invalid.";
const LABELS_INVALID: &str = "Recovery page label state is invalid.";

/// The whole edited bookmark list in order, and the PDF's bookmarks that are no longer in it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryOutline {
    #[serde(deserialize_with = "bookmarks_seq")]
    pub entries: Vec<RecoveryBookmark>,
    #[serde(deserialize_with = "items_seq")]
    pub deleted: Vec<(u32, u16)>,
}

/// Exactly one of `item` (object number and generation of a bookmark of the PDF) and `page` (source page of an added
/// one). `title` is what the user typed: always there for an added bookmark, and otherwise only after a rename.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryBookmark {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<(u32, u16)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "title_option")]
    pub title: Option<String>,
    pub depth: u8,
    pub open: bool,
}

/// The whole edited list of label ranges, and the start pages of the PDF's ranges that are no longer in it. A range that
/// is only changed is not listed as removed.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryLabels {
    #[serde(deserialize_with = "ranges_seq")]
    pub ranges: Vec<RecoveryLabelRange>,
    #[serde(deserialize_with = "starts_seq")]
    pub removed: Vec<u32>,
}

/// Without `set`, the PDF's own range that starts on this source page.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryLabelRange {
    pub start: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<RecoveryLabelSet>,
}

/// `style` absent: the prefix alone. `prefix` absent: the prefix of the PDF's own range that starts on this page, which
/// the user left as it was.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryLabelSet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<RecoveryLabelStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "prefix_option")]
    pub prefix: Option<String>,
    pub first: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryLabelStyle { Decimal, RomanUpper, RomanLower, AlphaUpper, AlphaLower }

/// A list bounded by its length and by the text in it while it is parsed (B7).
struct TextListVisitor<T> { max: usize, bytes: usize, text: fn(&T) -> usize, marker: PhantomData<T> }
impl<'de, T: Deserialize<'de>> Visitor<'de> for TextListVisitor<T> {
    type Value = Vec<T>;
    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { write!(formatter, "a list of at most {} entries", self.max) }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let (mut values, mut bytes) = (Vec::new(), 0usize);
        while let Some(value) = sequence.next_element()? {
            bytes = bytes.saturating_add((self.text)(&value));
            if values.len() >= self.max || bytes > self.bytes { return Err(A::Error::custom("list is too long")); }
            values.push(value);
        }
        Ok(values)
    }
}
fn title_bytes(entry: &RecoveryBookmark) -> usize { entry.title.as_ref().map_or(0, String::len) }
fn prefix_bytes(range: &RecoveryLabelRange) -> usize { range.set.as_ref().and_then(|set| set.prefix.as_ref()).map_or(0, String::len) }
fn bookmarks_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryBookmark>, D::Error> {
    deserializer.deserialize_seq(TextListVisitor { max: MAX_BOOKMARKS, bytes: MAX_BOOKMARK_TITLE_BYTES, text: title_bytes, marker: PhantomData })
}
fn ranges_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<RecoveryLabelRange>, D::Error> {
    deserializer.deserialize_seq(TextListVisitor { max: MAX_LABEL_RANGES, bytes: MAX_LABEL_PREFIX_BYTES, text: prefix_bytes, marker: PhantomData })
}
fn items_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<(u32, u16)>, D::Error> { bounded(deserializer, MAX_BOOKMARKS) }
fn starts_seq<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u32>, D::Error> { bounded(deserializer, MAX_LABEL_RANGES) }

/// Text that is checked before it is copied out of the frame. `null` is refused: an absent field has one form.
struct TextVisitor(fn(&str) -> bool);
impl Visitor<'_> for TextVisitor {
    type Value = Option<String>;
    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("text within the editor's limits") }
    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Self::Value, E> { if (self.0)(text) { Ok(Some(text.to_owned())) } else { Err(E::custom("text is outside the editor's limits")) } }
}
fn title_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> { deserializer.deserialize_str(TextVisitor(valid_title)) }
fn prefix_option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> { deserializer.deserialize_str(TextVisitor(valid_prefix)) }

/// No control, invisible or text-direction characters, as both editors require.
fn visible(text: &str) -> bool {
    !text.chars().any(|c| c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}' | '\u{FEFF}' | '\u{2060}' | '\u{00AD}'))
}
/// True when the bookmark editor would keep `title` as it is.
pub fn valid_title(title: &str) -> bool {
    !title.is_empty() && title.len() <= MAX_BOOKMARK_TITLE * 4 && title.trim().len() == title.len() && title.chars().count() <= MAX_BOOKMARK_TITLE && visible(title)
}
/// True when the page label editor would accept `prefix`.
pub fn valid_prefix(prefix: &str) -> bool {
    let encoded = if prefix.is_ascii() { prefix.len() } else { 2 + prefix.encode_utf16().count() * 2 };
    encoded <= MAX_LABEL_PREFIX && visible(prefix)
}

impl RecoveryOutline {
    /// What can be checked without the PDF. That the items are exactly the PDF's bookmarks is checked at restore.
    pub(super) fn validate(&self, source_pages: usize) -> Result<(), String> {
        if self.entries.len() > MAX_BOOKMARKS || self.entries.is_empty() && self.deleted.is_empty() { return Err(OUTLINE_INVALID.into()); }
        let (mut items, mut bytes, mut deepest) = (HashSet::new(), 0usize, 0usize);
        for entry in &self.entries {
            let depth = usize::from(entry.depth);
            if depth >= MAX_BOOKMARK_DEPTH || depth > deepest { return Err(OUTLINE_INVALID.into()); }
            deepest = depth + 1;
            let known = match (entry.item, entry.page) {
                (Some(item), None) => item.0 != 0 && items.insert(item),
                (None, Some(page)) => (page as usize) < source_pages && entry.title.is_some(),
                _ => false,
            };
            bytes = bytes.saturating_add(title_bytes(entry));
            if !known || entry.title.as_deref().is_some_and(|title| !valid_title(title)) || bytes > MAX_BOOKMARK_TITLE_BYTES { return Err(OUTLINE_INVALID.into()); }
        }
        if self.deleted.iter().any(|item| item.0 == 0 || !items.insert(*item)) || items.len() > MAX_BOOKMARKS { return Err(OUTLINE_INVALID.into()); }
        Ok(())
    }
}

impl RecoveryLabels {
    /// What can be checked without the PDF. That kept, changed and removed ranges are exactly the PDF's is checked at
    /// restore, and so is the limit on all generated labels. Labels are only edited while the pages are in their
    /// original order.
    pub(super) fn validate(&self, pages: &[RecoveryPage], source_pages: usize) -> Result<(), String> {
        if pages.len() != source_pages || pages.iter().enumerate().any(|(index, page)| page.source as usize != index) { return Err(LABELS_INVALID.into()); }
        if self.removed.is_empty() && self.ranges.iter().all(|range| range.set.is_none()) { return Err(LABELS_INVALID.into()); }
        let first_pages = self.ranges.iter().map(|range| range.start).collect::<Vec<_>>();
        let ordered = |starts: &[u32]| starts.windows(2).all(|pair| pair[0] < pair[1]) && starts.last().is_none_or(|last| (*last as usize) < source_pages);
        if self.ranges.len() > MAX_LABEL_RANGES || first_pages.first().is_some_and(|start| *start != 0) || !ordered(&first_pages) || !ordered(&self.removed) { return Err(LABELS_INVALID.into()); }
        let starts = first_pages.into_iter().collect::<HashSet<_>>();
        let kept = self.ranges.iter().filter(|range| range.set.as_ref().is_none_or(|set| set.prefix.is_none())).count();
        if self.removed.iter().any(|start| starts.contains(start)) || kept + self.removed.len() > MAX_LABEL_RANGES { return Err(LABELS_INVALID.into()); }
        let mut bytes = 0usize;
        for range in &self.ranges {
            let Some(set) = &range.set else { continue };
            bytes = bytes.saturating_add(prefix_bytes(range));
            let numbered = match set.style { Some(_) => (1..=MAX_LABEL_FIRST).contains(&set.first), None => set.first == 1 && set.prefix.as_deref() != Some("") };
            if !numbered || set.prefix.as_deref().is_some_and(|prefix| !valid_prefix(prefix)) || bytes > MAX_LABEL_PREFIX_BYTES { return Err(LABELS_INVALID.into()); }
        }
        Ok(())
    }
}
