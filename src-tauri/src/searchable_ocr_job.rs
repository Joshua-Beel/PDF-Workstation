use std::{sync::Arc, time::{Duration, Instant}};

use crate::{
    ocr::OcrPageRequest,
    ocr_preprocess::map_words_to_page,
    ocr_process::{OcrCancellation, OcrOperation, OcrProcessError, OcrProcessRunner},
    searchable_ocr::{map_words_to_display, parse_tesseract_tsv},
    searchable_pdf::{write_searchable_pdf, SearchableRasterPage, SearchableWord},
    service::PdfService,
};

const _: () = assert!(
    crate::searchable_ocr::RASTER_DPI == crate::ocr::OCR_DPI as u32 && crate::ocr_commands::OCR_DPI == crate::ocr::OCR_DPI,
    "the containment slack DPI must equal the OCR raster DPI"
);

pub(crate) const MAX_DOCUMENT_PAGES: usize = 32;
pub(crate) const MAX_DOCUMENT_RUNTIME: Duration = Duration::from_secs(300);

/// What OCR found in a document: everything the searchable copy is made from.
pub(crate) struct RecognizedDocument {
    pub(crate) pages: Vec<SearchableRasterPage>,
    pub(crate) expected_characters: Vec<String>,
}

/// Added to a refusal for lack of memory: the PDF worker keeps the result (one at a time) while the document is
/// open and unchanged, and the next try uses it.
pub(crate) const RESULT_KEPT: &str = "The OCR result is kept for the next try. OCR may have to run again if you change or close this PDF, or if the result of another PDF is kept instead.";

/// The part of `error` meant for the user, when it says that there is not enough memory right now.
pub(crate) fn low_memory(error: &str) -> Option<&str> { error.find(crate::load_budget::LOW_MEMORY).map(|at| &error[at..]) }

pub(crate) struct PreparedSearchableOcr {
    pub(crate) bytes: Vec<u8>,
    pub(crate) recognized: Arc<RecognizedDocument>,
    pub(crate) deadline: Instant,
    pub(crate) cancellation: OcrCancellation,
}

pub(crate) struct SearchableOcrCoordinator {
    service: PdfService,
    runner: Arc<OcrProcessRunner>,
}

impl SearchableOcrCoordinator {
    pub(crate) fn new(service: PdfService, runner: OcrProcessRunner) -> Self {
        Self { service, runner: Arc::new(runner) }
    }

    async fn recognize(
        &self,
        document_id: u64,
        revision: u64,
        page_count: usize,
        started: Instant,
        cancellation: &OcrCancellation,
        mut operation: OcrOperation,
    ) -> Result<(RecognizedDocument, OcrOperation), OcrProcessError> {
        macro_rules! finish_try {
            ($value:expr) => {
                match $value { Ok(value) => value, Err(error) => return operation.finish(Err(error)) }
            };
        }
        let mut pages = Vec::with_capacity(page_count);
        let mut expected_characters = Vec::with_capacity(page_count);
        for index in 0..page_count {
            finish_try!(cancellation.ensure_runnable());
            let page = finish_try!(u16::try_from(index).map_err(|_| OcrProcessError::Document("Searchable OCR page is out of range.".into())));
            let request = OcrPageRequest { document_id, revision, page };
            let raster = finish_try!(self.service.ocr_raster(request, cancellation.clone(), operation.worker_hold()).await
                .map_err(OcrProcessError::Document));
            let remaining = finish_try!(MAX_DOCUMENT_RUNTIME.checked_sub(started.elapsed())
                .ok_or(OcrProcessError::TimedOut));
            let runner = self.runner.clone();
            let worker = tauri::async_runtime::spawn_blocking(move || {
                let result = runner.recognize_p6_tsv_admitted_with_timeout(&raster.p6, &operation, remaining);
                (operation, raster, result)
            }).await;
            let worker = match worker {
                Ok(worker) => worker,
                Err(error) => {
                    cancellation.cancel();
                    return Err(OcrProcessError::System(format!("OCR worker failed: {error}")));
                }
            };
            operation = worker.0;
            let raster = worker.1;
            let output = finish_try!(worker.2);
            finish_try!(cancellation.ensure_runnable());
            finish_try!(self.service.validate_ocr_result(request, operation.worker_hold()).await
                .map_err(OcrProcessError::Document));
            let (recognized_width, recognized_height) = output.skew.recognition_size(raster.width, raster.height);
            let mut parsed = finish_try!(parse_tesseract_tsv(output.text.as_bytes(), recognized_width, recognized_height)
                .map_err(OcrProcessError::InvalidInput));
            map_words_to_page(&mut parsed, output.skew, raster.width, raster.height);
            let displayed = finish_try!(map_words_to_display(&parsed, f64::from(raster.page_width), f64::from(raster.page_height))
                .map_err(OcrProcessError::InvalidInput));
            let rgb = finish_try!(p6_rgb(&raster.p6, raster.width, raster.height)
                .map_err(OcrProcessError::InvalidInput));
            // The characters of the recognised words, for the per-page
            // character-multiset check after the copy is reopened.
            expected_characters.push(parsed.words.iter().map(|word| word.text.as_str()).collect::<String>());
            pages.push(SearchableRasterPage {
                page_width: raster.page_width,
                page_height: raster.page_height,
                image_width: raster.width,
                image_height: raster.height,
                rgb,
                words: displayed.into_iter().map(|word| SearchableWord {
                    x: word.x, y: word.y, width: word.width, height: word.height, text: word.text,
                }).collect(),
            });
        }
        if started.elapsed() > MAX_DOCUMENT_RUNTIME { return operation.finish(Err(OcrProcessError::TimedOut)); }
        Ok((RecognizedDocument { pages, expected_characters }, operation))
    }

    async fn prepare(
        &self,
        document_id: u64,
        revision: u64,
        page_count: usize,
        cancellation: OcrCancellation,
    ) -> Result<(PreparedSearchableOcr, OcrOperation), OcrProcessError> {
        if page_count == 0 || page_count > MAX_DOCUMENT_PAGES {
            return Err(OcrProcessError::Document("Searchable OCR supports 1 to 32 current pages.".into()));
        }
        let started = Instant::now();
        let deadline = started + MAX_DOCUMENT_RUNTIME;
        let operation = OcrOperation::try_begin(&cancellation)?;
        // Kept when an earlier try had too little memory to save it.
        let kept = match self.service.kept_searchable_ocr(document_id, revision, None).await {
            Ok(kept) => kept.filter(|kept| kept.pages.len() == page_count),
            Err(error) => return operation.finish(Err(OcrProcessError::Document(error))),
        };
        let (recognized, operation) = match kept {
            Some(kept) => (kept, operation),
            None => {
                let (recognized, operation) = self.recognize(document_id, revision, page_count, started, &cancellation, operation).await?;
                (Arc::new(recognized), operation)
            }
        };
        let bytes = match write_searchable_pdf(&recognized.pages) {
            Ok(bytes) => bytes,
            Err(error) => {
                let Some(message) = low_memory(&error) else { return operation.finish(Err(OcrProcessError::InvalidInput(error))) };
                let kept = self.service.kept_searchable_ocr(document_id, revision, Some(recognized)).await.is_ok_and(|kept| kept.is_some());
                return operation.finish(Err(OcrProcessError::Document(if kept { format!("{message} {RESULT_KEPT}") } else { message.to_owned() })));
            }
        };
        if Instant::now() >= deadline { return operation.finish(Err(OcrProcessError::TimedOut)); }
        if let Err(error) = cancellation.ensure_runnable() { return operation.finish(Err(error)); }
        Ok((PreparedSearchableOcr { bytes, recognized, deadline, cancellation }, operation))
    }

    pub(crate) async fn create(
        &self,
        document_id: u64,
        revision: u64,
        page_count: usize,
        path: std::path::PathBuf,
        cancellation: OcrCancellation,
    ) -> Result<crate::service::SavedCopy, OcrProcessError> {
        let (prepared, operation) = self.prepare(document_id, revision, page_count, cancellation).await?;
        let result = self.service.publish_searchable_ocr(document_id, revision, path, prepared).await.map_err(OcrProcessError::Document);
        operation.finish_committed(result)
    }
}

fn p6_rgb(input: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let header = format!("P6\n{width} {height}\n255\n");
    let pixels = input.strip_prefix(header.as_bytes()).ok_or("OCR raster P6 header is inconsistent")?;
    let expected = usize::try_from(u64::from(width).checked_mul(u64::from(height)).and_then(|value| value.checked_mul(3)).ok_or("OCR raster length overflows")?)
        .map_err(|_| "OCR raster length overflows")?;
    if pixels.len() != expected { return Err("OCR raster P6 length is inconsistent".into()); }
    Ok(pixels.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine here cannot run, so every copy that is saved was made from the kept result.
    #[test]
    fn a_result_that_memory_was_too_short_for_is_saved_by_the_next_try_without_ocr() {
        let _serial = crate::ocr_process::test_lock();
        let service = PdfService::start(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
        let coordinator = SearchableOcrCoordinator::new(service.clone(), OcrProcessRunner::that_cannot_run());
        let folder = tempfile::tempdir().unwrap();
        let page = |word: &str| SearchableRasterPage {
            page_width: 100.0, page_height: 100.0, image_width: 10, image_height: 10, rgb: vec![255; 300],
            words: vec![SearchableWord { x: 10.0, y: 10.0, width: 50.0, height: 12.0, text: word.into() }],
        };
        let source = folder.path().join("source.pdf");
        std::fs::write(&source, write_searchable_pdf(&[page("Source")]).unwrap()).unwrap();
        let bytes = write_searchable_pdf(&[page("Hello")]).unwrap();
        let prepared = || PreparedSearchableOcr {
            bytes: bytes.clone(), recognized: Arc::new(RecognizedDocument { pages: vec![page("Hello")], expected_characters: vec!["Hello".into()] }),
            deadline: Instant::now() + Duration::from_secs(120), cancellation: OcrCancellation::default(),
        };
        let open = || { let opened = tauri::async_runtime::block_on(service.open(source.clone())).unwrap().ocr_request(0); (opened.document_id, opened.revision) };
        let (id, revision) = open();
        let output = |name: &str| folder.path().join(name);
        let create = |id, revision, name: &str| tauri::async_runtime::block_on(coordinator.create(id, revision, 1, output(name), OcrCancellation::default()));
        let publish = |id, revision, name: &str| tauri::async_runtime::block_on(service.publish_searchable_ocr(id, revision, output(name), prepared())).map_err(OcrProcessError::Document);
        let ends_kept = |result: Result<crate::service::SavedCopy, OcrProcessError>| {
            let Err(OcrProcessError::Document(message)) = result else { panic!("not a refusal") };
            assert_eq!(message, format!("There is not enough memory right now to read this PDF. Close other files or programs, then try again. Nothing was changed. {RESULT_KEPT}"));
        };
        assert!(create(id, revision, "none.pdf").is_err(), "nothing is kept yet, and the engine cannot run");

        let short = crate::load_budget::lowered::no_memory_left(&bytes);
        ends_kept(publish(id, revision, "a.pdf"));
        // Still too little memory: the copy is not even written, and the result stays.
        ends_kept(create(id, revision, "a.pdf"));
        assert!(!output("a.pdf").exists());
        drop(short);
        // A name that is taken does not cost the result either.
        std::fs::write(output("taken.pdf"), b"mine").unwrap();
        assert!(create(id, revision, "taken.pdf").is_err());
        assert_eq!(std::fs::read(output("taken.pdf")).unwrap(), b"mine");
        let cancelled = OcrCancellation::default();
        assert!(cancelled.cancel());
        assert!(tauri::async_runtime::block_on(coordinator.create(id, revision, 1, output("a.pdf"), cancelled)).is_err());
        let saved = create(id, revision, "a.pdf").unwrap();
        assert_eq!(std::fs::read(output("a.pdf")).unwrap(), bytes);
        let text = tauri::async_runtime::block_on(service.text(saved.document.id, 0, 0)).unwrap();
        assert_eq!(text.trim(), "Hello");
        assert!(create(id, revision, "b.pdf").is_err(), "once saved it is no longer kept");

        // A change to the document drops it, and so does closing it.
        let short = crate::load_budget::lowered::no_memory_left(&bytes);
        ends_kept(publish(id, revision, "b.pdf"));
        let kept = |id, revision| tauri::async_runtime::block_on(service.kept_searchable_ocr(id, revision, None)).unwrap().is_some();
        assert!(kept(id, revision));
        let changed = tauri::async_runtime::block_on(service.edit(id, crate::editor::PageEdit::Rotate { pages: vec![0], clockwise: true }, 0)).unwrap();
        assert!(!kept(id, revision) && !kept(id, changed.revision));
        let (other, revision) = open();
        ends_kept(publish(other, revision, "b.pdf"));
        assert!(kept(other, revision) && !kept(id, revision));
        // One place: the latest result takes it. A try for a version that is gone is not kept, says nothing of it and takes nothing away.
        let (latest, revision) = open();
        ends_kept(publish(latest, revision, "b.pdf"));
        assert!(kept(latest, revision) && !kept(other, revision));
        let Err(OcrProcessError::Document(message)) = publish(id, revision, "b.pdf") else { panic!("not a refusal") };
        assert!(message.ends_with("Nothing was changed."), "{message}");
        assert!(kept(latest, revision));
        tauri::async_runtime::block_on(service.close(latest)).unwrap();
        assert!(!kept(latest, revision));
        tauri::async_runtime::block_on(service.close(other)).unwrap();
        assert!(!kept(other, revision));
        drop(short);
        assert!(!output("b.pdf").exists());

        // No room for one more open PDF keeps it too.
        let (full, revision) = open();
        *crate::service::NO_ROOM_FOR.lock().unwrap() = Some(output("full.pdf"));
        let refused = publish(full, revision, "full.pdf");
        *crate::service::NO_ROOM_FOR.lock().unwrap() = None;
        let Err(OcrProcessError::Document(message)) = refused else { panic!("not a refusal") };
        assert!(message.contains("PDFs can be open at once.") && message.ends_with(RESULT_KEPT), "{message}");
        assert!(!output("full.pdf").exists());
        let copy = create(full, revision, "full.pdf").unwrap();
        assert_eq!(std::fs::read(output("full.pdf")).unwrap(), bytes);
        for id in [full, copy.document.id] { tauri::async_runtime::block_on(service.close(id)).unwrap(); }
        for id in [id, saved.document.id] { tauri::async_runtime::block_on(service.close(id)).unwrap(); }
    }

    fn smoke_png(pnm: &std::path::Path, png_path: &std::path::Path) {
        let p6 = std::fs::read(pnm).unwrap();
        let mut lines = p6.splitn(4, |byte| *byte == 10);
        assert_eq!(lines.next(), Some(b"P6".as_slice()));
        let dimensions = std::str::from_utf8(lines.next().unwrap()).unwrap().split_once(' ').unwrap();
        assert_eq!(lines.next(), Some(b"255".as_slice()));
        let (width, height): (u32, u32) = (dimensions.0.parse().unwrap(), dimensions.1.parse().unwrap());
        let mut encoder = png::Encoder::new(std::fs::File::create(png_path).unwrap(), width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(lines.next().unwrap()).unwrap();
        writer.finish().unwrap();
    }

    #[test]
    #[ignore = "needs PDF_WORKSTATION_OCR_SETUP_ROOT pointing at a scripts/setup-ocr.ps1 output root"]
    fn real_engine_creates_searchable_copies_that_pdfium_extracts() {
        let Some(setup) = crate::ocr_test_support::require_local_setup("real_engine_creates_searchable_copies_that_pdfium_extracts") else { return; };
        let _serial = crate::ocr_process::test_lock();
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let service = PdfService::start(root.join("resources/pdfium/bin/pdfium.dll"));
        let runner = OcrProcessRunner::new(
            setup.root.join("engine/bin/tesseract.exe"),
            setup.root.join("engine/tessdata"),
            setup.engine,
        ).unwrap();
        let coordinator = SearchableOcrCoordinator::new(service.clone(), runner);
        let folder = tempfile::tempdir().unwrap();
        let png_path = folder.path().join("known-text.png");
        smoke_png(&setup.smoke_pnm(), &png_path);
        let scan = folder.path().join("known-text-scan.pdf");
        crate::image_pdf::prepare_and_write(
            &png_path,
            &scan,
            crate::image_pdf::ImagePdfOptions {
                page_size: crate::image_pdf::ImagePdfPageSize::Letter,
                orientation: crate::image_pdf::ImagePdfOrientation::Landscape,
                margin_points: 24.0,
            },
            |_| Ok(()),
        ).unwrap();
        let cases = [
            ("known-text-scan", scan, vec!["Receipt", "#A-17:", "Coffee", "&", "Tea,", "$12.50.", "Mixed", "case:", "3rd", "Avenue;", "ready."]),
            ("repo-fixture", root.join("tests/fixtures/reportlab-plain-fields.pdf"), vec!["Independent", "AcroForm", "compatibility", "fixture"]),
        ];
        for (name, source, expected) in cases {
            let opened = tauri::async_runtime::block_on(service.open(source)).unwrap();
            let request = opened.ocr_request(0);
            let output = folder.path().join(format!("{name}-searchable.pdf"));
            tauri::async_runtime::block_on(coordinator.create(request.document_id, request.revision, 1, output.clone(), OcrCancellation::default()))
                .unwrap_or_else(|error| panic!("{name}: {error:?}"));
            let reopened = tauri::async_runtime::block_on(service.open(output)).unwrap();
            let reopened_request = reopened.ocr_request(0);
            let text = tauri::async_runtime::block_on(service.text(reopened_request.document_id, 0, reopened_request.revision)).unwrap();
            eprintln!("{name}: PDFium extracted {text:?}");
            let extracted = text.split_whitespace().collect::<std::collections::HashSet<_>>();
            for word in expected {
                assert!(extracted.contains(word), "{name}: PDFium text {text:?} lacks {word:?}");
            }
            tauri::async_runtime::block_on(service.close(request.document_id)).unwrap();
            tauri::async_runtime::block_on(service.close(reopened_request.document_id)).unwrap();
        }
    }

    /// Evidence, not a gate: each `*.png` in `SM4_SEARCHABLE_PAGES_DIR` (read
    /// only) is placed on a Letter page, then saved through the full
    /// searchable-copy path (render, engine, parse, write, reopen checks).
    #[test]
    #[ignore = "measurement: needs the OCR setup root and SM4_SEARCHABLE_PAGES_DIR"]
    fn scan_pages_save_through_the_searchable_copy_path() {
        let Some(setup) = crate::ocr_test_support::require_local_setup("scan_pages_save_through_the_searchable_copy_path") else { return; };
        let Some(input) = std::env::var_os("SM4_SEARCHABLE_PAGES_DIR") else { return; };
        let _serial = crate::ocr_process::test_lock();
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let service = PdfService::start(root.join("resources/pdfium/bin/pdfium.dll"));
        let runner = OcrProcessRunner::new(setup.root.join("engine/bin/tesseract.exe"), setup.root.join("engine/tessdata"), setup.engine).unwrap();
        let coordinator = SearchableOcrCoordinator::new(service.clone(), runner);
        let folder = tempfile::tempdir().unwrap();
        let mut pages = std::fs::read_dir(&input).unwrap().map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "png")).collect::<Vec<_>>();
        pages.sort();
        let mut saved = 0;
        for png in &pages {
            let stem = png.file_stem().unwrap().to_string_lossy().into_owned();
            let scan = folder.path().join(format!("{stem}.pdf"));
            crate::image_pdf::prepare_and_write(png, &scan, crate::image_pdf::ImagePdfOptions {
                page_size: crate::image_pdf::ImagePdfPageSize::Letter,
                orientation: crate::image_pdf::ImagePdfOrientation::Auto,
                margin_points: 0.0,
            }, |_| Ok(())).unwrap();
            let opened = tauri::async_runtime::block_on(service.open(scan)).unwrap();
            let request = opened.ocr_request(0);
            let output = folder.path().join(format!("{stem}-searchable.pdf"));
            match tauri::async_runtime::block_on(coordinator.create(request.document_id, request.revision, 1, output, OcrCancellation::default())) {
                Ok(_) => { saved += 1; println!("SM4_SAVE {stem} saved"); }
                Err(error) => println!("SM4_SAVE {stem} failed: {error:?}"),
            }
            tauri::async_runtime::block_on(service.close(request.document_id)).unwrap();
        }
        println!("SM4_SAVE {saved} of {} pages saved", pages.len());
    }
}
