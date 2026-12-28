//! A table cell's wrapped paragraph: the AsciiDoc serializer must spell the
//! cell text the way Ruby's `Ceradoc::AsciiDoc::Serializer` does, and neither
//! may lose a continuation line's indentation
//! (ceradoc/ceradoc-rs#44).
//!
//! Ruby's `Serializers::TableCell#to_adoc` passes single-string cell content
//! through `Ceradoc.strip_unicode`, whose contract is string-**edge** trimming
//! (`\A`/`\z`): the run at the very start and the very end of the string go,
//! and nothing else. Anchoring those `sub`s at a line instead (`^`/`$`) fires
//! on the first line that carries a run — for a wrapped cell paragraph, its
//! first continuation line — so the serializer eats indentation the parser
//! read, and serializing then re-parsing changes the CoreModel. The
//! line-anchored spelling was mirrored from Ruby in ceradoc/ceradoc-rs#45;
//! this file pins the edge-anchored rule that replaces it, in both runtimes.
//!
//! Raw strings are flush-left on purpose: a backslash-newline continuation
//! would eat the very indentation these fixtures are about.

use ceradoc::Engine;

fn engine() -> Engine {
    Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads")
}

const WRAPPED_CELL: &str = r#"[cols="2,3"]
|===
| Corpus | Status

| `ceradoc/spec/fixtures/`
| Not canonical, by design: these are parser inputs that exercise
  non-canonical spellings. For reStructuredText the formatter
  already agrees with the serializer output exactly
  (`fmt(x) == serialize(parse(x))`).
|===
"#;

// `Ceradoc::AsciiDoc::Serializer.serialize(FromCoreModel(core))` in Ruby,
// with `Ceradoc.strip_unicode` edge-anchored: every continuation line keeps
// the two spaces the source gave it. The column specification is written back
// on the block attribute line (ceradoc-ruby#727).
const WRAPPED_CELL_EXPECTED: &str = concat!(
    "\n\n",
    r#"[cols="2,3"]
|===
| Corpus | Status

| `ceradoc/spec/fixtures/` | Not canonical, by design: these are parser inputs that exercise
  non-canonical spellings. For reStructuredText the formatter
  already agrees with the serializer output exactly
  (`fmt(x) == serialize(parse(x))`).
|===
"#
);

#[test]
fn table_cell_keeps_every_continuation_lines_indentation() {
    let actual = engine().to_adoc(WRAPPED_CELL).expect("to_adoc");
    assert_eq!(actual, WRAPPED_CELL_EXPECTED);
}

#[test]
fn wrapped_table_cell_survives_parse_serialize_parse() {
    let engine = engine();
    let once = engine.to_adoc(WRAPPED_CELL).expect("to_adoc");
    // The cell text the re-parse reads back still carries the indentation, so
    // the CoreModel is unchanged — the property the line-anchored rule broke.
    let reparsed = engine.parse_to_core(&once).expect("re-parse");
    let mut texts = Vec::new();
    collect_text_content(&reparsed, &mut texts);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("exercise\n  non-canonical")),
        "re-parsed TextContent values: {texts:?}"
    );
    // And serialization is a fixed point of parse + serialize.
    assert_eq!(engine.to_adoc(&once).expect("to_adoc again"), once);
}

fn collect_text_content(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if map.get("type").and_then(|v| v.as_str()) == Some("TextContent") {
                if let Some(text) = map.get("text").and_then(|v| v.as_str()) {
                    out.push(text.to_string());
                }
            }
            for child in map.values() {
                collect_text_content(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_text_content(item, out);
            }
        }
        _ => {}
    }
}

#[test]
fn cell_content_edges_are_still_stripped() {
    // A cell whose own content opens and closes with space separators: those
    // runs are the string's edges, so they go (Ruby: `"  padded cell  "`
    // serializes to `"| padded cell"`).
    let cell = serde_json::json!({
        "model": "TableCell",
        "content": ["  padded cell  "],
    });
    assert_eq!(
        ceradoc::adoc_serialize::serialize_adoc_model(&cell).expect("serialize"),
        "| padded cell"
    );

    // Interior line indentation is not an edge, so it stays.
    let wrapped = serde_json::json!({
        "model": "TableCell",
        "content": ["line one\n  line two"],
    });
    assert_eq!(
        ceradoc::adoc_serialize::serialize_adoc_model(&wrapped).expect("serialize"),
        "| line one\n  line two"
    );
}

const PARAGRAPH_AND_LITERAL: &str = r#"A paragraph whose continuation line is indented
  keeps its leading whitespace outside a table.

[literal]
----
indented
  stays
----
"#;

// Ruby's serialization of the same input: the paragraph folds its
// continuation into the running line (indentation kept), and the literal
// block's lines are byte-identical. Neither goes through `strip_unicode`.
const PARAGRAPH_AND_LITERAL_EXPECTED: &str = concat!(
    "A paragraph whose continuation line is indented",
    "   keeps its leading whitespace outside a table.\n\n",
    r#"[source]
----
indented
  stays
----
"#,
    "\n"
);

#[test]
fn paragraph_and_literal_block_are_untouched() {
    let actual = engine().to_adoc(PARAGRAPH_AND_LITERAL).expect("to_adoc");
    assert_eq!(actual, PARAGRAPH_AND_LITERAL_EXPECTED);
}
