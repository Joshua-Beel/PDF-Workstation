//! Placement of an invisible text layer on pages of an existing PDF, leaving what the pages already have as it is
//! (SM7 ruling on searchable copies that keep the original pages, K28 to K32).
//!
//! Nothing here changes a source object. `plan` returns the objects of one incremental update: per page with words
//! one content stream, one `/Resources` object (shared by pages whose resources were the same) and the page
//! dictionary with those two entries replaced, plus one invisible font. The text stream is listed first and keeps
//! its own graphics state, so no state the page's content leaves behind can move, show or clip it.

use std::collections::{BTreeMap, HashMap, HashSet};

use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};

use crate::editor::{inherited, inherited_at, visible_box};
use crate::object_numbers::ObjectNumbers;
use crate::pdf_engine::PageFrame;
use crate::searchable_pdf::{add_invisible_font, page_text_content, validate_word, CharacterIds, SearchableWord};

/// The most bytes one update may add (K31), counted before anything is written.
pub(crate) const MAX_ADDED_BYTES: usize = 256 * 1024 * 1024;
/// How the added font is named in a page's resources. Not a common name: a form without resources of its own
/// looks names up in the page's.
const FONT_PREFIX: &str = "PdfWsOcr";
/// The engine and lopdf compute the shown page from the same boxes; more than this apart is a different page.
const MAX_PAGES_WALKED: usize = 1_000_000;
const SIZE_TOLERANCE: f64 = 0.05;

pub(crate) const REPEATED_PAGE: &str = "This PDF repeats a page object, so text cannot be added without changing other pages. Nothing was written.";
pub(crate) const ENGINES_DISAGREE: &str = "The PDF engines disagree about this document's pages, so a searchable copy was not made. Nothing was written.";
pub(crate) const TOO_MUCH: &str = "The text to add is over the limit for one searchable copy. Nothing was written.";

/// The recognised words of one page, in displayed points: x to the right, y down from the top of the shown page.
pub(crate) struct PageWords { pub page: usize, pub words: Vec<SearchableWord> }

/// Why a page is left as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum LeftOut { Contents, Resources, Box, Rotation, Words }

/// One page of the update.
pub(crate) struct Placed { pub page: usize, pub id: ObjectId, pub content: ObjectId, pub resources: ObjectId, pub font_name: Vec<u8> }

/// The objects of one update, by their numbers: new ones, and the replaced page dictionaries.
pub(crate) struct Layer {
    pub objects: BTreeMap<ObjectId, Object>,
    pub pages: Vec<Placed>,
    pub left_out: Vec<(usize, LeftOut)>,
    /// The characters of the added font, in code order.
    pub characters: Vec<char>,
    pub numbers: ObjectNumbers,
}

/// What a page needs to take text, read without changing anything.
struct Slot {
    frame: PageFrame,
    /// What the page's effective resources are shared by: the object they are, or the node that writes them out
    /// directly. Nothing of them is copied until a new object is made from them.
    resources_key: Option<ResourcesKey>,
}

/// A referenced resources object and a node's own direct resources can carry the same number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ResourcesKey { Object(ObjectId), Direct(ObjectId) }

/// The deepest page tree that is walked.
const MAX_TREE_DEPTH: usize = 64;

/// The page objects in the order they are shown, only where lopdf's list and the page tree as PDFium walks it agree
/// (K32): every entry of every `/Kids` is a node with the right `/Count` or a page, no page is listed twice, and
/// lopdf passed over none. PDFium takes any entry without `/Kids` for a page; lopdf skips one without `/Type`.
pub(crate) fn pages_in_order(document: &Document) -> Result<Vec<ObjectId>, String> {
    let listed: Vec<ObjectId> = document.get_pages().into_values().collect();
    if listed.iter().collect::<HashSet<_>>().len() != listed.len() { return Err(REPEATED_PAGE.into()); }
    let root = document.catalog().ok().and_then(|catalog| catalog.get(b"Pages").ok()).and_then(|pages| pages.as_reference().ok()).ok_or(ENGINES_DISAGREE)?;
    let (mut walked, mut nodes) = (Vec::with_capacity(listed.len()), HashSet::new());
    walk(document, root, 0, &mut nodes, &mut walked)?;
    if walked != listed { return Err(ENGINES_DISAGREE.into()); }
    Ok(listed)
}

fn walk(document: &Document, id: ObjectId, depth: usize, nodes: &mut HashSet<ObjectId>, pages: &mut Vec<ObjectId>) -> Result<(), String> {
    let node = document.get_dictionary(id).map_err(|_| ENGINES_DISAGREE)?;
    let kind = node.get(b"Type").ok().and_then(|kind| kind.as_name().ok());
    if !node.has(b"Kids") {
        if kind != Some(b"Page".as_slice()) || pages.len() >= MAX_PAGES_WALKED { return Err(ENGINES_DISAGREE.into()); }
        pages.push(id);
        return Ok(());
    }
    if kind != Some(b"Pages".as_slice()) || depth >= MAX_TREE_DEPTH || !nodes.insert(id) { return Err(ENGINES_DISAGREE.into()); }
    let value = |key: &[u8]| node.get(key).ok().and_then(|value| document.dereference(value).ok()).map(|(_, value)| value);
    let kids = value(b"Kids").and_then(|kids| kids.as_array().ok()).ok_or(ENGINES_DISAGREE)?;
    let before = pages.len();
    for kid in kids { walk(document, kid.as_reference().map_err(|_| ENGINES_DISAGREE)?, depth + 1, nodes, pages)?; }
    // PDFium passes over a whole node by this number.
    if value(b"Count").and_then(|count| count.as_i64().ok()) != Some((pages.len() - before) as i64) { return Err(ENGINES_DISAGREE.into()); }
    Ok(())
}

pub(crate) fn page_frame(document: &Document, id: ObjectId) -> Result<PageFrame, LeftOut> {
    let rotation = match inherited(document, id, b"Rotate").map_err(|_| LeftOut::Rotation)? {
        None | Some(Object::Null) => 0,
        Some(value) => value.as_i64().map_err(|_| LeftOut::Rotation)?,
    };
    if rotation % 90 != 0 { return Err(LeftOut::Rotation); }
    let visible = visible_box(document, id).map_err(|_| LeftOut::Box)?;
    PageFrame::new(visible, (rotation / 90).rem_euclid(4) as i32).map_err(|_| LeftOut::Box)
}

/// A dictionary, directly or through references; `None` when the value is null.
fn dictionary_of<'a>(document: &'a Document, value: &'a Object) -> Result<Option<(Option<ObjectId>, &'a Dictionary)>, LeftOut> {
    let (id, object) = document.dereference(value).map_err(|_| LeftOut::Resources)?;
    match object {
        Object::Null => Ok(None),
        Object::Dictionary(dictionary) => Ok(Some((id, dictionary))),
        _ => Err(LeftOut::Resources),
    }
}

fn contents_of(document: &Document, id: ObjectId) -> Result<Vec<ObjectId>, LeftOut> {
    let page = document.get_dictionary(id).map_err(|_| LeftOut::Contents)?;
    crate::fill_content::content_parts(document, page).map_err(|_| LeftOut::Contents)
}

/// The page's effective resources and their `/Font`, borrowed, with what they are shared by.
type Resources<'a> = (Option<ResourcesKey>, Option<&'a Dictionary>, Option<&'a Dictionary>);

fn resources_of(document: &Document, id: ObjectId) -> Result<Resources<'_>, LeftOut> {
    let Some((holder, value)) = inherited_at(document, id, b"Resources").map_err(|_| LeftOut::Resources)? else { return Ok((None, None, None)) };
    let Some((reference, resources)) = dictionary_of(document, value)? else { return Ok((None, None, None)) };
    let key = reference.map_or(ResourcesKey::Direct(holder), ResourcesKey::Object);
    let fonts = match resources.get(b"Font") {
        Ok(value) => dictionary_of(document, value)?.map(|(_, found)| found),
        Err(_) => None,
    };
    Ok((Some(key), Some(resources), fonts))
}

fn survey(document: &Document, id: ObjectId) -> Result<Slot, LeftOut> {
    let frame = page_frame(document, id)?;
    contents_of(document, id)?;
    let (resources_key, ..) = resources_of(document, id)?;
    Ok(Slot { frame, resources_key })
}

/// An upper estimate of what an object takes in the file.
fn written_size(object: &Object) -> usize {
    let entries = |dictionary: &Dictionary| dictionary.iter().map(|(key, value)| key.len() * 3 + 2 + written_size(value)).sum::<usize>() + 4;
    match object {
        Object::String(text, _) => text.len() * 2 + 2,
        Object::Name(name) => name.len() * 3 + 2,
        Object::Array(values) => values.iter().map(|value| written_size(value) + 1).sum::<usize>() + 2,
        Object::Dictionary(dictionary) => entries(dictionary),
        Object::Stream(stream) => entries(&stream.dict) + stream.content.len() + 20,
        _ => 24,
    }
}

/// Plans the update that puts `words` on their pages. `engine_sizes` is the shown size of every page as PDFium has
/// it. `document` comes back with its objects unchanged; only its object counter has moved.
pub(crate) fn plan(document: &mut Document, engine_sizes: &[(f32, f32)], words: &[PageWords]) -> Result<Layer, String> {
    plan_limited(document, engine_sizes, words, MAX_ADDED_BYTES)
}

fn plan_limited(document: &mut Document, engine_sizes: &[(f32, f32)], words: &[PageWords], limit: usize) -> Result<Layer, String> {
    let ids = pages_in_order(document)?;
    if ids.len() != engine_sizes.len() { return Err(ENGINES_DISAGREE.into()); }
    for (id, (width, height)) in ids.iter().zip(engine_sizes) {
        // A page whose boxes this reader does not accept gets no text, so there is nothing to compare for it.
        let Ok(frame) = page_frame(document, *id) else { continue };
        let shown = frame.displayed_size();
        if (shown.0 - f64::from(*width)).abs() > SIZE_TOLERANCE || (shown.1 - f64::from(*height)).abs() > SIZE_TOLERANCE { return Err(ENGINES_DISAGREE.into()); }
    }

    let numbers = crate::object_numbers::reserve(document);
    let mut slots = Vec::new();
    let mut left_out = Vec::new();
    let mut seen = HashSet::new();
    for entry in words {
        let id = *ids.get(entry.page).ok_or("A recognised page is outside the document.")?;
        if !seen.insert(entry.page) { return Err("A page was recognised twice.".into()); }
        if entry.words.is_empty() { continue; }
        match survey(document, id) {
            Ok(slot) => {
                let (width, height) = slot.frame.displayed_size();
                if entry.words.iter().all(|word| validate_word(word, width, height, entry.page + 1).is_ok()) { slots.push((entry, id, slot)); }
                else { left_out.push((entry.page, LeftOut::Words)); }
            }
            Err(reason) => left_out.push((entry.page, reason)),
        }
    }
    if slots.is_empty() {
        return Ok(Layer { objects: BTreeMap::new(), pages: Vec::new(), left_out, characters: Vec::new(), numbers });
    }

    let characters = CharacterIds::from_pages(slots.iter().map(|(entry, ..)| entry.words.as_slice()))?;
    let before = document.max_id;
    let font = add_invisible_font(document, &characters)?;
    let mut objects = BTreeMap::new();
    for number in before + 1..=document.max_id {
        if let Some(object) = document.objects.remove(&(number, 0)) { objects.insert((number, 0), object); }
    }
    let mut size = objects.values().map(written_size).sum::<usize>();

    let mut shared: HashMap<ResourcesKey, (ObjectId, Vec<u8>)> = HashMap::new();
    let mut pages = Vec::with_capacity(slots.len());
    for (entry, id, slot) in slots {
        let (resources, name) = match slot.resources_key.and_then(|key| shared.get(&key)) {
            Some(found) => found.clone(),
            None => {
                // Read again, and copied only here: once for all the pages that share them.
                let (_, resources, fonts) = resources_of(document, id).map_err(|_| "The page's resources could not be read.")?;
                let (mut resources, mut fonts) = (resources.cloned().unwrap_or_default(), fonts.cloned().unwrap_or_default());
                let name = (0..).map(|number| format!("{FONT_PREFIX}{number}").into_bytes()).find(|name| !fonts.has(name)).ok_or("No font name is free.")?;
                fonts.set(name.clone(), font);
                resources.set("Font", fonts);
                let new = document.new_object_id();
                let object = Object::Dictionary(resources);
                size = size.saturating_add(written_size(&object));
                objects.insert(new, object);
                if let Some(key) = slot.resources_key { shared.insert(key, (new, name.clone())); }
                (new, name)
            }
        };

        let (_, height) = slot.frame.displayed_size();
        let text_name = std::str::from_utf8(&name).map_err(|_| "No font name is free.")?;
        let text = page_text_content(&entry.words, height, text_name, |character| characters.id(character))?;
        let [a, b, c, d, e, f] = slot.frame.content_matrix();
        let mut stream = Stream::new(dictionary! {}, format!("q\n{a} {b} {c} {d} {e} {f} cm\n{text}Q\n").into_bytes());
        stream.compress().map_err(|error| format!("searchable text compression failed: {error}"))?;
        let content = document.new_object_id();

        let mut page = document.get_dictionary(id).map_err(|error| error.to_string())?.clone();
        let originals = contents_of(document, id).map_err(|_| "The page's content could not be read.")?;
        let contents: Vec<Object> = std::iter::once(content).chain(originals).map(Object::Reference).collect();
        page.set("Contents", contents);
        page.set("Resources", resources);

        let (stream, page) = (Object::Stream(stream), Object::Dictionary(page));
        size = size.saturating_add(written_size(&stream)).saturating_add(written_size(&page));
        if size > limit { return Err(TOO_MUCH.into()); }
        objects.insert(content, stream);
        objects.insert(id, page);
        pages.push(Placed { page: entry.page, id, content, resources, font_name: name });
    }
    numbers.check(document)?;
    Ok(Layer { objects, pages, left_out, characters: characters.characters, numbers })
}

#[cfg(test)]
#[path = "searchable_layer_tests.rs"]
pub(crate) mod tests;
