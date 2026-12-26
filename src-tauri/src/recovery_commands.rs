use serde::Serialize;
use std::{path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}};
use tauri::{Manager, State};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryCheckpointReceipt { document_id: u64, revision: u64, current_page: u32 }

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryDiscardReceipt { document_id: u64, revision: u64 }

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum MutationCommandError {
    Message(String),
    RecoveryCommitted { code: &'static str, #[serde(rename = "documentId")] document_id: u64, #[serde(rename = "requestedRevision")] requested_revision: u64, #[serde(rename = "committedRevision")] committed_revision: u64 },
}

impl From<String> for MutationCommandError {
    fn from(message: String) -> Self {
        let mut parts = message.split(':');
        if parts.next() == Some("RECOVERY_COMMITTED_REOPEN_REQUIRED") {
            if let (Some(id), Some(requested), Some(committed), None) = (parts.next(), parts.next(), parts.next(), parts.next()) {
                if let (Ok(document_id), Ok(requested_revision), Ok(committed_revision)) = (id.parse(), requested.parse(), committed.parse()) {
                    return Self::RecoveryCommitted { code: "recoveryCommittedReopenRequired", document_id, requested_revision, committed_revision };
                }
            }
        }
        Self::Message(message)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryRestoreResult { document: crate::service::DocumentInfo, current_page: u32 }

#[derive(Default)]
pub(crate) struct RecoveryCommands { restore_active: AtomicBool }

struct RestoreAttempt<'a> { commands: &'a RecoveryCommands }

impl RecoveryCommands {
    fn begin_restore(&self) -> Result<RestoreAttempt<'_>, String> {
        self.restore_active.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Finish the current recovery restore first.".to_owned())?;
        Ok(RestoreAttempt { commands: self })
    }
}

impl Drop for RestoreAttempt<'_> {
    fn drop(&mut self) { self.commands.restore_active.store(false, Ordering::Release); }
}

fn recovery_root(app_data: &Path) -> Result<PathBuf, String> {
    if !app_data.is_absolute() { return Err("The recovery folder is unavailable.".into()); }
    let root = app_data.join("recovery");
    std::fs::create_dir_all(&root).map_err(|_| "The recovery folder is unavailable.".to_owned())?;
    Ok(root)
}

#[tauri::command]
pub(crate) async fn checkpoint_recovery(app: tauri::AppHandle, service: State<'_, crate::service::PdfService>, id: u64, revision: u64, current_page: u32) -> Result<RecoveryCheckpointReceipt, MutationCommandError> {
    let app_data = crate::data_dirs::app_data_dir(&app).map_err(|_| MutationCommandError::from("The recovery folder is unavailable.".to_owned()))?;
    let root = recovery_root(&app_data).map_err(MutationCommandError::from)?;
    service.checkpoint_recovery(root, id, revision, current_page).await.map_err(MutationCommandError::from)?;
    Ok(RecoveryCheckpointReceipt { document_id: id, revision, current_page })
}

const NO_STORED_EDITS: &str = "No unsaved edits are available to restore for this PDF. Edits are not restored to a file that changed after they were made.";

/// A chosen PDF with nothing to restore is said, unlike a cancelled file dialog.
fn restore_outcome<T>(found: Option<T>) -> Result<Option<T>, String> {
    if found.is_some() { Ok(found) } else { Err(NO_STORED_EDITS.into()) }
}

#[tauri::command]
pub(crate) async fn restore_recovery(app: tauri::AppHandle, service: State<'_, crate::service::PdfService>, commands: State<'_, RecoveryCommands>) -> Result<Option<RecoveryRestoreResult>, String> {
    let _attempt = commands.begin_restore()?;
    let root = recovery_root(&crate::data_dirs::app_data_dir(&app).map_err(|_| "The recovery folder is unavailable.")?)?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Restore unsaved PDF edits").add_filter("PDF documents", &["pdf"]).pick_file()).await.map_err(|error| error.to_string())?;
    let Some(path) = path else { return Ok(None); };
    let path = crate::open_path::gate_open_path_from(path, crate::open_path::OpenOrigin::UserChosen).await?;
    restore_outcome(service.restore_recovery(root, path).await?).map(|result| result.map(|recovered| RecoveryRestoreResult { document: recovered.document, current_page: recovered.current_page }))
}

#[tauri::command]
pub(crate) async fn keep_recovered_edits(service: State<'_, crate::service::PdfService>, id: u64, revision: u64) -> Result<RecoveryRestoreResult, String> {
    service.keep_recovered_edits(id, revision).await.map(|recovered| RecoveryRestoreResult { document: recovered.document, current_page: recovered.current_page })
}

#[tauri::command]
pub(crate) async fn open_original(service: State<'_, crate::service::PdfService>, id: u64, revision: u64) -> Result<crate::service::DocumentInfo, MutationCommandError> {
    service.open_original(id, revision).await.map_err(MutationCommandError::from)
}

#[tauri::command]
pub(crate) async fn discard_recovery(service: State<'_, crate::service::PdfService>, id: u64, revision: u64) -> Result<RecoveryDiscardReceipt, MutationCommandError> {
    service.discard_recovery(id, revision).await.map_err(MutationCommandError::from)?;
    Ok(RecoveryDiscardReceipt { document_id: id, revision })
}

/// Joshua 2026-12-06, item 169 e: moves this PDF's unusable crash-recovery data to the quarantine folder, after the
/// app has asked the user to confirm. Never deletes. Returns the ids of every open tab it unblocked.
#[tauri::command]
pub(crate) async fn set_aside_recovery(service: State<'_, crate::service::PdfService>, id: u64) -> Result<Vec<u64>, String> {
    service.set_aside_recovery(id).await
}

/// Joshua 2026-12-06, item 169 f: reveals the quarantine folder in File Explorer, selected inside the recovery folder
/// so any other data counted against the storage limit is in view too. Reveal only: nothing is created, moved or
/// deleted, and no process is started by the app (the shell opens the window).
#[tauri::command]
pub(crate) async fn show_quarantine_folder(app: tauri::AppHandle) -> Result<(), String> {
    let root = recovery_root(&crate::data_dirs::app_data_dir(&app).map_err(|_| "The recovery folder is unavailable.")?)?;
    let target = reveal_target(&root)?;
    tauri::async_runtime::spawn_blocking(move || reveal_in_explorer(&target)).await.map_err(|error| error.to_string())?
}

/// The item to select: the quarantine folder when it exists, otherwise the recovery folder itself. A link, junction
/// or file in either place is refused rather than followed.
fn reveal_target(root: &Path) -> Result<PathBuf, String> {
    const REPARSE_POINT: u32 = 0x400;
    #[cfg(windows)]
    use std::os::windows::fs::MetadataExt;
    let plain_directory = |path: &Path| std::fs::symlink_metadata(path).map(|metadata| {
        #[cfg(windows)]
        let reparse = metadata.file_attributes() & REPARSE_POINT != 0;
        #[cfg(not(windows))]
        let reparse = { let _ = REPARSE_POINT; metadata.file_type().is_symlink() };
        metadata.is_dir() && !reparse
    });
    if !matches!(plain_directory(root), Ok(true)) { return Err("The recovery folder is unsafe, so it was not shown.".into()); }
    let quarantine = root.join(crate::recovery_store::QUARANTINE_DIR);
    match plain_directory(&quarantine) {
        Ok(true) => Ok(quarantine),
        Ok(false) => Err("The quarantine folder is unsafe, so it was not shown.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(root.to_path_buf()),
        Err(_) => Err("The quarantine folder is unavailable.".into()),
    }
}

#[cfg(windows)]
fn reveal_in_explorer(target: &Path) -> Result<(), String> {
    use windows::{core::HSTRING, Win32::{System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED}, UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems}}};
    let initialised = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let item = unsafe { ILCreateFromPathW(&HSTRING::from(target.as_os_str())) };
    let result = if item.is_null() { Err("The quarantine folder could not be shown.".to_owned()) } else {
        // With no child items, the shell opens the item's parent folder with the item selected.
        let shown = unsafe { SHOpenFolderAndSelectItems(item, None, 0) };
        unsafe { ILFree(Some(item)) };
        shown.map_err(|_| "The quarantine folder could not be shown.".to_owned())
    };
    if initialised { unsafe { CoUninitialize() } }
    result
}

#[cfg(not(windows))]
fn reveal_in_explorer(_target: &Path) -> Result<(), String> { Err("Showing folders is only available on Windows.".into()) }

#[cfg(test)]
mod tests {
    use super::*;

    /// The app shows Show quarantine folder next to an error that holds the storage notice, so its copy must be
    /// the same text as the worker's.
    #[test]
    fn frontend_storage_notice_matches_the_worker() {
        let frontend = include_str!("../../src/recoveryNotices.ts");
        assert!(frontend.contains(&format!("'{}'", crate::recovery_store::STORAGE_BLOCKED_NOTICE.replace('\'', "\\'"))), "src/recoveryNotices.ts must repeat STORAGE_BLOCKED_NOTICE");
        assert!(frontend.contains(&format!("'{}'", crate::recovery_store::STORAGE_LIMIT_MESSAGE)), "src/recoveryNotices.ts must repeat STORAGE_LIMIT_MESSAGE");
        for notice in [crate::recovery_store::NEWER_RECORD_NOTICE, crate::recovery_store::DAMAGED_RECORD_NOTICE, crate::recovery_store::UNRESTORABLE_RECORD_NOTICE, crate::recovery_store::UNLISTED_RECORD_NOTICE, crate::recovery_store::STORAGE_BLOCKED_NOTICE, crate::recovery_store::STORAGE_LIMIT_MESSAGE] {
            assert!(!notice.to_ascii_lowercase().contains("contact support"), "{notice}");
        }
    }

    #[test]
    fn reveal_selects_the_quarantine_folder_only_when_it_is_a_plain_folder() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("recovery");
        assert!(reveal_target(&root).unwrap_err().contains("unsafe"), "a missing recovery folder is not shown");
        std::fs::create_dir(&root).unwrap();
        assert_eq!(reveal_target(&root).unwrap(), root, "no quarantine yet: the recovery folder itself");
        let quarantine = root.join(crate::recovery_store::QUARANTINE_DIR);
        std::fs::write(&quarantine, b"not a folder").unwrap();
        assert!(reveal_target(&root).unwrap_err().contains("unsafe"));
        std::fs::remove_file(&quarantine).unwrap();
        std::fs::create_dir(&quarantine).unwrap();
        assert_eq!(reveal_target(&root).unwrap(), quarantine);
        assert!(quarantine.is_dir() && std::fs::read_dir(&quarantine).unwrap().next().is_none(), "nothing is created or removed");
    }

    #[test]
    fn checkpoint_receipt_is_exact_and_contains_no_storage_identity() {
        let value = serde_json::to_value(RecoveryCheckpointReceipt { document_id: 4, revision: 7, current_page: 2 }).unwrap();
        assert_eq!(value, serde_json::json!({ "documentId": 4, "revision": 7, "currentPage": 2 }));
    }

    #[test]
    fn a_restore_that_finds_nothing_says_so() {
        assert_eq!(restore_outcome(Some(1)), Ok(Some(1)));
        assert_eq!(restore_outcome(None::<u8>), Err("No unsaved edits are available to restore for this PDF. Edits are not restored to a file that changed after they were made.".into()));
    }

    #[test]
    fn discard_receipt_is_exact_and_contains_no_storage_identity() {
        let value = serde_json::to_value(RecoveryDiscardReceipt { document_id: 4, revision: 7 }).unwrap();
        assert_eq!(value, serde_json::json!({ "documentId": 4, "revision": 7 }));
    }

    #[test]
    fn committed_recovery_error_is_a_strict_typed_boundary() {
        let value = serde_json::to_value(MutationCommandError::from("RECOVERY_COMMITTED_REOPEN_REQUIRED:4:7:8".to_owned())).unwrap();
        assert_eq!(value, serde_json::json!({ "code": "recoveryCommittedReopenRequired", "documentId": 4, "requestedRevision": 7, "committedRevision": 8 }));
        assert_eq!(serde_json::to_value(MutationCommandError::from("RECOVERY_COMMITTED_REOPEN_REQUIRED:4:7:8:extra".to_owned())).unwrap(), serde_json::json!("RECOVERY_COMMITTED_REOPEN_REQUIRED:4:7:8:extra"));
    }

    #[test]
    fn recovery_root_is_app_owned_absolute_and_created() {
        let parent = tempfile::tempdir().unwrap();
        let root = recovery_root(parent.path()).unwrap();
        assert_eq!(root, parent.path().join("recovery"));
        assert!(root.is_dir());
        assert!(recovery_root(Path::new("relative")).unwrap_err().contains("unavailable"));
    }

    /// SM7 J1: the journal restates the editing model's limits (it is also compiled alone), so they must be the
    /// same numbers. The model must refuse first; the journal refusing an edit the model allowed is a defect.
    #[test]
    fn journal_budget_equals_the_editing_model() {
        use crate::{annotation_model as model, annotation_shapes as shapes, recovery_journal as journal};
        // The journal's 1,000 counts notes, highlights, drawings, shapes and text boxes together. The model's MAX_NOTES counts
        // notes, highlights and drawings (P2-7b, SM7 B2); shapes join it when S3 puts them in the edit plan.
        assert_eq!(journal::MAX_APP_OBJECTS, model::MAX_NOTES);
        assert_eq!(journal::MAX_DRAWING_STROKES, model::MAX_INK_STROKES);
        assert_eq!(journal::MAX_DRAWING_POINTS, model::MAX_INK_POINTS);
        assert_eq!(journal::MAX_COORDINATE, model::MAX_INK_COORDINATE);
        assert_eq!(journal::MAX_WIDTH, model::MAX_INK_WIDTH);
        assert_eq!(journal::MIN_DRAWING_WIDTH, model::MIN_APP_INK_WIDTH);
        assert_eq!(journal::MAX_SHAPE_VERTICES, shapes::MAX_SHAPE_VERTICES);
        assert_eq!(journal::MAX_DASH_ENTRIES, shapes::MAX_DASH_ENTRIES);
        assert_eq!(journal::MAX_DASH_VALUE, shapes::MAX_DASH_VALUE);
        assert_eq!(journal::MAX_COORDINATE, shapes::MAX_SHAPE_COORDINATE);
        assert_eq!(journal::MAX_WIDTH, shapes::MAX_SHAPE_WIDTH);
        // Version 5 (SM7 W17): text boxes.
        use crate::annotation_freetext as freetext;
        assert_eq!(journal::MAX_BOX_CHARS, freetext::MAX_FREETEXT_CHARS);
        assert_eq!((journal::MIN_TEXT_SIZE, journal::MAX_TEXT_SIZE), (freetext::MIN_FREETEXT_SIZE, freetext::MAX_FREETEXT_SIZE));
        assert_eq!(journal::MAX_COORDINATE, freetext::MAX_FREETEXT_COORDINATE);
        assert_eq!((journal::MAX_TEXT_BYTES, journal::MAX_TOTAL_TEXT_BYTES), (model::MAX_TEXT_BYTES, model::MAX_TOTAL_BYTES));
    }

    /// SM7 B7: version 7's limits are the editors', and its text rules accept exactly what the editors keep.
    #[test]
    fn journal_bookmark_and_label_limits_equal_the_editors() {
        use crate::{outline_edit as outline, page_label_edit as labels, page_labels, recovery_journal as journal};
        assert_eq!((journal::MAX_BOOKMARKS, journal::MAX_BOOKMARK_DEPTH), (outline::MAX_ENTRIES, outline::MAX_DEPTH));
        assert_eq!((journal::MAX_BOOKMARK_TITLE, journal::MAX_BOOKMARK_TITLE_BYTES), (outline::MAX_TITLE_CHARS, outline::MAX_TOTAL_TITLE_BYTES));
        assert_eq!((journal::MAX_LABEL_RANGES, journal::MAX_LABEL_PREFIX), (page_labels::MAX_RANGES, page_labels::MAX_PREFIX_BYTES));
        assert_eq!((journal::MAX_LABEL_PREFIX_BYTES, journal::MAX_LABEL_FIRST), (page_labels::MAX_OUTPUT_BYTES, labels::MAX_FIRST));
        let texts = ["", " ", "a", " a", "a ", "\"\\", "caf\u{e9}", "\u{3000}a", "\u{1f4c4}"].map(String::from).into_iter()
            .chain((0..=0x3000u32).chain([0xfeff, 0xe000]).filter_map(char::from_u32).map(|c| format!("a{c}b")))
            .chain([255, 256, 512, 513].into_iter().flat_map(|count| ["x", "\u{e9}", "\u{1f4c4}"].map(|c| c.repeat(count))));
        for text in texts {
            assert_eq!(journal::valid_title(&text), outline::clean_title(&text).is_ok_and(|kept| kept == text), "title {text:?}");
            assert_eq!(journal::valid_prefix(&text), labels::clean_prefix(&text).is_ok(), "prefix {text:?}");
        }
    }

    /// SM7 J1, the shared per-document point budget: the model's cap on drawing points plus shape vertices is the
    /// journal's 2,097,152 per record (Joshua item 169a). Since S3 (P2-10 8b) the plan's 4,096 shape patches are the
    /// journal's 4,096 too.
    #[test]
    fn model_document_point_cap_fits_the_journal_record() {
        assert!(crate::annotation_model::MAX_INK_DOCUMENT_POINTS <= crate::recovery_journal::MAX_RECORD_POINTS);
        assert_eq!(crate::annotation_model::MAX_INK_DOCUMENT_POINTS, 2_097_152);
        assert_eq!(crate::annotation_shape_plan::MAX_SHAPE_PATCHES, crate::recovery_journal::MAX_PATCHES);
    }

    #[test]
    fn restore_attempt_is_single_flight_and_drop_releases_it() {
        let commands = RecoveryCommands::default();
        let attempt = commands.begin_restore().unwrap();
        assert!(commands.begin_restore().err().unwrap().contains("current"));
        drop(attempt);
        drop(commands.begin_restore().unwrap());
        assert!(commands.begin_restore().is_ok());
    }
}
