//! The one answer to "is this file signed or certified". Every edit path asks it before changing a file, because
//! a rewrite breaks a signature.
//!
//! Known limit: when a dictionary names a key twice the parser keeps the last one, so what the first one held is not
//! seen here.

use lopdf::{Dictionary, Document, Object};
use std::collections::HashMap;

/// The most references followed and field links looked at for one file. A file of a million objects that each have a
/// parent stays below it. A file that needs more counts as signed, since nothing can be said about it.
const MAX_WORK: usize = 8_000_000;

/// Whether the file holds a digital signature, a time stamp, a certification or usage rights, wherever its
/// dictionaries are written: as objects of their own, directly inside other dictionaries, arrays and streams, or as
/// a field value taken from a parent field. A signature field nobody has signed does not count, nor does the
/// `/SigFlags` bit that only says such a field exists. A signature value or field type that cannot be read counts as
/// signed.
pub(crate) fn is_signed(document: &Document) -> bool {
    #[cfg(test)]
    tests::CHECKS.with(|checks| checks.set(checks.get() + 1));
    let mut work = Work { used: 0, limit: MAX_WORK };
    examine(document, &mut work).unwrap_or(true)
}

/// Counts the work done. `None` from anything that takes it means the limit was passed.
struct Work { used: usize, limit: usize }
impl Work {
    fn spend(&mut self, amount: usize) -> Option<()> { self.used = self.used.saturating_add(amount); (self.used <= self.limit).then_some(()) }
}

fn examine(document: &Document, work: &mut Work) -> Option<bool> {
    if document.catalog().is_ok_and(|catalog| catalog.has(b"Perms")) { return Some(true); }
    let mut dictionaries: Vec<&Dictionary> = Vec::new();
    let mut signature_fields = false;
    // An explicit stack: nested values can be deep, and every object is a root of its own, so no reference is
    // followed and each value is seen once.
    let mut stack: Vec<&Object> = document.objects.values().chain(document.trailer.iter().map(|(_, value)| value)).collect();
    while let Some(value) = stack.pop() {
        let dictionary = match value {
            Object::Array(values) => { stack.extend(values); continue; }
            Object::Dictionary(dictionary) => dictionary,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        if says_signed(document, dictionary, work)? { return Some(true); }
        signature_fields |= field_type(document, dictionary, work)? == Some(true);
        dictionaries.push(dictionary);
        stack.extend(dictionary.iter().map(|(_, value)| value));
    }
    if signature_fields { signed_field(document, &dictionaries, work) } else { Some(false) }
}

/// Whether one dictionary, on its own, shows that the file is signed.
fn says_signed(document: &Document, dictionary: &Dictionary, work: &mut Work) -> Option<bool> {
    if dictionary.has(b"ByteRange") { return Some(true); }
    // The entries of a permissions dictionary. A font or image may have one of these names too, hence the look inside.
    for key in [b"DocMDP".as_slice(), b"UR", b"UR3"] {
        if matches!(resolved(document, dictionary, key, work)?, Value::Found(Object::Dictionary(value)) if value.has(b"Filter") && value.has(b"Contents")) { return Some(true); }
    }
    if matches!(name(document, dictionary, b"Type", work)?, Some(b"Sig" | b"DocTimeStamp")) { return Some(true); }
    if matches!(name(document, dictionary, b"TransformMethod", work)?, Some(b"DocMDP" | b"UR" | b"UR3" | b"FieldMDP")) { return Some(true); }
    // Bit 2 says the file may only be appended to; bit 1 only says that a signature field exists.
    Some(match resolved(document, dictionary, b"SigFlags", work)? { Value::Missing => false, Value::Unreadable => true, Value::Found(flags) => flags.as_i64().map_or(true, |flags| flags & 2 != 0) })
}

/// Whether any field of type `/Sig` has a value, with the type and the value each written on the field or on any
/// field above it. The tree is followed through both `/Parent` and `/Kids`, since a damaged file may have only one.
///
/// Many fields may name one `/Kids` array, so an array is a node of its own between the fields and their children
/// and is read once. The links are then never more than the file has entries.
fn signed_field(document: &Document, dictionaries: &[&Dictionary], work: &mut Work) -> Option<bool> {
    let fields = dictionaries.len();
    let by_address: HashMap<*const Dictionary, usize> = dictionaries.iter().enumerate().map(|(index, dictionary)| (std::ptr::from_ref(*dictionary), index)).collect();
    let find = |value: &Object, work: &mut Work| -> Option<Option<usize>> {
        Some(match follow(document, value, work)? {
            Value::Found(Object::Dictionary(dictionary)) => by_address.get(&std::ptr::from_ref(dictionary)).copied(),
            Value::Found(Object::Stream(stream)) => by_address.get(&std::ptr::from_ref(&stream.dict)).copied(),
            _ => None,
        })
    };
    // The nodes are the dictionaries, then the arrays.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); fields];
    let mut arrays: HashMap<*const Vec<Object>, usize> = HashMap::new();
    for (index, dictionary) in dictionaries.iter().enumerate() {
        if let Ok(parent) = dictionary.get(b"Parent") {
            work.spend(1)?;
            if let Some(parent) = find(parent, work)? { children[parent].push(index); }
        }
        if let Value::Found(Object::Array(kids)) = resolved(document, dictionary, b"Kids", work)? {
            work.spend(1)?;
            let node = match arrays.get(&std::ptr::from_ref(kids)) {
                Some(node) => *node,
                None => {
                    work.spend(kids.len())?;
                    let mut found = Vec::new();
                    for kid in kids { if let Some(kid) = find(kid, work)? { found.push(kid); } }
                    children.push(found);
                    arrays.insert(std::ptr::from_ref(kids), children.len() - 1);
                    children.len() - 1
                }
            };
            children[index].push(node);
        }
    }
    // What each node has, its own or from above: the signature type, and a value. A field's own type replaces the
    // one from above. Both only ever turn on, so the walk ends even when the fields form a loop.
    let mut own_type: Vec<Option<bool>> = vec![None; children.len()];
    let mut state: Vec<(bool, bool)> = vec![(false, false); children.len()];
    for (index, dictionary) in dictionaries.iter().enumerate() {
        own_type[index] = field_type(document, dictionary, work)?;
        state[index] = (own_type[index] == Some(true), !matches!(resolved(document, dictionary, b"V", work)?, Value::Missing));
    }
    let mut changed: Vec<usize> = (0..state.len()).filter(|index| state[*index] != (false, false)).collect();
    while let Some(index) = changed.pop() {
        let (signature, value) = state[index];
        if signature && value && index < fields { return Some(true); }
        work.spend(children[index].len())?;
        for child in &children[index] {
            let next = (state[*child].0 || (signature && own_type[*child].is_none()), state[*child].1 || value);
            if next != state[*child] { state[*child] = next; changed.push(*child); }
        }
    }
    Some(false)
}

enum Value<'a> { Missing, Unreadable, Found(&'a Object) }

/// `value` with references followed, each of them counted. Null is the same as missing; a reference to nothing is
/// not, because the object may be one the parser had to skip.
fn follow<'a>(document: &'a Document, mut value: &'a Object, work: &mut Work) -> Option<Value<'a>> {
    for _ in 0..=128 {
        match value {
            Object::Null => return Some(Value::Missing),
            Object::Reference(id) => { work.spend(1)?; match document.objects.get(id) { Some(next) => value = next, None => return Some(Value::Unreadable) } }
            value => return Some(Value::Found(value)),
        }
    }
    Some(Value::Unreadable)
}

fn resolved<'a>(document: &'a Document, dictionary: &'a Dictionary, key: &[u8], work: &mut Work) -> Option<Value<'a>> {
    match dictionary.get(key) { Ok(value) => follow(document, value, work), Err(_) => Some(Value::Missing) }
}

fn name<'a>(document: &'a Document, dictionary: &'a Dictionary, key: &[u8], work: &mut Work) -> Option<Option<&'a [u8]>> {
    Some(match resolved(document, dictionary, key, work)? { Value::Found(value) => value.as_name().ok(), _ => None })
}

/// Whether a dictionary's own `/FT` makes it a signature field; `None` when it has none. One that cannot be read
/// counts as one.
fn field_type(document: &Document, dictionary: &Dictionary, work: &mut Work) -> Option<Option<bool>> {
    Some(match resolved(document, dictionary, b"FT", work)? { Value::Missing => None, Value::Unreadable => Some(true), Value::Found(value) => value.as_name().ok().map(|name| name == b"Sig") })
}

#[cfg(test)]
#[path = "signed_guard_tests.rs"]
mod tests;
