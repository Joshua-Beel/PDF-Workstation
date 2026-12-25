#[path = "../src/recovery_journal.rs"]
mod recovery_journal;
#[path = "../src/recovery_store.rs"]
mod recovery_store;

// The spawn lock lives in the app binary; nothing in this test binary creates inheritable child pipes on another thread, so a plain spawn cannot race.
#[allow(dead_code)]
mod child_job {
    pub(crate) fn test_spawn(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
        command.spawn()
    }
}
use recovery_journal::*;
use recovery_store::*;
use std::{
    fs::{self, OpenOptions},
    path::PathBuf,
    sync::Arc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn owned_record_path(root: &std::path::Path, index: usize) -> PathBuf {
    root.join(format!("{index:064x}.smacrec"))
}

fn sparse_file(path: &std::path::Path, bytes: u64) {
    OpenOptions::new().write(true).create_new(true).open(path).unwrap().set_len(bytes).unwrap();
}
fn identity() -> SourceIdentity {
    SourceIdentity {
        bytes: 4096,
        sha256: [0x5a; 32],
    }
}
fn record(generation: u64, revision: u64) -> RecoveryRecord {
    RecoveryRecord {
        active: true,
        generation,
        revision,
        current_page: 0,
        source_pages: 1,
        source: identity(),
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

fn tombstone(generation: u64, revision: u64) -> RecoveryRecord {
    RecoveryRecord { active: false, generation, revision, current_page: 0, source_pages: 2, source: identity(), edit_state: RecoveryEditState::default() }
}
fn fresh_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "pdf-workstation-recovery-store-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    root
}
#[test]
fn atomically_publishes_and_replaces_only_newer_records() {
    let root = fresh_root("replace");
    let path = write_recovery(&root, &record(1, 2)).unwrap();
    assert_eq!(
        path.file_name().unwrap().to_str().unwrap(),
        format!("{}.smacrec", "5a".repeat(32))
    );
    assert_eq!(
        read_recovery(&root, identity(), None, 0).unwrap().unwrap(),
        record(1, 2)
    );
    let replaced = write_recovery(&root, &record(2, 3)).unwrap();
    assert_eq!(path, replaced);
    assert_eq!(
        read_recovery(&root, identity(), Some(1), 3)
            .unwrap()
            .unwrap(),
        record(2, 3)
    );
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
}
#[test]
fn rejects_stale_or_regressed_writes_without_changing_the_record() {
    let root = fresh_root("stale");
    let path = write_recovery(&root, &record(4, 8)).unwrap();
    let before = fs::read(&path).unwrap();
    assert!(write_recovery(&root, &record(4, 9))
        .unwrap_err()
        .contains("stale"));
    assert!(write_recovery(&root, &record(5, 7))
        .unwrap_err()
        .contains("stale"));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn tombstone_allows_a_new_low_revision_lineage_but_not_generation_rollback() {
    let folder = tempfile::tempdir().unwrap();
    write_recovery(folder.path(), &record(5, 9)).unwrap();
    write_recovery(folder.path(), &tombstone(6, 9)).unwrap();
    write_recovery(folder.path(), &record(7, 1)).unwrap();
    assert_eq!(read_recovery(folder.path(), identity(), None, 0).unwrap().unwrap(), record(7, 1));
    assert!(write_recovery(folder.path(), &record(6, 10)).unwrap_err().contains("stale"));
}
#[test]
fn rejects_corrupt_wrong_source_and_stale_reads() {
    let root = fresh_root("read");
    let path = write_recovery(&root, &record(1, 2)).unwrap();
    assert!(read_recovery(
        &root,
        SourceIdentity {
            bytes: 4097,
            ..identity()
        },
        None,
        0
    )
    .unwrap_err()
    .contains("source"));
    assert!(read_recovery(&root, identity(), Some(1), 0)
        .unwrap_err()
        .contains("generation"));
    assert!(read_recovery(&root, identity(), None, 3)
        .unwrap_err()
        .contains("revision"));
    let mut corrupt = fs::read(&path).unwrap();
    corrupt[78] ^= 1;
    fs::write(&path, corrupt).unwrap();
    assert!(read_recovery(&root, identity(), None, 0)
        .unwrap_err()
        .contains("integrity"));
}
#[test]
fn refuses_missing_relative_non_directory_and_reparse_roots() {
    let missing = fresh_root("parent").join("missing");
    assert!(write_recovery(&missing, &record(1, 1))
        .unwrap_err()
        .contains("unavailable"));
    assert!(
        write_recovery(PathBuf::from("relative").as_path(), &record(1, 1))
            .unwrap_err()
            .contains("unsafe")
    );
    let parent = fresh_root("file");
    let file = parent.join("not-a-directory");
    fs::write(&file, b"x").unwrap();
    assert!(write_recovery(&file, &record(1, 1))
        .unwrap_err()
        .contains("unsafe"));
    let link = parent.join("directory-link");
    if std::os::windows::fs::symlink_dir(&parent, &link).is_ok() {
        assert!(write_recovery(&link, &record(1, 1))
            .unwrap_err()
            .contains("unsafe"));
    }
}

#[test]
fn refuses_non_file_destination_without_clobbering_it() {
    let root = fresh_root("destination");
    let destination = root.join(format!("{}.smacrec", "5a".repeat(32)));
    fs::create_dir(&destination).unwrap();
    assert!(write_recovery(&root, &record(1, 1))
        .unwrap_err()
        .contains("unsafe"));
    assert!(destination.is_dir());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
}

/// Files in the temporary form that the store did not make are never removed. They do not block writes by themselves,
/// but they use up the storage totals, and the refusal is then the limit message with its folder button.
#[test]
fn unknown_temporaries_are_kept_and_count_against_the_storage_limit() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    for index in 0..6 { fs::write(root.join(format!(".smacrec-owned-{index}.tmp")), b"sentinel").unwrap(); }
    write_recovery(root, &record(1, 1)).unwrap();
    assert_eq!(temporaries(root).len(), 6);
    assert!(temporaries(root).iter().all(|path| fs::read(path).unwrap() == b"sentinel"));
    for index in 0..4 { sparse_file(&root.join(format!(".smacrec-large-{index}.tmp")), MAX_RECORD_BYTES); }
    assert_eq!(write_recovery(root, &record(2, 2)).unwrap_err(), STORAGE_LIMIT_MESSAGE);
    assert_eq!(read_recovery(root, identity(), None, 0).unwrap().unwrap(), record(1, 1));
    assert_eq!(temporaries(root).len(), 10);
    fs::remove_file(root.join(".smacrec-large-0.tmp")).unwrap();
    write_recovery(root, &record(2, 2)).unwrap();
}

fn temporaries(root: &std::path::Path) -> Vec<PathBuf> {
    fs::read_dir(root).unwrap().map(|entry| entry.unwrap().path()).filter(|path| path.file_name().unwrap().to_str().unwrap().ends_with(".tmp")).collect()
}
/// Opens a file so that others may read it but not replace, rename or delete it, as a scanner or backup tool can.
fn held_open(path: &std::path::Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    OpenOptions::new().read(true).share_mode(1).open(path).unwrap()
}

/// A record that cannot be replaced fails each write and leaves nothing behind.
#[test]
fn failed_publications_leave_no_temporary_and_do_not_block_later_writes() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let path = write_recovery(root, &record(1, 1)).unwrap();
    let holder = held_open(&path);
    for attempt in 0..6 {
        let error = write_recovery_detailed(root, &record(2, 2)).err().unwrap();
        assert_eq!((error.message.as_str(), error.published), ("Recovery record could not be published.", false), "attempt {attempt}");
        assert_eq!(temporaries(root), Vec::<PathBuf>::new(), "attempt {attempt}");
    }
    assert_eq!(read_recovery(root, identity(), None, 0).unwrap().unwrap(), record(1, 1));
    drop(holder);
    write_recovery(root, &record(2, 2)).unwrap();
    assert_eq!(read_recovery(root, identity(), None, 0).unwrap().unwrap(), record(2, 2));
}

/// What a crashed write may leave (nothing, a part, zeros or a whole record) goes with the next write of any PDF,
/// a Discard's tombstone included, so no note text stays behind.
#[test]
fn abandoned_temporaries_are_removed_by_the_next_write() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let path = write_recovery(root, &record(1, 1)).unwrap();
    let whole = fs::read(&path).unwrap();
    let leave = || for (name, bytes) in [("aaaaaa", &[][..]), ("AAAAAB", &whole[..5]), ("012345", &whole[..40]), ("aB3dE9", &whole[..]), ("zzzzzz", &[0; 4096][..])] {
        fs::write(root.join(format!(".smacrec-{name}.tmp")), bytes).unwrap();
    };
    leave();
    write_recovery(root, &tombstone(2, 1)).unwrap();
    assert_eq!(temporaries(root), Vec::<PathBuf>::new());
    leave();
    assert!(write_recovery(root, &record(1, 1)).unwrap_err().contains("stale"));
    assert_eq!(temporaries(root), Vec::<PathBuf>::new(), "a refused write cleans up too");
    assert_eq!(read_recovery(root, identity(), None, 0).unwrap().unwrap(), tombstone(2, 1));
}

/// Nothing but a plain file with the store's own name and content is removed, and none of these stops a write.
#[test]
fn cleanup_leaves_everything_that_is_not_an_abandoned_temporary() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let path = write_recovery(root, &record(1, 1)).unwrap();
    let whole = fs::read(&path).unwrap();
    let other = owned_record_path(root, 7);
    let quarantine = root.join(QUARANTINE_DIR);
    fs::create_dir(&quarantine).unwrap();
    let kept = [
        root.join(".smacrec-abcde.tmp"), root.join(".smacrec-abcdefg.tmp"), root.join(".smacrec-abc-ef.tmp"), root.join("smacrec-abcdef.tmp"), root.join(".smacrec-abcdef.tmp.bak"),
        other, quarantine.join(".smacrec-abcdef.tmp"), quarantine.join(format!("{}.smacrec.1", "5a".repeat(32))),
    ];
    for path in &kept { fs::write(path, &whole).unwrap(); }
    let foreign = root.join(".smacrec-foreig.tmp");
    fs::write(&foreign, b"someone else's file").unwrap();
    let nested = root.join(".smacrec-folder.tmp");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("inside"), b"inside").unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("target");
    fs::write(&target, &whole).unwrap();
    let link = root.join(".smacrec-linked.tmp");
    let linked = std::os::windows::fs::symlink_file(&target, &link).is_ok();
    let junction = root.join(".smacrec-joined.tmp");
    let joined = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&junction).arg(outside.path()).output().unwrap().status.success();
    assert!(joined, "a junction needs no privilege");
    for generation in 2..8 { write_recovery(root, &record(generation, generation)).unwrap(); }
    for path in &kept { assert_eq!(fs::read(path).unwrap(), whole, "{}", path.display()); }
    assert_eq!(fs::read(&foreign).unwrap(), b"someone else's file");
    assert_eq!(fs::read(nested.join("inside")).unwrap(), b"inside");
    assert_eq!(fs::read(&target).unwrap(), whole);
    assert!(!linked || fs::symlink_metadata(&link).is_ok());
    assert!(fs::symlink_metadata(&junction).is_ok());
    fs::remove_dir(&junction).unwrap();
}

/// A leftover another program holds open is left alone and does not block edits; it goes once it is free.
#[test]
fn a_leftover_in_use_does_not_block_writes_and_is_removed_later() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let leftovers: Vec<PathBuf> = (0..5).map(|index| root.join(format!(".smacrec-inuse{index}.tmp"))).collect();
    for path in &leftovers { fs::write(path, b"SMACREC\0part").unwrap(); }
    let holders: Vec<fs::File> = leftovers.iter().map(|path| held_open(path)).collect();
    for generation in 1..4 { write_recovery(root, &record(generation, generation)).unwrap(); }
    assert_eq!(temporaries(root).len(), 5);
    drop(holders);
    write_recovery(root, &record(4, 4)).unwrap();
    assert_eq!(temporaries(root), Vec::<PathBuf>::new());
}

/// A read-only leftover cannot be removed, so it stays and takes up space like any other file here.
#[test]
fn a_read_only_leftover_stays_and_is_counted() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let leftover = root.join(".smacrec-rdonly.tmp");
    sparse_file(&leftover, MAX_RECORD_BYTES);
    let set_read_only = |on: bool| { let mut permissions = fs::metadata(&leftover).unwrap().permissions(); permissions.set_readonly(on); fs::set_permissions(&leftover, permissions).unwrap(); };
    set_read_only(true);
    write_recovery(root, &record(1, 1)).unwrap();
    for index in 0..3 { sparse_file(&owned_record_path(root, index), MAX_RECORD_BYTES); }
    let refused = write_recovery(root, &record(2, 2));
    let kept = fs::metadata(&leftover).map(|metadata| metadata.len());
    set_read_only(false);
    assert_eq!(refused.unwrap_err(), STORAGE_LIMIT_MESSAGE);
    assert_eq!(kept.unwrap(), MAX_RECORD_BYTES);
    write_recovery(root, &record(2, 2)).unwrap();
    assert!(!leftover.exists());
}

/// Removing a leftover that is a hard link removes that name only; the data stays under its other name.
#[test]
fn a_hard_linked_leftover_loses_only_its_name_here() {
    let folder = tempfile::tempdir().unwrap();
    let (root, outside) = (folder.path().join("recovery"), folder.path().join("outside"));
    fs::create_dir(&root).unwrap();
    fs::write(&outside, b"SMACREC\0kept elsewhere").unwrap();
    let leftover = root.join(".smacrec-linked.tmp");
    fs::hard_link(&outside, &leftover).unwrap();
    write_recovery(&root, &record(1, 1)).unwrap();
    assert!(!leftover.exists());
    assert_eq!(fs::read(&outside).unwrap(), b"SMACREC\0kept elsewhere");
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The finished record of a made-up PDF, by number.
fn finished(number: usize) -> RecoveryRecord {
    let mut sha256 = [0x22; 32];
    sha256[..8].copy_from_slice(&(number as u64).to_be_bytes());
    RecoveryRecord { source: SourceIdentity { bytes: 4096, sha256 }, ..tombstone(3, 1) }
}
fn path_of(root: &std::path::Path, record: &RecoveryRecord) -> PathBuf {
    root.join(format!("{}.smacrec", record.source.sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>()))
}
fn dated(path: &std::path::Path, bytes: &[u8], written: SystemTime) {
    fs::write(path, bytes).unwrap();
    OpenOptions::new().write(true).open(path).unwrap().set_modified(written).unwrap();
}
fn put(root: &std::path::Path, record: &RecoveryRecord, written: SystemTime) -> PathBuf {
    let path = path_of(root, record);
    dated(&path, &encode_recovery(record).unwrap(), written);
    path
}
fn quarantined(root: &std::path::Path, count: usize) {
    fs::create_dir(root.join("quarantine")).unwrap();
    for index in 0..count { dated(&root.join("quarantine").join(format!("{index}")), &encode_recovery(&finished(index)).unwrap(), SystemTime::now() - 30 * DAY); }
}
/// Starts and ends a session, as an app start and exit do.
fn start_and_end(root: &std::path::Path) { drop(start_session(root, Duration::ZERO).unwrap()); }

#[test]
fn a_start_prunes_the_oldest_finished_records_only_above_the_mark() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let now = SystemTime::now();
    // The lower the number, the newer the record, so the order is not the name's.
    let paths: Vec<PathBuf> = (0..512).map(|number| put(root, &finished(number), now - 30 * DAY - Duration::from_secs(number as u64 * 60))).collect();
    assert_eq!(write_recovery(root, &record(1, 1)).unwrap_err(), STORAGE_LIMIT_MESSAGE);
    start_and_end(root);
    let kept: Vec<bool> = paths.iter().map(|path| path.exists()).collect();
    assert!(kept[..256].iter().all(|kept| *kept) && kept[256..].iter().all(|kept| !*kept), "the 256 newest stay");
    write_recovery(root, &record(1, 1)).unwrap();
    for number in 256..383 { put(root, &finished(number), now - 30 * DAY); }
    start_and_end(root);
    assert_eq!(paths.iter().filter(|path| path.exists()).count(), 383, "384 files are not above the mark");
    put(root, &finished(383), now - 30 * DAY);
    start_and_end(root);
    assert_eq!(paths.iter().filter(|path| path.exists()).count(), 255);
    assert_eq!(read_recovery(root, identity(), None, 1).unwrap(), Some(record(1, 1)));
}

#[test]
fn pruning_leaves_everything_that_is_not_an_old_finished_record() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let now = SystemTime::now();
    let old = now - 30 * DAY;
    quarantined(root, 400);
    let mut keep = Vec::new();
    let active = |number: usize| RecoveryRecord { source: finished(number).source, ..record(2, 2) };
    keep.push(put(root, &active(1), old));
    let mut unrestorable = active(2);
    unrestorable.edit_state.pages[0].patches.push(RecoveryPatch { number: 5, generation: 0, subtype: RecoveryPatchSubtype::Ink, before: RecoveryRect { left: 10.0, bottom: 10.0, right: 20.0, top: 20.0 }, dx: 4.0, dy: 0.0, stroke: None, interior: None, width: None, endings: None, modified: "D:20261205120000Z".into() });
    keep.push(put(root, &unrestorable, old));
    // Finished, but too young, not yet written by the clock, or not certain.
    keep.push(put(root, &finished(3), now - 7 * DAY + Duration::from_secs(600)));
    keep.push(put(root, &finished(4), now + 30 * DAY));
    let bytes = encode_recovery(&finished(5)).unwrap();
    let mut add = |number: usize, bytes: &[u8]| { let path = path_of(root, &finished(number)); dated(&path, bytes, old); keep.push(path); };
    add(6, &bytes);
    add(5, &restamped(&bytes, 99));
    add(7, &encode_recovery(&finished(7)).unwrap()[..100]);
    add(8, b"");
    add(9, &[encode_recovery(&finished(9)).unwrap(), b"x".to_vec()].concat());
    let backup = root.join(format!("{}.bak", path_of(root, &finished(10)).file_name().unwrap().to_str().unwrap()));
    dated(&backup, &encode_recovery(&finished(10)).unwrap(), old);
    keep.push(backup);
    let leftover = root.join(".smacrec-abc123.tmp");
    dated(&leftover, &encode_recovery(&finished(11)).unwrap(), old);
    let read_only = put(root, &finished(12), old);
    let set_read_only = |on: bool| { let mut permissions = fs::metadata(&read_only).unwrap().permissions(); permissions.set_readonly(on); fs::set_permissions(&read_only, permissions).unwrap(); };
    set_read_only(true);
    let in_use = put(root, &finished(13), old);
    let reader = held_open(&in_use);
    let folder_named_like_a_record = path_of(root, &finished(14));
    fs::create_dir(&folder_named_like_a_record).unwrap();
    let candidates = [put(root, &finished(20), old), put(root, &finished(21), now - 7 * DAY - Duration::from_secs(600))];
    let before: Vec<Vec<u8>> = keep.iter().map(|path| fs::read(path).unwrap()).collect();
    start_and_end(root);
    let read_only_stayed = read_only.exists();
    set_read_only(false);
    // Not pruned but swept: a start clears what an interrupted write left (SM7 A-19).
    assert!(!leftover.exists());
    assert!(read_only_stayed && in_use.exists() && folder_named_like_a_record.is_dir());
    drop(reader);
    assert!(candidates.iter().all(|path| !path.exists()), "the low mark was out of reach, and only these two could go");
    for (path, before) in keep.iter().zip(before) { assert_eq!(fs::read(path).unwrap(), before, "{path:?}"); }
    assert_eq!(fs::read_dir(root.join("quarantine")).unwrap().count(), 400);
}

#[test]
fn a_start_prunes_at_most_256_records() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    quarantined(root, 400);
    let paths: Vec<PathBuf> = (0..300).map(|number| put(root, &finished(number), SystemTime::now() - 30 * DAY)).collect();
    let left = || paths.iter().filter(|path| path.exists()).count();
    start_and_end(root);
    assert_eq!(left(), 44);
    start_and_end(root);
    assert_eq!(left(), 0);
    assert_eq!(fs::read_dir(root.join("quarantine")).unwrap().count(), 400);
}

#[test]
fn concurrent_writers_cannot_replace_the_newest_generation_with_an_older_one() {
    let root = Arc::new(fresh_root("concurrent"));
    let writers = (1..=8)
        .map(|generation| {
            let root = Arc::clone(&root);
            thread::spawn(move || write_recovery(&root, &record(generation, generation)))
        })
        .collect::<Vec<_>>();
    for writer in writers {
        let _ = writer.join().unwrap();
    }
    let recovered = read_recovery(&root, identity(), None, 0).unwrap().unwrap();
    assert_eq!(recovered.generation, 8);
    assert_eq!(recovered.revision, 8);
    assert_eq!(fs::read_dir(root.as_ref()).unwrap().count(), 2);
}

#[test]
fn aggregate_record_count_rejects_new_sources_but_allows_exact_replacement() {
    let root = fresh_root("aggregate-count");
    let sentinel = root.join("unrelated.txt");
    fs::write(&sentinel, b"preserve me").unwrap();
    for index in 0..MAX_PERSISTENT_RECORDS { sparse_file(&owned_record_path(&root, index), 1); }
    assert!(admit_persistent(&root, &owned_record_path(&root, MAX_PERSISTENT_RECORDS), 1).unwrap_err().contains("storage limit"));
    admit_persistent(&root, &owned_record_path(&root, 0), 2).unwrap();
    assert_eq!(fs::read(&sentinel).unwrap(), b"preserve me");
    assert_eq!(fs::read_dir(&root).unwrap().count(), MAX_PERSISTENT_RECORDS + 1);
}

#[test]
fn aggregate_byte_budget_accounts_for_replacement_without_mutation() {
    let root = fresh_root("aggregate-bytes");
    let sentinel = root.join("unrelated.txt");
    fs::write(&sentinel, b"preserve me").unwrap();
    for index in 0..4 { sparse_file(&owned_record_path(&root, index), MAX_RECORD_BYTES); }
    assert_eq!(4 * MAX_RECORD_BYTES, MAX_PERSISTENT_BYTES);
    assert!(admit_persistent(&root, &owned_record_path(&root, 4), 1).unwrap_err().contains("storage limit"));
    assert_eq!(write_recovery(&root, &record(1, 1)).unwrap_err(), "Recovery storage limit was reached.", "no quarantine: the plain limit message");
    admit_persistent(&root, &owned_record_path(&root, 0), 1).unwrap();
    assert!(owned_record_path(&root, 0).metadata().unwrap().len() == MAX_RECORD_BYTES);
    assert!(!owned_record_path(&root, 4).exists());
    assert!(!root.join(format!("{}.smacrec", "5a".repeat(32))).exists());
    assert_eq!(fs::read(&sentinel).unwrap(), b"preserve me");
}

fn record_path(root: &std::path::Path) -> PathBuf { root.join(format!("{}.smacrec", "5a".repeat(32))) }
fn restamped(bytes: &[u8], version: u16) -> Vec<u8> {
    use sha2::Digest;
    let mut bytes = bytes.to_vec();
    bytes[8..10].copy_from_slice(&version.to_le_bytes());
    let end = bytes.len() - 32;
    let digest = sha2::Sha256::digest(&bytes[..end]);
    bytes[end..].copy_from_slice(&digest);
    bytes
}
fn oversized(path: &std::path::Path, version: Option<u16>) {
    use std::io::Write;
    let mut file = OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    match version { Some(version) => { file.write_all(b"SMACREC\0").unwrap(); file.write_all(&version.to_le_bytes()).unwrap(); } None => file.write_all(b"not a record").unwrap() }
    file.set_len(MAX_RECORD_BYTES + 1).unwrap();
}
fn kind(root: &std::path::Path) -> Option<Unreadable> {
    match read_recovery_classified(root, identity()).unwrap() { StoredRecovery::Unreadable(kind) => Some(kind), _ => None }
}

#[test]
fn classifies_unreadable_records_from_the_header_without_loading_them() {
    let root = fresh_root("classify");
    assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Missing));
    let path = write_recovery(&root, &record(1, 1)).unwrap();
    assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Readable(found) if found == record(1, 1)));
    let valid = fs::read(&path).unwrap();
    fs::write(&path, restamped(&valid, NEWEST_VERSION + 1)).unwrap();
    assert_eq!(kind(&root), Some(Unreadable::Newer));
    assert!(read_recovery(&root, identity(), None, 0).unwrap_err().contains("version"), "the strict reader is unchanged");
    let mut corrupt = valid.clone(); corrupt[90] ^= 1; fs::write(&path, corrupt).unwrap();
    assert_eq!(kind(&root), Some(Unreadable::Damaged));
    fs::write(&path, b"SMAC").unwrap();
    assert_eq!(kind(&root), Some(Unreadable::Damaged));
    for (version, expected) in [(Some(NEWEST_VERSION + 1), Unreadable::Newer), (Some(NEWEST_VERSION), Unreadable::Damaged), (None, Unreadable::Damaged)] {
        fs::remove_file(&path).unwrap();
        oversized(&path, version);
        assert_eq!(kind(&root), Some(expected), "{version:?}");
    }
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(kind(&root), Some(Unreadable::Damaged));
    assert!(path.is_dir());
}

#[test]
fn one_oversized_unreadable_record_fails_every_documents_journaling_closed() {
    let root = fresh_root("oversized-other");
    let other = owned_record_path(&root, 7);
    oversized(&other, Some(NEWEST_VERSION + 1));
    assert_eq!(write_recovery(&root, &record(1, 1)).unwrap_err(), STORAGE_BLOCKED_NOTICE);
    assert!(!record_path(&root).exists());
    assert_eq!(fs::metadata(&other).unwrap().len(), MAX_RECORD_BYTES + 1);
    // An unreadable record within the size limit costs only its bytes; other documents still journal.
    fs::remove_file(&other).unwrap();
    fs::write(&other, b"SMACREC\0\x09\x00 damaged").unwrap();
    write_recovery(&root, &record(1, 1)).unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"SMACREC\0\x09\x00 damaged");
}

/// Joshua 2026-12-07: unreadable records that fill the store with nothing set aside get the generic limit message
/// (the app offers Show quarantine folder beside it), and journaling stays refused until room is made.
#[test]
fn unreadable_records_filling_the_store_with_empty_quarantine_refuse_with_the_limit_message() {
    let root = fresh_root("unreadable-full");
    for index in 0..MAX_PERSISTENT_RECORDS { fs::write(owned_record_path(&root, index), b"SMACREC\0\x09\x00 damaged").unwrap(); }
    assert!(!root.join(QUARANTINE_DIR).exists());
    assert_eq!(write_recovery(&root, &record(1, 1)).unwrap_err(), STORAGE_LIMIT_MESSAGE);
    assert_eq!(STORAGE_LIMIT_MESSAGE, "Recovery storage limit was reached.");
    assert!(!record_path(&root).exists(), "nothing was journaled");
    assert_eq!(fs::read(owned_record_path(&root, 0)).unwrap(), b"SMACREC\0\x09\x00 damaged", "unreadable records are untouched");
    fs::remove_file(owned_record_path(&root, 0)).unwrap();
    write_recovery(&root, &record(1, 1)).unwrap();
}

#[test]
fn quarantined_records_count_against_the_store_and_must_be_plain_files() {
    let root = fresh_root("quarantine-walk");
    let quarantine = root.join(QUARANTINE_DIR);
    fs::create_dir(&quarantine).unwrap();
    for index in 0..4 { sparse_file(&quarantine.join(format!("{index:064x}.smacrec.1")), MAX_RECORD_BYTES); }
    // Joshua 2026-12-06, item 169 f: when set-aside data is part of why the store is full, the refusal is the
    // storage notice, which points to the quarantine folder.
    assert_eq!(write_recovery(&root, &record(1, 1)).unwrap_err(), STORAGE_BLOCKED_NOTICE);
    fs::remove_file(quarantine.join(format!("{:064x}.smacrec.1", 0))).unwrap();
    write_recovery(&root, &record(1, 1)).unwrap();
    fs::create_dir(quarantine.join("nested")).unwrap();
    assert!(write_recovery(&root, &record(2, 2)).unwrap_err().contains("quarantine is unsafe"));
    fs::remove_dir(quarantine.join("nested")).unwrap();
    let link = quarantine.join("link");
    if std::os::windows::fs::symlink_file(record_path(&root), &link).is_ok() {
        assert!(write_recovery(&root, &record(2, 2)).unwrap_err().contains("quarantine is unsafe"));
        fs::remove_file(&link).unwrap();
    }
    for entry in fs::read_dir(&quarantine).unwrap() { fs::remove_file(entry.unwrap().path()).unwrap(); }
    fs::remove_dir(&quarantine).unwrap();
    fs::write(&quarantine, b"not a folder").unwrap();
    assert!(write_recovery(&root, &record(2, 2)).unwrap_err().contains("quarantine is unsafe"));
}

/// SM7 B2: until the app can restore edited bookmarks and page labels, it reads a record that holds them as newer, keeps it
/// byte for byte, and does not write one.
#[test]
fn a_record_with_bookmarks_or_labels_is_newer_and_is_kept() {
    let root = fresh_root("overlays");
    let mut newer = record(5, 5);
    newer.edit_state.outline = Some(RecoveryOutline { entries: vec![], deleted: vec![(4, 0)] });
    let bytes = encode_recovery(&newer).unwrap();
    assert!(write_recovery(&root, &newer).unwrap_err().contains("version is unsupported"));
    assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Missing));
    let path = write_recovery(&root, &record(1, 1)).unwrap();
    let older = fs::read(&path).unwrap();
    assert!(write_recovery(&root, &newer).is_err());
    assert_eq!(fs::read(&path).unwrap(), older);
    fs::write(&path, &bytes).unwrap();
    assert_eq!(kind(&root), Some(Unreadable::Newer));
    assert!(read_recovery(&root, identity(), None, 0).unwrap_err().contains("version is unsupported"));
    for next in [record(6, 6), tombstone(6, 5)] { assert!(write_recovery(&root, &next).is_err()); }
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let kept = set_aside_unreadable(&root, identity(), |_| false).unwrap();
    assert_eq!(fs::read(kept).unwrap(), bytes);
}

#[test]
fn set_aside_moves_only_unreadable_records_and_never_deletes() {
    let root = fresh_root("set-aside");
    assert!(set_aside_unreadable(&root, identity(), |_| false).unwrap_err().contains("no recovery data"));
    let path = write_recovery(&root, &record(1, 1)).unwrap();
    assert!(set_aside_unreadable(&root, identity(), |_| false).unwrap_err().contains("can be read"));
    let newer = restamped(&fs::read(&path).unwrap(), NEWEST_VERSION + 1);
    fs::write(&path, &newer).unwrap();
    let first = set_aside_unreadable(&root, identity(), |_| false).unwrap();
    assert_eq!(first, root.join(QUARANTINE_DIR).join(format!("{}.smacrec.1", "5a".repeat(32))));
    assert_eq!(fs::read(&first).unwrap(), newer);
    assert!(!path.exists());
    write_recovery(&root, &record(1, 1)).unwrap();
    fs::write(&path, b"damaged").unwrap();
    let second = set_aside_unreadable(&root, identity(), |_| false).unwrap();
    assert!(second.ends_with(format!("{}.smacrec.2", "5a".repeat(32))));
    assert_eq!(fs::read(&first).unwrap(), newer);
    assert_eq!(fs::read(&second).unwrap(), b"damaged");
    oversized(&path, Some(NEWEST_VERSION + 1));
    let third = set_aside_unreadable(&root, identity(), |_| false).unwrap();
    assert_eq!(fs::metadata(&third).unwrap().len(), MAX_RECORD_BYTES + 1);
    // SM7 P3-1 on 38ad467: a record this build decodes but cannot restore (a patch, drawing or shape) may be set
    // aside too, byte for byte. Since slice 8b only an Ink patch is still unrestorable here.
    let patch = RecoveryPatch { number: 5, generation: 0, subtype: RecoveryPatchSubtype::Ink, before: RecoveryRect { left: 10.0, bottom: 10.0, right: 20.0, top: 20.0 }, dx: 4.0, dy: 0.0, stroke: None, interior: None, width: None, endings: None, modified: "D:20261205120000Z".into() };
    let mut unrestorable = record(1, 1);
    unrestorable.edit_state.pages[0].patches.push(patch);
    assert!(!restorable_here(&unrestorable) && restorable_here(&record(1, 1)));
    write_recovery(&root, &unrestorable).unwrap();
    let held = fs::read(&path).unwrap();
    assert_eq!(u16::from_le_bytes([held[8], held[9]]), 4);
    // It reads as unrestorable, not as an offer, and nothing replaces it: not a tombstone (Open Original,
    // Discard), not a newer active record.
    assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Unreadable(Unreadable::Unrestorable)));
    let mut tombstone = record(2, 1);
    tombstone.active = false;
    tombstone.edit_state.pages.clear();
    assert_eq!(write_recovery(&root, &tombstone).unwrap_err(), UNRESTORABLE_RECORD_NOTICE);
    assert_eq!(write_recovery(&root, &record(2, 2)).unwrap_err(), UNRESTORABLE_RECORD_NOTICE);
    assert_eq!(fs::read(&path).unwrap(), held);
    let fourth = set_aside_unreadable(&root, identity(), |_| false).unwrap();
    assert!(fourth.ends_with(format!("{}.smacrec.4", "5a".repeat(32))));
    assert_eq!(fs::read(&fourth).unwrap(), held);
    assert!(!path.exists());
    // SM7 N5: a readable record its source shows cannot be restored moves too, but only while it is active.
    write_recovery(&root, &record(1, 1)).unwrap();
    let held = fs::read(&path).unwrap();
    let fifth = set_aside_unreadable(&root, identity(), |found| found == &record(1, 1)).unwrap();
    assert_eq!(fs::read(&fifth).unwrap(), held);
    assert!(!path.exists());
    write_recovery(&root, &tombstone).unwrap();
    assert!(set_aside_unreadable(&root, identity(), |_| true).unwrap_err().contains("can be read"));
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(set_aside_unreadable(&root, identity(), |_| false).unwrap_err().contains("unsafe"));
    assert!(path.is_dir());
}

/// SM7 W18: a version 5 record (text boxes) reads as an offer and may be replaced like any other, now that text boxes
/// are wired. Beside an Ink patch it still reads as unrestorable and keeps its exact bytes.
#[test]
fn a_text_box_record_is_restorable_and_still_not_beside_an_ink_patch() {
    let text_box = RecoveryTextBox { id: "0b4c6a3e-2f1d-4c8b-9a7e-5d3f2e1c0b9a".into(), rect: RecoveryRect { left: 50.0, bottom: 50.0, right: 150.0, top: 120.0 }, text: "Text".into(), font: RecoveryFont::Helvetica, size: 12.0, text_colour: vec![0.0], fill: Vec::new(), opacity: 1.0, align: RecoveryAlign::Left, rotation: RecoveryRotation::R0, created: "D:20261225120000Z".into(), modified: "D:20261225120000Z".into() };
    let root = fresh_root("text-box");
    let mut held = record(1, 1);
    held.edit_state.pages[0].text_boxes.push(text_box);
    assert!(restorable_here(&held));
    let path = write_recovery(&root, &held).unwrap();
    assert_eq!(u16::from_le_bytes(fs::read(&path).unwrap()[8..10].try_into().unwrap()), 5);
    assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Readable(found) if found == held));
    write_recovery(&root, &tombstone(2, 1)).unwrap();
    let root = fresh_root("text-box-ink-patch");
    held.edit_state.pages[0].patches.push(RecoveryPatch { number: 5, generation: 0, subtype: RecoveryPatchSubtype::Ink, before: RecoveryRect { left: 10.0, bottom: 10.0, right: 20.0, top: 20.0 }, dx: 4.0, dy: 0.0, stroke: None, interior: None, width: None, endings: None, modified: "D:20261225120000Z".into() });
    assert!(!restorable_here(&held));
    let path = write_recovery(&root, &held).unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Unreadable(Unreadable::Unrestorable)));
    assert_eq!(write_recovery(&root, &tombstone(2, 1)).unwrap_err(), UNRESTORABLE_RECORD_NOTICE);
    assert_eq!(write_recovery(&root, &record(2, 2)).unwrap_err(), UNRESTORABLE_RECORD_NOTICE);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

/// SM3 S2 (SM7 B9) and S3 (slice 8b): a record whose version 4 content is app drawings, app shapes or shape
/// patches reads as an offer and may be replaced like any other; a record with an Ink patch still reads as
/// unrestorable and is never replaced.
#[test]
fn drawing_and_shape_records_are_restorable_and_ink_patches_are_not() {
    let drawing = RecoveryDrawing { id: "0b4c6a3e-2f1d-4c8b-9a7e-5d3f2e1c0b9a".into(), strokes: vec![PointBlob(vec![(10.0, 20.0), (30.0, 40.0)])], width: 2.0, color: [1.0, 0.0, 0.0], opacity: 1.0, created: "D:20261206120000Z".into(), modified: "D:20261206120000Z".into() };
    let root = fresh_root("drawing-only");
    let mut only = record(1, 1);
    only.edit_state.pages[0].drawings.push(drawing.clone());
    assert!(restorable_here(&only));
    let path = write_recovery(&root, &only).unwrap();
    assert_eq!(u16::from_le_bytes(fs::read(&path).unwrap()[8..10].try_into().unwrap()), 4);
    assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Readable(found) if found == only));
    write_recovery(&root, &tombstone(2, 1)).unwrap();
    assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Readable(found) if !found.active));

    let shape = RecoveryShape { id: "5d0f6e1a-3c2b-4a9d-8e7f-1a2b3c4d5e6f".into(), kind: RecoveryShapeKind::Square, rect: RecoveryRect { left: 50.0, bottom: 50.0, right: 150.0, top: 120.0 }, inset: [0.0; 4], points: PointBlob(Vec::new()), stroke: vec![1.0, 0.0, 0.0], interior: Vec::new(), width: 1.0, opacity: 1.0, dash: None, endings: [RecoveryLineEnding::None; 2], created: "D:20261205120000Z".into(), modified: "D:20261205120000Z".into() };
    let patch = RecoveryPatch { number: 5, generation: 0, subtype: RecoveryPatchSubtype::Ink, before: RecoveryRect { left: 10.0, bottom: 10.0, right: 20.0, top: 20.0 }, dx: 4.0, dy: 0.0, stroke: None, interior: None, width: None, endings: None, modified: "D:20261205120000Z".into() };
    let mut shape_patch = patch.clone();
    shape_patch.subtype = RecoveryPatchSubtype::Square;
    let mut restorable = record(1, 1);
    restorable.edit_state.pages[0].drawings.push(drawing.clone());
    restorable.edit_state.pages[0].shapes.push(shape.clone());
    restorable.edit_state.pages[0].patches.push(shape_patch);
    assert!(restorable_here(&restorable));
    let root_shapes = fresh_root("drawing-shape-patch");
    write_recovery(&root_shapes, &restorable).unwrap();
    assert!(matches!(read_recovery_classified(&root_shapes, identity()).unwrap(), StoredRecovery::Readable(found) if found == restorable));
    write_recovery(&root_shapes, &tombstone(2, 1)).unwrap();
    for (label, with_shape) in [("ink patch beside a shape", true), ("ink patch beside a drawing", false)] {
        let root = fresh_root(if with_shape { "shape-ink-patch" } else { "drawing-ink-patch" });
        let mut mixed = record(1, 1);
        if with_shape { mixed.edit_state.pages[0].shapes.push(shape.clone()); } else { mixed.edit_state.pages[0].drawings.push(drawing.clone()); }
        mixed.edit_state.pages[0].patches.push(patch.clone());
        assert!(!restorable_here(&mixed), "{label}");
        let path = write_recovery(&root, &mixed).unwrap();
        let held = fs::read(&path).unwrap();
        assert!(matches!(read_recovery_classified(&root, identity()).unwrap(), StoredRecovery::Unreadable(Unreadable::Unrestorable)), "{label}");
        assert_eq!(write_recovery(&root, &tombstone(2, 1)).unwrap_err(), UNRESTORABLE_RECORD_NOTICE, "{label}");
        assert_eq!(write_recovery(&root, &record(2, 2)).unwrap_err(), UNRESTORABLE_RECORD_NOTICE, "{label}");
        assert_eq!(fs::read(&path).unwrap(), held, "{label}");
    }
}
