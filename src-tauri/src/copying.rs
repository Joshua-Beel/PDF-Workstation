//! How much is copied inside one file. A link that pages share, and a value that several links, bookmarks, names or
//! pages refer to, is written out once for each of them; the total has a limit. Combine, Insert and Replace count with
//! this, and so do the copies that follow a page edit (`named_dests`, `outline_edit`), a mark (`fill_write`) and a
//! comment (`annotation_write`).

use lopdf::Object;

/// The most that is copied for one file: as much as a whole new file may hold. Text and names count by their length,
/// and every value counts `VALUE_BYTES` more. A file of 4,090 pages with ten shared page links on each uses a quarter.
const MAX_COPIED: usize = crate::combine::MAX_OUTPUT_BYTES;
const VALUE_BYTES: usize = 64;

/// For the bookmarks and named destinations of one file: page edits, bookmark edits, extracting and splitting.
const PAGE_EDIT: &str = "This PDF has bookmarks or named destinations that would take up too much space in a new copy, so this cannot be done. Nothing was changed. Use a copy that another program saved without them.";

pub(crate) struct Copying { left: usize, over: bool, refusal: String }

impl Copying {
    /// `refusal` is what `check` says when the limit is passed.
    pub(crate) fn new(refusal: String) -> Self { Self { left: MAX_COPIED, over: false, refusal } }
    pub(crate) fn for_page_edit() -> Self { Self::new(PAGE_EDIT.into()) }

    /// Counts a value that is about to be copied, as far as it goes without following references. False when the
    /// limit is passed; nothing may be copied from then on, and `check` refuses the file.
    pub(crate) fn take(&mut self, value: &Object) -> bool {
        self.bytes(VALUE_BYTES) && match value {
            Object::Name(text) | Object::String(text, _) => self.bytes(text.len()),
            Object::Array(items) => items.iter().all(|item| self.take(item)),
            Object::Dictionary(entries) => entries.iter().all(|(key, value)| self.bytes(key.len()) && self.take(value)),
            Object::Stream(stream) => self.bytes(stream.content.len()) && stream.dict.iter().all(|(key, value)| self.bytes(key.len()) && self.take(value)),
            _ => true,
        }
    }

    pub(crate) fn bytes(&mut self, count: usize) -> bool {
        match self.left.checked_sub(count) { Some(left) if !self.over => self.left = left, _ => self.over = true }
        !self.over
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        if self.over { Err(self.refusal.clone()) } else { Ok(()) }
    }
}
