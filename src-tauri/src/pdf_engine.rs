//! The PDF engine boundary (helper step 2).
//!
//! Everything the pdf-worker in `service.rs` asks PDFium to do goes through [`PdfEngine`] (load a
//! document) and [`EngineDocument`] (everything done with a loaded document). The only
//! implementation today is [`InProcessEngine`], which runs PDFium in this process exactly as the
//! worker did before the boundary existed. A later step adds a second implementation that forwards
//! the same calls to the memory-capped helper process, so every method takes and returns owned,
//! plain data (page plans, sizes, strings, DTOs), never a PDFium handle.
//!
//! Bitmaps the caller keeps are rendered into a caller-provided buffer
//! ([`EngineDocument::render_bgra_into`]) so a shared-memory section can stand in for the buffer
//! later; the caller computes and validates the pixel size before asking.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::PathBuf;
use pdfium_render::prelude::*;
use serde::Serialize;
use crate::editor::{CropBox, PageSpec};

#[derive(Clone, Serialize)]
#[cfg_attr(test, derive(Debug))]
pub struct PageSize { pub(crate) width: f32, pub(crate) height: f32 }

/// A failed load. `Display` is the engine's own message, unchanged.
#[derive(Debug)]
pub(crate) struct LoadError { password: bool, message: String }
impl LoadError {
    /// The document is encrypted and the password (or no password) was not accepted.
    pub(crate) fn is_password(&self) -> bool { self.password }
    /// A load error reported by another engine implementation (the helper process).
    pub(crate) fn new(password: bool, message: String) -> Self { Self { password, message } }
}
impl std::fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { formatter.write_str(&self.message) }
}
impl From<PdfiumError> for LoadError {
    fn from(error: PdfiumError) -> Self {
        Self { password: matches!(error, PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)), message: error.to_string() }
    }
}

/// Which page a call addresses: a page of the current plan (source page with the plan's crop and
/// extra rotation applied for the duration of the call), or a source page as stored in the file.
#[derive(Clone, Copy)]
pub(crate) enum PageTarget<'s> { Planned(&'s PageSpec), Source(usize) }

/// A failed text read; each variant carries the engine's message unchanged.
#[derive(Debug)]
pub(crate) enum TextError { Page(String), Text(String), Bounds(String) }
impl From<TextError> for String {
    fn from(error: TextError) -> Self { match error { TextError::Page(message) | TextError::Text(message) | TextError::Bounds(message) => message } }
}

/// A page's visible text for comparing. `text` is what [`EngineDocument::visible_text`] gives, with each hyphen that
/// PDFium took out at a line end put back as a hyphen and a line break. `reliable` is false when the page has a
/// character whose meaning PDFium does not know: it can look like an ordinary letter, or be left out of `text`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ComparableText { pub(crate) text: String, pub(crate) reliable: bool }

/// Render flags for [`EngineDocument::render_bgra_into`]. Both clear to white first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RenderMode {
    /// Annotations, form data and print quality (print, page-image export, OCR input).
    Print,
    /// Exactly the viewer's flags ([`EngineDocument::render_viewer_png`]): annotations and form data
    /// as displayed, no `FPDF_PRINTING`, so optional content and annotation flags resolve as on
    /// screen. Raster redaction uses it so the copy shows what the user saw and marked.
    Viewer,
    /// pdfium-render's defaults (output validation, pixel comparisons). These draw annotations and form values.
    Plain,
    /// The page's own content alone as the screen shows it: no annotations and no form values. The searchable copy
    /// recognises this.
    Content,
    /// The page's own content alone as it prints.
    PrintContent,
}

/// A failed BGRA render. `Page`: the page could not be prepared; `Render`: the engine refused the
/// render; `Format`: the bitmap format could not be read; `Layout`: the bitmap does not match the
/// requested size or format. Messages are the engine's own.
#[derive(Debug)]
pub(crate) enum RenderError { Page(String), Render(String), Format(String), Layout }

/// A failed output probe ([`EngineDocument::thumbnail_check`]).
#[derive(Debug)]
pub(crate) enum ProbeError { Read(String), Render(String) }

/// `width * height * 4`, the BGRA buffer size for a render.
pub(crate) fn bgra_len(width: u32, height: u32) -> Option<usize> {
    usize::try_from(u64::from(width) * u64::from(height) * 4).ok()
}

/// A viewer render, PNG-encoded, with the bitmap's pixel size.
pub(crate) struct RenderedPng { pub(crate) png: Vec<u8>, pub(crate) width: u32, pub(crate) height: u32 }

/// One outline entry as the engine reads it; the worker maps it onto the current page plan.
pub(crate) struct EngineBookmark {
    pub(crate) title: Option<String>,
    pub(crate) depth: usize,
    pub(crate) page_index: Option<usize>,
    pub(crate) destination: Option<crate::bookmark_destinations::BookmarkDestination>,
}

pub(crate) trait PdfEngine {
    type Document<'a>: EngineDocument where Self: 'a;
    fn load_from_vec(&self, bytes: Vec<u8>, password: Option<&str>) -> Result<Self::Document<'_>, LoadError>;
    fn load_from_slice<'a>(&'a self, bytes: &'a [u8], password: Option<&str>) -> Result<Self::Document<'a>, LoadError>;
    /// Loads an open document's source. In process PDFium reads the session's own buffer (no second copy).
    fn load_shared(&self, bytes: &crate::editor::SourceBytes, password: Option<&str>) -> Result<Self::Document<'_>, LoadError> {
        self.load_from_vec(bytes.to_vec(), password)
    }
    /// The user's "Try again" after the engine stopped itself (helper crash loop). No-op in process.
    fn reset_after_stop(&self) {}
}

pub(crate) trait EngineDocument {
    fn page_count(&self) -> usize;
    /// Every page's size in points; refuses empty, oversized (> 65,536 pages) and degenerate documents.
    fn page_sizes(&self) -> Result<Vec<PageSize>, String>;
    /// No security handler (not encrypted, no permission restrictions).
    fn is_unprotected(&self) -> bool;
    /// PDFium's own copy/extract permission (`FPDF_GetDocPermissions` bit 5) under the security handler
    /// PDFium chose, read once at load. The text gate requires this and lopdf's view to agree (see `service.rs`).
    fn text_extraction_allowed(&self) -> bool;
    /// Displayed width and height in points of a planned page (crop and rotation applied).
    fn planned_page_size(&self, spec: &PageSpec) -> Result<(f32, f32), String>;
    /// The viewer render: `width` pixels wide, at most 5,000 high, annotations on, PNG-encoded.
    fn render_viewer_png(&self, spec: &PageSpec, width: i32) -> Result<RenderedPng, String>;
    /// Text inside the page's bounding box.
    fn visible_text(&self, target: PageTarget<'_>) -> Result<String, TextError>;
    /// The box of every character on an original page, wherever it lies and whether it is drawn or not: left, bottom,
    /// right and top in page space, covering both the glyph and the space it takes up. No text is returned.
    fn character_boxes(&self, index: usize) -> Result<Vec<[f32; 4]>, String>;
    /// The same text for the comparison, with what PDFium knows about each character.
    fn comparable_text(&self, target: PageTarget<'_>) -> Result<ComparableText, TextError>;
    fn text_geometry(&self, target: PageTarget<'_>, id: u64, index: u16, revision: u64) -> Result<crate::text_geometry::PageTextGeometry, String>;
    /// Visits up to `limit` outline entries in document order until `visit` breaks or fails.
    fn bookmarks(&self, limit: usize, visit: &mut dyn FnMut(EngineBookmark) -> Result<ControlFlow<()>, String>) -> Result<(), String>;
    /// The destination view of a planned page (for bookmarks whose destination needs one).
    fn bookmark_page_view(&self, spec: &PageSpec) -> Result<Option<crate::bookmark_destinations::DestinationView>, String>;
    fn properties(&self, source_size_bytes: usize, current_page_dimensions: &[(f32, f32)]) -> Result<crate::document_properties::DocumentProperties, String>;
    #[cfg(test)]
    fn engine_page_labels(&self) -> Vec<Option<String>>;
    /// Text geometry plus the source-space bounds a text highlight needs.
    fn text_geometry_with_source(&self, target: PageTarget<'_>, id: u64, index: u16, revision: u64) -> Result<crate::text_geometry::InspectedGeometry, String>;
    /// Maps a rectangle given as fractions of the displayed planned page to a source-space crop box.
    fn displayed_crop(&self, spec: &PageSpec, rect: crate::service::CropRect) -> Result<CropBox, String>;
    /// Maps source-space rectangles to fractions of the displayed planned page; `None` where one is not visible.
    fn displayed_note_rects(&self, spec: &PageSpec, rects: &[CropBox]) -> Result<Vec<Option<crate::comments::DisplayRect>>, String>;
    /// The engine's own reading of every form field the parser found, keyed by field name, or `None`
    /// when the engine disagrees with the parser's structure.
    fn form_values(&self, fields: &[crate::forms::FormField]) -> Option<HashMap<String, Option<String>>>;
    /// Size in points of a source page as stored (no plan applied).
    fn source_page_size(&self, index: usize) -> Result<(f32, f32), String>;
    /// Renders a source page into a 64-pixel box; `Ok(false)` when the bitmap is empty.
    fn thumbnail_check(&self, index: usize) -> Result<bool, ProbeError>;
    /// Renders a page at exactly `width` x `height` pixels, BGRA, into `out`, which must be exactly
    /// [`bgra_len`] bytes (otherwise `Layout`). The engine never chooses the buffer size.
    fn render_bgra_into(&self, target: PageTarget<'_>, mode: RenderMode, width: u32, height: u32, out: &mut [u8]) -> Result<(), RenderError>;
    /// Every character of a source page with its box, or `None` when there are more than `limit`.
    fn placed_characters(&self, page: usize, limit: usize) -> Result<Option<Vec<crate::text_geometry::PlacedCharacter>>, String>;
    /// The user's "Try again" for a document the engine set aside after a failure. No-op in process.
    fn retry(&self) {}
    /// Lets go of what reading for a comparison kept.
    fn end_comparison(&self) {}
}

/// PDFium in this process.
/// `raw` is a second binding to the same loaded library, kept only for what pdfium-render does not expose: the raw
/// permission bits (it reports bit 10, not bit 5, for revision 3 and later) and characters without a known meaning
/// (`FPDFText_HasUnicodeMapError`). It must be taken
/// before `Pdfium::new`, which refuses any later binding.
pub(crate) struct InProcessEngine { pdfium: Pdfium, raw: Box<dyn PdfiumLibraryBindings> }
impl InProcessEngine {
    pub(crate) fn bind(library: PathBuf) -> Result<Self, String> {
        let start = |error: PdfiumError| format!("PDF engine could not start: {error}");
        let raw = Pdfium::bind_to_library(&library).map_err(start)?;
        let pdfium = Pdfium::bind_to_library(library).map(Pdfium::new).map_err(start)?;
        Ok(Self { pdfium, raw })
    }
    fn document<'a>(&'a self, inner: PdfDocument<'a>) -> InProcessDocument<'a> {
        let handle = self.raw.get_handle_from_document(&inner);
        let bits = unsafe { self.raw.FPDF_GetDocPermissions(handle) } as u64;
        InProcessDocument { inner, raw: &*self.raw, text_extraction_allowed: extraction_bits_allow(bits), _source: None, pdfium: &self.pdfium, reader: std::cell::RefCell::new(None), reader_pages: std::cell::Cell::new(READER_PAGES), no_reader: std::cell::Cell::new(false) }
    }
}

/// `/P` bits are numbered from 1 (PDF 32000-1 table 22), so bit 5 is mask 0x10 and bit 10 is mask 0x200.
/// Bit 5 (0x10, copy or extract text and graphics), the bit lopdf's `COPYABLE` reads, has that meaning in every
/// standard handler revision (R2-R6), so the revision (`FPDF_GetSecurityHandlerRevision`) does not change the rule:
/// without an `/Encrypt` dictionary (revision -1) or when the owner password unlocked the file PDFium reports every
/// bit; otherwise the bits are the `/P` of the `/Encrypt` dictionary PDFium resolved. Bit 10 (0x200, extraction for
/// accessibility, R3+), which pdfium-render's `can_extract_text_and_graphics` reads, is not enough.
pub(crate) fn extraction_bits_allow(bits: u64) -> bool { bits & 0x10 != 0 }

impl PdfEngine for InProcessEngine {
    type Document<'a> = InProcessDocument<'a>;
    fn load_from_vec(&self, bytes: Vec<u8>, password: Option<&str>) -> Result<InProcessDocument<'_>, LoadError> {
        Ok(self.document(self.pdfium.load_pdf_from_byte_vec(bytes, password)?))
    }
    fn load_from_slice<'a>(&'a self, bytes: &'a [u8], password: Option<&str>) -> Result<InProcessDocument<'a>, LoadError> {
        Ok(self.document(self.pdfium.load_pdf_from_byte_slice(bytes, password)?))
    }
    fn load_shared(&self, bytes: &crate::editor::SourceBytes, password: Option<&str>) -> Result<InProcessDocument<'_>, LoadError> {
        let source = bytes.clone();
        // SAFETY: PDFium reads this view for as long as the document is open. It points into the heap buffer of
        // `source`, which is immutable (`SourceBytes` hands out no mutable access) and never moves, and which the
        // returned document owns in `_source`. `_source` is declared after `inner`, so it is dropped only after
        // `inner` has closed the PDFium document; `inner` is private and never moved out of the document.
        let view: &[u8] = unsafe { std::slice::from_raw_parts(source.as_ptr(), source.len()) };
        let mut document = self.document(self.pdfium.load_pdf_from_byte_slice(view, password)?);
        document._source = Some(source);
        Ok(document)
    }
}

/// PDFium writes U+0002 where it takes out a hyphen at a line end, but a glyph can also come out as U+0002. Only
/// `FPDFText_IsHyphen` tells them apart. One that is not a hyphen, anywhere on the page, leaves them all as they
/// are, and the comparison then treats the page as not reliable.
fn comparable_text(raw: &dyn PdfiumLibraryBindings, page: &PdfPage<'_>, visible: PdfRect) -> Result<ComparableText, TextError> {
    // SAFETY: the page is open for the whole call, the text page is closed once at the end, and the buffer is as long
    // as PDFium is told.
    unsafe {
        let text_page = raw.FPDFText_LoadPage(raw.get_handle_from_page(page));
        if text_page.is_null() { return Err(TextError::Text("The page's text could not be loaded.".into())); }
        let (mut reliable, mut hyphens) = (true, true);
        for index in 0..raw.FPDFText_CountChars(text_page) {
            let value = raw.FPDFText_GetUnicode(text_page, index);
            // PDFium's own line breaks are generated characters; the same codes from the file have no meaning.
            let odd = value == 0 || matches!(value, 1 | 3..=8 | 10..=31 | 127..=159) && raw.FPDFText_IsGenerated(text_page, index) != 1;
            if odd || raw.FPDFText_HasUnicodeMapError(text_page, index) != 0 { reliable = false; }
            if value == 2 && raw.FPDFText_IsHyphen(text_page, index) != 1 { hyphens = false; reliable = false; }
        }
        let (left, top, right, bottom) = (visible.left().value.into(), visible.top().value.into(), visible.right().value.into(), visible.bottom().value.into());
        let length = raw.FPDFText_GetBoundedText(text_page, left, top, right, bottom, std::ptr::null_mut(), 0).max(0);
        let mut buffer = vec![0_u16; length as usize];
        let written = if length == 0 { 0 } else { raw.FPDFText_GetBoundedText(text_page, left, top, right, bottom, buffer.as_mut_ptr(), length) };
        raw.FPDFText_ClosePage(text_page);
        if written != length { return Err(TextError::Text("The page's text could not be read.".into())); }
        let text = String::from_utf16_lossy(&buffer);
        Ok(ComparableText { text: if hyphens { text.replace('\u{2}', "-\r\n") } else { text }, reliable })
    }
}

/// How many pages one [`Reader`] reads. PDFium keeps fonts and other data of every page it has loaded until the
/// document closes. In one scanned file of 43 MiB that was 2.5 GiB after 344 pages, and under 0.2 GiB with 8.
const READER_PAGES: usize = 8;

/// A second PDFium document over the same bytes, for reading many pages without filling the one on screen.
struct Reader<'a> { document: PdfDocument<'a>, pages: usize, opening: std::time::Duration, since: std::time::Instant }

/// A document loaded in this process. Its PDFium handle is private to this module: the worker can
/// reach it only through [`EngineDocument`]. Field order matters: `inner` and `reader` must drop before `_source`.
pub(crate) struct InProcessDocument<'a> { inner: PdfDocument<'a>, reader: std::cell::RefCell<Option<Reader<'a>>>, reader_pages: std::cell::Cell<usize>, no_reader: std::cell::Cell<bool>, pdfium: &'a Pdfium, raw: &'a dyn PdfiumLibraryBindings, text_extraction_allowed: bool, _source: Option<crate::editor::SourceBytes> }

impl<'a> InProcessDocument<'a> {
    /// Whether pdfium-render bound a form-fill environment (`FPDFDOC_InitFormFillEnvironment`) for this document.
    #[cfg(test)]
    pub(crate) fn has_form_handle(&self) -> bool { self.inner.form().is_some() }
    #[cfg(test)]
    pub(crate) fn has_reader(&self) -> bool { self.reader.borrow().is_some() }
    /// The pre-`bb09ea1` way to read sizes (loads every page); kept for the equality test and the perf harness.
    #[cfg(test)]
    pub(crate) fn page_sizes_loading_each_page(&self) -> Result<Vec<(f32, f32)>, String> {
        let all = self.inner.pages();
        (0..all.len()).map(|index| all.get(index).map(|page| (page.width().value, page.height().value)).map_err(|error| error.to_string())).collect()
    }
    /// The page's own content alone, by the same PDFium call as the full render, so the two pictures differ only
    /// by what lies over the content. `out` is exactly [`bgra_len`] bytes.
    fn draw_content(&self, page: &PdfPage<'_>, printing: bool, width: u32, height: u32, out: &mut [u8]) -> Result<(), RenderError> {
        let (wide, high) = (i32::try_from(width).map_err(|_| RenderError::Layout)?, i32::try_from(height).map_err(|_| RenderError::Layout)?);
        let stride = wide.checked_mul(4).ok_or(RenderError::Layout)?;
        const BGRA: i32 = 4;
        const PRINTING: i32 = 0x800;
        let handle = self.raw.get_handle_from_page(page);
        // SAFETY: the page is open for the whole call, `out` holds `height` rows of `stride` bytes (checked by the
        // caller) and outlives the bitmap, which is destroyed before returning.
        unsafe {
            let bitmap = self.raw.FPDFBitmap_CreateEx(wide, high, BGRA, out.as_mut_ptr().cast(), stride);
            if bitmap.is_null() { return Err(RenderError::Render("The page bitmap could not be made.".into())); }
            let _ = self.raw.FPDFBitmap_FillRect(bitmap, 0, 0, wide, high, 0xFFFF_FFFF);
            self.raw.FPDF_RenderPageBitmap(bitmap, handle, 0, 0, wide, high, 0, if printing { PRINTING } else { 0 });
            self.raw.FPDFBitmap_Destroy(bitmap);
        }
        Ok(())
    }

    fn with_target<T>(&self, target: PageTarget<'_>, action: impl FnOnce(&PdfPage<'_>) -> T) -> Result<T, String> { Self::on(&self.inner, target, action) }
    /// As [`Self::with_target`], but through the [`Reader`], which is opened anew after every few pages. A document
    /// without its own bytes, or one that does not open without its password (which is not kept), is read directly.
    fn with_reader<T>(&self, target: PageTarget<'_>, action: impl FnOnce(&PdfPage<'_>) -> T) -> Result<T, String> {
        let mut reader = self.reader.borrow_mut();
        if let Some(full) = reader.take_if(|reader| reader.pages >= self.reader_pages.get()) {
            // Opening a file with very many objects can take longer than reading a few pages.
            if full.opening > full.since.elapsed() / 2 { self.reader_pages.set(self.reader_pages.get().saturating_mul(2)); }
        }
        if reader.is_none() && !self.no_reader.get() { *reader = self.open_reader(); self.no_reader.set(reader.is_none()); }
        let Some(reader) = reader.as_mut() else { return self.with_target(target, action) };
        reader.pages += 1;
        Self::on(&reader.document, target, action)
    }
    fn open_reader(&self) -> Option<Reader<'a>> {
        let source = self._source.as_ref()?;
        let started = std::time::Instant::now();
        // SAFETY: as in `load_shared`. `_source` is dropped after `reader`, and the reader never leaves this document.
        let view: &'a [u8] = unsafe { std::slice::from_raw_parts(source.as_ptr(), source.len()) };
        let document = self.pdfium.load_pdf_from_byte_slice(view, None).ok()?;
        Some(Reader { document, pages: 0, opening: started.elapsed(), since: std::time::Instant::now() })
    }
    fn on<T>(document: &PdfDocument<'_>, target: PageTarget<'_>, action: impl FnOnce(&PdfPage<'_>) -> T) -> Result<T, String> {
        match target {
            PageTarget::Planned(spec) => with_planned_page(document, spec, |page| Ok(action(page))),
            PageTarget::Source(index) => { let page = document.pages().get(index as i32).map_err(|error| format!("Unable to read page {}: {error}", index + 1))?; Ok(action(&page)) }
        }
    }

    /// A viewer render of a planned page at exactly `width` x `height` with the viewer's flags (annotations
    /// and form data as displayed), written in RGBA order (`FPDF_REVERSE_BYTE_ORDER`, as the viewer render's
    /// own bitmap is), into `out` of exactly [`bgra_len`] bytes. The helper renders viewer pages this way into
    /// an app-owned section so the app can PNG-encode them without a channel swap.
    pub(crate) fn render_viewer_rgba_into(&self, spec: &PageSpec, width: u32, height: u32, out: &mut [u8]) -> Result<(), RenderError> {
        if bgra_len(width, height) != Some(out.len()) { return Err(RenderError::Layout); }
        with_planned_page(&self.inner, spec, |page| {
            let settings = PdfRenderConfig::new().set_fixed_size(width as i32, height as i32).set_format(PdfBitmapFormat::BGRA).set_reverse_byte_order(true).clear_before_rendering(true).set_clear_color(PdfColor::WHITE).render_annotations(true);
            let rendered = PdfBitmap::from_bytes(width as i32, height as i32, PdfBitmapFormat::BGRA, out)
                .map_err(|error| RenderError::Render(error.to_string()))
                .and_then(|mut bitmap| page.render_into_bitmap_with_config(&mut bitmap, &settings).map(|()| (bitmap.width(), bitmap.height())).map_err(|error| RenderError::Render(error.to_string())));
            Ok(rendered.and_then(|size| if size == (width as i32, height as i32) { Ok(()) } else { Err(RenderError::Layout) }))
        }).map_err(RenderError::Page)?
    }
}

impl EngineDocument for InProcessDocument<'_> {
    fn placed_characters(&self, page: usize, limit: usize) -> Result<Option<Vec<crate::text_geometry::PlacedCharacter>>, String> {
        self.with_target(PageTarget::Source(page), |page| crate::text_geometry::placed_characters(page, limit))?
    }
    fn page_count(&self) -> usize { self.inner.pages().len() as usize }
    fn page_sizes(&self) -> Result<Vec<PageSize>, String> {
        let pages = self.inner.pages();
        if pages.is_empty() { return Err("This PDF has no pages.".into()); }
        if pages.len() > u16::MAX as i32 + 1 { return Err("This PDF exceeds the supported limit of 65,536 pages.".into()); }
        // FPDF_GetPageSizeByIndexF reads each page's size (rotation applied) without loading the page.
        (0..pages.len()).map(|index| {
            let page = pages.page_size(index).map_err(|error| format!("Unable to read page {}: {error}", index + 1))?;
            let size = PageSize { width: page.width().value, height: page.height().value };
            if !size.width.is_finite() || !size.height.is_finite() || size.width <= 0.0 || size.height <= 0.0 { return Err(format!("Invalid dimensions on page {}.", index + 1)); }
            Ok(size)
        }).collect()
    }
    fn is_unprotected(&self) -> bool { matches!(self.inner.permissions().security_handler_revision(), Ok(PdfSecurityHandlerRevision::Unprotected)) }
    fn text_extraction_allowed(&self) -> bool { self.text_extraction_allowed }
    fn planned_page_size(&self, spec: &PageSpec) -> Result<(f32, f32), String> {
        with_planned_page(&self.inner, spec, |page| Ok((page.width().value, page.height().value)))
    }
    fn render_viewer_png(&self, spec: &PageSpec, width: i32) -> Result<RenderedPng, String> {
        let image = with_planned_page(&self.inner, spec, |page| {
            let bitmap = page.render_with_config(&PdfRenderConfig::new().set_target_width(width).set_maximum_height(5000).render_annotations(true)).map_err(|e| e.to_string())?;
            bitmap.as_image().map_err(|e| e.to_string())
        })?;
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        Ok(RenderedPng { png: bytes.into_inner(), width: image.width(), height: image.height() })
    }
    fn visible_text(&self, target: PageTarget<'_>) -> Result<String, TextError> {
        self.with_target(target, |page| {
            let text = page.text().map_err(|e| TextError::Text(e.to_string()))?;
            let visible = page.boundaries().bounding().map_err(|e| TextError::Bounds(e.to_string()))?.bounds;
            Ok(text.inside_rect(visible))
        }).map_err(TextError::Page)?
    }
    fn character_boxes(&self, index: usize) -> Result<Vec<[f32; 4]>, String> {
        self.with_target(PageTarget::Source(index), |page| {
            let text = page.text().map_err(|error| error.to_string())?;
            let boxes = text.chars().iter().map(|character| {
                let (tight, loose) = (character.tight_bounds().map_err(|error| error.to_string())?, character.loose_bounds().map_err(|error| error.to_string())?);
                Ok([tight.left().value.min(loose.left().value), tight.bottom().value.min(loose.bottom().value), tight.right().value.max(loose.right().value), tight.top().value.max(loose.top().value)])
            }).collect::<Result<Vec<_>, String>>()?;
            // `iter` stops at a character it cannot read, so the count is checked against PDFium's own.
            if boxes.len() == usize::try_from(text.len()).unwrap_or(usize::MAX) && boxes.iter().flatten().all(|value| value.is_finite()) { Ok(boxes) } else { Err("a character has no usable box".into()) }
        })?
    }
    fn comparable_text(&self, target: PageTarget<'_>) -> Result<ComparableText, TextError> {
        self.with_reader(target, |page| {
            let visible = page.boundaries().bounding().map_err(|e| TextError::Bounds(e.to_string()))?.bounds;
            comparable_text(self.raw, page, visible)
        }).map_err(TextError::Page)?
    }
    fn end_comparison(&self) { *self.reader.borrow_mut() = None; self.reader_pages.set(READER_PAGES); self.no_reader.set(false); }
    fn text_geometry(&self, target: PageTarget<'_>, id: u64, index: u16, revision: u64) -> Result<crate::text_geometry::PageTextGeometry, String> {
        self.with_target(target, |page| crate::text_geometry::inspect(page, id, index, revision))?
    }
    fn bookmarks(&self, limit: usize, visit: &mut dyn FnMut(EngineBookmark) -> Result<ControlFlow<()>, String>) -> Result<(), String> {
        let mut depths = HashMap::new();
        for bookmark in self.inner.bookmarks().iter().take(limit) {
            let depth = bookmark.parent().and_then(|parent| depths.get(&parent).copied()).map_or(0, |depth: usize| depth + 1);
            depths.insert(bookmark.clone(), depth);
            let target = bookmark.destination();
            let page_index = target.as_ref().and_then(|destination| destination.page_index().ok()).map(|source| source as usize);
            let destination = target.map(|target| crate::bookmark_destinations::parse(target.view_settings()));
            if visit(EngineBookmark { title: bookmark.title(), depth, page_index, destination })?.is_break() { break; }
        }
        Ok(())
    }
    fn bookmark_page_view(&self, spec: &PageSpec) -> Result<Option<crate::bookmark_destinations::DestinationView>, String> {
        with_planned_page(&self.inner, spec, |planned| {
            let bounds = planned.boundaries().bounding().or_else(|_| planned.boundaries().crop()).or_else(|_| planned.boundaries().media()).map(|boundary| boundary.bounds);
            let (left, bottom) = bounds.map_or((0.0, 0.0), |bounds| (bounds.left().value, bounds.bottom().value));
            Ok(planned.rotation().ok().and_then(|rotation| crate::bookmark_destinations::page_view(left, bottom, planned.width().value, planned.height().value, rotation.as_degrees())))
        })
    }
    fn properties(&self, source_size_bytes: usize, current_page_dimensions: &[(f32, f32)]) -> Result<crate::document_properties::DocumentProperties, String> {
        crate::document_properties::inspect(&self.inner, source_size_bytes, current_page_dimensions)
    }
    #[cfg(test)]
    fn engine_page_labels(&self) -> Vec<Option<String>> { self.inner.pages().iter().map(|page| page.label().map(str::to_owned)).collect() }
    fn text_geometry_with_source(&self, target: PageTarget<'_>, id: u64, index: u16, revision: u64) -> Result<crate::text_geometry::InspectedGeometry, String> {
        self.with_target(target, |page| crate::text_geometry::inspect_with_source(page, id, index, revision))?
    }
    fn displayed_crop(&self, spec: &PageSpec, rect: crate::service::CropRect) -> Result<CropBox, String> {
        with_planned_page(&self.inner, spec, |page| displayed_crop(page, rect))
    }
    fn displayed_note_rects(&self, spec: &PageSpec, rects: &[CropBox]) -> Result<Vec<Option<crate::comments::DisplayRect>>, String> {
        with_planned_page(&self.inner, spec, |page| rects.iter().map(|rect| displayed_note_rect(page, *rect)).collect())
    }
    fn form_values(&self, fields: &[crate::forms::FormField]) -> Option<HashMap<String, Option<String>>> {
        let document = &self.inner;
        document.form()?;
        let expected=fields.iter().map(|field|(field.name.as_str(),field)).collect::<HashMap<_,_>>();
        let mut values=HashMap::new();
        let mut radio_indices:HashMap<&str,HashSet<usize>>=HashMap::new();
        for page in document.pages().iter() {
            for annotation in page.annotations().iter() {
                if let Some(field)=annotation.as_form_field() {
                    let name=field.name()?;let expected=*expected.get(name.as_str())?;
                    if let Some(choice)=&expected.choice {
                        let(options,combo_value)=if choice.presentation=="dropdown"{let actual=field.as_combo_box_field()?;if actual.has_editable_text_box()!=choice.editable||actual.is_multiselect(){return None;}(actual.options(),Some(actual.value()))}else{let actual=field.as_list_box_field()?;if actual.is_multiselect()!=choice.multiple{return None;}(actual.options(),None)};
                        if options.len()!=choice.options.len(){return None;}
                        for(index,option)in choice.options.iter().enumerate(){let actual=options.get(index).ok()?;if actual.index()!=index||actual.label().map(String::as_str)!=Some(option.label.as_str())||actual.is_set()!=(if choice.multiple{choice.selected_option_ids.contains(&option.option_id)}else{choice.selected_option_id.as_ref()==Some(&option.option_id)}){return None;}}
                        // The value comes from what the engine reports as selected, not from the expected field. PDFium's combo API reports the
                        // selected option's label; typed text that matches no option cannot be read through it, so a custom combo value must read
                        // as nothing selected and its text is the one value taken from the expected field.
                        let selected:Vec<&crate::forms::ChoiceOption>=choice.options.iter().enumerate().filter(|(index,_)|options.get(*index).ok().is_some_and(|actual|actual.is_set())).map(|(_,option)|option).collect();
                        if let Some(read)=combo_value{if read.as_deref()!=selected.first().map(|option|option.label.as_str()){return None;}}
                        let value=if selected.is_empty()&&!choice.text.is_empty(){expected.value.clone()}else{selected.iter().map(|option|option.export.as_str()).collect::<Vec<_>>().join("\n")};
                        if values.insert(name,Some(value)).is_some(){return None;}continue;
                    }
                    if let Some(radio)=&expected.radio {
                        let actual=field.as_radio_button_field()?;let index=actual.index_in_group() as usize;let option=radio.options.get(index)?;
                        if !radio_indices.entry(expected.name.as_str()).or_default().insert(index){return None;}
                        let group_value=actual.group_value();let matches=if radio.selected_option_id.is_none(){group_value.as_deref().is_none_or(|value|value.is_empty()||value=="Off")}else{group_value.as_deref()==Some(expected.value.as_str())};
                        // The convenience fallback reports Off == Off as checked for blank groups.
                        // Their canonical parser proof requires every AS Off; verify the engine's
                        // blank group value and full child bijection instead. Selected groups still
                        // require every engine checked state to agree with the selected child.
                        if !matches || radio.selected_option_id.is_some() && actual.is_checked().ok()? != (radio.selected_option_id.as_ref()==Some(&option.option_id)){return None;}
                        values.insert(name,Some(expected.value.clone()));continue;
                    }
                    let value=if expected.checked.is_some() {
                        // pdfium-render 0.9.4 is_checked() recognizes only Yes. Read the actual
                        // engine value and compare with the exact state validated in the source AP.
                        let actual=field.as_checkbox_field()?.group_value()?;
                        let checked=if actual=="Off" {false} else if actual==*expected.on_state.as_ref()? {true} else {return None;};
                        Some(checked.to_string())
                    } else {field.as_text_field()?.value()};
                    if values.insert(name,value).is_some() {return None;}
                }
            }
        }
        if fields.iter().filter_map(|field|field.radio.as_ref().map(|radio|(field.name.as_str(),radio.options.len()))).any(|(name,count)|radio_indices.get(name).is_none_or(|indices|indices.len()!=count)){return None;}
        Some(values)
    }
    fn source_page_size(&self, index: usize) -> Result<(f32, f32), String> {
        let page = self.inner.pages().get(index as i32).map_err(|error| error.to_string())?;
        Ok((page.width().value, page.height().value))
    }
    fn thumbnail_check(&self, index: usize) -> Result<bool, ProbeError> {
        let page = self.inner.pages().get(index as i32).map_err(|error| ProbeError::Read(error.to_string()))?;
        let bitmap = page.render_with_config(&PdfRenderConfig::new().set_target_width(64).set_maximum_height(64)).map_err(|error| ProbeError::Render(error.to_string()))?;
        Ok(bitmap.width() > 0 && bitmap.height() > 0)
    }
    fn render_bgra_into(&self, target: PageTarget<'_>, mode: RenderMode, width: u32, height: u32, out: &mut [u8]) -> Result<(), RenderError> {
        if bgra_len(width, height) != Some(out.len()) { return Err(RenderError::Layout); }
        self.with_target(target, |page| {
            if matches!(mode, RenderMode::Content | RenderMode::PrintContent) { return self.draw_content(page, mode == RenderMode::PrintContent, width, height, out); }
            let config = PdfRenderConfig::new().set_fixed_size(width as i32, height as i32).set_format(PdfBitmapFormat::BGRA).set_reverse_byte_order(false).clear_before_rendering(true).set_clear_color(PdfColor::WHITE);
            let config = match mode { RenderMode::Print => config.render_annotations(true).render_form_data(true).use_print_quality(true), RenderMode::Viewer => config.render_annotations(true), RenderMode::Plain | RenderMode::Content | RenderMode::PrintContent => config };
            let mut bitmap = PdfBitmap::from_bytes(width as i32, height as i32, PdfBitmapFormat::BGRA, out).map_err(|error| RenderError::Render(error.to_string()))?;
            page.render_into_bitmap_with_config(&mut bitmap, &config).map_err(|error| RenderError::Render(error.to_string()))?;
            if bitmap.width() != width as i32 || bitmap.height() != height as i32 { return Err(RenderError::Layout); }
            if bitmap.format().map_err(|error| RenderError::Format(error.to_string()))? != PdfBitmapFormat::BGRA { return Err(RenderError::Layout); }
            Ok(())
        }).map_err(RenderError::Page)?
    }
}

fn displayed_note_rect(page: &PdfPage<'_>, rect: CropBox) -> Result<Option<crate::comments::DisplayRect>, String> {
    const SIZE: i32 = 1_000_000;
    let config = PdfRenderConfig::new().set_fixed_size(SIZE, SIZE); let mut points = Vec::with_capacity(4);
    for (x, y) in [(rect.left, rect.bottom), (rect.left, rect.top), (rect.right, rect.bottom), (rect.right, rect.top)] {
        points.push(page.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), &config).map_err(|error| error.to_string())?);
    }
    let x = (points.iter().map(|point| point.0).min().unwrap() as f64 / SIZE as f64).max(0.0);
    let y = (points.iter().map(|point| point.1).min().unwrap() as f64 / SIZE as f64).max(0.0);
    let right = (points.iter().map(|point| point.0).max().unwrap() as f64 / SIZE as f64).min(1.0);
    let bottom = (points.iter().map(|point| point.1).max().unwrap() as f64 / SIZE as f64).min(1.0);
    Ok((right > x && bottom > y).then_some(crate::comments::DisplayRect { x, y, width: right - x, height: bottom - y }))
}

fn displayed_crop(page: &PdfPage<'_>, rect: crate::service::CropRect) -> Result<CropBox, String> {
    if ![rect.x, rect.y, rect.width, rect.height].iter().all(|value| value.is_finite()) || rect.x < 0.0 || rect.y < 0.0 || rect.width <= 0.0 || rect.height <= 0.0 || rect.x + rect.width > 1.0 + 1e-12 || rect.y + rect.height > 1.0 + 1e-12 {
        return Err("Choose a nonempty crop rectangle within the current page.".into());
    }
    let bounds = page.boundaries().bounding().map_err(|error| error.to_string())?.bounds;
    let visible = CropBox { left: bounds.left().value, bottom: bounds.bottom().value, right: bounds.right().value, top: bounds.top().value };
    if rect.x == 0.0 && rect.y == 0.0 && rect.width == 1.0 && rect.height == 1.0 { visible.validate_within(visible)?; return Ok(visible); }
    const SIZE: i32 = 1_000_000;
    let config = PdfRenderConfig::new().set_fixed_size(SIZE, SIZE);
    // DeviceToPage takes integer pixels. Interpolate its page corners in f64 so a one-point crop is not rounded to a smaller pixel cell.
    let mut page_corners = [(0.0_f64, 0.0_f64); 4];
    for (index, (x, y)) in [(0, 0), (SIZE, 0), (0, SIZE), (SIZE, SIZE)].into_iter().enumerate() {
        let (x, y) = page.pixels_to_points(x, y, &config).map_err(|error| error.to_string())?;
        if !x.value.is_finite() || !y.value.is_finite() { return Err("The crop could not be mapped to the source page.".into()); }
        page_corners[index] = (f64::from(x.value), f64::from(y.value));
    }
    let mut crop = CropBox { left: f32::INFINITY, bottom: f32::INFINITY, right: f32::NEG_INFINITY, top: f32::NEG_INFINITY };
    for (x, y) in [(rect.x, rect.y), (rect.x + rect.width, rect.y), (rect.x, rect.y + rect.height), (rect.x + rect.width, rect.y + rect.height)] {
        let (x, y) = (x.min(1.0), y.min(1.0));
        let weights = [(1.0 - x) * (1.0 - y), x * (1.0 - y), (1.0 - x) * y, x * y];
        let point = weights.into_iter().zip(page_corners).fold((0.0, 0.0), |(x, y), (weight, (corner_x, corner_y))| (x + weight * corner_x, y + weight * corner_y));
        crop.left = crop.left.min(point.0 as f32); crop.bottom = crop.bottom.min(point.1 as f32); crop.right = crop.right.max(point.0 as f32); crop.top = crop.top.max(point.1 as f32);
    }
    crop.left = crop.left.max(visible.left); crop.bottom = crop.bottom.max(visible.bottom); crop.right = crop.right.min(visible.right); crop.top = crop.top.min(visible.top);
    crop.validate_within(visible)?;
    Ok(crop)
}

/// Runs `action` on a source page with the plan's crop and extra quarter turns applied, then
/// restores the page's own crop box and rotation.
fn with_planned_page<T>(document: &PdfDocument<'_>, spec: &PageSpec, action: impl FnOnce(&PdfPage<'_>) -> Result<T, String>) -> Result<T, String> {
    let mut page = document.pages().get(spec.source as i32).map_err(|error| error.to_string())?;
    let original_rotation = page.rotation().map_err(|error| error.to_string())?;
    let original_crop = if spec.crop.is_some() {
        Some(page.boundaries().crop().or_else(|_| page.boundaries().bounding()).map_err(|error| error.to_string())?.bounds)
    } else { None };
    if let Some(crop) = spec.crop { page.boundaries_mut().set_crop(PdfRect::new_from_values(crop.bottom, crop.left, crop.top, crop.right)).map_err(|error| error.to_string())?; }
    let turns = (original_rotation.as_degrees() as i32 / 90 + spec.turns).rem_euclid(4);
    page.set_rotation(match turns { 1 => PdfPageRenderRotation::Degrees90, 2 => PdfPageRenderRotation::Degrees180, 3 => PdfPageRenderRotation::Degrees270, _ => PdfPageRenderRotation::None });
    let result = action(&page);
    let restore = match original_crop { Some(crop) => page.boundaries_mut().set_crop(crop).map_err(|error| error.to_string()), None => Ok(()) };
    page.set_rotation(original_rotation);
    result.and_then(|value| restore.map(|_| value))
}

/// How a planned page is shown (SM3 P2-10 8a, SM7 S5): its visible source box (the plan's crop, else the page's own
/// box) and the clockwise quarter turns it is displayed at (the page's `/Rotate` plus the plan's turns). Displayed
/// coordinates are fractions of the shown page, x to the right and y down, as `displayed_crop` takes them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PageFrame { visible: CropBox, turns: u8 }

/// The largest displayed move, as a fraction of the shown page on each axis.
pub(crate) const MAX_DISPLAYED_DELTA: f64 = 1.0;

impl PageFrame {
    /// A frame from a finite, non-empty visible box and any whole number of quarter turns.
    pub(crate) fn new(visible: CropBox, turns: i32) -> Result<Self, String> {
        let width = f64::from(visible.right) - f64::from(visible.left);
        let height = f64::from(visible.top) - f64::from(visible.bottom);
        if ![visible.left, visible.bottom, visible.right, visible.top].iter().all(|value| value.is_finite()) || !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return Err("The page's visible box is not usable.".into());
        }
        Ok(Self { visible, turns: turns.rem_euclid(4) as u8 })
    }

    pub(crate) fn turns(&self) -> u8 { self.turns }
    pub(crate) fn visible(&self) -> CropBox { self.visible }

    /// The width and height the page is shown at, in points without `/UserUnit`.
    pub(crate) fn displayed_size(&self) -> (f64, f64) {
        let (width, height) = self.size();
        if self.turns % 2 == 0 { (width, height) } else { (height, width) }
    }

    /// The `cm` operands that take displayed points (origin at the shown page's lower left, y up) to source space.
    pub(crate) fn content_matrix(&self) -> [f32; 6] {
        let CropBox { left, bottom, right, top } = self.visible;
        match self.turns { 0 => [1.0, 0.0, 0.0, 1.0, left, bottom], 1 => [0.0, 1.0, -1.0, 0.0, right, bottom], 2 => [-1.0, 0.0, 0.0, -1.0, right, top], _ => [0.0, -1.0, 1.0, 0.0, left, top] }
    }

    fn size(&self) -> (f64, f64) { (f64::from(self.visible.right) - f64::from(self.visible.left), f64::from(self.visible.top) - f64::from(self.visible.bottom)) }

    /// The source point under displayed fractions (`x`, `y`), each in 0 to 1.
    pub(crate) fn displayed_point(&self, x: f64, y: f64) -> Result<(f32, f32), String> {
        if !(x.is_finite() && y.is_finite()) || !(-1e-12..=1.0 + 1e-12).contains(&x) || !(-1e-12..=1.0 + 1e-12).contains(&y) { return Err("Choose a point on the current page.".into()); }
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        let (width, height) = self.size();
        let (left, bottom, right, top) = (f64::from(self.visible.left), f64::from(self.visible.bottom), f64::from(self.visible.right), f64::from(self.visible.top));
        let point = match self.turns { 0 => (left + x * width, top - y * height), 1 => (left + y * width, bottom + x * height), 2 => (right - x * width, bottom + y * height), _ => (right - y * width, top - x * height) };
        finite_point(point)
    }

    /// The source-space move for a displayed move of (`dx`, `dy`) fractions, each within `MAX_DISPLAYED_DELTA`.
    pub(crate) fn displayed_delta(&self, dx: f64, dy: f64) -> Result<(f32, f32), String> {
        if !(dx.is_finite() && dy.is_finite()) || dx.abs() > MAX_DISPLAYED_DELTA || dy.abs() > MAX_DISPLAYED_DELTA { return Err("The move distance is invalid.".into()); }
        let (width, height) = self.size();
        let delta = match self.turns { 0 => (dx * width, -dy * height), 1 => (dy * width, dx * height), 2 => (-dx * width, dy * height), _ => (-dy * width, -dx * height) };
        finite_point(delta)
    }

    /// The displayed fractions of a source point (the inverse of `displayed_point`; not clamped to the page).
    pub(crate) fn source_point(&self, x: f32, y: f32) -> Result<(f64, f64), String> {
        if !(x.is_finite() && y.is_finite()) { return Err("The point is not a finite number.".into()); }
        let (width, height) = self.size();
        let (x, y) = (f64::from(x), f64::from(y));
        let (left, bottom, right, top) = (f64::from(self.visible.left), f64::from(self.visible.bottom), f64::from(self.visible.right), f64::from(self.visible.top));
        let shown = match self.turns { 0 => ((x - left) / width, (top - y) / height), 1 => ((y - bottom) / height, (x - left) / width), 2 => ((right - x) / width, (y - bottom) / height), _ => ((top - y) / height, (right - x) / width) };
        if shown.0.is_finite() && shown.1.is_finite() { Ok(shown) } else { Err("The point is not a finite number.".into()) }
    }
}

fn finite_point((x, y): (f64, f64)) -> Result<(f32, f32), String> {
    let point = (x as f32, y as f32);
    if point.0.is_finite() && point.1.is_finite() { Ok(point) } else { Err("The point is outside the range the app can map.".into()) }
}

/// The frame of a planned page, from the engine's own mapping (no new engine call): the visible box is
/// `displayed_crop` of the whole page, and the turns are the one quarter turn under which a probe rectangle in the
/// source's lower-left corner lands where `displayed_note_rects` shows it. Exactly one must match, or it fails.
pub(crate) fn planned_frame<D: EngineDocument + ?Sized>(document: &D, spec: &PageSpec) -> Result<PageFrame, String> {
    let visible = document.displayed_crop(spec, crate::service::CropRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 })?;
    let frame = PageFrame::new(visible, 0)?;
    let (width, height) = frame.size();
    let probe = CropBox { left: visible.left, bottom: visible.bottom, right: (f64::from(visible.left) + width / 4.0) as f32, top: (f64::from(visible.bottom) + height / 4.0) as f32 };
    let shown = document.displayed_note_rects(spec, &[probe])?.pop().flatten().ok_or("The page's orientation could not be read.")?;
    let matches = (0..4).filter_map(|turns| {
        let candidate = PageFrame::new(visible, turns).ok()?;
        let (a, b) = (candidate.source_point(probe.left, probe.bottom).ok()?, candidate.source_point(probe.right, probe.top).ok()?);
        let (x, y, right, bottom) = (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
        let close = |p: f64, q: f64| (p - q).abs() <= 1e-3;
        (close(x, shown.x) && close(y, shown.y) && close(right, shown.x + shown.width) && close(bottom, shown.y + shown.height)).then_some(candidate)
    }).collect::<Vec<_>>();
    match matches.as_slice() { [frame] => Ok(*frame), _ => Err("The page's orientation could not be read.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD: &str = "SM5_ENGINE_EQUIVALENCE_CHILD";
    const NAME: &str = "pdf_engine::tests::render_bgra_into_matches_render_with_config";

    /// Reading for a comparison never loads a page in the document on screen, holds a few pages at most, and gives the
    /// same text as reading there does.
    #[test]
    fn comparing_reads_through_a_short_lived_document() {
        const NAME: &str = "pdf_engine::tests::comparing_reads_through_a_short_lived_document";
        if std::env::var_os(CHILD).is_none() {
            let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture", "--test-threads=1"]).env(CHILD, "1")).unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && stdout.contains("reader-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
            return;
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let engine = InProcessEngine::bind(root.join("resources/pdfium/bin/pdfium.dll")).unwrap();
        let bytes = std::fs::read(root.join("../test-corpus/synthetic-text-1500.pdf")).unwrap();
        let (shared, owned) = (engine.load_shared(&bytes.clone().into(), None).unwrap(), engine.load_from_vec(bytes, None).unwrap());
        let (mut opened, mut last) = (0, 0);
        for page in 0..60 {
            let mut spec = PageSpec { source: page, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() };
            if page % 3 == 1 { spec.turns = 1; }
            if page % 3 == 2 { spec.crop = Some(CropBox { left: 50.0, bottom: 300.0, right: 400.0, top: 760.0 }); }
            assert_eq!(shared.comparable_text(PageTarget::Planned(&spec)).unwrap(), owned.comparable_text(PageTarget::Planned(&spec)).unwrap());
            let pages = shared.reader.borrow().as_ref().map(|reader| reader.pages).expect("a file with its own bytes has a reader");
            assert!(pages <= shared.reader_pages.get());
            if pages <= last { opened += 1; }
            last = pages;
        }
        assert!(opened > 0, "the reader was never opened anew");
        assert!(owned.reader.borrow().is_none());
        shared.end_comparison();
        assert!(shared.reader.borrow().is_none());

        // An encrypted file that opens without a password has a reader too, whichever password it was opened with. One
        // that needs its password is read directly, because the password is not kept, and is not tried again each page.
        let mut plain = lopdf::Document::load_mem(&std::fs::read(root.join("resources/welcome.pdf")).unwrap()).unwrap();
        plain.trailer.set("ID", vec![lopdf::Object::string_literal("reader"), lopdf::Object::string_literal("reader")]);
        let mut bytes = Vec::new(); plain.save_to(&mut bytes).unwrap(); let unencrypted = crate::editor::SourceBytes::from(bytes);
        let expected = engine.load_shared(&unencrypted, None).unwrap().comparable_text(PageTarget::Source(0)).unwrap();
        assert!(!expected.text.is_empty());
        for (user, password, reads) in [("", None, true), ("", Some("owner"), true), ("user", Some("user"), false), ("user", Some("owner"), false)] {
            let mut protected = plain.clone();
            let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 { document: &protected, owner_password: "owner", user_password: user, key_length: 128, permissions: lopdf::Permissions::all() }).unwrap();
            protected.encrypt(&state).unwrap();
            let mut bytes = Vec::new(); protected.save_to(&mut bytes).unwrap();
            let protected = engine.load_shared(&bytes.into(), password).unwrap();
            assert!(!protected.is_unprotected());
            assert_eq!(protected.comparable_text(PageTarget::Source(0)).unwrap(), expected);
            assert_eq!((protected.reader.borrow().is_some(), protected.no_reader.get()), (reads, !reads), "{user:?} {password:?}");
            protected.end_comparison();
            assert!(protected.reader.borrow().is_none() && !protected.no_reader.get());
        }
        // Forbids extraction, opened with the owner password: the open document allows it, a document opened without the
        // password would not, and the text is the same. Opened without the password, the open document refuses, so the
        // worker never gets as far as reading. With RC4 and with AES-256.
        for aes in [false, true] {
            let mut protected = plain.clone();
            let permissions = lopdf::Permissions::PRINTABLE;
            let filter: std::sync::Arc<dyn lopdf::encryption::crypt_filters::CryptFilter> = std::sync::Arc::new(lopdf::encryption::crypt_filters::Aes256CryptFilter);
            let state = lopdf::EncryptionState::try_from(if aes {
                lopdf::EncryptionVersion::V5 { encrypt_metadata: true, crypt_filters: std::collections::BTreeMap::from([(b"StdCF".to_vec(), filter)]), file_encryption_key: &[0x42; 32], stream_filter: b"StdCF".to_vec(), string_filter: b"StdCF".to_vec(), owner_password: "owner", user_password: "", permissions }
            } else { lopdf::EncryptionVersion::V2 { document: &protected, owner_password: "owner", user_password: "", key_length: 128, permissions } }).unwrap();
            protected.encrypt(&state).unwrap();
            let mut bytes = Vec::new(); protected.save_to(&mut bytes).unwrap(); let bytes = crate::editor::SourceBytes::from(bytes);
            assert!(!engine.load_shared(&bytes, None).unwrap().text_extraction_allowed(), "aes {aes}");
            let owner = engine.load_shared(&bytes, Some("owner")).unwrap();
            assert!(owner.text_extraction_allowed(), "aes {aes}");
            for page in 0..owner.page_count() {
                let text = engine.load_shared(&unencrypted, None).unwrap().comparable_text(PageTarget::Source(page)).unwrap();
                assert_eq!(owner.comparable_text(PageTarget::Source(page)).unwrap(), text, "aes {aes} page {page}");
                assert!(owner.reader.borrow().is_some() && owner.text_extraction_allowed());
            }
        }
        println!("reader-ok");
    }

    /// The caller-buffer render must be byte-identical to the render the worker used before the
    /// boundary (`render_with_config` into a PDFium-owned bitmap, then `as_raw_bytes`), for both
    /// flag sets, every quarter turn, with and without a crop. Runs in a child process so this test
    /// binary binds PDFium only once per process.
    #[test]
    fn render_bgra_into_matches_render_with_config() {
        if std::env::var_os(CHILD).is_none() {
            let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture", "--test-threads=1"]).env(CHILD, "1")).unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && stdout.contains("engine-equivalence-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
            return;
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let engine = InProcessEngine::bind(root.join("resources/pdfium/bin/pdfium.dll")).unwrap();
        let files = [root.join("resources/welcome.pdf"), root.join("../test-corpus/synthetic-text-1500.pdf"), root.join("../test-corpus/synthetic-scan-98.pdf"), root.join("tests/fixtures/reportlab-mixed-fields.pdf")];
        let mut compared = 0;
        for path in files {
            let document = engine.load_from_vec(std::fs::read(&path).unwrap(), None).unwrap();
            for source in 0..document.page_count().min(2) {
                let (width, height) = document.source_page_size(source).unwrap();
                let crop = CropBox { left: width * 0.1, bottom: height * 0.2, right: width * 0.8, top: height * 0.9 };
                for turns in 0..4 {
                    for crop in [None, Some(crop)] {
                        let spec = PageSpec { source, turns, crop, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() };
                        let viewer = document.render_viewer_png(&spec, 613).unwrap();
                        let viewer_rgba = image::load_from_memory(&viewer.png).unwrap().to_rgba8();
                        let mut redaction = vec![0; bgra_len(viewer.width, viewer.height).unwrap()];
                        document.render_bgra_into(PageTarget::Planned(&spec), RenderMode::Viewer, viewer.width, viewer.height, &mut redaction).unwrap();
                        assert!(redaction.chunks_exact(4).zip(viewer_rgba.as_raw().chunks_exact(4)).all(|(bgra, rgba)| bgra[0] == rgba[2] && bgra[1] == rgba[1] && bgra[2] == rgba[0]), "{} page {source} turns {turns} crop {} viewer mode differs from the viewer render", path.display(), crop.is_some());
                        for mode in [RenderMode::Print, RenderMode::Viewer, RenderMode::Plain] {
                            let (pixel_width, pixel_height) = (613_u32, 457_u32);
                            let config = PdfRenderConfig::new().set_fixed_size(pixel_width as i32, pixel_height as i32).set_format(PdfBitmapFormat::BGRA).set_reverse_byte_order(false).clear_before_rendering(true).set_clear_color(PdfColor::WHITE);
                            let config = match mode { RenderMode::Print => config.render_annotations(true).render_form_data(true).use_print_quality(true), RenderMode::Viewer => config.render_annotations(true), RenderMode::Plain | RenderMode::Content | RenderMode::PrintContent => config };
                            let before = with_planned_page(&document.inner, &spec, |page| Ok(page.render_with_config(&config).unwrap().as_raw_bytes())).unwrap();
                            let mut after = vec![0; bgra_len(pixel_width, pixel_height).unwrap()];
                            document.render_bgra_into(PageTarget::Planned(&spec), mode, pixel_width, pixel_height, &mut after).unwrap();
                            assert!(before == after, "{} page {source} turns {turns} crop {} {mode:?} differs", path.display(), crop.is_some());
                            compared += 1;
                        }
                        // The two content modes return before that configuration, which would draw form fields too.
                        for printing in [false, true] {
                            let (mut after, mut content) = (vec![0; bgra_len(613, 457).unwrap()], vec![0; bgra_len(613, 457).unwrap()]);
                            document.render_bgra_into(PageTarget::Planned(&spec), if printing { RenderMode::PrintContent } else { RenderMode::Content }, 613, 457, &mut after).unwrap();
                            with_planned_page(&document.inner, &spec, |page| Ok(document.draw_content(page, printing, 613, 457, &mut content))).unwrap().unwrap();
                            assert!(after == content, "{} page {source} turns {turns} crop {} printing {printing}: more than the page content was drawn", path.display(), crop.is_some());
                        }
                    }
                }
            }
        }
        let mut wrong = vec![0; 16];
        assert!(matches!(document_layout_error(&engine, &root, &mut wrong), Err(RenderError::Layout)));
        println!("engine-equivalence-ok compared={compared}");
    }

    fn document_layout_error(engine: &InProcessEngine, root: &std::path::Path, out: &mut [u8]) -> Result<(), RenderError> {
        let document = engine.load_from_vec(std::fs::read(root.join("resources/welcome.pdf")).unwrap(), None).unwrap();
        document.render_bgra_into(PageTarget::Source(0), RenderMode::Plain, 10, 10, out)
    }

    const SIZES_CHILD: &str = "SM5_PAGE_SIZES_CHILD";
    const SIZES_NAME: &str = "pdf_engine::tests::page_sizes_by_index_match_loading_every_page";
    /// Optional: a text file listing more PDFs (one path per line, read only) to compare as well.
    const SIZES_EXTRA: &str = "SM5_PAGE_SIZES_EXTRA";

    /// One page per case: inherited MediaBox and /Rotate, every quarter turn (and -90), CropBox with and
    /// without rotation, offset and reversed MediaBox, CropBox past the MediaBox, /UserUnit, and a
    /// non-quarter /Rotate.
    fn edge_pages() -> Vec<u8> {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut document = Document::with_version("1.7");
        let pages = document.new_object_id();
        let content = document.add_object(Stream::new(dictionary! {}, b"0 0 m 100 100 l S".to_vec()));
        let boxed = |values: [i64; 4]| Object::Array(values.into_iter().map(Object::Integer).collect());
        let cases: Vec<Vec<(&str, Object)>> = vec![
            vec![],
            vec![("MediaBox", boxed([0, 0, 612, 792])), ("Rotate", Object::Integer(0))],
            vec![("Rotate", Object::Integer(180))],
            vec![("Rotate", Object::Integer(270))],
            vec![("Rotate", Object::Integer(-90))],
            vec![("MediaBox", boxed([0, 0, 612, 792])), ("CropBox", boxed([50, 60, 400, 500])), ("Rotate", Object::Integer(0))],
            vec![("CropBox", boxed([50, 60, 400, 500]))],
            vec![("MediaBox", boxed([100, 200, 712, 992])), ("Rotate", Object::Integer(0))],
            vec![("MediaBox", boxed([612, 792, 0, 0])), ("Rotate", Object::Integer(0))],
            vec![("MediaBox", boxed([0, 0, 300, 300])), ("CropBox", boxed([-50, -50, 500, 500])), ("Rotate", Object::Integer(0))],
            vec![("UserUnit", Object::Real(2.0)), ("Rotate", Object::Integer(0))],
            vec![("Rotate", Object::Integer(45))],
        ];
        let kids = cases
            .into_iter()
            .map(|extra| {
                let mut page = dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => content };
                for (key, value) in extra {
                    page.set(key, value);
                }
                Object::Reference(document.add_object(page))
            })
            .collect::<Vec<_>>();
        let count = kids.len() as i64;
        document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count, "MediaBox" => boxed([0, 0, 600, 800]), "Rotate" => 90 }));
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        document.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).unwrap();
        bytes
    }

    /// `page_sizes` reads sizes with `FPDF_GetPageSizeByIndexF` instead of loading every page. It must give
    /// exactly (bit for bit) what loading each page and reading its width and height gave, on every fixture
    /// PDF and the constructed edge pages (plus any PDFs listed in `SM5_PAGE_SIZES_EXTRA`). Runs in a child
    /// process so this test binary binds PDFium only once per process.
    #[test]
    fn page_sizes_by_index_match_loading_every_page() {
        if std::env::var_os(SIZES_CHILD).is_none() {
            let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", SIZES_NAME, "--nocapture", "--test-threads=1"]).env(SIZES_CHILD, "1")).unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && stdout.contains("page-sizes-identical"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
            if let Some(line) = stdout.lines().find(|line| line.contains("page-sizes-identical")) { println!("{line}"); }
            return;
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let engine = InProcessEngine::bind(root.join("resources/pdfium/bin/pdfium.dll")).unwrap();
        let mut sources: Vec<(String, Vec<u8>)> = vec![("edge pages".into(), edge_pages())];
        let mut paths = vec![root.join("resources/welcome.pdf")];
        for folder in [root.join("../test-corpus"), root.join("tests/fixtures"), root.join("tests/fixtures/searchable-ocr")] {
            if let Ok(entries) = std::fs::read_dir(folder) {
                let mut found = entries.filter_map(|entry| entry.ok().map(|entry| entry.path())).filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))).collect::<Vec<_>>();
                found.sort();
                paths.extend(found);
            }
        }
        let extra = std::env::var_os(SIZES_EXTRA).map(|list| std::fs::read_to_string(list).unwrap()).unwrap_or_default();
        let extra_paths = extra.lines().map(str::trim).filter(|line| !line.is_empty()).map(PathBuf::from).collect::<Vec<_>>();
        let fixture_count = paths.len();
        paths.extend(extra_paths.iter().cloned());
        for (index, path) in paths.iter().enumerate() {
            let label = if index < fixture_count { path.display().to_string() } else { format!("extra file {}", index - fixture_count + 1) };
            sources.push((label, std::fs::read(path).unwrap()));
        }
        let (mut documents, mut pages, mut unloadable) = (0, 0, 0);
        for (label, bytes) in sources {
            let Ok(document) = engine.load_from_vec(bytes, None) else { unloadable += 1; continue };
            let legacy = {
                let all = document.inner.pages();
                (0..all.len()).map(|index| all.get(index).map(|page| (page.width().value.to_bits(), page.height().value.to_bits())).map_err(|error| error.to_string())).collect::<Result<Vec<_>, _>>()
            };
            let current = document.page_sizes().map(|sizes| sizes.iter().map(|size| (size.width.to_bits(), size.height.to_bits())).collect::<Vec<_>>());
            match (&legacy, &current) {
                (Ok(legacy), Ok(current)) => assert_eq!(legacy, current, "{label}: page sizes differ"),
                (Ok(legacy), Err(error)) => assert!(legacy.iter().any(|&(width, height)| { let (width, height) = (f32::from_bits(width), f32::from_bits(height)); !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 }), "{label}: refused only now: {error}"),
                (Err(error), _) => panic!("{label}: a page the old path could not load ({error}); decide how to treat it"),
            }
            documents += 1;
            pages += legacy.map_or(0, |sizes| sizes.len());
        }
        assert!(documents >= 10, "{documents} documents compared");
        println!("page-sizes-identical documents={documents} pages={pages} extra_files={} unloadable={unloadable}", extra_paths.len());
    }

    const PAGE: CropBox = CropBox { left: 10.0, bottom: 20.0, right: 310.0, top: 520.0 };
    const CROP: CropBox = CropBox { left: 40.0, bottom: 70.0, right: 250.0, top: 400.0 };
    const GRID: [f64; 5] = [0.0, 0.25, 0.5, 0.8, 1.0];

    /// SM7 S5: each quarter turn (and turns outside 0 to 3), with and without a crop, maps displayed fractions to
    /// source points and back, puts the displayed top-left corner at the right source corner, and agrees with
    /// the delta mapping.
    #[test]
    fn page_frame_round_trips_every_quarter_turn_with_and_without_a_crop() {
        for visible in [PAGE, CROP] {
            for turns in -1..6 {
                let frame = PageFrame::new(visible, turns).unwrap();
                assert_eq!(frame.turns(), turns.rem_euclid(4) as u8);
                let top_left = frame.displayed_point(0.0, 0.0).unwrap();
                let corner = match turns.rem_euclid(4) { 0 => (visible.left, visible.top), 1 => (visible.left, visible.bottom), 2 => (visible.right, visible.bottom), _ => (visible.right, visible.top) };
                assert_eq!(top_left, corner, "turns {turns}: the displayed top-left corner");
                for x in GRID { for y in GRID {
                    let point = frame.displayed_point(x, y).unwrap();
                    assert!(point.0 >= visible.left && point.0 <= visible.right && point.1 >= visible.bottom && point.1 <= visible.top, "turns {turns}: {point:?} inside the visible box");
                    let back = frame.source_point(point.0, point.1).unwrap();
                    assert!((back.0 - x).abs() < 1e-6 && (back.1 - y).abs() < 1e-6, "turns {turns}: ({x}, {y}) came back as {back:?}");
                    for (dx, dy) in [(0.1, 0.0), (0.0, -0.2), (-0.15, 0.05)] {
                        let (to_x, to_y) = (x + dx, y + dy);
                        if !(0.0..=1.0).contains(&to_x) || !(0.0..=1.0).contains(&to_y) { continue; }
                        let moved = frame.displayed_point(to_x, to_y).unwrap();
                        let delta = frame.displayed_delta(dx, dy).unwrap();
                        assert!((moved.0 - point.0 - delta.0).abs() < 1e-3 && (moved.1 - point.1 - delta.1).abs() < 1e-3, "turns {turns}: delta ({dx}, {dy}) is {delta:?}");
                    }
                } }
            }
        }
    }

    /// SM7 S5: non-finite or out-of-range input is an error, never a panic, and a result that would not fit an
    /// f32 is an error rather than an infinity.
    #[test]
    fn page_frame_refuses_non_finite_out_of_range_and_overflowing_values() {
        for visible in [
            CropBox { left: f32::NAN, ..PAGE }, CropBox { right: f32::INFINITY, ..PAGE }, CropBox { right: PAGE.left, ..PAGE }, CropBox { top: PAGE.bottom - 1.0, ..PAGE },
        ] { assert!(PageFrame::new(visible, 0).is_err(), "{visible:?}"); }
        let frame = PageFrame::new(PAGE, 1).unwrap();
        for (x, y) in [(f64::NAN, 0.5), (0.5, f64::INFINITY), (-0.01, 0.5), (0.5, 1.01), (f64::NEG_INFINITY, f64::NAN)] { assert!(frame.displayed_point(x, y).is_err(), "point ({x}, {y})"); }
        for (dx, dy) in [(f64::NAN, 0.0), (0.0, f64::INFINITY), (1.01, 0.0), (0.0, -1.5)] { assert!(frame.displayed_delta(dx, dy).is_err(), "delta ({dx}, {dy})"); }
        for (x, y) in [(f32::NAN, 0.0), (0.0, f32::INFINITY)] { assert!(frame.source_point(x, y).is_err()); }
        let huge = PageFrame::new(CropBox { left: -3.0e38, bottom: -3.0e38, right: 3.0e38, top: 3.0e38 }, 0).unwrap();
        assert!(huge.displayed_point(0.5, 0.5).is_ok(), "a point inside a huge box still fits");
        assert!(huge.displayed_delta(1.0, 0.0).is_err() && huge.displayed_delta(0.0, -1.0).is_err(), "a move the width of a huge box does not fit an f32");
    }

    /// SM7 S5, against the engine: on pages with `/Rotate` 0, 90, 180 and 270 and an offset media box, and a
    /// `/Rotate` 90 page whose own `/CropBox` differs from its `/MediaBox`, every plan turn, with and without a crop, `planned_frame` reads the expected turns, and the frame's mapping agrees with
    /// PDFium's own `displayed_note_rects` and `displayed_crop`. Runs in a child process (PDFium is bound once).
    #[test]
    fn planned_frame_matches_the_engine_at_every_rotation_and_crop() {
        const CHILD: &str = "SM3_PAGE_FRAME_CHILD";
        const NAME: &str = "pdf_engine::tests::planned_frame_matches_the_engine_at_every_rotation_and_crop";
        if std::env::var_os(CHILD).is_none() {
            let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture", "--test-threads=1"]).env(CHILD, "1")).unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && stdout.contains("page-frame-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
            return;
        }
        use lopdf::{dictionary, Document, Object};
        let mut pdf = Document::with_version("1.7");
        let pages = pdf.new_object_id();
        let box_object = |b: CropBox| vec![Object::Real(b.left), Object::Real(b.bottom), Object::Real(b.right), Object::Real(b.top)];
        let own_crop = CropBox { left: 25.0, bottom: 45.0, right: 280.0, top: 480.0 };
        let mut kids = [0, 90, 180, 270].map(|rotate| Object::Reference(pdf.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => box_object(PAGE), "Rotate" => rotate }))).to_vec();
        kids.push(Object::Reference(pdf.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => box_object(PAGE), "CropBox" => box_object(own_crop), "Rotate" => 90 })));
        pdf.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 5 }));
        let page_turns = [0, 1, 2, 3, 1];
        let page_box = [PAGE, PAGE, PAGE, PAGE, own_crop];
        let catalog = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        pdf.trailer.set("Root", catalog);
        let mut bytes = Vec::new(); pdf.save_to(&mut bytes).unwrap();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let engine = InProcessEngine::bind(root.join("resources/pdfium/bin/pdfium.dll")).unwrap();
        let document = engine.load_from_vec(bytes, None).unwrap();
        let mut checked = 0;
        for source in 0..5 {
            for turns in 0..4 {
                for (crop, visible) in [(None, page_box[source]), (Some(CROP), CROP)] {
                    let spec = PageSpec { source, turns, crop, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() };
                    let frame = planned_frame(&document, &spec).unwrap();
                    assert_eq!(i32::from(frame.turns()), (page_turns[source] + turns) % 4, "page {source} turns {turns} crop {crop:?}");
                    assert_eq!(frame, PageFrame::new(visible, page_turns[source] + turns).unwrap(), "page {source} turns {turns} crop {crop:?}");
                    let inside = CropBox { left: visible.left + 13.0, bottom: visible.bottom + 29.0, right: visible.left + 101.0, top: visible.bottom + 77.0 };
                    let shown = document.displayed_note_rects(&spec, &[inside]).unwrap().pop().flatten().unwrap();
                    let (a, b) = (frame.source_point(inside.left, inside.bottom).unwrap(), frame.source_point(inside.right, inside.top).unwrap());
                    let mapped = (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
                    let engine_rect = (shown.x, shown.y, shown.x + shown.width, shown.y + shown.height);
                    for (ours, theirs) in [(mapped.0, engine_rect.0), (mapped.1, engine_rect.1), (mapped.2, engine_rect.2), (mapped.3, engine_rect.3)] { assert!((ours - theirs).abs() < 1e-5, "page {source} turns {turns} crop {crop:?}: {mapped:?} vs {engine_rect:?}"); }
                    let request = crate::service::CropRect { x: 0.2, y: 0.3, width: 0.5, height: 0.4 };
                    let crop_box = document.displayed_crop(&spec, request).unwrap();
                    let corners = [(0.2, 0.3), (0.7, 0.7)].map(|(x, y)| frame.displayed_point(x, y).unwrap());
                    let ours = (corners[0].0.min(corners[1].0), corners[0].1.min(corners[1].1), corners[0].0.max(corners[1].0), corners[0].1.max(corners[1].1));
                    for (ours, theirs) in [(ours.0, crop_box.left), (ours.1, crop_box.bottom), (ours.2, crop_box.right), (ours.3, crop_box.top)] { assert!((ours - theirs).abs() < 1e-3, "page {source} turns {turns} crop {crop:?}: {ours} vs {theirs}"); }
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 40);
        println!("page-frame-ok checked={checked}");
    }
}
