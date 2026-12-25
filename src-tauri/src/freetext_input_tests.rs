//! Tests for the text box commands' input (P2-8 wiring; SM7 W10, W11, W17, W20).
use super::*;
use serde_json::json;

fn frame(turns: i32) -> PageFrame { PageFrame::new(CropBox { left: 0.0, bottom: 0.0, right: 600.0, top: 800.0 }, turns).unwrap() }
fn input(value: serde_json::Value) -> Result<TextBoxInput, serde_json::Error> { serde_json::from_value(value) }
fn plain() -> serde_json::Value { json!({ "rect": { "x": 0.1, "y": 0.25, "width": 0.5, "height": 0.25 }, "text": "one\r\ntwo\rthree" }) }
fn set(key: &str, value: serde_json::Value) -> serde_json::Value { let mut input = plain(); input[key] = value; input }

#[test]
fn a_new_text_box_gets_the_ruled_defaults_and_reads_upright_on_a_turned_page() {
    for (turns, rotation, rect) in [
        (0, Rotation::R0, CropBox { left: 60.0, bottom: 400.0, right: 360.0, top: 600.0 }),
        (1, Rotation::R90, CropBox { left: 150.0, bottom: 80.0, right: 300.0, top: 480.0 }),
        (2, Rotation::R180, CropBox { left: 240.0, bottom: 200.0, right: 540.0, top: 400.0 }),
        (3, Rotation::R270, CropBox { left: 300.0, bottom: 320.0, right: 450.0, top: 720.0 }),
    ] {
        let freetext = source_text_box(&frame(turns), None, &input(plain()).unwrap()).unwrap();
        for (actual, expected) in [(freetext.rect.left, rect.left), (freetext.rect.bottom, rect.bottom), (freetext.rect.right, rect.right), (freetext.rect.top, rect.top)] { assert!((actual - expected).abs() < 0.01, "{turns}: {:?}", freetext.rect); }
        assert_eq!((freetext.text.as_str(), freetext.font, freetext.size, freetext.text_colour.as_slice(), freetext.fill.len(), freetext.border_width, freetext.opacity, freetext.align, freetext.rotation),
            ("one\ntwo\nthree", DaFont { font: StandardFont::Helvetica, alias: false }, 12.0, &[0.0f32; 3][..], 0, 0.0, 1.0, Align::Left, rotation));
    }
}

#[test]
fn text_box_input_is_typed_bounded_and_refuses_unknown_fields_and_names() {
    let parsed = input(json!({ "rect": { "x": 0.1, "y": 0.1, "width": 0.2, "height": 0.2 }, "text": "a", "font": "Times-BoldItalic", "size": 9, "textColour": [0.5], "fill": [1, 1, 0], "opacity": 0.5, "align": "centre", "rotation": 180 })).unwrap();
    let freetext = source_text_box(&frame(0), None, &parsed).unwrap();
    assert_eq!((freetext.font.font, freetext.size, freetext.text_colour, freetext.fill, freetext.opacity, freetext.align, freetext.rotation), (StandardFont::TimesBoldItalic, 9.0, vec![0.5], vec![1.0, 1.0, 0.0], 0.5, Align::Centre, Rotation::R180));
    for (label, bad) in [
        ("a border", set("borderWidth", json!(1))), ("an author", set("author", json!("x"))), ("a font", set("font", json!("Arial"))), ("Symbol", set("font", json!("Symbol"))), ("a font alias", set("font", json!("Helv"))),
        ("an alignment", set("align", json!("justify"))), ("four colour components", set("textColour", json!([0, 0, 0, 0]))), ("text that is not text", set("text", json!(5))), ("8 KiB and one byte", set("text", json!("a".repeat(8193)))),
    ] { assert!(input(bad).is_err(), "{label}"); }
    assert!(input(set("text", json!("a".repeat(8192)))).is_ok());
    for (label, bad) in [
        ("off the page", set("rect", json!({ "x": 0.8, "y": 0.1, "width": 0.5, "height": 0.1 }))), ("an empty rectangle", set("rect", json!({ "x": 0.8, "y": 0.1, "width": 0.0, "height": 0.1 }))), ("45 degrees", set("rotation", json!(45))),
        ("size 0", set("size", json!(0))), ("two colour components", set("fill", json!([0, 0]))), ("a colour over 1", set("textColour", json!([2]))), ("opacity over 1", set("opacity", json!(1.5))),
    ] { assert!(source_text_box(&frame(0), None, &input(bad).unwrap()).is_err(), "{label}"); }
}

#[test]
fn an_update_keeps_what_it_leaves_out_and_an_unmoved_rectangle_bit_for_bit() {
    let mut current = source_text_box(&frame(0), None, &input(plain()).unwrap()).unwrap();
    current.rect = CropBox { left: -20.03, bottom: 100.07, right: 150.01, top: 190.09 };
    current.font.font = StandardFont::Courier; current.size = 7.5; current.fill = vec![0.5]; current.align = Align::Right; current.rotation = Rotation::R90; current.opacity = 0.5;
    for turns in 0..4 {
        let listed = crate::shape_input::displayed_rect(&frame(turns), current.rect).unwrap();
        let same = input(json!({ "rect": { "x": listed.x, "y": listed.y, "width": listed.width, "height": listed.height }, "text": "new" })).unwrap();
        assert_eq!(source_text_box(&frame(turns), Some(&current), &same).unwrap(), FreeText { text: "new".into(), ..current.clone() }, "turns {turns}");
    }
    let cleared = source_text_box(&frame(0), Some(&current), &input(set("fill", json!([]))).unwrap()).unwrap();
    assert!(cleared.fill.is_empty() && cleared.rect.left > 0.0);
}

#[test]
fn an_edit_of_another_apps_box_takes_text_and_colours_only() {
    let edit = |value: serde_json::Value| serde_json::from_value::<TextBoxEditInput>(value);
    assert_eq!(edit(json!({ "text": "a\r\nb", "fill": [] })).unwrap().change().unwrap(), (FreeTextStyle { fill: Some(Vec::new()), text_colour: None }, Some("a\nb".into())));
    for bad in [json!({ "size": 12 }), json!({ "align": "left" }), json!({ "font": "Helvetica" }), json!({ "text": "a".repeat(8193) })] { assert!(edit(bad.clone()).is_err(), "{bad}"); }
    for bad in [json!({}), json!({ "textColour": [] }), json!({ "textColour": [2] }), json!({ "fill": [1, 0] }), json!({ "fill": [0, 0, -1] })] { assert!(edit(bad.clone()).unwrap().change().is_err(), "{bad}"); }
}

#[test]
fn the_listed_values_say_when_the_text_is_cut() {
    let mut freetext = source_text_box(&frame(0), None, &input(plain()).unwrap()).unwrap();
    let info = |freetext: &FreeText| displayed_text_box(Some(&frame(0)), 3, &AppTextBox { id: "x".into(), freetext: freetext.clone(), created: String::new(), modified: String::new() }).unwrap();
    let value = serde_json::to_value(info(&freetext)).unwrap();
    assert_eq!((&value["overflow"], &value["font"], &value["textColour"], &value["align"], &value["rotation"], &value["page"]), (&json!(false), &json!("Helvetica"), &json!([0.0, 0.0, 0.0]), &json!("left"), &json!(0), &json!(3)));
    freetext.rect.bottom = freetext.rect.top - 20.0;
    assert!(info(&freetext).values.overflow);
}
