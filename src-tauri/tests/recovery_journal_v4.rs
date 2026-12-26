#[path = "../src/recovery_journal.rs"]
mod recovery_journal;
use recovery_journal::*;
use sha2::{Digest, Sha256};

const DATE: &str = "D:20261205120000Z";

fn identity() -> SourceIdentity { SourceIdentity { bytes: 4096, sha256: [0x5a; 32] } }
fn uuid(n: u64) -> String { format!("00000000-0000-4000-8000-{n:012x}") }
fn rect(left: f32, bottom: f32, right: f32, top: f32) -> RecoveryRect { RecoveryRect { left, bottom, right, top } }
fn stroke(count: usize) -> StrokePoints { PointBlob((0..count).map(|index| (10.0 + (index % 500) as f32 * 0.25, 20.0 + (index / 500) as f32 * 0.5)).collect()) }
fn drawing(n: u64, strokes: Vec<StrokePoints>) -> RecoveryDrawing {
    RecoveryDrawing { id: uuid(n), strokes, width: 2.0, color: [0.1, 0.2, 0.3], opacity: 1.0, created: DATE.into(), modified: DATE.into() }
}
fn square(n: u64) -> RecoveryShape {
    RecoveryShape { id: uuid(n), kind: RecoveryShapeKind::Square, rect: rect(10.0, 10.0, 110.0, 60.0), inset: [1.0, 1.0, 1.0, 1.0], points: PointBlob(vec![]), stroke: vec![1.0, 0.0, 0.0], interior: vec![], width: 1.5, opacity: 0.75, dash: Some(vec![3.0, 2.0]), endings: [RecoveryLineEnding::None; 2], created: DATE.into(), modified: DATE.into() }
}
fn polyline(n: u64, vertices: usize) -> RecoveryShape {
    RecoveryShape { kind: RecoveryShapeKind::Polyline, rect: rect(0.0, 0.0, 600.0, 800.0), inset: [0.0; 4], points: PointBlob((0..vertices).map(|index| (1.0 + (index % 590) as f32, 1.0 + (index / 590) as f32)).collect()), dash: None, endings: [RecoveryLineEnding::OpenArrow, RecoveryLineEnding::None], ..square(n) }
}
fn polygon(n: u64, vertices: usize) -> RecoveryShape { RecoveryShape { kind: RecoveryShapeKind::Polygon, endings: [RecoveryLineEnding::None; 2], ..polyline(n, vertices) } }
fn patch(number: u32, subtype: RecoveryPatchSubtype) -> RecoveryPatch {
    RecoveryPatch { number, generation: 0, subtype, before: rect(5.0, 5.0, 50.0, 40.0), dx: 3.5, dy: -2.0, stroke: None, interior: None, width: None, endings: None, modified: DATE.into() }
}
fn page(source: u32) -> RecoveryPage { RecoveryPage { source, ..Default::default() } }
fn record(pages: Vec<RecoveryPage>) -> RecoveryRecord {
    let source_pages = pages.iter().map(|page| page.source + 1).max().unwrap_or(1).max(3);
    RecoveryRecord { active: true, generation: 3, revision: 2, current_page: 0, source_pages, source: identity(), edit_state: RecoveryEditState { pages, ..Default::default() } }
}
fn v4_record() -> RecoveryRecord {
    let mut first = page(0);
    first.drawings = vec![drawing(1, vec![stroke(3), stroke(1)])];
    first.shapes = vec![square(2), polyline(3, 4)];
    first.patches = vec![RecoveryPatch { stroke: Some(vec![0.0, 0.0, 1.0]), width: Some(3.0), ..patch(12, RecoveryPatchSubtype::Ink) }, RecoveryPatch { interior: Some(vec![]), endings: Some([RecoveryLineEnding::Butt, RecoveryLineEnding::Slash]), ..patch(40, RecoveryPatchSubtype::Line) }];
    let mut second = page(2);
    second.turns = 1;
    second.patches = vec![RecoveryPatch { dx: 0.0, dy: 0.0, width: Some(0.0), ..patch(7, RecoveryPatchSubtype::Square) }];
    record(vec![first, second])
}
fn version(bytes: &[u8]) -> u16 { u16::from_le_bytes([bytes[8], bytes[9]]) }
/// A signed frame holding `state` as given, stamped `version`, so decode's own checks are what refuse it.
fn frame(state_json: &[u8], version: u16, source_pages: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"SMACREC\0");
    bytes.extend_from_slice(&version.to_le_bytes());
    bytes.extend_from_slice(&3u64.to_le_bytes());
    bytes.extend_from_slice(&2u64.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&source_pages.to_le_bytes());
    bytes.extend_from_slice(&identity().bytes.to_le_bytes());
    bytes.extend_from_slice(&identity().sha256);
    bytes.extend_from_slice(&(state_json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(state_json);
    let digest = Sha256::digest(&bytes);
    bytes.extend_from_slice(&digest);
    bytes
}
fn state_frame(record: &RecoveryRecord, version: u16) -> Vec<u8> { frame(&serde_json::to_vec(&record.edit_state).unwrap(), version, record.source_pages) }
fn decode(bytes: &[u8]) -> Result<RecoveryRecord, String> { decode_recovery(bytes, identity(), None, 0) }
fn refused(hostile: &RecoveryRecord) {
    assert!(encode_recovery(hostile).is_err(), "encode must refuse");
    assert!(decode(&state_frame(hostile, 4)).is_err(), "decode must refuse");
}

#[test]
fn v4_round_trips_drawings_shapes_and_patches_bit_for_bit() {
    let mut expected = v4_record();
    expected.edit_state.pages[0].drawings[0].strokes[1] = PointBlob(vec![(-0.0, f32::from_bits(1)), (MAX_COORDINATE, -MAX_COORDINATE)]);
    let bytes = encode_recovery(&expected).unwrap();
    assert_eq!(version(&bytes), 4);
    let decoded = decode(&bytes).unwrap();
    assert_eq!(decoded, expected);
    let bits = |blob: &StrokePoints| blob.0.iter().map(|&(x, y)| (x.to_bits(), y.to_bits())).collect::<Vec<_>>();
    assert_eq!(bits(&decoded.edit_state.pages[0].drawings[0].strokes[1]), bits(&expected.edit_state.pages[0].drawings[0].strokes[1]));
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("\"strokes\":[\"") && text.contains("\"kind\":\"polyline\"") && text.contains("\"endings\":[\"Butt\",\"Slash\"]"));
}

#[test]
fn version_follows_content_and_v4_lists_are_omitted_when_empty() {
    let mut state = v4_record();
    for page in &mut state.edit_state.pages { page.drawings.clear(); page.shapes.clear(); page.patches.clear(); }
    let bytes = encode_recovery(&state).unwrap();
    assert_eq!(version(&bytes), 2);
    let text = String::from_utf8_lossy(&bytes);
    for key in ["drawings", "shapes", "patches"] { assert!(!text.contains(key)); }
    state.edit_state.pages[0].annotations.push(RecoveryAnnotation { id: uuid(9), kind: RecoveryAnnotationKind::Note, rect: rect(1.0, 1.0, 2.0, 2.0), contents: "n".into(), quads: vec![], created: None, modified: None });
    assert_eq!(version(&encode_recovery(&state).unwrap()), 3);
    // Each kind of version 4 content alone is enough for version 4.
    for which in 0..3 {
        let mut only = v4_record();
        for page in &mut only.edit_state.pages {
            if which != 0 { page.drawings.clear(); }
            if which != 1 { page.shapes.clear(); }
            if which != 2 { page.patches.clear(); }
        }
        assert_eq!(version(&encode_recovery(&only).unwrap()), 4);
    }
}

#[test]
fn stamped_version_must_equal_the_content_version() {
    let v4 = v4_record();
    for stamped in [1, 2, 3, 5, NEWEST_VERSION, NEWEST_VERSION + 1] { assert!(decode(&state_frame(&v4, stamped)).is_err(), "v4 content stamped {stamped}"); }
    let mut plain = v4_record();
    for page in &mut plain.edit_state.pages { page.drawings.clear(); page.shapes.clear(); page.patches.clear(); }
    assert!(decode(&state_frame(&plain, 2)).is_ok());
    assert!(decode(&state_frame(&plain, 4)).unwrap_err().contains("does not match"));
}

#[test]
fn earlier_payloads_are_unchanged_byte_for_byte() {
    let v2 = record(vec![RecoveryPage { source: 1, turns: 2, crop: Some(rect(1.0, 2.0, 300.0, 400.0)), annotations: vec![RecoveryAnnotation { id: "pdf-workstation-note-1".into(), kind: RecoveryAnnotationKind::Note, rect: rect(10.0, 20.0, 30.0, 50.0), contents: "a".into(), quads: vec![], created: None, modified: None }], ..Default::default() }]);
    let bytes = encode_recovery(&v2).unwrap();
    assert_eq!(version(&bytes), 2);
    let payload = &bytes[78..bytes.len() - 32];
    assert_eq!(std::str::from_utf8(payload).unwrap(), r#"{"pages":[{"source":1,"turns":2,"crop":{"left":1.0,"bottom":2.0,"right":300.0,"top":400.0},"annotations":[{"id":"pdf-workstation-note-1","kind":"note","rect":{"left":10.0,"bottom":20.0,"right":30.0,"top":50.0},"contents":"a","quads":[]}]}]}"#);
    let mut v3 = v2.clone();
    v3.edit_state.pages[0].annotations[0].created = Some(DATE.into());
    v3.edit_state.pages[0].annotations[0].modified = Some(DATE.into());
    let bytes = encode_recovery(&v3).unwrap();
    assert_eq!(version(&bytes), 3);
    assert_eq!(std::str::from_utf8(&bytes[78..bytes.len() - 32]).unwrap(), r#"{"pages":[{"source":1,"turns":2,"crop":{"left":1.0,"bottom":2.0,"right":300.0,"top":400.0},"annotations":[{"id":"pdf-workstation-note-1","kind":"note","rect":{"left":10.0,"bottom":20.0,"right":30.0,"top":50.0},"contents":"a","quads":[],"created":"D:20261205120000Z","modified":"D:20261205120000Z"}]}]}"#);
}

#[test]
fn drawing_limits_hold_at_the_cap_and_refuse_one_over() {
    let at = record(vec![RecoveryPage { drawings: vec![drawing(1, (0..MAX_DRAWING_STROKES).map(|_| stroke(1)).collect())], ..page(0) }]);
    assert!(decode(&encode_recovery(&at).unwrap()).is_ok());
    refused(&record(vec![RecoveryPage { drawings: vec![drawing(1, (0..=MAX_DRAWING_STROKES).map(|_| stroke(1)).collect())], ..page(0) }]));
    let points = record(vec![RecoveryPage { drawings: vec![drawing(1, vec![stroke(MAX_DRAWING_POINTS - 1), stroke(1)])], ..page(0) }]);
    assert!(decode(&encode_recovery(&points).unwrap()).is_ok());
    refused(&record(vec![RecoveryPage { drawings: vec![drawing(1, vec![stroke(MAX_DRAWING_POINTS), stroke(1)])], ..page(0) }]));
    // One stroke over the per-field limit is refused while it is parsed.
    let over = record(vec![RecoveryPage { drawings: vec![drawing(1, vec![PointBlob(vec![(1.0, 1.0); MAX_DRAWING_POINTS + 1])])], ..page(0) }]);
    assert!(decode(&state_frame(&over, 4)).unwrap_err().contains("malformed"));
    let bad = |change: &dyn Fn(&mut RecoveryDrawing)| { let mut hostile = record(vec![RecoveryPage { drawings: vec![drawing(1, vec![stroke(2)])], ..page(0) }]); change(&mut hostile.edit_state.pages[0].drawings[0]); refused(&hostile); };
    bad(&|d| d.strokes.clear());
    bad(&|d| d.strokes.push(PointBlob(vec![])));
    bad(&|d| d.width = 0.09);
    bad(&|d| d.width = 100.5);
    bad(&|d| d.opacity = 0.0);
    bad(&|d| d.opacity = 1.01);
    bad(&|d| d.color[1] = 1.5);
    bad(&|d| d.id = "pdf-workstation-note-1".into());
    bad(&|d| d.id = d.id.replacen("-4000-", "-5000-", 1));
    bad(&|d| d.id = "00000000-0000-4000-8000-00000000000A".into());
    bad(&|d| d.created = "D:20260230120000Z".into());
    bad(&|d| d.modified = "D:2026120512000Z".into());
    bad(&|d| d.strokes[0].0[0].0 = MAX_COORDINATE * 1.01);
}

#[test]
fn record_point_budget_is_shared_by_drawings_and_shapes() {
    let full = |extra: Option<RecoveryShape>| {
        let drawings = (0..(MAX_RECORD_POINTS / MAX_DRAWING_POINTS) as u64).map(|n| drawing(n + 1, vec![stroke(MAX_DRAWING_POINTS)])).collect();
        record(vec![RecoveryPage { drawings, shapes: extra.into_iter().collect(), ..page(0) }])
    };
    let at = full(None);
    let bytes = encode_recovery(&at).unwrap();
    assert!(bytes.len() < 32 * 1024 * 1024);
    assert_eq!(decode(&bytes).unwrap(), at);
    let mut line = polyline(99, 2);
    line.kind = RecoveryShapeKind::Line;
    refused(&full(Some(line)));
}

#[test]
fn shape_rules_follow_the_kind() {
    assert!(encode_recovery(&record(vec![RecoveryPage { shapes: vec![polygon(1, MAX_SHAPE_VERTICES)], ..page(0) }])).is_ok());
    let over = record(vec![RecoveryPage { shapes: vec![polygon(1, MAX_SHAPE_VERTICES + 1)], ..page(0) }]);
    assert!(encode_recovery(&over).is_err());
    assert!(decode(&state_frame(&over, 4)).unwrap_err().contains("malformed"));
    let bad = |shape: RecoveryShape| refused(&record(vec![RecoveryPage { shapes: vec![shape], ..page(0) }]));
    bad(RecoveryShape { points: PointBlob(vec![(1.0, 1.0)]), ..square(1) });
    bad(RecoveryShape { inset: [-1.0, 0.0, 0.0, 0.0], ..square(1) });
    bad(RecoveryShape { endings: [RecoveryLineEnding::Circle, RecoveryLineEnding::None], ..square(1) });
    bad(RecoveryShape { inset: [1.0, 0.0, 0.0, 0.0], ..polyline(1, 3) });
    bad(RecoveryShape { kind: RecoveryShapeKind::Line, ..polyline(1, 3) });
    bad(polygon(1, 2));
    bad(polyline(1, 1));
    bad(RecoveryShape { endings: [RecoveryLineEnding::Circle, RecoveryLineEnding::None], ..polygon(1, 3) });
    bad(RecoveryShape { dash: Some(vec![]), ..square(1) });
    bad(RecoveryShape { dash: Some(vec![0.0, 0.0]), ..square(1) });
    bad(RecoveryShape { dash: Some(vec![1001.0]), ..square(1) });
    bad(RecoveryShape { stroke: vec![0.0, 0.0], ..square(1) });
    bad(RecoveryShape { interior: vec![2.0], ..square(1) });
    bad(RecoveryShape { width: 101.0, ..square(1) });
    bad(RecoveryShape { opacity: -0.1, ..square(1) });
    bad(RecoveryShape { rect: rect(10.0, 10.0, 2.0e7, 20.0), ..square(1) });
    bad(RecoveryShape { rect: rect(10.0, 10.0, 5.0, 20.0), ..square(1) });
    bad(RecoveryShape { created: "D:2026120512000Z".into(), ..square(1) });
    let nine = record(vec![RecoveryPage { shapes: vec![RecoveryShape { dash: Some(vec![1.0; 9]), ..square(1) }], ..page(0) }]);
    assert!(encode_recovery(&nine).is_err());
    assert!(decode(&state_frame(&nine, 4)).unwrap_err().contains("malformed"));
    assert!(encode_recovery(&record(vec![RecoveryPage { shapes: vec![RecoveryShape { dash: Some(vec![1.0; 8]), ..square(1) }], ..page(0) }])).is_ok());
}

#[test]
fn patch_rules_one_net_patch_per_object_in_order() {
    let on = |pages: Vec<RecoveryPage>| record(pages);
    let with = |patches: Vec<RecoveryPatch>| on(vec![RecoveryPage { patches, ..page(0) }]);
    refused(&with(vec![patch(3, RecoveryPatchSubtype::Ink), patch(2, RecoveryPatchSubtype::Ink)]));
    refused(&with(vec![patch(3, RecoveryPatchSubtype::Ink), patch(3, RecoveryPatchSubtype::Ink)]));
    assert!(encode_recovery(&with(vec![patch(3, RecoveryPatchSubtype::Ink), RecoveryPatch { generation: 1, ..patch(3, RecoveryPatchSubtype::Ink) }])).is_ok());
    refused(&on(vec![RecoveryPage { patches: vec![patch(3, RecoveryPatchSubtype::Ink)], ..page(0) }, RecoveryPage { patches: vec![patch(3, RecoveryPatchSubtype::Square)], ..page(1) }]));
    let bad = |hostile: RecoveryPatch| refused(&with(vec![hostile]));
    bad(RecoveryPatch { dx: 0.0, dy: -0.0, ..patch(3, RecoveryPatchSubtype::Ink) });
    bad(patch(0, RecoveryPatchSubtype::Ink));
    bad(RecoveryPatch { interior: Some(vec![]), ..patch(3, RecoveryPatchSubtype::Ink) });
    bad(RecoveryPatch { endings: Some([RecoveryLineEnding::None; 2]), ..patch(3, RecoveryPatchSubtype::Ink) });
    bad(RecoveryPatch { endings: Some([RecoveryLineEnding::None; 2]), ..patch(3, RecoveryPatchSubtype::Circle) });
    bad(RecoveryPatch { stroke: Some(vec![0.5, 0.5]), ..patch(3, RecoveryPatchSubtype::Square) });
    bad(RecoveryPatch { width: Some(f32::NAN), ..patch(3, RecoveryPatchSubtype::Square) });
    bad(RecoveryPatch { dx: f32::INFINITY, ..patch(3, RecoveryPatchSubtype::Square) });
    bad(RecoveryPatch { dy: MAX_MOVE * 1.01, ..patch(3, RecoveryPatchSubtype::Square) });
    bad(RecoveryPatch { before: rect(5.0, 5.0, 5.0, 40.0), ..patch(3, RecoveryPatchSubtype::Square) });
    bad(RecoveryPatch { modified: "D:20261305120000Z".into(), ..patch(3, RecoveryPatchSubtype::Square) });
    let full = |count: u32| with((1..=count).map(|number| patch(number, RecoveryPatchSubtype::Polygon)).collect());
    assert!(encode_recovery(&full(MAX_PATCHES as u32)).is_ok());
    let over = full(MAX_PATCHES as u32 + 1);
    assert!(encode_recovery(&over).is_err());
    assert!(decode(&state_frame(&over, 4)).unwrap_err().contains("malformed"));
}

#[test]
fn ids_are_unique_across_notes_drawings_and_shapes_and_objects_share_one_budget() {
    let mut hostile = v4_record();
    hostile.edit_state.pages[0].shapes[0].id = hostile.edit_state.pages[0].drawings[0].id.clone();
    refused(&hostile);
    let mut hostile = v4_record();
    hostile.edit_state.pages[1].annotations.push(RecoveryAnnotation { id: uuid(1), kind: RecoveryAnnotationKind::Note, rect: rect(1.0, 1.0, 2.0, 2.0), contents: "n".into(), quads: vec![], created: Some(DATE.into()), modified: Some(DATE.into()) });
    refused(&hostile);
    let objects = |shapes: u64| record(vec![RecoveryPage { drawings: (1..=500).map(|n| drawing(n, vec![stroke(1)])).collect(), shapes: (501..501 + shapes).map(square).collect(), ..page(0) }]);
    assert!(encode_recovery(&objects(500)).is_ok());
    refused(&objects(501));
}

#[test]
fn non_canonical_and_out_of_range_point_text_is_refused() {
    let base = record(vec![RecoveryPage { drawings: vec![drawing(1, vec![PointBlob(vec![(1.0, 2.0), (3.0, 4.0)])])], ..page(0) }]);
    let json = String::from_utf8(serde_json::to_vec(&base.edit_state).unwrap()).unwrap();
    let good = PointBlob::<0, 8>(vec![(1.0, 2.0), (3.0, 4.0)]);
    let good_text = serde_json::to_value(&good).unwrap().as_str().unwrap().to_owned();
    assert!(json.contains(&good_text));
    assert!(decode(&frame(json.as_bytes(), 4, 3)).is_ok());
    let with_text = |text: &str| frame(json.replace(&good_text, text).as_bytes(), 4, 3);
    let bits = |values: &[f32]| base64_of(&values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>());
    let unpadded = good_text.trim_end_matches('=').to_owned();
    let twelve = base64_of(&[0u8; 12]);
    let trailing = { let mut text = base64_of(&[0u8; 8]); let last = text.pop().unwrap(); assert_eq!(last, '='); let mut chars: Vec<char> = text.chars().collect(); let position = chars.len() - 1; chars[position] = 'B'; chars.into_iter().collect::<String>() + "=" };
    let hostile = [
        format!(" {good_text}"),
        format!("{good_text}\\n"),
        good_text.replace('A', "\\u0041"),
        good_text.replace('+', "-").replace('/', "_") + "-",
        unpadded,
        format!("{good_text}="),
        trailing,
        twelve,
        bits(&[f32::NAN, 1.0]),
        bits(&[f32::INFINITY, 1.0]),
        bits(&[1.0, 1.1e7]),
        "@@@@".to_owned(),
        String::new(),
    ];
    for text in hostile { assert!(decode(&with_text(&text)).is_err(), "accepted {text:?}"); }
    let over_long = "A".repeat(1_398_108);
    assert!(decode(&with_text(&over_long)).unwrap_err().contains("malformed"));
}

/// S1 code review P3 3: an empty list or an explicit null that the encoder omits is not canonical, so it is
/// refused even though it parses, and the record version check is never reached with it.
#[test]
fn empty_lists_and_explicit_nulls_are_refused_as_non_canonical() {
    let base = record(vec![RecoveryPage { drawings: vec![drawing(1, vec![stroke(2)])], patches: vec![patch(5, RecoveryPatchSubtype::Square)], ..page(0) }]);
    let json = String::from_utf8(serde_json::to_vec(&base.edit_state).unwrap()).unwrap();
    assert!(decode(&frame(json.as_bytes(), 4, 3)).is_ok());
    assert!(json.contains(r#""patches":["#) && !json.contains(r#""stroke":"#) && !json.contains(r#""shapes":"#));
    let hostile = [
        json.replacen(r#""drawings":["#, r#""shapes":[],"drawings":["#, 1),
        json.replacen(r#""patches":["#, r#""shapes":[],"patches":["#, 1),
        json.replacen(r#""dx":"#, r#""stroke":null,"dx":"#, 1),
        json.replacen(r#""dx":"#, r#""endings":null,"dx":"#, 1),
    ];
    for text in &hostile {
        assert_ne!(text, &json, "the probe must change the payload");
        assert!(decode(&frame(text.as_bytes(), 4, 3)).is_err(), "{text}");
    }
    let plain = record(vec![RecoveryPage { turns: 1, ..page(0) }]);
    let plain_json = String::from_utf8(serde_json::to_vec(&plain.edit_state).unwrap()).unwrap();
    assert!(decode(&frame(plain_json.as_bytes(), 2, 3)).is_ok());
    let empty_drawings = plain_json.replacen(r#""turns":1"#, r#""turns":1,"drawings":[]"#, 1);
    assert_ne!(empty_drawings, plain_json);
    for version in [2, 4] { assert!(decode(&frame(empty_drawings.as_bytes(), version, 3)).is_err(), "version {version}"); }
}

fn base64_of(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for index in 0..4 { out.push(if index <= chunk.len() { TABLE[(value >> (18 - 6 * index)) as usize & 63] as char } else { '=' }); }
    }
    out
}

#[test]
fn unknown_fields_and_names_are_refused() {
    let json = String::from_utf8(serde_json::to_vec(&v4_record().edit_state).unwrap()).unwrap();
    assert!(decode(&frame(json.as_bytes(), 4, 3)).is_ok());
    for (from, to) in [("\"kind\":\"polyline\"", "\"kind\":\"path\""), ("\"OpenArrow\"", "\"openarrow\""), ("\"subtype\":\"ink\"", "\"subtype\":\"freetext\""), ("\"opacity\":1.0,", "\"opacity\":1.0,\"author\":\"x\","), ("\"dx\":3.5", "\"dx\":3.5,\"key\":1"), ("\"turns\":1", "\"turns\":1,\"links\":[]")] {
        assert!(json.contains(from), "{from}");
        assert!(decode(&frame(json.replacen(from, to, 1).as_bytes(), 4, 3)).is_err(), "{to}");
    }
}

#[test]
fn list_lengths_are_refused_while_parsing() {
    let quads = format!(r#"{{"pages":[{{"source":0,"turns":0,"crop":null,"annotations":[{{"id":"pdf-workstation-highlight-1","kind":"text_highlight","rect":{{"left":1.0,"bottom":1.0,"right":2.0,"top":2.0}},"contents":"","quads":[{}]}}]}}]}}"#, vec![r#"{"left":1.0,"bottom":1.0,"right":2.0,"top":2.0}"#; 257].join(","));
    assert!(decode(&frame(quads.as_bytes(), 2, 3)).unwrap_err().contains("malformed"));
    let annotations = format!(r#"{{"pages":[{{"source":0,"turns":0,"crop":null,"annotations":[{}]}}]}}"#, vec![r#"{"id":"pdf-workstation-note-1","kind":"note","rect":{"left":1.0,"bottom":1.0,"right":2.0,"top":2.0},"contents":"x","quads":[]}"#; 1_001].join(","));
    assert!(decode(&frame(annotations.as_bytes(), 2, 3)).unwrap_err().contains("malformed"));
    let colour = String::from_utf8(serde_json::to_vec(&v4_record().edit_state).unwrap()).unwrap().replacen("\"stroke\":[1.0,0.0,0.0]", "\"stroke\":[1.0,0.0,0.0,0.0,0.0]", 1);
    assert!(decode(&frame(colour.as_bytes(), 4, 3)).unwrap_err().contains("malformed"));
}

/// Deterministic xorshift, so a failing iteration can be replayed from its seed.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 }
    fn below(&mut self, bound: usize) -> usize { (self.next() % bound.max(1) as u64) as usize }
}

/// SM7 J8: mutate v4 (and earlier) frames, re-sign them, and require `Err` or a record that `validate` accepts
/// (re-encoding succeeds), never a panic. `PDF_WORKSTATION_JOURNAL_MUTATIONS` and `PDF_WORKSTATION_JOURNAL_SEEDS` scale it for
/// the recorded long run; CI uses the small default.
#[test]
fn mutated_frames_never_panic_and_never_decode_to_an_invalid_record() {
    let iterations: u64 = std::env::var("PDF_WORKSTATION_JOURNAL_MUTATIONS").ok().and_then(|value| value.parse().ok()).unwrap_or(3_000);
    let seeds: Vec<u64> = std::env::var("PDF_WORKSTATION_JOURNAL_SEEDS").ok().map(|value| value.split(',').filter_map(|seed| seed.trim().parse().ok()).collect()).unwrap_or_else(|| vec![0x5eed_0001, 0x5eed_0002, 0x5eed_0003]);
    let mut v3 = v4_record();
    for page in &mut v3.edit_state.pages { page.drawings.clear(); page.shapes.clear(); page.patches.clear(); }
    v3.edit_state.pages[0].annotations.push(RecoveryAnnotation { id: uuid(70), kind: RecoveryAnnotationKind::TextHighlight, rect: rect(1.0, 1.0, 4.0, 4.0), contents: String::new(), quads: vec![rect(1.0, 1.0, 2.0, 4.0), rect(2.0, 1.0, 4.0, 4.0)], created: Some(DATE.into()), modified: Some(DATE.into()) });
    let bases = [encode_recovery(&v4_record()).unwrap(), encode_recovery(&v3).unwrap()];
    const TOKENS: &[&[u8]] = &[b"[", b"]", b"{", b"}", b"\"", b",", b":", b"null", b"-", b"0", b"1e39", b"-0.0", b"NaN", b"\"AAAAAAAAAAA=\"", b"\"AACAfwAAgD8=\"", b"\\u0000", b"\"ink\"", b"\"square\"", b"[[]]", b"999999999999"];
    let (mut accepted, mut accepted_v4, mut total) = (0u64, 0u64, 0u64);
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
            if rng.below(16) != 0 {
                let payload = (bytes.len() - 32).saturating_sub(78) as u32;
                if bytes.len() >= 110 { bytes[74..78].copy_from_slice(&payload.to_le_bytes()); }
            }
            if bytes.len() >= 110 && rng.below(16) != 0 { let end = bytes.len() - 32; let digest = Sha256::digest(&bytes[..end]); bytes[end..].copy_from_slice(&digest); }
            total += 1;
            if let Ok(record) = decode_recovery(&bytes, identity(), None, 0) {
                accepted += 1;
                if record.edit_state.pages.iter().any(RecoveryPage::has_v4_content) { accepted_v4 += 1; }
                assert!(encode_recovery(&record).is_ok(), "seed {seed:#x}: decoded a record that validate refuses");
            }
        }
    }
    eprintln!("journal mutation loop: {total} frames, {accepted} decoded to valid records, {accepted_v4} of them with version 4 content");
}

/// These bytes were taken from the code before version 7, which must not change them (SM7 B1).
#[test]
fn version_4_payload_is_unchanged_byte_for_byte() {
    let bytes = encode_recovery(&v4_record()).unwrap();
    assert_eq!(version(&bytes), 4);
    let digest = Sha256::digest(&bytes[78..bytes.len() - 32]).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    assert_eq!(digest, "9ab35632e757e34d4e41d8c9fbb527bfacdecd0d0acd50c119f41ee4ebfedea0");
}
