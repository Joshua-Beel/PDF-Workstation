//! Where the app keeps its app data (recovery records, the update-attempt note) and its WebView2 profile.
//!
//! Release builds always use Tauri's folders under the user profile. Debug builds (local runs, `cargo test`, the
//! UI Automation verifiers) may set `PDF_WORKSTATION_TEST_DATA_DIR` to an absolute folder; the app then keeps its app data in
//! `<folder>\app-data` and the WebView2 profile in `<folder>\webview`, so nothing is written to the user profile. The
//! override, its variable name and the code that reads it are compiled out of release builds.

use std::path::{Path, PathBuf};
use tauri::Manager;

/// Debug builds only: the absolute folder that replaces the app-data and WebView2 folders.
#[cfg(any(test, debug_assertions))]
pub(crate) const TEST_DATA_DIR_VARIABLE: &str = "PDF_WORKSTATION_TEST_DATA_DIR";

/// Whether this build honours the override at all.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const OVERRIDE_AVAILABLE: bool = cfg!(debug_assertions);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TestDataDirs {
    pub(crate) app_data: PathBuf,
    pub(crate) webview: PathBuf,
}

/// The override for this process: always `None` in release builds. In debug builds `None` when the variable is unset
/// or empty, and an error when it is set to anything but an absolute path, so a typo never falls back to the profile.
pub(crate) fn test_override() -> Result<Option<TestDataDirs>, String> {
    #[cfg(debug_assertions)]
    {
        override_from(std::env::var_os(TEST_DATA_DIR_VARIABLE))
    }
    #[cfg(not(debug_assertions))]
    {
        Ok(None)
    }
}

#[cfg(any(test, debug_assertions))]
fn override_from(value: Option<std::ffi::OsString>) -> Result<Option<TestDataDirs>, String> {
    let Some(value) = value.filter(|value| !value.is_empty()) else { return Ok(None) };
    let plain = !value.to_string_lossy().split(['\\', '/']).any(|part| part == "." || part == "..");
    let root = PathBuf::from(value);
    if !root.is_absolute() || !plain {
        return Err(format!("{TEST_DATA_DIR_VARIABLE} must be an absolute folder without . or .. parts."));
    }
    Ok(Some(TestDataDirs { app_data: root.join("app-data"), webview: root.join("webview") }))
}

/// The app-data folder: the debug override when set, otherwise Tauri's `app_data_dir`.
pub(crate) fn app_data_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<PathBuf, String> {
    resolve_app_data(test_override()?, || app.path().app_data_dir().map_err(|error| error.to_string()))
}

/// The local (not roaming) app-data folder, under the same debug override.
pub(crate) fn app_local_data_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<PathBuf, String> {
    resolve_app_data(test_override()?, || app.path().app_local_data_dir().map_err(|error| error.to_string()))
}

fn resolve_app_data(test_dirs: Option<TestDataDirs>, default: impl FnOnce() -> Result<PathBuf, String>) -> Result<PathBuf, String> {
    match test_dirs {
        Some(dirs) => Ok(dirs.app_data),
        None => default(),
    }
}

/// Stops Tauri creating the configured windows (it would give them the usual WebView2 folder), so that `create_windows`
/// can create them with another one: that of the debug override, or one for a copy beside a window that hangs.
pub(crate) fn defer_configured_windows(context: &mut tauri::Context<tauri::Wry>) {
    for window in context.config_mut().app.windows.iter_mut() {
        window.create = false;
    }
}

/// Creates the configured windows with their WebView2 profile in `folder`. A `private` one keeps nothing there.
pub(crate) fn create_windows(app: &tauri::App, folder: &Path, private: bool) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(folder)?;
    for config in app.config().app.windows.clone() {
        tauri::WebviewWindowBuilder::from_config(app.handle(), &config)?.data_directory(folder.to_path_buf()).incognito(private).build()?;
    }
    Ok(())
}

/// A WebView2 folder that no other running copy uses, for a copy that needs a browser process of its own.
pub(crate) struct OwnWebview { pub(crate) folder: PathBuf, _lock: std::fs::File }

const OWN_WEBVIEWS: usize = 8;

/// Takes the first free folder and empties it. The lock ends with the process. `None` when all are in use: the usual folder
/// is then better than no window.
#[cfg(windows)]
pub(crate) fn own_webview(root: &Path) -> Option<OwnWebview> {
    std::fs::create_dir_all(root).ok()?;
    let held = HeldFolder::take(root)?;
    (1..=OWN_WEBVIEWS).find_map(|number| take_empty(&held, number))
}

/// Removes what copies that have ended left behind. Folders in use stay, and so does everything under another name.
#[cfg(windows)]
pub(crate) fn remove_left_webviews(root: &Path) {
    let Some(held) = HeldFolder::take(root) else { return };
    for number in 1..=OWN_WEBVIEWS { if root.join(number.to_string()).symlink_metadata().is_ok() { take_empty(&held, number); } }
}

/// `None` when the folder is in use or is a link. A browser process that is still ending keeps its files, so it counts as in use.
/// The lock is taken before anything is removed and is held until the folder is gone, so a copy that starts meanwhile takes another.
#[cfg(windows)]
fn take_empty(held: &HeldFolder, number: usize) -> Option<OwnWebview> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let root = held.path;
    let lock_file = root.join(format!("{number}.lock"));
    let made = lock_file.symlink_metadata().is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    let _lock = std::fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(&lock_file).ok()?;
    // Checked again now that the lock is open. A lock file that this call made goes again.
    if !is_plain_folder(root) { drop(_lock); if made { let _ = std::fs::remove_file(&lock_file); } return None; }
    let folder = root.join(number.to_string());
    match folder.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        // Links inside the folder are removed, not followed.
        _ => { if !is_plain_folder(&folder) { return None; } std::fs::remove_dir_all(&folder).ok()?; }
    }
    Some(OwnWebview { folder, _lock })
}

/// The folder of the numbered folders, opened, checked and held: while this is open, Windows does not let it be renamed
/// or removed. `take_empty` checks it again once its lock is open.
#[cfg(windows)]
struct HeldFolder<'a> { path: &'a Path, _open: std::fs::File }

#[cfg(windows)]
impl<'a> HeldFolder<'a> {
    /// `None` when there is no folder at `path`, it is a link, or it cannot be held. The check is of what was opened.
    fn take(path: &'a Path) -> Option<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE};
        let open = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0).open(path).ok()?;
        is_plain(&open.metadata().ok()?).then_some(Self { path, _open: open })
    }
}

/// A folder that is there and is no link to another place.
#[cfg(windows)]
fn is_plain_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|data| is_plain(&data))
}

#[cfg(windows)]
fn is_plain(data: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    data.is_dir() && data.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
}

/// Where these folders are: beside the usual WebView2 folder, so that an uninstall that deletes the app data takes them too.
pub(crate) fn own_webview_root<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<PathBuf, String> {
    resolve_own_webview_root(test_override()?, || app.path().app_local_data_dir().map_err(|error| error.to_string()))
}

fn resolve_own_webview_root(test_dirs: Option<TestDataDirs>, default: impl FnOnce() -> Result<PathBuf, String>) -> Result<PathBuf, String> {
    Ok(match test_dirs { Some(dirs) => dirs.webview.with_file_name("webview-apart"), None => default()?.join("webview-apart") })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn override_exists_only_in_debug_builds() {
        assert_eq!(OVERRIDE_AVAILABLE, cfg!(debug_assertions));
        #[cfg(not(debug_assertions))]
        assert_eq!(test_override(), Ok(None));
    }

    #[test]
    fn unset_or_empty_override_keeps_the_default_folders() {
        assert_eq!(override_from(None), Ok(None));
        assert_eq!(override_from(Some(OsString::new())), Ok(None));
        let default = resolve_app_data(None, || Ok(PathBuf::from(r"C:\Users\someone\AppData\Roaming\local.pdfworkstation.desktop")));
        assert_eq!(default.unwrap(), Path::new(r"C:\Users\someone\AppData\Roaming\local.pdfworkstation.desktop"));
    }

    #[test]
    fn absolute_override_moves_app_data_and_webview_under_it() {
        let dirs = override_from(Some(OsString::from(r"E:\Coding Projects\PDF Workstation\tmp\run"))).unwrap().unwrap();
        assert_eq!(dirs.app_data, Path::new(r"E:\Coding Projects\PDF Workstation\tmp\run\app-data"));
        assert_eq!(dirs.webview, Path::new(r"E:\Coding Projects\PDF Workstation\tmp\run\webview"));
        let resolved = resolve_app_data(Some(dirs.clone()), || panic!("the default folder must not be consulted")).unwrap();
        assert_eq!(resolved, dirs.app_data);
    }

    #[cfg(windows)]
    #[test]
    fn copies_beside_each_other_get_different_empty_webview_folders() {
        let temp = tempfile::tempdir().unwrap();
        let root = resolve_own_webview_root(None, || Ok(temp.path().to_path_buf())).unwrap();
        assert_eq!(resolve_own_webview_root(Some(TestDataDirs { app_data: "E:\\run\\app-data".into(), webview: "E:\\run\\webview".into() }), || panic!()).unwrap(), Path::new("E:\\run\\webview-apart"));
        let first = own_webview(&root).unwrap();
        let second = own_webview(&root).unwrap();
        assert_eq!((&first.folder, &second.folder), (&root.join("1"), &root.join("2")));
        // The folder of a copy that ended is used again, without what it left.
        std::fs::create_dir_all(first.folder.join("old")).unwrap(); drop(first);
        let again = own_webview(&root).unwrap();
        assert!(again.folder == root.join("1") && !again.folder.exists());
        drop(again);
        // Files that are still in use stay, and the next free folder is taken.
        std::fs::create_dir_all(root.join("1")).unwrap();
        let held = std::os::windows::fs::OpenOptionsExt::share_mode(std::fs::OpenOptions::new().write(true).create(true), 0).open(root.join("1").join("held")).unwrap();
        assert_eq!(own_webview(&root).unwrap().folder, root.join("3"));
        drop(held);
        let all: Vec<_> = (0..OWN_WEBVIEWS - 1).map(|_| own_webview(&root).unwrap()).collect();
        assert!(own_webview(&root).is_none(), "{}", all.len());
    }

    #[cfg(windows)]
    #[test]
    fn left_webview_folders_are_removed_but_not_those_in_use_nor_through_links() {
        fn link(at: &Path, to: &Path) { assert!(crate::child_job::test_output(std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).args([at, to])).unwrap().status.success()); }
        let temp = tempfile::tempdir().unwrap();
        let (root, outside) = (temp.path().join("webview-apart"), temp.path().join("outside"));
        remove_left_webviews(&root);
        assert!(!root.exists(), "a normal start makes nothing");
        std::fs::create_dir_all(&outside).unwrap(); std::fs::write(outside.join("keep"), b"x").unwrap();
        let used = own_webview(&root).unwrap();
        for name in ["1", "2", "9", "other"] { std::fs::create_dir_all(root.join(name).join("deep")).unwrap(); }
        link(&root.join("2").join("inside"), &outside); link(&root.join("3"), &outside);
        remove_left_webviews(&root);
        assert!(!root.join("2").exists() && outside.join("keep").exists());
        for name in ["1", "3", "9", "other"] { assert!(root.join(name).exists(), "{name}"); }
        // A link is not used either.
        assert_eq!(own_webview(&root).unwrap().folder, root.join("2"));
        drop(used); remove_left_webviews(&root);
        assert!(!root.join("1").exists());
        // The whole place is a link.
        let elsewhere = temp.path().join("link"); link(&elsewhere, &outside); std::fs::create_dir(outside.join("1")).unwrap();
        remove_left_webviews(&elsewhere);
        assert!(own_webview(&elsewhere).is_none() && outside.join("1").exists() && !outside.join("1.lock").exists());
        for made in [root.join("3"), elsewhere] { std::fs::remove_dir(made).unwrap(); }
    }

    #[cfg(windows)]
    #[test]
    fn checked_webview_place_cannot_be_swapped_while_it_is_used() {
        let temp = tempfile::tempdir().unwrap();
        let (root, away) = (temp.path().join("webview-apart"), temp.path().join("away"));
        assert!(HeldFolder::take(&root).is_none());
        std::fs::create_dir(&root).unwrap();
        let held = HeldFolder::take(&root).unwrap();
        assert!(std::fs::rename(&root, &away).is_err() && std::fs::remove_dir(&root).is_err());
        // What is inside is still made and emptied.
        std::fs::create_dir_all(root.join("1").join("old")).unwrap();
        let taken = take_empty(&held, 1).unwrap();
        assert!(!taken.folder.exists());
        drop((taken, held));
        std::fs::rename(&root, &away).unwrap();
        assert!(crate::child_job::test_output(std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).args([&root, &away])).unwrap().status.success());
        assert!(HeldFolder::take(&root).is_none());
        std::fs::remove_dir(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn held_webview_place_is_checked_again_once_locked() {
        let temp = tempfile::tempdir().unwrap();
        let (root, outside) = (temp.path().join("webview-apart"), temp.path().join("outside"));
        for name in ["1", "2"] { std::fs::create_dir_all(outside.join(name)).unwrap(); }
        std::fs::write(outside.join("2.lock"), b"").unwrap();
        assert!(crate::child_job::test_output(std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).args([&root, &outside])).unwrap().status.success());
        // As if the folder had become a link after it was checked and held.
        let held = HeldFolder { path: &root, _open: std::fs::File::open(outside.join("2.lock")).unwrap() };
        for number in [1, 2] { assert!(take_empty(&held, number).is_none()); }
        assert!(outside.join("1").exists() && outside.join("2").exists());
        assert!(!outside.join("1.lock").exists() && outside.join("2.lock").exists(), "only a lock file made here is removed");
        std::fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn relative_or_dotted_override_is_refused_not_ignored() {
        for value in ["relative", r"\rooted-no-drive", r"E:\tmp\..\escape", r"E:\tmp\.\here", "C:drive-relative"] {
            let error = override_from(Some(OsString::from(value))).unwrap_err();
            assert!(error.contains(TEST_DATA_DIR_VARIABLE), "{value}: {error}");
        }
    }
}
