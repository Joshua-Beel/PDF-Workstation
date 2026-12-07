//! Tests for shapes in the editing plan and the writer's replay (P2-10 8b; SM7 S7 to S11, S13, S16, S18).
use super::*;
use crate::annotation_shape_patch::tests::foreign_shape;
use crate::annotation_shapes::tests::{line, square};
use crate::annotation_shapes::LineEnding;
use lopdf::{dictionary, Dictionary};

const DATE: &str = "D:20261207120000Z";
const LATER: &str = "D:20261207120500Z";

fn uuid(index: u32) -> String { format!("00000000-0000-4000-8000-{index:012x}") }
fn page(source: usize) -> PageSpec { PageSpec { source, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new() } }
fn app(index: u32, shape: Shape) -> AppShape {
    let mut shape = shape;
    shape.rect = fitted_rect(&shape).unwrap();
    AppShape { id: uuid(index), shape, created: DATE.into(), modified: LATER.into() }
}
fn red() -> ShapeStyle { ShapeStyle { stroke: Some(vec![1.0, 0.0, 0.0]), ..ShapeStyle::default() } }
/// A net patch on the fixture's shape: its `/Rect` [100 500 200 560] is the fingerprint.
fn patch(object: ObjectId, kind: ShapeKind, dx: f32, dy: f32, style: ShapeStyle) -> ShapePatch {
    ShapePatch { object, kind, before: CropBox { left: 100.0, bottom: 500.0, right: 200.0, top: 560.0 }, dx, dy, style, modified: LATER.into() }
}
fn with(spec: PageSpec, change: impl FnOnce(&mut PageSpec)) -> Vec<PageSpec> { let mut spec = spec; change(&mut spec); vec![spec] }
fn annots(document: &Document) -> Vec<Object> {
    let page = *document.get_pages().values().next().unwrap();
    crate::comments::page_annots(document, page).unwrap().map(|(_, entries)| entries.to_vec()).unwrap_or_default()
}
fn bytes(document: &mut Document) -> Vec<u8> { crate::pdf_load::prune_unreachable(document); let mut out = Vec::new(); document.save_to(&mut out).unwrap(); out }
fn get(document: &Document, id: ObjectId) -> Dictionary { document.get_dictionary(id).unwrap().clone() }

#[test]
fn app_shapes_share_the_object_count_the_id_set_and_the_point_total() {
    let shapes: Vec<AppShape> = (1..=1_000).map(|index| app(index, square())).collect();
    crate::comments::validate_plan(&with(page(0), |spec| spec.shapes = shapes.clone())).unwrap();
    let error = crate::comments::validate_plan(&with(page(0), |spec| { spec.shapes = shapes.clone(); spec.shapes.push(app(1_001, square())); })).unwrap_err();
    assert!(error.contains("1,000 notes, highlights, drawings and shapes"), "{error}");
    // One ID set across drawings and shapes.
    let mut drawing = crate::comments::drawing_tests::drawing(1, 10);
    drawing.id = uuid(1);
    assert!(crate::comments::validate_plan(&with(page(0), |spec| { spec.drawings = vec![drawing]; spec.shapes = vec![app(1, square())]; })).unwrap_err().contains("duplicate"));
    // Drawing points and shape vertices make one total of 2,097,152.
    let full: Vec<_> = (0..16).map(|_| crate::comments::drawing_tests::drawing(1, crate::annotation_model::MAX_INK_POINTS)).collect();
    crate::comments::validate_plan(&with(page(0), |spec| spec.drawings = full.clone())).unwrap();
    let error = crate::comments::validate_plan(&with(page(0), |spec| { spec.drawings = full.clone(); spec.shapes = vec![app(1, line([LineEnding::None; 2]))]; })).unwrap_err();
    assert!(error.contains("2,097,152"), "{error}");
}

#[test]
fn an_app_shape_must_be_valid_drawable_and_carry_its_fitted_rect() {
    validate_app_shape(&app(1, square())).unwrap();
    validate_app_shape(&app(2, line([LineEnding::OpenArrow, LineEnding::None]))).unwrap();
    let mut unfitted = app(3, line([LineEnding::None; 2])); unfitted.shape.rect = line([LineEnding::None; 2]).rect;
    assert!(validate_app_shape(&unfitted).unwrap_err().contains("rectangle"));
    let mut bare = app(4, square()); bare.shape.stroke.clear();
    assert!(validate_app_shape(&bare).unwrap_err().contains("stroke or fill"));
    let mut clear = app(5, square()); clear.shape.opacity = 0.0;
    assert!(validate_app_shape(&clear).unwrap_err().contains("opacity"));
    let mut numbered = app(6, square()); numbered.id = "pdf-workstation-note-1".into();
    assert!(validate_app_shape(&numbered).unwrap_err().contains("UUID"));
    let mut undated = app(7, square()); undated.modified = "D:20261332000000Z".into();
    assert!(validate_app_shape(&undated).unwrap_err().contains("date"));
    let mut wide = app(8, square()); wide.shape.width = 101.0;
    assert!(validate_app_shape(&wide).is_err());
}

#[test]
fn patches_are_one_per_object_in_order_never_empty_and_in_range() {
    let object = (7, 0);
    let valid = patch(object, ShapeKind::Square, 1.0, 0.0, ShapeStyle::default());
    crate::comments::validate_plan(&with(page(0), |spec| spec.shape_patches = vec![valid.clone()])).unwrap();
    // S11: one patch per object in the whole plan, not per page.
    let mut second = page(1); second.shape_patches = vec![valid.clone()];
    assert!(crate::comments::validate_plan(&[with(page(0), |spec| spec.shape_patches = vec![valid.clone()]).remove(0), second]).unwrap_err().contains("only one change"));
    // Strictly ascending within a page (the journal's canonical order), which also refuses a repeat on one page.
    let other = patch((8, 0), ShapeKind::Square, 1.0, 0.0, ShapeStyle::default());
    assert!(crate::comments::validate_plan(&with(page(0), |spec| spec.shape_patches = vec![other.clone(), valid.clone()])).unwrap_err().contains("out of order"));
    assert!(crate::comments::validate_plan(&with(page(0), |spec| spec.shape_patches = vec![valid.clone(), valid.clone()])).unwrap_err().contains("out of order"));
    crate::comments::validate_plan(&with(page(0), |spec| spec.shape_patches = vec![valid.clone(), other.clone()])).unwrap();
    for (label, bad) in [
        ("no-op", patch(object, ShapeKind::Square, 0.0, 0.0, ShapeStyle::default())),
        ("NaN move", patch(object, ShapeKind::Square, f32::NAN, 0.0, ShapeStyle::default())),
        ("huge move", patch(object, ShapeKind::Square, 3.0e7, 0.0, ShapeStyle::default())),
        ("endings on a square", patch(object, ShapeKind::Square, 0.0, 0.0, ShapeStyle { endings: Some([LineEnding::OpenArrow, LineEnding::None]), ..ShapeStyle::default() })),
        ("two-component colour", patch(object, ShapeKind::Square, 0.0, 0.0, ShapeStyle { stroke: Some(vec![0.5, 0.5]), ..ShapeStyle::default() })),
        ("colour above 1", patch(object, ShapeKind::Square, 0.0, 0.0, ShapeStyle { interior: Some(vec![2.0]), ..ShapeStyle::default() })),
        ("width above 100", patch(object, ShapeKind::Square, 0.0, 0.0, ShapeStyle { width: Some(100.5), ..ShapeStyle::default() })),
        ("NaN width", patch(object, ShapeKind::Square, 0.0, 0.0, ShapeStyle { width: Some(f32::NAN), ..ShapeStyle::default() })),
        ("bad date", ShapePatch { modified: "D:20261207120000+01'00'".into(), ..valid.clone() }),
        ("empty fingerprint", ShapePatch { before: CropBox { left: 1.0, bottom: 1.0, right: 1.0, top: 2.0 }, ..valid.clone() }),
    ] {
        assert!(crate::comments::validate_plan(&with(page(0), |spec| spec.shape_patches = vec![bad])).is_err(), "{label}");
    }
    // Endings on a line are fine.
    crate::comments::validate_plan(&with(page(0), |spec| spec.shape_patches = vec![patch(object, ShapeKind::Line, 0.0, 0.0, ShapeStyle { endings: Some([LineEnding::OpenArrow, LineEnding::None]), ..ShapeStyle::default() })])).unwrap();
}

#[test]
fn a_page_whose_only_change_is_an_app_shape_gets_it_after_its_other_entries() {
    let (mut document, foreign, _) = foreign_shape(ShapeKind::Square, |_| ());
    let shapes = vec![app(1, square()), app(2, line([LineEnding::None, LineEnding::ClosedArrow]))];
    crate::comments::write(&mut document, &with(page(0), |spec| spec.shapes = shapes.clone())).unwrap();
    let entries = annots(&document);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0], Object::Reference(foreign), "the foreign shape keeps its place");
    for (entry, shape) in entries[1..].iter().zip(&shapes) {
        let written = get(&document, entry.as_reference().unwrap());
        assert_eq!(written.get(b"NM").unwrap().as_str().unwrap(), shape.id.as_bytes());
        assert_eq!(written.get(b"CreationDate").unwrap().as_str().unwrap(), DATE.as_bytes());
        assert_eq!(written.get(b"M").unwrap().as_str().unwrap(), LATER.as_bytes());
        assert!(written.get(b"T").is_err(), "no author");
        let read = read_foreign_shape(&document, &written).unwrap().shape;
        assert_eq!((read.kind, read.rect, read.endings), (shape.shape.kind, shape.shape.rect, shape.shape.endings));
    }
}

#[test]
fn a_patch_moves_then_restyles_the_foreign_shape_and_keeps_entry_order() {
    for kind in [ShapeKind::Square, ShapeKind::Circle, ShapeKind::Line, ShapeKind::Polygon, ShapeKind::PolyLine] {
        let (mut document, id, stream) = foreign_shape(kind, |_| ());
        let before = annots(&document);
        let net = patch(id, kind, 5.0, -10.0, ShapeStyle { width: Some(1.0), ..red() });
        crate::comments::write(&mut document, &with(page(0), |spec| spec.shape_patches = vec![net.clone()])).unwrap();
        assert_eq!(annots(&document), before, "{kind:?}: /Annots order kept");
        let after = get(&document, id);
        let read = read_foreign_shape(&document, &after).unwrap().shape;
        assert_eq!(read.rect, CropBox { left: 105.0, bottom: 490.0, right: 205.0, top: 550.0 }, "{kind:?}: moved first");
        assert_eq!((read.stroke.clone(), read.width), (vec![1.0, 0.0, 0.0], 1.0), "{kind:?}: then restyled");
        assert_eq!(after.get(b"M").unwrap().as_str().unwrap(), LATER.as_bytes(), "{kind:?}: the patch's own date");
        assert_ne!(after.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap(), stream);
        assert!(document.objects.contains_key(&stream), "{kind:?}: the writer never removes the old appearance (S10)");
        assert_eq!(after.get(b"T").unwrap().as_str().unwrap(), b"Reviewer", "{kind:?}: other keys stay");
    }
}

#[test]
fn a_move_only_patch_keeps_the_old_appearance_and_a_shared_old_appearance_survives_pruning() {
    let (mut moved, id, stream) = foreign_shape(ShapeKind::Square, |_| ());
    crate::comments::write(&mut moved, &with(page(0), |spec| spec.shape_patches = vec![patch(id, ShapeKind::Square, 1.0, 1.0, ShapeStyle::default())])).unwrap();
    assert_eq!(get(&moved, id).get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap(), stream, "a move keeps /AP (C5)");
    // C4: after a restyle, pruning keeps the old stream only while something else still uses it.
    let restyle = |shared: bool| {
        let (mut document, id, stream) = foreign_shape(ShapeKind::Square, |_| ());
        if shared {
            let page = *document.get_pages().values().next().unwrap();
            let other = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![0.into(), 0.into(), 20.into(), 20.into()], "AP" => dictionary! { "N" => stream } });
            let mut entries = annots(&document); entries.push(other.into());
            document.get_dictionary_mut(page).unwrap().set("Annots", entries);
        }
        crate::comments::write(&mut document, &with(page(0), |spec| spec.shape_patches = vec![patch(id, ShapeKind::Square, 0.0, 0.0, red())])).unwrap();
        crate::pdf_load::prune_unreachable(&mut document);
        document.objects.contains_key(&stream)
    };
    assert!(restyle(true), "a shared old appearance stays");
    assert!(!restyle(false), "an unshared one is pruned");
}

#[test]
fn the_same_plan_writes_the_same_bytes() {
    let plan = |id| with(page(0), |spec| { spec.shapes = vec![app(1, square())]; spec.shape_patches = vec![patch(id, ShapeKind::Line, 2.0, 3.0, ShapeStyle { endings: Some([LineEnding::None, LineEnding::Diamond]), ..red() })]; });
    let build = || { let (mut document, id, _) = foreign_shape(ShapeKind::Line, |_| ()); crate::comments::write(&mut document, &plan(id)).unwrap(); bytes(&mut document) };
    assert_eq!(build(), build());
}

#[test]
fn the_writer_refuses_a_patch_whose_target_does_not_check_out() {
    let refused = |build: &dyn Fn() -> (Document, ShapePatch)| { let (mut document, net) = build(); crate::comments::write(&mut document, &with(page(0), |spec| spec.shape_patches = vec![net])).unwrap_err() };
    // Not in that page's /Annots.
    assert!(refused(&|| { let (document, id, _) = foreign_shape(ShapeKind::Square, |_| ()); (document, patch((id.0 + 100, 0), ShapeKind::Square, 1.0, 0.0, ShapeStyle::default())) }).contains("not on that page"));
    // A generation that does not match.
    assert!(refused(&|| { let (document, id, _) = foreign_shape(ShapeKind::Square, |_| ()); (document, patch((id.0, 1), ShapeKind::Square, 1.0, 0.0, ShapeStyle::default())) }).contains("not on that page"));
    // Listed twice in the document (S2 is document-wide).
    assert!(refused(&|| {
        let (mut document, id, _) = foreign_shape(ShapeKind::Square, |_| ());
        let page = *document.get_pages().values().next().unwrap();
        document.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Reference(id), Object::Reference(id)]);
        (document, patch(id, ShapeKind::Square, 1.0, 0.0, ShapeStyle::default()))
    }).contains("more than once"));
    // A fingerprint that no longer matches: another subtype, or another /Rect.
    assert!(refused(&|| { let (document, id, _) = foreign_shape(ShapeKind::Square, |_| ()); (document, patch(id, ShapeKind::Circle, 1.0, 0.0, ShapeStyle::default())) }).contains("no longer matches"));
    assert!(refused(&|| { let (document, id, _) = foreign_shape(ShapeKind::Square, |_| ()); (document, ShapePatch { before: CropBox { left: 100.0, bottom: 500.0, right: 200.0, top: 561.0 }, ..patch(id, ShapeKind::Square, 1.0, 0.0, ShapeStyle::default()) }) }).contains("no longer matches"));
    // Not a shape.
    assert!(refused(&|| { let (document, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set("Subtype", "Text")); (document, patch(id, ShapeKind::Square, 1.0, 0.0, ShapeStyle::default())) }).contains("not a rectangle"));
    // The strict read and the patch functions refuse at write time: /Path refuses a move, /Rotate a restyle.
    assert!(refused(&|| { let (document, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set("Path", vec![Object::Array(vec![1.into(), 1.into()])])); (document, patch(id, ShapeKind::Square, 1.0, 0.0, ShapeStyle::default())) }).contains("/Path"));
    assert!(refused(&|| { let (document, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set("Rotate", 90)); (document, patch(id, ShapeKind::Square, 0.0, 0.0, red())) }).contains("/Rotate"));
}

#[test]
fn the_writer_refuses_a_patch_on_the_apps_own_annotation() {
    let (mut document, _, _) = foreign_shape(ShapeKind::Square, |_| ());
    let note = crate::comments::Note { id: uuid(9), rect: CropBox { left: 10.0, bottom: 10.0, right: 40.0, top: 40.0 }, contents: "n".into(), kind: crate::comments::AnnotationKind::Note, quads: None, created: Some(DATE.into()), modified: Some(DATE.into()) };
    crate::comments::write(&mut document, &with(page(0), |spec| spec.notes = vec![note])).unwrap();
    let noted = bytes(&mut document);
    let mut document = crate::pdf_load::load(&noted).unwrap();
    let owned = crate::comments::read_owned(&document).unwrap();
    assert_eq!(owned.app.len(), 1);
    let (&note_object, _) = owned.app.iter().next().unwrap();
    let target = ShapePatch { before: CropBox { left: 10.0, bottom: 10.0, right: 40.0, top: 40.0 }, ..patch(note_object, ShapeKind::Square, 1.0, 0.0, ShapeStyle::default()) };
    let error = crate::comments::write(&mut document, &with(page(0), |spec| { spec.notes = owned.notes[0].clone(); spec.shape_patches = vec![target]; })).unwrap_err();
    assert!(error.contains("one of the app's own"), "{error}");
}

#[test]
fn net_patches_add_moves_replace_style_values_and_vanish_when_nothing_is_left() {
    let (document, id, _) = foreign_shape(ShapeKind::Line, |_| ());
    let original = read_foreign_shape(&document, &get(&document, id)).unwrap().shape;
    let moved = net_patch(None, id, &original, &PatchChange::Move(2.0, 3.0), DATE).unwrap().unwrap();
    assert_eq!((moved.dx, moved.dy, moved.before, moved.kind), (2.0, 3.0, original.rect, ShapeKind::Line));
    let more = net_patch(Some(&moved), id, &original, &PatchChange::Move(1.0, -3.0), LATER).unwrap().unwrap();
    assert_eq!((more.dx, more.dy, more.modified.as_str()), (3.0, 0.0, LATER));
    let styled = net_patch(Some(&more), id, &original, &PatchChange::Style(red()), LATER).unwrap().unwrap();
    assert_eq!((styled.dx, styled.style.stroke.clone()), (3.0, Some(vec![1.0, 0.0, 0.0])));
    // Back to the original colour drops that value; back to no move and no style removes the patch.
    let back = net_patch(Some(&styled), id, &original, &PatchChange::Style(ShapeStyle { stroke: Some(original.stroke.clone()), ..ShapeStyle::default() }), LATER).unwrap().unwrap();
    assert_eq!(back.style, ShapeStyle::default());
    assert!(net_patch(Some(&back), id, &original, &PatchChange::Move(-3.0, 0.0), LATER).unwrap().is_none());
    assert!(net_patch(None, id, &original, &PatchChange::Move(f32::INFINITY, 0.0), LATER).is_err());
    assert!(same_change(&styled, &ShapePatch { modified: DATE.into(), ..styled.clone() }));
    assert!(!same_change(&styled, &more));
}

#[test]
fn any_patch_makes_the_next_save_a_full_rewrite_and_app_shapes_alone_do_not() {
    let (document, id, _) = foreign_shape(ShapeKind::Square, |_| ());
    let mut document = document;
    let source = bytes(&mut document);
    let mut session = crate::editor::EditSession::new(source, 1);
    assert!(!session.removes_saved_annotation());
    session.plan[0].shapes = vec![app(1, square())];
    assert!(!session.removes_saved_annotation(), "app shapes only add objects");
    session.plan[0].shape_patches = vec![patch(id, ShapeKind::Square, 1.0, 0.0, ShapeStyle::default())];
    assert!(session.removes_saved_annotation(), "a move replaces a saved dictionary (S18)");
    session.plan[0].shape_patches = vec![patch(id, ShapeKind::Square, 0.0, 0.0, red())];
    assert!(session.removes_saved_annotation(), "so does a restyle");
}

#[test]
fn snapshots_count_shape_and_patch_capacity() {
    let empty = crate::editor::snapshot_bytes(&vec![page(0)]);
    let mut shape = app(1, line([LineEnding::None; 2]));
    shape.shape.points.reserve(1_000);
    let mut net = patch((5, 0), ShapeKind::Square, 0.0, 0.0, red());
    net.style.interior = Some(Vec::with_capacity(64));
    let heap = shape.id.capacity() + shape.created.capacity() + shape.modified.capacity() + shape.shape.points.capacity() * 8 + (shape.shape.stroke.capacity() + shape.shape.interior.capacity()) * 4
        + net.modified.capacity() + (net.style.stroke.as_ref().unwrap().capacity() + 64) * 4;
    assert!(shape.shape.points.capacity() >= 1_002);
    let measured = with(page(0), |spec| { spec.shapes = vec![shape]; spec.shape_patches = vec![net]; });
    assert_eq!(crate::editor::snapshot_bytes(&measured) - empty, std::mem::size_of::<AppShape>() + std::mem::size_of::<ShapePatch>() + heap);
}
