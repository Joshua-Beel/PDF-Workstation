//! Shapes (SM3 P2-10, groundwork; not wired to editing, the editing plan or the recovery journal): the model of a
//! Square, Circle, Line, Polygon or PolyLine annotation, its limits, and the appearance generator, built to SM7's
//! ruling `sm7-ruling-annot-p2-10-shapes` (2026-12-05):
//! - C1: the generator reads only typed, bounded values: the geometry, `/C` and `/IC` with 0, 1, 3 or 4 components
//!   in 0 to 1, `/CA` in 0 to 1, a width in 0 to 100, a solid or dashed border, and two line endings from the fixed
//!   list of 10 (Line and PolyLine only). Every coordinate is within 1e7. The content stays at or below 1 MiB.
//! - C3: the form has only `/Type /XObject /Subtype /Form /BBox /Resources` (and `/Length`), `/BBox` is `/Rect` in
//!   page coordinates with no `/Matrix`, and `/Resources` holds at most one app-made ExtGState with `/CA` and `/ca`
//!   when the opacity is not 1, never `/BM`. Everything drawn (half the width, line endings, joins) must fit
//!   `/Rect`, or the shape is refused.
//! - Q2: a dash array has 1 to 8 numbers in 0 to 1,000, at least one above 0, a period of at least 1 point, and at
//!   most 100,000 periods along the outline. The phase is always 0 and the numbers are written from these values.
//!
//! Joins: a Square's rectangle uses miter joins, which at its right angles reach exactly the outer corner of the
//! half-width band; every other path uses round joins and caps, so nothing reaches past half the width.
use crate::annotation_model::{is_uuid, valid_pdf_date};
use crate::editor::CropBox;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use std::fmt::Write as _;

pub const MAX_SHAPE_COORDINATE: f32 = 1.0e7;
pub const MAX_SHAPE_WIDTH: f32 = 100.0;
pub const MAX_SHAPE_VERTICES: usize = 4_096;
pub const MAX_DASH_ENTRIES: usize = 8;
pub const MAX_DASH_VALUE: f32 = 1_000.0;
pub const MIN_DASH_PERIOD: f32 = 1.0;
pub const MAX_DASH_PERIODS: f32 = 100_000.0;
pub const MAX_SHAPE_APPEARANCE_BYTES: usize = 1024 * 1024;
/// How far a drawn result may reach past `/Rect` before it counts as not fitting (rounding only).
const FIT_SLACK: f32 = 0.001;
/// The Bezier control distance for a quarter ellipse.
const KAPPA: f32 = 0.552_284_8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind { Square, Circle, Line, Polygon, PolyLine }

impl ShapeKind {
    pub fn subtype(self) -> &'static str { match self { Self::Square => "Square", Self::Circle => "Circle", Self::Line => "Line", Self::Polygon => "Polygon", Self::PolyLine => "PolyLine" } }
    pub fn from_subtype(name: &[u8]) -> Option<Self> { [Self::Square, Self::Circle, Self::Line, Self::Polygon, Self::PolyLine].into_iter().find(|kind| kind.subtype().as_bytes() == name) }
    fn has_endings(self) -> bool { matches!(self, Self::Line | Self::PolyLine) }
}

/// The fixed list of 10 line endings (ISO 32000-1 table 176).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding { None, Square, Circle, Diamond, OpenArrow, ClosedArrow, Butt, ROpenArrow, RClosedArrow, Slash }

impl LineEnding {
    pub const ALL: [Self; 10] = [Self::None, Self::Square, Self::Circle, Self::Diamond, Self::OpenArrow, Self::ClosedArrow, Self::Butt, Self::ROpenArrow, Self::RClosedArrow, Self::Slash];
    pub fn name(self) -> &'static str {
        match self { Self::None => "None", Self::Square => "Square", Self::Circle => "Circle", Self::Diamond => "Diamond", Self::OpenArrow => "OpenArrow", Self::ClosedArrow => "ClosedArrow", Self::Butt => "Butt", Self::ROpenArrow => "ROpenArrow", Self::RClosedArrow => "RClosedArrow", Self::Slash => "Slash" }
    }
    pub fn from_name(name: &[u8]) -> Option<Self> { Self::ALL.into_iter().find(|ending| ending.name().as_bytes() == name) }
    fn is_arrow(self) -> bool { matches!(self, Self::OpenArrow | Self::ClosedArrow | Self::ROpenArrow | Self::RClosedArrow) }
}

/// A shape as typed values. `rect` is the annotation's `/Rect`. `inset` is `/RD` (left, bottom, right, top; Square
/// and Circle only, else zeros). `points` is `/L` as 2 points (Line) or `/Vertices` (Polygon, PolyLine), empty for
/// Square and Circle. `stroke` is `/C`, `interior` `/IC` (empty: none). `dash` is `/BS /D` for a dashed border,
/// `None` for solid. `endings` is `/LE` (Line and PolyLine; `[None, None]` otherwise).
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    pub rect: CropBox,
    pub inset: [f32; 4],
    pub points: Vec<(f32, f32)>,
    pub stroke: Vec<f32>,
    pub interior: Vec<f32>,
    pub width: f32,
    pub opacity: f32,
    pub dash: Option<Vec<f32>>,
    pub endings: [LineEnding; 2],
}

fn finite_coordinate(value: f32) -> bool { value.is_finite() && value.abs() <= MAX_SHAPE_COORDINATE }

fn valid_colour(colour: &[f32]) -> bool { matches!(colour.len(), 0 | 1 | 3 | 4) && colour.iter().all(|value| (0.0..=1.0).contains(value)) }

/// The dash period: the sum of the array, doubled when its count is odd (the pattern repeats with on and off
/// swapped).
pub fn dash_period(dash: &[f32]) -> f32 { let sum: f32 = dash.iter().sum(); if dash.len() % 2 == 1 { sum * 2.0 } else { sum } }

/// Checks a dash array against Q2: 1 to 8 finite numbers in 0 to 1,000, at least one above 0, and a period of at
/// least 1 point.
pub fn validate_dash(dash: &[f32]) -> Result<(), String> {
    if dash.is_empty() || dash.len() > MAX_DASH_ENTRIES { return Err("A dash pattern needs 1 through 8 numbers.".into()); }
    if dash.iter().any(|value| !(value.is_finite() && (0.0..=MAX_DASH_VALUE).contains(value))) { return Err("A dash number is out of range.".into()); }
    if !dash.iter().any(|value| *value > 0.0) { return Err("A dash pattern of only zeros is invalid.".into()); }
    if dash_period(dash) < MIN_DASH_PERIOD { return Err("A dash pattern's period is under 1 point.".into()); }
    Ok(())
}

/// Checks every value against C1 and Q2 (geometry, colours, width, opacity, dash, endings) and that the drawn
/// result fits `/Rect` (C3). Does not build the content; `shape_appearance` also checks its size.
pub fn validate_shape(shape: &Shape) -> Result<(), String> {
    let rect = shape.rect;
    if ![rect.left, rect.bottom, rect.right, rect.top].into_iter().all(finite_coordinate) || rect.right <= rect.left || rect.top <= rect.bottom { return Err("The shape has an invalid rectangle.".into()); }
    match shape.kind {
        ShapeKind::Square | ShapeKind::Circle => {
            if !shape.points.is_empty() { return Err("A rectangle or oval has no points.".into()); }
            if shape.inset.iter().any(|value| !(value.is_finite() && *value >= 0.0)) { return Err("The shape has an invalid /RD.".into()); }
            let [left, bottom, right, top] = shape.inset;
            if left + right > (rect.right - rect.left) / 2.0 || bottom + top > (rect.top - rect.bottom) / 2.0 { return Err("The shape's /RD insets take more than half of its rectangle.".into()); }
        }
        ShapeKind::Line => if shape.points.len() != 2 { return Err("A line has exactly two points.".into()); },
        ShapeKind::Polygon => if !(3..=MAX_SHAPE_VERTICES).contains(&shape.points.len()) { return Err("A polygon needs 3 through 4,096 vertices.".into()); },
        ShapeKind::PolyLine => if !(2..=MAX_SHAPE_VERTICES).contains(&shape.points.len()) { return Err("A polyline needs 2 through 4,096 vertices.".into()); },
    }
    if !matches!(shape.kind, ShapeKind::Square | ShapeKind::Circle) && shape.inset != [0.0; 4] { return Err("Only rectangles and ovals have /RD.".into()); }
    if shape.points.iter().any(|&(x, y)| !(finite_coordinate(x) && finite_coordinate(y))) { return Err("The shape has an invalid point.".into()); }
    if !valid_colour(&shape.stroke) || !valid_colour(&shape.interior) { return Err("The shape colour is out of range.".into()); }
    if !(shape.width.is_finite() && (0.0..=MAX_SHAPE_WIDTH).contains(&shape.width)) { return Err("The shape width is out of range.".into()); }
    if !(0.0..=1.0).contains(&shape.opacity) { return Err("The shape opacity is out of range.".into()); }
    if !shape.kind.has_endings() && shape.endings != [LineEnding::None; 2] { return Err("Only lines and polylines have line endings.".into()); }
    if let Some(dash) = &shape.dash {
        validate_dash(dash)?;
        if outline_length(shape)? / dash_period(dash) > MAX_DASH_PERIODS { return Err("The dash pattern would repeat more than 100,000 times along the shape.".into()); }
    }
    let drawn = drawn_bounds(shape)?;
    if drawn.left < rect.left - FIT_SLACK || drawn.bottom < rect.bottom - FIT_SLACK || drawn.right > rect.right + FIT_SLACK || drawn.top > rect.top + FIT_SLACK {
        return Err(NOT_FIT.into());
    }
    Ok(())
}

/// Half the stroke width, or 0 when there is no stroke colour: nothing is stroked, so a fill-only shape is not
/// inset and its bounds do not grow (SM7 review note on `0813665`).
fn stroke_half(shape: &Shape) -> f32 { if shape.stroke.is_empty() { 0.0 } else { shape.width / 2.0 } }

/// The box the border path runs along for a Square or Circle: `/Rect` inset by `/RD`, then by half the width so
/// the stroke stays inside. Refused when nothing is left.
fn border_box(shape: &Shape) -> Result<CropBox, String> {
    let half = stroke_half(shape);
    let [left, bottom, right, top] = shape.inset;
    let inner = CropBox { left: shape.rect.left + left + half, bottom: shape.rect.bottom + bottom + half, right: shape.rect.right - right - half, top: shape.rect.top - top - half };
    if inner.right < inner.left || inner.top < inner.bottom { return Err("The border is wider than the shape.".into()); }
    Ok(inner)
}

fn length(a: (f32, f32), b: (f32, f32)) -> f32 { (b.0 - a.0).hypot(b.1 - a.1) }

/// The length of the outline a dash pattern runs along, from the typed geometry (Q2's segment cap). Private:
/// `validate_shape` checks the points first; an empty point list still gives 0 rather than a panic.
fn outline_length(shape: &Shape) -> Result<f32, String> {
    Ok(match shape.kind {
        ShapeKind::Square => { let inner = border_box(shape)?; 2.0 * ((inner.right - inner.left) + (inner.top - inner.bottom)) }
        ShapeKind::Circle => {
            // Ramanujan's approximation of an ellipse's perimeter.
            let inner = border_box(shape)?;
            let (a, b) = ((inner.right - inner.left) / 2.0, (inner.top - inner.bottom) / 2.0);
            std::f32::consts::PI * (3.0 * (a + b) - ((3.0 * a + b) * (a + 3.0 * b)).sqrt())
        }
        ShapeKind::Line | ShapeKind::PolyLine => shape.points.windows(2).map(|pair| length(pair[0], pair[1])).sum(),
        ShapeKind::Polygon => shape.points.windows(2).map(|pair| length(pair[0], pair[1])).sum::<f32>() + shape.points.first().zip(shape.points.last()).map_or(0.0, |(first, last)| length(*last, *first)),
    })
}

/// One line-ending figure: its points (Bezier control points included, so their box holds the curve), whether it
/// is closed (filled with `/IC` when there is one) and whether it is a circle (four curves through `points`).
struct Figure { points: Vec<(f32, f32)>, closed: bool, circle: Option<((f32, f32), f32)> }

/// The ending at `tip`, where `outward` is the unit direction leaving the line there. The size is 3 times the
/// width, at least 3 points.
fn ending_figure(ending: LineEnding, tip: (f32, f32), outward: (f32, f32), width: f32) -> Option<Figure> {
    let size = 3.0 * width.max(1.0);
    let (dx, dy) = outward;
    let (nx, ny) = (-dy, dx);
    let at = |along: f32, across: f32| (tip.0 + along * dx + across * nx, tip.1 + along * dy + across * ny);
    let (cos, sin) = (30f32.to_radians().cos(), 30f32.to_radians().sin());
    let half = size / 2.0;
    Some(match ending {
        LineEnding::None => return None,
        LineEnding::OpenArrow => Figure { points: vec![at(-size * cos, size * sin), tip, at(-size * cos, -size * sin)], closed: false, circle: None },
        LineEnding::ClosedArrow => Figure { points: vec![at(-size * cos, size * sin), tip, at(-size * cos, -size * sin)], closed: true, circle: None },
        LineEnding::ROpenArrow => Figure { points: vec![at(size * cos, size * sin), tip, at(size * cos, -size * sin)], closed: false, circle: None },
        LineEnding::RClosedArrow => Figure { points: vec![at(size * cos, size * sin), tip, at(size * cos, -size * sin)], closed: true, circle: None },
        LineEnding::Butt => Figure { points: vec![at(0.0, half), at(0.0, -half)], closed: false, circle: None },
        LineEnding::Slash => {
            // 30 degrees clockwise from the perpendicular.
            let (along, across) = (half * sin, half * cos);
            Figure { points: vec![at(along, across), at(-along, -across)], closed: false, circle: None }
        }
        LineEnding::Square => Figure { points: vec![at(-half, -half), at(half, -half), at(half, half), at(-half, half)], closed: true, circle: None },
        LineEnding::Diamond => Figure { points: vec![at(-half, 0.0), at(0.0, -half), at(half, 0.0), at(0.0, half)], closed: true, circle: None },
        LineEnding::Circle => Figure { points: vec![(tip.0 - half, tip.1 - half), (tip.0 + half, tip.1 + half)], closed: true, circle: Some((tip, half)) },
    })
}

/// The endings of a Line or PolyLine: at the first point, pointing away from the second, and at the last point,
/// pointing away from the one before. A zero-length end segment has no direction, so its ending is not drawn.
fn endings(shape: &Shape) -> Vec<Figure> {
    if !shape.kind.has_endings() || shape.points.len() < 2 { return Vec::new(); }
    let points = &shape.points;
    let direction = |from: (f32, f32), to: (f32, f32)| { let distance = length(from, to); (distance > 0.0).then(|| ((to.0 - from.0) / distance, (to.1 - from.1) / distance)) };
    let mut figures = Vec::new();
    if let Some(outward) = direction(points[1], points[0]) { figures.extend(ending_figure(shape.endings[0], points[0], outward, shape.width)); }
    if let Some(outward) = direction(points[points.len() - 2], points[points.len() - 1]) { figures.extend(ending_figure(shape.endings[1], points[points.len() - 1], outward, shape.width)); }
    figures
}

/// The box holding everything drawn: the path (and every curve's control points) grown by half the width. With
/// round joins and caps, and miter joins only at a Square's right angles, nothing reaches further.
pub fn drawn_bounds(shape: &Shape) -> Result<CropBox, String> {
    let half = stroke_half(shape);
    let mut points: Vec<(f32, f32)> = match shape.kind {
        ShapeKind::Square | ShapeKind::Circle => { let inner = border_box(shape)?; vec![(inner.left, inner.bottom), (inner.right, inner.top)] }
        _ => shape.points.clone(),
    };
    for figure in endings(shape) { points.extend(figure.points); }
    let (mut left, mut bottom, mut right, mut top) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (x, y) in points { left = left.min(x); bottom = bottom.min(y); right = right.max(x); top = top.max(y); }
    Ok(CropBox { left: left - half, bottom: bottom - half, right: right + half, top: top + half })
}

fn colour_operator(colour: &[f32], stroke: bool) -> Option<String> {
    let operator = match (colour.len(), stroke) { (1, true) => "G", (3, true) => "RG", (4, true) => "K", (1, false) => "g", (3, false) => "rg", (4, false) => "k", _ => return None };
    let mut text = String::new();
    for value in colour { let _ = write!(text, "{value:.6} "); }
    text.push_str(operator);
    Some(text)
}

fn ellipse(content: &mut String, centre: (f32, f32), rx: f32, ry: f32) {
    let (cx, cy) = centre;
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    let _ = writeln!(content, "{:.6} {cy:.6} m", cx + rx);
    let _ = writeln!(content, "{:.6} {:.6} {:.6} {:.6} {cx:.6} {:.6} c", cx + rx, cy + ky, cx + kx, cy + ry, cy + ry);
    let _ = writeln!(content, "{:.6} {:.6} {:.6} {:.6} {:.6} {cy:.6} c", cx - kx, cy + ry, cx - rx, cy + ky, cx - rx);
    let _ = writeln!(content, "{:.6} {:.6} {:.6} {:.6} {cx:.6} {:.6} c", cx - rx, cy - ky, cx - kx, cy - ry, cy - ry);
    let _ = writeln!(content, "{:.6} {:.6} {:.6} {:.6} {:.6} {cy:.6} c", cx + kx, cy - ry, cx + rx, cy - ky, cx + rx);
    content.push_str("h\n");
}

/// The painting operator for a path: stroke when there is a stroke colour, fill when `fill` and there is an
/// interior colour, both, or neither (`n`).
fn paint(stroke: bool, fill: bool, closed: bool) -> &'static str {
    match (stroke, fill) { (true, true) => "B", (true, false) => if closed { "s" } else { "S" }, (false, true) => "f", (false, false) => "n" }
}

/// The appearance of a shape from its typed values (C1, C3, Q2): the form dictionary and its content. `/BBox` is
/// `/Rect`; nothing else positions it. Refused when `validate_shape` refuses or the content would pass 1 MiB.
pub fn shape_appearance(shape: &Shape) -> Result<(Dictionary, Vec<u8>), String> {
    validate_shape(shape)?;
    let stroked = !shape.stroke.is_empty();
    let filled = !shape.interior.is_empty();
    let mut content = String::from("q\n");
    if shape.opacity != 1.0 { content.push_str("/GS0 gs\n"); }
    if let Some(operator) = colour_operator(&shape.stroke, true) { content.push_str(&operator); content.push('\n'); }
    if let Some(operator) = colour_operator(&shape.interior, false) { content.push_str(&operator); content.push('\n'); }
    let join = if shape.kind == ShapeKind::Square { "0 j 10 M" } else { "1 j 1 J" };
    let _ = writeln!(content, "{:.6} w {join}", shape.width);
    if let Some(dash) = &shape.dash {
        content.push('[');
        for (index, value) in dash.iter().enumerate() { if index > 0 { content.push(' '); } let _ = write!(content, "{value:.6}"); }
        content.push_str("] 0 d\n");
    }
    match shape.kind {
        ShapeKind::Square => {
            let inner = border_box(shape)?;
            let _ = writeln!(content, "{:.6} {:.6} {:.6} {:.6} re", inner.left, inner.bottom, inner.right - inner.left, inner.top - inner.bottom);
            content.push_str(paint(stroked, filled, false)); content.push('\n');
        }
        ShapeKind::Circle => {
            let inner = border_box(shape)?;
            ellipse(&mut content, ((inner.left + inner.right) / 2.0, (inner.bottom + inner.top) / 2.0), (inner.right - inner.left) / 2.0, (inner.top - inner.bottom) / 2.0);
            content.push_str(paint(stroked, filled, false)); content.push('\n');
        }
        ShapeKind::Line | ShapeKind::Polygon | ShapeKind::PolyLine => {
            for (index, (x, y)) in shape.points.iter().enumerate() {
                let _ = writeln!(content, "{x:.6} {y:.6} {}", if index == 0 { "m" } else { "l" });
                if content.len() > MAX_SHAPE_APPEARANCE_BYTES { return Err("The shape appearance would exceed 1 MiB.".into()); }
            }
            if shape.kind == ShapeKind::Polygon { content.push_str("h\n"); content.push_str(paint(stroked, filled, false)); }
            else { content.push_str(if stroked { "S" } else { "n" }); }
            content.push('\n');
        }
    }
    let figures = endings(shape);
    if !figures.is_empty() {
        // Endings are drawn solid, whatever the line's dash.
        if shape.dash.is_some() { content.push_str("[] 0 d\n"); }
        for figure in figures {
            if let Some((centre, radius)) = figure.circle { ellipse(&mut content, centre, radius, radius); }
            else {
                for (index, (x, y)) in figure.points.iter().enumerate() { let _ = writeln!(content, "{x:.6} {y:.6} {}", if index == 0 { "m" } else { "l" }); }
                if figure.closed { content.push_str("h\n"); }
            }
            content.push_str(if figure.closed { paint(stroked, filled, true) } else if stroked { "S" } else { "n" });
            content.push('\n');
        }
    }
    content.push_str("Q\n");
    if content.len() > MAX_SHAPE_APPEARANCE_BYTES { return Err("The shape appearance would exceed 1 MiB.".into()); }
    let resources = if shape.opacity != 1.0 { dictionary! { "ExtGState" => dictionary! { "GS0" => dictionary! { "Type" => "ExtGState", "CA" => Object::Real(shape.opacity), "ca" => Object::Real(shape.opacity) } } } } else { dictionary! {} };
    let rect = shape.rect;
    let form = dictionary! { "Type" => "XObject", "Subtype" => "Form",
        "BBox" => vec![Object::Real(rect.left), Object::Real(rect.bottom), Object::Real(rect.right), Object::Real(rect.top)], "Resources" => resources };
    Ok((form, content.into_bytes()))
}

/// `validate_shape`'s refusal when the drawn result reaches past `/Rect`.
pub const NOT_FIT: &str = "The drawn shape would not fit its rectangle.";

/// The smallest `/Rect` for a Line, Polygon or PolyLine: its drawn bounds. A Square or Circle keeps its own.
pub fn fitted_rect(shape: &Shape) -> Result<CropBox, String> {
    if matches!(shape.kind, ShapeKind::Square | ShapeKind::Circle) { return Ok(shape.rect); }
    drawn_bounds(shape)
}

/// Acrobat's subject for each shape (design 2.3): Rectangle, Oval, Line or Arrow, Polygon, Polygonal Line.
pub fn subject(shape: &Shape) -> &'static str {
    match shape.kind {
        ShapeKind::Square => "Rectangle", ShapeKind::Circle => "Oval", ShapeKind::Polygon => "Polygon", ShapeKind::PolyLine => "Polygonal Line",
        ShapeKind::Line => if shape.endings.iter().any(|ending| ending.is_arrow()) { "Arrow" } else { "Line" },
    }
}

fn reals(values: &[f32]) -> Object { Object::Array(values.iter().map(|value| Object::Real(*value)).collect()) }

/// A new app shape on `page_id`: the annotation and its appearance, added to `document`, with `created` as both
/// `/CreationDate` and `/M`. See `prepare_shape`.
#[cfg(test)]
pub fn new_shape(document: &mut Document, page_id: ObjectId, id: &str, shape: &Shape, created: Option<&str>) -> Result<ObjectId, String> {
    Ok(add_shape(document, page_id, prepare_shape(id, shape, created, created)?))
}

/// An app shape checked and built but not yet in a document: the annotation without `/P` and `/AP`, and its
/// appearance form and content.
pub(crate) struct PreparedShape { annotation: Dictionary, form: Dictionary, content: Vec<u8> }
impl PreparedShape {
    /// The annotation (without `/P` and `/AP`), the appearance form and its content, to compare a saved shape with.
    pub(crate) fn into_parts(self) -> (Dictionary, Dictionary, Vec<u8>) { (self.annotation, self.form, self.content) }
}

/// Every check of an app shape and its appearance, done before anything is added to a document (the `2414cbc` rule).
/// A Line, Polygon or PolyLine gets the smallest `/Rect` that holds what is drawn. Acrobat-style keys: `/Subj`, a
/// UUID `/NM`, `/CreationDate` and `/M` (`modified`), `/BS`, `/C`, `/IC`, `/CA`, `/RD`, `/L`, `/Vertices`, `/LE`.
/// No `/IT` (an arrow is drawn from `/LE` alone; SM7 F1 lists only `/IT /LineArrow` on another app's Line) and
/// no `/T` (Q1: empty by default).
pub(crate) fn prepare_shape(id: &str, shape: &Shape, created: Option<&str>, modified: Option<&str>) -> Result<PreparedShape, String> {
    if !is_uuid(id) { return Err("A shape needs a UUID annotation ID.".into()); }
    if [created, modified].into_iter().flatten().any(|date| !valid_pdf_date(date)) { return Err("The annotation has an invalid date.".into()); }
    if shape.stroke.is_empty() && shape.interior.is_empty() { return Err("A new shape needs a stroke or fill colour.".into()); }
    if crate::annotation_shape_plan::open_stroke_missing(shape) { return Err(crate::annotation_shape_plan::OPEN_SHAPE_NEEDS_STROKE.into()); }
    if shape.opacity.is_nan() || shape.opacity <= 0.0 { return Err("A new shape needs an opacity above 0.".into()); }
    let mut shape = shape.clone();
    shape.rect = fitted_rect(&shape)?;
    let (form, content) = shape_appearance(&shape)?;
    let rect = shape.rect;
    let mut border = dictionary! { "Type" => "Border", "W" => Object::Real(shape.width), "S" => if shape.dash.is_some() { "D" } else { "S" } };
    if let Some(dash) = &shape.dash { border.set("D", reals(dash)); }
    // `/P` and `/AP` are filled by `add_shape`; set here so the key order is the generator's.
    let mut annotation = dictionary! { "Type" => "Annot", "Subtype" => shape.kind.subtype(),
        "Rect" => vec![Object::Real(rect.left), Object::Real(rect.bottom), Object::Real(rect.right), Object::Real(rect.top)],
        "BS" => border, "C" => reals(&shape.stroke), "CA" => Object::Real(shape.opacity),
        "NM" => Object::String(id.as_bytes().to_vec(), StringFormat::Literal), "F" => 4, "P" => Object::Null, "AP" => Object::Null,
        "Subj" => Object::String(subject(&shape).as_bytes().to_vec(), StringFormat::Literal) };
    if !shape.interior.is_empty() { annotation.set("IC", reals(&shape.interior)); }
    if shape.inset != [0.0; 4] { annotation.set("RD", reals(&shape.inset)); }
    match shape.kind {
        ShapeKind::Line => annotation.set("L", reals(&[shape.points[0].0, shape.points[0].1, shape.points[1].0, shape.points[1].1])),
        ShapeKind::Polygon | ShapeKind::PolyLine => annotation.set("Vertices", reals(&shape.points.iter().flat_map(|&(x, y)| [x, y]).collect::<Vec<_>>())),
        _ => (),
    }
    if shape.kind.has_endings() && shape.endings != [LineEnding::None; 2] { annotation.set("LE", Object::Array(shape.endings.iter().map(|ending| Object::Name(ending.name().as_bytes().to_vec())).collect())); }
    if let Some(created) = created { annotation.set("CreationDate", Object::String(created.as_bytes().to_vec(), StringFormat::Literal)); }
    if let Some(modified) = modified { annotation.set("M", Object::String(modified.as_bytes().to_vec(), StringFormat::Literal)); }
    Ok(PreparedShape { annotation, form, content })
}

/// Adds a prepared shape to `document` on `page_id` (its appearance first, then the annotation); it cannot fail.
/// `set` keeps each key's place.
pub(crate) fn add_shape(document: &mut Document, page_id: ObjectId, prepared: PreparedShape) -> ObjectId {
    let annotation = with_appearance(document, page_id, prepared);
    document.add_object(annotation)
}

/// `add_shape` over the annotation at `id`, which keeps its place in `/Annots`.
pub(crate) fn replace_shape(document: &mut Document, page_id: ObjectId, id: ObjectId, prepared: PreparedShape) {
    let annotation = with_appearance(document, page_id, prepared);
    document.objects.insert(id, annotation);
}

/// Adds the appearance and returns the annotation that names it.
fn with_appearance(document: &mut Document, page_id: ObjectId, prepared: PreparedShape) -> Object {
    let PreparedShape { mut annotation, form, content } = prepared;
    let appearance = document.add_object(Stream::new(form, content));
    annotation.set("P", page_id);
    annotation.set("AP", dictionary! { "N" => appearance });
    Object::Dictionary(annotation)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn square() -> Shape {
        Shape { kind: ShapeKind::Square, rect: CropBox { left: 100.0, bottom: 100.0, right: 200.0, top: 160.0 }, inset: [0.0; 4], points: Vec::new(),
            stroke: vec![1.0, 0.0, 0.0], interior: Vec::new(), width: 2.0, opacity: 1.0, dash: None, endings: [LineEnding::None; 2] }
    }
    pub(crate) fn line(endings: [LineEnding; 2]) -> Shape {
        Shape { kind: ShapeKind::Line, rect: CropBox { left: 0.0, bottom: 0.0, right: 300.0, top: 300.0 }, inset: [0.0; 4], points: vec![(50.0, 50.0), (250.0, 150.0)],
            stroke: vec![0.0, 0.0, 1.0], interior: vec![0.0, 0.0, 1.0], width: 2.0, opacity: 1.0, dash: None, endings }
    }
    fn polygon(kind: ShapeKind, count: usize) -> Shape {
        let points = (0..count).map(|index| { let angle = index as f32 / count as f32 * std::f32::consts::TAU; (150.0 + 40.0 * angle.cos(), 150.0 + 40.0 * angle.sin()) }).collect();
        Shape { kind, rect: CropBox { left: 0.0, bottom: 0.0, right: 300.0, top: 300.0 }, inset: [0.0; 4], points, stroke: vec![0.0], interior: Vec::new(), width: 1.0, opacity: 1.0, dash: None, endings: [LineEnding::None; 2] }
    }
    fn text(shape: &Shape) -> String { String::from_utf8(shape_appearance(shape).unwrap().1).unwrap() }

    #[test]
    fn each_kind_draws_its_path_with_fixed_form_keys_and_bbox_equal_to_rect() {
        let mut circle = square(); circle.kind = ShapeKind::Circle;
        for shape in [square(), circle, line([LineEnding::None; 2]), polygon(ShapeKind::Polygon, 5), polygon(ShapeKind::PolyLine, 5)] {
            let (form, content) = shape_appearance(&shape).unwrap();
            let mut keys = form.iter().map(|(key, _)| String::from_utf8_lossy(key).into_owned()).collect::<Vec<_>>(); keys.sort();
            assert_eq!(keys, ["BBox", "Resources", "Subtype", "Type"], "{:?}", shape.kind);
            let bbox = form.get(b"BBox").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
            assert_eq!(bbox, [shape.rect.left, shape.rect.bottom, shape.rect.right, shape.rect.top]);
            assert!(form.get(b"Resources").unwrap().as_dict().unwrap().is_empty(), "opacity 1: no ExtGState");
            let content = String::from_utf8(content).unwrap();
            let expected = match shape.kind { ShapeKind::Square => " re\nS\n", ShapeKind::Circle => " c\nh\nS\n", ShapeKind::Line => " l\nS\n", ShapeKind::Polygon => "h\nS\n", ShapeKind::PolyLine => " l\nS\n" };
            assert!(content.contains(expected), "{:?}: {content}", shape.kind);
            assert!(!content.contains("BM") && !content.contains("cm"), "no blend and no transform");
        }
    }

    #[test]
    fn a_square_strokes_inside_its_rect_and_rd_and_fills_with_ic() {
        let mut shape = square();
        shape.inset = [5.0, 4.0, 3.0, 2.0];
        shape.interior = vec![0.5];
        let content = text(&shape);
        assert!(content.contains("1.000000 0.000000 0.000000 RG\n0.500000 g\n2.000000 w 0 j 10 M\n106.000000 105.000000 90.000000 52.000000 re\nB\n"), "{content}");
        let drawn = drawn_bounds(&shape).unwrap();
        assert_eq!(drawn, CropBox { left: 105.0, bottom: 104.0, right: 197.0, top: 158.0 }, "the stroke's outer edge is the /RD box");
    }

    #[test]
    fn opacity_writes_one_ext_g_state_without_blend() {
        let mut shape = square(); shape.opacity = 0.4;
        let (form, content) = shape_appearance(&shape).unwrap();
        let state = form.get(b"Resources").unwrap().as_dict().unwrap().get(b"ExtGState").unwrap().as_dict().unwrap().get(b"GS0").unwrap().as_dict().unwrap().clone();
        let mut keys = state.iter().map(|(key, _)| String::from_utf8_lossy(key).into_owned()).collect::<Vec<_>>(); keys.sort();
        assert_eq!(keys, ["CA", "Type", "ca"]);
        assert!(String::from_utf8(content).unwrap().starts_with("q\n/GS0 gs\n"));
    }

    #[test]
    fn every_line_ending_draws_and_fits_and_closed_ones_fill_with_ic() {
        for ending in LineEnding::ALL {
            let shape = line([ending, ending]);
            let content = text(&shape);
            let drawn = drawn_bounds(&shape).unwrap();
            assert!(drawn.left >= 0.0 && drawn.right <= 300.0, "{ending:?}");
            let closed = matches!(ending, LineEnding::Square | LineEnding::Circle | LineEnding::Diamond | LineEnding::ClosedArrow | LineEnding::RClosedArrow);
            assert_eq!(content.matches("\nB\n").count(), if closed { 2 } else { 0 }, "{ending:?}: {content}");
            let strokes = content.matches("\nS\n").count();
            assert_eq!(strokes, if ending == LineEnding::None || closed { 1 } else { 3 }, "{ending:?}: {content}");
        }
        let mut no_fill = line([LineEnding::ClosedArrow, LineEnding::None]); no_fill.interior = Vec::new();
        assert!(text(&no_fill).contains("h\ns\n"), "without /IC a closed ending is only stroked");
        assert_eq!(subject(&line([LineEnding::None, LineEnding::OpenArrow])), "Arrow");
        assert_eq!(subject(&line([LineEnding::Circle, LineEnding::None])), "Line");
    }

    #[test]
    fn the_open_arrow_points_away_from_the_line() {
        let mut shape = line([LineEnding::None, LineEnding::OpenArrow]);
        shape.points = vec![(10.0, 100.0), (110.0, 100.0)];
        let content = text(&shape);
        // Size 6 (3 x width 2), 30 degrees: the wings sit 5.196 back and 3 to each side of the tip.
        assert!(content.contains("104.803848 103.000000 m\n110.000000 100.000000 l\n104.803848 97.000000 l\nS\n"), "{content}");
    }

    #[test]
    fn a_shape_that_would_not_fit_its_rect_refuses() {
        let mut wide = line([LineEnding::None; 2]);
        wide.rect = CropBox { left: 49.0, bottom: 49.0, right: 251.0, top: 151.0 };
        assert!(validate_shape(&wide).is_ok(), "half of width 2 fits exactly");
        wide.width = 4.0;
        assert!(validate_shape(&wide).is_err(), "a wider stroke does not");
        let mut arrow = line([LineEnding::OpenArrow, LineEnding::None]);
        arrow.rect = CropBox { left: 49.0, bottom: 49.0, right: 251.0, top: 151.0 };
        assert!(validate_shape(&arrow).is_err(), "the arrow's wings reach past /Rect");
        assert!(fitted_rect(&arrow).is_ok_and(|rect| { arrow.rect = rect; validate_shape(&arrow).is_ok() }), "the fitted rect holds it");
        let mut thick = square(); thick.width = 70.0;
        assert!(validate_shape(&thick).is_err(), "a border wider than the shape");
    }

    #[test]
    fn invalid_values_refuse() {
        type Change = Box<dyn Fn(&mut Shape)>;
        let cases: Vec<(&str, Change)> = vec![
            ("NaN rect", Box::new(|shape: &mut Shape| shape.rect.left = f32::NAN)),
            ("empty rect", Box::new(|shape: &mut Shape| shape.rect.right = shape.rect.left)),
            ("huge rect", Box::new(|shape: &mut Shape| shape.rect.right = 2.0e7)),
            ("negative RD", Box::new(|shape: &mut Shape| shape.inset = [-1.0, 0.0, 0.0, 0.0])),
            ("NaN RD", Box::new(|shape: &mut Shape| shape.inset = [f32::NAN, 0.0, 0.0, 0.0])),
            ("RD over half", Box::new(|shape: &mut Shape| shape.inset = [30.0, 0.0, 30.0, 0.0])),
            ("points on a square", Box::new(|shape: &mut Shape| shape.points = vec![(1.0, 1.0)])),
            ("2-component colour", Box::new(|shape: &mut Shape| shape.stroke = vec![0.0, 1.0])),
            ("IC above 1", Box::new(|shape: &mut Shape| shape.interior = vec![1.5])),
            ("width over 100", Box::new(|shape: &mut Shape| shape.width = 101.0)),
            ("NaN width", Box::new(|shape: &mut Shape| shape.width = f32::NAN)),
            ("opacity above 1", Box::new(|shape: &mut Shape| shape.opacity = 1.5)),
            ("endings on a square", Box::new(|shape: &mut Shape| shape.endings = [LineEnding::OpenArrow, LineEnding::None])),
        ];
        for (label, change) in cases { let mut shape = square(); change(&mut shape); assert!(shape_appearance(&shape).is_err(), "{label}"); }
        let mut three = line([LineEnding::None; 2]); three.points.push((1.0, 1.0));
        assert!(validate_shape(&three).is_err(), "a line has two points");
        let mut nan = line([LineEnding::None; 2]); nan.points[1].0 = f32::INFINITY;
        assert!(validate_shape(&nan).is_err());
        let mut rd = line([LineEnding::None; 2]); rd.inset = [1.0, 0.0, 0.0, 0.0];
        assert!(validate_shape(&rd).is_err(), "only rectangles and ovals have /RD");
        assert!(validate_shape(&polygon(ShapeKind::Polygon, 4_096)).is_ok());
        assert!(validate_shape(&polygon(ShapeKind::Polygon, 4_097)).is_err());
        assert!(validate_shape(&polygon(ShapeKind::PolyLine, 1)).is_err());
        assert!(validate_shape(&polygon(ShapeKind::PolyLine, 2)).is_ok());
        assert!(validate_shape(&polygon(ShapeKind::Polygon, 2)).is_err(), "a polygon needs 3 vertices (code review P3)");
        let mut empty = polygon(ShapeKind::Polygon, 3); empty.points.clear(); empty.dash = Some(vec![3.0]);
        assert!(validate_shape(&empty).is_err(), "no panic on an empty polygon");
    }

    #[test]
    fn dash_patterns_follow_q2() {
        for (dash, ok) in [(vec![3.0], true), (vec![3.0, 2.0], true), (vec![0.0, 2.0], true), (vec![1.0; 8], true), (vec![], false), (vec![1.0; 9], false), (vec![0.0, 0.0], false),
            (vec![1000.5], false), (vec![-1.0, 2.0], false), (vec![f32::NAN], false), (vec![0.3], false), (vec![0.25, 0.25], false), (vec![0.5], true)] {
            assert_eq!(validate_dash(&dash).is_ok(), ok, "{dash:?}");
        }
        assert_eq!(dash_period(&[3.0]), 6.0, "an odd count repeats with on and off swapped");
        let mut dashed = square(); dashed.dash = Some(vec![3.0, 1.5]);
        assert!(text(&dashed).contains("[3.000000 1.500000] 0 d\n"), "written from the typed values, phase 0");
        // A 1e7-point outline at the shortest period passes the 100,000-period cap.
        let mut long = line([LineEnding::None; 2]);
        long.points = vec![(-4.0e6, 0.0), (4.0e6, 0.0)];
        long.rect = CropBox { left: -5.0e6, bottom: -10.0, right: 5.0e6, top: 10.0 };
        long.dash = Some(vec![0.5]);
        assert!(validate_shape(&long).is_err(), "8e6 / 1 periods is over 100,000");
        long.dash = Some(vec![50.0]);
        assert!(validate_shape(&long).is_ok(), "8e6 / 100 = 80,000 periods");
        let mut arrow = line([LineEnding::OpenArrow, LineEnding::None]); arrow.dash = Some(vec![4.0]);
        let content = text(&arrow);
        assert!(content.contains("[] 0 d\n"), "endings are drawn solid: {content}");
    }

    #[test]
    fn the_app_shape_builder_writes_acrobat_style_keys_and_a_fitted_rect() {
        let (mut document, _, _) = crate::annotation_patch::tests::foreign_ink(|_| {});
        let page = document.get_pages()[&1];
        let id = "0b4c6a3e-2f1d-4c8b-9a7e-5d3f2e1c0b9b";
        let arrow = line([LineEnding::None, LineEnding::ClosedArrow]);
        let made = new_shape(&mut document, page, id, &arrow, Some("D:20261205120000Z")).unwrap();
        let annotation = document.get_dictionary(made).unwrap().clone();
        assert_eq!(annotation.get(b"Subtype").unwrap().as_name().unwrap(), b"Line");
        assert_eq!(annotation.get(b"Subj").unwrap().as_str().unwrap(), b"Arrow");
        assert!(!annotation.has(b"T") && !annotation.has(b"IT"));
        assert_eq!(annotation.get(b"LE").unwrap().as_array().unwrap().iter().map(|name| name.as_name().unwrap().to_vec()).collect::<Vec<_>>(), [b"None".to_vec(), b"ClosedArrow".to_vec()]);
        let rect = annotation.get(b"Rect").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
        let drawn = drawn_bounds(&arrow).unwrap();
        assert_eq!(rect, [drawn.left, drawn.bottom, drawn.right, drawn.top], "the smallest rect that holds the line and its arrow");
        let mut dashed = square(); dashed.dash = Some(vec![3.0]); dashed.inset = [1.0; 4];
        let made = new_shape(&mut document, page, id, &dashed, None).unwrap();
        let annotation = document.get_dictionary(made).unwrap().clone();
        let border = annotation.get(b"BS").unwrap().as_dict().unwrap();
        assert_eq!(border.get(b"S").unwrap().as_name().unwrap(), b"D");
        assert_eq!(annotation.get(b"Subj").unwrap().as_str().unwrap(), b"Rectangle");
        assert!(annotation.has(b"RD") && !annotation.has(b"IC") && !annotation.has(b"L"));
        assert!(new_shape(&mut document, page, "pdf-workstation-note-1", &dashed, None).is_err(), "new shapes get UUIDs");
        let mut invisible = square(); invisible.stroke = Vec::new();
        assert!(new_shape(&mut document, page, id, &invisible, None).is_err(), "nothing to draw");
    }
}
