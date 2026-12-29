//! Writes placed marks (`fill_items.rs`) into the content of a copy's pages.
//!
//! Each touched page gets one Form XObject that carries everything it needs. The page's content becomes
//! `[ "q" stream, its own streams, "Q" and the form ]`, so nothing its own content sets can shift, recolour or clip
//! the marks. Only the touched page dictionary is changed, and only its `/Contents` and `/Resources`, which become
//! new direct values: the old content streams, content arrays, resource and XObject dictionaries may be shared with
//! other pages and stay exactly as they were. `/Annots`, the form, the structure tree and the page labels are not
//! touched. That is why a file with form fields or page labels can take marks although it cannot take comments. A tagged
//! file can take both; the marks are not tagged, and `structure_guard.rs` checks the copy.
//!
//! Every page is read before the document is changed. The caller discards the document when this fails, since some
//! pages may have been written by then.

use crate::{copying::Copying, editor::{inherited, inherited_at, visible_box, CropBox, PageSpec}, fill_content, fill_items::{self, FillImage, FillItem, FillKind, FillText, Mark, Signature}, forms};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::{collections::{HashMap, HashSet}, fmt::Write as _, sync::Arc};

const MAX_METADATA: usize = 16 * 1024 * 1024;

pub(crate) fn has_items(plan: &[PageSpec]) -> bool { plan.iter().any(|spec| !spec.fills.is_empty()) }

/// Draws the plan's marks. `pages` are the document's page objects in source order.
pub(crate) fn write(document: &mut Document, plan: &[PageSpec], pages: &[ObjectId]) -> Result<(), String> { write_within(document, plan, pages, &mut fill_content::Work::new(), None) }

/// The source pages whose content passed the strict read, for placing and previewing marks. Saving never uses it (SM7
/// P-1 to P-10). It belongs to one session and its unchanging source, and holds at most the pages with marks.
pub(crate) struct KnownPages { pages: HashMap<usize, fill_content::KnownPage>, limit: usize }

impl Default for KnownPages { fn default() -> Self { Self { pages: HashMap::new(), limit: fill_content::MAX_WORK } } }

impl KnownPages {
    /// `write` that does not read known pages again, and adds the pages it had to read once all marks are written.
    pub(crate) fn write(&mut self, document: &mut Document, plan: &[PageSpec], pages: &[ObjectId]) -> Result<(), String> {
        let mut work = fill_content::Work::limited(self.limit);
        write_within(document, plan, pages, &mut work, Some(&mut self.pages))
    }
    pub(crate) fn forget(&mut self) { self.pages.clear(); }
    #[cfg(test)]
    pub(crate) fn costs(&self) -> Vec<usize> { self.pages.values().map(|page| page.cost).collect() }
    #[cfg(test)]
    pub(crate) fn set_limit(&mut self, limit: usize) { self.limit = limit; }
    #[cfg(test)]
    pub(crate) fn insert(&mut self, source: usize, cost: usize) { self.pages.insert(source, fill_content::KnownPage { cost, drawn_marks: HashSet::new() }); }
}

/// `write` with the work of reading the marked pages counted in `work`, and without reading the `known` pages.
pub(crate) fn write_within(document: &mut Document, plan: &[PageSpec], pages: &[ObjectId], work: &mut fill_content::Work, mut known: Option<&mut HashMap<usize, fill_content::KnownPage>>) -> Result<(), String> {
    if !has_items(plan) { return Ok(()); }
    fill_items::validate_plan(plan)?;
    refuse_document(document)?;
    let mut passed = Vec::new();
    let (mut copying, mut copied) = (Copying::new(TOO_LARGE.into()), HashSet::new());
    let mut prepared: Vec<(ObjectId, &PageSpec, fill_content::PageContent, Dictionary)> = Vec::new();
    for spec in plan.iter().filter(|spec| !spec.fills.is_empty()) {
        let id = *pages.get(spec.source).ok_or("Source page mapping is invalid.")?;
        if prepared.iter().any(|(other, ..)| *other == id) { return Err("Source page mapping is invalid.".into()); }
        let page = document.get_dictionary(id).map_err(|_| "The page could not be read.")?;
        let content = match known.as_ref().and_then(|known| known.get(&spec.source)) {
            Some(known) => fill_content::recall_page(document, page, known, work)?,
            None => {
                let content = fill_content::read_page(document, page, work)?;
                if known.is_some() && visible_box(document, id).is_ok() { passed.push((spec.source, fill_content::KnownPage { cost: work.page_cost(), drawn_marks: content.drawn_marks.clone() })); }
                content
            }
        };
        count_shared(document, id, &mut copied, &mut copying);
        copying.check()?;
        prepared.push((id, spec, content, page_resources(document, id)?));
    }
    // A picture's opacity mask needs PDF 1.4.
    if crate::comments::effective_version(document).map_err(|_| "This PDF version is not supported for adding marks.")? < (1, 4) { document.version = "1.4".into(); }
    let mut images: HashMap<*const FillImage, ObjectId> = HashMap::new();
    for (id, spec, content, mut resources) in prepared {
        let form = form(document, &spec.fills, &mut images)?;
        let form = document.add_object(form);
        let mut objects = match resources.get(b"XObject") {
            Err(_) => Dictionary::new(),
            Ok(value) => match document.dereference(value) { Ok((_, Object::Dictionary(objects))) => objects.clone(), Ok((_, Object::Null)) => Dictionary::new(), _ => return Err(RESOURCES.into()) },
        };
        // Neither a name the page defines nor one its content draws without defining it, which would start to draw.
        let name = (0u32..).filter(|index| !content.drawn_marks.contains(index)).map(|index| format!("{}{index}", fill_content::MARKS)).find(|name| !objects.has(name.as_bytes())).ok_or(RESOURCES)?;
        objects.set(name.as_bytes().to_vec(), form);
        resources.set("XObject", objects);
        let open = document.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
        let close = document.add_object(Stream::new(Dictionary::new(), format!("\nQ\n/Artifact BMC\nq\n/{name} Do\nQ\nEMC\n").into_bytes()));
        let contents: Vec<Object> = std::iter::once(open).chain(content.parts).chain(std::iter::once(close)).map(Object::Reference).collect();
        let page = document.get_dictionary_mut(id).map_err(|_| "The page could not be read.")?;
        page.set("Contents", contents);
        page.set("Resources", resources);
    }
    if let Some(known) = &mut known {
        known.extend(passed);
        known.retain(|source, _| plan.iter().any(|spec| spec.source == *source && !spec.fills.is_empty()));
    }
    Ok(())
}

const RESOURCES: &str = "This page's resources could not be read, so marks cannot be added to it.";

/// Files no page of which can take marks (SM7 A-1, A-2, A-13).
pub(crate) fn refuse_document(document: &Document) -> Result<(), String> {
    if document.is_encrypted() || document.encryption_state.is_some() { return Err("Encrypted PDFs cannot be edited in this build.".into()); }
    if crate::signed_guard::is_signed(document) { return Err("Signed or certified PDFs cannot be edited in this build; signatures must remain intact.".into()); }
    let catalog = document.catalog().map_err(|_| "The PDF catalog is invalid.")?;
    let form = match catalog.get(b"AcroForm") {
        Err(_) => None,
        Ok(value) => match document.dereference(value) { Ok((_, Object::Dictionary(form))) => Some(form), Ok((_, Object::Null)) => None, _ => return Err("This PDF's form could not be read, so marks cannot be added to it.".into()) },
    };
    if catalog.has(b"NeedsRendering") || form.is_some_and(|form| form.has(b"XFA")) { return Err("This PDF uses an XFA form, whose pages are not stored in the file as you see them. Marks cannot be added to it.".into()); }
    if claims_archival(document, catalog)? { return Err("This PDF says it follows the PDF/A archiving standard, and added marks would make that untrue. Adding marks to it is not supported yet.".into()); }
    Ok(())
}

/// Whether the file claims to be PDF/A, in its metadata or by its output intent.
fn claims_archival(document: &Document, catalog: &Dictionary) -> Result<bool, String> {
    let unreadable = || "This PDF's metadata could not be read, so marks cannot be added to it.".to_owned();
    if let Ok(intents) = catalog.get(b"OutputIntents") {
        if let Ok((_, Object::Array(intents))) = document.dereference(intents) {
            for intent in intents {
                let name = document.dereference(intent).ok().and_then(|(_, intent)| intent.as_dict().ok()?.get(b"S").ok()).and_then(|name| document.dereference(name).ok()?.1.as_name().ok());
                if name.is_some_and(|name| name.starts_with(b"GTS_PDFA")) { return Ok(true); }
            }
        }
    }
    let Ok(value) = catalog.get(b"Metadata") else { return Ok(false) };
    let stream = match document.dereference(value) { Ok((_, Object::Null)) => return Ok(false), Ok((_, Object::Stream(stream))) => stream, _ => return Err(unreadable()) };
    let mut text = fill_content::decode_stream(stream, MAX_METADATA, &mut fill_content::Work::new()).map_err(|_| unreadable())?;
    // The packet may be UTF-16 or UTF-32; without its zero bytes the ASCII namespace reads the same.
    text.retain(|byte| *byte != 0);
    Ok(text.windows(PDFA_NAMESPACE.len()).any(|window| window == PDFA_NAMESPACE))
}
const PDFA_NAMESPACE: &[u8] = b"www.aiim.org/pdfa/ns/id";

const TOO_LARGE: &str = "The pages of this PDF share very long lists of fonts and pictures, and marks on this many pages would take up too much space. Nothing was changed. Save a copy with the marks made so far, then continue in that copy.";

/// Counts the lists that `page` shares with a marked page before it (`copied`), before they are copied for it. They
/// are not shared by the marked pages: a page's marks must leave the file with that page, whatever else it holds.
fn count_shared(document: &Document, page: ObjectId, copied: &mut HashSet<ObjectId>, copying: &mut Copying) {
    let Ok(Some((node, value))) = inherited_at(document, page, b"Resources") else { return };
    let Ok((object, resources)) = document.dereference(value) else { return };
    let holder = object.unwrap_or(node);
    if holder != page && !copied.insert(holder) { copying.take(resources); }
    let list = resources.as_dict().ok().and_then(|resources| resources.get(b"XObject").ok()).and_then(|list| document.dereference(list).ok());
    if let Some((Some(id), list)) = list { if !copied.insert(id) { copying.take(list); } }
}

/// A copy of the page's own or inherited resources, to change without touching the original. A null entry counts as
/// absent, so resources further up apply, but not every viewer looks there. Such a page would change in some of them.
fn page_resources(document: &Document, page: ObjectId) -> Result<Dictionary, String> {
    let (mut id, mut null, mut seen) = (page, false, HashSet::new());
    while seen.insert(id) {
        let node = document.get_dictionary(id).map_err(|_| RESOURCES)?;
        if let Ok(value) = node.get(b"Resources") {
            if !matches!(document.dereference(value).map_err(|_| RESOURCES)?.1, Object::Null) { if null { return Err(RESOURCES.into()); } break; }
            null = true;
        }
        match node.get(b"Parent") { Ok(parent) => id = parent.as_reference().map_err(|_| RESOURCES)?, Err(_) => break }
    }
    match inherited(document, page, b"Resources").map_err(|_| RESOURCES)? {
        None | Some(Object::Null) => Ok(Dictionary::new()),
        Some(Object::Dictionary(resources)) => Ok(resources),
        Some(_) => Err(RESOURCES.into()),
    }
}

/// The Form XObject that draws a page's marks, in order, each clipped to its own box.
fn form(document: &mut Document, items: &[FillItem], images: &mut HashMap<*const FillImage, ObjectId>) -> Result<Stream, String> {
    let mut bounds = items[0].rect;
    let (mut fonts, mut objects) = (Dictionary::new(), Dictionary::new());
    let mut content = String::new();
    for item in items {
        let rect = item.rect;
        bounds = CropBox { left: bounds.left.min(rect.left), bottom: bounds.bottom.min(rect.bottom), right: bounds.right.max(rect.right), top: bounds.top.max(rect.top) };
        let (width, height) = item.upright_size();
        let matrix = match item.turns {
            0 => [1.0, 0.0, 0.0, 1.0, rect.left, rect.bottom],
            1 => [0.0, 1.0, -1.0, 0.0, rect.right, rect.bottom],
            2 => [-1.0, 0.0, 0.0, -1.0, rect.right, rect.top],
            _ => [0.0, -1.0, 1.0, 0.0, rect.left, rect.top],
        };
        command(&mut content, &[], "q");
        command(&mut content, &matrix, "cm");
        command(&mut content, &[0.0, 0.0, width, height], "re");
        content.push_str("W n\n");
        match &item.kind {
            FillKind::Text(text) => { fonts.set("Regular", font("Helvetica")); draw_text(&mut content, text, false, item.colour, height); }
            FillKind::Signature(Signature::Text(text)) => { fonts.set("Oblique", font("Helvetica-Oblique")); draw_text(&mut content, text, true, item.colour, height); }
            FillKind::Mark { mark, width: line } => draw_mark(&mut content, *mark, *line, item.colour, width, height),
            FillKind::Signature(Signature::Strokes(strokes)) => {
                start_lines(&mut content, item.colour, strokes.width());
                for stroke in strokes.strokes() { draw_line(&mut content, stroke, strokes.width(), width, height); }
            }
            FillKind::Signature(Signature::Image(image)) => {
                let id = match images.get(&Arc::as_ptr(image)) { Some(id) => *id, None => { let id = add_image(document, image); images.insert(Arc::as_ptr(image), id); id } };
                let name = format!("Image{}", id.0);
                objects.set(name.as_bytes().to_vec(), id);
                // The picture keeps its proportions, centred in its box.
                let (pixels, lines) = (image.size().0 as f32, image.size().1 as f32);
                let scale = (width / pixels).min(height / lines);
                command(&mut content, &[pixels * scale, 0.0, 0.0, lines * scale, (width - pixels * scale) / 2.0, (height - lines * scale) / 2.0], "cm");
                let _ = writeln!(content, "/{name} Do");
            }
        }
        command(&mut content, &[], "Q");
    }
    let mut resources = Dictionary::new();
    if !fonts.is_empty() { resources.set("Font", fonts); }
    if !objects.is_empty() { resources.set("XObject", objects); }
    let bbox: Vec<Object> = [bounds.left, bounds.bottom, bounds.right, bounds.top].into_iter().map(Object::Real).collect();
    Ok(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => bbox, "Resources" => resources }, content.into_bytes()))
}

fn font(name: &str) -> Dictionary { dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => name, "Encoding" => "WinAnsiEncoding" } }

fn add_image(document: &mut Document, image: &FillImage) -> ObjectId {
    let (width, height) = image.size();
    let stream = |colours: &str, data: &[u8]| Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => i64::from(width), "Height" => i64::from(height), "ColorSpace" => colours, "BitsPerComponent" => 8, "Filter" => "FlateDecode" }, data.to_vec());
    let mut picture = stream("DeviceRGB", image.rgb());
    if let Some(alpha) = image.alpha() { let mask = document.add_object(stream("DeviceGray", alpha)); picture.dict.set("SMask", mask); }
    document.add_object(picture)
}

/// One operator with its operands, written without exponents.
fn command(content: &mut String, operands: &[f32], operator: &str) {
    for operand in operands {
        let text = format!("{operand:.4}");
        let text = text.trim_end_matches('0').trim_end_matches('.');
        content.push_str(if text.is_empty() || text == "-0" { "0" } else { text }); content.push(' ');
    }
    content.push_str(operator); content.push('\n');
}

fn draw_text(content: &mut String, text: &FillText, oblique: bool, colour: [f32; 3], height: f32) {
    let left = fill_items::bearing(oblique).0 * text.size;
    let baseline = (height - (fill_items::ASCENT + fill_items::DESCENT) * text.size) / 2.0 + fill_items::DESCENT * text.size;
    command(content, &colour, "rg");
    content.push_str("BT\n");
    content.push_str(if oblique { "/Oblique " } else { "/Regular " });
    command(content, &[text.size], "Tf");
    command(content, &[left, baseline.max(fill_items::DESCENT * text.size)], "Td");
    content.push('<');
    for byte in forms::win_bytes(&text.text) { let _ = write!(content, "{byte:02X}"); }
    content.push_str("> Tj\nET\n");
}

fn start_lines(content: &mut String, colour: [f32; 3], width: f32) {
    command(content, &colour, "RG");
    command(content, &[width], "w");
    content.push_str("1 J 1 j\n");
}

/// One open line through `points` (shares of the box), kept inside the box with its full width.
fn draw_line(content: &mut String, points: &[(f32, f32)], line: f32, width: f32, height: f32) {
    let place = |(x, y): (f32, f32)| [line / 2.0 + x * (width - line), line / 2.0 + y * (height - line)];
    for (index, point) in points.iter().enumerate() { command(content, &place(*point), if index == 0 { "m" } else { "l" }); }
    // A single point still leaves ink: a line of no length with round ends.
    if let [point] = points { command(content, &place(*point), "l"); }
    content.push_str("S\n");
}

fn draw_mark(content: &mut String, mark: Mark, line: f32, colour: [f32; 3], width: f32, height: f32) {
    if mark == Mark::Dot {
        let (x, y, radius) = (width / 2.0, height / 2.0, width.min(height) / 2.0);
        let handle = radius * 0.552_284_8;
        command(content, &colour, "rg");
        command(content, &[x + radius, y], "m");
        command(content, &[x + radius, y + handle, x + handle, y + radius, x, y + radius], "c");
        command(content, &[x - handle, y + radius, x - radius, y + handle, x - radius, y], "c");
        command(content, &[x - radius, y - handle, x - handle, y - radius, x, y - radius], "c");
        command(content, &[x + handle, y - radius, x + radius, y - handle, x + radius, y], "c");
        content.push_str("f\n");
        return;
    }
    start_lines(content, colour, line);
    let lines: &[&[(f32, f32)]] = match mark {
        Mark::Tick => &[&[(0.0, 0.45), (0.35, 0.0), (1.0, 1.0)]],
        Mark::Cross => &[&[(0.0, 0.0), (1.0, 1.0)], &[(0.0, 1.0), (1.0, 0.0)]],
        Mark::Line => &[&[(0.0, 0.5), (1.0, 0.5)]],
        _ => &[&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)]],
    };
    for points in lines { draw_line(content, points, line, width, height); }
}

/// Something the user should know before saving (SM7 A-11, A-12). `page` is the position in the plan.
#[derive(Debug, PartialEq)]
pub(crate) enum FillNotice {
    /// The page's crop hides the mark, wholly or partly. The mark is still in the file.
    HiddenByCrop { page: usize, id: String, wholly: bool },
    /// A form field or annotation overlaps the mark, and both are drawn above page content.
    UnderAnnotation { page: usize, id: String },
}

/// The notices for a plan. `document` already holds the plan's annotations.
pub(crate) fn notices(document: &Document, plan: &[PageSpec], pages: &[ObjectId]) -> Result<Vec<FillNotice>, String> {
    let mut notices = Vec::new();
    for (page, spec) in plan.iter().enumerate().filter(|(_, spec)| !spec.fills.is_empty()) {
        let id = *pages.get(spec.source).ok_or("Source page mapping is invalid.")?;
        let visible = match spec.crop { Some(crop) => crop, None => visible_box(document, id)? };
        // A list that cannot be read may hold anything, so every mark on the page is reported.
        let covers = annotation_boxes(document, id);
        for item in &spec.fills {
            let rect = item.rect;
            if rect.left < visible.left || rect.bottom < visible.bottom || rect.right > visible.right || rect.top > visible.top { notices.push(FillNotice::HiddenByCrop { page, id: item.id.clone(), wholly: !overlaps(rect, visible) }); }
            if covers.as_ref().is_none_or(|covers| covers.iter().any(|cover| overlaps(rect, *cover))) { notices.push(FillNotice::UnderAnnotation { page, id: item.id.clone() }); }
        }
    }
    Ok(notices)
}

fn overlaps(a: CropBox, b: CropBox) -> bool { a.left < b.right && b.left < a.right && a.bottom < b.top && b.bottom < a.top }

/// The boxes of the page's annotations and form fields that are drawn: not pop-up notes, not hidden ones.
fn annotation_boxes(document: &Document, page: ObjectId) -> Option<Vec<CropBox>> {
    let value = match document.get_dictionary(page).ok()?.get(b"Annots") { Err(_) => return Some(Vec::new()), Ok(value) => document.dereference(value).ok()?.1 };
    if matches!(value, Object::Null) { return Some(Vec::new()); }
    let mut boxes = Vec::new();
    for entry in value.as_array().ok()? {
        let annotation = match document.dereference(entry).ok()?.1 { Object::Null => continue, value => value.as_dict().ok()? };
        let get = |key: &[u8]| annotation.get(key).ok().and_then(|value| document.dereference(value).ok()).map(|(_, value)| value);
        if get(b"Subtype").and_then(|name| name.as_name().ok()) == Some(b"Popup") || get(b"F").and_then(|flags| flags.as_i64().ok()).is_some_and(|flags| flags & 2 != 0) { continue; }
        let values = get(b"Rect")?.as_array().ok()?.iter().map(|value| document.dereference(value).ok()?.1.as_float().ok()).collect::<Option<Vec<_>>>()?;
        let [a, b, c, d] = values[..] else { return None };
        boxes.push(CropBox { left: a.min(c), bottom: b.min(d), right: a.max(c), top: b.max(d) });
    }
    Some(boxes)
}
