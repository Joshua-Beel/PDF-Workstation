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

/// The sample with one list of pictures for all pages. Page 1 draws `One`, page 2 `Two`, a form and a pattern, page 3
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
    let drawings = ["/One Do /Gone Do", "/Two Do /Outer Do", "/Three Do /Es#20cape Do"];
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
        super::drop_undrawn(&mut document);
        let mut output = Vec::new(); document.save_to(&mut output).unwrap();
        assert!(holds(&output, "ONLYPAGEONE"), "{tagged}");
    }
}

#[test]
fn names_are_read_with_their_escapes() {
    let mut found = std::collections::HashSet::new();
    super::names(b"q/Im#31 Do(/In a string)/Last", &mut found);
    for name in ["Im1", "Im#31", "In", "Last"] { assert!(found.contains(name.as_bytes()), "{name}"); }
}
