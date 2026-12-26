//! Which running app may offer, replace or set aside the crash-recovery record of a PDF.
//!
//! The worker's own maps settle this between the tabs of one app. Two apps that share a recovery folder settle it
//! here: a claim is an exclusive lock on one byte of `.smacrec-owners.lock`, at an offset taken from the source's
//! SHA-256. Nothing is written to that file, and it cannot be deleted or renamed while a claim is held. Windows drops the
//! lock when the process ends for any reason, sometimes a moment later; the record can then be offered again.
use crate::recovery_journal::SourceIdentity;
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows::Win32::{
    Foundation::{ERROR_IO_PENDING, ERROR_LOCK_VIOLATION, HANDLE},
    Storage::FileSystem::{LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY},
    System::IO::{OVERLAPPED, OVERLAPPED_0, OVERLAPPED_0_0},
};

const OWNERS_LOCK_NAME: &str = ".smacrec-owners.lock";
const REPARSE_POINT: u32 = 0x400;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// Read and write, but not delete: a new lock file beside a held one would let two apps claim the same PDF.
const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
const CLAIM_RETRIES: u32 = 10;
const CLAIM_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(50);

pub(crate) const OWNED_BY_TAB: &str = "Another open tab already owns recovery for this PDF (identical copies count as the same PDF).";
pub(crate) const OWNED_ELSEWHERE: &str = "Another window or copy of the app already owns recovery for this PDF.";
pub(crate) const EDIT_OWNED_BY_TAB: &str = "Another open tab owns recovery for this PDF (identical copies count as the same PDF). Close or resolve it before editing this tab.";
pub(crate) const EDIT_OWNED_ELSEWHERE: &str = "Another window or copy of the app owns recovery for this PDF. Close or resolve it there before editing this tab.";
/// Shown when a PDF opens without an offer although it has, or may have, crash-recovery data.
pub(crate) const HELD_ELSEWHERE_NOTICE: &str = "This PDF has crash-recovery data that another window or copy of the app is using, so it is not offered here. It was not changed. If no other window has this PDF open, close it here and open it again in a moment.";
/// Draft wording, for Joshua to confirm. For a PDF that did not load for editing (`EditSession::view_only_reason`).
pub(crate) const VIEW_ONLY_NOTICE: &str = "Unsaved edits from an earlier session are stored for this PDF, but this version cannot apply them safely. They have been kept.";
/// Draft wording (SM5 2026-12-25), for Joshua to confirm.
pub(crate) const LOW_MEMORY_NOTICE: &str = "There is not enough memory right now to check the unsaved edits stored for this PDF, so they are not offered. They have been kept. Close other files or programs, then close this PDF and open it again.";
pub(crate) const UNCHECKED_NOTICE: &str = "Crash-recovery data for this PDF could not be checked, so no recovered edits are offered. Nothing was changed. Close this PDF and open it again to retry. Edits that need crash recovery are refused until it can be checked.";

/// The byte that stands for `source`. Two sources that shared one would only refuse each other's edits.
fn range(source: &SourceIdentity) -> OVERLAPPED {
    let [a, b, c, d, e, f, g, h, ..] = source.sha256;
    let offset = u64::from_le_bytes([a, b, c, d, e, f, g, h]) >> 2;
    OVERLAPPED { Anonymous: OVERLAPPED_0 { Anonymous: OVERLAPPED_0_0 { Offset: offset as u32, OffsetHigh: (offset >> 32) as u32 } }, ..Default::default() }
}

struct Claim { file: File, source: SourceIdentity }
impl Drop for Claim {
    fn drop(&mut self) {
        // Closing the handle releases the lock too; this makes it immediate.
        let _ = unsafe { UnlockFileEx(HANDLE(self.file.as_raw_handle()), None, 1, 0, &mut range(&self.source)) };
    }
}

/// The claims this app holds.
#[derive(Default)]
pub(crate) struct RecoveryClaims { held: HashMap<SourceIdentity, Claim> }

impl RecoveryClaims {
    /// Claims `source`, or confirms a claim already held. `false` means another running app holds it.
    pub(crate) fn claim(&mut self, root: &Path, source: SourceIdentity) -> Result<bool, String> {
        if self.held.contains_key(&source) { return Ok(true); }
        crate::recovery_store::ensure_plain_directory(root)?;
        let path = root.join(OWNERS_LOCK_NAME);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 => return Err("Recovery owner lock is unsafe.".into()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("Recovery owner lock is unavailable.".into()),
        }
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(SHARE_READ_WRITE).custom_flags(OPEN_REPARSE_POINT).open(&path).map_err(|_| "Recovery owner lock is unavailable.")?;
        let metadata = file.metadata().map_err(|_| "Recovery owner lock is unsafe.")?;
        if !metadata.is_file() || metadata.file_attributes() & REPARSE_POINT != 0 { return Err("Recovery owner lock is unsafe.".into()); }
        match unsafe { LockFileEx(HANDLE(file.as_raw_handle()), LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, None, 1, 0, &mut range(&source)) } {
            Ok(()) => { self.held.insert(source, Claim { file, source }); Ok(true) }
            Err(error) if error.code() == ERROR_LOCK_VIOLATION.to_hresult() || error.code() == ERROR_IO_PENDING.to_hresult() => Ok(false),
            Err(_) => Err("Recovery owner lock is unavailable.".into()),
        }
    }

    /// `claim`, waiting briefly for an app that is still ending to let go.
    pub(crate) fn claim_soon(&mut self, root: &Path, source: SourceIdentity) -> Result<bool, String> {
        self.claim_retrying(root, source, || std::thread::sleep(CLAIM_RETRY_DELAY))
    }
    fn claim_retrying(&mut self, root: &Path, source: SourceIdentity, mut pause: impl FnMut()) -> Result<bool, String> {
        for _ in 0..CLAIM_RETRIES {
            if self.claim(root, source)? { return Ok(true); }
            pause();
        }
        self.claim(root, source)
    }

    /// Releases every claim that `in_use` does not name.
    pub(crate) fn release_unused(&mut self, in_use: impl Fn(&SourceIdentity) -> bool) { self.held.retain(|source, _| in_use(source)); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, process::{Command, Stdio}, time::{Duration, Instant}};

    const ROOT_ENV: &str = "PDF_WORKSTATION_RECOVERY_OWNER_ROOT";
    fn source(seed: u8) -> SourceIdentity { SourceIdentity { bytes: 1, sha256: [seed; 32] } }

    #[test]
    fn one_holder_per_source_until_it_lets_go() {
        let folder = tempfile::tempdir().unwrap();
        let (mut first, mut second) = (RecoveryClaims::default(), RecoveryClaims::default());
        assert!(first.claim(folder.path(), source(1)).unwrap());
        assert!(first.claim(folder.path(), source(1)).unwrap(), "a held claim is confirmed");
        assert!(!second.claim(folder.path(), source(1)).unwrap());
        assert!(second.claim(folder.path(), source(0xff)).unwrap(), "another PDF is independent, at the highest offset too");
        first.release_unused(|held| *held == source(1));
        assert!(!second.claim(folder.path(), source(1)).unwrap());
        first.release_unused(|_| false);
        assert!(second.claim(folder.path(), source(1)).unwrap());
        assert!(!first.claim(folder.path(), source(1)).unwrap());
        assert_eq!(fs::metadata(folder.path().join(OWNERS_LOCK_NAME)).unwrap().len(), 0, "nothing is written");
    }

    #[test]
    fn the_lock_file_cannot_be_removed_or_renamed_while_a_claim_is_held() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(OWNERS_LOCK_NAME);
        let mut claims = RecoveryClaims::default();
        assert!(claims.claim(folder.path(), source(1)).unwrap());
        assert!(fs::remove_file(&path).is_err() && fs::rename(&path, folder.path().join("moved")).is_err());
        assert!(!RecoveryClaims::default().claim(folder.path(), source(1)).unwrap());
        assert!(RecoveryClaims::default().claim(folder.path(), source(2)).unwrap(), "other claims still share the file");
        claims.release_unused(|_| false);
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_claim_released_during_the_wait_is_taken_and_the_wait_is_bounded() {
        let folder = tempfile::tempdir().unwrap();
        let (mut ending, mut waiting) = (RecoveryClaims::default(), RecoveryClaims::default());
        assert!(ending.claim(folder.path(), source(1)).unwrap());
        let mut pauses = 0;
        assert!(!waiting.claim_retrying(folder.path(), source(1), || pauses += 1).unwrap());
        assert_eq!(pauses, CLAIM_RETRIES);
        pauses = 0;
        assert!(waiting.claim_retrying(folder.path(), source(1), || { pauses += 1; if pauses == 3 { ending.release_unused(|_| false); } }).unwrap());
        assert_eq!(pauses, 3);
    }

    #[test]
    fn a_folder_in_place_of_the_lock_file_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join(OWNERS_LOCK_NAME)).unwrap();
        assert!(RecoveryClaims::default().claim(folder.path(), source(1)).unwrap_err().contains("unsafe"));
    }

    #[test]
    #[ignore = "spawned by a_claim_ends_with_the_process_that_held_it"]
    fn owner_child_holds_a_claim() {
        let root = PathBuf::from(std::env::var_os(ROOT_ENV).expect("the parent test supplies the folder"));
        let mut claims = RecoveryClaims::default();
        assert!(claims.claim(&root, source(7)).unwrap());
        fs::write(root.join("ready"), b"").unwrap();
        std::thread::sleep(Duration::from_secs(120));
    }

    #[test]
    fn a_claim_ends_with_the_process_that_held_it() {
        let folder = tempfile::tempdir().unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "recovery_owner::tests::owner_child_holds_a_claim", "--ignored", "--test-threads=1"])
            .env(ROOT_ENV, folder.path()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let mut child = crate::child_job::test_spawn(&mut command).unwrap();
        let deadline = Instant::now() + Duration::from_secs(90);
        while !folder.path().join("ready").exists() && child.try_wait().unwrap().is_none() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
        let ready = folder.path().join("ready").exists();
        let mut claims = RecoveryClaims::default();
        let while_running = claims.claim(folder.path(), source(7));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(ready, "the child process did not claim in time");
        assert!(!while_running.unwrap(), "another running process holds the claim");
        assert!(claims.claim_soon(folder.path(), source(7)).unwrap(), "a killed process holds nothing");
    }
}
