//! What the read-only survey may offer for another app's shape (SM3 P2-10 slice 8a, SM7 wiring ruling S1 to S4 and
//! S6). For each listed Square, Circle, Line, Polygon or PolyLine it records the object it can be addressed by, its
//! typed `/Rect`, and whether a move and a style edit may be offered, each with a reason from a closed table.
//!
//! - S1: every reason is a fixed `ShapeReason` from this file. A strict-read message is matched against
//!   `STRICT_REASONS` by exact text; anything else becomes `UNREADABLE`, so no document bytes can reach a reason.
//! - S2: an offer needs an indirect `/Annots` entry naming a dictionary object (exact generation, no reference
//!   chain) with one of the five subtypes, not one of the app's own, and referenced exactly once across every page's
//!   `/Annots` (`ReferenceCounts`, built once per survey).
//! - S3: the strict reads of one survey convert at most `MAX_SURVEY_SHAPE_NUMBERS` array numbers in all, charged
//!   before each read from the lengths of the arrays it would read. Past that, the remaining shapes are not offered.
//! - S4: only the strict read and `style_refusal` look at the shape; no appearance stream is opened. In a tagged
//!   document `structure_guard::TagLinks` also reads the dictionaries the appearance reaches, never stream data.
//! - S6: nothing here authorizes an edit. A command takes an `AnnotationRef` as untrusted input and runs
//!   `addressable` (plus its own membership check on the page) and the strict read again on a fresh source.
//!
//! P2-7c slice 1 (SM7 ruling K6 and K7, Addendum 1) gives other apps' drawings (`/Ink`) the same block through
//! `ink_access`: S2 with `/Subtype /Ink`, `read_foreign_ink` as the strict read, `ink_style_refusal` as the style dry
//! run, reasons from `INK_REASONS`, and a separate budget of `MAX_SURVEY_INK_POINTS`. No appearance stream is read.
//!
//! Other apps' text boxes (`/FreeText`, SM7 FreeText wiring ruling W8 and W13) go through `text_box_access`: S2 with
//! `/Subtype /FreeText`, `read_foreign_freetext` as the strict read, reasons from `FREETEXT_REASONS`, and a separate
//! budget of `MAX_SURVEY_TEXT_BYTES`, charged before anything is decoded and again for every box that shares a value.
use crate::annotation_freetext_patch::{freetext_lock_refusal, freetext_read_cost, read_foreign_freetext, RICH_TEXT_COLOUR};
use crate::annotation_patch::{drawing_lock_refusal, ink_style_refusal, read_foreign_ink};
use crate::annotation_shape_patch::{annotation_flags, read_foreign_shape, shape_lock_refusal, style_refusal};
use crate::annotation_shapes::{LineEnding, ShapeKind};
use crate::annotations::{MAX_ENTRIES_PER_PAGE, MAX_ENTRIES_TOTAL};
use crate::editor::CropBox;
use crate::structure_guard::{TagLinks, TAGGED_LOOK, TAGGED_TEXT_BOX, UNCHECKED_LOOK, UNCHECKED_TEXT_BOX};
use lopdf::{Document, Object, ObjectId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Array numbers the strict reads of one survey may convert: 131,072 vertices' worth (SM7 S3).
pub const MAX_SURVEY_SHAPE_NUMBERS: usize = 2 * 131_072;

/// Points the strict reads of other apps' drawings in one survey may convert (SM7 K6, Addendum 1 of 2026-12-06):
/// about 3.4 times the largest total in one real work PDF (77,774), under the 2,097,152-point ceiling. A separate
/// budget from the shapes' one, charged in numbers (two per point). Raising it needs a new census and SM7.
pub const MAX_SURVEY_INK_POINTS: usize = 262_144;

/// Bytes of `/Contents`, `/RC` and `/DA` the strict reads of other apps' text boxes in one survey may decode (SM7
/// W13): a budget of its own, not shared with the shapes or the drawings.
pub const MAX_SURVEY_TEXT_BYTES: usize = 4 * 1024 * 1024;

/// A fixed reason: `code` for a plain-words mapping later, `text` as the strict read words it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ShapeReason { pub code: &'static str, pub text: &'static str }

const fn reason(code: &'static str, text: &'static str) -> ShapeReason { ShapeReason { code, text } }

pub const INLINE: ShapeReason = reason("inline", "This shape is written inside the page's annotation list, so the app cannot address it.");
pub const LISTED_MORE_THAN_ONCE: ShapeReason = reason("listed_more_than_once", "This shape is listed more than once in the document, so the app cannot edit it.");
pub const NOT_COUNTED: ShapeReason = reason("not_counted", "This document has too many annotations for the app to check this shape.");
pub const BUDGET: ShapeReason = reason("budget", "This document has too many shape values for the app to check this shape.");
pub const MISSING: ShapeReason = reason("missing", "This shape is not a plain annotation object in the document.");
pub const NOT_A_SHAPE: ShapeReason = reason("not_a_shape", "This annotation is not a rectangle, oval, line, polygon or polyline.");
pub const APP_OWNED: ShapeReason = reason("app_owned", "This annotation is one of the app's own.");
pub const NOT_ON_PAGE: ShapeReason = reason("not_on_page", "This shape is not on that page.");
pub const UNREADABLE: ShapeReason = reason("unreadable", "The app cannot read this shape's values.");
pub const DOCUMENT: ShapeReason = reason("document", "Shapes in this PDF cannot be edited, because the app cannot comment on it.");
pub const NOT_A_DRAWING: ShapeReason = reason("not_a_drawing", "This annotation is not a drawing (Ink).");

/// SM7 delete-after-reopen R4; the wording is Joshua's to change.
pub const HELD: ShapeReason = reason("held", "Another comment or part of this PDF refers to this shape, so it cannot be deleted here.");
pub const TEXT_BOX_HELD: ShapeReason = reason("text_box_held", "Another comment or part of this PDF refers to this text box, so it cannot be deleted here.");

pub const TEXT_BOX_INLINE: ShapeReason = reason("text_box_inline", "This text box is written inside the page's annotation list, so the app cannot address it.");
pub const TEXT_BOX_LISTED_MORE_THAN_ONCE: ShapeReason = reason("text_box_listed_more_than_once", "This text box is listed more than once in the document, so the app cannot edit it.");
pub const TEXT_BOX_NOT_COUNTED: ShapeReason = reason("text_box_not_counted", "This document has too many annotations for the app to check this text box.");
pub const TEXT_BOX_BUDGET: ShapeReason = reason("text_box_budget", "This document has too much text box text for the app to check this text box.");
pub const TEXT_BOX_MISSING: ShapeReason = reason("text_box_missing", "This text box is not a plain annotation object in the document.");
pub const NOT_A_TEXT_BOX: ShapeReason = reason("not_a_text_box", "This annotation is not a text box.");
pub const TEXT_BOX_NOT_ON_PAGE: ShapeReason = reason("text_box_not_on_page", "This text box is not on that page.");
pub const TEXT_BOX_UNREADABLE: ShapeReason = reason("text_box_unreadable", "The app cannot read this text box's values.");
const TEXT_BOX_TAGGED: ShapeReason = reason("text_box_tagged_look", TAGGED_TEXT_BOX);
const TEXT_BOX_TAGS_UNCHECKED: ShapeReason = reason("text_box_tagged_look_unchecked", UNCHECKED_TEXT_BOX);
pub const TEXT_BOX_DOCUMENT: ShapeReason = reason("text_box_document", "Text boxes in this PDF cannot be edited, because the app cannot comment on it.");

/// The survey's own reasons, for the closed-set test.
#[cfg(test)]
pub const SURVEY_REASONS: &[ShapeReason] = &[INLINE, LISTED_MORE_THAN_ONCE, NOT_COUNTED, BUDGET, MISSING, NOT_A_SHAPE, APP_OWNED, NOT_ON_PAGE, UNREADABLE, DOCUMENT, NOT_A_DRAWING, HELD, TEXT_BOX_HELD, TEXT_BOX_INLINE, TEXT_BOX_LISTED_MORE_THAN_ONCE, TEXT_BOX_NOT_COUNTED, TEXT_BOX_BUDGET, TEXT_BOX_MISSING, NOT_A_TEXT_BOX, TEXT_BOX_NOT_ON_PAGE, TEXT_BOX_UNREADABLE, TEXT_BOX_TAGGED, TEXT_BOX_TAGS_UNCHECKED, TEXT_BOX_DOCUMENT];

/// Every message `read_foreign_shape`, `style_refusal` and the move check can give, with a code. The formatted ones
/// are listed once per key of the constant lists they take their key from. A test reads `annotation_shape_patch.rs`
/// and fails if a message there is missing here.
pub const STRICT_REASONS: &[ShapeReason] = &[
    reason("subtype", "Only rectangles, ovals, lines, polygons and polylines can be patched here."),
    reason("not_a_number", "The shape has a non-number where a number belongs."),
    reason("array_unreadable", "The shape has an unreadable array."),
    reason("not_an_array", "The shape has a non-array where an array belongs."),
    reason("stroke_colour_range", "The shape has an out-of-range /C."),
    reason("interior_colour_range", "The shape has an out-of-range /IC."),
    reason("border_style_unreadable", "The shape has an unreadable border style."),
    reason("border_unreadable", "The shape has an unreadable /Border."),
    reason("border_malformed", "The shape has a malformed /Border."),
    reason("border_dash_malformed", "The shape has a malformed /Border dash."),
    reason("border_dashed_legacy", "This shape has a dashed legacy border, which the app cannot redraw."),
    reason("border_rounded", "This shape has rounded border corners, which the app cannot redraw."),
    reason("dash_malformed", "This shape's dash pattern is malformed, so the app cannot redraw it."),
    reason("dash_not_array", "This shape's dash pattern is not a plain array, so the app cannot redraw it."),
    reason("dash_range", "This shape's dash pattern is out of range, so the app cannot redraw it."),
    reason("border_style_unknown", "This shape has a beveled, inset, underlined or unknown border style, which the app cannot redraw."),
    reason("border_style_malformed", "This shape has a malformed border style."),
    reason("endings_not_line", "Only lines and polylines have line endings (/LE)."),
    reason("endings_not_array", "The shape's line endings (/LE) are not a plain array of two names."),
    reason("endings_unknown", "The shape's line endings (/LE) are not two known names."),
    reason("rect_missing", "The shape has no /Rect."),
    reason("rect_invalid", "The shape has an invalid /Rect."),
    reason("rect_empty", "The shape has an empty /Rect."),
    reason("line_missing", "The line has no /L."),
    reason("line_length", "The line's /L does not have exactly 4 numbers."),
    reason("vertices_missing", "The shape has no /Vertices."),
    reason("vertices_odd", "The shape's /Vertices has an odd count."),
    reason("vertices_count", "The shape has too few vertices, or more than 4,096."),
    reason("point_range", "The shape has a point outside the allowed range."),
    reason("inset_length", "The shape's /RD does not have exactly 4 numbers."),
    reason("inset_negative", "The shape has a negative /RD."),
    reason("inset_meet", "The shape's /RD insets meet."),
    reason("width_range", "The shape has an out-of-range /BS /W."),
    reason("opacity_range", "The shape has an out-of-range /CA."),
    reason("undrawn_be", "This shape uses /BE, which the app cannot redraw."),
    reason("undrawn_bm", "This shape uses /BM, which the app cannot redraw."),
    reason("undrawn_oc", "This shape uses /OC, which the app cannot redraw."),
    reason("undrawn_measure", "This shape uses /Measure, which the app cannot redraw."),
    reason("undrawn_path", "This shape uses /Path, which the app cannot redraw."),
    reason("leader_ll", "This line has a leader line or caption (/LL), which the app cannot redraw."),
    reason("leader_lle", "This line has a leader line or caption (/LLE), which the app cannot redraw."),
    reason("leader_llo", "This line has a leader line or caption (/LLO), which the app cannot redraw."),
    reason("caption_position", "This line has a leader line or caption (/CP), which the app cannot redraw."),
    reason("caption_offset", "This line has a leader line or caption (/CO), which the app cannot redraw."),
    reason("caption", "This line has a caption (/Cap), which the app cannot redraw."),
    reason("intent", "This shape has an intent (/IT) whose look the app cannot reproduce."),
    reason("rotated", "This shape is rotated (/Rotate), which the app cannot redraw."),
    reason("apple_preview", "This shape was made in Apple Preview; edit it there."),
    reason("opacity_split", "This shape has different stroke and fill opacity, which the app cannot redraw."),
    reason("path_move", "This shape uses /Path, which the app does not move."),
    reason("flags_unreadable", "This shape has unreadable flags (/F), so the app does not change it."),
    reason("read_only", "This shape is marked read-only, so the app does not change it."),
    reason("locked", "This shape is locked, so the app does not move or restyle it."),
    reason("locked_contents", "This shape has locked contents, so the app does not restyle it."),
    reason("tagged_look", TAGGED_LOOK),
    reason("tagged_look_unchecked", UNCHECKED_LOOK),
];

const PATH_MOVE: &str = "This shape uses /Path, which the app does not move.";

/// Every message the strict read of another app's drawing (`read_foreign_ink`, with `read_ink_list` and
/// `validate_strokes`), `ink_style_refusal`, the move check and the restyle command can give, with a code (SM7 K7).
/// A test reads `annotation_patch.rs` and those two functions in `annotation_model.rs` and fails if a message there
/// is missing here.
pub const INK_REASONS: &[ShapeReason] = &[
    reason("ink_subtype", "Only drawings (Ink annotations) can be patched here."),
    reason("ink_border_unreadable", "The drawing has an unreadable /Border."),
    reason("ink_border_malformed", "The drawing has a malformed /Border."),
    reason("ink_border_dash_malformed", "The drawing has a malformed /Border dash."),
    reason("ink_not_a_number", "The drawing has a non-number where a number belongs."),
    reason("ink_array_unreadable", "The drawing has an unreadable array."),
    reason("ink_not_an_array", "The drawing has a non-array where an array belongs."),
    reason("ink_border_style_unreadable", "The drawing has an unreadable border style."),
    reason("ink_rect_missing", "The drawing has no /Rect."),
    reason("ink_rect_invalid", "The drawing has an invalid /Rect."),
    reason("ink_rect_empty", "The drawing has an empty /Rect."),
    reason("ink_list_missing", "The drawing has no /InkList."),
    reason("ink_stroke_colour_range", "The drawing has an out-of-range /C."),
    reason("ink_width_range", "The drawing has an out-of-range /BS /W."),
    reason("ink_opacity_range", "The drawing has an out-of-range /CA."),
    reason("ink_list_unreadable", "The drawing has an unreadable stroke list."),
    reason("ink_list_not_an_array", "The drawing stroke list is not an array."),
    reason("ink_list_strokes", "A drawing needs 1 through 1,024 strokes."),
    reason("ink_list_points", "A drawing is limited to 131,072 points."),
    reason("ink_stroke_not_an_array", "A drawing stroke is not an array."),
    reason("ink_stroke_odd", "A drawing stroke has an odd or empty coordinate list."),
    reason("ink_stroke_not_a_number", "A drawing stroke has a non-number."),
    reason("ink_stroke_empty", "A drawing stroke has no points."),
    reason("ink_point_range", "A drawing has an invalid point."),
    reason("ink_path_move", "This drawing uses /Path, which the app does not move."),
    reason("ink_flags_unreadable", "This drawing has unreadable flags (/F), so the app does not change it."),
    reason("ink_read_only", "This drawing is marked read-only, so the app does not change it."),
    reason("ink_locked", "This drawing is locked, so the app does not move or restyle it."),
    reason("ink_locked_contents", "This drawing has locked contents, so the app does not restyle it."),
    reason("ink_undrawn_be", "This drawing uses /BE, which the app cannot redraw, so its colour and width stay as they are."),
    reason("ink_undrawn_path", "This drawing uses /Path, which the app cannot redraw, so its colour and width stay as they are."),
    reason("ink_undrawn_bm", "This drawing uses /BM, which the app cannot redraw, so its colour and width stay as they are."),
    reason("ink_undrawn_oc", "This drawing uses /OC, which the app cannot redraw, so its colour and width stay as they are."),
    reason("ink_border_dashed", "This drawing has a dashed border, which the app cannot redraw."),
    reason("ink_intent", "This drawing has an intent (/IT) whose look the app cannot reproduce, so its colour and width stay as they are."),
    reason("ink_border_style", "This drawing has a non-solid border style, which the app cannot redraw."),
    reason("ink_opacity_split", "This drawing has different stroke and fill opacity, which the app cannot redraw."),
    reason("ink_no_colour", "This drawing has no colour to redraw it with."),
    reason("ink_new_colour_range", "The new colour is out of range."),
    reason("ink_new_width_range", "The new width is out of range."),
    reason("ink_width_fit", "The wider stroke would not fit the drawing's rectangle, which this edit does not change."),
];

const INK_PATH_MOVE: &str = "This drawing uses /Path, which the app does not move.";

/// Every message the strict read of another app's text box (`read_foreign_freetext`, with the `/DA` parser and
/// `validate_freetext`) and its `/F` check can give, with a code (SM7 W13). A test reads both files and fails if a
/// message there is missing here.
pub const FREETEXT_REASONS: &[ShapeReason] = &[
    reason("text_box_subtype", "Only text boxes can be patched here."),
    reason("text_box_not_a_number", "The text box has a non-number where a number belongs."),
    reason("text_box_array_unreadable", "The text box has an unreadable array."),
    reason("text_box_not_an_array", "The text box has a non-array where an array belongs."),
    reason("text_box_rect_missing", "The text box has no /Rect."),
    reason("text_box_rect_invalid", "The text box has an invalid /Rect."),
    reason("text_box_rect_empty", "The text box has an empty /Rect."),
    reason("text_box_callout_malformed", "The text box's callout line (/CL) is malformed, so the app does not move it."),
    reason("text_box_rich_text", "This text box has rich text (/RC) that the app can't redraw without changing how it looks."),
    reason("text_box_rich_text_colour", "This text box has rich text (/RC), so only its fill colour can change; its text colour stays as it is."),
    reason("text_box_flags_unreadable", "This text box has unreadable flags (/F), so the app does not change it."),
    reason("text_box_read_only", "This text box is marked read-only, so the app does not change it."),
    reason("text_box_locked", "This text box is locked, so the app does not move or change it."),
    reason("text_box_locked_contents", "This text box has locked contents, so its text and colours stay as they are."),
    reason("text_box_apple_preview", "This text box was made in Apple Preview; edit it there."),
    reason("text_box_intent", "This text box is a callout, typewriter or other kind (/IT) that the app cannot redraw yet."),
    reason("text_box_callout", "This text box has a callout line, which the app cannot redraw yet."),
    reason("text_box_border_effect", "This text box has a border effect (/BE), which the app cannot redraw."),
    reason("text_box_blend_mode", "This text box has a blend mode (/BM), which the app cannot redraw."),
    reason("text_box_rotation_angle", "This text box is rotated by an angle the app cannot redraw."),
    reason("text_box_rotation_malformed", "This text box's rotation (/Rotate) is not a plain whole number, so the app cannot redraw it."),
    reason("text_box_appearance_missing", "This text box has no default appearance (/DA), so the app cannot redraw it."),
    reason("text_box_appearance_not_a_string", "This text box's default appearance (/DA) is not a string."),
    reason("text_box_appearance_unknown", "The text box's default appearance (/DA) is not one this app can redraw."),
    reason("text_box_text_size", "This text box's text size is automatic or out of range, so the app cannot redraw it."),
    reason("text_box_alignment_unknown", "This text box has an unknown alignment (/Q)."),
    reason("text_box_alignment_malformed", "This text box's alignment (/Q) is not a plain number."),
    reason("text_box_inset_length", "The text box's /RD does not have exactly 4 numbers."),
    reason("text_box_inset_range", "The text box's /RD is negative or takes more than half of it."),
    reason("text_box_fill_colour", "This text box's fill colour (/C) is not gray or RGB in range, so the app cannot redraw it."),
    reason("text_box_opacity_range", "The text box has an out-of-range /CA."),
    reason("text_box_opacity_split", "This text box has different stroke and fill opacity, which the app cannot redraw."),
    reason("text_box_border_visible", "This text box has a visible border, whose colour has no standard key, so the app cannot redraw it."),
    reason("text_box_font_redefined", "This text box's font is redefined in the form's resources (/DR), so the app cannot be sure how it looks."),
    reason("text_box_catalog", "The PDF catalog is unreadable."),
    reason("text_box_border_style_unreadable", "The text box has an unreadable border style."),
    reason("text_box_border_style", "This text box has a dashed or other non-solid border, which the app cannot redraw."),
    reason("text_box_border_unreadable", "The text box has an unreadable /Border."),
    reason("text_box_border_malformed", "The text box has a malformed /Border."),
    reason("text_box_border_dashed_legacy", "This text box has a dashed legacy border, which the app cannot redraw."),
    reason("text_box_border_rounded", "This text box has rounded border corners, which the app cannot redraw."),
    reason("text_box_text_unreadable", "This text box's text (/Contents) is not readable text, so the app cannot redraw it."),
    reason("text_box_text_length", "This text box holds more than 8 KiB of text, which the app does not redraw."),
    reason("text_box_characters", "A text box holds at most 4,096 characters."),
    reason("text_box_lines", "A text box holds at most 256 lines."),
    reason("text_box_control_characters", "Text boxes can't hold control characters such as tabs."),
    reason("text_box_other_script", "This text box can't hold characters outside Western European text yet."),
    reason("text_box_rectangle", "The text box has an invalid rectangle."),
    reason("text_box_inset_invalid", "The text box has an invalid /RD."),
    reason("text_box_inset_half", "The text box's /RD insets take more than half of its rectangle."),
    reason("text_box_symbol_font", "Symbol and ZapfDingbats text boxes can't be redrawn."),
    reason("text_box_text_size_range", "The text size must be 4 through 144 points."),
    reason("text_box_colour_range", "The text box colour is out of range."),
    reason("text_box_border_width_range", "The border width is out of range."),
    reason("text_box_box_opacity_range", "The text box opacity is out of range."),
];

/// The fixed reason for a strict-read message about a text box: the table entry with exactly that text, else
/// `TEXT_BOX_UNREADABLE`.
pub fn text_box_reason_for(message: &str) -> ShapeReason { FREETEXT_REASONS.iter().find(|known| known.text == message).copied().unwrap_or(TEXT_BOX_UNREADABLE) }

/// The fixed reason for a strict-read or style message: the table entry with exactly that text, else `UNREADABLE`.
pub fn reason_for(message: &str) -> ShapeReason { STRICT_REASONS.iter().chain(INK_REASONS).find(|known| known.text == message).copied().unwrap_or(UNREADABLE) }

/// An annotation object as the frontend names it. Untrusted when it comes back (S6): a command resolves it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationRef { pub number: u32, pub generation: u16 }
impl AnnotationRef {
    pub fn object_id(self) -> ObjectId { (self.number, self.generation) }
}
impl From<ObjectId> for AnnotationRef { fn from((number, generation): ObjectId) -> Self { Self { number, generation } } }

/// Whether one kind of edit may be offered, and why not.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Access { pub allowed: bool, pub reason: Option<ShapeReason> }
impl Access {
    const ALLOWED: Self = Self { allowed: true, reason: None };
    fn refused(reason: ShapeReason) -> Self { Self { allowed: false, reason: Some(reason) } }
}

/// What the survey found for one listed shape. `rect` is the typed, normalised `/Rect` in source space, present when
/// the strict read passed. `held`: the shape is in the app's own form, but something else in the file refers to it, so
/// the app does not delete it (SM7 delete-after-reopen R4). The session sets it.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeAccess { pub object: Option<AnnotationRef>, pub rect: Option<CropBox>, pub moving: Access, pub styling: Access, pub unseen: bool, pub line: Option<[(f32, f32); 2]>, pub arrow: bool, pub held: bool }
impl ShapeAccess {
    fn refused(object: Option<AnnotationRef>, reason: ShapeReason) -> Self { Self { object, rect: None, moving: Access::refused(reason), styling: Access::refused(reason), unseen: false, line: None, arrow: false, held: false } }
    /// Refuses both kinds of edit with `reason` (a document-level refusal the survey itself does not see).
    pub fn refuse_all(&mut self, reason: ShapeReason) { self.moving = Access::refused(reason); self.styling = Access::refused(reason); }
}

/// What the annotation list sends for a shape: its object, its rectangle as fractions of the displayed page (`None`
/// where it is not visible, or when nothing is offered), and the two offers.
#[derive(Clone, Debug, Serialize)]
pub struct ShapeView { pub object: Option<AnnotationRef>, pub rect: Option<crate::annotation_model::DisplayRect>, #[serde(rename = "move")] pub moving: Access, #[serde(rename = "style")] pub styling: Access, #[serde(skip_serializing_if = "std::ops::Not::not")] pub unseen: bool,
    /// A line's two ends as fractions of the displayed page, set with `rect`, so that it is picked along itself.
    #[serde(skip_serializing_if = "Option::is_none")] pub line: Option<[[f64; 2]; 2]>,
    /// A line with a head at either end.
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub arrow: bool,
    /// Why a shape in the app's own form cannot be deleted.
    #[serde(skip_serializing_if = "Option::is_none")] pub held: Option<ShapeReason> }

/// The list form of `access`, without its displayed rectangle, and the source `/Rect` to display when something is
/// offered. `refused` is a document-level refusal the survey does not see (commenting refused), which refuses both
/// offers.
fn view_without_rect(access: &ShapeAccess, refused: Option<ShapeReason>) -> (ShapeView, Option<CropBox>) {
    let mut access = access.clone();
    if let Some(reason) = refused { access.refuse_all(reason); }
    let offered = access.moving.allowed || access.styling.allowed;
    (ShapeView { object: access.object, rect: None, moving: access.moving, styling: access.styling, unseen: access.unseen, line: None, arrow: access.arrow, held: (access.held && refused.is_none()).then_some(HELD) }, access.rect.filter(|_| offered))
}

/// The list form of one page's entries (`None` where an entry is not a shape). `display` maps every offered shape's
/// source `/Rect` to the displayed page in one call, so a page is loaded once however many shapes it lists, and it
/// is not called when nothing is offered. If it fails, or answers with the wrong count, the page's shapes are listed
/// with no rectangle rather than failing the list.
pub fn page_shape_views<'a>(accesses: impl IntoIterator<Item = Option<&'a ShapeAccess>>, refused: Option<ShapeReason>, display: impl FnOnce(&[CropBox]) -> Result<Vec<Option<crate::annotation_model::DisplayRect>>, String>) -> Vec<Option<ShapeView>> {
    let mut wanted = Vec::new();
    let mut views = accesses.into_iter().enumerate().map(|(index, access)| access.map(|access| {
        let (view, rect) = view_without_rect(access, refused);
        if let Some(rect) = rect { wanted.push((index, rect)); }
        view
    })).collect::<Vec<_>>();
    if wanted.is_empty() { return views; }
    let rects = wanted.iter().map(|(_, rect)| *rect).collect::<Vec<_>>();
    let Ok(shown) = display(&rects) else { return views };
    if shown.len() != wanted.len() { return views; }
    for ((index, _), rect) in wanted.into_iter().zip(shown) {
        if let Some(view) = views[index].as_mut() { view.rect = rect; }
    }
    views
}

/// How often each object is referenced from every page's `/Annots` (S2), counted once per document within the
/// survey's entry limits. An indirect `/Annots` array that two pages share is walked once and marked shared, so each
/// of its entries counts as referenced more than once. Past the entry limits the counts are incomplete and nothing is
/// offered. It also holds the links between the document's tags and the shapes' looks, which are worked out once per
/// document too.
#[derive(Debug, Default)]
pub struct ReferenceCounts { counts: HashMap<ObjectId, u32>, member_of: HashMap<ObjectId, ObjectId>, shared_arrays: HashSet<ObjectId>, complete: bool, tags: TagLinks }

impl ReferenceCounts {
    pub fn of(document: &Document) -> Self {
        let mut result = Self { complete: true, tags: TagLinks::of(document), ..Self::default() };
        let mut seen_arrays = HashSet::new();
        let mut examined = 0usize;
        for page_id in document.get_pages().into_values() {
            let Ok(page) = document.get_dictionary(page_id) else { continue };
            let (array, entries) = match page.get(b"Annots") {
                Ok(Object::Reference(id)) => {
                    if !seen_arrays.insert(*id) { result.shared_arrays.insert(*id); continue; }
                    (Some(*id), document.get_object(*id).ok().and_then(|value| value.as_array().ok()))
                }
                Ok(other) => (None, other.as_array().ok()),
                Err(_) => continue,
            };
            let Some(entries) = entries else { continue };
            if entries.len() > MAX_ENTRIES_PER_PAGE || entries.len() > MAX_ENTRIES_TOTAL - examined { result.complete = false; break; }
            examined += entries.len();
            for entry in entries {
                let Object::Reference(id) = entry else { continue };
                let count = result.counts.entry(*id).or_insert(0);
                *count = count.saturating_add(1);
                if let Some(array) = array { result.member_of.entry(*id).or_insert(array); }
            }
        }
        result
    }

    /// Why a restyle may not replace the look of `annotation` in this tagged document (SM7 tagged ruling, condition 7).
    pub(crate) fn look_refusal(&self, document: &Document, annotation: &lopdf::Dictionary) -> Option<&'static str> { self.tags.restyle_refusal(document, annotation) }

    /// The same for new text or colours of a text box.
    pub(crate) fn redraw_refusal(&self, document: &Document, text_box: &lopdf::Dictionary) -> Option<&'static str> { self.tags.redraw_refusal(document, text_box) }

    /// `Ok` when `id` is referenced exactly once from one page's `/Annots` in the whole document.
    pub fn once(&self, id: ObjectId) -> Result<(), ShapeReason> {
        if !self.complete { return Err(NOT_COUNTED); }
        let shared = self.member_of.get(&id).is_some_and(|array| self.shared_arrays.contains(array));
        match self.counts.get(&id) { None => Err(NOT_ON_PAGE), Some(1) if !shared => Ok(()), Some(_) => Err(LISTED_MORE_THAN_ONCE) }
    }
}

/// S2 for one object, apart from which page it is on: a dictionary object at exactly `id` (no reference chain),
/// one of the five shape subtypes, not one of the app's own, referenced exactly once.
pub fn addressable(document: &Document, counts: &ReferenceCounts, id: ObjectId, app_owned: &HashSet<ObjectId>) -> Result<(), ShapeReason> {
    addressable_as(document, counts, id, app_owned, |subtype| ShapeKind::from_subtype(subtype).is_some(), NOT_A_SHAPE)
}

/// S2 for another app's drawing (SM7 K7): as `addressable`, with `/Subtype /Ink` in place of the shape subtypes.
pub fn addressable_ink(document: &Document, counts: &ReferenceCounts, id: ObjectId, app_owned: &HashSet<ObjectId>) -> Result<(), ShapeReason> {
    addressable_as(document, counts, id, app_owned, |subtype| subtype == b"Ink", NOT_A_DRAWING)
}

/// S2 for another app's text box: as `addressable`, with `/Subtype /FreeText` and text box wording.
pub fn addressable_text_box(document: &Document, counts: &ReferenceCounts, id: ObjectId, app_owned: &HashSet<ObjectId>) -> Result<(), ShapeReason> {
    addressable_as(document, counts, id, app_owned, |subtype| subtype == b"FreeText", NOT_A_TEXT_BOX).map_err(|reason| match reason {
        LISTED_MORE_THAN_ONCE => TEXT_BOX_LISTED_MORE_THAN_ONCE,
        NOT_COUNTED => TEXT_BOX_NOT_COUNTED,
        MISSING => TEXT_BOX_MISSING,
        NOT_ON_PAGE => TEXT_BOX_NOT_ON_PAGE,
        other => other,
    })
}

fn addressable_as(document: &Document, counts: &ReferenceCounts, id: ObjectId, app_owned: &HashSet<ObjectId>, kind: impl Fn(&[u8]) -> bool, other: ShapeReason) -> Result<(), ShapeReason> {
    if app_owned.contains(&id) { return Err(APP_OWNED); }
    let Some(Object::Dictionary(annotation)) = document.objects.get(&id) else { return Err(MISSING) };
    if !annotation.get(b"Subtype").ok().and_then(|value| value.as_name().ok()).is_some_and(kind) { return Err(other); }
    counts.once(id)
}

/// The survey's read budget (S3).
#[derive(Debug)]
pub struct ReadBudget { remaining: usize, exhausted: bool }
impl Default for ReadBudget { fn default() -> Self { Self { remaining: MAX_SURVEY_SHAPE_NUMBERS, exhausted: false } } }
impl ReadBudget {
    /// The separate budget for other apps' drawings (K6): `MAX_SURVEY_INK_POINTS` points, as numbers.
    pub fn ink() -> Self { Self { remaining: 2 * MAX_SURVEY_INK_POINTS, exhausted: false } }
    /// The separate budget for other apps' text boxes (W13): `MAX_SURVEY_TEXT_BYTES` bytes.
    pub fn text() -> Self { Self { remaining: MAX_SURVEY_TEXT_BYTES, exhausted: false } }
    #[cfg(test)]
    pub fn with(remaining: usize) -> Self { Self { remaining, exhausted: false } }
    /// Takes `cost` from the budget, or spends it for good: once one read does not fit, no later one is made.
    fn take(&mut self, cost: usize) -> bool {
        if self.exhausted || cost > self.remaining { self.exhausted = true; return false; }
        self.remaining -= cost;
        true
    }
}

/// The numbers the strict read of `annotation` could convert: the lengths of every array it reads (`/Rect`, `/L`,
/// `/Vertices`, `/RD`, `/C`, `/IC`, `/LE`, `/Border`, and `/BS /D`), each found in constant time.
fn read_cost(document: &Document, annotation: &lopdf::Dictionary) -> usize {
    let length = |value: &Object| document.dereference(value).ok().and_then(|(_, value)| value.as_array().ok()).map_or(0, Vec::len);
    let arrays = [b"Rect".as_slice(), b"L", b"Vertices", b"RD", b"C", b"IC", b"LE", b"Border"].iter().filter_map(|key| annotation.get(key).ok()).map(length).fold(0usize, usize::saturating_add);
    let dash = annotation.get(b"BS").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok()).and_then(|style| style.get(b"D").ok()).and_then(|value| value.as_array().ok()).map_or(0, Vec::len);
    arrays.saturating_add(dash)
}

/// The numbers the strict read of a drawing could convert (K6): the length of `/InkList`, of each of its strokes,
/// and of `/Rect`, `/C`, `/Border` and `/BS /D`, each found in constant time, shared arrays counted on every read.
/// More than 1,024 strokes is refused before the strokes are walked, so working out the charge is bounded too.
fn ink_read_cost(document: &Document, annotation: &lopdf::Dictionary) -> Result<usize, &'static str> {
    fn array<'a>(document: &'a Document, value: &'a Object) -> Option<&'a Vec<Object>> { document.dereference(value).ok().and_then(|(_, value)| value.as_array().ok()) }
    let length = |value: &Object| array(document, value).map_or(0, Vec::len);
    let list = annotation.get(b"InkList").ok().and_then(|value| array(document, value)).map_or(&[][..], Vec::as_slice);
    if list.len() > crate::annotation_model::MAX_INK_STROKES { return Err("A drawing needs 1 through 1,024 strokes."); }
    let strokes = list.iter().map(length).fold(list.len(), usize::saturating_add);
    let arrays = [b"Rect".as_slice(), b"C", b"Border"].iter().filter_map(|key| annotation.get(key).ok()).map(length).fold(0usize, usize::saturating_add);
    let dash = annotation.get(b"BS").ok().and_then(|value| document.dereference(value).ok()).and_then(|(_, value)| value.as_dict().ok()).and_then(|style| style.get(b"D").ok()).and_then(|value| value.as_array().ok()).map_or(0, Vec::len);
    Ok(strokes.saturating_add(arrays).saturating_add(dash))
}

/// What may be offered for another app's drawing behind `entry` (an `/Annots` entry), with `budget` the survey's
/// Ink budget (K6, K7). A move needs the strict read and no `/Path`; a colour or width edit needs the strict read and
/// `ink_style_refusal`. Whether a wider stroke fits is left to the command, which refuses it with a fixed reason.
pub fn ink_access(document: &Document, entry: &Object, counts: &ReferenceCounts, app_owned: &HashSet<ObjectId>, budget: &mut ReadBudget) -> ShapeAccess {
    let Object::Reference(id) = entry else { return ShapeAccess::refused(None, INLINE) };
    let object = Some(AnnotationRef::from(*id));
    if let Err(reason) = addressable_ink(document, counts, *id, app_owned) { return ShapeAccess::refused(object, reason); }
    let Some(Object::Dictionary(annotation)) = document.objects.get(id) else { return ShapeAccess::refused(object, MISSING) };
    let cost = match ink_read_cost(document, annotation) { Ok(cost) => cost, Err(message) => return ShapeAccess::refused(object, reason_for(message)) };
    if !budget.take(cost) { return ShapeAccess::refused(object, BUDGET); }
    let ink = match read_foreign_ink(document, annotation) { Ok(ink) => ink, Err(message) => return ShapeAccess::refused(object, reason_for(&message)) };
    let moving = match drawing_lock_refusal(document, annotation, false) { Some(message) => Access::refused(reason_for(message)), None if annotation.has(b"Path") => Access::refused(reason_for(INK_PATH_MOVE)), None => Access::ALLOWED };
    let styling = match drawing_lock_refusal(document, annotation, true).map_or_else(|| ink_style_refusal(document, annotation, &ink).map(|_| ()), Err) { Ok(()) => Access::ALLOWED, Err(message) => Access::refused(reason_for(message)) };
    ShapeAccess { object, rect: Some(ink.rect), moving, styling, unseen: unseen(document, annotation), line: None, arrow: false, held: false }
}

/// What may be offered for another app's text box: `base` holds its object, `/Rect` and move, with `styling` the
/// fill and text edit, refused too when tags depend on the box's look; `text_colour` is separate, because a box with rich
/// text keeps its text colour.
#[derive(Clone, Debug, PartialEq)]
pub struct TextBoxAccess { pub base: ShapeAccess, pub text_colour: Access }
impl TextBoxAccess {
    fn refused(object: Option<AnnotationRef>, reason: ShapeReason) -> Self { Self { base: ShapeAccess::refused(object, reason), text_colour: Access::refused(reason) } }
}

/// What the annotation list sends for another app's text box: its object, its displayed rectangle (`None` where it is
/// not visible, or when nothing is offered), and whether it can be moved, have its text and fill changed, and have its
/// text colour changed. `held` says why one in the app's own form cannot be deleted, as for a shape.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextBoxView { pub object: Option<AnnotationRef>, pub rect: Option<crate::annotation_model::DisplayRect>, #[serde(rename = "move")] pub moving: Access, #[serde(rename = "edit")] pub editing: Access, pub text_colour: Access, #[serde(skip_serializing_if = "std::ops::Not::not")] pub unseen: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub held: Option<ShapeReason> }

/// The list form of one page's text boxes, as `page_shape_views` for shapes.
pub fn page_text_box_views<'a>(accesses: impl IntoIterator<Item = Option<&'a TextBoxAccess>>, refused: Option<ShapeReason>, display: impl FnOnce(&[CropBox]) -> Result<Vec<Option<crate::annotation_model::DisplayRect>>, String>) -> Vec<Option<TextBoxView>> {
    let accesses = accesses.into_iter().collect::<Vec<_>>();
    let views = page_shape_views(accesses.iter().map(|access| access.map(|access| &access.base)), refused, display);
    views.into_iter().zip(accesses).map(|(view, access)| view.zip(access).map(|(view, access)| TextBoxView {
        object: view.object, rect: view.rect, moving: view.moving, editing: view.styling, text_colour: refused.map_or(access.text_colour, Access::refused), unseen: view.unseen, held: view.held.map(|_| TEXT_BOX_HELD),
    })).collect()
}

/// What may be offered for another app's text box behind `entry` (an `/Annots` entry), with `budget` the survey's text
/// budget (W13). A move needs the strict read; a text or colour edit also needs a box the app can redraw. `/F` decides
/// both (W8).
pub fn text_box_access(document: &Document, entry: &Object, counts: &ReferenceCounts, app_owned: &HashSet<ObjectId>, budget: &mut ReadBudget) -> TextBoxAccess {
    let Object::Reference(id) = entry else { return TextBoxAccess::refused(None, TEXT_BOX_INLINE) };
    let object = Some(AnnotationRef::from(*id));
    if let Err(reason) = addressable_text_box(document, counts, *id, app_owned) { return TextBoxAccess::refused(object, reason); }
    let Some(Object::Dictionary(annotation)) = document.objects.get(id) else { return TextBoxAccess::refused(object, TEXT_BOX_MISSING) };
    if !budget.take(freetext_read_cost(document, annotation)) { return TextBoxAccess::refused(object, TEXT_BOX_BUDGET); }
    let foreign = match read_foreign_freetext(document, annotation) { Ok(foreign) => foreign, Err(message) => return TextBoxAccess::refused(object, text_box_reason_for(&message)) };
    let access = |refusal: Option<&str>| refusal.map_or(Access::ALLOWED, |message| Access::refused(text_box_reason_for(message)));
    let moving = access(freetext_lock_refusal(document, annotation, false));
    let mut styling = access(freetext_lock_refusal(document, annotation, true).or(foreign.edit.as_ref().err().map(String::as_str)));
    if styling.allowed { if let Some(message) = counts.redraw_refusal(document, annotation) { styling = Access::refused(if message == TAGGED_TEXT_BOX { TEXT_BOX_TAGGED } else { TEXT_BOX_TAGS_UNCHECKED }); } }
    let text_colour = if styling.allowed && foreign.rich_text { access(Some(RICH_TEXT_COLOUR)) } else { styling };
    TextBoxAccess { base: ShapeAccess { object, rect: Some(foreign.rect), moving, styling, unseen: unseen(document, annotation), line: None, arrow: false, held: false }, text_colour }
}

/// What may be offered for the listed shape behind `entry` (an `/Annots` entry). `app_owned` are the app's own
/// annotation objects.
pub fn shape_access(document: &Document, entry: &Object, counts: &ReferenceCounts, app_owned: &HashSet<ObjectId>, budget: &mut ReadBudget) -> ShapeAccess {
    let Object::Reference(id) = entry else { return ShapeAccess::refused(None, INLINE) };
    let object = Some(AnnotationRef::from(*id));
    if let Err(reason) = addressable(document, counts, *id, app_owned) { return ShapeAccess::refused(object, reason); }
    let Some(Object::Dictionary(annotation)) = document.objects.get(id) else { return ShapeAccess::refused(object, MISSING) };
    if !budget.take(read_cost(document, annotation)) { return ShapeAccess::refused(object, BUDGET); }
    let foreign = match read_foreign_shape(document, annotation) { Ok(foreign) => foreign, Err(message) => return ShapeAccess::refused(object, reason_for(&message)) };
    let moving = match shape_lock_refusal(document, annotation, false) { Some(message) => Access::refused(reason_for(message)), None if annotation.has(b"Path") => Access::refused(reason_for(PATH_MOVE)), None => Access::ALLOWED };
    let styling = match shape_lock_refusal(document, annotation, true) {
        Some(message) => Access::refused(reason_for(message)),
        None => match style_refusal(document, annotation, &foreign) { Ok(None) => counts.look_refusal(document, annotation).map_or(Access::ALLOWED, |message| Access::refused(reason_for(message))), Ok(Some(message)) | Err(message) => Access::refused(reason_for(&message)) },
    };
    let line = match (foreign.shape.kind, foreign.shape.points.as_slice()) { (ShapeKind::Line, &[from, to]) => Some([from, to]), _ => None };
    let arrow = line.is_some() && foreign.shape.endings != [LineEnding::None; 2];
    ShapeAccess { object, rect: Some(foreign.shape.rect), moving, styling, unseen: unseen(document, annotation), line, arrow, held: false }
}

/// Hidden (2) or NoView (32): the page does not show it, so it gets no on-page target (SM7 N1 on 7e71faa).
fn unseen(document: &Document, annotation: &lopdf::Dictionary) -> bool { annotation_flags(document, annotation).is_some_and(|flags| flags & (2 | 32) != 0) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation_freetext_patch::tests::foreign_freetext;
    use crate::annotation_patch::tests::foreign_ink;
    use crate::annotation_patch::{move_foreign_ink, restyle_foreign_ink};
    use crate::annotation_shape_patch::tests::foreign_shape;
    use crate::annotations::survey;
    use lopdf::{dictionary, Dictionary};

    const KINDS: [ShapeKind; 5] = [ShapeKind::Square, ShapeKind::Circle, ShapeKind::Line, ShapeKind::Polygon, ShapeKind::PolyLine];

    fn shapes(document: &Document) -> Vec<ShapeAccess> {
        survey(document, &HashSet::new()).pages.into_iter().flatten().filter_map(|entry| entry.shape).collect()
    }

    fn only(document: &Document) -> ShapeAccess {
        let mut found = shapes(document);
        assert_eq!(found.len(), 1, "{found:?}");
        found.remove(0)
    }

    fn closed(access: &ShapeAccess) -> bool {
        [access.moving.reason, access.styling.reason].into_iter().flatten().all(|reason| STRICT_REASONS.contains(&reason) || INK_REASONS.contains(&reason) || SURVEY_REASONS.contains(&reason))
    }

    #[test]
    fn a_plain_foreign_shape_of_each_kind_is_offered_for_both_edits_with_its_object_and_rect() {
        for kind in KINDS {
            let (document, id, _) = foreign_shape(kind, |_| {});
            let access = only(&document);
            assert_eq!(access.object, Some(AnnotationRef::from(id)), "{kind:?}");
            assert_eq!(access.rect, Some(CropBox { left: 100.0, bottom: 500.0, right: 200.0, top: 560.0 }));
            assert_eq!((access.moving, access.styling), (Access::ALLOWED, Access::ALLOWED), "{kind:?}");
        }
        let (document, _, _) = foreign_shape(ShapeKind::Square, |_| {});
        let listed = survey(&document, &HashSet::new());
        assert!(listed.pages[0].iter().all(|entry| entry.shape.is_some()), "a shape always carries its access");
    }

    /// SM7 S1: the P2-10 hostile cases, each run through the survey, give only reasons from the closed table, and
    /// each refusal names its own entry rather than the generic one.
    #[test]
    fn every_hostile_shape_gets_a_reason_from_the_closed_table() {
        type Extra = Box<dyn Fn(&mut Dictionary)>;
        let set = |key: &'static str, value: Object| -> Extra { Box::new(move |shape: &mut Dictionary| shape.set(key, value.clone())) };
        let names = |values: &[&str]| Object::Array(values.iter().map(|name| Object::Name(name.as_bytes().to_vec())).collect());
        let cases: Vec<(&str, ShapeKind, Extra, bool, bool)> = vec![
            ("NaN in /L", ShapeKind::Line, set("L", vec![Object::Real(f32::NAN), 510.into(), 190.into(), 550.into()].into()), false, false),
            ("/L with 3 numbers", ShapeKind::Line, set("L", vec![110.into(), 510.into(), 190.into()].into()), false, false),
            ("/L with a string", ShapeKind::Line, set("L", vec![110.into(), 510.into(), 190.into(), Object::string_literal("550")].into()), false, false),
            ("no /L", ShapeKind::Line, Box::new(|shape: &mut Dictionary| { shape.remove(b"L"); }), false, false),
            ("odd vertex count", ShapeKind::PolyLine, set("Vertices", vec![110.into(), 510.into(), 190.into()].into()), false, false),
            ("4,097 vertices", ShapeKind::Polygon, set("Vertices", (0..4_097 * 2).map(|index| Object::Real(110.0 + (index % 50) as f32)).collect::<Vec<_>>().into()), false, false),
            ("coordinate past 1e7", ShapeKind::Polygon, set("Vertices", vec![110.into(), 510.into(), Object::Real(2.0e7), 510.into(), 150.into(), 550.into()].into()), false, false),
            ("negative /RD", ShapeKind::Circle, set("RD", vec![Object::Real(-1.0), 0.into(), 0.into(), 0.into()].into()), false, false),
            ("/RD insets meet", ShapeKind::Square, set("RD", vec![50.into(), 0.into(), 50.into(), 0.into()].into()), false, false),
            ("/RD with 3 numbers", ShapeKind::Square, set("RD", vec![1.into(), 1.into(), 1.into()].into()), false, false),
            ("/LE as a string", ShapeKind::Line, set("LE", Object::string_literal("OpenArrow")), false, false),
            ("/LE unknown", ShapeKind::Line, set("LE", names(&["Spiral", "None"])), false, false),
            ("/LE on a Square", ShapeKind::Square, set("LE", names(&["None", "None"])), false, false),
            ("/IC with 2 components", ShapeKind::Square, set("IC", vec![0.into(), 1.into()].into()), false, false),
            ("/C above 1", ShapeKind::Circle, set("C", vec![Object::Real(1.5)].into()), false, false),
            ("/BS /W over 100", ShapeKind::Polygon, set("BS", dictionary! { "W" => 101, "S" => "S" }.into()), false, false),
            ("/CA above 1", ShapeKind::Line, set("CA", Object::Real(1.5)), false, false),
            ("malformed /Border", ShapeKind::Square, set("Border", vec![0.into(), Object::string_literal("v"), 1.into()].into()), false, false),
            ("empty /Rect", ShapeKind::Square, set("Rect", vec![100.into(), 500.into(), 100.into(), 560.into()].into()), false, false),
            ("/Rect with a name", ShapeKind::Circle, set("Rect", vec![100.into(), 500.into(), Object::Name(b"x".to_vec()), 560.into()].into()), false, false),
            ("/BE", ShapeKind::Square, set("BE", dictionary! { "S" => "C" }.into()), true, false),
            ("/BM", ShapeKind::Polygon, set("BM", "Multiply".into()), true, false),
            ("/OC", ShapeKind::Circle, set("OC", dictionary! { "Type" => "OCG" }.into()), true, false),
            ("/Measure", ShapeKind::Line, set("Measure", dictionary! { "Type" => "Measure" }.into()), true, false),
            ("/Path", ShapeKind::PolyLine, set("Path", vec![Object::Array(vec![1.into(), 2.into()])].into()), false, false),
            ("/LL", ShapeKind::Line, set("LL", 5.into()), true, false),
            ("/Cap true", ShapeKind::Line, set("Cap", true.into()), true, false),
            ("/IT PolygonCloud", ShapeKind::Polygon, set("IT", "PolygonCloud".into()), true, false),
            ("/Rotate 90", ShapeKind::Square, set("Rotate", 90.into()), true, false),
            ("Apple Preview", ShapeKind::Square, set("AAPL:Hash", Object::string_literal("secret text")), true, false),
            ("split opacity", ShapeKind::Circle, set("ca", Object::Real(0.3)), true, false),
            ("bevelled /BS", ShapeKind::Square, set("BS", dictionary! { "W" => 2, "S" => "B" }.into()), true, false),
            ("dashed legacy /Border", ShapeKind::Line, set("Border", vec![0.into(), 0.into(), 2.into(), Object::Array(vec![3.into()])].into()), true, false),
            ("rounded /Border", ShapeKind::Square, Box::new(|shape: &mut Dictionary| { shape.remove(b"BS"); shape.set("Border", vec![2.into(), 2.into(), 1.into()]); }), true, false),
            ("nine-entry dash", ShapeKind::Square, set("BS", dictionary! { "W" => 2, "S" => "D", "D" => vec![Object::from(1); 9] }.into()), true, false),
            ("not a shape", ShapeKind::Square, set("Subtype", "Ink".into()), false, false),
        ];
        for (label, kind, extra, moves, styles) in cases {
            let (document, _, _) = foreign_shape(kind, extra);
            let found = shapes(&document);
            if label == "not a shape" {
                // P2-7c slice 1: an Ink is surveyed as a drawing, never as a shape; this one has no /InkList.
                let [access] = found.as_slice() else { panic!("{label}: {found:?}") };
                assert_eq!((access.moving.allowed, access.styling.allowed, access.moving.reason.map(|reason| reason.code)), (false, false, Some("ink_list_missing")), "{label}");
                continue;
            }
            let [access] = found.as_slice() else { panic!("{label}: {found:?}") };
            assert_eq!((access.moving.allowed, access.styling.allowed), (moves, styles), "{label}: {access:?}");
            assert!(closed(access), "{label}: {access:?}");
            for reason in [access.moving.reason, access.styling.reason].into_iter().flatten() {
                assert_ne!(reason, UNREADABLE, "{label}: the table should name this refusal");
                assert!(!reason.text.contains("secret"), "{label}: no document text");
            }
        }
    }

    /// SM7 S1: every message in `annotation_shape_patch.rs` outside its tests is in `STRICT_REASONS`, so a new
    /// message cannot reach the survey without a fixed entry; formatted ones are listed for each constant key.
    #[test]
    fn every_strict_read_message_is_in_the_closed_table() {
        let source = include_str!("annotation_shape_patch.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        let mut messages = Vec::new();
        for piece in code.split('"').skip(1).step_by(2) {
            let message = piece.starts_with("The ") || piece.starts_with("This ") || piece.starts_with("Only ");
            if message && piece.ends_with('.') { messages.push(piece.to_owned()); }
        }
        assert!(messages.len() >= 30, "{messages:?}");
        let patch_time = [crate::annotation_shape_patch::OTHER_NOT_FIT, "A shape patch changed a key outside its allow-list. Nothing was changed.", "A shape patch changed the border style beyond its width. Nothing was changed.", "The shape is not an annotation dictionary.", "The move distance is invalid.", "The moved shape would leave the allowed coordinate range.", "The annotation has an invalid date.", "Only lines and polylines have line endings."];
        for message in messages {
            if patch_time.contains(&message.as_str()) { continue; }
            if message.contains("{}") {
                let keys: &[&str] = if message.starts_with("This shape uses") { &["BE", "BM", "OC", "Measure", "Path"] } else if message.starts_with("This line has a leader") { &["LL", "LLE", "LLO", "CP", "CO"] } else { &["C", "IC"] };
                for key in keys { let text = message.replace("{}", key); assert_ne!(reason_for(&text), UNREADABLE, "{text}"); }
            } else {
                assert_ne!(reason_for(&message), UNREADABLE, "missing from STRICT_REASONS: {message}");
            }
        }
        let mut codes = HashSet::new();
        assert!(STRICT_REASONS.iter().chain(INK_REASONS).chain(SURVEY_REASONS).all(|reason| codes.insert(reason.code)), "codes are unique");
        let mut texts = HashSet::new();
        assert!(STRICT_REASONS.iter().chain(INK_REASONS).all(|reason| texts.insert(reason.text)), "texts are unique");
        assert_eq!(reason_for("The shape has an out-of-range /Secret."), UNREADABLE, "an unknown message never passes through");
    }

    /// SM7 K7: every message in `annotation_patch.rs` outside its tests, and in `read_ink_list` and
    /// `validate_strokes` in `annotation_model.rs`, is in `INK_REASONS`, apart from the few only a patch can give.
    #[test]
    fn every_drawing_message_is_in_the_closed_table() {
        let patch = include_str!("annotation_patch.rs");
        let patch = &patch[..patch.find("pub(crate) mod tests").unwrap()];
        let model = include_str!("annotation_model.rs");
        let body = |start: &str| { let from = model.find(start).unwrap(); let rest = &model[from..]; &rest[..rest.find("\n}").unwrap()] };
        let mut messages = Vec::new();
        for code in [patch, body("pub fn read_ink_list"), body("pub fn validate_strokes")] {
            for piece in code.split('"').skip(1).step_by(2) {
                let message = ["The ", "This ", "Only ", "A drawing"].iter().any(|prefix| piece.starts_with(prefix));
                if message && piece.ends_with('.') { messages.push(piece.to_owned()); }
            }
        }
        assert!(messages.len() >= 40, "{messages:?}");
        assert!(messages.iter().all(|message| !message.contains('{')), "no message is formatted: {messages:?}");
        let patch_time = ["A drawing patch changed a key outside its allow-list. Nothing was changed.", "A drawing patch changed the border style beyond its width. Nothing was changed.", "The drawing is not an annotation dictionary.", "The move distance is invalid.", "The moved drawing would leave the allowed coordinate range.", "The annotation has an invalid date."];
        for message in &messages {
            if patch_time.contains(&message.as_str()) { continue; }
            assert!(INK_REASONS.iter().any(|reason| reason.text == message), "missing from INK_REASONS: {message}");
        }
        for reason in INK_REASONS { assert!(messages.iter().any(|message| message == reason.text), "INK_REASONS has a message the code no longer gives: {}", reason.text); }
        assert_eq!(reason_for("The drawing has an out-of-range /Secret."), UNREADABLE, "an unknown message never passes through");
    }

    fn text_boxes(document: &Document) -> Vec<TextBoxAccess> {
        survey(document, &HashSet::new()).pages.into_iter().flatten().filter_map(|entry| { assert!(entry.text_box.is_none() || entry.shape.is_none()); entry.text_box }).collect()
    }

    /// `count` text boxes on one page, each a copy of `foreign_freetext`'s box after `change`.
    fn many_text_boxes(count: usize, change: impl Fn(&mut Document, &mut Dictionary)) -> Document {
        let (mut document, id, _) = foreign_freetext(|_, _| {});
        let mut annotation = document.get_dictionary(id).unwrap().clone();
        change(&mut document, &mut annotation);
        let entries = (0..count).map(|_| Object::Reference(document.add_object(annotation.clone()))).collect::<Vec<_>>();
        let page = document.get_pages()[&1];
        document.get_dictionary_mut(page).unwrap().set("Annots", entries);
        document
    }

    /// W8, W13: a plain text box is offered for a move, a text and fill edit and a text colour change; a box with rich
    /// text keeps its text colour; one the app cannot redraw can still move; `/F` and S2 refuse with text box wording.
    #[test]
    fn a_text_box_is_offered_what_its_flags_and_contents_allow() {
        type Extra = fn(&mut Dictionary);
        let cases: [(&str, Extra, bool, bool, bool, Option<&str>); 8] = [
            ("plain", |_| {}, true, true, true, None),
            ("callout", |f| f.set("CL", vec![1.into(), 2.into(), 3.into(), 4.into()]), true, false, false, Some("text_box_callout")),
            ("Apple", |f| f.set("AAPL:Hash", Object::string_literal("secret")), true, false, false, Some("text_box_apple_preview")),
            ("read-only", |f| f.set("F", 64), false, false, false, Some("text_box_read_only")),
            ("locked", |f| f.set("F", 128), false, false, false, Some("text_box_locked")),
            ("locked contents", |f| f.set("F", 512), true, false, false, Some("text_box_locked_contents")),
            ("unreadable /F", |f| f.set("F", Object::Real(4.0)), false, false, false, Some("text_box_flags_unreadable")),
            ("bad /Rect", |f| f.set("Rect", vec![Object::from(1); 5]), false, false, false, Some("text_box_rect_invalid")),
        ];
        for (label, extra, moves, edits, colours, code) in cases {
            let (document, id, _) = foreign_freetext(|freetext, _| extra(freetext));
            let found = text_boxes(&document);
            let [access] = found.as_slice() else { panic!("{label}: {found:?}") };
            assert_eq!(access.base.object, Some(AnnotationRef::from(id)), "{label}");
            assert_eq!((access.base.moving.allowed, access.base.styling.allowed, access.text_colour.allowed), (moves, edits, colours), "{label}: {access:?}");
            assert_eq!(access.base.styling.reason.map(|reason| reason.code), code, "{label}");
        }
        let (rich, _) = crate::annotation_freetext_patch::tests::gated();
        let access = text_boxes(&rich).remove(0);
        assert_eq!((access.base.styling.allowed, access.text_colour.reason.map(|reason| reason.code)), (true, Some("text_box_rich_text_colour")));
        let (mut twice, id, _) = foreign_freetext(|_, _| {});
        let page = twice.get_pages()[&1];
        twice.get_dictionary_mut(page).unwrap().set("Annots", vec![id.into(), id.into()]);
        assert_eq!(text_boxes(&twice)[0].base.moving.reason, Some(TEXT_BOX_LISTED_MORE_THAN_ONCE));
        let inline = twice.get_dictionary(id).unwrap().clone();
        twice.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Dictionary(inline)]);
        assert_eq!(text_boxes(&twice)[0], TextBoxAccess::refused(None, TEXT_BOX_INLINE));
        assert!(survey(&twice, &HashSet::new()).pages[0][0].shape.is_none(), "a text box is never offered as a shape");
        // The list form: a document-level refusal turns every offer off.
        let (document, _, _) = foreign_freetext(|_, _| {});
        let found = text_boxes(&document);
        let view = page_text_box_views([found.first()], Some(TEXT_BOX_DOCUMENT), |_| panic!("nothing is offered")).remove(0).unwrap();
        assert!([view.moving, view.editing, view.text_colour].iter().all(|access| access.reason == Some(TEXT_BOX_DOCUMENT) && !access.allowed));
    }

    /// W13: the text budget is charged for every box that shares one big string, before it is decoded. At the cap every
    /// box is offered; one byte over, the last box is not, and the list keeps all of them.
    #[test]
    fn many_text_boxes_sharing_one_string_stop_at_the_text_budget() {
        let text = 8_192 - 1;
        let boxes = |count: usize, pad: usize| many_text_boxes(count, move |document, freetext| {
            // `/DA` fills the box's cost up to 8 KiB: a 7,936-byte text and a 256-byte `/DA`, one byte more with `pad`.
            let shared = document.add_object(Object::string_literal(vec![b'a'; text - 255 + pad]));
            freetext.set("Contents", shared);
            freetext.set("DA", Object::string_literal(format!("{:<256}", "0 g /Helv 12 Tf")));
        });
        let count = MAX_SURVEY_TEXT_BYTES / 8_192;
        let found = text_boxes(&boxes(count, 0));
        assert_eq!(found.len(), count);
        assert!(found.iter().all(|access| access.base.moving.allowed), "at the cap every box is read");
        assert!(found.iter().all(|access| access.base.styling.reason.map(|reason| reason.code) == Some("text_box_characters")), "over 4,096 characters is move-only");
        let found = text_boxes(&boxes(count, 1));
        assert_eq!(found.len(), count, "the list is not cut");
        assert_eq!(found.iter().filter(|access| access.base.moving.allowed).count(), count - 1);
        assert_eq!(found[count - 1], TextBoxAccess::refused(found[count - 1].base.object, TEXT_BOX_BUDGET));
        // Shapes and drawings keep their own budgets.
        assert_eq!((ReadBudget::text().remaining, ReadBudget::ink().remaining, ReadBudget::default().remaining), (MAX_SURVEY_TEXT_BYTES, 2 * MAX_SURVEY_INK_POINTS, MAX_SURVEY_SHAPE_NUMBERS));
    }

    /// W13: 2,000 text boxes that share one very long string, one million-entry array under every array key, or a form
    /// with 20,000 fonts are surveyed without walking any of them once per box.
    #[test]
    fn many_text_boxes_sharing_a_big_value_are_surveyed_quickly() {
        let started = std::time::Instant::now();
        let long = many_text_boxes(2_000, |document, freetext| { let shared = document.add_object(Object::string_literal(vec![b'a'; 4_000_000])); for key in ["Contents", "RC", "DA"] { freetext.set(key, shared); } });
        let found = text_boxes(&long);
        // An over-long string counts as its cap and refuses undecoded, so only the budget's worth of boxes is read.
        let read = MAX_SURVEY_TEXT_BYTES / freetext_read_cost(&long, long.get_dictionary(found[0].base.object.unwrap().object_id()).unwrap());
        assert_eq!((found.len(), found.iter().filter(|access| access.base.moving.allowed).count()), (2_000, read));
        for key in ["Rect", "CL", "RD", "C", "Border"] {
            let found = text_boxes(&many_text_boxes(2_000, |document, freetext| { let shared = document.add_object(vec![Object::from(1); 1_000_000]); if key == "Border" { freetext.remove(b"BS"); } freetext.set(key, shared); }));
            assert!(found.len() == 2_000 && found.iter().all(|access| !access.base.styling.allowed), "{key}");
        }
        let (mut fonts, _, _) = foreign_freetext(|_, form| {
            let mut list = Dictionary::new();
            for index in 0..20_000 { list.set(format!("F{index}"), dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" }); }
            form.set("DR", dictionary! { "Font" => list });
        });
        let page = fonts.get_pages()[&1];
        let id = fonts.get_dictionary(page).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].as_reference().unwrap();
        let annotation = fonts.get_dictionary(id).unwrap().clone();
        let entries = (0..2_000).map(|_| Object::Reference(fonts.add_object(annotation.clone()))).collect::<Vec<_>>();
        fonts.get_dictionary_mut(page).unwrap().set("Annots", entries);
        assert!(text_boxes(&fonts).iter().all(|access| access.base.styling.allowed));
        // Copying or walking the shared values once per box would take many minutes in a test build.
        assert!(started.elapsed() < std::time::Duration::from_secs(120), "{:?}", started.elapsed());
    }

    /// W13: every message the strict read of a text box can give, in `annotation_freetext_patch.rs` and in the parts of
    /// `annotation_freetext.rs` it calls, is in `FREETEXT_REASONS`, apart from the few only an edit can give.
    #[test]
    fn every_text_box_message_is_in_the_closed_table() {
        let messages = |source: &'static str| source.split("#[cfg(test)]").next().unwrap().lines().filter(|line| !line.trim_start().starts_with("//")).flat_map(|line| line.split('"').skip(1).step_by(2)).filter(|piece| piece.contains(' ') && piece.ends_with('.') && piece.starts_with(|first: char| first.is_ascii_uppercase())).collect::<Vec<_>>();
        let patch = messages(include_str!("annotation_freetext_patch.rs"));
        let model = messages(include_str!("annotation_freetext.rs"));
        assert!(patch.len() >= 40 && model.len() >= 15, "{} {}", patch.len(), model.len());
        let edit_only = [
            "The move distance is invalid.", "The moved text box would leave the allowed coordinate range.", "The annotation has an invalid date.", "Nothing to change.",
            "A text box patch changed a key outside its allow-list. Nothing was changed.", "The text box is not an annotation dictionary.", "Each text box is limited to 8 KiB of text.",
            "This text has a character, such as a no-break space, that the app can't save in a text box yet.", "This text starts with characters that the app can't save in a text box yet.", "This text can't be written as this box's rich text ({}). Nothing was changed.", "This text box's font can't be redrawn.",
            "The text box is too small for its border.", "The font has no glyph for a character in this text.", "The text would wrap to more than 256 lines.", "The text box appearance would exceed 256 KiB.", "The text colour is out of range.",
        ];
        for message in patch.iter().chain(&model) {
            if edit_only.contains(message) { continue; }
            assert_ne!(text_box_reason_for(message), TEXT_BOX_UNREADABLE, "missing from FREETEXT_REASONS: {message}");
        }
        for reason in FREETEXT_REASONS { assert!(patch.iter().chain(&model).any(|message| *message == reason.text), "FREETEXT_REASONS has a message the code no longer gives: {}", reason.text); }
        let mut codes = HashSet::new();
        assert!(STRICT_REASONS.iter().chain(INK_REASONS).chain(FREETEXT_REASONS).chain(SURVEY_REASONS).all(|reason| codes.insert(reason.code)), "codes are unique");
        assert_eq!(text_box_reason_for("The text box has an out-of-range /Secret."), TEXT_BOX_UNREADABLE, "an unknown message never passes through");
    }

    /// SM7 S2: a shape is offered only through one indirect reference, counted across the whole document.
    #[test]
    fn a_shape_listed_twice_inline_or_through_a_shared_array_is_not_offered() {
        // Twice on one page.
        let (mut twice, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        let page = twice.get_pages()[&1];
        twice.get_dictionary_mut(page).unwrap().set("Annots", vec![id.into(), id.into()]);
        assert_eq!(only(&twice).moving.reason, Some(LISTED_MORE_THAN_ONCE));
        // On two pages.
        let (mut two_pages, id, _) = foreign_shape(ShapeKind::Line, |_| {});
        let pages_id = two_pages.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        let second = two_pages.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Annots" => vec![id.into()] });
        let first = two_pages.get_pages()[&1];
        let pages = two_pages.get_dictionary_mut(pages_id).unwrap();
        pages.set("Kids", vec![first.into(), second.into()]); pages.set("Count", 2);
        let access = only(&two_pages);
        assert_eq!((access.moving.allowed, access.styling.allowed, access.styling.reason), (false, false, Some(LISTED_MORE_THAN_ONCE)));
        // One indirect /Annots array shared by two pages: each entry is on both pages.
        let (mut shared, id, _) = foreign_shape(ShapeKind::Circle, |_| {});
        let array = shared.add_object(vec![Object::Reference(id)]);
        let pages_id = shared.catalog().unwrap().get(b"Pages").unwrap().as_reference().unwrap();
        let first = shared.get_pages()[&1];
        shared.get_dictionary_mut(first).unwrap().set("Annots", array);
        let second = shared.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Annots" => array });
        let pages = shared.get_dictionary_mut(pages_id).unwrap();
        pages.set("Kids", vec![first.into(), second.into()]); pages.set("Count", 2);
        assert_eq!(only(&shared).moving.reason, Some(LISTED_MORE_THAN_ONCE));
        // An indirect array on one page only is fine.
        let (mut single, id, _) = foreign_shape(ShapeKind::Circle, |_| {});
        let array = single.add_object(vec![Object::Reference(id)]);
        let page = single.get_pages()[&1];
        single.get_dictionary_mut(page).unwrap().set("Annots", array);
        assert!(only(&single).moving.allowed);
        // Inline in /Annots: listed, never offered.
        let (mut inline, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        let dictionary = inline.get_dictionary(id).unwrap().clone();
        let page = inline.get_pages()[&1];
        inline.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Dictionary(dictionary)]);
        assert_eq!(only(&inline), ShapeAccess::refused(None, INLINE));
    }

    /// SM7 S2 and S6: the checks a command repeats on its own, for a reference the frontend sends back.
    #[test]
    fn addressable_needs_the_exact_generation_a_plain_dictionary_a_shape_and_not_the_apps_own() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Polygon, |_| {});
        let counts = ReferenceCounts::of(&document);
        let none = HashSet::new();
        assert_eq!(addressable(&document, &counts, id, &none), Ok(()));
        assert_eq!(addressable(&document, &counts, (id.0, id.1 + 1), &none), Err(MISSING), "another generation");
        assert_eq!(addressable(&document, &counts, (id.0 + 100, 0), &none), Err(MISSING), "no such object");
        assert_eq!(addressable(&document, &counts, id, &HashSet::from([id])), Err(APP_OWNED));
        let popup = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Popup", "Parent" => id });
        assert_eq!(addressable(&document, &counts, popup, &none), Err(NOT_A_SHAPE), "a popup is never a shape");
        let unlisted = document.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square" });
        assert_eq!(addressable(&document, &counts, unlisted, &none), Err(NOT_ON_PAGE), "not in any /Annots");
        let chained = document.add_object(Object::Reference(id));
        assert_eq!(addressable(&document, &counts, chained, &none), Err(MISSING), "a reference chain is not followed");
        let incomplete = ReferenceCounts::default();
        assert_eq!(addressable(&document, &incomplete, id, &none), Err(NOT_COUNTED));
        let wire: AnnotationRef = serde_json::from_str(r#"{"number":7,"generation":0}"#).unwrap();
        assert_eq!(wire.object_id(), (7, 0));
        assert!(serde_json::from_str::<AnnotationRef>(r#"{"number":7,"generation":0,"page":1}"#).is_err(), "unknown fields refuse");
        assert!(serde_json::from_str::<AnnotationRef>(r#"{"number":-1,"generation":0}"#).is_err());
        assert!(serde_json::from_str::<AnnotationRef>(r#"{"number":7,"generation":70000}"#).is_err());
    }

    /// SM7 S3: one 4,096-vertex array shared by many polygons is charged in full for each read, so the survey's
    /// total stays within its budget and the shapes past it are refused, not read.
    #[test]
    fn a_shared_vertex_array_is_charged_per_read_and_the_budget_holds() {
        let (mut document, first, _) = foreign_shape(ShapeKind::Polygon, |_| {});
        let vertices = document.add_object((0..4_096 * 2).map(|index| Object::Real(110.0 + (index % 80) as f32)).collect::<Vec<_>>());
        document.get_dictionary_mut(first).unwrap().set("Rect", vec![100.into(), 500.into(), 200.into(), 600.into()]);
        let template = document.get_dictionary(first).unwrap().clone();
        let mut entries = Vec::new();
        for _ in 0..200 {
            let mut copy = template.clone();
            copy.set("Vertices", vertices);
            entries.push(Object::Reference(document.add_object(copy)));
        }
        let page = document.get_pages()[&1];
        document.get_dictionary_mut(page).unwrap().set("Annots", entries);
        let found = shapes(&document);
        assert_eq!(found.len(), 200);
        let read = found.iter().filter(|access| access.moving.reason != Some(BUDGET)).count();
        let per_read = 8_192 + 4 + 3 + 3;
        assert_eq!(read, MAX_SURVEY_SHAPE_NUMBERS / per_read, "reads stop at the budget");
        assert!(read * per_read <= MAX_SURVEY_SHAPE_NUMBERS);
        assert!(found[read..].iter().all(|access| access.moving.reason == Some(BUDGET) && access.styling.reason == Some(BUDGET) && access.rect.is_none()));
        let mut small = ReadBudget::with(10);
        let (square, _, _) = foreign_shape(ShapeKind::Square, |_| {});
        let counts = ReferenceCounts::of(&square);
        let entry = square.get_dictionary(square.get_pages()[&1]).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].clone();
        assert!(shape_access(&square, &entry, &counts, &HashSet::new(), &mut small).moving.allowed, "a square reads 4 + 3 + 3 numbers");
        assert_eq!(shape_access(&square, &entry, &counts, &HashSet::new(), &mut small).moving.reason, Some(BUDGET), "the budget is spent");
    }

    /// Code review 8a P2: a page's offered shapes are mapped in one call however many it lists, a mapping failure
    /// lists them with no rectangle instead of failing the list, and nothing is mapped when nothing is offered.
    #[test]
    fn a_page_of_shapes_is_mapped_in_one_call_and_a_failure_leaves_rects_empty() {
        let (document, _, _) = foreign_shape(ShapeKind::Square, |_| {});
        let offered = only(&document);
        let mut not_offered = offered.clone();
        not_offered.refuse_all(BUDGET);
        let accesses = (0..500).map(|index| if index % 5 == 4 { None } else if index % 5 == 3 { Some(&not_offered) } else { Some(&offered) }).collect::<Vec<_>>();
        let shown = crate::annotation_model::DisplayRect { x: 0.1, y: 0.2, width: 0.3, height: 0.4 };
        let mut calls = Vec::new();
        let views = page_shape_views(accesses.iter().copied(), None, |rects| { calls.push(rects.len()); Ok(vec![Some(shown.clone()); rects.len()]) });
        assert_eq!(calls, vec![300], "one call for the page's 300 offered shapes");
        assert_eq!(views.len(), 500);
        for (index, view) in views.iter().enumerate() {
            match index % 5 { 4 => assert!(view.is_none()), 3 => assert!(view.as_ref().unwrap().rect.is_none()), _ => assert_eq!(format!("{:?}", view.as_ref().unwrap().rect), format!("{:?}", Some(&shown))) }
        }
        for failing in [Err("The point is outside the range the app can map.".to_owned()), Ok(vec![Some(shown.clone()); 299])] {
            let views = page_shape_views(accesses.iter().copied(), None, |_| failing.clone());
            assert_eq!(views.len(), 500);
            assert!(views.iter().flatten().all(|view| view.rect.is_none()), "no rectangle, and the list still holds every shape");
            assert_eq!(views.iter().flatten().filter(|view| view.moving.allowed && view.styling.allowed).count(), 300, "the offers are kept");
        }
        let views = page_shape_views(accesses.iter().copied(), Some(DOCUMENT), |_| panic!("nothing is offered, so nothing is mapped"));
        assert!(views.iter().flatten().all(|view| view.rect.is_none() && view.moving.reason == Some(DOCUMENT) && view.styling.reason == Some(DOCUMENT)));
    }

    /// S3: once one read does not fit, the budget stays spent, so a later read that would fit what is left is still
    /// refused.
    #[test]
    fn an_exhausted_budget_stays_exhausted() {
        let entry_of = |document: &Document| document.get_dictionary(document.get_pages()[&1]).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].clone();
        let (large, _, _) = foreign_shape(ShapeKind::Polygon, |shape| shape.set("Vertices", (0..40).map(|index| Object::Real(110.0 + index as f32)).collect::<Vec<_>>()));
        let (square, _, _) = foreign_shape(ShapeKind::Square, |_| {});
        let mut budget = ReadBudget::with(15);
        assert_eq!(shape_access(&large, &entry_of(&large), &ReferenceCounts::of(&large), &HashSet::new(), &mut budget).moving.reason, Some(BUDGET), "40 vertex numbers do not fit 15");
        let access = shape_access(&square, &entry_of(&square), &ReferenceCounts::of(&square), &HashSet::new(), &mut budget);
        assert_eq!((access.moving.reason, access.styling.reason, access.rect), (Some(BUDGET), Some(BUDGET), None), "a square's 10 numbers would fit, but the budget is spent");
        let mut fresh = ReadBudget::with(15);
        assert!(shape_access(&square, &entry_of(&square), &ReferenceCounts::of(&square), &HashSet::new(), &mut fresh).moving.allowed, "the same square reads on a fresh budget of 15");
    }

    /// The counts are incomplete, and nothing is offered, when a page has more `/Annots` entries than the survey
    /// examines.
    #[test]
    fn past_the_entry_limits_nothing_is_offered() {
        let (mut document, id, _) = foreign_shape(ShapeKind::Square, |_| {});
        let mut entries = vec![Object::Reference(id)];
        entries.extend(std::iter::repeat_n(Object::Null, MAX_ENTRIES_PER_PAGE));
        let page = document.get_pages()[&1];
        document.get_dictionary_mut(page).unwrap().set("Annots", entries);
        assert_eq!(ReferenceCounts::of(&document).once(id), Err(NOT_COUNTED));
        assert_eq!(only(&document).styling.reason, Some(NOT_COUNTED));
    }

    const NOW: &str = "D:20261206120000Z";

    fn first_entry(document: &Document) -> Object { document.get_dictionary(document.get_pages()[&1]).unwrap().get(b"Annots").unwrap().as_array().unwrap()[0].clone() }

    /// P2-7c slice 1, SM7 K7: a plain drawing from another app is offered for both edits with its object and rect;
    /// the census's real highlighters (`/IT /InkHighlight`) are move-only while `INTENT_BLENDS` is empty.
    #[test]
    fn a_plain_foreign_drawing_is_offered_for_both_edits_and_a_highlighter_for_a_move_only() {
        let (document, id, _) = foreign_ink(|_| {});
        let access = only(&document);
        assert_eq!(access.object, Some(AnnotationRef::from(id)));
        assert_eq!(access.rect, Some(CropBox { left: 100.0, bottom: 200.0, right: 200.0, top: 260.0 }));
        assert_eq!((access.moving, access.styling), (Access::ALLOWED, Access::ALLOWED));
        let (highlighter, _, _) = foreign_ink(|ink| ink.set("IT", "InkHighlight"));
        let access = only(&highlighter);
        assert!(access.moving.allowed);
        assert_eq!(access.styling.reason.map(|reason| reason.code), Some("ink_intent"));
        let (mut own, id, _) = foreign_ink(|_| {});
        assert!(survey(&own, &HashSet::from([id])).pages[0].is_empty(), "the app's own drawing is listed separately");
        let (entry, page) = (first_entry(&own), own.get_pages()[&1]);
        own.get_dictionary_mut(page).unwrap().set("Annots", vec![entry.clone(), entry]);
        assert_eq!(only(&own).moving.reason, Some(LISTED_MORE_THAN_ONCE));
        let (mut inline, id, _) = foreign_ink(|_| {});
        let (dictionary, page) = (inline.get_dictionary(id).unwrap().clone(), inline.get_pages()[&1]);
        inline.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Dictionary(dictionary)]);
        assert_eq!(only(&inline), ShapeAccess::refused(None, INLINE));
        let (square, square_id, _) = foreign_shape(ShapeKind::Square, |_| {});
        assert_eq!(addressable_ink(&square, &ReferenceCounts::of(&square), square_id, &HashSet::new()), Err(NOT_A_DRAWING));
    }

    /// SM7 K7 with S1: the 7g hostile drawings each get a reason from the closed table, and the dry run agrees with
    /// the patch functions: an offer is made exactly when the move or a colour change succeeds, and a refusal names
    /// the same message the patch gives.
    #[test]
    fn every_hostile_drawing_gets_a_closed_reason_and_the_dry_run_agrees_with_the_patch() {
        type Extra = Box<dyn Fn(&mut Dictionary)>;
        let set = |key: &'static str, value: Object| -> Extra { Box::new(move |ink: &mut Dictionary| ink.set(key, value.clone())) };
        let stroke = |count: usize| Object::Array((0..count * 2).map(|index| Object::Real(110.0 + (index % 80) as f32)).collect());
        let cases: Vec<(&str, Extra, bool, bool)> = vec![
            ("plain", Box::new(|_: &mut Dictionary| {}), true, true),
            ("/BE", set("BE", dictionary! { "S" => "C", "I" => 1 }.into()), true, false),
            ("/Path", set("Path", vec![Object::Array(vec![1.into(), 2.into()])].into()), false, false),
            ("/BM", set("BM", "Multiply".into()), true, false),
            ("/OC", set("OC", dictionary! { "Type" => "OCG" }.into()), true, false),
            ("dashed /BS", set("BS", dictionary! { "W" => 3, "S" => "D", "D" => vec![3.into()] }.into()), true, false),
            ("bevelled /BS", set("BS", dictionary! { "W" => 3, "S" => "B" }.into()), true, false),
            ("split opacity", set("ca", Object::Real(0.3)), true, false),
            ("dashed legacy /Border", set("Border", vec![0.into(), 0.into(), 2.into(), Object::Array(vec![3.into(), 2.into()])].into()), true, false),
            ("/IT InkHighlight", set("IT", "InkHighlight".into()), true, false),
            ("/IT as a string", set("IT", Object::string_literal("not a name")), true, false),
            ("empty /C", set("C", Vec::<Object>::new().into()), true, true),
            ("/C with 2 components", set("C", vec![0.into(), 1.into()].into()), false, false),
            ("/C above 1", set("C", vec![Object::Real(1.5), 0.into(), 0.into()].into()), false, false),
            ("/BS /W negative", set("BS", dictionary! { "W" => -1, "S" => "S" }.into()), false, false),
            ("/BS /W over 100", set("BS", dictionary! { "W" => 101, "S" => "S" }.into()), false, false),
            ("/CA above 1", set("CA", Object::Real(1.5)), false, false),
            ("odd stroke", set("InkList", vec![Object::Array(vec![1.into(), 2.into(), 3.into()])].into()), false, false),
            ("empty /InkList", set("InkList", Vec::<Object>::new().into()), false, false),
            ("stroke not an array", set("InkList", vec![Object::from(5)].into()), false, false),
            ("/InkList not an array", set("InkList", 5.into()), false, false),
            ("huge coordinate", set("InkList", vec![Object::Array(vec![Object::Real(3.0e7), 2.into()])].into()), false, false),
            ("text in a stroke", set("InkList", vec![Object::Array(vec![Object::string_literal("secret"), 2.into()])].into()), false, false),
            ("1,025 strokes", set("InkList", vec![stroke(1); 1_025].into()), false, false),
            ("131,073 points", set("InkList", vec![stroke(131_073)].into()), false, false),
            ("no /InkList", Box::new(|ink: &mut Dictionary| { ink.remove(b"InkList"); }), false, false),
            ("no /Rect", Box::new(|ink: &mut Dictionary| { ink.remove(b"Rect"); }), false, false),
            ("empty /Rect", set("Rect", vec![100.into(), 200.into(), 100.into(), 260.into()].into()), false, false),
            ("/Rect with a name", set("Rect", vec![100.into(), 200.into(), Object::Name(b"x".to_vec()), 260.into()].into()), false, false),
            ("malformed /Border", set("Border", vec![0.into(), Object::string_literal("v"), 1.into()].into()), false, false),
            ("short /Border", set("Border", vec![0.into(), 0.into()].into()), false, false),
            ("non-number /ca", set("ca", Object::string_literal("secret")), true, false),
        ];
        for (label, extra, moves, styles) in cases {
            let (document, id, _) = foreign_ink(extra);
            let found = shapes(&document);
            let [access] = found.as_slice() else { panic!("{label}: {found:?}") };
            assert_eq!((access.moving.allowed, access.styling.allowed), (moves, styles), "{label}: {access:?}");
            assert_eq!(access.rect.is_some(), moves || styles || access.moving.reason.is_some_and(|reason| reason.code == "ink_path_move"), "{label}: the rect comes with a passing strict read");
            assert!(closed(access), "{label}: {access:?}");
            for reason in [access.moving.reason, access.styling.reason].into_iter().flatten() {
                assert_ne!(reason, UNREADABLE, "{label}: the table should name this refusal");
                assert!(!reason.text.contains("secret"), "{label}: no document text");
            }
            let mut moved = document.clone();
            match move_foreign_ink(&mut moved, id, 1.0, 1.0, NOW) { Ok(()) => assert!(moves, "{label}: moved but not offered"), Err(message) => assert_eq!(Some(reason_for(&message)), access.moving.reason, "{label}: {message}") }
            let mut restyled = document.clone();
            match restyle_foreign_ink(&mut restyled, id, Some(&[0.0]), None, NOW) { Ok(()) => assert!(styles, "{label}: restyled but not offered"), Err(message) => assert_eq!(Some(reason_for(&message)), access.styling.reason, "{label}: {message}") }
        }
    }

    /// SM7 K6 and Addendum 1: the Ink budget is its own, 262,144 points (524,288 numbers); a shared stroke array is
    /// charged on every read, once per drawing that reads it, as the census counted; drawings past it are listed with
    /// the fixed `BUDGET` reason and no rect, and a spent budget stays spent.
    #[test]
    fn the_ink_budget_is_separate_charged_per_read_like_the_census_and_stays_spent() {
        assert_eq!(MAX_SURVEY_INK_POINTS, 262_144, "Addendum 1; raising it needs a new census and SM7");
        assert_eq!(ReadBudget::ink().remaining, 524_288);
        let (mut document, first, _) = foreign_ink(|_| {});
        let points = 3_000;
        let shared = document.add_object((0..points * 2).map(|index| Object::Real(110.0 + (index % 80) as f32 / 2.0 + if index % 2 == 1 { 100.0 } else { 0.0 })).collect::<Vec<_>>());
        let template = document.get_dictionary(first).unwrap().clone();
        let mut entries = Vec::new();
        for _ in 0..100 {
            let mut copy = template.clone();
            copy.set("InkList", vec![Object::Reference(shared)]);
            entries.push(Object::Reference(document.add_object(copy)));
        }
        let page = document.get_pages()[&1];
        document.get_dictionary_mut(page).unwrap().set("Annots", entries);
        let found = shapes(&document);
        assert_eq!(found.len(), 100);
        let per_read = 1 + points * 2 + 4 + 3;
        let read = found.iter().filter(|access| access.moving.reason != Some(BUDGET)).count();
        assert_eq!(read, 2 * MAX_SURVEY_INK_POINTS / per_read, "reads stop at the budget");
        assert!(found[..read].iter().all(|access| access.moving.allowed && access.styling.allowed), "{:?}", found[0]);
        assert!(read * points <= MAX_SURVEY_INK_POINTS, "the census way: {points} points for each drawing that reads the shared array");
        assert!(found[read..].iter().all(|access| access.moving.reason == Some(BUDGET) && access.styling.reason == Some(BUDGET) && access.rect.is_none()));
        // A shared indirect /InkList is charged on every read too.
        let (mut two, first, _) = foreign_ink(|_| {});
        let list = two.add_object(vec![Object::Array(vec![110.into(), 210.into(), 150.into(), 240.into()])]);
        two.get_dictionary_mut(first).unwrap().set("InkList", list);
        let mut copy = two.get_dictionary(first).unwrap().clone();
        copy.set("NM", Object::string_literal("copy"));
        let second = two.add_object(copy);
        let page = two.get_pages()[&1];
        two.get_dictionary_mut(page).unwrap().set("Annots", vec![Object::Reference(first), Object::Reference(second)]);
        let counts = ReferenceCounts::of(&two);
        let cost = 1 + 4 + 4 + 3;
        let mut budget = ReadBudget::with(2 * cost - 1);
        assert!(ink_access(&two, &Object::Reference(first), &counts, &HashSet::new(), &mut budget).moving.allowed);
        assert_eq!(budget.remaining, cost - 1);
        assert_eq!(ink_access(&two, &Object::Reference(second), &counts, &HashSet::new(), &mut budget).moving.reason, Some(BUDGET), "the second read is charged in full");
        assert_eq!(ink_access(&two, &Object::Reference(first), &counts, &HashSet::new(), &mut ReadBudget::with(0)).moving.reason, Some(BUDGET));
        // Spent for good: after a read that does not fit, a smaller one that would fit is still refused.
        let (plain, id, _) = foreign_ink(|_| {});
        let plain_counts = ReferenceCounts::of(&plain);
        assert_eq!(ink_access(&two, &Object::Reference(first), &counts, &HashSet::new(), &mut ReadBudget::with(cost)).moving.reason, None, "an exact fit reads");
        // The plain drawing costs 2 + 6 + 2 + 4 + 3 = 17 numbers and the larger one 1 + 40 + 4 + 3 = 48.
        let mut spent = ReadBudget::with(20);
        let (big, big_id, _) = foreign_ink(|ink| ink.set("InkList", vec![Object::Array((0..40).map(|index| Object::Real(110.0 + index as f32)).collect())]));
        assert_eq!(ink_access(&big, &Object::Reference(big_id), &ReferenceCounts::of(&big), &HashSet::new(), &mut spent).moving.reason, Some(BUDGET));
        assert_eq!(ink_access(&plain, &Object::Reference(id), &plain_counts, &HashSet::new(), &mut spent).moving.reason, Some(BUDGET), "the plain drawing would fit what is left");
    }

    /// K6: more than 1,024 strokes is refused before the strokes are walked or anything is charged.
    #[test]
    fn too_many_strokes_are_refused_before_any_charge() {
        let (mut document, id, _) = foreign_ink(|_| {});
        let huge = document.add_object((0..200_000).map(|_| Object::Real(120.0)).collect::<Vec<_>>());
        document.get_dictionary_mut(id).unwrap().set("InkList", vec![Object::Reference(huge); 1_025]);
        let mut budget = ReadBudget::ink();
        let access = ink_access(&document, &first_entry(&document), &ReferenceCounts::of(&document), &HashSet::new(), &mut budget);
        assert_eq!(access.moving.reason.map(|reason| reason.code), Some("ink_list_strokes"));
        assert_eq!((budget.remaining, budget.exhausted), (2 * MAX_SURVEY_INK_POINTS, false), "nothing was charged");
    }

    /// K6: the two budgets are separate, so shapes that spend theirs leave drawings offered, and the reverse.
    #[test]
    fn shapes_and_drawings_spend_separate_budgets() {
        let (mut document, polygon, _) = foreign_shape(ShapeKind::Polygon, |_| {});
        let vertices = document.add_object((0..4_096 * 2).map(|index| Object::Real(110.0 + (index % 80) as f32)).collect::<Vec<_>>());
        document.get_dictionary_mut(polygon).unwrap().set("Rect", vec![100.into(), 500.into(), 200.into(), 600.into()]);
        let shape = document.get_dictionary(polygon).unwrap().clone();
        let (ink_document, ink_id, _) = foreign_ink(|_| {});
        let mut ink = ink_document.get_dictionary(ink_id).unwrap().clone();
        ink.remove(b"AP");
        ink.remove(b"AS");
        let stroke = document.add_object((0..4_000 * 2).map(|index| Object::Real(120.0 + (index % 60) as f32)).collect::<Vec<_>>());
        ink.set("InkList", vec![Object::Reference(stroke)]);
        let mut entries = Vec::new();
        for _ in 0..40 { let mut copy = shape.clone(); copy.set("Vertices", vertices); entries.push(Object::Reference(document.add_object(copy))); }
        for _ in 0..40 { entries.push(Object::Reference(document.add_object(ink.clone()))); }
        let page = document.get_pages()[&1];
        document.get_dictionary_mut(page).unwrap().set("Annots", entries);
        let found = shapes(&document);
        assert_eq!(found.len(), 80);
        let (shape_found, ink_found) = found.split_at(40);
        assert!(shape_found.iter().any(|access| access.moving.reason == Some(BUDGET)), "the shapes spend their budget");
        assert!(ink_found.iter().all(|access| access.moving.allowed), "every drawing still reads: {:?}", ink_found.iter().find(|access| !access.moving.allowed));
    }
}
