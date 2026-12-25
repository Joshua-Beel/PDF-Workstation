//! Marks and signatures through a real worker and its recovery folder (SM7 A-17 to A-19). Each starts a worker with
//! its own folder, so each runs alone.
use super::*;
use crate::fill_items::{FillImage, FillKind, FillText, Mark, Signature, Strokes};
use crate::recovery_journal::{RecoveryMarks, MARKS_VERSION, PROTECTED_RECORD_NOTICE};
use std::sync::Arc;

pub(super) const TYPED: &str = "Typed Secret";
pub(super) const SIGNED: &str = "Signed Secret";

fn picture() -> Arc<FillImage> {
    let mut seed = 77u32;
    let rgba: Vec<u8> = (0..60 * 30 * 4).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as u8 }).collect();
    Arc::new(FillImage::from_rgba(60, 30, &rgba).unwrap())
}
/// Every kind of mark, for pages 0 to 2.
pub(super) fn kinds() -> Vec<(u16, FillKind)> {
    let (image, drawn) = (picture(), Arc::new(Strokes::new(vec![vec![(0.0, 0.0), (0.123_456_79, 0.987_654_3), (1.0, 0.2)]], 2.0).unwrap()));
    let mut kinds = vec![
        (0, FillKind::Text(FillText { text: TYPED.into(), size: 12.0 })), (0, FillKind::Signature(Signature::Image(image.clone()))),
        (1, FillKind::Signature(Signature::Text(FillText { text: SIGNED.into(), size: 14.0 }))), (1, FillKind::Signature(Signature::Strokes(drawn))), (1, FillKind::Signature(Signature::Image(image))),
    ];
    kinds.extend([Mark::Tick, Mark::Cross, Mark::Dot, Mark::Line, Mark::Box].map(|mark| (2, FillKind::Mark { mark, width: 1.5 })));
    kinds
}
pub(super) fn place(service: &PdfService, info: &DocumentInfo, page: u16, kind: FillKind) -> Result<DocumentInfo, String> {
    let mutation = CommentMutation::PlaceMark { page, x: 0.2, y: 0.2 + f64::from(info.revision as u32 % 9) * 0.07, width: 0.4, height: 0.05, colour: [0.0, 0.0, 0.6], kind };
    direct(service, |reply| Request::DurableComment(info.id, info.revision, mutation, u32::from(page), reply))
}
pub(super) fn direct<T>(service: &PdfService, request: impl FnOnce(Reply<T>) -> Request) -> Result<T, String> {
    let (reply, receiver) = oneshot::channel();
    service.sender.send(request(reply)).map_err(|error| error.to_string())?;
    receiver.blocking_recv().map_err(|error| error.to_string())?
}
/// The byte strings that must be in no file: the texts, parts of the stored picture, and one point of the drawing.
pub(super) fn secrets() -> Vec<Vec<u8>> {
    let image = picture();
    vec![TYPED.into(), SIGNED.into(), image.rgb()[200..248].to_vec(), image.alpha().unwrap()[200..248].to_vec(), [0.123_456_79f32, 0.987_654_3].iter().flat_map(|value| value.to_le_bytes()).collect()]
}
/// Searches every file under `folder` for the secrets as they are, as UTF-16, as hexadecimal and as base64. Returns
/// how many files it read, so a search of nothing is noticed.
pub(super) fn search(folder: &std::path::Path, when: &str) -> usize {
    use base64::{engine::general_purpose::STANDARD_NO_PAD, Engine as _};
    let forms: Vec<Vec<u8>> = secrets().iter().flat_map(|secret| {
        let hex: String = secret.iter().map(|byte| format!("{byte:02X}")).collect();
        let mut forms = vec![secret.clone(), secret.iter().flat_map(|byte| [*byte, 0]).collect(), hex.to_lowercase().into_bytes(), hex.into_bytes()];
        forms.extend((0..3).map(|skip| { let part = &secret[skip..]; STANDARD_NO_PAD.encode(&part[..part.len() / 3 * 3]).into_bytes() }));
        forms
    }).collect();
    let mut read = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { read += search(&path, when); continue; }
        // A lock file another handle holds cannot be read. Its size can, and it is always empty.
        let bytes = match std::fs::read(&path) { Ok(bytes) => bytes, Err(_) => { assert!(path.extension().is_some_and(|name| name == "lock") && std::fs::metadata(&path).unwrap().len() == 0); continue } };
        for form in &forms { assert!(!bytes.windows(form.len()).any(|window| window == form), "{when}: {}", path.display()); }
        read += 1;
    }
    read
}

struct Fixture { recovery: PathBuf, path: PathBuf, identity: crate::recovery_journal::SourceIdentity, service: PdfService, folder: tempfile::TempDir }
fn fixture() -> Fixture { fixture_of(std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/welcome.pdf")).unwrap()) }
fn fixture_of(source: Vec<u8>) -> Fixture {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let folder = tempfile::tempdir().unwrap();
    let (recovery, path) = (folder.path().join("recovery"), folder.path().join("source.pdf"));
    std::fs::create_dir(&recovery).unwrap();
    std::fs::write(&path, &source).unwrap();
    let service = PdfService::start_worker(manifest.join("resources/pdfium/bin/pdfium.dll"), 4096, Some(recovery.clone()));
    Fixture { recovery, path, identity: recovery_source_identity(&source).unwrap(), service, folder }
}
impl Fixture {
    /// The tab, whether edits were offered, and why the PDF opened view-only.
    fn open(&self) -> (DocumentInfo, bool, Option<&'static str>) {
        match direct(&self.service, |reply| Request::BeginOpen(self.path.clone(), reply)).unwrap().accept() {
            OpenResult::Opened { document, recovery, blocked, .. } => (document, recovery.is_some(), blocked.map(|blocked| { assert_eq!((blocked.kind == "protected"), blocked.notice == PROTECTED_RECORD_NOTICE); blocked.kind })),
            OpenResult::PasswordRequired { .. } => panic!("the fixture has no password"),
        }
    }
    fn placed(&self, mut info: DocumentInfo) -> DocumentInfo { for (page, kind) in kinds() { info = place(&self.service, &info, page, kind).unwrap(); } info }
    fn record_bytes(&self) -> Vec<u8> { std::fs::read(self.record_path()).unwrap() }
    fn record_path(&self) -> PathBuf { std::fs::read_dir(&self.recovery).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.extension().is_some_and(|extension| extension == "smacrec")).expect("a recovery record") }
    fn record(&self) -> crate::recovery_journal::RecoveryRecord { crate::recovery_store::read_recovery(&self.recovery, self.identity, None, 0).unwrap().unwrap() }
    /// After an emptied record: nothing of the marks, encrypted or not.
    fn assert_emptied(&self, when: &str) {
        let (record, bytes) = (self.record(), self.record_bytes());
        assert!(!record.active && record.edit_state.pages.is_empty() && record.edit_state.marks.is_none() && bytes.len() < 256, "{when}: {} bytes", bytes.len());
        assert!(search(&self.recovery, when) >= 1);
    }
}

#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn nothing_readable_of_a_signature_is_left_after_save_undo_discard_close_or_a_failure() {
    let fixture = fixture(); let service = &fixture.service;
    let (info, _, _) = fixture.open();
    let info = fixture.placed(info);
    assert_eq!(u16::from_le_bytes(fixture.record_bytes()[8..10].try_into().unwrap()), MARKS_VERSION);
    assert_eq!(fixture.record().edit_state.marks.unwrap().content().unwrap().pages.len(), 3);
    assert!(search(&fixture.recovery, "after editing") >= 1);

    // A copy holds the marks; the recovery folder still does not show them, and a failed save leaves nothing behind.
    let copies = fixture.folder.path().join("copies"); std::fs::create_dir(&copies).unwrap();
    let failed = direct(service, |reply| Request::SaveAt(info.id, info.revision, None, copies.join(format!("{}.pdf", "x".repeat(300))), reply));
    assert!(failed.is_err()); assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 0, "a failed save");
    direct(service, |reply| Request::SaveAt(info.id, info.revision, None, copies.join("copy.pdf"), reply)).unwrap();
    assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 1);
    assert!(search(&fixture.recovery, "after a save") >= 1);

    // Undo to the start empties the record; redo writes the marks again.
    let mut undone = info.clone();
    while undone.can_undo { undone = direct(service, |reply| Request::DurableEdit(info.id, PageEdit::Undo, 0, reply)).unwrap(); }
    fixture.assert_emptied("after undo");
    let redone = direct(service, |reply| Request::DurableEdit(info.id, PageEdit::Redo, 0, reply)).unwrap();
    assert!(fixture.record().edit_state.marks.is_some());

    // A write that fails before anything is published: the edit is refused, the record stays as it was, no file is left.
    let before = fixture.record_bytes();
    let writer = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true).write(true), 0).open(fixture.recovery.join(".smacrec-writer.lock")).unwrap();
    assert!(place(service, &redone, 0, kinds().remove(1).1).is_err());
    drop(writer);
    direct(service, |reply| Request::CheckRevision(info.id, redone.revision, reply)).unwrap();
    assert_eq!(fixture.record_bytes(), before); search(&fixture.recovery, "after a failed write");
    let info = place(service, &redone, 0, kinds().remove(1).1).unwrap();

    direct(service, |reply| Request::DiscardRecovery(info.id, info.revision, reply)).unwrap();
    fixture.assert_emptied("after discard");
    direct(service, |reply| Request::Close(info.id, reply)).unwrap();
    fixture.assert_emptied("after close");

    // Closing without a decision keeps the record, still unreadable, and it is offered again.
    let (info, offered, _) = fixture.open(); assert!(!offered);
    fixture.placed(info.clone()); direct(service, |reply| Request::Close(info.id, reply)).unwrap();
    assert!(search(&fixture.recovery, "after closing without a decision") >= 1);
    let (info, offered, _) = fixture.open(); assert!(offered);
    let kept = direct(service, |reply| Request::KeepRecoveredEdits(info.id, 0, reply)).unwrap().document;
    // One mark removed: the record has one fewer.
    let content = fixture.record().edit_state.marks.unwrap(); let id = content.content().unwrap().pages[0].items[0].id.clone();
    direct(service, |reply| Request::DurableComment(kept.id, kept.revision, CommentMutation::DeleteMark(id), 0, reply)).unwrap();
    assert_eq!(fixture.record().edit_state.marks.unwrap().content().unwrap().pages[0].items.len(), 1);
}

/// Marks, text boxes and shapes in one PDF through the worker: after every edit the record holds them all, and a reopen
/// that keeps the edits shows the same page. A failed write of either kind changes nothing.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn marks_and_text_boxes_are_recovered_together_after_every_edit() {
    let (source, object) = crate::editor::text_box_tests::source(|_| ());
    let object = crate::annotation_shape_survey::AnnotationRef::from(object);
    let fixture = fixture_of(source.clone()); let service = &fixture.service;
    let own = |text: &str| CommentMutation::CreateTextBox(0, serde_json::from_value(serde_json::json!({ "rect": { "x": 0.1, "y": 0.6, "width": 0.3, "height": 0.1 }, "text": text })).unwrap());
    let shape = || CommentMutation::CreateShape(0, serde_json::from_value(serde_json::json!({ "kind": "square", "rect": { "x": 0.6, "y": 0.6, "width": 0.3, "height": 0.2 }, "stroke": [1, 0, 0], "width": 1, "opacity": 1 })).unwrap());
    let mark = |kind: usize, y: f64| CommentMutation::PlaceMark { page: 0, x: 0.2, y, width: 0.4, height: 0.05, colour: [0.0, 0.0, 0.6], kind: kinds().remove(kind).1 };
    let edit = |info: &DocumentInfo, mutation| direct(service, |reply| Request::DurableComment(info.id, info.revision, mutation, 0, reply));
    let render = |info: &DocumentInfo| direct(service, |reply| Request::Render(info.id, 0, 480, reply)).unwrap();
    let steps = vec![
        ("own text box", own("My own text"), 5), ("signature picture", mark(1, 0.05), 6), ("another app's text box moved", CommentMutation::MoveOtherTextBox(0, object, 0.05, 0.1), 6),
        ("typed text", mark(0, 0.12), 6), ("shape", shape(), 6), ("new text in the other box", CommentMutation::EditOtherTextBox(0, object, serde_json::from_value(serde_json::json!({ "text": "Changed" })).unwrap()), 6), ("drawn signature", mark(3, 0.4), 6),
    ];
    let (mut info, _, _) = fixture.open(); let mut last = render(&info);
    for (label, mutation, version) in steps {
        let next = edit(&info, mutation).unwrap_or_else(|error| panic!("{label}: {error}"));
        let drawn = render(&next); assert!(drawn != last, "{label} shows");
        assert_eq!(u16::from_le_bytes(fixture.record_bytes()[8..10].try_into().unwrap()), version, "{label}");
        direct(service, |reply| Request::Close(next.id, reply)).unwrap();
        let (offered, offer, blocked) = fixture.open(); assert!(offer && blocked.is_none(), "{label}");
        info = direct(service, |reply| Request::KeepRecoveredEdits(offered.id, 0, reply)).unwrap().document;
        assert!(info.dirty && render(&info) == drawn, "{label}: the same page after recovery"); last = drawn;
    }
    let state = fixture.record().edit_state;
    assert_eq!((state.pages[0].text_boxes.len(), state.pages[0].text_patches.len(), state.pages[0].shapes.len(), state.marks.as_ref().unwrap().content().unwrap().pages[0].items.len()), (1, 1, 1, 3));

    let before = fixture.record_bytes();
    let writer = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().read(true).write(true), 0).open(fixture.recovery.join(".smacrec-writer.lock")).unwrap();
    for mutation in [own("Later"), mark(0, 0.8)] { assert!(edit(&info, mutation).is_err()); }
    drop(writer);
    direct(service, |reply| Request::CheckRevision(info.id, info.revision, reply)).unwrap();
    assert!(fixture.record_bytes() == before && render(&info) == last);

    // A copy shows both; the original is untouched, and discarding empties the record of both.
    let copy = fixture.folder.path().join("copy.pdf");
    direct(service, |reply| Request::SaveAt(info.id, info.revision, None, copy.clone(), reply)).unwrap();
    let copy = std::fs::read(copy).unwrap(); let holds = |part: &[u8]| copy.windows(part.len()).any(|window| window == part);
    assert!(holds(b"PdfWorkstationMarks") && holds(b"My own text") && holds(b"Changed"));
    assert_eq!(std::fs::read(&fixture.path).unwrap(), source);
    direct(service, |reply| Request::DiscardRecovery(info.id, info.revision, reply)).unwrap();
    fixture.assert_emptied("after discard");
}

/// A-18: marks Windows does not decrypt for this user. The PDF opens for viewing with that notice; the record is kept
/// until the person sets it aside, and then it is still kept, under another name.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn marks_that_cannot_be_decrypted_open_the_pdf_view_only_with_a_notice() {
    let fixture = fixture(); let service = &fixture.service;
    let (info, _, _) = fixture.open();
    fixture.placed(info.clone()); direct(service, |reply| Request::Close(info.id, reply)).unwrap();
    let mut record = fixture.record();
    let content = record.edit_state.marks.as_ref().unwrap().content().unwrap().clone();
    record.edit_state.marks = Some(RecoveryMarks::seal(content, crate::recovery_journal::SourceIdentity { bytes: fixture.identity.bytes, sha256: [0; 32] }).unwrap());
    let bytes = crate::recovery_journal::encode_recovery(&record).unwrap(); std::fs::write(fixture.record_path(), &bytes).unwrap();

    let (info, offered, blocked) = fixture.open();
    assert_eq!((offered, blocked), (false, Some("protected")));
    assert!(place(service, &info, 0, kinds().remove(0).1).is_err());
    assert_eq!(fixture.record_bytes(), bytes);
    direct(service, |reply| Request::SetAsideRecovery(info.id, reply)).unwrap();
    let quarantine = std::fs::read_dir(&fixture.recovery).unwrap().map(|entry| entry.unwrap().path()).find(|path| path.is_dir()).expect("the quarantine folder");
    let kept: Vec<_> = std::fs::read_dir(quarantine).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(kept.len(), 1); assert_eq!(std::fs::read(&kept[0]).unwrap(), bytes);
    place(service, &info, 0, kinds().remove(0).1).unwrap();
    assert!(fixture.record().active);
}
