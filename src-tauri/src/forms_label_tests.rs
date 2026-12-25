use super::*;
const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/reportlab-plain-fields.pdf");

fn with_tooltip(tooltip: Option<Object>) -> FormFields {
    let mut document = Document::load_mem(FIXTURE).unwrap();
    let form = document.catalog().unwrap().get(b"AcroForm").unwrap();
    let id = dict(&document, form).unwrap().get(b"Fields").unwrap().as_array().unwrap()[0].as_reference().unwrap();
    let field = document.get_dictionary_mut(id).unwrap();
    match tooltip { Some(value) => field.set("TU", value), None => { field.remove(b"TU"); } }
    let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap();
    FormDocument::query(&EditSession::new(bytes, 1), 1)
}

fn label(tooltip: Option<Object>) -> Option<String> {
    let fields = with_tooltip(tooltip);
    assert_eq!(fields.status, "supported", "a tooltip never refuses the form: {:?}", fields.reason);
    assert_eq!(fields.fields[0].name, "Name", "the internal name is unchanged");
    fields.fields[0].label.clone()
}

#[test]
fn a_readable_name_is_reported_beside_the_internal_name() {
    assert_eq!(label(Some(Object::string_literal("Your full name"))), Some("Your full name".into()));
    let json = serde_json::to_value(with_tooltip(Some(Object::string_literal("Your full name"))).fields.remove(0)).unwrap();
    assert_eq!((json["name"].as_str(), json["label"].as_str()), (Some("Name"), Some("Your full name")));
}

#[test]
fn control_bidi_and_invisible_characters_are_stripped_and_the_length_is_capped() {
    let hostile = "  First\u{202e}\u{2066}\u{200f}\u{61c} \u{0}name\r\n\t\u{2028}of\u{200b}\u{feff}\u{7} applicant\u{2069}  ";
    assert_eq!(label(Some(lopdf::text_string(hostile))), Some("First name of applicant".into()));
    assert_eq!(label(Some(Object::string_literal("x".repeat(MAX_LABEL_CHARS + 50)))).unwrap().chars().count(), MAX_LABEL_CHARS);
}

#[test]
fn blank_looking_characters_count_as_empty_names() {
    for blank in ["\u{3164}", "\u{2800}", "\u{115f}\u{1160}\u{ffa0}\u{34f}", "\u{200d}\u{200c} \u{fe0f}"] {
        assert_eq!(label(Some(lopdf::text_string(blank))), None, "{blank:?}");
    }
    assert_eq!(label(Some(lopdf::text_string("Fi\u{3164}rst\u{2800} \u{200d}x"))), Some("First \u{200d}x".into()));
}

#[test]
fn a_missing_empty_oversized_wrong_type_or_repeated_tooltip_gives_no_label() {
    for tooltip in [None, Some(Object::string_literal("")), Some(lopdf::text_string("\u{202e}\u{200e} ")), Some(Object::string_literal("x".repeat(MAX_LABEL_SOURCE + 1))), Some(Object::Integer(7)), Some(Object::string_literal("Name"))] {
        assert_eq!(label(tooltip), None);
    }
}
