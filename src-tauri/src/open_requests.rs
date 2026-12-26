//! PDFs that Windows asked the app to open: by double-click, "Open with" or a start with a path (SM7, `O-` conditions).
//! They wait here, in Rust. The page can ask what waits, open one by its number and cancel; it can add nothing and
//! cannot name a path.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use serde::Serialize;
use tauri::State;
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
struct Waiting { id: u64, path: PathBuf }

#[derive(Default)]
struct Requests { next: u64, waiting: VecDeque<Waiting>, refused: Vec<String>, too_many: Vec<String>, unnamed: usize }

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

impl OpenRequests {
    fn lock(&self) -> MutexGuard<'_, Requests> { self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) }

    pub(crate) fn add(&self, arguments: FileArguments) {
        let mut requests = self.lock();
        for path in arguments.files {
            if requests.waiting.iter().any(|waiting| waiting.path == path) { continue; }
            if requests.waiting.len() < MAX_WAITING { requests.next += 1; let id = requests.next; requests.waiting.push_back(Waiting { id, path }); }
            else if requests.too_many.len() < MAX_REFUSED_NAMES { requests.too_many.push(shown_name(&path)); }
            else { requests.unnamed += 1; }
        }
        for name in arguments.refused { if requests.refused.len() < MAX_REFUSED_NAMES { requests.refused.push(name); } else { requests.unnamed += 1; } }
    }
    fn list(&self) -> WaitingFiles {
        let mut requests = self.lock();
        let (refused, too_many, unnamed) = (std::mem::take(&mut requests.refused), std::mem::take(&mut requests.too_many), std::mem::take(&mut requests.unnamed));
        WaitingFiles { files: requests.waiting.iter().map(|waiting| WaitingFile { id: waiting.id, name: shown_name(&waiting.path) }).collect(), refused, too_many, unnamed }
    }
    fn path(&self, id: u64) -> Option<PathBuf> { self.lock().waiting.iter().find(|waiting| waiting.id == id).map(|waiting| waiting.path.clone()) }
    fn take(&self, id: u64) -> Option<PathBuf> {
        let mut requests = self.lock();
        let index = requests.waiting.iter().position(|waiting| waiting.id == id)?;
        requests.waiting.remove(index).map(|waiting| waiting.path)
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
        if self.path(id).is_none() { return Ok(CheckedFile::Gone); }
        Ok(open.map_or(CheckedFile::Ready, |document| CheckedFile::Open { document }))
    }
    async fn open(&self, service: &PdfService, id: u64) -> Result<Option<OpenResult>, String> {
        match self.take(id) { Some(path) => service.begin_open_from(path, OpenOrigin::Windows).await.map(Some), None => Ok(None) }
    }
}

#[tauri::command]
pub(crate) fn waiting_files(requests: State<'_, OpenRequests>) -> WaitingFiles { requests.list() }
#[tauri::command]
pub(crate) async fn check_waiting_file(service: State<'_, PdfService>, requests: State<'_, OpenRequests>, id: u64) -> Result<CheckedFile, String> { requests.check(&service, id).await }
#[tauri::command]
pub(crate) async fn open_waiting_file(service: State<'_, PdfService>, requests: State<'_, OpenRequests>, id: u64) -> Result<Option<OpenResult>, String> { requests.open(&service, id).await }
#[tauri::command]
pub(crate) fn cancel_waiting_files(requests: State<'_, OpenRequests>, ids: Vec<u64>) { requests.cancel(&ids); }

#[cfg(test)]
#[path = "open_requests_tests.rs"]
mod tests;
