//! FROZEN: the annotation reader of 0.3.0 and 0.3.1 (`comments::read`, identical at both tags). Do not update it,
//! and do not replace it with the current reader (`comments::read_owned`), however alike they look.
//!
//! `recovery_absence` asks it one question: which saved notes did the released build list when it wrote a recovery
//! record? The current reader accepts more every release. Each kind of file it starts to accept would turn a 0.3.x
//! record that listed nothing, because that build refused the file, into a silent deletion (SM7 N1 on `f02a125`).
//!
//! The code is the tag's, word for word, except that `read` returns only the IDs. It uses nothing else of the app,
//! which `the_released_reader_is_frozen` checks.
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq)]
struct CropBox { left: f32, bottom: f32, right: f32, top: f32 }

const MAX_NOTES: usize = 1_000;
const MAX_TEXT_BYTES: usize = 8 * 1024;
const MAX_TOTAL_BYTES: usize = 1024 * 1024;
const MAX_HIGHLIGHT_QUADS: usize = 256;
const MAX_GEOMETRY_SLOTS: usize = 4_096;
const PREFIX: &str = "pdf-workstation-note-";
const HIGHLIGHT_PREFIX: &str = "pdf-workstation-highlight-";

#[derive(Clone, Copy, PartialEq)]
enum AnnotationKind { Note, Highlight }

fn highlight_contents(contents: Option<&str>) -> Result<String, String> {
    let contents = contents.unwrap_or("");
    if contents.contains('\0') || contents.len() > MAX_TEXT_BYTES { return Err("Highlight text must be NUL-free and limited to 8 KiB of UTF-8.".into()); }
    Ok(if contents.trim().is_empty() { String::new() } else { contents.to_owned() })
}
fn validate_text(contents: &str) -> Result<(), String> {
    if contents.trim().is_empty() { return Err("Enter some text for the note.".into()); }
    if contents.contains('\0') { return Err("Notes cannot contain a null character.".into()); }
    if contents.len() > MAX_TEXT_BYTES { return Err("Each note is limited to 8 KiB of UTF-8 text.".into()); }
    Ok(())
}
fn number(id: &str) -> Result<u64, String> {
    let suffix = id.strip_prefix(PREFIX).or_else(|| id.strip_prefix(HIGHLIGHT_PREFIX)).ok_or("The PDF has a foreign annotation. Commenting is unavailable.")?;
    let value = suffix.parse::<u64>().map_err(|_| "The PDF has an invalid note ID.")?;
    if value == 0 || suffix != value.to_string() { return Err("The PDF has an invalid note ID.".into()); }
    Ok(value)
}
fn quad(bounds: CropBox) -> Vec<f32> { vec![bounds.left, bounds.bottom, bounds.right, bounds.bottom, bounds.right, bounds.top, bounds.left, bounds.top] }
fn highlight_union(quads: &[CropBox]) -> Result<CropBox, String> {
    if quads.is_empty() || quads.len() > MAX_HIGHLIGHT_QUADS { return Err("A text highlight needs 1 through 256 positioned characters.".into()); }
    let mut bounds = quads[0];
    for rect in quads {
        if ![rect.left, rect.bottom, rect.right, rect.top].iter().all(|value| value.is_finite()) || !((rect.right - rect.left).is_finite() && (rect.top - rect.bottom).is_finite()) || rect.right <= rect.left || rect.top <= rect.bottom { return Err("The text highlight has invalid bounds.".into()); }
        bounds.left = bounds.left.min(rect.left); bounds.bottom = bounds.bottom.min(rect.bottom); bounds.right = bounds.right.max(rect.right); bounds.top = bounds.top.max(rect.top);
    }
    if !(bounds.right - bounds.left).is_finite() || !(bounds.top - bounds.bottom).is_finite() { return Err("The text highlight has invalid total bounds.".into()); }
    Ok(bounds)
}
fn read_quads(value: &Object, bounds: CropBox) -> Result<Vec<CropBox>, String> {
    let count = value.as_array().map_err(|error| error.to_string())?.len();
    if count == 0 || count % 8 != 0 || count > MAX_HIGHLIGHT_QUADS * 8 { return Err("The PDF has invalid highlight quadrilaterals.".into()); }
    let values = values(value)?;
    if values.is_empty() || values.len() % 8 != 0 || values.len() > MAX_HIGHLIGHT_QUADS * 8 { return Err("The PDF has invalid highlight quadrilaterals.".into()); }
    let quads = values.chunks_exact(8).map(|points| {
        let rect = CropBox { left: points[0], bottom: points[1], right: points[2], top: points[5] };
        if points != quad(rect) { return Err("The PDF has altered highlight quadrilaterals.".into()); } Ok(rect)
    }).collect::<Result<Vec<_>, String>>()?;
    if highlight_union(&quads)? != bounds { return Err("The highlight bounds do not match its quadrilaterals.".into()); }
    Ok(quads)
}
fn keys(value: &Dictionary, allowed: &[&[u8]]) -> Result<(), String> {
    if value.iter().any(|(key, _)| !allowed.contains(&key.as_slice())) { return Err("The PDF has an unknown annotation or appearance feature. Commenting is unavailable.".into()); }
    Ok(())
}
fn name(value: &Dictionary, key: &[u8], expected: &[u8]) -> Result<(), String> {
    if value.get(key).and_then(Object::as_name).ok() != Some(expected) { return Err("The PDF has an unsupported annotation schema. Commenting is unavailable.".into()); }
    Ok(())
}
fn values(value: &Object) -> Result<Vec<f32>, String> {
    value.as_array().map_err(|error| error.to_string())?.iter().map(|value| value.as_float().map_err(|error| error.to_string())).collect()
}
fn rect(value: &Object) -> Result<CropBox, String> {
    let value = values(value)?;
    if value.len() != 4 || !value.iter().all(|value| value.is_finite()) || !(value[2] - value[0]).is_finite() || !(value[3] - value[1]).is_finite() || value[2] - value[0] < 1.0 || value[3] - value[1] < 1.0 { return Err("The PDF has invalid note bounds. Commenting is unavailable.".into()); }
    Ok(CropBox { left: value[0], bottom: value[1], right: value[2], top: value[3] })
}
fn highlight_rect(value: &Object) -> Result<CropBox, String> {
    let value = values(value)?;
    if value.len() != 4 { return Err("The PDF has invalid highlight bounds.".into()); }
    let bounds = CropBox { left: value[0], bottom: value[1], right: value[2], top: value[3] }; highlight_union(&[bounds])?; Ok(bounds)
}
fn media_box(document: &Document, mut page: ObjectId) -> Result<CropBox, String> {
    let mut visited = HashSet::new();
    loop {
        if !visited.insert(page) { return Err("The PDF has a cyclic page boundary inheritance.".into()); }
        let dictionary = document.get_dictionary(page).map_err(|error| error.to_string())?;
        if let Ok(value) = dictionary.get(b"MediaBox") {
            let value = document.dereference(value).map_err(|error| error.to_string())?.1.as_array().map_err(|error| error.to_string())?;
            let values = value.iter().map(|value| document.dereference(value).map(|(_, value)| value.clone()).map_err(|error| error.to_string())).collect::<Result<Vec<_>, _>>()?;
            return rect(&Object::Array(values));
        }
        page = dictionary.get(b"Parent").and_then(Object::as_reference).map_err(|_| "The note page has no supported MediaBox.")?;
    }
}
fn appearance(bounds: CropBox, kind: AnnotationKind) -> Vec<u8> {
    let (w, h) = (bounds.right - bounds.left, bounds.top - bounds.bottom);
    if kind == AnnotationKind::Highlight { return format!("q /GS0 gs 1 1 0 rg 0 0 {w:.6} {h:.6} re f Q\n").into_bytes(); }
    format!("q 1 0.85 0 rg 0 0 {w:.6} {h:.6} re f 0.25 0.2 0 RG 0.25 w {x:.6} {a:.6} m {r:.6} {a:.6} l {x:.6} {b:.6} m {r:.6} {b:.6} l S Q\n", x=w*0.2, r=w*0.8, a=h*0.65, b=h*0.4).into_bytes()
}
fn text_appearance(bounds: CropBox, quads: &[CropBox]) -> Vec<u8> {
    let mut content = String::from("q /GS0 gs 1 1 0 rg ");
    for rect in quads { content.push_str(&format!("{x:.6} {y:.6} {w:.6} {h:.6} re ", x=rect.left-bounds.left, y=rect.bottom-bounds.bottom, w=rect.right-rect.left, h=rect.top-rect.bottom)); }
    content.push_str("f Q\n"); content.into_bytes()
}
fn appearance_dict(bounds: CropBox, kind: AnnotationKind) -> Dictionary {
    let resources = if kind == AnnotationKind::Highlight { dictionary! { "ExtGState" => dictionary! { "GS0" => dictionary! { "Type" => "ExtGState", "BM" => "Multiply", "ca" => Object::Real(0.25), "CA" => Object::Real(0.25) } } } } else { dictionary! {} };
    dictionary! { "Type" => "XObject", "Subtype" => "Form", "FormType" => 1,
        "BBox" => vec![0.into(), 0.into(), Object::Real(bounds.right - bounds.left), Object::Real(bounds.top - bounds.bottom)], "Resources" => resources }
}
fn decode_text(value: &Object) -> Result<String, String> {
    let bytes = value.as_str().map_err(|error| error.to_string())?;
    if bytes.len() > MAX_TEXT_BYTES * 2 + 2 { return Err("Each note is limited to 8 KiB of UTF-8 text.".into()); }
    if bytes.len() < 2 || bytes[..2] != [0xfe, 0xff] || bytes.len() % 2 != 0 { return Err("The PDF has unsupported note text encoding.".into()); }
    let units = bytes[2..].chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect::<Vec<_>>();
    String::from_utf16(&units).map_err(|_| "The PDF has invalid Unicode note text.".into())
}
fn effective_version(document: &Document) -> Result<(u8, u8), String> {
    let parse = |value: &str| match value {
        "1.0" => Ok((1, 0)), "1.1" => Ok((1, 1)), "1.2" => Ok((1, 2)), "1.3" => Ok((1, 3)),
        "1.4" => Ok((1, 4)), "1.5" => Ok((1, 5)), "1.6" => Ok((1, 6)), "1.7" => Ok((1, 7)), "2.0" => Ok((2, 0)),
        _ => Err("Commenting on this PDF version is not supported in this build.".to_owned()),
    };
    let header = parse(&document.version)?;
    let catalog = document.catalog().map_err(|error| error.to_string())?;
    let declared = catalog.get(b"Version").ok().map(|value| {
        let value = document.dereference(value).map_err(|error| error.to_string())?.1.as_name().map_err(|error| error.to_string())?;
        parse(std::str::from_utf8(value).map_err(|error| error.to_string())?)
    }).transpose()?;
    Ok(declared.map_or(header, |declared| declared.max(header)))
}
pub(crate) fn read(document: &Document) -> Result<Vec<Vec<String>>, String> {
    if document.is_encrypted() || document.encryption_state.is_some() { return Err("Encrypted PDFs cannot be commented on in this build.".into()); }
    let catalog = document.catalog().map_err(|error| error.to_string())?;
    effective_version(document)?;
    if catalog.has(b"Perms") || document.objects.values().any(|object| object.as_dict().is_ok_and(|dict| dict.has(b"ByteRange") || dict.get(b"Type").is_ok_and(|value| value.as_name().ok() == Some(b"Sig")))) { return Err("Signed or certified PDFs cannot be commented on in this build.".into()); }
    if [b"AcroForm".as_slice(), b"StructTreeRoot", b"PageLabels", b"Threads"].iter().any(|key| catalog.has(key)) { return Err("Commenting on forms, tagged PDFs, page labels, or article threads is not supported in this build.".into()); }
    let pages = document.get_pages(); let page_ids = pages.values().copied().collect::<HashSet<_>>(); let mut result = Vec::with_capacity(pages.len()); let mut appearance_ids = HashSet::new();
    let mut annotation_ids = HashSet::new(); let mut note_ids = HashSet::new(); let mut count = 0usize; let mut text_bytes = 0usize; let mut geometry_slots = 0usize;
    for page_id in pages.into_values() {
        let page = document.get_dictionary(page_id).map_err(|error| error.to_string())?;
        let mut notes = Vec::new();
        if let Ok(annots) = page.get(b"Annots") {
            let annots = annots.as_array().map_err(|_| "The PDF has unsupported indirect or malformed annotations.")?;
            if annots.is_empty() { return Err("The PDF has an unsupported empty annotation array. Commenting is unavailable.".into()); }
            for annotation in annots {
                let annotation_id = annotation.as_reference().map_err(|_| "The PDF has unsupported inline annotations.")?;
                if !annotation_ids.insert(annotation_id) { return Err("The PDF repeats an annotation object. Commenting is unavailable.".into()); }
                let annotation = document.get_dictionary(annotation_id).map_err(|error| error.to_string())?;
                let kind = match annotation.get(b"Subtype").and_then(Object::as_name).ok() { Some(b"Text") => AnnotationKind::Note, Some(b"Highlight") => AnnotationKind::Highlight, _ => return Err("The PDF has a foreign annotation subtype.".into()) };
                match kind {
                    AnnotationKind::Note => { keys(annotation, &[b"Type", b"Subtype", b"Rect", b"NM", b"Contents", b"Name", b"C", b"Open", b"F", b"P", b"AP"])?; name(annotation, b"Name", b"Note")?; if annotation.get(b"Open").and_then(Object::as_bool).ok() != Some(false) { return Err("The PDF has unsupported popup state.".into()); } },
                    AnnotationKind::Highlight => keys(annotation, &[b"Type", b"Subtype", b"Rect", b"QuadPoints", b"NM", b"Contents", b"C", b"F", b"P", b"AP"])?
                }
                name(annotation, b"Type", b"Annot")?;
                if annotation.get(b"P").and_then(Object::as_reference).ok() != Some(page_id) || annotation.get(b"F").and_then(Object::as_i64).ok() != Some(4) { return Err("The PDF has unsupported annotation links or flags.".into()); }
                let expected_color = if kind == AnnotationKind::Note { [1.0, 0.85, 0.0] } else { [1.0, 1.0, 0.0] };
                if values(annotation.get(b"C").map_err(|error| error.to_string())?)? != expected_color { return Err("The PDF has an altered annotation color.".into()); }
                let bounds_value = annotation.get(b"Rect").map_err(|error| error.to_string())?;
                let bounds = if kind == AnnotationKind::Note { rect(bounds_value)? } else { highlight_rect(bounds_value)? };
                let media = media_box(document, page_id)?;
                if bounds.left < media.left || bounds.bottom < media.bottom || bounds.right > media.right || bounds.top > media.top { return Err("The PDF has annotation bounds outside its MediaBox. Commenting is unavailable.".into()); }
                let mut quads = if kind == AnnotationKind::Highlight { Some(read_quads(annotation.get(b"QuadPoints").map_err(|error| error.to_string())?, bounds)?) } else { None };
                let id_bytes = annotation.get(b"NM").and_then(Object::as_str).map_err(|error| error.to_string())?;
                if id_bytes.len() > HIGHLIGHT_PREFIX.len() + 20 { return Err("The PDF has an invalid note ID.".into()); }
                let note_id = std::str::from_utf8(id_bytes).map_err(|_| "The PDF has an invalid note ID.")?.to_owned(); number(&note_id)?;
                if note_id.starts_with(PREFIX) != (kind == AnnotationKind::Note) { return Err("The PDF has an annotation ID with the wrong kind.".into()); }
                if !note_ids.insert(note_id.clone()) { return Err("The PDF contains duplicate note IDs. Commenting is unavailable.".into()); }
                let contents = match (kind, annotation.get(b"Contents")) { (AnnotationKind::Highlight, Err(_)) => String::new(), (_, Ok(contents)) => decode_text(contents)?, _ => return Err("The note has no contents.".into()) };
                if kind == AnnotationKind::Note { validate_text(&contents)?; } else if annotation.has(b"Contents") && (contents.is_empty() || highlight_contents(Some(&contents))? != contents) { return Err("The PDF has a noncanonical empty highlight body.".into()); }
                let ap = annotation.get(b"AP").and_then(Object::as_dict).map_err(|_| "The PDF has unsupported note appearances.")?; keys(ap, &[b"N"])?;
                let appearance_id = ap.get(b"N").and_then(Object::as_reference).map_err(|_| "The PDF has unsupported note appearances.")?; appearance_ids.insert(appearance_id);
                let stream = document.get_object(appearance_id).and_then(Object::as_stream).map_err(|error| error.to_string())?;
                keys(&stream.dict, &[b"Type", b"Subtype", b"FormType", b"BBox", b"Resources", b"Length"])?;
                let expected = appearance_dict(bounds, kind);
                for (key, value) in expected.iter() {
                    let matches = if key == b"BBox" { stream.dict.get(key).ok().and_then(|actual| values(actual).ok()) == values(value).ok() } else { stream.dict.get(key).ok() == Some(value) };
                    if !matches { return Err("The PDF has an altered note appearance schema.".into()); }
                }
                let legacy = quads.as_ref().is_none_or(|quads| quads.as_slice() == [bounds]) && stream.content == appearance(bounds, kind);
                if legacy { rect(bounds_value)?; quads = None; }
                else if quads.as_ref().is_none_or(|quads| stream.content != text_appearance(bounds, quads)) { return Err("The PDF has an altered annotation appearance.".into()); }
                if stream.dict.get(b"Length").is_ok_and(|value| value.as_i64().ok() != Some(stream.content.len() as i64)) { return Err("The PDF has an altered note appearance.".into()); }
                count += 1; text_bytes += contents.len();
                geometry_slots += quads.as_ref().map_or(1, Vec::len);
                if geometry_slots > MAX_GEOMETRY_SLOTS { return Err("The PDF exceeds the 4,096 annotation geometry-slot limit. Annotations are unavailable.".into()); }
                if count > MAX_NOTES || text_bytes > MAX_TOTAL_BYTES { return Err("The PDF exceeds the 1,000-note or 1 MiB total note-text limit.".into()); }
                notes.push(note_id);
            }
        }
        result.push(notes);
    }
    let owned = annotation_ids.union(&appearance_ids).copied().collect::<HashSet<_>>();
    for (id, object) in &document.objects {
        if owned.contains(id) { continue; }
        if page_ids.contains(id) {
            for (key, value) in object.as_dict().map_err(|error| error.to_string())?.iter() {
                if key != b"Annots" && references_owned(value, &owned) { return Err("An unrelated PDF object references a note. Commenting is unavailable to preserve it.".into()); }
            }
        } else if references_owned(object, &owned) { return Err("An unrelated PDF object references a note. Commenting is unavailable to preserve it.".into()); }
    }
    if references_owned(&Object::Dictionary(document.trailer.clone()), &owned) { return Err("The PDF trailer references a note. Commenting is unavailable to preserve it.".into()); }
    Ok(result)
}
fn references_owned(value: &Object, owned: &HashSet<ObjectId>) -> bool {
    let mut remaining = vec![value];
    while let Some(value) = remaining.pop() {
        match value {
            Object::Reference(id) if owned.contains(id) => return true,
            Object::Array(values) => remaining.extend(values),
            Object::Dictionary(values) => remaining.extend(values.iter().map(|(_, value)| value)),
            Object::Stream(value) => remaining.extend(value.dict.iter().map(|(_, value)| value)),
            _ => (),
        }
    }
    false
}
