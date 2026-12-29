//! Each refusal, brought about by a file that has the thing, in the words a person reads.

use super::{assemble, assemble_insertion, assemble_replacement, supported_shape, CopyOperation};
use crate::{editor::EditSession, page_label_edit::LabelOp};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use std::path::Path;

fn sample() -> Document { Document::load(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }

fn session(mut document: Document) -> EditSession {
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let pages = document.get_pages().len();
    EditSession::new(bytes, pages)
}

fn text(value: &str) -> Object { Object::string_literal(value) }

fn comment(kind: &str) -> Dictionary { dictionary! { "Type" => "Annot", "Subtype" => kind, "Rect" => vec![10.into(), 10.into(), 40.into(), 40.into()] } }

fn list(document: &mut Document, page: u32, comments: Vec<Object>) {
    let page = document.get_pages()[&page];
    document.get_dictionary_mut(page).unwrap().set("Annots", comments);
}

fn page(document: &Document, number: u32) -> ObjectId { document.get_pages()[&number] }

/// The refusal of a file on either side of every command, without the name of the side.
fn refusal(change: &dyn Fn(&mut Document)) -> String {
    let mut document = sample();
    change(&mut document);
    let (source, plain) = (session(document), session(sample()));
    let told = [
        assemble(&source, &plain).unwrap_err(), assemble(&plain, &source).unwrap_err(),
        assemble_insertion(&source, &plain, 1).unwrap_err(), assemble_insertion(&plain, &source, 1).unwrap_err(),
        assemble_replacement(&source, &plain, 0, 1).unwrap_err(), assemble_replacement(&plain, &source, 0, 1).unwrap_err(),
        super::inspect(&source, &plain, CopyOperation::Combine).map(|_| ()).unwrap_err(),
    ].map(|error| error.split_once(" PDF: ").unwrap().1.to_string());
    assert!(told.iter().all(|one| *one == told[0]), "{told:?}");
    told[0].clone()
}

fn catalog(key: &'static str, value: Object) -> String { refusal(&|document| document.catalog_mut().unwrap().set(key, value.clone())) }

fn on_page(key: &'static str, value: Object) -> String { refusal(&|document| { let page = page(document, 1); document.get_dictionary_mut(page).unwrap().set(key, value.clone()); }) }

/// Plain words: it says what the file has, what to do, that nothing changed, and no PDF name.
fn plain_words(told: &str, thing: &str) {
    assert!(told.contains(thing), "{thing}: {told}");
    assert!(told.ends_with("The source PDFs are unchanged."), "{told}");
    for technical in ["/", "feature", "catalog", "in this build", "preserve"] { assert!(!told.contains(technical), "{technical}: {told}"); }
    assert!(told.matches(". ").count() >= 2, "it says what to do: {told}");
}

#[test]
fn known_things_of_a_document_are_named_in_plain_words() {
    let tree = |key: &str, value: Object| -> Object { let mut names = Dictionary::new(); names.set(key, dictionary! { "Names" => vec![text("a"), value] }); names.into() };
    let entries = || Object::Dictionary(dictionary! { "Nums" => vec![0.into(), dictionary! { "S" => "r" }.into()] });
    for (key, value, thing) in [
        ("PageLabels", entries(), "page labels"),
        ("AcroForm", dictionary! { "Fields" => Vec::<Object>::new(), "XFA" => text("x") }.into(), "a form to fill in"),
        ("NeedsRendering", true.into(), "a form to fill in"),
        ("OCProperties", dictionary! { "OCGs" => Vec::<Object>::new() }.into(), "layers"),
        ("Names", tree("EmbeddedFiles", dictionary! { "F" => text("x") }.into()), "attached files"),
        ("AF", vec![dictionary! { "F" => text("x") }.into()].into(), "attached files"),
        ("Names", tree("JavaScript", dictionary! { "S" => "JavaScript", "JS" => text("x") }.into()), "scripts"),
        ("Names", tree("Dests", vec![Object::Null, "Fit".into()].into()), "named places"),
        ("Dests", Dictionary::new().into(), "named places"),
        ("StructTreeRoot", dictionary! { "Type" => "StructTreeRoot" }.into(), "accessibility tags"),
        ("Collection", Dictionary::new().into(), "PDF portfolio"),
        ("Threads", Vec::<Object>::new().into(), "article threads"),
        ("DSS", Dictionary::new().into(), "digital signatures"),
        ("Legal", Dictionary::new().into(), "digital signatures"),
        ("URI", dictionary! { "Base" => text("https://example.test/") }.into(), "base address"),
    ] { plain_words(&catalog(key, value), thing); }
}

#[test]
fn known_things_of_a_page_are_named_in_plain_words() {
    for (key, value, thing) in [
        ("AF", Object::Array(vec![dictionary! { "F" => text("x") }.into()]), "attached files"),
        ("B", Vec::<Object>::new().into(), "article threads"),
        ("Trans", dictionary! { "S" => "Wipe" }.into(), "slide show"),
        ("Dur", 3.into(), "slide show"),
        ("PresSteps", Dictionary::new().into(), "slide show"),
        ("VP", Vec::<Object>::new().into(), "measuring"),
    ] { plain_words(&on_page(key, value), thing); }
}

#[test]
fn what_is_not_known_gets_a_general_sentence_with_its_name_at_the_end() {
    for (told, name) in [
        (catalog("SMCustom", 1.into()), "(/SMCustom)"),
        (catalog("Names", dictionary! { "Odd" => 1 }.into()), "(/Names)"),
        (catalog("Names", dictionary! { "EmbeddedFiles" => dictionary! { "Names" => Vec::<Object>::new() } }.into()), "(/Names)"),
        (on_page("SMPage", 1.into()), "(/SMPage)"),
        (refusal(&|document| { let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap(); document.get_dictionary_mut(root).unwrap().set("SMTree", 1); }), "(/SMTree)"),
        // A name out of the file is cut, and cannot bring other text along.
        (refusal(&|document| document.catalog_mut().unwrap().set("A b\n\u{202e}".to_owned() + &"x".repeat(200), 1)), &format!("(/A?b????{}...)", "x".repeat(33))),
    ] {
        assert!(told.starts_with("This file has ") && told.contains("does not know") && told.contains("The source PDFs are unchanged.") && told.ends_with(name), "{told}");
        assert_eq!(told.matches('/').count(), 1, "{told}");
    }
}

#[test]
fn a_known_thing_is_named_before_an_unknown_one_and_page_labels_last() {
    let told = refusal(&|document| {
        let catalog = document.catalog_mut().unwrap();
        catalog.set("SMCustom", 1); catalog.set("PageLabels", Dictionary::new()); catalog.set("OCProperties", Dictionary::new());
    });
    plain_words(&told, "layers");
    let told = refusal(&|document| { let catalog = document.catalog_mut().unwrap(); catalog.set("SMCustom", 1); catalog.set("PageLabels", Dictionary::new()); });
    plain_words(&told, "page labels");
}

#[test]
fn refusals_about_comments_are_in_plain_words() {
    let with = |comment: Dictionary| refusal(&move |document| { let id = document.add_object(comment.clone()); list(document, 1, vec![id.into()]); });
    plain_words(&with(comment("Widget")), "a form to fill in");
    plain_words(&with(comment("FileAttachment")), "attached files");
    let mut held = comment("Text"); held.set("AF", vec![dictionary! { "F" => text("x") }.into()]);
    plain_words(&with(held), "attached files");
    let mut held = comment("Stamp"); held.set("AP", dictionary! { "N" => dictionary! { "S" => "JavaScript", "JS" => text("x") } });
    plain_words(&with(held), "a comment that holds something");
    let mut broken = comment("Text"); broken.set("IRT", 4);
    plain_words(&with(broken), "damaged list of comments");
    plain_words(&on_page("Annots", Dictionary::new().into()), "damaged list of comments");
    plain_words(&refusal(&|document| list(document, 1, vec![4.into()])), "damaged list of comments");
    plain_words(&refusal(&|document| { let id = document.add_object(comment("Text")); list(document, 1, vec![id.into()]); list(document, 2, vec![id.into()]); }), "a comment that is on more than one page");
    plain_words(&refusal(&|document| {
        let there = document.add_object(comment("Text"));
        let mut here = comment("Text"); here.set("IRT", there);
        let here = document.add_object(here);
        list(document, 1, vec![here.into()]); list(document, 2, vec![there.into()]);
    }), "tied to another page");
    plain_words(&refusal(&|document| {
        let id = document.add_object(comment("Text"));
        list(document, 1, vec![id.into()]);
        let first = page(document, 1);
        let mut resources = super::inherited(document, first, b"Resources").unwrap().unwrap().as_dict().unwrap().clone();
        resources.set("Properties", dictionary! { "Odd" => dictionary! { "Held" => id } });
        document.get_dictionary_mut(first).unwrap().set("Resources", resources);
    }), "a comment that another part of the file uses");
}

#[test]
fn refusals_about_the_page_list_are_in_plain_words() {
    let root = |document: &Document| document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
    let shape = |change: &dyn Fn(&mut Document)| { let mut document = sample(); change(&mut document); supported_shape(&document).unwrap_err() };
    plain_words(&shape(&|document| { let root = root(document); document.get_dictionary_mut(root).unwrap().set("Count", 5); }), "damaged list of pages");
    plain_words(&shape(&|document| { let root = root(document); document.get_dictionary_mut(root).unwrap().set("Kids", vec![Object::Reference(root)]); }), "damaged list of pages");
    plain_words(&shape(&|document| { let first = page(document, 1); document.get_dictionary_mut(first).unwrap().remove(b"Parent"); }), "damaged list of pages");
    plain_words(&shape(&|document| { let first = page(document, 1); document.get_dictionary_mut(first).unwrap().set("Type", "Odd"); }), "damaged list of pages");
    plain_words(&refusal(&|document| {
        let (first, second) = (page(document, 1), page(document, 2));
        let mut resources = super::inherited(document, first, b"Resources").unwrap().unwrap().as_dict().unwrap().clone();
        resources.set("Odd", second);
        document.get_dictionary_mut(first).unwrap().set("Resources", resources);
    }), "points back to a page");
    let mut document = sample(); document.version = "9.9".into();
    plain_words(&super::version(&document).unwrap_err(), "PDF version");
}

/// The Attachments panel is named as the way out only where it lists the file.
#[test]
fn attached_files_are_sent_to_the_panel_only_when_it_lists_them() {
    let specification = |document: &mut Document| -> Object {
        let file = document.add_object(lopdf::Stream::new(dictionary! { "Type" => "EmbeddedFile" }, b"words".to_vec()));
        document.add_object(dictionary! { "Type" => "Filespec", "F" => text("a.txt"), "EF" => dictionary! { "F" => file } }).into()
    };
    let on_comment = |document: &mut Document, kind: &str, key: &str| {
        let file = specification(document);
        let mut holder = comment(kind); holder.set(key, if key == "AF" { vec![file].into() } else { file });
        let id = document.add_object(holder);
        list(document, 1, vec![id.into()]);
    };
    let cases: [(&str, bool, &dyn Fn(&mut Document)); 5] = [
        ("the list of names", true, &|document| { let file = specification(document); document.catalog_mut().unwrap().set("Names", dictionary! { "EmbeddedFiles" => dictionary! { "Names" => vec![text("a.txt"), file] } }); }),
        ("the document", true, &|document| { let file = specification(document); document.catalog_mut().unwrap().set("AF", vec![file]); }),
        ("an attachment comment", true, &|document| on_comment(document, "FileAttachment", "FS")),
        ("a page", false, &|document| { let file = specification(document); let page = page(document, 1); document.get_dictionary_mut(page).unwrap().set("AF", vec![file]); }),
        ("an ordinary comment", false, &|document| on_comment(document, "Text", "AF")),
    ];
    for (place, listed, change) in cases {
        let mut document = sample(); change(&mut document);
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        assert_eq!(crate::attachments::SessionAttachments::default().list(&bytes).unwrap().items.len(), usize::from(listed), "{place}");
        let told = refusal(change);
        plain_words(&told, "attached files");
        assert_eq!((told.contains("with Attachments in the Pages panel"), told.contains("does not list these")), (listed, !listed), "{place}: {told}");
    }
}

/// The way out that the page-label sentence names: delete every range, save a copy, use the copy.
#[test]
fn a_copy_without_its_page_labels_is_accepted() {
    let mut document = sample();
    document.catalog_mut().unwrap().set("PageLabels", dictionary! { "Nums" => vec![0.into(), dictionary! { "S" => "r" }.into(), 2.into(), dictionary! { "S" => "D", "P" => text("A-") }.into()] });
    let (mut labelled, plain) = (session(document), session(sample()));
    plain_words(&assemble(&labelled, &plain).unwrap_err(), "Page labels");
    for start_page in [2, 0] { let version = labelled.label_view().version; labelled.label_edit(version, LabelOp::Delete { start_page }).unwrap(); }
    let copy = EditSession::new(labelled.export(None).unwrap(), 6);
    assert!(assemble(&copy, &plain).is_ok() && assemble(&plain, &copy).is_ok());
}
