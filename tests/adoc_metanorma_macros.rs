//! Metanorma inline macros through the AsciiDoc lanes
//! (ceradoc-ruby#754): `span:`, `term:`, `index:`, designation macros
//! (`alt:`/`admitted:`/`deprecated:`/`domain:`/`preferred:`), `lang:` and
//! `autonumber:` are read into typed CoreModel inline nodes instead of
//! staying literal paragraph text.

use serde_json::Value;

fn engine() -> ceradoc::Engine {
    ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads")
}

fn strip_source_line(v: &Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| k.as_str() != "source_line" && k.as_str() != "explicit_id")
                .map(|(k, v)| (k.clone(), strip_source_line(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(strip_source_line).collect()),
        other => other.clone(),
    }
}

fn paragraph_children(engine: &ceradoc::Engine, input: &str) -> Vec<Value> {
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let para = &core["children"][1];
    assert_eq!(para["type"], "ParagraphBlock");
    para["children"].as_array().cloned().unwrap_or_default()
}

#[test]
fn metanorma_inline_macros_become_inline_elements() {
    let engine = engine();
    let src = "= T\n\nA span:requirement[shall] B term:UCS[X] C index:foo[C] \
               D alt:foo[A] E deprecated:bar[D] F domain:baz[Z] G preferred:foo[P] \
               H lang:en[Hello] I autonumber:note[C] end.\n";
    let children = paragraph_children(&engine, src);
    let elements: Vec<&Value> = children
        .iter()
        .filter(|c| c["type"] != "TextContent")
        .collect();
    assert_eq!(elements.len(), 9, "every macro must become an element: {elements:#?}");

    // span: class list on a SpanElement
    assert_eq!(elements[0]["type"], "SpanElement");
    assert_eq!(elements[0]["content"], "shall");
    assert_eq!(
        elements[0]["element_attributes"],
        serde_json::json!([{"type": "ElementAttribute", "name": "class", "value": "requirement"}])
    );

    // term: term reference element (name,display shape of term:[name, display])
    assert_eq!(elements[1]["type"], "TermElement");
    assert_eq!(elements[1]["format_type"], "term");
    assert_eq!(elements[1]["content"], "UCS,X");

    // index: element
    assert_eq!(elements[2]["type"], "InlineElement");
    assert_eq!(elements[2]["format_type"], "index");
    assert_eq!(elements[2]["target"], "foo");
    assert_eq!(elements[2]["content"], "C");

    // designation macros
    for (element, format_type, text, target) in [
        (&elements[3], "alt", "A", "foo"),
        (&elements[4], "deprecated", "D", "bar"),
        (&elements[5], "domain", "Z", "baz"),
        (&elements[6], "preferred", "P", "foo"),
    ] {
        assert_eq!(element["type"], "TermElement");
        assert_eq!(element["format_type"], format_type);
        assert_eq!(element["content"], text);
        assert_eq!(element["target"], target);
    }

    // lang: language wrapper
    assert_eq!(elements[7]["type"], "InlineElement");
    assert_eq!(elements[7]["format_type"], "lang");
    assert_eq!(elements[7]["target"], "en");
    assert_eq!(elements[7]["content"], "Hello");

    // autonumber: marker
    assert_eq!(elements[8]["type"], "InlineElement");
    assert_eq!(elements[8]["format_type"], "autonumber");
    assert_eq!(elements[8]["target"], "note");
    assert_eq!(elements[8]["content"], "C");

    // No literal macro source survives in the paragraph text runs.
    let core = engine.parse_to_core(src).expect("parse_to_core");
    let flat = core["children"][1]["content"].as_str().unwrap_or_default();
    for literal in [
        "span:requirement",
        "term:UCS",
        "index:foo",
        "alt:foo",
        "deprecated:bar",
        "domain:baz",
        "preferred:foo",
        "lang:en",
        "autonumber:note",
    ] {
        assert!(!flat.contains(literal), "literal {literal:?} left in {flat:?}");
    }
}

#[test]
fn span_macro_keeps_a_comma_class_list_and_nested_markup() {
    let engine = engine();
    let children = paragraph_children(&engine, "= T\n\nA span:class1,class2[text] B\n");
    let span = children
        .iter()
        .find(|c| c["type"] == "SpanElement")
        .expect("SpanElement");
    assert_eq!(span["content"], "text");
    assert_eq!(
        span["element_attributes"],
        serde_json::json!([{"type": "ElementAttribute", "name": "class", "value": "class1,class2"}])
    );

    let children = paragraph_children(&engine, "= T\n\nA span:title[_Work_] B\n");
    let span = children
        .iter()
        .find(|c| c["type"] == "SpanElement")
        .expect("SpanElement");
    let nested = span["children"].as_array().expect("children");
    assert_eq!(nested.len(), 1);
    assert_eq!(nested[0]["type"], "ItalicElement");
    assert_eq!(nested[0]["content"], "Work");
}

#[test]
fn index_and_lang_macros_keep_nested_inline_markup() {
    let engine = engine();
    let children = paragraph_children(&engine, "= T\n\nA index:see[D,_E_,F] B\n");
    let index = children
        .iter()
        .find(|c| c["format_type"] == "index")
        .expect("index");
    assert_eq!(index["target"], "see");
    assert_eq!(index["content"], "D,_E_,F");
    let nested = index["children"].as_array().expect("children");
    assert!(nested.iter().any(|c| c["type"] == "ItalicElement"));

    let children = paragraph_children(&engine, "= T\n\nA lang:fr[_What_] B\n");
    let lang = children
        .iter()
        .find(|c| c["format_type"] == "lang")
        .expect("lang");
    assert_eq!(lang["target"], "fr");
    let nested = lang["children"].as_array().expect("children");
    assert!(nested.iter().any(|c| c["type"] == "ItalicElement"));
}

#[test]
fn preferred_and_admitted_short_forms_are_designations() {
    let engine = engine();
    let children = paragraph_children(
        &engine,
        "= T\n\nA preferred:[Term1] admitted:[Term2] alt:[Term3] deprecated:[Term4] domain:[Term5] B\n",
    );
    let designations: Vec<(String, String)> = children
        .iter()
        .filter(|c| c["type"] == "TermElement")
        .map(|c| {
            (
                c["format_type"].as_str().unwrap_or_default().to_string(),
                c["content"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        designations,
        vec![
            ("preferred".to_string(), "Term1".to_string()),
            ("admitted".to_string(), "Term2".to_string()),
            ("alt".to_string(), "Term3".to_string()),
            ("deprecated".to_string(), "Term4".to_string()),
            ("domain".to_string(), "Term5".to_string()),
        ]
    );
}

#[test]
fn metanorma_inline_macros_round_trip() {
    let engine = engine();
    let src = "= T\n\nA span:requirement[shall] B term:UCS[X] C index:foo[C] \
               D alt:foo[A] E lang:en[Hello] I autonumber:note[C] end.\n";
    let core = engine.parse_to_core(src).expect("parse_to_core");
    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(
        serialized.contains("span:requirement[shall]"),
        "span macro must be re-emitted:\n{serialized}"
    );
    assert!(serialized.contains("term:[UCS,X]"), "{serialized}");
    assert!(serialized.contains("index:foo[C]"), "{serialized}");
    assert!(serialized.contains("alt:foo[A]"), "{serialized}");
    assert!(serialized.contains("lang:en[Hello]"), "{serialized}");
    assert!(serialized.contains("autonumber:note[C]"), "{serialized}");

    let reparsed = engine.parse_to_core(&serialized).expect("reparse");
    assert_eq!(
        strip_source_line(&reparsed),
        strip_source_line(&core),
        "model must be stable across the round trip:\n{serialized}"
    );
}

#[test]
fn words_that_share_a_macro_prefix_stay_text() {
    let engine = engine();
    let children = paragraph_children(
        &engine,
        "= T\n\nspanning terminal indexing alternatives language numbering\n",
    );
    assert_eq!(children.len(), 1);
    assert_eq!(children[0]["type"], "TextContent");
}
