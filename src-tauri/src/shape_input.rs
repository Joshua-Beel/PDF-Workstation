//! The shape commands' input (SM3 P2-10 8b; SM7 ruling `sm7-ruling-annot-p2-10-wiring.md`, S5, S6 and S15): the typed
//! shape and style arguments, read through bounded visitors, and the mapping from displayed page fractions to a
//! source-space `Shape`.
use crate::annotation_model::{DisplayRect, ShapeInfo};
use crate::annotation_shape_patch::ShapeStyle;
use crate::annotation_shape_plan::AppShape;
use crate::annotation_shapes::{fitted_rect, validate_dash, validate_shape, LineEnding, Shape, ShapeKind, MAX_DASH_ENTRIES, MAX_SHAPE_VERTICES, MAX_SHAPE_WIDTH};
use crate::editor::CropBox;
use crate::pdf_engine::PageFrame;
use serde::de::{DeserializeSeed, Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::marker::PhantomData;

/// The largest colour: CMYK.
const MAX_COLOUR_COMPONENTS: usize = 4;

/// A list of at most `N` values, read through a visitor that refuses element `N + 1` before reading it (as
/// `DrawingStrokes` does, SM7 B5). Nothing is preallocated from a size hint.
#[derive(Clone, Debug, PartialEq)]
pub struct Bounded<T, const N: usize>(pub Vec<T>);

impl<'de, T: Deserialize<'de>, const N: usize> Deserialize<'de> for Bounded<T, N> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BoundedVisitor<T, const N: usize>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const N: usize> Visitor<'de> for BoundedVisitor<T, N> {
            type Value = Bounded<T, N>;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { write!(formatter, "a list of at most {N} values") }
            fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
                let mut values = Vec::new();
                loop {
                    if values.len() == N { return match sequence.next_element_seed(Refuse(N))? { None => Ok(Bounded(values)), Some(never) => match never {} }; }
                    match sequence.next_element()? { Some(value) => values.push(value), None => return Ok(Bounded(values)) }
                }
            }
        }
        deserializer.deserialize_seq(BoundedVisitor::<T, N>(PhantomData))
    }
}

/// A seed that refuses any element without reading it.
struct Refuse(usize);
impl<'de> DeserializeSeed<'de> for Refuse {
    type Value = std::convert::Infallible;
    fn deserialize<D: Deserializer<'de>>(self, _: D) -> Result<Self::Value, D::Error> { Err(D::Error::custom(format!("The list is limited to {} values.", self.0))) }
}

/// A line ending by its PDF name (`OpenArrow`, ...). An unknown name refuses (S15).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EndingName(pub LineEnding);
impl<'de> Deserialize<'de> for EndingName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NameVisitor;
        impl Visitor<'_> for NameVisitor {
            type Value = EndingName;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("a line ending name") }
            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Self::Value, E> { LineEnding::from_name(name.as_bytes()).map(EndingName).ok_or_else(|| E::custom("Unknown line ending.")) }
        }
        deserializer.deserialize_str(NameVisitor)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ShapeKindInput { Square, Circle, Line, Polygon, Polyline }

/// A box in displayed fractions of the shown page (x to the right, y down, each 0 to 1).
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DisplayedRect { pub x: f64, pub y: f64, pub width: f64, pub height: f64 }

pub type Colour = Bounded<f32, MAX_COLOUR_COMPONENTS>;

/// A new or replaced app shape as the frontend sends it (S15). `rect` is for a rectangle or oval, `points` for a line
/// (2), polygon or polyline, both in displayed fractions. `stroke` and `interior` are colours of 0, 1, 3 or 4
/// components (empty: none), `width` is in points, `dash` is the `/BS /D` array, `endings` the two `/LE` names
/// (lines and polylines). Every value is checked again by `validate_shape` once mapped.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShapeInput {
    pub kind: ShapeKindInput,
    #[serde(default)]
    pub rect: Option<DisplayedRect>,
    #[serde(default)]
    pub points: Option<Bounded<(f64, f64), MAX_SHAPE_VERTICES>>,
    #[serde(default)]
    pub stroke: Colour,
    #[serde(default)]
    pub interior: Colour,
    pub width: f32,
    pub opacity: f32,
    #[serde(default)]
    pub dash: Option<Bounded<f32, MAX_DASH_ENTRIES>>,
    #[serde(default)]
    pub endings: Option<[EndingName; 2]>,
}

impl<T, const N: usize> Default for Bounded<T, N> { fn default() -> Self { Self(Vec::new()) } }

/// A style change to another app's shape (S15, C5): only stroke, interior, width and endings. Dash and opacity are
/// not accepted (an unknown field refuses).
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ShapeStyleInput {
    #[serde(default)]
    pub stroke: Option<Colour>,
    #[serde(default)]
    pub interior: Option<Colour>,
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub endings: Option<[EndingName; 2]>,
}

fn valid_colour(colour: &[f32]) -> bool { matches!(colour.len(), 0 | 1 | 3 | 4) && colour.iter().all(|value| (0.0..=1.0).contains(value)) }

impl ShapeStyleInput {
    /// The checked style: at least one value, colours of 0, 1, 3 or 4 components in 0 to 1, a width in 0 to 100.
    /// Endings are checked against the shape's kind when the patch is made.
    pub fn style(&self) -> Result<ShapeStyle, String> {
        if self.stroke.is_none() && self.interior.is_none() && self.width.is_none() && self.endings.is_none() { return Err("Choose a colour, width or line ending to change.".into()); }
        if self.stroke.as_ref().is_some_and(|colour| !valid_colour(&colour.0)) || self.interior.as_ref().is_some_and(|colour| !valid_colour(&colour.0)) { return Err("The shape colour is out of range.".into()); }
        if self.width.is_some_and(|width| !(width.is_finite() && (0.0..=MAX_SHAPE_WIDTH).contains(&width))) { return Err("The shape width is out of range.".into()); }
        Ok(ShapeStyle { stroke: self.stroke.as_ref().map(|colour| colour.0.clone()), interior: self.interior.as_ref().map(|colour| colour.0.clone()), width: self.width, endings: self.endings.map(|endings| endings.map(|name| name.0)) })
    }
}

/// A source rectangle in displayed fractions of the shown page, not clipped to it.
pub(crate) fn displayed_rect(frame: &PageFrame, rect: CropBox) -> Option<DisplayRect> {
    let (a, b) = (frame.source_point(rect.left, rect.bottom).ok()?, frame.source_point(rect.right, rect.top).ok()?);
    Some(DisplayRect { x: a.0.min(b.0), y: a.1.min(b.1), width: (a.0 - b.0).abs(), height: (a.1 - b.1).abs() })
}

/// One of the app's shapes as the frontend shows it on `page` (the inverse of `source_shape`; P2-10 8c).
pub fn displayed_shape(frame: Option<&PageFrame>, page: usize, shape: &AppShape) -> ShapeInfo {
    let typed = &shape.shape;
    let kind = match typed.kind { ShapeKind::Square => "square", ShapeKind::Circle => "circle", ShapeKind::Line => "line", ShapeKind::Polygon => "polygon", ShapeKind::PolyLine => "polyline" };
    let rect = frame.and_then(|frame| displayed_rect(frame, typed.rect));
    let points = frame.and_then(|frame| typed.points.iter().map(|&(x, y)| frame.source_point(x, y).map(|(x, y)| [x, y])).collect::<Result<Vec<_>, _>>().ok()).unwrap_or_default();
    ShapeInfo { id: shape.id.clone(), page, kind, rect, points, stroke: typed.stroke.clone(), interior: typed.interior.clone(), width: typed.width, opacity: typed.opacity, dash: typed.dash.clone(), endings: typed.endings.map(LineEnding::name) }
}

/// How close an input's displayed geometry must be to the listed one to count as unchanged: only rounding, so that a
/// 1 pt move is a move on a page of any size PDF allows.
const SAME_GEOMETRY: f64 = 1e-6;
/// The frontend's `EDGE`: a listed value this little off the page is sent as the edge itself.
const SNAPPED: f64 = 1e-4;

fn near(sent: f64, listed: f64) -> bool {
    (sent - listed).abs() <= SAME_GEOMETRY || [(0.0, listed < 0.0), (1.0, listed > 1.0)].iter().any(|&(edge, off)| off && (sent - edge).abs() <= SAME_GEOMETRY && (listed - edge).abs() < SNAPPED)
}

/// Whether `sent` is the listed form of the source rectangle `current`.
pub(crate) fn same_displayed_rect(frame: &PageFrame, current: CropBox, sent: DisplayedRect) -> bool {
    let (Ok(a), Ok(b)) = (frame.source_point(current.left, current.bottom), frame.source_point(current.right, current.top)) else { return false };
    near(sent.x, a.0.min(b.0)) && near(sent.y, a.1.min(b.1)) && near(sent.x + sent.width, a.0.max(b.0)) && near(sent.y + sent.height, a.1.max(b.1))
}

/// The app shape `current` restyled by `input`, when `input` carries `current`'s own listed geometry: its source
/// geometry is kept, so a shape that a later crop left partly off the page can still be restyled (P2-10 8c). `None`
/// when the geometry differs, and `source_shape` then maps it, refusing anything off the page.
pub fn restyled_in_place(frame: &PageFrame, current: &Shape, input: &ShapeInput) -> Option<Result<Shape, String>> {
    if kind_of(input.kind) != current.kind { return None; }
    let same = match (current.kind, input.rect, &input.points) {
        (ShapeKind::Square | ShapeKind::Circle, Some(rect), None) => same_displayed_rect(frame, current.rect, rect),
        (ShapeKind::Line | ShapeKind::Polygon | ShapeKind::PolyLine, None, Some(points)) => points.0.len() == current.points.len()
            && points.0.iter().zip(&current.points).all(|(&(x, y), &(px, py))| frame.source_point(px, py).is_ok_and(|(px, py)| near(x, px) && near(y, py))),
        _ => false,
    };
    same.then(|| styled(Shape { rect: current.rect, inset: current.inset, points: current.points.clone(), ..bare(current.kind, input) }, input))
}

fn kind_of(kind: ShapeKindInput) -> ShapeKind {
    match kind { ShapeKindInput::Square => ShapeKind::Square, ShapeKindInput::Circle => ShapeKind::Circle, ShapeKindInput::Line => ShapeKind::Line, ShapeKindInput::Polygon => ShapeKind::Polygon, ShapeKindInput::Polyline => ShapeKind::PolyLine }
}

/// `input`'s style on a shape with no geometry yet.
fn bare(kind: ShapeKind, input: &ShapeInput) -> Shape {
    Shape { kind, rect: CropBox { left: 0.0, bottom: 0.0, right: 1.0, top: 1.0 }, inset: [0.0; 4], points: Vec::new(), stroke: input.stroke.0.clone(), interior: input.interior.0.clone(), width: input.width, opacity: input.opacity,
        dash: input.dash.as_ref().map(|dash| dash.0.clone()), endings: input.endings.map_or([LineEnding::None; 2], |endings| endings.map(|name| name.0)) }
}

/// The value checks shared by a new geometry and a restyle in place, then the drawn `/Rect` and `validate_shape`.
fn styled(mut shape: Shape, input: &ShapeInput) -> Result<Shape, String> {
    if let Some(dash) = &input.dash { validate_dash(&dash.0)?; }
    if !valid_colour(&shape.stroke) || !valid_colour(&shape.interior) { return Err("The shape colour is out of range.".into()); }
    if !(shape.width.is_finite() && (0.0..=MAX_SHAPE_WIDTH).contains(&shape.width)) { return Err("The shape width is out of range.".into()); }
    if crate::annotation_shape_plan::open_stroke_missing(&shape) { return Err(crate::annotation_shape_plan::OPEN_SHAPE_NEEDS_STROKE.into()); }
    shape.rect = fitted_rect(&shape)?;
    validate_shape(&shape)?;
    Ok(shape)
}

/// The source-space shape for `input` on a page shown under `frame` (S5): every point and both corners of the box map
/// through `PageFrame::displayed_point`, which refuses anything off the page, so nothing is clipped. A line, polygon
/// or polyline gets the smallest `/Rect` that holds it (`fitted_rect`). The result passes `validate_shape`.
pub fn source_shape(frame: &PageFrame, input: &ShapeInput) -> Result<Shape, String> {
    let on_page = |x: f64, y: f64| frame.displayed_point(x, y).map_err(|_| "Every point of a shape must be on the page.".to_owned());
    let kind = kind_of(input.kind);
    let (rect, points) = match (kind, input.rect, &input.points) {
        (ShapeKind::Square | ShapeKind::Circle, Some(rect), None) => {
            if ![rect.x, rect.y, rect.width, rect.height].iter().all(|value| value.is_finite()) || rect.width <= 0.0 || rect.height <= 0.0 { return Err("The shape has an invalid rectangle.".into()); }
            let (a, b) = (on_page(rect.x, rect.y)?, on_page(rect.x + rect.width, rect.y + rect.height)?);
            (CropBox { left: a.0.min(b.0), bottom: a.1.min(b.1), right: a.0.max(b.0), top: a.1.max(b.1) }, Vec::new())
        }
        (ShapeKind::Line | ShapeKind::Polygon | ShapeKind::PolyLine, None, Some(points)) => {
            let points = points.0.iter().map(|&(x, y)| on_page(x, y)).collect::<Result<Vec<_>, _>>()?;
            // A placeholder box: `fitted_rect` below gives the real one from the drawn bounds.
            (CropBox { left: 0.0, bottom: 0.0, right: 1.0, top: 1.0 }, points)
        }
        (ShapeKind::Square | ShapeKind::Circle, _, _) => return Err("A rectangle or oval needs a box and no points.".into()),
        _ => return Err("A line, polygon or polyline needs points and no box.".into()),
    };
    styled(Shape { rect, points, ..bare(kind, input) }, input)
}

#[cfg(test)]
#[path = "shape_input_tests.rs"]
mod tests;
