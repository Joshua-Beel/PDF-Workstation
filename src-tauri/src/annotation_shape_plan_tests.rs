//! Tests for shapes in the editing plan and the writer's replay (P2-10 8b; SM7 S7 to S11, S13, S16, S18).
use super::*;
use crate::annotation_shape_patch::tests::foreign_shape;
use crate::annotation_shapes::tests::{line, square};
use crate::annotation_shapes::LineEnding;
use lopdf::{dictionary, Dictionary};

const DATE: &str = "D:20261207120000Z";
const LATER: &str = "D:20261207120500Z";

fn uuid(index: u32) -> String { format!("00000000-0000-4000-8000-{index:012x}") }
fn page(source: usize) -> PageSpec { PageSpec { source, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() } }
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
    assert!(error.contains("1,000 notes, highlights, drawings, shapes and text boxes"), "{error}");
    // The 1,000 is shared: notes, drawings and shapes together (code review P3 9).
    let note = |index: u32| crate::comments::Note { id: uuid(10_000 + index), rect: CropBox { left: 10.0, bottom: 10.0, right: 40.0, top: 40.0 }, contents: "n".into(), kind: crate::comments::AnnotationKind::Note, quads: None, created: Some(DATE.into()), modified: Some(DATE.into()) };
    let mixed = |shapes: u32| with(page(0), |spec| { spec.notes = (0..300).map(note).collect(); spec.drawings = (0..300).map(|_| crate::comments::drawing_tests::drawing(1, 2)).collect(); spec.shapes = (1..=shapes).map(|index| app(index, square())).collect(); });
    crate::comments::validate_plan(&mixed(400)).unwrap();
    assert!(crate::comments::validate_plan(&mixed(401)).unwrap_err().contains("1,000 notes, highlights, drawings, shapes and text boxes"));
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
    // A line or polyline is drawn only by its stroke: a fill alone, or a width of 0, would draw nothing (code review P3 2).
    let polyline = || { let mut shape = line([LineEnding::None; 2]); shape.kind = ShapeKind::PolyLine; shape.points.push((280.0, 60.0)); shape };
    for (label, open) in [("line", line([LineEnding::None; 2])), ("polyline", polyline())] {
        let mut fill_only = open.clone(); fill_only.stroke.clear(); fill_only.interior = vec![0.0, 0.0, 1.0];
        let mut hairline = open.clone(); hairline.width = 0.0;
        for (case, shape) in [("fill only", fill_only), ("width 0", hairline)] {
            assert_eq!(validate_app_shape(&app(9, shape.clone())).unwrap_err(), crate::annotation_shape_plan::OPEN_SHAPE_NEEDS_STROKE, "{label} {case}");
            assert_eq!(crate::annotation_shapes::prepare_shape(&uuid(9), &shape, Some(DATE), Some(DATE)).err().unwrap(), crate::annotation_shape_plan::OPEN_SHAPE_NEEDS_STROKE, "{label} {case}: the writer refuses it too");
        }
        validate_app_shape(&app(9, open)).unwrap();
    }
    // A closed shape filled with no stroke, or with a width of 0, is still drawn by its fill.
    let mut filled = app(10, square()); filled.shape.stroke.clear(); filled.shape.interior = vec![1.0, 1.0, 0.0]; filled.shape.width = 0.0;
    validate_app_shape(&filled).unwrap();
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
        ("object 0 (the journal refuses it, J1)", ShapePatch { object: (0, 0), ..valid.clone() }),
        ("object 0 of another generation", ShapePatch { object: (0, 65_535), ..valid.clone() }),
    ] {
        assert!(crate::comments::validate_plan(&with(page(0), |spec| spec.shape_patches = vec![bad])).is_err(), "{label}");
    }
    // S16: 4,096 patches pass and the 4,097th refuses (code review P3 5).
    let many = |count: u32| with(page(0), |spec| spec.shape_patches = (1..=count).map(|number| patch((number, 0), ShapeKind::Square, 1.0, 0.0, ShapeStyle::default())).collect());
    crate::comments::validate_plan(&many(MAX_SHAPE_PATCHES as u32)).unwrap();
    assert!(crate::comments::validate_plan(&many(MAX_SHAPE_PATCHES as u32 + 1)).unwrap_err().contains("4,096"));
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
        let new_appearance = after.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
        assert_ne!(new_appearance, stream);
        // S13: the restyle runs after the move, so its new appearance is drawn in the moved /Rect (code review P3 6).
        let bbox = document.get_object(new_appearance).unwrap().as_stream().unwrap().dict.get(b"BBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
        assert_eq!(bbox, vec![105.0, 490.0, 205.0, 550.0], "{kind:?}: the new /AP BBox is the moved /Rect");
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

/// S8 (code review P3 4): a patch is checked against the `/Annots` of the page it is planned on. The shape is listed on
/// the second page; the same patch planned on the first page refuses, and on the second it is written.
#[test]
fn a_patch_planned_on_another_page_than_its_shape_refuses() {
    let two_pages = || {
        let (mut document, id, _) = foreign_shape(ShapeKind::Square, |_| ());
        let pages = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        let shape_page = *document.get_pages().values().next().unwrap();
        let first = document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()] });
        document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![first.into(), shape_page.into()], "Count" => 2 }));
        (document, id)
    };
    let (mut document, id) = two_pages();
    let net = patch(id, ShapeKind::Square, 1.0, 0.0, ShapeStyle::default());
    let error = crate::comments::write(&mut document, &[with(page(0), |spec| spec.shape_patches = vec![net.clone()]).remove(0), page(1)]).unwrap_err();
    assert_eq!(error, crate::annotation_shape_survey::NOT_ON_PAGE.text);
    let (mut document, id) = two_pages();
    crate::comments::write(&mut document, &[page(0), with(page(1), |spec| spec.shape_patches = vec![net.clone()]).remove(0)]).unwrap();
    assert_eq!(read_foreign_shape(&document, &get(&document, id)).unwrap().shape.rect.left, 101.0);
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
    // Interior and endings work the same: set, then back to the source's own values, leaves nothing (code review P3 7).
    let changed = ShapeStyle { interior: Some(vec![0.0, 1.0, 0.0]), endings: Some([LineEnding::Diamond, LineEnding::Slash]), ..ShapeStyle::default() };
    let restyled = net_patch(None, id, &original, &PatchChange::Style(changed.clone()), DATE).unwrap().unwrap();
    assert_eq!(restyled.style, changed);
    let restored = ShapeStyle { interior: Some(original.interior.clone()), endings: Some(original.endings), ..ShapeStyle::default() };
    assert!(net_patch(Some(&restyled), id, &original, &PatchChange::Style(restored.clone()), LATER).unwrap().is_none(), "back to the original interior and endings removes the patch");
    let half = net_patch(Some(&restyled), id, &original, &PatchChange::Style(ShapeStyle { endings: Some(original.endings), ..ShapeStyle::default() }), LATER).unwrap().unwrap();
    assert_eq!(half.style, ShapeStyle { interior: Some(vec![0.0, 1.0, 0.0]), ..ShapeStyle::default() }, "only the endings value is dropped");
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
    // A dashed, inset rectangle beside it, and a line patch with interior and endings (code review P3 8).
    let mut dashed = app(2, square()); dashed.shape.inset = [2.0, 3.0, 4.0, 5.0];
    let mut dash = Vec::with_capacity(32); dash.extend([3.0, 2.0]); let dash_capacity = dash.capacity(); dashed.shape.dash = Some(dash);
    let mut net = patch((5, 0), ShapeKind::Line, 0.0, 0.0, red());
    net.style.interior = Some(Vec::with_capacity(64));
    net.style.endings = Some([LineEnding::OpenArrow, LineEnding::None]);
    let heap = shape.id.capacity() + shape.created.capacity() + shape.modified.capacity() + shape.shape.points.capacity() * 8 + (shape.shape.stroke.capacity() + shape.shape.interior.capacity()) * 4
        + dashed.id.capacity() + dashed.created.capacity() + dashed.modified.capacity() + (dashed.shape.stroke.capacity() + dashed.shape.interior.capacity() + dash_capacity) * 4
        + net.modified.capacity() + (net.style.stroke.as_ref().unwrap().capacity() + 64) * 4;
    assert!(shape.shape.points.capacity() >= 1_002);
    assert!(dash_capacity >= 32);
    let measured = with(page(0), |spec| { spec.shapes = vec![shape, dashed]; spec.shape_patches = vec![net]; });
    let shapes = measured[0].shapes.capacity();
    assert_eq!(crate::editor::snapshot_bytes(&measured) - empty, shapes * std::mem::size_of::<AppShape>() + std::mem::size_of::<ShapePatch>() + heap);
}

/// SM5 journal review P3 (c): every shape kind, every line ending at both ends, every patch subtype (but Ink), and
/// line and polyline patches with interior and endings, map into a journal record, encode, decode and map back
/// unchanged, floats bit for bit.
#[test]
fn every_kind_ending_and_subtype_round_trips_through_the_journal() {
    use crate::recovery_journal::{decode_recovery, encode_recovery, RecoveryEditState, RecoveryPage, RecoveryRecord, SourceIdentity};
    let polygon = |kind: ShapeKind| { let mut shape = line([LineEnding::None; 2]); shape.kind = kind; shape.points.push((280.0, 60.0)); shape };
    let mut shapes: Vec<AppShape> = Vec::new();
    let mut dashed = square(); dashed.inset = [2.0, 3.0, 4.0, 5.0]; dashed.dash = Some(vec![3.0, 2.0, 0.5]); dashed.interior = vec![0.25, 0.5, 0.75, 1.0];
    shapes.push(app(1, dashed));
    let mut oval = square(); oval.kind = ShapeKind::Circle; oval.opacity = 0.35; oval.stroke = vec![0.1];
    shapes.push(app(2, oval));
    shapes.push(app(3, polygon(ShapeKind::Polygon)));
    for (index, (start, end)) in LineEnding::ALL.iter().zip(LineEnding::ALL.iter().rev()).enumerate() {
        shapes.push(app(10 + index as u32, line([*start, *end])));
        let mut open = polygon(ShapeKind::PolyLine); open.endings = [*end, *start];
        shapes.push(app(30 + index as u32, open));
    }
    for shape in &mut shapes { shape.shape.points.iter_mut().for_each(|point| point.1 = f32::from_bits(point.1.to_bits() + 1)); shape.shape.rect = fitted_rect(&shape.shape).unwrap(); }
    let kinds = [ShapeKind::Square, ShapeKind::Circle, ShapeKind::Line, ShapeKind::Polygon, ShapeKind::PolyLine];
    let mut patches: Vec<ShapePatch> = kinds.iter().enumerate().map(|(index, kind)| patch((index as u32 + 1, 0), *kind, 0.1, -0.0, ShapeStyle { width: Some(0.5), ..red() })).collect();
    for (number, kind) in [(6, ShapeKind::Line), (7, ShapeKind::PolyLine)] {
        patches.push(patch((number, 3), kind, 0.0, 0.0, ShapeStyle { interior: Some(Vec::new()), endings: Some([LineEnding::RClosedArrow, LineEnding::Butt]), ..ShapeStyle::default() }));
        patches.push(patch((number + 10, 0), kind, 1.0, 0.0, ShapeStyle { interior: Some(vec![0.0, 1.0, 0.0]), endings: Some([LineEnding::Slash, LineEnding::ROpenArrow]), ..ShapeStyle::default() }));
    }
    patches.sort_by_key(|patch| patch.object);
    let plan = with(page(0), |spec| { spec.shapes = shapes.clone(); spec.shape_patches = patches.clone(); });
    crate::comments::validate_plan(&plan).unwrap();
    let identity = SourceIdentity { bytes: 1, sha256: [7; 32] };
    let record = RecoveryRecord { active: true, generation: 1, revision: 1, current_page: 0, source_pages: 1, source: identity,
        edit_state: RecoveryEditState { pages: vec![RecoveryPage { source: 0, shapes: shapes.iter().map(journal::shape).collect(), patches: patches.iter().map(journal::patch).collect(), ..Default::default() }], marks: None, ..Default::default() } };
    let decoded = decode_recovery(&encode_recovery(&record).unwrap(), identity, None, 0).unwrap();
    assert_eq!(decoded, record);
    let page = &decoded.edit_state.pages[0];
    let back_shapes = page.shapes.iter().map(journal::restored_shape).collect::<Vec<_>>();
    let back_patches = page.patches.iter().map(journal::restored_patch).collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(back_shapes, shapes);
    assert_eq!(back_patches, patches);
    let bits = |shapes: &[AppShape]| shapes.iter().flat_map(|shape| shape.shape.points.iter().flat_map(|(x, y)| [x.to_bits(), y.to_bits()])).collect::<Vec<_>>();
    assert_eq!(bits(&back_shapes), bits(&shapes));
    assert_eq!(back_patches.iter().map(|patch| patch.dy.to_bits()).collect::<Vec<_>>(), patches.iter().map(|patch| patch.dy.to_bits()).collect::<Vec<_>>(), "-0.0 stays -0.0");
    // Every kind, ending and subtype was covered.
    assert!(kinds.iter().all(|kind| shapes.iter().any(|shape| shape.shape.kind == *kind)));
    assert!(LineEnding::ALL.iter().all(|ending| shapes.iter().any(|shape| shape.shape.endings[0] == *ending) && shapes.iter().any(|shape| shape.shape.endings[1] == *ending)));
    assert!(kinds.iter().all(|kind| patches.iter().any(|patch| patch.kind == *kind)));
}

/// SM5 journal review P3 (e): the plan's move limit is the journal's.
#[test]
fn the_plan_move_limit_is_the_journals() {
    assert_eq!(MAX_PATCH_DELTA, crate::recovery_journal::MAX_MOVE);
}

/// SM7 INFO-1 on 0fa44e3: a restyle never leaves another app's line or polyline with no stroke to draw it. The patch
/// check and the restyle itself both refuse an empty stroke and a width of 0, and the dictionary stays as it was.
#[test]
fn a_restyle_cannot_empty_the_stroke_or_zero_the_width_of_another_apps_line() {
    let empty = || ShapeStyle { stroke: Some(Vec::new()), ..ShapeStyle::default() };
    let hairline = || ShapeStyle { width: Some(0.0), ..ShapeStyle::default() };
    for kind in [ShapeKind::Line, ShapeKind::PolyLine] {
        for (case, style) in [("empty stroke", empty()), ("width 0", hairline())] {
            assert_eq!(validate_shape_patch(&patch((7, 0), kind, 1.0, 0.0, style.clone())).unwrap_err(), OPEN_SHAPE_NEEDS_STROKE, "{kind:?} {case}");
            let (mut document, id, _) = foreign_shape(kind, |_| ());
            let (before, objects) = (get(&document, id), document.objects.len());
            assert_eq!(restyle_foreign_shape(&mut document, id, &style, LATER).unwrap_err(), OPEN_SHAPE_NEEDS_STROKE, "{kind:?} {case}");
            assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (format!("{before:?}"), objects), "{kind:?} {case}: nothing changed");
        }
        // A line with no /C stays unrestylable unless the edit gives it a colour.
        let (mut document, id, _) = foreign_shape(kind, |shape| { shape.remove(b"C"); });
        assert_eq!(restyle_foreign_shape(&mut document, id, &ShapeStyle { width: Some(3.0), ..ShapeStyle::default() }, LATER).unwrap_err(), OPEN_SHAPE_NEEDS_STROKE, "{kind:?}");
        restyle_foreign_shape(&mut document, id, &ShapeStyle { width: Some(3.0), ..red() }, LATER).unwrap();
    }
    // A closed shape is still drawn by its fill, so both stay allowed on it.
    validate_shape_patch(&patch((7, 0), ShapeKind::Square, 0.0, 0.0, empty())).unwrap();
    validate_shape_patch(&patch((7, 0), ShapeKind::Square, 0.0, 0.0, hairline())).unwrap();
}

/// P2-10 8c: the annotation list shows another app's shape where its planned move puts it.
#[test]
fn a_planned_move_shifts_the_listed_rect_of_its_own_shape_only() {
    use crate::annotation_shape_survey::{Access, AnnotationRef, ShapeAccess};
    let offered = Access { allowed: true, reason: None };
    let access = ShapeAccess { object: Some(AnnotationRef::from((7, 0))), rect: Some(CropBox { left: 100.0, bottom: 500.0, right: 200.0, top: 560.0 }), moving: offered.clone(), styling: offered, unseen: false, line: None, arrow: false, held: false };
    let moved = moved_access(&access, &[patch((7, 0), ShapeKind::Square, 5.0, -10.0, ShapeStyle::default())]);
    assert_eq!(moved.rect, Some(CropBox { left: 105.0, bottom: 490.0, right: 205.0, top: 550.0 }));
    assert_eq!(moved_access(&access, &[patch((8, 0), ShapeKind::Square, 5.0, -10.0, ShapeStyle::default())]), access);
    assert_eq!(moved_access(&access, &[]), access);
}

/// SM7 N1 on 7e71faa: `/F` ReadOnly and Locked refuse a move and a restyle, LockedContents a restyle only, and an
/// unreadable `/F` both, in the survey's offers and in the writer. A refusal changes nothing.
#[test]
fn a_locked_or_read_only_shape_is_neither_offered_nor_changed() {
    use crate::annotation_shape_survey::{shape_access, ReadBudget, ReferenceCounts};
    let cases: [(Object, bool, bool); 6] = [(Object::Integer(4), true, true), (Object::Integer(4 | 64), false, false), (Object::Integer(4 | 128), false, false), (Object::Integer(4 | 512), true, false), (Object::Name(b"Locked".to_vec()), false, false), (Object::Real(4.5), false, false)];
    for (flags, moves, styles) in cases {
        let (document, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set("F", flags.clone()));
        let access = shape_access(&document, &Object::Reference(id), &ReferenceCounts::of(&document), &std::collections::HashSet::new(), &mut ReadBudget::default());
        assert_eq!((access.moving.allowed, access.styling.allowed), (moves, styles), "{flags:?}");
        for (allowed, offer) in [(moves, access.moving), (styles, access.styling)] { assert!(allowed || offer.reason.unwrap().code != "unreadable", "{flags:?}: a fixed reason of its own"); }
        let before = format!("{:?}", get(&document, id));
        let mut moved = document.clone();
        assert_eq!(move_foreign_shape(&mut moved, id, 1.0, 1.0, LATER).is_ok(), moves, "{flags:?}");
        if !moves { assert_eq!(format!("{:?}", get(&moved, id)), before, "{flags:?}"); }
        let mut restyled = document.clone();
        let result = restyle_foreign_shape(&mut restyled, id, &red(), LATER);
        assert_eq!(result.is_ok(), styles, "{flags:?}: {result:?}");
        if !styles { assert_eq!((format!("{:?}", get(&restyled, id)), restyled.objects.len()), (before, document.objects.len()), "{flags:?}"); }
    }
    // Hidden or NoView: still offered from the list, with no on-page target.
    for flags in [2, 32] {
        let (document, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set("F", flags));
        assert!(shape_access(&document, &Object::Reference(id), &ReferenceCounts::of(&document), &std::collections::HashSet::new(), &mut ReadBudget::default()).unseen, "{flags}");
    }
}

/// SM7 N2 on 7e71faa: a restyle cannot leave another app's rectangle, oval or polygon with neither line nor fill.
#[test]
fn a_restyle_cannot_leave_another_apps_closed_shape_drawing_nothing() {
    for kind in [ShapeKind::Square, ShapeKind::Circle, ShapeKind::Polygon] {
        let (mut document, id, _) = foreign_shape(kind, |shape| { shape.remove(b"C"); });
        let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
        let no_fill = ShapeStyle { interior: Some(Vec::new()), ..ShapeStyle::default() };
        assert_eq!(restyle_foreign_shape(&mut document, id, &no_fill, LATER).unwrap_err(), CLOSED_SHAPE_NEEDS_PAINT, "{kind:?}");
        assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "{kind:?}: nothing changed");
        // With a line colour in the same edit the fill may go.
        restyle_foreign_shape(&mut document, id, &ShapeStyle { interior: Some(Vec::new()), ..red() }, LATER).unwrap();
    }
}
