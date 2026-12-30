//! Inline anchors, AsciiDoc index terms, the `{{concept}}` and `inherit:`
//! macros and typed section-title children through the AsciiDoc CoreModel
//! (metanorma/mxg#66: the Metanorma syntax is read by the parser).

use serde_json::Value;

fn engine() -> ceradoc::Engine {
    ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads")
}

fn parse(engine: &ceradoc::Engine, input: &str) -> Value {
    engine.parse_to_core(input).expect("parse_to_core")
}

fn find_type<'a>(value: &'a Value, wanted: &str) -> Option<&'a Value> {
    match value {
        Value::Array(items) => items.iter().find_map(|item| find_type(item, wanted)),
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(wanted) {
                return Some(value);
            }
            map.values().find_map(|item| find_type(item, wanted))
        }
        _ => None,
    }
}

fn types_of<'a>(value: &'a Value, key: &str) -> Vec<&'a str> {
    value[key]
        .as_array()
        .expect(key)
        .iter()
        .filter_map(|c| c["type"].as_str())
        .collect()
}

/// The first paragraph of the first section: the paragraph after `== S`.
fn section_paragraph(core: &Value) -> &Value {
    let section = find_type(core, "SectionElement").expect("section");
    section["children"]
        .as_array()
        .expect("section children")
        .iter()
        .find(|c| c["type"] == "ParagraphBlock")
        .expect("paragraph")
}

#[test]
fn section_title_carries_typed_inline_children() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n== AnyFeature (from <<iso19109>>)\n\ntext\n",
    );
    let section = find_type(&core, "SectionElement").expect("section");
    assert_eq!(section["title"], "AnyFeature (from <<iso19109>>)");
    assert_eq!(
        types_of(section, "title_children"),
        vec!["TextContent", "CrossReferenceElement", "TextContent"]
    );
    let xref = &section["title_children"][1];
    assert_eq!(xref["target"], "iso19109");

    // A plain title carries only its text child.
    let plain = parse(&engine, "= T\n\n== Plain title\n\ntext\n");
    let section = find_type(&plain, "SectionElement").expect("section");
    assert_eq!(types_of(section, "title_children"), vec!["TextContent"]);
    assert_eq!(section["title_children"][0]["text"], "Plain title");
}

#[test]
fn document_title_carries_typed_inline_children() {
    let core = parse(&engine(), "= Spec (see <<iso19109>>)\n\ntext\n");
    let header = find_type(&core, "HeaderElement").expect("header");
    assert_eq!(
        types_of(header, "title_children"),
        vec!["TextContent", "CrossReferenceElement", "TextContent"]
    );
    assert_eq!(header["title_children"][1]["target"], "iso19109");
}

#[test]
fn inline_anchor_inside_emphasis_keeps_the_surrounding_text() {    let core = parse(
        &engine(),
        "= T\n\n== S\n\nbefore *bold [[mark]] text* after\n",
    );
    let bold = find_type(&core, "BoldElement").expect("bold element");
    assert_eq!(bold["content"], "bold [[mark]] text");
    assert_eq!(
        types_of(bold, "children"),
        vec!["TextContent", "InlineElement", "TextContent"]
    );
    let anchor = &bold["children"][1];
    assert_eq!(anchor["format_type"], "anchor");
    assert_eq!(anchor["target"], "mark");
    assert_eq!(bold["children"][0]["text"], "bold ");
    assert_eq!(bold["children"][2]["text"], " text");

    let paragraph = section_paragraph(&core);
    assert_eq!(
        types_of(paragraph, "children"),
        vec!["TextContent", "BoldElement", "TextContent"]
    );
    assert_eq!(paragraph["children"][0]["text"], "before ");
    assert_eq!(paragraph["children"][2]["text"], " after");
}

#[test]
fn stem_inside_emphasis_keeps_the_surrounding_text() {
    let core = parse(&engine(), "= T\n\n== S\n\na *b stem:[m * n] c* d\n");
    let bold = find_type(&core, "BoldElement").expect("bold element");
    assert_eq!(types_of(bold, "children"), vec!["TextContent", "StemElement", "TextContent"]);
    assert_eq!(bold["children"][2]["text"], " c");
}

#[test]
fn index_terms_are_typed_inline_elements() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n== S\n\nA ((visible term)) B (((concealed term))) C index-range:see[range] D index:see[primary,target] E ((second (stem:[m]))) end.\n",
    );
    let paragraph = section_paragraph(&core);
    let elements: Vec<&Value> = paragraph["children"]
        .as_array()
        .expect("children")
        .iter()
        .filter(|c| c["type"] == "InlineElement")
        .collect();
    assert_eq!(elements.len(), 5, "every index term is an element: {elements:#?}");

    assert_eq!(elements[0]["format_type"], "index-visible");
    assert_eq!(elements[0]["content"], "visible term");
    assert_eq!(elements[1]["format_type"], "index-concealed");
    assert_eq!(elements[1]["content"], "concealed term");
    assert_eq!(elements[2]["format_type"], "index-range");
    assert_eq!(elements[2]["target"], "see");
    assert_eq!(elements[2]["content"], "range");
    assert_eq!(elements[3]["format_type"], "index");
    assert_eq!(elements[3]["target"], "see");
    assert_eq!(elements[4]["format_type"], "index-visible");
    assert_eq!(elements[4]["content"], "second (stem:[m])");

    // The visible term keeps its text; the concealed one leaves no text.
    let text: String = paragraph["children"]
        .as_array()
        .expect("children")
        .iter()
        .filter(|c| c["type"] == "TextContent")
        .filter_map(|c| c["text"].as_str())
        .collect();
    assert_eq!(text, "A  B  C  D  E  end.");
}

#[test]
fn concept_and_inherit_macros_are_typed_inline_elements() {
    let core = parse(
        &engine(),
        "= T\n\n== S\n\nA {{term,display}} B inherit:[<<ref1>>] end.\n",
    );
    let paragraph = section_paragraph(&core);
    let elements: Vec<&Value> = paragraph["children"]
        .as_array()
        .expect("children")
        .iter()
        .filter(|c| c["type"] != "TextContent")
        .collect();
    assert_eq!(elements.len(), 2, "both macros are elements: {elements:#?}");

    assert_eq!(elements[0]["type"], "TermElement");
    assert_eq!(elements[0]["format_type"], "term");
    assert_eq!(elements[0]["content"], "term,display");

    assert_eq!(elements[1]["type"], "InlineElement");
    assert_eq!(elements[1]["format_type"], "inherit");
    assert_eq!(elements[1]["content"], "<<ref1>>");
    assert_eq!(
        types_of(elements[1], "children"),
        vec!["CrossReferenceElement"]
    );
}

#[test]
fn a_delimited_block_paragraph_with_a_block_header_keeps_its_anchor() {
    let core = parse(
        &engine(),
        "= T\n\n[NOTE]\n====\n[[_note_anchor]]\nNote text here.\n====\n",
    );
    let note = find_type(&core, "AnnotationBlock").expect("note");
    let children = note["children"].as_array().expect("note children");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0]["type"], "ParagraphBlock");
    assert_eq!(children[0]["id"], "_note_anchor");
    assert_eq!(children[0]["content"], "Note text here.");
}

#[test]
fn inline_constructs_serialize_back_to_asciidoc() {
    let engine = engine();
    let cases = [
        (
            "A ((visible term)) B (((concealed term))) C index-range:see[range] D index:see[primary,target] end.\n",
            "((visible term))",
        ),
        (
            "A ((visible term)) B (((concealed term))) C index-range:see[range] D index:see[primary,target] end.\n",
            "(((concealed term)))",
        ),
        (
            "A ((visible term)) B (((concealed term))) C index-range:see[range] D index:see[primary,target] end.\n",
            "index-range:see[range]",
        ),
        (
            "A ((visible term)) B (((concealed term))) C index-range:see[range] D index:see[primary,target] end.\n",
            "index:see[primary,target]",
        ),
        ("A {{term,display}} B inherit:[<<ref1>>] end.\n", "term:[term,display]"),
        ("A {{term,display}} B inherit:[<<ref1>>] end.\n", "inherit:[<<ref1>>]"),
        (
            "* `Inline::Anchor` - Cross-reference target (`[[id]]`)\n",
            "(`[[id]]`)",
        ),
        ("* [[[ref10,9]]], Standard No I.C.C 167.\n", "[[[ref10,9]]]"),
    ];
    for (body, needle) in cases {
        let input = format!("= T\n\n== S\n\n{body}");
        let core = parse(&engine, &input);
        let adoc = engine.serialize_core_to_adoc(&core).expect("serialize");
        assert!(adoc.contains(needle), "expected {needle:?} in {adoc:?}");
        // The serialized form is a fixed point of parse + serialize.
        let again = parse(&engine, &adoc);
        let adoc2 = engine.serialize_core_to_adoc(&again).expect("serialize");
        assert_eq!(adoc, adoc2, "serialized form is not a fixed point for {body:?}");
    }
}
