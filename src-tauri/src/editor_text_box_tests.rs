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
pub(crate) fn changed(extra: impl FnOnce(&mut Dictionary), change: impl FnOnce(&mut lopdf::Document)) -> (Vec<u8>, ObjectId) {
    let (mut document, id, _) = foreign_freetext(|freetext, _| extra(freetext));
    document.catalog_mut().unwrap().remove(b"AcroForm"); change(&mut document);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); (bytes, id)
}
fn boxes_but(session: &EditSession, id: &str) -> Vec<crate::annotation_freetext_plan::AppTextBox> { session.plan[0].text_boxes.iter().filter(|text_box| text_box.id != id).cloned().collect() }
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
    // W12: opened again, the saved box is still the app's: it is changed and deleted by UUID, not by a patch.
    let id = session.plan[0].text_boxes[1].id.clone();
    let saved = session.export(None).unwrap();
    let document = lopdf::Document::load_mem(&saved).unwrap();
    let object = crate::comments::page_annots(&document, document.get_pages()[&1]).unwrap().unwrap().1[2].as_reference().unwrap();
    let mut reopened = EditSession::new(saved, 1);
    assert_eq!(reopened.plan[0].text_boxes, session.plan[0].text_boxes);
    assert_eq!(reopened.proposed_text_box_patch(0, object, text("Edited later")).unwrap_err(), crate::annotation_shape_survey::APP_OWNED.text);
    let next = reopened.proposed_text_box_update(&id, plain("Edited later")).unwrap(); reopened.commit_comments(next);
    assert_eq!(EditSession::new(reopened.export(None).unwrap(), 1).plan[0].text_boxes[1].freetext.text, "Edited later");
    let next = reopened.proposed_text_box_delete(&id).unwrap(); reopened.commit_comments(next);
    assert_eq!(EditSession::new(reopened.export(None).unwrap(), 1).plan[0].text_boxes, boxes_but(&session, &id));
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

/// SM7 M1 (forms F0): an empty form shell allows text boxes, new and patched, and is saved unchanged.
#[test]
fn text_boxes_are_allowed_on_an_empty_form_shell_which_is_saved_unchanged() {
    let shell = dictionary! { "Fields" => Vec::<Object>::new(), "DA" => Object::string_literal("/Helv 0 Tf 0 g") };
    let (bytes, object) = changed(|_| (), |document| document.catalog_mut().unwrap().set("AcroForm", shell.clone()));
    let mut session = EditSession::new(bytes, 1);
    assert_eq!(session.comments_reason(), None);
    let next = session.proposed_text_box(0, plain("On a shell")).unwrap(); session.commit_comments(next);
    commit(&mut session, 0, object, text("Edited"));
    assert_eq!(saved_box(&session, object).text, "Edited");
    let saved = session.export(None).unwrap();
    assert_eq!(lopdf::Document::load_mem(&saved).unwrap().catalog().unwrap().get(b"AcroForm").unwrap(), &Object::Dictionary(shell));
    let reopened = EditSession::new(saved, 1);
    assert_eq!(reopened.comments_reason(), None);
    assert!(reopened.proposed_text_box(0, plain("Again")).is_ok());
}

/// Required test 1: each refusal, through each command, leaves the plan as it was.
#[test]
fn every_text_box_edit_refuses_on_each_document_level_refusal() {
    let changes: [(&str, fn(&mut lopdf::Document)); 6] = [
        ("signed", |document| document.catalog_mut().unwrap().set("Perms", dictionary! { "DocMDP" => Object::Reference((9999, 0)) })),
        ("form", |document| document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => vec![Object::Null] })),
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

/// Three blank pages; `change` may add to them.
fn three_pages(change: impl FnOnce(&mut lopdf::Document, &[ObjectId])) -> Vec<u8> {
    let mut document = lopdf::Document::with_version("1.7");
    let root = document.new_object_id();
    let ids: Vec<ObjectId> = (0..3).map(|_| document.add_object(dictionary! { "Type" => "Page", "Parent" => root, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()] })).collect();
    document.objects.insert(root, Object::Dictionary(dictionary! { "Type" => "Pages", "Count" => 3, "Kids" => ids.iter().map(|id| Object::Reference(*id)).collect::<Vec<_>>() }));
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => root }); document.trailer.set("Root", catalog);
    change(&mut document, &ids);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes
}
/// Another app's text box, listed on `page`.
fn foreign_box(document: &mut lopdf::Document, page: ObjectId) -> ObjectId {
    let (other, id, _) = foreign_freetext(|_, _| ());
    let mut freetext = other.get_dictionary(id).unwrap().clone(); freetext.remove(b"AP"); freetext.set("P", page);
    let id = document.add_object(freetext);
    document.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Reference(id)]); id
}
fn add(session: &mut EditSession, page: usize, text: &str) -> String { let next = session.proposed_text_box(page, plain(text)).unwrap_or_else(|error| panic!("{text}: {error}")); session.commit_comments(next); session.plan[page].text_boxes.last().unwrap().id.clone() }
/// The text of the text boxes on each page of a saved copy, after checking that no other text box is left in the file.
fn saved_texts(bytes: &[u8]) -> Vec<Vec<String>> {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    let pages: Vec<Vec<String>> = document.get_pages().into_values().map(|page| crate::comments::page_annots(&document, page).unwrap().map_or_else(Vec::new, |(_, entries)| entries.iter()
        .map(|entry| crate::annotation_freetext_patch::read_foreign_freetext(&document, document.get_dictionary(entry.as_reference().unwrap()).unwrap()).unwrap().edit.unwrap().text).collect())).collect();
    let all = document.objects.values().filter(|object| object.as_dict().is_ok_and(|dict| dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|name| name == b"FreeText"))).count();
    assert_eq!(all, pages.iter().map(Vec::len).sum::<usize>(), "a text box of a removed page is still in the file");
    pages
}
fn texts(pages: &[&[&str]]) -> Vec<Vec<String>> { pages.iter().map(|page| page.iter().map(|text| text.to_string()).collect()).collect() }

/// Text boxes added in this session count as the app's own, as its notes and shapes do: pages can be deleted, moved
/// and extracted, before and after the boxes change, and a removed page takes its boxes out of the copy.
#[test]
fn text_boxes_of_this_session_do_not_block_page_edits() {
    let build = || { let mut session = EditSession::new(three_pages(|_, _| ()), 3); let first = add(&mut session, 0, "First"); add(&mut session, 1, "Second"); (session, first) };
    let (session, _) = build();
    for (selection, expected) in [(0usize, &["First"][..]), (1, &["Second"]), (2, &[])] { assert_eq!(saved_texts(&session.export(Some(&[selection])).unwrap()), texts(&[expected]), "extract {selection}"); }
    let (mut session, first) = build();
    session.apply(PageEdit::Delete { pages: vec![1] }).unwrap();
    assert_eq!(saved_texts(&session.export(None).unwrap()), texts(&[&["First"], &[]]));
    // After the deletion: add, change and delete a box, then move the pages and extract one.
    add(&mut session, 1, "Third");
    let next = session.proposed_text_box_update(&first, plain("First again")).unwrap(); session.commit_comments(next);
    assert_eq!(saved_texts(&session.export(None).unwrap()), texts(&[&["First again"], &["Third"]]));
    session.apply(PageEdit::Move { from: 1, to: 0 }).unwrap();
    assert_eq!(saved_texts(&session.export(None).unwrap()), texts(&[&["Third"], &["First again"]]));
    assert_eq!(saved_texts(&session.export(Some(&[1])).unwrap()), texts(&[&["First again"]]));
    let next = session.proposed_text_box_delete(&first).unwrap(); session.commit_comments(next);
    assert_eq!(saved_texts(&session.export(None).unwrap()), texts(&[&["Third"], &[]]));
    for _ in 0..5 { session.apply(PageEdit::Undo).unwrap(); }
    assert_eq!(saved_texts(&session.export(None).unwrap()), texts(&[&["First"], &["Second"], &[]]), "the deleted page is back with its box");
    for _ in 0..5 { session.apply(PageEdit::Redo).unwrap(); }
    assert_eq!(saved_texts(&session.export(None).unwrap()), texts(&[&["Third"], &[]]));
    // A move alone, and a deletion of the page that holds the box.
    let (mut session, _) = build();
    session.apply(PageEdit::MovePages { pages: vec![0, 1], before: 3 }).unwrap();
    assert_eq!(saved_texts(&session.export(None).unwrap()), texts(&[&[], &["First"], &["Second"]]));
    session.apply(PageEdit::Delete { pages: vec![1] }).unwrap();
    assert_eq!(saved_texts(&session.export(None).unwrap()), texts(&[&[], &["Second"]]));
}

/// Only the app's own boxes are left out of the count, saved ones included (W12). Another app's box, changed or not,
/// and a link still refuse with the app's own notes, shapes and boxes beside them, and so does an app box another
/// program changed.
#[test]
fn text_boxes_of_other_apps_and_links_still_block_removing_pages() {
    let refused = |mut session: EditSession, label: &str| {
        for selection in [0, 2] { assert!(session.export(Some(&[selection])).unwrap_err().contains("made by other apps"), "{label}: extract {selection}"); }
        let plan = session.plan.clone();
        assert!(session.apply(PageEdit::Delete { pages: vec![2] }).unwrap_err().contains("made by other apps"), "{label}: delete");
        assert_eq!(session.plan, plan, "{label}: refused at the edit");
        session.apply(PageEdit::Move { from: 2, to: 0 }).unwrap(); session.export(None).unwrap_or_else(|error| panic!("{label}: a move removes nothing: {error}"));
    };
    let mut object = None;
    let bytes = three_pages(|document, pages| object = Some(foreign_box(document, pages[1])));
    let object = object.unwrap();
    for (label, change) in [("untouched", None), ("moved", Some(TextBoxChange::Move(5.0, 0.0))), ("new text", Some(text("New")))] {
        let mut session = EditSession::new(bytes.clone(), 3);
        if let Some(change) = change { commit(&mut session, 1, object, change); }
        for page in [0, 0, 1] { add(&mut session, page, "Own"); }
        let next = session.proposed_shape(0, crate::annotation_shapes::tests::square()).unwrap(); session.commit_comments(next);
        refused(session, label);
    }
    let link = three_pages(|document, pages| { let link = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "Dest" => vec![Object::Reference(pages[2]), "Fit".into()] }); document.get_dictionary_mut(pages[1]).unwrap().set("Annots", vec![Object::Reference(link)]); });
    let mut session = EditSession::new(link, 3); add(&mut session, 0, "Own"); refused(session, "link");
    let mut session = EditSession::new(three_pages(|_, _| ()), 3); add(&mut session, 0, "Own");
    let mut reopened = EditSession::new(session.export(None).unwrap(), 3); add(&mut reopened, 0, "Another");
    let mut altered = lopdf::Document::load_mem(&session.export(None).unwrap()).unwrap();
    let id = crate::comments::page_annots(&altered, altered.get_pages()[&1]).unwrap().unwrap().1[0].as_reference().unwrap();
    altered.get_dictionary_mut(id).unwrap().set("T", Object::string_literal("Reviewer"));
    let mut bytes = Vec::new(); altered.save_to(&mut bytes).unwrap(); refused(EditSession::new(bytes, 3), "changed by another program");
    reopened.apply(PageEdit::Delete { pages: vec![1] }).unwrap();
    assert_eq!(saved_texts(&reopened.export(None).unwrap()), texts(&[&["Own", "Another"], &[]]));
    assert_eq!(saved_texts(&reopened.export(Some(&[1])).unwrap()), texts(&[&[]]));
}

/// Each change to another app's box is one step, back and forth, and the saved copy follows it.
#[test]
fn changes_to_other_apps_text_boxes_undo_and_redo_step_by_step() {
    let (bytes, object) = source(|_| ());
    let mut session = EditSession::new(bytes, 1);
    let mut steps = vec![(session.plan.clone(), session.other_text_box(0, object).unwrap())];
    for change in [TextBoxChange::Move(5.0, -10.0), colour(&[1.0, 0.0, 0.0]), text("Short"), TextBoxChange::Move(1.0, 0.0)] { commit(&mut session, 0, object, change); steps.push((session.plan.clone(), session.other_text_box(0, object).unwrap())); }
    let check = |session: &EditSession, (plan, values): &(Vec<PageSpec>, FreeText)| { assert_eq!(&session.plan, plan); assert_eq!(&session.other_text_box(0, object).unwrap(), values); assert_eq!(&saved_box(session, object), values); };
    for step in steps.iter().rev().skip(1) { session.apply(PageEdit::Undo).unwrap(); check(&session, step); }
    assert!(session.plan[0].text_patches.is_empty() && !session.removes_saved_annotation() && session.apply(PageEdit::Undo).is_err());
    for step in &steps[1..] { session.apply(PageEdit::Redo).unwrap(); check(&session, step); }
    assert!(session.apply(PageEdit::Redo).is_err());
}

/// The undo history's size counts everything a text box and a text box patch hold, spare capacity included.
#[test]
fn snapshots_count_text_box_and_patch_capacity() {
    let (bytes, object) = source(|_| ());
    let mut session = EditSession::new(bytes, 1);
    let empty = snapshot_bytes(&session.plan);
    let mut own = plain("Own"); own.text.reserve(5_000); own.fill = Vec::with_capacity(64); own.fill.push(0.5);
    let next = session.proposed_text_box(0, own).unwrap(); session.commit_comments(next);
    commit(&mut session, 0, object, TextBoxChange::Edit { style: FreeTextStyle { text_colour: Some(vec![1.0, 0.0, 0.0]), fill: Some(vec![0.5]) }, text: Some("New".into()) });
    let mut measured = session.plan.clone();
    { let page = &mut measured[0]; page.text_boxes[0].freetext.text.reserve(5_000); page.text_boxes[0].freetext.fill.reserve(64); let patch = &mut page.text_patches[0]; patch.text.as_mut().unwrap().reserve(3_000); patch.style.fill.as_mut().unwrap().reserve(32); }
    let (text_box, patch) = (&measured[0].text_boxes[0], &measured[0].text_patches[0]);
    let freetext = &text_box.freetext;
    let heap = text_box.id.capacity() + text_box.created.capacity() + text_box.modified.capacity() + freetext.text.capacity() + (freetext.text_colour.capacity() + freetext.fill.capacity() + freetext.border_colour.capacity()) * 4
        + patch.modified.capacity() + patch.text.as_ref().unwrap().capacity() + (patch.style.fill.as_ref().unwrap().capacity() + patch.style.text_colour.as_ref().unwrap().capacity()) * 4;
    assert!(heap >= 8_000 + 96 * 4);
    let slots = measured[0].text_boxes.capacity() * std::mem::size_of::<crate::annotation_freetext_plan::AppTextBox>() + measured[0].text_patches.capacity() * std::mem::size_of::<crate::annotation_freetext_plan::TextBoxPatch>();
    assert_eq!(snapshot_bytes(&measured) - empty, slots + heap);
    // Long texts push the oldest steps out once the budget is reached.
    session.history_budget = snapshot_bytes(&measured) * 2;
    let id = session.plan[0].text_boxes[0].id.clone();
    for index in 0..6 { let next = session.proposed_text_box_update(&id, plain(&format!("{index}{}", "a b ".repeat(1_000)))).unwrap(); session.commit_comments(next); }
    let held = session.undo.iter().chain(session.redo.iter()).map(snapshot_bytes).sum::<usize>();
    assert!(session.undo.len() < 6 && held == session.history_bytes && held <= session.history_budget, "{} steps, {held} bytes", session.undo.len());
}

/// Form filling works on the source bytes, so it refuses a plan with a text box or a text box change. Commands cannot
/// make one on a form, so the plan is set here.
#[test]
fn form_filling_refuses_a_plan_with_text_boxes_or_text_box_changes() {
    let mut session = EditSession::new(include_bytes!("../tests/fixtures/reportlab-choice-fields.pdf").to_vec(), 1);
    crate::forms::FormDocument::parse(&session).unwrap();
    let (other, object) = source(|_| ());
    let mut other = EditSession::new(other, 1); add(&mut other, 0, "Own"); commit(&mut other, 0, object, TextBoxChange::Move(1.0, 0.0));
    let original = session.plan.clone();
    for (label, change) in [("text box", Box::new(|page: &mut PageSpec| page.text_boxes = other.plan[0].text_boxes.clone()) as Box<dyn Fn(&mut PageSpec)>), ("change", Box::new(|page: &mut PageSpec| page.text_patches = other.plan[0].text_patches.clone()))] {
        session.plan = original.clone(); change(&mut session.plan[0]);
        assert!(crate::forms::FormDocument::parse(&session).err().unwrap_or_else(|| panic!("{label}: must refuse")).contains("original page plan"), "{label}");
    }
}

/// Text boxes beside the page marks of Fill & Sign: both are written, a removed page takes both out, and a page with
/// only a text box or a text box change counts as changed for the tools that edit the source bytes.
#[test]
fn text_boxes_and_page_marks_are_saved_together_and_leave_with_their_page() {
    let mut session = EditSession::new(three_pages(|_, _| ()), 3);
    for page in [0, 1] {
        add(&mut session, page, "Own");
        assert!(!session.plan[page].is_untouched(page) && session.plan[2].is_untouched(2));
        let next = session.proposed_fill(page, CropBox { left: 100.0, bottom: 100.0, right: 200.0, top: 200.0 }, 0, [0.0; 3], crate::fill_items::FillKind::Mark { mark: crate::fill_items::Mark::Tick, width: 2.0 }).unwrap(); session.commit_comments(next);
    }
    let marked = |bytes: &[u8]| { let document = lopdf::Document::load_mem(bytes).unwrap(); document.get_pages().into_values().map(|page| document.get_dictionary(page).unwrap().has(b"Contents")).collect::<Vec<_>>() };
    let check = |bytes: Vec<u8>, boxes: &[&[&str]], marks: &[bool]| { assert_eq!(saved_texts(&bytes), texts(boxes)); assert_eq!(marked(&bytes), marks); };
    check(session.export(None).unwrap(), &[&["Own"], &["Own"], &[]], &[true, true, false]);
    check(session.export(Some(&[1])).unwrap(), &[&["Own"]], &[true]);
    session.apply(PageEdit::Delete { pages: vec![0] }).unwrap();
    add(&mut session, 1, "Later");
    check(session.export(None).unwrap(), &[&["Own"], &["Later"]], &[true, false]);
    let (bytes, object) = source(|_| ());
    let mut other = EditSession::new(bytes, 1);
    commit(&mut other, 0, object, TextBoxChange::Move(1.0, 0.0));
    assert!(!other.plan[0].is_untouched(0));
}
