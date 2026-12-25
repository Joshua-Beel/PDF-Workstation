//! Recovery record version 7: edited bookmarks and page labels (SM7 ruling B1 to B7, B15). Format only: `decode_recovery`,
//! the app's own reader, still refuses it, so these tests use `decode_format`.
#[path = "../src/recovery_journal.rs"]
mod recovery_journal;
use recovery_journal::*;
use sha2::{Digest, Sha256};

const DATE: &str = "D:20261225120000Z";
const PAGES: u32 = 12;

fn identity() -> SourceIdentity { SourceIdentity { bytes: 4096, sha256: [0x5a; 32] } }
fn uuid(n: u64) -> String { format!("00000000-0000-4000-8000-{n:012x}") }
fn rect() -> RecoveryRect { RecoveryRect { left: 1.0, bottom: 1.0, right: 90.0, top: 40.0 } }
fn record() -> RecoveryRecord {
    let pages = (0..PAGES).map(|source| RecoveryPage { source, ..Default::default() }).collect();
    RecoveryRecord { active: true, generation: 3, revision: 2, current_page: 0, source_pages: PAGES, source: identity(), edit_state: RecoveryEditState { pages, ..Default::default() } }
}
fn kept(number: u32, depth: u8) -> RecoveryBookmark { RecoveryBookmark { item: Some((number, 0)), depth, open: true, ..Default::default() } }
fn renamed(number: u32, title: &str) -> RecoveryBookmark { RecoveryBookmark { title: Some(title.into()), ..kept(number, 0) } }
fn added(page: u32, title: &str) -> RecoveryBookmark { RecoveryBookmark { page: Some(page), title: Some(title.into()), ..Default::default() } }
fn outline() -> RecoveryOutline { RecoveryOutline { entries: vec![kept(9, 0), kept(4, 1), added(3, "Tract \"1\" \\ caf\u{e9}"), renamed(7, "Leases")], deleted: vec![(5, 0), (6, 2)] } }
fn own(start: u32) -> RecoveryLabelRange { RecoveryLabelRange { start, set: None } }
fn set(start: u32, style: Option<RecoveryLabelStyle>, prefix: Option<&str>, first: u64) -> RecoveryLabelRange { RecoveryLabelRange { start, set: Some(RecoveryLabelSet { style, prefix: prefix.map(Into::into), first }) } }
fn labels() -> RecoveryLabels { RecoveryLabels { ranges: vec![own(0), set(2, Some(RecoveryLabelStyle::RomanLower), None, 4), set(5, None, Some("Exhibit A"), 1), set(8, Some(RecoveryLabelStyle::Decimal), Some(""), 1)], removed: vec![3, 7] } }
fn with_outline(outline: RecoveryOutline) -> RecoveryRecord { let mut all = record(); all.edit_state.outline = Some(outline); all }
fn with_labels(labels: RecoveryLabels) -> RecoveryRecord { let mut all = record(); all.edit_state.labels = Some(labels); all }
fn both() -> RecoveryRecord { let mut all = with_outline(outline()); all.edit_state.labels = Some(labels()); all }
fn version(bytes: &[u8]) -> u16 { u16::from_le_bytes([bytes[8], bytes[9]]) }
fn json(record: &RecoveryRecord) -> String { serde_json::to_string(&record.edit_state).unwrap() }
fn payload(bytes: &[u8]) -> &str { std::str::from_utf8(&bytes[HEADER_BYTES..bytes.len() - 32]).unwrap() }
/// A signed frame holding `state_json` as given, so decode's own checks are what refuse it.
fn frame(state_json: &str, version: u16) -> Vec<u8> {
    let mut bytes = b"SMACREC\0".to_vec();
    bytes.extend_from_slice(&version.to_le_bytes());
    bytes.extend_from_slice(&3u64.to_le_bytes());
    bytes.extend_from_slice(&2u64.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&PAGES.to_le_bytes());
    bytes.extend_from_slice(&identity().bytes.to_le_bytes());
    bytes.extend_from_slice(&identity().sha256);
    bytes.extend_from_slice(&(state_json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(state_json.as_bytes());
    let digest = Sha256::digest(&bytes);
    bytes.extend_from_slice(&digest);
    bytes
}
fn decode(bytes: &[u8]) -> Result<RecoveryRecord, String> { decode_format(bytes, identity(), OVERLAY_VERSION) }
fn accepted(label: &str, good: &RecoveryRecord) { assert_eq!(&decode(&encode_recovery(good).unwrap_or_else(|error| panic!("{label}: {error}"))).unwrap(), good, "{label}"); }
/// Refused by both directions, and never while naming text from the record (B5).
fn refused(label: &str, hostile: &RecoveryRecord) {
    let error = encode_recovery(hostile).expect_err(label);
    assert!(["Recovery bookmark state is invalid.", "Recovery page label state is invalid.", "Recovery tombstone is invalid."].contains(&error.as_str()), "{label}: {error}");
    let error = decode(&frame(&json(hostile), OVERLAY_VERSION)).expect_err(label);
    assert!(error.starts_with("Recovery ") && error.len() < 60, "{label}: {error}");
}

#[test]
fn each_list_and_both_round_trip_with_fixed_bytes() {
    accepted("bookmarks", &with_outline(outline()));
    accepted("labels", &with_labels(labels()));
    let bytes = encode_recovery(&both()).unwrap();
    assert_eq!(version(&bytes), 7);
    assert_eq!(decode(&bytes).unwrap(), both());
    let lists = payload(&bytes).split_once("}],\"outline\"").unwrap().1;
    assert_eq!(lists, concat!(
        r#":{"entries":[{"item":[9,0],"depth":0,"open":true},{"item":[4,0],"depth":1,"open":true},{"page":3,"title":"Tract \"1\" \\ café","depth":0,"open":false},{"item":[7,0],"title":"Leases","depth":0,"open":true}],"deleted":[[5,0],[6,2]]}"#,
        r#","labels":{"ranges":[{"start":0},{"start":2,"set":{"style":"roman_lower","first":4}},{"start":5,"set":{"prefix":"Exhibit A","first":1}},{"start":8,"set":{"style":"decimal","prefix":"","first":1}}],"removed":[3,7]}}"#));
}

#[test]
fn everything_else_can_stand_beside_the_lists() {
    let mut full = both();
    let marks = MarkContent { pages: vec![MarkedPage { source: 2, items: vec![RecoveryMark { id: uuid(50), rect: rect(), turns: 0, color: [0.0; 3], kind: RecoveryMarkKind::Tick { width: 1.0 } }] }], ..Default::default() };
    full.edit_state.marks = Some(RecoveryMarks::seal(marks, identity()).unwrap());
    full.edit_state.pages[1].turns = 1;
    full.edit_state.pages[1].text_boxes = vec![RecoveryTextBox { id: uuid(2), rect: rect(), text: "a box".into(), font: RecoveryFont::Helvetica, size: 12.0, text_colour: vec![0.0], fill: vec![], opacity: 1.0, align: RecoveryAlign::Left, rotation: RecoveryRotation::R0, created: DATE.into(), modified: DATE.into() }];
    assert_eq!(version(&encode_recovery(&full).unwrap()), 7, "the lists are tested before marks");
    accepted("all kinds", &full);
    full.edit_state.outline = None; full.edit_state.labels = None;
    let bytes = encode_recovery(&full).unwrap();
    assert_eq!(version(&bytes), 6);
    assert!(!payload(&bytes).contains("outline") && !payload(&bytes).contains("labels"));
}

#[test]
fn version_7_is_stamped_exactly_when_a_list_is_there() {
    for only in [with_outline(outline()), with_labels(labels())] {
        assert!(!released_content(&only.edit_state));
        for stamped in [0, 1, 2, 3, 4, 5, 6, 8] { assert!(decode(&frame(&json(&only), stamped)).is_err(), "a list stamped {stamped}"); }
        assert!(decode(&frame(&json(&only), 7)).is_ok());
    }
    assert_eq!(version(&encode_recovery(&record()).unwrap()), 2);
    assert!(decode(&frame(&json(&record()), 2)).is_ok());
    assert!(decode(&frame(&json(&record()), 7)).unwrap_err().contains("does not match"));
}

/// B2: a reader that restores less than this refuses the version by its number, this build's own reader included.
#[test]
fn readers_of_earlier_versions_refuse_it_as_newer() {
    let bytes = encode_recovery(&both()).unwrap();
    for newest in [2, 3, 4, 5, 6] { assert_eq!(decode_format(&bytes, identity(), newest).unwrap_err(), "Recovery record version is unsupported.", "reads up to {newest}"); }
    assert_eq!(decode_recovery(&bytes, identity(), None, 0).unwrap_err(), "Recovery record version is unsupported.");
    assert_eq!((header_version(&bytes), NEWEST_VERSION), (Some(7), 6));
}

/// B3, B4: what a record says of the PDF's own bookmarks and ranges is a number or a page, never a text.
#[test]
fn references_carry_no_text() {
    let mut own_only = with_outline(RecoveryOutline { entries: vec![kept(4, 0), kept(9, 1)], deleted: vec![(7, 0)] });
    own_only.edit_state.labels = Some(RecoveryLabels { ranges: vec![own(0), set(4, Some(RecoveryLabelStyle::AlphaUpper), None, 2)], removed: vec![6] });
    let text = json(&own_only);
    assert!(!text.contains("title") && !text.contains("prefix"), "{text}");
    accepted("references", &own_only);
}

#[test]
fn bookmark_rules_hold() {
    let bad = |label: &str, entries: Vec<RecoveryBookmark>, deleted: Vec<(u32, u16)>| refused(label, &with_outline(RecoveryOutline { entries, deleted }));
    bad("nothing", vec![], vec![]);
    bad("neither item nor page", vec![RecoveryBookmark { title: Some("x".into()), ..Default::default() }], vec![]);
    bad("both item and page", vec![RecoveryBookmark { page: Some(1), ..renamed(4, "x") }], vec![]);
    bad("added without title", vec![RecoveryBookmark { page: Some(1), ..Default::default() }], vec![]);
    bad("page out of range", vec![added(PAGES, "x")], vec![]);
    bad("object 0", vec![kept(0, 0)], vec![]);
    bad("deleted object 0", vec![], vec![(0, 0)]);
    bad("listed twice", vec![kept(4, 0), kept(4, 0)], vec![]);
    bad("deleted twice", vec![], vec![(4, 0), (4, 0)]);
    bad("kept and deleted", vec![kept(4, 0)], vec![(4, 0)]);
    bad("first is nested", vec![kept(4, 1)], vec![]);
    bad("level skipped", vec![kept(4, 0), kept(5, 2)], vec![]);
    for title in ["", " x", "x ", "a\nb", "a\u{7f}", "a\u{202e}b", "a\u{200b}b", "\u{ad}"] { bad("title", vec![added(0, title)], vec![]); }
    accepted("all deleted", &with_outline(RecoveryOutline { entries: vec![], deleted: vec![(4, 0)] }));
    accepted("same number, other generation", &with_outline(RecoveryOutline { entries: vec![kept(4, 0)], deleted: vec![(4, 1)] }));
}

#[test]
fn label_rules_hold() {
    let decimal = Some(RecoveryLabelStyle::Decimal);
    let bad = |label: &str, ranges: Vec<RecoveryLabelRange>, removed: Vec<u32>| refused(label, &with_labels(RecoveryLabels { ranges, removed }));
    bad("nothing", vec![], vec![]);
    bad("nothing changed", vec![own(0), own(3)], vec![]);
    bad("first range not on page 1", vec![set(1, decimal, Some("A"), 1)], vec![]);
    bad("not in order", vec![own(0), own(5), set(4, decimal, Some("A"), 1)], vec![]);
    bad("start twice", vec![own(0), own(5), set(5, decimal, Some("A"), 1)], vec![]);
    bad("start out of range", vec![own(0), set(PAGES, decimal, Some("A"), 1)], vec![]);
    bad("removed out of range", vec![own(0)], vec![PAGES]);
    bad("removed not in order", vec![own(0)], vec![5, 4]);
    bad("removed twice", vec![own(0)], vec![5, 5]);
    bad("kept and removed", vec![own(0), own(5)], vec![5]);
    bad("replaced and removed", vec![own(0), set(5, decimal, Some("A"), 1)], vec![5]);
    bad("first 0", vec![set(0, decimal, Some("A"), 0)], vec![]);
    bad("first too large", vec![set(0, decimal, Some("A"), MAX_LABEL_FIRST + 1)], vec![]);
    bad("number without style", vec![set(0, None, Some("A"), 2)], vec![]);
    bad("neither style nor prefix", vec![set(0, None, Some(""), 1)], vec![]);
    for prefix in ["a\tb", "a\0", "a\u{2066}", "\u{feff}"] { bad("prefix", vec![set(0, decimal, Some(prefix), 1)], vec![]); }
    accepted("all removed", &with_labels(RecoveryLabels { ranges: vec![], removed: vec![0, 4] }));
    accepted("spaces are kept", &with_labels(RecoveryLabels { ranges: vec![set(0, decimal, Some(" p. "), MAX_LABEL_FIRST)], removed: vec![] }));
    let mut moved = with_labels(labels()); moved.edit_state.pages.swap(0, 1); refused("pages moved", &moved);
    let mut fewer = with_labels(labels()); fewer.edit_state.pages.pop(); refused("a page deleted", &fewer);
}

#[test]
fn a_finished_record_holds_no_lists() {
    let done = RecoveryRecord { active: false, current_page: 0, edit_state: RecoveryEditState::default(), ..record() };
    assert!(encode_recovery(&done).is_ok());
    refused("bookmarks", &RecoveryRecord { edit_state: RecoveryEditState { outline: Some(outline()), ..Default::default() }, ..done.clone() });
    refused("labels", &RecoveryRecord { edit_state: RecoveryEditState { labels: Some(labels()), ..Default::default() }, ..done });
}

#[test]
fn unknown_fields_and_other_spellings_are_refused() {
    let good = json(&both());
    assert!(decode(&frame(&good, 7)).is_ok());
    for (from, to) in [
        ("\"entries\":", "\"note\":1,\"entries\":"), ("\"item\":[9,0]", "\"item\":[9,0],\"note\":1"), ("\"ranges\":", "\"note\":1,\"ranges\":"), ("{\"start\":0}", "{\"start\":0,\"note\":1}"), ("\"style\":\"roman_lower\"", "\"style\":\"roman_lower\",\"note\":1"),
        ("\"item\":[9,0]", "\"item\":[9,0],\"page\":null"), ("\"item\":[9,0]", "\"item\":[9,0],\"title\":null"), ("{\"start\":0}", "{\"start\":0,\"set\":null}"), ("\"set\":{\"style\":\"roman_lower\"", "\"set\":{\"style\":\"roman_lower\",\"prefix\":null"),
        ("\"item\":[9,0]", "\"item\": [9,0]"), ("\"item\":[9,0]", "\"item\":[9]"), ("\"item\":[9,0]", "\"item\":[9,65536]"), ("Leases", "L\\u0065ases"), ("roman_lower", "Roman"), ("\"depth\":1", "\"depth\":256"), (",\"deleted\":[[5,0],[6,2]]", ""), (",\"removed\":[3,7]", ""),
    ] {
        assert!(good.contains(from), "{from}");
        assert!(decode(&frame(&good.replacen(from, to, 1), 7)).is_err(), "{to}");
    }
    for null in ["\"outline\":null", "\"labels\":null"] { assert!(decode(&frame(&json(&record()).replacen("{\"pages\"", &format!("{{{null},\"pages\""), 1), 2)).is_err(), "{null}"); }
}

/// B7: at each limit accepted; one over refused, and while the frame is being parsed ("malformed"), not after.
#[test]
fn limits_hold_at_the_cap_and_refuse_one_over_while_parsing() {
    let parsed = |label: &str, over: &RecoveryRecord| { assert!(encode_recovery(over).is_err(), "{label}"); assert_eq!(decode(&frame(&json(over), 7)).unwrap_err(), "Recovery state is malformed.", "{label}"); };
    let entries = |count: usize| (1..=count as u32).map(|number| kept(number, 0)).collect::<Vec<_>>();
    let items = |count: usize| (1..=count as u32).map(|number| (number, 0)).collect::<Vec<_>>();
    accepted("entries", &with_outline(RecoveryOutline { entries: entries(MAX_BOOKMARKS), deleted: vec![] }));
    parsed("entries", &with_outline(RecoveryOutline { entries: entries(MAX_BOOKMARKS + 1), deleted: vec![] }));
    accepted("deleted", &with_outline(RecoveryOutline { entries: vec![], deleted: items(MAX_BOOKMARKS) }));
    parsed("deleted", &with_outline(RecoveryOutline { entries: vec![], deleted: items(MAX_BOOKMARKS + 1) }));
    refused("kept plus deleted", &with_outline(RecoveryOutline { entries: vec![kept(5_000, 0)], deleted: items(MAX_BOOKMARKS) }));
    let nested = |levels: usize| (0..levels).map(|depth| kept(depth as u32 + 1, depth as u8)).collect::<Vec<_>>();
    accepted("depth", &with_outline(RecoveryOutline { entries: nested(MAX_BOOKMARK_DEPTH), deleted: vec![] }));
    refused("depth", &with_outline(RecoveryOutline { entries: nested(MAX_BOOKMARK_DEPTH + 1), deleted: vec![] }));
    let title = |characters: usize| with_outline(RecoveryOutline { entries: vec![added(0, &"\u{1f4c4}".repeat(characters))], deleted: vec![] });
    accepted("title", &title(MAX_BOOKMARK_TITLE));
    parsed("title", &title(MAX_BOOKMARK_TITLE + 1));
    let titles = |count: usize, last: usize| with_outline(RecoveryOutline { entries: (0..count).map(|_| added(0, &"\u{1f4c4}".repeat(512))).chain([added(0, &"x".repeat(last))]).collect(), deleted: vec![] });
    accepted("title bytes", &titles(511, 512));
    parsed("title bytes", &titles(512, 1));

    let prefix = |text: String| with_labels(RecoveryLabels { ranges: vec![set(0, None, Some(&text), 1)], removed: vec![] });
    accepted("ASCII prefix", &prefix("p".repeat(512)));
    parsed("ASCII prefix", &prefix("p".repeat(513)));
    accepted("other prefix", &prefix("\u{e9}".repeat(255)));
    parsed("other prefix", &prefix("\u{e9}".repeat(256)));
    let long = |pages: u32| { let mut all = record(); all.source_pages = pages; all.edit_state.pages = (0..pages).map(|source| RecoveryPage { source, ..Default::default() }).collect(); all };
    let ranged = |count: u32, removed: std::ops::Range<u32>, text: &str| { let mut all = long(9_000); all.edit_state.labels = Some(RecoveryLabels { ranges: (0..count).map(|start| set(start, None, Some(text), 1)).collect(), removed: removed.collect() }); all };
    let cap = MAX_LABEL_RANGES as u32;
    accepted("ranges and removed", &ranged(cap, cap..2 * cap, "p"));
    parsed("ranges", &ranged(cap + 1, 0..0, "p"));
    parsed("removed", &ranged(1, 1..cap + 2, "p"));
    accepted("prefix bytes", &ranged(2_048, 0..0, &"p".repeat(512)));
    parsed("prefix bytes", &ranged(2_049, 0..0, &"p".repeat(512)));
    let mut kept_and_removed = ranged(cap, cap..2 * cap, "p");
    kept_and_removed.edit_state.labels.as_mut().unwrap().ranges[0].set = None;
    refused("more ranges than a PDF can have", &kept_and_removed);
}
