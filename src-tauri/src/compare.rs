//! Text comparison of two open PDFs. It only reads: nothing is written, stored or logged.
//!
//! The PDF worker is shared with the viewer, so pages are asked for one at a time, Old and New in turn. The words of
//! each file then form one stream, because one added paragraph moves everything after it to other pages. The
//! danger here is a false "nothing changed", so every doubt goes the other way: a page that was not compared is
//! named, a limit names what was left out, and a part that takes too long is shown as one large change.

use std::collections::HashMap;
use std::future::Future;
use std::ops::Range;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::compare_diff::{self, Edit};
use crate::pdf_engine::ComparableText;
use crate::service::{CombineSource, PdfService};

const CANCELLED: &str = "The comparison was cancelled.";
const STOPPED: &str = "The PDF engine stopped, so the result could not be checked. Restart the app and compare again.";
const MAX_CHANGES: usize = 1_000;
const MAX_PASSAGE_CHARS: usize = 600;
const CONTEXT_WORDS: usize = 5;
/// A change is uncertain when a character that could not be read is this many words away or nearer: as far as the
/// words that are shown around it.
const UNREAD_WORDS: usize = CONTEXT_WORDS;

/// Every bound on one comparison. The time for reading ends first, so that what was read can still be compared.
/// The last check of the documents is not bounded: see `unchanged`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits { pub(crate) pages: usize, pub(crate) words: usize, pub(crate) characters: usize, pub(crate) reading: Duration, pub(crate) total: Duration }
impl Default for Limits {
    fn default() -> Self { Self { pages: 2_000, words: 1_000_000, characters: 8_000_000, reading: Duration::from_secs(90), total: Duration::from_secs(120) } }
}

/// What the worker says about a document before any page is read.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Source { pub(crate) pages: usize, pub(crate) unsaved: bool }

/// One page as the worker read it. An error instead of this (closed, changed, no permission) ends the comparison.
#[derive(Debug)]
pub(crate) enum PageRead { Text(ComparableText), TooLong, Unreadable }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LimitReached { Pages, Text, Time }

/// Page numbers count from 0. Each page of the file is in exactly one of the lists.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Side {
    pub(crate) page_count: usize,
    pub(crate) unsaved: bool,
    pub(crate) compared: Vec<u32>,
    pub(crate) no_text: Vec<u32>,
    /// Compared as far as possible, but some characters have no known meaning.
    pub(crate) unreliable: Vec<u32>,
    pub(crate) unreadable: Vec<u32>,
    pub(crate) over_limit: Vec<u32>,
}

/// A passage that differs. `old_text` is empty for added text and `new_text` for removed text; the page is then
/// where the passage would be.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    pub(crate) old_pages: [u32; 2],
    pub(crate) new_pages: [u32; 2],
    pub(crate) before: String,
    pub(crate) old_text: String,
    pub(crate) new_text: String,
    pub(crate) after: String,
    /// Pages that were not compared, or characters near it that could not be read, may be the reason for this change.
    pub(crate) uncertain: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comparison {
    pub(crate) old: Side,
    pub(crate) new: Side,
    /// False when one of the files has no text at all; `changes` then says nothing.
    pub(crate) has_text: bool,
    pub(crate) changes: Vec<Change>,
    /// All changes, also those over the number that `changes` can hold.
    pub(crate) change_count: usize,
    /// Some changes are shown larger than they are, because finding the exact words took too long.
    pub(crate) coarse: bool,
    pub(crate) limit: Option<LimitReached>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Progress { pub(crate) comparing: bool, pub(crate) pages_done: usize, pub(crate) page_count: usize }

struct State { cancelled: bool, progress: Progress }
pub(crate) struct Control { state: Mutex<State> }
impl Control {
    pub(crate) fn new() -> Self { Self { state: Mutex::new(State { cancelled: false, progress: Progress { comparing: false, pages_done: 0, page_count: 0 } }) } }
    fn lock(&self) -> MutexGuard<'_, State> { self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) }
    pub(crate) fn progress(&self) -> Progress { self.lock().progress }
    pub(crate) fn cancel(&self) { self.lock().cancelled = true; }
    pub(crate) fn cancelled(&self) -> bool { self.lock().cancelled }
    fn check(&self) -> Result<(), String> { if self.cancelled() { Err(CANCELLED.into()) } else { Ok(()) } }
}

struct Unpark(std::thread::Thread);
impl Wake for Unpark { fn wake(self: Arc<Self>) { self.0.unpark(); } }

/// Waits for an answer from the worker, which may be busy with something long. `None` when `until` passes first; without it, there is no
/// limit.
fn wait<T>(answer: impl Future<Output = Result<T, String>>, control: &Control, until: Option<Instant>) -> Result<Option<T>, String> {
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut answer: Pin<Box<dyn Future<Output = Result<T, String>> + '_>> = Box::pin(answer);
    loop {
        control.check()?;
        if let Poll::Ready(result) = answer.as_mut().poll(&mut context) { return result.map(Some); }
        let left = until.map_or(Duration::MAX, |until| until.saturating_duration_since(Instant::now()));
        if left.is_zero() { return Ok(None); }
        std::thread::park_timeout(left.min(Duration::from_millis(100)));
    }
}

fn is_line_end_hyphen(character: char) -> bool { matches!(character, '-' | '\u{2010}' | '\u{ad}') }

/// U+FFFD, private-use and control characters and noncharacters: what a file gives when it does not say what a glyph means.
fn is_undecodable(character: char) -> bool {
    let code = character as u32;
    character.is_control() || matches!(code, 0xfffd | 0xe000..=0xf8ff | 0xf_0000.. | 0xfdd0..=0xfdef) || code & 0xfffe == 0xfffe
}

/// Characters that show nothing or change the direction of the text around them.
fn is_invisible(character: char) -> bool {
    character.is_control() || matches!(character as u32,
        0xad | 0x34f | 0x61c | 0x115f..=0x1160 | 0x17b4..=0x17b5 | 0x180b..=0x180f | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x206f
        | 0x3164 | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff0..=0xfffb | 0x1d173..=0x1d17a | 0xe_0000..=0xe_0fff)
}

/// Appends `text` as plain visible text: an invisible, direction or undecodable character becomes its code point.
fn push_visible(out: &mut String, text: &str) {
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\r' && characters.next_if_eq(&'\n').is_some() { continue; }
        if is_invisible(character) || is_undecodable(character) { out.push_str(&format!("[U+{:04X}]", character as u32)); } else { out.push(character); }
    }
}

/// Appends what is compared.
fn push_plain(key: &mut String, text: &str) {
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\u{fb00}' => key.push_str("ff"), '\u{fb01}' => key.push_str("fi"), '\u{fb02}' => key.push_str("fl"),
            '\u{fb03}' => key.push_str("ffi"), '\u{fb04}' => key.push_str("ffl"), '\u{fb05}' | '\u{fb06}' => key.push_str("st"),
            // Between letters it only allows a line break. Elsewhere some programs use it as a hyphen or a minus sign.
            '\u{ad}' if key.chars().next_back().is_some_and(char::is_alphabetic) && characters.peek().is_some_and(|next| next.is_alphabetic()) => {}
            '\u{ad}' => key.push('-'),
            other => key.push(other),
        }
    }
}

/// A word in a page's text: where it is, what is compared, and the places in `key` where a hyphen at a line end was
/// taken out.
#[derive(Debug)]
struct PageWord { range: Range<usize>, key: String, joins: Vec<u32> }

/// Splits at spaces, so more or fewer spaces between words do not count but "1 000" and "1000" stay different.
/// Digits, signs, punctuation and case are compared as they are. Other control characters are not spaces: they stay
/// in the word and make the page unreliable.
fn page_words(text: &str) -> Vec<PageWord> {
    let mut raw = Vec::<(Range<usize>, bool)>::new();
    let mut start = None;
    let mut characters = text.char_indices().peekable();
    while let Some((at, character)) = characters.next() {
        let line_end = character == '\r' && characters.next_if(|(_, next)| *next == '\n').is_some();
        if !line_end && character != '\t' && (character.is_control() || !character.is_whitespace()) { start.get_or_insert(at); continue; }
        if let Some(start) = start.take() { raw.push((start..at, false)); }
        if line_end { if let Some(last) = raw.last_mut() { last.1 = true; } }
    }
    if let Some(start) = start { raw.push((start..text.len(), false)); }
    let mut words = Vec::with_capacity(raw.len());
    let mut raw = raw.into_iter().peekable();
    while let Some((mut range, mut line_end)) = raw.next() {
        let mut key = String::new();
        let mut joins = Vec::new();
        let mut part = range.clone();
        loop {
            let piece = &text[part.clone()];
            let hyphen = piece.chars().next_back().filter(|last| line_end && is_line_end_hyphen(*last));
            let stem = hyphen.map(|hyphen| &piece[..piece.len() - hyphen.len_utf8()]).filter(|stem| stem.chars().next_back().is_some_and(char::is_alphabetic));
            let next = raw.peek().and_then(|(next, _)| text[next.clone()].chars().next()).filter(|next| next.is_alphabetic());
            let (Some(hyphen), Some(stem), Some(next)) = (hyphen, stem, next) else { push_plain(&mut key, piece); break };
            push_plain(&mut key, stem);
            // "Smith-" and "Jones" keep the hyphen; "exam-" and "ple" lose it.
            if hyphen != '\u{ad}' && !next.is_lowercase() { key.push(hyphen); } else { joins.push(key.len() as u32); }
            (part, line_end) = raw.next().expect("the next word was seen");
            range.end = part.end;
        }
        words.push(PageWord { range, key, joins });
    }
    words
}

#[derive(Clone, Copy)]
struct Word { start: u32, end: u32, page: u32 }

/// One file's words. `text` holds the pages that were read, within the character limit, and `joins` the word and the
/// place in its key for each hyphen that was taken out at a line end, in order.
struct Stream { side: Side, text: String, words: Vec<Word>, keys: Vec<u32>, joins: Vec<(u32, u32)>, characters: usize, next: usize, stopped: bool,
    /// Words with a character that could not be read, and pages where PDFium does not say which characters those are.
    unread: Vec<u32>, doubtful: Vec<u32> }

#[derive(Default)]
struct Keys { numbers: HashMap<Rc<str>, u32>, names: Vec<Rc<str>> }
impl Keys {
    fn number(&mut self, key: &str) -> u32 {
        if let Some(number) = self.numbers.get(key) { return *number; }
        let (name, number) = (Rc::<str>::from(key), self.names.len() as u32);
        self.numbers.insert(name.clone(), number); self.names.push(name); number
    }
}

impl Stream {
    fn new(source: Source) -> Self { Self { side: Side { page_count: source.pages, unsaved: source.unsaved, ..Side::default() }, text: String::new(), words: Vec::new(), keys: Vec::new(), joins: Vec::new(), characters: 0, next: 0, stopped: false, unread: Vec::new(), doubtful: Vec::new() } }
    fn stop(&mut self) { self.stopped = true; self.side.over_limit.extend(self.next as u32..self.side.page_count as u32); self.next = self.side.page_count; }
    /// False when the page does not fit in the limits. A page is taken whole or not at all.
    fn add(&mut self, read: PageRead, keys: &mut Keys, limits: &Limits) -> bool {
        let page = self.next as u32;
        let ComparableText { text, reliable } = match read { PageRead::Text(page) => page, PageRead::TooLong => { self.side.over_limit.push(page); self.next += 1; return false; } PageRead::Unreadable => { self.side.unreadable.push(page); self.next += 1; return true; } };
        let characters = self.characters + text.chars().count();
        if characters > limits.characters { self.stop(); return false; }
        let words = page_words(&text);
        if self.words.len() + words.len() > limits.words { self.stop(); return false; }
        self.next += 1;
        // A page with only characters that have no meaning is not a page without text.
        if words.is_empty() { if reliable { self.side.no_text.push(page); } else { self.side.unreliable.push(page); } return true; }
        if !reliable { self.doubtful.push(page); }
        let known = self.unread.len();
        self.unread.extend(words.iter().enumerate().filter(|(_, word)| word.key.chars().any(is_undecodable)).map(|(at, _)| (self.words.len() + at) as u32));
        if reliable && self.unread.len() == known { self.side.compared.push(page); } else { self.side.unreliable.push(page); }
        let base = self.text.len();
        for PageWord { range, key, joins } in words {
            self.joins.extend(joins.into_iter().map(|at| (self.words.len() as u32, at)));
            self.words.push(Word { start: (base + range.start) as u32, end: (base + range.end) as u32, page });
            self.keys.push(keys.number(&key));
        }
        self.text.push_str(&text);
        self.characters = characters;
        true
    }
    fn joins(&self, word: usize) -> impl Iterator<Item = usize> + '_ {
        let from = self.joins.partition_point(|(at, _)| (*at as usize) < word);
        self.joins[from..].iter().take_while(move |(at, _)| *at as usize == word).map(|(_, place)| *place as usize)
    }
    fn passage(&self, range: Range<usize>) -> String {
        let mut out = String::new();
        for (at, word) in self.words[range].iter().enumerate() {
            if at > 0 { out.push(' '); }
            let raw = &self.text[word.start as usize..word.end as usize];
            push_visible(&mut out, raw.char_indices().nth(MAX_PASSAGE_CHARS).map_or(raw, |(end, _)| &raw[..end]));
            if let Some((end, _)) = out.char_indices().nth(MAX_PASSAGE_CHARS) { out.truncate(end); out.push('…'); break; }
        }
        out
    }
    /// The first and last page of a passage, or the page where an empty one would be.
    fn pages(&self, range: &Range<usize>) -> [u32; 2] {
        let page = |at: usize| self.words[at.min(self.words.len() - 1)].page;
        if range.is_empty() { [page(range.start.saturating_sub(1)); 2] } else { [page(range.start), page(range.end - 1)] }
    }
    /// Whether text missing from this file at `range` could be on a page here that was not compared.
    fn has_gap(&self, range: &Range<usize>) -> bool {
        let from = range.start.checked_sub(1).map_or(0, |last| self.words[last].page + 1);
        let to = self.words.get(range.end).map_or(self.side.page_count as u32, |word| word.page);
        [&self.side.no_text, &self.side.unreadable, &self.side.over_limit, &self.side.unreliable].iter().any(|pages| pages[pages.partition_point(|page| *page < from)..].first().is_some_and(|page| *page < to))
    }
    /// Whether something that could not be read may be the reason for a change at `range`.
    fn unreliable(&self, range: &Range<usize>) -> bool {
        let within = |sorted: &[u32], first: u32, last: u32| sorted[sorted.partition_point(|at| *at < first)..].first().is_some_and(|at| *at <= last);
        let (first, last) = (range.start.saturating_sub(UNREAD_WORDS), (range.end + UNREAD_WORDS - 1).min(self.words.len() - 1));
        within(&self.doubtful, self.words[first].page, self.words[last].page) || within(&self.unread, first as u32, last as u32)
    }
}

/// Whether two words are equal when a hyphen may stand at the places where one was taken out at a line end. Every
/// other hyphen counts: it can be a minus sign or a range.
fn same_word(a: &str, b: &str, a_joins: impl Iterator<Item = usize>, b_joins: impl Iterator<Item = usize>) -> bool {
    let (mut a_joins, mut b_joins) = (a_joins.peekable(), b_joins.peekable());
    let (mut i, mut j) = (0, 0);
    loop {
        let (a_join, b_join) = (a_joins.next_if_eq(&i).is_some(), b_joins.next_if_eq(&j).is_some());
        let (mut x, mut y) = (a[i..].chars().next(), b[j..].chars().next());
        if a_join && !b_join { if let Some(hyphen) = y.filter(|y| is_line_end_hyphen(*y)) { j += hyphen.len_utf8(); y = b[j..].chars().next(); } }
        if b_join && !a_join { if let Some(hyphen) = x.filter(|x| is_line_end_hyphen(*x)) { i += hyphen.len_utf8(); x = a[i..].chars().next(); } }
        match (x, y) { (None, None) => return true, (Some(x), Some(y)) if x == y => { i += x.len_utf8(); j += y.len_utf8(); } _ => return false }
    }
}

/// Whether two passages differ only by a hyphen that one of them has at a line end ("well-known").
fn same_but_for_line_ends(old: &Stream, new: &Stream, edit: &Edit, keys: &Keys) -> bool {
    edit.old.len() == edit.new.len() && edit.old.clone().zip(edit.new.clone()).all(|(o, n)| {
        let (a, b) = (&keys.names[old.keys[o] as usize], &keys.names[new.keys[n] as usize]);
        a == b || same_word(a, b, old.joins(o), new.joins(n))
    })
}

/// Reads both files and compares them. The documents' revisions are checked with every page and again at the end.
pub(crate) fn run(service: &PdfService, old: CombineSource, new: CombineSource, limits: Limits, control: &Control) -> Result<Comparison, String> {
    run_steps(service, old, new, limits, control, &|_| ())
}

fn name_file(name: &str, error: String) -> String { if error == CANCELLED { error } else { format!("{name} file: {error}") } }

/// The last check: neither document changed or closed. The worker can be busy for long with opening or saving another
/// file. The result is ready by then, so this waits for its turn, and ends early only when it is cancelled or the
/// worker has stopped. Both questions are queued together, so a long wait does not come between them.
fn unchanged(service: &PdfService, documents: [CombineSource; 2], control: &Control) -> Result<(), String> {
    let answers = loop {
        control.check()?;
        match service.queue_compare_sources(documents) { Ok(Some(answers)) => break answers, Ok(None) => std::thread::sleep(Duration::from_millis(50)), Err(_) => return Err(STOPPED.into()) }
    };
    for (answer, name) in answers.into_iter().zip(["Old", "New"]) {
        wait(async { answer.await.map_err(|_| STOPPED.to_owned()) }, control, None)?.ok_or(STOPPED)?.map_err(|error| name_file(name, error))?;
    }
    Ok(())
}

/// Ends the reading of both files however the comparison ends.
struct Reading<'a>(&'a PdfService, [u64; 2]);
impl Drop for Reading<'_> { fn drop(&mut self) { for id in self.1 { self.0.end_comparison(id); } } }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step { Read, Compared }

/// `done` is called after each step. Only tests use it.
fn run_steps(service: &PdfService, old: CombineSource, new: CombineSource, limits: Limits, control: &Control, done: &dyn Fn(Step)) -> Result<Comparison, String> {
    if old.id == new.id { return Err("Choose two different open PDFs to compare.".into()); }
    let _reading = Reading(service, [old.id, new.id]);
    let started = Instant::now();
    let (read_until, until) = (started + limits.reading, started + limits.total);
    let source = |document: CombineSource, name: &str| wait(service.compare_source(document), control, Some(until))
        .and_then(|source| source.ok_or_else(|| "The PDF engine is busy. Try the comparison again.".to_owned()))
        .map_err(|error| name_file(name, error));
    // Both permissions are known before the first page of either file is read.
    let mut streams = [Stream::new(source(old, "Old")?), Stream::new(source(new, "New")?)];
    let mut keys = Keys::default();
    let mut limit = None;
    let page_count = streams.iter().map(|stream| stream.side.page_count.min(limits.pages)).sum();
    'reading: while streams.iter().any(|stream| stream.next < stream.side.page_count) {
        for (stream, document) in streams.iter_mut().zip([old, new]) {
            if stream.next >= stream.side.page_count { continue; }
            if stream.next >= limits.pages { stream.stop(); limit.get_or_insert(LimitReached::Pages); continue; }
            let read = if Instant::now() < read_until { wait(service.compare_page(document, stream.next as u16), control, Some(read_until))? } else { None };
            let Some(read) = read else { limit = Some(LimitReached::Time); break 'reading };
            if !stream.add(read, &mut keys, &limits) { limit.get_or_insert(LimitReached::Text); }
        }
        control.lock().progress = Progress { comparing: false, pages_done: streams.iter().map(|stream| stream.next.min(limits.pages)).sum(), page_count };
    }
    for stream in &mut streams { if !stream.stopped { stream.stop(); } }
    let [old_stream, new_stream] = streams;
    control.lock().progress = Progress { comparing: true, pages_done: page_count, page_count };
    done(Step::Read);
    let mut result = compare(old_stream, new_stream, &keys, control, until)?;
    result.limit = limit;
    done(Step::Compared);
    unchanged(service, [old, new], control)?;
    Ok(result)
}

fn compare(old: Stream, new: Stream, keys: &Keys, control: &Control, until: Instant) -> Result<Comparison, String> {
    let has_text = !old.words.is_empty() && !new.words.is_empty();
    let (mut changes, mut change_count, mut coarse) = (Vec::new(), 0, false);
    if has_text {
        let diff = compare_diff::diff(&old.keys, &new.keys, keys.names.len(), &mut || if control.cancelled() { compare_diff::Go::Stop } else if Instant::now() >= until { compare_diff::Go::Hurry } else { compare_diff::Go::On }).ok_or(CANCELLED)?;
        coarse = diff.coarse;
        for (at, edit) in diff.edits.iter().enumerate() {
            if at % 1_024 == 0 { control.check()?; }
            if same_but_for_line_ends(&old, &new, edit, keys) { continue; }
            change_count += 1;
            if changes.len() == MAX_CHANGES { continue; }
            changes.push(Change {
                old_pages: old.pages(&edit.old), new_pages: new.pages(&edit.new),
                before: old.passage(edit.old.start.saturating_sub(CONTEXT_WORDS)..edit.old.start),
                old_text: old.passage(edit.old.clone()), new_text: new.passage(edit.new.clone()),
                after: old.passage(edit.old.end..(edit.old.end + CONTEXT_WORDS).min(old.words.len())),
                uncertain: !edit.old.is_empty() && new.has_gap(&edit.new) || !edit.new.is_empty() && old.has_gap(&edit.old) || old.unreliable(&edit.old) || new.unreliable(&edit.new),
            });
        }
    }
    control.check()?;
    Ok(Comparison { old: old.side, new: new.side, has_text, changes, change_count, coarse, limit: None })
}

/// The app's one comparison at a time.
#[derive(Clone, Default)]
pub(crate) struct Comparisons { active: Arc<Mutex<Option<Arc<Control>>>> }
struct Active { jobs: Comparisons, control: Arc<Control> }
impl Drop for Active { fn drop(&mut self) { *self.jobs.lock() = None; } }
impl Comparisons {
    fn lock(&self) -> MutexGuard<'_, Option<Arc<Control>>> { self.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) }
    fn begin(&self) -> Result<Active, String> {
        let mut active = self.lock();
        if active.is_some() { return Err("Two PDFs are already being compared.".into()); }
        let control = Arc::new(Control::new());
        *active = Some(control.clone());
        Ok(Active { jobs: self.clone(), control })
    }
}

#[tauri::command]
pub(crate) async fn compare_documents(service: tauri::State<'_, PdfService>, jobs: tauri::State<'_, Comparisons>, old: CombineSource, new: CombineSource) -> Result<Comparison, String> {
    let (active, service) = (jobs.begin()?, service.inner().clone());
    tauri::async_runtime::spawn_blocking(move || { let active = active; run(&service, old, new, Limits::default(), &active.control) })
        .await.map_err(|_| "The comparison stopped unexpectedly.".to_owned())?
}

#[tauri::command]
pub(crate) fn comparison_progress(jobs: tauri::State<'_, Comparisons>) -> Option<Progress> { jobs.lock().as_ref().map(|control| control.progress()) }

#[tauri::command]
pub(crate) fn cancel_comparison(jobs: tauri::State<'_, Comparisons>) { if let Some(control) = jobs.lock().as_ref() { control.cancel(); } }

#[cfg(test)]
#[path = "compare_tests.rs"]
pub(crate) mod tests;
