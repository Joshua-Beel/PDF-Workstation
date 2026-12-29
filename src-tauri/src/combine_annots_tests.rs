use super::super::{assemble, assemble_insertion, assemble_replacement, check_output, inspect, CopyOperation, Losses};
use crate::editor::EditSession;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::path::Path;

const MARKER: &str = "SM3DROPPED42";
const DEAD: &str = "lead to a page that will not be in the new file, or nowhere, will be removed.";

fn sample() -> Document { Document::load(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }

fn session(mut document: Document) -> EditSession {
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let pages = document.get_pages().len();
    EditSession::new(bytes, pages)
}

fn plain() -> EditSession { session(sample()) }

fn text(value: &str) -> Object { Object::string_literal(value) }

fn uri(address: &str) -> Dictionary { dictionary! { "S" => "URI", "URI" => text(address) } }

fn comment(kind: &str, contents: &str) -> Dictionary {
    dictionary! { "Type" => "Annot", "Subtype" => kind, "Rect" => vec![10.into(), 10.into(), 40.into(), 40.into()], "Contents" => text(contents) }
}

fn link(contents: &str, action: Dictionary) -> Dictionary { let mut link = comment("Link", contents); link.set("A", action); link }

fn list(document: &mut Document, page: u32, comments: Vec<ObjectId>) {
    let page = document.get_pages()[&page];
    document.get_dictionary_mut(page).unwrap().set("Annots", comments.into_iter().map(Object::Reference).collect::<Vec<_>>());
}

/// The sample with links and comments on page 1. What must not reach a new file carries the marker.
fn busy() -> Document {
    let mut document = sample();
    let pages = document.get_pages();
    let goto = |page: u32| dictionary! { "S" => "GoTo", "D" => vec![pages[&page].into(), "Fit".into()] };
    let script = dictionary! { "S" => "JavaScript", "JS" => text(MARKER) };
    let launch = dictionary! { "S" => "Launch", "F" => text(MARKER) };
    let mut chained = goto(2); chained.set("Next", launch.clone());
    let mut followed = uri("https://example.test/followed"); followed.set("Next", vec![dictionary! { "S" => "Named", "N" => "NextPage" }.into()]);
    let kind = document.add_object(Object::Name(b"Launch".to_vec()));
    let looped = document.new_object_id();
    document.objects.insert(looped, dictionary! { "S" => "URI", "URI" => text("https://example.test/loop"), "Next" => looped }.into());
    let remote = |file: &str| dictionary! { "S" => "GoToR", "F" => text(file), "D" => vec![0.into(), "Fit".into()] };
    let mut by_dest = comment("Link", "to page five"); by_dest.set("Dest", vec![pages[&5].into(), "Fit".into()]);
    let mut record = comment("Link", "record"); record.set("A", goto(2)); record.set("PA", uri(&format!("file:///{MARKER}")));
    let mut automatic = comment("Square", "square"); automatic.set("AA", dictionary! { "E" => script.clone() });
    let mut named = comment("Link", MARKER); named.set("Dest", text("chapter"));
    let links = vec![
        link("to page three", goto(3)),
        by_dest,
        link("web", uri("HTTPS://example.test/kept")),
        link("mail", uri("mailto:someone@example.test")),
        link("followed", followed),
        link("other file", remote("annex/b.pdf")),
        record,
        automatic,
        link(MARKER, uri(&format!("javascript:{MARKER}"))),
        link(MARKER, uri(&format!("file://server/{MARKER}"))),
        link(MARKER, launch),
        link(MARKER, script.clone()),
        link(MARKER, chained),
        link(MARKER, dictionary! { "S" => kind, "F" => text(MARKER) }),
        link(MARKER, remote(&format!("\\\\server\\{MARKER}.pdf"))),
        link(MARKER, remote(&format!("/C/{MARKER}.pdf"))),
        link(MARKER, remote(&format!("http://example.test/{MARKER}.pdf"))),
        link(MARKER, dictionary! { "S" => "SubmitForm", "F" => text(MARKER) }),
        link(MARKER, dictionary! { "S" => "Named", "N" => "Print" }),
        named,
    ];
    let mut ids: Vec<ObjectId> = links.into_iter().map(|link| document.add_object(link)).collect();
    ids.push(document.add_object(link("loop", dictionary! { "S" => "URI", "URI" => text("https://example.test/loop"), "Next" => looped })));
    let note = document.new_object_id(); let popup = document.new_object_id(); let reply = document.new_object_id();
    let mut first = comment("Text", "first note"); first.set("P", pages[&4]); first.set("Popup", popup);
    let mut window = comment("Popup", "window"); window.set("Parent", note);
    let mut second = comment("Text", "a reply"); second.set("IRT", note);
    for (id, value) in [(note, first), (popup, window), (reply, second)] { document.objects.insert(id, value.into()); }
    let sound = document.add_object(Stream::new(dictionary! {}, MARKER.as_bytes().to_vec()));
    let mut noise = comment("Sound", MARKER); noise.set("Sound", sound);
    let noise = document.add_object(noise);
    let redact = document.add_object(comment("Redact", "marked"));
    ids.extend([note, popup, reply, noise, redact]);
    list(&mut document, 1, ids);
    document.get_dictionary_mut(pages[&2]).unwrap().set("AA", dictionary! { "O" => script.clone() });
    document.catalog_mut().unwrap().set("AA", dictionary! { "WC" => script });
    document
}

fn comments_on(document: &Document, page: ObjectId) -> Vec<(ObjectId, &Dictionary)> {
    let Ok(list) = document.get_dictionary(page).unwrap().get(b"Annots") else { return Vec::new() };
    document.dereference(list).unwrap().1.as_array().unwrap().iter().map(|entry| { let id = entry.as_reference().unwrap(); (id, document.get_dictionary(id).unwrap()) }).collect()
}

fn said(comment: &Dictionary) -> &str { std::str::from_utf8(comment.get(b"Contents").unwrap().as_str().unwrap()).unwrap() }

fn holds(bytes: &[u8], marker: &str) -> bool {
    let found = |data: &[u8]| data.windows(marker.len()).any(|window| window == marker.as_bytes());
    found(bytes) || Document::load_mem(bytes).unwrap().objects.values().any(|object| matches!(object, Object::Stream(stream) if found(&stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()))))
}

/// Checks the comments of `busy` in an output where its first page is page `at` and its pages 3 and 5 are
/// `third` and `fifth` (all from 0).
fn check_kept(bytes: &[u8], at: usize, third: usize, fifth: usize) {
    assert!(!holds(bytes, MARKER));
    assert!(check_output(bytes).is_ok());
    let output = Document::load_mem(bytes).unwrap();
    let pages = output.get_pages().into_values().collect::<Vec<_>>();
    let comments = comments_on(&output, pages[at]);
    let named: Vec<&str> = comments.iter().map(|(_, comment)| said(comment)).collect();
    assert_eq!(named, ["to page three", "to page five", "web", "mail", "followed", "other file", "record", "square", "first note", "window", "a reply", "marked"]);
    let by = |contents: &str| comments.iter().find(|(_, comment)| said(comment) == contents).unwrap();
    let action = |contents: &str| by(contents).1.get(b"A").unwrap().as_dict().unwrap();
    let target = |array: &Object| array.as_array().unwrap()[0].as_reference().unwrap();
    assert_eq!(target(action("to page three").get(b"D").unwrap()), pages[third]);
    assert_eq!(target(by("to page five").1.get(b"Dest").unwrap()), pages[fifth]);
    assert_eq!(action("web").get(b"URI").unwrap().as_str().unwrap(), b"HTTPS://example.test/kept");
    assert!(action("followed").has(b"Next"));
    assert_eq!(action("other file").get(b"F").unwrap().as_str().unwrap(), b"annex/b.pdf");
    assert!(by("record").1.has(b"A") && !by("record").1.has(b"PA"));
    assert!(!by("square").1.has(b"AA"));
    let (note, first) = by("first note");
    assert_eq!(first.get(b"P").unwrap().as_reference().unwrap(), pages[at], "/P names the page it is on");
    assert_eq!(first.get(b"Popup").unwrap().as_reference().unwrap(), by("window").0);
    assert_eq!(by("window").1.get(b"Parent").unwrap().as_reference().unwrap(), *note);
    assert_eq!(by("a reply").1.get(b"IRT").unwrap().as_reference().unwrap(), *note);
    assert!(!output.catalog().unwrap().has(b"AA"));
    assert!(pages.iter().all(|page| !output.get_dictionary(*page).unwrap().has(b"AA")));
}

#[test]
fn links_and_comments_are_kept_or_dropped_by_the_list_on_every_side_of_every_command() {
    let busy = session(busy());
    let plain = plain();
    check_kept(&assemble(&busy, &plain).unwrap(), 0, 2, 4);
    check_kept(&assemble(&plain, &busy).unwrap(), 6, 8, 10);
    check_kept(&assemble_insertion(&busy, &plain, 1).unwrap(), 0, 8, 10);
    check_kept(&assemble_insertion(&plain, &busy, 3).unwrap(), 3, 5, 7);
    check_kept(&assemble_replacement(&busy, &plain, 5, 1).unwrap(), 0, 2, 4);
    check_kept(&assemble_replacement(&plain, &busy, 1, 2).unwrap(), 1, 3, 5);
    let lost = inspect(&busy, &plain, CopyOperation::Combine).unwrap().1;
    assert_eq!(lost[1], Losses::default());
    assert_eq!(lost[0].question, [
        "1 link that leads to a page that will not be in the new file, or nowhere, will be removed.".to_string(),
        "16 links or actions that this app does not carry over, such as ones that run a program or a script, will be removed.".to_string(),
        "1 comment or media item of a kind this app does not carry over will not be in the new file.".to_string(),
        "1 redaction mark has not been applied. The text under it is still in the file.".to_string(),
    ]);
    assert!(lost[0].note.is_empty());
}

#[test]
fn replace_takes_nothing_from_a_removed_page_and_removes_links_to_it() {
    let busy = session(busy());
    let plain = plain();
    // Pages 3 to 5 are replaced: both page links of page 1 now lead nowhere.
    let output = assemble_replacement(&busy, &plain, 2, 3).unwrap();
    let pages = Document::load_mem(&output).unwrap();
    let named: Vec<String> = comments_on(&pages, pages.get_pages()[&1]).iter().map(|(_, comment)| said(comment).to_string()).collect();
    assert!(!named.iter().any(|contents| contents == "to page three" || contents == "to page five"));
    let lost = inspect(&busy, &plain, CopyOperation::Replace { start: 2, count: 3 }).unwrap().1;
    assert_eq!(lost[0].question[0], format!("3 links that {DEAD}"));
    // The page with all the comments is replaced: none of them, and none of their text, is in the file.
    let output = assemble_replacement(&busy, &plain, 0, 1).unwrap();
    for part in [MARKER, "first note", "a reply", "example.test"] { assert!(!holds(&output, part), "{part}"); }
    assert_eq!(inspect(&busy, &plain, CopyOperation::Replace { start: 0, count: 1 }).unwrap().1[0].question,
        ["2 links or actions that this app does not carry over, such as ones that run a program or a script, will be removed."]);
}

#[test]
fn pointers_to_other_pages_and_waiting_kinds_are_refused() {
    let plain = plain();
    let refused = |change: &dyn Fn(&mut Document)| {
        let mut document = sample();
        change(&mut document);
        let source = session(document);
        for (first, second) in [(&source, &plain), (&plain, &source)] {
            assert!(assemble(first, second).is_err() && assemble_insertion(first, second, 1).is_err() && assemble_replacement(first, second, 0, 1).is_err());
        }
    };
    for key in ["IRT", "Popup", "Parent"] {
        refused(&|document| {
            let elsewhere = document.add_object(comment("Text", "on page two"));
            let mut here = comment("Text", "on page one"); here.set(key, elsewhere);
            let here = document.add_object(here);
            list(document, 1, vec![here]); list(document, 2, vec![elsewhere]);
        });
        refused(&|document| {
            let page = document.get_pages()[&2];
            let mut here = comment("Text", "points at a page"); here.set(key, page);
            let here = document.add_object(here);
            list(document, 1, vec![here]);
        });
    }
    refused(&|document| { let shared = document.add_object(comment("Text", "twice")); list(document, 1, vec![shared]); list(document, 2, vec![shared]); });
    for kind in ["FileAttachment", "Widget"] {
        refused(&|document| { let item = document.add_object(comment(kind, "waits")); list(document, 1, vec![item]); });
    }
    // Anything else that points at a page, from a comment that is otherwise fine.
    refused(&|document| {
        let page = document.get_pages()[&2];
        let mut odd = comment("Text", "odd"); odd.set("Measure", page);
        let odd = document.add_object(odd);
        list(document, 1, vec![odd]);
    });
}

#[test]
fn a_network_path_is_never_taken_for_a_relative_one() {
    let marked = |mark: &[u8], text: &str| [mark, text.as_bytes()].concat();
    let wide = |text: &str| { let mut bytes = vec![0xfe, 0xff]; for unit in text.encode_utf16() { bytes.extend(unit.to_be_bytes()); } bytes };
    let network = format!("//server/{MARKER}.pdf");
    let paths = [
        marked(&[0xef, 0xbb, 0xbf], &network), marked(&[0xef, 0xbb, 0xbf], &format!("/{MARKER}.pdf")),
        marked(&[0xef, 0xbb, 0xbf], &format!("\\\\server\\{MARKER}.pdf")), wide(&network),
        marked(&[0xff, 0xfe], &network), marked(b" ", &network), marked(b"a", &network),
        marked(&[0xef, 0xbb, 0xbf, 0xef, 0xbb, 0xbf], &network),
    ];
    let plain = plain();
    for path in paths {
        for key in ["F", "UF", ""] {
            let value = Object::String(path.clone(), lopdf::StringFormat::Hexadecimal);
            let file: Object = if key.is_empty() { value } else {
                let mut specification = dictionary! { "Type" => "Filespec", "F" => text("annex/b.pdf") };
                specification.set(key, value);
                specification.into()
            };
            let mut document = sample();
            let item = document.add_object(link("away", dictionary! { "S" => "GoToR", "F" => file, "D" => vec![0.into(), "Fit".into()] }));
            list(&mut document, 1, vec![item]);
            let source = session(document);
            let output = Document::load_mem(&assemble(&source, &plain).unwrap()).unwrap();
            assert!(comments_on(&output, output.get_pages()[&1]).is_empty(), "{key} {path:?}");
            assert_eq!(inspect(&source, &plain, CopyOperation::Combine).unwrap().1[0].question.len(), 1);
        }
    }
    // A relative path behind the UTF-8 mark stays.
    let mut document = sample();
    let file = Object::String(marked(&[0xef, 0xbb, 0xbf], "annex/b.pdf"), lopdf::StringFormat::Hexadecimal);
    let item = document.add_object(link("near", dictionary! { "S" => "GoToR", "F" => file, "D" => vec![0.into(), "Fit".into()] }));
    list(&mut document, 1, vec![item]);
    assert_eq!(inspect(&session(document), &plain, CopyOperation::Combine).unwrap().1[0], Losses::default());
}

#[test]
fn a_comment_is_reached_only_through_its_page_and_its_partners() {
    let plain = plain();
    for dropped_link in [false, true] {
        for from_resources in [false, true] {
            let mut document = sample();
            let pages = document.get_pages();
            let target = document.add_object(if dropped_link { link(MARKER, dictionary! { "S" => "Launch", "F" => text(MARKER) }) } else { comment("Text", MARKER) });
            let mut odd = comment("Text", "odd");
            // A listed key and an unlisted one.
            if !from_resources { odd.set("Extra", target); odd.set("Measure", target); }
            let odd = document.add_object(odd);
            if from_resources {
                let mut resources = crate::editor::inherited(&document, pages[&1], b"Resources").unwrap().unwrap().as_dict().unwrap().clone();
                resources.set("Properties", dictionary! { "Odd" => dictionary! { "Held" => vec![target.into()] } });
                document.get_dictionary_mut(pages[&1]).unwrap().set("Resources", resources);
            }
            list(&mut document, 1, vec![odd]);
            list(&mut document, 2, vec![target]);
            let source = session(document);
            // Page 2, with the comment the pointer leads to, is replaced.
            // Refused by whichever check meets it first.
            let why = if from_resources { "another part of the file uses" } else { "a comment that holds something" };
            assert!(assemble_replacement(&source, &plain, 1, 1).unwrap_err().contains(why));
            assert!(assemble(&source, &plain).unwrap_err().contains(why));
        }
    }
}

#[test]
fn a_tagged_file_with_a_link_is_refused_by_its_tags() {
    let mut document = sample();
    let linked = document.add_object(link("go", uri("https://example.test/a")));
    list(&mut document, 1, vec![linked]);
    let element = document.add_object(dictionary! { "S" => "Link", "K" => dictionary! { "Type" => "OBJR", "Obj" => linked } });
    let tree = document.add_object(dictionary! { "Type" => "StructTreeRoot", "K" => element });
    document.catalog_mut().unwrap().set("StructTreeRoot", tree);
    let error = inspect(&session(document), &plain(), CopyOperation::Combine).unwrap_err();
    assert!(error.contains("accessibility tags"), "{error}");
}

#[test]
fn nothing_rides_along_on_a_kept_comment() {
    let plain = plain();
    // The code review's three cases: a removed page's comment, a script on an unlisted link, an attached file.
    let mut document = sample();
    let away = document.add_object(comment("Text", MARKER));
    let script = document.add_object(link("unlisted", dictionary! { "S" => "JavaScript", "JS" => text(MARKER) }));
    let file = document.add_object(Stream::new(dictionary! { "Type" => "EmbeddedFile" }, MARKER.as_bytes().to_vec()));
    let specification = document.add_object(dictionary! { "Type" => "Filespec", "F" => text("x.txt"), "EF" => dictionary! { "F" => file } });
    let mut first = comment("Text", "points away"); first.set("Extra", away);
    let mut second = comment("Text", "holds a script"); second.set("Extra", script);
    let mut third = comment("Highlight", "holds a file"); third.set("FS", specification); third.set("StructParent", 4);
    let ids = vec![document.add_object(first), document.add_object(second), document.add_object(third)];
    list(&mut document, 1, ids);
    list(&mut document, 3, vec![away]);
    let source = session(document);
    let output = assemble_replacement(&source, &plain, 2, 1).unwrap();
    assert!(!holds(&output, MARKER));
    let kept = Document::load_mem(&output).unwrap();
    for (_, comment) in comments_on(&kept, kept.get_pages()[&1]) { for key in ["Extra", "FS", "StructParent"] { assert!(!comment.has(key.as_bytes()), "{key}"); } }
    assert_eq!(inspect(&source, &plain, CopyOperation::Replace { start: 2, count: 1 }).unwrap().1[0].question, ["3 comments carry extra details, such as attached files, that will not be in the new file."]);
    // Under a listed key such things refuse the file.
    for held in [dictionary! { "Type" => "Filespec", "EF" => Dictionary::new() }, uri("https://example.test/x"), dictionary! { "S" => "JavaScript", "JS" => text("x") }, comment("Text", "unlisted")] {
        let mut document = sample();
        let held = document.add_object(held);
        let appearance = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()], "Resources" => dictionary! { "Properties" => dictionary! { "Held" => held } } }, Vec::new()));
        let mut odd = comment("Stamp", "odd"); odd.set("AP", dictionary! { "N" => appearance });
        let odd = document.add_object(odd);
        list(&mut document, 1, vec![odd]);
        assert!(assemble(&session(document), &plain).unwrap_err().contains("a comment that holds something"));
    }
}

#[test]
fn a_reply_to_a_removed_link_and_a_link_by_page_number_come_out_right() {
    let plain = plain();
    for reply_first in [false, true] {
        let mut document = sample();
        let gone = document.add_object(link(MARKER, dictionary! { "S" => "Launch", "F" => text("x") }));
        let mut reply = comment("Text", "reply"); reply.set("IRT", gone);
        let reply = document.add_object(reply);
        let mut numbered = comment("Link", "numbered"); numbered.set("Dest", vec![2.into(), "Fit".into()]);
        let numbered = document.add_object(numbered);
        let mut ids = vec![gone, reply, numbered];
        if reply_first { ids.swap(0, 1); }
        list(&mut document, 1, ids);
        let output = assemble(&session(document), &plain).unwrap();
        assert!(!holds(&output, MARKER));
        let kept = Document::load_mem(&output).unwrap();
        let pages = kept.get_pages();
        let comments = comments_on(&kept, pages[&1]);
        assert_eq!(comments.len(), 2);
        assert!(comments.iter().all(|(_, comment)| !comment.has(b"IRT")));
        let to = comments.iter().find(|(_, comment)| said(comment) == "numbered").unwrap().1.get(b"Dest").unwrap().as_array().unwrap()[0].as_reference().unwrap();
        assert_eq!(to, pages[&3]);
    }
}

#[test]
fn an_empty_form_is_dropped_and_noted() {
    let mut document = sample();
    document.catalog_mut().unwrap().set("AcroForm", dictionary! { "Fields" => Vec::<Object>::new(), "DA" => text("/Helv 0 Tf") });
    let shell = session(document);
    let plain = plain();
    for output in [assemble(&shell, &plain).unwrap(), assemble(&plain, &shell).unwrap(), assemble_insertion(&shell, &plain, 0).unwrap(), assemble_replacement(&plain, &shell, 0, 1).unwrap()] {
        assert!(!Document::load_mem(&output).unwrap().catalog().unwrap().has(b"AcroForm"));
    }
    let lost = inspect(&shell, &plain, CopyOperation::Combine).unwrap().1;
    assert_eq!((lost[0].question.len(), lost[0].note.clone()), (0, vec!["An empty form with no fields was left out.".to_string()]));
}

#[test]
fn a_reference_to_nothing_never_reaches_into_the_other_file() {
    let mut document = sample();
    let past = (document.max_id + 3, 0);
    let mut odd = comment("Text", "odd"); odd.set("Extra", past);
    let odd = document.add_object(odd);
    assert!(!document.objects.contains_key(&past));
    list(&mut document, 1, vec![odd]);
    // Refused, or the reference is emptied: never an object of the other file.
    if let Ok(bytes) = assemble(&session(document), &plain()) {
        let output = Document::load_mem(&bytes).unwrap();
        let first = output.get_pages()[&1];
        assert!(!comments_on(&output, first)[0].1.has(b"Extra"));
    }
}

#[test]
fn a_finished_file_with_a_forbidden_action_is_not_written() {
    let mut document = sample();
    let item = document.add_object(link("run", dictionary! { "S" => "Launch", "F" => text("x") }));
    list(&mut document, 1, vec![item]);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    assert!(check_output(&bytes).unwrap_err().contains("should have been left out"));
}

/// The first page of the sample `count` times, each a page of its own.
fn many_pages(count: usize) -> Document {
    let mut document = sample();
    let first = document.get_dictionary(document.get_pages()[&1]).unwrap().clone();
    let root = first.get(b"Parent").unwrap().as_reference().unwrap();
    let kids: Vec<Object> = (0..count).map(|_| document.add_object(first.clone()).into()).collect();
    let root = document.get_dictionary_mut(root).unwrap();
    root.set("Kids", kids); root.set("Count", count as i64);
    document
}

#[test]
fn what_shared_links_copy_has_a_limit() {
    let plain = plain();
    let source = |words: usize| {
        let mut document = many_pages(140);
        let mut shared = link("shared", uri("https://example.test/a")); shared.set("Contents", text(&"w".repeat(words)));
        let shared = document.add_object(shared);
        for page in 1..=140 { list(&mut document, page, vec![shared]); }
        session(document)
    };
    assert_eq!(inspect(&source(1_000), &plain, CopyOperation::Combine).unwrap().0, 146);
    // 2 MiB for each of 139 more pages.
    let large = source(2 * 1024 * 1024);
    for (first, second) in [(&large, &plain), (&plain, &large)] {
        let told = inspect(first, second, CopyOperation::Combine).unwrap_err();
        assert!(told.contains("too much space in a new file") && told.ends_with("The source PDFs are unchanged."), "{told}");
    }
}

#[test]
fn what_is_written_out_for_each_user_of_a_shared_value_has_a_limit() {
    let plain = plain();
    // One value of `size` bytes, used 140 times.
    let cases: [(&str, fn(usize) -> Document); 7] = [
        ("web addresses", |size| {
            let mut document = sample();
            let address = document.add_object(text(&format!("https://example.test/{}", "w".repeat(size))));
            let links = (0..140).map(|_| document.add_object(link("web", dictionary! { "S" => "URI", "URI" => address }))).collect();
            list(&mut document, 1, links); document
        }),
        ("actions", |size| {
            let mut document = sample();
            let action = document.add_object(uri(&format!("https://example.test/{}", "w".repeat(size))));
            let links = (0..140).map(|_| { let mut one = comment("Link", "web"); one.set("A", action); document.add_object(one) }).collect();
            list(&mut document, 1, links); document
        }),
        ("page targets", |size| {
            let mut document = sample();
            let page = document.get_pages()[&2];
            let to = document.add_object(Object::Array(vec![page.into(), Object::Name(vec![b'w'; size])]));
            let links = (0..140).map(|_| { let mut one = comment("Link", "go"); one.set("Dest", to); document.add_object(one) }).collect();
            list(&mut document, 1, links); document
        }),
        ("lists of comments", |size| {
            let mut document = many_pages(140);
            let shared = document.add_object(Object::Array(vec![comment("Text", &"w".repeat(size)).into()]));
            for page in document.get_pages().into_values() { document.get_dictionary_mut(page).unwrap().set("Annots", shared); }
            document
        }),
        ("bookmarks", |size| {
            let mut document = sample();
            let action = document.add_object(uri(&format!("https://example.test/{}", "w".repeat(size))));
            let root = document.new_object_id();
            let items = (0..140).map(|_| document.new_object_id()).collect::<Vec<_>>();
            for (index, id) in items.iter().enumerate() {
                let mut item = dictionary! { "Title" => text("web"), "Parent" => root, "A" => action };
                if index > 0 { item.set("Prev", items[index - 1]); }
                if let Some(next) = items.get(index + 1) { item.set("Next", *next); }
                document.objects.insert(*id, item.into());
            }
            document.objects.insert(root, dictionary! { "Type" => "Outlines", "First" => items[0], "Last" => items[139], "Count" => 140 }.into());
            document.catalog_mut().unwrap().set("Outlines", root); document
        }),
        ("extension details", |size| {
            let mut document = sample();
            let shared = document.add_object(text(&"w".repeat(size)));
            let mut entry = dictionary! { "BaseVersion" => "1.7" };
            for index in 0..140 { entry.set(format!("K{index}"), shared); }
            document.catalog_mut().unwrap().set("Extensions", dictionary! { "SM" => entry }); document
        }),
        ("page boxes", |size| {
            let mut document = many_pages(140);
            let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
            let mut shape: Vec<Object> = vec![0.into(), 0.into(), 300.into(), 400.into()];
            shape.extend(std::iter::repeat_n(Object::Null, size / 60));
            for page in document.get_pages().into_values() { document.get_dictionary_mut(page).unwrap().remove(b"CropBox"); }
            document.get_dictionary_mut(root).unwrap().set("CropBox", shape); document
        }),
    ];
    for (what, make) in cases {
        let small = session(make(1_000));
        if what != "page boxes" { assert!(assemble(&small, &plain).is_ok() && assemble(&plain, &small).is_ok(), "{what}"); }
        let large = session(make(2 * 1024 * 1024));
        for (first, second) in [(&large, &plain), (&plain, &large)] {
            let told = assemble(first, second).err().unwrap_or_default();
            assert!(told.contains("too much space in a new file"), "{what}: {told}");
        }
    }
}

#[test]
fn resources_that_pages_share_stay_shared() {
    let plain = plain();
    for by_reference in [false, true] {
        let mut document = many_pages(50);
        let pages = document.get_pages().into_values().collect::<Vec<_>>();
        let mut resources = crate::editor::inherited(&document, pages[0], b"Resources").unwrap().unwrap().as_dict().unwrap().clone();
        resources.set("Properties", dictionary! { "Kept" => dictionary! { "Words" => text(&"w".repeat(1_000)) } });
        let resources: Object = if by_reference { document.add_object(resources).into() } else { resources.into() };
        for page in &pages { document.get_dictionary_mut(*page).unwrap().remove(b"Resources"); }
        let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        document.get_dictionary_mut(root).unwrap().set("Resources", resources);
        // Two groups of pages, so that the resources come from further up.
        let kids = pages.iter().map(|page| Object::Reference(*page)).collect::<Vec<_>>();
        let groups = [&kids[..20], &kids[20..]].map(|kids| document.add_object(dictionary! { "Type" => "Pages", "Parent" => root, "Kids" => kids.to_vec(), "Count" => kids.len() as i64 }));
        for (group, pages) in [(groups[0], &pages[..20]), (groups[1], &pages[20..])] { for page in pages { document.get_dictionary_mut(*page).unwrap().set("Parent", group); } }
        document.get_dictionary_mut(root).unwrap().set("Kids", groups.map(Object::Reference).to_vec());
        let source = session(document);
        for (bytes, from, count) in [(assemble(&source, &plain).unwrap(), 0, 50), (assemble(&plain, &source).unwrap(), 6, 50), (assemble_replacement(&source, &plain, 0, 1).unwrap(), 6, 49)] {
            let output = Document::load_mem(&bytes).unwrap();
            let used = output.get_pages().into_values().skip(from).take(count).map(|page| output.get_dictionary(page).unwrap().get(b"Resources").unwrap().as_reference().unwrap()).collect::<std::collections::HashSet<_>>();
            assert_eq!(used.len(), 1);
            assert!(output.get_dictionary(*used.iter().next().unwrap()).unwrap().has(b"Font"));
        }
    }
}

/// The sample with one link object listed on pages 1, 2 (twice) and 4, as MuPDF leaves alike links when it cleans up.
fn shared(link: Dictionary) -> Document {
    let mut document = sample();
    let link = document.add_object(link);
    for (page, times) in [(1, 1), (2, 2), (4, 1)] { list(&mut document, page, vec![link; times]); }
    document
}

#[test]
fn a_link_shared_by_pages_becomes_a_link_of_its_own_on_each_page() {
    let plain = plain();
    for by_dest in [false, true] {
        let mut document = sample();
        let pages = document.get_pages();
        let to = document.add_object(Object::Array(vec![pages[&3].into(), "XYZ".into(), 0.into(), 100.into(), Object::Null]));
        let mut go = comment("Link", "shared");
        if by_dest { go.set("Dest", to); } else {
            let action = document.add_object(dictionary! { "S" => "GoTo", "D" => to });
            go.set("A", action);
        }
        go.set("P", pages[&1]); go.set("StructParent", 7); go.set("NM", text("one"));
        let go = document.add_object(go);
        for (page, times) in [(1, 1), (2, 2), (4, 1)] { list(&mut document, page, vec![go; times]); }
        let source = session(document);
        // The output, where pages 1, 2 and 4 of the source are in it, and where its page 3 is (all from 0).
        let check = |bytes: Vec<u8>, at: &[usize], third: usize| {
            assert!(check_output(&bytes).is_ok());
            let output = Document::load_mem(&bytes).unwrap();
            let pages = output.get_pages().into_values().collect::<Vec<_>>();
            let mut seen = std::collections::HashSet::new();
            for (index, page) in pages.iter().enumerate() {
                let links = comments_on(&output, *page);
                assert_eq!(links.len(), usize::from(at.contains(&index)), "page {index}");
                for (id, link) in links {
                    assert!(seen.insert(id), "each page has a link of its own");
                    assert_eq!(link.get(b"P").unwrap().as_reference().unwrap(), *page);
                    assert!(!link.has(b"StructParent"));
                    let to = if by_dest { link.get(b"Dest").unwrap() } else { link.get(b"A").unwrap().as_dict().unwrap().get(b"D").unwrap() }.as_array().unwrap();
                    assert_eq!(to[0].as_reference().unwrap(), pages[third]);
                    assert_eq!((to.len(), to[1].as_name().unwrap()), (5, b"XYZ".as_slice()));
                }
            }
        };
        check(assemble(&source, &plain).unwrap(), &[0, 1, 3], 2);
        check(assemble(&plain, &source).unwrap(), &[6, 7, 9], 8);
        check(assemble_insertion(&source, &plain, 1).unwrap(), &[0, 7, 9], 8);
        check(assemble_insertion(&plain, &source, 2).unwrap(), &[2, 3, 5], 4);
        // The page that listed the link first is replaced: the others keep theirs.
        check(assemble_replacement(&source, &plain, 0, 1).unwrap(), &[6, 8], 7);
        assert_eq!(inspect(&source, &plain, CopyOperation::Combine).unwrap().1, [Losses::default(), Losses::default()]);
        // Its target is replaced: all three links go, and are told.
        let output = Document::load_mem(&assemble_replacement(&source, &plain, 2, 1).unwrap()).unwrap();
        assert!(output.get_pages().into_values().all(|page| comments_on(&output, page).is_empty()));
        assert_eq!(inspect(&source, &plain, CopyOperation::Replace { start: 2, count: 1 }).unwrap().1[0].question, [format!("3 links that {DEAD}")]);
    }
    // The action rules hold for every copy.
    let source = session(shared(link(MARKER, dictionary! { "S" => "Launch", "F" => text(MARKER) })));
    assert!(!holds(&assemble(&source, &plain).unwrap(), MARKER));
    assert!(inspect(&source, &plain, CopyOperation::Combine).unwrap().1[0].question[0].starts_with("3 links or actions"));
}

#[test]
fn only_a_plain_link_may_be_shared_by_pages() {
    let plain = plain();
    let refused = |document: Document, what: &str| {
        let source = session(document);
        for (first, second) in [(&source, &plain), (&plain, &source)] {
            assert!(assemble(first, second).unwrap_err().contains("more than one page"), "{what}");
        }
    };
    for kind in ["Text", "Highlight", "Popup", "Stamp", "Redact"] { refused(shared(comment(kind, "twice")), kind); }
    // A link that has a pop-up or answers a comment belongs to one page.
    for key in ["Popup", "Parent", "IRT"] {
        let mut document = shared(link("tied", uri("https://example.test/a")));
        let page = document.get_pages()[&1];
        let tied = comments_on(&document, page)[0].0;
        let partner = document.add_object(comment("Text", "partner"));
        document.get_dictionary_mut(tied).unwrap().set(key, partner);
        list(&mut document, 1, vec![tied, partner]);
        refused(document, key);
    }
    // A comment on a later page that points to the shared link still points to another page.
    let mut document = shared(link("shared", uri("https://example.test/a")));
    let page = document.get_pages()[&2];
    let target = comments_on(&document, page)[0].0;
    let mut reply = comment("Text", "reply"); reply.set("IRT", target);
    let reply = document.add_object(reply);
    list(&mut document, 2, vec![target, reply]);
    assert!(assemble(&session(document), &plain).is_err());
}
