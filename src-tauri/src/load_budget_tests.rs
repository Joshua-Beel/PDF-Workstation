//! The load limits, checked against the unmodified lopdf from the registry (`lopdf_upstream`): a limited load either
//! says that it was stopped or gives the same document. Files are made at run time; none is stored.

use crate::child_job::{self, ChildCommand, ChildSystemError, JobLimits, OutputBounds, TerminalReason, PIPE_DRAIN_GRACE};
use crate::load_budget::{load, load_checked_within, load_within, lowered, pool_of, Limits, LoadFailure, Parse, Purpose, Refusal, Stop, MAX_LOAD_STREAM_DECODE_BYTES, LOW_MEMORY};
use lopdf::{LoadBudget, LoadOptions, LoadWatch, Stream};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    io::Read,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicUsize, Ordering}, Arc},
    time::{Duration, Instant},
};

const MIB: usize = 1024 * 1024;

/// A digest of everything a load returns, the same for both copies of lopdf.
macro_rules! digest_of {
    ($name:ident, $lopdf:ident) => {
        fn $name(document: &$lopdf::Document) -> String {
            fn bytes(out: &mut Sha256, tag: u8, value: &[u8]) { out.update([tag]); out.update((value.len() as u64).to_le_bytes()); out.update(value); }
            fn dictionary(out: &mut Sha256, dict: &$lopdf::Dictionary) {
                out.update((dict.len() as u64).to_le_bytes());
                for (key, value) in dict.iter() { bytes(out, b'k', key); object(out, value); }
            }
            fn object(out: &mut Sha256, value: &$lopdf::Object) {
                use $lopdf::Object::*;
                match value {
                    Null => out.update(b"n"),
                    Boolean(value) => out.update([b'b', u8::from(*value)]),
                    Integer(value) => { out.update(b"i"); out.update(value.to_le_bytes()); }
                    Real(value) => { out.update(b"r"); out.update(value.to_bits().to_le_bytes()); }
                    Name(value) => bytes(out, b'/', value),
                    String(value, format) => bytes(out, if matches!(format, $lopdf::StringFormat::Literal) { b'(' } else { b'<' }, value),
                    Array(values) => { out.update(b"["); out.update((values.len() as u64).to_le_bytes()); for value in values { object(out, value); } }
                    Dictionary(dict) => { out.update(b"d"); dictionary(out, dict); }
                    Stream(stream) => { out.update(b"s"); dictionary(out, &stream.dict); bytes(out, b'c', &stream.content); out.update(format!("{:?} {}", stream.start_position, stream.allows_compression)); }
                    Reference((number, generation)) => { out.update(b"R"); out.update(number.to_le_bytes()); out.update(generation.to_le_bytes()); }
                }
            }
            let mut out = Sha256::new();
            bytes(&mut out, b'v', document.version.as_bytes());
            bytes(&mut out, b'm', &document.binary_mark);
            out.update(format!("{} {} {}", document.max_id, document.xref_start, document.encryption_state.is_some()));
            dictionary(&mut out, &document.trailer);
            for (id, value) in &document.objects { out.update(format!("{id:?}")); object(&mut out, value); }
            for (number, entry) in &document.reference_table.entries { out.update(format!("{number} {entry:?}")); }
            out.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
        }
    };
}
digest_of!(ours, lopdf);
digest_of!(upstream, lopdf_upstream);

/// What the registry's lopdf makes of the file, with the same limit on each decoded stream.
fn reference(bytes: &[u8], password: Option<&str>) -> Result<String, String> {
    let options = lopdf_upstream::LoadOptions { password: password.map(str::to_owned), max_decompressed_size: Some(MAX_LOAD_STREAM_DECODE_BYTES), ..Default::default() };
    lopdf_upstream::Document::load_mem_with_options(bytes, options).map(|document| upstream(&document)).map_err(|error| error.to_string())
}

fn root() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")) }

#[derive(Clone, Copy, Debug)]
enum Method { Rc4, Aes128, Aes256 }

fn encrypted(bytes: &[u8], method: Method, user_password: &str, streams: bool) -> Vec<u8> {
    use lopdf::{encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter}, EncryptionState, EncryptionVersion, Object, Permissions, SaveOptions};
    let mut document = lopdf::Document::load_mem(bytes).unwrap();
    document.trailer.set("ID", vec![Object::string_literal("load-budget-test"), Object::string_literal("load-budget-test")]);
    let (owner_password, permissions, name) = ("owner", Permissions::all(), b"StdCF".to_vec());
    let filters = |filter: Arc<dyn CryptFilter>| std::collections::BTreeMap::from([(name.clone(), filter)]);
    let version = match method {
        Method::Rc4 => EncryptionVersion::V2 { document: &document, owner_password, user_password, key_length: 128, permissions },
        Method::Aes128 => EncryptionVersion::V4 { document: &document, encrypt_metadata: true, crypt_filters: filters(Arc::new(Aes128CryptFilter)), stream_filter: name.clone(), string_filter: name.clone(), owner_password, user_password, permissions },
        Method::Aes256 => EncryptionVersion::V5 { encrypt_metadata: true, crypt_filters: filters(Arc::new(Aes256CryptFilter)), file_encryption_key: &[0x42; 32], stream_filter: name.clone(), string_filter: name.clone(), owner_password, user_password, permissions },
    };
    let state = EncryptionState::try_from(version).unwrap();
    document.encrypt(&state).unwrap();
    let mut out = Vec::new();
    if streams { document.save_with_options(&mut out, SaveOptions::builder().use_object_streams(true).use_xref_streams(true).build()).unwrap(); } else { document.save_to(&mut out).unwrap(); }
    out
}

struct Sample { name: String, bytes: Vec<u8>, password: Option<&'static str> }

/// Every PDF kept with the source, then the welcome file and one form saved with object streams, and encrypted by each
/// method, with and without object streams and a password to open the file.
fn samples() -> Vec<Sample> {
    fn visit(folder: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { visit(&path, out); } else if path.extension().is_some_and(|extension| extension == "pdf") { out.push(path); }
        }
    }
    let mut paths = vec![root().join("resources/welcome.pdf")];
    for folder in ["tests/fixtures", "../test-corpus"] { visit(&root().join(folder), &mut paths); }
    let sample = |name: String, bytes: Vec<u8>| Sample { name, bytes, password: None };
    let mut files: Vec<Sample> = paths.into_iter().map(|path| sample(path.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&path).unwrap())).collect();
    for name in ["welcome.pdf", "reportlab-mixed-fields.pdf"] {
        let bytes = files.iter().find(|file| file.name == name).unwrap().bytes.clone();
        files.push(sample(format!("{name}, object streams"), crate::pdf_load::tests::with_object_streams(&bytes)));
        for method in [Method::Rc4, Method::Aes128, Method::Aes256] {
            for streams in [false, true] {
                files.push(sample(format!("{name}, {method:?}, object streams {streams}"), encrypted(&bytes, method, "", streams)));
                files.push(Sample { name: format!("{name}, {method:?}, object streams {streams}, password"), bytes: encrypted(&bytes, method, "user", streams), password: Some("user") });
            }
        }
    }
    files
}

/// Allows everything until the check numbered `refuse_at`.
struct Counter { seen: Arc<AtomicUsize>, refuse_at: usize }
const REFUSED: u8 = 77;
impl Counter { fn check(&self) -> Result<(), u8> { if self.seen.fetch_add(1, Ordering::Relaxed) >= self.refuse_at { Err(REFUSED) } else { Ok(()) } } }
impl LoadWatch for Counter {
    fn spend(&self, _: usize) -> Result<(), u8> { self.check() }
    fn object(&self) -> Result<(), u8> { self.check() }
    fn object_stream(&self, _: &Stream, _: &[u8]) -> Result<(), u8> { self.check() }
    fn stream_too_large(&self) -> Result<(), u8> { Err(REFUSED) }
    fn too_deep(&self) -> u8 { REFUSED }
}

/// One load that is refused at check `refuse_at`; also how many checks it asked for.
fn counted(bytes: &[u8], password: Option<&str>, refuse_at: usize) -> (Result<String, String>, bool, usize) {
    let seen = Arc::new(AtomicUsize::new(0));
    let budget = LoadBudget::new(Counter { seen: seen.clone(), refuse_at }, 1, 32);
    let options = LoadOptions { max_decompressed_size: Some(MAX_LOAD_STREAM_DECODE_BYTES), password: password.map(str::to_owned), budget: Some(budget.clone()), ..Default::default() };
    let result = lopdf::Document::load_mem_with_options(bytes, options);
    let stopped = matches!(result, Err(lopdf::Error::LoadStopped(REFUSED)));
    assert_eq!(budget.stopped().is_some(), stopped, "a load that was stopped returned something else than that error");
    (result.map(|document| ours(&document)).map_err(|error| error.to_string()), stopped, seen.load(Ordering::Relaxed))
}

/// Stops each sample at every check of its load, or at up to 400 of them spread evenly over a longer load (100 for the
/// generated encrypted files, whose passwords take long to check). The load gives
/// the error or the registry's document, and the next load of the file gives that document.
#[test]
fn a_load_is_stopped_or_complete() {
    for Sample { name, bytes, password } in samples() {
        let expected = reference(&bytes, password);
        let (whole, stopped, checks) = counted(&bytes, password, usize::MAX);
        assert!(!stopped && whole == expected, "{name}: differs from the registry's lopdf");
        if password.is_some() { assert!(expected.is_ok() && expected != reference(&bytes, None), "{name}: the password did not open it"); }
        let spread = if name.contains("object streams ") { 45 } else { 345 };
        let points: Vec<usize> = if checks <= spread + 55 { (0..checks).collect() } else { (0..50).chain((0..spread).map(|part| checks * part / spread)).chain(checks.saturating_sub(5)..checks).collect() };
        let mut refused = 0;
        for point in points {
            let (result, stopped, _) = counted(&bytes, password, point);
            refused += usize::from(stopped);
            assert!(stopped || result == expected, "{name}: check {point} of {checks} gave another document");
        }
        assert!(refused > 0 || checks == 0, "{name}: nothing was stopped");
        assert_eq!(counted(&bytes, password, usize::MAX).0, expected, "{name}: the load after a stopped one");
        assert_eq!(lopdf::Document::load_mem_with_options(&bytes, LoadOptions { max_decompressed_size: Some(MAX_LOAD_STREAM_DECODE_BYTES), password: password.map(str::to_owned), ..Default::default() }).map(|document| ours(&document)).map_err(|error| error.to_string()), expected, "{name}: without limits");
    }
}

#[test]
fn a_stopped_load_does_not_touch_the_one_beside_it() {
    for Sample { name, bytes, password } in samples() {
        let expected = reference(&bytes, password);
        let checks = counted(&bytes, password, usize::MAX).2;
        if checks == 0 { continue; }
        for part in 0..20 {
            let ((beside, stopped, _), (_, other, _)) = rayon::join(|| counted(&bytes, password, usize::MAX), || counted(&bytes, password, checks * part / 40));
            assert!(!stopped && beside == expected, "{name}: changed by the load beside it");
            assert!(other, "{name}: the other load was not stopped");
        }
    }
}

fn message(result: Result<lopdf::Document, LoadFailure>) -> String {
    match result { Err(LoadFailure::Limit(message)) => message, Err(LoadFailure::Parse(message)) => panic!("parse error: {message}"), Ok(_) => panic!("the file loaded") }
}

/// The limits really reach lopdf. The release gate runs this in a release build.
#[test]
fn a_small_limit_stops_an_ordinary_file() {
    let bytes = std::fs::read(root().join("resources/welcome.pdf")).unwrap();
    assert!(load(&bytes, Purpose::Open, None).is_ok());
    let normal = Limits { step: 1, ..Limits::of(Purpose::Open) };
    let pool = pool_of(2).unwrap();
    let stop = |limits| match load_within(&bytes, limits, &pool, Parse::default()) { Err(Refusal::Stopped(stop)) => stop, Err(Refusal::Parse(error)) => panic!("{error}"), Ok(_) => panic!("the file loaded") };
    assert_eq!(stop(Limits { memory: Some(0), ..normal }), Stop::Memory);
    assert_eq!(stop(Limits { time: Some(Duration::ZERO), ..normal }), Stop::Time);
    assert_eq!(stop(Limits { reserve: usize::MAX, ..normal }), Stop::LowMemory);
    assert!(load_within(&bytes, normal, &pool, Parse::default()).is_ok());
}

/// The checks after a load work within its limits, and a limit passed there is reported as that limit.
#[test]
fn a_limit_passed_in_the_checks_refuses_the_file() {
    let bytes = std::fs::read(root().join("resources/welcome.pdf")).unwrap();
    let limits = Limits { step: 1, ..Limits::of(Purpose::Open) };
    let pool = pool_of(2).unwrap();
    let run = |check: fn(&mut lopdf::Document) -> Result<(), String>| load_checked_within(&bytes, limits, &pool, Parse::default(), check);
    assert!(run(|_| Ok(())).is_ok());
    assert!(matches!(run(|_| Err("differs".into())), Err(Refusal::Parse(reason)) if reason == "differs"));
    for answer in [|_: &mut lopdf::Document| { LoadBudget::used(usize::MAX / 2); Ok(()) }, |_: &mut lopdf::Document| { LoadBudget::used(usize::MAX / 2); Err("differs".into()) }] {
        assert!(matches!(run(answer), Err(Refusal::Stopped(Stop::Memory))));
    }
}

/// Stops the checks of every sample at up to 50 points. They end without a panic, and the next check is unaffected.
#[test]
fn the_checks_can_be_stopped_anywhere() {
    for Sample { name, bytes, password } in samples() {
        let options = LoadOptions { max_decompressed_size: Some(MAX_LOAD_STREAM_DECODE_BYTES), password: password.map(str::to_owned), ..Default::default() };
        let Ok(document) = lopdf::Document::load_mem_with_options(&bytes, options) else { continue };
        let checked = |refuse_at| {
            let seen = Arc::new(AtomicUsize::new(0));
            let budget = LoadBudget::new(Counter { seen: seen.clone(), refuse_at }, 1, 32);
            let result = budget.run(|| crate::pdf_load::check_source(&mut document.clone(), &bytes));
            (result, budget.stopped().is_some(), seen.load(Ordering::Relaxed))
        };
        let expected = crate::pdf_load::check_source(&mut document.clone(), &bytes);
        let (whole, stopped, checks) = checked(usize::MAX);
        assert!(!stopped && whole == expected, "{name}: {whole:?}, without limits {expected:?}");
        assert!(checks > 0 || expected.is_err(), "{name}: the checks reported nothing");
        for part in 0..checks.min(50) {
            let point = checks * part / checks.min(50);
            assert!(checked(point).1, "{name}: check {point} of {checks} was not stopped");
        }
        assert_eq!(crate::pdf_load::check_source(&mut document.clone(), &bytes), expected, "{name}: the check after a stopped one");
    }
}

#[test]
fn messages_say_what_to_do() {
    let bytes = [std::fs::read(root().join("resources/welcome.pdf")).unwrap(), b"% messages\n".to_vec()].concat();
    let over = lowered::over_the_limit(&bytes);
    let refused = message(load(&bytes, Purpose::Open, None));
    assert!(refused.contains("too much memory") && refused.ends_with("Nothing was opened."), "{refused}");
    assert!(load(&bytes, Purpose::Admitted, None).is_ok(), "a file that is already open is not held to that limit");
    drop(over);
    let short = lowered::no_memory_left(&bytes);
    for (purpose, end) in [(Purpose::Open, "Nothing was opened."), (Purpose::Admitted, "Nothing was changed.")] {
        let refused = message(load(&bytes, purpose, None));
        assert!(refused.contains("Close other files or programs, then try again.") && refused.ends_with(end), "{refused}");
    }
    drop(short);
    assert!(load(&bytes, Purpose::Open, None).is_ok());
}

// Large ordinary files, each loaded in a child process whose memory Windows caps.

const ENTRY: &str = "load_budget_tests::load_child_entry";
const MODE: &str = "load-child=";
const LIMIT: usize = 1536 * MIB;

/// The child: loads the PDF on its input and prints one line. Returns at once in a normal test run.
#[test]
fn load_child_entry() {
    let Some(mode) = std::env::args().find_map(|argument| argument.strip_prefix(MODE).map(str::to_owned)) else { return };
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes).unwrap();
    child_job::harden_job_child_process();
    let (threads, memory) = match mode.split_once(',') { Some((threads, memory)) => (threads.parse().unwrap(), memory.parse().unwrap()), None => (0, 0) };
    let line = if threads == 0 { reference(&bytes, None).unwrap() } else {
        // An unoptimized build is several times slower, so only a release build is held to the real time limit.
        let time = if cfg!(debug_assertions) { Some(Duration::from_secs(200)) } else { Limits::of(Purpose::Open).time };
        let limits = Limits { memory: Some(memory), time, ..Limits::of(Purpose::Open) };
        let started = Instant::now();
        let mut digest = String::new();
        // As the app loads a file: the checks against the source run within the same limits.
        let checked = load_checked_within(&bytes, limits, &pool_of(threads).unwrap(), Parse::default(), |document| {
            println!("loaded after {:?}", started.elapsed());
            digest = ours(document);
            let started = Instant::now();
            let result = crate::pdf_load::check_source(document, &bytes);
            println!("checked in {:?}", started.elapsed());
            result
        });
        match checked {
            Ok(_) => digest,
            Err(Refusal::Stopped(stop)) => format!("{stop:?}"),
            Err(Refusal::Parse(error)) => error,
        }
    };
    println!("outcome={line}");
}

struct Outcome { line: String, peak: usize }

fn in_child(mode: &str, bytes: &[u8], cap: usize) -> Outcome {
    let executable = std::env::current_exe().unwrap();
    let mode = OsString::from(format!("{MODE}{mode}"));
    let arguments: [&OsStr; 7] = [executable.as_os_str(), OsStr::new("--exact"), OsStr::new(ENTRY), OsStr::new("--nocapture"), OsStr::new("--quiet"), OsStr::new("--test-threads=1"), &mode];
    let command = ChildCommand {
        application: child_job::wide_null(executable.as_os_str()).unwrap(),
        command_line: child_job::command_line(&arguments).unwrap(),
        current_directory: child_job::wide_null(executable.parent().unwrap().as_os_str()).unwrap(),
    };
    let running = child_job::spawn_suspended::<ChildSystemError>("load test", &JobLimits::hardened_single_process(cap), || Ok(command), || Ok(())).unwrap().resume().unwrap();
    let bounds = OutputBounds { stdout_limit: MIB, stderr_limit: MIB, timeout: Duration::from_secs(300), poll_interval: Duration::from_millis(10), drain_grace: PIPE_DRAIN_GRACE };
    let run = child_job::run_bounded(running, bytes, &bounds, &|| false).unwrap();
    let text = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(run.reason == TerminalReason::Exited && run.child.exit_code().unwrap() == 0, "the child ended with {:?}: {text}", run.reason);
    println!("{text}");
    Outcome { line: text.lines().find_map(|line| line.strip_prefix("outcome=")).unwrap_or("none").to_owned(), peak: run.child.peak_job_commit().unwrap() }
}

/// Writes objects and their cross-reference table.
struct Pdf { out: Vec<u8>, offsets: Vec<usize> }
impl Pdf {
    fn new() -> Self {
        let mut pdf = Self { out: b"%PDF-1.7\n".to_vec(), offsets: Vec::new() };
        for body in ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>", "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>"] { pdf.object(body.as_bytes()); }
        pdf
    }
    fn object(&mut self, body: &[u8]) -> usize {
        self.offsets.push(self.out.len());
        self.out.extend_from_slice(format!("{} 0 obj\n", self.offsets.len()).as_bytes());
        self.out.extend_from_slice(body);
        self.out.extend_from_slice(b"\nendobj\n");
        self.offsets.len()
    }
    fn stream(&mut self, dict: &str, data: &[u8]) -> usize {
        self.object(&[format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat())
    }
    fn table(&self) -> String { self.offsets.iter().map(|offset| format!("{offset:010} 00000 n \n")).collect() }
    fn finish(mut self) -> Vec<u8> {
        let start = self.out.len();
        let size = self.offsets.len() + 1;
        self.out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n{}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", self.table()).as_bytes());
        self.out
    }
}

/// Structure elements in object streams of 100, as a tagged document has them.
fn tagged(count: usize) -> Vec<u8> {
    const FIRST: usize = 10_000;
    let mut pdf = Pdf::new();
    let mut containers = Vec::new();
    for block in 0..count / 100 {
        let first = FIRST + block * 100;
        let (mut index, mut text) = (String::new(), String::new());
        for number in first..first + 100 {
            index += &format!("{number} {} ", text.len());
            text += &format!("<</Type/StructElem/S/P/P {first} 0 R/Pg 3 0 R/K {}>> ", number - first);
        }
        let mut data = Stream::new(lopdf::Dictionary::new(), format!("{index}{text}").into_bytes());
        data.compress().unwrap();
        containers.push(pdf.stream(&format!("/Type /ObjStm /N 100 /First {} /Filter /FlateDecode", index.len()), &data.content));
    }
    let (start, number) = (pdf.out.len(), pdf.offsets.len() + 1);
    let row = |kind: u8, value: usize, index: u16| { let mut row = vec![kind]; row.extend_from_slice(&(value as u32).to_be_bytes()); row.extend_from_slice(&index.to_be_bytes()); row };
    let mut rows = row(0, 0, 0);
    for offset in pdf.offsets.iter().copied().chain([start]) { rows.extend(row(1, offset, 0)); }
    for container in &containers { for index in 0..100 { rows.extend(row(2, *container, index)); } }
    pdf.stream(&format!("/Type /XRef /Size {} /W [1 4 2] /Index [0 {} {FIRST} {}] /Root 1 0 R", FIRST + count, number + 1, containers.len() * 100), &rows);
    pdf.out.extend_from_slice(format!("startxref\n{start}\n%%EOF\n").as_bytes());
    pdf.out
}

fn annotations(count: usize) -> Vec<u8> {
    let mut pdf = Pdf::new();
    for index in 0..count { pdf.object(format!("<</Type/Annot/Subtype/Link/Rect[72 {} 200 {}]/Border[0 0 0]/P 3 0 R/Dest[3 0 R/XYZ 0 792 0]>>", index % 700, index % 700 + 12).as_bytes()); }
    pdf.finish()
}

/// A file saved `count` times, each time with the whole table again.
fn revisions(count: usize, rows: usize) -> Vec<u8> {
    let mut pdf = Pdf::new();
    for _ in 0..rows { pdf.object(b"null"); }
    let (table, size, mut previous) = (pdf.table(), pdf.offsets.len(), pdf.out.len());
    let mut out = pdf.finish();
    for _ in 0..count {
        let start = out.len();
        out.extend_from_slice(format!("xref\n1 {size}\n{table}trailer\n<< /Size {} /Root 1 0 R /Prev {previous} >>\nstartxref\n{start}\n%%EOF\n", size + 1).as_bytes());
        previous = start;
    }
    out
}

/// Files with many objects open within the smallest limit any computer gets, and equal the registry's document.
#[test]
fn large_ordinary_files_open() {
    for (name, bytes) in [("200,000 tagged objects", tagged(200_000)), ("600,000 tagged objects", tagged(600_000)), ("300,000 annotations", annotations(300_000)), ("75 revisions", revisions(75, 50_000))] {
        println!("{name}: {} MiB", bytes.len() / MIB);
        let limited = in_child(&format!("8,{LIMIT}"), &bytes, 4096 * MIB);
        println!("peak {} MiB", limited.peak / MIB);
        assert_eq!(limited.line, in_child("reference", &bytes, 6144 * MIB).line, "{name}");
    }
}

/// `count` streams of `size` bytes among many small objects, as a file of large scans has them.
fn scans(count: usize, size: usize) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let data: Vec<u8> = (0..size).map(|index| (index * 31 % 251) as u8).collect();
    for _ in 0..count {
        pdf.stream("/Type /XObject /Subtype /Image /Width 1000 /Height 1000 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /DCTDecode", &data);
        for index in 0..2_000 { pdf.object(format!("<</Type/Annot/Subtype/Link/Rect[72 {index} 200 {index}]/P 3 0 R>>").as_bytes()); }
    }
    pdf.finish()
}

/// Memory that several threads take at once counts once, so a file that fits opens every time.
#[test]
fn large_streams_read_side_by_side_count_once() {
    let bytes = scans(8, 48 * MIB);
    let expected = in_child("reference", &bytes, 4096 * MIB).line;
    // The streams take 384 MiB. The limit leaves room for the small objects, and not for one more stream.
    for run in 0..12 { assert_eq!(in_child(&format!("8,{}", 424 * MIB), &bytes, 4096 * MIB).line, expected, "run {run}"); }
    assert_eq!(in_child(&format!("8,{}", 380 * MIB), &bytes, 4096 * MIB).line, "Memory");
}

/// How many threads read a file does not decide whether it opens.
#[test]
fn the_outcome_does_not_depend_on_the_threads() {
    let bytes = tagged(100_000);
    let expected = reference(&bytes, None).unwrap();
    for threads in [1, 4, 32] {
        assert_eq!(in_child(&format!("{threads},{LIMIT}"), &bytes, 2048 * MIB).line, expected, "{threads} threads");
        assert_eq!(in_child(&format!("{threads},{}", 32 * MIB), &bytes, 2048 * MIB).line, "Memory", "{threads} threads");
    }
}

#[test]
fn only_a_refusal_for_a_busy_computer_may_pass_later() {
    for (stop, expected) in [(Stop::LowMemory, true), (Stop::Time, true), (Stop::Memory, false), (Stop::Objects, false), (Stop::Total, false)] {
        for purpose in [Purpose::Open, Purpose::Admitted] { assert_eq!(LoadFailure::Limit(stop.message(purpose)).may_pass_later(), expected, "{stop:?}"); }
    }
    assert!(!LoadFailure::Parse(format!("{LOW_MEMORY}.")).may_pass_later());
}

/// The app's source, subfolders included, without test-only files and items.
fn app_source() -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut pending: Vec<_> = std::fs::read_dir(root().join("src")).unwrap().collect();
    while let Some(entry) = pending.pop() {
        let path = entry.unwrap().path();
        if path.is_dir() { pending.extend(std::fs::read_dir(&path).unwrap()); continue; }
        let name = path.strip_prefix(root().join("src")).unwrap().to_string_lossy().replace('\\', "/");
        if !name.ends_with(".rs") || name.ends_with("tests.rs") { continue; }
        let text = std::fs::read_to_string(&path).unwrap();
        let (mut kept, mut lines) = (String::new(), text.lines());
        while let Some(line) = lines.next() {
            let indent = &line[..line.len() - line.trim_start().len()];
            if line.trim() != "#[cfg(test)]" { kept.push_str(line); kept.push('\n'); continue; }
            let Some(item) = lines.by_ref().find(|line| !line.trim_start().starts_with("#[")) else { break };
            if item.trim_end().ends_with('{') { let end = format!("{indent}}}"); lines.by_ref().find(|line| line.starts_with(&end)); }
        }
        files.push((name, kept));
    }
    files
}

/// The only lines outside `load_budget.rs` that may name `IncrementalDocument`, in `searchable_append.rs`.
const INCREMENTAL_WRITE: [&str; 4] = [
    "use lopdf::{Document, IncrementalDocument, Object, ObjectId};",
    "struct Ready { update: IncrementalDocument, pages: Vec<usize>, left_out: Vec<(usize, LeftOut)> }",
    "fn assemble(base: Vec<u8>, document: Document, objects: BTreeMap<ObjectId, Object>, max_id: u32) -> Result<IncrementalDocument, String> {",
    "let mut update = IncrementalDocument::create_from(base, document);",
];

/// Every load goes through `load_budget::load`. A new call into lopdf's loader fails here.
#[test]
fn no_load_goes_around_the_limits() {
    let files = app_source();
    assert!(files.len() > 40 && ["service.rs", "pdf_helper/serve.rs"].iter().all(|wanted| files.iter().any(|(name, _)| name == wanted)));
    let mut found = Vec::new();
    for (name, text) in &files {
        for (number, line) in text.lines().enumerate() {
            // The searchable copy writes its update with `IncrementalDocument::create_from`, from a document it read
            // within the limits. These lines, exactly, are allowed; any other use of the type fails here.
            if name == "searchable_append.rs" && INCREMENTAL_WRITE.contains(&line.trim()) { continue; }
            if ["Document::load", "load_mem", "LoadOptions", "IncrementalDocument", "lopdf::Reader", "load_metadata", "ObjectStream::new"].iter().any(|call| line.contains(call))
                // A conversion reads bytes without limits and need not name a loader.
                || line.contains("Document::try_from") || (line.contains("try_into") && ["Document>", ": Document", "lopdf::Document"].iter().any(|kind| line.contains(kind))) { found.push(format!("{name}: {}: {}", number + 1, line.trim())); }
        }
    }
    let outside: Vec<_> = found.iter().filter(|line| !line.starts_with("load_budget.rs: ")).collect();
    assert!(outside.is_empty(), "{outside:#?}");
    assert_eq!(found.iter().filter(|line| line.contains("Document::load")).count(), 1, "{found:#?}");
}
