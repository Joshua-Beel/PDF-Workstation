#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod service;
mod pdf_engine;
#[cfg(test)]
mod test_cpu;
mod pdf_helper;
mod open_path;
mod open_requests;
#[cfg(windows)]
mod hand_over;
#[cfg(windows)]
mod start_win;
mod no_autofill;
mod open_limits;
mod load_budget;
#[cfg(test)]
mod load_budget_tests;
mod pdf_load;
mod object_numbers;
mod structure_guard;
#[cfg(test)]
mod object_numbers_tests;
mod xref_resolve;
mod faithful_load;
mod owner_unlock;
mod editor;
mod signed_guard;
mod form_shell;
mod fill_items;
mod fill_content;
mod fill_write;
mod fill_journal;
mod fill_input;
mod signature_picture;
#[cfg(test)]
mod fill_journal_tests;
#[cfg(test)]
mod fill_tests;
#[cfg(test)]
mod fill_cache_tests;
#[cfg(test)]
mod fill_speed_tests;
mod printing;
mod print_commands;
mod document_properties;
mod text_geometry;
mod text_edit;
mod text_edit_commands;
mod split;
mod combine;
mod copying;
mod compare;
mod compare_diff;
mod annotations;
mod attachments;
mod annotation_model;
mod annotation_write;
mod annotation_patch;
mod annotation_shapes;
mod annotation_shape_owned;
mod annotation_shape_patch;
mod annotation_shape_survey;
mod annotation_shape_plan;
mod annotation_freetext;
mod annotation_freetext_owned;
mod annotation_freetext_patch;
mod annotation_freetext_plan;
mod annotation_font_metrics;
mod annotation_rich_text;
mod comments;
mod drawing_input;
mod shape_input;
mod freetext_input;
mod annotation_drawing_owned;
mod forms;
mod page_labels;
mod page_label_edit;
mod bookmark_destinations;
mod outline_edit;
mod named_dests;
mod image_pdf;
#[cfg(windows)]
mod image_edit;
#[cfg(windows)]
mod image_pdf_commands;
#[cfg(windows)]
mod image_edit_commands;
mod page_image;
mod recovery_absence;
mod recovery_lists;
mod recovery_journal;
mod recovery_store;
mod recovery_commands;
mod recovery_owner;
mod released_notes;
#[cfg(test)]
#[allow(dead_code)]
mod sanitization;
mod raster_redaction;
mod redaction_job;
mod redaction_text;
mod redaction_verify;
#[cfg(windows)]
mod searchable_ocr;
#[cfg(windows)]
mod searchable_pdf;
#[cfg(windows)]
mod searchable_ocr_job;
mod data_dirs;
#[cfg(windows)]
mod searchable_pdf_stream;
// Make Searchable PDF on the original pages: built in slices, not reachable from the app yet.
#[cfg(windows)]
#[allow(dead_code)]
mod searchable_layer;
#[cfg(windows)]
#[allow(dead_code)]
mod searchable_append;
#[cfg(windows)]
#[allow(dead_code)]
mod searchable_append_check;
#[cfg(windows)]
#[allow(dead_code)]
mod searchable_read;
#[cfg(windows)]
#[allow(dead_code)]
mod searchable_keep_job;
#[cfg(windows)]
mod searchable_keep_commands;
#[cfg(windows)]
mod job_lock;
#[cfg(windows)]
mod large_ocr_job;
#[cfg(windows)]
mod large_ocr_parts;
#[cfg(windows)]
mod left_copies;
#[cfg(windows)]
mod large_ocr_commands;
mod update_attempt;
mod update_commands;
#[cfg(windows)]
mod notices;
#[cfg(windows)]
#[allow(dead_code)]
mod child_job;
#[cfg(windows)]
#[allow(dead_code)]
mod ocr_process;
#[cfg(windows)]
#[allow(dead_code)]
mod ocr_preprocess;
#[cfg(windows)]
#[cfg_attr(not(ocr_opt_in), allow(dead_code))]
mod ocr;
#[cfg(windows)]
mod ocr_commands;
#[cfg(all(test, windows))]
#[path = "../ocr_build.rs"]
#[allow(dead_code, unused_imports)]
mod ocr_build;
#[cfg(all(test, windows))]
mod ocr_test_support;
#[cfg(all(test, windows))]
mod viewer_perf;
mod unused_pictures;
use service::{DocumentInfo, PdfService};
use tauri::{Manager, State};

/// The system allocator in the app; in the PDF-engine helper, armed to exit cleanly on a refused allocation.
#[cfg(windows)]
#[global_allocator]
static ALLOCATOR: child_job::ModeSwitchAllocator = child_job::ModeSwitchAllocator;

fn update_attempt_root(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    data_dirs::app_data_dir(app).map_err(|error| format!("The update recovery folder is unavailable: {error}"))
}

#[tauri::command]
fn read_update_attempt(app: tauri::AppHandle) -> Result<Option<update_attempt::UpdateAttempt>, String> {
    update_attempt::read(&update_attempt_root(&app)?)
}

#[tauri::command]
fn write_update_attempt(app: tauri::AppHandle, attempt: update_attempt::UpdateAttempt) -> Result<(), String> {
    update_attempt::write(&update_attempt_root(&app)?, &attempt)
}

#[tauri::command]
fn clear_update_attempt(app: tauri::AppHandle) -> Result<(), String> {
    update_attempt::clear(&update_attempt_root(&app)?)
}

#[tauri::command]
async fn open_document(app: tauri::AppHandle, service: State<'_, PdfService>) -> Result<Option<service::OpenResult>, String> {
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Open a PDF").add_filter("PDF documents", &["pdf"]).pick_file()).await.map_err(|e| e.to_string())?;
    match path { Some(path) => service.begin_open_from(path, open_path::OpenOrigin::UserChosen).await.map(Some), None => Ok(None) }
}
#[tauri::command]
async fn reopen_document(service: State<'_, PdfService>, grants: State<'_, open_path::OpenPathGrants>, path: String) -> Result<service::OpenResult, String> {
    let path = std::path::PathBuf::from(path);
    let origin = if grants.consume(&path) { open_path::OpenOrigin::UserChosen } else { open_path::OpenOrigin::Webview };
    service.begin_open_from(path, origin).await
}
#[tauri::command]
async fn unlock_document(service: State<'_, PdfService>, request_id: u64, password: String) -> Result<service::OpenResult, String> { service.unlock(request_id, password).await }
#[tauri::command]
async fn owner_unlock_document(service: State<'_, PdfService>, id: u64, revision: u64, password: String) -> Result<(), String> { service.owner_unlock(id, revision, password).await }
#[tauri::command]
async fn engine_started(service: State<'_, PdfService>) -> Result<(), String> { service.started().await }
#[tauri::command]
async fn cancel_password_request(service: State<'_, PdfService>, request_id: u64) -> Result<(), String> { service.cancel_password(request_id).await }
#[cfg(windows)]
#[tauri::command]
fn ocr_capability(commands: State<'_, ocr_commands::OcrCommands>) -> ocr_commands::OcrCapability { commands.capability() }
#[cfg(windows)]
#[tauri::command]
async fn recognize_page_ocr(commands: State<'_, ocr_commands::OcrCommands>, request_id: String, id: u64, revision: u64, page: u16) -> Result<ocr_commands::OcrReceipt, String> {
    commands.recognize(request_id, id, revision, page).await
}
#[cfg(windows)]
#[tauri::command]
fn cancel_page_ocr(commands: State<'_, ocr_commands::OcrCommands>, request_id: String) -> Result<ocr_commands::OcrCancelAck, String> { commands.cancel(request_id) }
#[cfg(windows)]
#[tauri::command]
async fn create_searchable_ocr_copy(app: tauri::AppHandle, service: State<'_, PdfService>, commands: State<'_, ocr_commands::OcrCommands>, request_id: String, document_id: u64, revision: u64) -> Result<Option<service::SavedCopy>, String> {
    let preflight = service.preflight_searchable_ocr(document_id, revision).await?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save a searchable OCR copy").add_filter("PDF documents", &["pdf"]).set_file_name(preflight.suggested_name).save_file()).await.map_err(|error| error.to_string())?;
    match path { Some(path) => commands.create_searchable(request_id, document_id, revision, preflight.page_count, path).await.map(Some), None => Ok(None) }
}
#[cfg(windows)]
#[tauri::command]
fn large_ocr_status(jobs: State<'_, large_ocr_commands::LargeOcrJobs>) -> large_ocr_commands::LargeOcrStatus { jobs.status() }
#[cfg(windows)]
async fn large_ocr_source(jobs: &large_ocr_commands::LargeOcrJobs, document_id: u64, revision: u64) -> Result<ocr::OcrJobSource, String> {
    let service = jobs.service();
    tauri::async_runtime::spawn_blocking(move || service.ocr_job_source_blocking(document_id, revision)).await.map_err(|error| error.to_string())?
}
#[cfg(windows)]
#[tauri::command]
async fn start_large_ocr(app: tauri::AppHandle, jobs: State<'_, large_ocr_commands::LargeOcrJobs>, document_id: u64, revision: u64) -> Result<Option<large_ocr_commands::LargeOcrStatus>, String> {
    let source = large_ocr_source(&jobs, document_id, revision).await?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let suggested = source.suggested_name.clone();
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save a searchable OCR copy").add_filter("PDF documents", &["pdf"]).set_file_name(suggested).save_file()).await.map_err(|error| error.to_string())?;
    let Some(path) = path else { return Ok(None) };
    let jobs = jobs.inner().clone();
    tauri::async_runtime::spawn_blocking(move || jobs.start(document_id, revision, source, path)).await.map_err(|error| error.to_string())?.map(Some)
}
#[cfg(windows)]
#[tauri::command]
async fn resume_large_ocr(jobs: State<'_, large_ocr_commands::LargeOcrJobs>, job: String, document_id: u64, revision: u64) -> Result<large_ocr_commands::LargeOcrStatus, String> {
    let source = large_ocr_source(&jobs, document_id, revision).await?;
    let jobs = jobs.inner().clone();
    tauri::async_runtime::spawn_blocking(move || jobs.resume(&job, document_id, revision, source, false)).await.map_err(|error| error.to_string())?
}
#[cfg(windows)]
#[tauri::command]
async fn save_large_ocr_in_parts(jobs: State<'_, large_ocr_commands::LargeOcrJobs>, job: String, document_id: Option<u64>, revision: Option<u64>) -> Result<large_ocr_commands::LargeOcrStatus, String> {
    let document = match (document_id, revision) {
        (Some(document_id), Some(revision)) if !jobs.is_running() => Some((document_id, revision, large_ocr_source(&jobs, document_id, revision).await?)),
        _ => None,
    };
    let jobs = jobs.inner().clone();
    tauri::async_runtime::spawn_blocking(move || jobs.save_in_parts(&job, document)).await.map_err(|error| error.to_string())?
}
#[cfg(windows)]
#[tauri::command]
async fn relocate_large_ocr(app: tauri::AppHandle, jobs: State<'_, large_ocr_commands::LargeOcrJobs>, job: String, document_id: Option<u64>, revision: Option<u64>) -> Result<Option<large_ocr_commands::LargeOcrStatus>, String> {
    let saved = jobs.saved_destination(&job).ok_or("There is no saved OCR progress to resume.")?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let suggested = saved.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save the searchable OCR copy elsewhere").add_filter("PDF documents", &["pdf"]).set_file_name(suggested).save_file()).await.map_err(|error| error.to_string())?;
    let Some(path) = path else { return Ok(None) };
    let document = match (document_id, revision) {
        (Some(document_id), Some(revision)) => large_ocr_source(&jobs, document_id, revision).await.ok().map(|source| (document_id, revision, source)),
        _ => None,
    };
    let jobs = jobs.inner().clone();
    tauri::async_runtime::spawn_blocking(move || jobs.relocate(&job, path, document)).await.map_err(|error| error.to_string())?.map(Some)
}
#[cfg(windows)]
#[tauri::command]
fn pause_large_ocr(jobs: State<'_, large_ocr_commands::LargeOcrJobs>) -> large_ocr_commands::LargeOcrStatus { jobs.pause(); jobs.status() }
#[cfg(windows)]
#[tauri::command]
async fn cancel_large_ocr(jobs: State<'_, large_ocr_commands::LargeOcrJobs>, job: String, keep_saved_parts: Option<bool>) -> Result<large_ocr_commands::LargeOcrStatus, String> {
    let jobs = jobs.inner().clone();
    tauri::async_runtime::spawn_blocking(move || jobs.cancel(&job, keep_saved_parts.unwrap_or(false)).map(|()| jobs.status())).await.map_err(|error| error.to_string())?
}
#[cfg(windows)]
#[tauri::command]
fn dismiss_large_ocr(jobs: State<'_, large_ocr_commands::LargeOcrJobs>) -> large_ocr_commands::LargeOcrStatus { jobs.dismiss(); jobs.status() }
#[cfg(windows)]
#[tauri::command]
async fn close_large_ocr_leftover(jobs: State<'_, large_ocr_commands::LargeOcrJobs>, folders: Vec<String>, stop_trying: bool) -> Result<large_ocr_commands::LargeOcrStatus, String> {
    let jobs = jobs.inner().clone();
    tauri::async_runtime::spawn_blocking(move || jobs.close_leftover(&folders, stop_trying).map(|()| jobs.status())).await.map_err(|error| error.to_string())?
}
#[cfg(windows)]
async fn searchable_keep(jobs: &searchable_keep_commands::SearchableJobs, work: impl FnOnce(&searchable_keep_commands::SearchableJobs) -> Result<(), String> + Send + 'static) -> Result<searchable_keep_commands::Status, String> {
    let jobs = jobs.clone();
    tauri::async_runtime::spawn_blocking(move || work(&jobs).map(|()| jobs.status())).await.map_err(|error| error.to_string())?
}
/// The name the person chooses for a searchable copy. `name` only fills in the file dialog.
#[cfg(windows)]
async fn choose_searchable_name(app: &tauri::AppHandle, name: &str) -> Result<Option<std::path::PathBuf>, String> {
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let stem = std::path::Path::new(name).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let suggested = format!("{stem}-searchable.pdf");
    tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save a searchable copy").add_filter("PDF documents", &["pdf"]).set_file_name(suggested).save_file()).await.map_err(|error| error.to_string())
}
#[cfg(windows)]
#[tauri::command]
async fn searchable_keep_status(jobs: State<'_, searchable_keep_commands::SearchableJobs>) -> Result<searchable_keep_commands::Status, String> { searchable_keep(&jobs, |_| Ok(())).await }
#[cfg(windows)]
#[tauri::command]
async fn start_searchable_keep(app: tauri::AppHandle, jobs: State<'_, searchable_keep_commands::SearchableJobs>, document_id: u64, revision: u64, name: String) -> Result<Option<searchable_keep_commands::Status>, String> {
    if jobs.is_running() { return Err("A searchable copy is already being made.".into()); }
    let Some(path) = choose_searchable_name(&app, &name).await? else { return Ok(None) };
    searchable_keep(&jobs, move |jobs| jobs.start(document_id, revision, &path)).await.map(Some)
}
#[cfg(windows)]
#[tauri::command]
async fn resume_searchable_keep(app: tauri::AppHandle, jobs: State<'_, searchable_keep_commands::SearchableJobs>, id: String, name: Option<String>) -> Result<Option<searchable_keep_commands::Status>, String> {
    // A name is passed to choose another destination than the job holds.
    let destination = match name {
        Some(name) => match choose_searchable_name(&app, &name).await? { Some(path) => Some(path), None => return Ok(None) },
        None => None,
    };
    searchable_keep(&jobs, move |jobs| jobs.resume(&id, destination.as_deref())).await.map(Some)
}
#[cfg(windows)]
#[tauri::command]
async fn pause_searchable_keep(jobs: State<'_, searchable_keep_commands::SearchableJobs>) -> Result<searchable_keep_commands::Status, String> { searchable_keep(&jobs, |jobs| { jobs.pause(); Ok(()) }).await }
#[cfg(windows)]
#[tauri::command]
async fn cancel_searchable_keep(jobs: State<'_, searchable_keep_commands::SearchableJobs>) -> Result<searchable_keep_commands::Status, String> { searchable_keep(&jobs, |jobs| { jobs.cancel(); Ok(()) }).await }
#[cfg(windows)]
#[tauri::command]
async fn dismiss_searchable_keep(jobs: State<'_, searchable_keep_commands::SearchableJobs>) -> Result<searchable_keep_commands::Status, String> { searchable_keep(&jobs, |jobs| { jobs.dismiss(); Ok(()) }).await }
#[cfg(windows)]
#[tauri::command]
async fn discard_searchable_keep(jobs: State<'_, searchable_keep_commands::SearchableJobs>, id: String) -> Result<searchable_keep_commands::Status, String> { searchable_keep(&jobs, move |jobs| jobs.discard(&id)).await }
#[tauri::command]
async fn open_example(app: tauri::AppHandle, service: State<'_, PdfService>) -> Result<DocumentInfo, String> {
    service.open(app.path().resource_dir().map_err(|e| e.to_string())?.join("resources/welcome.pdf")).await
}
#[tauri::command]
async fn render_page(service: State<'_, PdfService>, id: u64, page: u16, width: i32, ticket: Option<u64>) -> Result<tauri::ipc::Response, String> {
    service.render_ticketed(id, page, width, ticket).await.map(tauri::ipc::Response::new)
}
#[tauri::command]
fn cancel_render(service: State<'_, PdfService>, ticket: u64) -> bool {
    service.cancel_render(ticket)
}
#[tauri::command]
async fn export_page_image(app: tauri::AppHandle, service: State<'_, PdfService>, id: u64, revision: u64, page: u16, dpi: u16, format: Option<page_image::PageImageFormat>) -> Result<Option<service::PageImageReceipt>, String> {
    let format = format.unwrap_or_default();
    let preflight = service.preflight_page_image(id, revision, page, dpi, format).await?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title(format.dialog_title()).add_filter(format.filter_name(), format.extensions()).set_file_name(preflight.suggested_name).save_file()).await.map_err(|error| error.to_string())?;
    match path { Some(path) => service.export_page_image(id, revision, page, dpi, format, path).await.map(Some), None => Ok(None) }
}
#[tauri::command]
async fn retry_pdf_engine(service: State<'_, PdfService>, id: u64) -> Result<(), String> { service.retry_engine(id).await }
#[tauri::command]
async fn close_document(service: State<'_, PdfService>, id: u64) -> Result<(), String> { service.close(id).await }

#[tauri::command]
async fn page_text(service: State<'_, PdfService>, id: u64, page: u16, revision: u64) -> Result<String, String> { service.text(id, page, revision).await }

#[tauri::command]
async fn page_text_geometry(service: State<'_, PdfService>, id: u64, page: u16, revision: u64) -> Result<text_geometry::PageTextGeometry, String> { service.text_geometry(id, page, revision).await }

#[tauri::command]
async fn document_bookmarks(service: State<'_, PdfService>, id: u64, revision: u64) -> Result<service::BookmarkList, String> { service.bookmarks(id, revision).await }

#[tauri::command]
async fn edit_bookmarks(service: State<'_, PdfService>, id: u64, revision: u64, version: Option<u64>, op: Option<outline_edit::BookmarkOp>, current_page: u32) -> Result<service::BookmarkEditResult, String> { service.edit_bookmarks(id, revision, version.zip(op), current_page).await }

#[tauri::command]
async fn edit_page_labels(service: State<'_, PdfService>, id: u64, revision: u64, version: Option<u64>, op: Option<page_label_edit::LabelOp>, current_page: u32) -> Result<service::PageLabelEditResult, String> { service.edit_page_labels(id, revision, version.zip(op), current_page).await }

#[tauri::command]
async fn document_page_labels(service: State<'_, PdfService>, id: u64, revision: u64) -> Result<page_labels::DocumentPageLabels, String> { service.page_labels(id, revision).await }

#[tauri::command]
async fn document_properties(service: State<'_, PdfService>, id: u64, revision: u64) -> Result<document_properties::DocumentProperties, String> { service.properties(id, revision).await }
#[tauri::command]
async fn document_attachments(service: State<'_, PdfService>, id: u64, revision: u64) -> Result<attachments::AttachmentList, String> { service.attachments(id, revision).await }
#[tauri::command]
async fn save_attachment(app: tauri::AppHandle, service: State<'_, PdfService>, id: u64, revision: u64, attachment: String) -> Result<Option<attachments::AttachmentReceipt>, String> {
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    service.save_attachment_via(id, revision, attachment, |suggested| async move {
        tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save attachment as").set_file_name(suggested).save_file()).await.map_err(|error| error.to_string())
    }).await
}
#[tauri::command]
async fn document_comments(service: State<'_, PdfService>, id: u64, revision: u64) -> Result<comments::CommentList, String> { service.comments(id, revision).await }
#[tauri::command]
async fn document_annotations(service: State<'_, PdfService>, id: u64, revision: u64) -> Result<comments::AnnotationList, String> { service.annotations(id, revision).await }
#[tauri::command]
async fn create_highlight(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, rect: service::CropRect, contents: Option<String>, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.create_highlight(id, revision, page, rect, contents, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn create_text_highlight(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, start: usize, end: usize, contents: Option<String>, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.create_text_highlight(id, revision, page, start, end, contents, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn update_highlight(service: State<'_, PdfService>, id: u64, revision: u64, annotation_id: String, contents: Option<String>, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.update_highlight(id, revision, annotation_id, contents, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn delete_highlight(service: State<'_, PdfService>, id: u64, revision: u64, annotation_id: String, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.delete_highlight(id, revision, annotation_id, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn create_drawing(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, strokes: drawing_input::DrawingStrokes, style: drawing_input::DrawingStyleInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.create_drawing(id, revision, page, strokes, style, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn delete_drawing(service: State<'_, PdfService>, id: u64, revision: u64, drawing_id: String, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.delete_drawing(id, revision, drawing_id, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn move_drawing(service: State<'_, PdfService>, id: u64, revision: u64, drawing_id: String, dx: f64, dy: f64, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.move_drawing(id, revision, drawing_id, dx, dy, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn restyle_drawing(service: State<'_, PdfService>, id: u64, revision: u64, drawing_id: String, style: drawing_input::DrawingStyleInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.restyle_drawing(id, revision, drawing_id, style, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn create_shape(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, shape: shape_input::ShapeInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.create_shape(id, revision, page, shape, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn update_shape(service: State<'_, PdfService>, id: u64, revision: u64, shape_id: String, shape: shape_input::ShapeInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.update_shape(id, revision, shape_id, shape, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn delete_shape(service: State<'_, PdfService>, id: u64, revision: u64, shape_id: String, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.delete_shape(id, revision, shape_id, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn move_other_shape(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, object: annotation_shape_survey::AnnotationRef, dx: f64, dy: f64, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.move_other_shape(id, revision, page, object, dx, dy, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn restyle_other_shape(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, object: annotation_shape_survey::AnnotationRef, style: shape_input::ShapeStyleInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.restyle_other_shape(id, revision, page, object, style, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn create_text_box(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, text_box: freetext_input::TextBoxInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.create_text_box(id, revision, page, text_box, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn update_text_box(service: State<'_, PdfService>, id: u64, revision: u64, text_box_id: String, text_box: freetext_input::TextBoxInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.update_text_box(id, revision, text_box_id, text_box, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn delete_text_box(service: State<'_, PdfService>, id: u64, revision: u64, text_box_id: String, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.delete_text_box(id, revision, text_box_id, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn move_other_text_box(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, object: annotation_shape_survey::AnnotationRef, dx: f64, dy: f64, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.move_other_text_box(id, revision, page, object, dx, dy, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn edit_other_text_box(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, object: annotation_shape_survey::AnnotationRef, edit: freetext_input::TextBoxEditInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.edit_other_text_box(id, revision, page, object, edit, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn other_text_box(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, object: annotation_shape_survey::AnnotationRef) -> Result<freetext_input::TextBoxValues, String> { service.other_text_box(id, revision, page, object).await }
#[tauri::command]
async fn document_marks(service: State<'_, PdfService>, id: u64, revision: u64, check: bool) -> Result<fill_input::MarkList, String> { service.marks(id, revision, check).await }
#[tauri::command]
async fn check_marks(service: State<'_, PdfService>, id: u64, revision: u64) -> Result<fill_input::MarkCheck, String> { service.check_marks(id, revision).await }
#[tauri::command]
async fn place_mark(service: State<'_, PdfService>, pictures: State<'_, signature_picture::SignaturePictures>, id: u64, revision: u64, page: u16, mark: fill_input::MarkInput, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.place_mark(id, revision, page, mark.resolve(&pictures)?, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn update_mark(service: State<'_, PdfService>, id: u64, revision: u64, mark_id: String, change: fill_input::MarkChange, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.update_mark(id, revision, mark_id, change, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn delete_mark(service: State<'_, PdfService>, id: u64, revision: u64, mark_id: String, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.delete_mark(id, revision, mark_id, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn choose_signature_picture(app: tauri::AppHandle) -> Result<Option<signature_picture::SignaturePicture>, String> {
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Choose a picture of a signature").add_filter("PNG and JPEG images", &["png", "jpg", "jpeg"]).pick_file()).await.map_err(|error| error.to_string())?;
    let Some(path) = path else { return Ok(None) };
    tauri::async_runtime::spawn_blocking(move || app.state::<signature_picture::SignaturePictures>().choose(&path)).await.map_err(|_| "The picture could not be read.")?.map(Some)
}
#[tauri::command]
fn signature_picture_preview(pictures: State<'_, signature_picture::SignaturePictures>, picture: String) -> Result<tauri::ipc::Response, String> { pictures.preview(&picture).map(tauri::ipc::Response::new) }
#[tauri::command]
fn forget_signature_picture(pictures: State<'_, signature_picture::SignaturePictures>) { pictures.forget() }
#[tauri::command]
async fn create_comment(service: State<'_, PdfService>, id: u64, revision: u64, page: u16, rect: service::CropRect, contents: String, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.create_comment(id, revision, page, rect, contents, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn update_comment(service: State<'_, PdfService>, id: u64, revision: u64, note_id: String, contents: String, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.update_comment(id, revision, note_id, contents, current_page).await.map_err(Into::into) }
#[tauri::command]
async fn delete_comment(service: State<'_, PdfService>, id: u64, revision: u64, note_id: String, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> { service.delete_comment(id, revision, note_id, current_page).await.map_err(Into::into) }

#[tauri::command]
async fn dependency_notices(app: tauri::AppHandle) -> Result<String, String> {
    let resource_dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(move || notices::load(&resource_dir)).await.map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    {
        let path = resource_dir.join("resources/third-party-licenses/THIRD-PARTY-NOTICES.txt");
        tauri::async_runtime::spawn_blocking(move || std::fs::read_to_string(path).map_err(|e| format!("Could not read bundled notices: {e}"))).await.map_err(|e| e.to_string())?
    }
}

#[tauri::command]
async fn edit_pages(service: State<'_, PdfService>, id: u64, revision: u64, edit: editor::PageEdit, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> {
    service.edit_at(id, revision, edit, current_page).await.map_err(Into::into)
}
#[tauri::command]
async fn crop_page(service: State<'_, PdfService>, id: u64, page: u16, revision: u64, rect: service::CropRect, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> {
    service.crop(id, page, revision, rect, current_page).await.map_err(Into::into)
}
#[tauri::command]
async fn crop_pages(service: State<'_, PdfService>, id: u64, pages: Vec<u16>, revision: u64, insets: service::CropInsets, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> {
    service.crop_pages(id, pages, revision, insets, current_page).await.map_err(Into::into)
}
#[tauri::command]
async fn reset_crops(service: State<'_, PdfService>, id: u64, revision: u64, pages: Vec<u16>, current_page: u32) -> Result<DocumentInfo, recovery_commands::MutationCommandError> {
    service.reset_crops(id, pages, revision, current_page).await.map_err(Into::into)
}
#[tauri::command]
async fn save_copy(app: tauri::AppHandle, service: State<'_, PdfService>, id: u64, revision: u64, pages: Option<Vec<usize>>) -> Result<Option<service::SavedCopy>, String> {
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    service.save_copy_via(id, revision, pages, |suggested| async move {
        tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save a copy as a new file").add_filter("PDF documents", &["pdf"]).set_file_name(suggested).save_file()).await.map_err(|e| e.to_string())
    }).await
}

#[tauri::command]
async fn create_pdf_from_image(app: tauri::AppHandle, service: State<'_, PdfService>, options: image_pdf::ImagePdfOptions) -> Result<Option<service::SavedCopy>, String> {
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let source_window = window.clone();
    let source = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&source_window).set_title("Choose one PNG or JPEG image").add_filter("PNG and JPEG images", &["png", "jpg", "jpeg"]).pick_file()).await.map_err(|error| error.to_string())?;
    let Some(source) = source else { return Ok(None); };
    let suggested = format!("{}.pdf", source.file_stem().unwrap_or_default().to_string_lossy());
    let output = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save image as a new PDF").add_filter("PDF documents", &["pdf"]).set_file_name(suggested).save_file()).await.map_err(|error| error.to_string())?;
    match output { Some(output) => service.create_image_pdf(source, output, options).await.map(Some), None => Ok(None) }
}

#[cfg(windows)]
#[tauri::command]
async fn choose_image_pdf_sources(app: tauri::AppHandle, selections: State<'_, image_pdf_commands::ImagePdfSelections>, replace_selection_id: Option<String>) -> Result<Option<image_pdf_commands::ImagePdfSelection>, String> {
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let paths = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Choose PNG or JPEG images").add_filter("PNG and JPEG images", &["png", "jpg", "jpeg"]).pick_files()).await.map_err(|error| error.to_string())?;
    paths.map(|paths| selections.reserve_replacing(paths, replace_selection_id.as_deref())).transpose()
}

#[cfg(windows)]
#[tauri::command]
async fn create_pdf_from_images(app: tauri::AppHandle, service: State<'_, PdfService>, selections: State<'_, image_pdf_commands::ImagePdfSelections>, selection_id: String, source_ids: Vec<String>, options: image_pdf::ImagePdfOptions) -> Result<Option<service::SavedCopy>, String> {
    let (sources, attempt) = selections.begin_attempt(&selection_id, &source_ids)?;
    let result = async {
        let prepared = tauri::async_runtime::spawn_blocking(move || image_pdf::prepare_many_bytes(sources, options)).await.map_err(|error| error.to_string())??;
        let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
        let output = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save images as a new PDF").add_filter("PDF documents", &["pdf"]).set_file_name("images.pdf").save_file()).await.map_err(|error| error.to_string())?;
        match output { Some(output) => { image_pdf_commands::validate_output_path(&output)?; service.create_multi_image_pdf(prepared, output).await.map(Some) }, None => Ok(None) }
    }.await;
    if matches!(&result, Ok(Some(_))) { attempt.commit_success()?; }
    result
}

#[cfg(windows)]
#[tauri::command]
fn cancel_image_pdf_sources(selections: State<'_, image_pdf_commands::ImagePdfSelections>, selection_id: String) -> Result<(), String> { selections.cancel(&selection_id) }

#[cfg(windows)]
#[tauri::command]
async fn inspect_image_replacement_target(service: State<'_, PdfService>, selections: State<'_, image_edit_commands::ImageReplacementSelections>, document_id: u64, revision: u64, page: u16) -> Result<image_edit_commands::ImageReplacementTarget, String> {
    let info = service.inspect_image_replacement(document_id, revision, page).await?;
    selections.register(document_id, revision, page, info)
}

#[cfg(windows)]
#[tauri::command]
async fn replace_pdf_image_copy(app: tauri::AppHandle, service: State<'_, PdfService>, selections: State<'_, image_edit_commands::ImageReplacementSelections>, selection_id: String, document_id: u64, revision: u64) -> Result<Option<service::SavedCopy>, String> {
    let (target, attempt) = selections.begin(&selection_id, document_id, revision)?;
    let result = async {
        let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
        let source_window = window.clone();
        let source = service.image_replacement_source_via(document_id, revision, target.page, || async move {
            tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&source_window).set_title("Choose an exact-size replacement PNG or JPEG").add_filter("PNG and JPEG images", &["png", "jpg", "jpeg"]).pick_file()).await.map_err(|error| error.to_string())
        }).await?;
        let Some(source) = source else { return Ok(None); };
        let pixel_width = target.pixel_width; let pixel_height = target.pixel_height;
        let replacement = tauri::async_runtime::spawn_blocking(move || {
            let bytes = image_pdf_commands::read_verified_source(&source)?;
            image_pdf::replacement_rgb(bytes, pixel_width, pixel_height)
        }).await.map_err(|error| error.to_string())??;
        let current = service.inspect_image_replacement(document_id, revision, target.page).await?;
        if current.pixel_width != target.pixel_width || current.pixel_height != target.pixel_height || current.page_width != target.display_width || current.page_height != target.display_height { return Err("The image replacement target changed. Inspect it again.".into()); }
        let output = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save PDF with replaced image as a new file").add_filter("PDF documents", &["pdf"]).set_file_name("image-replaced.pdf").save_file()).await.map_err(|error| error.to_string())?;
        let Some(output) = output else { return Ok(None); };
        image_pdf_commands::validate_output_path(&output)?;
        service.replace_image_copy(document_id, revision, target.page, current, replacement, output).await.map(Some)
    }.await;
    if matches!(&result, Ok(Some(_))) { attempt.commit_success()?; }
    result
}

#[cfg(windows)]
#[tauri::command]
fn cancel_image_replacement(selections: State<'_, image_edit_commands::ImageReplacementSelections>, selection_id: String) -> Result<(), String> { selections.cancel(&selection_id) }

#[cfg(windows)]
#[tauri::command]
async fn inspect_text_replacement_target(service:State<'_,PdfService>,selections:State<'_,text_edit_commands::TextReplacementSelections>,document_id:u64,revision:u64,page:u16)->Result<text_edit_commands::TextReplacementTarget,String>{let info=service.inspect_text_replacement(document_id,revision,page).await?;selections.register(document_id,revision,page,info.target.text,info.bounds)}

#[cfg(windows)]
#[tauri::command]
async fn replace_pdf_text_copy(app:tauri::AppHandle,service:State<'_,PdfService>,selections:State<'_,text_edit_commands::TextReplacementSelections>,selection_id:String,document_id:u64,revision:u64,run_id:String,replacement:String)->Result<Option<service::SavedCopy>,String>{let(target,attempt)=selections.begin(&selection_id,document_id,revision)?;if run_id!=target.run_id{return Err("The text replacement run is unavailable.".into())}let current=service.inspect_text_replacement(document_id,revision,target.page).await?;if current.target.text!=target.text||current.bounds!=target.bounds{return Err("The text replacement target changed. Inspect it again.".into())}let window=app.get_webview_window("main").ok_or("Application window is unavailable")?;let path=tauri::async_runtime::spawn_blocking(move||rfd::FileDialog::new().set_parent(&window).set_title("Save PDF with replaced text as a new file").add_filter("PDF documents",&["pdf"]).set_file_name("text-replaced.pdf").save_file()).await.map_err(|e|e.to_string())?;let result=match path{Some(path)=>{image_pdf_commands::validate_output_path(&path)?;service.replace_text_copy(document_id,revision,target.page,current,replacement,path).await.map(Some)},None=>Ok(None)};if matches!(&result,Ok(Some(_))){attempt.commit_success()?}result}

#[cfg(windows)]
#[tauri::command]
fn cancel_text_replacement(selections:State<'_,text_edit_commands::TextReplacementSelections>,selection_id:String)->Result<(),String>{selections.cancel(&selection_id)}

#[tauri::command]
async fn split_document(app: tauri::AppHandle, service: State<'_, PdfService>, id: u64, revision: u64, pages_per_file: usize) -> Result<Option<split::SplitOutput>, String> {
    service.split_via(id, revision, pages_per_file, || async move {
        let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
        let owner = window.hwnd().map_err(|error| error.to_string())?.0 as usize;
        tauri::async_runtime::spawn_blocking(move || split::pick_new_split_folder(owner as *mut std::ffi::c_void, "Choose a folder for split PDFs")).await.map_err(|error| error.to_string())?
    }).await
}

/// What Combine, Insert Pages or Replace Pages would leave out, asked about before the save dialog. `replaced` is
/// the target range of Replace Pages.
#[tauri::command]
async fn copy_losses(service: State<'_, PdfService>, first: service::CombineSource, second: service::CombineSource, replaced: Option<(usize, usize)>) -> Result<combine::CopyLosses, String> {
    match replaced { Some((start, count)) => service.check_replacement(first, second, start, count).await, None => service.check_combine(first, second).await }
}

/// The lines the person agreed to must be the lines that apply now. No list means nothing was agreed to.
fn agreed(losses: &combine::CopyLosses, accepted: Option<[Vec<String>; 2]>) -> Result<(), String> {
    let accepted = accepted.unwrap_or_default();
    if losses.iter().zip(&accepted).all(|(now, accepted)| now.question == *accepted) { Ok(()) }
    else { Err("What would be left out of the new file has changed. Nothing was saved. Try again.".into()) }
}

#[tauri::command]
async fn combine_documents(app: tauri::AppHandle, service: State<'_, PdfService>, first: service::CombineSource, second: service::CombineSource, accepted: Option<[Vec<String>; 2]>) -> Result<Option<service::SavedCopy>, String> {
    agreed(&service.check_combine(first, second).await?, accepted)?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save combined PDF as a new file").add_filter("PDF documents", &["pdf"]).set_file_name("combined.pdf").save_file()).await.map_err(|error| error.to_string())?;
    match path { Some(path) => service.combine(first, second, path).await.map(Some), None => Ok(None) }
}

#[tauri::command]
async fn insert_pages_copy(app: tauri::AppHandle, service: State<'_, PdfService>, target: service::CombineSource, donor: service::CombineSource, at: usize, accepted: Option<[Vec<String>; 2]>) -> Result<Option<service::SavedCopy>, String> {
    agreed(&service.check_insertion(target, donor, at).await?, accepted)?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save PDF with inserted pages as a new file").add_filter("PDF documents", &["pdf"]).set_file_name("inserted-pages.pdf").save_file()).await.map_err(|error| error.to_string())?;
    match path { Some(path) => service.insert_pages_copy(target, donor, at, path).await.map(Some), None => Ok(None) }
}

#[tauri::command]
async fn replace_pages_copy(app: tauri::AppHandle, service: State<'_, PdfService>, target: service::CombineSource, donor: service::CombineSource, start: usize, count: usize, accepted: Option<[Vec<String>; 2]>) -> Result<Option<service::SavedCopy>, String> {
    agreed(&service.check_replacement(target, donor, start, count).await?, accepted)?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save PDF with replaced pages as a new file").add_filter("PDF documents", &["pdf"]).set_file_name("replaced-pages.pdf").save_file()).await.map_err(|error| error.to_string())?;
    match path { Some(path) => service.replace_pages_copy(target, donor, start, count, path).await.map(Some), None => Ok(None) }
}

#[tauri::command]
async fn document_form_fields(service: State<'_, PdfService>, id: u64, revision: u64) -> Result<forms::FormFields, String> {
    service.form_fields(id, revision).await
}

#[tauri::command]
async fn fill_form_copy(app: tauri::AppHandle, service: State<'_, PdfService>, id: u64, revision: u64, values: Vec<forms::FieldValue>) -> Result<Option<service::SavedCopy>, String> {
    service.check_form_copy(id, revision, values.clone()).await?;
    let window = app.get_webview_window("main").ok_or("Application window is unavailable")?;
    let path = tauri::async_runtime::spawn_blocking(move || rfd::FileDialog::new().set_parent(&window).set_title("Save filled form as a new PDF").add_filter("PDF documents", &["pdf"]).set_file_name("filled-form.pdf").save_file()).await.map_err(|error| error.to_string())?;
    match path { Some(path) => service.fill_form_copy(id, revision, values, path).await.map(Some), None => Ok(None) }
}

#[cfg(test)]
mod agreed_tests {
    use super::*;

    #[test]
    fn only_the_list_that_was_agreed_to_saves() {
        let losses = |first: &[&str], second: &[&str]| [first, second].map(|lines| combine::Losses { question: lines.iter().map(|line| line.to_string()).collect(), note: vec!["told after".into()] });
        let accepted = |first: &[&str], second: &[&str]| Some([first, second].map(|lines| lines.iter().map(|line| line.to_string()).collect()));
        assert!(agreed(&losses(&[], &[]), None).is_ok() && agreed(&losses(&["a"], &[]), accepted(&["a"], &[])).is_ok());
        for (now, was) in [(losses(&["a"], &[]), None), (losses(&["a"], &[]), accepted(&[], &[])), (losses(&[], &[]), accepted(&["a"], &[])), (losses(&[], &["a"]), accepted(&["a"], &[])), (losses(&["a"], &[]), accepted(&["b"], &[]))] {
            assert!(agreed(&now, was).unwrap_err().contains("has changed"));
        }
    }
}

fn main() {
    #[cfg(windows)]
    start_win::leave_start_folder();
    #[cfg(all(debug_assertions, windows))]
    if pdf_helper::helper_mode_requested(std::env::args_os()) {
        pdf_helper::run_helper_mode();
    }
    let mut context = tauri::generate_context!();
    #[cfg(debug_assertions)]
    let test_dirs = data_dirs::test_override().unwrap_or_else(|error| { eprintln!("{error}"); std::process::exit(2) });
    #[cfg(debug_assertions)]
    if test_dirs.is_some() { data_dirs::defer_configured_windows(&mut context); }
    let arguments = open_requests::file_arguments(std::env::args_os().skip(1));
    let requests = std::sync::Arc::new(open_requests::OpenRequests::default());
    let running = std::sync::Arc::new(std::sync::OnceLock::<(tauri::AppHandle, isize)>::new());
    #[cfg(not(windows))]
    let apart = false;
    #[cfg(windows)]
    let apart;
    #[cfg(windows)]
    {
        #[cfg(debug_assertions)]
        let scope = test_dirs.as_ref().map(|dirs| dirs.app_data.clone());
        #[cfg(not(debug_assertions))]
        let scope: Option<std::path::PathBuf> = None;
        let start = tauri::async_runtime::block_on(hand_over::start(&context.config().identifier, &arguments, scope.as_deref()));
        apart = start.apart();
        match start {
            hand_over::Start::HandedOver => return,
            hand_over::Start::Run(None) => {}
            hand_over::Start::Run(Some(listener)) => {
                let (requests, running, begun) = (requests.clone(), running.clone(), std::time::Instant::now());
                tauri::async_runtime::spawn(listener.run(std::sync::Arc::new(move |files| {
                    let window = running.get();
                    // The handle was read before: asking the window for it would hang with the window.
                    if !requests.usable(begun.elapsed(), || window.is_some_and(|(_, handle)| start_win::responds(*handle))) { return if requests.gone() { hand_over::Taken::Closing } else { hand_over::Taken::Hangs }; }
                    if !requests.take_over(files) { return hand_over::Taken::Closing; }
                    if let Some((app, _)) = window { open_requests::come_forward(app); }
                    hand_over::Taken::Yes
                })));
            }
        }
    }
    if apart { data_dirs::defer_configured_windows(&mut context); }
    requests.add(arguments);
    tauri::Builder::default().plugin(tauri_plugin_updater::Builder::new().build()).plugin(no_autofill::plugin()).manage(update_commands::PendingUpdate::default()).manage(requests.clone()).setup(move |app| {
        #[cfg(debug_assertions)]
        let usual = test_dirs.as_ref().map(|dirs| dirs.webview.clone());
        #[cfg(not(debug_assertions))]
        let usual: Option<std::path::PathBuf> = None;
        if apart {
            #[cfg(windows)]
            let own = data_dirs::own_webview_root(app.handle()).ok().as_deref().and_then(data_dirs::own_webview);
            #[cfg(not(windows))]
            let own: Option<data_dirs::OwnWebview> = None;
            match own {
                // Held until the app ends.
                Some(own) => { data_dirs::create_windows(app, &own.folder, true)?; app.manage(own); }
                None => data_dirs::create_windows(app, &match usual { Some(folder) => folder, None => app.path().app_local_data_dir()? }, false)?,
            }
        } else {
            #[cfg(windows)]
            if let Ok(root) = data_dirs::own_webview_root(app.handle()) { std::thread::spawn(move || data_dirs::remove_left_webviews(&root)); }
            if let Some(folder) = usual { data_dirs::create_windows(app, &folder, false)?; }
        }
        let library = app.path().resource_dir()?.join("resources/pdfium/bin/pdfium.dll");
        let recovery_root = data_dirs::app_data_dir(app.handle())?.join("recovery");
        std::fs::create_dir_all(&recovery_root)?;
        let service = PdfService::start_with_recovery(library, recovery_root);
        #[cfg(windows)]
        {
            let commands = ocr_commands::OcrCommands::new(service.clone(), app.path().resource_dir()?);
            let large_ocr = large_ocr_commands::LargeOcrJobs::new(service.clone(), app.path().resource_dir()?, data_dirs::app_data_dir(app.handle())?.join("ocr-jobs"));
            // Searchable copies that keep their pages. What is finished with, expired or left by a crash goes at every start.
            let keep_root = data_dirs::app_local_data_dir(app.handle())?.join(searchable_keep_job::ROOT_NAME);
            let large_ocr = large_ocr.telling_of(keep_root.clone());
            let (engine_id, engine) = searchable_keep_commands::built_in_engine(app.path().resource_dir()?);
            let searchable = searchable_keep_commands::SearchableJobs::new(service.clone(), keep_root, engine_id, engine);
            searchable.sweep_in_background();
            let close_searchable = searchable.clone();
            let close_commands = commands.clone();
            let close_large_ocr = large_ocr.clone();
            if let Some(window) = app.get_webview_window("main") {
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Destroyed) { close_commands.cancel_active(); close_large_ocr.pause(); close_searchable.pause(); }
                });
            }
            app.manage(commands);
            app.manage(large_ocr);
            app.manage(searchable);
        }
        let redactions = redaction_job::RedactionJobs::new(data_dirs::app_data_dir(app.handle())?.join(redaction_job::ROOT_NAME), app.path().resource_dir()?);
        let close_redactions = redactions.clone();
        if let Some(window) = app.get_webview_window("main") {
            window.on_window_event(move |event| if matches!(event, tauri::WindowEvent::Destroyed) { close_redactions.cancel(); });
        }
        app.manage(redactions);
        app.manage(compare::Comparisons::default());
        app.manage(service);
        app.manage(open_path::OpenPathGrants::default());
        if let Some(window) = app.get_webview_window("main") {
            let requests = requests.clone();
            #[cfg(windows)]
            let handle = app.handle().clone();
            window.on_window_event(move |event| if matches!(event, tauri::WindowEvent::Destroyed) {
                requests.close();
                // After that, so that a start in this time is told that the app is closing.
                #[cfg(windows)]
                if let Some(jobs) = handle.try_state::<large_ocr_commands::LargeOcrJobs>() { jobs.finish_discarding(); }
            });
            #[cfg(windows)]
            let _ = running.set((app.handle().clone(), window.hwnd()?.0 as isize));
        }
        if let Some(window) = app.get_webview_window("main") {
            let handle = app.handle().clone();
            window.on_window_event(move |event| {
                if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                    if let Some(grants) = handle.try_state::<open_path::OpenPathGrants>() { for path in paths { grants.grant(path); } }
                }
            });
        }
        app.manage(print_commands::PrintJobs::default());
        #[cfg(windows)]
        app.manage(image_pdf_commands::ImagePdfSelections::default());
        app.manage(signature_picture::SignaturePictures::default());
        #[cfg(windows)]
        app.manage(image_edit_commands::ImageReplacementSelections::default());
        app.manage(text_edit_commands::TextReplacementSelections::default());
        app.manage(recovery_commands::RecoveryCommands::default());
        Ok(())
    }).invoke_handler(tauri::generate_handler![open_requests::waiting_files, open_requests::check_waiting_file, open_requests::open_waiting_file, open_requests::cancel_waiting_files, open_requests::stop_taking_files, open_requests::take_files_again, no_autofill::autofill_off_failed, recovery_commands::checkpoint_recovery, recovery_commands::restore_recovery, recovery_commands::keep_recovered_edits, recovery_commands::open_original, recovery_commands::discard_recovery, recovery_commands::set_aside_recovery, recovery_commands::show_quarantine_folder, read_update_attempt, write_update_attempt, clear_update_attempt, update_commands::check_for_update, update_commands::download_update, update_commands::install_update, update_commands::release_update, document_form_fields, fill_form_copy, open_document, reopen_document, engine_started, open_example, render_page, cancel_render, export_page_image, retry_pdf_engine, close_document, edit_pages, crop_page, crop_pages, reset_crops, create_pdf_from_image, choose_image_pdf_sources, create_pdf_from_images, cancel_image_pdf_sources, inspect_image_replacement_target, replace_pdf_image_copy, cancel_image_replacement, inspect_text_replacement_target, replace_pdf_text_copy, cancel_text_replacement, create_comment, update_comment, delete_comment, document_comments, document_annotations, create_highlight, create_text_highlight, update_highlight, delete_highlight, create_drawing, delete_drawing, move_drawing, restyle_drawing, create_shape, update_shape, delete_shape, move_other_shape, restyle_other_shape, create_text_box, update_text_box, delete_text_box, move_other_text_box, edit_other_text_box, other_text_box, save_copy, redaction_job::redact_document, redaction_job::review_redaction, redaction_job::redaction_progress, redaction_job::cancel_redaction, split_document, copy_losses, combine_documents, insert_pages_copy, replace_pages_copy, page_text, page_text_geometry, document_bookmarks, edit_bookmarks, edit_page_labels, document_page_labels, document_properties, dependency_notices, unlock_document, owner_unlock_document, cancel_password_request, ocr_capability, recognize_page_ocr, create_searchable_ocr_copy, cancel_page_ocr, large_ocr_status, start_large_ocr, resume_large_ocr, save_large_ocr_in_parts, relocate_large_ocr, pause_large_ocr, cancel_large_ocr, close_large_ocr_leftover, dismiss_large_ocr, searchable_keep_status, start_searchable_keep, resume_searchable_keep, pause_searchable_keep, cancel_searchable_keep, dismiss_searchable_keep, discard_searchable_keep, print_commands::print_document, print_commands::cancel_print, document_attachments, save_attachment, compare::compare_documents, compare::comparison_progress, compare::cancel_comparison, document_marks, check_marks, place_mark, update_mark, delete_mark, choose_signature_picture, signature_picture_preview, forget_signature_picture])
      .run(context).expect("Desktop application failed");
}
