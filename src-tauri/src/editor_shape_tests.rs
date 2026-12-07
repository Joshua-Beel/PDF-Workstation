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
        ("form", |document| document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => Vec::<Object>::new() })),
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
