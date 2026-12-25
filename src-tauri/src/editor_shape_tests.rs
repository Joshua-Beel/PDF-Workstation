//! Session tests for the shape commands (P2-10 8b; SM7 S2, S6, S11, S12, S14, S17, S18 and the ruling's §4).
use super::*;
use crate::annotation_shape_patch::tests::foreign_shape;
use crate::annotation_shape_patch::ShapeStyle;
use crate::annotation_shape_plan::{validate_app_shape, PatchChange};
use crate::annotation_shapes::{fitted_rect, LineEnding, Shape, ShapeKind};
use lopdf::{dictionary, Object};

/// A one-page source holding another app's shape of `kind` at `/Rect` [100 500 200 560], and that shape's id.
fn source(kind: ShapeKind, extra: impl FnOnce(&mut lopdf::Dictionary)) -> (Vec<u8>, ObjectId) {
    let (mut document, id, _) = foreign_shape(kind, extra);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    (bytes, id)
}
fn square() -> Shape { crate::annotation_shapes::tests::square() }
fn arrow() -> Shape { let mut shape = crate::annotation_shapes::tests::line([LineEnding::None, LineEnding::ClosedArrow]); shape.rect = fitted_rect(&shape).unwrap(); shape }
fn style(stroke: [f32; 3], width: f32) -> PatchChange { PatchChange::Style(ShapeStyle { stroke: Some(stroke.to_vec()), width: Some(width), ..ShapeStyle::default() }) }

#[test]
fn app_shapes_are_created_replaced_and_deleted_by_uuid_with_service_dates() {
    let (bytes, _) = source(ShapeKind::Square, |_| ());
    let mut session = EditSession::new(bytes, 1);
    let next = session.proposed_shape(0, square()).unwrap(); session.commit_comments(next);
    let next = session.proposed_shape(0, arrow()).unwrap(); session.commit_comments(next);
    let shapes = &session.plan[0].shapes;
    assert_eq!(shapes.len(), 2); assert_ne!(shapes[0].id, shapes[1].id);
    for shape in shapes { validate_app_shape(shape).unwrap(); assert_eq!(shape.created, shape.modified); }
    assert!(session.proposed_shape(1, square()).unwrap_err().contains("out of range"));
    let mut bare = square(); bare.stroke.clear();
    assert!(session.proposed_shape(0, bare).unwrap_err().contains("stroke or fill"));
    let mut clear = square(); clear.opacity = 0.0;
    assert!(session.proposed_shape(0, clear).unwrap_err().contains("opacity"));
    let mut unfitted = arrow(); unfitted.rect.right += 5.0;
    assert!(session.proposed_shape(0, unfitted).unwrap_err().contains("rectangle"));
    // Replace: the ID and `created` stay, `modified` is a new service date, one undo step; the same shape is a no-op.
    let original = session.plan[0].shapes[0].clone(); let revision = session.revision;
    assert_eq!(session.proposed_shape_update(&original.id, original.shape.clone()).unwrap(), session.plan);
    let mut moved = original.shape.clone(); moved.rect = CropBox { left: 110.0, bottom: 90.0, right: 210.0, top: 150.0 };
    let next = session.proposed_shape_update(&original.id, moved.clone()).unwrap(); session.commit_comments(next);
    let shape = &session.plan[0].shapes[0];
    assert_eq!((&shape.id, &shape.created, &shape.shape), (&original.id, &original.created, &moved));
    assert!(crate::comments::valid_pdf_date(&shape.modified)); assert_eq!(session.revision, revision + 1);
    assert_eq!(session.shape_page(&original.id).unwrap(), 0);
    let mut invalid = moved.clone(); invalid.width = f32::NAN;
    assert!(session.proposed_shape_update(&original.id, invalid).is_err());
    // Delete by UUID only: a note's ID or an unknown one refuses.
    let note = session.proposed_comment(Some((0, CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 })), None, Some("note")).unwrap(); session.commit_comments(note);
    let note_id = session.plan[0].notes[0].id.clone();
    assert!(session.proposed_shape_delete(&note_id).unwrap_err().contains("no longer exists"));
    assert!(session.proposed_shape_update(&note_id, square()).unwrap_err().contains("no longer exists"));
    assert!(session.proposed_shape_delete("00000000-0000-4000-8000-000000000000").is_err());
    let other = session.plan[0].shapes[1].clone();
    let next = session.proposed_shape_delete(&original.id).unwrap(); session.commit_comments(next);
    assert_eq!(session.plan[0].shapes, vec![other]); assert_eq!(session.plan[0].notes.len(), 1);
    // The saved copy holds the app's shapes after the other app's square, and undo walks back one step at a time.
    let saved = lopdf::Document::load_mem(&session.export(None).unwrap()).unwrap();
    let page = *saved.get_pages().values().next().unwrap();
    let subtypes = crate::comments::page_annots(&saved, page).unwrap().unwrap().1.iter().filter_map(|entry| saved.get_dictionary(entry.as_reference().ok()?).ok()?.get(b"Subtype").ok()?.as_name().ok().map(<[u8]>::to_vec)).collect::<Vec<_>>();
    assert_eq!(subtypes.iter().filter(|name| name.as_slice() == b"Line").count(), 1);
    assert_eq!(subtypes.first().map(Vec::as_slice), Some(b"Square".as_slice()), "the other app's square stays first");
    for _ in 0..2 { session.apply(PageEdit::Undo).unwrap(); }
    assert_eq!(session.plan[0].shapes.len(), 2); assert!(session.plan[0].notes.is_empty());
    session.apply(PageEdit::Undo).unwrap(); assert_eq!(session.plan[0].shapes[0], original);
    assert!(!session.removes_saved_annotation(), "app shapes alone only add objects (C7)");
}

#[test]
fn other_apps_shapes_get_one_net_patch_that_vanishes_when_changed_back() {
    let (bytes, object) = source(ShapeKind::Square, |_| ());
    let mut session = EditSession::new(bytes, 1);
    let next = session.proposed_shape_patch(0, object, PatchChange::Move(5.0, -10.0)).unwrap(); session.commit_comments(next);
    let patch = session.plan[0].shape_patches[0].clone();
    assert_eq!((patch.object, patch.kind, patch.dx, patch.dy, patch.before), (object, ShapeKind::Square, 5.0, -10.0, CropBox { left: 100.0, bottom: 500.0, right: 200.0, top: 560.0 }));
    assert!(crate::comments::valid_pdf_date(&patch.modified));
    assert!(session.removes_saved_annotation(), "a move replaces a saved dictionary (C7, S18)");
    let next = session.proposed_shape_patch(0, object, style([1.0, 0.0, 0.0], 1.0)).unwrap(); session.commit_comments(next);
    let patches = &session.plan[0].shape_patches;
    assert_eq!(patches.len(), 1, "one net patch per object (S11)");
    assert_eq!((patches[0].dx, patches[0].dy, patches[0].style.clone()), (5.0, -10.0, ShapeStyle { stroke: Some(vec![1.0, 0.0, 0.0]), width: Some(1.0), ..ShapeStyle::default() }));
    // The same change again, or a zero move, is a no-op that keeps the plan and its dates.
    assert_eq!(session.proposed_shape_patch(0, object, style([1.0, 0.0, 0.0], 1.0)).unwrap(), session.plan);
    assert_eq!(session.proposed_shape_patch(0, object, PatchChange::Move(0.0, 0.0)).unwrap(), session.plan);
    // The saved copy has the moved, restyled shape.
    let saved = lopdf::Document::load_mem(&session.export(None).unwrap()).unwrap();
    let read = crate::annotation_shape_patch::read_foreign_shape(&saved, saved.get_dictionary(object).unwrap()).unwrap().shape;
    assert_eq!((read.rect, read.stroke, read.width), (CropBox { left: 105.0, bottom: 490.0, right: 205.0, top: 550.0 }, vec![1.0, 0.0, 0.0], 1.0));
    // Moving back and restyling back to the source's own values leaves nothing: the patch is removed.
    let next = session.proposed_shape_patch(0, object, PatchChange::Move(-5.0, 10.0)).unwrap(); session.commit_comments(next);
    assert_eq!(session.plan[0].shape_patches.len(), 1);
    let next = session.proposed_shape_patch(0, object, style([0.0, 0.0, 1.0], 2.0)).unwrap(); session.commit_comments(next);
    assert!(session.plan[0].shape_patches.is_empty());
    assert!(!session.removes_saved_annotation());
    for _ in 0..4 { session.apply(PageEdit::Undo).unwrap(); }
    assert!(session.plan[0].shape_patches.is_empty() && !session.can_undo());
    session.apply(PageEdit::Redo).unwrap(); assert_eq!(session.plan[0].shape_patches[0].dx, 5.0);
}

#[test]
fn a_patch_is_resolved_again_on_the_source_and_refused_whole() {
    let (bytes, object) = source(ShapeKind::Square, |_| ());
    let session = EditSession::new(bytes, 1);
    let plan = session.plan.clone();
    let refused = |change: PatchChange, target: ObjectId, page: usize| session.proposed_shape_patch(page, target, change).unwrap_err();
    assert_eq!(refused(PatchChange::Move(1.0, 0.0), (object.0 + 100, 0), 0), crate::annotation_shape_survey::NOT_ON_PAGE.text, "an object not on the page");
    assert_eq!(refused(PatchChange::Move(1.0, 0.0), (object.0, 1), 0), crate::annotation_shape_survey::NOT_ON_PAGE.text, "another generation");
    assert!(refused(PatchChange::Move(1.0, 0.0), object, 1).contains("out of range"));
    assert!(refused(PatchChange::Move(2.0e7, 0.0), object, 0).contains("coordinate range"), "the net move is replayed (S12)");
    assert!(refused(PatchChange::Move(f32::NAN, 0.0), object, 0).contains("move distance"));
    assert!(refused(PatchChange::Style(ShapeStyle { endings: Some([LineEnding::OpenArrow, LineEnding::None]), ..ShapeStyle::default() }), object, 0).contains("line endings"));
    assert!(refused(style([1.0, 0.0, 0.0], 101.0), object, 0).contains("width"));
    assert_eq!(session.plan, plan);
    // A shape the app cannot redraw may be moved but not restyled (C5, `style_refusal`).
    let (bytes, object) = source(ShapeKind::Square, |shape| shape.set("Rotate", 90));
    let session = EditSession::new(bytes, 1);
    assert!(session.proposed_shape_patch(0, object, style([1.0, 0.0, 0.0], 1.0)).unwrap_err().contains("Its colours and width stay as they are."));
    assert_eq!(session.proposed_shape_patch(0, object, PatchChange::Move(1.0, 1.0)).unwrap()[0].shape_patches.len(), 1);
    // A shape listed twice (S2) is not addressable.
    let (mut document, object, _) = foreign_shape(ShapeKind::Circle, |_| ());
    let page = *document.get_pages().values().next().unwrap();
    document.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Reference(object), Object::Reference(object)]);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    assert!(EditSession::new(bytes, 1).proposed_shape_patch(0, object, PatchChange::Move(1.0, 1.0)).is_err());
}

/// SM7 S17 and C6: each document-level refusal (signed, form, tagged, page labels, article threads, encrypted) refuses
/// every shape edit with the commenting reason, before any input is looked at, and the plan is unchanged.
#[test]
fn every_shape_edit_refuses_on_each_document_level_refusal() {
    let changes: [(&str, fn(&mut lopdf::Document)); 6] = [
        ("signed", |document| document.catalog_mut().unwrap().set("Perms", dictionary! { "DocMDP" => Object::Reference((9999, 0)) })),
        ("form", |document| document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => vec![Object::Null] })),
        ("tagged", |document| document.catalog_mut().unwrap().set("StructTreeRoot", dictionary! { "Type" => "StructTreeRoot" })),
        ("labels", |document| document.catalog_mut().unwrap().set("PageLabels", dictionary! { "Nums" => vec![Object::Integer(0), Object::Dictionary(dictionary! { "S" => "D" })] })),
        ("threads", |document| document.catalog_mut().unwrap().set("Threads", Vec::<Object>::new())),
        ("encrypted", |document| document.trailer.set("Encrypt", dictionary! { "Filter" => "Standard", "V" => 1, "R" => 2, "O" => Object::string_literal(vec![0u8; 32]), "U" => Object::string_literal(vec![0u8; 32]), "P" => -4 })),
    ];
    for (label, change) in changes {
        let (mut document, object, _) = foreign_shape(ShapeKind::Square, |_| ());
        change(&mut document);
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        let session = EditSession::new(bytes, 1);
        let reason = session.comments_reason().unwrap_or_else(|| panic!("{label}: commenting must be unavailable")).to_owned();
        let plan = session.plan.clone();
        let id = "00000000-0000-4000-8000-000000000001";
        let results = [session.proposed_shape(0, square()), session.proposed_shape_update(id, square()), session.proposed_shape_delete(id),
            session.proposed_shape_patch(0, object, PatchChange::Move(1.0, 0.0)), session.proposed_shape_patch(0, object, style([1.0, 0.0, 0.0], 1.0))];
        for (index, result) in results.into_iter().enumerate() { assert_eq!(result.unwrap_err(), reason, "{label} command {index}"); }
        assert_eq!(session.plan, plan, "{label}");
    }
}

/// A blank three-page source.
fn three_pages() -> Vec<u8> {
    let mut document = lopdf::Document::with_version("1.7");
    let root = document.new_object_id();
    let kids: Vec<Object> = (0..3).map(|_| Object::Reference(document.add_object(dictionary! { "Type" => "Page", "Parent" => root, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()] }))).collect();
    document.objects.insert(root, Object::Dictionary(dictionary! { "Type" => "Pages", "Count" => 3, "Kids" => kids }));
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    bytes
}
/// Every kind of shape the app writes, with fill, dash, opacity and endings among them, on the first page.
fn with_app_shapes() -> EditSession {
    let mut session = EditSession::new(three_pages(), 3);
    let mut oval = square(); oval.kind = ShapeKind::Circle; oval.interior = vec![0.5]; oval.opacity = 0.4; oval.dash = Some(vec![3.0]);
    let mut plain = arrow(); plain.endings = [LineEnding::None; 2]; plain.rect = fitted_rect(&plain).unwrap();
    let mut polygon = square(); polygon.kind = ShapeKind::Polygon; polygon.points = vec![(100.0, 100.0), (200.0, 110.0), (150.0, 180.0)]; polygon.rect = fitted_rect(&polygon).unwrap();
    let mut polyline = polygon.clone(); polyline.kind = ShapeKind::PolyLine; polyline.endings = [LineEnding::ClosedArrow, LineEnding::Circle]; polyline.rect = fitted_rect(&polyline).unwrap();
    for shape in [square(), oval, arrow(), plain, polygon, polyline] { let next = session.proposed_shape(0, shape).unwrap(); session.commit_comments(next); }
    session
}
fn shapes_on(bytes: &[u8]) -> (usize, usize) {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    let pages: Vec<_> = document.get_pages().into_values().collect();
    (pages.len(), pages.iter().map(|&page| crate::comments::page_annots(&document, page).unwrap().map_or(0, |(_, entries)| entries.len())).sum())
}

/// Page removal with the app's own shapes, in the session that added them and after the saved copy is opened again.
#[test]
fn the_apps_own_shapes_do_not_block_deleting_or_extracting_pages() {
    for reopen in [false, true] {
        let session = || { let session = with_app_shapes(); if reopen { EditSession::new(session.export(None).unwrap(), 3) } else { session } };
        for (removed, shapes_left) in [(1, 6), (0, 0)] {
            let mut deleting = session();
            deleting.apply(PageEdit::Delete { pages: vec![removed] }).unwrap();
            assert_eq!(shapes_on(&deleting.export(None).unwrap_or_else(|error| panic!("reopen {reopen}, delete {removed}: {error}"))), (2, shapes_left), "reopen {reopen}");
        }
        let extracting = session();
        for (pages, shapes) in [([0], 6), ([2], 0)] {
            assert_eq!(shapes_on(&extracting.export(Some(&pages)).unwrap_or_else(|error| panic!("reopen {reopen}, extract {pages:?}: {error}"))), (1, shapes), "reopen {reopen}");
        }
    }
}

/// Only a shape exactly as the app wrote it, referred to by nothing else, stops counting as another app's.
#[test]
fn an_altered_or_referred_to_shape_still_blocks_deleting_pages() {
    let saved = with_app_shapes().export(None).unwrap();
    let changes: [(&str, fn(&mut lopdf::Document, ObjectId)); 4] = [
        ("an extra key", |document, id| document.get_dictionary_mut(id).unwrap().set("T", Object::string_literal("x"))),
        ("a moved rectangle", |document, id| document.get_dictionary_mut(id).unwrap().set("Rect", vec![0.into(), 0.into(), 600.into(), 700.into()])),
        ("another appearance", |document, id| { let appearance = document.get_dictionary(id).unwrap().get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap(); document.get_object_mut(appearance).unwrap().as_stream_mut().unwrap().content.push(b'\n'); }),
        ("a reply", |document, id| { let reply = document.add_object(dictionary! { "IRT" => id }); document.catalog_mut().unwrap().set("Kept", reply); }),
    ];
    for (label, change) in changes {
        let mut document = lopdf::Document::load_mem(&saved).unwrap();
        let page = *document.get_pages().values().next().unwrap();
        let first = crate::comments::page_annots(&document, page).unwrap().unwrap().1[0].as_reference().unwrap();
        change(&mut document, first);
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        let mut session = EditSession::new(bytes, 3);
        let error = session.apply(PageEdit::Delete { pages: vec![1] }).and_then(|()| session.export(None).map(drop)).expect_err(label);
        assert!(error.contains("made by other apps"), "{label}: {error}");
    }
}

/// The ids of the `/Annots` entries of the first page of `bytes`, in order.
fn first_page_entries(bytes: &[u8]) -> Vec<ObjectId> {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    let page = *document.get_pages().values().next().unwrap();
    crate::comments::page_annots(&document, page).unwrap().unwrap().1.iter().map(|entry| entry.as_reference().unwrap()).collect()
}
/// The saved copy of `with_app_shapes`, its six shapes' ids (square, oval, arrow, line, polygon, polyline).
fn reopened() -> (Vec<u8>, Vec<ObjectId>) {
    let saved = with_app_shapes().export(None).unwrap();
    let ids = first_page_entries(&saved);
    (saved, ids)
}
/// How many annotations and Form XObjects `bytes` holds.
fn counts(bytes: &[u8]) -> (usize, usize) {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    let forms = document.objects.values().filter(|object| object.as_stream().is_ok_and(|stream| stream.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|name| name == b"Form"))).count();
    (shapes_on(bytes).1, forms)
}
type Change = fn(&mut Shape);
const CHANGES: [(&str, Change); 2] = [
    ("move", |shape| { shape.rect = CropBox { left: shape.rect.left + 5.0, bottom: shape.rect.bottom - 10.0, right: shape.rect.right + 5.0, top: shape.rect.top - 10.0 }; for point in &mut shape.points { *point = (point.0 + 5.0, point.1 - 10.0); } }),
    ("restyle", |shape| { shape.stroke = vec![0.0, 1.0, 0.0]; shape.width = 1.0; }),
];
/// The plan with the app shape at `index` of page 0 changed by `change`, as `update_shape` does.
fn changed(session: &EditSession, index: usize, change: impl Fn(&mut Shape)) -> Result<Vec<PageSpec>, String> {
    let current = &session.plan[0].shapes[index];
    let mut shape = current.shape.clone(); change(&mut shape); shape.rect = fitted_rect(&shape).unwrap();
    session.proposed_shape_update(&current.id, shape)
}

/// SM7 M1 to M4: one of the app's shapes moved or restyled after reopening still goes with its page, in either order.
#[test]
fn a_reopened_shape_changed_and_a_page_deleted_saves_and_extracts_in_either_order() {
    for (label, change) in CHANGES {
        for (kind, delete_first) in [(0, false), (0, true), (2, false), (2, true)] {
            let label = format!("{label}, shape {kind}, delete first {delete_first}");
            let (saved_copy, ids) = reopened();
            let mut session = EditSession::new(saved_copy.clone(), 3);
            if delete_first { session.apply(PageEdit::Delete { pages: vec![1] }).unwrap(); }
            let next = changed(&session, kind, change).unwrap_or_else(|error| panic!("{label}: {error}"));
            session.commit_comments(next);
            if !delete_first { session.apply(PageEdit::Delete { pages: vec![1] }).unwrap_or_else(|error| panic!("{label}: {error}")); }
            let bytes = session.export(None).unwrap_or_else(|error| panic!("{label}: {error}"));
            assert_eq!((shapes_on(&bytes), counts(&bytes)), ((2, 6), (6, 6)), "{label}: six shapes, six appearances, nothing left over");
            assert_eq!(first_page_entries(&bytes).len(), 6);
            assert_eq!(shapes_on(&session.export(Some(&[0])).unwrap_or_else(|error| panic!("{label}: {error}"))), (1, 6), "{label}");
            // M4: the changed shape is in the app's own form, so it can still go with its page after the next reopen.
            let mut again = EditSession::new(bytes.clone(), 2);
            again.apply(PageEdit::Delete { pages: vec![1] }).unwrap_or_else(|error| panic!("{label}, reopened: {error}"));
            again.export(None).unwrap_or_else(|error| panic!("{label}, reopened: {error}"));
            // Same slot, same UUID and /CreationDate, /P the page, the change applied, and no other app's shape.
            let (before, after) = (lopdf::Document::load_mem(&saved_copy).unwrap(), lopdf::Document::load_mem(&bytes).unwrap());
            let (old, changed) = (before.get_dictionary(ids[kind]).unwrap(), after.get_dictionary(first_page_entries(&bytes)[kind]).unwrap());
            for key in [b"Subtype".as_slice(), b"NM", b"CreationDate"] { assert_eq!(changed.get(key).unwrap(), old.get(key).unwrap(), "{label}: {}", String::from_utf8_lossy(key)); }
            assert_eq!(changed.get(b"P").unwrap().as_reference().unwrap(), *after.get_pages().values().next().unwrap(), "{label}");
            assert_ne!(changed.get(b"AP").unwrap(), &Object::Null);
            assert_eq!(crate::comments::read_owned(&after).unwrap().shapes[0], session.plan[0].shapes, "{label}");
            // Undo of both steps returns to the saved file's own state.
            for _ in 0..2 { session.apply(PageEdit::Undo).unwrap(); }
            assert!(session.plan.len() == 3 && !session.dirty(), "{label}");
            session.apply(PageEdit::Redo).unwrap(); session.apply(PageEdit::Redo).unwrap();
            session.export(None).unwrap();
        }
    }
}

/// M2: a shape that was not exact when the file was loaded stays another app's, whatever the plan then does to it.
#[test]
fn a_shape_another_program_changed_is_not_rewritten_as_the_apps() {
    let (saved, ids) = reopened();
    let mut document = lopdf::Document::load_mem(&saved).unwrap();
    document.get_dictionary_mut(ids[0]).unwrap().set("T", Object::string_literal("x"));
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let mut session = EditSession::new(bytes, 3);
    let next = session.proposed_shape_patch(0, ids[0], PatchChange::Move(5.0, -10.0)).unwrap(); session.commit_comments(next);
    let kept = lopdf::Document::load_mem(&session.export(None).unwrap()).unwrap();
    let entry = first_page_entries(&session.export(None).unwrap())[0];
    assert!(kept.get_dictionary(entry).unwrap().has(b"T"), "another program's key is preserved (S7)");
    assert!(session.apply(PageEdit::Delete { pages: vec![1] }).unwrap_err().contains("made by other apps"));
}

/// SM7 D1, D2 on e943b8d: a shape in the app's own form that the catalog refers to is handled as another app's. No other
/// app made it, so no message may say so.
#[test]
fn refusals_for_a_held_shape_do_not_blame_another_app() {
    let (saved, ids) = reopened();
    let mut document = lopdf::Document::load_mem(&saved).unwrap(); document.catalog_mut().unwrap().set("Custom", Object::Reference(ids[2]));
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let mut session = EditSession::new(bytes, 3); assert_eq!(session.plan[0].shapes.len(), 5);
    let wide = PatchChange::Style(ShapeStyle { width: Some(30.0), ..ShapeStyle::default() });
    assert_eq!(session.proposed_shape_patch(0, ids[2], wide).unwrap_err(), "This shape keeps its rectangle, and this line or arrowhead would not fit inside it. Nothing was changed.");
    assert_eq!(session.apply(PageEdit::Delete { pages: vec![1] }).unwrap_err(), "Deleting/extracting pages is not supported yet for PDFs with links, annotations made by other apps, or annotations that something else in the PDF refers to or shares.");
}

/// Anything still refused is refused at the edit: here the 1,000 shape cap, which saved shapes count toward (R10).
#[test]
fn past_the_shape_cap_the_edit_is_refused_and_not_the_save() {
    let mut first = EditSession::new(three_pages(), 3);
    let mut shape = square(); shape.stroke = vec![0.0];
    first.plan[0].shapes = (0..1000).map(|index| crate::annotation_shape_plan::AppShape { id: format!("00000000-0000-4000-8000-{index:012}"), shape: shape.clone(), created: "D:20261225000000Z".into(), modified: "D:20261225000000Z".into() }).collect();
    let saved = first.export(None).unwrap();
    let mut session = EditSession::new(saved, 3);
    session.apply(PageEdit::Delete { pages: vec![1] }).unwrap();
    let error = session.proposed_shape(0, square()).unwrap_err();
    assert!(error.contains("limited to 1,000"), "{error}");
    session.export(None).unwrap();
    // With one deleted there is room again; the saved shapes of the page that is gone do not count in the plan.
    let id = session.plan[0].shapes[0].id.clone();
    let next = session.proposed_shape_delete(&id).unwrap(); session.commit_comments(next);
    let next = session.proposed_shape(0, square()).unwrap(); session.commit_comments(next);
    assert_eq!(EditSession::new(session.export(None).unwrap(), 2).plan[0].shapes.len(), 1000);
}

/// Sharing and reference rules (SM7 I2), each refusing page removal; a link beside an exact shape refuses too.
#[test]
fn shared_listed_twice_referred_to_or_beside_a_link_keeps_the_refusal() {
    let (saved, _) = reopened();
    let changes: [(&str, fn(&mut lopdf::Document, ObjectId, Vec<ObjectId>)); 7] = [
        ("a shared appearance", |document, _, ids| { let ap = document.get_dictionary(ids[0]).unwrap().get(b"AP").unwrap().clone(); let mut copy = document.get_dictionary(ids[0]).unwrap().clone(); copy.set("AP", ap); copy.set("NM", Object::string_literal("aaaaaaaa-0000-4000-8000-000000000000")); let copy = document.add_object(copy); let page = document.get_pages()[&1]; let annots = document.get_dictionary_mut(page).unwrap().get_mut(b"Annots").unwrap().as_array_mut().unwrap(); annots.push(Object::Reference(copy)); }),
        ("listed twice", |document, page, ids| { document.get_dictionary_mut(page).unwrap().get_mut(b"Annots").unwrap().as_array_mut().unwrap().push(Object::Reference(ids[0])); }),
        ("listed on two pages", |document, _, ids| { let page = document.get_pages()[&2]; document.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Reference(ids[0])]); }),
        ("a shared /Annots array", |document, page, _| { let array = document.get_dictionary(page).unwrap().get(b"Annots").unwrap().clone(); let array = document.add_object(array); document.get_dictionary_mut(page).unwrap().set("Annots", array); let other = document.get_pages()[&2]; document.get_dictionary_mut(other).unwrap().set("Annots", array); }),
        ("named by an inline annotation", |document, page, ids| { let inline = dictionary! { "Subtype" => "Popup", "Parent" => ids[0] }; document.get_dictionary_mut(page).unwrap().get_mut(b"Annots").unwrap().as_array_mut().unwrap().push(Object::Dictionary(inline)); }),
        ("named by the trailer", |document, _, ids| document.trailer.set("Kept", ids[0])),
        ("beside a link", |document, page, _| { let link = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()] }); document.get_dictionary_mut(page).unwrap().get_mut(b"Annots").unwrap().as_array_mut().unwrap().push(Object::Reference(link)); }),
    ];
    for (label, change) in changes {
        let mut document = lopdf::Document::load_mem(&saved).unwrap();
        let page = document.get_pages()[&1];
        let ids = first_page_entries(&saved);
        change(&mut document, page, ids);
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        let mut session = EditSession::new(bytes, 3);
        let result = session.apply(PageEdit::Delete { pages: vec![2] }).and_then(|()| session.export(None).map(drop));
        assert!(result.is_err(), "{label}");
    }
}

/// Trial of 2026-12-25: after a reopen, one of the app's own arrows can still be made wider. Its `/Rect` follows the
/// drawn result, as it does before saving, and it stays in the app's own form.
#[test]
fn a_reopened_arrow_grows_its_rectangle_with_the_line() {
    let (saved_copy, ids) = reopened();
    let rect = |bytes: &[u8], id: ObjectId| {
        let document = lopdf::Document::load_mem(bytes).unwrap();
        document.get_dictionary(id).unwrap().get(b"Rect").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>()
    };
    let mut session = EditSession::new(saved_copy.clone(), 3);
    let widen = |width: f32| move |shape: &mut Shape| shape.width = width;
    let next = changed(&session, 2, widen(9.0)).unwrap(); session.commit_comments(next);
    let wide = session.export(None).unwrap();
    let (before, after) = (rect(&saved_copy, ids[2]), rect(&wide, first_page_entries(&wide)[2]));
    assert!(after[0] < before[0] && after[1] < before[1] && after[2] > before[2] && after[3] > before[3], "{before:?} {after:?}");
    // Narrower again after the next reopen.
    let mut again = EditSession::new(wide, 3);
    let next = changed(&again, 2, widen(session.source_shapes[0][2].shape.width)).unwrap(); again.commit_comments(next);
    let narrow = again.export(None).unwrap();
    assert_eq!(rect(&narrow, first_page_entries(&narrow)[2]), before);
    // Another app's arrow keeps its rectangle, and the refusal says so.
    let (bytes, object) = source(ShapeKind::Line, |_| ());
    let refused = EditSession::new(bytes, 1).proposed_shape_patch(0, object, style([0.0, 1.0, 0.0], 30.0)).unwrap_err();
    assert_eq!(refused, "This shape keeps its rectangle, and this line or arrowhead would not fit inside it. Nothing was changed.");
}

/// M2 with R5: a saved shape is never a patch target, and a patched shape of another app that ends up in the app's own
/// form still blocks removing pages in that session.
#[test]
fn a_saved_app_shape_is_not_a_patch_target_and_a_lookalike_stays_another_apps() {
    let (saved, ids) = reopened();
    let session = EditSession::new(saved.clone(), 3);
    assert_eq!(session.proposed_shape_patch(0, ids[0], PatchChange::Move(1.0, 1.0)).unwrap_err(), crate::annotation_shape_survey::APP_OWNED.text);
    // The app's square with its line half a point thinner in /BS than in its appearance: a restyle redraws it exactly.
    let mut document = lopdf::Document::load_mem(&saved).unwrap();
    document.get_dictionary_mut(ids[0]).unwrap().get_mut(b"BS").unwrap().as_dict_mut().unwrap().set("W", Object::Real(1.5));
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let mut session = EditSession::new(bytes, 3);
    assert_eq!(session.plan[0].shapes.len(), 5);
    let next = session.proposed_shape_patch(0, ids[0], PatchChange::Style(ShapeStyle { width: Some(2.0), ..ShapeStyle::default() })).unwrap(); session.commit_comments(next);
    let reopened = EditSession::new(session.export(None).unwrap(), 3);
    assert_eq!(reopened.plan[0].shapes.len(), 6, "the patch left it in the app's own form");
    assert!(session.apply(PageEdit::Delete { pages: vec![1] }).unwrap_err().contains("made by other apps"));
}
