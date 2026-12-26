//! Embedded files: listing them, and saving one at a time to a file the user picked in the Windows save dialog.
//!
//! Save only (Joshua's ruling): nothing here opens, runs, previews or extracts an attachment on its own. Every name,
//! size, reference and byte comes from an untrusted PDF:
//! - `list` walks the `/Names /EmbeddedFiles` tree, the catalog `/AF` and the file-attachment annotations with
//!   depth, node, entry and row limits, and decodes no file data. External file specifications and URLs are listed
//!   as not stored in the PDF and are never resolved.
//! - `take` moves one stream out of a freshly parsed document.
//! - `save` decodes it with a strict, size-capped decoder (lopdf's own returns partial output for damaged data) into
//!   a temporary file beside the target, writes the Mark of the Web, and renames it into place.
use flate2::{Decompress, FlushDecompress, Status};
use crate::pdf_load::LoadFailure;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs::{File, OpenOptions},
    io::{self, Cursor, Read, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::OnceLock,
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{GetFileInformationByHandle, GetVolumeInformationByHandleW, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
};

/// Most decoded bytes one attachment may have (SM7's limit). Enforced on real output, never on `/Params /Size`.
const MAX_SAVE_BYTES: u64 = 32 * 1024 * 1024;
/// Encrypted bytes do not inflate this far without an error, so this much output shows a stream was decrypted.
const PROOF_BYTES: u64 = 64 * 1024;
/// Most attachments checked before a copy. With `PROOF_BYTES` this limits the whole check to 256 MiB of output.
const MAX_COPY_STREAMS: usize = 4_096;
const MAX_NAMES_IN_REFUSAL: usize = 5;
const MAX_ROWS: usize = 1_000;
const MAX_TREE_DEPTH: usize = 32;
const MAX_TREE_NODES: usize = 4_096;
/// Name-tree and `/AF` entries looked at, whether or not they turn out to be files.
const MAX_ENTRIES: usize = 8_192;
const MAX_ANNOTATIONS_PER_PAGE: usize = crate::annotations::MAX_ENTRIES_PER_PAGE;
const MAX_ANNOTATIONS: usize = crate::annotations::MAX_ENTRIES_TOTAL;
const MAX_HOPS: usize = 8;
const MAX_FILTERS: usize = 4;
/// A longer raw name is not used at all: showing part of it could hide its extension.
const MAX_RAW_NAME_BYTES: usize = 4_096;
const MAX_NAME_UNITS: usize = 200;
const MAX_DESCRIPTION_CHARS: usize = 1_000;
const FALLBACK_NAME: &str = "attachment";

const EXTERNAL: &str = "This file is not stored in the PDF. PDF Workstation does not follow links to outside files.";
const DAMAGED: &str = "This attachment is damaged and cannot be saved.";
const UNSUPPORTED: &str = "This attachment is stored in a form PDF Workstation cannot read, so it was not saved.";
const GONE: &str = "That attachment is no longer available. Reopen the Attachments panel.";
const PASSWORD: &str = "Attachments are not available in a PDF that needs a password to open, because the password is not kept. If you have the owner password, use Document properties > Security > Unlock with owner password.";
const ENCRYPTED_FILTER: &str = "This PDF encrypts its attachments in a way PDF Workstation cannot read.";
const UNDECRYPTED: &str = "This attachment could not be decrypted, so it cannot be saved.";
const TOO_MANY_TO_COPY: &str = "This PDF has too many attachments to check that they were all decrypted, so no copy was made. The original PDF is unchanged.";
const IS_OPEN: &str = "That file is a PDF open in PDF Workstation. Choose a different name. Nothing was saved.";
const CHANGED: &str = "A file with that name appeared or changed after you chose it. Nothing was saved. Try again.";
const NOT_A_FILE: &str = "That name belongs to a folder, link or device. Choose a different name. Nothing was saved.";

/// Extensions Windows can run, install or mount, that can start something else, or that can hold files that do.
const RISKY: &[&str] = &[
    "7z", "appinstaller", "application", "appref-ms", "appx", "appxbundle", "bat", "cab", "chm", "cmd", "com", "cpl", "diagcab", "dll", "docm", "exe", "gadget",
    "hta", "htm", "html", "img", "inf", "iqy", "iso", "jar", "jnlp", "js", "jse", "library-ms", "lnk", "mht", "msc", "msi", "msix", "msixbundle", "msp", "mst",
    "one", "pif", "pptm", "ps1", "ps1xml", "psd1", "psm1", "py", "pyw", "rar", "rdp", "reg", "scf", "scr", "sct", "search-ms", "searchconnector-ms",
    "settingcontent-ms", "slk", "svg", "sys", "theme", "themepack", "url", "vb", "vbe", "vbs", "vhd", "vhdx", "website", "wim", "ws", "wsc", "wsf", "wsh",
    "xlam", "xll", "xlsm", "zip",
];

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    /// Opaque: the row's position and its stream's object number. Only valid for the same source bytes.
    pub id: String,
    /// The sanitised name, in full; also the save dialog's suggestion.
    pub name: String,
    pub extension: Option<String>,
    pub risky: bool,
    pub size: Option<u64>,
    /// The size is the PDF's own claim (`/Params /Size`), not measured.
    pub size_stated: bool,
    pub description: Option<String>,
    pub modified: Option<String>,
    /// For a file-attachment annotation, its page (a source page here; the service maps it to the current plan).
    pub page: Option<usize>,
    pub annotation: bool,
    /// Why the file cannot be saved, when it cannot.
    pub unavailable: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AttachmentList { pub items: Vec<AttachmentInfo>, pub truncated: bool }

struct Row { info: AttachmentInfo, stream: Option<ObjectId> }

/// Follows references, returning the last object number on the way and the object.
pub(crate) fn follow<'a>(document: &'a Document, mut object: &'a Object) -> Option<(Option<ObjectId>, &'a Object)> {
    let mut last = None;
    for _ in 0..MAX_HOPS {
        match object { Object::Reference(id) => { last = Some(*id); object = document.objects.get(id)?; } other => return Some((last, other)) }
    }
    None
}
fn entry<'a>(document: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    follow(document, dict.get(key).ok()?).map(|(_, value)| value).filter(|value| !matches!(value, Object::Null))
}
fn dictionary<'a>(document: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a Dictionary> { entry(document, dict, key)?.as_dict().ok() }

fn invisible(c: char) -> bool {
    c.is_control() || matches!(c, '\u{AD}' | '\u{34F}' | '\u{61C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}'
        | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}')
}

fn trim_name(name: &str) -> &str { name.trim_start_matches(' ').trim_end_matches([' ', '.']) }

/// One path component as a safe Windows file name, or empty.
fn clean_component(component: &str) -> String {
    let mut name = String::new();
    for c in component.chars().filter(|c| !invisible(*c)) {
        match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => name.push('_'),
            c if c.is_whitespace() || c == '\u{2800}' => if !name.ends_with(' ') { name.push(' ') },
            c => name.push(c),
        }
    }
    // Two percent signs could name an environment variable, which the save dialog may expand.
    if name.matches('%').count() > 1 { name = name.replace('%', "_"); }
    trim_name(&name).to_owned()
}

/// Shortens to `MAX_NAME_UNITS` UTF-16 units by cutting the stem, so the extension stays as it was.
fn shorten(name: String) -> String {
    let units = |text: &str| text.encode_utf16().count();
    if units(&name) <= MAX_NAME_UNITS { return name; }
    let (stem, extension) = match name.rfind('.') { Some(dot) if units(&name[dot..]) <= 33 => name.split_at(dot), _ => (name.as_str(), "") };
    let mut left = MAX_NAME_UNITS - units(extension);
    let kept: String = stem.chars().take_while(|c| { let fits = c.len_utf16() <= left; if fits { left -= c.len_utf16(); } fits }).collect();
    trim_name(&format!("{}{extension}", trim_name(&kept))).to_owned()
}

/// A suggested file name from an untrusted one: its last path component, with nothing that Windows treats specially.
fn safe_name(raw: &str) -> String {
    let mut name = shorten(raw.rsplit(['/', '\\']).map(clean_component).find(|name| !name.is_empty()).unwrap_or_else(|| FALLBACK_NAME.into()));
    // Explorer hides an extension that is a class identifier in braces and opens the file with that class.
    if let Some(dot) = name.rfind('.') { let extension = name.split_off(dot); name.push_str(&extension.replace(['{', '}'], "_")); }
    if name.is_empty() { return FALLBACK_NAME.into(); }
    if crate::open_path::reserved_device_component(&name) { format!("_{name}") } else { name }
}

fn extension(name: &str) -> Option<String> { name.rfind('.').map(|dot| name[dot + 1..].to_lowercase()).filter(|extension| !extension.is_empty()) }

fn name_text(bytes: &[u8]) -> Option<String> {
    if bytes.len() > MAX_RAW_NAME_BYTES { return Some(FALLBACK_NAME.into()); }
    Some(crate::annotations::text(bytes, MAX_RAW_NAME_BYTES, false)).filter(|text| !text.is_empty())
}

/// `D:YYYYMMDDHHmm...` as `YYYY-MM-DD HH:MM`, as written (the offset is not applied).
fn date(raw: &str) -> Option<String> {
    let digits = raw.strip_prefix("D:").unwrap_or(raw);
    let field = |range: std::ops::Range<usize>, missing: Option<u32>| match digits.get(range) {
        Some(part) if part.bytes().all(|byte| byte.is_ascii_digit()) => part.parse::<u32>().ok(),
        _ => missing,
    };
    let (year, month, day) = (field(0..4, None)?, field(4..6, Some(1))?, field(6..8, Some(1))?);
    let (hour, minute) = (field(8..10, Some(0))?, field(10..12, Some(0))?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 { return None; }
    Some(format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}"))
}

/// Where a file specification can name its file, in the order they win: like PDFium and pdf.js, `/UF` before `/F`.
const FILE_KEYS: [&[u8]; 5] = [b"UF", b"F", b"DOS", b"Mac", b"Unix"];

/// The embedded stream of a file specification.
fn embedded_stream<'a>(document: &'a Document, files: &'a Dictionary) -> Option<(ObjectId, &'a Stream)> {
    FILE_KEYS.iter().find_map(|key| match follow(document, files.get(key).ok()?)? {
        (Some(id), Object::Stream(stream)) => Some((id, stream)),
        _ => None,
    })
}

struct Lister<'a> { document: &'a Document, rows: Vec<Row>, specs: HashSet<ObjectId>, entries: usize, truncated: bool }

impl<'a> Lister<'a> {
    fn full(&mut self) -> bool { if self.rows.len() >= MAX_ROWS { self.truncated = true; } self.rows.len() >= MAX_ROWS }

    /// Adds one file specification. `fallback` is the name-tree key; `annotation` is the annotation and its page.
    fn add(&mut self, spec: &'a Object, fallback: Option<&'a Object>, annotation: Option<(&'a Dictionary, usize)>) {
        let document = self.document;
        let Some((id, value)) = follow(document, spec) else { return };
        if annotation.is_none() && id.is_some_and(|id| self.specs.contains(&id)) { return; }
        let empty = Dictionary::new();
        let (dict, bare) = match value { Object::Dictionary(dict) => (dict, None), Object::String(bytes, _) => (&empty, Some(bytes)), _ => return };
        if bare.is_none() && ![b"EF".as_slice(), b"UF", b"F"].iter().any(|key| dict.has(key)) { return; }
        if self.full() { return; }
        if let (None, Some(id)) = (&annotation, id) { self.specs.insert(id); }

        let string = |key: &[u8]| entry(document, dict, key).and_then(|value| value.as_str().ok());
        let raw_name = [b"UF".as_slice(), b"F", b"Unix", b"Mac", b"DOS"].iter().find_map(|key| string(key).and_then(name_text))
            .or_else(|| bare.and_then(|bytes| name_text(bytes)))
            .or_else(|| follow(document, fallback?)?.1.as_str().ok().and_then(name_text));
        let name = safe_name(raw_name.as_deref().unwrap_or(FALLBACK_NAME));
        let url = entry(document, dict, b"FS").is_some_and(|value| value.as_name().is_ok_and(|name| name == b"URL"));
        let files = if url { None } else { entry(document, dict, b"EF") };
        let stream = files.and_then(|files| files.as_dict().ok()).and_then(|files| embedded_stream(document, files));
        let unavailable = match (files, &stream) {
            (None, _) => Some(EXTERNAL),
            (Some(_), None) => Some(DAMAGED),
            // Stream data kept in an outside file (ISO 32000 table 5, `/F`).
            (Some(_), Some((_, stream))) if stream.dict.has(b"F") => Some(EXTERNAL),
            _ => None,
        };
        let stated = stream.and_then(|(_, stream)| stated_size(document, stream));
        let raw = stream.filter(|(_, stream)| unavailable.is_none() && !stream.dict.has(b"Filter")).map(|(_, stream)| stream.content.len() as u64);
        let modified = stream.and_then(|(_, stream)| entry(document, dictionary(document, &stream.dict, b"Params")?, b"ModDate")?.as_str().ok())
            .and_then(|bytes| date(&crate::annotations::text(bytes, 64, false)));
        let description = string(b"Desc").or_else(|| entry(document, annotation?.0, b"Contents")?.as_str().ok())
            .map(|bytes| crate::annotations::text(bytes, MAX_DESCRIPTION_CHARS, true)).filter(|text| !text.is_empty());
        let extension = extension(&name);
        let object = stream.map_or((0, 0), |(id, _)| id);
        self.rows.push(Row {
            info: AttachmentInfo {
                id: format!("{}-{}-{}", self.rows.len(), object.0, object.1),
                risky: extension.as_deref().is_some_and(|extension| RISKY.contains(&extension)),
                extension,
                name,
                size: raw.or(stated),
                size_stated: raw.is_none() && stated.is_some(),
                description,
                modified,
                page: annotation.map(|(_, page)| page),
                annotation: annotation.is_some(),
                unavailable,
            },
            stream: stream.filter(|_| unavailable.is_none()).map(|(id, _)| id),
        });
    }

    /// Whether another name-tree or `/AF` entry may be looked at.
    fn next_entry(&mut self) -> bool {
        if self.entries >= MAX_ENTRIES { self.truncated = true; return false; }
        self.entries += 1;
        !self.full()
    }

    fn name_tree(&mut self, root: &'a Object) {
        let (mut pending, mut seen, mut nodes) = (vec![(root, 0usize)], HashSet::new(), 0usize);
        while let Some((node, depth)) = pending.pop() {
            nodes += 1;
            if nodes > MAX_TREE_NODES || depth > MAX_TREE_DEPTH { self.truncated = true; if nodes > MAX_TREE_NODES { return; } continue; }
            let Some((id, value)) = follow(self.document, node) else { continue };
            if id.is_some_and(|id| !seen.insert(id)) { continue; }
            let Ok(dict) = value.as_dict() else { continue };
            if let Some(names) = entry(self.document, dict, b"Names").and_then(|names| names.as_array().ok()) {
                for pair in names.chunks_exact(2) {
                    if !self.next_entry() { return; }
                    self.add(&pair[1], Some(&pair[0]), None);
                }
            }
            if let Some(kids) = entry(self.document, dict, b"Kids").and_then(|kids| kids.as_array().ok()) {
                let room = MAX_TREE_NODES.saturating_sub(nodes + pending.len());
                if kids.len() > room { self.truncated = true; }
                pending.extend(kids.iter().take(room).rev().map(|kid| (kid, depth + 1)));
            }
        }
    }

    fn annotations(&mut self) {
        let document = self.document;
        let (mut arrays, mut seen, mut examined) = (HashSet::new(), HashSet::new(), 0usize);
        for (page, page_id) in document.get_pages().into_values().enumerate() {
            let Some((id, annots)) = document.get_dictionary(page_id).ok().and_then(|page| follow(document, page.get(b"Annots").ok()?)) else { continue };
            if id.is_some_and(|id| !arrays.insert(id)) { continue; }
            let Ok(annots) = annots.as_array() else { continue };
            let budget = MAX_ANNOTATIONS_PER_PAGE.min(MAX_ANNOTATIONS - examined);
            if annots.len() > budget { self.truncated = true; }
            examined += annots.len().min(budget);
            for annotation in annots.iter().take(budget) {
                let Some((id, Object::Dictionary(dict))) = follow(document, annotation) else { continue };
                if !entry(document, dict, b"Subtype").is_some_and(|value| value.as_name().is_ok_and(|name| name == b"FileAttachment")) { continue; }
                if id.is_some_and(|id| !seen.insert(id)) { continue; }
                let Ok(spec) = dict.get(b"FS") else { continue };
                if self.full() { return; }
                self.add(spec, None, Some((dict, page)));
            }
        }
    }
}

fn stated_size(document: &Document, stream: &Stream) -> Option<u64> {
    entry(document, dictionary(document, &stream.dict, b"Params")?, b"Size")?.as_i64().ok().and_then(|size| u64::try_from(size).ok())
}

fn rows(document: &Document) -> (Vec<Row>, bool) {
    let mut lister = Lister { document, rows: Vec::new(), specs: HashSet::new(), entries: 0, truncated: false };
    if let Ok(catalog) = document.catalog() {
        if let Some(root) = dictionary(document, catalog, b"Names").and_then(|names| names.get(b"EmbeddedFiles").ok()) { lister.name_tree(root); }
        if let Some(associated) = entry(document, catalog, b"AF").and_then(|value| value.as_array().ok()) {
            for spec in associated { if !lister.next_entry() { break; } lister.add(spec, None, None); }
        }
    }
    lister.annotations();
    (lister.rows, lister.truncated)
}

/// Every attachment stream, whatever refers to it: any stream typed as one, and any that the `/EF` or `/RF` of a file
/// specification names. Unlike `rows` it has no limit of its own, so it misses nothing in a large document.
fn streams(document: &Document) -> HashSet<ObjectId> {
    let mut found: HashSet<ObjectId> = document.objects.iter().filter(|(_, object)| object.as_stream().is_ok_and(|stream| stream.dict.has_type(b"EmbeddedFile"))).map(|(id, _)| *id).collect();
    let stream = |object: &Object| match follow(document, object) { Some((Some(id), Object::Stream(_))) => Some(id), _ => None };
    let mut pending: Vec<&Object> = document.objects.values().collect();
    // Many specifications can share one long `/RF` list. Each list is read once.
    let mut lists: HashSet<*const Vec<Object>> = HashSet::new();
    while let Some(object) = pending.pop() {
        let dict = match object {
            Object::Array(values) => { pending.extend(values); continue; }
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        if let Some(files) = dictionary(document, dict, b"EF") { found.extend(FILE_KEYS.iter().filter_map(|key| stream(files.get(key).ok()?))); }
        if let Some(related) = dictionary(document, dict, b"RF") {
            for key in FILE_KEYS { if let Some(files) = entry(document, related, key).and_then(|files| files.as_array().ok()).filter(|files| lists.insert(std::ptr::from_ref(*files))) { found.extend(files.iter().filter_map(stream)); } }
        }
        pending.extend(dict.iter().map(|(_, value)| value));
    }
    found
}

/// The attachment streams that only the `/EF` or `/RF` of a file specification refers to. A stream that anything else
/// uses as well, such as a page as its content, is left out.
pub(crate) fn only_attached(document: &Document) -> HashSet<ObjectId> {
    let mut attached = streams(document);
    if attached.is_empty() { return attached; }
    let is_stream = |object: &Object| matches!(follow(document, object), Some((Some(_), Object::Stream(_))));
    let mut pending: Vec<&Object> = document.trailer.iter().map(|(_, value)| value).collect();
    let (mut seen, mut read, mut lists) = (HashSet::new(), HashSet::new(), HashSet::new());
    while let Some(object) = pending.pop() {
        let dict = match object {
            Object::Reference(id) => { if seen.insert(*id) { attached.remove(id); pending.extend(document.objects.get(id)); } continue; }
            Object::Array(values) => { pending.extend(values); continue; }
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        for (key, value) in dict {
            let related = key == b"RF";
            let Some(files) = (related || key == b"EF").then(|| follow(document, value)?.1.as_dict().ok()).flatten() else { pending.push(value); continue };
            // Many specifications can share one dictionary or list. Each is read once.
            if !read.insert((std::ptr::from_ref(files), related)) { continue; }
            for (name, file) in files {
                match follow(document, file) {
                    _ if !FILE_KEYS.contains(&name.as_slice()) => pending.push(file),
                    Some((_, Object::Array(files))) if related => if lists.insert(std::ptr::from_ref(files)) { pending.extend(files.iter().filter(|file| !is_stream(file))); },
                    _ if !related && is_stream(file) => {}
                    _ => pending.push(file),
                }
            }
        }
    }
    attached
}

/// The PDF name at the start of `bytes`, with its `#xx` escapes decoded, and what follows it.
fn name_at(bytes: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let bytes = bytes.strip_prefix(b"/")?;
    let regular = |byte: &u8| !matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%');
    let (raw, after) = bytes.split_at(bytes.iter().position(|byte| !regular(byte)).unwrap_or(bytes.len()));
    let digit = |at: usize| raw.get(at).and_then(|byte| char::from(*byte).to_digit(16)).map(|digit| digit as u8);
    let (mut name, mut at) = (Vec::new(), 0);
    while at < raw.len() {
        match (raw[at], digit(at + 1), digit(at + 2)) {
            (b'#', Some(high), Some(low)) => { name.push(high << 4 | low); at += 3; }
            (byte, _, _) => { name.push(byte); at += 1; }
        }
    }
    Some((name, after))
}

/// Whether an `/Encrypt` dictionary names a crypt filter for embedded files other than the one lopdf used for every
/// stream. lopdf drops the dictionary once it has decrypted the file, and it is never inside an object stream, so the
/// raw bytes are searched.
fn embedded_filter_differs(source: &[u8], stream_filter: &[u8]) -> bool {
    let mut rest = source;
    while let Some(at) = rest.windows(2).position(|pair| matches!(pair, b"/E" | b"/#")) {
        let Some((name, after)) = name_at(&rest[at..]) else { return true };
        rest = after;
        if name == b"EFF" && name_at(after.trim_ascii_start()).is_none_or(|(value, _)| value != stream_filter) { return true; }
    }
    false
}

/// What a protected PDF lets this module trust, worked out while lopdf still holds the decryption state.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Protection {
    refused: Option<&'static str>,
    /// For a PDF that was encrypted, the only streams that may be saved.
    decrypted: Option<HashSet<ObjectId>>,
    /// Why no unencrypted copy may be made: it could hold an attachment that is still encrypted.
    copy_refused: Option<String>,
}

/// Whether `stream` was decrypted, or will prove it when it is decoded. lopdf reports nothing when it cannot decrypt a
/// stream and leaves the encrypted bytes in place. A zlib checksum catches that. Any other stream must have exactly
/// the size the PDF gives and use a cipher lopdf applied; `protection` also checks that its bytes were changed.
fn proves_decryption(document: &Document, stream: &Stream, ciphered: bool) -> bool {
    match filters(document, stream) {
        // `take` refuses it for its filter.
        Err(_) => true,
        Ok(filters) if filters.is_empty() => ciphered && !stream.dict.has_type(b"XRef") && !stream.dict.has_type(b"Metadata") && stated_size(document, stream) == Some(stream.content.len() as u64),
        // Only the last filter is always read to its checksum.
        Ok(filters) => filters.last() == Some(&Filter::Flate),
    }
}

pub(crate) fn protection(document: &Document, source: &[u8]) -> Protection {
    let refused = |reason| Protection { refused: Some(reason), ..Protection::default() };
    if document.is_encrypted() { return refused(PASSWORD); }
    let Some(state) = &document.encryption_state else { return Protection::default() };
    if embedded_filter_differs(source, state.default_stream_filter()) { return refused(ENCRYPTED_FILTER); }
    // Before version 4 every stream is RC4. After it, lopdf also uses RC4 for a filter it does not know, `/Identity` included.
    let ciphered = state.version() < 4 || state.crypt_filters().get(state.default_stream_filter()).is_some_and(|filter| matches!(filter.method(), b"V2" | b"AESV2" | b"AESV3"));
    let stream = |id: &ObjectId| document.objects.get(id).and_then(|object| object.as_stream().ok());
    let mut decrypted: HashSet<ObjectId> = streams(document).into_iter().filter(|id| stream(id).is_some_and(|stream| proves_decryption(document, stream, ciphered))).collect();
    // The size can be the encrypted one, so it proves nothing about bytes that never changed.
    let by_size = decrypted.iter().copied().filter(|id| stream(id).is_some_and(|stream| filters(document, stream).is_ok_and(|filters| filters.is_empty())));
    for id in crate::faithful_load::undecrypted_streams(document, source, by_size) { decrypted.remove(&id); }
    Protection { decrypted: Some(decrypted), ..Protection::default() }
}

/// `protection`, and whether a copy without encryption may be made. `document` must hold only what the copy keeps.
/// `undecrypted` are the attachments known to hold something that was not decrypted.
pub(crate) fn protection_for_copy(document: &Document, source: &[u8], undecrypted: &HashSet<ObjectId>) -> Protection {
    let protection = protection(document, source);
    let streams = streams(document);
    if streams.len() > MAX_COPY_STREAMS { return Protection { copy_refused: Some(TOO_MANY_TO_COPY.into()), ..protection }; }
    let mut unproven: HashSet<ObjectId> = streams.into_iter().filter(|id| undecrypted.contains(id) || {
        let stream = document.objects.get(id).and_then(|object| object.as_stream().ok()).filter(|_| protection.decrypted.as_ref().is_some_and(|decrypted| decrypted.contains(id)));
        stream.is_none_or(|stream| filters(document, stream).map_or(true, |filters| !filters.is_empty()
            // Over the limits of the unlock nothing is proven, and the unlock reports the limit.
            && (!lopdf::LoadBudget::used(stream.content.len()) || decode(stream.content.clone(), &filters, PROOF_BYTES, &mut io::sink()).is_err_and(|error| error != decode_message(over_limit(), PROOF_BYTES)))))
    }).collect();
    if unproven.is_empty() { return protection; }
    let count = unproven.len();
    // Each name is isolated, so that right-to-left letters in it do not reorder the text around it.
    let names: Vec<String> = rows(document).0.into_iter().filter(|row| row.stream.is_some_and(|id| unproven.remove(&id))).take(MAX_NAMES_IN_REFUSAL).map(|row| format!("\"\u{2068}{}\u{2069}\"", row.info.name)).collect();
    let which = match (names.len(), count - names.len()) {
        (0, more) => format!("{more} not listed in the Attachments panel"),
        (_, 0) => names.join(", "),
        (_, more) => format!("{} and {more} more", names.join(", ")),
    };
    Protection { copy_refused: Some(format!("This PDF has attachments that PDF Workstation could not confirm were decrypted: {which}. A copy could hold them scrambled with no sign of it, so no copy was made. The original PDF is unchanged.")), ..protection }
}

fn checked_rows(document: &Document, protection: &Protection) -> Result<(Vec<Row>, bool), String> {
    if let Some(reason) = protection.refused { return Err(reason.into()); }
    let (mut rows, truncated) = rows(document);
    if let Some(decrypted) = &protection.decrypted {
        for row in rows.iter_mut().filter(|row| row.stream.is_some_and(|id| !decrypted.contains(&id))) {
            row.info = AttachmentInfo { unavailable: Some(UNDECRYPTED), size: None, size_stated: false, ..row.info.clone() };
        }
    }
    Ok((rows, truncated))
}

/// What an open document remembers about its attachments. It belongs to one set of source bytes, so it goes when the
/// document closes or an owner unlock replaces them.
#[derive(Default)]
pub(crate) struct SessionAttachments { unlocked: Option<Protection>, listed: OnceLock<Result<AttachmentList, String>> }
impl SessionAttachments {
    /// For the copy an owner unlock made, which no longer shows how the original was encrypted.
    pub(crate) fn after_unlock(protection: Protection) -> Self { Self { unlocked: Some(protection), listed: OnceLock::new() } }
    /// Refuses a copy of an owner-unlocked document that would hold scrambled attachments: opened again, it is an
    /// ordinary PDF that shows nothing of the encryption.
    pub(crate) fn copy_guard(&self) -> Result<(), String> {
        self.unlocked.as_ref().and_then(|protection| protection.copy_refused.clone()).map_or(Ok(()), Err)
    }
    fn parse(&self, source: &[u8]) -> Result<(Document, Protection), LoadFailure> {
        let document = crate::pdf_load::load_admitted(source)?;
        if let Some(protection) = &self.unlocked { return Ok((document, protection.clone())); }
        let protection = crate::load_budget::limited(source, crate::load_budget::Purpose::Admitted, || Ok(protection(&document, source)))?;
        Ok((document, protection))
    }
    /// Parses the source once; page edits do not change it. A limit, such as too little memory just now, is not
    /// remembered, so asking again reads the source again.
    pub(crate) fn list(&self, source: &[u8]) -> Result<AttachmentList, String> {
        if let Some(listed) = self.listed.get() { return listed.clone(); }
        let listed = match self.parse(source) {
            Ok((document, protection)) => list(&document, &protection),
            Err(LoadFailure::Limit(message)) => return Err(message),
            Err(LoadFailure::Parse(message)) => Err(message),
        };
        self.listed.get_or_init(|| listed).clone()
    }
    pub(crate) fn take(&self, source: &[u8], id: &str) -> Result<Attachment, String> {
        let (document, protection) = self.parse(source).map_err(|error| error.to_string())?;
        take(document, &protection, id)
    }
}

fn list(document: &Document, protection: &Protection) -> Result<AttachmentList, String> {
    let (rows, truncated) = checked_rows(document, protection)?;
    Ok(AttachmentList { items: rows.into_iter().map(|row| row.info).collect(), truncated })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Filter { Flate, AsciiHex, Ascii85 }

/// One attachment, still encoded, ready to be written.
#[derive(Debug)]
pub struct Attachment { pub name: String, content: Vec<u8>, filters: Vec<Filter>, stated: Option<u64> }

impl Attachment {
    /// Decodes it once and keeps nothing, so that a file that is too large or damaged is refused before the save
    /// dialog. Returns the name to suggest.
    pub fn check(self) -> Result<String, String> { decode(self.content, &self.filters, MAX_SAVE_BYTES, &mut io::sink()).map(|_| self.name) }
}

/// The stream's filters in decoding order. Anything this module cannot decode exactly is refused.
fn filters(document: &Document, stream: &Stream) -> Result<Vec<Filter>, String> {
    let filter = |object: &Object| match follow(document, object) {
        Some((_, Object::Name(name))) => match name.as_slice() { b"FlateDecode" => Ok(Filter::Flate), b"ASCIIHexDecode" => Ok(Filter::AsciiHex), b"ASCII85Decode" => Ok(Filter::Ascii85), _ => Err(UNSUPPORTED.to_owned()) },
        _ => Err(UNSUPPORTED.to_owned()),
    };
    let Ok(value) = stream.dict.get(b"Filter") else { return Ok(Vec::new()) };
    let filters = match follow(document, value).ok_or(UNSUPPORTED)?.1 {
        Object::Null => Vec::new(),
        Object::Array(names) if names.len() <= MAX_FILTERS => names.iter().map(filter).collect::<Result<_, _>>()?,
        name @ Object::Name(_) => vec![filter(name)?],
        _ => return Err(UNSUPPORTED.into()),
    };
    if let Ok(value) = stream.dict.get(b"DecodeParms") {
        let plain = |object: &Object| match follow(document, object) {
            Some((_, Object::Null)) => true,
            Some((_, Object::Dictionary(dict))) => match dict.get(b"Predictor") { Ok(value) => matches!(follow(document, value), Some((_, Object::Integer(1)))), Err(_) => true },
            _ => false,
        };
        let supported = match follow(document, value).ok_or(UNSUPPORTED)?.1 { Object::Array(values) => values.len() <= MAX_FILTERS && values.iter().all(plain), other => plain(other) };
        if !supported { return Err(UNSUPPORTED.into()); }
    }
    Ok(filters)
}

/// Moves the attachment `id` names out of `document`, which must be parsed from the same bytes `list` saw.
fn take(mut document: Document, protection: &Protection, id: &str) -> Result<Attachment, String> {
    let row = checked_rows(&document, protection)?.0.into_iter().find(|row| row.info.id == id).ok_or(GONE)?;
    if let Some(reason) = row.info.unavailable { return Err(reason.into()); }
    let object = row.stream.ok_or(DAMAGED)?;
    let stream = document.objects.get(&object).and_then(|object| object.as_stream().ok()).ok_or(DAMAGED)?;
    let filters = filters(&document, stream)?;
    let stated = stated_size(&document, stream);
    // lopdf leaves a stream empty when its /Length does not resolve.
    if stream.content.is_empty() && !matches!(entry(&document, &stream.dict, b"Length"), Some(Object::Integer(0))) { return Err(DAMAGED.into()); }
    let Some(Object::Stream(stream)) = document.objects.remove(&object) else { return Err(DAMAGED.into()) };
    Ok(Attachment { name: row.info.name, content: stream.content, filters, stated })
}

fn invalid(message: &'static str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }
fn over_limit() -> io::Error { io::Error::from(io::ErrorKind::FileTooLarge) }

/// Streaming zlib with fixed buffers. Damaged data, a bad checksum or a missing end is an error, never a short file.
struct Inflate<R> { source: R, state: Decompress, buffer: Box<[u8]>, start: usize, end: usize, done: bool }
impl<R: Read> Inflate<R> {
    fn new(source: R) -> Self { Self { source, state: Decompress::new(true), buffer: vec![0; 64 * 1024].into_boxed_slice(), start: 0, end: 0, done: false } }
}
impl<R: Read> Read for Inflate<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.done || out.is_empty() { return Ok(0); }
        loop {
            if self.start == self.end { self.start = 0; self.end = self.source.read(&mut self.buffer)?; }
            let ended = self.start == self.end;
            let (read, written) = (self.state.total_in(), self.state.total_out());
            let status = self.state.decompress(&self.buffer[self.start..self.end], out, FlushDecompress::None).map_err(|_| invalid("damaged compressed data"))?;
            let (read, written) = ((self.state.total_in() - read) as usize, (self.state.total_out() - written) as usize);
            self.start += read;
            if status == Status::StreamEnd { self.done = true; return Ok(written); }
            if written > 0 { return Ok(written); }
            if ended || read == 0 { return Err(invalid("compressed data ends early")); }
        }
    }
}

/// Fails once more than `left` bytes come through.
struct Capped<R> { source: R, left: u64 }
impl<R: Read> Read for Capped<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let count = self.source.read(out)?;
        self.left = self.left.checked_sub(count as u64).ok_or_else(over_limit)?;
        Ok(count)
    }
}

fn is_space(byte: u8) -> bool { matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ') }

fn ascii_hex(input: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let (mut out, mut high, mut ended) = (Vec::new(), None, false);
    for byte in io::BufReader::new(input).bytes() {
        let byte = byte?;
        if is_space(byte) { continue; }
        if byte == b'>' { ended = true; break; }
        let digit = char::from(byte).to_digit(16).ok_or_else(|| invalid("bad hexadecimal data"))? as u8;
        match high.take() { None => high = Some(digit), Some(first) => out.push(first << 4 | digit) }
        if out.len() as u64 > limit { return Err(over_limit()); }
    }
    if !ended { return Err(invalid("hexadecimal data ends early")); }
    if let Some(first) = high { out.push(first << 4); }
    Ok(out)
}

fn ascii_85(input: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let (mut out, mut group, mut count, mut ended) = (Vec::new(), 0u64, 0usize, false);
    for byte in io::BufReader::new(input).bytes() {
        match byte? {
            byte if is_space(byte) => continue,
            b'~' => { ended = true; break; }
            b'z' if count == 0 => out.extend([0; 4]),
            byte @ b'!'..=b'u' => {
                group = group * 85 + u64::from(byte - b'!');
                count += 1;
                if count == 5 { out.extend(u32::try_from(group).map_err(|_| invalid("bad ASCII85 data"))?.to_be_bytes()); (group, count) = (0, 0); }
            }
            _ => return Err(invalid("bad ASCII85 data")),
        }
        if out.len() as u64 > limit { return Err(over_limit()); }
    }
    if !ended || count == 1 { return Err(invalid("ASCII85 data ends early")); }
    if count > 1 {
        for _ in count..5 { group = group * 85 + 84; }
        out.extend(&u32::try_from(group).map_err(|_| invalid("bad ASCII85 data"))?.to_be_bytes()[..count - 1]);
    }
    Ok(out)
}

fn decode_message(error: io::Error, limit: u64) -> String {
    if error.kind() == io::ErrorKind::FileTooLarge { format!("This attachment is too large to save. The limit is {} MiB. Nothing was saved.", limit / (1024 * 1024)) }
    else { "This attachment is damaged and could not be read completely. Nothing was saved.".into() }
}

/// Decodes into `sink` and returns the byte count. Every filter layer is held to `limit`, not only the result.
fn decode(content: Vec<u8>, filters: &[Filter], limit: u64, sink: &mut impl Write) -> Result<u64, String> {
    let mut reader: Box<dyn Read> = Box::new(Cursor::new(content));
    for filter in filters {
        reader = match filter {
            Filter::Flate => Box::new(Capped { source: Inflate::new(reader), left: limit }),
            Filter::AsciiHex => Box::new(Cursor::new(ascii_hex(reader, limit).map_err(|error| decode_message(error, limit))?)),
            Filter::Ascii85 => Box::new(Cursor::new(ascii_85(reader, limit).map_err(|error| decode_message(error, limit))?)),
        };
    }
    let mut reader = Capped { source: reader, left: limit };
    let (mut buffer, mut total) = (vec![0; 64 * 1024], 0u64);
    loop {
        let count = reader.read(&mut buffer).map_err(|error| decode_message(error, limit))?;
        if count == 0 { return Ok(total); }
        sink.write_all(&buffer[..count]).map_err(|error| format!("The attachment could not be written: {error}. Nothing was saved."))?;
        total += count as u64;
    }
}

/// Volume serial number and file index.
type Identity = (u32, u64);

fn identity(path: &Path, flags: u32) -> Result<Identity, String> {
    let unreadable = |reason: String| format!("Could not check the file you chose: {reason}. Nothing was saved.");
    let file = OpenOptions::new().access_mode(0).custom_flags(flags).open(path).map_err(|error| unreadable(error.to_string()))?;
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information) }.map_err(|error| unreadable(error.message()))?;
    let index = u64::from(information.nFileIndexHigh) << 32 | u64::from(information.nFileIndexLow);
    if index == 0 { return Err(unreadable("this drive does not identify its files".into())); }
    Ok((information.dwVolumeSerialNumber, index))
}

/// The regular file at `path` now, or `None` when there is nothing there.
fn existing(path: &Path) -> Result<Option<Identity>, String> {
    match path.symlink_metadata() {
        Ok(metadata) if !metadata.is_file() => Err(NOT_A_FILE.into()),
        Ok(_) => identity(path, FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not check the file you chose: {error}. Nothing was saved.")),
    }
}

/// The path the save dialog returned. A file already there is one Windows has just asked the user about.
#[derive(Debug)]
pub struct Target { path: PathBuf, confirmed: Option<Identity> }
impl Target {
    /// Call as soon as the dialog returns.
    pub fn examine(path: PathBuf) -> Result<Self, String> {
        crate::open_path::classify_open_path_for(&path, crate::open_path::OpenOrigin::UserChosen).map_err(|_| NOT_A_FILE.to_owned())?;
        let name = path.file_name().map(|name| name.to_string_lossy()).ok_or(NOT_A_FILE)?;
        if name.ends_with(['.', ' ']) { return Err(NOT_A_FILE.into()); }
        let confirmed = existing(&path)?;
        Ok(Self { path, confirmed })
    }
}

/// `path` with links and short names resolved, for a file that may no longer exist.
fn place(path: &Path) -> Option<String> {
    let resolved = std::fs::canonicalize(path).ok().or_else(|| Some(std::fs::canonicalize(path.parent()?).ok()?.join(path.file_name()?)))?;
    Some(resolved.to_string_lossy().to_lowercase())
}

fn is_open(target: &Target, open: &[PathBuf]) -> bool {
    let wanted = place(&target.path);
    let name = |path: &Path| path.file_name().map(|name| name.to_string_lossy().to_lowercase());
    // When either folder cannot be resolved, such as on a drive that has gone, the same file name is enough to refuse.
    let same_place = |path: &Path| match (&wanted, place(path)) { (Some(wanted), Some(open)) => *wanted == open, _ => name(path) == name(&target.path) };
    open.iter().any(|path| same_place(path) || (target.confirmed.is_some() && identity(path, 0).ok() == target.confirmed))
}

const ZONE_MARK: &[u8] = b"[ZoneTransfer]\r\nZoneId=3\r\n";
const FILE_NAMED_STREAMS: u32 = 0x0004_0000;

fn zone_stream(path: &Path) -> PathBuf { let mut stream = path.as_os_str().to_owned(); stream.push(":Zone.Identifier"); stream.into() }
fn is_marked(path: &Path) -> bool { std::fs::read(zone_stream(path)).is_ok_and(|bytes| bytes == ZONE_MARK) }

fn has_named_streams(file: &File) -> Option<bool> {
    let mut flags = 0u32;
    unsafe { GetVolumeInformationByHandleW(HANDLE(file.as_raw_handle()), None, None, None, Some(&mut flags), None) }.ok()?;
    Some(flags & FILE_NAMED_STREAMS != 0)
}

/// The outcome when the mark could not be written: only a volume known not to hold it lets the save go on.
fn unmarked(named_streams: Option<bool>) -> Result<bool, String> {
    if named_streams == Some(false) { Ok(false) } else { Err("Windows could not mark the file as coming from the internet. Nothing was saved.".into()) }
}

/// Marks the file as coming from the internet. `Ok(false)` when the volume cannot hold the mark.
fn mark(file: &File, path: &Path) -> Result<bool, String> {
    let written = std::fs::write(zone_stream(path), ZONE_MARK);
    if written.is_ok() && is_marked(path) { return Ok(true); }
    unmarked(has_named_streams(file))
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentReceipt {
    pub file_name: String,
    pub bytes: u64,
    /// Whether the saved file carries the Mark of the Web.
    pub marked: bool,
    /// The size the PDF claimed, when it was wrong.
    pub stated_bytes: Option<u64>,
}

/// Writes the attachment to `target`. `open` holds the path of every PDF open in the app.
pub fn save(attachment: Attachment, target: Target, open: &[PathBuf]) -> Result<AttachmentReceipt, String> { save_with(attachment, target, open, MAX_SAVE_BYTES, mark) }

fn save_with(attachment: Attachment, target: Target, open: &[PathBuf], limit: u64, mark: impl FnOnce(&File, &Path) -> Result<bool, String>) -> Result<AttachmentReceipt, String> {
    if is_open(&target, open) { return Err(IS_OPEN.into()); }
    let failed = |error: io::Error| format!("The attachment could not be saved there: {error}. Nothing was saved.");
    let parent = target.path.parent().ok_or(NOT_A_FILE)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(failed)?;
    let bytes = decode(attachment.content, &attachment.filters, limit, &mut temporary)?;
    let marked = mark(temporary.as_file(), temporary.path())?;
    temporary.as_file().sync_all().map_err(failed)?;
    match (target.confirmed, existing(&target.path)?) {
        (_, None) => temporary.persist_noclobber(&target.path).map_err(|error| if error.error.kind() == io::ErrorKind::AlreadyExists { CHANGED.into() } else { failed(error.error) })?,
        (Some(confirmed), Some(now)) if confirmed == now => temporary.persist(&target.path).map_err(|error| failed(error.error))?,
        _ => return Err(CHANGED.into()),
    };
    Ok(AttachmentReceipt {
        file_name: target.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        bytes,
        marked: marked && is_marked(&target.path),
        stated_bytes: attachment.stated.filter(|stated| *stated != bytes),
    })
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
