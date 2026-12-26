//! The Fill & Sign commands' input and list values: typed arguments read through bounded visitors, the mapping from
//! displayed page fractions to the source page, and the values the mark list sends back. The model checks every value
//! again (`fill_items::validate_plan`). No message here repeats what was typed or drawn.
use crate::{
    annotation_model::DisplayRect,
    editor::{CropBox, PageSpec},
    fill_items::{self, FillItem, FillKind, FillText, Mark, Signature, Strokes, MAX_STROKES, MAX_STROKE_POINTS, MAX_TEXT_CHARS},
    pdf_engine::PageFrame,
    shape_input::{displayed_rect, Bounded},
    signature_picture::SignaturePictures,
};
use serde::{de::Visitor, Deserialize, Deserializer, Serialize};
use std::sync::Arc;

const TEXT_OFF_PAGE: &str = "This text does not fit on the page here. Move it, shorten it or choose a smaller size.";
const OFF_PAGE: &str = "Place the mark on the visible part of the page.";

/// One line of text: refused past what 1,000 characters can take before it is copied.
#[derive(Clone, PartialEq)]
pub struct LineText(String);
impl<'de> Deserialize<'de> for LineText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextVisitor;
        impl Visitor<'_> for TextVisitor {
            type Value = LineText;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("one line of text") }
            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<LineText, E> {
                if text.len() > MAX_TEXT_CHARS * 4 { return Err(E::custom(format!("Text is limited to {MAX_TEXT_CHARS} characters."))); }
                Ok(LineText(text.to_owned()))
            }
        }
        deserializer.deserialize_str(TextVisitor)
    }
}

/// A new mark. `x` and `y` are the upper-left corner in displayed fractions of the shown page (y down). `width` and
/// `height` are for everything but text, whose box is always made as large as the text needs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MarkInput {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    pub colour: [f32; 3],
    pub kind: MarkKindInput,
}

/// `strokes` holds `[x, y]` shares of the mark's box, y down as it was drawn. `picture` names a picture that
/// `choose_signature_picture` read; the window never sends a path or picture bytes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub enum MarkKindInput {
    Text { text: LineText, size: f32 },
    Tick { width: f32 },
    Cross { width: f32 },
    Dot {},
    SignatureText { text: LineText, size: f32 },
    SignatureDrawing { strokes: Bounded<Bounded<(f32, f32), MAX_STROKE_POINTS>, MAX_STROKES>, width: f32 },
    SignaturePicture { picture: String },
}

/// A new mark whose content is resolved: what the worker places.
pub(crate) struct NewMark { pub x: f64, pub y: f64, pub size: Option<(f64, f64)>, pub colour: [f32; 3], pub kind: FillKind }

impl MarkInput {
    pub(crate) fn resolve(self, pictures: &SignaturePictures) -> Result<NewMark, String> {
        let kind = match self.kind {
            MarkKindInput::Text { text, size } => FillKind::Text(FillText { text: text.0, size }),
            MarkKindInput::SignatureText { text, size } => FillKind::Signature(Signature::Text(FillText { text: text.0, size })),
            MarkKindInput::Tick { width } => FillKind::Mark { mark: Mark::Tick, width },
            MarkKindInput::Cross { width } => FillKind::Mark { mark: Mark::Cross, width },
            MarkKindInput::Dot {} => FillKind::Mark { mark: Mark::Dot, width: fill_items::MIN_LINE_WIDTH },
            MarkKindInput::SignatureDrawing { strokes, width } => {
                let strokes = strokes.0.into_iter().map(|stroke| stroke.0.into_iter().map(|(x, y)| (x, 1.0 - y)).collect()).collect();
                FillKind::Signature(Signature::Strokes(Arc::new(Strokes::new(strokes, width)?)))
            }
            MarkKindInput::SignaturePicture { picture } => FillKind::Signature(Signature::Image(pictures.get(&picture)?)),
        };
        let size = match (self.width, self.height) { (Some(width), Some(height)) => Some((width, height)), (None, None) => None, _ => return Err(SIZE.into()) };
        Ok(NewMark { x: self.x, y: self.y, size, colour: self.colour, kind })
    }
}
const SIZE: &str = "The mark's size is invalid.";

impl NewMark {
    /// The source box and turns of the mark on a page shown under `frame`.
    pub(crate) fn placed(&self, frame: &PageFrame) -> Result<(CropBox, u8), String> {
        match (fill_items::text_extent(&self.kind)?, self.size) {
            (Some(extent), None) => text_box(frame, frame.displayed_point(self.x, self.y)?, frame.turns(), extent).map(|rect| (rect, frame.turns())),
            (None, Some((width, height))) => Ok((displayed_box(frame, self.x, self.y, width, height)?, frame.turns())),
            _ => Err(SIZE.into()),
        }
    }
}

fn displayed_box(frame: &PageFrame, x: f64, y: f64, width: f64, height: f64) -> Result<CropBox, String> {
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) { return Err(SIZE.into()); }
    fill_items::place(frame, x, y, width, height).map(|(rect, _)| rect).map_err(|_| OFF_PAGE.to_owned())
}

/// The box of `extent` whose upper-left corner, in the orientation `turns`, is the source point `corner`. It must lie
/// on the shown page.
fn text_box(frame: &PageFrame, corner: (f32, f32), turns: u8, extent: (f32, f32)) -> Result<CropBox, String> {
    within(frame, corner_box(corner, turns, extent)).ok_or_else(|| TEXT_OFF_PAGE.into())
}
/// `rect`, which must lie on the shown page. What rounding puts over an edge is moved back.
fn within(frame: &PageFrame, mut rect: CropBox) -> Option<CropBox> {
    const ROUNDING: f32 = 0.01;
    let (page, width, height) = (frame.visible(), rect.right - rect.left, rect.top - rect.bottom);
    if rect.left < page.left && rect.left >= page.left - ROUNDING { rect.left = page.left; rect.right = page.left + width; }
    if rect.right > page.right && rect.right <= page.right + ROUNDING { rect.right = page.right; rect.left = page.right - width; }
    if rect.bottom < page.bottom && rect.bottom >= page.bottom - ROUNDING { rect.bottom = page.bottom; rect.top = page.bottom + height; }
    if rect.top > page.top && rect.top <= page.top + ROUNDING { rect.top = page.top; rect.bottom = page.top - height; }
    page.contains(rect).then_some(rect)
}
fn corner_box((x, y): (f32, f32), turns: u8, (width, height): (f32, f32)) -> CropBox {
    match turns {
        0 => CropBox { left: x, bottom: y - height, right: x + width, top: y },
        1 => CropBox { left: x, bottom: y, right: x + height, top: y + width },
        2 => CropBox { left: x - width, bottom: y, right: x, top: y + height },
        _ => CropBox { left: x - height, bottom: y - width, right: x, top: y },
    }
}
/// The source point of a box's upper-left corner in the orientation `turns`.
fn corner_of(rect: CropBox, turns: u8) -> (f32, f32) { match turns { 0 => (rect.left, rect.top), 1 => (rect.left, rect.bottom), 2 => (rect.right, rect.bottom), _ => (rect.right, rect.top) } }

/// A change to a placed mark. `x` and `y` move it, as shown now. `width` and `height` are shares of the shown page and
/// resize it, not text. `text` and `size` are for typed text and typed signatures, `line` for a tick or cross. The mark
/// keeps its kind and the way it was turned.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MarkChange {
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub height: Option<f64>,
    #[serde(default)]
    pub colour: Option<[f32; 3]>,
    #[serde(default)]
    pub text: Option<LineText>,
    #[serde(default)]
    pub size: Option<f32>,
    #[serde(default)]
    pub line: Option<f32>,
}

impl MarkChange {
    pub(crate) fn applied(self, frame: &PageFrame, current: &FillItem) -> Result<FillItem, String> {
        let mut item = current.clone();
        let invalid = || "This change does not apply to this mark.".to_owned();
        if let Some(colour) = self.colour {
            if matches!(item.kind, FillKind::Signature(Signature::Image(_))) { return Err(invalid()); }
            item.colour = colour;
        }
        if self.text.is_some() || self.size.is_some() {
            let (FillKind::Text(text) | FillKind::Signature(Signature::Text(text))) = &mut item.kind else { return Err(invalid()) };
            if let Some(changed) = self.text { text.text = changed.0; }
            if let Some(size) = self.size { text.size = size; }
        }
        if let Some(line) = self.line {
            let FillKind::Mark { mark: Mark::Tick | Mark::Cross | Mark::Line | Mark::Box, width } = &mut item.kind else { return Err(invalid()) };
            *width = line;
        }
        let extent = fill_items::text_extent(&item.kind)?;
        let resized = extent.is_some_and(|_| match (&item.kind, &current.kind) {
            (FillKind::Text(next) | FillKind::Signature(Signature::Text(next)), FillKind::Text(old) | FillKind::Signature(Signature::Text(old))) => next != old,
            _ => false,
        });
        match (self.x, self.y, self.width, self.height) {
            // Its corner stays where it is. A text that is not changed keeps its box even where a crop hides it.
            (None, None, None, None) => if let (Some(extent), true) = (extent, resized) { item.rect = text_box(frame, corner_of(item.rect, item.turns), item.turns, extent)?; },
            (Some(x), Some(y), None, None) => {
                let corner = frame.displayed_point(x, y).map_err(|_| OFF_PAGE.to_owned())?;
                // The size in source space, then as shown now: a mark turned with its page keeps its own orientation.
                let (width, height) = match extent { Some((width, height)) if item.turns % 2 == 0 => (width, height), Some((width, height)) => (height, width), None => (item.rect.right - item.rect.left, item.rect.top - item.rect.bottom) };
                let shown = if frame.turns() % 2 == 0 { (width, height) } else { (height, width) };
                item.rect = within(frame, corner_box(corner, frame.turns(), shown)).ok_or(if extent.is_some() { TEXT_OFF_PAGE } else { OFF_PAGE })?;
            }
            (Some(x), Some(y), Some(width), Some(height)) if extent.is_none() => item.rect = displayed_box(frame, x, y, width, height)?,
            _ => return Err(SIZE.into()),
        }
        Ok(item)
    }
}

/// One mark as the window lists it. `rect` is in displayed fractions of the shown page, not clipped. `turned` is how
/// many clockwise quarter turns it now lies from upright. `line` is a tick's or cross's line width in points.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkInfo {
    pub id: String,
    pub page: usize,
    pub rect: Option<DisplayRect>,
    pub turned: u8,
    pub kind: &'static str,
    pub colour: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<f32>,
}

/// `reason` says why this PDF cannot take marks; it is looked for only when asked. `unprotected` is a PDF unlocked with
/// its owner password: its copy has no password, and its unsaved edits are not kept for crash recovery.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkList { pub document_id: u64, pub revision: u64, pub reason: Option<String>, pub unprotected: bool, pub marks: Vec<MarkInfo> }

pub(crate) fn listed(frame: Option<&PageFrame>, page: usize, spec: &PageSpec) -> Vec<MarkInfo> {
    spec.fills.iter().map(|item| {
        let (kind, text, line) = match &item.kind {
            FillKind::Text(text) => ("text", Some(text), None),
            FillKind::Mark { mark, width } => (match mark { Mark::Tick => "tick", Mark::Cross => "cross", Mark::Dot => "dot", Mark::Line => "line", Mark::Box => "box" }, None, (*mark != Mark::Dot).then_some(*width)),
            FillKind::Signature(Signature::Text(text)) => ("signatureText", Some(text), None),
            FillKind::Signature(Signature::Strokes(_)) => ("signatureDrawing", None, None),
            FillKind::Signature(Signature::Image(_)) => ("signaturePicture", None, None),
        };
        MarkInfo {
            id: item.id.clone(), page, rect: frame.and_then(|frame| displayed_rect(frame, item.rect)), turned: frame.map_or(0, |frame| (frame.turns() + 4 - item.turns) % 4),
            kind, colour: item.colour, text: text.map(|text| text.text.clone()), size: text.map(|text| text.size), line,
        }
    }).collect()
}

/// What to tell the user before a copy is saved (SM7 A-11, A-12).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkNotice { pub page: usize, pub id: String, pub kind: &'static str }
/// `marks` counts the marks a copy would hold.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkCheck { pub marks: usize, pub notices: Vec<MarkNotice> }

impl From<crate::fill_write::FillNotice> for MarkNotice {
    fn from(notice: crate::fill_write::FillNotice) -> Self {
        use crate::fill_write::FillNotice::{HiddenByCrop, UnderAnnotation};
        match notice {
            HiddenByCrop { page, id, wholly } => Self { page, id, kind: if wholly { "hidden" } else { "partlyHidden" } },
            UnderAnnotation { page, id } => Self { page, id, kind: "covered" },
        }
    }
}

#[cfg(test)]
#[path = "fill_input_tests.rs"]
mod tests;
