//! Recovery record version 5: app text boxes and patches to other apps' text boxes (SM7 W14 to W17).
#[path = "../src/recovery_journal.rs"]
mod recovery_journal;
use recovery_journal::*;
use sha2::{Digest, Sha256};

const DATE: &str = "D:20261225120000Z";

fn identity() -> SourceIdentity { SourceIdentity { bytes: 4096, sha256: [0x5a; 32] } }
fn uuid(n: u64) -> String { format!("00000000-0000-4000-8000-{n:012x}") }
fn rect(left: f32, bottom: f32, right: f32, top: f32) -> RecoveryRect { RecoveryRect { left, bottom, right, top } }
fn text_box(n: u64, text: &str) -> RecoveryTextBox {
    RecoveryTextBox { id: uuid(n), rect: rect(10.0, 10.0, 210.0, 60.0), text: text.into(), font: RecoveryFont::Helvetica, size: 12.0, text_colour: vec![0.0], fill: vec![], opacity: 1.0, align: RecoveryAlign::Left, rotation: RecoveryRotation::R0, created: DATE.into(), modified: DATE.into() }
}
fn source_text(bytes: u32) -> Option<RecoverySourceText> { Some(RecoverySourceText { bytes, sha256: "0123456789abcdef".repeat(4) }) }
fn moved(number: u32) -> RecoveryTextPatch {
    RecoveryTextPatch { number, generation: 0, before: rect(5.0, 5.0, 50.0, 40.0), source_text: None, dx: 3.5, dy: -2.0, fill: None, text_colour: None, text: None, modified: DATE.into() }
}
fn retexted(number: u32, text: &str) -> RecoveryTextPatch { RecoveryTextPatch { source_text: source_text(5), dx: 0.0, dy: 0.0, text: Some(text.into()), ..moved(number) } }
fn recoloured(number: u32, bytes: u32) -> RecoveryTextPatch { RecoveryTextPatch { source_text: source_text(bytes), dx: 0.0, dy: 0.0, text_colour: Some(vec![1.0, 0.0, 0.0]), ..moved(number) } }
fn shape_patch(number: u32) -> RecoveryPatch {
    RecoveryPatch { number, generation: 0, subtype: RecoveryPatchSubtype::Square, before: rect(5.0, 5.0, 50.0, 40.0), dx: 1.0, dy: 0.0, stroke: None, interior: None, width: None, endings: None, modified: DATE.into() }
}
fn note(n: u64, contents: String) -> RecoveryAnnotation { RecoveryAnnotation { id: uuid(n), kind: RecoveryAnnotationKind::Note, rect: rect(1.0, 1.0, 2.0, 2.0), contents, quads: vec![], created: Some(DATE.into()), modified: Some(DATE.into()) } }
fn page(source: u32) -> RecoveryPage { RecoveryPage { source, ..Default::default() } }
fn record(pages: Vec<RecoveryPage>) -> RecoveryRecord { RecoveryRecord { active: true, generation: 3, revision: 2, current_page: 0, source_pages: 3, source: identity(), edit_state: RecoveryEditState { pages, marks: None, ..Default::default() } } }
fn boxes(text_boxes: Vec<RecoveryTextBox>) -> RecoveryRecord { record(vec![RecoveryPage { text_boxes, ..page(0) }]) }
fn patches(text_patches: Vec<RecoveryTextPatch>) -> RecoveryRecord { record(vec![RecoveryPage { text_patches, ..page(0) }]) }
fn v5_record() -> RecoveryRecord {
    let first = RecoveryPage {
        annotations: vec![note(1, "a note".into())], deleted: vec![uuid(90)], patches: vec![shape_patch(12)],
        text_boxes: vec![text_box(2, "Tract 1\ncaf\u{e9}"), RecoveryTextBox { font: RecoveryFont::TimesBoldItalic, size: 9.5, text_colour: vec![0.1, 0.2, 0.3], fill: vec![1.0, 1.0, 0.8], opacity: 0.5, align: RecoveryAlign::Centre, rotation: RecoveryRotation::R270, ..text_box(3, "turned") }],
        text_patches: vec![moved(7), RecoveryTextPatch { source_text: source_text(11), fill: Some(vec![]), text: Some("New".into()), ..moved(9) }],
        ..page(0)
    };
    record(vec![first, RecoveryPage { turns: 1, text_patches: vec![recoloured(8, 11)], ..page(2) }])
}
fn version(bytes: &[u8]) -> u16 { u16::from_le_bytes([bytes[8], bytes[9]]) }
/// A signed frame holding `state_json` as given, stamped `version`, so decode's own checks are what refuse it.
fn frame(state_json: &[u8], version: u16) -> Vec<u8> {
    let mut bytes = b"SMACREC\0".to_vec();
    bytes.extend_from_slice(&version.to_le_bytes());
    bytes.extend_from_slice(&3u64.to_le_bytes());
    bytes.extend_from_slice(&2u64.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&identity().bytes.to_le_bytes());
    bytes.extend_from_slice(&identity().sha256);
    bytes.extend_from_slice(&(state_json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(state_json);
    let digest = Sha256::digest(&bytes);
    bytes.extend_from_slice(&digest);
    bytes
}
fn json(record: &RecoveryRecord) -> String { serde_json::to_string(&record.edit_state).unwrap() }
fn decode(bytes: &[u8]) -> Result<RecoveryRecord, String> { decode_recovery(bytes, identity(), None, 0) }
fn accepted(good: &RecoveryRecord) { assert_eq!(&decode(&encode_recovery(good).unwrap()).unwrap(), good); }
fn refused(label: &str, hostile: &RecoveryRecord) {
    assert!(encode_recovery(hostile).is_err(), "{label}: encode must refuse");
    assert!(decode(&frame(json(hostile).as_bytes(), 5)).is_err(), "{label}: decode must refuse");
}

#[test]
fn text_boxes_and_patches_round_trip_at_version_5() {
    let expected = v5_record();
    let bytes = encode_recovery(&expected).unwrap();
    assert_eq!((version(&bytes), NEWEST_VERSION), (5, 7));
    assert_eq!(decode(&bytes).unwrap(), expected);
    let text = String::from_utf8(bytes[78..bytes.len() - 32].to_vec()).unwrap();
    for part in ["\"font\":\"Times-BoldItalic\"", "\"align\":\"centre\"", "\"rotation\":\"270\"", "\"source_text\":{\"bytes\":11,\"sha256\":\"0123"] { assert!(text.contains(part), "{part}"); }
}

/// The exact bytes, so a later build cannot change the format under the same number, and still reads them.
#[test]
fn the_version_5_payload_is_golden() {
    let small = record(vec![RecoveryPage { text_boxes: vec![text_box(2, "Hi")], text_patches: vec![recoloured(8, 11)], ..page(0) }]);
    let golden = r#"{"pages":[{"source":0,"turns":0,"crop":null,"annotations":[],"text_boxes":[{"id":"00000000-0000-4000-8000-000000000002","rect":{"left":10.0,"bottom":10.0,"right":210.0,"top":60.0},"text":"Hi","font":"Helvetica","size":12.0,"text_colour":[0.0],"fill":[],"opacity":1.0,"align":"left","rotation":"0","created":"D:20261225120000Z","modified":"D:20261225120000Z"}],"text_patches":[{"number":8,"generation":0,"before":{"left":5.0,"bottom":5.0,"right":50.0,"top":40.0},"source_text":{"bytes":11,"sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"},"dx":0.0,"dy":0.0,"text_colour":[1.0,0.0,0.0],"modified":"D:20261225120000Z"}]}]}"#;
    assert_eq!(json(&small), golden);
    assert_eq!(encode_recovery(&small).unwrap(), frame(golden.as_bytes(), 5));
    assert_eq!(decode(&frame(golden.as_bytes(), 5)).unwrap(), small);
}

/// Marks beside text boxes make a record version 6, whatever else it holds; without the marks it is version 5 again.
/// No ID is used by both, and no other stamp is accepted.
#[test]
fn marks_beside_text_boxes_make_a_version_6_record() {
    let marks = |id: String| RecoveryMarks::seal(MarkContent {
        pages: vec![MarkedPage { source: 2, items: vec![RecoveryMark { id, rect: rect(1.0, 1.0, 9.0, 9.0), turns: 0, color: [0.0; 3], kind: RecoveryMarkKind::Tick { width: 1.0 } }] }], ..Default::default()
    }, identity()).unwrap();
    let mut both = v5_record(); both.edit_state.marks = Some(marks(uuid(50)));
    let bytes = encode_recovery(&both).unwrap();
    assert_eq!((version(&bytes), MARKS_VERSION), (6, 6)); assert!(!released_content(&both.edit_state));
    assert_eq!(decode(&bytes).unwrap(), both);
    for stamped in [0, 1, 2, 3, 4, 5, 7] { assert!(decode(&frame(json(&both).as_bytes(), stamped)).is_err(), "marks and text boxes stamped {stamped}"); }
    for used in [1, 2, 3, 90] { let mut twice = both.clone(); twice.edit_state.marks = Some(marks(uuid(used))); assert!(encode_recovery(&twice).is_err(), "ID {used} used twice"); assert!(decode(&frame(json(&twice).as_bytes(), 6)).is_err(), "ID {used} used twice"); }
    both.edit_state.marks = None;
    assert_eq!(encode_recovery(&both).unwrap(), encode_recovery(&v5_record()).unwrap());
}

/// W16: the version follows the content, and only that version is accepted for it.
#[test]
fn the_version_follows_the_content_and_no_other_stamp_is_accepted() {
    for only in [boxes(vec![text_box(1, "x")]), patches(vec![moved(4)]), v5_record()] {
        assert_eq!(version(&encode_recovery(&only).unwrap()), 5);
        assert!(!released_content(&only.edit_state));
        for stamped in [0, 1, 2, 3, 4, 6] { assert!(decode(&frame(json(&only).as_bytes(), stamped)).is_err(), "text box content stamped {stamped}"); }
    }
    let mut without = v5_record();
    for page in &mut without.edit_state.pages { page.text_boxes.clear(); page.text_patches.clear(); }
    let bytes = encode_recovery(&without).unwrap();
    assert_eq!(version(&bytes), 4);
    assert!(!json(&without).contains("text_"), "the new lists are omitted when empty");
    assert!(decode(&frame(json(&without).as_bytes(), 5)).unwrap_err().contains("does not match"));
    for list in ["text_boxes", "text_patches"] {
        let hostile = json(&without).replacen("\"annotations\":", &format!("\"{list}\":[],\"annotations\":"), 1);
        for stamped in [4, 5] { assert!(decode(&frame(hostile.as_bytes(), stamped)).is_err(), "an empty {list} is not canonical"); }
    }
    // A text box patch is never a subtype of the version 4 patch list.
    let hostile = json(&without).replacen("\"subtype\":\"square\"", "\"subtype\":\"freetext\"", 1);
    assert!(decode(&frame(hostile.as_bytes(), 4)).is_err());
}

#[test]
fn unknown_names_and_fields_are_refused() {
    let good = json(&v5_record());
    assert!(decode(&frame(good.as_bytes(), 5)).is_ok());
    for (from, to) in [("\"Times-BoldItalic\"", "\"Symbol\""), ("\"Times-BoldItalic\"", "\"TiBI\""), ("\"Times-BoldItalic\"", "\"Arial\""), ("\"centre\"", "\"center\""), ("\"centre\"", "1"), ("\"270\"", "\"45\""), ("\"270\"", "270"), ("\"size\":9.5", "\"size\":9.5,\"border\":1"), ("\"bytes\":11", "\"bytes\":11,\"text\":\"x\""), ("\"dx\":3.5", "\"dx\":3.5,\"text\":null"), ("\"dx\":3.5", "\"dx\":3.5,\"align\":\"left\"")] {
        assert!(good.contains(from), "{from}");
        assert!(decode(&frame(good.replacen(from, to, 1).as_bytes(), 5)).is_err(), "{to}");
    }
}

#[test]
fn text_box_rules() {
    for font in [RecoveryFont::Helvetica, RecoveryFont::HelveticaBold, RecoveryFont::HelveticaOblique, RecoveryFont::HelveticaBoldOblique, RecoveryFont::TimesRoman, RecoveryFont::TimesBold, RecoveryFont::TimesItalic, RecoveryFont::TimesBoldItalic, RecoveryFont::Courier, RecoveryFont::CourierBold, RecoveryFont::CourierOblique, RecoveryFont::CourierBoldOblique] {
        for rotation in [RecoveryRotation::R0, RecoveryRotation::R90, RecoveryRotation::R180, RecoveryRotation::R270] {
            for align in [RecoveryAlign::Left, RecoveryAlign::Centre, RecoveryAlign::Right] { accepted(&boxes(vec![RecoveryTextBox { font, rotation, align, ..text_box(1, "x") }])); }
        }
    }
    let bad = |label: &str, change: &dyn Fn(&mut RecoveryTextBox)| { let mut hostile = text_box(1, "x"); change(&mut hostile); refused(label, &boxes(vec![hostile])); };
    bad("numbered id", &|b| b.id = "pdf-workstation-note-1".into());
    bad("date", &|b| b.modified = "yesterday".into());
    bad("empty rect", &|b| b.rect.right = b.rect.left);
    bad("rect past 1e7", &|b| b.rect.right = 1.1e7);
    bad("blank text", &|b| b.text = " \n ".into());
    bad("tab", &|b| b.text = "a\tb".into());
    bad("carriage return", &|b| b.text = "a\rb".into());
    bad("small size", &|b| b.size = 3.9);
    bad("large size", &|b| b.size = 144.1);
    bad("NaN size", &|b| b.size = f32::NAN);
    bad("no text colour", &|b| b.text_colour.clear());
    bad("two components", &|b| b.fill = vec![0.0; 2]);
    bad("CMYK", &|b| b.text_colour = vec![0.0; 4]);
    bad("colour range", &|b| b.fill = vec![1.1]);
    bad("opacity 0", &|b| b.opacity = 0.0);
    refused("an id used twice", &record(vec![RecoveryPage { text_boxes: vec![text_box(1, "x")], ..page(0) }, RecoveryPage { annotations: vec![note(1, "n".into())], ..page(1) }]));
    refused("a deleted id in use", &record(vec![RecoveryPage { text_boxes: vec![text_box(1, "x")], deleted: vec![uuid(1)], ..page(0) }]));
}

#[test]
fn text_patch_rules() {
    let bad = |label: &str, hostile: RecoveryTextPatch| refused(label, &patches(vec![hostile]));
    accepted(&patches(vec![moved(3), RecoveryTextPatch { generation: 1, ..moved(3) }, retexted(4, ""), RecoveryTextPatch { source_text: source_text(0), fill: Some(vec![]), ..moved(5) }]));
    refused("out of order", &patches(vec![moved(4), moved(3)]));
    refused("twice on a page", &patches(vec![moved(3), moved(3)]));
    refused("on two pages", &record(vec![RecoveryPage { text_patches: vec![moved(3)], ..page(0) }, RecoveryPage { text_patches: vec![moved(3)], ..page(1) }]));
    refused("W3: a shape patch and a text box patch on one object", &record(vec![RecoveryPage { patches: vec![shape_patch(3)], text_patches: vec![moved(3)], ..page(0) }]));
    refused("W3 across pages", &record(vec![RecoveryPage { text_patches: vec![moved(3)], ..page(0) }, RecoveryPage { patches: vec![shape_patch(3)], ..page(1) }]));
    bad("object 0", moved(0));
    bad("no change", RecoveryTextPatch { dx: 0.0, dy: -0.0, ..moved(3) });
    bad("infinite move", RecoveryTextPatch { dx: f32::INFINITY, ..moved(3) });
    bad("move past the bound", RecoveryTextPatch { dy: MAX_MOVE * 1.01, ..moved(3) });
    bad("a move with a source text", RecoveryTextPatch { source_text: source_text(3), ..moved(3) });
    bad("a redraw without a source text", RecoveryTextPatch { source_text: None, ..retexted(3, "x") });
    bad("a recolour without a source text", RecoveryTextPatch { source_text: None, ..recoloured(3, 1) });
    bad("source text past 8 KiB", recoloured(3, 8 * 1024 + 1));
    bad("short hash", RecoveryTextPatch { source_text: Some(RecoverySourceText { bytes: 1, sha256: "ab".into() }), ..retexted(3, "x") });
    bad("upper case hash", RecoveryTextPatch { source_text: Some(RecoverySourceText { bytes: 1, sha256: "0123456789ABCDEF".repeat(4) }), ..retexted(3, "x") });
    bad("CMYK", RecoveryTextPatch { fill: Some(vec![0.0; 4]), ..recoloured(3, 1) });
    bad("NUL", retexted(3, "a\0b"));
    bad("empty rect", RecoveryTextPatch { before: rect(5.0, 5.0, 5.0, 40.0), ..moved(3) });
    bad("date", RecoveryTextPatch { modified: "D:20261305120000Z".into(), ..moved(3) });
}

/// W17: each limit passes at the cap and refuses one over, and long text and lists refuse while parsing.
#[test]
fn limits_pass_at_the_cap_and_refuse_one_over() {
    let while_parsing = |label: &str, hostile: &RecoveryRecord| { refused(label, hostile); assert!(decode(&frame(json(hostile).as_bytes(), 5)).unwrap_err().contains("malformed"), "{label}: refused while parsing"); };
    accepted(&boxes(vec![text_box(1, &"a".repeat(MAX_BOX_CHARS))]));
    accepted(&boxes(vec![text_box(1, &"\u{e9}".repeat(MAX_BOX_CHARS))]));
    while_parsing("4,097 characters", &boxes(vec![text_box(1, &"a".repeat(MAX_BOX_CHARS + 1))]));
    while_parsing("over 8 KiB", &boxes(vec![text_box(1, &("\u{20ac}".repeat(MAX_TEXT_BYTES / 3) + "aaa"))]));
    while_parsing("4,097 characters in a patch", &patches(vec![retexted(1, &"a".repeat(MAX_BOX_CHARS + 1))]));

    let many = |count: u64| boxes((1..=count).map(|n| text_box(n, "x")).collect());
    accepted(&many(MAX_APP_OBJECTS as u64));
    while_parsing("1,001 text boxes", &many(MAX_APP_OBJECTS as u64 + 1));
    let mut shared = many(MAX_APP_OBJECTS as u64);
    shared.edit_state.pages[0].annotations.push(note(5_000, "n".into()));
    refused("notes and text boxes share 1,000 objects", &shared);

    let moves = |count: u32| patches((1..=count).map(moved).collect());
    accepted(&moves(MAX_PATCHES as u32));
    while_parsing("4,097 text box patches", &moves(MAX_PATCHES as u32 + 1));
    let mut shared = moves(MAX_PATCHES as u32);
    shared.edit_state.pages[0].patches.push(shape_patch(9_000));
    refused("shape and text box patches share 4,096", &shared);

    // Text: notes, own boxes and new text together stay within 1 MiB.
    let full = "a".repeat(MAX_BOX_CHARS);
    let count = MAX_TOTAL_TEXT_BYTES / MAX_BOX_CHARS;
    let mut text = record(vec![RecoveryPage { annotations: vec![note(5_000, full.clone())], text_boxes: (1..=100).map(|n| text_box(n, &full)).collect(), text_patches: (1..=(count - 101) as u32).map(|n| retexted(n, &full)).collect(), ..page(0) }]);
    accepted(&text);
    text.edit_state.pages[0].annotations[0].contents.push('a');
    refused("one byte over 1 MiB of text", &text);

    // W7: the text a recolour redraws counts, though the record does not hold it.
    let redrawn = |extra: u32| patches((1..=128).map(|n| recoloured(n, 8 * 1024)).chain((extra > 0).then(|| recoloured(200, extra))).collect());
    accepted(&redrawn(0));
    refused("one byte over 1 MiB redrawn", &redrawn(1));
}

/// Deterministic xorshift, so a failing iteration can be replayed from its seed.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
    fn below(&mut self, bound: usize) -> usize { (self.next() % bound.max(1) as u64) as usize }
}

/// SM7 J8 for version 5: mutate frames, re-sign them, and require `Err` or a record that `validate` accepts, never a
/// panic. The same environment variables as the version 4 loop scale it for the recorded long run.
#[test]
fn mutated_version_5_frames_never_panic_and_never_decode_to_an_invalid_record() {
    let iterations: u64 = std::env::var("PDF_WORKSTATION_JOURNAL_MUTATIONS").ok().and_then(|value| value.parse().ok()).unwrap_or(3_000);
    let seeds: Vec<u64> = std::env::var("PDF_WORKSTATION_JOURNAL_SEEDS").ok().map(|value| value.split(',').filter_map(|seed| seed.trim().parse().ok()).collect()).unwrap_or_else(|| vec![0x5eed_0005, 0x5eed_0006, 0x5eed_0007]);
    let bases = [encode_recovery(&v5_record()).unwrap(), encode_recovery(&boxes(vec![text_box(1, "x")])).unwrap(), encode_recovery(&patches(vec![moved(3), recoloured(4, 9), retexted(5, "y")])).unwrap()];
    const TOKENS: &[&[u8]] = &[b"[", b"]", b"{", b"}", b"\"", b",", b":", b"null", b"-", b"0", b"1e39", b"-0.0", b"NaN", b"\\u0000", b"\\n", b"\\ud800", b"\"Helvetica\"", b"\"Symbol\"", b"\"centre\"", b"\"270\"", b"[[]]", b"\"text\":\"\"", b"\"text_boxes\":[]", b"999999999999"];
    let (mut decoded, mut decoded_v5, mut total) = (0u64, 0u64, 0u64);
    for seed in seeds {
        let mut rng = Rng(seed | 1);
        for _ in 0..iterations {
            let mut bytes = bases[rng.below(bases.len())].clone();
            for _ in 0..1 + rng.below(4) {
                let span = bytes.len() - 32;
                let at = if rng.below(8) == 0 { rng.below(78) } else { 78 + rng.below(span.saturating_sub(78)) };
                match rng.below(6) {
                    0 => bytes[at] ^= 1 << rng.below(8),
                    1 => bytes[at] = rng.next() as u8,
                    2 => { let token = TOKENS[rng.below(TOKENS.len())]; bytes.splice(at..at, token.iter().copied()); }
                    3 => { let end = (at + 1 + rng.below(16)).min(bytes.len() - 32); bytes.drain(at..end); }
                    4 => { let token = TOKENS[rng.below(TOKENS.len())]; let end = (at + token.len()).min(bytes.len() - 32); bytes.splice(at..end, token.iter().copied()); }
                    _ => { let digit = b'0' + rng.below(10) as u8; if bytes[at].is_ascii_digit() { bytes[at] = digit; } else { bytes.insert(at, digit); } }
                }
            }
            // Keep the payload length and digest consistent most of the time, so the parser and validator are reached.
            if rng.below(16) != 0 && bytes.len() >= 110 { let payload = (bytes.len() - 110) as u32; bytes[74..78].copy_from_slice(&payload.to_le_bytes()); }
            if rng.below(16) != 0 && bytes.len() >= 110 { let end = bytes.len() - 32; let digest = Sha256::digest(&bytes[..end]); bytes[end..].copy_from_slice(&digest); }
            total += 1;
            if let Ok(record) = decode_recovery(&bytes, identity(), None, 0) {
                decoded += 1;
                if record.edit_state.pages.iter().any(RecoveryPage::has_v5_content) { decoded_v5 += 1; }
                assert!(encode_recovery(&record).is_ok(), "seed {seed:#x}: decoded a record that validate refuses");
            }
        }
    }
    assert!(decoded_v5 > 0, "the loop must reach valid text box records");
    eprintln!("journal version 5 mutation loop: {total} frames, {decoded} decoded to valid records, {decoded_v5} of them with text box content");
}

/// These bytes were taken from the code before version 7, which must not change them (SM7 B1).
#[test]
fn version_5_payload_is_unchanged_byte_for_byte() {
    let bytes = encode_recovery(&v5_record()).unwrap();
    assert_eq!(version(&bytes), 5);
    let digest = Sha256::digest(&bytes[78..bytes.len() - 32]).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    assert_eq!(digest, "b4719848061ef35e98de3efc087f1948c5927c396e02c04fec682a781b236a86");
}
