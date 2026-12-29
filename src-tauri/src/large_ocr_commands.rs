//! App wiring for large-document OCR jobs: the in-process page source (the
//! existing PDFium worker), the Tesseract recogniser, the one-job registry and
//! the job folder in app data. SM5's isolated render helper can replace
//! `InProcessSource` behind the same `PageSource` trait.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::job_lock;
use crate::large_ocr_job::{
    automatic_workers, partly_discarded, remove_job_folder, run_job, unfinished_jobs, usable_pages, JobControl, JobOutcome, JobProgress, JobSettings, JobStart, JobState,
    PageError, PageRecognizer, PageReport, PageSource, PauseReason, RenderedPage, LEFT_OVER,
};
use crate::ocr::{OcrJobRaster, OcrJobSource, OcrPageRequest};
use crate::ocr_process::{OcrCancellation, OcrOperation, OcrProcessError, OcrProcessRunner};
use crate::searchable_pdf_stream::{hex, sha256, JobManifest, PageIssue, MANIFEST_FILE, MANIFEST_FORMAT};
use crate::service::PdfService;

const UNAVAILABLE: &str = "OCR is not available in this build.";
const IN_USE: &str = "That OCR job is running in another window.";
const BEING_DISCARDED: &str = "This OCR job is being discarded.";
const PARTS_UNKNOWN: &str = "The record of the parts of this copy cannot be read, so some parts may already be saved.";
const NO_SAVED_JOB: &str = "There is no saved OCR progress to resume.";

struct InProcessSource {
    service: PdfService,
    document_id: u64,
    revision: u64,
    sizes: Vec<(f32, f32)>,
    operation: Arc<OcrOperation>,
    render_slot: Mutex<()>,
}

impl PageSource for InProcessSource {
    fn page_size(&self, page: u32) -> Result<(f32, f32), PageError> {
        self.sizes.get(page as usize).copied().ok_or_else(|| PageError::Job(PauseReason::Document("OCR page is out of range".into())))
    }

    fn render(&self, page: u32, cancellation: &OcrCancellation) -> Result<RenderedPage, PageError> {
        let _one_render_at_a_time = self.render_slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if cancellation.is_cancelled() { return Err(PageError::Cancelled); }
        let page = u16::try_from(page).map_err(|_| PageError::Job(PauseReason::Document("OCR page is out of range".into())))?;
        let request = OcrPageRequest { document_id: self.document_id, revision: self.revision, page };
        match self.service.ocr_job_raster_blocking(request, cancellation.clone(), self.operation.worker_hold()) {
            Ok(OcrJobRaster::Raster(raster, reduced_resolution)) => Ok(RenderedPage {
                width: raster.width, height: raster.height, page_width: raster.page_width, page_height: raster.page_height,
                p6: raster.p6, reduced_resolution,
            }),
            Ok(OcrJobRaster::PageFailed(message)) => Err(PageError::Page(PageIssue::RenderFailed, message)),
            Err(_) if cancellation.is_cancelled() => Err(PageError::Cancelled),
            Err(message) => Err(PageError::Job(PauseReason::Document(message))),
        }
    }
}

pub(crate) struct TesseractRecognizer {
    pub(crate) runner: OcrProcessRunner,
    pub(crate) operation: Arc<OcrOperation>,
}

impl PageRecognizer for TesseractRecognizer {
    fn recognize_tsv(&self, p6: &[u8], _cancellation: &OcrCancellation) -> Result<(String, crate::ocr_preprocess::Skew), PageError> {
        match self.runner.recognize_p6_tsv_background(p6, &self.operation) {
            Ok(output) => Ok((output.text, output.skew)),
            Err(OcrProcessError::Cancelled) => Err(PageError::Cancelled),
            Err(OcrProcessError::TimedOut) => Err(PageError::Page(PageIssue::TimedOut, "timed out".into())),
            Err(OcrProcessError::InvalidInput(message)) => Err(PageError::Page(PageIssue::EngineOutputRefused, message)),
            Err(OcrProcessError::Busy) => Err(PageError::Job(PauseReason::EngineFailing("OCR is already running.".into()))),
            Err(OcrProcessError::InvalidAsset(message) | OcrProcessError::AssetIntegrity(message)) => Err(PageError::Job(PauseReason::EngineFailing(message))),
            Err(OcrProcessError::Document(message)) => Err(PageError::Job(PauseReason::Document(message))),
            Err(error) => Err(PageError::Page(PageIssue::EngineStopped, error.to_string())),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LargeOcrJobStatus {
    pub(crate) job: String,
    pub(crate) source_name: String,
    pub(crate) destination: String,
    pub(crate) running: bool,
    pub(crate) progress: JobProgress,
    pub(crate) pause_reason: Option<PauseReason>,
    pub(crate) report: Vec<PageReport>,
    /// Paused by an earlier app session (not by this one).
    pub(crate) interrupted: bool,
    /// Only what a discard or a crash left: it can only be discarded.
    pub(crate) discard_only: bool,
    /// The record of the parts cannot be read, so some may be saved already.
    pub(crate) parts_unknown: bool,
    /// The saved parts and their page ranges, when the copy was saved in parts.
    pub(crate) parts: Vec<crate::large_ocr_parts::PublishedPart>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LargeOcrStatus {
    pub(crate) available: bool,
    pub(crate) reason: Option<String>,
    pub(crate) max_pages: u32,
    pub(crate) job: Option<LargeOcrJobStatus>,
    /// Temporary copies that jobs which are over could not remove.
    pub(crate) leftover: Option<Leftover>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Leftover {
    /// The job folders with the lists it speaks of.
    pub(crate) folders: Vec<String>,
    pub(crate) message: String,
}

struct ActiveJob {
    directory: PathBuf,
    control: JobControl,
    status: Arc<Mutex<LargeOcrJobStatus>>,
    /// Set when a run ends with its saved job on disk.
    kept: Arc<AtomicBool>,
}

#[derive(Clone)]
pub(crate) struct LargeOcrJobs {
    inner: Arc<Inner>,
}

struct Inner {
    root: PathBuf,
    /// Where the searchable copies that keep their pages have their jobs. Only their left temporary copies are told here.
    keep_root: Option<PathBuf>,
    resource_dir: PathBuf,
    service: PdfService,
    available: bool,
    active: Mutex<Option<ActiveJob>>,
    /// The saved job no window holds, as last shown: reading its progress
    /// again at every poll would cost too much.
    interrupted: Mutex<Option<(PathBuf, LargeOcrJobStatus)>>,
    /// The jobs this window is discarding now. Meanwhile they stay as they are shown.
    discarding: Mutex<Vec<PathBuf>>,
    /// When the left temporary copies were last tried; `None` while that is going on.
    left_tried: Arc<Mutex<Option<std::time::Instant>>>,
}

/// Counts as one of `Inner::discarding` until it is dropped.
struct Discarding<'a>(&'a Inner, PathBuf);
impl Drop for Discarding<'_> {
    fn drop(&mut self) { self.0.discarding.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|directory| *directory != self.1); }
}

/// A round of tries for the left temporary copies. However it ends, the time for the next one starts then.
struct Round(Arc<Mutex<Option<std::time::Instant>>>);
impl Drop for Round {
    fn drop(&mut self) { *self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(std::time::Instant::now()); }
}

fn has_saved_job(directory: &Path) -> bool { directory.join(MANIFEST_FILE).exists() }

const SWEEP_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const LEFT_COPIES_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
const STALE_FOLDER_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

fn is_job_folder_name(name: &str) -> bool { name.len() == 24 && name.bytes().all(|byte| byte.is_ascii_hexdigit()) }

/// Startup cleanup, of jobs no window holds: job folders older than a day whose description is missing
/// or invalid are removed (never one that is only locked or unreadable right
/// now, or written by a newer app); a temporary copy left next to a
/// destination by an interrupted cross-volume publish is removed, also one
/// whose job is over (then its list is all that is left of the folder).
fn sweep(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() { tidy(&entry.path()); }
    job_lock::remove_left(root, is_job_folder_name);
}

/// Whether `path` is a plain job folder.
fn is_job_folder(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(is_job_folder_name)
        && std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
}

/// Whether the job is over and only its list of temporary copies is left.
fn is_only_a_list(path: &Path) -> bool { is_job_folder(path) && !has_saved_job(path) && crate::left_copies::has_list(path) }

fn tidy(path: &Path) {
    use crate::searchable_pdf_stream::{inspect_manifest, ManifestState};
    if !is_job_folder(path) || job_lock::held(path) { return; }
    // A drive can take long to say that it is away. The job is not held meanwhile, so it stays listed.
    let away = match inspect_manifest(path) {
        ManifestState::Valid(manifest) => crate::left_copies::away(path, Some(Path::new(&manifest.destination))),
        ManifestState::Missing => crate::left_copies::away(path, None),
        _ => Vec::new(),
    };
    // A job that another window holds is not touched.
    let Ok(_lock) = job_lock::take(path) else { return };
    match inspect_manifest(path) {
        ManifestState::Valid(manifest) => { let _ = crate::left_copies::clear_but(path, Some(Path::new(&manifest.destination)), 1, &away); }
        ManifestState::Missing if crate::left_copies::has_list(path) => {
            if crate::left_copies::clear_but(path, None, 1, &away).is_ok_and(|left| left.is_empty()) { let _ = std::fs::remove_dir_all(path); }
        }
        ManifestState::Missing | ManifestState::Corrupt => {
            let old = std::fs::symlink_metadata(path).and_then(|metadata| metadata.modified()).ok().and_then(|modified| modified.elapsed().ok()).is_some_and(|age| age > STALE_FOLDER_AGE);
            if old { let _ = std::fs::remove_dir_all(path); }
        }
        ManifestState::Newer | ManifestState::Unreadable => {}
    }
}

impl LargeOcrJobs {
    pub(crate) fn new(service: PdfService, resource_dir: PathBuf, root: PathBuf) -> Self {
        let available = matches!(crate::ocr_commands::configured_runner(&resource_dir), Ok(Some(_)));
        // A drive that does not answer must not hold up the start: the clean-up then goes on by itself.
        let (done, finished) = std::sync::mpsc::channel();
        let swept = root.clone();
        if std::thread::Builder::new().name("ocr-clean-up".into()).spawn(move || { sweep(&swept); let _ = done.send(()); }).is_ok() { let _ = finished.recv_timeout(SWEEP_WAIT); }
        Self { inner: Arc::new(Inner { root, keep_root: None, resource_dir, service, available, active: Mutex::new(None), interrupted: Mutex::new(None), discarding: Mutex::default(), left_tried: Arc::new(Mutex::new(Some(std::time::Instant::now()))) }) }
    }

    /// Before it is shared: the temporary copies that jobs in `keep_root` left are told and tried here too.
    pub(crate) fn telling_of(mut self, keep_root: PathBuf) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) { inner.keep_root = Some(keep_root); }
        self
    }

    fn roots(&self) -> impl Iterator<Item = &PathBuf> { std::iter::once(&self.inner.root).chain(&self.inner.keep_root) }

    pub(crate) fn service(&self) -> PdfService { self.inner.service.clone() }

    pub(crate) fn status(&self) -> LargeOcrStatus {
        let job = {
            let mut active = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let shown = active.as_ref().map(|job| job.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone());
            // Another window has taken up, finished or discarded the job paused here.
            let gone = shown.as_ref().zip(active.as_ref()).is_some_and(|(status, job)| !status.running && status.progress.state == JobState::Paused
                && !self.is_discarding(&job.directory) && job.kept.load(Ordering::Acquire) && (job_lock::held(&job.directory) || !has_saved_job(&job.directory)));
            if gone { *active = None; None } else { shown }
        };
        let job = job.or_else(|| {
            let mut cached = self.inner.interrupted.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if cached.as_ref().is_some_and(|(directory, _)| !self.is_discarding(directory) && (job_lock::held(directory) || !has_saved_job(directory))) { *cached = None; }
            if cached.is_none() {
                *cached = self.interrupted_job().map(|(directory, manifest)| { let status = interrupted_status(&directory, &manifest); (directory, status) });
            }
            cached.as_ref().map(|(_, status)| status.clone())
        });
        LargeOcrStatus {
            available: self.inner.available, reason: (!self.inner.available).then(|| UNAVAILABLE.into()),
            max_pages: crate::searchable_pdf_stream::MAX_STREAM_PAGES, job, leftover: self.leftover(),
        }
    }

    /// Read from the lists alone, so that no drive is asked here. While there is something to tell, the copies are
    /// tried again now and then, one round at a time, so that the message goes when they are gone.
    fn leftover(&self) -> Option<Leftover> {
        let mut folders = self.roots().filter_map(|root| std::fs::read_dir(root).ok()).flatten().flatten().map(|entry| entry.path())
            .filter(|path| is_only_a_list(path)).map(|path| (crate::left_copies::to_tell(&path), path)).filter(|(left, _)| !left.is_empty()).collect::<Vec<_>>();
        folders.sort_by(|left, right| left.1.cmp(&right.1));
        let message = crate::left_copies::note(&folders.iter().flat_map(|(left, _)| left.clone()).collect::<Vec<_>>())?;
        let mut tried = self.inner.left_tried.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if tried.is_some_and(|at| at.elapsed() >= LEFT_COPIES_INTERVAL) {
            *tried = None;
            let (round, paths) = (Round(self.inner.left_tried.clone()), folders.iter().map(|(_, path)| path.clone()).collect::<Vec<_>>());
            // A round that could not be started, or a job folder that failed, ends only this round.
            drop(tried);
            let _ = std::thread::Builder::new().name("ocr-left-copies".into()).spawn(move || {
                let _round = round;
                for path in paths { let _ = std::panic::catch_unwind(|| tidy(&path)); }
            });
        }
        Some(Leftover { folders: folders.iter().map(|(_, path)| path.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect(), message })
    }

    /// The person closes the message about the copies in `folders`. They are still tried, or with `stop_trying`
    /// forgotten; then they stay where they are.
    pub(crate) fn close_leftover(&self, folders: &[String], stop_trying: bool) -> Result<(), String> {
        for folder in folders { self.job_directory(folder)?; }
        for directory in folders.iter().flat_map(|folder| self.roots().map(move |root| root.join(folder))) {
            if !is_only_a_list(&directory) { continue; }
            const BUSY: &str = "The message could not be closed, because its files are in use. Try again in a moment.";
            let _lock = job_lock::take(&directory).map_err(|_| BUSY)?;
            if !stop_trying { crate::left_copies::close(&directory).map_err(|_| BUSY)?; continue; }
            crate::left_copies::forget(&directory).map_err(|_| BUSY)?;
            let _ = std::fs::remove_dir_all(&directory);
        }
        Ok(())
    }

    fn is_discarding(&self, directory: &Path) -> bool {
        self.inner.discarding.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).iter().any(|discarding| discarding == directory)
    }

    /// `None` when it is being discarded already.
    fn begin_discarding(&self, directory: &Path) -> Option<Discarding<'_>> {
        let mut discarding = self.inner.discarding.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if discarding.iter().any(|other| other == directory) { return None; }
        discarding.push(directory.to_path_buf());
        Some(Discarding(&self.inner, directory.to_path_buf()))
    }

    /// The window is closed: lets a discard that has begun end, for at most 3 seconds. One that is cut off is
    /// listed at the next start.
    pub(crate) fn finish_discarding(&self) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < until && !self.inner.discarding.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn forget_interrupted(&self) { *self.inner.interrupted.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None; }

    /// The first saved job that no window holds.
    fn interrupted_job(&self) -> Option<(PathBuf, JobManifest)> {
        unfinished_jobs(&self.inner.root).into_iter().find(|(directory, _)| !job_lock::held(directory))
    }

    /// The folder of the job an action names. The panel sends the id of the
    /// job it shows, so no action can fall on another one.
    fn job_directory(&self, job: &str) -> Result<PathBuf, String> {
        if !is_job_folder_name(job) { return Err(NO_SAVED_JOB.into()); }
        Ok(self.inner.root.join(job))
    }

    /// Takes the saved job `job` for this window, before anything of it is
    /// changed.
    fn claim(&self, job: &str) -> Result<(PathBuf, JobManifest, File), String> {
        let directory = self.job_directory(job)?;
        if self.is_discarding(&directory) { return Err(BEING_DISCARDED.into()); }
        if !has_saved_job(&directory) { return Err(NO_SAVED_JOB.into()); }
        let held = job_lock::take(&directory).map_err(|_| IN_USE)?;
        if partly_discarded(&directory) { return Err(LEFT_OVER.into()); }
        // Read now that no other window can change it.
        let manifest = crate::searchable_pdf_stream::read_manifest(&directory).map_err(|_| NO_SAVED_JOB)?;
        Ok((directory, manifest, held))
    }

    fn running(&self) -> bool {
        let active = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        active.as_ref().is_some_and(|job| job.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).running)
    }

    /// A destination must be an absolute `.pdf` path in an existing folder,
    /// outside the app data folder, and must not exist yet.
    fn validate_destination(&self, destination: &Path) -> Result<(), String> {
        validate_destination(destination, self.inner.root.parent().unwrap_or(&self.inner.root))
    }

    /// Starts a new job for the open document. Blocking: call off the UI thread.
    pub(crate) fn start(&self, document_id: u64, revision: u64, source: OcrJobSource, destination: PathBuf) -> Result<LargeOcrStatus, String> {
        if !self.inner.available { return Err(UNAVAILABLE.into()); }
        if self.running() { return Err("OCR is already running.".into()); }
        if !self.inner.discarding.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).is_empty() { return Err("Another OCR job is being discarded. Try again in a moment.".into()); }
        if self.interrupted_job().is_some() { return Err("Another OCR job has saved progress. Resume or discard it first.".into()); }
        self.validate_destination(&destination)?;
        std::fs::create_dir_all(&self.inner.root).map_err(|error| format!("Could not create the OCR work folder: {error}"))?;
        let name = hex(&sha256(format!("{}|{}|{:?}", source.identity, destination.display(), std::time::SystemTime::now()).as_bytes())[..12]);
        let manifest = JobManifest {
            format: MANIFEST_FORMAT, page_count: source.page_count, source_identity: source.identity.clone(), source_name: source.source_name.clone(),
            destination: destination.to_string_lossy().into_owned(), dpi: crate::ocr::OCR_DPI, language: "eng".into(),
            engine_identity: option_env!("PDF_WORKSTATION_OCR_ENGINE_SHA256").unwrap_or("unknown").into(),
        };
        let directory = self.inner.root.join(name);
        // Held before the folder exists, so no window's clean-up finds it half made.
        let held = job_lock::take(&directory).map_err(|error| format!("Could not create the OCR work folder: {error}"))?;
        self.launch(directory, held, JobStart::New(manifest.clone()), &manifest, document_id, revision, source, false)
    }

    /// Resumes the saved job if the open document is the one it was started
    /// from. `in_parts` lets it continue into further files at the size cap.
    pub(crate) fn resume(&self, job: &str, document_id: u64, revision: u64, source: OcrJobSource, in_parts: bool) -> Result<LargeOcrStatus, String> {
        if self.running() { return Err("OCR is already running.".into()); }
        let (directory, manifest, held) = self.claim(job)?;
        let destination = Path::new(&manifest.destination);
        let app_data = self.inner.root.parent().unwrap_or(&self.inner.root);
        let checked = if in_parts || crate::large_ocr_parts::has_parts(&directory) { validate_destination_folder(destination, app_data) } else { validate_destination(destination, app_data) };
        checked.map_err(|error| format!("{error} Use Save elsewhere to choose another location."))?;
        if manifest.source_identity != source.identity || manifest.page_count != source.page_count {
            return Err("The document has changed since OCR started, so the saved progress can't be used.".into());
        }
        self.launch(directory, held, JobStart::Resume, &manifest, document_id, revision, source, in_parts)
    }

    /// "Save in parts": a running job continues into further files when it
    /// reaches the size cap; a paused job resumes that way (it needs the
    /// source document unless every page is already done).
    pub(crate) fn save_in_parts(&self, id: &str, document: Option<(u64, u64, OcrJobSource)>) -> Result<LargeOcrStatus, String> {
        {
            let active = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(job) = active.as_ref() {
                let mut status = job.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if status.running && status.job == id {
                    job.control.save_in_parts();
                    status.progress.in_parts = true;
                    status.progress.size_warning = false;
                    drop(status);
                    drop(active);
                    return Ok(self.status());
                }
            }
        }
        let (document_id, revision, source) = document.ok_or("Open the document this OCR job was started from, then choose Save in parts again.")?;
        self.resume(id, document_id, revision, source, true)
    }

    /// Changes where the saved job will be published, then resumes it. When
    /// every page is already done the source document is not needed.
    pub(crate) fn relocate(&self, job: &str, destination: PathBuf, document: Option<(u64, u64, OcrJobSource)>) -> Result<LargeOcrStatus, String> {
        if self.running() { return Err("OCR is already running.".into()); }
        let (directory, manifest, held) = self.claim(job)?;
        let app_data = self.inner.root.parent().unwrap_or(&self.inner.root);
        let (manifest, document_id, revision, source) = prepare_relocation(app_data, &directory, &manifest, &destination, document)?;
        let in_parts = crate::large_ocr_parts::has_parts(&directory);
        self.launch(directory, held, JobStart::Resume, &manifest, document_id, revision, source, in_parts)
    }

    pub(crate) fn is_running(&self) -> bool { self.running() }

    /// The saved job's destination, for the Save elsewhere dialog.
    pub(crate) fn saved_destination(&self, job: &str) -> Option<PathBuf> {
        let manifest = crate::searchable_pdf_stream::read_manifest(&self.job_directory(job).ok()?).ok()?;
        Some(PathBuf::from(manifest.destination))
    }

    pub(crate) fn pause(&self) {
        let active = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(job) = active.as_ref() { job.control.pause(); }
    }

    /// Cancels the job `id` if it runs here, or discards its saved progress;
    /// never any other job. The source is never
    /// touched. When some parts are already saved under their final names,
    /// discarding the rest leaves an incomplete set, so it is refused unless
    /// the user confirmed with those files named (`keep_saved_parts`); the
    /// saved parts themselves are never deleted. Blocking: call off the UI thread.
    pub(crate) fn cancel(&self, id: &str, keep_saved_parts: bool) -> Result<(), String> {
        let directory = self.job_directory(id)?;
        {
            let active = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(job) = active.as_ref().filter(|job| job.directory == directory) {
                let status = job.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                // Saved in the meantime: that stays what the panel says.
                if status.progress.state == JobState::Published && !status.running { return Ok(()); }
                if status.running {
                    if !keep_saved_parts && crate::large_ocr_parts::parts_unknown(&directory) { return Err(format!("{PARTS_UNKNOWN} OCR goes on. Try again in a moment.")); }
                    refuse_incomplete_set(&directory, keep_saved_parts)?;
                    job.control.cancel();
                    return Ok(());
                }
            }
        }
        // Already saved, cancelled or discarded, or never made: nothing is left to do.
        if std::fs::symlink_metadata(&directory).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) {
            self.forget_paused(&directory);
            return Ok(());
        }
        // A second click while the first is at work changes nothing.
        let Some(_discarding) = self.begin_discarding(&directory) else { return Ok(()) };
        let _lock = job_lock::take(&directory).map_err(|_| IN_USE)?;
        if let Err(refused) = refuse_incomplete_set(&directory, keep_saved_parts) {
            if crate::large_ocr_parts::parts_unknown(&directory) { self.show_parts_unknown(&directory); }
            return Err(refused);
        }
        let discarded = discard(&directory);
        // A job that is still whole stays as it is shown; one that lost files is shown as what is left of it.
        if discarded.is_err() && !partly_discarded(&directory) { return discarded; }
        self.forget_interrupted();
        self.forget_paused(&directory);
        discarded
    }

    /// Takes a job that is not there any more, or is now shown as what is left of it, out of the panel.
    fn forget_paused(&self, directory: &Path) {
        let mut active = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if active.as_ref().is_some_and(|job| job.directory == directory && job.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).progress.state == JobState::Paused) { *active = None; }
    }

    /// The panel then asks before the next discard.
    fn show_parts_unknown(&self, directory: &Path) {
        if let Some((_, status)) = self.inner.interrupted.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_mut().filter(|(shown, _)| shown == directory) { status.parts_unknown = true; }
        if let Some(job) = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref().filter(|job| job.directory == directory) {
            job.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).parts_unknown = true;
        }
    }

    /// Clears a finished job's status from the panel.
    pub(crate) fn dismiss(&self) {
        let mut active = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let finished = active.as_ref().is_some_and(|job| {
            let status = job.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            matches!(status.progress.state, JobState::Published | JobState::Cancelled)
        });
        if finished { *active = None; }
    }

    #[allow(clippy::too_many_arguments)]
    fn launch(&self, directory: PathBuf, held: File, start: JobStart, manifest: &JobManifest, document_id: u64, revision: u64, source: OcrJobSource, in_parts: bool) -> Result<LargeOcrStatus, String> {
        let control = JobControl::default();
        if in_parts { control.save_in_parts(); }
        let operation = Arc::new(OcrOperation::try_begin(control.cancellation()).map_err(|error| match error {
            OcrProcessError::Busy if self.running() => "OCR is already running.".to_owned(),
            OcrProcessError::Busy => "OCR is still busy: a page OCR or a previous page render is still finishing. Try again in a moment.".to_owned(),
            other => other.to_string(),
        })?);
        let runner = crate::ocr_commands::configured_runner(&self.inner.resource_dir).ok().flatten().ok_or(UNAVAILABLE)?;
        let workers = automatic_workers();
        let status = Arc::new(Mutex::new(LargeOcrJobStatus {
            job: directory.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            source_name: manifest.source_name.clone(), destination: manifest.destination.clone(), running: true,
            progress: JobProgress { state: JobState::Preparing, pages_done: 0, page_count: manifest.page_count, workers, issues: 0, bytes_written: 0, projected_bytes: None, size_warning: false, seconds_left: None, in_parts, part: 1 },
            pause_reason: None, report: Vec::new(), interrupted: false, discard_only: false, parts_unknown: false, parts: crate::large_ocr_parts::published_parts(&directory),
        }));
        let page_source: Arc<dyn PageSource> = Arc::new(InProcessSource {
            service: self.inner.service.clone(), document_id, revision, sizes: source.page_sizes, operation: operation.clone(), render_slot: Mutex::new(()),
        });
        let recognizer: Arc<dyn PageRecognizer> = Arc::new(TesseractRecognizer { runner, operation: operation.clone() });
        let commit_token = control.cancellation().clone();
        let settings = JobSettings {
            directory: directory.clone(), start, workers,
            commit: Box::new(move || commit_token.commit().map_err(|error| error.to_string())),
            size_cap: crate::searchable_pdf_stream::MAX_STREAM_OUTPUT_BYTES,
        };
        let sink_status = status.clone();
        let progress: crate::large_ocr_job::ProgressSink = Arc::new(move |progress: &JobProgress| {
            sink_status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).progress = progress.clone();
        });
        let kept = Arc::new(AtomicBool::new(false));
        let thread_kept = kept.clone();
        let thread_status = status.clone();
        let thread_control = control.clone();
        let thread_directory = directory.clone();
        {
            let mut active = self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            *active = Some(ActiveJob { directory: directory.clone(), control: control.clone(), status: status.clone(), kept: kept.clone() });
        }
        self.forget_interrupted();
        let spawned = std::thread::Builder::new().name("ocr-job".into()).spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(settings, page_source, recognizer, thread_control, progress)));
            drop(operation);
            thread_kept.store(has_saved_job(&thread_directory), Ordering::Release);
            // Let go before the panel says the run has ended.
            drop(held);
            apply_outcome(&thread_status, outcome, &thread_directory);
        });
        if let Err(error) = spawned {
            *self.inner.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
            return Err(format!("Could not start OCR: {error}"));
        }
        Ok(self.status())
    }
}

/// Checks a Save elsewhere request and points the job at the new destination.
/// The open document is used only if it is the job's source; when every page
/// is done and it is not, a source with no pages stands in, so a resume that
/// has to redo a page pauses instead of rendering another document. A
/// temporary copy left next to the old destination is removed first.
fn prepare_relocation(app_data: &Path, directory: &Path, manifest: &JobManifest, destination: &Path, document: Option<(u64, u64, OcrJobSource)>) -> Result<(JobManifest, u64, u64, OcrJobSource), String> {
    if crate::large_ocr_parts::any_published(directory) {
        return Err("Some parts are already saved next to the original destination, so the rest must be saved there too. Move or rename the file that is in the way, then resume.".into());
    }
    if crate::large_ocr_parts::parts_unknown(directory) { return Err(format!("{PARTS_UNKNOWN} Try again.")); }
    if crate::large_ocr_parts::has_parts(directory) { validate_destination_folder(destination, app_data)?; } else { validate_destination(destination, app_data)?; }
    let all_done = crate::large_ocr_parts::saved_progress(directory, manifest) == manifest.page_count;
    let (document_id, revision, source) = match document {
        Some((document_id, revision, source)) if manifest.source_identity == source.identity && manifest.page_count == source.page_count => (document_id, revision, source),
        _ if all_done => (0, 0, OcrJobSource { page_count: manifest.page_count, page_sizes: Vec::new(), identity: manifest.source_identity.clone(), suggested_name: String::new(), source_name: manifest.source_name.clone() }),
        Some(_) => return Err("The document has changed since OCR started, so the saved progress can't be used.".into()),
        None => return Err("Open the document this OCR job was started from, then choose Save elsewhere again.".into()),
    };
    // One that stays is listed, so another destination can be used when the old one is out of reach.
    crate::left_copies::clear(directory, Some(Path::new(&manifest.destination)), 20).map_err(|error| format!("The saved OCR progress could not be moved: {error}. Try again."))?;
    let manifest = crate::searchable_pdf_stream::set_destination(directory, &destination.to_string_lossy()).map_err(|error| error.to_string())?;
    Ok((manifest, document_id, revision, source))
}

/// Refuses to discard a job some of whose parts are already saved, unless
/// the user confirmed with those files named.
fn refuse_incomplete_set(directory: &Path, keep_saved_parts: bool) -> Result<(), String> {
    if keep_saved_parts { return Ok(()); }
    if crate::large_ocr_parts::parts_unknown(directory) { return Err(format!("{PARTS_UNKNOWN} Nothing was removed. Choose Discard progress again to confirm.")); }
    if !crate::large_ocr_parts::any_published(directory) { return Ok(()); }
    let saved = crate::large_ocr_parts::published_parts(directory).iter().map(|part| Path::new(&part.path).file_name().unwrap_or_default().to_string_lossy().into_owned()).collect::<Vec<_>>().join(", ");
    Err(format!("These parts are already saved and would stay as an incomplete set: {saved}. Confirm to discard the remaining parts anyway."))
}

/// `Ok` only when nothing of the job is left but a list of temporary copies elsewhere.
fn discard(directory: &Path) -> Result<(), String> { remove_job_folder(directory).map_err(str::to_owned) }

pub(crate) fn validate_destination(destination: &Path, app_data: &Path) -> Result<(), String> {
    validate_destination_folder(destination, app_data)?;
    if destination.exists() { return Err("That file already exists. Choose a new filename; Save a Copy never overwrites an existing file.".into()); }
    Ok(())
}

/// The destination checks except "does not exist yet": a copy saved in parts
/// never writes the chosen name itself, only `<name> (part i of N).pdf`,
/// whose names are checked when the parts are published.
pub(crate) fn validate_destination_folder(destination: &Path, app_data: &Path) -> Result<(), String> {
    if !destination.is_absolute() { return Err("Choose a full path for the OCR copy.".into()); }
    if !destination.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) { return Err("The output filename must end in .pdf.".into()); }
    let parent = destination.parent().filter(|parent| parent.is_dir()).ok_or("The folder for the OCR copy does not exist.")?;
    let canonical_inside = std::fs::canonicalize(parent).ok().zip(std::fs::canonicalize(app_data).ok()).is_some_and(|(parent, app_data)| parent.starts_with(app_data));
    if parent.starts_with(app_data) || canonical_inside { return Err("Choose a folder outside PDF Workstation's app data for the OCR copy.".into()); }
    Ok(())
}

/// Records how a job ended. A panic in the job thread becomes a pause with a
/// message, so the panel never shows a job that runs forever.
/// A paused job lists the parts already saved under their final names.
fn apply_outcome(status: &Mutex<LargeOcrJobStatus>, outcome: std::thread::Result<JobOutcome>, directory: &Path) {
    let saved_parts = match &outcome { Ok(JobOutcome::Published { .. }) | Ok(JobOutcome::Cancelled) => None, _ => Some(crate::large_ocr_parts::published_parts(directory)) };
    let left_state = if saved_parts.is_some() { (partly_discarded(directory) || !has_saved_job(directory), crate::large_ocr_parts::parts_unknown(directory)) } else { (false, false) };
    let mut status = status.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    (status.discard_only, status.parts_unknown) = left_state;
    if let Some(parts) = saved_parts { status.parts = parts; }
    status.running = false;
    match outcome {
        Ok(JobOutcome::Published { report, parts, .. }) => {
            status.progress.state = JobState::Published;
            status.progress.in_parts = !parts.is_empty();
            status.report = report;
            status.parts = parts;
        }
        Ok(JobOutcome::Paused { reason, next_page, report }) => {
            status.progress.state = JobState::Paused;
            status.progress.pages_done = next_page;
            status.pause_reason = Some(reason);
            status.report = report;
        }
        Ok(JobOutcome::Cancelled) => { status.progress.state = JobState::Cancelled; }
        Err(_) => {
            status.progress.state = JobState::Paused;
            status.pause_reason = Some(PauseReason::Publish("OCR stopped after an internal error. Saved pages are kept; resume or discard them.".into()));
        }
    }
}

fn interrupted_status(directory: &Path, manifest: &JobManifest) -> LargeOcrJobStatus {
    let pages_done = usable_pages(directory, manifest);
    let parts = crate::large_ocr_parts::load_state(directory, manifest).ok().flatten();
    LargeOcrJobStatus {
        job: directory.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        source_name: manifest.source_name.clone(), destination: manifest.destination.clone(), running: false,
        progress: JobProgress {
            state: JobState::Paused, pages_done, page_count: manifest.page_count, workers: 0, issues: 0, bytes_written: 0, projected_bytes: None, size_warning: false, seconds_left: None,
            in_parts: parts.is_some(), part: parts.map_or(1, |state| state.closed.len() as u32 + 1),
        },
        pause_reason: Some(if partly_discarded(directory) { PauseReason::Publish(LEFT_OVER.into()) } else { PauseReason::User }), report: Vec::new(), interrupted: true,
        discard_only: partly_discarded(directory), parts_unknown: crate::large_ocr_parts::parts_unknown(directory), parts: crate::large_ocr_parts::published_parts(directory),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::large_ocr_job::PageReport;
    use lopdf::{dictionary, Document, Object, Stream};

    /// A text PDF generated in code: every page carries its number and a short
    /// paragraph, so the real engine has something to read on each page.
    pub(crate) fn synthetic_text_pdf(pages: u32) -> Vec<u8> {
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let font = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
        let mut kids = Vec::new();
        for page in 0..pages {
            let lines = [
                format!("Page {} of {pages}", page + 1),
                "The quick brown fox jumps over the lazy dog.".to_string(),
                format!("Reference number {}", 100_000 + page * 7),
            ];
            let mut content = String::from("BT\n/F1 16 Tf\n72 700 Td\n20 TL\n");
            for line in lines { content.push_str(&format!("({line}) Tj\nT*\n")); }
            content.push_str("ET\n");
            let content = document.add_object(Stream::new(dictionary! {}, content.into_bytes()));
            let id = document.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } }, "Contents" => content,
            });
            kids.push(Object::Reference(id));
        }
        document.objects.insert(pages_id, dictionary! { "Type" => "Pages", "Count" => pages as i64, "Kids" => kids }.into());
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn a_panic_in_the_job_thread_ends_as_a_pause_not_a_running_job() {
        let status = Mutex::new(LargeOcrJobStatus {
            job: "a".repeat(24), source_name: "big.pdf".into(), destination: "E:/x.pdf".into(), running: true,
            progress: JobProgress { state: JobState::Running, pages_done: 3, page_count: 9, workers: 1, issues: 0, bytes_written: 0, projected_bytes: None, size_warning: false, seconds_left: None, in_parts: false, part: 1 },
            pause_reason: None, report: Vec::new(), interrupted: false, discard_only: false, parts_unknown: false, parts: Vec::new(),
        });
        let outcome = std::panic::catch_unwind(|| -> JobOutcome { panic!("simulated job bug") });
        apply_outcome(&status, outcome, Path::new("E:/no-such-ocr-job"));
        let status = status.into_inner().unwrap();
        assert!(!status.running);
        assert_eq!(status.progress.state, JobState::Paused);
        assert!(matches!(status.pause_reason, Some(PauseReason::Publish(_))));
    }

    #[test]
    fn destinations_must_be_new_absolute_pdfs_outside_app_data() {
        let folder = tempfile::tempdir().unwrap();
        let app_data = folder.path().join("appdata");
        std::fs::create_dir_all(app_data.join("ocr-jobs")).unwrap();
        assert!(validate_destination(&folder.path().join("copy.pdf"), &app_data).is_ok());
        assert!(validate_destination(Path::new("copy.pdf"), &app_data).is_err());
        assert!(validate_destination(&folder.path().join("copy.txt"), &app_data).is_err());
        assert!(validate_destination(&folder.path().join("missing").join("copy.pdf"), &app_data).is_err());
        assert!(validate_destination(&app_data.join("ocr-jobs").join("copy.pdf"), &app_data).is_err());
        std::fs::write(folder.path().join("taken.pdf"), b"x").unwrap();
        assert!(validate_destination(&folder.path().join("taken.pdf"), &app_data).is_err());
    }

    #[test]
    fn startup_sweep_removes_only_old_missing_or_invalid_job_folders() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let fresh = root.join("b".repeat(24));
        let missing = root.join("c".repeat(24));
        let corrupt = root.join("d".repeat(24));
        let newer = root.join("e".repeat(24));
        let locked = root.join("f".repeat(24));
        let foreign = root.join("keep-me");
        for path in [&fresh, &missing, &corrupt, &newer, &locked, &foreign] { std::fs::create_dir_all(path).unwrap(); }
        std::fs::write(corrupt.join(crate::searchable_pdf_stream::MANIFEST_FILE), b"{not json").unwrap();
        std::fs::write(newer.join(crate::searchable_pdf_stream::MANIFEST_FILE), br#"{"format": 3, "somethingNew": true}"#).unwrap();
        std::fs::write(locked.join(crate::searchable_pdf_stream::MANIFEST_FILE), b"{}").unwrap();
        let day_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60);
        let age = |path: &Path| { std::fs::OpenOptions::new().write(true).custom_flags(0x0200_0000).open(path).unwrap().set_modified(day_ago).unwrap(); };
        for path in [&missing, &corrupt, &newer, &locked, &foreign] { age(path); }
        let hold = std::fs::OpenOptions::new().read(true).share_mode(0).open(locked.join(crate::searchable_pdf_stream::MANIFEST_FILE)).unwrap();
        sweep(&root);
        drop(hold);
        assert!(fresh.exists(), "younger than a day");
        assert!(!missing.exists() && !corrupt.exists(), "missing or invalid descriptions are removed");
        assert!(newer.exists(), "a newer app's job is kept");
        assert!(locked.exists(), "a description that cannot be read right now is kept");
        assert!(foreign.exists(), "only job-named folders are touched");
    }

    /// The first window is stood in for by holding the job's lock, which is
    /// all another process sees of it; dropping it is what Windows does when
    /// that process ends.
    #[test]
    fn a_job_that_another_window_holds_is_left_alone_until_it_is_free() {
        use crate::searchable_pdf_stream::PartialWriter;
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let directory = root.join("a".repeat(24));
        std::fs::create_dir_all(&root).unwrap();
        // As an earlier version left it: no lock file.
        let manifest = crate::searchable_pdf_stream::tests::manifest(2, &folder.path().join("copy.pdf"));
        let mut writer = PartialWriter::create(&directory, manifest).unwrap();
        writer.append(&crate::searchable_pdf_stream::tests::synthetic_page(0)).unwrap();
        writer.checkpoint().unwrap();
        drop(writer);
        let leftover = folder.path().join(".tmpOLD123");
        std::fs::write(&leftover, b"partial copy").unwrap();
        crate::left_copies::mark_for_test(&directory, &leftover);
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let window = || started(service.clone(), folder.path().join("no-engine"), root.clone());

        let first = job_lock::take(&directory).unwrap();
        let second = window();
        assert!(leftover.exists(), "the clean-up at start does not touch a held job");
        assert!(second.status().job.is_none() && second.saved_destination(&"b".repeat(24)).is_none(), "a held job is not listed");
        let source = OcrJobSource { page_count: 2, page_sizes: vec![(612.0, 792.0); 2], identity: "00".into(), suggested_name: String::new(), source_name: "s.pdf".into() };
        let id = "a".repeat(24);
        assert_eq!(second.resume(&id, 1, 1, source.clone(), false).err().as_deref(), Some(IN_USE));
        assert_eq!(second.cancel(&id, true).err().as_deref(), Some(IN_USE));
        assert!(has_saved_job(&directory), "discard leaves a held job");
        drop(first);
        assert!(!root.join(format!("{}.lock", "a".repeat(24))).exists(), "the lock goes with its holder");

        let listed = second.status().job.expect("free again");
        assert_eq!((listed.progress.pages_done, listed.interrupted), (1, true));
        // Listed here, then taken up by the first window.
        let first = job_lock::take(&directory).unwrap();
        assert_eq!(second.resume(&id, 1, 1, source, false).err().as_deref(), Some(IN_USE));
        assert_eq!(second.relocate(&id, folder.path().join("other.pdf"), None).err().as_deref(), Some(IN_USE));
        assert_eq!(second.cancel(&id, true).err().as_deref(), Some(IN_USE));
        assert!(has_saved_job(&directory) && leftover.exists());
        assert!(second.status().job.is_none());
        drop(first);

        let third = window();
        assert!(!leftover.exists(), "a free job is cleaned at the next start");
        assert!(third.status().job.is_some());
        third.cancel(&id, false).unwrap();
        assert!(!directory.exists() && third.status().job.is_none());
    }

    /// For what another thread does: soon, or much later on a busy computer.
    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !done() {
            assert!(std::time::Instant::now() < until, "waited too long: {what}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// A window whose clean-up has ended. The app waits only `SWEEP_WAIT` for it, so on a busy computer it may still
    /// hold a job. Its last step removes lock files that nobody holds, so one that is put there says when it is done.
    fn started(service: PdfService, resource_dir: PathBuf, root: PathBuf) -> LargeOcrJobs {
        std::fs::create_dir_all(&root).unwrap();
        let left = root.join("0".repeat(24)).with_extension("lock");
        std::fs::write(&left, b"").unwrap();
        let jobs = LargeOcrJobs::new(service, resource_dir, root);
        wait_until("the clean-up at the start", || !left.exists());
        jobs
    }

    /// A saved job with a part folder, as a paused copy in parts leaves it.
    fn job_with_a_part(root: &Path) -> (String, PathBuf) {
        use crate::searchable_pdf_stream::PartialWriter;
        std::fs::create_dir_all(root).unwrap();
        let (id, destination) = ("a".repeat(24), root.with_file_name("copy.pdf"));
        let directory = root.join(&id);
        for (folder, pages) in [(directory.clone(), 4), (directory.join("part-2"), 3)] {
            let mut writer = PartialWriter::create(&folder, crate::searchable_pdf_stream::tests::manifest(pages, &destination)).unwrap();
            writer.append(&crate::searchable_pdf_stream::tests::synthetic_page(0)).unwrap();
            writer.checkpoint().unwrap();
        }
        std::fs::write(directory.join(crate::large_ocr_parts::PARTS_FILE), r#"{"format":1,"closed":[1],"published":0,"publishing":null}"#).unwrap();
        (id, directory)
    }

    fn hold(path: &Path) -> File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    #[test]
    fn discard_succeeds_only_when_the_whole_job_folder_is_gone() {
        use crate::large_ocr_job::{NOT_DISCARDED, PARTLY_DISCARDED};
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let source = OcrJobSource { page_count: 4, page_sizes: vec![(612.0, 792.0); 4], identity: "00".into(), suggested_name: String::new(), source_name: "s.pdf".into() };
        for held in ["output.part", "part-2/output.part", "part-2/journal", "parts.json", "manifest.json", "journal"] {
            let (id, directory) = job_with_a_part(&root);
            let jobs = started(service.clone(), folder.path().join("no-engine"), root.clone());
            assert_eq!(jobs.status().job.unwrap().progress.pages_done, 2, "{held}");
            let holder = hold(&directory.join(held));
            let unknown = held == "parts.json" || held == "manifest.json";
            if unknown {
                assert!(jobs.cancel(&id, false).unwrap_err().starts_with(PARTS_UNKNOWN));
                assert!(jobs.status().job.unwrap().parts_unknown && directory.join("journal").exists(), "asked first");
            }
            let message = jobs.cancel(&id, unknown).unwrap_err();
            assert!(directory.join(held).exists(), "{held}");
            if held == "journal" {
                assert_eq!(message, NOT_DISCARDED);
                assert!(directory.join("output.part").exists() && directory.join("part-2/output.part").exists(), "nothing was removed");
            } else {
                assert_eq!(message, PARTLY_DISCARDED, "{held}");
            }
            drop(holder);
            for jobs in [jobs, started(service.clone(), folder.path().join("no-engine"), root.clone())] {
                let shown = jobs.status().job.expect("still listed, also after a restart");
                assert_eq!(shown.job, id);
                if held == "journal" {
                    assert_eq!((shown.progress.pages_done, shown.pause_reason), (2, Some(PauseReason::User)));
                } else {
                    assert_eq!((shown.progress.pages_done, shown.pause_reason, shown.discard_only), (0, Some(PauseReason::Publish(LEFT_OVER.into())), true), "{held}");
                    assert_eq!(jobs.resume(&id, 1, 1, source.clone(), false).err().as_deref(), Some(LEFT_OVER));
                }
            }
            let jobs = started(service.clone(), folder.path().join("no-engine"), root.clone());
            jobs.cancel(&id, false).unwrap();
            assert!(!directory.exists() && jobs.status().job.is_none(), "{held}");
        }
    }

    /// A second click, a resume, a new job and the panel's questions come while a held file keeps a discard busy.
    #[test]
    fn nothing_races_a_discard_that_is_at_work() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let (id, directory) = job_with_a_part(&root);
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let mut jobs = started(service, folder.path().join("no-engine"), root.clone());
        let source = OcrJobSource { page_count: 4, page_sizes: vec![(612.0, 792.0); 4], identity: "00".into(), suggested_name: String::new(), source_name: "s.pdf".into() };
        Arc::get_mut(&mut jobs.inner).unwrap().available = true;
        assert!(jobs.status().job.is_some());
        let at_work = jobs.begin_discarding(&directory).unwrap();
        let lock = job_lock::take(&directory).unwrap();
        jobs.cancel(&id, false).unwrap();
        assert!(directory.join("journal").exists(), "the second click did nothing");
        assert_eq!(jobs.start(1, 1, source.clone(), folder.path().join("new.pdf")).err().as_deref(), Some("Another OCR job is being discarded. Try again in a moment."));
        assert_eq!(jobs.resume(&id, 1, 1, source, false).err().as_deref(), Some(BEING_DISCARDED));
        assert_eq!(jobs.relocate(&id, folder.path().join("other.pdf"), None).err().as_deref(), Some(BEING_DISCARDED));
        assert!(jobs.status().job.is_some_and(|job| job.job == id), "it stays as it is shown");
        drop((lock, at_work));

        let holder = hold(&directory.join("output.part"));
        let discarding = std::thread::spawn({ let (jobs, id) = (jobs.clone(), id.clone()); move || jobs.cancel(&id, false) });
        while !jobs.is_discarding(&directory) && !discarding.is_finished() { std::thread::yield_now(); }
        drop(holder);
        jobs.finish_discarding();
        assert!(!directory.exists(), "the close waited for it");
        discarding.join().unwrap().unwrap();
        assert!(jobs.status().job.is_none());
    }

    /// The app stopped while it made the job: there is a description, and no record of pages yet.
    #[test]
    fn a_job_that_was_only_half_made_says_what_it_is_and_can_be_discarded() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let (id, directory) = job_with_a_part(&root);
        for name in ["journal", "output.part", "parts.json"] { std::fs::remove_file(directory.join(name)).unwrap(); }
        std::fs::remove_dir_all(directory.join("part-2")).unwrap();
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let jobs = started(service, folder.path().join("no-engine"), root.clone());
        let shown = jobs.status().job.unwrap();
        assert_eq!((shown.discard_only, shown.pause_reason), (true, Some(PauseReason::Publish(LEFT_OVER.into()))));
        jobs.cancel(&id, false).unwrap();
        assert!(!directory.exists());
    }

    /// A temporary copy beside the destination is in use, or its drive is taken out, when the job is discarded.
    #[test]
    fn discard_names_a_temporary_copy_that_stays_and_a_later_start_removes_it() {
        use std::os::windows::fs::OpenOptionsExt;
        use crate::left_copies::{set_test_drive, TestDrive};
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let window = || started(service.clone(), folder.path().join("no-engine"), root.clone());
        let out = folder.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let copy = out.join(".tmpAB12cd");
        for (held, close, stop_trying) in [(true, false, false), (false, false, false), (false, true, false), (false, true, true)] {
            let (id, directory) = job_with_a_part(&root);
            crate::searchable_pdf_stream::set_destination(&directory, &out.join("copy.pdf").to_string_lossy()).unwrap();
            std::fs::write(&copy, b"partial").unwrap();
            crate::left_copies::mark_for_test(&directory.join("part-2"), &copy);
            let holder = held.then(|| std::fs::OpenOptions::new().read(true).share_mode(3).open(&copy).unwrap());
            if !held { set_test_drive(&out, Some(TestDrive::Away)); }
            let jobs = window();
            for _ in 0..2 {
                jobs.cancel(&id, false).unwrap();
                assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1, "only the list is left");
            }
            for jobs in [&jobs, &window()] {
                let status = jobs.status();
                let told = status.leftover.expect("told, also after a restart");
                assert!(told.message.contains(&*copy.to_string_lossy()) && told.folders == [id.clone()]);
                assert!(status.job.is_none() && jobs.interrupted_job().is_none(), "nothing stands in the way of another job");
            }
            if close {
                jobs.close_leftover(&[id.clone()], stop_trying).unwrap();
                for jobs in [&jobs, &window()] { assert!(jobs.status().leftover.is_none(), "closed"); }
                assert_eq!(directory.exists(), !stop_trying);
            }
            drop(holder);
            set_test_drive(&out, None);
            if held {
                // A round that fails does not end the tries.
                let due = || *jobs.inner.left_tried.lock().unwrap() = std::time::Instant::now().checked_sub(LEFT_COPIES_INTERVAL);
                set_test_drive(&out, Some(TestDrive::Broken));
                due();
                let began = std::time::Instant::now();
                assert!(jobs.status().leftover.is_some());
                wait_until("the round that fails", || jobs.inner.left_tried.lock().unwrap().is_some_and(|at| at >= began));
                set_test_drive(&out, None);
                // It goes while the app is open, and the message with it.
                due();
                wait_until("the message goes", || jobs.status().leftover.is_none());
                wait_until("the round ends", || jobs.inner.left_tried.lock().unwrap().is_some());
            }
            let jobs = window();
            assert!(jobs.status().leftover.is_none() && !directory.exists());
            assert_eq!(copy.exists(), stop_trying, "a forgotten copy stays");
        }
        let (id, directory) = job_with_a_part(&root);
        window().close_leftover(&[id], true).unwrap();
        assert!(directory.join("journal").exists(), "a saved job is never closed that way");
    }

    /// The drive of an interrupted save does not answer when the app starts.
    #[test]
    fn a_drive_that_does_not_answer_holds_up_neither_the_start_nor_the_saved_job() {
        use crate::left_copies::{set_test_drive, TestDrive};
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let (id, directory) = job_with_a_part(&root);
        let out = folder.path().join("out");
        std::fs::create_dir(&out).unwrap();
        crate::searchable_pdf_stream::set_destination(&directory, &out.join("copy.pdf").to_string_lossy()).unwrap();
        let copy = out.join(".tmpAB12cd");
        std::fs::write(&copy, b"partial").unwrap();
        crate::left_copies::mark_for_test(&directory, &copy);
        set_test_drive(&out, Some(TestDrive::Stuck));
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let began = std::time::Instant::now();
        let mut jobs = LargeOcrJobs::new(service, folder.path().join("no-engine"), root.clone());
        assert!(began.elapsed() >= SWEEP_WAIT, "the drive was asked");
        Arc::get_mut(&mut jobs.inner).unwrap().available = true;
        assert!(copy.exists() && jobs.status().job.is_some_and(|job| job.job == id), "listed all the while");
        let source = OcrJobSource { page_count: 4, page_sizes: vec![(612.0, 792.0); 4], identity: "00".into(), suggested_name: String::new(), source_name: "s.pdf".into() };
        assert!(jobs.start(1, 1, source, folder.path().join("new.pdf")).unwrap_err().starts_with("Another OCR job has saved progress."));
        assert!(job_lock::take(&directory).is_ok(), "and free to be resumed or discarded");
        set_test_drive(&out, None);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while copy.exists() && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(20)); }
        assert!(!copy.exists() && jobs.status().job.is_some());
    }

    /// The disk is full, or cannot be written, when a new job is made.
    #[test]
    fn a_job_that_could_not_be_made_says_why_and_can_be_closed() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        for made in [true, false] {
            let (id, directory) = job_with_a_part(&root);
            let jobs = started(service.clone(), folder.path().join("no-engine"), root.clone());
            let status = Arc::new(Mutex::new(jobs.status().job.unwrap()));
            if made { std::fs::remove_file(directory.join("journal")).unwrap(); } else { std::fs::remove_dir_all(&directory).unwrap(); }
            *jobs.inner.active.lock().unwrap() = Some(ActiveJob { directory: directory.clone(), control: JobControl::default(), status: status.clone(), kept: Arc::new(AtomicBool::new(made)) });
            let full = PauseReason::Disk("There is not enough space on the disk.".into());
            apply_outcome(&status, Ok(JobOutcome::Paused { reason: full.clone(), next_page: 0, report: Vec::new() }), &directory);
            let shown = jobs.status().job.unwrap();
            assert_eq!((shown.pause_reason, shown.discard_only), (Some(full), true));
            jobs.cancel(&id, false).unwrap();
            assert!(!directory.exists() && jobs.status().job.is_none());
        }
    }

    /// The folder itself is held, as by a program that has it as its current folder.
    #[test]
    fn a_job_folder_that_stays_empty_is_not_called_discarded() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let (id, directory) = job_with_a_part(&root);
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let jobs = started(service, folder.path().join("no-engine"), root.clone());
        // FILE_FLAG_BACKUP_SEMANTICS opens a folder; read and write are shared, delete is not.
        let holder = std::fs::OpenOptions::new().read(true).share_mode(3).custom_flags(0x0200_0000).open(&directory).unwrap();
        assert_eq!(jobs.cancel(&id, false).unwrap_err(), crate::large_ocr_job::PARTLY_DISCARDED);
        assert!(jobs.status().job.is_some_and(|job| job.job == id), "still listed");
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1, "only its description");
        drop(holder);
        jobs.cancel(&id, false).unwrap();
        assert!(!directory.exists() && jobs.status().job.is_none());
    }

    #[test]
    fn discard_never_follows_a_link_out_of_the_job_folder() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        let (_, directory) = job_with_a_part(&root);
        let outside = folder.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("mine.txt"), b"mine").unwrap();
        let junction = |link: &Path| {
            let made = crate::child_job::test_output(std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(&outside)).unwrap();
            assert!(made.status.success());
        };
        std::fs::remove_dir_all(directory.join("part-2")).unwrap();
        for link in ["part-2", "part-3", "elsewhere"] { junction(&directory.join(link)); }
        std::fs::create_dir(directory.join("part-4")).unwrap();
        junction(&directory.join("part-4").join("inner"));
        discard(&directory).unwrap();
        assert!(!directory.exists());
        assert_eq!(std::fs::read(outside.join("mine.txt")).unwrap(), b"mine");
        // A job folder that is itself a link is not touched at all.
        junction(&directory);
        assert!(discard(&directory).is_err());
        assert!(outside.join("mine.txt").exists() && std::fs::symlink_metadata(&directory).is_ok());
        std::fs::remove_dir(&directory).unwrap();
    }

    /// Cancel pressed just as this window's job was saved: another window's
    /// paused job, free to take, must stay.
    #[test]
    fn cancel_never_falls_on_another_job_than_the_one_named() {
        use crate::searchable_pdf_stream::PartialWriter;
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("ocr-jobs");
        std::fs::create_dir_all(&root).unwrap();
        let (mine, other) = ("a".repeat(24), "b".repeat(24));
        let manifest = crate::searchable_pdf_stream::tests::manifest(2, &folder.path().join("copy.pdf"));
        drop(PartialWriter::create(&root.join(&other), manifest).unwrap());
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let jobs = started(service, folder.path().join("no-engine"), root.clone());
        let saved = LargeOcrJobStatus {
            job: mine.clone(), source_name: "s.pdf".into(), destination: "E:/x.pdf".into(), running: false,
            progress: JobProgress { state: JobState::Published, pages_done: 2, page_count: 2, workers: 1, issues: 0, bytes_written: 0, projected_bytes: None, size_warning: false, seconds_left: None, in_parts: false, part: 1 },
            pause_reason: None, report: Vec::new(), interrupted: false, discard_only: false, parts_unknown: false, parts: Vec::new(),
        };
        *jobs.inner.active.lock().unwrap() = Some(ActiveJob { directory: root.join(&mine), control: JobControl::default(), status: Arc::new(Mutex::new(saved)), kept: Arc::default() });
        jobs.cancel(&mine, false).unwrap();
        assert!(has_saved_job(&root.join(&other)), "the other window's job stays");
        assert!(jobs.status().job.is_some_and(|job| job.progress.state == JobState::Published), "and this one still says saved");
        assert!(jobs.cancel("../ocr-jobs", false).is_err());
    }

    #[test]
    fn relocation_uses_only_the_matching_document_and_clears_the_old_temp_copy() {
        use crate::searchable_pdf_stream::{PartialWriter, PUBLISH_TEMP_MARKER};
        let folder = tempfile::tempdir().unwrap();
        let app_data = folder.path().join("appdata");
        let old_folder = folder.path().join("old");
        std::fs::create_dir_all(&old_folder).unwrap();
        let directory = app_data.join("ocr-jobs").join("a".repeat(24));
        std::fs::create_dir_all(directory.parent().unwrap()).unwrap();
        let mut manifest = crate::searchable_pdf_stream::tests::manifest(2, &old_folder.join("copy.pdf"));
        manifest.source_identity = "11".repeat(64);
        let mut writer = PartialWriter::create(&directory, manifest.clone()).unwrap();
        writer.append(&crate::searchable_pdf_stream::tests::synthetic_page(0)).unwrap();
        writer.checkpoint().unwrap();
        drop(writer);
        let source = |identity: &str| OcrJobSource { page_count: 2, page_sizes: vec![(612.0, 792.0); 2], identity: identity.into(), suggested_name: String::new(), source_name: "s.pdf".into() };
        let new_destination = folder.path().join("new.pdf");
        assert!(prepare_relocation(&app_data, &directory, &manifest, &new_destination, None).is_err(), "pages remain, so the source is needed");
        assert!(prepare_relocation(&app_data, &directory, &manifest, &new_destination, Some((5, 1, source(&"22".repeat(64))))).is_err(), "another document is refused");
        assert!(prepare_relocation(&app_data, &directory, &manifest, &app_data.join("x.pdf"), Some((5, 1, source(&manifest.source_identity)))).is_err());
        let leftover = old_folder.join(".tmpOLD123");
        std::fs::write(&leftover, b"partial copy").unwrap();
        crate::left_copies::mark_for_test(&directory, &leftover);
        let (moved, document_id, _, _) = prepare_relocation(&app_data, &directory, &manifest, &new_destination, Some((5, 1, source(&manifest.source_identity)))).unwrap();
        assert_eq!((document_id, moved.destination.as_str()), (5, new_destination.to_string_lossy().as_ref()));
        assert!(!leftover.exists(), "the temporary copy next to the old destination is removed");
        // The new destination goes out of reach with a temporary copy: the job can still be moved on.
        let gone = JobManifest { destination: folder.path().join("gone").join("copy.pdf").to_string_lossy().into_owned(), ..moved.clone() };
        let copy = folder.path().join("gone").join(".tmpOLD123");
        std::fs::write(directory.join(PUBLISH_TEMP_MARKER), copy.to_string_lossy().as_bytes()).unwrap();
        prepare_relocation(&app_data, &directory, &gone, &new_destination, Some((5, 1, source(&manifest.source_identity)))).unwrap();
        assert!(crate::left_copies::note(&crate::left_copies::to_tell(&directory)).is_some_and(|note| note.contains(&*copy.to_string_lossy())));

        let mut writer = PartialWriter::resume(&directory).unwrap();
        writer.append(&crate::searchable_pdf_stream::tests::synthetic_page(1)).unwrap();
        writer.checkpoint().unwrap();
        drop(writer);
        let other = folder.path().join("other.pdf");
        let (_, document_id, _, stand_in) = prepare_relocation(&app_data, &directory, &moved, &other, Some((7, 1, source(&"33".repeat(64))))).unwrap();
        assert_eq!((document_id, stand_in.page_sizes.len()), (0, 0), "all pages done: another open document is never used");
    }

    #[test]
    fn a_copy_in_parts_ignores_its_base_name_and_stays_put_once_a_part_is_saved() {
        use crate::searchable_pdf_stream::PartialWriter;
        let folder = tempfile::tempdir().unwrap();
        let app_data = folder.path().join("appdata");
        let directory = app_data.join("ocr-jobs").join("a".repeat(24));
        std::fs::create_dir_all(directory.parent().unwrap()).unwrap();
        let base = folder.path().join("copy.pdf");
        std::fs::write(&base, b"an unrelated file with the chosen name").unwrap();
        assert!(validate_destination(&base, &app_data).is_err());
        assert!(validate_destination_folder(&base, &app_data).is_ok(), "parts never write the chosen name itself");
        let manifest = crate::searchable_pdf_stream::tests::manifest(3, &base);
        let mut writer = PartialWriter::create(&directory, manifest.clone()).unwrap();
        writer.append(&crate::searchable_pdf_stream::tests::synthetic_page(0)).unwrap();
        writer.checkpoint().unwrap();
        drop(writer);
        std::fs::write(directory.join(crate::large_ocr_parts::PARTS_FILE), br#"{"format":1,"closed":[1],"published":0,"publishing":null}"#).unwrap();
        let source = OcrJobSource { page_count: 3, page_sizes: vec![(612.0, 792.0); 3], identity: manifest.source_identity.clone(), suggested_name: String::new(), source_name: "s.pdf".into() };
        let elsewhere = folder.path().join("elsewhere.pdf");
        assert!(prepare_relocation(&app_data, &directory, &manifest, &elsewhere, Some((5, 1, source.clone()))).is_ok());
        std::fs::write(directory.join(crate::large_ocr_parts::PARTS_FILE), br#"{"format":1,"closed":[1],"published":1,"publishing":null}"#).unwrap();
        let refused = prepare_relocation(&app_data, &directory, &manifest, &folder.path().join("third.pdf"), Some((5, 1, source))).unwrap_err();
        assert!(refused.contains("already saved"), "{refused}");
        std::fs::rename(directory.join(crate::large_ocr_parts::PARTS_FILE), directory.join("aside")).unwrap();
        std::fs::write(directory.join(crate::large_ocr_parts::PARTS_FILE), b"not a record").unwrap();
        assert!(refuse_incomplete_set(&directory, false).unwrap_err().starts_with(PARTS_UNKNOWN));
        assert!(refuse_incomplete_set(&directory, true).is_ok(), "never in the way for good");
        std::fs::rename(directory.join("aside"), directory.join(crate::large_ocr_parts::PARTS_FILE)).unwrap();
        let discard_refused = refuse_incomplete_set(&directory, false).unwrap_err();
        assert!(discard_refused.contains("elsewhere (part 1 of 2).pdf") && discard_refused.contains("incomplete set"), "{discard_refused}");
        assert!(refuse_incomplete_set(&directory, true).is_ok(), "confirmed with the saved files named");
        let saved = crate::large_ocr_parts::published_parts(&directory);
        assert_eq!(saved.len(), 1);
        assert_eq!((saved[0].first_page, saved[0].pages), (0, 1));
        let interrupted = interrupted_status(&directory, &crate::searchable_pdf_stream::read_manifest(&directory).unwrap());
        assert!(interrupted.progress.in_parts);
        assert_eq!((interrupted.progress.part, interrupted.progress.pages_done), (2, 1));
    }

    /// End to end with the real engine and the in-process renderer. Needs
    /// `PDF_WORKSTATION_OCR_SETUP_ROOT`; `SM4_REAL_PAGES` sets the page count.
    #[test]
    #[ignore = "needs PDF_WORKSTATION_OCR_SETUP_ROOT pointing at a scripts/setup-ocr.ps1 output root"]
    fn real_engine_large_job_publishes_a_searchable_copy() {
        let Some(setup) = crate::ocr_test_support::require_local_setup("real_engine_large_job_publishes_a_searchable_copy") else { return; };
        let _serial = crate::ocr_process::test_lock();
        let _jobs = crate::large_ocr_job::tests::JOB_TEST_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let pages = std::env::var("SM4_REAL_PAGES").ok().and_then(|value| value.parse().ok()).unwrap_or(120_u32);
        let folder = tempfile::tempdir().unwrap();
        let source_path = folder.path().join("synthetic-text.pdf");
        std::fs::write(&source_path, synthetic_text_pdf(pages)).unwrap();
        let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let opened = tauri::async_runtime::block_on(service.open(source_path)).unwrap();
        let request = opened.ocr_request(0);
        let source = service.ocr_job_source_blocking(request.document_id, request.revision).unwrap();
        assert_eq!(source.page_count, pages);
        let control = JobControl::default();
        let operation = Arc::new(OcrOperation::try_begin(control.cancellation()).unwrap());
        let runner = OcrProcessRunner::new(setup.root.join("engine/bin/tesseract.exe"), setup.root.join("engine/tessdata"), setup.engine).unwrap();
        let destination = folder.path().join("synthetic-text-searchable.pdf");
        let manifest = JobManifest {
            format: MANIFEST_FORMAT, page_count: pages, source_identity: source.identity.clone(), source_name: source.source_name.clone(),
            destination: destination.to_string_lossy().into_owned(), dpi: 150, language: "eng".into(), engine_identity: "test".into(),
        };
        let workers = automatic_workers();
        let token = control.cancellation().clone();
        let settings = JobSettings { directory: folder.path().join("job"), start: JobStart::New(manifest), workers, commit: Box::new(move || token.commit().map_err(|error| error.to_string())), size_cap: crate::searchable_pdf_stream::MAX_STREAM_OUTPUT_BYTES };
        let page_source = Arc::new(InProcessSource { service: service.clone(), document_id: request.document_id, revision: request.revision, sizes: source.page_sizes, operation: operation.clone(), render_slot: Mutex::new(()) });
        let recognizer = Arc::new(TesseractRecognizer { runner, operation: operation.clone() });
        let started = std::time::Instant::now();
        let outcome = run_job(settings, page_source, recognizer, control, Arc::new(|_: &JobProgress| {}));
        let elapsed = started.elapsed();
        drop(operation);
        let JobOutcome::Published { bytes, report, .. } = outcome else { panic!("{outcome:?}") };
        eprintln!("real engine: pages={pages} workers={workers} elapsed={:.1}s pages_per_min={:.1} output={bytes} report={report:?}", elapsed.as_secs_f64(), f64::from(pages) * 60.0 / elapsed.as_secs_f64());
        assert!(report.iter().all(|entry: &PageReport| entry.outcome == crate::searchable_pdf_stream::PageOutcome::Text), "{report:?}");
        let reopened = tauri::async_runtime::block_on(service.open(destination)).unwrap();
        let reopened_request = reopened.ocr_request(0);
        let mut matched = 0;
        for page in [0, pages / 2, pages - 1] {
            let text = tauri::async_runtime::block_on(service.text(reopened_request.document_id, page as u16, reopened_request.revision)).unwrap();
            if text.contains(&format!("Page {} of {pages}", page + 1)) { matched += 1; }
            assert!(text.contains("quick brown fox"), "page {page}: {text:?}");
        }
        eprintln!("page-number lines read exactly on {matched} of 3 sampled pages");
    }
}
