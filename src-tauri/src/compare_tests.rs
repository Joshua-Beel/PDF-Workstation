//! Tests for the text comparison, by SM7 condition (C1-1 to C1-8).

use super::*;
use crate::editor::PageEdit;
use crate::redaction_job::tests::{open_bytes, pdf, service};
use crate::service::DocumentInfo;

fn go(service: &PdfService, old: &DocumentInfo, new: &DocumentInfo) -> Result<Comparison, String> { go_with(service, old, new, patient()) }
fn go_with(service: &PdfService, old: &DocumentInfo, new: &DocumentInfo, limits: Limits) -> Result<Comparison, String> { run(service, at(old), at(new), limits, &Control::new()) }
/// The app's limits, but with more time. All tests of this process share one worker, so in a full run every request waits
/// behind those of other tests. These waits still end.
fn patient() -> Limits { Limits { reading: Duration::from_secs(300), total: Duration::from_secs(360), ..Limits::default() } }
fn at(document: &DocumentInfo) -> CombineSource { CombineSource { id: document.id, revision: document.revision } }

/// One page for each text, one line of the page for each line of the text. `\ddd` in a line is a WinAnsi character.
pub(crate) fn text_pdf(pages: &[&str]) -> Vec<u8> {
    let pages = pages.iter().map(|text| {
        let lines = text.lines().map(|line| format!("({}) Tj 0 -14 Td", line.replace('(', "\\(").replace(')', "\\)"))).collect::<Vec<_>>().join(" ");
        ("/MediaBox [0 0 600 800]".to_owned(), format!("BT /F1 10 Tf 20 770 Td {lines} ET"))
    }).collect::<Vec<_>>();
    pdf("", &pages, &[])
}

/// Compares two sets of pages through the real worker, both ways round, and returns the first result.
fn pair(old: &[&str], new: &[&str]) -> Comparison {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let (old_bytes, new_bytes) = (text_pdf(old), text_pdf(new));
    let (old, new) = (open_bytes(&service, folder.path(), "old.pdf", &old_bytes), open_bytes(&service, folder.path(), "new.pdf", &new_bytes));
    let result = go(&service, &old, &new).unwrap();
    let swapped = go(&service, &new, &old).unwrap();
    assert_eq!((&result.old, &result.new, result.change_count == 0), (&swapped.new, &swapped.old, swapped.change_count == 0));
    // It only reads: both files are as they were and nothing else appeared.
    assert_eq!((std::fs::read(folder.path().join("old.pdf")).unwrap(), std::fs::read(folder.path().join("new.pdf")).unwrap()), (old_bytes, new_bytes));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    for document in [old, new] { tauri::async_runtime::block_on(service.close(document.id)).unwrap(); }
    result
}

fn texts(result: &Comparison) -> Vec<(&str, &str)> { result.changes.iter().map(|change| (change.old_text.as_str(), change.new_text.as_str())).collect() }

/// The changes between two texts, without a PDF.
fn between(old: &str, new: &str) -> Vec<(String, String)> {
    let result = compare_texts(&[old], &[new], &Control::new(), Instant::now() + Duration::from_secs(60)).unwrap();
    result.changes.into_iter().map(|change| (change.old_text, change.new_text)).collect()
}
fn plain(text: &str) -> ComparableText { ComparableText { text: text.to_owned(), reliable: true } }
fn compare_texts(old: &[&str], new: &[&str], control: &Control, until: Instant) -> Result<Comparison, String> {
    let mut keys = Keys::default();
    let [old, new] = [old, new].map(|pages| read_texts(pages, &mut keys));
    compare(old, new, &keys, control, until)
}
fn read_texts(pages: &[&str], keys: &mut Keys) -> Stream {
    let mut stream = Stream::new(Source { pages: pages.len(), unsaved: false });
    for page in pages { assert!(stream.add(PageRead::Text(plain(page)), keys, &Limits::default())); }
    stream
}

// C1-7: what counts and what does not.

#[test]
fn spacing_ligatures_soft_hyphens_and_line_ends_do_not_count() {
    for (old, new) in [
        ("one two three", "one   two\r\n\tthree "), ("one two", "one\u{a0}two"),
        ("office fluff first", "o\u{fb03}ce \u{fb02}u\u{fb00} \u{fb01}rst"), ("example", "ex\u{ad}am\u{ad}ple"),
        ("an example here", "an exam-\r\nple here"), ("an example here", "an exam\u{ad}\r\nple here"),
        ("a well-known case", "a well-\r\nknown case"), ("Smith-Jones", "Smith-\r\nJones"), ("-5/bblday net", "-5/bbl-\r\nday net"), ("2-4-inch-wide", "2-4-inch-\r\nwide"), ("a-b-c-d", "a-\r\nb-c-\r\nd"), ("abb-cd", "a-\r\nbb-c-\r\nd"),
    ] {
        assert!(between(old, new).is_empty(), "{old:?} {new:?}: {:?}", between(old, new));
        assert!(between(new, old).is_empty(), "{new:?} {old:?}");
    }
}

#[test]
fn numbers_signs_punctuation_and_case_always_count() {
    for (old, new) in [
        ("1 000", "1000"), ("1000", "1001"), ("1,000", "1.000"), ("1000.", "1000"), ("-5", "5"), ("5", "+5"), ("$5", "\u{20ac}5"), ("5%", "5"), ("Shall", "shall"), ("end;", "end."),
        ("some thing", "something"), ("10-\r\n20", "1020"), ("10\u{ad}20", "1020"), ("10\u{ad}\r\n20", "1020"), ("W-\r\n9", "W9"), ("\u{ad}5", "5"), ("x -\r\ny", "x y"), ("re-sign", "resign"),
        ("-5/bbl-\r\nday", "5/bblday"), ("-5/bbl-\r\nday", "5/bbl-\r\nday"), ("2020-21/pre-\r\npaid", "202021/prepaid"), ("2-4-inch-\r\nwide", "24-inch-\r\nwide"), ("-5mm-\r\nthick", "5mm-\r\nthick"), ("-5mm-\r\nthick", "5mmthick"), ("a-bc-\r\nd", "ab-\r\ncd"), ("a--\r\nb", "ab"),
        ("co\u{2}op", "coop"), ("co\u{b}op", "co op"), ("co\u{85}op", "co op"), ("co\nop", "co op"), ("co\rop", "co op"),
        ("\u{2212}5", "-5"), ("one\u{200b}two", "onetwo"),
    ] {
        assert!(!between(old, new).is_empty(), "{old:?} and {new:?} were taken as equal");
        assert!(!between(new, old).is_empty(), "{new:?} and {old:?} were taken as equal");
    }
}

// C1-8: untrusted text.

#[test]
fn control_and_direction_characters_are_shown_and_markup_stays_text() {
    let change = &between("pay 10", "pay \u{202e}01<b>\u{200b}\u{2066}\u{feff}\u{e0041}")[0];
    assert_eq!(change.1, "[U+202E]01<b>[U+200B][U+2066][U+FEFF][U+E0041]");
    let mut shown = String::new();
    push_visible(&mut shown, "a\u{7}b\u{e000}c\u{fffd}d\u{ad}e");
    assert_eq!(shown, "a[U+0007]b[U+E000]c[U+FFFD]d[U+00AD]e");
}

#[test]
fn a_long_passage_and_a_long_list_are_cut_and_counted() {
    let long = format!("start {} {}", "x".repeat(5_000), "word ".repeat(5_000));
    let change = &between("start", &long)[0];
    assert!(change.1.ends_with('…') && change.1.chars().count() <= MAX_PASSAGE_CHARS + 1);
    let (old, new) = ((0..3_000).map(|n| format!("k{n} a{n}")).collect::<Vec<_>>().join(" "), (0..3_000).map(|n| format!("k{n} b{n}")).collect::<Vec<_>>().join(" "));
    let result = compare_texts(&[&old], &[&new], &Control::new(), Instant::now() + Duration::from_secs(60)).unwrap();
    assert_eq!((result.changes.len(), result.change_count), (MAX_CHANGES, 3_000));
}

// The whole path, with PDFium's own text.

#[test]
fn known_edits_are_found_on_the_right_pages() {
    let same = pair(&["Alpha beta gamma.", "Delta epsilon."], &["Alpha beta gamma.", "Delta epsilon."]);
    assert!(same.has_text && same.changes.is_empty() && !same.coarse && same.limit.is_none());
    assert_eq!((same.old.compared.clone(), same.new.compared.clone()), (vec![0, 1], vec![0, 1]));

    let digit = pair(&["First page.", "Pay $1,250.00 by May 3."], &["First page.", "Pay $1,350.00 by May 3."]);
    assert_eq!(texts(&digit), [("$1,250.00", "$1,350.00")]);
    let change = &digit.changes[0];
    assert_eq!((change.old_pages, change.new_pages, change.before.as_str(), change.after.as_str(), change.uncertain), ([1, 1], [1, 1], "First page. Pay", "by May 3.", false));

    let moved = pair(&["One two three.\nFour five six.", "Seven eight."], &["One two three.", "Four five six.\nSeven eight."]);
    assert!(moved.changes.is_empty(), "{:?}", moved.changes);

    let inserted = pair(&["One two.", "Five six."], &["One two.", "Three four.", "Five six."]);
    assert_eq!(texts(&inserted), [("", "Three four.")]);
    assert_eq!((inserted.changes[0].old_pages, inserted.changes[0].new_pages, inserted.changes[0].uncertain), ([0, 0], [1, 1], false));

    let removed = pair(&["One two three."], &["One three."]);
    assert_eq!(texts(&removed), [("two", "")]);

    let replaced = pair(&["One two three four."], &["One 2 3 four."]);
    assert_eq!((texts(&replaced), replaced.change_count), (vec![("two three", "2 3")], 1));

    let reordered = pair(&["Left column here.\nRight column there."], &["Right column there.\nLeft column here."]);
    assert!(!reordered.changes.is_empty());
}

#[test]
fn text_as_pdfium_gives_it_keeps_the_rules_for_hyphens_and_numbers() {
    let mut wrong = Vec::new();
    for (old, new) in [("This is an example of text.", "This is an exam-\nple of text."), ("A well-known case.", "A well-\nknown case."), ("For Smith-Jones only.", "For Smith-\nJones only."), ("One two three.", "One  two\nthree.")] {
        let result = pair(&[old], &[new]);
        if !result.changes.is_empty() || result.new.compared != [0] { wrong.push(format!("{old:?} and {new:?}: {result:?}")); }
    }
    for (old, new) in [("Total 1 000 due", "Total 1000 due"), ("Pages 10-\n20 only", "Pages 1020 only"), ("Form W-\n9 only", "Form W9 only"), ("Loss -5 now", "Loss 5 now"), ("Fee \\2445 now", "Fee \\2005 now")] {
        if pair(&[old], &[new]).changes.is_empty() { wrong.push(format!("{old:?} and {new:?} were taken as equal")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // A changed word shows the hyphen as a hyphen.
    let changed = pair(&["An example."], &["An exam-\nqle."]);
    assert_eq!((texts(&changed), changed.changes[0].uncertain), (vec![("example.", "exam-qle.")], false));
}

// C1-5: page states.

#[test]
fn pages_without_text_are_named_and_never_counted_as_compared() {
    let scan = pair(&["Some text."], &[""]);
    assert!(!scan.has_text && scan.changes.is_empty() && scan.new.compared.is_empty());
    assert_eq!(scan.new.no_text, [0]);

    // Text that may be on the page without text is reported, with the doubt.
    let partly = pair(&["One two.", "Three four.", "Five six."], &["One two.", "", "Five six."]);
    assert_eq!((texts(&partly), partly.changes[0].uncertain, partly.new.no_text.clone(), partly.new.compared.clone()), (vec![("Three four.", "")], true, vec![1], vec![0, 2]));
}

/// A page whose font says that "B" means the given character.
fn mapped(unicode: &str) -> Vec<u8> { mapped_text(unicode, "(A B C) Tj") }
pub(crate) fn mapped_text(unicode: &str, show: &str) -> Vec<u8> {
    let map = format!("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /X def /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 7 beginbfchar <41> <0041> <42> <{unicode}> <43> <0043> <63> <0063> <6F> <006F> <70> <0070> <2D> <002D> endbfchar endcmap end end");
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /ToUnicode 7 0 R >>".to_owned();
    pdf("", &[("/MediaBox [0 0 600 800] /Resources << /Font << /F1 6 0 R >> >>".into(), format!("BT /F1 10 Tf 20 700 Td {show} ET"))], &[font, format!("<< /Length {} >>\nstream\n{map}\nendstream", map.len())])
}

// C1-5 and C1-7, found in review: a sign, a range or a character without meaning must never be hidden.

#[test]
fn only_the_hyphen_at_the_line_end_is_ignored() {
    let mut wrong = Vec::new();
    for (old, new) in [
        ("Price $-5/bbl-\nday net", "Price $5/bblday net"), ("Term 2020-21/pre-\npaid", "Term 202021/prepaid"),
        ("Pipe 2-4-inch-\nwide", "Pipe 24-inch-\nwide"), ("Pipe -5mm-\nthick", "Pipe 5mm-\nthick"), ("Pipe -5mm-\nthick", "Pipe 5mmthick"), ("A re-en-\ntry", "A reentry"),
    ] {
        let result = pair(&[old], &[new]);
        if result.changes.is_empty() { wrong.push(format!("{old:?} and {new:?} were taken as equal")); }
    }
    for (old, new) in [("Price $-5/bbl-\nday net", "Price $-5/bblday net"), ("Pipe 2-4-inch-\nwide", "Pipe 2-4-inch-wide"), ("A re-en-\ntry", "A re-entry")] {
        let result = pair(&[old], &[new]);
        if !result.changes.is_empty() || result.old.compared != [0] { wrong.push(format!("{old:?} and {new:?}: {result:?}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A page with "coBop" in a font that names the glyph for B with a name that has no meaning.
pub(crate) fn unnamed_glyph() -> Vec<u8> {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [66 /zork] >> >>".to_owned();
    pdf("", &[("/MediaBox [0 0 600 800] /Resources << /Font << /F1 6 0 R >> >>".into(), "BT /F1 10 Tf 20 700 Td (coBop) Tj ET".into())], &[font])
}

#[test]
fn a_character_without_meaning_is_never_a_hyphen_or_a_space() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let mut wrong = Vec::new();
    let mut check = |name: &str, bytes: Vec<u8>, plain: &str| {
        let old = open_bytes(&service, folder.path(), &format!("{name}-old.pdf"), &text_pdf(&[plain]));
        let new = open_bytes(&service, folder.path(), &format!("{name}-new.pdf"), &bytes);
        for (result, new_side) in [(go(&service, &old, &new).unwrap(), true), (go(&service, &new, &old).unwrap(), false)] {
            let side = if new_side { &result.new } else { &result.old };
            if side.unreliable != [0] || !side.compared.is_empty() { wrong.push(format!("{name}: {result:?}")); }
        }
    };
    // Mapped to a control character by the file, between letters and between spaces.
    for unicode in ["0002", "FFFE", "0000", "0001", "000A", "000B", "000C", "000D", "0085", "001F"] {
        check(&format!("inside-{unicode}"), mapped_text(unicode, "(coBop) Tj"), "coop");
        check(&format!("apart-{unicode}"), mapped_text(unicode, "(co B op) Tj"), "co op");
    }
    // No mapping at all.
    for code in ["\\002", "\\001", "\\013", "\\014", "\\037"] { check(&format!("code-{}", &code[1..]), text_pdf(&[&format!("co{code}op")]), "coop"); }
    // A glyph name that means nothing: PDFium gives its code, here an ordinary letter.
    check("named", unnamed_glyph(), "coop");
    check("named-as-letter", unnamed_glyph(), "coBop");
    // One real hyphen at a line end does not vouch for another U+0002.
    check("both", mapped_text("0002", "(coBop co-) Tj 0 -14 Td (op) Tj"), "coop coop");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Text boxes, saved by any app or added here and not yet saved, are not page text. The panel and the guide say so.
#[test]
fn text_boxes_saved_or_not_are_not_compared() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let page = |entries: &str| vec![(format!("/MediaBox [0 0 600 800]{entries}"), "BT /F1 10 Tf 20 770 Td (Same words) Tj ET".to_owned())];
    let drawn = "BT /F1 12 Tf 2 5 Td (Boxed) Tj ET";
    let saved = pdf("", &page(" /Annots [6 0 R]"), &[
        "<< /Type /Annot /Subtype /FreeText /Rect [50 600 200 630] /F 4 /DA (/F1 12 Tf 0 g) /Contents (Boxed) /AP << /N 7 0 R >> >>".to_owned(),
        format!("<< /Type /XObject /Subtype /Form /BBox [0 0 150 30] /Resources << /Font << /F1 3 0 R >> >> /Length {} >>\nstream\n{drawn}\nendstream", drawn.len()),
    ]);
    let old = open_bytes(&service, folder.path(), "old.pdf", &pdf("", &page(""), &[]));
    let saved = open_bytes(&service, folder.path(), "saved.pdf", &saved);
    let added = open_bytes(&service, folder.path(), "added.pdf", &pdf("", &page(""), &[]));
    let text_box = serde_json::from_value(serde_json::json!({ "rect": { "x": 0.1, "y": 0.4, "width": 0.3, "height": 0.1 }, "text": "Boxed" })).unwrap();
    let added = tauri::async_runtime::block_on(service.create_text_box(added.id, added.revision, 0, text_box, 0)).unwrap();
    for (new, unsaved) in [(saved, false), (added, true)] {
        let result = go(&service, &old, &new).unwrap();
        assert_eq!((result.change_count, result.new.compared.len(), result.new.unsaved), (0, 1, unsaved));
    }
}

/// Unsaved Fill & Sign text and typed signatures are compared, through a short-lived document over the marked bytes.
/// It is closed when the comparison ends, is cancelled or fails, and the file as opened never gets one.
#[test]
fn a_file_with_unsaved_marks_is_read_through_a_short_lived_document() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let old = open_bytes(&service, folder.path(), "old.pdf", &text_pdf(&["Same words", "Second page"]));
    let mut new = open_bytes(&service, folder.path(), "new.pdf", &text_pdf(&["Same words", "Second page"]));
    for (y, kind) in [(0.3, serde_json::json!({ "text": { "text": "Typed", "size": 12 } })), (0.5, serde_json::json!({ "signatureText": { "text": "Signed", "size": 24 } })), (0.7, serde_json::json!({ "tick": { "width": 1.5 } }))] {
        let mut mark = serde_json::json!({ "x": 0.2, "y": y, "colour": [0, 0, 0], "kind": kind });
        if y > 0.6 { mark["width"] = 0.05.into(); mark["height"] = 0.05.into(); }
        let mark = serde_json::from_value::<crate::fill_input::MarkInput>(mark).unwrap().resolve(&Default::default()).unwrap();
        new = tauri::async_runtime::block_on(service.place_mark(new.id, new.revision, 0, mark, 0)).unwrap();
    }
    let readers = || (service.comparison_readers(old.id).0, service.comparison_readers(new.id));
    assert_eq!(readers(), (false, (false, false)));
    let (used, control) = (std::cell::Cell::new(false), Control::new());
    let result = run_steps(&service, at(&old), at(&new), patient(), &control, &|step| if step == Step::Read { used.set(readers() == (true, (false, true))); }).unwrap();
    assert!(used.get(), "the marked document was read directly");
    let added: String = result.changes.iter().map(|change| format!("{}{} ", change.old_text, change.new_text)).collect();
    assert_eq!(added.split_whitespace().collect::<Vec<_>>(), ["Typed", "Signed"]);
    assert_eq!(readers(), (false, (false, false)));
    // Cancelled after reading.
    let cancelled = run_steps(&service, at(&old), at(&new), patient(), &control, &|step| if step == Step::Read { assert_eq!(readers(), (true, (false, true))); control.cancel(); });
    assert_eq!(cancelled.unwrap_err(), CANCELLED); assert_eq!(readers(), (false, (false, false)));
    // Failed, because an edit made another document of the marks.
    let failed = run_steps(&service, at(&old), at(&new), patient(), &Control::new(), &|step| if step == Step::Read { tauri::async_runtime::block_on(service.edit(new.id, PageEdit::Undo, 0)).unwrap(); });
    assert!(failed.is_err()); assert_eq!(readers(), (false, (false, false)));
}

#[test]
fn undecodable_characters_make_a_page_unreliable() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let old = open_bytes(&service, folder.path(), "plain.pdf", &mapped("0042"));
    for (name, unicode, reliable) in [("same", "0042", true), ("other", "0058", true), ("private", "E001", false), ("replacement", "FFFD", false)] {
        let new = open_bytes(&service, folder.path(), &format!("{name}.pdf"), &mapped(unicode));
        let result = go(&service, &old, &new).unwrap();
        assert_eq!((result.new.compared.len(), result.new.unreliable.len()), if reliable { (1, 0) } else { (0, 1) }, "{name}: {result:?}");
        assert_eq!(result.changes.is_empty(), name == "same");
        assert!(result.changes.iter().all(|change| change.uncertain != reliable), "{name}");
    }
    let mut stream = Stream::new(Source { pages: 13, unsaved: false });
    let mut keys = Keys::default();
    for (at, text) in ["fine", "bad\u{1}", "bad\u{fffd}", "bad\u{f0b7}", "bad\u{ffff}", "bad\u{2}bad", "bad\u{fffe}\r\nbad", "bad \u{b} bad", "bad\u{c}", "bad\u{85}bad", "bad\nbad", "bad\rbad"].iter().enumerate() { assert!(stream.add(PageRead::Text(plain(text)), &mut keys, &Limits::default())); assert_eq!(stream.side.unreliable.len(), at); }
    let mut stream = Stream::new(Source { pages: 2, unsaved: false });
    assert!(stream.add(PageRead::Unreadable, &mut keys, &Limits::default()) && !stream.add(PageRead::TooLong, &mut keys, &Limits::default()));
    assert_eq!((stream.side.unreadable, stream.side.over_limit), (vec![0], vec![1]));
}

#[test]
fn only_a_change_near_an_unread_character_is_uncertain() {
    let words = |from: usize, to: usize| (from..to).map(|n| format!("w{n}")).collect::<Vec<_>>().join(" ");
    // The page has an unread character between w20 and w21, and one word of it changes.
    let page = |changed: usize, unread: &str| format!("{} {unread} {}", words(0, 21), words(21, 60)).replace(&format!("w{changed} "), "other ");
    let compare_page = |old: ComparableText, new: ComparableText| {
        let mut keys = Keys::default();
        let [old, new] = [old, new].map(|page| { let mut stream = Stream::new(Source { pages: 1, unsaved: false }); assert!(stream.add(PageRead::Text(page), &mut keys, &Limits::default())); stream });
        compare(old, new, &keys, &Control::new(), Instant::now() + Duration::from_secs(60)).unwrap()
    };
    for unread in ["\u{fffd}", "7\u{fffd}5", "\u{e001}"] {
        for (changed, uncertain) in [(2, false), (14, false), (16, true), (20, true), (21, true), (25, true), (27, false), (50, false)] {
            let result = compare_page(plain(&page(999, unread)), plain(&page(changed, unread)));
            assert_eq!((result.change_count, result.changes[0].uncertain), (1, uncertain), "{unread:?} {changed}");
            // The page is never one of the compared pages, on either side.
            assert_eq!((&result.old.unreliable, &result.new.unreliable, result.old.compared.len(), result.new.compared.len()), (&vec![0], &vec![0], 0, 0));
        }
        // An unread character in one file only counts for both sides of the change.
        for (old, new) in [(unread, "word"), ("word", unread)] {
            let result = compare_page(plain(&page(999, old)), plain(&page(999, new)));
            assert!(result.change_count == 1 && result.changes[0].uncertain);
        }
    }
    // When PDFium only says that something on the page has no known meaning, the place is unknown and every change counts.
    let result = compare_page(ComparableText { reliable: false, ..plain(&page(999, "\u{fffd}")) }, plain(&page(50, "\u{fffd}")));
    assert!(result.changes[0].uncertain);
    let result = compare_page(ComparableText { reliable: false, ..plain(&page(999, "word")) }, plain(&page(50, "word")));
    assert!(result.changes[0].uncertain);
    // A change at the start of the next page is near an unread character at the end of this one.
    let mut keys = Keys::default();
    let [old, new] = ["next", "other"].map(|word| { let mut stream = Stream::new(Source { pages: 2, unsaved: false }); for text in ["one two \u{fffd}".to_owned(), format!("{word} three")] { assert!(stream.add(PageRead::Text(plain(&text)), &mut keys, &Limits::default())); } stream });
    assert!(compare(old, new, &keys, &Control::new(), Instant::now() + Duration::from_secs(60)).unwrap().changes[0].uncertain);
}

/// The place of an unread character, and of a page with unknown places, counts through the whole file, not each page.
#[test]
fn an_unread_character_after_the_first_page_is_found_where_it_is() {
    let page = |name: &str, changed: usize, unread: &str| (0..60).map(|n| match n { _ if n == changed => "other".to_owned(), 30 => unread.to_owned(), _ => format!("{name}{n}") }).collect::<Vec<_>>().join(" ");
    let changed_on = |at: usize, changed: usize, unread: &str, reliable: bool| {
        let mut keys = Keys::default();
        let [old, new] = [usize::MAX, changed].map(|changed| {
            let mut stream = Stream::new(Source { pages: 3, unsaved: false });
            for (index, name) in ["a", "b", "c"].into_iter().enumerate() {
                let text = page(name, if index == at { changed } else { usize::MAX }, if index == 1 { unread } else { "word" });
                assert!(stream.add(PageRead::Text(ComparableText { text, reliable: reliable || index != 1 }), &mut keys, &Limits::default()));
            }
            stream
        });
        let result = compare(old, new, &keys, &Control::new(), Instant::now() + Duration::from_secs(60)).unwrap();
        assert_eq!((result.change_count, &result.new.unreliable), (1, &vec![1]));
        result.changes[0].uncertain
    };
    // On page 2: near the character, and far from it.
    for (word, uncertain) in [(3, false), (24, false), (25, true), (31, true), (35, true), (36, false), (57, false)] { assert_eq!(changed_on(1, word, "\u{fffd}", true), uncertain, "{word}"); }
    // With an unknown place: all of page 2, and five words of the pages before and after it.
    for (at, word, uncertain) in [(1, 3, true), (1, 57, true), (0, 54, false), (0, 55, true), (2, 4, true), (2, 5, false)] { assert_eq!(changed_on(at, word, "word", false), uncertain, "{at} {word}"); }
}

#[test]
fn a_page_of_characters_without_meaning_is_not_a_page_without_text() {
    let (mut stream, mut keys) = (Stream::new(Source { pages: 2, unsaved: false }), Keys::default());
    for reliable in [false, true] { assert!(stream.add(PageRead::Text(ComparableText { text: String::new(), reliable }), &mut keys, &Limits::default())); }
    assert_eq!((stream.side.unreliable, stream.side.no_text), (vec![0], vec![1]));
}

// C1-1 and C1-2: permission and revisions.

fn restricted() -> Vec<u8> {
    use lopdf::{EncryptionState, EncryptionVersion, Object, Permissions};
    let mut document = lopdf::Document::load_mem(&text_pdf(&["Secret words."])).unwrap();
    document.trailer.set("ID", vec![Object::string_literal("compare-id"), Object::string_literal("compare-id")]);
    let state = EncryptionState::try_from(EncryptionVersion::V2 { document: &document, owner_password: "owner", user_password: "", key_length: 128, permissions: Permissions::PRINTABLE }).unwrap();
    document.encrypt(&state).unwrap();
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes
}

#[test]
fn a_restricted_file_is_refused_as_old_and_as_new_before_any_page_is_read() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let open = open_bytes(&service, folder.path(), "open.pdf", &text_pdf(&["Open words."]));
    let closed = open_bytes(&service, folder.path(), "restricted.pdf", &restricted());
    for (old, new, name) in [(&closed, &open, "Old"), (&open, &closed, "New")] {
        let control = Control::new();
        assert_eq!(run(&service, at(old), at(new), patient(), &control).unwrap_err(), format!("{name} file: This PDF does not allow text and graphics extraction."));
        assert_eq!(control.progress(), Progress { comparing: false, pages_done: 0, page_count: 0 });
    }
    assert!(tauri::async_runtime::block_on(service.compare_page(at(&closed), 0)).is_err());
    assert!(go(&service, &open, &open).unwrap_err().contains("two different"));
}

fn long_fixture(service: &PdfService) -> DocumentInfo {
    tauri::async_runtime::block_on(service.open(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../test-corpus/synthetic-text-1500.pdf"))).unwrap()
}

/// Runs a comparison of two long files, does something once it is reading, and returns the result and how long it took to answer.
fn interrupted(service: &PdfService, old: CombineSource, new: CombineSource, act: impl FnOnce(&Control)) -> (Result<Comparison, String>, Duration) {
    let control = Control::new();
    std::thread::scope(|scope| {
        let job = scope.spawn(|| run(service, old, new, patient(), &control));
        while control.progress().pages_done == 0 && !job.is_finished() { std::thread::sleep(Duration::from_millis(1)); }
        act(&control);
        let acted = Instant::now();
        (job.join().unwrap(), acted.elapsed())
    })
}

#[test]
fn an_edit_or_a_closed_file_discards_the_result_and_unsaved_edits_are_named() {
    let service = service();
    let (mut old, mut new) = (long_fixture(&service), long_fixture(&service));
    for edit_old in [true, false] {
        let id = if edit_old { old.id } else { new.id };
        let mut edited = None;
        let (result, _) = interrupted(&service, at(&old), at(&new), |_| edited = Some(tauri::async_runtime::block_on(service.edit(id, PageEdit::Delete { pages: vec![1_400] }, 0)).unwrap()));
        assert!(result.unwrap_err().contains("Document changed"));
        assert!(go(&service, &old, &new).unwrap_err().contains("Document changed"));
        if edit_old { old = edited.unwrap(); } else { new = edited.unwrap(); }
    }
    let result = go(&service, &old, &new).unwrap();
    assert!(result.old.unsaved && result.new.unsaved && result.changes.is_empty());
    assert_eq!((result.old.compared.len(), result.new.compared.len()), (1_499, 1_499));
    let (result, _) = interrupted(&service, at(&old), at(&new), |_| tauri::async_runtime::block_on(service.close(new.id)).unwrap());
    assert!(result.unwrap_err().contains("closed"));
}

#[test]
fn an_edit_or_a_closed_file_after_the_last_page_discards_the_result() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    for (at_step, edit_old) in [(Step::Read, true), (Step::Compared, true), (Step::Read, false), (Step::Compared, false)] {
        let name = format!("{at_step:?}-{edit_old}");
        let old = open_bytes(&service, folder.path(), &format!("{name}-old.pdf"), &text_pdf(&["One.", "Two."]));
        let new = open_bytes(&service, folder.path(), &format!("{name}-new.pdf"), &text_pdf(&["One.", "Two."]));
        let id = if edit_old { old.id } else { new.id };
        let result = run_steps(&service, at(&old), at(&new), patient(), &Control::new(), &|step| if step == at_step { tauri::async_runtime::block_on(service.edit(id, PageEdit::Delete { pages: vec![1] }, 0)).unwrap(); });
        assert!(result.unwrap_err().contains("Document changed"), "{name}");
    }
}

// C1-3 and C1-4: limits, time and cancel.

#[test]
fn a_worker_that_never_answers_ends_the_wait() {
    let started = Instant::now();
    assert_eq!(wait(std::future::pending::<Result<(), String>>(), &Control::new(), Some(started + Duration::from_millis(50))), Ok(None));
    assert!(started.elapsed() >= Duration::from_millis(50));
}

const ASKED: [CombineSource; 2] = [CombineSource { id: 1, revision: 3 }, CombineSource { id: 2, revision: 4 }];
fn same(_: CombineSource) -> Result<Source, String> { Ok(Source { pages: 1, unsaved: false }) }

#[test]
fn the_last_check_waits_for_a_busy_worker() {
    let (service, mut worker) = PdfService::without_worker(2);
    // One place in the queue is taken, so there is no place for both questions until the worker goes on.
    service.end_comparison(9);
    let started = Instant::now();
    std::thread::scope(|scope| {
        let check = scope.spawn(|| unchanged(&service, ASKED, &Control::new()));
        std::thread::sleep(Duration::from_secs(6));
        assert!(!check.is_finished());
        // Neither was queued alone: after the first request come both, once.
        assert_eq!([(); 3].map(|()| worker.answer(same).map(|source| source.id)), [None, Some(1), Some(2)]);
        assert_eq!(check.join().unwrap(), Ok(()));
    });
    assert!(started.elapsed() >= Duration::from_secs(6));
}

#[test]
fn the_last_check_is_as_strict_as_before_and_ends_when_cancelled_or_when_the_worker_stops() {
    // A change of either file, answered after a wait.
    for (changed, name) in [(1, "Old"), (2, "New")] {
        let (service, mut worker) = PdfService::without_worker(8);
        std::thread::scope(|scope| {
            let check = scope.spawn(|| unchanged(&service, ASKED, &Control::new()));
            std::thread::sleep(Duration::from_millis(200));
            for source in ASKED {
                let answered = worker.answer(|asked| if asked.id == changed { Err("Document changed. Compare again.".into()) } else { same(asked) }).unwrap();
                assert_eq!((answered.id, answered.revision), (source.id, source.revision));
            }
            assert_eq!(check.join().unwrap(), Err(format!("{name} file: Document changed. Compare again.")));
        });
    }
    // Cancelled while the questions wait, and while the queue is full.
    for places in [8, 0] {
        let ((service, _worker), control) = (PdfService::without_worker(places), Control::new());
        std::thread::scope(|scope| {
            let check = scope.spawn(|| unchanged(&service, ASKED, &control));
            std::thread::sleep(Duration::from_millis(200));
            assert!(!check.is_finished());
            control.cancel();
            assert_eq!(check.join().unwrap(), Err(CANCELLED.to_owned()));
        });
    }
    // The worker stops while the questions wait, and before they are asked.
    let (service, worker) = PdfService::without_worker(8);
    std::thread::scope(|scope| {
        let check = scope.spawn(|| unchanged(&service, ASKED, &Control::new()));
        std::thread::sleep(Duration::from_millis(200));
        drop(worker);
        assert_eq!(check.join().unwrap(), Err(STOPPED.to_owned()));
    });
    assert_eq!(unchanged(&service, ASKED, &Control::new()), Err(STOPPED.to_owned()));
}

/// Long saves and opens that begin just before the last check, with the app's own limits.
#[test]
#[ignore = "keeps the shared PDF worker busy for more than 5 seconds: run it alone"]
fn long_saves_and_opens_during_the_last_check_do_not_lose_the_result() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let old = open_bytes(&service, folder.path(), "old.pdf", &text_pdf(&["Start one end."]));
    let new = open_bytes(&service, folder.path(), "new.pdf", &text_pdf(&["Start two end."]));
    let long = long_fixture(&service);
    let compared = std::cell::Cell::new(Instant::now());
    let result = std::thread::scope(|scope| {
        let result = run_steps(&service, at(&old), at(&new), Limits::default(), &Control::new(), &|step| if step == Step::Compared {
            for number in 0..12 {
                let (service, long, path) = (&service, &long, folder.path().join(format!("copy-{number}.pdf")));
                scope.spawn(move || { tauri::async_runtime::block_on(service.save_at(long.id, long.revision, None, path)).unwrap(); let opened = long_fixture(service); tauri::async_runtime::block_on(service.close(opened.id)).unwrap(); });
            }
            std::thread::sleep(Duration::from_millis(300));
            compared.set(Instant::now());
        });
        println!("the last check took {:?}", compared.get().elapsed());
        result
    });
    assert_eq!(texts(&result.unwrap()), [("one", "two")]);
}

/// The tests here wait longer (`patient`); the app must not.
#[test]
fn the_app_keeps_its_own_time_limits() {
    let limits = Limits::default();
    assert_eq!([limits.reading, limits.total].map(|limit| limit.as_secs()), [90, 120]);
}

#[test]
fn a_comparison_that_uses_all_its_time_still_shows_a_result() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let old = open_bytes(&service, folder.path(), "old.pdf", &text_pdf(&["Start one two three four end."]));
    let new = open_bytes(&service, folder.path(), "new.pdf", &text_pdf(&["Start one 2 three 4 end."]));
    // Again with more time only when the worker was too busy for the reading to begin.
    let result = [20, 120, 360].into_iter().find_map(|seconds| {
        let (limits, started, read) = (Limits { total: Duration::from_secs(seconds), ..patient() }, Instant::now(), std::cell::Cell::new(false));
        let result = run_steps(&service, at(&old), at(&new), limits, &Control::new(), &|step| if step == Step::Read { read.set(true); std::thread::sleep(limits.total.saturating_sub(started.elapsed()) + Duration::from_millis(50)); });
        if !read.get() { assert!(result.unwrap_err().contains("engine is busy")); return None; }
        Some(result.unwrap())
    }).expect("the reading never began");
    assert!(result.coarse && result.limit.is_none());
    assert_eq!(texts(&result), [("two three four", "2 three 4")]);
}

#[test]
fn cancel_answers_within_two_seconds_while_reading_and_while_comparing() {
    let service = service();
    let (old, new) = (long_fixture(&service), long_fixture(&service));
    let (result, took) = interrupted(&service, at(&old), at(&new), Control::cancel);
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert!(took < Duration::from_secs(2), "{took:?}");

    // 200 separate parts, each expensive: many seconds of work, so every cancel comes in the middle of it.
    let parts = |seed: u64| { let mut state = seed; (0..1_000_000).map(|at| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; if at % 5_000 == 0 { format!("w{at} ") } else if state % 2 == 0 { "a ".into() } else { "b ".into() } }).collect::<String>() };
    let (old, new) = (parts(3), parts(5));
    for delay in [0, 100, 400, 800, 1_500] {
        // Splitting these texts is the work of this test, not of a comparison, so it is done before the time starts.
        let (control, mut keys) = (Control::new(), Keys::default());
        let [old, new] = [&old, &new].map(|text| read_texts(&[text.as_str()], &mut keys));
        std::thread::scope(|scope| {
            let cancel = scope.spawn(|| { std::thread::sleep(Duration::from_millis(delay)); let cancelled = Instant::now(); control.cancel(); cancelled });
            let result = compare(old, new, &keys, &control, Instant::now() + Duration::from_secs(600));
            let ended = Instant::now();
            assert_eq!(result.map(|_| ()).unwrap_err(), CANCELLED, "{delay} ms");
            let took = ended.duration_since(cancel.join().unwrap());
            assert!(took < Duration::from_secs(2), "{delay} ms: {took:?}");
        });
    }
}

#[test]
fn a_million_words_end_in_time_in_every_shape() {
    let list = |word: &dyn Fn(usize) -> String| (0..1_000_000).map(word).collect::<Vec<_>>().join(" ");
    let (counted, others, repeated) = (list(&|n| format!("w{n}")), list(&|n| format!("x{n}")), list(&|_| "same".into()));
    for (name, old, new, changes) in [("equal", &counted, &counted, 0), ("different", &counted, &others, 1), ("one word", &repeated, &repeated, 0)] {
        let started = Instant::now();
        let result = compare_texts(&[old], &[new], &Control::new(), started + Duration::from_secs(120)).unwrap();
        assert_eq!((result.change_count, result.coarse), (changes, false), "{name}");
        assert!(started.elapsed() < Duration::from_secs(60), "{name}: {:?}", started.elapsed());
    }
    // No time left: the changes are larger, never missing.
    let hurried = compare_texts(&["a b c d"], &["a x c y"], &Control::new(), Instant::now()).unwrap();
    assert!(hurried.coarse && hurried.change_count == 1);
}

#[test]
fn at_a_limit_the_pages_that_were_left_out_are_named() {
    let (service, folder) = (service(), tempfile::tempdir().unwrap());
    let old = open_bytes(&service, folder.path(), "old.pdf", &text_pdf(&["One two.", "Three four.", "Five six."]));
    let new = open_bytes(&service, folder.path(), "new.pdf", &text_pdf(&["One two.", "Three four.", "Five seven.", "Eight."]));
    let limits = patient();
    for (limits, reason) in [(Limits { pages: 2, ..limits }, LimitReached::Pages), (Limits { words: 5, ..limits }, LimitReached::Text), (Limits { characters: 25, ..limits }, LimitReached::Text)] {
        let result = go_with(&service, &old, &new, limits).unwrap();
        assert_eq!((result.limit, result.changes.len()), (Some(reason), 0));
        assert_eq!((&result.old.compared, &result.old.over_limit, &result.new.compared, &result.new.over_limit), (&vec![0, 1], &vec![2], &vec![0, 1], &vec![2, 3]));
    }
    let late = go_with(&service, &old, &new, Limits { reading: Duration::ZERO, ..limits }).unwrap();
    assert_eq!((late.limit, late.has_text, late.old.over_limit.len(), late.new.over_limit.len()), (Some(LimitReached::Time), false, 3, 4));
    // Only one file is over the limit: what follows in the other may be on the pages that were left out.
    let short = open_bytes(&service, folder.path(), "short.pdf", &text_pdf(&["One two.", "Three four. Nine."]));
    let result = go_with(&service, &short, &old, Limits { pages: 2, ..limits }).unwrap();
    assert_eq!((texts(&result), result.changes[0].uncertain), (vec![("Nine.", "")], true));
}

#[test]
fn one_comparison_at_a_time() {
    let jobs = Comparisons::default();
    let active = jobs.begin().unwrap();
    assert!(jobs.begin().is_err());
    jobs.lock().as_ref().unwrap().cancel();
    assert!(active.control.cancelled());
    drop(active);
    assert!(!jobs.begin().unwrap().control.cancelled());
}
