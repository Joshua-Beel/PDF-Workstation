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
    direct(service, |reply| Request::DurableComment(info.id, info.revision, CommentMutation::PlaceMark(page, mark_at(0.2 + f64::from(info.revision as u32 % 9) * 0.07, kind)), u32::from(page), reply))
}
fn mark_at(y: f64, kind: FillKind) -> crate::fill_input::NewMark {
    let text = matches!(kind, FillKind::Text(_) | FillKind::Signature(Signature::Text(_)));
    crate::fill_input::NewMark { x: 0.2, y, size: (!text).then_some((0.4, 0.05)), colour: [0.0, 0.0, 0.6], kind }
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
    /// Another PDF in the same service, with no recovery record: PDFium can be bound only once in a process. The tab
    /// that was open must be closed.
    fn turn_to(&mut self, source: &[u8]) {
        for entry in std::fs::read_dir(&self.recovery).unwrap() { let path = entry.unwrap().path(); if path.extension().is_some_and(|extension| extension == "smacrec") { std::fs::remove_file(path).unwrap(); } }
        std::fs::write(&self.path, source).unwrap(); self.identity = recovery_source_identity(source).unwrap();
    }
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
    let mark = |kind: usize, y: f64| CommentMutation::PlaceMark(0, mark_at(y, kinds().remove(kind).1));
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

/// Marks beside the app's own saved shape and text box: a deletion is still a deletion after a crash, whatever the record's
/// version, no longer covers a mark, and does not stop pages from being removed. Marks are in the record, so they alone
/// do not make a tab one without crash recovery.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn marks_and_deletions_of_saved_items_are_recovered_together() {
    let mut first = EditSession::new(std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/welcome.pdf")).unwrap(), 6);
    let next = first.proposed_shape(0, crate::annotation_shapes::tests::square()).unwrap(); first.commit_comments(next);
    let next = first.proposed_text_box(0, crate::annotation_freetext_plan::tests::plain("Saved box")).unwrap(); first.commit_comments(next);
    let source = first.export(None).unwrap();
    let fixture = fixture_of(source.clone()); let service = &fixture.service;
    let edit = |info: &DocumentInfo, mutation| direct(service, |reply| Request::DurableComment(info.id, info.revision, mutation, 0, reply)).unwrap();
    let render = |info: &DocumentInfo| direct(service, |reply| Request::Render(info.id, 0, 480, reply)).unwrap();
    let covered = |info: &DocumentInfo| tauri::async_runtime::block_on(service.check_marks(info.id, info.revision)).unwrap().notices.len();
    let version = || u16::from_le_bytes(fixture.record_bytes()[8..10].try_into().unwrap());
    let again = |info: DocumentInfo, label: &str| {
        let drawn = render(&info); direct(service, |reply| Request::Close(info.id, reply)).unwrap();
        let (offered, offer, blocked) = fixture.open(); assert!(offer && blocked.is_none(), "{label}");
        let info = direct(service, |reply| Request::KeepRecoveredEdits(offered.id, 0, reply)).unwrap().document;
        assert!(info.dirty && info.outside_recovery.is_none() && render(&info) == drawn, "{label}: the same page after recovery"); info
    };
    let (info, _, _) = fixture.open();
    let saved = direct(service, |reply| Request::Annotations(info.id, info.revision, reply)).unwrap();
    let (shape, text_box) = (saved.shapes[0].id.clone(), saved.text_boxes[0].id.clone());

    let marked = edit(&info, CommentMutation::PlaceMark(0, mark_at(0.82, kinds().remove(0).1)));
    assert_eq!((marked.outside_recovery, version(), covered(&marked)), (None, MARKS_VERSION, 1), "over the saved shape");
    let marked = again(marked, "marks only");
    let deleted = edit(&marked, CommentMutation::DeleteShape(shape.clone()));
    assert_eq!((deleted.outside_recovery, version(), covered(&deleted)), (None, MARKS_VERSION, 0));
    let deleted = edit(&again(deleted, "shape deleted"), CommentMutation::DeleteTextBox(text_box.clone()));
    let deleted = again(deleted, "both deleted");
    let state = fixture.record().edit_state; let mut gone = state.pages[0].deleted.clone(); gone.sort(); let mut expected = vec![shape, text_box]; expected.sort();
    assert_eq!((gone, state.marks.as_ref().unwrap().content().unwrap().pages[0].items.len()), (expected, 1));
    let left = direct(service, |reply| Request::Annotations(deleted.id, deleted.revision, reply)).unwrap(); assert!(left.shapes.is_empty() && left.text_boxes.is_empty());

    // A bookmark beside them goes into the same record, which then is version 7.
    let bookmark = direct(service, |reply| Request::BookmarkEdit(deleted.id, deleted.revision, None, reply)).unwrap();
    let bookmark = direct(service, |reply| Request::BookmarkEdit(deleted.id, deleted.revision, Some((bookmark.view.version, crate::outline_edit::BookmarkOp::Add { page: 0, title: "Mine".into(), after: None })), reply)).unwrap();
    assert_eq!((bookmark.document.outside_recovery, version()), (None, 7));

    let fewer = direct(service, |reply| Request::DurableEdit(deleted.id, PageEdit::Delete { pages: vec![3] }, 0, reply)).unwrap();
    let copy = fixture.folder.path().join("copy.pdf");
    let saved = direct(service, |reply| Request::SaveAt(fewer.id, fewer.revision, None, copy.clone(), reply)).unwrap(); assert_eq!(saved.document.outside_recovery, None);
    let copy = std::fs::read(copy).unwrap(); let holds = |part: &[u8]| copy.windows(part.len()).any(|window| window == part);
    assert!(holds(b"PdfWorkstationMarks") && !holds(b"Saved box") && lopdf::Document::load_mem(&copy).unwrap().get_pages().len() == 5);
    assert_eq!(std::fs::read(&fixture.path).unwrap(), source);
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

/// How long a whole edit takes, with its recovery record, as one PDF gets more signatures. The rotation touches no
/// mark. Run alone in a release build.
#[test]
#[ignore = "a measurement to run by hand in a release build"]
fn time_of_a_whole_edit_with_signatures() {
    let noise = |seed: u32, width: u32, height: u32| {
        let mut seed = seed;
        let rgba: Vec<u8> = (0..width * height).flat_map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; [seed as u8, (seed >> 8) as u8, (seed >> 16) as u8, 255] }).collect();
        FillKind::Signature(Signature::Image(Arc::new(FillImage::from_rgba(width, height, &rgba).unwrap())))
    };
    let drawing = || FillKind::Signature(Signature::Strokes(Arc::new(Strokes::new((0..4).map(|stroke| (0..150).map(|point| (point as f32 / 150.0, (point * (stroke + 3) % 97) as f32 / 97.0)).collect()).collect(), 2.0).unwrap())));
    let cases: Vec<(&str, Vec<FillKind>)> = vec![("no signature", vec![]), ("one drawn signature", vec![drawing()]), ("and one picture of 0.4 MB", vec![noise(5, 480, 270)]), ("and four pictures of 0.9 MB", (1..5).map(|seed| noise(seed, 640, 480)).collect())];
    let fixture = fixture(); let service = &fixture.service; let (mut info, _, _) = fixture.open();
    for (label, kinds) in cases {
        for kind in kinds { info = place(service, &info, 0, kind).unwrap(); }
        let mut best = [std::time::Duration::MAX; 2];
        for _ in 0..4 {
            let started = std::time::Instant::now(); info = place(service, &info, 1, FillKind::Mark { mark: Mark::Tick, width: 1.5 }).unwrap(); best[0] = best[0].min(started.elapsed());
            let started = std::time::Instant::now(); info = direct(service, |reply| Request::DurableEdit(info.id, PageEdit::Rotate { pages: vec![2], clockwise: true }, 0, reply)).unwrap(); best[1] = best[1].min(started.elapsed());
        }
        println!("{label}: record {:.2} MB, tick {:.0?}, rotation {:.0?}", fixture.record_bytes().len() as f64 / 1e6, best[0], best[1]);
    }
}

fn list(service: &PdfService, info: &DocumentInfo, check: bool) -> crate::fill_input::MarkList { direct(service, |reply| Request::Marks(info.id, info.revision, check, reply)).unwrap() }
/// A mark as the window sends it, through the same steps as the command.
fn command(service: &PdfService, info: &DocumentInfo, page: u16, mark: serde_json::Value) -> Result<DocumentInfo, String> {
    let mark = serde_json::from_value::<crate::fill_input::MarkInput>(mark).unwrap().resolve(&crate::signature_picture::SignaturePictures::default())?;
    tauri::async_runtime::block_on(service.place_mark(info.id, info.revision, page, mark, u32::from(page)))
}
fn update(service: &PdfService, info: &DocumentInfo, id: &str, change: serde_json::Value) -> Result<DocumentInfo, String> { tauri::async_runtime::block_on(service.update_mark(info.id, info.revision, id.into(), serde_json::from_value(change).unwrap(), 0)) }
fn text(x: f64, y: f64, text: &str) -> serde_json::Value { serde_json::json!({ "x": x, "y": y, "colour": [0, 0, 0.6], "kind": { "text": { "text": text, "size": 12 } } }) }

/// The commands: place, list, change, delete, undo; a stale revision and a refusal change nothing; a form, whose
/// comments are refused, takes marks; the warnings before a save.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn marks_are_placed_changed_and_checked_through_the_commands() {
    let block = tauri::async_runtime::block_on::<std::pin::Pin<Box<dyn std::future::Future<Output = Result<DocumentInfo, String>>>>>;
    let form = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/reportlab-mixed-fields.pdf")).unwrap();
    let mut fixture = fixture();
    for (name, source, comments) in [("sample", std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/welcome.pdf")).unwrap(), true), ("form", form, false)] {
        fixture.turn_to(&source); let service = &fixture.service; let (info, _, _) = fixture.open();
        assert_eq!(direct(service, |reply| Request::Annotations(info.id, 0, reply)).unwrap().status == "supported", comments, "{name}");
        let empty = list(service, &info, true); assert_eq!((empty.reason, empty.unprotected, empty.marks.len()), (None, false, 0));
        let placed = command(service, &info, 0, text(0.2, 0.3, "Typed")).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(placed.dirty && placed.can_undo && fixture.record().edit_state.marks.is_some());
        let mark = list(service, &placed, false).marks.remove(0); let rect = mark.rect.unwrap();
        assert_eq!((mark.kind, mark.text.as_deref(), mark.page), ("text", Some("Typed"), 0)); assert!((rect.x - 0.2).abs() < 1e-4 && (rect.y - 0.3).abs() < 1e-4);
        // Refused: a stale revision, a mark that is gone, text off the page. The plan, the revision and the record stay.
        let record = fixture.record_bytes();
        for refused in [command(service, &info, 0, text(0.2, 0.3, "x")), update(service, &info, &mark.id, serde_json::json!({ "text": "x" })), update(service, &placed, "gone", serde_json::json!({ "text": "x" })), command(service, &placed, 0, text(0.99, 0.3, "Too long")), command(service, &placed, 99, text(0.2, 0.3, "x")), update(service, &placed, &mark.id, serde_json::json!({ "line": 2 }))] { assert!(refused.is_err()); }
        direct(service, |reply| Request::CheckRevision(info.id, placed.revision, reply)).unwrap(); assert_eq!(fixture.record_bytes(), record);
        // A turned page: the mark turns with it, and moves as the page is shown.
        let turned = direct(service, |reply| Request::DurableEdit(info.id, PageEdit::Rotate { pages: vec![0], clockwise: true }, 0, reply)).unwrap();
        assert_eq!(list(service, &turned, false).marks[0].turned, 1);
        let moved = update(service, &turned, &mark.id, serde_json::json!({ "x": 0.5, "y": 0.1, "text": "Longer text" })).unwrap();
        let now = list(service, &moved, false).marks.remove(0); assert_eq!((now.id.as_str(), now.text.as_deref()), (mark.id.as_str(), Some("Longer text"))); assert!((now.rect.unwrap().x - 0.5).abs() < 1e-4);
        assert_eq!(direct(service, |reply| Request::MarkCheck(info.id, moved.revision, reply)).unwrap(), crate::fill_input::MarkCheck { marks: 1, notices: Vec::new() });
        let cropped = direct(service, |reply| Request::DurableCrop(info.id, 0, moved.revision, CropRect { x: 0.0, y: 0.5, width: 1.0, height: 0.5 }, 0, reply)).unwrap();
        let check = direct(service, |reply| Request::MarkCheck(info.id, cropped.revision, reply)).unwrap(); assert_eq!((check.marks, check.notices[0].kind, check.notices[0].page), (1, "hidden", 0), "{name}");
        assert!(direct(service, |reply| Request::MarkCheck(info.id, moved.revision, reply)).is_err() && direct(service, |reply| Request::Marks(info.id, moved.revision, false, reply)).is_err(), "stale");
        let copy = fixture.folder.path().join("copy.pdf"); direct(service, |reply| Request::SaveAt(info.id, cropped.revision, None, copy.clone(), reply)).unwrap();
        assert!(std::fs::read(&copy).unwrap().windows(19).any(|part| part == b"PdfWorkstationMarks") && std::fs::read(&fixture.path).unwrap() == source);
        // A saved copy leaves the marks in recovery (A-20); deleting the mark removes it there too.
        assert!(fixture.record().edit_state.marks.is_some());
        let deleted = block(Box::pin({ let service = service.clone(); let id = mark.id.clone(); let (doc, revision) = (info.id, cropped.revision); async move { service.delete_mark(doc, revision, id, 0).await } })).unwrap();
        assert!(list(service, &deleted, false).marks.is_empty() && fixture.record().edit_state.marks.is_none());
        direct(service, |reply| Request::Close(info.id, reply)).unwrap();
        std::fs::remove_file(copy).unwrap();
    }
}

/// A-1, A-2, A-13: a file that cannot take marks says why before anything is placed and again when it is tried; its
/// plan, revision and recovery folder stay as they were. A PDF unlocked with its owner password can take them.
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn protected_and_signed_files_refuse_marks_through_the_command() {
    let welcome = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/welcome.pdf")).unwrap();
    let changed = |change: &dyn Fn(&mut lopdf::Document)| { let mut document = lopdf::Document::load_mem(&welcome).unwrap(); change(&mut document); let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes };
    use lopdf::{dictionary, Object};
    let locked = changed(&|document| {
        document.trailer.set("ID", vec![Object::string_literal("fill-test-id"), Object::string_literal("fill-test-id")]);
        let version = lopdf::EncryptionVersion::V2 { document: &*document, owner_password: "owner", user_password: "", key_length: 128, permissions: lopdf::Permissions::PRINTABLE };
        let state = lopdf::EncryptionState::try_from(version).unwrap(); document.encrypt(&state).unwrap();
    });
    let form = |form: lopdf::Dictionary| changed(&move |document| document.catalog_mut().unwrap().set("AcroForm", form.clone()));
    let mut fixture = fixture();
    for (name, source, reason) in [
        ("encrypted", locked.clone(), "Encrypted"),
        ("signed", form(dictionary! { "Fields" => vec![dictionary! { "FT" => "Sig", "V" => dictionary! { "Type" => "Sig" } }.into()] }), "Signed or certified"),
        ("append only", form(dictionary! { "Fields" => Object::Array(Vec::new()), "SigFlags" => 3 }), "Signed or certified"),
        ("certified", changed(&|document| document.catalog_mut().unwrap().set("Perms", dictionary! {})), "Signed or certified"),
        ("XFA", form(dictionary! { "Fields" => Object::Array(Vec::new()), "XFA" => Object::string_literal("x") }), "XFA"),
        ("PDF/A", changed(&|document| document.catalog_mut().unwrap().set("OutputIntents", vec![dictionary! { "S" => "GTS_PDFA1" }.into()])), "PDF/A"),
    ] {
        fixture.turn_to(&source); let service = &fixture.service; let (info, _, _) = fixture.open();
        let before = direct(service, |reply| Request::Render(info.id, 0, 300, reply)).unwrap();
        let listed = list(service, &info, true); assert!(listed.reason.as_ref().is_some_and(|text| text.contains(reason)), "{name}: {:?}", listed.reason);
        assert_eq!(command(service, &info, 0, text(0.2, 0.3, "Refused")).err(), listed.reason, "{name}");
        direct(service, |reply| Request::CheckRevision(info.id, 0, reply)).unwrap();
        assert!(list(service, &info, false).marks.is_empty() && direct(service, |reply| Request::Render(info.id, 0, 300, reply)).unwrap() == before, "{name}");
        assert!(!std::fs::read_dir(&fixture.recovery).unwrap().any(|entry| entry.unwrap().path().extension().is_some_and(|extension| extension == "smacrec")), "{name}");
        assert_eq!(std::fs::read(&fixture.path).unwrap(), source);
        direct(service, |reply| Request::Close(info.id, reply)).unwrap();
    }
    fixture.turn_to(&locked); let service = &fixture.service; let (info, _, _) = fixture.open();
    tauri::async_runtime::block_on(service.owner_unlock(info.id, 0, "owner".into())).unwrap();
    let listed = list(service, &info, true); assert_eq!((listed.reason, listed.unprotected), (None, true));
    let placed = command(service, &info, 0, text(0.2, 0.3, "Unlocked")).unwrap(); assert!(placed.dirty);
    assert!(!std::fs::read_dir(&fixture.recovery).unwrap().any(|entry| entry.unwrap().path().extension().is_some_and(|extension| extension == "smacrec")), "no recovery for an unlocked file");
}

/// A-4 through the real commands: what works from the rendered page shows the marks, what works from the file refuses,
/// and the large OCR job refuses to start or resume before it makes a folder (F1).
#[test]
#[ignore = "uses an isolated recovery-root worker and must run alone because PDFium binding is process-global"]
fn every_other_command_shows_the_marks_or_refuses() {
    use crate::{ocr::OcrPageRequest, ocr_process::{OcrCancellation, OcrOperation}};
    let fixture = fixture(); let service = &fixture.service; let (info, _, _) = fixture.open();
    let page_image = |info: &DocumentInfo, name: &str| { let path = fixture.folder.path().join(name); direct(service, |reply| Request::ExportPageImage(info.id, info.revision, 0, 72, PageImageFormat::Png, path.clone(), reply)).unwrap(); std::fs::read(path).unwrap() };
    let printed = |info: &DocumentInfo| { let snapshot = direct(service, |reply| Request::BeginPrint(info.id, info.revision, reply)).unwrap(); let bitmap = service.print_render_blocking(snapshot.token, 0, 300, 400).unwrap().bgra; direct(service, |reply| Request::EndPrint(snapshot.token, reply)).unwrap(); bitmap };
    let raster = |info: &DocumentInfo| { let cancellation = OcrCancellation::default(); let operation = OcrOperation::try_begin(&cancellation).unwrap(); let raster = direct(service, |reply| Request::OcrRaster(OcrPageRequest { document_id: info.id, revision: info.revision, page: 0 }, cancellation, operation.worker_hold(), reply)); drop(operation); raster.map(|raster| raster.p6) };
    let large = |info: &DocumentInfo| { let cancellation = OcrCancellation::default(); let operation = OcrOperation::try_begin(&cancellation).unwrap(); let raster = direct(service, |reply| Request::OcrJobRaster(OcrPageRequest { document_id: info.id, revision: info.revision, page: 0 }, cancellation, operation.worker_hold(), reply)); drop(operation); raster.map(|_| ()) };
    let redacted = |info: &DocumentInfo| { let mut plan = service.redaction_plan_blocking(info.id, info.revision, vec![serde_json::from_value(serde_json::json!({ "page": 0, "rectangles": [{ "x": 1, "y": 1, "width": 5, "height": 5 }] })).unwrap()], None).unwrap(); service.redaction_page_blocking(info.id, info.revision, 0, plan.pages.remove(0)).unwrap().pixels_sha256() };
    let compared = |info: &DocumentInfo| { let source = CombineSource { id: info.id, revision: info.revision }; let state = tauri::async_runtime::block_on(service.compare_source(source)).unwrap(); match tauri::async_runtime::block_on(service.compare_page(source, 0)).unwrap() { crate::compare::PageRead::Text(page) => (state.unsaved, page.reliable, page.text), other => panic!("{other:?}") } };
    let jobs_folder = fixture.folder.path().join("ocr-jobs");
    let jobs = crate::large_ocr_commands::LargeOcrJobs::new(service.clone(), fixture.folder.path().join("no-resources"), jobs_folder.clone());
    let start = |info: &DocumentInfo| tauri::async_runtime::block_on(crate::large_ocr_source(&jobs, info.id, info.revision)).map(|_| ());
    let before = (page_image(&info, "before.png"), printed(&info), raster(&info).unwrap(), redacted(&info));
    start(&info).unwrap(); large(&info).unwrap(); let (unsaved, reliable, words) = compared(&info); assert!(!unsaved && !words.contains("Shown everywhere"));

    let marked = command(service, &info, 0, text(0.2, 0.3, "Shown everywhere")).unwrap();
    assert!(page_image(&marked, "after.png") != before.0, "page image"); assert!(printed(&marked) != before.1, "print");
    assert!(raster(&marked).unwrap() != before.2, "OCR of a page"); assert!(redacted(&marked) != before.3, "redaction");
    let read = compared(&marked); assert!(read.0 && read.1 == reliable && read.2.contains("Shown everywhere"), "comparing reads typed text");
    assert_eq!(start(&marked).unwrap_err(), crate::editor::MARKS_JOB_REFUSAL); assert_eq!(large(&marked).unwrap_err(), crate::editor::MARKS_JOB_REFUSAL);
    assert!(!jobs_folder.exists() || std::fs::read_dir(&jobs_folder).unwrap().next().is_none(), "no job folder");
    let refused = |result: Result<(), String>, reason: &str| { let error = result.unwrap_err(); assert!(error.contains(reason), "{reason}: {error}"); };
    refused(direct(service, |reply| Request::InspectTextReplacement(info.id, marked.revision, 0, reply)).map(|_| ()), "unedited");
    refused(direct(service, |reply| Request::InspectImageReplacement(info.id, marked.revision, 0, reply)).map(|_| ()), "unedited");
    let fields = direct(service, |reply| Request::FormFields(info.id, marked.revision, reply)).unwrap(); assert!(fields.status != "supported");

    // Combined, inserted and replaced copies hold the marks of the PDF they come from.
    let other = fixture.folder.path().join("other.pdf");
    let mut second = lopdf::Document::load(&fixture.path).unwrap(); let title = second.add_object(lopdf::dictionary! { "Title" => lopdf::Object::string_literal("Second") }); second.trailer.set("Info", title); second.save(&other).unwrap();
    let second = direct(service, |reply| Request::Open(other.clone(), reply)).unwrap().accept();
    let source = |info: &DocumentInfo| CombineSource { id: info.id, revision: info.revision };
    let written = |name: &str, request: &dyn Fn(PathBuf, Reply<ReplyLease<SavedCopy>>) -> Request| {
        let path = fixture.folder.path().join(name);
        let copy = direct(service, |reply| request(path.clone(), reply)).map(ReplyLease::accept).unwrap_or_else(|error| panic!("{name}: {error}")).document;
        let (unsaved, _, words) = compared(&copy); assert!(!unsaved && words.contains("Shown everywhere"), "{name}");
        direct(service, |reply| Request::Close(copy.id, reply)).unwrap();
    };
    written("combined.pdf", &|path, reply| Request::Combine(source(&marked), source(&second), path, reply));
    written("inserted.pdf", &|path, reply| Request::InsertPages(source(&second), source(&marked), 0, path, reply));
    written("replaced.pdf", &|path, reply| Request::ReplacePages(source(&second), source(&marked), 0, 1, path, reply));

    // Undone, everything is as it was.
    let undone = direct(service, |reply| Request::DurableEdit(info.id, PageEdit::Undo, 0, reply)).unwrap();
    start(&undone).unwrap(); large(&undone).unwrap(); assert!(printed(&undone) == before.1);
}
