//! SM7 tagged-comments ruling, conditions 3 to 8, 14 and 15. The rest of it is in `tagged_comments_tests.rs`.
use super::*;
use crate::annotation_freetext_plan::TextBoxChange;
use crate::annotation_shape_patch::{tests::foreign_shape, ShapeStyle};
use crate::annotation_shape_plan::{PatchChange, ShapePatch};
use crate::annotation_shapes::ShapeKind;
use crate::editor::{EditSession, PageEdit};
use crate::outline_edit::BookmarkOp;
use lopdf::Stream;
use std::time::Instant;

const KINDS: [ShapeKind; 5] = [ShapeKind::Square, ShapeKind::Circle, ShapeKind::Line, ShapeKind::Polygon, ShapeKind::PolyLine];
const NOTE: CropBox = CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 };
/// Stands for tag text. No refusal may repeat it.
const MARKER: &str = "PrivateTagText";
const DAMAGE: &[u8] = b"PdfWorkstationTestDamage";

/// `EditSession::export` calls this in test builds just before it serializes: a source whose catalog asks for it gets
/// a copy with damaged tags, which the check must refuse whichever way the copy was asked for.
pub(crate) fn damage(document: &mut Document) {
    let Some(kind) = document.catalog().ok().and_then(|catalog| catalog.get(DAMAGE).ok()).and_then(|kind| kind.as_i64().ok()) else { return };
    let page = document.get_pages()[&1];
    match kind {
        1 => { let tree = document.catalog().unwrap().get(b"StructTreeRoot").unwrap().as_reference().unwrap(); document.get_dictionary_mut(tree).unwrap().set("K", Object::Null); }
        2 => document.get_dictionary_mut(page).unwrap().set("Tabs", "R"),
        3 => { document.catalog_mut().unwrap().remove(b"MarkInfo"); }
        _ => { let shape = document.get_dictionary(page).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].as_reference().unwrap(); document.get_dictionary_mut(shape).unwrap().set("StructParent", 8); }
    }
}

struct Parts { pages: [ObjectId; 2], shape: ObjectId, look: ObjectId, text_box: ObjectId, text_look: ObjectId, tree: ObjectId, figure: ObjectId, parents: ObjectId, bookmark: ObjectId }

fn text(value: &str) -> Object { Object::string_literal(value) }

/// Two tagged pages: page one has another app's shape and page two its text box, both tagged through `/OBJR` and
/// `/StructParent`; two bookmarks, the first with `/SE`; and tag text in every key that can hold it.
fn tagged_document(kind: ShapeKind) -> (Document, Parts) {
    let (mut document, shape, look) = foreign_shape(kind, |_| {});
    let first = document.get_pages()[&1];
    let nodes = document.get_dictionary(first).unwrap().get(b"Parent").unwrap().as_reference().unwrap();
    let content = |document: &mut Document| document.add_object(Stream::new(Dictionary::new(), b"/P << /MCID 0 >> BDC 10 10 50 50 re f EMC".to_vec()));
    let (one, two) = (content(&mut document), content(&mut document));
    let second = document.add_object(dictionary! { "Type" => "Page", "Parent" => nodes, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Contents" => two, "StructParents" => 1, "Tabs" => "S" });
    let page = document.get_dictionary_mut(first).unwrap();
    page.set("Contents", one); page.set("StructParents", 0); page.set("Tabs", "S"); page.set("Resources", dictionary! {});
    let pages = document.get_dictionary_mut(nodes).unwrap();
    pages.set("Kids", vec![first.into(), second.into()]); pages.set("Count", 2);
    let (other, freetext, _) = crate::annotation_freetext_patch::tests::foreign_freetext(|_, _| {});
    let mut freetext = other.get_dictionary(freetext).unwrap().clone();
    let text_look = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 200.into(), 60.into()] }, b"BT (Hello world) Tj ET".to_vec()));
    freetext.set("AP", dictionary! { "N" => text_look }); freetext.set("StructParent", 9);
    let text_box = document.add_object(freetext);
    document.get_dictionary_mut(second).unwrap().set("Annots", vec![text_box.into()]);
    let (tree, section, paragraph, figure, parents) = (document.new_object_id(), document.new_object_id(), document.new_object_id(), document.new_object_id(), document.new_object_id());
    let mut insert = |id: ObjectId, dict: Dictionary| { document.objects.insert(id, dict.into()); };
    insert(tree, dictionary! { "Type" => "StructTreeRoot", "K" => vec![section.into()], "ParentTree" => parents, "ParentTreeNextKey" => 10, "RoleMap" => dictionary! { "Head" => "H1" } });
    insert(section, dictionary! { "Type" => "StructElem", "S" => "Sect", "P" => tree, "K" => vec![paragraph.into(), figure.into()], "T" => text(MARKER) });
    insert(paragraph, dictionary! { "Type" => "StructElem", "S" => "P", "P" => section, "Pg" => first, "K" => vec![0.into(), dictionary! { "Type" => "MCR", "Pg" => second, "MCID" => 0 }.into()], "ActualText" => text(MARKER), "E" => text(MARKER), "A" => dictionary! { "O" => "Layout", "SpaceBefore" => Object::Real(1.5) } });
    insert(figure, dictionary! { "Type" => "StructElem", "S" => "Annot", "P" => section, "Pg" => first, "K" => vec![dictionary! { "Type" => "OBJR", "Obj" => shape, "Pg" => first }.into(), dictionary! { "Type" => "OBJR", "Obj" => text_box, "Pg" => second }.into()], "Alt" => text(MARKER) });
    insert(parents, dictionary! { "Nums" => vec![0.into(), vec![paragraph.into()].into(), 1.into(), vec![paragraph.into()].into(), 7.into(), figure.into(), 9.into(), figure.into()] });
    let (outlines, bookmark, other) = (document.new_object_id(), document.new_object_id(), document.new_object_id());
    let dest = |page: ObjectId| vec![page.into(), "Fit".into()];
    document.objects.insert(bookmark, dictionary! { "Title" => text(MARKER), "Parent" => outlines, "Next" => other, "Dest" => dest(first), "SE" => paragraph }.into());
    document.objects.insert(other, dictionary! { "Title" => text("Two"), "Parent" => outlines, "Prev" => bookmark, "Dest" => vec![1.into(), "Fit".into()], "SE" => figure }.into());
    document.objects.insert(outlines, dictionary! { "Type" => "Outlines", "First" => bookmark, "Last" => other, "Count" => 2 }.into());
    let metadata = document.add_object(Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, b"<x:xmpmeta xmlns:pdfuaid=\"http://www.aiim.org/pdfua/ns/id/\"><pdfuaid:part>1</pdfuaid:part></x:xmpmeta>".to_vec()));
    let catalog = document.catalog_mut().unwrap();
    catalog.set("StructTreeRoot", tree); catalog.set("MarkInfo", dictionary! { "Marked" => true }); catalog.set("Lang", text("en-US")); catalog.set("Outlines", outlines); catalog.set("Metadata", metadata);
    (document, Parts { pages: [first, second], shape, look, text_box, text_look, tree, figure, parents, bookmark })
}

fn bytes(mut document: Document) -> Vec<u8> { let mut out = Vec::new(); document.save_to(&mut out).unwrap(); out }
fn load(bytes: &[u8]) -> Document { crate::pdf_load::load(bytes).unwrap() }
fn tagged(kind: ShapeKind, change: impl FnOnce(&mut Document, &Parts)) -> (Vec<u8>, Parts) {
    let (mut document, parts) = tagged_document(kind);
    change(&mut document, &parts);
    (bytes(document), parts)
}
fn red() -> PatchChange { PatchChange::Style(ShapeStyle { stroke: Some(vec![1.0, 0.0, 0.0]), ..ShapeStyle::default() }) }
fn get(document: &Document, id: ObjectId) -> &Dictionary { document.get_dictionary(id).unwrap() }

type Step = (&'static str, fn(&mut EditSession, &Parts));
fn rotate(session: &mut EditSession, _: &Parts) { session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap(); }
fn crop(session: &mut EditSession, _: &Parts) { session.apply(PageEdit::Crop { page: 1, crop: CropBox { left: 10.25, bottom: 20.0, right: 500.0, top: 700.0 } }).unwrap(); }
fn bookmarks(session: &mut EditSession, _: &Parts) {
    let view = session.bookmark_view();
    let mut edit = |op| { let version = session.bookmark_view().version; session.bookmark_edit(version, op).unwrap(); };
    edit(BookmarkOp::Rename { uid: view.entries[0].uid, title: "Renamed".into() });
    edit(BookmarkOp::Add { page: 1, title: "Added".into(), after: Some(view.entries[0].uid) });
    edit(BookmarkOp::MoveUp { uid: view.entries[1].uid });
}
fn labels(session: &mut EditSession, _: &Parts) { let version = session.label_view().version; session.label_edit(version, crate::page_label_edit::LabelOp::Set { start_page: 1, style: None, prefix: "A".into(), first: 1 }).unwrap(); }
fn note(session: &mut EditSession, _: &Parts) { let plan = session.proposed_comment(Some((0, NOTE)), None, Some("note")).unwrap(); session.commit_comments(plan); }
fn drawing(session: &mut EditSession, _: &Parts) {
    let ink = crate::comments::Ink { strokes: vec![vec![(20.0, 20.0), (60.0, 80.0)]], width: 2.0, color: [1.0, 0.0, 0.0], opacity: 1.0 };
    let plan = session.proposed_drawing(1, ink).unwrap(); session.commit_comments(plan);
}
fn shape(session: &mut EditSession, _: &Parts) { let plan = session.proposed_shape(0, crate::annotation_shapes::tests::square()).unwrap(); session.commit_comments(plan); }
fn patch(session: &mut EditSession, parts: &Parts, change: PatchChange) { let plan = session.proposed_shape_patch(0, parts.shape, change).unwrap(); session.commit_comments(plan); }
fn move_shape(session: &mut EditSession, parts: &Parts) { patch(session, parts, PatchChange::Move(5.0, -10.0)); }
fn restyle(session: &mut EditSession, parts: &Parts) { patch(session, parts, red()); }
fn text_box(session: &mut EditSession, _: &Parts) { for page in [0, 1] { let plan = session.proposed_text_box(page, crate::annotation_freetext_plan::tests::plain("Box")).unwrap(); session.commit_comments(plan); } }
fn patch_text_box(session: &mut EditSession, parts: &Parts, change: TextBoxChange) { let plan = session.proposed_text_box_patch(1, parts.text_box, change).unwrap().0; session.commit_comments(plan); }
fn move_text_box(session: &mut EditSession, parts: &Parts) { patch_text_box(session, parts, TextBoxChange::Move(5.0, -10.0)); }
fn retype(session: &mut EditSession, parts: &Parts) { patch_text_box(session, parts, TextBoxChange::Edit { style: FreeTextStyle::default(), text: Some("Changed".into()) }); }
fn recolour(session: &mut EditSession, parts: &Parts) { patch_text_box(session, parts, TextBoxChange::Edit { style: FreeTextStyle { fill: Some(vec![0.5]), text_colour: Some(vec![1.0, 0.0, 0.0]) }, text: None }); }
fn mark(session: &mut EditSession, _: &Parts) {
    use crate::fill_items::{FillKind, Mark};
    let plan = session.proposed_fill(1, CropBox { left: 100.0, bottom: 100.0, right: 120.0, top: 120.0 }, 0, [0.0; 3], FillKind::Mark { mark: Mark::Tick, width: 1.0 }).unwrap(); session.commit_comments(plan);
}
const STEPS: [Step; 14] = [("rotate", rotate), ("crop", crop), ("bookmarks", bookmarks), ("labels", labels), ("note", note), ("drawing", drawing), ("app shape", shape), ("move", move_shape), ("restyle", restyle), ("text box", text_box), ("move text box", move_text_box), ("retype", retype), ("recolour", recolour), ("mark", mark)];

fn check_within(source: &Document, copy: &Document, planned: &Planned, limits: Visited) -> Checked<Visited> { let expected = Expected::within(source, planned, limits)?; expected.check(copy)?; Ok(expected.visited) }
fn check(source: &Document, copy: &Document, planned: &Planned) -> Checked<Visited> { check_within(source, copy, planned, Visited { objects: MAX_OBJECTS, values: MAX_VALUES }) }
fn check_copy(source: &Document, copy: &[u8], planned: &Planned) -> Result<(), String> { Expected::of(source, planned)?.check_copy(copy) }
fn planned(session: &EditSession) -> Planned<'_> { Planned { plan: &session.plan, annotated: session.plan.iter().any(|spec| PageSpec { fills: Vec::new(), ..spec.clone() }.has_overlays()), outline: session.outline.pending(), labels: session.labels.changed() } }

/// A copy that cannot be read back for lack of memory is refused with that reason, not as one that lost its tags, and
/// the same copy is made once there is memory again.
#[test]
fn a_copy_that_low_memory_stops_is_not_called_changed() {
    let (source, parts) = tagged(ShapeKind::Square, |_, _| {});
    let mut session = EditSession::new(source, 2);
    note(&mut session, &parts);
    let copy = session.export(None).unwrap();
    let short = crate::load_budget::lowered::no_memory_left(&copy);
    let error = session.export(None).unwrap_err();
    assert!(error.starts_with("There is not enough memory right now") && error.ends_with("Nothing was changed."), "{error}");
    drop(short);
    assert_eq!(session.export(None).unwrap(), copy);
}

/// Edits on a tagged file come back from their recovery record and save, with the tags as they were: a Fill & Sign mark
/// alone, and bookmark, label, comment and Fill & Sign edits together in one record.
#[test]
fn a_recovered_mark_saves_on_a_tagged_file_and_keeps_the_tags() {
    use crate::recovery_journal::{decode_recovery, encode_recovery};
    let (bytes, parts) = tagged(ShapeKind::Square, |_, _| {});
    let before = load(&bytes);
    let tags: Vec<_> = before.objects.iter().filter(|(_, object)| object.as_dict().is_ok_and(|dict| dict.get(b"Type").and_then(Object::as_name).is_ok_and(|kind| matches!(kind, b"StructTreeRoot" | b"StructElem")))).map(|(id, _)| *id).chain([parts.parents]).collect();
    assert_eq!(tags.len(), 5);
    let identity = || crate::service::recovery_source_identity(&bytes).unwrap();
    for (steps, together) in [(&[mark as fn(&mut EditSession, &Parts)][..], false), (&[bookmarks, labels, note, mark], true)] {
        let mut session = EditSession::new(bytes.clone(), 2);
        for step in steps { step(&mut session, &parts); }
        let record = encode_recovery(&crate::service::recovery_record(&session, identity(), 1, 0, 2).unwrap()).unwrap();
        let record = decode_recovery(&record, identity(), None, 0).unwrap();
        let state = &record.edit_state;
        assert_eq!((state.marks.is_some(), state.outline.is_some(), state.labels.is_some(), state.pages[0].annotations.len()), (true, together, together, usize::from(together)));
        let mut restored = EditSession::new(bytes.clone(), 2);
        crate::service::restore_recovery_session(&mut restored, &record).unwrap();
        assert!(restored.plan == session.plan && restored.plan[1].fills.len() == 1);
        assert!(restored.outline.pending() == session.outline.pending() && restored.labels.pending() == session.labels.pending());
        let copy = restored.export(None).unwrap();
        assert!(copy == session.export(None).unwrap(), "the copy saved without a restart");
        let after = load(&copy);
        check(&before, &after, &planned(&restored)).unwrap();
        for id in &tags { assert_eq!(object(&after, *id), object(&before, *id)); }
        for key in [b"StructTreeRoot".as_slice(), b"MarkInfo", b"Lang"] { assert_eq!(after.catalog().unwrap().get(key).unwrap(), before.catalog().unwrap().get(key).unwrap()); }
        assert_ne!(value(get(&after, parts.pages[1]), b"Contents"), value(get(&before, parts.pages[1]), b"Contents"), "the mark is written");
        let (bookmark, old) = (get(&after, parts.bookmark), get(&before, parts.bookmark));
        assert_eq!(value(bookmark, b"SE"), value(old, b"SE"), "the bookmark's link to its tag");
        assert_eq!(value(bookmark, b"Title") != value(old, b"Title"), together, "the bookmark is renamed");
        assert_eq!(after.catalog().unwrap().has(b"PageLabels"), together, "the labels are written");
        let notes = entries(&after, get(&after, parts.pages[0])).iter().filter(|entry| get(&after, entry.as_reference().unwrap()).get(b"Subtype").unwrap().as_name().unwrap() == b"Text").count();
        assert_eq!(notes, usize::from(together), "the comment is written");
    }
}

/// Condition 4 (and 8 for the move): every planned change saves on its own and all of them together, for each kind.
#[test]
fn every_planned_change_saves_on_a_tagged_file_and_keeps_the_tags() {
    for kind in KINDS {
        let (source, parts) = tagged(kind, |_, _| {});
        let before = load(&source);
        for wanted in STEPS.iter().map(|(name, _)| *name).chain(["nothing", "all"]) {
            let mut session = EditSession::new(source.clone(), 2);
            assert_eq!(session.comments_reason(), None);
            for (_, step) in STEPS.iter().filter(|(name, _)| wanted == "all" || *name == wanted) { step(&mut session, &parts); }
            let after = load(&session.export(None).unwrap_or_else(|error| panic!("{kind:?}, {wanted}: {error}")));
            for id in [parts.tree, parts.figure, parts.parents] { assert_eq!(format!("{:?}", object(&after, id)), format!("{:?}", object(&before, id)), "{kind:?}, {wanted}"); }
            let patched = get(&after, parts.shape);
            assert_eq!(patched.get(b"StructParent").unwrap().as_i64().unwrap(), 7, "{kind:?}, {wanted}");
            let changed = get(&after, parts.text_box);
            assert_eq!(changed.get(b"StructParent").unwrap().as_i64().unwrap(), 9, "{kind:?}, {wanted}");
            for (key, edits) in [("Rect", ["move text box", "all"].as_slice()), ("Contents", &["retype", "all"]), ("DA", &["recolour", "all"]), ("AP", &["retype", "recolour", "all"])] { assert_eq!(format!("{:?}", changed.get(key.as_bytes())) != format!("{:?}", get(&before, parts.text_box).get(key.as_bytes())), edits.contains(&wanted), "{kind:?}, {wanted}: /{key}"); }
            if wanted == "move" { assert_eq!(format!("{:?}", patched.get(b"AP")), format!("{:?}", get(&before, parts.shape).get(b"AP")), "{kind:?}: a move keeps the look"); }
            assert_eq!(patched.get(b"Rect").unwrap() != get(&before, parts.shape).get(b"Rect").unwrap(), matches!(wanted, "move" | "all"), "{kind:?}, {wanted}");
        }
    }
}

/// The app's own saved annotations on a tagged file can be changed and deleted after it is reopened, one at a time and
/// all together. What is deleted is gone from the copy, and the tags and the other app's shape and text box stay.
#[test]
fn saved_app_annotations_change_again_on_a_tagged_file() {
    use crate::annotation_freetext_plan::tests::plain;
    type Change = fn(&EditSession, &[String; 4]) -> Result<Vec<PageSpec>, String>;
    let (source, parts) = tagged(ShapeKind::Square, |_, _| {});
    let mut session = EditSession::new(source, 2);
    note(&mut session, &parts); drawing(&mut session, &parts); shape(&mut session, &parts); text_box(&mut session, &parts);
    let source = session.export(None).unwrap();
    let before = load(&source);
    let opened = EditSession::new(source.clone(), 2);
    let ids = [opened.plan[0].notes[0].id.clone(), opened.plan[1].drawings[0].id.clone(), opened.plan[0].shapes[0].id.clone(), opened.plan[0].text_boxes[0].id.clone()];
    let named = |document: &Document, id: &str| document.objects.values().filter(|value| value.as_dict().is_ok_and(|dict| dict.get(b"NM").and_then(Object::as_str).is_ok_and(|name| name == id.as_bytes()))).count();
    let changes: [Change; 4] = [
        |session, ids| session.proposed_comment(None, Some(&ids[0]), Some("changed")),
        |session, ids| session.proposed_drawing_change(&ids[1], |ink| { let mut ink = ink.clone(); ink.width = 4.0; Ok(ink) }),
        |session, ids| session.proposed_shape_update(&ids[2], crate::annotation_shapes::Shape { width: 5.0, ..crate::annotation_shapes::tests::square() }),
        |session, ids| session.proposed_text_box_update(&ids[3], plain("Changed")),
    ];
    let deletes: [Change; 4] = [
        |session, ids| session.proposed_comment(None, Some(&ids[0]), None), |session, ids| session.proposed_drawing_delete(&ids[1]),
        |session, ids| session.proposed_shape_delete(&ids[2]), |session, ids| session.proposed_text_box_delete(&ids[3]),
    ];
    for (label, commands, left) in [("change", &changes, 1), ("delete", &deletes, 0)] {
        for wanted in [&[0][..], &[1], &[2], &[3], &[0, 1, 2, 3]] {
            let mut session = EditSession::new(source.clone(), 2);
            for index in wanted { let plan = commands[*index](&session, &ids).unwrap(); session.commit_comments(plan); }
            let after = load(&session.export(None).unwrap_or_else(|error| panic!("{label} {wanted:?}: {error}")));
            for (index, id) in ids.iter().enumerate() { assert_eq!(named(&after, id), if wanted.contains(&index) { left } else { 1 }, "{label} {wanted:?}: {index}"); }
            for id in [parts.tree, parts.figure, parts.parents, parts.shape, parts.text_box] { assert_eq!(object(&after, id), object(&before, id), "{label} {wanted:?}"); }
            // A mark placed with Fill & Sign goes into the same copy.
            mark(&mut session, &parts);
            session.export(None).unwrap_or_else(|error| panic!("{label} {wanted:?} and a mark: {error}"));
        }
    }
}

/// Conditions 3, 4 and 6: one change outside the plan, anywhere in the reloaded copy, is refused.
#[test]
fn any_other_change_to_the_copy_is_found() {
    type Change = (&'static str, fn(&mut Document, &Parts));
    fn set(document: &mut Document, id: ObjectId, key: &str, value: impl Into<Object>) { document.get_dictionary_mut(id).unwrap().set(key, value.into()); }
    let changes: [Change; 27] = [
        ("tree role map", |document, parts| set(document, parts.tree, "RoleMap", dictionary! { "Head" => "H2" })),
        ("tree next key", |document, parts| set(document, parts.tree, "ParentTreeNextKey", 9)),
        ("tag text", |document, parts| set(document, parts.figure, "Alt", text("other"))),
        ("tag text removed", |document, parts| { document.get_dictionary_mut(parts.figure).unwrap().remove(b"Alt"); }),
        ("tag object lost", |document, parts| { document.objects.remove(&parts.figure); }),
        ("tag object the writer skips", |document, parts| set(document, parts.figure, "Type", "ObjStm")),
        ("parent tree", |document, parts| set(document, parts.parents, "Nums", vec![0.into()])),
        ("mark info", |document, _| { document.catalog_mut().unwrap().remove(b"MarkInfo"); }),
        ("language", |document, _| document.catalog_mut().unwrap().set("Lang", text("fr"))),
        ("metadata", |document, _| { let id = document.catalog().unwrap().get(b"Metadata").unwrap().as_reference().unwrap(); document.get_object_mut(id).unwrap().as_stream_mut().unwrap().content.push(b' '); }),
        ("new catalog key", |document, _| document.catalog_mut().unwrap().set("Extra", 1)),
        ("tab order", |document, parts| set(document, parts.pages[1], "Tabs", "R")),
        ("page tag number", |document, parts| set(document, parts.pages[0], "StructParents", 1)),
        ("extra page key", |document, parts| set(document, parts.pages[1], "Extra", 1)),
        ("page rotation", |document, parts| set(document, parts.pages[1], "Rotate", 90)),
        ("page crop", |document, parts| set(document, parts.pages[0], "CropBox", vec![0.into(), 0.into(), 100.into(), 100.into()])),
        ("page content", |document, parts| { let id = get(document, parts.pages[0]).get(b"Contents").unwrap().as_reference().unwrap(); document.get_object_mut(id).unwrap().as_stream_mut().unwrap().content[13] = b'1'; }),
        ("page object replaced", |document, parts| { let new = document.add_object(dictionary! {}); set(document, parts.pages[1], "Contents", new); }),
        ("shape tag number", |document, parts| set(document, parts.shape, "StructParent", 8)),
        ("extra shape key", |document, parts| set(document, parts.shape, "Extra", 1)),
        ("text box tag number", |document, parts| set(document, parts.text_box, "StructParent", 8)),
        ("text box author", |document, parts| set(document, parts.text_box, "T", text("other"))),
        ("shape dropped from its page", |document, parts| { document.get_dictionary_mut(parts.pages[0]).unwrap().get_mut(b"Annots").unwrap().as_array_mut().unwrap().remove(0); }),
        ("bookmark link", |document, parts| { document.get_dictionary_mut(parts.bookmark).unwrap().remove(b"SE"); }),
        ("bookmark target", |document, parts| set(document, parts.bookmark, "Dest", vec![parts.pages[1].into(), "Fit".into()])),
        ("new object with a tag number", |document, _| { let new = document.add_object(dictionary! { "StructParent" => 9 }); let page = document.get_pages()[&1]; let list = document.get_dictionary_mut(page).unwrap().get_mut(b"Annots").unwrap().as_array_mut().unwrap(); list.push(new.into()); }),
        ("missing object made", |document, _| { document.objects.insert((900, 0), Object::Integer(1)); }),
    ];
    for (edit, steps) in [("rotate", &STEPS[..1]), ("all", &STEPS[..])] {
        let (source, parts) = tagged(ShapeKind::Line, |document, _| document.catalog_mut().unwrap().set("Broken", Object::Reference((900, 0))));
        let mut session = EditSession::new(source.clone(), 2);
        for (_, step) in steps { step(&mut session, &parts); }
        let copy = session.export(None).unwrap();
        let source = load(&source);
        assert_eq!(check_copy(&source, &copy, &planned(&session)), Ok(()), "{edit}: the copy itself passes");
        for (name, change) in &changes {
            let mut changed = load(&copy);
            change(&mut changed, &parts);
            let changed = bytes(changed);
            assert_eq!(check_copy(&source, &changed, &planned(&session)), Err(CHANGED.to_owned()), "{edit}: {name}");
        }
    }
    assert!(!CHANGED.contains(MARKER) && !TOO_LARGE.contains(MARKER));
}

/// The document information, the border of a restyled shape, and on a page with a placed mark its own content streams,
/// its other resources and its own forms: each has one part of the check to itself, which must find the change.
#[test]
fn the_parts_of_the_check_that_nothing_else_covers_each_find_a_change() {
    type Change = (&'static str, fn(&mut Document, &Parts), &'static str);
    fn contents<'a>(document: &'a mut Document, parts: &Parts) -> &'a mut Vec<Object> { document.get_dictionary_mut(parts.pages[1]).unwrap().get_mut(b"Contents").unwrap().as_array_mut().unwrap() }
    fn resources<'a>(document: &'a mut Document, parts: &Parts) -> &'a mut Dictionary { document.get_dictionary_mut(parts.pages[1]).unwrap().get_mut(b"Resources").unwrap().as_dict_mut().unwrap() }
    fn forms<'a>(document: &'a mut Document, parts: &Parts) -> &'a mut Dictionary { resources(document, parts).get_mut(b"XObject").unwrap().as_dict_mut().unwrap() }
    fn border<'a>(document: &'a mut Document, parts: &Parts) -> &'a mut Dictionary { document.get_dictionary_mut(parts.shape).unwrap().get_mut(b"BS").unwrap().as_dict_mut().unwrap() }
    let changes: [Change; 13] = [
        ("information lost", |document, _| { document.trailer.remove(b"Info"); }, "document information"),
        ("information replaced", |document, _| { let new = document.add_object(dictionary! { "Title" => text("Other") }); document.trailer.set("Info", new); }, "document information"),
        ("border style", |document, parts| border(document, parts).set("S", "D"), "patched shape"),
        ("border dashes", |document, parts| border(document, parts).set("D", vec![3.into()]), "patched shape"),
        ("own content lost", |document, parts| { contents(document, parts).remove(1); }, "marked page"),
        ("own content swapped", |document, parts| contents(document, parts).swap(1, 2), "marked page"),
        ("own content replaced", |document, parts| { let other = get(document, parts.pages[0]).get(b"Contents").unwrap().clone(); contents(document, parts)[1] = other; }, "marked page"),
        ("own content changed", |document, parts| { let id = contents(document, parts)[1].as_reference().unwrap(); document.get_object_mut(id).unwrap().as_stream_mut().unwrap().content[13] = b'1'; }, "object"),
        ("resource changed", |document, parts| resources(document, parts).set("ProcSet", vec!["PDF".into()]), "marked page"),
        ("resource added", |document, parts| resources(document, parts).set("Extra", 1), "marked page"),
        ("own form lost", |document, parts| { forms(document, parts).remove(b"Own"); }, "marked page"),
        ("own form replaced", |document, parts| { let look = parts.look; forms(document, parts).set("Own", look); }, "marked page"),
        ("second new form", |document, parts| { let new = document.add_object(dictionary! {}); forms(document, parts).set("More", new); }, "marked page"),
    ];
    let (source, parts) = tagged(ShapeKind::Square, |document, parts| {
        let information = document.add_object(dictionary! { "Title" => text(MARKER) });
        document.trailer.set("Info", information);
        let more = document.add_object(Stream::new(Dictionary::new(), b"0 0 m 9 9 l S".to_vec()));
        let own = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()] }, Vec::new()));
        let page = document.get_dictionary_mut(parts.pages[1]).unwrap();
        let first = page.get(b"Contents").unwrap().clone();
        page.set("Contents", vec![first, more.into()]);
        page.set("Resources", dictionary! { "ProcSet" => vec!["PDF".into(), "Text".into()], "XObject" => dictionary! { "Own" => own } });
    });
    let mut session = EditSession::new(source.clone(), 2);
    restyle(&mut session, &parts); mark(&mut session, &parts);
    let (source, copy) = (load(&source), load(&session.export(None).unwrap()));
    assert!(check(&source, &copy, &planned(&session)).is_ok());
    for (name, change, place) in changes {
        let mut changed = copy.clone();
        change(&mut changed, &parts);
        assert_eq!(check(&source, &load(&bytes(changed)), &planned(&session)).map(|_| ()), Err(Fault::Changed(place)), "{name}");
    }
}

/// Condition 6: a new annotation, its popup or its look is reached from a page's `/Annots` only.
#[test]
fn a_new_annotation_is_reached_from_its_page_only() {
    let (source, parts) = tagged(ShapeKind::Square, |_, _| {});
    let mut session = EditSession::new(source.clone(), 2);
    note(&mut session, &parts); restyle(&mut session, &parts); bookmarks(&mut session, &parts);
    let (source, copy) = (load(&source), load(&session.export(None).unwrap()));
    let list: Vec<ObjectId> = entries(&copy, get(&copy, parts.pages[0])).iter().map(|entry| entry.as_reference().unwrap()).collect();
    let popup = *list.last().unwrap();
    let look = get(&copy, list[1]).get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
    let bookmark_root = copy.catalog().unwrap().get(b"Outlines").unwrap().as_reference().unwrap();
    for (name, target) in [("annotation", list[1]), ("popup", popup), ("look", look)] {
        let mut wrong = copy.clone();
        wrong.get_dictionary_mut(bookmark_root).unwrap().set("Extra", target);
        assert_eq!(check(&source, &wrong, &planned(&session)), Err(Fault::Changed("new object")), "{name}, from the bookmark list");
        let mut wrong = copy.clone();
        wrong.get_dictionary_mut(parts.shape).unwrap().set("AP", dictionary! { "N" => target });
        assert_eq!(check(&source, &wrong, &planned(&session)), Err(Fault::Changed("new object")), "{name}, from a patched shape");
    }
}

/// A tagged file whose copies `damage` changes, in one of four ways.
pub(crate) fn damaged_when_copied(kind: i64) -> Vec<u8> { tagged(ShapeKind::Square, |document, _| document.catalog_mut().unwrap().set(DAMAGE, kind)).0 }

/// Condition 3: whichever way the copy is asked for, damaged tags stop it before anything is written.
#[test]
fn damaged_tags_stop_a_save_a_split_and_a_restore() {
    for kind in 1..=4 {
        let source = damaged_when_copied(kind);
        let mut session = EditSession::new(source.clone(), 2);
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        assert_eq!(session.export(None), Err(CHANGED.into()), "{kind}: save");
        assert_eq!(session.export(Some(&[0, 1])), Err(CHANGED.into()), "{kind}: every page extracted");
        let folder = tempfile::tempdir().unwrap();
        let split = crate::split::prepare_and_publish(&session, folder.path(), "split".as_ref(), 2, |_, _| panic!("an unchecked copy was passed on"));
        assert_eq!(split.map(|_| ()), Err(CHANGED.into()), "{kind}: split");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0, "{kind}: nothing is left behind");
        let identity = crate::service::recovery_source_identity(&source).unwrap();
        let record = crate::service::recovery_record(&session, identity, 1, 0, 2).unwrap();
        let mut restored = EditSession::new(source.clone(), 2);
        crate::service::restore_recovery_session(&mut restored, &record).unwrap();
        assert_eq!(restored.plan, session.plan);
        assert_eq!(restored.export(None), Err(CHANGED.into()), "{kind}: restore");
    }
}

/// Condition 7: each way tags can depend on a shape's look refuses a restyle in the list, in the command and when
/// writing, and never a move.
#[test]
fn a_look_the_tags_depend_on_is_never_replaced() {
    type Case = (&'static str, fn(&mut Document, &Parts), &'static str);
    fn set(document: &mut Document, id: ObjectId, key: &str, value: impl Into<Object>) { match document.get_object_mut(id).unwrap() { Object::Stream(stream) => stream.dict.set(key, value.into()), Object::Dictionary(dict) => dict.set(key, value.into()), _ => unreachable!() } }
    fn form(document: &mut Document, dict: Dictionary) -> ObjectId { let mut form = dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()] }; form.extend(&dict); document.add_object(Stream::new(form, Vec::new())) }
    fn nested(document: &mut Document, parts: &Parts, inner: ObjectId) { set(document, parts.look, "Resources", dictionary! { "XObject" => dictionary! { "X" => inner } }); }
    fn state(document: &mut Document, parts: &Parts, name: &str) { let tagged = form(document, dictionary! { "StructParents" => 7 }); let look = parts.look; set(document, parts.shape, "AP", { let mut ap = dictionary! { "N" => look }; ap.set(name, tagged); ap }); }
    let cases: [Case; 14] = [
        ("/N", |document, parts| set(document, parts.look, "StructParents", 7), TAGGED_LOOK),
        ("/StructParent in /N", |document, parts| set(document, parts.look, "StructParent", 7), TAGGED_LOOK),
        ("/D", |document, parts| state(document, parts, "D"), TAGGED_LOOK),
        ("/R", |document, parts| state(document, parts, "R"), TAGGED_LOOK),
        ("a state", |document, parts| { let tagged = form(document, dictionary! { "StructParents" => 7 }); let look = parts.look; set(document, parts.shape, "AP", dictionary! { "N" => dictionary! { "Off" => look, "On" => tagged } }); }, TAGGED_LOOK),
        ("an indirect state list", |document, parts| { let tagged = form(document, dictionary! { "StructParents" => 7 }); let states = document.add_object(dictionary! { "On" => tagged }); set(document, parts.shape, "AP", dictionary! { "N" => states }); }, TAGGED_LOOK),
        ("a nested form", |document, parts| { let inner = form(document, dictionary! { "StructParents" => 7 }); nested(document, parts, inner); }, TAGGED_LOOK),
        ("a nested image", |document, parts| { let inner = form(document, dictionary! { "Subtype" => "Image", "StructParent" => 7 }); nested(document, parts, inner); }, TAGGED_LOOK),
        ("two levels down", |document, parts| { let inner = form(document, dictionary! { "StructParent" => 7 }); let outer = form(document, dictionary! { "Resources" => dictionary! { "XObject" => dictionary! { "Y" => inner } } }); nested(document, parts, outer); }, TAGGED_LOOK),
        ("/Stm in the tree", |document, parts| { let look = parts.look; set(document, parts.figure, "K", dictionary! { "Type" => "MCR", "MCID" => 0, "Stm" => look }); }, TAGGED_LOOK),
        ("/Obj in the tree", |document, parts| { let inner = form(document, dictionary! {}); nested(document, parts, inner); set(document, parts.figure, "K", vec![dictionary! { "Type" => "OBJR", "Obj" => inner }.into()]); }, TAGGED_LOOK),
        ("any other reference in the tree", |document, parts| { let look = parts.look; set(document, parts.parents, "Extra", look); }, TAGGED_LOOK),
        ("too many objects", |document, parts| { let many: Vec<Object> = (0..MAX_APPEARANCE_OBJECTS).map(|_| document.add_object(dictionary! {}).into()).collect(); set(document, parts.look, "Extra", many); }, UNCHECKED_LOOK),
        ("too many objects in all states", |document, parts| { let half = |document: &mut Document| { let many: Vec<Object> = (0..MAX_APPEARANCE_OBJECTS / 2).map(|_| document.add_object(dictionary! {}).into()).collect(); form(document, dictionary! { "Extra" => many }) }; let (n, d) = (half(document), half(document)); set(document, parts.shape, "AP", dictionary! { "N" => n, "D" => d }); }, UNCHECKED_LOOK),
    ];
    for (name, change, reason) in cases {
        let (source, parts) = tagged(ShapeKind::Square, change);
        let document = load(&source);
        let survey = crate::annotations::survey(&document, &HashSet::new());
        let access = survey.pages[0][0].shape.as_ref().unwrap();
        assert!(!access.styling.allowed && access.moving.allowed, "{name}: the list");
        assert_eq!(access.styling.reason.unwrap().text, reason, "{name}: the list");
        let mut session = EditSession::new(source.clone(), 2);
        let before = session.plan.clone();
        assert_eq!(session.proposed_shape_patch(0, parts.shape, red()), Err(reason.into()), "{name}: the command");
        assert_eq!(session.plan, before);
        let PatchChange::Style(style) = red() else { unreachable!() };
        let mut forced = before.clone();
        forced[0].shape_patches.push(ShapePatch { object: parts.shape, kind: ShapeKind::Square, before: CropBox { left: 100.0, bottom: 500.0, right: 200.0, top: 560.0 }, dx: 0.0, dy: 0.0, style, modified: "D:20261205120000Z".into() });
        session.commit_comments(forced);
        assert_eq!(session.export(None), Err(reason.into()), "{name}: the writer");
        assert_eq!(session.source.to_vec(), source, "{name}");
        let mut session = EditSession::new(source, 2);
        move_shape(&mut session, &parts);
        session.export(None).unwrap_or_else(|error| panic!("{name}: a move saves: {error}"));
    }
    // `/N` and `/D` are the same look, counted once: exactly the limit is still checked.
    let (source, parts) = tagged(ShapeKind::Square, |document, parts| { let many: Vec<Object> = (0..MAX_APPEARANCE_OBJECTS - 1).map(|_| document.add_object(dictionary! {}).into()).collect(); set(document, parts.look, "Extra", many); });
    restyle(&mut EditSession::new(source, 2), &parts);
    // Without a tag tree the numbers mean nothing, and the restyle stays available.
    let (source, parts) = tagged(ShapeKind::Square, |document, parts| { document.catalog_mut().unwrap().remove(b"StructTreeRoot"); set(document, parts.look, "StructParents", 7); });
    restyle(&mut EditSession::new(source, 2), &parts);
    assert!(!TAGGED_LOOK.contains(MARKER) && !UNCHECKED_LOOK.contains(MARKER));
}

/// Values the writer may put in another form have one digest; every other difference gives another.
#[test]
fn a_digest_stands_for_the_value() {
    let of = |value: Object| digest(&value, &[]);
    let array = |values: Vec<Object>| Object::Array(values);
    let stream = |dict: Dictionary, content: &[u8]| Object::Stream(Stream::new(dict, content.to_vec()));
    for real in [5.0f32, -5.0, 0.0, -0.0, 16_777_215.0, 16_777_216.0, 1e9, -3e10, 1e17, 0.1, 1.5, -2.25, 1e-7] {
        let mut document = Document::with_version("1.7");
        let id = document.add_object(array(vec![Object::Real(real)]));
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Extra" => id });
        document.trailer.set("Root", catalog);
        assert_eq!(of(object(&Document::load_mem(&bytes(document)).unwrap(), id).clone()), of(array(vec![Object::Real(real)])), "{real} as written and read again");
    }
    let same = [
        (Object::String(b"a".to_vec(), lopdf::StringFormat::Hexadecimal), text("a")),
        (dictionary! { "A" => 1, "B" => 2 }.into(), dictionary! { "B" => 2, "C" => Object::Null, "A" => 1 }.into()),
        (stream(dictionary! { "Length" => 9 }, b"x"), stream(dictionary! {}, b"x")),
    ];
    for (first, second) in same { assert_eq!(of(first.clone()), of(second), "{first:?}"); }
    let different: Vec<Object> = vec![
        Object::Null, false.into(), true.into(), 0.into(), 1.into(), Object::Real(1.5), Object::Real(1.25), text("1"), Object::Name(b"1".to_vec()), text(""), Object::Name(Vec::new()),
        Object::Reference((1, 0)), Object::Reference((1, 1)), Object::Reference((2, 0)), array(vec![]), array(vec![Object::Null]), array(vec![1.into(), 2.into()]), array(vec![2.into(), 1.into()]), array(vec![array(vec![1.into()]), 2.into()]), array(vec![array(vec![1.into(), 2.into()])]),
        array(vec![text("a"), text("b")]), array(vec![text("ab")]), array(vec![text("ab"), text("")]), dictionary! {}.into(), dictionary! { "A" => 1 }.into(), dictionary! { "A" => dictionary! { "B" => 1 } }.into(), dictionary! { "A" => dictionary! {}, "B" => 1 }.into(),
        stream(dictionary! {}, b""), stream(dictionary! {}, b"x"), stream(dictionary! { "A" => 1 }, b"x"), stream(dictionary! {}, &[7; 70_000]), stream(dictionary! {}, &[7; 70_001]),
    ];
    let digests: HashSet<_> = different.iter().cloned().map(of).collect();
    assert_eq!(digests.len(), different.len());
}

/// Condition 14: a tree that loops is walked once, and each limit refuses instead of skipping.
#[test]
fn the_walks_end_and_their_limits_refuse() {
    let (source, parts) = tagged(ShapeKind::Square, |document, parts| { let (tree, figure, shape) = (parts.tree, parts.figure, parts.shape); document.get_dictionary_mut(figure).unwrap().set("K", vec![tree.into(), figure.into(), shape.into()]); });
    let mut session = EditSession::new(source.clone(), 2);
    rotate(&mut session, &parts);
    let (source, copy) = (load(&source), load(&session.export(None).unwrap()));
    let used = check(&source, &copy, &planned(&session)).unwrap();
    let within = |objects, values| check_within(&source, &copy, &planned(&session), Visited { objects, values });
    assert_eq!(within(used.objects, used.values), Ok(used));
    assert_eq!(within(used.objects - 1, used.values), Err(Fault::TooLarge));
    assert_eq!(within(used.objects, used.values - 1), Err(Fault::TooLarge));
    assert!(tree_references(&source, 100, 1_000).unwrap().contains(&parts.shape));
    assert_eq!(tree_references(&source, 2, 1_000), None);
    assert_eq!(tree_references(&source, 100, 10), None);
    let links = TagLinks::of(&source);
    assert_eq!(links.restyle_refusal(&source, get(&source, parts.shape)), None);
    let links = TagLinks { tree: OnceCell::from(None), ..links };
    assert_eq!(links.restyle_refusal(&source, get(&source, parts.shape)), Some(UNCHECKED_LOOK), "an unfinished walk of the tree refuses");
    let links = TagLinks::of(&source); links.values.set(MAX_VALUES);
    assert_eq!(links.restyle_refusal(&source, get(&source, parts.shape)), Some(UNCHECKED_LOOK), "the values limit is shared by all shapes");
}

/// The tag root is never read for its meaning: whatever it is, it is kept, and changing it is found.
#[test]
fn a_malformed_tag_root_is_kept_as_it_is() {
    let roots: [fn(&Parts) -> Object; 6] = [|_| Object::Null, |_| 5.into(), |_| Object::Reference((900, 0)), |parts| vec![parts.tree.into()].into(), |parts| dictionary! { "K" => parts.figure }.into(), |parts| parts.look.into()];
    for (index, root) in roots.into_iter().enumerate() {
        let (source, parts) = tagged(ShapeKind::Square, |document, parts| { let root = root(parts); document.catalog_mut().unwrap().set("StructTreeRoot", root); });
        let mut session = EditSession::new(source.clone(), 2);
        rotate(&mut session, &parts);
        let mut copy = load(&session.export(None).unwrap_or_else(|error| panic!("{index}: {error}")));
        copy.catalog_mut().unwrap().set("StructTreeRoot", 6);
        assert_eq!(check(&load(&source), &copy, &planned(&session)), Err(Fault::Changed("catalog")), "{index}");
    }
}

/// Pages may share an annotation list. Both walks go through it once, however many pages do and whatever leads to it,
/// and count its entries: 2,000 pages with one list of 5,000 are not 10,000,000 entries.
#[test]
fn a_shared_annotation_list_is_walked_once() {
    const PAGES: usize = 2_000;
    const ENTRIES: usize = 5_000;
    let (mut document, parts) = tagged_document(ShapeKind::Square);
    let nodes = get(&document, parts.pages[0]).get(b"Parent").unwrap().as_reference().unwrap();
    let list: Vec<Object> = (0..ENTRIES).map(|_| document.add_object(dictionary! { "Subtype" => "Link" }).into()).collect();
    let list = document.add_object(list);
    let chain = document.add_object(Object::Reference(list));
    let kids: Vec<Object> = parts.pages.iter().map(|page| (*page).into()).chain((0..PAGES).map(|index| document.add_object(dictionary! { "Type" => "Page", "Parent" => nodes, "Annots" => if index % 2 == 0 { list } else { chain } }).into())).collect();
    let pages = document.get_dictionary_mut(nodes).unwrap();
    pages.set("Count", kids.len() as i64); pages.set("Kids", kids);
    let count = document.get_pages().len();
    assert_eq!(count, PAGES + 2);

    // The tag tree itself is small.
    assert!(tree_references(&document, MAX_OBJECTS, ENTRIES + 1_000).is_some(), "the list is walked once");
    assert!(tree_references(&document, MAX_OBJECTS, ENTRIES).is_none(), "its entries count");
    assert_eq!(TagLinks::of(&document).restyle_refusal(&document, get(&document, parts.shape)), None);

    let plan: Vec<PageSpec> = (0..count).map(|source| PageSpec { source, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() }).collect();
    let planned = Planned { plan: &plan, annotated: false, outline: None, labels: false };
    let within = |values| Expected::within(&document, &planned, Visited { objects: MAX_OBJECTS, values }).map(|expected| expected.visited.values);
    let values = within(MAX_VALUES).unwrap();
    assert!((ENTRIES..10 * (ENTRIES + PAGES)).contains(&values), "{values}");
    assert_eq!(within(ENTRIES - 1), Err(Fault::TooLarge));
}

/// Condition 14's sizes: a tree at the object limit, one very large `/Nums`, many shapes sharing one look, and much
/// page content. Each file is saved in a process of its own, so that the peak memory is that of the save.
#[cfg(windows)]
#[test]
#[ignore = "manual measurement of the tag checks at their limits; run in release"]
fn tag_check_limits_probe() {
    const CHILD: &str = "SM5_TAG_CHECK_FILE";
    if let Some(path) = std::env::var_os(CHILD) {
        let source = std::fs::read(path).unwrap();
        let started = Instant::now();
        drop(load(&source));
        println!("  load: {:?}, peak {:.0} MiB", started.elapsed(), crate::viewer_perf::memory().2);
        let mut session = EditSession::new(source, 2);
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        println!("  open and rotate: peak {:.0} MiB", crate::viewer_perf::memory().2);
        let started = Instant::now();
        let copy = session.export(None);
        println!("  save: {:?}, peak {:.0} MiB, saved: {}", started.elapsed(), crate::viewer_perf::memory().2, copy.is_ok());
        drop(copy);
        let source = session.load_source_for_test();
        let started = Instant::now();
        let survey = crate::annotations::survey(&source, &HashSet::new());
        let styling = survey.pages.iter().flatten().filter(|entry| entry.shape.as_ref().is_some_and(|shape| shape.styling.allowed)).count();
        println!("  listing: {:?}, {styling} shapes can be restyled", started.elapsed());
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let measure = |name: &str, change: &dyn Fn(&mut Document, &Parts)| {
        let path = folder.path().join("source.pdf");
        std::fs::write(&path, tagged(ShapeKind::Square, change).0).unwrap();
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "structure_guard::tests::tag_check_limits_probe", "--ignored", "--nocapture", "--test-threads=1"]).env(CHILD, &path)).unwrap();
        println!("{name}:");
        for line in String::from_utf8_lossy(&output.stdout).lines().filter(|line| line.starts_with("  ")) { println!("{line}"); }
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    };
    measure("999,900 tag objects", &|document, parts| { let figure = parts.figure; let kids: Vec<Object> = (0..999_900).map(|index| document.add_object(dictionary! { "S" => "P", "P" => figure, "K" => index }).into()).collect(); document.get_dictionary_mut(figure).unwrap().set("K", kids); });
    measure("10,000,000 values in /Nums", &|document, parts| { let figure = parts.figure; document.get_dictionary_mut(parts.parents).unwrap().set("Nums", (0..4_999_900i64).flat_map(|index| [index.into(), figure.into()]).collect::<Vec<Object>>()); });
    measure("1,500 shapes sharing a look of 1,024 objects", &|document, parts| {
        let many: Vec<Object> = (0..MAX_APPEARANCE_OBJECTS - 1).map(|_| document.add_object(dictionary! {}).into()).collect();
        document.get_object_mut(parts.look).unwrap().as_stream_mut().unwrap().dict.set("Extra", many);
        let shape = document.get_object(parts.shape).unwrap().clone();
        let list: Vec<Object> = (0..1_500).map(|_| document.add_object(shape.clone()).into()).collect();
        document.get_dictionary_mut(parts.pages[0]).unwrap().set("Annots", list);
    });
    fn images(document: &mut Document, parts: &Parts, count: u8) {
        let images: Vec<Object> = (0..count).map(|index| document.add_object(Stream::new(dictionary! {}, vec![index; 10 << 20])).into()).collect();
        document.get_dictionary_mut(parts.pages[1]).unwrap().set("Resources", dictionary! { "Extra" => images });
    }
    measure("300 MiB of page resources", &|document, parts| images(document, parts, 30));
    // A long scan just under the 1 GiB open limit.
    measure("1,020 MiB of page resources", &|document, parts| images(document, parts, 102));
}

/// The census's edits on one real tagged file: each alone on a fresh session, then all of them together. Returns fixed
/// labels only. Edits of annotations are left out where the file refuses comments for another reason.
fn census_edits(bytes: &[u8], source: &Document, pages: &[ObjectId]) -> Vec<String> {
    use crate::fill_items::{FillKind, Mark};
    type Made = Option<Result<(), String>>;
    type Edit<'a> = (&'static str, bool, Box<dyn Fn(&mut EditSession) -> Made + 'a>);
    let Ok(area) = crate::editor::visible_box(source, pages[0]) else { return vec!["edits left out: the first page has no usable box".into()] };
    let at = |left: f32, bottom: f32, right: f32, top: f32| { let (width, height) = (area.right - area.left, area.top - area.bottom); CropBox { left: area.left + width * left, bottom: area.bottom + height * bottom, right: area.left + width * right, top: area.bottom + height * top } };
    fn commit(session: &mut EditSession, next: Result<Vec<PageSpec>, String>) -> Made { Some(next.map(|plan| session.commit_comments(plan))) }
    let survey = crate::annotations::survey(source, &HashSet::new());
    let found = |wanted: &dyn Fn(&crate::annotations::Surveyed) -> Option<ObjectId>| survey.pages.iter().enumerate().find_map(|(page, entries)| entries.iter().find_map(wanted).map(|object| (page, object)));
    let (moved, styled) = (found(&|entry| entry.shape.as_ref().filter(|shape| shape.moving.allowed)?.object.map(|object| object.object_id())), found(&|entry| entry.shape.as_ref().filter(|shape| shape.styling.allowed)?.object.map(|object| object.object_id())));
    let (text_moved, text_edited) = (found(&|entry| entry.text_box.as_ref().filter(|text_box| text_box.base.moving.allowed)?.base.object.map(|object| object.object_id())), found(&|entry| entry.text_box.as_ref().filter(|text_box| text_box.base.styling.allowed)?.base.object.map(|object| object.object_id())));
    let edits: Vec<Edit> = vec![
        ("note", true, Box::new(|session| { let next = session.proposed_comment(Some((0, at(0.1, 0.1, 0.14, 0.14))), None, Some("Census")); commit(session, next) })),
        ("drawing", true, Box::new(|session| { let line = at(0.2, 0.2, 0.4, 0.3); let next = session.proposed_drawing(0, crate::comments::Ink { strokes: vec![vec![(line.left, line.bottom), (line.right, line.top)]], width: 2.0, color: [1.0, 0.0, 0.0], opacity: 1.0 }); commit(session, next) })),
        ("app shape", true, Box::new(|session| { let next = session.proposed_shape(0, crate::annotation_shapes::Shape { rect: at(0.3, 0.3, 0.6, 0.5), ..crate::annotation_shapes::tests::square() }); commit(session, next) })),
        ("app text box", true, Box::new(|session| { let next = session.proposed_text_box(0, crate::annotation_freetext::FreeText { rect: at(0.2, 0.5, 0.8, 0.7), ..crate::annotation_freetext_plan::tests::plain("Census") }); commit(session, next) })),
        ("move a shape", true, Box::new(|session| { let (page, object) = moved?; let next = session.proposed_shape_patch(page, object, PatchChange::Move(1.0, 1.0)); commit(session, next) })),
        ("restyle a shape", true, Box::new(|session| { let (page, object) = styled?; let next = session.proposed_shape_patch(page, object, PatchChange::Style(ShapeStyle { stroke: Some(vec![0.0, 0.5, 0.25]), width: Some(3.0), ..ShapeStyle::default() })); commit(session, next) })),
        ("move a text box", true, Box::new(|session| { let (page, object) = text_moved?; let next = session.proposed_text_box_patch(page, object, TextBoxChange::Move(1.0, 1.0)).map(|(plan, _)| plan); commit(session, next) })),
        ("edit a text box", true, Box::new(|session| { let (page, object) = text_edited?; let next = session.proposed_text_box_patch(page, object, TextBoxChange::Edit { style: FreeTextStyle { fill: Some(vec![0.25]), text_colour: None }, text: Some("Census".into()) }).map(|(plan, _)| plan); commit(session, next) })),
        ("bookmarks", false, Box::new(|session| {
            let view = session.bookmark_view();
            let first = view.entries.first().filter(|_| view.editable)?.uid;
            Some(session.bookmark_edit(view.version, BookmarkOp::Rename { uid: first, title: "Census".into() }).and_then(|view| session.bookmark_edit(view.version, BookmarkOp::Add { page: 0, title: "Census".into(), after: Some(first) })).map(|_| ()))
        })),
        ("mark", false, Box::new(|session| { let next = session.proposed_fill(0, at(0.7, 0.1, 0.8, 0.15), 0, [0.0; 3], FillKind::Mark { mark: Mark::Tick, width: 1.0 }); commit(session, next) })),
        ("crop", false, Box::new(|session| Some(session.apply(PageEdit::Crop { page: 0, crop: at(0.05, 0.05, 0.95, 0.95) }).map(|_| ())))),
    ];
    let mut labels = Vec::new();
    for wanted in edits.iter().map(|(name, ..)| *name).chain(["all together"]) {
        let mut session = EditSession::new(bytes.to_vec(), pages.len());
        let commentable = session.comments_reason().is_none();
        let mut made = 0;
        for (name, annotates, edit) in &edits {
            if (wanted != "all together" && wanted != *name) || (*annotates && !commentable) { continue; }
            match edit(&mut session) { None => {} Some(Ok(())) => made += 1, Some(Err(_)) => labels.push(format!("edit, {wanted}: {name} refused when made")) }
        }
        if made == 0 { continue; }
        let result = match session.export_unchecked_for_test() {
            Err(_) => "save refused before the check".into(),
            Ok(copy) => match crate::pdf_load::load_admitted(&copy).map(|copy| check(source, &copy, &planned(&session))) {
                Err(_) => "MISMATCH: the copy does not load".into(),
                Ok(Ok(_)) => "keeps everything".into(),
                Ok(Err(Fault::Changed(place))) => format!("MISMATCH: {place}"),
                Ok(Err(Fault::TooLarge)) => "MISMATCH: past a limit".to_owned(),
            },
        };
        labels.push(format!("edit, {wanted}: {result}"));
    }
    labels
}

/// T0 of the tagged-comments design: a read-only census over a folder of real PDFs. Prints fixed labels and counts
/// only, never a file name, path or anything from a file.
/// `SM5_TAGGED_CENSUS_DIR=<folder> cargo test --release --bins tagged_census -- --ignored --nocapture`
/// With `SM5_TAGGED_CENSUS_SAMPLE=<files to leave out>,<tagged files wanted>,<minutes>` it leaves out the first files in
/// folder order and takes the others in a fixed random order until it has enough tagged ones or the time is up.
#[test]
#[ignore = "manual read-only census: set SM5_TAGGED_CENSUS_DIR"]
fn tagged_census_real_files() {
    use std::{collections::BTreeMap, io::Read, time::Duration};
    #[derive(Default)]
    struct Found { labels: Vec<String>, objects: usize, values: usize, tree: usize, dangling: usize, growth: f64, load: Duration, plain: Duration, check: Duration, bytes: usize }
    fn inspect(bytes: Vec<u8>) -> Option<Found> {
        let started = Instant::now();
        let Ok(source) = crate::pdf_load::load(&bytes) else { return Some(Found { labels: vec!["not loaded (not counted as tagged)".into()], ..Found::default() }) };
        let load = started.elapsed();
        if !is_tagged(&source) { return None; }
        let mut found = Found { load, bytes: bytes.len(), ..Found::default() };
        let mut label = |text: String| found.labels.push(text);
        let catalog = source.catalog().unwrap();
        label("tagged".into());
        let mut others = 0;
        for key in ["AcroForm", "PageLabels", "Threads", "Outlines"] { if catalog.has(key.as_bytes()) { label(format!("also has /{key}")); others += usize::from(key != "Outlines"); } }
        if source.is_encrypted() || source.encryption_state.is_some() { label("also encrypted".into()); others += 1; }
        if crate::signed_guard::is_signed(&source) { label("also signed".into()); others += 1; }
        if others == 0 { label("no second refusal reason".into()); }
        let pages: Vec<ObjectId> = source.get_pages().into_values().collect();
        let mut tabs: Vec<&str> = pages.iter().filter_map(|page| source.get_dictionary(*page).ok()).map(|page| match page.get(b"Tabs") { Err(_) => "absent", Ok(Object::Name(name)) => match name.as_slice() { b"S" => "/S", b"R" => "/R", b"C" => "/C", _ => "another name" }, Ok(_) => "not a name" }).collect();
        tabs.sort_unstable(); tabs.dedup();
        for value in tabs { label(format!("files with a page whose /Tabs is {value}")); }
        let metadata = source.dereference(value(catalog, b"Metadata")).ok().and_then(|(_, value)| value.as_stream().ok()).map(|stream| crate::fill_content::decode_stream(stream, 16 << 20, &mut crate::fill_content::Work::new()).unwrap_or_default());
        if metadata.is_some_and(|text| text.windows(7).any(|window| window == b"pdfuaid")) { label("says it is PDF/UA (pdfuaid)".into()); }
        match source.dereference(value(catalog, b"StructTreeRoot")) {
            Ok((_, Object::Dictionary(root))) => {
                let mut highest = -1i64;
                for value in source.objects.values().filter_map(dict_of) { for key in [b"StructParent".as_slice(), b"StructParents"] { if let Ok(Object::Integer(number)) = value.get(key) { highest = highest.max(*number); } } }
                label(match root.get(b"ParentTreeNextKey") { Err(_) => "/ParentTreeNextKey absent", Ok(Object::Integer(next)) if *next > highest => "/ParentTreeNextKey valid", Ok(Object::Integer(_)) => "/ParentTreeNextKey too low", Ok(_) => "/ParentTreeNextKey not a number" }.into());
                if !root.has(b"ParentTree") { label("no /ParentTree".into()); }
            }
            Ok((_, Object::Null)) | Err(_) => label("tag root missing or null".into()),
            Ok(_) => label("tag root is not a dictionary".into()),
        }
        let highest = source.objects.keys().next_back().map_or(0, |id| id.0);
        let mut dangling = 0;
        crate::object_numbers::for_each_reference(&source, &mut |number| dangling += usize::from(number > highest));
        match tree_references(&source, MAX_OBJECTS, MAX_VALUES) { Some(tree) => found.tree = tree.len(), None => found.labels.push("the tag tree is past a limit".into()) }
        let survey = crate::annotations::survey(&source, &HashSet::new());
        for entry in survey.pages.iter().flatten() { if let Some(reason) = entry.shape.as_ref().and_then(|shape| shape.styling.reason).filter(|reason| [TAGGED_LOOK, UNCHECKED_LOOK].contains(&reason.text)) { found.labels.push(format!("shapes refused a restyle: {}", reason.code)); } }
        found.dangling = dangling;
        if dangling > 0 { found.labels.push("has a broken reference above its highest object".into()); }
        let mut session = EditSession::new(bytes, pages.len());
        if session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).is_err() { found.labels.push("rotate refused at the edit".into()); return Some(found); }
        // The same save as `export`, in its two parts, so that a refusal names its place and each part is timed.
        let started = Instant::now();
        let copy = match session.export_unchecked_for_test() { Ok(copy) => copy, Err(_) => { found.labels.push("copy refused before the check".into()); return Some(found); } };
        found.plain = started.elapsed();
        found.growth = copy.len() as f64 / found.bytes as f64;
        let again = session.load_source_for_test();
        let started = Instant::now();
        match crate::pdf_load::load_admitted(&copy) {
            Err(_) => found.labels.push("MISMATCH: the copy does not load".into()),
            Ok(copy) => match check(&again, &copy, &planned(&session)) {
                Ok(visited) => { found.labels.push("rotated copy keeps everything".into()); (found.objects, found.values) = (visited.objects, visited.values); }
                Err(Fault::Changed(place)) => found.labels.push(format!("MISMATCH: {place}")),
                Err(Fault::TooLarge) => found.labels.push("MISMATCH: past a limit".into()),
            },
        }
        found.check = started.elapsed();
        found.labels.extend(census_edits(&session.source, &again, &pages));
        Some(found)
    }
    let Ok(folder) = std::env::var("SM5_TAGGED_CENSUS_DIR") else { return };
    let started = Instant::now();
    let mut pending = vec![std::path::PathBuf::from(folder)];
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut found_files = Vec::new();
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { *counts.entry("unreadable folder".into()).or_insert(0) += 1; continue };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else { continue };
            if crate::comments::lockdown_tests::is_reparse_point(&metadata) { continue; }
            let path = entry.path();
            if metadata.is_dir() { pending.push(path); continue; }
            if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) { found_files.push((path, metadata.len())); }
        }
    }
    let sample: Option<Vec<u64>> = std::env::var("SM5_TAGGED_CENSUS_SAMPLE").ok().map(|sample| sample.split(',').map(|number| number.parse().unwrap()).collect());
    let (wanted, limit) = match sample.as_deref() { None => (usize::MAX, Duration::MAX), Some([_, wanted, minutes]) => (*wanted as usize, Duration::from_secs(minutes * 60)), Some(_) => panic!("SM5_TAGGED_CENSUS_SAMPLE takes three numbers") };
    if let Some(sample) = &sample {
        let all = found_files.len();
        let mut order: Vec<_> = found_files.into_iter().enumerate().skip(sample[0] as usize).collect();
        order.sort_by_key(|(index, _)| Sha256::digest(index.to_le_bytes()));
        found_files = order.into_iter().map(|(_, file)| file).collect();
        println!("sample: from {} of {all} PDF files, in random order", found_files.len());
    }
    let mut tagged: Vec<Found> = Vec::new();
    let mut files = 0;
    let totals = |files: usize, counts: &BTreeMap<String, usize>| { println!("tagged census: {files} PDF files, {:?}", started.elapsed()); for (label, count) in counts { println!("  {label}: {count}"); } };
    for (path, length) in found_files {
        if tagged.len() >= wanted || started.elapsed() > limit { break; }
        files += 1;
        // Often, so that a stopped run keeps what it found.
        if files % 100 == 0 { totals(files, &counts); }
        if length > 512 << 20 { *counts.entry("skipped: over 512 MiB".into()).or_insert(0) += 1; continue; }
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = std::fs::File::open(&path).and_then(|file| file.take(512 << 20).read_to_end(&mut bytes)).is_ok();
            let _ = sender.send(if read { inspect(bytes) } else { Some(Found { labels: vec!["unreadable file".into()], ..Found::default() }) });
        });
        match receiver.recv_timeout(Duration::from_secs(180)) {
            Ok(None) => *counts.entry("not tagged".into()).or_insert(0) += 1,
            Ok(Some(found)) => { for label in &found.labels { *counts.entry(label.clone()).or_insert(0) += 1; } if found.labels.iter().any(|label| label == "tagged") { tagged.push(found); } }
            Err(_) => *counts.entry("skipped: over 3 minutes or stopped".into()).or_insert(0) += 1,
        }
    }
    totals(files, &counts);
    let spread = |name: &str, mut values: Vec<f64>| { values.sort_by(f64::total_cmp); if let (Some(last), count) = (values.last(), values.len()) { println!("  {name}: median {:.3}, 95th percentile {:.3}, largest {last:.3}", values[count / 2], values[count * 95 / 100]); } };
    let of = |value: fn(&Found) -> f64| tagged.iter().map(value).collect::<Vec<_>>();
    spread("objects the tag tree refers to", of(|found| found.tree as f64));
    spread("objects compared", of(|found| found.objects as f64));
    spread("values compared", of(|found| found.values as f64));
    spread("broken references above the highest object", of(|found| found.dangling as f64));
    spread("copy size over source size", tagged.iter().map(|found| found.growth).filter(|growth| *growth > 0.0).collect());
    spread("load, ms", of(|found| found.load.as_secs_f64() * 1e3));
    spread("save without the check, ms", of(|found| found.plain.as_secs_f64() * 1e3));
    spread("the check with the load of the copy, ms", of(|found| found.check.as_secs_f64() * 1e3));
}

#[path = "tagged_comments_tests.rs"]
mod comments;
