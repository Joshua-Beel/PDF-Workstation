//! What the read-only survey may offer for another app's shape (SM3 P2-10 slice 8a, SM7 wiring ruling S1 to S4 and
//! S6). For each listed Square, Circle, Line, Polygon or PolyLine it records the object it can be addressed by, its
//! typed `/Rect`, and whether a move and a style edit may be offered, each with a reason from a closed table.
//!
//! - S1: every reason is a fixed `ShapeReason` from this file. A strict-read message is matched against
//!   `STRICT_REASONS` by exact text; anything else becomes `UNREADABLE`, so no document bytes can reach a reason.
//! - S2: an offer needs an indirect `/Annots` entry naming a dictionary object (exact generation, no reference
//!   chain) with one of the five subtypes, not one of the app's own, and referenced exactly once across every page's
//!   `/Annots` (`ReferenceCounts`, built once per survey).
//! - S3: the strict reads of one survey convert at most `MAX_SURVEY_SHAPE_NUMBERS` array numbers in all, charged
//!   before each read from the lengths of the arrays it would read. Past that, the remaining shapes are not offered.
//! - S4: only the strict read and `style_refusal` look at the shape; no appearance stream is opened.
//! - S6: nothing here authorizes an edit. A command takes an `AnnotationRef` as untrusted input and runs
//!   `addressable` (plus its own membership check on the page) and the strict read again on a fresh source.
use crate::annotation_shape_patch::{read_foreign_shape, style_refusal};
use crate::annotation_shapes::ShapeKind;
use crate::annotations::{MAX_ENTRIES_PER_PAGE, MAX_ENTRIES_TOTAL};
use crate::editor::CropBox;
use lopdf::{Document, Object, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Array numbers the strict reads of one survey may convert: 131,072 vertices' worth (SM7 S3).
pub const MAX_SURVEY_SHAPE_NUMBERS: usize = 2 * 131_072;

/// A fixed reason: `code` for a plain-words mapping later, `text` as the strict read words it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ShapeReason { pub code: &'static str, pub text: &'static str }

const fn reason(code: &'static str, text: &'static str) -> ShapeReason { ShapeReason { code, text } }

pub const INLINE: ShapeReason = reason("inline", "This shape is written inside the page's annotation list, so the app cannot address it.");
pub const LISTED_MORE_THAN_ONCE: ShapeReason = reason("listed_more_than_once", "This shape is listed more than once in the document, so the app cannot edit it.");
pub const NOT_COUNTED: ShapeReason = reason("not_counted", "This document has too many annotations for the app to check this shape.");
pub const BUDGET: ShapeReason = reason("budget", "This document has too many shape values for the app to check this shape.");
pub const MISSING: ShapeReason = reason("missing", "This shape is not a plain annotation object in the document.");
pub const NOT_A_SHAPE: ShapeReason = reason("not_a_shape", "This annotation is not a rectangle, oval, line, polygon or polyline.");
pub const APP_OWNED: ShapeReason = reason("app_owned", "This annotation is one of the app's own.");
pub const NOT_ON_PAGE: ShapeReason = reason("not_on_page", "This shape is not on that page.");
pub const UNREADABLE: ShapeReason = reason("unreadable", "The app cannot read this shape's values.");
pub const DOCUMENT: ShapeReason = reason("document", "Shapes in this PDF cannot be edited, because the app cannot comment on it.");

/// The survey's own reasons, for the closed-set test.
#[cfg(test)]
pub const SURVEY_REASONS: &[ShapeReason] = &[INLINE, LISTED_MORE_THAN_ONCE, NOT_COUNTED, BUDGET, MISSING, NOT_A_SHAPE, APP_OWNED, NOT_ON_PAGE, UNREADABLE, DOCUMENT];

/// Every message `read_foreign_shape`, `style_refusal` and the move check can give, with a code. The formatted ones
/// are listed once per key of the constant lists they take their key from. A test reads `annotation_shape_patch.rs`
/// and fails if a message there is missing here.
pub const STRICT_REASONS: &[ShapeReason] = &[
    reason("subtype", "Only rectangles, ovals, lines, polygons and polylines can be patched here."),
    reason("not_a_number", "The shape has a non-number where a number belongs."),
    reason("array_unreadable", "The shape has an unreadable array."),
    reason("not_an_array", "The shape has a non-array where an array belongs."),
    reason("stroke_colour_range", "The shape has an out-of-range /C."),
    reason("interior_colour_range", "The shape has an out-of-range /IC."),
    reason("border_style_unreadable", "The shape has an unreadable border style."),
    reason("border_unreadable", "The shape has an unreadable /Border."),
    reason("border_malformed", "The shape has a malformed /Border."),
    reason("border_dash_malformed", "The shape has a malformed /Border dash."),
    reason("border_dashed_legacy", "This shape has a dashed legacy border, which the app cannot redraw."),
    reason("border_rounded", "This shape has rounded border corners, which the app cannot redraw."),
    reason("dash_malformed", "This shape's dash pattern is malformed, so the app cannot redraw it."),
    reason("dash_not_array", "This shape's dash pattern is not a plain array, so the app cannot redraw it."),
    reason("dash_range", "This shape's dash pattern is out of range, so the app cannot redraw it."),
    reason("border_style_unknown", "This shape has a beveled, inset, underlined or unknown border style, which the app cannot redraw."),
    reason("border_style_malformed", "This shape has a malformed border style."),
    reason("endings_not_line", "Only lines and polylines have line endings (/LE)."),
    reason("endings_not_array", "The shape's line endings (/LE) are not a plain array of two names."),
    reason("endings_unknown", "The shape's line endings (/LE) are not two known names."),
    reason("rect_missing", "The shape has no /Rect."),
    reason("rect_invalid", "The shape has an invalid /Rect."),
    reason("rect_empty", "The shape has an empty /Rect."),
    reason("line_missing", "The line has no /L."),
    reason("line_length", "The line's /L does not have exactly 4 numbers."),
    reason("vertices_missing", "The shape has no /Vertices."),
    reason("vertices_odd", "The shape's /Vertices has an odd count."),
    reason("vertices_count", "The shape has too few vertices, or more than 4,096."),
    reason("point_range", "The shape has a point outside the allowed range."),
    reason("inset_length", "The shape's /RD does not have exactly 4 numbers."),
    reason("inset_negative", "The shape has a negative /RD."),
    reason("inset_meet", "The shape's /RD insets meet."),
    reason("width_range", "The shape has an out-of-range /BS /W."),
    reason("opacity_range", "The shape has an out-of-range /CA."),
    reason("undrawn_be", "This shape uses /BE, which the app cannot redraw."),
    reason("undrawn_bm", "This shape uses /BM, which the app cannot redraw."),
    reason("undrawn_oc", "This shape uses /OC, which the app cannot redraw."),
    reason("undrawn_measure", "This shape uses /Measure, which the app cannot redraw."),
    reason("undrawn_path", "This shape uses /Path, which the app cannot redraw."),
    reason("leader_ll", "This line has a leader line or caption (/LL), which the app cannot redraw."),
    reason("leader_lle", "This line has a leader line or caption (/LLE), which the app cannot redraw."),
    reason("leader_llo", "This line has a leader line or caption (/LLO), which the app cannot redraw."),
    reason("caption_position", "This line has a leader line or caption (/CP), which the app cannot redraw."),
    reason("caption_offset", "This line has a leader line or caption (/CO), which the app cannot redraw."),
    reason("caption", "This line has a caption (/Cap), which the app cannot redraw."),
    reason("intent", "This shape has an intent (/IT) whose look the app cannot reproduce."),
    reason("rotated", "This shape is rotated (/Rotate), which the app cannot redraw."),
    reason("apple_preview", "This shape was made in Apple Preview; edit it there."),
    reason("opacity_split", "This shape has different stroke and fill opacity, which the app cannot redraw."),
    reason("path_move", "This shape uses /Path, which the app does not move."),
];

const PATH_MOVE: &str = "This shape uses /Path, which the app does not move.";

/// The fixed reason for a strict-read or style message: the table entry with exactly that text, else `UNREADABLE`.
pub fn reason_for(message: &str) -> ShapeReason { STRICT_REASONS.iter().find(|known| known.text == message).copied().unwrap_or(UNREADABLE) }

/// An annotation object as the frontend names it. Untrusted when it comes back (S6): a command resolves it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationRef { pub number: u32, pub generation: u16 }
impl AnnotationRef {
    #[allow(dead_code, reason = "used by the shape commands of P2-10 slice 8b")]
    pub fn object_id(self) -> ObjectId { (self.number, self.generation) }
}
impl From<ObjectId> for AnnotationRef { fn from((number, generation): ObjectId) -> Self { Self { number, generation } } }

/// Whether one kind of edit may be offered, and why not.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Access { pub allowed: bool, pub reason: Option<ShapeReason> }
impl Access {
    const ALLOWED: Self = Self { allowed: true, reason: None };
    fn refused(reason: ShapeReason) -> Self { Self { allowed: false, reason: Some(reason) } }
}

/// What the survey found for one listed shape. `rect` is the typed, normalised `/Rect` in source space, present when
/// the strict read passed.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeAccess { pub object: Option<AnnotationRef>, pub rect: Option<CropBox>, pub moving: Access, pub styling: Access }
impl ShapeAccess {
    fn refused(object: Option<AnnotationRef>, reason: ShapeReason) -> Self { Self { object, rect: None, moving: Access::refused(reason), styling: Access::refused(reason) } }
    /// Refuses both kinds of edit with `reason` (a document-level refusal the survey itself does not see).
    pub fn refuse_all(&mut self, reason: ShapeReason) { self.moving = Access::refused(reason); self.styling = Access::refused(reason); }
}

/// What the annotation list sends for a shape: its object, its rectangle as fractions of the displayed page (`None`
/// where it is not visible, or when nothing is offered), and the two offers.
#[derive(Clone, Debug, Serialize)]
pub struct ShapeView { pub object: Option<AnnotationRef>, pub rect: Option<crate::annotation_model::DisplayRect>, #[serde(rename = "move")] pub moving: Access, #[serde(rename = "style")] pub styling: Access }

/// The list form of `access`, without its displayed rectangle, and the source `/Rect` to display when something is
/// offered. `refused` is a document-level refusal the survey does not see (commenting refused), which refuses both
/// offers.
fn view_without_rect(access: &ShapeAccess, refused: Option<ShapeReason>) -> (ShapeView, Option<CropBox>) {
    let mut access = access.clone();
    if let Some(reason) = refused { access.refuse_all(reason); }
    let offered = access.moving.allowed || access.styling.allowed;
    (ShapeView { object: access.object, rect: None, moving: access.moving, styling: access.styling }, access.rect.filter(|_| offered))
}

/// The list form of one page's entries (`None` where an entry is not a shape). `display` maps every offered shape's
/// source `/Rect` to the displayed page in one call, so a page is loaded once however many shapes it lists, and it
/// is not called when nothing is offered. If it fails, or answers with the wrong count, the page's shapes are listed
/// with no rectangle rather than failing the list.
pub fn page_shape_views<'a>(accesses: impl IntoIterator<Item = Option<&'a ShapeAccess>>, refused: Option<ShapeReason>, display: impl FnOnce(&[CropBox]) -> Result<Vec<Option<crate::annotation_model::DisplayRect>>, String>) -> Vec<Option<ShapeView>> {
    let mut wanted = Vec::new();
    let mut views = accesses.into_iter().enumerate().map(|(index, access)| access.map(|access| {
        let (view, rect) = view_without_rect(access, refused);
        if let Some(rect) = rect { wanted.push((index, rect)); }
        view
    })).collect::<Vec<_>>();
    if wanted.is_empty() { return views; }
    let rects = wanted.iter().map(|(_, rect)| *rect).collect::<Vec<_>>();
    let Ok(shown) = display(&rects) else { return views };
    if shown.len() != wanted.len() { return views; }
    for ((index, _), rect) in wanted.into_iter().zip(shown) {
        if let Some(view) = views[index].as_mut() { view.rect = rect; }
    }
    views
}

/// How often each object is referenced from every page's `/Annots` (S2), counted once per document within the
/// survey's entry limits. An indirect `/Annots` array that two pages share is walked once and marked shared, so each
/// of its entries counts as referenced more than once. Past the entry limits the counts are incomplete and nothing is
/// offered.
#[derive(Debug, Default)]
pub struct ReferenceCounts { counts: HashMap<ObjectId, u32>, member_of: HashMap<ObjectId, ObjectId>, shared_arrays: HashSet<ObjectId>, complete: bool }

impl ReferenceCounts {
    pub fn of(document: &Document) -> Self {
        let mut result = Self { complete: true, ..Self::default() };
        let mut seen_arrays = HashSet::new();
        let mut examined = 0usize;
        for page_id in document.get_pages().into_values() {
            let Ok(page) = document.get_dictionary(page_id) else { continue };
            let (array, entries) = match page.get(b"Annots") {
                Ok(Object::Reference(id)) => {
                    if !seen_arrays.insert(*id) { result.shared_arrays.insert(*id); continue; }
                    (Some(*id), document.get_object(*id).ok().and_then(|value| value.as_array().ok()))
                }
                Ok(other) => (None, other.as_array().ok()),
                Err(_) => continue,
            };
            let Some(entries) = entries else { continue };
            if entries.len() > MAX_ENTRIES_PER_PAGE || entries.len() > MAX_ENTRIES_TOTAL - examined { result.complete = false; break; }
            examined += entries.len();
            for entry in entries {
                let Object::Reference(id) = entry else { continue };
                let count = result.counts.entry(*id).or_insert(0);
                *count = count.saturating_add(1);
                if let Some(array) = array { result.member_of.entry(*id).or_insert(array); }
            }
        }
        result
    }

    /// `Ok` when `id` is referenced exactly once from one page's `/Annots` in the whole document.
    pub fn once(&self, id: ObjectId) -> Result<(), ShapeReason> {
        if !self.complete { return Err(NOT_COUNTED); }
        let shared = self.member_of.get(&id).is_some_and(|array| self.shared_arrays.contains(array));
        match self.counts.get(&id) { None => Err(NOT_ON_PAGE), Some(1) if !shared => Ok(()), Some(_) => Err(LISTED_MORE_THAN_ONCE) }
    }
}

/// S2 for one object, apart from which page it is on: a dictionary object at exactly `id` (no reference chain),
/// one of the five shape subtypes, not one of the app's own, referenced exactly once.
pub fn addressable(document: &Document, counts: &ReferenceCounts, id: ObjectId, app_owned: &HashSet<ObjectId>) -> Result<(), ShapeReason> {
    if app_owned.contains(&id) { return Err(APP_OWNED); }
    let Some(Object::Dictionary(annotation)) = document.objects.get(&id) else { return Err(MISSING) };
    if annotation.get(b"Subtype").ok().and_then(|value| value.as_name().ok()).and_then(ShapeKind::from_subtype).is_none() { return Err(NOT_A_SHAPE); }
    counts.once(id)
}

/// The survey's read budget (S3).
#[derive(Debug)]
pub struct ReadBudget { remaining: usize, exhausted: bool }
impl Default for ReadBudget { fn default() -> Self { Self { remaining: MAX_SURVEY_SHAPE_NUMBERS, exhausted: false } } }
impl ReadBudget {
    #[cfg(test)]
    pub fn with(remaining: usize) -> Self { Self { remaining, exhausted: false } }
    /// Takes `cost` from the budget, or spends it for good: once one read does not fit, no later one is made.
    fn take(&mut self, cost: usize) -> bool {
        if self.exhausted || cost > self.remaining { self.exhausted = true; return false; }
        self.remaining -= cost;
        true
    }
}

/// The numbers the strict read of `annotation` could convert: the lengths of every array it reads (`/Rect`, `/L`,
/// `/Vertices`, `/RD`, `/C`, `/IC`, `/LE`, `/Border`, and `/BS /D`), each found in constant time.
fn read_cost(document: &Document, annotation: &lopdf::Dictionary) -> usize {
    let length = |value: &Object| document.dereference(value).ok().and_then(|(_, value)| value.as_array().ok()).map_or(0, Vec::len);
    let arrays = [b"Rect".as_slice(), b"L", b"Vertices", b"RD", b"C", b"IC", b"LE", b"Border"].iter().filter_map(|key| annotation.get(key).ok()).map(length).fold(0usize, usize::saturating_add);
    let dash = annotation.get(b"BS").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok()).and_then(|style| style.get(b"D").ok()).and_then(|value| value.as_array().ok()).map_or(0, Vec::len);
    arrays.saturating_add(dash)
}

/// What may be offered for the listed shape behind `entry` (an `/Annots` entry). `app_owned` are the app's own
/// annotation objects.
pub fn shape_access(document: &Document, entry: &Object, counts: &ReferenceCounts, app_owned: &HashSet<ObjectId>, budget: &mut ReadBudget) -> ShapeAccess {
    let Object::Reference(id) = entry else { return ShapeAccess::refused(None, INLINE) };
    let object = Some(AnnotationRef::from(*id));
    if let Err(reason) = addressable(document, counts, *id, app_owned) { return ShapeAccess::refused(object, reason); }
    let Some(Object::Dictionary(annotation)) = document.objects.get(id) else { return ShapeAccess::refused(object, MISSING) };
    if !budget.take(read_cost(document, annotation)) { return ShapeAccess::refused(object, BUDGET); }
    let foreign = match read_foreign_shape(document, annotation) { Ok(foreign) => foreign, Err(message) => return ShapeAccess::refused(object, reason_for(&message)) };
    let moving = if annotation.has(b"Path") { Access::refused(reason_for(PATH_MOVE)) } else { Access::ALLOWED };
    let styling = match style_refusal(document, annotation, &foreign) { Ok(None) => Access::ALLOWED, Ok(Some(message)) | Err(message) => Access::refused(reason_for(&message)) };
    ShapeAccess { object, rect: Some(foreign.shape.rect), moving, styling }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation_shape_patch::tests::foreign_shape;
    use crate::annotations::survey;
    use lopdf::{dictionary, Dictionary};

    const KINDS: [ShapeKind; 5] = [ShapeKind::Square, ShapeKind::Circle, ShapeKind::Line, ShapeKind::Polygon, ShapeKind::PolyLine];

    fn shapes(document: &Document) -> Vec<ShapeAccess> {
        survey(document, &HashSet::new()).pages.into_iter().flatten().filter_map(|entry| entry.shape).collect()
    }

    fn only(document: &Document) -> ShapeAccess {
        let mut found = shapes(document);
        assert_eq!(found.len(), 1, "{found:?}");
        found.remove(0)
    }

    fn closed(access: &ShapeAccess) -> bool {
        [access.moving.reason, access.styling.reason].into_iter().flatten().all(|reason| STRICT_REASONS.contains(&reason) || SURVEY_REASONS.contains(&reason))
    }

    #[test]
    fn a_plain_foreign_shape_of_each_kind_is_offered_for_both_edits_with_its_object_and_rect() {
        for kind in KINDS {
            let (document, id, _) = foreign_shape(kind, |_| {});
            let access = only(&document);
            assert_eq!(access.object, Some(AnnotationRef::from(id)), "{kind:?}");
            assert_eq!(access.rect, Some(CropBox { left: 100.0, bottom: 500.0, right: 200.0, top: 560.0 }));
            assert_eq!((access.moving, access.styling), (Access::ALLOWED, Access::ALLOWED), "{kind:?}");
        }
        let (document, _, _) = foreign_shape(ShapeKind::Square, |_| {});
        let listed = survey(&document, &HashSet::new());
        assert!(listed.pages[0].iter().all(|entry| entry.shape.is_some()), "a shape always carries its access");
    }

    /// SM7 S1: the P2-10 hostile cases, each run through the survey, give only reasons from the closed table, and
    /// each refusal names its own entry rather than the generic one.
    #[test]
    fn every_hostile_shape_gets_a_reason_from_the_closed_table() {
        type Extra = Box<dyn Fn(&mut Dictionary)>;
        let set = |key: &'static str, value: Object| -> Extra { Box::new(move |shape: &mut Dictionary| shape.set(key, value.clone())) };
        let names = |values: &[&str]| Object::Array(values.iter().map(|name| Object::Name(name.as_bytes().to_vec())).collect());
        let cases: Vec<(&str, ShapeKind, Extra, bool, bool)> = vec![
            ("NaN in /L", ShapeKind::Line, set("L", vec![Object::Real(f32::NAN), 510.into(), 190.into(), 550.into()].into()), false, false),
            ("/L with 3 numbers", ShapeKind::Line, set("L", vec![110.into(), 510.into(), 190.into()].into()), false, false),
            ("/L with a string", ShapeKind::Line, set("L", vec![110.into(), 510.into(), 190.into(), Object::string_literal("550")].into()), false, false),
            ("no /L", ShapeKind::Line, Box::new(|shape: &mut Dictionary| { shape.remove(b"L"); }), false, false),
            ("odd vertex count", ShapeKind::PolyLine, set("Vertices", vec![110.into(), 510.into(), 190.into()].into()), false, false),
            ("4,097 vertices", ShapeKind::Polygon, set("Vertices", (0..4_097 * 2).map(|index| Object::Real(110.0 + (index % 50) as f32)).collect::<Vec<_>>().into()), false, false),
            ("coordinate past 1e7", ShapeKind::Polygon, set("Vertices", vec![110.into(), 510.into(), Object::Real(2.0e7), 510.into(), 150.into(), 550.into()].into()), false, false),
            ("negative /RD", ShapeKind::Circle, set("RD", vec![Object::Real(-1.0), 0.into(), 0.into(), 0.into()].into()), false, false),
            ("/RD insets meet", ShapeKind::Square, set("RD", vec![50.into(), 0.into(), 50.into(), 0.into()].into()), false, false),
            ("/RD with 3 numbers", ShapeKind::Square, set("RD", vec![1.into(), 1.into(), 1.into()].into()), false, false),
            ("/LE as a string", ShapeKind::Line, set("LE", Object::string_literal("OpenArrow")), false, false),
            ("/LE unknown", ShapeKind::Line, set("LE", names(&["Spiral", "None"])), false, false),
            ("/LE on a Square", ShapeKind::Square, set("LE", names(&["None", "None"])), false, false),
            ("/IC with 2 components", ShapeKind::Square, set("IC", vec![0.into(), 1.into()].into()), false, false),
            ("/C above 1", ShapeKind::Circle, set("C", vec![Object::Real(1.5)].into()), false, false),
            ("/BS /W over 100", ShapeKind::Polygon, set("BS", dictionary! { "W" => 101, "S" => "S" }.into()), false, false),
            ("/CA above 1", ShapeKind::Line, set("CA", Object::Real(1.5)), false, false),
            ("malformed /Border", ShapeKind::Square, set("Border", vec![0.into(), Object::string_literal("v"), 1.into()].into()), false, false),
            ("empty /Rect", ShapeKind::Square, set("Rect", vec![100.into(), 500.into(), 100.into(), 560.into()].into()), false, false),
            ("/Rect with a name", ShapeKind::Circle, set("Rect", vec![100.into(), 500.into(), Object::Name(b"x".to_vec()), 560.into()].into()), false, false),
            ("/BE", ShapeKind::Square, set("BE", dictionary! { "S" => "C" }.into()), true, false),
            ("/BM", ShapeKind::Polygon, set("BM", "Multiply".into()), true, false),
            ("/OC", ShapeKind::Circle, set("OC", dictionary! { "Type" => "OCG" }.into()), true, false),
            ("/Measure", ShapeKind::Line, set("Measure", dictionary! { "Type" => "Measure" }.into()), true, false),
            ("/Path", ShapeKind::PolyLine, set("Path", vec![Object::Array(vec![1.into(), 2.into()])].into()), false, false),
            ("/LL", ShapeKind::Line, set("LL", 5.into()), true, false),
            ("/Cap true", ShapeKind::Line, set("Cap", true.into()), true, false),
            ("/IT PolygonCloud", ShapeKind::Polygon, set("IT", "PolygonCloud".into()), true, false),
            ("/Rotate 90", ShapeKind::Square, set("Rotate", 90.into()), true, false),
            ("Apple Preview", ShapeKind::Square, set("AAPL:Hash", Object::string_literal("secret text")), true, false),
            ("split opacity", ShapeKind::Circle, set("ca", Object::Real(0.3)), true, false),
            ("bevelled /BS", ShapeKind::Square, set("BS", dictionary! { "W" => 2, "S" => "B" }.into()), true, false),
            ("dashed legacy /Border", ShapeKind::Line, set("Border", vec![0.into(), 0.into(), 2.into(), Object::Array(vec![3.into()])].into()), true, false),
            ("rounded /Border", ShapeKind::Square, Box::new(|shape: &mut Dictionary| { shape.remove(b"BS"); shape.set("Border", vec![2.into(), 2.into(), 1.into()]); }), true, false),
            ("nine-entry dash", ShapeKind::Square, set("BS", dictionary! { "W" => 2, "S" => "D", "D" => vec![Object::from(1); 9] }.into()), true, false),
            ("not a shape", ShapeKind::Square, set("Subtype", "Ink".into()), false, false),
        ];
        for (label, kind, extra, moves, styles) in cases {
            let (document, _, _) = foreign_shape(kind, extra);
            let found = shapes(&document);
            if label == "not a shape" { assert!(found.is_empty(), "an Ink is not offered as a shape"); continue; }
            let [access] = found.as_slice() else { panic!("{label}: {found:?}") };
            assert_eq!((access.moving.allowed, access.styling.allowed), (moves, styles), "{label}: {access:?}");
            assert!(closed(access), "{label}: {access:?}");
            for reason in [access.moving.reason, access.styling.reason].into_iter().flatten() {
                assert_ne!(reason, UNREADABLE, "{label}: the table should name this refusal");
                assert!(!reason.text.contains("secret"), "{label}: no document text");
            }
        }
    }

    /// SM7 S1: every message in `annotation_shape_patch.rs` outside its tests is in `STRICT_REASONS`, so a new
    /// message cannot reach the survey without a fixed entry; formatted ones are listed for each constant key.
    #[test]
    fn every_strict_read_message_is_in_the_closed_table() {
        let source = include_str!("annotation_shape_patch.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        let mut messages = Vec::new();
        for piece in code.split('"').skip(1).step_by(2) {
            let message = piece.starts_with("The ") || piece.starts_with("This ") || piece.starts_with("Only ");
            if message && piece.ends_with('.') { messages.push(piece.to_owned()); }
        }
        assert!(messages.len() >= 30, "{messages:?}");
        let patch_time = ["A shape patch changed a key outside its allow-list. Nothing was changed.", "A shape patch changed the border style beyond its width. Nothing was changed.", "The shape is not an annotation dictionary.", "The move distance is invalid.", "The moved shape would leave the allowed coordinate range.", "The annotation has an invalid date.", "Only lines and polylines have line endings."];
        for message in messages {
            if patch_time.contains(&message.as_str()) { continue; }
            if message.contains("{}") {
                let keys: &[&str] = if message.starts_with("This shape uses") { &["BE", "BM", "OC", "Measure", "Path"] } else if message.starts_with("This line has a leader") { &["LL", "LLE", "LLO", "CP", "CO"] } else { &["C", "IC"] };
                for key in keys { let text = message.replace("{}", key); assert_ne!(reason_for(&text), UNREADABLE, "{text}"); }
            } else {
                assert_ne!(reason_for(&message), UNREADABLE, "missing from STRICT_REASONS: {message}");
            }
        }
        let mut codes = HashSet::new();
        assert!(STRICT_REASONS.iter().chain(SURVEY_REASONS).all(|reason| codes.insert(reason.code)), "codes are unique");
        assert_eq!(reason_for("The shape has an out-of-range /Secret."), UNREADABLE, "an unknown message never passes through");
    }

    /// SM7 S2: a shape is offered only through one indirect reference, counted across the whole document.
    #[test]
    fn a_shape_listed_twice_inline_or_through_a_shared_array_is_not_offered() {
        // Twice on one page.
        let (mut twice, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        let page = twice.get_pages()[&1];
        twice.get_dictionary_mut(page).unwrap().set("Annots", vec![id.into(), id.into()]);
        assert_eq!(only(&twice).moving.reason, Some(LISTED_MORE_THAN_ONCE));
        // On two pages.
        let (mut two_pages, id, _) = foreign_shape(ShapeKind::Line, |_| {});
        let pages_id = two_pages.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        let second = two_pages.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Annots" => vec![id.into()] });
        let first = two_pages.get_pages()[&1];
        let pages = two_pages.get_dictionary_mut(pages_id).unwrap();
        pages.set("Kids", vec![first.into(), second.into()]); pages.set("Count", 2);
        let access = only(&two_pages);
        assert_eq!((access.moving.allowed, access.styling.allowed, access.styling.reason), (false, false, Some(LISTED_MORE_THAN_ONCE)));
        // One indirect /Annots array shared by two pages: each entry is on both pages.
        let (mut shared, id, _) = foreign_shape(ShapeKind::Circle, |_| {});
        let array = shared.add_object(vec![Object::Reference(id)]);
        let pages_id = shared.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        let first = shared.get_pages()[&1];
        shared.get_dictionary_mut(first).unwrap().set("Annots", array);
        let second = shared.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Annots" => array });
        let pages = shared.get_dictionary_mut(pages_id).unwrap();
        pages.set("Kids", vec![first.into(), second.into()]); pages.set("Count", 2);
        assert_eq!(only(&shared).moving.reason, Some(LISTED_MORE_THAN_ONCE));
        // An indirect array on one page only is fine.
        let (mut single, id, _) = foreign_shape(ShapeKind::Circle, |_| {});
        let array = single.add_object(vec![Object::Reference(id)]);
        let page = single.get_pages()[&1];
        single.get_dictionary_mut(page).unwrap().set("Annots", array);
        assert!(only(&single).moving.allowed);
        // Inline in /Annots: listed, never offered.
        let (mut inline, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        let dictionary = inline.get_dictionary(id).unwrap().clone();
        let page = inline.get_pages()[&1];
        inline.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Dictionary(dictionary)]);
        assert_eq!(only(&inline), ShapeAccess::refused(None, INLINE));
    }

    /// SM7 S2 and S6: the checks a command repeats on its own, for a reference the frontend sends back.
    #[test]
    fn addressable_needs_the_exact_generation_a_plain_dictionary_a_shape_and_not_the_apps_own() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Polygon, |_| {});
        let counts = ReferenceCounts::of(&document);
        let none = HashSet::new();
        assert_eq!(addressable(&document, &counts, id, &none), Ok(()));
        assert_eq!(addressable(&document, &counts, (id.0, id.1 + 1), &none), Err(MISSING), "another generation");
        assert_eq!(addressable(&document, &counts, (id.0 + 100, 0), &none), Err(MISSING), "no such object");
        assert_eq!(addressable(&document, &counts, id, &HashSet::from([id])), Err(APP_OWNED));
        let popup = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Popup", "Parent" => id });
        assert_eq!(addressable(&document, &counts, popup, &none), Err(NOT_A_SHAPE), "a popup is never a shape");
        let unlisted = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square" });
        assert_eq!(addressable(&document, &counts, unlisted, &none), Err(NOT_ON_PAGE), "not in any /Annots");
        let chained = document.add_object(Object::Reference(id));
        assert_eq!(addressable(&document, &counts, chained, &none), Err(MISSING), "a reference chain is not followed");
        let incomplete = ReferenceCounts::default();
        assert_eq!(addressable(&document, &incomplete, id, &none), Err(NOT_COUNTED));
        let wire: AnnotationRef = serde_json::from_str(r#"{"number":7,"generation":0}"#).unwrap();
        assert_eq!(wire.object_id(), (7, 0));
        assert!(serde_json::from_str::<AnnotationRef>(r#"{"number":7,"generation":0,"page":1}"#).is_err(), "unknown fields refuse");
        assert!(serde_json::from_str::<AnnotationRef>(r#"{"number":-1,"generation":0}"#).is_err());
        assert!(serde_json::from_str::<AnnotationRef>(r#"{"number":7,"generation":70000}"#).is_err());
    }

    /// SM7 S3: one 4,096-vertex array shared by many polygons is charged in full for each read, so the survey's
    /// total stays within its budget and the shapes past it are refused, not read.
    #[test]
    fn a_shared_vertex_array_is_charged_per_read_and_the_budget_holds() {
        let (mut document, first, _) = foreign_shape(ShapeKind::Polygon, |_| {});
        let vertices = document.add_object((0..4_096 * 2).map(|index| Object::Real(110.0 + (index % 80) as f32)).collect::<Vec<_>>());
        document.get_dictionary_mut(first).unwrap().set("Rect", vec![100.into(), 500.into(), 200.into(), 600.into()]);
        let template = document.get_dictionary(first).unwrap().clone();
        let mut entries = Vec::new();
        for _ in 0..200 {
            let mut copy = template.clone();
            copy.set("Vertices", vertices);
            entries.push(Object::Reference(document.add_object(copy)));
        }
        let page = document.get_pages()[&1];
        document.get_dictionary_mut(page).unwrap().set("Annots", entries);
        let found = shapes(&document);
        assert_eq!(found.len(), 200);
        let read = found.iter().filter(|access| access.moving.reason != Some(BUDGET)).count();
        let per_read = 8_192 + 4 + 3 + 3;
        assert_eq!(read, MAX_SURVEY_SHAPE_NUMBERS / per_read, "reads stop at the budget");
        assert!(read * per_read <= MAX_SURVEY_SHAPE_NUMBERS);
        assert!(found[read..].iter().all(|access| access.moving.reason == Some(BUDGET) && access.styling.reason == Some(BUDGET) && access.rect.is_none()));
        let mut small = ReadBudget::with(10);
        let (square, _, _) = foreign_shape(ShapeKind::Square, |_| {});
        let counts = ReferenceCounts::of(&square);
        let entry = square.get_dictionary(square.get_pages()[&1]).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].clone();
        assert!(shape_access(&square, &entry, &counts, &HashSet::new(), &mut small).moving.allowed, "a square reads 4 + 3 + 3 numbers");
        assert_eq!(shape_access(&square, &entry, &counts, &HashSet::new(), &mut small).moving.reason, Some(BUDGET), "the budget is spent");
    }

    /// Code review 8a P2: a page's offered shapes are mapped in one call however many it lists, a mapping failure
    /// lists them with no rectangle instead of failing the list, and nothing is mapped when nothing is offered.
    #[test]
    fn a_page_of_shapes_is_mapped_in_one_call_and_a_failure_leaves_rects_empty() {
        let (document, _, _) = foreign_shape(ShapeKind::Square, |_| {});
        let offered = only(&document);
        let mut not_offered = offered.clone();
        not_offered.refuse_all(BUDGET);
        let accesses = (0..500).map(|index| if index % 5 == 4 { None } else if index % 5 == 3 { Some(&not_offered) } else { Some(&offered) }).collect::<Vec<_>>();
        let shown = crate::annotation_model::DisplayRect { x: 0.1, y: 0.2, width: 0.3, height: 0.4 };
        let mut calls = Vec::new();
        let views = page_shape_views(accesses.iter().copied(), None, |rects| { calls.push(rects.len()); Ok(vec![Some(shown.clone()); rects.len()]) });
        assert_eq!(calls, vec![300], "one call for the page's 300 offered shapes");
        assert_eq!(views.len(), 500);
        for (index, view) in views.iter().enumerate() {
            match index % 5 { 4 => assert!(view.is_none()), 3 => assert!(view.as_ref().unwrap().rect.is_none()), _ => assert_eq!(format!("{:?}", view.as_ref().unwrap().rect), format!("{:?}", Some(&shown))) }
        }
        for failing in [Err("The point is outside the range the app can map.".to_owned()), Ok(vec![Some(shown.clone()); 299])] {
            let views = page_shape_views(accesses.iter().copied(), None, |_| failing.clone());
            assert_eq!(views.len(), 500);
            assert!(views.iter().flatten().all(|view| view.rect.is_none()), "no rectangle, and the list still holds every shape");
            assert_eq!(views.iter().flatten().filter(|view| view.moving.allowed && view.styling.allowed).count(), 300, "the offers are kept");
        }
        let views = page_shape_views(accesses.iter().copied(), Some(DOCUMENT), |_| panic!("nothing is offered, so nothing is mapped"));
        assert!(views.iter().flatten().all(|view| view.rect.is_none() && view.moving.reason == Some(DOCUMENT) && view.styling.reason == Some(DOCUMENT)));
    }

    /// S3: once one read does not fit, the budget stays spent, so a later read that would fit what is left is still
    /// refused.
    #[test]
    fn an_exhausted_budget_stays_exhausted() {
        let entry_of = |document: &Document| document.get_dictionary(document.get_pages()[&1]).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].clone();
        let (large, _, _) = foreign_shape(ShapeKind::Polygon, |shape| shape.set("Vertices", (0..40).map(|index| Object::Real(110.0 + index as f32)).collect::<Vec<_>>()));
        let (square, _, _) = foreign_shape(ShapeKind::Square, |_| {});
        let mut budget = ReadBudget::with(15);
        assert_eq!(shape_access(&large, &entry_of(&large), &ReferenceCounts::of(&large), &HashSet::new(), &mut budget).moving.reason, Some(BUDGET), "40 vertex numbers do not fit 15");
        let access = shape_access(&square, &entry_of(&square), &ReferenceCounts::of(&square), &HashSet::new(), &mut budget);
        assert_eq!((access.moving.reason, access.styling.reason, access.rect), (Some(BUDGET), Some(BUDGET), None), "a square's 10 numbers would fit, but the budget is spent");
        let mut fresh = ReadBudget::with(15);
        assert!(shape_access(&square, &entry_of(&square), &ReferenceCounts::of(&square), &HashSet::new(), &mut fresh).moving.allowed, "the same square reads on a fresh budget of 15");
    }

    /// The counts are incomplete, and nothing is offered, when a page has more `/Annots` entries than the survey
    /// examines.
    #[test]
    fn past_the_entry_limits_nothing_is_offered() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        let mut entries = vec![Object::Reference(id)];
        entries.extend(std::iter::repeat_n(Object::Null, MAX_ENTRIES_PER_PAGE));
        let page = document.get_pages()[&1];
        document.get_dictionary_mut(page).unwrap().set("Annots", entries);
        assert_eq!(ReferenceCounts::of(&document).once(id), Err(NOT_COUNTED));
        assert_eq!(only(&document).styling.reason, Some(NOT_COUNTED));
    }
}
