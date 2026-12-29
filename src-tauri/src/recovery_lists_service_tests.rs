//! Bookmark and page-label edits as durable edits (SM7 ruling B10 to B16). These start a worker with its own recovery
//! folder, so each runs alone.
use super::*;
use crate::outline_edit::BookmarkOp;
use crate::page_label_edit::LabelOp;
use crate::page_labels::Style;
use std::sync::atomic::Ordering;

fn direct<T>(service: &PdfService, request: impl FnOnce(Reply<T>) -> Request) -> Result<T, String> {
    let (reply, receiver) = oneshot::channel();
    service.sender.send(request(reply)).map_err(|error| error.to_string())?;
    receiver.blocking_recv().map_err(|error| error.to_string())?
}
struct Fixture { recovery: PathBuf, path: PathBuf, identity: crate::recovery_journal::SourceIdentity, service: PdfService, folder: tempfile::TempDir }
fn fixture() -> Fixture {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let source = std::fs::read(manifest.join("resources/welcome.pdf")).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (recovery, path) = (folder.path().join("recovery"), folder.path().join("source.pdf"));
    std::fs::create_dir(&recovery).unwrap(); std::fs::write(&path, &source).unwrap();
    let service = PdfService::start_worker(manifest.join("resources/pdfium/bin/pdfium.dll"), 4096, Some(recovery.clone()));
    Fixture { recovery, path, identity: recovery_source_identity(&source).unwrap(), service, folder }
}
impl Fixture {
    fn open(&self) -> (DocumentInfo, bool) {
        match direct(&self.service, |reply| Request::BeginOpen(self.path.clone(), reply)).unwrap().accept() {
            OpenResult::Opened { document, recovery, .. } => (document, recovery.is_some()),
            OpenResult::PasswordRequired { .. } => panic!("the fixture has no password"),
        }
    }
    fn record(&self) -> crate::recovery_journal::RecoveryRecord { crate::recovery_store::read_recovery(&self.recovery, self.identity, None, 0).unwrap().unwrap() }
    fn bytes(&self) -> Option<Vec<u8>> { std::fs::read_dir(&self.recovery).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.extension().is_some_and(|extension| extension == "smacrec")).map(|path| std::fs::read(path).unwrap()) }
    /// Everything a refused edit must leave as it was: both lists with their steps and versions, the revision and the record.
    fn state(&self, info: &DocumentInfo) -> (String, Option<Vec<u8>>) {
        let revision = now(&self.service, info.id);
        let bookmarks = direct(&self.service, |reply| Request::BookmarkEdit(info.id, revision, None, reply)).unwrap();
        let labels = direct(&self.service, |reply| Request::PageLabelEdit(info.id, revision, None, reply)).unwrap();
        (serde_json::to_string(&(&bookmarks.view, &labels.view, &labels.document)).unwrap(), self.bytes())
    }
}
fn now(service: &PdfService, id: u64) -> u64 { direct(service, |reply| Request::OcrWorkerState(id, reply)).unwrap().revision }
fn bookmark(service: &PdfService, id: u64, op: BookmarkOp) -> Result<DocumentInfo, String> {
    let revision = now(service, id);
    let version = direct(service, |reply| Request::BookmarkEdit(id, revision, None, reply))?.view.version;
    direct(service, |reply| Request::DurableBookmarkEdit(id, revision, (version, op), 2, reply)).map(|result| result.document)
}
fn label(service: &PdfService, id: u64, op: LabelOp) -> Result<DocumentInfo, String> {
    let revision = now(service, id);
    let version = direct(service, |reply| Request::PageLabelEdit(id, revision, None, reply))?.view.version;
    direct(service, |reply| Request::DurablePageLabelEdit(id, revision, (version, op), 2, reply)).map(|result| result.document)
}
fn add(title: &str) -> BookmarkOp { BookmarkOp::Add { page: 1, title: title.into(), after: None } }
fn set(prefix: &str) -> LabelOp { LabelOp::Set { start_page: 1, style: Some(Style::RomanLower), prefix: prefix.into(), first: 1 } }
fn page(service: &PdfService, id: u64, edit: PageEdit) -> Result<DocumentInfo, String> { direct(service, |reply| Request::DurableEdit(id, edit, 0, reply)) }
fn turn() -> PageEdit { PageEdit::Rotate { pages: vec![0], clockwise: true } }
fn discard(service: &PdfService, id: u64) -> Result<(), String> { let revision = now(service, id); direct(service, |reply| Request::DiscardRecovery(id, revision, reply)) }

/// What the restart tests make in one process and restore in the next.
pub(super) fn edited(service: &PdfService, info: DocumentInfo) -> DocumentInfo {
    bookmark(service, info.id, add("Typed start")).unwrap(); bookmark(service, info.id, add("Typed end")).unwrap();
    page(service, info.id, turn()).unwrap();
    let info = label(service, info.id, set("Typed-")).unwrap();
    fill_service_tests::place(service, &info, 0, fill_service_tests::kinds().remove(1).1).unwrap()
}

/// B10, B12: alone and beside page edits, these edits are written, checked, finished by Undo, discarded and closed as page edits are.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn bookmark_and_label_edits_have_the_life_of_a_page_edit() {
    let fixture = fixture(); let service = &fixture.service;
    let (info, _) = fixture.open(); let id = info.id;
    let lists = |record: &crate::recovery_journal::RecoveryRecord| (record.active, record.edit_state.outline.is_some(), record.edit_state.labels.is_some());
    let added = bookmark(service, id, add("Typed")).unwrap();
    assert_eq!((added.revision, added.dirty, added.outside_recovery), (1, true, None));
    let record = fixture.record();
    assert_eq!((lists(&record), record.revision, record.current_page), ((true, true, false), 1, 2));
    // A change that changes nothing raises and writes nothing.
    let before = fixture.state(&info);
    let same = BookmarkOp::Rename { uid: 0, title: "Typed".into() };
    assert_eq!(bookmark(service, id, same).unwrap().revision, 1); assert_eq!(fixture.state(&info), before);
    // A checkpoint keeps the reading position; an unchanged one writes nothing.
    direct(service, |reply| Request::CheckpointRecovery(fixture.recovery.clone(), id, 1, 4, reply)).unwrap();
    assert_eq!((fixture.record().current_page, lists(&fixture.record())), (4, (true, true, false)));
    let before = fixture.bytes(); direct(service, |reply| Request::CheckpointRecovery(fixture.recovery.clone(), id, 1, 4, reply)).unwrap(); assert_eq!(fixture.bytes(), before);
    // A second tab of the same PDF gets neither an offer nor an edit.
    let (second, offered) = fixture.open(); assert!(!offered);
    assert!(bookmark(service, second.id, add("Other")).err().unwrap().contains("Another open tab owns recovery"));
    assert!(label(service, second.id, set("Other")).err().unwrap().contains("Another open tab owns recovery"));
    direct(service, |reply| Request::Close(second.id, reply)).unwrap();
    // With a page edit too, taking the page edit back leaves the bookmark recorded.
    page(service, id, turn()).unwrap();
    let revision = label(service, id, set("Typed-")).unwrap().revision; let before = fixture.state(&info);
    assert_eq!(label(service, id, set("Typed-")).unwrap().revision, revision); assert_eq!(fixture.state(&info), before);
    assert_eq!(lists(&fixture.record()), (true, true, true));
    let back = page(service, id, PageEdit::Undo).unwrap();
    assert!(back.dirty && back.outside_recovery.is_none()); assert_eq!((lists(&fixture.record()), fixture.record().edit_state.pages[0].turns), ((true, true, true), 0));
    assert!(bookmark(service, id, BookmarkOp::Undo).unwrap().dirty); assert_eq!(lists(&fixture.record()), (true, false, true));
    assert!(!label(service, id, LabelOp::Undo).unwrap().dirty); assert_eq!(lists(&fixture.record()), (false, false, false));
    assert!(discard(service, id).unwrap_err().contains("Only unsaved edits"));
    assert!(label(service, id, LabelOp::Redo).unwrap().dirty); assert_eq!(lists(&fixture.record()), (true, false, true));
    // Discarded, and the close fails: the edit is still in the tab, says it is not covered, and the PDF stays this tab's.
    discard(service, id).unwrap();
    assert_eq!(lists(&fixture.record()), (false, false, false));
    let revision = now(service, id);
    assert_eq!(direct(service, |reply| Request::PageLabelEdit(id, revision, None, reply)).unwrap().document.outside_recovery, Some(OutsideRecovery::Only));
    let (second, _) = fixture.open(); assert!(bookmark(service, second.id, add("Other")).err().unwrap().contains("Another open tab owns recovery"));
    direct(service, |reply| Request::Close(second.id, reply)).unwrap();
    assert_eq!(bookmark(service, id, add("Again")).unwrap().outside_recovery, None); assert_eq!(lists(&fixture.record()), (true, true, true));
    discard(service, id).unwrap(); direct(service, |reply| Request::Close(id, reply)).unwrap();
    assert!(!fixture.open().1, "nothing is offered after a discard");
}

/// A discard that finds no record of this tab leaves edits that nothing holds, and the tab says so.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_discard_that_finds_no_record_leaves_the_tab_marked() {
    let fixture = fixture(); let service = &fixture.service;
    let (info, _) = fixture.open(); assert_eq!(label(service, info.id, set("Typed-")).unwrap().outside_recovery, None);
    let record = std::fs::read_dir(&fixture.recovery).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.extension().is_some_and(|extension| extension == "smacrec")).unwrap();
    std::fs::remove_file(record).unwrap();
    discard(service, info.id).unwrap();
    let revision = now(service, info.id);
    assert_eq!(direct(service, |reply| Request::PageLabelEdit(info.id, revision, None, reply)).unwrap().document.outside_recovery, Some(OutsideRecovery::Only));
}

/// B9: a restored bookmark edit, undone once, is not an edit, and the record is finished.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_restored_edit_undone_once_finishes_the_record() {
    let fixture = fixture(); let service = &fixture.service;
    let (info, _) = fixture.open(); bookmark(service, info.id, add("Typed")).unwrap(); label(service, info.id, set("Typed-")).unwrap();
    direct(service, |reply| Request::Close(info.id, reply)).unwrap();
    let (info, offered) = fixture.open(); assert!(offered);
    assert!(bookmark(service, info.id, add("Early")).err().unwrap().contains("Choose whether to keep"));
    let kept = direct(service, |reply| Request::KeepRecoveredEdits(info.id, 0, reply)).unwrap();
    assert_eq!((kept.document.revision, kept.document.dirty, kept.document.outside_recovery, kept.current_page), (2, true, None, 2));
    assert!(kept.document.label_edits, "Organize pages knows it without the label panel");
    bookmark(service, info.id, BookmarkOp::Undo).unwrap();
    let undone = label(service, info.id, LabelOp::Undo).unwrap();
    assert!(!undone.dirty && !undone.label_edits && !fixture.record().active);
}

/// A PDF that is over the limits now still takes these edits while it is open, and gives them back. Without memory the
/// restore fails, says that the edits were kept, and leaves the record as it was.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_file_over_the_limits_still_gives_back_its_bookmark_and_label_edits() {
    use crate::load_budget::lowered;
    let fixture = fixture(); let service = &fixture.service; let source = std::fs::read(&fixture.path).unwrap();
    let begin = || direct(service, |reply| Request::BeginOpen(fixture.path.clone(), reply)).map(|_| ());
    let restore = || direct(service, |reply| Request::RestoreRecovery(fixture.recovery.clone(), fixture.path.clone(), reply));
    let over = lowered::over_the_limit(&source); assert!(begin().unwrap_err().ends_with("Nothing was opened.")); drop(over);
    let (info, _) = fixture.open();
    let short = lowered::no_memory_left(&source);
    let views = (direct(service, |reply| Request::BookmarkEdit(info.id, 0, None, reply)).unwrap().view, direct(service, |reply| Request::PageLabelEdit(info.id, 0, None, reply)).unwrap().view);
    assert!(!views.0.editable && !views.1.editable && views.0.reason.is_some() && views.1.reason.is_some());
    assert!(bookmark(service, info.id, add("Lost")).err().unwrap().starts_with("There is not enough memory right now"));
    assert!(label(service, info.id, set("Lost-")).err().unwrap().starts_with("There is not enough memory right now"));
    assert_eq!((now(service, info.id), fixture.bytes()), (0, None), "nothing was recorded");
    drop(short);
    let _over = lowered::over_the_limit(&source);
    bookmark(service, info.id, add("Typed")).unwrap(); let edited = label(service, info.id, set("Typed-")).unwrap();
    let lists = |info: &DocumentInfo| {
        let bookmarks = direct(service, |reply| Request::BookmarkEdit(info.id, info.revision, None, reply)).unwrap().view.entries.into_iter().map(|entry| (entry.title, entry.depth, entry.page)).collect::<Vec<_>>();
        let labels = direct(service, |reply| Request::PageLabelEdit(info.id, info.revision, None, reply)).unwrap().view.ranges.into_iter().map(|range| (range.start_page, range.prefix)).collect::<Vec<_>>();
        (bookmarks, labels)
    };
    let (before, record) = (lists(&edited), fixture.bytes().unwrap());
    assert!(before.0.iter().any(|entry| entry.0 == "Typed") && before.1.iter().any(|range| range.1 == "Typed-"));
    direct(service, |reply| Request::Close(info.id, reply)).unwrap();
    let short = lowered::no_memory_left(&source);
    for error in [begin().unwrap_err(), restore().err().unwrap()] { assert!(error.ends_with("The recovered edits were kept."), "{error}"); }
    drop(short);
    let (offer, offered) = fixture.open(); assert!(offered, "it opens to offer its edits");
    let short = lowered::no_memory_left(&source);
    let error = direct(service, |reply| Request::KeepRecoveredEdits(offer.id, 0, reply)).err().unwrap(); assert!(error.ends_with("The recovered edits were kept."), "{error}");
    drop(short);
    assert_eq!(fixture.bytes().unwrap(), record, "the failures changed nothing");
    let kept = direct(service, |reply| Request::KeepRecoveredEdits(offer.id, 0, reply)).unwrap().document;
    assert_eq!((kept.revision, lists(&kept)), (edited.revision, before.clone()));
    direct(service, |reply| Request::Close(kept.id, reply)).unwrap();
    let restored = restore().unwrap().unwrap().accept().document;
    assert_eq!((restored.revision, lists(&restored)), (edited.revision, before));
}

/// Fill & Sign marks, which are encrypted, and the two lists, which are not, are one record and come back together.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn marks_bookmarks_and_labels_are_recovered_together() {
    let fixture = fixture(); let service = &fixture.service;
    let (mut info, _) = fixture.open();
    bookmark(service, info.id, add("Typed title")).unwrap(); info = label(service, info.id, set("Typed-")).unwrap();
    for (page, kind) in fill_service_tests::kinds() { info = fill_service_tests::place(service, &info, page, kind).unwrap(); }
    info = bookmark(service, info.id, add("Typed later")).unwrap();
    assert_eq!((info.outside_recovery, info.label_edits), (None, true));
    let stored = fixture.record();
    assert!(stored.active && stored.edit_state.marks.is_some() && stored.edit_state.outline.is_some() && stored.edit_state.labels.is_some());
    let bytes = fixture.bytes().unwrap();
    assert_eq!(u16::from_le_bytes(bytes[8..10].try_into().unwrap()), 7);
    let holds = |text: &str| bytes.windows(text.len()).any(|window| window == text.as_bytes());
    assert!(holds("Typed title") && holds("Typed-"));
    assert!(fill_service_tests::search(&fixture.recovery, "marks beside lists") >= 1);
    let marks = |info: &DocumentInfo| serde_json::to_value(direct(service, |reply| Request::Marks(info.id, info.revision, false, reply)).unwrap()).unwrap()["marks"].clone();
    let lists = |info: &DocumentInfo| {
        let titles = direct(service, |reply| Request::BookmarkEdit(info.id, info.revision, None, reply)).unwrap().view.entries.into_iter().map(|entry| (entry.title, entry.depth, entry.page)).collect::<Vec<_>>();
        let ranges = direct(service, |reply| Request::PageLabelEdit(info.id, info.revision, None, reply)).unwrap().view.ranges.into_iter().map(|range| (range.start_page, range.prefix, range.last_label)).collect::<Vec<_>>();
        (titles, ranges)
    };
    let saved = |info: &DocumentInfo, name: &str| { let path = fixture.folder.path().join(name); direct(service, |reply| Request::SaveAt(info.id, info.revision, None, path.clone(), reply)).unwrap(); std::fs::read(path).unwrap() };
    let (before, copy) = ((info.revision, marks(&info), lists(&info)), saved(&info, "before.pdf"));
    assert_eq!(before.1.as_array().unwrap().len(), fill_service_tests::kinds().len());
    direct(service, |reply| Request::Close(info.id, reply)).unwrap();
    let (info, offered) = fixture.open(); assert!(offered);
    let mut info = direct(service, |reply| Request::KeepRecoveredEdits(info.id, 0, reply)).unwrap().document;
    assert!((info.revision, marks(&info), lists(&info)) == before && info.outside_recovery.is_none());
    assert!(saved(&info, "after.pdf") == copy, "the saved copy is the same");
    // Taking one kind back leaves the other recorded.
    while info.can_undo { info = page(service, info.id, PageEdit::Undo).unwrap(); }
    let left = fixture.record(); assert!(left.active && left.edit_state.marks.is_none() && left.edit_state.outline.is_some() && left.edit_state.labels.is_some());
    page(service, info.id, PageEdit::Redo).unwrap(); bookmark(service, info.id, BookmarkOp::Undo).unwrap(); label(service, info.id, LabelOp::Undo).unwrap();
    let left = fixture.record(); assert!(left.active && left.edit_state.marks.is_some() && left.edit_state.outline.is_none() && left.edit_state.labels.is_none());
}

/// B11: when the record cannot be written, edit, Undo and Redo each leave everything as it was.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_failed_write_takes_the_edit_back_and_an_unconfirmed_one_locks_the_tab() {
    let fixture = fixture(); let service = &fixture.service;
    let (info, _) = fixture.open(); let id = info.id;
    bookmark(service, id, add("One")).unwrap(); bookmark(service, id, add("Two")).unwrap(); bookmark(service, id, BookmarkOp::Undo).unwrap();
    label(service, id, set("One-")).unwrap(); label(service, id, set("Two-")).unwrap(); label(service, id, LabelOp::Undo).unwrap();
    let before = fixture.state(&info);
    let writer = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true).write(true), 0).open(fixture.recovery.join(".smacrec-writer.lock")).unwrap();
    for op in [add("Three"), BookmarkOp::Undo, BookmarkOp::Redo] { assert!(bookmark(service, id, op).is_err()); assert_eq!(fixture.state(&info), before); }
    for op in [set("Three-"), LabelOp::Undo, LabelOp::Redo] { assert!(label(service, id, op).is_err()); assert_eq!(fixture.state(&info), before); }
    drop(writer);
    // The file on disk changed: a new edit is refused, and Undo still works.
    let source = std::fs::read(&fixture.path).unwrap(); std::fs::write(&fixture.path, b"other").unwrap();
    let refusal = bookmark(service, id, add("Three")).err().unwrap(); assert!(refusal.contains("changed outside the app") && refusal.ends_with("Save a copy of any unsaved edits, then close this tab and open the file again."), "{refusal}"); assert_eq!(fixture.state(&info), before);
    assert!(label(service, id, set("Three-")).err().unwrap().contains("changed outside the app")); assert_eq!(fixture.state(&info), before);
    label(service, id, LabelOp::Undo).unwrap(); label(service, id, LabelOp::Redo).unwrap();
    std::fs::write(&fixture.path, source).unwrap();
    let revision = now(service, id);
    crate::recovery_store::fail_next_verification_after_publish();
    let error = bookmark(service, id, BookmarkOp::Redo).err().unwrap();
    assert_eq!(error, format!("{RECOVERY_COMMITTED_REOPEN_REQUIRED}:{id}:{revision}:{}", revision + 1));
    assert!(direct(service, |reply| Request::DurablePageLabelEdit(id, revision + 1, (0, LabelOp::Undo), 0, reply)).err().unwrap().starts_with(RECOVERY_COMMITTED_REOPEN_REQUIRED));
    direct(service, |reply| Request::Close(id, reply)).unwrap();
    assert!(fixture.open().1, "the edit that was written is offered");
}

/// B14: over the size limit every kind of change is refused with one true message and the record still holds what the tab
/// holds. Save a Copy, removing something and Discard still work.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn a_change_too_large_to_record_changes_nothing_and_leaves_a_way_out() {
    let fixture = fixture(); let service = &fixture.service;
    let (info, _) = fixture.open(); let id = info.id;
    bookmark(service, id, add(&"b".repeat(400))).unwrap(); label(service, id, set(&"l".repeat(400))).unwrap();
    bookmark(service, id, BookmarkOp::Undo).unwrap();
    let marked = fill_service_tests::place(service, &DocumentInfo { revision: now(service, id), ..info.clone() }, 0, fill_service_tests::kinds().remove(1).1).unwrap();
    let before = fixture.state(&info); let size = before.1.as_ref().unwrap().len() as u64;
    crate::recovery_store::TEST_RECORD_LIMIT.store(size + 8, Ordering::Release);
    let refused = |result: Result<DocumentInfo, String>, what: &str| { assert_eq!(result.err().as_deref(), Some(RECOVERY_FULL), "{what}"); assert_eq!(fixture.state(&info), before, "{what}"); };
    refused(bookmark(service, id, add("Another")), "a bookmark"); refused(bookmark(service, id, BookmarkOp::Redo), "Redo of a bookmark");
    refused(label(service, id, LabelOp::Set { start_page: 3, style: None, prefix: "Another".into(), first: 1 }), "a label");
    refused(fill_service_tests::place(service, &marked, 1, fill_service_tests::kinds().remove(1).1), "a mark");
    refused(page(service, id, PageEdit::Crop { page: 0, crop: crate::editor::CropBox { left: 10.0, bottom: 10.0, right: 100.0, top: 100.0 } }), "a page edit");
    assert_eq!(fixture.record().revision, marked.revision, "the record holds what the tab holds");
    direct(service, |reply| Request::SaveAt(id, marked.revision, None, fixture.folder.path().join("copy.pdf"), reply)).unwrap();
    // Taking the mark back makes room; then an Undo that would grow the record is refused as well.
    page(service, id, PageEdit::Undo).unwrap(); label(service, id, LabelOp::Delete { start_page: 1 }).unwrap();
    crate::recovery_store::TEST_RECORD_LIMIT.store(fixture.bytes().unwrap().len() as u64, Ordering::Release);
    let before = fixture.state(&info);
    assert_eq!(label(service, id, LabelOp::Undo).err().as_deref(), Some(RECOVERY_FULL)); assert_eq!(fixture.state(&info), before);
    crate::recovery_store::TEST_RECORD_LIMIT.store(crate::recovery_store::MAX_RECORD_BYTES, Ordering::Release);
    label(service, id, LabelOp::Undo).unwrap();
    crate::recovery_store::TEST_RECORD_LIMIT.store(300, Ordering::Release);
    discard(service, id).unwrap(); direct(service, |reply| Request::Close(id, reply)).unwrap();
}
