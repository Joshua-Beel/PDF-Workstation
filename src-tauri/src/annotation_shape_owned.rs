//! Recognising the app's own saved shapes (SM7 ruling `sm7-ruling-delete-after-reopen`, R1 and R2), as
//! `annotation_drawing_owned` does for drawings. A shape is the app's only when it is, key for key and byte for byte,
//! what `shape_annotation` and `shape_appearance` write for the typed values read back from it. There is no marker or
//! signature: a copy that is exact in every byte counts as the app's, and deleting it changes nothing else. Any other
//! shape is another app's, and the writer never deletes or regenerates it. Uniqueness, references, the shared limits
//! and the document refusals (R3, R4, R9, R10) are in `comments::read_owned`.
use crate::annotation_drawing_owned::{exact_keys, number, same, stream_is, text};
use crate::annotation_shape_plan::{validate_app_shape, AppShape};
use crate::annotation_shapes::{shape_annotation, shape_appearance, LineEnding, Shape, ShapeKind, MAX_SHAPE_VERTICES};
use crate::editor::CropBox;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};

pub(crate) fn numbers(dict: &Dictionary, key: &[u8]) -> Option<Vec<f32>> {
    match dict.get(key) { Ok(Object::Array(values)) if values.len() <= MAX_SHAPE_VERTICES * 2 => values.iter().map(number).collect(), _ => None }
}

/// The typed shape and its appearance stream's id when `annotation` on `page_id` is exactly the annotation the app
/// writes for it. Direct values only, bounded arrays, and no appearance is built: that is `appearance_matches`, run
/// after the caller has charged the shape to the shared limits.
pub(crate) fn app_shape(page_id: ObjectId, annotation: &Dictionary) -> Option<(AppShape, ObjectId)> {
    let kind = match annotation.get(b"Subtype") { Ok(Object::Name(name)) => ShapeKind::from_subtype(name)?, _ => return None };
    if !matches!(annotation.get(b"F"), Ok(Object::Integer(4))) { return None; }
    let appearance = match annotation.get(b"AP") { Ok(Object::Dictionary(ap)) if exact_keys(ap, &[b"N"]) => match ap.get(b"N") { Ok(Object::Reference(id)) => *id, _ => return None }, _ => return None };
    let border = match annotation.get(b"BS") { Ok(Object::Dictionary(border)) => border, _ => return None };
    let rect = numbers(annotation, b"Rect").filter(|rect| rect.len() == 4)?;
    let points = match kind { ShapeKind::Line => numbers(annotation, b"L").filter(|ends| ends.len() == 4)?, ShapeKind::Polygon | ShapeKind::PolyLine => numbers(annotation, b"Vertices")?, _ => Vec::new() };
    if points.len() % 2 != 0 { return None; }
    let endings = match annotation.get(b"LE") {
        Err(_) => [LineEnding::None; 2],
        Ok(Object::Array(names)) if names.len() == 2 => {
            let ending = |value: &Object| LineEnding::ALL.into_iter().find(|ending| matches!(value, Object::Name(name) if name == ending.name().as_bytes()));
            [ending(&names[0])?, ending(&names[1])?]
        }
        Ok(_) => return None,
    };
    let shape = Shape {
        kind, rect: CropBox { left: rect[0], bottom: rect[1], right: rect[2], top: rect[3] },
        inset: if annotation.has(b"RD") { numbers(annotation, b"RD")?.try_into().ok()? } else { [0.0; 4] },
        points: points.chunks_exact(2).map(|pair| (pair[0], pair[1])).collect(),
        stroke: numbers(annotation, b"C")?, interior: if annotation.has(b"IC") { numbers(annotation, b"IC")? } else { Vec::new() },
        width: number(border.get(b"W").ok()?)?, opacity: number(annotation.get(b"CA").ok()?)?,
        dash: if border.has(b"D") { Some(numbers(border, b"D")?) } else { None }, endings,
    };
    let shape = AppShape { id: text(annotation, b"NM")?.to_owned(), shape, created: text(annotation, b"CreationDate")?.to_owned(), modified: text(annotation, b"M")?.to_owned() };
    validate_app_shape(&shape).ok()?;
    let mut expected = shape_annotation(&shape.id, &shape.shape, Some(&shape.created), Some(&shape.modified));
    expected.set("P", page_id);
    expected.set("AP", dictionary! { "N" => appearance });
    (expected.len() == annotation.len() && expected.iter().all(|(key, value)| annotation.get(key).is_ok_and(|other| same(value, other)))).then_some((shape, appearance))
}

/// Whether the appearance stream is, to the byte, what the app builds for `shape`.
pub(crate) fn appearance_matches(document: &Document, shape: &AppShape, appearance: ObjectId) -> bool {
    shape_appearance(&shape.shape).is_ok_and(|(form, content)| stream_is(document, appearance, &form, &content))
}
