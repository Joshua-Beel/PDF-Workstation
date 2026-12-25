//! Keeps a tagged PDF's accessibility tags whole (SM7 tagged-comments ruling, conditions 3 to 7, 14 and 15).
//!
//! `check_copy` compares a finished copy with its source, both loaded from bytes, before the copy is handed on. lopdf
//! keeps object numbers, so an object is compared with the one that has its number. "The same" means equal in value:
//! a real may be written as a whole number and a string in another form. The walk covers everything the source's
//! catalog and `/Info` reach, not only the tag tree, and stops at pages, annotations and bookmarks. Those are compared
//! one by one, because the plan may change them:
//! - page: `/Rotate` and `/CropBox` have the planned values, `/Annots` differs only by the app's own annotations, and
//!   a page with placed marks has them around its own content; every other key is the same;
//! - annotation: the same, or for a planned target only the keys its patch may write differ;
//! - bookmark: with pending bookmark edits, only its place, title and page-number destination differ;
//! - catalog: `/Outlines` and `/PageLabels` differ only when the plan rewrites them.
//!
//! A reference to a missing object must still find nothing in the copy, and no new object carries a tag number.
//! The tags are never read for their meaning, so a malformed tree is compared like any other value.
//!
//! `TagLinks` answers the other question: whether tags depend on the look of another app's shape, which a restyle
//! would replace. Both walks are iterative across objects, visit each once and stop at fixed limits. Past a limit the
//! save or the restyle is refused. Every refusal is fixed text: nothing from the file reaches a message or a log.

use crate::{editor::{inherited, PageSpec}, outline_edit::Entry};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use std::{cell::{Cell, OnceCell, RefCell}, collections::{HashMap, HashSet}};

/// The open-time object limit.
const MAX_OBJECTS: usize = 1_000_000;
const MAX_VALUES: usize = 20_000_000;
/// Objects one shape's appearance may reach before its restyle is refused.
const MAX_APPEARANCE_OBJECTS: usize = 1_024;

pub(crate) const CHANGED: &str = "The copy would not have kept this PDF's accessibility tags as they are, so it was not saved. Nothing was written.";
pub(crate) const TOO_LARGE: &str = "This PDF is too large for the app to check that a copy keeps its accessibility tags, so it was not saved. Nothing was written.";
pub(crate) const TAGGED_LOOK: &str = "This shape's look is linked to the PDF's accessibility tags, so the app does not restyle it.";
pub(crate) const UNCHECKED_LOOK: &str = "The app could not finish checking this shape's look against the PDF's accessibility tags, so it does not restyle it.";

pub(crate) fn is_tagged(document: &Document) -> bool { document.catalog().is_ok_and(|catalog| catalog.has(b"StructTreeRoot")) }

/// What the plan may change in the copy. `plan` lists every source page in order: page operations are refused on
/// tagged files.
pub(crate) struct Planned<'a> {
    pub plan: &'a [PageSpec],
    /// The plan changes the app's annotations or patches another app's shapes.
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
fn number(value: &Object) -> Option<f32> { match value { Object::Integer(value) => Some(*value as f32), Object::Real(value) => Some(*value), _ => None } }

struct Comparison<'a> {
    source: &'a Document,
    copy: &'a Document,
    /// Compared on their own, never by the walk.
    apart: HashSet<ObjectId>,
    seen: HashSet<ObjectId>,
    queue: Vec<ObjectId>,
    visited: Visited,
    limits: Visited,
}

impl Comparison<'_> {
    /// Whether two values are the same. Objects both refer to are queued.
    fn same(&mut self, before: &Object, after: &Object) -> Checked<bool> {
        self.visited.values += 1;
        if self.visited.values > self.limits.values { return Err(Fault::TooLarge); }
        Ok(match (before, after) {
            (Object::Reference(before), Object::Reference(after)) => before == after && self.reach(*before)?,
            (Object::Null, Object::Null) => true,
            (Object::Boolean(before), Object::Boolean(after)) => before == after,
            (Object::Integer(before), Object::Integer(after)) => before == after,
            (Object::Integer(_) | Object::Real(_), Object::Integer(_) | Object::Real(_)) => number(before) == number(after),
            (Object::Name(before), Object::Name(after)) | (Object::String(before, _), Object::String(after, _)) => before == after,
            (Object::Array(before), Object::Array(after)) => {
                if before.len() != after.len() { return Ok(false); }
                for (before, after) in before.iter().zip(after) { if !self.same(before, after)? { return Ok(false); } }
                true
            }
            (Object::Dictionary(before), Object::Dictionary(after)) => self.same_but(before, after, &[])?,
            // The writer sets `/Length`; the data itself is compared.
            (Object::Stream(before), Object::Stream(after)) => before.content == after.content && self.same_but(&before.dict, &after.dict, &[b"Length"])?,
            _ => false,
        })
    }

    /// Whether two dictionaries are the same outside `free` keys. A null entry is a missing one.
    fn same_but(&mut self, before: &Dictionary, after: &Dictionary, free: &[&[u8]]) -> Checked<bool> {
        for (key, before) in before { if !free.contains(&key.as_slice()) && !self.same(before, value(after, key))? { return Ok(false); } }
        Ok(after.iter().all(|(key, after)| free.contains(&key.as_slice()) || before.has(key) || matches!(after, Object::Null)))
    }

    /// Queues an object, or for one compared on its own checks that it is still there.
    fn reach(&mut self, id: ObjectId) -> Checked<bool> {
        if self.apart.contains(&id) { return Ok(self.source.objects.contains_key(&id) == self.copy.objects.contains_key(&id)); }
        if self.seen.insert(id) { self.visit()?; self.queue.push(id); }
        Ok(true)
    }

    fn visit(&mut self) -> Checked<()> {
        self.visited.objects += 1;
        if self.visited.objects > self.limits.objects { return Err(Fault::TooLarge); }
        Ok(())
    }

    fn drain(&mut self) -> Checked<()> {
        while let Some(id) = self.queue.pop() {
            let (before, after) = (object(self.source, id), object(self.copy, id));
            self.expect(before, after, "object")?;
        }
        Ok(())
    }

    fn expect(&mut self, before: &Object, after: &Object, place: &'static str) -> Checked<()> {
        if self.same(before, after)? { Ok(()) } else { Err(Fault::Changed(place)) }
    }
    fn expect_but(&mut self, before: &Dictionary, after: &Dictionary, free: &[&[u8]], place: &'static str) -> Checked<()> {
        if self.same_but(before, after, free)? { Ok(()) } else { Err(Fault::Changed(place)) }
    }
}

fn entries<'a>(document: &'a Document, page: &'a Dictionary) -> &'a [Object] {
    page.get(b"Annots").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_array().ok()).map_or(&[], Vec::as_slice)
}

/// Loads the finished copy and checks it. Callers hand it on only when this passes.
pub(crate) fn check_copy(source: &Document, bytes: &[u8], planned: &Planned) -> Result<(), String> {
    let copy = crate::pdf_load::load(bytes).map_err(|_| CHANGED)?;
    check(source, &copy, planned).map(|_| ()).map_err(|fault| fault.text().into())
}

pub(crate) fn check(source: &Document, copy: &Document, planned: &Planned) -> Checked<Visited> {
    check_within(source, copy, planned, Visited { objects: MAX_OBJECTS, values: MAX_VALUES })
}

fn check_within(source: &Document, copy: &Document, planned: &Planned, limits: Visited) -> Checked<Visited> {
    let pages: Vec<ObjectId> = source.get_pages().into_values().collect();
    if copy.get_pages().into_values().ne(pages.iter().copied()) || planned.plan.len() != pages.len() || planned.plan.iter().enumerate().any(|(index, spec)| spec.source != index) { return Err(Fault::Changed("page list")); }
    let root = source.trailer.get(b"Root").and_then(Object::as_reference).map_err(|_| Fault::Changed("catalog"))?;
    if copy.trailer.get(b"Root").and_then(Object::as_reference).ok() != Some(root) { return Err(Fault::Changed("catalog")); }
    let (Object::Dictionary(catalog), Object::Dictionary(new_catalog)) = (object(source, root), object(copy, root)) else { return Err(Fault::Changed("catalog")) };

    // The annotations the plan may replace (the app's own, on pages whose list it changes) and patch.
    let owned = if planned.annotated { Some(crate::comments::read_owned(source).map_err(|_| Fault::Changed("annotations"))?) } else { None };
    let own: HashSet<ObjectId> = owned.iter().flat_map(|owned| owned.app.keys().chain(owned.popups.values())).copied().collect();
    let touched = |spec: &PageSpec| owned.as_ref().is_some_and(|owned| spec.notes != owned.notes[spec.source] || spec.drawings != owned.drawings[spec.source] || !spec.shapes.is_empty() || !spec.shape_patches.is_empty());
    let patches: HashMap<ObjectId, &crate::annotation_shape_plan::ShapePatch> = planned.plan.iter().flat_map(|spec| &spec.shape_patches).map(|patch| (patch.object, patch)).collect();
    let exact = if patches.is_empty() { HashMap::new() } else { crate::annotation_shape_owned::exact_app_shapes(source).map_err(|_| Fault::Changed("annotations"))?.shapes };

    let page_ids: HashSet<ObjectId> = pages.iter().copied().collect();
    let mut annotations: Vec<ObjectId> = Vec::new();
    let mut apart = page_ids.clone();
    apart.insert(root);
    for (spec, page) in planned.plan.iter().zip(&pages) {
        let Object::Dictionary(page) = object(source, *page) else { return Err(Fault::Changed("page")) };
        for entry in entries(source, page) {
            let Object::Reference(id) = entry else { continue };
            if apart.insert(*id) && !(touched(spec) && own.contains(id)) { annotations.push(*id); }
        }
    }
    let kept: Vec<(ObjectId, &Entry)> = planned.outline.into_iter().flatten().filter_map(|entry| Some((entry.origin?, entry))).collect();
    apart.extend(kept.iter().map(|(id, _)| *id));
    let mut work = Comparison { source, copy, apart, seen: HashSet::new(), queue: Vec::new(), visited: Visited::default(), limits };

    let mut free: Vec<&[u8]> = Vec::new();
    if planned.outline.is_some() { free.push(b"Outlines"); }
    if planned.labels { free.push(b"PageLabels"); }
    work.expect_but(catalog, new_catalog, &free, "catalog")?;
    work.expect(value(&source.trailer, b"Info"), value(&copy.trailer, b"Info"), "document information")?;

    let mut fresh: Vec<ObjectId> = Vec::new();
    for (spec, id) in planned.plan.iter().zip(&pages) {
        work.visit()?;
        let (Object::Dictionary(before), Object::Dictionary(after)) = (object(source, *id), object(copy, *id)) else { return Err(Fault::Changed("page")) };
        let mut free: Vec<&[u8]> = vec![b"Rotate", b"CropBox"];
        if touched(spec) { free.push(b"Annots"); }
        if !spec.fills.is_empty() { free.extend([b"Contents".as_slice(), b"Resources"]); }
        work.expect_but(before, after, &free, "page")?;
        let turned = inherited(source, *id, b"Rotate").ok().flatten().map_or(Some(0), |value| value.as_i64().ok()).ok_or(Fault::Changed("page rotation"))?;
        if !matches!(value(after, b"Rotate"), Object::Integer(rotation) if *rotation == (turned.rem_euclid(360) + i64::from(spec.turns) * 90).rem_euclid(360)) { return Err(Fault::Changed("page rotation")); }
        let crop = spec.crop.map(|crop| Object::Array([crop.left, crop.bottom, crop.right, crop.top].into_iter().map(Object::Real).collect()));
        work.expect(crop.as_ref().unwrap_or(value(before, b"CropBox")), value(after, b"CropBox"), "page crop")?;
        if touched(spec) {
            let is_new = |entry: &&Object| matches!(entry, Object::Reference(id) if !source.objects.contains_key(id) && copy.objects.contains_key(id));
            let theirs = entries(source, before).iter().filter(|entry| !matches!(entry, Object::Reference(id) if own.contains(id)));
            let (new, still): (Vec<&Object>, Vec<&Object>) = entries(copy, after).iter().partition(is_new);
            if theirs.clone().count() != still.len() { return Err(Fault::Changed("annotation list")); }
            for (before, after) in theirs.zip(still) { work.expect(before, after, "annotation list")?; }
            fresh.extend(new.into_iter().filter_map(|entry| entry.as_reference().ok()));
        }
        if !spec.fills.is_empty() { marked_content(&mut work, *id, before, after)?; }
    }

    for id in annotations {
        if page_ids.contains(&id) || id == root { continue; }
        work.visit()?;
        let (before, after) = (object(source, id), object(copy, id));
        let Some(patch) = patches.get(&id) else { work.expect(before, after, "annotation")?; continue };
        let (Object::Dictionary(before), Object::Dictionary(after)) = (before, after) else { return Err(Fault::Changed("patched shape")) };
        let own = exact.contains_key(&id);
        let mut free: Vec<&[u8]> = vec![b"M"];
        // An app shape as saved is written again in full, so its rectangle and look may both change.
        if patch.moves() || own { free.extend([b"Rect".as_slice(), b"L", b"Vertices"]); }
        if patch.restyles() || own { free.extend([b"C".as_slice(), b"IC", b"LE", b"BS", b"AP", b"AS"]); }
        if own { free.push(b"RD"); }
        work.expect_but(before, after, &free, "patched shape")?;
        if patch.restyles() && !own {
            let border = |document: &Document, shape: &Dictionary| document.dereference(value(shape, b"BS")).ok().and_then(|(_, style)| style.as_dict().ok().cloned()).unwrap_or_else(|| dictionary! { "Type" => "Border", "S" => "S" });
            work.expect_but(&border(source, before), &border(copy, after), &[b"W"], "patched shape")?;
        }
    }

    for (id, entry) in kept {
        // A bookmark whose page is unknown stays; one the user deleted is not in the list.
        work.visit()?;
        let (Object::Dictionary(before), Object::Dictionary(after)) = (object(source, id), object(copy, id)) else { return Err(Fault::Changed("bookmark")) };
        let mut expected = before.clone();
        if let Some(page) = entry.source_page.and_then(|page| pages.get(page)) { crate::outline_edit::retarget_page_number(source, &mut expected, *page, pages.len()); }
        let mut free: Vec<&[u8]> = vec![b"Parent", b"First", b"Last", b"Prev", b"Next", b"Count"];
        if entry.renamed { free.push(b"Title"); }
        work.expect_but(&expected, after, &free, "bookmark")?;
    }
    work.drain()?;
    let visited = work.visited;
    check_new_objects(source, copy, &page_ids, fresh)?;
    Ok(visited)
}

/// A page with placed marks: its content is the page's own streams, in order, between two new ones, and its
/// resources are its own plus one new form.
fn marked_content(work: &mut Comparison, id: ObjectId, before: &Dictionary, after: &Dictionary) -> Checked<()> {
    const PLACE: Fault = Fault::Changed("marked page");
    let (source, copy) = (work.source, work.copy);
    let is_new = |entry: &Object| matches!(entry, Object::Reference(id) if !source.objects.contains_key(id) && copy.objects.contains_key(id));
    let parts = crate::fill_content::read_page(source, before, &mut crate::fill_content::Work::new()).map_err(|_| PLACE)?.parts;
    let Object::Array(contents) = value(after, b"Contents") else { return Err(PLACE) };
    let [open, own @ .., close] = contents.as_slice() else { return Err(PLACE) };
    if !is_new(open) || !is_new(close) || own.len() != parts.len() { return Err(PLACE); }
    for (part, own) in parts.into_iter().zip(own) { work.expect(&Object::Reference(part), own, "marked page")?; }

    let resources = match inherited(source, id, b"Resources") { Ok(Some(Object::Dictionary(resources))) => resources, Ok(None | Some(Object::Null)) => Dictionary::new(), _ => return Err(PLACE) };
    let Object::Dictionary(new_resources) = value(after, b"Resources") else { return Err(PLACE) };
    work.expect_but(&resources, new_resources, &[b"XObject"], "marked page")?;
    let forms = match source.dereference(value(&resources, b"XObject")) { Ok((_, Object::Dictionary(forms))) => forms.clone(), Ok((_, Object::Null)) => Dictionary::new(), _ => return Err(PLACE) };
    let Object::Dictionary(new_forms) = value(new_resources, b"XObject") else { return Err(PLACE) };
    let added: Vec<&[u8]> = new_forms.iter().filter(|(key, _)| !forms.has(key)).map(|(key, _)| key.as_slice()).collect();
    let [name] = added.as_slice() else { return Err(PLACE) };
    if !is_new(value(new_forms, name)) { return Err(PLACE); }
    work.expect_but(&forms, new_forms, &added, "marked page")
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

/// Condition 6: only a page's `/Annots` leads from an object of the source to a new annotation (`fresh`), its popup or
/// its appearance. No new object has a tag number, which would claim a place in the tag tree.
fn check_new_objects(source: &Document, copy: &Document, pages: &HashSet<ObjectId>, mut fresh: Vec<ObjectId>) -> Checked<()> {
    let is_new = |id: &ObjectId| !source.objects.contains_key(id) && copy.objects.contains_key(id);
    if copy.objects.iter().any(|(id, value)| is_new(id) && dict_of(value).is_some_and(|dict| dict.has(b"StructParent") || dict.has(b"StructParents"))) { return Err(Fault::Changed("new object")); }
    let mut new: HashSet<ObjectId> = HashSet::new();
    while let Some(id) = fresh.pop() { if new.insert(id) { each_reference(object(copy, id), &mut |id| if is_new(&id) { fresh.push(id); }); } }
    if new.is_empty() { return Ok(()); }
    let mut leads = false;
    for (id, value) in copy.objects.iter().filter(|(id, _)| !is_new(id)) {
        let mut visit = |id: ObjectId| leads |= new.contains(&id);
        match value {
            Object::Dictionary(page) if pages.contains(id) => for (key, value) in page { if key != b"Annots" { each_reference(value, &mut visit); } },
            value => each_reference(value, &mut visit),
        }
    }
    if leads { Err(Fault::Changed("new object")) } else { Ok(()) }
}

#[derive(Clone, Copy, Debug)]
enum Look { Clean(usize), Tagged, Unchecked }

/// Whether tags depend on what a shape's `/AP` reaches. The tag tree's references are collected once, when the first
/// shape needs them, and each appearance is checked once however many shapes share it.
#[derive(Debug, Default)]
pub(crate) struct TagLinks { tagged: bool, tree: OnceCell<Option<HashSet<ObjectId>>>, looks: RefCell<HashMap<ObjectId, Look>>, values: Cell<usize> }

impl TagLinks {
    pub(crate) fn of(document: &Document) -> Self { Self { tagged: is_tagged(document), ..Self::default() } }

    /// Why the appearance of `annotation` may not be replaced (condition 7): something `/AP` reaches has a tag number,
    /// or the tag tree refers to it, or that could not be checked within the limits. `document` is the one given to `of`.
    pub(crate) fn restyle_refusal(&self, document: &Document, annotation: &Dictionary) -> Option<&'static str> {
        if !self.tagged { return None; }
        let Ok(appearance) = annotation.get(b"AP") else { return None };
        let Some(tree) = self.tree.get_or_init(|| tree_references(document, MAX_OBJECTS, MAX_VALUES)) else { return Some(UNCHECKED_LOOK) };
        let mut roots = Vec::new();
        if self.scan(appearance, &mut roots) { return Some(TAGGED_LOOK); }
        roots.sort_unstable();
        roots.dedup();
        let mut objects = 0;
        for root in roots {
            let known = self.looks.borrow().get(&root).copied();
            let look = known.unwrap_or_else(|| { let look = self.look(document, tree, root); self.looks.borrow_mut().insert(root, look); look });
            match look { Look::Clean(count) => objects += count, Look::Tagged => return Some(TAGGED_LOOK), Look::Unchecked => return Some(UNCHECKED_LOOK) }
            if objects > MAX_APPEARANCE_OBJECTS { return Some(UNCHECKED_LOOK); }
        }
        (self.values.get() > MAX_VALUES).then_some(UNCHECKED_LOOK)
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
    let listed: Vec<ObjectId> = outside.iter().filter_map(|page| document.get_dictionary(*page).ok()).flat_map(|page| entries(document, page)).filter_map(|entry| entry.as_reference().ok()).collect();
    outside.extend(listed);
    let mut walk = Walk { referred: HashSet::new(), entered: HashSet::new(), outside, queue: Vec::new(), values: 0, max_values };
    if !walk.value(document.catalog().ok()?.get(b"StructTreeRoot").ok()?, true) { return None; }
    while let Some(id) = walk.queue.pop() {
        if walk.entered.len() > max_objects || !walk.value(object(document, id), true) { return None; }
    }
    Some(walk.referred)
}

#[cfg(test)]
#[path = "structure_guard_tests.rs"]
pub(crate) mod tests;
