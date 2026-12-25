//! A saved note or drawing missing from a recovery record (SM7 N5): what 0.3.x wrote, and what restore may do with it.
use super::*;
use crate::comments::{AnnotationKind, AppDrawing, Note};
use crate::recovery_journal::{decode_recovery, encode_recovery, RecoveryRecord, SourceIdentity};
use lopdf::{dictionary, Document, Object};

const NOTE: CropBox = CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 };
const HIGHLIGHT: CropBox = CropBox { left: 100.0, bottom: 200.0, right: 180.0, top: 220.0 };

fn welcome() -> Vec<u8> { std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }
fn note(value: u64) -> Note { Note { id: crate::comments::id(value), rect: NOTE, contents: format!("Saved note {value}"), kind: AnnotationKind::Note, quads: None, created: None, modified: None } }
fn highlight(value: u64) -> Note { Note { id: crate::comments::highlight_id(value), rect: HIGHLIGHT, contents: String::new(), kind: AnnotationKind::Highlight, quads: None, created: None, modified: None } }

/// The sample saved by this build with `notes` and `drawings` on page 0.
fn saved(notes: Vec<Note>, drawings: Vec<AppDrawing>) -> Vec<u8> {
    let mut session = EditSession::new(welcome(), 6);
    let mut next = session.plan.clone(); next[0].notes = notes; next[0].drawings = drawings; session.commit_comments(next);
    session.export(None).unwrap()
}
fn altered(bytes: &[u8], change: impl FnOnce(&mut Document, lopdf::ObjectId)) -> Vec<u8> {
    let mut document = Document::load_mem(bytes).unwrap(); let page = document.get_pages()[&1];
    change(&mut document, page);
    let mut output = Vec::new(); document.save_to(&mut output).unwrap(); output
}
fn entries(document: &Document, page: lopdf::ObjectId) -> Vec<Object> { crate::comments::page_annots(document, page).unwrap().unwrap().1.to_vec() }
/// The same notes in the form 0.3.1 wrote: no subject and no popup, and quads in its corner order.
fn released_form(bytes: &[u8]) -> Vec<u8> {
    altered(bytes, |document, page| {
        let mut kept = Vec::new();
        for entry in entries(document, page) {
            let id = entry.as_reference().unwrap();
            if document.get_dictionary(id).unwrap().get(b"Subtype").unwrap().as_name().unwrap() == b"Popup" { document.objects.remove(&id); continue; }
            let annotation = document.get_dictionary_mut(id).unwrap();
            annotation.remove(b"Subj"); annotation.remove(b"Popup");
            if annotation.has(b"QuadPoints") { annotation.set("QuadPoints", [HIGHLIGHT.left, HIGHLIGHT.bottom, HIGHLIGHT.right, HIGHLIGHT.bottom, HIGHLIGHT.right, HIGHLIGHT.top, HIGHLIGHT.left, HIGHLIGHT.top].into_iter().map(Object::Real).collect::<Vec<_>>()); }
            kept.push(entry);
        }
        document.get_dictionary_mut(page).unwrap().set("Annots", kept);
    })
}
/// Another app's link beside the saved notes: 0.3.1 refused to comment on the whole file and listed none of them.
fn with_link(bytes: &[u8]) -> Vec<u8> {
    altered(bytes, |document, page| {
        let link = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![10.into(), 10.into(), 60.into(), 30.into()], "Border" => vec![0.into(), 0.into(), 0.into()] });
        let mut all = entries(document, page); all.push(Object::Reference(link)); document.get_dictionary_mut(page).unwrap().set("Annots", all);
    })
}
/// The bytes 0.3.1's `encode_recovery` publishes for `pages` (its JSON text), built here field by field from that
/// tag's code so that this build's encoder is not trusted to imitate it.
fn released_frame(source: SourceIdentity, revision: u64, pages: &[String]) -> Vec<u8> {
    let payload = format!("{{\"pages\":[{}]}}", pages.join(","));
    let mut frame = b"SMACREC\0".to_vec();
    frame.extend(2u16.to_le_bytes()); frame.extend(1u64.to_le_bytes()); frame.extend(revision.to_le_bytes()); frame.extend(0u32.to_le_bytes()); frame.extend(6u32.to_le_bytes());
    frame.extend(source.bytes.to_le_bytes()); frame.extend(source.sha256); frame.extend((payload.len() as u32).to_le_bytes()); frame.extend(payload.as_bytes());
    let digest = Sha256::digest(&frame); frame.extend(digest); frame
}
fn released_page(source: usize, turns: u8) -> String { format!("{{\"source\":{source},\"turns\":{turns},\"crop\":null,\"annotations\":[]}}") }
/// 0.3.1's record after rotating page 1 of a file it listed no annotations for.
fn released_rotation(source: &[u8]) -> (Vec<u8>, RecoveryRecord) {
    let identity = recovery_source_identity(source).unwrap();
    let frame = released_frame(identity, 1, &(0..6).map(|page| released_page(page, u8::from(page == 0))).collect::<Vec<_>>());
    let record = decode_recovery(&frame, identity, None, 0).unwrap();
    assert_eq!(encode_recovery(&record).unwrap(), frame, "this build writes the same bytes for the same content");
    (frame, record)
}
/// A source with one saved note beside a link, 0.3.1's record for it, and that record decoded.
pub(super) fn blind_release() -> (Vec<u8>, Vec<u8>, RecoveryRecord) {
    let source = with_link(&released_form(&saved(vec![note(1)], Vec::new())));
    let (frame, record) = released_rotation(&source); (source, frame, record)
}
/// The record this build journals for `session`, through its bytes.
fn journaled(session: &EditSession) -> RecoveryRecord {
    let identity = recovery_source_identity(&session.source).unwrap();
    decode_recovery(&encode_recovery(&recovery_record(session, identity, 1, 0, 6).unwrap()).unwrap(), identity, None, 0).unwrap()
}
fn restored(source: &[u8], record: &RecoveryRecord) -> Result<EditSession, String> {
    let mut session = EditSession::new(source.to_vec(), 6); let before = session.plan.clone();
    match restore_recovery_session(&mut session, record) {
        Ok(()) => Ok(session),
        Err(error) => { assert_eq!((session.plan, session.revision), (before, 0), "a refused restore changes nothing"); Err(error) }
    }
}

/// N5: 0.3.1 rotates a page of a file it will not comment on, and crashes. Its record lists no annotations, but
/// nobody deleted any, so restoring it must not drop the saved note, highlight or drawing.
#[test]
fn a_released_record_that_listed_no_annotations_never_drops_saved_ones() {
    let drawing = || crate::comments::drawing_tests::drawing(1, 3);
    for (label, source) in [
        ("a note beside a link", with_link(&released_form(&saved(vec![note(1), highlight(2)], Vec::new())))),
        ("a drawing", saved(Vec::new(), vec![drawing()])),
        ("a note beside a drawing", saved(vec![note(1)], vec![drawing()])),
    ] {
        let (_, record) = released_rotation(&source);
        let opened = EditSession::new(source.clone(), 6);
        assert!(!opened.plan[0].notes.is_empty() || !opened.plan[0].drawings.is_empty(), "{label}: this build owns the saved annotations");
        match restored(&source, &record) {
            Ok(session) => assert_eq!((&session.plan[0].notes, &session.plan[0].drawings), (&opened.plan[0].notes, &opened.plan[0].drawings), "{label}: saved annotations were silently deleted"),
            Err(error) => assert_eq!(error, crate::recovery_store::UNRESTORABLE_RECORD_NOTICE, "{label}"),
        }
    }
}

/// Where the record or the source proves its writer knew the saved annotations, a missing one is a deletion.
#[test]
fn deletions_whose_writer_knew_the_saved_annotations_still_restore() {
    let drawing = || crate::comments::drawing_tests::drawing(1, 3);
    // 0.3.1's own files: it listed every note, so its empty lists beside a rotation are deletions.
    let source = released_form(&saved(vec![note(1), highlight(2)], Vec::new()));
    assert_eq!(EditSession::new(source.clone(), 6).plan[0].notes.len(), 2);
    let (_, record) = released_rotation(&source);
    let session = restored(&source, &record).unwrap();
    assert!(session.plan[0].notes.is_empty()); assert_eq!(session.plan[0].turns, 1);
    // This build, in files 0.3.1 refused: another annotation is still listed, so the missing one was deleted.
    let source = with_link(&saved(vec![note(1), highlight(2)], vec![drawing()]));
    let mut session = EditSession::new(source.clone(), 6);
    let mut next = session.plan.clone(); next[0].notes.remove(0); next[0].drawings.clear(); next[0].turns = 1; session.commit_comments(next);
    assert_eq!(restored(&source, &journaled(&session)).unwrap().plan, session.plan);
    // Nothing is listed, but the pages are untouched, so the deletions are the edit.
    let mut session = EditSession::new(source.clone(), 6);
    let mut next = session.plan.clone(); next[0].notes.clear(); next[0].drawings.clear(); session.commit_comments(next);
    assert_eq!(restored(&source, &journaled(&session)).unwrap().plan, session.plan);
    // A deleted page takes its annotations with it, whoever wrote the record.
    let identity = recovery_source_identity(&source).unwrap();
    let frame = released_frame(identity, 1, &(1..6).map(|page| released_page(page, 0)).collect::<Vec<_>>());
    assert_eq!(restored(&source, &decode_recovery(&frame, identity, None, 0).unwrap()).unwrap().plan.len(), 5);
}

/// The limit of what a record says: this build deleting everything it owns and also changing a page writes the same
/// bytes as 0.3.1 changing that page blind. Such a record is refused, never guessed at.
#[test]
fn a_deletion_that_looks_like_a_released_blind_record_is_refused() {
    let source = with_link(&released_form(&saved(vec![note(1)], Vec::new())));
    let mut session = EditSession::new(source.clone(), 6);
    let mut next = session.plan.clone(); next[0].notes.clear(); next[0].turns = 1; session.commit_comments(next);
    let (_, blind) = released_rotation(&source);
    assert_eq!(journaled(&session), blind);
    assert_eq!(restored(&source, &blind).err().unwrap(), crate::recovery_store::UNRESTORABLE_RECORD_NOTICE);
}

/// Each form 0.3.1 refused must not count as one it listed.
#[test]
fn sources_the_released_build_refused_are_not_taken_as_listed() {
    let base = released_form(&saved(vec![note(1), highlight(2)], Vec::new()));
    let set = |key: &'static str, value: Object| altered(&base, |document, page| { let id = entries(document, page)[0].as_reference().unwrap(); document.get_dictionary_mut(id).unwrap().set(key, value); });
    let empty_other_page = altered(&base, |document, _| { let second = document.get_pages()[&2]; document.get_dictionary_mut(second).unwrap().set("Annots", Vec::<Object>::new()); });
    let indirect = altered(&base, |document, page| { let all = entries(document, page); let id = document.add_object(Object::Array(all)); document.get_dictionary_mut(page).unwrap().set("Annots", Object::Reference(id)); });
    for (label, source) in [
        ("this build's own form", saved(vec![note(1), highlight(2)], Vec::new())),
        ("a subject", set("Subj", Object::string_literal("Sticky Note"))),
        ("an indirect array", indirect),
        ("an empty array on another page", empty_other_page),
        ("a link", with_link(&base)),
    ] {
        assert!(!EditSession::new(source.clone(), 6).plan[0].notes.is_empty(), "{label}: owned here");
        let (_, record) = released_rotation(&source);
        assert_eq!(restored(&source, &record).err().as_deref(), Some(crate::recovery_store::UNRESTORABLE_RECORD_NOTICE), "{label}");
    }
}
