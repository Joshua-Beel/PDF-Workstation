use super::*;
use crate::object_numbers::{CEILING, TOO_HIGH};
use crate::object_numbers_tests::{pdf, two_pages};

fn direct<T>(service: &PdfService, request: impl FnOnce(Reply<T>) -> Request) -> Result<T, String> {
    let (reply, receiver) = oneshot::channel();
    service.sender.send(request(reply)).map_err(|error| error.to_string())?;
    receiver.blocking_recv().map_err(|error| error.to_string())?
}

/// The ceiling is about copies of source objects. Output built from page pixels has none, so it stays available.
#[test]
fn page_images_redaction_and_ocr_work_above_the_ceiling_and_copies_refuse() {
    let service = PdfService::start(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium/bin/pdfium.dll"));
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source.pdf"); std::fs::write(&source, pdf(&two_pages(CEILING + 1, "", ""), None)).unwrap();
    let info = direct(&service, |reply| Request::Open(source.clone(), reply)).map(ReplyLease::accept).unwrap();
    let mut refused = Vec::new();
    let mut check = |name: &str, result: Result<(), String>| if let Err(error) = result { refused.push(format!("{name}: {error}")); };

    let png = folder.path().join("page.png");
    check("page image", direct(&service, |reply| Request::ExportPageImage(info.id, info.revision, 1, 72, PageImageFormat::Png, png.clone(), reply)).map(|_| ()));
    let redacted = folder.path().join("redacted.pdf");
    let job = crate::redaction_job::JobRequest {
        id: info.id, revision: info.revision, destination: redacted.clone(), text: None, reviewed: crate::redaction_job::Reviewed::Unchecked,
        marks: vec![crate::redaction_job::PageMarks { page: 1, rectangles: vec![crate::raster_redaction::RasterRedactionRect { x: 10.0, y: 10.0, width: 20.0, height: 20.0 }] }],
    };
    let control = std::sync::Arc::new(crate::redaction_job::Control::new());
    check("redaction", crate::redaction_job::tests::run(&service, &folder.path().join("app").join(crate::redaction_job::ROOT_NAME), job, &control, &|_| Ok(())).map(|_| ()));
    #[cfg(windows)]
    {
        check("searchable OCR", direct(&service, |reply| Request::PreflightSearchableOcr(info.id, info.revision, reply)).map(|_| ()));
        check("large searchable OCR", direct(&service, |reply| Request::OcrJobSource(info.id, info.revision, reply)).map(|_| ()));
    }
    assert!(refused.is_empty(), "{refused:#?}");
    assert!(png.exists());
    let copy = lopdf::Document::load(&redacted).unwrap();
    assert_eq!(copy.get_pages().len(), 2);
    assert!(copy.objects.keys().all(|id| id.0 < 100), "the redacted copy has its own numbers");

    let saved = folder.path().join("copy.pdf");
    assert_eq!(direct(&service, |reply| Request::Save(info.id, None, saved.clone(), reply)).err().unwrap(), TOO_HIGH);
    assert!(!saved.exists());
    #[cfg(windows)]
    {
        assert_eq!(direct(&service, |reply| Request::InspectImageReplacement(info.id, info.revision, 1, reply)).err().unwrap(), TOO_HIGH);
        assert_eq!(direct(&service, |reply| Request::InspectTextReplacement(info.id, info.revision, 1, reply)).err().unwrap(), TOO_HIGH);
    }
}