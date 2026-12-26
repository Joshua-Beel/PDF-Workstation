//! Checks a finished searchable copy against the bytes it was built on: the base is still its beginning, and every
//! byte after it belongs to an allowed object, the cross-reference section or the trailer (SM7 K17, K21 to K23).
//! The added part is read here by its own small reader, which shares no code with the writer.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat};

use crate::editor::inherited_at;
use crate::searchable_layer::PageWords;

pub(crate) const BASE_CHANGED: &str = "The searchable copy does not begin with the document it was made from. Nothing was saved.";
pub(crate) const NOT_EXPECTED: &str = "The searchable copy holds something other than the added text. Nothing was saved.";
const MAX_DEPTH: usize = 128;
/// The most one added content stream or font object may decode to.
const MAX_DECODED: usize = 64 * 1024 * 1024;

type Checked<T> = Result<T, String>;
fn refused<T>() -> Checked<T> { Err(NOT_EXPECTED.into()) }

/// Check 1: the first bytes are the ones `export` returned, by their hash and length.
pub(crate) fn begins_with_base(output: &[u8], length: usize, hash: &[u8; 32]) -> Checked<()> {
    match output.get(..length) {
        Some(start) if output.len() > length && &crate::searchable_append::sha256(start) == hash => Ok(()),
        _ => Err(BASE_CHANGED.into()),
    }
}

struct Reader<'a> { data: &'a [u8], at: usize }

fn white(byte: u8) -> bool { matches!(byte, 0 | 9 | 10 | 12 | 13 | 32) }
fn regular(byte: u8) -> bool { !white(byte) && !b"()<>[]{}/%".contains(&byte) }
fn hex(byte: u8) -> Checked<u8> { (byte as char).to_digit(16).map_or_else(refused, |digit| Ok(digit as u8)) }

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a [u8] { &self.data[self.at..] }
    fn take(&mut self, text: &[u8]) -> bool { let found = self.rest().starts_with(text); if found { self.at += text.len(); } found }
    fn expect(&mut self, text: &[u8]) -> Checked<()> { if self.take(text) { Ok(()) } else { refused() } }
    fn next(&mut self) -> Checked<u8> { let byte = *self.data.get(self.at).ok_or(NOT_EXPECTED)?; self.at += 1; Ok(byte) }
    fn skip(&mut self) { while self.rest().first().is_some_and(|byte| white(*byte)) { self.at += 1; } }
    fn word(&mut self) -> &'a [u8] {
        let start = self.at;
        while self.rest().first().is_some_and(|byte| regular(*byte)) { self.at += 1; }
        &self.data[start..self.at]
    }
    fn number_text(&mut self) -> Checked<&'a str> {
        let word = self.word();
        std::str::from_utf8(word).ok().filter(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit() || b"+-.".contains(&byte))).map_or_else(refused, Ok)
    }
    fn unsigned<T: std::str::FromStr>(&mut self) -> Checked<T> { self.number_text()?.parse().or_else(|_| refused()) }

    fn name(&mut self) -> Checked<Vec<u8>> {
        self.expect(b"/")?;
        let mut word = self.word().iter().copied();
        let mut name = Vec::new();
        while let Some(byte) = word.next() {
            if byte == b'#' {
                let (Some(high), Some(low)) = (word.next(), word.next()) else { return refused() };
                name.push(hex(high)? * 16 + hex(low)?);
            } else { name.push(byte); }
        }
        Ok(name)
    }

    fn literal(&mut self) -> Checked<Vec<u8>> {
        self.expect(b"(")?;
        let (mut text, mut open) = (Vec::new(), 0_usize);
        loop {
            match self.next()? {
                b'\\' => match self.next()? {
                    b'n' => text.push(b'\n'), b'r' => text.push(b'\r'), b't' => text.push(b'\t'), b'b' => text.push(8), b'f' => text.push(12),
                    byte @ (b'(' | b')' | b'\\') => text.push(byte),
                    _ => return refused(),
                },
                b'(' => { open += 1; text.push(b'('); }
                b')' if open == 0 => return Ok(text),
                b')' => { open -= 1; text.push(b')'); }
                byte => text.push(byte),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Checked<Object> {
        if depth > MAX_DEPTH { return refused(); }
        self.skip();
        match self.rest() {
            [b'<', b'<', ..] => Ok(Object::Dictionary(self.dictionary(depth)?)),
            [b'<', ..] => {
                self.at += 1;
                let mut text = Vec::new();
                loop {
                    let high = self.next()?;
                    if high == b'>' { return Ok(Object::String(text, StringFormat::Hexadecimal)); }
                    let low = self.next()?;
                    text.push(hex(high)? * 16 + hex(low)?);
                }
            }
            [b'(', ..] => Ok(Object::String(self.literal()?, StringFormat::Literal)),
            [b'/', ..] => Ok(Object::Name(self.name()?)),
            [b'[', ..] => {
                self.at += 1;
                let mut values = Vec::new();
                loop {
                    self.skip();
                    if self.take(b"]") { return Ok(Object::Array(values)); }
                    values.push(self.value(depth + 1)?);
                }
            }
            [b't' | b'f' | b'n', ..] => match self.word() {
                b"true" => Ok(Object::Boolean(true)),
                b"false" => Ok(Object::Boolean(false)),
                b"null" => Ok(Object::Null),
                _ => refused(),
            },
            _ => {
                let text = self.number_text()?;
                let Ok(integer) = text.parse::<i64>() else { return text.parse::<f32>().map(Object::Real).or_else(|_| refused()) };
                // `number generation R` is a reference.
                let after = self.at;
                if let Ok(number) = u32::try_from(integer) {
                    self.skip();
                    if let Ok(generation) = self.unsigned::<u16>() {
                        self.skip();
                        if self.word() == b"R" { return Ok(Object::Reference((number, generation))); }
                    }
                }
                self.at = after;
                Ok(Object::Integer(integer))
            }
        }
    }

    fn dictionary(&mut self, depth: usize) -> Checked<Dictionary> {
        self.expect(b"<<")?;
        let mut dictionary = Dictionary::new();
        loop {
            self.skip();
            if self.take(b">>") { return Ok(dictionary); }
            let key = self.name()?;
            if dictionary.has(&key) { return refused(); }
            let value = self.value(depth + 1)?;
            dictionary.set(key, value);
        }
    }

    /// `number generation obj ... endobj`, exactly from here to the start of what follows.
    fn object(&mut self) -> Checked<(ObjectId, Object)> {
        let number = self.unsigned()?;
        self.expect(b" ")?;
        let generation = self.unsigned()?;
        self.expect(b" obj\n")?;
        let mut object = self.value(0)?;
        if self.take(b"stream\n") {
            let Object::Dictionary(dictionary) = object else { return refused() };
            let length = dictionary.get(b"Length").ok().and_then(|value| value.as_i64().ok()).and_then(|value| usize::try_from(value).ok()).ok_or(NOT_EXPECTED)?;
            let content = self.rest().get(..length).ok_or(NOT_EXPECTED)?.to_vec();
            self.at += length;
            self.expect(b"\nendstream")?;
            object = Object::Stream(Stream::new(dictionary.clone(), content).with_compression(false));
            // `Stream::new` sets /Length itself; keep the dictionary as written.
            if let Object::Stream(stream) = &mut object { stream.dict = dictionary; }
        }
        self.take(b" ");
        self.expect(b"\nendobj\n")?;
        Ok(((number, generation), object))
    }
}

/// The objects of an added part, after every byte of it has been accounted for.
struct Update {
    objects: BTreeMap<u32, (u16, Object)>,
    trailer: Dictionary,
    /// The number of the cross-reference stream, when the table is one.
    table_number: Option<u32>,
}

/// The offset the base's own last `startxref` gives.
fn last_startxref(base: &[u8]) -> Checked<usize> {
    let at = base.windows(9).rposition(|window| window == b"startxref").ok_or(NOT_EXPECTED)?;
    let mut reader = Reader { data: base, at: at + 9 };
    reader.skip();
    reader.unsigned()
}

fn read_update(output: &[u8], base: &[u8]) -> Checked<Update> {
    let mut reader = Reader { data: output, at: base.len() };
    if base.last() != Some(&b'\n') { reader.expect(b"\n")?; }
    let stream_table = !base.get(last_startxref(base)?..).ok_or(NOT_EXPECTED)?.starts_with(b"xref");
    let mut objects = BTreeMap::new();
    let mut offsets = BTreeMap::new();
    let mut table: Option<(usize, Dictionary)> = None;
    let mut table_number = None;
    while table.is_none() {
        let start = reader.at;
        if reader.take(b"xref\n") {
            if stream_table { return refused(); }
            let mut listed = BTreeMap::new();
            while !reader.take(b"trailer\n") {
                let first: u32 = reader.unsigned()?;
                reader.expect(b" ")?;
                let count: u32 = reader.unsigned()?;
                reader.expect(b"\n")?;
                if count == 0 || count as usize > reader.rest().len() / 20 { return refused(); }
                for number in first..first.checked_add(count).ok_or(NOT_EXPECTED)? {
                    let offset: usize = reader.unsigned()?;
                    reader.expect(b" ")?;
                    let generation: u16 = reader.unsigned()?;
                    reader.expect(b" ")?;
                    if reader.take(b"n \n") {
                        if listed.insert(number, (offset, generation)).is_some() { return refused(); }
                    } else {
                        reader.expect(b"f \n")?;
                        // Only the list head may be free: nothing of the base is deleted.
                        if number != 0 || offset != 0 || generation != 65_535 { return refused(); }
                    }
                }
            }
            if listed != offsets { return refused(); }
            let trailer = reader.dictionary(0)?;
            table = Some((start, trailer));
        } else {
            let (id, object) = reader.object()?;
            if offsets.insert(id.0, (start, id.1)).is_some() { return refused(); }
            let cross_reference = stream_table && matches!(&object, Object::Stream(stream) if stream.dict.get(b"Type").ok().and_then(|value| value.as_name().ok()) == Some(b"XRef".as_slice()));
            if cross_reference {
                let Object::Stream(stream) = object else { return refused() };
                check_stream_table(&stream, &offsets)?;
                table_number = Some(id.0);
                table = Some((start, stream.dict));
            } else {
                objects.insert(id.0, (id.1, object));
            }
        }
    }
    let (start, trailer) = table.ok_or(NOT_EXPECTED)?;
    reader.expect(b"\nstartxref\n")?;
    if reader.unsigned::<usize>()? != start { return refused(); }
    reader.expect(b"\n%%EOF")?;
    if reader.at != output.len() { return refused(); }
    Ok(Update { objects, trailer, table_number })
}

/// The entries of a `[1 4 2]` cross-reference stream are exactly the objects read, its own included.
fn check_stream_table(stream: &Stream, offsets: &BTreeMap<u32, (usize, u16)>) -> Checked<()> {
    let numbers = |key: &[u8]| -> Checked<Vec<i64>> { stream.dict.get(key).ok().and_then(|value| value.as_array().ok()).ok_or(NOT_EXPECTED)?.iter().map(|value| value.as_i64().or_else(|_| refused())).collect() };
    if numbers(b"W")? != [1, 4, 2] || stream.dict.has(b"Filter") || stream.dict.has(b"DecodeParms") { return refused(); }
    let mut entries = stream.content.chunks_exact(7);
    let mut listed = BTreeMap::new();
    for section in numbers(b"Index")?.chunks(2) {
        let &[first, count] = section else { return refused() };
        for number in first..first.saturating_add(count) {
            let entry = entries.next().ok_or(NOT_EXPECTED)?;
            if entry[0] != 1 { return refused(); }
            let offset = u32::from_be_bytes([entry[1], entry[2], entry[3], entry[4]]) as usize;
            let number = u32::try_from(number).or_else(|_| refused())?;
            if listed.insert(number, (offset, u16::from_be_bytes([entry[5], entry[6]]))).is_some() { return refused(); }
        }
    }
    if entries.next().is_some() || !entries.remainder().is_empty() || &listed != offsets { return refused(); }
    Ok(())
}

/// Equal as PDF values: an integer equals the real of the same value, and a string's notation does not count.
fn same(a: &Object, b: &Object) -> bool {
    match (a, b) {
        (Object::Integer(x), Object::Real(y)) | (Object::Real(y), Object::Integer(x)) => *x as f32 == *y,
        (Object::String(x, _), Object::String(y, _)) => x == y,
        (Object::Array(x), Object::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y)),
        (Object::Dictionary(x), Object::Dictionary(y)) => same_dictionary(x, y),
        _ => a == b,
    }
}

fn same_dictionary(a: &Dictionary, b: &Dictionary) -> bool {
    a.len() == b.len() && a.iter().all(|(key, value)| b.get(key).is_ok_and(|other| same(value, other)))
}

fn decoded(stream: &Stream) -> Checked<Vec<u8>> {
    let mut keys: Vec<&[u8]> = stream.dict.iter().map(|(key, _)| key.as_slice()).filter(|key| *key != b"Length").collect();
    if keys.is_empty() { return Ok(stream.content.clone()); }
    if keys.pop() != Some(b"Filter") || !keys.is_empty() || stream.dict.get(b"Filter").ok().and_then(|value| value.as_name().ok()) != Some(b"FlateDecode".as_slice()) { return refused(); }
    let mut data = Vec::new();
    let mut decoder = flate2::read::ZlibDecoder::new(stream.content.as_slice());
    decoder.by_ref().take(MAX_DECODED as u64 + 1).read_to_end(&mut data).or_else(|_| refused())?;
    if data.len() > MAX_DECODED || decoder.total_in() != stream.content.len() as u64 { return refused(); }
    Ok(data)
}

/// K23: `q`, six numbers `cm`, then one text object of invisible text in the added font, then `Q`.
fn only_invisible_text(content: &[u8], font: &[u8]) -> Checked<()> {
    let mut reader = Reader { data: content, at: 0 };
    let operator = |reader: &mut Reader, name: &[u8]| -> Checked<()> { reader.skip(); if reader.word() == name { Ok(()) } else { refused() } };
    let numbers = |reader: &mut Reader, count: usize| -> Checked<()> {
        for _ in 0..count { reader.skip(); if !reader.number_text()?.parse::<f32>().is_ok_and(f32::is_finite) { return refused(); } }
        Ok(())
    };
    operator(&mut reader, b"q")?;
    numbers(&mut reader, 6)?;
    operator(&mut reader, b"cm")?;
    operator(&mut reader, b"BT")?;
    reader.skip();
    if reader.name()? != font { return refused(); }
    reader.skip();
    if reader.word() != b"1" { return refused(); }
    operator(&mut reader, b"Tf")?;
    reader.skip();
    if reader.word() != b"3" { return refused(); }
    operator(&mut reader, b"Tr")?;
    loop {
        reader.skip();
        if reader.take(b"ET") { break; }
        numbers(&mut reader, 6)?;
        operator(&mut reader, b"Tm")?;
        reader.skip();
        reader.expect(b"<")?;
        let codes = reader.word();
        if codes.is_empty() || codes.len() % 4 != 0 || !codes.iter().all(u8::is_ascii_hexdigit) { return refused(); }
        reader.expect(b">")?;
        operator(&mut reader, b"Tj")?;
    }
    operator(&mut reader, b"Q")?;
    reader.skip();
    if reader.at == content.len() { Ok(()) } else { refused() }
}

/// The added objects that have been accounted for by a rule.
struct Claimed<'a> { update: &'a Update, seen: HashSet<u32> }

impl<'a> Claimed<'a> {
    fn get(&mut self, value: &Object) -> Checked<(ObjectId, &'a Object)> {
        let Ok((number, generation)) = value.as_reference() else { return refused() };
        match self.update.objects.get(&number) {
            Some((found, object)) if *found == generation => { self.seen.insert(number); Ok(((number, generation), object)) }
            _ => refused(),
        }
    }

    /// `actual`, an added object graph, equals `expected` of the scratch document.
    fn font(&mut self, scratch: &Document, expected: &Object, actual: &Object, depth: usize) -> Checked<()> {
        if depth > 16 { return refused(); }
        match (expected, actual) {
            (Object::Reference(id), _) => {
                let expected = scratch.get_object(*id).or_else(|_| refused())?;
                let (_, actual) = self.get(actual)?;
                self.font(scratch, expected, actual, depth + 1)
            }
            (Object::Array(x), Object::Array(y)) if x.len() == y.len() => x.iter().zip(y).try_for_each(|(x, y)| self.font(scratch, x, y, depth + 1)),
            (Object::Dictionary(x), Object::Dictionary(y)) if x.len() == y.len() => x.iter().try_for_each(|(key, x)| self.font(scratch, x, y.get(key).or_else(|_| refused())?, depth + 1)),
            (Object::Stream(x), Object::Stream(y)) => if x.content == y.content { self.font(scratch, &Object::Dictionary(x.dict.clone()), &Object::Dictionary(y.dict.clone()), depth + 1) } else { refused() },
            (Object::Array(_) | Object::Dictionary(_), _) => refused(),
            _ => if same(expected, actual) { Ok(()) } else { refused() },
        }
    }
}

/// The page's content streams in the base, one reference each.
fn base_contents(document: &Document, page: &Dictionary) -> Checked<Vec<Object>> {
    crate::fill_content::content_parts(document, page).map(|parts| parts.into_iter().map(Object::Reference).collect()).or_else(|_| refused())
}

/// The dictionary a value is, borrowed; `None` when there is none.
fn dictionary_in_ref<'a>(document: &'a Document, value: Option<&'a Object>) -> Checked<Option<&'a Dictionary>> {
    let Some(value) = value else { return Ok(None) };
    match document.dereference(value).or_else(|_| refused())?.1 {
        Object::Null => Ok(None),
        Object::Dictionary(dictionary) => Ok(Some(dictionary)),
        _ => refused(),
    }
}

/// Check 2. `words` are those of the pages that were given text; `base` and `document` are the same file.
pub(crate) fn only_text_was_added(output: &[u8], base: &[u8], document: &Document, words: &[PageWords]) -> Checked<()> {
    let update = read_update(output, base)?;
    let pages: Vec<ObjectId> = document.get_pages().into_values().collect();

    // The trailer names the same document, follows the base's table and counts its objects.
    for (key, value) in update.trailer.iter() {
        let fine = match key.as_slice() {
            b"Root" | b"Info" | b"ID" => document.trailer.get(key).is_ok_and(|old| same(old, value)),
            b"Prev" => value.as_i64().ok() == Some(last_startxref(base)? as i64),
            b"Size" => true,
            // What only a cross-reference stream has. `W` and `Index` are read with its entries.
            b"Type" => update.table_number.is_some() && value.as_name().ok() == Some(b"XRef".as_slice()),
            b"W" | b"Index" => update.table_number.is_some(),
            b"Length" => update.table_number.is_some() && value.as_i64().is_ok(),
            _ => false,
        };
        if !fine { return refused(); }
    }
    if [b"Root".as_slice(), b"Info", b"ID"].iter().any(|key| document.trailer.has(key) != update.trailer.has(key)) || !update.trailer.has(b"Prev") { return refused(); }

    // No new number is one the base has or names.
    let mut highest = 0;
    for (number, _) in document.objects.keys() { highest = highest.max(*number); }
    let mut named = HashSet::new();
    crate::object_numbers::for_each_reference(document, &mut |number| { named.insert(number); });
    let page_numbers: HashSet<u32> = words.iter().map(|entry| pages.get(entry.page).map(|id| id.0).ok_or_else(|| NOT_EXPECTED.to_owned())).collect::<Checked<_>>()?;
    // Loaded objects, and every number the base's table lists as in use (its cross-reference stream among them).
    let listed_in_use = document.reference_table.entries.iter().filter(|(_, entry)| matches!(entry, lopdf::xref::XrefEntry::Normal { .. } | lopdf::xref::XrefEntry::Compressed { .. })).map(|(number, _)| *number);
    let existing: HashSet<u32> = document.objects.keys().map(|id| id.0).chain(listed_in_use).collect();
    let taken = |number: &u32| existing.contains(number) || named.contains(number);
    if update.objects.keys().any(|number| !page_numbers.contains(number) && taken(number)) { return refused(); }
    if update.table_number.is_some_and(|number| taken(&number)) { return refused(); }
    let listed = document.trailer.get(b"Size").ok().and_then(|size| size.as_i64().ok()).unwrap_or(0);
    let own = update.trailer.get(b"Index").ok().and_then(|value| value.as_array().ok()).and_then(|index| Some(index.get(index.len().checked_sub(2)?)?.as_i64().ok()? + index.last()?.as_i64().ok()? - 1)).unwrap_or(0);
    let expected_size = listed.max(i64::from(highest.max(update.objects.keys().next_back().copied().unwrap_or(0))) + 1).max(own + 1);
    if update.trailer.get(b"Size").ok().and_then(|size| size.as_i64().ok()) != Some(expected_size) { return refused(); }

    // The font, rebuilt from the words.
    let characters = crate::searchable_pdf::CharacterIds::from_pages(words.iter().map(|entry| entry.words.as_slice()))?;
    let mut scratch = Document::with_version("1.7");
    let scratch_font = crate::searchable_pdf::add_invisible_font(&mut scratch, &characters)?;

    let mut claimed = Claimed { update: &update, seen: HashSet::new() };
    // A new resources object already compared, with the resources of the base it was compared with.
    let mut compared: HashSet<(u32, *const Object)> = HashSet::new();
    let mut font: Option<ObjectId> = None;
    for entry in words {
        let id = pages[entry.page];
        let old = document.get_dictionary(id).or_else(|_| refused())?;
        let (_, new) = claimed.get(&Object::Reference(id))?;
        let Object::Dictionary(new) = new else { return refused() };
        // The page is the base's page, but for /Contents and /Resources.
        let kept = |dictionary: &Dictionary| { let mut copy = dictionary.clone(); copy.remove(b"Contents"); copy.remove(b"Resources"); copy };
        if !same_dictionary(&kept(old), &kept(new)) { return refused(); }

        let contents = new.get(b"Contents").ok().and_then(|value| value.as_array().ok()).ok_or(NOT_EXPECTED)?;
        let originals = base_contents(document, old)?;
        if contents.len() != originals.len() + 1 || contents[1..] != originals[..] { return refused(); }

        let resources = new.get(b"Resources").or_else(|_| refused())?;
        let (resources_id, resources) = claimed.get(resources)?;
        let Object::Dictionary(resources) = resources else { return refused() };
        let inherited = inherited_at(document, id, b"Resources").or_else(|_| refused())?.map(|(_, value)| value);
        let source = inherited.map(|value| document.dereference(value).map(|(_, value)| value)).transpose().or_else(|_| refused())?;
        let pair = (resources_id.0, source.map_or(std::ptr::null(), std::ptr::from_ref));
        let new_fonts = resources.get(b"Font").ok().and_then(|value| value.as_dict().ok()).ok_or(NOT_EXPECTED)?;
        // The name this page's text must use: the one font the base's resources do not have.
        let old_font_value = dictionary_in_ref(document, source)?.and_then(|resources| resources.get(b"Font").ok());
        let old_fonts = dictionary_in_ref(document, old_font_value)?;
        let added: Vec<(&Vec<u8>, &Object)> = new_fonts.iter().filter(|(name, _)| !old_fonts.is_some_and(|fonts| fonts.has(name))).collect();
        let &[(name, reference)] = added.as_slice() else { return refused() };
        if compared.insert(pair) {
            let mut expected = dictionary_in_ref(document, source)?.cloned().unwrap_or_default();
            let mut fonts = old_fonts.cloned().unwrap_or_default();
            fonts.set(name.clone(), reference.clone());
            expected.set("Font", fonts);
            if !same_dictionary(&expected, resources) { return refused(); }
        }

        // One font for the whole copy.
        let reference_id = reference.as_reference().or_else(|_| refused())?;
        match font {
            Some(font) => if font != reference_id { return refused(); },
            None => { claimed.font(&scratch, &Object::Reference(scratch_font), reference, 0)?; font = Some(reference_id); }
        }

        // Its number is new: it is no page of the base, so the rule on new numbers covers it.
        let (_, content) = claimed.get(&contents[0])?;
        let Object::Stream(content) = content else { return refused() };
        only_invisible_text(&decoded(content)?, name)?;
    }
    // Nothing else: no action, script, annotation or catalog can ride along.
    if claimed.seen.len() != update.objects.len() { return refused(); }
    Ok(())
}
