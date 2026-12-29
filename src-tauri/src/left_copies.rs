//! Temporary copies of a large OCR job that may still lie beside a destination on another drive. A publish
//! notes its temporary copy in a marker; one that cannot be removed now is written to a list in the job folder
//! before its marker goes, and stays there until it is gone. The list outlives the job, so a drive that is not
//! there never keeps a job from being discarded or saved elsewhere, and the next start tries again.

use std::io::{Error, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::searchable_pdf_stream::{JobManifest, PUBLISH_TEMP_MARKER};

/// The list, in the job folder: a JSON array of full paths.
pub(crate) const LEFT_COPIES_FILE: &str = "left-copies.json";
const LIST_LIMIT: u64 = 1024 * 1024;
const MARKER_LIMIT: u64 = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LeftCopy {
    pub(crate) path: PathBuf,
    /// `false` when its folder cannot be reached, so that nobody can tell.
    pub(crate) seen: bool,
}

/// A full path with exactly the name shape `tempfile` gives: `.tmp` and six letters or digits.
fn is_temporary_copy(path: &Path) -> bool {
    path.is_absolute() && path.parent().is_some()
        && path.file_name().and_then(|name| name.to_str()).and_then(|name| name.strip_prefix(".tmp"))
            .is_some_and(|rest| rest.len() == 6 && rest.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

/// Whether the copy may still be there. A folder or a link with that name is not the app's file.
fn look(path: &Path) -> Option<LeftCopy> {
    let seen = match std::fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => return None,
        Ok(_) => true,
        // An absent drive answers "not found" too: only a folder that can be seen shows that the file is gone.
        Err(error) if error.kind() == ErrorKind::NotFound && path.parent().is_some_and(Path::is_dir) => return None,
        Err(_) => false,
    };
    Some(LeftCopy { path: path.to_path_buf(), seen })
}

fn remove(path: &Path) -> Option<LeftCopy> {
    let left = look(path)?;
    if !left.seen { return Some(left); }
    let _ = std::fs::remove_file(path);
    look(path)
}

/// `Ok(None)` when there is no such file.
fn read(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// The listed copies; what is not a list of temporary copies is not believed.
fn listed(directory: &Path) -> std::io::Result<Vec<PathBuf>> {
    let bytes = read(&directory.join(LEFT_COPIES_FILE), LIST_LIMIT)?.unwrap_or_default();
    let paths = serde_json::from_slice::<Vec<PathBuf>>(&bytes).unwrap_or_default();
    Ok(paths.into_iter().filter(|path| is_temporary_copy(path)).collect())
}

fn write_list(directory: &Path, left: &[LeftCopy]) -> std::io::Result<()> {
    let list = directory.join(LEFT_COPIES_FILE);
    if left.is_empty() {
        return match std::fs::remove_file(list) { Err(error) if error.kind() != ErrorKind::NotFound => Err(error), _ => Ok(()) };
    }
    let bytes = serde_json::to_vec(&left.iter().map(|copy| &copy.path).collect::<Vec<_>>()).map_err(Error::other)?;
    if bytes.len() as u64 > LIST_LIMIT { return Err(Error::other("too many temporary copies are left")); }
    let new = directory.join("left-copies.json.new");
    let mut file = std::fs::File::create(&new)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(new, list)
}

pub(crate) fn has_list(directory: &Path) -> bool { directory.join(LEFT_COPIES_FILE).exists() }

/// Removes the temporary copies that the job's markers and its list name, and returns those that may still be
/// there; they are on the list then. A marker counts only for a file directly in the destination's folder. A
/// copy in use is tried `tries` times, 50 ms apart; a folder that cannot be reached is asked once. `Err` when
/// what is left could not be read or noted; nothing is forgotten then.
pub(crate) fn clear(directory: &Path, manifest: Option<&JobManifest>, tries: u32) -> std::io::Result<Vec<LeftCopy>> {
    let mut paths = listed(directory)?;
    let mut markers = Vec::new();
    for folder in crate::large_ocr_parts::part_directories(directory) {
        let marker = folder.join(PUBLISH_TEMP_MARKER);
        let Some(bytes) = read(&marker, MARKER_LIMIT)? else { continue };
        let destination = &manifest.ok_or_else(|| Error::other("the job description cannot be read"))?.destination;
        if let Some(path) = String::from_utf8(bytes).ok().map(PathBuf::from).filter(|path| is_temporary_copy(path) && path.parent() == Path::new(destination).parent()) {
            if !paths.contains(&path) { paths.push(path); }
        }
        markers.push(marker);
    }
    if paths.is_empty() && markers.is_empty() { return Ok(Vec::new()); }
    let mut left = paths.iter().filter_map(|path| remove(path)).collect::<Vec<_>>();
    for _ in 1..tries {
        if !left.iter().any(|copy| copy.seen) { break; }
        std::thread::sleep(Duration::from_millis(50));
        left = left.into_iter().filter_map(|copy| if copy.seen { remove(&copy.path) } else { Some(copy) }).collect();
    }
    write_list(directory, &left)?;
    for marker in markers { let _ = std::fs::remove_file(marker); }
    Ok(left)
}

/// What to tell the person about copies that a job which is over left behind.
pub(crate) fn note(directory: &Path) -> Option<String> {
    let left = listed(directory).ok()?.iter().filter_map(|path| look(path)).collect::<Vec<_>>();
    let names = |seen: bool| left.iter().filter(|copy| copy.seen == seen).map(|copy| copy.path.to_string_lossy()).collect::<Vec<_>>().join(", ");
    let (here, away) = (names(true), names(false));
    let mut notes = Vec::new();
    if !here.is_empty() { notes.push(format!("A temporary copy could not be removed and is still at {here}. It can show pages of this PDF. Close the program that uses it. PDF Workstation tries again each time it starts, or you can delete the file yourself.")); }
    if !away.is_empty() { notes.push(format!("A temporary copy may still be at {away}, because that folder cannot be reached now. It can show pages of this PDF. Connect the drive again. PDF Workstation tries again each time it starts, or you can delete the file yourself.")); }
    (!notes.is_empty()).then(|| notes.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::searchable_pdf_stream::tests::manifest;

    fn mark(directory: &Path, copy: &Path) { std::fs::write(directory.join(PUBLISH_TEMP_MARKER), copy.to_string_lossy().as_bytes()).unwrap(); }

    #[test]
    fn a_marker_removes_only_a_temporary_copy_next_to_the_destination() {
        let folder = tempfile::tempdir().unwrap();
        let (directory, out) = (folder.path().join("job"), folder.path().join("out"));
        for path in [&directory, &out] { std::fs::create_dir(path).unwrap(); }
        let manifest = manifest(1, &out.join("copy.pdf"));
        for kept in [folder.path().join(".tmpCD34ef"), out.join(".tmpAB12"), out.join("mine.pdf")] {
            std::fs::write(&kept, b"keep").unwrap();
            mark(&directory, &kept);
            assert_eq!(clear(&directory, Some(&manifest), 1).unwrap(), []);
            assert!(kept.exists() && !directory.join(PUBLISH_TEMP_MARKER).exists(), "{kept:?}");
        }
        let copy = out.join(".tmpAB12cd");
        std::fs::write(&copy, b"partial").unwrap();
        mark(&directory, &copy);
        assert!(clear(&directory, None, 1).is_err() && copy.exists() && directory.join(PUBLISH_TEMP_MARKER).exists(), "not without the description");
        assert_eq!(clear(&directory, Some(&manifest), 1).unwrap(), []);
        assert!(!copy.exists() && !directory.join(PUBLISH_TEMP_MARKER).exists() && !has_list(&directory));
    }

    #[test]
    fn a_copy_that_stays_is_listed_until_it_is_gone() {
        use std::os::windows::fs::OpenOptionsExt;
        let folder = tempfile::tempdir().unwrap();
        let (directory, out, away) = (folder.path().join("job"), folder.path().join("out"), folder.path().join("away"));
        for path in [&directory, &out] { std::fs::create_dir(path).unwrap(); }
        let manifest = manifest(1, &out.join("copy.pdf"));
        let (copy, moved) = (out.join(".tmpAB12cd"), away.join(".tmpAB12cd"));
        std::fs::write(&copy, b"partial").unwrap();
        mark(&directory, &copy);
        let holder = std::fs::OpenOptions::new().read(true).share_mode(3).open(&copy).unwrap();
        assert_eq!(clear(&directory, Some(&manifest), 2).unwrap(), [LeftCopy { path: copy.clone(), seen: true }]);
        assert!(note(&directory).unwrap().starts_with(&format!("A temporary copy could not be removed and is still at {}.", copy.display())));
        drop(holder);
        // Its folder goes out of reach, as with a drive that is taken out.
        std::fs::rename(&out, &away).unwrap();
        assert_eq!(clear(&directory, None, 2).unwrap(), [LeftCopy { path: copy.clone(), seen: false }]);
        assert!(note(&directory).unwrap().starts_with(&format!("A temporary copy may still be at {},", copy.display())));
        assert!(moved.exists());
        std::fs::rename(&away, &out).unwrap();
        assert_eq!(clear(&directory, None, 1).unwrap(), []);
        assert!(!copy.exists() && !has_list(&directory) && note(&directory).is_none());
        // A list with anything else in it removes nothing.
        let mine = out.join("mine.pdf");
        std::fs::write(&mine, b"mine").unwrap();
        std::fs::write(directory.join(LEFT_COPIES_FILE), serde_json::to_vec(&[&mine]).unwrap()).unwrap();
        assert_eq!(clear(&directory, None, 1).unwrap(), []);
        assert!(mine.exists());
    }
}
