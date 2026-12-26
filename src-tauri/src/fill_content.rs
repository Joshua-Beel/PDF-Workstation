//! Strict reading of a page's own content, to decide whether marks can safely be drawn after it (SM7 A-7, A-8).
//!
//! The page's streams are decoded under one explicit limit, never with a fallback to raw bytes, and joined with
//! white space, because an operator and its operands may sit in different streams. Two independent readers must then
//! agree on the list of operators: `Content::decode_strict` and the small scanner below, which splits words the way
//! viewers do. The scanner goes first and hands the content over in parts with a limited number of values, because
//! the parser needs over a hundred bytes of memory for a value that takes two in the content. A page that is damaged, that either reader cannot finish, or that leaves a graphics state, text
//! object, marked-content section, path or clip open is refused. Nothing here changes the document.

use lopdf::{content::{Content, Operation}, Dictionary, Document, Object, ObjectId, Stream};
use std::collections::HashSet;

/// The most decoded content one page may have, over all its streams.
pub(crate) const MAX_PAGE_CONTENT: usize = 16 * 1024 * 1024;
/// The most content streams one page may name.
pub(crate) const MAX_CONTENT_PARTS: usize = 4_096;
/// The most values (numbers, names, strings, arrays, dictionaries and comments) one operator may follow.
const MAX_VALUES: usize = 65_536;
/// Content is parsed in parts that end at the first operator after this many values and operators.
const PART: usize = 65_536;
/// Longer words are not operators, and the parser could read many values in one.
const MAX_WORD: usize = 16;
const MAX_IMAGE_HEADER: usize = 4_096;
/// Bytes that may be read and decoded for one page, and for all pages of one write. A page's decoded content has a
/// limit of its own, but a stream may be named again and again, and may decode to nothing.
const MAX_PAGE_WORK: usize = 64 * 1024 * 1024;
pub(crate) const MAX_WORK: usize = 256 * 1024 * 1024;
/// How the writer's own names begin.
pub(crate) const MARKS: &str = "PdfWorkstationMarks";
const MAX_DEPTH: usize = 512;
/// The most names like the writer's own that one page's content may draw (SM7 N6).
pub(crate) const MAX_DRAWN_MARKS: usize = 1_000;

const UNREADABLE: &str = "This page's content could not be read with certainty, so marks cannot be added to it.";
const TOO_LARGE: &str = "This page's content is too large for adding marks.";
const TOO_LARGE_TOGETHER: &str = "The pages with marks have too much content together for adding another mark.";
const TOO_MANY_NAMES: &str = "This page's content draws too many objects named like this app's own marks, so marks cannot be added to it.";
const FILTER: &str = "This page's content uses a compression method that marks cannot be added to yet.";

/// What the writer needs to know about a page's existing content.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct PageContent {
    /// References to the existing content streams, in order.
    pub parts: Vec<ObjectId>,
    /// The numbers of the writer's own names that the content draws with `Do`, whether the page defines them or not.
    pub drawn_marks: HashSet<u32>,
}

/// What stays known about a page that passed the strict read, for as long as the source is the same bytes: what the
/// read cost, and `PageContent::drawn_marks`. No content is kept.
pub(crate) struct KnownPage { pub cost: usize, pub drawn_marks: HashSet<u32> }

#[cfg(test)]
thread_local! { static PAGES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
/// The strict reads this thread has done.
#[cfg(test)]
pub(crate) fn pages_read() -> usize { PAGES_READ.with(std::cell::Cell::get) }

/// Bytes read and decoded so far, for the current page and in total.
pub(crate) struct Work { page: usize, total: usize, limit: usize }

impl Work {
    pub(crate) fn new() -> Self { Self::limited(MAX_WORK) }
    pub(crate) fn limited(limit: usize) -> Self { Self { page: 0, total: 0, limit } }
    /// What the page read last cost.
    pub(crate) fn page_cost(&self) -> usize { self.page }
    #[cfg(test)]
    pub(crate) fn total(&self) -> usize { self.total }
    fn spend(&mut self, bytes: usize) -> Result<(), String> {
        self.page = self.page.saturating_add(bytes); self.total = self.total.saturating_add(bytes);
        if self.page > MAX_PAGE_WORK { return Err(TOO_LARGE.into()); }
        if self.total > self.limit { return Err(TOO_LARGE_TOGETHER.into()); }
        Ok(())
    }
}

/// Reads the content of `page` and refuses it unless marks drawn afterwards would be unaffected by it.
pub(crate) fn read_page(document: &Document, page: &Dictionary, work: &mut Work) -> Result<PageContent, String> {
    #[cfg(test)]
    PAGES_READ.with(|count| count.set(count.get() + 1));
    work.page = 0;
    let parts = content_parts(document, page)?;
    let mut joined = Vec::new();
    let mut joins = Vec::new();
    for id in &parts {
        let Some(Object::Stream(stream)) = document.objects.get(id) else { return Err(UNREADABLE.into()) };
        joined.extend(decode_stream(stream, MAX_PAGE_CONTENT - joined.len(), work)?);
        if joined.len() >= MAX_PAGE_CONTENT { return Err(TOO_LARGE.into()); }
        joins.push(joined.len());
        joined.push(b'\n');
    }
    let mut drawn_marks = check_content(&joined)?;
    // Some viewers join the parts with a space, which would carry a comment at the end of one part into the next.
    // Such a page must be safe read either way. The last part does not matter: the writer's own begins on a new line.
    joins.pop();
    if joins.iter().any(|end| joined[..*end].iter().rev().take_while(|byte| !matches!(byte, b'\r' | b'\n')).any(|byte| *byte == b'%')) {
        for end in joins { joined[end] = b' '; }
        drawn_marks.extend(check_content(&joined)?);
        if drawn_marks.len() > MAX_DRAWN_MARKS { return Err(TOO_MANY_NAMES.into()); }
    }
    Ok(PageContent { parts, drawn_marks })
}

/// `read_page` for a page that passed it before, from the same source: only the list of its streams is read. Its cost
/// counts toward the limit for all pages as if it had been read.
pub(crate) fn recall_page(document: &Document, page: &Dictionary, known: &KnownPage, work: &mut Work) -> Result<PageContent, String> {
    work.page = 0;
    work.spend(known.cost)?;
    Ok(PageContent { parts: content_parts(document, page)?, drawn_marks: known.drawn_marks.clone() })
}

/// The number in a name the writer could have made: its prefix and a number written the plain way.
fn mark_number(name: &[u8]) -> Option<u32> {
    let digits = std::str::from_utf8(name.strip_prefix(MARKS.as_bytes())?).ok()?;
    digits.parse::<u32>().ok().filter(|number| number.to_string() == digits)
}

/// The page's content streams: none, one reference, or an array of references (the array may be its own object).
pub(crate) fn content_parts(document: &Document, page: &Dictionary) -> Result<Vec<ObjectId>, String> {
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
pub(crate) fn decode_stream(stream: &Stream, limit: usize, work: &mut Work) -> Result<Vec<u8>, String> {
    if stream.dict.has(b"F") || stream.dict.has(b"FFilter") { return Err(UNREADABLE.into()); }
    let filters: Vec<&[u8]> = match stream.dict.get(b"Filter") {
        Err(_) | Ok(Object::Null) => Vec::new(),
        Ok(Object::Name(name)) => vec![name],
        Ok(Object::Array(names)) => names.iter().map(|name| name.as_name().map_err(|_| FILTER.to_owned())).collect::<Result<_, _>>()?,
        Ok(_) => return Err(FILTER.into()),
    };
    if filters.len() > 4 { return Err(FILTER.into()); }
    if !filters.is_empty() && !plain_parameters(stream.dict.get(b"DecodeParms").ok()) { return Err(FILTER.into()); }
    // Even an empty stream costs something.
    work.spend(stream.content.len() + 64)?;
    let mut data = std::borrow::Cow::Borrowed(stream.content.as_slice());
    for filter in filters {
        data = std::borrow::Cow::Owned(match filter {
            b"FlateDecode" => inflate(&data, limit)?,
            b"ASCII85Decode" => ascii85(&data, limit)?,
            _ => return Err(FILTER.into()),
        });
        work.spend(data.len())?;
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

pub(crate) fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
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

/// Both readers and the state check over a page's joined content. Returns `PageContent::drawn_marks`.
pub(crate) fn check_content(data: &[u8]) -> Result<HashSet<u32>, String> {
    let (mut state, mut marks) = (State::default(), HashSet::new());
    let mut start = 0;
    loop {
        let (words, end) = scan(data, start)?;
        let operations = Content::decode_strict(&data[start..end]).map_err(|_| UNREADABLE)?.operations;
        if words.len() != operations.len() { return Err(UNREADABLE.into()); }
        for (word, operation) in words.iter().zip(&operations) {
            let agree = match (word, operation.operands.as_slice()) {
                (Word::Operator(word), _) => *word == operation.operator.as_bytes(),
                (Word::Image(content), [Object::Stream(image)]) => operation.operator == "BI" && image.content == *content,
                (Word::Image(_), _) => false,
            };
            if !agree { return Err(UNREADABLE.into()); }
            state.step(&operation.operator);
            if operation.operator == "Do" { if let Some(Object::Name(name)) = operation.operands.last() { marks.extend(mark_number(name)); } }
            if marks.len() > MAX_DRAWN_MARKS { return Err(TOO_MANY_NAMES.into()); }
        }
        if end == data.len() { break; }
        start = end;
    }
    state.finish()?;
    Ok(marks)
}

/// The byte length of an inline image's data, when both its form and its size are certain. Only unfiltered images
/// with a device colour space are: any other needs its data decoded to know where it ends.
fn inline_image_length(header: &[u8]) -> Result<usize, String> {
    if header.len() > MAX_IMAGE_HEADER { return Err(UNREADABLE.into()); }
    let header = Content::decode_strict(&[b"<<", header, b"\n>> BI"].concat()).map_err(|_| UNREADABLE)?.operations;
    let [Operation { operands, .. }] = header.as_slice() else { return Err(UNREADABLE.into()) };
    let [Object::Dictionary(image)] = operands.as_slice() else { return Err(UNREADABLE.into()) };
    let known: [(&[u8], &[u8]); 9] = [(b"W", b"Width"), (b"H", b"Height"), (b"BPC", b"BitsPerComponent"), (b"CS", b"ColorSpace"), (b"IM", b"ImageMask"), (b"D", b"Decode"), (b"I", b"Interpolate"), (b"Intent", b"Intent"), (b"L", b"Length")];
    let count = |wanted: &[u8]| image.iter().filter(|(key, _)| key.as_slice() == wanted).count();
    // Every key must be known, and all but the length, which is not used, given in one form only.
    if image.iter().any(|(key, _)| !known.iter().any(|(short, long)| key == short || key == long)) || known[..8].iter().any(|(short, long)| short != long && count(short) + count(long) > 1) { return Err(UNREADABLE.into()); }
    let get = |short: &[u8], long: &[u8]| image.get(short).or_else(|_| image.get(long)).ok();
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
    usize::try_from((width as u64 * colours * bits as u64).div_ceil(8) * height as u64).map_err(|_| UNREADABLE.into())
}

/// An operator, or an inline image's data. An image counts as the one operator `BI`.
enum Word<'a> { Operator(&'a [u8]), Image(&'a [u8]) }

/// The operators of the part of `data` that begins at `start`, and where the part ends. Words are split at white space
/// and delimiters only, so `0q` or `Qq` is one unknown word here as it is in a viewer. An inline image's data is
/// skipped by its certain length.
fn scan(data: &[u8], start: usize) -> Result<(Vec<Word<'_>>, usize), String> {
    let refused = || UNREADABLE.to_owned();
    let mut words = Vec::new();
    let mut at = start;
    let mut nesting: Vec<u8> = Vec::new();
    // Where the header of the inline image being read begins.
    let mut image: Option<usize> = None;
    // Values since the last operator, and values and operators in this part.
    let (mut values, mut size) = (0usize, 0usize);
    while at < data.len() {
        let byte = data[at];
        if is_space(byte) { at += 1; continue; }
        size += 1;
        if !matches!(byte, b'>' | b']') { values += 1; }
        if values > MAX_VALUES { return Err(TOO_LARGE.into()); }
        let count = words.len();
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
                let begin = at;
                while at < data.len() && is_regular(data[at]) { at += 1; }
                let word = &data[begin..at];
                if matches!(word, b"true" | b"false" | b"null") || is_number(word) { continue; }
                if !nesting.is_empty() || word.len() > MAX_WORD { return Err(refused()); }
                match (word, image) {
                    (b"BI", None) => image = Some(at),
                    (b"ID", Some(header)) => {
                        let length = inline_image_length(&data[header..begin])?;
                        // One white-space byte, the data, white space, then the word `EI`.
                        if !data.get(at).is_some_and(|byte| is_space(*byte)) { return Err(refused()); }
                        let begin = at + 1;
                        at = begin.checked_add(length).filter(|end| *end < data.len()).ok_or_else(refused)?;
                        let content = &data[begin..at];
                        if !is_space(data[at]) { return Err(refused()); }
                        while at < data.len() && is_space(data[at]) { at += 1; }
                        if data.get(at..at + 2) != Some(b"EI") || data.get(at + 2).is_some_and(|byte| is_regular(*byte)) { return Err(refused()); }
                        at += 2; image = None; words.push(Word::Image(content));
                    }
                    (b"BI" | b"ID" | b"EI", _) | (_, Some(_)) => return Err(refused()),
                    _ => words.push(Word::Operator(word)),
                }
            }
        }
        if words.len() > count { values = 0; if size >= PART { return Ok((words, at)); } }
        if nesting.len() > MAX_DEPTH { return Err(refused()); }
    }
    if !nesting.is_empty() || image.is_some() { return Err(refused()); }
    Ok((words, at))
}

fn is_number(word: &[u8]) -> bool {
    let digits = word.strip_prefix(b"-").or_else(|| word.strip_prefix(b"+")).unwrap_or(word);
    digits.iter().any(u8::is_ascii_digit) && digits.iter().all(|byte| byte.is_ascii_digit() || *byte == b'.') && digits.iter().filter(|byte| **byte == b'.').count() <= 1
}

/// What the content has open so far. Content that would leave something open for the marks that follow it, or that
/// closes something it never opened, is refused.
#[derive(Default)]
struct State { states: usize, marked: usize, compatibility: usize, text: bool, path: bool, clip: bool, problem: Option<&'static str> }

impl State {
    fn step(&mut self, operator: &str) {
        let close = |count: &mut usize| match count.checked_sub(1) { Some(left) => { *count = left; true } None => false };
        let problem = match operator {
            "q" => { self.states += 1; None }
            "Q" => (!close(&mut self.states)).then_some("restores a graphics state it never saved"),
            "BT" => std::mem::replace(&mut self.text, true).then_some("starts a text object inside another"),
            "ET" => (!std::mem::replace(&mut self.text, false)).then_some("ends a text object it never started"),
            "BMC" | "BDC" => { self.marked += 1; None }
            "EMC" => (!close(&mut self.marked)).then_some("ends a marked section it never started"),
            "BX" => { self.compatibility += 1; None }
            "EX" => (!close(&mut self.compatibility)).then_some("ends a compatibility section it never started"),
            "m" | "l" | "c" | "v" | "y" | "h" | "re" => { self.path = true; None }
            "W" | "W*" => { self.clip = true; None }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => { self.path = false; self.clip = false; None }
            _ => None,
        };
        self.problem = self.problem.or(problem);
    }

    fn finish(self) -> Result<(), String> {
        let open = [(self.states != 0, "leaves a graphics state open"), (self.text, "leaves a text object open"), (self.marked != 0, "leaves a marked section or layer open"), (self.compatibility != 0, "leaves a compatibility section open"), (self.path, "leaves a path unfinished"), (self.clip, "leaves a clip unfinished")];
        match self.problem.or(open.into_iter().find(|(open, _)| *open).map(|(_, what)| what)) {
            Some(what) => Err(format!("This page's content {what}, so marks cannot be added to it safely.")),
            None => Ok(()),
        }
    }
}
