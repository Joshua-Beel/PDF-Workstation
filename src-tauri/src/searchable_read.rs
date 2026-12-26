//! What the searchable copy that keeps the original pages may add text to, and which recognised words it may add.
//!
//! Recognition reads each page's own content alone, so nothing an annotation or a form field shows is read. A word is
//! then added only where the reader can see it: not under anything drawn over the page, not on a Fill & Sign mark,
//! and not where the page already has text. A page this app already made searchable gets nothing. Where a page cannot
//! be judged, it is left as it is and the report says why. Positions are in displayed points, x to the right and y
//! down from the top of the shown page, at the engine's page size.

use std::collections::{BTreeMap, HashSet};

use lopdf::{content::Content, Document, Object, ObjectId};

use crate::editor::{inherited_at, CropBox};
use crate::pdf_engine::{EngineDocument, PageFrame, PageTarget, RenderMode};
use crate::searchable_layer::{page_frame, LeftOut, PageWords};
use crate::searchable_pdf::{SearchableWord, FONT_NAME};
use crate::text_geometry::PlacedCharacter;

/// A page with more characters than this already on it is left alone.
pub(crate) const MAX_EXISTING_CHARACTERS: usize = 200_000;
/// A page with more characters than this cannot be compared, and counts as wrong.
pub(crate) const MAX_CHECKED_CHARACTERS: usize = 2_000_000;
/// Forms and fonts looked at on one page before it is given up.
const MAX_RESOURCES: usize = 10_000;
/// A word is looked at this many pixels past its box.
const MARGIN: f64 = 3.0;
/// How far inside a word's box its contrast is looked at too, in picture pixels.
const INSET: f64 = 2.0;
/// The darkest a tint over a page may make it, as a percentage of its own lightness, with its ink still clear.
const LIGHTEST_TINT_PERCENT: u32 = 55;
/// How far a drawn word may lie from its box, as a fraction of the page.
const PLACE_TOLERANCE: f32 = 0.005;

/// Why a page gets no recognised text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum Alone {
    AlreadySearchable,
    /// What the page draws with could not be read, so it is not known whether this app made it searchable.
    Resources,
    /// Fill & Sign marks or redaction marks are on it and their places could not be read.
    Marks,
    /// The page's box, rotation or size is not usable.
    Geometry,
    TooLarge,
    TooMuchText,
    TextUnreadable,
    Render,
    /// Refused by the writer of the text layer.
    Layer(LeftOut),
    /// Recognition failed on it twice.
    Recognition,
    /// With the text on it, the copy did not look or read as the document does.
    Changed,
}

/// Left, top, right, bottom.
type Area = [f64; 4];

/// One page as recognition and the choice of words see it.
pub(crate) struct Survey {
    /// The shown size in points, as the engine has it (without `/UserUnit`).
    pub size: (f32, f32),
    pub width: u32,
    pub height: u32,
    /// What recognition reads, BGRA.
    pub picture: Vec<u8>,
    /// The page as it is shown, with annotations and form values.
    shown: Vec<u8>,
    /// The content alone and the whole page as they print, where the page has annotations.
    printed: Option<(Vec<u8>, Vec<u8>)>,
    existing: Vec<Area>,
    marks: Vec<Area>,
}

/// The recognised words that may be added, and how many were dropped and why.
pub(crate) struct Kept { pub words: Vec<SearchableWord>, pub covered: usize, pub under_mark: usize, pub already_there: usize }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PageReport { pub page: usize, pub added: usize, pub covered: usize, pub under_mark: usize, pub already_there: usize, pub alone: Option<Alone> }

pub(crate) struct Reading {
    /// Only the pages with words to add.
    pub words: Vec<PageWords>,
    /// Every page, in order.
    pub report: Vec<PageReport>,
}

/// Reads every page of `base`, has `recognize` read those that can take text, and keeps the words that may be added.
/// `base` and `shown` are the same bytes, read by lopdf and by PDFium.
pub(crate) fn read_document(base: &Document, shown: &impl EngineDocument, mut recognize: impl FnMut(usize, &Survey) -> Result<Vec<SearchableWord>, String>) -> Result<Reading, String> {
    let pages = crate::searchable_layer::pages_in_order(base)?;
    if pages.len() != shown.page_count() { return Err(crate::searchable_layer::ENGINES_DISAGREE.into()); }
    let mut reading = Reading { words: Vec::new(), report: Vec::with_capacity(pages.len()) };
    for (page, id) in pages.into_iter().enumerate() {
        let mut report = PageReport { page, ..Default::default() };
        match survey_page(base, id, shown, page) {
            Err(reason) => report.alone = Some(reason),
            Ok(survey) => {
                let kept = survey.new_words(recognize(page, &survey)?);
                (report.added, report.covered, report.under_mark, report.already_there) = (kept.words.len(), kept.covered, kept.under_mark, kept.already_there);
                if !kept.words.is_empty() { reading.words.push(PageWords { page, words: kept.words }); }
            }
        }
        reading.report.push(report);
    }
    Ok(reading)
}

/// Records the pages the writer of the text layer refused.
pub(crate) fn note_left_out(report: &mut [PageReport], left_out: &[(usize, LeftOut)]) {
    for (page, reason) in left_out {
        if let Some(entry) = report.get_mut(*page) { (entry.added, entry.alone) = (0, Some(Alone::Layer(*reason))); }
    }
}

pub(crate) fn survey_page(base: &Document, id: ObjectId, shown: &impl EngineDocument, page: usize) -> Result<Survey, Alone> {
    survey_limited(base, id, shown, page, MAX_EXISTING_CHARACTERS)
}

fn survey_limited(base: &Document, id: ObjectId, shown: &impl EngineDocument, page: usize, limit: usize) -> Result<Survey, Alone> {
    survey_facts(&page_facts(base, id)?, shown, page, limit)
}

/// What is kept of a parsed page, so that the parsed document can be dropped before pages are read.
#[derive(Clone, Debug)]
pub(crate) struct PageFacts { frame: PageFrame, marks: Vec<CropBox>, annotated: bool, pub unit: f32 }

pub(crate) fn page_facts(base: &Document, id: ObjectId) -> Result<PageFacts, Alone> {
    if uses_invisible_font(base, id).map_err(|()| Alone::Resources)? { return Err(Alone::AlreadySearchable); }
    let frame = page_frame(base, id).map_err(|_| Alone::Geometry)?;
    let marks = mark_boxes(base, id).map_err(|()| Alone::Marks)?;
    let annotated = base.get_dictionary(id).map_err(|_| Alone::Geometry)?.has(b"Annots");
    Ok(PageFacts { frame, marks, annotated, unit: user_unit(base, id) })
}

/// The page's `/UserUnit`, the size of its unit in points.
pub(crate) fn user_unit(base: &Document, id: ObjectId) -> f32 {
    base.get_dictionary(id).ok().and_then(|page| page.get(b"UserUnit").ok()).and_then(|unit| base.dereference(unit).ok()).and_then(|(_, unit)| unit.as_float().ok()).filter(|unit| unit.is_finite() && *unit > 0.0).unwrap_or(1.0)
}

pub(crate) fn survey_facts(facts: &PageFacts, shown: &impl EngineDocument, page: usize, limit: usize) -> Result<Survey, Alone> {
    let size = shown.source_page_size(page).map_err(|_| Alone::Geometry)?;
    let (wide, high) = (f64::from(size.0), f64::from(size.1));
    let marks = facts.marks.iter().map(|rect| shown_area(&facts.frame, *rect, wide, high)).collect::<Result<Vec<_>, _>>().map_err(|_| Alone::Marks)?;

    // PDFium's size leaves out /UserUnit, and reading must be at 150 DPI of the real page.
    let (raster, _) = crate::ocr::raster_dimensions_fitting(size.0 * facts.unit, size.1 * facts.unit).map_err(|_| Alone::TooLarge)?;

    let existing = shown.placed_characters(page, limit).map_err(|_| Alone::TextUnreadable)?.ok_or(Alone::TooMuchText)?;
    let existing = existing.into_iter().filter(|character| !is_layout(character.code)).map(|character| {
        let [left, top, right, bottom] = character.bounds.ok_or(Alone::TextUnreadable)?.map(f64::from);
        Ok([left * wide, top * high, right * wide, bottom * high])
    }).collect::<Result<Vec<_>, Alone>>()?;

    let draw = |mode: RenderMode| -> Result<Vec<u8>, Alone> {
        let mut pixels = vec![0; raster.bgra_bytes];
        shown.render_bgra_into(PageTarget::Source(page), mode, raster.width, raster.height, &mut pixels).map_err(|_| Alone::Render)?;
        Ok(pixels)
    };
    let picture = draw(RenderMode::Content)?;
    let over = draw(RenderMode::Viewer)?;
    let printed = if facts.annotated { Some((draw(RenderMode::PrintContent)?, draw(RenderMode::Print)?)) } else { None };
    Ok(Survey { size, width: raster.width, height: raster.height, picture, shown: over, printed, existing, marks })
}

impl Survey {
    /// The words of `recognized` (in displayed points) that may be added.
    pub(crate) fn new_words(&self, recognized: Vec<SearchableWord>) -> Kept {
        let mut kept = Kept { words: Vec::with_capacity(recognized.len()), covered: 0, under_mark: 0, already_there: 0 };
        for word in recognized {
            let area = [word.x, word.y, word.x + word.width, word.y + word.height];
            // One word off the page would have the writer leave the whole page out.
            if area[0] < 0.0 || area[1] < 0.0 || area[2] > f64::from(self.size.0) || area[3] > f64::from(self.size.1) { kept.covered += 1; }
            else if self.marks.iter().any(|mark| meets(area, *mark)) { kept.under_mark += 1; }
            else if self.covered(area) { kept.covered += 1; }
            else if self.existing.iter().any(|character| already_has(area, *character)) { kept.already_there += 1; }
            else { kept.words.push(word); }
        }
        kept
    }

    /// Whether anything drawn over the page hides the word, or may (K10). Decided from the two pictures alone: a
    /// tint that leaves the ink clear, such as a highlight, does not hide it; anything that lightens a pixel,
    /// darkens one by much or leaves the ink standing out much less does.
    fn covered(&self, area: Area) -> bool {
        let (x, y) = (f64::from(self.width) / f64::from(self.size.0), f64::from(self.height) / f64::from(self.size.1));
        let spread = |margin: f64| (pixel(area[0] * x - margin, self.width)..pixel((area[2] * x + margin).ceil(), self.width), pixel(area[1] * y - margin, self.height)..pixel((area[3] * y + margin).ceil(), self.height));
        let (columns, rows) = spread(MARGIN);
        // A box outside the picture cannot be looked at.
        if columns.is_empty() || rows.is_empty() { return true; }
        let lightness = |bgr: &[u8]| (114 * u32::from(bgr[0]) + 587 * u32::from(bgr[1]) + 299 * u32::from(bgr[2])) / 1000;
        let pairs = std::iter::once((&self.picture, &self.shown)).chain(self.printed.as_ref().map(|(content, whole)| (content, whole)));
        // How far apart light and dark are in one part of the box, in the channel where they are farthest apart.
        let contrast = |picture: &[u8], rows: std::ops::Range<u32>, part: std::ops::Range<u32>| {
            let (mut low, mut high) = ([u8::MAX; 3], [0_u8; 3]);
            for row in rows {
                for column in part.clone() {
                    let at = (row as usize * self.width as usize + column as usize) * 4;
                    for channel in 0..3 { (low[channel], high[channel]) = (low[channel].min(picture[at + channel]), high[channel].max(picture[at + channel])); }
                }
            }
            (0..3).map(|channel| u32::from(high[channel].saturating_sub(low[channel]))).max().unwrap_or(0)
        };
        // A cover in the ink's own tone changes no pixel by much, and yet the ink no longer stands out. Looked for
        // around the word, in its box, and just inside it: around a tight cover of a light tone, the bare paper and the
        // cover's own edge would pass for ink that stands out. Parts are about as wide as a letter, so that a cover
        // over some of the word is noticed too.
        let faded = |content: &[u8], whole: &[u8], margin: f64| {
            let (columns, rows) = spread(margin);
            let part = rows.len().clamp(4, u32::MAX as usize);
            !columns.is_empty() && !rows.is_empty() && columns.clone().step_by(part).any(|start| {
                let part = start..columns.end.min(start.saturating_add(part as u32));
                contrast(whole, rows.clone(), part.clone()) * 100 < contrast(content, rows.clone(), part) * LIGHTEST_TINT_PERCENT
            })
        };
        pairs.into_iter().any(|(content, whole)| rows.clone().any(|row| columns.clone().any(|column| {
            let at = (row as usize * self.width as usize + column as usize) * 4;
            let (under, over) = (&content[at..at + 3], &whole[at..at + 3]);
            under != over && ((0..3).any(|channel| over[channel] > under[channel].saturating_add(4)) || lightness(over) + 8 < lightness(under) * LIGHTEST_TINT_PERCENT / 100)
        })) || [MARGIN, 0.0, -INSET].into_iter().any(|margin| faded(content, whole, margin)))
    }
}

fn pixel(value: f64, limit: u32) -> u32 { value.floor().clamp(0.0, f64::from(limit)) as u32 }

fn meets(a: Area, b: Area) -> bool { a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3] }

/// Whether an existing character is one of the word's: its middle lies in the word, or a quarter of the smaller of
/// the two lies in the other.
fn already_has(word: Area, character: Area) -> bool {
    let (x, y) = ((character[0] + character[2]) / 2.0, (character[1] + character[3]) / 2.0);
    if x >= word[0] && x <= word[2] && y >= word[1] && y <= word[3] { return true; }
    let area = |a: Area| (a[2] - a[0]).max(0.0) * (a[3] - a[1]).max(0.0);
    let shared = area([word[0].max(character[0]), word[1].max(character[1]), word[2].min(character[2]), word[3].min(character[3])]);
    shared > 0.0 && shared >= area(word).min(area(character)) / 4.0
}

fn shown_area(frame: &PageFrame, rect: CropBox, wide: f64, high: f64) -> Result<Area, String> {
    let (a, b) = (frame.source_point(rect.left, rect.bottom)?, frame.source_point(rect.right, rect.top)?);
    Ok([a.0.min(b.0) * wide, a.1.min(b.1) * high, a.0.max(b.0) * wide, a.1.max(b.1) * high])
}

fn value<'a>(document: &'a Document, value: &'a Object) -> Result<&'a Object, ()> { document.dereference(value).map(|(_, value)| value).map_err(|_| ()) }

/// The page's effective `/Resources`, if it has any.
fn resources_of(document: &Document, page: ObjectId) -> Result<Option<&lopdf::Dictionary>, ()> {
    let Some((_, found)) = inherited_at(document, page, b"Resources").map_err(|_| ())? else { return Ok(None) };
    match value(document, found)? { Object::Null => Ok(None), Object::Dictionary(found) => Ok(Some(found)), _ => Err(()) }
}

/// The entries of one kind of resource.
fn entries<'a>(document: &'a Document, resources: &'a lopdf::Dictionary, kind: &[u8]) -> Result<Option<&'a lopdf::Dictionary>, ()> {
    let Ok(found) = resources.get(kind) else { return Ok(None) };
    match value(document, found)? { Object::Null => Ok(None), Object::Dictionary(found) => Ok(Some(found)), _ => Err(()) }
}

/// Whether the page, or a form it draws, has this app's invisible font (K13). Such a page was made searchable here,
/// and words left out of it were left out on purpose.
fn uses_invisible_font(document: &Document, page: ObjectId) -> Result<bool, ()> {
    let mut waiting: Vec<&lopdf::Dictionary> = resources_of(document, page)?.into_iter().collect();
    let (mut seen, mut looked) = (HashSet::new(), 0_usize);
    while let Some(resources) = waiting.pop() {
        for (_, font) in entries(document, resources, b"Font")?.into_iter().flat_map(|fonts| fonts.iter()) {
            looked += 1;
            let Object::Dictionary(font) = value(document, font)? else { continue };
            let name = font.get(b"BaseFont").ok().and_then(|name| value(document, name).ok()).and_then(|name| name.as_name().ok());
            if name.is_some_and(|name| name.windows(FONT_NAME.len()).any(|part| part == FONT_NAME.as_bytes())) { return Ok(true); }
        }
        for (_, drawn) in entries(document, resources, b"XObject")?.into_iter().flat_map(|drawn| drawn.iter()) {
            looked += 1;
            if let Object::Reference(id) = drawn { if !seen.insert(*id) { continue; } }
            let Object::Stream(stream) = value(document, drawn)? else { continue };
            if let Some(resources) = entries(document, &stream.dict, b"Resources")? { waiting.push(resources); }
        }
        if looked > MAX_RESOURCES { return Err(()); }
    }
    Ok(false)
}

/// Where the page's Fill & Sign marks and redaction marks are, in source space (K12). Marks are read back from the
/// forms this app writes them as, so those placed in this session and those already saved are found alike.
fn mark_boxes(document: &Document, page: ObjectId) -> Result<Vec<CropBox>, ()> {
    let mut boxes = Vec::new();
    if let Some(drawn) = resources_of(document, page)?.map(|resources| entries(document, resources, b"XObject")).transpose()?.flatten() {
        let mut work = crate::fill_content::Work::new();
        for (name, form) in drawn.iter() {
            if !name.starts_with(crate::fill_content::MARKS.as_bytes()) { continue; }
            let Object::Stream(stream) = value(document, form)? else { return Err(()) };
            if stream.dict.has(b"Matrix") { return Err(()); }
            let data = crate::fill_content::decode_stream(stream, crate::fill_content::MAX_PAGE_CONTENT, &mut work).map_err(|_| ())?;
            boxes.extend(boxes_of_marks(&data)?);
        }
    }
    let Ok(annotations) = document.get_dictionary(page).map_err(|_| ())?.get(b"Annots") else { return Ok(boxes) };
    let annotations = match value(document, annotations)? { Object::Null => return Ok(boxes), Object::Array(annotations) => annotations, _ => return Err(()) };
    for annotation in annotations {
        let Object::Dictionary(annotation) = value(document, annotation)? else { continue };
        // A redaction not yet applied covers nothing on screen but says the content is to go.
        if annotation.get(b"Subtype").ok().and_then(|name| name.as_name().ok()) != Some(b"Redact") { continue; }
        let Object::Array(rect) = value(document, annotation.get(b"Rect").map_err(|_| ())?)? else { return Err(()) };
        let rect = rect.iter().map(|number| value(document, number)?.as_float().map_err(|_| ())).collect::<Result<Vec<_>, _>>()?;
        let [a, b, c, d] = rect[..] else { return Err(()) };
        let mut around = [a.min(c), b.min(d), a.max(c), b.max(d)];
        // The areas a mark names can reach outside its /Rect.
        if let Ok(points) = annotation.get(b"QuadPoints") {
            let Object::Array(points) = value(document, points)? else { return Err(()) };
            if points.len() % 2 != 0 { return Err(()); }
            for point in points.chunks_exact(2) {
                let (x, y) = (value(document, &point[0])?.as_float().map_err(|_| ())?, value(document, &point[1])?.as_float().map_err(|_| ())?);
                around = [around[0].min(x), around[1].min(y), around[2].max(x), around[3].max(y)];
            }
        }
        boxes.push(CropBox { left: around[0], bottom: around[1], right: around[2], top: around[3] });
    }
    Ok(boxes)
}

/// The boxes of the marks in one form of `fill_write`: each mark is `q`, a `cm`, its box as `re`, `W n`, its drawing
/// and `Q`.
fn boxes_of_marks(data: &[u8]) -> Result<Vec<CropBox>, ()> {
    let content = Content::decode(data).map_err(|_| ())?;
    let mut boxes = Vec::new();
    let (mut depth, mut matrix, mut found) = (0_usize, None, false);
    for operation in &content.operations {
        let numbers = || operation.operands.iter().map(|number| number.as_float().map_err(|_| ())).collect::<Result<Vec<f32>, _>>();
        match operation.operator.as_str() {
            "q" => { depth += 1; if depth == 1 { (matrix, found) = (None, false); } }
            "Q" => { if depth == 1 && !found { return Err(()); } depth = depth.checked_sub(1).ok_or(())?; }
            "cm" if depth == 1 && !found && matrix.is_none() => matrix = Some(<[f32; 6]>::try_from(numbers()?).map_err(|_| ())?),
            "re" if depth == 1 && !found => {
                let [a, b, c, d, e, f] = matrix.ok_or(())?;
                let [x, y, width, height] = <[f32; 4]>::try_from(numbers()?).map_err(|_| ())?;
                let mut around = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
                for (x, y) in [(x, y), (x + width, y), (x, y + height), (x + width, y + height)] {
                    let (x, y) = (a * x + c * y + e, b * x + d * y + f);
                    if !(x.is_finite() && y.is_finite()) { return Err(()); }
                    around = [around[0].min(x), around[1].min(y), around[2].max(x), around[3].max(y)];
                }
                boxes.push(CropBox { left: around[0], bottom: around[1], right: around[2], top: around[3] });
                found = true;
            }
            _ => {}
        }
    }
    if depth != 0 || boxes.is_empty() { return Err(()); }
    Ok(boxes)
}

/// The spaces and line ends PDFium puts between characters.
fn is_layout(code: u32) -> bool { matches!(code, 9 | 10 | 13 | 32) }

/// A character as the comparison takes it: PDFium's mark for a line-end hyphen as `-`, and UTF-16 units.
fn units(code: u32) -> impl Iterator<Item = u32> {
    let code = if code == 2 { u32::from('-') } else { code };
    let mut buffer = [0_u16; 2];
    let pair = char::from_u32(code).filter(|_| code > 0xFFFF).map(|character| { character.encode_utf16(&mut buffer); buffer });
    match pair { Some([high, low]) => vec![u32::from(high), u32::from(low)], None => vec![code] }.into_iter()
}

/// Check 4 (K25) for one page: `output` holds every character of `base` with its box, and besides them exactly the
/// characters of `words`, each inside a word that has it. Order is not compared: adding text can change it.
pub(crate) fn text_is_base_plus(base: &[PlacedCharacter], output: &[PlacedCharacter], size: (f32, f32), words: &[SearchableWord]) -> bool {
    let key = |unit: u32, character: &PlacedCharacter| (unit, character.bounds.map(|bounds| bounds.map(f32::to_bits)));
    let mut waiting = BTreeMap::new();
    for character in base.iter().filter(|character| !is_layout(character.code)) {
        for unit in units(character.code) { *waiting.entry(key(unit, character)).or_insert(0_usize) += 1; }
    }
    let mut expected: BTreeMap<u32, Vec<&SearchableWord>> = BTreeMap::new();
    let mut wanted = 0_usize;
    for word in words {
        for unit in word.text.encode_utf16() { expected.entry(u32::from(unit)).or_default().push(word); wanted += 1; }
    }
    let mut added: BTreeMap<u32, usize> = BTreeMap::new();
    for character in output.iter().filter(|character| !is_layout(character.code)) {
        for unit in units(character.code) {
            if let Some(count) = waiting.get_mut(&key(unit, character)).filter(|count| **count > 0) { *count -= 1; continue; }
            let Some(bounds) = character.bounds else { return false };
            let inside = |word: &&SearchableWord| {
                let (left, top) = ((word.x / f64::from(size.0)) as f32, (word.y / f64::from(size.1)) as f32);
                let (right, bottom) = (((word.x + word.width) / f64::from(size.0)) as f32, ((word.y + word.height) / f64::from(size.1)) as f32);
                bounds[0] >= left - PLACE_TOLERANCE && bounds[1] >= top - PLACE_TOLERANCE && bounds[2] <= right + PLACE_TOLERANCE && bounds[3] <= bottom + PLACE_TOLERANCE
            };
            if !expected.get(&unit).is_some_and(|words| words.iter().any(inside)) { return false; }
            *added.entry(unit).or_default() += 1;
        }
    }
    waiting.values().all(|count| *count == 0) && added.values().sum::<usize>() == wanted && expected.iter().all(|(unit, words)| added.get(unit) == Some(&words.len()))
}

/// The pages of `output` whose text is not that of `base` plus their `words`. Every page is compared.
pub(crate) fn pages_with_other_text(base: &impl EngineDocument, output: &impl EngineDocument, words: &[PageWords]) -> Result<Vec<usize>, String> {
    if base.page_count() != output.page_count() { return Err(crate::searchable_append_check::NOT_EXPECTED.into()); }
    let mut wrong = Vec::new();
    for page in 0..base.page_count() {
        let added = words.iter().find(|entry| entry.page == page).map_or(&[][..], |entry| &entry.words);
        let read = (base.placed_characters(page, MAX_CHECKED_CHARACTERS).ok().flatten(), output.placed_characters(page, MAX_CHECKED_CHARACTERS).ok().flatten());
        let same = match (read.0, read.1, base.source_page_size(page)) {
            (Some(before), Some(after), Ok(size)) => text_is_base_plus(&before, &after, size, added),
            _ => false,
        };
        if !same { wrong.push(page); }
    }
    Ok(wrong)
}

#[cfg(test)]
#[path = "searchable_read_tests.rs"]
mod tests;
