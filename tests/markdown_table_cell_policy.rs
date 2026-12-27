//! Regression coverage for ceradoc/ceradoc-ruby#704: a CoreModel table cell
//! holding nested block content is refused with the `MDTBL001` policy error
//! instead of being flattened into an empty Markdown cell.
//!
//! The policy is the Ruby Markdown spoke's
//! `Ceradoc::Markdown.guard_nested_table_cell_content!` (raised from
//! `Ceradoc::Markdown.serialize`): a cell child that is a structural
//! element, a `Block` subclass, `ListBlock`, `Table` or `Image` cannot be
//! represented by a GFM cell, so the conversion refuses with
//! `MDTBL001: Markdown table cells cannot represent nested block content`.

use serde_json::{json, Value};
use std::path::Path;

const MDTBL001: &str = ceradoc::md_transform::MDTBL001;

fn adoc_engine() -> ceradoc::Engine {
    let artifact = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("grammar/ceradoc-adoc.artifact.json"),
    )
    .expect("adoc artifact");
    ceradoc::Engine::new(&artifact).expect("engine loads")
}

/// A document holding one table whose single row holds `cells`.
fn table_document(cells: Value) -> Value {
    json!({
        "type": "DocumentElement",
        "title": "",
        "children": [
            {
                "type": "Table",
                "rows": [
                    {"type": "TableRow", "header": false, "cells": cells}
                ]
            }
        ]
    })
}

fn cell(children: Value) -> Value {
    json!({"type": "TableCell", "children": children, "header": false})
}

fn text(content: &str) -> Value {
    json!({"type": "TextContent", "text": content})
}

fn markdown(core: &Value) -> Result<String, String> {
    let model = ceradoc::md_from_core(core)?;
    ceradoc::serialize_md_model(&model)
}

#[test]
fn a_nested_list_in_a_cell_is_refused_as_mdtbl001() {
    // The issue's repro: an AsciiDoc cell whose content is a bullet list.
    let adoc = "|===\na| Extraneous matter:\n\n* organic\n* inorganic\n| 1,0\n|===\n";
    let engine = adoc_engine();

    let error = engine
        .convert_asciidoc_to_markdown(adoc)
        .expect_err("nested cell content must not convert");
    assert_eq!(error, MDTBL001);

    // The same refusal on the CoreModel -> Markdown surface.
    let core = engine.parse_to_core(adoc).expect("parse_to_core");
    assert!(nested_cell_content(&core), "the cell holds no list: {core}");
    let error = engine
        .serialize_core_to_markdown(&core)
        .expect_err("nested cell content must not serialize");
    assert_eq!(error, MDTBL001);
    assert_eq!(markdown(&core), Err(MDTBL001.to_string()));
}

#[test]
fn a_hand_built_nested_list_cell_is_refused_as_mdtbl001() {
    let list = json!({
        "type": "ListBlock",
        "marker_type": "unordered",
        "items": [
            {"type": "ListItem", "children": [text("organic")], "marker": "*"},
            {"type": "ListItem", "children": [text("inorganic")], "marker": "*"}
        ]
    });
    let core = table_document(json!([cell(json!([text("Extraneous matter:"), list]))]));
    assert_eq!(markdown(&core), Err(MDTBL001.to_string()));
}

#[test]
fn a_nested_table_in_a_cell_is_refused_as_ruby_refuses_it() {
    // Ruby's `block_cell_child?` counts a `Table` cell child, so a CoreModel
    // carrying one is refused on the Ruby lane too.
    let inner = json!({
        "type": "Table",
        "rows": [
            {"type": "TableRow", "header": false, "cells": [cell(json!([text("inner a")]))]}
        ]
    });
    let core = table_document(json!([cell(json!([text("Outer"), inner]))]));
    assert_eq!(markdown(&core), Err(MDTBL001.to_string()));
}

#[test]
fn a_nested_list_deeper_in_the_document_is_refused() {
    // The Ruby guard walks the whole document, so a table inside another
    // block is checked as well.
    let list = json!({
        "type": "ListBlock",
        "marker_type": "unordered",
        "items": [{"type": "ListItem", "children": [text("item one")], "marker": "*"}]
    });
    let core = json!({
        "type": "DocumentElement",
        "title": "",
        "children": [
            {
                "type": "AnnotationBlock",
                "annotation_type": "NOTE",
                "children": [
                    {
                        "type": "Table",
                        "rows": [
                            {"type": "TableRow", "header": false, "cells": [cell(json!([list]))]}
                        ]
                    }
                ]
            }
        ]
    });
    assert_eq!(markdown(&core), Err(MDTBL001.to_string()));
}

#[test]
fn a_cell_with_inline_content_only_still_converts() {
    // A header row plus a data row, all cells inline-only. Cell content is
    // flattened to plain text by the from_core transform, as on the Ruby lane.
    let core = json!({
        "type": "DocumentElement",
        "title": "",
        "children": [
            {
                "type": "Table",
                "rows": [
                    {
                        "type": "TableRow",
                        "header": true,
                        "cells": [
                            cell(json!([text("plain cell")])),
                            cell(json!([
                                text("bold "),
                                {"type": "BoldElement", "children": [], "content": "text"},
                                {"type": "FootnoteElement", "children": [], "content": "a note"}
                            ]))
                        ]
                    },
                    {
                        "type": "TableRow",
                        "header": false,
                        "cells": [cell(json!([text("1,0")])), cell(json!([text("x")]))]
                    }
                ]
            }
        ]
    });
    assert_eq!(
        markdown(&core).expect("inline-only cells convert"),
        "| plain cell | bold texta note |\n| --- | --- |\n| 1,0 | x |"
    );

    // AsciiDoc bytes-in/bytes-out for the same shape.
    let engine = adoc_engine();
    let adoc = "|===\n| *bold* text\n| 1,0\n|===\n";
    assert_eq!(
        engine.convert_asciidoc_to_markdown(adoc).expect("converts"),
        "| bold text |\n| --- |\n| 1,0 |"
    );
}

/// Whether any table cell in the document holds nested block content (the
/// Ruby `nested_table_cell_content?` question, for the test's own sake).
fn nested_cell_content(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(nested_cell_content),
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("TableCell") {
                let blocks = map
                    .get("children")
                    .and_then(Value::as_array)
                    .map(|children| {
                        children.iter().any(|child| {
                            matches!(
                                child.get("type").and_then(Value::as_str),
                                Some("ListBlock") | Some("Table") | Some("ParagraphBlock")
                            )
                        })
                    })
                    .unwrap_or(false);
                if blocks {
                    return true;
                }
            }
            map.values().any(nested_cell_content)
        }
        _ => false,
    }
}
