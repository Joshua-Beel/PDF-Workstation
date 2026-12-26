//! Edited bookmarks and page labels into and out of a recovery record (SM7 ruling B3 to B9).
//!
//! The record names the PDF's own bookmarks and label ranges and says what became of each. Reading it back needs the
//! same lists read from the same PDF; anything that does not match exactly refuses the whole restore, and the record is
//! kept. No message here carries a title or a prefix (B5).
use crate::editor::EditSession;
use crate::outline_edit::{clean_title, Entry, OutlineEdits};
use crate::page_label_edit::{clean_prefix, plan_in_source_order, LabelEdits};
use crate::page_labels::{Range, Style};
use crate::recovery_journal::{RecoveryBookmark, RecoveryLabelRange, RecoveryLabelSet, RecoveryLabelStyle, RecoveryLabels, RecoveryOutline};
use crate::recovery_store::UNRESTORABLE_RECORD_NOTICE;
use lopdf::ObjectId;
use std::collections::{HashMap, HashSet};

fn refused<T>() -> Result<T, String> { Err(UNRESTORABLE_RECORD_NOTICE.into()) }

/// The edited bookmarks as a record holds them; `None` when they are the PDF's own.
pub(crate) fn outline(edits: &OutlineEdits) -> Result<Option<RecoveryOutline>, String> {
    let (Some(own), Some(current)) = (edits.own(), edits.pending()) else { return Ok(None) };
    let kept = current.iter().filter_map(|entry| entry.origin).collect::<HashSet<_>>();
    let entries = current.iter().map(|entry| {
        let page = match (entry.origin, entry.source_page) {
            (Some(_), _) => None,
            (None, page) => Some(page.and_then(|page| u32::try_from(page).ok()).ok_or("A new bookmark has no page.")?),
        };
        let depth = u8::try_from(entry.depth).map_err(|_| "The bookmark tree is not well formed.")?;
        Ok(RecoveryBookmark { item: entry.origin, page, title: (entry.origin.is_none() || entry.renamed).then(|| entry.title.clone()), depth, open: entry.open })
    }).collect::<Result<_, String>>()?;
    Ok(Some(RecoveryOutline { entries, deleted: own.iter().filter_map(|entry| entry.origin).filter(|item| !kept.contains(item)).collect() }))
}

/// The edited label ranges as a record holds them; `None` when they are the PDF's own.
pub(crate) fn labels(edits: &LabelEdits) -> Result<Option<RecoveryLabels>, String> {
    let (Some(own), Some(current)) = (edits.own(), edits.pending()) else { return Ok(None) };
    let page = |start: usize| u32::try_from(start).map_err(|_| "A page-label start page is too large.".to_owned());
    let own_at = own.iter().map(|range| (range.start, range)).collect::<HashMap<_, _>>();
    let ranges = current.iter().map(|range| {
        let before = own_at.get(&range.start).copied();
        let set = (before != Some(range)).then(|| RecoveryLabelSet { style: range.style.map(stored_style), prefix: (before.map(|own| &own.prefix) != Some(&range.prefix)).then(|| range.prefix.clone()), first: range.first });
        Ok(RecoveryLabelRange { start: page(range.start)?, set })
    }).collect::<Result<_, String>>()?;
    let kept = current.iter().map(|range| range.start).collect::<HashSet<_>>();
    Ok(Some(RecoveryLabels { ranges, removed: own.iter().map(|range| range.start).filter(|start| !kept.contains(start)).map(page).collect::<Result<_, _>>()? }))
}

/// Puts both lists of a record back beside `session`'s own; when either is refused, neither is changed.
pub(crate) fn restore(session: &mut EditSession, outline: Option<&RecoveryOutline>, labels: Option<&RecoveryLabels>, pages: usize) -> Result<(), String> {
    let before = (session.outline.clone(), session.labels.clone());
    let restored = put_back(session, outline, labels, pages);
    if restored.is_err() { (session.outline, session.labels) = before; }
    restored
}

fn put_back(session: &mut EditSession, outline: Option<&RecoveryOutline>, labels: Option<&RecoveryLabels>, pages: usize) -> Result<(), String> {
    if let Some(record) = outline {
        session.load_outline()?;
        let Some(own) = session.outline.own() else { return refused() };
        let (entries, next_uid) = bookmarks(own, record, pages)?;
        if session.outline.put_back(entries, next_uid).is_err() { return refused(); }
    }
    if let Some(record) = labels {
        session.load_labels()?;
        let Some(own) = session.labels.own() else { return refused() };
        let ranges = ranges(own, record)?;
        if session.labels.put_back(ranges).is_err() { return refused(); }
    }
    Ok(())
}

/// Labels are only edited while the pages are in their original order.
pub(crate) fn fits_plan(labels: Option<&RecoveryLabels>, plan: &[crate::editor::PageSpec], pages: usize) -> Result<(), String> {
    if labels.is_some() && !plan_in_source_order(plan, pages) { refused() } else { Ok(()) }
}

/// Kept entries keep the number a fresh read gives them (B9), and every bookmark of the PDF is kept or deleted, once.
fn bookmarks(own: &[Entry], record: &RecoveryOutline, pages: usize) -> Result<(Vec<Entry>, u32), String> {
    let mut left = own.iter().filter_map(|entry| Some((entry.origin?, entry))).collect::<HashMap<ObjectId, &Entry>>();
    let mut next_uid = own.len() as u32;
    let mut entries = Vec::with_capacity(record.entries.len());
    for stored in &record.entries {
        if stored.title.as_ref().is_some_and(|title| clean_title(title).as_ref() != Ok(title)) { return refused(); }
        let (depth, open) = (usize::from(stored.depth), stored.open);
        entries.push(match (stored.item, stored.page, stored.title.clone()) {
            (Some(item), None, title) => {
                let Some(kept) = left.remove(&item) else { return refused() };
                Entry { renamed: title.is_some(), title: title.unwrap_or_else(|| kept.title.clone()), depth, open, ..kept.clone() }
            }
            (None, Some(page), Some(title)) if (page as usize) < pages => {
                next_uid += 1;
                Entry { uid: next_uid - 1, origin: None, title, renamed: false, depth, open, source_page: Some(page as usize) }
            }
            _ => return refused(),
        });
    }
    if record.deleted.iter().any(|item| left.remove(item).is_none()) || !left.is_empty() { return refused(); }
    Ok((entries, next_uid))
}

/// Every range of the PDF is kept, replaced at the same start page or removed, once (B6).
fn ranges(own: &[Range], record: &RecoveryLabels) -> Result<Vec<Range>, String> {
    let mut left = own.iter().map(|range| (range.start, range)).collect::<HashMap<_, _>>();
    let mut ranges = Vec::with_capacity(record.ranges.len());
    for stored in &record.ranges {
        let start = stored.start as usize;
        let before = left.remove(&start);
        ranges.push(match (&stored.set, before) {
            (None, Some(own)) => own.clone(),
            (Some(set), before) => {
                let prefix = match (&set.prefix, before) {
                    (Some(prefix), _) if clean_prefix(prefix).as_ref() == Ok(prefix) => prefix.clone(),
                    (None, Some(own)) => own.prefix.clone(),
                    _ => return refused(),
                };
                // The editor makes no range without a number and a prefix.
                if set.style.is_none() && prefix.is_empty() { return refused(); }
                Range { start, prefix, style: set.style.map(restored_style), first: set.first }
            }
            (None, None) => return refused(),
        });
    }
    if record.removed.iter().any(|start| left.remove(&(*start as usize)).is_none()) || !left.is_empty() { return refused(); }
    Ok(ranges)
}

fn stored_style(style: Style) -> RecoveryLabelStyle {
    match style { Style::Decimal => RecoveryLabelStyle::Decimal, Style::RomanUpper => RecoveryLabelStyle::RomanUpper, Style::RomanLower => RecoveryLabelStyle::RomanLower, Style::AlphaUpper => RecoveryLabelStyle::AlphaUpper, Style::AlphaLower => RecoveryLabelStyle::AlphaLower }
}
fn restored_style(style: RecoveryLabelStyle) -> Style {
    match style { RecoveryLabelStyle::Decimal => Style::Decimal, RecoveryLabelStyle::RomanUpper => Style::RomanUpper, RecoveryLabelStyle::RomanLower => Style::RomanLower, RecoveryLabelStyle::AlphaUpper => Style::AlphaUpper, RecoveryLabelStyle::AlphaLower => Style::AlphaLower }
}

#[cfg(test)]
#[path = "recovery_lists_tests.rs"]
mod tests;
