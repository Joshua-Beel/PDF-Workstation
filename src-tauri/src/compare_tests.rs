//! Tests for the text comparison, by SM7 condition (C1-1 to C1-8).

use super::*;
use crate::editor::PageEdit;
use crate::redaction_job::tests::{open_bytes, pdf, service};
use crate::service::DocumentInfo;

fn go(service: &PdfService, old: &DocumentInfo, new: &DocumentInfo) -> Result<Comparison, String> { go_with(service, old, new, Limits::default()) }
fn go_with(service: &PdfService, old: &DocumentInfo, new: &DocumentInfo, limits: Limits) -> Result<Comparison, String> { run(service, at(old), at(new), limits, &Control::new()) }
fn at(document: &DocumentInfo) -> CombineSource { CombineSource { id: document.id, revision: document.revision } }

/// One page for each text, one line of the page for each line of the text. `\ddd` in a line is a WinAnsi character.
fn text_pdf(pages: &[&str]) -> Vec<u8> {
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
fn compare_texts(old: &[&str], new: &[&str], control: &Control, until: Instant) -> Result<Comparison, String> {
    let mut keys = Keys::default();
    let [old, new] = [old, new].map(|pages| {
        let mut stream = Stream::new(Source { pages: pages.len(), unsaved: false });
        for page in pages { assert!(stream.add(PageRead::Text((*page).to_owned()), &mut keys, &Limits::default())); }
        stream
    });
    compare(old, new, &keys, control, until)
}

// C1-7: what counts and what does not.

#[test]
fn spacing_ligatures_soft_hyphens_and_line_ends_do_not_count() {
    for (old, new) in [
        ("one two three", "one   two\r\n\tthree "), ("one two", "one\u{a0}two"),
        ("office fluff first", "o\u{fb03}ce \u{fb02}u\u{fb00} \u{fb01}rst"), ("example", "ex\u{ad}am\u{ad}ple"),
        ("an example here", "an exam-\r\nple here"), ("an example here", "an exam\u{ad}\nple here"), ("an example here", "an exam\u{2}\r\nple here"), ("an example here", "an exam\u{2}ple here"), ("a well-known case", "a well\u{2}known case"), ("form W-9", "form W\u{2}9"),
        ("a well-known case", "a well-\r\nknown case"), ("Smith-Jones", "Smith-\nJones"),
    ] {
        assert!(between(old, new).is_empty(), "{old:?} {new:?}: {:?}", between(old, new));
        assert!(between(new, old).is_empty(), "{new:?} {old:?}");
    }
}

#[test]
fn numbers_signs_punctuation_and_case_always_count() {
    for (old, new) in [
        ("1 000", "1000"), ("1000", "1001"), ("1,000", "1.000"), ("1000.", "1000"), ("-5", "5"), ("5", "+5"), ("$5", "\u{20ac}5"), ("5%", "5"), ("Shall", "shall"), ("end;", "end."),
        ("some thing", "something"), ("10-\n20", "1020"), ("10\u{ad}20", "1020"), ("10\u{ad}\n20", "1020"), ("W-\n9", "W9"), ("W\u{2}9", "W9"), ("1\u{2}9", "19"), ("\u{ad}5", "5"), ("x -\ny", "x y"), ("re-sign", "resign"),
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
fn mapped(unicode: &str) -> Vec<u8> {
    let map = format!("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /X def /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 3 beginbfchar <41> <0041> <42> <{unicode}> <43> <0043> endbfchar endcmap end end");
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /ToUnicode 7 0 R >>".to_owned();
    pdf("", &[("/MediaBox [0 0 600 800] /Resources << /Font << /F1 6 0 R >> >>".into(), "BT /F1 10 Tf 20 700 Td (A B C) Tj ET".into())], &[font, format!("<< /Length {} >>\nstream\n{map}\nendstream", map.len())])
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
    let mut stream = Stream::new(Source { pages: 5, unsaved: false });
    let mut keys = Keys::default();
    for (at, text) in ["fine", "bad\u{1}", "bad\u{fffd}", "bad\u{f0b7}", "bad\u{ffff}"].iter().enumerate() { assert!(stream.add(PageRead::Text((*text).to_owned()), &mut keys, &Limits::default())); assert_eq!(stream.side.unreliable.len(), at); }
    let mut stream = Stream::new(Source { pages: 2, unsaved: false });
    assert!(stream.add(PageRead::Unreadable, &mut keys, &Limits::default()) && !stream.add(PageRead::TooLong, &mut keys, &Limits::default()));
    assert_eq!((stream.side.unreadable, stream.side.over_limit), (vec![0], vec![1]));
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
        assert_eq!(run(&service, at(old), at(new), Limits::default(), &control).unwrap_err(), format!("{name} file: This PDF does not allow text and graphics extraction."));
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
        let job = scope.spawn(|| run(service, old, new, Limits::default(), &control));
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

// C1-3 and C1-4: limits, time and cancel.

#[test]
fn cancel_answers_within_two_seconds_while_reading_and_while_comparing() {
    let service = service();
    let (old, new) = (long_fixture(&service), long_fixture(&service));
    let (result, took) = interrupted(&service, at(&old), at(&new), Control::cancel);
    assert_eq!(result.unwrap_err(), CANCELLED);
    assert!(took < Duration::from_secs(2), "{took:?}");

    let noise = |seed: u64| { let mut state = seed; (0..1_000_000).map(|at| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; if at % 20 == 19 { "\n" } else if state % 2 == 0 { "a " } else { "b " } }).collect::<String>() };
    let (old, new) = (noise(3), noise(5));
    // Cancelled while the comparison runs, at several moments. One that had already ended keeps its result.
    let mut stopped = 0;
    for delay in [0, 100, 400, 800, 1_500] {
        let control = Control::new();
        std::thread::scope(|scope| {
            let job = scope.spawn(|| compare_texts(&[&old], &[&new], &control, Instant::now() + Duration::from_secs(600)));
            std::thread::sleep(Duration::from_millis(delay));
            control.cancel();
            let cancelled = Instant::now();
            match job.join().unwrap() { Err(error) => { assert_eq!(error, CANCELLED); stopped += 1; } Ok(_) => assert!(delay > 100, "{delay} ms") }
            assert!(cancelled.elapsed() < Duration::from_secs(2), "{delay} ms: {:?}", cancelled.elapsed());
        });
    }
    assert!(stopped >= 2);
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
    let limits = Limits::default();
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
