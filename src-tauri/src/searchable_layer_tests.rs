use std::path::PathBuf;

use super::*;
use crate::pdf_engine::{EngineDocument, InProcessEngine, PageTarget, PdfEngine, RenderMode};

pub(crate) const VISIBLE: &str = "0.8 g 20 20 80 40 re f 0 g BT /F1 12 Tf 30 100 Td (Visible) Tj ET";

fn boxed(values: [i64; 4]) -> Object { Object::Array(values.into_iter().map(Object::Integer).collect()) }

/// Pages of one document: each gets its own content stream and the given extra entries; all inherit one
/// `/Resources` object with `/F1` and a graphics state from the page tree root.
pub(crate) fn document_of(pages: &[(&str, Vec<(&str, Object)>)]) -> Document {
    let mut document = Document::with_version("1.7");
    let root = document.new_object_id();
    let font = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" });
    let resources = document.add_object(dictionary! { "Font" => dictionary! { "F1" => font }, "ExtGState" => dictionary! { "G0" => dictionary! { "ca" => Object::Real(0.5) } } });
    let mut kids = Vec::new();
    for (content, extra) in pages {
        let stream = document.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
        let mut page = dictionary! { "Type" => "Page", "Parent" => root, "Contents" => stream };
        for (key, value) in extra { page.set(*key, value.clone()); }
        kids.push(Object::Reference(document.add_object(page)));
    }
    let count = kids.len() as i64;
    document.objects.insert(root, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count, "MediaBox" => boxed([0, 0, 612, 792]), "Resources" => resources }.into());
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    document.trailer.set("Root", catalog);
    document
}

pub(crate) fn bytes_of(mut document: Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}

pub(crate) fn lopdf_sizes(document: &Document) -> Vec<(f32, f32)> {
    document.get_pages().values().map(|id| page_frame(document, *id).map_or((0.0, 0.0), |frame| { let (width, height) = frame.displayed_size(); (width as f32, height as f32) })).collect()
}

/// Four words at fixed fractions of a page shown `width` by `height` points.
pub(crate) fn four_words(width: f64, height: f64) -> Vec<SearchableWord> {
    [("Qopal", 0.08, 0.12), ("Jumbo", 0.55, 0.12), ("Kestrel", 0.08, 0.45), ("Wyvern", 0.55, 0.62)].into_iter()
        .map(|(text, x, y)| SearchableWord { x: x * width, y: y * height, width: 0.25 * width, height: 0.04 * height, text: text.into() }).collect()
}

fn one_word(page: usize) -> PageWords { PageWords { page, words: vec![SearchableWord { x: 10.0, y: 10.0, width: 60.0, height: 12.0, text: "Word".into() }] } }

fn planned(document: &mut Document, words: &[PageWords]) -> Result<Layer, String> {
    let sizes = lopdf_sizes(document);
    plan(document, &sizes, words)
}

/// The page dictionary of page `index` as the update writes it.
fn new_page<'a>(layer: &'a Layer, index: usize) -> &'a Dictionary {
    let placed = layer.pages.iter().find(|placed| placed.page == index).unwrap();
    layer.objects[&placed.id].as_dict().unwrap()
}

fn page_id(document: &Document, index: usize) -> ObjectId { *document.get_pages().values().nth(index).unwrap() }

#[test]
fn a_page_list_lopdf_reads_differently_is_refused() {
    let four = || document_of(&[("q Q", vec![]), ("q Q", vec![]), ("q Q", vec![]), ("q Q", vec![])]);
    let set_count = |document: &mut Document, count: i64| {
        let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        document.get_object_mut(root).unwrap().as_dict_mut().unwrap().set("Count", count);
    };
    // The first entry without /Type and a count of three: lopdf sees pages two to four, PDFium pages one to three.
    let mut skipped = four();
    let first = page_id(&skipped, 0);
    skipped.get_object_mut(first).unwrap().as_dict_mut().unwrap().remove(b"Type");
    set_count(&mut skipped, 3);
    assert_eq!(skipped.get_pages().len(), 3);
    assert_eq!(planned(&mut skipped, &[one_word(0)]).err().unwrap(), ENGINES_DISAGREE);
    let mut miscounted = four();
    set_count(&mut miscounted, 5);
    assert_eq!(planned(&mut miscounted, &[one_word(0)]).err().unwrap(), ENGINES_DISAGREE);
    assert!(planned(&mut four(), &[one_word(0)]).is_ok());
}

#[test]
fn a_nodes_own_resources_and_an_object_of_its_number_stay_apart() {
    let own = dictionary! { "ProcSet" => vec![Object::Name(b"PDF".to_vec())] };
    let mut document = document_of(&[("q Q", vec![("Resources", own.into())]), ("q Q", vec![])]);
    let (first, second) = (page_id(&document, 0), page_id(&document, 1));
    document.get_object_mut(second).unwrap().as_dict_mut().unwrap().set("Resources", first);
    let layer = planned(&mut document, &[one_word(0), one_word(1)]).unwrap();
    assert_ne!(layer.pages[0].resources, layer.pages[1].resources);
}

#[test]
fn contents_are_expanded_and_listed_after_the_text() {
    let mut document = document_of(&[("q Q", vec![]), ("q Q", vec![]), ("q Q", vec![]), ("q Q", vec![])]);
    let parts: Vec<ObjectId> = (0..2).map(|_| document.add_object(Stream::new(dictionary! {}, b"q Q".to_vec()))).collect();
    let array = Object::Array(parts.iter().map(|id| Object::Reference(*id)).collect());
    let held = document.add_object(array.clone());
    let single = document.get_dictionary(page_id(&document, 0)).unwrap().get(b"Contents").unwrap().as_reference().unwrap();
    for (index, value) in [(1, array), (2, Object::Reference(held))] { let id = page_id(&document, index); document.get_object_mut(id).unwrap().as_dict_mut().unwrap().set("Contents", value); }
    let none = page_id(&document, 3);
    document.get_object_mut(none).unwrap().as_dict_mut().unwrap().remove(b"Contents");
    let before = document.objects.clone();

    let layer = planned(&mut document, &[one_word(0), one_word(1), one_word(2), one_word(3)]).unwrap();
    assert_eq!(document.objects, before, "planning changes no source object");
    let listed = |index| new_page(&layer, index).get(b"Contents").unwrap().as_array().unwrap().iter().skip(1).map(|value| value.as_reference().unwrap()).collect::<Vec<_>>();
    assert_eq!(listed(0), vec![single]);
    assert_eq!(listed(1), parts);
    assert_eq!(listed(2), parts);
    assert!(listed(3).is_empty());
    for placed in &layer.pages {
        assert_eq!(new_page(&layer, placed.page).get(b"Contents").unwrap().as_array().unwrap()[0].as_reference().unwrap(), placed.content);
        assert!(!before.contains_key(&placed.content) && !before.contains_key(&placed.resources));
    }
}

#[test]
fn pages_with_unusable_entries_are_left_alone() {
    let mut document = document_of(&[("q Q", vec![]), ("q Q", vec![]), ("q Q", vec![]), ("q Q", vec![]), ("q Q", vec![("Rotate", 45.into())]), ("q Q", vec![("CropBox", boxed([900, 900, 950, 950]))]), ("q Q", vec![])]);
    let font_dictionary_is_an_array = dictionary! { "Font" => vec![1.into()] };
    let many = document.get_dictionary(page_id(&document, 3)).unwrap().get(b"Contents").unwrap().clone();
    for (index, key, value) in [
        (0, "Contents", Object::Array(vec![Object::Integer(1)])),
        (1, "Resources", Object::Integer(7)),
        (2, "Resources", font_dictionary_is_an_array.into()),
        (3, "Contents", Object::Array(vec![many; crate::fill_content::MAX_CONTENT_PARTS + 1])),
    ] { let id = page_id(&document, index); document.get_object_mut(id).unwrap().as_dict_mut().unwrap().set(key, value); }
    let mut words: Vec<_> = (0..7).map(one_word).collect();
    words[6].words[0].x = 600.0;

    let layer = planned(&mut document, &words).unwrap();
    assert!(layer.pages.is_empty() && layer.objects.is_empty(), "a page left alone does not appear in the update");
    assert_eq!(layer.left_out, vec![(0, LeftOut::Contents), (1, LeftOut::Resources), (2, LeftOut::Resources), (3, LeftOut::Contents), (4, LeftOut::Rotation), (5, LeftOut::Box), (6, LeftOut::Words)]);
}

#[test]
fn equal_resources_share_one_object_and_keep_the_rest_by_reference() {
    let mut document = document_of(&[("q Q", vec![]), ("q Q", vec![]), ("q Q", vec![])]);
    let taken = dictionary! { "Font" => dictionary! { "PdfWsOcr0" => Object::Null, "F1" => Object::Null }, "XObject" => dictionary! {} };
    let third = page_id(&document, 2);
    document.get_object_mut(third).unwrap().as_dict_mut().unwrap().set("Resources", taken);
    let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
    let shared = document.get_dictionary(root).unwrap().get(b"Resources").unwrap().as_reference().unwrap();
    let original = document.get_dictionary(shared).unwrap().clone();

    let layer = planned(&mut document, &[one_word(0), one_word(1), one_word(2)]).unwrap();
    assert_eq!(layer.pages[0].resources, layer.pages[1].resources);
    assert_ne!(layer.pages[0].resources, layer.pages[2].resources);
    assert_eq!(document.get_dictionary(shared).unwrap(), &original, "a shared object is never changed");
    let new = layer.objects[&layer.pages[0].resources].as_dict().unwrap();
    assert_eq!(new.get(b"ExtGState").unwrap(), original.get(b"ExtGState").unwrap());
    let fonts = new.get(b"Font").unwrap().as_dict().unwrap();
    assert!(fonts.has(b"F1") && fonts.has(b"PdfWsOcr0") && fonts.len() == 2);
    assert_eq!(layer.pages[2].font_name, b"PdfWsOcr1");
    assert!(layer.objects[&layer.pages[2].resources].as_dict().unwrap().has(b"XObject"));
}

#[test]
fn a_job_that_could_change_the_wrong_page_or_grow_too_far_is_refused() {
    let mut repeated = document_of(&[("q Q", vec![]), ("q Q", vec![])]);
    let root = repeated.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
    let first = page_id(&repeated, 0);
    repeated.get_object_mut(root).unwrap().as_dict_mut().unwrap().set("Kids", vec![first.into(), first.into()]);
    assert_eq!(plan(&mut repeated, &[(612.0, 792.0), (612.0, 792.0)], &[one_word(0)]).err().unwrap(), REPEATED_PAGE);

    let mut document = document_of(&[("q Q", vec![]), ("q Q", vec![("MediaBox", boxed([0, 0, 300, 400]))])]);
    assert_eq!(plan(&mut document, &[(612.0, 792.0)], &[one_word(0)]).err().unwrap(), ENGINES_DISAGREE);
    assert_eq!(plan(&mut document, &[(300.0, 400.0), (612.0, 792.0)], &[one_word(0)]).err().unwrap(), ENGINES_DISAGREE);
    let sizes = lopdf_sizes(&document);
    assert_eq!(plan_limited(&mut document, &sizes, &[one_word(0)], 500).err().unwrap(), TOO_MUCH);
    assert!(planned(&mut document, &[one_word(0), one_word(0)]).is_err());
    assert!(planned(&mut document, &[one_word(2)]).is_err());
}

#[test]
fn a_number_the_source_only_refers_to_is_not_reused() {
    let mut document = document_of(&[("q Q", vec![])]);
    let missing = document.max_id + 3;
    let id = page_id(&document, 0);
    document.get_object_mut(id).unwrap().as_dict_mut().unwrap().set("Missing", (missing, 0));
    let layer = planned(&mut document, &[one_word(0)]).unwrap();
    let new: Vec<u32> = layer.objects.keys().filter(|key| **key != id).map(|key| key.0).collect();
    assert!(!new.is_empty() && new.iter().all(|number| *number > missing));
}

const CHILD: &str = "SM4_LAYER_PLACEMENT_CHILD";
const NAME: &str = "searchable_layer::tests::the_layer_changes_no_pixel_and_lands_in_its_boxes";

/// Runs `body` in a child process, so the test binary binds PDFium only once per process.
pub(crate) fn in_child(variable: &str, name: &str, done: &str, body: impl FnOnce(&InProcessEngine)) {
    if std::env::var_os(variable).is_none() {
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture", "--test-threads=1"]).env(variable, "1")).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains(done), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    let engine = InProcessEngine::bind(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll")).unwrap();
    body(&engine);
    println!("{done}");
}

/// Every page of a file, rendered as the viewer and as print show it, at about 150 DPI.
pub(crate) fn renders(engine: &InProcessEngine, bytes: &[u8]) -> Vec<Vec<u8>> {
    let document = engine.load_from_slice(bytes, None).unwrap();
    let mut all = Vec::new();
    for (index, size) in document.page_sizes().unwrap().into_iter().enumerate() {
        let (width, height) = ((size.width * 2.0).round() as u32, (size.height * 2.0).round() as u32);
        for mode in [RenderMode::Viewer, RenderMode::Print] {
            let mut pixels = vec![0; width as usize * height as usize * 4];
            document.render_bgra_into(PageTarget::Source(index), mode, width, height, &mut pixels).unwrap();
            all.push(pixels);
        }
    }
    all
}

/// Each word is extracted from the page, inside its box to within half a percent of the page.
pub(crate) fn assert_words_in_place(engine: &InProcessEngine, bytes: &[u8], page: usize, words: &[SearchableWord], label: &str) {
    let document = engine.load_from_slice(bytes, None).unwrap();
    let size = document.page_sizes().unwrap().into_iter().nth(page).unwrap();
    let geometry = document.text_geometry(PageTarget::Source(page), 1, page as u16, 0).unwrap();
    assert_eq!(geometry.status, "ok", "{label}: {:?}", geometry.reason);
    let text: Vec<char> = geometry.characters.iter().map(|character| character.text.chars().next().unwrap()).collect();
    for word in words {
        let wanted: Vec<char> = word.text.chars().collect();
        let start = text.windows(wanted.len()).position(|window| window == wanted).unwrap_or_else(|| panic!("{label}: {} is missing from {text:?}", word.text));
        let bounds: Vec<_> = geometry.characters[start..start + wanted.len()].iter().map(|character| character.bounds.as_ref().unwrap_or_else(|| panic!("{label}: {} has no box", word.text))).collect();
        let found = [
            bounds.iter().map(|bound| bound.x).fold(1.0, f32::min), bounds.iter().map(|bound| bound.y).fold(1.0, f32::min),
            bounds.iter().map(|bound| bound.x + bound.width).fold(0.0, f32::max), bounds.iter().map(|bound| bound.y + bound.height).fold(0.0, f32::max),
        ];
        let (width, height) = (f64::from(size.width), f64::from(size.height));
        let expected = [word.x / width, word.y / height, (word.x + word.width) / width, (word.y + word.height) / height];
        for (found, expected) in found.iter().zip(expected) {
            assert!((f64::from(*found) - expected).abs() <= 0.005, "{label}: {} is at {found}, expected {expected}", word.text);
        }
    }
}

/// The pages the placement and append tests draw on: a name and a page built to disturb text added to it.
pub(crate) fn render_cases() -> Vec<(&'static str, String, Vec<(&'static str, Object)>)> {
    let plain = || VISIBLE.to_owned();
    vec![
        ("plain", plain(), vec![]),
        ("rotated 90", plain(), vec![("Rotate", 90.into())]),
        ("rotated 180", plain(), vec![("Rotate", 180.into())]),
        ("rotated 270", plain(), vec![("Rotate", (-90).into())]),
        ("offset crop, rotated", "200 300 80 40 re f".into(), vec![("MediaBox", boxed([100, 200, 712, 992])), ("CropBox", boxed([150, 260, 600, 800])), ("Rotate", 90.into())]),
        ("crop past the page", plain(), vec![("MediaBox", boxed([0, 0, 300, 300])), ("CropBox", boxed([-50, -50, 500, 500]))]),
        ("user unit, rotated", plain(), vec![("MediaBox", boxed([0, 0, 306, 396])), ("UserUnit", Object::Real(2.0)), ("Rotate", 270.into())]),
        ("matrix left changed", format!("2 0 0 2 10 10 cm {VISIBLE}"), vec![]),
        ("clip left open", format!("q 0 0 50 50 re W n {VISIBLE}"), vec![]),
        ("extra restores", format!("Q Q {VISIBLE} Q"), vec![]),
        ("text state left", format!("BT /F1 12 Tf 250 Tz 30 Tc 5 Ts 7 Tr ET {VISIBLE}"), vec![]),
        ("transparency group", format!("/G0 gs {VISIBLE}"), vec![("Group", dictionary! { "S" => "Transparency", "CS" => "DeviceRGB" }.into())]),
        ("ends inside a string", format!("{VISIBLE} (never closed"), vec![]),
        ("ends inside a text object", format!("{VISIBLE} BT /F1 12 Tf"), vec![]),
    ]
}

#[test]
fn the_layer_changes_no_pixel_and_lands_in_its_boxes() {
    in_child(CHILD, NAME, "layer-placement-ok", |engine| {
        for (label, content, extra) in render_cases() {
            // The second page takes no words and must stay as it is.
            let base = bytes_of(document_of(&[(&content, extra), (VISIBLE, vec![])]));
            let mut document = crate::pdf_load::load(&base).map_err(|error| error.to_string()).unwrap();
            let sizes: Vec<(f32, f32)> = engine.load_from_slice(&base, None).unwrap().page_sizes().unwrap().into_iter().map(|size| (size.width, size.height)).collect();
            let words = four_words(f64::from(sizes[0].0), f64::from(sizes[0].1));
            let layer = plan(&mut document, &sizes, &[PageWords { page: 0, words: words.clone() }]).unwrap();
            assert_eq!(layer.pages.len(), 1, "{label}: {:?}", layer.left_out);
            document.objects.extend(layer.objects);
            let output = bytes_of(document);
            assert!(renders(engine, &base) == renders(engine, &output), "{label}: a pixel changed");
            assert_words_in_place(engine, &output, 0, &words, label);
        }
    });
}
