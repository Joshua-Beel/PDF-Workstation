//! Memory, time and depth limits for every lopdf load in the app.
//!
//! The vendored lopdf (`vendor/README.md`) takes a `LoadBudget` with each load. While it reads, it asks `Watch`
//! before it takes memory and after it reads input, and a refusal makes that load return `Error::LoadStopped`.
//! Each load has its own `Watch`, so loads can run side by side and one that is stopped never affects another.
//! `Watch` looks at the memory this process really holds, at the memory Windows can still give, and at the clock.
//! It also applies the object count, the per-stream and total decode limits, and the check for overlapping
//! object-stream entries, to encrypted files too.
//!
//! This module depends only on lopdf, rayon and Windows, so test crates that include single source files can use it.

use lopdf::{Document, FilterFunc, LoadBudget, LoadOptions, LoadWatch, Object, ObjectStream, Stream};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
    time::{Duration, Instant},
};

const MIB: usize = 1024 * 1024;
const GIB: usize = 1024 * MIB;

/// Most objects one load may parse: indirect-object headers in the raw bytes are counted before lopdf starts,
/// and object-stream entries while it runs. lopdf's own header-scanning repair stops at the same 1,000,000.
/// Large real documents stay far below it (a 10,000-page file is typically tens to hundreds of thousands).
pub const MAX_LOAD_OBJECTS: usize = 1_000_000;
/// Largest decoded size of any single stream lopdf decodes while loading (object and cross-reference streams;
/// page content and images are not decoded at load). A cross-reference stream for 1,000,000 objects is about
/// 8 MiB; producers write object streams of tens to hundreds of KiB.
pub const MAX_LOAD_STREAM_DECODE_BYTES: usize = 32 * MIB;
/// Total decoded size of all object streams in one load: 256 bytes for each of `MAX_LOAD_OBJECTS` objects.
/// Object streams hold only dictionaries, arrays and numbers, so real files use a small fraction of it.
pub const MAX_LOAD_DECODE_TOTAL: usize = 256 * MIB;
/// Memory one load may add to the process: half of the computer's memory, within these bounds. Windows counts memory
/// for the whole process, so what the rest of the app takes during a load counts too.
const MIN_LOAD_MEMORY: usize = GIB + GIB / 2;
const MAX_LOAD_MEMORY: usize = 4 * GIB;
/// A load also stops when Windows has less than this left to give, so that other programs keep working.
const COMMIT_RESERVE: usize = 512 * MIB;
const MAX_LOAD_TIME: Duration = Duration::from_secs(20);
/// Most lookups inside one another to read one object. Ordinary files need one or two.
const MAX_LOAD_DEPTH: usize = 32;
/// Bytes a load reads or uses between two looks at the memory and the clock.
const STEP: usize = 256 * 1024;
const TOKEN_OVERRUN: usize = 4096;
/// Threads of the pool that every load runs in, and the stack of each.
const LOAD_THREADS: usize = 8;
const LOAD_STACK: usize = 16 * MIB;

#[derive(Debug)]
pub enum LoadFailure {
    /// A limit refused the file; the message is complete.
    Limit(String),
    /// lopdf could not parse the file.
    Parse(String),
}

impl std::fmt::Display for LoadFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self { Self::Limit(message) | Self::Parse(message) => formatter.write_str(message) }
    }
}

/// How the refusals begin that come from how busy the computer is, not from the file.
pub(crate) const LOW_MEMORY: &str = "There is not enough memory right now";
const SLOW: &str = "This PDF takes more than";

impl LoadFailure {
    /// Whether the same file may well be read another time.
    pub(crate) fn may_pass_later(&self) -> bool { matches!(self, Self::Limit(message) if message.starts_with(LOW_MEMORY) || message.starts_with(SLOW)) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// A file that is not open yet.
    Open,
    /// The source of a document that is already open, a file this app just made from one, or a file whose
    /// recovery record is being restored. It loaded within the limits before, so only a real shortage of memory
    /// may stop it now: the memory and time limits do not apply, and all the others do.
    Admitted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Stop { Objects = 1, Stream, Total, Overlap, Memory, LowMemory, Time, Depth }

impl Stop {
    fn from_code(code: u8) -> Self {
        [Self::Objects, Self::Stream, Self::Total, Self::Overlap, Self::Memory, Self::LowMemory, Self::Time].into_iter().find(|stop| *stop as u8 == code).unwrap_or(Self::Depth)
    }

    pub(crate) fn message(self, purpose: Purpose) -> String {
        let (task, end) = match purpose { Purpose::Open => ("opening a file", "Nothing was opened."), Purpose::Admitted => ("reading a file", "Nothing was changed.") };
        match self {
            Self::Objects => format!("This PDF has more than {} objects, over the limit for {task}. {end}", grouped(MAX_LOAD_OBJECTS)),
            Self::Stream => format!("A compressed part of this PDF expands past {} MiB, over the limit for {task}. {end}", MAX_LOAD_STREAM_DECODE_BYTES / MIB),
            Self::Total => format!("The compressed parts of this PDF expand past {} MiB in total, over the limit for {task}. {end}", MAX_LOAD_DECODE_TOTAL / MIB),
            Self::Overlap => format!("This PDF has a damaged object stream whose entries overlap, which would take too much work to read. {end}"),
            Self::Memory => format!("This PDF needs too much memory, over the limit for {task} on this computer. {end}"),
            Self::LowMemory => format!("{LOW_MEMORY} to read this PDF. Close other files or programs, then try again. {end}"),
            Self::Time => format!("{SLOW} {} seconds to read, over the limit for {task}. {end}", MAX_LOAD_TIME.as_secs()),
            Self::Depth => format!("This PDF has objects that depend on more than {MAX_LOAD_DEPTH} others in a row, over the limit for {task}. {end}"),
        }
    }
}

fn grouped(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 { out.push(','); }
        out.push(digit);
    }
    out
}

/// What the watch reads from the system. `None` means Windows did not answer, and that check is skipped.
pub(crate) mod system {
    #[cfg(windows)]
    pub fn process_memory() -> Option<usize> {
        use windows::Win32::System::{ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX}, Threading::GetCurrentProcess};
        let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = std::mem::size_of_val(&counters) as u32;
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>(), size) }.ok()?;
        Some(counters.PrivateUsage)
    }

    #[cfg(windows)]
    fn status() -> Option<windows::Win32::System::SystemInformation::MEMORYSTATUSEX> {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
        Some(status)
    }

    #[cfg(windows)]
    pub fn physical_memory() -> Option<usize> { usize::try_from(status()?.ullTotalPhys).ok() }

    /// Memory this process can still commit.
    #[cfg(windows)]
    pub fn commit_left() -> Option<usize> { usize::try_from(status()?.ullAvailPageFile).ok() }

    #[cfg(not(windows))]
    pub fn process_memory() -> Option<usize> { None }
    #[cfg(not(windows))]
    pub fn physical_memory() -> Option<usize> { None }
    #[cfg(not(windows))]
    pub fn commit_left() -> Option<usize> { None }
}

/// The limits of one load.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits { pub(crate) memory: Option<usize>, pub(crate) time: Option<Duration>, pub(crate) reserve: usize, pub(crate) step: usize }

impl Limits {
    pub(crate) fn of(purpose: Purpose) -> Self {
        match purpose {
            Purpose::Open => {
                let memory = system::physical_memory().map_or(MIN_LOAD_MEMORY, |all| (all / 2).clamp(MIN_LOAD_MEMORY, MAX_LOAD_MEMORY));
                Self { memory: Some(memory), time: Some(MAX_LOAD_TIME), reserve: COMMIT_RESERVE, step: STEP }
            }
            Purpose::Admitted => Self { memory: None, time: None, reserve: COMMIT_RESERVE, step: STEP },
        }
    }
}

struct Watch { limits: Limits, leave_out_large: bool, started: Instant, before: usize, objects: AtomicUsize, decoded: AtomicUsize }

impl Watch {
    fn new(limits: Limits, leave_out_large: bool) -> Self {
        Self { limits, leave_out_large, started: Instant::now(), before: system::process_memory().unwrap_or(0), objects: AtomicUsize::new(0), decoded: AtomicUsize::new(0) }
    }
}

impl LoadWatch for Watch {
    fn spend(&self, bytes: usize) -> Result<(), u8> {
        if self.limits.time.is_some_and(|time| self.started.elapsed() > time) { return Err(Stop::Time as u8); }
        if let Some(limit) = self.limits.memory {
            if system::process_memory().is_some_and(|now| now.saturating_sub(self.before).saturating_add(bytes) > limit) { return Err(Stop::Memory as u8); }
        }
        if system::commit_left().is_some_and(|left| left < bytes.saturating_add(self.limits.reserve)) { return Err(Stop::LowMemory as u8); }
        Ok(())
    }

    fn object(&self) -> Result<(), u8> {
        if self.objects.fetch_add(1, Ordering::Relaxed) >= MAX_LOAD_OBJECTS { Err(Stop::Objects as u8) } else { Ok(()) }
    }

    /// Checks one decoded object stream before lopdf parses its entries. `Ok` covers streams lopdf will reject on
    /// its own (missing `/First`, non-text index), which it reports and skips as it always has.
    fn object_stream(&self, stream: &Stream, content: &[u8]) -> Result<(), u8> {
        if self.decoded.fetch_add(content.len(), Ordering::Relaxed).saturating_add(content.len()) > MAX_LOAD_DECODE_TOTAL { return Err(Stop::Total as u8); }
        let Some(first) = stream.dict.get(b"First").and_then(Object::as_i64).ok().and_then(|first| usize::try_from(first).ok()) else { return Ok(()) };
        let Some(index) = content.get(..first) else { return Ok(()) };
        let Ok(index) = std::str::from_utf8(index) else { return Ok(()) };
        self.spend(index.len().saturating_mul(4))?;
        let numbers: Vec<Option<u32>> = index.split_whitespace().map(|number| number.parse().ok()).collect();
        let pairs = numbers.len() / 2;
        if self.objects.load(Ordering::Relaxed).saturating_add(pairs) > MAX_LOAD_OBJECTS { return Err(Stop::Objects as u8); }
        let mut allowance = content.len().saturating_sub(first).saturating_add(pairs.saturating_mul(16));
        let mut scanned = 0;
        for pair in numbers[..pairs * 2].chunks(2) {
            let (Some(_), Some(offset)) = (pair[0], pair[1]) else { continue };
            let start = first.saturating_add(offset as usize);
            if start >= content.len() { continue; }
            match object_span(content, start, allowance) {
                Some(span) => {
                    allowance -= span.min(allowance);
                    scanned += span;
                    if scanned >= STEP { scanned = 0; self.spend(0)?; }
                }
                None => return Err(Stop::Overlap as u8),
            }
        }
        Ok(())
    }

    fn stream_too_large(&self) -> Result<(), u8> { if self.leave_out_large { Ok(()) } else { Err(Stop::Stream as u8) } }
    fn too_deep(&self) -> u8 { Stop::Depth as u8 }
}

fn is_whitespace(byte: u8) -> bool { matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ') }
fn is_delimiter(byte: u8) -> bool { matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%') }
fn is_regular(byte: u8) -> bool { !is_whitespace(byte) && !is_delimiter(byte) }

/// Counts `N G obj` headers in the raw bytes, stopping once `stop_after` is passed. Linear and allocation-free.
/// It is an upper bound on the objects lopdf parses directly (by cross-reference or by its header-scanning repair),
/// give or take headers that appear inside stream data.
pub(crate) fn count_object_headers(bytes: &[u8], stop_after: usize) -> usize {
    let mut count = 0;
    let mut position = 0;
    while let Some(found) = bytes[position..].iter().position(|&byte| byte == b'o') {
        let at = position + found;
        position = at + 1;
        if bytes.get(at + 1) != Some(&b'b') || bytes.get(at + 2) != Some(&b'j') { continue; }
        if bytes.get(at + 3).is_some_and(|&byte| is_regular(byte)) { continue; }
        let mut cursor = at;
        let mut ok = true;
        for _ in 0..2 {
            let spaces = cursor;
            while cursor > 0 && is_whitespace(bytes[cursor - 1]) { cursor -= 1; }
            let digits = cursor;
            while cursor > 0 && bytes[cursor - 1].is_ascii_digit() { cursor -= 1; }
            if spaces == digits || digits == cursor { ok = false; break; }
        }
        if !ok || (cursor > 0 && is_regular(bytes[cursor - 1])) { continue; }
        count += 1;
        if count > stop_after { break; }
    }
    count
}

/// Bytes the object starting at `start` spans, by a lexer that follows strings, names, arrays and dictionaries
/// the way lopdf's parser does. Returns `None` once the span passes `allowance` bytes; one number, name or string
/// at the end may pass it by up to `TOKEN_OVERRUN`.
fn object_span(data: &[u8], start: usize, allowance: usize) -> Option<usize> {
    let mut position = start;
    let mut depth = 0usize;
    loop {
        if position - start > allowance { return None; }
        while position < data.len() && is_whitespace(data[position]) { position += 1; }
        if position >= data.len() { return Some(position - start); }
        match data[position] {
            b'%' => { while position < data.len() && !matches!(data[position], b'\r' | b'\n') { position += 1; } continue; }
            b'(' => {
                let mut nesting = 0usize;
                while position < data.len() {
                    match data[position] { b'\\' => position += 1, b'(' => nesting += 1, b')' => { nesting -= 1; if nesting == 0 { break; } }, _ => {} }
                    position += 1;
                }
                position += 1;
            }
            b'<' if data.get(position + 1) == Some(&b'<') => { depth += 1; position += 2; continue; }
            b'<' => { while position < data.len() && data[position] != b'>' { position += 1; } position += 1; }
            b'>' if data.get(position + 1) == Some(&b'>') && depth > 0 => { depth -= 1; position += 2; }
            b'[' => { depth += 1; position += 1; continue; }
            b']' if depth > 0 => { depth -= 1; position += 1; }
            b'/' => { position += 1; while position < data.len() && is_regular(data[position]) { position += 1; } }
            byte if is_regular(byte) => { while position < data.len() && is_regular(data[position]) { position += 1; } }
            _ => return Some(position - start),
        }
        if depth == 0 { let span = position.min(data.len()) - start; return (span <= allowance.saturating_add(TOKEN_OVERRUN)).then_some(span); }
    }
}

/// The pool every load runs in. lopdf reads the objects of a file on several threads; here their number and stack
/// size are fixed, so how deep a file may nest does not depend on the thread that asked for the load.
fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    if POOL.get().is_none() {
        // A failure is not kept: the next load tries again.
        let _ = POOL.set(pool_of(std::thread::available_parallelism().map_or(1, usize::from).min(LOAD_THREADS))?);
    }
    POOL.get()
}

pub(crate) fn pool_of(threads: usize) -> Option<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(LOAD_STACK).thread_name(|index| format!("pdf-load-{index}")).build().ok()
}

/// How lopdf reads one file. By default it keeps every object, and a stream over the limit stops the load.
#[derive(Clone, Default)]
pub(crate) struct Parse<'a> { pub(crate) password: Option<&'a str>, pub(crate) filter: Option<FilterFunc>, pub(crate) max_stream: Option<usize>, pub(crate) leave_out_large: bool,
    /// What to say about a file lopdf cannot read, instead of lopdf's own words.
    pub(crate) reason: Option<fn(&lopdf::Error) -> &'static str> }

impl Parse<'_> {
    /// Leaves out object streams over `size`, for a caller that then checks that nothing it needs is missing.
    pub(crate) fn without_streams_over(size: usize) -> Self { Self { max_stream: Some(size), leave_out_large: true, ..Default::default() } }
}

/// Reads `bytes` with lopdf within the limits for `purpose`. `Ok` always holds the whole document.
pub(crate) fn load(bytes: &[u8], purpose: Purpose, password: Option<&str>) -> Result<Document, LoadFailure> {
    load_as(bytes, purpose, Parse { password, ..Default::default() })
}

/// The same with other choices than the defaults.
pub(crate) fn load_as(bytes: &[u8], purpose: Purpose, parse: Parse<'_>) -> Result<Document, LoadFailure> {
    in_pool(bytes, purpose, |limits, pool| load_checked_within(bytes, limits, pool, parse, |_| Ok(())))
}

/// `load`, and then `check` on the document within the same limits: one memory limit and one clock for both.
/// `Err` from `check` is reported as a parse failure.
pub(crate) fn load_checked(bytes: &[u8], purpose: Purpose, parse: Parse<'_>, check: impl FnOnce(&mut Document) -> Result<(), String> + Send) -> Result<Document, LoadFailure> {
    in_pool(bytes, purpose, |limits, pool| load_checked_within(bytes, limits, pool, parse, check))
}

/// Work on `bytes` that is not a load, such as reading a loaded file again, within limits of its own.
pub(crate) fn limited<T: Send>(bytes: &[u8], purpose: Purpose, work: impl FnOnce() -> Result<T, String> + Send) -> Result<T, LoadFailure> {
    in_pool(bytes, purpose, |limits, pool| {
        let budget = LoadBudget::new(Watch::new(limits, false), limits.step, MAX_LOAD_DEPTH);
        pool.install(|| finish(&budget, work))
    })
}

/// Debug builds only, like the setting it needs (`data_dirs.rs`): with `PDF_WORKSTATION_TEST_DATA_DIR` set, the file
/// `load-limits.txt` in that folder makes the limits stricter, never looser. It is read at each load, so a refusal can
/// be seen in the running app, and seen to end, without filling the computer's memory.
#[cfg(all(debug_assertions, not(test)))]
fn stricter(mut limits: Limits) -> Limits {
    let Some(folder) = std::env::var_os("PDF_WORKSTATION_TEST_DATA_DIR").map(std::path::PathBuf::from).filter(|folder| folder.is_absolute()) else { return limits };
    let Ok(text) = std::fs::read_to_string(folder.join("load-limits.txt")) else { return limits };
    for (name, value) in text.lines().filter_map(|line| line.split_once('=')) {
        let Ok(value) = value.trim().parse::<usize>() else { continue };
        limits.step = 1;
        match name.trim() {
            "memory-mib" => limits.memory = limits.memory.map(|memory| memory.min(value.saturating_mul(MIB))),
            "seconds" => limits.time = limits.time.map(|time| time.min(Duration::from_secs(value as u64))),
            "reserve-mib" => limits.reserve = limits.reserve.max(value.saturating_mul(MIB)),
            "reserve-mib-once-open" if limits.memory.is_none() => limits.reserve = limits.reserve.max(value.saturating_mul(MIB)),
            _ => {}
        }
    }
    limits
}

/// Whether there is memory to read a document this size right now, for a caller about to start long work that ends in a load.
pub(crate) fn memory_for(bytes: &[u8]) -> Result<(), LoadFailure> {
    in_pool(bytes, Purpose::Admitted, |limits, _| Watch::new(limits, false).spend(bytes.len()).map_err(|code| Refusal::Stopped(Stop::from_code(code))))
}

fn in_pool<T>(bytes: &[u8], purpose: Purpose, work: impl FnOnce(Limits, &rayon::ThreadPool) -> Result<T, Refusal>) -> Result<T, LoadFailure> {
    let pool = pool().ok_or_else(|| LoadFailure::Limit(Stop::LowMemory.message(purpose)))?;
    let limits = Limits::of(purpose);
    #[cfg(test)]
    let limits = lowered::apply(bytes, limits);
    #[cfg(not(test))]
    let _ = bytes;
    #[cfg(all(debug_assertions, not(test)))]
    let limits = stricter(limits);
    work(limits, pool).map_err(|failure| match failure {
        Refusal::Stopped(stop) => LoadFailure::Limit(stop.message(purpose)),
        Refusal::Parse(message) => LoadFailure::Parse(message),
    })
}

/// Runs `work` under `budget`. When a limit stopped it, that is the answer, whatever `work` returned.
fn finish<T>(budget: &LoadBudget, work: impl FnOnce() -> Result<T, String>) -> Result<T, Refusal> {
    let result = budget.run(work);
    match budget.stopped() {
        Some(code) => Err(Refusal::Stopped(Stop::from_code(code))),
        None => result.map_err(Refusal::Parse),
    }
}

/// lopdf's parser on objects the load has already counted, laid out as an object stream. Within `load_checked` the
/// memory and time of this second reading count towards the same limits.
pub(crate) fn parse_again(stream: &Stream) -> Option<std::collections::BTreeMap<lopdf::ObjectId, Object>> {
    ObjectStream::read_again(stream, None).ok().map(|stream| stream.objects)
}

#[derive(Debug)]
pub(crate) enum Refusal { Stopped(Stop), Parse(String) }

#[cfg(test)]
pub(crate) fn load_within(bytes: &[u8], limits: Limits, pool: &rayon::ThreadPool, parse: Parse<'_>) -> Result<Document, Refusal> {
    load_checked_within(bytes, limits, pool, parse, |_| Ok(()))
}

pub(crate) fn load_checked_within(bytes: &[u8], limits: Limits, pool: &rayon::ThreadPool, parse: Parse<'_>, check: impl FnOnce(&mut Document) -> Result<(), String> + Send) -> Result<Document, Refusal> {
    if count_object_headers(bytes, MAX_LOAD_OBJECTS) > MAX_LOAD_OBJECTS { return Err(Refusal::Stopped(Stop::Objects)); }
    let budget = LoadBudget::new(Watch::new(limits, parse.leave_out_large), limits.step, MAX_LOAD_DEPTH);
    let options = LoadOptions {
        max_decompressed_size: Some(parse.max_stream.unwrap_or(MAX_LOAD_STREAM_DECODE_BYTES)),
        password: parse.password.map(str::to_owned),
        filter: parse.filter,
        budget: Some(budget.clone()),
        ..Default::default()
    };
    pool.install(|| match Document::load_mem_with_options(bytes, options) {
        Ok(document) if document.objects.len() > MAX_LOAD_OBJECTS => Err(Refusal::Stopped(Stop::Objects)),
        Ok(mut document) => finish(&budget, || check(&mut document)).map(|()| document),
        Err(lopdf::Error::LoadStopped(code)) => Err(Refusal::Stopped(Stop::from_code(code))),
        Err(error) => Err(Refusal::Parse(parse.reason.map_or_else(|| error.to_string(), |reason| reason(&error).into()))),
    })
}

/// Lets a test make the limits refuse one file, for the tests that open files through the PDF worker.
#[cfg(test)]
pub(crate) mod lowered {
    use super::Limits;
    use std::sync::Mutex;
    #[derive(Clone, Copy, PartialEq)]
    enum Rule { TooLarge, NoMemoryLeft, NoMemoryLeftOnceOpen }
    static FILES: Mutex<Vec<(Vec<u8>, Rule)>> = Mutex::new(Vec::new());
    /// The rule holds until this is dropped.
    pub(crate) struct Held(Vec<u8>, Rule);
    fn hold(bytes: &[u8], rule: Rule) -> Held { FILES.lock().unwrap().push((bytes.to_vec(), rule)); Held(bytes.to_vec(), rule) }
    /// `bytes` needs more memory than a load may use.
    pub(crate) fn over_the_limit(bytes: &[u8]) -> Held { hold(bytes, Rule::TooLarge) }
    /// Windows has no memory left when `bytes` is read.
    pub(crate) fn no_memory_left(bytes: &[u8]) -> Held { hold(bytes, Rule::NoMemoryLeft) }
    /// The same, but only when `bytes` is read again after it was opened.
    pub(crate) fn no_memory_left_once_open(bytes: &[u8]) -> Held { hold(bytes, Rule::NoMemoryLeftOnceOpen) }
    impl Drop for Held { fn drop(&mut self) { FILES.lock().unwrap().retain(|(bytes, rule)| *rule != self.1 || *bytes != self.0); } }
    pub(super) fn apply(bytes: &[u8], mut limits: Limits) -> Limits {
        for (file, rule) in FILES.lock().unwrap().iter() {
            if file != bytes || (*rule == Rule::NoMemoryLeftOnceOpen && limits.memory.is_some()) { continue; }
            limits.step = 1;
            match rule { Rule::TooLarge => limits.memory = limits.memory.map(|_| 0), Rule::NoMemoryLeft | Rule::NoMemoryLeftOnceOpen => limits.reserve = usize::MAX }
        }
        limits
    }
}
