//! The app's own saved text boxes after the file is reopened (SM7 W12, under the conditions of
//! `sm7-ruling-delete-after-reopen`; required tests 1 to 7, 9 and 10). The reference and listing rules are shared with
//! shapes, whose tests cover each kind of reference; recovery (8) is in `recovery_absence_tests.rs`.
use super::*;
use crate::annotation_drawing_owned::number;
use crate::annotation_freetext::{Align, FreeText, Rotation, StandardFont};
use crate::annotation_freetext_plan::tests::plain;
use crate::editor::{EditSession, PageEdit, PageSpec};
use lopdf::{dictionary, Document, Object, ObjectId, StringFormat};

const CREATED: &str = "D:20261225120000Z";
fn sample() -> Vec<u8> { std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }
fn app(freetext: FreeText) -> AppTextBox { AppTextBox { id: new_id().unwrap(), freetext, created: CREATED.into(), modified: CREATED.into() } }
/// A box using every optional key: a fill, a turn, an alignment, an opacity and text outside ASCII.
fn styled() -> FreeText {
    let mut freetext = plain("Gr\u{fc}n \u{2014} \u{20ac}5 (a\\b)\nsecond line");
    freetext.font.font = StandardFont::TimesBold; freetext.size = 9.5; freetext.text_colour = vec![0.1, 0.2, 0.3]; freetext.fill = vec![1.0, 1.0, 0.8];
    freetext.opacity = 0.4; freetext.align = Align::Right; freetext.rotation = Rotation::R90; freetext.rect.left = 50.1;
    freetext
}
fn saved(text_boxes: Vec<AppTextBox>) -> Vec<u8> {
    let mut session = EditSession::new(sample(), 6);
    let mut next = session.plan.clone(); next[0].text_boxes = text_boxes; session.commit_comments(next);
    session.export(None).unwrap()
}
fn bytes(document: &mut Document) -> Vec<u8> { let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes }
fn entries(document: &Document, page: ObjectId) -> Vec<Object> { page_annots(document, page).unwrap().map(|(_, entries)| entries.to_vec()).unwrap_or_default() }
fn first(document: &Document) -> (ObjectId, ObjectId, ObjectId) {
    let page = document.get_pages()[&1];
    let id = entries(document, page)[0].as_reference().unwrap();
    (page, id, document.get_dictionary(id).unwrap().get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap())
}
fn list(document: &mut Document, page: ObjectId, annotation: Dictionary) -> ObjectId {
    let id = document.add_object(annotation);
    let mut all = entries(document, page); all.push(Object::Reference(id));
    document.get_dictionary_mut(page).unwrap().set("Annots", all);
    id
}
fn string(text: &str) -> Object { Object::String(text.as_bytes().to_vec(), StringFormat::Literal) }
fn holds(bytes: &[u8], text: &str) -> bool { bytes.windows(text.len()).any(|window| window == text.as_bytes()) }
fn delete(session: &mut EditSession, id: &str) { let next = session.proposed_text_box_delete(id).unwrap(); session.commit_comments(next); }

/// Tests 1 and 2: every font, turn and alignment, with and without the optional keys, is the app's after a reopen and
/// does not make the file dirty; once deleted, neither its objects nor its UUID are in the saved bytes.
#[test]
fn a_saved_text_box_is_owned_and_leaves_nothing_when_deleted() {
    let mut boxes = Vec::new();
    for font in StandardFont::ALL.into_iter().filter(|font| font.is_latin()) { for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] { for align in [Align::Left, Align::Centre, Align::Right] {
        let mut freetext = if boxes.len() % 2 == 0 { plain("Net mineral acres\n(a\\b)") } else { styled() };
        freetext.font.font = font; freetext.rotation = rotation; freetext.align = align; boxes.push(app(freetext));
    } } }
    let session = EditSession::new(saved(boxes.clone()), 6);
    assert_eq!(session.plan[0].text_boxes, boxes);
    assert!(!session.dirty() && session.note_source(&session.plan).unwrap().is_none() && !session.removes_saved_annotation());
    for freetext in [plain("Text"), styled()] {
        let text_box = app(freetext);
        let source = saved(vec![text_box.clone()]);
        let mut session = EditSession::new(source.clone(), 6);
        let owned = read_owned(&Document::load_mem(&source).unwrap()).unwrap();
        assert_eq!((owned.foreign, owned.app.len(), owned.held.len()), (0, 1, 0));
        assert!(session.view_only_annotations().unwrap().pages.iter().all(Vec::is_empty), "not listed as another app's");
        delete(&mut session, &text_box.id);
        assert!(session.dirty() && session.removes_saved_annotation());
        let output = session.export(None).unwrap();
        assert!(holds(&source, &text_box.id) && !holds(&output, &text_box.id), "the UUID is gone from the file");
        let document = Document::load_mem(&output).unwrap();
        assert!(entries(&document, document.get_pages()[&1]).is_empty());
        assert_eq!(document.objects.len(), Document::load_mem(&saved(Vec::new())).unwrap().objects.len(), "no annotation or appearance is left");
    }
}

/// A changed saved text box is written again in its own slot with its ID and creation date, and is owned again.
#[test]
fn a_changed_saved_text_box_keeps_its_place_its_id_and_its_creation_date() {
    let boxes = vec![app(styled()), app(plain("Kept"))];
    let mut session = EditSession::new(saved(boxes.clone()), 6);
    let mut freetext = styled(); freetext.text = "Changed".into(); freetext.fill = Vec::new(); freetext.rect.left += 10.0;
    let next = session.proposed_text_box_update(&boxes[0].id, freetext.clone()).unwrap(); session.commit_comments(next);
    assert!(session.removes_saved_annotation());
    let reopened = EditSession::new(session.export(None).unwrap(), 6);
    let found = &reopened.plan[0].text_boxes;
    assert_eq!((found.len(), &found[1]), (2, &boxes[1]));
    assert_eq!((&found[0].id, &found[0].created, &found[0].freetext), (&boxes[0].id, &boxes[0].created, &freetext));
    assert_ne!(found[0].modified, boxes[0].modified);
}

/// Tests 3 and 4: one deviation at a time keeps the box another app's, and writing its page leaves it as it is.
#[test]
fn every_deviation_from_the_apps_own_form_keeps_the_text_box_foreign() {
    let base = Document::load_mem(&saved(vec![app(styled())])).unwrap();
    let (page, id, appearance) = first(&base);
    let annotation = base.get_dictionary(id).unwrap().clone();
    let try_with = |label: &str, change: &dyn Fn(&mut Document)| {
        let mut document = base.clone(); change(&mut document);
        let mut document = Document::load_mem(&bytes(&mut document)).unwrap();
        assert!(!read_owned(&document).unwrap().app.contains_key(&id), "{label}: must be another app's");
        let object = |document: &Document, id: ObjectId| document.get_object(id).map(|object| format!("{object:?}")).ok();
        let before = (object(&document, id), object(&document, appearance));
        let mut plan: Vec<PageSpec> = EditSession::new(bytes(&mut document), 6).plan.clone();
        assert!(plan[0].text_boxes.is_empty(), "{label}");
        plan[0].text_boxes.push(app(plain("Beside it")));
        write(&mut document, &plan).unwrap();
        assert!(entries(&document, page).contains(&Object::Reference(id)), "{label}: stays listed");
        assert_eq!((object(&document, id), object(&document, appearance)), before, "{label}: unchanged");
    };
    let set = |label: &str, key: &[u8], value: Object| try_with(label, &|document| document.get_dictionary_mut(id).unwrap().set(key.to_vec(), value.clone()));
    for (key, value) in annotation.iter() {
        let name = String::from_utf8_lossy(key).into_owned();
        try_with(&format!("without /{name}"), &|document| { document.get_dictionary_mut(id).unwrap().remove(key); });
        set(&format!("/{name} of another type"), key, if matches!(value, Object::Integer(_) | Object::Real(_)) { string("4") } else { 4.into() });
        if !matches!(value, Object::Reference(_)) { try_with(&format!("/{name} by reference"), &|document| { let value = document.add_object(value.clone()); document.get_dictionary_mut(id).unwrap().set(key.to_vec(), value); }); }
    }
    let rect = annotation.get(b"Rect").unwrap().as_array().unwrap().clone();
    for index in 0..4 { let mut rect = rect.clone(); rect[index] = Object::Real(number(&rect[index]).unwrap() + if index < 2 { -0.01 } else { 0.01 }); set(&format!("/Rect {index} resized"), b"Rect", rect.into()); }
    for key in ["T", "RC", "DS", "IT", "CL", "BE", "RD", "Border", "Popup", "IRT", "OC", "BM", "ca", "AAPL:Hash", "Path"] { set(&format!("with /{key}"), key.as_bytes(), 1.into()); }
    let mut contents = annotation.get(b"Contents").unwrap().as_str().unwrap().to_vec(); contents.push(b'.');
    for (label, key, value) in [
        ("other text", "Contents", Object::String(contents, StringFormat::Literal)), ("UTF-16 text", "Contents", encode_text(&styled().text)), ("/DA spaced otherwise", "DA", string("0.1 0.2 0.3 rg  /TiBo 9.5 Tf")),
        ("another /Q", "Q", 1.into()), ("another turn", "Rotate", 180.into()), ("a turn of 45", "Rotate", 45.into()), ("/F read-only", "F", 68.into()), ("/F locked", "F", 132.into()), ("/F 4.5", "F", Object::Real(4.5)),
        ("another subject", "Subj", string("Typewriter")), ("another fill", "C", vec![1.0f32.into(), 1.0f32.into(), 0.5f32.into()].into()), ("/P page 2", "P", base.get_pages()[&2].into()), ("/NM not a UUID", "NM", string("box-1")),
        ("a border", "BS", dictionary! { "Type" => "Border", "W" => 1, "S" => "S" }.into()), ("/AP with /D", "AP", dictionary! { "N" => appearance, "D" => appearance }.into()),
    ] { set(label, key.as_bytes(), value); }
    type Change = fn(&mut lopdf::Stream);
    let streams: [(&str, Change); 5] = [
        ("one content byte off", |stream| { let mut content = stream.content.clone(); let last = content.len() - 3; content[last] ^= 1; stream.set_content(content); }),
        ("/Filter", |stream| { stream.dict.set("Filter", Vec::<Object>::new()); }),
        ("/Matrix", |stream| stream.dict.set("Matrix", vec![2.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()])),
        ("another appearance key", |stream| stream.dict.set("FormType", 1)),
        ("other /Resources", |stream| stream.dict.set("Resources", dictionary! {})),
    ];
    for (label, change) in streams { try_with(label, &|document| change(document.get_object_mut(appearance).unwrap().as_stream_mut().unwrap())); }
    try_with("a copied /NM", &|document| { let name = annotation.get(b"NM").unwrap().clone(); list(document, page, dictionary! { "Type" => "Annot", "Subtype" => "Stamp", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "NM" => name }); });
}

/// R2: another program that only moves the box leaves the appearance (or its `/Matrix`, for a turned box) at the old
/// place, so the box is no longer the app's.
#[test]
fn a_text_box_another_program_moved_is_foreign() {
    for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
        let mut freetext = plain("Text"); freetext.rotation = rotation;
        let mut document = Document::load_mem(&saved(vec![app(freetext)])).unwrap();
        let (_, id, _) = first(&document);
        assert_eq!(read_owned(&document).unwrap().text_boxes[0].len(), 1);
        document.get_dictionary_mut(id).unwrap().set("Rect", vec![50.5f32.into(), 300.5f32.into(), 250.5f32.into(), 400.5f32.into()]);
        assert_eq!(read_owned(&document).unwrap().foreign, 1, "{rotation:?}");
    }
}

/// Test 5: a reply, a shared appearance or a double listing blocks the delete; the list says so for the reply.
#[test]
fn a_reply_a_shared_appearance_or_a_double_listing_blocks_the_delete() {
    let text_box = app(plain("Text"));
    let base = Document::load_mem(&saved(vec![text_box.clone()])).unwrap();
    let (page, id, appearance) = first(&base);
    let annotation = |key: &str, value: Object| { let mut dict = dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()] }; dict.set(key, value); dict };
    type Change<'a> = Box<dyn Fn(&mut Document) + 'a>;
    let changes: Vec<(&str, bool, Change)> = vec![
        ("a reply", true, Box::new(|document| { list(document, page, annotation("IRT", id.into())); })),
        ("the catalog", true, Box::new(|document| document.catalog_mut().unwrap().set("Extra", id))),
        ("a shared appearance", false, Box::new(|document| { list(document, page, annotation("AP", dictionary! { "N" => appearance }.into())); })),
        ("a double listing", false, Box::new(|document| { let mut all = entries(document, page); all.push(id.into()); document.get_dictionary_mut(page).unwrap().set("Annots", all); })),
    ];
    for (label, held, change) in changes {
        let mut document = base.clone(); change(&mut document);
        let session = EditSession::new(bytes(&mut document), 6);
        assert!(session.plan[0].text_boxes.is_empty(), "{label}");
        let shown = session.view_only_annotations().unwrap().pages.iter().flatten().filter_map(|entry| entry.text_box.clone()).find(|access| access.base.object.is_some_and(|object| object.object_id() == id)).unwrap();
        assert_eq!(shown.base.held, held, "{label}");
        let view = crate::annotation_shape_survey::page_text_box_views([Some(&shown)], None, |rects| Ok(vec![None; rects.len()])).remove(0).unwrap();
        assert_eq!(view.held, held.then_some(crate::annotation_shape_survey::TEXT_BOX_HELD), "{label}: the list says why");
        assert!(session.proposed_text_box_delete(&text_box.id).unwrap_err().contains("no longer exists"), "{label}");
    }
}

/// Tests 6 and 7: a delete is one step, other apps' entries keep their order, and Undo gives back the same box in the
/// same place before and after Save a Copy.
#[test]
fn deleting_keeps_other_entries_in_order_and_undo_gives_the_text_box_back() {
    let boxes = vec![app(plain("One")), app(styled()), app(plain("Three"))];
    let mut document = Document::load_mem(&saved(boxes.clone())).unwrap();
    let page = document.get_pages()[&1]; let own = entries(&document, page);
    let mut other = |name: &str| document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Stamp", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "NM" => string(name) });
    let (a, b) = (other("a"), other("b"));
    document.get_dictionary_mut(page).unwrap().set("Annots", vec![a.into(), own[0].clone(), own[1].clone(), b.into(), own[2].clone()]);
    let source = bytes(&mut document);
    let names = |bytes: &[u8]| { let document = Document::load_mem(bytes).unwrap(); entries(&document, document.get_pages()[&1]).iter().map(|entry| String::from_utf8(document.get_dictionary(entry.as_reference().unwrap()).unwrap().get(b"NM").unwrap().as_str().unwrap().to_vec()).unwrap()).collect::<Vec<_>>() };
    for save in [false, true] {
        let mut session = EditSession::new(source.clone(), 6);
        delete(&mut session, &boxes[1].id);
        assert_eq!(names(&session.export(None).unwrap()), ["a", &boxes[0].id, "b", &boxes[2].id]);
        if save { session.mark_saved(); }
        session.apply(PageEdit::Undo).unwrap();
        assert_eq!((session.plan[0].text_boxes.clone(), session.dirty()), (boxes.clone(), save));
        assert_eq!(names(&session.export(None).unwrap()), ["a", &boxes[0].id, &boxes[1].id, "b", &boxes[2].id]);
        session.apply(PageEdit::Redo).unwrap();
        assert!(!holds(&session.export(None).unwrap(), &boxes[1].id));
    }
}

/// Test 9: a document the app does not comment on refuses the delete before anything else.
#[test]
fn refused_documents_refuse_the_delete_of_a_saved_text_box() {
    let text_box = app(plain("Text"));
    let base = Document::load_mem(&saved(vec![text_box.clone()])).unwrap();
    for key in ["AcroForm", "StructTreeRoot", "PageLabels", "Threads", "Perms"] {
        let mut document = base.clone(); document.catalog_mut().unwrap().set(key, dictionary! { "Fields" => vec![Object::Null] });
        let mut session = EditSession::new(bytes(&mut document), 6);
        assert!(session.plan[0].text_boxes.is_empty(), "{key}");
        session.plan[0].text_boxes.push(text_box.clone()); let (plan, revision) = (session.plan.clone(), session.revision);
        let error = session.proposed_text_box_delete(&text_box.id).unwrap_err();
        assert!(error.contains("cannot be commented on") || error.contains("not supported"), "{key}: {error}");
        assert_eq!((&session.plan, session.revision), (&plan, revision), "{key}");
    }
}

/// Forms F0: on a file with an empty form shell a saved text box and a saved shape are deleted, given back by Undo and
/// gone from the next copy, and the form is saved as it was.
#[test]
fn a_saved_text_box_and_shape_are_deleted_on_an_empty_form_shell() {
    let shell = dictionary! { "Fields" => Vec::<Object>::new(), "DA" => string("/Helv 0 Tf 0 g"), "NeedAppearances" => true };
    let mut document = Document::load_mem(&sample()).unwrap();
    document.catalog_mut().unwrap().set("AcroForm", shell.clone());
    let form = |bytes: &[u8]| Document::load_mem(bytes).unwrap().catalog().unwrap().get(b"AcroForm").unwrap().clone();
    let (text_box, shape) = (app(styled()), AppShape { id: new_id().unwrap(), shape: crate::annotation_shapes::tests::square(), created: CREATED.into(), modified: CREATED.into() });
    let mut session = EditSession::new(bytes(&mut document), 6);
    let mut next = session.plan.clone(); next[0].text_boxes = vec![text_box.clone()]; next[0].shapes = vec![shape.clone()]; session.commit_comments(next);
    let mut session = EditSession::new(session.export(None).unwrap(), 6);
    assert_eq!((session.plan[0].text_boxes.len(), session.plan[0].shapes.len(), session.dirty()), (1, 1, false));
    let opened = session.plan.clone();
    delete(&mut session, &text_box.id);
    let next = session.proposed_shape_delete(&shape.id).unwrap(); session.commit_comments(next);
    let saved = session.export(None).unwrap();
    assert!(!holds(&saved, &text_box.id) && !holds(&saved, &shape.id));
    assert_eq!(form(&saved), Object::Dictionary(shell.clone()));
    let reopened = EditSession::new(saved, 6);
    assert_eq!((reopened.comments_reason(), reopened.plan[0].text_boxes.len(), reopened.plan[0].shapes.len()), (None, 0, 0));
    for _ in 0..2 { session.apply(PageEdit::Undo).unwrap(); }
    assert_eq!((session.plan.clone(), session.dirty()), (opened, false));
    let back = session.export(None).unwrap();
    assert!(holds(&back, &text_box.id) && holds(&back, &shape.id));
    assert_eq!(form(&back), Object::Dictionary(shell));
}

/// Test 10: text boxes share the 1,000 objects and the 1 MiB of text, counted before any text is laid out.
#[test]
fn text_boxes_count_toward_the_shared_limits_before_any_text_is_laid_out() {
    let copies = |document: &mut Document, count: usize| {
        let (page, id, _) = first(document); let annotation = document.get_dictionary(id).unwrap().clone();
        let added: Vec<Object> = (0..count).map(|_| { let mut copy = annotation.clone(); copy.set("NM", string(&new_id().unwrap())); document.add_object(copy).into() }).collect();
        let all = entries(document, page).into_iter().chain(added).collect::<Vec<_>>(); document.get_dictionary_mut(page).unwrap().set("Annots", all);
    };
    let mut document = Document::load_mem(&saved(vec![app(plain("a"))])).unwrap();
    copies(&mut document, MAX_NOTES - 1); assert!(read_owned(&document).is_ok(), "1,000");
    copies(&mut document, 1); assert_eq!(read_owned(&document).err().unwrap(), OWNED_LIMIT);
    let line = format!("{}\n", "a".repeat(63)); let full = line.repeat(64);
    assert_eq!(full.len(), 4096);
    let mut document = Document::load_mem(&saved(vec![app(plain(&full))])).unwrap();
    assert_eq!(read_owned(&document).unwrap().text_boxes[0].len(), 1);
    copies(&mut document, MAX_TOTAL_BYTES / 4096 - 1); assert!(read_owned(&document).is_ok(), "exactly 1 MiB");
    copies(&mut document, 1); assert_eq!(read_owned(&document).err().unwrap(), OWNED_LIMIT);
}
