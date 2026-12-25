//! Tests for text boxes in the editing plan and the writer's replay (P2-8 wiring; SM7 W1 to W12).
use super::*;
use crate::annotation_freetext::Align;
use crate::annotation_freetext_patch::tests::foreign_freetext;
use crate::annotation_shape_patch::ShapeStyle;
use crate::annotation_shape_plan::ShapePatch;
use crate::annotation_shapes::ShapeKind;

const DATE: &str = "D:20261225120000Z";
const LATER: &str = "D:20261225120500Z";

fn uuid(index: usize) -> String { format!("00000000-0000-4000-8000-{index:012x}") }
fn page(source: usize) -> PageSpec { PageSpec { source, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() } }
fn with(change: impl FnOnce(&mut PageSpec)) -> Vec<PageSpec> { let mut spec = page(0); change(&mut spec); vec![spec] }
pub(crate) fn plain(text: &str) -> FreeText {
    FreeText { rect: CropBox { left: 50.0, bottom: 300.0, right: 250.0, top: 400.0 }, inset: [0.0; 4], text: text.into(), font: DaFont { font: StandardFont::Helvetica, alias: false }, size: 12.0, text_colour: vec![0.0; 3], fill: Vec::new(), border_colour: Vec::new(), border_width: 0.0, opacity: 1.0, align: Align::Left, rotation: Rotation::R0 }
}
fn app(index: usize, freetext: FreeText) -> AppTextBox { AppTextBox { id: uuid(index), freetext, created: DATE.into(), modified: LATER.into() } }
const BEFORE: CropBox = CropBox { left: 100.0, bottom: 500.0, right: 300.0, top: 560.0 };
/// Net patches on the fixture's box: `/Rect` [100 500 300 560], "Hello world".
fn moved_by(object: ObjectId, dx: f32, dy: f32) -> TextBoxPatch { TextBoxPatch { object, before: BEFORE, source_text: None, dx, dy, style: FreeTextStyle::default(), text: None, modified: LATER.into() } }
fn red(object: ObjectId) -> TextBoxPatch { TextBoxPatch { source_text: Some(SourceText::of("Hello world")), style: FreeTextStyle { text_colour: Some(vec![1.0, 0.0, 0.0]), fill: None }, ..moved_by(object, 0.0, 0.0) } }
fn retext(object: ObjectId, text: &str) -> TextBoxPatch { TextBoxPatch { source_text: Some(SourceText::of("Hello world")), text: Some(text.into()), ..moved_by(object, 0.0, 0.0) } }
/// The fixture without its `/AcroForm`.
fn source(extra: impl FnOnce(&mut Dictionary)) -> (Document, ObjectId) {
    let (mut document, id, _) = foreign_freetext(|freetext, _| extra(freetext));
    document.catalog_mut().unwrap().remove(b"AcroForm");
    (document, id)
}
fn bytes(document: &mut Document) -> Vec<u8> { crate::pdf_load::prune_unreachable(document); let mut out = Vec::new(); document.save_to(&mut out).unwrap(); out }
fn annots(document: &Document) -> Vec<Object> { crate::comments::page_annots(document, document.get_pages()[&1]).unwrap().map(|(_, entries)| entries.to_vec()).unwrap_or_default() }
fn read(document: &Document, id: ObjectId) -> FreeText { read_foreign_freetext(document, document.get_dictionary(id).unwrap()).unwrap().edit.unwrap() }

/// W10: a saved text box has exactly the ruled keys and passes the strict read of other apps' boxes with the same
/// values, for every font, alignment, rotation and fill, after a save and reload.
#[test]
fn every_new_text_box_reads_back_as_the_same_editable_model() {
    let mut boxes = Vec::new();
    for font in StandardFont::ALL.into_iter().filter(|font| font.is_latin()) { for align in [Align::Left, Align::Centre, Align::Right] { for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
        let mut freetext = plain("Gr\u{fc}n \u{2014} \u{20ac}5 (a\\b)\nsecond line");
        freetext.font.font = font; freetext.align = align; freetext.rotation = rotation;
        match boxes.len() % 3 { 0 => {} 1 => { freetext.fill = vec![0.5]; freetext.text_colour = vec![0.25]; freetext.opacity = 0.35; } _ => { freetext.fill = vec![1.0, 1.0, 0.8]; freetext.size = 9.5; freetext.rect.left = 50.1; } }
        boxes.push(app(boxes.len() + 1, freetext));
    } } }
    assert_eq!(boxes.len(), 144);
    let (mut document, _) = source(|_| ());
    crate::comments::write(&mut document, &with(|spec| spec.text_boxes = boxes.clone())).unwrap();
    let saved = Document::load_mem(&bytes(&mut document)).unwrap();
    let entries = annots(&saved);
    assert_eq!(entries.len(), 145, "the other app's box stays first");
    assert!(!saved.catalog().unwrap().has(b"AcroForm"), "no form is made");
    for (entry, text_box) in entries[1..].iter().zip(&boxes) {
        let id = entry.as_reference().unwrap();
        let annotation = saved.get_dictionary(id).unwrap();
        assert_eq!(read(&saved, id), text_box.freetext);
        assert!(!read_foreign_freetext(&saved, annotation).unwrap().rich_text);
        let mut keys = annotation.iter().map(|(key, _)| String::from_utf8(key.clone()).unwrap()).collect::<Vec<_>>(); keys.sort();
        let mut expected = vec!["Type", "Subtype", "Rect", "Contents", "DA", "Q", "BS", "CA", "NM", "F", "P", "AP", "Subj", "CreationDate", "M"];
        if !text_box.freetext.fill.is_empty() { expected.push("C"); }
        if text_box.freetext.rotation != Rotation::R0 { expected.push("Rotate"); }
        expected.sort_unstable();
        assert_eq!(keys, expected);
        assert_eq!(annotation.get(b"NM").unwrap().as_str().unwrap(), text_box.id.as_bytes());
        assert_eq!(annotation.get(b"F").unwrap().as_i64().unwrap(), 4);
        assert_eq!(annotation.get(b"AP").unwrap().as_dict().unwrap().iter().map(|(key, _)| key.as_slice()).collect::<Vec<_>>(), [b"N".as_slice()]);
        assert_eq!((annotation.get(b"CreationDate").unwrap().as_str().unwrap(), annotation.get(b"M").unwrap().as_str().unwrap()), (DATE.as_bytes(), LATER.as_bytes()));
    }
    // W12: opened again, all of them are the app's own, and the other app's box is not.
    let owned = crate::comments::read_owned(&saved).unwrap();
    assert_eq!((owned.foreign, &owned.text_boxes[0]), (1, &boxes));
    let targets = PatchTargets::of(&saved, &owned);
    for (index, entry) in entries.iter().enumerate() { assert_eq!(targets.app_owned.contains(&entry.as_reference().unwrap()), index > 0); }
}

/// Required test 2: a page whose only change is a text box, a move, a colour or a new text is written.
#[test]
fn each_kind_of_text_box_change_alone_is_written() {
    let build = |change: &dyn Fn(&mut PageSpec, ObjectId)| { let (mut document, id) = source(|_| ()); crate::comments::write(&mut document, &with(|spec| change(spec, id))).unwrap(); (document, id) };
    let (document, _) = build(&|spec, _| spec.text_boxes = vec![app(1, plain("New"))]);
    assert_eq!(annots(&document).len(), 2);
    let (document, id) = build(&|spec, id| spec.text_patches = vec![moved_by(id, 5.0, -10.0)]);
    assert_eq!(read(&document, id).rect, CropBox { left: 105.0, bottom: 490.0, right: 305.0, top: 550.0 });
    let (document, id) = build(&|spec, id| spec.text_patches = vec![red(id)]);
    assert_eq!((read(&document, id).text_colour, read(&document, id).text), (vec![1.0, 0.0, 0.0], "Hello world".to_owned()));
    let (document, id) = build(&|spec, id| spec.text_patches = vec![retext(id, "Goodbye")]);
    assert_eq!(read(&document, id).text, "Goodbye");
    assert_eq!(document.get_dictionary(id).unwrap().get(b"M").unwrap().as_str().unwrap(), LATER.as_bytes());
}

/// Required test 3: the same plan writes the same bytes.
#[test]
fn the_same_plan_with_text_boxes_writes_the_same_bytes() {
    let build = || {
        let (mut document, id) = source(|_| ());
        let plan = with(|spec| { spec.text_boxes = vec![app(1, plain("One")), app(2, plain("Two"))]; spec.text_patches = vec![TextBoxPatch { dx: 2.0, dy: 3.0, text: Some("Changed".into()), ..red(id) }]; });
        crate::comments::write(&mut document, &plan).unwrap(); bytes(&mut document)
    };
    assert_eq!(build(), build());
}

/// W2, W5 and W8 at write time: a target that does not check out refuses the whole write.
#[test]
fn the_writer_refuses_a_text_box_patch_whose_target_does_not_check_out() {
    let refused = |extra: &dyn Fn(&mut Dictionary), net: &dyn Fn(ObjectId) -> TextBoxPatch| { let (mut document, id) = source(extra); crate::comments::write(&mut document, &with(|spec| spec.text_patches = vec![net(id)])).unwrap_err() };
    let nothing = |_: &mut Dictionary| ();
    assert_eq!(refused(&nothing, &|id| moved_by((id.0 + 100, 0), 1.0, 0.0)), TEXT_BOX_NOT_ON_PAGE.text);
    assert_eq!(refused(&nothing, &|id| moved_by((id.0, 1), 1.0, 0.0)), TEXT_BOX_NOT_ON_PAGE.text);
    assert_eq!(refused(&nothing, &|id| TextBoxPatch { before: CropBox { top: 561.0, ..BEFORE }, ..moved_by(id, 1.0, 0.0) }), CHANGED, "another /Rect");
    let other_text = |freetext: &mut Dictionary| freetext.set("Contents", Object::string_literal("Hello World"));
    for net in [red as fn(ObjectId) -> TextBoxPatch, |id| retext(id, "New")] { assert_eq!(refused(&other_text, &net), CHANGED, "the source text changed"); }
    assert!(refused(&|freetext| freetext.set("Subtype", "Square"), &|id| moved_by(id, 1.0, 0.0)).contains("not a text box"));
    for flags in [64, 128] { for net in [&|id| moved_by(id, 1.0, 0.0) as TextBoxPatch, &red as &dyn Fn(ObjectId) -> TextBoxPatch] { assert!(!refused(&|freetext| freetext.set("F", flags), net).is_empty(), "/F {flags}"); } }
    assert!(!refused(&|freetext| freetext.set("F", 512), &red).is_empty(), "LockedContents refuses a colour");
    let (mut document, id) = source(|freetext| freetext.set("F", 512));
    crate::comments::write(&mut document, &with(|spec| spec.text_patches = vec![moved_by(id, 1.0, 0.0)])).unwrap();
    // Listed twice.
    let (mut document, id) = source(|_| ());
    let first = document.get_pages()[&1];
    document.get_dictionary_mut(first).unwrap().set("Annots", vec![Object::Reference(id), Object::Reference(id)]);
    assert!(crate::comments::write(&mut document, &with(|spec| spec.text_patches = vec![moved_by(id, 1.0, 0.0)])).is_err());
    // A box that can only be moved.
    let turned = |freetext: &mut Dictionary| freetext.set("Rotate", 45);
    assert!(refused(&turned, &red).contains("It can be moved"));
    let (mut document, id) = source(turned);
    crate::comments::write(&mut document, &with(|spec| spec.text_patches = vec![moved_by(id, 1.0, 0.0)])).unwrap();
}

#[test]
fn a_new_text_box_with_a_value_the_app_does_not_write_refuses() {
    let refused = |change: fn(&mut AppTextBox)| { let mut text_box = app(1, plain("Text")); change(&mut text_box); validate_app_text_box(&text_box).unwrap_err() };
    validate_app_text_box(&app(1, plain("Text"))).unwrap();
    assert!(refused(|b| b.id = "x".into()).contains("UUID"));
    assert!(refused(|b| b.created = "today".into()).contains("date"));
    for text in ["", " \n "] { let mut text_box = app(1, plain(text)); assert_eq!(validate_app_text_box(&text_box).unwrap_err(), EMPTY_TEXT); text_box.freetext.text.push('a'); validate_app_text_box(&text_box).unwrap(); }
    assert!(refused(|b| b.freetext.text_colour.clear()).contains("text colour"));
    assert!(refused(|b| b.freetext.opacity = 0.0).contains("opacity"));
    for change in [|b: &mut AppTextBox| b.freetext.inset = [1.0; 4], |b: &mut AppTextBox| { b.freetext.border_width = 1.0; }, |b: &mut AppTextBox| b.freetext.font.alias = true] { assert!(refused(change).contains("does not write")); }
    for change in [|b: &mut AppTextBox| b.freetext.text = "\u{4e2d}".into(), |b: &mut AppTextBox| b.freetext.text = "a\u{a0}b".into(), |b: &mut AppTextBox| b.freetext.size = f32::NAN, |b: &mut AppTextBox| b.freetext.fill = vec![0.0; 4], |b: &mut AppTextBox| b.freetext.rect.right = f32::INFINITY, |b: &mut AppTextBox| b.freetext.text = "a".repeat(MAX_FREETEXT_CHARS + 1)] { refused(change); }
}

#[test]
fn a_text_box_patch_with_a_bad_value_refuses() {
    let id = (5, 0);
    for good in [moved_by(id, 1.0, 0.0), red(id), retext(id, "New"), TextBoxPatch { style: FreeTextStyle { fill: Some(Vec::new()), text_colour: None }, ..red(id) }] { validate_text_box_patch(&good).unwrap(); }
    for (label, bad) in [
        ("object 0", moved_by((0, 0), 1.0, 0.0)), ("no change", moved_by(id, 0.0, 0.0)), ("a delta that is not a number", moved_by(id, f32::NAN, 0.0)), ("a delta too far", moved_by(id, 2.1e7, 0.0)),
        ("an empty rectangle", TextBoxPatch { before: CropBox { right: 100.0, ..BEFORE }, ..moved_by(id, 1.0, 0.0) }), ("a date", TextBoxPatch { modified: "x".into(), ..moved_by(id, 1.0, 0.0) }),
        ("a move with source text", TextBoxPatch { source_text: Some(SourceText::of("a")), ..moved_by(id, 1.0, 0.0) }), ("a redraw without source text", TextBoxPatch { source_text: None, ..red(id) }),
        ("source text over 8 KiB", TextBoxPatch { source_text: Some(SourceText { bytes: 8193, sha256: [0; 32] }), ..red(id) }),
        ("no text colour", TextBoxPatch { style: FreeTextStyle { fill: None, text_colour: Some(Vec::new()) }, ..red(id) }), ("CMYK", TextBoxPatch { style: FreeTextStyle { fill: Some(vec![0.0; 4]), text_colour: None }, ..red(id) }),
        ("blank text", retext(id, " \n")), ("4,097 characters", retext(id, &"a".repeat(4097))),
    ] { assert!(validate_text_box_patch(&bad).is_err(), "{label}"); }
}

/// W3 and W7: one change per object across shapes and text boxes, ascending order, and each cap at its limit and one
/// over.
#[test]
fn plan_limits_pass_at_the_cap_and_refuse_one_over() {
    let check = |plan: &[PageSpec]| crate::comments::validate_plan(plan);
    let shape = |object| ShapePatch { object, kind: ShapeKind::Square, before: BEFORE, dx: 1.0, dy: 0.0, style: ShapeStyle::default(), modified: LATER.into() };
    check(&with(|spec| { spec.shape_patches = vec![shape((5, 0))]; spec.text_patches = vec![moved_by((6, 0), 1.0, 0.0)]; })).unwrap();
    assert!(check(&with(|spec| { spec.shape_patches = vec![shape((5, 0))]; spec.text_patches = vec![moved_by((5, 0), 1.0, 0.0)]; })).unwrap_err().contains("only one change"));
    assert!(check(&[with(|spec| spec.text_patches = vec![moved_by((5, 0), 1.0, 0.0)]).remove(0), PageSpec { source: 1, ..with(|spec| spec.text_patches = vec![moved_by((5, 0), 2.0, 0.0)]).remove(0) }]).unwrap_err().contains("only one change"), "on two pages");
    for objects in [[(6, 0), (5, 0)], [(5, 0), (5, 0)]] { assert!(check(&with(|spec| spec.text_patches = objects.map(|object| moved_by(object, 1.0, 0.0)).to_vec())).unwrap_err().contains("out of order")); }
    // 4,096 patches of both kinds together.
    let many = |count: u32| with(|spec| { spec.shape_patches = (1..=96).map(|n| shape((n, 0))).collect(); spec.text_patches = (97..=count).map(|n| moved_by((n, 0), 1.0, 0.0)).collect(); });
    check(&many(4096)).unwrap();
    assert!(check(&many(4097)).unwrap_err().contains("4,096"));
    // 1,000 app objects.
    let boxes = |count: usize| with(|spec| spec.text_boxes = (1..=count).map(|n| app(n, plain("a"))).collect());
    check(&boxes(1000)).unwrap();
    assert!(check(&boxes(1001)).unwrap_err().contains("1,000"));
    assert!(check(&with(|spec| spec.text_boxes = vec![app(1, plain("a")), app(1, plain("b"))])).unwrap_err().contains("duplicate"));
    // 1 MiB of redrawn text: 128 colour changes of 8 KiB, then one more byte.
    let source = |n: u32, bytes: usize| TextBoxPatch { source_text: Some(SourceText { bytes, sha256: [7; 32] }), ..red((n, 0)) };
    let redraws = |last: Option<usize>| with(|spec| { spec.text_patches = (1..=128).map(|n| source(n, 8192)).collect(); spec.text_patches.extend(last.map(|bytes| source(129, bytes))); });
    check(&redraws(None)).unwrap(); check(&redraws(Some(0))).unwrap();
    assert!(check(&redraws(Some(1))).unwrap_err().contains("1 MiB of redrawn text"));
    // 1 MiB of annotation text: new text of patches and app text boxes together.
    let full = "\u{e9}".repeat(4096); assert_eq!(full.len(), 8192);
    let texts = |extra: bool| with(|spec| { spec.text_patches = (1..=64).map(|n| retext((n, 0), &full)).collect(); spec.text_boxes = (1..=64).map(|n| app(n, plain(&full))).collect(); if extra { spec.text_boxes.push(app(65, plain("a"))); } });
    check(&texts(false)).unwrap();
    check(&texts(true)).unwrap_err();
}

/// A net patch drops values equal to the source, holds the source text only while the box is redrawn, and refuses what
/// `/F` forbids.
#[test]
fn a_net_patch_merges_and_drops_what_equals_the_source() {
    let (document, id) = source(|_| ());
    let annotation = document.get_dictionary(id).unwrap();
    let original = read_foreign_freetext(&document, annotation).unwrap();
    let net = |current: Option<&TextBoxPatch>, change: TextBoxChange| net_patch(&document, current, id, annotation, &original, &change, LATER);
    let edit = |fill: Option<Vec<f32>>, text_colour: Option<Vec<f32>>, text: Option<&str>| TextBoxChange::Edit { style: FreeTextStyle { fill, text_colour }, text: text.map(str::to_owned) };
    let first = net(None, TextBoxChange::Move(5.0, 0.0)).unwrap().unwrap();
    assert_eq!(first, moved_by(id, 5.0, 0.0));
    let second = net(Some(&first), edit(None, Some(vec![1.0, 0.0, 0.0]), None)).unwrap().unwrap();
    assert_eq!(second, TextBoxPatch { dx: 5.0, ..red(id) });
    let third = net(Some(&second), edit(None, None, Some("New"))).unwrap().unwrap();
    assert_eq!((third.text.as_deref(), &third.style), (Some("New"), &second.style));
    let mut expected = original.edit.clone().unwrap(); expected.rect.left += 5.0; expected.rect.right += 5.0; expected.text = "New".into(); expected.text_colour = vec![1.0, 0.0, 0.0];
    assert_eq!(patched(original.edit.as_ref().unwrap(), Some(&third)), expected);
    let back = net(Some(&third), edit(None, Some(original.edit.as_ref().unwrap().text_colour.clone()), Some("Hello world"))).unwrap().unwrap();
    assert_eq!(back, first, "the source text is not held for a move");
    assert_eq!(net(Some(&back), TextBoxChange::Move(-5.0, 0.0)).unwrap(), None);
    assert_eq!(net(None, edit(None, None, Some("  "))).unwrap_err(), EMPTY_TEXT);
    assert!(net(None, TextBoxChange::Move(f32::INFINITY, 0.0)).is_err());
    let (document, id) = source(|freetext| freetext.set("F", 512));
    let annotation = document.get_dictionary(id).unwrap();
    let original = read_foreign_freetext(&document, annotation).unwrap();
    assert!(net_patch(&document, None, id, annotation, &original, &edit(None, None, Some("New")), LATER).is_err());
    assert!(net_patch(&document, None, id, annotation, &original, &TextBoxChange::Move(1.0, 0.0), LATER).is_ok());
}
