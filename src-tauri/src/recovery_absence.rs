//! When a saved note or drawing missing from a recovery record means the user deleted it (SM7 N5, and R8 of the
//! delete-after-reopen ruling).
//!
//! This build writes the ID of every saved annotation the user deleted into the record (`RecoveryPage::deleted`,
//! version 3 and up), so an absence it does not explain is never a deletion. 0.3.0 and 0.3.1 could not say so. They
//! also refused to comment on a whole file for one annotation they did not write (a link, a drawing, a UUID-named
//! note), and then recorded an empty list for every page. For the records they could have written, an absence is a
//! deletion only when their own reader (`released_notes`, frozen) lists that note in the source. In every other case
//! the whole restore is refused and the record is kept.
use crate::editor::EditSession;
use crate::recovery_journal::{released_content, RecoveryPage, RecoveryRecord};

/// The saved notes and drawings of source page `page` that a plan or record holding `kept` on it no longer has.
pub(crate) fn missing<'a>(session: &'a EditSession, page: usize, kept: impl Fn(&str) -> bool + 'a) -> impl Iterator<Item = &'a str> + 'a {
    let (notes, drawings) = session.saved_annotations();
    let notes = notes.get(page).into_iter().flatten().map(|note| note.id.as_str());
    let drawings = drawings.get(page).into_iter().flatten().map(|drawing| drawing.id.as_str());
    notes.chain(drawings).filter(move |id| !kept(id))
}

/// True when restoring `record` would drop a saved note or drawing on a page the record keeps, and nothing proves
/// that the user deleted it. A page the record does not keep was deleted as a page, which is always explicit: page
/// lists never depended on what the writer knew. `session` is an open of the record's source. `Err` when the source could
/// not be read just now, for lack of memory: nothing is known about the record then.
pub(crate) fn unexplained(session: &EditSession, record: &RecoveryRecord) -> Result<bool, String> {
    let unlisted: Vec<(usize, &str)> = record.edit_state.pages.iter().flat_map(|page| {
        let source = page.source as usize;
        missing(session, source, |id| listed(page, id)).map(move |id| (source, id))
    }).collect();
    if unlisted.is_empty() { return Ok(false); }
    if !released_content(&record.edit_state) { return Ok(true); }
    // 0.3.x read the file as lopdf resolves it, without this build's cross-reference repair.
    let document = match crate::pdf_load::load_unreconciled(&session.source) {
        Ok(document) => document,
        Err(crate::pdf_load::LoadFailure::Limit(message)) => return Err(message),
        Err(crate::pdf_load::LoadFailure::Parse(_)) => return Ok(true),
    };
    let Ok(released) = crate::released_notes::read(&document) else { return Ok(true) };
    Ok(released.len() != record.source_pages as usize || unlisted.iter().any(|(page, id)| !released.get(*page).is_some_and(|ids| ids.iter().any(|known| known == id))))
}

/// Whether `page` accounts for `id`: it still has it, or says the user deleted it.
fn listed(page: &RecoveryPage, id: &str) -> bool {
    page.annotations.iter().any(|kept| kept.id == id) || page.drawings.iter().any(|kept| kept.id == id) || page.deleted.iter().any(|gone| gone == id)
}
