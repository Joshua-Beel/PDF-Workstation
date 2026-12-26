//! A saved note, drawing, shape or text box missing from a recovery record (SM7 N5): what 0.3.x wrote, and what restore may do with it.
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

fn app_shape(value: u8) -> crate::annotation_shape_plan::AppShape {
    crate::annotation_shape_plan::AppShape { id: format!("7a1f0a52-1b7e-4c33-8a2b-0123456789{value:02x}"), shape: crate::annotation_shapes::tests::square(), created: "D:20261225120000Z".into(), modified: "D:20261225120000Z".into() }
}
/// The sample saved by this build with one note, one drawing and two shapes on page 0.
fn saved_with_shapes() -> Vec<u8> {
    let mut session = EditSession::new(welcome(), 6);
    let mut next = session.plan.clone(); next[0].notes = vec![note(1)]; next[0].drawings = vec![crate::comments::drawing_tests::drawing(1, 3)]; next[0].shapes = vec![app_shape(1), app_shape(2)]; session.commit_comments(next);
    session.export(None).unwrap()
}

/// SM7 delete-after-reopen R8, required test 8: the record names a deleted saved shape and restores it deleted, alone
/// and beside page edits; an older reader refuses such a record; and without the statement the restore is refused.
#[test]
fn a_deleted_or_changed_saved_shape_restores_as_it_was_and_older_readers_refuse_the_record() {
    let source = saved_with_shapes();
    type Change = fn(&mut Vec<PageSpec>);
    let changes: [(&str, Change); 7] = [
        ("one shape", |plan| { plan[0].shapes.remove(0); }),
        ("every shape", |plan| plan[0].shapes.clear()),
        ("everything", |plan| { plan[0].notes.clear(); plan[0].drawings.clear(); plan[0].shapes.clear(); }),
        ("a shape beside a rotation", |plan| { plan[0].shapes.remove(1); plan[0].turns = 1; }),
        ("a shape beside a deleted page", |plan| { plan[0].shapes.remove(1); plan.remove(5); }),
        ("a changed shape", |plan| { plan[0].shapes[0].shape.stroke = vec![0.0, 0.0, 1.0]; plan[0].shapes[0].modified = "D:20261225130000Z".into(); }),
        ("a note, with the shapes kept", |plan| plan[0].notes.clear()),
    ];
    for (label, change) in changes {
        let mut session = EditSession::new(source.clone(), 6);
        assert_eq!(session.plan[0].shapes.len(), 2);
        let mut next = session.plan.clone(); change(&mut next); session.commit_comments(next);
        let record = journaled(&session);
        let gone: Vec<&str> = EditSession::new(source.clone(), 6).plan[0].shapes.iter().filter(|shape| !session.plan[0].shapes.iter().any(|kept| kept.id == shape.id)).map(|shape| shape.id.as_str()).collect::<Vec<_>>().iter().map(|id| if *id == app_shape(1).id { "7a1f0a52-1b7e-4c33-8a2b-012345678901" } else { "7a1f0a52-1b7e-4c33-8a2b-012345678902" }).collect();
        for id in &gone { assert!(record.edit_state.pages[0].deleted.iter().any(|deleted| deleted == id), "{label}: the record names {id}"); }
        assert_eq!(restored(&source, &record).unwrap().plan, session.plan, "{label}");
        let frame = encode_recovery(&record).unwrap();
        assert!(u16::from_le_bytes([frame[8], frame[9]]) > 2, "{label}: 0.3.x reads only version 2");
        if !gone.is_empty() {
            let mut silent = record.clone(); silent.edit_state.pages[0].deleted.retain(|id| !gone.contains(&id.as_str()));
            assert_eq!(restored(&source, &silent).err().as_deref(), Some(crate::recovery_store::UNRESTORABLE_RECORD_NOTICE), "{label}: never dropped silently");
        }
    }
    // The delete survives an undo and redo, and a restored delete can be undone in no other way than reopening.
    let mut session = EditSession::new(source.clone(), 6);
    let next = session.proposed_shape_delete(&app_shape(1).id).unwrap(); session.commit_comments(next);
    let back = restored(&source, &journaled(&session)).unwrap();
    assert!(!back.export(None).unwrap().windows(36).any(|window| window == app_shape(1).id.as_bytes()));
}

/// Required test 8: a 0.3.1 record with only a rotation, on a file with saved notes, drawings and shapes, loses none
/// of them silently.
#[test]
fn a_released_rotation_record_never_drops_saved_shapes() {
    let mut shapes_only = EditSession::new(welcome(), 6);
    let mut next = shapes_only.plan.clone(); next[0].shapes = vec![app_shape(1)]; shapes_only.commit_comments(next);
    for source in [saved_with_shapes(), shapes_only.export(None).unwrap()] {
        let (_, record) = released_rotation(&source);
        assert!(!EditSession::new(source.clone(), 6).plan[0].shapes.is_empty());
        assert_eq!(restored(&source, &record).err().as_deref(), Some(crate::recovery_store::UNRESTORABLE_RECORD_NOTICE));
    }
}

/// R8: a record of a build that did not own saved shapes can hold a patch to one. It is refused whole: without the
/// shape because it does not name it, and with it because a patch never changes one of the app's own.
#[test]
fn a_record_with_a_patch_to_a_shape_that_is_now_the_apps_is_refused() {
    let source = saved_with_shapes();
    let document = Document::load_mem(&source).unwrap();
    let object = entries(&document, document.get_pages()[&1]).iter().map(|entry| entry.as_reference().unwrap()).find(|id| document.get_dictionary(*id).unwrap().get(b"Subtype").unwrap().as_name().unwrap() == b"Square").unwrap();
    let mut session = EditSession::new(source.clone(), 6);
    session.apply(crate::editor::PageEdit::Rotate { pages: vec![1], clockwise: true }).unwrap();
    let mut record = journaled(&session);
    let rect = session.plan[0].shapes[0].shape.rect;
    record.edit_state.pages[0].patches = vec![crate::recovery_journal::RecoveryPatch { number: object.0, generation: object.1, subtype: crate::recovery_journal::RecoveryPatchSubtype::Square, before: recovery_rect(rect), dx: 5.0, dy: 0.0, stroke: None, interior: None, width: None, endings: None, modified: "D:20261225120000Z".into() }];
    assert_eq!(restored(&source, &record).err().unwrap(), crate::annotation_shape_survey::APP_OWNED.text);
    record.edit_state.pages[0].shapes.clear();
    assert_eq!(restored(&source, &record).err().unwrap(), crate::recovery_store::UNRESTORABLE_RECORD_NOTICE);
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
        assert_eq!(restored(&source, &record).err().as_deref(), Some(crate::recovery_store::UNRESTORABLE_RECORD_NOTICE), "{label}");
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
    // This build, in files 0.3.1 refused: the record names what the user deleted.
    let source = with_link(&saved(vec![note(1), highlight(2)], vec![drawing()]));
    let mut session = EditSession::new(source.clone(), 6);
    let mut next = session.plan.clone(); next[0].notes.remove(0); next[0].drawings.clear(); next[0].turns = 1; session.commit_comments(next);
    assert_eq!(restored(&source, &journaled(&session)).unwrap().plan, session.plan);
    // The same with nothing left to list.
    let mut session = EditSession::new(source.clone(), 6);
    let mut next = session.plan.clone(); next[0].notes.clear(); next[0].drawings.clear(); session.commit_comments(next);
    assert_eq!(restored(&source, &journaled(&session)).unwrap().plan, session.plan);
    // A deleted page takes its annotations with it, whoever wrote the record.
    let identity = recovery_source_identity(&source).unwrap();
    let frame = released_frame(identity, 1, &(1..6).map(|page| released_page(page, 0)).collect::<Vec<_>>());
    assert_eq!(restored(&source, &decode_recovery(&frame, identity, None, 0).unwrap()).unwrap().plan.len(), 5);
}

/// The same edit, a rotation, with and without the user having deleted the note: this build's record says so and
/// restores; 0.3.1's could not and is refused.
#[test]
fn this_builds_deletion_is_told_apart_from_a_released_blind_record() {
    let source = with_link(&released_form(&saved(vec![note(1)], Vec::new())));
    let mut session = EditSession::new(source.clone(), 6);
    let mut next = session.plan.clone(); next[0].notes.clear(); next[0].turns = 1; session.commit_comments(next);
    let (_, blind) = released_rotation(&source);
    let own = journaled(&session);
    assert_eq!(own.edit_state.pages[0].deleted, [crate::comments::id(1)]);
    assert_eq!(restored(&source, &own).unwrap().plan, session.plan);
    let mut undeclared = own.clone(); undeclared.edit_state.pages[0].deleted.clear(); assert_eq!(undeclared, blind, "nothing else differs");
    assert_eq!(restored(&source, &blind).err().unwrap(), crate::recovery_store::UNRESTORABLE_RECORD_NOTICE);
}

/// Too little memory to read the source again says nothing about the record: restore asks to try again.
#[test]
fn low_memory_is_not_an_unexplained_absence() {
    for (source, restores) in [(released_form(&saved(vec![note(1), highlight(2)], Vec::new())), true), (blind_release().0, false)] {
        let (_, record) = released_rotation(&source);
        let bytes = crate::editor::SourceBytes::from(source.clone());
        let mut session = EditSession::opened(bytes.clone(), crate::pdf_load::load_for_open(&bytes).unwrap(), 6, None);
        let before = session.plan.clone();
        let short = crate::load_budget::lowered::no_memory_left_once_open(&source);
        let error = restore_recovery_session(&mut session, &record).unwrap_err();
        assert_eq!((session.plan, session.revision), (before, 0), "a refused restore changes nothing");
        assert!(error.starts_with("There is not enough memory right now"), "{error}");
        drop(short);
        assert_eq!(restored(&source, &record).is_ok(), restores);
    }
}

/// Each form 0.3.1 refused must not count as one it listed.
#[test]
fn sources_the_released_build_refused_are_not_taken_as_listed() {
    let base = released_form(&saved(vec![note(1), highlight(2)], Vec::new()));
    let set = |key: &'static str, value: Object| altered(&base, |document, page| { let id = entries(document, page)[0].as_reference().unwrap(); document.get_dictionary_mut(id).unwrap().set(key, value); });
    let empty_other_page = altered(&base, |document, _| { let second = document.get_pages()[&2]; document.get_dictionary_mut(second).unwrap().set("Annots", Vec::<Object>::new()); });
    let indirect = altered(&base, |document, page| { let all = entries(document, page); let id = document.add_object(Object::Array(all)); document.get_dictionary_mut(page).unwrap().set("Annots", Object::Reference(id)); });
    let date = || Object::string_literal("D:20261205120000Z");
    let popups = altered(&saved(vec![note(1)], Vec::new()), |document, page| for entry in entries(document, page) { document.get_dictionary_mut(entry.as_reference().unwrap()).unwrap().remove(b"Subj"); });
    let acrobat_quads = altered(&base, |document, page| {
        let id = entries(document, page)[1].as_reference().unwrap(); let q = HIGHLIGHT;
        document.get_dictionary_mut(id).unwrap().set("QuadPoints", [q.left, q.top, q.right, q.top, q.left, q.bottom, q.right, q.bottom].into_iter().map(Object::Real).collect::<Vec<_>>());
    });
    assert_eq!(listed_by_release(&base).unwrap()[0], [crate::comments::id(1), crate::comments::highlight_id(2)]);
    for (label, source) in [
        ("this build's own form", saved(vec![note(1), highlight(2)], Vec::new())),
        ("a subject", set("Subj", Object::string_literal("Sticky Note"))),
        ("an indirect array", indirect),
        ("an empty array on another page", empty_other_page),
        ("a link", with_link(&base)),
        ("a creation date", set("CreationDate", date())),
        ("a modification date", set("M", date())),
        ("a popup", popups),
        ("Acrobat's quad order", acrobat_quads),
        ("a UUID name", set("NM", Object::string_literal("5c1f0a52-1b7e-4c33-8a2b-0123456789ab"))),
    ] {
        assert!(listed_by_release(&source).is_none(), "{label}");
        assert!(!EditSession::new(source.clone(), 6).plan[0].notes.is_empty(), "{label}: owned here");
        let (_, record) = released_rotation(&source);
        assert_eq!(restored(&source, &record).err().as_deref(), Some(crate::recovery_store::UNRESTORABLE_RECORD_NOTICE), "{label}");
    }
}

/// Code review P1 on `f02a125`: a file this build saved is never in 0.3.1's form, so the record itself has to say
/// that the user deleted the last saved annotation, whatever else changed.
#[test]
fn deleting_the_last_saved_annotation_beside_a_page_edit_still_restores() {
    let mut refused = Vec::new();
    for (label, source) in [
        ("a note", saved(vec![note(1)], Vec::new())),
        ("a highlight", saved(vec![highlight(2)], Vec::new())),
        ("a drawing", saved(Vec::new(), vec![crate::comments::drawing_tests::drawing(1, 3)])),
    ] {
        for (edit, change) in [
            ("rotate", (|plan: &mut Vec<PageSpec>| plan[0].turns = 1) as fn(&mut Vec<PageSpec>)),
            ("crop", |plan| plan[3].crop = Some(HIGHLIGHT)),
            ("move", |plan| plan.swap(1, 4)),
            ("delete a page", |plan| { plan.remove(5); }),
            ("nothing", |_| ()),
        ] {
            let mut session = EditSession::new(source.clone(), 6);
            let mut next = session.plan.clone(); next[0].notes.clear(); next[0].drawings.clear(); change(&mut next); session.commit_comments(next);
            match restored(&source, &journaled(&session)) {
                Ok(back) => assert_eq!(back.plan, session.plan, "{label}, {edit}"),
                Err(_) => refused.push(format!("{label}, {edit}")),
            }
        }
    }
    assert_eq!(refused, Vec::<String>::new());
}

/// What the frozen 0.3.1 reader lists in `source`, by page.
fn listed_by_release(source: &[u8]) -> Option<Vec<Vec<String>>> { crate::released_notes::read(&crate::pdf_load::load_unreconciled(source).unwrap()).ok() }

/// SM7 N1 (F0-6): 0.3.1 refused whole documents that later builds will comment on. The question is what 0.3.1 did,
/// so the answer must not change with the current reader.
#[test]
fn documents_the_released_build_refused_stay_refused() {
    let base = released_form(&saved(vec![note(1)], Vec::new()));
    let catalog = |key: &str| altered(&base, |document, _| { let id = document.trailer.get(b"Root").unwrap().as_reference().unwrap(); let value = document.add_object(dictionary! {}); document.get_dictionary_mut(id).unwrap().set(key, Object::Reference(value)); });
    assert!(listed_by_release(&base).is_some());
    for key in ["AcroForm", "StructTreeRoot", "PageLabels", "Threads", "Perms"] { assert!(listed_by_release(&catalog(key)).is_none(), "{key}"); }
    assert!(listed_by_release(&altered(&base, |document, _| { document.add_object(dictionary! { "Type" => "Sig" }); })).is_none(), "a signature");
}

/// SM7 N1 (F0-6): this build comments on an empty form shell, but 0.3.1 did not and recorded no notes for one. Its
/// rotation must not drop the saved note.
#[test]
fn a_released_record_for_a_form_shell_never_drops_a_saved_note() {
    let source = altered(&released_form(&saved(vec![note(1)], Vec::new())), |document, _| { document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => Vec::<Object>::new() }); });
    let (frame, record) = released_rotation(&source);
    assert_eq!(EditSession::new(source.clone(), 6).plan[0].notes.len(), 1, "this build lists the note");
    assert_eq!(restored(&source, &record).err().as_deref(), Some(crate::recovery_store::UNRESTORABLE_RECORD_NOTICE));
    assert_eq!(encode_recovery(&record).unwrap(), frame, "the record is kept byte for byte");
}

/// Condition 13 of the tagged ruling: this build comments on a tagged file, but 0.3.1, and every build before that
/// change, refused it and recorded no notes. A rotation made there must not drop the saved note.
#[test]
fn a_record_from_a_build_that_refused_tagged_files_never_drops_a_saved_note() {
    let tagged = |bytes: &[u8]| altered(bytes, |document, _| { let tree = document.add_object(dictionary! { "Type" => "StructTreeRoot" }); document.catalog_mut().unwrap().set("StructTreeRoot", tree); });
    let kept = |source: &[u8], record: &RecoveryRecord, build: &str| {
        let frame = encode_recovery(record).unwrap();
        assert_eq!(EditSession::new(source.to_vec(), 6).plan[0].notes.len(), 1, "{build}: this build lists the note");
        assert_eq!(restored(source, record).err().as_deref(), Some(crate::recovery_store::UNRESTORABLE_RECORD_NOTICE), "{build}");
        assert_eq!(encode_recovery(record).unwrap(), frame, "{build}: the record is kept byte for byte");
    };
    let source = tagged(&released_form(&saved(vec![note(1)], Vec::new())));
    kept(&source, &released_rotation(&source).1, "0.3.1");
    // The last build before the change: its own code, on a file it still refuses for another reason.
    let source = tagged(&saved(vec![note(1)], Vec::new()));
    let mut refused = EditSession::new(altered(&source, |document, _| { document.catalog_mut().unwrap().set("Threads", Vec::<Object>::new()); }), 6);
    assert!(refused.comments_reason().is_some() && refused.plan[0].notes.is_empty());
    refused.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
    let identity = recovery_source_identity(&source).unwrap();
    let record = decode_recovery(&encode_recovery(&recovery_record(&refused, identity, 1, 0, 6).unwrap()).unwrap(), identity, None, 0).unwrap();
    kept(&source, &record, "the last build before");
    // A record of this build, which knew the note, restores with it.
    let mut session = EditSession::new(source.clone(), 6);
    session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
    assert_eq!(restored(&source, &journaled(&session)).unwrap().plan, session.plan);
}

/// The frozen reader stands alone: calling any current code, or a changed copy, fails here.
#[test]
fn the_released_reader_is_frozen() {
    let code = include_str!("released_notes.rs").replace("\r\n", "\n");
    let code = code.split_once("\nuse lopdf::").unwrap().1;
    assert!(!code.contains("crate::") && !code.contains("super::"), "the released reader uses current code");
    assert_eq!(format!("{:x}", Sha256::digest(code.as_bytes())), "00d68ba214458d3a28b8167cad8034e9ab8fb1e4ac496d5d8cd2c38f714391e5", "the released reader changed: it answers what 0.3.1 did, so it must not");
    let rule = include_str!("recovery_absence.rs");
    assert!(rule.contains("crate::released_notes::read(") && !rule.contains("comments::read"), "the rule must ask the frozen reader");
}

/// A record with newer content that leaves a saved annotation out without naming it came from a build that did not
/// know that annotation (SM7 R8), so listing another one proves nothing.
#[test]
fn a_newer_record_must_name_what_it_leaves_out() {
    let source = saved(vec![note(1), highlight(2)], vec![crate::comments::drawing_tests::drawing(1, 3)]);
    let mut session = EditSession::new(source.clone(), 6);
    let mut next = session.plan.clone(); next[0].notes.clear(); next[0].turns = 1; session.commit_comments(next);
    let mut record = journaled(&session); assert!(restored(&source, &record).is_ok());
    record.edit_state.pages[0].deleted.pop();
    assert_eq!(restored(&source, &record).err().unwrap(), crate::recovery_store::UNRESTORABLE_RECORD_NOTICE);
}

/// SM7 W18: the same for a record with text boxes (version 5). It restores when it names the deleted note, and refuses
/// when it leaves a saved annotation, a saved text box included (W12), out without naming it.
#[test]
fn a_record_with_text_boxes_must_name_what_it_leaves_out() {
    let base = saved(vec![note(1), highlight(2)], Vec::new());
    let mut session = EditSession::new(base, 6);
    let next = session.proposed_text_box(0, crate::annotation_freetext_plan::tests::plain("Saved box")).unwrap(); session.commit_comments(next);
    let source = session.export(None).unwrap();
    let mut session = EditSession::new(source.clone(), 6);
    let kept = session.plan[0].text_boxes[0].clone();
    let next = session.proposed_text_box(0, crate::annotation_freetext_plan::tests::plain("New box")).unwrap(); session.commit_comments(next);
    assert_eq!(restored(&source, &journaled(&session)).unwrap().plan, session.plan, "nothing is missing");
    let mut next = session.plan.clone(); next[0].notes.remove(0); session.commit_comments(next);
    let mut record = journaled(&session);
    assert_eq!(record.edit_state.pages[0].deleted, [crate::comments::id(1)]);
    assert_eq!(restored(&source, &record).unwrap().plan, session.plan);
    record.edit_state.pages[0].deleted.clear();
    assert_eq!(restored(&source, &record).err().unwrap(), crate::recovery_store::UNRESTORABLE_RECORD_NOTICE);
    // The saved text box: deleted, changed, left out by a build that never listed it, and patched as another app's.
    let mut session = EditSession::new(source.clone(), 6);
    let next = session.proposed_text_box_update(&kept.id, crate::annotation_freetext_plan::tests::plain("Changed")).unwrap(); session.commit_comments(next);
    assert_eq!(restored(&source, &journaled(&session)).unwrap().plan, session.plan);
    let next = session.proposed_text_box_delete(&kept.id).unwrap(); session.commit_comments(next);
    let mut silent = journaled(&session);
    assert_eq!(silent.edit_state.pages[0].deleted, [kept.id.clone()]);
    assert_eq!(restored(&source, &silent).unwrap().plan, session.plan);
    let frame = encode_recovery(&silent).unwrap();
    assert!(u16::from_le_bytes([frame[8], frame[9]]) > 2, "0.3.x refuses it");
    silent.edit_state.pages[0].deleted.clear();
    assert_eq!(restored(&source, &silent).err().unwrap(), crate::recovery_store::UNRESTORABLE_RECORD_NOTICE);
    let document = Document::load_mem(&source).unwrap();
    let object = entries(&document, document.get_pages()[&1]).iter().map(|entry| entry.as_reference().unwrap()).find(|id| document.get_dictionary(*id).unwrap().get(b"Subtype").unwrap().as_name().unwrap() == b"FreeText").unwrap();
    let mut turned = EditSession::new(source.clone(), 6);
    turned.apply(crate::editor::PageEdit::Rotate { pages: vec![1], clockwise: true }).unwrap();
    let mut patched = journaled(&turned);
    patched.edit_state.pages[0].text_patches = vec![crate::recovery_journal::RecoveryTextPatch { number: object.0, generation: object.1, before: recovery_rect(kept.freetext.rect), source_text: None, dx: 5.0, dy: 0.0, fill: None, text_colour: None, text: None, modified: "D:20261225120000Z".into() }];
    assert_eq!(restored(&source, &patched).err().unwrap(), crate::annotation_shape_survey::APP_OWNED.text);
    // Text boxes alone must not read as content an older build could have written.
    assert!(crate::recovery_journal::released_content(&crate::recovery_journal::RecoveryEditState { pages: vec![crate::recovery_journal::RecoveryPage::default()], marks: None, ..Default::default() }));
    assert!(!crate::recovery_journal::released_content(&crate::recovery_journal::RecoveryEditState { pages: vec![crate::recovery_journal::RecoveryPage { text_boxes: record.edit_state.pages[0].text_boxes.clone(), ..Default::default() }], marks: None, ..Default::default() }));
}
