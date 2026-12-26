use super::*;
use crate::service::{OpenResult, PdfService};
use lopdf::encryption::{crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter}, encrypt_object};
use lopdf::{EncryptionVersion, Permissions};
use std::{path::{Path, PathBuf}, sync::{Arc, Mutex, MutexGuard, PoisonError}, time::{Duration, Instant}};

static SERVICE_TESTS: Mutex<()> = Mutex::new(());
fn serial() -> MutexGuard<'static, ()> { SERVICE_TESTS.lock().unwrap_or_else(PoisonError::into_inner) }
fn root() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn block<T>(future: impl std::future::Future<Output = T>) -> T { tauri::async_runtime::block_on(future) }

const TEXT: &str = "BT /F1 24 Tf 40 100 Td (Keep this) Tj ET";
const PAGE: &str = "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Resources<</Font<</F1 6 0 R>>>>/Contents 5 0 R>>";
const FONT: &str = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>";

/// Two pages: page 1 is object 3 with content 5 and font 6; page 2 is object 4 with content 7.
fn parts() -> Vec<(u32, String)> {
    vec![
        (1, "<</Type/Catalog/Pages 2 0 R>>".into()),
        (2, "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>".into()),
        (3, PAGE.into()),
        (4, PAGE.replace("5 0 R", "7 0 R")),
        (5, content("", &TEXT.len().to_string(), "\n")),
        (6, FONT.into()),
        (7, content("", &TEXT.len().to_string(), "\n")),
    ]
}
fn content(extra: &str, length: &str, end: &str) -> String { format!("<</Length {length}{extra}>>\nstream\n{TEXT}{end}endstream") }
fn with(number: u32, body: String) -> Vec<(u32, String)> { let mut parts = parts(); parts.iter_mut().find(|part| part.0 == number).unwrap().1 = body; parts }

/// Writes `parts` with a classic table; a number listed in `hidden` gets a free row.
fn classic(parts: &[(u32, String)], hidden: &[u32]) -> Vec<u8> {
    let mut out = b"%PDF-1.5\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let size = parts.iter().map(|part| part.0).max().unwrap() + 1;
    let mut rows = vec!["0000000000 65535 f \n".to_string(); size as usize];
    for (number, body) in parts {
        if !hidden.contains(number) { rows[*number as usize] = format!("{:010} 00000 n \n", out.len()); }
        out.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let start = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n{}trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n", rows.concat()).as_bytes());
    out
}

/// Writes `parts` with a cross-reference stream; the numbers in `packed` go into object stream 20.
fn modern(parts: &[(u32, String)], packed: &[u32]) -> Vec<u8> { modern_with(parts, packed, |_| {}) }
type Rows = BTreeMap<u32, (u8, u32, u16)>;
fn modern_with(parts: &[(u32, String)], packed: &[u32], change: impl FnOnce(&mut Rows)) -> Vec<u8> {
    let mut out = b"%PDF-1.5\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let (mut index, mut data, mut rows) = (String::new(), String::new(), Rows::new());
    let mut members = 0u16;
    for (number, body) in parts {
        if packed.contains(number) {
            rows.insert(*number, (2, 20, members)); members += 1;
            index.push_str(&format!("{number} {} ", data.len())); data.push_str(body); data.push('\n');
        } else {
            rows.insert(*number, (1, out.len() as u32, 0));
            out.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
        }
    }
    rows.insert(20, (1, out.len() as u32, 0));
    out.extend_from_slice(format!("20 0 obj\n<</Type/ObjStm/N {members}/First {}/Length {}>>\nstream\n{index}{data}\nendstream\nendobj\n", index.len(), index.len() + data.len()).as_bytes());
    let start = out.len();
    rows.insert(21, (1, start as u32, 0));
    change(&mut rows);
    let numbers: String = rows.keys().map(|number| format!("{number} 1 ")).collect();
    let table: Vec<u8> = rows.values().flat_map(|(kind, second, third)| [vec![*kind], second.to_be_bytes().to_vec(), third.to_be_bytes().to_vec()].concat()).collect();
    out.extend_from_slice(format!("21 0 obj\n<</Type/XRef/Size 22/W[1 4 2]/Index[{numbers}]/Root 1 0 R/Length {}>>\nstream\n", table.len()).as_bytes());
    out.extend_from_slice(&table);
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes());
    out
}

/// Files PDFium shows in full although lopdf cannot read a part of them.
fn damaged() -> Vec<(String, Vec<u8>)> {
    let length = TEXT.len();
    let mut cases = Vec::new();
    for value in ["1e-5", "nan", "1.2.3", "--5", "99999999999999999999", "-", "word"] {
        cases.push((format!("content dictionary {value}"), classic(&with(5, content(&format!("/X {value}"), &length.to_string(), "\n")), &[])));
        cases.push((format!("font {value}"), classic(&with(6, FONT.replace(">>", &format!("/X {value}>>"))), &[])));
        cases.push((format!("packed font {value}"), modern(&with(6, FONT.replace(">>", &format!("/X {value}>>"))), &[1, 2, 6])));
        cases.push((format!("content dictionary {value}, packed page"), modern(&with(5, content(&format!("/X {value}"), &length.to_string(), "\n")), &[1, 2, 3, 4, 6])));
    }
    for value in ["99 0 R", "(x)", "null", "1 0 R"] { cases.push((format!("length {value}"), classic(&with(5, content("", value, "\n")), &[]))); }
    for delta in [-3i64, -1, 1, 3, 400] {
        let wrong = (length as i64 + delta).to_string();
        for end in ["\n", ""] { cases.push((format!("length off by {delta}, ending {end:?}"), classic(&with(5, content("", &wrong, end)), &[]))); }
    }
    let mut late = with(5, content("", "8 0 R", "\n")); late.push((8, "10".into()));
    cases.push(("late short length".into(), modern(&late, &[1, 2, 8])));
    cases.push(("split number in a page box".into(), classic(&with(3, PAGE.replace("[0 0 300 200]", "[0 0 300.0.0 200]")), &[])));
    cases.push(("split number in a packed page box".into(), modern(&with(3, PAGE.replace("[0 0 300 200]", "[0 0 300.0.0 200]")), &[1, 2, 3, 4, 6])));
    cases.extend(disagreeing());
    cases
}

const NEWER: &str = "BT /F1 24 Tf 40 100 Td (Newer text) Tj ET";
fn newer() -> String { format!("<</Length {}>>\nstream\n{NEWER}\nendstream", NEWER.len()) }
fn find(bytes: &[u8], text: &[u8]) -> usize { bytes.windows(text.len()).rposition(|window| window == text).unwrap() }
/// `bytes` with a second revision that replaces page 1's content, ending in `end`.
fn updated(bytes: &[u8], end: &str) -> Vec<u8> {
    let previous = find(bytes, b"xref\n0 ");
    let mut out = bytes.to_vec();
    let at = out.len();
    out.extend_from_slice(format!("5 0 obj\n{}\nendobj\n", newer()).as_bytes());
    let start = out.len();
    out.extend_from_slice(format!("xref\n5 1\n{at:010} 00000 n \ntrailer\n<</Size 8/Root 1 0 R/Prev {previous}>>\nstartxref\n{start}\n{end}").as_bytes());
    out
}
/// The last `startxref` leads nowhere, so every reader has to rebuild the table.
fn lost_table(bytes: &[u8]) -> Vec<u8> { [&bytes[..find(bytes, b"startxref")], b"startxref\n9999999\n%%EOF\n"].concat() }

/// Files whose revisions or objects lopdf and PDFium choose differently, each reading something whole.
fn disagreeing() -> Vec<(String, Vec<u8>)> {
    let whole = classic(&parts(), &[]);
    let inner = format!("%PDF-1.4\n3 0 obj\n<</Length 1>>\nstream\nx\nendstream\nendobj\n5 0 obj\n{}\nendobj\n", newer());
    let mut attached = with(1, "<</Type/Catalog/Pages 2 0 R/Names<</EmbeddedFiles<</Names[(a)8 0 R]>>>>>>".into());
    attached.push((8, "<</Type/Filespec/F(a.pdf)/EF<</F 9 0 R>>>>".into()));
    attached.push((9, format!("<</Type/EmbeddedFile/Length {}>>\nstream\n{inner}\nendstream", inner.len())));
    let same_line = [whole[..find(&whole, b"xref\n0 ")].trim_ascii_end(), format!(" 5 0 obj\n{}\nendobj\ntrailer\n<</Size 8/Root 1 0 R>>\nstartxref\n0\n%%EOF\n", newer()).as_bytes()].concat();
    let mut twice = parts(); twice.push((3, PAGE.replace("5 0 R", "7 0 R").replace("300 200", "200 300")));
    vec![
        ("damaged end of the newest revision".into(), updated(&whole, "%%EO#")),
        ("missing end of the newest revision".into(), updated(&whole, "")),
        ("rebuilt table with an attached PDF".into(), lost_table(&classic(&attached, &[]))),
        ("rebuilt table with a newer copy inside a line".into(), same_line),
        ("packed page listed twice".into(), modern_with(&twice, &[1, 2, 3], |rows| rows.get_mut(&3).unwrap().2 = 2)),
    ]
}

/// Files that open for viewing only: refused for the cross-reference data, refused by `check`, and not read by lopdf at all.
pub(crate) fn view_only_files() -> [(Vec<u8>, String); 3] {
    let mut packed = parts(); packed.push((8, "<</Type/ObjStm/N 1/First 4/Length 6>>\nstream\n9 0 77\nendstream".into()));
    let files = [lost_table(&classic(&packed, &[])), classic(&with(5, content("/X 1e-5", &TEXT.len().to_string(), "\n")), &[]), lost_table(&modern(&parts(), &[1, 2, 6]))];
    let files = files.map(|bytes| { let reason = crate::pdf_load::load(&bytes).err().unwrap().to_string(); (bytes, reason) });
    assert_eq!((files[0].1.as_str(), files[1].1.as_str(), is_view_only(&files[2].1)), (crate::xref_resolve::AMBIGUOUS, INCOMPLETE, false));
    files
}

#[derive(Debug, PartialEq)]
struct Shown { text: Vec<String>, pages: Vec<Vec<u8>> }

fn version(edits: &impl serde::Serialize) -> u64 { serde_json::to_value(edits).unwrap()["view"]["version"].as_u64().unwrap() }
struct Opened { id: u64, revision: u64, pages: usize }
fn opened(document: &impl serde::Serialize) -> Opened {
    let json = serde_json::to_value(document).unwrap();
    Opened { id: json["id"].as_u64().unwrap(), revision: json["revision"].as_u64().unwrap(), pages: json["pages"].as_array().unwrap().len() }
}
fn open(service: &PdfService, path: &Path, password: &str) -> Opened {
    match block(service.begin_open(path.to_path_buf())).unwrap() {
        OpenResult::Opened { document, .. } => opened(&document),
        OpenResult::PasswordRequired { request_id, .. } => match block(service.unlock(request_id, password.into())).unwrap() { OpenResult::Opened { document, .. } => opened(&document), OpenResult::PasswordRequired { .. } => panic!("the password was refused") },
    }
}
fn rendered(service: &PdfService, document: &Opened) -> Vec<Vec<u8>> { (0..document.pages as u16).map(|page| block(service.render(document.id, page, 150)).unwrap()).collect() }
fn shown(service: &PdfService, document: &Opened) -> Shown {
    Shown { text: (0..document.pages as u16).map(|page| block(service.text(document.id, page, document.revision)).unwrap()).collect(), pages: rendered(service, document) }
}

#[test]
fn a_file_with_unread_parts_stays_viewable_and_never_loses_them_in_a_copy() {
    let _serial = serial();
    let service = PdfService::start(root().join("resources/pdfium/bin/pdfium.dll"));
    let folder = tempfile::tempdir().unwrap();
    let healthy_path = folder.path().join("healthy.pdf");
    std::fs::write(&healthy_path, classic(&parts(), &[])).unwrap();
    let healthy = open(&service, &healthy_path, "");
    let blank_path = folder.path().join("blank.pdf");
    std::fs::write(&blank_path, classic(&with(3, PAGE.replace("/Contents 5 0 R", "")), &[])).unwrap();
    let blank = open(&service, &blank_path, "");
    let blank_page = rendered(&service, &blank).swap_remove(0);
    let (mut lost, mut refused, mut kept) = (Vec::new(), 0, 0);
    for (index, (name, bytes)) in damaged().into_iter().enumerate() {
        let path = folder.path().join(format!("{index}.pdf"));
        std::fs::write(&path, &bytes).unwrap();
        let document = open(&service, &path, "");
        let before = shown(&service, &document);
        assert_eq!(document.pages, 2, "{name}");
        assert_ne!(before.pages[0], blank_page, "{name}: PDFium shows the page, so losing it is a loss");
        // Every writer either refuses for this reason without writing, or its output shows what the source shows.
        let mut outputs = Vec::new();
        let copy = folder.path().join(format!("{index}-copy.pdf"));
        outputs.push(("save", block(service.save_at(document.id, document.revision, None, copy.clone())).map(|_| ()), vec![copy], 0, vec![0, 1]));
        let parts = folder.path().join(format!("{index}-split"));
        outputs.push(("split", block(service.split(document.id, document.revision, 1, parts.clone())).map(|_| ()), vec![parts], 0, vec![0, 1]));
        let combined = folder.path().join(format!("{index}-combined.pdf"));
        let source = |document: &Opened| crate::service::CombineSource { id: document.id, revision: document.revision };
        outputs.push(("combine", block(service.combine(source(&healthy), source(&document), combined.clone())).map(|_| ()), vec![combined], 2, vec![0, 1]));
        let rotated = folder.path().join(format!("{index}-rotated.pdf"));
        let tab = open(&service, &path, "");
        let edit = block(service.edit(tab.id, crate::editor::PageEdit::Rotate { pages: vec![1], clockwise: true }, 0));
        outputs.push(("edit", edit.and_then(|info| { let info = opened(&info); block(service.save_at(info.id, info.revision, None, rotated.clone())).map(|_| ()) }), vec![rotated], 0, vec![0]));
        block(service.close(tab.id)).unwrap();
        let inserted = folder.path().join(format!("{index}-inserted.pdf"));
        outputs.push(("insert from", block(service.insert_pages_copy(source(&healthy), source(&document), 0, inserted.clone())).map(|_| ()), vec![inserted], 0, vec![0, 1]));
        let grown = folder.path().join(format!("{index}-grown.pdf"));
        outputs.push(("insert into", block(service.insert_pages_copy(source(&document), source(&healthy), 2, grown.clone())).map(|_| ()), vec![grown], 0, vec![0, 1]));
        let replaced = folder.path().join(format!("{index}-replaced.pdf"));
        outputs.push(("replace from", block(service.replace_pages_copy(source(&healthy), source(&document), 0, 1, replaced.clone())).map(|_| ()), vec![replaced], 0, vec![0, 1]));
        // The rest edit a tab of their own, so one edit is saved at a time.
        for writer in ["comment", "bookmark", "page label"] {
            let tab = open(&service, &path, "");
            let edited = match writer {
                "comment" => block(service.create_comment(tab.id, tab.revision, 1, crate::service::CropRect { x: 0.1, y: 0.1, width: 0.2, height: 0.2 }, "Note".into(), 0)).map(|info| info.revision),
                "bookmark" => block(service.edit_bookmarks(tab.id, tab.revision, None, 0)).and_then(|listed| block(service.edit_bookmarks(tab.id, tab.revision, Some((version(&listed), crate::outline_edit::BookmarkOp::Add { page: 0, title: "Added".into(), after: None })), 0))).map(|_| tab.revision + 1),
                _ => block(service.edit_page_labels(tab.id, tab.revision, None, 0)).and_then(|listed| block(service.edit_page_labels(tab.id, tab.revision, Some((version(&listed), crate::page_label_edit::LabelOp::Set { start_page: 0, style: Some(crate::page_labels::Style::Decimal), prefix: "A-".into(), first: 1 })), 0))).map(|_| tab.revision + 1),
            };
            let copy = folder.path().join(format!("{index}-{writer}.pdf"));
            outputs.push((writer, edited.and_then(|revision| block(service.save_at(tab.id, revision, None, copy.clone())).map(|_| ())), vec![copy], 0, vec![0]));
            block(service.close(tab.id)).unwrap();
        }
        for (writer, result, mut files, skip, pages) in outputs {
            if let Err(error) = result {
                refused += 1;
                if !error.contains(INCOMPLETE) && !error.contains(crate::xref_resolve::AMBIGUOUS) { lost.push(format!("{name}: {writer} refused for another reason: {error}")); }
                assert!(!files[0].exists(), "{name}: {writer} wrote a file");
                continue;
            }
            kept += 1;
            if files[0].is_dir() { files = std::fs::read_dir(&files[0]).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|extension| extension == "pdf")).collect(); files.sort(); }
            let mut output = Vec::new();
            for file in files { let copy = open(&service, &file, ""); output.append(&mut rendered(&service, &copy)); block(service.close(copy.id)).unwrap(); }
            if pages.iter().any(|&page| output.get(skip + page) != Some(&before.pages[page])) { lost.push(format!("{name}: {writer} lost content")); }
        }
        assert_eq!(rendered(&service, &document).len(), 2, "{name}: still viewable");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name}: the original does not change");
    }
    println!("damaged files: {refused} writes refused, {kept} outputs written");
    assert!(lost.is_empty(), "{} copies lost what PDFium shows or were refused for another reason: {lost:#?}", lost.len());
}

fn reason(bytes: &[u8]) -> Checked<()> {
    let mut document = crate::pdf_load::load_unreconciled(bytes).unwrap();
    let live = crate::xref_resolve::reconcile_with_reason(&mut document, bytes)?;
    check_with_reason(&document, bytes, live)
}

#[test]
fn healthy_variants_are_not_refused() {
    for (name, bytes) in [
        ("classic", classic(&parts(), &[])),
        ("object streams", modern(&parts(), &[1, 2, 3, 4, 6])),
        ("null reference", classic(&with(1, "<</Type/Catalog/Pages 2 0 R/Gone 60 0 R>>".into()), &[])),
        ("indirect length", { let mut all = with(5, content("", "8 0 R", "\n")); all.push((8, TEXT.len().to_string())); classic(&all, &[]) }),
        ("packed indirect length", { let mut all = with(5, content("", "8 0 R", "\n")); all.push((8, TEXT.len().to_string())); modern(&all, &[1, 2, 8]) }),
        ("empty stream", classic(&with(5, "<</Length 0>>\nstream\n\nendstream".into()), &[])),
        ("odd but whole values", classic(&with(1, "<</Type/Catalog/Pages 2 0 R/N[+1 -.5 5. .25 0005 -0 (a\\)(b)) <4 1> /A#20B/ true null 3 0 R]%c]>>\n/T(\\\\)/D<</E<<>>>>>>".into()), &[])),
        ("junk before the header", [b"junk\n".as_slice(), &classic(&parts(), &[])].concat()),
    ] {
        assert_eq!(reason(&bytes), Ok(()), "{name}");
        assert!(crate::pdf_load::load(&bytes).is_ok(), "{name}");
    }
}

#[test]
fn every_repository_fixture_is_still_editable() {
    let (mut pending, mut checked) = (vec![root().join("tests/fixtures"), root().join("resources/welcome.pdf"), root().join("../test-corpus")], 0);
    while let Some(path) = pending.pop() {
        if path.is_dir() { pending.extend(std::fs::read_dir(&path).unwrap().map(|entry| entry.unwrap().path())); continue; }
        if path.extension().is_none_or(|extension| extension != "pdf") || path.file_name().is_some_and(|name| name == "invalid.pdf") { continue; }
        let bytes = std::fs::read(&path).unwrap();
        assert!(crate::pdf_load::load(&bytes).is_ok(), "{}", path.display());
        checked += 1;
    }
    assert!(checked >= 12, "only {checked} fixtures were found");
}

#[test]
fn each_rule_refuses_its_own_damage() {
    let unfinished = { let mut all = with(1, "<</Type/Catalog/Pages 2 0 R/Used 9 0 R>>".into()); all.push((9, "<</Marker(new)".into())); all };
    assert_eq!(reason(&modern(&unfinished, &[1, 2])), Err("an object did not load"));
    assert_eq!(reason(&classic(&with(5, content("", "99 0 R", "\n")), &[])), Err("a stream's data is incomplete"));
    assert_eq!(reason(&classic(&with(5, content("", "4", "\n").replace("stream\nBT", "stream BT")), &[])), Err("a stream lost its data"));
    assert_eq!(reason(&classic(&with(3, PAGE.replace("300 200", "300 2-00")), &[])), Err("a number is not one lopdf reads whole"));
    assert_eq!(reason(&modern(&with(3, PAGE.replace("300 200", "300 2-00")), &[1, 2, 3])), Err("a number is not one lopdf reads whole"));
    assert_eq!(reason(&classic(&with(1, format!("<</Type/Catalog/Pages 2 0 R/N {}.0>>", "9".repeat(60))), &[])), Err("a number is not one lopdf reads whole"));
    assert_eq!(reason(&classic(&parts(), &[6])), Err("an object is missing from the cross-reference data"));
}

#[test]
fn an_older_packed_copy_does_not_stand_in_for_an_unreadable_newer_one() {
    let build = |newest: &str| {
        let mut out = b"%PDF-1.5\n".to_vec(); let mut rows = vec!["0000000000 65535 f \n".to_string(); 10];
        let packed = "9 0 <</Marker(old)>>";
        for (number, body) in with(1, "<</Type/Catalog/Pages 2 0 R/Used 9 0 R>>".into()).into_iter().chain([(8, format!("<</Type/ObjStm/N 1/First 4/Length {}>>\nstream\n{packed}\nendstream", packed.len())), (9, newest.to_string())]) {
            rows[number as usize] = format!("{:010} 00000 n \n", out.len());
            out.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
        }
        let start = out.len();
        out.extend_from_slice(format!("xref\n0 10\n{}trailer\n<</Size 10/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n", rows.concat()).as_bytes());
        out
    };
    assert_eq!(reason(&build("<</Marker(new)>>")), Ok(()));
    let damaged = build("<</Marker(new)/X word>>");
    assert_eq!(crate::pdf_load::load_unreconciled(&damaged).unwrap().get_dictionary((9, 0)).unwrap().get(b"Marker").unwrap().as_str().unwrap(), b"old", "lopdf keeps the older copy");
    assert!(matches!(reason(&damaged), Err("an object cannot be parsed from its own offset" | "an older copy stands in for an object")), "{:?}", reason(&damaged));
}

#[test]
fn only_a_clean_cross_reference_table_is_editable() {
    let whole = classic(&parts(), &[]);
    assert_eq!(reason(&updated(&whole, "%%EOF\n")), Ok(()), "a second revision is ordinary");
    assert_eq!(reason(&lost_table(&whole)), Err("the cross-reference table was rebuilt"));
    for (name, bytes) in disagreeing() {
        assert!(crate::pdf_load::load(&bytes).is_err_and(|error| is_view_only(&error.to_string())), "{name}");
        assert!(crate::forms::FormDocument::parse(&crate::editor::EditSession::new(bytes, 2)).is_err(), "{name}: forms");
    }
    // The form loader's own checks pass here, so the refusal is the shared one.
    assert_eq!(crate::forms::FormDocument::parse(&crate::editor::EditSession::new(updated(&whole, "%%EO#"), 2)).err().as_deref(), Some(crate::xref_resolve::AMBIGUOUS));
    assert_eq!(reason(&updated(&whole, "%%EO#")), Err("the last cross-reference section was not used"));
    // The pointer to the older section is a few bytes off: lopdf corrects it, PDFium rebuilds the table.
    let shifted = { let bytes = updated(&whole, "%%EOF\n"); let previous = find(&whole, b"xref\n0 "); let at = find(&bytes, format!("/Prev {previous}").as_bytes()) + 6; let mut bytes = bytes; let text = (previous + 2).to_string(); bytes[at..at + text.len()].copy_from_slice(text.as_bytes()); bytes };
    assert_eq!(reason(&shifted), Err("the cross-reference chain is not clean"));
    let mut double = whole.clone();
    let row = find(&whole, b"0000000000 65535 f");
    let at = row + 20 * 5; let other = whole[row + 20 * 7..row + 20 * 8].to_vec();
    let table = [b"5 1\n".as_slice(), &other].concat();
    let end = find(&whole, b"trailer"); double.splice(end..end, table);
    assert_ne!(whole[at..at + 20], other[..]);
    assert_eq!(reason(&double), Err("the cross-reference chain is not clean"), "a number listed twice in one section");
    let index = |change: fn(&mut Rows)| reason(&modern_with(&parts(), &[1, 2, 3], change));
    assert_eq!(index(|_| {}), Ok(()));
    assert_eq!(index(|rows| rows.get_mut(&3).unwrap().2 = 1), Err("an object stream lists a member elsewhere or twice"));
}

/// Work on hostile input stays in proportion to the file.
#[test]
fn objects_that_share_bytes_are_refused_instead_of_read_again_and_again() {
    let numbers = 100..150usize;
    let mut all = with(1, format!("<</Type/Catalog/Pages 2 0 R/Used[{}]>>", numbers.clone().map(|number| format!("{number} 0 R ")).collect::<String>()));
    all.push((149, "1".into()));
    let whole = classic(&all, &[]);
    let (mut bytes, mut table) = (whole.clone(), String::from_utf8(whole[find(&whole, b"xref\n0 ")..].to_vec()).unwrap());
    bytes.truncate(whole.len() - table.len());
    let first = table.find("0000000000 65535 f").unwrap();
    // Every value lies behind the same long comment.
    for number in numbers {
        table.replace_range(first + 20 * number..first + 20 * number + 18, &format!("{:010} 00000 n", bytes.len()));
        bytes.extend_from_slice(format!("{number} 0 obj %").as_bytes());
    }
    bytes.extend_from_slice(format!("{}\n1\nendobj\n", " ".repeat(20_000)).as_bytes());
    table.replace_range(table.rfind("startxref\n").unwrap().., &format!("startxref\n{}\n%%EOF\n", bytes.len()));
    bytes.extend_from_slice(table.as_bytes());
    assert_eq!(reason(&bytes), Err("objects share the same bytes"));
}
#[test]
fn a_refused_session_says_so_before_any_work_and_keeps_text_available() {
    let bytes = classic(&with(5, content("/X 1e-5", &TEXT.len().to_string(), "\n")), &[]);
    let mut session = crate::editor::EditSession::new(bytes.clone(), 2);
    assert_eq!(session.page_image_export_guard().unwrap_err(), INCOMPLETE, "the guard image, text, OCR and redaction requests share");
    assert_eq!(session.export(Some(&[0])).unwrap_err(), INCOMPLETE);
    for edit in [crate::editor::PageEdit::Rotate { pages: vec![0], clockwise: true }, crate::editor::PageEdit::Delete { pages: vec![1] }] { assert_eq!(session.apply(edit).unwrap_err(), INCOMPLETE); }
    assert!(crate::forms::FormDocument::parse(&session).is_err());
    assert_eq!(crate::xref_resolve::refused_source_permission(&bytes), Ok(()));
}

#[derive(Clone, Copy, Debug)]
enum Flavor { Rc4, Aes128, Aes256 }

/// Encrypts `document` the way a conforming writer does: strings in stream dictionaries too, which lopdf leaves out.
fn encrypt(mut document: Document, flavor: Flavor, user: &str) -> Vec<u8> {
    document.trailer.set("ID", vec![Object::string_literal("faithful-load-id"), Object::string_literal("faithful-load-id")]);
    let key = [0x42u8; 32];
    let filters = |filter: Arc<dyn CryptFilter>| BTreeMap::from([(b"StdCF".to_vec(), filter)]);
    let (owner_password, user_password, permissions, name) = ("owner", user, Permissions::PRINTABLE, b"StdCF".to_vec());
    let state = EncryptionState::try_from(match flavor {
        Flavor::Rc4 => EncryptionVersion::V2 { document: &document, owner_password, user_password, key_length: 128, permissions },
        Flavor::Aes128 => EncryptionVersion::V4 { document: &document, encrypt_metadata: true, crypt_filters: filters(Arc::new(Aes128CryptFilter)), stream_filter: name.clone(), string_filter: name, owner_password, user_password, permissions },
        Flavor::Aes256 => EncryptionVersion::V5 { encrypt_metadata: true, crypt_filters: filters(Arc::new(Aes256CryptFilter)), file_encryption_key: &key, stream_filter: name.clone(), string_filter: name, owner_password, user_password, permissions },
    }).unwrap();
    document.encrypt(&state).unwrap();
    for (id, object) in document.objects.iter_mut() {
        let Object::Stream(stream) = object else { continue };
        let mut dictionary = Object::Dictionary(stream.dict.clone());
        encrypt_object(&state, *id, &mut dictionary).unwrap();
        stream.dict = dictionary.as_dict().unwrap().clone();
    }
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}

/// Page 1 also paints an image whose colours are a string inside the image's own dictionary.
fn encryptable(indirect: bool) -> Document {
    let mut all = parts();
    all[2].1 = PAGE.replace("/Font", "/XObject<</Im 8 0 R>>/Font");
    let painted = format!("{TEXT} q 80 0 0 40 40 20 cm /Im Do Q{}", " ".repeat(100));
    all[4].1 = format!("<</Length {}/Zz 10000>>\nstream\n{painted}\nendstream", painted.len());
    if indirect { all[4].1 = all[4].1.replacen(&format!("/Length {}", painted.len()), "/Length 9 0 R", 1); all.push((9, painted.len().to_string())); }
    all.push((8, "<</Type/XObject/Subtype/Image/Width 2/Height 1/BitsPerComponent 8/ColorSpace[/Indexed/DeviceRGB 1<ff00000000ff>]/Length 2>>\nstream\n\u{0}\u{1}\nendstream".into()));
    Document::load_mem(&classic(&all, &[])).unwrap()
}

/// Rewrites the digits of `/Length` in the content stream marked `/Zz` without moving any offset.
fn shift_length(bytes: &[u8], delta: i64) -> Vec<u8> {
    let marker = bytes.windows(9).position(|window| window == b"/Zz 10000").unwrap();
    let from = bytes[..marker].windows(4).rposition(|window| window == b" obj").unwrap();
    let to = from + bytes[from..].windows(6).position(|window| window == b"stream").unwrap();
    let at = from + bytes[from..to].windows(8).position(|window| window == b"/Length ").unwrap() + 8;
    let digits = bytes[at..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    let value: i64 = std::str::from_utf8(&bytes[at..at + digits]).unwrap().parse().unwrap();
    let text = format!("{:0digits$}", value + delta);
    assert_eq!(text.len(), digits);
    let mut out = bytes.to_vec(); out[at..at + digits].copy_from_slice(text.as_bytes());
    out
}

#[test]
fn an_owner_unlock_keeps_every_page_or_is_refused() {
    let _serial = serial();
    let service = PdfService::start(root().join("resources/pdfium/bin/pdfium.dll"));
    let folder = tempfile::tempdir().unwrap();
    let (mut lost, mut needless, mut refused, mut kept) = (Vec::new(), Vec::new(), 0, 0);
    for (index, (flavor, user)) in [Flavor::Rc4, Flavor::Aes128, Flavor::Aes256].into_iter().flat_map(|flavor| [(flavor, ""), (flavor, "reader")]).enumerate() {
        let source = encrypt(encryptable(false), flavor, user);
        let bad_value = { let mut bytes = source.clone(); let at = bytes.windows(9).position(|window| window == b"/Zz 10000").unwrap(); bytes[at + 4..at + 9].copy_from_slice(b"1e-05"); bytes };
        let no_length = { let at = source.windows(9).position(|window| window == b"/Zz 10000").unwrap(); let from = source[..at].windows(4).rposition(|window| window == b" obj").unwrap(); let key = from + source[from..].windows(7).position(|window| window == b"/Length").unwrap(); let mut bytes = source.clone(); bytes[key + 1..key + 7].copy_from_slice(b"Lengtx"); bytes };
        let mut variants = vec![("unchanged".to_string(), source.clone()), ("bad value".into(), bad_value), ("no length".into(), no_length), ("indirect length".into(), encrypt(encryptable(true), flavor, user)), ("rebuilt table".into(), lost_table(&source))];
        for delta in [-16, -3, -1, 1, 2, 3, 16] { variants.push((format!("length {delta:+}"), shift_length(&source, delta))); }
        for (case, (name, bytes)) in variants.into_iter().enumerate() {
            let label = format!("{flavor:?} user {user:?} {name}");
            let path = folder.path().join(format!("{index}-{case}.pdf"));
            std::fs::write(&path, &bytes).unwrap();
            let document = open(&service, &path, user);
            let before = rendered(&service, &document);
            match block(service.owner_unlock(document.id, document.revision, "owner".into())) {
                Err(error) => {
                    refused += 1;
                    assert!(error == UNLOCK_INCOMPLETE || error == crate::xref_resolve::AMBIGUOUS, "{label}: {error}");
                    assert!(name != "unchanged" && name != "indirect length", "{label}: a healthy file must unlock");
                    if user.is_empty() {
                        // What an unchecked unlock would have written: the page without its text.
                        let loaded = crate::pdf_load::load_unreconciled(&bytes).unwrap();
                        let page = *loaded.get_pages().values().next().unwrap();
                        let readable = loaded.get_page_content(page).windows(TEXT.len()).any(|window| window == TEXT.as_bytes());
                        if readable && name != "rebuilt table" { needless.push(label.clone()); }
                    }
                    assert_eq!(rendered(&service, &document), before, "{label}: still viewable");
                }
                Ok(()) => {
                    kept += 1;
                    if rendered(&service, &document) != before { lost.push(format!("{label}: tab")); }
                    let copy = folder.path().join(format!("{index}-{case}-copy.pdf"));
                    block(service.save_at(document.id, document.revision, None, copy.clone())).unwrap_or_else(|error| panic!("{label}: {error}"));
                    let output = open(&service, &copy, "");
                    if rendered(&service, &output) != before { lost.push(format!("{label}: copy")); }
                    block(service.close(output.id)).unwrap();
                }
            }
            block(service.close(document.id)).unwrap();
        }
    }
    println!("owner unlock: {refused} refused, {kept} kept in full; refused although the text loaded: {needless:?}");
    assert!(needless.is_empty(), "{needless:?}");
    assert!(lost.is_empty(), "{} unlocked documents lost what PDFium shows: {lost:#?}", lost.len());
}

/// Read-only measurement over a folder of real PDFs, counts only, never names or contents:
/// `SM5_FAITHFUL_CENSUS_DIR=<folder> cargo test --bins faithful_load_census -- --ignored --nocapture`.
/// `SM5_FAITHFUL_CENSUS_SECONDS` (default 3600) ends it early with the counts so far.
#[test]
#[ignore = "manual read-only census: set SM5_FAITHFUL_CENSUS_DIR"]
fn faithful_load_census() {
    let Ok(folder) = std::env::var("SM5_FAITHFUL_CENSUS_DIR") else { return };
    let limit = Duration::from_secs(std::env::var("SM5_FAITHFUL_CENSUS_SECONDS").ok().and_then(|seconds| seconds.parse().ok()).unwrap_or(3600));
    let begun = Instant::now();
    let mut pending = vec![PathBuf::from(folder)];
    let (mut files, mut skipped, mut unreadable, mut encrypted, mut ambiguous, mut passed) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    let mut reasons: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut loading, mut checking, mut slowest) = (Duration::ZERO, Duration::ZERO, (Duration::ZERO, Duration::ZERO));
    'walk: while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else { continue };
        for entry in entries.flatten() {
            if begun.elapsed() > limit { println!("stopped at the time limit"); break 'walk; }
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) { pending.push(path); continue; }
            if !path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) { continue; }
            files += 1;
            let bytes = match std::fs::metadata(&path) { Ok(metadata) if metadata.len() <= 512 * 1024 * 1024 => std::fs::read(&path), _ => { skipped += 1; continue } };
            let Ok(bytes) = bytes else { skipped += 1; continue };
            let started = Instant::now();
            let Ok(mut document) = crate::pdf_load::load_unreconciled(&bytes) else { unreadable += 1; continue };
            let reconciled = crate::xref_resolve::reconcile_with_reason(&mut document, &bytes);
            let load = started.elapsed();
            if document.is_encrypted() || document.encryption_state.is_some() { encrypted += 1; continue; }
            let live = match reconciled { Ok(live) => live, Err(reason) => { ambiguous += 1; *reasons.entry(reason).or_default() += 1; continue; } };
            let started = Instant::now();
            let result = check_with_reason(&document, &bytes, live);
            let check = started.elapsed();
            loading += load; checking += check;
            if check > slowest.1 { slowest = (load, check); }
            if load + check > Duration::from_secs(1) { println!("load {load:?}, check {check:?}"); }
            match result { Ok(()) => passed += 1, Err(reason) => *reasons.entry(reason).or_default() += 1 }
        }
    }
    println!("faithful load census: {files} files, {skipped} skipped, {unreadable} not loaded by lopdf, {encrypted} encrypted, {passed} pass, {} view-only, {ambiguous} of them for their cross-reference data", reasons.values().sum::<usize>());
    println!("reasons: {reasons:?}");
    println!("load {loading:?}, check {checking:?}, slowest check {:?} on a load of {:?}", slowest.1, slowest.0);
}

#[test]
fn a_file_lopdf_cannot_read_is_explained_in_plain_words() {
    let [_, _, (bytes, _)] = view_only_files();
    let session = crate::editor::EditSession::new(bytes, 2);
    assert_eq!(session.view_only_reason(), Some("This PDF's structure could not be read, so it cannot be edited or saved safely. Viewing is unaffected."));
    assert_eq!(session.text_extraction_permission(), Err("The permission to copy text could not be checked, because this PDF's structure could not be read.".into()));
}
