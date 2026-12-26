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
//!   annotation, comment or string anywhere;
//! - text only where the plan has words for the page: the same content stream
//!   then also draws exactly those words, invisibly, in one fixed font whose
//!   character map holds exactly the characters used. No other operator, and
//!   no word near a mark. Without words there is no font at all;
//! - page count, order and size are the plan's;
//! - each image decodes to the pixels of its own page, every pixel a mark
//!   touches is 0,0,0, and the stream is the one canonical encoding of those
//!   pixels, so it cannot carry anything else.
//!
//! PDFium's part of the check (the file reopens, holds the planned words and no
//! others, and no character touches a mark) runs in the PDF worker just before
//! the copy is published.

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
/// The font's only glyph is a box: half an em wide, from 0.2 below the baseline to 0.8 above it.
const ADVANCE: f64 = 0.5;
const DESCENT: f64 = 0.2;
/// The code of the character between words, which reads as a space.
const SEPARATOR: usize = 0x2001;
const MAX_CHARACTERS: usize = 8_192;
const MAX_CONTENT_BYTES: usize = 64 * 1024 * 1024;
/// No word may come this close to a mark, in pixels. The job drops words nearer than 3; the rest is rounding.
const WORD_MARGIN: f64 = 2.5;
/// How far a drawn word may lie from its planned box, in points.
const PLACE_SLACK: f64 = 0.01;
/// The fixed font program: its length and hash.
const FONT_PROGRAM: (u64, &str) = (476, "2f2c703ad9e72d0245eb0f8d591cc51a4e33da3c1be0475429269bccbdc06b02");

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
    /// The words the page's invisible text must hold, in order. None for a page that is only a picture.
    pub(crate) words: Vec<ExpectedWord>,
}

/// One word and its box in points from the displayed page's top left.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExpectedWord {
    pub(crate) left: f64,
    pub(crate) top: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
    pub(crate) text: String,
}

/// The one font of the copy, and the characters its codes 1, 2, 3... stand for: page by page, each page's new characters in sorted order.
#[derive(Default)]
struct Font { id: Option<u32>, characters: Vec<char> }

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
    let mut font = Font::default();
    for (index, (id, expected)) in page_ids.into_iter().zip(pages).enumerate() {
        before_page(index as u32)?;
        check_page(&mut file, &mut objects, id, expected, &mut font).map_err(|what| fail(format!("page {}: {what}", index + 1)))?;
    }
    check_font(&mut file, &mut objects, &font).map_err(|what| fail(format!("the text font: {what}")))?;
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
        let line = scanner.line()?;
        let entries = dictionary(&line).or_else(|| font_line(id, &line)).ok_or_else(|| fail(format!("object {id} is not a plain dictionary")))?;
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

/// The three font objects that are not plain dictionaries (they hold a hyphen, a minus sign and two fixed strings) are
/// known by their whole line. The key given back has a space in it, so no dictionary in the file can look like one.
fn font_line(id: u32, line: &str) -> Option<Vec<(String, Value)>> {
    let after = |count: u32| id.saturating_add(count);
    let lines = [
        format!("<< /Type /Font /Subtype /Type0 /BaseFont /InvisibleOcrText /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>", after(1), after(5)),
        format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /InvisibleOcrText /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /DW 500 /CIDToGIDMap {} 0 R >>", after(1), after(3)),
        format!("<< /Type /FontDescriptor /FontName /InvisibleOcrText /Flags 5 /FontBBox [0 -200 500 800] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 800 /StemV 80 /FontFile2 {} 0 R >>", after(1)),
    ];
    lines.iter().position(|known| known == line).map(|which| vec![(font_key(which as u32), Value::Number("0".into()))])
}

fn font_key(which: u32) -> String { format!("font object {which}") }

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

fn check_page(file: &mut File, objects: &mut [Object], id: u32, expected: &ExpectedPage, font: &mut Font) -> Result<(), String> {
    let (page, stream) = take(objects, id)?;
    let values = exactly(&page, &["Type", "Parent", "MediaBox", "Resources", "Contents"])?;
    let (width, height) = (expected.page_width.to_string(), expected.page_height.to_string());
    let media_box = Value::Array(["0", "0", width.as_str(), height.as_str()].map(|text| Value::Number(text.to_owned())).to_vec());
    if stream.is_some() || !is_name(values[0], "Page") { return Err("the page object is wrong".into()); }
    if *values[2] != media_box { return Err("the page size is not the plan's".into()); }
    let Value::Dictionary(resources) = values[3] else { return Err("the page resources are wrong".into()) };
    let has_text = !expected.words.is_empty();
    let resources = exactly(resources, if has_text { &["XObject", "Font"] } else { &["XObject"] })?;
    let Value::Dictionary(images) = resources[0] else { return Err("the page resources are wrong".into()) };
    let image = reference(exactly(images, &["Image"])?[0])?;

    let (content, stream) = take(objects, reference(values[4])?)?;
    let drawing = format!("q\n{width} 0 0 {height} 0 0 cm\n/Image Do\nQ\n");
    let range = stream.ok_or("the page content is missing")?;
    if has_text {
        let Value::Dictionary(fonts) = resources[1] else { return Err("the page resources are wrong".into()) };
        let id = reference(exactly(fonts, &["F1"])?[0])?;
        if *font.id.get_or_insert(id) != id { return Err("the page has another font".into()); }
        let content = text_stream(file, &content, &[], range, MAX_CONTENT_BYTES)?;
        let text = content.strip_prefix(drawing.as_bytes()).ok_or("the page draws something other than its image and text")?;
        check_text(std::str::from_utf8(text).map_err(|_| "the page text has unexpected bytes")?, expected, &mut font.characters)?;
    } else {
        exactly(&content, &["Length"])?;
        if range.1 != drawing.len() as u64 || read_range(file, range)? != drawing.as_bytes() { return Err("the page draws something other than its image".into()); }
    }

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
    encoder.write_all(bytes).and_then(|_| encoder.finish()).map_err(|_| "a stream cannot be encoded again".into())
}

/// The data of a stream that belongs to the text. Its entries are `before`, then at most the filter, then the length, and
/// it is stored in the one way those bytes are ever stored: compressed when that saves something, plain otherwise.
fn text_stream(file: &mut File, entries: &[(String, Value)], before: &[&str], range: (u64, u64), limit: usize) -> Result<Vec<u8>, String> {
    let compressed = entries.iter().any(|(key, _)| key == "Filter");
    let values = exactly(entries, &[before, if compressed { &["Filter", "Length"] } else { &["Length"] }].concat())?;
    if range.1 > limit as u64 { return Err("a text stream is too large".into()); }
    let stored = read_range(file, range)?;
    if !compressed {
        return if deflate(&stored)?.len() + 19 >= stored.len() { Ok(stored) } else { Err("a text stream does not encode to the same bytes again".into()) };
    }
    if !is_name(values[before.len()], "FlateDecode") { return Err("a text stream has the wrong filter".into()); }
    let mut data = Vec::new();
    flate2::read::ZlibDecoder::new(stored.as_slice()).take(limit as u64 + 1).read_to_end(&mut data).map_err(|_| "a text stream cannot be decoded")?;
    if data.len() > limit { return Err("a text stream is too large".into()); }
    let again = deflate(&data)?;
    if again.len() + 19 < data.len() && again == stored { Ok(data) } else { Err("a text stream does not encode to the same bytes again".into()) }
}

/// The text part of a page: invisible, one matrix and one string for each planned word, with at most one separator
/// after a word, and nothing else.
fn check_text(text: &str, expected: &ExpectedPage, characters: &mut Vec<char>) -> Result<(), String> {
    let wrong = || "the page text is not in its only accepted form".to_owned();
    let lines = text.strip_prefix("BT\n/F1 1 Tf\n3 Tr\n").and_then(|text| text.strip_suffix("ET\n")).ok_or_else(wrong)?;
    let mut lines = lines.strip_suffix('\n').ok_or_else(wrong)?.split('\n');
    let (page_width, page_height) = (f64::from(expected.page_width), f64::from(expected.page_height));
    let near = [page_width / f64::from(expected.image_width) * WORD_MARGIN, page_height / f64::from(expected.image_height) * WORD_MARGIN];
    let meets = |[left, top, right, bottom]: [f64; 4], [across, down]: [f64; 2]| expected.marks.iter().any(|&[x, y, width, height]| {
        let (x0, y0) = (f64::from(x), f64::from(y));
        left < x0 + f64::from(width) + across && right > x0 - across && top < y0 + f64::from(height) + down && bottom > y0 - down
    });
    // The page's new characters take the next codes, in sorted order.
    let fresh = expected.words.iter().flat_map(|word| word.text.chars()).filter(|character| !characters.contains(character)).collect::<std::collections::BTreeSet<_>>();
    characters.extend(fresh);
    if characters.len() > MAX_CHARACTERS { return Err("the text has too many different characters".into()); }
    let mut planned = expected.words.iter();
    let mut may_separate = false;
    while let Some(matrix) = lines.next() {
        let string = lines.next().ok_or_else(wrong)?;
        let numbers = matrix.strip_suffix(" Tm").ok_or_else(wrong)?.split(' ').map(plain_decimal).collect::<Option<Vec<_>>>().ok_or_else(wrong)?;
        let &[across, 0.0, 0.0, down, x, baseline] = numbers.as_slice() else { return Err(wrong()) };
        if across <= 0.0 || down <= 0.0 { return Err(wrong()); }
        let digits = string.strip_prefix('<').and_then(|string| string.strip_suffix("> Tj")).ok_or_else(wrong)?;
        if digits.is_empty() || digits.len() % 4 != 0 || !digits.bytes().all(|digit| matches!(digit, b'0'..=b'9' | b'A'..=b'F')) { return Err(wrong()); }
        let codes = digits.as_bytes().chunks(4).map(|code| usize::from_str_radix(std::str::from_utf8(code).unwrap_or(""), 16).map_err(|_| wrong())).collect::<Result<Vec<_>, _>>()?;
        let bottom = page_height - (baseline - DESCENT * down);
        let place = [x, bottom - down, x + across * ADVANCE * codes.len() as f64, bottom];
        if place[0] < -PLACE_SLACK || place[1] < -PLACE_SLACK || place[2] > page_width + PLACE_SLACK || place[3] > page_height + PLACE_SLACK { return Err("a word lies outside the page".into()); }
        if codes == [SEPARATOR] {
            if !may_separate { return Err(wrong()); }
            may_separate = false;
            if meets(place, [0.0, 0.0]) { return Err("the space between two words touches a marked area".into()); }
            continue;
        }
        may_separate = true;
        let word = planned.next().ok_or("the page has more words than planned")?;
        if codes.len() != word.text.chars().count() { return Err("a word is not the planned one".into()); }
        for (code, character) in codes.into_iter().zip(word.text.chars()) {
            if code == 0 || characters.get(code - 1) != Some(&character) { return Err("a word is not the planned one".into()); }
        }
        let plan = [word.left, word.top, word.left + word.width, word.top + word.height];
        if place.iter().zip(plan).any(|(place, plan)| (place - plan).abs() > PLACE_SLACK) { return Err("a word is not at its planned place".into()); }
        if meets(place, near) { return Err("a word is too close to a marked area".into()); }
    }
    if planned.next().is_some() { return Err("the page has fewer words than planned".into()); }
    Ok(())
}

/// A decimal number in the one spelling a 32-bit number has.
fn plain_decimal(text: &str) -> Option<f64> { text.parse::<f32>().ok().filter(|value| value.is_finite() && value.to_string() == text && text != "-0").map(f64::from) }

/// The font: six objects in a row, all fixed except the map from codes to characters, which must be exactly the
/// characters the words use.
fn check_font(file: &mut File, objects: &mut [Object], font: &Font) -> Result<(), String> {
    let Some(id) = font.id else { return Ok(()) };
    for which in 0..3 {
        let (entries, stream) = take(objects, id.checked_add(which).ok_or("a reference points nowhere")?)?;
        if stream.is_some() || entries.len() != 1 || entries[0].0 != font_key(which) { return Err("a font object is wrong".into()); }
    }
    let mut data = |which: u32, before: &[&str]| -> Result<(Vec<(String, Value)>, Vec<u8>), String> {
        let (entries, stream) = take(objects, id + which)?;
        let data = text_stream(file, &entries, before, stream.ok_or("a font object is wrong")?, 1024 * 1024)?;
        Ok((entries, data))
    };
    let (entries, program) = data(3, &["Length1"])?;
    let hash = Sha256::digest(&program).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    if number(&entries[0].1).map(u64::from) != Some(FONT_PROGRAM.0) || program.len() as u64 != FONT_PROGRAM.0 || hash != FONT_PROGRAM.1 { return Err("the font program is not the fixed one".into()); }
    // Every code but 0 draws glyph 1.
    let glyphs = (0..=SEPARATOR).flat_map(|code| [0, u8::from(code != 0)]).collect::<Vec<_>>();
    if data(4, &[])?.1 != glyphs { return Err("the glyph table is not the fixed one".into()); }
    let mut map = String::from("/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n");
    for (block, characters) in font.characters.chunks(100).enumerate() {
        map.push_str(&format!("{} beginbfchar\n", characters.len()));
        for (at, character) in characters.iter().enumerate() {
            let units = character.encode_utf16(&mut [0; 2]).iter().map(|unit| format!("{unit:04X}")).collect::<String>();
            map.push_str(&format!("<{:04X}> <{units}>\n", block * 100 + at + 1));
        }
        map.push_str("endbfchar\n");
    }
    map.push_str(&format!("1 beginbfchar\n<{SEPARATOR:04X}> <0020>\nendbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n"));
    if data(5, &[])?.1 != map.as_bytes() { return Err("the character map is not exactly the characters used".into()); }
    Ok(())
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
