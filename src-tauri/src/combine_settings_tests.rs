use super::super::{assemble, assemble_insertion, assemble_replacement, inspect, CopyOperation, Losses};
use crate::editor::EditSession;
use lopdf::{dictionary, Dictionary, Document, Object, Stream};
use std::path::Path;

const MARKER: &str = "SM3SECOND77";

fn sample() -> Document { Document::load(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }

fn session(mut document: Document) -> EditSession {
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let pages = document.get_pages().len();
    EditSession::new(bytes, pages)
}

fn plain() -> EditSession { session(sample()) }

fn text(value: &str) -> Object { Object::string_literal(value) }

/// The sample with every setting; `word` is inside each value that can hold text.
fn set(word: &str, mode: &str) -> Document {
    let mut document = sample();
    let page = document.get_pages()[&2];
    let profile = document.add_object(Stream::new(dictionary! { "N" => 3 }, format!("profile {word}").into_bytes()));
    let intent = dictionary! { "Type" => "OutputIntent", "S" => "GTS_PDFX", "OutputConditionIdentifier" => text(word), "DestOutputProfile" => profile };
    let catalog = document.catalog_mut().unwrap();
    catalog.set("Lang", text(word));
    catalog.set("OutputIntents", vec![intent.into()]);
    catalog.set("Extensions", dictionary! { "ADBE" => dictionary! { "BaseVersion" => Object::Name(word.as_bytes().to_vec()), "ExtensionLevel" => 3 } });
    catalog.set("PageLayout", "TwoColumnLeft");
    catalog.set("PageMode", Object::Name(mode.as_bytes().to_vec()));
    catalog.set("ViewerPreferences", dictionary! { "DisplayDocTitle" => true, "Duplex" => "Simplex" });
    catalog.set("OpenAction", dictionary! { "S" => "GoTo", "D" => vec![page.into(), "Fit".into()] });
    document
}

fn holds(bytes: &[u8], marker: &str) -> bool {
    let found = |data: &[u8]| data.windows(marker.len()).any(|window| window == marker.as_bytes());
    found(bytes) || Document::load_mem(bytes).unwrap().objects.values().any(|object| matches!(object, Object::Stream(stream) if found(&stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()))))
}

fn catalog(bytes: &[u8]) -> (Dictionary, Document) {
    let document = Document::load_mem(bytes).unwrap();
    (document.catalog().unwrap().clone(), document)
}

/// The output keeps the settings of the file made by `set("first", ..)`, whose page 2 is page `opening` (from 0).
fn check_first(bytes: &[u8], opening: Option<usize>) {
    assert!(!holds(bytes, MARKER));
    let (catalog, document) = catalog(bytes);
    assert_eq!(catalog.get(b"Lang").unwrap().as_str().unwrap(), b"first");
    assert_eq!(catalog.get(b"PageLayout").unwrap().as_name().unwrap(), b"TwoColumnLeft");
    assert_eq!(catalog.get(b"PageMode").unwrap().as_name().unwrap(), b"UseThumbs");
    assert!(catalog.get(b"ViewerPreferences").unwrap().as_dict().unwrap().has(b"DisplayDocTitle"));
    assert!(holds(bytes, "profile first") && catalog.has(b"OutputIntents") && catalog.has(b"Extensions"));
    let target = catalog.get(b"OpenAction").ok().map(|value| value.as_array().unwrap()[0].as_reference().unwrap());
    assert_eq!(target, opening.map(|index| document.get_pages().into_values().nth(index).unwrap()));
}

#[test]
fn the_first_files_settings_are_kept_and_a_different_second_file_is_told_on_every_command() {
    let first = session(set("first", "UseThumbs"));
    let second = session(set(MARKER, "FullScreen"));
    check_first(&assemble(&first, &second).unwrap(), Some(1));
    check_first(&assemble_insertion(&first, &second, 0).unwrap(), Some(7));
    check_first(&assemble_insertion(&first, &second, 6).unwrap(), Some(1));
    check_first(&assemble_replacement(&first, &second, 0, 1).unwrap(), Some(6));
    check_first(&assemble_replacement(&first, &second, 1, 1).unwrap(), None);
    let lost = inspect(&first, &second, CopyOperation::Combine).unwrap().1;
    assert_eq!(lost[0], Losses::default());
    assert_eq!(lost[1].question, ["The print colour profile of this file will not be used in the new file."]);
    assert_eq!(lost[1].note, ["The language set in this file was not used.", "This file's settings for how a document opens were not used.", "This file's details of PDF extensions were not kept."]);
    assert_eq!(inspect(&first, &second, CopyOperation::Replace { start: 1, count: 1 }).unwrap().1[0].note, ["The page set to show on opening was not kept."]);
    // The same settings on both sides, or none on the second, need no word.
    for other in [session(set("first", "UseThumbs")), plain()] {
        assert_eq!(inspect(&first, &other, CopyOperation::Combine).unwrap().1, [Losses::default(), Losses::default()]);
    }
    // A plain first file takes nothing from the second.
    let (taken, _) = catalog(&assemble(&plain(), &second).unwrap());
    for key in ["Lang", "OutputIntents", "Extensions", "PageLayout", "PageMode", "ViewerPreferences", "OpenAction"] { assert!(!taken.has(key.as_bytes()), "{key}"); }
    assert!(!holds(&assemble(&plain(), &second).unwrap(), MARKER));
}

#[test]
fn only_going_to_a_page_runs_on_opening_and_odd_settings_are_dropped_and_told() {
    let other = plain();
    for action in [dictionary! { "S" => "JavaScript", "JS" => text(MARKER) }, dictionary! { "S" => "URI", "URI" => text(&format!("https://example.test/{MARKER}")) }, dictionary! { "S" => "Launch", "F" => text(MARKER) }] {
        let mut document = sample();
        let page = document.get_pages()[&2];
        let mut chained = dictionary! { "S" => "GoTo", "D" => vec![page.into(), "Fit".into()] };
        chained.set("Next", action.clone());
        for open in [action, chained] {
            let mut document = document.clone();
            document.catalog_mut().unwrap().set("OpenAction", open);
            let source = session(document);
            for (first, second) in [(&source, &other), (&other, &source)] {
                let output = assemble(first, second).unwrap();
                assert!(!holds(&output, MARKER) && !catalog(&output).0.has(b"OpenAction"));
                assert!(inspect(first, second, CopyOperation::Combine).unwrap().1.iter().any(|lost| lost.question.len() == 1));
            }
        }
        document.catalog_mut().unwrap().set("OpenAction", vec![page.into(), "Fit".into()]);
        assert_eq!(inspect(&session(document), &other, CopyOperation::Combine).unwrap().1[0], Losses::default());
    }
    let mut document = sample();
    let odd = document.catalog_mut().unwrap();
    odd.set("PageMode", text(MARKER));
    odd.set("Lang", Object::Name(MARKER.as_bytes().to_vec()));
    odd.set("ViewerPreferences", dictionary! { "PrintPageRange" => vec![1.into(), 2.into()], "Odd" => text(MARKER) });
    let source = session(document);
    let output = assemble(&source, &other).unwrap();
    assert!(!holds(&output, MARKER));
    for key in ["PageMode", "Lang", "ViewerPreferences"] { assert!(!catalog(&output).0.has(key.as_bytes()), "{key}"); }
    assert_eq!(inspect(&source, &other, CopyOperation::Combine).unwrap().1[0].note, ["A document setting that could not be kept was left out."]);
}

#[test]
fn a_setting_that_points_at_a_page_is_dropped_and_page_details_and_pdfa_are_told() {
    let other = plain();
    let mut document = sample();
    let page = document.get_pages()[&2];
    document.catalog_mut().unwrap().set("Extensions", dictionary! { "Odd" => page });
    let source = session(document);
    // Never carried: the entry is not words or numbers, so it goes and is asked about.
    let (kept, _) = catalog(&assemble(&source, &other).unwrap());
    assert!(!kept.get(b"Extensions").unwrap().as_dict().unwrap().has(b"Odd"));
    assert!(!catalog(&assemble(&other, &source).unwrap()).0.has(b"Extensions"));
    assert_eq!(inspect(&source, &other, CopyOperation::Combine).unwrap().1[0].question.len(), 1);

    let mut document = sample();
    let page = document.get_pages()[&1];
    let details = document.add_object(Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, MARKER.as_bytes().to_vec()));
    document.get_dictionary_mut(page).unwrap().set("Metadata", details);
    let claim = document.add_object(Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, b"<pdfaid:part>2</pdfaid:part>".to_vec()).with_compression(false));
    document.catalog_mut().unwrap().set("Metadata", claim);
    let source = session(document);
    assert!(!holds(&assemble(&source, &other).unwrap(), MARKER) && !holds(&assemble(&other, &source).unwrap(), MARKER));
    let lost = inspect(&source, &other, CopyOperation::Combine).unwrap().1;
    assert_eq!((lost[0].question.clone(), lost[0].note.clone()), (vec!["This file says it meets PDF/A. The new file may not.".to_string()], vec!["Details stored about single pages were left out.".to_string()]));
    assert!(inspect(&other, &source, CopyOperation::Combine).unwrap().1[1].question.is_empty());
}

#[test]
fn nothing_rides_along_in_the_colour_profile_or_extension_details() {
    const MARKER: &str = "SM3SETTING5";
    let mut document = sample();
    let file = document.add_object(Stream::new(dictionary! { "Type" => "EmbeddedFile" }, MARKER.as_bytes().to_vec()));
    let held = || dictionary! { "Filespec" => dictionary! { "EF" => dictionary! { "F" => file } }, "Run" => dictionary! { "S" => "JavaScript", "JS" => Object::string_literal(MARKER) } };
    let profile = document.add_object(Stream::new(dictionary! { "N" => 3, "Extra" => held(), "DestOutputProfileRef" => held() }, vec![1, 2, 3]));
    let mut intent = dictionary! { "Type" => "OutputIntent", "S" => "GTS_PDFA1", "OutputConditionIdentifier" => Object::string_literal("sRGB"), "DestOutputProfile" => profile };
    intent.extend(&held());
    let mut extension = dictionary! { "BaseVersion" => "1.7", "ExtensionLevel" => 3 };
    extension.extend(&held());
    let catalog = document.catalog_mut().unwrap();
    catalog.set("OutputIntents", vec![intent.into()]);
    catalog.set("Extensions", dictionary! { "ADBE" => extension, "Odd" => Object::string_literal(MARKER) });
    let source = session(document);
    let plain = session(sample());
    let output = assemble(&source, &plain).unwrap();
    assert!(!output.windows(MARKER.len()).any(|window| window == MARKER.as_bytes()));
    let kept = Document::load_mem(&output).unwrap();
    assert!(!kept.objects.values().any(|object| object.as_stream().is_ok_and(|stream| stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()) == MARKER.as_bytes())));
    assert!(kept.catalog().unwrap().has(b"OutputIntents") && kept.catalog().unwrap().has(b"Extensions"));
    assert_eq!(inspect(&source, &plain, CopyOperation::Combine).unwrap().1[0].question, ["This file carries extra details in its settings, such as an attached file, that will not be in the new file."]);
}

#[test]
fn languages_differ_only_beyond_capitals_and_that_is_noted() {
    let of = |language: &str| { let mut document = sample(); document.catalog_mut().unwrap().set("Lang", Object::string_literal(language)); session(document) };
    for (second, note) in [("EN-us", 0), ("de-DE", 1)] {
        let lost = inspect(&of("en-US"), &of(second), CopyOperation::Combine).unwrap().1;
        assert!(lost[1].question.is_empty());
        assert_eq!(lost[1].note.len(), note, "{second}");
    }
}

#[test]
fn a_stray_document_information_entry_in_the_catalog_is_ignored() {
    let plain = plain();
    let details = || dictionary! { "Producer" => text(MARKER), "Title" => text(MARKER), "Trapped" => "False", "Custom" => text(MARKER), "Author" => Object::Null };
    for kind in ["direct", "reference", "the file's own", "empty", "null"] {
        let mut document = sample();
        let own = document.add_object(dictionary! { "Title" => text("own title"), "Pages" => 6 });
        document.trailer.set("Info", own);
        let stray = match kind {
            "direct" => details().into(),
            "reference" => document.add_object(details()).into(),
            "the file's own" => own.into(),
            "empty" => Dictionary::new().into(),
            _ => Object::Null,
        };
        document.catalog_mut().unwrap().set("Info", stray);
        let source = session(document);
        for bytes in [assemble(&source, &plain).unwrap(), assemble(&plain, &source).unwrap(), assemble_insertion(&source, &plain, 2).unwrap(), assemble_replacement(&plain, &source, 0, 1).unwrap()] {
            assert!(!catalog(&bytes).0.has(b"Info") && !holds(&bytes, MARKER), "{kind}");
        }
        let output = Document::load_mem(&assemble(&source, &plain).unwrap()).unwrap();
        let title = output.dereference(output.trailer.get(b"Info").unwrap()).unwrap().1.as_dict().unwrap().get(b"Title").unwrap().as_str().unwrap().to_vec();
        assert_eq!(title, b"own title", "{kind}");
        assert_eq!(inspect(&source, &plain, CopyOperation::Combine).unwrap().1, [Losses::default(), Losses::default()], "{kind}");
    }
}

#[test]
fn a_catalog_info_entry_that_is_something_else_is_refused() {
    let plain = plain();
    let script = dictionary! { "S" => "JavaScript", "JS" => text("x") };
    for (what, stray) in [
        ("a script", script.clone().into()),
        ("a script beside a title", dictionary! { "Title" => text("x"), "Next" => script }.into()),
        ("a file", dictionary! { "F" => text("x.txt") }.into()),
        ("a title that is no text", dictionary! { "Title" => 4 }.into()),
        ("an unknown entry that is no text", dictionary! { "Title" => text("x"), "Custom" => vec![1.into()] }.into()),
        ("text", text("x")),
        ("nothing there", Object::Reference((999, 0))),
        ("a page", Object::Reference(sample().get_pages()[&2])),
    ] {
        let mut document = sample();
        document.catalog_mut().unwrap().set("Info", stray);
        let source = session(document);
        for (first, second) in [(&source, &plain), (&plain, &source)] { assert!(assemble(first, second).unwrap_err().contains("/Info"), "{what}"); }
    }
}
