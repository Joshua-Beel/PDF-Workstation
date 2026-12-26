use crate::recovery_journal::{decode_recovery, encode_recovery, header_source, header_version, RecoveryRecord, SourceIdentity, HEADER_BYTES, MAGIC, NEWEST_VERSION, PROTECTED_RECORD_NOTICE};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};
use tempfile::Builder;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FileDispositionInfo, MoveFileExW, SetFileInformationByHandle, FILE_DISPOSITION_INFO, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    },
};

pub(crate) const MAX_RECORD_BYTES: u64 = 32 * 1024 * 1024;
const TEMP_PREFIX: &str = ".smacrec-";
const TEMP_SUFFIX: &str = ".tmp";
const TEMP_RANDOM_CHARS: usize = 6;
pub(crate) const MAX_PERSISTENT_RECORDS: usize = 512;
pub(crate) const MAX_PERSISTENT_BYTES: u64 = 128 * 1024 * 1024;
const MAX_DIRECTORY_ENTRIES: usize = 4096;
const WRITER_LOCK_NAME: &str = ".smacrec-writer.lock";
/// Held open, shared, by every process from before it first uses recovery data until its worker ends; held alone while
/// finished records are pruned.
const LIFETIME_LOCK_NAME: &str = ".smacrec-lifetime.lock";
/// Pruning of finished records at startup (SM7, 2026-12-25): it starts above the first count and stops at the second.
const PRUNE_ABOVE: usize = 384;
const PRUNE_TO: usize = 256;
const MAX_PRUNED_PER_START: usize = 256;
const PRUNE_MIN_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// No new file is looked at after this long, so another process waiting to start is not held up. Longer in tests, which
/// check how many files go and may share a busy disk.
const PRUNE_TIME: Duration = Duration::from_secs(if cfg!(test) { 120 } else { 5 });
/// How long a worker waits at its start for another process that is pruning, and later before it refuses a step that
/// needs crash recovery.
const START_WAIT: Duration = if cfg!(test) { Duration::from_millis(500) } else { Duration::from_secs(10) };
const RETRY_WAIT: Duration = Duration::from_millis(500);
/// Where an unreadable record is moved when the user sets it aside (S0, SM7 J11). Never deleted.
pub(crate) const QUARANTINE_DIR: &str = "quarantine";
const REPARSE_POINT: u32 = 0x400;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const READ_ACCESS: u32 = 0x8000_0000;
const READ_AND_DELETE_ACCESS: u32 = READ_ACCESS | 0x0001_0000;
const SHARE_READ: u32 = 0x1;
const SHARING_VIOLATION: i32 = 32;
static WRITER: OnceLock<Mutex<()>> = OnceLock::new();
#[cfg(test)]
static FAIL_AFTER_PUBLISH: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(crate) fn fail_next_verification_after_publish() { FAIL_AFTER_PUBLISH.store(true, Ordering::Release); }

/// Faults for the next write on this thread, so tests that run at the same time do not meet them.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WriteFault { DiskFullWhileWriting, SynchronizeFails, WrittenBytesDiffer, ExitBeforePublish }
#[cfg(test)]
thread_local! { static WRITE_FAULT: std::cell::Cell<Option<WriteFault>> = const { std::cell::Cell::new(None) }; }
#[cfg(test)]
fn write_fault(fault: WriteFault) -> bool {
    WRITE_FAULT.with(|next| next.get() == Some(fault) && next.replace(None).is_some())
}

fn writer() -> &'static Mutex<()> {
    WRITER.get_or_init(|| Mutex::new(()))
}
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
fn record_name(source: SourceIdentity) -> String {
    let mut name = String::with_capacity(68);
    for byte in source.sha256 {
        name.push_str(&format!("{byte:02x}"));
    }
    name.push_str(".smacrec");
    name
}

pub(crate) fn is_record_name(name: &str) -> bool {
    name.len() == 72
        && name.ends_with(".smacrec")
        && name[..64].bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Any name in the temporary form. Such a file still in the recovery folder takes space, so admission counts it.
fn is_temp_name(name: &str) -> bool { name.starts_with(TEMP_PREFIX) && name.ends_with(TEMP_SUFFIX) }

/// Exactly a name `create_temp` makes. Only these are ever removed.
fn is_own_temp_name(name: &str) -> bool {
    is_temp_name(name)
        && name.len() == TEMP_PREFIX.len() + TEMP_RANDOM_CHARS + TEMP_SUFFIX.len()
        && name[TEMP_PREFIX.len()..name.len() - TEMP_SUFFIX.len()].bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub(crate) fn admit_persistent(root: &Path, destination: &Path, candidate_bytes: u64) -> Result<(), String> {
    let mut entries = 0usize;
    let mut records = 0usize;
    let mut bytes = 0u64;
    let mut replaced_bytes = None;
    for entry in fs::read_dir(root).map_err(|_| "Recovery directory is unavailable.")? {
        entries = entries.checked_add(1).ok_or("Recovery directory entry limit was reached.")?;
        if entries > MAX_DIRECTORY_ENTRIES { return Err("Recovery directory entry limit was reached.".into()); }
        let entry = entry.map_err(|_| "Recovery directory is unavailable.")?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if is_temp_name(&name) {
            // One that could not be removed does not block writes by itself; it uses up the same totals instead.
            let len = fs::symlink_metadata(entry.path()).or_else(|_| entry.metadata()).map_or(MAX_RECORD_BYTES, |metadata| metadata.len());
            records = records.checked_add(1).ok_or(STORAGE_LIMIT_MESSAGE)?;
            bytes = bytes.checked_add(len).ok_or(STORAGE_LIMIT_MESSAGE)?;
            continue;
        }
        if !is_record_name(&name) { continue; }
        let path = entry.path();
        // A record over the size limit is not this build's to read: classify it from its header and fail closed
        // with a notice, rather than the generic "unsafe" (SM7 J9). Every document's journaling stays blocked
        // until it is gone, because the store cannot account for it within its budget.
        if let Ok(metadata) = fs::symlink_metadata(&path) {
            if metadata.is_file() && metadata.file_attributes() & REPARSE_POINT == 0 && metadata.len() > MAX_RECORD_BYTES {
                return Err(STORAGE_BLOCKED_NOTICE.into());
            }
        }
        ensure_plain_file(&path)?;
        let file = OpenOptions::new().read(true).custom_flags(OPEN_REPARSE_POINT).open(&path).map_err(|_| "Recovery record could not be opened.")?;
        let metadata = file.metadata().map_err(|_| "Recovery record is unsafe.")?;
        if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 || metadata.len() > MAX_RECORD_BYTES { return Err("Recovery record is unsafe.".into()); }
        records = records.checked_add(1).ok_or(STORAGE_LIMIT_MESSAGE)?;
        bytes = bytes.checked_add(metadata.len()).ok_or(STORAGE_LIMIT_MESSAGE)?;
        if path == destination { replaced_bytes = Some(metadata.len()); }
    }
    // Records set aside in `quarantine\` still take space, so they count against the same totals (SM7 J9, N1;
    // Joshua 2026-12-06 item 169 f). When they are part of why the store is full, the refusal is the storage
    // notice, which points the user to that folder.
    let mut quarantined = 0usize;
    let quarantine = root.join(QUARANTINE_DIR);
    match fs::symlink_metadata(&quarantine) {
        Ok(metadata) if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 => return Err("Recovery quarantine is unsafe.".into()),
        Ok(_) => {
            for entry in fs::read_dir(&quarantine).map_err(|_| "Recovery quarantine is unavailable.")? {
                entries = entries.checked_add(1).ok_or("Recovery directory entry limit was reached.")?;
                if entries > MAX_DIRECTORY_ENTRIES { return Err("Recovery directory entry limit was reached.".into()); }
                let path = entry.map_err(|_| "Recovery quarantine is unavailable.")?.path();
                let len = plain_file_len(&path).ok_or("Recovery quarantine is unsafe.")?;
                records = records.checked_add(1).ok_or(STORAGE_LIMIT_MESSAGE)?;
                bytes = bytes.checked_add(len).ok_or(STORAGE_LIMIT_MESSAGE)?;
                quarantined += 1;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("Recovery quarantine is unavailable.".into()),
    }
    // With quarantine empty the refusal is the generic limit message; the app shows Show quarantine folder beside
    // it as well (Joshua 2026-12-07), so a store filled by records this build cannot read can still be reviewed.
    let full = || -> String { if quarantined > 0 { STORAGE_BLOCKED_NOTICE.into() } else { STORAGE_LIMIT_MESSAGE.into() } };
    if records > MAX_PERSISTENT_RECORDS || bytes > MAX_PERSISTENT_BYTES { return Err(full()); }
    let projected_records = records.checked_add(usize::from(replaced_bytes.is_none())).ok_or(STORAGE_LIMIT_MESSAGE)?;
    let projected_bytes = bytes.checked_sub(replaced_bytes.unwrap_or(0)).and_then(|value| value.checked_add(candidate_bytes)).ok_or(STORAGE_LIMIT_MESSAGE)?;
    if projected_records > MAX_PERSISTENT_RECORDS || projected_bytes > MAX_PERSISTENT_BYTES { return Err(full()); }
    Ok(())
}

/// The length of a plain file (not a directory, link or other reparse point), checked on the path and again on an
/// open handle that does not follow reparse points. No size limit: the caller counts it.
fn plain_file_len(path: &Path) -> Option<u64> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 { return None; }
    let file = OpenOptions::new().read(true).custom_flags(OPEN_REPARSE_POINT).open(path).ok()?;
    let metadata = file.metadata().ok()?;
    (metadata.is_file() && metadata.file_attributes() & REPARSE_POINT == 0).then(|| metadata.len())
}

pub(crate) fn ensure_plain_directory(root: &Path) -> Result<(), String> {
    if !root.is_absolute() {
        return Err("Recovery directory is unsafe.".into());
    }
    let mut current = Some(root);
    while let Some(path) = current {
        let metadata =
            fs::symlink_metadata(path).map_err(|_| "Recovery directory is unavailable.")?;
        if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
            return Err("Recovery directory is unsafe.".into());
        }
        current = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty());
    }
    Ok(())
}
fn ensure_plain_file(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|_| "Recovery record is unavailable.")?;
    if !metadata.is_file()
        || metadata.file_attributes() & REPARSE_POINT != 0
        || metadata.len() > MAX_RECORD_BYTES
    {
        return Err("Recovery record is unsafe.".into());
    }
    Ok(())
}
fn acquire_writer_lock(root: &Path) -> Result<File, String> {
    let path = root.join(WRITER_LOCK_NAME);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 => return Err("Recovery writer lock is unsafe.".into()),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("Recovery writer lock is unavailable.".into()),
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .share_mode(0)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(&path)
        .map_err(|_| "Recovery storage is busy in another process.")?;
    let metadata = file.metadata().map_err(|_| "Recovery writer lock is unsafe.")?;
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 {
        return Err("Recovery writer lock is unsafe.".into());
    }
    Ok(file)
}
fn read_bounded(path: &Path) -> Result<Vec<u8>, String> {
    ensure_plain_file(path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| "Recovery record could not be opened.")?;
    let metadata = file.metadata().map_err(|_| "Recovery record is unsafe.")?;
    if !metadata.is_file()
        || metadata.file_attributes() & REPARSE_POINT != 0
        || metadata.len() > MAX_RECORD_BYTES
    {
        return Err("Recovery record is unsafe.".into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Recovery record could not be read.")?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err("Recovery record is too large.".into());
    }
    Ok(bytes)
}
/// A temporary file this write created. Unless it was published, it is removed when the write ends, whatever the
/// reason; if that fails (another program holds it), a later write's sweep tries again. Declare it before the open
/// file, so the file is closed first.
struct OwnTemp { path: PathBuf, published: bool }
impl Drop for OwnTemp {
    fn drop(&mut self) { if !self.published { let _ = fs::remove_file(&self.path); } }
}

fn create_temp(root: &Path) -> Result<(OwnTemp, File), String> {
    let temporary = Builder::new()
        .prefix(TEMP_PREFIX)
        .suffix(TEMP_SUFFIX)
        .rand_bytes(TEMP_RANDOM_CHARS)
        .tempfile_in(root)
        .map_err(|_| "Recovery temporary record could not be created.")?;
    // `keep` clears the Windows "temporary" attribute, so the published record is an ordinary, durable file.
    let (file, path) = temporary
        .keep()
        .map_err(|_| "Recovery temporary record could not be retained.")?;
    Ok((OwnTemp { path, published: false }, file))
}

/// Removes temporaries that an ended write left behind (a crash, or a file that was in use at the time). The caller
/// holds both writer locks, and a write holds them from creating its temporary to publishing it, so none found here
/// is in use by a write in any process. They were never published, so no edit was ever acknowledged from one, and
/// nothing reads them. Best effort: what stays is counted by `admit_persistent`.
fn sweep_abandoned_temps(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else { return };
    let found: Vec<PathBuf> = entries.take(MAX_DIRECTORY_ENTRIES).filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_str().is_some_and(is_own_temp_name)).map(|entry| entry.path()).collect();
    for path in found { remove_abandoned_temp(&path); }
}

/// Removes one temporary through a single exclusive handle, so the file checked is the file removed. It is left in
/// place when anyone has it open, when it is a link, folder or other reparse point, or when it does not hold the
/// start of a record: its first 8 bytes are the record marker, a cut-short part of it, or all zero, as an interrupted
/// write may leave them. Nothing after those bytes is checked.
fn remove_abandoned_temp(path: &Path) -> bool {
    let Ok(mut file) = OpenOptions::new().access_mode(READ_AND_DELETE_ACCESS).share_mode(0).custom_flags(OPEN_REPARSE_POINT).open(path) else { return false };
    let Ok(metadata) = file.metadata() else { return false };
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 || metadata.len() > MAX_RECORD_BYTES { return false; }
    let mut start = Vec::with_capacity(MAGIC.len());
    if (&mut file).take(MAGIC.len() as u64).read_to_end(&mut start).is_err() { return false; }
    if !MAGIC.starts_with(&start) && start.iter().any(|byte| *byte != 0) { return false; }
    delete_open_file(&file)
}

/// Deletes the file behind a handle opened with `READ_AND_DELETE_ACCESS`; it goes when the handle closes.
fn delete_open_file(file: &File) -> bool {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true.into() };
    unsafe { SetFileInformationByHandle(HANDLE(file.as_raw_handle()), FileDispositionInfo, (&raw const disposition).cast(), std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32) }.is_ok()
}

/// This process's share of the recovery store. While any process holds one, no finished record is pruned.
#[derive(Debug)]
pub(crate) struct StoreSession { _lock: File }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LifetimeLockError { Busy, Unavailable }

/// Opens the lifetime lock: with `SHARE_READ` beside other sessions, with 0 only when nobody else has it. Neither
/// form lets another process delete or replace the file while it is held. Windows releases it when a process ends.
fn open_lifetime_lock(root: &Path, share_mode: u32) -> Result<File, LifetimeLockError> {
    ensure_plain_directory(root).map_err(|_| LifetimeLockError::Unavailable)?;
    let path = root.join(LIFETIME_LOCK_NAME);
    // `write` is only what `create` asks for; the handle itself is opened for reading, so sessions can share it.
    let file = OpenOptions::new().write(true).create(true).access_mode(READ_ACCESS).share_mode(share_mode).custom_flags(OPEN_REPARSE_POINT).open(&path)
        .map_err(|error| if error.raw_os_error() == Some(SHARING_VIOLATION) { LifetimeLockError::Busy } else { LifetimeLockError::Unavailable })?;
    let metadata = file.metadata().map_err(|_| LifetimeLockError::Unavailable)?;
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 { return Err(LifetimeLockError::Unavailable); }
    Ok(file)
}

/// Clears temporaries of an earlier run that was killed, so what they hold does not wait for the next write (SM7
/// A-19). It takes the writer locks only when there is one, and leaves them to the write that is running, if any.
fn sweep_at_start(root: &Path) {
    let found = |root: &Path| fs::read_dir(root).is_ok_and(|entries| entries.take(MAX_DIRECTORY_ENTRIES).filter_map(Result::ok).any(|entry| entry.file_name().to_str().is_some_and(is_own_temp_name)));
    if ensure_plain_directory(root).is_err() || !found(root) { return; }
    let Ok(_guard) = writer().lock() else { return };
    let Ok(_process_guard) = acquire_writer_lock(root) else { return };
    sweep_abandoned_temps(root);
}

/// Clears leftovers, prunes finished records if no other process has a session, and then joins. Only for the start of
/// a worker, before it has opened anything.
pub(crate) fn start_session(root: &Path, wait: Duration) -> Result<StoreSession, String> {
    sweep_at_start(root);
    prune_finished_records(root);
    join_session(root, wait)
}

/// Takes a share of the store, waiting up to `wait` for another process that is pruning. It prunes nothing itself.
fn join_session(root: &Path, wait: Duration) -> Result<StoreSession, String> {
    let deadline = Instant::now() + wait;
    loop {
        match open_lifetime_lock(root, SHARE_READ) {
            Ok(lock) => return Ok(StoreSession { _lock: lock }),
            Err(LifetimeLockError::Busy) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(LifetimeLockError::Busy) => return Err("Recovery storage is busy in another process.".into()),
            Err(LifetimeLockError::Unavailable) => return Err("Recovery directory is unavailable.".into()),
        }
    }
}

/// The sessions a worker holds, one for each recovery folder it was asked to use; the app has only one. Every step
/// that reads, remembers, claims or writes recovery data joins first, so without the lock crash recovery is off. A
/// session is never given up while the worker runs, because the worker keeps remembering generations. A claim or
/// writer lock is only ever taken after its folder was joined, so nothing waits here while holding one.
#[derive(Default)]
pub(crate) struct StoreSessions { held: HashMap<PathBuf, StoreSession> }
impl StoreSessions {
    /// Prunes once, and waits for another process that is pruning. If that fails, later steps try again.
    pub(crate) fn start(root: Option<&Path>) -> Self {
        let held = root.and_then(|root| start_session(root, START_WAIT).ok().map(|session| (root.to_owned(), session)));
        Self { held: held.into_iter().collect() }
    }
    /// Joins at once or fails with the reason, as opening a PDF needs it.
    pub(crate) fn join(&mut self, root: &Path) -> Result<(), String> { self.join_within(root, Duration::ZERO) }
    /// `join` with a short wait, for a step that is refused without it.
    pub(crate) fn join_soon(&mut self, root: &Path) -> Result<(), String> { self.join_within(root, RETRY_WAIT) }
    fn join_within(&mut self, root: &Path, wait: Duration) -> Result<(), String> {
        if !self.held.contains_key(root) { self.held.insert(root.to_owned(), join_session(root, wait)?); }
        Ok(())
    }
}

/// Removes the oldest finished records (tombstones) when the store is filling up, and returns how many. It needs the
/// lifetime lock alone as well as both writer locks: a running process remembers the generation of a tombstone it
/// wrote, and would refuse the next edit of that PDF if the tombstone were gone. Any doubt or error keeps the file.
fn prune_finished_records(root: &Path) -> usize {
    let Ok(_alone) = open_lifetime_lock(root, 0) else { return 0 };
    let Ok(_guard) = writer().lock() else { return 0 };
    let (now, started) = (SystemTime::now(), Instant::now());
    // Most starts end here, without taking the writer lock from a version that writes without a lifetime lock.
    if !survey_for_pruning(root, now).is_some_and(|(total, _)| total > PRUNE_ABOVE) { return 0; }
    let Ok(_process_guard) = acquire_writer_lock(root) else { return 0 };
    if ensure_plain_directory(root).is_err() { return 0; }
    let Some((total, candidates)) = survey_for_pruning(root, now) else { return 0 };
    if total <= PRUNE_ABOVE { return 0; }
    let wanted = (total - PRUNE_TO).min(MAX_PRUNED_PER_START);
    let mut removed = 0;
    for path in candidates {
        if removed == wanted || started.elapsed() >= PRUNE_TIME { break; }
        removed += usize::from(remove_finished_record(&path, now));
    }
    removed
}

/// Whether a file was last written at least `PRUNE_MIN_AGE` ago. A date in the future is not.
fn old_enough(metadata: &fs::Metadata, now: SystemTime) -> bool {
    metadata.modified().ok().and_then(|written| now.duration_since(written).ok()).is_some_and(|age| age >= PRUNE_MIN_AGE)
}

/// The number of files `admit_persistent` counts, and the records old enough to look at, oldest first. `None` when
/// the folder cannot be counted in full.
fn survey_for_pruning(root: &Path, now: SystemTime) -> Option<(usize, Vec<PathBuf>)> {
    let (mut entries, mut total, mut old) = (0usize, 0usize, Vec::new());
    for entry in fs::read_dir(root).ok()? {
        let entry = entry.ok()?;
        entries += 1;
        if entries > MAX_DIRECTORY_ENTRIES { return None; }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if is_temp_name(&name) { total += 1; }
        if !is_record_name(&name) { continue; }
        total += 1;
        let Ok(metadata) = entry.metadata() else { continue };
        if old_enough(&metadata, now) { old.push((metadata.modified().ok()?, entry.path())); }
    }
    let quarantine = root.join(QUARANTINE_DIR);
    match fs::symlink_metadata(&quarantine) {
        Ok(metadata) if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 => return None,
        Ok(_) => for entry in fs::read_dir(&quarantine).ok()? {
            entry.ok()?;
            entries += 1;
            if entries > MAX_DIRECTORY_ENTRIES { return None; }
            total += 1;
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }
    old.sort();
    Some((total, old.into_iter().map(|(_, path)| path).collect()))
}

/// Removes one finished record through a single exclusive handle, so the file checked is the file removed. It must be
/// a plain file within the size limit, old enough, and decode in full with this build as an inactive record without
/// pages whose source hash is its name. Everything else stays: active, newer, damaged or unrestorable records, and
/// any file that is in use or cannot be read.
fn remove_finished_record(path: &Path, now: SystemTime) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()).filter(|name| is_record_name(name)) else { return false };
    let Ok(mut file) = OpenOptions::new().access_mode(READ_AND_DELETE_ACCESS).share_mode(0).custom_flags(OPEN_REPARSE_POINT).open(path) else { return false };
    let Ok(metadata) = file.metadata() else { return false };
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 || metadata.len() > MAX_RECORD_BYTES || !old_enough(&metadata, now) { return false; }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    if (&mut file).take(MAX_RECORD_BYTES + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 != metadata.len() { return false; }
    let Some(source) = header_source(&bytes).filter(|source| record_name(*source) == name) else { return false };
    let Ok(record) = decode_recovery(&bytes, source, None, 0) else { return false };
    if record.active || !record.edit_state.pages.is_empty() || !restorable_here(&record) { return false; }
    delete_open_file(&file)
}

fn publish(source: &Path, destination: &Path, replace: bool) -> Result<(), String> {
    let source = wide(source);
    let destination = wide(destination);
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
    } else {
        MOVEFILE_WRITE_THROUGH
    };
    unsafe { MoveFileExW(PCWSTR(source.as_ptr()), PCWSTR(destination.as_ptr()), flags) }
        .map_err(|_| "Recovery record could not be published.".into())
}

pub(crate) struct RecoveryWriteError { pub message: String, pub published: bool }

pub(crate) fn write_recovery_detailed(root: &Path, record: &RecoveryRecord) -> Result<PathBuf, RecoveryWriteError> {
    let mut published = false;
    write_recovery_inner(root, record, &mut published).map_err(|message| RecoveryWriteError { message, published })
}

pub fn write_recovery(root: &Path, record: &RecoveryRecord) -> Result<PathBuf, String> {
    write_recovery_detailed(root, record).map_err(|error| error.message)
}

#[cfg(not(test))]
fn record_limit() -> u64 { MAX_RECORD_BYTES }
/// A test lowers it, so that a refusal for size needs no 32 MiB record. Only tests that run alone may.
#[cfg(test)]
pub(crate) static TEST_RECORD_LIMIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(MAX_RECORD_BYTES);
#[cfg(test)]
fn record_limit() -> u64 { TEST_RECORD_LIMIT.load(Ordering::Acquire) }

fn write_recovery_inner(root: &Path, record: &RecoveryRecord, published: &mut bool) -> Result<PathBuf, String> {
    let _guard = writer()
        .lock()
        .map_err(|_| "Recovery writer is unavailable.")?;
    ensure_plain_directory(root)?;
    let _process_guard = acquire_writer_lock(root)?;
    ensure_plain_directory(root)?;
    sweep_abandoned_temps(root);
    let encoded = encode_recovery(record)?;
    if encoded.len() as u64 > record_limit() {
        return Err("Recovery record is too large.".into());
    }
    let destination = root.join(record_name(record.source));
    let replacing = match fs::symlink_metadata(&destination) {
        Ok(_) => {
            ensure_plain_file(&destination)?;
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return Err("Recovery record is unavailable.".into()),
    };
    if replacing {
        let current = decode_recovery(&read_bounded(&destination)?, record.source, None, 0)?;
        // A record this build cannot restore is never replaced, by a tombstone or anything else, so Open
        // Original, Discard and every other write path keep it (SM7 P3-1). Setting it aside is the only way out.
        if !restorable_here(&current) { return Err(UNRESTORABLE_RECORD_NOTICE.into()); }
        if record.generation <= current.generation || (record.active && current.active && record.revision < current.revision) {
            return Err("Recovery record is stale.".into());
        }
    }
    admit_persistent(root, &destination, encoded.len() as u64)?;
    let (mut own, mut temp) = create_temp(root)?;
    #[cfg(test)]
    if write_fault(WriteFault::DiskFullWhileWriting) {
        temp.write_all(&encoded[..encoded.len() / 2]).unwrap();
        return Err("Recovery record could not be written.".into());
    }
    temp.write_all(&encoded)
        .map_err(|_| "Recovery record could not be written.")?;
    temp.flush()
        .map_err(|_| "Recovery record could not be flushed.")?;
    #[cfg(test)]
    if write_fault(WriteFault::SynchronizeFails) { return Err("Recovery record could not be synchronized.".into()); }
    temp.sync_all()
        .map_err(|_| "Recovery record could not be synchronized.")?;
    drop(temp);
    #[cfg(test)]
    if write_fault(WriteFault::WrittenBytesDiffer) { fs::write(&own.path, &encoded[..encoded.len() - 1]).unwrap(); }
    let verified = decode_recovery(
        &read_bounded(&own.path)?,
        record.source,
        None,
        record.revision,
    )?;
    if &verified != record {
        return Err("Recovery record verification failed.".into());
    }
    #[cfg(test)]
    if write_fault(WriteFault::ExitBeforePublish) { std::process::exit(process_tests::EXIT_BEFORE_PUBLISH); }
    publish(&own.path, &destination, replacing)?;
    own.published = true;
    *published = true;
    #[cfg(test)]
    if FAIL_AFTER_PUBLISH.swap(false, Ordering::AcqRel) { return Err("Injected recovery verification failure.".into()); }
    let verified = decode_recovery(&read_bounded(&destination)?, record.source, None, record.revision)?;
    if &verified != record { return Err("Recovery record verification failed.".into()); }
    Ok(destination)
}

pub fn read_recovery(
    root: &Path,
    source: SourceIdentity,
    prior_generation: Option<u64>,
    minimum_revision: u64,
) -> Result<Option<RecoveryRecord>, String> {
    ensure_plain_directory(root)?;
    let path = root.join(record_name(source));
    match fs::symlink_metadata(&path) {
        Ok(_) => ensure_plain_file(&path)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Recovery record is unavailable.".into()),
    }
    let bytes = read_bounded(&path)?;
    decode_recovery(&bytes, source, prior_generation, minimum_revision).map(Some)
}

/// Why a record on disk cannot be used (S0). `Newer`: its header names a version above this build's.
/// `Damaged`: anything else (truncated, corrupt, malformed, wrong source, not a plain file, or too large for a
/// version this build reads). `Unrestorable`: it decodes, but holds content this build cannot restore
/// (`restorable_here`); it is handled at open exactly like a newer record, so it is never offered and never
/// replaced by a tombstone (SM7 P3-1 on `38ad467`, closed on `b41e2fb`). `Unlisted`: restoring it could delete saved
/// notes, drawings, shapes or text boxes that a released build never listed (`recovery_absence`). Only the open path, which has the
/// source, can tell; it is handled the same way. `Protected`: Windows does not decrypt its marks for this user (SM7 A-18).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Unreadable { Newer, Damaged, Unrestorable, Unlisted, Protected }

/// The record for a source as the open path sees it.
#[derive(Debug)]
pub(crate) enum StoredRecovery { Missing, Readable(RecoveryRecord), Unreadable(Unreadable) }

// Wording from Joshua's ruling of 2026-12-06 (item 169 g), made true to the behaviour (see docs/changelog.md).
// `src/recoveryNotices.ts` repeats the storage notice so the app can offer Show quarantine folder; a unit test
// keeps the two equal. The PDF opens for viewing only, with no recovery offer, and every edit is refused until
// the user sets the data aside.
pub(crate) const NEWER_RECORD_NOTICE: &str = "This PDF has crash-recovery data from a newer version of PDF Workstation, so it's open for viewing only. To recover those edits, open the PDF in the newer version. To keep editing here instead, choose Set aside: the data is moved to the quarantine folder, not deleted.";
pub(crate) const DAMAGED_RECORD_NOTICE: &str = "This PDF's crash-recovery data can't be used by this version, so it's open for viewing only. Choose Set aside to move the data to the quarantine folder (it isn't deleted) and keep editing.";
/// Draft wording (SM5 2026-12-25), for Joshua to confirm.
pub(crate) const UNLISTED_RECORD_NOTICE: &str = "This PDF has page changes recovered from an older version of PDF Workstation, but restoring them could delete notes, drawings, shapes or text boxes saved in this PDF, so it's open for viewing only. Choose Set aside to move the recovered changes to the quarantine folder (they aren't deleted) and keep editing.";
/// The refusal when this build is asked to restore, or to replace, crash-recovery data it cannot restore. Open
/// treats such data like damaged data (`DAMAGED_RECORD_NOTICE`); this is for the explicit restore and the store.
pub(crate) const UNRESTORABLE_RECORD_NOTICE: &str = "This PDF's crash-recovery data can't be restored by this version, so nothing was restored or changed. The data was kept.";
pub(crate) const STORAGE_BLOCKED_NOTICE: &str = "Crash recovery is paused because the recovery folder holds data this version can't use, and data set aside in the quarantine folder still counts toward its storage limit. Until enough of that data is removed, edits that need crash recovery are refused. Choose Show quarantine folder to review the recovery folder and remove what you no longer need.";
/// The refusal when the store is full and nothing is set aside. The app offers Show quarantine folder with it too
/// (Joshua 2026-12-07), which then reveals the recovery folder itself; `src/recoveryNotices.ts` repeats it.
pub(crate) const STORAGE_LIMIT_MESSAGE: &str = "Recovery storage limit was reached.";

/// Whether this build can restore a record it decoded. App drawings are restored since SM3's S2 (P2-7b, SM7 B9),
/// app shapes and patches to other apps' shapes since S3 (P2-10 8b); patches to other apps' drawings (`ink`) only
/// once their wiring is merged and ruled (SM7 J6; 7c-2). App text boxes and patches to other apps' text boxes
/// (version 5) are restored since P2-8 was wired (SM7 W18). A record that fails it is refused whole and kept, never ignored, and may be set aside like an unreadable one (SM7 P3-1). Taking a kind back out of this needs SM7.
///
/// Every part of a record is named here, so a part added later does not compile until someone decides whether restore
/// handles it. Marks and, since version 7 is written, edited bookmarks and page labels are restored whole or not at all.
pub(crate) fn restorable_here(record: &RecoveryRecord) -> bool {
    let crate::recovery_journal::RecoveryEditState { pages, marks: _, outline: _, labels: _ } = &record.edit_state;
    pages.iter().all(|page| page.patches.iter().all(|patch| patch.subtype != crate::recovery_journal::RecoveryPatchSubtype::Ink))
}

pub(crate) fn unreadable_notice(kind: Unreadable) -> &'static str {
    match kind { Unreadable::Newer => NEWER_RECORD_NOTICE, Unreadable::Damaged => DAMAGED_RECORD_NOTICE, Unreadable::Unrestorable => DAMAGED_RECORD_NOTICE, Unreadable::Unlisted => UNLISTED_RECORD_NOTICE, Unreadable::Protected => PROTECTED_RECORD_NOTICE }
}

fn classify_prefix(prefix: &[u8]) -> Unreadable {
    match header_version(prefix) { Some(version) if version > NEWEST_VERSION => Unreadable::Newer, _ => Unreadable::Damaged }
}

/// Classifies a record from at most its 78-byte header (SM7 J10), so an oversized record is never loaded.
fn classify_file(path: &Path) -> Unreadable {
    let Some(_) = plain_file_len(path) else { return Unreadable::Damaged };
    let Ok(file) = OpenOptions::new().read(true).custom_flags(OPEN_REPARSE_POINT).open(path) else { return Unreadable::Damaged };
    let mut header = Vec::with_capacity(HEADER_BYTES);
    if file.take(HEADER_BYTES as u64).read_to_end(&mut header).is_err() { return Unreadable::Damaged; }
    classify_prefix(&header)
}

/// The record for `source`, with a decode failure reported as `Unreadable` instead of an error, so the caller can
/// still open the PDF (S0). Directory and I/O problems stay errors, as in `read_recovery`.
pub(crate) fn read_recovery_classified(root: &Path, source: SourceIdentity) -> Result<StoredRecovery, String> {
    ensure_plain_directory(root)?;
    let path = root.join(record_name(source));
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(StoredRecovery::Missing),
        Err(_) => return Err("Recovery record is unavailable.".into()),
    };
    if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 { return Ok(StoredRecovery::Unreadable(Unreadable::Damaged)); }
    if metadata.len() > MAX_RECORD_BYTES { return Ok(StoredRecovery::Unreadable(classify_file(&path))); }
    let bytes = read_bounded(&path)?;
    Ok(match decode_recovery(&bytes, source, None, 0) {
        Ok(record) if !restorable_here(&record) => StoredRecovery::Unreadable(Unreadable::Unrestorable),
        Ok(record) => StoredRecovery::Readable(record),
        Err(error) if error == PROTECTED_RECORD_NOTICE => StoredRecovery::Unreadable(Unreadable::Protected),
        Err(_) => StoredRecovery::Unreadable(classify_prefix(&bytes[..bytes.len().min(HEADER_BYTES)])),
    })
}

/// Sets an unreadable record, or a readable one this build cannot restore (`restorable_here`, SM7 P3-1), aside so
/// the PDF can be edited again. The user chooses it, after a confirmation (Joshua 2026-12-06, item 169 e), through
/// the `set_aside_recovery` command. Under the writer locks, it moves the record
/// with `MoveFileExW(WRITE_THROUGH)` and no replace into `quarantine\`, under the record's own name plus a counter
/// chosen by the app, never anything from the record's contents. It never deletes. A missing record, or a readable
/// one this build can restore, is refused; so is a record that is not a plain file. On any failure the record stays
/// where it was (SM7 J11). `refused` is the caller's check, made on the record as it is under the locks, for an
/// active record that restore refuses against its source (`recovery_absence::unexplained`).
pub(crate) fn set_aside_unreadable(root: &Path, source: SourceIdentity, refused: impl FnOnce(&RecoveryRecord) -> bool) -> Result<PathBuf, String> {
    let _guard = writer().lock().map_err(|_| "Recovery writer is unavailable.")?;
    ensure_plain_directory(root)?;
    let _process_guard = acquire_writer_lock(root)?;
    ensure_plain_directory(root)?;
    match read_recovery_classified(root, source)? {
        StoredRecovery::Unreadable(_) => {}
        StoredRecovery::Missing => return Err("There is no recovery data to set aside.".into()),
        StoredRecovery::Readable(record) if record.active && refused(&record) => {}
        StoredRecovery::Readable(_) => return Err("This recovery data can be read, so it is not set aside.".into()),
    }
    let name = record_name(source);
    let path = root.join(&name);
    plain_file_len(&path).ok_or("Recovery record is unsafe.")?;
    let quarantine = root.join(QUARANTINE_DIR);
    match fs::symlink_metadata(&quarantine) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => fs::create_dir(&quarantine).map_err(|_| "Recovery quarantine could not be created.")?,
        Err(_) => return Err("Recovery quarantine is unavailable.".into()),
    }
    ensure_plain_directory(&quarantine).map_err(|_| "Recovery quarantine is unsafe.")?;
    let held = fs::read_dir(&quarantine).map_err(|_| "Recovery quarantine is unavailable.")?.take(MAX_DIRECTORY_ENTRIES + 1).count();
    if held >= MAX_DIRECTORY_ENTRIES { return Err("Recovery quarantine is full.".into()); }
    for counter in 1..=MAX_DIRECTORY_ENTRIES {
        let target = quarantine.join(format!("{name}.{counter}"));
        match fs::symlink_metadata(&target) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                publish(&path, &target, false)?;
                return Ok(target);
            }
            Err(_) => return Err("Recovery quarantine is unavailable.".into()),
            Ok(_) => continue,
        }
    }
    Err("Recovery quarantine is full.".into())
}

#[cfg(test)]
#[path = "recovery_store_process_tests.rs"]
mod process_tests;
