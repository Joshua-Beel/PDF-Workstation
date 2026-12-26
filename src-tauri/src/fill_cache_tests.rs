//! What placing a mark may remember about a page, and what saving must read again (SM7 P-1 to P-10, N6).
use crate::editor::{pages_loaded, CropBox, EditSession, PageEdit};
use crate::fill_content::{self, pages_read, MAX_DRAWN_MARKS};
use crate::fill_items::{FillKind, FillText, Mark};
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

const BOX: CropBox = CropBox { left: 50.0, bottom: 60.0, right: 150.0, top: 100.0 };
fn tick() -> FillKind { FillKind::Mark { mark: Mark::Tick, width: 2.0 } }

/// One page for each entry of `contents`.
fn source(contents: &[&[u8]]) -> Vec<u8> { let mut bytes = Vec::new(); document(contents).save_to(&mut bytes).unwrap(); bytes }
fn document(contents: &[&[u8]]) -> Document {
    let mut document = Document::with_version("1.4");
    let root = document.new_object_id();
    let kids: Vec<Object> = contents.iter().map(|content| { let content = document.add_object(Stream::new(Dictionary::new(), content.to_vec())); document.add_object(dictionary! { "Type" => "Page", "Parent" => root, "Contents" => content }).into() }).collect();
    document.objects.insert(root, dictionary! { "Type" => "Pages", "Count" => contents.len() as i64, "Kids" => kids, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()] }.into());
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    document.trailer.set("Root", catalog);
    document
}
fn session(contents: &[&[u8]]) -> EditSession { EditSession::new(source(contents), contents.len()) }
fn place(session: &mut EditSession, page: usize) -> Result<(), String> { let next = session.proposed_fill(page, BOX, 0, [0.0; 3], tick())?; session.note_source(&next)?.unwrap(); session.commit_comments(next); Ok(()) }
/// The pages read strictly and the times the source was loaded while `work` ran.
fn counted<T>(work: impl FnOnce() -> T) -> (T, usize, usize) { let (read, loaded) = (pages_read(), pages_loaded()); let result = work(); (result, pages_read() - read, pages_loaded() - loaded) }
const DRAWN: &[u8] = b"q 0 0 20 20 re f Q";
const OPEN: &[u8] = b"q 0 0 20 20 re f";

/// Too little memory just now is said and not remembered; an answer that cannot change is.
#[test]
fn too_little_memory_for_marks_is_said_and_not_remembered() {
    let session = session(&[b"q 1 0 0 1 7 7 cm Q"]);
    let short = crate::load_budget::lowered::no_memory_left(&session.source);
    for _ in 0..2 { let reason = session.fill_reason().unwrap(); assert!(reason.starts_with("There is not enough memory right now"), "{reason}"); }
    assert!(session.proposed_fill(0, BOX, 0, [0.0; 3], tick()).unwrap_err().starts_with("There is not enough memory right now"));
    drop(short);
    assert_eq!(counted(|| session.fill_reason()), (None, 0, 1), "asked again");
    assert_eq!(counted(|| session.fill_reason()), (None, 0, 0));
    assert!(session.proposed_fill(0, BOX, 0, [0.0; 3], tick()).is_ok());
}

/// The same for editing bookmarks and page labels; a lasting reason is looked for once.
#[test]
fn too_little_memory_for_bookmarks_and_page_labels_is_said_and_not_remembered() {
    use crate::{outline_edit::BookmarkOp, page_label_edit::LabelOp};
    const SHORT: &str = "There is not enough memory right now";
    let add = || BookmarkOp::Add { page: 0, title: "Added".into(), after: None };
    let set = || LabelOp::Set { start_page: 0, style: Some(crate::page_labels::Style::Decimal), prefix: "A-".into(), first: 1 };
    let mut session = session(&[b"q 1 0 0 1 8 8 cm Q"]);
    let short = crate::load_budget::lowered::no_memory_left(&session.source);
    for _ in 0..2 {
        let (bookmarks, labels) = (session.bookmark_view(), session.label_view());
        assert!(!bookmarks.editable && bookmarks.reason.as_ref().unwrap().starts_with(SHORT), "{bookmarks:?}");
        assert!(!labels.editable && labels.reason.as_ref().unwrap().starts_with(SHORT), "{labels:?}");
        assert!(session.bookmark_edit(bookmarks.version, add()).unwrap_err().starts_with(SHORT));
        assert!(session.label_edit(labels.version, set()).unwrap_err().starts_with(SHORT));
    }
    assert!(!session.overlay_pending());
    drop(short);
    let (bookmarks, labels) = (session.bookmark_view(), session.label_view());
    assert_eq!((bookmarks.editable, bookmarks.reason, labels.editable, labels.reason), (true, None, true, None));
    assert_eq!(session.bookmark_edit(bookmarks.version, add()).unwrap().entries.len(), 1);
    assert!(session.label_edit(labels.version, set()).unwrap().changed);

    let mut lasting = EditSession::new(source(&[b"q 1 0 0 1 9 9 cm Q"]), 2);
    let (first, _, loaded) = counted(|| (lasting.bookmark_view().reason.unwrap(), lasting.label_view().reason.unwrap()));
    assert!(first.0.contains("disagree") && first.1.contains("disagree") && loaded == 2, "{first:?} {loaded}");
    assert_eq!(counted(|| (lasting.bookmark_view().reason.unwrap(), lasting.label_view().reason.unwrap())), (first, 0, 0));
}

/// Save, extract and the check of a recovered plan read every marked page again. Placing and its preview read a page
/// once, and load the file once.
#[test]
fn saving_reads_every_marked_page_although_all_are_remembered() {
    let mut session = session(&[DRAWN, DRAWN, DRAWN]);
    for (page, reads) in [(0, 1), (0, 0), (1, 1), (2, 1), (1, 0), (0, 0)] {
        let (result, read, loaded) = counted(|| place(&mut session, page)); result.unwrap();
        assert_eq!((read, loaded), (reads, 1), "page {page}");
    }
    let (_, read, loaded) = counted(|| session.note_source(&session.plan).unwrap()); assert_eq!((read, loaded), (0, 1), "a preview made later");
    let (_, read, loaded) = counted(|| session.fill_notices().unwrap()); assert_eq!((read, loaded), (0, 1));
    let (_, read, loaded) = counted(|| session.export(None).unwrap()); assert_eq!((read, loaded), (3, 1), "a save");
    let (_, read, loaded) = counted(|| session.export(Some(&[0, 2])).unwrap()); assert_eq!((read, loaded), (2, 1), "an extract");
    let (_, read, loaded) = counted(|| session.verify_plan(&session.plan).unwrap()); assert_eq!((read, loaded), (3, 1), "a recovered plan");
    // Every way into a session starts with nothing remembered.
    let mut fresh = EditSession::new(session.source.to_vec(), 3); fresh.commit_comments(session.plan.clone());
    let (_, read, _) = counted(|| fresh.note_source(&fresh.plan).unwrap()); assert_eq!(read, 3);
}

/// P-4: the cost of remembered pages counts, to the byte as when they are read.
#[test]
fn remembered_pages_count_toward_the_limit_for_all_marked_pages() {
    let long = [b"q Q\n".repeat(2_000), DRAWN.to_vec()].concat();
    let mut session = session(&[DRAWN, &long, DRAWN]);
    place(&mut session, 0).unwrap(); place(&mut session, 1).unwrap(); place(&mut session, 2).unwrap();
    let all: usize = session.fill_pages_for_test(|pages| pages.costs().iter().sum());
    session.fill_pages_for_test(|pages| pages.set_limit(all)); place(&mut session, 0).unwrap();
    session.fill_pages_for_test(|pages| pages.set_limit(all - 1));
    let (result, read, _) = counted(|| place(&mut session, 0)); assert!(result.unwrap_err().contains("together")); assert_eq!(read, 0);
    // The same total refuses a page that is not remembered.
    let mut other = EditSession::new(session.source.to_vec(), 3); other.fill_pages_for_test(|pages| pages.set_limit(all - 1));
    place(&mut other, 0).unwrap(); place(&mut other, 1).unwrap(); assert!(place(&mut other, 2).unwrap_err().contains("together"));
    // Not a lasting answer: without the marks of another page it is accepted.
    let id = session.plan[1].fills[0].id.clone(); let next = session.proposed_fill_delete(&id).unwrap(); session.commit_comments(next);
    let (result, read, _) = counted(|| place(&mut session, 0)); result.unwrap(); assert_eq!(read, 0);
    let id = other.plan[1].fills[0].id.clone(); let next = other.proposed_fill_delete(&id).unwrap(); other.commit_comments(next); place(&mut other, 2).unwrap();
}

/// P-1 and P-3: a page keeps its own answer wherever it stands, and a refusal is worked out again each time.
#[test]
fn a_page_keeps_its_own_answer_after_a_reorder() {
    let mut session = session(&[DRAWN, OPEN, DRAWN]);
    place(&mut session, 0).unwrap(); assert!(place(&mut session, 1).unwrap_err().contains("graphics state open"));
    session.apply(PageEdit::Move { from: 1, to: 0 }).unwrap();
    let (result, read, _) = counted(|| place(&mut session, 0)); assert!(result.unwrap_err().contains("graphics state open")); assert_eq!(read, 1);
    let (result, read, _) = counted(|| place(&mut session, 1)); result.unwrap(); assert_eq!(read, 0, "source page 1, now second");
}

/// P-7: the crop of the moment decides, on a remembered page too.
#[test]
fn a_changed_crop_applies_to_a_remembered_page() {
    let mut session = session(&[DRAWN]);
    place(&mut session, 0).unwrap();
    session.apply(PageEdit::Crop { page: 0, crop: CropBox { left: 0.0, bottom: 0.0, right: 120.0, top: 400.0 } }).unwrap();
    let (result, read, _) = counted(|| place(&mut session, 0)); assert!(result.unwrap_err().contains("visible part")); assert_eq!(read, 0);
    session.apply(PageEdit::Undo).unwrap(); place(&mut session, 0).unwrap();
}

/// P-9: the preview made from remembered pages is byte for byte the one made without, with a note and a shape.
#[test]
fn a_remembered_preview_has_the_same_bytes() {
    let mut session = session(&[DRAWN, b"/PdfWorkstationMarks0 Do /PdfWorkstationMarks2 Do"]);
    let next = session.proposed_comment(Some((0, CropBox { left: 20.0, bottom: 20.0, right: 40.0, top: 40.0 })), None, Some("note")).unwrap(); session.commit_comments(next);
    let next = session.proposed_shape(0, crate::annotation_shapes::tests::square()).unwrap(); session.commit_comments(next);
    place(&mut session, 0).unwrap(); place(&mut session, 1).unwrap();
    let next = session.proposed_fill(1, BOX, 0, [0.5; 3], FillKind::Text(FillText { text: "Again".into(), size: 12.0 })).unwrap();
    let (placed, read, loaded) = counted(|| session.note_source(&next).unwrap().unwrap()); assert_eq!((read, loaded), (0, 0), "the document of the placement");
    let (remembered, read, loaded) = counted(|| session.note_source(&next).unwrap().unwrap()); assert_eq!((read, loaded), (0, 1), "used once, then dropped");
    let fresh = EditSession::new(session.source.to_vec(), 2);
    let (unremembered, read, _) = counted(|| fresh.note_source(&next).unwrap().unwrap()); assert_eq!(read, 2);
    assert!(placed == remembered && remembered == unremembered);
    assert!(placed.windows(24).any(|bytes| bytes == b"/PdfWorkstationMarks1 Do") && !placed.windows(24).any(|bytes| bytes == b"/PdfWorkstationMarks3 Do"));
}

/// The document of a placement stands for that plan at that revision only.
#[test]
fn a_placement_never_shows_as_the_preview_of_another_plan() {
    let mut session = session(&[DRAWN]);
    let first = session.proposed_fill(0, BOX, 0, [0.0; 3], tick()).unwrap();
    let second = session.proposed_fill(0, BOX, 0, [1.0, 0.0, 0.0], tick()).unwrap();
    let (bytes, _, loaded) = counted(|| session.note_source(&first).unwrap().unwrap()); assert_eq!(loaded, 1);
    assert!(bytes == EditSession::new(session.source.to_vec(), 1).note_source(&first).unwrap().unwrap());
    session.proposed_fill(0, BOX, 0, [0.0; 3], tick()).unwrap(); let third = session.proposed_fill(0, BOX, 0, [0.0; 3], tick()).unwrap();
    session.commit_comments(second);
    let (_, _, loaded) = counted(|| session.note_source(&third).unwrap()); assert_eq!(loaded, 1, "an edit drops it");
}

/// P-10: a save that refuses what was remembered writes nothing, keeps the marks and forgets the page.
#[test]
fn a_save_that_refuses_a_remembered_page_forgets_it() {
    let mut session = session(&[OPEN]);
    session.fill_pages_for_test(|pages| pages.insert(0, 100));
    place(&mut session, 0).unwrap(); let plan = session.plan.clone();
    assert!(session.export(None).unwrap_err().contains("graphics state open"));
    assert!(session.plan == plan && session.dirty());
    assert_eq!(session.fill_pages_for_test(|pages| pages.costs().len()), 0);
    assert!(place(&mut session, 0).unwrap_err().contains("graphics state open"));
}

/// P-2 and P-8: only a page whose marks were written is remembered, and only while it has marks.
#[test]
fn only_pages_that_took_a_mark_and_still_have_one_are_remembered() {
    let mut document = document(&[DRAWN, DRAWN, DRAWN]);
    let page = document.get_pages()[&2]; document.get_dictionary_mut(page).unwrap().set("Resources", dictionary! { "XObject" => 5 });
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); let mut session = EditSession::new(bytes, 3);
    let remembered = |session: &EditSession| session.fill_pages_for_test(|pages| pages.costs().len());
    assert!(place(&mut session, 1).unwrap_err().contains("resources")); assert_eq!(remembered(&session), 0);
    place(&mut session, 0).unwrap(); place(&mut session, 2).unwrap(); assert_eq!(remembered(&session), 2);
    assert!(place(&mut session, 1).is_err()); assert_eq!(remembered(&session), 2);
    let id = session.plan[0].fills[0].id.clone(); let next = session.proposed_fill_delete(&id).unwrap(); session.note_source(&next).unwrap(); session.commit_comments(next);
    assert_eq!(remembered(&session), 1);
}

/// P-5: nothing about object numbers is remembered. Every placement numbers and serializes the real document, so a
/// remembered page changes nothing about the room left. The exact limit is tested with `object_numbers::save`, in
/// `a_crowded_range_uses_the_largest_free_gap_and_refuses_when_it_is_full`.
#[test]
fn a_remembered_page_gives_no_room_for_object_numbers() {
    use crate::object_numbers::{CEILING, NO_ROOM};
    use crate::object_numbers_tests::{pdf, two_pages};
    let mut full = EditSession::new(pdf(&two_pages(CEILING, "", ""), Some(7)), 2);
    full.fill_pages_for_test(|pages| pages.insert(0, 100));
    let (result, read, _) = counted(|| place(&mut full, 0)); assert_eq!((result.unwrap_err().as_str(), read), (NO_ROOM, 0)); assert!(!full.dirty());
    let mut other = EditSession::new(pdf(&two_pages(CEILING, "", ""), None), 2);
    place(&mut other, 0).unwrap(); place(&mut other, 0).unwrap(); other.export(None).unwrap();
}

/// N6: how many of the writer's names a page's content may draw, however they are spelled.
#[test]
fn content_that_draws_too_many_of_the_writers_names_is_refused() {
    let content = |count: usize| (0..count).map(|index| format!("/{}{index} Do\n", fill_content::MARKS)).collect::<String>();
    let mut full = session(&[content(MAX_DRAWN_MARKS).as_bytes()]);
    place(&mut full, 0).unwrap();
    let saved = full.export(None).unwrap(); let free = format!("/{}{MAX_DRAWN_MARKS} Do\nQ", fill_content::MARKS);
    assert!(saved.windows(free.len()).any(|bytes| bytes == free.as_bytes()));
    assert!(place(&mut session(&[content(MAX_DRAWN_MARKS + 1).as_bytes()]), 0).unwrap_err().contains("too many"));
    // The same name many times is one name, and names the writer never makes do not matter.
    let many = format!("{}{}", "/PdfWorkstationMarks0 Do\n".repeat(5_000), (0..5_000).map(|index| format!("/PdfWorkstationMarksX{index} Do /PdfWorkstationMarks0{index} Do\n")).collect::<String>());
    place(&mut session(&[many.as_bytes()]), 0).unwrap();
    // A name written with escapes is the same name.
    let mut escaped = session(&[b"/PdfWorkstationMark#73#30 Do"]); place(&mut escaped, 0).unwrap();
    assert!(escaped.export(None).unwrap().windows(26).any(|bytes| bytes == b"/PdfWorkstationMarks1 Do\nQ"));
}
