use crate::editor::EditSession;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::path::Path;

fn sample() -> Document { Document::load(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }

fn session(mut document: Document) -> EditSession {
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let pages = document.get_pages().len();
    EditSession::new(bytes, pages)
}

fn picture(document: &mut Document, marker: &str) -> ObjectId {
    document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => marker.len() as i64, "Height" => 1, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }, marker.as_bytes().to_vec()))
}

fn form(document: &mut Document, drawing: &str) -> ObjectId {
    let dictionary = dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 9.into(), 9.into()] };
    document.add_object(Stream::new(dictionary, drawing.as_bytes().to_vec()))
}

fn holds(bytes: &[u8], marker: &str) -> bool {
    let document = Document::load_mem(bytes).unwrap();
    document.objects.values().any(|object| object.as_stream().is_ok_and(|stream| stream.content == marker.as_bytes() || stream.decompressed_content().is_ok_and(|content| content == marker.as_bytes())))
}

/// The sample with one list of pictures for all pages. Page 1 draws `One`, page 2 `Two`, a form and the pattern, page 3
/// `Three` and a name written with an escape; a comment on page 2 draws `Stamp`. `direct` writes the list inside
/// each page's resources instead of as an object of its own.
fn marked(direct: bool) -> Document { drawn(direct, false) }

/// Delete, extract and split refuse a comment from another program, so only the replace test has one.
fn drawn(direct: bool, commented: bool) -> Document {
    let mut document = sample();
    let mut list = Dictionary::new();
    for (name, marker) in [("One", "ONLYPAGEONE"), ("Two", "PAGETWOPICTURE"), ("Three", "PAGETHREEPICTURE"), ("Deep", "DEEPPICTURE"), ("Pat", "PATTERNPICTURE"), ("Es cape", "ESCAPEDPICTURE"), ("Stamp", "STAMPPICTURE")] {
        let id = picture(&mut document, marker);
        list.set(name, id);
    }
    let gone = form(&mut document, "% GONEDRAWING");
    list.set("Gone", gone);
    // A form with no resources of its own draws from the page's list.
    let outer = form(&mut document, "q /Deep Do Q");
    list.set("Outer", outer);
    let pattern = document.add_object(Stream::new(dictionary! { "PatternType" => 1 }, b"/Pat Do".to_vec()));
    let resources = if direct {
        dictionary! { "XObject" => list, "Pattern" => dictionary! { "P" => pattern } }
    } else {
        let list = document.add_object(list);
        dictionary! { "XObject" => list, "Pattern" => dictionary! { "P" => pattern } }
    };
    let resources: Object = if direct { resources.into() } else { document.add_object(resources).into() };
    let drawings = ["/One Do /Gone Do", "/Two Do /Outer Do /Pattern cs /P scn", "/Three Do /Es#20cape Do"];
    for (number, id) in document.get_pages() {
        let drawing = drawings.get(number as usize - 1).copied().unwrap_or("");
        let content = document.add_object(Stream::new(Dictionary::new(), drawing.as_bytes().to_vec()));
        let page = document.get_dictionary_mut(id).unwrap();
        page.set("Contents", content);
        page.set("Resources", resources.clone());
    }
    let appearance = form(&mut document, "/Stamp Do");
    let stamp = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Stamp", "Rect" => vec![0.into(), 0.into(), 9.into(), 9.into()], "AP" => dictionary! { "N" => appearance } });
    let second = document.get_pages()[&2];
    if commented { document.get_dictionary_mut(second).unwrap().set("Annots", vec![stamp.into()]); }
    document
}

const KEPT: [&str; 5] = ["PAGETWOPICTURE", "PAGETHREEPICTURE", "DEEPPICTURE", "PATTERNPICTURE", "ESCAPEDPICTURE"];

fn without_page_one(output: &[u8], command: &str) {
    for marker in ["ONLYPAGEONE", "% GONEDRAWING"] { assert!(!holds(output, marker), "{command}: {marker}"); }
    for marker in KEPT { assert!(holds(output, marker), "{command}: {marker}"); }
}

#[test]
fn deleting_a_page_takes_its_pictures_out_of_the_saved_copy() {
    for direct in [false, true] {
        let mut source = session(marked(direct));
        // Nothing leaves while every page stays.
        assert!(holds(&source.export(None).unwrap(), "ONLYPAGEONE"));
        source.apply(crate::editor::PageEdit::Delete { pages: vec![0] }).unwrap();
        without_page_one(&source.export(None).unwrap(), "delete");
    }
}

#[test]
fn extracted_pages_take_only_their_own_pictures() {
    let source = session(marked(false));
    without_page_one(&source.export(Some(&[1, 2])).unwrap(), "extract");
    let first = source.export(Some(&[0])).unwrap();
    assert!(holds(&first, "ONLYPAGEONE"));
    assert!(!holds(&first, "PAGETWOPICTURE") && !holds(&first, "PAGETHREEPICTURE"));
    // Also what only a form of another page drew.
    assert!(!holds(&first, "DEEPPICTURE"));
}

#[test]
fn each_split_file_holds_only_its_own_pictures() {
    let source = session(marked(false));
    without_page_one(&source.export(Some(&[1, 2, 3, 4, 5])).unwrap(), "split");
}

#[test]
fn replaced_pages_take_their_pictures_along() {
    let output = crate::combine::assemble_replacement(&session(drawn(false, true)), &session(sample()), 0, 1).unwrap();
    without_page_one(&output, "replace");
    assert!(holds(&output, "STAMPPICTURE"));
}

#[test]
fn patterns_and_named_properties_leave_with_the_only_page_that_used_them() {
    for direct in [false, true] {
        let mut document = sample();
        let tile = picture(&mut document, "TILEPICTURE");
        let gone = document.add_object(Stream::new(dictionary! { "PatternType" => 1, "Resources" => dictionary! { "XObject" => dictionary! { "Tile" => tile } } }, b"% GONEPATTERN /Tile Do".to_vec()));
        let kept = document.add_object(Stream::new(dictionary! { "PatternType" => 1 }, b"% KEPTPATTERN".to_vec()));
        let words = |document: &mut Document, marker: &str| document.add_object(Stream::new(Dictionary::new(), marker.as_bytes().to_vec()));
        let (first, second) = (words(&mut document, "GONEWORDS"), words(&mut document, "KEPTWORDS"));
        let patterns = dictionary! { "Gone" => gone, "Kept" => kept };
        let properties = dictionary! { "MC0" => dictionary! { "Extra" => first }, "MC1" => dictionary! { "Extra" => second } };
        let resources: Object = if direct {
            dictionary! { "Pattern" => patterns, "Properties" => properties }.into()
        } else {
            let (patterns, properties) = (document.add_object(patterns), document.add_object(properties));
            document.add_object(dictionary! { "Pattern" => patterns, "Properties" => properties }).into()
        };
        for (number, id) in document.get_pages() {
            let drawing = if number == 1 { "/Pattern cs /Gone scn /Span /MC0 BDC EMC" } else { "/Pattern cs /Kept scn /Span /MC1 BDC EMC" };
            let content = document.add_object(Stream::new(Dictionary::new(), drawing.as_bytes().to_vec()));
            let page = document.get_dictionary_mut(id).unwrap();
            page.set("Contents", content);
            page.set("Resources", resources.clone());
        }
        let mut source = session(document);
        source.apply(crate::editor::PageEdit::Delete { pages: vec![0] }).unwrap();
        let output = source.export(None).unwrap();
        for marker in ["% GONEPATTERN /Tile Do", "TILEPICTURE", "GONEWORDS"] { assert!(!holds(&output, marker), "{direct}: {marker}"); }
        for marker in ["% KEPTPATTERN", "KEPTWORDS"] { assert!(holds(&output, marker), "{direct}: {marker}"); }
    }
}

#[test]
fn a_name_the_new_pages_use_does_not_keep_a_replaced_picture() {
    let mut donor = sample();
    let own = picture(&mut donor, "DONORPICTURE");
    let content = donor.add_object(Stream::new(Dictionary::new(), b"/One Do".to_vec()));
    let first = donor.get_pages()[&1];
    let page = donor.get_dictionary_mut(first).unwrap();
    page.set("Contents", content);
    page.set("Resources", dictionary! { "XObject" => dictionary! { "One" => own } });
    let output = crate::combine::assemble_replacement(&session(marked(false)), &session(donor), 0, 1).unwrap();
    without_page_one(&output, "replace");
    assert!(holds(&output, "DONORPICTURE"));
}

#[test]
fn nothing_is_removed_when_a_drawing_cannot_be_read_or_the_file_is_tagged() {
    for tagged in [false, true] {
        let mut document = marked(false);
        if tagged {
            let tree = document.add_object(dictionary! { "Type" => "StructTreeRoot" });
            document.catalog_mut().unwrap().set("StructTreeRoot", tree);
        } else {
            let page = document.get_pages()[&2];
            let content = document.get_dictionary(page).unwrap().get(b"Contents").unwrap().as_reference().unwrap();
            document.objects.insert(content, Stream::new(dictionary! { "Filter" => "FlateDecode" }, b"not compressed".to_vec()).into());
        }
        let pages = document.get_pages();
        document.delete_pages(&[1]);
        assert_eq!(document.get_pages().len(), pages.len() - 1);
        crate::pdf_load::prune_unreachable(&mut document);
        super::drop_undrawn(&mut document, u32::MAX);
        let mut output = Vec::new(); document.save_to(&mut output).unwrap();
        assert!(holds(&output, "ONLYPAGEONE"), "{tagged}");
    }
}

/// Page 1 draws `One`, page 2 what `second` says; page 1 is then deleted. True when its picture left.
fn leaves(second: &str) -> bool {
    let mut document = marked(false);
    let page = document.get_pages()[&2];
    let content = document.get_dictionary(page).unwrap().get(b"Contents").unwrap().as_reference().unwrap();
    document.objects.insert(content, Stream::new(Dictionary::new(), second.as_bytes().to_vec()).into());
    let mut source = session(document);
    source.apply(crate::editor::PageEdit::Delete { pages: vec![0] }).unwrap();
    !holds(&source.export(None).unwrap(), "ONLYPAGEONE")
}

#[test]
fn a_pages_streams_are_joined_with_a_space_as_they_are_drawn() {
    // A comment that the first stream leaves open runs into the second, so its bracket opens no text there.
    let mut document = marked(false);
    let streams = ["%", "(\nq /Two Do Q\n% )"].map(|drawing| Object::from(document.add_object(Stream::new(Dictionary::new(), drawing.as_bytes().to_vec()))));
    let page = document.get_pages()[&2];
    document.get_dictionary_mut(page).unwrap().set("Contents", streams.to_vec());
    let mut source = session(document);
    source.apply(crate::editor::PageEdit::Delete { pages: vec![0] }).unwrap();
    let output = source.export(None).unwrap();
    assert!(holds(&output, "PAGETWOPICTURE") && !holds(&output, "ONLYPAGEONE"));
}

#[test]
fn a_drawing_that_could_be_read_two_ways_keeps_every_list_whole() {
    assert!(leaves("/Two Do % (One) Do\n(/One Do) Tj <4f> Tj /P <</MCID 0>> BDC EMC"));
    for drawing in ["(One) Do", "<4F6E65> Do", "BI /W 1 /H 1 ID x EI", "<4g> Tj", "(open", "1 > 2", "{ }", "/A#zz gs", "(P) scn"] {
        assert!(!leaves(drawing), "{drawing}");
    }
    for byte in [0x80u8, 0xFF] {
        let mut drawing = b"/One".to_vec(); drawing.push(byte); drawing.extend(b"Do");
        assert!(super::names(&drawing, &mut |_| ()).is_none(), "{byte}");
    }
}

#[test]
fn a_compressed_drawing_cut_short_is_not_read_in_part() {
    let mut stream = Stream::new(Dictionary::new(), b"/One Do ".repeat(200));
    stream.compress().unwrap();
    assert!(super::inflated(&stream.content, super::MAX_BYTES).is_some());
    assert!(super::inflated(&stream.content[..stream.content.len() - 6], super::MAX_BYTES).is_none());
}

#[test]
fn only_resource_lists_are_cleaned_whatever_a_key_is_called() {
    let mut document = marked(false);
    let state = document.add_object(dictionary! { "Type" => "ExtGState", "ca" => 0.5 });
    let font = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let private = document.add_object(dictionary! { "Properties" => dictionary! { "Extra" => dictionary! { "Note" => 1 } }, "Pattern" => dictionary! { "Extra" => 2 } });
    document.catalog_mut().unwrap().set("Lang", Object::string_literal("en"));
    for id in document.get_pages().into_values().collect::<Vec<_>>() {
        let page = document.get_dictionary_mut(id).unwrap();
        page.set("Extra", private);
        let resources = page.get(b"Resources").unwrap().as_reference().unwrap();
        let resources = document.get_object_mut(resources).unwrap().as_dict_mut().unwrap();
        resources.set("Font", dictionary! { "XObject" => font, "Properties" => font });
        resources.set("ExtGState", dictionary! { "XObject" => state, "Pattern" => state });
    }
    document.delete_pages(&[1]);
    crate::pdf_load::prune_unreachable(&mut document);
    super::drop_undrawn(&mut document, u32::MAX);
    assert_eq!(document.get_dictionary(font).unwrap().len(), 3);
    assert_eq!(document.get_dictionary(state).unwrap().len(), 2);
    let private = document.get_dictionary(private).unwrap();
    for key in [b"Properties".as_slice(), b"Pattern"] { assert_eq!(private.get(key).unwrap().as_dict().unwrap().len(), 1); }
    let mut output = Vec::new(); document.save_to(&mut output).unwrap();
    assert!(!holds(&output, "ONLYPAGEONE"));
}

/// Gives all pages one list of their pictures, as many programs do, where their names allow it. Real files that
/// already do are rare, and without one the step has nothing to remove.
fn share_pictures(document: &mut Document) -> bool {
    let pages = document.get_pages().into_values().collect::<Vec<_>>();
    let mut all = Dictionary::new();
    let mut own = Vec::new();
    for page in &pages {
        let Some(resources) = document.get_dictionary(*page).ok().and_then(|page| page.get(b"Resources").ok())
            .and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok()) else { return false };
        if let Some(list) = resources.get(b"XObject").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok()) {
            for (name, value) in list.iter() {
                if all.get(name).is_ok_and(|held| held != value) { return false; }
                all.set(name.clone(), value.clone());
            }
        }
        own.push(resources.clone());
    }
    let all = document.add_object(all);
    for (page, mut resources) in pages.into_iter().zip(own) {
        resources.set("XObject", all);
        let Ok(page) = document.get_dictionary_mut(page) else { return false };
        page.set("Resources", resources);
    }
    true
}

/// Draws every kept page of real files before and after the step. `UNUSED_PICTURES_DIR` names the folder, which is only
/// read; counts are printed, never names.
#[test]
#[ignore = "binds PDFium in this process; run by hand, by itself"]
fn kept_pages_of_real_files_render_the_same() {
    use pdfium_render::prelude::{PdfRenderConfig, Pdfium};
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let pdfium = Pdfium::new(Pdfium::bind_to_library(root.join("resources/pdfium/bin/pdfium.dll")).unwrap());
    let draw = |document: &mut Document| -> Option<Vec<Vec<u8>>> {
        let mut bytes = Vec::new(); document.save_to(&mut bytes).ok()?;
        let read = pdfium.load_pdf_from_byte_vec(bytes, None).ok()?;
        let settings = PdfRenderConfig::new().set_target_width(500).set_maximum_height(1000);
        (0..read.pages().len().min(12)).map(|index| Some(read.pages().get(index).ok()?.render_with_config(&settings).ok()?.as_raw_bytes())).collect()
    };
    let most: usize = std::env::var("UNUSED_PICTURES_FILES").ok().and_then(|value| value.parse().ok()).unwrap_or(120);
    // Folders are taken level by level and give a few files each, so a very large tree is sampled widely and soon.
    let mut folders = std::collections::VecDeque::from([std::path::PathBuf::from(std::env::var("UNUSED_PICTURES_DIR").unwrap())]);
    let mut files = Vec::new();
    while let Some(folder) = folders.pop_front() {
        if files.len() >= most { break; }
        let mut taken = 0;
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() { folders.push_back(path); }
            else if taken < 8 && path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("pdf")) && entry.metadata().is_ok_and(|data| data.len() < 30_000_000) { files.push(path); taken += 1; }
        }
    }
    let (mut tried, mut cleaned, mut pages, mut different, mut unsure) = (0, 0, 0, 0, 0);
    for (number, path) in files.into_iter().take(most).enumerate() {
        if number % 5 == 0 { println!("{number} files: {tried} tried, {cleaned} cleaned, {pages} pages, {different} differ"); }
        let Ok(bytes) = std::fs::read(path) else { continue };
        let Ok(source) = crate::pdf_load::load_admitted(&bytes) else { continue };
        let count = source.get_pages().len() as u32;
        if !(2..=300).contains(&count) || source.is_encrypted() { continue; }
        let mut shared = source.clone();
        let shared = share_pictures(&mut shared).then_some(shared);
        // Every other page leaves, then all but the first; as the file is, and with one list for all pages.
        let halves = [(1..=count).step_by(2).collect::<Vec<_>>(), (2..=count).collect()];
        for (source, gone) in std::iter::once(&source).chain(shared.as_ref()).flat_map(|source| halves.iter().map(move |gone| (source, gone))) {
            let mut document = source.clone();
            document.delete_pages(gone);
            crate::pdf_load::prune_unreachable(&mut document);
            let Some(before) = draw(&mut document) else { continue };
            let objects = document.objects.len();
            super::drop_undrawn(&mut document, u32::MAX);
            tried += 1;
            unsure += usize::from(super::undrawn(&document, u32::MAX).is_none());
            if document.objects.len() == objects { continue; }
            cleaned += 1;
            pages += before.len();
            if draw(&mut document).as_ref() != Some(&before) { different += 1; }
        }
    }
    println!("{tried} copies tried, {cleaned} had something removed, {pages} kept pages drawn twice, {different} copies differ, {unsure} left whole as unsure or tagged");
    assert_eq!(different, 0);
}
