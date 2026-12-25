//! When a saved note or drawing missing from a recovery record means the user deleted it (SM7 N5, and R8 of the
//! delete-after-reopen ruling).
//!
//! A record lists the annotations of every page it keeps, and does not say which saved ones its writer knew about.
//! 0.3.0 and 0.3.1 refused to comment on a whole file for one annotation they did not write (a link, a drawing, a
//! UUID-named note) and then recorded an empty list for every page. Restoring that as a set of deletions drops
//! saved annotations nobody deleted. So an absence counts as a deletion only when the record or the source proves
//! that the writer knew the saved annotations; otherwise the whole restore is refused and the record is kept.
//!
//! Every released build is all or nothing: either it listed all the annotations this build owns in the file, or none.
//! This build also knows all it owns or none. A build that owns more kinds needs the record itself to say what its
//! writer knew (R8) before it can use these rules for them.
use crate::comments::Note;
use crate::editor::EditSession;
use crate::recovery_journal::{RecoveryPage, RecoveryRecord};
use lopdf::{Document, Object, ObjectId};

/// True when restoring `record` would drop a saved note or drawing on a page the record keeps, and nothing proves
/// that the user deleted it. A page the record does not keep was deleted as a page, which is always explicit: page
/// lists never depended on what the writer knew. `session` is the freshly opened source.
pub(crate) fn unexplained(session: &EditSession, record: &RecoveryRecord) -> bool {
    let (notes, drawings) = session.saved_annotations();
    let pages = &record.edit_state.pages;
    let missing = pages.iter().any(|page| {
        let source = page.source as usize;
        notes.get(source).into_iter().flatten().any(|note| !page.annotations.iter().any(|kept| kept.id == note.id))
            || drawings.get(source).into_iter().flatten().any(|drawing| !page.drawings.iter().any(|kept| kept.id == drawing.id))
    });
    if !missing { return false; }
    // The writer listed or changed an annotation in this file, so commenting was available and it knew them all.
    if pages.iter().any(|page| !page.annotations.is_empty() || page.has_v4_content()) { return false; }
    // An active record always differs from the plan its writer opened (no build marks an open document as saved),
    // so when the pages are untouched, the missing annotations are the change.
    if pages_untouched(pages, record.source_pages) { return false; }
    // Every build that writes records lists this file's annotations, so whichever wrote this one knew them.
    !released_builds_listed(&session.source, notes)
}

fn pages_untouched(pages: &[RecoveryPage], source_pages: u32) -> bool {
    pages.len() == source_pages as usize && pages.iter().enumerate().all(|(index, page)| page.source as usize == index && page.turns == 0 && page.crop.is_none())
}

/// Whether 0.3.0 and 0.3.1 (one reader, `comments::read` at those tags) accepted this source and listed exactly
/// `saved`. They read the file as lopdf resolves it, required every annotation to be a numbered note or highlight,
/// and knew no subject, dates, popup, indirect or empty `/Annots`, or Acrobat's quad order. Stricter than they were is
/// safe (a restore is refused); looser is not.
fn released_builds_listed(source: &[u8], saved: &[Vec<Note>]) -> bool {
    let Ok(document) = crate::pdf_load::load_unreconciled(source) else { return false };
    let Ok(owned) = crate::comments::read_owned(&document) else { return false };
    owned.foreign == 0 && owned.popups.is_empty() && owned.drawings.iter().all(Vec::is_empty) && owned.notes == saved
        && saved.iter().flatten().all(|note| crate::comments::number(&note.id).is_ok())
        && document.get_pages().into_values().all(|page| released_page_form(&document, page))
}

fn released_page_form(document: &Document, page: ObjectId) -> bool {
    let Ok(page) = document.get_dictionary(page) else { return false };
    let entries = match page.get(b"Annots") { Err(_) => return true, Ok(Object::Array(entries)) if !entries.is_empty() => entries, Ok(_) => return false };
    entries.iter().all(|entry| {
        let Ok(annotation) = entry.as_reference().and_then(|id| document.get_dictionary(id)) else { return false };
        if [b"Subj".as_slice(), b"M", b"CreationDate", b"Popup"].iter().any(|key| annotation.has(key)) { return false; }
        let Ok(quads) = annotation.get(b"QuadPoints") else { return true };
        let Some(points) = quads.as_array().ok().and_then(|values| values.iter().map(|value| value.as_float().ok()).collect::<Option<Vec<_>>>()) else { return false };
        // Lower left, lower right, upper right, upper left.
        points.chunks(8).all(|corner| corner.len() == 8 && corner[0] == corner[6] && corner[1] == corner[3] && corner[2] == corner[4] && corner[5] == corner[7])
    })
}
