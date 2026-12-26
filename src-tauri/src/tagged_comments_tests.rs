//! Comments on tagged PDFs (SM7 tagged-comments ruling, conditions 7 and 9 to 12; forms ruling, T-2 and T-3).
use super::*;
use crate::annotation_freetext_plan::tests::plain;
use crate::annotation_shapes::tests::square;
use crate::editor::PageSpec;

const NOBODY: &str = "00000000-0000-4000-8000-000000000001";
const AREA: CropBox = CropBox { left: 100.0, bottom: 200.0, right: 180.0, top: 220.0 };

fn retyped() -> TextBoxChange { TextBoxChange::Edit { style: FreeTextStyle::default(), text: Some("New".into()) } }
fn coloured(fill: bool) -> TextBoxChange { let red = Some(vec![1.0, 0.0, 0.0]); TextBoxChange::Edit { style: if fill { FreeTextStyle { fill: red, text_colour: None } } else { FreeTextStyle { fill: None, text_colour: red } }, text: None } }
fn commit(session: &mut EditSession, next: Result<Vec<PageSpec>, String>) { session.commit_comments(next.unwrap()); }
fn reopened(session: &EditSession) -> EditSession { EditSession::new(session.export(None).unwrap(), session.plan.len()) }
fn put(document: &mut Document, id: ObjectId, key: &str, value: impl Into<Object>) { match document.get_object_mut(id).unwrap() { Object::Stream(stream) => stream.dict.set(key, value.into()), Object::Dictionary(dict) => dict.set(key, value.into()), _ => unreachable!() } }

/// SM7 M1: a change to another app's text box may write its own keys and no other.
#[test]
fn a_text_box_change_frees_only_the_keys_it_writes() {
    const KEYS: [&str; 14] = ["M", "Rect", "CL", "C", "DA", "Contents", "RC", "AP", "AS", "BS", "Q", "T", "Rotate", "StructParent"];
    // The box has no callout line and no rich text, so `/CL` and `/RC` stay fixed.
    let cases: [(&str, TextBoxChange, &[&str]); 4] = [
        ("move", TextBoxChange::Move(5.0, -5.0), &["M", "Rect"]),
        ("fill", coloured(true), &["M", "C", "AP", "AS"]),
        ("text colour", coloured(false), &["M", "DA", "AP", "AS"]),
        ("text", retyped(), &["M", "Contents", "AP", "AS"]),
    ];
    let (bytes, parts) = tagged(ShapeKind::Square, |_, _| {});
    let source = load(&bytes);
    for (name, change, free) in cases {
        let mut session = EditSession::new(bytes.clone(), 2);
        let next = session.proposed_text_box_patch(1, parts.text_box, change).map(|(plan, _)| plan); commit(&mut session, next);
        let copy = load(&session.export(None).unwrap());
        for key in KEYS {
            let mut wrong = copy.clone();
            put(&mut wrong, parts.text_box, key, "Other");
            let expected = if free.contains(&key) { Ok(()) } else { Err(Fault::Changed("patched text box")) };
            assert_eq!(check(&source, &wrong, &planned(&session)).map(|_| ()), expected, "{name}: /{key}");
        }
    }
}

/// Condition 7 for text boxes: when tags depend on the look, new text and colours are refused in the list, in both
/// commands and when writing. A move is not.
#[test]
fn a_text_box_look_the_tags_depend_on_is_never_replaced() {
    type Case = (&'static str, fn(&mut Document, &Parts), &'static str);
    fn form(document: &mut Document, dict: Dictionary) -> ObjectId { let mut form = dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()] }; form.extend(&dict); document.add_object(Stream::new(form, Vec::new())) }
    let cases: [Case; 6] = [
        ("/N", |document, parts| put(document, parts.text_look, "StructParents", 9), TAGGED_TEXT_BOX),
        ("/D", |document, parts| { let tagged = form(document, dictionary! { "StructParent" => 9 }); let look = parts.text_look; put(document, parts.text_box, "AP", dictionary! { "N" => look, "D" => tagged }); }, TAGGED_TEXT_BOX),
        ("a nested form", |document, parts| { let inner = form(document, dictionary! { "StructParents" => 9 }); put(document, parts.text_look, "Resources", dictionary! { "XObject" => dictionary! { "X" => inner } }); }, TAGGED_TEXT_BOX),
        ("/Stm in the tree", |document, parts| { let look = parts.text_look; put(document, parts.figure, "K", dictionary! { "Type" => "MCR", "MCID" => 0, "Stm" => look }); }, TAGGED_TEXT_BOX),
        ("any other reference in the tree", |document, parts| { let look = parts.text_look; put(document, parts.parents, "Extra", look); }, TAGGED_TEXT_BOX),
        ("too many objects", |document, parts| { let many: Vec<Object> = (0..MAX_APPEARANCE_OBJECTS).map(|_| document.add_object(dictionary! {}).into()).collect(); put(document, parts.text_look, "Extra", many); }, UNCHECKED_TEXT_BOX),
    ];
    let (clean, clean_parts) = tagged(ShapeKind::Square, |_, _| {});
    let patches: Vec<Vec<PageSpec>> = [retyped(), coloured(true), coloured(false)].into_iter().map(|change| EditSession::new(clean.clone(), 2).proposed_text_box_patch(1, clean_parts.text_box, change).unwrap().0).collect();
    for (name, change, reason) in cases {
        let (source, parts) = tagged(ShapeKind::Square, change);
        assert_eq!(parts.text_box, clean_parts.text_box);
        let survey = crate::annotations::survey(&load(&source), &HashSet::new());
        let access = survey.pages[1][0].text_box.as_ref().unwrap();
        assert!(access.base.moving.allowed && !access.base.styling.allowed && !access.text_colour.allowed, "{name}: the list");
        assert!([access.base.styling, access.text_colour].iter().all(|access| access.reason.unwrap().text == reason), "{name}: the list");
        let mut session = EditSession::new(source.clone(), 2);
        let before = session.plan.clone();
        assert_eq!(session.other_text_box(1, parts.text_box), Err(reason.into()), "{name}: opening it to edit");
        for change in [retyped(), coloured(true), coloured(false)] { assert_eq!(session.proposed_text_box_patch(1, parts.text_box, change).map(|_| ()), Err(reason.into()), "{name}: the command"); }
        assert_eq!(session.plan, before);
        for forced in &patches { session.commit_comments(forced.clone()); assert_eq!(session.export(None), Err(reason.into()), "{name}: the writer"); }
        let mut session = EditSession::new(source, 2);
        move_text_box(&mut session, &parts);
        session.export(None).unwrap_or_else(|error| panic!("{name}: a move saves: {error}"));
    }
    assert!(!TAGGED_TEXT_BOX.contains(MARKER) && !UNCHECKED_TEXT_BOX.contains(MARKER));
}

/// Every command that changes annotations, on the first page or its shape and the second page's text box.
fn every_command(session: &EditSession, parts: &Parts, note: &str, drawing: &str) -> Vec<Result<Vec<PageSpec>, String>> {
    let ink = || crate::comments::drawing_tests::drawing(1, 3).ink;
    let mut results = vec![
        session.proposed_comment(Some((0, NOTE)), None, Some("x")), session.proposed_comment(None, Some(note), Some("x")), session.proposed_comment(None, Some(note), None),
        session.proposed_highlight(Some((0, AREA)), None, None, false), session.proposed_highlight(None, Some(note), Some("x"), false), session.proposed_highlight(None, Some(note), None, true),
        session.proposed_drawing(0, ink()), session.proposed_drawing_change(drawing, |ink| { let mut ink = ink.clone(); ink.width = 4.0; Ok(ink) }), session.proposed_drawing_delete(drawing),
        session.proposed_shape(0, square()), session.proposed_shape_update(NOBODY, square()), session.proposed_shape_delete(NOBODY),
        session.proposed_shape_patch(0, parts.shape, PatchChange::Move(1.0, 0.0)), session.proposed_shape_patch(0, parts.shape, red()),
        session.proposed_text_box(0, plain("x")), session.proposed_text_box_update(NOBODY, plain("x")), session.proposed_text_box_delete(NOBODY),
    ];
    for change in [TextBoxChange::Move(1.0, 0.0), retyped(), coloured(true)] { results.push(session.proposed_text_box_patch(1, parts.text_box, change).map(|(plan, _)| plan)); }
    results.push(session.other_text_box(1, parts.text_box).map(|_| session.plan.clone()));
    results
}

/// Condition 11: only the tags stopped refusing. Each other refusal still stands on a tagged file, in every command and
/// in a restore, and names itself.
#[test]
fn tags_excuse_no_other_refusal() {
    let changes: [(&str, fn(&mut Document), &str); 5] = [
        ("signed", |document| document.catalog_mut().unwrap().set("Perms", dictionary! { "DocMDP" => Object::Reference((9999, 0)) }), "Signed"),
        ("encrypted", |document| document.trailer.set("Encrypt", dictionary! { "Filter" => "Standard", "V" => 1, "R" => 2, "O" => Object::string_literal(vec![0u8; 32]), "U" => Object::string_literal(vec![0u8; 32]), "P" => -4 }), ""),
        ("form", |document| document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => vec![Object::Null] }), "forms"),
        ("page labels", |document| document.catalog_mut().unwrap().set("PageLabels", dictionary! { "Nums" => vec![0.into(), dictionary! { "S" => "D" }.into()] }), "page labels"),
        ("threads", |document| document.catalog_mut().unwrap().set("Threads", Vec::<Object>::new()), "article threads"),
    ];
    let (open, parts) = tagged(ShapeKind::Square, |_, _| {});
    let mut commented = EditSession::new(open, 2);
    assert_eq!(commented.comments_reason(), None);
    note(&mut commented, &parts); drawing(&mut commented, &parts);
    let (note, drawing) = (commented.plan[0].notes[0].id.clone(), commented.plan[1].drawings[0].id.clone());
    for (label, change, expected) in changes {
        let (source, parts) = tagged(ShapeKind::Square, |document, _| change(document));
        let mut session = EditSession::new(source.clone(), 2);
        let reason = session.comments_reason().unwrap_or_else(|| panic!("{label}: must refuse")).to_owned();
        assert!(reason.contains(expected) && !reason.contains("tagged"), "{label}: {reason}");
        let before = session.plan.clone();
        for (index, result) in every_command(&session, &parts, &note, &drawing).into_iter().enumerate() { assert_eq!(result.unwrap_err(), reason, "{label}: command {index}"); }
        assert_eq!((&session.plan, session.revision, &session.source[..]), (&before, 0, &source[..]), "{label}");
        // As both recovery restores do it: the restored plan must also export, or the restore is refused.
        let identity = crate::service::recovery_source_identity(&source).unwrap();
        let record = crate::service::recovery_record(&commented, identity, 1, 0, 2).unwrap();
        assert!(crate::service::restore_recovery_session(&mut session, &record).and_then(|()| session.export(None)).is_err(), "{label}: restore");
    }
}

/// Condition 10: an annotation of the app's that was tagged later, or that a tag refers to, is another app's. It is
/// kept as it is and cannot be deleted, or changed as the app's own. One a tag refers to is marked, so the list says why.
#[test]
fn an_app_annotation_that_was_tagged_later_is_kept_and_not_the_apps() {
    let (source, parts) = tagged(ShapeKind::Square, |_, _| {});
    let mut session = EditSession::new(source, 2);
    note(&mut session, &parts); drawing(&mut session, &parts); shape(&mut session, &parts); text_box(&mut session, &parts);
    let ids = [("note", session.plan[0].notes[0].id.clone()), ("drawing", session.plan[1].drawings[0].id.clone()), ("shape", session.plan[0].shapes[0].id.clone()), ("text box", session.plan[0].text_boxes[0].id.clone())];
    let saved = session.export(None).unwrap();
    let document = load(&saved);
    let listed = |session: &EditSession, wanted: &str| session.plan.iter().any(|spec| spec.notes.iter().map(|note| &note.id).chain(spec.drawings.iter().map(|drawing| &drawing.id)).chain(spec.shapes.iter().map(|shape| &shape.id)).chain(spec.text_boxes.iter().map(|text_box| &text_box.id)).any(|id| id == wanted));
    for (kind, id) in &ids {
        let object = document.objects.iter().find(|(_, value)| value.as_dict().is_ok_and(|dict| dict.get(b"NM").and_then(Object::as_str).is_ok_and(|name| name == id.as_bytes()))).map(|(id, _)| *id).unwrap();
        for how in ["a tag number", "a tag"] {
            let mut document = document.clone();
            if how == "a tag" { let shape = parts.shape; put(&mut document, parts.figure, "K", vec![dictionary! { "Type" => "OBJR", "Obj" => shape }.into(), dictionary! { "Type" => "OBJR", "Obj" => object }.into()]); } else { put(&mut document, object, "StructParent", 9); }
            assert_eq!(crate::comments::read_owned(&document).unwrap().held.contains(&object), how == "a tag" && *kind != "note", "{kind}, {how}: held");
            let kept = format!("{:?}", document.get_object(object).unwrap());
            let mut session = EditSession::new(bytes(document), 2);
            assert_eq!(session.comments_reason(), None);
            for (other, id) in &ids { assert_eq!(listed(&session, id), other != kind, "{kind}, {how}: {other}"); }
            let refused = match *kind {
                "note" => [session.proposed_comment(None, Some(id), Some("x")), session.proposed_comment(None, Some(id), None)],
                "drawing" => [session.proposed_drawing_change(id, |ink| Ok(ink.clone())), session.proposed_drawing_delete(id)],
                "shape" => [session.proposed_shape_update(id, square()), session.proposed_shape_delete(id)],
                _ => [session.proposed_text_box_update(id, plain("x")), session.proposed_text_box_delete(id)],
            };
            assert!(refused.iter().all(Result::is_err), "{kind}, {how}: {refused:?}");
            for page in [0, 1] { let next = session.proposed_comment(Some((page, NOTE)), None, Some("Beside it")); commit(&mut session, next); }
            assert_eq!(format!("{:?}", load(&session.export(None).unwrap()).get_object(object).unwrap()), kept, "{kind}, {how}");
        }
    }
}

/// Condition 12: page edits and page copies are refused on a tagged file at every point of its life, and choosing every
/// page in order is a full copy.
#[test]
fn page_operations_on_a_tagged_file_stay_refused() {
    let folder = tempfile::tempdir().unwrap();
    let mut other = Document::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap();
    let mut welcome = Vec::new(); other.save_to(&mut welcome).unwrap();
    let other = EditSession::new(welcome, 6);
    let check = |session: &mut EditSession, when: &str| {
        let (plan, revision) = (session.plan.clone(), session.revision);
        for (name, edit) in [("move", PageEdit::Move { from: 0, to: 1 }), ("move several", PageEdit::MovePages { pages: vec![0], before: 2 }), ("delete", PageEdit::Delete { pages: vec![1] })] { assert!(session.apply(edit).unwrap_err().contains("tagged PDFs"), "{when}: {name}"); }
        assert_eq!((&session.plan, session.revision), (&plan, revision), "{when}");
        for page in [0, 1] { assert!(session.export(Some(&[page])).unwrap_err().contains("tagged PDFs"), "{when}: extract"); }
        assert!(crate::split::prepare_and_publish(session, folder.path(), "parts".as_ref(), 1, |_, _| Ok(())).is_err(), "{when}: split");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0, "{when}: split left files");
        assert!(crate::combine::validate_sources(session, &other).is_err() && crate::combine::validate_sources(&other, session).is_err(), "{when}: combine");
        assert!(crate::combine::validate_insertion(session, &other, 0).is_err() && crate::combine::validate_insertion(&other, session, 0).is_err(), "{when}: insert");
        assert!(crate::combine::validate_replacement(session, &other, 0, 1).is_err() && crate::combine::validate_replacement(&other, session, 0, 1).is_err(), "{when}: replace");
        assert_eq!(session.export(Some(&[0, 1])).unwrap(), session.export(None).unwrap(), "{when}: every page is a full copy");
    };
    let (source, parts) = tagged(ShapeKind::Square, |_, _| {});
    let mut session = EditSession::new(source.clone(), 2);
    check(&mut session, "before a comment");
    note(&mut session, &parts);
    check(&mut session, "after a comment");
    let identity = crate::service::recovery_source_identity(&source).unwrap();
    let record = crate::service::recovery_record(&session, identity, 1, 0, 2).unwrap();
    let mut restored = EditSession::new(source, 2);
    crate::service::restore_recovery_session(&mut restored, &record).unwrap();
    assert_eq!(restored.plan, session.plan);
    check(&mut restored, "after a restore");
    check(&mut reopened(&session), "after reopening");
    session.apply(PageEdit::Undo).unwrap();
    check(&mut session, "after undo");
}

/// T-2 and T-3: a tagged file with an empty form takes comments, and its form and tags stay as they were through add,
/// edit, delete and reopen. The same file with a field, a signature or page labels is refused.
#[test]
fn a_tagged_file_with_an_empty_form_takes_comments_and_keeps_both() {
    fn shell(document: &mut Document) -> ObjectId {
        let font = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let form = document.add_object(dictionary! { "Fields" => Vec::<Object>::new(), "DR" => dictionary! { "Font" => dictionary! { "Helv" => font } }, "DA" => text("/Helv 0 Tf 0 g"), "NeedAppearances" => true });
        document.catalog_mut().unwrap().set("AcroForm", form); form
    }
    let mut form = None;
    let (source, parts) = tagged(ShapeKind::Square, |document, _| form = Some(shell(document)));
    let form = form.unwrap();
    let before = load(&source);
    let kept = |session: &EditSession| {
        let after = load(&session.export(None).unwrap());
        assert_eq!(after.catalog().unwrap().get(b"AcroForm").unwrap(), &Object::Reference(form));
        for id in [form, parts.tree, parts.figure, parts.parents] { assert_eq!(object(&after, id), object(&before, id)); }
        reopened(session)
    };
    let mut session = EditSession::new(source, 2);
    assert_eq!(session.comments_reason(), None);
    let next = session.proposed_comment(Some((0, NOTE)), None, Some("First")); commit(&mut session, next);
    let mut session = kept(&session);
    let id = session.plan[0].notes[0].id.clone();
    let next = session.proposed_comment(None, Some(&id), Some("Edited")); commit(&mut session, next);
    let mut session = kept(&session);
    assert_eq!(session.plan[0].notes[0].contents, "Edited");
    let next = session.proposed_comment(None, Some(&id), None); commit(&mut session, next);
    let next = session.proposed_text_box(0, plain("Box")); commit(&mut session, next);
    assert!(kept(&session).plan[0].notes.is_empty());

    let damaged = |change: fn(&mut Document, &Parts, ObjectId)| tagged(ShapeKind::Square, |document, parts| { let form = shell(document); change(document, parts, form); }).0;
    let changes: [(&str, fn(&mut Document, &Parts, ObjectId)); 4] = [
        ("a field", |document, _, form| put(document, form, "Fields", vec![Object::Null])),
        ("a signature", |document, _, _| { document.add_object(dictionary! { "Type" => "Sig" }); }),
        ("page labels", |document, _, _| document.catalog_mut().unwrap().set("PageLabels", dictionary! { "Nums" => vec![0.into(), dictionary! { "S" => "D" }.into()] })),
        // The tag tree leads to a field on no page.
        ("a tagged field on no page", |document, parts, _| { let widget = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Rect" => vec![1.into(), 1.into(), 9.into(), 9.into()] }); put(document, parts.figure, "K", dictionary! { "Type" => "OBJR", "Obj" => widget }); }),
    ];
    for (label, change) in changes {
        let session = EditSession::new(damaged(change), 2);
        let reason = session.comments_reason().unwrap_or_else(|| panic!("{label}: must refuse")).to_owned();
        assert_eq!(session.proposed_comment(Some((0, NOTE)), None, Some("x")), Err(reason), "{label}");
    }
}
