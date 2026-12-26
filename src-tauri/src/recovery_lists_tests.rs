//! Edited bookmarks and page labels through a record's bytes and back (SM7 ruling B3 to B9).
use crate::editor::{EditSession, PageEdit};
use crate::outline_edit::{tests::{sample, with_outline, Node::{Closed, Item}}, BookmarkOp};
use crate::page_label_edit::LabelOp;
use crate::page_labels::{Range, Style};
use crate::recovery_journal::{decode_recovery, encode_recovery, RecoveryBookmark, RecoveryLabelRange, RecoveryRecord};
use crate::recovery_store::UNRESTORABLE_RECORD_NOTICE;
use crate::service::{recovery_record, recovery_source_identity, restore_recovery_session};

const PAGES: usize = 6;

fn range(start: usize, prefix: &str, style: Option<Style>, first: u64) -> Range { Range { start, prefix: prefix.into(), style, first } }
/// Bookmarks A (A1, A2 (A2x)), B closed (B1), C and three label ranges, all with text a record must never hold.
fn source() -> Vec<u8> {
    let mut document = sample();
    with_outline(&mut document, &[
        Item("OwnA", Some(0), vec![Item("OwnA1", Some(1), vec![]), Item("OwnA2", Some(2), vec![Item("OwnA2x", Some(2), vec![])])]),
        Closed("OwnB", Some(3), vec![Item("OwnB1", Some(4), vec![])]),
        Item("OwnC", Some(5), vec![]),
    ]);
    crate::page_label_edit::write(&mut document, &[range(0, "OwnP-", Some(Style::RomanLower), 1), range(2, "OwnQ-", Some(Style::Decimal), 3), range(4, "OwnR-", None, 1)]).unwrap();
    bytes(document)
}
fn bytes(mut document: lopdf::Document) -> Vec<u8> { let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes }
fn open(source: &[u8]) -> EditSession { EditSession::new(source.to_vec(), PAGES) }
fn uid(session: &mut EditSession, title: &str) -> u32 { session.bookmark_view().entries.into_iter().find(|entry| entry.title == title).unwrap().uid }
fn mark(session: &mut EditSession, op: BookmarkOp) { let version = session.bookmark_view().version; session.bookmark_edit(version, op).unwrap(); }
fn label(session: &mut EditSession, op: LabelOp) { let version = session.label_view().version; session.label_edit(version, op).unwrap(); }
fn rename(session: &mut EditSession, from: &str, to: &str) { let uid = uid(session, from); mark(session, BookmarkOp::Rename { uid, title: to.into() }); }
fn delete(session: &mut EditSession, title: &str) { let uid = uid(session, title); mark(session, BookmarkOp::Delete { uid }); }
fn set(start_page: usize, style: Option<Style>, prefix: &str, first: u64) -> LabelOp { LabelOp::Set { start_page, style, prefix: prefix.into(), first } }

fn encoded(session: &EditSession) -> Vec<u8> { encode_recovery(&recovery_record(session, recovery_source_identity(&session.source).unwrap(), 1, 0, PAGES).unwrap()).unwrap() }
fn journaled(session: &EditSession) -> RecoveryRecord { decode_recovery(&encoded(session), recovery_source_identity(&session.source).unwrap(), None, 0).unwrap() }
/// Both lists as the panels show them, without the counters.
fn shown(session: &mut EditSession) -> (Vec<(String, usize, Option<usize>, bool, bool)>, String) {
    let ranges = session.label_view().ranges.into_iter().map(|range| format!("{}:{:?}:{}:{}", range.start_page, range.style, range.prefix, range.first)).collect::<Vec<_>>().join("|");
    (session.bookmark_view().entries.into_iter().map(|entry| (entry.title, entry.depth, entry.page, entry.open, entry.added)).collect(), ranges)
}
fn refused(source: &[u8], record: &RecoveryRecord, why: &str) {
    let mut session = open(source); let before = shown(&mut session);
    assert_eq!(restore_recovery_session(&mut session, record).unwrap_err(), UNRESTORABLE_RECORD_NOTICE, "{why}");
    assert!(shown(&mut session) == before && !session.unsaved() && session.revision == 0, "{why}: a refused restore changes nothing");
}
/// Restores `session`'s record into a fresh open, compares the lists and the saved copy, and returns it.
fn survives(session: &mut EditSession) -> EditSession {
    let mut restored = open(&session.source);
    restore_recovery_session(&mut restored, &journaled(session)).unwrap();
    assert_eq!(shown(&mut restored), shown(session));
    assert_eq!((restored.revision, restored.plan == session.plan), (session.revision, true));
    assert!(restored.unsaved() && !restored.overlay_at_risk(), "the record holds it");
    assert!(restored.export(None).unwrap() == session.export(None).unwrap(), "the saved copy is the same");
    let uids = restored.bookmark_view().entries.into_iter().map(|entry| entry.uid).collect::<Vec<_>>();
    assert_eq!(uids.iter().collect::<std::collections::HashSet<_>>().len(), uids.len(), "an edit after the restore finds one bookmark");
    restored
}

/// Too little memory just now is said, is not taken for a PDF without bookmarks or labels, and is not remembered.
#[test]
fn low_memory_neither_empties_the_lists_nor_refuses_the_record_for_good() {
    const SHORT: &str = "There is not enough memory right now";
    // The rule goes by the bytes of the file, and other tests read `source()` at the same time.
    let mut document = lopdf::Document::load_mem(&source()).unwrap(); document.add_object(lopdf::Object::string_literal("low memory")); let source = bytes(document);
    let bookmarks = |session: &mut EditSession| rename(session, "OwnA", "Typed");
    let labels = |session: &mut EditSession| label(session, set(2, Some(Style::Decimal), "Typed-", 1));
    for (with_bookmarks, with_labels) in [(true, false), (false, true), (true, true)] {
        let mut session = open(&source);
        if with_bookmarks { bookmarks(&mut session); }
        if with_labels { labels(&mut session); }
        let record = journaled(&session); let mut fresh = open(&source);
        let short = crate::load_budget::lowered::no_memory_left(&source);
        let error = crate::recovery_lists::restore(&mut fresh, record.edit_state.outline.as_ref(), record.edit_state.labels.as_ref(), PAGES).unwrap_err();
        assert!(error.starts_with(SHORT), "{error}");
        assert!(restore_recovery_session(&mut fresh, &record).unwrap_err().starts_with(SHORT));
        assert!(!fresh.unsaved() && fresh.revision == 0 && !fresh.outline.loaded() && !fresh.labels.loaded());
        drop(short);
        // The record of a page edit made next names neither list.
        fresh.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        let written = journaled(&fresh); assert!(written.edit_state.outline.is_none() && written.edit_state.labels.is_none());
        let mut restored = open(&source); restore_recovery_session(&mut restored, &record).unwrap();
        assert_eq!(shown(&mut restored), shown(&mut session));
        assert_eq!(shown(&mut fresh), shown(&mut open(&source)), "asked again, the PDF's own lists are there");
    }
}

#[test]
fn edited_lists_restore_alone_together_and_beside_page_edits() {
    let source = source();
    let bookmarks = |session: &mut EditSession| {
        rename(session, "OwnA1", "Typed \"one\" \\"); delete(session, "OwnA2");
        let after = uid(session, "OwnA"); mark(session, BookmarkOp::Add { page: 3, title: "Typed new".into(), after: Some(after) });
        let uid = uid(session, "OwnC"); mark(session, BookmarkOp::Indent { uid });
    };
    let labels = |session: &mut EditSession| { label(session, set(2, Some(Style::AlphaUpper), "OwnQ-", 7)); label(session, set(3, None, "Typed-", 1)); label(session, LabelOp::Delete { start_page: 4 }); };
    let mut session = open(&source); bookmarks(&mut session); survives(&mut session);
    assert_eq!(session.revision, 4, "each edit raises the revision once (B10)");
    // Pages that move or go take nothing from the record: it names source pages.
    session.apply(PageEdit::Move { from: 0, to: 2 }).unwrap(); session.apply(PageEdit::Delete { pages: vec![3] }).unwrap();
    assert!(session.bookmark_view().entries.iter().any(|entry| entry.title == "Typed new" && entry.page.is_none()));
    survives(&mut session);
    let mut session = open(&source); labels(&mut session); survives(&mut session);
    bookmarks(&mut session); session.apply(PageEdit::Rotate { pages: vec![1], clockwise: true }).unwrap();
    survives(&mut session);
}

/// B3, B4: only what the user typed is stored, whatever was done to the PDF's own bookmarks and ranges.
#[test]
fn the_pdfs_own_titles_and_prefixes_are_never_stored() {
    let source = source();
    let edits: [(&str, fn(&mut EditSession)); 6] = [
        ("delete", |session| delete(session, "OwnA2")),
        ("move", |session| { let uid = uid(session, "OwnC"); mark(session, BookmarkOp::MoveUp { uid }); }),
        ("open", |session| { let uid = uid(session, "OwnB"); mark(session, BookmarkOp::SetOpen { uid, open: true }); }),
        ("rename", |session| rename(session, "OwnB1", "Typed")),
        ("one label range", |session| label(session, set(2, Some(Style::AlphaLower), "OwnQ-", 1))),
        ("a removed range", |session| label(session, LabelOp::Delete { start_page: 2 })),
    ];
    for (what, edit) in edits {
        let mut session = open(&source); edit(&mut session);
        let record = encoded(&session);
        assert!(!record.windows(3).any(|window| window == b"Own"), "{what}");
        survives(&mut session);
    }
}

/// B9: after a restore one Undo returns to the PDF's own list. B8: renaming to another title and back is still an edit.
#[test]
fn a_restored_list_is_one_undo_from_the_pdfs_own() {
    let source = source();
    let mut session = open(&source); rename(&mut session, "OwnA", "Typed"); rename(&mut session, "Typed", "OwnA");
    assert!(session.unsaved());
    let mut restored = survives(&mut session);
    assert!(restored.bookmark_view().can_undo && !restored.can_undo(), "unchanged pages get no step");
    mark(&mut restored, BookmarkOp::Undo);
    assert!(!restored.unsaved());
    let mut session = open(&source); label(&mut session, LabelOp::Delete { start_page: 0 });
    let mut restored = survives(&mut session); label(&mut restored, LabelOp::Undo);
    assert!(!restored.unsaved() && shown(&mut restored) == shown(&mut open(&source)));
}

/// B6, B8: every bookmark and range of the PDF is accounted for once, or nothing is restored.
#[test]
fn a_record_that_does_not_account_for_the_pdfs_lists_is_refused() {
    let source = source();
    let mut session = open(&source); delete(&mut session, "OwnB"); rename(&mut session, "OwnC", "Typed"); label(&mut session, LabelOp::Delete { start_page: 4 });
    let good = journaled(&session);
    restore_recovery_session(&mut open(&source), &good).unwrap();
    let broken = |why: &str, change: &dyn Fn(&mut RecoveryRecord)| { let mut record = good.clone(); change(&mut record); assert!(record != good); refused(&source, &record, why); };
    broken("a bookmark left out", &|record| { record.edit_state.outline.as_mut().unwrap().entries.pop(); });
    broken("a deleted bookmark left out", &|record| { record.edit_state.outline.as_mut().unwrap().deleted.pop(); });
    broken("a bookmark twice", &|record| { let outline = record.edit_state.outline.as_mut().unwrap(); let again = outline.entries[0].clone(); outline.entries.push(again); });
    broken("kept and deleted", &|record| { let outline = record.edit_state.outline.as_mut().unwrap(); let item = outline.entries[0].item.unwrap(); outline.deleted.push(item); });
    broken("a bookmark the PDF lacks", &|record| record.edit_state.outline.as_mut().unwrap().entries.push(RecoveryBookmark { item: Some((999_999, 0)), ..Default::default() }));
    broken("a deleted bookmark the PDF lacks", &|record| record.edit_state.outline.as_mut().unwrap().deleted.push((999_999, 0)));
    broken("a title the editor would clean", &|record| record.edit_state.outline.as_mut().unwrap().entries.last_mut().unwrap().title = Some(" Typed".into()));
    broken("a page the PDF lacks", &|record| record.edit_state.outline.as_mut().unwrap().entries.push(RecoveryBookmark { page: Some(PAGES as u32), title: Some("x".into()), ..Default::default() }));
    broken("no tree", &|record| record.edit_state.outline.as_mut().unwrap().entries[0].depth = 1);
    broken("a range left out", &|record| { record.edit_state.labels.as_mut().unwrap().ranges.pop(); });
    broken("a removed range left out", &|record| { record.edit_state.labels.as_mut().unwrap().removed.pop(); });
    broken("a range the PDF lacks", &|record| record.edit_state.labels.as_mut().unwrap().ranges.push(RecoveryLabelRange { start: 5, set: None }));
    broken("a removed range the PDF lacks", &|record| record.edit_state.labels.as_mut().unwrap().removed.push(5));
    // SM7 N2: a range that leaves its prefix to the PDF needs a range of the PDF there, and something to show.
    let set = |style| Some(crate::recovery_journal::RecoveryLabelSet { style, prefix: None, first: 1 });
    broken("a prefix taken from no range", &|record| record.edit_state.labels.as_mut().unwrap().ranges.push(RecoveryLabelRange { start: 5, set: set(Some(crate::recovery_journal::RecoveryLabelStyle::Decimal)) }));
    broken("pages out of order beside labels", &|record| record.edit_state.pages.swap(0, 1));
    // The same list as the PDF's is not an edit, and a PDF whose lists cannot be read has none to compare with.
    let mut same = journaled(&session); let mut fresh = open(&source); fresh.bookmark_view();
    same.edit_state.labels = None;
    same.edit_state.outline = Some(crate::recovery_journal::RecoveryOutline { entries: fresh.outline.own().unwrap().iter().map(|entry| RecoveryBookmark { item: entry.origin, depth: entry.depth as u8, open: entry.open, ..Default::default() }).collect(), deleted: vec![] });
    refused(&source, &same, "nothing differs");
    same.edit_state.outline = None;
    same.edit_state.labels = Some(crate::recovery_journal::RecoveryLabels { ranges: [0, 2, 4].map(|start| RecoveryLabelRange { start, set: None }).into(), removed: vec![] });
    refused(&source, &same, "no label differs");
    let mut document = lopdf::Document::load_mem(&source).unwrap();
    let root = document.catalog().unwrap().get(b"Outlines").unwrap().as_reference().unwrap(); document.get_dictionary_mut(root).unwrap().set("Type", "Other");
    refused(&bytes(document), &good, "bookmarks that cannot be read");
}

/// SM7 N2 and N3: what only the PDF can show is checked against the PDF.
#[test]
fn a_range_with_nothing_to_show_and_too_much_text_in_all_are_refused() {
    let mut document = sample();
    crate::page_label_edit::write(&mut document, &[range(0, "", Some(Style::Decimal), 1), range(2, "", Some(Style::Decimal), 9)]).unwrap();
    let bare = bytes(document);
    let mut session = open(&bare); label(&mut session, set(2, Some(Style::AlphaLower), "", 1));
    let mut record = journaled(&session);
    record.edit_state.labels.as_mut().unwrap().ranges[1].set.as_mut().unwrap().style = None;
    refused(&bare, &record, "neither a number nor a prefix");
    // The PDF's own titles count towards the limit on all titles, although the record does not hold them.
    let mut document = sample(); with_outline(&mut document, &(0..700).map(|index| Item(format!("Own{index:0>1300}").leak(), Some(0), vec![])).collect::<Vec<_>>());
    let source = bytes(document);
    let mut session = open(&source); let after = session.bookmark_view().entries.last().unwrap().uid;
    mark(&mut session, BookmarkOp::Add { page: 1, title: "\u{1f4c4}".repeat(512), after: Some(after) });
    let mut record = journaled(&session);
    let entries = &mut record.edit_state.outline.as_mut().unwrap().entries;
    let added = entries.last().unwrap().clone(); entries.extend(std::iter::repeat_n(added, 250));
    refused(&source, &record, "too much text in all");
}

#[test]
fn the_extremes_restore() {
    // Everything removed.
    let source = source(); let mut session = open(&source);
    for title in ["OwnA", "OwnB", "OwnC"] { delete(&mut session, title); }
    for start_page in [4, 2, 0] { label(&mut session, LabelOp::Delete { start_page }); }
    let mut restored = survives(&mut session);
    assert!(restored.bookmark_view().entries.is_empty() && restored.label_view().ranges.is_empty());
    let copy = lopdf::Document::load_mem(&restored.export(None).unwrap()).unwrap();
    assert!(copy.catalog().unwrap().get(b"Outlines").is_err() && copy.catalog().unwrap().get(b"PageLabels").is_err());
    // As many bookmarks as there may be, as deep as they may go.
    let titles = (0..crate::outline_edit::MAX_ENTRIES).map(|index| format!("Typed {index}")).collect::<Vec<_>>();
    let mut session = open(&bytes(sample())); session.bookmark_view();
    let entries = titles.iter().enumerate().map(|(index, title)| crate::outline_edit::Entry { uid: index as u32, origin: None, title: title.clone(), renamed: false, depth: index.min(crate::outline_edit::MAX_DEPTH - 1), open: index % 2 == 0, source_page: Some(index % PAGES) }).collect();
    session.outline.put_back(entries, titles.len() as u32).unwrap(); session.revision = 1;
    assert_eq!(survives(&mut session).bookmark_view().entries.len(), 1_000);
}

/// A failed write takes both lists, their steps and the revision back together (B11).
#[test]
fn a_snapshot_holds_both_lists() {
    let mut session = open(&source()); rename(&mut session, "OwnA", "Typed"); label(&mut session, LabelOp::Delete { start_page: 4 });
    let state = |session: &mut EditSession| (serde_json::to_string(&session.bookmark_view()).unwrap(), serde_json::to_string(&session.label_view()).unwrap(), session.revision);
    let (snapshot, before) = (session.snapshot(), state(&mut session));
    delete(&mut session, "OwnC"); mark(&mut session, BookmarkOp::Undo); label(&mut session, LabelOp::Undo);
    assert!(state(&mut session) != before);
    session.restore(snapshot);
    assert_eq!(state(&mut session), before);
}

/// B5: the PDF's own prefix can be too long to write again. Such an edit is refused by page, not by text, because it could be
/// neither saved nor restored.
#[test]
fn a_prefix_too_long_to_write_again_is_named_by_its_page() {
    let mut document = lopdf::Document::load_mem(&source()).unwrap();
    let long = lopdf::Object::string_literal([b"Own".as_slice(), &[0xe9; 300]].concat());
    let labels = document.add_object(lopdf::dictionary! { "Nums" => vec![0.into(), lopdf::dictionary! { "S" => "D" }.into(), 3.into(), lopdf::dictionary! { "P" => long }.into()] });
    document.catalog_mut().unwrap().set("PageLabels", labels);
    let mut session = open(&bytes(document));
    let version = session.label_view().version;
    let error = session.label_edit(version, set(1, None, "Typed", 1)).unwrap_err();
    assert!(error.contains("starts on page 4") && !error.contains("Own"), "{error}");
    assert!(!session.unsaved() && session.revision == 0);
    label(&mut session, set(3, None, "Short", 1)); survives(&mut session);
}
