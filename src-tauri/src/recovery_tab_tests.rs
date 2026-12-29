//! Recovery ownership between tabs and apps. These start a worker with its own recovery folder, so each runs alone.
use super::*;
use crate::recovery_owner::RecoveryClaims;

fn direct<T>(service: &PdfService, request: impl FnOnce(Reply<T>) -> Request) -> Result<T, String> {
    let (reply, receiver) = oneshot::channel();
    service.sender.send(request(reply)).map_err(|error| error.to_string())?;
    receiver.blocking_recv().map_err(|error| error.to_string())?
}
/// The tab, whether recovered edits were offered, and whether it opened view-only.
fn open(service: &PdfService, path: &std::path::Path) -> (DocumentInfo, bool, bool) {
    match direct(service, |reply| Request::BeginOpen(path.to_path_buf(), reply)).unwrap().accept() {
        OpenResult::Opened { document, recovery, blocked, .. } => (document, recovery.is_some(), blocked.is_some()),
        OpenResult::PasswordRequired { .. } => panic!("the fixture has no password"),
    }
}
fn rotate(service: &PdfService, id: u64) -> Result<DocumentInfo, String> {
    direct(service, |reply| Request::DurableEdit(id, PageEdit::Rotate { pages: vec![0], clockwise: true }, 0, reply))
}
struct Fixture { recovery: PathBuf, path: PathBuf, source: Vec<u8>, identity: crate::recovery_journal::SourceIdentity, service: PdfService, _folder: tempfile::TempDir }
fn fixture() -> Fixture { fixture_of(std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap()) }
fn fixture_of(source: Vec<u8>) -> Fixture { fixture_prepared(source, |_| ()).0 }
/// `prepare` gets the recovery folder before the worker starts.
fn fixture_prepared<T>(source: Vec<u8>, prepare: impl FnOnce(&std::path::Path) -> T) -> (Fixture, T) {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let temporary = tempfile::tempdir().unwrap();
    let folder = temporary.path().to_path_buf();
    let recovery = folder.join("recovery");
    std::fs::create_dir(&recovery).unwrap();
    let path = folder.join("source.pdf");
    std::fs::write(&path, &source).unwrap();
    let prepared = prepare(&recovery);
    let service = PdfService::start_worker(manifest.join("resources/pdfium/bin/pdfium.dll"), 4096, Some(recovery.clone()));
    (Fixture { recovery, path, identity: recovery_source_identity(&source).unwrap(), source, service, _folder: temporary }, prepared)
}
impl Fixture {
    fn record_path(&self) -> PathBuf {
        std::fs::read_dir(&self.recovery).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.extension().is_some_and(|extension| extension == "smacrec")).expect("a recovery record")
    }
    fn record_bytes(&self) -> Vec<u8> { std::fs::read(self.record_path()).unwrap() }
    fn record(&self) -> crate::recovery_journal::RecoveryRecord { crate::recovery_store::read_recovery(&self.recovery, self.identity, None, 0).unwrap().unwrap() }
    /// The worker lets go of a claim just after it replies, so wait for its next request to be handled.
    fn settle(&self) { let _ = direct(&self.service, |reply| Request::CheckRevision(0, 0, reply)); }
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_second_tab_is_never_offered_the_live_record_of_the_first() {
    let fixture = fixture();
    let service = &fixture.service;
    let (first, offered, _) = open(service, &fixture.path);
    assert!(!offered);
    let edited = rotate(service, first.id).unwrap();
    let live = fixture.record_bytes();

    let (second, offered, blocked) = open(service, &fixture.path);
    assert_eq!((offered, blocked), (false, false), "the first tab's live edits are not offered");
    assert!(direct(service, |reply| Request::OpenOriginal(second.id, 0, reply)).is_err());
    assert!(direct(service, |reply| Request::KeepRecoveredEdits(second.id, 0, reply)).is_err());
    assert!(direct(service, |reply| Request::SetAsideRecovery(second.id, reply)).is_err());
    assert!(rotate(service, second.id).err().unwrap().contains("Another open tab owns recovery"));
    direct(service, |reply| Request::Close(second.id, reply)).unwrap();
    assert_eq!(fixture.record_bytes(), live, "the first tab's record is untouched");
    assert!(rotate(service, edited.id).unwrap().dirty, "the first tab keeps editing");

    // Once the first tab is gone its record is offered as before.
    direct(service, |reply| Request::Close(first.id, reply)).unwrap();
    assert!(open(service, &fixture.path).1);
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_record_another_app_owns_is_not_offered_replaced_or_set_aside() {
    let fixture = fixture();
    let service = &fixture.service;
    let (first, _, _) = open(service, &fixture.path);
    rotate(service, first.id).unwrap();
    let mut other = RecoveryClaims::default();
    assert!(!other.claim(&fixture.recovery, fixture.identity).unwrap(), "an edited tab holds the claim");
    direct(service, |reply| Request::Close(first.id, reply)).unwrap();
    fixture.settle();

    // From here `other` stands for a second running app that edited the PDF.
    assert!(other.claim(&fixture.recovery, fixture.identity).unwrap());
    let live = fixture.record_bytes();
    let (second, offered, blocked) = open(service, &fixture.path);
    assert_eq!((offered, blocked), (false, false));
    assert!(rotate(service, second.id).err().unwrap().contains("Another window or copy of the app owns recovery"));
    let restore = || direct(service, |reply| Request::RestoreRecovery(fixture.recovery.clone(), fixture.path.clone(), reply));
    assert!(restore().err().unwrap().contains("Another window or copy of the app already owns recovery"));
    assert_eq!(fixture.record_bytes(), live);

    // A record this build cannot read may be a newer app's live one, so it is not set aside either.
    let record = fixture.record_path();
    std::fs::write(&record, b"unreadable").unwrap();
    let (blocked_tab, offered, blocked) = open(service, &fixture.path);
    assert_eq!((offered, blocked), (false, true));
    assert!(direct(service, |reply| Request::SetAsideRecovery(blocked_tab.id, reply)).err().unwrap().contains("Another window or copy of the app"));
    assert_eq!(std::fs::read(&record).unwrap(), b"unreadable");
    std::fs::write(&record, &live).unwrap();

    // The other app ended without closing its tab: the edits are offered, and an undecided offer keeps others out.
    other.release_unused(|_| false);
    let (third, offered, _) = open(service, &fixture.path);
    assert!(offered);
    assert!(!other.claim(&fixture.recovery, fixture.identity).unwrap());
    direct(service, |reply| Request::OpenOriginal(third.id, 0, reply)).unwrap();
    assert!(!fixture.record().active);
    fixture.settle();
    assert!(other.claim(&fixture.recovery, fixture.identity).unwrap(), "a settled offer lets go");
    assert_eq!(std::fs::read(&fixture.path).unwrap(), fixture.source);
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_moved_or_changed_source_can_be_copied_undone_discarded_and_closed() {
    let fixture = fixture();
    let service = &fixture.service;
    let step = |id, edit| direct(service, |reply| Request::DurableEdit(id, edit, 0, reply));
    let turns = || { let record = fixture.record(); (record.active, record.edit_state.pages.first().map(|page| page.turns)) };
    let moved = fixture._folder.path().join("moved.pdf");

    // Changed on disk: the tab still works from the bytes it opened, and the changed file is never written.
    let (tab, _, _) = open(service, &fixture.path);
    rotate(service, tab.id).unwrap();
    let edited = rotate(service, tab.id).unwrap();
    std::fs::write(&fixture.path, b"changed").unwrap();
    let why = rotate(service, tab.id).err().unwrap(); assert!(why.contains("changed outside") && why.ends_with("then close this tab and open the file again."), "a new edit could not be recovered after a crash: {why}");
    let copy = fixture._folder.path().join("copy.pdf");
    let saved = direct(service, |reply| Request::Save(tab.id, None, copy.clone(), reply)).unwrap();
    assert!(saved.document.dirty && saved.document.revision == edited.revision);
    assert_eq!(lopdf::Document::load(&copy).unwrap().get_pages().len(), edited.pages.len());
    assert!(direct(service, |reply| Request::Save(tab.id, None, fixture.path.clone(), reply)).is_err());

    // Undo and redo only move between states that were already kept for recovery, so they work and stay kept.
    let undone = step(tab.id, PageEdit::Undo).unwrap();
    assert!(undone.dirty && undone.can_redo);
    assert_eq!(turns(), (true, Some(1)));
    assert!(rotate(service, tab.id).is_err());
    let clean = step(tab.id, PageEdit::Undo).unwrap();
    assert!(!clean.dirty && clean.can_redo, "the refused edit did not clear redo");
    assert_eq!(turns(), (false, None));
    step(tab.id, PageEdit::Redo).unwrap();
    let redone = step(tab.id, PageEdit::Redo).unwrap();
    assert!(redone.dirty);
    assert_eq!(turns(), (true, Some(2)));

    direct(service, |reply| Request::DiscardRecovery(tab.id, redone.revision, reply)).unwrap();
    assert!(!fixture.record().active);
    direct(service, |reply| Request::Close(tab.id, reply)).unwrap();
    assert_eq!(std::fs::read(&fixture.path).unwrap(), b"changed");

    // Moved: the record belongs to the PDF's content, so what undo kept is offered where the file is now.
    std::fs::write(&fixture.path, &fixture.source).unwrap();
    let (tab, offered, _) = open(service, &fixture.path);
    assert!(!offered);
    rotate(service, tab.id).unwrap();
    rotate(service, tab.id).unwrap();
    std::fs::rename(&fixture.path, &moved).unwrap();
    let why = rotate(service, tab.id).err().unwrap(); assert!(why.contains("became unavailable") && why.ends_with("Save a copy to keep your unsaved edits."), "{why}");
    step(tab.id, PageEdit::Undo).unwrap();
    direct(service, |reply| Request::Close(tab.id, reply)).unwrap();
    let (tab, offered, _) = open(service, &moved);
    assert!(offered);
    let kept = direct(service, |reply| Request::KeepRecoveredEdits(tab.id, 0, reply)).unwrap().document;
    assert_eq!(turns(), (true, Some(1)));
    let gone = fixture._folder.path().join("gone.pdf");
    std::fs::rename(&moved, &gone).unwrap();
    direct(service, |reply| Request::DiscardRecovery(tab.id, kept.revision, reply)).unwrap();
    direct(service, |reply| Request::Close(tab.id, reply)).unwrap();
    assert!(!fixture.path.exists() && !moved.exists(), "no source is written back");
    assert_eq!(std::fs::read(&gone).unwrap(), fixture.source);
}

/// The tab, whether recovered edits were offered, and what the user is told when they could not be.
fn open_explained(service: &PdfService, path: &std::path::Path) -> (u64, bool, String) {
    let opened = serde_json::to_value(direct(service, |reply| Request::BeginOpen(path.to_path_buf(), reply)).unwrap().accept()).unwrap();
    assert!(opened["blocked"].is_null());
    (opened["document"]["id"].as_u64().unwrap(), !opened["recovery"].is_null(), opened["notice"].as_str().unwrap_or_default().to_owned())
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn recovery_data_that_cannot_be_offered_is_explained_and_the_pdf_still_opens() {
    use std::os::windows::fs::OpenOptionsExt;
    let fixture = fixture();
    let service = &fixture.service;
    let (first, _, _) = open(service, &fixture.path);
    rotate(service, first.id).unwrap();
    direct(service, |reply| Request::Close(first.id, reply)).unwrap();
    fixture.settle();
    let live = fixture.record_bytes();

    let mut other = RecoveryClaims::default();
    assert!(other.claim(&fixture.recovery, fixture.identity).unwrap());
    let (tab, offered, notice) = open_explained(service, &fixture.path);
    assert!(!offered && notice.contains("another window or copy of the app"), "{notice}");
    direct(service, |reply| Request::Close(tab, reply)).unwrap();

    drop(other);
    let (tab, offered, notice) = open_explained(service, &fixture.path);
    assert!(offered && notice.is_empty(), "{notice}");
    direct(service, |reply| Request::Close(tab, reply)).unwrap();
    fixture.settle();

    // The owner lock cannot be used.
    let lock = fixture.recovery.join(".smacrec-owners.lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let (tab, offered, notice) = open_explained(service, &fixture.path);
    assert!(!offered && notice.contains("could not be checked"), "{notice}");
    assert!(rotate(service, tab).is_err(), "edits still fail closed");
    direct(service, |reply| Request::Close(tab, reply)).unwrap();
    std::fs::remove_dir(&lock).unwrap();

    // Another program holds the record itself.
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(fixture.record_path()).unwrap();
    let (tab, offered, notice) = open_explained(service, &fixture.path);
    assert!(!offered && notice.contains("could not be checked"), "{notice}");
    assert!(rotate(service, tab).is_err());
    drop(held);
    direct(service, |reply| Request::Close(tab, reply)).unwrap();
    assert_eq!(fixture.record_bytes(), live, "nothing was changed");
    assert!(open(service, &fixture.path).1);
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_tab_left_open_after_its_discard_keeps_its_pdf_and_can_always_be_discarded() {
    let fixture = fixture();
    let service = &fixture.service;
    let discard = |id, revision| direct(service, |reply| Request::DiscardRecovery(id, revision, reply));
    let (first, _, _) = open(service, &fixture.path);
    let edited = rotate(service, first.id).unwrap();
    let live = fixture.record_bytes();
    discard(first.id, edited.revision).unwrap();
    fixture.settle();

    // The close failed, so the tab still has the edits and still owns the PDF.
    assert!(!RecoveryClaims::default().claim(&fixture.recovery, fixture.identity).unwrap());
    let (second, offered, _) = open(service, &fixture.path);
    assert!(!offered);
    assert!(rotate(service, second.id).err().unwrap().contains("Another open tab owns recovery"));
    discard(first.id, edited.revision).unwrap();

    // Whatever is on disk by now, a tab without a record of its own has nothing to discard and changes nothing.
    let mut foreign = fixture.record();
    foreign.generation += 1;
    foreign.revision += 5;
    crate::recovery_store::write_recovery(&fixture.recovery, &foreign).unwrap();
    for bytes in [fixture.record_bytes(), live, b"damaged".to_vec()] {
        std::fs::write(fixture.record_path(), &bytes).unwrap();
        discard(first.id, edited.revision).unwrap();
        assert_eq!(fixture.record_bytes(), bytes);
    }
    std::fs::remove_file(fixture.record_path()).unwrap();
    discard(first.id, edited.revision).unwrap();
    direct(service, |reply| Request::Close(first.id, reply)).unwrap();
    fixture.settle();

    // Closing lets go of the PDF. A discard that could not be confirmed can be repeated when the record is damaged.
    assert!(RecoveryClaims::default().claim(&fixture.recovery, fixture.identity).unwrap());
    direct(service, |reply| Request::Close(second.id, reply)).unwrap();
    std::fs::write(&fixture.path, [fixture.source.as_slice(), b"\n"].concat()).unwrap();
    let (third, _, _) = open(service, &fixture.path);
    let edited = rotate(service, third.id).unwrap();
    crate::recovery_store::fail_next_verification_after_publish();
    assert!(discard(third.id, edited.revision).is_err());
    std::fs::write(fixture.record_path(), b"damaged").unwrap();
    discard(third.id, edited.revision).unwrap();
    direct(service, |reply| Request::Close(third.id, reply)).unwrap();
    assert_eq!(fixture.record_bytes(), b"damaged");
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn refused_recovery_data_is_blocked_or_set_aside_only_when_nobody_else_owns_it() {
    // A record that restore refuses, because it may drop a saved note, although it can be read.
    let (source, frame, record) = super::recovery_absence_tests::blind_release();
    let fixture = fixture_of(source);
    let service = &fixture.service;
    let set_aside = |id| direct(service, |reply| Request::SetAsideRecovery(id, reply));
    let path = crate::recovery_store::write_recovery(&fixture.recovery, &record).unwrap();

    // Owned by another app: explained as in use, not as unusable.
    let mut other = RecoveryClaims::default();
    assert!(other.claim(&fixture.recovery, fixture.identity).unwrap());
    let (tab, offered, notice) = open_explained(service, &fixture.path);
    assert!(!offered && notice.contains("another window or copy of the app"), "{notice}");
    direct(service, |reply| Request::Close(tab, reply)).unwrap();
    drop(other);
    let (viewer, offered, blocked) = open(service, &fixture.path);
    assert_eq!((offered, blocked), (false, true));

    // The record went away, and another tab now has edits of its own. The first tab is still blocked.
    std::fs::remove_file(&path).unwrap();
    let (owner, offered, blocked) = open(service, &fixture.path);
    assert_eq!((offered, blocked), (false, false));
    rotate(service, owner.id).unwrap();
    for bytes in [fixture.record_bytes(), frame] {
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(set_aside(viewer.id).err().unwrap(), crate::recovery_owner::OWNED_BY_TAB);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    // Data nobody can read does not protect the owner either, and only the blocked tab offers to move it.
    std::fs::write(&path, b"unreadable").unwrap();
    assert_eq!(set_aside(viewer.id).unwrap(), vec![viewer.id]);
    assert!(!path.exists());
    assert_eq!(std::fs::read(&fixture.path).unwrap(), fixture.source);
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn too_little_memory_to_check_a_record_neither_offers_nor_condemns_it() {
    let (source, _, record) = super::recovery_absence_tests::blind_release();
    let fixture = fixture_of(source);
    let service = &fixture.service;
    let set_aside = |id| direct(service, |reply| Request::SetAsideRecovery(id, reply));
    crate::recovery_store::write_recovery(&fixture.recovery, &record).unwrap();
    let kept = fixture.record_bytes();
    let (viewer, offered, blocked) = open(service, &fixture.path);
    assert_eq!((offered, blocked), (false, true));

    let short = crate::load_budget::lowered::no_memory_left_once_open(&fixture.source);
    // A tab that already offers to set the record aside asks to try again instead.
    let error = set_aside(viewer.id).err().unwrap();
    assert!(error.starts_with("There is not enough memory right now"), "{error}");
    direct(service, |reply| Request::Close(viewer.id, reply)).unwrap();
    let (tab, offered, notice) = open_explained(service, &fixture.path);
    assert_eq!((offered, notice.as_str()), (false, crate::recovery_owner::LOW_MEMORY_NOTICE));
    assert!(rotate(service, tab).is_err());
    assert!(set_aside(tab).is_err());
    assert_eq!(fixture.record_bytes(), kept);
    direct(service, |reply| Request::Close(tab, reply)).unwrap();
    drop(short);

    // With memory again it is handled as before.
    let (viewer, offered, blocked) = open(service, &fixture.path);
    assert_eq!((offered, blocked), (false, true));
    assert_eq!(set_aside(viewer.id).unwrap(), vec![viewer.id]);
}

fn welcome() -> Vec<u8> { std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }
/// Stands for another running app that is pruning: it has the lifetime lock to itself.
fn hold_lifetime_lock_alone(recovery: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(recovery.join(".smacrec-lifetime.lock"))
}
/// Every file in the recovery folder but the lifetime lock, which cannot be read while it is held.
fn contents(recovery: &std::path::Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    std::fs::read_dir(recovery).unwrap().map(|entry| entry.unwrap().path()).filter(|path| !path.ends_with(".smacrec-lifetime.lock"))
        .map(|path| { let bytes = std::fs::read(&path).unwrap(); (path, bytes) }).collect()
}

/// SM7's design ruling of 2026-12-25: without the lifetime lock, PDFs open and crash recovery is off.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn without_the_lifetime_lock_pdfs_open_and_edits_wait_until_it_is_held() {
    use crate::recovery_journal::{RecoveryEditState, RecoveryPage, RecoveryRecord};
    let with_record = [welcome().as_slice(), b"\n"].concat();
    let record = RecoveryRecord { active: true, generation: 3, revision: 2, current_page: 0, source_pages: 1, source: recovery_source_identity(&with_record).unwrap(), edit_state: RecoveryEditState { pages: vec![RecoveryPage::default()], ..Default::default() } };
    let (fixture, pruning) = fixture_prepared(welcome(), |recovery| {
        crate::recovery_store::write_recovery(recovery, &record).unwrap();
        hold_lifetime_lock_alone(recovery).unwrap()
    });
    let service = &fixture.service;
    let recorded = fixture._folder.path().join("recorded.pdf");
    std::fs::write(&recorded, &with_record).unwrap();
    let before = contents(&fixture.recovery);

    let mut tabs = Vec::new();
    for path in [&fixture.path, &recorded] {
        let (tab, offered, notice) = open_explained(service, path);
        assert!(!offered);
        assert_eq!(notice, crate::recovery_owner::UNCHECKED_NOTICE);
        assert_eq!(rotate(service, tab).err().unwrap(), "Recovery storage is busy in another process.");
        assert_eq!(direct(service, |reply| Request::CheckRevision(tab, 0, reply)), Ok(()), "the refused edit changed nothing");
        assert!(direct(service, |reply| Request::KeepRecoveredEdits(tab, 0, reply)).is_err());
        assert!(direct(service, |reply| Request::OpenOriginal(tab, 0, reply)).is_err());
        assert!(direct(service, |reply| Request::SetAsideRecovery(tab, reply)).is_err());
        assert!(direct(service, |reply| Request::CheckpointRecovery(fixture.recovery.clone(), tab, 0, 0, reply)).is_err());
        tabs.push(tab);
    }
    let restore = || direct(service, |reply| Request::RestoreRecovery(fixture.recovery.clone(), recorded.clone(), reply));
    assert_eq!(restore().err().unwrap(), "Recovery storage is busy in another process.");
    // A PDF made from an image is created and opened.
    let (image, created) = (fixture._folder.path().join("image.png"), fixture._folder.path().join("created.pdf"));
    image::RgbImage::from_raw(1, 1, vec![10, 20, 30]).unwrap().save(&image).unwrap();
    let options = crate::image_pdf::ImagePdfOptions { page_size: crate::image_pdf::ImagePdfPageSize::A4, orientation: crate::image_pdf::ImagePdfOrientation::Portrait, margin_points: 0.0 };
    let made = direct(service, |reply| Request::CreateImagePdf(image, created.clone(), options, reply)).unwrap().accept().document;
    assert!(created.exists() && rotate(service, made.id).is_err());
    direct(service, |reply| Request::Close(made.id, reply)).unwrap();
    // A page-label edit waits too (SM7 B11), and the tab stays as it was.
    let (labelled, _, _) = open_explained(service, &fixture.path);
    let version = direct(service, |reply| Request::PageLabelEdit(labelled, 0, None, reply)).unwrap().view.version;
    let op = crate::page_label_edit::LabelOp::Set { start_page: 0, style: None, prefix: "A".into(), first: 1 };
    assert_eq!(direct(service, |reply| Request::PageLabelEdit(labelled, 0, Some((version, op)), reply)).err().unwrap(), "Recovery storage is busy in another process.");
    assert_eq!(direct(service, |reply| Request::CheckRevision(labelled, 0, reply)), Ok(()));
    direct(service, |reply| Request::Close(labelled, reply)).unwrap();
    assert_eq!(contents(&fixture.recovery), before, "nothing in the recovery folder was changed or added");

    // The other app is done. The same tabs go on without being reopened.
    drop(pruning);
    assert!(rotate(service, tabs[0]).unwrap().dirty);
    let kept = crate::recovery_store::read_recovery(&fixture.recovery, fixture.identity, None, 1).unwrap().unwrap();
    assert!(kept.active && kept.edit_state.pages[0].turns == 1);
    assert!(rotate(service, tabs[1]).err().unwrap().contains("Recovery edits already exist"));
    assert_eq!(crate::recovery_store::read_recovery(&fixture.recovery, record.source, None, 0).unwrap().unwrap(), record);
}

/// Old finished records are cleared once, when the worker starts, and by nobody while a worker runs.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_later_try_for_the_lifetime_lock_prunes_nothing_and_no_one_prunes_beside_it() {
    use crate::recovery_journal::{encode_recovery, RecoveryEditState, RecoveryRecord, SourceIdentity};
    let (fixture, pruning) = fixture_prepared(welcome(), |recovery| {
        for index in 0..400u64 {
            let mut sha256 = [0x33; 32];
            sha256[..8].copy_from_slice(&index.to_be_bytes());
            let finished = RecoveryRecord { active: false, generation: 1, revision: 1, current_page: 0, source_pages: 1, source: SourceIdentity { bytes: 4096, sha256 }, edit_state: RecoveryEditState::default() };
            let path = recovery.join(format!("{}.smacrec", sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>()));
            std::fs::write(&path, encode_recovery(&finished).unwrap()).unwrap();
            std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(30 * 24 * 60 * 60)).unwrap();
        }
        hold_lifetime_lock_alone(recovery).unwrap()
    });
    let service = &fixture.service;
    let records = || std::fs::read_dir(&fixture.recovery).unwrap().filter(|entry| entry.as_ref().unwrap().path().extension().is_some_and(|extension| extension == "smacrec")).count();
    // The worker answers only after its first try.
    fixture.settle();
    drop(pruning);
    let (tab, _, notice) = open_explained(service, &fixture.path);
    assert_eq!((records(), notice.as_str()), (400, ""));
    assert!(hold_lifetime_lock_alone(&fixture.recovery).is_err(), "an open PDF keeps others from pruning");
    rotate(service, tab).unwrap();
    direct(service, |reply| Request::Close(tab, reply)).unwrap();
    fixture.settle();
    assert!(hold_lifetime_lock_alone(&fixture.recovery).is_err(), "so does one that was edited and closed");
    drop(crate::recovery_store::start_session(&fixture.recovery, std::time::Duration::ZERO).unwrap());
    assert_eq!(records(), 401);
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_view_only_pdf_keeps_its_stored_edits_and_can_be_viewed_and_closed() {
    let notice = crate::recovery_owner::VIEW_ONLY_NOTICE;
    let mut fixture = fixture();
    for (source, reason) in crate::faithful_load::tests::view_only_files() {
        std::fs::write(&fixture.path, &source).unwrap();
        fixture.identity = recovery_source_identity(&source).unwrap();
        fixture.source = source;
        let fixture = &fixture;
        let service = &fixture.service;
        let page = crate::recovery_journal::RecoveryPage { source: 1, turns: 1, ..Default::default() };
        let pages = vec![crate::recovery_journal::RecoveryPage { source: 0, ..Default::default() }, page];
        let record = crate::recovery_journal::RecoveryRecord { active: true, generation: 1, revision: 1, current_page: 0, source_pages: 2, source: fixture.identity, edit_state: crate::recovery_journal::RecoveryEditState { pages, marks: None, ..Default::default() } };
        crate::recovery_store::write_recovery(&fixture.recovery, &record).unwrap();
        let valid = fixture.record_bytes();
        let stored_at = fixture.record_path();
        std::fs::remove_file(&stored_at).unwrap();
        let opened = serde_json::to_value(direct(service, |reply| Request::BeginOpen(fixture.path.clone(), reply)).unwrap().accept()).unwrap();
        assert_eq!(opened["view_only"].as_str(), Some(reason.as_str()), "a view-only PDF says so as it opens");
        let tab = opened["document"]["id"].as_u64().unwrap();
        direct(service, |reply| Request::Close(tab, reply)).unwrap();
        for stored in [valid.clone(), valid[..valid.len() - 1].to_vec()] {
            std::fs::write(&stored_at, &stored).unwrap();
            let kept = || assert_eq!(fixture.record_bytes(), stored, "{reason}: the stored edits are untouched");
            let (tab, offered, shown) = open_explained(service, &fixture.path);
            assert!(!offered, "{reason}: nothing to choose, so no dialog");
            assert_eq!(shown, notice);
            kept();
            for page in 0..2 { assert!(direct(service, |reply| Request::Render(tab, page, 240, reply)).is_ok(), "{reason}: viewable"); }
            assert_eq!(rotate(service, tab).err().unwrap(), reason);
            assert_eq!(direct(service, |reply| Request::OpenOriginal(tab, 0, reply)).err().unwrap(), notice);
            assert_eq!(direct(service, |reply| Request::KeepRecoveredEdits(tab, 0, reply)).err().unwrap(), notice);
            assert!(direct(service, |reply| Request::SetAsideRecovery(tab, reply)).is_err());
            let _ = direct(service, |reply| Request::DiscardRecovery(tab, 0, reply));
            kept();
            if stored == valid { assert_eq!(direct(service, |reply| Request::RestoreRecovery(fixture.recovery.clone(), fixture.path.clone(), reply)).err().unwrap(), notice); }
            direct(service, |reply| Request::Close(tab, reply)).unwrap();
            fixture.settle();
            kept();
        }
        assert_eq!(std::fs::read(&fixture.path).unwrap(), fixture.source);
        std::fs::remove_file(fixture.record_path()).unwrap();
    }
}

/// No PDFium here, so it need not run alone.
#[test]
fn started_answers_only_after_the_wait_for_the_recovery_folder() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("recovery");
    std::fs::create_dir(&root).unwrap();
    let pruning = std::fs::OpenOptions::new().read(true).write(true).create_new(true).share_mode(0).open(root.join(".smacrec-lifetime.lock")).unwrap();
    let begun = std::time::Instant::now();
    let service = PdfService::start_worker(folder.path().join("no-engine.dll"), 1, Some(root));
    tauri::async_runtime::block_on(service.started()).unwrap();
    assert!(begun.elapsed() >= std::time::Duration::from_millis(400), "it answered while the start still waited");
    drop(pruning);
}
