//! Typed patches to other apps' text boxes (FreeText; SM3 P2-8 commit 2), wired to editing by SM7's ruling
//! `sm7-ruling-freetext-wiring` (W1 to W20): `patch_foreign_freetext` is the one function that replaces another app's
//! text box (W1, W6), and `annotation_freetext_plan` calls it at write time.
//!
//! The rules are SM7's ruling `sm7-ruling-annot-p2-8-freetext` (2026-12-05) and its addendum:
//! - `read_foreign_freetext` is the strict read. A move needs only a FreeText with a finite `/Rect` within 1e7 and,
//!   if present, a `/CL` of exactly 4 or 6 finite numbers within 1e7. A style or text edit needs the typed model
//!   (`ForeignFreeText::edit`); any reason it cannot be built makes the box move-only:
//!   - T1: `/DA` passes the strict parser with a standard-14 name or alias, a size of 4 to 144 (never a default size;
//!     SM7 P3-2 on `e01c686`) and a gray or RGB colour. If `/AcroForm /DR /Font` defines that name, it must be a Type1
//!     font whose `/BaseFont` is the matching standard name, with no embedded font file and an `/Encoding` that is
//!     absent or the direct name `/WinAnsiEncoding` (SM7 addendum 3).
//!   - T2: an `AAPL:*` key. T4: `/IT` other than absent or the direct name `FreeText` (exact bytes), or any `/CL`.
//!     T5: any `/BE`. Also any `/BM`.
//!   - T6 (commit 3b, SM7's 3b ruling): an `/RC` that is a stream, does not decode, falls outside the tokenizer's
//!     subset or limits (`annotation_rich_text`), or is not one uniform run whose font, size and colour equal the
//!     typed `/DA`, whose alignment equals `/Q` and whose text equals `/Contents`. Any other `/RC` follows J2.
//!   - T3: `/Rotate` other than absent or a direct 0, 90, 180 or 270.
//!   - Limits: `/RD` (4 numbers at least 0, the half rule), `/C` with 0, 1 or 3 components in 0 to 1, `/CA` in 0
//!     to 1 and a `/ca` equal to it, `/Q` a direct 0, 1 or 2, and `/Contents` a text string of at most 8 KiB whose
//!     characters all have WinAnsi codes.
//!   - Border: FreeText has no standard key for the border colour (`/C` is the fill), so only a box whose border is
//!     drawn at width 0 (`/BS /W 0`, or `/Border [0 0 0]`) is redrawn; any visible or non-solid border is move-only.
//! - C3, C4: every check, the date included, runs before the new appearance is added; a refusal leaves the
//!   dictionary untouched and adds no object. `/AP` becomes exactly `<< /N new >>`; the old appearance is never read
//!   or modified, and `/AS` goes with it.
//! - C5 allow-lists: a move writes `/Rect`, `/CL` and `/M`; a style edit writes `/C`, `/DA` (only when the text colour
//!   changes, rebuilt from typed values with the same font token and size), `/AP`, `/M` and removes `/AS`; a text edit
//!   writes `/Contents` (PDFDocEncoding; UTF-16BE output is held on Q4), `/AP`, `/M` and removes `/AS`. Every other key,
//!   `/DS`, `/RC`, `/IT`, `/LE`, `/Rotate`, `/Q`, `/BS`, `/Border`, `/CA`, `AAPL:*` and unknown keys included, is
//!   checked unchanged after each patch.
//! - On a box whose `/RC` passed the gate (SM7's 3b ruling): a style edit changes the fill only, and a text colour
//!   change refuses, so `/RC` and `/DS` stay byte-identical; a text edit also writes `/RC`, rebuilt entirely from
//!   typed values by `write_rich_text`, and keeps `/DS` byte-identical. A text edit never adds `/RC` to a box without
//!   one. How Acrobat reads the written `/RC` is unverified.
//!
//! C6 to C8: the document-level refusals go on the patch path before these functions; a style or text edit drops saved
//! appearance bytes, so the next save is a full rewrite with prune, failing closed.
//!
//! W8: `/F` ReadOnly or Locked refuses every change, LockedContents a redraw, and an unreadable `/F` everything.
//! W13: every array's length is checked before its numbers are read, and nothing is copied from the document to look a
//! font up, so a value many boxes share costs each box only what the box may legally hold.
use crate::annotation_font_metrics::{standard_metrics, FontMetrics};
use crate::annotation_freetext::{default_appearance_string, freetext_appearance_with, parse_default_appearance, validate_freetext, Align, DaFont, DefaultAppearance, FreeText, Rotation, StandardFont, MAX_DA_BYTES, MAX_FREETEXT_COORDINATE, MAX_FREETEXT_SIZE, MIN_FREETEXT_SIZE};
use crate::annotation_model::{valid_pdf_date, MAX_TEXT_BYTES};
use crate::annotation_rich_text::{parse_rich_text, rc_text_string, rc_uniform_matches, write_rich_text, MAX_RC_BYTES};
use crate::annotation_shape_patch::{flag_lock, FlagLock};
use crate::editor::CropBox;
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};

/// Why the text colour of a box with a gated `/RC` stays: its rich text names a colour of its own.
pub(crate) const RICH_TEXT_COLOUR: &str = "This text box has rich text (/RC), so only its fill colour can change; its text colour stays as it is.";

const MOVE_KEYS: &[&[u8]] = &[b"Rect", b"CL", b"M"];
const STYLE_KEYS: &[&[u8]] = &[b"C", b"DA", b"AP", b"AS", b"M"];
const TEXT_KEYS: &[&[u8]] = &[b"Contents", b"AP", b"AS", b"M"];
const RICH_TEXT_KEYS: &[&[u8]] = &[b"Contents", b"RC", b"AP", b"AS", b"M"];

/// Another app's text box after the strict read. `rect` and `callout` (`/CL`) are what a move shifts; `edit` is the
/// typed model a style or text edit redraws from, or the reason the box is move-only; `rich_text` says the box has an
/// `/RC` that passed the T6 gate.
#[derive(Debug)]
pub(crate) struct ForeignFreeText { pub rect: CropBox, pub callout: Option<Vec<f32>>, pub edit: Result<FreeText, String>, pub rich_text: bool }

fn number(document: &Document, value: &Object) -> Result<f32, String> {
    document.dereference(value).ok().and_then(|(_, value)| value.as_float().ok()).filter(|value| value.is_finite()).ok_or_else(|| "The text box has a non-number where a number belongs.".to_owned())
}

/// The numbers of an array whose length is one of `lengths`; any other length refuses with `refused` before a single
/// entry is read (W13).
fn numbers(document: &Document, value: &Object, lengths: &[usize], refused: &str) -> Result<Vec<f32>, String> {
    let (_, value) = document.dereference(value).map_err(|_| "The text box has an unreadable array.".to_owned())?;
    let entries = value.as_array().map_err(|_| "The text box has a non-array where an array belongs.".to_owned())?;
    if !lengths.contains(&entries.len()) { return Err(refused.to_owned()); }
    entries.iter().map(|value| number(document, value)).collect()
}

fn coordinate(value: f32) -> bool { value.is_finite() && value.abs() <= MAX_FREETEXT_COORDINATE }

fn dictionary_at<'a>(document: &'a Document, value: &'a Object) -> Option<&'a Dictionary> { document.dereference(value).ok().and_then(|(_, value)| value.as_dict().ok()) }

/// The strict read: what a move needs, and the typed model for a style or text edit, or why there is none.
pub(crate) fn read_foreign_freetext(document: &Document, annotation: &Dictionary) -> Result<ForeignFreeText, String> {
    if !matches!(annotation.get(b"Subtype"), Ok(Object::Name(name)) if name == b"FreeText") { return Err("Only text boxes can be patched here.".into()); }
    const RECT: &str = "The text box has an invalid /Rect.";
    let rect = numbers(document, annotation.get(b"Rect").map_err(|_| "The text box has no /Rect.".to_owned())?, &[4], RECT)?;
    if !rect.iter().all(|value| coordinate(*value)) { return Err(RECT.into()); }
    let rect = CropBox { left: rect[0].min(rect[2]), bottom: rect[1].min(rect[3]), right: rect[0].max(rect[2]), top: rect[1].max(rect[3]) };
    if rect.right <= rect.left || rect.top <= rect.bottom { return Err("The text box has an empty /Rect.".into()); }
    let callout = match annotation.get(b"CL") {
        Err(_) => None,
        Ok(value) => {
            const CALLOUT: &str = "The text box's callout line (/CL) is malformed, so the app does not move it.";
            match numbers(document, value, &[4, 6], CALLOUT) { Ok(values) if values.iter().all(|value| coordinate(*value)) => Some(values), _ => return Err(CALLOUT.into()) }
        }
    };
    let (edit, rich_text) = match editable(document, annotation, rect) { Ok((freetext, rich_text)) => (Ok(freetext), rich_text), Err(reason) => (Err(reason), false) };
    Ok(ForeignFreeText { rect, callout, edit, rich_text })
}

/// T6: whether the box has an `/RC`, and if so, that it is one uniform run matching the typed `/DA`, `/Q` and
/// `/Contents`. Anything else refuses, which makes the box move-only.
fn rich_text_gate(document: &Document, annotation: &Dictionary, da: &DefaultAppearance, align: Align, contents: &str) -> Result<bool, String> {
    const MIXED: &str = "This text box has rich text (/RC) that the app can't redraw without changing how it looks.";
    let Ok(value) = annotation.get(b"RC") else { return Ok(false) };
    let (_, value) = document.dereference(value).map_err(|_| MIXED.to_owned())?;
    let Object::String(bytes, _) = value else { return Err(MIXED.into()) };
    let rich = rc_text_string(bytes).and_then(|text| parse_rich_text(&text)).map_err(|_| MIXED.to_owned())?;
    if !rc_uniform_matches(&rich, da, align, contents) { return Err(MIXED.into()); }
    Ok(true)
}

/// The bytes the strict read of `annotation` may decode (W13): its `/Contents`, `/RC` and `/DA` strings, each found in
/// constant time and counted for every box that shares it. A string past its own cap is refused before it is decoded,
/// so it counts as the cap.
pub(crate) fn freetext_read_cost(document: &Document, annotation: &Dictionary) -> usize {
    [(b"Contents".as_slice(), MAX_CONTENTS_BYTES), (b"RC", MAX_RC_BYTES), (b"DA", MAX_DA_BYTES)].into_iter()
        .map(|(key, cap)| annotation.get(key).ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_str().ok()).map_or(0, |bytes| bytes.len().min(cap)))
        .sum()
}

/// The fixed refusal of a move (`redraws` false) or a style or text edit (`redraws` true) of a text box its `/F`
/// protects (W8).
pub(crate) fn freetext_lock_refusal(document: &Document, annotation: &Dictionary, redraws: bool) -> Option<&'static str> {
    flag_lock(document, annotation, redraws).map(|lock| match lock {
        FlagLock::Unreadable => "This text box has unreadable flags (/F), so the app does not change it.",
        FlagLock::ReadOnly => "This text box is marked read-only, so the app does not change it.",
        FlagLock::Locked => "This text box is locked, so the app does not move or change it.",
        FlagLock::Contents => "This text box has locked contents, so its text and colours stay as they are.",
    })
}

/// The typed model for a style or text edit and whether it has a gated `/RC`, or the reason the box is move-only
/// (see the module notes).
fn editable(document: &Document, annotation: &Dictionary, rect: CropBox) -> Result<(FreeText, bool), String> {
    if annotation.iter().any(|(key, _)| key.starts_with(b"AAPL:")) { return Err("This text box was made in Apple Preview; edit it there.".into()); }
    match annotation.get(b"IT") { Err(_) => (), Ok(Object::Name(name)) if name == b"FreeText" => (), Ok(_) => return Err("This text box is a callout, typewriter or other kind (/IT) that the app cannot redraw yet.".into()) }
    if annotation.has(b"CL") { return Err("This text box has a callout line, which the app cannot redraw yet.".into()); }
    if annotation.has(b"BE") { return Err("This text box has a border effect (/BE), which the app cannot redraw.".into()); }
    if annotation.has(b"BM") { return Err("This text box has a blend mode (/BM), which the app cannot redraw.".into()); }
    let rotation = match annotation.get(b"Rotate") {
        Err(_) => Rotation::R0,
        Ok(Object::Integer(value)) => Rotation::from_degrees(*value).ok_or("This text box is rotated by an angle the app cannot redraw.")?,
        Ok(_) => return Err("This text box's rotation (/Rotate) is not a plain whole number, so the app cannot redraw it.".into()),
    };
    let da = annotation.get(b"DA").map_err(|_| "This text box has no default appearance (/DA), so the app cannot redraw it.".to_owned())?;
    let da = document.dereference(da).ok().and_then(|(_, value)| value.as_str().ok().map(<[u8]>::to_vec)).ok_or("This text box's default appearance (/DA) is not a string.")?;
    let da = parse_default_appearance(&da)?;
    if !(MIN_FREETEXT_SIZE..=MAX_FREETEXT_SIZE).contains(&da.size) { return Err("This text box's text size is automatic or out of range, so the app cannot redraw it.".into()); }
    resource_font_matches(document, da.font)?;
    let align = match annotation.get(b"Q") { Err(_) => Align::Left, Ok(Object::Integer(value)) => Align::from_q(*value).ok_or("This text box has an unknown alignment (/Q).")?, Ok(_) => return Err("This text box's alignment (/Q) is not a plain number.".into()) };
    let inset = match annotation.get(b"RD") {
        Err(_) => [0.0; 4],
        Ok(value) => {
            const INSET: &str = "The text box's /RD does not have exactly 4 numbers.";
            let [left, bottom, right, top] = <[f32; 4]>::try_from(numbers(document, value, &[4], INSET)?).map_err(|_| INSET.to_owned())?;
            if [left, bottom, right, top].iter().any(|value| *value < 0.0) || left + right > (rect.right - rect.left) / 2.0 || bottom + top > (rect.top - rect.bottom) / 2.0 { return Err("The text box's /RD is negative or takes more than half of it.".into()); }
            [left, bottom, right, top]
        }
    };
    const FILL: &str = "This text box's fill colour (/C) is not gray or RGB in range, so the app cannot redraw it.";
    let fill = match annotation.get(b"C") { Err(_) => Vec::new(), Ok(value) => numbers(document, value, &[0, 1, 3], FILL)? };
    if fill.iter().any(|value| !(0.0..=1.0).contains(value)) { return Err(FILL.into()); }
    let opacity = match annotation.get(b"CA") { Ok(value) => number(document, value)?, Err(_) => 1.0 };
    if !(0.0..=1.0).contains(&opacity) { return Err("The text box has an out-of-range /CA.".into()); }
    if let Ok(value) = annotation.get(b"ca") { if number(document, value)? != opacity { return Err("This text box has different stroke and fill opacity, which the app cannot redraw.".into()); } }
    if border_width(document, annotation)? != 0.0 { return Err("This text box has a visible border, whose colour has no standard key, so the app cannot redraw it.".into()); }
    let text = contents_text(document, annotation)?;
    let rich_text = rich_text_gate(document, annotation, &da, align, &text)?;
    let freetext = FreeText { rect, inset, text, font: da.font, size: da.size, text_colour: da.colour, fill, border_colour: Vec::new(), border_width: 0.0, opacity, align, rotation };
    validate_freetext(&freetext)?;
    Ok((freetext, rich_text))
}

/// T1's `/DR` cross-check: if `/AcroForm /DR /Font` has an entry under the `/DA` font token, it must be a Type1
/// font whose `/BaseFont` is the matching standard name, with no `FontFile`, `FontFile2` or `FontFile3`, and an
/// `/Encoding` that is absent or the direct name `/WinAnsiEncoding` (SM7 addendum 3: a `/Differences` dictionary,
/// any other dictionary, an indirect value or another base encoding would change the glyphs the WinAnsi bytes draw).
/// A form resource that cannot be read refuses.
fn resource_font_matches(document: &Document, font: DaFont) -> Result<(), String> {
    const REDEFINED: &str = "This text box's font is redefined in the form's resources (/DR), so the app cannot be sure how it looks.";
    let catalog = document.catalog().map_err(|_| "The PDF catalog is unreadable.".to_owned())?;
    let Ok(form) = catalog.get(b"AcroForm") else { return Ok(()) };
    let form = dictionary_at(document, form).ok_or(REDEFINED)?;
    let Ok(resources) = form.get(b"DR") else { return Ok(()) };
    let resources = dictionary_at(document, resources).ok_or(REDEFINED)?;
    let Ok(fonts) = resources.get(b"Font") else { return Ok(()) };
    let fonts = dictionary_at(document, fonts).ok_or(REDEFINED)?;
    let Ok(entry) = fonts.get(font.token().as_bytes()) else { return Ok(()) };
    let entry = dictionary_at(document, entry).ok_or(REDEFINED)?;
    if !matches!(entry.get(b"Subtype"), Ok(Object::Name(name)) if name == b"Type1") { return Err(REDEFINED.into()); }
    if !matches!(entry.get(b"BaseFont"), Ok(Object::Name(name)) if name.as_slice() == font.font.name().as_bytes()) { return Err(REDEFINED.into()); }
    match entry.get(b"Encoding") { Err(_) => (), Ok(Object::Name(name)) if name == b"WinAnsiEncoding" => (), Ok(_) => return Err(REDEFINED.into()) }
    if let Ok(descriptor) = entry.get(b"FontDescriptor") {
        let descriptor = dictionary_at(document, descriptor).ok_or(REDEFINED)?;
        if [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"].iter().any(|key| descriptor.has(key)) { return Err(REDEFINED.into()); }
    }
    Ok(())
}

/// The drawn border width: `/BS /W` (default 1) when `/BS` is present, which must be solid; otherwise the legacy
/// `/Border [h v w]` width, which must have no corner radii or dash; otherwise the default 1.
fn border_width(document: &Document, annotation: &Dictionary) -> Result<f32, String> {
    if let Ok(value) = annotation.get(b"BS") {
        let style = dictionary_at(document, value).ok_or("The text box has an unreadable border style.")?;
        match style.get(b"S") { Err(_) => (), Ok(Object::Name(name)) if name == b"S" => (), Ok(_) => return Err("This text box has a dashed or other non-solid border, which the app cannot redraw.".into()) }
        return match style.get(b"W") { Err(_) => Ok(1.0), Ok(value) => number(document, value) };
    }
    match annotation.get(b"Border") { Ok(value) => legacy_border_width(document, value), Err(_) => Ok(1.0) }
}

/// The width of a legacy `/Border`: 3 numbers, or 4 entries whose last is an empty dash array. Non-zero corner
/// radii or a dash refuse.
fn legacy_border_width(document: &Document, value: &Object) -> Result<f32, String> {
    let (_, value) = document.dereference(value).map_err(|_| "The text box has an unreadable /Border.".to_owned())?;
    let entries = value.as_array().map_err(|_| "The text box has a malformed /Border.".to_owned())?;
    if !(3..=4).contains(&entries.len()) { return Err("The text box has a malformed /Border.".into()); }
    let (horizontal, vertical, width) = (number(document, &entries[0])?, number(document, &entries[1])?, number(document, &entries[2])?);
    if let Some(dash) = entries.get(3) {
        let empty = document.dereference(dash).ok().and_then(|(_, dash)| dash.as_array().ok().map(Vec::is_empty));
        if empty != Some(true) { return Err("This text box has a dashed legacy border, which the app cannot redraw.".into()); }
    }
    if horizontal != 0.0 || vertical != 0.0 { return Err("This text box has rounded border corners, which the app cannot redraw.".into()); }
    Ok(width)
}

/// The longest raw `/Contents` that can hold 8 KiB of text: UTF-16 with its byte order mark.
const MAX_CONTENTS_BYTES: usize = MAX_TEXT_BYTES * 2 + 3;

/// `/Contents` as text, decoded strictly: UTF-16BE or UTF-8 with a byte order mark, else PDFDocEncoding with every
/// byte defined. At most 8 KiB of text; a carriage return, alone or before a line feed, becomes a line break.
/// Absent is empty.
fn contents_text(document: &Document, annotation: &Dictionary) -> Result<String, String> {
    const UNREADABLE: &str = "This text box's text (/Contents) is not readable text, so the app cannot redraw it.";
    let Ok(value) = annotation.get(b"Contents") else { return Ok(String::new()) };
    let (_, value) = document.dereference(value).map_err(|_| UNREADABLE.to_owned())?;
    let bytes = value.as_str().map_err(|_| UNREADABLE.to_owned())?;
    if bytes.len() > MAX_CONTENTS_BYTES { return Err("This text box holds more than 8 KiB of text, which the app does not redraw.".into()); }
    let text = if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        if rest.len() % 2 != 0 { return Err(UNREADABLE.into()); }
        String::from_utf16(&rest.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes(*pair)).collect::<Vec<_>>()).map_err(|_| UNREADABLE.to_owned())?
    } else if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        String::from_utf8(rest.to_vec()).map_err(|_| UNREADABLE.to_owned())?
    } else {
        bytes.iter().map(|byte| crate::annotations::pdfdoc(*byte)).collect::<Option<String>>().ok_or(UNREADABLE)?
    };
    if text.len() > MAX_TEXT_BYTES { return Err("This text box holds more than 8 KiB of text, which the app does not redraw.".into()); }
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Text as PDFDocEncoding bytes for `/Contents`. Every WinAnsi character has a PDFDocEncoding code except the
/// no-break space and the soft hyphen, which refuse (UTF-16BE output is held on Q4).
pub(crate) fn pdfdoc_bytes(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.chars().map(|character| (0u8..=255).find(|byte| crate::annotations::pdfdoc(*byte) == Some(character))).collect::<Option<Vec<u8>>>()
        .ok_or_else(|| "This text has a character, such as a no-break space, that the app can't save in a text box yet.".to_owned())?;
    // A PDFDocEncoding string that starts with a UTF-16 or UTF-8 byte order mark would be read back as that encoding.
    if [[0xfe, 0xff].as_slice(), &[0xff, 0xfe], &[0xef, 0xbb, 0xbf]].iter().any(|mark| bytes.starts_with(mark)) { return Err("This text starts with characters that the app can't save in a text box yet.".into()); }
    Ok(bytes)
}

fn date(now: &str) -> Result<Object, String> {
    if !valid_pdf_date(now) { return Err("The annotation has an invalid date.".into()); }
    Ok(Object::String(now.as_bytes().to_vec(), StringFormat::Literal))
}

/// After a patch, every key outside `allowed` must be exactly as before, and none may have appeared or gone.
fn only_allowed_changed(before: &Dictionary, after: &Dictionary, allowed: &[&[u8]]) -> Result<(), String> {
    let outside = |dictionary: &Dictionary| dictionary.iter().filter(|(key, _)| !allowed.contains(&key.as_slice())).map(|(key, value)| (key.clone(), format!("{value:?}"))).collect::<std::collections::BTreeMap<_, _>>();
    if outside(before) != outside(after) { return Err("A text box patch changed a key outside its allow-list. Nothing was changed.".into()); }
    Ok(())
}

fn annotation(document: &Document, id: ObjectId) -> Result<Dictionary, String> {
    document.get_object(id).ok().and_then(|value| value.as_dict().ok().cloned()).ok_or_else(|| "The text box is not an annotation dictionary.".to_owned())
}

fn reals(values: &[f32]) -> Object { Object::Array(values.iter().map(|value| Object::Real(*value)).collect()) }

/// A style edit: each `Some` replaces that value. `fill` is `/C` (empty removes it); `text_colour` is the `/DA`
/// colour (0, 1 or 3 components).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FreeTextStyle { pub fill: Option<Vec<f32>>, pub text_colour: Option<Vec<f32>> }

/// Writes the new appearance and the patched dictionary, after checking the allow-list. Nothing is added when the
/// check fails.
fn commit(document: &mut Document, id: ObjectId, before: &Dictionary, mut after: Dictionary, allowed: &[&[u8]], form: Dictionary, content: Vec<u8>) -> Result<(), String> {
    after.remove(b"AS");
    after.set("AP", Object::Null);
    only_allowed_changed(before, &after, allowed)?;
    let appearance = document.add_object(Stream::new(form, content));
    after.set("AP", dictionary! { "N" => appearance });
    document.objects.insert(id, Object::Dictionary(after));
    Ok(())
}

/// One net change to another app's text box: a move, new colours, new text, or any of them together.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FreeTextChange<'a> { pub dx: f32, pub dy: f32, pub style: &'a FreeTextStyle, pub text: Option<&'a str> }

/// The one function that replaces another app's text box (W1, W6): the move, then the colours and the text together,
/// with at most one new appearance. The result is what a move, a colour change and a text change made one after the
/// other would leave. Returns whether the redrawn text overflows its box (J3), or `None` when nothing was redrawn.
///
/// - A move shifts `/Rect` (written normalised, as reals) and `/CL` by the same finite delta; the old `/AP`,
///   `/Rotate`, `/RC` and `AAPL:*` keys stay byte-identical. Refused when the result would leave 1e7 or be empty.
/// - A colour change writes `/C` (an empty fill removes it) and `/DA`, only when the text colour differs. On a box whose
///   `/RC` passed the T6 gate only the fill can change.
/// - A text change writes `/Contents` and, on a gated box, `/RC` from typed values; a box without `/RC` never gains one.
/// - `/M` becomes `now`. Every check runs before the new appearance is added, so a refusal changes and adds nothing.
pub(crate) fn patch_foreign_freetext(document: &mut Document, id: ObjectId, change: FreeTextChange<'_>, now: &str) -> Result<Option<bool>, String> {
    patch_with(document, id, change, now, &standard_metrics)
}

fn patch_with<'m>(document: &mut Document, id: ObjectId, change: FreeTextChange<'_>, now: &str, metrics: &dyn Fn(StandardFont) -> Option<&'m FontMetrics>) -> Result<Option<bool>, String> {
    let before = annotation(document, id)?;
    let foreign = read_foreign_freetext(document, &before)?;
    let FreeTextChange { dx, dy, style, text } = change;
    let restyles = style.fill.is_some() || style.text_colour.is_some();
    let redraws = restyles || text.is_some();
    if dx == 0.0 && dy == 0.0 && !redraws { return Err("Nothing to change.".into()); }
    if let Some(reason) = freetext_lock_refusal(document, &before, redraws) { return Err(reason.into()); }
    if !(dx.is_finite() && dy.is_finite()) { return Err("The move distance is invalid.".into()); }
    let mut after = before.clone();
    let mut allowed: Vec<&[u8]> = vec![b"M"];
    let mut rect = foreign.rect;
    if dx != 0.0 || dy != 0.0 {
        rect = CropBox { left: rect.left + dx, bottom: rect.bottom + dy, right: rect.right + dx, top: rect.top + dy };
        let moved = [rect.left, rect.bottom, rect.right, rect.top];
        let callout = foreign.callout.map(|values| values.iter().enumerate().map(|(index, value)| value + if index % 2 == 0 { dx } else { dy }).collect::<Vec<_>>());
        if !moved.iter().chain(callout.iter().flatten()).all(|value| coordinate(*value)) || rect.right <= rect.left || rect.top <= rect.bottom { return Err("The moved text box would leave the allowed coordinate range.".into()); }
        after.set("Rect", reals(&moved));
        if let Some(callout) = &callout { after.set("CL", reals(callout)); }
        allowed.extend(MOVE_KEYS);
    }
    after.set("M", date(now)?);
    if !redraws {
        only_allowed_changed(&before, &after, &allowed)?;
        document.objects.insert(id, Object::Dictionary(after));
        return Ok(None);
    }
    let mut freetext = foreign.edit.map_err(|reason| move_only(&reason, style, text))?;
    freetext.rect = rect;
    if let Some(fill) = &style.fill {
        freetext.fill = fill.clone();
        if fill.is_empty() { after.remove(b"C"); } else { after.set("C", reals(fill)); }
    }
    if let Some(colour) = style.text_colour.as_ref().filter(|colour| **colour != freetext.text_colour) {
        if foreign.rich_text { return Err(RICH_TEXT_COLOUR.into()); }
        freetext.text_colour = colour.clone();
        after.set("DA", Object::String(default_appearance_string(&default_appearance(&freetext))?.into_bytes(), StringFormat::Literal));
    }
    if restyles { allowed.extend(STYLE_KEYS); }
    if let Some(text) = text {
        if text.len() > MAX_TEXT_BYTES { return Err("Each text box is limited to 8 KiB of text.".into()); }
        freetext.text = text.to_owned();
        validate_freetext(&freetext)?;
        after.set("Contents", Object::String(pdfdoc_bytes(text)?, StringFormat::Literal));
        allowed.extend(TEXT_KEYS);
        if foreign.rich_text {
            let rich_text = write_rich_text(text, &default_appearance(&freetext), freetext.align).map_err(|refusal| format!("This text can't be written as this box's rich text ({}). Nothing was changed.", refusal.label()))?;
            after.set("RC", Object::String(rich_text.into_bytes(), StringFormat::Literal));
            allowed.extend(RICH_TEXT_KEYS);
        }
    }
    let metrics = metrics(freetext.font.font).ok_or("This text box's font can't be redrawn.")?;
    let appearance = freetext_appearance_with(&freetext, metrics).map_err(|error| format!("{error} Nothing was changed."))?;
    commit(document, id, &before, after, &allowed, appearance.form, appearance.content)?;
    Ok(Some(appearance.overflow))
}

/// The refusal of a colour or text change to a box the app can only move, for `reason`.
pub(crate) fn move_only(reason: &str, style: &FreeTextStyle, text: Option<&str>) -> String {
    let kept = match (style.fill.is_some() || style.text_colour.is_some(), text.is_some()) { (true, true) => "text and colours stay as they are", (true, false) => "colours stay as they are", _ => "text stays as it is" };
    format!("{reason} It can be moved, but its {kept}.")
}

fn default_appearance(freetext: &FreeText) -> DefaultAppearance { DefaultAppearance { font: freetext.font, size: freetext.size, colour: freetext.text_colour.clone() } }

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::annotation_freetext::tests::metrics;

    const NOW: &str = "D:20261205120000Z";

    /// A page with one other app's text box, Acrobat-like but without `/RC`: `/Rect` [100 500 300 560], "Hello
    /// world", `/DA (0 g /Helv 10 Tf)`, `/BS` width 0, a light yellow `/C`, `/CA` 0.8, `/DS`, an appearance of its
    /// own (with `/D` and `/AS`), author, structure and unknown keys; and `/AcroForm /DR` defining `/Helv` as plain
    /// Helvetica. Returns the document, the annotation and the old appearance stream.
    pub(crate) fn foreign_freetext(extra: impl FnOnce(&mut Dictionary, &mut Dictionary)) -> (Document, ObjectId, ObjectId) {
        let mut document = Document::with_version("1.7");
        let pages = document.new_object_id();
        let stream = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 200.into(), 60.into()] }, b"BT /Helv 10 Tf 2 50 Td (Hello world) Tj ET".to_vec()));
        let mut freetext = dictionary! { "Type" => "Annot", "Subtype" => "FreeText", "Rect" => vec![100.into(), 500.into(), 300.into(), 560.into()],
            "Contents" => Object::string_literal("Hello world"), "DA" => Object::string_literal("0 g /Helv 10 Tf"), "DS" => Object::string_literal("font: Helvetica 10pt; color:#000000"),
            "BS" => dictionary! { "W" => 0, "S" => "S" }, "C" => vec![Object::Real(1.0), Object::Real(1.0), Object::Real(0.8)], "CA" => Object::Real(0.8), "F" => 4,
            "NM" => Object::string_literal("foreign-text-1"), "T" => Object::string_literal("Reviewer"), "M" => Object::string_literal("D:20240101000000+01'00'"),
            "AP" => dictionary! { "N" => stream, "D" => stream }, "AS" => "Off", "StructParent" => 7, "XAppPrivate" => Object::string_literal("kept") };
        let mut form = dictionary! { "Fields" => Vec::<Object>::new(), "DR" => dictionary! { "Font" => dictionary! { "Helv" => dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" } } } };
        extra(&mut freetext, &mut form);
        let id = document.add_object(freetext);
        let page = document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Annots" => vec![id.into()] });
        document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages, "AcroForm" => form });
        document.trailer.set("Root", catalog);
        (document, id, stream)
    }

    fn get(document: &Document, id: ObjectId) -> Dictionary { document.get_dictionary(id).unwrap().clone() }
    fn same(before: &Dictionary, after: &Dictionary, key: &[u8]) { assert_eq!(format!("{:?}", after.get(key).ok()), format!("{:?}", before.get(key).ok()), "{}", String::from_utf8_lossy(key)); }
    fn new_content(document: &Document, id: ObjectId) -> String {
        let ap = get(document, id).get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
        String::from_utf8(document.get_object(ap).unwrap().as_stream().unwrap().content.clone()).unwrap()
    }
    /// The three single changes, each through the combined function.
    pub(crate) fn move_foreign_freetext(document: &mut Document, id: ObjectId, dx: f32, dy: f32, now: &str) -> Result<(), String> {
        patch_foreign_freetext(document, id, FreeTextChange { dx, dy, style: &FreeTextStyle::default(), text: None }, now).map(drop)
    }
    pub(crate) fn restyle_foreign_freetext(document: &mut Document, id: ObjectId, style: &FreeTextStyle, now: &str) -> Result<bool, String> {
        patch_foreign_freetext(document, id, FreeTextChange { dx: 0.0, dy: 0.0, style, text: None }, now).map(|overflow| overflow.expect("a colour change redraws"))
    }
    pub(crate) fn retext_foreign_freetext(document: &mut Document, id: ObjectId, text: &str, now: &str) -> Result<bool, String> {
        patch_foreign_freetext(document, id, FreeTextChange { dx: 0.0, dy: 0.0, style: &FreeTextStyle::default(), text: Some(text) }, now).map(|overflow| overflow.expect("a text change redraws"))
    }
    fn restyle_with(document: &mut Document, id: ObjectId, style: &FreeTextStyle, now: &str, metrics: Option<&FontMetrics>) -> Result<bool, String> {
        patch_with(document, id, FreeTextChange { dx: 0.0, dy: 0.0, style, text: None }, now, &|_| metrics).map(|overflow| overflow.expect("a colour change redraws"))
    }
    fn retext_with(document: &mut Document, id: ObjectId, text: &str, now: &str, metrics: Option<&FontMetrics>) -> Result<bool, String> {
        patch_with(document, id, FreeTextChange { dx: 0.0, dy: 0.0, style: &FreeTextStyle::default(), text: Some(text) }, now, &|_| metrics).map(|overflow| overflow.expect("a text change redraws"))
    }
    fn red_text() -> FreeTextStyle { FreeTextStyle { text_colour: Some(vec![1.0, 0.0, 0.0]), ..FreeTextStyle::default() } }
    fn restyle(document: &mut Document, id: ObjectId, style: &FreeTextStyle, now: &str) -> Result<bool, String> { restyle_with(document, id, style, now, Some(&metrics())) }
    fn retext(document: &mut Document, id: ObjectId, text: &str, now: &str) -> Result<bool, String> { retext_with(document, id, text, now, Some(&metrics())) }

    #[test]
    fn the_strict_read_types_every_value_the_generator_uses() {
        let (document, id, _) = foreign_freetext(|_, _| {});
        let foreign = read_foreign_freetext(&document, &get(&document, id)).unwrap();
        let freetext = foreign.edit.unwrap();
        assert_eq!(freetext.rect, CropBox { left: 100.0, bottom: 500.0, right: 300.0, top: 560.0 });
        assert_eq!((freetext.text.as_str(), freetext.font, freetext.size), ("Hello world", DaFont { font: StandardFont::Helvetica, alias: true }, 10.0));
        assert_eq!((freetext.text_colour, freetext.fill, freetext.opacity, freetext.align, freetext.rotation), (vec![0.0], vec![1.0, 1.0, 0.8], 0.8, Align::Left, Rotation::R0));
        assert!(foreign.callout.is_none());
    }

    #[test]
    fn a_move_shifts_rect_and_callout_and_keeps_everything_else_byte_identical() {
        let (mut document, id, stream) = foreign_freetext(|freetext, _| {
            freetext.set("CL", vec![50.into(), 50.into(), 80.into(), 80.into(), 100.into(), 530.into()]); freetext.set("IT", "FreeTextCallout");
            freetext.set("RC", Object::string_literal("<body><p>Hello world</p></body>")); freetext.set("Rotate", 90); freetext.set("AAPL:Hash", Object::string_literal("h")); freetext.set("LE", "OpenArrow");
        });
        let (before, old_stream) = (get(&document, id), document.get_object(stream).unwrap().clone());
        let objects = document.objects.len();
        move_foreign_freetext(&mut document, id, 5.0, -10.0, NOW).unwrap();
        let after = get(&document, id);
        let values = |key: &[u8]| after.get(key).unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
        assert_eq!(values(b"Rect"), [105.0, 490.0, 305.0, 550.0]);
        assert_eq!(values(b"CL"), [55.0, 40.0, 85.0, 70.0, 105.0, 520.0]);
        assert_eq!(after.get(b"M").unwrap().as_str().unwrap(), NOW.as_bytes());
        for (key, _) in before.iter().filter(|(key, _)| !MOVE_KEYS.contains(&key.as_slice())) { same(&before, &after, key); }
        assert_eq!(format!("{:?}", document.get_object(stream).unwrap()), format!("{old_stream:?}"), "the old appearance is untouched");
        assert_eq!(document.objects.len(), objects);
    }

    #[test]
    fn a_move_refuses_a_malformed_callout_an_out_of_range_result_or_a_bad_date() {
        type Extra = Box<dyn Fn(&mut Dictionary)>;
        let cases: Vec<(&str, Extra, f32, &str)> = vec![
            ("/CL of 5 numbers", Box::new(|f: &mut Dictionary| f.set("CL", vec![1.into(), 2.into(), 3.into(), 4.into(), 5.into()])), 1.0, NOW),
            ("/CL of a string", Box::new(|f: &mut Dictionary| f.set("CL", Object::string_literal("x"))), 1.0, NOW),
            ("/CL past 1e7", Box::new(|f: &mut Dictionary| f.set("CL", vec![Object::Real(2.0e7), 0.into(), 0.into(), 0.into()])), 1.0, NOW),
            ("result past 1e7", Box::new(|_: &mut Dictionary| {}), 1.0e7, NOW),
            ("NaN delta", Box::new(|_: &mut Dictionary| {}), f32::NAN, NOW),
            ("invalid date", Box::new(|_: &mut Dictionary| {}), 1.0, "yesterday"),
            ("not a FreeText", Box::new(|f: &mut Dictionary| f.set("Subtype", "Square")), 1.0, NOW),
            ("reversed empty rect", Box::new(|f: &mut Dictionary| f.set("Rect", vec![100.into(), 500.into(), 100.into(), 560.into()])), 1.0, NOW),
        ];
        for (label, extra, delta, now) in cases {
            let (mut document, id, _) = foreign_freetext(|freetext, _| extra(freetext));
            let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
            assert!(move_foreign_freetext(&mut document, id, delta, delta, now).is_err(), "{label}");
            assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "{label}: nothing changed");
        }
    }

    type Change = Box<dyn Fn(&mut Dictionary, &mut Dictionary)>;
    /// Boxes a change to the annotation and the `/AcroForm` dictionary, giving the closure its signature.
    fn c(change: impl Fn(&mut Dictionary, &mut Dictionary) + 'static) -> Change { Box::new(change) }

    #[test]
    fn every_ruled_condition_makes_the_box_move_only() {
        let font = |subtype: &str, base: &str| dictionary! { "Type" => "Font", "Subtype" => subtype.to_owned(), "BaseFont" => base.to_owned() };
        let cases: Vec<(&str, Change)> = vec![
            ("T2 Apple key", c(|f, _| f.set("AAPL:AKExtras", dictionary! {}))),
            ("T6 /RC outside the subset", c(|f, _| f.set("RC", Object::string_literal("<body/>")))),
            ("T6 /RC dangling reference", c(|f, _| f.set("RC", (999, 0)))),
            ("T6 /RC with a bold run", c(|f, _| f.set("RC", Object::string_literal(rc("<p>Hello <b>world</b></p>"))))),
            ("T6 /RC size differs from /DA", c(|f, _| f.set("RC", Object::string_literal(rc("<p>Hello world</p>").replace("10pt", "11pt"))))),
            ("T6 /RC colour differs from /DA", c(|f, _| f.set("RC", Object::string_literal(rc("<p>Hello world</p>").replace("#000000", "#ff0000"))))),
            ("T6 /RC font differs from /DA", c(|f, _| f.set("RC", Object::string_literal(rc("<p>Hello world</p>").replace("Helvetica", "Times"))))),
            ("T6 /RC alignment differs from /Q", c(|f, _| f.set("RC", Object::string_literal(rc("<p style=\"text-align:center\">Hello world</p>"))))),
            ("T6 /RC text differs from /Contents", c(|f, _| f.set("RC", Object::string_literal(rc("<p>Hello there</p>"))))),
            ("T6 /RC underlined", c(|f, _| f.set("RC", Object::string_literal(rc("<p><span style=\"text-decoration:underline\">Hello world</span></p>"))))),
            ("T6 /RC with br (not in the subset)", c(|f, _| f.set("RC", Object::string_literal(rc("<p>Hello world<br/></p>"))))),
            ("T4 callout intent", c(|f, _| f.set("IT", "FreeTextCallout"))),
            ("T4 typewriter intent", c(|f, _| f.set("IT", "FreeTextTypeWriter"))),
            ("T4 lower-case intent", c(|f, _| f.set("IT", "freetext"))),
            ("T4 intent as a string", c(|f, _| f.set("IT", Object::string_literal("FreeText")))),
            ("T4 /CL", c(|f, _| f.set("CL", vec![1.into(), 2.into(), 3.into(), 4.into()]))),
            ("T5 /BE", c(|f, _| f.set("BE", dictionary! { "S" => "S" }))),
            ("/BM", c(|f, _| f.set("BM", "Multiply"))),
            ("T3 /Rotate 45", c(|f, _| f.set("Rotate", 45))),
            ("T3 /Rotate real", c(|f, _| f.set("Rotate", Object::Real(90.0)))),
            ("T3 /Rotate indirect", c(|f, _| f.set("Rotate", (999, 0)))),
            ("no /DA", c(|f, _| { f.remove(b"DA"); })),
            ("/DA not a string", c(|f, _| f.set("DA", "Helv"))),
            ("P3-2 /DA size 0", c(|f, _| f.set("DA", Object::string_literal("0 g /Helv 0 Tf")))),
            ("P3-2 /DA size 200", c(|f, _| f.set("DA", Object::string_literal("0 g /Helv 200 Tf")))),
            ("/DA CMYK", c(|f, _| f.set("DA", Object::string_literal("0 0 0 1 k /Helv 10 Tf")))),
            ("/DA stroke colour", c(|f, _| f.set("DA", Object::string_literal("1 0 0 RG 0 g /Helv 10 Tf")))),
            ("/DA other font", c(|f, _| f.set("DA", Object::string_literal("0 g /Arial 10 Tf")))),
            ("/DA Symbol", c(|f, _| f.set("DA", Object::string_literal("0 g /Symb 10 Tf")))),
            ("T1 /DR TrueType", c(move |_, form| form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => font("TrueType", "Helvetica") } }))),
            ("T1 /DR other base", c(move |_, form| form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => font("Type1", "Times-Roman") } }))),
            ("T1 /DR embedded", c(move |_, form| { let mut helv = font("Type1", "Helvetica"); helv.set("FontDescriptor", dictionary! { "FontFile2" => (999, 0) }); form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => helv } }); })),
            ("T1 /DR entry not a dictionary", c(|_, form| form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => 5 } }))),
            ("T1 /DR not a dictionary", c(|_, form| form.set("DR", 5))),
            ("T1 /DR /Encoding with /Differences", c(move |_, form| { let mut helv = font("Type1", "Helvetica"); helv.set("Encoding", dictionary! { "Type" => "Encoding", "BaseEncoding" => "WinAnsiEncoding", "Differences" => vec![65.into(), Object::Name(b"B".to_vec())] }); form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => helv } }); })),
            ("T1 /DR /Encoding dictionary without /Differences", c(move |_, form| { let mut helv = font("Type1", "Helvetica"); helv.set("Encoding", dictionary! { "Type" => "Encoding", "BaseEncoding" => "WinAnsiEncoding" }); form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => helv } }); })),
            ("T1 /DR /Encoding indirect", c(move |_, form| { let mut helv = font("Type1", "Helvetica"); helv.set("Encoding", (999, 0)); form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => helv } }); })),
            ("T1 /DR /StandardEncoding", c(move |_, form| { let mut helv = font("Type1", "Helvetica"); helv.set("Encoding", "StandardEncoding"); form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => helv } }); })),
            ("T1 /DR /MacRomanEncoding", c(move |_, form| { let mut helv = font("Type1", "Helvetica"); helv.set("Encoding", "MacRomanEncoding"); form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => helv } }); })),
            ("T1 /DR /Encoding as a string", c(move |_, form| { let mut helv = font("Type1", "Helvetica"); helv.set("Encoding", Object::string_literal("WinAnsiEncoding")); form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => helv } }); })),
            ("/Q 3", c(|f, _| f.set("Q", 3))),
            ("/RD negative", c(|f, _| f.set("RD", vec![Object::Real(-1.0), 0.into(), 0.into(), 0.into()]))),
            ("/RD over half", c(|f, _| f.set("RD", vec![60.into(), 0.into(), 41.into(), 0.into()]))),
            ("/C CMYK", c(|f, _| f.set("C", vec![0.into(), 0.into(), 0.into(), 1.into()]))),
            ("/C out of range", c(|f, _| f.set("C", vec![2.into()]))),
            ("/CA over 1", c(|f, _| f.set("CA", Object::Real(1.5)))),
            ("/ca differs", c(|f, _| f.set("ca", Object::Real(0.5)))),
            ("dashed /BS", c(|f, _| f.set("BS", dictionary! { "W" => 0, "S" => "D" }))),
            ("visible /BS", c(|f, _| f.set("BS", dictionary! { "W" => 1, "S" => "S" }))),
            ("no border keys (default width 1)", c(|f, _| { f.remove(b"BS"); })),
            ("legacy /Border width 1", c(|f, _| { f.remove(b"BS"); f.set("Border", vec![0.into(), 0.into(), 1.into()]); })),
            ("legacy /Border dashed", c(|f, _| { f.remove(b"BS"); f.set("Border", vec![0.into(), 0.into(), 0.into(), vec![Object::from(3)].into()]); })),
            ("non-Latin /Contents (Q4)", c(|f, _| f.set("Contents", Object::String(vec![0xfe, 0xff, 0x03, 0xb1], StringFormat::Hexadecimal)))),
            ("broken UTF-16 /Contents", c(|f, _| f.set("Contents", Object::String(vec![0xfe, 0xff, 0xd8, 0x00], StringFormat::Hexadecimal)))),
            ("undefined PDFDoc byte", c(|f, _| f.set("Contents", Object::String(vec![b'a', 0x9f], StringFormat::Literal)))),
            ("tab in /Contents", c(|f, _| f.set("Contents", Object::string_literal("a\tb")))),
            ("/Contents not a string", c(|f, _| f.set("Contents", 5))),
        ];
        for (label, change) in cases {
            let (mut document, id, _) = foreign_freetext(|freetext, form| change(freetext, form));
            let read = read_foreign_freetext(&document, &get(&document, id)).unwrap();
            assert!(read.edit.is_err(), "{label}: move-only");
            let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
            assert!(restyle(&mut document, id, &red_text(), NOW).is_err(), "{label}: style edit");
            assert!(retext(&mut document, id, "New", NOW).is_err(), "{label}: text edit");
            assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "{label}: nothing changed and nothing added");
            assert!(move_foreign_freetext(&mut document, id, 1.0, 1.0, NOW).is_ok(), "{label}: still moves");
        }
        let (document, id, _) = foreign_freetext(|freetext, _| freetext.set("RC", Object::string_literal(rc("<p>Hello world</p>"))));
        assert!(read_foreign_freetext(&document, &get(&document, id)).unwrap().edit.is_ok(), "the same /RC as a string passes the gate");
        let (mut document, id, _) = foreign_freetext(|_, _| ());
        let stream = document.add_object(Stream::new(dictionary! {}, rc("<p>Hello world</p>").into_bytes()));
        document.get_object_mut(id).unwrap().as_dict_mut().unwrap().set("RC", stream);
        let read = read_foreign_freetext(&document, &get(&document, id)).unwrap();
        assert!(read.edit.is_err(), "T6 /RC as a stream object: move-only");
        let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
        assert!(restyle(&mut document, id, &red_text(), NOW).is_err(), "stream /RC: style edit");
        assert!(retext(&mut document, id, "New", NOW).is_err(), "stream /RC: text edit");
        assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "stream /RC: nothing changed and nothing added");
        assert!(move_foreign_freetext(&mut document, id, 1.0, 1.0, NOW).is_ok(), "stream /RC: still moves");
    }

    #[test]
    fn allowed_variants_stay_editable() {
        let cases: Vec<(&str, Change)> = vec![
            ("intent FreeText", c(|f, _| f.set("IT", "FreeText"))),
            ("/Rotate 270", c(|f, _| f.set("Rotate", 270))),
            ("/Q 2", c(|f, _| f.set("Q", 2))),
            ("standard name, no /DR entry", c(|f, _| f.set("DA", Object::string_literal("/Times-Bold 12 Tf 0 0 1 rg")))),
            ("no /AcroForm", c(|_, form| { *form = dictionary! {}; })),
            ("/DR entry with no /Encoding", c(|_, form| form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => dictionary! { "Subtype" => "Type1", "BaseFont" => "Helvetica" } } }))),
            ("/DR entry with a plain descriptor",c(|_, form| form.set("DR", dictionary! { "Font" => dictionary! { "Helv" => dictionary! { "Subtype" => "Type1", "BaseFont" => "Helvetica", "FontDescriptor" => dictionary! { "Flags" => 32 } } } }))),
            ("legacy /Border [0 0 0]", c(|f, _| { f.remove(b"BS"); f.set("Border", vec![0.into(), 0.into(), 0.into()]); })),
            ("legacy /Border with an empty dash", c(|f, _| { f.remove(b"BS"); f.set("Border", vec![0.into(), 0.into(), 0.into(), Vec::<Object>::new().into()]); })),
            ("/ca equal to /CA", c(|f, _| f.set("ca", Object::Real(0.8)))),
            ("/LE without /CL", c(|f, _| f.set("LE", "OpenArrow"))),
            ("/DS and unknown keys", c(|f, _| f.set("Whatever", 1))),
            ("/RD within half", c(|f, _| f.set("RD", vec![2.into(), 2.into(), 2.into(), 2.into()]))),
            ("UTF-16 Latin /Contents", c(|f, _| f.set("Contents", Object::String(vec![0xfe, 0xff, 0x00, b'C', 0x00, 0xe9], StringFormat::Hexadecimal)))),
        ];
        for (label, change) in cases {
            let (mut document, id, _) = foreign_freetext(|freetext, form| change(freetext, form));
            let read = read_foreign_freetext(&document, &get(&document, id)).unwrap();
            assert!(read.edit.is_ok(), "{label}: {:?}", read.edit);
            assert!(restyle(&mut document, id, &red_text(), NOW).is_ok(), "{label}: style edit");
        }
    }

    #[test]
    fn a_style_edit_writes_only_the_allowed_keys_and_a_fresh_appearance() {
        let (mut document, id, stream) = foreign_freetext(|_, _| {});
        let (before, old_stream) = (get(&document, id), document.get_object(stream).unwrap().clone());
        let overflow = restyle(&mut document, id, &FreeTextStyle { fill: Some(vec![0.9]), text_colour: Some(vec![1.0, 0.0, 0.0]) }, NOW).unwrap();
        assert!(!overflow);
        let after = get(&document, id);
        assert_eq!(after.get(b"DA").unwrap().as_str().unwrap(), b"/Helv 10 Tf 1.000000 0.000000 0.000000 rg", "same token and size, new colour");
        assert_eq!(after.get(b"C").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>(), [0.9]);
        assert_eq!(after.get(b"AP").unwrap().as_dict().unwrap().len(), 1, "/AP is exactly << /N new >>");
        assert!(!after.has(b"AS"));
        for (key, _) in before.iter().filter(|(key, _)| !STYLE_KEYS.contains(&key.as_slice())) { same(&before, &after, key); }
        assert_eq!(format!("{:?}", document.get_object(stream).unwrap()), format!("{old_stream:?}"), "the old appearance is untouched");
        let content = new_content(&document, id);
        assert!(content.starts_with("q\n/GS0 gs\n0.900000 g\n"), "/CA 0.8 is drawn once, then the fill: {content}");
        assert!(content.contains("1.000000 0.000000 0.000000 rg\n") && content.contains("<48656C6C6F20776F726C64> Tj"), "{content}");
    }

    /// `/DA` with no colour operator over a fill: the text must not take the fill's colour. `/DA` stays as it is.
    #[test]
    fn a_box_with_a_fill_and_no_text_colour_is_redrawn_with_black_text() {
        for retexted in [false, true] {
            let (mut document, id, _) = foreign_freetext(|freetext, _| freetext.set("DA", Object::string_literal("/Helv 12 Tf")));
            let before = get(&document, id);
            if retexted { retext_foreign_freetext(&mut document, id, "New text", NOW).unwrap(); }
            else { restyle_foreign_freetext(&mut document, id, &FreeTextStyle { fill: Some(vec![1.0, 1.0, 0.0]), ..FreeTextStyle::default() }, NOW).unwrap(); }
            let content = new_content(&document, id);
            assert!(content.contains(" rg\n") && content.contains("/F1 12.000000 Tf\n0 g\n"), "{content}");
            same(&before, &get(&document, id), b"DA");
        }
    }

    #[test]
    fn a_fill_only_edit_keeps_da_byte_identical_and_an_empty_fill_removes_c() {
        let (mut document, id, _) = foreign_freetext(|_, _| {});
        let before = get(&document, id);
        restyle(&mut document, id, &FreeTextStyle { fill: Some(Vec::new()), text_colour: None }, NOW).unwrap();
        let after = get(&document, id);
        same(&before, &after, b"DA");
        assert!(!after.has(b"C"));
        assert!(restyle(&mut document, id, &FreeTextStyle::default(), NOW).is_err(), "nothing to change");
    }

    #[test]
    fn an_unchanged_text_colour_keeps_da_byte_identical() {
        for (da, colour) in [("0 g /Helv 10 Tf", vec![0.0]), ("/Helv 10 Tf 0 0 1 rg", vec![0.0, 0.0, 1.0])] {
            let (mut document, id, _) = foreign_freetext(|freetext, _| freetext.set("DA", Object::string_literal(da)));
            restyle(&mut document, id, &FreeTextStyle { fill: Some(vec![0.5]), text_colour: Some(colour) }, NOW).unwrap();
            assert_eq!(get(&document, id).get(b"DA").unwrap().as_str().unwrap(), da.as_bytes(), "{da}");
        }
        let (mut document, id, _) = foreign_freetext(|_, _| {});
        restyle(&mut document, id, &FreeTextStyle { fill: None, text_colour: Some(vec![0.0, 0.0, 0.0]) }, NOW).unwrap();
        assert_eq!(get(&document, id).get(b"DA").unwrap().as_str().unwrap(), b"/Helv 10 Tf 0.000000 0.000000 0.000000 rg", "gray to RGB black is a change of form, so /DA is rewritten");
    }

    #[test]
    fn contents_over_the_raw_cap_refuse_before_decoding() {
        let mut bytes = vec![b'a'; MAX_TEXT_BYTES * 2 + 3];
        bytes.push(0x9f);
        assert_eq!(bytes.len(), 16_388);
        let (document, id, _) = foreign_freetext(|freetext, _| freetext.set("Contents", Object::String(bytes, StringFormat::Literal)));
        let reason = read_foreign_freetext(&document, &get(&document, id)).unwrap().edit.unwrap_err();
        assert!(reason.contains("more than 8 KiB"), "the cap answers before the undefined byte is decoded: {reason}");
    }

    #[test]
    fn a_turned_box_is_redrawn_with_its_matrix() {
        let (mut document, id, _) = foreign_freetext(|freetext, _| freetext.set("Rotate", 90));
        restyle(&mut document, id, &red_text(), NOW).unwrap();
        let ap = get(&document, id).get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
        let form = document.get_object(ap).unwrap().as_stream().unwrap().dict.clone();
        let matrix = form.get(b"Matrix").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
        assert_eq!(matrix, [0.0, 1.0, -1.0, 0.0, 300.0, 500.0]);
        assert_eq!(get(&document, id).get(b"Rotate").unwrap().as_i64().unwrap(), 90, "kept");
    }

    #[test]
    fn a_text_edit_writes_pdfdoc_contents_and_keeps_da_and_ds() {
        let (mut document, id, _) = foreign_freetext(|_, _| {});
        let before = get(&document, id);
        let overflow = retext(&mut document, id, "Caf\u{e9} \u{2013} \u{201c}x\u{201d}\nline", NOW).unwrap();
        assert!(!overflow);
        let after = get(&document, id);
        assert_eq!(after.get(b"Contents").unwrap().as_str().unwrap(), b"Caf\xe9 \x85 \x8dx\x8e\nline", "PDFDocEncoding, not WinAnsi");
        for (key, _) in before.iter().filter(|(key, _)| !TEXT_KEYS.contains(&key.as_slice())) { same(&before, &after, key); }
        let content = new_content(&document, id);
        assert!(content.contains("<436166E9209620937894> Tj") && content.contains("<6C696E65> Tj"), "WinAnsi in the appearance: {content}");
        let read = read_foreign_freetext(&document, &after).unwrap().edit.unwrap();
        assert_eq!(read.text, "Caf\u{e9} \u{2013} \u{201c}x\u{201d}\nline", "reads back the same");
        let mut long = "word ".repeat(200);
        long.truncate(999);
        assert!(retext(&mut document, id, &long, NOW).unwrap(), "overflow is reported");
    }

    #[test]
    fn a_text_edit_refuses_what_it_cannot_store_or_draw() {
        for (label, text) in [("no-break space", "a\u{a0}b"), ("soft hyphen", "a\u{ad}b"), ("Greek (Q4)", "\u{3b1}"), ("tab", "a\tb"), ("NUL", "a\u{0}b"), ("over 8 KiB", &"\u{e9}".repeat(4_097))] {
            let (mut document, id, _) = foreign_freetext(|_, _| {});
            let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
            assert!(retext(&mut document, id, text, NOW).is_err(), "{label}");
            assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "{label}: nothing changed");
        }
    }

    #[test]
    fn an_invalid_date_or_missing_metrics_refuses_and_adds_no_object() {
        let (mut document, id, _) = foreign_freetext(|_, _| {});
        let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
        for now in ["yesterday", "", "D:2026"] {
            assert!(restyle(&mut document, id, &red_text(), now).is_err(), "{now:?}");
            assert!(retext(&mut document, id, "New", now).is_err(), "{now:?}");
            assert!(move_foreign_freetext(&mut document, id, 1.0, 1.0, now).is_err(), "{now:?}");
        }
        assert!(restyle_with(&mut document, id, &red_text(), NOW, None).unwrap_err().contains("font can't be redrawn"));
        assert!(retext_with(&mut document, id, "New", NOW, None).unwrap_err().contains("font can't be redrawn"));
        assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects));
    }

    /// J3 with the compiled-in metrics: an overflowing edit is kept and reported; `/Rect`, `/DA` and the text stay as
    /// asked, and a shorter text clears the report.
    #[test]
    fn an_overflowing_edit_is_kept_and_reported_without_resizing_or_shrinking() {
        let (mut document, id, _) = foreign_freetext(|_, _| {});
        let before = get(&document, id);
        let long = "Net mineral acres ".repeat(30);
        assert!(retext_foreign_freetext(&mut document, id, &long, NOW).unwrap(), "30 repeats do not fit 200 by 60 points");
        let after = get(&document, id);
        assert_eq!(after.get(b"Contents").unwrap().as_str().unwrap(), long.as_bytes());
        for key in [b"Rect".as_slice(), b"DA"] { same(&before, &after, key); }
        assert!(new_content(&document, id).contains("/F1 10.000000 Tf"));
        assert!(restyle_foreign_freetext(&mut document, id, &red_text(), NOW).unwrap(), "a colour change on a full box still reports it");
        assert!(!retext_foreign_freetext(&mut document, id, "Short", NOW).unwrap());
    }

    #[test]
    fn contents_decode_line_breaks_and_pdfdoc_quotes() {
        let (document, id, _) = foreign_freetext(|freetext, _| freetext.set("Contents", Object::String(b"one\r\ntwo\rthree \x8dq\x8e".to_vec(), StringFormat::Literal)));
        assert_eq!(read_foreign_freetext(&document, &get(&document, id)).unwrap().edit.unwrap().text, "one\ntwo\nthree \u{201c}q\u{201d}");
        assert_eq!(pdfdoc_bytes("\u{20ac}\u{2dc}\u{2c6}").unwrap(), [0xa0, 0x1f, 0x1a], "euro and the two WinAnsi accents have PDFDoc codes");
        // Text whose PDFDoc bytes would start with a byte order mark would be read back as another encoding.
        for text in ["\u{fe}\u{ff}a", "\u{ff}\u{fe}a", "\u{ef}\u{bb}\u{bf}a"] { assert!(pdfdoc_bytes(text).unwrap_err().contains("starts with"), "{text}"); }
        assert_eq!(pdfdoc_bytes("a\u{fe}\u{ff}").unwrap(), [b'a', 0xfe, 0xff]);
    }

    /// A synthetic, Acrobat-shaped `/RC` matching the fixture's `/DA` (Helvetica, 10 pt, black, left), around
    /// `inner`. Written from the spec shape, never copied from a file.
    fn rc(inner: &str) -> String {
        format!("<?xml version=\"1.0\"?><body xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:APIVersion=\"Acrobat:11.0.23\" xfa:spec=\"2.0.2\" style=\"font-size:10pt;text-align:left;color:#000000;font-weight:normal;font-style:normal;font-family:Helvetica,sans-serif;font-stretch:normal\">{inner}</body>")
    }

    pub(crate) fn gated() -> (Document, ObjectId) {
        let (document, id, _) = foreign_freetext(|freetext, _| freetext.set("RC", Object::string_literal(rc("<p dir=\"ltr\"><span style=\"font-family:Helvetica\">Hello world</span></p>"))));
        (document, id)
    }

    #[test]
    fn a_uniform_rc_matching_da_q_and_contents_passes_the_gate() {
        let (document, id) = gated();
        let read = read_foreign_freetext(&document, &get(&document, id)).unwrap();
        assert!(read.rich_text && read.edit.is_ok(), "{:?}", read.edit);
        let (document, id, _) = foreign_freetext(|_, _| {});
        assert!(!read_foreign_freetext(&document, &get(&document, id)).unwrap().rich_text, "no /RC");
        let (document, id, _) = foreign_freetext(|freetext, _| { freetext.set("Q", 1); freetext.set("RC", Object::string_literal(rc("<p style=\"text-align:center\">Hello world</p>"))); });
        assert!(read_foreign_freetext(&document, &get(&document, id)).unwrap().rich_text, "centred /RC and /Q 1");
    }

    #[test]
    fn a_style_edit_on_a_gated_box_changes_the_fill_only() {
        let (mut document, id) = gated();
        let before = get(&document, id);
        restyle(&mut document, id, &FreeTextStyle { fill: Some(vec![0.5]), text_colour: Some(vec![0.0]) }, NOW).unwrap();
        let after = get(&document, id);
        for key in [b"RC".as_slice(), b"DS", b"DA"] { same(&before, &after, key); }
        let (before, objects) = (format!("{:?}", after), document.objects.len());
        let refused = restyle(&mut document, id, &red_text(), NOW).unwrap_err();
        assert!(refused.contains("only its fill"), "{refused}");
        assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "nothing changed and nothing added");
    }

    #[test]
    fn a_text_edit_on_a_gated_box_rewrites_rc_from_typed_values_and_keeps_ds() {
        let (mut document, id) = gated();
        let before = get(&document, id);
        retext(&mut document, id, "Caf\u{e9} & <co>\nline", NOW).unwrap();
        let after = get(&document, id);
        for (key, _) in before.iter().filter(|(key, _)| !RICH_TEXT_KEYS.contains(&key.as_slice())) { same(&before, &after, key); }
        let written = after.get(b"RC").unwrap().as_str().unwrap();
        assert_eq!(written, b"<?xml version=\"1.0\"?><body xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:spec=\"2.0.2\" style=\"font-family:Helvetica;font-weight:normal;font-style:normal;font-size:10pt;color:#000000;text-align:left\"><p dir=\"ltr\">Caf&#233; &amp; &lt;co&gt;</p><p dir=\"ltr\">line</p></body>".as_slice());
        let read = read_foreign_freetext(&document, &after).unwrap();
        assert!(read.rich_text, "the written /RC passes the gate again");
        assert_eq!(read.edit.unwrap().text, "Caf\u{e9} & <co>\nline");
        let (mut document, id, _) = foreign_freetext(|_, _| {});
        retext(&mut document, id, "New", NOW).unwrap();
        assert!(!get(&document, id).has(b"RC"), "a box without /RC never gains one");
    }

    #[test]
    fn a_text_edit_on_a_gated_box_refuses_what_the_writer_cannot_hold() {
        for (label, text) in [("empty: no run to prove the style", String::new()), ("blank lines only", "\n\n".to_owned()), ("over 8 KiB of /RC", "\u{e9}".repeat(1_500))] {
            let (mut document, id) = gated();
            let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
            assert!(retext(&mut document, id, &text, NOW).is_err(), "{label}");
            assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "{label}: nothing changed and nothing added");
        }
    }

    /// W6: one combined patch leaves what a move, a colour change and a text change made one after the other leave,
    /// with one new appearance instead of two, on a plain, a turned and a rich text box.
    #[test]
    fn a_combined_patch_equals_the_three_steps_with_one_appearance() {
        let turned = foreign_freetext(|freetext, _| { freetext.set("Rotate", 90); freetext.set("RD", vec![2.into(), 3.into(), 4.into(), 5.into()]); freetext.remove(b"AS"); });
        let (rich, rich_id) = gated();
        for (label, document, id, style) in [
            ("plain", foreign_freetext(|_, _| {}).0, foreign_freetext(|_, _| {}).1, FreeTextStyle { fill: Some(vec![0.9]), text_colour: Some(vec![1.0, 0.0, 0.0]) }),
            ("turned", turned.0, turned.1, FreeTextStyle { fill: Some(Vec::new()), text_colour: Some(vec![0.5]) }),
            ("rich text", rich, rich_id, FreeTextStyle { fill: Some(vec![0.9]), text_colour: Some(vec![0.0]) }),
        ] {
            let (mut steps, mut combined) = (document.clone(), document.clone());
            move_foreign_freetext(&mut steps, id, 5.5, -10.25, NOW).unwrap();
            restyle_foreign_freetext(&mut steps, id, &style, NOW).unwrap();
            let overflow = retext_foreign_freetext(&mut steps, id, "Caf\u{e9}\nsecond line", NOW).unwrap();
            let one = patch_foreign_freetext(&mut combined, id, FreeTextChange { dx: 5.5, dy: -10.25, style: &style, text: Some("Caf\u{e9}\nsecond line") }, NOW).unwrap();
            assert_eq!(one, Some(overflow), "{label}");
            let plain = |document: &Document| get(document, id).iter().filter(|(key, _)| key.as_slice() != b"AP").map(|(key, value)| (key.clone(), format!("{value:?}"))).collect::<std::collections::BTreeMap<_, _>>();
            assert_eq!(plain(&combined), plain(&steps), "{label}");
            let form = |document: &Document| { let ap = get(document, id).get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap(); let stream = document.get_object(ap).unwrap().as_stream().unwrap().clone(); (format!("{:?}", stream.dict), stream.content) };
            assert_eq!(form(&combined), form(&steps), "{label}");
            assert_eq!((combined.objects.len(), steps.objects.len()), (document.objects.len() + 1, document.objects.len() + 2), "{label}: one appearance, not two");
        }
    }

    /// W8: `/F` ReadOnly or Locked refuses every change, LockedContents a redraw, an unreadable `/F` everything, and
    /// nothing is changed or added. A combined patch with any redraw in it is refused whole.
    #[test]
    fn a_locked_box_refuses_what_its_flags_forbid() {
        for (label, flags, moves) in [("read-only", Object::Integer(64), false), ("locked", 128.into(), false), ("locked contents", 512.into(), true), ("a real /F", Object::Real(4.0), false), ("a dangling /F", (999, 0).into(), false)] {
            let (mut document, id, _) = foreign_freetext(|freetext, _| freetext.set("F", flags.clone()));
            let (before, objects) = (format!("{:?}", get(&document, id)), document.objects.len());
            assert!(restyle_foreign_freetext(&mut document, id, &red_text(), NOW).is_err(), "{label}: colours");
            assert!(retext_foreign_freetext(&mut document, id, "New", NOW).is_err(), "{label}: text");
            assert!(patch_foreign_freetext(&mut document, id, FreeTextChange { dx: 1.0, dy: 0.0, style: &red_text(), text: None }, NOW).is_err(), "{label}: a move with a redraw");
            assert_eq!((format!("{:?}", get(&document, id)), document.objects.len()), (before, objects), "{label}: nothing changed");
            assert_eq!(move_foreign_freetext(&mut document, id, 1.0, 1.0, NOW).is_ok(), moves, "{label}: move");
        }
    }

    /// W13: an array of the wrong length refuses on its length alone, before any entry is read: entries that are not
    /// numbers give the length's message, not theirs.
    #[test]
    fn an_array_of_the_wrong_length_refuses_before_its_entries_are_read() {
        let long = || Object::Array(vec![Object::Name(b"x".to_vec()); 7]);
        let (document, id, _) = foreign_freetext(|freetext, _| freetext.set("Rect", long()));
        assert_eq!(read_foreign_freetext(&document, &get(&document, id)).unwrap_err(), "The text box has an invalid /Rect.");
        let (document, id, _) = foreign_freetext(|freetext, _| freetext.set("CL", long()));
        assert!(read_foreign_freetext(&document, &get(&document, id)).unwrap_err().contains("/CL"));
        for (key, expected) in [("RD", "exactly 4 numbers"), ("C", "not gray or RGB")] {
            let (document, id, _) = foreign_freetext(|freetext, _| freetext.set(key, long()));
            assert!(read_foreign_freetext(&document, &get(&document, id)).unwrap().edit.unwrap_err().contains(expected), "{key}");
        }
    }
}

#[cfg(test)]
#[path = "annotation_freetext_fixture_tests.rs"]
mod fixture_tests;
