//! Tests for the text layer of a redacted copy, by SM7 condition (R2-1 to R2-8). Most use a made-up engine and run
//! everywhere. The release gate (R2-3) and the partly covered words (R2-6) use the real engine: set
//! PDF_WORKSTATION_OCR_ENGINE_DIR to a folder with `bin/tesseract.exe` and `tessdata`, or PDF_WORKSTATION_OCR_SETUP_ROOT
//! to a `scripts/setup-ocr.ps1` output root, and run
//! `cargo test --bins redaction_text -- --ignored --test-threads=1`. The many covers in `covers` take the longest.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::*;
use crate::raster_redaction::{render_blacked, RasterRedactionRect};
use crate::redaction_job::tests::{assert_empty, deflated, expectation, hidden_on_every_page, open_bytes, page_images, pdf, put_together, rect, service, stream_body, take_apart, white_page, NO_FAULT};
use crate::redaction_job::{review, run_job, Control, FinishedRedaction, JobRequest, MarkRef, Outcome, PageMarks, Review, Reviewed, Stage, TextRequest, ROOT_NAME};
use crate::redaction_verify::{verify_file, ExpectedPage, ExpectedWord};
use crate::searchable_pdf_stream::ImageOnlyWriter;
use crate::service::{DocumentInfo, PdfService};

// Made-up engines.

/// The engine's table for words given as left, top, width, height and text, each on a line of its own.
fn table(width: u32, height: u32, words: &[(u32, u32, u32, u32, &str)]) -> String {
    let mut rows = vec!["level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext".to_owned(), format!("1\t1\t0\t0\t0\t0\t0\t0\t{width}\t{height}\t-1\t")];
    for (index, (left, top, w, h, text)) in words.iter().enumerate() {
        let block = index + 1;
        rows.push(format!("2\t1\t{block}\t0\t0\t0\t{left}\t{top}\t{w}\t{h}\t-1\t"));
        rows.push(format!("3\t1\t{block}\t1\t0\t0\t{left}\t{top}\t{w}\t{h}\t-1\t"));
        rows.push(format!("4\t1\t{block}\t1\t1\t0\t{left}\t{top}\t{w}\t{h}\t-1\t"));
        rows.push(format!("5\t1\t{block}\t1\t1\t1\t{left}\t{top}\t{w}\t{h}\t90\t{text}"));
    }
    rows.join("\n") + "\n"
}

fn picture_size(picture: &[u8]) -> (u32, u32) {
    let line = std::str::from_utf8(picture.split(|byte| *byte == b'\n').nth(1).unwrap()).unwrap();
    let (width, height) = line.split_once(' ').unwrap();
    (width.parse().unwrap(), height.parse().unwrap())
}

/// Keeps every picture it is given, and answers with whatever `answer` says for it.
struct Fake<F> { seen: Arc<Mutex<Vec<Vec<u8>>>>, answer: F }

impl<F: Fn(u32, u32, &[u8]) -> Result<String, TextStop>> Recognizer for Fake<F> {
    fn table(&self, picture: &[u8], _: Option<f64>) -> Result<(String, Skew), TextStop> {
        self.seen.lock().unwrap().push(picture.to_vec());
        let (width, height) = picture_size(picture);
        (self.answer)(width, height, picture).map(|table| (table, Skew::NONE))
    }
}

fn fake<F: Fn(u32, u32, &[u8]) -> Result<String, TextStop> + Send + 'static>(answer: F) -> Box<dyn Recognizer + Send> { Box::new(Fake { seen: Arc::default(), answer }) }

/// Reads the same words on every page.
fn reads(words: &'static [(u32, u32, u32, u32, &'static str)]) -> Box<dyn Recognizer + Send> { fake(move |width, height, _| Ok(table(width, height, words))) }

struct Job { service: PdfService, folder: tempfile::TempDir }

impl Job {
    fn new() -> Self { Self { service: service(), folder: tempfile::tempdir().unwrap() } }
    fn root(&self) -> PathBuf { self.folder.path().join("app").join(ROOT_NAME) }
    fn open(&self, name: &str, bytes: &[u8]) -> DocumentInfo { open_bytes(&self.service, self.folder.path(), name, bytes) }
    fn try_run(&self, document: &DocumentInfo, marks: &[PageMarks], name: &str, recognizer: Box<dyn Recognizer + Send>, image_only: Vec<u32>, reviewed: Reviewed, at: &dyn Fn(Stage) -> Result<(), String>) -> Result<Outcome, String> {
        let request = JobRequest { id: document.id, revision: document.revision, marks: marks.to_vec(), destination: self.folder.path().join(name), text: Some(TextRequest { recognizer, image_only }), reviewed };
        let result = run_job(&self.service, &self.root(), request, &Arc::new(Control::new()), at);
        assert_empty(&self.root());
        assert_eq!(self.folder.path().join(name).exists(), matches!(result, Ok(Outcome::Saved { .. })));
        result
    }
    /// A searchable copy: its bytes, PDFium's text of every page, and how many words were left out.
    fn copy(&self, document: &DocumentInfo, marks: &[PageMarks], name: &str, recognizer: Box<dyn Recognizer + Send>) -> (Vec<u8>, Vec<String>, u32) {
        match self.try_run(document, marks, name, recognizer, Vec::new(), Reviewed::Unchecked, NO_FAULT).unwrap() {
            Outcome::Saved { saved, left_out, .. } => {
                let text = (0..saved.document.pages.len()).map(|page| tauri::async_runtime::block_on(self.service.text(saved.document.id, page as u16, 0)).unwrap()).collect();
                tauri::async_runtime::block_on(self.service.close(saved.document.id)).unwrap();
                (std::fs::read(self.folder.path().join(name)).unwrap(), text, left_out)
            }
            Outcome::TextFailed { reason } => panic!("{name}: {reason}"),
        }
    }
    fn review(&self, document: &DocumentInfo, marks: &[PageMarks]) -> Review { review(&self.service, document.id, document.revision, marks.to_vec(), true, &Control::new()).unwrap() }
}

fn on(page: u32, rectangles: &[RasterRedactionRect]) -> PageMarks { PageMarks { page, rectangles: rectangles.to_vec() } }

/// A 200 x 200 pt page with one line of text, and another above it that shows how the page lies.
fn line_of(text: &str) -> (String, String) { ("/MediaBox [0 0 200 200]".into(), format!("BT /F1 12 Tf 20 100 Td ({text}) Tj 0 22 Td (either of them) Tj 0 33 Td (or the last one) Tj ET")) }

// R2-1: one buffer.

#[test]
fn the_engine_reads_exactly_the_pixels_the_copy_stores() {
    let job = Job::new();
    let document = job.open("source.pdf", &pdf("", &[line_of("first SECRET page"), line_of("second page"), line_of("third page")], &[]));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let engine = Box::new(Fake { seen: seen.clone(), answer: |width: u32, height: u32, _: &[u8]| Ok(table(width, height, &[(10, 10, 40, 12, "word")])) });
    let mark = rect(18.0, 86.0, 90.0, 20.0);
    let (bytes, text, _) = job.copy(&document, &[on(0, &[mark]), on(2, &[mark])], "copy.pdf", engine);
    let (seen, stored) = (seen.lock().unwrap(), page_images(&bytes));
    assert_eq!((seen.len(), stored.len()), (3, 3), "each page is read once");
    for (page, (picture, (width, height, rgb))) in seen.iter().zip(&stored).enumerate() {
        assert!(*picture == [format!("P6\n{width} {height}\n255\n").as_bytes(), rgb].concat(), "page {}: the engine saw other pixels", page + 1);
        let marked = |x: u32, y: u32| rgb[((y * width + x) * 3) as usize..][..3] == [0; 3];
        if page != 1 { for y in 180..220 { for x in 38..225 { assert!(marked(x, y), "page {} pixel {x},{y}", page + 1); } } }
    }
    assert!(text.iter().all(|text| text.trim() == "word"), "{text:?}");
}

#[test]
fn nothing_but_recognised_text_can_be_written() {
    // Checked by the compiler: the writer takes KeptText, only `page_text` makes one, and that takes a blacked page and
    // an engine. This file names no document.
    let _: fn(&BlackedPage, &dyn Recognizer) -> Result<KeptText, TextStop> = page_text;
    let _: fn(&mut ImageOnlyWriter, u32, &BlackedPage, Option<&KeptText>) -> Result<(), crate::searchable_pdf_stream::StreamError> = ImageOnlyWriter::append_with_text;
    let code = include_str!("redaction_text.rs").lines().filter(|line| !line.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    for foreign in ["PdfService", "EngineDocument", "visible_text", "text_geometry", "form_values", "bookmarks", "properties", "comments", "render_blacked", "lopdf", "println"] {
        assert!(!code.contains(foreign), "the text of a redacted copy must not come near {foreign}");
    }
    let job = include_str!("redaction_job.rs");
    for foreign in ["visible_text", "text_geometry", "form_values", "bookmarks", ".text(", "properties", "comments"] { assert!(!job.contains(foreign), "the redaction job must not use {foreign}"); }
}

// R2-2 and R2-3: whatever is under a mark changes nothing in the copy.

/// One place a secret can sit: the document, the marks that cover it, and whether the page shows it.
struct Vector { name: &'static str, bytes: Vec<u8>, marks: Vec<PageMarks>, shows: bool }

const SECRETS: [&str; 2] = ["MARGARET", "Wojciech"];

/// Every vector holding `secret`, with clear text around it. The secret's area is 60..150 x 88..112 pt from the top.
fn vectors(secret: &str) -> Vec<Vector> {
    let hex = |text: &str| text.bytes().map(|byte| format!("{byte:02X}")).collect::<String>();
    let page = |entries: &str, content: &str| (format!("/MediaBox [0 0 300 200] {entries}"), format!("BT /F1 14 Tf 20 160 Td (Agreement between the parties) Tj ET BT /F1 14 Tf 20 124 Td (for the sale of all the land) Tj ET BT /F1 14 Tf 20 40 Td (Signed in Denver, Colorado) Tj ET {content}"));
    let covered = || vec![on(0, &[rect(60.0, 88.0, 90.0, 24.0)])];
    let shown = format!("BT /F1 14 Tf 66 96 Td ({secret}) Tj ET");
    let fonts = |extra: &str| format!("/Resources << /Font << /F1 3 0 R {extra} >> >>");
    let cmap = format!("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /X def /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange {} beginbfchar\n{}endbfchar endcmap end end", secret.len(), secret.chars().enumerate().map(|(at, character)| format!("<{:02X}> <{:04X}>\n", 0x61 + at, character as u32)).collect::<String>());
    let form = |content: String| format!("<< /Type /XObject /Subtype /Form /BBox [0 0 90 24] /Resources << /Font << /F1 3 0 R >> >> /Length {} >>\nstream\n{content}\nendstream", content.len());
    // An inline 8 x 8 picture whose pixels are the secret's bytes.
    let picture = format!("q 60 0 0 20 70 90 cm BI /W 8 /H 8 /BPC 8 /CS /G /F /AHx ID {}> EI Q", hex(&secret.chars().cycle().take(64).collect::<String>()));
    let xmp = format!("<x><title>{secret}</title></x>");
    let one = |name, entries: &str, content: &str, catalog: &str, extras: &[String], shows| Vector { name, bytes: pdf(catalog, &[page(entries, content)], extras), marks: covered(), shows };
    vec![
        one("text", "", &shown, "", &[], true),
        one("invisible text", "", &format!("BT 3 Tr /F1 14 Tf 66 96 Td ({secret}) Tj ET"), "", &[], false),
        one("ActualText", "", &format!("/Span << /ActualText ({secret}) >> BDC BT /F1 14 Tf 66 96 Td (abcdefgh) Tj ET EMC"), "", &[], false),
        one("ToUnicode", &fonts("/F2 6 0 R"), "BT /F2 14 Tf 66 96 Td (abcdefgh) Tj ET", "", &["<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /ToUnicode 7 0 R >>".into(), format!("<< /Length {} >>\nstream\n{cmap}\nendstream", cmap.len())], false),
        one("form field", "/Annots [6 0 R]", "", "/AcroForm << /Fields [6 0 R] /DA (/F1 14 Tf 0 g) /DR << /Font << /F1 3 0 R >> >> >>", &[format!("<< /Type /Annot /Subtype /Widget /FT /Tx /T (name) /V ({secret}) /DA (/F1 14 Tf 0 g) /F 4 /Rect [60 88 150 112] /P 4 0 R /AP << /N 7 0 R >> >>"), form(format!("/Tx BMC BT /F1 14 Tf 0 g 6 8 Td ({secret}) Tj ET EMC"))], true),
        one("comment", "/Annots [6 0 R 8 0 R]", "", "", &[format!("<< /Type /Annot /Subtype /FreeText /Contents ({secret}) /DA (/F1 14 Tf 0 g) /F 4 /Rect [60 88 150 112] /P 4 0 R /AP << /N 7 0 R >> >>"), form(format!("BT /F1 14 Tf 0 g 6 8 Td ({secret}) Tj ET")), format!("<< /Type /Annot /Subtype /Square /Contents ({secret}) /T ({secret}) /F 2 /Rect [60 88 150 112] /P 4 0 R >>")], true),
        one("picture", "", &picture, "", &[], true),
        one("bookmark and properties", "", "", "/Outlines 6 0 R /Metadata 8 0 R", &["<< /Type /Outlines /First 7 0 R /Last 7 0 R /Count 1 >>".into(), format!("<< /Title ({secret}) /Parent 6 0 R /Dest [4 0 R /Fit] >>"), format!("<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp}\nendstream", xmp.len())], false),
        Vector { name: "header on every page", bytes: pdf("", &[page("", &format!("BT /F1 14 Tf 66 184 Td ({secret}) Tj ET")), page("", &format!("BT /F1 14 Tf 66 184 Td ({secret}) Tj ET"))], &[]), marks: vec![on(0, &[rect(60.0, 0.0, 90.0, 20.5)]), on(1, &[rect(60.0, 0.0, 90.0, 20.5)])], shows: true },
        Vector { name: "content only a printer shows", bytes: hidden_on_every_page(secret), marks: vec![on(0, &[rect(150.0, 2.0, 40.0, 5.0), rect(15.0, 12.0, 120.0, 25.0)]), on(1, &[rect(15.0, 12.0, 120.0, 25.0)]), on(2, &[rect(15.0, 12.0, 120.0, 25.0)])], shows: false },
    ]
}

/// The copies of both secrets are the same bytes; without the marks they are not, wherever the page shows the secret.
fn the_secret_changes_nothing(engine: &dyn Fn() -> Box<dyn Recognizer + Send>, reads_clear_text: bool) {
    let job = Job::new();
    let [first, second] = SECRETS.map(vectors);
    for (a, b) in first.into_iter().zip(second) {
        let name = a.name;
        assert_ne!(a.bytes, b.bytes, "{name}: fixture");
        let copies = [&a, &b].map(|vector| {
            let document = job.open("source.pdf", &vector.bytes);
            let covered = job.copy(&document, &vector.marks, "covered.pdf", engine());
            // The same job with a mark that covers nothing.
            let bare = vector.shows.then(|| job.copy(&document, &[on(0, &[rect(0.0, 25.0, 1.0, 1.0)])], "bare.pdf", engine()));
            tauri::async_runtime::block_on(job.service.close(document.id)).unwrap();
            for file in ["source.pdf", "covered.pdf", "bare.pdf"] { let _ = std::fs::remove_file(job.folder.path().join(file)); }
            (covered, bare)
        });
        let [(covered_a, bare_a), (covered_b, bare_b)] = copies;
        assert!(covered_a == covered_b, "{name}: the copy depends on what is under the mark");
        for secret in SECRETS {
            let text = covered_a.1.join(" ").to_lowercase();
            for piece in secret.to_lowercase().as_bytes().windows(4) { assert!(!text.contains(std::str::from_utf8(piece).unwrap()), "{name}: {text}"); }
            assert!(!covered_a.0.windows(secret.len()).any(|window| window == secret.as_bytes()), "{name}");
        }
        if let (Some(bare_a), Some(bare_b)) = (bare_a, bare_b) {
            assert!(bare_a.0 != bare_b.0, "{name}: without blacking the two copies must differ, or this proves nothing");
            if reads_clear_text && name != "picture" { assert!(bare_a.1.join(" ").contains(SECRETS[0]), "{name}: the engine can read the uncovered word: {:?}", bare_a.1); }
        }
        if reads_clear_text && name != "content only a printer shows" { for word in ["Agreement", "parties", "Denver"] { assert!(covered_a.1[0].contains(word), "{name}: {:?} lacks {word}", covered_a.1); } }
    }
}

#[test]
fn what_is_under_a_mark_changes_nothing_with_an_engine_that_answers_with_every_pixel() {
    // One changed pixel anywhere changes the word this engine reads.
    the_secret_changes_nothing(&|| fake(|width, height, picture| {
        let word = crate::searchable_pdf_stream::hex(&crate::searchable_pdf_stream::sha256(picture)[..8]);
        Ok(table(width, height, &[(5, height - 30, 200, 20, &word)]))
    }), false);
}

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn release_gate_what_is_under_a_mark_changes_nothing_with_the_real_engine() {
    let _serial = crate::ocr_process::test_lock();
    the_secret_changes_nothing(&real_engine, true);
}

fn real_engine() -> Box<dyn Recognizer + Send> {
    let setup = crate::ocr_test_support::local_setup().map(|setup| (setup.engine_directory(), setup.engine.clone()));
    let (folder, identity) = setup.unwrap_or_else(|| {
        let folder = PathBuf::from(std::env::var_os("PDF_WORKSTATION_OCR_ENGINE_DIR").expect("set PDF_WORKSTATION_OCR_ENGINE_DIR or PDF_WORKSTATION_OCR_SETUP_ROOT: this test must not pass without the engine"));
        let engine = std::fs::read(folder.join("bin/tesseract.exe")).unwrap();
        (folder, crate::ocr_process::OcrExecutableIdentity { bytes: engine.len() as u64, sha256: crate::searchable_pdf_stream::sha256(&engine) })
    });
    Box::new(Engine::begin(OcrProcessRunner::new(folder.join("bin/tesseract.exe"), folder.join("tessdata"), identity).unwrap(), &OcrCancellation::default()).unwrap())
}

// R2-4: the drop rule.

fn blacked(width: u32, height: u32, marks: Vec<RasterRedactionRect>, ink: &[[usize; 4]]) -> BlackedPage {
    let mut rgb = vec![255; (width * height * 3) as usize];
    for &[left, top, right, bottom] in ink { for y in top..bottom { rgb[(y * width as usize + left) * 3..(y * width as usize + right) * 3].fill(0); } }
    render_blacked(&white_page(width, height, marks), || Ok(rgb)).unwrap()
}

fn kept(page: &BlackedPage, words: &'static [(u32, u32, u32, u32, &'static str)]) -> (Vec<String>, u32) {
    let text = page_text(page, reads(words).as_ref()).unwrap();
    (text.words().iter().map(|word| word.text.clone()).collect(), text.left_out())
}

#[test]
fn a_word_near_a_mark_is_dropped_on_every_side() {
    // The mark is 100..160 x 100..112. Words are 12 high, so the margin above and below is 3 pixels. Beside the mark no
    // distance is enough.
    let page = || blacked(300, 300, vec![rect(100.0, 100.0, 60.0, 12.0)], &[]);
    assert_eq!(kept(&page(), &[(60, 100, 36, 12, "left"), (164, 100, 36, 12, "right"), (110, 84, 30, 12, "above"), (110, 116, 30, 12, "below")]), (vec!["above".into(), "below".into()], 2), "4 pixels away");
    assert_eq!(kept(&page(), &[(61, 100, 36, 12, "left"), (163, 100, 36, 12, "right"), (110, 85, 30, 12, "above"), (110, 115, 30, 12, "below")]), (Vec::new(), 4), "3 pixels away");
    assert_eq!(kept(&page(), &[(90, 90, 100, 40, "around"), (110, 102, 20, 8, "inside")]), (Vec::new(), 2));
    // A small piece under a tall mark: its own height says nothing about the letters it came from.
    let large = blacked(300, 300, vec![rect(100.0, 100.0, 60.0, 40.0)], &[]);
    assert_eq!(kept(&large, &[(120, 144, 5, 5, "."), (120, 145, 5, 5, ",")]), (vec![",".into()], 1));
}

#[test]
fn large_text_above_or_below_a_mark_keeps_a_larger_distance() {
    // 60 pixels high, so the margin is 6 pixels up and down, not 3.
    let page = || blacked(400, 400, vec![rect(100.0, 150.0, 200.0, 60.0)], &[]);
    assert_eq!(kept(&page(), &[(120, 85, 100, 60, "above"), (120, 215, 100, 60, "below")]), (Vec::new(), 2), "5 pixels away");
    assert_eq!(kept(&page(), &[(120, 83, 100, 60, "above"), (120, 217, 100, 60, "below")]), (vec!["above".into(), "below".into()], 0), "7 pixels away");
}

#[test]
fn the_box_that_is_written_counts_as_well_as_the_box_that_was_read() {
    // A dash clear of the mark by itself, on a line whose band reaches down to it.
    let answer = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n1\t1\t0\t0\t0\t0\t0\t0\t300\t300\t-1\t\n2\t1\t1\t0\t0\t0\t50\t60\t200\t37\t-1\t\n3\t1\t1\t1\t0\t0\t50\t60\t200\t37\t-1\t\n4\t1\t1\t1\t1\t0\t50\t60\t200\t37\t-1\t\n5\t1\t1\t1\t1\t1\t110\t70\t20\t4\t90\t-\n5\t1\t1\t1\t1\t2\t240\t62\t10\t30\t90\tx\n";
    let page = blacked(300, 300, vec![rect(100.0, 100.0, 60.0, 12.0)], &[]);
    let text = page_text(&page, fake(move |_, _, _| Ok(answer.into())).as_ref()).unwrap();
    assert_eq!((text.words().iter().map(|word| word.text.as_str()).collect::<Vec<_>>(), text.left_out()), (vec!["x"], 1));
}

#[test]
fn a_word_whose_ink_runs_into_a_mark_is_dropped_however_far_away_it_is() {
    let words: &[_] = &[(200, 50, 40, 12, "joined"), (200, 200, 40, 12, "free")];
    // A line from the mark, up and along to the first word; one step of it is diagonal.
    let line = [[160, 104, 180, 106], [180, 57, 182, 104], [182, 55, 215, 57], [205, 203, 215, 209]];
    // A row of letters shows how the page lies.
    let page = |line: [[usize; 4]; 4]| blacked(300, 300, vec![rect(100.0, 100.0, 60.0, 12.0)], &(0..10).map(|at| [20 + at * 15, 145, 30 + at * 15, 157]).chain(line).collect::<Vec<_>>());
    assert_eq!(kept(&page(line), words), (vec!["free".into()], 1));
    let gap = [[162, 104, 180, 106], line[1], line[2], line[3]];
    assert_eq!(kept(&page(gap), words).1, 0, "ink that does not touch the mark");
}

/// The engine's table for words on one line, and that line's top and height.
fn one_line(width: u32, height: u32, top: u32, line_height: u32, words: &[(u32, u32, u32, u32, &str)]) -> String {
    let (left, right) = (words.iter().map(|word| word.0).min().unwrap(), words.iter().map(|word| word.0 + word.2).max().unwrap());
    let mut rows = vec!["level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext".to_owned(), format!("1\t1\t0\t0\t0\t0\t0\t0\t{width}\t{height}\t-1\t")];
    for (level, numbers) in [(2, "1\t0\t0"), (3, "1\t1\t0"), (4, "1\t1\t1")] { rows.push(format!("{level}\t1\t{numbers}\t0\t{left}\t{top}\t{}\t{line_height}\t-1\t", right - left)); }
    for (at, (left, top, width, height, text)) in words.iter().enumerate() { rows.push(format!("5\t1\t1\t1\t1\t{}\t{left}\t{top}\t{width}\t{height}\t90\t{text}", at + 1)); }
    rows.join("\n") + "\n"
}

#[test]
fn every_word_on_a_line_that_a_mark_touches_is_dropped() {
    // The mark is 400..460 x 100..120. The engine has each of these words on a line of its own and says nothing about
    // the mark, as when it covers a whole word: only the height counts.
    let page = |mark: [f32; 4]| blacked(1_200, 300, vec![rect(mark[0], mark[1], mark[2], mark[3])], &[]);
    let mark = [400.0, 100.0, 60.0, 20.0];
    assert_eq!(kept(&page(mark), &[(0, 100, 90, 20, "first"), (300, 104, 40, 12, "short"), (468, 100, 200, 20, "agreement"), (900, 100, 90, 20, "column"), (1_180, 118, 4, 2, "."), (700, 60, 40, 90, "tall")]), (Vec::new(), 6));
    // One row in common is enough, and so is none between them.
    assert_eq!(kept(&page(mark), &[(300, 81, 60, 20, "over"), (500, 119, 60, 20, "under")]), (Vec::new(), 2));
    assert_eq!(kept(&page(mark), &[(300, 80, 60, 20, "over"), (500, 120, 60, 20, "under")]), (Vec::new(), 2));
    assert_eq!(kept(&page(mark), &[(385, 76, 12, 20, "over"), (463, 124, 12, 20, "under")]), (vec!["over".into(), "under".into()], 0), "clear of the line and of the mark");
    // A low mark on tall text, and a tall mark over small text.
    assert_eq!(kept(&page([400.0, 118.0, 60.0, 4.0]), &[(100, 60, 200, 60, "HEADING")]).1, 1);
    assert_eq!(kept(&page([400.0, 40.0, 60.0, 200.0]), &[(100, 50, 20, 6, "a"), (100, 140, 20, 6, "b"), (100, 230, 20, 6, "c"), (100, 260, 20, 6, "d")]), (vec!["d".into()], 3));
}

#[test]
fn text_that_runs_up_the_page_is_dropped_above_and_below_a_mark() {
    // The engine gives such text as lines that are taller than wide. The mark is 100..120 x 400..460.
    let page = blacked(600, 1_200, vec![rect(100.0, 400.0, 20.0, 60.0)], &[]);
    assert_eq!(kept(&page, &[(100, 20, 20, 90, "far"), (104, 350, 12, 40, "above"), (100, 900, 20, 200, "below")]), (Vec::new(), 3));
    // Text in the next column, and level text in the same one, are clear.
    assert_eq!(kept(&page, &[(160, 20, 20, 90, "next"), (60, 900, 200, 20, "level")]), (vec!["next".into(), "level".into()], 0));
}

#[test]
fn a_line_is_dropped_whole_also_when_only_another_word_of_it_reaches_the_mark() {
    // "Q" reaches down to the mark; the other words of the line stop above it. The line's own band is too short here.
    let page = blacked(1_200, 300, vec![rect(400.0, 100.0, 60.0, 20.0)], &[]);
    let words: &[_] = &[(20, 80, 60, 10, "early"), (600, 80, 20, 24, "Q"), (800, 80, 60, 10, "late")];
    let answer = |width, height, _: &[u8]| Ok(one_line(width, height, 80, 10, &[(20, 80, 60, 10, "early"), (600, 80, 20, 24, "Q"), (800, 80, 60, 10, "late")]));
    let text = page_text(&page, fake(answer).as_ref()).unwrap();
    assert_eq!((text.words().len(), text.left_out()), (0, 3));
    // As lines of their own, the two short ones are clear.
    assert_eq!(kept(&page, words), (vec!["early".into(), "late".into()], 1));
}

#[test]
fn the_far_part_of_a_line_that_is_tilted_too_little_to_be_straightened_is_dropped() {
    // Under 1 degree the engine reads the page as it is. 660 pixels on, a line is up to 11.5 pixels higher or lower, and 2 more by rounding.
    let page = blacked(1_200, 300, vec![rect(100.0, 100.0, 60.0, 20.0)], &[]);
    assert_eq!(kept(&page, &[(760, 133, 60, 20, "below"), (760, 67, 60, 20, "above")]), (Vec::new(), 2));
    assert_eq!(kept(&page, &[(760, 134, 60, 20, "below"), (760, 66, 60, 20, "above"), (180, 126, 60, 20, "close")]).1, 0);
    // A thin mark as long as the line can touch it at its far end only.
    let long = blacked(1_200, 300, vec![rect(100.0, 100.0, 600.0, 4.0)], &[]);
    assert_eq!(kept(&long, &[(110, 115, 60, 20, "below")]).1, 1);
    assert_eq!(kept(&long, &[(110, 116, 60, 20, "below")]).1, 0);
}

#[test]
fn the_height_of_a_line_is_followed_to_the_far_end_of_a_mark() {
    // From 100 to 700 across, with a line's piece from 110 to 170: 530 pixels to the far end, 9.25 at 1 degree and 27.8 at 3, and 2 by rounding.
    let mark = [100.0, 100.0, 700.0, 104.0];
    for (drift, reach) in [(1.0, 11.0), (3.0, 29.0)] {
        for (top, bottom) in [(104.0 + reach, 140.0), (60.0, 100.0 - reach)] {
            assert!(level_with([110.0, top, 170.0, bottom], mark, drift), "{drift}: {top} to {bottom}");
            assert!(level_with([630.0, top, 690.0, bottom], mark, drift), "{drift}: {top} to {bottom}, from the other end");
        }
        assert!(!level_with([110.0, 105.0 + reach, 170.0, 140.0], mark, drift) && !level_with([110.0, 60.0, 170.0, 99.0 - reach], mark, drift), "{drift}");
    }
}

#[test]
fn a_line_of_a_straightened_page_is_followed_along_its_tilt() {
    // The engine reads a tilted page straightened: 30 lines of one word near the middle and one far to each side.
    const COLUMNS: [u32; 3] = [30, 470, 930];
    struct Tilted(Skew);
    impl Recognizer for Tilted {
        fn table(&self, picture: &[u8], _: Option<f64>) -> Result<(String, Skew), TextStop> {
            let (width, height) = picture_size(picture);
            let (width, height) = self.0.recognition_size(width, height);
            let texts = (0..30).flat_map(|row| COLUMNS.map(|left| (left, row, format!("w{row}x{left}")))).collect::<Vec<_>>();
            Ok((table(width, height, &texts.iter().map(|(left, row, text)| (*left, 20 + row * 32, 40, 14, text.as_str())).collect::<Vec<_>>()), self.0))
        }
    }
    for degrees in [-5.0, -1.0, 1.0, 5.0] {
        let skew = Skew::for_test(degrees, 1000, 1000);
        let (x, y) = skew.from_page(123.0, 456.0);
        let (x, y) = skew.to_page(x, y);
        assert!((x - 123.0).abs() < 1e-6 && (y - 456.0).abs() < 1e-6);
        for left in [40.0_f32, 460.0, 880.0] {
            let page = blacked(1000, 1000, vec![rect(left, 460.0, 80.0, 40.0)], &[]);
            let text = page_text(&page, &Tilted(skew)).unwrap();
            let kept = text.words().iter().map(|word| word.text.as_str()).collect::<Vec<_>>();
            // A row meets the mark when any point along it, put back on the page, lies in the mark.
            let meets = |row: u32| (0..1100).any(|x| [20.0, 27.0, 34.0].iter().any(|y| { let (x, y) = skew.to_page(f64::from(x), y + f64::from(row) * 32.0); (f64::from(left)..f64::from(left) + 80.0).contains(&x) && (460.0..500.0).contains(&y) }));
            assert!((1..=3).contains(&(0..30).filter(|row| meets(*row)).count()), "fixture");
            for row in 0..30 { for column in COLUMNS { if meets(row) { assert!(!kept.contains(&format!("w{row}x{column}").as_str()), "{degrees}, mark at {left}: row {row} at {column}"); } } }
            assert!(kept.len() >= 90 - 5 * 3, "{degrees}, mark at {left}: only {} kept", kept.len());
        }
    }
}

// R2-5: something past the edge.

#[test]
fn a_mark_is_listed_when_ink_crosses_its_edge_and_not_otherwise() {
    let mark = || vec![rect(100.0, 100.0, 60.0, 12.0)];
    let crosses = |ink: &[[usize; 4]]| blacked(300, 300, mark(), ink).continues().to_vec();
    assert_eq!(crosses(&[]), [false]);
    assert_eq!(crosses(&[[110, 102, 150, 110]]), [false], "all inside");
    assert_eq!(crosses(&[[110, 100, 150, 112]]), [false], "up to the edge");
    assert_eq!(crosses(&[[110, 80, 150, 100], [90, 112, 120, 130]]), [false], "only outside");
    for (name, ink) in [("top", [120, 99, 121, 101]), ("bottom", [120, 111, 121, 113]), ("left", [99, 105, 101, 106]), ("right", [159, 105, 161, 106])] { assert_eq!(crosses(&[ink]), [true], "{name}"); }
    assert_eq!(crosses(&[[120, 98, 121, 100], [121, 100, 122, 104]]), [true], "diagonally");
    assert_eq!(crosses(&[[98, 98, 100, 100], [100, 100, 102, 102]]), [true], "over a corner");
    assert_eq!(crosses(&[[0, 105, 300, 106]]), [true], "a table line");
    // Two marks that touch cover one word together: nothing sticks out of the pair.
    let pair = blacked(300, 300, vec![rect(100.0, 100.0, 30.0, 12.0), rect(130.0, 100.0, 30.0, 12.0)], &[[110, 102, 150, 110]]);
    assert_eq!(pair.continues(), [false, false]);
    // Each mark has its own answer, a white word on black counts, and the page's own edge has no outside.
    let page = render_blacked(&white_page(40, 40, vec![rect(0.0, 0.0, 10.0, 10.0), rect(20.0, 20.0, 10.0, 10.0)]), || Ok((0..1_600).flat_map(|at| if at / 40 == 25 && at % 40 > 24 { [255; 3] } else { [10, 10, 40] }).collect())).unwrap();
    assert_eq!(page.continues(), [false, true]);
    assert_eq!(render_blacked(&white_page(40, 40, vec![rect(0.0, 0.0, 40.0, 40.0)]), || Ok(vec![9; 4_800])).unwrap().continues(), [false]);
}

#[test]
fn a_mark_that_was_not_in_the_review_stops_the_job() {
    let job = Job::new();
    let document = job.open("source.pdf", &pdf("", &[line_of("plain"), line_of("SECRETWORD")], &[]));
    let marks = [on(0, &[rect(150.0, 20.0, 20.0, 20.0)]), on(1, &[rect(150.0, 20.0, 20.0, 20.0), rect(15.0, 85.0, 40.0, 20.0)])];
    let found = job.review(&document, &marks);
    assert_eq!(found, Review { edges: vec![MarkRef { page: 1, mark: 1 }], too_large: Vec::new(), unclear: Vec::new(), text_available: true });
    let attempt = |reviewed: &[MarkRef], name: &str| job.try_run(&document, &marks, name, reads(&[(10, 10, 40, 12, "word")]), Vec::new(), Reviewed::Marks(reviewed.to_vec()), NO_FAULT);
    let error = attempt(&[MarkRef { page: 1, mark: 0 }], "a.pdf").unwrap_err();
    assert!(error.contains("page 2") && error.ends_with("Nothing was saved."), "{error}");
    assert!(matches!(attempt(&found.edges, "b.pdf"), Ok(Outcome::Saved { searchable: true, .. })));
}

// R2-6: a word that is only partly covered.

const SECRET: &str = "HOLLOWAY";
const CLEAR: [&str; 21] = ["This", "agreement", "is", "made", "in", "Denver", "between", "the", "buyer", "and", "seller", "of", "land.", "Payment", "due", "on", "first", "day", "each", "month.", "Witness"];

/// A page with the secret on a line of its own words, 0.48 pt to the pixel; or only the secret. `spacing` is what is
/// added between the secret's letters, in points.
fn covered_word_page(degrees: f64, spacing: u32, only: bool) -> Vec<u8> {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let place = |x: f64, y: f64, text: &str| format!("BT /F1 14 Tf {cos:.6} {sin:.6} {:.6} {cos:.6} {:.3} {:.3} Tm ({text}) Tj ET ", -sin, 60.0 + x * cos - y * sin, 60.0 + x * sin + y * cos);
    let secret = format!("{spacing} Tc {}0 Tc ", place(120.0, 170.0, SECRET));
    let rest = [(0.0, 290.0, "This agreement is made in Denver between"), (0.0, 260.0, "the buyer and the seller of the land."), (0.0, 170.0, "Witness"), (0.0, 80.0, "Payment is due on the first day of each month."), (0.0, 50.0, "This agreement is made in Denver.")];
    let content = if only { secret } else { rest.iter().map(|(x, y, text)| place(*x, *y, text)).collect::<String>() + &secret };
    pdf("", &[("/MediaBox [0 0 420 432]".into(), content)], &[])
}

/// Where the secret's ink is, in pixels, from a copy of a page that holds nothing else: left, top, right, bottom.
fn covered_word_ink(job: &Job, degrees: f64, spacing: u32) -> [u32; 4] {
    let alone = job.open("alone.pdf", &covered_word_page(degrees, spacing, true));
    let picture = page_images(&job.copy(&alone, &[on(0, &[rect(0.0, 0.0, 1.0, 1.0)])], "alone-copy.pdf", reads(&[(200, 800, 40, 12, "word")])).0).remove(0);
    for file in ["alone.pdf", "alone-copy.pdf"] { std::fs::remove_file(job.folder.path().join(file)).unwrap(); }
    let ink = picture.2.chunks_exact(3).enumerate().filter(|(at, pixel)| pixel[0] < 200 && *at as u32 % picture.0 > 5).map(|(at, _)| (at as u32 % picture.0, at as u32 / picture.0)).collect::<Vec<_>>();
    [ink.iter().map(|at| at.0).min().unwrap(), ink.iter().map(|at| at.1).min().unwrap(), ink.iter().map(|at| at.0).max().unwrap() + 1, ink.iter().map(|at| at.1).max().unwrap() + 1]
}

/// A mark that covers exactly these pixels: a hair inside them, so that rounding outwards gives them back.
fn exact_mark([x0, y0, x1, y1]: [u32; 4]) -> Vec<PageMarks> {
    let points = |pixel: u32| pixel as f32 * 0.48;
    vec![on(0, &[rect(points(x0) + 0.01, points(y0) + 0.01, points(x1 - x0) - 0.02, points(y1 - y0) - 0.02)])]
}

/// The words in the text that are not on the page outside the secret.
fn pieces(text: &str) -> Vec<&str> { text.split_whitespace().filter(|word| !CLEAR.contains(word) && !["land", "month", "Denver."].contains(word)).collect() }

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn a_partly_covered_word_with_widely_spaced_letters_leaves_no_piece() {
    let _serial = crate::ocr_process::test_lock();
    let job = Job::new();
    let mut kept_pieces = Vec::new();
    for spacing in 3..=7 {
        let [left, top, right, bottom] = covered_word_ink(&job, 0.0, spacing);
        let part = |percent: u32| left + (right - left) * percent / 100;
        let document = job.open("source.pdf", &covered_word_page(0.0, spacing, false));
        for (name, from, to) in [("left 35%", left - 4, part(35)), ("left half", left - 4, part(50)), ("left 80%", left - 4, part(80)), ("right half", part(50), right + 4), ("middle", part(30), part(70))] {
            let marks = exact_mark([from, top - 4, to, bottom + 4]);
            let edges = job.review(&document, &marks).edges.len();
            let (_, text, left_out) = job.copy(&document, &marks, "copy.pdf", real_engine());
            std::fs::remove_file(job.folder.path().join("copy.pdf")).unwrap();
            eprintln!("{spacing} pt, {name}: {edges} edge warnings, left out {left_out}, pieces {:?}", pieces(&text[0]));
            if !pieces(&text[0]).is_empty() { kept_pieces.push(format!("{spacing} pt, {name}: {:?}", pieces(&text[0]))); }
            for word in ["buyer", "seller", "Payment"] { assert!(text[0].contains(word), "{spacing} pt, {name}: {word} is missing from {:?}", text[0]); }
        }
        tauri::async_runtime::block_on(job.service.close(document.id)).unwrap();
        std::fs::remove_file(job.folder.path().join("source.pdf")).unwrap();
    }
    assert!(kept_pieces.is_empty(), "{kept_pieces:#?}");
}

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn a_partly_covered_word_leaves_no_piece_and_no_guess_and_is_listed() {
    let _serial = crate::ocr_process::test_lock();
    let job = Job::new();
    let mut cases_run = 0;
    for degrees in [0.0, 1.0, -2.0, 3.0, -4.0, 5.0] {
        let [left, top, right, bottom] = covered_word_ink(&job, degrees, 0);
        let (width, height) = (right - left, bottom - top);
        let part = |of: u32, percent: u32| of * percent / 100;
        let cases = [
            ("bottom 25%", [left - 4, bottom - part(height, 25), right + 4, bottom + 4]), ("bottom 50%", [left - 4, bottom - part(height, 50), right + 4, bottom + 4]), ("bottom 75%", [left - 4, bottom - part(height, 75), right + 4, bottom + 4]),
            ("top half", [left - 4, top - 4, right + 4, top + part(height, 50)]), ("left half", [left - 4, top - 4, left + part(width, 50), bottom + 4]), ("right half", [left + part(width, 50), top - 4, right + 4, bottom + 4]),
            ("middle", [left + part(width, 30), top - 4, left + part(width, 70), bottom + 4]),
            ("one pixel short on the left", [left + 1, top - 4, right + 4, bottom + 4]), ("one pixel short on the right", [left - 4, top - 4, right - 1, bottom + 4]),
            ("one pixel short at the top", [left - 4, top + 1, right + 4, bottom + 4]), ("one pixel short at the bottom", [left - 4, top - 4, right + 4, bottom - 1]),
        ];
        let document = job.open("source.pdf", &covered_word_page(degrees, 0, false));
        for (name, pixels) in cases {
            let name = format!("{degrees} degrees, {name}");
            let marks = exact_mark(pixels);
            assert_eq!(job.review(&document, &marks).edges.len(), 1, "{name}: no edge warning");
            let (_, text, left_out) = job.copy(&document, &marks, "copy.pdf", real_engine());
            std::fs::remove_file(job.folder.path().join("copy.pdf")).unwrap();
            eprintln!("{name}: left out {left_out}, kept {:?}", text[0]);
            assert!(pieces(&text[0]).is_empty(), "{name}: {:?} are not words outside the mark, in {:?}", pieces(&text[0]), text[0]);
            for word in ["buyer", "seller", "Payment"] { assert!(text[0].contains(word), "{name}: {word} is missing from {:?}", text[0]); }
            cases_run += 1;
        }
        tauri::async_runtime::block_on(job.service.close(document.id)).unwrap();
        std::fs::remove_file(job.folder.path().join("source.pdf")).unwrap();
    }
    assert_eq!(cases_run, 66);
}

// R2-7: the finished file.

const SAMPLE: [&[(u32, u32, u32, u32, &str)]; 3] = [&[(10, 10, 60, 12, "Alpha"), (10, 40, 40, 12, "beta")], &[], &[(20, 60, 80, 14, "gam\u{1F600}a")]];

fn sample(folder: &Path) -> (Vec<u8>, Vec<ExpectedPage>, Vec<RedactionPage>) {
    let mut writer = ImageOnlyWriter::create(folder, 3, u64::MAX).unwrap();
    let mut expected = Vec::new();
    let mut plan = Vec::new();
    for (index, words) in SAMPLE.into_iter().enumerate() {
        let page = white_page(200, 150, if index == 1 { Vec::new() } else { vec![rect(120.0, 90.0, 50.0, 30.0)] });
        let blacked = render_blacked(&page, || Ok((0..30_000).flat_map(|at| [255 - (at % 7) as u8; 3]).collect())).unwrap();
        let text = page_text(&blacked, reads(words).as_ref()).unwrap();
        writer.append_with_text(index as u32, &blacked, Some(&text)).unwrap();
        expected.push(ExpectedPage { words: text.words().iter().map(|word| ExpectedWord { left: word.x, top: word.y, width: word.width, height: word.height, text: word.text.clone() }).collect(), ..expectation(&page, &blacked) });
        plan.push(page);
    }
    (std::fs::read(writer.finish().unwrap()).unwrap(), expected, plan)
}

#[test]
fn the_verifier_accepts_the_writers_text_and_refuses_every_mutation() {
    let folder = tempfile::tempdir().unwrap();
    let (good, expected, _) = sample(folder.path());
    let objects = take_apart(&good);
    assert_eq!(put_together(&objects, ""), good, "the test's own assembler reproduces the file");
    let scratch = folder.path().join("mutated.pdf");
    let check = |bytes: &[u8], expected: &[ExpectedPage]| { std::fs::write(&scratch, bytes).unwrap(); verify_file(&scratch, expected, |_| Ok(())) };
    check(&good, &expected).unwrap();
    let wrong = std::cell::RefCell::new(Vec::new());
    let refuse = |name: &str, bytes: Vec<u8>, why: &str| {
        assert_ne!(bytes, good, "{name}: the mutation changed nothing");
        match check(&bytes, &expected) {
            Ok(_) => wrong.borrow_mut().push(format!("{name}: accepted")),
            Err(error) if !error.contains(why) => wrong.borrow_mut().push(format!("{name}: refused for another reason: {error}")),
            Err(_) => {}
        }
    };
    let body = |id: u32| objects.iter().find(|(other, _)| *other == id).unwrap().1.clone();
    let replaced = |id: u32, body: Vec<u8>| { let mut objects = objects.clone(); objects.iter_mut().find(|(other, _)| *other == id).unwrap().1 = body; put_together(&objects, "") };
    let edited = |id: u32, from: &str, to: &str| { let text = String::from_utf8(body(id)).unwrap(); assert!(text.contains(from), "{from} is not in {text}"); replaced(id, text.replacen(from, to, 1).into_bytes()) };
    let data = |id: u32| { let body = body(id); let at = body.windows(8).position(|window| window == b"\nstream\n").unwrap(); let packed = body[..at].windows(7).any(|window| window == b"/Filter"); let stored = &body[at + 8..body.len() - 10]; if packed { let mut out = Vec::new(); std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(stored), &mut out).unwrap(); out } else { stored.to_vec() } };
    // Stored the way the writer would have stored it, so that only the contents are wrong.
    let stored = |entries: &str, data: &[u8]| { let packed = deflated(data, flate2::Compression::best()); if packed.len() + 19 < data.len() { stream_body(&format!("{entries} /Filter /FlateDecode"), &packed) } else { stream_body(entries, data) } };
    let content = String::from_utf8(data(4)).unwrap();
    // In the text when it is there, otherwise in the drawing before it.
    let drawn = |from: &str, to: &str| {
        assert!(content.contains(from), "{from} is not in {content}");
        let (drawing, text) = content.split_at(content.find("BT\n").unwrap());
        replaced(4, stored("", if text.contains(from) { format!("{drawing}{}", text.replacen(from, to, 1)) } else { format!("{}{text}", drawing.replacen(from, to, 1)) }.as_bytes()))
    };

    // Three pages, one node: the font's six objects are 13 to 18.
    assert_eq!(objects.len(), 18);
    for (name, from, to) in [
        ("visible text", "3 Tr", "0 Tr"), ("another font size", "/F1 1 Tf", "/F1 2 Tf"), ("a second operator", "ET\n", "1 0 0 rg\nET\n"), ("text after the end", "ET\n", "ET\nBT\nET\n"),
        ("a string", "<0001", "(x) Tj\n<0001"), ("a comment", "3 Tr\n", "3 Tr\n% note\n"), ("lower case digits", "<0001", "<000a"), ("an empty string", "<00010006000700050002>", "<>"), ("a slanted matrix", " 0 0 ", " 0 1 "),
        ("another spelling of a number", " 0 0 ", " 0.0 0 "), ("a separator first", "3 Tr\n", "3 Tr\n1 0 0 1 10 100 Tm\n<2001> Tj\n"),
    ] { refuse(name, drawn(from, to), "only accepted form"); }
    refuse("no text", replaced(4, stored("", content[..content.find("BT\n").unwrap()].as_bytes())), "only accepted form");
    refuse("two separators", drawn("<00010006000700050002> Tj\n", &"<00010006000700050002> Tj\n".replace("Tj\n", "Tj\n1 0 0 1 10 100 Tm\n<2001> Tj\n1 0 0 1 10 100 Tm\n<2001> Tj\n")), "only accepted form");
    refuse("another drawing", drawn("/Image Do", "/Image Do\n/Image Do"), "something other");
    for (name, from, to, why) in [
        ("another word", "<00010006000700050002>", "<00010006000700050005>", "not the planned one"), ("a longer word", "<00010006000700050002>", "<000100060007000500020002>", ""),
        ("a word that skips a code", "<0001", "<0009", "not the planned one"), ("code 0", "<0001", "<0000", "not the planned one"),
    ] { refuse(name, drawn(from, to), why); }
    let word = content[content.find("3 Tr\n").unwrap() + 5..content.find("Tj\n").unwrap() + 3].to_owned();
    refuse("a word twice", drawn(&word, &format!("{word}{word}")), "planned");
    refuse("a word less", drawn(&word, ""), "planned");
    let moved = word.replacen(" 0 0 ", " 0 0 1", 1);
    refuse("a word elsewhere", drawn(&word, &moved), "");
    refuse("a separator in the mark", drawn(&word, &format!("{word}10 0 0 10 130 50 Tm\n<2001> Tj\n")), "touches a marked area");
    let entries = String::from_utf8(body(4).split(|byte| *byte == b'\n').next().unwrap().to_vec()).unwrap();
    refuse("other compression", replaced(4, stream_body(" /Filter /FlateDecode", &deflated(content.as_bytes(), flate2::Compression::none()))), "same bytes");
    refuse("bytes after the compressed text", replaced(4, stream_body(" /Filter /FlateDecode", &[deflated(content.as_bytes(), flate2::Compression::best()), b"SECRET".to_vec()].concat())), "same bytes");
    assert!(entries.contains("/Length"));

    // Resources: the font only where there are words, and only this one.
    refuse("no font named", edited(5, " /Font << /F1 13 0 R >>", ""), "unexpected entries");
    refuse("a second font name", edited(5, "/F1 13 0 R", "/F1 13 0 R /F2 13 0 R"), "unexpected entries");
    refuse("another object as the font", edited(5, "/F1 13 0 R", "/F1 14 0 R"), "");
    refuse("the font on a page without words", edited(8, "/Image 6 0 R >>", "/Image 6 0 R >> /Font << /F1 13 0 R >>"), "unexpected entries");
    refuse("text on a page without words", replaced(7, stored("", format!("{}{}", String::from_utf8(data(7)).unwrap(), &content[content.find("BT\n").unwrap()..]).as_bytes())), "");

    // The font.
    refuse("another font", edited(13, "/InvisibleOcrText", "/Helvetica"), "plain dictionary");
    refuse("a note in the font", edited(14, "(Adobe)", "(SECRET)"), "plain dictionary");
    refuse("another width", edited(14, "/DW 500", "/DW 501"), "plain dictionary");
    refuse("a font entry", edited(15, "/StemV 80", "/StemV 80 /FontFamily (SECRET)"), "plain dictionary");
    refuse("the font's parts swapped", { let mut objects = objects.clone(); let (a, b) = (body(17), body(18)); for (id, body) in &mut objects { if *id == 17 { *body = b.clone() } else if *id == 18 { *body = a.clone() } } put_together(&objects, "") }, "the text font");
    let program = data(16);
    let mut other = program.clone(); let last = other.len() - 1; other[last] ^= 1;
    refuse("the font program", replaced(16, stored(&format!(" /Length1 {}", program.len()), &other)), "font program");
    let mut glyphs = data(17); glyphs[1] = 1;
    refuse("the glyph table", replaced(17, stored("", &glyphs)), "glyph table");
    let map = String::from_utf8(data(18)).unwrap();
    for (name, from, to) in [("a character more", "endcmap", "1 beginbfchar\n<0100> <0041>\nendbfchar\nendcmap"), ("another meaning", "<0001> <0041>", "<0001> <0042>"), ("a comment in the map", "endcmap", "% SECRET\nendcmap")] {
        assert!(map.contains(from));
        refuse(name, replaced(18, stored("", map.replacen(from, to, 1).as_bytes())), "character map");
    }

    assert!(wrong.borrow().is_empty(), "{:#?}", wrong.borrow());

    // A plan whose mark lies over or beside a word the copy holds, or with other words.
    let with = |change: &dyn Fn(&mut ExpectedPage)| { let (_, mut expected, _) = sample(tempfile::tempdir().unwrap().path()); change(&mut expected[0]); check(&good, &expected).unwrap_err() };
    // The marks are read against the picture first, so the picture check is what notices a mark that is not black.
    assert!(with(&|page| page.words[0].text = "Alpho".into()).contains("not the planned one"));
    assert!(with(&|page| page.words[1].left += 1.0).contains("planned place"));
    assert!(with(&|page| page.words.clear()).contains("unexpected entries"));
    assert!(with(&|page| page.marks.push([72.0, 10.0, 5.0, 5.0])).contains("too close"));
}

/// The fixed font program is pinned by hash in the verifier, which must not call the code that makes it.
#[test]
fn the_verifiers_font_program_is_the_writers() {
    let program = crate::searchable_pdf::glyphless_truetype();
    let pinned = format!("({}, \"{}\")", program.len(), crate::searchable_pdf_stream::hex(&crate::searchable_pdf_stream::sha256(&program)));
    assert!(include_str!("redaction_verify.rs").contains(&pinned), "FONT_PROGRAM must be {pinned}");
}

#[test]
fn the_pdf_engine_refuses_a_copy_with_other_words_or_a_character_in_a_mark() {
    let job = Job::new();
    let document = job.open("source.pdf", &pdf("", &[line_of("one")], &[]));
    let attempt = |name: &str, change: &dyn Fn(&mut Vec<RedactionPage>, &mut Vec<String>)| {
        let folder = tempfile::tempdir().unwrap();
        let (bytes, expected, mut pages) = sample(folder.path());
        let file = folder.path().join("output.part");
        std::fs::write(&file, bytes).unwrap();
        let verified = verify_file(&file, &expected, |_| Ok(())).unwrap();
        let mut words = expected.iter().map(|page| page.words.iter().map(|word| word.text.as_str()).collect::<String>()).collect::<Vec<_>>();
        change(&mut pages, &mut words);
        job.service.publish_redaction_blocking(FinishedRedaction::for_test(document.id, document.revision, pages, words, file, job.folder.path().join(name), verified)).map(|_| ())
    };
    attempt("good.pdf", &|_, _| ()).unwrap();
    let error = |change: &dyn Fn(&mut Vec<RedactionPage>, &mut Vec<String>)| { let error = attempt("bad.pdf", change).unwrap_err(); assert!(!job.folder.path().join("bad.pdf").exists()); error };
    for mark in [rect(12.0, 12.0, 2.0, 2.0), rect(68.0, 8.0, 40.0, 40.0), rect(0.0, 20.0, 200.0, 3.0)] { let failed = error(&|pages, _| pages[0].marks.push(mark)); assert!(failed.contains("a word in a marked area on page 1"), "{failed}"); }
    assert!(error(&|_, words| words[0].push('x')).contains("the words on page 1"));
    assert!(error(&|_, words| words[2].clear()).contains("text on page 3"));
    assert!(error(&|_, words| words[1].push('x')).contains("the words on page 2"));
}

#[test]
fn words_on_both_sides_of_a_mark_are_left_out() {
    // Two words on one line with a mark between them.
    let answer = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n1\t1\t0\t0\t0\t0\t0\t0\t417\t417\t-1\t\n2\t1\t1\t0\t0\t0\t20\t100\t360\t20\t-1\t\n3\t1\t1\t1\t0\t0\t20\t100\t360\t20\t-1\t\n4\t1\t1\t1\t1\t0\t20\t100\t360\t20\t-1\t\n5\t1\t1\t1\t1\t1\t20\t100\t60\t20\t90\tone\n5\t1\t1\t1\t1\t2\t320\t100\t60\t20\t90\ttwo\n";
    let job = Job::new();
    let document = job.open("source.pdf", &pdf("", &[line_of("one")], &[]));
    let (_, text, left_out) = job.copy(&document, &[on(0, &[rect(70.0, 46.0, 40.0, 14.0)])], "copy.pdf", fake(move |_, _, _| Ok(answer.into())));
    assert_eq!((text[0].split_whitespace().collect::<Vec<_>>(), left_out), (Vec::new(), 2));
}

#[test]
fn a_copy_without_any_words_is_the_picture_only_copy() {
    let job = Job::new();
    let document = job.open("source.pdf", &pdf("", &[line_of("one"), line_of("two")], &[]));
    let marks = [on(0, &[rect(10.0, 10.0, 20.0, 20.0)])];
    let (bytes, _, _) = job.copy(&document, &marks, "empty.pdf", reads(&[]));
    crate::redaction_job::tests::redact(&job.service, document.id, document.revision, marks.to_vec(), &job.folder.path().join("pictures.pdf")).unwrap();
    assert!(bytes == std::fs::read(job.folder.path().join("pictures.pdf")).unwrap());
    // Text never takes the room kept for the end of the file.
    let folder = tempfile::tempdir().unwrap();
    let size = sample(folder.path()).0.len() as u64;
    let tight = tempfile::tempdir().unwrap();
    let mut writer = ImageOnlyWriter::create(tight.path(), 3, size - 1).unwrap();
    let page = render_blacked(&white_page(200, 150, vec![rect(120.0, 90.0, 50.0, 30.0)]), || Ok((0..30_000).flat_map(|at| [255 - (at % 7) as u8; 3]).collect())).unwrap();
    let text = page_text(&page, reads(SAMPLE[0]).as_ref()).unwrap();
    assert!((0..3).any(|index| matches!(writer.append_with_text(index, &page, Some(&text)), Err(crate::searchable_pdf_stream::StreamError::SizeLimit))));
}

// R2-8: when the engine fails.

#[test]
fn an_engine_failure_on_any_page_saves_nothing_and_says_so() {
    let job = Job::new();
    let document = job.open("source.pdf", &pdf("", &[line_of("one"), line_of("two"), line_of("three")], &[]));
    let marks = [on(1, &[rect(10.0, 10.0, 20.0, 20.0)])];
    let attempt = |engine: Box<dyn Recognizer + Send>| match job.try_run(&document, &marks, "copy.pdf", engine, Vec::new(), Reviewed::Unchecked, NO_FAULT) { Ok(Outcome::TextFailed { reason }) => reason, other => panic!("{other:?}") };
    for fail in 1..=3_usize {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let reason = attempt(fake(move |width, height, _| if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 == fail { Err(TextStop::Failed(TIMED_OUT)) } else { Ok(table(width, height, &[(10, 10, 40, 12, "word")])) }));
        assert_eq!(reason, format!("{TIMED_OUT} (Page {fail}.)"));
    }
    // What the engine printed never shows up in the reason.
    for answer in ["", "SECRET", "level\tSECRET"] { let reason = attempt(fake(move |_, _, _| Ok(answer.into()))); assert_eq!(reason, format!("{REFUSED} (Page 1.)")); }
    let outside = attempt(fake(|width, height, _| Ok(table(width, height, &[(width - 5, 10, 40, 12, "SECRET")]))));
    assert_eq!(outside, format!("{REFUSED} (Page 1.)"));
    // More different characters than the font can hold.
    let reason = attempt(fake(|width, height, picture| {
        let page = picture.iter().map(|byte| u32::from(*byte)).sum::<u32>() % 3;
        let words = (0..12).map(|row| (0..500).filter_map(|at| char::from_u32(0x4E00 + page + row * 500 + at)).collect::<String>()).collect::<Vec<_>>();
        let extra = (0..12).map(|row| (0..500).filter_map(|at| char::from_u32(0xAC00 + row * 500 + at)).collect::<String>()).collect::<Vec<_>>();
        let rows = words.iter().chain(&extra).enumerate().map(|(at, word)| (10, 10 + 15 * at as u32, 300, 12, word.as_str())).collect::<Vec<_>>();
        Ok(table(width, height, &rows))
    }));
    assert!(reason.contains("too many different characters"), "{reason}");
    // A cancel is a cancel, not a failure.
    let cancelled = job.try_run(&document, &marks, "copy.pdf", fake(|_, _, _| Err(TextStop::Cancelled)), Vec::new(), Reviewed::Unchecked, NO_FAULT).unwrap_err();
    assert!(cancelled.contains("cancelled"), "{cancelled}");
}

#[test]
fn cancelling_the_job_cancels_the_engine() {
    let control = Control::new();
    let recognition = control.recognition().clone();
    assert!(!recognition.is_cancelled() && control.cancel() && recognition.is_cancelled());
}

#[test]
fn pages_too_large_for_the_engine_are_listed_and_left_as_pictures_only_when_agreed() {
    // 2,366 x 2,363 pixels is the last size of 5.59 megapixels that fits.
    let page = |image_width, image_height| RedactionPage { page_width: 1.0, page_height: 1.0, image_width, image_height, marks: Vec::new() };
    assert!(!over_limit(&page(2_366, 2_363)) && over_limit(&page(2_366, 2_365)));
    assert!(!over_limit(&page(16_384, 100)) && over_limit(&page(16_385, 100)));
    let job = Job::new();
    let large = ("/MediaBox [0 0 1300 1300]".to_owned(), "BT /F1 12 Tf 20 100 Td (large) Tj ET".to_owned());
    let document = job.open("source.pdf", &pdf("", &[line_of("one"), large, line_of("three")], &[]));
    let marks = [on(0, &[rect(10.0, 10.0, 20.0, 20.0)])];
    assert_eq!(job.review(&document, &marks).too_large, [1]);
    let words = || reads(&[(10, 100, 40, 12, "word")]);
    for wrong in [vec![], vec![0], vec![0, 1]] {
        let error = job.try_run(&document, &marks, "copy.pdf", words(), wrong, Reviewed::Unchecked, NO_FAULT).unwrap_err();
        assert!(error.contains("too large") && error.ends_with("Nothing was saved."), "{error}");
    }
    let Ok(Outcome::Saved { saved, searchable, image_only, .. }) = job.try_run(&document, &marks, "copy.pdf", words(), vec![1], Reviewed::Unchecked, NO_FAULT) else { panic!("not saved") };
    assert_eq!((searchable, image_only), (true, vec![1]));
    let text = (0..3).map(|page| tauri::async_runtime::block_on(job.service.text(saved.document.id, page, 0)).unwrap().trim().to_owned()).collect::<Vec<_>>();
    assert_eq!(text, ["word", "", "word"]);
}

#[test]
fn a_marked_page_that_is_tilted_too_far_gets_no_text_and_is_named_in_the_review() {
    let lines = |degrees: f64| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        (0..15).map(|row| format!("BT /F1 12 Tf {cos:.5} {sin:.5} {:.5} {cos:.5} {:.2} {:.2} Tm (The buyer and the seller of the land) Tj ET ", -sin, 60.0 - 20.0 * sin * f64::from(row), 60.0 + 20.0 * cos * f64::from(row))).collect::<String>()
    };
    let page = |degrees| ("/MediaBox [0 0 400 400]".to_owned(), lines(degrees));
    let job = Job::new();
    let document = job.open("source.pdf", &pdf("", &[page(0.0), page(5.6), page(12.0), page(3.0), page(-10.0)], &[]));
    // The third page has no mark: nothing on it was covered, so its text may stay.
    let marks = [0, 1, 3, 4].map(|at| on(at, &[rect(20.0, 20.0, 300.0, 20.0)]));
    assert_eq!(job.review(&document, &marks).unclear, [1, 4]);
    let Ok(Outcome::Saved { saved, searchable, image_only, .. }) = job.try_run(&document, &marks, "copy.pdf", reads(&[(10, 300, 40, 12, "word")]), Vec::new(), Reviewed::Unchecked, NO_FAULT) else { panic!("not saved") };
    assert_eq!((searchable, image_only), (true, vec![1, 4]));
    let text = (0..5).map(|page| tauri::async_runtime::block_on(job.service.text(saved.document.id, page, 0)).unwrap().trim().to_owned()).collect::<Vec<_>>();
    assert_eq!(text, ["word", "", "word", "word", ""]);
}

#[path = "redaction_covers_tests.rs"]
mod covers;

// A searchable copy joined with other files: what each page gives back.

/// For each page, the words its text draws as its font maps them, and its pictures.
fn page_words_and_pictures(bytes: &[u8]) -> Vec<(Vec<String>, Vec<Vec<u8>>)> {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    let followed = |object: &lopdf::Object| document.dereference(object).unwrap().1.clone();
    let data = |object: &lopdf::Object| { let stream = followed(object); let stream = stream.as_stream().unwrap(); stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()) };
    document.get_pages().values().map(|&id| {
        let resources = followed(document.get_dictionary(id).unwrap().get(b"Resources").unwrap()).as_dict().unwrap().clone();
        let list = |key: &[u8]| resources.get(key).map(|value| followed(value).as_dict().unwrap().clone()).unwrap_or_default();
        let mut map = std::collections::HashMap::new();
        for (_, font) in list(b"Font").iter() {
            let Ok(to_unicode) = followed(font).as_dict().unwrap().get(b"ToUnicode").cloned() else { continue };
            for line in String::from_utf8(data(&to_unicode)).unwrap().lines() {
                let Some((code, units)) = line.strip_prefix('<').and_then(|line| line.strip_suffix('>')).and_then(|line| line.split_once("> <")) else { continue };
                let units = units.as_bytes().chunks(4).map(|unit| u16::from_str_radix(std::str::from_utf8(unit).unwrap(), 16).unwrap()).collect::<Vec<_>>();
                map.insert(code.to_owned(), String::from_utf16(&units).unwrap());
            }
        }
        let content = String::from_utf8_lossy(&document.get_page_content(id)).into_owned();
        let words = content.lines().filter_map(|line| line.strip_prefix('<')?.strip_suffix("> Tj"))
            .map(|codes| codes.as_bytes().chunks(4).map(|code| map[std::str::from_utf8(code).unwrap()].as_str()).collect::<String>())
            .filter(|word| word != " ").collect();
        let pictures = list(b"XObject").iter().map(|(_, picture)| data(picture)).collect();
        (words, pictures)
    }).collect()
}

fn image_count(bytes: &[u8]) -> usize {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    document.objects.values().filter(|object| object.as_stream().is_ok_and(|stream| stream.dict.get(b"Subtype").and_then(lopdf::Object::as_name).is_ok_and(|name| name == b"Image"))).count()
}

/// Deletes page 1 of a three-page searchable copy, combines it, and replaces its page 1: the pages that stay keep their
/// picture and their invisible words, drawn with their fonts, and the removed page's words and picture are gone.
fn joins(copy: &[u8], name: &str) {
    let session = |bytes: Vec<u8>| { let pages = lopdf::Document::load_mem(&bytes).unwrap().get_pages().len(); crate::editor::EditSession::new(bytes, pages) };
    let other = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap();
    let other_pages = page_words_and_pictures(&other);
    let (other_count, other_images) = (other_pages.len(), image_count(&other));
    let before = page_words_and_pictures(copy);
    assert_eq!(before.len(), 3, "{name}");
    assert!(!before[0].0.is_empty() && !before[2].0.is_empty() && image_count(copy) == 3, "{name}: {before:?}");

    let mut deleted = session(copy.to_vec());
    deleted.apply(crate::editor::PageEdit::Delete { pages: vec![0] }).unwrap();
    let output = deleted.export(None).unwrap();
    assert_eq!(page_words_and_pictures(&output), before[1..], "{name}: delete");
    assert_eq!(image_count(&output), 2, "{name}: delete");

    let output = crate::combine::assemble(&session(copy.to_vec()), &session(other.clone())).unwrap();
    let after = page_words_and_pictures(&output);
    assert_eq!(after.len(), 3 + other_count, "{name}: combine");
    assert_eq!(after[..3], before[..], "{name}: combine");
    assert_eq!(image_count(&output), 3 + other_images, "{name}: combine");

    let output = crate::combine::assemble_replacement(&session(copy.to_vec()), &session(other.clone()), 0, 1).unwrap();
    let after = page_words_and_pictures(&output);
    assert_eq!(after.len(), other_count + 2, "{name}: replace");
    assert_eq!(after[other_count..], before[1..], "{name}: replace");
    assert_eq!(image_count(&output), 2 + other_images, "{name}: replace");

    // The copy as the file the new pages come from.
    let output = crate::combine::assemble_replacement(&session(other.clone()), &session(copy.to_vec()), 0, 1).unwrap();
    let after = page_words_and_pictures(&output);
    assert_eq!(after[..3], before[..], "{name}: replaced with");
}

#[test]
fn a_searchable_redacted_copy_stays_searchable_when_joined() {
    let folder = tempfile::tempdir().unwrap();
    joins(&sample(folder.path()).0, "redacted copy");
}

#[test]
fn a_searchable_copy_that_keeps_pages_stays_searchable_when_joined() {
    let mut document = crate::searchable_layer::tests::document_of(&[("q /P0 Do Q", vec![]), ("q /P1 Do Q", vec![]), ("q /P2 Do Q", vec![])]);
    let pages = document.get_pages().into_values().collect::<Vec<_>>();
    for (number, id) in pages.into_iter().enumerate() {
        let image = lopdf::Stream::new(lopdf::dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }, vec![number as u8]);
        let image = document.add_object(image);
        let mut list = lopdf::Dictionary::new();
        list.set(format!("P{number}"), image);
        document.get_dictionary_mut(id).unwrap().set("Resources", lopdf::dictionary! { "XObject" => list });
    }
    let sizes = crate::searchable_layer::tests::lopdf_sizes(&document);
    let word = |text: &str| crate::searchable_pdf::SearchableWord { x: 10.0, y: 10.0, width: 60.0, height: 12.0, text: text.into() };
    let words = [(0, "zebra"), (1, "Mango"), (2, "yak")].map(|(page, text)| crate::searchable_layer::PageWords { page, words: vec![word(text)] });
    let copy = crate::searchable_append::append(&crate::searchable_layer::tests::bytes_of(document), &sizes, &words).unwrap().bytes;
    joins(&copy, "kept pages");
}

/// A page's new characters take their codes in sorted order, so a font's map says nothing about the order of the words.
#[test]
fn the_character_map_does_not_keep_the_order_of_the_words() {
    let folder = tempfile::tempdir().unwrap();
    let map_of = |bytes: &[u8]| {
        let document = lopdf::Document::load_mem(bytes).unwrap();
        let map = document.objects.values().filter_map(|object| object.as_stream().ok())
            .map(|stream| String::from_utf8_lossy(&stream.decompressed_content().unwrap_or_else(|_| stream.content.clone())).into_owned())
            .find(|text| text.contains("beginbfchar")).unwrap();
        map.lines().filter(|line| line.starts_with('<') && line.matches('<').count() == 2 && *line != "<0000> <FFFF>").map(str::to_owned).collect::<Vec<_>>()
    };
    let characters = |map: &[String]| map.iter().map(|line| u32::from_str_radix(&line[8..line.len() - 1], 16).unwrap()).filter(|&unit| unit != 32).collect::<Vec<_>>();
    // "Alpha" and "beta" on page 1 sorted together, then what page 3 adds, sorted.
    assert_eq!(characters(&map_of(&sample(folder.path()).0))[..7], ['A', 'a', 'b', 'e', 'h', 'l', 'p'].map(u32::from));
}
