//! The Windows calls behind opening a PDF from Windows. All unsafe code of that feature is in this file.

use std::fs::File;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;
use windows::core::w;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO, FILE_READ_ATTRIBUTES};
use windows::Win32::System::LibraryLoader::SetDllDirectoryW;

/// Which file this is, whatever path was used to reach it: the volume and the 128-bit file number (SM7 O-23).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileIdentity { volume: u64, file: [u8; 16] }

/// `None` when the drive does not tell: then only the path can say that two files are the same.
pub(crate) fn file_identity(path: &Path) -> Option<FileIdentity> {
    let file: File = std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES.0).open(path).ok()?;
    let mut information = FILE_ID_INFO::default();
    let size = u32::try_from(size_of::<FILE_ID_INFO>()).ok()?;
    // SAFETY: the handle is open for the whole call, and the pointer and size describe `information`.
    unsafe { GetFileInformationByHandleEx(HANDLE(file.as_raw_handle()), FileIdInfo, (&raw mut information).cast(), size) }.ok()?;
    let file = information.FileId.Identifier;
    (file != [0; 16] && file != [0xff; 16]).then_some(FileIdentity { volume: information.VolumeSerialNumber, file })
}

/// Explorer can start the app in the folder of the PDF. A DLL beside that PDF must never be loaded, and the folder must
/// not stay in use, so the app moves to its own folder and takes the current folder out of the DLL search (SM7 O-12).
pub(crate) fn leave_start_folder() {
    // SAFETY: the argument is a constant, terminated string; an empty one removes the current folder from the search.
    let _ = unsafe { SetDllDirectoryW(w!("")) };
    if let Some(folder) = std::env::current_exe().ok().as_deref().and_then(Path::parent) { let _ = std::env::set_current_dir(folder); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_file_is_recognized_by_any_path_and_a_copy_is_not() {
        let folder = tempfile::tempdir().unwrap();
        let (path, copy, link) = (folder.path().join("Plan.pdf"), folder.path().join("copy.pdf"), folder.path().join("link.pdf"));
        std::fs::write(&path, b"%PDF").unwrap(); std::fs::copy(&path, &copy).unwrap(); std::fs::hard_link(&path, &link).unwrap();
        let identity = file_identity(&path).expect("the drive tells file numbers");
        assert_eq!(file_identity(&folder.path().join("PLAN.PDF")), Some(identity));
        assert_eq!(file_identity(&std::fs::canonicalize(&path).unwrap()), Some(identity));
        assert_eq!(file_identity(&link), Some(identity));
        assert_ne!(file_identity(&copy), Some(identity));
        assert_eq!(file_identity(&folder.path().join("missing.pdf")), None);
    }

    #[test]
    fn a_start_in_another_folder_moves_to_the_program_folder() {
        const CHILD: &str = "SM1_START_FOLDER_CHILD";
        const NAME: &str = "start_win::tests::a_start_in_another_folder_moves_to_the_program_folder";
        let program = std::env::current_exe().unwrap();
        if std::env::var_os(CHILD).is_some() {
            assert_ne!(std::env::current_dir().unwrap(), program.parent().unwrap());
            leave_start_folder();
            assert_eq!(std::env::current_dir().unwrap(), program.parent().unwrap());
            println!("moved-ok");
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let output = crate::child_job::test_output(std::process::Command::new(&program).args(["--exact", NAME, "--nocapture", "--test-threads=1"]).current_dir(folder.path()).env(CHILD, "1")).unwrap();
        assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("moved-ok"), "{}", String::from_utf8_lossy(&output.stderr));
    }
}
