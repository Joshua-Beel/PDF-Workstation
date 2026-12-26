use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lopdf::{dictionary, Dictionary, EncryptionState, EncryptionVersion, IncrementalDocument, Permissions, Stream};

use super::*;
use crate::editor::PageEdit;
use crate::pdf_engine::{InProcessEngine, PageTarget, PdfEngine, RenderMode};
use crate::searchable_append_check::{BASE_CHANGED, NOT_EXPECTED};
use crate::searchable_layer::tests::{assert_words_in_place, bytes_of, document_of, four_words, in_child, lopdf_sizes, renders, VISIBLE};

/// Two pages with what a copy must keep: an outline, page labels, a link, a comment, a form field, a tag tree and
/// an attached file.
fn rich() -> Document {
    let mut document = document_of(&[(VISIBLE, vec![]), (VISIBLE, vec![])]);
    let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
    let area = |y: i64| -> Vec<Object> { vec![30.into(), y.into(), 200.into(), (y + 30).into()] };
    let link = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => area(200), "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://example.invalid/(a)") } });
    let note = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => area(300), "Contents" => Object::string_literal("A comment\\ with (marks)\r\n") });
    let field = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("name"), "V" => Object::string_literal("value"), "Rect" => area(400), "P" => pages[0] });
    document.get_object_mut(pages[0]).unwrap().as_dict_mut().unwrap().set("Annots", vec![link.into(), note.into(), field.into()]);
    let outlines = document.new_object_id();
    let item = document.add_object(dictionary! { "Title" => Object::string_literal("Second page"), "Parent" => outlines, "Dest" => vec![pages[1].into(), "Fit".into()] });
    document.objects.insert(outlines, dictionary! { "Type" => "Outlines", "First" => item, "Last" => item, "Count" => 1 }.into());
    let tags = document.add_object(dictionary! { "Type" => "StructTreeRoot" });
    let file = document.add_object(Stream::new(dictionary! { "Type" => "EmbeddedFile" }, b"attached".to_vec()));
    let spec = document.add_object(dictionary! { "Type" => "Filespec", "F" => Object::string_literal("a.txt"), "EF" => dictionary! { "F" => file } });
    let catalog = document.catalog_mut().unwrap();
    catalog.set("Outlines", outlines);
    catalog.set("PageLabels", dictionary! { "Nums" => vec![0.into(), dictionary! { "S" => "r" }.into()] });
    catalog.set("AcroForm", dictionary! { "Fields" => vec![field.into()] });
    catalog.set("StructTreeRoot", tags);
    catalog.set("MarkInfo", dictionary! { "Marked" => true });
    catalog.set("Names", dictionary! { "EmbeddedFiles" => dictionary! { "Names" => vec![Object::string_literal("a.txt"), spec.into()] } });
    let info = document.add_object(dictionary! { "Title" => Object::string_literal("Kept title") });
    document.trailer.set("Info", info);
    document.trailer.set("ID", vec![Object::string_literal("fixture-id-1"), Object::string_literal("fixture-id-2")]);
    document
}

fn classic(bytes: &[u8]) -> bool { bytes.windows(6).any(|window| window == b"\nxref\n") }

/// The same content as a file with a classic table, with a cross-reference stream, with object streams, and as an
/// updated file.
fn sources() -> Vec<(&'static str, Vec<u8>)> {
    let mut document = rich();
    document.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
    let table = bytes_of(document);
    assert!(classic(&table));
    let stream = bytes_of(rich());
    assert!(!classic(&stream));
    let mut modern = Vec::new();
    rich().save_modern(&mut modern).unwrap();
    let mut update = IncrementalDocument::create_from(table.clone(), Document::load_mem(&table).unwrap());
    let info = update.get_prev_documents().trailer.get(b"Info").unwrap().as_reference().unwrap();
    update.new_document.set_object(info, dictionary! { "Title" => Object::string_literal("Updated title") });
    let mut incremental = Vec::new();
    update.save_to(&mut incremental).unwrap();
    vec![("classic table", table), ("cross-reference stream", stream), ("object streams", modern), ("incremental", incremental)]
}

fn words_for(engine: &InProcessEngine, base: &[u8], pages: &[usize]) -> (Vec<(f32, f32)>, Vec<PageWords>) {
    let sizes: Vec<(f32, f32)> = engine.load_from_slice(base, None).unwrap().page_sizes().unwrap().into_iter().map(|size| (size.width, size.height)).collect();
    let words = pages.iter().map(|page| PageWords { page: *page, words: four_words(f64::from(sizes[*page].0), f64::from(sizes[*page].1)) }).collect();
    (sizes, words)
}

/// The update written again after `change`, by the same writer, so only the change itself can be refused.
fn rewritten(base: &[u8], good: &[u8], change: impl FnOnce(&mut BTreeMap<ObjectId, Object>, &Document)) -> Vec<u8> {
    let (old, new) = (read::admitted(base).unwrap(), read::admitted(good).unwrap());
    let mut objects: BTreeMap<ObjectId, Object> = new.objects.iter()
        .filter(|(id, object)| old.objects.get(id) != Some(object) && object.type_name().ok() != Some(b"XRef".as_slice()))
        .map(|(id, object)| (*id, object.clone())).collect();
    change(&mut objects, &old);
    written(base, objects, None)
}

/// `base` and `objects` as the writer puts them out, with its own `max_id` unless one is given.
fn written(base: &[u8], objects: BTreeMap<ObjectId, Object>, max_id: Option<u32>) -> Vec<u8> {
    let mut document = read::admitted(base).unwrap();
    let numbers = crate::object_numbers::reserve(&mut document);
    let max_id = max_id.unwrap_or_else(|| last_number(&document, &objects, &numbers).unwrap());
    let mut bytes = Vec::new();
    assemble(base.to_vec(), document, objects, max_id).unwrap().save_to(&mut bytes).unwrap();
    bytes
}

/// `bytes` with the last `find` after `from` replaced.
fn patched(bytes: &[u8], from: usize, find: &str, replace: &str) -> Vec<u8> {
    let at = from + bytes[from..].windows(find.len()).rposition(|window| window == find.as_bytes()).unwrap_or_else(|| panic!("{find:?} is not in {}", String::from_utf8_lossy(&bytes[from..])));
    [&bytes[..at], replace.as_bytes(), &bytes[at + find.len()..]].concat()
}

fn find(objects: &BTreeMap<ObjectId, Object>, wanted: impl Fn(&Object) -> bool) -> ObjectId { *objects.iter().find(|(_, object)| wanted(object)).unwrap().0 }
fn is_page(object: &Object) -> bool { object.type_name().ok() == Some(b"Page".as_slice()) }
fn is_text(object: &Object) -> bool { matches!(object, Object::Stream(stream) if stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()).starts_with(b"q\n")) }
fn dict(objects: &mut BTreeMap<ObjectId, Object>, id: ObjectId) -> &mut Dictionary { objects.get_mut(&id).unwrap().as_dict_mut().unwrap() }
fn retext(objects: &mut BTreeMap<ObjectId, Object>, change: impl FnOnce(String) -> String) {
    let id = find(objects, is_text);
    let Object::Stream(stream) = &objects[&id] else { unreachable!() };
    let text = String::from_utf8(stream.decompressed_content().unwrap_or_else(|_| stream.content.clone())).unwrap();
    objects.insert(id, Object::Stream(Stream::new(dictionary! {}, change(text).into_bytes())));
}

const APPEND_CHILD: &str = "SM4_APPEND_CHILD";
const APPEND_NAME: &str = "searchable_append::tests::the_copy_is_the_export_and_only_added_text";

#[test]
fn the_copy_is_the_export_and_only_added_text() {
    in_child(APPEND_CHILD, APPEND_NAME, "append-ok", |engine| {
        let folder = tempfile::tempdir().unwrap();
        for (label, source) in sources() {
            let mut session = EditSession::new(source.clone(), 2);
            // An unsaved change is part of the copy.
            session.apply(PageEdit::Rotate { pages: vec![1], clockwise: true }).unwrap();
            let base = base_bytes(&session, &engine.load_from_slice(&source, None).unwrap()).unwrap_or_else(|reason| panic!("{label}: {reason}"));
            assert_eq!(classic(&base), classic(&source), "{label}");
            let (sizes, words) = words_for(engine, &base, &[0, 1]);
            let appended = append(&base, &sizes, &words).unwrap_or_else(|reason| panic!("{label}: {reason}"));
            assert_eq!(appended.pages, vec![0, 1], "{label}: {:?}", appended.left_out);
            assert!(appended.bytes == append(&base, &sizes, &words).unwrap().bytes, "{label}: not the same bytes twice");
            let path = folder.path().join(format!("{label}.part"));
            append_new(&path, base.clone(), &sizes, &words).unwrap();
            let sealed = verify(&path, base.len(), &sha256(&base), &words).unwrap_or_else(|reason| panic!("{label}: {reason}"));
            assert!(sealed.bytes == appended.bytes && sealed.bytes.starts_with(&base), "{label}");
            assert!(renders(engine, &base) == renders(engine, &sealed.bytes), "{label}: a pixel changed");
            for entry in &words { assert_words_in_place(engine, &sealed.bytes, entry.page, &entry.words, label); }

            // One page with text: the other page is not written at all.
            let one = [PageWords { page: 1, words: words[1].words.clone() }];
            let partial = append(&base, &sizes, &one).unwrap();
            let path = folder.path().join(format!("{label} one.part"));
            write_new(&path, &partial.bytes).unwrap();
            drop(verify(&path, base.len(), &sha256(&base), &one).unwrap_or_else(|reason| panic!("{label}: {reason}")));
        }
    });
}

#[test]
fn anything_but_added_text_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    for (label, source) in sources() {
        let session = EditSession::new(source, 2);
        let base = session.export(None).unwrap();
        let sizes = lopdf_sizes(&read::admitted(&base).unwrap());
        let words = [PageWords { page: 0, words: four_words(612.0, 792.0) }];
        let good = append(&base, &sizes, &words).unwrap().bytes;
        let hash = sha256(&base);
        let mut count = 0;
        let mut checked = |bytes: &[u8]| {
            count += 1;
            let path = folder.path().join(format!("{label} {count}.part"));
            write_new(&path, bytes).unwrap();
            verify(&path, base.len(), &hash, &words).map(|_| ())
        };
        assert_eq!(checked(&good), Ok(()), "{label}");
        assert_eq!(checked(&rewritten(&base, &good, |_, _| ())), Ok(()), "{label}: the harness itself");

        let mut changed = good.clone();
        changed[base.len() / 2] ^= 1;
        assert_eq!(checked(&changed), Err(BASE_CHANGED.into()), "{label}");
        assert_eq!(checked(&good[..base.len()]), Err(BASE_CHANGED.into()), "{label}");

        let after = base.len() + 1;
        for (name, bytes) in [
            ("a byte at the end", [&good[..], b"\n"].concat()),
            ("a short end", good[..good.len() - 5].to_vec()),
            ("a comment among the objects", [&good[..after], b"%x\n", &good[after..]].concat()),
            ("a second update", [&good[..], &good[base.len()..]].concat()),
        ] { assert_eq!(checked(&bytes), Err(NOT_EXPECTED.into()), "{label}: {name}"); }

        type Change = Box<dyn FnOnce(&mut BTreeMap<ObjectId, Object>, &Document)>;
        let mutations: Vec<(&str, Change)> = vec![
            ("an extra object", Box::new(|objects, old| { objects.insert((old.max_id + 50, 0), dictionary! { "S" => "JavaScript" }.into()); })),
            ("the catalog with an action", Box::new(|objects, old| {
                let id = old.trailer.get(b"Root").unwrap().as_reference().unwrap();
                let mut catalog = old.get_dictionary(id).unwrap().clone();
                catalog.set("OpenAction", dictionary! { "S" => "Named", "N" => "Print" });
                objects.insert(id, catalog.into());
            })),
            ("a page that got no text", Box::new(|objects, old| { let id = *old.get_pages().values().nth(1).unwrap(); objects.insert(id, old.objects[&id].clone()); })),
            ("a turned page", Box::new(|objects, _| { let id = find(objects, is_page); dict(objects, id).set("Rotate", 180); })),
            ("an added annotation", Box::new(|objects, _| { let id = find(objects, is_page); dict(objects, id).set("Annots", Vec::<Object>::new()); })),
            ("the original content dropped", Box::new(|objects, _| { let id = find(objects, is_page); let contents = dict(objects, id).get(b"Contents").unwrap().as_array().unwrap()[..1].to_vec(); dict(objects, id).set("Contents", contents); })),
            ("the text drawn after the page", Box::new(|objects, _| { let id = find(objects, is_page); let mut contents = dict(objects, id).get(b"Contents").unwrap().as_array().unwrap().clone(); contents.reverse(); dict(objects, id).set("Contents", contents); })),
            ("an original stream replaced", Box::new(|objects, _| { let id = find(objects, is_page); let original = dict(objects, id).get(b"Contents").unwrap().as_array().unwrap()[1].as_reference().unwrap(); objects.insert(original, Object::Stream(Stream::new(dictionary! {}, Vec::new()))); })),
            ("an added resource", Box::new(|objects, _| { let id = find(objects, |object| object.as_dict().is_ok_and(|d| d.has(b"ExtGState"))); dict(objects, id).set("XObject", Dictionary::new()); })),
            ("a second font name", Box::new(|objects, _| {
                let id = find(objects, |object| object.as_dict().is_ok_and(|d| d.has(b"ExtGState")));
                let mut fonts = dict(objects, id).get(b"Font").unwrap().as_dict().unwrap().clone();
                let added = fonts.get(b"PdfWsOcr0").unwrap().clone();
                fonts.set("Other", added);
                dict(objects, id).set("Font", fonts);
            })),
            ("a changed character map", Box::new(|objects, _| {
                let id = find(objects, |object| matches!(object, Object::Stream(stream) if stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()).starts_with(b"/CIDInit")));
                objects.insert(id, Object::Stream(Stream::new(dictionary! {}, b"/CIDInit".to_vec())));
            })),
            ("another operator", Box::new(|objects, _| retext(objects, |text| text.replace("ET\n", "ET\n/X Do\n")))),
            ("visible text", Box::new(|objects, _| retext(objects, |text| text.replace("3 Tr", "0 Tr")))),
            ("content after the end", Box::new(|objects, _| retext(objects, |text| format!("{text}0 0 9 9 re f\n")))),
            ("a script under /Length1 on the text", Box::new(|objects, _| {
                let id = find(objects, is_text);
                let Some(Object::Stream(stream)) = objects.get_mut(&id) else { unreachable!() };
                stream.dict.set("Length1", dictionary! { "S" => "JavaScript" });
            })),
            ("data after the compressed text", Box::new(|objects, _| {
                let id = find(objects, is_text);
                let Object::Stream(stream) = &objects[&id] else { unreachable!() };
                let text = stream.decompressed_content().unwrap_or_else(|_| stream.content.clone());
                let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                std::io::Write::write_all(&mut encoder, &text).unwrap();
                let mut content = encoder.finish().unwrap();
                content.extend_from_slice(b"hidden");
                objects.insert(id, Object::Stream(Stream::new(dictionary! { "Filter" => "FlateDecode" }, content).with_compression(false)));
            })),
            ("new resources under a used number", Box::new(|objects, old| {
                let used = old.trailer.get(b"Info").unwrap().as_reference().unwrap();
                let id = find(objects, |object| object.as_dict().is_ok_and(|d| d.has(b"ExtGState")));
                let resources = objects.remove(&id).unwrap();
                objects.insert(used, resources);
                let page = find(objects, is_page);
                dict(objects, page).set("Resources", used);
            })),
        ];
        for (name, change) in mutations {
            let bytes = rewritten(&base, &good, change);
            assert_eq!(checked(&bytes), Err(NOT_EXPECTED.into()), "{label}: {name}");
        }

        // Changes to the table and the trailer, made in the bytes.
        let size = read::admitted(&good).unwrap().trailer.get(b"Size").unwrap().as_i64().unwrap();
        let (size_key, more) = (format!("/Size {size}"), format!("/Size {}", size + 1));
        let mut tampered = vec![("a wrong /Size", patched(&good, base.len(), &size_key, &more))];
        if classic(&base) {
            for (name, key) in [("a script under /W", "/W<</S/JavaScript/JS(x)>>"), ("/Type in a trailer", "/Type/XRef"), ("/Index in a trailer", "/Index[0 1]"), ("/Length in a trailer", "/Length 1"), ("another trailer key", "/Foo 1")] {
                tampered.push((name, patched(&good, base.len(), &size_key, &format!("{key}{size_key}"))));
            }
            tampered.push(("a freed object", patched(&good, base.len(), "trailer", "7 1\n0000000000 65535 f \ntrailer")));
            let mut moved = good.clone();
            let entry = base.len() + good[base.len()..].windows(10).rposition(|window| window == b" 00000 n \n").unwrap();
            moved[entry - 1] ^= 1;
            tampered.push(("a wrong offset in the table", moved));
        } else {
            tampered.push(("another trailer key", patched(&good, base.len(), &size_key, &format!("/Foo 1{size_key}"))));
            tampered.push(("another /W", patched(&good, base.len(), "/W[1 4 2]", "/W[1 4 3]")));
            let mut moved = good.clone();
            let entries = base.len() + good[base.len()..].windows(7).rposition(|window| window == b"stream\n").unwrap() + 7;
            moved[entries + 4] ^= 1;
            tampered.push(("a wrong offset in the stream", moved));
        }
        for (name, bytes) in tampered { assert_eq!(checked(&bytes), Err(NOT_EXPECTED.into()), "{label}: {name}"); }

        // The number of the cross-reference stream. A free one far off is accepted, so the change of number is
        // itself sound; the number of an object of the base is refused.
        if !classic(&base) {
            let old = read::admitted(&base).unwrap();
            let new = read::admitted(&good).unwrap();
            let objects: BTreeMap<ObjectId, Object> = new.objects.iter()
                .filter(|(id, object)| old.objects.get(id) != Some(object) && object.type_name().ok() != Some(b"XRef".as_slice()))
                .map(|(id, object)| (*id, object.clone())).collect();
            let highest = old.objects.keys().chain(objects.keys()).map(|id| id.0).max().unwrap();
            let listed = old.trailer.get(b"Size").unwrap().as_i64().unwrap();
            let numbered = |number: u32| {
                let bytes = written(&base, objects.clone(), Some(number - 1));
                let expected = listed.max(i64::from(highest) + 1).max(i64::from(number) + 1);
                patched(&bytes, base.len(), &format!("/Size {}", number + 1), &format!("/Size {expected}"))
            };
            assert_eq!(checked(&numbered(highest + 5)), Ok(()), "{label}: a free number");
            let used = old.trailer.get(b"Info").unwrap().as_reference().unwrap().0;
            assert_eq!(checked(&numbered(used)), Err(NOT_EXPECTED.into()), "{label}: the table's number is in use");
        }

        // Both pages with text: one font for the whole copy.
        let both = [PageWords { page: 0, words: four_words(612.0, 792.0) }, PageWords { page: 1, words: four_words(612.0, 792.0) }];
        let two = append(&base, &sizes, &both).unwrap().bytes;
        let path = folder.path().join(format!("{label} both.part"));
        write_new(&path, &two).unwrap();
        drop(verify(&path, base.len(), &hash, &both).unwrap_or_else(|reason| panic!("{label}: {reason}")));
        let second_font = rewritten(&base, &two, |objects, old| {
            let shared = find(objects, |object| object.as_dict().is_ok_and(|d| d.has(b"ExtGState")));
            let mut resources = objects[&shared].as_dict().unwrap().clone();
            let mut fonts = resources.get(b"Font").unwrap().as_dict().unwrap().clone();
            let other = fonts.get(b"F1").unwrap().clone();
            fonts.set("PdfWsOcr0", other);
            resources.set("Font", fonts);
            let new = (objects.keys().next_back().unwrap().0 + 1, 0);
            objects.insert(new, resources.into());
            let page = *old.get_pages().values().nth(1).unwrap();
            dict(objects, page).set("Resources", new);
        });
        let path = folder.path().join(format!("{label} two fonts.part"));
        write_new(&path, &second_font).unwrap();
        assert_eq!(verify(&path, base.len(), &hash, &both).err(), Some(NOT_EXPECTED.into()), "{label}: a second font");

        assert!(same_page_count(&good, 2).is_ok());
        assert_eq!(same_page_count(&good, 3), Err(NOT_EXPECTED.into()), "{label}");
    }
}

#[test]
fn a_sealed_copy_cannot_be_written_and_an_open_writer_cannot_be_sealed() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("copy.part");
    write_new(&path, b"bytes").unwrap();
    assert!(write_new(&path, b"other").is_err(), "an existing file is never replaced");
    let writer = OpenOptions::new().write(true).open(&path).unwrap();
    assert!(seal(&path).is_err());
    drop(writer);
    let sealed = seal(&path).unwrap();
    assert!(OpenOptions::new().write(true).open(&path).is_err());
    assert!(std::fs::rename(&path, folder.path().join("copy.pdf")).is_err(), "another program cannot move it away and put a file in its place");
    assert_eq!(sealed.bytes, b"bytes");
}

pub(crate) fn restricted(permissions: Permissions) -> Vec<u8> {
    let mut document = rich();
    let state = EncryptionState::try_from(EncryptionVersion::V2 { document: &document, owner_password: "owner", user_password: "", key_length: 128, permissions }).unwrap();
    document.encrypt(&state).unwrap();
    bytes_of(document)
}

const REFUSAL_CHILD: &str = "SM4_APPEND_REFUSAL_CHILD";
const REFUSAL_NAME: &str = "searchable_append::tests::a_protected_or_signed_document_gives_no_base";

#[test]
fn a_protected_or_signed_document_gives_no_base() {
    in_child(REFUSAL_CHILD, REFUSAL_NAME, "refusals-ok", |engine| {
        let refusal = |source: Vec<u8>, unlocked: bool| {
            let mut session = EditSession::new(source.clone(), 2);
            if unlocked { session.mark_owner_unlocked(source.len()); }
            base_bytes(&session, &engine.load_from_slice(&source, None).unwrap()).err()
        };
        assert_eq!(refusal(bytes_of(rich()), false), None);
        assert!(refusal(bytes_of(rich()), true).unwrap().contains("unlocked"));
        assert_eq!(refusal(restricted(Permissions::PRINTABLE), false).unwrap(), PROTECTED);
        assert_eq!(refusal(restricted(Permissions::all()), false).unwrap(), PROTECTED);
        let mut certified = rich();
        certified.catalog_mut().unwrap().set("Perms", Dictionary::new());
        assert!(refusal(bytes_of(certified), false).unwrap().contains("Signed"));
    });
}

#[test]
fn nothing_is_made_when_no_page_can_take_text() {
    let base = bytes_of(document_of(&[(VISIBLE, vec![("Rotate", 45.into())])]));
    let words = [PageWords { page: 0, words: four_words(612.0, 792.0) }];
    assert_eq!(append(&base, &[(612.0, 792.0)], &words).err().unwrap(), NO_TEXT);
}

/// The check over real files. `SM4_KEEP_PAGES_FILES` names a text file of paths (read only); the run stops after
/// `SM4_KEEP_PAGES_SECONDS`. It prints counts and the app's own refusal texts, never a name or a page's text.
#[test]
#[ignore = "needs a list of real files"]
fn real_files_keep_every_pixel() {
    let Some(list) = std::env::var_os("SM4_KEEP_PAGES_FILES") else { return };
    let seconds: u64 = std::env::var("SM4_KEEP_PAGES_SECONDS").ok().and_then(|value| value.parse().ok()).unwrap_or(540);
    let paths: Vec<PathBuf> = std::fs::read_to_string(list).unwrap().lines().filter(|line| !line.trim().is_empty()).map(PathBuf::from).collect();
    let engine = InProcessEngine::bind(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll")).unwrap();
    let folder = tempfile::tempdir().unwrap();
    let started = std::time::Instant::now();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (index, path) in paths.iter().enumerate() {
        if started.elapsed().as_secs() >= seconds { break; }
        let mut add = |key: &str, by: usize| *counts.entry(key.to_owned()).or_default() += by;
        add("files", 1);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| real_file(&engine, path, &folder.path().join(format!("{index}.part")))));
        match outcome {
            Ok(Ok(found)) => for (key, by) in found { add(key, by) },
            Ok(Err(reason)) => add(&format!("refused: {}", reason.chars().take(90).collect::<String>()), 1),
            Err(_) => add("panicked", 1),
        }
        let _ = std::fs::remove_file(folder.path().join(format!("{index}.part")));
        println!("progress {counts:?} seconds={}", started.elapsed().as_secs());
    }
    println!("done {counts:#?}");
}

fn real_file(engine: &InProcessEngine, path: &Path, part: &Path) -> Result<Vec<(&'static str, usize)>, String> {
    if std::fs::metadata(path).map_err(|_| "unreadable".to_owned())?.len() > 100 * 1024 * 1024 { return Err("over 100 MiB, not tried".into()); }
    let source = std::fs::read(path).map_err(|_| "unreadable".to_owned())?;
    let original = engine.load_from_slice(&source, None).map_err(|_| "the engine cannot open it without a password".to_owned())?;
    let count = original.page_count();
    let session = EditSession::new(source.clone(), count);
    let base = base_bytes(&session, &original)?;
    drop(original);
    let sizes: Vec<(f32, f32)> = engine.load_from_slice(&base, None).map_err(|_| "the engine cannot open the export".to_owned())?.page_sizes()?.into_iter().map(|size| (size.width, size.height)).collect();
    // Text on up to three pages: the first, the middle and the last.
    let mut pages = vec![0, sizes.len() / 2, sizes.len() - 1];
    pages.dedup();
    let words: Vec<PageWords> = pages.iter().map(|page| PageWords { page: *page, words: four_words(f64::from(sizes[*page].0), f64::from(sizes[*page].1)) }).collect();
    let appended = append_new(part, base.clone(), &sizes, &words)?;
    let placed: Vec<PageWords> = words.into_iter().filter(|entry| appended.pages.contains(&entry.page)).collect();
    let sealed = verify(part, base.len(), &sha256(&base), &placed)?;

    let (before, after) = (engine.load_from_slice(&base, None).map_err(|_| "base".to_owned())?, engine.load_from_slice(&sealed.bytes, None).map_err(|_| "the engine cannot open the copy".to_owned())?);
    let mut found = vec![("files with a checked copy", 1), ("pages given text", placed.len()), ("pages left alone", appended.left_out.len())];
    let (mut compared, mut different, mut unsteady, mut lower, mut words_missing) = (0, 0, 0, 0, 0);
    for entry in &placed {
        let (width, height) = sizes[entry.page];
        let mut scale = 150.0 / 72.0_f32;
        let pixels = width * height * scale * scale;
        if pixels > 16.0e6 { scale *= (16.0e6 / pixels).sqrt(); lower += 1; }
        let (width, height) = (((width * scale) as u32).max(1), ((height * scale) as u32).max(1));
        for mode in [RenderMode::Viewer, RenderMode::Print] {
            let first = rendered(&before, entry.page, mode, width, height)?;
            compared += 1;
            if first != rendered(&after, entry.page, mode, width, height)? { different += 1; if first != rendered(&before, entry.page, mode, width, height)? { unsteady += 1; } }
        }
        let text = after.visible_text(PageTarget::Source(entry.page)).map_err(String::from)?;
        words_missing += entry.words.iter().filter(|word| !text.contains(&word.text)).count();
    }
    found.extend([("renders compared", compared), ("renders that differ", different), ("differing renders where the base differs from itself", unsteady), ("pages compared below 150 DPI", lower), ("words not extracted", words_missing), ("words added", placed.iter().map(|entry| entry.words.len()).sum())]);
    Ok(found)
}

fn rendered(document: &crate::pdf_engine::InProcessDocument<'_>, page: usize, mode: RenderMode, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut pixels = vec![0; width as usize * height as usize * 4];
    document.render_bgra_into(PageTarget::Source(page), mode, width, height, &mut pixels).map_err(|_| "a page did not render".to_owned())?;
    Ok(pixels)
}
