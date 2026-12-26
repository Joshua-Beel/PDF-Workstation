//! The searchable copy that keeps the original pages: the export of the document, byte for byte, followed by one
//! incremental update that holds only the text layer (`searchable_layer`). The finished file is checked from disk
//! before it may be used (`searchable_append_check`).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use lopdf::{Document, IncrementalDocument, Object, ObjectId};
use sha2::{Digest, Sha256};

use crate::editor::EditSession;
use crate::object_numbers::ObjectNumbers;
use crate::pdf_engine::EngineDocument;
use crate::searchable_layer::{plan, LeftOut, PageWords};

pub(crate) const PROTECTED: &str = "Searchable OCR of encrypted or restricted PDFs is not supported in this build.";
pub(crate) const NO_TEXT: &str = "No page could take text, so no searchable copy was made. Nothing was written.";
const NO_TABLE: &str = "This document's copy has no usable cross-reference table, so text cannot be added to it. Nothing was written.";

/// Every read of this path's own PDF bytes, so that the limits for them are chosen in one place: those for bytes
/// the app has already admitted.
pub(crate) mod read {
    pub(crate) fn admitted(bytes: &[u8]) -> Result<lopdf::Document, String> {
        crate::pdf_load::load_admitted(bytes).map_err(|error| error.to_string())
    }
}

/// The bytes the text is added to: the document as Save a Copy would write it, unsaved edits included. Every
/// refusal comes before them. Placed notes and marks do not refuse here: they are in these bytes.
pub(crate) fn base_bytes(session: &EditSession, document: &impl EngineDocument) -> Result<Vec<u8>, String> {
    session.unlocked_job_guard()?;
    if !document.is_unprotected() { return Err(PROTECTED.into()); }
    session.page_image_export_guard()?;
    crate::service::text_extraction_permission(session, document)?;
    if let Some(reason) = session.view_only_reason() { return Err(reason.to_owned()); }
    session.export(None)
}

/// What the update added, not yet checked.
pub(crate) struct Appended {
    /// The pages that received text.
    pub pages: Vec<usize>,
    pub left_out: Vec<(usize, LeftOut)>,
    /// The base followed by the update, where it was made in memory.
    #[cfg(test)]
    pub bytes: Vec<u8>,
}

fn highest_number(document: &Document) -> u32 {
    let listed = document.trailer.get(b"Size").ok().and_then(|size| size.as_i64().ok()).and_then(|size| u32::try_from(size).ok()).unwrap_or(0).saturating_sub(1);
    listed.max(document.objects.keys().next_back().map_or(0, |id| id.0))
}

/// The base with its update, ready to be written. It holds the base's bytes once and its parsed form once.
struct Ready { update: IncrementalDocument, pages: Vec<usize>, left_out: Vec<(usize, LeftOut)> }

fn prepare(base: Vec<u8>, engine_sizes: &[(f32, f32)], words: &[PageWords]) -> Result<Ready, String> {
    let mut document = read::admitted(&base)?;
    if document.xref_start == 0 { return Err(NO_TABLE.into()); }
    let layer = plan(&mut document, engine_sizes, words)?;
    if layer.pages.is_empty() { return Err(NO_TEXT.into()); }
    let pages = layer.pages.iter().map(|placed| placed.page).collect();
    let max_id = last_number(&document, &layer.objects, &layer.numbers)?;
    Ok(Ready { update: assemble(base, document, layer.objects, max_id)?, pages, left_out: layer.left_out })
}

/// The `max_id` the update is written with.
fn last_number(document: &Document, objects: &BTreeMap<ObjectId, Object>, numbers: &ObjectNumbers) -> Result<u32, String> {
    let highest = highest_number(document).max(objects.keys().next_back().map_or(0, |id| id.0));
    let stream_table = matches!(document.reference_table.cross_reference_type, lopdf::xref::XrefType::CrossReferenceStream);
    // lopdf numbers a cross-reference stream `max_id + 1`.
    Ok(if stream_table { numbers.free_after(highest)? - 1 } else { highest })
}

/// `base` and `objects` as one incremental update with the base's own kind of cross-reference.
fn assemble(base: Vec<u8>, document: Document, objects: BTreeMap<ObjectId, Object>, max_id: u32) -> Result<IncrementalDocument, String> {
    let mut update = IncrementalDocument::create_from(base, document);
    let trailer = &mut update.new_document.trailer;
    // Only what names the document is carried over; the writer adds the rest for its own table.
    let dropped: Vec<Vec<u8>> = trailer.iter().map(|(key, _)| key.clone()).filter(|key| !matches!(key.as_slice(), b"Root" | b"Info" | b"ID" | b"Prev")).collect();
    for key in dropped { trailer.remove(&key); }
    if !trailer.has(b"Prev") { return Err(NO_TABLE.into()); }
    update.new_document.max_id = max_id;
    update.new_document.objects = objects;
    Ok(update)
}

/// How every message for a failed write begins.
pub(crate) const WRITE_FAILED: &str = "The searchable copy could not be written";
/// The finished file could not be opened or read, which says nothing about what is in it.
pub(crate) const READ_FAILED: &str = "The searchable copy could not be read back";
fn failed_to_write(error: impl std::fmt::Display) -> String { format!("{WRITE_FAILED}: {error}") }

/// Writes `base` and its update to a new file and flushes it, without holding the result in memory. The same base
/// and words give the same bytes. Nothing is created when there is nothing to add.
pub(crate) fn append_new(path: &Path, base: Vec<u8>, engine_sizes: &[(f32, f32)], words: &[PageWords]) -> Result<Appended, String> {
    let mut ready = prepare(base, engine_sizes, words)?;
    let file = OpenOptions::new().write(true).create_new(true).open(path).map_err(failed_to_write)?;
    let mut writer = std::io::BufWriter::new(file);
    ready.update.save_to(&mut writer).map_err(failed_to_write)?;
    writer.into_inner().map_err(failed_to_write)?.sync_all().map_err(failed_to_write)?;
    Ok(Appended { pages: ready.pages, left_out: ready.left_out, #[cfg(test)] bytes: Vec::new() })
}

/// `append_new` in memory.
#[cfg(test)]
pub(crate) fn append(base: &[u8], engine_sizes: &[(f32, f32)], words: &[PageWords]) -> Result<Appended, String> {
    let mut ready = prepare(base.to_vec(), engine_sizes, words)?;
    let mut bytes = Vec::new();
    ready.update.save_to(&mut bytes).map_err(failed_to_write)?;
    Ok(Appended { pages: ready.pages, left_out: ready.left_out, bytes })
}

/// Writes a new file and flushes it. It never replaces one.
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(|error| format!("The searchable copy could not be written: {error}"))?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|error| format!("The searchable copy could not be written: {error}"))
}

/// A finished file held open so that no program can change, rename or replace it, with the bytes read from it (K20).
/// It gets its name by a rename through this same handle, so the file named is the file checked.
pub(crate) struct Sealed { pub file: File, pub bytes: crate::editor::SourceBytes }

pub(crate) fn seal(path: &Path) -> Result<Sealed, String> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const GENERIC_READ: u32 = 0x8000_0000;
    const DELETE: u32 = 0x0001_0000;
    let failed = |error: std::io::Error| format!("{READ_FAILED}: {error}");
    // Refused while another program has it open for writing.
    // A virus scanner or a backup may hold a new file for a moment, so it is tried for about a second.
    let open = || OpenOptions::new().read(true).access_mode(GENERIC_READ | DELETE).share_mode(FILE_SHARE_READ).open(path);
    let mut file = open();
    for _ in 0..10 {
        if file.is_ok() { break; }
        std::thread::sleep(std::time::Duration::from_millis(100));
        file = open();
    }
    let mut file = file.map_err(failed)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(failed)?;
    Ok(Sealed { file, bytes: bytes.into() })
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] { Sha256::digest(bytes).into() }

/// Checks the finished file at `path` (K20): the base is still its beginning, only text was added after it, and it
/// reopens with the pages it had. The base is taken from the file itself, once its first `length` bytes have the
/// hash of what `export` returned. `words` are those of the pages that were given text. The file stays sealed.
pub(crate) fn verify(path: &Path, length: usize, base_hash: &[u8; 32], words: &[PageWords]) -> Result<Sealed, String> {
    use crate::searchable_append_check::{begins_with_base, only_text_was_added};
    let sealed = seal(path)?;
    begins_with_base(&sealed.bytes, length, base_hash)?;
    let base = &sealed.bytes[..length];
    let document = read::admitted(base)?;
    only_text_was_added(&sealed.bytes, base, &document, words)?;
    let pages = document.get_pages().len();
    drop(document);
    same_page_count(&sealed.bytes, pages)?;
    Ok(sealed)
}

fn same_page_count(bytes: &[u8], pages: usize) -> Result<(), String> {
    if read::admitted(bytes)?.get_pages().len() != pages { return Err(crate::searchable_append_check::NOT_EXPECTED.into()); }
    Ok(())
}

#[cfg(test)]
#[path = "searchable_append_tests.rs"]
pub(crate) mod tests;
