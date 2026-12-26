use lopdf::{dictionary, Document, Object, ObjectId, Stream};

use super::*;
use crate::editor::PageSpec;
use crate::fill_items::{FillImage, FillItem, FillKind, FillText, Mark, Signature, Strokes};
use crate::pdf_engine::{InProcessEngine, PdfEngine};
use crate::searchable_layer::tests::{bytes_of, document_of, in_child, lopdf_sizes};

const HIGH: f64 = 792.0;

/// Bars that stand for a scanned word: in user space, inside the box `word(100.0, 100.0)` of an upright page.
const INK: &str = "0 g 104 676 8 12 re f 118 676 8 12 re f 132 676 8 12 re f 146 676 8 12 re f 160 676 8 12 re f";
/// The same further down, inside `word(100.0, 400.0)`.
const FAR_INK: &str = "0 g 104 376 8 12 re f 118 376 8 12 re f 132 376 8 12 re f";

fn word_at(x: f64, y: f64, width: f64, height: f64) -> SearchableWord { SearchableWord { x, y, width, height, text: "Qopal".into() } }
fn word(x: f64, y: f64) -> SearchableWord { word_at(x, y, 80.0, 20.0) }

fn page_id(document: &Document, index: usize) -> ObjectId { *document.get_pages().values().nth(index).unwrap() }

fn set_on_page(document: &mut Document, page: usize, key: &str, value: Object) {
    let id = page_id(document, page);
    document.get_object_mut(id).unwrap().as_dict_mut().unwrap().set(key, value);
}

fn appearance(document: &mut Document, width: i64, height: i64, content: &str) -> ObjectId {
    let font = dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" };
    let blend = dictionary! { "Type" => "ExtGState", "BM" => "Multiply" };
    document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), width.into(), height.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "H" => font }, "ExtGState" => dictionary! { "M" => blend } } }, content.as_bytes().to_vec()))
}

/// An annotation over the word of `INK`, drawn by `content` in a 100 by 32 box.
fn annotate(document: &mut Document, page: usize, subtype: &str, content: Option<&str>) -> ObjectId {
    let mut annotation = dictionary! { "Type" => "Annot", "Subtype" => subtype, "F" => 4, "Rect" => vec![90.into(), 666.into(), 190.into(), 698.into()] };
    if subtype == "Highlight" { annotation.set("QuadPoints", [100, 692, 180, 692, 100, 672, 180, 672].map(Object::from).to_vec()); annotation.set("C", vec![1.into(), 1.into(), 0.into()]); }
    if let Some(content) = content { let normal = appearance(document, 100, 32, content); annotation.set("AP", dictionary! { "N" => normal }); }
    if subtype == "Widget" { annotation.set("FT", "Tx"); annotation.set("T", Object::string_literal("field")); annotation.set("V", Object::string_literal("COVER")); }
    let id = document.add_object(annotation);
    set_on_page(document, page, "Annots", vec![Object::Reference(id)].into());
    id
}

fn read(engine: &InProcessEngine, bytes: &[u8], words: impl Fn(usize) -> Vec<SearchableWord>) -> (Reading, Vec<Vec<u8>>) {
    let base = Document::load_mem(bytes).unwrap();
    let shown = engine.load_from_slice(bytes, None).unwrap();
    let mut pictures = Vec::new();
    let reading = read_document(&base, &shown, |page, survey| { pictures.push(survey.picture.clone()); Ok(words(page)) }).unwrap();
    (reading, pictures)
}

fn white(picture: &[u8]) -> bool { picture.iter().all(|value| *value == 255) }

#[test]
fn only_words_the_reader_can_see_are_added() {
    in_child("PDFWS_SEARCHABLE_COVER", "searchable_read::tests::only_words_the_reader_can_see_are_added", "cover-ran", |engine| {
        // (what lies over the word, its subtype, its appearance, whether the word is kept)
        let cases: [(&str, Option<(&str, Option<&str>)>, bool); 10] = [
            ("nothing", None, true),
            ("opaque square", Some(("Square", Some("0 g 0 0 100 32 re f"))), false),
            ("white stamp", Some(("Stamp", Some("1 g 0 0 100 32 re f"))), false),
            ("text box", Some(("FreeText", Some("BT /H 18 Tf 0 g 12 10 Td (COVERING) Tj ET"))), false),
            ("filled form field", Some(("Widget", Some("1 g 0 0 100 32 re f BT /H 12 Tf 0 g 4 10 Td (COVER) Tj ET"))), false),
            ("redaction mark", Some(("Redact", None)), false),
            ("opaque highlight", Some(("Highlight", Some("1 1 0 rg 0 0 100 32 re f"))), false),
            ("dark highlight", Some(("Highlight", Some("/M gs 0.2 0.1 0.3 rg 0 0 100 32 re f"))), false),
            ("highlight", Some(("Highlight", Some("/M gs 1 1 0 rg 10 6 80 20 re f"))), true),
            ("highlight drawn by the engine", Some(("Highlight", None)), true),
        ];
        let pages: Vec<(&str, Vec<(&str, Object)>)> = cases.iter().map(|_| (INK, vec![])).collect();
        let mut document = document_of(&pages);
        for (page, (_, annotation, _)) in cases.iter().enumerate() {
            let Some((subtype, content)) = annotation else { continue };
            let id = annotate(&mut document, page, subtype, *content);
            if *subtype == "Widget" { let catalog = document.trailer.get(b"Root").unwrap().as_reference().unwrap(); document.get_object_mut(catalog).unwrap().as_dict_mut().unwrap().set("AcroForm", dictionary! { "Fields" => vec![Object::Reference(id)] }); }
        }
        let (reading, pictures) = read(engine, &bytes_of(document), |_| vec![word(100.0, 100.0)]);
        for (page, (name, _, kept)) in cases.iter().enumerate() {
            let report = reading.report[page];
            assert_eq!(report.alone, None, "{name}");
            assert_eq!((report.added, report.covered + report.under_mark), if *kept { (1, 0) } else { (0, 1) }, "{name}: {report:?}");
            // Nothing an annotation or a field shows is in what recognition reads.
            assert!(pictures[page] == pictures[0], "{name}: the picture to read changed");
        }
        assert!(!white(&pictures[0]));
    });
}

#[test]
fn a_cover_in_the_tone_of_the_ink_or_its_ground_hides_the_word() {
    in_child("PDFWS_SEARCHABLE_TONE", "searchable_read::tests::a_cover_in_the_tone_of_the_ink_or_its_ground_hides_the_word", "tone-ran", |engine| {
        // (the colour under the ink, the ink's colour, what lies over it)
        let cases: [(&str, &str, Option<&str>, bool); 6] = [
            ("0.5 g", "1 g", Some("0.5 g 0 0 100 32 re f"), false),
            ("0 0 1 rg", "1 g", Some("0 0 1 rg 0 0 100 32 re f"), false),
            ("1 g", "0.5 g", Some("0.5 g 0 0 100 32 re f"), false),
            ("1 g", "0.85 g", Some("0.8 g 0 0 100 32 re f"), false),
            ("1 g", "0.5 g", Some("0.5 g 0 0 45 32 re f"), false),
            ("0.5 g", "1 g", None, true),
        ];
        let contents: Vec<String> = cases.iter().map(|(ground, ink, _, _)| format!("{ground} 90 666 100 32 re f {}", INK.replacen("0 g", ink, 1))).collect();
        let pages: Vec<(&str, Vec<(&str, Object)>)> = contents.iter().map(|content| (content.as_str(), vec![])).collect();
        let mut document = document_of(&pages);
        for (page, (_, _, cover, _)) in cases.iter().enumerate() { if cover.is_some() { annotate(&mut document, page, "Square", *cover); } }
        let (reading, _) = read(engine, &bytes_of(document), |_| vec![word(100.0, 100.0)]);
        for (page, (ground, ink, cover, kept)) in cases.iter().enumerate() {
            let report = reading.report[page];
            assert_eq!((report.added, report.covered), if *kept { (1, 0) } else { (0, 1) }, "{ink} on {ground} under {cover:?}: {report:?}");
        }
    });
}

/// A box as tight as the engine's, under a cover that reaches a point or less past the letters.
#[test]
fn a_tight_cover_in_a_light_tone_hides_the_word() {
    in_child("PDFWS_SEARCHABLE_TIGHT", "searchable_read::tests::a_tight_cover_in_a_light_tone_hides_the_word", "tight-ran", |engine| {
        let tones = ["0.65 g", "1 0.65 0 rg", "0.6 0.8 1 rg", "0.5 0.85 0.5 rg"];
        // The ink of `INK` is at 14..64 by 10..22 of the cover's box.
        let covers = [Some("14 10 50 12 re f"), Some("13.5 9.5 51 13 re f"), Some("13 9 52 14 re f"), None];
        let cases: Vec<(&str, Option<&str>)> = tones.iter().flat_map(|tone| covers.iter().map(move |cover| (*tone, *cover))).collect();
        let contents: Vec<String> = cases.iter().map(|(tone, _)| INK.replacen("0 g", tone, 1)).collect();
        let pages: Vec<(&str, Vec<(&str, Object)>)> = contents.iter().map(|content| (content.as_str(), vec![])).collect();
        let mut document = document_of(&pages);
        for (page, (tone, cover)) in cases.iter().enumerate() {
            if let Some(cover) = cover { annotate(&mut document, page, "Square", Some(&format!("{tone} {cover}"))); }
        }
        let (reading, _) = read(engine, &bytes_of(document), |_| vec![word_at(104.0, 104.0, 50.0, 12.0)]);
        for (page, (tone, cover)) in cases.iter().enumerate() {
            let report = reading.report[page];
            assert_eq!((report.added, report.covered), if cover.is_none() { (1, 0) } else { (0, 1) }, "{tone} under {cover:?}: {report:?}");
        }
    });
}

/// A cover that is printed and not shown.
#[test]
fn a_cover_that_only_prints_hides_the_word() {
    in_child("PDFWS_SEARCHABLE_PRINTED", "searchable_read::tests::a_cover_that_only_prints_hides_the_word", "printed-ran", |engine| {
        let mut document = document_of(&[(INK, vec![])]);
        let id = annotate(&mut document, 0, "Square", Some("1 g 0 0 100 32 re f"));
        // Print and NoView.
        document.get_object_mut(id).unwrap().as_dict_mut().unwrap().set("F", 36);
        let (reading, pictures) = read(engine, &bytes_of(document), |_| vec![word(100.0, 100.0)]);
        assert!(!white(&pictures[0]));
        assert_eq!((reading.report[0].added, reading.report[0].covered), (0, 1), "{:?}", reading.report[0]);
    });
}

#[test]
fn hidden_and_cropped_content_is_not_read() {
    in_child("PDFWS_SEARCHABLE_HIDDEN", "searchable_read::tests::hidden_and_cropped_content_is_not_read", "hidden-ran", |engine| {
        let layered = format!("/OC /oc0 BDC {INK} EMC");
        let mut document = document_of(&[(&layered, vec![]), (INK, vec![("CropBox", vec![0.into(), 0.into(), 612.into(), 600.into()].into())])]);
        let layer = document.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("off") });
        set_on_page(&mut document, 0, "Resources", dictionary! { "Properties" => dictionary! { "oc0" => layer } }.into());
        let catalog = document.trailer.get(b"Root").unwrap().as_reference().unwrap();
        document.get_object_mut(catalog).unwrap().as_dict_mut().unwrap().set("OCProperties", dictionary! { "OCGs" => vec![Object::Reference(layer)], "D" => dictionary! { "OFF" => vec![Object::Reference(layer)] } });
        let (_, pictures) = read(engine, &bytes_of(document), |_| Vec::new());
        assert!(white(&pictures[0]), "a switched-off layer is in the picture to read");
        assert!(white(&pictures[1]), "cropped-away content is in the picture to read");
    });
}

fn item(number: usize, left: f32, bottom: f32, width: f32, height: f32, kind: FillKind) -> FillItem {
    FillItem { id: format!("00000000-0000-4000-8000-{number:012}"), rect: CropBox { left, bottom, right: left + width, top: bottom + height }, turns: 0, colour: [0.0; 3], kind }
}

/// Typed text, a tick, and drawn, picture and typed signatures and initials, each 80 points wide, 40 apart.
fn marks() -> Vec<FillItem> {
    let text = |text: &str| FillText { text: text.into(), size: 12.0 };
    let kinds = [
        FillKind::Text(text("typed text")),
        FillKind::Mark { mark: Mark::Tick, width: 2.0 },
        FillKind::Signature(Signature::Strokes(std::sync::Arc::new(Strokes::new(vec![vec![(0.1, 0.1), (0.5, 0.9), (0.9, 0.2)]], 2.0).unwrap()))),
        FillKind::Signature(Signature::Image(std::sync::Arc::new(FillImage::from_rgba(4, 2, &[0, 0, 0, 255].repeat(8)).unwrap()))),
        FillKind::Signature(Signature::Text(text("A Person"))),
        FillKind::Signature(Signature::Text(text("AP"))),
    ];
    kinds.into_iter().enumerate().map(|(number, kind)| item(number, 100.0, 700.0 - 40.0 * number as f32, 80.0, 20.0, kind)).collect()
}

fn mark_words() -> Vec<SearchableWord> { (0..6).map(|number| word(100.0, HIGH - 720.0 + 40.0 * f64::from(number))).collect() }

fn with_marks(bytes: &[u8], fills: Vec<FillItem>) -> Vec<u8> {
    let mut document = Document::load_mem(bytes).unwrap();
    let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
    let spec = PageSpec { source: 0, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills };
    crate::fill_write::write(&mut document, &[spec], &pages).unwrap();
    bytes_of(document)
}

#[test]
fn words_on_fill_and_sign_marks_are_dropped() {
    in_child("PDFWS_SEARCHABLE_MARKS", "searchable_read::tests::words_on_fill_and_sign_marks_are_dropped", "marks-ran", |engine| {
        let plain = bytes_of(document_of(&[(FAR_INK, vec![])]));
        let words = || { let mut words = mark_words(); words.push(word(100.0, 400.0)); words };
        // All six in one writing, and three saved before three more: the second writing names its form differently.
        let once = with_marks(&plain, marks());
        let twice = with_marks(&with_marks(&plain, marks()[..3].to_vec()), marks()[3..].to_vec());
        for (name, bytes) in [("one writing", once), ("saved and added to", twice)] {
            let (reading, _) = read(engine, &bytes, |_| words());
            let report = reading.report[0];
            assert_eq!((report.under_mark, report.added, report.alone), (6, 1, None), "{name}: {report:?}");
            assert_eq!(reading.words[0].words, vec![word(100.0, 400.0)], "{name}");
        }

        // The mark's place on a turned page, checked against the pixels it draws.
        for turn in [0, 90, 180, 270] {
            let turned = with_marks(&bytes_of(document_of(&[("", vec![("Rotate", turn.into())])])), vec![item(0, 100.0, 650.0, 80.0, 20.0, marks()[0].kind.clone())]);
            let base = Document::load_mem(&turned).unwrap();
            let shown = engine.load_from_slice(&turned, None).unwrap();
            let survey = survey_page(&base, page_id(&base, 0), &shown, 0).map_err(|reason| format!("{reason:?}")).unwrap();
            let (width, height) = (survey.width as usize, survey.height as usize);
            let dark: Vec<(usize, usize)> = (0..width * height).filter(|at| survey.picture[at * 4] < 128).map(|at| (at % width, at / width)).collect();
            let (x, y) = (f64::from(survey.size.0) / width as f64, f64::from(survey.size.1) / height as f64);
            let (left, right) = (dark.iter().map(|at| at.0).min().unwrap() as f64 * x, dark.iter().map(|at| at.0).max().unwrap() as f64 * x);
            let (top, bottom) = (dark.iter().map(|at| at.1).min().unwrap() as f64 * y, dark.iter().map(|at| at.1).max().unwrap() as f64 * y);
            let inside = word_at(left, top, right - left, bottom - top);
            let elsewhere = word_at(f64::from(survey.size.0) / 2.0 - 20.0, f64::from(survey.size.1) / 2.0 - 10.0, 40.0, 20.0);
            let kept = survey.new_words(vec![inside, elsewhere.clone()]);
            assert_eq!((kept.under_mark, kept.words), (1, vec![elsewhere]), "rotation {turn}");
        }

        // A form under the marks' name that the app did not write.
        let mut document = document_of(&[(INK, vec![])]);
        let form = appearance(&mut document, 612, 792, "0 0 10 10 re f");
        set_on_page(&mut document, 0, "Resources", dictionary! { "XObject" => dictionary! { "PdfWorkstationMarks0" => form } }.into());
        let (reading, _) = read(engine, &bytes_of(document), |_| panic!("a page whose marks cannot be placed is not read"));
        assert_eq!(reading.report[0].alone, Some(Alone::Marks));
    });
}

#[test]
fn a_page_this_app_made_searchable_gets_nothing() {
    in_child("PDFWS_SEARCHABLE_AGAIN", "searchable_read::tests::a_page_this_app_made_searchable_gets_nothing", "again-ran", |engine| {
        // A picture page with text for only some of what it shows, as this app's searchable copies are written.
        let copy = crate::searchable_pdf::write_searchable_pdf(&[crate::searchable_pdf::SearchableRasterPage { page_width: 200.0, page_height: 100.0, image_width: 200, image_height: 100, rgb: vec![255; 60_000], words: vec![word_at(20.0, 20.0, 60.0, 14.0)] }]).unwrap();
        // The same font inside a form, under a subset name, as another program might carry the page.
        let mut wrapped = document_of(&[(INK, vec![])]);
        let font = dictionary! { "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "ABCDEF+InvisibleOcrText" };
        let form = wrapped.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 9.into(), 9.into()], "Resources" => dictionary! { "Font" => dictionary! { "F9" => font } } }, Vec::new()));
        set_on_page(&mut wrapped, 0, "Resources", dictionary! { "XObject" => dictionary! { "X0" => form } }.into());
        for bytes in [copy, bytes_of(wrapped)] {
            let (reading, _) = read(engine, &bytes, |_| panic!("such a page is not read"));
            assert!(reading.words.is_empty());
            assert_eq!(reading.report, vec![PageReport { page: 0, alone: Some(Alone::AlreadySearchable), ..Default::default() }]);
        }
    });
}

#[test]
fn only_missing_words_are_added_and_all_text_is_compared() {
    in_child("PDFWS_SEARCHABLE_MISSING", "searchable_read::tests::only_missing_words_are_added_and_all_text_is_compared", "missing-ran", |engine| {
        // A stamp of real text over scanned ink; the same turned; and more text than selection takes.
        let stamped = format!("{INK} BT /F1 14 Tf 300 676 Td (Stamp) Tj ET");
        let line = "abcdefghij".repeat(8);
        let mut long = format!("{INK} BT /F1 2 Tf 20 660 Td");
        for _ in 0..300 { long.push_str(&format!(" ({line}) Tj 0 -2.2 Td")); }
        long.push_str(" ET");
        let document = document_of(&[(&stamped, vec![]), (&stamped, vec![("Rotate", 90.into())]), (&long, vec![])]);
        let sizes = lopdf_sizes(&document);
        let bytes = bytes_of(document);
        // Displayed boxes: the ink and the stamp, on the upright page and on the turned one.
        let words = |page: usize| if page == 1 { vec![word_at(676.0, 100.0, 12.0, 70.0), word_at(674.0, 298.0, 18.0, 40.0)] } else { vec![word(100.0, 100.0), word_at(298.0, 102.0, 42.0, 18.0)] };
        let (reading, _) = read(engine, &bytes, words);
        for (page, report) in reading.report.iter().enumerate().take(2) { assert_eq!((report.added, report.already_there, report.alone), (1, 1, None), "page {page}: {report:?}"); }
        assert_eq!((reading.report[2].added, reading.report[2].alone), (2, None), "{:?}", reading.report[2]);

        let base = Document::load_mem(&bytes).unwrap();
        let shown = engine.load_from_slice(&bytes, None).unwrap();
        assert!(shown.placed_characters(2, MAX_CHECKED_CHARACTERS).unwrap().unwrap().len() > crate::text_geometry::MAX_CHARACTERS);
        assert_eq!(survey_limited(&base, page_id(&base, 2), &shown, 2, 100).err(), Some(Alone::TooMuchText));

        let appended = crate::searchable_append::append(&bytes, &sizes, &reading.words).unwrap();
        let output = engine.load_from_slice(&appended.bytes, None).unwrap();
        assert_eq!(pages_with_other_text(&shown, &output, &reading.words).unwrap(), Vec::<usize>::new());
        let changed = |change: &dyn Fn(&mut Vec<SearchableWord>)| {
            let mut words: Vec<PageWords> = reading.words.iter().map(|entry| PageWords { page: entry.page, words: entry.words.clone() }).collect();
            change(&mut words[0].words);
            pages_with_other_text(&shown, &output, &words).unwrap()
        };
        assert_eq!(changed(&|words| words.clear()), [0], "text nobody asked for");
        assert_eq!(changed(&|words| words.push(word(100.0, 400.0))), [0], "a word that is missing");
        assert_eq!(changed(&|words| words[0].y += 200.0), [0], "a word outside its box");
        assert_eq!(changed(&|words| words[0].text = "Qopak".into()), [0], "another word");

        // A base character gone, or moved, at the far end of the long page.
        let mut before = shown.placed_characters(2, MAX_CHECKED_CHARACTERS).unwrap().unwrap();
        let after = output.placed_characters(2, MAX_CHECKED_CHARACTERS).unwrap().unwrap();
        let size = shown.source_page_size(2).unwrap();
        let added = &reading.words.iter().find(|entry| entry.page == 2).unwrap().words;
        assert!(text_is_base_plus(&before, &after, size, added));
        let last = before.iter().rposition(|character| !is_layout(character.code)).unwrap();
        before[last].bounds.as_mut().unwrap()[0] += 0.001;
        assert!(!text_is_base_plus(&before, &after, size, added), "a base character that moved");

        let mut report = reading.report.clone();
        note_left_out(&mut report, &[(1, LeftOut::Contents)]);
        assert_eq!((report[1].added, report[1].alone), (0, Some(Alone::Layer(LeftOut::Contents))));
    });
}
