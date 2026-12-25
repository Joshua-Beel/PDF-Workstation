//! Shapes in the editing plan (SM3 P2-10 slice 8b; SM7 wiring ruling `sm7-ruling-annot-p2-10-wiring`, S7 to S18):
//! the app's own shapes made in this session (`AppShape`), the net patch to another app's shape (`ShapePatch`),
//! their plan checks, and the replay `annotation_write::write` runs.
//!
//! - S7, S8: a foreign dictionary is changed only by `replay`, which checks the target first (`check_target`: in that
//!   page's `/Annots` as an indirect reference, addressable under S2, still the same subtype with the same `/Rect`)
//!   and then calls `move_foreign_shape` and `restyle_foreign_shape`, which re-run the strict read. Any refusal fails
//!   the whole render or save.
//! - S11, S12, S13: at most one patch per object in the whole plan, never a no-op; a change is merged into the net
//!   patch (`net_patch`) and the net patch is replayed from scratch; replay is move (when the delta is not zero), then
//!   restyle (when any style value is set), with the patch's own `modified` date as `now`.
//! - S16: app shapes count with notes, highlights and drawings toward the 1,000 app objects and their vertices toward
//!   the 2,097,152-point document total; patches are capped at the journal's 4,096.
use crate::annotation_model::{add_document_points, is_uuid, valid_pdf_date};
use crate::annotation_shape_owned::ExactShape;
use crate::annotation_shape_patch::{move_foreign_shape, read_foreign_shape, restyle_foreign_shape, ForeignShape, ShapeStyle};
use crate::annotation_shape_survey::{addressable, ReferenceCounts, ShapeAccess, NOT_ON_PAGE};
use crate::annotation_shapes::{fitted_rect, validate_shape, LineEnding, Shape, ShapeKind, MAX_SHAPE_COORDINATE, MAX_SHAPE_WIDTH};
use crate::editor::{CropBox, PageSpec};
use lopdf::{Document, Object, ObjectId};
use std::collections::HashSet;

/// Patches to other apps' shapes in one plan: the recovery journal's per-record cap.
pub const MAX_SHAPE_PATCHES: usize = 4_096;
/// The largest net move on either axis, in points: the recovery journal's bound.
pub const MAX_PATCH_DELTA: f32 = 2.0e7;

/// One of the app's own shapes in the editing plan: a service-made UUID v4 `/NM`, the shape in source-page space
/// with the `/Rect` the writer gives it (`fitted_rect`), and its service-clock dates. No author.
#[derive(Clone, Debug, PartialEq)]
pub struct AppShape { pub id: String, pub shape: Shape, pub created: String, pub modified: String }

/// The net move and restyle of another app's shape, keyed by its object id in the source bytes, which never change
/// during a session. `kind` and `before` (the strict read's normalised `/Rect` of the unpatched object) are a
/// fingerprint the writer checks again. Each `Some` in `style` replaces that value; `modified` is the date the
/// replay writes as `/M`.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapePatch { pub object: ObjectId, pub kind: ShapeKind, pub before: CropBox, pub dx: f32, pub dy: f32, pub style: ShapeStyle, pub modified: String }

impl ShapePatch {
    pub fn moves(&self) -> bool { self.dx != 0.0 || self.dy != 0.0 }
    pub fn restyles(&self) -> bool { self.style != ShapeStyle::default() }
}

fn valid_colour(colour: &[f32]) -> bool { matches!(colour.len(), 0 | 1 | 3 | 4) && colour.iter().all(|value| (0.0..=1.0).contains(value)) }
fn in_range(value: f32) -> bool { value.is_finite() && value.abs() <= MAX_SHAPE_COORDINATE }

/// SM7 N2 on 7e71faa: a restyle never leaves another app's closed shape drawing nothing.
pub(crate) const CLOSED_SHAPE_NEEDS_PAINT: &str = "A rectangle, oval or polygon needs a visible line or a fill colour.";

/// Whether `shape` is a rectangle, oval or polygon with neither a line nor a fill to draw it.
pub(crate) fn closed_paint_missing(shape: &Shape) -> bool {
    matches!(shape.kind, ShapeKind::Square | ShapeKind::Circle | ShapeKind::Polygon) && shape.interior.is_empty() && (shape.stroke.is_empty() || !(shape.width > 0.0))
}

/// The refusal for a line or polyline without a stroke: it needs a stroke colour and a width above 0, because a fill
/// does not draw the line itself (code review P3 2 on `fd7a02c`). This also refuses one that would still draw
/// something: with an interior colour and a closed ending (ClosedArrow, Square, Diamond, Circle...) only the ending
/// head would be filled, with no line.
pub const OPEN_SHAPE_NEEDS_STROKE: &str = "A line or polyline needs a stroke colour and a width above 0.";
/// Whether `shape` is a line or polyline with no stroke to draw it.
pub fn open_stroke_missing(shape: &Shape) -> bool { matches!(shape.kind, ShapeKind::Line | ShapeKind::PolyLine) && (shape.stroke.is_empty() || !(shape.width > 0.0)) }

/// Checks an app shape on its own: UUID, both dates, `validate_shape`, a stroke or fill colour, an opacity above 0,
/// and a `/Rect` equal to the one the writer gives it, so the plan and the saved annotation agree.
pub fn validate_app_shape(shape: &AppShape) -> Result<(), String> {
    if !is_uuid(&shape.id) { return Err("A shape needs a UUID annotation ID.".into()); }
    if !valid_pdf_date(&shape.created) || !valid_pdf_date(&shape.modified) { return Err("The annotation has an invalid date.".into()); }
    validate_shape(&shape.shape)?;
    if shape.shape.stroke.is_empty() && shape.shape.interior.is_empty() { return Err("A new shape needs a stroke or fill colour.".into()); }
    if open_stroke_missing(&shape.shape) { return Err(OPEN_SHAPE_NEEDS_STROKE.into()); }
    if !(shape.shape.opacity > 0.0) { return Err("A new shape needs an opacity above 0.".into()); }
    if fitted_rect(&shape.shape)? != shape.shape.rect { return Err("The shape's rectangle is not the one the app draws it in.".into()); }
    Ok(())
}

/// Checks a patch on its own (no document): a finite delta within 2e7, a finite non-empty fingerprint within 1e7, a
/// valid date, at least one change, and style values in range (colours with 0, 1, 3 or 4 components in 0 to 1, a
/// width in 0 to 100, endings only on a Line or PolyLine, and no empty stroke or zero width on those two).
pub fn validate_shape_patch(patch: &ShapePatch) -> Result<(), String> {
    // Object 0 is the head of the free list, never an annotation; the journal refuses it too (J1).
    if patch.object.0 == 0 { return Err("The shape patch names an invalid object.".into()); }
    if ![patch.dx, patch.dy].iter().all(|value| value.is_finite() && value.abs() <= MAX_PATCH_DELTA) { return Err("The move distance is invalid.".into()); }
    let before = patch.before;
    if ![before.left, before.bottom, before.right, before.top].into_iter().all(in_range) || before.right <= before.left || before.top <= before.bottom { return Err("The shape patch has an invalid rectangle.".into()); }
    if !valid_pdf_date(&patch.modified) { return Err("The annotation has an invalid date.".into()); }
    if !patch.moves() && !patch.restyles() { return Err("A shape patch changes nothing.".into()); }
    let style = &patch.style;
    if style.stroke.as_deref().is_some_and(|colour| !valid_colour(colour)) || style.interior.as_deref().is_some_and(|colour| !valid_colour(colour)) { return Err("The shape colour is out of range.".into()); }
    if style.width.is_some_and(|width| !(width.is_finite() && (0.0..=MAX_SHAPE_WIDTH).contains(&width))) { return Err("The shape width is out of range.".into()); }
    let open = matches!(patch.kind, ShapeKind::Line | ShapeKind::PolyLine);
    if style.endings.is_some() && !open { return Err("Only lines and polylines have line endings.".into()); }
    if open && (style.stroke.as_ref().is_some_and(Vec::is_empty) || style.width.is_some_and(|width| !(width > 0.0))) { return Err(OPEN_SHAPE_NEEDS_STROKE.into()); }
    Ok(())
}

/// The survey's access to another app's shape with the page's planned move applied to its `/Rect`, so the list shows
/// the shape where the page now draws it (P2-10 8c). The survey reads the unpatched source.
pub(crate) fn moved_access(access: &ShapeAccess, patches: &[ShapePatch]) -> ShapeAccess {
    let mut access = access.clone();
    // A validated page holds its patches strictly ascending by object id (SM7 N3 on 7e71faa).
    let patch = access.object.and_then(|object| patches.binary_search_by_key(&object.object_id(), |patch| patch.object).ok().map(|position| &patches[position]));
    if let (Some(patch), Some(rect)) = (patch, access.rect.as_mut()) {
        rect.left += patch.dx; rect.right += patch.dx; rect.bottom += patch.dy; rect.top += patch.dy;
        if let Some(line) = access.line.as_mut() { for point in line { *point = (point.0 + patch.dx, point.1 + patch.dy); } }
        if let Some(endings) = patch.style.endings { access.arrow = endings != [LineEnding::None; 2]; }
    }
    access
}

/// The shape part of `annotation_model::validate_plan`: app shapes join `ids`, `count` and `points`; patches are
/// checked one by one, strictly ascending by object id within a page (the journal's canonical order), at most one per
/// object in the whole plan (S11), and at most `MAX_SHAPE_PATCHES` in all. Returns the patched objects, which the
/// text box patches may not name again.
pub fn validate_plan_shapes<'a>(plan: &'a [PageSpec], ids: &mut HashSet<&'a String>, count: &mut usize, points: &mut usize) -> Result<HashSet<ObjectId>, String> {
    for shape in plan.iter().flat_map(|page| &page.shapes) {
        validate_app_shape(shape)?;
        if !ids.insert(&shape.id) { return Err("The PDF contains duplicate annotation IDs. Commenting is unavailable.".into()); }
        *count += 1;
        add_document_points(points, shape.shape.points.len())?;
    }
    let mut objects = HashSet::new();
    for page in plan {
        if page.shape_patches.windows(2).any(|pair| pair[0].object >= pair[1].object) { return Err("The shape patches are out of order.".into()); }
        for patch in &page.shape_patches {
            validate_shape_patch(patch)?;
            if !objects.insert(patch.object) { return Err("A shape can have only one change in the plan.".into()); }
        }
    }
    if objects.len() > MAX_SHAPE_PATCHES { return Err("This document is limited to 4,096 changed shapes from other apps.".into()); }
    Ok(objects)
}

/// What the writer and the commands need to check a patch target, taken from the document before it is changed: the
/// reference counts over every page's `/Annots` (S2), and the app's own annotation objects and popups.
pub(crate) struct PatchTargets { pub(crate) counts: ReferenceCounts, pub(crate) app_owned: HashSet<ObjectId> }

impl PatchTargets {
    pub(crate) fn of(document: &Document, owned: &crate::comments::Owned) -> Self {
        Self { counts: ReferenceCounts::of(document), app_owned: owned.app.keys().chain(owned.popups.values()).copied().collect() }
    }
    /// Why a restyle may not replace the look of `annotation` (`structure_guard::TagLinks`).
    pub(crate) fn look_refusal(&self, document: &Document, annotation: &lopdf::Dictionary) -> Option<&'static str> { self.counts.look_refusal(document, annotation) }
}

/// The unpatched foreign shape behind `object` on `page_id` (S2, S6, S8): an indirect entry of that page's `/Annots`,
/// addressable (a dictionary at exactly that id, one of the five subtypes, not the app's own, referenced once in the
/// whole document), and readable by the strict read. Every refusal is fixed text.
pub(crate) fn target(document: &Document, page_id: ObjectId, object: ObjectId, targets: &PatchTargets) -> Result<ForeignShape, String> {
    let listed = crate::comments::page_annots(document, page_id)?.is_some_and(|(_, entries)| entries.iter().any(|entry| *entry == Object::Reference(object)));
    if !listed { return Err(NOT_ON_PAGE.text.into()); }
    addressable(document, &targets.counts, object, &targets.app_owned).map_err(|reason| reason.text.to_owned())?;
    let Some(Object::Dictionary(annotation)) = document.objects.get(&object) else { return Err("This shape is not a plain annotation object in the document.".into()) };
    read_foreign_shape(document, annotation)
}

/// `target`, plus the fingerprint: the object must still read as `patch.kind` with exactly `patch.before` (f32 bits).
pub(crate) fn check_target(document: &Document, page_id: ObjectId, patch: &ShapePatch, targets: &PatchTargets) -> Result<ForeignShape, String> {
    let foreign = target(document, page_id, patch.object, targets)?;
    let same = |a: CropBox, b: CropBox| [a.left, a.bottom, a.right, a.top].map(f32::to_bits) == [b.left, b.bottom, b.right, b.top].map(f32::to_bits);
    if foreign.shape.kind != patch.kind || !same(foreign.shape.rect, patch.before) { return Err("The shape no longer matches the PDF. Nothing was changed.".into()); }
    Ok(foreign)
}

/// Replays one net patch on `document` (S8, S13): `check_target`, then the move when the delta is not zero, then the
/// restyle when any style value is set, each with `patch.modified` as `now`. The caller discards the document on an
/// error, so a refusal never leaves a partial result.
///
/// `own` is the target when it was one of the app's own shapes exactly as loaded (SM7 M1): it is written again in the
/// app's form (M4) instead, with a `/Rect` that follows the new line, since it holds nothing of another program's.
pub(crate) fn replay(document: &mut Document, page_id: ObjectId, patch: &ShapePatch, targets: &PatchTargets, own: Option<&ExactShape>) -> Result<(), String> {
    validate_shape_patch(patch)?;
    check_target(document, page_id, patch, targets)?;
    if let Some(own) = own { return crate::annotation_shape_owned::rewrite(document, page_id, own, patch); }
    if patch.moves() { move_foreign_shape(document, patch.object, patch.dx, patch.dy, &patch.modified)?; }
    if patch.restyles() {
        if let Some(reason) = document.get_dictionary(patch.object).ok().and_then(|annotation| targets.look_refusal(document, annotation)) { return Err(reason.into()); }
        restyle_foreign_shape(document, patch.object, &patch.style, &patch.modified)?;
    }
    Ok(())
}

/// One change to another app's shape, as a command asks for it: a source-space move, or new style values.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PatchChange { Move(f32, f32), Style(ShapeStyle) }

/// The net patch after `change` (S11, S12): the current patch for this object, if any, with the move added or the
/// style values replaced. A style value equal to the source shape's own is dropped, so restyling back to the
/// original keeps the original appearance. `None` when nothing is left to change. `modified` is `now`.
pub(crate) fn net_patch(current: Option<&ShapePatch>, object: ObjectId, original: &Shape, change: &PatchChange, now: &str) -> Result<Option<ShapePatch>, String> {
    let mut patch = current.cloned().unwrap_or(ShapePatch { object, kind: original.kind, before: original.rect, dx: 0.0, dy: 0.0, style: ShapeStyle::default(), modified: now.to_owned() });
    match change {
        PatchChange::Move(dx, dy) => {
            if !(dx.is_finite() && dy.is_finite()) { return Err("The move distance is invalid.".into()); }
            patch.dx += dx; patch.dy += dy;
        }
        PatchChange::Style(style) => {
            if let Some(stroke) = &style.stroke { patch.style.stroke = (stroke != &original.stroke).then(|| stroke.clone()); }
            if let Some(interior) = &style.interior { patch.style.interior = (interior != &original.interior).then(|| interior.clone()); }
            if let Some(width) = style.width { patch.style.width = (width != original.width).then_some(width); }
            if let Some(endings) = style.endings { patch.style.endings = (endings != original.endings).then_some(endings); }
        }
    }
    patch.modified = now.to_owned();
    Ok((patch.moves() || patch.restyles()).then_some(patch))
}

/// Whether two patches make the same change (everything but the date).
pub(crate) fn same_change(first: &ShapePatch, second: &ShapePatch) -> bool {
    (first.object, first.kind, first.dx.to_bits(), first.dy.to_bits(), &first.style) == (second.object, second.kind, second.dx.to_bits(), second.dy.to_bits(), &second.style)
        && [first.before.left, first.before.bottom, first.before.right, first.before.top].map(f32::to_bits) == [second.before.left, second.before.bottom, second.before.right, second.before.top].map(f32::to_bits)
}

/// The journal forms of app shapes and shape patches (SM5 journal v4 design §1 and §3; SM3's slice S3). One for one,
/// floats bit for bit, so a restored session journals the same record. The journal checks bounds and order when it
/// decodes; restore maps back and runs `validate_plan` and the writer's checks (S8) on the result.
pub(crate) mod journal {
    use super::*;
    use crate::recovery_journal::{PointBlob, RecoveryLineEnding, RecoveryPatch, RecoveryPatchSubtype, RecoveryRect, RecoveryShape, RecoveryShapeKind};

    fn kind(kind: ShapeKind) -> RecoveryShapeKind {
        match kind { ShapeKind::Square => RecoveryShapeKind::Square, ShapeKind::Circle => RecoveryShapeKind::Circle, ShapeKind::Line => RecoveryShapeKind::Line, ShapeKind::Polygon => RecoveryShapeKind::Polygon, ShapeKind::PolyLine => RecoveryShapeKind::Polyline }
    }
    fn restored_kind(kind: RecoveryShapeKind) -> ShapeKind {
        match kind { RecoveryShapeKind::Square => ShapeKind::Square, RecoveryShapeKind::Circle => ShapeKind::Circle, RecoveryShapeKind::Line => ShapeKind::Line, RecoveryShapeKind::Polygon => ShapeKind::Polygon, RecoveryShapeKind::Polyline => ShapeKind::PolyLine }
    }
    fn subtype(kind: ShapeKind) -> RecoveryPatchSubtype {
        match kind { ShapeKind::Square => RecoveryPatchSubtype::Square, ShapeKind::Circle => RecoveryPatchSubtype::Circle, ShapeKind::Line => RecoveryPatchSubtype::Line, ShapeKind::Polygon => RecoveryPatchSubtype::Polygon, ShapeKind::PolyLine => RecoveryPatchSubtype::Polyline }
    }
    fn ending(ending: LineEnding) -> RecoveryLineEnding {
        match ending {
            LineEnding::None => RecoveryLineEnding::None, LineEnding::Square => RecoveryLineEnding::Square, LineEnding::Circle => RecoveryLineEnding::Circle, LineEnding::Diamond => RecoveryLineEnding::Diamond, LineEnding::OpenArrow => RecoveryLineEnding::OpenArrow,
            LineEnding::ClosedArrow => RecoveryLineEnding::ClosedArrow, LineEnding::Butt => RecoveryLineEnding::Butt, LineEnding::ROpenArrow => RecoveryLineEnding::ROpenArrow, LineEnding::RClosedArrow => RecoveryLineEnding::RClosedArrow, LineEnding::Slash => RecoveryLineEnding::Slash,
        }
    }
    fn restored_ending(ending: RecoveryLineEnding) -> LineEnding {
        match ending {
            RecoveryLineEnding::None => LineEnding::None, RecoveryLineEnding::Square => LineEnding::Square, RecoveryLineEnding::Circle => LineEnding::Circle, RecoveryLineEnding::Diamond => LineEnding::Diamond, RecoveryLineEnding::OpenArrow => LineEnding::OpenArrow,
            RecoveryLineEnding::ClosedArrow => LineEnding::ClosedArrow, RecoveryLineEnding::Butt => LineEnding::Butt, RecoveryLineEnding::ROpenArrow => LineEnding::ROpenArrow, RecoveryLineEnding::RClosedArrow => LineEnding::RClosedArrow, RecoveryLineEnding::Slash => LineEnding::Slash,
        }
    }
    fn rect(rect: CropBox) -> RecoveryRect { RecoveryRect { left: rect.left, bottom: rect.bottom, right: rect.right, top: rect.top } }
    fn restored_rect(rect: RecoveryRect) -> CropBox { CropBox { left: rect.left, bottom: rect.bottom, right: rect.right, top: rect.top } }

    pub(crate) fn shape(shape: &AppShape) -> RecoveryShape {
        let typed = &shape.shape;
        RecoveryShape { id: shape.id.clone(), kind: kind(typed.kind), rect: rect(typed.rect), inset: typed.inset, points: PointBlob(typed.points.clone()), stroke: typed.stroke.clone(), interior: typed.interior.clone(),
            width: typed.width, opacity: typed.opacity, dash: typed.dash.clone(), endings: typed.endings.map(ending), created: shape.created.clone(), modified: shape.modified.clone() }
    }
    pub(crate) fn restored_shape(shape: &RecoveryShape) -> AppShape {
        AppShape { id: shape.id.clone(), shape: Shape { kind: restored_kind(shape.kind), rect: restored_rect(shape.rect), inset: shape.inset, points: shape.points.0.clone(), stroke: shape.stroke.clone(), interior: shape.interior.clone(),
            width: shape.width, opacity: shape.opacity, dash: shape.dash.clone(), endings: shape.endings.map(restored_ending) }, created: shape.created.clone(), modified: shape.modified.clone() }
    }
    pub(crate) fn patch(patch: &ShapePatch) -> RecoveryPatch {
        RecoveryPatch { number: patch.object.0, generation: patch.object.1, subtype: subtype(patch.kind), before: rect(patch.before), dx: patch.dx, dy: patch.dy,
            stroke: patch.style.stroke.clone(), interior: patch.style.interior.clone(), width: patch.style.width, endings: patch.style.endings.map(|endings| endings.map(ending)), modified: patch.modified.clone() }
    }
    /// A shape patch back from the journal. A patch to another app's drawing (`ink`) is not a shape patch; this build
    /// does not restore those (P2-7c), so `restorable_here` refuses such a record before this is reached.
    pub(crate) fn restored_patch(patch: &RecoveryPatch) -> Result<ShapePatch, String> {
        let kind = match patch.subtype {
            RecoveryPatchSubtype::Ink => return Err(crate::recovery_store::UNRESTORABLE_RECORD_NOTICE.into()),
            RecoveryPatchSubtype::Square => ShapeKind::Square, RecoveryPatchSubtype::Circle => ShapeKind::Circle, RecoveryPatchSubtype::Line => ShapeKind::Line,
            RecoveryPatchSubtype::Polygon => ShapeKind::Polygon, RecoveryPatchSubtype::Polyline => ShapeKind::PolyLine,
        };
        let style = ShapeStyle { stroke: patch.stroke.clone(), interior: patch.interior.clone(), width: patch.width, endings: patch.endings.map(|endings| endings.map(restored_ending)) };
        Ok(ShapePatch { object: (patch.number, patch.generation), kind, before: restored_rect(patch.before), dx: patch.dx, dy: patch.dy, style, modified: patch.modified.clone() })
    }
}

#[cfg(test)]
#[path = "annotation_shape_plan_tests.rs"]
mod tests;
