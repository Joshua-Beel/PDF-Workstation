use crate::editor::{write_new_file, EditSession};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use std::{collections::HashSet, path::Path};

#[path = "combine_annots.rs"]
mod annots;
#[path = "combine_bookmarks.rs"]
mod bookmarks;
#[path = "combine_copying.rs"]
mod copying;
#[path = "combine_refusals.rs"]
mod refusals;
#[path = "combine_settings.rs"]
mod settings;

const MAX_PAGES: usize = 4_096;
const MAX_OUTPUT_BYTES: usize = 256 * 1024 * 1024;
// The closed list (design A2, SM7 C-1 to C-6). A key in none of these lists refuses the file.
const CATALOG_KEYS: &[&[u8]] = &[b"Type", b"Pages", b"Version", b"Metadata", b"ViewerPreferences", b"PageLayout", b"PageMode", b"OpenAction", b"Outlines", b"Lang", b"OutputIntents", b"Extensions"];
const TREE_KEYS: &[&[u8]] = &[b"Type", b"Parent", b"Kids", b"Count", b"Resources", b"MediaBox", b"CropBox", b"Rotate"];
const PAGE_KEYS: &[&[u8]] = &[b"Type", b"Parent", b"Resources", b"Contents", b"MediaBox", b"CropBox", b"Rotate", b"BleedBox", b"TrimBox", b"ArtBox", b"UserUnit", b"Group", b"LastModified", b"Tabs", b"Annots"];
// Another program's private data: dropped from both files and told (`strip`). It need not match what the page
// shows now, so it could carry old content into the new file.
const DROPPED_CATALOG_KEYS: &[&[u8]] = &[b"PieceInfo", b"ITXT", b"ADBE_FillSignInfo"];
const DROPPED_PAGE_KEYS: &[&[u8]] = &[b"Thumb", b"PieceInfo", b"ITXT", b"Metadata"];
const TAB_ORDERS: &[&[u8]] = &[b"R", b"C", b"S", b"A", b"W"];
// Claims about tags. Dropped only from a file whose catalog has no `/StructTreeRoot` key at all (SM7 M-1 to M-3).
const MARK_INFO_KEYS: &[&[u8]] = &[b"Marked", b"UserProperties", b"Suspects"];

fn page_count(first: &EditSession, second: &EditSession) -> Result<usize, String> {
    if first.plan.is_empty() || second.plan.is_empty() { return Err("Choose two PDFs that each contain at least one page.".into()); }
    let count = first.plan.len().checked_add(second.plan.len()).ok_or("Combined page count is out of range.")?;
    if count > MAX_PAGES { return Err(format!("Combine is limited to {MAX_PAGES} pages in this build.")); }
    Ok(count)
}

fn output_size(size: usize) -> Result<(), String> {
    if size > MAX_OUTPUT_BYTES { return Err("The combined PDF exceeds the serialized output limit of 256 MiB. No output was written.".into()); }
    Ok(())
}

/// What one file loses on the way into the new file, in fixed words and counts: nothing from the document itself.
/// `question` is asked before the save dialog; `note` is told after saving.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Losses { pub question: Vec<String>, pub note: Vec<String> }
/// First (or target) file, then second (or donor) file.
pub type CopyLosses = [Losses; 2];

#[derive(Default, PartialEq)]
struct Found { private_catalog: bool, private_pages: HashSet<usize>, previews: bool, program_notes: bool, tab_order: bool, tag_claim: bool, form_shell: bool, links: usize, actions: usize, media: usize, redactions: usize, extras: usize, page_details: bool, lost_setting: bool, lost_opening: bool, pdf_a: bool, other_language: bool, other_colour: bool, other_extensions: bool, other_viewing: bool, dead_bookmarks: usize, damaged_bookmarks: bool, many_bookmarks: bool, oversized_bookmarks: bool, extra_settings: bool }

impl Found {
    /// The lists from the untouched source and from the exported copy, as one: a count is the larger of the two,
    /// since export may already have removed something.
    fn merge(&mut self, other: Found) {
        self.private_catalog |= other.private_catalog; self.private_pages.extend(other.private_pages);
        self.previews |= other.previews; self.program_notes |= other.program_notes; self.tab_order |= other.tab_order;
        self.tag_claim |= other.tag_claim; self.form_shell |= other.form_shell;
        self.dead_bookmarks = self.dead_bookmarks.max(other.dead_bookmarks); self.damaged_bookmarks |= other.damaged_bookmarks; self.oversized_bookmarks |= other.oversized_bookmarks; self.extra_settings |= other.extra_settings;
        self.page_details |= other.page_details; self.lost_setting |= other.lost_setting; self.lost_opening |= other.lost_opening;
        self.links = self.links.max(other.links); self.actions = self.actions.max(other.actions);
        self.media = self.media.max(other.media); self.extras = self.extras.max(other.extras); self.redactions = self.redactions.max(other.redactions);
    }

    fn losses(&self) -> Losses {
        let mut losses = Losses::default();
        let pages = self.private_pages.len();
        if pages > 0 || self.private_catalog {
            let count = match pages { 0 => String::new(), 1 => " (1 page)".into(), pages => format!(" ({pages} pages)") };
            losses.question.push(format!("Data that other programs stored for their own use will not be in the new file{count}."));
        }
        let mut ask = |count: usize, one: &str, many: &str| if count > 0 { losses.question.push(if count == 1 { format!("1 {one}") } else { format!("{count} {many}") }); };
        ask(self.links, "link that leads to a page that will not be in the new file, or nowhere, will be removed.",
            "links that lead to a page that will not be in the new file, or nowhere, will be removed.");
        ask(self.actions, "link or action that this app does not carry over, such as one that runs a program or a script, will be removed.",
            "links or actions that this app does not carry over, such as ones that run a program or a script, will be removed.");
        ask(self.media, "comment or media item of a kind this app does not carry over will not be in the new file.",
            "comments or media items of a kind this app does not carry over will not be in the new file.");
        ask(self.extras, "comment carries extra details, such as an attached file, that will not be in the new file.",
            "comments carry extra details, such as attached files, that will not be in the new file.");
        ask(self.redactions, "redaction mark has not been applied. The text under it is still in the file.",
            "redaction marks have not been applied. The text under them is still in the file.");
        ask(self.dead_bookmarks, "bookmark that leads to a page that will not be in the new file, or nowhere, will be removed.",
            "bookmarks that lead to a page that will not be in the new file, or nowhere, will be removed.");
        if self.damaged_bookmarks { losses.question.push("This file's bookmarks could not be read and will not be in the new file.".into()); }
        if self.many_bookmarks { losses.question.push("There are too many bookmarks for one file, so this file's bookmarks will not be in the new file.".into()); }
        if self.pdf_a { losses.question.push("This file says it meets PDF/A. The new file may not.".into()); }
        if self.oversized_bookmarks { losses.question.push("This file has too many bookmarks, or bookmarks nested too deeply, so they will not be in the new file.".into()); }
        if self.extra_settings { losses.question.push("This file carries extra details in its settings, such as an attached file, that will not be in the new file.".into()); }
        if self.other_language { losses.note.push("The language set in this file was not used.".into()); }
        if self.other_colour { losses.question.push("The print colour profile of this file will not be used in the new file.".into()); }
        if self.other_viewing { losses.note.push("This file's settings for how a document opens were not used.".into()); }
        if self.other_extensions { losses.note.push("This file's details of PDF extensions were not kept.".into()); }
        if self.lost_setting { losses.note.push("A document setting that could not be kept was left out.".into()); }
        if self.lost_opening { losses.note.push("The page set to show on opening was not kept.".into()); }
        if self.page_details { losses.note.push("Details stored about single pages were left out.".into()); }
        if self.form_shell { losses.note.push("An empty form with no fields was left out.".into()); }
        if self.previews { losses.note.push("Stored page previews were left out.".into()); }
        if self.program_notes { losses.note.push("A note left by the program that made the file was left out.".into()); }
        if self.tab_order { losses.note.push("A tab order setting that could not be kept was left out.".into()); }
        if self.tag_claim { losses.note.push("A setting that said the file has accessibility tags was left out. The file had none.".into()); }
        losses
    }
}

/// A stream of any kind that carries another program's private data (SM7 C-37): drawings, pictures and the rest.
fn private_stream(object: &Object) -> bool {
    object.as_stream().is_ok_and(|stream| stream.dict.has(b"PieceInfo"))
}

/// True when the key is there with something in it.
fn holds(document: &Document, dictionary: &Dictionary, key: &[u8]) -> bool {
    dictionary.get(key).ok().is_some_and(|value| !matches!(document.dereference(value), Ok((_, Object::Null)) | Err(_)))
}

/// The objects through which `marked` can be reached, `marked` included. `/Parent` is not followed.
fn reaching(document: &Document, marked: Vec<ObjectId>) -> HashSet<ObjectId> {
    let mut users = std::collections::HashMap::<ObjectId, Vec<ObjectId>>::new();
    for (id, object) in &document.objects {
        let mut values = vec![object];
        while let Some(value) = values.pop() {
            match value {
                Object::Reference(to) => users.entry(*to).or_default().push(*id),
                Object::Array(items) => values.extend(items),
                Object::Dictionary(entries) => values.extend(entries.iter().filter(|(key, _)| key.as_slice() != b"Parent").map(|(_, value)| value)),
                Object::Stream(stream) => values.extend(stream.dict.iter().map(|(_, value)| value)),
                _ => (),
            }
        }
    }
    let mut reached: HashSet<ObjectId> = marked.iter().copied().collect();
    let mut remaining = marked;
    while let Some(id) = remaining.pop() {
        for user in users.get(&id).into_iter().flatten() { if reached.insert(*user) { remaining.push(*user); } }
    }
    reached
}

fn refers_to(value: &Object, ids: &HashSet<ObjectId>) -> bool {
    match value {
        Object::Reference(id) => ids.contains(id),
        Object::Array(items) => items.iter().any(|item| refers_to(item, ids)),
        Object::Dictionary(entries) => entries.iter().any(|(_, value)| refers_to(value, ids)),
        _ => false,
    }
}

/// Removes what is not taken into the new file and records it. Page `n` is recorded as `numbers[n]`, and only if
/// that is `Some`: a page that will not be in the new file is stripped like the others but not counted.
/// An empty comment list is removed too, and needs no word.
fn strip(document: &mut Document, numbers: &[Option<usize>], found: &mut Found) -> Result<(), String> {
    let root = document.trailer.get(b"Root").and_then(Object::as_reference).map_err(|error| error.to_string())?;
    let pages = document.get_pages().into_values().collect::<Vec<_>>();
    // A form with no fields, no widgets and no trace of either (SM7 forms ruling).
    if crate::form_shell::is_empty_shell(document) {
        document.get_dictionary_mut(root).map_err(|error| error.to_string())?.remove(b"AcroForm");
        found.form_shell = true;
    }
    let marked = document.objects.iter().filter(|(_, object)| private_stream(object) && object.as_stream().is_ok_and(|stream| holds(document, &stream.dict, b"PieceInfo"))).map(|(id, _)| *id).collect::<Vec<_>>();
    if !marked.is_empty() {
        let reached = reaching(document, marked.clone());
        for (index, id) in pages.iter().enumerate() {
            let Some(number) = numbers.get(index).copied().flatten() else { continue };
            // A page uses a stream through its resources, its own entries or the appearance of a comment on it.
            let drawn = held(document, *id, b"Resources")?.and_then(|(_, resources)| document.dereference(resources).ok()).is_some_and(|(_, resources)| refers_to(resources, &reached));
            let commented = document.get_dictionary(*id).ok().and_then(|page| page.get(b"Annots").ok()).and_then(|list| document.dereference(list).ok()).and_then(|(_, list)| list.as_array().ok())
                .is_some_and(|list| list.iter().any(|entry| document.dereference(entry).ok().and_then(|(_, comment)| comment.as_dict().ok()).and_then(|comment| comment.get(b"AP").ok()).is_some_and(|appearance| refers_to(appearance, &reached))));
            let own = document.get_dictionary(*id).is_ok_and(|page| page.iter().any(|(key, value)| key != b"Parent" && key != b"Annots" && refers_to(value, &reached)));
            if drawn || own || commented { found.private_pages.insert(number); }
        }
        if document.catalog().ok().and_then(|catalog| catalog.get(b"Metadata").ok()).is_some_and(|value| refers_to(value, &reached)) { found.private_catalog = true; }
    }
    for object in document.objects.values_mut() {
        if let Object::Stream(stream) = object { stream.dict.remove(b"PieceInfo"); }
    }
    let catalog = document.get_dictionary(root).map_err(|error| error.to_string())?;
    let untagged = !catalog.has(b"StructTreeRoot");
    // Refused here by its own name. Its tag tree points at comments, which the comment rules would report first.
    if !untagged { return Err(refusals::say(refusals::TAGS)); }
    let value = |value: &Object| document.dereference(value).ok().map(|(_, value)| value.clone());
    let empty_claim = untagged && catalog.get(b"MarkInfo").ok().and_then(value).is_some_and(|info| info.as_dict().is_ok_and(|info|
        info.iter().all(|(key, entry)| MARK_INFO_KEYS.contains(&key.as_slice()) && matches!(value(entry), Some(Object::Boolean(_))))));
    let told = DROPPED_CATALOG_KEYS.iter().filter(|key| holds(document, catalog, key)).collect::<Vec<_>>();
    let catalog = document.get_dictionary_mut(root).map_err(|error| error.to_string())?;
    if empty_claim { catalog.remove(b"MarkInfo"); found.tag_claim = true; }
    for key in DROPPED_CATALOG_KEYS {
        if catalog.remove(key).is_some() && told.contains(&key) {
            if *key == b"ITXT" { found.program_notes = true; } else { found.private_catalog = true; }
        }
    }
    // The page tree and the pages. A malformed tree is left for `supported_shape` to refuse.
    let mut remaining = vec![document.catalog().and_then(|catalog| catalog.get(b"Pages")).and_then(Object::as_reference).map_err(|error| error.to_string())?];
    let mut visited = HashSet::new();
    while let Some(id) = remaining.pop() {
        if !visited.insert(id) { continue; }
        let node = document.get_dictionary(id).map_err(|error| error.to_string())?;
        if node.get(b"Type").and_then(Object::as_name).ok() == Some(b"Pages".as_slice()) {
            if let Ok(kids) = node.get(b"Kids").and_then(|kids| document.dereference(kids)).and_then(|(_, kids)| kids.as_array()) {
                remaining.extend(kids.iter().filter_map(|kid| kid.as_reference().ok()));
            }
            if document.get_dictionary_mut(id).map_err(|error| error.to_string())?.remove(b"ITXT").is_some() { found.program_notes = true; }
            continue;
        }
        let number = pages.iter().position(|page| *page == id).and_then(|index| numbers.get(index).copied().flatten());
        let empty_annots = node.get(b"Annots").ok().and_then(|value| document.dereference(value).ok()).is_some_and(|(_, value)| value.as_array().is_ok_and(|entries| entries.is_empty()));
        let bad_tabs = node.get(b"Tabs").ok().is_some_and(|value| !document.dereference(value).ok().and_then(|(_, value)| value.as_name().ok()).is_some_and(|name| TAB_ORDERS.contains(&name)));
        let no_tree_parents = untagged && node.get(b"StructParents").ok().and_then(|value| document.dereference(value).ok()).is_some_and(|(_, value)| value.as_i64().is_ok());
        let told = DROPPED_PAGE_KEYS.iter().filter(|key| holds(document, node, key)).collect::<Vec<_>>();
        let node = document.get_dictionary_mut(id).map_err(|error| error.to_string())?;
        if no_tree_parents { node.remove(b"StructParents"); found.tag_claim |= number.is_some(); }
        if empty_annots { node.remove(b"Annots"); }
        if bad_tabs { node.remove(b"Tabs"); }
        let dropped = DROPPED_PAGE_KEYS.iter().filter(|key| node.remove(key).is_some() && told.contains(key)).collect::<Vec<_>>();
        if let Some(number) = number {
            found.tab_order |= bad_tabs;
            for key in dropped {
                match *key { b"Thumb" => found.previews = true, b"ITXT" => found.program_notes = true, b"Metadata" => found.page_details = true, _ => { found.private_pages.insert(number); } }
            }
        }
    }
    let mut copying = copying::Copying::default();
    settings::drop_stray_info(document)?;
    settings::sort(document, &pages, numbers, found, &mut copying)?;
    bookmarks::sort(document, &pages, numbers, found, &mut copying)?;
    annots::sort(document, &pages, numbers, found, &mut copying)
}

/// The finished file holds only listed keys on its catalog, page tree and pages, and none of the dropped ones.
fn check_output(bytes: &[u8]) -> Result<(), String> {
    const LEFT: &str = "The new file still holds something that should have been left out. No output was written.";
    let document = crate::load_budget::load(bytes, crate::load_budget::Purpose::Admitted, None).map_err(|error| error.to_string())?;
    let only = |dictionary: &Dictionary, allowed: &[&[u8]]| dictionary.iter().all(|(key, _)| allowed.contains(&key.as_slice()));
    if !only(document.catalog().map_err(|error| error.to_string())?, CATALOG_KEYS) { return Err(LEFT.into()); }
    for object in document.objects.values() {
        if private_stream(object) { return Err(LEFT.into()); }
        let Ok(dictionary) = object.as_dict() else { continue };
        let allowed = match dictionary.get(b"Type").and_then(Object::as_name) { Ok(b"Pages") => TREE_KEYS, Ok(b"Page") => PAGE_KEYS, _ => continue };
        if !only(dictionary, allowed) { return Err(LEFT.into()); }
    }
    // Run again on the result, the same rules find nothing to take out. Redaction marks stay, so they do not count.
    let mut copy = document.clone();
    let mut found = Found::default();
    let numbers = (0..copy.get_pages().len()).map(Some).collect::<Vec<_>>();
    strip(&mut copy, &numbers, &mut found)?;
    found.redactions = 0;
    if found != Found::default() { return Err(LEFT.into()); }
    Ok(())
}

fn supported_shape(document: &Document) -> Result<(), String> {
    let catalog = document.catalog().map_err(|error| error.to_string())?;
    refusals::only_known(document, catalog, CATALOG_KEYS, refusals::Place::Document)?;
    let root = catalog.get(b"Pages").and_then(Object::as_reference).map_err(|error| error.to_string())?;
    let mut remaining = vec![(root, None)];
    let mut visited = HashSet::new();
    let mut nodes = Vec::new();
    while let Some((id, parent)) = remaining.pop() {
        if !visited.insert(id) { return Err(refusals::say(refusals::PAGES_DAMAGED)); }
        let node = document.get_dictionary(id).map_err(|error| error.to_string())?;
        match (parent, node.get(b"Parent").ok()) {
            (None, None) => (),
            (Some(expected), Some(value)) if value.as_reference().ok() == Some(expected) => (),
            _ => return Err(refusals::say(refusals::PAGES_DAMAGED)),
        }
        match node.get(b"Type").and_then(Object::as_name).map_err(|error| error.to_string())? {
            b"Pages" => {
                refusals::only_known(document, node, TREE_KEYS, refusals::Place::PageGroup)?;
                let kids = document.dereference(node.get(b"Kids").map_err(|error| error.to_string())?).map_err(|error| error.to_string())?.1.as_array().map_err(|error| error.to_string())?;
                let kids = kids.iter().map(|kid| kid.as_reference().map_err(|error| error.to_string())).collect::<Result<Vec<_>, _>>()?;
                for kid in &kids { remaining.push((*kid, Some(id))); }
                nodes.push((id, Some(kids)));
            }
            b"Page" => { refusals::only_known(document, node, PAGE_KEYS, refusals::Place::Page)?; nodes.push((id, None)); },
            _ => return Err(refusals::say(refusals::PAGES_DAMAGED)),
        }
    }
    let mut counts = std::collections::HashMap::<ObjectId, usize>::new();
    for (id, kids) in nodes.iter().rev() {
        let count = match kids {
            Some(kids) => {
                let count = kids.iter().try_fold(0usize, |count, kid| count.checked_add(counts[kid]).ok_or("The page-tree count is out of range."))?;
                let stated = document.get_dictionary(*id).map_err(|error| error.to_string())?.get(b"Count").and_then(Object::as_i64).map_err(|error| error.to_string())?;
                if stated < 0 || stated as u64 != count as u64 { return Err(refusals::say(refusals::PAGES_DAMAGED)); }
                count
            }
            None => 1,
        };
        counts.insert(*id, count);
    }
    visited.insert(document.trailer.get(b"Root").and_then(Object::as_reference).map_err(|error| error.to_string())?);
    let mut walked = HashSet::new();
    for (id, _) in &nodes {
        for (key, value) in document.get_dictionary(*id).map_err(|error| error.to_string())?.iter() {
            if key != b"Parent" && key != b"Kids" { opaque_graph(document, value, &visited, &mut walked)?; }
        }
    }
    let kept = [b"Metadata".as_slice()].into_iter().chain(settings::PLAIN_KEYS.iter().copied()).map(|key| catalog.get(key).ok());
    for value in kept.chain([document.trailer.get(b"Info").ok()]).flatten() { opaque_graph(document, value, &visited, &mut walked)?; }
    Ok(())
}

/// `walked` is kept for the whole file, so a resource tree shared by many pages is read once.
fn opaque_graph<'a>(document: &'a Document, value: &'a Object, page_graph: &HashSet<ObjectId>, walked: &mut HashSet<ObjectId>) -> Result<(), String> {
    let mut remaining = vec![value];
    while let Some(value) = remaining.pop() {
        match value {
            Object::Reference(id) => {
                if page_graph.contains(id) { return Err(refusals::say(refusals::PAGE_USED)); }
                if walked.insert(*id) { remaining.push(document.get_object(*id).map_err(|error| error.to_string())?); }
            }
            Object::Array(values) => remaining.extend(values),
            Object::Dictionary(values) => remaining.extend(values.iter().map(|(_, value)| value)),
            Object::Stream(stream) => remaining.extend(stream.dict.iter().map(|(_, value)| value)),
            _ => (),
        }
    }
    Ok(())
}

/// The page-graph test, with the pointers to pages that `annots::sort` has checked out of its way.
fn sorted_shape(document: &mut Document) -> Result<(), String> {
    let saved = annots::hide_page_pointers(document);
    let shape = supported_shape(document);
    annots::restore(document, saved);
    shape
}

/// The exported copy of one source, without what is dropped, and the list of that: from the untouched source and
/// from the copy. `kept` says which pages of the copy go into the new file; refusals look at every page.
fn checked_document(session: &EditSession, label: &str, kept: &dyn Fn(usize) -> bool) -> Result<(Document, Found, settings::Settings), String> {
    let failed = |error: String| format!("{label} PDF: {error}");
    let bytes = session.export(None).map_err(failed)?;
    let mut original = crate::pdf_load::load_admitted(&session.source).map_err(|error| failed(error.to_string()))?;
    // Before anything is dropped, so dropping never turns a refused file into an accepted one.
    if original.is_encrypted() || original.encryption_state.is_some() { return Err(failed("Encrypted PDFs cannot be edited in this build.".into())); }
    if crate::signed_guard::is_signed(&original) { return Err(failed("Signed or certified PDFs cannot be edited in this build; signatures must remain intact.".into())); }
    let mut found = Found::default();
    let mut numbers = vec![None; original.get_pages().len()];
    for (index, page) in session.plan.iter().enumerate() {
        if let Some(number) = numbers.get_mut(page.source) { *number = kept(index).then_some(index); }
    }
    strip(&mut original, &numbers, &mut found).map_err(failed)?;
    sorted_shape(&mut original).map_err(failed)?;
    // Let go of before the copy is read, so that only one of them is held.
    drop(original);
    let mut document = crate::load_budget::load(&bytes, crate::load_budget::Purpose::Admitted, None).map_err(|error| failed(error.to_string()))?;
    let numbers = (0..session.plan.len()).map(|index| kept(index).then_some(index)).collect::<Vec<_>>();
    let mut exported = Found::default();
    strip(&mut document, &numbers, &mut exported).map_err(failed)?;
    sorted_shape(&mut document).map_err(failed)?;
    found.dead_bookmarks = 0;
    found.merge(exported);
    let settings = settings::read(&document).map_err(failed)?;
    Ok((document, found, settings))
}

/// Everything a command would check, reading each file once: the page count of the new file and what the two
/// files would lose.
pub(crate) fn inspect(first: &EditSession, second: &EditSession, operation: CopyOperation) -> Result<(usize, CopyLosses), String> {
    let (pages, replaced) = match operation {
        CopyOperation::Combine => (page_count(first, second)?, None),
        CopyOperation::Insert { at } => {
            if at > first.plan.len() { return Err("Choose an insertion position within the target PDF, including its beginning or end.".into()); }
            (page_count(first, second)?, None)
        }
        CopyOperation::Replace { start, count } => (replacement_page_count(first, second, start, count)?, Some((start, count))),
    };
    let labels = if matches!(operation, CopyOperation::Combine) { ("First", "Second") } else { ("Target", "Donor") };
    // Each document is let go of before the next is read.
    let (_, mut found, settings) = checked_document(first, labels.0, &|index| replaced.is_none_or(|(start, count)| index < start || index - start >= count))?;
    let (_, mut other, others) = checked_document(second, labels.1, &|_| true)?;
    settings::differences(&settings, &others, &mut found, &mut other);
    Ok((pages, [found.losses(), other.losses()]))
}

#[cfg(test)]
pub fn validate_sources(first: &EditSession, second: &EditSession) -> Result<usize, String> {
    inspect(first, second, CopyOperation::Combine).map(|checked| checked.0)
}

#[cfg(test)]
pub fn validate_insertion(target: &EditSession, donor: &EditSession, at: usize) -> Result<usize, String> {
    inspect(target, donor, CopyOperation::Insert { at }).map(|checked| checked.0)
}

fn replacement_end(pages: usize, start: usize, count: usize) -> Result<usize, String> {
    start.checked_add(count).filter(|end| count > 0 && *end <= pages)
        .ok_or_else(|| "Choose a nonempty contiguous replacement range within the target PDF.".into())
}

fn replacement_page_count(target: &EditSession, donor: &EditSession, start: usize, count: usize) -> Result<usize, String> {
    replacement_end(target.plan.len(), start, count)?;
    // The existing aggregate input limit applies even when replacement makes a smaller output.
    Ok(page_count(target, donor)? - count)
}

#[cfg(test)]
pub fn validate_replacement(target: &EditSession, donor: &EditSession, start: usize, count: usize) -> Result<usize, String> {
    inspect(target, donor, CopyOperation::Replace { start, count }).map(|checked| checked.0)
}

/// An entry of a page or, without one, of the nearest group of pages above it, with the object that holds it.
fn held<'a>(document: &'a Document, mut id: ObjectId, key: &[u8]) -> Result<Option<(ObjectId, &'a Object)>, String> {
    let mut visited = HashSet::new();
    loop {
        if !visited.insert(id) { return Err(refusals::say(refusals::PAGES_DAMAGED)); }
        let node = document.get_dictionary(id).map_err(|error| error.to_string())?;
        if let Ok(value) = node.get(key) { return Ok(Some((id, value))); }
        match node.get(b"Parent") {
            Ok(parent) => id = parent.as_reference().map_err(|error| error.to_string())?,
            Err(_) => return Ok(None),
        }
    }
}

#[cfg(test)]
fn inherited(document: &Document, id: ObjectId, key: &[u8]) -> Result<Option<Object>, String> {
    held(document, id, key)?.map(|(_, value)| document.dereference(value).map(|(_, value)| value.clone()).map_err(|error| error.to_string())).transpose()
}

/// Gives every page the entries it has from a group of pages. Resources stay one object for all its pages; the
/// page boxes and the rotation are written into each page. Before the files get their new object numbers.
fn flatten_pages(document: &mut Document) -> Result<(), String> {
    let mut copying = copying::Copying::default();
    let mut shared = std::collections::HashMap::<ObjectId, Object>::new();
    for id in document.get_pages().into_values().collect::<Vec<_>>() {
        if let Some((holder, value)) = held(document, id, b"Resources")?.filter(|(holder, _)| *holder != id) {
            let resources = match (shared.get(&holder), value) {
                (Some(known), _) => known.clone(),
                (None, Object::Reference(to)) => Object::Reference(*to),
                (None, direct) => { let direct = direct.clone(); document.add_object(direct).into() }
            };
            shared.insert(holder, resources.clone());
            document.get_dictionary_mut(id).map_err(|error| error.to_string())?.set("Resources", resources);
        }
        for key in [b"MediaBox".as_slice(), b"CropBox", b"Rotate"] {
            let Some((_, value)) = held(document, id, key)?.filter(|(holder, value)| *holder != id || matches!(value, Object::Reference(_))) else { continue };
            let value = document.dereference(value).map_err(|error| error.to_string())?.1;
            copying.take(value);
            copying.check()?;
            let value = value.clone();
            document.get_dictionary_mut(id).map_err(|error| error.to_string())?.set(key, value);
        }
    }
    Ok(())
}

fn version(document: &Document) -> Result<(u8, u8), String> {
    let parse = |value: &str| -> Result<(u8, u8), String> {
        match value {
            "1.0" => Ok((1, 0)), "1.1" => Ok((1, 1)), "1.2" => Ok((1, 2)), "1.3" => Ok((1, 3)),
            "1.4" => Ok((1, 4)), "1.5" => Ok((1, 5)), "1.6" => Ok((1, 6)), "1.7" => Ok((1, 7)), "2.0" => Ok((2, 0)),
            _ => Err(refusals::say(refusals::VERSION)),
        }
    };
    let header = parse(&document.version)?;
    let declared = document.catalog().map_err(|error| error.to_string())?.get(b"Version").ok()
        .map(|value| {
            let name = document.dereference(value).map_err(|error| error.to_string())?.1.as_name().map_err(|error| error.to_string())?;
            parse(std::str::from_utf8(name).map_err(|error| error.to_string())?)
        }).transpose()?;
    Ok(declared.map_or(header, |declared| header.max(declared)))
}

#[derive(Clone, Copy)]
pub(crate) enum CopyOperation { Combine, Insert { at: usize }, Replace { start: usize, count: usize } }
impl CopyOperation {
    pub(crate) fn name(self) -> &'static str {
        match self { Self::Combine => "Combine", Self::Insert { .. } => "Insert Pages", Self::Replace { .. } => "Replace Pages" }
    }
}

pub fn assemble(first: &EditSession, second: &EditSession) -> Result<Vec<u8>, String> {
    assemble_sequence(first, second, CopyOperation::Combine)
}

pub fn assemble_insertion(target: &EditSession, donor: &EditSession, at: usize) -> Result<Vec<u8>, String> {
    if at > target.plan.len() { return Err("Choose an insertion position within the target PDF, including its beginning or end.".into()); }
    assemble_sequence(target, donor, CopyOperation::Insert { at })
}

pub fn assemble_replacement(target: &EditSession, donor: &EditSession, start: usize, count: usize) -> Result<Vec<u8>, String> {
    assemble_sequence(target, donor, CopyOperation::Replace { start, count })
}

/// No object of one file points into the other (SM7 C-34). `start` is the first number of the second file; `joined`
/// are the new page tree, catalog and bookmarks, which may point into both.
fn stays_apart(document: &Document, start: u32, joined: &HashSet<ObjectId>) -> Result<(), String> {
    for (id, object) in document.objects.iter().filter(|(id, _)| !joined.contains(id)) {
        let mut values = vec![object];
        while let Some(value) = values.pop() {
            match value {
                Object::Reference(to) if !joined.contains(to) && (to.0 < start) != (id.0 < start) => return Err("The two files could not be kept apart. No output was written.".into()),
                Object::Array(items) => values.extend(items),
                Object::Dictionary(entries) => values.extend(entries.iter().map(|(_, value)| value)),
                Object::Stream(stream) => values.extend(stream.dict.iter().map(|(_, value)| value)),
                _ => (),
            }
        }
    }
    Ok(())
}

fn assemble_sequence(first: &EditSession, second: &EditSession, sequence: CopyOperation) -> Result<Vec<u8>, String> {
    let count = match sequence {
        CopyOperation::Replace { start, count } => replacement_page_count(first, second, start, count)?,
        _ => page_count(first, second)?,
    };
    let labels = if matches!(sequence, CopyOperation::Combine) { ("First", "Second") } else { ("Target", "Donor") };
    let kept = |index: usize| match sequence { CopyOperation::Replace { start, count } => index < start || index - start >= count, _ => true };
    let mut first = checked_document(first, labels.0, &kept)?.0;
    let mut second = checked_document(second, labels.1, &|_| true)?.0;
    let version = version(&first)?.max(version(&second)?);
    flatten_pages(&mut first)?;
    flatten_pages(&mut second)?;
    let objects = first.objects.len().checked_add(second.objects.len()).ok_or("The combined object graph is too large.")?;
    if objects > u32::MAX as usize - 3 { return Err("The combined object graph is too large.".into()); }
    first.renumber_objects_with(1);
    let start = first.max_id.checked_add(1).ok_or("The combined object graph is too large.")?;
    second.renumber_objects_with(start);
    let info = first.trailer.get(b"Info").ok().cloned();
    let metadata = first.catalog().map_err(|error| error.to_string())?.get(b"Metadata").ok().cloned();
    let settings = settings::PLAIN_KEYS.iter().copied().chain([b"OpenAction".as_slice()])
        .filter_map(|key| first.catalog().ok()?.get(key).ok().map(|value| (key, value.clone()))).collect::<Vec<_>>();
    // Metadata ownership follows the target/first source independently of the displayed page order.
    let mut pages = first.get_pages().into_values().collect::<Vec<_>>();
    let donor = second.get_pages().into_values().collect::<Vec<_>>();
    let trees = (bookmarks::take(&first)?, bookmarks::take(&second)?);
    let mut removed = HashSet::new();
    match sequence {
        CopyOperation::Combine => pages.extend(donor),
        CopyOperation::Insert { at } => {
            if at > pages.len() { return Err("Insertion position differs from the exported target plan.".into()); }
            let suffix = pages.split_off(at);
            pages.extend(donor); pages.extend(suffix);
        }
        CopyOperation::Replace { start, count } => {
            let end = replacement_end(pages.len(), start, count)?;
            let suffix = pages.split_off(end);
            removed.extend(pages.drain(start..)); pages.extend(donor); pages.extend(suffix);
        }
    }
    if pages.len() != count { return Err("Combined page count differs from the edit plans.".into()); }
    let mut output = Document::with_version(format!("{}.{}", version.0, version.1));
    output.max_id = second.max_id;
    output.objects.extend(first.objects); output.objects.extend(second.objects);
    if output.objects.len() != objects { return Err("The combined object graphs overlap. No output was written.".into()); }
    let numbers = crate::object_numbers::reserve(&mut output);
    let root = output.new_object_id();
    for id in &pages { output.get_dictionary_mut(*id).map_err(|error| error.to_string())?.set("Parent", root); }
    let order = pages.clone();
    output.objects.insert(root, dictionary! { "Type" => "Pages", "Count" => count as i64, "Kids" => pages.into_iter().map(Object::Reference).collect::<Vec<_>>() }.into());
    let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => root };
    if let Some(metadata) = metadata { catalog.set("Metadata", metadata); }
    for (key, value) in settings { catalog.set(key, value); }
    let catalog = output.add_object(catalog); output.trailer.set("Root", catalog);
    if let Some(info) = info { output.trailer.set("Info", info); }
    // Defence in depth for SM7 F-1: `supported_shape` already refuses custom catalog and page keys and
    // any resource or metadata reference into the page tree, so no kept object should reference a
    // replaced page or an old page-tree node; cut any such reference anyway before pruning.
    removed.extend(output.objects.iter().filter(|(id, object)| **id != root && object.as_dict().ok().and_then(|dict| dict.get(b"Type").ok()).and_then(|value| value.as_name().ok()) == Some(b"Pages".as_slice())).map(|(id, _)| *id));
    let at = match sequence { CopyOperation::Combine => None, CopyOperation::Insert { at } => Some(at), CopyOperation::Replace { start, .. } => Some(start) };
    let mut joined = bookmarks::join(&mut output, trees.0, trees.1, at, &order)?;
    crate::editor::remove_page_references(&mut output, removed);
    crate::pdf_load::prune_unreachable(&mut output);
    // Replaced pages take along what only they used (SM7 R-3). The second file was cleaned when it was exported.
    if matches!(sequence, CopyOperation::Replace { .. }) { crate::unused_pictures::drop_undrawn(&mut output, start); }
    joined.extend([root, catalog]);
    stays_apart(&output, start, &joined)?;
    let bytes = crate::object_numbers::save(&mut output, &numbers)?;
    output_size(bytes.len())?;
    check_output(&bytes)?;
    Ok(bytes)
}

pub fn prepare_and_write(first: &EditSession, second: &EditSession, path: &Path, validate: impl FnOnce(&[u8], usize) -> Result<(), String>) -> Result<Vec<u8>, String> {
    if path.symlink_metadata().is_ok() { return Err("That file already exists. Choose a new filename; Combine never overwrites an existing file.".into()); }
    let bytes = assemble(first, second)?;
    validate(&bytes, page_count(first, second)?).map_err(|error| format!("Combined output validation failed: {error}"))?;
    write_new_file(path, &bytes)?;
    Ok(bytes)
}

pub fn prepare_insertion_and_write(target: &EditSession, donor: &EditSession, at: usize, path: &Path, validate: impl FnOnce(&[u8], usize) -> Result<(), String>) -> Result<Vec<u8>, String> {
    if path.symlink_metadata().is_ok() { return Err("That file already exists. Choose a new filename; Insert Pages never overwrites an existing file.".into()); }
    let bytes = assemble_insertion(target, donor, at)?;
    validate(&bytes, page_count(target, donor)?).map_err(|error| format!("Inserted output validation failed: {error}"))?;
    write_new_file(path, &bytes)?;
    Ok(bytes)
}

pub fn prepare_replacement_and_write(target: &EditSession, donor: &EditSession, start: usize, count: usize, path: &Path, validate: impl FnOnce(&[u8], usize) -> Result<(), String>) -> Result<Vec<u8>, String> {
    if path.symlink_metadata().is_ok() { return Err("That file already exists. Choose a new filename; Replace Pages never overwrites an existing file.".into()); }
    let expected = replacement_page_count(target, donor, start, count)?;
    let bytes = assemble_replacement(target, donor, start, count)?;
    validate(&bytes, expected).map_err(|error| format!("Replaced output validation failed: {error}"))?;
    write_new_file(path, &bytes)?;
    Ok(bytes)
}

#[cfg(test)]
#[path = "combine_refusals_tests.rs"]
mod refusals_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::{CropBox, PageEdit};
    use lopdf::Stream;
    fn sample() -> Vec<u8> { std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }
    fn source(title: &str, font: &str) -> Vec<u8> {
        let mut document = Document::load_mem(&sample()).unwrap();
        let info = document.add_object(dictionary! { "Title" => Object::string_literal(title), "Author" => Object::string_literal(format!("author-{title}")) });
        document.trailer.set("Info", info);
        let metadata = document.add_object(Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, format!("<fixture>{title}</fixture>").into_bytes()));
        document.catalog_mut().unwrap().set("Metadata", metadata);
        for object in document.objects.values_mut() { if let Ok(dictionary) = object.as_dict_mut() { if dictionary.get(b"Type").is_ok_and(|kind| kind.as_name().is_ok_and(|kind| kind == b"Font")) { dictionary.set("BaseFont", Object::Name(font.as_bytes().to_vec())); } } }
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes
    }
    #[test]
    fn replace_first_middle_last_whole_and_differing_counts_keep_target_metadata_and_source_history() {
        let target_bytes = source("target-title", "Helvetica"); let donor_bytes = source("donor-title", "Courier");
        let mut target = EditSession::new(target_bytes.clone(), 6); let mut donor = EditSession::new(donor_bytes.clone(), 6);
        target.apply(PageEdit::Move { from: 0, to: 2 }).unwrap(); target.mark_saved();
        target.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        target.apply(PageEdit::Crop { page: 1, crop: CropBox { left: 30.0, bottom: 60.0, right: 590.0, top: 780.0 } }).unwrap();
        donor.apply(PageEdit::Delete { pages: vec![1, 3] }).unwrap(); donor.apply(PageEdit::Move { from: 3, to: 0 }).unwrap();
        donor.apply(PageEdit::Rotate { pages: vec![1], clockwise: false }).unwrap();
        let target_plan = target.plan.clone(); let donor_plan = donor.plan.clone();
        let originals = [Document::load_mem(&target_bytes).unwrap(), Document::load_mem(&donor_bytes).unwrap()];
        let cases = [
            (0,2,vec![(1,5,0),(1,0,270),(1,2,0),(1,4,0),(0,0,0),(0,3,0),(0,4,0),(0,5,0)]),
            (2,2,vec![(0,1,90),(0,2,0),(1,5,0),(1,0,270),(1,2,0),(1,4,0),(0,4,0),(0,5,0)]),
            (4,2,vec![(0,1,90),(0,2,0),(0,0,0),(0,3,0),(1,5,0),(1,0,270),(1,2,0),(1,4,0)]),
            (0,6,vec![(1,5,0),(1,0,270),(1,2,0),(1,4,0)]),
            (0,5,vec![(1,5,0),(1,0,270),(1,2,0),(1,4,0),(0,5,0)]),
            (1,4,vec![(0,1,90),(1,5,0),(1,0,270),(1,2,0),(1,4,0),(0,5,0)]),
        ];
        for (start, count, expected) in cases {
            assert_eq!(validate_replacement(&target, &donor, start, count).unwrap(), expected.len());
            let output = Document::load_mem(&assemble_replacement(&target, &donor, start, count).unwrap()).unwrap();
            assert_eq!(output.get_pages().len(), expected.len());
            let mut target_fonts = HashSet::new(); let mut donor_fonts = HashSet::new();
            for (index, id) in output.get_pages().into_values().enumerate() {
                let (owner, source_page, rotation) = expected[index];
                assert_eq!(output.get_page_content(id), originals[owner].get_page_content(originals[owner].get_pages()[&(source_page + 1)]));
                assert_eq!(output.get_dictionary(id).unwrap().get(b"Rotate").unwrap().as_i64().unwrap(), rotation);
                let resources = inherited(&output, id, b"Resources").unwrap().unwrap();
                let fonts = output.dereference(resources.as_dict().unwrap().get(b"Font").unwrap()).unwrap().1.as_dict().unwrap();
                for (_, reference) in fonts.iter() {
                    let font = output.dereference(reference).unwrap().1.as_dict().unwrap();
                    assert_eq!(font.get(b"BaseFont").unwrap().as_name().unwrap(), if owner == 0 { b"Helvetica".as_slice() } else { b"Courier".as_slice() });
                    if owner == 0 { target_fonts.insert(reference.as_reference().unwrap()); } else { donor_fonts.insert(reference.as_reference().unwrap()); }
                }
                if owner == 0 && source_page == 2 { assert_eq!(output.get_dictionary(id).unwrap().get(b"CropBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>(), vec![30.0,60.0,590.0,780.0]); }
            }
            assert!(target_fonts.is_disjoint(&donor_fonts));
            if count == 6 { assert!(target_fonts.is_empty()); }
            else {
                let original_fonts = originals[0].objects.values().filter(|value| value.as_dict().is_ok_and(|value| value.get(b"Type").is_ok_and(|value| value.as_name().is_ok_and(|name| name == b"Font")))).count();
                assert_eq!(target_fonts.len(), original_fonts, "Retained target pages must share one resource graph");
            }
            let info = output.dereference(output.trailer.get(b"Info").unwrap()).unwrap().1.as_dict().unwrap(); assert_eq!(info.get(b"Title").unwrap().as_str().unwrap(), b"target-title");
            let xmp = output.dereference(output.catalog().unwrap().get(b"Metadata").unwrap()).unwrap().1.as_stream().unwrap(); assert_eq!(xmp.content, b"<fixture>target-title</fixture>");
            assert!(!output.trailer.has(b"ID"));
        }
        assert_eq!(target.source, target_bytes); assert_eq!(donor.source, donor_bytes); assert_eq!(target.plan, target_plan); assert_eq!(donor.plan, donor_plan);
        assert_eq!((target.revision, donor.revision), (3,3)); assert!(target.dirty() && donor.dirty() && target.can_undo() && donor.can_undo());
        target.apply(PageEdit::Undo).unwrap(); target.apply(PageEdit::Undo).unwrap(); assert!(!target.dirty());
    }
    #[test]
    fn replaced_pages_referenced_from_kept_pages_or_the_catalog_are_refused_or_leave_no_trace() {
        // SM7 F-1. Replace already refuses every way a kept object can reference a replaced page
        // (custom catalog or page keys, a resource reference into the page tree); without such a
        // reference the replaced page leaves no trace in the output.
        let target = |catalog_extra: &str, page_extra: &str, resources_extra: &str| {
            let content = |text: &str| { let data = format!("BT /F1 12 Tf 20 100 Td ({text}) Tj ET"); format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len()) };
            let objects = [
                format!("<< /Type /Catalog /Pages 2 0 R {catalog_extra} >>"),
                "<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 >>".into(),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
                format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> {resources_extra} >> /Contents 5 0 R {page_extra} >>"),
                content("kept page"),
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents 7 0 R >>".into(),
                content("SM2REPLACED42"),
            ];
            let mut bytes = b"%PDF-1.7\n".to_vec(); let mut offsets = Vec::new();
            for (index, body) in objects.iter().enumerate() { offsets.push(bytes.len()); bytes.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes()); }
            let startxref = bytes.len();
            bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
            for offset in offsets { bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes()); }
            bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{startxref}\n%%EOF\n", objects.len() + 1).as_bytes());
            EditSession::new(bytes, 2)
        };
        let donor = EditSession::new(sample(), 6);
        for (catalog_extra, page_extra, resources_extra, expected) in [
            ("/SMCustom 6 0 R", "", "", "/SMCustom"),
            ("", "/SMLink [6 0 R]", "", "/SMLink"),
            ("", "", "/XObject << /X 6 0 R >>", "points back to a page"),
        ] {
            let error = assemble_replacement(&target(catalog_extra, page_extra, resources_extra), &donor, 1, 1).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        let output = assemble_replacement(&target("", "", ""), &donor, 1, 1).unwrap();
        let marker = b"SM2REPLACED42";
        let document = Document::load_mem(&output).unwrap();
        assert!(!output.windows(marker.len()).any(|window| window == marker) && document.objects.values().all(|object| !matches!(object, Object::Stream(stream) if stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()).windows(marker.len()).any(|window| window == marker))), "the replaced page survived");
        assert_eq!(document.get_pages().len(), 7);
        assert!(document.extract_text(&[1]).unwrap().contains("kept page"));
        let page_objects = document.objects.values().filter(|object| object.as_dict().ok().and_then(|dict| dict.get(b"Type").ok()).and_then(|value| value.as_name().ok()) == Some(b"Page".as_slice())).count();
        assert_eq!(page_objects, 7, "only the output's own page objects remain");
        assert_eq!(document.objects.values().filter(|object| object.as_dict().ok().and_then(|dict| dict.get(b"Type").ok()).and_then(|value| value.as_name().ok()) == Some(b"Pages".as_slice())).count(), 1, "no old page-tree node remains");
    }
    #[test]
    fn replace_invalid_ranges_removed_page_features_input_limits_and_publish_failures_reject() {
        let target = EditSession::new(sample(), 6); let donor = EditSession::new(sample(), 6);
        for (start,count) in [(0,0),(6,1),(5,2),(usize::MAX,1),(1,usize::MAX)] { assert!(validate_replacement(&target, &donor, start, count).unwrap_err().contains("range")); }
        let mut unsupported = Document::load_mem(&sample()).unwrap(); let removed = unsupported.get_pages()[&3]; unsupported.get_dictionary_mut(removed).unwrap().set("Annots", dictionary! {});
        let mut bytes = Vec::new(); unsupported.save_to(&mut bytes).unwrap(); let unsupported = EditSession::new(bytes, 6);
        for (start,count) in [(2,1),(0,6)] { assert!(assemble_replacement(&unsupported, &donor, start, count).unwrap_err().contains("damaged list of comments"), "Removed pages must still satisfy full-input preservation guards"); }
        assert!(assemble_replacement(&target, &EditSession::new(b"not a PDF".to_vec(), 6), 0, 6).is_err());
        let mut signed = Document::load_mem(&sample()).unwrap(); signed.add_object(dictionary! { "Type" => "Sig", "ByteRange" => vec![0.into(),1.into(),2.into(),3.into()] });
        let mut bytes = Vec::new(); signed.save_to(&mut bytes).unwrap(); assert!(assemble_replacement(&EditSession::new(bytes, 6), &donor, 0, 6).unwrap_err().contains("Signed"));
        let mut large = EditSession::new(sample(), 6); large.plan.resize(MAX_PAGES - 5, large.plan[0].clone());
        assert!(replacement_page_count(&large, &donor, 0, large.plan.len()).unwrap_err().contains("4096"), "Smaller output must not bypass the input cap");
        large.plan.pop(); assert_eq!(replacement_page_count(&large, &donor, 0, large.plan.len()).unwrap(), 6);
        output_size(MAX_OUTPUT_BYTES).unwrap(); assert!(output_size(MAX_OUTPUT_BYTES + 1).is_err());
        let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("replaced.pdf");
        assert!(prepare_replacement_and_write(&target, &donor, 2, 2, &path, |_,_| Err("Injected validation failure".into())).unwrap_err().contains("Injected"));
        assert!(!path.exists()); assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
        assert!(prepare_replacement_and_write(&target, &donor, 2, 2, &path, |_,expected| { assert_eq!(expected,10); std::fs::write(&path,b"racing file").unwrap(); Ok(()) }).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"racing file");
        assert!(prepare_replacement_and_write(&target, &donor, 2, 2, &path, |_,_| panic!("Existing output must reject before validation")).is_err());
    }
    #[test]
    fn insert_current_order_beginning_middle_end_target_metadata_and_resources_preserve_sessions() {
        let target_bytes = source("target-title", "Helvetica"); let donor_bytes = source("donor-title", "Courier");
        let mut target = EditSession::new(target_bytes.clone(), 6); let mut donor = EditSession::new(donor_bytes.clone(), 6);
        target.apply(PageEdit::Move { from: 0, to: 2 }).unwrap(); target.mark_saved();
        target.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        target.apply(PageEdit::Crop { page: 1, crop: CropBox { left: 30.0, bottom: 60.0, right: 590.0, top: 780.0 } }).unwrap();
        donor.apply(PageEdit::Delete { pages: vec![1, 3] }).unwrap(); donor.apply(PageEdit::Move { from: 3, to: 0 }).unwrap();
        donor.apply(PageEdit::Rotate { pages: vec![1], clockwise: false }).unwrap();
        let target_plan = target.plan.clone(); let donor_plan = donor.plan.clone();
        let originals = [Document::load_mem(&target_bytes).unwrap(), Document::load_mem(&donor_bytes).unwrap()];
        let cases = [
            (0, vec![(1,5,0),(1,0,270),(1,2,0),(1,4,0),(0,1,90),(0,2,0),(0,0,0),(0,3,0),(0,4,0),(0,5,0)]),
            (2, vec![(0,1,90),(0,2,0),(1,5,0),(1,0,270),(1,2,0),(1,4,0),(0,0,0),(0,3,0),(0,4,0),(0,5,0)]),
            (6, vec![(0,1,90),(0,2,0),(0,0,0),(0,3,0),(0,4,0),(0,5,0),(1,5,0),(1,0,270),(1,2,0),(1,4,0)]),
        ];
        for (at, expected) in cases {
            assert_eq!(validate_insertion(&target, &donor, at).unwrap(), 10);
            let output = Document::load_mem(&assemble_insertion(&target, &donor, at).unwrap()).unwrap();
            assert_eq!(output.get_pages().len(), 10);
            let mut target_fonts = HashSet::new(); let mut donor_fonts = HashSet::new();
            for (index, id) in output.get_pages().into_values().enumerate() {
                let (owner, source_page, rotation) = expected[index];
                assert_eq!(output.get_page_content(id), originals[owner].get_page_content(originals[owner].get_pages()[&(source_page + 1)]));
                assert_eq!(output.get_dictionary(id).unwrap().get(b"Rotate").unwrap().as_i64().unwrap(), rotation);
                let resources = inherited(&output, id, b"Resources").unwrap().unwrap();
                let fonts = output.dereference(resources.as_dict().unwrap().get(b"Font").unwrap()).unwrap().1.as_dict().unwrap();
                for (_, reference) in fonts.iter() {
                    let font = output.dereference(reference).unwrap().1.as_dict().unwrap();
                    assert_eq!(font.get(b"BaseFont").unwrap().as_name().unwrap(), if owner == 0 { b"Helvetica".as_slice() } else { b"Courier".as_slice() });
                    if owner == 0 { target_fonts.insert(reference.as_reference().unwrap()); } else { donor_fonts.insert(reference.as_reference().unwrap()); }
                }
                if owner == 0 && source_page == 2 { assert_eq!(output.get_dictionary(id).unwrap().get(b"CropBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>(), vec![30.0, 60.0, 590.0, 780.0]); }
            }
            assert!(target_fonts.is_disjoint(&donor_fonts));
            let original_fonts: HashSet<_> = originals[0].objects.iter().filter_map(|(id, value)| value.as_dict().ok().filter(|value| value.get(b"Type").is_ok_and(|value| value.as_name().is_ok_and(|name| name == b"Font"))).map(|_| *id)).collect();
            assert_eq!(target_fonts.len(), original_fonts.len(), "Target prefix and suffix must reuse the same font graph");
            let info = output.dereference(output.trailer.get(b"Info").unwrap()).unwrap().1.as_dict().unwrap();
            assert_eq!(info.get(b"Title").unwrap().as_str().unwrap(), b"target-title");
            let xmp = output.dereference(output.catalog().unwrap().get(b"Metadata").unwrap()).unwrap().1.as_stream().unwrap();
            assert_eq!(xmp.content, b"<fixture>target-title</fixture>"); assert!(!output.trailer.has(b"ID"));
        }
        assert_eq!(target.source, target_bytes); assert_eq!(donor.source, donor_bytes);
        assert_eq!(target.plan, target_plan); assert_eq!(donor.plan, donor_plan); assert_eq!((target.revision, donor.revision), (3,3));
        assert!(target.dirty() && donor.dirty() && target.can_undo() && donor.can_undo());
        target.apply(PageEdit::Undo).unwrap(); target.apply(PageEdit::Undo).unwrap(); assert!(!target.dirty());
    }
    #[test]
    fn insert_invalid_boundaries_guards_validation_failure_and_racing_output_never_publish() {
        let target = EditSession::new(sample(), 6); let donor = EditSession::new(sample(), 6);
        assert!(assemble_insertion(&target, &donor, 7).unwrap_err().contains("position"));
        assert!(validate_insertion(&target, &donor, usize::MAX).unwrap_err().contains("position"));
        assert!(assemble_insertion(&target, &EditSession::new(b"not a PDF".to_vec(), 6), 3).is_err());
        let mut signed = Document::load_mem(&sample()).unwrap(); signed.add_object(dictionary! { "Type" => "Sig", "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()] });
        let mut signed_bytes = Vec::new(); signed.save_to(&mut signed_bytes).unwrap();
        assert!(assemble_insertion(&target, &EditSession::new(signed_bytes, 6), 0).unwrap_err().contains("Signed"));
        let mut unsupported = Document::load_mem(&sample()).unwrap(); unsupported.catalog_mut().unwrap().set("Dests", dictionary! {});
        let mut bytes = Vec::new(); unsupported.save_to(&mut bytes).unwrap();
        assert!(assemble_insertion(&EditSession::new(bytes, 6), &donor, 0).unwrap_err().contains("named places"));
        let mut large = EditSession::new(sample(), 6); large.plan.resize(MAX_PAGES - 5, large.plan[0].clone());
        assert!(validate_insertion(&target, &large, 0).unwrap_err().contains("4096"));
        let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("inserted.pdf");
        assert!(prepare_insertion_and_write(&target, &donor, 2, &path, |_, _| Err("Injected validation failure".into())).unwrap_err().contains("Injected"));
        assert!(!path.exists()); assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
        assert!(prepare_insertion_and_write(&target, &donor, 2, &path, |_, _| { std::fs::write(&path, b"racing file").unwrap(); Ok(()) }).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"racing file");
        assert!(prepare_insertion_and_write(&target, &donor, 2, &path, |_, _| panic!("Existing output must reject before validation")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"racing file");
    }
    #[test]
    fn combine_current_order_crop_rotation_resource_collisions_and_first_metadata_preserve_sessions() {
        let first_bytes = source("first-title", "Helvetica"); let second_bytes = source("second-title", "Courier");
        let mut first = EditSession::new(first_bytes.clone(), 6); let mut second = EditSession::new(second_bytes.clone(), 6);
        first.apply(PageEdit::Move { from: 0, to: 2 }).unwrap(); first.mark_saved();
        first.apply(PageEdit::Crop { page: 0, crop: CropBox { left: 30.0, bottom: 60.0, right: 590.0, top: 780.0 } }).unwrap();
        first.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        second.apply(PageEdit::Delete { pages: vec![1, 3] }).unwrap(); second.apply(PageEdit::Rotate { pages: vec![0], clockwise: false }).unwrap();
        let first_plan = first.plan.clone(); let second_plan = second.plan.clone();
        let output = Document::load_mem(&assemble(&first, &second).unwrap()).unwrap();
        assert_eq!(output.get_pages().len(), 10);
        let first_original = Document::load_mem(&first_bytes).unwrap(); let second_original = Document::load_mem(&second_bytes).unwrap();
        let expected = [(1usize, 90i64), (2, 0), (0, 0), (3, 0), (4, 0), (5, 0), (0, 270), (2, 0), (4, 0), (5, 0)];
        for (index, id) in output.get_pages().into_values().enumerate() {
            let (source_page, rotation) = expected[index]; let original = if index < 6 { &first_original } else { &second_original };
            assert_eq!(output.get_page_content(id), original.get_page_content(original.get_pages()[&(source_page as u32 + 1)]));
            assert_eq!(output.get_dictionary(id).unwrap().get(b"Rotate").unwrap().as_i64().unwrap(), rotation);
            let resources = inherited(&output, id, b"Resources").unwrap().unwrap();
            let fonts = output.dereference(resources.as_dict().unwrap().get(b"Font").unwrap()).unwrap().1.as_dict().unwrap();
            assert!(!fonts.is_empty());
            for (_, font) in fonts.iter() {
                let font = output.dereference(font).unwrap().1.as_dict().unwrap();
                assert_eq!(font.get(b"BaseFont").unwrap().as_name().unwrap(), if index < 6 { b"Helvetica".as_slice() } else { b"Courier".as_slice() });
            }
            if index == 0 { assert_eq!(output.get_dictionary(id).unwrap().get(b"CropBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>(), vec![30.0, 60.0, 590.0, 780.0]); }
        }
        let info = output.dereference(output.trailer.get(b"Info").unwrap()).unwrap().1.as_dict().unwrap();
        assert_eq!(info.get(b"Title").unwrap().as_str().unwrap(), b"first-title");
        let xmp = output.dereference(output.catalog().unwrap().get(b"Metadata").unwrap()).unwrap().1.as_stream().unwrap(); assert_eq!(xmp.content, b"<fixture>first-title</fixture>");
        assert!(!output.trailer.has(b"ID"));
        assert_eq!(first.source, first_bytes); assert_eq!(second.source, second_bytes);
        assert_eq!(first.plan, first_plan); assert_eq!(second.plan, second_plan); assert_eq!((first.revision, second.revision), (3, 2));
        assert!(first.dirty() && second.dirty() && first.can_undo() && second.can_undo());
        first.apply(PageEdit::Undo).unwrap(); first.apply(PageEdit::Undo).unwrap(); assert!(!first.dirty());
    }
    const MARKER: &[u8] = b"SM3PRIVATE77";
    const PRIVATE: &str = "Data that other programs stored for their own use will not be in the new file";

    /// The sample with every dropped kind, each holding the marker: page `/PieceInfo` (which also points at
    /// another page), `/Thumb` and `/ITXT` on page 1; `/PieceInfo` on a form drawing used by page 2, next to a
    /// drawing that is *named* `/Thumb`; `/PieceInfo` and `/ADBE_FillSignInfo` on the catalog; `/ITXT` on the
    /// page tree. Page 1 keeps a tab order.
    fn private_data() -> Document {
        let mut document = Document::load_mem(&sample()).unwrap();
        let pages = document.get_pages();
        let text = || Object::string_literal(MARKER.to_vec());
        let piece = dictionary! { "SMApp" => dictionary! { "Private" => text(), "Other" => pages[&3] } };
        let thumb = document.add_object(Stream::new(dictionary! { "Width" => 1, "Height" => 1, "Note" => text() }, MARKER.to_vec()));
        let page = document.get_dictionary_mut(pages[&1]).unwrap();
        page.set("PieceInfo", piece.clone()); page.set("Thumb", thumb); page.set("ITXT", text()); page.set("Tabs", "R");
        let form = |extra: Dictionary| { let mut dict = dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()] }; dict.extend(&extra); Stream::new(dict, b"0 0 m 1 1 l S".to_vec()) };
        let private = document.add_object(form(dictionary! { "PieceInfo" => piece.clone() }));
        let shown = document.add_object(form(Dictionary::new()));
        let mut resources = inherited(&document, pages[&2], b"Resources").unwrap().unwrap().as_dict().unwrap().clone();
        let picture = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1, "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "PieceInfo" => piece.clone() }, vec![0]));
        let untyped = document.add_object(Stream::new(dictionary! { "PieceInfo" => piece.clone() }, b"0 0 m 1 1 l S".to_vec()));
        resources.set("XObject", dictionary! { "Fm0" => private, "Thumb" => shown, "Im0" => picture, "Fm1" => untyped });
        // Drawn, so that the list keeps them when pages are replaced.
        let drawing = document.add_object(Stream::new(Dictionary::new(), b"/Fm0 Do /Thumb Do /Im0 Do /Fm1 Do".to_vec()));
        let first = document.get_dictionary(pages[&2]).unwrap().get(b"Contents").unwrap().clone();
        document.get_dictionary_mut(pages[&2]).unwrap().set("Contents", vec![first, drawing.into()]);
        document.get_dictionary_mut(pages[&2]).unwrap().set("Resources", resources);
        let catalog = document.catalog_mut().unwrap();
        catalog.set("PieceInfo", piece); catalog.set("ADBE_FillSignInfo", dictionary! { "Private" => text() });
        let tree = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        document.get_dictionary_mut(tree).unwrap().set("ITXT", text());
        document
    }
    fn session(mut document: Document) -> EditSession {
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        let pages = document.get_pages().len();
        EditSession::new(bytes, pages)
    }
    fn holds_marker(bytes: &[u8]) -> bool {
        let found = |data: &[u8]| data.windows(MARKER.len()).any(|window| window == MARKER);
        found(bytes) || Document::load_mem(bytes).unwrap().objects.values().any(|object| matches!(object, Object::Stream(stream) if found(&stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()))))
    }

    #[test]
    fn private_data_is_dropped_from_every_side_of_every_command_and_told() {
        let private = session(private_data());
        let plain = session(Document::load_mem(&sample()).unwrap());
        assert!(holds_marker(&private.source));
        for (first, second) in [(&private, &plain), (&plain, &private)] {
            for output in [assemble(first, second).unwrap(), assemble_insertion(first, second, 3).unwrap(), assemble_replacement(first, second, 3, 2).unwrap()] {
                assert!(!holds_marker(&output));
                let output = Document::load_mem(&output).unwrap();
                let pages = output.get_pages().into_values().collect::<Vec<_>>();
                assert_eq!(pages.iter().filter(|id| output.get_dictionary(**id).unwrap().has(b"Tabs")).count(), 1, "the tab order is kept");
                let drawn = pages.iter().filter_map(|id| output.get_dictionary(*id).unwrap().get(b"Resources").ok())
                    .filter_map(|resources| output.dereference(resources).ok()?.1.as_dict().ok()?.get(b"XObject").ok()?.as_dict().ok())
                    .find(|drawings| drawings.has(b"Thumb")).expect("a drawing named Thumb is still there");
                assert_eq!(output.dereference(drawn.get(b"Thumb").unwrap()).unwrap().1.as_stream().unwrap().dict.get(b"Subtype").unwrap().as_name().unwrap(), b"Form");
            }
        }
        let [kept, other] = inspect(&private, &plain, CopyOperation::Combine).unwrap().1;
        assert_eq!(other, Losses::default());
        assert_eq!(kept.question, [format!("{PRIVATE} (2 pages).")]);
        assert_eq!(kept.note, ["Stored page previews were left out.", "A note left by the program that made the file was left out."]);
        // Replace counts only the pages that go into the new file; the catalog's own data still counts.
        let [kept, donor] = inspect(&private, &private, CopyOperation::Replace { start: 0, count: 2 }).unwrap().1;
        assert_eq!(kept.question, [format!("{PRIVATE}.")]);
        assert_eq!(donor.question, [format!("{PRIVATE} (2 pages).")]);
        let mut signed = private_data();
        signed.add_object(dictionary! { "Type" => "Sig", "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()] });
        let signed = session(signed);
        assert!(assemble(&plain, &signed).unwrap_err().contains("Signed"));
        assert!(inspect(&signed, &plain, CopyOperation::Combine).unwrap_err().contains("Signed"));
    }

    /// Review N5: inherited resources, a private drawing inside a clean one, deleted pages and empty values.
    #[test]
    fn private_data_is_found_through_inherited_resources_and_nesting_and_not_on_deleted_pages() {
        let plain = session(Document::load_mem(&sample()).unwrap());
        let mut document = Document::load_mem(&sample()).unwrap();
        let pages = document.get_pages();
        let drawing = |resources: Dictionary, extra: Dictionary| { let mut dict = dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()], "Resources" => resources }; dict.extend(&extra); Stream::new(dict, Vec::new()) };
        let inner = document.add_object(drawing(Dictionary::new(), dictionary! { "PieceInfo" => dictionary! { "Private" => Object::string_literal(MARKER.to_vec()) } }));
        let outer = document.add_object(drawing(dictionary! { "XObject" => dictionary! { "In" => inner } }, Dictionary::new()));
        let mut resources = inherited(&document, pages[&1], b"Resources").unwrap().unwrap().as_dict().unwrap().clone();
        resources.set("XObject", dictionary! { "Out" => outer });
        let tree = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        document.get_dictionary_mut(tree).unwrap().set("Resources", resources);
        for id in pages.values() { document.get_dictionary_mut(*id).unwrap().remove(b"Resources"); }
        let mut source = session(document);
        let count = |source: &EditSession| inspect(source, &plain, CopyOperation::Combine).unwrap().1[0].question.clone();
        assert_eq!(count(&source), [format!("{PRIVATE} (6 pages).")]);
        assert!(!holds_marker(&assemble(&source, &plain).unwrap()));
        assert_eq!(inspect(&source, &plain, CopyOperation::Replace { start: 0, count: 5 }).unwrap().1[0].question, [format!("{PRIVATE} (1 page).")]);
        source.apply(PageEdit::Delete { pages: vec![1, 2] }).unwrap();
        assert_eq!(count(&source), [format!("{PRIVATE} (4 pages).")]);
        assert!(!holds_marker(&assemble(&source, &plain).unwrap()));
        let mut empty = Document::load_mem(&sample()).unwrap();
        let page = empty.get_pages()[&1];
        empty.get_dictionary_mut(page).unwrap().set("PieceInfo", Object::Null);
        empty.catalog_mut().unwrap().set("PieceInfo", Object::Null);
        assert_eq!(count(&session(empty)), Vec::<String>::new());
    }

    #[test]
    fn tab_orders_and_comment_lists_are_kept_dropped_or_refused_by_their_value() {
        let plain = session(Document::load_mem(&sample()).unwrap());
        let with = |key: &str, value: Object, indirect: bool| {
            let mut document = Document::load_mem(&sample()).unwrap();
            let value = if indirect { Object::Reference(document.add_object(value)) } else { value };
            let page = document.get_pages()[&1];
            document.get_dictionary_mut(page).unwrap().set(key, value);
            session(document)
        };
        let first_page = |session: &EditSession| { let output = Document::load_mem(&assemble(session, &plain).unwrap()).unwrap(); let page = output.get_pages()[&1]; output.get_dictionary(page).unwrap().clone() };
        for indirect in [false, true] {
            for order in ["R", "C", "S", "A", "W"] {
                let source = with("Tabs", order.into(), indirect);
                assert!(first_page(&source).has(b"Tabs"), "{order}");
                assert_eq!(inspect(&source, &plain, CopyOperation::Combine).unwrap().1[0], Losses::default());
            }
            let odd = with("Tabs", "Zz".into(), indirect);
            assert!(!first_page(&odd).has(b"Tabs"));
            assert_eq!(inspect(&odd, &plain, CopyOperation::Combine).unwrap().1[0].note, ["A tab order setting that could not be kept was left out."]);
            let empty = with("Annots", Object::Array(Vec::new()), indirect);
            assert!(!first_page(&empty).has(b"Annots"));
            assert_eq!(inspect(&empty, &plain, CopyOperation::Combine).unwrap().1[0], Losses::default());
            assert!(!first_page(&with("Annots", Object::Array(vec![Object::Null]), indirect)).has(b"Annots"));
        }
    }

    #[test]
    fn a_claim_of_tags_is_dropped_only_from_a_file_with_no_tag_tree() {
        const CLAIM: &str = "A setting that said the file has accessibility tags was left out. The file had none.";
        let plain = session(Document::load_mem(&sample()).unwrap());
        let claim = |tree: Option<Object>, info: Dictionary, parents: Object| {
            let mut document = Document::load_mem(&sample()).unwrap();
            let page = document.get_pages()[&1];
            document.get_dictionary_mut(page).unwrap().set("StructParents", parents);
            let info = document.add_object(info);
            let catalog = document.catalog_mut().unwrap();
            catalog.set("MarkInfo", info);
            if let Some(tree) = tree { catalog.set("StructTreeRoot", tree); }
            session(document)
        };
        let marked = || dictionary! { "Marked" => true, "Suspects" => false, "UserProperties" => false };
        let untagged = claim(None, marked(), 0.into());
        for (first, second) in [(&untagged, &plain), (&plain, &untagged)] {
            for output in [assemble(first, second).unwrap(), assemble_insertion(first, second, 3).unwrap(), assemble_replacement(first, second, 3, 2).unwrap()] {
                let output = Document::load_mem(&output).unwrap();
                assert!(!output.catalog().unwrap().has(b"MarkInfo"));
                assert!(output.get_pages().into_values().all(|id| !output.get_dictionary(id).unwrap().has(b"StructParents")));
            }
        }
        let lost = inspect(&untagged, &plain, CopyOperation::Combine).unwrap().1;
        assert_eq!((lost[0].question.len(), lost[0].note.clone()), (0, vec![CLAIM.to_string()]));
        for (label, source) in [
            ("an empty tree", claim(Some(dictionary! {}.into()), marked(), 0.into())),
            ("a null tree", claim(Some(Object::Null), marked(), 0.into())),
            ("a broken tree", claim(Some(Object::Reference((999, 0))), marked(), 0.into())),
            ("an extra key", claim(None, dictionary! { "Marked" => true, "Other" => true }, 0.into())),
            ("not a truth value", claim(None, dictionary! { "Marked" => 1 }, 0.into())),
            ("parents that are not a number", claim(None, marked(), dictionary! {}.into())),
        ] {
            for (first, second) in [(&source, &plain), (&plain, &source)] {
                assert!(assemble(first, second).is_err() && assemble_insertion(first, second, 1).is_err() && assemble_replacement(first, second, 0, 1).is_err(), "{label}");
            }
        }
    }

    #[test]
    fn a_finished_file_that_kept_something_dropped_is_not_written() {
        assert!(check_output(&sample()).is_ok());
        let mut bytes = Vec::new(); private_data().save_to(&mut bytes).unwrap();
        assert!(check_output(&bytes).unwrap_err().contains("should have been left out"));
    }

    #[test]
    fn combine_unknown_features_and_page_limits_fail_without_an_output() {
        let ordinary = EditSession::new(sample(), 6);
        for (scope, key, told) in [("catalog", "Names", "/Names"), ("catalog", "OCProperties", "layers"), ("catalog", "AcroForm", "a form"), ("catalog", "Dests", "named places"), ("page", "Annots", "list of comments"), ("page", "StructParents", "/StructParents"), ("tree", "UnknownInherited", "/UnknownInherited")] {
            let mut document = Document::load_mem(&sample()).unwrap();
            if scope == "catalog" { document.catalog_mut().unwrap().set(key, dictionary! { "XFA" => 1 }); }
            else {
                let id = if scope == "page" { document.get_pages()[&1] } else { document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap() };
                document.get_dictionary_mut(id).unwrap().set(key, dictionary! { "XFA" => 1 });
            }
            let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
            let unsupported = EditSession::new(bytes, 6);
            assert!(validate_sources(&ordinary, &unsupported).unwrap_err().contains(told), "{scope}/{key}");
        }
        let mut large = EditSession::new(sample(), 6); large.plan.resize(4091, large.plan[0].clone());
        assert!(validate_sources(&ordinary, &large).unwrap_err().contains("4096"));
        large.plan.clear(); assert!(validate_sources(&ordinary, &large).is_err());
    }
    #[test]
    fn combine_checks_original_tree_features_before_existing_edits_can_discard_them_and_blocks_page_links() {
        let ordinary = EditSession::new(sample(), 6);
        let mut document = Document::load_mem(&sample()).unwrap();
        let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        document.get_dictionary_mut(root).unwrap().set("UnknownInherited", 1);
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        let mut edited = EditSession::new(bytes, 6); edited.apply(PageEdit::Move { from: 0, to: 2 }).unwrap();
        assert!(assemble(&ordinary, &edited).unwrap_err().contains("UnknownInherited"));
        let mut document = Document::load_mem(&sample()).unwrap();
        let first = document.get_pages()[&1]; let second = document.get_pages()[&2];
        let resources = inherited(&document, first, b"Resources").unwrap().unwrap();
        let mut resources = resources.as_dict().unwrap().clone(); resources.set("UnsafePageReference", second);
        document.get_dictionary_mut(first).unwrap().set("Resources", resources);
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        assert!(assemble(&ordinary, &EditSession::new(bytes, 6)).unwrap_err().contains("points back to a page"));
        let mut document = Document::load_mem(&sample()).unwrap();
        let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        document.get_dictionary_mut(root).unwrap().set("Count", 5);
        assert!(supported_shape(&document).unwrap_err().contains("damaged list of pages"));
    }
    #[test]
    fn combine_signed_malformed_repeated_tree_and_exact_limits_fail_before_publishing() {
        let ordinary = EditSession::new(sample(), 6);
        let mut signed = Document::load_mem(&sample()).unwrap();
        signed.add_object(dictionary! { "Type" => "Sig", "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()] });
        let mut bytes = Vec::new(); signed.save_to(&mut bytes).unwrap();
        assert!(assemble(&ordinary, &EditSession::new(bytes, 6)).unwrap_err().contains("Signed"));
        assert!(assemble(&ordinary, &EditSession::new(b"not a PDF".to_vec(), 6)).is_err());
        let mut repeated = Document::load_mem(&sample()).unwrap();
        let root = repeated.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        let page = repeated.get_pages()[&1];
        repeated.get_dictionary_mut(root).unwrap().set("Kids", vec![Object::Reference(page), Object::Reference(page)]);
        repeated.get_dictionary_mut(root).unwrap().set("Count", 2);
        assert!(supported_shape(&repeated).unwrap_err().contains("damaged list of pages"));
        let mut cycle = Document::load_mem(&sample()).unwrap();
        let root = cycle.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        cycle.get_dictionary_mut(root).unwrap().set("Kids", vec![Object::Reference(root)]);
        assert!(supported_shape(&cycle).unwrap_err().contains("damaged list of pages"));
        let mut boundary = EditSession::new(sample(), 6); boundary.plan.resize(MAX_PAGES - 6, boundary.plan[0].clone());
        assert_eq!(page_count(&ordinary, &boundary).unwrap(), MAX_PAGES);
        boundary.plan.push(boundary.plan[0].clone()); assert!(page_count(&ordinary, &boundary).is_err());
        output_size(MAX_OUTPUT_BYTES).unwrap(); assert!(output_size(MAX_OUTPUT_BYTES + 1).unwrap_err().contains("256 MiB"));
    }
    #[test]
    fn combine_validation_failure_and_existing_or_racing_files_never_publish_or_overwrite() {
        let first = EditSession::new(sample(), 6); let second = EditSession::new(sample(), 6);
        let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("combined.pdf");
        assert!(prepare_and_write(&first, &second, &path, |_, _| Err("Injected validation failure".into())).unwrap_err().contains("Injected"));
        assert!(!path.exists()); assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
        let result = prepare_and_write(&first, &second, &path, |bytes, expected| { assert_eq!(Document::load_mem(bytes).unwrap().get_pages().len(), expected); std::fs::write(&path, b"racing target").unwrap(); Ok(()) });
        assert!(result.is_err()); assert_eq!(std::fs::read(&path).unwrap(), b"racing target");
        assert!(prepare_and_write(&first, &second, &path, |_, _| panic!("Existing file must reject before validation")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"racing target");
    }
}
