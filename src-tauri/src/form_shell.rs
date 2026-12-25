//! Whether a file's form dictionary is an empty shell: a form with no fields, no widgets and no trace of either (SM7
//! forms ruling, F0-1 to F0-3). Many programs write one into files that were never forms. Anything else with a form
//! dictionary is a real form. Whether the file is signed is `signed_guard`'s question, not this one.
//!
//! Known limit: when a dictionary names a key twice the parser keeps the last one. The first one's fields are still
//! found when they are objects of their own, because every object is looked at.

use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::HashSet;

/// The most references followed from one value. A longer chain counts as unreadable.
const MAX_HOPS: usize = 32;

/// True only when the file has a form dictionary and it is an empty shell. A value that cannot be read, a broken
/// reference and a key this does not know all make it a real form.
pub(crate) fn is_empty_shell(document: &Document) -> bool {
    let Ok(catalog) = document.catalog() else { return false };
    let Ok(form) = catalog.get(b"AcroForm") else { return false };
    let Some(Object::Dictionary(form)) = follow(document, form) else { return false };
    says_empty(document, form) && annotations_resolve(document) && !field_anywhere(document)
}

/// F0-1: the form dictionary itself.
fn says_empty(document: &Document, form: &Dictionary) -> bool {
    form.iter().all(|(key, value)| {
        let value = follow(document, value);
        match key.as_slice() {
            b"DR" | b"DA" | b"Q" => true,
            b"Fields" | b"CO" => matches!(value, Some(Object::Array(entries)) if entries.is_empty()),
            // Bit 1 claims a signature field, and there is none here to match it.
            b"SigFlags" => matches!(value, Some(Object::Integer(0))),
            b"NeedAppearances" => matches!(value, Some(Object::Boolean(_))),
            _ => false,
        }
    })
}

/// F0-3: a page annotation that is not there could be a lost widget.
fn annotations_resolve(document: &Document) -> bool {
    let mut arrays: HashSet<ObjectId> = HashSet::new();
    document.get_pages().into_values().all(|page| match crate::comments::page_annots(document, page) {
        Err(_) => false,
        Ok(None) => true,
        // Pages may share one array, which is then read once.
        Ok(Some((Some(id), _))) if !arrays.insert(id) => true,
        Ok(Some((_, entries))) => entries.iter().all(|entry| matches!(follow(document, entry), Some(Object::Dictionary(_)))),
    })
}

/// F0-2: a widget or a field type in any dictionary of the file, wherever it is written. Every object is a root of
/// its own, so only the value of the two keys is followed and each dictionary is seen once.
fn field_anywhere(document: &Document) -> bool {
    let mut stack: Vec<&Object> = document.objects.values().chain(document.trailer.iter().map(|(_, value)| value)).collect();
    while let Some(value) = stack.pop() {
        let dictionary = match value {
            Object::Array(values) => { stack.extend(values); continue; }
            Object::Dictionary(dictionary) => dictionary,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        // Any field type counts, not only the four that exist: an unknown one is not proof that there is no field.
        if has_value(document, dictionary, b"FT") { return true; }
        if has_value(document, dictionary, b"Subtype") && !matches!(dictionary.get(b"Subtype").ok().and_then(|value| follow(document, value)), Some(Object::Name(name)) if name != b"Widget") { return true; }
        stack.extend(dictionary.iter().map(|(_, value)| value));
    }
    false
}

/// Whether `key` has a value. A null is the same as no key; a reference to nothing is not.
fn has_value(document: &Document, dictionary: &Dictionary, key: &[u8]) -> bool {
    dictionary.get(key).is_ok_and(|value| !matches!(follow(document, value), Some(Object::Null)))
}

/// `value` with references followed; `None` when one leads nowhere.
fn follow<'a>(document: &'a Document, mut value: &'a Object) -> Option<&'a Object> {
    for _ in 0..=MAX_HOPS {
        match value { Object::Reference(id) => value = document.objects.get(id)?, value => return Some(value) }
    }
    None
}

#[cfg(test)]
#[path = "form_shell_tests.rs"]
mod tests;
