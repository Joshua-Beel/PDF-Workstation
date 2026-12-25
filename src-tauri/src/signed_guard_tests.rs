use super::is_signed;
use crate::editor::{CropBox, EditSession, PageEdit};
use lopdf::{dictionary, Dictionary, Document, Object, Stream};

fn sample() -> Document { Document::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/welcome.pdf")).unwrap() }

/// The sample with an interactive form whose `/Fields` are `fields`.
fn with_form(document: &mut Document, fields: Vec<Object>, extra: Dictionary) {
    let mut form = dictionary! { "Fields" => fields };
    form.extend(&extra);
    document.catalog_mut().unwrap().set("AcroForm", form);
}

fn signature() -> Dictionary { dictionary! { "Filter" => "Adobe.PPKLite", "Contents" => Object::string_literal("synthetic") } }

fn typed_signature() -> Dictionary { let mut value = signature(); value.set("Type", "Sig"); value }

/// Every way a signed file can say so. None of these holds a real signature.
fn signed_files() -> Vec<(&'static str, Document)> {
    let mut files: Vec<(&'static str, Document)> = Vec::new();
    let mut add = |name: &'static str, change: &dyn Fn(&mut Document)| { let mut document = sample(); change(&mut document); files.push((name, document)); };

    add("signature as its own object", &|d| {
        let value = d.add_object(typed_signature());
        let field = d.add_object(dictionary! { "FT" => "Sig", "T" => Object::string_literal("s"), "V" => value });
        with_form(d, vec![field.into()], dictionary! {});
    });
    add("signature written directly in /V", &|d| {
        let field = d.add_object(dictionary! { "FT" => "Sig", "T" => Object::string_literal("s"), "V" => typed_signature() });
        with_form(d, vec![field.into()], dictionary! {});
    });
    add("direct signature with only a byte range", &|d| {
        let mut value = signature();
        value.set("ByteRange", vec![0.into(), 1.into(), 2.into(), 3.into()]);
        let field = d.add_object(dictionary! { "T" => Object::string_literal("s"), "V" => value });
        with_form(d, vec![field.into()], dictionary! {});
    });
    add("untyped signature object", &|d| {
        let value = d.add_object(signature());
        let field = d.add_object(dictionary! { "FT" => "Sig", "V" => value });
        with_form(d, vec![field.into()], dictionary! {});
    });
    add("field and signature both direct in the form", &|d| with_form(d, vec![dictionary! { "FT" => "Sig", "V" => typed_signature() }.into()], dictionary! {}));
    add("value inherited from the parent field", &|d| {
        let parent = d.new_object_id();
        let kid = d.add_object(dictionary! { "FT" => "Sig", "Parent" => parent });
        d.objects.insert(parent, dictionary! { "T" => Object::string_literal("s"), "V" => signature(), "Kids" => vec![kid.into()] }.into());
        with_form(d, vec![parent.into()], dictionary! {});
    });
    add("field type inherited from the parent field", &|d| {
        let parent = d.new_object_id();
        let kid = d.add_object(dictionary! { "T" => Object::string_literal("s"), "V" => signature(), "Parent" => parent });
        d.objects.insert(parent, dictionary! { "FT" => "Sig", "Kids" => vec![kid.into()] }.into());
        with_form(d, vec![parent.into()], dictionary! {});
    });
    add("field type inherited over two levels", &|d| {
        let (top, middle) = (d.new_object_id(), d.new_object_id());
        let kid = d.add_object(dictionary! { "V" => signature(), "Parent" => middle });
        d.objects.insert(middle, dictionary! { "Parent" => top, "Kids" => vec![kid.into()] }.into());
        d.objects.insert(top, dictionary! { "FT" => "Sig", "Kids" => vec![middle.into()] }.into());
        with_form(d, vec![top.into()], dictionary! {});
    });
    add("field type inherited by a child without /Parent", &|d| {
        let kid = d.add_object(dictionary! { "V" => signature() });
        let parent = d.add_object(dictionary! { "FT" => "Sig", "Kids" => vec![kid.into()] });
        with_form(d, vec![parent.into()], dictionary! {});
    });
    add("field type inherited by a direct child", &|d| {
        let parent = d.add_object(dictionary! { "FT" => "Sig", "Kids" => vec![dictionary! { "V" => signature() }.into()] });
        with_form(d, vec![parent.into()], dictionary! {});
    });
    add("child list held in its own object", &|d| {
        let kid = d.add_object(dictionary! { "V" => signature() });
        let kids = d.add_object(vec![kid.into()]);
        let parent = d.add_object(dictionary! { "FT" => "Sig", "Kids" => kids });
        with_form(d, vec![parent.into()], dictionary! {});
    });
    add("field type held in its own object", &|d| {
        let kind = d.add_object(Object::Name(b"Sig".to_vec()));
        let field = d.add_object(dictionary! { "FT" => kind, "V" => signature() });
        with_form(d, vec![field.into()], dictionary! {});
    });
    add("dictionary type held in its own object", &|d| {
        let kind = d.add_object(Object::Name(b"Sig".to_vec()));
        d.add_object(dictionary! { "Type" => kind });
    });
    add("value that cannot be read", &|d| {
        let field = d.add_object(dictionary! { "FT" => "Sig", "V" => Object::Reference((900_000, 0)) });
        with_form(d, vec![field.into()], dictionary! {});
    });
    add("document time stamp", &|d| { d.add_object(dictionary! { "Type" => "DocTimeStamp" }); });
    add("direct document time stamp", &|d| {
        let field = d.add_object(dictionary! { "V" => dictionary! { "Type" => "DocTimeStamp" } });
        with_form(d, vec![field.into()], dictionary! {});
    });
    add("signature inside an array", &|d| { d.add_object(vec![Object::Array(vec![typed_signature().into()])]); });
    add("signature inside a stream dictionary", &|d| { d.add_object(Stream::new(dictionary! { "Extra" => typed_signature() }, Vec::new())); });
    add("append-only signature flags", &|d| with_form(d, vec![], dictionary! { "SigFlags" => 3 }));
    add("append-only flags held in their own object", &|d| { let flags = d.add_object(2); with_form(d, vec![], dictionary! { "SigFlags" => flags }); });
    add("unreadable signature flags", &|d| with_form(d, vec![], dictionary! { "SigFlags" => Object::string_literal("3") }));
    add("certification permissions", &|d| { let value = d.add_object(signature()); d.catalog_mut().unwrap().set("Perms", dictionary! { "DocMDP" => value }); });
    add("usage rights permissions", &|d| { let value = d.add_object(signature()); let perms = d.add_object(dictionary! { "UR3" => value }); d.catalog_mut().unwrap().set("Perms", perms); });
    add("permissions dictionary the catalog does not name", &|d| { d.add_object(dictionary! { "DocMDP" => signature() }); });
    for (name, method) in [("certification transform", "DocMDP"), ("usage rights transform", "UR"), ("newer usage rights transform", "UR3"), ("field lock transform", "FieldMDP")] {
        add(name, &|d| { d.add_object(dictionary! { "Reference" => vec![dictionary! { "TransformMethod" => method }.into()] }); });
    }
    files
}

/// Files that are not signed and must stay editable, an empty signature field among them.
fn unsigned_files() -> Vec<(&'static str, Document)> {
    let mut files: Vec<(&'static str, Document)> = vec![("sample", sample())];
    let mut add = |name: &'static str, change: &dyn Fn(&mut Document)| { let mut document = sample(); change(&mut document); files.push((name, document)); };
    add("empty signature field", &|d| {
        let field = d.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => Object::string_literal("s"), "Rect" => vec![0.into(); 4] });
        with_form(d, vec![field.into()], dictionary! { "SigFlags" => 1 });
    });
    add("empty signature field with null values", &|d| {
        let null = d.add_object(Object::Null);
        let first = d.add_object(dictionary! { "FT" => "Sig", "V" => Object::Null });
        let second = d.add_object(dictionary! { "FT" => "Sig", "V" => null });
        with_form(d, vec![first.into(), second.into()], dictionary! { "SigFlags" => Object::Null });
    });
    add("empty signature field with a field lock", &|d| {
        let field = d.add_object(dictionary! { "FT" => "Sig", "Lock" => dictionary! { "Type" => "SigFieldLock", "Action" => "All" }, "SV" => dictionary! { "Type" => "SV" } });
        with_form(d, vec![field.into()], dictionary! { "SigFlags" => 1 });
    });
    add("filled text field next to an empty signature field", &|d| {
        let parent = d.new_object_id();
        let text = d.add_object(dictionary! { "FT" => "Tx", "V" => Object::string_literal("Sig"), "Parent" => parent });
        let empty = d.add_object(dictionary! { "FT" => "Sig", "Parent" => parent });
        d.objects.insert(parent, dictionary! { "T" => Object::string_literal("group"), "Kids" => vec![text.into(), empty.into()] }.into());
        with_form(d, vec![parent.into()], dictionary! { "SigFlags" => 1 });
    });
    add("a font named like a permissions entry", &|d| { d.add_object(dictionary! { "Font" => dictionary! { "UR" => dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" } } }); });
    add("a text field below a signature field that has its own type", &|d| {
        let text = d.add_object(dictionary! { "FT" => "Tx", "V" => Object::string_literal("x") });
        let parent = d.add_object(dictionary! { "FT" => "Sig", "Kids" => vec![text.into()] });
        with_form(d, vec![parent.into()], dictionary! {});
    });
    add("looping field parents", &|d| {
        let (a, b) = (d.new_object_id(), d.new_object_id());
        d.objects.insert(a, dictionary! { "FT" => "Sig", "Parent" => b, "Kids" => vec![b.into()] }.into());
        d.objects.insert(b, dictionary! { "Parent" => a, "Kids" => vec![a.into()] }.into());
    });
    files
}

fn bytes(document: &mut Document) -> Vec<u8> { let mut bytes = Vec::new(); document.save_to(&mut bytes).unwrap(); bytes }

#[test]
fn signed_files_are_recognised_in_every_form() {
    let missed = signed_files().into_iter().filter(|(_, document)| !is_signed(document)).map(|(name, _)| name).collect::<Vec<_>>();
    assert!(missed.is_empty(), "not recognised: {missed:?}");
    // The same after a save and a load, which is how the app sees them.
    let missed = signed_files().into_iter().filter_map(|(name, mut document)| (!is_signed(&Document::load_mem(&bytes(&mut document)).unwrap())).then_some(name)).collect::<Vec<_>>();
    assert!(missed.is_empty(), "not recognised after a load: {missed:?}");
}

#[test]
fn unsigned_files_and_empty_signature_fields_stay_editable() {
    for (name, mut document) in unsigned_files() {
        assert!(!is_signed(&document), "{name}");
        let mut session = EditSession::new(bytes(&mut document), 6);
        session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap_or_else(|error| panic!("{name}: {error}"));
        session.export(None).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
}

#[test]
fn signed_files_refuse_rotate_crop_comments_forms_and_save_without_a_change() {
    let crop = CropBox { left: 30.0, bottom: 60.0, right: 590.0, top: 780.0 };
    for (name, mut document) in signed_files() {
        let source = bytes(&mut document);
        let mut session = EditSession::new(source.clone(), 6);
        let plan = session.plan.clone();
        let refused = |error: String| assert!(error.contains("Signed or certified"), "{name}: {error}");
        refused(session.apply(PageEdit::Rotate { pages: vec![0], clockwise: true }).unwrap_err());
        refused(session.apply(PageEdit::Crop { page: 0, crop }).unwrap_err());
        refused(session.export(None).unwrap_err());
        refused(session.page_image_export_guard().unwrap_err());
        refused(crate::comments::read_owned(&Document::load_mem(&source).unwrap()).err().unwrap());
        assert!(crate::forms::FormDocument::parse(&session).is_err(), "{name}: form filling");
        assert_eq!((session.plan.clone(), session.revision, session.dirty()), (plan, 0, false), "{name}");
        assert_eq!(session.source, source, "{name}");
    }
}
