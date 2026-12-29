//! Bookmarks on their way into a new file (SM7 C-23, C-28, C-33). Each file's tree is cleaned on its own, under the
//! same action rules as links, and the two are then joined.

use super::{annots, Found};
use crate::copying::Copying;
use crate::outline_edit::{self, Entry};
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::HashSet;

/// The most title text the joined tree may hold, as for editing bookmarks.
const MAX_TITLE_BYTES: usize = 1_048_576;

fn resolve<'a>(document: &'a Document, value: &'a Object) -> Option<&'a Object> {
    document.dereference(value).ok().map(|(_, value)| value)
}

/// A destination naming its page by number, rewritten to name the page object.
fn by_reference(document: &Document, value: &Object, page: Option<ObjectId>, count: usize) -> Object {
    page.and_then(|page| crate::named_dests::with_page_reference(document, value, page, count, &mut Copying::for_page_edit())).unwrap_or_else(|| value.clone())
}

fn page_of(destination: &Object) -> Option<ObjectId> {
    destination.as_array().ok()?.first()?.as_reference().ok()
}

/// Rewrites the bookmarks of one file so that they hold only what goes into a new file. A tree that cannot be read
/// whole is left out; a bookmark whose page will not be in the new file goes, and its children move up.
pub(super) fn sort(document: &mut Document, pages: &[ObjectId], numbers: &[Option<usize>], found: &mut Found, copying: &mut Copying) -> Result<(), String> {
    let root = document.trailer.get(b"Root").and_then(Object::as_reference).map_err(|error| error.to_string())?;
    if !document.get_dictionary(root).map_err(|error| error.to_string())?.has(b"Outlines") { return Ok(()); }
    let mut entries = match outline_edit::read(document) {
        Ok(entries) => entries,
        Err(why) => {
            document.get_dictionary_mut(root).map_err(|error| error.to_string())?.remove(b"Outlines");
            // The reader's own words for a tree over its limits.
            if why.contains("more than") || why.contains("too much text") { found.oversized_bookmarks = true; } else { found.damaged_bookmarks = true; }
            return Ok(());
        }
    };
    let staying: HashSet<ObjectId> = pages.iter().enumerate().filter(|(index, _)| numbers.get(*index).copied().flatten().is_some()).map(|(_, page)| *page).collect();
    let mut removed = 0;
    for entry in &mut entries {
        let Some(id) = entry.origin else { continue };
        let item = document.get_dictionary(id).map_err(|error| error.to_string())?;
        let numbered = entry.source_page.and_then(|index| pages.get(index).copied());
        let mut clean = Dictionary::new();
        // Only what a viewer shows. The tree links are set again when the tree is written.
        for key in [b"Title".as_slice(), b"C", b"F", b"Type"] {
            let Ok(value) = item.get(key) else { continue };
            let fits = match resolve(document, value) {
                Some(Object::Array(items)) => items.iter().all(|item| resolve(document, item).is_none_or(|item| copying.take(item))),
                Some(value) => copying.take(value),
                None => true,
            };
            if !fits { break; }
            let kept = match (key, resolve(document, value)) {
                (b"Title", Some(value @ Object::String(..))) | (b"F", Some(value @ Object::Integer(_))) | (b"Type", Some(value @ Object::Name(_))) => Some(value.clone()),
                (b"C", Some(Object::Array(items))) => items.iter().map(|item| resolve(document, item).filter(|item| item.as_float().is_ok()).cloned()).collect::<Option<Vec<_>>>().map(Object::Array),
                _ => None,
            };
            if let Some(kept) = kept { clean.set(key, kept); }
        }
        // The target is written out more than once on its way; each time is no larger than this.
        for key in [b"A".as_slice(), b"Dest"] {
            let Some(value) = item.get(key).ok().and_then(|value| resolve(document, value)) else { continue };
            copying.take(value);
            if let Some(to) = value.as_dict().ok().and_then(|action| action.get(b"D").ok()).and_then(|to| resolve(document, to)) { copying.take(to); }
        }
        copying.check()?;
        let (mut target, mut dead, mut live, mut forbidden) = (None, false, false, item.has(b"AA"));
        if let Ok(value) = item.get(b"A") {
            let mut action = resolve(document, value).and_then(|value| value.as_dict().ok()).cloned();
            if let Some(action) = &mut action {
                if crate::named_dests::is_goto(document, action) {
                    if let Ok(to) = action.get(b"D") {
                        let fixed = by_reference(document, to, numbered, pages.len());
                        // It goes to a page that will not be there, whatever it does after that.
                        dead |= resolve(document, &fixed).and_then(page_of).is_some_and(|page| !staying.contains(&page));
                        action.set("D", fixed);
                    }
                }
            }
            let value = action.map_or_else(|| value.clone(), Object::Dictionary);
            match annots::action(document, &value, &staying, &mut 0, copying) {
                annots::Verdict::Keep(kept) => {
                    target = kept.as_dict().ok().filter(|action| crate::named_dests::is_goto(document, action)).and_then(|action| action.get(b"D").ok()).and_then(page_of);
                    clean.set("A", kept); live = true;
                }
                annots::Verdict::Dead => dead = true,
                annots::Verdict::Forbidden => forbidden = true,
            }
        }
        if let Ok(value) = item.get(b"Dest") {
            match annots::destination(document, &by_reference(document, value, numbered, pages.len()), &staying, copying) {
                annots::Verdict::Keep(to) => { target = page_of(&to); clean.set("Dest", to); live = true; }
                _ => dead = true,
            }
        }
        copying.check()?;
        if forbidden { found.actions += 1; }
        entry.source_page = if dead && !(live && target.is_some()) { removed += 1; Some(usize::MAX) } else { target.and_then(|page| pages.iter().position(|one| *one == page)) };
        document.objects.insert(id, Object::Dictionary(clean));
    }
    found.dead_bookmarks += removed;
    outline_edit::write(document, &entries, &|index| pages.get(index).copied().filter(|page| staying.contains(page)))?;
    if let Ok(root) = document.catalog().and_then(|catalog| catalog.get(b"Outlines")).and_then(Object::as_reference) {
        let tree = document.get_dictionary_mut(root).map_err(|error| error.to_string())?;
        let others = tree.iter().map(|(key, _)| key.clone()).filter(|key| !matches!(key.as_slice(), b"Type" | b"First" | b"Last" | b"Count")).collect::<Vec<_>>();
        for key in others { tree.remove(&key); }
    }
    Ok(())
}

/// The number of bookmarks and the bytes of their titles in a cleaned file.
pub(super) fn size(document: &Document) -> Result<(usize, usize), String> {
    let entries = outline_edit::read(document)?;
    Ok((entries.len(), entries.iter().map(|entry| entry.title.len()).sum()))
}

pub(super) fn too_many(first: (usize, usize), second: (usize, usize)) -> bool {
    second.0 > 0 && (first.0 + second.0 > outline_edit::MAX_ENTRIES || first.1 + second.1 > MAX_TITLE_BYTES)
}

/// One file's bookmarks with the page objects they lead to, taken before the files are joined.
pub(super) struct Tree(Vec<(Entry, Option<ObjectId>, Option<usize>)>);

pub(super) fn take(document: &Document) -> Result<Tree, String> {
    let pages = document.get_pages().into_values().collect::<Vec<_>>();
    Ok(Tree(outline_edit::read(document)?.into_iter().map(|entry| { let index = entry.source_page; let page = index.and_then(|index| pages.get(index).copied()); (entry, page, index) }).collect()))
}

/// Writes the joined tree and returns its objects. The second file's bookmarks go before the first top-level
/// bookmark of the first file that leads to page `at` or later, else after them all.
pub(super) fn join(output: &mut Document, first: Tree, second: Tree, at: Option<usize>, pages: &[ObjectId]) -> Result<HashSet<ObjectId>, String> {
    let size = |tree: &Tree| (tree.0.len(), tree.0.iter().map(|(entry, ..)| entry.title.len()).sum());
    let second = if too_many(size(&first), size(&second)) { Tree(Vec::new()) } else { second };
    let mut split = first.0.len();
    if let Some(at) = at {
        // A chapter stays whole: it goes by its own page, or, without one, by the first page under it.
        let mut index = 0;
        while index < first.0.len() {
            let end = first.0[index + 1..].iter().position(|(entry, ..)| entry.depth == 0).map_or(first.0.len(), |next| index + 1 + next);
            let page = first.0[index].2.or_else(|| first.0[index + 1..end].iter().find_map(|(.., page)| *page));
            if page.is_some_and(|page| page >= at) { split = index; break; }
            index = end;
        }
    }
    let mut entries = first.0;
    let tail = entries.split_off(split);
    entries.extend(second.0);
    entries.extend(tail);
    let entries = entries.into_iter().enumerate().map(|(uid, (mut entry, page, _))| {
        entry.uid = uid as u32;
        entry.source_page = page.map(|page| pages.iter().position(|one| *one == page).unwrap_or(usize::MAX));
        entry
    }).collect::<Vec<_>>();
    if entries.is_empty() { return Ok(HashSet::new()); }
    outline_edit::write(output, &entries, &|index| pages.get(index).copied())?;
    let mut joined: HashSet<ObjectId> = entries.iter().filter_map(|entry| entry.origin).collect();
    joined.extend(output.catalog().and_then(|catalog| catalog.get(b"Outlines")).and_then(Object::as_reference));
    Ok(joined)
}

#[cfg(test)]
#[path = "combine_bookmarks_tests.rs"]
mod tests;
