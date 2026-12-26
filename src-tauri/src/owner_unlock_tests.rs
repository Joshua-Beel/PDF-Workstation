use super::*;
use crate::service::{OpenResult, PdfService};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::{EncryptionState, EncryptionVersion, Permissions};
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::{Arc, Mutex, MutexGuard}};

static SERVICE_TESTS: Mutex<()> = Mutex::new(());
fn serial() -> MutexGuard<'static, ()> { SERVICE_TESTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) }

#[derive(Clone, Copy, Debug, PartialEq)]
enum Flavor { R2, R3, R4, R6 }
const FLAVORS: [Flavor; 4] = [Flavor::R2, Flavor::R3, Flavor::R4, Flavor::R6];
const OWNER: &str = "owner pw";

impl Flavor {
    fn revision(self) -> i64 { match self { Flavor::R2 => 2, Flavor::R3 => 3, Flavor::R4 => 4, Flavor::R6 => 6 } }
}

fn root() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn plain() -> Vec<u8> { std::fs::read(root().join("resources/welcome.pdf")).unwrap() }

/// The welcome PDF encrypted by the given revision with distinct user and owner passwords and copying/editing denied.
fn encrypted(flavor: Flavor, user: &str, owner: &str) -> Vec<u8> {
    let mut pdf = lopdf::Document::load_mem(&plain()).unwrap();
    pdf.trailer.set("ID", vec![lopdf::Object::string_literal("owner-unlock-id"), lopdf::Object::string_literal("owner-unlock-id")]);
    let permissions = Permissions::PRINTABLE;
    let key = [0x42u8; 32];
    let encryption = match flavor {
        Flavor::R2 => EncryptionVersion::V1 { document: &pdf, owner_password: owner, user_password: user, permissions },
        Flavor::R3 => EncryptionVersion::V2 { document: &pdf, owner_password: owner, user_password: user, key_length: 128, permissions },
        Flavor::R4 => {
            let filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
            EncryptionVersion::V4 { document: &pdf, encrypt_metadata: true, crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]), stream_filter: b"StdCF".to_vec(), string_filter: b"StdCF".to_vec(), owner_password: owner, user_password: user, permissions }
        }
        Flavor::R6 => {
            let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
            EncryptionVersion::V5 { encrypt_metadata: true, crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]), file_encryption_key: &key, stream_filter: b"StdCF".to_vec(), string_filter: b"StdCF".to_vec(), owner_password: owner, user_password: user, permissions }
        }
    };
    let state = EncryptionState::try_from(encryption).unwrap();
    pdf.encrypt(&state).unwrap();
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    // The fixture really is the revision it claims to be and really restricts copying.
    let check = lopdf::Document::load_mem(&bytes).unwrap();
    let dictionary_revision = check.encryption_state.as_ref().map(|state| state.revision()).or_else(|| check.get_encrypted().ok().and_then(|dictionary| dictionary.get(b"R").ok()?.as_i64().ok()));
    assert_eq!(dictionary_revision, Some(flavor.revision()), "{flavor:?} fixture has the wrong /R");
    bytes
}

fn contents(document: &lopdf::Document) -> Vec<Vec<u8>> {
    document.get_pages().values().map(|id| document.get_page_content(*id)).collect()
}

#[test]
fn user_password_recovery_returns_the_padded_user_password() {
    for flavor in [Flavor::R2, Flavor::R3] {
        let source = encrypted(flavor, "reader", OWNER);
        let document = lopdf::Document::load_mem(&source).unwrap();
        let dictionary = document.get_encrypted().unwrap();
        let owner_value = dictionary.get(b"O").unwrap().as_str().unwrap();
        let recovered = user_password_from_owner(OWNER.as_bytes(), owner_value, flavor.revision(), key_bytes(dictionary, flavor.revision()).unwrap());
        let mut expected = b"reader".to_vec();
        expected.extend_from_slice(&PAD[..26]);
        assert_eq!(recovered, expected, "{flavor:?}");
        assert_ne!(user_password_from_owner(b"wrong", owner_value, flavor.revision(), key_bytes(dictionary, flavor.revision()).unwrap()), expected, "{flavor:?}");
    }
}

#[test]
fn rc4_matches_the_published_test_vectors() {
    assert_eq!(rc4(b"Key", b"Plaintext"), [0xBB, 0xF3, 0x16, 0xE8, 0xD9, 0x40, 0xAF, 0x0A, 0xD3]);
    assert_eq!(rc4(b"Wiki", b"pedia"), [0x10, 0x21, 0xBF, 0x04, 0x20]);
    assert_eq!(rc4(b"Secret", b"Attack at dawn"), [0x45, 0xA0, 0x1F, 0x64, 0x5F, 0xC3, 0x5B, 0x38, 0x35, 0x52, 0x54, 0x4B, 0x9B, 0xF5]);
}

#[test]
fn the_owner_password_removes_security_for_every_revision_and_keeps_the_pages() {
    let original = contents(&lopdf::Document::load_mem(&plain()).unwrap());
    for flavor in FLAVORS {
        for user in ["", "reader"] {
            let source = encrypted(flavor, user, OWNER);
            let (output, _) = remove_security(&source, OWNER).unwrap_or_else(|error| panic!("{flavor:?} user {user:?}: {error}"));
            assert!(!output.windows(8).any(|window| window == b"/Encrypt"), "{flavor:?} user {user:?} still names /Encrypt");
            let document = lopdf::Document::load_mem(&output).unwrap();
            assert!(!document.is_encrypted() && document.encryption_state.is_none());
            assert_eq!(contents(&document), original, "{flavor:?} user {user:?} changed the page content");
        }
    }
}

/// The unlock is the first real read of a locked file, so the limits for opening a file apply to it. They also apply
/// to its second reading of a file that opened without a password.
#[test]
fn a_locked_file_over_the_limits_is_not_unlocked() {
    for (flavor, user) in FLAVORS.into_iter().flat_map(|flavor| [(flavor, "limit user"), (flavor, "")]) {
        let bytes = [encrypted(flavor, user, OWNER), b"% over the limits\n".to_vec()].concat();
        let held = crate::load_budget::lowered::over_the_limit(&bytes);
        let refused = remove_security(&bytes, OWNER).unwrap_err();
        assert!(refused.contains("too much memory"), "{flavor:?} user {user:?}: {refused}");
        drop(held);
        assert!(remove_security(&bytes, OWNER).is_ok(), "{flavor:?} user {user:?}");
    }
}

#[test]
fn a_wrong_password_the_user_password_and_near_misses_are_refused() {
    for flavor in FLAVORS {
        for user in ["", "reader"] {
            let source = encrypted(flavor, user, OWNER);
            let mut refused = vec!["wrong", "owner", "OWNER PW", "owner pw ", " owner pw", "x"];
            if !user.is_empty() { refused.push(user); }
            for password in refused {
                assert_eq!(remove_security(&source, password), Err(INCORRECT.to_owned()), "{flavor:?} user {user:?} accepted {password:?}");
            }
        }
    }
}

#[test]
fn the_user_password_is_the_owner_password_only_when_they_are_the_same() {
    for flavor in FLAVORS {
        let source = encrypted(flavor, "same", "same");
        assert!(remove_security(&source, "same").is_ok(), "{flavor:?}");
        assert_eq!(remove_security(&source, "other"), Err(INCORRECT.to_owned()), "{flavor:?}");
    }
}

#[test]
fn long_and_non_ascii_owner_passwords_work() {
    let long = "an owner password that is longer than thirty-two bytes";
    let accented = "p\u{e4}ssw\u{f6}rd \u{e9}";
    for flavor in FLAVORS {
        for (user, owner) in [("reader", long), ("", long), ("reader", accented), ("", accented)] {
            let source = encrypted(flavor, user, owner);
            assert!(remove_security(&source, owner).is_ok(), "{flavor:?} {owner:?}");
            assert_eq!(remove_security(&source, "p\u{e4}ssw\u{f6}rd"), Err(INCORRECT.to_owned()), "{flavor:?} {owner:?}");
        }
    }
}

#[test]
fn a_non_ascii_user_password_is_refused_on_the_legacy_handlers_rather_than_decrypted_wrongly() {
    let accented = "p\u{e4}ssw\u{f6}rd";
    for flavor in [Flavor::R2, Flavor::R3, Flavor::R4] {
        assert_eq!(remove_security(&encrypted(flavor, accented, OWNER), OWNER), Err(NON_ASCII_USER_PASSWORD.to_owned()), "{flavor:?}");
        assert_eq!(remove_security(&encrypted(flavor, accented, OWNER), "wrong"), Err(INCORRECT.to_owned()), "{flavor:?}");
    }
    let (output, _) = remove_security(&encrypted(Flavor::R6, accented, OWNER), OWNER).unwrap();
    assert_eq!(contents(&lopdf::Document::load_mem(&output).unwrap()), contents(&lopdf::Document::load_mem(&plain()).unwrap()));
}

#[test]
fn the_ascii_user_password_is_read_out_of_the_padded_bytes() {
    let padded = |password: &[u8]| { let mut bytes = password.to_vec(); bytes.extend_from_slice(&PAD[..32 - password.len()]); bytes };
    assert_eq!(ascii_user_password(&padded(b"reader")).as_deref(), Some("reader"));
    assert_eq!(ascii_user_password(&padded(b"")).as_deref(), Some(""));
    assert_eq!(ascii_user_password(&padded(b"(")).as_deref(), Some("("));
    assert_eq!(ascii_user_password(&[b'k'; 32]).as_deref(), Some("kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk"));
    assert_eq!(ascii_user_password(&padded(b"p\xe4ss")), None);
    assert_eq!(ascii_user_password(&padded(b"a\x01b")), None);
    assert_eq!(ascii_user_password(&[b'k'; 31]), None);
    assert_eq!(ascii_user_password(&[0x80; 32]), None);
}

#[test]
fn unprotected_empty_nul_and_oversized_passwords_are_refused_before_any_work() {
    assert_eq!(remove_security(&plain(), "anything"), Err(NOT_PROTECTED.to_owned()));
    let source = encrypted(Flavor::R3, "reader", OWNER);
    assert_eq!(remove_security(&source, ""), Err(EMPTY.to_owned()));
    assert!(remove_security(&source, "owner\0pw").unwrap_err().contains("null"));
    assert!(remove_security(&source, &"x".repeat(MAX_PASSWORD_BYTES + 1)).unwrap_err().contains("1 KiB"));
    assert!(remove_security(&source, &"x".repeat(MAX_PASSWORD_BYTES)).is_err());
}

fn json(value: &impl serde::Serialize) -> serde_json::Value { serde_json::to_value(value).unwrap() }
fn id_and_revision(info: &serde_json::Value) -> (u64, u64) { (info["id"].as_u64().unwrap(), info["revision"].as_u64().unwrap()) }

fn open(service: &PdfService, path: &Path, user: &str) -> serde_json::Value {
    match tauri::async_runtime::block_on(service.begin_open(path.to_path_buf())).unwrap() {
        OpenResult::Opened { document, .. } => json(&document),
        OpenResult::PasswordRequired { request_id, .. } => {
            assert!(!user.is_empty(), "an empty user password must open without a prompt");
            match tauri::async_runtime::block_on(service.unlock(request_id, user.into())).unwrap() {
                OpenResult::Opened { document, .. } => json(&document),
                OpenResult::PasswordRequired { .. } => panic!("the user password was refused"),
            }
        }
    }
}

fn start() -> PdfService { PdfService::start(root().join("resources/pdfium/bin/pdfium.dll")) }
fn block<T>(future: impl std::future::Future<Output = T>) -> T { tauri::async_runtime::block_on(future) }

#[test]
fn service_lifts_restrictions_then_saves_an_unencrypted_copy_with_the_text_intact() {
    let _serial = serial();
    let service = start();
    let folder = tempfile::tempdir().unwrap();
    let baseline = folder.path().join("plain.pdf");
    std::fs::write(&baseline, plain()).unwrap();
    let plain_info = open(&service, &baseline, "");
    let (plain_id, plain_revision) = id_and_revision(&plain_info);
    let expected_text = block(service.text(plain_id, 0, plain_revision)).unwrap();
    assert!(!expected_text.trim().is_empty());
    for flavor in FLAVORS {
        for user in ["", "reader"] {
            let label = format!("{flavor:?} user {user:?}");
            let path = folder.path().join(format!("{flavor:?}-{}.pdf", if user.is_empty() { "open" } else { "locked" }));
            let source = encrypted(flavor, user, OWNER);
            std::fs::write(&path, &source).unwrap();
            let info = open(&service, &path, user);
            let (id, revision) = id_and_revision(&info);

            assert!(block(service.text(id, 0, revision)).is_err(), "{label}: copying must be denied before the unlock");
            assert_ne!(block(service.properties(id, revision)).unwrap().security.encrypted, Some(false), "{label}");
            let denied = folder.path().join("denied.pdf");
            assert!(block(service.save_at(id, revision, None, denied.clone())).is_err(), "{label}: a restricted document must not save");
            assert!(!denied.exists());

            // Wrong passwords, the user password and a stale revision change nothing.
            let mut wrong = vec!["wrong".to_owned(), String::new()];
            if !user.is_empty() { wrong.push(user.to_owned()); }
            for password in wrong {
                let error = block(service.owner_unlock(id, revision, password.clone())).unwrap_err();
                assert!(error == INCORRECT || error == EMPTY, "{label} {password:?}: {error}");
                assert!(block(service.text(id, 0, revision)).is_err(), "{label}: {password:?} lifted a restriction");
            }
            assert!(block(service.owner_unlock(id, revision + 1, OWNER.into())).unwrap_err().contains("changed"), "{label}");
            assert!(block(service.owner_unlock(id, revision, "x".repeat(MAX_PASSWORD_BYTES + 1))).unwrap_err().contains("1 KiB"), "{label}");
            assert!(block(service.text(id, 0, revision)).is_err(), "{label}");

            block(service.owner_unlock(id, revision, OWNER.into())).unwrap_or_else(|error| panic!("{label}: {error}"));
            assert_eq!(block(service.text(id, 0, revision)).unwrap(), expected_text, "{label}: text after the unlock");
            let properties = block(service.properties(id, revision)).unwrap();
            assert_eq!(properties.security.encrypted, Some(false), "{label}");
            assert_eq!(properties.security.modify_contents, Some(true), "{label}");
            assert_eq!(properties.source_size_bytes, source.len(), "{label}: properties describe the file opened from disk");
            assert_eq!(block(service.owner_unlock(id, revision, OWNER.into())).unwrap_err(), NOT_PROTECTED, "{label}: nothing is left to unlock");

            let output = folder.path().join(format!("{flavor:?}-{}-copy.pdf", if user.is_empty() { "open" } else { "locked" }));
            block(service.save_at(id, revision, None, output.clone())).unwrap_or_else(|error| panic!("{label}: {error}"));
            let saved = std::fs::read(&output).unwrap();
            assert!(!saved.windows(8).any(|window| window == b"/Encrypt"), "{label}: the copy still names /Encrypt");
            let reopened = open(&service, &output, "");
            let (copy_id, copy_revision) = id_and_revision(&reopened);
            assert_eq!(block(service.properties(copy_id, copy_revision)).unwrap().security.encrypted, Some(false), "{label}");
            assert_eq!(block(service.text(copy_id, 0, copy_revision)).unwrap(), expected_text, "{label}: text in the saved copy");
            assert_eq!(std::fs::read(&path).unwrap(), source, "{label}: the original file must not change");
            block(service.close(copy_id)).unwrap();
            block(service.close(id)).unwrap();
        }
    }
    block(service.close(plain_id)).unwrap();
}

#[test]
fn service_unlocked_documents_edit_and_save_but_never_enter_recovery() {
    let _serial = serial();
    let service = start();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("locked.pdf");
    std::fs::write(&path, encrypted(Flavor::R3, "reader", OWNER)).unwrap();
    let info = open(&service, &path, "reader");
    let (id, revision) = id_and_revision(&info);
    block(service.owner_unlock(id, revision, OWNER.into())).unwrap();
    let edited = block(service.edit(id, crate::editor::PageEdit::Rotate { pages: vec![0], clockwise: true }, 0)).unwrap();
    let (_, edited_revision) = id_and_revision(&json(&edited));
    assert_eq!(edited_revision, revision + 1);
    let error = block(service.checkpoint_recovery(folder.path().join("recovery"), id, edited_revision, 0)).unwrap_err();
    assert!(error.contains("not available after unlocking"), "{error}");
    assert!(!folder.path().join("recovery").exists());
    let output = folder.path().join("rotated.pdf");
    block(service.save_at(id, edited_revision, None, output.clone())).unwrap();
    assert!(!std::fs::read(&output).unwrap().windows(8).any(|window| window == b"/Encrypt"));
    block(service.close(id)).unwrap();
}

#[test]
fn service_agrees_with_pdfium_about_which_password_is_the_owner_password() {
    let _serial = serial();
    let service = start();
    let folder = tempfile::tempdir().unwrap();
    for flavor in FLAVORS {
        let source = encrypted(flavor, "reader", OWNER);
        let path = folder.path().join(format!("oracle-{flavor:?}.pdf"));
        std::fs::write(&path, &source).unwrap();
        for password in [OWNER, "reader", "wrong", "owner pw "] {
            let pdfium_full_access = match block(service.begin_open(path.clone())).unwrap() {
                OpenResult::PasswordRequired { request_id, .. } => match block(service.unlock(request_id, password.into())).unwrap() {
                    OpenResult::Opened { document, .. } => {
                        let (id, revision) = id_and_revision(&json(&document));
                        // PDFium reports every permission bit only to the owner password; the text gate needs PDFium's copy bit.
                        let copy_allowed = block(service.text(id, 0, revision)).is_ok();
                        let modify = block(service.properties(id, revision)).unwrap().security.modify_contents;
                        if flavor != Flavor::R6 { assert_eq!(modify == Some(true), copy_allowed, "{flavor:?} {password:?}: PDFium's permission bits"); }
                        block(service.close(id)).unwrap();
                        copy_allowed
                    }
                    OpenResult::PasswordRequired { request_id, .. } => { block(service.cancel_password(request_id)).unwrap(); false }
                },
                OpenResult::Opened { .. } => panic!("{flavor:?}: a non-empty user password must prompt"),
            };
            assert_eq!(remove_security(&source, password).is_ok(), pdfium_full_access, "{flavor:?} password {password:?}: this check and PDFium disagree");
            assert_eq!(pdfium_full_access, password == OWNER, "{flavor:?} password {password:?}");
        }
    }
}

/// The recovery folder of a running service that has written no recovery data holds only its lock file.
fn holds_only_the_lifetime_lock(path: &Path) -> bool {
    std::fs::read_dir(path).unwrap().map(|entry| entry.unwrap().file_name()).eq([std::ffi::OsString::from(".smacrec-lifetime.lock")])
}

/// PDFium binds once per process and the shared test service has no recovery folder, so the body runs in a child process
/// of this test binary that starts its own worker the way production does (`start_with_recovery`).
#[test]
fn unlocked_sessions_edit_undo_and_save_under_a_recovery_folder_without_writing_to_it() {
    const NAME: &str = "owner_unlock::tests::unlocked_sessions_edit_undo_and_save_under_a_recovery_folder_without_writing_to_it";
    let Some(folder) = std::env::var_os("OWNER_UNLOCK_RECOVERY_CHILD").map(std::path::PathBuf::from) else {
        // Owned here, because the child keeps the recovery folder's lock file open until it ends.
        let folder = tempfile::tempdir().unwrap();
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap()).args([NAME, "--exact", "--test-threads=1"]).env("OWNER_UNLOCK_RECOVERY_CHILD", folder.path())).unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"), "the child run did not execute the test");
        return;
    };
    let recovery = folder.join("recovery");
    std::fs::create_dir(&recovery).unwrap();
    let service = PdfService::start_with_recovery(root().join("resources/pdfium/bin/pdfium.dll"), recovery.clone());
    let path = folder.join("locked.pdf");
    let original = encrypted(Flavor::R3, "reader", OWNER);
    std::fs::write(&path, &original).unwrap();
    let info = open(&service, &path, "reader");
    let (id, revision) = id_and_revision(&info);
    block(service.owner_unlock(id, revision, OWNER.into())).unwrap();
    let rotate = || crate::editor::PageEdit::Rotate { pages: vec![0], clockwise: true };
    let edited = id_and_revision(&json(&block(service.edit(id, rotate(), 0)).unwrap())).1;
    let undone = json(&block(service.edit(id, crate::editor::PageEdit::Undo, 0)).unwrap());
    assert_eq!(undone["dirty"], false);
    block(service.edit(id, rotate(), 0)).unwrap();
    let (_, current) = id_and_revision(&json(&block(service.edit(id, rotate(), 0)).unwrap()));
    assert!(current > edited);
    assert!(block(service.checkpoint_recovery(recovery.clone(), id, current, 0)).unwrap_err().contains("not available after unlocking"));
    // Bookmarks and labels too (SM7 B13): the edit is made, no record is written, and the tab says so.
    let listed = json(&block(service.edit_bookmarks(id, current, None, 0)).unwrap());
    let op = crate::outline_edit::BookmarkOp::Add { page: 0, title: "Typed".into(), after: None };
    let marked = json(&block(service.edit_bookmarks(id, current, Some((listed["view"]["version"].as_u64().unwrap(), op)), 0)).unwrap());
    assert_eq!(marked["document"]["outside_recovery"], "also");
    let current = marked["document"]["revision"].as_u64().unwrap();
    let output = folder.join("copy.pdf");
    block(service.save_at(id, current, None, output.clone())).unwrap();
    assert!(!std::fs::read(&output).unwrap().windows(8).any(|window| window == b"/Encrypt"));
    block(service.discard_recovery(id, current)).unwrap();
    block(service.close(id)).unwrap();
    assert!(holds_only_the_lifetime_lock(&recovery), "nothing else may be written to the recovery folder");
    assert_eq!(std::fs::read(&path).unwrap(), original, "the original file must not change");
}

#[cfg(windows)]
#[test]
fn unlocked_sessions_refuse_every_ocr_path_that_would_write_pages_to_disk() {
    let _serial = serial();
    let service = start();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("locked.pdf");
    std::fs::write(&path, encrypted(Flavor::R3, "reader", OWNER)).unwrap();
    let (id, revision) = id_and_revision(&open(&service, &path, "reader"));
    block(service.owner_unlock(id, revision, OWNER.into())).unwrap();
    let error = block(service.preflight_searchable_ocr(id, revision)).unwrap_err();
    assert!(error.contains("Save an unlocked copy first"), "{error}");
    assert!(service.ocr_job_source_blocking(id, revision).unwrap_err().contains("Save an unlocked copy first"));
    block(service.close(id)).unwrap();
}

#[test]
fn an_unlocked_document_is_refused_for_redaction_and_nothing_is_written() {
    use crate::redaction_job::{tests::redact, PageMarks};
    let _serial = serial();
    let service = start();
    let folder = tempfile::tempdir().unwrap();
    let mark = || vec![PageMarks { page: 0, rectangles: vec![crate::raster_redaction::RasterRedactionRect { x: 10.0, y: 10.0, width: 50.0, height: 20.0 }] }];
    let output = folder.path().join("redacted.pdf");
    let path = folder.path().join("locked.pdf");
    std::fs::write(&path, encrypted(Flavor::R3, "reader", OWNER)).unwrap();
    let (id, revision) = id_and_revision(&open(&service, &path, "reader"));
    let error = redact(&service, id, revision, mark(), &output).err().unwrap();
    assert!(error.contains("encrypted or restricted"), "{error}");
    block(service.owner_unlock(id, revision, OWNER.into())).unwrap();
    let error = redact(&service, id, revision, mark(), &output).err().unwrap();
    assert!(error.contains("Save an unlocked copy first"), "{error}");
    assert!(!output.exists());
    // What the message advises works.
    let unlocked = folder.path().join("unlocked.pdf");
    block(service.save_at(id, revision, None, unlocked.clone())).unwrap();
    let (copy, copy_revision) = id_and_revision(&open(&service, &unlocked, ""));
    redact(&service, copy, copy_revision, mark(), &output).unwrap();
    assert!(output.exists());
}

/// The welcome PDF with only its streams, only its strings or neither encrypted, as `/Identity` or a missing name says.
fn partly_plain(user: &str, stream_filter: Option<&str>, string_filter: Option<&str>) -> Vec<u8> {
    aes_128(user, stream_filter, string_filter, lopdf::Document::load_mem(&plain()).unwrap(), |_| ())
}

fn aes_128(user: &str, stream_filter: Option<&str>, string_filter: Option<&str>, mut pdf: lopdf::Document, change: impl FnOnce(&mut lopdf::Document)) -> Vec<u8> {
    use lopdf::encryption::crypt_filters::IdentityCryptFilter;
    pdf.trailer.set("ID", vec![lopdf::Object::string_literal("owner-unlock-id"), lopdf::Object::string_literal("owner-unlock-id")]);
    let (aes, identity): (Arc<dyn CryptFilter>, Arc<dyn CryptFilter>) = (Arc::new(Aes128CryptFilter), Arc::new(IdentityCryptFilter));
    let name = |filter: Option<&str>| filter.unwrap_or("Identity").as_bytes().to_vec();
    let state = EncryptionState::try_from(EncryptionVersion::V4 { document: &pdf, encrypt_metadata: true, crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), aes), (b"Identity".to_vec(), identity)]), stream_filter: name(stream_filter), string_filter: name(string_filter), owner_password: OWNER, user_password: user, permissions: Permissions::all() }).unwrap();
    pdf.encrypt(&state).unwrap();
    let id = pdf.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
    let dictionary = pdf.get_object_mut(id).unwrap().as_dict_mut().unwrap();
    dictionary.get_mut(b"CF").unwrap().as_dict_mut().unwrap().remove(b"Identity");
    for (key, filter) in [("StmF", stream_filter), ("StrF", string_filter)] { if filter.is_none() { dictionary.remove(key.as_bytes()); } }
    change(&mut pdf);
    let mut bytes = Vec::new(); pdf.save_to(&mut bytes).unwrap(); bytes
}

#[test]
fn a_security_dictionary_in_the_trailer_is_named_as_the_reason() {
    for user in ["", "reader"] {
        let source = aes_128(user, Some("StdCF"), Some("StdCF"), lopdf::Document::load_mem(&plain()).unwrap(), |pdf| {
            let id = pdf.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
            let dictionary = pdf.objects.remove(&id).unwrap();
            pdf.trailer.set("Encrypt", dictionary);
        });
        assert_eq!(remove_security(&source, OWNER).map(drop), Err(UNREADABLE.to_owned()), "{user:?}");
    }
}

/// 40 bytes are no AES data, so lopdf leaves them as they are and reports nothing.
#[test]
fn only_a_stream_that_is_nothing_but_an_attachment_may_stay_undecrypted() {
    let unlock = |user: &str, change: &dyn Fn(&mut lopdf::Document, lopdf::ObjectId, lopdf::ObjectId)| {
        let mut pdf = lopdf::Document::load_mem(&plain()).unwrap();
        let page = *pdf.get_pages().values().next().unwrap();
        let stream = pdf.add_object(lopdf::Stream::new(lopdf::dictionary! { "Type" => "EmbeddedFile", "Params" => lopdf::dictionary! { "CheckSum" => lopdf::Object::string_literal("never encrypted") } }, b"0 0 9 9 re f".to_vec()).with_compression(false));
        let files = pdf.add_object(lopdf::dictionary! { "F" => stream, "UF" => stream });
        let related = pdf.add_object(vec![lopdf::Object::string_literal("a.txt"), stream.into()]);
        let spec = pdf.add_object(lopdf::dictionary! { "Type" => "Filespec", "F" => lopdf::Object::string_literal("a.txt"), "EF" => files, "RF" => lopdf::dictionary! { "F" => related } });
        pdf.catalog_mut().unwrap().set("AF", vec![spec.into()]);
        change(&mut pdf, page, stream);
        let source = aes_128(user, Some("StdCF"), Some("StdCF"), pdf, |pdf| pdf.get_object_mut(stream).unwrap().as_stream_mut().unwrap().set_content(vec![0xA5; 40]));
        remove_security(&source, OWNER)
    };
    for user in ["", "reader"] {
        let (_, attachments) = unlock(user, &|_, _, _| ()).unwrap();
        assert!(crate::attachments::SessionAttachments::after_unlock(attachments).copy_guard().unwrap_err().contains("a.txt"), "{user:?}");
        let used: [(&str, &dyn Fn(&mut lopdf::Document, lopdf::ObjectId, lopdf::ObjectId)); 4] = [
            ("page content", &|pdf, page, stream| pdf.get_dictionary_mut(page).unwrap().set("Contents", stream)),
            ("one of several contents", &|pdf, page, stream| { let first = pdf.get_dictionary(page).unwrap().get(b"Contents").unwrap().clone(); pdf.get_dictionary_mut(page).unwrap().set("Contents", vec![first, stream.into()]); }),
            ("a form named EF", &|pdf, page, stream| pdf.get_dictionary_mut(page).unwrap().set("Resources", lopdf::dictionary! { "XObject" => lopdf::dictionary! { "EF" => stream } })),
            ("the file list as resources", &|pdf, page, _| { let files = pdf.catalog().unwrap().get(b"AF").unwrap().as_array().unwrap()[0].as_reference().unwrap(); let files = pdf.get_dictionary(files).unwrap().get(b"EF").unwrap().clone(); pdf.get_dictionary_mut(page).unwrap().set("Resources", lopdf::dictionary! { "XObject" => files }); }),
        ];
        for (case, change) in used { assert_eq!(unlock(user, change).map(drop), Err(crate::faithful_load::UNLOCK_INCOMPLETE.to_owned()), "{user:?} {case}"); }
    }
}

/// One attachment, `a.txt`, with these stored bytes in place of its encrypted ones, and `Params`.
fn with_attachment(user: &str, stored: Option<Vec<u8>>, parameters: lopdf::Dictionary) -> Vec<u8> {
    let mut pdf = lopdf::Document::load_mem(&plain()).unwrap();
    let stream = pdf.add_object(lopdf::Stream::new(lopdf::dictionary! { "Type" => "EmbeddedFile", "Params" => parameters }, b"plain text".to_vec()).with_compression(false));
    let spec = pdf.add_object(lopdf::dictionary! { "Type" => "Filespec", "F" => lopdf::Object::string_literal("a.txt"), "EF" => lopdf::dictionary! { "F" => stream } });
    pdf.catalog_mut().unwrap().set("AF", vec![spec.into()]);
    aes_128(user, Some("StdCF"), Some("StdCF"), pdf, |pdf| if let Some(stored) = stored { pdf.get_object_mut(stream).unwrap().as_stream_mut().unwrap().set_content(stored); })
}

#[test]
fn the_stated_size_does_not_prove_an_attachment_whose_bytes_never_changed() {
    use crate::attachments::SessionAttachments;
    for user in ["", "reader"] {
        // 40 bytes are no AES data; 48 are, with bad padding.
        for length in [40usize, 48] {
            for size in [length as i64, 10] {
                let source = with_attachment(user, Some(vec![0xA5; length]), lopdf::dictionary! { "Size" => size });
                let (copy, protection) = remove_security(&source, OWNER).unwrap();
                let session = SessionAttachments::after_unlock(protection);
                assert!(session.copy_guard().is_err_and(|error| error.contains("a.txt")), "{user:?} {length} {size}");
                assert!(session.list(&copy).unwrap().items[0].unavailable.is_some(), "{user:?} {length} {size}");
                // An empty user password opens it at once, and the panel must not offer it then either.
                if user.is_empty() { assert!(SessionAttachments::default().list(&source).unwrap().items[0].unavailable.is_some(), "{length} {size}"); }
            }
        }
        let source = with_attachment(user, None, lopdf::dictionary! { "Size" => 10 });
        let (copy, protection) = remove_security(&source, OWNER).unwrap();
        let session = SessionAttachments::after_unlock(protection);
        assert_eq!(session.copy_guard(), Ok(()), "{user:?}");
        assert_eq!(session.list(&copy).unwrap().items[0].unavailable, None, "{user:?}");
    }
}

#[test]
fn an_attachment_with_a_string_that_was_not_decrypted_stops_a_copy() {
    for user in ["", "reader"] {
        // 16 bytes are a valid empty string; 15 are no AES data. Some writers leave these strings as plain text.
        for (first, expected) in [(vec![0xA5; 16], true), (b"D:20260101".to_vec(), true), (vec![0xA5; 15], false)] {
            let source = with_attachment(user, None, lopdf::dictionary! { "Size" => 10, "CheckSum" => lopdf::Object::string_literal(first.clone()), "CreationDate" => lopdf::Object::string_literal(vec![0xA5; 16]) });
            let (copy, protection) = remove_security(&source, OWNER).unwrap();
            let guard = crate::attachments::SessionAttachments::after_unlock(protection).copy_guard();
            assert_eq!(guard.is_ok(), expected, "{user:?} {first:?}: {guard:?}");
            assert!(expected || guard.unwrap_err().contains("a.txt"));
            let copy = lopdf::Document::load_mem(&copy).unwrap();
            let parameters = copy.objects.values().find_map(|object| object.as_stream().ok()?.dict.get(b"Params").ok()?.as_dict().ok()).unwrap();
            assert_eq!(parameters.get(b"CreationDate").unwrap().as_str().unwrap(), b"", "one failure must not stop the others");
            assert_eq!(parameters.get(b"CheckSum").unwrap().as_str().unwrap(), if first.len() == 16 { b"".as_slice() } else { &first });
        }
    }
}

#[test]
fn security_that_leaves_parts_of_the_file_plain_is_not_removed() {
    for user in ["", "reader"] {
        assert!(remove_security(&partly_plain(user, Some("StdCF"), Some("StdCF")), OWNER).is_ok(), "{user:?}");
        for (streams, strings) in [(Some("Identity"), Some("StdCF")), (None, Some("StdCF")), (Some("StdCF"), Some("Identity")), (Some("StdCF"), None), (Some("Identity"), Some("Identity"))] {
            let source = partly_plain(user, streams, strings);
            let error = remove_security(&source, OWNER).map(drop).unwrap_err();
            assert!(error.contains("would damage"), "{user:?} {streams:?} {strings:?}: {error}");
            assert_eq!(remove_security(&source, "wrong"), Err(INCORRECT.to_owned()));
        }
    }
}

#[test]
fn a_stream_the_pdf_library_would_wrongly_decrypt_stops_the_unlock() {
    let build = |parameters: Option<lopdf::Object>| {
        let mut pdf = lopdf::Document::load_mem(&plain()).unwrap();
        let mut dictionary = lopdf::dictionary! { "Filter" => vec!["Crypt".into()] };
        if let Some(parameters) = parameters { dictionary.set("DecodeParms", parameters); }
        let stream = lopdf::Object::from(lopdf::Stream::new(dictionary, b"never encrypted".to_vec()).with_compression(false));
        let id = pdf.add_object(stream.clone());
        pdf.catalog_mut().unwrap().set("Custom", id);
        aes_128("", Some("StdCF"), Some("StdCF"), pdf, |pdf| { pdf.objects.insert(id, stream); })
    };
    let identity = || lopdf::dictionary! { "Name" => "Identity" };
    assert!(remove_security(&build(Some(identity().into())), OWNER).is_ok());
    for parameters in [None, Some(vec![identity().into()].into())] {
        assert!(remove_security(&build(parameters), OWNER).is_err_and(|error| error.contains("would damage")));
    }
}

#[test]
fn a_crypt_filter_behind_a_reference_stops_the_unlock() {
    let build = |name: &str, whole: bool| {
        let mut pdf = lopdf::Document::load_mem(&plain()).unwrap();
        let filter: lopdf::Object = if whole { pdf.add_object(vec![name.into()]).into() } else { vec![pdf.add_object(lopdf::Object::from(name)).into()].into() };
        let dictionary = lopdf::dictionary! { "Filter" => filter, "DecodeParms" => lopdf::dictionary! { "Name" => "Identity" } };
        let stream = lopdf::Object::from(lopdf::Stream::new(dictionary, b"never encrypted".to_vec()).with_compression(false));
        let id = pdf.add_object(stream.clone());
        pdf.catalog_mut().unwrap().set("Custom", id);
        aes_128("", Some("StdCF"), Some("StdCF"), pdf, |pdf| if name == "Crypt" { pdf.objects.insert(id, stream); })
    };
    for whole in [true, false] {
        assert!(remove_security(&build("FlateDecode", whole), OWNER).is_ok(), "{whole}");
        assert!(remove_security(&build("Crypt", whole), OWNER).is_err_and(|error| error.contains("would damage")), "{whole}");
    }
}

#[test]
fn a_pdf_whose_pages_were_never_encrypted_still_opens_and_stays_readable() {
    let _serial = serial(); let folder = tempfile::tempdir().unwrap();
    let service = PdfService::start(root().join("resources/pdfium/bin/pdfium.dll"));
    let path = folder.path().join("plain-pages.pdf"); std::fs::write(&path, partly_plain("", Some("Identity"), Some("Identity"))).unwrap();
    let info = tauri::async_runtime::block_on(service.open(path)).unwrap();
    let before = tauri::async_runtime::block_on(service.text(info.id, 0, info.revision)).unwrap(); assert!(before.len() > 20);
    let error = tauri::async_runtime::block_on(service.owner_unlock(info.id, info.revision, OWNER.into())).unwrap_err();
    assert!(error.contains("would damage"), "{error}");
    assert_eq!(tauri::async_runtime::block_on(service.text(info.id, 0, info.revision)).unwrap(), before);
}

#[test]
fn a_file_the_parser_cannot_read_is_an_unlock_failure_not_an_editing_one() {
    let [_, _, (bytes, _)] = crate::faithful_load::tests::view_only_files();
    assert_eq!(remove_security(&bytes, "owner").err().unwrap(), UNREADABLE);
}
