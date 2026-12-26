//! Redaction marks on many pages, saved as an image-only new copy.
//!
//! One page at a time: the PDF worker renders and blacks it in one step
//! (`raster_redaction::render_blacked`), the writer appends it to a private
//! part file, and its pixels are dropped before the next page is rendered. The
//! finished file is then checked from disk (`redaction_verify`), reopened in
//! PDFium and only then moved to the name the user chose.
//!
//! With text on, each blacked page is also read by the OCR engine
//! (`redaction_text`) and the words clear of its marks go into the copy as
//! invisible text. When that fails the job stops and says so; it never saves a
//! picture-only copy, or a mix, that the user did not choose.
//!
//! Before the job, `review` renders the marked pages once to find marks with
//! something running on past their edge. The job looks again and stops when it
//! finds one the user has not been shown.
//!
//! This is deliberately not built on the large OCR job: OCR renders pages as
//! printed, keeps a journal so it can resume, and replaces a bad page with a
//! white one. Here any problem at any point stops the whole job and nothing is
//! kept. The job folder holds the part file and nothing else: no source name,
//! destination, mark or hash. The one exception is the marker
//! `publish_noclobber` writes when the destination is on another drive, which
//! names the temporary copy beside it so that `sweep` can remove that too.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ocr_process::{OcrCancellation, OcrProcessRunner};
use crate::page_image::PageImageFormat;
use crate::raster_redaction::{clamp_mark, RasterRedactionRect, RedactionPage};
use crate::redaction_text::{over_limit, page_text, unclear, Engine, KeptText, Recognizer, TextStop, UNAVAILABLE};
use crate::redaction_verify::{verify_file, ExpectedPage, ExpectedWord, Verified};
use crate::searchable_pdf_stream::{hex, ImageOnlyWriter, StreamError, PUBLISH_TEMP_MARKER};
use crate::service::{PdfService, SavedCopy};

pub(crate) const MAX_PAGES: usize = 4_096;
pub(crate) const MAX_MARKS_PER_PAGE: usize = 256;
pub(crate) const MAX_MARKS: usize = 4_096;
/// The job folders' place in app data; not the large OCR folder, so an OCR scan never sees one.
pub(crate) const ROOT_NAME: &str = "redaction-jobs";
const CANCELLED: &str = "Redaction was cancelled. Nothing was saved.";
const TOO_LARGE: &str = "The redacted copy would be larger than the space left for open PDFs (1 GiB for one file, 4 GiB in total). Nothing was saved.";
/// The size is projected once this many pages are written (or all of them).
const PROJECTION_PAGES: usize = 16;

/// The marks on one page, by its place in the current page order.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PageMarks {
    pub(crate) page: u32,
    pub(crate) rectangles: Vec<RasterRedactionRect>,
}

/// One mark: its page's place in the current page order and its place in that page's list.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct MarkRef { pub(crate) page: u32, pub(crate) mark: u32 }

/// What the user has to see before a copy is made.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    /// Marks with something running on past their edge. A yes or no per mark; nothing about what it is.
    pub(crate) edges: Vec<MarkRef>,
    /// Pages whose picture is too large for the OCR engine.
    pub(crate) too_large: Vec<u32>,
    /// Marked pages that get no text because they are tilted too far, or too dark to tell.
    pub(crate) unclear: Vec<u32>,
    pub(crate) text_available: bool,
}

/// How a job ended when nothing went wrong with the copy itself.
#[derive(Serialize)]
#[cfg_attr(test, derive(Debug))]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum Outcome {
    /// `searchable`: the copy has a text layer. `image_only`: its pages without one because of their size or tilt.
    Saved { saved: SavedCopy, searchable: bool, left_out: u32, image_only: Vec<u32> },
    /// Text was asked for and could not be made. Nothing was saved.
    TextFailed { reason: String },
}

/// What the worker answers to a redaction request: every page of the copy, in order.
#[derive(Debug)]
pub(crate) struct RedactionPlan {
    pub(crate) pages: Vec<RedactionPage>,
    /// The largest copy that could still be opened next to the PDFs that are open now.
    pub(crate) size_cap: u64,
    pub(crate) suggested_name: String,
}

/// Every limit that can be known before rendering, checked before anything is rendered or written.
pub(crate) fn plan_pages(sizes: &[(f32, f32)], marks: &[PageMarks]) -> Result<Vec<RedactionPage>, String> {
    if sizes.is_empty() || sizes.len() > MAX_PAGES { return Err("Redaction supports 1 to 4,096 current pages.".into()); }
    if marks.is_empty() { return Err("Mark at least one area to redact.".into()); }
    if marks.iter().map(|page| page.rectangles.len()).sum::<usize>() > MAX_MARKS { return Err("Redaction supports up to 4,096 marked areas in one copy.".into()); }
    let mut pages = Vec::with_capacity(sizes.len());
    let (mut too_long, mut too_large, mut unusable) = (Vec::new(), Vec::new(), Vec::new());
    for (index, &(page_width, page_height)) in sizes.iter().enumerate() {
        match crate::page_image::dimensions(page_width, page_height, 150, PageImageFormat::Png) {
            Ok(dimensions) => pages.push(RedactionPage { page_width, page_height, image_width: dimensions.width, image_height: dimensions.height, marks: Vec::new() }),
            Err(reason) => (if reason.contains("edge limit") { &mut too_long } else if reason.contains("limit") { &mut too_large } else { &mut unusable }).push((index + 1).to_string()),
        }
    }
    let refused = [("Pages with a side over 16,384 pixels at 150 DPI (about 109 inches)", too_long), ("Pages over 32 megapixels at 150 DPI", too_large), ("Pages without a usable size", unusable)]
        .iter().filter(|(_, pages)| !pages.is_empty()).map(|(reason, pages)| format!("{reason}: {}.", pages.join(", "))).collect::<Vec<_>>();
    if !refused.is_empty() { return Err(format!("Some pages cannot be copied. {} Nothing was saved.", refused.join(" "))); }
    for PageMarks { page, rectangles } in marks {
        let label = u64::from(*page) + 1;
        let planned = pages.get_mut(*page as usize).ok_or("A redaction page is out of range.")?;
        if rectangles.is_empty() || rectangles.len() > MAX_MARKS_PER_PAGE { return Err(format!("Page {label} needs 1 to 256 marked areas.")); }
        if !planned.marks.is_empty() { return Err(format!("Page {label} is listed twice.")); }
        for rectangle in rectangles { clamp_mark(planned.page_width, planned.page_height, *rectangle).map_err(|problem| format!("Page {label}: {problem}"))?; }
        planned.marks = rectangles.clone();
    }
    Ok(pages)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase { Reviewing, Pages, Checking, Saving }

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Progress {
    pub(crate) phase: Phase,
    pub(crate) pages_done: u32,
    pub(crate) page_count: u32,
    pub(crate) bytes_written: u64,
    pub(crate) projected_bytes: Option<u64>,
}

struct State { cancelled: bool, committed: bool, progress: Progress }

/// Progress and cancel for one job. Cancel works until the moment before the finished file gets its name.
pub(crate) struct Control { state: Mutex<State>, recognition: OcrCancellation }

impl Control {
    pub(crate) fn new() -> Self {
        Self { state: Mutex::new(State { cancelled: false, committed: false, progress: Progress { phase: Phase::Pages, pages_done: 0, page_count: 0, bytes_written: 0, projected_bytes: None } }), recognition: OcrCancellation::default() }
    }
    fn lock(&self) -> MutexGuard<'_, State> { self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) }
    pub(crate) fn progress(&self) -> Progress { self.lock().progress.clone() }
    pub(crate) fn recognition(&self) -> &OcrCancellation { &self.recognition }
    fn update(&self, change: impl FnOnce(&mut Progress)) { change(&mut self.lock().progress); }
    pub(crate) fn check(&self) -> Result<(), String> { if self.lock().cancelled { Err(CANCELLED.into()) } else { Ok(()) } }
    /// False when the copy already has its name.
    pub(crate) fn cancel(&self) -> bool { let mut state = self.lock(); if !state.committed { state.cancelled = true; self.recognition.cancel(); } state.cancelled }
    /// Runs immediately before the rename; after it a cancel comes too late.
    pub(crate) fn commit(&self) -> Result<(), String> { let mut state = self.lock(); if state.cancelled { return Err(CANCELLED.into()); } state.committed = true; Ok(()) }
}

/// The points at which a test can make a job fail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stage { Render(u32), Encode(u32), Written(u32), Verify(u32), Publish }

pub(crate) struct JobRequest {
    pub(crate) id: u64,
    pub(crate) revision: u64,
    pub(crate) marks: Vec<PageMarks>,
    pub(crate) destination: PathBuf,
    /// None for a copy that is only pictures.
    pub(crate) text: Option<TextRequest>,
    pub(crate) reviewed: Reviewed,
}

/// Text in the copy: who recognises it, and the pages the user agreed to have without it. These must be exactly the
/// pages that are too large for the engine.
pub(crate) struct TextRequest { pub(crate) recognizer: Box<dyn Recognizer + Send>, pub(crate) image_only: Vec<u32> }

/// The marks whose edge warning the user has been shown.
pub(crate) enum Reviewed { Marks(Vec<MarkRef>), #[cfg(test)] Unchecked }

impl Reviewed {
    fn covers(&self, mark: MarkRef) -> bool { match self { Self::Marks(marks) => marks.contains(&mark), #[cfg(test)] Self::Unchecked => true } }
}

/// A checked copy on its way to its name. The worker reads it once more, compares it with what was checked, and
/// opens exactly those bytes as the new tab.
pub(crate) struct FinishedRedaction {
    pub(crate) id: u64,
    pub(crate) revision: u64,
    pub(crate) pages: Vec<RedactionPage>,
    /// Per page, the characters of the words its text layer holds. Empty for a page that is only a picture.
    pub(crate) words: Vec<String>,
    pub(crate) file: PathBuf,
    pub(crate) destination: PathBuf,
    pub(crate) control: Arc<Control>,
    verified: Verified,
}

impl FinishedRedaction {
    #[cfg(test)]
    pub(crate) fn for_test(id: u64, revision: u64, pages: Vec<RedactionPage>, words: Vec<String>, file: PathBuf, destination: PathBuf, verified: Verified) -> Self {
        Self { id, revision, pages, words, file, destination, control: Arc::new(Control::new()), verified }
    }
    pub(crate) fn read_checked(&self) -> Result<Vec<u8>, String> {
        let bytes = crate::open_limits::read_bounded(&self.file, crate::open_limits::MAX_OPEN_SOURCE_BYTES)?;
        let same = bytes.len() as u64 == self.verified.bytes && <[u8; 32]>::from(Sha256::digest(&bytes)) == self.verified.sha256;
        if same { Ok(bytes) } else { Err("The redacted copy changed after it was checked. Nothing was saved.".into()) }
    }
    /// Gives the file its name, never replacing a file. Cancel is checked immediately before.
    pub(crate) fn publish(&self) -> Result<(), String> {
        crate::searchable_pdf_stream::publish_noclobber(&self.file, &self.destination, || self.control.commit()).map_err(message)
    }
}

/// The system's own text for a write error is left out: on a save to another drive it names the destination folder.
fn message(error: StreamError) -> String {
    match error {
        StreamError::Io(_) => "Could not write the redacted copy. Check that the drive has free space and that you can save in the chosen folder. Nothing was saved.".into(),
        StreamError::SizeLimit => TOO_LARGE.into(),
        StreamError::DestinationExists => "That file already exists. Choose a new filename; a redacted copy never replaces a file.".into(),
        StreamError::Unusable(detail) | StreamError::Invalid(detail) | StreamError::CheckFailed(detail) | StreamError::NotCommitted(detail) => detail,
    }
}

/// Whether no character box PDFium reports (left, bottom, right, top in page space) reaches into a mark.
pub(crate) fn boxes_clear_of_marks(page: &RedactionPage, boxes: &[[f32; 4]]) -> bool {
    let marks = page.marks.iter().map(|mark| [f64::from(mark.x), f64::from(mark.y), f64::from(mark.x) + f64::from(mark.width), f64::from(mark.y) + f64::from(mark.height)]).collect::<Vec<_>>();
    boxes.iter().all(|bounds| {
        let [left, bottom, right, top] = bounds.map(f64::from);
        let (from, to) = (f64::from(page.page_height) - top, f64::from(page.page_height) - bottom);
        marks.iter().all(|&[x0, y0, x1, y1]| right <= x0 || left >= x1 || to <= y0 || from >= y1)
    })
}

fn too_large(pages: &[RedactionPage]) -> Vec<u32> { pages.iter().enumerate().filter(|(_, page)| over_limit(page)).map(|(index, _)| index as u32).collect() }

fn continued(page: u32, blacked: &crate::raster_redaction::BlackedPage) -> impl Iterator<Item = MarkRef> + '_ {
    blacked.continues().iter().enumerate().filter(|(_, continues)| **continues).map(move |(mark, _)| MarkRef { page, mark: mark as u32 })
}

/// Looks at every marked page once and lists what the user has to see before the copy is made. Writes nothing.
pub(crate) fn review(service: &PdfService, id: u64, revision: u64, marks: Vec<PageMarks>, text_available: bool, control: &Control) -> Result<Review, String> {
    let plan = service.redaction_plan_blocking(id, revision, marks, None)?;
    let marked = plan.pages.iter().enumerate().filter(|(_, page)| !page.marks.is_empty()).collect::<Vec<_>>();
    control.update(|progress| { progress.phase = Phase::Reviewing; progress.page_count = marked.len() as u32; });
    let (mut edges, mut tilted) = (Vec::new(), Vec::new());
    for (done, (index, page)) in marked.into_iter().enumerate() {
        control.check()?;
        let blacked = service.redaction_page_blocking(id, revision, index as u32, page.clone())?;
        edges.extend(continued(index as u32, &blacked));
        if text_available && !over_limit(page) && unclear(&blacked).map_err(|_| "This page could not be looked at. Nothing was saved.")? { tilted.push(index as u32); }
        control.update(|progress| progress.pages_done = done as u32 + 1);
    }
    control.check()?;
    Ok(Review { edges, too_large: too_large(&plan.pages), unclear: tilted, text_available })
}

/// Runs one job to the end. On any error, cancel or panic the part file and its folder are gone when this returns.
pub(crate) fn run_job(service: &PdfService, root: &Path, request: JobRequest, control: &Arc<Control>, at: &dyn Fn(Stage) -> Result<(), String>) -> Result<Outcome, String> {
    let JobRequest { id, revision, marks, destination, text, reviewed } = request;
    validate_destination(&destination, root.parent().unwrap_or(root))?;
    let plan = service.redaction_plan_blocking(id, revision, marks, Some(destination.clone()))?;
    let page_count = plan.pages.len();
    let mut image_only = if text.is_some() { too_large(&plan.pages) } else { Vec::new() };
    if text.as_ref().is_some_and(|text| text.image_only != image_only) { return Err("The pages that are too large to be made searchable are not the ones in the review. Review the redaction again. Nothing was saved.".into()); }
    let (mut left_out, mut searchable, mut words, mut characters) = (0, false, Vec::with_capacity(page_count), std::collections::HashSet::new());
    control.update(|progress| progress.page_count = page_count as u32);
    let folder = JobFolder::create(root)?;
    let mut writer = ImageOnlyWriter::create(&folder.path, page_count as u32, plan.size_cap).map_err(message)?;
    let mut expected = Vec::with_capacity(page_count);
    for (index, page) in plan.pages.iter().enumerate() {
        let number = index as u32;
        control.check()?;
        at(Stage::Render(number))?;
        let blacked = service.redaction_page_blocking(id, revision, number, page.clone())?;
        control.check()?;
        if continued(number, &blacked).any(|mark| !reviewed.covers(mark)) { return Err(format!("Something continues past the edge of a box on page {} that was not in the review. Review the redaction again. Nothing was saved.", index + 1)); }
        let kept = match &text {
            Some(text) if !image_only.contains(&number) => match page_text(&blacked, text.recognizer.as_ref()) {
                Ok(kept) => Some(kept),
                Err(TextStop::Cancelled) => return Err(CANCELLED.into()),
                Err(TextStop::Failed(reason)) => { control.check()?; return Ok(Outcome::TextFailed { reason: format!("{reason} (Page {}.)", index + 1) }); }
            },
            _ => None,
        };
        if kept.as_ref().is_some_and(KeptText::unclear) { image_only.push(number); }
        let kept_words = kept.as_ref().map_or(&[][..], KeptText::words);
        characters.extend(kept_words.iter().flat_map(|word| word.text.chars()));
        if characters.len() > crate::searchable_pdf::MAX_SEARCHABLE_DISTINCT_CHARS { return Ok(Outcome::TextFailed { reason: format!("The recognised text has too many different characters. (Page {}.)", index + 1) }); }
        left_out += kept.as_ref().map_or(0, KeptText::left_out);
        searchable |= !kept_words.is_empty();
        words.push(kept_words.iter().map(|word| word.text.as_str()).collect::<String>());
        control.check()?;
        at(Stage::Encode(number))?;
        writer.append_with_text(number, &blacked, kept.as_ref()).map_err(message)?;
        at(Stage::Written(number))?;
        expected.push(ExpectedPage {
            page_width: page.page_width, page_height: page.page_height, image_width: page.image_width, image_height: page.image_height,
            marks: page.marks.iter().map(|mark| [mark.x, mark.y, mark.width, mark.height]).collect(),
            pixels_sha256: blacked.pixels_sha256(),
            words: kept_words.iter().map(|word| ExpectedWord { left: word.x, top: word.y, width: word.width, height: word.height, text: word.text.clone() }).collect(),
        });
        drop(blacked);
        let done = index + 1;
        let written = writer.bytes_written();
        let projected = (done >= PROJECTION_PAGES || done == page_count).then(|| (u128::from(written) * page_count as u128 / done as u128) as u64);
        control.update(|progress| { progress.pages_done = done as u32; progress.bytes_written = written; progress.projected_bytes = projected; });
        // Pages differ, so a projection a little over the limit goes on; the writer itself stops at the limit.
        if projected.is_some_and(|bytes| bytes / 2 > plan.size_cap) { return Err(TOO_LARGE.into()); }
    }
    drop(text);
    let file = writer.finish().map_err(message)?;
    control.update(|progress| { progress.phase = Phase::Checking; progress.pages_done = 0; });
    let verified = verify_file(&file, &expected, |page| {
        control.check()?;
        at(Stage::Verify(page))?;
        control.update(|progress| progress.pages_done = page);
        Ok(())
    }).map_err(|error| if error.ends_with("Nothing was saved.") { error } else { format!("{error} Nothing was saved.") })?;
    control.update(|progress| { progress.phase = Phase::Saving; progress.pages_done = page_count as u32; });
    at(Stage::Publish)?;
    control.check()?;
    let saved = service.publish_redaction_blocking(FinishedRedaction { id, revision, pages: plan.pages, words, file, destination, control: control.clone(), verified })?;
    image_only.sort_unstable();
    Ok(Outcome::Saved { saved, searchable, left_out, image_only })
}

/// An absolute `.pdf` path in an existing folder outside app data, where no file exists yet.
pub(crate) fn validate_destination(destination: &Path, app_data: &Path) -> Result<(), String> {
    let folder = destination.parent().filter(|_| destination.is_absolute()).ok_or("Choose an output folder.")?;
    if !destination.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) { return Err("The output filename must end in .pdf.".into()); }
    let folder = folder.canonicalize().map_err(|_| "The output folder is not available.")?;
    if app_data.canonicalize().is_ok_and(|private| folder.starts_with(private)) { return Err("Choose a folder outside the app's own data folder.".into()); }
    if destination.exists() { return Err(message(StreamError::DestinationExists)); }
    Ok(())
}

/// Whether two paths name the same file, also when neither exists any more.
pub(crate) fn same_path(first: &Path, second: &Path) -> bool {
    let normal = |path: &Path| {
        let folder = path.parent().and_then(|folder| folder.canonicalize().ok()).or_else(|| path.parent().map(Path::to_path_buf)).unwrap_or_default();
        folder.join(path.file_name().unwrap_or_default()).to_string_lossy().to_lowercase()
    };
    normal(first) == normal(second)
}

/// A job's folder and the lock beside it that says the job is alive. The lock is opened without sharing and is
/// deleted by Windows when its handle closes, also when the app is killed.
struct JobFolder { path: PathBuf, _lock: File }

fn is_job_name(name: &str) -> bool { name.len() == 24 && name.bytes().all(|byte| byte.is_ascii_hexdigit()) }

impl JobFolder {
    fn create(root: &Path) -> Result<Self, String> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Foundation::GENERIC_WRITE;
        use windows::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE};
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let failed = |error: std::io::Error| format!("Could not create the redaction work folder: {error}");
        std::fs::create_dir_all(root).map_err(failed)?;
        let unique = format!("{:?}|{}|{}", std::time::SystemTime::now(), std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let path = root.join(hex(&Sha256::digest(unique.as_bytes())[..12]));
        let lock = std::fs::OpenOptions::new().write(true).create_new(true).access_mode(GENERIC_WRITE.0 | DELETE.0).share_mode(0).custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0).open(path.with_extension("lock")).map_err(failed)?;
        std::fs::create_dir(&path).map_err(failed)?;
        Ok(Self { path, _lock: lock })
    }
}

impl Drop for JobFolder {
    fn drop(&mut self) { remove_folder(&self.path); }
}

/// Removes a job folder. A virus scanner may hold a new file for a moment, so it tries for up to a second; what is
/// left after that holds only blacked pages and goes at the next start.
fn remove_folder(path: &Path) {
    remove_publish_temp(path);
    for _ in 0..20 {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
}

/// Removes the temporary copy that a publish to another drive left beside its destination when it was cut short. Only
/// a regular file with exactly the name shape `tempfile` gives (`.tmp` and six letters or digits) is ever removed.
pub(crate) fn remove_publish_temp(folder: &Path) {
    let Ok(text) = crate::open_limits::read_bounded(&folder.join(PUBLISH_TEMP_MARKER), 8 * 1024).and_then(|bytes| String::from_utf8(bytes).map_err(|error| error.to_string())) else { return };
    let temporary = PathBuf::from(text);
    let shaped = temporary.file_name().and_then(|name| name.to_str()).and_then(|name| name.strip_prefix(".tmp")).is_some_and(|rest| rest.len() == 6 && rest.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    if temporary.is_absolute() && shaped && std::fs::symlink_metadata(&temporary).is_ok_and(|metadata| metadata.is_file()) { let _ = std::fs::remove_file(&temporary); }
}

/// Startup cleanup: removes every job folder whose job is no longer running, at once. A folder whose lock is held
/// belongs to a job in another window of the app and stays.
pub(crate) fn sweep(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.strip_suffix(".lock").is_some_and(is_job_name) { let _ = std::fs::remove_file(&path); continue; }
        let folder = std::fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
        if !folder || !is_job_name(name) { continue; }
        let running = match File::open(path.with_extension("lock")) { Ok(_) => false, Err(error) => error.kind() != std::io::ErrorKind::NotFound };
        if !running { remove_folder(&path); }
    }
}

/// The app's one redaction job at a time.
#[derive(Clone)]
pub(crate) struct RedactionJobs { root: PathBuf, resources: PathBuf, active: Arc<Mutex<Option<Arc<Control>>>> }

struct Active { jobs: RedactionJobs, control: Arc<Control> }

impl Drop for Active {
    fn drop(&mut self) { *self.jobs.lock() = None; }
}

impl RedactionJobs {
    pub(crate) fn new(root: PathBuf, resources: PathBuf) -> Self { sweep(&root); Self { root, resources, active: Arc::new(Mutex::new(None)) } }
    fn lock(&self) -> MutexGuard<'_, Option<Arc<Control>>> { self.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) }
    fn begin(&self) -> Result<Active, String> {
        let mut active = self.lock();
        if active.is_some() { return Err("A redacted copy is already being created.".into()); }
        let control = Arc::new(Control::new());
        *active = Some(control.clone());
        Ok(Active { jobs: self.clone(), control })
    }
    pub(crate) fn progress(&self) -> Option<Progress> { self.lock().as_ref().map(|control| control.progress()) }
    pub(crate) fn cancel(&self) -> bool { self.lock().as_ref().is_some_and(|control| control.cancel()) }
    async fn review(&self, service: PdfService, id: u64, revision: u64, marks: Vec<PageMarks>) -> Result<Review, String> {
        let active = self.begin()?;
        let resources = self.resources.clone();
        tauri::async_runtime::spawn_blocking(move || { let active = active; review(&service, id, revision, marks, engine(&resources).is_some(), &active.control) })
            .await.map_err(|_| "Redaction stopped unexpectedly. Nothing was saved.".to_owned())?
    }
    /// `text`: the pages to leave without text when the copy is to be searchable. The engine is held for the whole job.
    async fn redact(&self, service: PdfService, mut request: JobRequest, text: Option<Vec<u32>>) -> Result<Outcome, String> {
        let active = self.begin()?;
        let (root, resources) = (self.root.clone(), self.resources.clone());
        tauri::async_runtime::spawn_blocking(move || {
            let active = active;
            if let Some(image_only) = text {
                match engine(&resources).ok_or(TextStop::Failed(UNAVAILABLE)).and_then(|runner| Engine::begin(runner, active.control.recognition())) {
                    Ok(engine) => request.text = Some(TextRequest { recognizer: Box::new(engine), image_only }),
                    Err(TextStop::Cancelled) => return Err(CANCELLED.into()),
                    Err(TextStop::Failed(reason)) => return Ok(Outcome::TextFailed { reason: reason.into() }),
                }
            }
            run_job(&service, &root, request, &active.control, &|_| Ok(()))
        }).await.map_err(|_| "Redaction stopped unexpectedly. Nothing was saved.".to_owned())?
    }
}

fn engine(resources: &Path) -> Option<OcrProcessRunner> { crate::ocr_commands::configured_runner(resources).ok().flatten() }

/// What the panel's review shows: marks with something past their edge, pages too large for OCR, and whether OCR works.
#[tauri::command]
pub(crate) async fn review_redaction(service: tauri::State<'_, PdfService>, jobs: tauri::State<'_, RedactionJobs>, id: u64, revision: u64, pages: Vec<PageMarks>) -> Result<Review, String> {
    jobs.review(service.inner().clone(), id, revision, pages).await
}

/// `reviewed`: the marks the review listed. `searchable`: null for a copy of pictures only, otherwise the pages the
/// user agreed to leave without text.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn redact_document(app: tauri::AppHandle, service: tauri::State<'_, PdfService>, jobs: tauri::State<'_, RedactionJobs>, id: u64, revision: u64, pages: Vec<PageMarks>, reviewed: Vec<MarkRef>, searchable: Option<Vec<u32>>) -> Result<Option<Outcome>, String> {
    use tauri::Manager;
    let plan = service.redaction_plan(id, revision, pages.clone(), None).await?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save a redacted raster copy").add_filter("PDF documents", &["pdf"]).set_file_name(plan.suggested_name).save_file()).await.map_err(|error| error.to_string())?;
    match path { Some(destination) => jobs.redact(service.inner().clone(), JobRequest { id, revision, marks: pages, destination, text: None, reviewed: Reviewed::Marks(reviewed) }, searchable).await.map(Some), None => Ok(None) }
}

#[tauri::command]
pub(crate) fn redaction_progress(jobs: tauri::State<'_, RedactionJobs>) -> Option<Progress> { jobs.progress() }

#[tauri::command]
pub(crate) fn cancel_redaction(jobs: tauri::State<'_, RedactionJobs>) -> bool { jobs.cancel() }

#[cfg(test)]
#[path = "redaction_job_tests.rs"]
pub(crate) mod tests;
