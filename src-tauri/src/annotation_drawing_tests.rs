//! The app's own drawings in the editing plan (SM3 P2-7b; SM7 ruling `sm7-ruling-annot-p2-7b-wiring.md`, B1, B2
//! and B7): the plan caps, the writer and the drawing-only page. Included from `comments.rs` tests.
use super::*;
use crate::editor::{EditSession, PageSpec};
use lopdf::Document;

const CREATED: &str = "D:20261206120000Z";
const MODIFIED: &str = "D:20261206130000Z";

fn sample() -> Vec<u8> { std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }

/// A drawing with `strokes` strokes of `points` points each, all on the page.
pub(crate) fn drawing(strokes: usize, points: usize) -> AppDrawing {
    let strokes = (0..strokes).map(|stroke| (0..points).map(|point| (50.0 + (point % 400) as f32, 100.0 + (stroke % 600) as f32)).collect()).collect();
    AppDrawing { id: new_id().unwrap(), ink: Ink { strokes, width: 2.0, color: [1.0, 0.0, 0.0], opacity: 1.0 }, created: CREATED.into(), modified: MODIFIED.into() }
}

fn plan(pages: usize) -> Vec<PageSpec> { (0..pages).map(|source| PageSpec { source, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() }).collect() }

fn note(value: u64) -> Note {
    Note { quads: None, created: None, modified: None, id: if value % 2 == 0 { highlight_id(value) } else { id(value) }, kind: if value % 2 == 0 { AnnotationKind::Highlight } else { AnnotationKind::Note }, rect: crate::editor::CropBox { left: 10.0, bottom: 10.0, right: 20.0, top: 20.0 }, contents: "x".into() }
}

/// B2: notes, highlights and drawings share the 1,000-object count (the journal's `MAX_APP_OBJECTS`).
#[test]
fn a_thousand_mixed_objects_pass_and_one_more_of_either_kind_refuses() {
    let mut mixed = plan(2);
    mixed[0].notes = (1..=600).map(note).collect();
    mixed[1].drawings = (0..400).map(|_| drawing(1, 1)).collect();
    validate_plan(&mixed).unwrap();
    let mut extra_note = mixed.clone(); extra_note[1].notes.push(note(601));
    assert!(validate_plan(&extra_note).unwrap_err().contains("1,000"));
    let mut extra_drawing = mixed.clone(); extra_drawing[0].drawings.push(drawing(1, 1));
    assert!(validate_plan(&extra_drawing).unwrap_err().contains("1,000"));
    assert_eq!(MAX_NOTES, crate::recovery_journal::MAX_APP_OBJECTS);
}

/// B2 and the code-review P3 on `a7235a5`: the document point budget is one running total, checked, exactly the
/// journal's `MAX_RECORD_POINTS`. 2,097,152 points pass and one more refuses, whichever drawing carries it.
#[test]
fn drawing_points_share_one_document_total_up_to_the_journal_record_budget() {
    assert_eq!(MAX_INK_DOCUMENT_POINTS, crate::recovery_journal::MAX_RECORD_POINTS);
    let mut full = plan(2);
    full[0].drawings = (0..8).map(|_| drawing(128, 1_024)).collect();
    full[1].drawings = (0..7).map(|_| drawing(128, 1_024)).chain([drawing(127, 1_024), drawing(1, 1_024)]).collect();
    assert_eq!(full.iter().flat_map(|page| &page.drawings).map(|drawing| drawing.ink.strokes.iter().map(Vec::len).sum::<usize>()).sum::<usize>(), MAX_INK_DOCUMENT_POINTS);
    validate_plan(&full).unwrap();
    let mut over = full.clone(); over[1].drawings.push(drawing(1, 1));
    assert!(validate_plan(&over).unwrap_err().contains("2,097,152"));
    let mut over = full; over[1].drawings[8].ink.strokes[0].push((60.0, 100.0));
    validate_ink(&over[1].drawings[8].ink).unwrap();
    assert!(validate_plan(&over).unwrap_err().contains("2,097,152"), "one extra point on an existing stroke counts too");
    // Shapes join the same total in P2-10 8b: drawing points and shape vertices are added to one counter, and an
    // overflowing count is refused, not wrapped.
    let mut total = 0usize;
    add_document_points(&mut total, MAX_INK_DOCUMENT_POINTS - 4).unwrap();
    add_document_points(&mut total, 4).unwrap();
    assert!(add_document_points(&mut total, 1).is_err());
    let mut total = 1usize;
    assert!(add_document_points(&mut total, usize::MAX).is_err());
}

/// B1 and B2: each drawing is a UUID with valid dates and passes `validate_ink`; IDs are one set with notes.
#[test]
fn drawings_need_a_uuid_valid_dates_valid_ink_and_an_id_no_note_uses() {
    let good = drawing(2, 3);
    let check = |change: &dyn Fn(&mut AppDrawing)| { let mut plan = plan(1); let mut drawing = good.clone(); change(&mut drawing); plan[0].drawings.push(drawing); validate_plan(&plan) };
    check(&|_| {}).unwrap();
    assert!(check(&|drawing| drawing.id = id(5)).is_err(), "numbered IDs are for legacy notes only");
    assert!(check(&|drawing| drawing.id = drawing.id.to_uppercase()).is_err());
    assert!(check(&|drawing| drawing.created = "D:20261306120000Z".into()).is_err());
    assert!(check(&|drawing| drawing.modified = "D:20261206120000+01'00'".into()).is_err());
    assert!(check(&|drawing| drawing.ink.width = 0.05).is_err());
    assert!(check(&|drawing| drawing.ink.width = f32::NAN).is_err());
    assert!(check(&|drawing| drawing.ink.opacity = 0.0).is_err());
    assert!(check(&|drawing| drawing.ink.color = [0.0, 1.5, 0.0]).is_err());
    assert!(check(&|drawing| drawing.ink.strokes = Vec::new()).is_err());
    assert!(check(&|drawing| drawing.ink.strokes[0].clear()).is_err());
    assert!(check(&|drawing| drawing.ink.strokes[0][0] = (f32::INFINITY, 0.0)).is_err());
    assert!(check(&|drawing| drawing.ink.strokes[0][0] = (2.0e7, 0.0)).is_err());
    assert!(check(&|drawing| drawing.ink.strokes = vec![vec![(1.0, 1.0)]; MAX_INK_STROKES + 1]).is_err());
    let mut twice = plan(2); twice[0].drawings.push(good.clone()); twice[1].drawings.push(good.clone());
    assert!(validate_plan(&twice).unwrap_err().contains("duplicate"));
    let mut shared = plan(1); shared[0].drawings.push(good.clone()); let mut clash = note(1); clash.id = good.id.clone(); shared[0].notes.push(clash);
    assert!(validate_plan(&shared).unwrap_err().contains("duplicate"), "a drawing and a note cannot share an ID");
}

/// B7: a page whose only change is a drawing is written (not skipped by the unchanged-notes `continue`), with the
/// drawing's own `/CreationDate` and `/M`, and the session sees it as changed.
#[test]
fn a_page_whose_only_change_is_a_drawing_is_written() {
    let mut session = EditSession::new(sample(), 6);
    let mut next = session.plan.clone(); let added = drawing(2, 3); next[3].drawings.push(added.clone());
    assert!(session.note_source(&next).unwrap().is_some(), "a drawing-only plan renders through the note source");
    session.commit_comments(next);
    assert!(session.dirty());
    let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
    let pages: Vec<_> = output.get_pages().into_values().collect();
    for (index, page) in pages.iter().enumerate() {
        let annots = page_annots(&output, *page).unwrap().map(|(_, entries)| entries.to_vec()).unwrap_or_default();
        if index != 3 { assert!(annots.is_empty(), "page {index} is untouched"); continue; }
        assert_eq!(annots.len(), 1);
        let ink = output.get_dictionary(annots[0].as_reference().unwrap()).unwrap();
        assert_eq!(ink.get(b"Subtype").unwrap().as_name().unwrap(), b"Ink");
        assert_eq!(ink.get(b"NM").unwrap().as_str().unwrap(), added.id.as_bytes());
        assert_eq!(ink.get(b"CreationDate").unwrap().as_str().unwrap(), CREATED.as_bytes());
        assert_eq!(ink.get(b"M").unwrap().as_str().unwrap(), MODIFIED.as_bytes());
        assert_eq!(ink.get(b"P").unwrap().as_reference().unwrap(), *page);
        assert!(!ink.has(b"T"), "no author (Joshua Q1)");
        assert_eq!(read_ink_list(&output, ink.get(b"InkList").unwrap()).unwrap(), added.ink.strokes);
    }
    assert!(read(&output).unwrap().iter().all(Vec::is_empty), "the reopened drawing is not an app note");
}

/// B7: drawings come after the page's notes, in plan order; another app's entries keep their place and bytes.
#[test]
fn drawings_follow_the_notes_in_plan_order_and_foreign_entries_are_kept_in_place() {
    let (mut document, foreign, appearance) = crate::annotation_patch::tests::foreign_ink(|_| {});
    let page = document.get_pages()[&1];
    let before = (format!("{:?}", document.get_object(foreign).unwrap()), format!("{:?}", document.get_object(appearance).unwrap()));
    let mut plan = plan(1);
    plan[0].notes.push(Note { quads: None, created: Some(CREATED.into()), modified: Some(CREATED.into()), id: new_id().unwrap(), kind: AnnotationKind::Highlight, rect: crate::editor::CropBox { left: 300.0, bottom: 300.0, right: 340.0, top: 320.0 }, contents: String::new() });
    let (first, second) = (drawing(1, 4), drawing(3, 2));
    plan[0].drawings = vec![first.clone(), second.clone()];
    write(&mut document, &plan).unwrap();
    let entries = page_annots(&document, page).unwrap().unwrap().1.to_vec();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0], Object::Reference(foreign));
    assert_eq!((format!("{:?}", document.get_object(foreign).unwrap()), format!("{:?}", document.get_object(appearance).unwrap())), before);
    let name = |entry: &Object| document.get_dictionary(entry.as_reference().unwrap()).unwrap().get(b"NM").unwrap().as_str().unwrap().to_vec();
    assert_eq!(name(&entries[1]), plan[0].notes[0].id.as_bytes());
    assert_eq!(name(&entries[2]), first.id.as_bytes());
    assert_eq!(name(&entries[3]), second.id.as_bytes());
}

/// B7 and the `2414cbc` rule: a drawing whose appearance would pass 4 MiB refuses the write before any object is
/// added, even when an earlier page's drawing was valid.
#[test]
fn a_drawing_that_cannot_be_written_refuses_the_write_before_any_change() {
    let mut document = Document::load_mem(&sample()).unwrap();
    let mut plan = plan(6);
    plan[0].drawings.push(drawing(1, 3));
    let mut huge = drawing(1, 1);
    huge.ink.strokes = vec![vec![(-9_999_999.0, -9_999_999.0); MAX_INK_POINTS]];
    validate_plan(&[PageSpec { source: 0, turns: 0, crop: None, notes: Vec::new(), drawings: vec![huge.clone()], shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() }]).unwrap();
    plan[1].drawings.push(huge);
    let before = format!("{:?}", document.objects);
    let version = document.version.clone();
    assert!(write(&mut document, &plan).unwrap_err().contains("4 MiB"));
    assert_eq!(format!("{:?}", document.objects), before);
    assert_eq!(document.version, version);
}

/// Code review P3 on commit 5: `validate_ink` checks the derived `/Rect` too, so a restyle that only widens the
/// stroke cannot push it past 1e7, and create, move and restyle refuse alike.
#[test]
fn a_wider_stroke_that_pushes_the_rect_past_the_range_is_refused() {
    let mut ink = Ink { strokes: vec![vec![(9_999_990.0, 100.0)]], width: 2.0, color: [1.0, 0.0, 0.0], opacity: 1.0 };
    validate_ink(&ink).unwrap();
    ink.width = 40.0;
    assert!(validate_ink(&ink).unwrap_err().contains("range"));
    let mut session = EditSession::new(sample(), 6);
    let next = session.proposed_drawing(0, Ink { width: 2.0, ..ink.clone() }).unwrap(); session.commit_comments(next);
    let id = session.plan[0].drawings[0].id.clone();
    assert!(session.proposed_drawing_change(&id, |ink| Ok(Ink { width: 40.0, ..ink.clone() })).unwrap_err().contains("range"));
    assert!(session.proposed_drawing(0, ink).unwrap_err().contains("range"));
}
