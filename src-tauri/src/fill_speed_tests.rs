//! How long placing marks takes. Run alone in a release build:
//! `cargo test --release --bin pdf-workstation fill_speed_tests -- --ignored --nocapture --test-threads=1`
use crate::editor::{CropBox, EditSession};
use crate::fill_items::{FillKind, Mark};
use lopdf::{dictionary, Dictionary, Document, Object, Stream};
use std::{fmt::Write as _, time::Instant};

/// `pages` pages with `content` each, beside `extra` small objects the document uses.
fn source(pages: usize, extra: usize, content: &[u8]) -> Vec<u8> {
    let mut document = Document::with_version("1.4");
    let root = document.new_object_id();
    let kids: Vec<Object> = (0..pages).map(|_| {
        let content = document.add_object(Stream::new(Dictionary::new(), content.to_vec()));
        document.add_object(dictionary! { "Type" => "Page", "Parent" => root, "Contents" => content }).into()
    }).collect();
    document.objects.insert(root, dictionary! { "Type" => "Pages", "Count" => pages as i64, "Kids" => kids, "MediaBox" => vec![0.into(), 0.into(), 300.into(), 400.into()] }.into());
    let used: Vec<Object> = (0..extra).map(|index| document.add_object(dictionary! { "Index" => index as i64 }).into()).collect();
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => root, "PieceInfo" => used });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes
}

#[test]
#[ignore = "a measurement to run by hand in a release build"]
fn time_to_place_marks() {
    let mut vector = String::new();
    for index in 0..500_000 { let _ = write!(vector, "{} {} m {} {} l S\n", index % 300, index % 400, (index + 7) % 300, (index + 9) % 400); }
    for (name, source, pages) in [("300,000 objects", source(2, 300_000, b"q Q"), 2), ("2 pages of vector content", source(2, 0, vector.as_bytes()), 2)] {
        println!("{name}: {:.1} MB, {:.1} MB of content on each page", source.len() as f64 / 1e6, if pages == 2 && name.contains("vector") { vector.len() as f64 / 1e6 } else { 0.0 });
        let mut session = EditSession::new(source, pages);
        for (what, page) in [("first mark on page 1", 0), ("second mark on page 1", 0), ("first mark on page 2", 1), ("second mark on page 2", 1)] {
            let started = Instant::now();
            let next = session.proposed_fill(page, CropBox { left: 50.0, bottom: 60.0, right: 80.0, top: 90.0 }, 0, [0.0; 3], FillKind::Mark { mark: Mark::Tick, width: 2.0 }).unwrap();
            let placed = started.elapsed();
            session.note_source(&next).unwrap().unwrap();
            println!("  {what}: place {placed:.2?}, preview {:.2?}, together {:.2?}", started.elapsed() - placed, started.elapsed());
            session.commit_comments(next);
        }
        let started = Instant::now(); session.export(None).unwrap(); println!("  save: {:.2?}", started.elapsed());
    }
}
