//! Which window owns a saved job: the one that holds `<job folder>.lock`, beside the folder. It is opened
//! without sharing and Windows deletes it when the handle closes, also when the process is killed, so a job
//! whose owner is gone is free again. A job saved before there were locks has no file and is free.

use std::fs::{File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;

use windows::Win32::Foundation::GENERIC_WRITE;
use windows::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE};

/// Takes the job in `folder`; refused while anyone holds it. It is let go when the file is dropped.
pub(crate) fn take(folder: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create(true).truncate(false).access_mode(GENERIC_WRITE.0 | DELETE.0).share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0).open(folder.with_extension("lock"))
}

/// Whether the job is held, asked without taking it.
pub(crate) fn held(folder: &Path) -> bool {
    match File::open(folder.with_extension("lock")) { Ok(_) => false, Err(error) => error.kind() != std::io::ErrorKind::NotFound }
}

/// Removes lock files that a power cut left under `root`. Removing a held one fails.
pub(crate) fn remove_left(root: &Path, is_job: fn(&str) -> bool) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        if entry.file_name().to_str().and_then(|name| name.strip_suffix(".lock")).is_some_and(is_job) { let _ = std::fs::remove_file(entry.path()); }
    }
}
