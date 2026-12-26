use super::*;
use lopdf::dictionary;

fn compress(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}
fn corpus(name: &str) -> Vec<u8> { std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../test-corpus").join(name)).unwrap() }
fn parse(bytes: &[u8]) -> Document { crate::pdf_load::load(bytes).unwrap() }

/// A one-page document whose catalog takes `extra`.
fn document(extra: impl FnOnce(&mut Document) -> Dictionary) -> Document {
    let mut document = Document::with_version("1.7");
    let pages = document.new_object_id();
    let page = document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 10.into(), 10.into()] });
    document.objects.insert(pages, dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }.into());
    let mut catalog = extra(&mut document);
    catalog.set("Type", "Catalog"); catalog.set("Pages", pages);
    let catalog = document.add_object(catalog);
    document.trailer.set("Root", catalog);
    document
}
fn embedded(document: &mut Document, dict: Dictionary, content: &[u8]) -> ObjectId { document.add_object(Stream::new(dict, content.to_vec()).with_compression(false)) }
fn spec(document: &mut Document, name: &str, stream: ObjectId) -> Object { document.add_object(dictionary! { "Type" => "Filespec", "F" => Object::string_literal(name), "EF" => dictionary! { "F" => stream } }).into() }
fn named(specs: Vec<Object>) -> Dictionary {
    let names: Vec<Object> = specs.into_iter().enumerate().flat_map(|(index, spec)| [Object::string_literal(format!("{index:05}")), spec]).collect();
    dictionary! { "Names" => dictionary! { "EmbeddedFiles" => dictionary! { "Names" => names } } }
}
fn list(document: &Document, source: &[u8]) -> Result<AttachmentList, String> { super::list(document, &protection(document, source)) }
fn take(document: Document, source: &[u8], id: &str) -> Result<Attachment, String> { let protection = protection(&document, source); super::take(document, &protection, id) }
fn listed(document: &Document) -> AttachmentList { list(document, b"").unwrap() }
fn names(list: &AttachmentList) -> Vec<&str> { list.items.iter().map(|item| item.name.as_str()).collect() }
fn attachment(content: &[u8], filters: &[Filter]) -> Attachment { Attachment { name: "a.txt".into(), content: content.to_vec(), filters: filters.to_vec(), stated: None } }
fn target(path: &Path) -> Target { Target::examine(path.to_owned()).unwrap() }
fn files(folder: &Path) -> Vec<String> { let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect(); names.sort(); names }

#[test]
fn unsafe_names_become_one_plain_file_name() {
    for (raw, safe) in [
        ("..\\..\\Startup\\run.exe", "run.exe"), ("/etc/passwd", "passwd"), ("C:\\Windows\\a.txt", "a.txt"), ("\\\\server\\share\\a.txt", "a.txt"), ("folder/", "folder"),
        ("C:a.txt", "C_a.txt"), ("a.pdf:evil.exe", "a.pdf_evil.exe"), ("a.txt::$DATA", "a.txt__$DATA"),
        ("bidi\u{202E}fdp.exe", "bidifdp.exe"), ("\u{2066}a\u{2069}.txt", "a.txt"), ("a\u{200B}b\u{FEFF}\u{AD}.txt", "ab.txt"), ("a\u{0}\u{7}\u{85}\n.txt", "a.txt"), ("tag\u{E0041}.txt", "tag.txt"),
        ("a.txt. . ", "a.txt"), ("  a.txt", "a.txt"), ("...", "attachment"), ("", "attachment"), ("..", "attachment"), ("\u{202E}", "attachment"),
        ("CON", "_CON"), ("nul.txt", "_nul.txt"), ("COM1", "_COM1"), ("com\u{b9}.log", "_com\u{b9}.log"), ("LPT9.tar.gz", "_LPT9.tar.gz"), ("CON .txt", "_CON .txt"), ("C\u{200B}ON", "_CON"), ("CONSOLE.txt", "CONSOLE.txt"),
        ("a<b>\"|?*.txt", "a_b_____.txt"), ("%TEMP%.txt", "_TEMP_.txt"), ("100%.txt", "100%.txt"),
        ("invoice.pdf              .exe", "invoice.pdf .exe"), ("invoice.pdf\u{A0}\u{2003}\u{3000}.exe", "invoice.pdf .exe"), (".hidden", ".hidden"), ("invoice.txt.{645FF040-5081-101B-9F08-00AA002F954E}", "invoice.txt._645FF040-5081-101B-9F08-00AA002F954E_"), ("a {1}.txt", "a {1}.txt"), ("r\u{e9}sum\u{e9} \u{1F4C4}.pdf", "r\u{e9}sum\u{e9} \u{1F4C4}.pdf"),
    ] {
        assert_eq!(safe_name(raw), safe, "{raw:?}");
    }
    for raw in ["CON", "a:b", "x. ", "\\\\.\\pipe\\x", "..\\NUL"] {
        assert!(crate::open_path::classify_open_path(&Path::new("C:\\").join(safe_name(raw))).is_ok(), "{raw:?}");
    }
}

#[test]
fn long_names_keep_their_real_extension() {
    let name = safe_name(&format!("{}.pdf.exe", "a".repeat(500)));
    assert_eq!(name.encode_utf16().count(), MAX_NAME_UNITS);
    assert!(name.ends_with("a.exe"));
    let wide = safe_name(&format!("{}.txt", "\u{1F4C4}".repeat(300)));
    assert!(wide.encode_utf16().count() <= MAX_NAME_UNITS && wide.ends_with("\u{1F4C4}.txt"));
    assert!(safe_name(&format!("a.{}", "b".repeat(500))).encode_utf16().count() <= MAX_NAME_UNITS);
    // Too long to read whole: showing its first part could hide the extension.
    assert_eq!(name_text(&vec![b'a'; MAX_RAW_NAME_BYTES + 1]).as_deref(), Some(FALLBACK_NAME));
}

#[test]
fn shown_extension_is_the_last_one_and_flags_programs() {
    let mut pdf = document(|document| {
        let stream = embedded(document, dictionary! {}, b"x");
        named(["invoice.pdf.EXE", "a.pdf:b.scr", "plain.txt", "none", "x.settingcontent-ms", "a.zip", "a.html"].iter().map(|name| spec(document, name, stream)).collect())
    });
    let list = listed(&pdf);
    assert_eq!(list.items.iter().map(|item| (item.extension.as_deref(), item.risky)).collect::<Vec<_>>(), [(Some("exe"), true), (Some("scr"), true), (Some("txt"), false), (None, false), (Some("settingcontent-ms"), true), (Some("zip"), true), (Some("html"), true)]);
    pdf.trailer.remove(b"Root");
    assert!(listed(&pdf).items.is_empty());
}

#[test]
fn ordinary_fixture_lists_tree_associated_and_annotation_files() {
    let bytes = corpus("attachments.pdf");
    let list = list(&parse(&bytes), &bytes).unwrap();
    assert_eq!(names(&list), ["notes.txt", "table.csv", "associated.xml", "pinned.txt"]);
    assert!(!list.truncated && list.items.iter().all(|item| item.unavailable.is_none() && item.modified.as_deref() == Some("2026-01-02 03:04")));
    assert_eq!(list.items.iter().map(|item| (item.size, item.size_stated, item.annotation, item.page)).collect::<Vec<_>>(), [(Some(13), false, false, None), (Some(4000), true, false, None), (Some(4), false, false, None), (Some(18), false, true, Some(1))]);
    assert_eq!(list.items.iter().map(|item| item.description.as_deref()).collect::<Vec<_>>(), [Some("Meeting notes"), None, None, Some("See this file")]);
    let folder = tempfile::tempdir().unwrap();
    for (item, expected) in list.items.iter().zip([b"Plain notes.\n".to_vec(), b"a,b\n1,2\n".repeat(500), b"<a/>".to_vec(), b"Pinned to page 2.\n".to_vec()]) {
        let path = folder.path().join(&item.name);
        let receipt = save(take(parse(&bytes), &bytes, &item.id).unwrap(), target(&path), &[]).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        assert_eq!(receipt, AttachmentReceipt { file_name: item.name.clone(), bytes: expected.len() as u64, marked: true, stated_bytes: None });
        assert_eq!(std::fs::read(zone_stream(&path)).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    assert_eq!(files(folder.path()), ["associated.xml", "notes.txt", "pinned.txt", "table.csv"]);
}

#[test]
fn hostile_fixture_is_listed_safely_and_refuses_what_it_should() {
    let bytes = corpus("attachments-hostile.pdf");
    let list = list(&parse(&bytes), &bytes).unwrap();
    assert_eq!(names(&list), [
        "path.exe", "path.sh", "drive.txt", "unc.txt", "stream.pdf_hidden.exe", "bidifdp.exe", "zerowidth.txt", "dots.txt", "_CON", "_com1.txt", "invoice.pdf.exe", "padded.pdf .exe", "_TEMP_.txt", "attachment", "same.txt", "same.txt",
        "outside.txt", "remote.txt", "external-stream.txt", "bomb.bin", "truncated.bin", "unknown-filter.bin", "wrong-size.txt", "path.exe", "_CON.txt",
    ]);
    let mut ids: Vec<&str> = list.items.iter().map(|item| item.id.as_str()).collect(); ids.sort(); ids.dedup();
    assert_eq!(ids.len(), list.items.len(), "duplicate names and shared streams keep separate rows");
    assert_eq!(list.items[23..].iter().map(|item| item.page).collect::<Vec<_>>(), [Some(0), Some(1)]);
    let folder = tempfile::tempdir().unwrap();
    for item in &list.items {
        let path = folder.path().join("saved.dat");
        let result = take(parse(&bytes), &bytes, &item.id).and_then(|attachment| save(attachment, target(&path), &[]));
        let expected = match item.name.as_str() {
            "outside.txt" | "remote.txt" | "external-stream.txt" => { assert_eq!(item.unavailable, Some(EXTERNAL)); "not stored in the PDF" }
            "bomb.bin" => "too large to save. The limit is 32 MiB",
            "truncated.bin" => "damaged",
            "unknown-filter.bin" => "cannot read",
            "wrong-size.txt" => { assert_eq!(item.size, Some(4)); assert_eq!(result.unwrap().stated_bytes, Some(9_000_000_000)); std::fs::remove_file(&path).unwrap(); continue }
            _ => { result.unwrap(); assert_eq!(std::fs::read(&path).unwrap(), b"synthetic\n"); std::fs::remove_file(&path).unwrap(); continue }
        };
        let error = result.unwrap_err();
        assert!(error.contains(expected), "{}: {error}", item.name);
        assert!(files(folder.path()).is_empty(), "{} left a file behind", item.name);
    }
}

#[test]
fn name_tree_limits_and_cycles_end_the_walk() {
    // Each level refers to itself, its parent and the next level.
    let deep = document(|document| {
        let stream = embedded(document, dictionary! {}, b"x");
        let nodes: Vec<ObjectId> = (0..MAX_TREE_DEPTH + 5).map(|_| document.new_object_id()).collect();
        for (index, id) in nodes.iter().enumerate() {
            let file = spec(document, &format!("{index}.txt"), stream);
            let kids: Vec<Object> = [Some(*id), index.checked_sub(1).map(|parent| nodes[parent]), nodes.get(index + 1).copied()].into_iter().flatten().map(Object::from).collect();
            document.objects.insert(*id, dictionary! { "Names" => vec![Object::string_literal("k"), file], "Kids" => kids }.into());
        }
        dictionary! { "Names" => dictionary! { "EmbeddedFiles" => nodes[0] } }
    });
    let list = listed(&deep);
    assert!(list.truncated); assert_eq!(list.items.len(), MAX_TREE_DEPTH + 1);

    let wide = document(|document| {
        let empty = document.add_object(dictionary! {});
        dictionary! { "Names" => dictionary! { "EmbeddedFiles" => dictionary! { "Kids" => vec![Object::Reference(empty); MAX_TREE_NODES + 10] } } }
    });
    assert!(listed(&wide).truncated);

    let looping = document(|document| {
        let (first, second) = (document.new_object_id(), document.new_object_id());
        document.objects.insert(first, second.into()); document.objects.insert(second, first.into());
        dictionary! { "Names" => dictionary! { "EmbeddedFiles" => first }, "AF" => vec![first.into(), Object::Reference((9999, 0)), Object::Null, 3.into()] }
    });
    let list = listed(&looping);
    assert!(list.items.is_empty() && !list.truncated);
}

#[test]
fn row_and_entry_limits_are_reported() {
    let many = document(|document| {
        let stream = embedded(document, dictionary! {}, b"x");
        named((0..MAX_ROWS + 1).map(|index| spec(document, &format!("{index}.txt"), stream)).collect())
    });
    let list = listed(&many);
    assert!(list.truncated); assert_eq!(list.items.len(), MAX_ROWS);
    // The same file over and over is one row, and the walk still ends.
    let repeated = document(|document| { let stream = embedded(document, dictionary! {}, b"x"); let file = spec(document, "a.txt", stream); named(vec![file; MAX_ENTRIES + 1]) });
    let list = listed(&repeated);
    assert!(list.truncated); assert_eq!(names(&list), ["a.txt"]);
}

#[test]
fn associated_files_already_in_the_tree_are_one_row() {
    let pdf = document(|document| {
        let stream = embedded(document, dictionary! {}, b"x");
        let (first, second) = (spec(document, "a.txt", stream), spec(document, "b.txt", stream));
        let mut catalog = named(vec![first.clone()]); catalog.set("AF", vec![first, second]); catalog
    });
    assert_eq!(names(&listed(&pdf)), ["a.txt", "b.txt"]);
}

#[test]
fn long_or_controlling_descriptions_are_bounded_text() {
    let pdf = document(|document| {
        let stream = embedded(document, dictionary! {}, b"x");
        let file = document.add_object(dictionary! { "F" => Object::string_literal("a.txt"), "Desc" => Object::string_literal(format!("<b>\u{7}{}", "d".repeat(5_000))), "EF" => dictionary! { "F" => stream } });
        named(vec![file.into()])
    });
    let description = listed(&pdf).items.remove(0).description.unwrap();
    assert!(description.starts_with("<b>d") && description.chars().count() <= MAX_DESCRIPTION_CHARS + 1);
}

#[test]
fn dates_are_checked() {
    assert_eq!(date("D:20261224083015-06'00'").as_deref(), Some("2026-12-24 08:30"));
    assert_eq!(date("2026").as_deref(), Some("2026-01-01 00:00"));
    for bad in ["", "D:", "D:20261324", "D:20261200", "D:2026122425", "D:202612240860", "yesterday", "D:20\u{e9}\u{e9}"] { assert_eq!(date(bad), None, "{bad:?}"); }
}

#[test]
fn decoding_is_exact_or_refused() {
    let run = |content: &[u8], filters: &[Filter], limit: u64| { let mut out = Vec::new(); decode(content.to_vec(), filters, limit, &mut out).map(|count| { assert_eq!(count, out.len() as u64); out }) };
    let data = b"hello world ".repeat(20_000);
    let packed = compress(&data);
    assert_eq!(run(&data, &[], data.len() as u64).unwrap(), data);
    assert_eq!(run(&packed, &[Filter::Flate], data.len() as u64).unwrap(), data);
    assert_eq!(run(&compress(&packed), &[Filter::Flate, Filter::Flate], data.len() as u64).unwrap(), data);
    assert_eq!(run(&compress(b""), &[Filter::Flate], 10).unwrap(), b"");
    assert_eq!(run(b"48 65\n6C6c6F7>", &[Filter::AsciiHex], 100).unwrap(), b"Hellop");
    assert_eq!(run(b"87cUR\nD]i,\"Ebo7z~>", &[Filter::Ascii85], 100).unwrap_err(), decode_message(invalid(""), 100), "z inside a group");
    assert_eq!(run(b"87cURD]i,\"Ebo80~>", &[Filter::Ascii85], 100).unwrap(), b"Hello World!");
    assert_eq!(run(b"z87cUR~>", &[Filter::Ascii85], 100).unwrap(), b"\0\0\0\0Hell");

    let mut corrupt = packed.clone(); let middle = corrupt.len() / 2; corrupt[middle] ^= 0x55;
    let mut checksum = packed.clone(); *checksum.last_mut().unwrap() ^= 1;
    let mega = 1024 * 1024;
    for (content, filter) in [(&packed[..packed.len() - 1], Filter::Flate), (&packed[..10], Filter::Flate), (b"".as_slice(), Filter::Flate), (&corrupt, Filter::Flate), (&checksum, Filter::Flate), (b"not zlib", Filter::Flate),
        (b"4865", Filter::AsciiHex), (b"4x>", Filter::AsciiHex), (b"87cUR", Filter::Ascii85), (b"8~>", Filter::Ascii85), (b"uuuuu~>", Filter::Ascii85), (b"87{~>", Filter::Ascii85)] {
        assert!(run(content, &[filter], mega).unwrap_err().contains("damaged"), "{filter:?}");
    }
    let limit = data.len() as u64 - 1;
    assert!(run(&data, &[], limit).unwrap_err().contains("too large"));
    assert!(run(&packed, &[Filter::Flate], limit).unwrap_err().contains("too large"));
    // The inner layer is over the limit even though the result would not be.
    let zeros = compress(&vec![b' '; 3 * mega as usize]);
    assert!(run(&zeros, &[Filter::Flate, Filter::AsciiHex], mega).unwrap_err().contains("too large"));
    assert!(run(&b"z".repeat(1000), &[Filter::Ascii85], 100).unwrap_err().contains("too large"));
}

#[test]
fn unsupported_filters_predictors_and_empty_streams_are_refused() {
    let deflated = compress(b"x");
    let names = |names: &[&str]| Object::Array(names.iter().map(|name| Object::Name(name.as_bytes().to_vec())).collect());
    for (dict, content, refused) in [
        (dictionary! { "Filter" => "FlateDecode" }, deflated.as_slice(), None),
        (dictionary! { "Filter" => names(&["FlateDecode"]), "DecodeParms" => vec![Object::Null] }, &deflated, None),
        (dictionary! { "Filter" => "FlateDecode", "DecodeParms" => dictionary! { "Predictor" => 12 } }, &deflated, Some(UNSUPPORTED)),
        (dictionary! { "Filter" => names(&["Crypt"]) }, &deflated, Some(UNSUPPORTED)),
        (dictionary! { "Filter" => "LZWDecode" }, &deflated, Some(UNSUPPORTED)),
        (dictionary! { "Filter" => names(&["FlateDecode"; MAX_FILTERS + 1]) }, &deflated, Some(UNSUPPORTED)),
        (dictionary! { "Filter" => 7 }, &deflated, Some(UNSUPPORTED)),
        (dictionary! {}, b"", None),
    ] {
        let label = format!("{dict:?}");
        let pdf = document(|document| { let stream = embedded(document, dict, content); let file = spec(document, "a.txt", stream); named(vec![file]) });
        let id = listed(&pdf).items[0].id.clone();
        assert_eq!(take(pdf, b"", &id).err().as_deref(), refused, "{label}");
    }
    // A stream lopdf left empty because its /Length does not resolve is not an empty file.
    let mut pdf = document(|document| { let stream = embedded(document, dictionary! {}, b""); let file = spec(document, "a.txt", stream); named(vec![file]) });
    let stream = pdf.objects.iter().find_map(|(id, object)| object.as_stream().is_ok().then_some(*id)).unwrap();
    pdf.get_object_mut(stream).unwrap().as_stream_mut().unwrap().dict.set("Length", Object::Reference((9999, 0)));
    let id = listed(&pdf).items[0].id.clone();
    assert_eq!(take(pdf.clone(), b"", &id).unwrap_err(), DAMAGED);
    for forged in ["", "0", "0-1-0", "9-9-9", "../x"] { assert_eq!(take(pdf.clone(), b"", forged).unwrap_err(), GONE); }
}

#[test]
fn a_different_embedded_file_crypt_filter_is_noticed() {
    for (source, differs) in [
        (b"<< /StmF /StdCF /EFF /StdCF >>".as_slice(), false), (b"<< /StmF /StdCF >>", false), (b"/EFFect /Other", false), (b"/EFF/StdCF/V 4", false),
        (b"/EFF /Identity", true), (b"/EFF/Other>>", true), (b"/EFF 7 0 R", true), (b"/EFF", true),
        (b"/E#46F /Identity", true), (b"/#45#46#46/Identity", true), (b"/E#46F /Std#43F", false), (b"/E#4 /EF#46 /Identity", true), (b"/E", false), (b"/E#46Fx /Other", false),
    ] {
        assert_eq!(embedded_filter_differs(source, b"StdCF"), differs, "{:?}", String::from_utf8_lossy(source));
    }
}

#[test]
fn an_existing_file_is_replaced_only_when_the_dialog_saw_it() {
    let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("a.txt");
    let unseen = target(&path);
    std::fs::write(&path, b"mine").unwrap();
    assert_eq!(save(attachment(b"new", &[]), unseen, &[]).unwrap_err(), CHANGED);
    assert_eq!(std::fs::read(&path).unwrap(), b"mine");

    let seen = target(&path);
    std::fs::rename(&path, folder.path().join("moved.txt")).unwrap(); std::fs::write(&path, b"another").unwrap();
    assert_eq!(save(attachment(b"new", &[]), seen, &[]).unwrap_err(), CHANGED, "a different file took the name");
    assert_eq!(std::fs::read(&path).unwrap(), b"another");

    assert!(save(attachment(b"new", &[]), target(&path), &[]).unwrap().marked);
    assert_eq!(std::fs::read(&path).unwrap(), b"new"); assert!(is_marked(&path));
    assert_eq!(files(folder.path()), ["a.txt", "moved.txt"]);
}

#[test]
fn a_failed_overwrite_keeps_the_old_file() {
    let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("a.txt");
    std::fs::write(&path, b"mine").unwrap();
    assert!(save(attachment(b"broken", &[Filter::Flate]), target(&path), &[]).unwrap_err().contains("damaged"));
    assert_eq!(std::fs::read(&path).unwrap(), b"mine"); assert_eq!(files(folder.path()), ["a.txt"]);
}

#[test]
fn an_open_pdf_is_never_written_over_by_any_name() {
    let folder = tempfile::tempdir().unwrap(); let open = folder.path().join("Open file.pdf"); let link = folder.path().join("link.pdf");
    std::fs::write(&open, b"%PDF").unwrap(); std::fs::hard_link(&open, &link).unwrap();
    let list = [folder.path().join("gone.pdf"), open.clone()];
    for path in [open.clone(), folder.path().join("OPEN FILE.PDF"), link, folder.path().join("sub\\..\\open file.pdf")] {
        std::fs::create_dir_all(folder.path().join("sub")).unwrap();
        assert_eq!(save(attachment(b"new", &[]), target(&path), &list).unwrap_err(), IS_OPEN, "{path:?}");
    }
    // An open PDF whose file has since been deleted still owns its name.
    assert_eq!(save(attachment(b"new", &[]), target(&folder.path().join("GONE.pdf")), &list).unwrap_err(), IS_OPEN);
    // A folder that cannot be resolved cannot show the two are different files.
    assert_eq!(save(attachment(b"new", &[]), target(&folder.path().join("Lost.pdf")), &[folder.path().join("no-folder").join("lost.PDF")]).unwrap_err(), IS_OPEN);
    assert_eq!(std::fs::read(&open).unwrap(), b"%PDF");
    assert!(save(attachment(b"new", &[]), target(&folder.path().join("other.pdf")), &list).is_ok());
}

#[test]
fn targets_that_are_not_plain_files_are_refused() {
    let folder = tempfile::tempdir().unwrap();
    for path in [folder.path().to_owned(), folder.path().join("a.txt:stream"), folder.path().join("NUL"), folder.path().join("a.txt."), PathBuf::from("relative.txt"), PathBuf::from("\\\\.\\C:")] {
        assert_eq!(Target::examine(path.clone()).unwrap_err(), NOT_A_FILE, "{path:?}");
    }
    let gone = target(&folder.path().join("missing").join("a.txt"));
    assert!(save(attachment(b"x", &[]), gone, &[]).unwrap_err().contains("Nothing was saved"));
}

#[test]
fn a_volume_without_the_mark_saves_and_says_so_but_a_failed_mark_does_not() {
    let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("a.txt");
    let receipt = save_with(attachment(b"new", &[]), target(&path), &[], MAX_SAVE_BYTES, |_, _| Ok(false)).unwrap();
    assert!(!receipt.marked); assert_eq!(std::fs::read(&path).unwrap(), b"new");
    let other = folder.path().join("b.txt");
    assert_eq!(save_with(attachment(b"new", &[]), target(&other), &[], MAX_SAVE_BYTES, |_, _| Err("no mark".into())).unwrap_err(), "no mark");
    assert_eq!(files(folder.path()), ["a.txt"]);
    // The real check: this volume has streams, so a mark that cannot be written is a refusal.
    let file = File::create(folder.path().join("c.txt")).unwrap();
    if has_named_streams(&file) == Some(true) { assert!(mark(&file, &folder.path().join("missing").join("c.txt")).is_err()); }
    assert_eq!(unmarked(Some(false)), Ok(false));
    for unknown in [None, Some(true)] { assert!(unmarked(unknown).is_err(), "{unknown:?}"); }
}

#[test]
fn the_mark_names_no_source() {
    let text = std::str::from_utf8(ZONE_MARK).unwrap();
    assert!(!text.contains("Url") && text.contains("ZoneId=3"));
}

#[test]
fn a_replace_windows_refuses_keeps_the_old_file_and_leaves_no_temporary_one() {
    let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("a.txt");
    std::fs::write(&path, b"mine").unwrap();
    // Another program has the file open and does not share deletion.
    let held = OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
    assert!(save(attachment(b"new", &[]), target(&path), &[]).unwrap_err().contains("Nothing was saved"));
    drop(held);
    assert_eq!(std::fs::read(&path).unwrap(), b"mine"); assert_eq!(files(folder.path()), ["a.txt"]);
}

#[test]
fn a_file_over_the_limit_is_refused_by_the_check_before_the_dialog() {
    let over = vec![b' '; MAX_SAVE_BYTES as usize + 1];
    assert!(attachment(&over, &[]).check().unwrap_err().contains("too large"));
    assert!(attachment(&compress(&over), &[Filter::Flate]).check().unwrap_err().contains("too large"));
    assert_eq!(attachment(&over[1..], &[]).check().unwrap(), "a.txt");
}

#[test]
fn a_listing_stopped_by_low_memory_can_be_asked_for_again() {
    let bytes = [corpus("attachments.pdf"), b"% low memory\n".to_vec()].concat(); let session = SessionAttachments::default();
    let short = crate::load_budget::lowered::no_memory_left(&bytes);
    let refused = session.list(&bytes).unwrap_err();
    assert!(refused.contains("Close other files or programs, then try again."), "{refused}");
    drop(short);
    assert!(!session.list(&bytes).unwrap().items.is_empty());
}

#[test]
fn the_listing_is_kept_for_the_session() {
    let bytes = corpus("attachments.pdf"); let session = SessionAttachments::default();
    let first = session.list(&bytes).unwrap();
    assert_eq!(session.list(b"not parsed again").unwrap().items, first.items);
}

/// One attachment per stream dictionary, encrypted and read back.
fn encrypted(version: i64, method: Option<&[u8]>, streams: Vec<(Dictionary, &[u8])>) -> Vec<u8> {
    encrypted_document(version, method, document(|document| {
        let specs = streams.into_iter().enumerate().map(|(index, (mut dict, content))| { if !dict.has(b"Type") { dict.set("Type", "EmbeddedFile"); } let stream = embedded(document, dict, content); spec(document, &format!("{index}.txt"), stream) }).collect();
        named(specs)
    }))
}

fn encrypted_document(version: i64, method: Option<&[u8]>, mut pdf: Document) -> Vec<u8> {
    use lopdf::{encryption::crypt_filters::{Aes128CryptFilter, CryptFilter, Rc4CryptFilter}, EncryptionState, EncryptionVersion, Permissions};
    pdf.trailer.set("ID", vec![Object::string_literal("proof-id"), Object::string_literal("proof-id")]);
    let (owner_password, user_password, permissions) = ("owner", "", Permissions::all());
    let state = EncryptionState::try_from(if version == 2 { EncryptionVersion::V2 { document: &pdf, owner_password, user_password, key_length: 128, permissions } } else {
        let filter: std::sync::Arc<dyn CryptFilter> = if method == Some(b"AESV2") { std::sync::Arc::new(Aes128CryptFilter) } else { std::sync::Arc::new(Rc4CryptFilter) };
        EncryptionVersion::V4 { document: &pdf, encrypt_metadata: true, crypt_filters: std::collections::BTreeMap::from([(b"StdCF".to_vec(), filter)]), stream_filter: b"StdCF".to_vec(), string_filter: b"StdCF".to_vec(), owner_password, user_password, permissions }
    }).unwrap();
    pdf.encrypt(&state).unwrap();
    if method.is_none() && version == 4 {
        let id = pdf.trailer.get(b"Encrypt").unwrap().as_reference().unwrap();
        pdf.get_object_mut(id).unwrap().as_dict_mut().unwrap().set("StmF", "Identity");
    }
    let mut bytes = Vec::new(); pdf.save_to(&mut bytes).unwrap(); bytes
}

#[test]
fn a_shortened_name_cannot_end_in_a_class_identifier() {
    let name = safe_name(&format!("{}.{{00000000-0000-0000-0000-000000000000}}.{}", "a".repeat(161), "b".repeat(40)));
    assert_eq!(name, format!("{}._00000000-0000-0000-0000-000000000000_", "a".repeat(161)));
}

#[test]
fn an_attachment_typed_as_metadata_proves_nothing_by_its_size() {
    // lopdf may leave such a stream encrypted, and RC4 keeps its size.
    let bytes = encrypted(4, Some(b"V2"), vec![(dictionary! { "Type" => "Metadata", "Params" => dictionary! { "Size" => 5 } }, b"plain".as_slice())]);
    let items = SessionAttachments::default().list(&bytes).unwrap().items;
    assert_eq!(items[0].unavailable, Some(UNDECRYPTED));
}

#[test]
fn a_copy_is_refused_only_when_an_attachment_in_it_may_be_scrambled() {
    let sized = |size: i64| dictionary! { "Params" => dictionary! { "Size" => size } };
    let flate = || dictionary! { "Filter" => "FlateDecode" };
    let (packed, large) = (compress(b"packed"), compress(&vec![b' '; PROOF_BYTES as usize * 2]));
    let guard = |method: Option<&[u8]>, streams: Vec<(Dictionary, &[u8])>| guard(&encrypted(4, method, streams));
    let refused = Err("This PDF has attachments that PDF Workstation could not confirm were decrypted: \"\u{2068}0.txt\u{2069}\". A copy could hold them scrambled with no sign of it, so no copy was made. The original PDF is unchanged.".to_owned());
    assert_eq!(guard(Some(b"AESV2"), vec![(sized(5), b"plain"), (flate(), &packed), (flate(), &large)]), Ok(()));
    assert_eq!(guard(Some(b"AESV2"), vec![(dictionary! {}, b"no size"), (flate(), &packed)]), refused);
    assert_eq!(guard(Some(b"AESV2"), vec![(flate(), b"never compressed")]), refused, "a stream that says Flate must also decode");
    assert_eq!(guard(Some(b"AESV2"), vec![(dictionary! { "Filter" => "LZWDecode" }, b"unknown")]), refused);
    assert_eq!(guard(Some(b"AESV2"), vec![]), Ok(()));
    assert_eq!(SessionAttachments::default().copy_guard(), Ok(()));
    let named = |count: usize| guard(Some(b"AESV2"), (0..count).map(|_| (dictionary! {}, b"no size".as_slice())).collect()).unwrap_err().replace(['\u{2068}', '\u{2069}'], "");
    assert!(named(5).contains(": \"0.txt\", \"1.txt\", \"2.txt\", \"3.txt\", \"4.txt\". A copy"), "{}", named(5));
    assert!(named(8).contains("\"4.txt\" and 3 more. A copy"), "{}", named(8));
}

fn guard(source: &[u8]) -> Result<(), String> { SessionAttachments::after_unlock(crate::owner_unlock::remove_security(source, "owner").unwrap().1).copy_guard() }

#[test]
fn a_file_only_a_page_names_is_checked_before_a_copy() {
    for (size, expected) in [(5, true), (6, false)] {
        let mut pdf = document(|_| dictionary! {});
        let stream = embedded(&mut pdf, dictionary! { "Params" => dictionary! { "Size" => size } }, b"plain");
        let page = *pdf.get_pages().values().next().unwrap();
        pdf.get_dictionary_mut(page).unwrap().set("AF", vec![dictionary! { "Type" => "Filespec", "F" => Object::string_literal("a.txt"), "EF" => dictionary! { "F" => stream } }.into()]);
        let result = guard(&encrypted_document(4, Some(b"AESV2"), pdf));
        assert_eq!(result.is_ok(), expected, "{result:?}");
        assert!(expected || result.unwrap_err().contains("1 not listed in the Attachments panel"));
    }
}

#[test]
fn a_related_file_is_checked_before_a_copy() {
    for (size, expected) in [(5, true), (6, false)] {
        let mut pdf = document(|_| dictionary! {});
        let stream = embedded(&mut pdf, dictionary! { "Params" => dictionary! { "Size" => size } }, b"plain");
        let related = pdf.add_object(dictionary! { "F" => vec![Object::string_literal("a.txt"), stream.into()] });
        let specs: Vec<Object> = (0..3).map(|_| dictionary! { "Type" => "Filespec", "F" => Object::string_literal("a.txt"), "RF" => related }.into()).collect();
        pdf.catalog_mut().unwrap().set("Custom", specs);
        assert_eq!(guard(&encrypted_document(4, Some(b"AESV2"), pdf)).is_ok(), expected);
    }
}

#[test]
fn the_check_before_a_copy_has_a_total_limit() {
    let many = |count: usize| guard(&encrypted(4, Some(b"AESV2"), (0..count).map(|_| (dictionary! { "Params" => dictionary! { "Size" => 1 } }, b"x".as_slice())).collect()));
    assert_eq!(many(1_001), Ok(()), "more than the panel lists");
    assert!(many(4_097).unwrap_err().contains("too many attachments"));
}

#[test]
fn only_attachments_whose_decryption_is_proven_can_be_saved() {
    let sized = |size: i64| dictionary! { "Params" => dictionary! { "Size" => size } };
    let packed = compress(b"packed");
    for (version, method) in [(2, None), (4, Some(b"V2".as_slice())), (4, Some(b"AESV2")), (4, None)] {
        let bytes = encrypted(version, method, vec![(sized(5), b"plain".as_slice()), (dictionary! {}, b"plain"), (sized(6), b"plain"), (dictionary! { "Filter" => "FlateDecode" }, &packed), (dictionary! { "Filter" => "ASCIIHexDecode" }, b"41>")]);
        // lopdf reads `/StmF /Identity` as RC4, so only a checksum can prove what it hands over.
        let identity = version == 4 && method.is_none();
        let unlocked = crate::owner_unlock::remove_security(&bytes, "owner");
        assert_eq!(unlocked.is_err(), identity);
        let unlocked = unlocked.ok().map(|(bytes, protection)| (bytes, SessionAttachments::after_unlock(protection)));
        for (source, session) in [(bytes, SessionAttachments::default())].into_iter().chain(unlocked) {
            let source = &source;
            let items = session.list(source).unwrap().items;
            let saved: Vec<bool> = items.iter().map(|item| session.take(source, &item.id).and_then(Attachment::check).is_ok()).collect();
            assert_eq!(saved, [!identity, false, false, true, false], "version {version} {:?}", method.map(String::from_utf8_lossy));
            assert_eq!(items.iter().map(|item| item.unavailable).collect::<Vec<_>>(), [identity.then_some(UNDECRYPTED), Some(UNDECRYPTED), Some(UNDECRYPTED), None, Some(UNDECRYPTED)]);
        }
    }
}
