//! Why Combine, Insert and Replace refuse a file, in words for the person who chose it: what the file has, then what
//! to do. Every refusal sentence of the three commands about what a file holds is here. Only what this app does not
//! know is given by its PDF name, at the very end.

use lopdf::{Dictionary, Document, Object};

const UNCHANGED: &str = "The source PDFs are unchanged.";

pub(super) const FORM: &str = "This file has a form to fill in, which cannot be put into the new file. Use a copy in which another program has turned the form fields into ordinary page content.";
pub(super) const ATTACHED: &str = "This file has attached files, which cannot be put into the new file. Save the ones you need with Attachments in the Pages panel, then use a copy without them.";
/// For files that `attachments` does not list: those of a single page or of an ordinary comment.
pub(super) const ATTACHED_INSIDE: &str = "This file has attached files that belong to a page or a comment and cannot be put into the new file. Attachments in the Pages panel does not list these. Save the ones you need with another program, then use a copy without them.";
pub(super) const TAGS: &str = "This file has accessibility tags, which describe it to screen readers and cannot be put into the new file. Use a copy that another program saved without tags.";
pub(super) const COMMENT_SHARED: &str = "This file has a comment that is on more than one page, so it is not clear where it belongs. Remove that comment in the program that made it, then use the new copy.";
pub(super) const COMMENT_ELSEWHERE: &str = "This file has a comment that is tied to another page, such as a reply to a comment there. Remove that comment in the program that made it, then use the new copy.";
pub(super) const COMMENT_HOLDS: &str = "This file has a comment that holds something this app cannot check, such as a script or an attached file. Remove that comment in the program that made it, then use the new copy.";
pub(super) const COMMENT_USED: &str = "This file has a comment that another part of the file uses, so it cannot be moved safely. Remove that comment in the program that made it, then use the new copy.";
pub(super) const COMMENTS_DAMAGED: &str = "This file has a damaged list of comments and links on a page. Open it in another program, save it again and use that copy.";
pub(super) const COMMENTS_MANY: &str = "This file has more comments and links than this app can put into a new file. Split it into smaller files first.";
pub(super) const COPIES_LARGE: &str = "This file has links, bookmarks or settings that would take up too much space in a new file. Split it into smaller files first, or use a copy without them.";
pub(super) const PAGES_DAMAGED: &str = "This file has a damaged list of pages. Open it in another program, save it again and use that copy.";
pub(super) const PAGE_USED: &str = "This file has a part, such as a picture or a font, that points back to a page or to the list of pages, so its pages cannot be moved safely. Open it in another program, save it again and use that copy.";
pub(super) const VERSION: &str = "This file has a PDF version that this app does not know. Save it as PDF 1.7 in another program and use that copy.";
const PAGE_LABELS: &str = "This file has page labels, its own page numbers such as i, ii, iii, which cannot be put into the new file. Open Page labels in the Pages panel, delete every range, save a copy and use that copy.";
const LAYERS: &str = "This file has layers that can be shown and hidden, which cannot be put into the new file. Use a copy that another program saved without layers.";
const SCRIPTS: &str = "This file has scripts, which cannot be put into the new file. Use a copy that another program saved without scripts.";
const PLACES: &str = "This file has named places that links can jump to, which cannot be put into the new file. Use a copy that another program saved without named destinations.";
const PORTFOLIO: &str = "This file is a PDF portfolio, a set of files inside one PDF. Save the files you need with Attachments in the Pages panel and combine those.";
const ARTICLES: &str = "This file has article threads, which lead a reader from one column of text to the next and cannot be put into the new file. Use a copy that another program saved without them.";
const SIGNATURES: &str = "This file has data about digital signatures, which would no longer be true in a new file. Use a copy from before it was signed.";
const WEB_BASE: &str = "This file has a base address for its web links, and in the new file those links could lead somewhere else. Use a copy that another program saved with full web addresses.";
const SLIDES: &str = "This file has slide show settings, such as page effects or timings, which cannot be put into the new file. Use a copy that another program saved without them.";
const SCALES: &str = "This file has scales for measuring on a page, such as those of a map or a drawing, which cannot be put into the new file. Use a copy that another program saved without them.";

/// What a document may have, the hardest to take out first: that is the one worth telling. Page labels are last,
/// because this app can remove them. `/Names` holds several things and is looked into.
const DOCUMENT: &[(&[u8], &str)] = &[
    (b"StructTreeRoot", TAGS), (b"Perms", SIGNATURES), (b"DSS", SIGNATURES), (b"Legal", SIGNATURES), (b"Collection", PORTFOLIO),
    (b"AcroForm", FORM), (b"NeedsRendering", FORM), (b"OCProperties", LAYERS), (b"AF", ATTACHED), (b"Names", ""), (b"Dests", PLACES),
    (b"Threads", ARTICLES), (b"URI", WEB_BASE), (b"PageLabels", PAGE_LABELS),
];
const NAMES: &[(&[u8], &str)] = &[(b"JavaScript", SCRIPTS), (b"EmbeddedFiles", ATTACHED), (b"Dests", PLACES)];
const PAGE: &[(&[u8], &str)] = &[(b"AF", ATTACHED_INSIDE), (b"B", ARTICLES), (b"Trans", SLIDES), (b"Dur", SLIDES), (b"PresSteps", SLIDES), (b"VP", SCALES)];
/// The longest part of an unknown name that is shown.
const MAX_NAME: usize = 40;

pub(super) fn say(sentence: &str) -> String { format!("{sentence} {UNCHANGED}") }

pub(super) fn copying() -> crate::copying::Copying { crate::copying::Copying::new(say(COPIES_LARGE)) }

/// Where a key that is on no list was found.
#[derive(Clone, Copy)]
pub(super) enum Place { Document, PageGroup, Page }

/// Refuses a dictionary with any key that is not in `allowed`.
pub(super) fn only_known(document: &Document, dictionary: &Dictionary, allowed: &[&[u8]], place: Place) -> Result<(), String> {
    let others = dictionary.iter().map(|(key, _)| key.as_slice()).filter(|key| !allowed.contains(key)).collect::<Vec<_>>();
    let Some(first) = others.first() else { return Ok(()) };
    let known = match place { Place::Document => DOCUMENT, Place::PageGroup => &[], Place::Page => PAGE };
    let sentence = known.iter().filter(|(key, _)| others.contains(key))
        .find_map(|(key, sentence)| if *key == b"Names" { inside_names(document, dictionary) } else { Some(*sentence) });
    Err(sentence.map_or_else(|| unknown(first, place), say))
}

fn inside_names(document: &Document, catalog: &Dictionary) -> Option<&'static str> {
    let names = document.dereference(catalog.get(b"Names").ok()?).ok()?.1.as_dict().ok()?;
    NAMES.iter().find(|(key, _)| names.get(key).is_ok_and(|tree| holds_entries(document, tree))).map(|(_, sentence)| *sentence)
}

/// False only for a tree that plainly holds nothing.
fn holds_entries(document: &Document, tree: &Object) -> bool {
    let Ok((_, tree)) = document.dereference(tree) else { return true };
    let Object::Dictionary(tree) = tree else { return !matches!(tree, Object::Null) };
    tree.iter().any(|(_, value)| !document.dereference(value).is_ok_and(|(_, value)| value.as_array().is_ok_and(|entries| entries.is_empty())))
}

fn unknown(key: &[u8], place: Place) -> String {
    let what = match place { Place::Document => "a document setting", Place::PageGroup => "a setting for a group of pages", Place::Page => "a page setting" };
    // The name comes out of the file, so only plain characters of it are shown.
    let mut name = key.iter().take(MAX_NAME).map(|byte| if byte.is_ascii_graphic() && *byte != b'/' { char::from(*byte) } else { '?' }).collect::<String>();
    if key.len() > MAX_NAME { name.push_str("..."); }
    format!("This file has {what} that this app does not know, so it cannot tell what would be lost. Use a copy that another program saved without it. {UNCHANGED} (/{name})")
}
