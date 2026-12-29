//! How much Combine, Insert and Replace copy inside one file. A link that pages share, and a value that several
//! links, bookmarks or pages refer to, is written out once for each of them; the total has a limit.

use super::refusals;
use lopdf::Object;

/// The most that is copied for one file: as much as a whole new file may hold. Text and names count by their length,
/// and every value counts `VALUE_BYTES` more. A file of 4,090 pages with ten shared page links on each uses a quarter.
const MAX_COPIED: usize = super::MAX_OUTPUT_BYTES;
const VALUE_BYTES: usize = 64;

pub(super) struct Copying { left: usize, over: bool }

impl Default for Copying {
    fn default() -> Self { Self { left: MAX_COPIED, over: false } }
}

impl Copying {
    /// Counts a value that is about to be copied, as far as it goes without following references. False when the
    /// limit is passed; nothing may be copied from then on, and `check` refuses the file.
    pub(super) fn take(&mut self, value: &Object) -> bool {
        self.bytes(VALUE_BYTES) && match value {
            Object::Name(text) | Object::String(text, _) => self.bytes(text.len()),
            Object::Array(items) => items.iter().all(|item| self.take(item)),
            Object::Dictionary(entries) => entries.iter().all(|(key, value)| self.bytes(key.len()) && self.take(value)),
            Object::Stream(stream) => self.bytes(stream.content.len()) && stream.dict.iter().all(|(key, value)| self.bytes(key.len()) && self.take(value)),
            _ => true,
        }
    }

    pub(super) fn bytes(&mut self, count: usize) -> bool {
        match self.left.checked_sub(count) { Some(left) if !self.over => self.left = left, _ => self.over = true }
        !self.over
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if self.over { Err(refusals::say(refusals::COPIES_LARGE)) } else { Ok(()) }
    }
}
