use crate::load_budget::LoadFailure;
use lopdf::{dictionary, Document, Object, ObjectId};
use serde::Deserialize;
use std::{collections::{HashSet, VecDeque}, io::Write, path::Path};

const HISTORY_BUDGET: usize = 32 * 1024 * 1024;

pub(crate) fn snapshot_bytes(snapshot: &Vec<PageSpec>) -> usize {
    std::mem::size_of::<Vec<PageSpec>>() + snapshot.capacity() * std::mem::size_of::<PageSpec>()
        + snapshot.iter().map(|page| page.notes.capacity() * std::mem::size_of::<crate::comments::Note>()
            + page.notes.iter().map(|note| note.id.capacity() + note.contents.capacity() + note.quads.as_ref().map_or(0, |quads| quads.capacity() * std::mem::size_of::<CropBox>())).sum::<usize>()
            + page.drawings.capacity() * std::mem::size_of::<crate::comments::AppDrawing>()
            + page.drawings.iter().map(drawing_bytes).sum::<usize>()
            + page.shapes.capacity() * std::mem::size_of::<crate::annotation_shape_plan::AppShape>()
            + page.shapes.iter().map(shape_bytes).sum::<usize>()
            + page.shape_patches.capacity() * std::mem::size_of::<crate::annotation_shape_plan::ShapePatch>()
            + page.shape_patches.iter().map(patch_bytes).sum::<usize>()
            + page.text_boxes.capacity() * std::mem::size_of::<crate::annotation_freetext_plan::AppTextBox>()
            + page.text_boxes.iter().map(text_box_bytes).sum::<usize>()
            + page.text_patches.capacity() * std::mem::size_of::<crate::annotation_freetext_plan::TextBoxPatch>()
            + page.text_patches.iter().map(text_patch_bytes).sum::<usize>()
            // Pictures and strokes are shared between snapshots; `trim_history` counts them once.
            + crate::fill_items::own_bytes(&page.fills)).sum::<usize>()
}

/// The heap an app text box holds: its strings and colour capacity.
fn text_box_bytes(text_box: &crate::annotation_freetext_plan::AppTextBox) -> usize {
    let freetext = &text_box.freetext;
    text_box.id.capacity() + text_box.created.capacity() + text_box.modified.capacity() + freetext.text.capacity()
        + (freetext.text_colour.capacity() + freetext.fill.capacity() + freetext.border_colour.capacity()) * std::mem::size_of::<f32>()
}

/// The heap a text box patch holds: its date, its new text and its colour capacity.
fn text_patch_bytes(patch: &crate::annotation_freetext_plan::TextBoxPatch) -> usize {
    patch.modified.capacity() + patch.text.as_ref().map_or(0, String::capacity) + [&patch.style.fill, &patch.style.text_colour].into_iter().flatten().map(Vec::capacity).sum::<usize>() * std::mem::size_of::<f32>()
}

/// The heap an app shape holds: its strings, vertex, colour and dash capacity (SM7 S16).
fn shape_bytes(shape: &crate::annotation_shape_plan::AppShape) -> usize {
    let float = std::mem::size_of::<f32>();
    shape.id.capacity() + shape.created.capacity() + shape.modified.capacity()
        + shape.shape.points.capacity() * std::mem::size_of::<(f32, f32)>()
        + (shape.shape.stroke.capacity() + shape.shape.interior.capacity() + shape.shape.dash.as_ref().map_or(0, Vec::capacity)) * float
}

/// The heap a shape patch holds: its date and its colour capacity (SM7 S16).
fn patch_bytes(patch: &crate::annotation_shape_plan::ShapePatch) -> usize {
    patch.modified.capacity() + (patch.style.stroke.as_ref().map_or(0, Vec::capacity) + patch.style.interior.as_ref().map_or(0, Vec::capacity)) * std::mem::size_of::<f32>()
}

/// The heap a drawing holds: its strings and its stroke capacity (SM7 B2).
fn drawing_bytes(drawing: &crate::comments::AppDrawing) -> usize {
    drawing.id.capacity() + drawing.created.capacity() + drawing.modified.capacity()
        + drawing.ink.strokes.capacity() * std::mem::size_of::<Vec<(f32, f32)>>()
        + drawing.ink.strokes.iter().map(|stroke| stroke.capacity() * std::mem::size_of::<(f32, f32)>()).sum::<usize>()
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageSpec {
    pub source: usize,
    pub turns: i32,
    pub crop: Option<CropBox>,
    pub notes: Vec<crate::comments::Note>,
    /// The app's own drawings on this page (P2-7b), the saved ones first. New ones are written after the notes.
    pub drawings: Vec<crate::comments::AppDrawing>,
    /// The app's own shapes on this page (P2-10 8b), the saved ones first. New ones are written after the drawings in this
    /// order.
    pub shapes: Vec<crate::annotation_shape_plan::AppShape>,
    /// Net patches to other apps' shapes on this source page (P2-10 8b, SM7 S11), ascending by object id.
    pub shape_patches: Vec<crate::annotation_shape_plan::ShapePatch>,
    /// The app's own text boxes on this page, all made in this session, written after the shapes in this order.
    pub text_boxes: Vec<crate::annotation_freetext_plan::AppTextBox>,
    /// Net patches to other apps' text boxes on this source page, ascending by object id.
    pub text_patches: Vec<crate::annotation_freetext_plan::TextBoxPatch>,
    /// Marks written into the page's content (Fill & Sign), all made in this session, drawn in this order. They are
    /// not annotations: `notes_changed` and the annotation writer ignore them.
    pub fills: Vec<crate::fill_items::FillItem>,
}

impl PageSpec {
    /// Whether the plan adds or changes anything on the page. The page is taken apart field by field, so a new kind
    /// of content does not compile until it is counted here.
    pub(crate) fn has_overlays(&self) -> bool {
        let Self { source: _, turns: _, crop: _, notes, drawings, shapes, shape_patches, text_boxes, text_patches, fills } = self;
        !notes.is_empty() || !drawings.is_empty() || !shapes.is_empty() || !shape_patches.is_empty() || !text_boxes.is_empty() || !text_patches.is_empty() || !fills.is_empty()
    }
    /// Whether this is source page `index`, unchanged: what tools that edit the source bytes themselves need.
    pub(crate) fn is_untouched(&self, index: usize) -> bool { self.source == index && self.turns == 0 && self.crop.is_none() && !self.has_overlays() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropBox {
    pub left: f32,
    pub bottom: f32,
    pub right: f32,
    pub top: f32,
}

impl CropBox {
    fn valid(self) -> bool {
        [self.left, self.bottom, self.right, self.top].iter().all(|value| value.is_finite())
            && self.right > self.left && self.top > self.bottom
    }
    pub(crate) fn contains(self, other: Self) -> bool {
        other.left >= self.left && other.bottom >= self.bottom && other.right <= self.right && other.top <= self.top
    }
    pub fn validate_within(self, visible: Self) -> Result<(), String> {
        if !self.valid() || self.right - self.left < 1.0 || self.top - self.bottom < 1.0 {
            return Err("Keep at least one PDF point of width and height when cropping.".into());
        }
        if !visible.valid() || !visible.contains(self) { return Err("The crop must stay within the page's current visible area.".into()); }
        Ok(())
    }
    fn object(self) -> Object {
        Object::Array([self.left, self.bottom, self.right, self.top].into_iter().map(Object::Real).collect())
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PageEdit {
    Rotate { pages: Vec<usize>, clockwise: bool },
    Delete { pages: Vec<usize> },
    Move { from: usize, to: usize },
    /// Gathers `pages` (ascending, no duplicates) in their current order at the boundary `before` (0 to the page
    /// count, counted in the order before the move), as one history step.
    MovePages { pages: Vec<usize>, before: usize },
    #[serde(skip_deserializing)]
    Crop { page: usize, crop: CropBox },
    #[serde(skip_deserializing)]
    CropMany { crops: Vec<(usize, CropBox)> },
    #[serde(skip_deserializing)]
    ResetCropMany { pages: Vec<usize> },
    Undo,
    Redo,
}

/// The service clock as a PDF date (SM7 S14): never supplied by the UI, and checked before anything is added.
fn service_date() -> Result<String, String> {
    let now = crate::comments::pdf_date_now();
    if crate::comments::valid_pdf_date(&now) { Ok(now) } else { Err("The system clock gave an invalid date. Nothing was changed.".into()) }
}

pub(crate) fn source_text_extraction_permission(document: &Document) -> Result<(), String> {
    let permissions = if let Some(state) = document.encryption_state.as_ref() {
        state.permissions()
    } else if document.is_encrypted() {
        let bits = document.get_encrypted()
            .and_then(|dictionary| dictionary.get(b"P"))
            .and_then(Object::as_i64)
            .map_err(|_| "The PDF extraction permission could not be verified.")?;
        lopdf::Permissions::from_bits_truncate(bits as u64)
    } else {
        return Ok(());
    };
    if permissions.contains(lopdf::Permissions::COPYABLE) {
        Ok(())
    } else {
        Err("This PDF does not allow text and graphics extraction.".into())
    }
}

/// A document's immutable source bytes. Cloning shares the one buffer, so the in-process PDFium document can
/// read the same allocation the session holds instead of keeping a second copy of every open PDF.
#[derive(Clone, PartialEq, Eq)]
pub struct SourceBytes(std::sync::Arc<Vec<u8>>);
impl From<Vec<u8>> for SourceBytes { fn from(bytes: Vec<u8>) -> Self { Self(std::sync::Arc::new(bytes)) } }
impl std::ops::Deref for SourceBytes { type Target = [u8]; fn deref(&self) -> &[u8] { &self.0 } }
impl AsRef<[u8]> for SourceBytes { fn as_ref(&self) -> &[u8] { &self.0 } }
impl std::fmt::Debug for SourceBytes { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("SourceBytes").field("len", &self.0.len()).finish() } }
impl PartialEq<Vec<u8>> for SourceBytes { fn eq(&self, other: &Vec<u8>) -> bool { self.0.as_slice() == other.as_slice() } }
impl PartialEq<SourceBytes> for Vec<u8> { fn eq(&self, other: &SourceBytes) -> bool { self.as_slice() == other.0.as_slice() } }
impl PartialEq<[u8]> for SourceBytes { fn eq(&self, other: &[u8]) -> bool { self.0.as_slice() == other } }
impl PartialEq<&[u8]> for SourceBytes { fn eq(&self, other: &&[u8]) -> bool { self.0.as_slice() == *other } }
impl<const N: usize> PartialEq<[u8; N]> for SourceBytes { fn eq(&self, other: &[u8; N]) -> bool { self.0.as_slice() == other.as_slice() } }
impl<const N: usize> PartialEq<&[u8; N]> for SourceBytes { fn eq(&self, other: &&[u8; N]) -> bool { self.0.as_slice() == other.as_slice() } }

pub struct EditSession {
    pub source: SourceBytes,
    source_page_count: usize,
    pub plan: Vec<PageSpec>,
    undo: VecDeque<Vec<PageSpec>>,
    redo: VecDeque<Vec<PageSpec>>,
    history_bytes: usize,
    history_budget: usize,
    saved: Vec<PageSpec>,
    pub revision: u64,
    source_notes: Vec<Vec<crate::comments::Note>>,
    /// The app's own saved drawings in the source (SM7 D6), by source page.
    source_drawings: Vec<Vec<crate::comments::AppDrawing>>,
    /// The app's own saved shapes in the source (SM7 delete-after-reopen R6), by source page.
    source_shapes: Vec<Vec<crate::annotation_shape_plan::AppShape>>,
    source_text_boxes: Vec<Vec<crate::annotation_freetext_plan::AppTextBox>>,
    comments_reason: Option<String>,
    load_error: Option<String>,
    /// Read-only survey of the source's annotations other than the app's editable ones, by source page.
    view_only: Option<crate::annotations::Survey>,
    /// The source has accessibility tags, which new comments are not added to.
    tagged: bool,
    text_extraction_permission: Result<(), String>,
    next_note: u64,
    pub outline: crate::outline_edit::OutlineEdits,
    pub labels: crate::page_label_edit::LabelEdits,
    /// The revision that the last full copy holds.
    overlay_copied: Option<u64>,
    /// The revision that this session's recovery record holds.
    pub(crate) recorded: Option<u64>,
    /// Whether the source names a page by number in any local destination; scanned once per session.
    page_numbers: std::sync::OnceLock<bool>,
    /// Size of the file as opened from disk; `source` is the decrypted copy once the owner password lifted the security.
    original_size: usize,
    owner_unlocked: bool,
    pub(crate) attachments: crate::attachments::SessionAttachments,
    /// What placing and previewing marks need not read again. Saving reads everything again.
    fill_pages: std::sync::Mutex<crate::fill_write::KnownPages>,
    fill_reason: std::sync::OnceLock<Option<String>>,
    /// The document that the last placement wrote and serialized, until its preview takes it.
    placed: std::sync::Mutex<Option<Placed>>,
}
/// Draft wording, for Joshua to confirm.
pub(crate) const MARKS_JOB_REFUSAL: &str = "Save a copy first, then OCR that copy: this OCR job keeps page images on this PC while it runs, and they would show the text, marks or signatures you added.";
/// A serialized copy with exactly `plan`'s annotations and marks, made at `revision`.
struct Placed { revision: u64, plan: Vec<PageSpec>, bytes: Vec<u8> }
/// Locks a value that is changed in one step, so one left by a panic is still whole.
fn locked<T>(value: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> { value.lock().unwrap_or_else(std::sync::PoisonError::into_inner) }

#[cfg(test)]
thread_local! { static LOADED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
/// How often this thread has loaded a session's source.
#[cfg(test)]
pub(crate) fn pages_loaded() -> usize { LOADED.with(std::cell::Cell::get) }

pub(crate) struct EditSessionSnapshot {
    plan: Vec<PageSpec>, undo: VecDeque<Vec<PageSpec>>, redo: VecDeque<Vec<PageSpec>>,
    history_bytes: usize, saved: Vec<PageSpec>, revision: u64, next_note: u64,
    outline: crate::outline_edit::OutlineEdits, labels: crate::page_label_edit::LabelEdits, recorded: Option<u64>,
}

impl EditSession {
    pub(crate) fn snapshot(&self) -> EditSessionSnapshot {
        EditSessionSnapshot { plan: self.plan.clone(), undo: self.undo.clone(), redo: self.redo.clone(), history_bytes: self.history_bytes, saved: self.saved.clone(), revision: self.revision, next_note: self.next_note, outline: self.outline.clone(), labels: self.labels.clone(), recorded: self.recorded }
    }
    pub(crate) fn restore(&mut self, snapshot: EditSessionSnapshot) {
        self.plan = snapshot.plan; self.undo = snapshot.undo; self.redo = snapshot.redo;
        self.history_bytes = snapshot.history_bytes; self.saved = snapshot.saved;
        self.revision = snapshot.revision; self.next_note = snapshot.next_note;
        self.outline = snapshot.outline; self.labels = snapshot.labels; self.recorded = snapshot.recorded;
        locked(&self.placed).take();
    }
    /// For tests. The app parses first, so that a limit is an error there and not a view-only tab.
    #[cfg(test)]
    pub fn new(source: impl Into<SourceBytes>, count: usize) -> Self {
        let source = source.into();
        let parsed = crate::pdf_load::load_admitted(&source).map_err(|error| error.to_string());
        Self::opened(source, parsed, count, None)
    }
    /// A session for a source already parsed by `pdf_load::load_for_open`, so an open parses it once.
    pub(crate) fn opened(source: impl Into<SourceBytes>, parsed: Result<Document, String>, count: usize, password: Option<&str>) -> Self {
        let source = source.into();
        let owner_access = parsed.as_ref().ok().is_some_and(|document| password.is_some_and(|password| document.authenticate_owner_password(password).is_ok()));
        let text_extraction_permission = if owner_access {
            Ok(())
        } else if parsed.as_ref().is_err_and(|error| crate::faithful_load::is_view_only(error)) {
            crate::xref_resolve::refused_source_permission(&source)
        } else {
            parsed.as_ref().map_err(|error| {
                let unread = if error == crate::pdf_load::UNREADABLE_SECURITY { "security settings" } else { "structure" };
                format!("The permission to copy text could not be checked, because this PDF's {unread} could not be read.")
            }).and_then(|document| source_text_extraction_permission(document))
        };
        let load_error = parsed.as_ref().err().cloned();
        let imported = parsed.as_ref().map_err(Clone::clone).and_then(crate::comments::read_owned);
        let (owned, comments_reason) = match imported {
            Ok(owned) if owned.notes.len() == count => (owned, None),
            Ok(_) => (crate::comments::Owned::none(count), Some("The PDF engines disagree about the page count.".into())),
            Err(reason) => (crate::comments::Owned::none(count), Some(reason)),
        };
        let app_objects = owned.app.keys().copied().collect();
        // Every annotation that is not the app's own editable one is listed read-only (all of them when
        // commenting is refused); the survey must see the same pages.
        let mut view_only = parsed.as_ref().ok().map(|document| crate::annotations::survey(document, &app_objects)).filter(|survey| survey.pages.len() == count);
        for shape in view_only.iter_mut().flat_map(|survey| survey.pages.iter_mut().flatten()).filter_map(|entry| entry.shape.as_mut().or(entry.text_box.as_mut().map(|text_box| &mut text_box.base))) {
            shape.held = shape.object.is_some_and(|object| owned.held.contains(&object.object_id()));
        }
        let crate::comments::Owned { notes: source_notes, drawings: source_drawings, shapes: source_shapes, text_boxes: source_text_boxes, max_number, .. } = owned;
        let next_note = source_notes.iter().flatten().filter_map(|note| crate::comments::number(&note.id).ok()).max().unwrap_or(0).max(max_number).saturating_add(1);
        let plan: Vec<_> = (0..count).map(|source| PageSpec { source, turns: 0, crop: None, notes: source_notes[source].clone(), drawings: source_drawings[source].clone(), shapes: source_shapes[source].clone(), shape_patches: Vec::new(), text_boxes: source_text_boxes[source].clone(), text_patches: Vec::new(), fills: Vec::new() }).collect();
        let original_size = source.len();
        let tagged = parsed.as_ref().is_ok_and(crate::structure_guard::is_tagged);
        Self { source, source_page_count: count, saved: plan.clone(), plan, undo: VecDeque::new(), redo: VecDeque::new(), history_bytes: 0, history_budget: HISTORY_BUDGET, revision: 0, source_notes, source_drawings, source_shapes, source_text_boxes, comments_reason, load_error, view_only, tagged, text_extraction_permission, next_note, outline: Default::default(), labels: Default::default(), overlay_copied: None, recorded: None, page_numbers: Default::default(), original_size, owner_unlocked: false, attachments: Default::default(), fill_pages: Default::default(), fill_reason: Default::default(), placed: Default::default() }
    }
    /// Marks a session built from the decrypted copy a correct owner password produced. Its `source` no longer matches the file on disk.
    pub(crate) fn mark_owner_unlocked(&mut self, original_size: usize) { self.original_size = original_size; self.owner_unlocked = true; }
    pub(crate) fn owner_unlocked(&self) -> bool { self.owner_unlocked }
    /// OCR rasterizes pages into a work folder in the temp directory (and large OCR journals them in app data), which would put
    /// the decrypted pages on disk without the user choosing a destination. An unlocked copy saved by the user is an ordinary file.
    pub(crate) fn unlocked_job_guard(&self) -> Result<(), String> {
        if self.owner_unlocked { Err("Save an unlocked copy first, then OCR that copy: OCR of a document unlocked with the owner password would write its pages to temporary storage.".into()) } else { Ok(()) }
    }
    /// The large OCR job keeps page images in a work folder in app data that outlives the app. They would show unsaved
    /// marks and signatures, which are otherwise kept only encrypted (SM7 F1). A saved copy is an ordinary file.
    pub(crate) fn marks_job_guard(&self) -> Result<(), String> {
        if crate::fill_write::has_items(&self.plan) { Err(MARKS_JOB_REFUSAL.into()) } else { Ok(()) }
    }
    pub(crate) fn original_size(&self) -> usize { self.original_size }
    pub fn dirty(&self) -> bool { self.plan != self.saved }
    /// Unsaved page edits, bookmark edits or page-label edits. The last two are not part of the page plan.
    pub fn unsaved(&self) -> bool { self.dirty() || self.outline.changed() || self.labels.changed() }
    /// `document` must be the parsed source (before any copy is built from it); the answer is cached.
    fn source_has_page_numbers(&self, document: &Document) -> bool {
        *self.page_numbers.get_or_init(|| crate::named_dests::page_number_destination_left(document, self.source_page_count))
    }
    /// Records that a full copy with the current bookmark and label edits was written. A copy leaves out a bookmark whose page
    /// is deleted, while Undo here would bring it back, so with such a bookmark nothing is recorded.
    pub fn mark_overlay_copied(&mut self) {
        let pages = self.plan.iter().map(|page| page.source).collect::<HashSet<_>>();
        let complete = self.outline.pending().is_none_or(|entries| entries.iter().filter_map(|entry| entry.source_page).all(|page| pages.contains(&page)));
        if complete { self.overlay_copied = Some(self.revision); }
    }
    /// Bookmark or label edits that a crash would lose: neither the recovery record nor a copy holds them. A later page edit counts as a change, because the
    /// copy may lack a bookmark whose page was deleted then.
    pub fn overlay_at_risk(&self) -> bool { self.overlay_pending() && ![self.overlay_copied, self.recorded].contains(&Some(self.revision)) }
    pub fn overlay_pending(&self) -> bool { self.outline.changed() || self.labels.changed() }
    /// Copies built from the source bytes cannot carry bookmark or page-label overlay edits, so they refuse while any are pending.
    pub fn overlay_guard(&self) -> Result<(), String> {
        if self.overlay_pending() { Err("Save a copy with your bookmark and page-label edits first, or discard them.".into()) } else { Ok(()) }
    }
    /// `Err` when a limit, such as too little memory just now, stopped the load; that is not remembered.
    pub(crate) fn load_labels(&mut self) -> Result<(), String> {
        if self.labels.loaded() { return Ok(()); }
        let count = self.source_page_count;
        let result = self.supported_source()?.and_then(|document| crate::page_labels::read_ranges(&document, count));
        self.labels.load(result, count);
        Ok(())
    }
    pub fn label_view(&mut self) -> crate::page_label_edit::EditView {
        let limit = self.load_labels().err();
        let mut view = self.labels.view(&self.plan);
        if limit.is_some() { view.reason = limit; }
        view
    }
    pub fn label_edit(&mut self, version: u64, op: crate::page_label_edit::LabelOp) -> Result<crate::page_label_edit::EditView, String> {
        self.load_labels()?;
        self.labels.apply(version, op, &self.plan)?;
        if self.labels.version() != version { self.revision += 1; }
        Ok(self.labels.view(&self.plan))
    }
    /// As `load_labels`.
    pub(crate) fn load_outline(&mut self) -> Result<(), String> {
        if self.outline.loaded() { return Ok(()); }
        let result = self.supported_source()?.and_then(|document| {
            let entries = crate::outline_edit::read(&document)?;
            crate::outline_edit::check_copies(&document, &entries)?;
            Ok(entries)
        });
        self.outline.load(result);
        Ok(())
    }
    pub fn bookmark_view(&mut self) -> crate::outline_edit::EditView {
        let limit = self.load_outline().err();
        let mut view = self.outline.view(&self.plan);
        if limit.is_some() { view.reason = limit; }
        view
    }
    pub fn bookmark_edit(&mut self, version: u64, op: crate::outline_edit::BookmarkOp) -> Result<crate::outline_edit::EditView, String> {
        self.load_outline()?;
        self.outline.apply(version, op, &self.plan)?;
        if self.outline.version() != version { self.revision += 1; }
        Ok(self.outline.view(&self.plan))
    }
    pub fn can_undo(&self) -> bool { !self.undo.is_empty() }
    pub fn can_redo(&self) -> bool { !self.redo.is_empty() }
    pub fn mark_saved(&mut self) { self.saved = self.plan.clone(); }
    /// The IDs of the notes, drawings, shapes and text boxes this build owns on source page `page`; none when it cannot read them.
    pub(crate) fn saved_ids(&self, page: usize) -> impl Iterator<Item = &str> {
        self.source_notes.get(page).into_iter().flatten().map(|note| note.id.as_str())
            .chain(self.source_drawings.get(page).into_iter().flatten().map(|drawing| drawing.id.as_str()))
            .chain(self.source_shapes.get(page).into_iter().flatten().map(|shape| shape.id.as_str()))
            .chain(self.source_text_boxes.get(page).into_iter().flatten().map(|text_box| text_box.id.as_str()))
    }
    pub fn comments_reason(&self) -> Option<&str> { self.comments_reason.as_deref() }
    /// Why the whole PDF is open for viewing only: it did not load for editing.
    pub(crate) fn view_only_reason(&self) -> Option<&str> { self.load_error.as_deref() }
    pub(crate) fn tagged(&self) -> bool { self.tagged }
    pub fn view_only_annotations(&self) -> Option<&crate::annotations::Survey> { self.view_only.as_ref() }
    pub fn text_extraction_permission(&self) -> Result<(), String> { self.text_extraction_permission.clone() }
    /// For output built from page pixels (page images, OCR, redaction). It copies no source object, so the object-number
    /// ceiling does not apply.
    pub fn page_image_export_guard(&self) -> Result<(), String> { check_supported(&self.load_checked()?, false, false) }
    /// For image and text replacement, which write a copy of the source.
    pub fn source_copy_guard(&self) -> Result<(), String> { check_supported(&self.load_source()?, false, false) }
    pub fn proposed_comment(&self, page: Option<(usize, CropBox)>, note_id: Option<&str>, contents: Option<&str>) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let mut next = self.plan.clone();
        match (page, note_id, contents) {
            (Some((page, rect)), None, Some(contents)) => {
                crate::comments::validate_text(contents)?;
                if self.next_note == u64::MAX { return Err("This document has exhausted its note IDs.".into()); }
                let spec = next.get_mut(page).ok_or("Page is out of range")?;
                let page_id = *document.get_pages().values().nth(spec.source).ok_or("Source page mapping is invalid.")?;
                rect.validate_within(spec.crop.unwrap_or(visible_box(&document, page_id)?))?;
                let now = crate::comments::pdf_date_now();
                spec.notes.push(crate::comments::Note { quads: None, id: self.fresh_id()?, rect, contents: contents.to_owned(), kind: crate::comments::AnnotationKind::Note, created: Some(now.clone()), modified: Some(now) });
            }
            (None, Some(id), contents) => {
                let (page, position) = next.iter().enumerate().find_map(|(page, spec)| spec.notes.iter().position(|note| note.id == id).map(|position| (page, position))).ok_or("The note no longer exists. Refresh comments.")?;
                if next[page].notes[position].kind != crate::comments::AnnotationKind::Note { return Err("Choose the Area highlight editor for this annotation.".into()); }
                match contents {
                    Some(contents) => {
                        crate::comments::validate_text(contents)?;
                        // Only a real change touches /M, so an unchanged save stays a no-op.
                        let note = &mut next[page].notes[position];
                        if note.contents != contents { note.contents = contents.to_owned(); note.modified = Some(crate::comments::pdf_date_now()); }
                    }
                    None => { next[page].notes.remove(position); }
                }
            }
            _ => return Err("Invalid comment operation.".into()),
        }
        crate::comments::validate_plan(&next)?; Ok(next)
    }
    pub fn proposed_highlight(&self, page: Option<(usize, CropBox)>, annotation_id: Option<&str>, contents: Option<&str>, delete: bool) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let mut next = self.plan.clone();
        match (page, annotation_id, delete) {
            (Some((page, rect)), None, false) => {
                let contents = crate::comments::highlight_contents(contents)?;
                if self.next_note == u64::MAX { return Err("This document has exhausted its annotation IDs.".into()); }
                let spec = next.get_mut(page).ok_or("Page is out of range")?;
                let page_id = *document.get_pages().values().nth(spec.source).ok_or("Source page mapping is invalid.")?;
                rect.validate_within(spec.crop.unwrap_or(visible_box(&document, page_id)?))?;
                let now = crate::comments::pdf_date_now();
                spec.notes.push(crate::comments::Note { quads: None, id: self.fresh_id()?, rect, contents, kind: crate::comments::AnnotationKind::Highlight, created: Some(now.clone()), modified: Some(now) });
            }
            (None, Some(id), delete) => {
                let (page, position) = next.iter().enumerate().find_map(|(page, spec)| spec.notes.iter().position(|note| note.id == id).map(|position| (page, position))).ok_or("The highlight no longer exists. Refresh annotations.")?;
                if next[page].notes[position].kind != crate::comments::AnnotationKind::Highlight { return Err("Choose the Comment editor for this annotation.".into()); }
                if delete { next[page].notes.remove(position); } else {
                    let contents = crate::comments::highlight_contents(contents)?;
                    let note = &mut next[page].notes[position];
                    if note.contents != contents { note.contents = contents; note.modified = Some(crate::comments::pdf_date_now()); }
                }
            }
            _ => return Err("Invalid Area highlight operation.".into()),
        }
        crate::comments::validate_plan(&next)?; Ok(next)
    }
    pub fn proposed_text_highlight(&self, page: usize, quads: Vec<CropBox>, contents: Option<&str>) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        if self.next_note == u64::MAX { return Err("This document has exhausted its annotation IDs.".into()); }
        let bounds = crate::comments::highlight_union(&quads)?;
        let mut next = self.plan.clone();
        let spec = next.get_mut(page).ok_or("Page is out of range")?;
        let page_id = *document.get_pages().values().nth(spec.source).ok_or("Source page mapping is invalid.")?;
        let visible = spec.crop.unwrap_or(visible_box(&document, page_id)?);
        if bounds.left < visible.left || bounds.bottom < visible.bottom || bounds.right > visible.right || bounds.top > visible.top { return Err("The selected text is outside the current visible page.".into()); }
        let now = crate::comments::pdf_date_now();
        spec.notes.push(crate::comments::Note { id: self.fresh_id()?, rect: bounds, contents: crate::comments::highlight_contents(contents)?, kind: crate::comments::AnnotationKind::Highlight, quads: Some(quads), created: Some(now.clone()), modified: Some(now) });
        crate::comments::validate_plan(&next)?; Ok(next)
    }
    /// The plan with one new app drawing on `page` (P2-7b, SM7 B1-B4). `ink` is already in source space (the
    /// caller maps it through the page frame and refuses off-page points); this checks it again with
    /// `validate_ink`, gives it a fresh UUID and one service date for both `created` and `modified`, and runs
    /// `validate_plan`, so the 1,000-object and 2,097,152-point caps hold. Refused while commenting is
    /// unavailable (C6).
    pub fn proposed_drawing(&self, page: usize, ink: crate::comments::Ink) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        crate::comments::validate_ink(&ink)?;
        let mut next = self.plan.clone();
        let spec = next.get_mut(page).ok_or("Page is out of range")?;
        let now = crate::comments::pdf_date_now();
        if !crate::comments::valid_pdf_date(&now) { return Err("The system clock gave an invalid date. Nothing was changed.".into()); }
        spec.drawings.push(crate::comments::AppDrawing { id: self.fresh_id()?, ink, created: now.clone(), modified: now });
        crate::comments::validate_plan(&next)?; Ok(next)
    }
    /// The plan without the app drawing whose UUID is `id` (SM7 B6). Only drawings in the plan are addressable:
    /// a note's ID or another app's `/NM` is not found and refuses. Refused while commenting is unavailable (C6).
    pub fn proposed_drawing_delete(&self, id: &str) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let mut next = self.plan.clone();
        let (page, position) = self.find_drawing(id)?;
        next[page].drawings.remove(position);
        crate::comments::validate_plan(&next)?; Ok(next)
    }
    fn find_drawing(&self, id: &str) -> Result<(usize, usize), String> {
        self.plan.iter().enumerate()
            .find_map(|(page, spec)| spec.drawings.iter().position(|drawing| drawing.id == id).map(|position| (page, position)))
            .ok_or_else(|| "The drawing no longer exists. Refresh annotations.".into())
    }
    /// The plan page holding the app drawing `id`, so the caller can map a displayed move through that page's frame.
    pub fn drawing_page(&self, id: &str) -> Result<usize, String> { self.find_drawing(id).map(|(page, _)| page) }
    /// The plan with the app drawing `id` changed by `change` (move or restyle, SM7 B10). The ID and `created` are
    /// kept and `modified` is a new service date; an unchanged result is a no-op that returns the current plan.
    /// The new ink passes `validate_ink` and the plan `validate_plan` again. Refused while commenting is
    /// unavailable (C6).
    pub fn proposed_drawing_change(&self, id: &str, change: impl FnOnce(&crate::comments::Ink) -> Result<crate::comments::Ink, String>) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let (page, position) = self.find_drawing(id)?;
        let current = &self.plan[page].drawings[position];
        let ink = change(&current.ink)?;
        if ink == current.ink { return Ok(self.plan.clone()); }
        crate::comments::validate_ink(&ink)?;
        let now = crate::comments::pdf_date_now();
        if !crate::comments::valid_pdf_date(&now) { return Err("The system clock gave an invalid date. Nothing was changed.".into()); }
        let mut next = self.plan.clone();
        let drawing = &mut next[page].drawings[position];
        drawing.ink = ink; drawing.modified = now;
        crate::comments::validate_plan(&next)?; Ok(next)
    }
    /// The plan with one new app shape on `page` (P2-10 8b, SM7 S14 to S16). `shape` is already in source space
    /// with its fitted `/Rect` (the caller maps it through the page frame); it gets a fresh UUID and one service
    /// date for `created` and `modified`, and `validate_plan` checks it (a stroke or fill, an opacity above 0) and
    /// the shared caps. Refused while commenting is unavailable (C6).
    pub fn proposed_shape(&self, page: usize, shape: crate::annotation_shapes::Shape) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let mut next = self.plan.clone();
        let spec = next.get_mut(page).ok_or("Page is out of range")?;
        let now = service_date()?;
        spec.shapes.push(crate::annotation_shape_plan::AppShape { id: self.fresh_id()?, shape, created: now.clone(), modified: now });
        crate::comments::validate_plan(&next)?; self.check_shape_removal(&next)?; Ok(next)
    }
    fn find_shape(&self, id: &str) -> Result<(usize, usize), String> {
        self.plan.iter().enumerate()
            .find_map(|(page, spec)| spec.shapes.iter().position(|shape| shape.id == id).map(|position| (page, position)))
            .ok_or_else(|| "The shape no longer exists. Refresh annotations.".into())
    }
    /// The plan page holding the app shape `id`, so the caller can map new geometry through that page's frame.
    pub fn shape_page(&self, id: &str) -> Result<usize, String> { self.find_shape(id).map(|(page, _)| page) }
    /// The plan with the app shape `id` replaced by `shape` (a move or restyle, also of a saved shape). The
    /// ID and `created` are kept and `modified` is a new service date; an unchanged shape is a no-op that returns the
    /// current plan. Only shapes in the plan are addressable, by UUID (S4 of the ruling's §4). Refused while
    /// commenting is unavailable (C6).
    pub fn proposed_shape_update(&self, id: &str, shape: crate::annotation_shapes::Shape) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let (page, position) = self.find_shape(id)?;
        if self.plan[page].shapes[position].shape == shape { return Ok(self.plan.clone()); }
        let now = service_date()?;
        let mut next = self.plan.clone();
        let current = &mut next[page].shapes[position];
        current.shape = shape; current.modified = now;
        crate::comments::validate_plan(&next)?; self.check_shape_removal(&next)?; Ok(next)
    }
    /// The plan without the app shape `id`. By UUID only: an object id or another app's `/NM` is never resolved, so
    /// no command deletes another app's annotation (the ruling's §4). Refused while commenting is unavailable (C6).
    pub fn proposed_shape_delete(&self, id: &str) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let (page, position) = self.find_shape(id)?;
        let mut next = self.plan.clone();
        next[page].shapes.remove(position);
        crate::comments::validate_plan(&next)?; self.check_shape_removal(&next)?; Ok(next)
    }
    /// The plan with `change` merged into the net patch for another app's shape `object` on plan page `page` (S2, S6,
    /// S11, S12). The object is resolved again on a fresh copy of the source: it must be listed on that page, be
    /// addressable and pass the strict read, and a restyle must pass `style_refusal`. The net patch (the current one
    /// plus this change, style values equal to the original dropped) is replayed from scratch on that copy, in the
    /// writer's order; a patch left with nothing to change is removed. The same change again is a no-op that keeps
    /// the current plan. Refused while commenting is unavailable (C6).
    pub fn proposed_shape_patch(&self, page: usize, object: lopdf::ObjectId, change: crate::annotation_shape_plan::PatchChange) -> Result<Vec<PageSpec>, String> {
        use crate::annotation_shape_plan::{net_patch, replay, same_change, target, PatchChange, PatchTargets};
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let mut document = self.load_source()?;
        let owned = crate::comments::read_owned(&document)?;
        let spec = self.plan.get(page).ok_or("Page is out of range")?;
        let page_id = *document.get_pages().values().nth(spec.source).ok_or("Source page mapping is invalid.")?;
        let targets = PatchTargets::of(&document, &owned);
        let original = target(&document, page_id, object, &targets)?;
        if let PatchChange::Style(_) = change {
            let Some(lopdf::Object::Dictionary(annotation)) = document.objects.get(&object) else { return Err("This shape is not a plain annotation object in the document.".into()) };
            if let Some(reason) = crate::annotation_shape_patch::shape_lock_refusal(&document, annotation, true) { return Err(reason.into()); }
            if let Some(reason) = crate::annotation_shape_patch::style_refusal(&document, annotation, &original)? { return Err(format!("{reason} Its colours and width stay as they are.")); }
            if let Some(reason) = targets.look_refusal(&document, annotation) { return Err(reason.into()); }
        }
        let position = spec.shape_patches.iter().position(|patch| patch.object == object);
        let current = position.map(|position| &spec.shape_patches[position]);
        let now = service_date()?;
        let patch = net_patch(current, object, &original.shape, &change, &now)?;
        if let (Some(current), Some(patch)) = (current, &patch) { if same_change(current, patch) { return Ok(self.plan.clone()); } }
        if current.is_none() && patch.is_none() { return Ok(self.plan.clone()); }
        if let Some(patch) = &patch { replay(&mut document, page_id, patch, &targets)?; }
        let mut next = self.plan.clone();
        let patches = &mut next[page].shape_patches;
        if let Some(position) = position { patches.remove(position); }
        if let Some(patch) = patch { let at = patches.partition_point(|other| other.object < patch.object); patches.insert(at, patch); }
        crate::comments::validate_plan(&next)?; self.check_shape_removal(&next)?; Ok(next)
    }
    /// The plan with one new app text box on `page`. `freetext` is already in source space (the caller maps it through
    /// the page frame); it gets a fresh UUID and one service date for `created` and `modified`, and `validate_plan`
    /// checks it and the shared caps. Refused while commenting is unavailable (W9).
    pub fn proposed_text_box(&self, page: usize, freetext: crate::annotation_freetext::FreeText) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let mut next = self.plan.clone();
        let spec = next.get_mut(page).ok_or("Page is out of range")?;
        let now = service_date()?;
        spec.text_boxes.push(crate::annotation_freetext_plan::AppTextBox { id: self.fresh_id()?, freetext, created: now.clone(), modified: now });
        crate::comments::validate_plan(&next)?; self.check_shape_removal(&next)?; Ok(next)
    }
    fn find_text_box(&self, id: &str) -> Result<(usize, usize), String> {
        self.plan.iter().enumerate()
            .find_map(|(page, spec)| spec.text_boxes.iter().position(|text_box| text_box.id == id).map(|position| (page, position)))
            .ok_or_else(|| "The text box no longer exists. Refresh annotations.".into())
    }
    /// The app text box `id` and the plan page that holds it, so the caller can map new geometry through that page's
    /// frame.
    pub fn text_box(&self, id: &str) -> Result<(usize, &crate::annotation_freetext::FreeText), String> { self.find_text_box(id).map(|(page, position)| (page, &self.plan[page].text_boxes[position].freetext)) }
    /// The plan with the app text box `id` replaced by `freetext`. The ID and `created` are kept and `modified` is a
    /// new service date; an unchanged box is a no-op that returns the current plan. Only the app's own
    /// boxes are addressable, by UUID (W12). Refused while commenting is unavailable.
    pub fn proposed_text_box_update(&self, id: &str, freetext: crate::annotation_freetext::FreeText) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let (page, position) = self.find_text_box(id)?;
        if self.plan[page].text_boxes[position].freetext == freetext { return Ok(self.plan.clone()); }
        let now = service_date()?;
        let mut next = self.plan.clone();
        let current = &mut next[page].text_boxes[position];
        current.freetext = freetext; current.modified = now;
        crate::comments::validate_plan(&next)?; self.check_shape_removal(&next)?; Ok(next)
    }
    /// The plan without the app text box `id`: one made in this session or saved by the app and unchanged since
    /// (W12), never another app's. Refused while commenting is unavailable.
    pub fn proposed_text_box_delete(&self, id: &str) -> Result<Vec<PageSpec>, String> {
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?; crate::comments::read(&document)?;
        let (page, position) = self.find_text_box(id)?;
        let mut next = self.plan.clone();
        next[page].text_boxes.remove(position);
        crate::comments::validate_plan(&next)?; self.check_shape_removal(&next)?; Ok(next)
    }
    /// The plan with `change` merged into the net patch for another app's text box `object` on plan page `page`, and for
    /// a text or colour change whether the text is then cut by its box (W20). The object is resolved again on a fresh
    /// copy of the source and the net patch is replayed there from scratch, as the writer does (W2). The same change
    /// again, or one that leaves nothing changed, keeps or removes the patch. Refused while commenting is unavailable.
    pub fn proposed_text_box_patch(&self, page: usize, object: lopdf::ObjectId, change: crate::annotation_freetext_plan::TextBoxChange) -> Result<(Vec<PageSpec>, Option<bool>), String> {
        use crate::annotation_freetext_plan::{net_patch, overflows, patched, replay, same_change, target, TextBoxChange};
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let mut document = self.load_source()?;
        let owned = crate::comments::read_owned(&document)?;
        let spec = self.plan.get(page).ok_or("Page is out of range")?;
        let page_id = *document.get_pages().values().nth(spec.source).ok_or("Source page mapping is invalid.")?;
        let targets = crate::annotation_shape_plan::PatchTargets::of(&document, &owned);
        let position = spec.text_patches.iter().position(|patch| patch.object == object);
        let current = position.map(|position| &spec.text_patches[position]);
        let now = service_date()?;
        let (annotation, original) = target(&document, page_id, object, &targets)?;
        let patch = net_patch(&document, current, object, annotation, &original, &change, &now)?;
        let overflow = match (&change, &original.edit) { (TextBoxChange::Edit { .. }, Ok(freetext)) => Some(overflows(&patched(freetext, patch.as_ref()))?), _ => None };
        if let (Some(current), Some(patch)) = (current, &patch) { if same_change(current, patch) { return Ok((self.plan.clone(), overflow)); } }
        if current.is_none() && patch.is_none() { return Ok((self.plan.clone(), overflow)); }
        if let Some(patch) = &patch { replay(&mut document, page_id, patch, &targets)?; }
        let mut next = self.plan.clone();
        let patches = &mut next[page].text_patches;
        if let Some(position) = position { patches.remove(position); }
        if let Some(patch) = patch { let at = patches.partition_point(|other| other.object < patch.object); patches.insert(at, patch); }
        crate::comments::validate_plan(&next)?; self.check_shape_removal(&next)?; Ok((next, overflow))
    }
    /// Another app's text box as the plan now has it, for the editor to open: its values with the current patch applied.
    /// Refused with the reason when the app can only move the box, or not change it at all.
    pub fn other_text_box(&self, page: usize, object: lopdf::ObjectId) -> Result<crate::annotation_freetext::FreeText, String> {
        use crate::annotation_freetext_plan::{patch_for, patched, target};
        if let Some(reason) = &self.comments_reason { return Err(reason.clone()); }
        let document = self.load_source()?;
        let owned = crate::comments::read_owned(&document)?;
        let spec = self.plan.get(page).ok_or("Page is out of range")?;
        let page_id = *document.get_pages().values().nth(spec.source).ok_or("Source page mapping is invalid.")?;
        let targets = crate::annotation_shape_plan::PatchTargets::of(&document, &owned);
        let (annotation, original) = target(&document, page_id, object, &targets)?;
        if let Some(reason) = crate::annotation_freetext_patch::freetext_lock_refusal(&document, annotation, true) { return Err(reason.into()); }
        let original = original.edit?;
        if let Some(reason) = targets.counts.redraw_refusal(&document, annotation) { return Err(reason.into()); }
        Ok(patched(&original, patch_for(&spec.text_patches, object)))
    }
    /// The plan with one new mark on `page`. `rect` is in source space, as `fill_items::place` gives it, and must be
    /// visible. The mark is written into a copy of the source first, so a file or page that cannot take it is refused
    /// here and not when saving. Unlike a comment this does not need `comments_reason` to be empty: forms can
    /// take marks.
    pub(crate) fn proposed_fill(&self, page: usize, rect: CropBox, turns: u8, colour: [f32; 3], kind: crate::fill_items::FillKind) -> Result<Vec<PageSpec>, String> {
        let mut next = self.plan.clone();
        let spec = next.get_mut(page).ok_or("Page is out of range")?;
        spec.fills.push(crate::fill_items::FillItem { id: self.fresh_id()?, rect, turns, colour, kind });
        self.check_fills(&next, Some((page, rect)))?; Ok(next)
    }
    /// The plan with the mark `id` changed by `change`; its ID stays. An unchanged mark keeps the current plan.
    pub(crate) fn proposed_fill_update(&self, id: &str, change: impl FnOnce(&mut crate::fill_items::FillItem)) -> Result<Vec<PageSpec>, String> {
        let (page, position) = self.find_fill(id)?;
        let mut next = self.plan.clone();
        let item = &mut next[page].fills[position];
        change(item); item.id = id.to_owned();
        if next == self.plan { return Ok(next); }
        let rect = next[page].fills[position].rect;
        self.check_fills(&next, (rect != self.plan[page].fills[position].rect).then_some((page, rect)))?; Ok(next)
    }
    pub(crate) fn proposed_fill_delete(&self, id: &str) -> Result<Vec<PageSpec>, String> {
        let (page, position) = self.find_fill(id)?;
        let mut next = self.plan.clone();
        next[page].fills.remove(position); Ok(next)
    }
    /// The mark `id` and the plan page that holds it.
    pub(crate) fn fill(&self, id: &str) -> Result<(usize, &crate::fill_items::FillItem), String> { self.find_fill(id).map(|(page, position)| (page, &self.plan[page].fills[position])) }
    /// Why no page of this PDF can take marks. The source does not change, so it is looked for once. A limit, such as
    /// too little memory just now, is not remembered, so asking again reads the source again.
    pub(crate) fn fill_reason(&self) -> Option<String> {
        if let Some(reason) = self.fill_reason.get() { return reason.clone(); }
        let reason = match self.supported_source() {
            Ok(document) => document.and_then(|document| crate::fill_write::refuse_document(&document)).err(),
            Err(limit) => return Some(limit),
        };
        self.fill_reason.get_or_init(|| reason).clone()
    }
    fn find_fill(&self, id: &str) -> Result<(usize, usize), String> {
        self.plan.iter().enumerate()
            .find_map(|(page, spec)| spec.fills.iter().position(|item| item.id == id).map(|position| (page, position)))
            .ok_or_else(|| "The mark no longer exists.".into())
    }
    /// Checks `plan` by making the document that shows it, which is kept for the preview. `placed` is a mark that was
    /// just placed or moved, which must lie on the visible page. Pages that took a mark before are not read again.
    fn check_fills(&self, plan: &[PageSpec], placed: Option<(usize, CropBox)>) -> Result<(), String> {
        locked(&self.placed).take();
        crate::fill_items::validate_plan(plan)?;
        let (document, numbers) = self.load_numbered()?;
        check_supported(&document, false, false)?;
        if let Some((page, rect)) = placed {
            let visible = match plan[page].crop { Some(crop) => crop, None => source_visible_box(&document, &plan[page])? };
            if !visible.contains(rect) { return Err("Place the mark on the visible part of the page.".into()); }
        }
        let bytes = self.preview(document, &numbers, plan)?;
        *locked(&self.placed) = Some(Placed { revision: self.revision, plan: plan.to_vec(), bytes });
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn fill_pages_for_test<T>(&self, work: impl FnOnce(&mut crate::fill_write::KnownPages) -> T) -> T { work(&mut locked(&self.fill_pages)) }
    /// Marks of the current plan the user should be told about before saving: hidden by a crop, or under a form field
    /// or annotation.
    pub(crate) fn fill_notices(&self) -> Result<Vec<crate::fill_write::FillNotice>, String> {
        if !crate::fill_write::has_items(&self.plan) { return Ok(Vec::new()); }
        let mut document = self.load_source()?;
        self.write_overlays(&mut document, &self.plan, true)?;
        let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
        crate::fill_write::notices(&document, &self.plan, &pages)
    }
    /// Writes the plan's annotations, then its marks. A plan with marks only leaves the annotation writer out: it
    /// refuses forms, page labels and article threads, which marks do not change. `known` leaves out reading pages that
    /// took a mark before; it is only for documents that are shown, never for one that is saved.
    fn write_overlays(&self, document: &mut Document, plan: &[PageSpec], known: bool) -> Result<(), String> {
        if self.notes_changed(plan) || !crate::fill_write::has_items(plan) { crate::comments::write(document, plan)?; }
        let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
        if known { locked(&self.fill_pages).write(document, plan, &pages) } else { crate::fill_write::write(document, plan, &pages) }
    }
    /// The bytes that show `plan`: every page of the source, with the plan's annotations and marks.
    fn preview(&self, mut document: Document, numbers: &crate::object_numbers::ObjectNumbers, plan: &[PageSpec]) -> Result<Vec<u8>, String> {
        self.write_overlays(&mut document, plan, true)?;
        crate::pdf_load::prune_unreachable(&mut document);
        crate::object_numbers::save(&mut document, numbers)
    }
    /// A new random annotation ID (`/NM`, UUID v4) used by none of the app's own notes in the source, the plan
    /// or the undo and redo history. Other apps' `/NM` values are not checked: a clash is astronomically
    /// unlikely (2^-122) and harmless, since IDs only address the app's own notes. At most 8 draws, then the edit
    /// is refused (SM7 L-2); a generator failure also refuses it (L-1).
    fn fresh_id(&self) -> Result<String, String> {
        let plans = || std::iter::once(&self.plan).chain(self.undo.iter()).chain(self.redo.iter()).flatten();
        let used = |id: &str| self.source_notes.iter().chain(plans().map(|spec| &spec.notes)).flatten().any(|note| note.id == id)
            || self.source_drawings.iter().flatten().chain(plans().flat_map(|spec| &spec.drawings)).any(|drawing| drawing.id == id)
            || self.source_shapes.iter().flatten().chain(plans().flat_map(|spec| &spec.shapes)).any(|shape| shape.id == id)
            || self.source_text_boxes.iter().flatten().chain(plans().flat_map(|spec| &spec.text_boxes)).any(|text_box| text_box.id == id)
            || plans().flat_map(|spec| &spec.fills).any(|item| item.id == id);
        for _ in 0..8 { let id = crate::comments::new_id()?; if !used(&id) { return Ok(id); } }
        Err("No unused annotation ID could be made. Nothing was changed.".into())
    }
    /// Whether `plan` changes the app's annotations: notes, drawings, shapes or text boxes (SM7 B7, D6, R6, W12), each
    /// compared with what the source holds on that page, or any patch, of which the source contributes none.
    fn notes_changed(&self, plan: &[PageSpec]) -> bool {
        plan.iter().any(|spec| self.source_notes.get(spec.source) != Some(&spec.notes) || self.source_drawings.get(spec.source) != Some(&spec.drawings) || self.source_shapes.get(spec.source) != Some(&spec.shapes) || self.source_text_boxes.get(spec.source) != Some(&spec.text_boxes) || !spec.shape_patches.is_empty() || !spec.text_patches.is_empty())
    }
    /// Whether the current plan deletes or replaces an annotation that is in the file on disk. SM2's
    /// save-in-place design (`_log/sm2-save-in-place-design-2026-11-06.md` §11.2) makes such a save a full
    /// rewrite on unsigned files, so the old annotation's bytes do not stay in an earlier revision. Editing a
    /// note counts too: the app writes a new object in place of the old one. Only annotations added in this
    /// session can be removed without one. Foreign annotations cannot be deleted in this build.
    #[allow(dead_code)]
    pub(crate) fn removes_saved_annotation(&self) -> bool {
        let kept: Vec<&crate::comments::Note> = self.plan.iter().flat_map(|spec| &spec.notes).collect();
        // SM7 D6 O7, R6: deleting or changing a saved drawing, shape or text box replaces a saved object too.
        let drawings: Vec<&crate::comments::AppDrawing> = self.plan.iter().flat_map(|spec| &spec.drawings).collect();
        let shapes: Vec<&crate::annotation_shape_plan::AppShape> = self.plan.iter().flat_map(|spec| &spec.shapes).collect();
        let text_boxes: Vec<&crate::annotation_freetext_plan::AppTextBox> = self.plan.iter().flat_map(|spec| &spec.text_boxes).collect();
        // SM7 C7, S18, W4: any patch to another app's shape or text box (a move too) replaces that saved dictionary, so
        // the old one must not stay in an earlier revision. New shapes and text boxes alone only add objects.
        self.source_notes.iter().flatten().any(|note| !kept.contains(&note)) || self.source_drawings.iter().flatten().any(|drawing| !drawings.contains(&drawing)) || self.source_shapes.iter().flatten().any(|shape| !shapes.contains(&shape))
            || self.source_text_boxes.iter().flatten().any(|text_box| !text_boxes.contains(&text_box))
            || self.plan.iter().any(|spec| !spec.shape_patches.is_empty() || !spec.text_patches.is_empty())
    }
    /// Writes `plan` onto a fresh copy of the source and discards it: every write-time check (SM7 S8) without a save.
    pub fn verify_plan(&self, plan: &[PageSpec]) -> Result<(), String> {
        let mut document = self.load_source()?;
        self.write_overlays(&mut document, plan, false)
    }
    /// SM7 F1: with pages removed, a plan that holds or deletes shapes or text boxes, or holds patches, is built in full
    /// before it is committed, so anything Save a Copy would refuse is refused at the edit.
    fn removes_pages_with_shapes(&self, plan: &[PageSpec]) -> bool {
        plan.len() < self.source_page_count && plan.iter().any(|page| !page.shapes.is_empty() || self.source_shapes.get(page.source) != Some(&page.shapes) || !page.shape_patches.is_empty() || !page.text_boxes.is_empty() || self.source_text_boxes.get(page.source) != Some(&page.text_boxes) || !page.text_patches.is_empty())
    }
    fn check_shape_removal(&self, plan: &[PageSpec]) -> Result<(), String> {
        if self.removes_pages_with_shapes(plan) { self.build(plan, plan, self.load_source()?)?; }
        Ok(())
    }
    /// The source with the planned annotations and marks, to be rendered only and never written to a file. That is why
    /// it skips the check that a tagged copy keeps its tags (`structure_guard`), which `export` makes; the object
    /// numbering rule applies here too.
    pub fn note_source(&self, plan: &[PageSpec]) -> Result<Option<Vec<u8>>, String> {
        if !self.notes_changed(plan) && !crate::fill_write::has_items(plan) { return Ok(None); }
        // The document of the placement that made this plan, used once.
        if let Some(placed) = locked(&self.placed).take().filter(|placed| placed.revision == self.revision && placed.plan == plan) { return Ok(Some(placed.bytes)); }
        let (document, numbers) = self.load_numbered()?;
        self.preview(document, &numbers, plan).map(Some)
    }
    pub fn commit_comments(&mut self, next: Vec<PageSpec>) {
        if next == self.plan { return; }
        self.next_note = self.next_note.max(next.iter().flat_map(|page| &page.notes).filter_map(|note| crate::comments::number(&note.id).ok()).max().unwrap_or(0).saturating_add(1));
        self.commit_plan(next);
    }
    fn commit_plan(&mut self, next: Vec<PageSpec>) {
        locked(&self.placed).take();
        let previous = std::mem::replace(&mut self.plan, next);
        self.history_bytes += snapshot_bytes(&previous); self.undo.push_back(previous);
        self.history_bytes -= self.redo.drain(..).map(|snapshot| snapshot_bytes(&snapshot)).sum::<usize>();
        self.trim_history(); self.revision += 1;
    }
    fn trim_history(&mut self) {
        while self.history_bytes + crate::fill_items::shared_bytes(self.undo.iter().chain(&self.redo)) > self.history_budget {
            let snapshot = self.undo.pop_front().or_else(|| self.redo.pop_front()).expect("History byte count matches stored snapshots");
            self.history_bytes -= snapshot_bytes(&snapshot);
        }
    }
    /// The source, or why its content cannot be edited, which stays true. The outer `Err` is a limit that stopped the load,
    /// such as too little memory just now: say it, do not remember it.
    fn supported_source(&self) -> Result<Result<Document, String>, String> {
        match self.numbered() {
            Ok((document, _)) => Ok(check_supported(&document, false, false).map(|()| document)),
            Err(LoadFailure::Limit(message)) => Err(message),
            Err(LoadFailure::Parse(message)) => Ok(Err(message)),
        }
    }
    fn load_source(&self) -> Result<Document, String> { self.load_numbered().map(|(document, _)| document) }
    /// The source as loaded, for work that copies none of its objects. Anything that edits or saves uses `load_numbered`.
    fn load_checked(&self) -> Result<Document, String> { self.checked().map_err(|error| error.to_string()) }
    fn checked(&self) -> Result<Document, LoadFailure> {
        #[cfg(test)]
        LOADED.with(|count| count.set(count.get() + 1));
        let refused = |message: &str| Err(LoadFailure::Parse(message.into()));
        let document = crate::pdf_load::load_admitted(&self.source)?;
        if document.is_encrypted() || document.encryption_state.is_some() { return refused("Encrypted PDFs cannot be edited in this build."); }
        let pages = document.get_pages();
        if pages.len() != self.source_page_count {
            return refused("The PDF engines disagree about the source page count. Editing and export are blocked to preserve the document.");
        }
        if pages.values().collect::<HashSet<_>>().len() != pages.len() {
            return refused("The PDF repeats a page object in its page tree. Editing and export are blocked to avoid changing other pages.");
        }
        Ok(document)
    }
    /// The source, numbered so that nothing added to it takes a number the source uses or refers to (`object_numbers`).
    fn load_numbered(&self) -> Result<(Document, crate::object_numbers::ObjectNumbers), String> { self.numbered().map_err(|error| error.to_string()) }
    fn numbered(&self) -> Result<(Document, crate::object_numbers::ObjectNumbers), LoadFailure> {
        let mut document = self.checked()?;
        // An unused object above the ceiling is pruned from every copy; a used one would refuse the save, so it refuses the edit.
        let above = |id: &ObjectId| id.0 > crate::object_numbers::CEILING;
        if document.objects.keys().next_back().is_some_and(above) && crate::pdf_load::reachable(&document).iter().any(|id| above(id) && document.objects.contains_key(id)) {
            return Err(LoadFailure::Parse(crate::object_numbers::TOO_HIGH.into()));
        }
        let numbers = crate::object_numbers::reserve(&mut document);
        Ok((document, numbers))
    }

    pub fn apply(&mut self, edit: PageEdit) -> Result<(), String> {
        match edit {
            PageEdit::Undo => {
                if self.labels.changed() && !self.undo.back().is_some_and(|previous| crate::page_label_edit::plan_in_source_order(previous, self.source_page_count)) { return Err(crate::page_label_edit::PENDING_REFUSAL.into()); }
                if let Some(previous) = self.undo.back() { self.check_shape_removal(previous)?; }
                let previous = self.undo.pop_back().ok_or("Nothing to undo")?;
                self.history_bytes -= snapshot_bytes(&previous);
                let current = std::mem::replace(&mut self.plan, previous);
                self.history_bytes += snapshot_bytes(&current);
                self.redo.push_back(current);
            }
            PageEdit::Redo => {
                if self.labels.changed() && !self.redo.back().is_some_and(|next| crate::page_label_edit::plan_in_source_order(next, self.source_page_count)) { return Err(crate::page_label_edit::PENDING_REFUSAL.into()); }
                if let Some(next) = self.redo.back() { self.check_shape_removal(next)?; }
                let next = self.redo.pop_back().ok_or("Nothing to redo")?;
                self.history_bytes -= snapshot_bytes(&next);
                let current = std::mem::replace(&mut self.plan, next);
                self.history_bytes += snapshot_bytes(&current);
                self.undo.push_back(current);
            }
            edit => {
                let mut next = self.plan.clone();
                let structural = !matches!(&edit, PageEdit::Rotate { .. } | PageEdit::Crop { .. } | PageEdit::CropMany { .. } | PageEdit::ResetCropMany { .. });
                let removal = matches!(&edit, PageEdit::Delete { .. });
                if structural && self.labels.changed() { return Err(crate::page_label_edit::PENDING_REFUSAL.into()); }
                let document = self.load_source()?;
                check_supported(&document, structural, removal)?;
                match edit {
                    PageEdit::Rotate { pages, clockwise } => {
                        for index in validate_selection(&pages, next.len())? {
                            next[index].turns = (next[index].turns + if clockwise { 1 } else { 3 }) % 4;
                        }
                    }
                    PageEdit::Delete { pages } => {
                        let selected = validate_selection(&pages, next.len())?;
                        if selected.len() == next.len() { return Err("Keep at least one page in the document.".into()); }
                        next = next.into_iter().enumerate().filter_map(|(i, page)| (!selected.contains(&i)).then_some(page)).collect();
                    }
                    PageEdit::Move { from, to } => {
                        if from >= next.len() || to >= next.len() { return Err("Page position is out of range.".into()); }
                        let page = next.remove(from); next.insert(to, page);
                    }
                    PageEdit::MovePages { pages, before } => {
                        if pages.is_empty() || pages.windows(2).any(|pair| pair[0] >= pair[1]) {
                            return Err("Select one or more pages in ascending order without duplicates.".into());
                        }
                        if before > next.len() || pages.iter().any(|&page| page >= next.len()) { return Err("Page position is out of range.".into()); }
                        let mut picked = pages.into_iter().peekable();
                        let (mut head, mut moved, mut tail) = (Vec::with_capacity(next.len()), Vec::new(), Vec::new());
                        for (index, page) in next.into_iter().enumerate() {
                            if picked.next_if_eq(&index).is_some() { moved.push(page); } else if index < before { head.push(page); } else { tail.push(page); }
                        }
                        head.append(&mut moved); head.append(&mut tail); next = head;
                    }
                    PageEdit::Crop { page, crop } => {
                        let spec = next.get_mut(page).ok_or("Page is out of range")?;
                        let visible = validate_crop(&document, spec, crop)?;
                        if crop == visible { return Ok(()); }
                        spec.crop = Some(crop);
                    }
                    PageEdit::CropMany { crops } => {
                        if crops.is_empty() || crops.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
                            return Err("Select one or more pages in ascending order without duplicates.".into());
                        }
                        for &(page, crop) in &crops {
                            let spec = next.get(page).ok_or("Page is out of range")?;
                            if validate_crop(&document, spec, crop)? == crop {
                                return Err("The insets are too small to change every selected page.".into());
                            }
                        }
                        for (page, crop) in crops { next[page].crop = Some(crop); }
                    }
                    PageEdit::ResetCropMany { pages } => {
                        if pages.is_empty() || pages.windows(2).any(|pair| pair[0] >= pair[1]) || pages.iter().any(|&page| page >= next.len()) {
                            return Err("Select one or more pages in ascending order without duplicates.".into());
                        }
                        for &page in &pages {
                            let spec = &next[page];
                            let visible = source_visible_box(&document, spec)?;
                            if let Some(crop) = spec.crop { crop.validate_within(visible)?; }
                        }
                        for page in pages { next[page].crop = None; }
                    }
                    _ => unreachable!(),
                }
                if next == self.plan { return Ok(()); }
                // Only a document whose copy rewrites outlines, names or labels, or whose source names a page by
                // number, can have that copy refused; everything else skips the build (one source load per edit).
                let rewrites = document.catalog().is_ok_and(|catalog| [b"Outlines".as_slice(), b"Dests", b"Names", b"PageLabels"].iter().any(|key| catalog.has(key)));
                if self.removes_pages_with_shapes(&next) || structural && (rewrites || self.source_has_page_numbers(&document)) { self.build(&next, &next, document)?; }
                self.commit_plan(next);
                return Ok(());
            }
        }
        self.trim_history();
        self.revision += 1;
        Ok(())
    }

    pub fn export(&self, selection: Option<&[usize]>) -> Result<Vec<u8>, String> {
        self.attachments.copy_guard()?;
        let plan = match selection {
            Some(selection) => {
                let selected = validate_selection(selection, self.plan.len())?;
                self.plan.iter().enumerate().filter_map(|(i, p)| selected.contains(&i).then_some(p.clone())).collect::<Vec<_>>()
            }
            None => self.plan.clone(),
        };
        self.export_checked(&plan, true)
    }
    /// The copy holding the pages of `plan`. For a tagged source, what the copy must keep is taken from the source before
    /// the plan is written into it, and the finished copy is checked against that.
    fn export_checked(&self, plan: &[PageSpec], check: bool) -> Result<Vec<u8>, String> {
        let (document, numbers) = self.load_numbered()?;
        let expected = (check && crate::structure_guard::is_tagged(&document)).then(|| {
            let planned = crate::structure_guard::Planned { plan, annotated: self.notes_changed(&self.plan), outline: self.outline.pending(), labels: self.labels.changed() };
            crate::structure_guard::Expected::of(&document, &planned)
        });
        let pages = document.get_pages().len();
        let mut document = self.build(&self.plan, plan, document)?;
        // Pictures only the pages left out drew leave with them (SM7 R-3).
        if plan.len() < pages { crate::unused_pictures::drop_undrawn(&mut document, u32::MAX); }
        #[cfg(test)]
        crate::structure_guard::tests::damage(&mut document);
        let bytes = crate::object_numbers::save(&mut document, &numbers)?;
        drop(document);
        // After the build, so that a page operation is still refused with its own reason.
        if let Some(expected) = expected { expected?.check_copy(&bytes)?; }
        Ok(bytes)
    }
    #[cfg(test)]
    pub(crate) fn export_unchecked_for_test(&self) -> Result<Vec<u8>, String> { self.export_checked(&self.plan, false) }
    #[cfg(test)]
    pub(crate) fn load_source_for_test(&self) -> Document { self.load_checked().unwrap() }

    /// The output document for `plan`, before serialization. Structural page edits also run it when they are
    /// made, so a page order whose copy would be refused is refused at the edit instead of at save time.
    /// `annotated` is the whole plan whose annotations are written; `plan` is the pages the output keeps.
    fn build(&self, annotated: &[PageSpec], plan: &[PageSpec], mut document: Document) -> Result<Document, String> {
        let numbered = self.source_has_page_numbers(&document);
        let written = if self.notes_changed(annotated) { crate::comments::write(&mut document, annotated)? } else { Default::default() };
        let original: Vec<_> = document.get_pages().values().copied().collect();
        let content: Vec<_> = original.iter().map(|id| crate::faithful_load::page_content_bytes(&document, *id)).collect();
        if plan.iter().any(|p| p.source >= original.len()) { return Err("Source page mapping is invalid.".into()); }
        let structural = plan.len() != original.len() || plan.iter().enumerate().any(|(i, p)| p.source != i);
        let removal = plan.len() < original.len();
        check_written(&document, structural, removal, &written)?;
        // Only the marks of the pages that are kept, so no other page's text or picture reaches the copy.
        // This reads every marked page, whatever is known about it. If that refuses a page, nothing known is trusted.
        crate::fill_write::write(&mut document, plan, &original).inspect_err(|_| locked(&self.fill_pages).forget())?;
        // A structural copy rewrites the source outline and named destinations too: entries whose target page
        // is not kept are dropped (bookmark children promoted), and page-number destinations (`[3 /Fit]`) are
        // turned into references to the page they named. The outline is read before the names are rewritten.
        let source_outline = match self.outline.pending() {
            None if structural && document.catalog().map_err(|e| e.to_string())?.has(b"Outlines") => Some(crate::outline_edit::read(&document)?),
            _ => None,
        };
        if structural {
            let kept: HashSet<ObjectId> = plan.iter().map(|spec| original[spec.source]).collect();
            crate::named_dests::rewrite(&mut document, &original, &original.iter().copied().filter(|id| !kept.contains(id)).collect())?;
        }
        if let Some(entries) = self.outline.pending().or(source_outline.as_deref()) {
            let kept: HashSet<usize> = plan.iter().map(|spec| spec.source).collect();
            crate::outline_edit::write(&mut document, entries, &|source| kept.contains(&source).then(|| original.get(source).copied()).flatten())?;
        }
        let source_labels = match self.labels.pending() {
            None if structural && document.catalog().map_err(|e| e.to_string())?.has(b"PageLabels") => Some(crate::page_labels::read_ranges(&document, original.len())?),
            _ => None,
        };
        if let Some(ranges) = self.labels.pending().or(source_labels.as_deref()) {
            let output = crate::page_label_edit::output_ranges(ranges, original.len(), plan)?;
            crate::page_label_edit::write(&mut document, &output)?;
        }
        // What is added from here on is not a node of the old page tree or a link, whatever it says it is.
        let last_source = document.max_id;
        let mut attributes = if structural { page_attributes(&mut document, plan, &original)? } else { Vec::new() }.into_iter();
        let new_root = structural.then(|| document.new_object_id());
        let mut kids = Vec::new();
        for spec in plan {
            let id = original[spec.source];
            let rotation = inherited(&document, id, b"Rotate")?.map(|o| o.as_i64().map_err(|e| e.to_string())).transpose()?.unwrap_or(0);
            if rotation % 90 != 0 { return Err("This document has an unsupported page rotation.".into()); }
            if let Some(crop) = spec.crop { crop.validate_within(visible_box(&document, id)?)?; }
            let page = document.get_object_mut(id).map_err(|e| e.to_string())?.as_dict_mut().map_err(|e| e.to_string())?;
            page.set("Rotate", (rotation.rem_euclid(360) + i64::from(spec.turns) * 90).rem_euclid(360));
            if let Some(root) = new_root {
                for (key, value) in attributes.next().into_iter().flatten() { page.set(key, value); }
                page.set("Parent", root);
                kids.push(Object::Reference(id));
            }
            if let Some(crop) = spec.crop { page.set("CropBox", crop.object()); }
        }
        if let Some(root) = new_root {
            document.objects.insert(root, Object::Dictionary(dictionary! { "Type" => "Pages", "Count" => plan.len() as i64, "Kids" => kids }));
            document.catalog_mut().map_err(|e| e.to_string())?.set("Pages", root);
            // A removed page, or a node of the old page tree (whose Kids list every source page), can
            // still be referenced from a custom key on a kept page, the catalog or the trailer; null
            // those references so pruning does not keep removed pages alive.
            let kept: HashSet<ObjectId> = plan.iter().map(|spec| original[spec.source]).collect();
            let old_tree = document.objects.iter().filter(|(id, object)| id.0 <= last_source && is_tree_node(object)).map(|(id, _)| *id);
            let removed: HashSet<ObjectId> = original.iter().copied().filter(|id| !kept.contains(id)).chain(old_tree).collect();
            remove_page_references(&mut document, removed, last_source);
        }
        // Keep only objects reachable from the trailer (SM7 L-1): superseded incremental revisions and
        // freed objects reloaded from an object stream never reach a copy, structural edit or not.
        crate::pdf_load::prune_unreachable(&mut document);
        // A backstop only: no copy is written in which a page lost all of its content.
        if plan.iter().any(|spec| content[spec.source] > 0 && crate::faithful_load::page_content_bytes(&document, original[spec.source]) == 0) { return Err(crate::faithful_load::COPY_INCOMPLETE.into()); }
        if structural && numbered && crate::named_dests::page_number_destination_left(&document, original.len()) {
            return Err("This PDF has a link or action that names a page by its number, which would then open the wrong page. Reordering, deleting or extracting pages is not supported for it yet.".into());
        }
        Ok(document)
    }
}

/// The resources and page boxes that each page of `plan` gets in a copy with a new page tree. What one page has alone
/// is written into the page. What several of them have, by reference or from a node above them, becomes one new object
/// for these pages only, so that nothing else in the file that refers to the old one is tied to them. An ordinary box
/// is four numbers and is always written into the page. Whatever later changes a page's resources must make its own
/// copy first, as for any PDF (`fill_write`, `searchable_layer`).
fn page_attributes(document: &mut Document, plan: &[PageSpec], original: &[ObjectId]) -> Result<Vec<Vec<(&'static str, Object)>>, String> {
    #[derive(Clone, Copy, PartialEq, Eq, Hash)]
    enum Held { Object(ObjectId), Inside(ObjectId, &'static str) }
    const KEYS: [&str; 3] = ["Resources", "MediaBox", "CropBox"];
    let find = |document: &Document, page: ObjectId, key: &'static str| -> Result<Option<(Held, bool)>, String> {
        let Some((node, value)) = inherited_at(document, page, key.as_bytes())? else { return Ok(None) };
        let (object, value) = document.dereference(value).map_err(|error| error.to_string())?;
        let ordinary = key != "Resources" && value.as_array().is_ok_and(|values| values.len() <= 4 && values.iter().all(|value| matches!(value, Object::Integer(_) | Object::Real(_))));
        Ok(Some((object.map_or(Held::Inside(node, key), Held::Object), ordinary)))
    };
    let mut users = std::collections::HashMap::<Held, usize>::new();
    for spec in plan {
        for key in KEYS { if let Some((held, false)) = find(document, original[spec.source], key)? { *users.entry(held).or_default() += 1; } }
    }
    let mut shared = std::collections::HashMap::<Held, ObjectId>::new();
    plan.iter().map(|spec| {
        let page = original[spec.source];
        let mut attributes = Vec::with_capacity(KEYS.len());
        for key in KEYS {
            let Some((held, _)) = find(document, page, key)? else { continue };
            let value = if users.get(&held).is_some_and(|users| *users > 1) {
                if !shared.contains_key(&held) {
                    let value = inherited(document, page, key.as_bytes())?.ok_or("Source page mapping is invalid.")?;
                    shared.insert(held, document.add_object(value));
                }
                Object::Reference(shared[&held])
            } else { inherited(document, page, key.as_bytes())?.ok_or("Source page mapping is invalid.")? };
            attributes.push((key, value));
        }
        Ok(attributes)
    }).collect()
}

/// Whether `object` is a node of a page tree. A dictionary of another kind, such as resources, can carry `/Type /Pages`
/// by mistake, which readers ignore; without `/Kids` it leads to no page.
pub(crate) fn is_tree_node(object: &Object) -> bool {
    object.as_dict().is_ok_and(|dict| dict.has(b"Kids") && dict.get(b"Type").and_then(Object::as_name).is_ok_and(|name| name == b"Pages"))
}

/// Cuts every reference to the removed pages (and old page-tree nodes) in `removed`. A `/Dest` or a GoTo
/// `/A` that targets one is dropped rather than left as `[null ...]`, whether the destination array is
/// inline or an indirect object; a link annotation left with neither because of that is dropped too,
/// while a link that never had a `/Dest` or `/A` is kept untouched. Nulls left in `/Annots` arrays are
/// removed. Every other reference becomes null, so pruning cannot keep a removed page alive. Objects numbered after
/// `last_source` were added for the copy: references in them are cut too, but none of them is taken for a link.
pub(crate) fn remove_page_references(document: &mut Document, mut removed: HashSet<ObjectId>, last_source: u32) {
    if removed.is_empty() { return; }
    let first_removed = |array: &Object| matches!(array.as_array().ok().and_then(|array| array.first()), Some(Object::Reference(id)) if removed.contains(id));
    let dead_arrays: HashSet<ObjectId> = document.objects.iter().filter(|(_, object)| first_removed(object)).map(|(id, _)| *id).collect();
    let targets_removed = |destination: &Object| match destination { Object::Reference(id) => dead_arrays.contains(id), other => first_removed(other) };
    // `/S` may be a reference to the name, which PDFium follows too (SM7 P3-1).
    let goto_names: HashSet<ObjectId> = document.objects.keys().copied().filter(|id| crate::named_dests::is_goto_name(document, &Object::Reference(*id))).collect();
    let goto = |action: &lopdf::Dictionary| match action.get(b"S") { Ok(Object::Reference(id)) => goto_names.contains(id), Ok(name) => name.as_name().is_ok_and(|name| name == b"GoTo"), Err(_) => false };
    let goto_removed = |action: &lopdf::Dictionary| goto(action) && action.get(b"D").is_ok_and(targets_removed);
    let dead_actions: HashSet<ObjectId> = document.objects.iter().filter(|(_, object)| object.as_dict().is_ok_and(goto_removed)).map(|(id, _)| *id).collect();
    let mut dead_links = Vec::new();
    for (id, object) in document.objects.iter_mut() {
        let Ok(dict) = object.as_dict_mut() else { continue };
        let mut dropped = false;
        if dict.get(b"Dest").is_ok_and(targets_removed) { dict.remove(b"Dest"); dropped = true; }
        let dead_action = match dict.get(b"A") { Ok(Object::Dictionary(action)) => goto_removed(action), Ok(Object::Reference(action)) => dead_actions.contains(action), _ => false };
        if dead_action { dict.remove(b"A"); dropped = true; }
        if dropped && id.0 <= last_source && dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|name| name == b"Link") && !dict.has(b"Dest") && !dict.has(b"A") { dead_links.push(*id); }
    }
    removed.extend(dead_links);
    null_references(document, &removed);
    for object in document.objects.values_mut() {
        if let Ok(dict) = object.as_dict_mut() { if let Ok(Object::Array(annots)) = dict.get_mut(b"Annots") { annots.retain(|value| !matches!(value, Object::Null)); } }
    }
}

/// Replaces every reference to an object in `removed`, anywhere in the document or trailer, with null.
pub(crate) fn null_references(document: &mut Document, removed: &HashSet<ObjectId>) {
    fn scrub(value: &mut Object, removed: &HashSet<ObjectId>) {
        match value {
            Object::Reference(id) if removed.contains(id) => *value = Object::Null,
            Object::Array(values) => for value in values { scrub(value, removed); },
            Object::Dictionary(dict) => for (_, value) in dict.iter_mut() { scrub(value, removed); },
            Object::Stream(stream) => for (_, value) in stream.dict.iter_mut() { scrub(value, removed); },
            _ => {}
        }
    }
    if removed.is_empty() { return; }
    for value in document.objects.values_mut() { scrub(value, removed); }
    for (_, value) in document.trailer.iter_mut() { scrub(value, removed); }
}

pub(crate) fn visible_box(document: &Document, id: ObjectId) -> Result<CropBox, String> {
    let read_box = |value: Object| -> Result<CropBox, String> {
        let array = value.as_array().map_err(|_| "The page has an unsupported boundary box.")?;
        if array.len() != 4 { return Err("The page has an unsupported boundary box.".into()); }
        let values = array.iter().map(|value| document.dereference(value).map_err(|error| error.to_string())?.1.as_float().map_err(|error| error.to_string())).collect::<Result<Vec<_>, _>>()?;
        let bounds = CropBox { left: values[0], bottom: values[1], right: values[2], top: values[3] };
        if !bounds.valid() { return Err("The page has an invalid boundary box.".into()); }
        Ok(bounds)
    };
    let media = read_box(inherited(document, id, b"MediaBox")?.ok_or("The page has no supported MediaBox.")?)?;
    let crop = inherited(document, id, b"CropBox")?.map(read_box).transpose()?.unwrap_or(media);
    let visible = CropBox { left: media.left.max(crop.left), bottom: media.bottom.max(crop.bottom), right: media.right.min(crop.right), top: media.top.min(crop.top) };
    if !visible.valid() { return Err("The page has an empty visible boundary box.".into()); }
    Ok(visible)
}

fn validate_crop(document: &Document, spec: &PageSpec, crop: CropBox) -> Result<CropBox, String> {
    let source_visible = source_visible_box(document, spec)?;
    let visible = spec.crop.unwrap_or(source_visible);
    crop.validate_within(visible)?;
    Ok(visible)
}

fn source_visible_box(document: &Document, spec: &PageSpec) -> Result<CropBox, String> {
    let id = *document.get_pages().values().nth(spec.source).ok_or("Source page mapping is invalid.")?;
    let rotation = inherited(document, id, b"Rotate")?.map(|value| value.as_i64().map_err(|error| error.to_string())).transpose()?.unwrap_or(0);
    if rotation % 90 != 0 { return Err("This document has an unsupported page rotation.".into()); }
    visible_box(document, id)
}

fn validate_selection(pages: &[usize], count: usize) -> Result<HashSet<usize>, String> {
    if pages.is_empty() || pages.iter().any(|&i| i >= count) { return Err("Select valid pages first.".into()); }
    Ok(pages.iter().copied().collect())
}

pub(crate) fn inherited(document: &Document, id: ObjectId, key: &[u8]) -> Result<Option<Object>, String> {
    inherited_at(document, id, key)?.map(|(_, value)| Ok(document.dereference(value).map_err(|e| e.to_string())?.1.clone())).transpose()
}

/// The same walk, giving the node that declares `key` and the value as it is written there.
pub(crate) fn inherited_at<'a>(document: &'a Document, mut id: ObjectId, key: &[u8]) -> Result<Option<(ObjectId, &'a Object)>, String> {
    let mut visited = HashSet::new();
    loop {
        if !visited.insert(id) { return Err("The page tree contains a cycle.".into()); }
        let dictionary = document.get_dictionary(id).map_err(|e| e.to_string())?;
        if let Ok(value) = dictionary.get(key) {
            return Ok(Some((id, value)));
        }
        match dictionary.get(b"Parent") {
            Ok(parent) => id = parent.as_reference().map_err(|e| e.to_string())?,
            Err(_) => return Ok(None),
        }
    }
}

fn check_supported(document: &Document, structural: bool, removal: bool) -> Result<(), String> {
    check_written(document, structural, removal, &Default::default())
}

/// `check_supported` on a document `comments::write` has changed; `written` is what it returned.
fn check_written(document: &Document, structural: bool, removal: bool, written: &crate::annotation_write::Written) -> Result<(), String> {
    if document.is_encrypted() { return Err("Encrypted PDFs cannot be edited in this build.".into()); }
    let catalog = document.catalog().map_err(|e| e.to_string())?;
    if crate::signed_guard::is_signed(document) {
        return Err("Signed or certified PDFs cannot be edited in this build; signatures must remain intact.".into());
    }
    if structural && [b"AcroForm".as_slice(), b"StructTreeRoot", b"Threads"].iter().any(|key| catalog.has(key)) {
        return Err("Reordering/extraction/deletion of forms, tagged PDFs, or article threads is not supported yet. Rotation is available.".into());
    }
    let other_names = match catalog.get(b"Names") {
        Ok(names) => crate::named_dests::names_besides_dests(document, names),
        Err(_) => false,
    };
    if removal && (catalog.has(b"OpenAction") || other_names) {
        return Err("Deleting/extracting pages with attachments, scripts, or open actions is not supported yet. This avoids losing or breaking their references.".into());
    }
    if removal && document.get_pages().values().any(|id| document.get_dictionary(*id).is_ok_and(|page| page.has(b"Annots"))) {
        // Other apps' annotations (and links) can refer to each other across pages (popups, replies), so
        // removing pages under them stays refused until that cleanup exists; the app's own are page-local.
        match crate::comments::read_owned(document) {
            Err(reason) => return Err(format!("Deleting/extracting pages is not supported yet for this document's annotations: {reason}")),
            // Another app's shape or text box that a patch left looking like the app's still counts as another app's (SM7 M2).
            Ok(owned) if owned.foreign > 0 || written.others.iter().any(|id| owned.app.contains_key(id)) => {
                return Err("Deleting/extracting pages is not supported yet for PDFs with links, annotations made by other apps, or annotations that something else in the PDF refers to or shares.".into());
            }
            Ok(_) => {}
        }
    }
    // Outlines, named destinations and page labels are read (and refused if malformed) by `EditSession::build`.
    Ok(())
}

pub fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if path.exists() { return Err("That file already exists. Choose a new filename; Save a Copy never overwrites an existing file.".into()); }
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) { return Err("The output filename must end in .pdf.".into()); }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).ok_or("Choose an output folder.")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temporary.write_all(bytes).map_err(|e| e.to_string())?;
    temporary.as_file().sync_all().map_err(|e| e.to_string())?;
    temporary.persist_noclobber(path).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
#[path = "editor_shape_tests.rs"]
mod shape_tests;
#[cfg(test)]
#[path = "editor_text_box_tests.rs"]
pub(crate) mod text_box_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Vec<u8> { std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }
    #[test]
    fn text_highlights_history_counts_quad_capacity_and_keeps_saved_plan() {
        let mut session = EditSession::new(sample(), 6); let bounds = CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 };
        let next = session.proposed_text_highlight(0, vec![bounds; 256], Some("Saved text highlight")).unwrap(); session.commit_comments(next); session.mark_saved();
        let saved = session.saved.clone(); let id = session.plan[0].notes[0].id.clone(); let allocated = snapshot_bytes(&session.plan);
        let mut measured = session.plan.clone(); measured[0].notes[0].quads.as_mut().unwrap().reserve(256); let with_quads = snapshot_bytes(&measured); let quads = measured[0].notes[0].quads.take().unwrap();
        assert!(quads.capacity() > quads.len()); assert_eq!(with_quads - snapshot_bytes(&measured), quads.capacity() * std::mem::size_of::<CropBox>(), "History must count allocated quad capacity, including spare slots, independently of unrelated clone capacities");
        session.history_budget = allocated * 2;
        for index in 0..6 { let next = session.proposed_highlight(None, Some(&id), Some(&format!("Body {index}")), false).unwrap(); session.commit_comments(next); assert_history_budget(&session); }
        assert_eq!(session.saved, saved); assert_eq!(session.plan[0].notes[0].quads, saved[0].notes[0].quads); session.apply(PageEdit::Undo).unwrap(); session.apply(PageEdit::Redo).unwrap(); assert_history_budget(&session);
    }
    /// SM7 B2 (P2-7b): history counts a drawing's stroke capacity, spare slots included, and its strings, and evicts
    /// old snapshots by that count without touching the current or saved plan.
    #[test]
    fn drawings_history_counts_stroke_capacity_and_evicts_within_the_budget() {
        let mut session = EditSession::new(sample(), 6);
        let empty = snapshot_bytes(&session.plan);
        let mut measured = session.plan.clone();
        let mut drawing = crate::comments::drawing_tests::drawing(4, 1_000);
        drawing.ink.strokes[0].reserve(10_000);
        let heap = drawing.id.capacity() + drawing.created.capacity() + drawing.modified.capacity()
            + drawing.ink.strokes.capacity() * std::mem::size_of::<Vec<(f32, f32)>>() + drawing.ink.strokes.iter().map(|stroke| stroke.capacity() * 8).sum::<usize>();
        measured[2].drawings.push(drawing);
        assert_eq!(snapshot_bytes(&measured) - empty, measured[2].drawings.capacity() * std::mem::size_of::<crate::comments::AppDrawing>() + heap);
        assert!(snapshot_bytes(&measured) - empty >= 11_000 * 8, "spare stroke capacity counts");
        session.mark_saved(); let saved = session.saved.clone();
        session.history_budget = snapshot_bytes(&measured) * 2;
        for _ in 0..6 { let mut next = session.plan.clone(); next[2].drawings.push(crate::comments::drawing_tests::drawing(4, 1_000)); session.commit_comments(next); assert_history_budget(&session); }
        assert_eq!(session.plan[2].drawings.len(), 6); assert_eq!(session.saved, saved); assert!(session.dirty());
    }
    fn ink(points: &[(f32, f32)]) -> crate::comments::Ink {
        crate::comments::Ink { strokes: vec![points.to_vec()], width: 1.0, color: [1.0, 0.0, 0.0], opacity: 1.0 }
    }
    /// SM7 B1, B6 (P2-7b commit 4): a drawing gets a fresh UUID and one service date, sits on the page asked for,
    /// is undoable as one step, and is deleted by its UUID only; a note's ID or an unknown ID refuses.
    #[test]
    fn drawings_are_created_with_fresh_ids_and_deleted_by_uuid_only() {
        let mut session = EditSession::new(sample(), 6);
        let first = session.proposed_drawing(1, ink(&[(100.0, 100.0), (200.0, 150.0)])).unwrap(); session.commit_comments(first);
        let second = session.proposed_drawing(1, ink(&[(10.0, 10.0)])).unwrap(); session.commit_comments(second);
        let drawings = &session.plan[1].drawings; assert_eq!(drawings.len(), 2);
        assert_ne!(drawings[0].id, drawings[1].id);
        for drawing in drawings { crate::comments::validate_app_drawing(drawing).unwrap(); assert_eq!(drawing.created, drawing.modified); }
        assert!(session.plan.iter().enumerate().all(|(page, spec)| page == 1 || spec.drawings.is_empty()));
        assert!(session.proposed_drawing(99, ink(&[(1.0, 1.0)])).unwrap_err().contains("out of range"));
        assert!(session.proposed_drawing(0, ink(&[(f32::NAN, 1.0)])).is_err(), "validate_ink runs again on the mapped ink");
        let bounds = CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 };
        let note = session.proposed_comment(Some((0, bounds)), None, Some("note")).unwrap(); session.commit_comments(note);
        let note_id = session.plan[0].notes[0].id.clone();
        assert!(session.proposed_drawing_delete(&note_id).unwrap_err().contains("no longer exists"), "a note's ID never deletes a note through the drawing path");
        assert!(session.proposed_drawing_delete("00000000-0000-4000-8000-000000000000").is_err());
        let id = session.plan[1].drawings[0].id.clone(); let kept = session.plan[1].drawings[1].clone();
        let next = session.proposed_drawing_delete(&id).unwrap(); session.commit_comments(next);
        assert_eq!(session.plan[1].drawings, vec![kept]); assert_eq!(session.plan[0].notes.len(), 1);
        assert!(session.proposed_drawing_delete(&id).is_err());
        session.apply(PageEdit::Undo).unwrap(); assert_eq!(session.plan[1].drawings.len(), 2);
    }
    /// SM7 B10 (commit 5): move and restyle keep the ID and `created`, set a valid `modified`, change only the ink,
    /// are one undo step each, and are no-ops when nothing changes; invalid ink and unknown IDs refuse.
    #[test]
    fn drawings_move_and_restyle_keep_identity_and_refuse_invalid_changes() {
        let mut session = EditSession::new(sample(), 6);
        let next = session.proposed_drawing(1, ink(&[(100.0, 100.0), (200.0, 150.0)])).unwrap(); session.commit_comments(next);
        let original = session.plan[1].drawings[0].clone(); let revision = session.revision;
        let moved = session.proposed_drawing_change(&original.id, |ink| crate::drawing_input::moved_ink(ink, 5.0, -5.0)).unwrap(); session.commit_comments(moved);
        let drawing = &session.plan[1].drawings[0];
        assert_eq!((&drawing.id, &drawing.created), (&original.id, &original.created)); assert!(crate::comments::valid_pdf_date(&drawing.modified));
        assert_eq!(drawing.ink.strokes, vec![vec![(105.0, 95.0), (205.0, 145.0)]]); assert_eq!(session.revision, revision + 1);
        let restyled = session.proposed_drawing_change(&original.id, |ink| Ok(crate::comments::Ink { color: [0.0, 0.0, 1.0], width: 3.0, opacity: 0.5, ..ink.clone() })).unwrap(); session.commit_comments(restyled);
        let drawing = &session.plan[1].drawings[0];
        assert_eq!((drawing.ink.color, drawing.ink.width, drawing.ink.opacity), ([0.0, 0.0, 1.0], 3.0, 0.5)); assert_eq!(drawing.ink.strokes, vec![vec![(105.0, 95.0), (205.0, 145.0)]]);
        let same = session.proposed_drawing_change(&original.id, |ink| Ok(ink.clone())).unwrap(); assert_eq!(same, session.plan, "an unchanged drawing is a no-op");
        assert!(session.proposed_drawing_change(&original.id, |ink| Ok(crate::comments::Ink { width: f32::NAN, ..ink.clone() })).is_err(), "validate_ink runs again");
        assert!(session.proposed_drawing_change(&original.id, |ink| crate::drawing_input::moved_ink(ink, 1e7, 0.0)).is_err());
        assert!(session.proposed_drawing_change("00000000-0000-4000-8000-000000000000", |ink| Ok(ink.clone())).unwrap_err().contains("no longer exists"));
        assert_eq!(session.drawing_page(&original.id).unwrap(), 1);
        session.apply(PageEdit::Undo).unwrap(); assert_eq!(session.plan[1].drawings[0].ink.color, original.ink.color);
        session.apply(PageEdit::Undo).unwrap(); assert_eq!(session.plan[1].drawings[0], original);
        session.comments_reason = Some("Commenting is unavailable for this PDF.".into());
        assert_eq!(session.proposed_drawing_change(&original.id, |ink| Ok(ink.clone())).unwrap_err(), "Commenting is unavailable for this PDF.");
    }
    /// SM7 C6: while commenting is unavailable, drawing create and delete refuse with the same reason as notes.
    #[test]
    fn drawings_refuse_while_commenting_is_unavailable() {
        let mut session = EditSession::new(sample(), 6);
        let next = session.proposed_drawing(0, ink(&[(10.0, 10.0)])).unwrap(); session.commit_comments(next);
        let id = session.plan[0].drawings[0].id.clone();
        session.comments_reason = Some("Commenting is unavailable for this PDF.".into());
        assert_eq!(session.proposed_drawing(0, ink(&[(10.0, 10.0)])).unwrap_err(), "Commenting is unavailable for this PDF.");
        assert_eq!(session.proposed_drawing_delete(&id).unwrap_err(), "Commenting is unavailable for this PDF.");
    }
    #[test]
    fn comments_history_counts_string_capacity_and_evicts_without_losing_current_or_saved_notes() {
        let mut session = EditSession::new(sample(), 6);
        let bounds = CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 };
        let plan = session.proposed_comment(Some((0, bounds)), None, Some(&"x".repeat(8192))).unwrap(); session.commit_comments(plan); session.mark_saved();
        let plan = session.proposed_highlight(Some((0, bounds)), None, Some(&"z".repeat(8192)), false).unwrap(); session.commit_comments(plan); session.mark_saved();
        let saved = session.saved.clone(); let source = session.source.clone(); let id = session.plan[0].notes[0].id.clone();
        assert!(snapshot_bytes(&session.plan) >= 16384 + snapshot_bytes(&vec![PageSpec { source: 0, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() }]));
        session.history_budget = snapshot_bytes(&session.plan) * 2;
        for value in 0..6 { let plan = session.proposed_comment(None, Some(&id), Some(&format!("{value}{}", "y".repeat(8191)))).unwrap(); session.commit_comments(plan); assert_history_budget(&session); }
        assert_eq!(session.saved, saved); assert_eq!(session.source, source); assert_eq!(session.plan[0].notes[0].contents.len(), 8192);
        session.apply(PageEdit::Undo).unwrap(); assert_history_budget(&session); session.apply(PageEdit::Redo).unwrap(); assert_history_budget(&session);
        let plan = session.proposed_comment(None, Some(&id), Some("branch")).unwrap(); session.commit_comments(plan); assert!(!session.can_redo()); assert_history_budget(&session);
    }
    fn assert_history_budget(session: &EditSession) {
        let allocated = session.undo.iter().chain(session.redo.iter()).map(snapshot_bytes).sum::<usize>();
        assert_eq!(session.history_bytes, allocated);
        assert!(allocated <= session.history_budget);
    }
    #[test]
    fn crop_plan_and_export_preserve_content_references_source_and_saved_history() {
        let mut document = Document::load_mem(&sample()).unwrap();
        let first = document.get_pages()[&1];
        let annotation = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![20.into(), 20.into(), 40.into(), 40.into()] });
        document.get_object_mut(first).unwrap().as_dict_mut().unwrap().set("Annots", vec![Object::Reference(annotation)]);
        for key in ["AcroForm", "StructTreeRoot", "PageLabels", "Threads", "Outlines", "Names"] { document.catalog_mut().unwrap().set(key, dictionary! {}); }
        document.catalog_mut().unwrap().set("OpenAction", vec![Object::Reference(first), Object::Name(b"Fit".to_vec())]);
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        let mut session = EditSession::new(bytes.clone(), 6);
        let full = visible_box(&document, first).unwrap();
        session.apply(PageEdit::Crop { page: 0, crop: full }).unwrap();
        assert_eq!(session.revision, 0); assert!(!session.can_undo()); assert!(!session.dirty());
        let crop = CropBox { left: 20.0, bottom: 40.0, right: 590.0, top: 750.0 };
        session.apply(PageEdit::Crop { page: 0, crop }).unwrap();
        assert_eq!(session.plan[0].crop, Some(crop)); assert_eq!(session.revision, 1);
        let undo_bytes = session.history_bytes;
        session.apply(PageEdit::Crop { page: 0, crop }).unwrap();
        assert_eq!(session.revision, 1); assert_eq!(session.history_bytes, undo_bytes);
        session.mark_saved();
        let smaller = CropBox { left: 30.0, bottom: 50.0, right: 580.0, top: 740.0 };
        session.apply(PageEdit::Crop { page: 0, crop: smaller }).unwrap();
        assert!(session.apply(PageEdit::Crop { page: 0, crop }).unwrap_err().contains("current visible area"));
        let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
        assert_eq!(document.get_pages(), output.get_pages());
        assert_eq!(output.get_page_content(first), document.get_page_content(first));
        assert_eq!(visible_box(&output, first).unwrap(), smaller);
        assert_eq!(output.catalog().unwrap(), document.catalog().unwrap());
        assert_eq!(output.get_object(annotation).unwrap(), document.get_object(annotation).unwrap());
        session.apply(PageEdit::Undo).unwrap(); assert!(!session.dirty()); assert_eq!(session.plan[0].crop, Some(crop));
        session.apply(PageEdit::Redo).unwrap(); assert!(session.dirty()); assert_eq!(session.plan[0].crop, Some(smaller));
        session.apply(PageEdit::Undo).unwrap();
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        assert!(!session.can_redo()); assert_eq!(session.plan[0].crop, Some(crop));
        assert_eq!(session.source, bytes); assert_history_budget(&session);
        assert!(serde_json::from_str::<PageEdit>(r#"{"kind":"crop","page":0,"crop":{"left":0,"bottom":0,"right":1,"top":1}}"#).is_err(), "Source-coordinate crop cannot bypass the dedicated revision-checked IPC");
    }
    #[test]
    fn batch_crop_validates_every_target_before_one_history_commit() {
        let source = sample();
        let document = Document::load_mem(&source).unwrap();
        let pages: Vec<_> = document.get_pages().values().copied().collect();
        let first = visible_box(&document, pages[0]).unwrap();
        let third = visible_box(&document, pages[2]).unwrap();
        let first_crop = CropBox { left: first.left + 10.0, bottom: first.bottom + 20.0, right: first.right - 30.0, top: first.top - 40.0 };
        let third_crop = CropBox { left: third.left + 20.0, bottom: third.bottom + 10.0, right: third.right - 40.0, top: third.top - 30.0 };
        let mut session = EditSession::new(source.clone(), pages.len());
        let original = session.plan.clone();

        assert!(session.apply(PageEdit::CropMany { crops: vec![(0, first_crop), (pages.len(), third_crop)] }).unwrap_err().contains("range"));
        assert_eq!(session.plan, original); assert_eq!(session.revision, 0); assert!(!session.can_undo()); assert!(!session.dirty());
        assert!(session.apply(PageEdit::CropMany { crops: vec![(2, third_crop), (0, first_crop)] }).unwrap_err().contains("ascending"));
        assert!(session.apply(PageEdit::CropMany { crops: vec![(0, first_crop), (0, first_crop)] }).unwrap_err().contains("duplicates"));
        assert!(session.apply(PageEdit::CropMany { crops: vec![(0, first)] }).unwrap_err().contains("too small"));
        assert_eq!(session.plan, original); assert_eq!(session.revision, 0); assert!(!session.can_undo());

        session.apply(PageEdit::CropMany { crops: vec![(0, first_crop), (2, third_crop)] }).unwrap();
        assert_eq!(session.revision, 1); assert!(session.can_undo()); assert!(!session.can_redo());
        assert_eq!(session.plan[0].crop, Some(first_crop)); assert_eq!(session.plan[2].crop, Some(third_crop));
        assert_eq!(session.plan[1], original[1]); assert_eq!(session.source, source);
        session.apply(PageEdit::Undo).unwrap(); assert_eq!(session.plan, original); assert_eq!(session.revision, 2); assert!(session.can_redo());
        session.apply(PageEdit::Redo).unwrap(); assert_eq!(session.plan[0].crop, Some(first_crop)); assert_eq!(session.plan[2].crop, Some(third_crop)); assert_eq!(session.revision, 3);
        assert_history_budget(&session);
    }
    #[test]
    fn crop_inherited_intersected_boxes_survive_structural_export_and_invalid_edits_are_atomic() {
        let mut document = Document::load_mem(&sample()).unwrap();
        let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        for id in document.get_pages().values() {
            let page = document.get_object_mut(*id).unwrap().as_dict_mut().unwrap();
            page.remove(b"MediaBox"); page.remove(b"CropBox");
        }
        let parent = document.get_object_mut(root).unwrap().as_dict_mut().unwrap();
        parent.set("MediaBox", vec![20.into(), 30.into(), 612.into(), 792.into()]);
        parent.set("CropBox", vec![0.into(), 50.into(), 600.into(), 900.into()]);
        let first = document.get_pages()[&1];
        assert_eq!(visible_box(&document, first).unwrap(), CropBox { left: 20.0, bottom: 50.0, right: 600.0, top: 792.0 });
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        let mut session = EditSession::new(bytes.clone(), 6);
        let crop = CropBox { left: 30.0, bottom: 60.0, right: 590.0, top: 780.0 };
        session.apply(PageEdit::Crop { page: 0, crop }).unwrap();
        let current = session.plan.clone(); let revision = session.revision;
        for invalid in [CropBox { left: f32::NAN, ..crop }, CropBox { right: f32::INFINITY, ..crop }, CropBox { right: 30.5, ..crop }, CropBox { bottom: 20.0, ..crop }, CropBox { top: 60.0, ..crop }] {
            assert!(session.apply(PageEdit::Crop { page: 0, crop: invalid }).is_err());
            assert_eq!(session.plan, current); assert_eq!(session.revision, revision);
        }
        assert!(session.apply(PageEdit::Crop { page: 6, crop }).is_err());
        session.apply(PageEdit::Move { from: 0, to: 5 }).unwrap();
        let output = Document::load_mem(&session.export(Some(&[0, 5])).unwrap()).unwrap();
        assert_eq!(visible_box(&output, output.get_pages()[&2]).unwrap(), crop);
        assert_eq!(visible_box(&output, output.get_pages()[&1]).unwrap(), visible_box(&document, document.get_pages()[&2]).unwrap());
        assert_eq!(output.get_page_content(output.get_pages()[&2]), document.get_page_content(first));
        assert_eq!(session.source, bytes);
    }
    #[test]
    fn reset_crop_many_restores_inherited_source_box_and_is_one_atomic_history_step() {
        let mut document = Document::load_mem(&sample()).unwrap();
        let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        for id in document.get_pages().values() {
            let page = document.get_object_mut(*id).unwrap().as_dict_mut().unwrap();
            page.remove(b"MediaBox"); page.remove(b"CropBox"); page.remove(b"Rotate");
        }
        let parent = document.get_object_mut(root).unwrap().as_dict_mut().unwrap();
        parent.set("MediaBox", vec![20.into(), 30.into(), 612.into(), 792.into()]);
        parent.set("CropBox", vec![0.into(), 50.into(), 600.into(), 900.into()]);
        parent.set("Rotate", 90);
        let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
        let source = bytes.clone();
        let source_document = Document::load_mem(&bytes).unwrap();
        let original_visible = visible_box(&source_document, source_document.get_pages()[&1]).unwrap();
        assert_eq!(original_visible, CropBox { left: 20.0, bottom: 50.0, right: 600.0, top: 792.0 });

        let first_crop = CropBox { left: 30.0, bottom: 60.0, right: 590.0, top: 780.0 };
        let third_crop = CropBox { left: 40.0, bottom: 70.0, right: 580.0, top: 770.0 };
        let mut session = EditSession::new(bytes, 6);
        session.apply(PageEdit::CropMany { crops: vec![(0, first_crop), (2, third_crop)] }).unwrap();
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        session.apply(PageEdit::Move { from: 0, to: 1 }).unwrap();
        let before_reset = session.plan.clone();
        let before_revision = session.revision;

        session.apply(PageEdit::ResetCropMany { pages: vec![0, 1] }).unwrap();
        let mut expected = before_reset.clone(); expected[0].crop = None; expected[1].crop = None;
        assert_eq!(session.plan, expected, "Only selected session crop fields may change");
        assert_eq!(session.revision, before_revision + 1); assert!(session.can_undo() && !session.can_redo());
        assert_eq!(session.source, source);

        let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
        let reset_page = output.get_pages()[&2];
        assert_eq!(visible_box(&output, reset_page).unwrap(), original_visible, "Reset must restore the source's inherited visible box");
        let raw_box = |key: &[u8]| output.get_dictionary(reset_page).unwrap().get(key).unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<_>>();
        assert_eq!(raw_box(b"MediaBox"), vec![20.0, 30.0, 612.0, 792.0], "Structural export must retain the exact inherited source MediaBox object");
        assert_eq!(raw_box(b"CropBox"), vec![0.0, 50.0, 600.0, 900.0], "Reset must retain the exact inherited source CropBox object, not its visible intersection");
        assert_eq!(visible_box(&output, output.get_pages()[&3]).unwrap(), third_crop, "An unselected session crop must remain");
        assert_eq!(output.get_dictionary(reset_page).unwrap().get(b"Rotate").unwrap().as_i64().unwrap(), 180, "Reset must preserve edited rotation");

        session.apply(PageEdit::Undo).unwrap(); assert_eq!(session.plan, before_reset); assert!(session.can_redo());
        let no_op_revision = session.revision; let no_op_dirty = session.dirty(); let no_op_undo = session.can_undo();
        session.apply(PageEdit::ResetCropMany { pages: vec![0] }).unwrap();
        assert_eq!(session.revision, no_op_revision); assert_eq!(session.dirty(), no_op_dirty); assert_eq!(session.can_undo(), no_op_undo); assert!(session.can_redo(), "A no-op must retain redo history");
        session.apply(PageEdit::Redo).unwrap(); assert_eq!(session.plan, expected);

        for pages in [vec![], vec![1, 0], vec![1, 1], vec![6]] {
            let plan = session.plan.clone(); let revision = session.revision;
            assert!(session.apply(PageEdit::ResetCropMany { pages }).is_err());
            assert_eq!(session.plan, plan); assert_eq!(session.revision, revision);
        }
        session.mark_saved();
        session.apply(PageEdit::ResetCropMany { pages: vec![2] }).unwrap(); assert!(session.dirty());
        session.apply(PageEdit::Undo).unwrap(); assert!(!session.dirty()); assert_eq!(session.plan, expected);
        assert_eq!(session.source, source);
    }
    #[test]
    fn crop_protected_malformed_and_unsupported_rotations_fail_before_mutation() {
        let crop = CropBox { left: 30.0, bottom: 60.0, right: 590.0, top: 780.0 };
        for kind in ["certified", "signature", "byte_range", "rotation", "boundary", "encrypted", "malformed", "page_count"] {
            let mut document = Document::load_mem(&sample()).unwrap();
            let first = document.get_pages()[&1];
            match kind {
                "certified" => { document.catalog_mut().unwrap().set("Perms", dictionary! {}); }
                "signature" => { document.add_object(dictionary! { "Type" => "Sig" }); }
                "byte_range" => { document.add_object(dictionary! { "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()] }); }
                "rotation" => document.get_object_mut(first).unwrap().as_dict_mut().unwrap().set("Rotate", 45),
                "boundary" => document.get_object_mut(first).unwrap().as_dict_mut().unwrap().set("CropBox", vec![0.into(), 0.into(), 0.into(), 10.into()]),
                "encrypted" => {
                    document.trailer.set("ID", vec![Object::string_literal("crop-test-id"), Object::string_literal("crop-test-id")]);
                    let encryption = lopdf::EncryptionVersion::V2 { document: &document, owner_password: "owner", user_password: "", key_length: 128, permissions: lopdf::Permissions::all() };
                    document.encrypt(&lopdf::EncryptionState::try_from(encryption).unwrap()).unwrap();
                }
                _ => {}
            }
            let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
            if kind == "malformed" { bytes = b"not a PDF".to_vec(); }
            let mut session = EditSession::new(bytes.clone(), if kind == "page_count" { 5 } else { 6 });
            let original = session.plan.clone();
            assert!(session.apply(PageEdit::Crop { page: 0, crop }).is_err(), "{kind}");
            assert!(session.apply(PageEdit::ResetCropMany { pages: vec![0] }).is_err(), "reset {kind}");
            assert_eq!(session.plan, original); assert_eq!(session.source, bytes); assert_eq!(session.revision, 0);
            assert!(!session.dirty()); assert!(!session.can_undo()); assert!(!session.can_redo());
        }
    }
    #[test]
    fn shared_page_objects_reject_rotation_and_export_without_mutation() {
        let mut document = Document::load_mem(&sample()).unwrap();
        let pages = document.get_pages();
        let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        let mut kids: Vec<_> = pages.values().copied().map(Object::Reference).collect();
        kids[1] = kids[0].clone();
        document.get_object_mut(root).unwrap().as_dict_mut().unwrap().set("Kids", kids);
        let mut source = Vec::new(); document.save_to(&mut source).unwrap();
        assert_eq!(Document::load_mem(&source).unwrap().get_pages().len(), 6);
        let mut session = EditSession::new(source.clone(), 6);
        let original_plan = session.plan.clone();
        let error = session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap_err();
        assert!(error.contains("repeats a page object"));
        assert!(session.export(None).unwrap_err().contains("repeats a page object"));
        assert!(session.export(Some(&[0])).is_err());
        assert_eq!(session.source, source);
        assert_eq!(session.plan, original_plan);
        assert_eq!(session.saved, original_plan);
        assert_eq!(session.revision, 0);
        assert!(!session.can_undo());
        assert!(!session.can_redo());
        assert!(!session.dirty());
        let mut ordinary = EditSession::new(sample(), 6);
        ordinary.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        assert!(ordinary.export(None).is_ok());
        assert_eq!(ordinary.plan[0].turns, 1);
        assert_eq!(ordinary.plan[1].turns, 0);
    }
    #[test]
    fn history_evicts_oldest_snapshots_and_preserves_current_source_and_saved_state() {
        let source = sample();
        let mut session = EditSession::new(source.clone(), 6);
        session.history_budget = snapshot_bytes(&session.plan) * 3;
        let saved = session.saved.clone();
        let mut states = vec![session.plan.clone()];
        for _ in 0..17 {
            session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
            states.push(session.plan.clone());
            assert_history_budget(&session);
        }
        assert_eq!(session.undo.len(), 3);
        assert_eq!(session.plan, states[17]);
        assert_eq!(session.source, source);
        assert_eq!(session.saved, saved);
        for index in (14..17).rev() {
            session.apply(PageEdit::Undo).unwrap();
            assert_eq!(session.plan, states[index]);
            assert_history_budget(&session);
        }
        assert!(!session.can_undo());
        assert!(session.apply(PageEdit::Undo).is_err());
        for state in states.iter().take(18).skip(15) {
            session.apply(PageEdit::Redo).unwrap();
            assert_eq!(&session.plan, state);
            assert_history_budget(&session);
        }
        assert!(!session.can_redo());
        assert_eq!(session.source, source);
        assert_eq!(session.saved, saved);
    }
    #[test]
    fn bounded_history_branches_clear_redo_and_keep_saved_baseline() {
        let mut session = EditSession::new(sample(), 6);
        session.history_budget = snapshot_bytes(&session.plan) * 2;
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        session.mark_saved();
        let saved = session.plan.clone();
        session.apply(PageEdit::Delete { pages: vec![1, 2, 3] }).unwrap();
        session.apply(PageEdit::Undo).unwrap();
        assert!(!session.dirty());
        assert!(session.can_redo());
        assert_history_budget(&session);
        session.apply(PageEdit::Rotate { pages: vec![1], clockwise: true }).unwrap();
        assert!(!session.can_redo());
        assert!(session.dirty());
        assert_eq!(session.saved, saved);
        assert_history_budget(&session);
        session.apply(PageEdit::Undo).unwrap();
        assert_eq!(session.plan, saved);
        assert!(!session.dirty());
        assert_history_budget(&session);
    }
    #[test]
    fn oversized_snapshot_is_dropped_without_rejecting_or_reverting_edit() {
        let source = sample();
        let mut session = EditSession::new(source.clone(), 6);
        session.history_budget = snapshot_bytes(&session.plan) - 1;
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        assert_eq!(session.plan[0].turns, 1);
        assert!(session.dirty());
        assert!(!session.can_undo());
        assert!(!session.can_redo());
        assert_eq!(session.source, source);
        assert_eq!(session.saved[0].turns, 0);
        assert_history_budget(&session);
    }
    #[test]
    fn history_accounts_for_reserved_capacity_and_both_stacks() {
        let mut session = EditSession::new(sample(), 6);
        let mut roomy = Vec::with_capacity(100);
        roomy.push(PageSpec { source: 0, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() });
        let roomy_bytes = snapshot_bytes(&roomy);
        assert!(roomy_bytes > std::mem::size_of::<PageSpec>() * roomy.len());
        let small = session.plan.clone();
        session.history_budget = snapshot_bytes(&small);
        session.undo.push_back(roomy);
        session.redo.push_back(small);
        session.history_bytes = roomy_bytes + session.history_budget;
        let current = session.plan.clone();
        session.trim_history();
        assert!(!session.can_undo());
        assert!(session.can_redo());
        assert_eq!(session.plan, current);
        assert_history_budget(&session);
        session.history_budget = 0;
        session.trim_history();
        assert!(!session.can_redo());
        assert_eq!(session.plan, current);
        assert_history_budget(&session);
    }
    #[test]
    fn undo_redo_and_branch_preserve_source() {
        let bytes = sample(); let mut session = EditSession::new(bytes.clone(), 6);
        session.apply(PageEdit::Rotate { pages: vec![0, 0], clockwise: true }).unwrap();
        assert_eq!(session.plan[0].turns, 1);
        session.apply(PageEdit::Delete { pages: vec![1, 3] }).unwrap();
        assert_eq!(session.plan.iter().map(|p| p.source).collect::<Vec<_>>(), vec![0, 2, 4, 5]);
        session.apply(PageEdit::Undo).unwrap(); assert_eq!(session.plan.len(), 6);
        session.apply(PageEdit::Redo).unwrap(); assert_eq!(session.plan.len(), 4);
        session.apply(PageEdit::Undo).unwrap();
        session.apply(PageEdit::Move { from: 5, to: 0 }).unwrap();
        assert!(!session.can_redo()); assert_eq!(session.source, bytes);
        assert!(session.apply(PageEdit::Delete { pages: (0..6).collect() }).is_err());
        assert!(session.apply(PageEdit::Rotate { pages: vec![99], clockwise: true }).is_err());
    }
    #[test]
    fn move_pages_gathers_a_selection_at_one_boundary_as_one_history_step() {
        let order = |session: &EditSession| session.plan.iter().map(|page| page.source).collect::<Vec<_>>();
        for (pages, before, expected) in [
            (vec![0, 1], 6, vec![2, 3, 4, 5, 0, 1]),
            (vec![4, 5], 0, vec![4, 5, 0, 1, 2, 3]),
            (vec![0, 2, 5], 4, vec![1, 3, 0, 2, 5, 4]),
            (vec![1, 4], 2, vec![0, 1, 4, 2, 3, 5]),
            (vec![3], 1, vec![0, 3, 1, 2, 4, 5]),
        ] {
            let bytes = sample(); let mut session = EditSession::new(bytes.clone(), 6);
            session.apply(PageEdit::MovePages { pages: pages.clone(), before }).unwrap();
            assert_eq!(order(&session), expected, "{pages:?} before {before}"); assert_eq!(session.revision, 1);
            session.apply(PageEdit::Undo).unwrap(); assert_eq!(order(&session), vec![0, 1, 2, 3, 4, 5]); assert!(!session.can_undo() && session.can_redo());
            session.apply(PageEdit::Redo).unwrap(); assert_eq!(order(&session), expected); assert_eq!(session.source, bytes);
        }
        let mut session = EditSession::new(sample(), 6);
        session.apply(PageEdit::Rotate { pages: vec![2], clockwise: true }).unwrap();
        session.apply(PageEdit::MovePages { pages: vec![0, 2], before: 6 }).unwrap();
        assert_eq!(session.plan[5].turns, 1, "a page keeps its own edits");
        let output = Document::load_mem(&session.export(None).unwrap()).unwrap(); let source = Document::load_mem(&sample()).unwrap();
        for (index, page) in session.plan.iter().enumerate() { assert_eq!(output.extract_text(&[index as u32 + 1]).unwrap(), source.extract_text(&[page.source as u32 + 1]).unwrap()); }
    }
    #[test]
    fn move_pages_refuses_bad_requests_and_ignores_no_ops() {
        let mut session = EditSession::new(sample(), 6);
        for (pages, before) in [(vec![], 0), (vec![1, 1], 0), (vec![2, 1], 0), (vec![5, 6], 0), (vec![usize::MAX], 0), (vec![0], 7), (vec![0], usize::MAX)] {
            assert!(session.apply(PageEdit::MovePages { pages: pages.clone(), before }).is_err(), "{pages:?} before {before}");
        }
        for (pages, before) in [(vec![1, 2], 1), (vec![1, 2], 2), (vec![1, 2], 3), ((0..6).collect(), 4), (vec![5], 6)] {
            session.apply(PageEdit::MovePages { pages, before }).unwrap();
        }
        assert_eq!(session.revision, 0); assert!(!session.dirty() && !session.can_undo());
        assert!(matches!(serde_json::from_str::<PageEdit>(r#"{"kind":"move_pages","pages":[0,2],"before":4}"#), Ok(PageEdit::MovePages { before: 4, .. })));
        for bad in [r#"{"kind":"move_pages","pages":[-1],"before":0}"#, r#"{"kind":"move_pages","pages":[0.5],"before":0}"#, r#"{"kind":"move_pages","pages":[0]}"#] { assert!(serde_json::from_str::<PageEdit>(bad).is_err()); }
    }
    #[test]
    fn output_preserves_order_rotation_text_and_safe_save() {
        let mut session = EditSession::new(sample(), 6);
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: false }).unwrap();
        session.apply(PageEdit::Move { from: 5, to: 0 }).unwrap();
        let bytes = session.export(Some(&[0, 1])).unwrap();
        let document = Document::load_mem(&bytes).unwrap();
        assert_eq!(document.get_pages().len(), 2);
        assert!(document.extract_text(&[1]).unwrap().contains("Ready for a real document"));
        assert!(document.extract_text(&[2]).unwrap().contains("A place for your PDFs"));
        let second = document.get_pages()[&2];
        assert_eq!(inherited(&document, second, b"Rotate").unwrap().unwrap().as_i64().unwrap(), 270);
        let folder = tempfile::tempdir().unwrap(); let path = folder.path().join("copy.pdf");
        write_new_file(&path, &bytes).unwrap(); assert!(write_new_file(&path, b"overwrite").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
    #[test]
    fn inherited_page_attributes_survive_reordering() {
        let mut document = Document::load_mem(&sample()).unwrap();
        let root = document.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        let first = document.get_pages()[&1];
        let resources = document.get_dictionary(first).unwrap().get(b"Resources").unwrap().clone();
        for id in document.get_pages().values() {
            let page = document.get_object_mut(*id).unwrap().as_dict_mut().unwrap();
            page.remove(b"Resources"); page.remove(b"MediaBox");
        }
        let parent = document.get_object_mut(root).unwrap().as_dict_mut().unwrap();
        parent.set("Resources", resources); parent.set("MediaBox", vec![0.into(), 0.into(), 612.into(), 792.into()]); parent.set("Rotate", 90);
        let mut bytes=Vec::new(); document.save_to(&mut bytes).unwrap();
        let mut session = EditSession::new(bytes, 6); session.apply(PageEdit::Move { from: 0, to: 5 }).unwrap();
        let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
        for id in output.get_pages().values() {
            assert!(output.get_dictionary(*id).unwrap().has(b"Resources"));
            assert_eq!(inherited(&output, *id, b"Rotate").unwrap().unwrap().as_i64().unwrap(), 90);
        }
    }
    #[test]
    fn parser_page_count_disagreement_blocks_edits_and_export() {
        for count in [5, 7] {
            let mut session = EditSession::new(sample(), count);
            let original = session.plan.clone();
            assert!(session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap_err().contains("disagree"));
            assert!(session.export(None).unwrap_err().contains("disagree"));
            assert!(session.export(Some(&[0])).unwrap_err().contains("disagree"));
            assert_eq!(session.plan, original); assert_eq!(session.revision, 0); assert!(!session.can_undo());
        }
        let mut valid = EditSession::new(sample(), 6);
        valid.apply(PageEdit::Delete { pages: vec![0] }).unwrap();
        assert_eq!(Document::load_mem(&valid.export(None).unwrap()).unwrap().get_pages().len(), 5);
    }
    #[test]
    fn extreme_rotations_export_without_overflow() {
        for rotation in [i64::MAX / 90 * 90, i64::MIN / 90 * 90] {
            let mut document = Document::load_mem(&sample()).unwrap();
            let first = document.get_pages()[&1];
            document.get_object_mut(first).unwrap().as_dict_mut().unwrap().set("Rotate", rotation);
            let mut source = Vec::new(); document.save_to(&mut source).unwrap();
            let mut session = EditSession::new(source, 6);
            session.apply(PageEdit::Rotate { pages: vec![0], clockwise: false }).unwrap();
            let output = Document::load_mem(&session.export(None).unwrap()).unwrap();
            let actual = inherited(&output, output.get_pages()[&1], b"Rotate").unwrap().unwrap().as_i64().unwrap();
            assert_eq!(actual, (rotation.rem_euclid(360) + 270) % 360);
        }
    }
    const ORPHAN: &[u8] = b"SM2ORPHAN42";
    const OLD_REVISION: &[u8] = b"SM2OLDREV42";
    const DELETED: &[u8] = b"SM2DELETED42";

    fn literal_pdf(objects: &[String], update: &[(u32, String)]) -> Vec<u8> {
        let mut bytes = b"%PDF-1.7\n".to_vec(); let mut offsets = Vec::new();
        for (index, body) in objects.iter().enumerate() { offsets.push(bytes.len()); bytes.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes()); }
        let startxref = bytes.len(); let size = objects.len() + 1;
        bytes.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
        for offset in offsets { bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes()); }
        bytes.extend_from_slice(format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{startxref}\n%%EOF\n").as_bytes());
        if update.is_empty() { return bytes; }
        let mut entries = Vec::new();
        for (number, body) in update { entries.push((*number, bytes.len())); bytes.extend_from_slice(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes()); }
        let next = bytes.len(); let size = update.iter().map(|(number, _)| *number as usize + 1).max().unwrap().max(size);
        bytes.extend_from_slice(b"xref\n");
        for (number, offset) in entries { bytes.extend_from_slice(format!("{number} 1\n{offset:010} 00000 n \n").as_bytes()); }
        bytes.extend_from_slice(format!("trailer\n<< /Size {size} /Root 1 0 R /Prev {startxref} >>\nstartxref\n{next}\n%%EOF\n").as_bytes());
        bytes
    }

    fn content(text: &str) -> String { let data = format!("BT /F1 12 Tf 20 100 Td ({text}) Tj ET"); format!("<< /Length {} >>\nstream\n{data}\nendstream", data.len()) }

    /// Two pages; object 8 is unreferenced and carries ORPHAN; an incremental update points page 1 at a
    /// new content stream, leaving the superseded one (object 5, OLD_REVISION) unreferenced.
    fn leaky_source() -> Vec<u8> {
        literal_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents 5 0 R >>".into(),
            content("SM2OLDREV42"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents 7 0 R >>".into(),
            content("page two"),
            content("SM2ORPHAN42"),
        ], &[
            (9, content("revised")),
            (4, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents 9 0 R >>".into()),
        ])
    }

    fn carries(bytes: &[u8], marker: &[u8]) -> bool {
        bytes.windows(marker.len()).any(|window| window == marker) || Document::load_mem(bytes).unwrap().objects.values().any(|object| matches!(object, Object::Stream(stream) if stream.decompressed_content().unwrap_or_else(|_| stream.content.clone()).windows(marker.len()).any(|window| window == marker)))
    }

    #[test]
    fn copies_never_carry_unreachable_source_objects() {
        let source = leaky_source();
        // Positive control: the source carries both markers, and a plain lopdf load and save (what
        // rotate, crop and comment copies did before) carries them into the copy.
        let mut unpruned = Vec::new(); Document::load_mem(&source).unwrap().save_to(&mut unpruned).unwrap();
        assert!(carries(&source, ORPHAN) && carries(&source, OLD_REVISION));
        assert!(carries(&unpruned, ORPHAN) && carries(&unpruned, OLD_REVISION), "the leak must exist without pruning, or this test proves nothing");
        let original = Document::load_mem(&source).unwrap();
        let original_pages: Vec<_> = original.get_pages().into_values().collect();
        let edits: [(&str, fn(&mut EditSession)); 4] = [
            ("rotate", |session| session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap()),
            ("crop", |session| session.apply(PageEdit::Crop { page: 0, crop: CropBox { left: 10.0, bottom: 10.0, right: 190.0, top: 190.0 } }).unwrap()),
            ("comment", |session| { let plan = session.proposed_comment(Some((0, CropBox { left: 40.0, bottom: 60.0, right: 70.0, top: 90.0 })), None, Some("note")).unwrap(); session.commit_comments(plan); }),
            ("move", |session| session.apply(PageEdit::Move { from: 1, to: 0 }).unwrap()),
        ];
        for (name, edit) in edits {
            let mut session = EditSession::new(source.clone(), 2);
            edit(&mut session);
            let mut outputs = vec![session.export(None).unwrap()];
            if let Some(noted) = session.note_source(&session.plan).unwrap() { outputs.push(noted); }
            for output in outputs {
                assert!(!carries(&output, ORPHAN) && !carries(&output, OLD_REVISION), "{name}: an unreachable source object reached the copy");
                let document = Document::load_mem(&output).unwrap();
                assert_eq!(document.get_pages().len(), 2, "{name}");
                for (index, spec) in session.plan.iter().enumerate() {
                    let page = document.get_pages()[&(index as u32 + 1)];
                    assert_eq!(document.get_page_content(page), original.get_page_content(original_pages[spec.source]), "{name}: page content must be unchanged");
                }
                assert!(document.extract_text(&[if name == "move" { 2 } else { 1 }]).unwrap().contains("revised"), "{name}");
            }
        }
    }

    #[test]
    fn removed_pages_referenced_from_kept_pages_or_the_catalog_do_not_survive_export() {
        let source = literal_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R /SMCustom 6 0 R /SMTree 2 0 R >>".into(),
            "<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents 5 0 R /SMLink [6 0 R 8 0 R 9 0 R 10 0 R 12 0 R 13 0 R] >>".into(),
            content("kept page"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents 7 0 R >>".into(),
            content("SM2DELETED42"),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest [6 0 R /Fit] >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /GoTo /D [6 0 R /Fit] >> >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A 11 0 R >>".into(),
            "<< /S /GoTo /D [6 0 R /XYZ 0 0 0] >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest [4 0 R /Fit] >>".into(),
            "<< /Title (bookmark-like) /Dest [6 0 R /Fit] >>".into(),
        ], &[]);
        let mut session = EditSession::new(source.clone(), 2);
        session.apply(PageEdit::Delete { pages: vec![1] }).unwrap();
        for output in [session.export(None).unwrap(), EditSession::new(source.clone(), 2).export(Some(&[0])).unwrap()] {
            assert!(!carries(&output, DELETED), "a removed page survived through a custom reference");
            let document = Document::load_mem(&output).unwrap();
            assert_eq!(document.get_pages().len(), 1);
            assert!(document.extract_text(&[1]).unwrap().contains("kept page"));
            assert_eq!(document.objects.values().filter(|object| object.as_dict().ok().and_then(|dict| dict.get(b"Type").ok()).and_then(|value| value.as_name().ok()) == Some(b"Page".as_slice())).count(), 1, "only the kept page object remains");
            // Link targets: no destination is left as [null ...]; links to the removed page are gone,
            // the link to the kept page keeps its destination, and a non-link keeps its other keys.
            let kept = document.get_pages()[&1];
            let mut links = Vec::new();
            for object in document.objects.values() {
                let Ok(dict) = object.as_dict() else { continue };
                for key in [b"Dest".as_slice(), b"D"] { if let Ok(destination) = dict.get(key) { assert_ne!(destination.as_array().unwrap().first(), Some(&Object::Null), "dead destination left as null"); } }
                if dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|name| name == b"Link") { links.push(dict.clone()); }
                if dict.get(b"Title").is_ok() { assert!(!dict.has(b"Dest"), "the dead /Dest is dropped, the dictionary kept"); }
            }
            assert_eq!(links.len(), 1, "only the link to the kept page remains");
            assert_eq!(links[0].get(b"Dest").unwrap().as_array().unwrap()[0], Object::Reference(kept));
            assert!(!document.objects.values().any(|object| object.as_dict().is_ok_and(|dict| dict.get(b"S").and_then(Object::as_name).is_ok_and(|name| name == b"GoTo"))), "dead GoTo actions are unreachable");
        }
    }

    #[test]
    fn page_reference_removal_resolves_indirect_destinations_keeps_bare_links_and_cleans_annots() {
        let source = literal_pdf(&[
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [4 0 R 6 0 R] /Count 2 >>".into(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents 5 0 R /Annots [8 0 R 9 0 R 10 0 R 11 0 R 12 0 R 13 0 R 17 0 R 18 0 R] >>".into(),
            content("kept page"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 3 0 R >> >> /Contents 7 0 R >>".into(),
            content("removed page"),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest 14 0 R >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A << /S /GoTo /D 14 0 R >> >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /A 15 0 R >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest [4 0 R /Fit] >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest [6 0 R /Fit] >>".into(),
            "[6 0 R /Fit]".into(),
            "<< /S /GoTo /D 14 0 R >>".into(),
            "[4 0 R /Fit]".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest 16 0 R >>".into(),
            "<< /Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest 16 0 R >>".into(),
        ], &[]);
        let mut document = Document::load_mem(&source).unwrap();
        let last = document.max_id;
        remove_page_references(&mut document, HashSet::from([(6, 0)]), last);
        let annots = document.get_dictionary((4, 0)).unwrap().get(b"Annots").unwrap().as_array().unwrap().clone();
        assert_eq!(annots, vec![Object::Reference((11, 0)), Object::Reference((12, 0)), Object::Reference((17, 0)), Object::Reference((18, 0))], "dead links leave no null behind in /Annots");
        for number in [8, 9, 10] {
            let link = document.get_dictionary((number, 0)).unwrap();
            assert!(!link.has(b"Dest") && !link.has(b"A"), "object {number}: an indirect destination to the removed page is dropped, not left as [null ...]");
        }
        assert!(document.get_dictionary((11, 0)).unwrap().get(b"Subtype").is_ok_and(|value| value.as_name().is_ok_and(|name| name == b"Link")), "a link that never had a destination or action is left untouched");
        for number in [17, 18] { assert_eq!(document.get_dictionary((number, 0)).unwrap().get(b"Dest").unwrap(), &Object::Reference((16, 0)), "link {number} keeps its indirect destination"); }
        assert_eq!(document.get_object((16, 0)).unwrap().as_array().unwrap()[0], Object::Reference((4, 0)), "the shared array to the kept page is intact");
        assert_eq!(document.get_dictionary((12, 0)).unwrap().get(b"Dest").unwrap().as_array().unwrap()[0], Object::Reference((4, 0)));
    }

    #[test]
    fn pruned_export_of_the_1500_page_fixture_stays_fast() {
        let source = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../test-corpus/synthetic-text-1500.pdf")).unwrap();
        let count = Document::load_mem(&source).unwrap().get_pages().len();
        let mut session = EditSession::new(source, count);
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        let (output, elapsed) = crate::test_cpu::cpu_timed(|| session.export(None).unwrap());
        eprintln!("SM2-PRUNE 1500-page rotate export: {elapsed:?}, {} bytes", output.len());
        assert_eq!(Document::load_mem(&output).unwrap().get_pages().len(), count);
        // Measured about 130 ms in a debug build; 5 s of processor time leaves room for a slower machine while
        // still catching a regression to a much slower walk.
        assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
    }

    #[test]
    fn unsupported_structures_fail_before_mutation() {
        let mut document = Document::load_mem(&sample()).unwrap();
        document.catalog_mut().unwrap().set("AcroForm", dictionary!{});
        let mut bytes=Vec::new(); document.save_to(&mut bytes).unwrap();
        let mut session=EditSession::new(bytes, 6);
        assert!(session.apply(PageEdit::Delete { pages: vec![0] }).is_err()); assert_eq!(session.plan.len(),6);
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap();
        let mut document=Document::load_mem(&sample()).unwrap(); document.catalog_mut().unwrap().set("Perms", dictionary!{});
        let mut bytes=Vec::new(); document.save_to(&mut bytes).unwrap();
        assert!(EditSession::new(bytes,6).export(None).is_err());
    }
    fn nested_pdf(depth: usize, dictionaries: bool) -> Vec<u8> {
        let (open, close) = if dictionaries { ("<< /K ", " >>") } else { ("[", "]") };
        let deep = format!("{}4 0 R{}", open.repeat(depth), close.repeat(depth));
        let bodies = ["<< /Type /Catalog /Pages 2 0 R >>".to_string(), "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200] >>".into(), "<< /Type /Page /Parent 2 0 R /Resources << >> /Deep 5 0 R >>".into(), "<< /Type /Page /Parent 2 0 R /Resources << >> >>".into(), deep];
        let mut pdf = b"%PDF-1.7\n".to_vec(); let mut offsets = Vec::new();
        for (index, body) in bodies.iter().enumerate() { offsets.push(pdf.len()); pdf.extend(format!("{} 0 obj\n{body}\nendobj\n", index + 1).bytes()); }
        let xref = pdf.len(); pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).bytes());
        for offset in offsets { pdf.extend(format!("{offset:010} 00000 n \n").bytes()); }
        pdf.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", bodies.len() + 1).bytes()); pdf
    }
    fn nesting(object: &Object) -> usize { match object { Object::Array(values) => 1 + values.iter().map(nesting).max().unwrap_or(0), Object::Dictionary(dict) => 1 + dict.iter().map(|(_, value)| nesting(value)).max().unwrap_or(0), _ => 0 } }
    #[test]
    fn hostile_nesting_depth_is_bounded_by_the_parser_and_save_copy_fits_the_production_stack() {
        // lopdf parses on rayon pool threads and pdf-worker parses trailers and content; both run on the 2 MiB
        // std default. Measured peak at 100 levels: ~1.95 MiB debug, <= 259 KiB release. Run everything on a
        // private pool: release at a quarter of production (asserts >= 4x margin), debug at twice production.
        const PRODUCTION_STACK: usize = 2 * 1024 * 1024;
        let stack = if cfg!(debug_assertions) { PRODUCTION_STACK * 2 } else { PRODUCTION_STACK / 4 };
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).stack_size(stack).thread_name(|index| format!("sm7-nesting-{index}")).build().unwrap();
        pool.install(|| {
            let wrap = |depth: usize, dictionaries: bool, leaf: &str| { let (open, close) = if dictionaries { ("<< /K ", " >>") } else { ("[", "]") }; format!("{}{leaf}{}", open.repeat(depth), close.repeat(depth)) };
            for dictionaries in [false, true] {
                let trailer = String::from_utf8(nested_pdf(1, dictionaries)).unwrap().replace("/Root 1 0 R >>", &format!("/Root 1 0 R /Deep {} >>", wrap(99, dictionaries, "1")));
                assert!(crate::pdf_load::load(trailer.as_bytes()).is_err(), "the bounded cross-reference walk does not vouch for it");
                let mut document = crate::pdf_load::load_unreconciled(trailer.as_bytes()).unwrap();
                assert_eq!(nesting(&Object::Dictionary(document.trailer.clone())), 100, "the trailer parses on the calling thread");
                document.save_to(&mut Vec::new()).unwrap();
                assert_eq!(lopdf::content::Content::decode(format!("{} Tj", wrap(100, dictionaries, "1")).as_bytes()).unwrap().operations.len(), 1);
                let _ = lopdf::content::Content::decode(format!("{} Tj", wrap(100_000, dictionaries, "1")).as_bytes());
                let loaded = |depth| crate::pdf_load::load(&nested_pdf(depth, dictionaries)).ok().and_then(|document| document.objects.get(&(5, 0)).map(nesting));
                assert_eq!(loaded(100), Some(100), "lopdf 0.45 accepts 100 levels of direct nesting");
                assert_eq!(loaded(101), None, "lopdf 0.45 must refuse a 101-level object; a parser upgrade that drops MAX_NESTING_DEPTH reopens unbounded recursion in null_references::scrub and the other Object walkers");
                let export = EditSession::new(nested_pdf(100, dictionaries), 2).export(Some(&[0])).unwrap();
                let copy = Document::load_mem(&export).unwrap();
                assert_eq!(copy.get_pages().len(), 1);
                let mut deepest = copy.objects.values().map(nesting).max().unwrap();
                assert!(deepest >= 100, "the deep object survives the save-copy");
                let mut value = copy.objects.values().find(|object| nesting(object) == deepest).unwrap();
                while deepest > 0 { value = match value { Object::Array(values) => &values[0], Object::Dictionary(dict) => dict.get(b"K").unwrap(), _ => unreachable!() }; deepest -= 1; }
                assert_eq!(value, &Object::Null, "scrub reached the bottom and nulled the removed page reference");
                for depth in [101, 100_000] { let _ = EditSession::new(nested_pdf(depth, dictionaries), 2).export(Some(&[0])); }
            }
        });
    }
}
