//! Tests for the shape commands' input (P2-10 8b; SM7 S5, S15).
use super::*;
use serde_json::json;

fn frame(turns: i32) -> PageFrame { PageFrame::new(CropBox { left: 0.0, bottom: 0.0, right: 600.0, top: 800.0 }, turns).unwrap() }
fn input(value: serde_json::Value) -> Result<ShapeInput, serde_json::Error> { serde_json::from_value(value) }
fn square() -> serde_json::Value { json!({ "kind": "square", "rect": { "x": 0.1, "y": 0.25, "width": 0.5, "height": 0.25 }, "stroke": [1, 0, 0], "width": 1, "opacity": 1 }) }

#[test]
fn shape_input_is_typed_bounded_and_refuses_unknown_fields_and_names() {
    let parsed = input(square()).unwrap();
    assert_eq!((parsed.kind, parsed.stroke.0.clone(), parsed.interior.0.len(), parsed.dash.clone(), parsed.endings), (ShapeKindInput::Square, vec![1.0, 0.0, 0.0], 0, None, None));
    let mut unknown = square(); unknown["author"] = json!("x");
    assert!(input(unknown).is_err(), "unknown field");
    let mut nested = square(); nested["rect"]["rotation"] = json!(90);
    assert!(input(nested).is_err(), "unknown field in the box");
    assert!(input(json!({ "kind": "ink", "width": 1, "opacity": 1 })).is_err(), "unknown kind");
    assert!(input(json!({ "kind": "Square", "width": 1, "opacity": 1 })).is_err(), "kinds are lower case");
    let line = |endings: serde_json::Value| input(json!({ "kind": "line", "points": [[0.1, 0.1], [0.5, 0.5]], "stroke": [0], "width": 1, "opacity": 1, "endings": endings }));
    assert_eq!(line(json!(["OpenArrow", "None"])).unwrap().endings, Some([EndingName(LineEnding::OpenArrow), EndingName(LineEnding::None)]));
    for bad in [json!(["openarrow", "None"]), json!(["Arrow", "None"]), json!(["None"]), json!(["None", "None", "None"]), json!([1, 2])] { assert!(line(bad.clone()).is_err(), "{bad}"); }
    // Bounds hold through a parsed value (Tauri hands the command one) and refuse one past the limit.
    let points = |count: usize| input(json!({ "kind": "polyline", "points": vec![json!([0.5, 0.5]); count], "stroke": [0], "width": 1, "opacity": 1 }));
    assert_eq!(points(MAX_SHAPE_VERTICES).unwrap().points.unwrap().0.len(), MAX_SHAPE_VERTICES);
    assert!(points(MAX_SHAPE_VERTICES + 1).unwrap_err().to_string().contains("4096"));
    let mut colour = square(); colour["stroke"] = json!([0, 0, 0, 0, 0]);
    assert!(input(colour).is_err(), "five colour components");
    let mut dash = square(); dash["dash"] = json!(vec![1; MAX_DASH_ENTRIES + 1]);
    assert!(input(dash).is_err(), "nine dash entries");
    let text = format!(r#"{{"kind":"polygon","points":[{}],"stroke":[0],"width":1,"opacity":1}}"#, vec!["[0.5,0.5]"; MAX_SHAPE_VERTICES + 1].join(","));
    assert!(serde_json::from_str::<ShapeInput>(&text).is_err(), "and through text");
}

#[test]
fn a_shape_maps_through_every_quarter_turn_and_refuses_off_page_points() {
    let parsed = input(square()).unwrap();
    // Displayed box x 0.1..0.6, y 0.25..0.5 of the shown page.
    let expected = [
        CropBox { left: 60.0, bottom: 400.0, right: 360.0, top: 600.0 },
        CropBox { left: 150.0, bottom: 80.0, right: 300.0, top: 480.0 },
        CropBox { left: 240.0, bottom: 200.0, right: 540.0, top: 400.0 },
        CropBox { left: 300.0, bottom: 320.0, right: 450.0, top: 720.0 },
    ];
    for turns in 0..4 {
        let shape = source_shape(&frame(turns), &parsed).unwrap();
        let rect = shape.rect;
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(close(rect.left, expected[turns as usize].left) && close(rect.bottom, expected[turns as usize].bottom) && close(rect.right, expected[turns as usize].right) && close(rect.top, expected[turns as usize].top), "{turns}: {rect:?}");
        assert_eq!((shape.kind, shape.inset, shape.endings), (ShapeKind::Square, [0.0; 4], [LineEnding::None; 2]));
    }
    let mut off = square(); off["rect"]["width"] = json!(0.95);
    assert_eq!(source_shape(&frame(0), &input(off).unwrap()).unwrap_err(), "Every point of a shape must be on the page.");
    for (field, value) in [("width", json!(0)), ("height", json!(-0.1))] { let mut bad = square(); bad["rect"][field] = value; assert!(source_shape(&frame(0), &input(bad).unwrap()).is_err(), "{field}"); }
    let line = input(json!({ "kind": "line", "points": [[0.25, 0.5], [0.75, 0.25]], "stroke": [0, 0, 1], "width": 2, "opacity": 1, "endings": ["None", "ClosedArrow"] })).unwrap();
    let shape = source_shape(&frame(0), &line).unwrap();
    assert_eq!(shape.points, vec![(150.0, 400.0), (450.0, 600.0)]);
    assert_eq!(shape.rect, fitted_rect(&shape).unwrap(), "a line gets the box it is drawn in");
    assert!(shape.rect.left < 150.0 && shape.rect.top > 600.0);
    let off_line = json!({ "kind": "line", "points": [[0.25, 0.5], [1.5, 0.25]], "stroke": [0], "width": 1, "opacity": 1 });
    assert!(source_shape(&frame(0), &input(off_line).unwrap()).is_err());
    assert!(input(json!({ "kind": "line", "points": [[0.25, 0.5], [null, 0.25]], "stroke": [0], "width": 1, "opacity": 1 })).is_err());
}

#[test]
fn every_value_is_checked_after_mapping() {
    let shape = |value: serde_json::Value| source_shape(&frame(1), &input(value).unwrap());
    assert!(shape(json!({ "kind": "square", "points": [[0.1, 0.1], [0.2, 0.2]], "rect": { "x": 0.1, "y": 0.1, "width": 0.2, "height": 0.2 }, "stroke": [0], "width": 1, "opacity": 1 })).is_err(), "a box with points");
    assert!(shape(json!({ "kind": "circle", "stroke": [0], "width": 1, "opacity": 1 })).is_err(), "an oval without a box");
    assert!(shape(json!({ "kind": "line", "rect": { "x": 0.1, "y": 0.1, "width": 0.2, "height": 0.2 }, "stroke": [0], "width": 1, "opacity": 1 })).is_err(), "a line with a box");
    assert!(shape(json!({ "kind": "line", "points": [[0.1, 0.1], [0.2, 0.2], [0.3, 0.3]], "stroke": [0], "width": 1, "opacity": 1 })).is_err(), "a line has two points");
    assert!(shape(json!({ "kind": "polygon", "points": [[0.1, 0.1], [0.2, 0.2]], "stroke": [0], "width": 1, "opacity": 1 })).is_err(), "a polygon has three");
    let mut square = square();
    for (field, value) in [("stroke", json!([2, 0, 0])), ("interior", json!([0, 0])), ("width", json!(101)), ("width", json!(-1)), ("opacity", json!(1.5)), ("dash", json!([0, 0])), ("dash", json!([1001])), ("endings", json!(["OpenArrow", "None"]))] {
        let mut bad = square.clone(); bad[field] = value.clone();
        assert!(shape(bad).is_err(), "{field} {value}");
    }
    // A line or polyline is drawn only by its stroke (code review P3 2): a fill alone or a width of 0 refuses.
    for kind in ["line", "polyline"] {
        for (stroke, width) in [(json!([]), json!(1)), (json!([0]), json!(0))] {
            let open = json!({ "kind": kind, "points": [[0.1, 0.1], [0.4, 0.4]], "stroke": stroke, "interior": [0, 0, 1], "width": width, "opacity": 1 });
            assert_eq!(shape(open).unwrap_err(), crate::annotation_shape_plan::OPEN_SHAPE_NEEDS_STROKE, "{kind} {stroke} {width}");
        }
    }
    square["dash"] = json!([3, 2]); square["interior"] = json!([1, 1, 0]);
    let dashed = shape(square).unwrap();
    assert_eq!((dashed.dash, dashed.interior), (Some(vec![3.0, 2.0]), vec![1.0, 1.0, 0.0]));
}

#[test]
fn a_style_change_takes_only_colours_width_and_endings() {
    let style = |value: serde_json::Value| serde_json::from_value::<ShapeStyleInput>(value);
    assert_eq!(style(json!({ "stroke": [1, 0, 0], "width": 0.5 })).unwrap().style().unwrap(), ShapeStyle { stroke: Some(vec![1.0, 0.0, 0.0]), width: Some(0.5), ..ShapeStyle::default() });
    assert_eq!(style(json!({ "interior": [], "endings": ["None", "OpenArrow"] })).unwrap().style().unwrap(), ShapeStyle { interior: Some(Vec::new()), endings: Some([LineEnding::None, LineEnding::OpenArrow]), ..ShapeStyle::default() });
    for field in ["opacity", "dash", "modified", "rect"] { assert!(style(json!({ "width": 1, field: 1 })).is_err(), "{field} is not a style value for another app's shape (C5)"); }
    assert_eq!(style(json!({})).unwrap().style().unwrap_err(), "Choose a colour, width or line ending to change.");
    for bad in [json!({ "stroke": [0, 0] }), json!({ "interior": [1.5] }), json!({ "width": 100.5 }), json!({ "width": -0.1 })] { assert!(style(bad.clone()).unwrap().style().is_err(), "{bad}"); }
    assert!(style(json!({ "stroke": [0, 0, 0, 0, 0] })).is_err());
}

/// P2-10 8c: the values the annotation list sends for an app shape give the same shape back through `source_shape`,
/// at every quarter turn.
#[test]
fn a_listed_app_shape_round_trips_through_the_input_at_every_quarter_turn() {
    let line = json!({ "kind": "line", "points": [[0.25, 0.5], [0.75, 0.25]], "stroke": [0, 0, 1], "width": 2, "opacity": 0.5, "endings": ["None", "OpenArrow"] });
    for turns in 0..4 {
        for value in [square(), line.clone()] {
            let shape = source_shape(&frame(turns), &input(value.clone()).unwrap()).unwrap();
            let app = AppShape { id: "00000000-0000-4000-8000-000000000001".into(), shape: shape.clone(), created: "D:20261224120000Z".into(), modified: "D:20261224120000Z".into() };
            let shown = displayed_shape(Some(&frame(turns)), 3, &app);
            assert_eq!((shown.page, shown.endings[1], shown.width, shown.opacity), (3, shape.endings[1].name(), shape.width, shape.opacity), "{turns}");
            let again = if shown.kind == "line" {
                json!({ "kind": "line", "points": shown.points, "stroke": shown.stroke, "width": shown.width, "opacity": shown.opacity, "endings": shown.endings })
            } else {
                let rect = shown.rect.as_ref().unwrap();
                json!({ "kind": shown.kind, "rect": { "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height }, "stroke": shown.stroke, "width": shown.width, "opacity": shown.opacity })
            };
            let back = source_shape(&frame(turns), &input(again).unwrap()).unwrap();
            let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
            assert!(near(back.rect.left, shape.rect.left) && near(back.rect.bottom, shape.rect.bottom) && near(back.rect.right, shape.rect.right) && near(back.rect.top, shape.rect.top), "{turns}: {:?} {:?}", back.rect, shape.rect);
            assert!(back.points.iter().zip(&shape.points).all(|(a, b)| near(a.0, b.0) && near(a.1, b.1)), "{turns}");
        }
    }
    let shape = source_shape(&frame(0), &input(square()).unwrap()).unwrap();
    let app = AppShape { id: "00000000-0000-4000-8000-000000000002".into(), shape, created: "D:20261224120000Z".into(), modified: "D:20261224120000Z".into() };
    let unread = displayed_shape(None, 0, &app);
    assert!(unread.rect.is_none() && unread.points.is_empty());
}

/// P2-10 8c: an app shape that reaches past the shown page (a later crop) keeps its source geometry when only its
/// style changes; any other geometry is still refused off the page.
#[test]
fn an_app_shape_partly_off_the_page_can_be_restyled_but_not_moved_off_it() {
    let line = json!({ "kind": "line", "points": [[0.5, 0.5], [0.75, 0.25]], "stroke": [0, 0, 1], "width": 2, "opacity": 1 });
    for turns in 0..4 {
        for value in [square(), line.clone()] {
            let mut current = source_shape(&frame(turns), &input(value).unwrap()).unwrap();
            current.rect.left -= 700.0; current.rect.right -= 700.0;
            for point in &mut current.points { point.0 -= 700.0; }
            let app = AppShape { id: "00000000-0000-4000-8000-000000000003".into(), shape: current.clone(), created: "D:20261224120000Z".into(), modified: "D:20261224120000Z".into() };
            let shown = displayed_shape(Some(&frame(turns)), 0, &app);
            let listed = |width: u32, shift: f64| if shown.kind == "line" {
                let points: Vec<[f64; 2]> = shown.points.iter().map(|&[x, y]| [x + shift, y]).collect();
                json!({ "kind": "line", "points": points, "stroke": [1, 0, 0], "width": width, "opacity": 1 })
            } else {
                let rect = shown.rect.as_ref().unwrap();
                json!({ "kind": shown.kind, "rect": { "x": rect.x + shift, "y": rect.y, "width": rect.width, "height": rect.height }, "stroke": [1, 0, 0], "width": width, "opacity": 1 })
            };
            let same = input(listed(4, 0.0)).unwrap();
            assert!(source_shape(&frame(turns), &same).is_err(), "{turns}: the shape is off the page");
            let restyled = restyled_in_place(&frame(turns), &current, &same).unwrap().unwrap();
            assert_eq!((restyled.points.clone(), restyled.width, restyled.stroke.clone()), (current.points.clone(), 4.0, vec![1.0, 0.0, 0.0]), "{turns}");
            if current.points.is_empty() { assert_eq!(restyled.rect, current.rect, "{turns}"); }
            assert!(restyled_in_place(&frame(turns), &current, &input(listed(4, 0.01)).unwrap()).is_none(), "{turns}: moved geometry is mapped afresh");
        }
    }
}

/// Code review P3 on b2b3d84: a 1 pt nudge is a move on the largest pages, not a restyle in place.
#[test]
fn a_one_point_nudge_on_a_very_large_page_is_a_move() {
    let large = PageFrame::new(CropBox { left: 0.0, bottom: 0.0, right: 14_400.0, top: 14_400.0 }, 0).unwrap();
    let current = source_shape(&large, &input(square()).unwrap()).unwrap();
    let app = AppShape { id: "00000000-0000-4000-8000-000000000004".into(), shape: current.clone(), created: "D:20261225120000Z".into(), modified: "D:20261225120000Z".into() };
    let shown = displayed_shape(Some(&large), 0, &app);
    let rect = shown.rect.as_ref().unwrap();
    let sent = |shift: f64| input(json!({ "kind": "square", "rect": { "x": rect.x + shift, "y": rect.y, "width": rect.width, "height": rect.height }, "stroke": [1, 0, 0], "width": 2, "opacity": 1 })).unwrap();
    assert!(restyled_in_place(&large, &current, &sent(0.0)).is_some());
    assert!(restyled_in_place(&large, &current, &sent(1.0 / 14_400.0)).is_none());
}
