//! Comments, links and actions on their way into a new file (SM7 C-19 to C-26). Everything here works on one
//! source at a time, before the two are joined.

use super::{refusals, Found};
use crate::copying::Copying;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// Comment types that are carried over. Any other type is dropped and told, except those in `WAITING`.
const KEPT: &[&[u8]] = &[b"Text", b"FreeText", b"Line", b"Square", b"Circle", b"Polygon", b"PolyLine", b"Highlight", b"Underline", b"Squiggly", b"StrikeOut", b"Stamp", b"Caret", b"Ink", b"Popup", b"Link", b"Redact", b"Watermark", b"PrinterMark"];
/// Attached files and form fields have no rule yet, so a file with one is refused.
const WAITING: &[&[u8]] = &[b"FileAttachment", b"Widget"];
const PAGE_MOVES: &[&[u8]] = &[b"NextPage", b"PrevPage", b"FirstPage", b"LastPage"];
const WEB_SCHEMES: &[&str] = &["http:", "https:", "mailto:"];
/// The entries a kept comment may carry: those the PDF standard gives the kept types. Any other goes, and is told,
/// so that nothing can ride along on a comment under a name of its own. `/AF` refuses before this.
const COMMENT_KEYS: &[&[u8]] = &[
    b"Type", b"Subtype", b"Rect", b"Contents", b"P", b"NM", b"M", b"F", b"AP", b"AS", b"Border", b"C", b"OC", b"ca", b"CA", b"BM", b"Lang", b"Rotate",
    b"T", b"Popup", b"RC", b"CreationDate", b"IRT", b"Subj", b"RT", b"IT",
    b"Open", b"Name", b"State", b"StateModel", b"A", b"Dest", b"H", b"PA", b"QuadPoints", b"BS", b"DA", b"Q", b"DS", b"CL", b"BE", b"RD", b"LE",
    b"L", b"IC", b"LL", b"LLE", b"LLO", b"Cap", b"CP", b"CO", b"Measure", b"Vertices", b"Sy", b"InkList", b"Parent", b"RO", b"OverlayText", b"Repeat", b"FixedPrint", b"MN",
];
/// Actions by their `/S`, to know one wherever it turns up.
const ACTIONS: &[&[u8]] = &[b"GoTo", b"GoToR", b"GoToE", b"Launch", b"Thread", b"URI", b"Sound", b"Movie", b"Hide", b"Named", b"SubmitForm", b"ResetForm", b"ImportData", b"JavaScript", b"SetOCGState", b"Rendition", b"Trans", b"GoTo3DView", b"RichMediaExecute"];
const MAX_COMMENTS: usize = 100_000;
/// The most actions one `/Next` chain may hold.
const MAX_STEPS: usize = 32;

fn resolve<'a>(document: &'a Document, value: &'a Object) -> Option<&'a Object> {
    document.dereference(value).ok().map(|(_, value)| value)
}

fn name<'a>(document: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    resolve(document, dictionary.get(key).ok()?)?.as_name().ok()
}

/// What an action or destination may still do in the new file.
pub(super) enum Verdict {
    Keep(Object),
    /// It leads to a page that will not be in the new file, or nowhere.
    Dead,
    Forbidden,
}

/// A destination in the same file: a page that goes into the new file, then only numbers, names and nulls. Here and
/// in `action`, what is written out counts in `copying`; the caller asks it whether the limit was passed.
pub(super) fn destination(document: &Document, value: &Object, pages: &HashSet<ObjectId>, copying: &mut Copying) -> Verdict {
    let Some(Object::Array(items)) = resolve(document, value) else { return Verdict::Dead };
    match items.first() {
        Some(Object::Reference(page)) if pages.contains(page) => (),
        _ => return Verdict::Dead,
    }
    let mut kept = vec![items[0].clone()];
    for item in &items[1..] {
        match resolve(document, item) {
            Some(value @ (Object::Integer(_) | Object::Real(_) | Object::Name(_) | Object::Null)) => {
                if !copying.take(value) { return Verdict::Forbidden; }
                kept.push(value.clone());
            }
            _ => return Verdict::Dead,
        }
    }
    Verdict::Keep(Object::Array(kept))
}

/// A file named by a path relative to this file: no drive, no network share, no web address.
fn relative_file(document: &Document, value: &Object) -> bool {
    let plain = |value: &Object| {
        let Some(Object::String(bytes, _)) = resolve(document, value) else { return false };
        let text = match bytes.strip_prefix(&[0xfe, 0xff]) {
            Some(rest) => {
                if rest.len() % 2 != 0 { return false; }
                match String::from_utf16(&rest.chunks(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect::<Vec<_>>()) { Ok(text) => text, Err(_) => return false }
            }
            // PDF 2.0 text may be UTF-8 behind its mark. A mark for any other form is not read here.
            None => match bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
                Some(rest) => match std::str::from_utf8(rest) { Ok(text) => text.to_owned(), Err(_) => return false },
                None if bytes.starts_with(&[0xff, 0xfe]) => return false,
                None => bytes.iter().map(|byte| *byte as char).collect(),
            },
        };
        !text.is_empty() && !text.starts_with('/') && !text.starts_with(char::is_whitespace) && !text.contains("//")
            && !text.chars().any(|letter| letter == '\\' || letter == ':' || letter == '\u{feff}' || letter.is_control())
    };
    match resolve(document, value) {
        Some(Object::Dictionary(specification)) => {
            let mut paths = 0;
            specification.iter().all(|(key, value)| match key.as_slice() {
                b"F" | b"UF" | b"Unix" | b"DOS" | b"Mac" => { paths += 1; plain(value) }
                // Words only: nothing else may be kept alive under these.
                b"Type" => matches!(resolve(document, value), Some(Object::Name(_))),
                b"Desc" => matches!(resolve(document, value), Some(Object::String(..))),
                _ => false,
            }) && paths > 0
        }
        Some(value) => plain(value),
        None => false,
    }
}

/// One action without its `/Next`, rebuilt from the entries that are allowed.
fn step(document: &Document, action: &Dictionary, pages: &HashSet<ObjectId>, copying: &mut Copying) -> Result<Dictionary, Verdict> {
    let entry = |key: &[u8]| action.get(key).ok().and_then(|value| resolve(document, value));
    match name(document, action, b"S") {
        Some(b"GoTo") => match action.get(b"D").ok().map(|value| destination(document, value, pages, copying)) {
            Some(Verdict::Keep(to)) => Ok(dictionary! { "S" => "GoTo", "D" => to }),
            Some(Verdict::Forbidden) => Err(Verdict::Forbidden),
            _ => Err(Verdict::Dead),
        },
        Some(b"URI") => match entry(b"URI") {
            Some(Object::String(address, format)) if WEB_SCHEMES.iter().any(|scheme| address.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme.as_bytes()))) => {
                if !copying.bytes(address.len()) { return Err(Verdict::Forbidden); }
                let mut kept = dictionary! { "S" => "URI", "URI" => Object::String(address.clone(), *format) };
                if matches!(entry(b"IsMap"), Some(Object::Boolean(true))) { kept.set("IsMap", true); }
                Ok(kept)
            }
            _ => Err(Verdict::Forbidden),
        },
        Some(b"Named") => match entry(b"N").and_then(|value| value.as_name().ok()) {
            Some(to) if PAGE_MOVES.contains(&to) => Ok(dictionary! { "S" => "Named", "N" => Object::Name(to.to_vec()) }),
            _ => Err(Verdict::Forbidden),
        },
        Some(b"GoToR") => {
            // The file and the place in it, as far as they are written out below.
            for key in [b"F".as_slice(), b"D"] {
                let fits = match entry(key) {
                    Some(Object::Dictionary(entries)) => entries.iter().all(|(key, value)| copying.bytes(key.len()) && resolve(document, value).is_none_or(|value| copying.take(value))),
                    Some(Object::Array(items)) => items.iter().all(|item| resolve(document, item).is_none_or(|value| copying.take(value))),
                    Some(value) => copying.take(value),
                    None => true,
                };
                if !fits { return Err(Verdict::Forbidden); }
            }
            let file = action.get(b"F").ok().filter(|value| relative_file(document, value));
            let to = match entry(b"D") {
                Some(value @ (Object::Name(_) | Object::String(..))) => Some(value.clone()),
                Some(Object::Array(items)) => items.iter().map(|item| match resolve(document, item) {
                    Some(value @ (Object::Integer(_) | Object::Real(_) | Object::Name(_) | Object::Null)) => Some(value.clone()),
                    _ => None,
                }).collect::<Option<Vec<_>>>().map(Object::Array),
                _ => None,
            };
            let (Some(file), Some(to)) = (file, to) else { return Err(Verdict::Forbidden) };
            let file = match resolve(document, file) {
                Some(Object::Dictionary(specification)) => Object::Dictionary(specification.iter().map(|(key, value)| (key.clone(), resolve(document, value).cloned().unwrap_or(Object::Null))).collect()),
                Some(value) => value.clone(),
                None => return Err(Verdict::Forbidden),
            };
            let mut kept = dictionary! { "S" => "GoToR", "F" => file, "D" => to };
            if let Some(Object::Boolean(window)) = entry(b"NewWindow") { kept.set("NewWindow", *window); }
            Ok(kept)
        }
        _ => Err(Verdict::Forbidden),
    }
}

/// An action with its `/Next` chain. If any step is not allowed the whole chain goes; `steps` bounds its length,
/// so a loop ends too.
pub(super) fn action(document: &Document, value: &Object, pages: &HashSet<ObjectId>, steps: &mut usize, copying: &mut Copying) -> Verdict {
    *steps += 1;
    if *steps > MAX_STEPS { return Verdict::Forbidden; }
    let Some(Object::Dictionary(source)) = resolve(document, value) else { return Verdict::Forbidden };
    let own = step(document, source, pages, copying);
    if matches!(own, Err(Verdict::Forbidden)) { return Verdict::Forbidden; }
    let mut dead = own.is_err();
    let mut next = Vec::new();
    if let Ok(value) = source.get(b"Next") {
        let following = match resolve(document, value) { Some(Object::Array(items)) => items.iter().collect(), Some(Object::Null) => Vec::new(), _ => vec![value] };
        for value in following {
            match action(document, value, pages, steps, copying) {
                Verdict::Keep(kept) => next.push(kept),
                Verdict::Dead => dead = true,
                Verdict::Forbidden => return Verdict::Forbidden,
            }
        }
    }
    let Ok(mut kept) = own else { return Verdict::Dead };
    if dead { return Verdict::Dead; }
    if !next.is_empty() { kept.set("Next", next); }
    Verdict::Keep(Object::Dictionary(kept))
}

/// True for an `/AA` value that holds anything.
fn does_something(document: &Document, value: &Object) -> bool {
    !matches!(resolve(document, value), Some(Object::Null) | None) && !resolve(document, value).and_then(|value| value.as_dict().ok()).is_some_and(|actions| actions.is_empty())
}

/// The comment list of one page; `None` when the page has none. `read` holds the lists already seen: one that pages
/// share is written out for each of them.
fn listed(document: &Document, page: ObjectId, read: &mut HashSet<ObjectId>, copying: &mut Copying) -> Result<Option<Vec<Object>>, String> {
    let page = document.get_dictionary(page).map_err(|error| error.to_string())?;
    let Ok(value) = page.get(b"Annots") else { return Ok(None) };
    if let Ok((Some(id), list)) = document.dereference(value) {
        if !read.insert(id) { copying.take(list); copying.check()?; }
    }
    match resolve(document, value) {
        Some(Object::Array(entries)) => Ok(Some(entries.clone())),
        Some(Object::Null) => Ok(Some(Vec::new())),
        _ => Err(refusals::say(refusals::COMMENTS_DAMAGED)),
    }
}

/// A link that several pages may list, as programs write it when they store alike links once. It has nothing that
/// ties it to one page; its `/P` and `/StructParent` are set right or removed for every link.
fn may_be_shared(document: &Document, comment: &Dictionary) -> bool {
    name(document, comment, b"Subtype") == Some(b"Link".as_slice())
        && [b"Popup".as_slice(), b"Parent", b"IRT"].iter().all(|key| comment.get(key).map_or(true, |value| matches!(value, Object::Null)))
}

/// A destination or a GoTo action that names its page by number, made to name the page object.
pub(super) fn by_reference<'a>(document: &'a Document, value: &'a Object, pages: &[ObjectId], copying: &mut Copying) -> Cow<'a, Object> {
    let mut to_page = |value: &Object| {
        let list = resolve(document, value)?;
        let items = list.as_array().ok()?;
        let index = usize::try_from(resolve(document, items.first()?)?.as_i64().ok()?).ok()?;
        let page = *pages.get(index)?;
        if !copying.take(list) { return None; }
        let mut items = items.clone();
        items[0] = Object::Reference(page);
        Some(Object::Array(items))
    };
    if let Some(found) = to_page(value) { return Cow::Owned(found); }
    let Some(whole @ Object::Dictionary(action)) = resolve(document, value) else { return Cow::Borrowed(value) };
    if name(document, action, b"S") != Some(b"GoTo".as_slice()) { return Cow::Borrowed(value); }
    let Some(to) = action.get(b"D").ok().and_then(to_page) else { return Cow::Borrowed(value) };
    if !copying.take(whole) { return Cow::Borrowed(value); }
    let mut action = action.clone();
    action.set("D", to);
    Cow::Owned(Object::Dictionary(action))
}

/// True when something a kept comment holds, other than its checked links, leads to a comment, an action or an
/// attached file: its appearance and other entries may hold drawing matter only.
fn carries_something(document: &Document, comments: &[ObjectId]) -> bool {
    let mut remaining: Vec<&Object> = comments.iter().filter_map(|id| document.get_dictionary(*id).ok())
        .flat_map(|comment| comment.iter().filter(|(key, _)| !matches!(key.as_slice(), b"A" | b"PA" | b"Dest" | b"P" | b"Popup" | b"Parent" | b"IRT")).map(|(_, value)| value)).collect();
    let mut seen = HashSet::new();
    while let Some(value) = remaining.pop() {
        match value {
            Object::Reference(id) => if seen.insert(*id) { if let Ok(object) = document.get_object(*id) { remaining.push(object); } },
            Object::Array(items) => remaining.extend(items),
            Object::Dictionary(entries) => {
                let kind = name(document, entries, b"Type");
                if kind == Some(b"Annot".as_slice()) || kind == Some(b"Action".as_slice()) || entries.has(b"EF") || entries.has(b"JS") || entries.has(b"AA")
                    || (entries.has(b"Rect") && entries.has(b"Subtype"))
                    || name(document, entries, b"S").is_some_and(|action| ACTIONS.contains(&action)) { return true; }
                remaining.extend(entries.iter().map(|(_, value)| value));
            }
            Object::Stream(stream) => {
                if stream.dict.has(b"EF") || stream.dict.has(b"JS") || name(document, &stream.dict, b"Type") == Some(b"EmbeddedFile".as_slice()) { return true; }
                remaining.extend(stream.dict.iter().map(|(_, value)| value));
            }
            _ => (),
        }
    }
    false
}

/// Rewrites the comment list of every page so that it holds only what goes into a new file, and records in
/// `found` what was left out of the pages that go there. A page whose `numbers` entry is `None` will not be in the
/// new file: links to it are dead, and what it loses itself is not counted. Every kept comment ends up as an
/// object of its own with its action and destination written inside it.
pub(super) fn sort(document: &mut Document, pages: &[ObjectId], numbers: &[Option<usize>], found: &mut Found, copying: &mut Copying) -> Result<(), String> {
    let staying: HashSet<ObjectId> = pages.iter().enumerate().filter(|(index, _)| numbers.get(*index).copied().flatten().is_some()).map(|(_, page)| *page).collect();
    let in_new_file = |page: ObjectId| staying.contains(&page);
    // Every comment as an object, and the one page that lists it. A link that several pages list gets a copy for each
    // page after the first; `copied` holds the shared link with each such page.
    let mut home = HashMap::<ObjectId, ObjectId>::new();
    let mut copied = HashSet::new();
    let mut read = HashSet::new();
    let mut lists = Vec::new();
    for page in pages {
        let Some(entries) = listed(document, *page, &mut read, copying)? else { continue };
        let mut list = Vec::new();
        for entry in entries {
            let id = match entry {
                Object::Reference(id) => match document.get_object(id) {
                    Ok(Object::Dictionary(_)) => id,
                    Ok(Object::Null) | Err(_) => continue,
                    _ => return Err(refusals::say(refusals::COMMENTS_DAMAGED)),
                },
                Object::Dictionary(comment) => document.add_object(comment),
                Object::Null => continue,
                _ => return Err(refusals::say(refusals::COMMENTS_DAMAGED)),
            };
            match home.get(&id) {
                None => { home.insert(id, *page); list.push(id); }
                Some(first) if first == page => (),
                Some(_) => {
                    if !copied.insert((id, *page)) { continue; }
                    let link = document.get_object(id).map_err(|error| error.to_string())?;
                    if !link.as_dict().is_ok_and(|link| may_be_shared(document, link)) { return Err(refusals::say(refusals::COMMENT_SHARED)); }
                    copying.take(link);
                    copying.check()?;
                    let copy = document.add_object(link.clone());
                    home.insert(copy, *page);
                    list.push(copy);
                }
            }
            if home.len() > MAX_COMMENTS { return Err(refusals::say(refusals::COMMENTS_MANY)); }
        }
        lists.push((*page, list));
    }

    let mut dropped = HashSet::new();
    for (page, list) in &lists {
        for id in list {
            let comment = document.get_dictionary(*id).map_err(|error| error.to_string())?;
            let kind = name(document, comment, b"Subtype").unwrap_or_default();
            if WAITING.contains(&kind) || comment.has(b"AF") {
                return Err(refusals::say(if kind == b"Widget" { refusals::FORM } else if comment.has(b"AF") { refusals::ATTACHED_INSIDE } else { refusals::ATTACHED }));
            }
            if !KEPT.contains(&kind) {
                dropped.insert(*id);
                if in_new_file(*page) { found.media += 1; }
            }
        }
    }
    let catalog = document.trailer.get(b"Root").and_then(Object::as_reference).map_err(|error| error.to_string())?;
    let page_set: HashSet<ObjectId> = pages.iter().copied().collect();
    for (page, list) in &lists {
        for id in list {
            if dropped.contains(id) { continue; }
            let mut comment = document.get_dictionary(*id).map_err(|error| error.to_string())?.clone();
            if comment.has(b"P") { comment.set("P", *page); }
            // A comment's place in a tag tree: there is none in the new file.
            comment.remove(b"StructParent");

            let (mut dead, mut forbidden) = (false, false);
            if let Ok(actions) = comment.get(b"AA") {
                forbidden |= does_something(document, actions);
                comment.remove(b"AA");
            }
            let others = comment.iter().map(|(key, _)| key.clone()).filter(|key| !COMMENT_KEYS.contains(&key.as_slice())).collect::<Vec<_>>();
            let extras = others.iter().any(|key| comment.get(key).is_ok_and(|value| !matches!(resolve(document, value), Some(Object::Null) | None)));
            for key in others { comment.remove(&key); }
            for key in [b"A".as_slice(), b"PA", b"Dest"] {
                let verdict = {
                    let Ok(value) = comment.get(key) else { continue };
                    let value = by_reference(document, value, pages, copying);
                    if key == b"Dest" { destination(document, &value, &staying, copying) } else { action(document, &value, &staying, &mut 0, copying) }
                };
                copying.check()?;
                match verdict {
                    Verdict::Keep(kept) => comment.set(key, kept),
                    Verdict::Dead => { comment.remove(key); dead = true; }
                    Verdict::Forbidden => { comment.remove(key); forbidden = true; }
                }
            }
            let link = name(document, &comment, b"Subtype") == Some(b"Link".as_slice());
            if link && (dead || forbidden) && !comment.has(b"A") && !comment.has(b"PA") && !comment.has(b"Dest") { dropped.insert(*id); }
            if in_new_file(*page) {
                if forbidden { found.actions += 1; } else if dead { found.links += 1; }
                if extras { found.extras += 1; }
                if name(document, &comment, b"Subtype") == Some(b"Redact".as_slice()) { found.redactions += 1; }
            }
            document.objects.insert(*id, Object::Dictionary(comment));
        }
    }
    // A popup belongs to its comment and goes with it.
    for id in home.keys() {
        let comment = document.get_dictionary(*id).map_err(|error| error.to_string())?;
        if name(document, comment, b"Subtype") == Some(b"Popup".as_slice()) && comment.get(b"Parent").and_then(Object::as_reference).is_ok_and(|parent| dropped.contains(&parent)) { dropped.insert(*id); }
    }
    for (page, list) in &lists {
        for id in list {
            if dropped.contains(id) { continue; }
            let mut comment = document.get_dictionary(*id).map_err(|error| error.to_string())?.clone();
            // `/Popup`, `/Parent` and `/IRT` stay on the page (C-20).
            for key in [b"Popup".as_slice(), b"Parent", b"IRT"] {
                let remove = match comment.get(key) {
                    Err(_) => false,
                    Ok(Object::Reference(to)) => {
                        if home.get(to) == Some(page) { dropped.contains(to) }
                        else if home.contains_key(to) || page_set.contains(to) || *to == catalog { return Err(refusals::say(refusals::COMMENT_ELSEWHERE)); }
                        // Not listed on any page, so never shown: a popup's words are its comment's. Nothing to tell.
                        else { true }
                    }
                    Ok(Object::Null) => true,
                    Ok(_) => return Err(refusals::say(refusals::COMMENTS_DAMAGED)),
                };
                if remove { comment.remove(key); }
            }
            document.objects.insert(*id, Object::Dictionary(comment));
        }
    }
    let kept = lists.iter().flat_map(|(_, list)| list).filter(|id| !dropped.contains(id)).copied().collect::<Vec<_>>();
    if carries_something(document, &kept) { return Err(refusals::say(refusals::COMMENT_HOLDS)); }

    for (page, list) in lists {
        let kept: Vec<Object> = list.into_iter().filter(|id| !dropped.contains(id)).map(Object::Reference).collect();
        let page = document.get_dictionary_mut(page).map_err(|error| error.to_string())?;
        if kept.is_empty() { page.remove(b"Annots"); } else { page.set("Annots", kept); }
    }
    // Actions that run by themselves, on a page or on the whole document.
    for (index, id) in pages.iter().enumerate().map(|(index, page)| (Some(index), *page)).chain([(None, catalog)]) {
        let holder = document.get_dictionary(id).map_err(|error| error.to_string())?;
        let Ok(actions) = holder.get(b"AA") else { continue };
        let counted = does_something(document, actions) && index.is_none_or(|index| numbers.get(index).copied().flatten().is_some());
        if counted { found.actions += 1; }
        document.get_dictionary_mut(id).map_err(|error| error.to_string())?.remove(b"AA");
    }
    if stray_pointer(document, &page_set, &home) { return Err(refusals::say(refusals::COMMENT_USED)); }
    Ok(())
}

/// True when anything the file still holds reaches a comment other than through a page's comment list or a
/// comment's `/Popup`, `/Parent` or `/IRT`. Such a pointer would carry a dropped comment, or one of a removed
/// page, into the new file.
fn stray_pointer(document: &Document, pages: &HashSet<ObjectId>, comments: &HashMap<ObjectId, ObjectId>) -> bool {
    fn look<'a>(value: &'a Object, allowed: bool, comments: &HashMap<ObjectId, ObjectId>, next: &mut Vec<ObjectId>) -> bool {
        match value {
            Object::Reference(to) => { next.push(*to); !allowed && comments.contains_key(to) }
            Object::Array(items) => items.iter().any(|item| look(item, allowed, comments, next)),
            Object::Dictionary(inner) => inner.iter().any(|(_, value)| look(value, false, comments, next)),
            Object::Stream(stream) => stream.dict.iter().any(|(_, value)| look(value, false, comments, next)),
            _ => false,
        }
    }
    let (mut next, mut seen) = (Vec::new(), HashSet::new());
    if document.trailer.iter().any(|(_, value)| look(value, false, comments, &mut next)) { return true; }
    while let Some(id) = next.pop() {
        if !seen.insert(id) { continue; }
        let Ok(object) = document.get_object(id) else { continue };
        let found = match object {
            Object::Dictionary(holder) => holder.iter().any(|(key, value)| {
                let allowed = (pages.contains(&id) && key.as_slice() == b"Annots") || (comments.contains_key(&id) && matches!(key.as_slice(), b"Popup" | b"Parent" | b"IRT"));
                look(value, allowed, comments, &mut next)
            }),
            value => look(value, false, comments, &mut next),
        };
        if found { return true; }
    }
    false
}

/// A destination's page, set to null; other values are left.
fn forget_page(value: &mut Object) {
    if let Object::Array(items) = value { if let Some(first) = items.first_mut() { *first = Object::Null; } }
}

fn forget_pages(action: &mut Dictionary) {
    if action.get(b"S").and_then(Object::as_name).is_ok_and(|kind| kind == b"GoTo") {
        if let Ok(to) = action.get_mut(b"D") { forget_page(to); }
    }
    match action.get_mut(b"Next") {
        Ok(Object::Array(items)) => for item in items { if let Object::Dictionary(next) = item { forget_pages(next); } },
        _ => (),
    }
}

/// After `sort`, `/P` and the page of a destination are the only pointers from a comment to a page, and both were
/// checked there. This takes them out so that the page-graph test sees everything else; `restore` puts them back.
pub(super) fn hide_page_pointers(document: &mut Document) -> Vec<(ObjectId, Object)> {
    let mut saved = Vec::new();
    let pages = document.get_pages().into_values().collect::<Vec<_>>();
    for page in pages {
        let Ok(Some(entries)) = listed(document, page, &mut HashSet::new(), &mut refusals::copying()) else { continue };
        for entry in entries {
            let Ok(id) = entry.as_reference() else { continue };
            let Ok(comment) = document.get_dictionary_mut(id) else { continue };
            saved.push((id, Object::Dictionary(comment.clone())));
            comment.remove(b"P");
            if let Ok(to) = comment.get_mut(b"Dest") { forget_page(to); }
            for key in [b"A".as_slice(), b"PA"] { if let Ok(Object::Dictionary(action)) = comment.get_mut(key) { forget_pages(action); } }
        }
    }
    saved
}

pub(super) fn restore(document: &mut Document, saved: Vec<(ObjectId, Object)>) {
    // In reverse, so that a comment saved twice ends as it was first.
    for (id, comment) in saved.into_iter().rev() { document.objects.insert(id, comment); }
}

#[cfg(test)]
#[path = "combine_annots_tests.rs"]
mod tests;
