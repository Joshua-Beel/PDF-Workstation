use super::is_empty_shell;
use crate::annotation_shapes::tests::square;
use crate::comments::drawing_tests::drawing;
use crate::editor::{CropBox, EditSession, PageEdit};
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

const NOTE: CropBox = CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 };
const AREA: CropBox = CropBox { left: 100.0, bottom: 200.0, right: 180.0, top: 220.0 };

fn sample() -> Document { Document::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }
fn bytes(document: &mut Document) -> Vec<u8> { let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes }
fn none() -> Vec<Object> { Vec::new() }

/// The sample with a form dictionary that `change` adds to.
fn form(change: impl FnOnce(&mut Document, &mut Dictionary)) -> Document {
    let mut document = sample();
    let mut form = dictionary! { "Fields" => none() };
    change(&mut document, &mut form);
    document.catalog_mut().unwrap().set("AcroForm", form);
    document
}

/// A shell as programs write them: default resources and appearance, with the form and its parts written `indirect`ly or not.
fn full_shell(indirect: bool) -> Document {
    let mut document = sample();
    let font = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let resources = dictionary! { "Font" => dictionary! { "Helv" => font } };
    let (resources, fields): (Object, Object) = if indirect { (document.add_object(resources).into(), document.add_object(Object::Array(none())).into()) } else { (resources.into(), none().into()) };
    let form = dictionary! { "Fields" => fields, "DR" => resources, "DA" => Object::string_literal("/Helv 0 Tf 0 g"), "Q" => 1, "NeedAppearances" => true, "SigFlags" => 0, "CO" => none() };
    let form: Object = if indirect { document.add_object(form).into() } else { form.into() };
    document.catalog_mut().unwrap().set("AcroForm", form);
    document
}

fn shells() -> Vec<(&'static str, Document)> {
    vec![
        ("empty dictionary", { let mut document = sample(); document.catalog_mut().unwrap().set("AcroForm", dictionary! {}); document }),
        ("no fields", form(|_, _| {})),
        ("everything direct", full_shell(false)),
        ("everything indirect", full_shell(true)),
        ("no appearances needed", form(|_, form| form.set("NeedAppearances", false))),
        ("a null field type and subtype", form(|document, _| { document.add_object(dictionary! { "FT" => Object::Null, "Subtype" => Object::Null }); })),
        ("a link on the page", form(|document, _| { let link = document.add_object(dictionary! { "Subtype" => "Link", "Rect" => vec![1.into(), 1.into(), 9.into(), 9.into()] }); annotate(document, vec![link.into()]); })),
    ]
}

fn annotate(document: &mut Document, entries: Vec<Object>) { let page = document.get_pages()[&1]; document.get_dictionary_mut(page).unwrap().set("Annots", entries); }
fn whole(value: impl Into<Object>) -> Document { let mut document = sample(); document.catalog_mut().unwrap().set("AcroForm", value.into()); document }
fn with(key: &str, value: impl Into<Object>) -> Document { let value = value.into(); form(|_, form| form.set(key, value)) }
fn holding(value: impl Into<Object>) -> Document { let value = value.into(); form(|document, _| { document.add_object(value); }) }

/// One file or more for each line of F0-1 to F0-3.
fn real_forms() -> Vec<(&'static str, Document)> {
    let gone = || Object::Reference((9999, 0));
    let widget = || dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Rect" => vec![1.into(), 1.into(), 9.into(), 9.into()] };
    vec![
        // F0-1
        ("form is null", whole(Object::Null)),
        ("form is broken", whole(gone())),
        ("form is an array", whole(none())),
        ("XFA", with("XFA", Object::string_literal("x"))),
        ("unknown key", with("Extra", 1)),
        ("fields null", with("Fields", Object::Null)),
        ("fields broken", with("Fields", gone())),
        ("fields a dictionary", with("Fields", dictionary! {})),
        ("fields holding a null", with("Fields", vec![Object::Null])),
        ("fields holding a broken reference", with("Fields", vec![gone()])),
        ("fields holding a field", form(|document, form| { let field = document.add_object(dictionary! { "T" => Object::string_literal("a") }); form.set("Fields", vec![field.into()]); })),
        ("calculation order", with("CO", vec![gone()])),
        ("calculation order null", with("CO", Object::Null)),
        ("signature flag 1", with("SigFlags", 1)),
        ("signature flag real", with("SigFlags", 0.5f32)),
        ("appearances not a boolean", with("NeedAppearances", 1)),
        // F0-2
        ("widget on no page", holding(widget())),
        ("widget inline in an array", holding(vec![Object::Dictionary(widget())])),
        ("widget on a hidden template page", holding(dictionary! { "Type" => "Template", "Annots" => vec![Object::Dictionary(widget())] })),
        ("widget in a stream dictionary", holding(Stream::new(dictionary! { "Extra" => widget() }, Vec::new()))),
        ("widget in the trailer", { let mut document = form(|_, _| {}); document.trailer.set("Extra", widget()); document }),
        ("widget by reference", form(|document, _| { let name = document.add_object(Object::Name(b"Widget".to_vec())); document.add_object(dictionary! { "Subtype" => name }); })),
        ("widget on the page", form(|document, _| { let id = document.add_object(widget()); annotate(document, vec![id.into()]); })),
        ("widget inline on the page", form(|document, _| annotate(document, vec![widget().into()]))),
        ("text field", holding(dictionary! { "FT" => "Tx" })),
        ("button field", holding(dictionary! { "FT" => "Btn" })),
        ("choice field", holding(dictionary! { "FT" => "Ch" })),
        ("signature field", holding(dictionary! { "FT" => "Sig" })),
        ("unknown field type", holding(dictionary! { "FT" => "Zz" })),
        ("typed through a parent", form(|document, _| { let parent = document.add_object(dictionary! { "FT" => "Tx" }); document.add_object(dictionary! { "Parent" => parent }); })),
        ("field type broken", holding(dictionary! { "FT" => gone() })),
        ("subtype broken", holding(dictionary! { "Subtype" => gone() })),
        ("subtype not a name", holding(dictionary! { "Subtype" => 3 })),
        ("subtype in a loop", form(|document, _| { let id = document.new_object_id(); document.objects.insert(id, Object::Reference(id)); document.add_object(dictionary! { "Subtype" => id }); })),
        // F0-3
        ("annotation broken", form(|document, _| annotate(document, vec![gone()]))),
        ("annotation null", form(|document, _| annotate(document, vec![Object::Null]))),
        ("annotation a number", form(|document, _| annotate(document, vec![4.into()]))),
        ("annotation list broken", form(|document, _| { let page = document.get_pages()[&1]; document.get_dictionary_mut(page).unwrap().set("Annots", gone()); })),
    ]
}

/// Every kind of comment on `session`; each must be refused.
fn all_refused(session: &EditSession) -> bool {
    session.proposed_comment(Some((0, NOTE)), None, Some("x")).is_err() && session.proposed_highlight(Some((0, AREA)), None, None, false).is_err()
        && session.proposed_drawing(0, drawing(1, 3).ink).is_err() && session.proposed_shape(0, square()).is_err()
}

#[test]
fn only_an_empty_form_opens_for_comments() {
    assert!(!is_empty_shell(&sample()), "a file with no form is not a shell");
    for (label, mut document) in shells() {
        assert!(is_empty_shell(&document), "{label}");
        let session = EditSession::new(bytes(&mut document), 6);
        assert_eq!(session.comments_reason(), None, "{label}");
        assert!(session.proposed_comment(Some((0, NOTE)), None, Some("x")).is_ok(), "{label}");
    }
}

#[test]
fn every_other_form_stays_refused_and_nothing_changes() {
    for (label, mut document) in real_forms() {
        assert!(!is_empty_shell(&document), "{label}");
        let source = bytes(&mut document);
        let session = EditSession::new(source.clone(), 6);
        assert!(session.comments_reason().is_some(), "{label}");
        let plan = session.plan.clone();
        assert!(all_refused(&session), "{label}");
        assert_eq!((session.plan.clone(), session.revision, session.can_undo(), session.dirty()), (plan, 0, false, false), "{label}");
        assert_eq!(&session.source[..], &source[..], "{label}");
    }
}

/// F0-4 and T-1: being a shell excuses nothing else.
#[test]
fn a_shell_with_a_signature_tags_labels_or_threads_stays_refused() {
    let changes: [(&str, fn(&mut Document)); 6] = [
        ("usage rights", |document| document.catalog_mut().unwrap().set("Perms", dictionary! {})),
        ("signature", |document| { document.add_object(dictionary! { "Type" => "Sig" }); }),
        ("append only", |document| { document.add_object(dictionary! { "SigFlags" => 2 }); }),
        ("tags", |document| document.catalog_mut().unwrap().set("StructTreeRoot", dictionary! {})),
        ("labels", |document| document.catalog_mut().unwrap().set("PageLabels", dictionary! { "Nums" => vec![0.into(), Object::Dictionary(dictionary! { "S" => "D" })] })),
        ("threads", |document| document.catalog_mut().unwrap().set("Threads", none())),
    ];
    for (label, change) in changes {
        let mut document = full_shell(true); change(&mut document);
        assert!(all_refused(&EditSession::new(bytes(&mut document), 6)), "{label}");
    }
}

/// `value` with every reference replaced by what it points at.
fn spelled_out(document: &Document, value: &Object) -> String {
    match value {
        Object::Reference(id) => format!("({})", spelled_out(document, &document.objects[id])),
        Object::Array(values) => format!("[{}]", values.iter().map(|value| spelled_out(document, value)).collect::<Vec<_>>().join(" ")),
        Object::Dictionary(dictionary) => { let mut entries: Vec<String> = dictionary.iter().map(|(key, value)| format!("{} {}", String::from_utf8_lossy(key), spelled_out(document, value))).collect(); entries.sort(); format!("<{}>", entries.join(" ")) }
        value => format!("{value:?}"),
    }
}
fn form_of(source: &[u8]) -> String { let document = Document::load_mem(source).unwrap(); spelled_out(&document, document.catalog().unwrap().get(b"AcroForm").unwrap()) }

/// F0-5 and F0-9: add, edit, delete and undo each kind, save, reopen and comment again. The form stays as it was.
#[test]
fn comments_on_a_shell_survive_saving_and_leave_the_form_alone() {
    for indirect in [false, true] {
        let source = bytes(&mut full_shell(indirect));
        let form = form_of(&source);
        assert!(form.contains("Helvetica"), "{form}");
        let mut session = EditSession::new(source, 6);
        let commit = |session: &mut EditSession, next: Result<Vec<crate::editor::PageSpec>, String>| { session.commit_comments(next.unwrap()); assert_eq!(form_of(&session.export(None).unwrap()), form); };
        let next = session.proposed_comment(Some((0, NOTE)), None, Some("First")); commit(&mut session, next);
        let next = session.proposed_highlight(Some((0, AREA)), None, None, false); commit(&mut session, next);
        let next = session.proposed_drawing(0, drawing(1, 3).ink); commit(&mut session, next);
        let next = session.proposed_shape(0, square()); commit(&mut session, next);

        let mut session = EditSession::new(session.export(None).unwrap(), 6);
        assert_eq!(session.comments_reason(), None);
        assert_eq!((session.plan[0].notes.len(), session.plan[0].drawings.len(), session.plan[0].shapes.len()), (2, 1, 1));
        assert!(session.view_only_annotations().unwrap().pages[0].is_empty(), "the saved shape is the app's own");
        let (note, highlight, ink) = (session.plan[0].notes[0].id.clone(), session.plan[0].notes[1].id.clone(), session.plan[0].drawings[0].id.clone());
        let next = session.proposed_comment(None, Some(&note), Some("Edited")); commit(&mut session, next);
        let next = session.proposed_highlight(None, Some(&highlight), Some("Edited"), false); commit(&mut session, next);
        let next = session.proposed_drawing_change(&ink, |ink| { let mut ink = ink.clone(); ink.width = 4.0; Ok(ink) }); commit(&mut session, next);
        let next = session.proposed_comment(Some((1, NOTE)), None, Some("Second")); commit(&mut session, next);

        let mut session = EditSession::new(session.export(None).unwrap(), 6);
        assert_eq!((session.plan[0].notes[0].contents.as_str(), session.plan[0].notes[1].contents.as_str(), session.plan[0].drawings[0].ink.width, session.plan[1].notes[0].contents.as_str()), ("Edited", "Edited", 4.0, "Second"));
        let before = session.plan.clone();
        let next = session.proposed_comment(None, Some(&note), None); commit(&mut session, next);
        let next = session.proposed_highlight(None, Some(&highlight), None, true); commit(&mut session, next);
        let next = session.proposed_drawing_delete(&ink); commit(&mut session, next);
        let emptied = EditSession::new(session.export(None).unwrap(), 6);
        assert!(emptied.plan[0].notes.is_empty() && emptied.plan[0].drawings.is_empty());
        for _ in 0..3 { session.apply(PageEdit::Undo).unwrap(); }
        assert_eq!(session.plan, before);
        assert_eq!(form_of(&session.export(None).unwrap()), form);
    }
}

/// F0-8: page edits and page copies stay refused before a comment, after one, and after reopening.
#[test]
fn page_edits_on_a_shell_stay_refused() {
    let folder = tempfile::tempdir().unwrap();
    let plain = EditSession::new(bytes(&mut sample()), 6);
    let check = |session: &mut EditSession, when: &str| {
        let (plan, revision) = (session.plan.clone(), session.revision);
        for (name, edit) in [("move", PageEdit::Move { from: 0, to: 1 }), ("move several", PageEdit::MovePages { pages: vec![0, 2], before: 4 }), ("delete", PageEdit::Delete { pages: vec![1] })] {
            assert!(session.apply(edit).unwrap_err().contains("forms"), "{when}: {name}");
        }
        assert_eq!((&session.plan, session.revision), (&plan, revision), "{when}");
        assert!(session.export(Some(&[0])).is_err(), "{when}: extract");
        assert!(crate::split::prepare_and_publish(session, folder.path(), std::ffi::OsStr::new("parts"), 1, |_, _| Ok(())).is_err(), "{when}: split");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0, "{when}: split left files");
        // A copy made from two files takes the pages and leaves the empty form behind.
        assert!(crate::combine::validate_sources(session, &plain).is_ok() && crate::combine::validate_sources(&plain, session).is_ok(), "{when}: combine");
        assert!(crate::combine::validate_insertion(session, &plain, 0).is_ok() && crate::combine::validate_insertion(&plain, session, 0).is_ok(), "{when}: insert");
        assert!(crate::combine::validate_replacement(session, &plain, 0, 1).is_ok() && crate::combine::validate_replacement(&plain, session, 0, 1).is_ok(), "{when}: replace");
    };
    let mut session = EditSession::new(bytes(&mut full_shell(true)), 6);
    check(&mut session, "before");
    let next = session.proposed_comment(Some((0, NOTE)), None, Some("Note")).unwrap(); session.commit_comments(next);
    check(&mut session, "after a comment");
    let mut reopened = EditSession::new(session.export(None).unwrap(), 6);
    assert_eq!(reopened.plan[0].notes.len(), 1);
    check(&mut reopened, "after reopening");
}

/// The parser keeps the last of two `/Fields`. A field named only by the first is an object of its own and is still
/// found by its type; a bare one with neither a type nor a widget is not.
#[test]
fn a_repeated_fields_key_does_not_hide_a_field() {
    let twice = |field: &str| {
        let objects = ["<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[4 0 R]/Fields[]>>>>", "<</Type/Pages/Kids[3 0 R]/Count 1>>", "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>", field];
        let (mut source, mut table) = ("%PDF-1.4\n".to_owned(), String::new());
        for (index, object) in objects.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", source.len());
            source += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
        }
        let start = source.len();
        source += &format!("xref\n0 5\n0000000000 65535 f \n{table}trailer\n<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n");
        crate::pdf_load::load(source.as_bytes()).unwrap()
    };
    let typed = twice("<</FT/Tx/T(a)>>");
    assert!(typed.catalog().unwrap().get(b"AcroForm").unwrap().as_dict().unwrap().get(b"Fields").unwrap().as_array().unwrap().is_empty(), "the parser keeps the last of the two");
    assert!(!is_empty_shell(&typed));
    assert!(is_empty_shell(&twice("<</T(a)>>")), "recorded: a field with no type and no widget is not seen");
}

/// F0-9: how many real files the rule opens. It reads the folder in `SM3_FORM_CENSUS_DIR` with the app's own loader and
/// prints counts only, never a file name or content.
#[test]
#[ignore = "reads a folder of real PDFs named by SM3_FORM_CENSUS_DIR; prints counts only"]
fn form_shell_census_real_files() {
    let folder = std::env::var("SM3_FORM_CENSUS_DIR").expect("set SM3_FORM_CENSUS_DIR");
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    let mut pending = vec![std::path::PathBuf::from(folder)];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let mut add = |label: &str| *counts.entry(label.to_owned()).or_default() += 1;
            let Ok(metadata) = entry.metadata() else { add("unreadable"); continue };
            if crate::comments::lockdown_tests::is_reparse_point(&metadata) { add("skipped: reparse point"); continue; }
            if metadata.is_dir() { pending.push(path); continue; }
            if !path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) { continue; }
            add("files");
            if metadata.len() > 512 * 1024 * 1024 { add("skipped: over 512 MiB"); continue; }
            let Ok(source) = crate::comments::lockdown_tests::read_bounded(&path, 512 * 1024 * 1024) else { add("unreadable"); continue };
            let Ok(document) = crate::pdf_load::load(&source) else { add("refused by the loader"); continue };
            let Ok(catalog) = document.catalog() else { add("no catalog"); continue };
            let Ok(form) = catalog.get(b"AcroForm") else { add("no form"); continue };
            add("form");
            if !is_empty_shell(&document) {
                add("form, not a shell");
                if !super::follow(&document, form).and_then(|form| form.as_dict().ok()).is_some_and(|form| super::says_empty(&document, form)) { add("not a shell: the form dictionary (F0-1)"); }
                if super::field_anywhere(&document) { add("not a shell: a field or widget somewhere (F0-2)"); }
                if !super::annotations_resolve(&document) { add("not a shell: a broken annotation (F0-3)"); }
                continue;
            }
            add("shell");
            let also: Vec<&str> = [(b"StructTreeRoot".as_slice(), "tags"), (b"PageLabels", "labels"), (b"Threads", "threads")].into_iter().filter(|(key, _)| catalog.has(key)).map(|(_, name)| name).collect();
            add(&format!("shell with {}", if also.is_empty() { "nothing else".to_owned() } else { also.join(" and ") }));
            if crate::signed_guard::is_signed(&document) { add("shell, signed"); }
            if crate::comments::read_owned(&document).is_ok() { add("shell, can be commented on"); }
        }
    }
    for (label, count) in counts { println!("{label}: {count}"); }
}
