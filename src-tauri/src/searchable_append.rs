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

/// Every read of this path's own PDF bytes, so that the limits for them are chosen in one place. When the new load
/// limits are joined, `admitted` reads with the limits for bytes the app has already admitted.
pub(crate) mod read {
    pub(crate) fn admitted(bytes: &[u8]) -> Result<lopdf::Document, String> {
        crate::pdf_load::load(bytes).map_err(|error| error.to_string())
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

/// The update for one base, not yet checked.
pub(crate) struct Appended {
    /// The base followed by the update.
    pub bytes: Vec<u8>,
    /// The pages that received text.
    pub pages: Vec<usize>,
    pub left_out: Vec<(usize, LeftOut)>,
}

fn highest_number(document: &Document) -> u32 {
    let listed = document.trailer.get(b"Size").ok().and_then(|size| size.as_i64().ok()).and_then(|size| u32::try_from(size).ok()).unwrap_or(0).saturating_sub(1);
    listed.max(document.objects.keys().next_back().map_or(0, |id| id.0))
}

/// Writes the update after `base`. The same base and words give the same bytes.
pub(crate) fn append(base: &[u8], engine_sizes: &[(f32, f32)], words: &[PageWords]) -> Result<Appended, String> {
    let mut document = read::admitted(base)?;
    if document.xref_start == 0 { return Err(NO_TABLE.into()); }
    let layer = plan(&mut document, engine_sizes, words)?;
    if layer.pages.is_empty() { return Err(NO_TEXT.into()); }
    let pages = layer.pages.iter().map(|placed| placed.page).collect();
    let bytes = assemble(base, document, layer.objects, &layer.numbers)?;
    Ok(Appended { bytes, pages, left_out: layer.left_out })
}

/// `base` followed by `objects` as one incremental update with the base's own kind of cross-reference.
fn assemble(base: &[u8], document: Document, objects: BTreeMap<ObjectId, Object>, numbers: &ObjectNumbers) -> Result<Vec<u8>, String> {
    let highest = highest_number(&document).max(objects.keys().next_back().map_or(0, |id| id.0));
    let stream_table = matches!(document.reference_table.cross_reference_type, lopdf::xref::XrefType::CrossReferenceStream);
    // lopdf numbers a cross-reference stream `max_id + 1`.
    let max_id = if stream_table { numbers.free_after(highest)? - 1 } else { highest };

    let mut update = IncrementalDocument::create_from(base.to_vec(), document);
    let trailer = &mut update.new_document.trailer;
    // Only what names the document is carried over; the writer adds the rest for its own table.
    let dropped: Vec<Vec<u8>> = trailer.iter().map(|(key, _)| key.clone()).filter(|key| !matches!(key.as_slice(), b"Root" | b"Info" | b"ID" | b"Prev")).collect();
    for key in dropped { trailer.remove(&key); }
    if !trailer.has(b"Prev") { return Err(NO_TABLE.into()); }
    update.new_document.max_id = max_id;
    update.new_document.objects = objects;
    let mut bytes = Vec::with_capacity(base.len() + 4096);
    update.save_to(&mut bytes).map_err(|error| format!("The searchable copy could not be written: {error}"))?;
    Ok(bytes)
}

/// Writes a new file and flushes it. It never replaces one.
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).map_err(|error| format!("The searchable copy could not be written: {error}"))?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|error| format!("The searchable copy could not be written: {error}"))
}

/// A finished file held open so that no program can change it, with the bytes read from it (K20). It can still be
/// renamed, which is how it gets its name.
pub(crate) struct Sealed { _file: File, pub bytes: Vec<u8> }

pub(crate) fn seal(path: &Path) -> Result<Sealed, String> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_DELETE: u32 = 4;
    let failed = |error: std::io::Error| format!("The searchable copy could not be read back: {error}");
    // Refused while another program has it open for writing.
    let mut file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).open(path).map_err(failed)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(failed)?;
    Ok(Sealed { _file: file, bytes })
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] { Sha256::digest(bytes).into() }

/// Checks the finished file at `path` (K20): the base is still its beginning, only text was added after it, and it
/// reopens with the pages it had. `words` are those of the pages that were given text. The file stays sealed.
pub(crate) fn verify(path: &Path, base: &[u8], base_hash: &[u8; 32], words: &[PageWords]) -> Result<Sealed, String> {
    use crate::searchable_append_check::{begins_with_base, only_text_was_added, NOT_EXPECTED};
    let sealed = seal(path)?;
    // The hash is the one taken from the bytes `export` returned, not from anything read back.
    begins_with_base(&sealed.bytes, base.len(), base_hash)?;
    let document = read::admitted(base)?;
    only_text_was_added(&sealed.bytes, base, &document, words)?;
    let pages = document.get_pages().len();
    drop(document);
    if read::admitted(&sealed.bytes)?.get_pages().len() != pages { return Err(NOT_EXPECTED.into()); }
    Ok(sealed)
}

#[cfg(test)]
#[path = "searchable_append_tests.rs"]
mod tests;
