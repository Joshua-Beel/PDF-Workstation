//! How a document opens and is marked: viewer settings, the opening page, language, print colour profile and
//! extensions. The first (or target) file's are kept; a second file's are left out and told when they differ.

use super::{annots, Found};
use lopdf::{Dictionary, Document, Object, ObjectId};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

/// The catalog keys taken from the first file, besides `/OpenAction`, which names a page.
pub(super) const PLAIN_KEYS: &[&[u8]] = &[b"ViewerPreferences", b"PageLayout", b"PageMode", b"Lang", b"OutputIntents", b"Extensions"];
const LAYOUTS: &[&[u8]] = &[b"SinglePage", b"OneColumn", b"TwoColumnLeft", b"TwoColumnRight", b"TwoPageLeft", b"TwoPageRight"];
const MODES: &[&[u8]] = &[b"UseNone", b"UseOutlines", b"UseThumbs", b"FullScreen", b"UseOC", b"UseAttachments"];
const SWITCHES: &[&[u8]] = &[b"HideToolbar", b"HideMenubar", b"HideWindowUI", b"FitWindow", b"CenterWindow", b"DisplayDocTitle", b"PickTrayByPDFSize"];
const CHOICES: &[&[u8]] = &[b"NonFullScreenPageMode", b"Direction", b"ViewArea", b"ViewClip", b"PrintArea", b"PrintClip", b"PrintScaling", b"Duplex"];
const MAX_INTENTS: usize = 16;
const MAX_DEPTH: usize = 32;

fn resolve<'a>(document: &'a Document, value: &'a Object) -> Option<&'a Object> {
    document.dereference(value).ok().map(|(_, value)| value)
}

/// The viewer settings that are on the list, written directly. `PrintPageRange` is not: its page numbers would
/// name other pages in the new file.
fn preferences(document: &Document, value: &Object) -> (Dictionary, bool) {
    let mut kept = Dictionary::new();
    let Some(Object::Dictionary(entries)) = resolve(document, value) else { return (kept, true) };
    let mut lost = false;
    for (key, value) in entries.iter() {
        let value = resolve(document, value);
        match value {
            Some(Object::Boolean(_)) if SWITCHES.contains(&key.as_slice()) => (),
            Some(Object::Name(_)) if CHOICES.contains(&key.as_slice()) => (),
            Some(Object::Integer(_)) if key.as_slice() == b"NumCopies" => (),
            Some(Object::Null) => continue,
            _ => { lost = true; continue }
        }
        if let Some(value) = value { kept.set(key.clone(), value.clone()); }
    }
    (kept, lost)
}

/// The page shown on opening, as a plain destination. Only going to a page of this file is carried over: anything
/// else that would run by itself on opening is dropped and told.
fn opening(document: &Document, value: &Object, pages: &HashSet<ObjectId>) -> annots::Verdict {
    match resolve(document, value) {
        Some(Object::Array(_)) => annots::destination(document, value, pages),
        Some(Object::Dictionary(action)) if !action.has(b"Next") && action.get(b"S").ok().and_then(|kind| resolve(document, kind)).and_then(|kind| kind.as_name().ok()) == Some(b"GoTo".as_slice()) =>
            action.get(b"D").map_or(annots::Verdict::Dead, |to| annots::destination(document, to, pages)),
        Some(Object::Dictionary(_)) => annots::Verdict::Forbidden,
        _ => annots::Verdict::Dead,
    }
}

/// Rewrites the settings of one file to what may be kept and records in `found` what could not.
pub(super) fn sort(document: &mut Document, pages: &[ObjectId], numbers: &[Option<usize>], found: &mut Found) -> Result<(), String> {
    let staying: HashSet<ObjectId> = pages.iter().enumerate().filter(|(index, _)| numbers.get(*index).copied().flatten().is_some()).map(|(_, page)| *page).collect();
    let root = document.trailer.get(b"Root").and_then(Object::as_reference).map_err(|error| error.to_string())?;
    let catalog = document.get_dictionary(root).map_err(|error| error.to_string())?;
    let mut changes = Vec::<(&[u8], Option<Object>)>::new();
    for key in PLAIN_KEYS.iter().copied() {
        let Ok(value) = catalog.get(key) else { continue };
        let resolved = resolve(document, value);
        if matches!(resolved, Some(Object::Null)) { changes.push((key, None)); continue; }
        let named = |list: &[&[u8]]| resolved.and_then(|value| value.as_name().ok()).filter(|name| list.contains(name)).map(|name| Object::Name(name.to_vec()));
        let kept = match key {
            b"PageLayout" => named(LAYOUTS),
            b"PageMode" => named(MODES),
            b"Lang" => resolved.filter(|value| matches!(value, Object::String(..))).cloned(),
            b"ViewerPreferences" => {
                let (kept, lost) = preferences(document, value);
                found.lost_setting |= lost;
                changes.push((key, (!kept.is_empty()).then(|| kept.into())));
                continue;
            }
            b"OutputIntents" => resolved.filter(|value| value.as_array().is_ok_and(|entries| entries.len() <= MAX_INTENTS && entries.iter().all(|entry| resolve(document, entry).is_some_and(|entry| entry.as_dict().is_ok())))).map(|_| value.clone()),
            _ => resolved.filter(|value| value.as_dict().is_ok()).map(|_| value.clone()),
        };
        found.lost_setting |= kept.is_none();
        changes.push((key, kept));
    }
    if let Ok(value) = catalog.get(b"OpenAction") {
        let kept = if matches!(resolve(document, value), Some(Object::Null)) { None } else {
            match opening(document, value, &staying) {
                annots::Verdict::Keep(to) => Some(to),
                annots::Verdict::Dead => { found.lost_opening = true; None }
                annots::Verdict::Forbidden => { found.actions += 1; None }
            }
        };
        changes.push((b"OpenAction", kept));
    }
    let catalog = document.get_dictionary_mut(root).map_err(|error| error.to_string())?;
    for (key, value) in changes {
        match value { Some(value) => catalog.set(key, value), None => { catalog.remove(key); } }
    }
    Ok(())
}

/// A value with everything it refers to, as one fingerprint, so that two files' settings can be compared.
fn print<'a>(document: &'a Document, value: &'a Object, depth: usize, seen: &mut HashMap<ObjectId, usize>, into: &mut Sha256) {
    if depth > MAX_DEPTH { into.update(b"deep"); return; }
    match value {
        Object::Reference(id) => {
            let next = seen.len();
            if let Some(first) = seen.get(id) { into.update(format!("@{first}")); return; }
            seen.insert(*id, next);
            match document.get_object(*id) { Ok(value) => print(document, value, depth + 1, seen, into), Err(_) => into.update(b"null") }
        }
        Object::Array(items) => { into.update(b"["); for item in items { print(document, item, depth + 1, seen, into); } into.update(b"]"); }
        Object::Dictionary(entries) => print_entries(document, entries, depth, seen, into),
        Object::Stream(stream) => { print_entries(document, &stream.dict, depth, seen, into); into.update(stream.content.len().to_le_bytes()); into.update(&stream.content); }
        Object::String(bytes, _) => { into.update(b"("); into.update(bytes.len().to_le_bytes()); into.update(bytes); }
        other => into.update(format!("{other:?};")),
    }
}

fn print_entries<'a>(document: &'a Document, entries: &'a Dictionary, depth: usize, seen: &mut HashMap<ObjectId, usize>, into: &mut Sha256) {
    let mut entries = entries.iter().filter(|(key, _)| key.as_slice() != b"Length").collect::<Vec<_>>();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    into.update(b"<");
    for (key, value) in entries { into.update(key.len().to_le_bytes()); into.update(key); print(document, value, depth + 1, seen, into); }
    into.update(b">");
}

/// What `differences` compares, so that neither file has to be held while the other is read.
pub(super) struct Settings { language: Option<Vec<u8>>, colour: Option<Vec<u8>>, extensions: Option<Vec<u8>>, viewing: [Option<Vec<u8>>; 4], pdf_a: bool, bookmarks: (usize, usize) }

pub(super) fn read(document: &Document) -> Result<Settings, String> {
    let catalog = document.catalog().map_err(|error| error.to_string())?;
    let pages = document.get_pages().into_values().collect::<Vec<_>>();
    let of = |key: &[u8]| catalog.get(key).ok().map(|value| {
        let mut digest = Sha256::new();
        print(document, value, 0, &mut HashMap::new(), &mut digest);
        digest.finalize().to_vec()
    });
    // The opening page by its place in its own file.
    let opening = catalog.get(b"OpenAction").ok().and_then(|value| value.as_array().ok()).map(|items| {
        let page = items.first().and_then(|page| page.as_reference().ok()).and_then(|page| pages.iter().position(|one| *one == page));
        format!("{page:?}{:?}", items.get(1..)).into_bytes()
    });
    // PDF/A forbids a filtered metadata stream, so its claim can be read as it lies.
    let pdf_a = catalog.get(b"Metadata").ok().and_then(|value| resolve(document, value)).and_then(|value| value.as_stream().ok())
        .is_some_and(|stream| !stream.dict.has(b"Filter") && stream.content.windows(7).any(|window| window == b"pdfaid:"));
    Ok(Settings { language: of(b"Lang"), colour: of(b"OutputIntents"), extensions: of(b"Extensions"), viewing: [of(b"ViewerPreferences"), of(b"PageLayout"), of(b"PageMode"), opening], pdf_a, bookmarks: super::bookmarks::size(document)? })
}

/// What the second file loses by the first file's settings being used, and what the first file's claim of PDF/A
/// is worth after joining.
pub(super) fn differences(first: &Settings, second: &Settings, first_found: &mut Found, second_found: &mut Found) {
    let lost = |one: &Option<Vec<u8>>, other: &Option<Vec<u8>>| other.is_some() && one != other;
    first_found.pdf_a = first.pdf_a;
    second_found.many_bookmarks = super::bookmarks::too_many(first.bookmarks, second.bookmarks);
    second_found.other_language = lost(&first.language, &second.language);
    second_found.other_colour = lost(&first.colour, &second.colour);
    second_found.other_extensions = lost(&first.extensions, &second.extensions);
    second_found.other_viewing = first.viewing.iter().zip(&second.viewing).any(|(one, other)| lost(one, other));
}

#[cfg(test)]
#[path = "combine_settings_tests.rs"]
mod tests;
