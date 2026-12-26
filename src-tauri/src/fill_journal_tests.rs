//! Marks in recovery records: SM7's A-17 to A-19 and the numbering rules. The tests that start a worker need PDFium
//! to themselves, so they are ignored and run one at a time.
use crate::editor::{CropBox, EditSession, PageEdit};
use crate::fill_items::{self, FillImage, FillKind, FillText, Mark, Signature, Strokes};
use crate::recovery_journal::{self as journal, *};
use crate::recovery_store::{read_recovery_classified, StoredRecovery, Unreadable};
use crate::service::{recovery_record, restore_recovery_session};
use std::sync::Arc;

const SOURCE: SourceIdentity = SourceIdentity { bytes: 1, sha256: [7; 32] };
const TYPED: &str = "Typed Secret \u{e9}";
const SIGNED: &str = "Signed Secret";

fn welcome() -> Vec<u8> { std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/resources/welcome.pdf")).unwrap() }
fn noise(length: usize, mut seed: u32) -> Vec<u8> { (0..length).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as u8 }).collect() }
fn picture() -> Arc<FillImage> { Arc::new(FillImage::from_rgba(40, 20, &noise(40 * 20 * 4, 9)).unwrap()) }
fn strokes() -> Arc<Strokes> { Arc::new(Strokes::new(vec![vec![(0.1, 0.2), (0.123_456_79, 0.987_654_3), (1.0, 0.0)], vec![(0.5, 0.5)]], 1.7).unwrap()) }
fn text(text: &str) -> FillText { FillText { text: text.into(), size: 11.3 } }
fn add(session: &mut EditSession, page: usize, kind: FillKind) {
    let rect = CropBox { left: 50.1, bottom: 60.7, right: 250.3, top: 160.9 };
    let next = session.proposed_fill(page, rect, (page % 4) as u8, [0.1, 0.2, 0.3], kind).unwrap();
    session.commit_comments(next);
}
/// Every kind of mark, on three pages, next to a note, a rotation and a moved page. The picture and the drawing are
/// each used twice.
fn marked() -> EditSession {
    let mut session = EditSession::new(welcome(), 6);
    session.apply(PageEdit::Move { from: 4, to: 0 }).unwrap();
    session.apply(PageEdit::Rotate { pages: vec![1], clockwise: true }).unwrap();
    let next = session.proposed_comment(Some((0, CropBox { left: 20.0, bottom: 20.0, right: 40.0, top: 40.0 })), None, Some("note")).unwrap(); session.commit_comments(next);
    let (image, drawn) = (picture(), strokes());
    for (page, kind) in [(0, FillKind::Signature(Signature::Image(image.clone()))), (0, FillKind::Text(text(TYPED))), (2, FillKind::Signature(Signature::Strokes(drawn.clone()))), (2, FillKind::Signature(Signature::Image(image))), (3, FillKind::Signature(Signature::Text(text(SIGNED)))), (3, FillKind::Signature(Signature::Strokes(drawn)))] { add(&mut session, page, kind); }
    for mark in [Mark::Tick, Mark::Cross, Mark::Dot, Mark::Line, Mark::Box] { add(&mut session, 3, FillKind::Mark { mark, width: 1.3 }); }
    session
}
fn encoded(session: &EditSession) -> Vec<u8> { encode_recovery(&recovery_record(session, SOURCE, 1, 0, 6).unwrap()).unwrap() }
fn decode(bytes: &[u8]) -> Result<RecoveryRecord, String> { decode_recovery(bytes, SOURCE, None, 0) }
fn version(bytes: &[u8]) -> u16 { u16::from_le_bytes([bytes[8], bytes[9]]) }

/// `bytes` with its encrypted block replaced, and the length and checksum put right.
fn with_block(bytes: &[u8], block: &str) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut state: serde_json::Value = serde_json::from_slice(&bytes[78..bytes.len() - 32]).unwrap();
    let old = state["marks"].as_str().unwrap().to_owned(); state["marks"] = block.into();
    let payload = String::from_utf8(bytes[78..bytes.len() - 32].to_vec()).unwrap().replace(&old, block);
    let mut frame = bytes[..74].to_vec();
    frame.extend((payload.len() as u32).to_le_bytes()); frame.extend(payload.as_bytes());
    let digest = Sha256::digest(&frame); frame.extend_from_slice(&digest);
    frame
}

/// Whether `bytes` holds `secret` as it is, as UTF-16, as hexadecimal, or as base64 at any alignment.
fn holds(bytes: &[u8], secret: &[u8]) -> bool {
    use base64::{engine::general_purpose::STANDARD_NO_PAD, Engine as _};
    let hex = |upper: bool| secret.iter().map(|byte| if upper { format!("{byte:02X}") } else { format!("{byte:02x}") }).collect::<String>().into_bytes();
    let mut forms = vec![secret.to_vec(), secret.iter().flat_map(|byte| [*byte, 0]).collect(), hex(true), hex(false)];
    for skip in 0..3 { let part = &secret[skip..]; forms.push(STANDARD_NO_PAD.encode(&part[..part.len() / 3 * 3]).into_bytes()); }
    forms.iter().any(|form| bytes.windows(form.len()).any(|window| window == form))
}
fn secrets() -> Vec<Vec<u8>> {
    let point: Vec<u8> = [0.123_456_79f32, 0.987_654_3].iter().flat_map(|value| value.to_le_bytes()).collect();
    vec![b"Typed Secret".to_vec(), SIGNED.as_bytes().to_vec(), picture().rgb()[100..160].to_vec(), picture().alpha().unwrap()[100..160].to_vec(), point]
}
/// A-17: the journal refuses nothing the model allows, and allows nothing it refuses.
#[test]
fn journal_limits_equal_the_models() {
    assert_eq!(journal::MAX_MARKS, fill_items::MAX_ITEMS);
    assert_eq!(journal::MAX_MARK_TEXT, fill_items::MAX_TEXT_CHARS);
    assert_eq!(journal::MARK_TEXT_SIZE, (fill_items::MIN_TEXT_SIZE, fill_items::MAX_TEXT_SIZE));
    assert_eq!(journal::MARK_LINE_WIDTH, (fill_items::MIN_LINE_WIDTH, fill_items::MAX_LINE_WIDTH));
    assert_eq!(journal::MAX_MARK_COORDINATE, fill_items::MAX_COORDINATE);
    assert_eq!((journal::MAX_SIGNATURE_STROKES, journal::MAX_SIGNATURE_POINTS, journal::MAX_RECORD_SIGNATURE_POINTS), (fill_items::MAX_STROKES, fill_items::MAX_STROKE_POINTS, fill_items::MAX_STROKE_POINTS_PER_DOCUMENT));
    assert_eq!((journal::MAX_PICTURE_SIDE, journal::MAX_PICTURE_PIXELS), (fill_items::MAX_IMAGE_SIDE, fill_items::MAX_IMAGE_PIXELS));
    assert_eq!((journal::MAX_PICTURE_BYTES, journal::MAX_RECORD_PICTURE_BYTES), (fill_items::MAX_IMAGE_BYTES, fill_items::MAX_IMAGE_BYTES_PER_DOCUMENT));
}

/// A-17, A-18 and rule 6: every kind comes back exactly, shared content stays shared, and nothing readable is
/// written. Windows encrypts differently each time, so two records of one plan differ in bytes and are still equal.
#[test]
fn every_kind_of_mark_is_restored_exactly_from_an_encrypted_record() {
    let session = marked();
    let bytes = encoded(&session);
    assert_eq!(version(&bytes), MARKS_VERSION);
    for secret in secrets() { assert!(!holds(&bytes, &secret)); }
    let record = decode(&bytes).unwrap();
    assert_ne!(bytes, encoded(&session));
    assert!(decode(&encoded(&session)).unwrap() == record && recovery_record(&session, SOURCE, 1, 0, 6).unwrap() == record);
    assert_eq!(encode_recovery(&record).unwrap(), bytes, "a record that was read encodes to its own bytes");
    let print = format!("{record:?}"); assert!(!print.contains("Secret") && print.contains("RecoveryMarks"));

    let mut fresh = EditSession::new(welcome(), 6);
    restore_recovery_session(&mut fresh, &record).unwrap();
    assert!(fresh.plan == session.plan && fresh.revision == session.revision);
    let shared = |plan: &[crate::editor::PageSpec]| match (&plan[0].fills[0].kind, &plan[2].fills[1].kind, &plan[2].fills[0].kind, &plan[3].fills[1].kind) {
        (FillKind::Signature(Signature::Image(a)), FillKind::Signature(Signature::Image(b)), FillKind::Signature(Signature::Strokes(c)), FillKind::Signature(Signature::Strokes(d))) => Arc::ptr_eq(a, b) && Arc::ptr_eq(c, d),
        _ => false,
    };
    assert!(shared(&session.plan) && shared(&fresh.plan));
    assert!(recovery_record(&fresh, SOURCE, 1, 0, 6).unwrap() == record);
    assert_eq!(fresh.export(None).unwrap(), session.export(None).unwrap());

    // A plan that differs in one letter is another record.
    let mut changed = marked().plan; std::mem::swap(&mut changed, &mut fresh.plan);
    let FillKind::Text(typed) = &mut fresh.plan[0].fills[1].kind else { panic!() }; typed.text.push('.');
    assert!(recovery_record(&fresh, SOURCE, 1, 0, 6).unwrap() != record);
}

/// Rules 2 and 3: what each version number means, for as long as records exist.
#[test]
fn each_version_number_keeps_its_content() {
    assert!(MARKS_VERSION > 4 && NEWEST_VERSION >= MARKS_VERSION);
    let mut session = EditSession::new(welcome(), 6);
    session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap(); assert_eq!(version(&encoded(&session)), 2);
    let next = session.proposed_comment(Some((0, CropBox { left: 20.0, bottom: 20.0, right: 40.0, top: 40.0 })), None, Some("note")).unwrap(); session.commit_comments(next);
    assert_eq!(version(&encoded(&session)), 3);
    let next = session.proposed_shape(0, crate::annotation_shapes::tests::square()).unwrap(); session.commit_comments(next);
    let before = encoded(&session); assert_eq!(version(&before), 4); assert!(!String::from_utf8_lossy(&before).contains("marks"));
    add(&mut session, 0, FillKind::Text(text(TYPED)));
    let bytes = encoded(&session); assert_eq!(version(&bytes), MARKS_VERSION);
    let mut fresh = EditSession::new(welcome(), 6); restore_recovery_session(&mut fresh, &decode(&bytes).unwrap()).unwrap(); assert!(fresh.plan == session.plan);
    let id = session.plan[0].fills[0].id.clone(); let next = session.proposed_fill_delete(&id).unwrap(); session.commit_comments(next);
    assert_eq!(version(&encoded(&session)), 4, "without marks the lower version is used again");
}

/// Rule 5: a record with marks still says which saved notes the user deleted.
#[test]
fn deletions_of_saved_notes_are_kept_beside_marks() {
    let mut first = EditSession::new(welcome(), 6);
    let next = first.proposed_comment(Some((0, CropBox { left: 20.0, bottom: 20.0, right: 40.0, top: 40.0 })), None, Some("saved")).unwrap(); first.commit_comments(next);
    let source = first.export(None).unwrap();
    let mut session = EditSession::new(source.clone(), 6);
    add(&mut session, 0, FillKind::Text(text(TYPED)));
    let id = session.plan[0].notes[0].id.clone();
    let next = session.proposed_comment(None, Some(&id), None).unwrap(); session.commit_comments(next);
    let record = decode(&encoded(&session)).unwrap(); assert_eq!(record.edit_state.pages[0].deleted, [id]);
    let mut fresh = EditSession::new(source, 6); restore_recovery_session(&mut fresh, &record).unwrap(); assert!(fresh.plan == session.plan);
    let mark = session.plan[0].fills[0].id.clone(); let next = session.proposed_fill_delete(&mark).unwrap(); session.commit_comments(next);
    assert_eq!(decode(&encoded(&session)).unwrap().edit_state.pages[0].deleted.len(), 1, "removing a mark adds no entry");
}

/// A-17: a damaged, altered or oversized block is refused, whatever its checksum says.
#[test]
fn damaged_and_oversized_blocks_are_refused() {
    let bytes = encoded(&marked());
    let record = decode(&bytes).unwrap();
    let content = record.edit_state.marks.as_ref().unwrap().content().unwrap().clone();
    let plain = content.plain_for_test();
    let block = |plain: &[u8]| with_block(&bytes, &seal_for_test(plain, SOURCE));
    assert!(decode(&block(&plain)).unwrap() == record, "the helper itself makes a good record");
    let refused = |plain: &[u8], what: &str| assert_eq!(decode(&block(plain)).unwrap_err(), "Recovery mark state is invalid.", "{what}");
    let length = u32::from_le_bytes(plain[..4].try_into().unwrap()) as usize;
    let json = std::str::from_utf8(&plain[4..4 + length]).unwrap();
    let edited = |json: &str| [&(json.len() as u32).to_le_bytes()[..], json.as_bytes(), &plain[4 + length..]].concat();
    let replaced = |from: &str, to: &str| { assert!(json.contains(from), "{from}"); edited(&json.replacen(from, to, 1)) };
    refused(&plain[..plain.len() - 1], "cut short");
    refused(&[&plain[..], b"x"].concat(), "longer");
    refused(&plain[..3], "no length"); refused(b"", "empty"); refused(&[0xff; 64], "a length past the end");
    refused(&edited(&format!("{json} ")), "white space");
    refused(&replaced("{\"pages\"", "{\"more\":1,\"pages\""), "an unknown field");
    refused(&replaced("{\"signature_picture\":0}", "{\"signature_picture\":1}"), "numbered out of order");
    refused(&replaced("{\"signature_picture\":0}", "{\"tick\":{\"width\":25.0}}"), "too wide");
    refused(&replaced("\"turns\":0", "\"turns\":4"), "turns");
    refused(&replaced("\"size\":11.3", "\"size\":301.0"), "text size");
    refused(&replaced("Typed", "Ty\\n"), "a line break");
    refused(&replaced("Typed", &"x".repeat(1_001)), "long text");
    refused(&replaced("\"width\":40", "\"width\":2001"), "a large picture");
    refused(&replaced("\"source\":4", "\"source\":5"), "pages out of order");
    let first = &content.pages[0].items[0].id; let second = &content.pages[0].items[1].id;
    refused(&replaced(second, first), "one ID twice");
    let mut unused = content.clone(); unused.drawings.push(content.drawings[0].clone()); refused(&unused.plain_for_test(), "an unused drawing");
    let mut outside = content.clone(); outside.drawings[0].strokes[0][0].0 = f32::NAN; refused(&outside.plain_for_test(), "a point outside the box");
    let mut many = content.clone(); many.pages[0].items = (0..1_001).map(|index| RecoveryMark { id: format!("00000000-0000-4000-8000-{index:012x}"), kind: RecoveryMarkKind::Tick { width: 1.0 }, ..content.pages[0].items[0].clone() }).collect(); refused(&many.plain_for_test(), "1,001 marks");
    let mut large = content.clone(); large.pictures[0].rgb = vec![0; journal::MAX_PICTURE_BYTES + 1]; refused(&large.plain_for_test(), "a picture over 1 MiB");
    assert!(decode(&with_block(&bytes, &"A".repeat(17 * 1024 * 1024))).unwrap_err().contains("malformed"), "refused while it is read");
    assert!(decode(&with_block(&bytes, "not base64")).is_err());
    let mut nobody = record.clone(); nobody.active = false; nobody.current_page = 0; nobody.edit_state.pages.clear();
    assert!(encode_recovery(&nobody).unwrap_err().contains("tombstone"), "an emptied record holds no marks");
    let mut elsewhere = record.clone(); elsewhere.edit_state.pages.remove(0); assert!(encode_recovery(&elsewhere).is_err(), "marks of a page the record does not keep");
    // A-15: at its limits a record still encodes and decodes; one more point does not.
    let mut full = content.clone();
    full.pages.truncate(1); full.pages[0].items = (0..16).map(|index| RecoveryMark { id: format!("00000000-0000-4000-8000-{index:012x}"), kind: RecoveryMarkKind::SignatureDrawing(index), ..content.pages[0].items[0].clone() }).collect();
    full.pictures.clear(); full.drawings = vec![MarkDrawing { strokes: vec![vec![(0.5, 0.5); journal::MAX_SIGNATURE_POINTS]], width: 1.0 }; 16];
    decode(&block(&full.plain_for_test())).unwrap();
    full.pages[0].items.push(RecoveryMark { id: "00000000-0000-4000-8000-0000000000ff".into(), kind: RecoveryMarkKind::SignatureDrawing(16), ..content.pages[0].items[0].clone() });
    full.drawings.push(MarkDrawing { strokes: vec![vec![(0.5, 0.5)]], width: 1.0 });
    refused(&full.plain_for_test(), "one point too many");
}

/// The picture bytes go into saved files as they are, so restore checks them against what the app could have made.
#[test]
fn a_forged_picture_is_not_restored() {
    let image = picture(); let (width, height) = image.size();
    let stored = |rgb: &[u8], alpha: Option<&[u8]>| FillImage::from_stored(width, height, rgb, alpha);
    assert!(stored(image.rgb(), image.alpha()).unwrap() == *image);
    assert!(stored(b"%PDF", None).is_err() && stored(image.alpha().unwrap(), None).is_err() && stored(image.rgb(), Some(image.rgb())).is_err());
    let clear = FillImage::from_rgba(2, 1, &[1, 2, 3, 0, 4, 5, 6, 255]).unwrap();
    let hidden = FillImage::from_rgba(2, 1, &[1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
    assert!(FillImage::from_stored(2, 1, clear.rgb(), clear.alpha()).is_ok());
    assert!(FillImage::from_stored(2, 1, hidden.rgb(), clear.alpha()).is_err(), "a colour under a clear pixel");

    let session = marked();
    let mut record = decode(&encoded(&session)).unwrap();
    let mut content = record.edit_state.marks.as_ref().unwrap().content().unwrap().clone(); content.pictures[0].rgb[50] ^= 1;
    record.edit_state.marks = Some(RecoveryMarks::seal(content, SOURCE).unwrap());
    let mut fresh = EditSession::new(welcome(), 6); let before = fresh.plan.clone();
    assert!(restore_recovery_session(&mut fresh, &decode(&encode_recovery(&record).unwrap()).unwrap()).unwrap_err().contains("damaged"));
    assert!(fresh.plan == before && !fresh.dirty());
}

/// The largest pictures, signatures and drawings that are taken together, on one page.
fn largest_record() -> (MarkContent, RecoveryRecord) {
    let id = |kind: u32, index: usize| format!("00000000-0000-4000-{:04x}-{index:012x}", 0x8000 + kind);
    let rect = RecoveryRect { left: 1.0, bottom: 1.0, right: 1_300.5, top: 9.25 };
    let mark = |index: usize, kind| RecoveryMark { id: id(1, index), rect, turns: 0, color: [0.1; 3], kind };
    let content = MarkContent {
        pages: vec![MarkedPage { source: 0, items: (0..4).map(|index| mark(index, RecoveryMarkKind::SignaturePicture(index as u32))).chain((0..16).map(|index| mark(4 + index, RecoveryMarkKind::SignatureDrawing(index as u32)))).collect() }],
        drawings: vec![MarkDrawing { strokes: vec![vec![(0.123_4, 0.567_8); journal::MAX_SIGNATURE_POINTS]], width: 1.0 }; 16],
        pictures: vec![MarkPicture { width: 1_000, height: 1_000, rgb: noise(journal::MAX_PICTURE_BYTES, 5), alpha: None }; 4],
    };
    let date = "D:20261205120000Z".to_owned();
    let drawings = (0..journal::MAX_RECORD_POINTS / journal::MAX_DRAWING_POINTS).map(|index| RecoveryDrawing { id: id(2, index), strokes: vec![PointBlob(vec![(0.1, 700.3); journal::MAX_DRAWING_POINTS])], width: 1.0, color: [0.0; 3], opacity: 1.0, created: date.clone(), modified: date.clone() }).collect();
    let record = RecoveryRecord { active: true, generation: 1, revision: 1, current_page: 0, source_pages: 1, source: SOURCE, edit_state: RecoveryEditState { pages: vec![RecoveryPage { drawings, ..Default::default() }], marks: Some(RecoveryMarks::seal(content.clone(), SOURCE).unwrap()), ..Default::default() } };
    (content, record)
}

/// SM7 B15: what version 7 adds at its largest, measured on encoded bytes. Every title and prefix is made of the characters
/// that grow most in the record (quotes and backslashes, with four-byte characters where the byte limit leaves room), object
/// numbers and pages are the longest there are, and the removed list is full.
#[test]
fn the_largest_bookmarks_and_labels_are_measured_beside_the_largest_marks() {
    const SOURCES: u32 = 65_536;
    let read = |bytes: &[u8]| journal::decode_format(bytes, SOURCE, journal::OVERLAY_VERSION);
    let size = |record: &RecoveryRecord| encode_recovery(record).map(|bytes| bytes.len());
    let title = |wide: usize| Some("\"\\".repeat((journal::MAX_BOOKMARK_TITLE - wide) / 2) + &"\u{1f4c4}".repeat(wide));
    let outline = journal::RecoveryOutline {
        entries: (0..journal::MAX_BOOKMARKS as u32).map(|index| journal::RecoveryBookmark { item: Some((u32::MAX - index, u16::MAX)), page: None, title: title(178), depth: (index as usize).min(journal::MAX_BOOKMARK_DEPTH - 1) as u8, open: false }).collect(), deleted: vec![],
    };
    let count = journal::MAX_LABEL_RANGES as u32;
    let labels = journal::RecoveryLabels {
        ranges: (0..count).map(|index| journal::RecoveryLabelRange { start: if index == 0 { 0 } else { SOURCES - 2 * count + index }, set: Some(journal::RecoveryLabelSet { style: Some(journal::RecoveryLabelStyle::RomanUpper), prefix: Some("\"\\".repeat(128)), first: journal::MAX_LABEL_FIRST }) }).collect(),
        removed: (SOURCES - count..SOURCES).collect(),
    };
    let (_, mut record) = largest_record();
    let before = size(&record).unwrap();
    record.edit_state.outline = Some(outline.clone());
    let bytes = encode_recovery(&record).unwrap(); assert!(read(&bytes).unwrap() == record);
    let with_bookmarks = bytes.len(); drop(bytes);
    // Labels need every page of the PDF in the record, so their own size is taken against the same pages without them.
    let pages = |first: RecoveryPage| std::iter::once(first).chain((1..SOURCES).map(|source| RecoveryPage { source, ..Default::default() })).collect::<Vec<_>>();
    let mut plain = RecoveryRecord { source_pages: SOURCES, edit_state: RecoveryEditState { pages: pages(RecoveryPage::default()), ..Default::default() }, ..record.clone() };
    let empty_pages = size(&plain).unwrap();
    plain.edit_state.labels = Some(labels.clone());
    let bytes = encode_recovery(&plain).unwrap(); assert!(read(&bytes).unwrap() == plain);
    let label_bytes = bytes.len() - empty_pages;
    record.source_pages = SOURCES; let first = record.edit_state.pages.remove(0); record.edit_state.pages = pages(first);
    record.edit_state.outline = None;
    let without = size(&record);
    record.edit_state.outline = Some(outline);
    let with_outline = size(&record);
    record.edit_state.labels = Some(labels);
    let everything = size(&record);
    println!("largest version 7: marks and drawings {before}, bookmarks +{}, labels +{label_bytes}, 65,536 plain pages {empty_pages}, all without lists {without:?}, all {everything:?}, limit 33554432", with_bookmarks - before);
    assert!(with_bookmarks - before < 3 * 512 * 1024 && label_bytes < 3 * 1024 * 1024);
    let too_large = Err("Recovery record is too large.".to_owned());
    // On 65,536 pages the largest marks and drawings fit alone, but not with the largest bookmarks, with or without labels.
    assert!(without.is_ok() && with_outline == too_large && everything == too_large);
}

/// A-17 and rule 7: the largest pictures, signatures and drawings together fit one record. With the longest texts
/// and notes as well they do not, and then no record is made, so the edit is refused.
#[test]
fn the_largest_combined_record_fits_or_is_refused() {
    let id = |kind: u32, index: usize| format!("00000000-0000-4000-{:04x}-{index:012x}", 0x8000 + kind);
    let (mut content, mut record) = largest_record();
    let rect = content.pages[0].items[0].rect;
    let mark = |index: usize, kind| RecoveryMark { id: id(1, index), rect, turns: 0, color: [0.1; 3], kind };
    let started = std::time::Instant::now();
    let bytes = encode_recovery(&record).unwrap();
    println!("largest record: {:.1} MiB, encoded in {:?}", bytes.len() as f64 / 1_048_576.0, started.elapsed());
    let started = std::time::Instant::now(); assert!(decode(&bytes).unwrap() == record); println!("decoded in {:?}", started.elapsed());
    content.pages[0].items.extend((20..journal::MAX_MARKS).map(|index| mark(index, RecoveryMarkKind::Text { text: "\u{e9}".repeat(journal::MAX_MARK_TEXT), size: 2.0 })));
    record.edit_state.marks = Some(RecoveryMarks::seal(content, SOURCE).unwrap());
    record.edit_state.pages[0].annotations = (0..128).map(|index| RecoveryAnnotation { id: id(3, index), kind: RecoveryAnnotationKind::Note, rect, contents: "\"".repeat(8 * 1024), quads: Vec::new(), created: None, modified: None }).collect();
    assert_eq!(encode_recovery(&record).unwrap_err(), "Recovery record is too large.");
}

/// A record restores marks only onto a page that can take them; otherwise nothing changes.
#[test]
fn marks_are_not_restored_onto_a_page_that_cannot_take_them() {
    let record = decode(&encoded(&marked())).unwrap();
    let mut document = lopdf::Document::load_mem(&welcome()).unwrap();
    let page = document.get_pages()[&2]; let open = document.add_object(lopdf::Stream::new(lopdf::Dictionary::new(), b"q".to_vec()));
    document.get_dictionary_mut(page).unwrap().set("Contents", open);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let mut session = EditSession::new(bytes, 6); let before = session.plan.clone();
    assert!(restore_recovery_session(&mut session, &record).unwrap_err().contains("graphics state open"));
    assert!(session.plan == before && !session.dirty());
}

/// A-18: a block Windows does not decrypt is reported as such and stays where it is. Another PDF's block stands in
/// for another user's: Windows refuses both in the same call.
#[test]
fn a_block_windows_cannot_unlock_is_reported_and_kept() {
    let folder = tempfile::tempdir().unwrap(); let root = std::fs::canonicalize(folder.path()).unwrap();
    let mut record = recovery_record(&marked(), SOURCE, 1, 0, 6).unwrap();
    let content = record.edit_state.marks.as_ref().unwrap().content().unwrap().clone();
    record.edit_state.marks = Some(RecoveryMarks::seal(content, SourceIdentity { bytes: 1, sha256: [8; 32] }).unwrap());
    let bytes = encode_recovery(&record).unwrap();
    assert_eq!(decode(&bytes).unwrap_err(), PROTECTED_RECORD_NOTICE);
    let path = crate::recovery_store::write_recovery(&root, &recovery_record(&marked(), SOURCE, 1, 0, 6).unwrap()).unwrap(); std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(read_recovery_classified(&root, SOURCE).unwrap(), StoredRecovery::Unreadable(Unreadable::Protected)));
    let tombstone = RecoveryRecord { active: false, generation: 2, edit_state: Default::default(), ..record };
    assert!(crate::recovery_store::write_recovery(&root, &tombstone).is_err()); assert_eq!(std::fs::read(&path).unwrap(), bytes, "never replaced");
    let aside = crate::recovery_store::set_aside_unreadable(&root, SOURCE, |_| false).unwrap(); assert_eq!(std::fs::read(aside).unwrap(), bytes);
}

/// The signature points a document can hold, over all its marks (so a record can hold them too).
#[test]
fn drawn_signatures_have_a_limit_over_the_document() {
    let mut session = EditSession::new(welcome(), 6);
    let full = || FillKind::Signature(Signature::Strokes(Arc::new(Strokes::new(vec![vec![(0.5, 0.5); fill_items::MAX_STROKE_POINTS]], 1.0).unwrap())));
    let rect = CropBox { left: 50.0, bottom: 60.0, right: 150.0, top: 100.0 };
    let shared = full();
    let mut plan = session.plan.clone();
    let item = |kind| fill_items::FillItem { id: crate::comments::new_id().unwrap(), rect, turns: 0, colour: [0.0; 3], kind };
    plan[0].fills = (0..15).map(|_| item(full())).chain((0..5).map(|_| item(shared.clone()))).collect();
    fill_items::validate_plan(&plan).unwrap();
    plan[1].fills = vec![item(FillKind::Signature(Signature::Strokes(strokes())))];
    assert!(fill_items::validate_plan(&plan).unwrap_err().contains("too many strokes together"));
    add(&mut session, 0, shared);
}

/// One page with another app's rectangle and text box, both changed, and the app's own note, shape, text boxes and, if
/// asked, every way to store a mark. Returns the source with the session.
fn everything(marks: bool) -> (Vec<u8>, EditSession) {
    use crate::annotation_freetext_patch::FreeTextStyle;
    use crate::annotation_freetext_plan::{tests::plain, TextBoxChange};
    use crate::annotation_shape_plan::PatchChange;
    use lopdf::{dictionary, Object};
    let mut square = (0, 0);
    let (source, text_box) = crate::editor::text_box_tests::changed(|_| (), |document| {
        let page = document.get_pages()[&1];
        square = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square", "Rect" => vec![400.into(), 500.into(), 500.into(), 560.into()], "BS" => dictionary! { "W" => 2, "S" => "S" }, "C" => vec![0.into(), 0.into(), 1.into()], "F" => 4 });
        document.get_dictionary_mut(page).unwrap().get_mut(b"Annots").unwrap().as_array_mut().unwrap().push(Object::Reference(square));
    });
    let mut session = EditSession::new(source.clone(), 1);
    let next = session.proposed_comment(Some((0, CropBox { left: 20.0, bottom: 20.0, right: 40.0, top: 40.0 })), None, Some("note")).unwrap(); session.commit_comments(next);
    if marks { add(&mut session, 0, FillKind::Text(text(TYPED))); }
    for value in ["Own box\nTract 1", "Second"] { let next = session.proposed_text_box(0, plain(value)).unwrap(); session.commit_comments(next); }
    let next = session.proposed_shape(0, crate::annotation_shapes::tests::square()).unwrap(); session.commit_comments(next);
    let next = session.proposed_shape_patch(0, square, PatchChange::Move(3.5, -2.25)).unwrap(); session.commit_comments(next);
    let edit = TextBoxChange::Edit { style: FreeTextStyle { fill: None, text_colour: Some(vec![1.0, 0.0, 0.0]) }, text: Some("New".into()) };
    for change in [TextBoxChange::Move(0.1, -7.25), edit] { let (next, _) = session.proposed_text_box_patch(0, text_box, change).unwrap(); session.commit_comments(next); }
    if marks {
        let drawn = strokes();
        for kind in [FillKind::Signature(Signature::Image(picture())), FillKind::Signature(Signature::Strokes(drawn.clone())), FillKind::Signature(Signature::Strokes(drawn)), FillKind::Mark { mark: Mark::Tick, width: 1.3 }] { add(&mut session, 0, kind); }
    }
    let page = &session.plan[0];
    assert_eq!((page.notes.len(), page.shapes.len(), page.shape_patches.len(), page.text_boxes.len(), page.text_patches.len(), page.fills.len()), (1, 1, 1, 2, 1, if marks { 5 } else { 0 }));
    (source, session)
}
fn encoded_page(session: &EditSession) -> Vec<u8> { encode_recovery(&recovery_record(session, SOURCE, 1, 0, 1).unwrap()).unwrap() }
/// `bytes` with another version number, another payload length if it was cut, and the checksum put right.
fn signed(bytes: &[u8], version: u16) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut bytes = bytes[..bytes.len() - 32].to_vec();
    let payload = (bytes.len() - 78) as u32;
    bytes[8..10].copy_from_slice(&version.to_le_bytes()); bytes[74..78].copy_from_slice(&payload.to_le_bytes());
    let digest = Sha256::digest(&bytes); bytes.extend_from_slice(&digest); bytes
}

/// Marks, text boxes, changed text boxes and shapes in one record: version 6, and all of it comes back.
#[test]
fn one_record_restores_text_boxes_text_patches_shapes_and_marks() {
    let (source, mut session) = everything(true);
    let bytes = encoded_page(&session); assert_eq!((version(&bytes), MARKS_VERSION), (6, 6));
    for secret in secrets() { assert!(!holds(&bytes, &secret)); }
    assert!(signed(&bytes, 6) == bytes);
    for stamp in [1, 2, 3, 4, 5] { assert_eq!(decode(&signed(&bytes, stamp)).unwrap_err(), "Recovery record version does not match its contents.", "stamped {stamp}"); }
    let record = decode(&bytes).unwrap(); assert!(crate::recovery_store::restorable_here(&record));
    assert!(encode_recovery(&record).unwrap() == bytes && record == recovery_record(&session, SOURCE, 1, 0, 1).unwrap());
    let mut fresh = EditSession::new(source.clone(), 1); restore_recovery_session(&mut fresh, &record).unwrap();
    assert!(fresh.plan == session.plan && fresh.revision == session.revision);
    assert!(recovery_record(&fresh, SOURCE, 1, 0, 1).unwrap() == record, "a restored session journals the same record");
    assert!(fresh.export(None).unwrap() == session.export(None).unwrap());
    // Without its marks the record is version 5 again and keeps the rest; without the text boxes too it is version 4.
    while let Some(mark) = session.plan[0].fills.first().map(|item| item.id.clone()) { let next = session.proposed_fill_delete(&mark).unwrap(); session.commit_comments(next); }
    let without = decode(&encoded_page(&session)).unwrap(); assert_eq!(version(&encoded_page(&session)), 5);
    assert!(without.edit_state.marks.is_none() && without.edit_state.pages == record.edit_state.pages);
    let mut plan = session.plan.clone(); plan[0].text_boxes.clear(); plan[0].text_patches.clear(); session.commit_comments(plan);
    assert_eq!(version(&encoded_page(&session)), 4);
}

/// One part that no longer fits refuses the whole record, so neither the marks nor the text boxes come back alone.
#[test]
fn a_record_with_both_kinds_is_restored_whole_or_not_at_all() {
    let (source, session) = everything(true);
    let record = decode(&encoded_page(&session)).unwrap();
    let refused = |label: &str, change: &dyn Fn(&mut RecoveryRecord)| {
        let mut changed = record.clone(); change(&mut changed);
        let changed = decode(&encode_recovery(&changed).unwrap()).unwrap();
        let mut fresh = EditSession::new(source.clone(), 1); let before = fresh.plan.clone();
        assert!(restore_recovery_session(&mut fresh, &changed).is_err(), "{label}");
        assert!(fresh.plan == before && fresh.revision == 0 && !fresh.dirty(), "{label}");
    };
    refused("a text box that moved in the source", &|record| record.edit_state.pages[0].text_patches[0].before.left = 101.0);
    refused("a text box the app cannot draw", &|record| record.edit_state.pages[0].text_boxes[0].text = "\u{4e2d}".into());
    refused("a shape that moved in the source", &|record| record.edit_state.pages[0].patches[0].before.left = 401.0);
    refused("a picture that does not unpack", &|record| {
        let mut content = record.edit_state.marks.as_ref().unwrap().content().unwrap().clone(); content.pictures[0].rgb[50] ^= 1;
        record.edit_state.marks = Some(RecoveryMarks::seal(content, SOURCE).unwrap());
    });
}

/// A record cut short anywhere is refused, also when its length and checksum were put right, and the file is kept.
#[test]
fn a_cut_record_with_both_kinds_is_refused_and_kept() {
    let (_, session) = everything(true);
    let bytes = encoded_page(&session);
    for length in 0..bytes.len() { assert!(decode(&bytes[..length]).is_err(), "cut at {length}"); }
    for length in 78..bytes.len() - 32 { let cut = signed(&[&bytes[..length], &[0; 32][..]].concat(), 6); assert!(decode(&cut).is_err(), "payload cut at {length}"); }
    let folder = tempfile::tempdir().unwrap(); let root = std::fs::canonicalize(folder.path()).unwrap();
    let path = crate::recovery_store::write_recovery(&root, &recovery_record(&session, SOURCE, 1, 0, 1).unwrap()).unwrap();
    assert!(matches!(read_recovery_classified(&root, SOURCE).unwrap(), StoredRecovery::Readable(_)));
    let half = &bytes[..bytes.len() / 2]; std::fs::write(&path, half).unwrap();
    assert!(matches!(read_recovery_classified(&root, SOURCE).unwrap(), StoredRecovery::Unreadable(Unreadable::Damaged)));
    assert!(crate::recovery_store::write_recovery(&root, &recovery_record(&session, SOURCE, 2, 0, 1).unwrap()).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), half);
}

/// A record of version 5, from a build without marks, is read and restored here, and takes a mark afterwards.
#[test]
fn a_version_5_record_is_restored_and_can_take_marks() {
    let (source, session) = everything(false);
    let bytes = encoded_page(&session); assert_eq!(version(&bytes), 5);
    assert!(!String::from_utf8_lossy(&bytes).contains("marks"), "the bytes hold no trace of the newer field");
    assert!(decode(&signed(&bytes, 6)).unwrap_err().contains("does not match"));
    let mut fresh = EditSession::new(source.clone(), 1); restore_recovery_session(&mut fresh, &decode(&bytes).unwrap()).unwrap();
    assert!(fresh.plan == session.plan && fresh.export(None).unwrap() == session.export(None).unwrap());
    add(&mut fresh, 0, FillKind::Text(text(TYPED)));
    let bytes = encoded_page(&fresh); assert_eq!(version(&bytes), 6);
    let mut again = EditSession::new(source, 1); restore_recovery_session(&mut again, &decode(&bytes).unwrap()).unwrap();
    assert!(again.plan == fresh.plan);
}
