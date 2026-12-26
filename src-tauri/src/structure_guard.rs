//! Keeps a tagged PDF's accessibility tags whole (SM7 tagged-comments ruling, conditions 3 to 7, 14 and 15).
//!
//! `Expected` is what a copy must have. It is taken from the loaded source before the plan is written into it, and
//! `Expected::check_copy` loads the finished copy from its bytes and compares, before the copy is handed on. lopdf
//! keeps object numbers, so an object is compared with the one that has its number. "The same" means the same SHA-256
//! of the value in one fixed form (`Fingerprint`): equal in value, where a real may be written as a whole number and a
//! string in another form. Keeping digests instead of the objects means source and copy are never in memory together.
//! The walk covers everything the source's catalog and `/Info` reach, not only the tag tree, and stops at pages,
//! annotations and bookmarks. Those are compared one by one, because the plan may change them:
//! - page: `/Rotate` and `/CropBox` have the planned values, `/Annots` differs only by the app's own annotations, and
//!   a page with placed marks has them around its own content; every other key is the same;
//! - annotation: the same, or for a planned target only the keys its patch may write differ;
//! - bookmark: with pending bookmark edits, only its place, title and page-number destination differ;
//! - catalog: `/Outlines` and `/PageLabels` differ only when the plan rewrites them.
//!
//! A reference to a missing object must still find nothing in the copy, and no new object carries a tag number.
//! The tags are never read for their meaning, so a malformed tree is compared like any other value.
//!
//! `TagLinks` answers the other question: whether tags depend on the look of another app's shape or text box, which a
//! new style or text would replace. Both walks are iterative across objects, visit each once and stop at fixed limits.
//! Past a limit the save or the restyle is refused. Every refusal is fixed text: nothing from the file reaches a message
//! or a log.

use crate::{annotation_freetext_patch::FreeTextStyle, annotation_freetext_plan::TextBoxPatch, annotation_shape_plan::ShapePatch, editor::{inherited, CropBox, PageSpec}, outline_edit::Entry};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use sha2::{Digest as _, Sha256};
use std::{cell::{Cell, OnceCell, RefCell}, collections::{HashMap, HashSet}};

/// The open-time object limit.
const MAX_OBJECTS: usize = 1_000_000;
const MAX_VALUES: usize = 10_000_000;
/// Objects one shape's appearance may reach before its restyle is refused.
const MAX_APPEARANCE_OBJECTS: usize = 1_024;

pub(crate) const CHANGED: &str = "The copy would not have kept this PDF's accessibility tags as they are, so it was not saved. Nothing was written.";
pub(crate) const TOO_LARGE: &str = "This PDF is too large for the app to check that a copy keeps its accessibility tags, so it was not saved. Nothing was written.";
pub(crate) const TAGGED_LOOK: &str = "This shape's look is linked to the PDF's accessibility tags, so the app does not restyle it.";
pub(crate) const UNCHECKED_LOOK: &str = "The app could not finish checking this shape's look against the PDF's accessibility tags, so it does not restyle it.";

pub(crate) const TAGGED_TEXT_BOX: &str = "This text box's look is linked to the PDF's accessibility tags, so the app does not change its text or colours.";
pub(crate) const UNCHECKED_TEXT_BOX: &str = "The app could not finish checking this text box's look against the PDF's accessibility tags, so it does not change its text or colours.";

pub(crate) fn is_tagged(document: &Document) -> bool { document.catalog().is_ok_and(|catalog| catalog.has(b"StructTreeRoot")) }

/// What the plan may change in the copy. `plan` lists every source page in order: page operations are refused on
/// tagged files.
pub(crate) struct Planned<'a> {
    pub plan: &'a [PageSpec],
    /// The plan changes the app's annotations or patches another app's shapes or text boxes.
    pub annotated: bool,
    /// Pending bookmark edits.
    pub outline: Option<&'a [Entry]>,
    /// Pending page-label edits.
    pub labels: bool,
}

/// Why a copy is refused. The label says where, for tests and counts; it is never shown or logged.
#[derive(Debug, PartialEq)]
pub(crate) enum Fault { Changed(&'static str), TooLarge }

impl Fault {
    pub(crate) fn text(&self) -> &'static str { match self { Self::Changed(_) => CHANGED, Self::TooLarge => TOO_LARGE } }
}

/// What one check visited.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Visited { pub objects: usize, pub values: usize }

type Checked<T> = Result<T, Fault>;

const NULL: &Object = &Object::Null;
fn object(document: &Document, id: ObjectId) -> &Object { document.objects.get(&id).unwrap_or(NULL) }
fn value<'a>(dict: &'a Dictionary, key: &[u8]) -> &'a Object { dict.get(key).unwrap_or(NULL) }

type Digest = [u8; 32];

/// SHA-256 of a value in one fixed form: equal digests mean values that are the same as defined above. Dictionary keys
/// are in order, a null entry is left out as a missing one, and every part has its kind and length in front.
#[derive(Default)]
struct Fingerprint { hasher: Sha256, buffer: Vec<u8> }

impl Fingerprint {
    /// `free` keys of a dictionary are left out; so is a stream's `/Length`, which the writer sets.
    fn of(&mut self, value: &Object, free: &[&[u8]]) -> Digest {
        match value { Object::Dictionary(dict) => self.dictionary(b'd', dict, free), value => self.value(value) }
        self.flush();
        self.hasher.finalize_reset().into()
    }

    fn value(&mut self, value: &Object) {
        match value {
            Object::Null => self.put(b"n"),
            Object::Boolean(value) => self.put(&[b'b', u8::from(*value)]),
            Object::Integer(value) => self.integer(*value),
            Object::Real(value) => match written_as_integer(*value) { Some(value) => self.integer(value), None => { self.put(b"f"); self.put(&value.to_bits().to_le_bytes()); } },
            Object::Name(name) => self.text(b'/', name),
            Object::String(text, _) => self.text(b's', text),
            Object::Array(values) => { self.length(b'a', values.len()); for value in values { self.value(value); } }
            Object::Dictionary(dict) => self.dictionary(b'd', dict, &[]),
            Object::Stream(stream) => { self.dictionary(b't', &stream.dict, &[b"Length"]); self.text(b'c', &stream.content); }
            Object::Reference((number, generation)) => { self.put(b"r"); self.put(&number.to_le_bytes()); self.put(&generation.to_le_bytes()); }
        }
    }

    fn dictionary(&mut self, kind: u8, dict: &Dictionary, free: &[&[u8]]) {
        let mut entries: Vec<(&[u8], &Object)> = dict.iter().map(|(key, value)| (key.as_slice(), value)).filter(|(key, value)| !matches!(value, Object::Null) && !free.contains(key)).collect();
        entries.sort_unstable_by_key(|(key, _)| *key);
        self.length(kind, entries.len());
        for (key, value) in entries { self.text(b'k', key); self.value(value); }
    }

    fn integer(&mut self, value: i64) { self.put(b"i"); self.put(&value.to_le_bytes()); }
    fn length(&mut self, kind: u8, length: usize) { self.put(&[kind]); self.put(&(length as u64).to_le_bytes()); }
    fn text(&mut self, kind: u8, bytes: &[u8]) { self.length(kind, bytes.len()); self.put(bytes); }
    fn put(&mut self, bytes: &[u8]) {
        const BLOCK: usize = 1 << 16;
        if self.buffer.len() + bytes.len() > BLOCK { self.flush(); }
        if bytes.len() > BLOCK { self.hasher.update(bytes); } else { self.buffer.extend_from_slice(bytes); }
    }
    fn flush(&mut self) { self.hasher.update(&self.buffer); self.buffer.clear(); }
}

/// The whole number a real is written as, if it is: lopdf writes `5.0` as `5`, which loads as an integer.
fn written_as_integer(value: f32) -> Option<i64> {
    if value.fract() != 0.0 { return None; }
    if value.abs() < 16_777_216.0 { Some(value as i64) } else { value.to_string().parse().ok() }
}

fn digest(value: &Object, free: &[&[u8]]) -> Digest { Fingerprint::default().of(value, free) }
fn dictionary_digest(dict: &Dictionary, free: &[&[u8]]) -> Digest { let mut print = Fingerprint::default(); print.dictionary(b'd', dict, free); print.flush(); print.hasher.finalize().into() }

/// Runs `work` over parts of `items` on this thread and a few more. If one cannot be started, the others do its share.
fn in_parts<T: Sync, R: Send>(items: &[T], work: impl Fn(&[T]) -> R + Sync) -> Vec<R> {
    let threads = if items.len() < 256 { 1 } else { std::thread::available_parallelism().map_or(1, usize::from).min(8) };
    if threads == 1 { return vec![work(items)]; }
    // Small parts, so that a few large streams do not leave one thread with all the work.
    let parts: Vec<&[T]> = items.chunks(items.len().div_ceil(threads * 16)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let run = || { let mut done = Vec::new(); while let Some(part) = parts.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) { done.push(work(part)); } done };
    std::thread::scope(|scope| {
        let workers: Vec<_> = (1..threads).filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, &run).ok()).collect();
        let mut done = run();
        for worker in workers { done.extend(worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))); }
        done
    })
}

/// Walks what the source's values refer to: each object once, without the ones compared on their own.
struct Walk<'a> {
    source: &'a Document,
    apart: HashSet<ObjectId>,
    /// The objects of `apart` something refers to: they must be there, or be missing, in the copy too.
    met: HashSet<ObjectId>,
    seen: HashSet<ObjectId>,
    order: Vec<ObjectId>,
    visited: Visited,
    limits: Visited,
}

impl Walk<'_> {
    fn value(&mut self, value: &Object) -> Checked<()> {
        self.visited.values += 1;
        if self.visited.values > self.limits.values { return Err(Fault::TooLarge); }
        match value {
            Object::Reference(id) if self.apart.contains(id) => { self.met.insert(*id); }
            Object::Reference(id) => if self.seen.insert(*id) { self.visit()?; self.order.push(*id); },
            Object::Array(values) => for value in values { self.value(value)?; },
            Object::Dictionary(dict) => self.dictionary(dict, &[])?,
            Object::Stream(stream) => self.dictionary(&stream.dict, &[b"Length"])?,
            _ => {}
        }
        Ok(())
    }

    fn dictionary(&mut self, dict: &Dictionary, free: &[&[u8]]) -> Checked<()> {
        for (key, value) in dict { if !free.contains(&key.as_slice()) { self.value(value)?; } }
        Ok(())
    }

    fn visit(&mut self) -> Checked<()> {
        self.visited.objects += 1;
        if self.visited.objects > self.limits.objects { return Err(Fault::TooLarge); }
        Ok(())
    }

    /// Walks to the end and takes the digest of every object met.
    fn finish(&mut self) -> Checked<Vec<(ObjectId, Digest)>> {
        let mut next = 0;
        while let Some(id) = self.order.get(next).copied() { let source = self.source; self.value(object(source, id))?; next += 1; }
        let source = self.source;
        Ok(in_parts(&self.order, |part| { let mut print = Fingerprint::default(); part.iter().map(|id| (*id, print.of(object(source, *id), &[]))).collect::<Vec<_>>() }).concat())
    }
}

/// The annotation list of a page, and the object that holds it, at the end of any chain of references.
fn list<'a>(document: &'a Document, page: &'a Dictionary) -> (Option<ObjectId>, &'a [Object]) {
    page.get(b"Annots").ok().and_then(|value| document.dereference(value).ok()).and_then(|(id, value)| Some((id, value.as_array().ok()?.as_slice()))).unwrap_or((None, &[]))
}
fn entries<'a>(document: &'a Document, page: &'a Dictionary) -> &'a [Object] { list(document, page).1 }

/// Goes through the annotation lists of pages. Pages may share a list, so each is given once, and its entries count
/// as values.
#[derive(Default)]
struct Lists { given: HashSet<ObjectId>, values: usize }

impl Lists {
    /// The entries of the page's list if no page before it had the same one, or `None` past the limit.
    fn next<'a>(&mut self, document: &'a Document, page: &'a Dictionary, max_values: usize) -> Option<&'a [Object]> {
        let (holder, entries) = list(document, page);
        if holder.is_some_and(|id| !self.given.insert(id)) { return Some(&[]); }
        self.values += entries.len();
        (self.values <= max_values).then_some(entries)
    }
}

/// A dictionary of the source and the keys the plan may change in it.
struct Kept { id: ObjectId, free: Vec<&'static [u8]>, digest: Digest, place: &'static str }

impl Kept {
    fn new(id: ObjectId, dict: &Dictionary, free: Vec<&'static [u8]>, place: &'static str) -> Self { Self { id, digest: dictionary_digest(dict, &free), free, place } }
    fn check(&self, copy: &Document) -> Checked<()> { if digest(object(copy, self.id), &self.free) == self.digest { Ok(()) } else { Err(Fault::Changed(self.place)) } }
}

/// What the plan does to one page. The page is taken apart field by field, so a new kind of edit does not compile
/// until what it may change in a tagged file is decided here.
struct PageEdits<'a> { source: usize, turns: i32, crop: Option<CropBox>, annotated: bool, marked: bool, shapes: &'a [ShapePatch], text_boxes: &'a [TextBoxPatch] }

impl<'a> PageEdits<'a> {
    /// `owned` are the app's saved annotations, or `None` when the plan changes no annotation.
    fn of(spec: &'a PageSpec, owned: Option<&crate::comments::Owned>) -> Self {
        let PageSpec { source, turns, crop, notes, drawings, shapes, shape_patches, text_boxes, text_patches, fills } = spec;
        let annotated = owned.is_some_and(|owned| *notes != owned.notes[*source] || *drawings != owned.drawings[*source] || !shapes.is_empty() || !shape_patches.is_empty() || !text_boxes.is_empty() || !text_patches.is_empty());
        Self { source: *source, turns: *turns, crop: *crop, annotated, marked: !fills.is_empty(), shapes: shape_patches, text_boxes: text_patches }
    }
}

struct KeptPage { page: Kept, rotation: i64, crop: Digest, theirs: Option<Vec<Digest>>, marks: Option<KeptContent> }

/// What a page with placed marks had: its content streams, its resources and its forms.
struct KeptContent { parts: Vec<ObjectId>, resources: Digest, forms: Digest, names: HashSet<Vec<u8>> }

/// Everything a copy of a tagged source must have, taken from the loaded source before the plan is written into it.
/// It holds digests, not the source's objects, so the source and its copy are never in memory together.
pub(crate) struct Expected {
    /// Every object number of the source: any other in the copy is new.
    ids: Vec<ObjectId>,
    root: Kept,
    information: Digest,
    pages: Vec<KeptPage>,
    /// Another app's annotations, and bookmarks.
    listed: Vec<Kept>,
    /// For a restyled shape, its `/BS` outside `/W`.
    borders: Vec<(ObjectId, Digest)>,
    objects: Vec<(ObjectId, Digest)>,
    /// Pages, annotations and bookmarks something refers to, and whether the source has them.
    met: Vec<(ObjectId, bool)>,
    visited: Visited,
}

const PAGE_LIST: Fault = Fault::Changed("page list");
const CATALOG: Fault = Fault::Changed("catalog");
const PAGE: Fault = Fault::Changed("page");
const MARKED: Fault = Fault::Changed("marked page");

/// The keys a change to another app's text box may write (`annotation_freetext_patch`). A box without a callout line or
/// rich text never gets one.
fn text_box_keys(patch: &TextBoxPatch, before: &Dictionary) -> Vec<&'static [u8]> {
    let TextBoxPatch { object: _, before: _, source_text: _, dx: _, dy: _, style: FreeTextStyle { fill, text_colour }, text, modified: _ } = patch;
    let mut keys: Vec<&'static [u8]> = vec![b"M"];
    if patch.moves() { keys.push(b"Rect"); if before.has(b"CL") { keys.push(b"CL"); } }
    if patch.redraws() { keys.extend([b"AP".as_slice(), b"AS"]); }
    if fill.is_some() { keys.push(b"C"); }
    if text_colour.is_some() { keys.push(b"DA"); }
    if text.is_some() { keys.push(b"Contents"); if before.has(b"RC") { keys.push(b"RC"); } }
    keys
}

fn border(document: &Document, shape: &Dictionary) -> Digest {
    let style = document.dereference(value(shape, b"BS")).ok().and_then(|(_, style)| style.as_dict().ok().cloned()).unwrap_or_else(|| dictionary! { "Type" => "Border", "S" => "S" });
    dictionary_digest(&style, &[b"W"])
}

impl Expected {
    pub(crate) fn of(source: &Document, planned: &Planned) -> Result<Self, String> { Self::within(source, planned, Visited { objects: MAX_OBJECTS, values: MAX_VALUES }).map_err(|fault| fault.text().into()) }

    fn within(source: &Document, planned: &Planned, limits: Visited) -> Checked<Self> {
        let pages: Vec<ObjectId> = source.get_pages().into_values().collect();
        if planned.plan.len() != pages.len() || planned.plan.iter().enumerate().any(|(index, spec)| spec.source != index) { return Err(PAGE_LIST); }
        let root = source.trailer.get(b"Root").and_then(Object::as_reference).map_err(|_| CATALOG)?;
        let Object::Dictionary(catalog) = object(source, root) else { return Err(CATALOG) };

        // The annotations the plan may replace (the app's own, on pages whose list it changes) and patch.
        let owned = if planned.annotated { Some(crate::comments::read_owned(source).map_err(|_| Fault::Changed("annotations"))?) } else { None };
        let own: HashSet<ObjectId> = owned.iter().flat_map(|owned| owned.app.keys().chain(owned.popups.values())).copied().collect();
        let edits: Vec<PageEdits> = planned.plan.iter().map(|spec| PageEdits::of(spec, owned.as_ref())).collect();
        let patches: HashMap<ObjectId, &ShapePatch> = edits.iter().flat_map(|page| page.shapes).map(|patch| (patch.object, patch)).collect();
        let text_patches: HashMap<ObjectId, &TextBoxPatch> = edits.iter().flat_map(|page| page.text_boxes).map(|patch| (patch.object, patch)).collect();
        let exact = if patches.is_empty() { HashMap::new() } else { crate::annotation_shape_owned::exact_app_shapes(source).map_err(|_| Fault::Changed("annotations"))?.shapes };

        let page_ids: HashSet<ObjectId> = pages.iter().copied().collect();
        let mut annotations: Vec<ObjectId> = Vec::new();
        let mut apart = page_ids.clone();
        apart.insert(root);
        let mut lists = Lists::default();
        for (edit, page) in edits.iter().zip(&pages) {
            let Object::Dictionary(page) = object(source, *page) else { return Err(PAGE) };
            for entry in lists.next(source, page, limits.values).ok_or(Fault::TooLarge)? {
                let Object::Reference(id) = entry else { continue };
                if apart.insert(*id) && !(edit.annotated && own.contains(id)) { annotations.push(*id); }
            }
        }
        let bookmarks: Vec<(ObjectId, &Entry)> = planned.outline.into_iter().flatten().filter_map(|entry| Some((entry.origin?, entry))).collect();
        apart.extend(bookmarks.iter().map(|(id, _)| *id));
        let mut walk = Walk { source, apart, met: HashSet::new(), seen: HashSet::new(), order: Vec::new(), visited: Visited { objects: 0, values: lists.values }, limits };

        let mut free: Vec<&'static [u8]> = Vec::new();
        if planned.outline.is_some() { free.push(b"Outlines"); }
        if planned.labels { free.push(b"PageLabels"); }
        walk.dictionary(catalog, &free)?;
        let root = Kept::new(root, catalog, free, "catalog");
        let information = value(&source.trailer, b"Info");
        walk.value(information)?;

        let mut kept_pages = Vec::with_capacity(pages.len());
        for (edit, id) in edits.iter().zip(&pages) {
            walk.visit()?;
            let Object::Dictionary(page) = object(source, *id) else { return Err(PAGE) };
            let mut free: Vec<&'static [u8]> = vec![b"Rotate", b"CropBox"];
            if edit.annotated { free.push(b"Annots"); }
            if edit.marked { free.extend([b"Contents".as_slice(), b"Resources"]); }
            walk.dictionary(page, &free)?;
            let turned = inherited(source, *id, b"Rotate").ok().flatten().map_or(Some(0), |value| value.as_i64().ok()).ok_or(Fault::Changed("page rotation"))?;
            let crop = edit.crop.map(|crop| Object::Array([crop.left, crop.bottom, crop.right, crop.top].into_iter().map(Object::Real).collect()));
            let crop = crop.as_ref().unwrap_or(value(page, b"CropBox"));
            walk.value(crop)?;
            let theirs = if edit.annotated {
                let theirs = entries(source, page).iter().filter(|entry| !matches!(entry, Object::Reference(id) if own.contains(id)));
                Some(theirs.map(|entry| { walk.value(entry)?; Ok(digest(entry, &[])) }).collect::<Checked<_>>()?)
            } else { None };
            let marks = if edit.marked { Some(KeptContent::of(&mut walk, *id, page)?) } else { None };
            kept_pages.push(KeptPage { crop: digest(crop, &[]), page: Kept::new(*id, page, free, "page"), rotation: (turned.rem_euclid(360) + i64::from(edit.turns) * 90).rem_euclid(360), theirs, marks });
        }

        let (mut listed, mut borders) = (Vec::new(), Vec::new());
        let mut whole = Vec::new();
        for id in annotations {
            if page_ids.contains(&id) || id == root.id { continue; }
            walk.visit()?;
            let before = object(source, id);
            if let Some(patch) = text_patches.get(&id) {
                let Object::Dictionary(before) = before else { return Err(Fault::Changed("patched text box")) };
                let free = text_box_keys(patch, before);
                walk.dictionary(before, &free)?;
                listed.push(Kept::new(id, before, free, "patched text box"));
                continue;
            }
            let Some(patch) = patches.get(&id) else { walk.value(before)?; whole.push((id, digest(before, &[]))); continue };
            let Object::Dictionary(before) = before else { return Err(Fault::Changed("patched shape")) };
            let own = exact.contains_key(&id);
            let mut free: Vec<&'static [u8]> = vec![b"M"];
            // An app shape as saved is written again in full, so its rectangle and look may both change.
            if patch.moves() || own { free.extend([b"Rect".as_slice(), b"L", b"Vertices"]); }
            if patch.restyles() || own { free.extend([b"C".as_slice(), b"IC", b"LE", b"BS", b"AP", b"AS"]); }
            if own { free.push(b"RD"); }
            walk.dictionary(before, &free)?;
            if patch.restyles() && !own {
                if let Ok((_, Object::Dictionary(style))) = source.dereference(value(before, b"BS")) { walk.dictionary(style, &[b"W"])?; }
                borders.push((id, border(source, before)));
            }
            listed.push(Kept::new(id, before, free, "patched shape"));
        }
        for (id, entry) in bookmarks {
            // A bookmark whose page is unknown stays; one the user deleted is not in the list.
            walk.visit()?;
            let Object::Dictionary(before) = object(source, id) else { return Err(Fault::Changed("bookmark")) };
            let mut expected = before.clone();
            if let Some(page) = entry.source_page.and_then(|page| pages.get(page)) { crate::outline_edit::retarget_page_number(source, &mut expected, *page, pages.len()); }
            let mut free: Vec<&'static [u8]> = vec![b"Parent", b"First", b"Last", b"Prev", b"Next", b"Count"];
            if entry.renamed { free.push(b"Title"); }
            walk.dictionary(&expected, &free)?;
            listed.push(Kept::new(id, &expected, free, "bookmark"));
        }
        let mut objects = walk.finish()?;
        objects.append(&mut whole);
        let met = walk.met.iter().map(|id| (*id, source.objects.contains_key(id))).collect();
        Ok(Self { ids: source.objects.keys().copied().collect(), root, information: digest(information, &[]), pages: kept_pages, listed, borders, objects, met, visited: walk.visited })
    }

    /// Loads the finished copy and checks it. Callers hand it on only when this passes.
    pub(crate) fn check_copy(&self, bytes: &[u8]) -> Result<(), String> {
        let copy = crate::pdf_load::load(bytes).map_err(|_| CHANGED)?;
        self.check(&copy).map_err(|fault| fault.text().into())
    }

    fn is_new(&self, copy: &Document, id: &ObjectId) -> bool { self.ids.binary_search(id).is_err() && copy.objects.contains_key(id) }

    fn check(&self, copy: &Document) -> Checked<()> {
        if copy.get_pages().into_values().ne(self.pages.iter().map(|page| page.page.id)) { return Err(PAGE_LIST); }
        if copy.trailer.get(b"Root").and_then(Object::as_reference).ok() != Some(self.root.id) { return Err(CATALOG); }
        self.root.check(copy)?;
        if digest(value(&copy.trailer, b"Info"), &[]) != self.information { return Err(Fault::Changed("document information")); }
        let mut fresh: Vec<ObjectId> = Vec::new();
        for kept in &self.pages { self.check_page(copy, kept, &mut fresh)?; }
        for kept in &self.listed { kept.check(copy)?; }
        for (id, before) in &self.borders { if object(copy, *id).as_dict().map(|after| border(copy, after)).ok() != Some(*before) { return Err(Fault::Changed("patched shape")); } }
        if self.met.iter().any(|(id, there)| copy.objects.contains_key(id) != *there) { return Err(Fault::Changed("object")); }
        if !in_parts(&self.objects, |part| { let mut print = Fingerprint::default(); part.iter().all(|(id, before)| print.of(object(copy, *id), &[]) == *before) }).into_iter().all(|same| same) { return Err(Fault::Changed("object")); }
        self.check_new_objects(copy, fresh)
    }

    fn check_page(&self, copy: &Document, kept: &KeptPage, fresh: &mut Vec<ObjectId>) -> Checked<()> {
        let Object::Dictionary(after) = object(copy, kept.page.id) else { return Err(PAGE) };
        kept.page.check(copy)?;
        if !matches!(value(after, b"Rotate"), Object::Integer(rotation) if *rotation == kept.rotation) { return Err(Fault::Changed("page rotation")); }
        if digest(value(after, b"CropBox"), &[]) != kept.crop { return Err(Fault::Changed("page crop")); }
        if let Some(theirs) = &kept.theirs {
            let (new, still): (Vec<&Object>, Vec<&Object>) = entries(copy, after).iter().partition(|entry| matches!(entry, Object::Reference(id) if self.is_new(copy, id)));
            if still.len() != theirs.len() || still.iter().zip(theirs).any(|(after, before)| digest(after, &[]) != *before) { return Err(Fault::Changed("annotation list")); }
            fresh.extend(new.into_iter().filter_map(|entry| entry.as_reference().ok()));
        }
        if let Some(marks) = &kept.marks { self.check_content(copy, marks, after)?; }
        Ok(())
    }

    /// A page with placed marks: its content is the page's own streams, in order, between two new ones, and its
    /// resources are its own plus one new form.
    fn check_content(&self, copy: &Document, kept: &KeptContent, after: &Dictionary) -> Checked<()> {
        let is_new = |entry: &Object| matches!(entry, Object::Reference(id) if self.is_new(copy, id));
        let Object::Array(contents) = value(after, b"Contents") else { return Err(MARKED) };
        let [open, own @ .., close] = contents.as_slice() else { return Err(MARKED) };
        if !is_new(open) || !is_new(close) || own.len() != kept.parts.len() || own.iter().zip(&kept.parts).any(|(own, part)| !matches!(own, Object::Reference(id) if id == part)) { return Err(MARKED); }
        let Object::Dictionary(resources) = value(after, b"Resources") else { return Err(MARKED) };
        if dictionary_digest(resources, &[b"XObject"]) != kept.resources { return Err(MARKED); }
        let Object::Dictionary(forms) = value(resources, b"XObject") else { return Err(MARKED) };
        let added: Vec<&[u8]> = forms.iter().filter(|(key, _)| !kept.names.contains(*key)).map(|(key, _)| key.as_slice()).collect();
        let [name] = added.as_slice() else { return Err(MARKED) };
        if is_new(value(forms, name)) && dictionary_digest(forms, &added) == kept.forms { Ok(()) } else { Err(MARKED) }
    }

    /// Condition 6: only a page's `/Annots` leads from an object of the source to a new annotation (`fresh`), its popup
    /// or its appearance. No new object has a tag number, which would claim a place in the tag tree.
    fn check_new_objects(&self, copy: &Document, mut fresh: Vec<ObjectId>) -> Checked<()> {
        const NEW: Fault = Fault::Changed("new object");
        let is_new = |id: &ObjectId| self.is_new(copy, id);
        if copy.objects.iter().any(|(id, value)| dict_of(value).is_some_and(|dict| dict.has(b"StructParent") || dict.has(b"StructParents")) && is_new(id)) { return Err(NEW); }
        let mut new: HashSet<ObjectId> = HashSet::new();
        while let Some(id) = fresh.pop() { if new.insert(id) { each_reference(object(copy, id), &mut |id| if is_new(&id) { fresh.push(id); }); } }
        if new.is_empty() { return Ok(()); }
        let pages: HashSet<ObjectId> = self.pages.iter().map(|page| page.page.id).collect();
        let mut leads = false;
        for (id, value) in copy.objects.iter().filter(|(id, _)| !is_new(id)) {
            let mut visit = |id: ObjectId| leads |= new.contains(&id);
            match value {
                Object::Dictionary(page) if pages.contains(id) => for (key, value) in page { if key != b"Annots" { each_reference(value, &mut visit); } },
                value => each_reference(value, &mut visit),
            }
        }
        if leads { Err(NEW) } else { Ok(()) }
    }
}

impl KeptContent {
    fn of(walk: &mut Walk, id: ObjectId, page: &Dictionary) -> Checked<Self> {
        let source = walk.source;
        let parts = crate::fill_content::read_page(source, page, &mut crate::fill_content::Work::new()).map_err(|_| MARKED)?.parts;
        for part in &parts { walk.value(&Object::Reference(*part))?; }
        let resources = match inherited(source, id, b"Resources") { Ok(Some(Object::Dictionary(resources))) => resources, Ok(None | Some(Object::Null)) => Dictionary::new(), _ => return Err(MARKED) };
        walk.dictionary(&resources, &[b"XObject"])?;
        let forms = match source.dereference(value(&resources, b"XObject")) { Ok((_, Object::Dictionary(forms))) => forms.clone(), Ok((_, Object::Null)) => Dictionary::new(), _ => return Err(MARKED) };
        walk.dictionary(&forms, &[])?;
        Ok(Self { parts, resources: dictionary_digest(&resources, &[b"XObject"]), forms: dictionary_digest(&forms, &[]), names: forms.iter().map(|(key, _)| key.clone()).collect() })
    }
}

fn each_reference(value: &Object, visit: &mut impl FnMut(ObjectId)) {
    match value {
        Object::Reference(id) => visit(*id),
        Object::Array(values) => for value in values { each_reference(value, visit); },
        Object::Dictionary(dict) => for (_, value) in dict { each_reference(value, visit); },
        Object::Stream(stream) => for (_, value) in &stream.dict { each_reference(value, visit); },
        _ => {}
    }
}
fn dict_of(value: &Object) -> Option<&Dictionary> { match value { Object::Dictionary(dict) => Some(dict), Object::Stream(stream) => Some(&stream.dict), _ => None } }

#[derive(Clone, Copy, Debug)]
enum Look { Clean(usize), Tagged, Unchecked }

/// Why a look may not be replaced.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Linked { Tagged, Unchecked }

/// Whether tags depend on what the `/AP` of a shape or text box reaches. The tag tree's references are collected once,
/// when the first one needs them, and each appearance is checked once however many annotations share it.
#[derive(Debug, Default)]
pub(crate) struct TagLinks { tagged: bool, tree: OnceCell<Option<HashSet<ObjectId>>>, looks: RefCell<HashMap<ObjectId, Look>>, values: Cell<usize> }

impl TagLinks {
    pub(crate) fn of(document: &Document) -> Self { Self { tagged: is_tagged(document), ..Self::default() } }

    /// Why a shape may not be restyled (`linked`).
    pub(crate) fn restyle_refusal(&self, document: &Document, shape: &Dictionary) -> Option<&'static str> { self.linked(document, shape).map(|linked| match linked { Linked::Tagged => TAGGED_LOOK, Linked::Unchecked => UNCHECKED_LOOK }) }
    /// Why the text and colours of a text box may not be changed (`linked`).
    pub(crate) fn redraw_refusal(&self, document: &Document, text_box: &Dictionary) -> Option<&'static str> { self.linked(document, text_box).map(|linked| match linked { Linked::Tagged => TAGGED_TEXT_BOX, Linked::Unchecked => UNCHECKED_TEXT_BOX }) }

    /// Why the appearance of `annotation` may not be replaced (condition 7): something `/AP` reaches has a tag number,
    /// or the tag tree refers to it, or that could not be checked within the limits. `document` is the one given to `of`.
    fn linked(&self, document: &Document, annotation: &Dictionary) -> Option<Linked> {
        if !self.tagged { return None; }
        let Ok(appearance) = annotation.get(b"AP") else { return None };
        if self.values.get() > MAX_VALUES { return Some(Linked::Unchecked); }
        let Some(tree) = self.tree.get_or_init(|| tree_references(document, MAX_OBJECTS, MAX_VALUES)) else { return Some(Linked::Unchecked) };
        let mut roots = Vec::new();
        if self.scan(appearance, &mut roots) { return Some(Linked::Tagged); }
        roots.sort_unstable();
        roots.dedup();
        let mut objects = 0;
        for root in roots {
            let known = self.looks.borrow().get(&root).copied();
            let look = known.unwrap_or_else(|| { let look = self.look(document, tree, root); self.looks.borrow_mut().insert(root, look); look });
            match look { Look::Clean(count) => objects += count, Look::Tagged => return Some(Linked::Tagged), Look::Unchecked => return Some(Linked::Unchecked) }
            if objects > MAX_APPEARANCE_OBJECTS { return Some(Linked::Unchecked); }
        }
        (self.values.get() > MAX_VALUES).then_some(Linked::Unchecked)
    }

    fn look(&self, document: &Document, tree: &HashSet<ObjectId>, root: ObjectId) -> Look {
        let (mut seen, mut queue) = (HashSet::from([root]), vec![root]);
        while let Some(id) = queue.pop() {
            if tree.contains(&id) { return Look::Tagged; }
            if seen.len() > MAX_APPEARANCE_OBJECTS || self.values.get() > MAX_VALUES { return Look::Unchecked; }
            let mut next = Vec::new();
            if self.scan(object(document, id), &mut next) { return Look::Tagged; }
            queue.extend(next.into_iter().filter(|id| seen.insert(*id)));
        }
        if seen.len() > MAX_APPEARANCE_OBJECTS { Look::Unchecked } else { Look::Clean(seen.len()) }
    }

    /// Whether a dictionary in `value` has a tag number. Adds the references in it to `found`.
    fn scan(&self, value: &Object, found: &mut Vec<ObjectId>) -> bool {
        self.values.set(self.values.get() + 1);
        if let Some(dict) = dict_of(value) { return dict.has(b"StructParent") || dict.has(b"StructParents") || dict.iter().any(|(_, value)| self.scan(value, found)); }
        match value {
            Object::Reference(id) => { found.push(*id); false }
            Object::Array(values) => values.iter().any(|value| self.scan(value, found)),
            _ => false,
        }
    }
}

/// Every object the tag tree refers to, or `None` past a limit. The walk does not go into a page, a listed
/// annotation, or what an element marks (`/Pg`, `/Obj`, `/Stm`): those lead out of the tree.
fn tree_references(document: &Document, max_objects: usize, max_values: usize) -> Option<HashSet<ObjectId>> {
    struct Walk { referred: HashSet<ObjectId>, entered: HashSet<ObjectId>, outside: HashSet<ObjectId>, queue: Vec<ObjectId>, values: usize, max_values: usize }
    impl Walk {
        fn value(&mut self, value: &Object, enter: bool) -> bool {
            self.values += 1;
            if self.values > self.max_values { return false; }
            if let Some(dict) = dict_of(value) { return dict.iter().all(|(key, value)| self.value(value, !matches!(key.as_slice(), b"Pg" | b"Obj" | b"Stm"))); }
            match value {
                Object::Reference(id) => { self.referred.insert(*id); if enter && !self.outside.contains(id) && self.entered.insert(*id) { self.queue.push(*id); } true }
                Object::Array(values) => values.iter().all(|value| self.value(value, enter)),
                _ => true,
            }
        }
    }
    let mut outside: HashSet<ObjectId> = document.get_pages().into_values().collect();
    let mut lists = Lists::default();
    for page in outside.iter().copied().collect::<Vec<_>>() {
        let Ok(page) = document.get_dictionary(page) else { continue };
        outside.extend(lists.next(document, page, max_values)?.iter().filter_map(|entry| entry.as_reference().ok()));
    }
    let mut walk = Walk { referred: HashSet::new(), entered: HashSet::new(), outside, queue: Vec::new(), values: lists.values, max_values };
    if !walk.value(document.catalog().ok()?.get(b"StructTreeRoot").ok()?, true) { return None; }
    while let Some(id) = walk.queue.pop() {
        if walk.entered.len() > max_objects || !walk.value(object(document, id), true) { return None; }
    }
    Some(walk.referred)
}

#[cfg(test)]
#[path = "structure_guard_tests.rs"]
pub(crate) mod tests;
