//! Annotation interchange phase 1, slice 1a (SM3): entry checks before any phase 1 code.
//! - 0a: the bundled PDFium is the non-V8, non-XFA build, and loading, rendering and printing a file full of
//!   actions starts no process while a form-fill handle exists.
//! - 0b: how PDFium draws an app-made text highlight whose `/AP` was removed, in the app's quad order and in
//!   Acrobat's.
//! - The read-only annotation census over a folder of real PDFs (ignored; prints counts only).
use lopdf::{dictionary, Dictionary, Document, Object, Stream, StringFormat};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn root() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }
fn library() -> PathBuf { root().join("resources/pdfium/bin/pdfium.dll") }

/// Export names of a PE32+ DLL. Fails rather than returning an empty list on a malformed image.
fn pe_exports(image: &[u8]) -> Result<Vec<String>, String> {
    let u16_at = |at: usize| image.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or("truncated image");
    let u32_at = |at: usize| image.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or("truncated image");
    if image.get(..2) != Some(b"MZ") { return Err("not an MZ image".into()); }
    let pe = u32_at(0x3c)? as usize;
    if image.get(pe..pe + 4) != Some(b"PE\0\0") { return Err("no PE signature".into()); }
    let coff = pe + 4;
    let sections = u16_at(coff + 2)? as usize;
    let optional_size = u16_at(coff + 16)? as usize;
    let optional = coff + 20;
    if u16_at(optional)? != 0x20b { return Err("not PE32+".into()); }
    let export_rva = u32_at(optional + 112)? as usize;
    if export_rva == 0 { return Err("no export directory".into()); }
    let table = optional + optional_size;
    let to_offset = |rva: usize| -> Result<usize, String> {
        for index in 0..sections {
            let header = table + index * 40;
            let (size, address, raw) = (u32_at(header + 8)? as usize, u32_at(header + 12)? as usize, u32_at(header + 20)? as usize);
            if rva >= address && rva < address + size.max(1) { return Ok(raw + (rva - address)); }
        }
        Err(format!("RVA {rva:#x} is in no section"))
    };
    let directory = to_offset(export_rva)?;
    let count = u32_at(directory + 24)? as usize;
    let names = to_offset(u32_at(directory + 32)? as usize)?;
    (0..count).map(|index| {
        let start = to_offset(u32_at(names + index * 4)? as usize)?;
        let end = image[start..].iter().position(|byte| *byte == 0).ok_or("unterminated export name")? + start;
        String::from_utf8(image[start..end].to_vec()).map_err(|_| "export name is not UTF-8".into())
    }).collect()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool { haystack.windows(needle.len()).any(|window| window == needle) }

/// SM7 A2(a), non-vacuous: each negative check is paired with a positive control that the same scan must find.
#[test]
fn bundled_pdfium_is_the_non_v8_non_xfa_build_and_the_check_is_not_vacuous() {
    let image = std::fs::read(library()).expect("run scripts/setup-pdfium.ps1 first");
    let exports = pe_exports(&image).unwrap();
    assert!(exports.len() > 100, "the export scan found only {} names", exports.len());
    for present in ["FPDF_InitLibrary", "FPDF_InitLibraryWithConfig", "FPDFDOC_InitFormFillEnvironment", "FPDF_FFLDraw", "FORM_DoDocumentOpenAction"] {
        assert!(exports.iter().any(|name| name == present), "positive control: {present} must be exported");
    }
    // FPDF_LoadXFA is a stub exported by every build; the XFA-only exports are the BStr helpers.
    for xfa_only in ["FPDF_BStr_Init", "FPDF_BStr_Set", "FPDF_BStr_Clear"] {
        assert!(!exports.iter().any(|name| name == xfa_only), "{xfa_only} is exported: this is an XFA build");
    }
    assert!(contains(&image, b"FPDFDOC_InitFormFillEnvironment"), "positive control for the byte scan");
    for v8_marker in [b"Maximum call stack size exceeded".as_slice(), b"SharedArrayBuffer", b"WebAssembly"] {
        assert!(!contains(&image, v8_marker), "the DLL holds the V8 string {:?}", String::from_utf8_lossy(v8_marker));
    }
    let args = std::fs::read_to_string(root().join("resources/pdfium/args.gn")).expect("args.gn ships in the verified archive");
    let set = |key: &str| args.lines().find_map(|line| line.split_once('=').filter(|(name, _)| name.trim() == key).map(|(_, value)| value.trim().to_owned()));
    assert_eq!(set("target_cpu").as_deref(), Some("\"x64\""), "positive control: args.gn parses");
    assert_eq!(set("pdf_enable_v8").as_deref(), Some("false"));
    assert_eq!(set("pdf_enable_xfa").as_deref(), Some("false"));
}

/// The `cmd.exe` parameters a Launch action in the hostile file asks for; the control runs exactly these.
fn command_line(marker: &Path) -> String { format!("/c type nul > \"{}\"", marker.display()) }

fn literal(text: &str) -> Object { Object::String(text.as_bytes().to_vec(), StringFormat::Literal) }

/// One page carrying every action route PDFium could take on load, render or print: a document open action,
/// document and page additional actions, document JavaScript, a URI link chained to JavaScript, a Launch link,
/// a Screen with page-visible actions and a text field with keystroke, format and focus actions.
pub(crate) fn hostile_actions_pdf(marker: &Path) -> Vec<u8> {
    let command = command_line(marker);
    let launch = || dictionary! { "S" => "Launch", "F" => literal("cmd.exe"), "Win" => dictionary! { "F" => literal("cmd.exe"), "P" => literal(&command) } };
    let script = |code: &str| dictionary! { "S" => "JavaScript", "JS" => literal(code) };
    let mut document = Document::with_version("1.7");
    let pages = document.new_object_id();
    let page = document.new_object_id();
    let contents = document.add_object(Stream::new(dictionary! {}, b"BT /F1 12 Tf 20 180 Td (actions) Tj ET\n".to_vec()));
    let font = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let uri = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![10.into(), 10.into(), 60.into(), 30.into()], "P" => page,
        "A" => dictionary! { "S" => "URI", "URI" => literal("https://example.invalid/sm3-lockdown"), "Next" => script("app.launchURL('https://example.invalid/sm3-next');") } });
    let link = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![10.into(), 40.into(), 60.into(), 60.into()], "P" => page, "A" => launch() });
    let screen = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Screen", "Rect" => vec![70.into(), 10.into(), 120.into(), 60.into()], "P" => page, "F" => 4,
        "A" => launch(), "AA" => dictionary! { "PO" => launch(), "PV" => script("app.launchURL('https://example.invalid/sm3-pv');"), "E" => launch() } });
    let field = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => literal("f1"), "V" => literal("value"), "F" => 4, "P" => page,
        "Rect" => vec![10.into(), 100.into(), 150.into(), 120.into()], "DA" => literal("/Helv 10 Tf 0 g"),
        "AA" => dictionary! { "K" => script("app.launchURL('https://example.invalid/sm3-k');"), "F" => script("app.launchURL('https://example.invalid/sm3-f');"), "Fo" => launch(), "C" => launch() } });
    document.objects.insert(page, Object::Dictionary(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
        "Contents" => contents, "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        "Annots" => vec![uri.into(), link.into(), screen.into(), field.into()], "AA" => dictionary! { "O" => launch(), "C" => launch() } }));
    document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
    let helv = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages, "OpenAction" => launch(),
        "AA" => dictionary! { "WC" => launch(), "WP" => launch(), "DP" => script("app.launchURL('https://example.invalid/sm3-dp');") },
        "Names" => dictionary! { "JavaScript" => dictionary! { "Names" => vec![literal("doc"), Object::Dictionary(script("app.launchURL('https://example.invalid/sm3-doc');"))] } },
        "AcroForm" => dictionary! { "Fields" => vec![field.into()], "DA" => literal("/Helv 0 Tf 0 g"), "DR" => dictionary! { "Font" => dictionary! { "Helv" => helv } } } });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}

#[cfg(windows)]
struct OwnJob(windows::Win32::Foundation::HANDLE);
#[cfg(windows)]
impl OwnJob {
    /// Puts this process into a new job, so every process it (or code inside it) starts afterwards is counted.
    fn enter() -> Self {
        use windows::Win32::System::{JobObjects::{AssignProcessToJobObject, CreateJobObjectW}, Threading::GetCurrentProcess};
        let job = unsafe { CreateJobObjectW(None, windows::core::PCWSTR::null()) }.unwrap();
        unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) }.unwrap();
        Self(job)
    }
    fn total_processes(&self) -> u32 {
        use windows::Win32::System::JobObjects::{JobObjectBasicAccountingInformation, QueryInformationJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION};
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        unsafe { QueryInformationJobObject(Some(self.0), JobObjectBasicAccountingInformation, &mut info as *mut _ as *mut _, std::mem::size_of_val(&info) as u32, None) }.unwrap();
        info.TotalProcesses
    }
}

/// SM7 A2(b)(c). pdfium-render 0.9.4 binds `FPDFDOC_InitFormFillEnvironment` on every load with every
/// `FPDF_FORMFILLINFO` callback `None` and a null `m_pJsPlatform`, and never calls a `FORM_*` action or event
/// function; the app calls none either. This checks the effect: with a form handle bound, loading, viewer,
/// print and plain renders, and text reads of the hostile file start no process (job accounting) and the
/// Launch target never writes its marker. A control then starts one process the same way a Launch would, to
/// prove both detectors work.
#[cfg(windows)]
pub(crate) const LOCKDOWN_CHILD: &str = "SM3_ANNOT_LOCKDOWN_CHILD";
#[cfg(windows)]
pub(crate) const LOCKDOWN_NAME: &str = "comments::lockdown_tests::pdfium_with_a_form_handle_runs_no_action_and_starts_no_process";
/// A copy of the hostile file made by another part of the app, checked in place of the file itself, and the marker
/// its actions would write.
#[cfg(windows)]
pub(crate) const LOCKDOWN_COPY: [&str; 2] = ["SM3_ANNOT_LOCKDOWN_COPY", "SM3_ANNOT_LOCKDOWN_MARKER"];

#[cfg(windows)]
#[test]
fn pdfium_with_a_form_handle_runs_no_action_and_starts_no_process() {
    use crate::pdf_engine::{EngineDocument, PageTarget, PdfEngine, RenderMode};
    if std::env::var_os(LOCKDOWN_CHILD).is_none() {
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", LOCKDOWN_NAME, "--nocapture", "--test-threads=1"]).env(LOCKDOWN_CHILD, "1")).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("annotation-lockdown-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    let job = OwnJob::enter();
    assert_eq!(job.total_processes(), 1, "the job holds only this test process");
    let folder = RemoveOnDrop(std::env::temp_dir().join(format!("sm3-annot-lockdown-{}", std::process::id())));
    std::fs::create_dir_all(&folder.0).unwrap();
    let [copy, its_marker] = LOCKDOWN_COPY.map(std::env::var_os);
    let marker = its_marker.map_or_else(|| folder.0.join("launched.txt"), PathBuf::from);
    let bytes = copy.map_or_else(|| hostile_actions_pdf(&marker), |path| std::fs::read(path).unwrap());
    let engine = crate::pdf_engine::InProcessEngine::bind(library()).unwrap();
    assert!(!engine.load_from_vec(blank_page(), None).unwrap().has_form_handle(), "control: a file without /AcroForm binds no form handle");
    for _ in 0..2 {
        let document = engine.load_from_vec(bytes.clone(), None).unwrap();
        assert!(document.has_form_handle(), "the check must run with a form-fill environment bound");
        for mode in [RenderMode::Viewer, RenderMode::Print, RenderMode::Plain] {
            let mut out = vec![0u8; 200 * 200 * 4];
            document.render_bgra_into(PageTarget::Source(0), mode, 200, 200, &mut out).unwrap();
        }
        let spec = crate::editor::PageSpec { source: 0, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() };
        document.render_viewer_png(&spec, 400).unwrap();
        document.visible_text(PageTarget::Source(0)).unwrap();
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(job.total_processes(), 1, "PDFium started a process");
    assert!(!marker.exists(), "a Launch action ran");
    use std::os::windows::process::CommandExt;
    let status = crate::child_job::test_status(std::process::Command::new("cmd.exe").raw_arg(&command_line(&marker))).unwrap();
    assert!(status.success());
    // cmd.exe may bring a conhost.exe with it, which the job also counts, so the control needs at least one more.
    assert!(job.total_processes() >= 2, "control: a started process is counted (total {})", job.total_processes());
    assert!(marker.exists(), "control: the Launch command line writes its marker");
    drop(folder);
    println!("annotation-lockdown-ok");
}

fn blank_page() -> Vec<u8> {
    let mut document = Document::with_version("1.7");
    let pages = document.new_object_id();
    let contents = document.add_object(Stream::new(dictionary! {}, Vec::new()));
    let page = document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()], "Contents" => contents, "Resources" => dictionary! {} });
    document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}

fn highlight_annotation(document: &mut Document) -> &mut Dictionary {
    let page = document.get_pages()[&1];
    let id = document.get_dictionary(page).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].as_reference().unwrap();
    document.get_dictionary_mut(id).unwrap()
}

/// Design task 0b (1.3). Through 0.3.x the app wrote QuadPoints BL, BR, TR, TL; Acrobat and PDFium's AP
/// generator use TL, TR, BL, BR, which the app writes since slice 1b. This measures what a reader that
/// regenerates the appearance draws once `/AP` is gone. Coverage = share of pixels inside each quad (inset
/// 2 px) that are highlighted (blue channel below 230 on a white page).
#[test]
fn app_text_highlight_without_its_appearance_in_pdfium() {
    use crate::pdf_engine::{EngineDocument, PageTarget, PdfEngine, RenderMode};
    const CHILD: &str = "SM3_ANNOT_NO_AP_CHILD";
    const NAME: &str = "comments::lockdown_tests::app_text_highlight_without_its_appearance_in_pdfium";
    if std::env::var_os(CHILD).is_none() {
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"]).env(CHILD, "1")).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("no-ap-probe-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        if let Some(line) = stdout.lines().find(|line| line.contains("no-ap-probe-ok")) { println!("{line}"); }
        return;
    }
    let quads = [crate::editor::CropBox { left: 40.0, bottom: 140.0, right: 160.0, top: 160.0 }, crate::editor::CropBox { left: 40.0, bottom: 100.0, right: 120.0, top: 120.0 }];
    let mut session = crate::editor::EditSession::new(blank_page(), 1);
    let next = session.proposed_text_highlight(0, quads.to_vec(), None).unwrap();
    session.commit_comments(next);
    let written = Document::load_mem(&session.export(None).unwrap()).unwrap();
    let points = |document: &Document| { let mut document = document.clone(); highlight_annotation(&mut document).get(b"QuadPoints").unwrap().as_array().unwrap().iter().map(|value| value.as_float().unwrap()).collect::<Vec<f32>>() };
    assert_eq!(points(&written), vec![40.0, 160.0, 160.0, 160.0, 40.0, 140.0, 160.0, 140.0, 40.0, 120.0, 120.0, 120.0, 40.0, 100.0, 120.0, 100.0], "the app writes TL, TR, BL, BR");
    let save = |document: &Document| { let mut bytes = Vec::new(); document.clone().save_to(&mut bytes).unwrap(); bytes };
    let mut acrobat_order = written.clone();
    highlight_annotation(&mut acrobat_order).remove(b"AP");
    let mut app_order = acrobat_order.clone();
    let legacy: Vec<Object> = quads.iter().flat_map(|q| [q.left, q.bottom, q.right, q.bottom, q.right, q.top, q.left, q.top]).map(Object::Real).collect();
    highlight_annotation(&mut app_order).set("QuadPoints", legacy);
    let engine = crate::pdf_engine::InProcessEngine::bind(library()).unwrap();
    let coverage = |bytes: Vec<u8>| -> Vec<f64> {
        let document = engine.load_from_vec(bytes, None).unwrap();
        let mut out = vec![0u8; 400 * 400 * 4];
        document.render_bgra_into(PageTarget::Source(0), RenderMode::Viewer, 400, 400, &mut out).unwrap();
        quads.iter().map(|quad| {
            let (x0, x1, y0, y1) = ((quad.left * 2.0) as usize + 2, (quad.right * 2.0) as usize - 2, ((200.0 - quad.top) * 2.0) as usize + 2, ((200.0 - quad.bottom) * 2.0) as usize - 2);
            let (mut lit, mut all) = (0usize, 0usize);
            for y in y0..y1 { for x in x0..x1 { all += 1; if out[(y * 400 + x) * 4] < 230 { lit += 1; } } }
            lit as f64 / all as f64
        }).collect()
    };
    let with_ap = coverage(save(&written));
    let app = coverage(save(&app_order));
    let acrobat = coverage(save(&acrobat_order));
    println!("no-ap-probe-ok: coverage per quad, with /AP {with_ap:.3?}; no /AP, as written now (Acrobat order) {acrobat:.3?}; no /AP, 0.3.x order {app:.3?}");
    assert!(with_ap.iter().all(|value| *value > 0.99), "the app's own appearance fills each quad");
    assert!(acrobat.iter().all(|value| *value > 0.99), "PDFium regenerates the app's highlights fully once /AP is gone");
    assert!(app.iter().all(|value| *value < 0.9), "PDFium misdraws the 0.3.x quad order without /AP (pinned; if this changes, update design 1.3)");
    let mut legacy_file = app_order.clone();
    let id = { let page = legacy_file.get_pages()[&1]; legacy_file.get_dictionary(page).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].as_reference().unwrap() };
    legacy_file.get_dictionary_mut(id).unwrap().set("AP", written.get_dictionary(id).unwrap().get(b"AP").unwrap().clone());
    assert_eq!(crate::comments::read(&legacy_file).unwrap()[0], session.plan[0].notes, "a 0.3.x file (old quad order, own /AP) still reads");
}

const CENSUS_KNOWN: &[&str] = &["Text", "Link", "FreeText", "Line", "Square", "Circle", "Polygon", "PolyLine", "Highlight", "Underline", "Squiggly", "StrikeOut", "Stamp", "Caret", "Ink", "Popup", "FileAttachment", "Sound", "Movie", "Widget", "Screen", "PrinterMark", "TrapNet", "Watermark", "3D", "Redact", "RichMedia", "Projection"];

fn producer_family(document: &Document) -> &'static str {
    let producer = document.trailer.get(b"Info").ok().and_then(|info| document.dereference(info).ok()).and_then(|(_, info)| info.as_dict().ok())
        .and_then(|info| info.get(b"Producer").ok()).and_then(|value| value.as_str().ok()).map(|bytes| {
            if bytes.starts_with(&[0xfe, 0xff]) { String::from_utf16_lossy(&bytes[2..].chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect::<Vec<_>>()) } else { String::from_utf8_lossy(bytes).into_owned() }
        }).map(|text| text.to_lowercase());
    let Some(producer) = producer else { return "none" };
    for (needle, family) in [("acrobat", "adobe"), ("adobe pdf library", "adobe"), ("distiller", "adobe"), ("adobe", "adobe"), ("microsoft", "microsoft"), ("itext", "itext"), ("pdfium", "pdfium"), ("ghostscript", "ghostscript"), ("quartz", "apple"), ("foxit", "foxit"), ("nitro", "nitro"), ("bluebeam", "bluebeam"), ("kofax", "kofax"), ("tesseract", "tesseract"), ("libreoffice", "libreoffice"), ("openoffice", "libreoffice"), ("pdf-xchange", "pdf-xchange"), ("tracker", "pdf-xchange"), ("reportlab", "reportlab"), ("pdf workstation", "this app"), ("canon", "scanner"), ("xerox", "scanner"), ("ricoh", "scanner"), ("konica", "scanner"), ("kyocera", "scanner"), ("sharp", "scanner"), ("hp ", "scanner"), ("epson", "scanner"), ("brother", "scanner"), ("lopdf", "lopdf"), ("qpdf", "qpdf"), ("pdfsharp", "pdfsharp"), ("aspose", "aspose")] {
        if producer.contains(needle) { return family; }
    }
    "other"
}

fn quad_order(points: &[f32]) -> &'static str {
    let [x1, y1, x2, y2, x3, y3, x4, y4] = [points[0], points[1], points[2], points[3], points[4], points[5], points[6], points[7]];
    let near = |a: f32, b: f32| (a - b).abs() <= 0.01 * (1.0 + a.abs().max(b.abs()));
    if near(y1, y2) && near(y3, y4) && near(x1, x3) && near(x2, x4) && y1 >= y3 { return "acrobat (TL,TR,BL,BR)"; }
    if near(y1, y2) && near(y3, y4) && near(x2, x3) && near(x1, x4) && y3 >= y1 { return "counter-clockwise (BL,BR,TR,TL)"; }
    if near(y1, y2) && near(y3, y4) { return "axis-aligned, other order"; }
    "rotated or skewed"
}

#[cfg(windows)]
pub(crate) fn is_reparse_point(metadata: &std::fs::Metadata) -> bool { use std::os::windows::fs::MetadataExt; metadata.file_attributes() & 0x400 != 0 || metadata.file_type().is_symlink() }
#[cfg(not(windows))]
pub(crate) fn is_reparse_point(metadata: &std::fs::Metadata) -> bool { metadata.file_type().is_symlink() }

/// Removes a scratch folder when the test ends, passing or failing.
struct RemoveOnDrop(PathBuf);
impl Drop for RemoveOnDrop { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

#[test]
fn census_walk_skips_reparse_points() {
    let guard = RemoveOnDrop(std::env::temp_dir().join(format!("sm3-census-walk-{}", std::process::id())));
    let folder = guard.0.clone();
    std::fs::create_dir_all(folder.join("real")).unwrap();
    let plain = std::fs::metadata(folder.join("real")).unwrap();
    assert!(!is_reparse_point(&plain), "an ordinary folder is walked");
    #[cfg(windows)]
    {
        let junction = folder.join("junction");
        let made = crate::child_job::test_output(std::process::Command::new("cmd.exe").args(["/c", "mklink", "/J"]).arg(&junction).arg(folder.join("real"))).unwrap();
        assert!(made.status.success(), "mklink /J failed");
        let entry = std::fs::read_dir(&folder).unwrap().flatten().find(|entry| entry.file_name() == "junction").unwrap();
        assert!(is_reparse_point(&entry.metadata().unwrap()), "a junction is skipped");
    }
    drop(guard);
    assert!(!folder.exists());
}

/// Reads at most `limit + 1` bytes, so a file that grew after its size was checked is still bounded.
pub(crate) fn read_bounded(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Read-only census of annotations in a folder of real PDFs (design E7, E12). Prints counts and fixed
/// buckets only: never a file name, path, author, body, URI, attachment name or raw producer string.
/// `SM3_ANNOT_CENSUS_DIR=<folder> cargo test --release --bins annotation_census -- --ignored --nocapture`
#[test]
#[ignore = "manual read-only census: set SM3_ANNOT_CENSUS_DIR"]
fn annotation_census_real_files() {
    let Ok(folder) = std::env::var("SM3_ANNOT_CENSUS_DIR") else { return };
    let started = std::time::Instant::now();
    let mut pending = vec![PathBuf::from(folder)];
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut add = |key: String, amount: usize| *counts.entry(key).or_insert(0) += amount;
    let (mut files, mut unreadable, mut loaded, mut annotated, mut max_per_file) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let (mut ink_max_strokes, mut ink_max_points, mut ink_max_file_points) = (0usize, 0usize, 0usize);
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            // DirEntry metadata does not follow links; reparse points (junctions, symlinks, cloud
            // placeholders) are skipped so the walk never leaves the folder it was given.
            let Ok(metadata) = entry.metadata() else { unreadable += 1; continue };
            if is_reparse_point(&metadata) { add("skipped: reparse point".into(), 1); continue; }
            if metadata.is_dir() { pending.push(path); continue; }
            if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) { continue; }
            files += 1;
            if metadata.len() > 512 * 1024 * 1024 { add("skipped: over 512 MiB".into(), 1); continue; }
            let Ok(bytes) = read_bounded(&path, 512 * 1024 * 1024) else { unreadable += 1; continue };
            if bytes.len() > 512 * 1024 * 1024 { add("skipped: over 512 MiB".into(), 1); continue; }
            let Ok(document) = crate::pdf_load::load(&bytes) else { add("files: refused by pdf_load".into(), 1); continue };
            loaded += 1;
            let family = producer_family(&document);
            let mut in_file = 0usize;
            let mut ink_points_in_file = 0usize;
            for (_, page) in document.get_pages() {
                let Ok(page) = document.get_dictionary(page) else { continue };
                let Ok(annots) = page.get(b"Annots") else { continue };
                let annots = match annots { Object::Reference(id) => { add("pages: indirect /Annots array".into(), 1); document.get_object(*id).ok().and_then(|value| value.as_array().ok()) }, other => other.as_array().ok() };
                let Some(annots) = annots else { add("pages: /Annots not an array".into(), 1); continue };
                for entry in annots {
                    let annotation = match entry { Object::Reference(id) => document.get_dictionary(*id).ok(), Object::Dictionary(dict) => { add("annotations: inline dictionary".into(), 1); Some(dict) }, _ => None };
                    let Some(annotation) = annotation else { add("annotations: null or non-dictionary entry".into(), 1); continue };
                    in_file += 1;
                    let subtype = annotation.get(b"Subtype").and_then(Object::as_name).ok().and_then(|name| std::str::from_utf8(name).ok()).filter(|name| CENSUS_KNOWN.contains(name)).unwrap_or("(other or missing)");
                    add(format!("subtype: {subtype}"), 1);
                    if subtype == "Widget" { continue; }
                    add(format!("producer family of non-widget annotations: {family}"), 1);
                    for (key, label) in [(b"AP".as_slice(), "/AP"), (b"T", "/T author"), (b"RC", "/RC rich text"), (b"IRT", "/IRT reply or state"), (b"Popup", "/Popup"), (b"NM", "/NM"), (b"CreationDate", "/CreationDate"), (b"M", "/M"), (b"Subj", "/Subj"), (b"CA", "/CA"), (b"BS", "/BS"), (b"BE", "/BE"), (b"DS", "/DS"), (b"IT", "/IT"), (b"State", "/State"), (b"AA", "/AA"), (b"A", "/A"), (b"OC", "/OC"), (b"StructParent", "/StructParent"), (b"Rotate", "/Rotate (non-standard)")] {
                        if annotation.has(key) { add(format!("key present: {label}"), 1); }
                    }
                    if !annotation.has(b"AP") && subtype != "Popup" && subtype != "Link" { add(format!("no /AP: {subtype}"), 1); }
                    if let Ok(flags) = annotation.get(b"F").and_then(Object::as_i64) { if flags & 2 != 0 { add("flag: Hidden".into(), 1); } if flags & 32 != 0 { add("flag: NoView".into(), 1); } if flags & 128 != 0 { add("flag: Locked".into(), 1); } }
                    if matches!(subtype, "Highlight" | "Underline" | "StrikeOut" | "Squiggly" | "Redact" | "Link") {
                        if let Ok(points) = annotation.get(b"QuadPoints").and_then(Object::as_array) {
                            let values = points.iter().filter_map(|value| value.as_float().ok()).collect::<Vec<_>>();
                            if values.len() == points.len() && !values.is_empty() && values.len() % 8 == 0 { for quad in values.chunks_exact(8) { add(format!("quad order ({}): {}", if subtype == "Link" { "Link" } else { "markup" }, quad_order(quad)), 1); } }
                            else { add("quad points: malformed".into(), 1); }
                        }
                    }
                    if let Ok(contents) = annotation.get(b"Contents").and_then(Object::as_str) { add(format!("contents encoding: {}", if contents.starts_with(&[0xfe, 0xff]) { "UTF-16BE" } else { "PDFDocEncoding or other" }), 1); }
                    // Phase 2 targets (slice plan P2-6 to P2-12): annotations carrying the keys the editor for their
                    // type depends on.
                    let has = |key: &[u8]| annotation.has(key);
                    let candidate = match subtype {
                        "Ink" => has(b"InkList"), "FreeText" => has(b"DA"), "Line" => has(b"L"), "Polygon" | "PolyLine" => has(b"Vertices"),
                        "Highlight" | "Underline" | "StrikeOut" | "Squiggly" => has(b"QuadPoints"), "Square" | "Circle" | "Stamp" | "Caret" | "Text" => true, _ => false,
                    };
                    if candidate { add(format!("phase 2 editable candidate: {subtype}{}", if has(b"RC") { " (with /RC)" } else { "" }), 1); }
                    if has(b"StructParent") { add(format!("annotation with /StructParent: {subtype}"), 1); }
                    if subtype == "Ink" {
                        // P2-7g: Ink against the limits and the SM7 style-edit conditions. Counts and fixed buckets only.
                        let band = |value: usize, bands: &[(usize, &'static str)]| bands.iter().find(|(limit, _)| value <= *limit).map_or("over the last band", |(_, label)| *label);
                        match annotation.get(b"InkList").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_array().ok()) {
                            Some(list) => {
                                let strokes = list.len();
                                let points: usize = list.iter().filter_map(|stroke| document.dereference(stroke).ok().and_then(|(_, stroke)| stroke.as_array().ok()).map(|values| values.len() / 2)).sum();
                                ink_points_in_file += points;
                                add(format!("ink: strokes per annotation: {}", band(strokes, &[(0, "0"), (1, "1"), (10, "2-10"), (100, "11-100"), (1_024, "101-1,024")])), 1);
                                add(format!("ink: points per annotation: {}", band(points, &[(100, "0-100"), (1_000, "101-1,000"), (10_000, "1,001-10,000"), (131_072, "10,001-131,072")])), 1);
                                ink_max_strokes = ink_max_strokes.max(strokes); ink_max_points = ink_max_points.max(points);
                            }
                            None => add("ink: /InkList missing or not an array".into(), 1),
                        }
                        match crate::annotation_patch::read_foreign_ink(&document, annotation) {
                            Ok(ink) => {
                                add("ink: passes the strict editable read".into(), 1);
                                add(format!("ink: /C components: {}", ink.color.as_ref().map_or("absent".to_owned(), |color| color.len().to_string())), 1);
                                add(format!("ink: /BS /W: {}", if ink.width == 0.0 { "0" } else if ink.width <= 1.0 { "up to 1" } else if ink.width <= 3.0 { "1-3" } else if ink.width <= 12.0 { "3-12" } else { "over 12" }), 1);
                                add(format!("ink: /CA: {}", if ink.opacity == 1.0 { "1" } else { "below 1" }), 1);
                                let needed = crate::annotation_model::ink_bounds(&ink.strokes, ink.width);
                                add(format!("ink: strokes plus width fit /Rect: {}", needed.left >= ink.rect.left && needed.bottom >= ink.rect.bottom && needed.right <= ink.rect.right && needed.top <= ink.rect.top), 1);
                            }
                            Err(reason) => add(format!("ink: refused by the strict editable read: {reason}"), 1),
                        }
                        for key in [b"BE".as_slice(), b"Path", b"BM", b"OC", b"ca", b"Border", b"AS", b"IT", b"Popup", b"RC", b"IRT"] {
                            if annotation.has(key) { add(format!("ink: key present: /{}", String::from_utf8_lossy(key)), 1); }
                        }
                        // P2-7g follow-up (SM7 M-1, code review P2): intent, legacy /Border and the appearance's blend
                        // mode. Fixed buckets only; an intent outside the known list is counted as "other".
                        let intent = annotation.get(b"IT").ok().and_then(|value| value.as_name().ok()).map(|name| match name {
                            b"Ink" | b"InkHighlight" | b"InkPen" | b"InkPencil" | b"InkMarker" | b"InkSignature" => String::from_utf8_lossy(name).into_owned(),
                            _ => "other".to_owned(),
                        });
                        add(format!("ink: /IT value: {}", intent.as_deref().unwrap_or("absent")), 1);
                        if let Ok(border) = annotation.get(b"Border").and_then(Object::as_array) {
                            add(format!("ink: /Border: {} entries, /BS {}", border.len(), if annotation.has(b"BS") { "present" } else { "absent" }), 1);
                        }
                        let blend = annotation.get(b"AP").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok())
                            .and_then(|ap| ap.get(b"N").ok()).and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_stream().ok())
                            .map(|stream| {
                                let states = stream.dict.get(b"Resources").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok())
                                    .and_then(|resources| resources.get(b"ExtGState").ok()).and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok());
                                let modes = states.map(|states| states.iter().filter_map(|(_, state)| document.dereference(state).ok().and_then(|(_, state)| state.as_dict().ok()).and_then(|state| state.get(b"BM").ok()).and_then(|mode| mode.as_name().ok()).map(|mode| if mode == b"Multiply" { "Multiply" } else if mode == b"Normal" { "Normal" } else { "other" })).collect::<Vec<_>>()).unwrap_or_default();
                                if modes.is_empty() { "none" } else if modes.contains(&"Multiply") { "Multiply" } else if modes.contains(&"other") { "other" } else { "Normal" }
                            }).unwrap_or("no /AP /N stream");
                        add(format!("ink: appearance blend mode: {blend} (/IT {})", intent.as_deref().unwrap_or("absent")), 1);
                        let style = annotation.get(b"BS").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok());
                        if let Some(style) = style { add(format!("ink: /BS /S: {}", match style.get(b"S").ok().and_then(|value| value.as_name().ok()) { None => "absent", Some(b"S") => "solid", Some(_) => "other" }), 1); }
                        let known: &[&[u8]] = &[b"Type", b"Subtype", b"Rect", b"InkList", b"BS", b"C", b"CA", b"ca", b"F", b"P", b"NM", b"T", b"M", b"CreationDate", b"AP", b"AS", b"Popup", b"Subj", b"Contents", b"RC", b"IT", b"Border", b"BE", b"BM", b"OC", b"Path", b"IRT", b"RT", b"StructParent"];
                        if annotation.iter().any(|(key, _)| !known.contains(&key.as_slice())) { add("ink: has a key outside the known list".into(), 1); }
                    }
                    if matches!(subtype, "Square" | "Circle" | "Line" | "Polygon" | "PolyLine") {
                        for bucket in shape_census(&document, annotation, subtype, family) { add(bucket, 1); }
                    }
                    if subtype == "FreeText" {
                        for bucket in freetext_census(&document, annotation, family) { add(bucket, 1); }
                        for bucket in rc_census(&document, annotation) { add(bucket, 1); }
                    }
                }
            }
            ink_max_file_points = ink_max_file_points.max(ink_points_in_file);
            if in_file > 0 {
                annotated += 1;
                max_per_file = max_per_file.max(in_file);
                add(format!("annotated files by producer family: {family}"), 1);
                let survey = crate::annotations::survey(&document, &std::collections::HashSet::new());
                add("view-only survey: annotations listed".into(), survey.pages.iter().map(Vec::len).sum());
                add("view-only survey: not listed (over a limit)".into(), survey.truncated);
                add(format!("view-only survey: page count matches: {}", survey.pages.len() == document.get_pages().len()), 1);
                let verdict = match crate::comments::read(&document) { Ok(_) => "accepted", Err(reason) if reason.contains("forms, tagged") => "refused: form, tagged, labels or threads", Err(reason) if reason.contains("Signed") => "refused: signed", Err(reason) if reason.contains("Encrypted") => "refused: encrypted", Err(reason) if reason.contains("262,144") => "refused: over the entry cap", Err(reason) if reason.contains("malformed annotation array") => "refused: malformed /Annots", Err(_) => "refused: other" };
                add(format!("today's comments::read on annotated files: {verdict}"), 1);
                // P2-0: split the structure refusal by catalog key. A file can have several; each combination is
                // one bucket, and each key is also counted on its own (overlapping).
                let catalog = document.catalog().ok();
                let structure: Vec<&str> = [(b"AcroForm".as_slice(), "forms"), (b"StructTreeRoot", "tagged"), (b"PageLabels", "page labels"), (b"Threads", "threads")].into_iter()
                    .filter(|(key, _)| catalog.is_some_and(|catalog| catalog.has(key))).map(|(_, label)| label).collect();
                for label in &structure { add(format!("annotated files with structure (overlapping): {label}"), 1); }
                add(format!("annotated files by structure combination: {}", if structure.is_empty() { "none".to_owned() } else { structure.join(" + ") }), 1);
                add(format!("annotated files by structure combination and producer family: {} / {family}", if structure.is_empty() { "none".to_owned() } else { structure.join(" + ") }), 1);
                if structure.len() == 1 { add(format!("annotated files refused by one structure only: {}", structure[0]), 1); }
                let mut bands = [(1usize, "1"), (10, "2-10"), (100, "11-100"), (1_000, "101-1,000"), (usize::MAX, "over 1,000")].into_iter();
                let band = bands.find(|(limit, _)| in_file <= *limit).map(|(_, label)| label).unwrap();
                add(format!("annotations per annotated file: {band}"), 1);
            }
        }
    }
    println!("annotation census: {files} PDF files, {unreadable} unreadable, {loaded} loaded by pdf_load, {annotated} with annotations, at most {max_per_file} in one file, {:?}", started.elapsed());
    for (key, value) in counts { println!("  {key}: {value}"); }
    println!("ink maxima: {ink_max_strokes} strokes and {ink_max_points} points in one annotation, {ink_max_file_points} points in one file");
}

/// P2-7c K6: Ink in one document as a survey's Ink read budget would charge it: the drawings listed in every page's
/// `/Annots` (indirect or inline), and their `/InkList` points, a shared array counted once per drawing that
/// reads it. Returns (drawings, drawings whose `/InkList` is not an array of arrays, points).
fn ink_points_in_document(document: &Document) -> (usize, usize, usize) {
    let (mut drawings, mut unreadable, mut points) = (0usize, 0usize, 0usize);
    for (_, page) in document.get_pages() {
        let Ok(page) = document.get_dictionary(page) else { continue };
        let Some(annots) = page.get(b"Annots").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_array().ok()) else { continue };
        for entry in annots {
            let Some(annotation) = document.dereference(entry).ok().and_then(|(_, value)| value.as_dict().ok()) else { continue };
            if annotation.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Ink") { continue; }
            drawings += 1;
            let list = annotation.get(b"InkList").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_array().ok());
            let strokes = list.map(|list| list.iter().map(|stroke| document.dereference(stroke).ok().and_then(|(_, stroke)| stroke.as_array().ok()).map(Vec::len)).collect::<Option<Vec<_>>>());
            match strokes.flatten() { Some(lengths) => points += lengths.iter().map(|length| length / 2).sum::<usize>(), None => unreadable += 1 }
        }
    }
    (drawings, unreadable, points)
}

#[test]
fn ink_points_in_document_counts_every_listed_drawing_and_each_read_of_a_shared_array() {
    let mut document = Document::with_version("1.7");
    let pages = document.new_object_id();
    let shared = document.add_object(Object::Array((0..20).map(Object::from).collect()));
    let ink = |list: Object| dictionary! { "Type" => "Annot", "Subtype" => "Ink", "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()], "InkList" => list };
    let first = document.add_object(ink(vec![Object::Reference(shared), vec![Object::from(1), 2.into(), 3.into(), 4.into()].into()].into()));
    let second = document.add_object(ink(vec![Object::Reference(shared)].into()));
    let broken = document.add_object(ink(vec![Object::from(5)].into()));
    let square = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square", "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()] });
    let annots = document.add_object(Object::Array(vec![first.into(), second.into(), square.into()]));
    let page_one = document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()], "Annots" => annots });
    let page_two = document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        "Annots" => vec![Object::Reference(second), broken.into(), Object::Dictionary(ink(vec![vec![Object::from(0), 0.into()].into()].into()))] });
    document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page_one.into(), page_two.into()], "Count" => 2 }));
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    document.trailer.set("Root", catalog);
    // Page 1: 10 + 2 and 10; page 2: the second drawing again (10), the broken one, and an inline one (1).
    assert_eq!(ink_points_in_document(&document), (5, 1, 33));
}

/// P2-7c K6 (SM7): the largest total Ink points in one real file, to set the survey's Ink read budget at no less
/// than twice that, under the 2,097,152-point ceiling. Reads one file at a time with a 2-minute limit per file.
/// Prints fixed buckets, a progress count every 500 files and the maxima only: never a file name, path or
/// document value other than those counts.
/// `SM3_ANNOT_CENSUS_DIR=<folder> cargo test --release --bins ink_points_per_file_census -- --ignored --nocapture`
#[test]
#[ignore = "manual read-only census: set SM3_ANNOT_CENSUS_DIR"]
fn ink_points_per_file_census_real_files() {
    let Ok(folder) = std::env::var("SM3_ANNOT_CENSUS_DIR") else { return };
    let started = std::time::Instant::now();
    let mut pending = vec![PathBuf::from(folder)];
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    let (mut files, mut loaded, mut max_points, mut max_drawings) = (0usize, 0usize, 0usize, 0usize);
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else { *counts.entry("unreadable entry").or_insert(0) += 1; continue };
            if is_reparse_point(&metadata) { *counts.entry("skipped: reparse point").or_insert(0) += 1; continue; }
            if metadata.is_dir() { pending.push(path); continue; }
            if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) { continue; }
            files += 1;
            if files % 500 == 0 { println!("  progress: {files} PDF files, {:?}", started.elapsed()); }
            if metadata.len() > 512 * 1024 * 1024 { *counts.entry("skipped: over 512 MiB").or_insert(0) += 1; continue; }
            // One file at a time, on its own thread with a 2-minute limit. A file past the limit is counted as
            // skipped and its thread is left to finish on its own, so one file never holds up the walk.
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let result = match read_bounded(&path, 512 * 1024 * 1024) {
                    Err(_) => Err("unreadable file"),
                    Ok(bytes) => crate::pdf_load::load(&bytes).map(|document| ink_points_in_document(&document)).map_err(|_| "refused by pdf_load"),
                };
                let _ = sender.send(result);
            });
            let (drawings, unreadable, points) = match receiver.recv_timeout(std::time::Duration::from_secs(120)) {
                Ok(Ok(found)) => found,
                Ok(Err(label)) => { *counts.entry(label).or_insert(0) += 1; continue; }
                Err(_) => { *counts.entry("skipped: over 2 minutes").or_insert(0) += 1; continue; }
            };
            loaded += 1;
            *counts.entry("drawings with an unreadable /InkList").or_insert(0) += unreadable;
            if drawings == 0 { continue; }
            *counts.entry("files with Ink").or_insert(0) += 1;
            *counts.entry("drawings").or_insert(0) += drawings;
            max_points = max_points.max(points);
            max_drawings = max_drawings.max(drawings);
            let band = [(1_000usize, "points per file: 1-1,000"), (10_000, "points per file: 1,001-10,000"), (100_000, "points per file: 10,001-100,000"), (262_144, "points per file: 100,001-262,144"),
                (1_048_576, "points per file: 262,145-1,048,576"), (2_097_152, "points per file: 1,048,577-2,097,152")].into_iter().find(|(limit, _)| points <= *limit).map_or("points per file: over 2,097,152", |(_, label)| label);
            *counts.entry(band).or_insert(0) += 1;
        }
    }
    println!("ink points census: {files} PDF files, {loaded} loaded by pdf_load, {:?}", started.elapsed());
    for (key, value) in counts { println!("  {key}: {value}"); }
    println!("ink per-file maxima: {max_points} points and {max_drawings} drawings in one file");
}

/// P2-7h: how one drawing's pixels compare inside its displayed rectangle. `ink`: pixels the drawings change on
/// the original (against a copy with them flagged Hidden; PDFium's page-only render still draws annotations
/// with an appearance); `multiply` and `normal`: pixels where the
/// redrawn file differs from the original; `max_*`: the largest channel difference. A channel difference of more
/// than `INK_TOLERANCE` counts, so anti-aliasing at stroke edges does not. `interior_multiply`: Multiply-redraw
/// differences more than `EDGE_RADIUS` pixels from any pixel the original drawing leaves alone, i.e. not along a
/// stroke edge.
#[derive(Debug, Default)]
struct InkComparison { pixels: usize, ink: usize, multiply: usize, normal: usize, max_multiply: u8, max_normal: u8, interior_multiply: usize }
const INK_TOLERANCE: u8 = 24;
const EDGE_RADIUS: usize = 6;

/// Renders the original, the Multiply redraw and the Normal redraw of each listed page with the app's viewer
/// flags (and the original once more with the drawings hidden), then compares the pixels inside each rectangle.
/// Pages are 0-based source indexes; each is rendered at 2 pixels per point, at most 3,000 pixels a side.
fn compare_ink_renders(engine: &crate::pdf_engine::InProcessEngine, redraws: InkRedraws, pages: &[(usize, Vec<crate::editor::CropBox>)]) -> Result<Vec<Vec<Option<InkComparison>>>, String> {
    use crate::pdf_engine::{EngineDocument, PageTarget, PdfEngine, RenderMode};
    let load = |bytes: Vec<u8>| engine.load_from_vec(bytes, None).map_err(|error| format!("{error:?}"));
    let (original, hidden, multiply, normal) = (load(redraws.original)?, load(redraws.hidden)?, load(redraws.multiply)?, load(redraws.normal)?);
    let mut out = Vec::new();
    for (source, rects) in pages {
        let spec = crate::editor::PageSpec { source: *source, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() };
        let (width, height) = original.planned_page_size(&spec)?;
        let scale = 2.0f32.min(3_000.0 / width.max(height));
        let (w, h) = (((width * scale).round() as u32).max(1), ((height * scale).round() as u32).max(1));
        let render = |document: &crate::pdf_engine::InProcessDocument<'_>, mode| -> Result<Vec<u8>, String> {
            let mut buffer = vec![0u8; crate::pdf_engine::bgra_len(w, h).unwrap()];
            document.render_bgra_into(PageTarget::Planned(&spec), mode, w, h, &mut buffer).map_err(|error| format!("{error:?}"))?;
            Ok(buffer)
        };
        let (base, plain, multiplied, plain_redraw) = (render(&original, RenderMode::Viewer)?, render(&hidden, RenderMode::Viewer)?, render(&multiply, RenderMode::Viewer)?, render(&normal, RenderMode::Viewer)?);
        let shown = original.displayed_note_rects(&spec, rects)?;
        out.push(shown.into_iter().map(|rect| rect.map(|rect| {
            let x0 = (rect.x * f64::from(w)).floor() as usize;
            let y0 = (rect.y * f64::from(h)).floor() as usize;
            let x1 = (((rect.x + rect.width) * f64::from(w)).ceil() as usize).min(w as usize);
            let y1 = (((rect.y + rect.height) * f64::from(h)).ceil() as usize).min(h as usize);
            let difference = |a: &[u8], b: &[u8], at: usize| (0..3).map(|channel| a[at + channel].abs_diff(b[at + channel])).max().unwrap();
            let mut comparison = InkComparison::default();
            let at = |x: usize, y: usize| (y * w as usize + x) * 4;
            let inked = |x: usize, y: usize| difference(&base, &plain, at(x, y)) > INK_TOLERANCE;
            for y in y0..y1 { for x in x0..x1 {
                comparison.pixels += 1;
                if inked(x, y) { comparison.ink += 1; }
                let (m, n) = (difference(&base, &multiplied, at(x, y)), difference(&base, &plain_redraw, at(x, y)));
                if m > INK_TOLERANCE {
                    comparison.multiply += 1;
                    let near_edge = (y.saturating_sub(EDGE_RADIUS)..(y + EDGE_RADIUS + 1).min(h as usize)).any(|ny| (x.saturating_sub(EDGE_RADIUS)..(x + EDGE_RADIUS + 1).min(w as usize)).any(|nx| !inked(nx, ny)));
                    if !near_edge { comparison.interior_multiply += 1; }
                }
                if n > INK_TOLERANCE { comparison.normal += 1; }
                comparison.max_multiply = comparison.max_multiply.max(m);
                comparison.max_normal = comparison.max_normal.max(n);
            } }
            comparison
        })).collect());
    }
    Ok(out)
}

/// An Acrobat-shaped highlighter drawing over black text and a coloured band, built in the shape the P2-7h count
/// found on all 4,425 real ones: an outer form at the identity matrix with a BBox the size of `/Rect` at the
/// origin that sets an `/AIS false /BM /Multiply` state, then (below opacity 1) an `/AIS false` state with `/CA`
/// and `/ca` equal to the annotation's, then draws a transparency-group form that draws a third form, translated
/// by its matrix, holding `1 J`, the `/C` colour as `RG`, the `/BS /W` width as `w` and one stroked path (no
/// `j`). With `curved`, each segment is a `c` curve bowed off the straight line, as Acrobat smooths most strokes;
/// otherwise `l` lines, as on 3 real ones. Returns the page with the drawing as annotation 0.
fn acrobat_highlighter(points: &[(f32, f32)], color: [f32; 3], width: f32, opacity: f32, curved: bool) -> (Document, lopdf::ObjectId) {
    let mut document = Document::with_version("1.7");
    let pages = document.new_object_id();
    let font = document.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let content = document.add_object(Stream::new(dictionary! {}, b"0.2 0.5 0.9 rg 20 60 160 30 re f BT /F1 24 Tf 0 g 24 110 Td (HIGHLIGHT ME) Tj ET".to_vec()));
    let rect = crate::annotation_model::ink_bounds(&[points.to_vec()], width);
    let [r, g, b] = color;
    let mut path = format!("1 J\n{r} {g} {b} RG\n{width} w\n{} {} m\n", points[0].0, points[0].1);
    for pair in points.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        if curved { path.push_str(&format!("{} {} {} {} {x1} {y1} c\n", x0 + (x1 - x0) / 3.0, y0 + (y1 - y0) / 3.0 + 2.0, x0 + 2.0 * (x1 - x0) / 3.0, y0 + 2.0 * (y1 - y0) / 3.0 + 2.0)); }
        else { path.push_str(&format!("{x1} {y1} l\n")); }
    }
    path.push_str("S\n");
    let size = vec![0.into(), 0.into(), Object::Real(rect.right - rect.left), Object::Real(rect.top - rect.bottom)];
    let identity = || vec![1.into(), 0.into(), 0.into(), 1.into(), 0.into(), 0.into()];
    let stroke = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![Object::Real(rect.left), Object::Real(rect.bottom), Object::Real(rect.right), Object::Real(rect.top)],
        "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), Object::Real(-rect.left), Object::Real(-rect.bottom)], "Resources" => dictionary! {} }, path.into_bytes()));
    let group = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => size.clone(), "Matrix" => identity(),
        "Group" => dictionary! { "S" => "Transparency" }, "Resources" => dictionary! { "XObject" => dictionary! { "Fm1" => stroke } } }, b"/Fm1 Do\n".to_vec()));
    let mut states = dictionary! { "GS0" => dictionary! { "Type" => "ExtGState", "AIS" => false, "BM" => "Multiply" } };
    let mut outer = String::from("/GS0 gs\n");
    if opacity < 1.0 { states.set("GS1", dictionary! { "Type" => "ExtGState", "AIS" => false, "CA" => Object::Real(opacity), "ca" => Object::Real(opacity) }); outer.push_str("/GS1 gs\n"); }
    outer.push_str("/Fm0 Do\n");
    let appearance = document.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => size, "Matrix" => identity(),
        "Resources" => dictionary! { "ExtGState" => states, "XObject" => dictionary! { "Fm0" => group } } }, outer.into_bytes()));
    let ink = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Ink", "IT" => "InkHighlight", "F" => 4,
        "Rect" => vec![Object::Real(rect.left), Object::Real(rect.bottom), Object::Real(rect.right), Object::Real(rect.top)],
        "InkList" => crate::annotation_write::ink_list(&[points.to_vec()]), "BS" => dictionary! { "W" => Object::Real(width) },
        "C" => vec![Object::Real(r), Object::Real(g), Object::Real(b)], "CA" => Object::Real(opacity), "Subj" => Object::string_literal("Highlighter"), "AP" => dictionary! { "N" => appearance } });
    let page = document.add_object(dictionary! { "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()], "Contents" => content,
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } }, "Annots" => vec![ink.into()] });
    document.objects.insert(pages, Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }));
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    document.trailer.set("Root", catalog);
    (document, ink)
}

/// The saved original, a copy with the drawings flagged Hidden, and the Multiply and Normal redraws of them.
struct InkRedraws { original: Vec<u8>, hidden: Vec<u8>, multiply: Vec<u8>, normal: Vec<u8> }

/// Redraws each of `ids` with its own colour and width, once with the candidate Multiply entry and once with
/// Normal, and saves those with the original and a copy where the drawings are flagged Hidden. A drawing the
/// redraw refuses is left as it is everywhere; its entry in the returned list is the reason, else its `/Rect`.
fn highlighter_redraws(document: &Document, ids: &[lopdf::ObjectId]) -> Result<(InkRedraws, Vec<Result<crate::editor::CropBox, String>>), String> {
    use crate::annotation_patch::{read_foreign_ink, restyle_foreign_ink_with, CANDIDATE_INTENT_BLENDS};
    use crate::annotation_write::InkBlend;
    let (mut multiply, mut normal, mut hidden) = (document.clone(), document.clone(), document.clone());
    let mut outcomes = Vec::new();
    for id in ids {
        let outcome = (|| -> Result<crate::editor::CropBox, String> {
            let ink = read_foreign_ink(document, document.get_dictionary(*id).map_err(|error| error.to_string())?)?;
            let color = ink.color.ok_or("no /C")?;
            let before = multiply.get_object(*id).map_err(|error| error.to_string())?.clone();
            restyle_foreign_ink_with(&mut multiply, *id, Some(&color), None, "D:20261205120000Z", CANDIDATE_INTENT_BLENDS)?;
            if let Err(reason) = restyle_foreign_ink_with(&mut normal, *id, Some(&color), None, "D:20261205120000Z", &[(b"InkHighlight", InkBlend::Normal)]) {
                multiply.objects.insert(*id, before);
                return Err(reason);
            }
            let annotation = hidden.get_dictionary_mut(*id).map_err(|error| error.to_string())?;
            let flags = annotation.get(b"F").and_then(Object::as_i64).unwrap_or(0);
            annotation.set("F", flags | 2);
            Ok(ink.rect)
        })();
        outcomes.push(outcome);
    }
    let save = |document: &Document| { let mut bytes = Vec::new(); document.clone().save_to(&mut bytes).map(|_| bytes).map_err(|error| error.to_string()) };
    Ok((InkRedraws { original: save(document)?, hidden: save(&hidden)?, multiply: save(&multiply)?, normal: save(&normal)? }, outcomes))
}

/// P2-7h evidence (synthetic): PDFium draws the Multiply redraw of an Acrobat-shaped highlighter with straight
/// segments like the original, and the Normal redraw visibly unlike it, over text and a coloured band. A curved
/// original differs only along its bowed edges. Runs in a child process so
/// this test binary binds PDFium once per process.
#[test]
fn a_multiply_redraw_of_a_highlighter_matches_the_original_in_pdfium() {
    const CHILD: &str = "SM3_INK_BLEND_CHILD";
    const NAME: &str = "comments::lockdown_tests::a_multiply_redraw_of_a_highlighter_matches_the_original_in_pdfium";
    // SM7 P3-2 on b0fc880: a missing PDFium is an environment failure, named as such.
    assert!(library().is_file(), "environment: PDFium missing; run scripts/setup-pdfium.ps1 first");
    if std::env::var_os(CHILD).is_none() {
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"]).env(CHILD, "1")).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("ink-blend-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        for line in stdout.lines().filter(|line| line.contains("ink-blend")) { println!("{line}"); }
        return;
    }
    let engine = crate::pdf_engine::InProcessEngine::bind(library()).unwrap();
    let cases: &[(&str, &[(f32, f32)], [f32; 3], f32, f32, bool)] = &[
        ("yellow, opaque", &[(15.0, 118.0), (90.0, 120.0), (185.0, 117.0)], [1.0, 1.0, 0.0], 16.0, 1.0, false),
        ("green, /CA 0.5", &[(15.0, 75.0), (100.0, 78.0), (185.0, 72.0)], [0.0, 1.0, 0.2], 12.0, 0.5, false),
        ("pink, zigzag", &[(20.0, 40.0), (60.0, 130.0), (100.0, 40.0), (140.0, 130.0), (180.0, 40.0)], [1.0, 0.4, 0.7], 10.0, 0.8, false),
        ("yellow, /CA 0.8, curved", &[(15.0, 118.0), (90.0, 120.0), (185.0, 117.0)], [1.0, 1.0, 0.0], 16.0, 0.8, true),
    ];
    for (label, points, color, width, opacity, curved) in cases {
        let (document, id) = acrobat_highlighter(points, *color, *width, *opacity, *curved);
        let rect = crate::annotation_model::ink_bounds(&[points.to_vec()], *width);
        let (redraws, outcomes) = highlighter_redraws(&document, &[id]).unwrap();
        assert!(outcomes[0].is_ok(), "{label}: {outcomes:?}");
        let result = compare_ink_renders(&engine, redraws, &[(0, vec![rect])]).unwrap();
        let comparison = result[0][0].as_ref().unwrap();
        println!("ink-blend {label}: {comparison:?}");
        assert!(comparison.ink > 500, "{label}: the highlighter is visible");
        assert!(comparison.normal * 10 >= comparison.ink, "{label}: the Normal redraw differs on at least 10% of them (it hides the text)");
        if *curved {
            // The redraw strokes the /InkList points with lines, so it leaves Acrobat's curves where they bow: only
            // along the stroke's edges (code review P3 on b0fc880: a bound on where, not only how many).
            assert!(comparison.multiply > 0, "{label}: the bow is visible");
            assert_eq!(comparison.interior_multiply, 0, "{label}: every difference is within {EDGE_RADIUS} px of the stroke edge");
            assert!(comparison.multiply * 5 <= comparison.ink, "{label}: at most 20% of the ink pixels differ");
        } else {
            assert!(comparison.multiply * 100 <= comparison.ink, "{label}: the Multiply redraw differs on at most 1% of the ink pixels");
        }
    }
    println!("ink-blend-ok");
}

/// P2-10 commit 4 render evidence (synthetic: a fresh build of the `shapes.pdf` fixture, which the committed file
/// must equal). Each shape whose appearance the generator wrote is rendered alone in PDFium with the viewer flags and
/// compared with an independent reference:
/// - a Square or Circle against PDFium's own appearance for the same annotation with `/AP` removed;
/// - a Line, Polygon or PolyLine against its path written by this test as page content (same colours, width,
///   opacity, round joins and caps), which has no line endings, so differences near the two ends are expected.
///
/// Every shape must be visible and draw nothing outside `/Rect`. A Square or Circle must differ from PDFium's own
/// appearance on at most 5% of its ink pixels; a line kind must match its reference away from its ends (at most 1%). Runs in a child process so this test binary binds PDFium once per process.
#[test]
fn shapes_fixture_redraws_render_in_pdfium() {
    const CHILD: &str = "SM3_SHAPES_RENDER_CHILD";
    const NAME: &str = "comments::lockdown_tests::shapes_fixture_redraws_render_in_pdfium";
    assert!(library().is_file(), "environment: PDFium missing; run scripts/setup-pdfium.ps1 first");
    if std::env::var_os(CHILD).is_none() {
        let output = crate::child_job::test_output(std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"]).env(CHILD, "1")).unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("shapes-render-ok"), "child failed:\n{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
        for line in stdout.lines().filter(|line| line.contains("shapes-render")) { println!("{line}"); }
        return;
    }
    use crate::annotation_shapes::ShapeKind;
    use crate::pdf_engine::{EngineDocument, PageTarget, PdfEngine, RenderMode};
    let engine = crate::pdf_engine::InProcessEngine::bind(library()).unwrap();
    // The current builder's output, so a generator change is rendered (code review P2 on 2414cbc); the committed
    // file is held equal to this build by `committed_shapes_fixture_reads_back_as_built`.
    let source = crate::annotations::tests::shapes_fixture();
    let page = source.get_pages()[&1];
    let ids = source.get_dictionary(page).unwrap().get(b"Annots").unwrap().as_array().unwrap().iter().map(|entry| entry.as_reference().unwrap()).collect::<Vec<_>>();
    let spec = crate::editor::PageSpec { source: 0, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: Vec::new() };
    const SCALE: f32 = 2.0;
    let (page_width, page_height) = (612.0f32, 792.0f32);
    let (w, h) = ((page_width * SCALE) as usize, (page_height * SCALE) as usize);
    let render = |document: &Document| -> Vec<u8> {
        let mut bytes = Vec::new(); document.clone().save_to(&mut bytes).unwrap();
        let loaded = engine.load_from_vec(bytes, None).unwrap();
        let mut buffer = vec![0u8; crate::pdf_engine::bgra_len(w as u32, h as u32).unwrap()];
        loaded.render_bgra_into(PageTarget::Planned(&spec), RenderMode::Viewer, w as u32, h as u32, &mut buffer).unwrap();
        buffer
    };
    // The page with only `id` (or nothing) in /Annots, optionally without its /AP, optionally with page content.
    let alone = |id: Option<lopdf::ObjectId>, strip: bool, content: Option<(String, f32)>| -> Document {
        let mut document = source.clone();
        if let (Some(id), true) = (id, strip) { document.get_dictionary_mut(id).unwrap().remove(b"AP"); }
        let content = content.map(|(text, opacity)| (document.add_object(Stream::new(dictionary! {}, text.into_bytes())), opacity));
        let page = document.get_dictionary_mut(page).unwrap();
        page.set("Annots", id.map(|id| vec![Object::Reference(id)]).unwrap_or_default());
        if let Some((stream, opacity)) = content {
            page.set("Contents", stream);
            page.set("Resources", dictionary! { "ExtGState" => dictionary! { "GS0" => dictionary! { "Type" => "ExtGState", "CA" => Object::Real(opacity), "ca" => Object::Real(opacity) } } });
        }
        document
    };
    let blank = render(&alone(None, false, None));
    let difference = |a: &[u8], b: &[u8], at: usize| (0..3).map(|channel| a[at + channel].abs_diff(b[at + channel])).max().unwrap();
    let point = |x: usize, y: usize| ((x as f32 + 0.5) / SCALE, page_height - (y as f32 + 0.5) / SCALE);
    let colour = |values: &[f32], stroke: bool| -> String {
        let text = values.iter().map(|value| format!("{value}")).collect::<Vec<_>>().join(" ");
        match (values.len(), stroke) { (1, true) => format!("{text} G\n"), (3, true) => format!("{text} RG\n"), (4, true) => format!("{text} K\n"), (1, false) => format!("{text} g\n"), (3, false) => format!("{text} rg\n"), (4, false) => format!("{text} k\n"), _ => String::new() }
    };
    let mut checked = 0;
    for id in ids {
        let annotation = source.get_dictionary(id).unwrap().clone();
        let appearance = annotation.get(b"AP").unwrap().as_dict().unwrap().get(b"N").unwrap().as_reference().unwrap();
        if !source.get_object(appearance).unwrap().as_stream().unwrap().content.starts_with(b"q\n") { continue; }
        let shape = crate::annotation_shape_patch::read_foreign_shape(&source, &annotation).unwrap().shape;
        let label = format!("{} {}", shape.kind.subtype(), if annotation.has(b"T") { "(other app's, restyled)" } else { "(app)" });
        let drawn = render(&alone(Some(id), false, None));
        let rect = shape.rect;
        let (mut ink, mut outside) = (0usize, 0usize);
        for y in 0..h { for x in 0..w {
            if difference(&drawn, &blank, (y * w + x) * 4) <= INK_TOLERANCE { continue; }
            let (px, py) = point(x, y);
            if px < rect.left - 0.5 || px > rect.right + 0.5 || py < rect.bottom - 0.5 || py > rect.top + 0.5 { outside += 1; } else { ink += 1; }
        } }
        let (reference, ends) = match shape.kind {
            ShapeKind::Square | ShapeKind::Circle => (render(&alone(Some(id), true, None)), Vec::new()),
            _ => {
                let mut text = String::from("q\n/GS0 gs\n");
                text.push_str(&colour(&shape.stroke, true));
                text.push_str(&colour(&shape.interior, false));
                text.push_str(&format!("{} w 1 j 1 J\n", shape.width));
                for (index, (x, y)) in shape.points.iter().enumerate() { text.push_str(&format!("{x} {y} {}\n", if index == 0 { "m" } else { "l" })); }
                text.push_str(if shape.kind == ShapeKind::Polygon { "h B\nQ\n" } else { "S\nQ\n" });
                let ends = if shape.kind == ShapeKind::Polygon { Vec::new() } else { vec![shape.points[0], shape.points[shape.points.len() - 1]] };
                (render(&alone(None, false, Some((text, shape.opacity)))), ends)
            }
        };
        let reach = 3.0 * shape.width.max(1.0) + shape.width + 2.0;
        let (mut differ, mut away) = (0usize, 0usize);
        for y in 0..h { for x in 0..w {
            if difference(&drawn, &reference, (y * w + x) * 4) <= INK_TOLERANCE { continue; }
            differ += 1;
            let (px, py) = point(x, y);
            if ends.iter().all(|&(ex, ey)| (px - ex).hypot(py - ey) > reach) { away += 1; }
        } }
        println!("shapes-render {label}: ink pixels {ink}, outside /Rect {outside}, differ from reference {differ} ({:.1}% of ink), of those away from the ends {away}", differ as f32 * 100.0 / ink.max(1) as f32);
        assert!(ink > 200, "{label}: the shape is visible");
        assert_eq!(outside, 0, "{label}: nothing is drawn outside /Rect");
        if matches!(shape.kind, ShapeKind::Square | ShapeKind::Circle) { assert!(differ * 20 <= ink, "{label}: within 5% of PDFium's own appearance"); }
        else { assert!(away * 100 <= ink, "{label}: away from its ends the redraw matches the plain path"); }
        checked += 1;
    }
    assert_eq!(checked, 6, "the app arrow and the five restyled shapes");
    println!("shapes-render-ok");
}

/// P2-7h evidence on real work PDFs (read-only; counts and fixed buckets only, never a name or path). For every
/// Ink with `/IT /InkHighlight`: the shape of the other app's appearance, then a redraw of it with its own colour
/// and width (the candidate Multiply entry, and Normal for contrast), compared in PDFium with the viewer flags.
/// `SM3_INK_SHAPE_ONLY=1` counts the shapes without rendering.
/// `SM3_ANNOT_CENSUS_DIR=<folder> cargo test --release --bins ink_highlight_render_comparison -- --ignored --nocapture --exact comments::lockdown_tests::ink_highlight_render_comparison_real_files`
#[test]
#[ignore = "manual read-only comparison: set SM3_ANNOT_CENSUS_DIR"]
fn ink_highlight_render_comparison_real_files() {
    let Ok(folder) = std::env::var("SM3_ANNOT_CENSUS_DIR") else { return };
    let shape_only = std::env::var_os("SM3_INK_SHAPE_ONLY").is_some();
    let started = std::time::Instant::now();
    let engine = crate::pdf_engine::InProcessEngine::bind(library()).unwrap();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut add = |key: String| *counts.entry(key).or_insert(0) += 1;
    let mut pending = vec![PathBuf::from(folder)];
    let mut files = 0usize;
    let share = |part: usize, whole: usize| if part == 0 { "0" } else if part * 100 <= whole { "up to 1%" } else if part * 20 <= whole { "1-5%" } else if part * 5 <= whole { "5-20%" } else { "over 20%" };
    let level = |value: u8| match value { 0 => "0", 1..=8 => "1-8", 9..=24 => "9-24", 25..=64 => "25-64", _ => "over 64" };
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else { continue };
            if is_reparse_point(&metadata) { continue; }
            if metadata.is_dir() { pending.push(path); continue; }
            if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) || metadata.len() > 512 * 1024 * 1024 { continue; }
            let Ok(bytes) = read_bounded(&path, 512 * 1024 * 1024) else { continue };
            let Ok(document) = crate::pdf_load::load(&bytes) else { continue };
            files += 1;
            let mut targets: BTreeMap<u32, Vec<lopdf::ObjectId>> = BTreeMap::new();
            let mut profiles: BTreeMap<lopdf::ObjectId, String> = BTreeMap::new();
            for (number, page) in document.get_pages() {
                let Ok(annots) = document.get_dictionary(page).and_then(|page| page.get(b"Annots")) else { continue };
                let Some(annots) = document.dereference(annots).ok().and_then(|(_, value)| value.as_array().ok()) else { continue };
                for entry in annots {
                    let Ok(id) = entry.as_reference() else { continue };
                    let Ok(annotation) = document.get_dictionary(id) else { continue };
                    if annotation.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Ink") && annotation.get(b"IT").and_then(Object::as_name).ok() == Some(b"InkHighlight") {
                        targets.entry(number).or_default().push(id);
                        let (shape, profile) = appearance_shape(&document, annotation);
                        shape.into_iter().for_each(&mut add);
                        add(format!("profile: {profile}"));
                        profiles.insert(id, profile);
                    }
                }
            }
            if targets.is_empty() { continue; }
            add("files with InkHighlight".into());
            if shape_only { continue; }
            // Code review P3 on b0fc880: drawings whose rectangles overlap on a page are redrawn in different
            // passes, so each comparison sees only its own drawing's change.
            let rect_of = |id: &lopdf::ObjectId| crate::annotation_patch::read_foreign_ink(&document, document.get_dictionary(*id).ok()?).ok().map(|ink| ink.rect);
            let overlaps = |a: crate::editor::CropBox, b: crate::editor::CropBox| a.left < b.right && b.left < a.right && a.bottom < b.top && b.bottom < a.top;
            let mut passes: Vec<BTreeMap<u32, Vec<lopdf::ObjectId>>> = Vec::new();
            for (number, list) in &targets {
                for id in list {
                    let rect = rect_of(id);
                    let free = passes.iter().position(|pass| pass.get(number).is_none_or(|placed| placed.iter().all(|other| match (rect, rect_of(other)) { (Some(a), Some(b)) => !overlaps(a, b), _ => true })));
                    let pass = match free { Some(index) => index, None => { passes.push(BTreeMap::new()); passes.len() - 1 } };
                    passes[pass].entry(*number).or_default().push(*id);
                }
            }
            add(format!("files by redraw passes needed: {}", match passes.len() { 1 => "1", 2 => "2", 3..=5 => "3-5", _ => "over 5" }));
            for targets in passes {
            let ids = targets.values().flatten().copied().collect::<Vec<_>>();
            let Ok((redraws, outcomes)) = highlighter_redraws(&document, &ids) else { add("file: could not save the redraws".into()); continue };
            let mut outcomes = outcomes.into_iter();
            let (mut pages, mut compared_profiles) = (Vec::new(), Vec::new());
            for (number, list) in &targets {
                let mut rects = Vec::new();
                for id in list { match outcomes.next().unwrap() { Ok(rect) => { rects.push(rect); compared_profiles.push(profiles[id].clone()); } Err(reason) => add(format!("redraw refused: {reason}")) } }
                if !rects.is_empty() { pages.push((*number as usize - 1, rects)); }
            }
            if pages.is_empty() { continue; }
            match compare_ink_renders(&engine, redraws, &pages) {
                Err(_) => add("file: render failed".into()),
                Ok(results) => for (comparison, profile) in results.into_iter().flatten().zip(compared_profiles) {
                    let Some(comparison) = comparison else { add("compared: not visible on the page".into()); continue };
                    add("compared".into());
                    if comparison.ink == 0 { add("compared: no visible ink pixels".into()); continue; }
                    add(format!("Multiply redraw: ink pixels that differ: {}", share(comparison.multiply, comparison.ink)));
                    add(format!("Multiply redraw by profile: {profile}: ink pixels that differ: {}", share(comparison.multiply, comparison.ink)));
                    add(format!("Normal redraw: ink pixels that differ: {}", share(comparison.normal, comparison.ink)));
                    add(format!("Multiply redraw: largest channel difference: {}", level(comparison.max_multiply)));
                    add(format!("Normal redraw: largest channel difference: {}", level(comparison.max_normal)));
                    add(format!("Multiply redraw: differences away from the stroke edge: {}", if comparison.interior_multiply == 0 { "none" } else { "some" }));
                },
            }
            }
        }
    }
    println!("ink highlighter comparison: {files} PDF files loaded, {:?}", started.elapsed());
    for (key, value) in counts { println!("  {key}: {value}"); }
}

/// Fixed buckets describing another app's highlighter appearance, and a short profile of the features that can
/// change its pixels (used to split the comparison). The outer form and up to two levels of forms it draws with
/// `Do` are each described: operators, line caps and joins, graphics-state keys and blend, whether the opacity
/// matches the annotation's `/CA`, the stroke width and colour against `/BS /W` and `/C`, `/Group`, `/Matrix`
/// and, for the outer form, its BBox against `/Rect`.
fn appearance_shape(document: &Document, annotation: &Dictionary) -> (Vec<String>, String) {
    let resolve = |value: &Object| document.dereference(value).ok().map(|(_, value)| value.clone());
    let Some(stream) = annotation.get(b"AP").ok().and_then(resolve).and_then(|ap| ap.as_dict().ok().and_then(|ap| ap.get(b"N").ok()).and_then(resolve)).and_then(|value| value.as_stream().ok().cloned()) else { return (vec!["shape: no /AP /N stream".into()], "no appearance".into()) };
    let mut out = Vec::new();
    let mut profile = InkProfile::default();
    form_shape(document, annotation, &stream, 0, &mut out, &mut profile);
    let numbers = |value: &Object| resolve(value).and_then(|value| value.as_array().ok().map(|values| values.iter().filter_map(|value| value.as_float().ok()).collect::<Vec<_>>()));
    let rect = annotation.get(b"Rect").ok().and_then(numbers);
    let bbox = stream.dict.get(b"BBox").ok().and_then(numbers);
    out.push(format!("shape: /BBox {}", match (bbox, rect) {
        (Some(bbox), Some(rect)) if bbox.len() == 4 && rect.len() == 4 => {
            let near = |a: f32, b: f32| (a - b).abs() < 0.01;
            if bbox.iter().zip(&rect).all(|(a, b)| near(*a, *b)) { "equals /Rect" } else if near(bbox[2] - bbox[0], rect[2] - rect[0]) && near(bbox[3] - bbox[1], rect[3] - rect[1]) { "same size as /Rect, moved" } else { "other" }
        }
        _ => "missing or malformed",
    }));
    let opacity = annotation.get(b"CA").ok().and_then(|value| value.as_float().ok()).unwrap_or(1.0);
    let profile = format!("curves {}, width {}, opacity {}", if profile.curves { "yes" } else { "no" }, profile.width.unwrap_or("not found"), if opacity < 1.0 { "below 1" } else { "1" });
    (out, profile)
}

#[derive(Default)]
struct InkProfile { curves: bool, width: Option<&'static str> }

fn form_shape(document: &Document, annotation: &Dictionary, stream: &Stream, depth: usize, out: &mut Vec<String>, profile: &mut InkProfile) {
    let level = ["outer", "inner", "inner 2"][depth];
    let resolve = |value: &Object| document.dereference(value).ok().map(|(_, value)| value.clone());
    let numbers = |value: &Object| resolve(value).and_then(|value| value.as_array().ok().map(|values| values.iter().filter_map(|value| value.as_float().ok()).collect::<Vec<_>>()));
    let resources = stream.dict.get(b"Resources").ok().and_then(resolve).and_then(|value| value.as_dict().ok().cloned()).unwrap_or_default();
    let content = stream.decompressed_content().unwrap_or_else(|_| stream.content.clone());
    let annotation_width = annotation.get(b"BS").ok().and_then(resolve).and_then(|style| style.as_dict().ok().and_then(|style| style.get(b"W").ok()).and_then(|value| value.as_float().ok())).unwrap_or(1.0);
    let annotation_color = annotation.get(b"C").ok().and_then(numbers);
    let interior_color = annotation.get(b"IC").ok().and_then(numbers);
    let mut forms = Vec::new();
    match lopdf::content::Content::decode(&content) {
        Ok(content) => {
            const KNOWN: &[&str] = &["q", "Q", "cm", "gs", "w", "J", "j", "M", "d", "RG", "rg", "G", "g", "K", "k", "CS", "cs", "SC", "SCN", "sc", "scn", "m", "l", "c", "v", "y", "h", "re", "S", "s", "f", "F", "f*", "B", "b", "n", "W", "W*", "Do", "BT", "ET"];
            let mut operators = content.operations.iter().map(|operation| if KNOWN.contains(&operation.operator.as_str()) { operation.operator.clone() } else { "other".into() }).collect::<Vec<_>>();
            operators.sort(); operators.dedup();
            out.push(format!("shape {level}: operators {}", operators.join(" ")));
            out.push(format!("shape {level}: paths stroked {}", content.operations.iter().filter(|operation| operation.operator == "S").count().min(3)));
            let float = |value: &Object| value.as_float().ok();
            for operation in &content.operations {
                match operation.operator.as_str() {
                    // SM7 P3-1 on b0fc880: fixed buckets only, never a document integer.
                    "J" | "j" => out.push(format!("shape {level}: {} {}", operation.operator, match operation.operands.first().and_then(|value| value.as_i64().ok()) { Some(0) => "0", Some(1) => "1", Some(2) => "2", _ => "other" })),
                    "c" | "v" | "y" => profile.curves = true,
                    "w" => {
                        let width = operation.operands.first().and_then(float);
                        let bucket = match width { Some(width) if (width - annotation_width).abs() < 0.01 => "equals /BS /W", Some(width) if width < annotation_width => "below /BS /W", Some(_) => "above /BS /W", None => "non-number" };
                        out.push(format!("shape {level}: w {bucket}"));
                        profile.width.get_or_insert(bucket);
                    }
                    "RG" | "rg" | "G" | "g" | "K" | "k" => {
                        let values = operation.operands.iter().filter_map(float).collect::<Vec<_>>();
                        // Fill operators are compared with /IC when the annotation has one (shapes), else with /C.
                        let (expected, name) = if matches!(operation.operator.as_str(), "rg" | "g" | "k") && interior_color.is_some() { (&interior_color, "/IC") } else { (&annotation_color, "/C") };
                        let same = expected.as_ref().is_some_and(|color| color.len() == values.len() && color.iter().zip(&values).all(|(a, b)| (a - b).abs() < 0.002));
                        out.push(format!("shape {level}: {} colour {} {name}", operation.operator, if same { "equals" } else { "differs from" }));
                    }
                    "d" => out.push(format!("shape {level}: d with {} dash entries", match operation.operands.first().and_then(|value| value.as_array().ok()).map(Vec::len) { Some(0) => "0", Some(1..=8) => "1-8", Some(_) => "over 8", None => "malformed" })),
                    "cm" => out.push(format!("shape {level}: cm")),
                    "Do" => if let Some(name) = operation.operands.first().and_then(|value| value.as_name().ok()) {
                        let form = resources.get(b"XObject").ok().and_then(resolve).and_then(|value| value.as_dict().ok().and_then(|forms| forms.get(name).ok()).and_then(resolve)).and_then(|value| value.as_stream().ok().cloned());
                        match form { Some(form) if form.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Form") => forms.push(form), _ => out.push(format!("shape {level}: Do of a non-form or missing XObject")) }
                    },
                    _ => (),
                }
            }
        }
        Err(_) => out.push(format!("shape {level}: content does not decode")),
    }
    let states = resources.get(b"ExtGState").ok().and_then(resolve).and_then(|value| value.as_dict().ok().cloned()).map(|states| states.iter().filter_map(|(_, state)| resolve(state).and_then(|state| state.as_dict().ok().cloned())).collect::<Vec<_>>()).unwrap_or_default();
    out.push(format!("shape {level}: graphics states {}", states.len().min(3)));
    let annotation_opacity = annotation.get(b"CA").ok().and_then(|value| value.as_float().ok()).unwrap_or(1.0);
    for state in &states {
        let mut keys = state.iter().map(|(key, _)| { let key = String::from_utf8_lossy(key).into_owned(); if ["Type", "BM", "CA", "ca", "SMask", "AIS", "LW", "LC", "LJ"].contains(&key.as_str()) { key } else { "other".into() } }).collect::<Vec<_>>();
        keys.sort(); keys.dedup();
        out.push(format!("shape {level}: graphics state keys {}", keys.join(" ")));
        if let Ok(ais) = state.get(b"AIS").and_then(Object::as_bool) { out.push(format!("shape {level}: AIS {ais}")); }
        if let Ok(mode) = state.get(b"BM").and_then(Object::as_name) { out.push(format!("shape {level}: BM {}", if mode == b"Multiply" { "Multiply" } else if mode == b"Normal" { "Normal" } else { "other" })); }
        let opacity = state.get(b"CA").ok().and_then(|value| value.as_float().ok());
        out.push(format!("shape {level}: graphics state /CA {}", match opacity { None => "absent", Some(value) if (value - annotation_opacity).abs() < 0.001 => "equals the annotation /CA", Some(_) => "differs from the annotation /CA" }));
    }
    let group = stream.dict.get(b"Group").ok().and_then(resolve).and_then(|value| value.as_dict().ok().cloned());
    out.push(format!("shape {level}: /Group {}", match group { None => "absent".to_owned(), Some(group) => format!("/S {}, /I {}, /K {}", group.get(b"S").and_then(Object::as_name).map_or("other", |name| if name == b"Transparency" { "Transparency" } else { "other" }), group.get(b"I").and_then(Object::as_bool).map_or("absent".into(), |value| value.to_string()), group.get(b"K").and_then(Object::as_bool).map_or("absent".into(), |value| value.to_string())) }));
    out.push(format!("shape {level}: /Matrix {}", match stream.dict.get(b"Matrix").ok().and_then(numbers) { None => "absent", Some(matrix) if matrix.len() == 6 && matrix[..4] == [1.0, 0.0, 0.0, 1.0] && matrix[4] == 0.0 && matrix[5] == 0.0 => "identity", Some(matrix) if matrix.len() == 6 && matrix[..4] == [1.0, 0.0, 0.0, 1.0] => "translation only", Some(_) => "other" }));
    if depth < 2 { for form in forms.iter().take(2) { form_shape(document, annotation, form, depth + 1, out, profile); } }
}

/// P2-10 census of a shape annotation (Square, Circle, Line, Polygon, PolyLine) against the keys SM7's provisional
/// ruling names, in fixed buckets prefixed with the subtype. Every key is named if it is in the known list,
/// otherwise counted as "other key" (fixed buckets only; code review P3 on `ffcb097`). Never a value from the file
/// beyond fixed bands.
fn shape_census(document: &Document, annotation: &Dictionary, subtype: &str, family: &str) -> Vec<String> {
    let resolve = |value: &Object| document.dereference(value).ok().map(|(_, value)| value.clone());
    let numbers = |value: &Object| -> Option<Vec<f32>> { let values = resolve(value)?.as_array().ok()?.clone(); values.iter().map(|value| resolve(value).and_then(|value| value.as_float().ok()).filter(|value| value.is_finite())).collect() };
    let mut out = vec![format!("producer family: {family}")];
    const KNOWN: &[&str] = &["Type", "Subtype", "Rect", "Contents", "P", "NM", "M", "F", "AP", "AS", "Border", "C", "StructParent", "OC", "T", "Popup", "CA", "ca", "RC", "CreationDate", "IRT", "Subj", "RT", "IT", "ExData", "BS", "IC", "BE", "RD", "L", "LE", "LL", "LLE", "Cap", "LLO", "CP", "Measure", "CO", "Vertices", "Path", "BM", "Rotate", "DA", "DS"];
    for (key, _) in annotation.iter() {
        let key = String::from_utf8_lossy(key);
        out.push(format!("key: {}", if KNOWN.contains(&key.as_ref()) { key.into_owned() } else { "other key".into() }));
    }
    let rect = annotation.get(b"Rect").ok().and_then(numbers).filter(|rect| rect.len() == 4);
    out.push(format!("/Rect: {}", if rect.is_some() { "4 finite numbers" } else { "missing or malformed" }));
    let width = annotation.get(b"BS").ok().and_then(resolve).and_then(|style| style.as_dict().ok().cloned());
    match &width {
        None => out.push("/BS: absent".into()),
        Some(style) => {
            out.push(format!("/BS /S: {}", match style.get(b"S").ok().map(|value| value.as_name()) { None => "absent", Some(Ok(b"S")) => "S", Some(Ok(b"D")) => "D", Some(Ok(b"B")) => "B", Some(Ok(b"I")) => "I", Some(Ok(b"U")) => "U", Some(Ok(_)) => "other name", Some(Err(_)) => "not a name" }));
            out.push(format!("/BS /W: {}", match style.get(b"W").ok().and_then(resolve).and_then(|value| value.as_float().ok()) { None => "absent or non-number", Some(0.0) => "0", Some(value) if value <= 1.0 => "up to 1", Some(value) if value <= 3.0 => "1-3", Some(value) if value <= 12.0 => "3-12", Some(value) if value <= 100.0 => "12-100", Some(_) => "over 100 or negative" }));
            if let Ok(dash) = style.get(b"D") {
                let direct = matches!(dash, Object::Array(_));
                let values = numbers(dash);
                out.push(format!("/BS /D: {}, {}", if direct { "direct" } else { "indirect or not an array" }, match values { None => "malformed".to_owned(), Some(values) => format!("{} entries, {}", match values.len() { 0 => "0", 1..=8 => "1-8", _ => "over 8" }, if values.iter().all(|value| (0.0..=1000.0).contains(value)) && values.iter().any(|value| *value > 0.0) { "in range" } else { "out of range or all zero" }) } ));
            }
        }
    }
    if let Ok(border) = annotation.get(b"Border") { out.push(format!("/Border: {}", match resolve(border).and_then(|value| value.as_array().ok().map(Vec::len)) { Some(3) => "3 entries", Some(4) => "4 entries (dashed)", Some(_) => "other length", None => "not an array" })); }
    if let Ok(effect) = annotation.get(b"BE") {
        let effect = resolve(effect).and_then(|value| value.as_dict().ok().cloned());
        out.push(format!("/BE: /S {}, /I {}", effect.as_ref().and_then(|effect| effect.get(b"S").ok()).map_or("absent", |value| match value.as_name() { Ok(b"C") => "C", Ok(b"S") => "S", _ => "other" }),
            effect.as_ref().and_then(|effect| effect.get(b"I").ok()).and_then(|value| value.as_float().ok()).map_or("absent", |value| if value == 0.0 { "0" } else if value <= 1.0 { "up to 1" } else if value <= 2.0 { "1-2" } else { "other" })));
    }
    let colour = |key: &[u8]| match annotation.get(key) { Err(_) => "absent".to_owned(), Ok(value) => match numbers(value) { None => "malformed".into(), Some(values) if values.iter().any(|value| !(0.0..=1.0).contains(value)) => "out of range".into(), Some(values) => format!("{} components", match values.len() { 0 | 1 | 3 | 4 => values.len().to_string(), _ => "other".into() }) } };
    out.push(format!("/C: {}", colour(b"C")));
    out.push(format!("/IC: {}", colour(b"IC")));
    if let Ok(value) = annotation.get(b"CA") { out.push(format!("/CA: {}", match resolve(value).and_then(|value| value.as_float().ok()) { Some(1.0) => "1", Some(value) if (0.0..1.0).contains(&value) => "below 1", _ => "out of range or non-number" })); }
    if let Ok(value) = annotation.get(b"ca") { let same = resolve(value).and_then(|value| value.as_float().ok()) == annotation.get(b"CA").ok().and_then(resolve).and_then(|value| value.as_float().ok()).or(Some(1.0)); out.push(format!("/ca: {}", if same { "equals /CA" } else { "differs from /CA" })); }
    if let Ok(value) = annotation.get(b"IT") { out.push(format!("/IT: {}", match value.as_name() { Ok(name) if [b"LineArrow".as_slice(), b"LineDimension", b"PolygonCloud", b"PolyLineDimension", b"PolygonDimension"].contains(&name) => String::from_utf8_lossy(name).into_owned(), Ok(_) => "other name".into(), Err(_) => "not a name".into() })); }
    if let Ok(value) = annotation.get(b"RD") {
        out.push(format!("/RD: {}", match (numbers(value), &rect) {
            (Some(rd), Some(rect)) if rd.len() == 4 && rd.iter().all(|value| *value >= 0.0) => {
                let (w, h) = ((rect[2] - rect[0]).abs(), (rect[3] - rect[1]).abs());
                if rd.iter().all(|value| *value == 0.0) { "all zero" } else if rd[0] + rd[2] <= w / 2.0 && rd[1] + rd[3] <= h / 2.0 { "within half of /Rect" } else if rd[0] + rd[2] < w && rd[1] + rd[3] < h { "within /Rect, over half" } else { "insets meet or cross" }
            }
            _ => "malformed or negative",
        }));
    }
    if subtype == "Line" {
        out.push(format!("/L: {}", match annotation.get(b"L").ok().and_then(numbers) { Some(line) if line.len() == 4 => "4 finite numbers", Some(_) => "wrong length", None => "missing or malformed" }));
        for (key, label) in [(b"LL".as_slice(), "/LL"), (b"LLE", "/LLE"), (b"LLO", "/LLO"), (b"CP", "/CP"), (b"CO", "/CO")] {
            if let Ok(value) = annotation.get(key) { out.push(format!("{label}: {}", match resolve(value).and_then(|value| value.as_float().ok()) { Some(0.0) => "0", Some(_) => "non-zero", None => "non-number" })); }
        }
        if let Ok(value) = annotation.get(b"Cap") { out.push(format!("/Cap: {}", match value.as_bool() { Ok(true) => "true", Ok(false) => "false", Err(_) => "not a boolean" })); }
    }
    if matches!(subtype, "Polygon" | "PolyLine") {
        out.push(format!("/Vertices: {}", match annotation.get(b"Vertices").ok().and_then(numbers) { None => "missing or malformed", Some(values) if values.len() % 2 != 0 => "odd count", Some(values) => match values.len() / 2 { 0..=2 => "up to 2 vertices", 3..=10 => "3-10 vertices", 11..=100 => "11-100 vertices", 101..=4096 => "101-4,096 vertices", _ => "over 4,096 vertices" } }));
    }
    if let Ok(value) = annotation.get(b"LE") {
        let names = resolve(value).and_then(|value| value.as_array().ok().cloned());
        const ENDINGS: &[&[u8]] = &[b"None", b"Square", b"Circle", b"Diamond", b"OpenArrow", b"ClosedArrow", b"Butt", b"ROpenArrow", b"RClosedArrow", b"Slash"];
        match names {
            Some(names) if names.len() == 2 => for (side, name) in ["start", "end"].iter().zip(&names) {
                out.push(format!("/LE {side}: {}", match name.as_name() { Ok(name) if ENDINGS.contains(&name) => String::from_utf8_lossy(name).into_owned(), Ok(_) => "other name".into(), Err(_) => "not a name".into() }));
            },
            Some(_) => out.push("/LE: wrong length".into()),
            None => out.push("/LE: not an array".into()),
        }
        out.push(format!("/LE: {}", if matches!(value, Object::Array(_)) { "direct" } else { "indirect" }));
    }
    for key in [b"Measure".as_slice(), b"Path", b"BM", b"OC", b"AS", b"Popup", b"IRT", b"RC", b"T", b"Rotate"] { if annotation.has(key) { out.push(format!("has /{}", String::from_utf8_lossy(key))); } }
    // SM7 F2: the /Rotate value in fixed buckets; a style edit is allowed only when it is absent or a direct 0.
    if let Ok(value) = annotation.get(b"Rotate") {
        out.push(format!("/Rotate value: {}", match value { Object::Integer(0) => "0", Object::Integer(90) => "90", Object::Integer(180) => "180", Object::Integer(270) => "270", Object::Integer(_) => "other integer", Object::Reference(_) => "indirect", _ => "not an integer" }));
    }
    if let Ok(flags) = annotation.get(b"F").and_then(Object::as_i64) {
        for (bit, name) in [(1, "Invisible"), (2, "Hidden"), (4, "Print"), (8, "NoZoom"), (16, "NoRotate"), (32, "NoView"), (64, "ReadOnly"), (128, "Locked"), (256, "ToggleNoView"), (512, "LockedContents")] { if flags & bit != 0 { out.push(format!("/F flag: {name}")); } }
    }
    let ap = annotation.get(b"AP").ok().and_then(resolve).and_then(|value| value.as_dict().ok().cloned());
    out.push(format!("/AP: {}", match &ap { None => "absent".to_owned(), Some(ap) => { let mut keys = ap.iter().map(|(key, _)| String::from_utf8_lossy(key).into_owned()).filter(|key| ["N", "D", "R"].contains(&key.as_str())).collect::<Vec<_>>(); keys.sort(); format!("keys {}", keys.join(" ")) } }));
    if ap.is_some() { out.extend(appearance_shape(document, annotation).0); }
    out.into_iter().map(|bucket| format!("shape census {subtype}: {bucket}")).collect()
}

/// P2-8 census of a FreeText annotation, for the FreeText proposal. Fixed buckets only: font names are classed as
/// standard 14, Acrobat's short alias for one, or other, and text is classed by character range, never shown.
fn freetext_census(document: &Document, annotation: &Dictionary, family: &str) -> Vec<String> {
    let resolve = |value: &Object| document.dereference(value).ok().map(|(_, value)| value.clone());
    let numbers = |value: &Object| -> Option<Vec<f32>> { let values = resolve(value)?.as_array().ok()?.clone(); values.iter().map(|value| resolve(value).and_then(|value| value.as_float().ok()).filter(|value| value.is_finite())).collect() };
    const STANDARD_14: &[&str] = &["Helvetica", "Helvetica-Bold", "Helvetica-Oblique", "Helvetica-BoldOblique", "Times-Roman", "Times-Bold", "Times-Italic", "Times-BoldItalic", "Courier", "Courier-Bold", "Courier-Oblique", "Courier-BoldOblique", "Symbol", "ZapfDingbats"];
    const ALIASES: &[&str] = &["Helv", "HeBo", "HeOb", "HeBO", "TiRo", "TiBo", "TiIt", "TiBI", "Cour", "CoBo", "CoOb", "CoBO", "Symb", "ZaDb"];
    let class_font = |name: &str| if STANDARD_14.contains(&name) { "standard 14" } else if ALIASES.contains(&name) { "Acrobat alias of a standard 14" } else { "other" };
    let class_text = |bytes: &[u8]| -> &'static str {
        let text: Vec<u32> = if bytes.starts_with(&[0xfe, 0xff]) { bytes[2..].chunks(2).map(|pair| u32::from(pair[0]) << 8 | u32::from(*pair.get(1).unwrap_or(&0))).collect() } else { bytes.iter().map(|byte| u32::from(*byte)).collect() };
        if text.is_empty() { "empty" } else if text.iter().all(|c| *c < 0x80) { "ASCII only" } else if text.iter().all(|c| *c < 0x100) { "Latin-1 range" } else if text.iter().all(|c| *c < 0x250 || (0x2000..0x2070).contains(c) || (0x20a0..0x20d0).contains(c)) { "Latin extended or punctuation" } else { "has non-Latin characters" }
    };
    let mut out = vec![format!("producer family: {family}")];
    const KNOWN: &[&str] = &["Type", "Subtype", "Rect", "Contents", "P", "NM", "M", "F", "AP", "AS", "Border", "C", "StructParent", "OC", "T", "Popup", "CA", "ca", "RC", "CreationDate", "IRT", "Subj", "RT", "IT", "ExData", "BS", "BE", "RD", "DA", "Q", "DS", "CL", "LE", "Rotate"];
    for (key, _) in annotation.iter() {
        let key = String::from_utf8_lossy(key);
        out.push(format!("key: {}", if KNOWN.contains(&key.as_ref()) { key.into_owned() } else { "other key".into() }));
    }
    match annotation.get(b"DA").ok().and_then(resolve) {
        None => out.push("/DA: absent".into()),
        Some(Object::String(bytes, _)) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let tokens: Vec<&str> = text.split_ascii_whitespace().collect();
            match tokens.iter().position(|token| *token == "Tf").filter(|at| *at >= 2) {
                None => out.push("/DA: no Tf operator".into()),
                Some(at) => {
                    let name = tokens[at - 2].strip_prefix('/');
                    out.push(format!("/DA font: {}", name.map_or("not a name", class_font)));
                    out.push(format!("/DA size: {}", match tokens[at - 1].parse::<f32>() { Ok(0.0) => "0 (auto)", Ok(size) if size < 6.0 => "under 6", Ok(size) if size <= 12.0 => "6-12", Ok(size) if size <= 24.0 => "12-24", Ok(size) if size <= 72.0 => "24-72", Ok(_) => "over 72 or negative", Err(_) => "not a number" }));
                    if let Some(name) = name {
                        let in_dr = document.catalog().ok().and_then(|catalog| catalog.get(b"AcroForm").ok()).and_then(resolve).and_then(|form| form.as_dict().ok().cloned())
                            .and_then(|form| form.get(b"DR").ok().and_then(resolve)).and_then(|dr| dr.as_dict().ok().cloned()).and_then(|dr| dr.get(b"Font").ok().and_then(resolve))
                            .and_then(|fonts| fonts.as_dict().ok().map(|fonts| fonts.has(name.as_bytes())));
                        out.push(format!("/DA font in /AcroForm /DR: {}", match in_dr { None => "no /DR fonts", Some(true) => "yes", Some(false) => "no" }));
                    }
                }
            }
            let colour = ["rg", "g", "k"].iter().find(|op| tokens.contains(op)).copied().unwrap_or("none");
            out.push(format!("/DA colour operator: {colour}"));
        }
        Some(_) => out.push("/DA: not a string".into()),
    }
    if let Ok(value) = annotation.get(b"Contents").and_then(Object::as_str) { out.push(format!("/Contents: {}, {}", if value.starts_with(&[0xfe, 0xff]) { "UTF-16BE" } else { "PDFDocEncoding or other" }, class_text(value))); }
    if let Ok(value) = annotation.get(b"RC") {
        out.push(format!("/RC: {}", match resolve(value) { Some(Object::String(..)) => "string", Some(Object::Stream(_)) => "stream", _ => "other" }));
        if let Some(Object::String(bytes, _)) = resolve(value) {
            let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
            for (needle, label) in [("font-family", "font-family"), ("font-weight", "font-weight"), ("font-style", "font-style"), ("color", "color"), ("text-align", "text-align"), ("<span", "span"), ("<b>", "b"), ("<i>", "i")] { if text.contains(needle) { out.push(format!("/RC uses: {label}")); } }
        }
    }
    if let Ok(value) = annotation.get(b"DS") { out.push(format!("/DS: {}", match resolve(value) { Some(Object::String(..)) => "string", _ => "other" })); }
    out.push(format!("/IT: {}", match annotation.get(b"IT").ok().map(Object::as_name) { None => "absent".to_owned(), Some(Ok(name)) if [b"FreeText".as_slice(), b"FreeTextCallout", b"FreeTextTypeWriter"].contains(&name) => String::from_utf8_lossy(name).into_owned(), Some(Ok(_)) => "other name".into(), Some(Err(_)) => "not a name".into() }));
    if let Ok(value) = annotation.get(b"CL") { out.push(format!("/CL: {}", match numbers(value).map(|values| values.len()) { Some(4) => "4 numbers", Some(6) => "6 numbers", Some(_) => "other length", None => "malformed" })); }
    if let Ok(value) = annotation.get(b"LE") { out.push(format!("/LE: {}", match resolve(value) { Some(Object::Name(name)) if [b"None".as_slice(), b"Square", b"Circle", b"Diamond", b"OpenArrow", b"ClosedArrow", b"Butt", b"ROpenArrow", b"RClosedArrow", b"Slash"].contains(&name.as_slice()) => String::from_utf8_lossy(&name).into_owned(), Some(Object::Name(_)) => "other name".into(), _ => "not a name".into() })); }
    if let Ok(effect) = annotation.get(b"BE") {
        let effect = resolve(effect).and_then(|value| value.as_dict().ok().cloned());
        out.push(format!("/BE /S: {}", effect.as_ref().and_then(|effect| effect.get(b"S").ok()).map_or("absent", |value| match value.as_name() { Ok(b"C") => "C (cloudy)", Ok(b"S") => "S", _ => "other" })));
    }
    if let Ok(value) = annotation.get(b"Rotate") { out.push(format!("/Rotate: {}", match value { Object::Integer(0) => "0", Object::Integer(90) => "90", Object::Integer(180) => "180", Object::Integer(270) => "270", Object::Integer(_) => "other integer", Object::Reference(_) => "indirect", _ => "not an integer" })); }
    if let Ok(value) = annotation.get(b"Q") { out.push(format!("/Q: {}", match value.as_i64() { Ok(0) => "0 left", Ok(1) => "1 centre", Ok(2) => "2 right", _ => "other" })); }
    if annotation.has(b"RD") { out.push("has /RD".into()); }
    let style = annotation.get(b"BS").ok().and_then(resolve).and_then(|style| style.as_dict().ok().cloned());
    out.push(format!("/BS /W: {}", match style.as_ref().map(|style| style.get(b"W").ok().and_then(resolve).and_then(|value| value.as_float().ok())) { None => "no /BS", Some(None) => "absent", Some(Some(0.0)) => "0", Some(Some(value)) if value <= 1.0 => "up to 1", Some(Some(value)) if value <= 3.0 => "1-3", Some(Some(_)) => "over 3" }));
    out.push(format!("/C: {}", match annotation.get(b"C").ok().and_then(numbers).map(|values| values.len()) { None => "absent or malformed", Some(0) => "empty (no fill)", Some(1) => "1 component", Some(3) => "3 components", Some(4) => "4 components", Some(_) => "other" }));
    let normal = annotation.get(b"AP").ok().and_then(resolve).and_then(|ap| ap.as_dict().ok().cloned()).and_then(|ap| ap.get(b"N").ok().and_then(resolve));
    match normal {
        None => out.push("/AP /N: absent".into()),
        Some(Object::Stream(stream)) => {
            let fonts = stream.dict.get(b"Resources").ok().and_then(resolve).and_then(|resources| resources.as_dict().ok().cloned()).and_then(|resources| resources.get(b"Font").ok().and_then(resolve)).and_then(|fonts| fonts.as_dict().ok().cloned());
            match fonts {
                None => out.push("/AP /N fonts: none".into()),
                Some(fonts) => for (_, font) in fonts.iter() {
                    let font = resolve(font).and_then(|font| font.as_dict().ok().cloned());
                    let subtype = font.as_ref().and_then(|font| font.get(b"Subtype").ok()).and_then(|value| value.as_name().ok()).map_or("other".to_owned(), |name| if [b"Type1".as_slice(), b"TrueType", b"Type0", b"Type3"].contains(&name) { String::from_utf8_lossy(name).into_owned() } else { "other".into() });
                    let base = font.as_ref().and_then(|font| font.get(b"BaseFont").ok()).and_then(|value| value.as_name().ok()).map_or("absent", |name| class_font(std::str::from_utf8(name).unwrap_or("")));
                    let embedded = font.as_ref().and_then(|font| font.get(b"FontDescriptor").ok()).and_then(resolve).and_then(|descriptor| descriptor.as_dict().ok().map(|descriptor| [b"FontFile".as_slice(), b"FontFile2", b"FontFile3"].iter().any(|key| descriptor.has(key))));
                    out.push(format!("/AP /N font: {subtype}, base {base}, {}", match embedded { Some(true) => "embedded", Some(false) => "not embedded", None => "no descriptor" }));
                },
            }
        }
        Some(_) => out.push("/AP /N: not a stream (state dictionary)".into()),
    }
    out.into_iter().map(|bucket| format!("freetext census: {bucket}")).collect()
}

/// A PDF text string for the census: UTF-16BE or UTF-8 with a byte order mark, else PDFDocEncoding.
fn census_text(bytes: &[u8]) -> Option<(&'static str, String)> {
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        if rest.len() % 2 != 0 { return None; }
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
        return String::from_utf16(&units).ok().map(|text| ("UTF-16BE", text));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) { return String::from_utf8(rest.to_vec()).ok().map(|text| ("UTF-8 with BOM", text)); }
    bytes.iter().map(|byte| crate::annotations::pdfdoc(*byte)).collect::<Option<String>>().map(|text| ("PDFDocEncoding", text))
}

/// One `&` reference in `/RC` text: its kind, the character it stands for, and how many characters it takes.
fn census_entity(text: &[char], at: usize) -> (&'static str, Option<char>, usize) {
    let Some(length) = text[at + 1..].iter().take(12).position(|character| *character == ';') else { return ("bare & (no ; within 12)", None, 1) };
    let body: String = text[at + 1..at + 1 + length].iter().collect();
    let used = length + 2;
    let numeric = |digits: &str, radix: u32, kind: &'static str| (kind, u32::from_str_radix(digits, radix).ok().and_then(char::from_u32), used);
    match body.as_str() {
        "amp" => ("predefined", Some('&'), used),
        "lt" => ("predefined", Some('<'), used),
        "gt" => ("predefined", Some('>'), used),
        "quot" => ("predefined", Some('"'), used),
        "apos" => ("predefined", Some('\''), used),
        _ => match body.strip_prefix('#') {
            Some(hex) if hex.starts_with('x') && hex.len() > 1 && hex[1..].chars().all(|c| c.is_ascii_hexdigit()) => numeric(&hex[1..], 16, "numeric hex, lowercase x"),
            Some(hex) if hex.starts_with('X') && hex.len() > 1 && hex[1..].chars().all(|c| c.is_ascii_hexdigit()) => numeric(&hex[1..], 16, "numeric hex, uppercase X"),
            Some(digits) if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) => numeric(digits, 10, "numeric decimal"),
            Some(_) => ("malformed numeric", None, used),
            None => ("other named", None, used),
        },
    }
}

/// The CSS in one `style` attribute, as fixed labels: the property names of the 3b vocabulary (others are "other
/// property"), the value forms each one uses, and the banned tokens. Never a value or a font name.
fn rc_style_census(value: &str, out: &mut Vec<String>) {
    let lower = value.to_ascii_lowercase();
    for needle in ["\\", "(", ")", "/*", "@", "!important", "url", "expression", "var", "&"] {
        if lower.contains(needle) { out.push(format!("style contains banned token: {needle}")); }
    }
    let declarations: Vec<&str> = value.split(';').map(str::trim).filter(|declaration| !declaration.is_empty()).collect();
    out.push(format!("style declarations per attribute: {}", if declarations.len() <= 16 { "up to 16" } else { "over 16" }));
    if value.len() > 1_024 { out.push("style attribute over 1 KiB".into()); }
    for declaration in declarations {
        let Some((name, value)) = declaration.split_once(':') else { out.push("style declaration without a colon".into()); continue };
        let (name, value) = (name.trim().to_ascii_lowercase(), value.trim());
        let lower = value.to_ascii_lowercase();
        if value.len() > 256 { out.push("style value over 256 bytes".into()); }
        let (property, form): (&str, &str) = match name.as_str() {
            "font-size" => ("font-size", match lower.strip_suffix("pt") {
                Some(number) if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit() || c == '.') && number.matches('.').count() <= 1 => {
                    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
                    if whole.len() <= 3 && fraction.len() <= 4 && !whole.is_empty() { "pt, within 3.4 digits" } else { "pt, other digit count" }
                }
                Some(_) => "pt, not a plain number",
                None if lower.ends_with("px") => "px",
                None if lower.ends_with("em") => "em",
                None if lower.ends_with('%') => "%",
                None => "other unit or form",
            }),
            "color" => ("color", match lower.strip_prefix('#') {
                Some(hex) if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) => "#rrggbb",
                Some(hex) if hex.len() == 3 && hex.chars().all(|c| c.is_ascii_hexdigit()) => "#rgb",
                Some(_) => "# other length",
                None if lower.starts_with("rgb(") => "rgb()",
                None => "other form",
            }),
            "font-weight" => ("font-weight", match lower.as_str() { "normal" => "normal", "bold" => "bold", "400" => "400", "700" => "700", _ => "other" }),
            "font-style" => ("font-style", match lower.as_str() { "normal" => "normal", "italic" => "italic", "oblique" => "oblique", _ => "other" }),
            "text-align" => ("text-align", match lower.as_str() { "left" => "left", "center" => "center", "right" => "right", "justify" => "justify", _ => "other" }),
            "text-decoration" => ("text-decoration", match lower.as_str() { "none" => "none", "underline" => "underline", "line-through" => "line-through", _ => "other" }),
            "font-stretch" => ("font-stretch", if lower == "normal" { "normal" } else { "other" }),
            "vertical-align" => ("vertical-align", if lower == "baseline" { "baseline" } else { "other" }),
            "xfa-spacerun" => ("xfa-spacerun", if lower == "yes" { "yes" } else { "other" }),
            "font-family" => {
                let names: Vec<&str> = value.split(',').map(str::trim).collect();
                let unquote = |name: &str| -> Option<String> {
                    let inner = match name.as_bytes() { [b'"', .., b'"'] | [b'\'', .., b'\''] if name.len() >= 2 => &name[1..name.len() - 1], _ => name };
                    (!inner.is_empty() && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-')).then(|| inner.to_ascii_lowercase())
                };
                out.push(format!("style value: font-family names: {}", match names.len() { 1 => "1", 2..=8 => "2-8", _ => "over 8" }));
                out.push(format!("style value: font-family characters: {}", if names.iter().all(|name| unquote(name).is_some()) { "all names within letters, digits, space and hyphen" } else { "a name outside that set" }));
                ("font-family", match unquote(names[0]).as_deref() { Some("helvetica") => "first name Helvetica", Some("times" | "times-roman") => "first name Times", Some("courier") => "first name Courier", _ => "first name other" })
            }
            "font" => ("font (shorthand)", ""),
            _ => ("other property", ""),
        };
        out.push(format!("style property: {property}"));
        if !form.is_empty() { out.push(format!("style value: {property}: {form}")); }
    }
}

/// P2-8 3b step 1 (SM7 3b ruling, question 7): the features of each FreeText `/RC`, counted against fixed needles,
/// so SM7 can see what the 3b subset will meet. Fixed labels only: never `/RC` text, a font name, a value or an
/// attribute's contents. This is a census scanner, deliberately simpler than the 3b tokenizer; its text extraction
/// is approximate and is labelled so.
fn rc_census(document: &Document, annotation: &Dictionary) -> Vec<String> {
    const ELEMENTS: &[&str] = &["body", "p", "span", "b", "i", "br"];
    const ATTRIBUTES: &[&str] = &["xmlns", "xmlns:xfa", "xfa:APIVersion", "xfa:spec", "xfa:contentType", "style", "dir", "xml:space", "xml:lang", "class", "id"];
    let resolve = |value: &Object| document.dereference(value).ok().map(|(_, value)| value.clone());
    let Ok(value) = annotation.get(b"RC") else { return Vec::new() };
    let mut out: Vec<String> = Vec::new();
    let bytes = match resolve(value) {
        Some(Object::String(bytes, _)) => bytes,
        Some(Object::Stream(_)) => return vec!["rc census: /RC is a stream".into()],
        _ => return vec!["rc census: /RC is neither a string nor a stream".into()],
    };
    out.push(format!("raw bytes: {}", if bytes.len() <= 8_192 { "up to 8 KiB" } else { "over 8 KiB" }));
    let Some((encoding, text)) = census_text(&bytes) else { out.push("not decodable as a PDF text string".into()); return out.into_iter().map(|bucket| format!("rc census: {bucket}")).collect() };
    out.push(format!("encoding: {encoding}"));
    out.push(format!("decoded UTF-8 bytes: {}", if text.len() <= 8_192 { "up to 8 KiB" } else { "over 8 KiB" }));
    let chars: Vec<char> = text.chars().take(65_536).collect();
    let starts = |at: usize, needle: &str| chars.len() >= at + needle.chars().count() && chars[at..].iter().copied().take(needle.chars().count()).eq(needle.chars());
    let find = |from: usize, needle: &str| (from..chars.len()).find(|at| starts(*at, needle)).map_or(chars.len(), |at| at + needle.chars().count());
    if starts(0, "<?xml") { out.push("XML declaration at offset 0".into()); } else { out.push("no XML declaration at offset 0".into()); }
    let (mut at, mut depth, mut max_depth, mut open_p, mut elements) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut paragraphs: Vec<String> = Vec::new();
    while at < chars.len() {
        if chars[at] != '<' {
            let end = (at..chars.len()).find(|index| chars[*index] == '<').unwrap_or(chars.len());
            let segment = &chars[at..end];
            let mut decoded = String::new();
            let mut index = 0;
            while index < segment.len() {
                if segment[index] == '&' {
                    let (kind, character, used) = census_entity(segment, index);
                    out.push(format!("entity: {kind}"));
                    if let Some(character) = character {
                        if crate::annotation_freetext::winansi(character).is_none() || character.is_control() { out.push("entity: refers to a control or a character without a WinAnsi code".into()); }
                        out.push(format!("entity target: {}", match character { '\r' => "CR", '\n' => "LF", '\t' => "TAB", _ if character.is_control() => "another control", _ if crate::annotation_freetext::winansi(character).is_none() => "no WinAnsi code", _ if character.is_ascii() => "ASCII", _ => "other WinAnsi" }));
                        decoded.push(character);
                    }
                    index += used;
                } else { decoded.push(segment[index]); index += 1; }
            }
            if open_p > 0 {
                if segment.iter().any(|c| matches!(c, '\t' | '\n' | '\r')) { out.push("raw TAB, LF or CR in paragraph text".into()); }
                if segment.windows(2).any(|pair| pair == [' ', ' ']) { out.push("two or more spaces in a row in paragraph text".into()); }
                if let Some(last) = paragraphs.last_mut() { last.push_str(&decoded); }
            } else if !segment.iter().all(char::is_ascii_whitespace) { out.push("non-whitespace text outside any p".into()); }
            if segment.iter().any(|c| !c.is_ascii()) { out.push("non-ASCII characters in text".into()); }
            if segment.iter().any(|c| *c != '&' && !matches!(c, '\t' | '\n' | '\r') && (c.is_control() || crate::annotation_freetext::winansi(*c).is_none())) { out.push("text characters without a WinAnsi code, or controls".into()); }
            at = end;
            continue;
        }
        if starts(at, "<!--") { out.push("comment".into()); at = find(at, "-->"); continue; }
        if starts(at, "<![CDATA[") { out.push("CDATA section".into()); at = find(at, "]]>"); continue; }
        if starts(at, "<!") { out.push(if starts(at, "<!DOCTYPE") { "DOCTYPE" } else { "other <! declaration" }.into()); at = find(at, ">"); continue; }
        if starts(at, "<?") { if at != 0 { out.push("processing instruction after offset 0".into()); } at = find(at, "?>"); continue; }
        if starts(at, "</") {
            let name: String = chars[at + 2..].iter().take_while(|c| !c.is_ascii_whitespace() && **c != '>').collect();
            if name == "p" { open_p = open_p.saturating_sub(1); }
            depth = depth.saturating_sub(1);
            at = find(at, ">");
            continue;
        }
        at += 1;
        let name: String = chars[at..].iter().take_while(|c| !c.is_ascii_whitespace() && !matches!(c, '/' | '>')).collect();
        at += name.chars().count();
        elements += 1;
        let element = ELEMENTS.iter().find(|known| **known == name).copied().unwrap_or(if name.contains(':') { "prefixed element" } else if name.chars().any(|c| c.is_ascii_uppercase()) && ELEMENTS.contains(&name.to_ascii_lowercase().as_str()) { "vocabulary element in another case" } else { "other element" });
        out.push(format!("element: {element}"));
        let mut self_closing = false;
        let mut names_seen: Vec<String> = Vec::new();
        let mut attributes = 0usize;
        while at < chars.len() {
            while at < chars.len() && chars[at].is_ascii_whitespace() { at += 1; }
            if at >= chars.len() { break; }
            if chars[at] == '>' { at += 1; break; }
            if starts(at, "/>") { at += 2; self_closing = true; break; }
            let attribute: String = chars[at..].iter().take_while(|c| !c.is_ascii_whitespace() && !matches!(c, '=' | '>' | '/')).collect();
            at += attribute.chars().count().max(1);
            attributes += 1;
            while at < chars.len() && chars[at].is_ascii_whitespace() { at += 1; }
            if at >= chars.len() || chars[at] != '=' { out.push("attribute without a value".into()); continue; }
            at += 1;
            while at < chars.len() && chars[at].is_ascii_whitespace() { at += 1; }
            let value: String = match chars.get(at) {
                Some(quote @ ('"' | '\'')) => {
                    let quote = *quote;
                    let value: String = chars[at + 1..].iter().take_while(|c| **c != quote).collect();
                    at += value.chars().count() + 2;
                    value
                }
                _ => {
                    out.push("unquoted attribute value".into());
                    let value: String = chars[at..].iter().take_while(|c| !c.is_ascii_whitespace() && **c != '>').collect();
                    at += value.chars().count();
                    value
                }
            };
            let label = ATTRIBUTES.iter().find(|known| **known == attribute).copied().unwrap_or(if attribute.contains(':') { "other prefixed attribute" } else { "other attribute" });
            out.push(format!("attribute: {element}: {label}"));
            if names_seen.contains(&attribute) { out.push("duplicate attribute".into()); }
            names_seen.push(attribute.clone());
            if value.contains('&') { out.push(format!("attribute value contains &: {label}")); }
            if value.contains('<') { out.push("attribute value contains <".into()); }
            match label {
                "xmlns" => out.push(format!("xmlns value: {}", if value == "http://www.w3.org/1999/xhtml" { "XHTML" } else { "other" })),
                "xmlns:xfa" => out.push(format!("xmlns:xfa value: {}", if value == "http://www.xfa.org/schema/xfa-data/1.0/" { "XFA data 1.0" } else { "other" })),
                "xfa:APIVersion" => out.push(format!("xfa:APIVersion length: {}", if value.len() <= 64 { "up to 64" } else { "over 64" })),
                "xfa:spec" => out.push(format!("xfa:spec length: {}", if value.len() <= 16 { "up to 16" } else { "over 16" })),
                "dir" => out.push(format!("dir value: {}", match value.as_str() { "ltr" => "ltr", "rtl" => "rtl", _ => "other" })),
                "style" => rc_style_census(&value, &mut out),
                _ => {}
            }
        }
        out.push(format!("attributes per element: {}", if attributes <= 8 { "up to 8" } else { "over 8" }));
        if self_closing {
            out.push(format!("self-closing element: {element}"));
            if name == "p" { paragraphs.push(String::new()); }
        } else {
            depth += 1;
            max_depth = max_depth.max(depth);
            if name == "p" {
                if open_p > 0 { out.push("p inside p".into()); }
                open_p += 1;
                paragraphs.push(String::new());
            }
        }
    }
    out.push(format!("nesting depth: {}", if max_depth <= 8 { "up to 8" } else { "over 8" }));
    out.push(format!("elements: {}", if elements <= 512 { "up to 512" } else { "over 512" }));
    out.push(format!("paragraphs: {}", match paragraphs.len() { 0 => "0", 1 => "1", 2..=256 => "2-256", _ => "over 256" }));
    let contents = annotation.get(b"Contents").ok().and_then(resolve).and_then(|value| value.as_str().ok().map(<[u8]>::to_vec)).and_then(|bytes| census_text(&bytes)).map(|(_, text)| text.replace("\r\n", "\n").replace('\r', "\n"));
    let joined = paragraphs.join("\n");
    let collapse = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    out.push(format!("approximate /RC text vs /Contents: {}", match contents {
        None => "no readable /Contents",
        Some(contents) if contents == joined => "equal",
        Some(contents) if contents.trim_end_matches('\n') == joined.trim_end_matches('\n') => "equal except trailing line breaks",
        Some(contents) if collapse(&contents) == collapse(&joined) => "equal after collapsing whitespace",
        Some(_) => "different",
    }));
    // P2-8 3b: the tokenizer's verdict (a fixed refusal name), the T6 gate on its own, and the strict read's
    // outcome. Fixed labels only.
    let parsed = crate::annotation_rich_text::rc_text_string(&bytes).and_then(|text| crate::annotation_rich_text::parse_rich_text(&text));
    out.push(format!("3b tokenizer: {}", match &parsed { Ok(_) => "accepted".to_owned(), Err(refusal) => format!("refused: {}", refusal.label()) }));
    if let Ok(rich) = &parsed {
        let da = annotation.get(b"DA").ok().and_then(resolve).and_then(|value| value.as_str().ok().map(<[u8]>::to_vec)).and_then(|da| crate::annotation_freetext::parse_default_appearance(&da).ok());
        let align = match annotation.get(b"Q").ok().and_then(|value| value.as_i64().ok()) { None => Some(crate::annotation_freetext::Align::Left), Some(q) => crate::annotation_freetext::Align::from_q(q) };
        let contents = annotation.get(b"Contents").ok().and_then(resolve).and_then(|value| value.as_str().ok().map(<[u8]>::to_vec)).and_then(|bytes| census_text(&bytes)).map(|(_, text)| text.replace("\r\n", "\n").replace('\r', "\n"));
        out.push(format!("T6 gate alone: {}", match (da, align, contents) {
            (Some(da), Some(align), Some(contents)) => if crate::annotation_rich_text::rc_uniform_matches(rich, &da, align, &contents) { "passes" } else { "fails" },
            _ => "no strict /DA, /Q or /Contents to compare",
        }));
    }
    out.push(format!("strict read: {}", match crate::annotation_freetext_patch::read_foreign_freetext(document, annotation) {
        Ok(read) if read.rich_text => "style and text edits allowed (gate passed)",
        Ok(read) => match read.edit { Ok(_) => "editable without the gate (unexpected)", Err(reason) if reason.contains("(/RC)") => "move-only by the T6 gate", Err(_) => "move-only for another reason" },
        Err(_) => "refused",
    }));
    out.into_iter().map(|bucket| format!("rc census: {bucket}")).collect()
}

/// The census scanner on synthetic `/RC` (never a real file's): fixed labels come out, and no text, font name or
/// value does.
#[test]
fn rc_census_reports_fixed_labels_only() {
    let rc = "<?xml version=\"1.0\"?><body xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:APIVersion=\"Secret:1\" xfa:spec=\"2.0.2\" style=\"font-size:12.0pt;text-align:left;color:#FF0000;font-weight:normal;font-style:normal;font-family:Helvetica,sans-serif;font-stretch:normal\"><p dir=\"ltr\"><span style=\"font-family:'Zeta Sans'\">Alpha &amp; Beta&#8364;</span></p><p dir=\"ltr\"/><br/><!-- c --></body>";
    let mut document = Document::with_version("1.7");
    let mut annotation = Dictionary::new();
    annotation.set("RC", Object::string_literal(rc));
    annotation.set("Contents", Object::String(b"Alpha & Beta\xa0\n".to_vec(), lopdf::StringFormat::Literal));
    document.add_object(annotation.clone());
    let buckets = rc_census(&document, &annotation);
    for expected in [
        "rc census: encoding: PDFDocEncoding", "rc census: XML declaration at offset 0", "rc census: element: body", "rc census: element: br",
        "rc census: self-closing element: p", "rc census: comment", "rc census: entity: predefined", "rc census: entity: numeric decimal",
        "rc census: xmlns value: XHTML", "rc census: xmlns:xfa value: XFA data 1.0", "rc census: style value: font-size: pt, within 3.4 digits",
        "rc census: style value: color: #rrggbb", "rc census: style value: font-family: first name Helvetica", "rc census: style value: font-family: first name other",
        "rc census: dir value: ltr", "rc census: paragraphs: 2-256", "rc census: approximate /RC text vs /Contents: equal",
        "rc census: entity target: other WinAnsi", "rc census: 3b tokenizer: refused: element", "rc census: strict read: refused",
    ] {
        assert!(buckets.iter().any(|bucket| bucket == expected), "{expected} missing from {buckets:#?}");
    }
    for leaked in ["Alpha", "Beta", "Zeta", "Secret", "12.0", "FF0000", "Helvetica,"] {
        assert!(buckets.iter().all(|bucket| !bucket.contains(leaked)), "{leaked} leaked into {buckets:#?}");
    }
}
