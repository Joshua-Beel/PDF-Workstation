//! Temporary copies of an OCR job that may still lie beside a destination on another drive. A publish
//! notes its temporary copy in a marker, with the serial number of its volume; one that cannot be removed now is
//! written to a list in the job folder before its marker goes, and stays there until it is gone. The list outlives
//! the job, so a drive that is not there never keeps a job from being discarded or saved elsewhere. Only a drive
//! with the noted serial number can show that a copy is gone, and nothing is removed from another one.

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};

use crate::searchable_pdf_stream::PUBLISH_TEMP_MARKER;

/// The list, in the job folder.
pub(crate) const LEFT_COPIES_FILE: &str = "left-copies.json";
/// The serial number of the volume that holds the marker's copy, beside the marker and written before it.
pub(crate) const PUBLISH_TEMP_VOLUME: &str = "publish-temp-volume";
const LIST_LIMIT: u64 = 1024 * 1024;
const MARKER_LIMIT: u64 = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LeftCopy {
    pub(crate) path: PathBuf,
    /// Without it nobody can tell whether the drive is the right one.
    volume: Option<u32>,
    /// `false` when its drive could not be reached the last time.
    seen: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct List {
    copies: Vec<LeftCopy>,
    /// The person has closed the message about them.
    closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place { Here, Gone, Away }

/// Stands in for drives in tests: what lies in these folders is away, its drive does not answer, or asking it fails.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TestDrive { Away, Stuck, Broken }
#[cfg(test)]
static TEST_DRIVES: std::sync::Mutex<Vec<(PathBuf, TestDrive)>> = std::sync::Mutex::new(Vec::new());
#[cfg(test)]
pub(crate) fn set_test_drive(folder: &Path, drive: Option<TestDrive>) {
    let mut drives = TEST_DRIVES.lock().unwrap();
    drives.retain(|(other, _)| other != folder);
    drives.extend(drive.map(|drive| (folder.to_path_buf(), drive)));
}

/// The serial number of the volume that `file` is on. Zero is what a drive without one gives, so it tells nothing.
pub(crate) fn volume_of(file: &File) -> Option<u32> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information) }.ok()?;
    Some(information.dwVolumeSerialNumber).filter(|serial| *serial != 0)
}

/// Opened only to be looked at, so it works for a file in use and for a folder.
fn open(path: &Path, flags: u32) -> std::io::Result<File> {
    std::fs::OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | flags).open(path)
}

/// A full path with exactly the name shape `tempfile` gives: `.tmp` and six letters or digits.
fn is_temporary_copy(path: &Path) -> bool {
    path.is_absolute() && path.parent().is_some()
        && path.file_name().and_then(|name| name.to_str()).and_then(|name| name.strip_prefix(".tmp"))
            .is_some_and(|rest| rest.len() == 6 && rest.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

/// Where the copy is. It is gone only when the noted volume says so: its folder, or if that is gone too the
/// nearest one above, must be on that volume. A folder or a link with that name is not the app's file.
fn look(path: &Path, volume: Option<u32>) -> Place {
    #[cfg(test)]
    loop {
        let drive = TEST_DRIVES.lock().unwrap().iter().find(|(folder, _)| path.starts_with(folder)).map(|(_, drive)| *drive);
        match drive {
            Some(TestDrive::Away) => return Place::Away,
            Some(TestDrive::Broken) => panic!("simulated fault"),
            Some(TestDrive::Stuck) => std::thread::sleep(Duration::from_millis(10)),
            None => break,
        }
    }
    if volume.is_none() { return Place::Away; }
    let missing = match open(path, FILE_FLAG_OPEN_REPARSE_POINT.0) {
        Ok(file) if volume_of(&file) != volume => return Place::Away,
        Ok(file) => return match file.metadata() {
            Ok(metadata) if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 => Place::Gone,
            _ => Place::Here,
        },
        Err(error) => error.kind() == ErrorKind::NotFound,
    };
    for folder in path.ancestors().skip(1) {
        match open(folder, 0) {
            Ok(folder) if volume_of(&folder) != volume => return Place::Away,
            Ok(_) => return if missing { Place::Gone } else { Place::Here },
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Place::Away,
        }
    }
    Place::Away
}

/// `None` when the copy is gone.
fn remove(copy: LeftCopy) -> Option<LeftCopy> {
    let mut place = look(&copy.path, copy.volume);
    if place == Place::Here {
        let _ = std::fs::remove_file(&copy.path);
        place = look(&copy.path, copy.volume);
    }
    (place != Place::Gone).then_some(LeftCopy { seen: place == Place::Here, ..copy })
}

/// `Ok(None)` when there is no such file.
fn read(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// The list; what does not name a temporary copy is not believed.
fn read_list(directory: &Path) -> std::io::Result<List> {
    let bytes = read(&directory.join(LEFT_COPIES_FILE), LIST_LIMIT)?.unwrap_or_default();
    let mut list = serde_json::from_slice::<List>(&bytes).unwrap_or_else(|_| {
        // Paths alone, as a build before the volume was noted wrote them.
        let paths = serde_json::from_slice::<Vec<PathBuf>>(&bytes).unwrap_or_default();
        List { copies: paths.into_iter().map(|path| LeftCopy { path, volume: None, seen: false }).collect(), closed: false }
    });
    list.copies.retain(|copy| is_temporary_copy(&copy.path));
    Ok(list)
}

fn write_list(directory: &Path, list: &List) -> std::io::Result<()> {
    let path = directory.join(LEFT_COPIES_FILE);
    if list.copies.is_empty() {
        return match std::fs::remove_file(path) { Err(error) if error.kind() != ErrorKind::NotFound => Err(error), _ => Ok(()) };
    }
    let bytes = serde_json::to_vec(list).map_err(Error::other)?;
    if bytes.len() as u64 > LIST_LIMIT { return Err(Error::other("too many temporary copies are left")); }
    let new = directory.join("left-copies.json.new");
    let mut file = File::create(&new)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(new, path)
}

pub(crate) fn has_list(directory: &Path) -> bool { directory.join(LEFT_COPIES_FILE).exists() }

/// Notes a temporary copy before anything is written to it, so that a crash does not leave it unknown.
pub(crate) fn mark(marker: &Path, temporary: &Path, file: &File) -> std::io::Result<()> {
    let write = |path: &Path, bytes: &[u8]| File::create(path).and_then(|mut note| note.write_all(bytes).and_then(|()| note.sync_all()));
    write(&marker.with_file_name(PUBLISH_TEMP_VOLUME), volume_of(file).map(|volume| volume.to_string()).unwrap_or_default().as_bytes())?;
    write(marker, temporary.as_os_str().as_encoded_bytes())
}

/// The same for a copy that is not made yet, by the drive of its folder.
pub(crate) fn mark_new(directory: &Path, temporary: &Path) -> std::io::Result<()> {
    let folder = open(temporary.parent().ok_or_else(|| Error::other("no folder"))?, 0)?;
    mark(&directory.join(PUBLISH_TEMP_MARKER), temporary, &folder)
}

/// Takes the note back: the copy is known to be gone or to have its final name.
pub(crate) fn unmark(marker: &Path) {
    let _ = std::fs::remove_file(marker.with_file_name(PUBLISH_TEMP_VOLUME));
    let _ = std::fs::remove_file(marker);
}

/// The list with the copies that markers name added, and those markers. A marker counts only for a file directly
/// in the folder of `destination`.
fn named(directory: &Path, destination: Option<&Path>) -> std::io::Result<(List, Vec<PathBuf>)> {
    let mut list = read_list(directory)?;
    let mut markers = Vec::new();
    for folder in crate::large_ocr_parts::part_directories(directory) {
        let marker = folder.join(PUBLISH_TEMP_MARKER);
        let Some(bytes) = read(&marker, MARKER_LIMIT)? else { continue };
        let destination = destination.ok_or_else(|| Error::other("the job description cannot be read"))?;
        if let Some(path) = String::from_utf8(bytes).ok().map(PathBuf::from).filter(|path| is_temporary_copy(path) && path.parent() == destination.parent()) {
            let volume = read(&folder.join(PUBLISH_TEMP_VOLUME), 32)?.and_then(|bytes| String::from_utf8(bytes).ok()).and_then(|text| text.trim().parse().ok());
            if !list.copies.iter().any(|copy| copy.path == path && copy.volume == volume) {
                list.copies.push(LeftCopy { path, volume, seen: false });
                list.closed = false;
            }
        }
        markers.push(marker);
    }
    Ok((list, markers))
}

/// The copies whose drive is away. A drive that is slow to say so is waited for, so ask before the job is held.
pub(crate) fn away(directory: &Path, destination: Option<&Path>) -> Vec<LeftCopy> {
    let copies = named(directory, destination).map(|(list, _)| list.copies).unwrap_or_default();
    copies.into_iter().filter(|copy| look(&copy.path, copy.volume) == Place::Away).collect()
}

/// Removes the temporary copies that the job's markers and its list name, and returns those that may still be
/// there; they are on the list then. A copy in use is tried `tries` times, 50 ms apart; a drive that is away is
/// asked once. `Err` when what is left could not be read or noted; nothing is forgotten then.
pub(crate) fn clear(directory: &Path, destination: Option<&Path>, tries: u32) -> std::io::Result<Vec<LeftCopy>> {
    clear_but(directory, destination, tries, &[])
}

/// The same, without asking for the copies that are known to be away.
pub(crate) fn clear_but(directory: &Path, destination: Option<&Path>, tries: u32, away: &[LeftCopy]) -> std::io::Result<Vec<LeftCopy>> {
    let (list, markers) = named(directory, destination)?;
    if list.copies.is_empty() && markers.is_empty() { return Ok(Vec::new()); }
    let known = |copy: &LeftCopy| away.iter().any(|other| (&other.path, other.volume) == (&copy.path, copy.volume));
    let mut left = list.copies.iter().cloned().filter_map(|copy| if known(&copy) { Some(LeftCopy { seen: false, ..copy }) } else { remove(copy) }).collect::<Vec<_>>();
    for _ in 1..tries {
        if !left.iter().any(|copy| copy.seen) { break; }
        std::thread::sleep(Duration::from_millis(50));
        left = left.into_iter().filter_map(|copy| if copy.seen { remove(copy) } else { Some(copy) }).collect();
    }
    let list = List { copies: left, closed: list.closed };
    if !markers.is_empty() || read_list(directory)? != list { write_list(directory, &list)?; }
    for marker in markers { unmark(&marker); }
    Ok(list.copies)
}

/// The copies of a job that is over, unless the person has closed the message about them. No drive is asked.
pub(crate) fn to_tell(directory: &Path) -> Vec<LeftCopy> {
    read_list(directory).ok().filter(|list| !list.closed).map(|list| list.copies).unwrap_or_default()
}

/// The message is closed: the copies stay listed and are still tried, but are not told again.
pub(crate) fn close(directory: &Path) -> std::io::Result<()> { write_list(directory, &List { closed: true, ..read_list(directory)? }) }

/// The app gives up on the copies: they stay where they are.
pub(crate) fn forget(directory: &Path) -> std::io::Result<()> { write_list(directory, &List::default()) }

pub(crate) fn note(left: &[LeftCopy]) -> Option<String> {
    let names = |which: fn(&LeftCopy) -> bool| left.iter().filter(|copy| which(copy)).map(|copy| copy.path.to_string_lossy()).collect::<Vec<_>>().join(", ");
    let (here, away, unknown) = (names(|copy| copy.seen), names(|copy| !copy.seen && copy.volume.is_some()), names(|copy| !copy.seen && copy.volume.is_none()));
    let mut notes = Vec::new();
    if !here.is_empty() { notes.push(format!("A temporary copy could not be removed and is still at {here}. It is in use or protected, and it can show pages of a PDF. PDF Workstation keeps trying to remove it, or you can delete it yourself.")); }
    if !away.is_empty() { notes.push(format!("A temporary copy may still be at {away}. Its drive cannot be reached now, or another drive has its letter. The copy can show pages of a PDF. PDF Workstation removes it when that drive is back, or you can delete it yourself.")); }
    if !unknown.is_empty() { notes.push(format!("A temporary copy may still be at {unknown}. PDF Workstation cannot tell which drive it was saved on, so it does not remove it. The copy can show pages of a PDF. You can delete it yourself and then close this message.")); }
    (!notes.is_empty()).then(|| notes.join(" "))
}

/// Marks `copy` as `publish_noclobber` does.
#[cfg(test)]
pub(crate) fn mark_for_test(directory: &Path, copy: &Path) {
    mark_new(directory, copy).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_removes_only_a_temporary_copy_next_to_the_destination() {
        let folder = tempfile::tempdir().unwrap();
        let (directory, out) = (folder.path().join("job"), folder.path().join("out"));
        for path in [&directory, &out] { std::fs::create_dir(path).unwrap(); }
        let destination = out.join("copy.pdf");
        for kept in [folder.path().join(".tmpCD34ef"), out.join(".tmpAB12"), out.join("mine.pdf")] {
            std::fs::write(&kept, b"keep").unwrap();
            mark_for_test(&directory, &kept);
            assert_eq!(clear(&directory, Some(&destination), 1).unwrap(), []);
            assert!(kept.exists() && !directory.join(PUBLISH_TEMP_MARKER).exists(), "{kept:?}");
        }
        let copy = out.join(".tmpAB12cd");
        std::fs::write(&copy, b"partial").unwrap();
        mark_for_test(&directory, &copy);
        assert!(clear(&directory, None, 1).is_err() && copy.exists() && directory.join(PUBLISH_TEMP_MARKER).exists(), "not without the description");
        assert_eq!(clear(&directory, Some(&destination), 1).unwrap(), []);
        assert!(!copy.exists() && std::fs::read_dir(&directory).unwrap().count() == 0);
    }

    #[test]
    fn a_copy_that_stays_is_listed_until_it_is_gone() {
        let folder = tempfile::tempdir().unwrap();
        let (directory, out) = (folder.path().join("job"), folder.path().join("out"));
        for path in [&directory, &out] { std::fs::create_dir(path).unwrap(); }
        let destination = out.join("copy.pdf");
        let copy = out.join(".tmpAB12cd");
        std::fs::write(&copy, b"partial").unwrap();
        mark_for_test(&directory, &copy);
        let said = |start: &str| assert!(note(&to_tell(&directory)).unwrap().starts_with(&format!("{start} {}.", copy.display())));
        let holder = std::fs::OpenOptions::new().read(true).share_mode(3).open(&copy).unwrap();
        assert!(clear(&directory, Some(&destination), 2).unwrap()[0].seen);
        said("A temporary copy could not be removed and is still at");
        drop(holder);
        set_test_drive(&out, Some(TestDrive::Away));
        assert!(!clear(&directory, None, 2).unwrap()[0].seen);
        said("A temporary copy may still be at");
        close(&directory).unwrap();
        assert!(to_tell(&directory).is_empty() && clear(&directory, None, 1).unwrap().len() == 1, "closed, and still tried");
        set_test_drive(&out, None);
        assert_eq!(clear(&directory, None, 1).unwrap(), []);
        assert!(!copy.exists() && !has_list(&directory));
        // A list with anything else in it removes nothing.
        let mine = out.join("mine.pdf");
        std::fs::write(&mine, b"mine").unwrap();
        let volume = volume_of(&File::open(&mine).unwrap());
        write_list(&directory, &List { copies: vec![LeftCopy { path: mine.clone(), volume, seen: true }], closed: false }).unwrap();
        assert_eq!(clear(&directory, None, 1).unwrap(), []);
        assert!(mine.exists());
    }

    #[test]
    fn only_the_noted_drive_can_say_that_a_copy_is_gone() {
        let folder = tempfile::tempdir().unwrap();
        let (directory, out) = (folder.path().join("job"), folder.path().join("out"));
        for path in [&directory, &out] { std::fs::create_dir(path).unwrap(); }
        let copy = out.join(".tmpAB12cd");
        let volume = volume_of(&open(&out, 0).unwrap()).unwrap();
        let list = |volume| write_list(&directory, &List { copies: vec![LeftCopy { path: copy.clone(), volume, seen: true }], closed: false }).unwrap();
        for other in [Some(volume ^ 1), None] {
            for there in [true, false] {
                if there { std::fs::write(&copy, b"another drive's file").unwrap(); }
                list(other);
                assert_eq!(clear(&directory, None, 2).unwrap(), [LeftCopy { path: copy.clone(), volume: other, seen: false }]);
                assert_eq!(copy.exists(), there, "nothing is removed there");
                let told = note(&to_tell(&directory)).unwrap();
                assert_eq!((told.contains("another drive has its letter"), told.contains("cannot tell which drive")), (other.is_some(), other.is_none()), "{told}");
                let _ = std::fs::remove_file(&copy);
            }
        }
        // Written by a build that noted no volume.
        std::fs::write(directory.join(LEFT_COPIES_FILE), serde_json::to_vec(&[&copy]).unwrap()).unwrap();
        assert_eq!(clear(&directory, None, 1).unwrap().len(), 1);
        // The right drive, without the folder.
        std::fs::remove_dir(&out).unwrap();
        list(Some(volume));
        assert_eq!(clear(&directory, None, 1).unwrap(), []);
        assert!(!has_list(&directory));
    }
}
