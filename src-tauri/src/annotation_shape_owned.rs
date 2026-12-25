//! The app's own saved shapes, recognised for one purpose: page removal (P2-10 8c). Deleting or extracting pages is
//! refused while the file holds annotations other apps made, because those can refer to each other across pages. A
//! shape that is key for key what `prepare_shape` writes, with that appearance, and that nothing else refers to, goes
//! with its page. It does not become editable: `comments::read_owned` still counts it as view only.
use crate::annotation_drawing_owned::same;
use crate::annotation_shapes::{prepare_shape, LineEnding, Shape, ShapeKind};
use crate::comments::{collect_references, page_annots};
use crate::editor::CropBox;
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::{HashMap, HashSet};

fn number(value: &Object) -> Option<f32> {
    match value { Object::Integer(value) => Some(*value as f32), Object::Real(value) => Some(*value), _ => None }
}
fn numbers(dict: &Dictionary, key: &[u8]) -> Option<Vec<f32>> {
    match dict.get(key) { Ok(Object::Array(values)) if values.len() <= crate::annotation_shapes::MAX_SHAPE_VERTICES * 2 => values.iter().map(number).collect(), _ => None }
}
fn text<'a>(dict: &'a Dictionary, key: &[u8]) -> Option<&'a str> {
    match dict.get(key) { Ok(Object::String(bytes, _)) => std::str::from_utf8(bytes).ok(), _ => None }
}

/// The appearance stream's id when `annotation` on `page_id` and that stream are exactly what the app writes for the
/// values read back from them.
fn app_shape(document: &Document, page_id: ObjectId, annotation: &Dictionary) -> Option<ObjectId> {
    let kind = match annotation.get(b"Subtype").ok()?.as_name().ok()? {
        b"Square" => ShapeKind::Square, b"Circle" => ShapeKind::Circle, b"Line" => ShapeKind::Line, b"Polygon" => ShapeKind::Polygon, b"PolyLine" => ShapeKind::PolyLine, _ => return None,
    };
    let border = annotation.get(b"BS").ok()?.as_dict().ok()?;
    let rect = numbers(annotation, b"Rect").filter(|rect| rect.len() == 4)?;
    let points = match kind { ShapeKind::Line => numbers(annotation, b"L")?, ShapeKind::Polygon | ShapeKind::PolyLine => numbers(annotation, b"Vertices")?, _ => Vec::new() };
    if points.len() % 2 != 0 || (kind == ShapeKind::Line && points.len() != 4) { return None; }
    let endings = match annotation.get(b"LE") {
        Err(_) => [LineEnding::None; 2],
        Ok(Object::Array(names)) if names.len() == 2 => {
            let ending = |value: &Object| LineEnding::ALL.into_iter().find(|ending| value.as_name().is_ok_and(|name| name == ending.name().as_bytes()));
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
    let appearance = annotation.get(b"AP").ok()?.as_dict().ok()?.get(b"N").ok()?.as_reference().ok()?;
    let (mut expected, form, content) = prepare_shape(text(annotation, b"NM")?, &shape, Some(text(annotation, b"CreationDate")?), Some(text(annotation, b"M")?)).ok()?.into_parts();
    expected.set("P", page_id);
    expected.set("AP", lopdf::dictionary! { "N" => appearance });
    if !same(&Object::Dictionary(expected), &Object::Dictionary(annotation.clone())) { return None; }
    let Ok(Object::Stream(stream)) = document.get_object(appearance) else { return None };
    let length_ok = match stream.dict.get(b"Length") { Err(_) => true, Ok(Object::Integer(length)) => usize::try_from(*length).ok() == Some(stream.content.len()), Ok(_) => false };
    let extra = usize::from(stream.dict.has(b"Length"));
    (length_ok && stream.dict.len() == form.len() + extra && form.iter().all(|(key, value)| stream.dict.get(key).is_ok_and(|other| same(value, other))) && stream.content == content).then_some(appearance)
}

/// How many `/Annots` entries are app shapes that page removal may take with their pages: listed once, in an array of
/// one page, with an appearance of their own, and neither referred to from anywhere else. At most `MAX_NOTES` are
/// checked, so a file holding more keeps the refusal.
pub(crate) fn removable_app_shapes(document: &Document) -> Result<usize, String> {
    let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
    let mut listed: HashMap<ObjectId, usize> = HashMap::new();
    let mut array_pages: HashMap<ObjectId, usize> = HashMap::new();
    let mut inline: Vec<&Object> = Vec::new();
    // (annotation, appearance, its page's indirect /Annots array)
    let mut shapes: Vec<(ObjectId, ObjectId, Option<ObjectId>)> = Vec::new();
    for &page_id in &pages {
        let Some((array, entries)) = page_annots(document, page_id)? else { continue };
        if let Some(array) = array {
            let uses = array_pages.entry(array).or_insert(0); *uses += 1;
            if *uses > 1 { continue; }
        }
        for entry in entries {
            let Object::Reference(id) = entry else { inline.push(entry); continue };
            let times = listed.entry(*id).or_insert(0); *times += 1;
            if *times > 1 || shapes.len() >= crate::annotation_model::MAX_NOTES { continue; }
            let Ok(annotation) = document.get_dictionary(*id) else { continue };
            if let Some(appearance) = app_shape(document, page_id, annotation) { shapes.push((*id, appearance, array)); }
        }
    }
    let mut appearances: HashMap<ObjectId, usize> = HashMap::new();
    for (_, appearance, _) in &shapes { *appearances.entry(*appearance).or_insert(0) += 1; }
    let targets: HashSet<ObjectId> = shapes.iter().flat_map(|&(id, appearance, array)| [Some(id), Some(appearance), array]).flatten().collect();
    let page_set: HashSet<ObjectId> = pages.iter().copied().collect();
    let mut referred = HashSet::new();
    for (id, object) in &document.objects {
        if targets.contains(id) && !array_pages.contains_key(id) { continue; }
        if page_set.contains(id) {
            if let Ok(page) = object.as_dict() { for (key, value) in page.iter() { if key != b"Annots" { collect_references(value, &targets, &mut referred); } } }
        } else if array_pages.contains_key(id) {
            if let Ok(values) = object.as_array() { for value in values.iter().filter(|value| !matches!(value, Object::Reference(_))) { collect_references(value, &targets, &mut referred); } }
        } else { collect_references(object, &targets, &mut referred); }
    }
    for entry in inline { collect_references(entry, &targets, &mut referred); }
    collect_references(&Object::Dictionary(document.trailer.clone()), &targets, &mut referred);
    Ok(shapes.iter().filter(|(id, appearance, array)| listed[id] == 1 && appearances[appearance] == 1 && !listed.contains_key(appearance)
        && array.is_none_or(|array| array_pages[&array] == 1 && !referred.contains(&array)) && !referred.contains(id) && !referred.contains(appearance)).count())
}
