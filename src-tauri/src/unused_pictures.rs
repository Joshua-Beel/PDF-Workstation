//! When pages leave a file, the pictures, patterns and named properties only they used leave with them (SM7 R-3,
//! T-1). Many programs give all pages one list of each, so every kept page would otherwise carry the whole list along.
//!
//! An entry goes only when its name appears nowhere in any drawing instructions the file still holds. That keeps
//! too much rather than too little. Nothing at all is removed when any of those instructions cannot be read whole,
//! or when the file has a tag tree, whose pages are checked to stay as they were.

use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::{HashMap, HashSet};
use std::io::Read;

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
        Some(b"FlateDecode") => {
            let mut bytes = Vec::new();
            flate2::read::ZlibDecoder::new(stream.content.as_slice()).take(*left + 1).read_to_end(&mut bytes).ok()?;
            bytes
        }
        Some(_) => return None,
    };
    *left = left.checked_sub(bytes.len() as u64)?;
    Some(bytes)
}

/// Every name written in `bytes`, as written and with its `#xx` escapes read.
fn names(bytes: &[u8], into: &mut HashSet<Vec<u8>>) {
    let ends = |byte: &u8| matches!(byte, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%');
    for (start, _) in bytes.iter().enumerate().filter(|(_, byte)| **byte == b'/') {
        let rest = &bytes[start + 1..];
        let raw = &rest[..rest.iter().position(ends).unwrap_or(rest.len())];
        let mut read = Vec::with_capacity(raw.len());
        let mut at = 0;
        while at < raw.len() {
            let escaped = (raw[at] == b'#').then(|| raw.get(at + 1..at + 3)).flatten()
                .and_then(|digits| std::str::from_utf8(digits).ok()).and_then(|digits| u8::from_str_radix(digits, 16).ok());
            match escaped { Some(byte) => { read.push(byte); at += 3; } None => { read.push(raw[at]); at += 1; } }
        }
        into.insert(raw.to_vec());
        into.insert(read);
    }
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
    let mut forms = Vec::new();
    let mut lists = Vec::new();
    for page in document.get_pages().into_values().filter(|page| page.0 < below) {
        if let Ok(value) = document.get_dictionary(page).ok()?.get(b"Contents") { streams_in(document, value, &mut content, 0)?; }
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
                    // A list inside an array has no path here; such a file is left as it is.
                    if items.iter().any(|item| item.as_dict().is_ok_and(|item| item.has(b"Resources") || LISTS.iter().any(|kind| item.has(kind)))) { return None; }
                    continue;
                }
                _ => continue,
            };
            // A list that is an object of its own, or written inside its resources.
            for kind in LISTS {
                match dictionary.get(kind) {
                    Ok(value @ Object::Reference(_)) => {
                        let (list, value) = document.dereference(value).ok()?;
                        if value.as_dict().is_ok() { lists.push(List { object: list?, path: Vec::new(), kind }); }
                    }
                    Ok(Object::Dictionary(_)) => {
                        let mut path = path.clone();
                        path.push(kind.to_vec());
                        lists.push(List { object: *id, path, kind });
                    }
                    _ => (),
                }
            }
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
    let mut used = HashSet::new();
    let mut read = HashSet::new();
    let mut left = MAX_BYTES;
    while let Some(id) = content.pop() {
        if !read.insert(id) { continue; }
        let mut found = HashSet::new();
        names(&decoded(document, id, &mut left)?, &mut found);
        for name in found {
            if let Some(streams) = listed.get(&name) { content.extend(streams); }
            used.insert(name);
        }
    }
    Some(lists.into_iter().filter_map(|list| {
        let unused = at(document, &list)?.iter().map(|(key, _)| key.clone()).filter(|key| !used.contains(key)).collect::<Vec<_>>();
        (!unused.is_empty()).then_some((list, unused))
    }).collect())
}

#[cfg(test)]
#[path = "unused_pictures_tests.rs"]
mod tests;
