//! Recognising the app's own saved text boxes (SM7 ruling `sm7-ruling-freetext-wiring` W12, under the conditions of
//! `sm7-ruling-delete-after-reopen`), as `annotation_shape_owned` does for shapes. A text box is the app's only when it
//! is, key for key and byte for byte, what `text_box_annotation` and `freetext_appearance` write for the typed values
//! read back from it; any other is another app's. Uniqueness, references, the
//! shared limits and the document refusals are in `comments::read_owned`.
use crate::annotation_drawing_owned::{exact_keys, number, same, stream_is, text};
use crate::annotation_freetext::{freetext_appearance, parse_default_appearance, Align, FreeText, Rotation, MAX_DA_BYTES};
use crate::annotation_freetext_plan::{text_box_annotation, validate_app_text_box, AppTextBox};
use crate::annotation_model::MAX_TEXT_BYTES;
use crate::annotation_shape_owned::numbers;
use crate::editor::CropBox;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};

fn string<'a>(dict: &'a Dictionary, key: &[u8], limit: usize) -> Option<&'a [u8]> { match dict.get(key) { Ok(Object::String(bytes, _)) if bytes.len() <= limit => Some(bytes), _ => None } }
fn integer(dict: &Dictionary, key: &[u8]) -> Option<i64> { match dict.get(key) { Ok(Object::Integer(value)) => Some(*value), _ => None } }

/// The typed text box and its appearance stream's id when `annotation` on `page_id` is exactly the annotation the app
/// writes for it. Direct values only, within the app's own limits, and no text is laid out: that is
/// `appearance_matches`, run after the caller has charged the box to the shared limits.
pub(crate) fn app_text_box(page_id: ObjectId, annotation: &Dictionary) -> Option<(AppTextBox, ObjectId)> {
    if !matches!(annotation.get(b"Subtype"), Ok(Object::Name(name)) if name == b"FreeText") || integer(annotation, b"F") != Some(4) { return None; }
    let appearance = match annotation.get(b"AP") { Ok(Object::Dictionary(ap)) if exact_keys(ap, &[b"N"]) => match ap.get(b"N") { Ok(Object::Reference(id)) => *id, _ => return None }, _ => return None };
    let rect = numbers(annotation, b"Rect").filter(|rect| rect.len() == 4)?;
    let da = parse_default_appearance(string(annotation, b"DA", MAX_DA_BYTES)?).ok()?;
    let freetext = FreeText {
        rect: CropBox { left: rect[0], bottom: rect[1], right: rect[2], top: rect[3] }, inset: [0.0; 4],
        text: string(annotation, b"Contents", MAX_TEXT_BYTES)?.iter().map(|byte| crate::annotations::pdfdoc(*byte)).collect::<Option<String>>()?,
        font: da.font, size: da.size, text_colour: da.colour,
        fill: if annotation.has(b"C") { numbers(annotation, b"C")? } else { Vec::new() },
        border_colour: Vec::new(), border_width: 0.0, opacity: number(annotation.get(b"CA").ok()?)?,
        align: Align::from_q(integer(annotation, b"Q")?)?,
        rotation: if annotation.has(b"Rotate") { Rotation::from_degrees(integer(annotation, b"Rotate")?)? } else { Rotation::R0 },
    };
    let text_box = AppTextBox { id: text(annotation, b"NM")?.to_owned(), freetext, created: text(annotation, b"CreationDate")?.to_owned(), modified: text(annotation, b"M")?.to_owned() };
    validate_app_text_box(&text_box).ok()?;
    let mut expected = text_box_annotation(&text_box).ok()?;
    expected.set("P", page_id);
    expected.set("AP", dictionary! { "N" => appearance });
    (expected.len() == annotation.len() && expected.iter().all(|(key, value)| annotation.get(key).is_ok_and(|other| same(value, other)))).then_some((text_box, appearance))
}

/// Whether the appearance stream is, to the byte, what the app builds for `text_box`.
pub(crate) fn appearance_matches(document: &Document, text_box: &AppTextBox, appearance: ObjectId) -> bool {
    freetext_appearance(&text_box.freetext).is_ok_and(|expected| stream_is(document, appearance, &expected.form, &expected.content))
}
