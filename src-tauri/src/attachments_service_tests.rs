use super::*;
use crate::attachments::{AttachmentList, AttachmentReceipt};
use lopdf::{encryption::crypt_filters::{Aes128CryptFilter, CryptFilter}, Permissions};
use std::{cell::Cell, collections::BTreeMap, path::Path};
use tauri::async_runtime::block_on;

fn service() -> PdfService { PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll")) }
fn corpus(name: &str) -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../test-corpus").join(name) }
fn copied(folder: &Path, name: &str) -> PathBuf { let path = folder.join(name); std::fs::copy(corpus(name), &path).unwrap(); path }
fn open(service: &PdfService, path: &Path) -> DocumentInfo { block_on(service.open(path.to_owned())).unwrap() }
fn list(service: &PdfService, info: &DocumentInfo) -> Result<AttachmentList, String> { block_on(service.attachments(info.id, info.revision)) }
fn save(service: &PdfService, info: &DocumentInfo, id: &str, path: &Path) -> Result<Option<AttachmentReceipt>, String> { block_on(service.save_attachment_via(info.id, info.revision, id.to_owned(), |_| async { Ok(Some(path.to_owned())) })) }

#[test]
fn lists_and_saves_through_the_dialog_without_touching_the_pdf() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let path = copied(folder.path(), "attachments.pdf"); let source = std::fs::read(&path).unwrap();
    let info = open(&service, &path);
    let items = list(&service, &info).unwrap().items;
    assert_eq!(items.iter().map(|item| (item.name.as_str(), item.page)).collect::<Vec<_>>(), [("notes.txt", None), ("table.csv", None), ("associated.xml", None), ("pinned.txt", Some(1))]);

    let output = folder.path().join("chosen.txt"); let suggested = Cell::new(String::new());
    let receipt = block_on(service.save_attachment_via(info.id, info.revision, items[0].id.clone(), |name| { suggested.set(name); async { Ok(Some(output.clone())) } })).unwrap().unwrap();
    assert_eq!(suggested.take(), "notes.txt");
    assert_eq!((receipt.file_name.as_str(), receipt.bytes, receipt.marked), ("chosen.txt", 13, true));
    assert_eq!(std::fs::read(&output).unwrap(), b"Plain notes.\n");
    assert_eq!(std::fs::read(folder.path().join("chosen.txt:Zone.Identifier")).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");

    assert_eq!(block_on(service.save_attachment_via(info.id, info.revision, items[0].id.clone(), |_| async { Ok(None) })).unwrap(), None, "a cancelled dialog saves nothing");
    assert_eq!(std::fs::read(&path).unwrap(), source);
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
}

#[test]
fn refuses_every_open_pdf_and_leaves_it_alone() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let first = copied(folder.path(), "attachments.pdf"); let second = copied(folder.path(), "attachments-hostile.pdf");
    let info = open(&service, &first); let other = open(&service, &second);
    let id = list(&service, &info).unwrap().items[0].id.clone();
    for path in [&first, &second] {
        let before = std::fs::read(path).unwrap();
        assert!(save(&service, &info, &id, path).unwrap_err().contains("open in PDF Workstation"));
        assert_eq!(std::fs::read(path).unwrap(), before);
    }
    block_on(service.close(other.id)).unwrap();
    assert!(save(&service, &info, &id, &second).unwrap().is_some(), "once closed, the dialog's confirmation is enough");
}

#[test]
fn refusals_come_before_the_dialog_and_edits_during_it_stop_the_save() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let info = open(&service, &copied(folder.path(), "attachments-hostile.pdf"));
    let items = list(&service, &info).unwrap().items;
    let refuse = |revision: u64, id: String| block_on(service.save_attachment_via(info.id, revision, id, |_| async { panic!("no dialog after a refusal") })).unwrap_err();
    let named = |name: &str| items.iter().find(|item| item.name == name).unwrap().id.clone();
    assert!(refuse(info.revision, named("remote.txt")).contains("not stored in the PDF"));
    assert!(refuse(info.revision, named("unknown-filter.bin")).contains("cannot read"));
    assert!(refuse(info.revision, "no-such-row".into()).contains("no longer available"));
    assert!(refuse(info.revision + 1, named("same.txt")).contains("changed"));

    let output = folder.path().join("late.txt");
    let result = block_on(service.save_attachment_via(info.id, info.revision, named("same.txt"), |_| async { service.edit(info.id, PageEdit::Rotate { pages: vec![0], clockwise: true }, 0).await?; Ok(Some(output.clone())) }));
    assert!(result.unwrap_err().contains("changed")); assert!(!output.exists());

    block_on(service.close(info.id)).unwrap();
    assert!(list(&service, &info).unwrap_err().contains("closed"));
    assert!(refuse(info.revision, named("same.txt")).contains("closed"));
}

#[test]
fn annotation_rows_follow_page_edits() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let info = open(&service, &copied(folder.path(), "attachments.pdf"));
    let pinned = |info: &DocumentInfo| list(&service, info).unwrap().items.into_iter().find(|item| item.annotation).map(|item| item.page);
    assert_eq!(pinned(&info), Some(Some(1)));
    let moved = block_on(service.edit(info.id, PageEdit::Move { from: 1, to: 0 }, 0)).unwrap();
    assert_eq!(pinned(&moved), Some(Some(0)));
    // Deleting pages of such a file is refused, so no listed attachment can lose its page yet.
    assert!(block_on(service.edit(info.id, PageEdit::Delete { pages: vec![0] }, 0)).is_err());
    assert_eq!(pinned(&moved), Some(Some(0)));
}

fn encrypted(folder: &Path, name: &str, user_password: &str, permissions: Permissions) -> PathBuf {
    let mut pdf = lopdf::Document::load(corpus("attachments.pdf")).unwrap();
    pdf.trailer.set("ID", vec![lopdf::Object::string_literal("attachment-test-id"), lopdf::Object::string_literal("attachment-test-id")]);
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V4 { document: &pdf, encrypt_metadata: true, crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]), stream_filter: b"StdCF".to_vec(), string_filter: b"StdCF".to_vec(), owner_password: "owner password", user_password, permissions }).unwrap();
    pdf.encrypt(&state).unwrap();
    let path = folder.join(name); pdf.save(&path).unwrap(); path
}

#[test]
fn encrypted_pdfs_follow_the_extraction_permission() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let allowed = open(&service, &encrypted(folder.path(), "allowed.pdf", "", Permissions::all()));
    let items = list(&service, &allowed).unwrap().items;
    assert_eq!(items[1].name, "table.csv");
    let output = folder.path().join("table.csv");
    save(&service, &allowed, &items[1].id, &output).unwrap();
    assert_eq!(std::fs::read(&output).unwrap(), b"a,b\n1,2\n".repeat(500), "the saved bytes are decrypted");

    let denied = open(&service, &encrypted(folder.path(), "denied.pdf", "", Permissions::all() - Permissions::COPYABLE));
    assert!(list(&service, &denied).unwrap_err().contains("does not allow"));
    assert!(save(&service, &denied, &items[1].id, &folder.path().join("no.csv")).unwrap_err().contains("does not allow"));
    assert!(!folder.path().join("no.csv").exists());
}

#[test]
fn a_pdf_opened_with_a_password_says_why_attachments_are_unavailable() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let path = encrypted(folder.path(), "locked.pdf", "user password", Permissions::all());
    let OpenResult::PasswordRequired { request_id, .. } = block_on(service.begin_open(path)).unwrap() else { panic!("expected a password request") };
    let OpenResult::Opened { document, .. } = block_on(service.unlock(request_id, "user password".into())).unwrap() else { panic!("expected the document to open") };
    assert!(list(&service, &document).unwrap_err().contains("needs a password to open"));
}
