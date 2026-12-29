//! Tests for placed marks: the model, the strict content reader, the writer and the session around them. Every test
//! names the ruling condition it covers (SM7, A-1 to A-24).
use crate::editor::{CropBox, EditSession, PageEdit, PageSpec};
use crate::fill_content::{check_content, Work};
use crate::fill_items::{self, FillImage, FillItem, FillKind, FillText, Mark, Signature, Strokes};
use crate::fill_write::{self, FillNotice};
use crate::pdf_engine::PageFrame;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::sync::Arc;

const BOX: CropBox = CropBox { left: 50.0, bottom: 60.0, right: 150.0, top: 100.0 };
const BLACK: [f32; 3] = [0.0; 3];

fn manifest(path: &str) -> Vec<u8> { std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap() }
fn bytes(document: &mut Document) -> Vec<u8> { let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes }
fn tick() -> FillKind { FillKind::Mark { mark: Mark::Tick, width: 2.0 } }
fn typed(text: &str) -> FillKind { FillKind::Text(FillText { text: text.into(), size: 12.0 }) }
fn item(kind: FillKind) -> FillItem { FillItem { id: crate::comments::new_id().unwrap(), rect: BOX, turns: 0, colour: BLACK, kind } }
fn spec(source: usize, fills: Vec<FillItem>) -> PageSpec { PageSpec { source, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills } }
fn check(fills: Vec<FillItem>) -> Result<(), String> { fill_items::validate_plan(&[spec(0, fills)]) }

/// Bytes that compression cannot shorten, the same every time.
fn noise(length: usize, mut seed: u32) -> Vec<u8> { (0..length).map(|_| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed as u8 }).collect() }
fn picture(width: u32, height: u32, seed: u32) -> Arc<FillImage> { Arc::new(FillImage::from_rgba(width, height, &noise((width * height * 4) as usize, seed)).unwrap()) }

/// Two pages that share one indirect resource dictionary, whose `/XObject` is an object of its own.
fn two_pages(content: impl Fn(&mut Document) -> Object) -> (Document, [ObjectId; 2]) {
    let mut document = Document::with_version("1.4");
    let root = document.new_object_id();
    let picture = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()] }, b"0 0 10 10 re f".to_vec()));
    let objects = document.add_object(dictionary! { "PdfWorkstationMarks0" => picture });
    let font = dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" };
    let resources = document.add_object(dictionary! { "XObject" => objects, "Font" => dictionary! { "F1" => font } });
    let content = content(&mut document);
    let pages = [0, 1].map(|_| document.add_object(dictionary! { "Type" => "Page", "Parent" => root, "Contents" => content.clone() }));
    document.objects.insert(root, dictionary! { "Type" => "Pages", "Count" => 2, "Kids" => pages.map(Object::Reference).to_vec(), "Resources" => resources, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()] }.into());
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    document.trailer.set("Root", catalog);
    (document, pages)
}
const PLAIN: &[u8] = b"q 0.9 g 0 0 300 400 re f Q BT /F1 12 Tf 20 350 Td (Page) Tj ET /PdfWorkstationMarks0 Do";
fn plain_pages() -> (Document, [ObjectId; 2]) { two_pages(|document| document.add_object(Stream::new(Dictionary::new(), PLAIN.to_vec())).into()) }
/// A one-content-stream file whose first page holds `content`.
fn with_content(content: &[u8]) -> Vec<u8> { let content = content.to_vec(); bytes(&mut two_pages(|document| document.add_object(Stream::new(Dictionary::new(), content.clone())).into()).0) }

fn place(session: &mut EditSession, page: usize, kind: FillKind) -> String {
    let next = session.proposed_fill(page, BOX, 0, BLACK, kind).unwrap();
    session.commit_comments(next);
    session.plan[page].fills.last().unwrap().id.clone()
}

/// The placed text and marks of a saved page: the content of the form each `/Artifact` section draws.
fn drawn(document: &Document, page: ObjectId) -> Vec<String> {
    let contents = match document.get_dictionary(page).unwrap().get(b"Contents") { Ok(Object::Array(parts)) => parts.clone(), _ => return Vec::new() };
    let Some(last) = contents.last().and_then(|part| document.get_object(part.as_reference().ok()?).ok()?.as_stream().ok()) else { return Vec::new() };
    let text = String::from_utf8_lossy(&last.content).into_owned();
    let Some(name) = text.strip_prefix("\nQ\n/Artifact BMC\nq\n/").and_then(|text| text.strip_suffix(" Do\nQ\nEMC\n")) else { return Vec::new() };
    let resources = document.get_dictionary(page).unwrap().get(b"Resources").unwrap().as_dict().unwrap();
    let form = document.get_object(resources.get(b"XObject").unwrap().as_dict().unwrap().get(name.as_bytes()).unwrap().as_reference().unwrap()).unwrap().as_stream().unwrap();
    vec![String::from_utf8(form.content.clone()).unwrap()]
}
fn fields(source: Vec<u8>, pages: usize) -> Vec<crate::forms::FormField> { let form = crate::forms::FormDocument::query(&EditSession::new(source, pages), 1); assert_eq!(form.reason, None); form.fields }
fn marked_pages(bytes: &[u8]) -> Vec<bool> { let document = Document::load_mem(bytes).unwrap(); document.get_pages().values().map(|page| !drawn(&document, *page).is_empty()).collect() }

// The model.

#[test]
fn values_outside_the_limits_are_refused() {
    for kind in [typed("Jos\u{e9} 12/24"), tick(), FillKind::Signature(Signature::Text(FillText { text: "A Name".into(), size: 20.0 })), FillKind::Signature(Signature::Strokes(Arc::new(Strokes::new(vec![vec![(0.0, 0.0), (1.0, 1.0)], vec![(0.5, 0.5)]], 1.5).unwrap()))), FillKind::Signature(Signature::Image(picture(10, 5, 1)))] { check(vec![item(kind)]).unwrap(); }
    let refused = |change: &dyn Fn(&mut FillItem), reason: &str| { let mut item = item(typed("ok")); change(&mut item); let error = check(vec![item]).unwrap_err(); assert!(error.contains(reason), "{reason}: {error}"); };
    refused(&|item| item.id = "x".into(), "identifier");
    refused(&|item| item.rect.left = f32::NAN, "position");
    refused(&|item| item.rect.right = item.rect.left, "too small");
    refused(&|item| item.rect.right = 20_000.0, "too small or too large");
    refused(&|item| item.turns = 4, "position");
    refused(&|item| item.colour[1] = 1.1, "colour");
    refused(&|item| item.colour[1] = f32::NAN, "colour");
    refused(&|item| item.kind = typed(" "), "Type some text");
    refused(&|item| item.kind = typed(&"a".repeat(1_001)), "1000 characters");
    for text in ["a\nb", "\u{65e5}", "a\tb", "\u{2019}"] { refused(&|item| item.kind = typed(text), "Latin"); }
    refused(&|item| item.kind = typed("far too long for this small box"), "does not fit");
    refused(&|item| item.kind = FillKind::Text(FillText { text: "a".into(), size: 40.0 }), "does not fit");
    refused(&|item| item.kind = FillKind::Text(FillText { text: "a".into(), size: 1.0 }), "size");
    refused(&|item| item.kind = FillKind::Mark { mark: Mark::Box, width: 0.0 }, "line width");
    refused(&|item| { item.rect.top = item.rect.bottom + 2.0; item.kind = FillKind::Mark { mark: Mark::Box, width: 3.0 } }, "too wide");
    let twin = item(tick()); assert!(check(vec![twin.clone(), twin]).unwrap_err().contains("same identifier"));
    check((0..fill_items::MAX_ITEMS).map(|_| item(tick())).collect()).unwrap();
    assert!(check((0..=fill_items::MAX_ITEMS).map(|_| item(tick())).collect()).unwrap_err().contains("at most 1000"));
}

/// A-14, for the parts the model owns: values at and just over each limit.
#[test]
fn signature_limits_hold_at_and_just_over_each_value() {
    let stroke = |points: usize| vec![(0.5, 0.5); points];
    Strokes::new(vec![stroke(64); 128], 1.0).unwrap();
    for (strokes, width) in [(vec![stroke(1); 129], 1.0), (vec![stroke(8_193)], 1.0), (vec![], 1.0), (vec![vec![]], 1.0), (vec![vec![(1.01, 0.0)]], 1.0), (vec![vec![(f32::NAN, 0.0)]], 1.0), (vec![stroke(2)], 0.0), (vec![stroke(2)], 25.0)] { assert!(Strokes::new(strokes, width).is_err()); }
    let flat = |width: u32, height: u32| FillImage::from_rgba(width, height, &vec![255; (width * height * 4) as usize]);
    assert_eq!(flat(2_000, 500).unwrap().size(), (2_000, 500));
    for (width, height) in [(2_001, 1), (1, 2_001), (1_001, 1_000)] { assert!(flat(width, height).is_err(), "{width} by {height}"); }
    assert!(FillImage::from_rgba(u32::MAX, u32::MAX, &[]).is_err() && FillImage::from_rgba(0, 1, &[]).is_err() && FillImage::from_rgba(2, 2, &[0; 15]).is_err());
    assert!(FillImage::from_rgba(600, 600, &noise(600 * 600 * 4, 7)).err().unwrap().contains("too detailed"), "1.4 MB of noise is over 1 MiB");
    // 4 MiB over the document counts one picture once, however often it is placed.
    let large = picture(500, 500, 3); assert!(large.stored_bytes() > 990_000 && large.stored_bytes() <= fill_items::MAX_IMAGE_BYTES);
    let sign = |image: &Arc<FillImage>| item(FillKind::Signature(Signature::Image(image.clone())));
    check(vec![sign(&large); 1].into_iter().chain((0..9).map(|_| sign(&large))).collect()).unwrap();
    check((1..5).map(|seed| sign(&picture(500, 500, seed))).collect()).unwrap();
    assert!(check((1..6).map(|seed| sign(&picture(500, 500, seed))).collect()).unwrap_err().contains("too large together"));
}

/// A-16: neither the text nor the picture reaches a debug print, yet any change to them shows, because an OCR job
/// recognises its document by that print.
#[test]
fn debug_output_hides_the_content_and_still_tells_two_contents_apart() {
    let mut first = item(typed("Secret Name")); first.rect.right = 400.0;
    let mut second = first.clone(); second.kind = typed("Secret Nama");
    let print = format!("{:?}", spec(0, vec![first.clone()]));
    assert!(!print.contains("Secret") && !print.contains("Name"), "{print}");
    assert_ne!(format!("{first:?}"), format!("{second:?}"));
    second.kind = typed("Secret Name"); assert_eq!(format!("{first:?}"), format!("{second:?}"));
    second.id = crate::comments::new_id().unwrap(); let tag = |item: &FillItem| format!("{item:?}").split("tag").nth(1).unwrap().to_owned();
    assert_ne!(tag(&first), tag(&second), "the same text under another ID has another tag");
    let print = format!("{:?}", item(FillKind::Signature(Signature::Image(picture(20, 20, 5)))));
    assert!(print.len() < 400, "{print}");
}

// The strict reader.

/// A-8: one refused page for each thing content can leave open or close without opening. A-7: damaged content.
#[test]
fn unbalanced_or_damaged_content_is_refused() {
    for (content, reason) in [
        ("q", "graphics state open"), ("Q", "never saved"), ("q Q Q q", "never saved"),
        ("BT", "text object open"), ("ET", "never started"), ("BT BT ET ET", "inside another"),
        ("/Artifact BMC", "marked section"), ("/OC /Layer BDC 0 0 1 1 re f", "marked section"), ("EMC", "never started"),
        ("BX", "compatibility section open"), ("EX", "never started"),
        ("0 0 m 5 5 l", "path unfinished"), ("0 0 5 5 re", "path unfinished"), ("0 0 5 5 re W", "path unfinished"), ("W", "clip unfinished"),
        ("(abc", "certainty"), ("q (abc Q", "certainty"), ("<41", "certainty"), ("[(a) Tj", "certainty"), ("/P <</A 1 BDC EMC", "certainty"), ("q } Q", "certainty"), ("q ) Q", "certainty"),
        // One word to a viewer, two to a lenient reader.
        ("0q Q", "certainty"), ("q 0Q", "certainty"), ("q falseQ", "certainty"),
        ("BI /W 1 /H 1 /BPC 8 /CS /DeviceGray ID", "certainty"),
        ("BI /W 8 /H 1 /BPC 8 /CS /DeviceGray ID abcEI", "certainty"),
        ("BI /W 1 /H 1 /BPC 8 /CS /DeviceGray /F /AHx ID 00> EI", "certainty"),
        ("BI /W 1 /H 1 /BPC 8 /CS /Special ID a EI", "certainty"),
        ("BI /W 1 /Width 2 /H 1 /BPC 8 /CS /DeviceGray ID a EI", "certainty"),
        ("BI /W 2 /H 1 /BPC 8 /CS /DeviceGray ID  a EI", "certainty"),
        ("0 BI /W 1 /H 1 /BPC 8 /CS /DeviceGray ID a EI", "certainty"), ("ID", "certainty"), ("EI", "certainty"),
    ] {
        let error = check_content(content.as_bytes()).err().unwrap_or_else(|| panic!("accepted: {content}"));
        assert!(error.contains(reason), "{content}: {error}");
        // The whole route: refused when the mark is placed, with nothing changed (A-2).
        let mut session = EditSession::new(with_content(content.as_bytes()), 2);
        let plan = session.plan.clone();
        assert_eq!(session.proposed_fill(0, BOX, 0, BLACK, tick()).unwrap_err(), error, "{content}");
        assert_eq!((session.plan.clone(), session.revision, session.dirty()), (plan, 0, false));
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
    }
}

#[test]
fn balanced_content_is_accepted_and_inline_data_is_not_mistaken_for_operators() {
    // The strict reader cannot finish a comment without a line end. A page's parts are always joined with one.
    assert!(check_content(b"q Q % the end").is_err());
    check_content(b"q Q % the end\n").unwrap();
    for content in ["", " ", "% a comment\nq % another Q\nQ", "q Q", "q q Q Q 1 0 0 1 5 5 cm", "BT (a\\)b(c)) Tj [(x) -20 <41 42>] TJ T* (y) ' ET", "/P <</MCID 0 /X [1 2]>> BDC 0 0 1 1 re W n EMC", "BX odd EX", "0 0 1 1 re W* f*", "-.5 +3. 0 rg", "true false null sh"] { check_content(content.as_bytes()).unwrap_or_else(|error| panic!("{content}: {error}")); }
    // A-7: eight bytes of picture data that read like the end of the picture and an unbalanced restore.
    let inline = "q BI /W 8 /H 1 /BPC 8 /CS /DeviceGray ID x EI Q q\nEI Q";
    check_content(inline.as_bytes()).unwrap();
    assert!(check_content(format!("{inline} Q").as_bytes()).unwrap_err().contains("never saved"));
    let drawn = check_content(b"/A Do q /PdfWorkstationMarks7 Do Q").unwrap(); assert!(drawn.len() == 1 && drawn.contains(&7));
}

fn flate(plain: &[u8]) -> Vec<u8> { let mut stream = Stream::new(Dictionary::new(), plain.to_vec()); stream.compress().unwrap(); assert!(stream.dict.has(b"Filter")); stream.content }

/// A-7: every way a content stream can be stored, damaged, too large or missing.
#[test]
fn content_streams_are_decoded_strictly_and_joined_with_white_space() {
    let text = b"q 1 0 0 1 0 0 cm Q ".repeat(20);
    let packed = flate(&text);
    let place = |content: &dyn Fn(&mut Document) -> Object| { let session = EditSession::new(bytes(&mut two_pages(content).0), 2); session.proposed_fill(0, BOX, 0, BLACK, tick()).map(|_| ()) };
    let one = |filter: Object, content: Vec<u8>| place(&|document| document.add_object(Stream::new(dictionary! { "Filter" => filter.clone() }, content.clone())).into());
    let name = |name: &str| Object::Name(name.as_bytes().to_vec());
    one(name("FlateDecode"), packed.clone()).unwrap();
    one(name("FlateDecode"), [packed.clone(), b"\r\n".to_vec()].concat()).unwrap();
    one(vec![name("ASCII85Decode")].into(), ascii85(b"q Q")).unwrap();
    assert!(one(vec![name("ASCII85Decode")].into(), b"@v!~>".to_vec()).unwrap_err().contains("certainty"), "a letter outside the alphabet");
    one(vec![name("ASCII85Decode"), name("FlateDecode")].into(), ascii85(&packed)).unwrap();
    // Damage: garbage, cut short, a wrong checksum, a changed byte. lopdf alone returns text for most of these.
    let mut wrong_sum = packed.clone(); *wrong_sum.last_mut().unwrap() ^= 1;
    let mut changed = packed.clone(); changed[12] ^= 0x10;
    for damaged in [b"not compressed".to_vec(), packed[..packed.len() - 8].to_vec(), wrong_sum, changed, [packed.clone(), b"xx".to_vec()].concat()] { assert!(one(name("FlateDecode"), damaged).unwrap_err().contains("certainty")); }
    for other in ["LZWDecode", "RunLengthDecode", "DCTDecode", "Unknown"] { assert!(one(name(other), b"q Q".to_vec()).unwrap_err().contains("compression method"), "{other}"); }
    assert!(one(name("ASCII85Decode"), b"abc".to_vec()).unwrap_err().contains("certainty"), "no end mark");
    // Too large, packed and plain.
    assert!(one(name("FlateDecode"), flate(&vec![b' '; crate::fill_content::MAX_PAGE_CONTENT + 1])).unwrap_err().contains("too large"));
    assert!(one(Object::Null, vec![b' '; crate::fill_content::MAX_PAGE_CONTENT + 1]).unwrap_err().contains("too large"));
    // One operator over two streams, in a direct array and in an array of its own; a state saved in one part only.
    let parts = |document: &mut Document, parts: &[&[u8]]| -> Vec<Object> { parts.iter().map(|part| document.add_object(Stream::new(Dictionary::new(), part.to_vec())).into()).collect() };
    place(&|document| parts(document, &[b"q 1 0 0 1 10", b"10 cm", b"Q"]).into()).unwrap();
    place(&|document| { let parts = parts(document, &[b"q 1 0 0 1 10", b"10 cm Q"]); document.add_object(parts).into() }).unwrap();
    assert!(place(&|document| parts(document, &[b"q", b"q Q"]).into()).unwrap_err().contains("graphics state open"));
    assert!(place(&|document| parts(document, &[b"q (cut", b"here) Tj Q"]).into()).is_ok(), "a string over two streams reads with the joining space in it, as in a viewer");
    // A comment at the end of a part: some viewers join with a space, so the next part must not depend on it.
    place(&|document| parts(document, &[b"q Q % the end"]).into()).unwrap();
    place(&|document| parts(document, &[b"q (100%) Tj Q", b"q Q"]).into()).unwrap();
    place(&|document| parts(document, &[b"q % note\n", b"Q"]).into()).unwrap();
    assert!(place(&|document| parts(document, &[b"q % note", b"Q"]).into()).unwrap_err().contains("graphics state open"));
    // No content at all is an empty page. A part that is missing or not a stream is refused.
    for empty in [Object::Null, Object::Array(Vec::new())] { place(&|_| empty.clone()).unwrap(); }
    for bad in [Object::Integer(3), Object::Reference((9_000, 0)), vec![Object::Reference((9_000, 0))].into(), vec![Object::Null].into()] { assert!(place(&|_| bad.clone()).unwrap_err().contains("certainty")); }
    assert!(place(&|document| document.add_object(Stream::new(dictionary! { "F" => Object::string_literal("other.bin") }, b"q Q".to_vec())).into()).unwrap_err().contains("certainty"));
}

/// SM7 N1: the parser needs far more memory for a value than the value has bytes, so one operator may have only so
/// many of them, whatever kind they are. Content is otherwise parsed in parts, across which states still count.
#[test]
fn an_operator_with_too_many_values_is_refused_and_long_content_is_not() {
    for value in ["1 ", "[]", "/a", "()", "<>", "null ", "<<>>", "%\n"] {
        let error = check_content(format!("{}g", value.repeat(70_000)).as_bytes()).err().unwrap_or_else(|| panic!("accepted: {value}"));
        assert!(error.contains("too large"), "{value}: {error}");
    }
    check_content(format!("[{}] TJ", "1 ".repeat(50_000)).as_bytes()).unwrap();
    let long = "0 g BI /W 2 /H 1 /BPC 8 /CS /DeviceGray ID xQ EI ".repeat(20_000);
    check_content(format!("q {long} Q").as_bytes()).unwrap();
    assert!(check_content(format!("q {long}").as_bytes()).unwrap_err().contains("graphics state open"));
    assert!(check_content(format!("{long} 0q").as_bytes()).unwrap_err().contains("certainty"));
}

/// SM7 N2: a small file whose page names one stream of nothing but empty blocks again and again.
#[test]
fn a_stream_used_again_and_again_is_refused() {
    let mut empty = vec![0x78, 0x01]; empty.extend([0, 0, 0, 0xff, 0xff].repeat(200_000)); empty.extend([1, 0, 0, 0xff, 0xff, 0, 0, 0, 1]);
    let place = |times: usize| { let empty = empty.clone(); let source = bytes(&mut two_pages(move |document| { let id = document.add_object(Stream::new(dictionary! { "Filter" => "FlateDecode" }, empty.clone())); vec![Object::Reference(id); times].into() }).0); EditSession::new(source, 2).proposed_fill(0, BOX, 0, BLACK, tick()).map(|_| ()) };
    place(3).unwrap();
    assert!(place(200).unwrap_err().contains("too large"));
    // The reading stops at the limit, and all marked pages share one more.
    let (mut document, pages) = plain_pages();
    let plan = [spec(0, vec![item(tick())]), spec(1, vec![item(tick())])];
    let mut work = Work::new(); fill_write::write_within(&mut document.clone(), &plan, &pages, &mut work, None).unwrap();
    let both = work.total(); assert!(both > 2 * PLAIN.len());
    fill_write::write_within(&mut document.clone(), &plan, &pages, &mut Work::limited(both), None).unwrap();
    fill_write::write_within(&mut document.clone(), &plan[..1], &pages, &mut Work::limited(both - 1), None).unwrap();
    assert!(fill_write::write_within(&mut document, &plan, &pages, &mut Work::limited(both - 1), None).unwrap_err().contains("together"));
}

/// `/Resources null` means the entry is absent, so the parent's resources apply. Viewers differ, so the page is refused
/// when that matters.
#[test]
fn a_null_resource_entry_never_hides_inherited_resources() {
    let null = |inherited: bool, indirect: bool| {
        let (mut document, pages) = plain_pages();
        let null: Object = if indirect { document.add_object(Object::Null).into() } else { Object::Null };
        document.get_dictionary_mut(pages[0]).unwrap().set("Resources", null);
        if !inherited { let root = document.get_dictionary(pages[0]).unwrap().get(b"Parent").unwrap().as_reference().unwrap(); document.get_dictionary_mut(root).unwrap().remove(b"Resources"); }
        fill_write::write(&mut document, &[spec(0, vec![item(tick())])], &pages)
    };
    for indirect in [false, true] { assert!(null(true, indirect).unwrap_err().contains("resources")); null(false, indirect).unwrap(); }
}

/// A new or moved mark must lie on the part of the page that shows.
#[test]
fn a_mark_must_be_placed_on_the_visible_page() {
    let mut session = EditSession::new(bytes(&mut plain_pages().0), 2);
    let outside = CropBox { left: 280.0, bottom: 60.0, right: 320.0, top: 100.0 };
    assert!(session.proposed_fill(0, outside, 0, BLACK, tick()).unwrap_err().contains("visible part"));
    let id = place(&mut session, 0, tick());
    assert!(session.proposed_fill_update(&id, |item| item.rect = outside).unwrap_err().contains("visible part"));
    session.apply(PageEdit::Crop { page: 0, crop: CropBox { left: 100.0, bottom: 0.0, right: 300.0, top: 400.0 } }).unwrap();
    assert!(session.proposed_fill(0, BOX, 0, BLACK, tick()).unwrap_err().contains("visible part"));
    // A mark a later crop hides can still be recoloured.
    session.proposed_fill_update(&id, |item| item.colour = [1.0, 0.0, 0.0]).unwrap();
}

fn ascii85(data: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    for chunk in data.chunks(4) {
        let mut group = [0; 4]; group[..chunk.len()].copy_from_slice(chunk);
        let mut value = u32::from_be_bytes(group); let mut digits = [0; 5];
        for digit in digits.iter_mut().rev() { *digit = (value % 85) as u8 + b'!'; value /= 85; }
        output.extend(&digits[..chunk.len() + 1]);
    }
    output.extend(b"~>"); output
}

// The writer.

/// Every object that existed before is the same after, except the touched pages' `/Contents` and `/Resources`.
fn assert_only_pages_changed(before: &Document, after: &Document, touched: &[ObjectId]) {
    assert_eq!(before.trailer, after.trailer);
    for (id, old) in &before.objects {
        let new = &after.objects[id];
        if !touched.contains(id) { assert_eq!(old, new, "object {id:?}"); continue; }
        let (mut old, mut new) = (old.as_dict().unwrap().clone(), new.as_dict().unwrap().clone());
        for page in [&mut old, &mut new] { page.remove(b"Contents"); page.remove(b"Resources"); }
        assert_eq!(old, new, "page {id:?}");
    }
}

/// A-6, A-9 and A-10 on a file where everything is shared: content stream, content array, resources and the XObject
/// dictionary, with the writer's own name already taken.
#[test]
fn shared_and_inherited_objects_are_never_changed() {
    let parts = |document: &mut Document| [b"q 1 0 0 1 0 0".as_slice(), b"cm Q"].map(|part| Object::Reference(document.add_object(Stream::new(Dictionary::new(), part.to_vec())))).to_vec();
    for (before, pages) in [plain_pages(), two_pages(|document| { let parts = parts(document); document.add_object(parts).into() }), two_pages(|document| parts(document).into())] {
        let mut after = before.clone();
        fill_write::write(&mut after, &[spec(0, vec![item(tick()), item(typed("Text"))]), spec(1, vec![])], &pages).unwrap();
        assert_only_pages_changed(&before, &after, &pages[..1]);
        assert_eq!(before.objects[&pages[1]], after.objects[&pages[1]], "the other page");
        let page = after.get_dictionary(pages[0]).unwrap();
        let resources = page.get(b"Resources").unwrap().as_dict().unwrap();
        let objects = resources.get(b"XObject").unwrap().as_dict().unwrap();
        assert!(objects.len() == 2 && objects.has(b"PdfWorkstationMarks0") && objects.has(b"PdfWorkstationMarks1"), "the taken name is kept");
        assert!(resources.has(b"Font"), "the page's own resources are still there");
        let contents = page.get(b"Contents").unwrap().as_array().unwrap();
        let text = |object: &Object| after.get_object(object.as_reference().unwrap()).unwrap().as_stream().unwrap().content.clone();
        assert_eq!(text(&contents[0]), b"q\n");
        assert_eq!(text(contents.last().unwrap()), b"\nQ\n/Artifact BMC\nq\n/PdfWorkstationMarks1 Do\nQ\nEMC\n");
        let form = after.get_object(objects.get(b"PdfWorkstationMarks1").unwrap().as_reference().unwrap()).unwrap().as_stream().unwrap();
        check_content(&form.content).unwrap();
        let own = form.dict.get(b"Resources").unwrap().as_dict().unwrap();
        assert!(own.get(b"Font").unwrap().as_dict().unwrap().get(b"Regular").unwrap().as_dict().is_ok(), "the form carries its own font");
        assert_eq!(after.get_dictionary(pages[0]).unwrap().get(b"Contents").unwrap().as_array().unwrap().len() - 2, crate::fill_content::read_page(&before, before.get_dictionary(pages[0]).unwrap(), &mut Work::new()).unwrap().parts.len());
        // The result is itself content the reader accepts, so a saved copy can take marks again.
        crate::fill_content::read_page(&after, page, &mut Work::new()).unwrap();
    }
    // A name the page draws without defining it is not used either: it would start to draw our form.
    let mut document = Document::load_mem(&with_content(b"/PdfWorkstationMarks1 Do")).unwrap();
    let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
    fill_write::write(&mut document, &[spec(0, vec![item(tick())])], &pages).unwrap();
    assert!(document.get_dictionary(pages[0]).unwrap().get(b"Resources").unwrap().as_dict().unwrap().get(b"XObject").unwrap().as_dict().unwrap().has(b"PdfWorkstationMarks2"));
}

/// A-3 and A-10: a form, a tagged file with threads, and page labels, none of which take comments, take marks, and what
/// makes them special is the same afterwards.
#[test]
fn forms_tags_and_labels_take_marks_and_stay_the_same() {
    let tagged = {
        let (mut document, pages) = plain_pages();
        let root = document.new_object_id();
        let element = document.add_object(dictionary! { "Type" => "StructElem", "S" => "P", "P" => root, "Pg" => pages[0], "K" => 0 });
        document.objects.insert(root, dictionary! { "Type" => "StructTreeRoot", "K" => vec![element.into()], "ParentTree" => dictionary! { "Nums" => vec![0.into(), vec![element.into()].into()] } }.into());
        let catalog = document.catalog_mut().unwrap();
        catalog.set("StructTreeRoot", root); catalog.set("MarkInfo", dictionary! { "Marked" => true }); catalog.set("Threads", Object::Array(Vec::new()));
        document.get_dictionary_mut(pages[0]).unwrap().set("StructParents", 0);
        bytes(&mut document)
    };
    let files = [("form", manifest("tests/fixtures/reportlab-mixed-fields.pdf")), ("radio form", manifest("tests/fixtures/reportlab-radio-fields.pdf")), ("labels", manifest("tests/fixtures/reportlab-page-labels.pdf")), ("tagged", tagged), ("sample", manifest("resources/welcome.pdf"))];
    for (name, source) in files {
        let before = Document::load_mem(&source).unwrap();
        let pages: Vec<ObjectId> = before.get_pages().into_values().collect();
        let mut after = before.clone();
        fill_write::write(&mut after, &[spec(0, vec![item(tick())])], &pages).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_only_pages_changed(&before, &after, &pages[..1]);
        // Through the session: only marks are in the plan, it is dirty, and the copy is written.
        let mut session = EditSession::new(source.clone(), pages.len());
        assert!(!session.dirty() && session.note_source(&session.plan).unwrap().is_none());
        place(&mut session, 0, tick());
        assert!(session.dirty() && session.unsaved(), "{name}");
        let saved = session.export(None).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(marked_pages(&saved).iter().filter(|marked| **marked).count(), 1, "{name}");
        assert_eq!(marked_pages(&session.note_source(&session.plan).unwrap().unwrap()), marked_pages(&saved), "{name}: the preview shows what is saved");
        if name.ends_with("form") {
            let values = |source: Vec<u8>| fields(source, pages.len()).into_iter().map(|field| (field.name, field.value, field.checked, field.page)).collect::<Vec<_>>();
            assert!(!values(source.clone()).is_empty()); assert_eq!(values(source.clone()), values(saved.clone()), "{name}: field values");
        }
        assert_eq!(session.source, source); session.mark_saved(); assert!(!session.dirty());
    }
}

/// A-1, A-2, A-13: files that cannot take marks say why on the first try and keep the plan and the revision.
#[test]
fn refused_files_say_why_when_the_mark_is_placed() {
    let changed = |change: &dyn Fn(&mut Document)| { let (mut document, _) = plain_pages(); change(&mut document); bytes(&mut document) };
    let metadata = |text: Vec<u8>, dict: Dictionary| changed(&move |document: &mut Document| { let stream = document.add_object(Stream::new(dict.clone(), text.clone())); document.catalog_mut().unwrap().set("Metadata", stream); });
    let claim = "<x:xmpmeta xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\"><pdfaid:part>1</pdfaid:part></x:xmpmeta>";
    let encrypted = {
        let (mut document, _) = plain_pages();
        document.trailer.set("ID", vec![Object::string_literal("fill-test-id"), Object::string_literal("fill-test-id")]);
        let version = lopdf::EncryptionVersion::V2 { document: &document, owner_password: "owner", user_password: "", key_length: 128, permissions: lopdf::Permissions::all() };
        let state = lopdf::EncryptionState::try_from(version).unwrap(); document.encrypt(&state).unwrap(); bytes(&mut document)
    };
    for (name, source, reason) in [
        ("encrypted", encrypted, "Encrypted"),
        ("signature in the field", changed(&|document| { let field = document.add_object(dictionary! { "FT" => "Sig", "V" => dictionary! { "Type" => "Sig" } }); document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => vec![field.into()] }); }), "Signed or certified"),
        ("certified", changed(&|document| document.catalog_mut().unwrap().set("Perms", dictionary! {})), "Signed or certified"),
        ("XFA", changed(&|document| document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => Object::Array(Vec::new()), "XFA" => Object::string_literal("x") })), "XFA"),
        ("indirect XFA form", changed(&|document| { let form = document.add_object(dictionary! { "XFA" => Object::string_literal("x") }); document.catalog_mut().unwrap().set("AcroForm", form); }), "XFA"),
        ("PDF/A", metadata(claim.into(), Dictionary::new()), "PDF/A"),
        ("packed PDF/A", metadata(flate(claim.repeat(20).as_bytes()),dictionary! { "Filter" => "FlateDecode" }), "PDF/A"),
        ("UTF-16 PDF/A", metadata(claim.encode_utf16().flat_map(u16::to_be_bytes).collect(), Dictionary::new()), "PDF/A"),
        ("PDF/A output intent", changed(&|document| document.catalog_mut().unwrap().set("OutputIntents", vec![dictionary! { "S" => "GTS_PDFA1" }.into()])), "PDF/A"),
        ("unreadable metadata", metadata(b"x".to_vec(), dictionary! { "Filter" => "FlateDecode" }), "metadata"),
        ("unreadable resources", changed(&|document| { let page = document.get_pages()[&1]; document.get_dictionary_mut(page).unwrap().set("Resources", 3); }), "resources"),
    ] {
        let session = EditSession::new(source, 2);
        let plan = session.plan.clone();
        let error = session.proposed_fill(0, BOX, 0, BLACK, tick()).unwrap_err();
        assert!(error.contains(reason), "{name}: {error}");
        assert_eq!((session.plan.clone(), session.revision), (plan, 0), "{name}");
    }
    let empty = changed(&|document| { let field = document.add_object(dictionary! { "FT" => "Sig" }); document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => vec![field.into()], "SigFlags" => 1 }); });
    EditSession::new(empty, 2).proposed_fill(0, BOX, 0, BLACK, tick()).unwrap();
    let plain = metadata(b"<x:xmpmeta>plain</x:xmpmeta>".to_vec(), Dictionary::new());
    EditSession::new(plain, 2).proposed_fill(0, BOX, 0, BLACK, tick()).unwrap();
    assert!(EditSession::new(with_content(b""), 2).proposed_fill(2, BOX, 0, BLACK, tick()).unwrap_err().contains("out of range"));
}

/// A-16: the picture is plain colours and an opacity mask, stored once however often it is used.
#[test]
fn a_picture_becomes_colours_and_a_mask_and_is_stored_once() {
    let (mut document, pages) = plain_pages();
    let pixels = [[255, 0, 0, 255], [0, 255, 0, 128], [0, 0, 255, 0], [9, 8, 7, 255]].concat();
    let image = Arc::new(FillImage::from_rgba(2, 2, &pixels).unwrap());
    let sign = || item(FillKind::Signature(Signature::Image(image.clone())));
    fill_write::write(&mut document, &[spec(0, vec![sign(), sign()]), spec(1, vec![sign()])], &pages).unwrap();
    let images: Vec<&Stream> = document.objects.values().filter_map(|object| object.as_stream().ok()).filter(|stream| stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image")).collect();
    assert_eq!(images.len(), 2, "one picture and its mask");
    let by_colour = |colour: &[u8]| images.iter().find(|image| image.dict.get(b"ColorSpace").unwrap().as_name().unwrap() == colour).unwrap();
    assert_eq!(by_colour(b"DeviceRGB").decompressed_content().unwrap(), [255, 0, 0, 0, 255, 0, 255, 255, 255, 9, 8, 7], "the colour under a fully transparent pixel is not kept");
    assert_eq!(by_colour(b"DeviceGray").decompressed_content().unwrap(), [255, 128, 0, 255]);
    assert!(by_colour(b"DeviceRGB").dict.has(b"SMask"));
    let keys: Vec<_> = images.iter().flat_map(|image| image.dict.iter().map(|(key, _)| String::from_utf8_lossy(key).into_owned())).collect();
    assert!(keys.iter().all(|key| ["Type", "Subtype", "Width", "Height", "ColorSpace", "BitsPerComponent", "Filter", "Length", "SMask"].contains(&key.as_str())), "{keys:?}");
    assert!(FillImage::from_rgba(1, 1, &[1, 2, 3, 255]).unwrap().alpha().is_none(), "an opaque picture needs no mask");
}

// The session.

/// Undo, redo, change and delete, and marks that follow their page.
#[test]
fn marks_can_be_changed_deleted_undone_and_moved_with_their_page() {
    let mut session = EditSession::new(manifest("resources/welcome.pdf"), 6);
    let id = place(&mut session, 1, typed("First"));
    let next = session.proposed_fill_update(&id, |item| { item.kind = typed("Second"); item.id = "ignored".into(); }).unwrap(); session.commit_comments(next);
    assert_eq!(session.plan[1].fills[0].id, id);
    let same = session.proposed_fill_update(&id, |_| ()).unwrap(); assert_eq!(same, session.plan);
    assert!(session.proposed_fill_update(&id, |item| item.rect.right = item.rect.left).is_err());
    assert!(session.proposed_fill_update("unknown", |_| ()).unwrap_err().contains("no longer exists") && session.proposed_fill_delete("unknown").is_err());
    session.apply(PageEdit::Move { from: 1, to: 4 }).unwrap(); session.apply(PageEdit::Rotate { pages: vec![4], clockwise: true }).unwrap();
    assert_eq!(marked_pages(&session.export(None).unwrap()), [false, false, false, false, true, false]);
    let next = session.proposed_fill_delete(&id).unwrap(); session.commit_comments(next);
    assert_eq!(marked_pages(&session.export(None).unwrap()), [false; 6]);
    for _ in 0..5 { session.apply(PageEdit::Undo).unwrap(); }
    assert!(!session.dirty() && !session.can_undo() && session.note_source(&session.plan).unwrap().is_none());
    session.apply(PageEdit::Redo).unwrap(); assert!(session.dirty());
    session.apply(PageEdit::Delete { pages: vec![1] }).unwrap(); assert!(!fill_write::has_items(&session.plan), "deleting the page deletes its marks");
    session.apply(PageEdit::Undo).unwrap(); assert!(fill_write::has_items(&session.plan));
}

/// A-4 and A-5: every command either carries the marks into its result or refuses.
#[test]
fn every_command_carries_the_marks_or_refuses() {
    let source = manifest("resources/welcome.pdf");
    let mut session = EditSession::new(source.clone(), 6);
    place(&mut session, 0, tick()); place(&mut session, 3, typed("Kept"));
    let other = EditSession::new(source.clone(), 6);
    let count = |bytes: Vec<u8>| marked_pages(&bytes).iter().filter(|marked| **marked).count();
    assert_eq!(count(session.export(None).unwrap()), 2, "save");
    assert_eq!(marked_pages(&session.export(Some(&[3])).unwrap()), [true], "extract and split");
    assert_eq!(marked_pages(&session.export(Some(&[1, 2])).unwrap()), [false, false], "a selection without marks");
    assert_eq!(count(crate::combine::assemble(&session, &other).unwrap()), 2, "combine first");
    assert_eq!(count(crate::combine::assemble(&other, &session).unwrap()), 2, "combine second");
    assert_eq!(count(crate::combine::assemble_insertion(&other, &session, 1).unwrap()), 2, "insert");
    assert_eq!(count(crate::combine::assemble_replacement(&session, &other, 0, 1).unwrap()), 1, "replace one marked page");
    // Preview, print, page images and OCR all render this document.
    assert_eq!(count(session.note_source(&session.plan).unwrap().unwrap()), 2);
    // Fill forms, text edit and image edit work from the source bytes, so they refuse.
    assert!(crate::forms::FormDocument::parse(&session).err().unwrap().contains("Fill the form first"));
    assert!(session.plan[0].has_overlays() && !session.plan[0].is_untouched(0) && session.plan[1].is_untouched(1) && !session.plan[1].is_untouched(0));
    // Page labels are written next to the marks.
    session.label_edit(0, crate::page_label_edit::LabelOp::Set { start_page: 0, style: None, prefix: "A".into(), first: 1 }).unwrap();
    let saved = session.export(None).unwrap(); assert_eq!(count(saved.clone()), 2, "page labels");
    assert!(Document::load_mem(&saved).unwrap().catalog().unwrap().has(b"PageLabels"));
    // Marks next to the app's own annotations.
    let mut session = EditSession::new(source, 6);
    let next = session.proposed_comment(Some((0, BOX)), None, Some("note")).unwrap(); session.commit_comments(next);
    place(&mut session, 0, tick());
    // The saved copy, and what preview, print, page images and OCR render.
    for output in [session.export(None).unwrap(), session.note_source(&session.plan).unwrap().unwrap()] {
        let output = Document::load_mem(&output).unwrap(); let page = output.get_pages()[&1];
        assert!(!drawn(&output, page).is_empty() && output.get_dictionary(page).unwrap().has(b"Annots"));
    }
}

/// SM7 N4: a reference to a missing object means null, and must not end up naming one of the mark's objects. Page two
/// draws the missing object as a picture, so a wrong number would show the mark there.
#[test]
fn a_broken_reference_never_becomes_a_mark() {
    use crate::object_numbers_tests::{pdf, two_pages as numbered};
    for (xref, missing) in [(None, 7), (Some(7), 8), (Some(7), 9)] {
        let mut objects = numbered(6, "", &format!("/Resources << /XObject << /Ghost {missing} 0 R >> >>"));
        objects.last_mut().unwrap().1 = "<< /Length 9 >>\nstream\n/Ghost Do\nendstream".into();
        let mut session = EditSession::new(pdf(&objects, xref), 2);
        place(&mut session, 0, FillKind::Signature(Signature::Image(picture(4, 4, 5)))); place(&mut session, 0, typed("Name"));
        for output in [session.export(None).unwrap(), session.note_source(&session.plan).unwrap().unwrap()] {
            assert_eq!(marked_pages(&output), [true, false], "{xref:?}, {missing}");
            let document = Document::load_mem(&output).unwrap();
            let mut named = false; crate::object_numbers::for_each_reference(&document, &mut |number| named |= number == missing);
            assert!(named && !document.objects.keys().any(|id| id.0 == missing), "{xref:?}, {missing}");
        }
    }
}

/// A-2: a file with no object number left for the copy refuses the mark when it is placed, with the reason a save gives.
#[test]
fn a_mark_that_could_not_be_numbered_is_refused_when_placed() {
    use crate::object_numbers::{CEILING, NO_ROOM};
    use crate::object_numbers_tests::{pdf, two_pages as numbered};
    let session = EditSession::new(pdf(&numbered(CEILING, "", ""), Some(7)), 2);
    assert_eq!(session.proposed_fill(0, BOX, 0, BLACK, tick()).unwrap_err(), NO_ROOM);
    // An object up there that nothing uses is not in the copy, and one with a plain table needs no further number.
    let mut objects = numbered(6, "", ""); objects.push((CEILING, "<< >>".into()));
    for source in [pdf(&objects, Some(7)), pdf(&numbered(CEILING, "", ""), None)] {
        let mut session = EditSession::new(source, 2); place(&mut session, 0, tick());
        assert_eq!(marked_pages(&session.export(None).unwrap()), [true, false]);
    }
}

/// Marks next to a shape and a removed page: both survive, on the right page, in the copy and through undo and redo.
#[test]
fn marks_survive_with_a_shape_and_a_removed_page() {
    let mut session = EditSession::new(manifest("resources/welcome.pdf"), 6);
    let next = session.proposed_shape(1, crate::annotation_shapes::tests::square()).unwrap(); session.commit_comments(next);
    place(&mut session, 1, tick()); place(&mut session, 2, typed("Gone"));
    session.apply(PageEdit::Delete { pages: vec![2] }).unwrap();
    session.apply(PageEdit::Undo).unwrap(); session.apply(PageEdit::Redo).unwrap();
    let saved = session.export(None).unwrap();
    assert_eq!(marked_pages(&saved), [false, true, false, false, false]);
    let document = Document::load_mem(&saved).unwrap(); let page = document.get_pages()[&2];
    assert!(document.get_dictionary(page).unwrap().has(b"Annots"), "the shape");
    assert!(!document.objects.values().any(|object| object.as_stream().is_ok_and(|stream| stream.content.windows(8).any(|window| window == b"476F6E65"))), "the removed page's text is not in the copy");
}

/// A-5: form first and marks second works, and loses neither.
#[test]
fn a_filled_form_can_take_marks_afterwards() {
    let source = manifest("tests/fixtures/reportlab-plain-fields.pdf");
    let pages = Document::load_mem(&source).unwrap().get_pages().len();
    let field = fields(source.clone(), pages).into_iter().find(|field| field.checked.is_none() && field.radio.is_none() && field.choice.is_none()).unwrap().field_id;
    let (filled, _) = crate::forms::FormDocument::parse(&EditSession::new(source, pages)).unwrap().prepare(&[crate::forms::FieldValue::Text { field_id: field, value: "Typed".into() }]).unwrap();
    let mut session = EditSession::new(filled, pages);
    place(&mut session, 0, tick());
    let saved = session.export(None).unwrap();
    assert!(marked_pages(&saved)[0]);
    assert!(fields(saved, pages).iter().any(|field| field.value == "Typed"));
}

/// A-15: one signature and 100 small edits keep one picture in memory, and undo still reaches the start. Many
/// different pictures do not escape the budget.
#[test]
fn a_picture_is_shared_between_undo_steps_and_counted_once() {
    let mut session = EditSession::new(manifest("resources/welcome.pdf"), 6);
    let image = picture(500, 500, 11);
    let id = place(&mut session, 0, FillKind::Signature(Signature::Image(image.clone())));
    for step in 0..100 { let next = session.proposed_fill_update(&id, |item| { item.rect.left += 0.1; item.rect.right += 0.1; item.colour[0] = step as f32 / 100.0; }).unwrap(); session.commit_comments(next); }
    assert!(image.stored_bytes() * 100 > 32 * 1024 * 1024, "copies would not have fitted");
    let steps = std::iter::from_fn(|| session.apply(PageEdit::Undo).ok()).count();
    assert_eq!(steps, 101); assert!(!session.dirty());
    drop(session);
    assert_eq!(Arc::strong_count(&image), 1);
    let mut session = EditSession::new(manifest("resources/welcome.pdf"), 6);
    for seed in 1..60 { let next = session.proposed_fill(0, BOX, 0, BLACK, FillKind::Signature(Signature::Image(picture(500, 500, seed)))).unwrap(); session.commit_comments(next); let id = session.plan[0].fills[0].id.clone(); let next = session.proposed_fill_delete(&id).unwrap(); session.commit_comments(next); }
    let steps = std::iter::from_fn(|| session.apply(PageEdit::Undo).ok()).count();
    assert!(steps > 40 && steps < 80, "about 33 pictures of one megabyte fit in 32 MiB: {steps} steps");
}

/// A-11 and A-12: a later crop and an overlap with a field or annotation are reported, for the right marks only.
#[test]
fn hidden_and_covered_marks_are_reported() {
    let (mut document, pages) = plain_pages();
    let annotation = |document: &mut Document, extra: Dictionary| { let mut annotation = dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "Rect" => vec![140.into(), 90.into(), 200.into(), 120.into()] }; for (key, value) in extra.iter() { annotation.set(key.clone(), value.clone()); }Object::Reference(document.add_object(annotation)) };
    let field = annotation(&mut document, dictionary! {});
    document.get_dictionary_mut(pages[0]).unwrap().set("Annots", vec![field]);
    let quiet = [annotation(&mut document, dictionary! { "F" => 2 }), annotation(&mut document, dictionary! { "Subtype" => "Popup" }), annotation(&mut document, dictionary! { "Rect" => vec![150.into(), 60.into(), 200.into(), 100.into()] })];
    document.get_dictionary_mut(pages[1]).unwrap().set("Annots", quiet.to_vec());
    let mut session = EditSession::new(bytes(&mut document), 2);
    let (first, second) = (place(&mut session, 0, tick()), place(&mut session, 1, tick()));
    assert_eq!(session.fill_notices().unwrap(), [FillNotice::UnderAnnotation { page: 0, id: first.clone() }]);
    session.apply(PageEdit::Crop { page: 1, crop: CropBox { left: 100.0, bottom: 0.0, right: 300.0, top: 400.0 } }).unwrap();
    assert!(session.fill_notices().unwrap().contains(&FillNotice::HiddenByCrop { page: 1, id: second.clone(), wholly: false }));
    session.apply(PageEdit::Undo).unwrap(); session.apply(PageEdit::Crop { page: 1, crop: CropBox { left: 150.0, bottom: 0.0, right: 300.0, top: 400.0 } }).unwrap();
    assert!(session.fill_notices().unwrap().contains(&FillNotice::HiddenByCrop { page: 1, id: second, wholly: true }));
    assert_eq!(marked_pages(&session.export(None).unwrap()), [true, true], "a cropped mark is still in the copy");
    // An annotation list that cannot be read may cover anything.
    let (mut document, pages) = plain_pages(); document.get_dictionary_mut(pages[0]).unwrap().set("Annots", vec![Object::Integer(1)]);
    assert_eq!(fill_write::notices(&document, &[spec(0, vec![item(tick())])], &pages).unwrap().len(), 1);
}

// Rendering, through the app's own PDFium, in a child process because PDFium is bound once per process.

const CHILD: &str = "SM3_FILL_RENDER_CHILD";

/// A-11: at every page rotation and plan turn, with and without a crop, on a page with a `/UserUnit` and a media box
/// away from zero, a mark is where it was placed and stands upright. A-10 and A-12: everything outside its box, the
/// other page, and pages whose own content sets colours, clips and matrices render as before, with and without
/// annotations.
#[test]
fn marks_render_where_they_were_placed_and_change_nothing_else() {
    if std::env::var_os(CHILD).is_none() {
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fill_tests::marks_render_where_they_were_placed_and_change_nothing_else", "--nocapture", "--test-threads=1"]).env(CHILD, "1")).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("fill-render-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    use crate::pdf_engine::{planned_frame, EngineDocument, InProcessEngine, PageTarget, PdfEngine, RenderMode};
    const SIDE: usize = 400;
    let engine = InProcessEngine::bind(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll")).unwrap();
    let render = |bytes: &[u8], spec: &PageSpec, mode: RenderMode| { let document = engine.load_from_vec(bytes.to_vec(), None).unwrap(); let mut out = vec![0; SIDE * SIDE * 4]; document.render_bgra_into(PageTarget::Planned(spec), mode, SIDE as u32, SIDE as u32, &mut out).unwrap(); out };
    // Four corners in four colours show both the place and the way up.
    let corners = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 0, 255]];
    let mut pixels = Vec::new(); for y in 0..40 { for x in 0..40 { pixels.extend(corners[usize::from(y >= 20) * 2 + usize::from(x >= 20)]); } }
    let image = Arc::new(FillImage::from_rgba(40, 40, &pixels).unwrap());
    let mut checked = 0;
    for rotate in [0, 90, 180, 270] {
        // The page's own content ends with a colour, a line width and a matrix still set, which must not reach the mark.
        let (mut document, pages) = two_pages(|document| document.add_object(Stream::new(Dictionary::new(), b"0.8 g 10 20 280 380 re f 0 0 1 rg 9 w 3 0 0 3 40 -70 cm".to_vec())).into());
        for page in pages { let page = document.get_dictionary_mut(page).unwrap(); page.set("Rotate", rotate); page.set("UserUnit", 2); page.set("MediaBox", vec![10.into(), 20.into(), 310.into(), 420.into()]); }
        let source = bytes(&mut document);
        for turns in 0..4 { for crop in [None, Some(CropBox { left: 40.0, bottom: 70.0, right: 250.0, top: 400.0 })] {
            let mut session = EditSession::new(source.clone(), 2);
            session.plan[0].turns = turns; session.plan[0].crop = crop;
            let frame: PageFrame = planned_frame(&engine.load_from_vec(source.clone(), None).unwrap(), &session.plan[0]).unwrap();
            // A box that is square on the page, so the picture fills it.
            let (width, height) = { let a = frame.source_point(100.0, 100.0).unwrap(); let b = frame.source_point(150.0, 150.0).unwrap(); ((a.0 - b.0).abs(), (a.1 - b.1).abs()) };
            let (rect, item_turns) = fill_items::place(&frame, 0.3, 0.2, width, height).unwrap();
            let next = session.proposed_fill(0, rect, item_turns, BLACK, FillKind::Signature(Signature::Image(image.clone()))).unwrap(); session.commit_comments(next);
            let marked = session.note_source(&session.plan).unwrap().unwrap();
            for mode in [RenderMode::Viewer, RenderMode::Plain] {
                let (before, after) = (render(&source, &session.plan[0], mode), render(&marked, &session.plan[0], mode));
                let at = |x: f64, y: f64| { let index = ((y * SIDE as f64) as usize * SIDE + (x * SIDE as f64) as usize) * 4; [after[index + 2], after[index + 1], after[index]] };
                for (index, (x, y)) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)].into_iter().enumerate() { assert_eq!(at(0.3 + x * width, 0.2 + y * height), corners[index][..3], "rotate {rotate} turns {turns} crop {crop:?} corner {index}"); }
                for y in 0..SIDE { for x in 0..SIDE {
                    let (left, top) = (x as f64 / SIDE as f64, y as f64 / SIDE as f64); let edge = 2.0 / SIDE as f64;
                    if left > 0.3 - edge && left < 0.3 + width + edge && top > 0.2 - edge && top < 0.2 + height + edge { continue; }
                    let index = (y * SIDE + x) * 4; assert_eq!(before[index..index + 4], after[index..index + 4], "rotate {rotate} turns {turns} pixel {x},{y}");
                } }
                assert!(render(&source, &session.plan[1], mode) == render(&marked, &session.plan[1], mode), "the other page");
                checked += 1;
            }
            // The saved copy shows the page as the preview did.
            let saved = session.export(None).unwrap();
            assert!(render(&marked, &session.plan[0], RenderMode::Viewer) == render(&saved, &spec(0, vec![]), RenderMode::Viewer), "rotate {rotate} turns {turns} crop {crop:?}: the copy differs from the preview");
        } }
    }
    assert_eq!(checked, 64);
    // Typed and drawn marks, placed and then moved as the window asks for it: the ink is where it was asked for and
    // upright. An L has ink along its left and lower edges and none in its upper right.
    let mut placed = 0;
    for rotate in [0, 90, 180, 270] {
        let (mut document, pages) = two_pages(|document| document.add_object(Stream::new(Dictionary::new(), Vec::new())).into());
        for page in pages { let page = document.get_dictionary_mut(page).unwrap(); page.set("Rotate", rotate); page.set("MediaBox", vec![10.into(), 20.into(), 310.into(), 420.into()]); }
        let source = bytes(&mut document);
        for turns in 0..4 { for crop in [None, Some(CropBox { left: 40.0, bottom: 70.0, right: 250.0, top: 400.0 })] { for value in [
            serde_json::json!({ "x": 0.3, "y": 0.2, "colour": [0, 0, 0], "kind": { "text": { "text": "L", "size": 80 } } }),
            serde_json::json!({ "x": 0.3, "y": 0.2, "width": 0.3, "height": 0.25, "colour": [0, 0, 0], "kind": { "signatureDrawing": { "width": 4, "strokes": [[[0.05, 0.05], [0.05, 0.95], [0.95, 0.95]]] } } }),
        ] {
            let case = format!("rotate {rotate} turns {turns} crop {crop:?} {value}");
            let mut session = EditSession::new(source.clone(), 2); session.plan[0].turns = turns; session.plan[0].crop = crop;
            let frame: PageFrame = planned_frame(&engine.load_from_vec(source.clone(), None).unwrap(), &session.plan[0]).unwrap();
            let before = render(&source, &session.plan[0], RenderMode::Viewer);
            let upright = |plan: &[PageSpec], session: &EditSession, x: f64, y: f64| {
                let after = render(&session.note_source(plan).unwrap().unwrap(), &plan[0], RenderMode::Viewer);
                let ink: Vec<(usize, usize)> = (0..SIDE * SIDE).filter(|index| before[index * 4].abs_diff(after[index * 4]) > 96).map(|index| (index % SIDE, index / SIDE)).collect();
                let shown = crate::fill_input::listed(Some(&frame), 0, &plan[0]).remove(0).rect.unwrap();
                assert!((shown.x - x).abs() < 1e-3 && (shown.y - y).abs() < 1e-3, "{case}: listed at {}, {}", shown.x, shown.y);
                let (left, right, top, bottom) = (ink.iter().map(|at| at.0).min().unwrap(), ink.iter().map(|at| at.0).max().unwrap(), ink.iter().map(|at| at.1).min().unwrap(), ink.iter().map(|at| at.1).max().unwrap());
                let (side, edge) = (SIDE as f64, 2.0);
                assert!(left as f64 >= shown.x * side - edge && right as f64 <= (shown.x + shown.width) * side + edge && top as f64 >= shown.y * side - edge && bottom as f64 <= (shown.y + shown.height) * side + edge, "{case}: ink outside its box");
                let share = |across: std::ops::Range<f64>, down: std::ops::Range<f64>| { let (width, height) = ((right - left) as f64, (bottom - top) as f64); ink.iter().filter(|(x, y)| across.contains(&((x - left) as f64 / width)) && down.contains(&((y - top) as f64 / height))).count() };
                assert!(share(0.0..0.3, 0.1..0.6) > 20 && share(0.5..1.01, 0.8..1.01) > 20 && share(0.5..1.01, 0.0..0.6) == 0, "{case}: not upright");
            };
            let new = serde_json::from_value::<crate::fill_input::MarkInput>(value.clone()).unwrap().resolve(&Default::default()).unwrap();
            let (rect, item_turns) = new.placed(&frame).unwrap();
            let next = session.proposed_fill(0, rect, item_turns, new.colour, new.kind).unwrap(); upright(&next, &session, 0.3, 0.2); session.commit_comments(next);
            let change: crate::fill_input::MarkChange = serde_json::from_value(serde_json::json!({ "x": 0.1, "y": 0.45 })).unwrap();
            let mut moved = session.plan.clone(); let current = moved[0].fills[0].clone(); moved[0].fills[0] = change.applied(&frame, &current).unwrap();
            upright(&moved, &session, 0.1, 0.45); placed += 1;
        } } }
    }
    assert_eq!(placed, 64);
    // Text, marks and strokes leave ink, all of it inside their own box, on a form drawn with its fields.
    let source = manifest("tests/fixtures/reportlab-mixed-fields.pdf");
    let count = Document::load_mem(&source).unwrap().get_pages().len();
    let strokes = Arc::new(Strokes::new(vec![vec![(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)], vec![(0.5, 0.2)]], 3.0).unwrap());
    let kinds = [typed("\u{c5}gjpqy|\u{ce}\u{dc}/f"), FillKind::Signature(Signature::Text(FillText { text: "jf\u{c5}gpqy/\u{ce}f".into(), size: 14.0 })), tick(), FillKind::Mark { mark: Mark::Cross, width: 3.0 }, FillKind::Mark { mark: Mark::Dot, width: 1.0 }, FillKind::Mark { mark: Mark::Line, width: 4.0 }, FillKind::Mark { mark: Mark::Box, width: 4.0 }, FillKind::Signature(Signature::Strokes(strokes))];
    for kind in kinds {
        let mut session = EditSession::new(source.clone(), count);
        let (width, height) = match &kind { FillKind::Text(text) => text.extent(false), FillKind::Signature(Signature::Text(text)) => text.extent(true), _ => (60.0, 30.0) };
        let rect = CropBox { left: 300.0, bottom: 40.0, right: 300.0 + width, top: 40.0 + height };
        let next = session.proposed_fill(0, rect, 0, [1.0, 0.0, 0.0], kind).unwrap(); session.commit_comments(next);
        let frame = planned_frame(&engine.load_from_vec(source.clone(), None).unwrap(), &session.plan[0]).unwrap();
        let (a, b) = (frame.source_point(rect.left, rect.top).unwrap(), frame.source_point(rect.right, rect.bottom).unwrap());
        for mode in [RenderMode::Viewer, RenderMode::Plain] {
            let (before, after) = (render(&source, &session.plan[0], mode), render(&session.export(None).unwrap(), &session.plan[0], mode));
            let changed: Vec<(f64, f64)> = (0..SIDE * SIDE).filter(|index| before[index * 4..index * 4 + 4] != after[index * 4..index * 4 + 4]).map(|index| ((index % SIDE) as f64 / SIDE as f64, (index / SIDE) as f64 / SIDE as f64)).collect();
            assert!(!changed.is_empty()); let edge = 2.0 / SIDE as f64;
            assert!(changed.iter().all(|(x, y)| *x >= a.0 - edge && *x <= b.0 + edge && *y >= a.1 - edge && *y <= b.1 + edge));
        }
    }
    // A box exactly as large as the text asks for cuts no ink at the top, bottom or right: with more room there (the
    // text keeps its place) the page looks the same.
    let blank = with_content(b"");
    for oblique in [false, true] { for text in ["f", "/", "}", "\u{ce}", "\u{cf}", "\u{ee}", "\u{c5}W", "\u{c7}gj", "M\u{fe}\u{ff}"] {
        let text = FillText { text: text.into(), size: 80.0 };
        let (width, height) = text.extent(oblique);
        let shown = |room: f32| {
            let mut mark = item(if oblique { FillKind::Signature(Signature::Text(text.clone())) } else { FillKind::Text(text.clone()) });
            mark.rect = CropBox { left: 60.0, bottom: 150.0 - room, right: 60.0 + width + room, top: 150.0 + height + room };
            let mut document = Document::load_mem(&blank).unwrap(); let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
            fill_write::write(&mut document, &[spec(0, vec![mark])], &pages).unwrap(); render(&bytes(&mut document), &spec(0, vec![]), RenderMode::Viewer)
        };
        let (tight, roomy) = (shown(0.0), shown(40.0));
        let cut = tight.iter().zip(&roomy).filter(|(a, b)| a.abs_diff(**b) > 48).count();
        assert!(cut == 0 && tight.iter().any(|value| *value < 100), "{:?} oblique {oblique}: {cut} values differ", text.text);
    } }
    println!("fill-render-ok checked={checked}");
}

/// Every accepted character has a width, and a box exactly as large as `extent` asks for is accepted while a
/// slightly narrower one is refused. The render test checks that such a box does not cut the ink.
#[test]
fn text_boxes_are_measured_for_every_accepted_character() {
    for oblique in [false, true] {
        let all: String = (0x20u8..=0xff).map(char::from).filter(|character| crate::forms::latin_char(*character) && *character != ' ').collect();
        for character in all.chars() {
            let text = FillText { text: character.to_string(), size: 100.0 };
            let (width, height) = text.extent(oblique);
            assert!(width > 0.0 && (height - 115.6).abs() < 0.01, "{character}");
            let mut exact = item(if oblique { FillKind::Signature(Signature::Text(text)) } else { FillKind::Text(text) });
            exact.rect = CropBox { left: 0.0, bottom: 0.0, right: width, top: height };
            check(vec![exact.clone()]).unwrap();
            exact.rect.right -= 0.1; assert!(check(vec![exact]).is_err());
        }
    }
}

/// Eight pages share one list of 40 MiB, held by the page tree, by an object, or as the list of pictures alone.
#[test]
fn marks_on_pages_that_share_very_long_lists_are_refused_when_the_mark_is_placed() {
    for kind in ["page tree", "object", "pictures"] {
        let mut document = Document::with_version("1.4");
        let root = document.new_object_id();
        let large = dictionary! { "Private" => Object::string_literal(vec![b'x'; 40 * 1024 * 1024]) };
        let resources: Object = match kind { "page tree" => large.into(), "object" => document.add_object(large).into(), _ => { let list = document.add_object(large); dictionary! { "XObject" => list }.into() } };
        let content = document.add_object(Stream::new(Dictionary::new(), b"q Q".to_vec()));
        let pages: Vec<Object> = (0..8).map(|_| document.add_object(dictionary! { "Type" => "Page", "Parent" => root, "Contents" => content }).into()).collect();
        document.objects.insert(root, dictionary! { "Type" => "Pages", "Count" => 8, "Kids" => pages, "Resources" => resources, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()] }.into());
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
        document.trailer.set("Root", catalog);
        let mut session = EditSession::new(bytes(&mut document), 8);
        // Seven marked pages need six more copies, which fit; writing them all is left out here.
        let mut plan = session.plan.clone();
        for page in &mut plan[..7] { page.fills.push(item(tick())); }
        session.commit_comments(plan);
        let (before, revision) = (session.plan.clone(), session.revision);
        assert_eq!(session.proposed_fill(7, BOX, 0, BLACK, tick()).err().as_deref(), Some("The pages of this PDF share very long lists of fonts and pictures, and marks on this many pages would take up too much space. Nothing was changed. Save a copy with the marks made so far, then continue in that copy."), "{kind}");
        assert!(session.plan == before && session.revision == revision, "{kind}");
        session.apply(crate::editor::PageEdit::Undo).unwrap();
        // A few marks fit. In the saved copy those pages have their own lists, so only new pages count again.
        place(&mut session, 0, tick()); place(&mut session, 1, tick());
        let saved = Document::load_mem(&session.export(None).unwrap()).unwrap();
        let pages: Vec<ObjectId> = saved.get_pages().into_values().collect();
        for page in &pages[..2] { assert!(matches!(saved.get_dictionary(*page).unwrap().get(b"Resources").unwrap().as_dict().unwrap().get(b"XObject").unwrap(), Object::Dictionary(_)), "{kind}"); }
    }
}
