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
        OpenResult::Opened { document, recovery, blocked } => (document, recovery.is_some(), blocked.is_some()),
        OpenResult::PasswordRequired { .. } => panic!("the fixture has no password"),
    }
}
fn rotate(service: &PdfService, id: u64) -> Result<DocumentInfo, String> {
    direct(service, |reply| Request::DurableEdit(id, PageEdit::Rotate { pages: vec![0], clockwise: true }, 0, reply))
}
struct Fixture { _folder: tempfile::TempDir, recovery: PathBuf, path: PathBuf, source: Vec<u8>, identity: crate::recovery_journal::SourceIdentity, service: PdfService }
fn fixture() -> Fixture {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let temporary = tempfile::tempdir().unwrap();
    let folder = temporary.path().to_path_buf();
    let recovery = folder.join("recovery");
    std::fs::create_dir(&recovery).unwrap();
    let source = std::fs::read(manifest.join("resources/welcome.pdf")).unwrap();
    let path = folder.join("source.pdf");
    std::fs::write(&path, &source).unwrap();
    let service = PdfService::start_worker(manifest.join("resources/pdfium/bin/pdfium.dll"), 4096, Some(recovery.clone()));
    Fixture { _folder: temporary, recovery, path, identity: recovery_source_identity(&source).unwrap(), source, service }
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
    assert!(rotate(service, second.id).err().unwrap().contains("Another open tab owns recovery"));
    let restore = || direct(service, |reply| Request::RestoreRecovery(fixture.recovery.clone(), fixture.path.clone(), reply));
    assert!(restore().err().unwrap().contains("Another open tab already owns recovery"));
    assert_eq!(fixture.record_bytes(), live);

    // A record this build cannot read may be a newer app's live one, so it is not set aside either.
    let record = fixture.record_path();
    std::fs::write(&record, b"unreadable").unwrap();
    let (blocked_tab, offered, blocked) = open(service, &fixture.path);
    assert_eq!((offered, blocked), (false, true));
    assert!(direct(service, |reply| Request::SetAsideRecovery(blocked_tab.id, reply)).err().unwrap().contains("Another open tab"));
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
