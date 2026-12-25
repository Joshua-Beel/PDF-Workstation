//! Typed patches to other apps' shapes (Square, Circle, Line, Polygon, PolyLine; SM3 P2-10 commit 3). Replayed by
//! `annotation_write::write` from the editing plan's `ShapePatch` entries (P2-10 8b, `annotation_shape_plan.rs`).
//!
//! The rules are SM7's ruling `sm7-ruling-annot-p2-10-shapes` (provisional 2026-12-05, final after the census):
//! - C1, C6: `read_foreign_shape` is the strict editable read. Every value the generator uses is typed and bounded:
//!   `/Rect`, `/L` (4 numbers), `/Vertices` (an even count, 2 to 4,096 vertices), `/RD` (4 numbers at least 0 whose
//!   insets do not meet), `/C` and `/IC` (0, 1, 3 or 4 components in 0 to 1), `/CA` in 0 to 1, `/BS /W` in 0 to 100,
//!   and `/LE` (a direct array of exactly 2 direct names from the fixed list, Line and PolyLine only). Coordinates
//!   stay within 1e7. A value outside these refuses both a move and a style edit.
//! - C2 and F1 to F5: a style edit is refused when the shape has something the generator does not draw (see
//!   `style_refusal`). A move is refused only by `/Path`.
//! - C3, C4: a style edit replaces `/AP` with exactly `<< /N new >>`, a stream generated from the typed values, and
//!   never reads, modifies or deletes the old appearance; pruning drops it only when nothing else refers to it.
//! - C5: a move writes only `/Rect`, `/L` or `/Vertices`, and `/M`, shifted by one finite delta; `/RD`, the
//!   leader-line keys, `/Rotate` and the old `/AP` stay as they were. A style edit writes only `/C`, `/IC`, `/LE`,
//!   `/BS` (its `/W`), `/AP`, `/M` and removes `/AS`; `/BS` apart from `/W` stays identical. Every other key, `/IT`,
//!   `/DA`, `/DS`, `AAPL:*` and unknown keys included, is checked unchanged after each patch.
//!
//! For the wiring (C6 to C8): the document-level refusals (signed, encrypted, forms, tagged, page labels,
//! threads) go on the patch path before these functions; a style edit drops saved appearance bytes, so the next
//! save is a full rewrite with prune, failing closed; and the UI says the shape is redrawn by the app from its
//! saved values and that Undo restores it.
use crate::annotation_model::valid_pdf_date;
use crate::annotation_shapes::{shape_appearance, validate_dash, LineEnding, Shape, ShapeKind, MAX_SHAPE_COORDINATE, MAX_SHAPE_VERTICES, MAX_SHAPE_WIDTH, NOT_FIT};
use crate::editor::CropBox;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};

/// `/BS` is compared without its `/W` (`same_border_apart_from_width`), so a style edit can change only the width.
const STYLE_KEYS: &[&[u8]] = &[b"C", b"IC", b"LE", b"BS", b"AP", b"AS", b"M"];

/// The typed intents a style edit accepts, per subtype (SM7 F1): `/IT /LineArrow` on a Line draws nothing of its
/// own (the arrow is `/LE`). Every other intent refuses; adding one comes back to SM7.
const SHAPE_INTENTS: &[(ShapeKind, &[u8])] = &[(ShapeKind::Line, b"LineArrow")];

/// Keys whose look the generator does not draw (C2): any of them refuses a style edit. `/Path` also refuses a move.
const UNDRAWN_KEYS: &[&[u8]] = &[b"BE", b"BM", b"OC", b"Measure", b"Path"];
/// Leader lines and captions on a Line (C2): any of them refuses a style edit. `/Cap` refuses unless it is `false`.
const LINE_UNDRAWN_KEYS: &[&[u8]] = &[b"LL", b"LLE", b"LLO", b"CP", b"CO"];

/// Another app's shape, read with the strict editable validation. `shape` holds the typed values the generator
/// would use; `border` is kept apart because only a style edit cares about it.
#[derive(Debug)]
pub(crate) struct ForeignShape { pub shape: Shape, pub border: Border }

/// How the border is drawn, as far as a style edit is concerned.
#[derive(Debug, PartialEq)]
pub(crate) enum Border { Solid, Dashed(Vec<f32>), Refused(&'static str) }

fn number(document: &Document, value: &Object) -> Result<f32, String> {
    document.dereference(value).ok().and_then(|(_, value)| value.as_float().ok()).filter(|value| value.is_finite()).ok_or_else(|| "The shape has a non-number where a number belongs.".to_owned())
}

fn numbers(document: &Document, value: &Object) -> Result<Vec<f32>, String> {
    let (_, value) = document.dereference(value).map_err(|_| "The shape has an unreadable array.".to_owned())?;
    value.as_array().map_err(|_| "The shape has a non-array where an array belongs.".to_owned())?.iter().map(|value| number(document, value)).collect()
}

fn coordinate(value: f32) -> bool { value.is_finite() && value.abs() <= MAX_SHAPE_COORDINATE }

fn colour(document: &Document, annotation: &Dictionary, key: &[u8]) -> Result<Vec<f32>, String> {
    let Ok(value) = annotation.get(key) else { return Ok(Vec::new()) };
    let colour = numbers(document, value)?;
    if !matches!(colour.len(), 0 | 1 | 3 | 4) || colour.iter().any(|value| !(0.0..=1.0).contains(value)) { return Err(format!("The shape has an out-of-range /{}.", String::from_utf8_lossy(key))); }
    Ok(colour)
}

fn border_style(document: &Document, annotation: &Dictionary) -> Result<Option<Dictionary>, String> {
    match annotation.get(b"BS") {
        Err(_) => Ok(None),
        Ok(value) => document.dereference(value).ok().and_then(|(_, value)| value.as_dict().ok().cloned()).map(Some).ok_or_else(|| "The shape has an unreadable border style.".to_owned()),
    }
}

/// The legacy `/Border [h v w (dash)]`: its width, and the reason a style edit refuses it, if any (F5.3: non-zero
/// corner radii, or a non-empty dash array). A malformed one is an error.
fn legacy_border(document: &Document, annotation: &Dictionary) -> Result<(Option<f32>, Option<&'static str>), String> {
    let Ok(value) = annotation.get(b"Border") else { return Ok((None, None)) };
    let (_, value) = document.dereference(value).map_err(|_| "The shape has an unreadable /Border.".to_owned())?;
    let entries = value.as_array().map_err(|_| "The shape has a malformed /Border.".to_owned())?;
    if !(3..=4).contains(&entries.len()) { return Err("The shape has a malformed /Border.".into()); }
    let (horizontal, vertical, width) = (number(document, &entries[0])?, number(document, &entries[1])?, number(document, &entries[2])?);
    let dashed = match entries.get(3) {
        None => false,
        Some(dash) => !document.dereference(dash).ok().and_then(|(_, dash)| dash.as_array().ok()).ok_or("The shape has a malformed /Border dash.")?.is_empty(),
    };
    let refusal = if dashed { Some("This shape has a dashed legacy border, which the app cannot redraw.") }
        else if horizontal != 0.0 || vertical != 0.0 { Some("This shape has rounded border corners, which the app cannot redraw.") }
        else { None };
    Ok((Some(width), refusal))
}

/// The border style a style edit would redraw (Q2): `/S /S` or absent is solid; `/S /D` takes `/D`, a direct array
/// of direct numbers within Q2's bounds, or `[3]` when absent. Anything else is refused.
fn border_kind(style: Option<&Dictionary>) -> Border {
    let Some(style) = style else { return Border::Solid };
    match style.get(b"S") {
        Err(_) => Border::Solid,
        Ok(Object::Name(name)) if name == b"S" => Border::Solid,
        Ok(Object::Name(name)) if name == b"D" => {
            let dash = match style.get(b"D") {
                Err(_) => vec![3.0],
                Ok(Object::Array(values)) => match values.iter().map(|value| match value { Object::Integer(_) | Object::Real(_) => value.as_float().ok(), _ => None }).collect::<Option<Vec<f32>>>() {
                    Some(dash) => dash,
                    None => return Border::Refused("This shape's dash pattern is malformed, so the app cannot redraw it."),
                },
                Ok(_) => return Border::Refused("This shape's dash pattern is not a plain array, so the app cannot redraw it."),
            };
            if validate_dash(&dash).is_err() { return Border::Refused("This shape's dash pattern is out of range, so the app cannot redraw it."); }
            Border::Dashed(dash)
        }
        Ok(Object::Name(_)) => Border::Refused("This shape has a beveled, inset, underlined or unknown border style, which the app cannot redraw."),
        Ok(_) => Border::Refused("This shape has a malformed border style."),
    }
}

/// `/LE` on a Line or PolyLine: a direct array of exactly 2 direct names from the fixed list (C1). Absent is
/// `[None, None]`. Any other subtype carrying `/LE` is refused.
fn line_endings(kind: ShapeKind, annotation: &Dictionary) -> Result<[LineEnding; 2], String> {
    let Ok(value) = annotation.get(b"LE") else { return Ok([LineEnding::None; 2]) };
    if !matches!(kind, ShapeKind::Line | ShapeKind::PolyLine) { return Err("Only lines and polylines have line endings (/LE).".into()); }
    let Object::Array(values) = value else { return Err("The shape's line endings (/LE) are not a plain array of two names.".into()) };
    let endings = values.iter().map(|value| match value { Object::Name(name) => LineEnding::from_name(name), _ => None }).collect::<Option<Vec<_>>>();
    match endings.as_deref() { Some(&[start, end]) => Ok([start, end]), _ => Err("The shape's line endings (/LE) are not two known names.".into()) }
}

/// The strict editable read (C1, C6). See the module notes for what is checked.
pub(crate) fn read_foreign_shape(document: &Document, annotation: &Dictionary) -> Result<ForeignShape, String> {
    let kind = annotation.get(b"Subtype").and_then(Object::as_name).ok().and_then(ShapeKind::from_subtype).ok_or("Only rectangles, ovals, lines, polygons and polylines can be patched here.")?;
    let rect = numbers(document, annotation.get(b"Rect").map_err(|_| "The shape has no /Rect.".to_owned())?)?;
    if rect.len() != 4 || !rect.iter().all(|value| coordinate(*value)) { return Err("The shape has an invalid /Rect.".into()); }
    let rect = CropBox { left: rect[0].min(rect[2]), bottom: rect[1].min(rect[3]), right: rect[0].max(rect[2]), top: rect[1].max(rect[3]) };
    if rect.right <= rect.left || rect.top <= rect.bottom { return Err("The shape has an empty /Rect.".into()); }
    let points = match kind {
        ShapeKind::Square | ShapeKind::Circle => Vec::new(),
        ShapeKind::Line => {
            let line = numbers(document, annotation.get(b"L").map_err(|_| "The line has no /L.".to_owned())?)?;
            if line.len() != 4 { return Err("The line's /L does not have exactly 4 numbers.".into()); }
            vec![(line[0], line[1]), (line[2], line[3])]
        }
        ShapeKind::Polygon | ShapeKind::PolyLine => {
            let vertices = numbers(document, annotation.get(b"Vertices").map_err(|_| "The shape has no /Vertices.".to_owned())?)?;
            if vertices.len() % 2 != 0 { return Err("The shape's /Vertices has an odd count.".into()); }
            let least = if kind == ShapeKind::Polygon { 3 } else { 2 };
            if !(least..=MAX_SHAPE_VERTICES).contains(&(vertices.len() / 2)) { return Err("The shape has too few vertices, or more than 4,096.".into()); }
            vertices.as_chunks::<2>().0.iter().map(|&[x, y]| (x, y)).collect()
        }
    };
    if !points.iter().all(|&(x, y)| coordinate(x) && coordinate(y)) { return Err("The shape has a point outside the allowed range.".into()); }
    let inset = match (kind, annotation.get(b"RD")) {
        (ShapeKind::Square | ShapeKind::Circle, Ok(value)) => {
            let inset = numbers(document, value)?;
            let [left, bottom, right, top] = <[f32; 4]>::try_from(inset).map_err(|_| "The shape's /RD does not have exactly 4 numbers.".to_owned())?;
            if [left, bottom, right, top].iter().any(|value| *value < 0.0) { return Err("The shape has a negative /RD.".into()); }
            if left + right >= rect.right - rect.left || bottom + top >= rect.top - rect.bottom { return Err("The shape's /RD insets meet.".into()); }
            [left, bottom, right, top]
        }
        _ => [0.0; 4],
    };
    let stroke = colour(document, annotation, b"C")?;
    let interior = colour(document, annotation, b"IC")?;
    let (border_width, legacy_refusal) = legacy_border(document, annotation)?;
    let style = border_style(document, annotation)?;
    let width = match style.as_ref().and_then(|style| style.get(b"W").ok().cloned()) { Some(value) => number(document, &value)?, None if style.is_none() => border_width.unwrap_or(1.0), None => 1.0 };
    if !(0.0..=MAX_SHAPE_WIDTH).contains(&width) { return Err("The shape has an out-of-range /BS /W.".into()); }
    let opacity = match annotation.get(b"CA") { Ok(value) => number(document, value)?, Err(_) => 1.0 };
    if !(0.0..=1.0).contains(&opacity) { return Err("The shape has an out-of-range /CA.".into()); }
    let endings = line_endings(kind, annotation)?;
    let border = match legacy_refusal { Some(reason) => Border::Refused(reason), None => border_kind(style.as_ref()) };
    let dash = match &border { Border::Dashed(dash) => Some(dash.clone()), _ => None };
    Ok(ForeignShape { shape: Shape { kind, rect, inset, points, stroke, interior, width, opacity, dash, endings }, border })
}

/// Why a style edit is refused, if it is (C2, F1, F2, F4): an undrawn key, a leader line or caption on a Line, an
/// intent outside `SHAPE_INTENTS`, a `/Rotate` other than a direct 0, an Apple Preview key, a `/ca` that differs
/// from `/CA`, or a border the generator does not draw. `/DA`, `/DS` and unknown keys refuse nothing (F3). The survey
/// (`annotation_shape_survey`) calls it too, and maps each message to a fixed reason, so a new message here needs an
/// entry in its `STRICT_REASONS` (a test there checks).
pub(crate) fn style_refusal(document: &Document, annotation: &Dictionary, foreign: &ForeignShape) -> Result<Option<String>, String> {
    let kind = foreign.shape.kind;
    if let Some(key) = UNDRAWN_KEYS.iter().find(|key| annotation.has(key)) { return Ok(Some(format!("This shape uses /{}, which the app cannot redraw.", String::from_utf8_lossy(key)))); }
    if kind == ShapeKind::Line {
        if let Some(key) = LINE_UNDRAWN_KEYS.iter().find(|key| annotation.has(key)) { return Ok(Some(format!("This line has a leader line or caption (/{}), which the app cannot redraw.", String::from_utf8_lossy(key)))); }
        if annotation.get(b"Cap").is_ok_and(|value| !matches!(value, Object::Boolean(false))) { return Ok(Some("This line has a caption (/Cap), which the app cannot redraw.".into())); }
    }
    if let Ok(intent) = annotation.get(b"IT") {
        let listed = matches!(intent, Object::Name(name) if SHAPE_INTENTS.iter().any(|(listed_kind, listed)| *listed_kind == kind && listed == name));
        if !listed { return Ok(Some("This shape has an intent (/IT) whose look the app cannot reproduce.".into())); }
    }
    if annotation.get(b"Rotate").is_ok_and(|value| !matches!(value, Object::Integer(0))) { return Ok(Some("This shape is rotated (/Rotate), which the app cannot redraw.".into())); }
    if annotation.iter().any(|(key, _)| key.starts_with(b"AAPL:")) { return Ok(Some("This shape was made in Apple Preview; edit it there.".into())); }
    if let Ok(value) = annotation.get(b"ca") { if (number(document, value)? - foreign.shape.opacity).abs() > f32::EPSILON { return Ok(Some("This shape has different stroke and fill opacity, which the app cannot redraw.".into())); } }
    if let Border::Refused(reason) = foreign.border { return Ok(Some(reason.into())); }
    Ok(None)
}

/// What an annotation's `/F` forbids (PDF 32000-1 table 165; SM7 N1 on 7e71faa). ReadOnly and Locked refuse a move and
/// a restyle; LockedContents refuses only an edit that redraws what the annotation shows; an `/F` that is not a whole
/// number refuses everything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FlagLock { Unreadable, ReadOnly, Locked, Contents }

/// The annotation's `/F`: 0 when absent, `None` when it is not a whole number.
pub(crate) fn annotation_flags(document: &Document, annotation: &Dictionary) -> Option<i64> {
    let Ok(value) = annotation.get(b"F") else { return Some(0) };
    document.dereference(value).ok().and_then(|(_, value)| value.as_i64().ok())
}

pub(crate) fn flag_lock(document: &Document, annotation: &Dictionary, redraws: bool) -> Option<FlagLock> {
    match annotation_flags(document, annotation) {
        None => Some(FlagLock::Unreadable),
        Some(flags) if flags & 64 != 0 => Some(FlagLock::ReadOnly),
        Some(flags) if flags & 128 != 0 => Some(FlagLock::Locked),
        Some(flags) if redraws && flags & 512 != 0 => Some(FlagLock::Contents),
        Some(_) => None,
    }
}

/// The fixed refusal of a move (`redraws` false) or a restyle (`redraws` true) of a shape its `/F` protects.
pub(crate) fn shape_lock_refusal(document: &Document, annotation: &Dictionary, redraws: bool) -> Option<&'static str> {
    flag_lock(document, annotation, redraws).map(|lock| match lock {
        FlagLock::Unreadable => "This shape has unreadable flags (/F), so the app does not change it.",
        FlagLock::ReadOnly => "This shape is marked read-only, so the app does not change it.",
        FlagLock::Locked => "This shape is locked, so the app does not move or restyle it.",
        FlagLock::Contents => "This shape has locked contents, so the app does not restyle it.",
    })
}

fn date(now: &str) -> Result<Object, String> {
    if !valid_pdf_date(now) { return Err("The annotation has an invalid date.".into()); }
    Ok(Object::String(now.as_bytes().to_vec(), StringFormat::Literal))
}

/// After a patch, every key outside `allowed` must be exactly as before, and none may have appeared or gone.
fn only_allowed_changed(before: &Dictionary, after: &Dictionary, allowed: &[&[u8]]) -> Result<(), String> {
    let outside = |dictionary: &Dictionary| dictionary.iter().filter(|(key, _)| !allowed.contains(&key.as_slice())).map(|(key, value)| (key.clone(), format!("{value:?}"))).collect::<std::collections::BTreeMap<_, _>>();
    if outside(before) != outside(after) { return Err("A shape patch changed a key outside its allow-list. Nothing was changed.".into()); }
    Ok(())
}

/// `/BS` before and after a style edit, each without `/W`, must be the same; a missing one counts as the solid
/// default the edit adds.
fn same_border_apart_from_width(document: &Document, before: &Dictionary, after: &Dictionary) -> Result<(), String> {
    let without_width = |annotation: &Dictionary| -> Result<String, String> {
        let mut style = border_style(document, annotation)?.unwrap_or_else(|| dictionary! { "Type" => "Border", "S" => "S" });
        style.remove(b"W");
        Ok(format!("{:?}", style.iter().map(|(key, value)| (key.clone(), format!("{value:?}"))).collect::<std::collections::BTreeMap<_, _>>()))
    };
    if without_width(before)? != without_width(after)? { return Err("A shape patch changed the border style beyond its width. Nothing was changed.".into()); }
    Ok(())
}

fn annotation(document: &Document, id: ObjectId) -> Result<Dictionary, String> {
    document.get_object(id).ok().and_then(|value| value.as_dict().ok().cloned()).ok_or_else(|| "The shape is not an annotation dictionary.".to_owned())
}

fn reals(values: &[f32]) -> Object { Object::Array(values.iter().map(|value| Object::Real(*value)).collect()) }

fn points_array(points: &[(f32, f32)]) -> Object { reals(&points.iter().flat_map(|&(x, y)| [x, y]).collect::<Vec<_>>()) }

/// Moves another app's shape by (`dx`, `dy`) points (C5): `/Rect`, and `/L` or `/Vertices`, shift by the same finite
/// delta, `/M` becomes `now`, and nothing else changes: `/RD`, the leader-line keys, `/Rotate`, `AAPL:*` keys and the
/// old `/AP` stay byte-identical. `/Rect` is written normalised (left, bottom, right, top, as reals), so a reversed
/// or integer `/Rect` changes form but not area (SM7 P3-2 on 52c2a78). Refused when `/Path` is present or the
/// result would leave 1e7.
pub(crate) fn move_foreign_shape(document: &mut Document, id: ObjectId, dx: f32, dy: f32, now: &str) -> Result<(), String> {
    let before = annotation(document, id)?;
    let foreign = read_foreign_shape(document, &before)?;
    if let Some(reason) = shape_lock_refusal(document, &before, false) { return Err(reason.into()); }
    if before.has(b"Path") { return Err("This shape uses /Path, which the app does not move.".into()); }
    if !(dx.is_finite() && dy.is_finite()) { return Err("The move distance is invalid.".into()); }
    let shape = &foreign.shape;
    let points = shape.points.iter().map(|&(x, y)| (x + dx, y + dy)).collect::<Vec<_>>();
    let rect = [shape.rect.left + dx, shape.rect.bottom + dy, shape.rect.right + dx, shape.rect.top + dy];
    if !rect.iter().copied().chain(points.iter().flat_map(|&(x, y)| [x, y])).all(coordinate) { return Err("The moved shape would leave the allowed coordinate range.".into()); }
    let mut after = before.clone();
    after.set("Rect", reals(&rect));
    let allowed: &[&[u8]] = match shape.kind {
        ShapeKind::Square | ShapeKind::Circle => &[b"Rect", b"M"],
        ShapeKind::Line => { after.set("L", points_array(&points)); &[b"Rect", b"L", b"M"] }
        ShapeKind::Polygon | ShapeKind::PolyLine => { after.set("Vertices", points_array(&points)); &[b"Rect", b"Vertices", b"M"] }
    };
    after.set("M", date(now)?);
    only_allowed_changed(&before, &after, allowed)?;
    document.objects.insert(id, Object::Dictionary(after));
    Ok(())
}

/// A style edit: each `Some` replaces that value. `stroke` is `/C` and `interior` `/IC` (an empty colour removes
/// `/IC`), `width` is `/BS /W`, `endings` is `/LE` (Line and PolyLine only).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ShapeStyle { pub stroke: Option<Vec<f32>>, pub interior: Option<Vec<f32>>, pub width: Option<f32>, pub endings: Option<[LineEnding; 2]> }

const OTHER_NOT_FIT: &str = "A shape from another app keeps its rectangle, and this line or arrowhead would not fit inside it. Nothing was changed.";

/// Changes the colours, width or line endings of another app's shape (C1 to C5). `/AP` becomes exactly
/// `<< /N new >>`, generated from the typed values with `/Rect` as its BBox; the old appearance objects are left as
/// they are, and `/AS` goes with the old `/AP`. Refused for the reasons in `style_refusal`, for a value out of
/// range, or when the drawn result would not fit `/Rect`, which this edit does not change.
pub(crate) fn restyle_foreign_shape(document: &mut Document, id: ObjectId, style: &ShapeStyle, now: &str) -> Result<(), String> {
    let before = annotation(document, id)?;
    let foreign = read_foreign_shape(document, &before)?;
    if style.stroke.is_none() && style.interior.is_none() && style.width.is_none() && style.endings.is_none() { return Err("Nothing to change.".into()); }
    if let Some(reason) = shape_lock_refusal(document, &before, true) { return Err(reason.into()); }
    if let Some(reason) = style_refusal(document, &before, &foreign)? { return Err(format!("{reason} Its colours and width stay as they are.")); }
    let mut shape = foreign.shape.clone();
    if let Some(stroke) = &style.stroke { shape.stroke = stroke.clone(); }
    if let Some(interior) = &style.interior { shape.interior = interior.clone(); }
    if let Some(width) = style.width { shape.width = width; }
    if let Some(endings) = style.endings {
        if !matches!(shape.kind, ShapeKind::Line | ShapeKind::PolyLine) { return Err("Only lines and polylines have line endings.".into()); }
        shape.endings = endings;
    }
    // SM7 INFO-1 on 0fa44e3: a restyle never leaves another app's line or polyline with no stroke to draw it.
    if crate::annotation_shape_plan::open_stroke_missing(&shape) { return Err(crate::annotation_shape_plan::OPEN_SHAPE_NEEDS_STROKE.into()); }
    // SM7 N2 on 7e71faa: nor a rectangle, oval or polygon with neither a line nor a fill.
    if crate::annotation_shape_plan::closed_paint_missing(&shape) { return Err(crate::annotation_shape_plan::CLOSED_SHAPE_NEEDS_PAINT.into()); }
    // SM7 C3: another app's `/Rect` is not grown, so a wider line or a larger head may not fit; say so.
    let (form, content) = shape_appearance(&shape).map_err(|error| if error == NOT_FIT { OTHER_NOT_FIT.into() } else { format!("{error} Nothing was changed.") })?;
    // Every check that can fail runs before the new stream is added (code review and SM7 P3 on 52c2a78).
    let modified = date(now)?;
    let mut border = border_style(document, &before)?.unwrap_or_else(|| dictionary! { "Type" => "Border", "S" => "S" });
    let appearance = document.add_object(Stream::new(form, content));
    let mut after = before.clone();
    if let Some(stroke) = &style.stroke { after.set("C", reals(stroke)); }
    match &style.interior { Some(interior) if interior.is_empty() => { after.remove(b"IC"); } Some(interior) => after.set("IC", reals(interior)), None => () }
    if let Some(endings) = style.endings { after.set("LE", Object::Array(endings.iter().map(|ending| Object::Name(ending.name().as_bytes().to_vec())).collect())); }
    border.set("W", Object::Real(shape.width));
    after.set("BS", border);
    after.set("AP", dictionary! { "N" => appearance });
    after.remove(b"AS");
    after.set("M", modified);
    let result = only_allowed_changed(&before, &after, STYLE_KEYS).and_then(|_| same_border_apart_from_width(document, &before, &after));
    if let Err(error) = result { document.objects.remove(&appearance); return Err(error); }
    document.objects.insert(id, Object::Dictionary(after));
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const NOW: &str = "D:20261205120000Z";
    const KINDS: [ShapeKind; 5] = [ShapeKind::Square, ShapeKind::Circle, ShapeKind::Line, ShapeKind::Polygon, ShapeKind::PolyLine];

    /// A page with one foreign shape of `kind` in Acrobat's shape: `/Rect` [100 500 200 560], a width-2 solid
    /// `/BS`, blue `/C`, yellow `/IC`, `/CA` 0.8, an appearance stream of its own (with `/D` and `/AS`), and author,
    /// structure and unknown keys. Line: `/L` from (110, 510) to (190, 550) with an OpenArrow start. Polygon and
    /// PolyLine: a triangle (110, 510), (190, 510), (150, 550); the PolyLine ends in a ClosedArrow.
    pub(crate) fn foreign_shape(kind: ShapeKind, extra: impl FnOnce(&mut Dictionary)) -> (Document, ObjectId, ObjectId) {
        let mut document = Document::with_version("1.7");
        let pages = document.new_object_id();
        let stream = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 100.into(), 60.into()], "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()] }, b"0 0 1 RG 2 w 1 1 98 58 re S".to_vec()));
        let mut shape = dictionary! { "Type" => "Annot", "Subtype" => kind.subtype(), "Rect" => vec![100.into(), 500.into(), 200.into(), 560.into()],
            "BS" => dictionary! { "W" => 2, "S" => "S" }, "C" => vec![0.into(), 0.into(), 1.into()], "IC" => vec![1.into(), 1.into(), 0.into()], "CA" => Object::Real(0.8), "F" => 4,
            "NM" => Object::string_literal("foreign-shape-1"), "T" => Object::string_literal("Reviewer"), "M" => Object::string_literal("D:20240101000000+01'00'"),
            "AP" => dictionary! { "N" => stream, "D" => stream }, "AS" => "Off", "StructParent" => 7, "XAppPrivate" => Object::string_literal("kept") };
        match kind {
            ShapeKind::Line => { shape.set("L", vec![110.into(), 510.into(), 190.into(), 550.into()]); shape.set("LE", vec![Object::Name(b"OpenArrow".to_vec()), Object::Name(b"None".to_vec())]); }
            ShapeKind::Polygon => shape.set("Vertices", vec![110.into(), 510.into(), 190.into(), 510.into(), 150.into(), 550.into()]),
            ShapeKind::PolyLine => { shape.set("Vertices", vec![110.into(), 510.into(), 190.into(), 510.into(), 150.into(), 550.into()]); shape.set("LE", vec![Object::Name(b"None".to_vec()), Object::Name(b"ClosedArrow".to_vec())]); }
            ShapeKind::Square | ShapeKind::Circle => (),
        }
        extra(&mut shape);
        let id = document.add_object(shape);
        let page = document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Annots" => vec![id.into()] });
        document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        document.trailer.set("Root", catalog);
        (document, id, stream)
    }

    fn get(document: &Document, id: ObjectId) -> Dictionary { document.get_dictionary(id).unwrap().clone() }
    fn red() -> ShapeStyle { ShapeStyle { stroke: Some(vec![1.0, 0.0, 0.0]), ..ShapeStyle::default() } }
    fn new_content(document: &Document, id: ObjectId) -> String {
        let ap = get(document, id).get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
        String::from_utf8(document.get_object(ap).unwrap().as_stream().unwrap().content.clone()).unwrap()
    }
    fn same(before: &Dictionary, after: &Dictionary, key: &[u8]) { assert_eq!(format!("{:?}", after.get(key).ok()), format!("{:?}", before.get(key).ok()), "{}", String::from_utf8_lossy(key)); }

    /// Asserts a style edit refuses and leaves the dictionary unchanged; `moves` says whether a move still works.
    fn refuses_style(label: &str, kind: ShapeKind, extra: impl Fn(&mut Dictionary), moves: bool) {
        let (mut document, id, _) = foreign_shape(kind, &extra);
        let before = format!("{:?}", get(&document, id));
        let objects = document.objects.len();
        assert!(restyle_foreign_shape(&mut document, id, &red(), NOW).is_err(), "{label}: style edit");
        assert_eq!(format!("{:?}", get(&document, id)), before, "{label}: nothing changed");
        assert_eq!(document.objects.len(), objects, "{label}: no object added");
        assert_eq!(move_foreign_shape(&mut document, id, 1.0, 1.0, NOW).is_ok(), moves, "{label}: move");
    }

    #[test]
    fn a_move_shifts_rect_and_geometry_and_keeps_everything_else_byte_identical() {
        for kind in KINDS {
            let (mut document, id, stream) = foreign_shape(kind, |shape| { shape.set("RD", vec![1.into(), 1.into(), 1.into(), 1.into()]); shape.set("Rotate", 90); shape.set("AAPL:Hash", Object::string_literal("h")); shape.set("LL", 5); });
            let (before, old_stream) = (get(&document, id), document.get_object(stream).unwrap().clone());
            move_foreign_shape(&mut document, id, 5.0, -10.0, NOW).unwrap();
            let after = get(&document, id);
            let moved = read_foreign_shape(&document, &after).unwrap().shape;
            assert_eq!(moved.rect, CropBox { left: 105.0, bottom: 490.0, right: 205.0, top: 550.0 }, "{kind:?}");
            let expected: Vec<(f32, f32)> = match kind { ShapeKind::Line => vec![(115.0, 500.0), (195.0, 540.0)], ShapeKind::Polygon | ShapeKind::PolyLine => vec![(115.0, 500.0), (195.0, 500.0), (155.0, 540.0)], _ => Vec::new() };
            assert_eq!(moved.points, expected, "{kind:?}");
            assert_eq!(format!("{:?}", document.get_object(stream).unwrap()), format!("{old_stream:?}"));
            assert_eq!(after.get(b"M").unwrap().as_str().unwrap(), NOW.as_bytes());
            for key in [b"AP".as_slice(), b"AS", b"RD", b"Rotate", b"AAPL:Hash", b"LL", b"BS", b"C", b"IC", b"CA", b"T", b"NM", b"StructParent", b"XAppPrivate", b"LE"] { same(&before, &after, key); }
        }
    }

    #[test]
    fn a_move_refuses_path_non_finite_or_out_of_range_results_and_changes_nothing() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Polygon, |shape| shape.set("Path", vec![Object::Array(vec![1.into(), 2.into()])]));
        let before = format!("{:?}", get(&document, id));
        assert!(move_foreign_shape(&mut document, id, 1.0, 1.0, NOW).is_err());
        assert_eq!(format!("{:?}", get(&document, id)), before);
        for kind in KINDS {
            let (mut plain, id, _) = foreign_shape(kind, |_| {});
            let before = format!("{:?}", get(&plain, id));
            for (dx, dy) in [(f32::NAN, 0.0), (0.0, f32::INFINITY), (1.0e7, 0.0), (0.0, -1.0e7 - 600.0)] { assert!(move_foreign_shape(&mut plain, id, dx, dy, NOW).is_err(), "{kind:?} {dx} {dy}"); }
            assert!(move_foreign_shape(&mut plain, id, 1.0, 1.0, "yesterday").is_err());
            assert_eq!(format!("{:?}", get(&plain, id)), before, "{kind:?}");
        }
    }

    #[test]
    fn a_style_edit_writes_a_new_fixed_key_appearance_and_leaves_the_old_stream_untouched() {
        for kind in KINDS {
            let (mut document, id, stream) = foreign_shape(kind, |shape| { shape.set("DA", Object::string_literal("/Helv 12 Tf 0 g")); shape.set("DS", Object::string_literal("font: 12pt")); });
            let (before, old_stream) = (get(&document, id), document.get_object(stream).unwrap().clone());
            restyle_foreign_shape(&mut document, id, &ShapeStyle { stroke: Some(vec![1.0, 0.0, 0.0]), width: Some(1.0), ..ShapeStyle::default() }, NOW).unwrap();
            let after = get(&document, id);
            let ap = after.get(b"AP").unwrap().as_dict().unwrap();
            assert_eq!(ap.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>(), vec![b"N".to_vec()], "{kind:?}: AP is exactly << /N new >>");
            let new = ap.get(b"N").unwrap().as_reference().unwrap();
            let form = &document.get_object(new).unwrap().as_stream().unwrap().dict;
            let mut keys = form.iter().map(|(key, _)| String::from_utf8_lossy(key).into_owned()).collect::<Vec<_>>(); keys.sort();
            assert_eq!(keys, ["BBox", "Length", "Resources", "Subtype", "Type"], "{kind:?}");
            assert_eq!(form.get(b"BBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>(), [100.0, 500.0, 200.0, 560.0]);
            assert_eq!(format!("{:?}", document.get_object(stream).unwrap()), format!("{old_stream:?}"), "{kind:?}: the old stream is never modified");
            assert!(!after.has(b"AS"));
            let read = read_foreign_shape(&document, &after).unwrap().shape;
            assert_eq!((read.stroke, read.width, read.opacity), (vec![1.0, 0.0, 0.0], 1.0, 0.8), "{kind:?}");
            assert!(new_content(&document, id).contains("1.000000 0.000000 0.000000 RG\n1.000000 1.000000 0.000000 rg\n1.000000 w"), "{kind:?}");
            for key in [b"DA".as_slice(), b"DS", b"Rect", b"CA", b"IC", b"T", b"NM", b"StructParent", b"XAppPrivate", b"L", b"Vertices", b"LE"] { same(&before, &after, key); }
        }
    }

    #[test]
    fn interior_and_endings_can_change_and_an_empty_interior_removes_ic() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        restyle_foreign_shape(&mut document, id, &ShapeStyle { interior: Some(Vec::new()), ..ShapeStyle::default() }, NOW).unwrap();
        assert!(!get(&document, id).has(b"IC"));
        assert!(!new_content(&document, id).contains(" rg"), "no fill");
        let (mut line, id, _) = foreign_shape(ShapeKind::Line, |_| {});
        restyle_foreign_shape(&mut line, id, &ShapeStyle { endings: Some([LineEnding::None, LineEnding::Diamond]), ..ShapeStyle::default() }, NOW).unwrap();
        assert_eq!(read_foreign_shape(&line, &get(&line, id)).unwrap().shape.endings, [LineEnding::None, LineEnding::Diamond]);
        let (mut square, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        assert!(restyle_foreign_shape(&mut square, id, &ShapeStyle { endings: Some([LineEnding::OpenArrow, LineEnding::None]), ..ShapeStyle::default() }, NOW).is_err());
        let (mut empty, id, _) = foreign_shape(ShapeKind::Circle, |_| {});
        assert!(restyle_foreign_shape(&mut empty, id, &ShapeStyle::default(), NOW).is_err(), "nothing to change");
    }

    #[test]
    fn every_c2_key_refuses_a_style_edit_and_only_path_refuses_a_move() {
        for kind in KINDS {
            refuses_style("BE", kind, |shape| shape.set("BE", dictionary! { "S" => "C", "I" => 1 }), true);
            refuses_style("BM", kind, |shape| shape.set("BM", "Multiply"), true);
            refuses_style("OC", kind, |shape| shape.set("OC", dictionary! { "Type" => "OCG" }), true);
            refuses_style("Measure", kind, |shape| shape.set("Measure", dictionary! { "Type" => "Measure" }), true);
            refuses_style("Path", kind, |shape| shape.set("Path", vec![Object::Array(vec![1.into(), 2.into()])]), false);
            refuses_style("ca", kind, |shape| shape.set("ca", Object::Real(0.3)), true);
            for style in ["B", "I", "U", "X"] { refuses_style(style, kind, |shape| shape.set("BS", dictionary! { "W" => 2, "S" => style }), true); }
            refuses_style("S not a name", kind, |shape| shape.set("BS", dictionary! { "W" => 2, "S" => Object::string_literal("S") }), true);
            refuses_style("dashed Border", kind, |shape| { shape.remove(b"BS"); shape.set("Border", vec![0.into(), 0.into(), 2.into(), Object::Array(vec![3.into()])]); }, true);
            refuses_style("dashed Border beside BS", kind, |shape| shape.set("Border", vec![0.into(), 0.into(), 2.into(), Object::Array(vec![3.into()])]), true);
        }
        for key in ["LL", "LLE", "LLO", "CP", "CO"] { refuses_style(key, ShapeKind::Line, |shape| shape.set(key, 1), true); }
        refuses_style("Cap true", ShapeKind::Line, |shape| shape.set("Cap", true), true);
        refuses_style("Cap not a boolean", ShapeKind::Line, |shape| shape.set("Cap", 1), true);
        let (mut capless, id, _) = foreign_shape(ShapeKind::Line, |shape| shape.set("Cap", false));
        assert!(restyle_foreign_shape(&mut capless, id, &red(), NOW).is_ok(), "/Cap false draws nothing");
        let (mut same_ca, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set("ca", Object::Real(0.8)));
        assert!(restyle_foreign_shape(&mut same_ca, id, &red(), NOW).is_ok(), "a /ca equal to /CA is drawn");
        let (mut leader_on_square, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set("LL", 5));
        assert!(restyle_foreign_shape(&mut leader_on_square, id, &red(), NOW).is_ok(), "leader keys mean nothing on a Square and are kept");
        assert_eq!(get(&leader_on_square, id).get(b"LL").unwrap().as_i64().unwrap(), 5);
    }

    #[test]
    fn f1_line_arrow_is_allowed_on_a_line_only_and_other_intents_refuse() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Line, |shape| shape.set("IT", "LineArrow"));
        restyle_foreign_shape(&mut document, id, &red(), NOW).unwrap();
        assert_eq!(get(&document, id).get(b"IT").unwrap().as_name().unwrap(), b"LineArrow", "kept unchanged");
        refuses_style("LineArrow on a Polygon", ShapeKind::Polygon, |shape| shape.set("IT", "LineArrow"), true);
        refuses_style("LineArrow as a string", ShapeKind::Line, |shape| shape.set("IT", Object::string_literal("LineArrow")), true);
        for (kind, intent) in [(ShapeKind::Line, "LineDimension"), (ShapeKind::Polygon, "PolygonCloud"), (ShapeKind::Polygon, "PolygonDimension"), (ShapeKind::PolyLine, "PolyLineDimension")] {
            refuses_style(intent, kind, |shape| shape.set("IT", intent), true);
        }
        refuses_style("LineArrow with a leader line", ShapeKind::Line, |shape| { shape.set("IT", "LineArrow"); shape.set("LL", 10); }, true);
    }

    #[test]
    fn f2_a_style_edit_needs_rotate_absent_or_a_direct_zero_and_a_move_keeps_it() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Line, |shape| shape.set("Rotate", 0));
        restyle_foreign_shape(&mut document, id, &red(), NOW).unwrap();
        assert_eq!(get(&document, id).get(b"Rotate").unwrap().as_i64().unwrap(), 0);
        refuses_style("Rotate 90", ShapeKind::Line, |shape| shape.set("Rotate", 90), true);
        refuses_style("Rotate 0.0", ShapeKind::Square, |shape| shape.set("Rotate", Object::Real(0.0)), true);
        let (mut indirect, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        let zero = indirect.add_object(Object::Integer(0));
        indirect.get_dictionary_mut(id).unwrap().set("Rotate", zero);
        assert!(restyle_foreign_shape(&mut indirect, id, &red(), NOW).is_err(), "an indirect /Rotate refuses");
    }

    #[test]
    fn f3_da_and_ds_are_kept_byte_identical_and_refuse_nothing() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Square, |shape| { shape.set("DA", Object::string_literal("/Helv 0 Tf 1 0 0 rg")); shape.set("DS", Object::string_literal("color:#FF0000")); });
        let before = get(&document, id);
        restyle_foreign_shape(&mut document, id, &red(), NOW).unwrap();
        move_foreign_shape(&mut document, id, 1.0, 1.0, NOW).unwrap();
        let after = get(&document, id);
        same(&before, &after, b"DA");
        same(&before, &after, b"DS");
        assert!(!new_content(&document, id).contains("Helv"), "never copied into the new appearance");
    }

    #[test]
    fn f4_an_apple_preview_key_refuses_a_style_edit_but_allows_a_move_that_keeps_it() {
        for key in ["AAPL:AKExtras", "AAPL:Hash"] {
            let (mut document, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set(key, Object::string_literal("x")));
            let error = restyle_foreign_shape(&mut document, id, &red(), NOW).unwrap_err();
            assert!(error.contains("Apple Preview"), "{error}");
            let before = get(&document, id);
            move_foreign_shape(&mut document, id, 2.0, 2.0, NOW).unwrap();
            same(&before, &get(&document, id), key.as_bytes());
        }
    }

    #[test]
    fn f5_named_cases_are_drawn_from_the_typed_keys() {
        // F5.1: no /BS and no /Border is width 1, solid; the edit adds /BS << /W 1 /S /S >>.
        let (mut line, id, _) = foreign_shape(ShapeKind::Line, |shape| shape.remove(b"BS").map(|_| ()).unwrap());
        assert_eq!(read_foreign_shape(&line, &get(&line, id)).unwrap().shape.width, 1.0);
        restyle_foreign_shape(&mut line, id, &red(), NOW).unwrap();
        let border = get(&line, id).get(b"BS").unwrap().as_dict().unwrap().clone();
        assert_eq!((border.get(b"W").unwrap().as_float().unwrap(), border.get(b"S").unwrap().as_name().unwrap()), (1.0, b"S".as_slice()));
        // F5.2: a Square with no /C draws no stroke, and is not inset by a width it does not stroke.
        let (mut square, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.remove(b"C").map(|_| ()).unwrap());
        restyle_foreign_shape(&mut square, id, &ShapeStyle { width: Some(4.0), ..ShapeStyle::default() }, NOW).unwrap();
        let content = new_content(&square, id);
        assert!(!content.contains("RG") && content.contains("100.000000 500.000000 100.000000 60.000000 re\nf"), "{content}");
        // F5.3: a 3-entry /Border gives the width; non-zero corner radii refuse.
        let (border_only, id, _) = foreign_shape(ShapeKind::Square, |shape| { shape.remove(b"BS"); shape.set("Border", vec![0.into(), 0.into(), 5.into()]); });
        assert_eq!(read_foreign_shape(&border_only, &get(&border_only, id)).unwrap().shape.width, 5.0);
        refuses_style("rounded corners", ShapeKind::Square, |shape| { shape.remove(b"BS"); shape.set("Border", vec![2.into(), 2.into(), 1.into()]); }, true);
        refuses_style("one rounded radius", ShapeKind::Square, |shape| shape.set("Border", vec![0.into(), Object::Real(0.5), 1.into()]), true);
        // F5.4 and F5.5: the colour and opacity come from /C and /CA, never from the old appearance.
        let (mut polygon, id, stream) = foreign_shape(ShapeKind::Polygon, |_| {});
        polygon.get_object_mut(stream).unwrap().as_stream_mut().unwrap().set_content(b"/GS1 gs 0.5 G 2 w 110 510 m 190 510 l 150 550 l h B".to_vec());
        restyle_foreign_shape(&mut polygon, id, &ShapeStyle { width: Some(3.0), ..ShapeStyle::default() }, NOW).unwrap();
        let content = new_content(&polygon, id);
        assert!(content.contains("0.000000 0.000000 1.000000 RG") && !content.contains(" G\n"), "{content}");
        let resources = get(&polygon, id).get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
        let state = polygon.get_object(resources).unwrap().as_stream().unwrap().dict.get(b"Resources").unwrap().as_dict().unwrap().get(b"ExtGState").unwrap().as_dict().unwrap().get(b"GS0").unwrap().as_dict().unwrap().clone();
        assert_eq!(state.get(b"CA").unwrap().as_float().unwrap(), 0.8, "the annotation's /CA");
    }

    #[test]
    fn hostile_values_refuse_both_patches_and_change_nothing() {
        let both = |label: &str, kind: ShapeKind, extra: &dyn Fn(&mut Dictionary)| {
            let (mut document, id, _) = foreign_shape(kind, extra);
            let before = format!("{:?}", get(&document, id));
            assert!(restyle_foreign_shape(&mut document, id, &red(), NOW).is_err(), "{label}: style edit");
            assert!(move_foreign_shape(&mut document, id, 1.0, 1.0, NOW).is_err(), "{label}: move");
            assert_eq!(format!("{:?}", get(&document, id)), before, "{label}");
        };
        both("NaN in /L", ShapeKind::Line, &|shape| shape.set("L", vec![Object::Real(f32::NAN), 510.into(), 190.into(), 550.into()]));
        both("infinity in /L", ShapeKind::Line, &|shape| shape.set("L", vec![110.into(), Object::Real(f32::INFINITY), 190.into(), 550.into()]));
        both("/L with 3 numbers", ShapeKind::Line, &|shape| shape.set("L", vec![110.into(), 510.into(), 190.into()]));
        both("/L with a string", ShapeKind::Line, &|shape| shape.set("L", vec![110.into(), 510.into(), 190.into(), Object::string_literal("550")]));
        both("no /L", ShapeKind::Line, &|shape| shape.remove(b"L").map(|_| ()).unwrap());
        both("NaN in /Vertices", ShapeKind::Polygon, &|shape| shape.set("Vertices", vec![110.into(), 510.into(), Object::Real(f32::NAN), 510.into()]));
        both("odd vertex count", ShapeKind::PolyLine, &|shape| shape.set("Vertices", vec![110.into(), 510.into(), 190.into()]));
        both("one vertex", ShapeKind::PolyLine, &|shape| shape.set("Vertices", vec![110.into(), 510.into()]));
        both("a two-vertex polygon", ShapeKind::Polygon, &|shape| shape.set("Vertices", vec![110.into(), 510.into(), 190.into(), 510.into()]));
        both("4,097 vertices", ShapeKind::Polygon, &|shape| shape.set("Vertices", (0..4_097 * 2).map(|index| Object::Real(110.0 + (index % 50) as f32)).collect::<Vec<_>>()));
        both("coordinate past 1e7", ShapeKind::Polygon, &|shape| shape.set("Vertices", vec![110.into(), 510.into(), Object::Real(2.0e7), 510.into()]));
        both("NaN in /RD", ShapeKind::Square, &|shape| shape.set("RD", vec![Object::Real(f32::NAN), 0.into(), 0.into(), 0.into()]));
        both("negative /RD", ShapeKind::Circle, &|shape| shape.set("RD", vec![Object::Real(-1.0), 0.into(), 0.into(), 0.into()]));
        both("/RD insets meet", ShapeKind::Square, &|shape| shape.set("RD", vec![50.into(), 0.into(), 50.into(), 0.into()]));
        both("/RD insets cross", ShapeKind::Circle, &|shape| shape.set("RD", vec![0.into(), 40.into(), 0.into(), 40.into()]));
        both("/RD with 3 numbers", ShapeKind::Square, &|shape| shape.set("RD", vec![1.into(), 1.into(), 1.into()]));
        both("/LE as a string", ShapeKind::Line, &|shape| shape.set("LE", Object::string_literal("OpenArrow")));
        both("/LE unknown", ShapeKind::Line, &|shape| shape.set("LE", vec![Object::Name(b"Spiral".to_vec()), Object::Name(b"None".to_vec())]));
        both("/LE one name", ShapeKind::PolyLine, &|shape| shape.set("LE", vec![Object::Name(b"OpenArrow".to_vec())]));
        both("/LE three names", ShapeKind::Line, &|shape| shape.set("LE", vec![Object::Name(b"None".to_vec()); 3]));
        both("/LE strings inside", ShapeKind::Line, &|shape| shape.set("LE", vec![Object::string_literal("None"), Object::string_literal("None")]));
        both("/LE on a Square", ShapeKind::Square, &|shape| shape.set("LE", vec![Object::Name(b"None".to_vec()), Object::Name(b"None".to_vec())]));
        both("/IC with 2 components", ShapeKind::Square, &|shape| shape.set("IC", vec![0.into(), 1.into()]));
        both("/C above 1", ShapeKind::Circle, &|shape| shape.set("C", vec![Object::Real(1.5)]));
        both("/BS /W over 100", ShapeKind::Polygon, &|shape| shape.set("BS", dictionary! { "W" => 101, "S" => "S" }));
        both("/CA above 1", ShapeKind::Line, &|shape| shape.set("CA", Object::Real(1.5)));
        both("malformed /Border", ShapeKind::Square, &|shape| shape.set("Border", vec![0.into(), Object::string_literal("v"), 1.into()]));
        both("not a shape", ShapeKind::Square, &|shape| shape.set("Subtype", "Ink"));
        let (mut indirect, id, _) = foreign_shape(ShapeKind::Line, |_| {});
        let endings = indirect.add_object(vec![Object::Name(b"None".to_vec()), Object::Name(b"None".to_vec())]);
        indirect.get_dictionary_mut(id).unwrap().set("LE", endings);
        assert!(restyle_foreign_shape(&mut indirect, id, &red(), NOW).is_err() && move_foreign_shape(&mut indirect, id, 1.0, 1.0, NOW).is_err(), "an indirect /LE refuses");
        let (mut document, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        for style in [ShapeStyle { stroke: Some(vec![0.0, 1.0]), ..ShapeStyle::default() }, ShapeStyle { width: Some(f32::NAN), ..ShapeStyle::default() }, ShapeStyle { width: Some(101.0), ..ShapeStyle::default() }, ShapeStyle { width: Some(70.0), ..ShapeStyle::default() }, ShapeStyle { interior: Some(vec![2.0]), ..ShapeStyle::default() }] {
            assert!(restyle_foreign_shape(&mut document, id, &style, NOW).is_err(), "{style:?}");
        }
    }

    #[test]
    fn q2_dashes_are_redrawn_within_bounds_and_every_other_dash_refuses() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Square, |shape| shape.set("BS", dictionary! { "W" => 2, "S" => "D", "D" => vec![4.into(), 2.into()] }));
        restyle_foreign_shape(&mut document, id, &red(), NOW).unwrap();
        assert!(new_content(&document, id).contains("[4.000000 2.000000] 0 d"));
        assert_eq!(format!("{:?}", get(&document, id).get(b"BS").unwrap().as_dict().unwrap().get(b"D").unwrap()), format!("{:?}", Object::Array(vec![4.into(), 2.into()])), "/BS /D stays as it was");
        let (mut default, id, _) = foreign_shape(ShapeKind::Line, |shape| shape.set("BS", dictionary! { "W" => 2, "S" => "D" }));
        restyle_foreign_shape(&mut default, id, &red(), NOW).unwrap();
        assert!(new_content(&default, id).contains("[3.000000] 0 d"), "a missing /D is [3]");
        let dash = |values: Vec<Object>| move |shape: &mut Dictionary| shape.set("BS", dictionary! { "W" => 2, "S" => "D", "D" => values.clone() });
        refuses_style("all zero", ShapeKind::Square, dash(vec![0.into(), 0.into()]), true);
        refuses_style("period under 1", ShapeKind::Square, dash(vec![Object::Real(0.25)]), true);
        refuses_style("9 entries", ShapeKind::Square, dash(vec![1.into(); 9]), true);
        refuses_style("over 1000", ShapeKind::Square, dash(vec![1001.into()]), true);
        refuses_style("negative", ShapeKind::Square, dash(vec![Object::Real(-1.0), 3.into()]), true);
        refuses_style("NaN", ShapeKind::Square, dash(vec![Object::Real(f32::NAN)]), true);
        refuses_style("a name inside", ShapeKind::Square, dash(vec![Object::Name(b"x".to_vec())]), true);
        refuses_style("empty", ShapeKind::Square, dash(Vec::new()), true);
        refuses_style("over 100,000 periods", ShapeKind::Polygon, |shape| { shape.set("Vertices", vec![0.into(), 0.into(), Object::Real(1.0e6), 0.into(), Object::Real(1.0e6), 1.into()]); shape.set("Rect", vec![(-5).into(), (-5).into(), Object::Real(1.0e6 + 5.0), 6.into()]); shape.set("BS", dictionary! { "W" => 2, "S" => "D", "D" => vec![1.into(), 1.into()] }); }, true);
        let (mut indirect, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        let values = indirect.add_object(vec![Object::from(3)]);
        indirect.get_dictionary_mut(id).unwrap().set("BS", dictionary! { "W" => 2, "S" => "D", "D" => values });
        assert!(restyle_foreign_shape(&mut indirect, id, &red(), NOW).is_err(), "an indirect /D refuses");
    }

    #[test]
    fn an_invalid_date_refuses_both_patches_and_adds_no_object() {
        for kind in KINDS {
            let (mut document, id, _) = foreign_shape(kind, |_| {});
            let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
            for now in ["yesterday", "", "D:2026"] {
                assert!(restyle_foreign_shape(&mut document, id, &red(), now).is_err(), "{kind:?} {now:?}");
                assert!(move_foreign_shape(&mut document, id, 1.0, 1.0, now).is_err(), "{kind:?} {now:?}");
            }
            assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "{kind:?}: nothing changed and no stream was added");
        }
    }

    #[test]
    fn a_style_edit_that_would_not_fit_refuses_and_adds_nothing() {
        refuses_style("arrow past the rect", ShapeKind::Line, |shape| shape.set("L", vec![100.into(), 510.into(), 190.into(), 550.into()]), true);
        let (mut document, id, _) = foreign_shape(ShapeKind::Polygon, |_| {});
        let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
        assert!(restyle_foreign_shape(&mut document, id, &ShapeStyle { width: Some(30.0), ..ShapeStyle::default() }, NOW).is_err());
        assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects));
    }

    #[test]
    fn a_shared_old_appearance_survives_pruning_and_an_unshared_one_does_not() {
        let (mut document, id, stream) = foreign_shape(ShapeKind::Circle, |_| {});
        let other = document.add_object(dictionary! { "Type" => "XObject", "Subtype" => "Form", "Shared" => stream });
        let catalog = document.trailer.get(b"Root").unwrap().as_reference().unwrap();
        document.get_dictionary_mut(catalog).unwrap().set("XShared", other);
        restyle_foreign_shape(&mut document, id, &red(), NOW).unwrap();
        document.prune_objects();
        assert!(document.get_object(stream).is_ok());
        let (mut alone, alone_id, alone_stream) = foreign_shape(ShapeKind::Circle, |_| {});
        restyle_foreign_shape(&mut alone, alone_id, &red(), NOW).unwrap();
        alone.prune_objects();
        assert!(alone.get_object(alone_stream).is_err());
    }
}
