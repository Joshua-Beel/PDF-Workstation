//! Commenting on an empty form shell through the worker, as the app does it: comment, save, reopen, comment again.
use super::*;
use lopdf::dictionary;
use std::path::Path;

fn ask<T>(service: &PdfService, request: impl FnOnce(Reply<T>) -> Request) -> Result<T, String> {
    let (reply, receiver) = oneshot::channel();
    service.sender.send(request(reply)).map_err(|error| error.to_string())?;
    receiver.blocking_recv().map_err(|error| error.to_string())?
}
fn open(service: &PdfService, path: &Path) -> DocumentInfo { ask(service, |reply| Request::Open(path.to_path_buf(), reply)).map(ReplyLease::accept).unwrap() }
fn area(x: f64) -> CropRect { CropRect { x, y: 0.1, width: 0.1, height: 0.1 } }
fn comment(service: &PdfService, info: &DocumentInfo, text: &str, x: f64) -> DocumentInfo { ask(service, |reply| Request::Comment(info.id, info.revision, CommentMutation::Create(0, area(x), text.into()), reply)).unwrap() }
fn listed(service: &PdfService, info: &DocumentInfo) -> Vec<String> {
    let list = ask(service, |reply| Request::Annotations(info.id, info.revision, reply)).unwrap();
    assert_eq!(list.status, "supported", "{:?}", list.reason);
    list.annotations.iter().map(|note| note.contents.clone().unwrap_or_default()).collect()
}
fn form(path: &Path) -> lopdf::Object { let document = lopdf::Document::load(path).unwrap(); let form = document.catalog().unwrap().get(b"AcroForm").unwrap(); document.dereference(form).unwrap().1.clone() }

#[test]
fn a_form_shell_is_commented_saved_reopened_and_commented_again() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let service = PdfService::start(root.join("resources/pdfium/bin/pdfium.dll"));
    let folder = tempfile::tempdir().unwrap();
    let (source, first, second) = (folder.path().join("shell.pdf"), folder.path().join("first.pdf"), folder.path().join("second.pdf"));
    let mut document = lopdf::Document::load(root.join("resources/welcome.pdf")).unwrap();
    let shell = document.add_object(dictionary! { "Fields" => Vec::<lopdf::Object>::new(), "DA" => lopdf::Object::string_literal("/Helv 0 Tf 0 g"), "NeedAppearances" => true });
    document.catalog_mut().unwrap().set("AcroForm", shell);
    document.save(&source).unwrap();
    let original = std::fs::read(&source).unwrap();

    let info = open(&service, &source);
    let fields = ask(&service, |reply| Request::FormFields(info.id, info.revision, reply)).unwrap();
    assert_eq!((fields.status, fields.fields.len()), ("supported", 0), "{:?}", fields.reason);
    let blank = ask(&service, |reply| Request::Render(info.id, 0, 300, reply)).unwrap();
    let info = comment(&service, &info, "First", 0.1);
    assert_ne!(ask(&service, |reply| Request::Render(info.id, 0, 300, reply)).unwrap(), blank, "the note is drawn");
    ask(&service, |reply| Request::Save(info.id, None, first.clone(), reply)).unwrap();

    let reopened = open(&service, &first);
    assert_eq!(listed(&service, &reopened), ["First"]);
    let again = comment(&service, &reopened, "Second", 0.4);
    assert_eq!(listed(&service, &again), ["First", "Second"]);
    ask(&service, |reply| Request::Save(again.id, None, second.clone(), reply)).unwrap();

    let last = open(&service, &second);
    assert_eq!(listed(&service, &last), ["First", "Second"]);
    assert!(ask(&service, |reply| Request::Edit(last.id, PageEdit::Delete { pages: vec![1] }, reply)).is_err(), "page edits stay refused");
    assert_eq!((form(&first), form(&second)), (form(&source), form(&source)));
    assert_eq!(std::fs::read(&source).unwrap(), original);
}

/// The Comments panel's note: the list says whether the PDF is tagged. A tagged one is commented, saved and reopened.
#[test]
fn the_annotation_list_says_whether_the_pdf_is_tagged() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let service = PdfService::start(root.join("resources/pdfium/bin/pdfium.dll"));
    let folder = tempfile::tempdir().unwrap();
    let (source, copy) = (folder.path().join("tagged.pdf"), folder.path().join("copy.pdf"));
    let flag = |info: &DocumentInfo| { let list = serde_json::to_value(ask(&service, |reply| Request::Annotations(info.id, info.revision, reply)).unwrap()).unwrap(); (list["status"].as_str().unwrap().to_owned(), list["tagged"].as_bool()) };
    assert_eq!(flag(&open(&service, &root.join("resources/welcome.pdf"))), ("supported".into(), Some(false)));
    let mut document = lopdf::Document::load(root.join("resources/welcome.pdf")).unwrap();
    let tree = document.add_object(dictionary! { "Type" => "StructTreeRoot" });
    document.catalog_mut().unwrap().set("StructTreeRoot", tree);
    document.save(&source).unwrap();
    let info = open(&service, &source);
    assert_eq!(flag(&info), ("supported".into(), Some(true)));
    let info = comment(&service, &info, "On a tagged PDF", 0.1);
    ask(&service, |reply| Request::Save(info.id, None, copy.clone(), reply)).unwrap();
    let reopened = open(&service, &copy);
    assert_eq!(listed(&service, &reopened), ["On a tagged PDF"]);
    assert_eq!(flag(&reopened), ("supported".into(), Some(true)));
}
