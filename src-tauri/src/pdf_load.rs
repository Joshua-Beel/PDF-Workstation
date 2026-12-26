//! The app's lopdf loads, and the linear reachability prune.
//!
//! Every lopdf load of the app goes through this module or straight through `load_budget::load`, which applies the
//! limits on memory, time, depth, object count and decoded size. A test fails on any other call into lopdf's loader.
//! Within the same limits, a document source is then reconciled with the cross-reference chain as a conforming reader
//! resolves it (`xref_resolve::reconcile`, SM3): free and absent numbers, hybrid `/XRefStm` sections, object-stream
//! members. Then `faithful_load::check` compares what was loaded with the source bytes.

use crate::load_budget::{Parse, Purpose};
pub use crate::load_budget::LoadFailure;
#[cfg(test)]
use crate::load_budget::{count_object_headers, MAX_LOAD_DECODE_TOTAL, MAX_LOAD_OBJECTS};
use lopdf::{Document, Object, ObjectId};
use std::collections::HashSet;

/// Loads a file that is not open yet, or a copy as it would load when it is opened.
#[cfg(test)]
pub fn load(bytes: &[u8]) -> Result<Document, LoadFailure> { reconciled(bytes, Purpose::Open, None, |_| Ok(())) }

/// Whether `bytes` would be accepted as a file that is opened now, with every limit of opening.
pub(crate) fn would_open(bytes: &[u8]) -> Result<(), LoadFailure> { reconciled(bytes, Purpose::Open, None, |_| Ok(())).map(drop) }

/// Loads the source of a document that is already open, or bytes the app made from one.
pub fn load_admitted(bytes: &[u8]) -> Result<Document, LoadFailure> { reconciled(bytes, Purpose::Admitted, None, |_| Ok(())) }

/// The first full read of a password-locked file (owner-password unlock). Without the password lopdf read none of its
/// objects, so opening the file did not show that it stays within the limits. `check` runs within them too.
pub(crate) fn load_with_password(bytes: &[u8], password: &str, check: impl FnOnce(&mut Document) -> Result<(), String> + Send) -> Result<Document, LoadFailure> {
    reconciled(bytes, Purpose::Open, Some(password), check)
}

/// lopdf's own words ("failed parsing cross reference table") tell the user nothing.
pub(crate) const UNREADABLE_STRUCTURE: &str = "This PDF's structure could not be read, so it cannot be edited or saved safely. Viewing is unaffected.";
pub(crate) const UNREADABLE_SECURITY: &str = "This PDF's security settings could not be read, so it cannot be edited or saved safely. Viewing is unaffected.";

/// The plain sentence for a file lopdf could not load.
fn parse_reason(error: &lopdf::Error) -> &'static str {
    use lopdf::Error::{Decryption, InvalidPassword, UnsupportedSecurityHandler};
    if matches!(error, Decryption(_) | InvalidPassword | UnsupportedSecurityHandler(_)) { UNREADABLE_SECURITY } else { UNREADABLE_STRUCTURE }
}

/// lopdf's own resolution within the same limits, for the read-only checks of a source `xref_resolve` refused.
pub(crate) fn load_unreconciled(bytes: &[u8]) -> Result<Document, LoadFailure> {
    crate::load_budget::load_as(bytes, Purpose::Admitted, Parse { reason: Some(parse_reason), ..Default::default() })
}

fn reconciled(bytes: &[u8], purpose: Purpose, password: Option<&str>, also: impl FnOnce(&mut Document) -> Result<(), String> + Send) -> Result<Document, LoadFailure> {
    crate::load_budget::load_checked(bytes, purpose, Parse { password, reason: Some(parse_reason), ..Default::default() }, |document| {
        check_source(document, bytes)?;
        also(document)
    })
}

pub(crate) fn check_source(document: &mut Document, bytes: &[u8]) -> Result<(), String> {
    let live = crate::xref_resolve::reconcile(document, bytes)?;
    crate::faithful_load::check(document, bytes, live)
}

fn for_session(bytes: &[u8], purpose: Purpose) -> Result<Result<Document, String>, String> {
    match reconciled(bytes, purpose, None, |_| Ok(())) {
        Ok(document) => Ok(Ok(document)),
        Err(LoadFailure::Limit(message)) => Err(message),
        Err(LoadFailure::Parse(message)) => Ok(Err(message)),
    }
}

/// The open paths: `Err` refuses the open; `Ok(Err)` is a parse failure the session records, as before.
pub fn load_for_open(bytes: &[u8]) -> Result<Result<Document, String>, String> { for_session(bytes, Purpose::Open) }

/// The same for a file with a recovery record to restore, and for the unlocked copy of an open document.
pub fn load_for_admitted(bytes: &[u8]) -> Result<Result<Document, String>, String> { for_session(bytes, Purpose::Admitted) }

/// Every object reachable from the trailer, following references through arrays, dictionaries and stream
/// dictionaries. Linear: a HashSet visited set (lopdf's `traverse_objects` uses `Vec::contains`, O(n²)).
pub(crate) fn reachable(document: &Document) -> HashSet<ObjectId> {
    fn references(value: &Object, out: &mut Vec<ObjectId>) {
        match value { Object::Reference(id) => out.push(*id), Object::Array(values) => for value in values { references(value, out); }, Object::Dictionary(dict) => for (_, value) in dict { references(value, out); }, Object::Stream(stream) => for (_, value) in &stream.dict { references(value, out); }, _ => {} }
    }
    let mut pending = Vec::new(); for (_, value) in &document.trailer { references(value, &mut pending); }
    let mut live = HashSet::new();
    while let Some(id) = pending.pop() { if live.insert(id) { if let Some(value) = document.objects.get(&id) { references(value, &mut pending); } } }
    live
}

/// Drops every object not reachable from the trailer: the same object set as lopdf's `prune_objects`, in linear time.
pub(crate) fn prune_unreachable(document: &mut Document) {
    let live = reachable(document);
    document.objects.retain(|id, _| live.contains(id));
}

#[cfg(test)]
#[path = "pdf_load_tests.rs"]
pub(crate) mod tests;
