//! The one answer to "is this file signed or certified". Every edit path asks it before changing a file, because
//! a rewrite breaks a signature.

use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::HashMap;

/// Whether the file holds a digital signature, a time stamp, a certification or usage rights, wherever its
/// dictionaries are written: as objects of their own, directly inside other dictionaries, arrays and streams, or as
/// a field value taken from a parent field. A signature field nobody has signed does not count, nor does the
/// `/SigFlags` bit that only says such a field exists. A signature value that cannot be read counts as signed.
pub(crate) fn is_signed(document: &Document) -> bool {
    if document.catalog().is_ok_and(|catalog| catalog.has(b"Perms")) { return true; }
    let mut dictionaries: Vec<(Option<ObjectId>, &Dictionary)> = Vec::new();
    let mut signature_fields = false;
    // An explicit stack: nested values can be deep, and every object is a root of its own, so no reference is followed.
    let mut stack: Vec<(Option<ObjectId>, &Object)> = document.objects.iter().map(|(id, object)| (Some(*id), object)).collect();
    for (_, value) in document.trailer.iter() { stack.push((None, value)); }
    while let Some((id, value)) = stack.pop() {
        let dictionary = match value {
            Object::Array(values) => { stack.extend(values.iter().map(|value| (None, value))); continue; }
            Object::Dictionary(dictionary) => dictionary,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        if says_signed(document, dictionary) { return true; }
        signature_fields |= name(document, dictionary, b"FT") == Some(b"Sig");
        dictionaries.push((id, dictionary));
        stack.extend(dictionary.iter().map(|(_, value)| (None, value)));
    }
    signature_fields && signed_field(document, &dictionaries)
}

/// Whether one dictionary, on its own, shows that the file is signed.
fn says_signed(document: &Document, dictionary: &Dictionary) -> bool {
    dictionary.has(b"ByteRange")
        // The entries of a permissions dictionary. A font or image may have one of these names too, hence the look inside.
        || [b"DocMDP".as_slice(), b"UR", b"UR3"].iter().any(|key| matches!(resolved(document, dictionary, key), Value::Found(Object::Dictionary(value)) if value.has(b"Filter") && value.has(b"Contents")))
        || matches!(name(document, dictionary, b"Type"), Some(b"Sig" | b"DocTimeStamp"))
        || matches!(name(document, dictionary, b"TransformMethod"), Some(b"DocMDP" | b"UR" | b"UR3" | b"FieldMDP"))
        // Bit 2 says the file may only be appended to; bit 1 only says that a signature field exists.
        || match resolved(document, dictionary, b"SigFlags") { Value::Missing => false, Value::Unreadable => true, Value::Found(flags) => flags.as_i64().map_or(true, |flags| flags & 2 != 0) }
}

/// Whether any field of type `/Sig` has a value, with the type and the value each written on the field or on any
/// field above it. The tree is followed through both `/Parent` and `/Kids`, since a damaged file may have only one.
fn signed_field(document: &Document, dictionaries: &[(Option<ObjectId>, &Dictionary)]) -> bool {
    let by_id: HashMap<ObjectId, usize> = dictionaries.iter().enumerate().filter_map(|(index, (id, _))| Some(((*id)?, index))).collect();
    let by_address: HashMap<*const Dictionary, usize> = dictionaries.iter().enumerate().map(|(index, (_, dictionary))| (std::ptr::from_ref(*dictionary), index)).collect();
    let find = |value: &Object| match document.dereference(value) {
        Ok((Some(id), _)) => by_id.get(&id).copied(),
        Ok((None, Object::Dictionary(dictionary))) => by_address.get(&std::ptr::from_ref(dictionary)).copied(),
        _ => None,
    };
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); dictionaries.len()];
    for (index, (_, dictionary)) in dictionaries.iter().enumerate() {
        if let Some(parent) = dictionary.get(b"Parent").ok().and_then(find) { children[parent].push(index); }
        if let Value::Found(Object::Array(kids)) = resolved(document, dictionary, b"Kids") { children[index].extend(kids.iter().filter_map(find)); }
    }
    // What each field has, its own or from above: the signature type, and a value. A field's own type replaces the
    // one from above. Both only ever turn on, so the walk ends even when the fields form a loop.
    let own_type: Vec<Option<bool>> = dictionaries.iter().map(|(_, dictionary)| name(document, dictionary, b"FT").map(|name| name == b"Sig")).collect();
    let mut state: Vec<(bool, bool)> = dictionaries.iter().zip(&own_type).map(|((_, dictionary), own)| (*own == Some(true), !matches!(resolved(document, dictionary, b"V"), Value::Missing))).collect();
    let mut changed: Vec<usize> = (0..state.len()).filter(|index| state[*index] != (false, false)).collect();
    while let Some(index) = changed.pop() {
        let (signature, value) = state[index];
        if signature && value { return true; }
        for child in &children[index] {
            let next = (state[*child].0 || (signature && own_type[*child].is_none()), state[*child].1 || value);
            if next != state[*child] { state[*child] = next; changed.push(*child); }
        }
    }
    false
}

enum Value<'a> { Missing, Unreadable, Found(&'a Object) }

/// The value of `key` with references followed. Null is the same as missing; a reference to nothing is not, because
/// the object may be one the parser had to skip.
fn resolved<'a>(document: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Value<'a> {
    let Ok(value) = dictionary.get(key) else { return Value::Missing };
    match document.dereference(value) { Ok((_, Object::Null)) => Value::Missing, Ok((_, value)) => Value::Found(value), Err(_) => Value::Unreadable }
}

fn name<'a>(document: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    match resolved(document, dictionary, key) { Value::Found(value) => value.as_name().ok(), _ => None }
}

#[cfg(test)]
#[path = "signed_guard_tests.rs"]
mod tests;
