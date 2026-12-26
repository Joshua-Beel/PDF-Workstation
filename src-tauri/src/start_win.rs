//! The Windows calls behind opening a PDF from Windows. All unsafe code of that feature is in this file.

use std::fs::File;
use std::io;
use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows::core::{w, Owned, HSTRING, PWSTR};
use windows::Win32::Foundation::{HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TokenSessionId, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER};
use windows::Win32::Storage::FileSystem::{FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO, FILE_READ_ATTRIBUTES};
use windows::Win32::System::LibraryLoader::SetDllDirectoryW;
use windows::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId};
use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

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

/// Who runs a program, and which program. Two copies hand files to each other only when all of it is the same (SM7 O-4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Runner { pub(crate) user: String, pub(crate) session: u32, pub(crate) elevated: bool, pub(crate) program: String }

/// `None` when Windows does not tell, for example because the other program has more rights.
pub(crate) fn runner(process: u32) -> Option<Runner> {
    // SAFETY: every handle is owned and closed on drop. Each buffer outlives its call and is passed with its own size.
    // `TokenUser` fills a `TOKEN_USER` whose SID lies in the same buffer, which is aligned and larger than any SID needs.
    unsafe {
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?);
        let mut token = HANDLE::default();
        OpenProcessToken(*process, TOKEN_QUERY, &mut token).ok()?;
        let token = Owned::new(token);
        let mut user = [0u64; 32];
        read_token(*token, TokenUser, &mut user)?;
        let (mut session, mut elevation) = ([0u32; 1], [0u32; 1]);
        read_token(*token, TokenSessionId, &mut session)?;
        read_token(*token, TokenElevation, &mut elevation)?;
        let mut text = PWSTR::null();
        ConvertSidToStringSidW((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text).ok()?;
        let text = Owned::new(HLOCAL(text.0.cast()));
        let user = PWSTR(text.0.cast()).to_string().ok()?;
        let mut program = vec![0u16; 32_768];
        let mut length = u32::try_from(program.len()).ok()?;
        QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, PWSTR(program.as_mut_ptr()), &mut length).ok()?;
        let program = String::from_utf16_lossy(program.get(..length as usize)?).to_lowercase();
        Some(Runner { user, session: session[0], elevated: elevation[0] != 0, program })
    }
}

/// SAFETY: `token` is an open token and `T` is plain data without padding.
unsafe fn read_token<T: Copy>(token: HANDLE, kind: TOKEN_INFORMATION_CLASS, into: &mut [T]) -> Option<()> {
    let mut length = 0;
    // SAFETY: the pointer and size describe `into`.
    unsafe { GetTokenInformation(token, kind, Some(into.as_mut_ptr().cast()), u32::try_from(size_of_val(into)).ok()?, &mut length) }.ok()
}

/// One end of the pipe that only `user` may connect to, and no other computer. With `first`, it fails when the name is taken.
pub(crate) fn listen(name: &str, user: &str, first: bool) -> io::Result<NamedPipeServer> {
    let rule = HSTRING::from(format!("D:P(A;;GA;;;{user})"));
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `rule` is terminated and lives past the call. The descriptor is freed after the pipe has copied it, and
    // `attributes` points to it and lives for the whole call that reads it.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&rule, SDDL_REVISION_1, &mut descriptor, None).map_err(io::Error::other)?;
        let _descriptor = Owned::new(HLOCAL(descriptor.0));
        let mut attributes = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: descriptor.0, bInheritHandle: false.into() };
        ServerOptions::new().first_pipe_instance(first).reject_remote_clients(true).create_with_security_attributes_raw(name, (&raw mut attributes).cast())
    }
}

/// The program at the other end of the pipe.
pub(crate) fn peer(pipe: &impl AsRawHandle, server: bool) -> Option<u32> {
    let mut process = 0;
    let handle = HANDLE(pipe.as_raw_handle());
    // SAFETY: the pipe is open for the whole call.
    unsafe { if server { GetNamedPipeServerProcessId(handle, &mut process) } else { GetNamedPipeClientProcessId(handle, &mut process) } }.ok()?;
    Some(process)
}

/// Windows lets a window come forward only when the program the user just started allows it.
pub(crate) fn let_come_forward(process: u32) {
    // SAFETY: takes a number only.
    let _ = unsafe { AllowSetForegroundWindow(process) };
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
            // SAFETY: a constant, terminated string, and a buffer passed with its size.
            unsafe { SetDllDirectoryW(w!("C:\\elsewhere")) }.unwrap();
            let mut folder = [0u16; 64];
            leave_start_folder();
            // SAFETY: as above.
            assert_eq!(unsafe { windows::Win32::System::LibraryLoader::GetDllDirectoryW(Some(&mut folder)) }, 0);
            assert_eq!(std::env::current_dir().unwrap(), program.parent().unwrap());
            println!("moved-ok");
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let output = crate::child_job::test_output(std::process::Command::new(&program).args(["--exact", NAME, "--nocapture", "--test-threads=1"]).current_dir(folder.path()).env(CHILD, "1")).unwrap();
        assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("moved-ok"), "{}", String::from_utf8_lossy(&output.stderr));
    }
}
