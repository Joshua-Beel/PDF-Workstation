//! When pages leave a file, the pictures, patterns and named properties only they used leave with them (SM7 R-3,
//! T-1). Many programs give all pages one list of each, so every kept page would otherwise carry the whole list along.
//!
//! An entry goes only from a resource list that a page, form, pattern, Type 3 font or form default holds, and only
//! when its name appears nowhere in any drawing instructions the file still holds. That keeps too much rather than
//! too little. Nothing at all is removed when any of those instructions holds something that might be read otherwise
//! than PDFium reads it, or when the file has a tag tree, whose pages are checked to stay as they were.

use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::{HashMap, HashSet};

/// The most drawing instructions that are read for this.
const MAX_BYTES: u64 = 256 * 1024 * 1024;

fn resolve<'a>(document: &'a Document, value: &'a Object) -> Option<&'a Object> {
    document.dereference(value).ok().map(|(_, value)| value)
}

fn entry<'a>(document: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    dictionary.get(key).ok().and_then(|value| resolve(document, value))
}

fn is_name(document: &Document, dictionary: &Dictionary, key: &[u8], name: &[u8]) -> bool {
    entry(document, dictionary, key).and_then(|value| value.as_name().ok()) == Some(name)
}

/// The bytes of a stream as drawn. Only plain and Flate streams: the library's own reader gives back part of a
/// damaged stream without saying so.
fn decoded(document: &Document, id: ObjectId, left: &mut u64) -> Option<Vec<u8>> {
    let stream = document.get_object(id).ok()?.as_stream().ok()?;
    if stream.dict.has(b"DecodeParms") || stream.dict.has(b"DP") || stream.dict.has(b"F") { return None; }
    let filter = match stream.dict.get(b"Filter") {
        Err(_) => None,
        Ok(value) => match resolve(document, value)? {
            Object::Null => None,
            Object::Name(name) => Some(name.as_slice()),
            Object::Array(names) if names.is_empty() => None,
            Object::Array(names) if names.len() == 1 => Some(resolve(document, &names[0])?.as_name().ok()?),
            _ => return None,
        },
    };
    let bytes = match filter {
        None => stream.content.clone(),
        Some(b"FlateDecode") => inflated(&stream.content, *left)?,
        Some(_) => return None,
    };
    *left = left.checked_sub(bytes.len() as u64)?;
    Some(bytes)
}

/// The whole of a Flate stream, or nothing: a stream cut short is not read in part.
fn inflated(input: &[u8], most: u64) -> Option<Vec<u8>> {
    let mut reader = flate2::Decompress::new(true);
    let mut bytes = Vec::new();
    loop {
        bytes.reserve(64 * 1024);
        let before = (reader.total_in(), bytes.len());
        let rest = input.get(usize::try_from(reader.total_in()).ok()?..)?;
        let status = reader.decompress_vec(rest, &mut bytes, flate2::FlushDecompress::None).ok()?;
        if bytes.len() as u64 > most { return None; }
        if status == flate2::Status::StreamEnd { return Some(bytes); }
        if before == (reader.total_in(), bytes.len()) { return None; }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Token { Name, Number, DictionaryEnd, Other }

fn space(byte: u8) -> bool { matches!(byte, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ') }

fn delimiter(byte: u8) -> bool { matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%') }

/// Gives every name in the drawing instructions to `found`, as written and with its `#xx` escapes read. Nothing when
/// they hold anything that PDFium might read otherwise: it also takes the bytes 80 and FF for spaces, draws by a name
/// written as text, and measures a picture written into the instructions by its own rules (SM7 F6).
fn names(bytes: &[u8], found: &mut dyn FnMut(&[u8])) -> Option<()> {
    let ended = |at: usize| bytes.get(at).is_none_or(|byte| space(*byte) || delimiter(*byte));
    let mut previous = Token::Other;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        if space(byte) { at += 1; continue; }
        previous = match byte {
            b'%' => { while bytes.get(at).is_some_and(|byte| !matches!(byte, b'\r' | b'\n')) { at += 1; } continue; }
            b'(' => {
                let mut depth = 0usize;
                loop {
                    match bytes.get(at)? { b'\\' => at += 1, b'(' => depth += 1, b')' => depth -= 1, _ => () }
                    at += 1;
                    if depth == 0 { break; }
                }
                Token::Other
            }
            b'<' if bytes.get(at + 1) == Some(&b'<') => { at += 2; Token::Other }
            b'<' => {
                at += 1;
                while *bytes.get(at)? != b'>' { if !(bytes[at].is_ascii_hexdigit() || space(bytes[at])) { return None; } at += 1; }
                at += 1;
                Token::Other
            }
            b'>' if bytes.get(at + 1) == Some(&b'>') => { at += 2; Token::DictionaryEnd }
            b'[' | b']' => { at += 1; Token::Other }
            b'/' => {
                let start = at + 1;
                at = start;
                while bytes.get(at).is_some_and(|&byte| matches!(byte, 33..=126 | 0x81..=0xFE) && !delimiter(byte)) { at += 1; }
                let raw = &bytes[start..at];
                if !ended(at) || raw.len() > 127 { return None; }
                let mut read = Vec::with_capacity(raw.len());
                let mut index = 0;
                while index < raw.len() {
                    if raw[index] != b'#' { read.push(raw[index]); index += 1; continue; }
                    let digits = raw.get(index + 1..index + 3).filter(|digits| digits.iter().all(u8::is_ascii_hexdigit))?;
                    let byte = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok().filter(|byte| *byte != 0)?;
                    read.push(byte);
                    index += 3;
                }
                found(raw);
                found(&read);
                Token::Name
            }
            33..=126 if !delimiter(byte) => {
                let start = at;
                while bytes.get(at).is_some_and(|&byte| matches!(byte, 33..=126) && !delimiter(byte)) { at += 1; }
                if !ended(at) { return None; }
                let word = &bytes[start..at];
                if word.iter().all(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.')) { Token::Number } else {
                    match word {
                        b"BI" => return None,
                        b"Do" if previous != Token::Name => return None,
                        b"scn" | b"SCN" if !matches!(previous, Token::Name | Token::Number) => return None,
                        b"BDC" | b"DP" if !matches!(previous, Token::Name | Token::DictionaryEnd) => return None,
                        _ => Token::Other,
                    }
                }
            }
            _ => return None,
        };
    }
    Some(())
}

/// The streams behind `value`, through arrays and dictionaries of states or glyphs.
fn streams_in(document: &Document, value: &Object, into: &mut Vec<ObjectId>, depth: usize) -> Option<()> {
    if depth > 4 { return None; }
    let Ok((id, value)) = document.dereference(value) else { return Some(()) };
    match value {
        Object::Stream(_) => into.push(id?),
        Object::Dictionary(entries) => for (_, value) in entries.iter() { streams_in(document, value, into, depth + 1)?; },
        Object::Array(items) => for value in items { streams_in(document, value, into, depth + 1)?; },
        _ => (),
    }
    Some(())
}

/// The resource lists that are cleaned. Fonts stay: the panel and the guide say so.
const LISTS: [&[u8]; 3] = [b"XObject", b"Pattern", b"Properties"];

/// Where one list of resources is stored: the object `object`, or inside it along `path`.
struct List { object: ObjectId, path: Vec<Vec<u8>>, kind: &'static [u8] }

fn at<'a>(document: &'a Document, list: &List) -> Option<&'a Dictionary> {
    let mut target = document.objects.get(&list.object)?;
    for key in &list.path {
        let dictionary = match target { Object::Stream(stream) => &stream.dict, Object::Dictionary(dictionary) => dictionary, _ => return None };
        target = dictionary.get(key).ok()?;
    }
    target.as_dict().ok()
}

fn at_mut<'a>(document: &'a mut Document, list: &List) -> Option<&'a mut Dictionary> {
    let mut target = document.objects.get_mut(&list.object)?;
    for key in &list.path {
        let dictionary = match target { Object::Stream(stream) => &mut stream.dict, Object::Dictionary(dictionary) => dictionary, _ => return None };
        target = dictionary.get_mut(key).ok()?;
    }
    target.as_dict_mut().ok()
}

/// Where the resources of `owner` are, when it is something that holds them: a page or a node above pages, a form, a
/// pattern, a Type 3 font, or the form defaults of the catalog (SM7 F5).
fn resources(document: &Document, owner: &Dictionary, object: ObjectId, path: &[Vec<u8>], lists: &mut Vec<List>) {
    let kind = |key: &[u8], name: &[u8]| is_name(document, owner, key, name);
    let holder = kind(b"Type", b"Page") || kind(b"Type", b"Pages") || kind(b"Subtype", b"Form") || owner.has(b"PatternType")
        || (kind(b"Type", b"Font") && kind(b"Subtype", b"Type3"));
    // The form defaults are marked by their place: `/AcroForm` of the catalog.
    let form = path.last().is_some_and(|key| key == b"AcroForm") && owner.has(b"Fields");
    let key: &[u8] = if holder { b"Resources" } else if form { b"DR" } else { return };
    let Ok(value) = owner.get(key) else { return };
    let (object, path) = match value {
        Object::Reference(_) => match document.dereference(value) { Ok((Some(id), _)) => (id, Vec::new()), _ => return },
        _ => { let mut path = path.to_vec(); path.push(key.to_vec()); (object, path) }
    };
    let Some(found) = at(document, &List { object, path: path.clone(), kind: b"Resources" }) else { return };
    for kind in LISTS {
        match found.get(kind) {
            Ok(value @ Object::Reference(_)) => {
                if let Ok((Some(list), Object::Dictionary(_))) = document.dereference(value) { lists.push(List { object: list, path: Vec::new(), kind }); }
            }
            Ok(Object::Dictionary(_)) => {
                let mut path = path.clone();
                path.push(kind.to_vec());
                lists.push(List { object, path, kind });
            }
            _ => (),
        }
    }
}

/// Only what such a list is for may leave it.
fn listable(document: &Document, kind: &[u8], value: &Object) -> bool {
    let Some(value) = resolve(document, value) else { return false };
    match (kind, value) {
        (b"XObject", value) => value.as_stream().is_ok(),
        (b"Pattern", Object::Stream(stream)) => stream.dict.has(b"PatternType"),
        (b"Pattern", Object::Dictionary(dictionary)) => dictionary.has(b"PatternType"),
        (b"Properties", value) => matches!(value, Object::Dictionary(_) | Object::Stream(_)),
        _ => false,
    }
}

/// Removes the entries that nothing kept uses and prunes what only they held. `document` must already be without the
/// removed pages, and pruned. Only objects numbered under `below` are looked at, so that in a joined file the names one
/// source uses keep nothing of the other's (SM7 T-2).
pub(crate) fn drop_undrawn(document: &mut Document, below: u32) {
    let Some(lists) = undrawn(document, below) else { return };
    let mut removed = false;
    for (list, keys) in lists {
        let Some(entries) = at_mut(document, &list) else { continue };
        for key in keys { removed |= entries.remove(&key).is_some(); }
    }
    if removed { crate::pdf_load::prune_unreachable(document); }
}

/// The entries to remove from each list, or nothing when the answer is not certain.
fn undrawn(document: &Document, below: u32) -> Option<Vec<(List, Vec<Vec<u8>>)>> {
    if document.catalog().ok()?.has(b"StructTreeRoot") { return None; }
    let mut content = Vec::new();
    let mut pages = Vec::new();
    let mut forms = Vec::new();
    let mut lists = Vec::new();
    for page in document.get_pages().into_values().filter(|page| page.0 < below) {
        if let Ok(value) = document.get_dictionary(page).ok()?.get(b"Contents") {
            let mut streams = Vec::new();
            streams_in(document, value, &mut streams, 0)?;
            pages.push(streams);
        }
    }
    for (id, object) in document.objects.iter().filter(|(id, _)| id.0 < below) {
        let mut remaining: Vec<(Vec<Vec<u8>>, &Object)> = vec![(Vec::new(), object)];
        while let Some((path, value)) = remaining.pop() {
            let dictionary = match value {
                Object::Dictionary(dictionary) => dictionary,
                Object::Stream(stream) => {
                    if is_name(document, &stream.dict, b"Subtype", b"Form") || stream.dict.has(b"PatternType") { forms.push(*id); }
                    &stream.dict
                }
                Object::Array(items) => {
                    // What is written inside an array has no path here; such a file is left as it is.
                    let draws: [&[u8]; 3] = [b"Resources", b"CharProcs", b"AP"];
                    if items.iter().any(|item| item.as_dict().is_ok_and(|item| draws.iter().any(|key| item.has(key)))) { return None; }
                    continue;
                }
                _ => continue,
            };
            resources(document, dictionary, *id, &path, &mut lists);
            // The drawing of a soft mask is reached by reference, whatever else lists it.
            if let Ok(value) = dictionary.get(b"G") { streams_in(document, value, &mut content, 0)?; }
            if let Ok(value) = dictionary.get(b"AP") { streams_in(document, value, &mut content, 0)?; }
            if let Ok(value) = dictionary.get(b"CharProcs") { streams_in(document, value, &mut content, 0)?; }
            for (key, value) in dictionary.iter() {
                if matches!(value, Object::Dictionary(_) | Object::Array(_)) {
                    let mut path = path.clone();
                    path.push(key.clone());
                    remaining.push((path, value));
                }
            }
        }
    }
    if let Ok(value @ Object::Reference(_)) = document.catalog().ok()?.get(b"AcroForm") {
        if let Ok((Some(id), Object::Dictionary(form))) = document.dereference(value) {
            if id.0 < below { resources(document, form, id, &[b"AcroForm".to_vec()], &mut lists); }
        }
    }
    // Many pages can hold one list; it is read once.
    let mut seen = HashSet::new();
    lists.retain(|list| seen.insert((list.object, list.path.clone())));
    // A listed drawing counts only once its name is used, so that what a dropped one drew can go with it.
    let mut listed = HashMap::<Vec<u8>, Vec<ObjectId>>::new();
    let mut held = HashSet::new();
    for list in lists.iter().filter(|list| list.kind != b"Properties") {
        for (key, value) in at(document, list)?.iter() {
            let Ok((id, Object::Stream(stream))) = document.dereference(value) else { continue };
            if is_name(document, &stream.dict, b"Subtype", b"Image") { continue; }
            let id = id?;
            listed.entry(key.clone()).or_default().push(id);
            held.insert(id);
        }
    }
    content.extend(forms.into_iter().filter(|id| !held.contains(id)));
    // Only the names that a list holds are kept, however many the drawings write.
    let mut wanted = HashSet::new();
    for list in &lists { wanted.extend(at(document, list)?.iter().map(|(key, _)| key.clone())); }
    let mut used = HashSet::new();
    let mut read = HashSet::new();
    let mut left = MAX_BYTES;
    let mut note = |drawing: &[u8], content: &mut Vec<ObjectId>| names(drawing, &mut |name| {
        if !wanted.contains(name) || used.contains(name) { return; }
        if let Some(streams) = listed.get(name) { content.extend(streams); }
        used.insert(name.to_vec());
    });
    // A page's streams are read as one, as they are drawn.
    for streams in pages {
        let mut drawing = Vec::new();
        for id in streams {
            drawing.extend(decoded(document, id, &mut left)?);
            drawing.push(b'\n');
        }
        note(&drawing, &mut content)?;
    }
    while let Some(id) = content.pop() {
        if !read.insert(id) { continue; }
        let drawing = decoded(document, id, &mut left)?;
        note(&drawing, &mut content)?;
    }
    drop(note);
    Some(lists.into_iter().filter_map(|list| {
        let unused = at(document, &list)?.iter().filter(|(key, value)| !used.contains(*key) && listable(document, list.kind, value))
            .map(|(key, _)| key.clone()).collect::<Vec<_>>();
        (!unused.is_empty()).then_some((list, unused))
    }).collect())
}

#[cfg(test)]
#[path = "unused_pictures_tests.rs"]
mod tests;
