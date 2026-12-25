//! Strict reading of a page's own content, to decide whether marks can safely be drawn after it (SM7 A-7, A-8).
//!
//! The page's streams are decoded under one explicit limit, never with a fallback to raw bytes, and joined with
//! white space, because an operator and its operands may sit in different streams. Two independent readers must then
//! agree on the list of operators: `Content::decode_strict` and the small scanner below, which splits words the way
//! viewers do. A page that is damaged, that either reader cannot finish, or that leaves a graphics state, text
//! object, marked-content section, path or clip open is refused. Nothing here changes the document.

use lopdf::{content::{Content, Operation}, Dictionary, Document, Object, ObjectId, Stream};
use std::collections::HashSet;

/// The most decoded content one page may have, over all its streams.
pub(crate) const MAX_PAGE_CONTENT: usize = 16 * 1024 * 1024;
/// The most content streams one page may name.
pub(crate) const MAX_CONTENT_PARTS: usize = 4_096;
/// The most words that look like operators (counted before the full parse, which needs far more memory per word).
const MAX_OPERATOR_WORDS: usize = 4_000_000;
const MAX_DEPTH: usize = 512;

const UNREADABLE: &str = "This page's content could not be read with certainty, so marks cannot be added to it.";
const TOO_LARGE: &str = "This page's content is too large for adding marks.";
const FILTER: &str = "This page's content uses a compression method that marks cannot be added to yet.";

/// What the writer needs to know about a page's existing content.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct PageContent {
    /// References to the existing content streams, in order.
    pub parts: Vec<ObjectId>,
    /// Every name the content draws with `Do`, defined or not.
    pub drawn_names: HashSet<Vec<u8>>,
}

/// Reads the content of `page` and refuses it unless marks drawn afterwards would be unaffected by it.
pub(crate) fn read_page(document: &Document, page: &Dictionary) -> Result<PageContent, String> {
    let parts = content_parts(document, page)?;
    let mut joined = Vec::new();
    let mut joins = Vec::new();
    for id in &parts {
        let Some(Object::Stream(stream)) = document.objects.get(id) else { return Err(UNREADABLE.into()) };
        joined.extend(decode_stream(stream, MAX_PAGE_CONTENT - joined.len())?);
        if joined.len() >= MAX_PAGE_CONTENT { return Err(TOO_LARGE.into()); }
        joins.push(joined.len());
        joined.push(b'\n');
    }
    let mut drawn_names = check_content(&joined)?;
    // Some viewers join the parts with a space, which would carry a comment at the end of one part into the next.
    // Such a page must be safe read either way. The last part does not matter: the writer's own begins on a new line.
    joins.pop();
    if joins.iter().any(|end| joined[..*end].iter().rev().take_while(|byte| !matches!(byte, b'\r' | b'\n')).any(|byte| *byte == b'%')) {
        for end in joins { joined[end] = b' '; }
        drawn_names.extend(check_content(&joined)?);
    }
    Ok(PageContent { parts, drawn_names })
}

/// The page's content streams: none, one reference, or an array of references (the array may be its own object).
fn content_parts(document: &Document, page: &Dictionary) -> Result<Vec<ObjectId>, String> {
    let refused = || UNREADABLE.to_owned();
    let mut value = match page.get(b"Contents") { Ok(value) => value, Err(_) => return Ok(Vec::new()) };
    for _ in 0..8 {
        match value {
            Object::Null => return Ok(Vec::new()),
            Object::Reference(id) => match document.objects.get(id) {
                Some(Object::Stream(_)) => return Ok(vec![*id]),
                Some(next) => value = next,
                None => return Err(refused()),
            },
            Object::Array(items) => {
                if items.len() > MAX_CONTENT_PARTS { return Err(TOO_LARGE.into()); }
                return items.iter().map(|item| match item {
                    Object::Reference(id) if matches!(document.objects.get(id), Some(Object::Stream(_))) => Ok(*id),
                    _ => Err(refused()),
                }).collect();
            }
            _ => return Err(refused()),
        }
    }
    Err(refused())
}

/// Decodes one content stream within `limit`, or refuses. lopdf returns what it could read of damaged Flate data
/// without an error, so the checksum at the end of the data is compared with the decoded bytes here.
pub(crate) fn decode_stream(stream: &Stream, limit: usize) -> Result<Vec<u8>, String> {
    if stream.dict.has(b"F") || stream.dict.has(b"FFilter") { return Err(UNREADABLE.into()); }
    let filters: Vec<&[u8]> = match stream.dict.get(b"Filter") {
        Err(_) | Ok(Object::Null) => Vec::new(),
        Ok(Object::Name(name)) => vec![name],
        Ok(Object::Array(names)) => names.iter().map(|name| name.as_name().map_err(|_| FILTER.to_owned())).collect::<Result<_, _>>()?,
        Ok(_) => return Err(FILTER.into()),
    };
    if filters.len() > 4 { return Err(FILTER.into()); }
    if !filters.is_empty() && !plain_parameters(stream.dict.get(b"DecodeParms").ok()) { return Err(FILTER.into()); }
    let mut data = std::borrow::Cow::Borrowed(stream.content.as_slice());
    for filter in filters {
        data = std::borrow::Cow::Owned(match filter {
            b"FlateDecode" => inflate(&data, limit)?,
            b"ASCII85Decode" => ascii85(&data, limit)?,
            _ => return Err(FILTER.into()),
        });
    }
    if data.len() > limit { return Err(TOO_LARGE.into()); }
    Ok(data.into_owned())
}

/// Whether `/DecodeParms` changes nothing: absent, null, or without a predictor.
fn plain_parameters(value: Option<&Object>) -> bool {
    match value {
        None | Some(Object::Null) => true,
        Some(Object::Dictionary(parameters)) => match parameters.get(b"Predictor") { Err(_) => true, Ok(predictor) => predictor.as_i64().ok() == Some(1) },
        Some(Object::Array(values)) => values.iter().all(|value| !matches!(value, Object::Array(_)) && plain_parameters(Some(value))),
        _ => false,
    }
}

fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if data.is_empty() { return Ok(Vec::new()); }
    let stream = Stream::new(lopdf::dictionary! { "Filter" => "FlateDecode" }, data.to_vec());
    let output = stream.decompressed_content_with_limit(limit).map_err(|error| if matches!(error, lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })) { TOO_LARGE } else { UNREADABLE })?;
    let sum = adler32(&output).to_be_bytes();
    // Writers may leave an end-of-line marker inside the stream's length, and nothing else.
    let end = data.len() - data.iter().rev().take(2).take_while(|byte| matches!(byte, b'\r' | b'\n')).count();
    if (end..=data.len()).any(|end| end >= 6 && data[end - 4..end] == sum) { Ok(output) } else { Err(UNREADABLE.into()) }
}

pub(crate) fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in data.chunks(5_552) {
        for byte in chunk { a += u32::from(*byte); b += a; }
        a %= 65_521; b %= 65_521;
    }
    b << 16 | a
}

fn ascii85(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();
    let (mut group, mut count) = (0u64, 0usize);
    let mut bytes = data.iter().copied().filter(|byte| !is_space(*byte));
    let mut ended = false;
    while let Some(byte) = bytes.next() {
        match byte {
            b'z' if count == 0 => output.extend([0; 4]),
            b'!'..=b'u' => {
                group = group * 85 + u64::from(byte - b'!'); count += 1;
                if count == 5 { output.extend(u32::try_from(group).map_err(|_| UNREADABLE)?.to_be_bytes()); group = 0; count = 0; }
            }
            b'~' => { ended = bytes.next() == Some(b'>') && bytes.next().is_none(); break; }
            _ => return Err(UNREADABLE.into()),
        }
        if output.len() > limit { return Err(TOO_LARGE.into()); }
    }
    if !ended || count == 1 { return Err(UNREADABLE.into()); }
    if count > 1 {
        for _ in count..5 { group = group * 85 + 84; }
        output.extend(&u32::try_from(group).map_err(|_| UNREADABLE)?.to_be_bytes()[..count - 1]);
    }
    Ok(output)
}

fn is_space(byte: u8) -> bool { matches!(byte, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ') }
fn is_delimiter(byte: u8) -> bool { matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%') }
fn is_regular(byte: u8) -> bool { !is_space(byte) && !is_delimiter(byte) }

/// Both readers and the state check over a page's joined content. Returns the names drawn with `Do`.
pub(crate) fn check_content(data: &[u8]) -> Result<HashSet<Vec<u8>>, String> {
    let starts = data.iter().scan(false, |inside, byte| { let letter = byte.is_ascii_alphabetic() || matches!(byte, b'\'' | b'"'); let start = letter && !*inside; *inside = letter; Some(start) });
    if starts.filter(|start| *start).count() > MAX_OPERATOR_WORDS { return Err(TOO_LARGE.into()); }
    let content = Content::decode_strict(data).map_err(|_| UNREADABLE)?;
    let words = scan(data, &content.operations)?;
    if words.len() != content.operations.len() || words.iter().zip(&content.operations).any(|(word, operation)| *word != operation.operator.as_bytes()) { return Err(UNREADABLE.into()); }
    check_state(&content.operations)?;
    Ok(content.operations.iter().filter(|operation| operation.operator == "Do").filter_map(|operation| operation.operands.last()?.as_name().ok().map(<[u8]>::to_vec)).collect())
}

/// The byte length of an inline image's data, when both its form and its size are certain. Only unfiltered images
/// with a device colour space are: any other needs its data decoded to know where it ends.
fn inline_image_length(operation: &Operation) -> Result<usize, String> {
    let [Object::Stream(image)] = operation.operands.as_slice() else { return Err(UNREADABLE.into()) };
    let known: [(&[u8], &[u8]); 9] = [(b"W", b"Width"), (b"H", b"Height"), (b"BPC", b"BitsPerComponent"), (b"CS", b"ColorSpace"), (b"IM", b"ImageMask"), (b"D", b"Decode"), (b"I", b"Interpolate"), (b"Intent", b"Intent"), (b"L", b"Length")];
    let count = |wanted: &[u8]| image.dict.iter().filter(|(key, _)| key.as_slice() == wanted).count();
    // `Length` is set by lopdf itself; every other key must be known and given in one form only.
    if image.dict.iter().any(|(key, _)| !known.iter().any(|(short, long)| key == short || key == long)) || known[..8].iter().any(|(short, long)| short != long && count(short) + count(long) > 1) { return Err(UNREADABLE.into()); }
    let get = |short: &[u8], long: &[u8]| image.dict.get(short).or_else(|_| image.dict.get(long)).ok();
    let number = |short: &[u8], long: &[u8]| get(short, long).and_then(|value| value.as_i64().ok()).and_then(|value| usize::try_from(value).ok()).filter(|value| (1..=65_535).contains(value)).ok_or(UNREADABLE);
    let (width, height, bits) = (number(b"W", b"Width")?, number(b"H", b"Height")?, number(b"BPC", b"BitsPerComponent")?);
    let mask = match get(b"IM", b"ImageMask") { None => false, Some(value) => value.as_bool().map_err(|_| UNREADABLE)? };
    let colours = match (mask, get(b"CS", b"ColorSpace").map(|value| value.as_name().map_err(|_| UNREADABLE)).transpose()?) {
        (true, None) if bits == 1 => 1,
        (false, Some(b"DeviceGray" | b"Gray")) => 1,
        (false, Some(b"DeviceRGB" | b"RGB")) => 3,
        (false, Some(b"DeviceCMYK" | b"CMYK")) => 4,
        _ => return Err(UNREADABLE.into()),
    };
    if !matches!(bits, 1 | 2 | 4 | 8 | 16) { return Err(UNREADABLE.into()); }
    let length = (width as u64 * colours * bits as u64).div_ceil(8) * height as u64;
    if length != image.content.len() as u64 { return Err(UNREADABLE.into()); }
    Ok(image.content.len())
}

/// The operator words of `data`, split at white space and delimiters only, so `0q` or `Qq` is one unknown word here
/// as it is in a viewer. An inline image counts as one `BI`; its data is skipped by its certain length.
fn scan<'a>(data: &'a [u8], operations: &[Operation]) -> Result<Vec<&'a [u8]>, String> {
    let refused = || UNREADABLE.to_owned();
    let mut words: Vec<&[u8]> = Vec::new();
    let mut at = 0;
    let mut nesting: Vec<u8> = Vec::new();
    let mut image = false;
    while at < data.len() {
        let byte = data[at];
        if is_space(byte) { at += 1; continue; }
        match byte {
            b'%' => while at < data.len() && !matches!(data[at], b'\r' | b'\n') { at += 1; },
            b'(' => {
                let mut depth = 0usize;
                loop {
                    match data.get(at).ok_or_else(refused)? { b'\\' => at += 1, b'(' => depth += 1, b')' => depth -= 1, _ => {} }
                    at += 1;
                    if depth == 0 { break; }
                }
            }
            b'<' if data.get(at + 1) == Some(&b'<') => { nesting.push(b'<'); at += 2; }
            b'<' => {
                at += 1;
                while *data.get(at).ok_or_else(refused)? != b'>' { if !data[at].is_ascii_hexdigit() && !is_space(data[at]) { return Err(refused()); } at += 1; }
                at += 1;
            }
            b'>' => { if data.get(at + 1) != Some(&b'>') || nesting.pop() != Some(b'<') { return Err(refused()); } at += 2; }
            b'[' => { nesting.push(b'['); at += 1; }
            b']' => { if nesting.pop() != Some(b'[') { return Err(refused()); } at += 1; }
            b'/' => { at += 1; while at < data.len() && is_regular(data[at]) { at += 1; } }
            b'{' | b'}' | b')' => return Err(refused()),
            _ => {
                let start = at;
                while at < data.len() && is_regular(data[at]) { at += 1; }
                let word = &data[start..at];
                if matches!(word, b"true" | b"false" | b"null") || is_number(word) { continue; }
                if !nesting.is_empty() { return Err(refused()); }
                match word {
                    b"BI" if !image => { image = true; words.push(word); }
                    b"ID" if image => {
                        let length = inline_image_length(operations.get(words.len() - 1).ok_or_else(refused)?)?;
                        // One white-space byte, the data, white space, then the word `EI`.
                        if !data.get(at).is_some_and(|byte| is_space(*byte)) { return Err(refused()); }
                        let begin = at + 1;
                        at = begin.checked_add(length).filter(|end| *end < data.len()).ok_or_else(refused)?;
                        let content = &operations[words.len() - 1].operands[0].as_stream().map_err(|_| refused())?.content;
                        if data[begin..at] != content[..] || !is_space(data[at]) { return Err(refused()); }
                        while at < data.len() && is_space(data[at]) { at += 1; }
                        if data.get(at..at + 2) != Some(b"EI") || data.get(at + 2).is_some_and(|byte| is_regular(*byte)) { return Err(refused()); }
                        at += 2; image = false;
                    }
                    b"BI" | b"ID" | b"EI" => return Err(refused()),
                    _ if image => return Err(refused()),
                    _ => words.push(word),
                }
            }
        }
        if nesting.len() > MAX_DEPTH { return Err(refused()); }
    }
    if !nesting.is_empty() || image { return Err(refused()); }
    Ok(words)
}

fn is_number(word: &[u8]) -> bool {
    let digits = word.strip_prefix(b"-").or_else(|| word.strip_prefix(b"+")).unwrap_or(word);
    digits.iter().any(u8::is_ascii_digit) && digits.iter().all(|byte| byte.is_ascii_digit() || *byte == b'.') && digits.iter().filter(|byte| **byte == b'.').count() <= 1
}

/// Refuses content that would leave something open for the marks that follow it, or close something it never opened.
fn check_state(operations: &[Operation]) -> Result<(), String> {
    let open = |what: &str| Err(format!("This page's content {what}, so marks cannot be added to it safely."));
    let (mut states, mut marked, mut compatibility) = (0usize, 0usize, 0usize);
    let (mut text, mut path, mut clip) = (false, false, false);
    for operation in operations {
        match operation.operator.as_str() {
            "q" => states += 1,
            "Q" => match states.checked_sub(1) { Some(left) => states = left, None => return open("restores a graphics state it never saved") },
            "BT" => { if text { return open("starts a text object inside another"); } text = true; }
            "ET" => { if !text { return open("ends a text object it never started"); } text = false; }
            "BMC" | "BDC" => marked += 1,
            "EMC" => match marked.checked_sub(1) { Some(left) => marked = left, None => return open("ends a marked section it never started") },
            "BX" => compatibility += 1,
            "EX" => match compatibility.checked_sub(1) { Some(left) => compatibility = left, None => return open("ends a compatibility section it never started") },
            "m" | "l" | "c" | "v" | "y" | "h" | "re" => path = true,
            "W" | "W*" => clip = true,
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => { path = false; clip = false; }
            _ => {}
        }
    }
    if states != 0 { return open("leaves a graphics state open"); }
    if text { return open("leaves a text object open"); }
    if marked != 0 { return open("leaves a marked section or layer open"); }
    if compatibility != 0 { return open("leaves a compatibility section open"); }
    if path { return open("leaves a path unfinished"); }
    if clip { return open("leaves a clip unfinished"); }
    Ok(())
}
