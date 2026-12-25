use super::*;
use crate::recovery_journal::{RecoveryEditState, RecoveryPage};
use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const ROOT_ENV: &str = "PDF_WORKSTATION_STORE_PROCESS_ROOT";
const NONCE_ENV: &str = "PDF_WORKSTATION_STORE_PROCESS_NONCE";
const MODE_ENV: &str = "PDF_WORKSTATION_STORE_PROCESS_MODE";
const SEED_ENV: &str = "PDF_WORKSTATION_STORE_PROCESS_SEED";
const GENERATION_ENV: &str = "PDF_WORKSTATION_STORE_PROCESS_GENERATION";
const READY_ENV: &str = "PDF_WORKSTATION_STORE_PROCESS_READY";
const RELEASE_ENV: &str = "PDF_WORKSTATION_STORE_PROCESS_RELEASE";
const RESULT_ENV: &str = "PDF_WORKSTATION_STORE_PROCESS_RESULT";
const MAX_RECEIPT_BYTES: u64 = 1024;
/// How long a test waits for a child to be ready or to end. A child that holds the lock waits longer than that for
/// its release, so it cannot give up while the test still waits for a contender.
const CHILD_LIMIT: Duration = Duration::from_secs(180);
const RELEASE_LIMIT: Duration = Duration::from_secs(240);
pub(super) const EXIT_BEFORE_PUBLISH: i32 = 86;

fn plain_directory(path: &Path) -> PathBuf {
    let metadata = std::fs::symlink_metadata(path).expect("store-process directory metadata");
    assert!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "store-process directory must be plain"
    );
    assert_eq!(
        metadata.file_attributes() & REPARSE_POINT,
        0,
        "store-process directory must not be a reparse point"
    );
    std::fs::canonicalize(path).expect("canonical store-process directory")
}

fn plain_contained_file(path: &Path, root: &Path) -> PathBuf {
    let metadata = std::fs::symlink_metadata(path).expect("store-process file metadata");
    assert!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "store-process file must be plain"
    );
    assert_eq!(
        metadata.file_attributes() & REPARSE_POINT,
        0,
        "store-process file must not be a reparse point"
    );
    assert!(
        metadata.len() <= MAX_RECEIPT_BYTES,
        "store-process receipt exceeded its bound"
    );
    let canonical = std::fs::canonicalize(path).expect("canonical store-process file");
    assert!(
        canonical.starts_with(root),
        "store-process file escaped its owned root"
    );
    canonical
}

fn create_receipt(path: &Path, value: &[u8]) {
    assert!(value.len() as u64 <= MAX_RECEIPT_BYTES);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .expect("create store-process receipt");
    file.write_all(value).expect("write store-process receipt");
    file.sync_all().expect("synchronize store-process receipt");
}

fn bounded_receipt(path: &Path, root: &Path) -> Vec<u8> {
    let path = plain_contained_file(path, root);
    std::fs::read(path).expect("read store-process receipt")
}

fn fixture_root() -> PathBuf {
    let root = PathBuf::from(std::env::var_os(ROOT_ENV).expect("store-process root"));
    assert!(root.is_absolute());
    let root = plain_directory(&root);
    let nonce = std::env::var(NONCE_ENV).expect("store-process nonce");
    assert_eq!(
        bounded_receipt(&root.join(".owned"), &root),
        nonce.as_bytes()
    );
    root
}

fn record(seed: u8, generation: u64) -> RecoveryRecord {
    RecoveryRecord {
        active: true,
        generation,
        revision: generation,
        current_page: 0,
        source_pages: 1,
        source: SourceIdentity {
            bytes: 4096 + u64::from(seed),
            sha256: [seed; 32],
        },
        edit_state: RecoveryEditState {
            pages: vec![RecoveryPage {
                source: 0,
                turns: 0,
                crop: None,
                annotations: vec![],
                ..Default::default()
            }],
            ..Default::default()
        },
    }
}

fn wait_for(path: &Path, root: &Path, label: &str, limit: Duration) {
    let deadline = Instant::now() + limit;
    loop {
        if path.exists() {
            plain_contained_file(path, root);
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
#[ignore = "spawned by cross_process_lock_serializes_admission_and_generations"]
fn store_process_child() {
    let root = fixture_root();
    let mode = std::env::var(MODE_ENV).expect("store-process mode");
    let seed = std::env::var(SEED_ENV)
        .expect("store-process seed")
        .parse::<u8>()
        .expect("numeric seed");
    let generation = std::env::var(GENERATION_ENV)
        .expect("store-process generation")
        .parse::<u64>()
        .expect("numeric generation");
    let result = PathBuf::from(std::env::var_os(RESULT_ENV).expect("store-process result"));
    assert_eq!(result.parent(), Some(root.as_path()));
    if mode == "hold" {
        let ready = PathBuf::from(std::env::var_os(READY_ENV).expect("store-process ready"));
        let release = PathBuf::from(std::env::var_os(RELEASE_ENV).expect("store-process release"));
        assert_eq!(ready.parent(), Some(root.as_path()));
        assert_eq!(release.parent(), Some(root.as_path()));
        let guard = acquire_writer_lock(&root).expect("acquire held writer lock");
        create_receipt(&ready, b"ready");
        wait_for(&release, &root, "owned release marker", RELEASE_LIMIT);
        drop(guard);
    } else if mode == "live" {
        // A write in progress: the lock is held and the temporary is written, closed and not yet published.
        let ready = PathBuf::from(std::env::var_os(READY_ENV).expect("store-process ready"));
        let release = PathBuf::from(std::env::var_os(RELEASE_ENV).expect("store-process release"));
        let guard = acquire_writer_lock(&root).expect("acquire live writer lock");
        let (own, mut file) = create_temp(&root).expect("create live temporary");
        file.write_all(MAGIC).expect("write live temporary");
        drop(file);
        create_receipt(&ready, b"ready");
        wait_for(&release, &root, "owned release marker", RELEASE_LIMIT);
        assert_eq!(std::fs::read(&own.path).expect("live temporary is still there"), MAGIC);
        drop(own);
        drop(guard);
    } else if mode == "session" {
        let ready = PathBuf::from(std::env::var_os(READY_ENV).expect("store-process ready"));
        let release = PathBuf::from(std::env::var_os(RELEASE_ENV).expect("store-process release"));
        let session = start_session(&root, CHILD_LIMIT).expect("start store session");
        create_receipt(&ready, b"ready");
        wait_for(&release, &root, "owned release marker", RELEASE_LIMIT);
        drop(session);
        return;
    } else if mode == "crash" {
        WRITE_FAULT.with(|next| next.set(Some(WriteFault::ExitBeforePublish)));
    } else {
        assert_eq!(mode, "write");
    }
    let outcome = match write_recovery(&root, &record(seed, generation)) {
        Ok(_) => "ok".to_owned(),
        Err(error) => format!("err:{error}"),
    };
    create_receipt(&result, outcome.as_bytes());
}

fn child(
    root: &Path,
    nonce: &str,
    mode: &str,
    seed: u8,
    generation: u64,
    result: &Path,
    ready: Option<&Path>,
    release: Option<&Path>,
) -> Child {
    let mut command = Command::new(std::env::current_exe().expect("current test executable"));
    command
        .args([
            "--exact",
            "recovery_store::process_tests::store_process_child",
            "--ignored",
            "--test-threads=1",
        ])
        .env_clear()
        .env(ROOT_ENV, root)
        .env(NONCE_ENV, nonce)
        .env(MODE_ENV, mode)
        .env(SEED_ENV, seed.to_string())
        .env(GENERATION_ENV, generation.to_string())
        .env(RESULT_ENV, result)
        .env("RUST_BACKTRACE", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(path) = ready {
        command.env(READY_ENV, path);
    }
    if let Some(path) = release {
        command.env(RELEASE_ENV, path);
    }
    for name in ["SystemRoot", "WINDIR", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    crate::child_job::test_spawn(&mut command).expect("spawn owned store-process child")
}

fn wait_child(child: Child, label: &str) {
    assert!(wait_exit(child, label).success(), "store-process child {label} failed");
}

fn wait_exit(mut child: Child, label: &str) -> std::process::ExitStatus {
    let deadline = Instant::now() + CHILD_LIMIT;
    loop {
        if let Some(status) = child.try_wait().expect("poll store-process child") {
            return status;
        }
        if Instant::now() >= deadline {
            child.kill().expect("terminate timed-out owned child");
            let _ = child.wait();
            panic!("store-process child {label} exceeded its deadline");
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn random_nonce() -> String {
    use windows::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };
    let mut random = [0u8; 16];
    let status = unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    assert!(status.0 >= 0, "system random UUID generation failed");
    random[6] = (random[6] & 0x0f) | 0x40;
    random[8] = (random[8] & 0x3f) | 0x80;
    random.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn owned_root(parent: &Path, nonce: &str, label: &str) -> PathBuf {
    let root = parent.join(format!("pdf-workstation-store-process-{label}-{nonce}"));
    std::fs::create_dir(&root).expect("create store-process root");
    let root = plain_directory(&root);
    assert!(root.starts_with(parent));
    create_receipt(&root.join(".owned"), nonce.as_bytes());
    root
}

fn seed_cap(root: &Path) {
    for index in 0..(MAX_PERSISTENT_RECORDS - 1) {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(format!("{index:064x}.smacrec")))
            .expect("create bounded cap seed");
    }
}

fn record_count(root: &Path) -> usize {
    std::fs::read_dir(root)
        .expect("read store-process root")
        .filter(|entry| {
            entry
                .as_ref()
                .ok()
                .and_then(|entry| entry.file_name().to_str().map(is_record_name))
                .unwrap_or(false)
        })
        .count()
}

fn temporaries(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root).expect("read store-process root").map(|entry| entry.expect("store-process entry").path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(is_temp_name)).collect()
}

/// A failure at any step before publication removes the write's own temporary, keeps the old record, and leaves the
/// next write free.
#[test]
fn failures_before_publication_leave_no_temporary() {
    for (fault, message) in [
        (WriteFault::DiskFullWhileWriting, "Recovery record could not be written."),
        (WriteFault::SynchronizeFails, "Recovery record could not be synchronized."),
        (WriteFault::WrittenBytesDiffer, "Recovery record length is invalid."),
    ] {
        let folder = tempfile::tempdir().expect("store root");
        let root = folder.path();
        for generation in [1, 2] {
            for _ in 0..5 {
                WRITE_FAULT.with(|next| next.set(Some(fault)));
                let error = write_recovery_detailed(root, &record(0xc1, generation)).err().expect("injected failure");
                assert_eq!((error.message.as_str(), error.published), (message, false), "{fault:?}");
                assert!(temporaries(root).is_empty(), "{fault:?}");
                let before = read_recovery(root, record(0xc1, 1).source, None, 0).expect("read the old record");
                assert_eq!(before, (generation == 2).then(|| record(0xc1, 1)), "{fault:?}");
            }
            write_recovery(root, &record(0xc1, generation)).expect("write after failures");
        }
    }
}

#[test]
fn a_process_that_ends_before_publishing_leaves_one_temporary_that_the_next_write_removes() {
    let folder = tempfile::tempdir().expect("store parent");
    let nonce = random_nonce();
    let root = owned_root(&plain_directory(folder.path()), &nonce, "crash");
    write_recovery(&root, &record(0xd1, 1)).expect("seed record");
    let result = root.join("crash.result");
    for _ in 0..2 {
        let crashed = child(&root, &nonce, "crash", 0xd1, 2, &result, None, None);
        assert_eq!(wait_exit(crashed, "that ends early").code(), Some(EXIT_BEFORE_PUBLISH));
        assert_eq!(temporaries(&root).len(), 1, "the second child removed the first one's");
    }
    assert!(!result.exists());
    assert_eq!(read_recovery(&root, record(0xd1, 1).source, None, 0).expect("read old record"), Some(record(0xd1, 1)));
    write_recovery(&root, &record(0xd2, 1)).expect("write for another PDF");
    assert!(temporaries(&root).is_empty());
    assert_eq!(read_recovery(&root, record(0xd1, 1).source, None, 0).expect("read old record"), Some(record(0xd1, 1)));
}

/// SM7 A-19: the next start removes it too, so it does not wait for the next edit. A write in progress is left alone.
#[test]
fn the_next_start_removes_what_a_killed_process_left() {
    let folder = tempfile::tempdir().expect("store parent");
    let nonce = random_nonce();
    let root = owned_root(&plain_directory(folder.path()), &nonce, "crash-start");
    let crashed = child(&root, &nonce, "crash", 0xd4, 1, &root.join("crash.result"), None, None);
    assert_eq!(wait_exit(crashed, "that ends early").code(), Some(EXIT_BEFORE_PUBLISH));
    let foreign = root.join(".smacrec-notes.tmp");
    std::fs::write(&foreign, b"not a recovery file").expect("a file of someone else");
    assert_eq!(temporaries(&root).len(), 2);
    {
        let _writing = acquire_writer_lock(&root).expect("another process is writing");
        drop(start_session(&root, CHILD_LIMIT).expect("start beside a write"));
        assert_eq!(temporaries(&root).len(), 2);
    }
    drop(start_session(&root, CHILD_LIMIT).expect("start store session"));
    assert_eq!(temporaries(&root), [foreign.clone()]);
    assert!(foreign.exists());
}

#[test]
fn another_process_never_removes_a_write_in_progress() {
    let folder = tempfile::tempdir().expect("store parent");
    let nonce = random_nonce();
    let root = owned_root(&plain_directory(folder.path()), &nonce, "live");
    let (ready, release, result) = (root.join("live.ready"), root.join("live.release"), root.join("live.result"));
    let mut writing = child(&root, &nonce, "live", 0xd3, 1, &result, Some(&ready), Some(&release));
    wait_for(&ready, &root, "live writer readiness", CHILD_LIMIT);
    let live = temporaries(&root);
    assert_eq!(live.len(), 1);
    // The contender is a process too: a write here would first queue on the lock this process's other tests share.
    let busy = root.join("busy.result");
    wait_child(child(&root, &nonce, "write", 0xd4, 1, &busy, None, None), "contending writer");
    assert!(writing.try_wait().expect("poll live writer").is_none(), "the live writer ended early, so this shows nothing");
    assert_eq!(bounded_receipt(&busy, &root), b"err:Recovery storage is busy in another process.");
    assert_eq!(temporaries(&root), live);
    create_receipt(&release, b"release");
    wait_child(writing, "live writer");
    assert_eq!(bounded_receipt(&result, &root), b"ok");
    write_recovery(&root, &record(0xd4, 1)).expect("write after the other process");
    assert!(temporaries(&root).is_empty());
}

#[test]
#[ignore = "uses fresh processes and retained owned fixtures"]
fn cross_process_lock_serializes_admission_and_generations() {
    let parent = plain_directory(&std::env::temp_dir());
    let nonce = random_nonce();

    let capped = owned_root(&parent, &nonce, "cap");
    seed_cap(&capped);
    let ready = capped.join("a.ready");
    let release = capped.join("a.release");
    let a_result = capped.join("a.result");
    let busy_result = capped.join("b-busy.result");
    let retry_result = capped.join("b-retry.result");
    let a = child(
        &capped,
        &nonce,
        "hold",
        0xe1,
        1,
        &a_result,
        Some(&ready),
        Some(&release),
    );
    wait_for(&ready, &capped, "writer A readiness", CHILD_LIMIT);
    let busy = child(&capped, &nonce, "write", 0xe2, 1, &busy_result, None, None);
    wait_child(busy, "contending writer B");
    assert_eq!(
        bounded_receipt(&busy_result, &capped),
        b"err:Recovery storage is busy in another process."
    );
    create_receipt(&release, b"release");
    wait_child(a, "writer A");
    assert_eq!(bounded_receipt(&a_result, &capped), b"ok");
    let retry = child(&capped, &nonce, "write", 0xe2, 1, &retry_result, None, None);
    wait_child(retry, "writer B retry");
    assert_eq!(
        bounded_receipt(&retry_result, &capped),
        b"err:Recovery storage limit was reached."
    );
    assert_eq!(record_count(&capped), MAX_PERSISTENT_RECORDS);
    assert_eq!(
        read_recovery(&capped, record(0xe1, 1).source, None, 0).expect("read writer A"),
        Some(record(0xe1, 1))
    );
    assert!(read_recovery(&capped, record(0xe2, 1).source, None, 0)
        .expect("read rejected writer B")
        .is_none());

    let generations = owned_root(&parent, &nonce, "generation");
    let ready = generations.join("new.ready");
    let release = generations.join("new.release");
    let new_result = generations.join("new.result");
    let busy_result = generations.join("old-busy.result");
    let stale_result = generations.join("old-stale.result");
    let newer = child(
        &generations,
        &nonce,
        "hold",
        0xf1,
        2,
        &new_result,
        Some(&ready),
        Some(&release),
    );
    wait_for(&ready, &generations, "new generation readiness", CHILD_LIMIT);
    let busy = child(
        &generations,
        &nonce,
        "write",
        0xf1,
        1,
        &busy_result,
        None,
        None,
    );
    wait_child(busy, "contending old generation");
    assert_eq!(
        bounded_receipt(&busy_result, &generations),
        b"err:Recovery storage is busy in another process."
    );
    create_receipt(&release, b"release");
    wait_child(newer, "new generation");
    assert_eq!(bounded_receipt(&new_result, &generations), b"ok");
    let stale = child(
        &generations,
        &nonce,
        "write",
        0xf1,
        1,
        &stale_result,
        None,
        None,
    );
    wait_child(stale, "stale generation retry");
    assert_eq!(
        bounded_receipt(&stale_result, &generations),
        b"err:Recovery record is stale."
    );
    assert_eq!(record_count(&generations), 1);
    assert_eq!(
        read_recovery(&generations, record(0xf1, 2).source, None, 0)
            .expect("read final generation"),
        Some(record(0xf1, 2))
    );
}

/// Finished records, written straight to disk and dated 30 days back: enough of them to be pruned.
fn seed_finished(root: &Path, count: usize) {
    for index in 0..count {
        let mut sha256 = [0x11; 32];
        sha256[..8].copy_from_slice(&(index as u64).to_be_bytes());
        let finished = RecoveryRecord { active: false, source: SourceIdentity { bytes: 4096, sha256 }, edit_state: RecoveryEditState::default(), ..record(1, 2) };
        let mut file = File::create_new(root.join(record_name(finished.source))).expect("create finished record");
        file.write_all(&encode_recovery(&finished).expect("encode finished record")).expect("write finished record");
        file.set_modified(SystemTime::now() - Duration::from_secs(30 * 24 * 60 * 60)).expect("date finished record");
    }
}

/// The test SM7 requires: while another process has the store open, nothing is pruned.
#[test]
fn nothing_is_pruned_while_another_process_has_a_session() {
    let nonce = random_nonce();
    let folder = tempfile::tempdir().expect("store fixture root");
    let root = owned_root(&plain_directory(folder.path()), &nonce, "session");
    let (ready, release, result) = (root.join("session.ready"), root.join("session.release"), root.join("session.result"));
    let mut other = child(&root, &nonce, "session", 0xd5, 1, &result, Some(&ready), Some(&release));
    wait_for(&ready, &root, "other session readiness", CHILD_LIMIT);
    seed_finished(&root, 400);
    let beside = start_session(&root, Duration::ZERO).expect("sessions share the store");
    assert_eq!(record_count(&root), 400);
    drop(beside);
    assert!(other.try_wait().expect("poll other session").is_none(), "the other session ended early");
    assert_eq!(record_count(&root), 400);
    create_receipt(&release, b"release");
    wait_child(other, "other session");
    let alone = start_session(&root, Duration::ZERO).expect("start alone");
    assert_eq!(record_count(&root), PRUNE_TO);
    drop(alone);
}

#[test]
fn a_session_waits_for_a_pruner_and_fails_without_the_lock() {
    let folder = tempfile::tempdir().expect("store fixture root");
    let root = plain_directory(folder.path());
    seed_finished(&root, 400);
    let pruning = open_lifetime_lock(&root, 0).expect("hold the lock alone");
    assert_eq!(start_session(&root, Duration::from_millis(100)).unwrap_err(), "Recovery storage is busy in another process.");
    assert_eq!(record_count(&root), 400);
    let holder = thread::spawn(move || { thread::sleep(Duration::from_millis(300)); drop(pruning); });
    let session = start_session(&root, CHILD_LIMIT).expect("the wait ends with the pruner");
    holder.join().expect("release the lock");
    assert!(std::fs::remove_file(root.join(LIFETIME_LOCK_NAME)).is_err(), "a held lock file cannot be deleted");
    drop(session);
    std::fs::remove_file(root.join(LIFETIME_LOCK_NAME)).expect("remove the free lock file");
    std::fs::create_dir(root.join(LIFETIME_LOCK_NAME)).expect("put a folder in its place");
    for entry in std::fs::read_dir(&root).expect("list store").map(|entry| entry.expect("entry").path()).filter(|path| path.is_file()) { let _ = std::fs::remove_file(entry); }
    seed_finished(&root, 400);
    assert_eq!(start_session(&root, CHILD_LIMIT).unwrap_err(), "Recovery directory is unavailable.");
    assert_eq!(record_count(&root), 400);
}

/// An installed version that does not know the lifetime lock still holds the writer lock while it writes.
#[test]
fn nothing_is_pruned_during_a_write_in_another_process() {
    let folder = tempfile::tempdir().expect("store fixture root");
    let root = plain_directory(folder.path());
    seed_finished(&root, 400);
    let writing = acquire_writer_lock(&root).expect("hold the writer lock");
    drop(start_session(&root, Duration::ZERO).expect("start beside a writer"));
    assert_eq!(record_count(&root), 400);
    drop(writing);
    drop(start_session(&root, Duration::ZERO).expect("start alone"));
    assert_eq!(record_count(&root), PRUNE_TO);
}

/// A worker that did not get the lock at its start tries again later, for a bounded time and without pruning.
#[test]
fn a_later_join_is_bounded_and_prunes_nothing() {
    let folder = tempfile::tempdir().expect("store fixture root");
    let root = plain_directory(folder.path());
    seed_finished(&root, 400);
    let pruning = open_lifetime_lock(&root, 0).expect("hold the lock alone");
    let mut sessions = StoreSessions::start(Some(&root));
    let started = Instant::now();
    assert!(sessions.join(&root).is_err());
    assert!(sessions.join_soon(&root).is_err() && started.elapsed() >= RETRY_WAIT);
    drop(pruning);
    sessions.join(&root).expect("join later");
    assert_eq!(record_count(&root), 400);
    assert!(open_lifetime_lock(&root, 0).is_err(), "a joined worker keeps its share");
    sessions.join(&root).expect("a held session is confirmed");
    drop(sessions);
    assert!(open_lifetime_lock(&root, 0).is_ok());
}
