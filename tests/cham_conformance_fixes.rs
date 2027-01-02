//! Conformance fixes for the CHAM parser/serializer (ceradoc/ceradoc-rs
//! issues #95–#99, #102):
//! Unicode whitespace trimming, UTF-16 offset units, representation
//! inference, source line numbers, empty section round-trip and frontmatter
//! fidelity.

use ceradoc::{Engine, CHAM_ARTIFACT};
use serde_json::Value;

fn engine() -> Engine {
    Engine::new(CHAM_ARTIFACT).expect("CHAM engine loads")
}

fn frontmatter(id: &str) -> String {
    format!("---\nid: {id}\ntitle: T\ngenre: prose\n---\n\n")
}

#[test]
fn offsets_are_utf16_code_units() {
    let engine = engine();
    let doc = engine
        .parse_cham(&format!("{}{{1}}𡾟abc{{/1}}\n", frontmatter("1")))
        .unwrap();
    let marker = &doc["markers"][0];
    assert_eq!(marker["offset"], 0);
    assert_eq!(marker["length"], 5);
    assert_eq!(marker["text"], "𡾟abc");

    let doc = engine
        .parse_cham(&format!("{}𡾟{{1}}abc{{/1}}\n", frontmatter("1")))
        .unwrap();
    let marker = &doc["markers"][0];
    assert_eq!(marker["offset"], 2);
    assert_eq!(marker["length"], 3);
    assert_eq!(marker["text"], "abc");
}

#[test]
fn text_blocks_trim_unicode_whitespace() {
    let engine = engine();
    let doc = engine
        .parse_cham(&format!("{}\u{3000}\u{3000}{{1}}abc{{/1}}\n", frontmatter("1")))
        .unwrap();
    assert_eq!(doc["text_blocks"][0]["text"], "abc");
    assert_eq!(doc["markers"][0]["offset"], 0);
    assert_eq!(doc["markers"][0]["length"], 3);

    let doc = engine
        .parse_cham(&format!("{}\u{FEFF}{{1}}abc{{/1}}\n", frontmatter("1")))
        .unwrap();
    assert_eq!(doc["text_blocks"][0]["text"], "abc");
    assert_eq!(doc["markers"][0]["offset"], 0);
}

#[test]
fn adoc_style_text_line_stays_markdown() {
    let engine = engine();
    let src = format!(
        "{}Some text.\n\n== 這是文字不是標題\n\n## 注釋\n\n{{1}} meaning [x]\n",
        frontmatter("1")
    );
    let doc = engine.parse_cham(&src).unwrap();
    assert_eq!(doc["representation"], "markdown");
    let texts: Vec<&str> = doc["text_blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, vec!["Some text.", "== 這是文字不是標題"]);
    assert_eq!(doc["sections"][0]["name"], "注釋");
    assert_eq!(doc["sections"][0]["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn adoc_representation_still_inferred_without_markdown_heading() {
    let engine = engine();
    let src = format!("{}{{1}}abc{{/1}}\n\n== 注釋\n\n@title commentary [題解]\n", frontmatter("1"));
    let doc = engine.parse_cham(&src).unwrap();
    assert_eq!(doc["representation"], "adoc");
    assert_eq!(doc["sections"][0]["name"], "注釋");
}

#[test]
fn source_lines_are_one_based_file_lines() {
    let engine = engine();
    // line 1 ---, 2 id, 3 title, 4 genre, 5 ---, 6 blank, 7 abc
    let doc = engine
        .parse_cham("---\nid: 1\ntitle: T\ngenre: prose\n---\n\nabc\n")
        .unwrap();
    let block = &doc["text_blocks"][0];
    assert_eq!(block["line_start"], 7);
    assert_eq!(block["line_end"], 7);

    // Marker diagnostic line for `{1}abc` on line 7.
    let doc = engine
        .parse_cham("---\nid: 1\ntitle: T\ngenre: prose\n---\n\n{1}abc\n")
        .unwrap();
    let diagnostic = &doc["diagnostics"][0];
    assert_eq!(diagnostic["code"], "CHAM007");
    assert_eq!(diagnostic["line"], 7);
    assert_eq!(diagnostic["column"], 1);
}

#[test]
fn multiblock_line_numbers() {
    let engine = engine();
    // lines 1-5 frontmatter, 6 blank, 7 block A, 8 blank, 9 block B
    let doc = engine
        .parse_cham("---\nid: 1\ntitle: T\ngenre: prose\n---\n\nblock A\n\nblock B\n")
        .unwrap();
    let blocks = doc["text_blocks"].as_array().unwrap();
    assert_eq!(blocks[0]["line_start"], 7);
    assert_eq!(blocks[0]["line_end"], 7);
    assert_eq!(blocks[1]["line_start"], 9);
    assert_eq!(blocks[1]["line_end"], 9);
}

#[test]
fn empty_annotation_section_round_trips() {
    let engine = engine();
    let src = "---\nid: 1\ntitle: T\ngenre: prose\n---\n\ntext\n\n## 注釋\n";
    let out = engine.to_cham(src).unwrap();
    assert!(out.contains("## 注釋"), "output was: {out:?}");
    let reparsed = engine.parse_cham(&out).unwrap();
    assert_eq!(
        reparsed["sections"].as_array().map(|s| s.len()),
        Some(1),
        "reparse: {reparsed}"
    );
}

#[test]
fn frontmatter_round_trip_preserves_types_and_empties() {
    let engine = engine();
    let src = "---\nid: 7\ntitle: T\nsource:\n  edition: 四庫全書本\nhierarchy:\n  - level: 篇\n    index: 1\n    parent: 3\ncustomField: keep-me\ngenre: prose\n---\n\ntext\n";
    let out = engine.to_cham(src).unwrap();
    let doc = engine.parse_cham(&out).unwrap();
    assert_eq!(doc["frontmatter"]["id"], 7);
    assert_eq!(doc["frontmatter"]["hierarchy"][0]["parent"], 3);
    assert!(
        doc["frontmatter"]["source"].get("relation").is_none(),
        "relation default should not be added: {out}"
    );
    assert_eq!(doc["frontmatter"]["customField"], "keep-me");
    assert!(!out.contains("id: '7'"), "id was quoted: {out}");

    let src = "---\nid: 7\ntitle: T\nhierarchy: []\ngenre: prose\n---\n\ntext\n";
    let out = engine.to_cham(src).unwrap();
    assert!(out.contains("hierarchy: []"), "empty hierarchy lost: {out}");
    let value: Value = engine.parse_cham(&out).unwrap();
    assert_eq!(value["frontmatter"]["hierarchy"], Value::Array(vec![]));
}

#[test]
fn cham_to_html_renders_markers_and_annotations() {
    let engine = engine();
    let src = "---\nid: '85'\ntitle: 小池\ngenre: poetry\n---\n\n{1}泉眼{/1}無聲{2}惜{/2}細流。\n\n## 注釋\n\n{1} meaning [泉眼][泉水的出口。]\n\n{2} pron type:pinyin lang:cmn [xī]\n";
    let html = engine.convert_cham_to_html(src).unwrap();
    assert!(
        html.contains("data-marker-ids=\"1\""),
        "marker span missing: {html}"
    );
    assert!(
        html.contains("data-ann-ids=\"1\""),
        "annotation span missing: {html}"
    );
    assert!(
        html.contains("data-marker-ids=\"2\""),
        "second marker span missing: {html}"
    );
    assert!(
        html.contains("class=\"annotation-kind\">meaning<"),
        "annotation entry missing: {html}"
    );
    assert!(
        html.contains("泉水的出口。"),
        "annotation value missing: {html}"
    );
    assert!(
        html.contains("data-kind=\"pron\""),
        "pron annotation missing: {html}"
    );
    assert!(
        html.contains("class=\"annotations\""),
        "notes section missing: {html}"
    );
    assert!(
        html.contains(">泉眼</span>"),
        "marked text not wrapped: {html}"
    );
}

#[test]
fn cham_to_markdown_and_asciidoc_keep_annotations() {
    let engine = engine();
    let src = "---\nid: '85'\ntitle: 小池\ngenre: poetry\n---\n\n{1}泉眼{/1}無聲惜細流。\n\n## 注釋\n\n{1} meaning [泉眼][泉水的出口。]\n";
    let markdown = engine.convert_cham_to_markdown(src).unwrap();
    assert!(markdown.contains("泉眼無聲惜細流"), "{markdown}");
    assert!(markdown.contains("## 注釋"), "{markdown}");
    assert!(markdown.contains("`{1}` meaning"), "{markdown}");
    assert!(markdown.contains("泉水的出口。"), "{markdown}");

    let asciidoc = engine.convert_cham_to_asciidoc(src).unwrap();
    assert!(asciidoc.contains("泉眼無聲惜細流"), "{asciidoc}");
    assert!(asciidoc.contains("== 注釋"), "{asciidoc}");
    assert!(asciidoc.contains("* `{1}` meaning"), "{asciidoc}");
    assert!(asciidoc.contains("泉水的出口。"), "{asciidoc}");
}
