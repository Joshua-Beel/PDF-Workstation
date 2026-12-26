//! Thousands of partial covers with the real engine, on made-up pages with fixed seeds: no piece of a covered word may
//! be in the text of a copy, whatever the font, the size, the space between the letters, the tilt or the cut. Each test
//! also counts the ordinary words that are lost, on the lines a mark touches and on the others.

use super::*;

/// The page in points, and the size of a pixel.
const WIDE: f64 = 624.0;
const HIGH: f64 = 504.0;
const PIXEL: f64 = 0.48;

/// Text at a place across the page, or straight on after the last, and whether it is the word to cover.
type Item = (Option<f64>, String, bool);

struct Page { name: String, font: &'static str, size: f64, spacing: f64, degrees: f64, noise: bool, broken: bool, any_tilt: bool, rows: Vec<Vec<Item>>, pitch: f64, rules: String, first_cut: usize, thin: bool, may_be_unclear: bool, second_box: Option<[usize; 4]> }

/// The baseline of the first row.
fn first_baseline(page: &Page) -> f64 { (HIGH + page.pitch * (page.rows.len() as f64 - 1.0)) / 2.0 }

fn entries(font: &str) -> String { format!("/MediaBox [0 0 {WIDE} {HIGH}] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /{font} /Encoding /WinAnsiEncoding >> >> >>") }

fn content(page: &Page, only_secrets: bool) -> String {
    let (sin, cos) = page.degrees.to_radians().sin_cos();
    let (x, y) = (WIDE / 2.0, HIGH / 2.0);
    let mut out = if only_secrets { String::new() } else { page.rules.clone() };
    out += &format!("q {cos:.6} {sin:.6} {:.6} {cos:.6} {:.4} {:.4} cm ", -sin, x - x * cos + y * sin, y - x * sin - y * cos);
    for (row, items) in page.rows.iter().enumerate() {
        let baseline = first_baseline(page) - page.pitch * row as f64;
        let mut open = false;
        for (x, text, secret) in items {
            if let Some(x) = x {
                if open { out += "ET "; }
                out += &format!("BT /F1 {} Tf {x:.2} {baseline:.2} Td ", page.size);
                open = true;
            }
            out += &format!("{} Tr {} Tc ({text}) Tj ", if only_secrets && !secret { 3 } else { 0 }, if *secret { page.spacing } else { 0.0 });
        }
        out += "ET ";
    }
    out + "Q "
}

struct Random(u64);
impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % limit
    }
}

const CUTS: [&str; 12] = ["full", "left 35% to a gap", "left 50%", "left 80% to a gap", "right 50% to a gap", "right 25%", "middle 30% to 70%, gaps", "bottom half", "top half", "one letter", "bottom edge", "top edge"];

/// Which cut a row gets: one after another, or only the two thin ones.
fn cut_of(page: &Page, row: usize) -> usize { if page.thin { 10 + (row + page.first_cut) % 2 } else { (row + page.first_cut) % 11 } }

#[derive(Default)]
struct Count { covers: usize, words: usize, read: usize, refused: usize, unclear: usize, pieces: Vec<String>, on_marked_lines: [usize; 2], on_other_lines: [usize; 2] }

/// Covers one word on each row, one cut after another, then the same on every third row only. At most `most_unclear` of
/// these places may be on pages that get no text because of their tilt.
fn run(name: &str, pages: &[Page], most_unclear: usize) {
    let _serial = crate::ocr_process::test_lock();
    let job = Job::new();
    // The page and the secrets alone, drawn by the app itself.
    let sources = pages.iter().flat_map(|page| [false, true].map(|only| (entries(page.font), content(page, only)))).collect::<Vec<_>>();
    let mut pictures = Vec::new();
    for (at, part) in sources.chunks(12).enumerate() {
        let document = job.open(&format!("source{at}.pdf"), &pdf("", part, &[]));
        pictures.extend(page_images(&job.copy(&document, &[on(0, &[rect(0.0, 0.0, 1.0, 1.0)])], &format!("copy{at}.pdf"), reads(&[(200, 800, 40, 12, "word")])).0));
    }
    let engine = real_engine();
    let mut random = Random(77);
    let mut count = Count::default();
    for (page, pictures) in pages.iter().zip(pictures.chunks_exact_mut(2)) { cover(page, pictures, engine.as_ref(), &mut random, &mut count); }
    println!("{name}: {} of {} places to cover had text before; {} covers, {} pages refused, {} not read because of their tilt, {} pieces; lost {} of {} words on marked lines and {} of {} on other lines", count.read, count.words, count.covers, count.refused, count.unclear, count.pieces.len(), count.on_marked_lines[0], count.on_marked_lines[1], count.on_other_lines[0], count.on_other_lines[1]);
    assert!(count.covers > 0 && count.read * 4 > count.words && count.on_marked_lines[1] > 0 && count.on_other_lines[1] > 0);
    assert!(count.pieces.is_empty(), "{:#?}", count.pieces);
    assert_eq!(count.refused, 0);
    assert!(count.unclear <= most_unclear, "{} places got no text", count.unclear);
}

fn cover(page: &Page, pictures: &mut [(u32, u32, Vec<u8>)], engine: &dyn Recognizer, random: &mut Random, count: &mut Count) {
    let [(width, height, rgb), (_, _, alone)] = pictures else { unreachable!() };
    let (width, height) = (*width as usize, *height as usize);
    assert_eq!((width, height), ((WIDE / PIXEL).round() as usize, (HIGH / PIXEL).round() as usize));
    // The corner that was marked to get the pictures.
    for y in 0..5 { for picture in [&mut *rgb, &mut *alone] { picture[y * width * 3..(y * width + 5) * 3].fill(255); } }
    if page.noise {
        for pixel in rgb.chunks_exact_mut(3) { let value = i64::from(pixel[0]) * 225 / 255 + 12 + random.below(19) as i64 - 9; pixel.fill(value.clamp(0, 255) as u8); }
        for _ in 0..120 { let at = random.below((width * height) as u64) as usize * 3; rgb[at..at + 3].fill(90); }
    }
    // A grid of pale hairlines below the header leaves only pieces that are too small to measure, yet people and the engine
    // can read them.
    if page.broken { for (at, pixel) in rgb.chunks_exact_mut(3).enumerate().skip(width * ((HIGH - 460.0) / PIXEL) as usize) { if (at % width) % 6 == 0 || (at / width) % 6 == 0 { pixel.fill(pixel[0].max(190)); } } }
    let (sin, cos) = page.degrees.to_radians().sin_cos();
    // Sideways text is turned level for the cuts: left, top, right, bottom as its reader sees them, and back.
    let side = if page.degrees.abs() > 45.0 { page.degrees.signum() } else { 0.0 };
    let (w, h) = (width as f64, height as f64);
    let turned = |[l, t, r, b]: [f64; 4]| if side > 0.0 { [h - b, l, h - t, r] } else if side < 0.0 { [t, w - r, b, w - l] } else { [l, t, r, b] };
    let back = |[l, t, r, b]: [f64; 4]| if side > 0.0 { [t, h - r, b, h - l] } else if side < 0.0 { [w - b, l, w - t, r] } else { [l, t, r, b] };
    // The row a pixel belongs to.
    let row_of = |x: f64, y: f64| {
        let up = (HIGH / 2.0 - y * PIXEL) * cos - (x * PIXEL - WIDE / 2.0) * sin + HIGH / 2.0;
        ((first_baseline(page) + page.size * 0.3 - up) / page.pitch).round()
    };
    let mut ink = vec![Vec::new(); page.rows.len()];
    for (at, pixel) in alone.chunks_exact(3).enumerate() { if pixel[0] < 225 { let (x, y) = ((at % width) as f64, (at / width) as f64); let [left, top, ..] = turned([x, y, x + 1.0, y + 1.0]); ink[row_of(x, y) as usize].push((left as usize, top as usize)); } }
    let bounds = ink.iter().map(|ink| {
        let (x, y) = (ink.iter().map(|at| at.0), ink.iter().map(|at| at.1));
        [x.clone().min().unwrap(), y.clone().min().unwrap(), x.max().unwrap() + 1, y.max().unwrap() + 1]
    }).collect::<Vec<_>>();
    let boxes = bounds.iter().enumerate().map(|(row, &[left, top, right, bottom])| {
        let (across, half) = (right - left, top + (bottom - top) / 2);
        let clear = |x: usize| !ink[row].iter().any(|ink| ink.0 == x);
        let part = |percent: usize| left + across * percent / 100;
        // The middle of the nearest gap between two letters, if there is one.
        let gap = |percent: usize| {
            let at = part(percent);
            (0..across / 6).flat_map(|by| [at + by, at.saturating_sub(by)]).find(|x| *x > left && *x < right && clear(*x)).map_or(at, |x| {
                let (mut from, mut to) = (x, x);
                while clear(from - 1) { from -= 1; }
                while clear(to + 1) { to += 1; }
                (from + to + 1) / 2
            })
        };
        let (l, t, r, b) = (left.saturating_sub(4), top.saturating_sub(4), right + 4, bottom + 4);
        let cut = match cut_of(page, row) {
            0 => [left - 3, top - 3, right + 3, bottom + 3], 1 => [l, t, gap(35), b], 2 => [l, t, part(50), b], 3 => [l, t, gap(80), b], 4 => [gap(50), t, r, b],
            5 => [part(75), t, r, b], 6 => [gap(30), t, gap(70), b], 7 => [l, half, r, b], 8 => [l, t, r, half], 9 => [gap(45), t, gap(62).max(gap(45) + 3), b], 10 => [l, bottom - (bottom - top) / 8, r, b], _ => [l, t, r, top + (bottom - top) / 8],
        };
        back(cut.map(|at| at as f64)).map(|at| at as usize)
    }).collect::<Vec<_>>();
    let blacked = |rows: &[usize]| {
        let points = |pixels: usize| (pixels as f64 * PIXEL) as f32;
        let all = rows.iter().map(|row| boxes[*row]).chain(page.second_box).collect::<Vec<_>>();
        let marks = all.iter().map(|&[left, top, right, bottom]| rect(points(left) + 0.01, points(top) + 0.01, points(right - left) - 0.02, points(bottom - top) - 0.02)).collect();
        let blacked = render_blacked(&RedactionPage { page_width: WIDE as f32, page_height: HIGH as f32, image_width: width as u32, image_height: height as u32, marks }, || Ok(rgb.clone())).unwrap();
        assert_eq!(blacked.marked_pixels(), all);
        // The rule about lines needs the page's own tilt, whatever is covered.
        let mut picture = format!("P6\n{width} {height}\n255\n").into_bytes();
        picture.extend_from_slice(blacked.rgb());
        let tilt = crate::ocr_preprocess::tilt_beside(&picture, &all).unwrap();
        // Counted clockwise there. Level columns outweigh a sideways note.
        let expected = if side != 0.0 && !page.rules.is_empty() { 0.0 } else { 90.0 * (page.degrees / 90.0).round() - page.degrees };
        let right = match tilt { crate::ocr_preprocess::Tilt::Degrees { degrees, drift } => (degrees - expected).abs() <= drift, crate::ocr_preprocess::Tilt::Unclear => page.may_be_unclear };
        assert!(right || page.any_tilt || all.is_empty(), "{}: {tilt:?} with rows {rows:?} covered", page.name);
        blacked
    };
    let read = |rows: &[usize]| page_text(&blacked(rows), engine).map(|text| if text.unclear() { None } else { Some(text.words().iter().map(|word| ([word.x, word.y, word.x + word.width, word.y + word.height].map(|at| at / PIXEL), word.text.clone())).collect::<Vec<_>>()) });
    let shared = |a: [f64; 4], b: [f64; 4]| (a[2].min(b[2]) - a[0].max(b[0]), a[3].min(b[3]) - a[1].max(b[1]));
    let row = |at: [f64; 4]| row_of((at[0] + at[2]) / 2.0, (at[1] + at[3]) / 2.0);
    let secret = |at: [f64; 4]| bounds.iter().position(|bounds| {
        let bounds = bounds.map(|at| at as f64);
        let (x, y) = shared(turned(at), bounds);
        x > 2.0 && y > 0.3 * (bounds[3] - bounds[1]) && row(at) == row(back(bounds))
    });
    let refused = |count: &mut Count, reason: TextStop| { println!("{}: refused, {reason:?}", page.name); count.refused += 1; };
    count.words += page.rows.len();
    let before = match read(&[]) { Ok(Some(before)) => before, Ok(None) => { count.unclear += page.rows.len(); return } Err(reason) => return refused(count, reason) };
    count.read += (0..page.rows.len()).filter(|row| before.iter().any(|(at, _)| secret(*at) == Some(*row))).count();
    let before = before.into_iter().filter(|(at, text)| secret(*at).is_none() && text.chars().filter(|character| character.is_alphanumeric()).count() > 1).collect::<Vec<_>>();
    for step in [1, 3] {
        let rows = (0..page.rows.len()).step_by(step).collect::<Vec<_>>();
        let after = match read(&rows) { Ok(Some(after)) => after, Ok(None) => { count.unclear += rows.len(); continue } Err(reason) => { refused(count, reason); continue } };
        count.covers += rows.len();
        for (at, text) in &after {
            if let Some(row) = secret(*at).filter(|row| rows.contains(row)) { count.pieces.push(format!("{}, {}: {text:?} of {:?}", page.name, CUTS[cut_of(page, row)], page.rows[row].iter().find(|item| item.2).unwrap().1)); }
        }
        for (at, _) in &before {
            let lost = !after.iter().any(|(other, _)| { let (x, y) = shared(*at, *other); x > 0.5 * (at[2] - at[0]) && y > 0.4 * (at[3] - at[1]) });
            let line = if rows.iter().any(|marked| *marked as f64 == row(*at)) { &mut count.on_marked_lines } else { &mut count.on_other_lines };
            line[0] += usize::from(lost);
            line[1] += 1;
        }
    }
}

const COVERED: [&str; 5] = ["HOLLOWAY", "Montgomery", "1,250,000.00", "Hollingsworth", "William"];
const BEFORE: [&str; 5] = ["The deed from ", "Paid to ", "Record title of ", "It is agreed by ", "County clerk: "];
const AFTER: [&str; 5] = [" to the State of Texas and Oklahoma", " and wife, of Logan County", " on or by the due date in May", " as lessee under this agreement", " or his heirs, all of it"];

/// Letters below 6 points can be too small on the picture to show the tilt.
fn prose(name: String, font: &'static str, size: f64, spacing: f64, degrees: f64, noise: bool) -> Page {
    let shift = (size as usize + spacing as usize) % 5;
    let rows = (0..10).map(|row| vec![(Some(60.0), BEFORE[row % 5].to_owned(), false), (None, COVERED[(row * 3 + row / 5 + shift) % 5].to_owned(), true), (None, AFTER[(row * 2 + row / 5) % 5].to_owned(), false)]).collect();
    Page { name, font, size, spacing, degrees, noise, broken: false, any_tilt: false, rows, pitch: (size * 2.6).max(20.0), rules: String::new(), first_cut: 0, thin: false, may_be_unclear: size < 6.0, second_box: None }
}

const FONTS: [&str; 3] = ["Helvetica", "Times-Roman", "Courier"];

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_at_any_size() {
    run("sizes", &[4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 14.0].into_iter().flat_map(|size| FONTS.map(|font| prose(format!("{font} {size} pt"), font, size, 0.0, 0.0, false))).collect::<Vec<_>>(), 60);
}

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_on_single_spaced_lines() {
    run("single spaced", &[8.0, 10.0, 12.0].into_iter().flat_map(|size| FONTS.map(|font| Page { pitch: size * 1.2, ..prose(format!("{font} {size} pt, single spaced"), font, size, 0.0, 0.0, false) })).collect::<Vec<_>>(), 0);
}

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_with_any_space_between_the_letters() {
    let parts = [0.1, 0.15, 0.2, 0.25, 0.3, 0.4, 0.5, 0.65, 0.8, 1.0, 1.2, 1.5];
    run("spaced letters", &[6.0, 8.0, 10.0, 14.0].into_iter().flat_map(|size| parts.map(|part| prose(format!("Helvetica {size} pt, {:.1} pt between letters", size * part), "Helvetica", size, size * part, 0.0, false))).collect::<Vec<_>>(), 0);
}

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_on_tilted_scans() {
    run("tilted scans", &[-5.0, -3.0, -1.0, 1.0, 3.0, 5.0].into_iter().flat_map(|degrees| [(8.0, 0.0), (12.0, 0.0), (10.0, 3.0), (12.0, 5.0)].map(|(size, spacing)| prose(format!("tilt {degrees}, {size} pt, {spacing} pt between letters, noise"), "Times-Roman", size, spacing, degrees, true))).collect::<Vec<_>>(), 0);
}

/// The page's tilt must be found beside a level black box that outweighs the text.
#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_on_a_tilted_page_with_a_second_large_box() {
    // The size of the box, which lies just above the text.
    let boxes = [(575, 100), (575, 200)];
    run("second box", &[2.5, -4.0, 4.5].into_iter().flat_map(|degrees| [(12.0, 0.0), (16.0, 14.0)].into_iter().flat_map(move |(size, spacing)| boxes.into_iter().enumerate().flat_map(move |(at, second_box)| [1, 6].map(|rows| (degrees, size, spacing, at, second_box, rows))))).map(|(degrees, size, spacing, at, second_box, rows)| {
        let mut page = prose(format!("tilt {degrees}, {size} pt, {spacing} pt between letters, box {at}, {rows} lines"), "Helvetica", size, spacing, degrees, false);
        page.rows.truncate(rows);
        (page.pitch, page.first_cut, page.second_box) = (26.0, if rows == 1 { 10 } else { 5 }, None);
        let above = HIGH / 2.0 - (rows - 1) as f64 / 2.0 * page.pitch - page.size - (WIDE / 2.0 - 60.0) * f64::max(0.0, -degrees).to_radians().tan() - 10.0;
        let (bottom, (across, down)) = ((above / PIXEL) as usize, second_box);
        page.second_box = Some([125, bottom - down, 125 + across, bottom]);
        // A line can be too far from the end of the large box.
        page.may_be_unclear = true;
        page
    }).collect::<Vec<_>>(), 60);
}

/// Level dark things on a tilted page that are no boxes: the edges of a scan, a frame, a photo.
#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_on_tilted_scans_with_dark_edges() {
    // Uneven, as a scanner leaves them: `deep` points or a little more, in steps along the side.
    let side = |side: usize, deep: usize| (0..26).map(|step| {
        let (from, deep) = (step * 24, deep + (step * 7 + side) % 5);
        match side { 0 => format!("{from} 0 24 {deep} re f "), 1 => format!("0 {from} {deep} 24 re f "), 2 => format!("{from} {} 24 {deep} re f ", HIGH as usize - deep), _ => format!("{} {from} {deep} 24 re f ", WIDE as usize - deep) }
    }).collect::<String>();
    let things = [("bottom edge", side(0, 14)), ("deep bottom edge", side(0, 50)), ("left edge", side(1, 10)), ("two edges", side(0, 20) + &side(1, 8)), ("four edges", (0..4).map(|at| side(at, 12)).collect()),
        ("frame", "2 w 20 20 584 464 re S 20 440 584 44 re S ".into()), ("photo", "0.3 g 400 340 190 130 re f 0 g ".into())];
    let mut pages = Vec::new();
    for degrees in [0.0, 1.6, -3.0, 4.5] { for (thing, rules) in &things { for (size, spacing) in [(12.0, 0.0), (14.0, 12.0)] { for (rows, noise) in [(3, false), (3, true), (9, true)] {
        let mut page = prose(format!("{thing}, tilt {degrees}, {size} pt, {spacing} pt between letters, {rows} lines, noise {noise}"), "Helvetica", size, spacing, degrees, noise);
        page.rows.truncate(rows);
        // The row in the middle gets the thin box at the foot of the word.
        (page.pitch, page.rules, page.first_cut) = (26.0, rules.clone(), 21 - rows / 2);
        pages.push(page);
    } } } }
    run("dark edges", &pages, 0);
}

/// A level line of print, or specks as large as letters, above a few short lines that are tilted. Such a page may get no
/// text, but its tilt may not be taken wrongly.
#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_of_short_tilted_lines_under_a_level_header() {
    let mut random = Random(5);
    let specks = (0..900).map(|_| format!("{} {} 4 4 re f ", 20 + random.below(580), 60 + random.below(26))).collect::<String>();
    let things = [("no header", String::new()), ("court header", "BT /F1 10 Tf 60 478 Td (Case 2:26-cv-01042-ABC Document 17-3 Filed 03/04/26 Page 3 of 9 PageID 1187) Tj ET ".into()),
        ("fax header", "BT /F1 9 Tf 40 480 Td (03/04/2026 14:07 FAX 555 010 4477) Tj 270 0 Td (LOGAN COUNTY CLERK) Tj 200 0 Td (P. 003/009) Tj ET ".into()), ("specks", specks)];
    let mut pages = Vec::new();
    for degrees in [0.0, -3.0, 4.5] { for (thing, rules) in &things { for (size, spacing) in [(12.0, 0.0), (10.0, 3.0), (14.0, 12.0)] { for rows in [3, 6] { for thin in [false, true] {
        let mut page = prose(format!("{thing}, tilt {degrees}, {size} pt, {spacing} pt between letters, {rows} short lines, thin {thin}"), "Helvetica", size, spacing, degrees, false);
        page.rows.truncate(rows);
        for (row, items) in page.rows.iter_mut().enumerate() { items[2].1 = [" and wife", " of Logan", ""][row % 3].into(); }
        (page.pitch, page.rules, page.first_cut, page.thin, page.may_be_unclear) = (22.0, rules.clone(), rows + size as usize, thin, true);
        pages.push(page);
    } } } } }
    run("level header", &pages, 20);
}

/// One or two level lines as a court or a fax machine prints them, with the lowest baseline at `y`.
fn level_header(kind: usize, y: f64) -> String {
    let court = |y: f64| format!("BT /F1 10 Tf 60 {y:.1} Td (Case 2:26-cv-01042-ABC Document 17-3 Filed 03/04/26 Page 3 of 9 PageID 1187) Tj ET ");
    let fax = |y: f64| format!("BT /F1 9 Tf 40 {y:.1} Td (03/04/2026 14:07 FAX 555 010 4477) Tj 270 0 Td (LOGAN COUNTY CLERK) Tj 200 0 Td (P. 003/009) Tj ET ");
    match kind { 0 => court(y), 1 => fax(y), _ => court(y) + &fax(y + 14.0) }
}

const TILTS: [f64; 6] = [4.5, -3.0, 2.5, 1.6, 0.9, 0.0];

/// The same with the header one, two or five lines above the text, so that it lies near the boxes as well.
#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_between_a_level_header_and_tilted_lines() {
    let mut pages = Vec::new();
    for degrees in TILTS { for kind in 0..3 { for gap in [1.0, 2.0, 5.0] { for rows in [1, 3, 6] { for thin in [false, true] {
        let (size, spacing) = [(12.0, 0.0), (10.0, 3.0), (14.0, 12.0)][(pages.len() / 2 + pages.len() / 6) % 3];
        let mut page = prose(format!("header {kind}, {gap} lines above, tilt {degrees}, {size} pt, {spacing} pt between letters, {rows} lines, thin {thin}"), "Helvetica", size, spacing, degrees, false);
        page.rows.truncate(rows);
        for (row, items) in page.rows.iter_mut().enumerate() { items[2].1 = [" and wife", " of Logan", ""][row % 3].into(); }
        (page.pitch, page.first_cut, page.thin, page.may_be_unclear) = (22.0, pages.len() / 2 + rows, thin, true);
        // The first line starts on the left, which is its upper end when the page leans down to the right.
        let top = first_baseline(&page) + (250.0 * -degrees.to_radians().sin()).max(0.0);
        page.rules = level_header(kind, top + size * 0.8 + gap * 12.0);
        pages.push(page);
    } } } } }
    run("near a header", &pages, 20);
}

/// The covered word is in the level header itself, on a curved page, on a page with hardly any text, or a whole line.
#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_where_the_tilt_is_hard_to_tell() {
    let mut pages = Vec::new();
    let mut add = |mut page: Page, thin: bool| { (page.first_cut, page.thin, page.may_be_unclear) = (pages.len() / 2, thin, true); pages.push(page); };
    for thin in [false, true] {
        for degrees in TILTS {
            for (gap, rows) in [(1.0, 3), (1.0, 6), (2.0, 3), (2.0, 6), (5.0, 3), (5.0, 6)] {
                let mut below = prose(String::new(), "Helvetica", 12.0, 0.0, degrees, false);
                below.rows.truncate(rows);
                below.pitch = 22.0;
                // The header is the only row of the page, in the middle; the tilted lines hang below it.
                let down = first_baseline(&below) + (250.0 * degrees.to_radians().sin().abs()) + 10.0 + gap * 12.0 - HIGH / 2.0;
                let mut page = prose(format!("a word in the header, {rows} lines {gap} lines below at {degrees}, thin {thin}"), "Helvetica", 10.0, 0.0, 0.0, false);
                page.rows = vec![vec![(Some(60.0), "Case 2:26-cv-01042-ABC Filed by ".into(), false), (None, "Montgomery".into(), true), (None, " on 03/04/26 Page 3 of 9".into(), false)]];
                page.rules = format!("q 1 0 0 1 0 {:.2} cm {} Q ", -down, content(&below, false));
                add(page, thin);
            }
            for (after, spacing) in [("", 0.0), (" and wife", 0.0), (" to the State of Texas", 6.0)] {
                let mut page = prose(format!("one line at {degrees}, {after:?} after the word, {spacing} pt between letters, thin {thin}"), "Helvetica", 12.0, spacing, degrees, false);
                page.rows.truncate(1);
                page.rows[0][2].1 = after.into();
                add(page, thin);
            }
            for header in [false, true] {
                let mut page = prose(format!("whole lines at {degrees}, header {header}, thin {thin}"), "Helvetica", 12.0, 0.0, degrees, false);
                page.rows.truncate(6);
                for row in [1, 4] { for item in &mut page.rows[row] { item.2 = true; } }
                for row in [0, 2, 3, 5] { page.rows[row][0].2 = true; }
                if header { page.rules = level_header(0, first_baseline(&page) + 250.0 * degrees.to_radians().sin().abs() + 24.0); }
                add(page, thin);
            }
        }
        // The angle changes by 4 degrees from the left of the page to its right.
        for bend in [0.008, -0.008_f64] { for at in [70.0, 250.0, 430.0] { for middle in [0.0, 2.0] { for (size, spacing) in [(10.0, 0.0), (12.0, 5.0)] {
            let degrees = middle + bend * (at + 50.0 - WIDE / 2.0);
            let mut page = prose(format!("curved by {bend}, word at {at}, {degrees:.2} there, {size} pt, {spacing} pt between letters, thin {thin}"), "Helvetica", size, spacing, degrees, false);
            page.rows = (0..6).map(|row| vec![(Some(at), COVERED[row % 5].to_owned(), true)]).collect();
            let (sin, cos) = degrees.to_radians().sin_cos();
            for row in 0..6 {
                let (dx, dy) = (at - WIDE / 2.0, first_baseline(&page) - page.pitch * row as f64 - HIGH / 2.0);
                let (x0, y0) = (WIDE / 2.0 + dx * cos - dy * sin, HIGH / 2.0 + dx * sin + dy * cos);
                for (word, x) in ["County", "deeds", "record", "Logan", "either", "lessee", "north", "acres"].into_iter().zip((0..8).map(|at| 40.0 + 68.0 * f64::from(at))) {
                    // Room for the covered word.
                    if x + 45.0 > at && x < at + size * 8.0 + spacing * 11.0 { continue; }
                    let (sin, cos) = (degrees + bend * (x + 15.0 - x0)).to_radians().sin_cos();
                    let y = y0 + degrees.to_radians().tan() * (x - x0) + bend.to_radians() * (x - x0).powi(2) / 2.0;
                    page.rules += &format!("BT /F1 {size} Tf {cos:.5} {sin:.5} {:.5} {cos:.5} {x:.2} {y:.2} Tm ({word}) Tj ET ", -sin);
                }
            }
            add(page, thin);
        } } } }
    }
    run("hard to tell", &pages, 260);
}

/// Text that cannot be measured around the box, with a level header far away; a box at the edge of the page; a long box
/// on a curved page; a short header across a sideways page.
#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_where_no_line_near_the_box_can_be_measured() {
    let mut pages = Vec::new();
    for degrees in [4.5, -3.0, 2.5] { for (size, spacing) in [(12.0, 0.0), (14.0, 12.0)] { for thin in [false, true] {
        let named = |layout: &str| prose(format!("{layout}, tilt {degrees}, {size} pt, {spacing} pt between letters, thin {thin}"), "Helvetica", size, spacing, degrees, false);
        let mut add = |mut page: Page| { (page.first_cut, page.thin, page.may_be_unclear) = (pages.len(), thin, true); pages.push(page); };
        for kind in [0, 2] {
            let mut page = Page { broken: true, rules: level_header(kind, 470.0), ..named(&format!("broken letters, header {kind}")) };
            page.rows.truncate(4);
            add(page);
            let mut names = prose(String::new(), "Helvetica", 12.0, 0.0, degrees, false);
            names.rows = ["Smith", "J. Lee", "Ann", " ", "Poe", "R. Day", "Hall"].map(|name| vec![(Some(60.0), name.into(), false)]).into();
            let mut page = Page { rules: level_header(kind, 470.0) + &content(&names, false), ..named(&format!("short names, header {kind}")) };
            page.rows = vec![vec![(Some(60.0), COVERED[pages_word(size, kind)].into(), true)]];
            add(page);
            let mut page = Page { rules: level_header(kind, 470.0), ..named(&format!("By, header {kind}")) };
            page.rows = vec![vec![(Some(60.0), "By: ".into(), false), (None, COVERED[pages_word(size, kind)].into(), true)]];
            add(page);
        }
        // The header two lines above, and too few letters beside the covered name to measure.
        for gap in [24.0, 34.0] {
            let up = (60.0 - WIDE / 2.0) * f64::to_radians(degrees).tan() + size * 0.72 + 2.0 + gap;
            let mut page = Page { rules: level_header(0, HIGH / 2.0 + up), ..named(&format!("By, header {gap} pt above")) };
            page.rows = vec![vec![(Some(60.0), "By: ".into(), false), (None, COVERED[pages_word(size, gap as usize)].into(), true)]];
            add(page);
        }
        let mut page = named("at the edge of the page");
        page.rows = (0..3).map(|row| vec![(Some(4.0), COVERED[row].into(), true), (None, AFTER[row].into(), false)]).collect();
        add(page);
        let mut page = named("a short header across a sideways page");
        page.rules = content(&prose(String::new(), "Helvetica", 12.0, 0.0, 90.0 + degrees, false), false);
        // Too few letters to measure, so the page's own tilt is taken; no piece may be kept all the same.
        page.any_tilt = true;
        (page.degrees, page.rows) = (0.0, vec![vec![(Some(360.0), "No. 17 ".into(), false), (None, "William".into(), true)]]);
        add(page);
        // Lines that bend away from the straight long one that is covered.
        let mut page = named("a long box on a curved page");
        page.rows = vec![vec![(Some(120.0), "HOLLOWAY and Montgomery of Logan County".into(), true)]];
        page.rules = [-3.0, -2.0, -1.0, 1.0, 2.0, 3.0].into_iter().flat_map(|row| (0..8).map(move |word| (row, word))).map(|(row, word)| {
            let x = f64::from(word) * 68.0 - 260.0;
            let (slope, bend) = (degrees / 2.0, 0.008);
            let (sin, cos) = (slope + bend * (x + 15.0)).to_radians().sin_cos();
            format!("BT /F1 12 Tf {cos:.5} {sin:.5} {:.5} {cos:.5} {:.2} {:.2} Tm (agreed) Tj ET ", -sin, WIDE / 2.0 + x, HIGH / 2.0 + row * 26.0 + slope.to_radians().tan() * x + f64::to_radians(bend) * x * x / 2.0)
        }).collect();
        (page.degrees, page.size, page.spacing) = (degrees / 2.0, 12.0, 0.0);
        add(page);
    } } }
    run("no line near", &pages, 240);
}


/// A different word for each kind of page.
fn pages_word(size: f64, kind: usize) -> usize { (size as usize + kind) % 5 }

/// Whole pages on their side, and a sideways note between two columns of level text.
#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_of_sideways_text() {
    let level = (0..16).map(|row| [40.0, 400.0].map(|x| format!("BT /F1 10 Tf {x} {} Td ({}{}) Tj ET ", 440 - row * 24, BEFORE[row % 5], ["the county of Logan", "either of them", "the north half", "both parties"][row % 4])).concat()).collect::<String>();
    run("sideways", &[90.0, -90.0, 92.0, -88.0].into_iter().flat_map(|degrees| [(8.0, 0.0), (10.0, 0.0), (12.0, 0.0), (14.0, 0.0), (10.0, 3.0), (12.0, 5.0)].into_iter().flat_map(move |(size, spacing)| [false, true].map(|note| (degrees, size, spacing, note)))).map(|(degrees, size, spacing, note)| {
        let mut page = prose(format!("sideways {degrees}, {size} pt, {spacing} pt between letters, {}", if note { "a note" } else { "the whole page" }), "Helvetica", size, spacing, degrees, false);
        if note {
            page.first_cut = (size + spacing) as usize * 3;
            page.rows.truncate(3);
            page.rules = level.clone();
        }
        page
    }).collect::<Vec<_>>(), 0);
}

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_in_tables() {
    const NAMES: [&str; 5] = ["Smith, John", "Holloway, Ann", "Montgomery", "Lee, May", "Hollingsworth"];
    const AMOUNTS: [&str; 5] = ["12,500.00", "1,250.75", "480.00", "96,000.10", "7,300.00"];
    /// The columns' widths in characters.
    const COLUMNS: [f64; 6] = [4.0, 13.0, 3.0, 9.0, 4.0, 5.0];
    let mut pages = Vec::new();
    for size in [6.0, 8.0, 10.0, 12.0] { for ruled in [false, true] { for gap in [0.8, 1.5, 3.0] {
        let edges = COLUMNS.iter().scan(40.0, |x, wide| { *x += (wide * 0.52 + gap) * size; Some(*x) }).collect::<Vec<_>>();
        let rows = (0..20).map(|row| {
            let texts = [format!("{}", 1042 + row * 7), NAMES[row % 5].into(), "1/8".into(), AMOUNTS[(row * 2) % 5].into(), "Paid".into(), "Logan".into()];
            texts.into_iter().enumerate().map(|(column, text)| (Some(if column == 0 { 40.0 } else { edges[column - 1] }), text, column == if row < 10 { 1 } else { 3 })).collect::<Vec<Item>>()
        }).collect();
        let mut page = Page { name: format!("table {size} pt, {}, columns {gap} apart", if ruled { "ruled" } else { "plain" }), font: "Helvetica", size, spacing: 0.0, degrees: 0.0, noise: false, broken: false, any_tilt: false, rows, pitch: size * 1.9, rules: String::new(), first_cut: 0, thin: false, may_be_unclear: true, second_box: None };
        if ruled {
            let (top, back) = (first_baseline(&page) + page.pitch * 0.68, gap * size / 2.0);
            page.rules = "0.6 w ".into();
            for row in 0..=20 { let y = top - page.pitch * f64::from(row); page.rules += &format!("{:.2} {y:.2} m {:.2} {y:.2} l S ", 40.0 - back, edges[5] - back); }
            for x in std::iter::once(&40.0).chain(&edges) { page.rules += &format!("{:.2} {top:.2} m {0:.2} {:.2} l S ", x - back, top - page.pitch * 20.0); }
        }
        pages.push(page); } } }
    run("tables", &pages, 280);
}

#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn no_piece_is_kept_on_random_pages() {
    let pages = [11, 23, 5077].into_iter().flat_map(|seed| {
        let mut random = Random(seed);
        (0..28).map(|at| {
            let size = 4.0 + random.below(21) as f64 / 2.0;
            let spacing = if random.below(4) == 0 { 0.0 } else { size * random.below(80) as f64 / 100.0 };
            let degrees = if random.below(2) == 0 { 0.0 } else { random.below(90) as f64 / 10.0 - 4.5 };
            let font = ["Helvetica", "Times-Roman", "Courier", "Times-Bold", "Helvetica-Bold"][random.below(5) as usize];
            let noise = random.below(2) == 0;
            prose(format!("random {seed}.{at}: {font} {size} pt, {spacing:.1} pt between letters, tilt {degrees}, noise {noise}"), font, size, spacing, degrees, noise)
        }).collect::<Vec<_>>()
    }).collect::<Vec<_>>();
    run("random", &pages, 100);
}

/// The same box on each page of six, through the whole job, read back by PDFium.
#[test]
#[ignore = "needs the OCR engine (see the top of this file)"]
fn the_same_box_on_every_page_leaves_no_piece_in_the_finished_copy() {
    const CLEAR: &str = "This agreement is made in Denver between buyer and seller of land Page one two three four five six";
    let _serial = crate::ocr_process::test_lock();
    let job = Job::new();
    for (size, spacing) in [(6.0, 0.0), (9.0, 0.0), (12.0, 0.0), (9.0, 3.0), (12.0, 5.0)] {
        let page = |at: usize| (entries("Helvetica"), format!("BT /F1 {size} Tf 60 460 Td (Case file ) Tj {spacing} Tc (HOLLOWAY) Tj 0 Tc ( for the court) Tj ET BT /F1 12 Tf 60 {} Td (This agreement is made in Denver between) Tj ET BT /F1 12 Tf 60 {} Td (buyer and seller of land Page {}) Tj ET", 400 - at * 20, 200 - at * 9, ["one", "two", "three", "four", "five", "six"][at]));
        let document = job.open(&format!("{size}-{spacing}.pdf"), &pdf("", &(0..6).map(page).collect::<Vec<_>>(), &[]));
        let (start, long) = (60.0 + size * 4.28, size * 5.61 + spacing * 7.0);
        for (name, left, wide, up, high) in [("full", start - 1.0, long + 2.0, 0.78, 1.1), ("left half", start - 1.0, long * 0.5, 0.78, 1.1), ("right 60%", start + long * 0.4, long * 0.6 + 2.0, 0.78, 1.1), ("top half", start - 1.0, long + 2.0, 0.78, 0.45)] {
            let marks = (0..6).map(|page| on(page, &[rect(left as f32, (44.0 - size * up) as f32, wide as f32, (size * high) as f32)])).collect::<Vec<_>>();
            let (_, text, left_out) = job.copy(&document, &marks, "copy.pdf", real_engine());
            std::fs::remove_file(job.folder.path().join("copy.pdf")).unwrap();
            println!("{size} pt, {spacing} pt between letters, {name}: left out {left_out}");
            for text in text {
                assert!(text.split_whitespace().all(|word| CLEAR.split(' ').any(|clear| clear == word)), "{size} pt, {spacing} pt, {name}: {text:?}");
                assert!(["agreement", "Denver", "seller", "Page"].iter().all(|word| text.contains(word)), "{size} pt, {spacing} pt, {name}: {text:?}");
            }
        }
    }
}
