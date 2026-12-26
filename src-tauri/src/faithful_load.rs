//! Refuses a lopdf load that silently lost or changed something a viewer can read.
//!
//! lopdf's lenient loader skips an object it cannot parse, keeps a stream empty when its `/Length` does not
//! resolve, and leaves an object encrypted when it cannot decrypt it. A copy must not be written
//! from such a load. Every lopdf-backed feature loads through `pdf_load::load`, which runs `check` once
//! `xref_resolve` has accepted the cross-reference table; the owner-password unlock runs `check_decrypted` as well.
//!
//! The check goes back to the source bytes for every object reachable from the trailer (a saved copy keeps only
//! those):
//! - it loaded, if the cross-reference data or the raw bytes hold an object with that number;
//! - the header at its offset names it, and no other entry's offset holds a second copy of it;
//! - a stream is still a stream, and its data runs up to `endstream`;
//! - every number in it is one lopdf reads whole (`1.2.3` in an array becomes two numbers, for example);
//! - it is the copy its entry points at, not an older one from an object stream, and its object stream lists it once,
//!   at the place its entry gives;
//! - in a decrypted document, its strings and data really were decrypted.
//! The check runs under the limits of the load (`load_budget::load_checked`): it reports what it reads and the memory
//! it takes to the same `LoadBudget`, which decides whether it may go on.
//! A refusal reaches the open path as `INCOMPLETE`: viewing, search, selection and printing keep working, while
//! every lopdf-backed feature shows it on first use.

use crate::xref_resolve::{header_at, is_regular, skip_ws};
use lopdf::{encryption::decrypt_object, xref::XrefEntry, Dictionary, Document, EncryptionState, LoadBudget, Object, ObjectId, Stream};
use std::{collections::{BTreeMap, HashMap, HashSet}, sync::atomic::{AtomicUsize, Ordering}};

pub(crate) const INCOMPLETE: &str = "Some parts of this PDF could not be read completely, so it cannot be edited or saved safely. Viewing is unaffected.";
/// The output check in `editor.rs`: a backstop that only notices a page with nothing left.
pub(crate) const COPY_INCOMPLETE: &str = "The copy would have lost a page's content, so it was not saved. The original is unchanged.";
pub(crate) const UNLOCK_INCOMPLETE: &str = "Some parts of this PDF could not be read completely, so an unlocked copy could lose content. Nothing was changed.";

type Checked<T> = Result<T, &'static str>;

/// A limit was passed. The load then reports that limit, not this.
const STOPPED: &str = "the limits of the load were passed";
fn take(bytes: usize) -> Checked<()> { if LoadBudget::used(bytes) { Ok(()) } else { Err(STOPPED) } }
/// Reading takes time, not memory, so a long read counts as one step.
fn read(bytes: usize) -> Checked<()> { take(bytes.min(256 * 1024)) }

/// Whether a load failed only because editing would be unsafe: the file is readable and stays open for viewing.
pub(crate) fn is_view_only(reason: &str) -> bool { reason == INCOMPLETE || reason == crate::xref_resolve::AMBIGUOUS }

/// Refuses `document`, loaded from `source`, when it does not hold everything the source shows. Encrypted sources
/// are never edited or saved as they are, so they pass here; `check_decrypted` guards the one path that rewrites them.
/// `live` is what `reconcile` found reachable.
pub(crate) fn check(document: &Document, source: &[u8], live: HashSet<ObjectId>) -> Result<(), String> {
    if document.is_encrypted() || document.encryption_state.is_some() { return Ok(()); }
    check_with_reason(document, source, live).map_err(|_| INCOMPLETE.to_string())
}

/// `check`, with the rule that refused the load (for the tests and the real-file probe).
pub(crate) fn check_with_reason(document: &Document, source: &[u8], live: HashSet<ObjectId>) -> Checked<()> {
    let buf = after_header(source);
    let live = sorted(live);
    everything_loaded(document, buf, &live)?;
    let direct = direct_objects(document, buf, &live, false)?;
    // lopdf fills in an object it could not parse from any object stream that lists its number, so only those need a second look.
    let doubtful = stream_members(document, &live)?;
    let suspects = direct.iter().filter(|item| doubtful.as_ref().is_none_or(|numbers| numbers.contains(&item.id.0)));
    for (id, parsed) in reparse(buf, suspects)? { if document.objects.get(&id) != Some(&parsed) { return Err("an older copy stands in for an object"); } }
    Ok(())
}

/// The same check for a document lopdf decrypted, before it is saved without encryption. lopdf ignores a failed
/// decryption (the ciphertext stays in place) and never decrypts strings inside a stream's dictionary; the first is
/// refused, the second is completed here with the same key and filter. A stream that is only an attachment may stay
/// undecrypted, in its data or in a string: its id is returned, and `attachments::protection_for_copy` names it and
/// stops every copy.
pub(crate) fn check_decrypted(document: &mut Document, source: &[u8]) -> Result<HashSet<ObjectId>, String> {
    check_decrypted_with_reason(document, source).map_err(|_| UNLOCK_INCOMPLETE.to_string())
}

fn check_decrypted_with_reason(document: &mut Document, source: &[u8]) -> Checked<HashSet<ObjectId>> {
    let buf = after_header(source);
    let state = document.encryption_state.clone().ok_or("the document was not decrypted")?;
    let mut live = sorted(crate::pdf_load::reachable(document));
    // lopdf takes the security dictionary out once it has decrypted the file, and so does the copy.
    live.retain(|id| document.objects.contains_key(id) || !is_security_dictionary(document, buf, *id, &state));
    everything_loaded(document, buf, &live)?;
    let direct = direct_objects(document, buf, &live, true)?;
    for (id, mut parsed) in reparse(buf, direct.iter())? {
        decrypt_object(&state, id, &mut parsed).map_err(|_| "a string could not be decrypted")?;
        if document.objects.get(&id) != Some(&parsed) { return Err("an object differs from its decrypted source"); }
    }
    let attached = crate::attachments::only_attached(document);
    let (mut dictionaries, mut undecrypted) = (Vec::new(), HashSet::new());
    for item in &direct {
        let (Some(data), Some(Object::Stream(stream))) = (item.data, document.objects.get(&item.id)) else { continue };
        if stream.dict.has_type(b"XRef") { continue; }
        let attached = attached.contains(&item.id);
        if still_encrypted(buf, data, item.id, stream, &state) {
            if !attached { return Err("a stream could not be decrypted"); }
            undecrypted.insert(item.id);
        }
        if stream.dict.iter().any(|(_, value)| has_string(value)) {
            let mut dictionary = Object::Dictionary(stream.dict.clone());
            if decrypt_object(&state, item.id, &mut dictionary).is_err() {
                if !attached { return Err("a string in a stream dictionary could not be decrypted"); }
                dictionary = Object::Dictionary(stream.dict.clone());
                if !decrypt_each_string(&state, item.id, &mut dictionary) { undecrypted.insert(item.id); }
            }
            if let Object::Dictionary(dictionary) = dictionary { dictionaries.push((item.id, dictionary)); }
        }
    }
    for (id, dictionary) in dictionaries { if let Some(Object::Stream(stream)) = document.objects.get_mut(&id) { stream.dict = dictionary; } }
    stream_members(document, &live).map(|_| undecrypted)
}

/// Decrypts every string in `value` on its own and keeps those that fail. Returns whether each of those is plain ASCII
/// text: some writers never encrypt the strings of a stream's dictionary. Anything else may still be encrypted.
fn decrypt_each_string(state: &EncryptionState, id: ObjectId, value: &mut Object) -> bool {
    match value {
        Object::String(text, _) => {
            let plain = text.iter().all(|byte| matches!(byte, b' '..=b'~' | b'\t' | b'\n' | b'\r'));
            decrypt_object(state, id, value).is_ok() || plain
        }
        Object::Array(values) => values.iter_mut().fold(true, |sound, value| decrypt_each_string(state, id, value) && sound),
        Object::Dictionary(dict) => dict.iter_mut().fold(true, |sound, (_, value)| decrypt_each_string(state, id, value) && sound),
        _ => true,
    }
}

/// Whether decrypting `stream`, stored at `data`, failed. A failure leaves exactly the source bytes; an identity filter
/// does too, and then decrypting succeeds. Short decrypted data can match the start of the encrypted bytes by chance,
/// but not all of them.
fn still_encrypted(buf: &[u8], data: usize, id: ObjectId, stream: &Stream, state: &EncryptionState) -> bool {
    let untouched = |rest: &[u8]| rest.strip_prefix(stream.content.as_slice()).is_some_and(|after| after[skip_ws(after, 0).min(after.len())..].starts_with(b"endstream"));
    // Over the limits it counts as still encrypted. The load then reports the limit.
    !stream.content.is_empty() && buf.get(data..).is_some_and(untouched)
        && (take(stream.content.len().saturating_mul(2)).is_err() || decrypt_object(state, id, &mut Object::Stream(stream.clone())).is_err())
}

/// Those of the streams `ids` that lopdf could not decrypt, or whose stored bytes cannot be found to tell.
pub(crate) fn undecrypted_streams(document: &Document, source: &[u8], ids: impl Iterator<Item = ObjectId>) -> HashSet<ObjectId> {
    let Some(state) = &document.encryption_state else { return HashSet::new() };
    let (buf, covered) = (after_header(source), AtomicUsize::new(0));
    ids.filter(|id| {
        let (Some(object @ Object::Stream(stream)), Some(XrefEntry::Normal { offset, .. })) = (document.objects.get(id), document.reference_table.get(id.0)) else { return true };
        let entry = Entry { id: *id, offset: *offset as usize, object: Some(Ok(object)) };
        match direct_object(buf, &[], true, &entry, &covered) {
            Ok(Some(Direct { data: Some(data), .. })) => still_encrypted(buf, data, *id, stream, state),
            _ => true,
        }
    }).collect()
}

/// Whether the source holds at `id` the very security dictionary `state` was made from.
fn is_security_dictionary(document: &Document, buf: &[u8], id: ObjectId, state: &EncryptionState) -> bool {
    let Some(XrefEntry::Normal { offset, .. }) = document.reference_table.get(id.0) else { return false };
    let Some((_, end)) = header_at(buf, *offset as usize).filter(|((number, _), _)| *number == u64::from(id.0)) else { return false };
    let body = skip_ws(buf, end);
    let Ok(parsed) = value_end(buf, body).and_then(|end| parse(std::iter::once((1, &buf[body..end])))) else { return false };
    let (Some(Object::Dictionary(found)), Ok(used)) = (parsed.get(&(1, 0)), state.encode()) else { return false };
    [b"O".as_slice(), b"U"].iter().all(|key| matches!((found.get(key).and_then(Object::as_str), used.get(key).and_then(Object::as_str)), (Ok(found), Ok(used)) if found == used))
}

/// The stored bytes of a page's content streams: a cheap second look at what a written copy still holds.
pub(crate) fn page_content_bytes(document: &Document, page: ObjectId) -> usize {
    document.get_page_contents(page).into_iter().filter_map(|id| document.get_object(id).and_then(Object::as_stream).ok()).map(|stream| stream.content.len()).sum()
}

fn after_header(source: &[u8]) -> &[u8] { &source[source.windows(5).position(|window| window == b"%PDF-").unwrap_or(0)..] }

/// In the order of the object and cross-reference maps, so both are walked once beside it.
fn sorted(live: HashSet<ObjectId>) -> Vec<ObjectId> { let mut live: Vec<_> = live.into_iter().collect(); live.sort_unstable(); live }
fn is_live(live: &[ObjectId], id: ObjectId) -> bool { live.binary_search(&id).is_ok() }

fn has_string(value: &Object) -> bool {
    match value { Object::String(text, _) => !text.is_empty(), Object::Array(values) => values.iter().any(has_string), Object::Dictionary(dict) => dict.iter().any(|(_, value)| has_string(value)), _ => false }
}

/// Every reachable number must have loaded. One the source has nowhere, or that its object stream does not list, is
/// the null object. The generation is not compared: PDFium resolves a reference by its number alone.
fn everything_loaded(document: &Document, buf: &[u8], live: &[ObjectId]) -> Checked<()> {
    let mut loaded = document.objects.keys().peekable();
    let mut absent = HashSet::new();
    let mut unlisted: BTreeMap<u32, HashSet<u32>> = BTreeMap::new();
    for id in live {
        while loaded.next_if(|other| *other < id).is_some() {}
        if loaded.peek() == Some(&id) { continue; }
        if document.objects.range((id.0, 0)..=(id.0, u16::MAX)).next().is_some() { return Err("an object did not load"); }
        match document.reference_table.get(id.0) {
            Some(XrefEntry::Normal { offset, .. }) if *offset != 0 => return Err("an object did not load"),
            Some(XrefEntry::Compressed { container, .. }) => { unlisted.entry(*container).or_default().insert(id.0); }
            _ => { absent.insert(id.0); }
        }
    }
    for (container, numbers) in unlisted {
        if Members::read(document, (container, 0))?.offsets.iter().flatten().any(|(number, _)| numbers.contains(number)) { return Err("an object did not load"); }
    }
    if !absent.is_empty() && any_header(buf, &absent) { return Err("an object is missing from the cross-reference data"); }
    Ok(())
}

/// Whether the raw bytes hold an `N G obj` header for any of `numbers`.
fn any_header(buf: &[u8], numbers: &HashSet<u32>) -> bool {
    let mut position = 0;
    while let Some(found) = buf[position..].iter().position(|&byte| byte == b'o') {
        let at = position + found;
        position = at + 1;
        if !buf[at..].starts_with(b"obj") || buf.get(at + 3).is_some_and(|&byte| is_regular(byte)) { continue; }
        let back = |mut end: usize| {
            while end > 0 && matches!(buf[end - 1], b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ') { end -= 1; }
            let mut start = end;
            while start > 0 && end - start < 10 && buf[start - 1].is_ascii_digit() { start -= 1; }
            (start, end)
        };
        let (generation, end) = back(at);
        if generation == end { continue; }
        let (start, end) = back(generation);
        if end == generation || start == end { continue; }
        if std::str::from_utf8(&buf[start..end]).ok().and_then(|number| number.parse().ok()).is_some_and(|number: u32| numbers.contains(&number)) { return true; }
    }
    false
}

/// A reachable object stored directly in the file: where its value starts and ends, and where its data starts.
struct Direct { id: ObjectId, body: usize, end: usize, data: Option<usize> }

const SHARED: &str = "objects share the same bytes";

/// An in-use entry of the cross-reference table, with its object when that is reachable.
struct Entry<'a> { id: ObjectId, offset: usize, object: Option<Checked<&'a Object>> }

fn direct_objects(document: &Document, buf: &[u8], live: &[ObjectId], encrypted: bool) -> Checked<Vec<Direct>> {
    let (mut used, mut loaded) = (live.iter().peekable(), document.objects.iter().peekable());
    take(document.reference_table.entries.len().saturating_mul(std::mem::size_of::<Entry>() + std::mem::size_of::<Direct>()))?;
    let entries: Vec<Entry> = document.reference_table.entries.iter().filter_map(|(&number, entry)| {
        let XrefEntry::Normal { offset, generation } = *entry else { return None };
        if offset == 0 { return None; }
        let id = (number, generation);
        while used.next_if(|other| **other < id).is_some() {}
        while loaded.next_if(|(other, _)| **other < id).is_some() {}
        let object = (used.peek() == Some(&&id)).then(|| loaded.peek().filter(|(other, _)| **other == id).map(|(_, object)| *object).ok_or("an object did not load"));
        Some(Entry { id, offset: offset as usize, object })
    }).collect();
    // Real objects lie side by side, so together they never cover more than the file. This bounds all the work.
    let covered = AtomicUsize::new(0);
    let check = |entries: &[Entry]| entries.iter().filter_map(|entry| direct_object(buf, live, encrypted, entry, &covered).transpose()).collect::<Checked<Vec<Direct>>>();
    let threads = if entries.len() < 5_000 { 1 } else { std::thread::available_parallelism().map_or(1, usize::from).min(8) };
    if threads == 1 { return check(&entries); }
    let budget = LoadBudget::current();
    let check = |part: &[Entry]| match &budget { Some(budget) => budget.run(|| check(part)), None => check(part) };
    std::thread::scope(|scope| {
        let workers: Vec<_> = entries.chunks(entries.len().div_ceil(threads)).map(|part| { let check = &check; scope.spawn(move || check(part)) }).collect();
        let mut direct = Vec::with_capacity(entries.len());
        for worker in workers { direct.append(&mut worker.join().map_err(|_| "the check stopped")??); }
        Ok(direct)
    })
}

fn direct_object(buf: &[u8], live: &[ObjectId], encrypted: bool, entry: &Entry, covered: &AtomicUsize) -> Checked<Option<Direct>> {
    let Entry { id, offset, .. } = *entry;
    let found = header_at(buf, offset).and_then(|((number, generation), end)| Some(((u32::try_from(number).ok()?, u16::try_from(generation).ok()?), end)));
    if let Some((other, _)) = found { if other != id && is_live(live, other) { return Err("an entry points at another object in use"); } }
    let Some(object) = entry.object else { return Ok(None) };
    let Some((_, header_end)) = found.filter(|(found, _)| *found == id) else { return Err("an entry does not point at its object") };
    let object = object?;
    if covered.load(Ordering::Relaxed) > buf.len() { return Err(SHARED); }
    let body = skip_ws(buf, header_end);
    let end = value_end(buf, body)?;
    let next = skip_ws(buf, end);
    let data = buf[next.min(buf.len())..].starts_with(b"stream").then(|| {
        let data = next + b"stream".len();
        let data = data + buf[data..].iter().take_while(|byte| matches!(byte, b' ' | b'\t')).count();
        data + if buf[data..].starts_with(b"\r\n") { 2 } else { usize::from(matches!(buf.get(data), Some(b'\r' | b'\n'))) }
    });
    let length = data.unwrap_or(next) - offset;
    read(length)?;
    if covered.fetch_add(length, Ordering::Relaxed).saturating_add(length) > buf.len() { return Err(SHARED); }
    match object {
        Object::Stream(stream) => {
            if data.is_none() { return Err("a stream's data was not found"); }
            // lopdf checked the end of the data itself, unless `/Length` did not resolve at first (`start_position`).
            if let Some(start) = stream.start_position {
                // The encrypted loader parses each object from its own slice, so its positions start at the entry's offset.
                let end = (if encrypted { offset } else { 0 }).saturating_add(start).saturating_add(stream.content.len());
                if !ends_stream(buf.get(end..).unwrap_or(&[])) { return Err("a stream's data is incomplete"); }
            }
        }
        _ if data.is_some() => return Err("a stream lost its data"),
        _ => {}
    }
    Ok(Some(Direct { id, body, end, data }))
}

fn ends_stream(rest: &[u8]) -> bool {
    let rest = rest.strip_prefix(b"\r\n".as_slice()).or_else(|| rest.strip_prefix(b"\n")).or_else(|| rest.strip_prefix(b"\r")).unwrap_or(rest);
    rest.starts_with(b"endstream")
}

/// Parses the non-stream objects in `direct` again with lopdf's own parser, each from its own offset. lopdf exposes
/// that parser only through object streams, so they are laid out as one.
fn reparse<'a>(buf: &[u8], direct: impl Iterator<Item = &'a Direct>) -> Checked<BTreeMap<ObjectId, Object>> {
    let direct: Vec<&Direct> = direct.filter(|item| item.data.is_none()).collect();
    let objects: HashMap<u32, ObjectId> = direct.iter().map(|item| (item.id.0, item.id)).collect();
    if objects.is_empty() { return Ok(BTreeMap::new()); }
    // The copy of the spans, and an index entry for each.
    take(direct.iter().map(|item| item.end - item.body + 48).sum())?;
    let spans = direct.iter().map(|item| (item.id.0, &buf[item.body..item.end]));
    let parsed = parse(spans)?;
    if parsed.len() != objects.len() { return Err("an object cannot be parsed from its own offset"); }
    parsed.into_iter().map(|((number, _), object)| objects.get(&number).map(|id| (*id, object)).ok_or("an object cannot be parsed from its own offset")).collect()
}

fn parse<'a>(spans: impl Iterator<Item = (u32, &'a [u8])>) -> Checked<BTreeMap<ObjectId, Object>> {
    let (mut index, mut data, mut count) = (String::new(), Vec::new(), 0i64);
    for (number, span) in spans {
        index.push_str(&format!("{number} {} ", data.len()));
        data.extend_from_slice(span); data.push(b'\n'); count += 1;
    }
    let mut dictionary = Dictionary::new();
    dictionary.set("N", count); dictionary.set("First", index.len() as i64);
    let mut content = index.into_bytes(); content.append(&mut data);
    crate::load_budget::parse_again(&Stream::new(dictionary, content)).ok_or("objects cannot be parsed again")
}

/// A decoded object stream and where its index says each member starts.
struct Members { content: Vec<u8>, count: usize, offsets: Vec<Option<(u32, usize)>> }

impl Members {
    fn read(document: &Document, container: ObjectId) -> Checked<Self> {
        let stream = document.get_object(container).and_then(Object::as_stream).map_err(|_| "an object stream did not load")?;
        let content = stream.get_plain_content_with_limit(crate::load_budget::MAX_LOAD_STREAM_DECODE_BYTES).map_err(|_| "an object stream cannot be decoded")?;
        let first = stream.dict.get(b"First").and_then(Object::as_i64).ok().and_then(|first| usize::try_from(first).ok()).ok_or("an object stream has no index")?;
        let index = content.get(..first).and_then(|index| std::str::from_utf8(index).ok()).ok_or("an object stream has no index")?;
        take(index.len().saturating_mul(12))?;
        let numbers: Vec<Option<u32>> = index.split_whitespace().map(|number| number.parse().ok()).collect();
        let offsets = numbers.chunks_exact(2).map(|pair| Some((pair[0]?, first.saturating_add(pair[1]? as usize)))).collect();
        let count = stream.dict.get(b"N").and_then(Object::as_i64).ok().and_then(|count| usize::try_from(count).ok()).ok_or("an object stream has no index")?;
        Ok(Self { content, count, offsets })
    }
}

/// Checks the reachable members of every object stream at the place its index gives (`everything_loaded` has already
/// refused a member that is missing). Returns the numbers stored directly in the file that an object stream lists too,
/// or `None` when that cannot be told.
fn stream_members(document: &Document, live: &[ObjectId]) -> Checked<Option<HashSet<u32>>> {
    let mut containers: BTreeMap<u32, HashMap<u32, u16>> = BTreeMap::new();
    for (&number, entry) in &document.reference_table.entries {
        if let XrefEntry::Compressed { container, index } = *entry { if is_live(live, (number, 0)) { containers.entry(container).or_default().insert(number, index); } }
    }
    let mut doubtful = Some(HashSet::new());
    for (id, _) in document.objects.iter().filter(|(_, object)| matches!(object, Object::Stream(stream) if stream.dict.has_type(b"ObjStm"))) {
        let mut wanted = containers.remove(&id.0).unwrap_or_default();
        let used = !wanted.is_empty();
        let members = match Members::read(document, *id) { Ok(members) => members, Err(reason) if used => return Err(reason), Err(_) => { doubtful = None; continue } };
        let mut covered = 0usize;
        for (place, member) in members.offsets.iter().enumerate() {
            let Some((number, offset)) = *member else { continue };
            if let Some(XrefEntry::Normal { generation, .. }) = document.reference_table.get(number) {
                if is_live(live, (number, *generation)) { if let Some(doubtful) = &mut doubtful { doubtful.insert(number); } }
            }
            // PDFium takes the member at the entry's index; lopdf takes the last one with the number.
            if !matches!(document.reference_table.get(number), Some(XrefEntry::Compressed { container, .. }) if *container == id.0) || !is_live(live, (number, 0)) { continue; }
            if wanted.remove(&number).is_none_or(|index| usize::from(index) != place) || place >= members.count { return Err("an object stream lists a member elsewhere or twice"); }
            let length = value_end(&members.content, skip_ws(&members.content, offset))?.saturating_sub(offset);
            read(length)?;
            covered = covered.saturating_add(length);
            if covered > members.content.len().saturating_mul(2) { return Err(SHARED); }
        }
    }
    if !containers.is_empty() { return Err("an object stream did not load"); }
    Ok(doubtful)
}

/// The end of the value at `position`, refusing a number lopdf would read only part of. Linear, without recursion.
fn value_end(buf: &[u8], mut position: usize) -> Checked<usize> {
    const UNREADABLE: &str = "an object's extent is unclear";
    let mut depth = 0usize;
    loop {
        position = skip_ws(buf, position);
        match *buf.get(position).ok_or(UNREADABLE)? {
            b'(' => {
                let mut nesting = 0usize;
                loop {
                    match *buf.get(position).ok_or(UNREADABLE)? { b'\\' => position += 1, b'(' => nesting += 1, b')' => nesting -= 1, _ => {} }
                    position += 1;
                    if nesting == 0 { break; }
                }
            }
            b'<' if buf.get(position + 1) == Some(&b'<') => { depth += 1; position += 2; continue; }
            b'<' => position += buf[position..].iter().position(|&byte| byte == b'>').ok_or(UNREADABLE)? + 1,
            b'[' => { depth += 1; position += 1; continue; }
            b'>' if depth > 0 && buf.get(position + 1) == Some(&b'>') => { depth -= 1; position += 2; }
            b']' if depth > 0 => { depth -= 1; position += 1; }
            b'/' => { position += 1; while buf.get(position).is_some_and(|&byte| is_regular(byte)) { position += 1; } }
            byte if is_regular(byte) => {
                let start = position;
                while buf.get(position).is_some_and(|&byte| is_regular(byte)) { position += 1; }
                if matches!(byte, b'0'..=b'9' | b'+' | b'-' | b'.') && !whole_number(&buf[start..position]) { return Err("a number is not one lopdf reads whole"); }
            }
            _ => return Err(UNREADABLE),
        }
        if depth == 0 { return Ok(position); }
    }
}

/// `[+-]digits`, `[+-]digits.digits`, `[+-]digits.` or `[+-].digits`, small enough to stay finite as an f32.
fn whole_number(token: &[u8]) -> bool {
    let digits = token.strip_prefix(b"+").or_else(|| token.strip_prefix(b"-")).unwrap_or(token);
    let whole = digits.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let rest = &digits[whole..];
    match rest.split_first() {
        None => whole > 0,
        Some((b'.', fraction)) => whole + fraction.len() > 0 && fraction.iter().all(u8::is_ascii_digit) && digits[..whole].iter().skip_while(|byte| **byte == b'0').count() <= 38,
        _ => false,
    }
}

#[cfg(test)]
#[path = "faithful_load_tests.rs"]
pub(crate) mod tests;
