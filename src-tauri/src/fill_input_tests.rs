use super::*;
use serde_json::{json, Value};

const PAGE: CropBox = CropBox { left: 10.0, bottom: 20.0, right: 310.0, top: 420.0 };
fn frame(turns: i32) -> PageFrame { PageFrame::new(PAGE, turns).unwrap() }
fn input(value: Value) -> Result<MarkInput, String> { serde_json::from_value(value).map_err(|error| error.to_string()) }
fn mark(value: Value) -> Result<NewMark, String> { input(value)?.resolve(&SignaturePictures::default()) }
fn change(value: Value) -> MarkChange { serde_json::from_value(value).unwrap() }
fn item(new: NewMark, frame: &PageFrame) -> FillItem { let (rect, turns) = new.placed(frame).unwrap(); FillItem { id: "a".into(), rect, turns, colour: new.colour, kind: new.kind } }
fn text(x: f64, y: f64, text: &str) -> Value { json!({ "x": x, "y": y, "colour": [0, 0, 0], "kind": { "text": { "text": text, "size": 12 } } }) }
fn near(a: f64, b: f64) -> bool { (a - b).abs() < 1e-4 }

#[test]
fn input_past_a_limit_or_with_an_unknown_part_is_refused() {
    let drawing = |strokes: usize, points: usize| json!({ "x": 0.1, "y": 0.1, "width": 0.3, "height": 0.1, "colour": [0, 0, 0], "kind": { "signatureDrawing": { "width": 1.5, "strokes": vec![vec![[0.5, 0.25]; points]; strokes] } } });
    assert!(mark(drawing(1, MAX_STROKE_POINTS)).is_ok() && mark(drawing(MAX_STROKES, 64)).is_ok());
    for (value, reason) in [
        (drawing(1, MAX_STROKE_POINTS + 1), "8192"), (drawing(MAX_STROKES + 1, 1), "128"), (drawing(2, MAX_STROKE_POINTS), "too many strokes"), (drawing(0, 1), "Draw the signature"),
        (text(0.1, 0.1, &"\u{e9}".repeat(4 * MAX_TEXT_CHARS)), "1000 characters"),
        (json!({ "x": 0, "y": 0, "colour": [0, 0], "kind": { "dot": {} } }), "invalid"),
        (json!({ "x": 0, "y": 0, "colour": [0, 0, 0], "kind": { "dot": {} }, "path": "x" }), "unknown field"),
        (json!({ "x": 0, "y": 0, "colour": [0, 0, 0], "kind": { "stamp": {} } }), "unknown variant"),
        (json!({ "x": 0, "y": 0, "width": 0.1, "colour": [0, 0, 0], "kind": { "dot": {} } }), "size"),
        (json!({ "x": 0, "y": 0, "width": 0.1, "height": 0.1, "colour": [0, 0, 0], "kind": { "signaturePicture": { "picture": "gone" } } }), "Choose the signature picture again"),
    ] { let error = mark(value).err().unwrap_or_else(|| panic!("{reason}")); assert!(error.contains(reason), "{reason}: {error}"); }
    // A drawing is sent as it was drawn, y down; the model counts from the lower left.
    let FillKind::Signature(Signature::Strokes(strokes)) = mark(drawing(1, 1)).unwrap().kind else { panic!() };
    assert_eq!(strokes.strokes()[0][0], (0.5, 0.75));
}

/// The box is as large as the text needs, wherever the window thinks it ends, and upright as the page is shown.
#[test]
fn text_gets_a_box_of_its_own_size_and_other_marks_the_box_they_are_given() {
    for turns in 0..4 {
        let frame = frame(turns);
        let item = item(mark(text(0.2, 0.3, "Fits exactly")).unwrap(), &frame);
        assert_eq!(item.turns, turns as u8);
        let shown = displayed_rect(&frame, item.rect).unwrap();
        assert!(near(shown.x, 0.2) && near(shown.y, 0.3), "{turns}: {shown:?}");
        let extent = fill_items::text_extent(&item.kind).unwrap().unwrap();
        assert!((item.upright_size().0 - extent.0).abs() < 1e-3 && (item.upright_size().1 - extent.1).abs() < 1e-3, "{turns}");
        assert_eq!(mark(text(0.9, 0.3, "Runs over the edge of the page")).unwrap().placed(&frame).unwrap_err(), TEXT_OFF_PAGE);
        let mut sized = text(0.2, 0.3, "x"); sized["width"] = json!(0.1); sized["height"] = json!(0.1);
        assert_eq!(mark(sized).unwrap().placed(&frame).unwrap_err(), SIZE);
        let tick = |x: f64, width: f64| mark(json!({ "x": x, "y": 0.5, "width": width, "height": 0.05, "colour": [0, 0, 0], "kind": { "tick": { "width": 1.5 } } })).unwrap().placed(&frame);
        let shown = displayed_rect(&frame, tick(0.95, 0.05).unwrap().0).unwrap();
        assert!(near(shown.x, 0.95) && near(shown.width, 0.05) && near(shown.height, 0.05), "{turns}: {shown:?}");
        assert_eq!(tick(0.96, 0.05).unwrap_err(), OFF_PAGE); assert_eq!(tick(0.5, 0.0).unwrap_err(), SIZE); assert_eq!(tick(0.5, 1e300).unwrap_err(), OFF_PAGE);
    }
    // JSON has no NaN: it arrives as a size that is not there.
    assert_eq!(mark(json!({ "x": 0.1, "y": 0.1, "width": f64::NAN, "height": 0.1, "colour": [0, 0, 0], "kind": { "dot": {} } })).err().unwrap(), SIZE);
    assert!(mark(json!({ "x": 0.1, "y": 0.1, "colour": [0, 0, 0], "kind": { "dot": {} } })).unwrap().placed(&frame(0)).is_err(), "a dot needs a size");
    for wrong in ["", " ", "tab\there", "\u{4e2d}"] { let error = mark(text(0.1, 0.1, wrong)).unwrap().placed(&frame(0)).unwrap_err(); assert!(wrong.trim().is_empty() || !error.contains(wrong), "{error}"); }
}

#[test]
fn a_change_keeps_what_it_does_not_name() {
    let upright = frame(0);
    let start = item(mark(text(0.2, 0.3, "First")).unwrap(), &upright);
    for turns in 0..4 {
        let frame = frame(turns);
        // Longer text keeps the corner where the text starts, also after the page was turned.
        let longer = change(json!({ "text": "First and more" })).applied(&frame, &start).unwrap();
        assert_eq!((longer.rect.left, longer.rect.top, longer.turns), (start.rect.left, start.rect.top, 0)); assert!(longer.rect.right > start.rect.right);
        let moved = change(json!({ "x": 0.4, "y": 0.5 })).applied(&frame, &start).unwrap();
        let (before, after) = (displayed_rect(&frame, start.rect).unwrap(), displayed_rect(&frame, moved.rect).unwrap());
        assert!(near(after.x, 0.4) && near(after.y, 0.5) && near(after.width, before.width) && near(after.height, before.height), "{turns}: {after:?}");
        assert!(moved.kind == start.kind && moved.turns == 0);
        // Up to the edge, but not over it.
        let edge = change(json!({ "x": 1.0 - before.width, "y": 1.0 - before.height })).applied(&frame, &start).unwrap(); assert!(PAGE.contains(edge.rect));
        assert_eq!(change(json!({ "x": 1.01 - before.width, "y": 0.5 })).applied(&frame, &start).err().unwrap(), TEXT_OFF_PAGE);
    }
    assert_eq!(change(json!({ "colour": [1, 0, 0] })).applied(&upright, &start).unwrap(), FillItem { colour: [1.0, 0.0, 0.0], ..start.clone() });
    assert_eq!(change(json!({ "text": "First" })).applied(&upright, &start).unwrap(), start);
    let tick = item(mark(json!({ "x": 0.1, "y": 0.1, "width": 0.1, "height": 0.1, "colour": [0, 0, 0], "kind": { "tick": { "width": 1.5 } } })).unwrap(), &upright);
    let sized = change(json!({ "x": 0.1, "y": 0.1, "width": 0.2, "height": 0.15, "line": 3 })).applied(&upright, &tick).unwrap();
    assert!((sized.upright_size().0 - 60.0).abs() < 1e-3 && (sized.upright_size().1 - 60.0).abs() < 1e-3);
    for (value, target) in [(json!({ "line": 2 }), &start), (json!({ "text": "x" }), &tick), (json!({ "size": 9 }), &tick), (json!({ "x": 0.1 }), &tick), (json!({ "width": 0.1, "height": 0.1 }), &tick), (json!({ "x": 0.1, "y": 0.1, "width": 0.1, "height": 0.1 }), &start)] {
        assert!(change(value.clone()).applied(&upright, target).is_err(), "{value}");
    }
    assert!(serde_json::from_value::<MarkChange>(json!({ "kind": "tick" })).is_err());
}

#[test]
fn the_list_shows_each_mark_as_the_page_is_shown() {
    let start = item(mark(text(0.2, 0.3, "Listed")).unwrap(), &frame(0));
    let spec = PageSpec { source: 0, turns: 0, crop: None, notes: Vec::new(), drawings: Vec::new(), shapes: Vec::new(), shape_patches: Vec::new(), text_boxes: Vec::new(), text_patches: Vec::new(), fills: vec![start] };
    let list = listed(Some(&frame(1)), 3, &spec);
    assert_eq!((list[0].page, list[0].turned, list[0].kind, list[0].text.as_deref(), list[0].size, list[0].line), (3, 1, "text", Some("Listed"), Some(12.0), None));
    assert!(listed(None, 0, &spec)[0].rect.is_none());
    let json = serde_json::to_value(&list[0]).unwrap(); assert!(json.get("line").is_none() && json["rect"]["x"].is_number(), "{json}");
}
