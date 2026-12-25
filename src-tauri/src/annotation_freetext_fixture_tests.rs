//! P2-8: the `freetext.pdf` interchange fixture and the PDFium render evidence for the real font metrics. Synthetic
//! content only. The fixture is read by pdf.js (`scripts/pdfjs-annotations.test.ts`) and qpdf (`qpdf_check.rs`).
use super::*;
use super::tests::{move_foreign_freetext, restyle_foreign_freetext, retext_foreign_freetext};
use crate::annotation_freetext::StandardFont;
use std::path::PathBuf;

const NOW: &str = "D:20261224120000Z";

fn root() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn fixture_path() -> PathBuf { root().join("tests/fixtures/annotations/freetext.pdf") }

/// One fixture box: its label, `/Rect`, `/DA`, `/Q`, `/Rotate`, whether it keeps the light yellow fill, the text a
/// text edit writes, and whether that text overflows.
struct Case { label: &'static str, rect: [i64; 4], da: &'static str, align: i64, rotate: i64, fill: bool, text: &'static str, overflow: bool }

const CASES: &[Case] = &[
    Case { label: "left, wrapped", rect: [50, 700, 250, 750], da: "0 g /Helv 12 Tf", align: 0, rotate: 0, fill: true, text: "\u{c9}tude caf\u{e9} \u{2014} \u{201c}one half\u{201d} of the minerals\nto the heirs", overflow: false },
    Case { label: "centred", rect: [300, 700, 500, 750], da: "0 0 1 rg /Times-Roman 14 Tf", align: 1, rotate: 0, fill: false, text: "Centred line of text\nshort", overflow: false },
    Case { label: "right", rect: [50, 600, 250, 660], da: "0.5 g /Cour 10 Tf", align: 2, rotate: 0, fill: false, text: "Right aligned (Courier)\n100.25", overflow: false },
    Case { label: "italic, leaning", rect: [300, 600, 500, 660], da: "1 0 0 rg /TiIt 24 Tf", align: 0, rotate: 0, fill: false, text: "fjord of half", overflow: false },
    Case { label: "turned 90", rect: [50, 380, 110, 560], da: "0 g /HeBo 12 Tf", align: 0, rotate: 90, fill: false, text: "Turned by ninety\nsecond", overflow: false },
    Case { label: "turned 180", rect: [150, 500, 330, 560], da: "0 g /HeBo 12 Tf", align: 0, rotate: 180, fill: false, text: "Turned by half\nsecond", overflow: false },
    Case { label: "turned 270", rect: [380, 380, 440, 560], da: "0 g /HeBo 12 Tf", align: 0, rotate: 270, fill: false, text: "Turned by three\nsecond", overflow: false },
    Case { label: "overflowing", rect: [150, 400, 330, 440], da: "0 g /Helv 12 Tf", align: 0, rotate: 0, fill: true, text: "This text is longer than its box, so its last lines are cut; the box keeps its size and the text keeps its size too.", overflow: true },
];

/// The fixture: one text box per case, made by another app (`foreign_freetext`) and then given its text by
/// `retext_foreign_freetext` with the compiled-in metrics; then the overflowing box recoloured; then an untouched box
/// moved down by 200, which keeps the other app's appearance. Not written through the editor.
fn freetext_fixture() -> (Document, Vec<ObjectId>) {
    let (mut document, base, _) = tests::foreign_freetext(|_, _| {});
    let page = document.get_pages()[&1];
    let template = document.get_dictionary(base).unwrap().clone();
    let mut ids = Vec::new();
    for case in CASES {
        let mut freetext = template.clone();
        freetext.set("Rect", case.rect.map(Object::from).to_vec());
        freetext.set("DA", Object::string_literal(case.da));
        freetext.set("Q", case.align);
        if case.rotate != 0 { freetext.set("Rotate", case.rotate); }
        if !case.fill { freetext.remove(b"C"); }
        for key in [b"DS".as_slice(), b"StructParent"] { freetext.remove(key); }
        freetext.set("NM", Object::string_literal(case.label));
        let id = document.add_object(freetext);
        assert_eq!(retext_foreign_freetext(&mut document, id, case.text, NOW).unwrap(), case.overflow, "{}", case.label);
        ids.push(id);
    }
    let red = FreeTextStyle { text_colour: Some(vec![1.0, 0.0, 0.0]), ..FreeTextStyle::default() };
    assert!(restyle_foreign_freetext(&mut document, ids[7], &red, NOW).unwrap(), "the recoloured box still overflows");
    move_foreign_freetext(&mut document, base, 0.0, -200.0, NOW).unwrap();
    let annots = ids.iter().copied().chain([base]).map(Object::from).collect::<Vec<_>>();
    document.get_dictionary_mut(page).unwrap().set("Annots", annots);
    document.prune_objects();
    (document, ids)
}

fn saved(document: &Document) -> Vec<u8> { let mut bytes = Vec::new(); document.clone().save_to(&mut bytes).unwrap(); bytes }

#[test]
#[ignore = "writes the committed FreeText fixture: set SM3_WRITE_FIXTURES=1"]
fn write_freetext_fixture() {
    if std::env::var_os("SM3_WRITE_FIXTURES").is_none() { return; }
    std::fs::write(fixture_path(), saved(&freetext_fixture().0)).unwrap();
}

/// The committed fixture is exactly a fresh build, and every box in it passes the strict read again with the text it
/// was given.
#[test]
fn committed_freetext_fixture_reads_back_as_built() {
    let bytes = std::fs::read(fixture_path()).unwrap();
    assert!(saved(&freetext_fixture().0) == bytes, "the committed freetext.pdf is exactly a fresh build: a metrics, generator or patch change must refresh it (SM3_WRITE_FIXTURES=1)");
    let document = Document::load_mem(&bytes).unwrap();
    let page = document.get_pages()[&1];
    let annots = document.get_dictionary(page).unwrap().get(b"Annots").unwrap().as_array().unwrap().iter().map(|entry| document.get_dictionary(entry.as_reference().unwrap()).unwrap().clone()).collect::<Vec<_>>();
    assert_eq!(annots.len(), CASES.len() + 1);
    for (annotation, case) in annots.iter().zip(CASES) {
        let read = read_foreign_freetext(&document, annotation).unwrap().edit.unwrap();
        assert_eq!((read.text.as_str(), read.align.q(), read.rotation.degrees()), (case.text, case.align, case.rotate), "{}", case.label);
    }
    let moved = annots.last().unwrap();
    assert_eq!(read_foreign_freetext(&document, moved).unwrap().rect, CropBox { left: 100.0, bottom: 300.0, right: 300.0, top: 360.0 });
    let stream = moved.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
    assert!(document.get_object(stream).unwrap().as_stream().unwrap().content.starts_with(b"BT /Helv"), "a move keeps the other app's appearance");
}

fn appearance(document: &Document, id: ObjectId) -> (ObjectId, Dictionary, String) {
    let stream = document.get_dictionary(id).unwrap().get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
    let form = document.get_object(stream).unwrap().as_stream().unwrap();
    (stream, form.dict.clone(), String::from_utf8(form.content.clone()).unwrap())
}

fn union(a: Option<CropBox>, b: CropBox) -> Option<CropBox> {
    Some(a.map_or(b, |a| CropBox { left: a.left.min(b.left), bottom: a.bottom.min(b.bottom), right: a.right.max(b.right), top: a.top.max(b.top) }))
}

/// Where the metrics say the ink of `id`'s appearance lies on the page, read back from its `Td` and `Tj` operators
/// and its `/Matrix`, and without the clip.
fn predicted_ink(document: &Document, id: ObjectId, font: StandardFont, size: f32) -> CropBox {
    let metrics = standard_metrics(font).unwrap();
    let (_, form, content) = appearance(document, id);
    let matrix = form.get(b"Matrix").map(|value| value.as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>()).unwrap_or(vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let (mut x, mut y, mut ink) = (0.0f32, 0.0f32, None);
    for line in content.lines() {
        if let Some(operands) = line.strip_suffix(" Td") {
            let (dx, dy) = operands.split_once(' ').unwrap();
            (x, y) = (x + dx.parse::<f32>().unwrap(), y + dy.parse::<f32>().unwrap());
        } else if let Some(string) = line.strip_suffix(" Tj") {
            let mut at = x;
            for index in (1..string.len() - 1).step_by(2) {
                let code = usize::from(u8::from_str_radix(&string[index..index + 2], 16).unwrap());
                let [left, bottom, right, top] = metrics.boxes[code].map(|value| f32::from(value) * size / 1000.0);
                if right > left {
                    for (px, py) in [(at + left, y + bottom), (at + right, y + top)] {
                        let (px, py) = (matrix[0] * px + matrix[2] * py + matrix[4], matrix[1] * px + matrix[3] * py + matrix[5]);
                        ink = union(ink, CropBox { left: px, bottom: py, right: px, top: py });
                    }
                }
                at += f32::from(metrics.widths[code]) * size / 1000.0;
            }
        }
    }
    ink.unwrap()
}

/// Render evidence with the compiled-in metrics, in PDFium with the viewer flags. Each case is rendered alone, and
/// its text is told from its fill by comparing with the same box emptied:
/// - no ink lies outside `/Rect`;
/// - the text's ink lies where Adobe's metrics put it, to 1 point on every side, for each alignment and rotation (1.5 for the
///   24 point italic, whose f in PDFium's substitute font passes the AFM box by 1.27);
/// - removing the clip shows ink more than 1 point outside `/Rect` exactly when the generator reported overflow
///   (PDFium draws its own substitute fonts, whose letters pass Adobe's boxes by a hair).
///
/// Then one line in each of the 12 fonts must end where the widths say. Runs in a child process so this test binary
/// binds PDFium once per process. `SM3_RENDER_DIR=<folder>` also writes the whole page as a PNG for a look by eye.
#[test]
fn freetext_with_real_metrics_renders_where_predicted_in_pdfium() {
    const CHILD: &str = "SM3_FREETEXT_RENDER_CHILD";
    const NAME: &str = "annotation_freetext_patch::fixture_tests::freetext_with_real_metrics_renders_where_predicted_in_pdfium";
    let library = root().join("resources/pdfium/bin/pdfium.dll");
    assert!(library.is_file(), "environment: PDFium missing; run scripts/setup-pdfium.ps1 first");
    if std::env::var_os(CHILD).is_none() {
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"]).env(CHILD, "1")).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("freetext-render-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        for line in stdout.lines().filter(|line| line.contains("freetext-render")) { println!("{line}"); }
        return;
    }
    use crate::pdf_engine::{EngineDocument, PageTarget, PdfEngine, RenderMode};
    const SCALE: f32 = 2.0;
    const INK: u8 = 24;
    let engine = crate::pdf_engine::InProcessEngine::bind(library).unwrap();
    let spec = crate::editor::PageSpec { source: 0, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() };
    let (w, h) = ((612.0 * SCALE) as usize, (792.0 * SCALE) as usize);
    let render = |document: &Document| -> Vec<u8> {
        let loaded = engine.load_from_vec(saved(document), None).unwrap();
        let mut buffer = vec![0u8; crate::pdf_engine::bgra_len(w as u32, h as u32).unwrap()];
        loaded.render_bgra_into(PageTarget::Planned(&spec), RenderMode::Viewer, w as u32, h as u32, &mut buffer).unwrap();
        buffer
    };
    // The box around the pixels that differ, in page space, and their number.
    let changed = |a: &[u8], b: &[u8]| -> (Option<CropBox>, usize) {
        let (mut area, mut count) = (None, 0);
        for y in 0..h { for x in 0..w {
            let at = (y * w + x) * 4;
            if (0..3).all(|channel| a[at + channel].abs_diff(b[at + channel]) <= INK) { continue; }
            count += 1;
            area = union(area, CropBox { left: x as f32 / SCALE, right: (x + 1) as f32 / SCALE, top: 792.0 - y as f32 / SCALE, bottom: 792.0 - (y + 1) as f32 / SCALE });
        } }
        (area, count)
    };
    let alone = |document: &Document, id: ObjectId| -> Document {
        let mut document = document.clone();
        let page = document.get_pages()[&1];
        document.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Reference(id)]);
        document
    };
    // The same appearance with no clip: `W` removed, and `/Rect` and `/BBox` grown together so that nothing moves.
    let unclipped = |document: &Document, id: ObjectId| -> Document {
        const MARGIN: f32 = 45.0;
        let mut document = document.clone();
        let (stream, form, content) = appearance(&document, id);
        let grown = |value: &Object| reals(&value.as_array().unwrap().iter().enumerate().map(|(index, value)| value.as_float().unwrap() + if index < 2 { -MARGIN } else { MARGIN }).collect::<Vec<_>>());
        let rect = grown(document.get_dictionary(id).unwrap().get(b"Rect").unwrap());
        document.get_dictionary_mut(id).unwrap().set("Rect", rect);
        assert_eq!(content.matches("re\nW\nn\n").count(), 1);
        let mut dict = form.clone();
        dict.set("BBox", grown(form.get(b"BBox").unwrap()));
        document.objects.insert(stream, Object::Stream(Stream::new(dict, content.replace("re\nW\nn\n", "re\nn\n").into_bytes())));
        document
    };
    let near = |actual: CropBox, expected: CropBox, by: f32| [actual.left - expected.left, actual.bottom - expected.bottom, actual.right - expected.right, actual.top - expected.top].iter().all(|difference| difference.abs() <= by);

    let (source, ids) = freetext_fixture();
    if let Some(folder) = std::env::var_os("SM3_RENDER_DIR") {
        let png = engine.load_from_vec(saved(&source), None).unwrap().render_viewer_png(&spec, w as i32).unwrap();
        std::fs::write(PathBuf::from(folder).join("freetext.png"), png.png).unwrap();
    }
    for (case, id) in CASES.iter().zip(&ids) {
        let label = case.label;
        let page = alone(&source, *id);
        let drawn = render(&page);
        let blank = { let mut page = page.clone(); let number = page.get_pages()[&1]; page.get_dictionary_mut(number).unwrap().set("Annots", Vec::<Object>::new()); render(&page) };
        let empty = { let mut page = page.clone(); assert!(!retext_foreign_freetext(&mut page, *id, "", NOW).unwrap(), "{label}: an empty box hides nothing"); render(&page) };
        let [left, bottom, right, top] = case.rect.map(|value| value as f32);
        let within = |area: CropBox, by: f32| area.left >= left - by && area.bottom >= bottom - by && area.right <= right + by && area.top <= top + by;
        assert!(within(changed(&drawn, &blank).0.unwrap(), 0.5), "{label}: nothing is drawn outside /Rect");
        let (ink, pixels) = changed(&drawn, &empty);
        let ink = ink.unwrap();
        assert!(pixels > 200, "{label}: the text is visible");
        let read = read_foreign_freetext(&source, source.get_dictionary(*id).unwrap()).unwrap().edit.unwrap();
        let predicted = predicted_ink(&source, *id, read.font.font, read.size);
        let (cut, cut_pixels) = changed(&drawn, &render(&unclipped(&page, *id)));
        println!("freetext-render {label}: ink {ink:?}, predicted {predicted:?}, cut by the clip {cut_pixels} pixels {cut:?}");
        assert_eq!(cut.is_some_and(|cut| !within(cut, 1.0)), case.overflow, "{label}: the clip cuts ink exactly when overflow is reported ({cut:?})");
        if case.overflow { assert!(predicted.bottom < bottom, "{label}: the text runs below the box"); }
        else { assert!(near(ink, predicted, if label == "italic, leaning" { 1.5 } else { 1.0 }), "{label}: the ink {ink:?} is where the metrics put it {predicted:?}"); }
    }

    for font in StandardFont::ALL.into_iter().filter(|font| font.is_latin()) {
        let (mut document, id, _) = tests::foreign_freetext(|freetext, _| {
            freetext.set("Rect", vec![50.into(), 500.into(), 560.into(), 540.into()]);
            freetext.set("DA", Object::string_literal(format!("0 g /{} 12 Tf", font.name())));
            freetext.remove(b"C");
        });
        let empty = { let mut document = document.clone(); retext_foreign_freetext(&mut document, id, "", NOW).unwrap(); render(&document) };
        assert!(!retext_foreign_freetext(&mut document, id, "Section 14: Lots 1 & 2, W/2 SW/4, being 157.36 acres, Gr\u{fc}n \u{a7}5", NOW).unwrap());
        let ink = changed(&render(&document), &empty).0.unwrap();
        let predicted = predicted_ink(&document, id, font, 12.0);
        println!("freetext-render {}: right edge {:.1}, predicted {:.1}", font.name(), ink.right, predicted.right);
        assert!(near(ink, predicted, 1.0), "{}: {ink:?} against {predicted:?}", font.name());
    }
    println!("freetext-render-ok");
}
