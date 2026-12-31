//! Regression coverage for the AsciiDoc round-trip mutation-fuzz findings
//! ceradoc-ruby#720, #721, #723 and #727 (engine side): the serializer must
//! write text that the parser reads back as the same CoreModel.
//!
//! Each case runs the harness the fuzzer runs —
//! `parse -> serialize -> parse` — and asserts the fixed point, plus the
//! specific defect that broke it.

use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn engine() -> ceradoc::Engine {
    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json")).expect("adoc artifact");
    ceradoc::Engine::new(&artifact).expect("engine loads")
}

fn fixture(name: &str) -> String {
    fs::read_to_string(repo_root().join(format!("tests/fixtures/fuzz_{name}.adoc")))
        .expect("fuzz fixture")
}

/// Positional bookkeeping: `source_line` records where a node came from and
/// is not part of the document's meaning (the round-trip projection drops
/// it too).
fn strip_source_line(value: &Value) -> Value {
    match value {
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

/// `parse -> serialize -> parse` must be a fixed point: the second parse
/// equals the first, and serializing again reproduces the same text.
fn assert_fixed_point(engine: &ceradoc::Engine, source: &str) -> (Value, String) {
    let core1 = engine.parse_to_core(source).expect("first parse");
    let text1 = engine.serialize_core_to_adoc(&core1).expect("first serialize");
    let core2 = engine
        .parse_to_core(&text1)
        .unwrap_or_else(|e| panic!("re-parse of {text1:?}: {e}"));
    assert_eq!(
        strip_source_line(&core1),
        strip_source_line(&core2),
        "the model changed across serialize + re-parse; serialized text: {text1:?}"
    );
    let text2 = engine
        .serialize_core_to_adoc(&core2)
        .expect("second serialize");
    assert_eq!(text1, text2, "the serialized text is not a fixed point");
    (core1, text1)
}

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

fn children(core: &Value) -> Vec<Value> {
    core["children"].as_array().cloned().expect("document children")
}

fn child_types(core: &Value) -> Vec<String> {
    children(core)
        .iter()
        .map(|c| c["type"].as_str().unwrap_or("").to_string())
        .collect()
}

// -- ceradoc-ruby#720 ------------------------------------------------------

/// A paragraph whose text starts with `=` markers is written with the
/// AsciiDoc one-character escape, so it does not re-parse as a section.
#[test]
fn paragraph_starting_with_equals_stays_a_paragraph() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("720_leading_eq_paragraph"));

    let paragraphs = nodes(&core, "ParagraphBlock");
    assert_eq!(paragraphs.len(), 1, "{core}");
    assert_eq!(paragraphs[0]["content"], "= text");
    // The escape is what keeps the paragraph a paragraph.
    assert_eq!(text, "\\= text");
    assert!(
        nodes(&core, "SectionElement").is_empty(),
        "the leading `=` re-read as a section title"
    );
}

// -- ceradoc-ruby#721 ------------------------------------------------------

/// Literal markup characters inside a list item are plain text: the
/// serializer escapes them exactly as it does for a paragraph.
#[test]
fn list_item_literal_markup_is_escaped() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("721_list_item_literal_markup"));

    let items = nodes(&core, "ListItem");
    assert_eq!(items.len(), 1, "{core}");
    let item = &items[0];
    let texts = nodes(item, "TextContent");
    assert_eq!(texts.len(), 1, "the item's text split into markup: {item}");
    assert_eq!(texts[0]["text"], "Not bold: *text* and _underline_ stay literal.");
    assert!(
        nodes(item, "BoldElement").is_empty() && nodes(item, "ItalicElement").is_empty(),
        "the literal markup re-read as inline formatting: {item}"
    );
    assert_eq!(text, "\n- Not bold: \\*text\\* and \\_underline\\_ stay literal.\n\n");
}

// -- ceradoc-ruby#723 ------------------------------------------------------

/// Frontmatter whose YAML is a bare sequence models as an empty block; the
/// block itself must survive, otherwise the re-parse has no frontmatter.
#[test]
fn bare_sequence_frontmatter_block_survives() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("723_bare_sequence_frontmatter"));

    let types = child_types(&core);
    assert_eq!(
        types.first().map(String::as_str),
        Some("FrontmatterBlock"),
        "no frontmatter block in the model: {core}"
    );
    assert_eq!(text, "---\n---\n\n");
    // A truly empty block round-trips the same way.
    assert_fixed_point(&engine, "---\n---\n");
}

// -- ceradoc-ruby#727 ------------------------------------------------------

/// The column specification is table meaning: it reaches the CoreModel and
/// is written back on the block attribute line.
#[test]
fn table_cols_survive_the_round_trip() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("727_table_cols"));

    let tables = nodes(&core, "Table");
    assert_eq!(tables.len(), 1, "{core}");
    assert_eq!(
        tables[0]["cols"],
        serde_json::json!(["1", "1", "3"]),
        "the column specification was dropped: {}",
        tables[0]
    );
    assert!(
        text.contains("[cols=\"1,1,3\"]"),
        "the attribute line was not written back: {text:?}"
    );
}

/// A block title on a paragraph (`.Foreword`) is part of the block's meaning.
#[test]
fn paragraph_block_title_survives_the_round_trip() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("727_paragraph_block_title"));

    let paragraphs = nodes(&core, "ParagraphBlock");
    assert_eq!(paragraphs.len(), 1, "{core}");
    assert_eq!(paragraphs[0]["title"], "Foreword");
    assert!(text.starts_with(".Foreword\n"), "title not written: {text:?}");
}

/// A link whose text is its own target is written as the bare URL, so a bare
/// address is not rewritten as `URL[URL]` and `span:uri[URL]` does not grow a
/// nested link.
#[test]
fn bare_urls_are_not_repeated_as_link_text() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("727_bare_url"));

    let links = nodes(&core, "LinkElement");
    assert_eq!(links.len(), 2, "{core}");
    assert_eq!(
        text,
        "See https://www.iso.org/standard/63534.html now\n\nspan:uri[https://pdfa.org/archival-pdf/]"
    );
}

// -- ceradoc-ruby#740 ------------------------------------------------------

/// A bare `//` separator line inside a line comment block stays a comment
/// line with empty text and consumes its line ending.
#[test]
fn bare_line_comment_round_trips() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("740_bare_comment_line"));

    let comments = nodes(&core, "CommentLine");
    assert_eq!(comments.len(), 3, "{core}");
    assert_eq!(comments[0]["text"], "a");
    assert_eq!(comments[1]["text"], "");
    assert_eq!(comments[2]["text"], "b");
    assert_eq!(text, "// a\n//\n// b\n");
}

// -- ceradoc-ruby#719 (remaining ledger findings) --------------------------

/// An attribute line left dangling at EOF has no block to attach to and
/// reads back as paragraph text.
#[test]
fn dangling_attribute_line_at_eof_is_paragraph_text() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("719_dangling_attribute"));

    let paragraphs = nodes(&core, "ParagraphBlock");
    assert_eq!(paragraphs.len(), 2, "{core}");
    assert_eq!(paragraphs[1]["content"], "[cols=\"1,3\"]");
    assert!(text.contains("[cols=\"1,3\"]"), "text lost the line: {text:?}");
}

/// Literal `#` markup in plain-text content is escaped so a highlight pair
/// is not re-read on re-parse; a lone `#` or an unpaired `##` is unchanged.
#[test]
fn literal_hash_markup_is_escaped() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("719_hash_markup"));

    let paragraphs = nodes(&core, "ParagraphBlock");
    assert_eq!(paragraphs.len(), 1, "{core}");
    assert_eq!(paragraphs[0]["content"], "prose # one # two");
    assert!(text.contains("\\# one \\#"), "hash pair stayed bare: {text:?}");

    let (_, heading) = assert_fixed_point(&engine, "## Heading\n");
    assert_eq!(heading, "## Heading", "an unpaired `##` was needlessly escaped");
}

/// A list's block attribute list rides `element_attributes`, so two
/// definition lists split by an attribute line stay two lists.
#[test]
fn list_block_attributes_survive_the_round_trip() {
    let engine = engine();
    let (core, text) = assert_fixed_point(&engine, &fixture("719_list_attributes"));

    let lists = nodes(&core, "DefinitionList");
    assert_eq!(lists.len(), 2, "{core}");
    for (list, style) in lists.iter().zip(["horizontal", "quote"]) {
        assert_eq!(
            list["element_attributes"],
            serde_json::json!([{
                "type": "ElementAttribute",
                "name": "positional",
                "value": style
            }]),
            "list attributes were dropped: {list}"
        );
    }
    assert!(text.contains("[horizontal]\na:: one"), "missing attrs: {text:?}");
    assert!(text.contains("[quote]\nc:: three"), "missing attrs: {text:?}");
}
