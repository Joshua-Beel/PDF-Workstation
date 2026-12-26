//! The app's own saved drawings (SM3 P2-7b commit 6; SM7 ruling D6, O1-O8). Included from `comments.rs` tests.
use super::drawing_tests::drawing;
use super::*;
use crate::editor::{EditSession, PageSpec};
use lopdf::{dictionary, Document, Object, ObjectId, StringFormat};

fn sample() -> Vec<u8> { std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }

/// The sample saved through the app with `drawings` on page 0, as bytes.
fn saved(drawings: Vec<AppDrawing>) -> Vec<u8> {
    let mut session = EditSession::new(sample(), 6);
    let mut next = session.plan.clone(); next[0].drawings = drawings; session.commit_comments(next);
    session.export(None).unwrap()
}
fn reload(document: &mut Document) -> Document { let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); Document::load_mem(&bytes).unwrap() }
/// The first Ink annotation on page 0: (page, annotation, appearance).
fn ink(document: &Document) -> (ObjectId, ObjectId, ObjectId) {
    let page = document.get_pages()[&1];
    let entries = page_annots(document, page).unwrap().unwrap().1.to_vec();
    let id = entries.iter().filter_map(|entry| entry.as_reference().ok()).find(|id| document.get_dictionary(*id).unwrap().get(b"Subtype").unwrap().as_name().unwrap() == b"Ink").unwrap();
    let appearance = document.get_dictionary(id).unwrap().get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
    (page, id, appearance)
}
fn add_annotation(document: &mut Document, page: ObjectId, annotation: lopdf::Dictionary) -> ObjectId {
    let id = document.add_object(Object::Dictionary(annotation));
    let page_dict = document.get_dictionary_mut(page).unwrap();
    let mut entries = page_dict.get(b"Annots").map(|value| value.as_array().unwrap().clone()).unwrap_or_default();
    entries.push(Object::Reference(id)); page_dict.set("Annots", entries);
    id
}

/// O8: a drawing the app saved is the app's after reopening: listed with its exact typed values, not foreign,
/// in the plan of a new session without making it dirty, and deletable; the deleted file has no Ink left.
#[test]
fn a_saved_drawing_is_owned_after_reopening_and_can_be_deleted() {
    let mut first = drawing(3, 4); first.ink.width = 1.0; first.ink.color = [0.25, 0.5, 0.75]; first.ink.opacity = 0.5;
    first.ink.strokes[1] = vec![(100.125, 200.5), (0.0, 3.0e-5), (612.0, 792.0)];
    let second = drawing(1, 1);
    let bytes = saved(vec![first.clone(), second.clone()]);
    let document = Document::load_mem(&bytes).unwrap();
    let owned = read_owned(&document).unwrap();
    assert_eq!(owned.drawings[0], vec![first.clone(), second.clone()]);
    assert_eq!((owned.foreign, owned.app.len()), (0, 2));
    let mut session = EditSession::new(bytes.clone(), 6);
    assert_eq!(session.plan[0].drawings, vec![first.clone(), second.clone()]);
    assert!(!session.dirty()); assert!(session.note_source(&session.plan).unwrap().is_none(), "an unchanged saved drawing is not a change");
    assert!(!session.removes_saved_annotation());
    let next = session.proposed_drawing_delete(&first.id).unwrap(); session.commit_comments(next);
    assert!(session.removes_saved_annotation(), "O7: deleting a saved drawing replaces a saved object");
    let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
    assert_eq!(read_owned(&output).unwrap().drawings[0], vec![second.clone()]);
    let next = session.proposed_drawing_delete(&second.id).unwrap(); session.commit_comments(next);
    let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
    let page = output.get_pages()[&1];
    assert!(page_annots(&output, page).unwrap().is_none(), "no Ink is left behind");
    assert!(!output.objects.values().any(|object| object.as_dict().is_ok_and(|dict| dict.get(b"Subtype").is_ok_and(|value| value.as_name().ok() == Some(b"Ink")))));
}

/// O7: moving or restyling a saved drawing marks a saved object as replaced; the writer regenerates it in its
/// place and the result is owned again with the new values and its old `created`.
#[test]
fn moving_or_restyling_a_saved_drawing_regenerates_it_in_place() {
    let (kept, target) = (drawing(1, 2), drawing(2, 2));
    let bytes = saved(vec![kept.clone(), target.clone()]);
    for restyle in [false, true] {
        let mut session = EditSession::new(bytes.clone(), 6);
        let next = session.proposed_drawing_change(&target.id, |ink| if restyle { Ok(Ink { color: [0.0, 0.0, 1.0], ..ink.clone() }) } else { crate::drawing_input::moved_ink(ink, 10.0, 5.0) }).unwrap();
        session.commit_comments(next);
        assert!(session.removes_saved_annotation());
        let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
        let drawings = read_owned(&output).unwrap().drawings.remove(0);
        assert_eq!(drawings.len(), 2); assert_eq!(drawings[0], kept, "the kept drawing keeps its place and values");
        assert_eq!((&drawings[1].id, &drawings[1].created), (&target.id, &target.created));
        assert_eq!(drawings[1].ink, session.plan[0].drawings[1].ink);
    }
}

/// O1: every key added, removed or of another type or form keeps the drawing foreign, and a foreign drawing is
/// never deleted or rewritten: a later write that adds a drawing to the page keeps it, in place, unchanged.
#[test]
fn every_deviation_from_the_app_format_keeps_the_drawing_foreign() {
    let bytes = saved(vec![drawing(2, 3)]);
    let base = Document::load_mem(&bytes).unwrap();
    assert_eq!(read_owned(&base).unwrap().drawings[0].len(), 1);
    type Change = Box<dyn Fn(&mut Document, ObjectId, ObjectId, ObjectId)>;
    let set = |key: &'static str, value: Object| -> Change { Box::new(move |document: &mut Document, _, id, _| document.get_dictionary_mut(id).unwrap().set(key, value.clone())) };
    let mut changes: Vec<(String, Change)> = Vec::new();
    for key in ["Type", "Subtype", "Rect", "InkList", "BS", "C", "CA", "NM", "F", "P", "AP", "Subj", "CreationDate", "M"] {
        changes.push((format!("without /{key}"), Box::new(move |document: &mut Document, _, id, _| { document.get_dictionary_mut(id).unwrap().remove(key.as_bytes()); })));
    }
    for key in ["T", "IT", "Popup", "IRT", "OC", "BM", "ca", "AS", "Contents", "Border", "StructParent"] { changes.push((format!("with /{key}"), set(key, Object::Integer(1)))); }
    let string = |text: &str| Object::String(text.as_bytes().to_vec(), StringFormat::Literal);
    changes.extend([
        ("/Type as a string".to_owned(), set("Type", string("Annot"))),
        ("/Subtype Square".to_owned(), set("Subtype", Object::Name(b"Square".to_vec()))),
        ("/Rect as a name".to_owned(), set("Rect", Object::Name(b"R".to_vec()))),
        ("/Rect with five numbers".to_owned(), set("Rect", Object::Array(vec![0.into(), 0.into(), 1.into(), 1.into(), 1.into()]))),
        ("/C with four components".to_owned(), set("C", Object::Array(vec![1.into(), 0.into(), 0.into(), 0.into()]))),
        ("/C with a name".to_owned(), set("C", Object::Array(vec![1.into(), Object::Name(b"x".to_vec()), 0.into()]))),
        ("/CA as a string".to_owned(), set("CA", string("1"))),
        ("/NM as a name".to_owned(), Box::new(|document: &mut Document, _, id, _| { let dict = document.get_dictionary_mut(id).unwrap(); let value = dict.get(b"NM").unwrap().as_str().unwrap().to_vec(); dict.set("NM", Object::Name(value)); })),
        ("/NM in upper case".to_owned(), Box::new(|document: &mut Document, _, id, _| { let dict = document.get_dictionary_mut(id).unwrap(); let value = dict.get(b"NM").unwrap().as_str().unwrap().to_ascii_uppercase(); dict.set("NM", Object::String(value, StringFormat::Literal)); })),
        ("/F 0".to_owned(), set("F", Object::Integer(0))),
        ("/F 4.5".to_owned(), set("F", Object::Real(4.5))),
        ("/P another page".to_owned(), Box::new(|document: &mut Document, _, id, _| { let other = document.get_pages()[&2]; document.get_dictionary_mut(id).unwrap().set("P", other); })),
        ("/Subj Pen".to_owned(), set("Subj", string("Pen"))),
        ("/Subj as a name".to_owned(), set("Subj", Object::Name(b"Pencil".to_vec()))),
        ("/CreationDate invalid".to_owned(), set("CreationDate", string("yesterday"))),
        ("/M as a name".to_owned(), set("M", Object::Name(b"D:20261206120000Z".to_vec()))),
        ("/InkList by reference".to_owned(), Box::new(|document: &mut Document, _, id, _| { let list = document.get_dictionary(id).unwrap().get(b"InkList").unwrap().clone(); let list = document.add_object(list); document.get_dictionary_mut(id).unwrap().set("InkList", list); })),
        ("/InkList with a stroke by reference".to_owned(), Box::new(|document: &mut Document, _, id, _| { let mut list = document.get_dictionary(id).unwrap().get(b"InkList").unwrap().as_array().unwrap().clone(); let stroke = document.add_object(list[0].clone()); list[0] = Object::Reference(stroke); document.get_dictionary_mut(id).unwrap().set("InkList", list); })),
        ("/InkList with a string".to_owned(), Box::new(|document: &mut Document, _, id, _| { let mut list = document.get_dictionary(id).unwrap().get(b"InkList").unwrap().as_array().unwrap().clone(); list[0].as_array_mut().unwrap()[0] = Object::String(b"1".to_vec(), StringFormat::Literal); document.get_dictionary_mut(id).unwrap().set("InkList", list); })),
        ("/InkList with an odd stroke".to_owned(), Box::new(|document: &mut Document, _, id, _| { let mut list = document.get_dictionary(id).unwrap().get(b"InkList").unwrap().as_array().unwrap().clone(); list[0].as_array_mut().unwrap().pop(); document.get_dictionary_mut(id).unwrap().set("InkList", list); })),
        ("/BS by reference".to_owned(), Box::new(|document: &mut Document, _, id, _| { let border = document.get_dictionary(id).unwrap().get(b"BS").unwrap().clone(); let border = document.add_object(border); document.get_dictionary_mut(id).unwrap().set("BS", border); })),
        ("/BS with a dash".to_owned(), Box::new(|document: &mut Document, _, id, _| { document.get_dictionary_mut(id).unwrap().get_mut(b"BS").unwrap().as_dict_mut().unwrap().set("D", vec![3.into()]); })),
        ("/BS /S /D".to_owned(), Box::new(|document: &mut Document, _, id, _| { document.get_dictionary_mut(id).unwrap().get_mut(b"BS").unwrap().as_dict_mut().unwrap().set("S", Object::Name(b"D".to_vec())); })),
        ("/BS /W as a string".to_owned(), Box::new(|document: &mut Document, _, id, _| { document.get_dictionary_mut(id).unwrap().get_mut(b"BS").unwrap().as_dict_mut().unwrap().set("W", Object::String(b"2".to_vec(), StringFormat::Literal)); })),
        ("/AP with /D".to_owned(), Box::new(|document: &mut Document, _, id, appearance| { document.get_dictionary_mut(id).unwrap().get_mut(b"AP").unwrap().as_dict_mut().unwrap().set("D", appearance); })),
        ("/AP /N not a stream".to_owned(), Box::new(|document: &mut Document, _, id, _| { let other = document.add_object(dictionary! {}); document.get_dictionary_mut(id).unwrap().get_mut(b"AP").unwrap().as_dict_mut().unwrap().set("N", other); })),
        ("/AP by reference".to_owned(), Box::new(|document: &mut Document, _, id, _| { let ap = document.get_dictionary(id).unwrap().get(b"AP").unwrap().clone(); let ap = document.add_object(ap); document.get_dictionary_mut(id).unwrap().set("AP", ap); })),
        ("/Rect one ulp off".to_owned(), Box::new(|document: &mut Document, _, id, _| { let dict = document.get_dictionary_mut(id).unwrap(); let mut rect = values(dict.get(b"Rect").unwrap()).unwrap(); rect[2] = f32::from_bits(rect[2].to_bits() + 1); dict.set("Rect", rect.into_iter().map(Object::Real).collect::<Vec<_>>()); })),
        ("an appearance one byte off".to_owned(), Box::new(|document: &mut Document, _, _, appearance| { let stream = document.get_object_mut(appearance).unwrap().as_stream_mut().unwrap(); let mut content = stream.content.clone(); content[2] = b' '; stream.set_content(content); })),
        ("an appearance one byte longer".to_owned(), Box::new(|document: &mut Document, _, _, appearance| { let stream = document.get_object_mut(appearance).unwrap().as_stream_mut().unwrap(); let mut content = stream.content.clone(); content.push(b'\n'); stream.set_content(content); })),
        ("an appearance with /Filter".to_owned(), Box::new(|document: &mut Document, _, _, appearance| { document.get_object_mut(appearance).unwrap().as_stream_mut().unwrap().dict.set("Filter", Object::Name(b"FlateDecode".to_vec())); })),
        ("an appearance with another key".to_owned(), Box::new(|document: &mut Document, _, _, appearance| { document.get_object_mut(appearance).unwrap().as_stream_mut().unwrap().dict.set("Matrix", vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()]); })),
        ("an appearance with another BBox".to_owned(), Box::new(|document: &mut Document, _, _, appearance| { document.get_object_mut(appearance).unwrap().as_stream_mut().unwrap().dict.set("BBox", vec![0.into(), 0.into(), 1.into(), 1.into()]); })),
        ("a duplicated /NM on another app's annotation".to_owned(), Box::new(|document: &mut Document, page, id, _| { let name = document.get_dictionary(id).unwrap().get(b"NM").unwrap().clone(); add_annotation(document, page, dictionary! { "Type" => "Annot", "Subtype" => "Square", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "NM" => name }); })),
        ("a shared appearance".to_owned(), Box::new(|document: &mut Document, page, _, appearance| { add_annotation(document, page, dictionary! { "Type" => "Annot", "Subtype" => "Square", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "AP" => dictionary! { "N" => appearance } }); })),
        ("an /IRT pointing at it".to_owned(), Box::new(|document: &mut Document, page, id, _| { add_annotation(document, page, dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "IRT" => id }); })),
        ("a /Popup elsewhere pointing at it".to_owned(), Box::new(|document: &mut Document, page, id, _| { add_annotation(document, page, dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "Popup" => id }); })),
        ("listed twice".to_owned(), Box::new(|document: &mut Document, page, id, _| { let dict = document.get_dictionary_mut(page).unwrap(); let mut entries = dict.get(b"Annots").unwrap().as_array().unwrap().clone(); entries.push(Object::Reference(id)); dict.set("Annots", entries); })),
        ("listed on another page too".to_owned(), Box::new(|document: &mut Document, _, id, _| { let other = document.get_pages()[&2]; document.get_dictionary_mut(other).unwrap().set("Annots", vec![Object::Reference(id)]); })),
        ("referenced from the catalog".to_owned(), Box::new(|document: &mut Document, _, id, _| { document.catalog_mut().unwrap().set("Extra", id); })),
    ]);
    for (label, change) in &changes {
        let mut document = base.clone();
        let (page, id, appearance) = ink(&document);
        change(&mut document, page, id, appearance);
        let mut document = reload(&mut document);
        let owned = match read_owned(&document) { Ok(owned) => owned, Err(error) => panic!("{label}: {error}") };
        assert!(owned.drawings.iter().all(Vec::is_empty), "{label}: must be foreign");
        assert!(!owned.app.contains_key(&id), "{label}");
        // A foreign drawing is never deleted or rewritten, even when its page is written.
        let before = (format!("{:?}", document.get_object(id).unwrap()), document.get_object(appearance).map(|object| format!("{object:?}")).ok());
        let mut plan: Vec<PageSpec> = (0..owned.notes.len()).map(|source| PageSpec { source, turns: 0, crop: None, notes: owned.notes[source].clone(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() }).collect();
        plan[0].drawings.push(drawing(1, 2));
        write(&mut document, &plan).unwrap();
        let listed = page_annots(&document, page).unwrap().unwrap().1.to_vec();
        assert!(listed.contains(&Object::Reference(id)), "{label}: the foreign drawing stays listed");
        assert_eq!((format!("{:?}", document.get_object(id).unwrap()), document.get_object(appearance).map(|object| format!("{object:?}")).ok()), before, "{label}: unchanged");
    }
}

/// O4: two app drawings with one `/NM` are both foreign, and so are a note and a drawing sharing one.
#[test]
fn a_duplicated_drawing_id_makes_both_foreign() {
    let bytes = saved(vec![drawing(1, 2)]);
    let mut document = Document::load_mem(&bytes).unwrap();
    let (_, id, appearance) = ink(&document);
    let other = document.get_pages()[&2];
    let mut copy = document.get_dictionary(id).unwrap().clone(); copy.set("P", other);
    let stream = document.get_object(appearance).unwrap().as_stream().unwrap().clone(); let copied = document.add_object(stream);
    copy.set("AP", dictionary! { "N" => copied });
    let copy = add_annotation(&mut document, other, copy);
    let document = reload(&mut document);
    let owned = read_owned(&document).unwrap();
    assert!(owned.drawings.iter().all(Vec::is_empty)); assert!(!owned.app.contains_key(&id) && !owned.app.contains_key(&copy));
    // With a fresh UUID the copy is the app's too: the clash was the only reason.
    let mut document = document.clone();
    document.get_dictionary_mut(copy).unwrap().set("NM", Object::String(new_id().unwrap().into_bytes(), StringFormat::Literal));
    let owned = read_owned(&reload(&mut document)).unwrap();
    assert_eq!((owned.drawings[0].len(), owned.drawings[1].len()), (1, 1));
}

/// O5: candidates that pass the key check count toward the 1,000 annotations and the 2,097,152-point cap before
/// any appearance is rebuilt; past either, commenting is refused at document level. Exactly at the cap passes.
#[test]
fn candidates_over_the_caps_refuse_commenting() {
    let clone_onto = |document: &mut Document, id: ObjectId, copies: usize| {
        let page = document.get_pages()[&1];
        for _ in 0..copies { let mut copy = document.get_dictionary(id).unwrap().clone(); copy.set("NM", Object::String(new_id().unwrap().into_bytes(), StringFormat::Literal)); add_annotation(document, page, copy); }
    };
    let mut document = Document::load_mem(&saved(vec![drawing(1, MAX_INK_POINTS)])).unwrap();
    let (_, id, _) = ink(&document);
    clone_onto(&mut document, id, 15);
    let owned = read_owned(&document).unwrap();
    assert_eq!(owned.foreign, 16, "exactly 2,097,152 points pass the cap; the shared appearance keeps them foreign");
    clone_onto(&mut document, id, 1);
    assert_eq!(read_owned(&document).err().unwrap(), OWNED_LIMIT);
    let mut document = Document::load_mem(&saved(vec![drawing(1, 1)])).unwrap();
    let (_, id, _) = ink(&document);
    clone_onto(&mut document, id, MAX_NOTES - 1);
    assert!(read_owned(&document).is_ok());
    clone_onto(&mut document, id, 1);
    assert_eq!(read_owned(&document).err().unwrap(), OWNED_LIMIT);
    // Owned notes and drawings together are limited to 1,000 too, and the message counts the comments (SM7 D3 on e943b8d).
    assert!(OWNED_LIMIT.starts_with("The PDF has more of the app's own comments, drawings, shapes and text boxes than"), "{OWNED_LIMIT}");
    let mut session = EditSession::new(sample(), 6);
    let mut next = session.plan.clone(); next[0].drawings = (0..MAX_NOTES).map(|_| drawing(1, 1)).collect(); session.commit_comments(next);
    let mut document = Document::load_mem(&session.export(None).unwrap()).unwrap();
    assert_eq!(read_owned(&document).unwrap().drawings[0].len(), MAX_NOTES);
    let page = document.get_pages()[&2];
    let note = Note { quads: None, created: Some("D:20261206120000Z".into()), modified: Some("D:20261206120000Z".into()), id: new_id().unwrap(), kind: AnnotationKind::Highlight, rect: crate::editor::CropBox { left: 10.0, bottom: 10.0, right: 30.0, top: 30.0 }, contents: String::new() };
    let entries = new_annotation(&mut document, page, &note).unwrap();
    document.get_dictionary_mut(page).unwrap().set("Annots", entries);
    assert!(read_owned(&reload(&mut document)).err().unwrap().contains("1,000"));
}

/// O6: the document-level refusals still come first; a saved drawing does not make a form PDF commentable.
#[test]
fn document_level_refusals_are_unchanged() {
    let mut document = Document::load_mem(&saved(vec![drawing(1, 2)])).unwrap();
    document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => vec![Object::Null] });
    assert!(read_owned(&document).err().unwrap().contains("forms"));
}

/// O4, code review P3-1 on `4064010`: a duplicate `/NM` counts wherever it is, inline in another page's
/// `/Annots` or on an annotation object no page lists, and keeps the drawing foreign.
#[test]
fn a_duplicate_id_inline_or_unlisted_keeps_the_drawing_foreign() {
    let base = Document::load_mem(&saved(vec![drawing(1, 2)])).unwrap();
    let (_, id, _) = ink(&base);
    let name = base.get_dictionary(id).unwrap().get(b"NM").unwrap().clone();
    let square = |name: Object| dictionary! { "Type" => "Annot", "Subtype" => "Square", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "NM" => name };
    let mut inline = base.clone();
    let other = inline.get_pages()[&2];
    inline.get_dictionary_mut(other).unwrap().set("Annots", vec![Object::Dictionary(square(name.clone()))]);
    let mut unlisted = base.clone();
    unlisted.add_object(Object::Dictionary(square(name)));
    for (label, mut document) in [("inline", inline), ("unlisted", unlisted)] {
        let owned = read_owned(&reload(&mut document)).unwrap();
        assert!(owned.drawings.iter().all(Vec::is_empty), "{label}");
    }
    let mut fresh = base.clone();
    fresh.add_object(Object::Dictionary(square(Object::String(new_id().unwrap().into_bytes(), StringFormat::Literal))));
    assert_eq!(read_owned(&reload(&mut fresh)).unwrap().drawings[0].len(), 1, "another ID elsewhere changes nothing");
}
