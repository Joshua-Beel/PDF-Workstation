//! A save never gives a new object a number that a broken reference in the source already names, and object numbers
//! stay within the ceiling (`object_numbers`).
use crate::editor::{CropBox, EditSession, PageEdit};
use crate::object_numbers::{self, CEILING};
use lopdf::{xref::XrefType, Document, Object};
use std::time::{Duration, Instant};

const NOTE: CropBox = CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 };

fn stream(data: &str) -> String { format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len()) }

/// The numbered objects, with a cross-reference table, or with a cross-reference stream numbered `xref`.
pub(crate) fn pdf(objects: &[(u32, String)], xref: Option<u32>) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut rows = Vec::new();
    for (number, body) in objects { rows.push((*number, bytes.len())); bytes.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes()); }
    let start = bytes.len();
    let size = u64::from(objects.iter().map(|(number, _)| *number).chain(xref).max().unwrap()) + 1;
    if let Some(number) = xref {
        rows.push((number, start));
        let index = rows.iter().map(|(number, _)| format!("{number} 1")).collect::<Vec<_>>().join(" ");
        let data: Vec<u8> = rows.iter().flat_map(|(_, offset)| [&[1u8][..], &(*offset as u32).to_be_bytes(), &[0, 0]].concat()).collect();
        bytes.extend_from_slice(format!("{number} 0 obj\n<< /Type /XRef /Size {size} /W [1 4 2] /Index [{index}] /Root 1 0 R /Length {} >>\nstream\n", data.len()).as_bytes());
        bytes.extend_from_slice(&data);
        bytes.extend_from_slice(b"\nendstream\nendobj\n");
    } else {
        bytes.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \n");
        for (number, offset) in rows { bytes.extend_from_slice(format!("{number} 1\n{offset:010} 00000 n \n").as_bytes()); }
        bytes.extend_from_slice(format!("trailer\n<< /Size {size} /Root 1 0 R >>\n").as_bytes());
    }
    bytes.extend_from_slice(format!("startxref\n{start}\n%%EOF\n").as_bytes());
    bytes
}

/// Two pages in objects 1 to 6 (page two's content in object `high`), with extra catalog and page-two entries.
pub(crate) fn two_pages(high: u32, catalog: &str, page_two: &str) -> Vec<(u32, String)> {
    let contents = if page_two.contains("/Contents") { String::new() } else { format!("/Contents {high} 0 R") };
    vec![
        (1, format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>")),
        (2, "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".into()),
        (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>".into()),
        (4, stream("0 0 50 50 re f")),
        (5, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] {contents} {page_two} >>")),
        (high, stream("10 10 50 50 re f")),
    ]
}

fn reload(bytes: &[u8]) -> Document { Document::load_mem(bytes).unwrap() }

/// The reference to `number` is still in the copy, and still points at nothing.
fn assert_still_broken(case: &str, bytes: &[u8], number: u32) {
    let document = reload(bytes);
    let mut named = 0;
    object_numbers::for_each_reference(&document, &mut |found| named += usize::from(found == number));
    assert!(named > 0, "{case}: the broken reference is gone, so the test proves nothing");
    assert!(!document.objects.keys().any(|id| id.0 == number), "{case}: a new object took number {number}, which a broken reference names");
    let header = format!("\n{number} 0 obj");
    assert!(!bytes.windows(header.len()).any(|window| window == header.as_bytes()), "{case}: object {number} is in the file");
}

fn add_note(session: &mut EditSession) { let plan = session.proposed_comment(Some((0, NOTE)), None, Some("note")).unwrap(); session.commit_comments(plan); }
fn add_drawing(session: &mut EditSession) {
    let ink = crate::comments::Ink { strokes: vec![vec![(20.0, 20.0), (60.0, 80.0)]], width: 2.0, color: [1.0, 0.0, 0.0], opacity: 1.0 };
    let plan = session.proposed_drawing(0, ink).unwrap(); session.commit_comments(plan);
}
fn rotate(session: &mut EditSession) { session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap(); }

#[test]
fn a_new_note_leaves_a_broken_annotation_reference_broken() {
    let mut session = EditSession::new(pdf(&two_pages(6, "", "/Annots [7 0 R]"), None), 2);
    add_note(&mut session);
    let output = session.export(None).unwrap();
    assert_still_broken("note", &output, 7);
    assert_still_broken("note source", &session.note_source(&session.plan).unwrap().unwrap(), 7);
    let reopened = EditSession::new(output, 2);
    assert_eq!(reopened.comments_reason(), None);
    assert_eq!((reopened.plan[0].notes.len(), reopened.plan[1].notes.len()), (1, 0), "the note is read once, as the app's own");
}

#[test]
fn a_new_drawing_leaves_a_broken_content_reference_broken() {
    let source = pdf(&two_pages(6, "", "/Contents [6 0 R 7 0 R]"), None);
    let mut session = EditSession::new(source.clone(), 2);
    add_drawing(&mut session);
    let output = session.export(None).unwrap();
    assert_still_broken("drawing", &output, 7);
    let page_two = |bytes: &[u8]| { let document = reload(bytes); let page = document.get_pages()[&2]; document.get_page_content(page) };
    assert_eq!(page_two(&output), page_two(&source));
}

#[test]
fn every_session_edit_leaves_a_broken_reference_broken() {
    type Edit = (&'static str, fn(&mut EditSession), Option<&'static [usize]>);
    let edits: [Edit; 8] = [
        ("unedited copy", |_| {}, None),
        ("rotate", rotate, None),
        ("note", add_note, None),
        ("drawing", add_drawing, None),
        ("bookmark", |session| { let version = session.bookmark_view().version; session.bookmark_edit(version, crate::outline_edit::BookmarkOp::Add { page: 1, title: "New".into(), after: None }).unwrap(); }, None),
        ("label", |session| { let version = session.label_view().version; session.label_edit(version, crate::page_label_edit::LabelOp::Set { start_page: 1, style: None, prefix: "A".into(), first: 1 }).unwrap(); }, None),
        ("move", |session| session.apply(PageEdit::Move { from: 1, to: 0 }).unwrap(), None),
        ("extract or split", |_| {}, Some(&[0])),
    ];
    let mut failed = Vec::new();
    // With a table the first free number is 7; a source cross-reference stream is object 7 itself, and every save writes a new one.
    for (xref, missing) in [(None, 7), (Some(7), 8), (Some(7), 9)] {
        for (name, edit, pages) in edits {
            let case = format!("{name}, source cross-reference stream {xref:?}, missing {missing}");
            let run = || {
                let mut session = EditSession::new(pdf(&two_pages(6, &format!("/Custom {missing} 3 R"), ""), xref), 2);
                edit(&mut session);
                assert_still_broken(&case, &session.export(pages).unwrap(), missing);
            };
            if std::panic::catch_unwind(run).is_err() { failed.push(case.clone()); }
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn a_reference_in_the_trailer_an_object_stream_or_a_stream_dictionary_is_seen() {
    let mut document = reload(&pdf(&two_pages(6, "", ""), None));
    document.trailer.set("Custom", Object::Reference((7, 0)));
    let mut source = Vec::new(); document.save_to(&mut source).unwrap();
    let mut session = EditSession::new(source, 2); add_note(&mut session);
    assert_still_broken("trailer", &session.export(None).unwrap(), 7);
    // save_modern packs the catalog into an object stream (7) and adds a cross-reference stream (8).
    let mut document = reload(&pdf(&two_pages(6, "/Custom 9 0 R", ""), None));
    let mut source = Vec::new(); document.save_modern(&mut source).unwrap();
    assert!(source.windows(7).any(|window| window == b"/ObjStm") && !source.windows(7).any(|window| window == b"/Custom"));
    let highest = reload(&source).max_id;
    assert_eq!(highest, 8, "9 must be the next number, or this case proves nothing");
    let mut session = EditSession::new(source, 2); rotate(&mut session);
    assert_still_broken("object stream", &session.export(None).unwrap(), 9);
    let mut objects = two_pages(6, "", "");
    objects[3].1 = "<< /Length 14 /Custom [7 0 R] >>\nstream\n0 0 50 50 re f\nendstream".into();
    let mut session = EditSession::new(pdf(&objects, None), 2); add_note(&mut session);
    assert_still_broken("stream dictionary", &session.export(None).unwrap(), 7);
}

/// New objects come from a lower free range here, so only `save` can keep the added cross-reference stream, which must
/// follow the highest object, off the broken reference.
#[test]
fn the_added_cross_reference_stream_skips_a_broken_reference() {
    let (high, missing) = (8_000_000, 8_000_001);
    let mut session = EditSession::new(pdf(&two_pages(high, &format!("/Custom {missing} 0 R"), ""), Some(7)), 2);
    rotate(&mut session); add_note(&mut session);
    let output = session.export(None).unwrap();
    assert_still_broken("added cross-reference stream", &output, missing);
    assert_eq!(reload(&output).objects.keys().next_back().unwrap().0, missing + 1);
}

#[test]
fn a_filled_form_leaves_a_broken_reference_broken() {
    let fixture = include_bytes!("../tests/fixtures/reportlab-plain-fields.pdf");
    for kind in [XrefType::CrossReferenceTable, XrefType::CrossReferenceStream] {
        let mut document = Document::load_mem(fixture).unwrap();
        document.reference_table.cross_reference_type = kind;
        let missing = document.max_id + if matches!(kind, XrefType::CrossReferenceStream) { 2 } else { 1 };
        document.catalog_mut().unwrap().set("Custom", Object::Reference((missing, 0)));
        let mut source = Vec::new(); document.save_to(&mut source).unwrap();
        let session = EditSession::new(source, 1);
        let field = crate::forms::FormDocument::query(&session, 1).fields.into_iter().find(|field| field.checked.is_none() && field.choice.is_none()).unwrap();
        let form = crate::forms::FormDocument::parse(&session).unwrap();
        let (output, _) = form.prepare(&[crate::forms::FieldValue::Text { field_id: field.field_id, value: "Zq".into() }]).unwrap();
        assert_still_broken("filled form", &output, missing);
    }
}

#[test]
fn an_unlocked_copy_leaves_a_broken_reference_broken() {
    let protected = |missing: u32| {
        let mut document = reload(&pdf(&two_pages(6, &format!("/Custom {missing} 0 R"), ""), Some(7)));
        document.trailer.set("ID", vec![Object::string_literal("object-numbers"), Object::string_literal("object-numbers")]);
        let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 { document: &document, owner_password: "owner", user_password: "reader", key_length: 128, permissions: lopdf::Permissions::PRINTABLE }).unwrap();
        document.encrypt(&state).unwrap();
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes
    };
    let unlock = |missing| crate::owner_unlock::remove_security(&protected(missing), "owner").unwrap().0;
    // The number the unlocked copy's own cross-reference stream takes when nothing is broken near it.
    let next = reload(&unlock(500)).objects.keys().map(|id| id.0).max().unwrap();
    assert!(next < 500 || next == 501, "{next}");
    for missing in 8..14 { assert_still_broken("unlocked copy", &unlock(missing), missing); }
}

/// Combine refuses these files before it numbers anything, so this covers that refusal, not the numbering in `combine`.
#[test]
fn combine_insert_and_replace_refuse_a_broken_reference() {
    let broken = EditSession::new(pdf(&two_pages(6, "", "/Metadata 7 0 R"), None), 2);
    let sound = EditSession::new(pdf(&two_pages(6, "", ""), Some(7)), 2);
    assert!(crate::combine::assemble(&sound, &broken).is_err() && crate::combine::assemble(&broken, &sound).is_err());
    assert!(crate::combine::assemble_insertion(&sound, &broken, 1).is_err());
    assert!(crate::combine::assemble_replacement(&sound, &broken, 0, 1).is_err());
    assert_eq!(reload(&crate::combine::assemble(&sound, &sound).unwrap()).get_pages().len(), 4);
}

/// Runs a step whose time must not depend on the numbers in the source.
fn timed<T>(case: &str, run: impl FnOnce() -> T) -> T {
    let start = Instant::now(); let result = run(); let taken = start.elapsed();
    println!("{case}: {taken:?}");
    assert!(taken < Duration::from_secs(20), "{case} took {taken:?}");
    result
}

#[test]
fn one_broken_reference_at_the_top_of_the_range_does_not_block_saving() {
    for missing in [u32::MAX, u32::MAX - 1, CEILING + 1, CEILING, CEILING - 1] {
        for xref in [None, Some(7)] {
            let mut session = EditSession::new(pdf(&two_pages(6, &format!("/Custom {missing} 0 R"), ""), xref), 2);
            rotate(&mut session); add_note(&mut session);
            let output = timed(&format!("missing {missing}, {xref:?}"), || session.export(None).unwrap());
            assert_still_broken("high broken reference", &output, missing);
            let document = reload(&output);
            assert!(document.objects.keys().all(|id| id.0 < 100), "new objects fill the free range from the bottom");
            assert_eq!(EditSession::new(output, 2).plan[0].notes.len(), 1);
        }
    }
}

#[test]
fn a_used_object_above_the_ceiling_refuses_edits_and_saves_and_an_unused_one_is_dropped() {
    for number in [CEILING + 1, 20_000_000] {
        let mut session = EditSession::new(pdf(&two_pages(number, "", ""), None), 2);
        let edit = timed("edit", || session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }));
        assert_eq!(edit.unwrap_err(), object_numbers::TOO_HIGH);
        assert_eq!(timed("save", || session.export(None)).unwrap_err(), object_numbers::TOO_HIGH);
        let mut objects = two_pages(6, "", ""); objects.push((number, stream("unused")));
        let mut session = EditSession::new(pdf(&objects, None), 2);
        rotate(&mut session); add_note(&mut session);
        let output = reload(&timed("unused high object", || session.export(None)).unwrap());
        assert!(output.objects.keys().all(|id| id.0 < 100));
    }
    // A cross-reference stream numbered above the ceiling is not carried into the copy.
    let mut session = EditSession::new(pdf(&two_pages(6, "", ""), Some(20_000_000)), 2); rotate(&mut session);
    assert!(reload(&timed("high cross-reference stream", || session.export(None)).unwrap()).objects.keys().all(|id| id.0 < 100));
}

#[test]
fn an_object_at_the_ceiling_saves_with_new_objects_below_it() {
    let mut session = EditSession::new(pdf(&two_pages(CEILING, "", ""), None), 2);
    add_note(&mut session); rotate(&mut session);
    let output = timed("object at the ceiling", || session.export(None).unwrap());
    let document = reload(&output);
    assert_eq!(document.trailer.get(b"Size").unwrap().as_i64().unwrap(), i64::from(CEILING) + 1, "/Size must cover the highest object");
    assert!(document.objects.keys().all(|id| id.0 < 100 || id.0 == CEILING));
    assert_eq!(EditSession::new(output, 2).plan[0].notes.len(), 1);
    // With a cross-reference stream the copy needs one number above every object, and there is none.
    let session = EditSession::new(pdf(&two_pages(CEILING, "", ""), Some(7)), 2);
    assert_eq!(timed("no number left", || session.export(None)).unwrap_err(), object_numbers::NO_ROOM);
}

#[test]
fn text_and_image_replacement_check_object_numbers() {
    let text = |content: u32| pdf(&[
        (1, "<< /Type /Catalog /Pages 2 0 R >>".into()), (2, "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".into()),
        (3, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents {content} 0 R >>")),
        (4, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into()),
        (content, stream("BT\n/F1 12 Tf\n1 0 0 1 20 100 Tm\n(x) Tj\nET")),
    ], None);
    assert!(timed("text edit", || crate::text_edit::inspect_text_run(&text(CEILING + 1), 1)).unwrap_err().contains(object_numbers::TOO_HIGH));
    // Seven objects, a count of eight: refused at that pair, before the malformed one after it is read.
    let mut document = reload(&pdf(&two_pages(6, "", ""), Some(7)));
    document.objects.get_mut(&(7, 0)).unwrap().as_stream_mut().unwrap().dict.set("Index", vec![Object::Integer(1), Object::Integer(8), Object::Null, Object::Null]);
    assert!(timed("image edit index", || crate::image_edit::validate_xref_stream(&document, (7, 0), (1, 0))).unwrap_err().contains("index is inconsistent"));
}

#[test]
fn a_crowded_range_uses_the_largest_free_gap_and_refuses_when_it_is_full() {
    let mut used = object_numbers::UsedNumbers::new();
    for number in 1..=CEILING { if !(100..110).contains(&number) && !(500..505).contains(&number) { used.insert(number); } }
    assert_eq!(used.largest_gap(), Some((100, 109)));
    let base = || reload(&pdf(&two_pages(6, "", ""), None));
    let mut document = base();
    let numbers = object_numbers::ObjectNumbers::choose(&mut document, used);
    assert_eq!(document.new_object_id().0, 100);
    for _ in 0..9 { document.add_object(Object::Null); }
    object_numbers::save(&mut document.clone(), &numbers).unwrap();
    document.add_object(Object::Null);
    assert_eq!(object_numbers::save(&mut document, &numbers).unwrap_err(), object_numbers::NO_ROOM);
    let mut full = object_numbers::UsedNumbers::new(); for number in 1..=CEILING { full.insert(number); }
    let mut document = base(); let numbers = object_numbers::ObjectNumbers::choose(&mut document, full);
    object_numbers::save(&mut document.clone(), &numbers).unwrap();
    document.add_object(Object::Null);
    assert_eq!(object_numbers::save(&mut document, &numbers).unwrap_err(), object_numbers::NO_ROOM);
}

/// Without a reference past the highest number, the first new number and the written bytes are lopdf's own.
#[test]
fn sound_files_save_byte_for_byte_as_before() {
    fn pdfs(folder: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() { let path = entry.unwrap().path(); if path.is_dir() { pdfs(&path, out); } else if path.extension().is_some_and(|extension| extension == "pdf") { out.push(path); } }
    }
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut paths = vec![root.join("resources/welcome.pdf")]; pdfs(&root.join("tests/fixtures"), &mut paths); pdfs(&root.join("../test-corpus"), &mut paths);
    let mut compared = 0;
    for path in paths {
        let Ok(mut document) = crate::pdf_load::load(&std::fs::read(&path).unwrap()) else { continue };
        if document.is_encrypted() { continue; }
        for kind in [XrefType::CrossReferenceTable, XrefType::CrossReferenceStream] {
            document.reference_table.cross_reference_type = kind;
            let mut before = document.clone(); before.add_object(Object::Null); let mut expected = Vec::new(); before.save_to(&mut expected).unwrap();
            let mut after = document.clone(); let numbers = object_numbers::reserve(&mut after); after.add_object(Object::Null);
            assert!(object_numbers::save(&mut after, &numbers).unwrap() == expected, "{} changed", path.display());
        }
        compared += 1;
    }
    assert!(compared >= 10, "only {compared} files compared");
}

#[test]
#[ignore = "binds PDFium in this process; run by hand, by itself"]
fn pdfium_reads_an_object_at_the_ceiling() {
    use pdfium_render::prelude::{PdfPageObjectsCommon, Pdfium};
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let pdfium = Pdfium::new(Pdfium::bind_to_library(root.join("resources/pdfium/bin/pdfium.dll")).unwrap());
    let mut session = EditSession::new(pdf(&two_pages(CEILING, "", ""), None), 2);
    add_note(&mut session); rotate(&mut session);
    let read = pdfium.load_pdf_from_byte_vec(session.export(None).unwrap(), None).unwrap();
    assert_eq!(read.pages().len(), 2);
    assert_eq!(read.pages().get(0).unwrap().annotations().len(), 2, "the note and its popup");
    assert_eq!(read.pages().get(1).unwrap().objects().len(), 1, "PDFium reads the content stream numbered {CEILING}");
}

/// `cargo test --release object_number_scan_time -- --ignored --nocapture`, with `OBJECT_NUMBERS_PDF` naming the file.
#[test]
#[ignore = "timing probe on a file named by OBJECT_NUMBERS_PDF; run by hand"]
fn object_number_scan_time() {
    let bytes = std::fs::read(std::env::var("OBJECT_NUMBERS_PDF").unwrap()).unwrap();
    let start = Instant::now(); let mut document = crate::pdf_load::load(&bytes).unwrap(); let load = start.elapsed();
    let mut references = 0usize; object_numbers::for_each_reference(&document, &mut |_| references += 1);
    let start = Instant::now(); let numbers = object_numbers::reserve(&mut document); let scan = start.elapsed();
    let start = Instant::now(); let written = object_numbers::save(&mut document, &numbers).unwrap().len(); let save = start.elapsed();
    println!("{} bytes, {} objects, {references} references: load {load:?}, scan {scan:?}, save {save:?} ({written} bytes)", bytes.len(), document.objects.len());
}