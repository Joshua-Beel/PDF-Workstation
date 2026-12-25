//! The text box commands' input and list values (SM3 P2-8 wiring; SM7 ruling `sm7-ruling-freetext-wiring`, W17 and
//! W20): typed arguments read through bounded visitors, the mapping from displayed page fractions to a source-space
//! `FreeText`, and the values the annotation list sends back.
use crate::annotation_freetext::{validate_freetext, Align, DaFont, FreeText, Rotation, StandardFont};
use crate::annotation_freetext_patch::FreeTextStyle;
use crate::annotation_freetext_plan::{overflows, AppTextBox};
use crate::annotation_model::{DisplayRect, MAX_TEXT_BYTES};
use crate::editor::CropBox;
use crate::pdf_engine::PageFrame;
use crate::shape_input::{same_displayed_rect, Bounded, DisplayedRect};
use serde::de::Visitor;
use serde::{Deserialize, Deserializer, Serialize};

/// What a new text box gets for a value the frontend leaves out (the ruling's defaults, open for a product choice):
/// Helvetica 12, black, no fill, opaque, left aligned. It never has a border (W11).
const DEFAULT_FONT: StandardFont = StandardFont::Helvetica;
const DEFAULT_SIZE: f32 = 12.0;
const DEFAULT_COLOUR: [f32; 3] = [0.0; 3];
const DEFAULT_OPACITY: f32 = 1.0;

/// Gray or RGB.
pub type TextColour = Bounded<f32, 3>;

/// Text box text: refused past 8 KiB before it is copied, with every line break as `\n`.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxText(pub String);
impl<'de> Deserialize<'de> for BoxText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextVisitor;
        impl Visitor<'_> for TextVisitor {
            type Value = BoxText;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("text of at most 8 KiB") }
            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<BoxText, E> {
                if text.len() > MAX_TEXT_BYTES { return Err(E::custom("Each text box is limited to 8 KiB of text.")); }
                Ok(BoxText(text.replace("\r\n", "\n").replace('\r', "\n")))
            }
        }
        deserializer.deserialize_str(TextVisitor)
    }
}

/// One of the 12 Latin standard fonts by its PDF name (`Helvetica-Bold`, ...). Anything else refuses.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontName(pub StandardFont);
impl<'de> Deserialize<'de> for FontName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NameVisitor;
        impl Visitor<'_> for NameVisitor {
            type Value = FontName;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("a standard font name") }
            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<FontName, E> {
                StandardFont::ALL.into_iter().find(|font| font.is_latin() && font.name() == name).map(FontName).ok_or_else(|| E::custom("Unknown text box font."))
            }
        }
        deserializer.deserialize_str(NameVisitor)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AlignInput { Left, Centre, Right }
impl From<AlignInput> for Align { fn from(align: AlignInput) -> Self { match align { AlignInput::Left => Self::Left, AlignInput::Centre => Self::Centre, AlignInput::Right => Self::Right } } }
impl From<Align> for AlignInput { fn from(align: Align) -> Self { match align { Align::Left => Self::Left, Align::Centre => Self::Centre, Align::Right => Self::Right } } }

/// A new or replaced app text box as the frontend sends it. `rect` is in displayed fractions of the shown page. A value
/// left out is the default for a new box, and stays as it is on an existing one. `rotation` is `/Rotate` in degrees
/// (0, 90, 180 or 270); left out, a new box reads upright on the page as it is shown.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextBoxInput {
    pub rect: DisplayedRect,
    pub text: BoxText,
    #[serde(default)]
    pub font: Option<FontName>,
    #[serde(default)]
    pub size: Option<f32>,
    #[serde(default)]
    pub text_colour: Option<TextColour>,
    #[serde(default)]
    pub fill: Option<TextColour>,
    #[serde(default)]
    pub opacity: Option<f32>,
    #[serde(default)]
    pub align: Option<AlignInput>,
    #[serde(default)]
    pub rotation: Option<i64>,
}

/// A change to another app's text box: its text, its fill or its text colour, any of them together. Anything else
/// refuses.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextBoxEditInput {
    #[serde(default)]
    pub text: Option<BoxText>,
    #[serde(default)]
    pub fill: Option<TextColour>,
    #[serde(default)]
    pub text_colour: Option<TextColour>,
}

impl TextBoxEditInput {
    /// The checked change: at least one value, a fill of 0 (none), 1 or 3 components and a text colour of 1 or 3, each
    /// in 0 to 1. The text is checked when the patch is made.
    pub fn change(self) -> Result<(FreeTextStyle, Option<String>), String> {
        if self.text.is_none() && self.fill.is_none() && self.text_colour.is_none() { return Err("Choose text or a colour to change.".into()); }
        let valid = |colour: &TextColour, empty: bool| (matches!(colour.0.len(), 1 | 3) || empty && colour.0.is_empty()) && colour.0.iter().all(|value| (0.0..=1.0).contains(value));
        if self.fill.as_ref().is_some_and(|colour| !valid(colour, true)) || self.text_colour.as_ref().is_some_and(|colour| !valid(colour, false)) { return Err("The text box colour is out of range.".into()); }
        Ok((FreeTextStyle { fill: self.fill.map(|colour| colour.0), text_colour: self.text_colour.map(|colour| colour.0) }, self.text.map(|text| text.0)))
    }
}

/// The source-space text box for `input` on a page shown under `frame`: both corners map through
/// `PageFrame::displayed_point`, which refuses anything off the page. When `current` is given and `input` carries its
/// listed rectangle, its source rectangle is kept, so a box a later crop left partly off the page can still be
/// changed. The result passes `validate_freetext`.
pub fn source_text_box(frame: &PageFrame, current: Option<&FreeText>, input: &TextBoxInput) -> Result<FreeText, String> {
    let sent = input.rect;
    let rect = match current {
        Some(current) if same_displayed_rect(frame, current.rect, sent) => current.rect,
        _ => {
            if ![sent.x, sent.y, sent.width, sent.height].iter().all(|value| value.is_finite()) || sent.width <= 0.0 || sent.height <= 0.0 { return Err("The text box has an invalid rectangle.".into()); }
            let corner = |x: f64, y: f64| frame.displayed_point(x, y).map_err(|_| "The whole text box must be on the page.".to_owned());
            let (a, b) = (corner(sent.x, sent.y)?, corner(sent.x + sent.width, sent.y + sent.height)?);
            CropBox { left: a.0.min(b.0), bottom: a.1.min(b.1), right: a.0.max(b.0), top: a.1.max(b.1) }
        }
    };
    let rotation = match input.rotation {
        Some(degrees) => Rotation::from_degrees(degrees).ok_or("A text box can be turned by 0, 90, 180 or 270 degrees.")?,
        None => match current { Some(current) => current.rotation, None => Rotation::from_degrees(i64::from(frame.turns()) * 90).ok_or("The page's orientation could not be read.")? },
    };
    let freetext = FreeText {
        rect, inset: [0.0; 4], text: input.text.0.clone(), rotation, border_colour: Vec::new(), border_width: 0.0,
        font: DaFont { font: input.font.map(|name| name.0).or(current.map(|current| current.font.font)).unwrap_or(DEFAULT_FONT), alias: false },
        size: input.size.or(current.map(|current| current.size)).unwrap_or(DEFAULT_SIZE),
        text_colour: input.text_colour.as_ref().map(|colour| colour.0.clone()).or(current.map(|current| current.text_colour.clone())).unwrap_or(DEFAULT_COLOUR.to_vec()),
        fill: input.fill.as_ref().map(|colour| colour.0.clone()).or(current.map(|current| current.fill.clone())).unwrap_or_default(),
        opacity: input.opacity.or(current.map(|current| current.opacity)).unwrap_or(DEFAULT_OPACITY),
        align: input.align.map(Align::from).or(current.map(|current| current.align)).unwrap_or(Align::Left),
    };
    validate_freetext(&freetext)?;
    Ok(freetext)
}

/// The values of a text box the app can edit. `overflow` says the app's own layout of the text is cut by the box
/// (W20); in a box another app drew and this app has not redrawn, that app's lines can differ.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextBoxValues { pub text: String, pub font: &'static str, pub size: f32, pub text_colour: Vec<f32>, pub fill: Vec<f32>, pub opacity: f32, pub align: AlignInput, pub rotation: i64, pub overflow: bool }

impl TextBoxValues {
    pub fn of(freetext: &FreeText) -> Result<Self, String> {
        Ok(Self { text: freetext.text.clone(), font: freetext.font.font.name(), size: freetext.size, text_colour: freetext.text_colour.clone(), fill: freetext.fill.clone(), opacity: freetext.opacity, align: freetext.align.into(), rotation: freetext.rotation.degrees(), overflow: overflows(freetext)? })
    }
}

/// One of the app's own text boxes in the plan: its ID, for `update_text_box` and `delete_text_box`, its rectangle in
/// displayed fractions of the shown page (not clipped; `None` when the page's orientation cannot be read), and its
/// values.
#[derive(Clone, Debug, Serialize)]
pub struct TextBoxInfo { pub id: String, pub page: usize, pub rect: Option<DisplayRect>, #[serde(flatten)] pub values: TextBoxValues }

pub fn displayed_text_box(frame: Option<&PageFrame>, page: usize, text_box: &AppTextBox) -> Result<TextBoxInfo, String> {
    let rect = frame.and_then(|frame| crate::shape_input::displayed_rect(frame, text_box.freetext.rect));
    Ok(TextBoxInfo { id: text_box.id.clone(), page, rect, values: TextBoxValues::of(&text_box.freetext)? })
}

#[cfg(test)]
#[path = "freetext_input_tests.rs"]
mod tests;
