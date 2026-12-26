//! Regression coverage for the three engine defects in ceradoc-rs#32:
//! canonical HTML inline content, nested Markdown lists, and citations in
//! the AsciiDoc and Markdown lanes.

use serde_json::Value;

fn find_nodes<'a>(value: &'a Value, type_name: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(type_name) {
                out.push(value);
            }
            for child in map.values() {
                find_nodes(child, type_name, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                find_nodes(item, type_name, out);
            }
        }
        _ => {}
    }
}

fn nodes<'a>(value: &'a Value, type_name: &str) -> Vec<&'a Value> {
    let mut out = Vec::new();
    find_nodes(value, type_name, &mut out);
    out
}

fn find_model<'a>(value: &'a Value, model: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            if map.get("model").and_then(Value::as_str) == Some(model) {
                out.push(value);
            }
            for child in map.values() {
                find_model(child, model, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                find_model(item, model, out);
            }
        }
        _ => {}
    }
}

fn models<'a>(value: &'a Value, model: &str) -> Vec<&'a Value> {
    let mut out = Vec::new();
    find_model(value, model, &mut out);
    out
}

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "windows")))]
#[test]
fn html_strong_and_emphasis_carry_content_and_reach_markdown() {
    let core = ceradoc::html::html_to_core(
        "<p>hello <strong>world</strong> and <em>soft</em></p>",
    )
    .expect("html_to_core");
    let bold = nodes(&core, "BoldElement");
    assert_eq!(bold.len(), 1);
    assert_eq!(bold[0]["content"], "world");
    let italic = nodes(&core, "ItalicElement");
    assert_eq!(italic.len(), 1);
    assert_eq!(italic[0]["content"], "soft");

    let md = ceradoc::md_from_core(&core).expect("md_from_core");
    assert_eq!(
        ceradoc::serialize_md_model(&md).expect("serialize"),
        "hello **world** and *soft*"
    );

    // The Ruby HTML lane's canonical shape: flat text in `content` plus the
    // structured subtree in `nested_elements`.
    let ruby_shape = serde_json::json!({
        "type": "DocumentElement",
        "children": [
            {
                "type": "ParagraphBlock",
                "content": "hello world",
                "children": [
                    {"type": "TextContent", "text": "hello "},
                    {
                        "type": "BoldElement",
                        "content": "world",
                        "nested_elements": [
                            {"type": "TextElement", "content": "world"}
                        ]
                    }
                ]
            }
        ]
    });
    let md_shape = ceradoc::md_from_core(&ruby_shape).expect("md_from_core");
    assert_eq!(
        ceradoc::serialize_md_model(&md_shape).expect("serialize"),
        "hello **world**"
    );

    // A legacy node that only carries the structured subtree still renders.
    let legacy = serde_json::json!({
        "type": "DocumentElement",
        "children": [
            {
                "type": "ParagraphBlock",
                "children": [
                    {
                        "type": "BoldElement",
                        "content": "",
                        "nested_elements": [
                            {"type": "TextElement", "content": "legacy"}
                        ]
                    }
                ]
            }
        ]
    });
    let md_legacy = ceradoc::md_from_core(&legacy).expect("md_from_core");
    assert_eq!(
        ceradoc::serialize_md_model(&md_legacy).expect("serialize"),
        "**legacy**"
    );
}

#[test]
fn parsed_nested_markdown_list_survives_every_layer() {
    let source = "- a\n    - b\n        - c\n- d\n";
    let model = ceradoc::parse_markdown(source).expect("parse_markdown");
    let list = models(&model, "List");
    assert_eq!(list.len(), 3, "{model}");
    let outer = list[0];
    let items = outer["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    let nested = &items[0]["sublist"];
    assert_eq!(nested["model"], "List");
    let nested_items = nested["items"].as_array().expect("nested items");
    assert_eq!(nested_items.len(), 1);
    assert_eq!(nested_items[0]["text"], "b");
    assert_eq!(nested_items[0]["sublist"]["model"], "List");
    assert_eq!(
        nested_items[0]["sublist"]["items"][0]["text"],
        "c"
    );

    let core = ceradoc::md_to_core(&model).expect("md_to_core");
    let blocks = nodes(&core, "ListBlock");
    assert_eq!(blocks.len(), 3);
    let core_items = blocks[0]["items"].as_array().expect("items");
    assert_eq!(core_items.len(), 2);
    assert_eq!(core_items[0]["nested_list"]["type"], "ListBlock");
    assert_eq!(
        core_items[0]["nested_list"]["items"][0]["nested_list"]["items"][0]["content"],
        "c"
    );

    let back = ceradoc::md_from_core(&core).expect("md_from_core");
    assert_eq!(
        ceradoc::serialize_md_model(&back).expect("serialize"),
        "- a\n    - b\n        - c\n- d"
    );
}

#[test]
fn two_space_nested_markdown_list_round_trips_as_nested() {
    let source = "* First\n  * Second\n    * Third\n* Last\n";
    let model = ceradoc::parse_markdown(source).expect("parse_markdown");
    let list = models(&model, "List");
    let outer_items = list[0]["items"].as_array().expect("items");
    assert_eq!(outer_items.len(), 2);
    assert_eq!(outer_items[0]["text"], "First");
    assert_eq!(
        outer_items[0]["sublist"]["items"][0]["text"],
        "Second"
    );
    assert_eq!(
        outer_items[0]["sublist"]["items"][0]["sublist"]["items"][0]["text"],
        "Third"
    );

    let core = ceradoc::md_to_core(&model).expect("md_to_core");
    let back = ceradoc::md_from_core(&core).expect("md_from_core");
    assert_eq!(
        ceradoc::serialize_md_model(&back).expect("serialize"),
        "- First\n    - Second\n        - Third\n- Last"
    );
}

#[test]
fn asciidoc_citation_parses_transforms_and_serializes() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine");
    let source = "See cite:[a,b,locator=p.~3,prefix=see,suffix=and the corrigendum].\n";

    let model = engine.parse("document", source).expect("parse adoc");
    let citations = models(&model, "Inline::Citation");
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0]["keys"], serde_json::json!(["a", "b"]));
    assert_eq!(citations[0]["locator"], "p.~3");
    assert_eq!(citations[0]["prefix"], "see");
    assert_eq!(citations[0]["suffix"], "and the corrigendum");

    let core = engine.parse_to_core(source).expect("parse_to_core");
    let citation_nodes = nodes(&core, "CitationElement");
    assert_eq!(citation_nodes.len(), 1);
    let citation = citation_nodes[0];
    assert_eq!(citation["keys"], serde_json::json!(["a", "b"]));
    assert_eq!(citation["locator"], "p.~3");
    assert_eq!(citation["prefix"], "see");
    assert_eq!(citation["suffix"], "and the corrigendum");
    assert_eq!(citation["content"], "a,b");
    let paragraph = nodes(&core, "ParagraphBlock")[0];
    assert_eq!(paragraph["content"], "See a,b.");
    assert_eq!(nodes(&core, "CrossReferenceElement").len(), 0);
    let edges = citation["edges"].as_array().expect("edges");
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0]["kind"], "citation");
    assert_eq!(edges[0]["address"]["scheme"], "anchor");
    assert_eq!(edges[0]["address"]["target"], "a");
    assert_eq!(edges[0]["address"]["fragment"], "p.~3");
    assert_eq!(edges[0]["options"]["type"], "CitationOptions");

    let adoc = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(
        adoc.contains(
            "cite:[a,b,locator=p.~3,prefix=see,suffix=and the corrigendum]"
        ),
        "{adoc}"
    );
    let reparsed = engine.parse_to_core(&adoc).expect("reparse");
    assert_eq!(reparsed, core);
}

#[test]
fn markdown_citation_parses_transforms_and_serializes() {
    let source = "See cite:[ISO712,locator=p. 3,prefix=see].\n";
    let model = ceradoc::parse_markdown(source).expect("parse md");
    let citations = models(&model, "Citation");
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0]["keys"], serde_json::json!(["ISO712"]));
    assert_eq!(citations[0]["locator"], "p. 3");
    assert_eq!(citations[0]["prefix"], "see");

    let core = ceradoc::md_to_core(&model).expect("md_to_core");
    let citation_nodes = nodes(&core, "CitationElement");
    assert_eq!(citation_nodes.len(), 1);
    let citation = citation_nodes[0];
    assert_eq!(citation["keys"], serde_json::json!(["ISO712"]));
    assert_eq!(citation["locator"], "p. 3");
    assert_eq!(citation["prefix"], "see");
    let edges = citation["edges"].as_array().expect("edges");
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0]["kind"], "citation");
    assert_eq!(edges[0]["address"]["target"], "ISO712");
    assert_eq!(edges[0]["address"]["fragment"], "p. 3");

    let back = ceradoc::md_from_core(&core).expect("md_from_core");
    let md = ceradoc::serialize_md_model(&back).expect("serialize");
    assert_eq!(md, "See cite:[ISO712,locator=p. 3,prefix=see].");
    let reparsed = ceradoc::md_to_core(&ceradoc::parse_markdown(&md).expect("reparse"));
    assert_eq!(reparsed.expect("md_to_core"), core);
}

#[test]
fn citation_round_trips_between_asciidoc_and_markdown() {
    let ascii_source = "Cite cite:[a,b,locator=p.~3,prefix=see,suffix=more].\n";
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine");
    let core = engine.parse_to_core(ascii_source).expect("adoc core");
    let markdown = engine
        .serialize_core_to_markdown(&core)
        .expect("core -> markdown");
    assert!(
        markdown.contains("cite:[a,b,locator=p.~3,prefix=see,suffix=more]"),
        "{markdown}"
    );

    let md_model = ceradoc::parse_markdown(&markdown).expect("md parse");
    let md_core = ceradoc::md_to_core(&md_model).expect("md core");
    let citations = nodes(&md_core, "CitationElement");
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0]["keys"], serde_json::json!(["a", "b"]));
    assert_eq!(citations[0]["locator"], "p.~3");
    assert_eq!(citations[0]["prefix"], "see");
    assert_eq!(citations[0]["suffix"], "more");
}
