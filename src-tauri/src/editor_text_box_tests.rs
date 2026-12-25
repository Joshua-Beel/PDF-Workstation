//! Session tests for the text box commands (P2-8 wiring; SM7 W2 to W12 and the required refusal tests).
use super::*;
use crate::annotation_freetext::FreeText;
use crate::annotation_freetext_patch::tests::foreign_freetext;
use crate::annotation_freetext_patch::FreeTextStyle;
use crate::annotation_freetext_plan::{tests::plain, TextBoxChange};
use lopdf::{dictionary, Dictionary, Object};

const MISSING_ID: &str = "00000000-0000-4000-8000-000000000001";

/// A one-page source holding another app's text box at `/Rect` [100 500 300 560], "Hello world", and its id.
pub(crate) fn source(extra: impl FnOnce(&mut Dictionary)) -> (Vec<u8>, ObjectId) { changed(extra, |_| ()) }
fn changed(extra: impl FnOnce(&mut Dictionary), change: impl FnOnce(&mut lopdf::Document)) -> (Vec<u8>, ObjectId) {
    let (mut document, id, _) = foreign_freetext(|freetext, _| extra(freetext));
    document.catalog_mut().unwrap().remove(b"AcroForm"); change(&mut document);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); (bytes, id)
}
fn text(text: &str) -> TextBoxChange { TextBoxChange::Edit { style: FreeTextStyle::default(), text: Some(text.into()) } }
fn colour(colour: &[f32]) -> TextBoxChange { TextBoxChange::Edit { style: FreeTextStyle { text_colour: Some(colour.to_vec()), fill: None }, text: None } }
fn commit(session: &mut EditSession, page: usize, object: ObjectId, change: TextBoxChange) -> Option<bool> { let (next, overflow) = session.proposed_text_box_patch(page, object, change).unwrap(); session.commit_comments(next); overflow }
fn saved_box(session: &EditSession, object: ObjectId) -> FreeText { let saved = lopdf::Document::load_mem(&session.export(None).unwrap()).unwrap(); let read = crate::annotation_freetext_patch::read_foreign_freetext(&saved, saved.get_dictionary(object).unwrap()).unwrap(); read.edit.unwrap() }

#[test]
fn app_text_boxes_are_created_replaced_and_deleted_by_uuid_with_service_dates() {
    let (bytes, _) = source(|_| ());
    let mut session = EditSession::new(bytes, 1);
    for text in ["One", "Two"] { let next = session.proposed_text_box(0, plain(text)).unwrap(); session.commit_comments(next); }
    let boxes = session.plan[0].text_boxes.clone();
    assert_eq!(boxes.len(), 2); assert_ne!(boxes[0].id, boxes[1].id); assert_eq!(boxes[0].created, boxes[0].modified);
    assert!(!session.removes_saved_annotation(), "app text boxes alone only add objects");
    assert!(session.proposed_text_box(1, plain("a")).is_err(), "no such page");
    assert!(session.proposed_text_box(0, plain(" ")).unwrap_err().contains("Enter some text"));
    let revision = session.revision;
    assert_eq!(session.proposed_text_box_update(&boxes[0].id, plain("One")).unwrap(), session.plan, "the same box is a no-op");
    let next = session.proposed_text_box_update(&boxes[0].id, plain("Changed")).unwrap(); session.commit_comments(next);
    let current = &session.plan[0].text_boxes[0];
    assert_eq!((&current.id, &current.created, current.freetext.text.as_str(), session.revision), (&boxes[0].id, &boxes[0].created, "Changed", revision + 1));
    assert!(session.proposed_text_box_update(MISSING_ID, plain("a")).unwrap_err().contains("no longer exists"));
    assert!(session.proposed_text_box_delete(MISSING_ID).unwrap_err().contains("no longer exists"));
    let next = session.proposed_text_box_delete(&boxes[0].id).unwrap(); session.commit_comments(next);
    assert_eq!(session.plan[0].text_boxes, boxes[1..]);
    session.apply(PageEdit::Undo).unwrap(); assert_eq!(session.plan[0].text_boxes.len(), 2);
    // W12: opened again, the saved box is another app's: it can be edited, and no command deletes it.
    let id = session.plan[0].text_boxes[1].id.clone();
    let saved = session.export(None).unwrap();
    let document = lopdf::Document::load_mem(&saved).unwrap();
    let object = crate::comments::page_annots(&document, document.get_pages()[&1]).unwrap().unwrap().1[2].as_reference().unwrap();
    let mut reopened = EditSession::new(saved, 1);
    assert!(reopened.plan[0].text_boxes.is_empty());
    assert!(reopened.proposed_text_box_delete(&id).is_err());
    commit(&mut reopened, 0, object, text("Edited later"));
    assert_eq!(saved_box(&reopened, object).text, "Edited later");
}

#[test]
fn other_apps_text_boxes_get_one_net_patch_that_vanishes_when_changed_back() {
    let (bytes, object) = source(|_| ());
    let mut session = EditSession::new(bytes, 1);
    let original = session.other_text_box(0, object).unwrap();
    assert_eq!(commit(&mut session, 0, object, TextBoxChange::Move(5.0, -10.0)), None, "a move does not lay the text out");
    assert!(session.removes_saved_annotation(), "a move replaces a saved dictionary (W4)");
    assert_eq!(commit(&mut session, 0, object, colour(&[1.0, 0.0, 0.0])), Some(false));
    assert_eq!(commit(&mut session, 0, object, text(&"Net mineral acres ".repeat(30))), Some(true), "the cut text is reported");
    assert_eq!(session.plan[0].text_patches.len(), 1);
    assert_eq!(commit(&mut session, 0, object, text("Short")), Some(false));
    let (same, overflow) = session.proposed_text_box_patch(0, object, text("Short")).unwrap();
    assert_eq!((same, overflow), (session.plan.clone(), Some(false)));
    let now = session.other_text_box(0, object).unwrap();
    assert_eq!((now.text.as_str(), now.text_colour.as_slice(), now.rect.left), ("Short", &[1.0f32, 0.0, 0.0][..], 105.0));
    assert_eq!(saved_box(&session, object), now, "the values shown are the ones saved");
    commit(&mut session, 0, object, TextBoxChange::Edit { style: FreeTextStyle { text_colour: Some(original.text_colour.clone()), fill: None }, text: Some(original.text.clone()) });
    assert!(session.plan[0].text_patches[0].source_text.is_none());
    commit(&mut session, 0, object, TextBoxChange::Move(-5.0, 10.0));
    assert!(session.plan[0].text_patches.is_empty() && !session.removes_saved_annotation());
    assert_eq!(session.other_text_box(0, object).unwrap(), original);
}

/// Required test 1: each refusal, through each command, leaves the plan as it was.
#[test]
fn every_text_box_edit_refuses_on_each_document_level_refusal() {
    let changes: [(&str, fn(&mut lopdf::Document)); 6] = [
        ("signed", |document| document.catalog_mut().unwrap().set("Perms", dictionary! { "DocMDP" => Object::Reference((9999, 0)) })),
        ("form", |document| document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => Vec::<Object>::new() })),
        ("tagged", |document| document.catalog_mut().unwrap().set("StructTreeRoot", dictionary! { "Type" => "StructTreeRoot" })),
        ("labels", |document| document.catalog_mut().unwrap().set("PageLabels", dictionary! { "Nums" => vec![Object::Integer(0), Object::Dictionary(dictionary! { "S" => "D" })] })),
        ("threads", |document| document.catalog_mut().unwrap().set("Threads", Vec::<Object>::new())),
        ("encrypted", |document| document.trailer.set("Encrypt", dictionary! { "Filter" => "Standard", "V" => 1, "R" => 2, "O" => Object::string_literal(vec![0u8; 32]), "U" => Object::string_literal(vec![0u8; 32]), "P" => -4 })),
    ];
    for (label, change) in changes {
        let (bytes, object) = changed(|_| (), change);
        let session = EditSession::new(bytes, 1);
        let reason = session.comments_reason().unwrap_or_else(|| panic!("{label}: commenting must be unavailable")).to_owned();
        let plan = session.plan.clone();
        let results = [session.proposed_text_box(0, plain("a")), session.proposed_text_box_update(MISSING_ID, plain("a")), session.proposed_text_box_delete(MISSING_ID),
            session.proposed_text_box_patch(0, object, TextBoxChange::Move(1.0, 0.0)).map(|(plan, _)| plan), session.proposed_text_box_patch(0, object, text("a")).map(|(plan, _)| plan)];
        for (index, result) in results.into_iter().enumerate() { assert_eq!(result.unwrap_err(), reason, "{label} command {index}"); }
        assert_eq!(session.other_text_box(0, object).unwrap_err(), reason, "{label}");
        assert_eq!(session.plan, plan, "{label}");
    }
}

#[test]
fn a_text_box_the_app_cannot_change_refuses_each_edit_with_its_reason() {
    // (what the box has, whether a move is refused, whether text and colour edits are refused)
    let cases: [(&str, fn(&mut Dictionary), bool, bool); 6] = [
        ("read-only", |freetext| freetext.set("F", 64), true, true), ("locked", |freetext| freetext.set("F", 128), true, true), ("locked contents", |freetext| freetext.set("F", 512), false, true),
        ("unreadable flags", |freetext| freetext.set("F", "x"), true, true), ("a turn of 45 degrees", |freetext| freetext.set("Rotate", 45), false, true), ("rich text of its own", |freetext| freetext.set("RC", Object::string_literal("<body><p><b>Hello</b> world</p></body>")), false, true),
    ];
    for (label, extra, move_refused, edit_refused) in cases {
        let (bytes, object) = source(extra);
        let session = EditSession::new(bytes, 1);
        let plan = session.plan.clone();
        assert_eq!(session.proposed_text_box_patch(0, object, TextBoxChange::Move(1.0, 0.0)).is_err(), move_refused, "{label}: move");
        for change in [text("New"), colour(&[1.0, 0.0, 0.0])] { assert_eq!(session.proposed_text_box_patch(0, object, change).is_err(), edit_refused, "{label}: edit"); }
        assert_eq!(session.other_text_box(0, object).is_err(), edit_refused, "{label}: details");
        assert_eq!((session.plan.clone(), session.revision), (plan, 0), "{label}");
    }
    let (bytes, object) = source(|_| ());
    let session = EditSession::new(bytes, 1);
    for (label, page, target, change) in [("another object", 0, (object.0 + 100, 0), TextBoxChange::Move(1.0, 0.0)), ("another generation", 0, (object.0, 1), text("a")), ("another page", 1, object, text("a")), ("blank text", 0, object, text(" ")), ("a character it can't draw", 0, object, text("\u{4e2d}")), ("too far", 0, object, TextBoxChange::Move(1.5e7, 0.0))] {
        assert!(session.proposed_text_box_patch(page, target, change).is_err(), "{label}");
    }
}

/// Removing pages with the app's own text boxes in the plan is refused with the reason, and works once they are gone.
#[test]
fn text_boxes_block_removing_pages_until_they_are_deleted() {
    let mut document = lopdf::Document::with_version("1.7");
    let pages = document.new_object_id();
    let kids = (0..2).map(|_| Object::Reference(document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()] }))).collect::<Vec<_>>();
    document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 }));
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages }); document.trailer.set("Root", catalog);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let mut session = EditSession::new(bytes, 2);
    let next = session.proposed_text_box(0, plain("Kept")).unwrap(); session.commit_comments(next);
    session.export(None).unwrap();
    assert!(session.export(Some(&[0])).unwrap_err().contains("text boxes added in this app"));
    let plan = session.plan.clone();
    assert!(session.apply(PageEdit::Delete { pages: vec![1] }).unwrap_err().contains("text boxes added in this app"));
    assert_eq!(session.plan, plan, "refused at the edit");
    // The page that holds the box can go, and its box with it.
    session.apply(PageEdit::Delete { pages: vec![0] }).unwrap(); session.export(None).unwrap();
}
