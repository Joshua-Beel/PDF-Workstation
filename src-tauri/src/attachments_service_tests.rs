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
    // The tests share one service, and an open PDF whose folder is gone holds its file name everywhere (`is_open`).
    // Other tests leave "attachments-hostile.pdf" open and delete its folder, so the one closed here has its own name.
    let first = copied(folder.path(), "attachments.pdf"); let second = folder.path().join("closed-then-replaced.pdf");
    std::fs::copy(corpus("attachments-hostile.pdf"), &second).unwrap();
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
    assert!(refuse(info.revision, named("bomb.bin")).contains("too large to save"));
    assert!(refuse(info.revision, named("truncated.bin")).contains("damaged"));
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

fn encrypted(folder: &Path, name: &str, user_password: &str, permissions: Permissions) -> PathBuf { encrypted_then(folder, name, user_password, permissions, |_| ()) }

/// The ordinary fixture, encrypted, with `change` made to the encrypted document before it is written.
fn encrypted_then(folder: &Path, name: &str, user_password: &str, permissions: Permissions, change: impl FnOnce(&mut lopdf::Document)) -> PathBuf {
    encrypt(lopdf::Document::load(corpus("attachments.pdf")).unwrap(), folder, name, user_password, permissions, change)
}

fn encrypt(mut pdf: lopdf::Document, folder: &Path, name: &str, user_password: &str, permissions: Permissions, change: impl FnOnce(&mut lopdf::Document)) -> PathBuf {
    pdf.trailer.set("ID", vec![lopdf::Object::string_literal("attachment-test-id"), lopdf::Object::string_literal("attachment-test-id")]);
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V4 { document: &pdf, encrypt_metadata: true, crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]), stream_filter: b"StdCF".to_vec(), string_filter: b"StdCF".to_vec(), owner_password: "owner password", user_password, permissions }).unwrap();
    pdf.encrypt(&state).unwrap();
    change(&mut pdf);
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

/// Opens the file twice: as it is, and with its security lifted by the owner password.
fn both_ways(service: &PdfService, path: &Path) -> [(&'static str, DocumentInfo); 2] {
    let (opened, unlocked) = (open(service, path), open(service, path));
    block_on(service.owner_unlock(unlocked.id, unlocked.revision, "owner password".into())).unwrap();
    [("opened", opened), ("owner-unlocked", unlocked)]
}

#[test]
fn an_attachment_that_was_not_decrypted_is_refused_before_the_dialog() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    // 40 bytes is no AES ciphertext, so the PDF library keeps the bytes as they are and reports nothing.
    let path = encrypted_then(folder.path(), "partial.pdf", "", Permissions::all(), |pdf| {
        let notes = pdf.objects.values_mut().filter_map(|object| object.as_stream_mut().ok()).find(|stream| stream.dict.has_type(b"EmbeddedFile") && !stream.dict.has(b"Filter") && stream.content.len() == 32 && stream.dict.get(b"Params").and_then(|params| params.as_dict()).is_ok_and(|params| params.get(b"Size").and_then(|size| size.as_i64()).is_ok_and(|size| size == 13))).unwrap();
        notes.set_content(vec![0xA5; 40]);
    });
    for (label, info) in both_ways(&service, &path) {
        let items = list(&service, &info).unwrap().items;
        assert_eq!(items[0].name, "notes.txt");
        let output = folder.path().join("notes.txt");
        assert!(save(&service, &info, &items[0].id, &output).is_err_and(|error| error.contains("could not be decrypted")), "{label}"); assert!(!output.exists(), "{label}");
        assert!(items[0].unavailable.is_some_and(|reason| reason.contains("could not be decrypted")), "{label}");
        let table = folder.path().join(format!("{label}.csv"));
        save(&service, &info, &items[1].id, &table).unwrap();
        assert_eq!(std::fs::read(&table).unwrap(), b"a,b\n1,2\n".repeat(500), "{label}: a file whose checksum proves it still saves");
        if label == "owner-unlocked" { refuses_every_copy(&service, &info, folder.path(), "decrypted: \"notes.txt\". A copy"); }
    }
}

/// A copy is an ordinary PDF: nothing in it would show that one of its attachments is still scrambled.
fn refuses_every_copy(service: &PdfService, info: &DocumentInfo, folder: &Path, names: &str) {
    let before = std::fs::read_dir(folder).unwrap().count();
    let refused = |result: Result<(), String>, what: &str| { let error = result.expect_err(what).replace(['\u{2068}', '\u{2069}'], ""); assert!(error.contains("could not confirm") && error.contains(names), "{what}: {error}"); };
    refused(block_on(service.save_at(info.id, info.revision, None, folder.join("copy.pdf"))).map(drop), "Save a Copy");
    refused(block_on(service.split(info.id, info.revision, info.pages.len(), folder.join("split"))).map(drop), "Split");
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), before, "no copy, folder or temporary file is left");
}

#[test]
fn a_filled_form_copy_is_refused_when_an_attachment_may_be_scrambled() {
    for scrambled in [false, true] {
        let folder = tempfile::tempdir().unwrap(); let service = service();
        let mut pdf = lopdf::Document::load(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reportlab-plain-fields.pdf")).unwrap();
        let stream = pdf.add_object(lopdf::Stream::new(lopdf::dictionary! { "Type" => "EmbeddedFile", "Params" => lopdf::dictionary! { "Size" => 5 } }, b"plain".to_vec()).with_compression(false));
        let spec = lopdf::dictionary! { "Type" => "Filespec", "F" => lopdf::Object::string_literal("inside.txt"), "EF" => lopdf::dictionary! { "F" => stream } };
        pdf.catalog_mut().unwrap().set("Names", lopdf::dictionary! { "EmbeddedFiles" => lopdf::dictionary! { "Names" => vec![lopdf::Object::string_literal("inside.txt"), spec.into()] } });
        let path = encrypt(pdf, folder.path(), "form.pdf", "", Permissions::all(), |pdf| if scrambled { pdf.get_object_mut(stream).unwrap().as_stream_mut().unwrap().set_content(vec![0xA5; 40]); });
        let info = open(&service, &path);
        block_on(service.owner_unlock(info.id, info.revision, "owner password".into())).unwrap();
        let query = block_on(service.form_fields(info.id, info.revision)).unwrap(); assert_eq!(query.status, "supported", "{:?}", query.reason);
        let values = || vec![crate::forms::FieldValue::Text { field_id: query.fields[0].field_id.clone(), value: "Filled".into() }];
        let output = folder.path().join("filled.pdf");
        let check = block_on(service.check_form_copy(info.id, info.revision, values()));
        let filled = block_on(service.fill_form_copy(info.id, info.revision, values(), output.clone())).map(drop);
        if scrambled {
            for result in [check, filled] { assert!(result.unwrap_err().contains("decrypted: \"\u{2068}inside.txt\u{2069}\".")); }
            assert!(!output.exists());
        } else { check.unwrap(); filled.unwrap(); assert!(output.exists()); }
    }
}

#[test]
fn combined_inserted_and_replaced_copies_are_refused_when_an_attachment_may_be_scrambled() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let welcome = || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf");
    let other = open(&service, &welcome());
    for scrambled in [false, true] {
        let mut pdf = lopdf::Document::load(welcome()).unwrap();
        let stream = pdf.add_object(lopdf::Stream::new(lopdf::dictionary! { "Params" => lopdf::dictionary! { "Size" => 5 } }, b"plain".to_vec()).with_compression(false));
        // These copies already refuse a PDF whose catalog or pages hold attachments, so the information dictionary holds this one.
        let information = pdf.add_object(lopdf::dictionary! { "Custom" => lopdf::dictionary! { "Type" => "Filespec", "EF" => lopdf::dictionary! { "F" => stream } } });
        pdf.trailer.set("Info", information);
        let path = encrypt(pdf, folder.path(), &format!("{scrambled}.pdf"), "", Permissions::all(), |pdf| if scrambled { pdf.get_object_mut(stream).unwrap().as_stream_mut().unwrap().set_content(vec![0xA5; 40]); });
        let info = open(&service, &path);
        block_on(service.owner_unlock(info.id, info.revision, "owner password".into())).unwrap();
        let source = |info: &DocumentInfo| CombineSource { id: info.id, revision: info.revision };
        for (order, first, second) in [("first", &info, &other), ("second", &other, &info)] {
            let output = |kind: &str| folder.path().join(format!("{kind}-{order}-{scrambled}.pdf"));
            let results = [
                ("combine", block_on(service.combine(source(first), source(second), output("combine"))).map(drop)),
                ("insert", block_on(service.insert_pages_copy(source(first), source(second), 0, output("insert"))).map(drop)),
                ("replace", block_on(service.replace_pages_copy(source(first), source(second), 0, 1, output("replace"))).map(drop)),
            ];
            for (kind, result) in results {
                assert_eq!(output(kind).exists(), !scrambled, "{kind} {order}: {result:?}");
                assert_eq!(result.is_err_and(|error| error.contains("could not confirm were decrypted")), scrambled, "{kind} {order}");
            }
        }
    }
}

#[test]
fn a_copy_saved_after_an_owner_unlock_holds_readable_attachments() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let info = open(&service, &encrypted(folder.path(), "protected.pdf", "", Permissions::all()));
    block_on(service.owner_unlock(info.id, info.revision, "owner password".into())).unwrap();
    let copy = folder.path().join("copy.pdf");
    block_on(service.save_at(info.id, info.revision, None, copy.clone())).unwrap();
    let reopened = open(&service, &copy); let items = list(&service, &reopened).unwrap().items;
    for (index, expected) in [(0, b"Plain notes.\n".to_vec()), (1, b"a,b\n1,2\n".repeat(500))] {
        let output = folder.path().join(format!("{index}.txt"));
        save(&service, &reopened, &items[index].id, &output).unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), expected);
    }
}

#[test]
fn separately_encrypted_attachments_are_refused_even_after_an_owner_unlock() {
    let folder = tempfile::tempdir().unwrap(); let service = service();
    let path = encrypted_then(folder.path(), "eff.pdf", "", Permissions::all(), |pdf| {
        let id = pdf.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
        pdf.get_object_mut(id).unwrap().as_dict_mut().unwrap().set("EFFxx", lopdf::Object::Name(b"Identity".to_vec()));
    });
    let bytes = std::fs::read(&path).unwrap(); let at = bytes.windows(6).position(|window| window == b"/EFFxx").unwrap();
    for (name, key) in [("plain-key.pdf", b"/EFF  "), ("escaped-key.pdf", b"/E#46F")] {
        let mut bytes = bytes.clone(); bytes[at..at + 6].copy_from_slice(key);
        let path = folder.path().join(name); std::fs::write(&path, bytes).unwrap();
        for (label, info) in both_ways(&service, &path) {
            assert!(list(&service, &info).is_err_and(|error| error.contains("encrypts its attachments")), "{name} {label}");
            if label == "owner-unlocked" { refuses_every_copy(&service, &info, folder.path(), "\"notes.txt\", \"table.csv\", \"associated.xml\", \"pinned.txt\""); }
        }
    }
}
