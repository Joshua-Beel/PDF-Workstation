//! The pen tool's command input (SM3 P2-7b; SM7 ruling `sm7-ruling-annot-p2-7b-wiring.md`, B4 and B5): the bounded
//! stroke argument, the typed style, and the mapping from displayed page fractions to source-page points.
use crate::annotation_model::{ink_bounds, Ink, MAX_INK_COORDINATE, MAX_INK_POINTS, MAX_INK_STROKES, MAX_INK_WIDTH, MIN_APP_INK_WIDTH};
use crate::pdf_engine::PageFrame;
use serde::de::{DeserializeSeed, Error as _, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// The strokes of a new drawing as the frontend sends them: a list of strokes, each a list of `[x, y]` displayed
/// fractions of the shown page (x to the right, y down, each 0 to 1).
///
/// It deserialises through a bounded visitor (SM7 B5): past 1,024 strokes, or past 131,072 points counted across
/// all strokes, it errors at that element, before reading or allocating more. Nothing is preallocated from a size
/// hint.
#[derive(Debug, PartialEq)]
pub struct DrawingStrokes(pub Vec<Vec<(f64, f64)>>);

const TOO_MANY_STROKES: &str = "A drawing needs 1 through 1,024 strokes.";
const TOO_MANY_POINTS: &str = "A drawing is limited to 131,072 points.";

impl<'de> Deserialize<'de> for DrawingStrokes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StrokesVisitor;
        impl<'de> Visitor<'de> for StrokesVisitor {
            type Value = DrawingStrokes;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("at most 1,024 strokes of at most 131,072 points in all") }
            fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
                let mut strokes = Vec::new();
                let mut points = 0usize;
                loop {
                    if strokes.len() == MAX_INK_STROKES {
                        // One more element of any kind is refused before it is read: `Refuse` errors without
                        // touching the deserializer, so the reader stops at the element's first byte.
                        return match sequence.next_element_seed(Refuse(TOO_MANY_STROKES))? { None => Ok(DrawingStrokes(strokes)), Some(never) => match never {} };
                    }
                    match sequence.next_element_seed(StrokeSeed { points: &mut points })? { Some(stroke) => strokes.push(stroke), None => return Ok(DrawingStrokes(strokes)) }
                }
            }
        }
        deserializer.deserialize_seq(StrokesVisitor)
    }
}

/// A seed that refuses any element with its message, without reading it (code review P3 on commit 4).
struct Refuse(&'static str);
impl<'de> DeserializeSeed<'de> for Refuse {
    type Value = std::convert::Infallible;
    fn deserialize<D: Deserializer<'de>>(self, _: D) -> Result<Self::Value, D::Error> { Err(D::Error::custom(self.0)) }
}

/// One stroke, adding its points to the drawing's running count.
struct StrokeSeed<'a> { points: &'a mut usize }
impl<'de> DeserializeSeed<'de> for StrokeSeed<'_> {
    type Value = Vec<(f64, f64)>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> { deserializer.deserialize_seq(self) }
}
impl<'de> Visitor<'de> for StrokeSeed<'_> {
    type Value = Vec<(f64, f64)>;
    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result { formatter.write_str("a stroke of [x, y] points") }
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let mut stroke = Vec::new();
        loop {
            if *self.points == MAX_INK_POINTS {
                return match sequence.next_element_seed(Refuse(TOO_MANY_POINTS))? { None => Ok(stroke), Some(never) => match never {} };
            }
            match sequence.next_element::<(f64, f64)>()? { Some(point) => { stroke.push(point); *self.points += 1; } None => return Ok(stroke) }
        }
    }
}

/// The style of a new or restyled drawing (SM7 B4): an RGB colour, each component 0 to 1, a width of 0.1 to 100
/// points, an opacity above 0 up to 1. Unknown fields are refused.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DrawingStyleInput { pub color: [f32; 3], pub width: f32, pub opacity: f32 }

impl DrawingStyleInput {
    pub fn validate(&self) -> Result<(), String> {
        if self.color.iter().any(|value| !(0.0..=1.0).contains(value)) { return Err("The drawing colour is out of range.".into()); }
        if !(MIN_APP_INK_WIDTH..=MAX_INK_WIDTH).contains(&self.width) { return Err("The drawing width is out of range.".into()); }
        if !(self.opacity > 0.0 && self.opacity <= 1.0) { return Err("The drawing opacity is out of range.".into()); }
        Ok(())
    }
}

/// The source-page points of displayed strokes under `frame` (SM7 B4). Every point must be finite and on the page:
/// `PageFrame::displayed_point` clamps only a 1e-12 rounding margin and refuses anything else, so a point off the
/// page refuses the whole drawing; nothing is clipped. Each mapped point must be finite and within 1e7.
pub fn source_strokes(frame: &PageFrame, strokes: &DrawingStrokes) -> Result<Vec<Vec<(f32, f32)>>, String> {
    if strokes.0.is_empty() || strokes.0.len() > MAX_INK_STROKES { return Err(TOO_MANY_STROKES.into()); }
    strokes.0.iter().map(|stroke| {
        if stroke.is_empty() { return Err("A drawing stroke has no points.".to_owned()); }
        stroke.iter().map(|&(x, y)| {
            let (x, y) = frame.displayed_point(x, y).map_err(|_| "Every point of a drawing must be on the page.".to_owned())?;
            if [x, y].iter().all(|value| value.is_finite() && value.abs() <= MAX_INK_COORDINATE) { Ok((x, y)) } else { Err("The drawing is outside the range the app can map.".to_owned()) }
        }).collect()
    }).collect()
}

/// `ink` moved by the source-space delta `(dx, dy)` (SM7 B10). Every moved point, and the `/Rect` the writer will
/// derive from them (`ink_bounds`), must stay finite and within 1e7; otherwise the move is refused whole.
pub fn moved_ink(ink: &Ink, dx: f32, dy: f32) -> Result<Ink, String> {
    if !(dx.is_finite() && dy.is_finite()) { return Err("The move distance is invalid.".into()); }
    let in_range = |value: f32| value.is_finite() && value.abs() <= MAX_INK_COORDINATE;
    let strokes = ink.strokes.iter().map(|stroke| stroke.iter().map(|&(x, y)| {
        let moved = (x + dx, y + dy);
        if in_range(moved.0) && in_range(moved.1) { Ok(moved) } else { Err("The drawing would move outside the range the app can map.".to_owned()) }
    }).collect::<Result<Vec<_>, _>>()).collect::<Result<Vec<_>, _>>()?;
    let bounds = ink_bounds(&strokes, ink.width);
    if ![bounds.left, bounds.bottom, bounds.right, bounds.top].into_iter().all(in_range) { return Err("The drawing would move outside the range the app can map.".into()); }
    Ok(Ink { strokes, ..ink.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::CropBox;
    use std::io::Read;

    fn strokes(text: &str) -> Result<DrawingStrokes, serde_json::Error> { serde_json::from_str(text) }

    #[test]
    fn strokes_at_the_limits_parse_and_one_more_stroke_or_point_refuses() {
        assert_eq!(strokes("[[[0.5,0.25]],[[0,1],[1,0]]]").unwrap().0, vec![vec![(0.5, 0.25)], vec![(0.0, 1.0), (1.0, 0.0)]]);
        let many = |count: usize, each: usize| format!("[{}]", vec![format!("[{}]", vec!["[0.5,0.5]"; each].join(",")); count].join(","));
        assert_eq!(strokes(&many(MAX_INK_STROKES, 1)).unwrap().0.len(), MAX_INK_STROKES);
        assert!(strokes(&many(MAX_INK_STROKES + 1, 1)).unwrap_err().to_string().contains("1,024"));
        assert!(strokes(&format!("{},[]]", &many(MAX_INK_STROKES, 1)[..many(MAX_INK_STROKES, 1).len() - 1])).unwrap_err().to_string().contains("1,024"), "even an empty extra stroke");
        // 131,072 points in all pass, across strokes; one more refuses, whichever stroke carries it.
        assert_eq!(strokes(&many(128, 1_024)).unwrap().0.iter().map(Vec::len).sum::<usize>(), MAX_INK_POINTS);
        assert!(strokes(&format!("[{},[[0.5,0.5]]]", &many(128, 1_024)[1..many(128, 1_024).len() - 1])).unwrap_err().to_string().contains("131,072"));
        assert!(strokes(&many(2, MAX_INK_POINTS / 2 + 1)).unwrap_err().to_string().contains("131,072"), "points are counted across strokes");
        for bad in ["{}", "[[0.5,0.5]]", "[[[0.5]]]", "[[[0.5,0.5,0.5]]]", "[[\"x\"]]", "[[[null,0]]]"] { assert!(strokes(bad).is_err(), "{bad}"); }
    }

    /// SM7 optional P3: Tauri hands the command a parsed `serde_json::Value`, so the visitor's limits must hold
    /// through `from_value` too.
    #[test]
    fn the_limits_hold_through_a_parsed_value() {
        let value = |strokes: usize, each: usize| serde_json::Value::Array(vec![serde_json::Value::Array(vec![serde_json::json!([0.5, 0.25]); each]); strokes]);
        assert_eq!(serde_json::from_value::<DrawingStrokes>(value(MAX_INK_STROKES, 1)).unwrap().0.len(), MAX_INK_STROKES);
        assert!(serde_json::from_value::<DrawingStrokes>(value(MAX_INK_STROKES + 1, 1)).unwrap_err().to_string().contains("1,024"));
        assert_eq!(serde_json::from_value::<DrawingStrokes>(value(128, 1_024)).unwrap().0.iter().map(Vec::len).sum::<usize>(), MAX_INK_POINTS);
        assert!(serde_json::from_value::<DrawingStrokes>(value(2, MAX_INK_POINTS / 2 + 1)).unwrap_err().to_string().contains("131,072"));
        assert!(serde_json::from_value::<DrawingStrokes>(serde_json::json!([[[0.5, "x"]]])).is_err());
    }

    /// An endless JSON stroke list that counts the bytes it hands out.
    struct Endless { head: &'static [u8], item: &'static [u8], at: usize, read: std::rc::Rc<std::cell::Cell<usize>> }
    impl Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            for byte in buffer.iter_mut() {
                *byte = if self.at < self.head.len() { self.head[self.at] } else { self.item[(self.at - self.head.len()) % self.item.len()] };
                self.at += 1;
            }
            self.read.set(self.read.get() + buffer.len());
            Ok(buffer.len())
        }
    }

    /// SM7 B5: an over-long stroke list and too many points in all are refused at the first element past the limit,
    /// so the peak is bounded even when the input never ends.
    #[test]
    fn an_endless_stroke_list_or_point_list_stops_at_the_limit() {
        for (head, item, limit, message) in [(b"[".as_slice(), b"[[0.5,0.5]],".as_slice(), MAX_INK_STROKES, "1,024"), (b"[[", b"[0.5,0.5],", MAX_INK_POINTS, "131,072")] {
            let read = std::rc::Rc::new(std::cell::Cell::new(0));
            let error = serde_json::from_reader::<_, DrawingStrokes>(Endless { head, item, at: 0, read: read.clone() }).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert!(read.get() <= head.len() + (limit + 1) * item.len() + 64 * 1024, "read {} bytes", read.get());
        }
    }

    /// Code review P3 on commit 4: the element past either limit is refused before it is read, so even an endless
    /// string there does not keep the reader going.
    #[test]
    fn the_element_past_a_limit_is_refused_before_it_is_read() {
        let strokes_head = format!("[{},\"", vec!["[[0.5,0.5]]"; MAX_INK_STROKES].join(","));
        let points_head = format!("[[{},\"", vec!["[0.5,0.5]"; MAX_INK_POINTS].join(","));
        for (head, message) in [(strokes_head, "1,024"), (points_head, "131,072")] {
            let head: &'static [u8] = Box::leak(head.into_bytes().into_boxed_slice());
            let read = std::rc::Rc::new(std::cell::Cell::new(0));
            let error = serde_json::from_reader::<_, DrawingStrokes>(Endless { head, item: b"x", at: 0, read: read.clone() }).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert!(read.get() <= head.len() + 64 * 1024, "read {} bytes", read.get());
        }
    }

    #[test]
    fn style_refuses_unknown_fields_and_out_of_range_values() {
        let style = |text: &str| serde_json::from_str::<DrawingStyleInput>(text);
        let good = style(r#"{"color":[1,0,0.5],"width":0.1,"opacity":1}"#).unwrap(); good.validate().unwrap();
        assert!(style(r#"{"color":[1,0,0],"width":1,"opacity":1,"blend":"Multiply"}"#).is_err());
        assert!(style(r#"{"color":[1,0],"width":1,"opacity":1}"#).is_err());
        assert!(style(r#"{"color":[1,0,0],"width":1}"#).is_err());
        for (color, width, opacity) in [([1.5, 0.0, 0.0], 1.0, 1.0), ([-0.1, 0.0, 0.0], 1.0, 1.0), ([0.0; 3], 0.09, 1.0), ([0.0; 3], 100.5, 1.0), ([0.0; 3], 1.0, 0.0), ([0.0; 3], 1.0, 1.01), ([f32::NAN, 0.0, 0.0], 1.0, 1.0), ([0.0; 3], f32::NAN, 1.0), ([0.0; 3], 1.0, f32::NAN)] {
            assert!(DrawingStyleInput { color, width, opacity }.validate().is_err(), "{color:?} {width} {opacity}");
        }
        DrawingStyleInput { color: [0.0; 3], width: 100.0, opacity: f32::MIN_POSITIVE }.validate().unwrap();
    }

    /// SM7 B4: points map through the page's frame at every rotation; a point off the page (beyond the 1e-12
    /// rounding margin) or not finite refuses the whole drawing.
    #[test]
    fn displayed_points_map_through_the_frame_and_off_page_points_refuse_the_drawing() {
        let visible = CropBox { left: 10.0, bottom: 20.0, right: 210.0, top: 320.0 };
        let input = DrawingStrokes(vec![vec![(0.0, 0.0), (1.0, 1.0)], vec![(0.25, 0.5)]]);
        let expected = [vec![vec![(10.0, 320.0), (210.0, 20.0)], vec![(60.0, 170.0)]], vec![vec![(10.0, 20.0), (210.0, 320.0)], vec![(110.0, 95.0)]], vec![vec![(210.0, 20.0), (10.0, 320.0)], vec![(160.0, 170.0)]], vec![vec![(210.0, 320.0), (10.0, 20.0)], vec![(110.0, 245.0)]]];
        for (turns, expected) in expected.iter().enumerate() {
            let frame = PageFrame::new(visible, turns as i32).unwrap();
            assert_eq!(&source_strokes(&frame, &input).unwrap(), expected, "turns {turns}");
        }
        let frame = PageFrame::new(visible, 0).unwrap();
        assert_eq!(source_strokes(&frame, &DrawingStrokes(vec![vec![(-1e-13, 1.0 + 1e-13)]])).unwrap(), vec![vec![(10.0, 20.0)]], "a rounding margin is clamped");
        for point in [(-0.001, 0.5), (0.5, 1.001), (f64::NAN, 0.5), (0.5, f64::INFINITY), (2.0, 2.0)] {
            assert!(source_strokes(&frame, &DrawingStrokes(vec![vec![(0.5, 0.5), point]])).unwrap_err().contains("on the page"), "{point:?}");
        }
        assert!(source_strokes(&frame, &DrawingStrokes(Vec::new())).is_err());
        assert!(source_strokes(&frame, &DrawingStrokes(vec![vec![(0.5, 0.5)], Vec::new()])).is_err());
        let huge = PageFrame::new(CropBox { left: -3.0e38, bottom: -3.0e38, right: 3.0e38, top: 3.0e38 }, 0).unwrap();
        assert!(source_strokes(&huge, &DrawingStrokes(vec![vec![(0.0, 0.0)]])).unwrap_err().contains("range"), "a point past 1e7 refuses");
    }

    /// SM7 B10: a move keeps width, colour and opacity, shifts every point, and refuses whole when a point or the
    /// derived `/Rect` would pass 1e7, or the delta is not finite.
    #[test]
    fn moved_ink_shifts_every_point_and_refuses_past_the_coordinate_range() {
        let ink = Ink { strokes: vec![vec![(100.0, 100.0), (200.0, 150.0)], vec![(120.0, 130.0)]], width: 4.0, color: [0.1, 0.2, 0.3], opacity: 0.5 };
        let moved = moved_ink(&ink, 10.0, -20.0).unwrap();
        assert_eq!(moved.strokes, vec![vec![(110.0, 80.0), (210.0, 130.0)], vec![(130.0, 110.0)]]);
        assert_eq!((moved.width, moved.color, moved.opacity), (ink.width, ink.color, ink.opacity));
        assert!(moved_ink(&ink, 9_999_790.0, 0.0).is_ok());
        assert!(moved_ink(&ink, 9_999_900.0, 0.0).unwrap_err().contains("range"), "a point past 1e7");
        assert!(moved_ink(&ink, 9_999_799.0, 0.0).unwrap_err().contains("range"), "the point fits, its /Rect does not");
        assert!(moved_ink(&ink, 0.0, -10_000_200.0).is_err());
        for (dx, dy) in [(f32::NAN, 0.0), (0.0, f32::INFINITY)] { assert!(moved_ink(&ink, dx, dy).is_err()); }
    }
}
