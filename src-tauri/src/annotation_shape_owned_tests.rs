//! The app's own saved shapes after the file is reopened (SM7 ruling `sm7-ruling-delete-after-reopen`, required tests 1
//! to 7, 9 and 10). Included from `comments.rs` tests; recovery (8) is in `recovery_absence_tests.rs`.
use super::*;
use crate::annotation_drawing_owned::number;
use crate::annotation_shapes::{fitted_rect, LineEnding, Shape, ShapeKind, MAX_SHAPE_VERTICES};
use crate::editor::{EditSession, PageEdit, PageSpec};
use lopdf::{dictionary, Document, Object, ObjectId, StringFormat};

const CREATED: &str = "D:20261225120000Z";
fn sample() -> Vec<u8> { std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }
fn app(shape: Shape) -> AppShape { AppShape { id: new_id().unwrap(), shape, created: CREATED.into(), modified: CREATED.into() } }
/// One shape of `kind`; `styled` adds fill, opacity, a dash, `/RD` and line endings, as far as the kind takes them.
fn shape(kind: ShapeKind, styled: bool) -> Shape {
    let mut shape = crate::annotation_shapes::tests::square(); shape.kind = kind;
    let open = matches!(kind, ShapeKind::Line | ShapeKind::PolyLine);
    shape.points = match kind { ShapeKind::Line => vec![(100.0, 100.5), (200.0, 160.0)], ShapeKind::Polygon | ShapeKind::PolyLine => vec![(100.0, 100.0), (200.0, 110.0), (150.1, 180.0)], _ => Vec::new() };
    if styled {
        shape.opacity = 0.4; shape.dash = Some(vec![3.0, 1.5]); shape.width = 1.5;
        if open { shape.endings = [LineEnding::ClosedArrow, LineEnding::Circle]; }
        if kind != ShapeKind::Line { shape.interior = vec![0.5, 0.25, 0.75]; }
        if matches!(kind, ShapeKind::Square | ShapeKind::Circle) { shape.inset = [1.0, 2.0, 3.0, 4.0]; }
    }
    shape.rect = fitted_rect(&shape).unwrap();
    shape
}
const KINDS: [ShapeKind; 5] = [ShapeKind::Square, ShapeKind::Circle, ShapeKind::Line, ShapeKind::Polygon, ShapeKind::PolyLine];
/// The sample saved through the app with `shapes` on page 0.
fn saved(shapes: Vec<AppShape>) -> Vec<u8> {
    let mut session = EditSession::new(sample(), 6);
    let mut next = session.plan.clone(); next[0].shapes = shapes; session.commit_comments(next);
    session.export(None).unwrap()
}
fn reload(document: &mut Document) -> Document { Document::load_mem(&bytes(document)).unwrap() }
fn bytes(document: &mut Document) -> Vec<u8> { let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes }
/// Page 0, and the first entry of its `/Annots` with its appearance.
fn first(document: &Document) -> (ObjectId, ObjectId, ObjectId) {
    let page = document.get_pages()[&1];
    let id = entries(document, page)[0].as_reference().unwrap();
    (page, id, document.get_dictionary(id).unwrap().get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap())
}
fn entries(document: &Document, page: ObjectId) -> Vec<Object> { page_annots(document, page).unwrap().map(|(_, entries)| entries.to_vec()).unwrap_or_default() }
fn list(document: &mut Document, page: ObjectId, annotation: Dictionary) -> ObjectId {
    let id = document.add_object(annotation);
    let mut all = entries(document, page); all.push(Object::Reference(id));
    document.get_dictionary_mut(page).unwrap().set("Annots", all);
    id
}
fn string(text: &str) -> Object { Object::String(text.as_bytes().to_vec(), StringFormat::Literal) }
fn holds(bytes: &[u8], text: &str) -> bool { bytes.windows(text.len()).any(|window| window == text.as_bytes()) }
fn forms(document: &Document) -> usize { document.objects.values().filter(|object| object.as_stream().is_ok_and(|stream| stream.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|name| name == b"Form"))).count() }
fn delete(session: &mut EditSession, id: &str) { let next = session.proposed_shape_delete(id).unwrap(); session.commit_comments(next); }

/// Tests 1 and 2: each kind, plain and styled, is the app's after a reopen, does not make the file dirty, and once
/// deleted neither its objects nor its UUID are in the saved bytes. It is the only shape, so the delete is the page's
/// only change.
#[test]
fn a_saved_shape_of_each_kind_is_owned_and_leaves_nothing_when_deleted() {
    let clean = forms(&Document::load_mem(&saved(Vec::new())).unwrap());
    for kind in KINDS { for styled in [false, true] {
        let label = format!("{kind:?}, styled {styled}");
        let shape = app(shape(kind, styled));
        let source = saved(vec![shape.clone()]);
        let mut session = EditSession::new(source.clone(), 6);
        assert_eq!(session.plan[0].shapes, vec![shape.clone()], "{label}");
        assert!(!session.dirty() && session.note_source(&session.plan).unwrap().is_none() && !session.removes_saved_annotation(), "{label}: opening is not a change");
        let owned = read_owned(&Document::load_mem(&source).unwrap()).unwrap();
        assert_eq!((owned.foreign, owned.app.len(), owned.held.len()), (0, 1, 0), "{label}");
        assert!(session.view_only_annotations().unwrap().pages.iter().all(Vec::is_empty), "{label}: not listed as another app's");
        // Save without a change keeps it to the bit.
        assert_eq!(EditSession::new(session.export(None).unwrap(), 6).plan[0].shapes, vec![shape.clone()], "{label}");
        delete(&mut session, &shape.id);
        assert!(session.dirty() && session.removes_saved_annotation(), "{label}");
        let output = session.export(None).unwrap();
        assert!(holds(&source, &shape.id) && !holds(&output, &shape.id), "{label}: the UUID is gone from the file");
        let document = Document::load_mem(&output).unwrap();
        assert!(entries(&document, document.get_pages()[&1]).is_empty() && forms(&document) == clean, "{label}: no annotation or appearance is left");
    } }
}

/// R6: a saved shape moved or restyled is written again in its own slot with its ID and creation date, and is owned
/// after the next reopen too. The kept one beside it does not change.
#[test]
fn a_changed_saved_shape_keeps_its_place_its_id_and_its_creation_date() {
    for kind in KINDS {
        let (target, kept) = (app(shape(kind, true)), app(shape(ShapeKind::Square, false)));
        let mut session = EditSession::new(saved(vec![target.clone(), kept.clone()]), 6);
        let mut wide = target.shape.clone(); wide.width = 9.0; wide.stroke = vec![0.0, 1.0, 0.0]; wide.rect = fitted_rect(&wide).unwrap();
        let next = session.proposed_shape_update(&target.id, wide.clone()).unwrap(); session.commit_comments(next);
        assert!(session.removes_saved_annotation());
        let reopened = EditSession::new(session.export(None).unwrap(), 6);
        let shapes = &reopened.plan[0].shapes;
        assert_eq!((shapes.len(), &shapes[1]), (2, &kept), "{kind:?}");
        assert_eq!((&shapes[0].id, &shapes[0].created, &shapes[0].shape), (&target.id, &target.created, &wide), "{kind:?}");
        assert_ne!(shapes[0].modified, target.modified, "{kind:?}");
        assert!(reopened.view_only_annotations().unwrap().pages.iter().all(Vec::is_empty), "{kind:?}");
    }
}

/// A shape that is not in the app's own form stays another app's, and writing its page leaves it as it is.
fn foreign(label: &str, document: &mut Document, page: ObjectId, id: ObjectId, appearance: ObjectId) {
    let mut document = reload(document);
    let owned = read_owned(&document).unwrap_or_else(|error| panic!("{label}: {error}"));
    assert!(!owned.app.contains_key(&id), "{label}: must be another app's");
    let object = |document: &Document, id: ObjectId| document.get_object(id).map(|object| format!("{object:?}")).ok();
    let before = (object(&document, id), object(&document, appearance));
    let mut plan: Vec<PageSpec> = EditSession::new(bytes(&mut document), 6).plan.clone();
    assert!(plan.iter().flat_map(|spec| &spec.shapes).all(|shape| Some(shape.id.as_bytes()) != document.get_dictionary(id).ok().and_then(|dict| dict.get(b"NM").ok()?.as_str().ok())), "{label}");
    plan[0].shapes.push(app(shape(ShapeKind::Circle, false)));
    write(&mut document, &plan).unwrap();
    assert!(entries(&document, page).contains(&Object::Reference(id)), "{label}: stays listed");
    assert_eq!((object(&document, id), object(&document, appearance)), before, "{label}: unchanged");
}

/// Test 3: one deviation at a time, for every key each kind writes and for keys the app never writes.
#[test]
fn every_deviation_from_the_apps_own_form_keeps_the_shape_foreign() {
    for kind in KINDS {
        let base = Document::load_mem(&saved(vec![app(shape(kind, true))])).unwrap();
        let (page, id, appearance) = first(&base);
        assert_eq!(read_owned(&base).unwrap().app.len(), 1, "{kind:?}");
        let annotation = base.get_dictionary(id).unwrap().clone();
        let try_with = |label: String, change: &dyn Fn(&mut Document)| { let mut document = base.clone(); change(&mut document); foreign(&format!("{kind:?}, {label}"), &mut document, page, id, appearance); };
        let set = |label: String, key: &[u8], value: Object| try_with(label, &|document| document.get_dictionary_mut(id).unwrap().set(key.to_vec(), value.clone()));
        for (key, value) in annotation.iter() {
            let name = String::from_utf8_lossy(key).into_owned();
            try_with(format!("without /{name}"), &|document| { document.get_dictionary_mut(id).unwrap().remove(key); });
            set(format!("/{name} of another type"), key, if matches!(value, Object::Integer(_) | Object::Real(_)) { string("4") } else { 4.into() });
            if !matches!(value, Object::Reference(_)) { try_with(format!("/{name} by reference"), &|document| { let value = document.add_object(value.clone()); document.get_dictionary_mut(id).unwrap().set(key.to_vec(), value); }); }
            // One ulp in each number, one more element, and one element by reference.
            if let Object::Array(values) = value {
                let mut longer = values.clone(); longer.push(values[0].clone()); set(format!("/{name} longer"), key, Object::Array(longer));
                let mut shorter = values.clone(); shorter.pop(); set(format!("/{name} shorter"), key, Object::Array(shorter));
                try_with(format!("/{name} with an entry by reference"), &|document| { let mut values = values.clone(); let entry = document.add_object(values[0].clone()); values[0] = entry.into(); document.get_dictionary_mut(id).unwrap().set(key.to_vec(), values); });
                if name == "Rect" { for index in 0..4 { let mut values = values.clone(); values[index] = Object::Real(f32::from_bits(number(&values[index]).unwrap().to_bits() + 1)); set(format!("/Rect {index} one ulp off"), key, Object::Array(values)); } }
            }
        }
        for key in ["T", "Contents", "Popup", "IRT", "RT", "IT", "OC", "BM", "ca", "AS", "Border", "StructParent", "Path", "RC", "Measure", "Rotate"] { set(format!("with /{key}"), key.as_bytes(), 1.into()); }
        for key in ["IC", "RD", "LE", "L", "Vertices"].iter().filter(|key| !annotation.has(key.as_bytes())) { set(format!("with /{key}"), key.as_bytes(), vec![Object::Real(0.0); 4].into()); }
        for (label, key, value) in [
            ("/F 0", "F", 0.into()), ("/F 4.5", "F", Object::Real(4.5)), ("/F hidden", "F", 6.into()), ("/F read-only", "F", 68.into()), ("/F locked", "F", 132.into()),
            ("/Subj Box", "Subj", string("Box")), ("/M not a date", "M", string("today")), ("/P page 2", "P", base.get_pages()[&2].into()),
            ("/NM in upper case", "NM", string(&String::from_utf8_lossy(annotation.get(b"NM").unwrap().as_str().unwrap()).to_uppercase())),
            ("/AP with /D", "AP", dictionary! { "N" => appearance, "D" => appearance }.into()),
        ] { set(label.into(), key.as_bytes(), value); }
        let border = |label: &str, key: &'static str, value: Object| try_with(label.into(), &|document| document.get_dictionary_mut(id).unwrap().get_mut(b"BS").unwrap().as_dict_mut().unwrap().set(key, value.clone()));
        border("/BS /S /S beside a dash", "S", "S".into()); border("/BS with another key", "X", 1.into()); border("/BS /W a string", "W", string("1.5")); border("/BS /W another width", "W", Object::Real(1.75));
        type Change = fn(&mut lopdf::Stream);
        let streams: [(&str, Change); 7] = [
            ("one content byte off", |stream| { let mut content = stream.content.clone(); content[2] ^= 1; stream.set_content(content); }),
            ("one content byte more", |stream| { let mut content = stream.content.clone(); content.push(b'\n'); stream.set_content(content); }),
            ("/Filter", |stream| { stream.compress().unwrap(); stream.dict.set("Filter", "FlateDecode"); }),
            ("/BBox", |stream| stream.dict.set("BBox", vec![0.into(), 0.into(), 1.into(), 1.into()])),
            ("/Matrix", |stream| stream.dict.set("Matrix", vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()])),
            ("another appearance key", |stream| stream.dict.set("FormType", 1)),
            ("no /Resources", |stream| { stream.dict.remove(b"Resources"); }),
        ];
        for (label, change) in streams { try_with(label.into(), &|document| change(document.get_object_mut(appearance).unwrap().as_stream_mut().unwrap())); }
    }
}

/// Test 4: a UUID or our subject on another app's shape, and a copied `/NM`, never make a shape the app's. A copy that
/// is exact in every byte is the app's (R1); deleting it changes nothing else.
#[test]
fn forgeries_stay_foreign_unless_they_are_exact() {
    let base = Document::load_mem(&saved(vec![app(shape(ShapeKind::Square, false))])).unwrap();
    let (page, id, appearance) = first(&base);
    let rect = || Object::from(vec![0.into(), 0.into(), 9.into(), 9.into()]);
    for (label, square) in [
        ("a UUID with another look", dictionary! { "Type" => "Annot", "Subtype" => "Square", "Rect" => rect(), "NM" => string(&new_id().unwrap()), "C" => vec![1.into(), 0.into(), 0.into()] }),
        ("our subject with another app's keys", dictionary! { "Type" => "Annot", "Subtype" => "Square", "Rect" => rect(), "NM" => string(&new_id().unwrap()), "Subj" => string("Rectangle"), "T" => string("Reviewer") }),
    ] {
        let mut document = base.clone(); let forged = list(&mut document, page, square);
        foreign(label, &mut document, page, forged, forged);
        assert_eq!(read_owned(&document).unwrap().app.len(), 1, "{label}: the app's own beside it is still owned");
    }
    let copy = |document: &mut Document, name: Object| {
        let mut annotation = document.get_dictionary(id).unwrap().clone(); let stream = document.get_object(appearance).unwrap().clone();
        let stream = document.add_object(stream); annotation.set("AP", dictionary! { "N" => stream }); annotation.set("NM", name);
        (list(document, page, annotation), stream)
    };
    let mut document = base.clone(); let name = base.get_dictionary(id).unwrap().get(b"NM").unwrap().clone();
    let (other, stream) = copy(&mut document, name);
    foreign("a copied /NM, the original", &mut document, page, id, appearance);
    foreign("a copied /NM, the copy", &mut document, page, other, stream);
    let mut document = base.clone(); let uuid = new_id().unwrap(); copy(&mut document, string(&uuid));
    let mut session = EditSession::new(bytes(&mut document), 6);
    assert_eq!(session.plan[0].shapes.len(), 2, "an exact copy counts as the app's");
    let kept = session.plan[0].shapes[0].clone();
    delete(&mut session, &uuid);
    assert_eq!(EditSession::new(session.export(None).unwrap(), 6).plan[0].shapes, vec![kept]);
}

/// Test 5: anything that shares or refers to the shape, its appearance or its `/Annots` array keeps it another app's,
/// and the list says why when something refers to the shape itself (R4). Nothing is stripped.
#[test]
fn a_reply_a_group_or_any_other_reference_blocks_the_delete() {
    let base = Document::load_mem(&saved(vec![app(shape(ShapeKind::Square, true))])).unwrap();
    let (page, id, appearance) = first(&base);
    let annotation = |subtype: &str, key: &str, value: Object| { let mut dict = dictionary! { "Type" => "Annot", "Subtype" => subtype, "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()] }; dict.set(key, value); dict };
    type Change<'a> = Box<dyn Fn(&mut Document) + 'a>;
    let changes: Vec<(&str, bool, Change)> = vec![
        ("a reply", true, Box::new(|document| { list(document, page, annotation("Text", "IRT", id.into())); })),
        ("a state", true, Box::new(|document| { let mut state = annotation("Text", "IRT", id.into()); state.set("State", string("Accepted")); state.set("StateModel", string("Review")); list(document, page, state); })),
        ("a group", true, Box::new(|document| { let mut member = annotation("Square", "IRT", id.into()); member.set("RT", "Group"); list(document, page, member); })),
        ("a popup", true, Box::new(|document| { list(document, page, annotation("Popup", "Parent", id.into())); })),
        ("a reply on another page", true, Box::new(|document| { let other = document.get_pages()[&2]; list(document, other, annotation("Text", "IRT", id.into())); })),
        ("an inline reply", true, Box::new(|document| { let reply = annotation("Text", "IRT", id.into()); let mut all = entries(document, page); all.push(reply.into()); document.get_dictionary_mut(page).unwrap().set("Annots", all); })),
        ("the catalog", true, Box::new(|document| document.catalog_mut().unwrap().set("Extra", id))),
        ("the trailer", true, Box::new(|document| document.trailer.set("Extra", id))),
        ("an outline", true, Box::new(|document| { let item = document.add_object(dictionary! { "Title" => string("x"), "SE" => id }); document.catalog_mut().unwrap().set("Outlines", dictionary! { "First" => item, "Last" => item, "Count" => 1 }); })),
        ("a page key", true, Box::new(|document| document.get_dictionary_mut(page).unwrap().set("Extra", id))),
        ("a shared appearance", false, Box::new(|document| { list(document, page, annotation("Square", "AP", dictionary! { "N" => appearance }.into())); })),
        ("an appearance used by a page", false, Box::new(|document| document.get_dictionary_mut(page).unwrap().set("Extra", appearance))),
        ("a double listing", false, Box::new(|document| { let mut all = entries(document, page); all.push(id.into()); document.get_dictionary_mut(page).unwrap().set("Annots", all); })),
        ("a listing on another page", false, Box::new(|document| { let other = document.get_pages()[&2]; document.get_dictionary_mut(other).unwrap().set("Annots", vec![Object::Reference(id)]); })),
        ("a shared /Annots", false, Box::new(|document| { let array = Object::Array(entries(document, page)); let array = document.add_object(array); for page in [page, document.get_pages()[&2]] { document.get_dictionary_mut(page).unwrap().set("Annots", array); } })),
        ("a referred to /Annots", false, Box::new(|document| { let array = Object::Array(entries(document, page)); let array = document.add_object(array); document.get_dictionary_mut(page).unwrap().set("Annots", array); document.catalog_mut().unwrap().set("Extra", array); })),
    ];
    for (label, held, change) in changes {
        let mut document = base.clone(); change(&mut document);
        let mut document = reload(&mut document);
        let owned = read_owned(&document).unwrap();
        assert!(owned.shapes.iter().all(Vec::is_empty) && !owned.app.contains_key(&id), "{label}");
        assert_eq!(owned.held.contains(&id), held, "{label}: says why");
        let source = bytes(&mut document);
        let session = EditSession::new(source, 6);
        let shown = session.view_only_annotations().unwrap().pages.iter().flatten().filter_map(|entry| entry.shape.as_ref()).filter(|shape| shape.held).count();
        assert_eq!(shown, usize::from(held), "{label}");
        let uuid = String::from_utf8(base.get_dictionary(id).unwrap().get(b"NM").unwrap().as_str().unwrap().to_vec()).unwrap();
        assert!(session.proposed_shape_delete(&uuid).unwrap_err().contains("no longer exists"), "{label}");
    }
    // An own, unshared, indirect /Annots array is fine.
    let mut document = base.clone(); let array = Object::Array(entries(&document, page)); let array = document.add_object(array);
    document.get_dictionary_mut(page).unwrap().set("Annots", array);
    assert_eq!(read_owned(&reload(&mut document)).unwrap().shapes[0].len(), 1);
}

/// Test 6: other apps' entries before, between and after keep their order and content when a saved shape is deleted.
#[test]
fn foreign_entries_keep_their_order_and_content_around_a_deleted_shape() {
    let shapes = vec![app(shape(ShapeKind::Square, false)), app(shape(ShapeKind::Line, true)), app(shape(ShapeKind::Circle, true))];
    let mut document = Document::load_mem(&saved(shapes.clone())).unwrap();
    let page = document.get_pages()[&1]; let own = entries(&document, page);
    let mut other = |name: &str| document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Stamp", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "NM" => string(name) });
    let (a, b, c) = (other("a"), other("b"), other("c"));
    let inline = Object::Dictionary(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()] });
    document.get_dictionary_mut(page).unwrap().set("Annots", vec![a.into(), own[0].clone(), b.into(), own[1].clone(), inline, own[2].clone(), c.into()]);
    let mut session = EditSession::new(bytes(&mut document), 6);
    assert_eq!(session.plan[0].shapes, shapes);
    delete(&mut session, &shapes[1].id);
    let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
    let names: Vec<String> = entries(&output, output.get_pages()[&1]).iter().map(|entry| {
        let dict = match entry { Object::Reference(id) => output.get_dictionary(*id).unwrap(), entry => entry.as_dict().unwrap() };
        dict.get(b"NM").map_or("inline".into(), |name| String::from_utf8(name.as_str().unwrap().to_vec()).unwrap())
    }).collect();
    assert_eq!(names, ["a", &shapes[0].id, "b", "inline", &shapes[2].id, "c"]);
}

/// Test 7: a delete is one step; Undo gives back the same shape in the same place, before and after Save a Copy.
#[test]
fn undo_gives_a_deleted_saved_shape_back_before_and_after_saving_a_copy() {
    let shapes = vec![app(shape(ShapeKind::Polygon, true)), app(shape(ShapeKind::Square, false)), app(shape(ShapeKind::PolyLine, true))];
    let source = saved(shapes.clone());
    for save in [false, true] {
        let mut session = EditSession::new(source.clone(), 6);
        delete(&mut session, &shapes[1].id);
        if save { session.export(None).unwrap(); session.mark_saved(); assert!(!session.dirty()); }
        session.apply(PageEdit::Undo).unwrap();
        assert_eq!((session.plan[0].shapes.clone(), session.dirty()), (shapes.clone(), save), "save {save}");
        assert_eq!(EditSession::new(session.export(None).unwrap(), 6).plan[0].shapes, shapes, "save {save}");
        assert!(session.apply(PageEdit::Undo).is_err() || session.plan[0].shapes == shapes, "one step");
        session.apply(PageEdit::Redo).unwrap();
        assert_eq!(session.plan[0].shapes, vec![shapes[0].clone(), shapes[2].clone()], "save {save}");
        assert!(!holds(&session.export(None).unwrap(), &shapes[1].id), "save {save}");
    }
}

/// Test 9: a document the app does not comment on refuses the delete before anything else, and nothing changes.
#[test]
fn refused_documents_refuse_the_delete_of_a_saved_shape() {
    let shape = app(shape(ShapeKind::Square, false));
    let base = Document::load_mem(&saved(vec![shape.clone()])).unwrap();
    for key in ["AcroForm", "StructTreeRoot", "PageLabels", "Threads", "Perms"] {
        let mut document = base.clone(); document.catalog_mut().unwrap().set(key, dictionary! { "Fields" => vec![Object::Null] });
        let mut session = EditSession::new(bytes(&mut document), 6);
        assert!(session.plan[0].shapes.is_empty(), "{key}");
        // Even a plan that names the shape is refused with the document's reason.
        session.plan[0].shapes.push(shape.clone()); let (plan, revision) = (session.plan.clone(), session.revision);
        let error = session.proposed_shape_delete(&shape.id).unwrap_err();
        assert!(error.contains("cannot be commented on") || error.contains("not supported"), "{key}: {error}");
        assert!(session.proposed_shape_update(&shape.id, shape.shape.clone()).is_err(), "{key}");
        assert_eq!((&session.plan, session.revision), (&plan, revision), "{key}");
    }
}

/// Test 10: shapes and drawings share 1,000 objects and 2,097,152 points, counted before any appearance is built; at
/// each limit the document opens, one over it commenting is refused. A shape takes 4,096 vertices.
#[test]
fn shapes_count_toward_the_shared_limits_before_any_appearance_is_built() {
    let copies = |document: &mut Document, id: ObjectId, count: usize| {
        let page = document.get_pages()[&1]; let annotation = document.get_dictionary(id).unwrap().clone();
        let added: Vec<Object> = (0..count).map(|_| { let mut copy = annotation.clone(); copy.set("NM", string(&new_id().unwrap())); document.add_object(copy).into() }).collect();
        let all = entries(document, page).into_iter().chain(added).collect::<Vec<_>>(); document.get_dictionary_mut(page).unwrap().set("Annots", all);
    };
    let mut session = EditSession::new(sample(), 6); let mut next = session.plan.clone();
    next[0].shapes = vec![app(shape(ShapeKind::Square, false))]; next[0].drawings = vec![super::drawing_tests::drawing(1, 1)]; session.commit_comments(next);
    let mut document = Document::load_mem(&session.export(None).unwrap()).unwrap();
    let id = entries(&document, document.get_pages()[&1]).iter().filter_map(|entry| entry.as_reference().ok()).find(|id| document.get_dictionary(*id).unwrap().get(b"Subtype").unwrap().as_name().unwrap() == b"Square").unwrap();
    copies(&mut document, id, MAX_NOTES - 2); assert!(read_owned(&document).is_ok(), "1,000 with the drawing");
    copies(&mut document, id, 1); assert_eq!(read_owned(&document).err().unwrap(), OWNED_LIMIT);
    let mut polygon = shape(ShapeKind::Polygon, false);
    polygon.points = (0..MAX_SHAPE_VERTICES).map(|index| (100.0 + (index % 64) as f32, 100.0 + (index / 64) as f32)).collect(); polygon.rect = fitted_rect(&polygon).unwrap();
    let mut document = Document::load_mem(&saved(vec![app(polygon)])).unwrap();
    assert_eq!(read_owned(&document).unwrap().shapes[0].len(), 1, "4,096 vertices");
    let (_, id, _) = first(&document);
    copies(&mut document, id, MAX_INK_DOCUMENT_POINTS / MAX_SHAPE_VERTICES - 1); assert_eq!(read_owned(&document).unwrap().foreign, 512, "exactly 2,097,152 points pass; the shared appearance keeps them foreign");
    copies(&mut document, id, 1); assert_eq!(read_owned(&document).err().unwrap(), OWNED_LIMIT);
    // Another app's shapes with UUID names, as Acrobat writes them, are not counted.
    let mut document = Document::load_mem(&saved(vec![app(shape(ShapeKind::Square, false))])).unwrap(); let (_, id, _) = first(&document);
    document.get_dictionary_mut(id).unwrap().set("T", string("Reviewer")); copies(&mut document, id, MAX_NOTES + 1);
    assert_eq!(read_owned(&document).unwrap().foreign, MAX_NOTES + 2);
}
