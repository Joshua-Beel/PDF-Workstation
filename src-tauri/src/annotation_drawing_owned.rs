//! Recognising the app's own saved drawings (SM3 P2-7b commit 6, "7b-2"; SM7 ruling D6, O1-O3 in
//! `sm7-ruling-annot-p2-7b-wiring.md`). An Ink annotation is the app's only if it is, key for key and byte for byte,
//! what `prepare_ink` and `add_ink` write for the typed values read back from it. Anything else is foreign and
//! the writer never deletes or regenerates it. The document-level checks (O4 uniqueness and references, O5 cost,
//! O6 refusals) are in `comments::read_owned`.
use crate::annotation_model::{ink_bounds, is_uuid, valid_pdf_date, validate_app_drawing, AppDrawing, Ink};
use crate::annotation_write::{ink_appearance, InkBlend};
use lopdf::{Dictionary, Document, Object, ObjectId};

/// The exact key set `prepare_ink` writes with both dates (O1).
const KEYS: [&[u8]; 14] = [b"Type", b"Subtype", b"Rect", b"InkList", b"BS", b"C", b"CA", b"NM", b"F", b"P", b"AP", b"Subj", b"CreationDate", b"M"];

/// A direct number, integer or real. PDF does not tell 98 from 98.0, so either form is the same value; the
/// comparisons below are on the f32 bits.
pub(crate) fn number(value: &Object) -> Option<f32> {
    match value { Object::Integer(value) => { let float = *value as f32; (float as i64 == *value).then_some(float) } Object::Real(value) => Some(*value), _ => None }
}
fn numbers(value: &Object, count: Option<usize>) -> Option<Vec<f32>> {
    let Object::Array(values) = value else { return None };
    if count.is_some_and(|count| values.len() != count) { return None; }
    values.iter().map(number).collect()
}
pub(crate) fn exact_keys(dict: &Dictionary, keys: &[&[u8]]) -> bool { dict.len() == keys.len() && keys.iter().all(|key| dict.has(key)) }
pub(crate) fn is_name(dict: &Dictionary, key: &[u8], expected: &[u8]) -> bool { matches!(dict.get(key), Ok(Object::Name(name)) if name.as_slice() == expected) }
pub(crate) fn text<'a>(dict: &'a Dictionary, key: &[u8]) -> Option<&'a str> {
    match dict.get(key) { Ok(Object::String(bytes, _)) => std::str::from_utf8(bytes).ok(), _ => None }
}
/// The points of a direct `/InkList`: direct arrays of direct numbers only, as `ink_list` writes them.
fn strokes(value: &Object) -> Option<Vec<Vec<(f32, f32)>>> {
    let Object::Array(list) = value else { return None };
    if list.is_empty() || list.len() > crate::annotation_model::MAX_INK_STROKES { return None; }
    let mut total = 0usize;
    list.iter().map(|stroke| {
        let Object::Array(values) = stroke else { return None };
        if values.is_empty() || values.len() % 2 != 0 { return None; }
        total += values.len() / 2;
        if total > crate::annotation_model::MAX_INK_POINTS { return None; }
        values.chunks_exact(2).map(|pair| Some((number(&pair[0])?, number(&pair[1])?))).collect()
    }).collect()
}
/// Structural equality where numbers compare by f32 bits whichever form they take.
pub(crate) fn same(left: &Object, right: &Object) -> bool {
    if let (Some(left), Some(right)) = (number(left), number(right)) { return left.to_bits() == right.to_bits(); }
    match (left, right) {
        (Object::Name(left), Object::Name(right)) => left == right,
        (Object::Reference(left), Object::Reference(right)) => left == right,
        (Object::String(left, _), Object::String(right, _)) => left == right,
        (Object::Array(left), Object::Array(right)) => left.len() == right.len() && left.iter().zip(right).all(|(left, right)| same(left, right)),
        (Object::Dictionary(left), Object::Dictionary(right)) => left.len() == right.len() && left.iter().all(|(key, value)| right.get(key).is_ok_and(|other| same(value, other))),
        _ => false,
    }
}

/// Whether the stream `appearance` is exactly `form` and `content`: `/Length`, which saving adds, is its only extra key,
/// and it must be direct and correct. No `/Filter`: the generators write none.
pub(crate) fn stream_is(document: &Document, appearance: ObjectId, form: &Dictionary, content: &[u8]) -> bool {
    let Ok(Object::Stream(stream)) = document.get_object(appearance) else { return false };
    let length_ok = match stream.dict.get(b"Length") { Err(_) => true, Ok(Object::Integer(length)) => usize::try_from(*length).ok() == Some(stream.content.len()), Ok(_) => false };
    let extra = usize::from(stream.dict.has(b"Length"));
    length_ok && stream.dict.len() == form.len() + extra && form.iter().all(|(key, value)| stream.dict.get(key).is_ok_and(|other| same(value, other))) && stream.content == content
}

const FOREIGN: &str = "The drawing is not in the app's own format.";

/// O1 and O2: the typed drawing and its appearance stream's id when `annotation` on `page_id` has exactly the
/// app's keys, each of the type and form the app writes, and a `/Rect` equal to `ink_bounds` to the bit. It
/// reads the points but does not build the appearance (that is `appearance_matches`, run only after O5's
/// cost check). The point count is the caller's to charge.
pub(crate) fn app_ink(page_id: ObjectId, annotation: &Dictionary) -> Result<(AppDrawing, ObjectId), String> {
    if !exact_keys(annotation, &KEYS) || !is_name(annotation, b"Type", b"Annot") || !is_name(annotation, b"Subtype", b"Ink") { return Err(FOREIGN.into()); }
    let border = match annotation.get(b"BS") { Ok(Object::Dictionary(border)) => border, _ => return Err(FOREIGN.into()) };
    if !exact_keys(border, &[b"Type", b"W", b"S"]) || !is_name(border, b"Type", b"Border") || !is_name(border, b"S", b"S") { return Err(FOREIGN.into()); }
    let width = border.get(b"W").ok().and_then(number).ok_or(FOREIGN)?;
    let color = annotation.get(b"C").ok().and_then(|value| numbers(value, Some(3))).ok_or(FOREIGN)?;
    let opacity = annotation.get(b"CA").ok().and_then(number).ok_or(FOREIGN)?;
    let id = text(annotation, b"NM").filter(|id| is_uuid(id)).ok_or(FOREIGN)?;
    if !matches!(annotation.get(b"F"), Ok(Object::Integer(4))) || !matches!(annotation.get(b"P"), Ok(Object::Reference(page)) if *page == page_id) { return Err(FOREIGN.into()); }
    let appearance = match annotation.get(b"AP") { Ok(Object::Dictionary(ap)) if exact_keys(ap, &[b"N"]) => match ap.get(b"N") { Ok(Object::Reference(id)) => *id, _ => return Err(FOREIGN.into()) }, _ => return Err(FOREIGN.into()) };
    if text(annotation, b"Subj") != Some("Pencil") { return Err(FOREIGN.into()); }
    let created = text(annotation, b"CreationDate").filter(|date| valid_pdf_date(date)).ok_or(FOREIGN)?;
    let modified = text(annotation, b"M").filter(|date| valid_pdf_date(date)).ok_or(FOREIGN)?;
    let strokes = annotation.get(b"InkList").ok().and_then(strokes).ok_or(FOREIGN)?;
    let drawing = AppDrawing { id: id.to_owned(), ink: Ink { strokes, width, color: [color[0], color[1], color[2]], opacity }, created: created.to_owned(), modified: modified.to_owned() };
    validate_app_drawing(&drawing).map_err(|_| FOREIGN)?;
    let rect = annotation.get(b"Rect").ok().and_then(|value| numbers(value, Some(4))).ok_or(FOREIGN)?;
    let bounds = ink_bounds(&drawing.ink.strokes, drawing.ink.width);
    if rect.iter().map(|value| value.to_bits()).ne([bounds.left, bounds.bottom, bounds.right, bounds.top].iter().map(|value| value.to_bits())) { return Err(FOREIGN.into()); }
    Ok((drawing, appearance))
}

/// O3: the appearance stream's dictionary (with `/Length`, which saving adds, as its only extra key) and its
/// content bytes equal what `ink_appearance` builds from the typed values. No `/Filter`: the generator writes none.
/// A `/Length` that is not a direct integer (an indirect one, say) makes the drawing foreign: that fails safe
/// (code review P3-2 on `4064010`). `ink_appearance` and the annotation's key order are an ownership contract
/// (SM7 standing rule): changing either turns older saved drawings foreign.
pub(crate) fn appearance_matches(document: &Document, drawing: &AppDrawing, appearance: ObjectId) -> Result<(), String> {
    let ink = &drawing.ink;
    let (form, content) = ink_appearance(&ink.strokes, ink.width, &ink.color, ink.opacity, InkBlend::Normal, ink_bounds(&ink.strokes, ink.width)).map_err(|_| FOREIGN)?;
    if !stream_is(document, appearance, &form, &content) { return Err(FOREIGN.into()); }
    Ok(())
}
