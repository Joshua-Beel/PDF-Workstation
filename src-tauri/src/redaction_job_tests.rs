//! Tests for redaction on many pages, by SM7 condition (R1-1 to R1-12): the shared mark rule, the blacking step, the
//! job with every failure injected, crash cleanup, and the independent verifier against one mutation per rule.

use super::*;
use crate::editor::PageEdit;
use crate::raster_redaction::{render_blacked, BlackedPage};
use crate::service::DocumentInfo;

pub(crate) const NO_FAULT: &dyn Fn(Stage) -> Result<(), String> = &|_| Ok(());

pub(crate) fn service() -> PdfService { PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll")) }

pub(crate) fn rect(x: f32, y: f32, width: f32, height: f32) -> RasterRedactionRect { RasterRedactionRect { x, y, width, height } }

pub(crate) fn marks(pages: &[(u32, RasterRedactionRect)]) -> Vec<PageMarks> {
    pages.iter().map(|(page, mark)| PageMarks { page: *page, rectangles: vec![*mark] }).collect()
}

fn request(document: &DocumentInfo, marks: Vec<PageMarks>, destination: &Path) -> JobRequest {
    JobRequest { id: document.id, revision: document.revision, marks, destination: destination.to_path_buf(), text: None, reviewed: Reviewed::Unchecked }
}

/// A job that ends with a saved copy or an error.
pub(crate) fn run(service: &PdfService, root: &Path, request: JobRequest, control: &Arc<Control>, at: &dyn Fn(Stage) -> Result<(), String>) -> Result<SavedCopy, String> {
    match run_job(service, root, request, control, at)? { Outcome::Saved { saved, .. } => Ok(saved), Outcome::TextFailed { reason } => Err(reason) }
}

pub(crate) fn assert_empty(root: &Path) {
    let left = std::fs::read_dir(root).map(|entries| entries.flatten().map(|entry| entry.path()).collect::<Vec<_>>()).unwrap_or_default();
    assert!(left.is_empty(), "a redaction job left files behind: {left:?}");
}

/// The whole job as the app runs it, with a private job root that must be empty afterwards.
pub(crate) fn redact(service: &PdfService, id: u64, revision: u64, marks: Vec<PageMarks>, destination: &Path) -> Result<SavedCopy, String> {
    let app_data = tempfile::tempdir().unwrap();
    let root = app_data.path().join(ROOT_NAME);
    let result = run(service, &root, JobRequest { id, revision, marks, destination: destination.to_path_buf(), text: None, reviewed: Reviewed::Unchecked }, &Arc::new(Control::new()), NO_FAULT);
    assert_empty(&root);
    result
}

/// Each page's picture as width, height and RGB pixels, read with lopdf.
pub(crate) fn page_images(bytes: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let document = lopdf::Document::load_mem(bytes).unwrap();
    document.get_pages().values().map(|page| {
        let page = document.get_dictionary(*page).unwrap();
        let image = page.get(b"Resources").unwrap().as_dict().unwrap().get(b"XObject").unwrap().as_dict().unwrap().get(b"Image").unwrap().as_reference().unwrap();
        let image = document.get_object(image).unwrap().as_stream().unwrap();
        let number = |key: &[u8]| image.dict.get(key).unwrap().as_i64().unwrap() as usize;
        let (width, height, bits) = (number(b"Width"), number(b"Height"), number(b"BitsPerComponent"));
        let gray = image.dict.get(b"ColorSpace").unwrap().as_name().unwrap() == b"DeviceGray";
        let data = if image.dict.has(b"Filter") { image.decompressed_content().unwrap() } else { image.content.clone() };
        let rgb = if !gray { data } else if bits == 8 { data.iter().flat_map(|value| [*value; 3]).collect() } else {
            data.chunks_exact(width.div_ceil(8)).flat_map(|row| (0..width).flat_map(|x| [if row[x / 8] >> (7 - x % 8) & 1 == 1 { 255 } else { 0 }; 3])).collect()
        };
        assert_eq!(rgb.len(), width * height * 3);
        (width as u32, height as u32, rgb)
    }).collect()
}

/// A PDF of pages given as (page dictionary entries, content), sharing Helvetica as /F1.
pub(crate) fn pdf(catalog: &str, pages: &[(String, String)], extras: &[String]) -> Vec<u8> {
    let kids = (0..pages.len()).map(|page| format!("{} 0 R", 4 + 2 * page)).collect::<Vec<_>>().join(" ");
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>"),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into(),
    ];
    for (index, (entries, content)) in pages.iter().enumerate() {
        let entries = if entries.contains("/Resources") { entries.clone() } else { format!("{entries} /Resources << /Font << /F1 3 0 R >> >>") };
        objects.push(format!("<< /Type /Page /Parent 2 0 R {entries} /Contents {} 0 R >>", 5 + 2 * index));
        objects.push(format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()));
    }
    objects.extend_from_slice(extras);
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (index, body) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
    }
    let start = bytes.len();
    bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets { bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes()); }
    bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", objects.len() + 1).as_bytes());
    bytes
}

const COLOURS: [(&str, [u8; 3]); 5] = [("1 0 0", [255, 0, 0]), ("0 1 0", [0, 255, 0]), ("0 0 1", [0, 0, 255]), ("1 1 0", [255, 255, 0]), ("0 1 1", [0, 255, 255])];

/// `count` pages of 100 x 80 pt, each filled with its own colour.
fn coloured(count: usize) -> Vec<u8> {
    pdf("", &(0..count).map(|page| ("/MediaBox [0 0 100 80]".to_owned(), format!("{} rg 0 0 100 80 re f", COLOURS[page % 5].0))).collect::<Vec<_>>(), &[])
}

pub(crate) fn open_bytes(service: &PdfService, folder: &Path, name: &str, bytes: &[u8]) -> DocumentInfo {
    let path = folder.join(name);
    std::fs::write(&path, bytes).unwrap();
    tauri::async_runtime::block_on(service.open(path)).unwrap()
}

// R1-9: one rule for marks at the edge, shared with src/redaction.ts.

#[test]
fn marks_are_clamped_by_the_rule_shared_with_the_app_window() {
    #[derive(Deserialize)]
    struct Case { name: String, page: [f32; 2], mark: [f32; 4], clamped: Option<[f64; 4]> }
    let cases: Vec<Case> = serde_json::from_str(include_str!("../../src/redactionClampCases.json")).unwrap();
    assert!(cases.len() >= 10);
    for Case { name, page: [width, height], mark: [x, y, w, h], clamped } in cases {
        let actual = clamp_mark(width, height, rect(x, y, w, h)).ok().map(|mark| [mark.left, mark.top, mark.right, mark.bottom]);
        assert_eq!(actual, clamped, "{name}");
    }
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for at in 0..4 { let mut mark = [1.0_f32; 4]; mark[at] = bad; assert!(clamp_mark(10.0, 10.0, rect(mark[0], mark[1], mark[2], mark[3])).is_err()); }
    }
}

// R1-2: one owner for unblacked pixels.

pub(crate) fn white_page(width: u32, height: u32, marks: Vec<RasterRedactionRect>) -> RedactionPage {
    RedactionPage { page_width: width as f32, page_height: height as f32, image_width: width, image_height: height, marks }
}

#[test]
fn a_page_cannot_leave_the_renderer_with_a_marked_pixel_that_is_not_black() {
    let page = white_page(20, 10, vec![rect(2.0, 3.0, 4.0, 5.0), rect(5.5, 7.5, 3.0, 2.5)]);
    let blacked = render_blacked(&page, || Ok(vec![255; 600])).unwrap();
    for y in 0..10 { for x in 0..20 {
        let marked = (2..6).contains(&x) && (3..8).contains(&y) || (5..9).contains(&x) && (7..10).contains(&y);
        assert_eq!(blacked.rgb()[(y * 20 + x) * 3..(y * 20 + x) * 3 + 3], [if marked { 0 } else { 255 }; 3], "pixel {x},{y}");
    } }
    assert!(render_blacked(&page, || Err("render failed".into())).is_err());
    assert!(render_blacked(&page, || Ok(vec![255; 599])).is_err());
    assert!(render_blacked(&white_page(20, 10, vec![rect(19.0, 0.0, 2.0, 1.0)]), || Ok(vec![255; 600])).is_err());
}

#[test]
fn nothing_but_a_blacked_page_can_be_written() {
    // Checked by the compiler: the writer takes a BlackedPage and nothing else, and only the private module that holds
    // render_blacked can make one.
    let append: fn(&mut ImageOnlyWriter, u32, &BlackedPage) -> Result<(), StreamError> = ImageOnlyWriter::append;
    let folder = tempfile::tempdir().unwrap();
    let mut writer = ImageOnlyWriter::create(folder.path(), 1, 1 << 20).unwrap();
    append(&mut writer, 0, &render_blacked(&white_page(100, 80, vec![rect(10.0, 20.0, 30.0, 40.0)]), || Ok(vec![255; 24_000])).unwrap()).unwrap();
    let (width, height, rgb) = page_images(&std::fs::read(writer.finish().unwrap()).unwrap()).remove(0);
    assert_eq!((width, height), (100, 80));
    for (index, pixel) in rgb.chunks_exact(3).enumerate() {
        let marked = (10..40).contains(&(index % 100)) && (20..60).contains(&(index / 100));
        assert_eq!(pixel, [if marked { 0 } else { 255 }; 3], "pixel {index}");
    }
}

// R1-7: limits known before anything is rendered.

#[test]
fn limits_are_checked_before_the_job_starts() {
    let small = |pages: usize| vec![(100.0_f32, 80.0_f32); pages];
    let one = rect(0.0, 0.0, 1.0, 1.0);
    let on = |page: u32, count: usize| PageMarks { page, rectangles: vec![one; count] };
    assert!(plan_pages(&[], &[on(0, 1)]).is_err());
    assert_eq!(plan_pages(&small(MAX_PAGES), &[on(4_095, 1)]).unwrap().len(), 4_096);
    assert!(plan_pages(&small(MAX_PAGES + 1), &[on(0, 1)]).unwrap_err().contains("4,096"));
    assert!(plan_pages(&small(1), &[]).is_err());
    assert!(plan_pages(&small(1), &[on(0, 0)]).is_err());
    assert_eq!(plan_pages(&small(1), &[on(0, 256)]).unwrap()[0].marks.len(), 256);
    assert!(plan_pages(&small(1), &[on(0, 257)]).unwrap_err().contains("Page 1 needs 1 to 256"));
    let full = (0..16).map(|page| on(page, 256)).collect::<Vec<_>>();
    assert!(plan_pages(&small(17), &full).is_ok(), "4,096 marks in all");
    assert!(plan_pages(&small(17), &[full, vec![on(16, 1)]].concat()).unwrap_err().contains("4,096 marked areas"));
    assert!(plan_pages(&small(2), &[on(1, 1), on(1, 1)]).unwrap_err().contains("Page 2 is listed twice"));
    assert!(plan_pages(&small(2), &[on(2, 1)]).is_err());
    assert!(plan_pages(&small(2), &marks(&[(1, rect(99.5, 0.0, 1.0, 1.0))])).unwrap_err().starts_with("Page 2: "), "a refused mark is reported with its page");
    let error = plan_pages(&[(612.0, 792.0), (4_000.0, 4_000.0), (612.0, 792.0), (5_000.0, 3_000.0)], &[on(0, 1)]).unwrap_err();
    assert!(error.contains("over 32 megapixels at 150 DPI: 2, 4.") && !error.contains("16,384"), "{error}");
    // A long strip such as a well log is under 32 megapixels; its length is the reason.
    let error = plan_pages(&[(612.0, 792.0), (300.0, 9_000.0)], &[on(0, 1)]).unwrap_err();
    assert!(error.contains("a side over 16,384 pixels at 150 DPI (about 109 inches): 2.") && !error.contains("megapixels"), "{error}");
    let error = plan_pages(&[(300.0, 9_000.0), (4_000.0, 4_000.0), (0.0, 10.0)], &[on(0, 1)]).unwrap_err();
    assert!(error.contains("inches): 1.") && error.contains("150 DPI: 2.") && error.contains("usable size: 3."), "{error}");
}

#[test]
fn a_24_by_36_inch_page_still_works() {
    let folder = tempfile::tempdir().unwrap();
    let service = service();
    let sheet = pdf("", &[("/MediaBox [0 0 1728 2592]".into(), "1 0 0 rg 100 100 1500 2300 re f 0 0 1 rg 300 300 400 400 re f".into())], &[]);
    let document = open_bytes(&service, folder.path(), "sheet.pdf", &sheet);
    let output = folder.path().join("sheet-out.pdf");
    let saved = redact(&service, document.id, 0, marks(&[(0, rect(300.0, 1_892.0, 400.0, 400.0))]), &output).unwrap();
    assert_eq!((saved.document.pages[0].width, saved.document.pages[0].height), (1728.0, 2592.0));
    let (width, height, rgb) = page_images(&std::fs::read(&output).unwrap()).remove(0);
    assert_eq!((width, height), (3_600, 5_400));
    assert!(rgb.len() > crate::searchable_pdf_stream::MAX_PAGE_PIXEL_BYTES, "over the OCR writer's page limit");
    assert!(!rgb.chunks_exact(3).any(|pixel| pixel == [0, 0, 255]), "the marked blue square is gone");
}

// R1-8 and R1-9: the right marks on the right pages, in every orientation.

#[test]
fn every_page_keeps_its_own_marks_after_reordering_deleting_and_rotating() {
    let folder = tempfile::tempdir().unwrap();
    let service = service();
    // Pages 4 and 5 of the source are duplicates: the same colour, told apart only by their marks.
    let mut pages = (0..4).map(|page| ("/MediaBox [0 0 100 80]".to_owned(), format!("{} rg 0 0 100 80 re f", COLOURS[page].0))).collect::<Vec<_>>();
    pages.push(pages[3].clone());
    let mut document = open_bytes(&service, folder.path(), "order.pdf", &pdf("", &pages, &[]));
    for edit in [PageEdit::Move { from: 0, to: 3 }, PageEdit::Delete { pages: vec![1] }, PageEdit::Rotate { pages: vec![0], clockwise: true }] {
        document = tauri::async_runtime::block_on(service.edit(document.id, edit, 0)).unwrap();
    }
    // Source pages now in order 2 (rotated), 4, 1, 5 when counted from 1.
    let expected = [COLOURS[1].1, COLOURS[3].1, COLOURS[0].1, COLOURS[3].1];
    let boxes = [rect(10.0, 20.0, 12.0, 30.0), rect(40.0, 10.0, 20.0, 12.0), rect(70.0, 50.0, 24.0, 24.0), rect(5.0, 60.0, 30.0, 12.0)];
    let output = folder.path().join("order-out.pdf");
    redact(&service, document.id, document.revision, marks(&[(3, boxes[3]), (0, boxes[0]), (2, boxes[2]), (1, boxes[1])]), &output).unwrap();
    let images = page_images(&std::fs::read(&output).unwrap());
    assert_eq!(images.len(), 4);
    assert!(images[0].0 < images[0].1, "the rotated page is upright in the copy");
    for (page, (width, height, rgb)) in images.iter().enumerate() {
        let scale = f64::from(*width) / f64::from(document.pages[page].width);
        let (mark, black) = (boxes[page], [0_u8; 3]);
        for y in 0..*height { for x in 0..*width {
            let at = ((y * width + x) * 3) as usize;
            let inside = |value: u32, start: f32, length: f32, margin: f64| (f64::from(value) + 0.5 - margin >= f64::from(start) * scale) && (f64::from(value) + 0.5 + margin <= f64::from(start + length) * scale);
            let pixel = &rgb[at..at + 3];
            if inside(x, mark.x, mark.width, 0.0) && inside(y, mark.y, mark.height, 0.0) { assert_eq!(pixel, black, "page {} pixel {x},{y}", page + 1); }
            else if !(inside(x, mark.x, mark.width, -2.0) && inside(y, mark.y, mark.height, -2.0)) && x > 0 && y > 0 && x + 1 < *width && y + 1 < *height { assert_eq!(pixel, expected[page], "page {} pixel {x},{y}", page + 1); }
        } }
    }
}

#[test]
fn marks_land_where_they_were_seen_for_every_rotation_and_crop() {
    use crate::service::CropInsets;
    let folder = tempfile::tempdir().unwrap();
    let service = service();
    let mut checked = 0;
    for rotate in [0, 90, 180, 270] { for turned in [false, true] { for crop_box in [false, true] { for cropped in [false, true] {
        let name = format!("r{rotate}-t{turned}-c{crop_box}-s{cropped}");
        let entries = format!("/MediaBox [-7.5 3.25 143.75 122.5] /Rotate {rotate}{}", if crop_box { " /CropBox [10.25 12.5 131.6 113.3]" } else { "" });
        let content = "0.9 g -10 0 200 200 re f 1 0 0 rg 40 50 22 9 re f 0 0 1 rg 70 80 5 5 re f".to_owned();
        // Two equal pages: only the first is marked, so the second shows what the first looked like.
        let mut document = open_bytes(&service, folder.path(), &format!("{name}.pdf"), &pdf("", &[(entries.clone(), content.clone()), (entries, content)], &[]));
        if turned { document = tauri::async_runtime::block_on(service.edit(document.id, PageEdit::Rotate { pages: vec![0, 1], clockwise: true }, 0)).unwrap(); }
        if cropped { document = tauri::async_runtime::block_on(service.crop_pages(document.id, vec![0, 1], document.revision, CropInsets { top: 0.031, right: 0.047, bottom: 0.053, left: 0.029 }, 0)).unwrap(); }
        let (width, height) = (document.pages[0].width, document.pages[0].height);
        let output = folder.path().join(format!("{name}-look.pdf"));
        let corner = rect(0.0, 0.0, 0.5, 0.5);
        redact(&service, document.id, document.revision, marks(&[(0, corner)]), &output).unwrap();
        let (columns, rows, seen) = page_images(&std::fs::read(&output).unwrap()).remove(1);
        let (columns, rows) = (columns as usize, rows as usize);
        let reddish = |pixel: &[u8]| pixel[0] > pixel[1].saturating_add(8);
        let red = seen.chunks_exact(3).enumerate().filter(|(_, pixel)| reddish(pixel)).map(|(at, _)| (at % columns, at / columns)).collect::<Vec<_>>();
        assert!(red.len() > 100, "{name}: the red block is visible");
        let (left, right) = (red.iter().map(|at| at.0).min().unwrap(), red.iter().map(|at| at.0).max().unwrap() + 1);
        let (top, bottom) = (red.iter().map(|at| at.1).min().unwrap(), red.iter().map(|at| at.1).max().unwrap() + 1);
        let (across, down) = (width / columns as f32, height / rows as f32);
        // The red block as a person would mark it, and a strip along each edge that overshoots by rounding.
        let edges = [rect(0.0, 0.0, width + 0.006, 2.3), rect(-0.006, 0.0, 2.3, height), rect(0.0, height - 2.3, width, 2.306), rect(width - 2.3, 0.0, 2.306, height)];
        let mut rectangles = edges.to_vec();
        rectangles.push(rect(left as f32 * across, top as f32 * down, (right - left) as f32 * across, (bottom - top) as f32 * down));
        let output = folder.path().join(format!("{name}-out.pdf"));
        redact(&service, document.id, document.revision, vec![PageMarks { page: 0, rectangles }], &output).unwrap();
        let images = page_images(&std::fs::read(&output).unwrap());
        assert_eq!(images[1].2, seen, "{name}: the unmarked page is unchanged");
        let marked = &images[0].2;
        assert!(!marked.chunks_exact(3).any(reddish), "{name}: red shows outside the mark");
        assert!(marked.chunks_exact(3).any(|pixel| pixel[2] > pixel[0].saturating_add(8)), "{name}: the unmarked blue block stays");
        for (at, (pixel, before)) in marked.chunks_exact(3).zip(seen.chunks_exact(3)).enumerate() {
            let (x, y) = (at % columns, at / columns);
            if x == 0 || y == 0 || x + 1 == columns || y + 1 == rows { assert_eq!(pixel, [0; 3], "{name}: edge pixel {x},{y}"); }
            assert!(pixel == [0; 3] || pixel == before, "{name}: pixel {x},{y} is neither black nor unchanged");
        }
        tauri::async_runtime::block_on(service.close(document.id)).unwrap();
        checked += 1;
    } } } }
    assert_eq!(checked, 32);
}

// R1-1: the former leak vectors, with marks on the first, the last and several pages.

/// Three pages that each carry `secret` where the viewer does not show it: a print-only FreeText annotation, a layer
/// that only prints, text under a Square and under a FreeText annotation without the Print flag, and text under a
/// layer that is only for the screen.
pub(crate) fn hidden_on_every_page(secret: &str) -> Vec<u8> {
    let extra = 4 + 2 * 3;
    let content = format!("BT /F1 12 Tf 20 60 Td ({secret}) Tj ET /OC /print BDC BT /F1 12 Tf 20 100 Td ({secret}) Tj ET EMC BT /F1 12 Tf 20 20 Td ({secret}) Tj ET /OC /cover BDC 0 g 10 10 180 30 re f EMC BT /F1 12 Tf 20 170 Td ({secret}) Tj ET");
    let entries = |page: usize| format!("/MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> /Properties << /print {extra} 0 R /cover {} 0 R >> >> /Annots [{} 0 R {} 0 R {} 0 R]", extra + 1, extra + 5 + 3 * page, extra + 6 + 3 * page, extra + 7 + 3 * page);
    let form = |content: String| format!("<< /Type /XObject /Subtype /Form /BBox [0 0 180 30] /Resources << /Font << /F1 3 0 R >> >> /Length {} >>\nstream\n{content}\nendstream", content.len());
    let mut extras = vec![
        "<< /Type /OCG /Name (Print only) /Usage << /Print << /PrintState /ON >> /View << /ViewState /OFF >> >> >>".to_owned(),
        "<< /Type /OCG /Name (Screen cover) /Usage << /Print << /PrintState /OFF >> /View << /ViewState /ON >> >> >>".to_owned(),
        form("0 g 0 0 180 30 re f".into()),
        form("1 g 0 0 180 30 re f BT 0 g /F1 12 Tf 10 10 Td (approved) Tj ET".into()),
        form(format!("BT /F1 12 Tf 10 12 Td ({secret}) Tj ET")),
    ];
    for page in 0..3 {
        extras.push(format!("<< /Type /Annot /Subtype /Square /Rect [10 50 190 80] /F 0 /P {} 0 R /IC [0 0 0] /C [0 0 0] /AP << /N {} 0 R >> >>", 4 + 2 * page, extra + 2));
        extras.push(format!("<< /Type /Annot /Subtype /FreeText /Rect [10 160 190 190] /F 0 /P {} 0 R /Contents (approved) /DA (/Helv 12 Tf 0 g) /AP << /N {} 0 R >> >>", 4 + 2 * page, extra + 3));
        extras.push(format!("<< /Type /Annot /Subtype /FreeText /Rect [10 120 190 150] /F 36 /P {} 0 R /DA (/Helv 12 Tf 0 g) /AP << /N {} 0 R >> >>", 4 + 2 * page, extra + 4));
    }
    let usage = |event: &str| format!("<< /Event /{event} /OCGs [{extra} 0 R {} 0 R] /Category [/{event}] >>", extra + 1);
    let catalog = format!("/OCProperties << /OCGs [{extra} 0 R {} 0 R] /D << /Order [{extra} 0 R {} 0 R] /OFF [{extra} 0 R] /ON [{} 0 R] /AS [{} {}] >> >>", extra + 1, extra + 1, extra + 1, usage("Print"), usage("View"));
    let page = |index| (entries(index), content.clone());
    pdf(&catalog, &[page(0), page(1), page(2)], &extras)
}

#[test]
fn content_the_viewer_hides_never_reaches_the_copy_on_marked_or_unmarked_pages() {
    const SECRET: &str = "SM2SECRET42";
    let folder = tempfile::tempdir().unwrap();
    let service = service();
    let mut outputs = Vec::new();
    for (name, secret) in [("secret", SECRET), ("control", "           ")] {
        let document = open_bytes(&service, folder.path(), &format!("{name}.pdf"), &hidden_on_every_page(secret));
        let print = folder.path().join(format!("{name}.png"));
        tauri::async_runtime::block_on(service.export_page_image(document.id, 0, 2, 150, PageImageFormat::Png, print.clone())).unwrap();
        let mut runs = Vec::new();
        for (run, pages) in [vec![0], vec![2], vec![0, 1, 2]].iter().enumerate() {
            let output = folder.path().join(format!("{name}-{run}.pdf"));
            redact(&service, document.id, 0, marks(&pages.iter().map(|page| (*page, rect(150.0, 2.0, 40.0, 5.0))).collect::<Vec<_>>()), &output).unwrap();
            let bytes = std::fs::read(&output).unwrap();
            assert!(!bytes.windows(SECRET.len()).any(|window| window == SECRET.as_bytes()));
            runs.push(page_images(&bytes));
        }
        outputs.push((std::fs::read(print).unwrap(), runs));
    }
    assert_ne!(outputs[0].0, outputs[1].0, "fixture: a print render must show the secret, or this proves nothing");
    assert_eq!(outputs[0].1, outputs[1].1, "the copy carries ink the viewer did not show");
}

// R1-4 and R1-5: any failure at any point stops the whole job and leaves nothing.

#[test]
fn any_failure_on_the_first_middle_or_last_page_leaves_no_copy_and_no_job_folder() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Fault { Fails, Cancel, Edit, Close, Corrupt }
    const NAME: &str = "Smith-divorce";
    let folder = tempfile::tempdir().unwrap();
    let app_data = tempfile::tempdir().unwrap();
    let root = app_data.path().join(ROOT_NAME);
    let service = service();
    let source = folder.path().join(format!("{NAME}.pdf"));
    std::fs::write(&source, coloured(3)).unwrap();
    let destination = folder.path().join(format!("{NAME}-redacted.pdf"));
    let mut cases = Vec::new();
    for page in 0..3 {
        cases.extend([(Stage::Render(page), Fault::Edit), (Stage::Render(page), Fault::Close)]);
        for stage in [Stage::Render(page), Stage::Encode(page), Stage::Written(page), Stage::Verify(page)] { cases.extend([(stage, Fault::Fails), (stage, Fault::Cancel)]); }
        cases.push((Stage::Verify(page), Fault::Corrupt));
    }
    cases.extend([Fault::Fails, Fault::Cancel, Fault::Edit, Fault::Close, Fault::Corrupt].map(|fault| (Stage::Publish, fault)));
    for (stage, fault) in cases {
        let document = tauri::async_runtime::block_on(service.open(source.clone())).unwrap();
        let control = Arc::new(Control::new());
        let reached = std::cell::Cell::new(false);
        let at = |now: Stage| {
            if now != stage { return Ok(()); }
            reached.set(true);
            let part = std::fs::read_dir(&root).unwrap().flatten().map(|entry| entry.path()).find(|path| path.is_dir()).unwrap();
            let names = std::fs::read_dir(&part).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
            assert_eq!(names, ["output.part"], "the job folder holds the part file and nothing else");
            let bytes = std::fs::read(part.join("output.part")).unwrap();
            assert!(!bytes.windows(NAME.len()).any(|window| window == NAME.as_bytes()));
            match fault {
                Fault::Fails => return Err("Injected failure.".into()),
                Fault::Cancel => assert!(control.cancel()),
                Fault::Edit => { tauri::async_runtime::block_on(service.edit(document.id, PageEdit::Rotate { pages: vec![1], clockwise: true }, 0)).unwrap(); }
                Fault::Close => tauri::async_runtime::block_on(service.close(document.id)).unwrap(),
                Fault::Corrupt => {
                    // One bit inside the last page's picture data.
                    let mut bytes = bytes;
                    let at = bytes.windows(7).rposition(|window| window == b"/Width ").unwrap();
                    let at = at + bytes[at..].windows(8).position(|window| window == b"\nstream\n").unwrap() + 12;
                    bytes[at] ^= 1;
                    std::fs::write(part.join("output.part"), bytes).unwrap();
                }
            }
            Ok(())
        };
        let result = run(&service, &root, request(&document, marks(&[(0, rect(1.0, 1.0, 9.0, 9.0)), (2, rect(5.0, 5.0, 9.0, 9.0))]), &destination), &control, &at);
        let error = result.err().unwrap_or_else(|| panic!("{stage:?} {fault:?} still saved a copy"));
        assert!(reached.get(), "{stage:?} {fault:?} was never reached: {error}");
        let expected = match fault { Fault::Fails => "Injected", Fault::Cancel => "cancelled", Fault::Edit => "Document changed", Fault::Close => "closed", Fault::Corrupt if stage == Stage::Publish => "changed after it was checked", Fault::Corrupt => "final check" };
        assert!(error.contains(expected), "{stage:?} {fault:?}: {error}");
        assert!(!error.contains("Smith") && !error.contains(':') || fault == Fault::Corrupt && !error.contains("Smith"), "{stage:?} {fault:?} names the document: {error}");
        assert!(!destination.exists(), "{stage:?} {fault:?} left a copy");
        assert_empty(&root);
        let _ = tauri::async_runtime::block_on(service.close(document.id));
    }
    // The same job without a fault still works afterwards.
    let document = tauri::async_runtime::block_on(service.open(source)).unwrap();
    run(&service, &root, request(&document, marks(&[(1, rect(1.0, 1.0, 9.0, 9.0))]), &destination), &Arc::new(Control::new()), NO_FAULT).unwrap();
    assert_empty(&root);
}

// R1-12: the finished file never replaces or shadows anything.

#[test]
fn a_copy_never_takes_the_name_of_an_existing_or_open_file() {
    let folder = tempfile::tempdir().unwrap();
    let app_data = tempfile::tempdir().unwrap();
    let root = app_data.path().join(ROOT_NAME);
    let service = service();
    let document = open_bytes(&service, folder.path(), "source.pdf", &coloured(2));
    let other = open_bytes(&service, folder.path(), "other.pdf", &coloured(1));
    let mark = || marks(&[(0, rect(1.0, 1.0, 9.0, 9.0))]);
    let attempt = |destination: &Path, at: &dyn Fn(Stage) -> Result<(), String>| run(&service, &root, request(&document, mark(), destination), &Arc::new(Control::new()), at).err();
    let source = folder.path().join("source.pdf");
    assert!(attempt(&source, NO_FAULT).unwrap().contains("already exists"));
    assert_eq!(std::fs::read(&source).unwrap(), coloured(2), "the source is untouched");
    // Another tab's file that was deleted on disk still may not be replaced, whatever its letter case.
    std::fs::remove_file(folder.path().join("other.pdf")).unwrap();
    assert!(attempt(&folder.path().join("OTHER.pdf"), NO_FAULT).unwrap().contains("open in PDF Workstation"));
    tauri::async_runtime::block_on(service.close(other.id)).unwrap();
    // A file that appears while the job runs is kept.
    let late = folder.path().join("late.pdf");
    let error = attempt(&late, &|stage| { if stage == Stage::Publish { std::fs::write(&late, b"mine").unwrap(); } Ok(()) }).unwrap();
    assert!(error.contains("already exists"), "{error}");
    assert_eq!(std::fs::read(&late).unwrap(), b"mine");
    assert!(attempt(&folder.path().join("copy.txt"), NO_FAULT).is_some());
    assert!(attempt(&folder.path().join("missing/copy.pdf"), NO_FAULT).is_some());
    assert!(attempt(Path::new("copy.pdf"), NO_FAULT).is_some());
    assert!(attempt(&app_data.path().join("copy.pdf"), NO_FAULT).unwrap().contains("own data folder"));
    assert_empty(&root);
    // Once the file has its name, a cancel comes too late and says so.
    let control = Arc::new(Control::new());
    let saved = run(&service, &root, request(&document, mark(), &folder.path().join("done.pdf")), &control, NO_FAULT).unwrap();
    assert!(!control.cancel() && Path::new(&saved.path).exists());
    assert_eq!(control.progress(), Progress { phase: Phase::Saving, pages_done: 2, page_count: 2, bytes_written: control.progress().bytes_written, projected_bytes: control.progress().projected_bytes });
    assert!(control.progress().projected_bytes.is_some());
}

#[test]
fn one_job_at_a_time_and_cancel_reaches_it() {
    let folder = tempfile::tempdir().unwrap();
    let jobs = RedactionJobs::new(folder.path().join(ROOT_NAME), folder.path().to_path_buf());
    assert!(jobs.progress().is_none() && !jobs.cancel());
    let active = jobs.begin().unwrap();
    assert!(jobs.begin().is_err());
    assert_eq!(jobs.progress().unwrap().phase, Phase::Pages);
    assert!(jobs.cancel() && active.control.check().is_err() && active.control.commit().is_err());
    drop(active);
    assert!(jobs.begin().is_ok());
}

// R1-4: the reason for a failed save never names where the copy was going.

#[test]
fn a_failed_save_to_another_drive_does_not_show_the_destination_folder() {
    let folder = tempfile::tempdir().unwrap();
    let app_data = tempfile::tempdir().unwrap();
    let root = app_data.path().join(ROOT_NAME);
    let service = service();
    let document = open_bytes(&service, folder.path(), "source.pdf", &coloured(2));
    let secret = folder.path().join("Smith divorce");
    std::fs::create_dir(&secret).unwrap();
    // The `\\?\` form of a path counts as another drive, so this takes the cross-drive route on one disk.
    let destination = secret.canonicalize().unwrap().join("copy.pdf");
    let leave = |stage: Stage| { if stage == Stage::Publish { std::fs::remove_dir(&secret).unwrap(); } Ok(()) };
    let error = run(&service, &root, request(&document, marks(&[(0, rect(1.0, 1.0, 9.0, 9.0))]), &destination), &Arc::new(Control::new()), &leave).err().unwrap();
    assert!(error.starts_with("Could not write the redacted copy.") && error.ends_with("Nothing was saved."), "{error}");
    assert!(!error.contains("Smith") && !error.contains(".tmp") && !error.contains('\\'), "{error}");
    assert_empty(&root);
    // The error underneath does name the folder, so the route tested is the one that could show it.
    let finished = folder.path().join("finished.pdf");
    std::fs::write(&finished, b"x").unwrap();
    match crate::searchable_pdf_stream::publish_noclobber(&finished, &destination, || Ok(())) {
        Err(StreamError::Io(detail)) => assert!(detail.contains("Smith divorce"), "{detail}"),
        other => panic!("expected a write error, got {other:?}"),
    }
}

// R1-3: a crash leaves nothing to resume and nothing to find.

const CRASH_CHILD: &str = "PDW_REDACTION_CRASH_CHILD";
const CRASH_TEST: &str = "redaction_job::tests::a_killed_job_is_never_offered_again_and_its_folder_goes_at_the_next_start";

#[test]
fn a_killed_job_is_never_offered_again_and_its_folder_goes_at_the_next_start() {
    if let Some(folder) = std::env::var_os(CRASH_CHILD).map(PathBuf::from) {
        let service = service();
        let document = tauri::async_runtime::block_on(service.open(folder.join("source.pdf"))).unwrap();
        let _ = run(&service, &folder.join("app").join(ROOT_NAME), request(&document, marks(&[(0, rect(1.0, 1.0, 9.0, 9.0))]), &folder.join("copy.pdf")), &Arc::new(Control::new()), &|stage| {
            if stage == Stage::Written(1) { std::fs::write(folder.join("ready"), b"").unwrap(); loop { std::thread::sleep(std::time::Duration::from_secs(1)); } }
            Ok(())
        });
        unreachable!("the parent kills this process");
    }
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("source.pdf"), coloured(3)).unwrap();
    let mut child = crate::child_job::test_spawn(std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", CRASH_TEST, "--test-threads=1"]).env(CRASH_CHILD, folder.path()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())).unwrap();
    let started = std::time::Instant::now();
    while !folder.path().join("ready").exists() {
        assert!(child.try_wait().unwrap().is_none() && started.elapsed().as_secs() < 120, "the child job did not start");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let root = folder.path().join("app").join(ROOT_NAME);
    let folders = || std::fs::read_dir(&root).unwrap().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect::<Vec<_>>();
    sweep(&root);
    assert_eq!(folders().len(), 1, "another window of the app must not remove a running job");
    child.kill().unwrap();
    child.wait().unwrap();
    let left = folders();
    assert_eq!(left.len(), 1, "a killed job leaves its folder until the next start");
    assert_eq!(std::fs::read_dir(&left[0]).unwrap().count(), 1);
    assert!(std::fs::read(left[0].join("output.part")).unwrap().starts_with(b"%PDW-PARTIAL"), "the leftover does not open as a PDF");
    assert!(crate::large_ocr_job::unfinished_jobs(&root).is_empty(), "nothing to resume");
    assert_ne!(ROOT_NAME, "ocr-jobs");
    RedactionJobs::new(root.clone(), root.clone());
    assert_empty(&root);
    assert!(!folder.path().join("copy.pdf").exists());
}

#[test]
fn startup_removes_only_what_a_redaction_job_can_have_left() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join(ROOT_NAME);
    let outside = folder.path().join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    let job = |digit: &str, target: &Path| { let path = root.join(digit.repeat(24)); std::fs::create_dir_all(&path).unwrap(); std::fs::write(path.join(PUBLISH_TEMP_MARKER), target.as_os_str().as_encoded_bytes()).unwrap(); path };
    let temporary = outside.join(".tmpAb12Cd");
    let kept = [outside.join(".tmpAb12Cd.pdf"), outside.join("report.pdf"), outside.join(".tmpAb1")];
    std::fs::write(&temporary, b"x").unwrap();
    for file in &kept { std::fs::write(file, b"x").unwrap(); }
    let mut jobs = vec![job("a", &temporary)];
    for (digit, file) in ["b", "c", "d"].iter().zip(&kept) { jobs.push(job(digit, file)); }
    let foreign = root.join("notes");
    std::fs::create_dir_all(&foreign).unwrap();
    sweep(&root);
    assert!(!temporary.exists(), "the temporary copy of an interrupted save goes");
    assert!(kept.iter().all(|file| file.exists()), "no other file is removed");
    assert!(jobs.iter().all(|path| !path.exists()) && foreign.exists());
}

// The writer on its own.

fn sample_page(index: u32) -> (RedactionPage, BlackedPage) {
    // Page 1 is black and white, page 2 gray, page 3 colour; page 4 is too small to be worth compressing.
    let (width, height) = if index % 4 == 3 { (3, 2) } else { (41 + index % 4, 30) };
    let page = RedactionPage { page_width: width as f32 / 2.0, page_height: height as f32 / 2.0, image_width: width, image_height: height, marks: vec![rect(0.5 + index as f32 % 3.0 * 0.25, 0.25, 0.5, 0.5)] };
    let blacked = render_blacked(&page, || Ok((0..width * height).flat_map(|at| {
        let value = (at * 7 + index * 13) as u8 | 1;
        match index % 4 { 0 => [if at % 5 == index / 4 % 5 { 0 } else { 255 }; 3], 1 => [value; 3], _ => [value, value ^ 0x5a, 255 - value] }
    }).collect())).unwrap();
    (page, blacked)
}

pub(crate) fn expectation(page: &RedactionPage, blacked: &BlackedPage) -> ExpectedPage {
    ExpectedPage { page_width: page.page_width, page_height: page.page_height, image_width: page.image_width, image_height: page.image_height, marks: page.marks.iter().map(|mark| [mark.x, mark.y, mark.width, mark.height]).collect(), pixels_sha256: blacked.pixels_sha256(), words: Vec::new() }
}

fn write_sample(folder: &Path, pages: u32) -> (PathBuf, Vec<ExpectedPage>) {
    let mut writer = ImageOnlyWriter::create(folder, pages, u64::MAX).unwrap();
    let expected = (0..pages).map(|index| { let (page, blacked) = sample_page(index); writer.append(index, &blacked).unwrap(); expectation(&page, &blacked) }).collect();
    (writer.finish().unwrap(), expected)
}

#[test]
fn the_image_only_writer_refuses_wrong_order_missing_pages_and_everything_after_an_error() {
    let page = |index| sample_page(index).1;
    let folder = || tempfile::tempdir().unwrap();
    let first = folder();
    let mut writer = ImageOnlyWriter::create(first.path(), 2, u64::MAX).unwrap();
    assert!(writer.append(1, &page(1)).is_err(), "out of order");
    assert!(writer.append(0, &page(0)).is_err(), "nothing after an error");
    assert!(writer.finish().is_err());
    let second = folder();
    let mut writer = ImageOnlyWriter::create(second.path(), 2, u64::MAX).unwrap();
    writer.append(0, &page(0)).unwrap();
    assert!(writer.finish().is_err(), "a page is missing");
    assert!(std::fs::read(second.path().join("output.part")).unwrap().starts_with(b"%PDW-PARTIAL"));
    for count in [1, 2, 128, 129, 300] {
        let whole = folder();
        let (path, expected) = write_sample(whole.path(), count);
        let size = std::fs::metadata(&path).unwrap().len();
        assert_eq!(verify_file(&path, &expected, |_| Ok(())).unwrap().bytes, size);
        // One byte less room fails on some page or at the end, never with a finished file.
        let tight = folder();
        let mut writer = ImageOnlyWriter::create(tight.path(), count, size - 1).unwrap();
        let mut result = Ok(());
        for index in 0..count { result = writer.append(index, &page(index)); if result.is_err() { break; } }
        assert!(matches!(result, Err(StreamError::SizeLimit)), "the room for the page tree and xref is kept free");
    }
}

// R1-11: the verifier, one mutation per rule.

pub(crate) type Objects = Vec<(u32, Vec<u8>)>;

/// The file's objects in file order, bodies without `n 0 obj` and `endobj`.
pub(crate) fn take_apart(bytes: &[u8]) -> Objects {
    let mut at = 16;
    let mut objects = Vec::new();
    let find = |from: usize, needle: &[u8]| from + bytes[from..].windows(needle.len()).position(|window| window == needle).unwrap();
    while !bytes[at..].starts_with(b"xref\n") {
        let line = find(at, b" 0 obj\n");
        let id = std::str::from_utf8(&bytes[at..line]).unwrap().parse().unwrap();
        let start = line + 7;
        let head = find(start, b"\n");
        let end = if bytes[head + 1..].starts_with(b"stream\n") {
            let text = std::str::from_utf8(&bytes[start..head]).unwrap();
            let length: usize = text.rsplit("/Length ").next().unwrap().split(' ').next().unwrap().parse().unwrap();
            head + 1 + 7 + length + "\nendstream".len()
        } else { head };
        objects.push((id, bytes[start..end].to_vec()));
        at = end + "\nendobj\n".len();
    }
    objects
}

pub(crate) fn put_together(objects: &Objects, trailer: &str) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n\n".to_vec();
    let mut offsets = std::collections::BTreeMap::new();
    for (id, body) in objects {
        offsets.insert(*id, bytes.len());
        bytes.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        bytes.extend_from_slice(body);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let start = bytes.len();
    bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f\r\n", objects.len() + 1).as_bytes());
    for offset in offsets.values() { bytes.extend_from_slice(format!("{offset:010} 00000 n\r\n").as_bytes()); }
    bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R{trailer} >>\nstartxref\n{start}\n%%EOF\n", objects.len() + 1).as_bytes());
    bytes
}

pub(crate) fn stream_body(entries: &str, data: &[u8]) -> Vec<u8> {
    let mut body = format!("<<{entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    body.extend_from_slice(data);
    body.extend_from_slice(b"\nendstream");
    body
}

pub(crate) fn deflated(data: &[u8], level: flate2::Compression) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), level);
    std::io::Write::write_all(&mut encoder, data).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn the_verifier_accepts_the_writers_file_and_refuses_every_mutation() {
    let folder = tempfile::tempdir().unwrap();
    let (path, expected) = write_sample(folder.path(), 4);
    let good = std::fs::read(&path).unwrap();
    let objects = take_apart(&good);
    assert_eq!(put_together(&objects, ""), good, "the test's own assembler reproduces the file");
    let scratch = folder.path().join("mutated.pdf");
    let check = |bytes: &[u8], expected: &[ExpectedPage]| { std::fs::write(&scratch, bytes).unwrap(); verify_file(&scratch, expected, |_| Ok(())) };
    let whole = check(&good, &expected).unwrap();
    assert_eq!((whole.bytes, whole.sha256), (good.len() as u64, crate::searchable_pdf_stream::sha256(&good)));
    let refuse = |name: &str, bytes: Vec<u8>, why: &str| {
        assert_ne!(bytes, good, "{name}: the mutation changed nothing");
        let error = check(&bytes, &expected).expect_err(name);
        assert!(error.contains(why), "{name}: refused for another reason: {error}");
    };
    // Changes one object's text and rebuilds a file whose offsets are all right.
    let edited = |id: u32, from: &str, to: &str| {
        let mut objects = objects.clone();
        let body = &mut objects.iter_mut().find(|(other, _)| *other == id).unwrap().1;
        let at = body.windows(from.len()).position(|window| window == from.as_bytes()).unwrap_or_else(|| panic!("{from} is not in object {id}"));
        body.splice(at..at + from.len(), to.bytes());
        put_together(&objects, "")
    };
    let replaced = |id: u32, body: Vec<u8>| { let mut objects = objects.clone(); objects.iter_mut().find(|(other, _)| *other == id).unwrap().1 = body; put_together(&objects, "") };
    let with_object = |body: &str| { let mut objects = objects.clone(); objects.push((objects.len() as u32 + 1, body.as_bytes().to_vec())); put_together(&objects, "") };

    // Bytes: everything belongs to one object, header, xref or trailer.
    refuse("header", [b"%PDF-1.6".as_slice(), &good[8..]].concat(), "header");
    let second = good.windows(8).position(|window| window == b"\n4 0 obj").unwrap() + 1;
    refuse("stray bytes between objects", [&good[..second], b"SECRET\n", &good[second..]].concat(), "between objects");
    refuse("comment between objects", [&good[..second], b"% note\n", &good[second..]].concat(), "between objects");
    refuse("bytes after the end", [good.as_slice(), b"SECRET"].concat(), "after the end");
    refuse("a second revision", [good.as_slice(), &good[good.len() - 200..]].concat(), "after the end");
    refuse("cut short", good[..good.len() - 1].to_vec(), "end");
    let xref = good.windows(5).rposition(|window| window == b"xref\n" ).map(|at| if good[at - 1] == b't' { good[..at - 5].windows(5).rposition(|window| window == b"xref\n").unwrap() } else { at }).unwrap();
    let mut wrong_offset = good.clone(); let digit = xref + 5 + 5 + 19 + 9; wrong_offset[digit] ^= 1;
    refuse("wrong offset", wrong_offset, "xref");
    refuse("extra object", with_object("<< /Type /Extra >>"), "is not used");
    refuse("font object", with_object("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"), "is not used");
    refuse("a string", with_object("<< /Note (SECRET) >>"), "plain dictionary");
    refuse("a comment inside an object", edited(1, "/Type /Catalog", "/Type  /Catalog"), "plain dictionary");
    refuse("bytes after a dictionary", edited(1, ">>", ">> SECRET"), "plain dictionary");

    // Trailer and catalog.
    refuse("/Info", put_together(&objects, " /Info 1 0 R"), "trailer");
    refuse("/ID", put_together(&objects, " /ID 1"), "trailer");
    refuse("catalog entry", edited(1, "/Pages 2 0 R", "/Pages 2 0 R /Metadata 3 0 R"), "unexpected entries");

    // Page tree and pages.
    refuse("page count", edited(2, "/Count 4", "/Count 3"), "page count");
    let node = 3 + 3 * 4;
    refuse("page order", edited(node, "5 0 R 8 0 R", "8 0 R 5 0 R"), "page 1");
    refuse("a page twice", edited(node, "5 0 R 8 0 R", "5 0 R 5 0 R"), "used twice");
    refuse("wrong parent", edited(5, &format!("/Parent {node} 0 R"), "/Parent 2 0 R"), "parent");
    refuse("page size", edited(5, "/MediaBox [0 0 20.5 15]", "/MediaBox [0 0 20.5 16]"), "page size");
    refuse("page origin", edited(5, "/MediaBox [0 0 20.5 15]", "/MediaBox [1 0 20.5 15]"), "page size");
    refuse("annotation", edited(5, "/Contents 4 0 R", "/Contents 4 0 R /Annots [1 0 R]"), "unexpected entries");
    refuse("page font", edited(5, "/XObject << /Image 3 0 R >>", "/XObject << /Image 3 0 R >> /Font << /F 1 0 R >>"), "unexpected entries");
    refuse("another page's picture", edited(5, "/Image 3 0 R", "/Image 6 0 R"), "page 1");
    let content = "q\n20.5 0 0 15 0 0 cm\n/Image Do\nQ\n";
    refuse("text in the content", replaced(4, stream_body("", format!("{content}BT ET\n").as_bytes())), "something other");
    refuse("no picture drawn", replaced(4, stream_body("", b"q\n20.5 0 0 15 0 0 cm\nQ\n")), "something other");
    refuse("compressed content", replaced(4, stream_body(" /Filter /FlateDecode", &deflated(content.as_bytes(), flate2::Compression::best()))), "unexpected entries");

    // Pictures.
    let body = |id: u32| objects.iter().find(|(other, _)| *other == id).unwrap().1.clone();
    let split = |id: u32| { let body = body(id); let at = body.windows(8).position(|window| window == b"\nstream\n").unwrap(); let entries = String::from_utf8(body[..at].to_vec()).unwrap(); (entries[2..entries.find(" /Length").unwrap()].to_owned(), body[at + 8..body.len() - 10].to_vec()) };
    let inflate = |data: &[u8]| { let mut out = Vec::new(); std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(data), &mut out).unwrap(); out };
    refuse("picture entry", edited(3, "/Width 41", "/Interpolate 1 /Width 41"), "unexpected entries");
    refuse("picture mask", edited(3, " /Filter", " /SMask 6 0 R /Filter"), "unexpected entries");
    refuse("picture size", edited(3, "/Width 41", "/Width 40"), "plan's size");
    let (entries, data) = split(6);
    let rows = inflate(&data);
    refuse("other compression", replaced(6, stream_body(&entries, &deflated(&rows, flate2::Compression::fast()))), "same bytes");
    refuse("bytes after the compressed data", replaced(6, stream_body(&entries, &[data.as_slice(), b"SECRET"].concat())), "same bytes");
    refuse("extra rows", replaced(6, stream_body(&entries, &deflated(&[rows.as_slice(), &[2; 43]].concat(), flate2::Compression::best()))), "wrong length");
    let mut other_filter = rows.clone(); other_filter[0] = 0;
    refuse("row filter", replaced(6, stream_body(&entries, &deflated(&other_filter, flate2::Compression::best()))), "row filter");
    let mut pixel = rows.clone(); let last = pixel.len() - 1; pixel[last] ^= 0x10;
    refuse("one changed pixel outside the marks", replaced(6, stream_body(&entries, &deflated(&pixel, flate2::Compression::best()))), "not this page's");
    let (entries, data) = split(3);
    let mut padding = inflate(&data); padding[6] ^= 1;
    refuse("bits outside the picture", replaced(3, stream_body(&entries, &deflated(&padding, flate2::Compression::best()))), "outside the page");
    let (entries, data) = split(12);
    assert!(!entries.contains("/Filter"), "page 4 is stored without compression");
    let compressed = deflated(&{ let mut rows = vec![2]; rows.extend(&data[..9]); rows.push(2); rows.extend(data[9..].iter().zip(&data[..9]).map(|(now, above)| now.wrapping_sub(*above))); rows }, flate2::Compression::best());
    refuse("compression that saves nothing", replaced(12, stream_body(&format!("{entries} /Filter /FlateDecode /DecodeParms << /Predictor 12 /Colors 3 /BitsPerComponent 8 /Columns 3 >>"), &compressed)), "same bytes");

    // One non-black pixel in a mark: the writer is given a page whose blacking missed it, and the plan's own hash
    // agrees with those pixels, so only the check of the marks can notice.
    let page = white_page(30, 20, vec![rect(4.0, 5.0, 10.0, 6.0)]);
    for (x, y) in [(4, 5), (13, 10), (9, 7)] {
        let hole = [rect(4.0, 5.0, 10.0, y as f32 - 5.0), rect(4.0, y as f32 + 1.0, 10.0, 10.0 - y as f32), rect(4.0, y as f32, x as f32 - 4.0, 1.0), rect(x as f32 + 1.0, y as f32, 13.0 - x as f32, 1.0)];
        let missed = white_page(30, 20, hole.into_iter().filter(|mark| mark.width > 0.0 && mark.height > 0.0).collect());
        let blacked = render_blacked(&missed, || Ok(vec![200; 1_800])).unwrap();
        let folder = tempfile::tempdir().unwrap();
        let mut writer = ImageOnlyWriter::create(folder.path(), 1, u64::MAX).unwrap();
        writer.append(0, &blacked).unwrap();
        let file = writer.finish().unwrap();
        verify_file(&file, &[expectation(&missed, &blacked)], |_| Ok(())).unwrap();
        let error = verify_file(&file, &[ExpectedPage { pixels_sha256: blacked.pixels_sha256(), ..expectation(&page, &blacked) }], |_| Ok(())).unwrap_err();
        assert!(error.contains("not completely black"), "{error}");
    }
    // Two pages of the same size swapped, with their objects rebuilt so that only the pictures differ.
    let folder = tempfile::tempdir().unwrap();
    let mut writer = ImageOnlyWriter::create(folder.path(), 2, u64::MAX).unwrap();
    let pages = [100, 200].map(|value| { let page = white_page(30, 20, Vec::new()); let blacked = render_blacked(&page, || Ok(vec![value; 1_800])).unwrap(); (page, blacked) });
    for (index, at) in [1, 0].into_iter().enumerate() { writer.append(index as u32, &pages[at].1).unwrap(); }
    let file = writer.finish().unwrap();
    let error = verify_file(&file, &pages.iter().map(|(page, blacked)| expectation(page, blacked)).collect::<Vec<_>>(), |_| Ok(())).unwrap_err();
    assert!(error.contains("page 1: the pixels are not this page's"), "{error}");
    // Fewer or more pages than planned.
    let mut fewer = (0..3).map(|index| { let (page, blacked) = sample_page(index); expectation(&page, &blacked) }).collect::<Vec<_>>();
    assert!(check(&good, &fewer).unwrap_err().contains("page count"));
    let (page, blacked) = sample_page(3); fewer.push(expectation(&page, &blacked)); fewer.push(expectation(&page, &blacked));
    assert!(check(&good, &fewer).unwrap_err().contains("page count"));
}

#[test]
fn the_verifier_shares_no_code_with_the_writer_or_the_blacking_step() {
    let verifier = include_str!("redaction_verify.rs");
    let code = verifier.lines().filter(|line| !line.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
    assert!(!code.contains("crate::") && !code.contains("super::"), "the verifier must not call the code it checks");
}

// R1-6: memory. Measurements, run alone in release.

#[repr(C)]
#[derive(Default)]
struct MemoryCounters { size: u32, faults: u32, sizes: [usize; 6], private: usize, peak_private: usize }

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32GetProcessMemoryInfo(process: isize, counters: *mut MemoryCounters, size: u32) -> i32;
}

fn private_bytes() -> usize {
    let mut counters = MemoryCounters { size: std::mem::size_of::<MemoryCounters>() as u32, ..Default::default() };
    assert!(unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.size) } != 0);
    counters.private
}

/// `cargo test --release --bin pdf-workstation redaction_private_bytes -- --ignored --nocapture --test-threads=1`
#[test]
#[ignore = "measurement: run alone in release"]
fn redaction_private_bytes_stay_flat_over_98_and_1500_pages() {
    let folder = tempfile::tempdir().unwrap();
    let app_data = tempfile::tempdir().unwrap();
    let service = service();
    for name in ["synthetic-scan-98.pdf", "synthetic-text-1500.pdf"] {
        let document = tauri::async_runtime::block_on(service.open(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../test-corpus").join(name))).unwrap();
        let pages = document.pages.len() as u32;
        let samples = std::cell::RefCell::new(Vec::new());
        let started = std::time::Instant::now();
        let checked = std::cell::Cell::new(None);
        let all = (0..pages).map(|page| PageMarks { page, rectangles: vec![rect(40.0, 40.0, 200.0, 30.0)] }).collect();
        let at = |stage| { match stage { Stage::Written(page) => samples.borrow_mut().push((page, private_bytes())), Stage::Verify(0) => checked.set(Some(started.elapsed())), Stage::Verify(_) => samples.borrow_mut().push((pages, private_bytes())), _ => {} } Ok(()) };
        let output = folder.path().join(name);
        let saved = run(&service, &app_data.path().join(ROOT_NAME), request(&document, all, &output), &Arc::new(Control::new()), &at).unwrap();
        let samples = samples.into_inner();
        let early = samples.iter().find(|(page, _)| *page >= 20).unwrap().1;
        let peak = samples.iter().map(|sample| sample.1).max().unwrap();
        println!("{name}: pages={pages} output={} written={:.1}s total={:.1}s private_at_20={early} private_peak={peak}", std::fs::metadata(&output).unwrap().len(), checked.get().unwrap().as_secs_f64(), started.elapsed().as_secs_f64());
        assert!(peak.saturating_sub(early) <= 64 * 1024 * 1024, "private bytes grew by {}", peak - early);
        for id in [saved.document.id, document.id] { tauri::async_runtime::block_on(service.close(id)).unwrap(); }
    }
}
