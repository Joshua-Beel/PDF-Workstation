//! Text boxes in the editing plan (SM3 P2-8 wiring; SM7 ruling `sm7-ruling-freetext-wiring`, W1 to W12 and W18): the
//! app's own text boxes made in this session (`AppTextBox`), the net patch to another app's text box
//! (`TextBoxPatch`), their plan checks, and what `annotation_write::write` calls for both.
//!
//! - W1, W2: another app's text box is changed only by `replay`, which checks the target first (in that page's
//!   `/Annots` as an indirect reference, addressable, not the app's own, the same `/Rect`, and for a redraw the same
//!   text) and then calls `patch_foreign_freetext`, which runs the strict read again. A refusal fails the whole write.
//! - W3: at most one patch per object in the whole plan, shapes included, and never a no-op. A change is merged into
//!   the net patch, which is replayed from scratch.
//! - W5: a redraw also holds the SHA-256 and the length of the source text, as the strict read decoded it.
//! - W7: text boxes count with notes, highlights, drawings and shapes toward the 1,000 app objects; new text counts
//!   toward the 1 MiB of annotation text; and all redrawn text in other apps' boxes is held to 1 MiB of its own.
//! - W12: once saved and opened again, a text box that is still exactly as the app wrote it (`annotation_freetext_owned`)
//!   is the app's again, and is edited and deleted by UUID. Any other text box in the file is another app's.
use crate::annotation_freetext::{default_appearance_string, freetext_appearance, validate_freetext, DaFont, DefaultAppearance, FreeText, Rotation, StandardFont, MAX_FREETEXT_CHARS};
use crate::annotation_freetext_patch::{freetext_lock_refusal, move_only, patch_foreign_freetext, pdfdoc_bytes, read_foreign_freetext, ForeignFreeText, FreeTextChange, FreeTextStyle};
use crate::annotation_model::{is_uuid, valid_pdf_date, MAX_TEXT_BYTES, MAX_TOTAL_BYTES};
use crate::annotation_shape_plan::{PatchTargets, MAX_PATCH_DELTA, MAX_SHAPE_PATCHES};
use crate::annotation_shape_survey::{addressable_text_box, TextBoxAccess, TEXT_BOX_MISSING, TEXT_BOX_NOT_ON_PAGE};
use crate::editor::{CropBox, PageSpec};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream, StringFormat};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// All the text redrawn in other apps' text boxes in one plan: new text, or the source text a colour change redraws.
pub const MAX_REDRAWN_TEXT_BYTES: usize = 1024 * 1024;
/// `/Subj` of an app text box: fixed text.
const SUBJECT: &str = "Text Box";
const EMPTY_TEXT: &str = "Enter some text for the text box.";
const CHANGED: &str = "The text box no longer matches the PDF. Nothing was changed.";

/// One of the app's own text boxes in the editing plan: a service-made UUID v4 `/NM`, its typed values in source-page
/// space, and its service-clock dates. No author.
#[derive(Clone, Debug, PartialEq)]
pub struct AppTextBox { pub id: String, pub freetext: FreeText, pub created: String, pub modified: String }

/// The source text a redraw starts from (W5): its length in UTF-8 bytes and its SHA-256.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceText { pub bytes: usize, pub sha256: [u8; 32] }
impl SourceText {
    fn of(text: &str) -> Self { Self { bytes: text.len(), sha256: Sha256::digest(text.as_bytes()).into() } }
}

/// The net change to another app's text box, keyed by its object id in the source bytes. `before` (the strict read's
/// normalised `/Rect`) and `source_text` (present exactly when a colour or the text changes) are the fingerprint the
/// writer checks again. Each `Some` in `style`, and `text`, replaces that value; `modified` becomes `/M`.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBoxPatch { pub object: ObjectId, pub before: CropBox, pub source_text: Option<SourceText>, pub dx: f32, pub dy: f32, pub style: FreeTextStyle, pub text: Option<String>, pub modified: String }

impl TextBoxPatch {
    pub fn moves(&self) -> bool { self.dx != 0.0 || self.dy != 0.0 }
    pub fn redraws(&self) -> bool { self.style != FreeTextStyle::default() || self.text.is_some() }
}

fn bits(rect: CropBox) -> [u32; 4] { [rect.left, rect.bottom, rect.right, rect.top].map(f32::to_bits) }
fn valid_colour(colour: &[f32]) -> bool { matches!(colour.len(), 0 | 1 | 3) && colour.iter().all(|value| (0.0..=1.0).contains(value)) }

/// Checks an app text box on its own: UUID, both dates, text that is not blank, an explicit text colour, no `/RD` or
/// border (W10, W11), an opacity above 0, `/Contents` the app can write, and `validate_freetext`.
pub fn validate_app_text_box(text_box: &AppTextBox) -> Result<(), String> {
    if !is_uuid(&text_box.id) { return Err("A text box needs a UUID annotation ID.".into()); }
    if !valid_pdf_date(&text_box.created) || !valid_pdf_date(&text_box.modified) { return Err("The annotation has an invalid date.".into()); }
    let freetext = &text_box.freetext;
    if freetext.text.trim().is_empty() { return Err(EMPTY_TEXT.into()); }
    if freetext.text.len() > MAX_TEXT_BYTES { return Err("Each text box is limited to 8 KiB of text.".into()); }
    validate_freetext(freetext)?;
    if freetext.text_colour.is_empty() { return Err("A new text box needs a text colour.".into()); }
    if freetext.inset != [0.0; 4] || freetext.border_width != 0.0 || !freetext.border_colour.is_empty() || freetext.font.alias { return Err("A new text box has a value the app does not write.".into()); }
    if !(freetext.opacity > 0.0) { return Err("A new text box needs an opacity above 0.".into()); }
    pdfdoc_bytes(&freetext.text).map(drop)
}

/// Checks a patch on its own (no document): a finite delta within 2e7, a finite non-empty fingerprint within 1e7, a
/// valid date, at least one change, the source text exactly when the box is redrawn, colours of 0, 1 or 3 components
/// in 0 to 1 with a text colour never empty, and new text that is not blank and within the limits.
pub fn validate_text_box_patch(patch: &TextBoxPatch) -> Result<(), String> {
    if patch.object.0 == 0 { return Err("The text box patch names an invalid object.".into()); }
    if ![patch.dx, patch.dy].iter().all(|value| value.is_finite() && value.abs() <= MAX_PATCH_DELTA) { return Err("The move distance is invalid.".into()); }
    let before = patch.before;
    if ![before.left, before.bottom, before.right, before.top].into_iter().all(|value| value.is_finite() && value.abs() <= crate::annotation_freetext::MAX_FREETEXT_COORDINATE) || before.right <= before.left || before.top <= before.bottom { return Err("The text box patch has an invalid rectangle.".into()); }
    if !valid_pdf_date(&patch.modified) { return Err("The annotation has an invalid date.".into()); }
    if !patch.moves() && !patch.redraws() { return Err("A text box patch changes nothing.".into()); }
    if patch.redraws() != patch.source_text.is_some() || patch.source_text.as_ref().is_some_and(|source| source.bytes > MAX_TEXT_BYTES) { return Err("The text box patch does not match its source text.".into()); }
    if patch.style.fill.as_deref().is_some_and(|colour| !valid_colour(colour)) || patch.style.text_colour.as_deref().is_some_and(|colour| colour.is_empty() || !valid_colour(colour)) { return Err("The text box colour is out of range.".into()); }
    if let Some(text) = &patch.text {
        if text.trim().is_empty() { return Err(EMPTY_TEXT.into()); }
        if text.len() > MAX_TEXT_BYTES || text.chars().count() > MAX_FREETEXT_CHARS { return Err("A text box holds at most 4,096 characters.".into()); }
    }
    Ok(())
}

/// The text box part of `annotation_model::validate_plan`: app text boxes join `ids`, `count` and the total annotation
/// text; patches are strictly ascending by object id within a page, at most one per object with the shape patches in
/// `objects` (W3), at most 4,096 with them, and their redrawn text is held to its own 1 MiB (W7).
pub fn validate_plan_text_boxes<'a>(plan: &'a [PageSpec], ids: &mut HashSet<&'a String>, count: &mut usize, total: &mut usize, mut objects: HashSet<ObjectId>) -> Result<(), String> {
    for text_box in plan.iter().flat_map(|page| &page.text_boxes) {
        validate_app_text_box(text_box)?;
        if !ids.insert(&text_box.id) { return Err("The PDF contains duplicate annotation IDs. Commenting is unavailable.".into()); }
        *count += 1; *total += text_box.freetext.text.len();
    }
    let mut redrawn = 0usize;
    for page in plan {
        if page.text_patches.windows(2).any(|pair| pair[0].object >= pair[1].object) { return Err("The text box patches are out of order.".into()); }
        for patch in &page.text_patches {
            validate_text_box_patch(patch)?;
            if !objects.insert(patch.object) { return Err("An annotation can have only one change in the plan.".into()); }
            *total += patch.text.as_ref().map_or(0, String::len);
            redrawn += patch.text.as_ref().map(String::len).or(patch.source_text.as_ref().map(|source| source.bytes)).unwrap_or(0);
        }
    }
    if objects.len() > MAX_SHAPE_PATCHES { return Err("This document is limited to 4,096 changed shapes and text boxes from other apps.".into()); }
    if redrawn > MAX_REDRAWN_TEXT_BYTES { return Err("Changes to other apps' text boxes are limited to 1 MiB of redrawn text.".into()); }
    debug_assert!(MAX_REDRAWN_TEXT_BYTES <= MAX_TOTAL_BYTES);
    Ok(())
}

/// An app text box checked and built but not yet in a document: the annotation without `/P` and `/AP`, and its
/// appearance form and content.
pub(crate) struct PreparedTextBox { annotation: Dictionary, form: Dictionary, content: Vec<u8> }

fn literal(text: &str) -> Object { Object::String(text.as_bytes().to_vec(), StringFormat::Literal) }
fn reals(values: &[f32]) -> Object { Object::Array(values.iter().map(|value| Object::Real(*value)).collect()) }

/// The annotation of an app text box, with `/P` and `/AP` null (`add_text_box` fills them). The keys are exactly W10's: no `/RC`, `/DS`, `/IT`, `/CL`, `/BE`, `/RD`, `/Border`, `/Popup` or `/T`, `/C` only for a fill, and
/// `/Rotate` only when the box is turned. `/AcroForm` and `/DR` are never made or changed. Saved text boxes are
/// recognised by comparing them with this and with `freetext_appearance` (SM7 delete-after-reopen R12): any change to
/// what either writes makes every text box saved before it another app's.
pub(crate) fn text_box_annotation(text_box: &AppTextBox) -> Result<Dictionary, String> {
    let freetext = &text_box.freetext;
    let da = default_appearance_string(&DefaultAppearance { font: freetext.font, size: freetext.size, colour: freetext.text_colour.clone() })?;
    let rect = freetext.rect;
    let mut annotation = dictionary! { "Type" => "Annot", "Subtype" => "FreeText", "Rect" => reals(&[rect.left, rect.bottom, rect.right, rect.top]),
        "Contents" => Object::String(pdfdoc_bytes(&freetext.text)?, StringFormat::Literal), "DA" => literal(&da), "Q" => freetext.align.q(),
        "BS" => dictionary! { "Type" => "Border", "W" => 0, "S" => "S" }, "CA" => Object::Real(freetext.opacity) };
    if !freetext.fill.is_empty() { annotation.set("C", reals(&freetext.fill)); }
    if freetext.rotation != Rotation::R0 { annotation.set("Rotate", freetext.rotation.degrees()); }
    for (key, value) in [("NM", literal(&text_box.id)), ("F", 4.into()), ("P", Object::Null), ("AP", Object::Null), ("Subj", literal(SUBJECT)), ("CreationDate", literal(&text_box.created)), ("M", literal(&text_box.modified))] { annotation.set(key, value); }
    Ok(annotation)
}

/// Every check of an app text box and its appearance, done before anything is added to a document.
pub(crate) fn prepare_freetext(text_box: &AppTextBox) -> Result<PreparedTextBox, String> {
    validate_app_text_box(text_box)?;
    let appearance = freetext_appearance(&text_box.freetext)?;
    Ok(PreparedTextBox { annotation: text_box_annotation(text_box)?, form: appearance.form, content: appearance.content })
}

/// Adds a prepared text box to `document` on `page_id`: its appearance, then the annotation. It cannot fail.
pub(crate) fn add_text_box(document: &mut Document, page_id: ObjectId, prepared: PreparedTextBox) -> ObjectId {
    let PreparedTextBox { mut annotation, form, content } = prepared;
    let appearance = document.add_object(Stream::new(form, content));
    annotation.set("P", page_id);
    annotation.set("AP", dictionary! { "N" => appearance });
    document.add_object(annotation)
}

/// Another app's text box behind `object` on `page_id`, before any patch (W2): an indirect entry of that page's
/// `/Annots`, addressable, and readable by the strict read. With its dictionary. Every refusal is fixed text.
pub(crate) fn target<'a>(document: &'a Document, page_id: ObjectId, object: ObjectId, targets: &PatchTargets) -> Result<(&'a Dictionary, ForeignFreeText), String> {
    let listed = crate::comments::page_annots(document, page_id)?.is_some_and(|(_, entries)| entries.iter().any(|entry| *entry == Object::Reference(object)));
    if !listed { return Err(TEXT_BOX_NOT_ON_PAGE.text.into()); }
    addressable_text_box(document, &targets.counts, object, &targets.app_owned).map_err(|reason| reason.text.to_owned())?;
    let Some(Object::Dictionary(annotation)) = document.objects.get(&object) else { return Err(TEXT_BOX_MISSING.text.into()) };
    Ok((annotation, read_foreign_freetext(document, annotation)?))
}

/// `target`, plus the fingerprint (W5): the same `/Rect` bits, and for a redraw the same source text. A box that can no
/// longer be redrawn is left to `patch_foreign_freetext`, which gives the reason.
fn check_target(document: &Document, page_id: ObjectId, patch: &TextBoxPatch, targets: &PatchTargets) -> Result<(), String> {
    let (_, foreign) = target(document, page_id, patch.object, targets)?;
    if bits(foreign.rect) != bits(patch.before) { return Err(CHANGED.into()); }
    if let (Some(source), Ok(freetext)) = (&patch.source_text, &foreign.edit) { if *source != SourceText::of(&freetext.text) { return Err(CHANGED.into()); } }
    Ok(())
}

/// Replays one net patch on `document`: `check_target`, then the one combined function, with `patch.modified` as
/// `now`. The caller discards the document on an error.
pub(crate) fn replay(document: &mut Document, page_id: ObjectId, patch: &TextBoxPatch, targets: &PatchTargets) -> Result<(), String> {
    validate_text_box_patch(patch)?;
    check_target(document, page_id, patch, targets)?;
    if patch.redraws() { if let Some(reason) = document.get_dictionary(patch.object).ok().and_then(|annotation| targets.counts.redraw_refusal(document, annotation)) { return Err(reason.into()); } }
    patch_foreign_freetext(document, patch.object, FreeTextChange { dx: patch.dx, dy: patch.dy, style: &patch.style, text: patch.text.as_deref() }, &patch.modified).map(drop)
}

/// One change to another app's text box, as a command asks for it: a source-space move, or new colours and text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TextBoxChange { Move(f32, f32), Edit { style: FreeTextStyle, text: Option<String> } }

/// The net patch after `change`: the current patch for this object, if any, with the move added or the values
/// replaced. A value equal to the source's own is dropped, so changing back to the original keeps the original
/// appearance. `None` when nothing is left to change. Refused when `/F` protects the box (W8) or it cannot be redrawn.
pub(crate) fn net_patch(document: &Document, current: Option<&TextBoxPatch>, object: ObjectId, annotation: &Dictionary, original: &ForeignFreeText, change: &TextBoxChange, now: &str) -> Result<Option<TextBoxPatch>, String> {
    if let Some(reason) = freetext_lock_refusal(document, annotation, matches!(change, TextBoxChange::Edit { .. })) { return Err(reason.into()); }
    let mut patch = current.cloned().unwrap_or(TextBoxPatch { object, before: original.rect, source_text: None, dx: 0.0, dy: 0.0, style: FreeTextStyle::default(), text: None, modified: now.to_owned() });
    match change {
        TextBoxChange::Move(dx, dy) => {
            if !(dx.is_finite() && dy.is_finite()) { return Err("The move distance is invalid.".into()); }
            patch.dx += dx; patch.dy += dy;
        }
        TextBoxChange::Edit { style, text } => {
            let freetext = original.edit.as_ref().map_err(|reason| move_only(reason, style, text.as_deref()))?;
            if text.as_deref().is_some_and(|text| text.trim().is_empty()) { return Err(EMPTY_TEXT.into()); }
            if let Some(fill) = &style.fill { patch.style.fill = (*fill != freetext.fill).then(|| fill.clone()); }
            if let Some(colour) = &style.text_colour { patch.style.text_colour = (*colour != freetext.text_colour).then(|| colour.clone()); }
            if let Some(text) = text { patch.text = (*text != freetext.text).then(|| text.clone()); }
            patch.source_text = patch.redraws().then(|| SourceText::of(&freetext.text));
        }
    }
    patch.modified = now.to_owned();
    Ok((patch.moves() || patch.redraws()).then_some(patch))
}

/// Whether two patches make the same change (everything but the date).
pub(crate) fn same_change(first: &TextBoxPatch, second: &TextBoxPatch) -> bool {
    (first.object, bits(first.before), first.dx.to_bits(), first.dy.to_bits(), &first.style, &first.text, &first.source_text) == (second.object, bits(second.before), second.dx.to_bits(), second.dy.to_bits(), &second.style, &second.text, &second.source_text)
}

/// The box as it is after `patch`, from its unpatched model.
pub(crate) fn patched(original: &FreeText, patch: Option<&TextBoxPatch>) -> FreeText {
    let mut freetext = original.clone();
    let Some(patch) = patch else { return freetext };
    freetext.rect = moved(freetext.rect, patch);
    if let Some(fill) = &patch.style.fill { freetext.fill = fill.clone(); }
    if let Some(colour) = &patch.style.text_colour { freetext.text_colour = colour.clone(); }
    if let Some(text) = &patch.text { freetext.text = text.clone(); }
    freetext
}

fn moved(rect: CropBox, patch: &TextBoxPatch) -> CropBox { CropBox { left: rect.left + patch.dx, bottom: rect.bottom + patch.dy, right: rect.right + patch.dx, top: rect.top + patch.dy } }

/// Whether the app's own layout of `freetext` is cut by its box (J3, W20).
pub(crate) fn overflows(freetext: &FreeText) -> Result<bool, String> { freetext_appearance(freetext).map(|appearance| appearance.overflow) }

/// The page's patch for `object`; a validated page holds its patches strictly ascending by object id.
pub(crate) fn patch_for(patches: &[TextBoxPatch], object: ObjectId) -> Option<&TextBoxPatch> { patches.binary_search_by_key(&object, |patch| patch.object).ok().map(|position| &patches[position]) }

/// The survey's access to another app's text box with the page's planned move applied to its `/Rect`, so the list
/// shows the box where the page now draws it. The survey reads the unpatched source.
pub(crate) fn moved_access(access: &TextBoxAccess, patches: &[TextBoxPatch]) -> TextBoxAccess {
    let mut access = access.clone();
    if let Some(patch) = access.base.object.and_then(|object| patch_for(patches, object.object_id())) { access.base.rect = access.base.rect.map(|rect| moved(rect, patch)); }
    access
}

/// The journal forms of app text boxes and text box patches (recovery record version 5). One for one, floats bit for
/// bit. The journal checks bounds and order when it decodes; restore maps back and runs `validate_plan` and the
/// writer's checks, the W5 fingerprint included, on the result.
pub(crate) mod journal {
    use super::*;
    use crate::annotation_freetext::Align;
    use crate::recovery_journal::{RecoveryAlign, RecoveryFont, RecoveryRect, RecoveryRotation, RecoverySourceText, RecoveryTextBox, RecoveryTextPatch};

    const FONTS: [(StandardFont, RecoveryFont); 12] = [
        (StandardFont::Helvetica, RecoveryFont::Helvetica), (StandardFont::HelveticaBold, RecoveryFont::HelveticaBold), (StandardFont::HelveticaOblique, RecoveryFont::HelveticaOblique), (StandardFont::HelveticaBoldOblique, RecoveryFont::HelveticaBoldOblique),
        (StandardFont::TimesRoman, RecoveryFont::TimesRoman), (StandardFont::TimesBold, RecoveryFont::TimesBold), (StandardFont::TimesItalic, RecoveryFont::TimesItalic), (StandardFont::TimesBoldItalic, RecoveryFont::TimesBoldItalic),
        (StandardFont::Courier, RecoveryFont::Courier), (StandardFont::CourierBold, RecoveryFont::CourierBold), (StandardFont::CourierOblique, RecoveryFont::CourierOblique), (StandardFont::CourierBoldOblique, RecoveryFont::CourierBoldOblique),
    ];
    const INVALID: &str = "Recovery text box state is invalid.";

    fn rect(rect: CropBox) -> RecoveryRect { RecoveryRect { left: rect.left, bottom: rect.bottom, right: rect.right, top: rect.top } }
    fn restored_rect(rect: RecoveryRect) -> CropBox { CropBox { left: rect.left, bottom: rect.bottom, right: rect.right, top: rect.top } }

    pub(crate) fn text_box(text_box: &AppTextBox) -> Result<RecoveryTextBox, String> {
        let freetext = &text_box.freetext;
        Ok(RecoveryTextBox { id: text_box.id.clone(), rect: rect(freetext.rect), text: freetext.text.clone(), font: FONTS.iter().find(|(font, _)| *font == freetext.font.font).ok_or(INVALID)?.1, size: freetext.size,
            text_colour: freetext.text_colour.clone(), fill: freetext.fill.clone(), opacity: freetext.opacity,
            align: match freetext.align { Align::Left => RecoveryAlign::Left, Align::Centre => RecoveryAlign::Centre, Align::Right => RecoveryAlign::Right },
            rotation: match freetext.rotation { Rotation::R0 => RecoveryRotation::R0, Rotation::R90 => RecoveryRotation::R90, Rotation::R180 => RecoveryRotation::R180, Rotation::R270 => RecoveryRotation::R270 },
            created: text_box.created.clone(), modified: text_box.modified.clone() })
    }
    pub(crate) fn restored_text_box(text_box: &RecoveryTextBox) -> Result<AppTextBox, String> {
        Ok(AppTextBox { id: text_box.id.clone(), freetext: FreeText { rect: restored_rect(text_box.rect), inset: [0.0; 4], text: text_box.text.clone(), font: DaFont { font: FONTS.iter().find(|(_, font)| *font == text_box.font).ok_or(INVALID)?.0, alias: false }, size: text_box.size,
            text_colour: text_box.text_colour.clone(), fill: text_box.fill.clone(), border_colour: Vec::new(), border_width: 0.0, opacity: text_box.opacity,
            align: match text_box.align { RecoveryAlign::Left => Align::Left, RecoveryAlign::Centre => Align::Centre, RecoveryAlign::Right => Align::Right },
            rotation: match text_box.rotation { RecoveryRotation::R0 => Rotation::R0, RecoveryRotation::R90 => Rotation::R90, RecoveryRotation::R180 => Rotation::R180, RecoveryRotation::R270 => Rotation::R270 } },
            created: text_box.created.clone(), modified: text_box.modified.clone() })
    }
    pub(crate) fn patch(patch: &TextBoxPatch) -> Result<RecoveryTextPatch, String> {
        let source_text = patch.source_text.as_ref().map(|source| Ok::<_, String>(RecoverySourceText { bytes: u32::try_from(source.bytes).map_err(|_| INVALID)?, sha256: source.sha256.iter().map(|byte| format!("{byte:02x}")).collect() })).transpose()?;
        Ok(RecoveryTextPatch { number: patch.object.0, generation: patch.object.1, before: rect(patch.before), source_text, dx: patch.dx, dy: patch.dy, fill: patch.style.fill.clone(), text_colour: patch.style.text_colour.clone(), text: patch.text.clone(), modified: patch.modified.clone() })
    }
    pub(crate) fn restored_patch(patch: &RecoveryTextPatch) -> Result<TextBoxPatch, String> {
        let source_text = patch.source_text.as_ref().map(|source| {
            let mut sha256 = [0u8; 32];
            if source.sha256.len() != 64 || !source.sha256.is_ascii() { return Err(INVALID.to_owned()); }
            for (index, byte) in sha256.iter_mut().enumerate() { *byte = u8::from_str_radix(&source.sha256[2 * index..2 * index + 2], 16).map_err(|_| INVALID)?; }
            Ok(SourceText { bytes: usize::try_from(source.bytes).map_err(|_| INVALID)?, sha256 })
        }).transpose()?;
        Ok(TextBoxPatch { object: (patch.number, patch.generation), before: restored_rect(patch.before), source_text, dx: patch.dx, dy: patch.dy, style: FreeTextStyle { fill: patch.fill.clone(), text_colour: patch.text_colour.clone() }, text: patch.text.clone(), modified: patch.modified.clone() })
    }
}

#[cfg(test)]
#[path = "annotation_freetext_plan_tests.rs"]
pub(crate) mod tests;
