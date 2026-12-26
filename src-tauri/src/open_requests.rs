//! PDFs that Windows asked the app to open: by double-click, "Open with" or a start with a path (SM7, `O-` conditions).
//! They wait here, in Rust. The page can ask what waits, open one by its number and cancel; it can add nothing and
//! cannot name a path.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use crate::open_path::OpenOrigin;
use crate::service::{OpenResult, PdfService};

pub(crate) const MAX_WAITING: usize = 32;
pub(crate) const MAX_PATH_UNITS: usize = 32_767;
/// How many refused names are kept for the message; the rest are only counted.
const MAX_REFUSED_NAMES: usize = 32;
const MAX_SHOWN_NAME: usize = 120;

/// What a start asked for: PDFs to open, and the names of files that were refused.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct FileArguments { pub(crate) files: Vec<PathBuf>, pub(crate) refused: Vec<String> }

fn shown_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let mut shown: String = name.chars().filter(|c| !c.is_control()).take(MAX_SHOWN_NAME).collect();
    if name.chars().count() > MAX_SHOWN_NAME { shown.push('…'); }
    shown
}

fn units(path: &Path) -> usize {
    #[cfg(windows)]
    { std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).count() }
    #[cfg(not(windows))]
    { path.as_os_str().len() }
}

/// Only whole paths that end in `.pdf`. Options are ignored: there are no commands. Everything else is named as refused.
/// Looks at the text only; the file is first touched when its turn comes.
pub(crate) fn file_arguments(arguments: impl IntoIterator<Item = OsString>) -> FileArguments {
    let mut found = FileArguments::default();
    for argument in arguments {
        let text = argument.to_string_lossy();
        if text.is_empty() || text.starts_with('-') || text.starts_with('/') && !text.starts_with("//") { continue; }
        drop(text);
        let path = PathBuf::from(argument);
        if is_whole_pdf_path(&path) { found.files.push(path); } else { found.refused.push(shown_name(&path)); }
    }
    found
}

pub(crate) fn is_whole_pdf_path(path: &Path) -> bool {
    path.is_absolute() && units(path) <= MAX_PATH_UNITS && path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

#[derive(Clone)]
struct Waiting { id: u64, path: PathBuf, identity: Option<crate::start_win::FileIdentity> }

#[derive(Default)]
struct Requests { next: u64, waiting: VecDeque<Waiting>, refused: Vec<String>, too_many: Vec<String>, unnamed: usize, closing: bool, gone: bool, listed: bool }

const STARTING: std::time::Duration = std::time::Duration::from_secs(60);

impl Requests {
    fn add(&mut self, arguments: FileArguments) {
        for path in arguments.files {
            if self.waiting.iter().any(|waiting| waiting.path == path) { continue; }
            if self.waiting.len() < MAX_WAITING { self.next += 1; let id = self.next; self.waiting.push_back(Waiting { id, path, identity: None }); }
            else if self.too_many.len() < MAX_REFUSED_NAMES { self.too_many.push(shown_name(&path)); }
            else { self.unnamed += 1; }
        }
        for name in arguments.refused { if self.refused.len() < MAX_REFUSED_NAMES { self.refused.push(name); } else { self.unnamed += 1; } }
    }
}

#[derive(Default)]
pub(crate) struct OpenRequests(Mutex<Requests>);

#[derive(Debug, Serialize, PartialEq, Eq)]
pub(crate) struct WaitingFile { id: u64, name: String }
/// `refused` and `too_many` are handed out once.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaitingFiles { files: Vec<WaitingFile>, refused: Vec<String>, too_many: Vec<String>, unnamed: usize }
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum CheckedFile { Gone, Ready, Open { document: u64 } }

/// A new tab, or the one that shows the file already.
#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum OpenedFile { New(OpenResult), Shown(CheckedFile) }

impl OpenRequests {
    fn lock(&self) -> MutexGuard<'_, Requests> { self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) }

    pub(crate) fn add(&self, arguments: FileArguments) { self.lock().add(arguments); }
    /// Whether a later start can rely on this window: its thread answers (SM7 O-31), or the app is still starting. A start keeps
    /// that thread busy at times, so until the page has asked for the files it is not asked. A page that has not asked within a
    /// minute may never come, and the thread would answer all the same: then the later start opens its files itself.
    pub(crate) fn usable(&self, running: std::time::Duration, responds: impl FnOnce() -> bool) -> bool {
        if self.lock().listed { responds() } else { running < STARTING }
    }
    /// The files of a later start. False once the app has decided to close or to update: that start then opens them itself (SM7 O-8).
    pub(crate) fn take_over(&self, files: Vec<PathBuf>) -> bool {
        let mut requests = self.lock();
        if requests.closing { return false; }
        requests.add(FileArguments { files, refused: Vec::new() });
        true
    }
    /// Takes no more files, unless one waits that is not among `known`: the user was not asked about that one.
    pub(crate) fn stop(&self, known: &[u64]) -> bool {
        let mut requests = self.lock();
        if requests.waiting.iter().any(|waiting| !known.contains(&waiting.id)) { return false; }
        requests.closing = true;
        true
    }
    /// The window is gone.
    pub(crate) fn close(&self) { let mut requests = self.lock(); requests.closing = true; requests.gone = true; }
    /// A window that is gone does not answer either, but it does not hang.
    pub(crate) fn gone(&self) -> bool { self.lock().gone }
    pub(crate) fn resume(&self) { self.lock().closing = false; }
    fn list(&self) -> WaitingFiles {
        let mut requests = self.lock();
        requests.listed = true;
        let (refused, too_many, unnamed) = (std::mem::take(&mut requests.refused), std::mem::take(&mut requests.too_many), std::mem::take(&mut requests.unnamed));
        WaitingFiles { files: requests.waiting.iter().map(|waiting| WaitingFile { id: waiting.id, name: shown_name(&waiting.path) }).collect(), refused, too_many, unnamed }
    }
    fn path(&self, id: u64) -> Option<PathBuf> { self.lock().waiting.iter().find(|waiting| waiting.id == id).map(|waiting| waiting.path.clone()) }
    fn take(&self, id: u64) -> Option<Waiting> {
        let mut requests = self.lock();
        let index = requests.waiting.iter().position(|waiting| waiting.id == id)?;
        requests.waiting.remove(index)
    }
    fn cancel(&self, ids: &[u64]) { self.lock().waiting.retain(|waiting| !ids.contains(&waiting.id)); }

    /// The first time the file or its server is touched. Off the window's thread, so a slow server holds up nothing else.
    async fn check(&self, service: &PdfService, id: u64) -> Result<CheckedFile, String> {
        let Some(path) = self.path(id) else { return Ok(CheckedFile::Gone) };
        let path = match crate::open_path::gate_open_path_from(path, OpenOrigin::Windows).await {
            Ok(path) => path,
            Err(error) => { return if self.take(id).is_some() { Err(error) } else { Ok(CheckedFile::Gone) }; }
        };
        #[cfg(windows)]
        let identity = { let path = path.clone(); tauri::async_runtime::spawn_blocking(move || crate::start_win::file_identity(&path)).await.map_err(|error| error.to_string())? };
        #[cfg(not(windows))]
        let identity = None;
        let open = service.find_open(path, identity).await?;
        match self.lock().waiting.iter_mut().find(|waiting| waiting.id == id) { Some(waiting) => waiting.identity = identity, None => return Ok(CheckedFile::Gone) }
        Ok(open.map_or(CheckedFile::Ready, |document| CheckedFile::Open { document }))
    }
    /// The check can be long ago: the file may have been opened since, also by the user. So it is compared once more, in the worker.
    async fn open(&self, service: &PdfService, id: u64) -> Result<Option<OpenedFile>, String> {
        let Some(Waiting { path, identity, .. }) = self.take(id) else { return Ok(None) };
        Ok(Some(match service.begin_open_once(path, identity, OpenOrigin::Windows).await? { Ok(result) => OpenedFile::New(result), Err(document) => OpenedFile::Shown(CheckedFile::Open { document }) }))
    }
}

/// Shows the window and tells the page to look. The event carries nothing.
pub(crate) fn come_forward(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") { let _ = window.unminimize(); let _ = window.show(); let _ = window.set_focus(); }
    let _ = app.emit("files-from-windows", ());
}

#[tauri::command]
pub(crate) fn waiting_files(requests: State<'_, Arc<OpenRequests>>) -> WaitingFiles { requests.list() }
#[tauri::command]
pub(crate) async fn check_waiting_file(service: State<'_, PdfService>, requests: State<'_, Arc<OpenRequests>>, id: u64) -> Result<CheckedFile, String> { requests.check(&service, id).await }
#[tauri::command]
pub(crate) async fn open_waiting_file(service: State<'_, PdfService>, requests: State<'_, Arc<OpenRequests>>, id: u64) -> Result<Option<OpenedFile>, String> { requests.open(&service, id).await }
#[tauri::command]
pub(crate) fn cancel_waiting_files(requests: State<'_, Arc<OpenRequests>>, ids: Vec<u64>) { requests.cancel(&ids); }

/// Before the window closes. False when a file came that the page did not know of.
#[tauri::command]
pub(crate) fn stop_taking_files(requests: State<'_, Arc<OpenRequests>>, known: Vec<u64>) -> bool { requests.stop(&known) }
#[tauri::command]
pub(crate) fn take_files_again(requests: State<'_, Arc<OpenRequests>>) { requests.resume(); }

#[cfg(test)]
#[path = "open_requests_tests.rs"]
mod tests;
