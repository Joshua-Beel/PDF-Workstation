use super::super::{assemble, assemble_insertion, assemble_replacement, inspect, CopyOperation, Losses};
use crate::editor::EditSession;
use lopdf::{dictionary, Dictionary, Document, Object};
use std::path::Path;

const MARKER: &str = "SM3BOOKMARK9";

fn sample() -> Document { Document::load(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }

fn session(mut document: Document) -> EditSession {
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    let pages = document.get_pages().len();
    EditSession::new(bytes, pages)
}

fn text(value: &str) -> Object { Object::string_literal(value) }

/// Adds top-level bookmarks, each with its own entries besides the title and links.
fn marked(document: &mut Document, items: Vec<(String, Dictionary)>) {
    let root = document.new_object_id();
    let ids: Vec<_> = items.iter().map(|_| document.new_object_id()).collect();
    for (index, (title, mut item)) in items.into_iter().enumerate() {
        item.set("Title", text(&title));
        item.set("Parent", root);
        if index > 0 { item.set("Prev", ids[index - 1]); }
        if let Some(next) = ids.get(index + 1) { item.set("Next", *next); }
        document.objects.insert(ids[index], item.into());
    }
    document.objects.insert(root, dictionary! { "Type" => "Outlines", "First" => ids[0], "Last" => ids[ids.len() - 1], "Count" => ids.len() as i64 }.into());
    document.catalog_mut().unwrap().set("Outlines", root);
}

/// The sample with a bookmark for each of the named pages (from 1).
fn to_pages(word: &str, pages: &[u32]) -> Document {
    let mut document = sample();
    let objects = document.get_pages();
    let items = pages.iter().map(|page| (format!("{word} {page}"), dictionary! { "Dest" => vec![objects[page].into(), "Fit".into()] })).collect();
    marked(&mut document, items);
    document
}

/// The titles of the output's bookmarks, in order, each with the page (from 0) it opens.
fn bookmarks(bytes: &[u8]) -> Vec<(String, Option<usize>)> {
    let document = Document::load_mem(bytes).unwrap();
    crate::outline_edit::read(&document).unwrap().into_iter().map(|entry| (entry.title, entry.source_page)).collect()
}

fn expected(list: &[(&str, usize)]) -> Vec<(String, Option<usize>)> { list.iter().map(|(title, page)| (title.to_string(), Some(*page))).collect() }

#[test]
fn bookmarks_of_both_files_are_joined_in_page_order_on_every_command() {
    let first = session(to_pages("a", &[1, 3]));
    let second = session(to_pages("b", &[2]));
    assert_eq!(bookmarks(&assemble(&first, &second).unwrap()), expected(&[("a 1", 0), ("a 3", 2), ("b 2", 7)]));
    assert_eq!(bookmarks(&assemble_insertion(&first, &second, 0).unwrap()), expected(&[("b 2", 1), ("a 1", 6), ("a 3", 8)]));
    assert_eq!(bookmarks(&assemble_insertion(&first, &second, 1).unwrap()), expected(&[("a 1", 0), ("b 2", 2), ("a 3", 8)]));
    assert_eq!(bookmarks(&assemble_insertion(&first, &second, 6).unwrap()), expected(&[("a 1", 0), ("a 3", 2), ("b 2", 7)]));
    assert_eq!(bookmarks(&assemble_replacement(&first, &second, 2, 1).unwrap()), expected(&[("a 1", 0), ("b 2", 3)]));
    let lost = inspect(&first, &second, CopyOperation::Replace { start: 2, count: 1 }).unwrap().1;
    assert_eq!(lost[0].question, ["1 bookmark that leads to a page that will not be in the new file, or nowhere, will be removed."]);
    assert_eq!(inspect(&first, &second, CopyOperation::Combine).unwrap().1, [Losses::default(), Losses::default()]);
}

#[test]
fn bookmarks_follow_the_link_rules_and_a_removed_page_takes_its_title() {
    let mut document = sample();
    let pages = document.get_pages();
    let goto = dictionary! { "S" => "GoTo", "D" => vec![pages[&2].into(), "Fit".into()] };
    let mut chained = goto.clone(); chained.set("Next", dictionary! { "S" => "JavaScript", "JS" => text(MARKER) });
    marked(&mut document, vec![
        ("go".into(), dictionary! { "A" => goto, "SE" => text(MARKER), "Odd" => text(MARKER) }),
        ("web".into(), dictionary! { "A" => dictionary! { "S" => "URI", "URI" => text("https://example.test/kept") } }),
        ("run".into(), dictionary! { "A" => dictionary! { "S" => "Launch", "F" => text(MARKER) } }),
        ("chain".into(), dictionary! { "A" => chained }),
        (MARKER.into(), dictionary! { "Dest" => vec![pages[&6].into(), "Fit".into()] }),
        ("number".into(), dictionary! { "Dest" => vec![3.into(), "Fit".into()] }),
    ]);
    let source = session(document);
    let plain = session(sample());
    // Page 6 is replaced: its bookmark and its title go.
    let output = assemble_replacement(&source, &plain, 5, 1).unwrap();
    assert!(!output.windows(MARKER.len()).any(|window| window == MARKER.as_bytes()));
    assert_eq!(bookmarks(&output), [("go".into(), Some(1)), ("web".into(), None), ("run".into(), None), ("chain".into(), None), ("number".into(), Some(3))]);
    let lost = inspect(&source, &plain, CopyOperation::Replace { start: 5, count: 1 }).unwrap().1;
    assert_eq!(lost[0].question, [
        "2 links or actions that this app does not carry over, such as ones that run a program or a script, will be removed.",
        "1 bookmark that leads to a page that will not be in the new file, or nowhere, will be removed.",
    ]);
}

#[test]
fn a_file_description_holds_words_only() {
    for (description, kept) in [(text("a report"), true), (Object::Dictionary(dictionary! { "Held" => text(MARKER) }), false)] {
        let mut document = sample();
        let file = dictionary! { "F" => text("other.pdf"), "Desc" => description };
        marked(&mut document, vec![("away".into(), dictionary! { "A" => dictionary! { "S" => "GoToR", "F" => file, "D" => vec![0.into(), "Fit".into()] } })]);
        let output = assemble(&session(document), &session(sample())).unwrap();
        let output = Document::load_mem(&output).unwrap();
        let actions = output.objects.values().filter(|object| object.as_dict().is_ok_and(|item| item.has(b"Title") && item.has(b"A"))).count();
        assert_eq!(actions, usize::from(kept));
    }
}

#[test]
fn damaged_and_too_many_bookmarks_are_left_out_and_told() {
    let plain = session(sample());
    let mut looped = to_pages("loop", &[1, 2]);
    let root = looped.catalog().unwrap().get(b"Outlines").unwrap().as_reference().unwrap();
    let first = looped.get_dictionary(root).unwrap().get(b"First").unwrap().as_reference().unwrap();
    let second = looped.get_dictionary(first).unwrap().get(b"Next").unwrap().as_reference().unwrap();
    looped.get_dictionary_mut(second).unwrap().set("Next", first);
    let looped = session(looped);
    let good = session(to_pages("good", &[1]));
    assert_eq!(bookmarks(&assemble(&looped, &good).unwrap()), expected(&[("good 1", 6)]));
    assert_eq!(inspect(&looped, &good, CopyOperation::Combine).unwrap().1[0].question, ["This file's bookmarks could not be read and will not be in the new file."]);
    let many = session(to_pages("many", &[1; 600]));
    let output = assemble(&many, &many).unwrap();
    assert_eq!(bookmarks(&output).len(), 600);
    assert_eq!(inspect(&many, &many, CopyOperation::Combine).unwrap().1[1].question, ["There are too many bookmarks for one file, so this file's bookmarks will not be in the new file."]);
    assert!(inspect(&plain, &many, CopyOperation::Combine).unwrap().1[1].question.is_empty());
}

/// Chapter 1 (page 1) holding a section on page 5, then Chapter 2 on page 6.
fn chapters() -> Document {
    let mut document = sample();
    let pages = document.get_pages();
    let to = |page: u32| Object::Array(vec![pages[&page].into(), "Fit".into()]);
    let (root, one, section, two) = (document.new_object_id(), document.new_object_id(), document.new_object_id(), document.new_object_id());
    document.objects.insert(one, dictionary! { "Title" => text("Chapter 1"), "Parent" => root, "Next" => two, "First" => section, "Last" => section, "Count" => 1, "Dest" => to(1) }.into());
    document.objects.insert(section, dictionary! { "Title" => text("Section 1.2"), "Parent" => one, "Dest" => to(5) }.into());
    document.objects.insert(two, dictionary! { "Title" => text("Chapter 2"), "Parent" => root, "Prev" => one, "Dest" => to(6) }.into());
    document.objects.insert(root, dictionary! { "Type" => "Outlines", "First" => one, "Last" => two, "Count" => 3 }.into());
    document.catalog_mut().unwrap().set("Outlines", root);
    document
}

#[test]
fn a_chapter_is_not_passed_over_for_a_section_under_it() {
    let first = session(chapters());
    let second = session(to_pages("new", &[1]));
    for output in [assemble_insertion(&first, &second, 2).unwrap(), assemble_replacement(&first, &second, 2, 1).unwrap()] {
        let titles: Vec<_> = bookmarks(&output).into_iter().map(|(title, _)| title).collect();
        assert_eq!(titles, ["Chapter 1", "Section 1.2", "new 1", "Chapter 2"]);
    }
}

#[test]
fn a_removed_page_takes_the_title_even_when_a_script_follows() {
    let mut document = sample();
    let pages = document.get_pages();
    let goto = dictionary! { "S" => "GoTo", "D" => vec![pages[&6].into(), "Fit".into()], "Next" => dictionary! { "S" => "JavaScript", "JS" => text("x") } };
    marked(&mut document, vec![(MARKER.into(), dictionary! { "A" => goto })]);
    let source = session(document);
    let plain = session(sample());
    let output = assemble_replacement(&source, &plain, 5, 1).unwrap();
    assert!(!output.windows(MARKER.len()).any(|window| window == MARKER.as_bytes()));
    assert!(bookmarks(&output).is_empty());
}

#[test]
fn too_deep_bookmarks_are_told_as_such_and_ones_already_deleted_are_not_counted() {
    let plain = session(sample());
    let many = session(to_pages("many", &[1; 1001]));
    assert_eq!(inspect(&many, &plain, CopyOperation::Combine).unwrap().1[0].question, ["This file has too many bookmarks, or bookmarks nested too deeply, so they will not be in the new file."]);
    let mut source = session(to_pages("p", &[1, 6]));
    source.apply(crate::editor::PageEdit::Delete { pages: vec![5] }).unwrap();
    assert!(inspect(&source, &plain, CopyOperation::Combine).unwrap().1[0].question.is_empty());
}
