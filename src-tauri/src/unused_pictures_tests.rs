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

/// `marked` with the resources held by the page tree instead of by each page.
fn marked_above(direct: bool) -> Document {
    let mut document = marked(direct);
    let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
    let resources = document.get_dictionary(pages[0]).unwrap().get(b"Resources").unwrap().clone();
    let tree = document.get_dictionary(pages[0]).unwrap().get(b"Parent").unwrap().as_reference().unwrap();
    for page in pages { document.get_dictionary_mut(page).unwrap().remove(b"Resources"); }
    document.get_dictionary_mut(tree).unwrap().set("Resources", resources);
    document
}

fn page_value(document: &Document, page: usize, key: &[u8]) -> Object {
    document.get_dictionary(document.get_pages().into_values().nth(page).unwrap()).unwrap().get(key).unwrap().clone()
}

#[test]
fn pages_that_share_resources_or_a_box_keep_one_object_and_a_page_alone_has_its_own() {
    for above in [false, true] {
        let mut document = if above { marked_above(true) } else { marked(false) };
        let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
        let tree = document.get_dictionary(pages[0]).unwrap().get(b"Parent").unwrap().as_reference().unwrap();
        for page in &pages { document.get_dictionary_mut(*page).unwrap().remove(b"MediaBox"); }
        // Two megabytes in the resources and one in the box, neither of which may be written once for each page.
        let large = |size: usize| Object::string_literal(vec![b'x'; size]);
        document.get_dictionary_mut(tree).unwrap().set("MediaBox", vec![0.into(), 0.into(), 612.into(), 792.into(), large(1024 * 1024)]);
        let holder = if above { tree } else { document.get_dictionary(pages[0]).unwrap().get(b"Resources").unwrap().as_reference().unwrap() };
        let holder = document.get_dictionary_mut(holder).unwrap();
        if above { holder.get_mut(b"Resources").unwrap().as_dict_mut().unwrap().set("Private", large(2 * 1024 * 1024)); } else { holder.set("Private", large(2 * 1024 * 1024)); }
        let own = dictionary! { "Font" => dictionary! {} };
        document.get_dictionary_mut(pages[4]).unwrap().set("Resources", own.clone());
        let mut source = session(document);
        source.apply(crate::editor::PageEdit::Move { from: 0, to: 5 }).unwrap();
        let output = source.export(None).unwrap();
        assert!(output.len() < 4 * 1024 * 1024, "{above}: {}", output.len());
        let copy = Document::load_mem(&output).unwrap();
        for key in [b"Resources".as_slice(), b"MediaBox"] {
            let shared = page_value(&copy, 0, key);
            assert!(matches!(shared, Object::Reference(_)), "{above}");
            for page in [1, 2, 4, 5] { assert_eq!(page_value(&copy, page, key), shared, "{above}: page {page}"); }
        }
        assert_eq!(page_value(&copy, 3, b"Resources"), Object::Dictionary(own), "{above}: the page with resources of its own");
        let alone = Document::load_mem(&source.export(Some(&[0])).unwrap()).unwrap();
        assert!(matches!(page_value(&alone, 0, b"Resources"), Object::Dictionary(_)), "{above}: one page shares with nobody");
    }
}

/// Once more after the copy is opened again: its pages now refer to one object.
#[test]
fn pictures_of_removed_pages_leave_a_copy_of_a_copy_too() {
    for above in [false, true] {
        for direct in [false, true] {
            let mut first = session(if above { marked_above(direct) } else { marked(direct) });
            first.apply(crate::editor::PageEdit::Move { from: 0, to: 5 }).unwrap();
            let copy = first.export(None).unwrap();
            assert!(holds(&copy, "ONLYPAGEONE"));
            let mut second = EditSession::new(copy, 6);
            without_page_one(&second.export(Some(&[0, 1])).unwrap(), "extract from the copy");
            second.apply(crate::editor::PageEdit::Delete { pages: vec![5] }).unwrap();
            without_page_one(&second.export(None).unwrap(), "delete from the copy");
        }
    }
}

#[test]
fn a_mark_or_comment_on_one_page_leaves_the_pages_that_share_its_resources_alone() {
    use crate::{editor::{CropBox, PageEdit}, fill_items::{FillKind, Mark}};
    let mut first = session(marked_above(true));
    first.apply(PageEdit::Move { from: 0, to: 5 }).unwrap();
    let copy = first.export(None).unwrap();
    let before = Document::load_mem(&copy).unwrap();
    let mut second = EditSession::new(copy, 6);
    let place = CropBox { left: 50.0, bottom: 60.0, right: 150.0, top: 100.0 };
    let next = second.proposed_fill(1, place, 0, [0.0; 3], FillKind::Mark { mark: Mark::Tick, width: 2.0 }).unwrap(); second.commit_comments(next);
    let next = second.proposed_comment(Some((2, place)), None, Some("Note")).unwrap(); second.commit_comments(next);
    let output = second.export(None).unwrap();
    let after = Document::load_mem(&output).unwrap();
    let shared = page_value(&before, 0, b"Resources").as_reference().unwrap();
    assert_eq!(before.get_object(shared).unwrap(), after.get_object(shared).unwrap(), "the shared object is as it was");
    for page in [0, 2, 3, 4, 5] {
        assert_eq!(page_value(&before, page, b"Resources"), page_value(&after, page, b"Resources"), "page {page}");
        assert_eq!(page_value(&before, page, b"Contents"), page_value(&after, page, b"Contents"), "page {page}");
    }
    let marked = page_value(&after, 1, b"Resources");
    let form = marked.as_dict().unwrap().get(b"XObject").unwrap().as_dict().unwrap().get(b"PdfWorkstationMarks0").unwrap().as_reference().unwrap();
    let Object::Stream(form) = after.get_object(form).unwrap() else { panic!("the mark is a form") };
    let ink = String::from_utf8(form.content.clone()).unwrap();
    assert!(holds(&output, &ink));
    // The mark leaves with its page, also when the pages were moved before.
    let mut third = EditSession::new(output, 6);
    third.apply(PageEdit::Move { from: 1, to: 0 }).unwrap();
    assert!(holds(&third.export(None).unwrap(), &ink), "it moves with its page");
    assert!(!holds(&third.export(Some(&[1, 3])).unwrap(), &ink), "and is in no other page's copy");
}

/// The pictures that `page` can draw, wherever its resources are written.
fn listed_pictures(document: &Document, page: usize) -> Option<usize> {
    let resources = page_value(document, page, b"Resources");
    let resources = document.dereference(&resources).ok()?.1.as_dict().ok()?;
    Some(document.dereference(resources.get(b"XObject").ok()?).ok()?.1.as_dict().ok()?.iter().filter(|(_, value)| value.as_reference().is_ok()).count())
}

/// `marked` or `marked_above` with `/Type /Pages` on the shared resources, or on the list of pictures in them.
fn typed_as_pages(above: bool, list: bool) -> Document {
    let mut document = if above { marked_above(false) } else { marked(false) };
    let first = document.get_pages()[&1];
    let mut target = crate::editor::inherited_at(&document, first, b"Resources").unwrap().unwrap().1.as_reference().unwrap();
    if list { target = document.get_dictionary(target).unwrap().get(b"XObject").unwrap().as_reference().unwrap(); }
    document.get_dictionary_mut(target).unwrap().set("Type", "Pages");
    document
}

#[test]
fn shared_resources_that_call_themselves_a_page_tree_stay_with_their_pages() {
    use crate::editor::PageEdit;
    for (above, list) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut moved = session(typed_as_pages(above, list));
        moved.apply(PageEdit::Move { from: 0, to: 5 }).unwrap();
        let mut deleted = session(typed_as_pages(above, list));
        deleted.apply(PageEdit::Delete { pages: vec![0] }).unwrap();
        let extracted = session(typed_as_pages(above, list)).export(Some(&[1, 2])).unwrap();
        let joined = crate::combine::assemble(&session(typed_as_pages(above, list)), &moved);
        let replaced = crate::combine::assemble_replacement(&session(typed_as_pages(above, list)), &session(sample()), 0, 1);
        for (output, pages, first, name) in [
            (moved.export(None).unwrap(), 6, 0, "move"), (deleted.export(None).unwrap(), 5, 0, "delete"), (extracted, 2, 0, "extract"),
            (joined.unwrap(), 12, 0, "combine"), (replaced.unwrap(), 11, 6, "replace"),
        ] {
            let copy = Document::load_mem(&output).unwrap();
            assert_eq!(copy.get_pages().len(), pages, "{name}");
            for page in first..pages { assert!(listed_pictures(&copy, page).is_some_and(|count| count >= 5), "{name}, {above}, {list}: page {page}"); }
            if matches!(name, "delete" | "extract" | "replace") { without_page_one(&output, name); }
        }
    }
}

#[test]
fn shared_resources_that_look_like_a_link_to_a_removed_page_stay_with_their_pages() {
    let mut document = marked(false);
    let first = document.get_pages()[&1];
    let resources = page_value(&document, 0, b"Resources").as_reference().unwrap();
    let resources = document.get_dictionary_mut(resources).unwrap();
    resources.set("Subtype", "Link");
    resources.set("Dest", vec![first.into(), "Fit".into()]);
    let mut source = session(document);
    source.apply(crate::editor::PageEdit::Delete { pages: vec![0] }).unwrap();
    let output = source.export(None).unwrap();
    let copy = Document::load_mem(&output).unwrap();
    for page in 0..5 { assert!(listed_pictures(&copy, page).is_some_and(|count| count >= 5), "page {page}"); }
    without_page_one(&output, "delete");
}

#[test]
fn pages_whose_resources_are_null_can_be_edited_again_after_a_save() {
    use crate::{editor::{CropBox, PageEdit}, fill_items::{FillKind, Mark}};
    let mut document = sample();
    for page in document.get_pages().into_values().take(2) { document.get_dictionary_mut(page).unwrap().set("Resources", Object::Null); }
    let mut first = session(document);
    first.apply(PageEdit::Move { from: 0, to: 5 }).unwrap();
    let mut second = EditSession::new(first.export(None).unwrap(), 6);
    second.apply(PageEdit::Move { from: 5, to: 0 }).unwrap();
    let place = CropBox { left: 50.0, bottom: 60.0, right: 150.0, top: 100.0 };
    let next = second.proposed_fill(0, place, 0, [0.0; 3], FillKind::Mark { mark: Mark::Tick, width: 2.0 }).unwrap(); second.commit_comments(next);
    let copy = Document::load_mem(&second.export(None).unwrap()).unwrap();
    assert_eq!(copy.get_pages().len(), 6);
    assert_eq!(listed_pictures(&copy, 0), Some(1), "the mark");
    assert_eq!(listed_pictures(&copy, 1), None);
}
