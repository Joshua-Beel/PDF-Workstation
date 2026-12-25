//! The bounded `/RC` (rich text) tokenizer, the T6 gate and the `/RC` writer for other apps' text boxes (SM3 P2-8
//! commit 3b). Not wired to editing yet; its only caller is the strict read in `annotation_freetext_patch`.
//!
//! The rules are SM7's 3b ruling `sm7-ruling-annot-p2-8-3b-rc` (2026-12-05) on SM3's design note:
//! - A hand-written, fail-closed tokenizer for a small XHTML subset. Anything outside the subset is refused, which
//!   keeps the box move-only. There is no DTD, no entity declaration and no external reference, so a reference
//!   expands to exactly one character and the output is never larger than the input.
//! - The subset: an optional `<?xml version="1.0" [encoding="UTF-8|UTF-16"]?>` at offset 0; one root `body` (with
//!   the exact XHTML `xmlns`, and optionally the exact XFA `xmlns:xfa`, `xfa:APIVersion` and `xfa:spec`); `p` (only
//!   in `body`, `dir="ltr"` only); `span`, `b` and `i` (inside a `p`). `style` on `body`, `p` and `span`, with ten
//!   properties and exact values; `text-align` only on `body` and `p`. No `&` or `<` in any attribute value.
//! - Text only inside a `p`: no raw TAB, LF or CR, no control characters, and every character with a WinAnsi code
//!   (anything else is held on Q4). Between `p` elements only whitespace, which is ignored.
//! - Entities: `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, and `&#N;` (1 to 7 digits) or `&#xH;` (1 to 6 hex digits)
//!   inside a 10-byte window, naming a non-control scalar value with a WinAnsi code.
//! - Limits, counted before anything grows with them: 8 KiB raw and decoded, depth 8, 256 runs, 512 elements, 8
//!   attributes per element, 32-byte attribute names, 1 KiB `style`, 16 declarations, 256-byte CSS values, 256
//!   paragraphs.
//! - Linear: one forward cursor, fixed lookaheads, a fixed-depth stack of `Copy` frames and append-only runs. Every
//!   pass counts its steps; the tests and the fuzz property check `steps <= STEP_FACTOR * len + STEP_SLACK`, for the
//!   tokenizer, the gate and the writer.
//! - Output is typed only (SM7 B1): runs with an enum family (no font name kept), bold, italic, size, colour and
//!   decoration. `RcRefusal` is a fixed enum that never carries PDF text.
//! - The T6 gate passes only one uniform style equal to the typed `/DA` (font, size, colour) and `/Q`, no
//!   decoration, with text equal to `/Contents`. Any other `/RC` stays move-only (J2 is Joshua's).
//! - The writer emits constants and typed values only, never anything copied from an old `/RC` or `/DS`, and no
//!   `xfa:APIVersion`. It refuses, rather than truncates, past the limits above, and its output must parse back and
//!   pass the gate again before it is returned. How Acrobat reads the written `/RC` is unverified.
use crate::annotation_freetext::{winansi, Align, DefaultAppearance, StandardFont};

pub const MAX_RC_BYTES: usize = 8_192;
pub const MAX_RC_DEPTH: usize = 8;
pub const MAX_RC_RUNS: usize = 256;
pub const MAX_RC_ELEMENTS: usize = 512;
pub const MAX_RC_ATTRIBUTES: usize = 8;
pub const MAX_RC_ATTRIBUTE_NAME: usize = 32;
pub const MAX_RC_STYLE: usize = 1_024;
pub const MAX_RC_API_VERSION: usize = 64;
pub const MAX_RC_SPEC: usize = 16;
pub const MAX_RC_DECLARATIONS: usize = 16;
pub const MAX_RC_CSS_VALUE: usize = 256;
pub const MAX_RC_ENTITY: usize = 10;
pub const MAX_RC_PARAGRAPHS: usize = 256;
pub const MAX_RC_FAMILY_NAMES: usize = 8;
/// The linear bound every pass is held to: `steps <= STEP_FACTOR * input bytes + STEP_SLACK`.
#[allow(dead_code, reason = "used by the tests and by a fuzz target")]
pub const STEP_FACTOR: usize = 4;
#[allow(dead_code, reason = "used by the tests and by a fuzz target")]
pub const STEP_SLACK: usize = 64;

const XHTML: &str = "http://www.w3.org/1999/xhtml";
const XFA: &str = "http://www.xfa.org/schema/xfa-data/1.0/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family { Helvetica, Times, Courier, Other }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decoration { None, Underline, LineThrough }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RcAlign { Left, Center, Right, Justify }

/// One run's style. `size` is in ten-thousandths of a point. Absent values stay `None`: never a default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RunStyle { pub family: Option<Family>, pub bold: bool, pub italic: bool, pub size: Option<u32>, pub colour: Option<[u8; 3]>, pub decoration: Decoration }

impl RunStyle {
    const INITIAL: Self = Self { family: None, bold: false, italic: false, size: None, colour: None, decoration: Decoration::None };
}

/// A run of text in one style; `text` is never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RichRun { pub text: String, pub style: RunStyle }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RichParagraph { pub align: Option<RcAlign>, pub runs: Vec<RichRun> }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RichText { pub paragraphs: Vec<RichParagraph> }

/// Why an `/RC` was refused. Fixed names only, so a census bucket or a message can never carry PDF text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code, reason = "`Stream` is never returned: the strict read refuses a stream `/RC` before it is parsed")]
pub(crate) enum RcRefusal { Stream, Encoding, TooLong, TooDeep, TooManyRuns, TooManyElements, TooManyParagraphs, Doctype, ProcessingInstruction, Comment, Cdata, Entity, Element, Attribute, Property, Value, Text, Malformed, NotUniform }

impl RcRefusal {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Stream => "stream", Self::Encoding => "encoding", Self::TooLong => "too long", Self::TooDeep => "too deep", Self::TooManyRuns => "too many runs",
            Self::TooManyElements => "too many elements", Self::TooManyParagraphs => "too many paragraphs", Self::Doctype => "DOCTYPE or other <! declaration",
            Self::ProcessingInstruction => "processing instruction", Self::Comment => "comment", Self::Cdata => "CDATA", Self::Entity => "entity",
            Self::Element => "element", Self::Attribute => "attribute", Self::Property => "CSS property", Self::Value => "value", Self::Text => "text",
            Self::Malformed => "malformed", Self::NotUniform => "not one uniform run matching /DA",
        }
    }
}

/// Decodes `/RC` string bytes strictly: UTF-16BE or UTF-8 with a byte order mark, else PDFDocEncoding with every
/// byte defined. Over 8 KiB raw or decoded refuses.
pub(crate) fn rc_text_string(bytes: &[u8]) -> Result<String, RcRefusal> {
    if bytes.len() > MAX_RC_BYTES { return Err(RcRefusal::TooLong); }
    let text = if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        if rest.len() % 2 != 0 { return Err(RcRefusal::Encoding); }
        String::from_utf16(&rest.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes(*pair)).collect::<Vec<_>>()).map_err(|_| RcRefusal::Encoding)?
    } else if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        String::from_utf8(rest.to_vec()).map_err(|_| RcRefusal::Encoding)?
    } else {
        bytes.iter().map(|byte| crate::annotations::pdfdoc(*byte)).collect::<Option<String>>().ok_or(RcRefusal::Encoding)?
    };
    if text.len() > MAX_RC_BYTES { return Err(RcRefusal::TooLong); }
    Ok(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Element { Body, P, Span, B, I }

impl Element {
    fn name(self) -> &'static str { match self { Self::Body => "body", Self::P => "p", Self::Span => "span", Self::B => "b", Self::I => "i" } }
}

#[derive(Clone, Copy, Debug)]
struct Frame { element: Element, style: RunStyle, align: Option<RcAlign> }

const EMPTY_FRAME: Frame = Frame { element: Element::Body, style: RunStyle::INITIAL, align: None };

#[derive(Clone, Copy, PartialEq, Eq)]
enum Root { Before, Open, Closed }

fn whitespace(byte: u8) -> bool { matches!(byte, b' ' | b'\t' | b'\n' | b'\r') }

/// A character allowed in `/RC` text: not a control, and with a WinAnsi code.
fn text_character(character: char) -> bool { !character.is_control() && winansi(character).is_some() }

struct Parser<'a> {
    input: &'a str,
    at: usize,
    steps: usize,
    stack: [Frame; MAX_RC_DEPTH],
    depth: usize,
    elements: usize,
    runs: usize,
    root: Root,
    paragraphs: Vec<RichParagraph>,
}

impl<'a> Parser<'a> {
    fn bytes(&self) -> &'a [u8] { self.input.as_bytes() }
    fn peek(&self) -> Option<u8> { self.bytes().get(self.at).copied() }
    fn starts(&mut self, needle: &[u8]) -> bool { self.steps += needle.len(); self.bytes()[self.at..].starts_with(needle) }
    fn skip_whitespace(&mut self) -> bool {
        let start = self.at;
        while self.peek().is_some_and(whitespace) { self.at += 1; self.steps += 1; }
        self.at > start
    }
    fn expect(&mut self, byte: u8) -> Result<(), RcRefusal> {
        if self.peek() != Some(byte) { return Err(RcRefusal::Malformed); }
        self.at += 1;
        self.steps += 1;
        Ok(())
    }

    /// A name: ASCII letters, digits and `:`, `-`, `_`, `.`, at most 32 bytes.
    fn name(&mut self, refusal: RcRefusal) -> Result<&'a str, RcRefusal> {
        let input: &'a str = self.input;
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_' | b'.')) {
            if self.at - start == MAX_RC_ATTRIBUTE_NAME { return Err(refusal); }
            self.at += 1;
            self.steps += 1;
        }
        if self.at == start { return Err(RcRefusal::Malformed); }
        Ok(&input[start..self.at])
    }

    /// A quoted attribute value of at most `MAX_RC_STYLE` bytes, with no `<` or `&` (SM7: no entity in any value).
    fn quoted(&mut self) -> Result<&'a str, RcRefusal> {
        let input: &'a str = self.input;
        let quote = match self.peek() { Some(quote @ (b'"' | b'\'')) => quote, _ => return Err(RcRefusal::Malformed) };
        self.at += 1;
        let start = self.at;
        loop {
            let Some(byte) = self.peek() else { return Err(RcRefusal::Malformed) };
            self.steps += 1;
            if byte == quote { break; }
            if matches!(byte, b'<' | b'&') { return Err(RcRefusal::Value); }
            if self.at - start == MAX_RC_STYLE { return Err(RcRefusal::Value); }
            self.at += 1;
        }
        let value = &input[start..self.at];
        self.at += 1;
        Ok(value)
    }

    fn parse(&mut self) -> Result<RichText, RcRefusal> {
        if self.input.len() > MAX_RC_BYTES { return Err(RcRefusal::TooLong); }
        if self.starts(b"<?xml") { self.declaration()?; }
        loop {
            match self.peek() {
                None => break,
                Some(b'<') => self.tag()?,
                Some(_) => self.text()?,
            }
        }
        if self.root != Root::Closed { return Err(RcRefusal::Malformed); }
        Ok(RichText { paragraphs: std::mem::take(&mut self.paragraphs) })
    }

    /// `<?xml version="1.0" [encoding="UTF-8" | "UTF-16"]?>`, only at offset 0.
    fn declaration(&mut self) -> Result<(), RcRefusal> {
        self.at += 5;
        if !self.skip_whitespace() { return Err(RcRefusal::ProcessingInstruction); }
        let (mut version, mut encoding) = (false, false);
        loop {
            if self.starts(b"?>") { self.at += 2; break; }
            let name = self.name(RcRefusal::ProcessingInstruction)?;
            self.skip_whitespace();
            self.expect(b'=')?;
            self.skip_whitespace();
            let value = self.quoted()?;
            match name {
                "version" if !version && value == "1.0" => version = true,
                "encoding" if !encoding && (value.eq_ignore_ascii_case("UTF-8") || value.eq_ignore_ascii_case("UTF-16")) => encoding = true,
                _ => return Err(RcRefusal::ProcessingInstruction),
            }
            let spaced = self.skip_whitespace();
            if !spaced && !self.bytes()[self.at..].starts_with(b"?>") { return Err(RcRefusal::Malformed); }
        }
        if !version { return Err(RcRefusal::ProcessingInstruction); }
        Ok(())
    }

    fn tag(&mut self) -> Result<(), RcRefusal> {
        if self.starts(b"</") { return self.close(); }
        if self.starts(b"<!--") { return Err(RcRefusal::Comment); }
        if self.starts(b"<![CDATA[") { return Err(RcRefusal::Cdata); }
        if self.starts(b"<!") { return Err(RcRefusal::Doctype); }
        if self.starts(b"<?") { return Err(RcRefusal::ProcessingInstruction); }
        self.open()
    }

    fn close(&mut self) -> Result<(), RcRefusal> {
        self.at += 2;
        let name = self.name(RcRefusal::Element)?;
        self.skip_whitespace();
        self.expect(b'>')?;
        if self.depth == 0 || self.stack[self.depth - 1].element.name() != name { return Err(RcRefusal::Malformed); }
        self.depth -= 1;
        self.steps += 1;
        if self.depth == 0 { self.root = Root::Closed; }
        Ok(())
    }

    fn push_paragraph(&mut self, align: Option<RcAlign>) -> Result<(), RcRefusal> {
        if self.paragraphs.len() == MAX_RC_PARAGRAPHS { return Err(RcRefusal::TooManyParagraphs); }
        self.paragraphs.push(RichParagraph { align, runs: Vec::new() });
        self.steps += 1;
        Ok(())
    }

    fn open(&mut self) -> Result<(), RcRefusal> {
        self.at += 1;
        let element = match self.name(RcRefusal::Element)? { "body" => Element::Body, "p" => Element::P, "span" => Element::Span, "b" => Element::B, "i" => Element::I, _ => return Err(RcRefusal::Element) };
        self.elements += 1;
        if self.elements > MAX_RC_ELEMENTS { return Err(RcRefusal::TooManyElements); }
        let parent = (self.depth > 0).then(|| self.stack[self.depth - 1].element);
        let placed = match element {
            Element::Body => self.root == Root::Before && parent.is_none(),
            Element::P => parent == Some(Element::Body),
            Element::Span | Element::B | Element::I => matches!(parent, Some(Element::P | Element::Span | Element::B | Element::I)),
        };
        if !placed { return Err(RcRefusal::Element); }
        let mut frame = if self.depth > 0 { Frame { element, ..self.stack[self.depth - 1] } } else { Frame { element, ..EMPTY_FRAME } };
        match element { Element::B => frame.style.bold = true, Element::I => frame.style.italic = true, _ => () }
        let mut seen: [&str; MAX_RC_ATTRIBUTES] = [""; MAX_RC_ATTRIBUTES];
        let (mut count, mut namespace, mut self_closing) = (0usize, false, false);
        loop {
            let spaced = self.skip_whitespace();
            match self.peek() {
                None => return Err(RcRefusal::Malformed),
                Some(b'>') => { self.at += 1; break; }
                Some(b'/') => { if !self.starts(b"/>") { return Err(RcRefusal::Malformed); } self.at += 2; self_closing = true; break; }
                Some(_) if !spaced => return Err(RcRefusal::Malformed),
                Some(_) => (),
            }
            let name = self.name(RcRefusal::Attribute)?;
            if count == MAX_RC_ATTRIBUTES || seen[..count].contains(&name) { return Err(RcRefusal::Attribute); }
            self.steps += count;
            seen[count] = name;
            count += 1;
            self.skip_whitespace();
            self.expect(b'=')?;
            self.skip_whitespace();
            let value = self.quoted()?;
            match (element, name) {
                (Element::Body, "xmlns") if value == XHTML => namespace = true,
                (Element::Body, "xmlns:xfa") if value == XFA => (),
                (Element::Body, "xfa:APIVersion") if value.len() <= MAX_RC_API_VERSION => (),
                (Element::Body, "xfa:spec") if value.len() <= MAX_RC_SPEC => (),
                (Element::P, "dir") if value == "ltr" => (),
                (Element::Body | Element::P | Element::Span, "style") => self.steps += apply_style(value, &mut frame)?,
                (Element::Body, "xmlns" | "xmlns:xfa" | "xfa:APIVersion" | "xfa:spec") | (Element::P, "dir") => return Err(RcRefusal::Value),
                _ => return Err(RcRefusal::Attribute),
            }
        }
        if element == Element::Body {
            if !namespace { return Err(RcRefusal::Attribute); }
            self.root = Root::Open;
        }
        if self_closing {
            match element { Element::P => self.push_paragraph(frame.align)?, Element::Body => self.root = Root::Closed, _ => () }
            return Ok(());
        }
        if self.depth == MAX_RC_DEPTH { return Err(RcRefusal::TooDeep); }
        self.stack[self.depth] = frame;
        self.depth += 1;
        self.steps += 1;
        if element == Element::P { self.push_paragraph(frame.align)?; }
        Ok(())
    }

    /// `&...;` inside a 10-byte window: the 5 predefined names, or a decimal or lowercase-`x` hex reference to a
    /// non-control scalar value with a WinAnsi code.
    fn entity(&mut self) -> Result<char, RcRefusal> {
        let window = &self.bytes()[self.at..(self.at + MAX_RC_ENTITY).min(self.input.len())];
        let end = window.iter().position(|byte| *byte == b';').ok_or(RcRefusal::Entity)?;
        self.steps += end + 1;
        let body = &self.input[self.at + 1..self.at + end];
        let character = match body {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let (digits, radix, most) = match body.strip_prefix("#x") { Some(hex) => (hex, 16, 6), None => (body.strip_prefix('#').ok_or(RcRefusal::Entity)?, 10, 7) };
                if digits.is_empty() || digits.len() > most || !digits.bytes().all(|byte| if radix == 16 { byte.is_ascii_hexdigit() } else { byte.is_ascii_digit() }) { return Err(RcRefusal::Entity); }
                let value = u32::from_str_radix(digits, radix).map_err(|_| RcRefusal::Entity)?;
                char::from_u32(value).filter(|character| text_character(*character)).ok_or(RcRefusal::Entity)?
            }
        };
        self.at += end + 1;
        Ok(character)
    }

    fn text(&mut self) -> Result<(), RcRefusal> {
        let inside = self.depth >= 2;
        if !inside {
            while let Some(byte) = self.peek() {
                if byte == b'<' { break; }
                if !whitespace(byte) { return Err(RcRefusal::Text); }
                self.at += 1;
                self.steps += 1;
            }
            return Ok(());
        }
        let style = self.stack[self.depth - 1].style;
        let mut text = String::new();
        while let Some(byte) = self.peek() {
            if byte == b'<' { break; }
            if byte == b'&' { text.push(self.entity()?); continue; }
            let character = self.input[self.at..].chars().next().ok_or(RcRefusal::Malformed)?;
            if !text_character(character) { return Err(RcRefusal::Text); }
            text.push(character);
            self.at += character.len_utf8();
            self.steps += character.len_utf8();
        }
        if text.is_empty() { return Ok(()); }
        self.steps += text.len();
        let paragraph = self.paragraphs.last_mut().ok_or(RcRefusal::Malformed)?;
        match paragraph.runs.last_mut() {
            Some(run) if run.style == style => run.text.push_str(&text),
            _ => {
                if self.runs == MAX_RC_RUNS { return Err(RcRefusal::TooManyRuns); }
                self.runs += 1;
                paragraph.runs.push(RichRun { text, style });
            }
        }
        Ok(())
    }
}

/// The banned CSS tokens (SM7 B1): `\`, `(`, `)`, `/*`, `@`, `!` (for `!important`), `url`, `expression`, `var`, and
/// any control. One pass with a fixed lookahead, so linear.
fn banned_css(value: &str) -> bool {
    let bytes = value.as_bytes();
    let word = |at: usize, word: &[u8]| bytes.len() >= at + word.len() && bytes[at..at + word.len()].eq_ignore_ascii_case(word);
    (0..bytes.len()).any(|at| matches!(bytes[at], b'\\' | b'(' | b')' | b'@' | b'!') || bytes[at].is_ascii_control() || (bytes[at] == b'/' && bytes.get(at + 1) == Some(&b'*')) || word(at, b"url") || word(at, b"expression") || word(at, b"var"))
}

/// `font-size`: 1 to 3 digits, optionally `.` and 1 to 4 digits, then `pt`. In ten-thousandths of a point.
fn css_size(value: &str) -> Option<u32> {
    let number = value.strip_suffix("pt")?;
    let (whole, fraction) = match number.split_once('.') { Some((whole, fraction)) if !fraction.is_empty() => (whole, fraction), Some(_) => return None, None => (number, "") };
    if whole.is_empty() || whole.len() > 3 || fraction.len() > 4 || !whole.bytes().chain(fraction.bytes()).all(|byte| byte.is_ascii_digit()) { return None; }
    let padded = format!("{fraction:0<4}");
    Some(whole.parse::<u32>().ok()? * 10_000 + padded.parse::<u32>().ok()?)
}

/// `color`: `#rrggbb` or `#rgb`, hex in either case.
fn css_colour(value: &str) -> Option<[u8; 3]> {
    let hex = value.strip_prefix('#')?;
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) { return None; }
    let digit = |index: usize| u8::from_str_radix(&hex[index..=index], 16).ok();
    match hex.len() {
        6 => Some([u8::from_str_radix(&hex[0..2], 16).ok()?, u8::from_str_radix(&hex[2..4], 16).ok()?, u8::from_str_radix(&hex[4..6], 16).ok()?]),
        3 => Some([digit(0)? * 17, digit(1)? * 17, digit(2)? * 17]),
        _ => None,
    }
}

/// `font-family`: at most 8 comma-separated names, each optionally inside one matching pair of quotes, holding only
/// ASCII letters, digits, space and `-`. Only the first name counts; no name is kept.
fn css_family(value: &str) -> Option<Family> {
    let mut first = None;
    for (index, name) in value.split(',').enumerate() {
        if index == MAX_RC_FAMILY_NAMES { return None; }
        let name = name.trim_matches(|character: char| character.is_ascii_whitespace());
        let inner = match name.as_bytes() { [quote @ (b'"' | b'\''), .., last] if name.len() >= 2 && last == quote => &name[1..name.len() - 1], _ => name };
        if inner.is_empty() || !inner.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'-')) { return None; }
        if index == 0 {
            first = Some(if inner.eq_ignore_ascii_case("Helvetica") { Family::Helvetica } else if inner.eq_ignore_ascii_case("Times") || inner.eq_ignore_ascii_case("Times-Roman") { Family::Times } else if inner.eq_ignore_ascii_case("Courier") { Family::Courier } else { Family::Other });
        }
    }
    first
}

/// Applies one `style` attribute to `frame`. Returns the steps it took (each pass over the value counts its bytes).
fn apply_style(value: &str, frame: &mut Frame) -> Result<usize, RcRefusal> {
    const PROPERTIES: [&str; 10] = ["font-family", "font-weight", "font-style", "font-size", "color", "text-align", "text-decoration", "font-stretch", "vertical-align", "xfa-spacerun"];
    let mut steps = value.len();
    if banned_css(value) { return Err(RcRefusal::Value); }
    let (mut declarations, mut seen) = (0usize, [false; 10]);
    for declaration in value.split(';') {
        steps += declaration.len() + 1;
        let declaration = declaration.trim_matches(|character: char| character.is_ascii_whitespace());
        if declaration.is_empty() { continue; }
        declarations += 1;
        if declarations > MAX_RC_DECLARATIONS { return Err(RcRefusal::Value); }
        let (name, value) = declaration.split_once(':').ok_or(RcRefusal::Malformed)?;
        let name = name.trim_matches(|character: char| character.is_ascii_whitespace());
        let value = value.trim_matches(|character: char| character.is_ascii_whitespace());
        steps += declaration.len();
        if value.len() > MAX_RC_CSS_VALUE { return Err(RcRefusal::Value); }
        let index = PROPERTIES.iter().position(|known| *known == name).ok_or(RcRefusal::Property)?;
        if std::mem::replace(&mut seen[index], true) { return Err(RcRefusal::Property); }
        let style = &mut frame.style;
        match name {
            "font-family" => style.family = Some(css_family(value).ok_or(RcRefusal::Value)?),
            "font-weight" => style.bold = match value { "normal" | "400" => false, "bold" | "700" => true, _ => return Err(RcRefusal::Value) },
            "font-style" => style.italic = match value { "normal" => false, "italic" | "oblique" => true, _ => return Err(RcRefusal::Value) },
            "font-size" => style.size = Some(css_size(value).ok_or(RcRefusal::Value)?),
            "color" => style.colour = Some(css_colour(value).ok_or(RcRefusal::Value)?),
            "text-decoration" => style.decoration = match value { "none" => Decoration::None, "underline" => Decoration::Underline, "line-through" => Decoration::LineThrough, _ => return Err(RcRefusal::Value) },
            "text-align" => {
                if !matches!(frame.element, Element::Body | Element::P) { return Err(RcRefusal::Property); }
                frame.align = Some(match value { "left" => RcAlign::Left, "center" => RcAlign::Center, "right" => RcAlign::Right, "justify" => RcAlign::Justify, _ => return Err(RcRefusal::Value) });
            }
            "font-stretch" if value == "normal" => (),
            "vertical-align" if value == "baseline" => (),
            "xfa-spacerun" if value == "yes" => (),
            _ => return Err(RcRefusal::Value),
        }
    }
    Ok(steps)
}

/// Parses decoded `/RC` text, with the steps taken whether it parses or refuses (see the module notes).
pub(crate) fn parse_rich_text_counted(input: &str) -> (Result<RichText, RcRefusal>, usize) {
    let mut parser = Parser { input, at: 0, steps: 0, stack: [EMPTY_FRAME; MAX_RC_DEPTH], depth: 0, elements: 0, runs: 0, root: Root::Before, paragraphs: Vec::new() };
    let result = parser.parse();
    (result, parser.steps)
}

/// Parses decoded `/RC` text into typed runs, or refuses (see the module notes).
pub(crate) fn parse_rich_text(input: &str) -> Result<RichText, RcRefusal> { parse_rich_text_counted(input).0 }

/// The standard font a family, weight and slant name; `None` for `Family::Other`.
fn standard_font(family: Family, bold: bool, italic: bool) -> Option<StandardFont> {
    use StandardFont as F;
    Some(match (family, bold, italic) {
        (Family::Helvetica, false, false) => F::Helvetica, (Family::Helvetica, true, false) => F::HelveticaBold, (Family::Helvetica, false, true) => F::HelveticaOblique, (Family::Helvetica, true, true) => F::HelveticaBoldOblique,
        (Family::Times, false, false) => F::TimesRoman, (Family::Times, true, false) => F::TimesBold, (Family::Times, false, true) => F::TimesItalic, (Family::Times, true, true) => F::TimesBoldItalic,
        (Family::Courier, false, false) => F::Courier, (Family::Courier, true, false) => F::CourierBold, (Family::Courier, false, true) => F::CourierOblique, (Family::Courier, true, true) => F::CourierBoldOblique,
        (Family::Other, ..) => return None,
    })
}

/// The family, weight and slant of a standard font; `None` for Symbol and ZapfDingbats.
fn font_parts(font: StandardFont) -> Option<(&'static str, bool, bool)> {
    use StandardFont as F;
    Some(match font {
        F::Helvetica => ("Helvetica", false, false), F::HelveticaBold => ("Helvetica", true, false), F::HelveticaOblique => ("Helvetica", false, true), F::HelveticaBoldOblique => ("Helvetica", true, true),
        F::TimesRoman => ("Times", false, false), F::TimesBold => ("Times", true, false), F::TimesItalic => ("Times", false, true), F::TimesBoldItalic => ("Times", true, true),
        F::Courier => ("Courier", false, false), F::CourierBold => ("Courier", true, false), F::CourierOblique => ("Courier", false, true), F::CourierBoldOblique => ("Courier", true, true),
        F::Symbol | F::ZapfDingbats => return None,
    })
}

/// A `/DA` size in ten-thousandths of a point, when it is finite and below 1,000.
fn size_units(size: f32) -> Option<u32> { (size.is_finite() && (0.0..1_000.0).contains(&size)).then(|| (f64::from(size) * 10_000.0).round() as u32) }

/// A `/DA` colour as bytes, `round(c * 255)`; gray becomes three equal bytes. No colour gives `None`.
fn colour_bytes(colour: &[f32]) -> Option<[u8; 3]> {
    let byte = |value: f32| (value.is_finite() && (0.0..=1.0).contains(&value)).then(|| (value * 255.0).round() as u8);
    match colour { [gray] => { let gray = byte(*gray)?; Some([gray; 3]) } [red, green, blue] => Some([byte(*red)?, byte(*green)?, byte(*blue)?]), _ => None }
}

fn rc_align(align: Align) -> RcAlign { match align { Align::Left => RcAlign::Left, Align::Centre => RcAlign::Center, Align::Right => RcAlign::Right } }

/// The T6 gate with its step count: one uniform style equal to the typed `/DA` and `/Q` (a paragraph with no
/// `text-align` is left-aligned, CSS's initial value), no decoration, and text equal to `contents` (paragraphs joined with LF). One pass over the runs and one over the text, so linear.
pub(crate) fn rc_gate_counted(rich: &RichText, da: &DefaultAppearance, q: Align, contents: &str) -> (bool, usize) {
    let mut steps = 0usize;
    let Some(style) = rich.paragraphs.iter().flat_map(|paragraph| paragraph.runs.first()).map(|run| run.style).next() else { return (false, 1) };
    let matches_da = style.family.and_then(|family| standard_font(family, style.bold, style.italic)) == Some(da.font.font)
        && style.size.is_some() && style.size == size_units(da.size)
        && style.colour.is_some() && style.colour == colour_bytes(&da.colour)
        && style.decoration == Decoration::None;
    if !matches_da { return (false, 1); }
    let (align, contents) = (rc_align(q), contents.as_bytes());
    let mut at = 0usize;
    for (index, paragraph) in rich.paragraphs.iter().enumerate() {
        steps += 1;
        if paragraph.align.unwrap_or(RcAlign::Left) != align { return (false, steps); }
        if index > 0 {
            if contents.get(at) != Some(&b'\n') { return (false, steps); }
            at += 1;
        }
        for run in &paragraph.runs {
            steps += 1 + run.text.len();
            if run.style != style || !contents[at..].starts_with(run.text.as_bytes()) { return (false, steps); }
            at += run.text.len();
        }
    }
    (at == contents.len(), steps)
}

/// The T6 gate (see `rc_gate_counted`).
pub(crate) fn rc_uniform_matches(rich: &RichText, da: &DefaultAppearance, q: Align, contents: &str) -> bool { rc_gate_counted(rich, da, q, contents).0 }

/// Writes `/RC` for `text` from typed values only, with its step count: the fixed `body` (the two exact namespaces,
/// `xfa:spec="2.0.2"`, no `xfa:APIVersion`), one `style` built from the enums, one `<p dir="ltr">` per line, and
/// the text with `&`, `<` and `>` escaped and every non-ASCII character as a decimal Unicode reference, so the result
/// is ASCII. Refuses past 8 KiB, 256 paragraphs or 256 runs, and unless the result parses back to the canonical
/// typed form and passes the gate with `text` as `/Contents`.
pub(crate) fn write_rich_text_counted(text: &str, da: &DefaultAppearance, q: Align) -> Result<(String, usize), RcRefusal> {
    use std::fmt::Write as _;
    let (family, bold, italic) = font_parts(da.font.font).ok_or(RcRefusal::Value)?;
    let size = size_units(da.size).ok_or(RcRefusal::Value)?;
    let [red, green, blue] = colour_bytes(&da.colour).ok_or(RcRefusal::Value)?;
    let size = if size % 10_000 == 0 { format!("{}", size / 10_000) } else { format!("{}.{:04}", size / 10_000, size % 10_000).trim_end_matches('0').to_owned() };
    let align = match q { Align::Left => "left", Align::Centre => "center", Align::Right => "right" };
    let mut out = format!(
        "<?xml version=\"1.0\"?><body xmlns=\"{XHTML}\" xmlns:xfa=\"{XFA}\" xfa:spec=\"2.0.2\" style=\"font-family:{family};font-weight:{};font-style:{};font-size:{size}pt;color:#{red:02x}{green:02x}{blue:02x};text-align:{align}\">",
        if bold { "bold" } else { "normal" }, if italic { "italic" } else { "normal" },
    );
    let mut steps = out.len();
    for (index, line) in text.split('\n').enumerate() {
        if index == MAX_RC_PARAGRAPHS { return Err(RcRefusal::TooManyParagraphs); }
        out.push_str("<p dir=\"ltr\">");
        for character in line.chars() {
            steps += 1;
            match character {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                ' '..='~' => out.push(character),
                _ if !character.is_ascii() && text_character(character) => { let _ = write!(out, "&#{};", u32::from(character)); }
                _ => return Err(RcRefusal::Text),
            }
            if out.len() > MAX_RC_BYTES { return Err(RcRefusal::TooLong); }
        }
        out.push_str("</p>");
    }
    out.push_str("</body>");
    if out.len() > MAX_RC_BYTES { return Err(RcRefusal::TooLong); }
    let (parsed, parse_steps) = parse_rich_text_counted(&out);
    let parsed = parsed?;
    let (passes, gate_steps) = rc_gate_counted(&parsed, da, q, text);
    steps += out.len() + parse_steps + gate_steps;
    if !passes { return Err(RcRefusal::NotUniform); }
    Ok((out, steps))
}

/// Writes `/RC` for `text` (see `write_rich_text_counted`).
pub(crate) fn write_rich_text(text: &str, da: &DefaultAppearance, q: Align) -> Result<String, RcRefusal> { write_rich_text_counted(text, da, q).map(|(out, _)| out) }

/// One fuzz input: the bytes as an `/RC` string, through decode, parse, gate and writer, checking the properties of
/// SM7's 3b ruling. Panics on a broken property; shaped so a cargo-fuzz target is a 3-line wrapper.
#[allow(dead_code, reason = "used by the tests and by a fuzz target")]
pub(crate) fn fuzz_one(bytes: &[u8]) {
    let Ok(text) = rc_text_string(bytes) else {
        assert!(bytes.len() <= MAX_RC_BYTES || rc_text_string(bytes) == Err(RcRefusal::TooLong), "over 8 KiB must refuse as too long");
        return;
    };
    let first = parse_rich_text_counted(&text);
    let second = parse_rich_text_counted(&text);
    assert_eq!(first, second, "parsing is deterministic");
    let (first, steps) = first;
    assert!(steps <= STEP_FACTOR * text.len() + STEP_SLACK, "{steps} steps for {} bytes, refused or not", text.len());
    let rich = match first { Ok(rich) => rich, Err(refusal) => { assert_ne!(refusal, RcRefusal::NotUniform); return; } };
    assert!(rich.paragraphs.len() <= MAX_RC_PARAGRAPHS);
    let runs: Vec<&RichRun> = rich.paragraphs.iter().flat_map(|paragraph| &paragraph.runs).collect();
    assert!(runs.len() <= MAX_RC_RUNS);
    assert!(runs.iter().all(|run| !run.text.is_empty() && run.text.chars().all(text_character)), "runs hold only allowed characters");
    assert!(runs.iter().map(|run| run.text.len()).sum::<usize>() <= text.len(), "output never larger than input");
    let Some(style) = runs.first().map(|run| run.style) else { return };
    let (Some(family), Some(size), Some(colour)) = (style.family, style.size, style.colour) else { return };
    let Some(font) = standard_font(family, style.bold, style.italic) else { return };
    let da = DefaultAppearance { font: crate::annotation_freetext::DaFont { font, alias: false }, size: size as f32 / 10_000.0, colour: colour.iter().map(|byte| f32::from(*byte) / 255.0).collect() };
    let contents: String = rich.paragraphs.iter().map(|paragraph| paragraph.runs.iter().map(|run| run.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n");
    for q in [Align::Left, Align::Centre, Align::Right] {
        let (passes, gate_steps) = rc_gate_counted(&rich, &da, q, &contents);
        assert!(gate_steps <= STEP_FACTOR * text.len() + STEP_SLACK);
        if !passes { continue; }
        fuzz_writer(&contents, &da, q);
    }
}

/// The writer's properties for one text and appearance: either a refusal, or ASCII output within the limits that
/// parses back to the canonical typed form, passes the gate, and writes itself again unchanged.
#[allow(dead_code, reason = "used by the tests and by a fuzz target")]
pub(crate) fn fuzz_writer(text: &str, da: &DefaultAppearance, q: Align) {
    let Ok((out, steps)) = write_rich_text_counted(text, da, q) else { return };
    assert!(out.is_ascii() && out.len() <= MAX_RC_BYTES);
    assert!(steps <= STEP_FACTOR * (text.len() + out.len()) + STEP_SLACK, "writer steps {steps}");
    let parsed = parse_rich_text(&out).expect("written /RC parses");
    let (family, bold, italic) = font_parts(da.font.font).expect("standard font");
    let family = match family { "Helvetica" => Family::Helvetica, "Times" => Family::Times, _ => Family::Courier };
    let style = RunStyle { family: Some(family), bold, italic, size: size_units(da.size), colour: colour_bytes(&da.colour), decoration: Decoration::None };
    let canonical = RichText { paragraphs: text.split('\n').map(|line| RichParagraph { align: Some(rc_align(q)), runs: if line.is_empty() { Vec::new() } else { vec![RichRun { text: line.to_owned(), style }] } }).collect() };
    assert_eq!(parsed, canonical, "written /RC parses back to the canonical form");
    assert!(rc_uniform_matches(&parsed, da, q, text), "written /RC passes the gate");
    assert_eq!(write_rich_text(text, da, q).as_deref(), Ok(out.as_str()), "the writer is deterministic");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation_freetext::DaFont;

    const HEAD: &str = "<?xml version=\"1.0\"?><body xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:APIVersion=\"Acrobat:11.0.23\" xfa:spec=\"2.0.2\" style=\"font-size:12.0pt;text-align:left;color:#000000;font-weight:normal;font-style:normal;font-family:Helvetica,sans-serif;font-stretch:normal\">";

    /// A synthetic, Acrobat-shaped `/RC` (written from the spec shape, never copied from a file) around `inner`.
    fn rc(inner: &str) -> String { format!("{HEAD}{inner}</body>") }

    fn helv() -> DefaultAppearance { DefaultAppearance { font: DaFont { font: StandardFont::Helvetica, alias: true }, size: 12.0, colour: vec![0.0] } }

    fn refusal(input: &str) -> RcRefusal { parse_rich_text(input).expect_err(input) }

    fn style(family: Family, bold: bool, italic: bool) -> RunStyle { RunStyle { family: Some(family), bold, italic, size: Some(120_000), colour: Some([0, 0, 0]), decoration: Decoration::None } }

    #[test]
    fn an_acrobat_shaped_uniform_box_parses_and_passes_the_gate() {
        let rich = parse_rich_text(&rc("<p dir=\"ltr\"><span style=\"font-family:Helvetica\">Hello world</span></p><p dir=\"ltr\">Second line</p>")).unwrap();
        assert_eq!(rich, RichText { paragraphs: vec![
            RichParagraph { align: Some(RcAlign::Left), runs: vec![RichRun { text: "Hello world".into(), style: style(Family::Helvetica, false, false) }] },
            RichParagraph { align: Some(RcAlign::Left), runs: vec![RichRun { text: "Second line".into(), style: style(Family::Helvetica, false, false) }] },
        ] });
        assert!(rc_uniform_matches(&rich, &helv(), Align::Left, "Hello world\nSecond line"));
    }

    #[test]
    fn prolog_rows() {
        for accepted in ["", "<?xml version=\"1.0\"?>", "<?xml version='1.0'?>", "<?xml version=\"1.0\" encoding=\"UTF-8\"?>", "<?xml version=\"1.0\" encoding=\"utf-16\"?>", "<?xml version=\"1.0\" ?>"] {
            assert!(parse_rich_text(&format!("{accepted}<body xmlns=\"http://www.w3.org/1999/xhtml\"><p>x</p></body>")).is_ok(), "{accepted}");
        }
        let body = "<body xmlns=\"http://www.w3.org/1999/xhtml\"><p>x</p></body>";
        for (prolog, expected) in [
            ("<?xml version=\"1.1\"?>", RcRefusal::ProcessingInstruction), ("<?xml encoding=\"UTF-8\"?>", RcRefusal::ProcessingInstruction),
            ("<?xml version=\"1.0\" encoding=\"latin1\"?>", RcRefusal::ProcessingInstruction), ("<?xml version=\"1.0\" standalone=\"yes\"?>", RcRefusal::ProcessingInstruction),
            ("<?xml version=\"1.0\" version=\"1.0\"?>", RcRefusal::ProcessingInstruction), ("<?xml-stylesheet href=\"x\"?>", RcRefusal::ProcessingInstruction),
            (" <?xml version=\"1.0\"?>", RcRefusal::ProcessingInstruction), ("<!DOCTYPE body>", RcRefusal::Doctype), ("<!ENTITY a \"b\">", RcRefusal::Doctype),
            ("<!-- c -->", RcRefusal::Comment), ("<?php x ?>", RcRefusal::ProcessingInstruction), ("x", RcRefusal::Text),
        ] {
            assert_eq!(refusal(&format!("{prolog}{body}")), expected, "{prolog}");
        }
        assert_eq!(refusal(&format!("{body}<?x?>")), RcRefusal::ProcessingInstruction);
        assert_eq!(refusal(&format!("{body}x")), RcRefusal::Text);
        assert_eq!(refusal(&format!("{body}<body xmlns=\"http://www.w3.org/1999/xhtml\"></body>")), RcRefusal::Element);
        assert_eq!(refusal("<body xmlns=\"http://www.w3.org/1999/xhtml\"><p>x</p>"), RcRefusal::Malformed);
        assert_eq!(refusal(""), RcRefusal::Malformed);
    }

    #[test]
    fn element_rows() {
        assert!(parse_rich_text(&rc("<p><span>a</span><b>b</b><i>c</i><span><b><i>d</i></b></span></p><p/>")).is_ok());
        for (inner, expected) in [
            ("<br/>", RcRefusal::Element), ("<p><br/></p>", RcRefusal::Element), ("<div>x</div>", RcRefusal::Element), ("<P>x</P>", RcRefusal::Element),
            ("<xhtml:p>x</xhtml:p>", RcRefusal::Element), ("<p><p>x</p></p>", RcRefusal::Element), ("<span>x</span>", RcRefusal::Element), ("<b>x</b>", RcRefusal::Element),
            ("<p><body>x</body></p>", RcRefusal::Element), ("<p>x</span>", RcRefusal::Malformed), ("<p>x", RcRefusal::Malformed), ("<p>x</p></p>", RcRefusal::Malformed),
            ("<p><![CDATA[x]]></p>", RcRefusal::Cdata), ("<p><!-- c --></p>", RcRefusal::Comment), ("<p><?pi?></p>", RcRefusal::ProcessingInstruction),
            ("<p><xi:include href=\"x\"/></p>", RcRefusal::Element), ("<img src=\"x\" onerror=\"y\"/>", RcRefusal::Element), ("<p><a href=\"javascript:x\">y</a></p>", RcRefusal::Element),
        ] {
            assert_eq!(refusal(&rc(inner)), expected, "{inner}");
        }
    }

    #[test]
    fn attribute_rows() {
        for accepted in ["<p dir=\"ltr\">x</p>", "<p dir='ltr' style=\"text-align:center\">x</p>", "<p><span style=\"color:#ff0000\">x</span></p>"] { assert!(parse_rich_text(&rc(accepted)).is_ok(), "{accepted}"); }
        for (inner, expected) in [
            ("<p dir=\"rtl\">x</p>", RcRefusal::Value), ("<p dir=\"auto\">x</p>", RcRefusal::Value), ("<p class=\"a\">x</p>", RcRefusal::Attribute),
            ("<p xml:space=\"preserve\">x</p>", RcRefusal::Attribute), ("<p xml:lang=\"en\">x</p>", RcRefusal::Attribute), ("<p dir=\"ltr\" dir=\"ltr\">x</p>", RcRefusal::Attribute),
            ("<p dir=ltr>x</p>", RcRefusal::Malformed), ("<p dir>x</p>", RcRefusal::Malformed), ("<p dir=\"ltr\"style=\"\">x</p>", RcRefusal::Malformed),
            ("<p><b style=\"color:#000\">x</b></p>", RcRefusal::Attribute), ("<p><span dir=\"ltr\">x</span></p>", RcRefusal::Attribute),
            ("<p style=\"font-family:&quot;Helvetica&quot;\">x</p>", RcRefusal::Value), ("<p dir=\"l&#116;r\">x</p>", RcRefusal::Value), ("<p dir=\"<\">x</p>", RcRefusal::Value),
            ("<p onclick=\"x\">x</p>", RcRefusal::Attribute), ("<p dir=\"ltr", RcRefusal::Value),
        ] {
            assert_eq!(refusal(&rc(inner)), expected, "{inner}");
        }
        let body = |attributes: &str| format!("<body {attributes}><p>x</p></body>");
        assert!(parse_rich_text(&body("xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:APIVersion=\"Any:1\" xfa:spec=\"2.0.2\"")).is_ok());
        for (attributes, expected) in [
            ("", RcRefusal::Attribute), ("xmlns=\"http://www.w3.org/1999/XHTML\"", RcRefusal::Value), ("xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"x\"", RcRefusal::Value),
            ("xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:svg=\"http://www.w3.org/2000/svg\"", RcRefusal::Attribute),
            ("xmlns=\"http://www.w3.org/1999/xhtml\" xfa:contentType=\"text/html\"", RcRefusal::Attribute), ("xmlns=\"http://www.w3.org/1999/xhtml\" xsi:schemaLocation=\"x\"", RcRefusal::Attribute),
            ("xmlns=\"http://www.w3.org/1999/xhtml\" xml:base=\"x\"", RcRefusal::Attribute),
            ("xmlns=\"http://www.w3.org/1999/xhtml\" xfa:APIVersion=\"a&amp;b\"", RcRefusal::Value),
            ("xmlns=\"http://www.w3.org/1999/xhtml\" xfa:APIVersion=\"a&lt;b\"", RcRefusal::Value),
            (format!("xmlns=\"http://www.w3.org/1999/xhtml\" xfa:APIVersion=\"{}\"", "a".repeat(MAX_RC_API_VERSION + 1)).as_str(), RcRefusal::Value),
            (format!("xmlns=\"http://www.w3.org/1999/xhtml\" xfa:spec=\"{}\"", "1".repeat(MAX_RC_SPEC + 1)).as_str(), RcRefusal::Value),
            (format!("xmlns=\"http://www.w3.org/1999/xhtml\" {}=\"x\"", "a".repeat(MAX_RC_ATTRIBUTE_NAME + 1)).as_str(), RcRefusal::Attribute),
        ] {
            assert_eq!(refusal(&body(attributes)), expected, "{attributes}");
        }
        assert!(parse_rich_text(&body(&format!("xmlns=\"http://www.w3.org/1999/xhtml\" xfa:APIVersion=\"{}\"", "a".repeat(MAX_RC_API_VERSION)))).is_ok());
        let many = (0..MAX_RC_ATTRIBUTES).map(|index| format!(" a{index}=\"x\"")).collect::<String>();
        assert_eq!(refusal(&rc(&format!("<p{many}>x</p>"))), RcRefusal::Attribute, "unknown before the count");
    }

    #[test]
    fn css_rows() {
        let run = |css: &str| {
            let quote = if css.contains('"') { '\'' } else { '"' };
            parse_rich_text(&rc(&format!("<p><span style={quote}{css}{quote}>x</span></p>"))).map(|rich| rich.paragraphs[0].runs[0].style)
        };
        let accept = |css: &str| run(css).unwrap_or_else(|refusal| panic!("{css}: {refusal:?}"));
        assert_eq!(accept("font-family:Times").family, Some(Family::Times));
        assert_eq!(accept("font-family:'Times-Roman', serif").family, Some(Family::Times));
        assert_eq!(accept("font-family:\"Courier\"").family, Some(Family::Courier));
        assert_eq!(accept("font-family:Myriad Pro").family, Some(Family::Other));
        assert_eq!(accept("font-family:HELVETICA").family, Some(Family::Helvetica));
        assert!(accept("font-weight:bold").bold && accept("font-weight:700").bold && !accept("font-weight:400").bold);
        assert!(accept("font-style:italic").italic && accept("font-style:oblique").italic && !accept("font-style:normal").italic);
        assert_eq!(accept("font-size:9pt").size, Some(90_000));
        assert_eq!(accept("font-size:10.5pt").size, Some(105_000));
        assert_eq!(accept("font-size:123.4567pt").size, Some(1_234_567));
        assert_eq!(accept("color:#FF8000").colour, Some([255, 128, 0]));
        assert_eq!(accept("color:#f80").colour, Some([255, 136, 0]));
        assert_eq!(accept("text-decoration:underline").decoration, Decoration::Underline);
        assert_eq!(accept("text-decoration:line-through").decoration, Decoration::LineThrough);
        for css in ["font-stretch:normal", "vertical-align:baseline", "xfa-spacerun:yes", "  color : #000 ; ;", ""] { accept(css); }
        for (css, expected) in [
            ("font:12pt Helvetica", RcRefusal::Property), ("letter-spacing:0", RcRefusal::Property), ("Color:#000", RcRefusal::Property), ("color:#000;color:#000", RcRefusal::Property),
            ("text-align:left", RcRefusal::Property), ("color", RcRefusal::Malformed), ("color:rgb(0,0,0)", RcRefusal::Value), ("color:#00", RcRefusal::Value), ("color:black", RcRefusal::Value),
            ("font-size:12px", RcRefusal::Value), ("font-size:12", RcRefusal::Value), ("font-size:1234pt", RcRefusal::Value), ("font-size:1.23456pt", RcRefusal::Value), ("font-size:12.pt", RcRefusal::Value), ("font-size:-1pt", RcRefusal::Value),
            ("font-weight:600", RcRefusal::Value), ("font-weight:BOLD", RcRefusal::Value), ("font-style:slanted", RcRefusal::Value), ("text-decoration:overline", RcRefusal::Value),
            ("font-stretch:condensed", RcRefusal::Value), ("vertical-align:super", RcRefusal::Value), ("xfa-spacerun:no", RcRefusal::Value),
            ("font-family:'Helvetica", RcRefusal::Value), ("font-family:'Helvetica''", RcRefusal::Value), ("font-family:\"a,b\"", RcRefusal::Value), ("font-family:a;b", RcRefusal::Malformed),
            ("font-family:He'lv", RcRefusal::Value), ("font-family:a,b,c,d,e,f,g,h,i", RcRefusal::Value), ("font-family:", RcRefusal::Value), ("font-family:x_y", RcRefusal::Value),
            ("color:#000 !important", RcRefusal::Value), ("font-family:url", RcRefusal::Value), ("font-family:Varela", RcRefusal::Value), ("color:expression", RcRefusal::Value),
            ("color:#000\\9", RcRefusal::Value), ("color:#000/*x*/", RcRefusal::Value), ("@import x", RcRefusal::Value), ("color:\t#000", RcRefusal::Value),
        ] {
            assert_eq!(run(css), Err(expected), "{css}");
        }
        let declarations = |count: usize| (0..count).map(|_| "font-stretch:normal").collect::<Vec<_>>().join(";");
        assert_eq!(run(&declarations(MAX_RC_DECLARATIONS + 1)), Err(RcRefusal::Property), "a repeat refuses before the count");
        assert_eq!(run(&format!("font-family:{}", "a".repeat(MAX_RC_CSS_VALUE + 1))), Err(RcRefusal::Value));
        assert_eq!(run(&format!("font-family:{}", "a".repeat(MAX_RC_CSS_VALUE))).map(|style| style.family), Ok(Some(Family::Other)));
        assert_eq!(run(&format!("font-family:a{}", ";".repeat(MAX_RC_STYLE))), Err(RcRefusal::Value), "style over 1 KiB");
        let p_align = |css: &str| parse_rich_text(&rc(&format!("<p style=\"{css}\">x</p>"))).map(|rich| rich.paragraphs[0].align);
        assert_eq!(p_align("text-align:center"), Ok(Some(RcAlign::Center)));
        assert_eq!(p_align("text-align:justify"), Ok(Some(RcAlign::Justify)));
        assert_eq!(p_align("text-align:start"), Err(RcRefusal::Value));
        let distinct = ["font-family:Helvetica", "font-weight:normal", "font-style:normal", "font-size:9pt", "color:#000", "text-decoration:none", "font-stretch:normal", "vertical-align:baseline", "xfa-spacerun:yes"];
        assert!(run(&distinct.join(";")).is_ok());
    }

    #[test]
    fn entity_rows() {
        let text = |inner: &str| parse_rich_text(&rc(&format!("<p>{inner}</p>"))).map(|rich| rich.paragraphs[0].runs.iter().map(|run| run.text.clone()).collect::<String>());
        assert_eq!(text("&amp;&lt;&gt;&quot;&apos;"), Ok("&<>\"'".into()));
        assert_eq!(text("&#65;&#x41;"), Ok("AA".into()));
        assert_eq!(text("&#8364;&#x20ac;&#x20AC;&#0000065;&#x000041;"), Ok("\u{20ac}\u{20ac}\u{20ac}AA".into()));
        assert_eq!(text("&#233;"), Ok("\u{e9}".into()));
        for (inner, expected) in [
            ("&nbsp;", RcRefusal::Entity), ("&eacute;", RcRefusal::Entity), ("&AMP;", RcRefusal::Entity), ("&#X41;", RcRefusal::Entity), ("&#x;", RcRefusal::Entity), ("&#;", RcRefusal::Entity),
            ("&#00000065;", RcRefusal::Entity), ("&#x0000041;", RcRefusal::Entity), ("&#0;", RcRefusal::Entity), ("&#xD800;", RcRefusal::Entity), ("&#x110000;", RcRefusal::Entity),
            ("&#9;", RcRefusal::Entity), ("&#10;", RcRefusal::Entity), ("&#13;", RcRefusal::Entity), ("&#128;", RcRefusal::Entity), ("&#x9F;", RcRefusal::Entity), ("&#x4E2D;", RcRefusal::Entity),
            ("&#x202E;", RcRefusal::Entity), ("&amp", RcRefusal::Entity), ("& x", RcRefusal::Entity), ("&", RcRefusal::Entity), ("&#x10FFFFF;", RcRefusal::Entity), ("&#-1;", RcRefusal::Entity),
        ] {
            assert_eq!(text(inner), Err(expected), "{inner}");
        }
    }

    #[test]
    fn text_rows() {
        let text = |inner: &str| parse_rich_text(&rc(inner)).map(|rich| rich.paragraphs.iter().map(|paragraph| paragraph.runs.iter().map(|run| run.text.clone()).collect::<String>()).collect::<Vec<_>>());
        assert_eq!(text("\n <p>  two  spaces </p>\r\n\t<p></p>"), Ok(vec!["  two  spaces ".into(), String::new()]));
        assert_eq!(text("<p>caf\u{e9} \u{20ac}5 \u{2019}</p>"), Ok(vec!["caf\u{e9} \u{20ac}5 \u{2019}".into()]));
        for (inner, expected) in [
            ("<p>a\tb</p>", RcRefusal::Text), ("<p>a\nb</p>", RcRefusal::Text), ("<p>a\rb</p>", RcRefusal::Text), ("<p>\n<span>a</span></p>", RcRefusal::Text),
            ("<p>\u{4e2d}</p>", RcRefusal::Text), ("<p>\u{202e}</p>", RcRefusal::Text), ("<p>\u{85}</p>", RcRefusal::Text), ("<p>\u{7f}</p>", RcRefusal::Text), ("x<p>a</p>", RcRefusal::Text),
            ("<p>a</p>x", RcRefusal::Text),
        ] {
            assert_eq!(text(inner).map(|_| ()), Err(expected), "{inner:?}");
        }
        let nul = rc(&format!("<p>{}</p>", char::from(0u8)));
        assert_eq!(refusal(&nul), RcRefusal::Text);
    }

    #[test]
    fn run_merging_and_styles() {
        let rich = parse_rich_text(&rc("<p>a<span>b</span><b>c</b><b>d</b><i><b>e</b></i></p>")).unwrap();
        let runs: Vec<(&str, bool, bool)> = rich.paragraphs[0].runs.iter().map(|run| (run.text.as_str(), run.style.bold, run.style.italic)).collect();
        assert_eq!(runs, vec![("ab", false, false), ("cd", true, false), ("e", true, true)]);
        assert!(!rc_uniform_matches(&rich, &helv(), Align::Left, "abcde"), "mixed runs never pass");
    }

    #[test]
    fn limit_rows() {
        let deep = |depth: usize| rc(&format!("<p>{}x{}</p>", "<span>".repeat(depth - 2), "</span>".repeat(depth - 2)));
        assert!(parse_rich_text(&deep(MAX_RC_DEPTH)).is_ok());
        assert_eq!(refusal(&deep(MAX_RC_DEPTH + 1)), RcRefusal::TooDeep);
        let runs = |count: usize| rc(&format!("<p>{}</p>", (0..count).map(|index| if index % 2 == 0 { "<b>x</b>" } else { "<i>x</i>" }).collect::<String>()));
        assert!(parse_rich_text(&runs(MAX_RC_RUNS)).is_ok());
        assert_eq!(refusal(&runs(MAX_RC_RUNS + 1)), RcRefusal::TooManyRuns);
        let paragraphs = |count: usize| rc(&"<p/>".repeat(count));
        assert!(parse_rich_text(&paragraphs(MAX_RC_PARAGRAPHS)).is_ok());
        assert_eq!(refusal(&paragraphs(MAX_RC_PARAGRAPHS + 1)), RcRefusal::TooManyParagraphs);
        let elements = rc(&format!("<p>{}</p>", "<b/>".repeat(MAX_RC_ELEMENTS)));
        assert_eq!(refusal(&elements), RcRefusal::TooManyElements);
        let exact = |length: usize| { let head = rc("<p>"); let filler = length - head.len() - "</p></body>".len() + "</body>".len(); format!("{}{}</p></body>", &head[..head.len() - "</body>".len()], "x".repeat(filler)) };
        assert_eq!(exact(MAX_RC_BYTES).len(), MAX_RC_BYTES);
        assert!(parse_rich_text(&exact(MAX_RC_BYTES)).is_ok());
        assert_eq!(refusal(&exact(MAX_RC_BYTES + 1)), RcRefusal::TooLong);
        assert_eq!(rc_text_string(&vec![b' '; MAX_RC_BYTES + 1]), Err(RcRefusal::TooLong));
        assert!(rc_text_string(&vec![b' '; MAX_RC_BYTES]).is_ok());
        let mut utf16 = vec![0xfe, 0xff];
        utf16.extend("<p>".encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(rc_text_string(&utf16), Ok("<p>".into()));
        assert_eq!(rc_text_string(&[0xfe, 0xff, 0xd8, 0x00]), Err(RcRefusal::Encoding), "lone surrogate");
        assert_eq!(rc_text_string(&[0xfe, 0xff, 0x00]), Err(RcRefusal::Encoding), "odd length");
        assert_eq!(rc_text_string(&[0xef, 0xbb, 0xbf, 0xff]), Err(RcRefusal::Encoding));
        assert_eq!(rc_text_string(&[0x9f]), Err(RcRefusal::Encoding), "undefined PDFDocEncoding byte");
    }

    #[test]
    fn steps_stay_linear_on_the_worst_cases() {
        let elements = format!("<p>{}</p>", "<span></span>".repeat(500));
        let deep = format!("<p>{}</p>", format!("{}x{}", "<span>".repeat(MAX_RC_DEPTH - 2), "</span>".repeat(MAX_RC_DEPTH - 2)).repeat(80));
        let entities = format!("<p>{}</p>", "&#x20ac;".repeat(900));
        let style = format!("<p>{}</p>", "<span style=\"font-family:'a',b,c,d,e,f,g,h;color:#000;font-size:1.5pt\">x</span>".repeat(80));
        let runs = format!("<p>{}</p>", "<b>x</b><i>y</i>".repeat(128));
        let room = MAX_RC_BYTES - rc("<p></p>").len();
        let ascii = format!("<p>{}</p>", "x".repeat(room));
        let two_byte = format!("<p>{}</p>", "\u{e9}".repeat(room / 2));
        for inner in [elements, deep, entities, style, runs, ascii, two_byte] {
            let input = rc(&inner);
            assert!(input.len() <= MAX_RC_BYTES);
            let (parsed, steps) = parse_rich_text_counted(&input);
            let rich = parsed.unwrap_or_else(|refusal| panic!("{refusal:?} at {} bytes", input.len()));
            eprintln!("worst case: {steps} steps for {} bytes ({:.2} per byte)", input.len(), steps as f64 / input.len() as f64);
            assert!(steps <= STEP_FACTOR * input.len() + STEP_SLACK, "{steps} steps for {} bytes", input.len());
            let contents: String = rich.paragraphs.iter().map(|paragraph| paragraph.runs.iter().map(|run| run.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n");
            let (_, gate_steps) = rc_gate_counted(&rich, &helv(), Align::Left, &contents);
            assert!(gate_steps <= STEP_FACTOR * input.len() + STEP_SLACK, "gate: {gate_steps} steps for {} bytes", input.len());
            let unclosed = &input[..input.len() - "</body>".len()];
            let (refused, steps) = parse_rich_text_counted(unclosed);
            assert_eq!(refused, Err(RcRefusal::Malformed), "refusal path at {} bytes", unclosed.len());
            eprintln!("worst case refused: {steps} steps for {} bytes ({:.2} per byte)", unclosed.len(), steps as f64 / unclosed.len() as f64);
            assert!(steps <= STEP_FACTOR * unclosed.len() + STEP_SLACK, "refused: {steps} steps for {} bytes", unclosed.len());
        }
    }

    #[test]
    fn the_gate_needs_every_condition() {
        let one = |inner: &str| parse_rich_text(&rc(inner)).unwrap();
        let good = one("<p>Hi</p>");
        assert!(rc_uniform_matches(&good, &helv(), Align::Left, "Hi"));
        assert!(!rc_uniform_matches(&parse_rich_text(&rc("<p/>")).unwrap(), &helv(), Align::Left, ""), "no run");
        assert!(!rc_uniform_matches(&one("<p>H<b>i</b></p>"), &helv(), Align::Left, "Hi"), "two styles");
        assert!(!rc_uniform_matches(&good, &DefaultAppearance { font: DaFont { font: StandardFont::HelveticaBold, alias: false }, ..helv() }, Align::Left, "Hi"), "font");
        assert!(!rc_uniform_matches(&one("<p><span style=\"font-family:Arial\">Hi</span></p>"), &helv(), Align::Left, "Hi"), "other family");
        assert!(!rc_uniform_matches(&good, &DefaultAppearance { size: 11.0, ..helv() }, Align::Left, "Hi"), "size");
        assert!(!rc_uniform_matches(&parse_rich_text("<body xmlns=\"http://www.w3.org/1999/xhtml\" style=\"font-family:Helvetica;color:#000\"><p>Hi</p></body>").unwrap(), &helv(), Align::Left, "Hi"), "no size");
        assert!(!rc_uniform_matches(&good, &DefaultAppearance { colour: vec![0.0, 0.0, 1.0], ..helv() }, Align::Left, "Hi"), "colour");
        assert!(!rc_uniform_matches(&good, &DefaultAppearance { colour: Vec::new(), ..helv() }, Align::Left, "Hi"), "no /DA colour");
        assert!(rc_uniform_matches(&one("<p><span style=\"color:#0000ff\">Hi</span></p>"), &DefaultAppearance { colour: vec![0.0, 0.0, 1.0], ..helv() }, Align::Left, "Hi"));
        assert!(!rc_uniform_matches(&one("<p><span style=\"text-decoration:underline\">Hi</span></p>"), &helv(), Align::Left, "Hi"), "decoration");
        assert!(!rc_uniform_matches(&good, &helv(), Align::Centre, "Hi"), "alignment");
        assert!(!rc_uniform_matches(&one("<p style=\"text-align:justify\">Hi</p>"), &helv(), Align::Left, "Hi"), "justify");
        let unaligned = parse_rich_text("<body xmlns=\"http://www.w3.org/1999/xhtml\" style=\"font-family:Helvetica;font-size:12pt;color:#000\"><p>Hi</p></body>").unwrap();
        assert_eq!(unaligned.paragraphs[0].align, None);
        assert!(rc_uniform_matches(&unaligned, &helv(), Align::Left, "Hi"), "no text-align is left");
        assert!(!rc_uniform_matches(&unaligned, &helv(), Align::Centre, "Hi"), "no text-align is not centred");
        assert!(!rc_uniform_matches(&unaligned, &helv(), Align::Right, "Hi"), "no text-align is not right");
        assert!(!rc_uniform_matches(&good, &helv(), Align::Left, "Ho"), "text");
        assert!(!rc_uniform_matches(&good, &helv(), Align::Left, "Hi\n"), "trailing line");
        assert!(!rc_uniform_matches(&good, &helv(), Align::Left, "H"), "short text");
        assert!(rc_uniform_matches(&one("<p>a</p><p/><p>b</p>"), &helv(), Align::Left, "a\n\nb"), "an empty paragraph is a blank line");
        assert!(rc_uniform_matches(&one("<p>a&amp;b</p>"), &helv(), Align::Left, "a&b"));
    }

    #[test]
    fn the_writer_emits_typed_values_and_round_trips() {
        let da = DefaultAppearance { font: DaFont { font: StandardFont::TimesBoldItalic, alias: false }, size: 10.5, colour: vec![1.0, 0.5, 0.0] };
        let out = write_rich_text("a<b & c>\n\ncaf\u{e9} \u{20ac}", &da, Align::Centre).unwrap();
        assert_eq!(out, "<?xml version=\"1.0\"?><body xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\" xfa:spec=\"2.0.2\" style=\"font-family:Times;font-weight:bold;font-style:italic;font-size:10.5pt;color:#ff8000;text-align:center\"><p dir=\"ltr\">a&lt;b &amp; c&gt;</p><p dir=\"ltr\"></p><p dir=\"ltr\">caf&#233; &#8364;</p></body>");
        assert!(!out.contains("APIVersion"));
        fuzz_writer("a<b & c>\n\ncaf\u{e9} \u{20ac}", &da, Align::Centre);
        for text in ["", "\n", "\n\n"] { assert_eq!(write_rich_text(text, &helv(), Align::Left), Err(RcRefusal::NotUniform), "{text:?} has no run to prove the style"); }
        for text in ["a\tb", "a\rb", "\u{4e2d}", "\u{202e}", "\u{85}"] { assert_eq!(write_rich_text(text, &helv(), Align::Left), Err(RcRefusal::Text), "{text:?}"); }
        assert_eq!(write_rich_text("x", &DefaultAppearance { font: DaFont { font: StandardFont::Symbol, alias: false }, ..helv() }, Align::Left), Err(RcRefusal::Value));
        assert_eq!(write_rich_text("x", &DefaultAppearance { colour: Vec::new(), ..helv() }, Align::Left), Err(RcRefusal::Value));
        assert_eq!(write_rich_text(&"x\n".repeat(MAX_RC_PARAGRAPHS), &helv(), Align::Left), Err(RcRefusal::TooManyParagraphs));
        assert!(write_rich_text(&"x\n".repeat(MAX_RC_PARAGRAPHS - 1), &helv(), Align::Left).is_ok());
    }

    #[test]
    fn the_writer_refuses_past_8_kib_rather_than_truncate() {
        let head = write_rich_text("x", &helv(), Align::Left).unwrap().len() - 1;
        let fits = MAX_RC_BYTES - head;
        assert_eq!(write_rich_text(&"x".repeat(fits), &helv(), Align::Left).map(|out| out.len()), Ok(MAX_RC_BYTES));
        assert_eq!(write_rich_text(&"x".repeat(fits + 1), &helv(), Align::Left), Err(RcRefusal::TooLong));
        assert_eq!(write_rich_text(&"\u{20ac}".repeat(4_096), &helv(), Align::Left), Err(RcRefusal::TooLong), "4,096 non-ASCII characters at 7 bytes each");
        let euros = (MAX_RC_BYTES - head) / "&#8364;".len();
        assert!(write_rich_text(&"\u{20ac}".repeat(euros), &helv(), Align::Left).is_ok());
        assert_eq!(write_rich_text(&"\u{20ac}".repeat(euros + 1), &helv(), Align::Left), Err(RcRefusal::TooLong));
    }

    /// xorshift64, as in `structural_refs_tests.rs`: no `rand`, no `proptest`.
    struct Random(u64);
    impl Random {
        fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
        fn below(&mut self, bound: usize) -> usize { (self.next() % bound.max(1) as u64) as usize }
    }

    /// The synthetic seed corpus: accepted shapes and the hostile set of SM7 B1 and B2. Written here from the spec
    /// shape; no real file's `/RC` is ever copied in (E4).
    fn corpus() -> Vec<Vec<u8>> {
        let mut seeds: Vec<String> = vec![
            rc("<p dir=\"ltr\"><span style=\"font-family:Helvetica\">Hello world</span></p>"),
            rc("<p>a<b>b</b><i>c</i><span style=\"color:#f00;text-decoration:underline\">d</span></p><p/><p style=\"text-align:right\">e &amp; &#8364; &#x20ac;</p>"),
            "<body xmlns=\"http://www.w3.org/1999/xhtml\" style=\"font-family:Courier;font-size:9pt;color:#000\"><p>x</p></body>".into(),
            rc("<p><span style=\"font-family:'Times-Roman', serif;font-weight:700;font-style:oblique;font-size:123.4567pt;vertical-align:baseline;xfa-spacerun:yes\">t</span></p>"),
            "<!DOCTYPE body [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;&a;\">]><body xmlns=\"http://www.w3.org/1999/xhtml\"><p>&b;</p></body>".into(),
            "<!DOCTYPE body SYSTEM \"file:///etc/passwd\"><body/>".into(),
            rc("<p><img src=\"x\" onerror=\"alert(1)\"/><a href=\"javascript:alert(1)\">y</a></p>"),
            rc("<p><span style=\"color:red;background:url(javascript:x);width:expression(alert(1));--x:var(--y)\">z</span></p>"),
            rc("<p></style><style>@import 'x';</style>\u{202e}\u{2066}</p>"),
            rc("<p>&#0;&#xD800;&#x110000;&#128;&#9;&#65&#xxxxxxxxxxx;</p>"),
            rc(&format!("<p>{}x{}</p>", "<span>".repeat(7), "</span>".repeat(7))),
            rc(&"<p><b>x</b><i>y</i></p>".repeat(130)),
            rc("<p dir=\"ltr\" dir=\"rtl\" a=b <P></p><![CDATA[x]]><!-- y --><?z?>"),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><body xmlns=\"http://www.w3.org/1999/xhtml\"><p>x</p></body>".into(),
        ];
        seeds.push("x".repeat(MAX_RC_BYTES + 1));
        let mut bytes: Vec<Vec<u8>> = seeds.iter().map(|seed| seed.chars().map(|character| (0u8..=255).find(|byte| crate::annotations::pdfdoc(*byte) == Some(character)).unwrap_or(b'?')).collect()).collect();
        let utf16 = |text: &str| { let mut out = vec![0xfe, 0xff]; out.extend(text.encode_utf16().flat_map(u16::to_be_bytes)); out };
        bytes.push(utf16(&seeds[1]));
        bytes.push(utf16(&rc("<p>\u{4e2d}\u{d7ff}</p>")));
        bytes.push(vec![0xfe, 0xff, 0xd8, 0x00, 0x00, 0x3c]);
        let mut utf8 = vec![0xef, 0xbb, 0xbf];
        utf8.extend(seeds[0].as_bytes());
        bytes.push(utf8);
        bytes
    }

    const DICTIONARY: &[&[u8]] = &[b"<span", b"</span>", b"<p>", b"</p>", b"<b>", b"</b>", b"style=\"", b"color:#", b"font-size:", b"pt;", b"&#x", b"&#", b"&amp;", b";", b"\"", b"'", b">", b"/>", b"<!", b"]]>", b"<?", b"?>", b"<", b"&", b"\\", b"(", b" ", b"\n"];

    fn mutate(random: &mut Random, corpus: &[Vec<u8>], input: &mut Vec<u8>) {
        for _ in 0..=random.below(4) {
            let at = random.below(input.len() + 1);
            match random.below(8) {
                0 if !input.is_empty() => { let index = at.min(input.len() - 1); input[index] ^= 1 << random.below(8); }
                1 => input.insert(at, random.next() as u8),
                2 if at < input.len() => { input.remove(at); }
                3 => { let token = DICTIONARY[random.below(DICTIONARY.len())]; input.splice(at..at, token.iter().copied()); }
                4 => input.truncate(at),
                5 if at < input.len() => { let end = (at + random.below(64)).min(input.len()); let slice = input[at..end].to_vec(); input.splice(at..at, slice); }
                6 => { let other = &corpus[random.below(corpus.len())]; let from = random.below(other.len()); let to = (from + random.below(256)).min(other.len()); input.splice(at..at, other[from..to].iter().copied()); }
                _ => { let other = &corpus[random.below(corpus.len())]; *input = other.clone(); }
            }
        }
        input.truncate(MAX_RC_BYTES + 64);
    }

    fn fuzz(seed: u64, iterations: u64) {
        let corpus = corpus();
        let mut random = Random(seed | 1);
        let alphabet: Vec<char> = "aZ09 &<>\"'\n\t\r\u{e9}\u{20ac}\u{2019}\u{4e2d}\u{85}".chars().collect();
        for iteration in 0..iterations {
            let mut input = corpus[random.below(corpus.len())].clone();
            mutate(&mut random, &corpus, &mut input);
            let text: String = (0..random.below(40)).map(|_| alphabet[random.below(alphabet.len())]).collect();
            let font = [StandardFont::Helvetica, StandardFont::CourierBoldOblique, StandardFont::TimesItalic, StandardFont::ZapfDingbats][random.below(4)];
            let da = DefaultAppearance { font: DaFont { font, alias: false }, size: [4.0, 9.75, 12.0, 144.0, 0.0][random.below(5)], colour: [vec![0.0], vec![0.2, 0.4, 1.0], Vec::new()][random.below(3)].clone() };
            let q = [Align::Left, Align::Centre, Align::Right][random.below(3)];
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { fuzz_one(&input); fuzz_writer(&text, &da, q); }));
            if let Err(panic) = outcome {
                let hex: String = input.iter().map(|byte| format!("{byte:02x}")).collect();
                eprintln!("rich-text fuzz failure: seed {seed:#x}, iteration {iteration}, input {hex}, writer text {:?}, font {font:?}, q {q:?}", text.escape_unicode().to_string());
                std::panic::resume_unwind(panic);
            }
        }
    }

    /// The interim F9 (SM7 3b ruling, question 6): a seeded property test with no new dependency. 20,000
    /// iterations by default; `PDF_WORKSTATION_RC_FUZZ_SEED` and `PDF_WORKSTATION_RC_FUZZ_ITERS` set a longer local run.
    #[test]
    fn rich_text_fuzz() {
        let seed = std::env::var("PDF_WORKSTATION_RC_FUZZ_SEED").ok().and_then(|value| u64::from_str_radix(value.trim_start_matches("0x"), 16).ok()).unwrap_or(0x5eed_3b5c_0de0_1f4d);
        let iterations = std::env::var("PDF_WORKSTATION_RC_FUZZ_ITERS").ok().and_then(|value| value.parse().ok()).unwrap_or(20_000);
        let started = std::time::Instant::now();
        fuzz(seed, iterations);
        eprintln!("rich-text fuzz: seed {seed:#x}, {iterations} iterations, {:?}", started.elapsed());
    }

    #[test]
    fn the_corpus_reaches_acceptance_and_every_refusal_kind_it_targets() {
        let mut seen = std::collections::BTreeSet::new();
        let mut accepted = 0;
        for seed in corpus() {
            match rc_text_string(&seed).and_then(|text| parse_rich_text(&text)) { Ok(_) => accepted += 1, Err(refusal) => { seen.insert(refusal.label()); } }
        }
        assert!(accepted >= 4, "{accepted}");
        for label in ["too long", "encoding", "DOCTYPE or other <! declaration", "element", "value", "text", "entity", "too many runs", "malformed"] { assert!(seen.contains(label), "{label} not reached: {seen:?}"); }
    }
}
