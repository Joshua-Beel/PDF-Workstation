//! Independent check of a finished redacted copy, read back from disk.
//!
//! This file shares no code with the writer (`ImageOnlyWriter` in
//! `searchable_pdf_stream.rs`) or with the blacking step (`raster_redaction.rs`)
//! and trusts nothing they recorded. It walks the file front to back, finds
//! every object itself and accepts only this shape:
//!
//! - header, objects back to back, one xref section, trailer, end: no byte is
//!   left over anywhere, and every object is used exactly once;
//! - a catalog with only `/Type` and `/Pages`, a two-level page tree, and per
//!   page one page object, one content stream that draws one image, and that
//!   image; the exact keys in the exact order, so there is no `/Info`, `/ID`,
//!   font, annotation, comment or string anywhere;
//! - page count, order and size are the plan's;
//! - each image decodes to the pixels of its own page, every pixel a mark
//!   touches is 0,0,0, and the stream is the one canonical encoding of those
//!   pixels, so it cannot carry anything else.
//!
//! PDFium's part of the check (the file reopens and holds no text) runs in the
//! PDF worker just before the copy is published.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

const HEADER: &[u8] = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n\n";
const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_LINE: u64 = 64 * 1024;
const MAX_IMAGE_PIXELS: u64 = 32_000_000;
const KIDS_PER_NODE: usize = 128;
/// A mark reaching this far into a pixel, or less, only does so through floating-point rounding.
const PIXEL_SLACK: f64 = 1e-6;

/// What the plan says one page of the copy must be.
pub(crate) struct ExpectedPage {
    pub(crate) page_width: f32,
    pub(crate) page_height: f32,
    pub(crate) image_width: u32,
    pub(crate) image_height: u32,
    /// The marks as requested: left, top, width, height in points from the displayed page's top left.
    pub(crate) marks: Vec<[f32; 4]>,
    /// SHA-256 of the page's RGB pixels after blacking.
    pub(crate) pixels_sha256: [u8; 32],
}

/// The checked file's size and hash, so a later step can tell it still holds the same bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Verified {
    pub(crate) bytes: u64,
    pub(crate) sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Name(String),
    Number(String),
    Reference(u32),
    Array(Vec<Value>),
    Dictionary(Vec<(String, Value)>),
}

struct Object {
    offset: u64,
    entries: Vec<(String, Value)>,
    /// Where the stream data starts, and its length.
    stream: Option<(u64, u64)>,
    used: bool,
}

/// Checks the whole file. `before_page` runs before each page's pixels are read and can stop the check.
pub(crate) fn verify_file(path: &Path, pages: &[ExpectedPage], mut before_page: impl FnMut(u32) -> Result<(), String>) -> Result<Verified, String> {
    let mut file = File::open(path).map_err(|_| "The copy could not be read back.".to_owned())?;
    let (mut objects, root, verified) = scan(&mut file)?;
    let page_ids = page_tree(&mut objects, root, pages.len())?;
    for (index, (id, expected)) in page_ids.into_iter().zip(pages).enumerate() {
        before_page(index as u32)?;
        check_page(&mut file, &mut objects, id, expected).map_err(|what| fail(format!("page {}: {what}", index + 1)))?;
    }
    if let Some(unused) = objects.iter().position(|object| !object.used) { return Err(fail(format!("object {} is not used", unused + 1))); }
    Ok(verified)
}

fn fail(what: impl std::fmt::Display) -> String { format!("The copy did not pass its final check ({what}).") }

struct Scanner<'f> {
    reader: BufReader<&'f mut File>,
    position: u64,
    length: u64,
    hasher: Sha256,
}

impl Scanner<'_> {
    fn exact(&mut self, expected: &[u8], what: &str) -> Result<(), String> {
        let mut bytes = vec![0; expected.len()];
        self.reader.read_exact(&mut bytes).map_err(|_| fail(format!("the file ends inside {what}")))?;
        self.hasher.update(&bytes);
        self.position += bytes.len() as u64;
        if bytes == expected { Ok(()) } else { Err(fail(format!("unexpected bytes in {what}"))) }
    }

    /// One line without its line feed.
    fn line(&mut self) -> Result<String, String> {
        let mut bytes = Vec::new();
        (&mut self.reader).take(MAX_LINE).read_until(b'\n', &mut bytes).map_err(|_| fail("the file cannot be read"))?;
        self.hasher.update(&bytes);
        self.position += bytes.len() as u64;
        if bytes.pop() != Some(b'\n') { return Err(fail("a line has no end")); }
        String::from_utf8(bytes).ok().filter(|line| line.is_ascii()).ok_or_else(|| fail("unexpected bytes between objects"))
    }

    fn skip(&mut self, count: u64) -> Result<(), String> {
        if count > self.length.saturating_sub(self.position) { return Err(fail("a stream runs past the end of the file")); }
        let mut left = count;
        while left > 0 {
            let chunk = self.reader.fill_buf().map_err(|_| fail("the file cannot be read"))?;
            let take = (chunk.len() as u64).min(left) as usize;
            if take == 0 { return Err(fail("the file ends inside a stream")); }
            self.hasher.update(&chunk[..take]);
            self.reader.consume(take);
            left -= take as u64;
        }
        self.position += count;
        Ok(())
    }
}

/// Reads the file once, front to back. Returns its objects (object `n` at index `n - 1`) and the catalog's number.
fn scan(file: &mut File) -> Result<(Vec<Object>, u32, Verified), String> {
    let length = file.metadata().map_err(|_| fail("the file cannot be read"))?.len();
    if length > MAX_FILE_BYTES { return Err(fail("the file is larger than 1 GiB")); }
    file.seek(SeekFrom::Start(0)).map_err(|_| fail("the file cannot be read"))?;
    let mut scanner = Scanner { reader: BufReader::with_capacity(1 << 20, file), position: 0, length, hasher: Sha256::new() };
    scanner.exact(HEADER, "the header")?;
    let mut found: std::collections::BTreeMap<u32, Object> = std::collections::BTreeMap::new();
    let xref = loop {
        let offset = scanner.position;
        let line = scanner.line()?;
        if line == "xref" { break offset; }
        let id = line.strip_suffix(" 0 obj").and_then(plain_number).filter(|id| *id > 0).ok_or_else(|| fail("unexpected bytes between objects"))?;
        let entries = dictionary(&scanner.line()?).ok_or_else(|| fail(format!("object {id} is not a plain dictionary")))?;
        let stream = match scanner.line()?.as_str() {
            "endobj" => None,
            "stream" => {
                let count = entries.iter().find(|(key, _)| key == "Length").and_then(|(_, value)| number(value)).ok_or_else(|| fail(format!("object {id} has no length")))?;
                let start = scanner.position;
                scanner.skip(u64::from(count))?;
                scanner.exact(b"\nendstream\nendobj\n", "the end of a stream")?;
                Some((start, u64::from(count)))
            }
            _ => return Err(fail(format!("object {id} has unexpected bytes after its dictionary"))),
        };
        if found.insert(id, Object { offset, entries, stream, used: false }).is_some() { return Err(fail(format!("object {id} appears twice"))); }
    };
    let size = found.len() as u32 + 1;
    if found.keys().copied().ne(1..size) { return Err(fail("the object numbers have gaps")); }
    scanner.exact(format!("0 {size}\n0000000000 65535 f\r\n").as_bytes(), "the xref table")?;
    for object in found.values() { scanner.exact(format!("{:010} 00000 n\r\n", object.offset).as_bytes(), "the xref table")?; }
    scanner.exact(b"trailer\n", "the trailer")?;
    let trailer = dictionary(&scanner.line()?).ok_or_else(|| fail("the trailer is not a plain dictionary"))?;
    let root = match trailer.as_slice() {
        [(first, count), (second, Value::Reference(root))] if first == "Size" && second == "Root" && number(count) == Some(size) => *root,
        _ => return Err(fail("the trailer has unexpected entries")),
    };
    scanner.exact(format!("startxref\n{xref}\n%%EOF\n").as_bytes(), "the end of the file")?;
    if scanner.position != length { return Err(fail("there are bytes after the end of the file")); }
    let verified = Verified { bytes: length, sha256: scanner.hasher.finalize().into() };
    Ok((found.into_values().collect(), root, verified))
}

/// An unsigned whole number in its only accepted spelling (no sign, no leading zero).
fn plain_number(text: &str) -> Option<u32> { text.parse::<u32>().ok().filter(|value| value.to_string() == text) }

fn number(value: &Value) -> Option<u32> { match value { Value::Number(text) => plain_number(text), _ => None } }

/// Parses one dictionary line. Only names, numbers, references, arrays and dictionaries exist here, with single
/// spaces; anything else (a string, a comment, a second space) is refused because the line must print back as itself.
fn dictionary(line: &str) -> Option<Vec<(String, Value)>> {
    let spaced = line.replace('[', "[ ").replace(']', " ]");
    let tokens: Vec<&str> = spaced.split(' ').collect();
    let mut at = 0;
    let Value::Dictionary(entries) = value(&tokens, &mut at, 0)? else { return None };
    (at == tokens.len() && print_dictionary(&entries) == line).then_some(entries)
}

fn value(tokens: &[&str], at: &mut usize, depth: usize) -> Option<Value> {
    if depth > 4 { return None; }
    let token = *tokens.get(*at)?;
    *at += 1;
    match token {
        "<<" => {
            let mut entries: Vec<(String, Value)> = Vec::new();
            loop {
                let key = *tokens.get(*at)?;
                *at += 1;
                if key == ">>" { return Some(Value::Dictionary(entries)); }
                let key = name(key)?;
                if entries.iter().any(|(other, _)| *other == key) { return None; }
                entries.push((key, value(tokens, at, depth + 1)?));
            }
        }
        "[" => {
            let mut items = Vec::new();
            while *tokens.get(*at)? != "]" { items.push(value(tokens, at, depth + 1)?); }
            *at += 1;
            Some(Value::Array(items))
        }
        _ if token.starts_with('/') => name(token).map(Value::Name),
        _ if !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.') => {
            if tokens.get(*at) == Some(&"0") && tokens.get(*at + 1) == Some(&"R") {
                *at += 2;
                return plain_number(token).map(Value::Reference);
            }
            Some(Value::Number(token.to_owned()))
        }
        _ => None,
    }
}

fn name(token: &str) -> Option<String> {
    token.strip_prefix('/').filter(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphanumeric())).map(str::to_owned)
}

fn print_dictionary(entries: &[(String, Value)]) -> String {
    let mut text = String::from("<<");
    for (key, value) in entries { text.push_str(&format!(" /{key} {}", print(value))); }
    text.push_str(" >>");
    text
}

fn print(value: &Value) -> String {
    match value {
        Value::Name(name) => format!("/{name}"),
        Value::Number(number) => number.clone(),
        Value::Reference(id) => format!("{id} 0 R"),
        Value::Array(items) => format!("[{}]", items.iter().map(print).collect::<Vec<_>>().join(" ")),
        Value::Dictionary(entries) => print_dictionary(entries),
    }
}

/// Marks object `id` as used (once only) and returns its entries and stream.
fn take(objects: &mut [Object], id: u32) -> Result<(Vec<(String, Value)>, Option<(u64, u64)>), String> {
    let object = id.checked_sub(1).and_then(|index| objects.get_mut(index as usize)).ok_or("a reference points nowhere")?;
    if object.used { return Err("an object is used twice".into()); }
    object.used = true;
    Ok((object.entries.clone(), object.stream))
}

/// The entries' values, if their keys are exactly `keys` in that order.
fn exactly<'v>(entries: &'v [(String, Value)], keys: &[&str]) -> Result<Vec<&'v Value>, String> {
    if entries.iter().map(|(key, _)| key.as_str()).ne(keys.iter().copied()) { return Err("an object has unexpected entries".into()); }
    Ok(entries.iter().map(|(_, value)| value).collect())
}

fn is_name(value: &Value, expected: &str) -> bool { matches!(value, Value::Name(name) if name == expected) }

fn reference(value: &Value) -> Result<u32, String> { match value { Value::Reference(id) => Ok(*id), _ => Err("a reference is missing".into()) } }

fn references(value: &Value) -> Result<Vec<u32>, String> { match value { Value::Array(items) => items.iter().map(reference).collect(), _ => Err("a list of references is missing".into()) } }

/// Walks catalog, page tree root and nodes, and returns the page objects in page order.
fn page_tree(objects: &mut [Object], root: u32, page_count: usize) -> Result<Vec<u32>, String> {
    let walk = |objects: &mut [Object]| -> Result<Vec<u32>, String> {
        let (catalog, stream) = take(objects, root)?;
        let values = exactly(&catalog, &["Type", "Pages"])?;
        if stream.is_some() || !is_name(values[0], "Catalog") { return Err("the catalog is wrong".into()); }
        let tree = reference(values[1])?;
        let (entries, stream) = take(objects, tree)?;
        let values = exactly(&entries, &["Type", "Count", "Kids"])?;
        if stream.is_some() || !is_name(values[0], "Pages") || number(values[1]) != u32::try_from(page_count).ok() { return Err("the page count is wrong".into()); }
        let mut pages = Vec::with_capacity(page_count);
        for node in references(values[2])? {
            let (entries, stream) = take(objects, node)?;
            let values = exactly(&entries, &["Type", "Parent", "Count", "Kids"])?;
            let kids = references(values[3])?;
            if stream.is_some() || !is_name(values[0], "Pages") || reference(values[1])? != tree || number(values[2]) != Some(kids.len() as u32) || kids.is_empty() || kids.len() > KIDS_PER_NODE { return Err("a page tree node is wrong".into()); }
            for kid in kids {
                let parent = kid.checked_sub(1).and_then(|index| objects.get(index as usize)).and_then(|page| page.entries.iter().find(|(key, _)| key == "Parent")).map(|(_, value)| value);
                if parent != Some(&Value::Reference(node)) { return Err("a page has the wrong parent".into()); }
                pages.push(kid);
            }
        }
        if pages.len() != page_count { return Err("the page count is wrong".into()); }
        Ok(pages)
    };
    walk(objects).map_err(fail)
}

fn check_page(file: &mut File, objects: &mut [Object], id: u32, expected: &ExpectedPage) -> Result<(), String> {
    let (page, stream) = take(objects, id)?;
    let values = exactly(&page, &["Type", "Parent", "MediaBox", "Resources", "Contents"])?;
    let (width, height) = (expected.page_width.to_string(), expected.page_height.to_string());
    let media_box = Value::Array(["0", "0", width.as_str(), height.as_str()].map(|text| Value::Number(text.to_owned())).to_vec());
    if stream.is_some() || !is_name(values[0], "Page") { return Err("the page object is wrong".into()); }
    if *values[2] != media_box { return Err("the page size is not the plan's".into()); }
    let Value::Dictionary(resources) = values[3] else { return Err("the page resources are wrong".into()) };
    let Value::Dictionary(images) = exactly(resources, &["XObject"])?[0] else { return Err("the page resources are wrong".into()) };
    let image = reference(exactly(images, &["Image"])?[0])?;

    let (content, stream) = take(objects, reference(values[4])?)?;
    exactly(&content, &["Length"])?;
    let drawing = format!("q\n{width} 0 0 {height} 0 0 cm\n/Image Do\nQ\n");
    let range = stream.ok_or("the page content is missing")?;
    if range.1 != drawing.len() as u64 || read_range(file, range)? != drawing.as_bytes() { return Err("the page draws something other than its image".into()); }

    let (entries, stream) = take(objects, image)?;
    check_image(file, &entries, stream.ok_or("the page image is missing")?, expected)
}

fn read_range(file: &mut File, (start, length): (u64, u64)) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; usize::try_from(length).map_err(|_| "a stream is too large")?];
    file.seek(SeekFrom::Start(start)).and_then(|_| file.read_exact(&mut bytes)).map_err(|_| "a stream cannot be read".to_owned())?;
    Ok(bytes)
}

fn deflate(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(bytes).and_then(|_| encoder.finish()).map_err(|_| "the image cannot be encoded again".into())
}

fn check_image(file: &mut File, entries: &[(String, Value)], range: (u64, u64), expected: &ExpectedPage) -> Result<(), String> {
    let compressed = entries.iter().any(|(key, _)| key == "Filter");
    let keys: &[&str] = if compressed { &["Type", "Subtype", "Width", "Height", "ColorSpace", "BitsPerComponent", "Filter", "DecodeParms", "Length"] } else { &["Type", "Subtype", "Width", "Height", "ColorSpace", "BitsPerComponent", "Length"] };
    let values = exactly(entries, keys)?;
    let (width, height) = (expected.image_width, expected.image_height);
    if !is_name(values[0], "XObject") || !is_name(values[1], "Image") || number(values[2]) != Some(width) || number(values[3]) != Some(height) { return Err("the image is not the plan's size".into()); }
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS { return Err("the image is too large".into()); }
    let bits = number(values[5]).ok_or("the image depth is wrong")?;
    let colors = if is_name(values[4], "DeviceGray") { 1 } else if is_name(values[4], "DeviceRGB") { 3 } else { return Err("the image colours are wrong".into()) };
    if !matches!((bits, colors), (1, 1) | (8, 1) | (8, 3)) { return Err("the image colours are wrong".into()); }
    let (columns, rows) = (width as usize, height as usize);
    let row_bytes = if bits == 1 { columns.div_ceil(8) } else { columns * colors as usize };
    let stored = read_range(file, range)?;

    // `rows_data`: with the PNG "Up" filter byte before each row when compressed, plain rows otherwise.
    let stride = if compressed { row_bytes + 1 } else { row_bytes };
    let rows_data = if compressed {
        let parameters = Value::Dictionary([("Predictor", "12".to_owned()), ("Colors", colors.to_string()), ("BitsPerComponent", bits.to_string()), ("Columns", width.to_string())].map(|(key, text)| (key.to_owned(), Value::Number(text))).to_vec());
        if !is_name(values[6], "FlateDecode") || *values[7] != parameters { return Err("the image filter is wrong".into()); }
        let mut decoded = Vec::new();
        decoded.try_reserve_exact(stride * rows + 1).map_err(|_| "there is not enough memory to check the image")?;
        flate2::read::ZlibDecoder::new(stored.as_slice()).take((stride * rows) as u64 + 1).read_to_end(&mut decoded).map_err(|_| "the image cannot be decoded")?;
        decoded
    } else {
        stored.clone()
    };
    if rows_data.len() != stride * rows { return Err("the image has the wrong length".into()); }

    let marks = expected.marks.iter().map(|mark| touched_pixels(*mark, expected)).collect::<Vec<_>>();
    let mut raw = vec![0_u8; row_bytes];
    let mut rgb = vec![0_u8; columns * 3];
    let mut packed = vec![0_u8; row_bytes];
    let mut hasher = Sha256::new();
    let (mut any_color, mut any_gray) = (false, false);
    for (y, row) in rows_data.chunks_exact(stride).enumerate() {
        if compressed {
            if row[0] != 2 { return Err("the image has an unexpected row filter".into()); }
            for (value, difference) in raw.iter_mut().zip(&row[1..]) { *value = value.wrapping_add(*difference); }
        } else {
            raw.copy_from_slice(row);
        }
        for (x, pixel) in rgb.chunks_exact_mut(3).enumerate() {
            match (bits, colors) {
                (1, _) => pixel.fill(if raw[x / 8] >> (7 - x % 8) & 1 == 1 { 255 } else { 0 }),
                (_, 1) => pixel.fill(raw[x]),
                _ => pixel.copy_from_slice(&raw[x * 3..x * 3 + 3]),
            }
            any_color |= pixel[0] != pixel[1] || pixel[1] != pixel[2];
            any_gray |= !matches!(pixel[0], 0 | 255);
        }
        if bits == 1 {
            // The unused bits after the last pixel of a row must be 0.
            packed.fill(0);
            for (x, pixel) in rgb.chunks_exact(3).enumerate() { if pixel[0] != 0 { packed[x / 8] |= 1 << (7 - x % 8); } }
            if packed != raw { return Err("the image has bits outside the page".into()); }
        }
        for &(left, top, right, bottom) in &marks {
            if (top..bottom).contains(&y) && rgb[left * 3..right * 3].iter().any(|value| *value != 0) { return Err("a marked area is not completely black".into()); }
        }
        hasher.update(&rgb);
    }
    if <[u8; 32]>::from(hasher.finalize()) != expected.pixels_sha256 { return Err("the pixels are not this page's".into()); }

    // One picture has one encoding: the smallest colour space that holds it, then the same compression.
    let smallest = if any_color { (8, 3) } else if any_gray { (8, 1) } else { (1, 1) };
    if (bits, colors) != smallest { return Err("the image is not stored in its smallest form".into()); }
    let same = if compressed {
        let again = deflate(&rows_data)?;
        again.len() + 19 < rows_data.len() && again == stored
    } else {
        let mut predicted = Vec::with_capacity((row_bytes + 1) * rows);
        let mut above = vec![0_u8; row_bytes];
        for row in rows_data.chunks_exact(row_bytes) {
            predicted.push(2);
            predicted.extend(row.iter().zip(&above).map(|(value, above)| value.wrapping_sub(*above)));
            above.copy_from_slice(row);
        }
        deflate(&predicted)?.len() + 19 >= predicted.len()
    };
    if same { Ok(()) } else { Err("the image does not encode to the same bytes again".into()) }
}

/// The pixels a mark reaches into: left, top, right, bottom (the last two exclusive).
fn touched_pixels([left, top, width, height]: [f32; 4], page: &ExpectedPage) -> (usize, usize, usize, usize) {
    let span = |start: f32, length: f32, points: f32, pixels: u32| {
        let per_page = |at: f64| at * f64::from(pixels) / f64::from(points);
        let first = (per_page(f64::from(start)) + PIXEL_SLACK).floor().clamp(0.0, f64::from(pixels));
        let end = (per_page(f64::from(start) + f64::from(length)) - PIXEL_SLACK).ceil().clamp(first, f64::from(pixels));
        (first as usize, end as usize)
    };
    let (x0, x1) = span(left, width, page.page_width, page.image_width);
    let (y0, y1) = span(top, height, page.page_height, page.image_height);
    (x0, y0, x1, y1)
}
