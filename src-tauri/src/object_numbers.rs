//! The one rule for numbering new objects in a copy of an existing PDF, and the one way to serialize that copy.
//!
//! lopdf numbers a new object `max_id + 1`, and `max_id` counts only objects and cross-reference entries that exist.
//! A reference to a missing object is legal and means null (ISO 32000-1 7.3.10), and must still mean null in a copy.
//! lopdf's writer also takes a number of its own for the cross-reference stream it adds.
//!
//! Every writer that starts from a source therefore calls `reserve` once, straight after loading and before anything
//! allocates, and serializes with `save`:
//! - numbers are compared without their generation, over the trailer and every loaded object;
//! - new numbers follow the highest number in use, exactly as lopdf would choose them, unless less than `TAIL_ROOM`
//!   is left below `CEILING`; then they come from the largest free range, so one stray high reference blocks nothing;
//! - `save` refuses numbers that did not fit, and objects above `CEILING`, before lopdf's writer runs.
//!
//! `CEILING` is 8,388,607: ISO 32000-1 Annex C, table C.1 ("Indirect object", the maximum number of indirect objects
//! in a PDF file). The bundled PDFium (chromium/7881) accepts more, `CPDF_Parser::kMaxObjectNumber` = 24 * 1024 * 1024.
//! lopdf 0.45 sets no ceiling of its own when writing.
//!
//! Writers that build a new document (raster redaction, searchable OCR, image PDFs) copy no source object, so neither
//! the numbering nor the ceiling applies to them.

use lopdf::{xref::XrefType, Document, Object};

pub(crate) const CEILING: u32 = 8_388_607;
/// New numbers follow the highest one in use while at least this many are left; it is the open-time object limit.
const TAIL_ROOM: u32 = 1_000_000;

pub(crate) const TOO_HIGH: &str = "This PDF has an object number above 8,388,607, the limit in the PDF standard, so a copy cannot be saved safely. Nothing was written.";
pub(crate) const NO_ROOM: &str = "This PDF has no room left for the object numbers this copy needs. Nothing was written.";

/// The numbers up to `CEILING` that an object has or a reference names, one bit each (1 MiB, whatever the file).
pub(crate) struct UsedNumbers(Vec<u64>);

impl UsedNumbers {
    pub(crate) fn new() -> Self { Self(vec![0; CEILING as usize / 64 + 1]) }
    /// Numbers above the ceiling are never given out, so they need no record.
    pub(crate) fn insert(&mut self, number: u32) { if number <= CEILING { self.0[number as usize / 64] |= 1 << (number % 64); } }
    fn contains(&self, number: u32) -> bool { self.0[number as usize / 64] & (1 << (number % 64)) != 0 }
    fn highest(&self) -> u32 { self.0.iter().rposition(|word| *word != 0).map_or(0, |index| index as u32 * 64 + 63 - self.0[index].leading_zeros()) }
    /// The first and last number of the longest free range; the lowest one when several are as long.
    pub(crate) fn largest_gap(&self) -> Option<(u32, u32)> {
        let (mut best, mut start): (Option<(u32, u32)>, u32) = (None, 1);
        for number in 1..=CEILING + 1 {
            if number <= CEILING && !self.contains(number) { continue; }
            if number > start && best.is_none_or(|(first, last)| number - start > last - first + 1) { best = Some((start, number - 1)); }
            start = number + 1;
        }
        best
    }
}

/// What `reserve` found: the numbers in use, and the last number the new objects may take.
pub(crate) struct ObjectNumbers { used: UsedNumbers, last: u32 }

impl ObjectNumbers {
    /// Whether the numbers handed out so far fit (`save` checks this for a whole-file write).
    pub(crate) fn check(&self, document: &Document) -> Result<(), String> { if document.max_id > self.last { Err(NO_ROOM.into()) } else { Ok(()) } }
    /// The first number above `number` that the source neither uses nor refers to.
    pub(crate) fn free_after(&self, number: u32) -> Result<u32, String> { (number.saturating_add(1)..=CEILING).find(|next| !self.used.contains(*next)).ok_or_else(|| NO_ROOM.into()) }

    pub(crate) fn choose(document: &mut Document, used: UsedNumbers) -> Self {
        let highest = used.highest().max(if document.max_id <= CEILING { document.max_id } else { 0 });
        let (before, last) = if CEILING - highest >= TAIL_ROOM { (highest, CEILING) } else { used.largest_gap().map_or((CEILING, CEILING), |(first, last)| (first - 1, last)) };
        document.max_id = before;
        Self { used, last }
    }
}

/// Calls `visit` with the number of every reference in the trailer and the loaded objects. Linear, no allocation.
pub(crate) fn for_each_reference(document: &Document, visit: &mut impl FnMut(u32)) {
    fn walk(value: &Object, visit: &mut impl FnMut(u32)) {
        match value {
            Object::Reference((number, _)) => visit(*number),
            Object::Array(values) => for value in values { walk(value, visit); },
            Object::Dictionary(dict) => for (_, value) in dict { walk(value, visit); },
            Object::Stream(stream) => for (_, value) in &stream.dict { walk(value, visit); },
            _ => {}
        }
    }
    for (_, value) in &document.trailer { walk(value, visit); }
    for value in document.objects.values() { walk(value, visit); }
}

/// Points lopdf's counter at numbers nothing in the source uses or refers to. Call it once, before any object is added.
pub(crate) fn reserve(document: &mut Document) -> ObjectNumbers {
    let mut used = UsedNumbers::new();
    for (number, _) in document.objects.keys() { used.insert(*number); }
    for_each_reference(document, &mut |number| used.insert(number));
    ObjectNumbers::choose(document, used)
}

/// Serializes a document numbered by `reserve`, or refuses it before anything is written.
pub(crate) fn save(document: &mut Document, numbers: &ObjectNumbers) -> Result<Vec<u8>, String> {
    settle(document, numbers)?;
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).map_err(|error| error.to_string())?;
    Ok(bytes)
}

fn settle(document: &mut Document, numbers: &ObjectNumbers) -> Result<(), String> {
    let highest = document.objects.keys().next_back().map_or(0, |(number, _)| *number);
    if document.max_id > numbers.last { return Err(NO_ROOM.into()); }
    if highest > CEILING { return Err(TOO_HIGH.into()); }
    // lopdf writes `/Size` from `max_id`, which is below the highest object when the new ones came from a gap.
    document.max_id = document.max_id.max(highest);
    if matches!(document.reference_table.cross_reference_type, XrefType::CrossReferenceStream) {
        // lopdf numbers the cross-reference stream it adds `max_id + 1`.
        document.max_id = (document.max_id + 1..=CEILING).find(|number| !numbers.used.contains(*number)).ok_or(NO_ROOM)? - 1;
    }
    Ok(())
}
