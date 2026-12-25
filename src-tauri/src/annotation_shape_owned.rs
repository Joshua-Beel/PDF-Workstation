//! The app's own saved shapes, recognised for one purpose: page removal (P2-10 8c). Deleting or extracting pages is
//! refused while the file holds annotations other apps made, because those can refer to each other across pages. A
//! shape that is key for key what `prepare_shape` writes, with that appearance, with a `/NM` no other listed
//! annotation has, and that nothing else refers to, goes with its page. It does not become editable or deletable:
//! `comments::read_owned` still counts it as view only.
//!
//! SM7 M1 to M4 (`sm7-review-annot-p2-10-8c-b2b3d84`): a move or restyle of such a shape would leave it unrecognised,
//! so the writer recognises the source before replaying any patch (M1) and writes the changed shape again in the app's
//! own form (M4). The check on the written document is the same full check (M3).
use crate::annotation_drawing_owned::same;
use crate::annotation_shape_plan::{closed_paint_missing, open_stroke_missing, ShapePatch, CLOSED_SHAPE_NEEDS_PAINT, OPEN_SHAPE_NEEDS_STROKE};
use crate::annotation_shapes::{fitted_rect, prepare_shape, replace_shape, LineEnding, Shape, ShapeKind};
use crate::comments::{collect_references, page_annots};
use crate::editor::CropBox;
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::{HashMap, HashSet};

/// One of the app's own shapes exactly as saved: what is needed to write it again.
pub(crate) struct ExactShape { pub(crate) appearance: ObjectId, pub(crate) id: String, pub(crate) created: String, pub(crate) shape: Shape }

/// The exact shapes of a document, by annotation object. `capped` means more than `MAX_NOTES` candidates were
/// listed, so some were not checked and count as another app's.
pub(crate) struct ExactShapes { pub(crate) shapes: HashMap<ObjectId, ExactShape>, pub(crate) capped: bool }

fn number(value: &Object) -> Option<f32> {
    match value { Object::Integer(value) => Some(*value as f32), Object::Real(value) => Some(*value), _ => None }
}
fn numbers(dict: &Dictionary, key: &[u8]) -> Option<Vec<f32>> {
    match dict.get(key) { Ok(Object::Array(values)) if values.len() <= crate::annotation_shapes::MAX_SHAPE_VERTICES * 2 => values.iter().map(number).collect(), _ => None }
}
fn text<'a>(dict: &'a Dictionary, key: &[u8]) -> Option<&'a str> {
    match dict.get(key) { Ok(Object::String(bytes, _)) => std::str::from_utf8(bytes).ok(), _ => None }
}

/// The shape, when `annotation` on `page_id` and its appearance stream are exactly what the app writes for the values
/// read back from them.
fn app_shape(document: &Document, page_id: ObjectId, annotation: &Dictionary) -> Option<ExactShape> {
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
    let (id, created) = (text(annotation, b"NM")?, text(annotation, b"CreationDate")?);
    let (mut expected, form, content) = prepare_shape(id, &shape, Some(created), Some(text(annotation, b"M")?)).ok()?.into_parts();
    expected.set("P", page_id);
    expected.set("AP", lopdf::dictionary! { "N" => appearance });
    if !same(&Object::Dictionary(expected), &Object::Dictionary(annotation.clone())) { return None; }
    let Ok(Object::Stream(stream)) = document.get_object(appearance) else { return None };
    let length_ok = match stream.dict.get(b"Length") { Err(_) => true, Ok(Object::Integer(length)) => usize::try_from(*length).ok() == Some(stream.content.len()), Ok(_) => false };
    let extra = usize::from(stream.dict.has(b"Length"));
    (length_ok && stream.dict.len() == form.len() + extra && form.iter().all(|(key, value)| stream.dict.get(key).is_ok_and(|other| same(value, other))) && stream.content == content).then(|| ExactShape { appearance, id: id.to_owned(), created: created.to_owned(), shape })
}

/// Whether `annotation` is worth the full comparison: a shape subtype with a UUID `/NM`.
fn candidate(annotation: &Dictionary) -> bool {
    annotation.get(b"Subtype").and_then(Object::as_name).is_ok_and(|name| [b"Square".as_slice(), b"Circle", b"Line", b"Polygon", b"PolyLine"].contains(&name))
        && text(annotation, b"NM").is_some_and(crate::annotation_model::is_uuid)
}

/// M4: writes `own`, changed by `patch`, in the app's own form at the same object: same UUID and `/CreationDate`, the
/// patch's date as `/M`, a new appearance. `replay` calls it, after its target check, only for a shape of the source
/// as loaded (M1, M2). An exact shape holds nothing of another program's, so nothing is lost (the exception to S7 and
/// C5). A restyle fits `/Rect` to the new line or arrowhead, as an edit in the session that drew it does. The old
/// appearance is left for `prune_unreachable`.
pub(crate) fn rewrite(document: &mut Document, page_id: ObjectId, own: &ExactShape, patch: &ShapePatch) -> Result<(), String> {
    let mut shape = own.shape.clone();
    if patch.moves() {
        shape.rect = CropBox { left: shape.rect.left + patch.dx, bottom: shape.rect.bottom + patch.dy, right: shape.rect.right + patch.dx, top: shape.rect.top + patch.dy };
        for point in &mut shape.points { *point = (point.0 + patch.dx, point.1 + patch.dy); }
    }
    if let Some(stroke) = &patch.style.stroke { shape.stroke = stroke.clone(); }
    if let Some(interior) = &patch.style.interior { shape.interior = interior.clone(); }
    if let Some(width) = patch.style.width { shape.width = width; }
    if let Some(endings) = patch.style.endings { shape.endings = endings; }
    if patch.restyles() {
        if open_stroke_missing(&shape) { return Err(OPEN_SHAPE_NEEDS_STROKE.into()); }
        if closed_paint_missing(&shape) { return Err(CLOSED_SHAPE_NEEDS_PAINT.into()); }
        shape.rect = fitted_rect(&shape)?;
    }
    let prepared = prepare_shape(&own.id, &shape, Some(&own.created), Some(&patch.modified))?;
    replace_shape(document, page_id, patch.object, prepared);
    Ok(())
}

/// The `/Annots` entries that are app shapes page removal may take with their pages: listed once, in an array of one
/// page, with an appearance and a `/NM` of their own (R3), and neither referred to from anywhere else. At most
/// `MAX_NOTES` candidates are compared.
pub(crate) fn exact_app_shapes(document: &Document) -> Result<ExactShapes, String> {
    let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
    let mut listed: HashMap<ObjectId, usize> = HashMap::new();
    let mut array_pages: HashMap<ObjectId, usize> = HashMap::new();
    let mut inline: Vec<&Object> = Vec::new();
    // (annotation, its shape, its page's indirect /Annots array)
    let mut shapes: Vec<(ObjectId, ExactShape, Option<ObjectId>)> = Vec::new();
    let mut names: HashMap<&[u8], usize> = HashMap::new();
    let (mut tried, mut capped) = (0, false);
    for &page_id in &pages {
        let Some((array, entries)) = page_annots(document, page_id)? else { continue };
        if let Some(array) = array {
            let uses = array_pages.entry(array).or_insert(0); *uses += 1;
            if *uses > 1 { continue; }
        }
        for entry in entries {
            let Object::Reference(id) = entry else {
                inline.push(entry);
                if let Ok(Object::String(name, _)) = entry.as_dict().and_then(|dict| dict.get(b"NM")) { *names.entry(name).or_insert(0) += 1; }
                continue;
            };
            let times = listed.entry(*id).or_insert(0); *times += 1;
            if *times > 1 { continue; }
            let Ok(annotation) = document.get_dictionary(*id) else { continue };
            if let Ok(Object::String(name, _)) = annotation.get(b"NM") { *names.entry(name).or_insert(0) += 1; }
            if !candidate(annotation) { continue; }
            if tried == crate::annotation_model::MAX_NOTES { capped = true; continue; }
            tried += 1;
            if let Some(shape) = app_shape(document, page_id, annotation) { shapes.push((*id, shape, array)); }
        }
    }
    let mut appearances: HashMap<ObjectId, usize> = HashMap::new();
    for (_, shape, _) in &shapes { *appearances.entry(shape.appearance).or_insert(0) += 1; }
    let targets: HashSet<ObjectId> = shapes.iter().flat_map(|(id, shape, array)| [Some(*id), Some(shape.appearance), *array]).flatten().collect();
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
    shapes.retain(|(id, shape, array)| listed[id] == 1 && appearances[&shape.appearance] == 1 && !listed.contains_key(&shape.appearance) && names[shape.id.as_bytes()] == 1
        && array.is_none_or(|array| array_pages[&array] == 1 && !referred.contains(&array)) && !referred.contains(id) && !referred.contains(&shape.appearance));
    Ok(ExactShapes { shapes: shapes.into_iter().map(|(id, shape, _)| (id, shape)).collect(), capped })
}
