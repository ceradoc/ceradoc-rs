//! Regression coverage for the round-trip fuzz findings on the LaTeX,
//! reStructuredText and Selagraph engine lanes:
//! ceradoc/ceradoc-ruby#730, #731, #732 and #733.
//!
//! Every test reads its minimized fixture, asserts the defect itself is gone,
//! and then asserts the invariant the fuzzer was probing: `parse → serialize
//! → parse` is a fixed point, both on the CoreModel (the re-parsed hub JSON
//! equals the first) and on the bytes (serializing the re-parsed model
//! returns the same text). Escaping that compounds across passes is the
//! failure mode, so the byte comparison is part of every case.

use serde_json::Value;
use std::fs;
use std::path::PathBuf;

use ceradoc::Engine;

fn fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn engine(artifact: &str) -> Engine {
    Engine::new(artifact).expect("engine loads its grammar")
}

/// Every node of a hub JSON tree whose `type` is `type_name`.
fn nodes<'a>(value: &'a Value, type_name: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(type_name) {
                out.push(value);
            }
            for child in map.values() {
                nodes(child, type_name, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                nodes(item, type_name, out);
            }
        }
        _ => {}
    }
}

fn typed<'a>(value: &'a Value, type_name: &str) -> Vec<&'a Value> {
    let mut out = Vec::new();
    nodes(value, type_name, &mut out);
    out
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get(key).and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// #730 — LaTeX: indentation before \begin{document} / \end{document}
// ---------------------------------------------------------------------------

fn assert_latex_fixed_point(name: &str) -> (Value, String) {
    let engine = engine(ceradoc::LATEX_ARTIFACT);
    let input = fixture(name);
    let core1 = engine.parse_latex_to_core(&input).expect("first parse");
    let text1 = engine
        .serialize_core_to_latex(&core1)
        .expect("first serialize");
    let core2 = engine
        .parse_latex_to_core(&text1)
        .expect("re-parse of the serialized output");
    assert_eq!(core1, core2, "{name}: the CoreModel changed on re-parse");
    let text2 = engine
        .serialize_core_to_latex(&core2)
        .expect("second serialize");
    assert_eq!(text1, text2, "{name}: the output is not a fixed point");
    (core1, text1)
}

#[test]
fn latex_indented_end_document_leaves_no_empty_paragraph() {
    let (core, text) = assert_latex_fixed_point("fuzz_latex_end_whitespace.tex");
    // The indentation in front of `\end{document}` is layout: one paragraph,
    // the author's, and no whitespace-only one the serializer drops.
    let paragraphs = typed(&core, "ParagraphBlock");
    assert_eq!(paragraphs.len(), 1, "one paragraph, not two");
    assert_eq!(paragraphs[0]["content"], "Text");
    assert_eq!(
        text,
        "\\documentclass{article}\n\\begin{document}\n\nText\n\n\\end{document}"
    );
}

#[test]
fn latex_indented_begin_document_keeps_one_preamble() {
    let (core, text) = assert_latex_fixed_point("fuzz_latex_begin_whitespace.tex");
    // The indented `\begin{document}` is the body's opening delimiter, not
    // preamble text: nothing of the body reaches the preamble, and the
    // preamble is written once.
    assert_eq!(text.matches("\\begin{document}").count(), 1);
    assert_eq!(text.matches("\\end{document}").count(), 1);
    assert!(typed(&core, "PassBlock").is_empty(), "no passthrough body");
    let paragraphs = typed(&core, "ParagraphBlock");
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(paragraphs[0]["content"], "Text");
}

// ---------------------------------------------------------------------------
// #731 — RST: the escape of a literal `[` re-parsed as an enumerated list
// ---------------------------------------------------------------------------

fn assert_rst_fixed_point(name: &str) -> (Value, String) {
    let engine = engine(ceradoc::RST_ARTIFACT);
    let input = fixture(name);
    let core1 = engine.parse_rst_to_core(&input).expect("first parse");
    let text1 = engine.serialize_core_to_rst(&core1).expect("first serialize");
    let core2 = engine
        .parse_rst_to_core(&text1)
        .expect("re-parse of the serialized output");
    assert_eq!(core1, core2, "{name}: the CoreModel changed on re-parse");
    let text2 = engine
        .serialize_core_to_rst(&core2)
        .expect("second serialize");
    assert_eq!(text1, text2, "{name}: the output is not a fixed point");
    (core1, text1)
}

#[test]
fn rst_escaped_bracket_stays_a_paragraph() {
    let (core, text) = assert_rst_fixed_point("fuzz_rst_escaped_bracket.rst");
    // `Text. \[…\]` is prose: an enumerator is a numeral, a roman numeral, a
    // single letter or `#`, never a word followed by a period.
    assert!(typed(&core, "ListBlock").is_empty(), "no list was read");
    let paragraphs = typed(&core, "ParagraphBlock");
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(paragraphs[0]["content"], "Text. [cols=\"1,1\"]");
    assert_eq!(text, "T\n=\n\nText. \\[cols=\"1,1\"]\n");
}

#[test]
fn rst_escaped_bracket_in_a_definition_term_keeps_its_attributes() {
    let (_, text) = assert_rst_fixed_point("fuzz_rst_directive_bracket.rst");
    assert!(text.contains("\\[quote]\n   Body."), "{text}");
}

#[test]
fn rst_unknown_image_option_is_written_back() {
    let (core, text) = assert_rst_fixed_point("fuzz_rst_image_option.rst");
    // An option no typed slot of its own exists for rides in
    // `element_attributes`; it is still a directive option on the way out.
    let images = typed(&core, "Image");
    assert_eq!(images.len(), 1);
    assert_eq!(
        strings(images[0].get("element_attributes").unwrap_or(&Value::Null), "name"),
        vec!["wi—dth".to_string()]
    );
    assert!(text.contains(":wi—dth: 200px"), "{text}");
}

// ---------------------------------------------------------------------------
// #732 — RST: an escaped `|` gained a backslash per serialize pass
// ---------------------------------------------------------------------------

#[test]
fn rst_escaped_pipe_in_a_line_block_does_not_compound() {
    let (core, text) = assert_rst_fixed_point("fuzz_rst_line_block.rst");
    // The verse text is what the escapes spell, so the writer escapes it
    // again to the same bytes instead of to one more backslash.
    let verses = typed(&core, "VerseBlock");
    assert_eq!(verses.len(), 1);
    assert_eq!(verses[0]["content"], "a | b |");
    assert_eq!(text, "T\n=\n\n| a \\| b \\|\n");
}

// ---------------------------------------------------------------------------
// #733 — Selagraph: a duplicated title line, and a marker before `____`
// ---------------------------------------------------------------------------

fn assert_selagraph_fixed_point(name: &str) -> (Value, String) {
    let engine = engine(ceradoc::SELAGRAPH_ARTIFACT);
    let input = fixture(name);
    let core1 = engine.parse_selagraph_to_core(&input).expect("first parse");
    let text1 = engine
        .serialize_core_to_selagraph(&core1)
        .expect("first serialize");
    let core2 = engine
        .parse_selagraph_to_core(&text1)
        .expect("re-parse of the serialized output");
    assert_eq!(core1, core2, "{name}: the CoreModel changed on re-parse");
    let text2 = engine
        .serialize_core_to_selagraph(&core2)
        .expect("second serialize");
    assert_eq!(text1, text2, "{name}: the output is not a fixed point");
    (core1, text1)
}

#[test]
fn selagraph_duplicated_title_keeps_the_title_and_the_section() {
    let (core, text) = assert_selagraph_fixed_point("fuzz_selagraph_duplicate_title.sel");
    // A level-1 section is spelled `~`, and the grammar reads one tilde back
    // as a heading, so the section stays a section.
    assert_eq!(core["title"], "T");
    let sections = typed(&core, "SectionElement");
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0]["level"], 1);
    assert_eq!(sections[0]["title"], "T");
    assert_eq!(text, "= T\n\n~ T\none +\ntwo\n");
}

#[test]
fn selagraph_underscore_run_keeps_its_delimiters() {
    let (core, text) = assert_selagraph_fixed_point("fuzz_selagraph_underscore_fence.sel");
    // An unconstrained `__…__` italic is written back unconstrained: the
    // constrained spelling would shift the pairing of the adjacent
    // underscore run and eat one underscore per pass.
    let paragraphs = typed(&core, "ParagraphBlock");
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(paragraphs[0]["content"], "__\nQuoted.\n- __");
    assert_eq!(text, "= T\n\n[quote]\n____\nQuoted.\n- ____\n");
}
