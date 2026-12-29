//! The job that makes a searchable copy on the original pages.
//!
//! Its folder holds the whole document (the export of one revision) and, page by page, the words recognised on it,
//! in the clear. Nothing else is needed: the output is made in one step from the two, so a paused or interrupted job
//! gives the same bytes as one that ran through. The folder is removed when the job ends in any way but a pause; a
//! paused one is kept for [`KEPT_FOR`].
//!
//! The finished copy is checked from disk (`searchable_append_check`), rendered and read against the document page
//! by page, and only then given the chosen name, through the handle that was checked. A page that fails a check gets
//! no text: the copy is written again without it and every check runs again.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{FileRenameInfo, SetFileInformationByHandle, DELETE, FILE_SHARE_READ};

use crate::job_lock;
use crate::editor::SourceBytes;
use crate::large_ocr_commands::TesseractRecognizer;
use crate::left_copies::{self, LeftCopy};
use crate::large_ocr_job::{displayed_words, JobControl, KeepAwake, PageError, PageRecognizer, PauseReason};
use crate::load_budget::LOW_MEMORY;
use crate::ocr_process::{OcrOperation, OcrProcessError, OcrProcessRunner};
use crate::open_limits::MAX_OPEN_SOURCE_BYTES;
use crate::pdf_engine::{EngineDocument, PageTarget, RenderMode};
use crate::searchable_append::{append_new, read, sha256, verify, Sealed, NO_TEXT};
use crate::searchable_layer::{pages_in_order, PageWords, MAX_ADDED_BYTES};
use crate::searchable_pdf::SearchableWord;
use crate::searchable_pdf_stream::{hex, MAX_STREAM_OUTPUT_BYTES, PUBLISH_TEMP_MARKER};
use crate::searchable_read::{page_facts, survey_facts, text_is_base_plus, user_unit, Alone, PageFacts, PageReport, Survey, MAX_CHECKED_CHARACTERS, MAX_EXISTING_CHARACTERS};
use crate::service::{PdfService, JobDocument};

/// The jobs' place in the local app data; no other job type looks in it.
pub(crate) const ROOT_NAME: &str = "searchable-copy-jobs";
/// How long a job that was paused or cut short is kept, with its copy of the document.
pub(crate) const KEPT_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const FORMAT: u32 = 1;
/// Not `.pdf`, so that nothing previews, indexes or opens it.
const BASE: &str = "base.bin";
const MANIFEST: &str = "manifest.json";
const JOURNAL: &str = "pages.journal";
const OUTPUT: &str = "copy.part";
/// What the finished copy holds, noted before it gets its name.
const PUBLISHED: &str = "published.json";
/// Which rules chose the words in the journal. Raised with the rules: words chosen by others are read again.
const WORD_RULES: u32 = 1;
const ENGINE_SET_ASIDE: &str = "The PDF engine stopped on this document. The job is paused and keeps the pages it has read.";
/// The most objects the copy may hold, the load limit for a document.
const MAX_OBJECTS: u64 = 1_000_000;
/// The most different characters one added font can hold.
const MAX_DISTINCT_CHARACTERS: usize = 8_192;
/// What one added word takes besides its text, as a generous estimate.
const WORD_BYTES: u64 = 64;
const SPARE_DISK: u64 = 64 * 1024 * 1024;
/// How much of the base is encrypted at once.
const BASE_PIECE: usize = 32 * 1024 * 1024;
/// The most of a journal that is read: more than the words of any job that is accepted.
const MAX_JOURNAL_BYTES: u64 = 256 * 1024 * 1024;
const ATTEMPTS: u32 = 2;
/// This many pages in a row that cannot be recognised mean the engine is broken, and the job pauses.
const FAILURES_IN_A_ROW: usize = 5;
const ENGINE_FAILING: &str = "Text could not be recognised on page after page. The job is paused and keeps the pages it has read.";
const NOTHING_RECOGNISED: &str = "Text could not be recognised on any page, so no copy was saved.";
const COMPARE_EDGE: u32 = 4_096;

const GONE: &str = "That searchable copy is no longer here: it was finished or discarded in another window.";
const DAMAGED: &str = "The saved work of this searchable copy is damaged or incomplete. Discard it and start again.";
const UNREADABLE: &str = "The saved work could not be read just now. It is kept; try again.";
const EXISTS: &str = "That file already exists. Choose a new filename; a searchable copy never replaces a file.";
const TOO_LARGE: &str = "The searchable copy would be larger than 1 GiB. Nothing was saved.";
const TOO_MANY_CHARACTERS: &str = "This document has more different characters than one searchable copy can hold. Nothing was saved.";
const TOO_MANY_OBJECTS: &str = "This document has too many objects to add text to. Nothing was saved.";
const NO_SPACE: &str = "There is not enough free disk space for a searchable copy.";
const NOT_SAVED: &str = "The searchable copy could not be saved there. Check that the drive has free space and that you can save in the chosen folder.";
const LEFTOVER: &str = " Its private copy of the document could not be removed yet; it goes when the app next starts.";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    base_bytes: u64,
    base_sha256: String,
    /// [`WORD_RULES`] of the version that read the pages.
    #[serde(default)]
    rules: u32,
    /// The recognition engine; words of two engines are not mixed in one copy.
    engine: String,
    source_name: String,
    destination: String,
    /// When the document was taken, in seconds since 1970: the date of the edits the job holds.
    taken_at: u64,
}

/// A job that is not running.
#[derive(Debug)]
pub(crate) struct Listed {
    pub id: String,
    /// `None` when the job was made by another version or is damaged, and can only be discarded; or when it could
    /// not be read just now (`try_again`).
    pub source_name: Option<String>,
    pub try_again: bool,
    pub taken_at: Option<u64>,
    pub idle: Duration,
}

/// A job this process holds: its folder, the lock that says it is alive, and its base, closed to writers.
pub(crate) struct Job {
    pub id: String,
    folder: PathBuf,
    manifest: Manifest,
    base: SourceBytes,
    _base_file: File,
    _lock: File,
}

impl Job {
    pub(crate) fn source_name(&self) -> &str { &self.manifest.source_name }
    pub(crate) fn destination(&self) -> &str { &self.manifest.destination }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase { Reading, Writing, Checking, Saving }

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Progress { pub phase: Phase, pub done: usize, pub total: usize }

/// The points at which a job can be watched, stopped or, in tests, disturbed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage { Read(usize), Written, Checked, Compare(usize), Publish, Copied, Characters(usize) }

pub(crate) struct Run<'a> {
    pub service: &'a PdfService,
    pub recognizer: &'a dyn PageRecognizer,
    pub control: &'a JobControl,
    /// Pages recognised at once.
    pub workers: usize,
    pub progress: &'a dyn Fn(Progress),
    /// Called at each [`Stage`]; at `Compare` with the copy's picture of the page.
    pub at: &'a dyn Fn(Stage, &mut Vec<u8>),
}

/// How a job ended. Only a paused job keeps its folder.
#[derive(Debug)]
pub(crate) enum Ended {
    Saved { pages: Vec<PageReport> },
    Paused(String),
    Cancelled(Option<String>),
    Failed { reason: String, pages: Vec<PageReport> },
}

enum Stop { Pause(String), Cancel, Refuse(String) }

#[link(name = "kernel32")]
extern "system" {
    fn GetDiskFreeSpaceExW(directory: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
}

fn wide(path: &Path) -> Vec<u16> { path.as_os_str().encode_wide().chain(std::iter::once(0)).collect() }

/// The bytes this user may still write in `folder`, where Windows says.
fn free_bytes(folder: &Path) -> Option<u64> {
    let mut available = 0;
    (unsafe { GetDiskFreeSpaceExW(wide(folder).as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(available)
}

fn check_space(folder: &Path, needed: u64) -> Result<(), String> {
    if free_bytes(folder).is_some_and(|free| free < needed.saturating_add(SPARE_DISK)) { Err(NO_SPACE.into()) } else { Ok(()) }
}

fn is_job_id(name: &str) -> bool { name.len() == 24 && name.bytes().all(|byte| byte.is_ascii_hexdigit()) }

fn seconds_now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs()) }

/// The document and the words read from it are kept encrypted for the Windows user, as crash recovery keeps marks
/// and signatures. It keeps them from other accounts and from copies of the folder, not from this user's programs.
fn protect(data: &[u8], job: &str) -> std::io::Result<Vec<u8>> {
    crate::recovery_journal::crypt(data, &entropy(job), true).ok_or_else(|| std::io::Error::other("Windows could not encrypt the work of the searchable copy."))
}

fn unprotect(data: &[u8], job: &str) -> Option<Vec<u8>> { crate::recovery_journal::crypt(data, &entropy(job), false) }

fn entropy(job: &str) -> Vec<u8> { format!("pdf-workstation searchable copy {job}").into_bytes() }

fn job_id(folder: &Path) -> &str { folder.file_name().and_then(|name| name.to_str()).unwrap_or_default() }

/// The base in pieces, each one encrypted and led by its length, so that no second whole copy is needed in memory.
fn write_base(path: &Path, base: &[u8], job: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    for piece in base.chunks(BASE_PIECE) {
        let sealed = protect(piece, job)?;
        file.write_all(&u32::try_from(sealed.len()).map_err(std::io::Error::other)?.to_le_bytes())?;
        file.write_all(&sealed)?;
    }
    file.sync_all()
}

/// `Ok(None)` when a piece is cut short or does not open, or the whole is longer than `length`. An error means only
/// that it could not be read now.
fn read_base(file: &mut File, job: &str, length: u64) -> std::io::Result<Option<Vec<u8>>> {
    let cut = |error: std::io::Error| if error.kind() == std::io::ErrorKind::UnexpectedEof { Ok(None) } else { Err(error) };
    let mut base = Vec::new();
    let Ok(expected) = usize::try_from(length) else { return Ok(None) };
    base.try_reserve_exact(expected).map_err(std::io::Error::other)?;
    loop {
        let mut size = [0; 4];
        match file.read_exact(&mut size) {
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(Some(base)),
            other => other?,
        }
        let size = u32::from_le_bytes(size) as usize;
        if size > BASE_PIECE + 64 * 1024 { return Ok(None); }
        let mut sealed = vec![0; size];
        if let Err(error) = file.read_exact(&mut sealed) { return cut(error); }
        let Some(piece) = unprotect(&sealed, job) else { return Ok(None) };
        if (base.len() + piece.len()) as u64 > length { return Ok(None); }
        base.extend_from_slice(&piece);
    }
}

/// The destination beside which the noted temporary copy may lie. Without a usable manifest, as in a folder of
/// which only the note is left, the note speaks for itself.
fn noted_beside(folder: &Path) -> Option<PathBuf> {
    let destination = read_manifest(folder).ok().flatten().map(|manifest| manifest.destination);
    destination.or_else(|| std::fs::read_to_string(folder.join(PUBLISH_TEMP_MARKER)).ok()).map(PathBuf::from)
}

/// Removes the temporary copy beside a destination that a cut-off save may have left. One that may still be there
/// is on the job's list then (`left_copies`), and those are returned.
fn remove_temporary(folder: &Path, tries: u32, away: &[LeftCopy]) -> std::io::Result<Vec<LeftCopy>> {
    left_copies::clear_but(folder, noted_beside(folder).as_deref(), tries, away)
}

/// Removes a job folder, the manifest first: a folder without one is never offered again and goes at the next
/// start. A virus scanner may hold a new file for a moment, so it tries for about a second. If a temporary copy may
/// still be beside the destination, its list stays, and nothing else. `false` if something of the document is left.
fn remove_job(folder: &Path, away: &[LeftCopy]) -> bool {
    let Ok(copies) = remove_temporary(folder, 20, away) else {
        // The note of the file beside the destination stays for the next start; nothing of the document does.
        for name in [MANIFEST, BASE, JOURNAL, OUTPUT] { let _ = std::fs::remove_file(folder.join(name)); }
        return false;
    };
    let all_but_the_list = || -> std::io::Result<()> {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_name() != left_copies::LEFT_COPIES_FILE { std::fs::remove_file(entry.path())?; }
        }
        Ok(())
    };
    for _ in 0..20 {
        let _ = std::fs::remove_file(folder.join(MANIFEST));
        match if copies.is_empty() { std::fs::remove_dir_all(folder) } else { all_but_the_list() } {
            Ok(()) => return true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    false
}

/// Time since the job last wrote anything.
fn idle(folder: &Path) -> Duration {
    let written = [MANIFEST, JOURNAL, BASE].iter().filter_map(|name| std::fs::metadata(folder.join(name)).and_then(|data| data.modified()).ok()).max();
    written.and_then(|time| SystemTime::now().duration_since(time).ok()).unwrap_or(Duration::ZERO)
}

/// `Ok(None)` for one of another version or that is not a manifest. An error means only that it could not be read now.
fn read_manifest(folder: &Path) -> std::io::Result<Option<Manifest>> {
    let mut bytes = Vec::new();
    File::open(folder.join(MANIFEST))?.take(64 * 1024).read_to_end(&mut bytes)?;
    Ok(serde_json::from_slice::<Manifest>(&bytes).ok().filter(|manifest| manifest.format == FORMAT))
}

fn write_manifest(folder: &Path, manifest: &Manifest) -> std::io::Result<()> {
    let temporary = folder.join("manifest.new");
    let mut file = File::create(&temporary)?;
    file.write_all(&serde_json::to_vec(manifest)?)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(temporary, folder.join(MANIFEST))
}

fn job_folders(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    entries.flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok().filter(|name| is_job_id(name))?;
        let kind = entry.file_type().ok()?;
        (kind.is_dir() && !kind.is_symlink()).then(|| (name, entry.path()))
    }).collect()
}

/// Startup clean-up, to be run at every start. A folder whose lock is held belongs to a running job and is not
/// touched; the lock is held while another is cleaned, so that no window resumes it meanwhile. One without a
/// manifest goes at once, and any other after [`KEPT_FOR`]. From a job that stays, a copy that a crash left, here or
/// beside its destination, goes now. A drive can take long to say that it is away, so it is asked before the lock.
pub(crate) fn sweep(root: &Path) {
    for (_, folder) in job_folders(root) {
        if job_lock::held(&folder) { continue; }
        let away = left_copies::away(&folder, noted_beside(&folder).as_deref());
        let Ok(_lock) = job_lock::take(&folder) else { continue };
        if !folder.join(MANIFEST).exists() || idle(&folder) > KEPT_FOR {
            remove_job(&folder, &away);
        } else {
            let _ = std::fs::remove_file(folder.join(OUTPUT));
            let _ = remove_temporary(&folder, 1, &away);
        }
    }
    job_lock::remove_left(root, is_job_id);
}

/// The jobs that are not running, oldest first.
pub(crate) fn list(root: &Path) -> Vec<Listed> {
    let mut jobs: Vec<Listed> = job_folders(root).into_iter().filter(|(_, folder)| !job_lock::held(folder) && folder.join(MANIFEST).exists()).map(|(id, folder)| {
        let read = read_manifest(&folder);
        let try_again = read.is_err();
        let manifest = read.ok().flatten();
        Listed { id, try_again, idle: idle(&folder), taken_at: manifest.as_ref().map(|manifest| manifest.taken_at), source_name: manifest.map(|manifest| manifest.source_name) }
    }).collect();
    jobs.sort_by(|left, right| right.idle.cmp(&left.idle));
    jobs
}

/// Removes a job that is not running.
pub(crate) fn discard(root: &Path, id: &str) -> Result<(), String> {
    if !is_job_id(id) { return Err(DAMAGED.into()); }
    let folder = root.join(id);
    let _lock = job_lock::take(&folder).map_err(|_| "That searchable copy is being made now.".to_owned())?;
    if remove_job(&folder, &[]) { Ok(()) } else { Err(format!("Not everything could be removed.{LEFTOVER}")) }
}

fn destination_problem(destination: &Path, root: &Path) -> Result<(), String> {
    if destination.exists() { return Err(EXISTS.into()); }
    crate::redaction_job::validate_destination(destination, root.parent().unwrap_or(root))
}

/// Takes the document as it is at `revision` and makes a job for it. Every refusal comes before the job folder.
pub(crate) fn start(service: &PdfService, root: &Path, id: u64, revision: u64, destination: &Path, engine: &str) -> Result<Job, String> {
    destination_problem(destination, root)?;
    let (base, source_name) = service.keep_pages_base_blocking(id, revision)?;
    create(root, base, source_name, destination, engine)
}

/// In the order that leaves nothing usable behind if it is cut short: lock, folder, base, then the manifest.
fn create(root: &Path, base: Vec<u8>, source_name: String, destination: &Path, engine: &str) -> Result<Job, String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let length = base.len() as u64;
    if length >= MAX_STREAM_OUTPUT_BYTES { return Err(TOO_LARGE.into()); }
    let failed = |_: std::io::Error| "Could not create the searchable copy's work folder.".to_owned();
    std::fs::create_dir_all(root).map_err(failed)?;
    // The base and the finished copy here, and a third copy on another drive.
    check_space(root, length * 2)?;
    if let Some(folder) = destination.parent() { check_space(folder, length)?; }
    let unique = format!("{:?}|{}|{}", SystemTime::now(), std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let id = hex(&sha256(unique.as_bytes())[..12]);
    let folder = root.join(&id);
    let held = job_lock::take(&folder).map_err(failed)?;
    std::fs::create_dir(&folder).map_err(failed)?;
    let manifest = Manifest { format: FORMAT, base_bytes: length, base_sha256: hex(&sha256(&base)), rules: WORD_RULES, engine: engine.to_owned(), source_name, destination: destination.to_string_lossy().into_owned(), taken_at: seconds_now() };
    let written = (|| {
        write_base(&folder.join(BASE), &base, &id)?;
        write_manifest(&folder, &manifest)?;
        OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(folder.join(BASE))
    })();
    match written {
        Ok(base_file) => Ok(Job { id, folder, manifest, base: base.into(), _base_file: base_file, _lock: held }),
        Err(error) => { remove_job(&folder, &[]); Err(failed(error)) }
    }
}

/// Takes up a job that was paused or cut short, if its base is still the one it was made from.
pub(crate) fn resume(root: &Path, id: &str, engine: &str, destination: Option<&Path>) -> Result<Job, String> {
    if !is_job_id(id) { return Err(DAMAGED.into()); }
    let folder = root.join(id);
    // Listed here, then finished or discarded elsewhere: that is not damage.
    if !folder.is_dir() { return Err(GONE.into()); }
    let held = job_lock::take(&folder).map_err(|_| "That searchable copy is being made now.".to_owned())?;
    if !folder.is_dir() { return Err(GONE.into()); }
    // What a cut-off run left goes before anything new is noted.
    let _ = std::fs::remove_file(folder.join(OUTPUT));
    remove_temporary(&folder, 1, &[]).map_err(|_| UNREADABLE)?;
    // Only what is wrong in the files is damage. A file that another program holds for a moment can be tried again.
    let unread = |error: std::io::Error| if error.kind() == std::io::ErrorKind::NotFound { DAMAGED.to_owned() } else { UNREADABLE.to_owned() };
    let mut manifest = read_manifest(&folder).map_err(unread)?.ok_or(DAMAGED)?;
    if manifest.engine != engine { return Err("This searchable copy was started with another OCR engine. Discard it and start again.".into()); }
    let mut file = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0).open(folder.join(BASE)).map_err(unread)?;
    if manifest.base_bytes >= MAX_STREAM_OUTPUT_BYTES { return Err(DAMAGED.into()); }
    let base = read_base(&mut file, id, manifest.base_bytes).map_err(unread)?.ok_or(DAMAGED)?;
    if base.len() as u64 != manifest.base_bytes || hex(&sha256(&base)) != manifest.base_sha256 { return Err(DAMAGED.into()); }
    let stale = manifest.rules != WORD_RULES;
    if stale {
        match std::fs::remove_file(folder.join(JOURNAL)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(UNREADABLE.into()),
            _ => manifest.rules = WORD_RULES,
        }
    }
    if let Some(destination) = destination {
        destination_problem(destination, root)?;
        manifest.destination = destination.to_string_lossy().into_owned();
    }
    if stale || destination.is_some() {
        write_manifest(&folder, &manifest).map_err(|_| "The job's record could not be saved. The work is kept; try again.".to_owned())?;
    }
    Ok(Job { id: id.to_owned(), folder, manifest, base: base.into(), _base_file: file, _lock: held })
}

/// What was made of one page, as the journal keeps it. Boxes are kept as bits, so that a resumed job writes the
/// same bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record { page: usize, words: Vec<([u64; 4], String)>, covered: usize, under_mark: usize, already_there: usize, alone: Option<Alone> }

impl Record {
    fn alone(page: usize, reason: Alone) -> Self { Self { page, words: Vec::new(), covered: 0, under_mark: 0, already_there: 0, alone: Some(reason) } }
    fn words(&self) -> Vec<SearchableWord> {
        self.words.iter().map(|([x, y, width, height], text)| SearchableWord { x: f64::from_bits(*x), y: f64::from_bits(*y), width: f64::from_bits(*width), height: f64::from_bits(*height), text: text.clone() }).collect()
    }
    fn report(&self) -> PageReport {
        PageReport { page: self.page, added: self.words.len(), covered: self.covered, under_mark: self.under_mark, already_there: self.already_there, alone: self.alone }
    }
}

/// How often the journal is forced to disk. What a power cut loses is only read again.
const SYNC_EVERY: Duration = Duration::from_secs(10);

/// Each line is one record, encrypted and written as Base64.
struct Journal { file: File, job: String, synced: std::time::Instant }

impl Journal {
    /// The pages already read. A line that is not whole, and all after it, is cut off.
    fn open(path: &Path, page_count: usize) -> std::io::Result<(Self, BTreeMap<usize, Record>)> {
        let job = path.parent().map(job_id).unwrap_or_default().to_owned();
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        let mut data = Vec::new();
        Read::by_ref(&mut file).take(MAX_JOURNAL_BYTES).read_to_end(&mut data)?;
        let (mut done, mut good) = (BTreeMap::new(), 0_usize);
        for line in data.split_inclusive(|byte| *byte == b'\n') {
            let record = line.strip_suffix(b"\n").and_then(|line| STANDARD.decode(line).ok()).and_then(|sealed| unprotect(&sealed, &job)).and_then(|json| serde_json::from_slice::<Record>(&json).ok()).filter(|record| record.page < page_count);
            let Some(record) = record else { break };
            good += line.len();
            done.insert(record.page, record);
        }
        file.set_len(good as u64)?;
        file.seek(std::io::SeekFrom::Start(good as u64))?;
        Ok((Self { file, job, synced: std::time::Instant::now() }, done))
    }

    fn append(&mut self, record: &Record) -> std::io::Result<()> {
        let mut line = STANDARD.encode(protect(&serde_json::to_vec(record)?, &self.job)?).into_bytes();
        line.push(b'\n');
        self.file.write_all(&line)?;
        if self.synced.elapsed() >= SYNC_EVERY { self.sync()?; }
        Ok(())
    }

    fn sync(&mut self) -> std::io::Result<()> {
        self.synced = std::time::Instant::now();
        self.file.sync_data()
    }
}

/// A document of this job in the engine, closed again when dropped.
struct Loaded<'a> { service: &'a PdfService, handle: u64 }

impl<'a> Loaded<'a> {
    fn open(service: &'a PdfService, bytes: SourceBytes) -> Result<Self, String> {
        Ok(Self { service, handle: service.keep_pages_open_blocking(bytes)? })
    }
    fn work<T: Send + 'static>(&self, work: impl for<'d> FnOnce(&JobDocument<'d>) -> T + Send + 'static) -> Result<T, Stop> {
        self.service.keep_pages_work_blocking(self.handle, work).map_err(Stop::Pause)
    }
    /// Whether the engine has set the document aside, as after its helper process died on it.
    fn set_aside(&self) -> Result<bool, Stop> { self.work(|document| document.page_sizes().is_err()) }
    fn retry(&self) -> Result<(), Stop> { self.work(|document| document.retry()) }
    fn picture(&self, page: usize, mode: RenderMode, width: u32, height: u32) -> Result<Option<Vec<u8>>, Stop> {
        self.work(move |document| {
            let mut pixels = vec![0; width as usize * height as usize * 4];
            document.render_bgra_into(PageTarget::Source(page), mode, width, height, &mut pixels).ok().map(|()| pixels)
        })
    }
}

impl Drop for Loaded<'_> {
    fn drop(&mut self) { self.service.keep_pages_close(self.handle); }
}

fn checkpoint(run: &Run<'_>) -> Result<(), Stop> {
    match run.control.stop_asked() {
        Some(true) => Err(Stop::Cancel),
        Some(false) => Err(Stop::Pause("Paused.".into())),
        None => Ok(()),
    }
}

/// The OCR engine for one job. Its processes answer to the job's own cancel signal, so that pause and cancel stop
/// a page that is being read. `run` must be given the same `control`.
pub(crate) fn engine_recognizer(runner: OcrProcessRunner, control: &JobControl) -> Result<TesseractRecognizer, OcrProcessError> {
    Ok(TesseractRecognizer { runner, operation: Arc::new(OcrOperation::try_begin(control.cancellation())?) })
}

/// The words recognition finds on a page, in displayed points; `None` when it failed twice.
fn recognise(recognizer: &dyn PageRecognizer, control: &JobControl, survey: &Survey) -> Result<Option<Vec<SearchableWord>>, Stop> {
    let mut p6 = format!("P6\n{} {}\n255\n", survey.width, survey.height).into_bytes();
    p6.reserve(survey.picture.len() / 4 * 3);
    for pixel in survey.picture.chunks_exact(4) { p6.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]); }
    for _ in 0..ATTEMPTS {
        match recognizer.recognize_tsv(&p6, control.cancellation()) {
            Ok((tsv, skew)) => if let Ok(words) = displayed_words(&tsv, skew, survey.width, survey.height, survey.size.0, survey.size.1) { return Ok(Some(words)) },
            Err(PageError::Page(..)) => {}
            Err(PageError::Job(reason)) => return Err(Stop::Pause(match reason { PauseReason::EngineFailing(message) | PauseReason::Document(message) | PauseReason::Disk(message) | PauseReason::Publish(message) => message, PauseReason::User | PauseReason::SizeLimit => "Paused.".into() })),
            // Recognition is stopped by pause and cancel alike.
            Err(PageError::Cancelled) => return Err(if run_cancelled(control) { Stop::Cancel } else { Stop::Pause("Paused.".into()) }),
        }
    }
    Ok(None)
}

fn run_cancelled(control: &JobControl) -> bool { control.stop_asked() == Some(true) }

/// What is kept of the base's parsed form.
struct Pages { facts: Vec<Result<PageFacts, Alone>>, units: Vec<f32> }

fn pages_of(base: &[u8]) -> Result<Pages, Stop> {
    let document = read::admitted(base).map_err(pause_or_refuse)?;
    let ids = pages_in_order(&document).map_err(Stop::Refuse)?;
    // Each page with text gets at most a content stream and a resources object, besides the few font objects.
    if u64::from(document.max_id) + 2 * ids.len() as u64 + 64 > MAX_OBJECTS { return Err(Stop::Refuse(TOO_MANY_OBJECTS.into())); }
    Ok(Pages { facts: ids.iter().map(|id| page_facts(&document, *id)).collect(), units: ids.iter().map(|id| user_unit(&document, *id)).collect() })
}

/// What the words so far add to the copy, counted while pages are read so that a job too large for it stops early.
#[derive(Default)]
struct Added { characters: HashSet<char>, bytes: u64 }

impl Added {
    fn count(&mut self, record: &Record, base: u64) -> Result<(), Stop> {
        for (_, text) in &record.words {
            self.characters.extend(text.chars());
            self.bytes += WORD_BYTES + 4 * text.len() as u64;
        }
        if self.characters.len() > MAX_DISTINCT_CHARACTERS { return Err(Stop::Refuse(TOO_MANY_CHARACTERS.into())); }
        if self.bytes > MAX_ADDED_BYTES as u64 || base + self.bytes >= MAX_STREAM_OUTPUT_BYTES { return Err(Stop::Refuse(TOO_LARGE.into())); }
        Ok(())
    }
}

/// One page's survey. If the engine stopped on it, it is tried once more, and then the job pauses.
fn survey_page(shown: &Loaded<'_>, facts: &PageFacts, page: usize) -> Result<Result<Survey, Alone>, Stop> {
    for _ in 0..2 {
        let facts = facts.clone();
        let survey = shown.work(move |document| survey_facts(&facts, document, page, MAX_EXISTING_CHARACTERS))?;
        if survey.is_ok() || !shown.set_aside()? { return Ok(survey); }
        shown.retry()?;
    }
    Err(Stop::Pause(ENGINE_SET_ASIDE.into()))
}

fn read_pages(job: &Job, run: &Run<'_>, shown: &Loaded<'_>, facts: &[Result<PageFacts, Alone>]) -> Result<BTreeMap<usize, Record>, Stop> {
    let journal_failed = |_: std::io::Error| Stop::Pause("The searchable copy's work could not be saved. Check that the drive has free space.".into());
    let total = facts.len();
    let (mut journal, mut done) = Journal::open(&job.folder.join(JOURNAL), total).map_err(journal_failed)?;
    let mut added = Added::default();
    for record in done.values() { added.count(record, job.manifest.base_bytes)?; }
    // Pages that could not be recognised in an earlier run are tried once more, after all the others, so that they
    // cannot hold up the rest for good.
    let unreadable = |record: &Record| record.alone == Some(Alone::Recognition);
    let earlier: BTreeSet<usize> = done.values().filter(|record| unreadable(record)).map(|record| record.page).collect();
    let waiting: Vec<usize> = (0..total).filter(|page| !done.contains_key(page)).chain(earlier.iter().copied()).collect();
    let mut read_so_far = total - waiting.len();
    let mut read_now = false;
    let mut failed_in_a_row = 0;
    for pages in waiting.chunks(run.workers.max(1)) {
        checkpoint(run)?;
        (run.progress)(Progress { phase: Phase::Reading, done: read_so_far, total });
        let mut surveys = Vec::with_capacity(pages.len());
        for &page in pages {
            let survey = match &facts[page] {
                Err(reason) => Err(*reason),
                Ok(facts) => survey_page(shown, facts, page)?,
            };
            surveys.push((page, survey));
            checkpoint(run)?;
        }
        let (recognizer, control) = (run.recognizer, run.control);
        let records = std::thread::scope(|scope| {
            let workers: Vec<_> = surveys.iter().map(|(page, survey)| scope.spawn(move || -> Result<Record, Stop> {
                let survey = match survey { Ok(survey) => survey, Err(reason) => return Ok(Record::alone(*page, *reason)) };
                let Some(found) = recognise(recognizer, control, survey)? else { return Ok(Record::alone(*page, Alone::Recognition)) };
                let kept = survey.new_words(found);
                let words = kept.words.into_iter().map(|word| ([word.x.to_bits(), word.y.to_bits(), word.width.to_bits(), word.height.to_bits()], word.text)).collect();
                Ok(Record { page: *page, words, covered: kept.covered, under_mark: kept.under_mark, already_there: kept.already_there, alone: None })
            })).collect();
            workers.into_iter().map(|worker| worker.join().unwrap_or_else(|_| Err(Stop::Pause("Recognition stopped unexpectedly.".into())))).collect::<Vec<_>>()
        });
        for record in records {
            let record = record?;
            added.count(&record, job.manifest.base_bytes)?;
            let page = record.page;
            if unreadable(&record) {
                if !earlier.contains(&page) { failed_in_a_row += 1; }
            } else if record.alone.is_none() {
                (failed_in_a_row, read_now) = (0, true);
            }
            journal.append(&record).map_err(journal_failed)?;
            read_so_far += 1;
            done.insert(page, record);
            (run.at)(Stage::Read(page), &mut Vec::new());
            if failed_in_a_row >= FAILURES_IN_A_ROW {
                journal.sync().map_err(journal_failed)?;
                return Err(Stop::Pause(ENGINE_FAILING.into()));
            }
        }
    }
    journal.sync().map_err(journal_failed)?;
    // Before pages are left without text in a run that read nothing, the engine must show that it still works, by
    // reading again a page it read before. A broken engine pauses the job.
    if !read_now && done.values().any(|record| unreadable(record)) {
        match done.values().filter(|record| record.alone.is_none()).max_by_key(|record| record.words.len()) {
            Some(known) => {
                let (page, Ok(facts)) = (known.page, &facts[known.page]) else { return Err(Stop::Pause(ENGINE_FAILING.into())) };
                let survey = survey_page(shown, facts, page)?;
                let reads = match &survey { Ok(survey) => recognise(run.recognizer, run.control, survey)?.is_some(), Err(_) => false };
                if !reads { return Err(Stop::Pause(ENGINE_FAILING.into())); }
            }
            // No page was ever read, and each has failed in two runs: there is no work to keep.
            None if waiting.iter().all(|page| earlier.contains(page)) => return Err(Stop::Refuse(NOTHING_RECOGNISED.into())),
            None => return Err(Stop::Pause(ENGINE_FAILING.into())),
        }
    }
    Ok(done)
}

/// A reason that may be gone on another try pauses the job; any other ends it.
fn pause_or_refuse(reason: String) -> Stop {
    if reason.starts_with(crate::searchable_append::WRITE_FAILED) || reason.starts_with(crate::searchable_append::READ_FAILED) || reason.starts_with(LOW_MEMORY) { Stop::Pause(reason) } else { Stop::Refuse(reason) }
}

/// The finished copy must open as any file does, within the limits of opening, before it gets its name.
fn opens_again(copy: &[u8]) -> Result<(), Stop> {
    if copy.len() as u64 > MAX_OPEN_SOURCE_BYTES { return Err(Stop::Refuse(TOO_LARGE.into())); }
    crate::pdf_load::would_open(copy).map_err(|failure| {
        let reason = format!("The finished copy could not be checked by opening it, so it was not saved. {failure}");
        if failure.may_pass_later() { Stop::Pause(reason) } else { Stop::Refuse(reason) }
    })
}

/// The size at which a page is compared: 150 DPI, or the largest the raster limits allow.
fn compare_size(size: (f32, f32), unit: f32) -> Result<(u32, u32), Stop> {
    let (width, height) = (size.0 * unit, size.1 * unit);
    if let Ok((raster, _)) = crate::ocr::raster_dimensions_fitting(width, height) { return Ok((raster.width, raster.height)); }
    let long = width.max(height);
    if !(long.is_finite() && long > 0.0) { return Err(Stop::Refuse(crate::searchable_append_check::NOT_EXPECTED.into())); }
    let scale = |side: f32| ((side / long * COMPARE_EDGE as f32) as u32).max(1);
    Ok((scale(width), scale(height)))
}

/// The pages given text on which the copy does not look (as shown and as printed) or read as the document does, or
/// on which the document does not render the same twice. A difference on any other page refuses the whole copy.
fn compare(run: &Run<'_>, base: &Loaded<'_>, output: &Loaded<'_>, units: &[f32], words: &[PageWords]) -> Result<BTreeSet<usize>, Stop> {
    let refused = || Stop::Refuse(crate::searchable_append_check::NOT_EXPECTED.into());
    let mut wrong = BTreeSet::new();
    for (page, unit) in units.iter().enumerate() {
        checkpoint(run)?;
        (run.progress)(Progress { phase: Phase::Checking, done: page, total: units.len() });
        let added = words.iter().find(|entry| entry.page == page).map(|entry| entry.words.clone());
        // A stopped engine gives no size, picture or text: the job pauses, and nothing is concluded from it.
        let alive = || if base.set_aside()? || output.set_aside()? { Err(Stop::Pause(ENGINE_SET_ASIDE.into())) } else { Ok(()) };
        let size = base.work(move |document| document.source_page_size(page).ok())?;
        if size.is_none() { alive()?; }
        let size = size.ok_or_else(refused)?;
        let (width, height) = compare_size(size, *unit)?;
        let mut same = true;
        for mode in [RenderMode::Viewer, RenderMode::Print] {
            let before = base.picture(page, mode, width, height)?;
            let mut after = output.picture(page, mode, width, height)?;
            if let Some(after) = &mut after { (run.at)(Stage::Compare(page), after); }
            // A page given text must render the same twice and the same with it. An untouched page whose own
            // rendering varies cannot be judged by pixels; its objects are proven unchanged.
            if added.is_some() {
                same &= before.is_some() && before == after && base.picture(page, mode, width, height)? == before;
            } else if before != after && base.picture(page, mode, width, height)? == before {
                alive()?;
                return Err(refused());
            }
        }
        let read = |document: &Loaded<'_>| document.work(move |document| document.placed_characters(page, MAX_CHECKED_CHARACTERS).ok().flatten());
        let (before, mut after) = (read(base)?, read(output)?);
        // Lets a test take a character out of what is read back.
        let mut spoil = Vec::new();
        (run.at)(Stage::Characters(page), &mut spoil);
        if !spoil.is_empty() && after.as_mut().and_then(Vec::pop).is_none() { after = None; }
        alive()?;
        match added {
            Some(added) => {
                let reads = matches!((&before, &after), (Some(before), Some(after)) if text_is_base_plus(before, after, size, &added));
                if !(same && reads) { wrong.insert(page); }
            }
            None => {
                let reads = match (&before, &after) { (Some(before), Some(after)) => text_is_base_plus(before, after, size, &[]), (before, after) => before == after };
                if !reads { return Err(refused()); }
            }
        }
    }
    Ok(wrong)
}

/// Gives the file behind `file` the name `to`, never replacing a file. The handle needs delete access.
fn name_by_handle(file: &File, to: &Path) -> windows::core::Result<()> {
    let name: Vec<u16> = to.as_os_str().encode_wide().collect();
    // FILE_RENAME_INFO: no replacing, no root directory, the name's length in bytes, then the name.
    let length = 20 + name.len() * 2 + 2;
    let mut buffer = vec![0_u64; length.div_ceil(8)];
    let start = buffer.as_mut_ptr().cast::<u8>();
    // SAFETY: the buffer holds `length` bytes, aligned to 8; the writes stay inside it.
    unsafe {
        start.add(16).cast::<u32>().write((name.len() * 2) as u32);
        std::ptr::copy_nonoverlapping(name.as_ptr(), start.add(20).cast::<u16>(), name.len());
        SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileRenameInfo, buffer.as_ptr().cast(), length as u32)
    }
}

fn name_problem(error: windows::core::Error) -> Stop {
    Stop::Pause(if error.code() == ERROR_ALREADY_EXISTS.to_hresult() { EXISTS.into() } else { NOT_SAVED.into() })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Published { sha256: String, pages: Vec<PageReport> }

/// The report of this job's copy, if the file at `destination` is that copy.
fn published(folder: &Path, destination: &Path) -> Option<Vec<PageReport>> {
    let note: Published = serde_json::from_slice(&std::fs::read(folder.join(PUBLISHED)).ok()?).ok()?;
    let file = File::open(destination).ok()?;
    if file.metadata().ok()?.len() >= MAX_STREAM_OUTPUT_BYTES { return None; }
    let mut bytes = Vec::new();
    file.take(MAX_STREAM_OUTPUT_BYTES).read_to_end(&mut bytes).ok()?;
    (hex(&sha256(&bytes)) == note.sha256).then_some(note.pages)
}

/// The finished copy: written under a temporary name beside it, which the job folder
/// records first, read back and compared, and named through the handle that wrote it.
fn copy_then_name(run: &Run<'_>, folder: &Path, sealed: &Sealed, destination: &Path) -> Result<(), Stop> {
    let failed = |_: std::io::Error| Stop::Pause(NOT_SAVED.into());
    let parent = destination.parent().ok_or_else(|| Stop::Pause(NOT_SAVED.into()))?;
    let unique = format!("{:?}|{}", SystemTime::now(), std::process::id());
    let temporary = parent.join(format!(".tmp{}", &hex(&sha256(unique.as_bytes()))[..6]));
    // One note at a time: an earlier temporary file is gone, or on the list, before its name is forgotten.
    remove_temporary(folder, 20, &[]).map_err(|_| Stop::Pause("The note about a temporary file from an earlier try could not be updated. Nothing was saved. Try again.".into()))?;
    left_copies::mark_new(folder, &temporary).map_err(failed)?;
    let marker = folder.join(PUBLISH_TEMP_MARKER);
    let made = OpenOptions::new().read(true).write(true).create_new(true).access_mode(GENERIC_READ.0 | GENERIC_WRITE.0 | DELETE.0).share_mode(FILE_SHARE_READ.0).open(&temporary);
    // Not made, so what has that name is not this job's.
    if made.is_err() { left_copies::unmark(&marker); }
    let mut file = made.map_err(failed)?;
    let named = (|| {
        file.write_all(&sealed.bytes).and_then(|()| file.sync_all()).map_err(failed)?;
        let mut back = Vec::with_capacity(sealed.bytes.len());
        file.seek(std::io::SeekFrom::Start(0)).and_then(|_| file.read_to_end(&mut back)).map_err(failed)?;
        (run.at)(Stage::Copied, &mut back);
        if sha256(&back) != sha256(&sealed.bytes) { return Err(Stop::Pause(NOT_SAVED.into())); }
        checkpoint(run)?;
        name_by_handle(&file, destination).map_err(name_problem)
    })();
    drop(file);
    if named.is_ok() || std::fs::remove_file(&temporary).is_ok() { left_copies::unmark(&marker); }
    named
}

fn publish(run: &Run<'_>, folder: &Path, sealed: &Sealed, destination: &Path) -> Result<(), Stop> {
    (run.progress)(Progress { phase: Phase::Saving, done: 0, total: 1 });
    (run.at)(Stage::Publish, &mut Vec::new());
    // The last moment at which pause or cancel still counts.
    checkpoint(run)?;
    // Never moved out of the work folder: a moved file keeps that folder's permissions, not the chosen folder's.
    copy_then_name(run, folder, sealed, destination)
}

fn work(job: &Job, run: &Run<'_>, report: &mut Vec<PageReport>) -> Result<(), Stop> {
    let destination = PathBuf::from(&job.manifest.destination);
    if destination.exists() {
        let Some(pages) = published(&job.folder, &destination) else { return Err(Stop::Pause(EXISTS.into())) };
        *report = pages;
        return Ok(());
    }
    check_space(&job.folder, job.manifest.base_bytes).map_err(Stop::Pause)?;
    let Pages { facts, units } = pages_of(&job.base)?;
    let base = Loaded::open(run.service, job.base.clone()).map_err(Stop::Pause)?;
    let sizes: Vec<(f32, f32)> = base.work(|document| document.page_sizes())?.map_err(Stop::Pause)?.into_iter().map(|size| (size.width, size.height)).collect();
    if sizes.len() != facts.len() { return Err(Stop::Refuse(crate::searchable_layer::ENGINES_DISAGREE.into())); }
    let records = read_pages(job, run, &base, &facts)?;
    *report = records.values().map(Record::report).collect();

    let output = job.folder.join(OUTPUT);
    let base_hash = sha256(&job.base);
    let mut dropped = BTreeSet::new();
    loop {
        checkpoint(run)?;
        (run.progress)(Progress { phase: Phase::Writing, done: 0, total: 1 });
        let mut words: Vec<PageWords> = records.values().filter(|record| !record.words.is_empty() && !dropped.contains(&record.page)).map(|record| PageWords { page: record.page, words: record.words() }).collect();
        if words.is_empty() { return Err(Stop::Refuse(NO_TEXT.into())); }
        match std::fs::remove_file(&output) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(Stop::Pause(NOT_SAVED.into())),
            _ => {}
        }
        let appended = append_new(&output, job.base.to_vec(), &sizes, &words).map_err(pause_or_refuse)?;
        for (page, reason) in appended.left_out {
            if let Some(entry) = report.get_mut(page) { (entry.added, entry.alone) = (0, Some(Alone::Layer(reason))); }
            dropped.insert(page);
        }
        words.retain(|entry| appended.pages.contains(&entry.page));
        (run.at)(Stage::Written, &mut Vec::new());
        checkpoint(run)?;
        let sealed = verify(&output, job.base.len(), &base_hash, &words).map_err(pause_or_refuse)?;
        opens_again(&sealed.bytes)?;
        (run.at)(Stage::Checked, &mut Vec::new());
        checkpoint(run)?;
        let copy = Loaded::open(run.service, sealed.bytes.clone()).map_err(Stop::Pause)?;
        let count = copy.work(|document| document.page_count())?;
        if count != sizes.len() { return Err(Stop::Refuse(crate::searchable_append_check::NOT_EXPECTED.into())); }
        let wrong = compare(run, &base, &copy, &units, &words)?;
        if wrong.is_empty() {
            let note = Published { sha256: hex(&sha256(&sealed.bytes)), pages: report.clone() };
            File::create(job.folder.join(PUBLISHED)).and_then(|mut file| file.write_all(&serde_json::to_vec(&note)?).and_then(|()| file.sync_all())).map_err(|_| Stop::Pause(NOT_SAVED.into()))?;
            return publish(run, &job.folder, &sealed, &destination);
        }
        for page in wrong {
            if let Some(entry) = report.get_mut(page) { (entry.added, entry.alone) = (0, Some(Alone::Changed)); }
            dropped.insert(page);
        }
    }
}

/// Runs a job to its end or to a pause.
pub(crate) fn run(job: Job, run: &Run<'_>) -> Ended {
    let _awake = KeepAwake::new();
    let mut pages = Vec::new();
    let outcome = work(&job, run, &mut pages);
    // A cancel asked while something else failed still removes the job.
    let outcome = match outcome { Err(Stop::Pause(_)) if run_cancelled(run.control) => Err(Stop::Cancel), other => other };
    if let Err(Stop::Pause(reason)) = outcome {
        let _ = std::fs::remove_file(job.folder.join(OUTPUT));
        return Ended::Paused(reason);
    }
    // Closes the base and keeps the lock until the folder is gone.
    let Job { folder, _base_file, _lock, .. } = job;
    drop(_base_file);
    let left = (!remove_job(&folder, &[])).then_some(LEFTOVER);
    match outcome {
        Ok(()) => Ended::Saved { pages },
        Err(Stop::Cancel) => Ended::Cancelled(left.map(|left| left.trim().to_owned())),
        Err(Stop::Refuse(reason) | Stop::Pause(reason)) => Ended::Failed { reason: format!("{reason}{}", left.unwrap_or_default()), pages },
    }
}

#[cfg(test)]
#[path = "searchable_keep_job_tests.rs"]
mod tests;
