//! Cross-runtime parity (#390): the Rust engine's raw capture tree must
//! equal the Ruby `GrammarBackend.parse` tree for the same sealed
//! artifact and input. The fixtures are Ruby-generated (slices
//! normalized to strings); the artifact is the repository's sealed
//! ceradoc-adoc artifact.

use std::fs;
use serde_json::Map;
use std::path::PathBuf;

fn artifact_text() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("grammar/ceradoc-adoc.artifact.json");
    fs::read_to_string(&path).expect("sealed artifact")
}

fn artifact() -> serde_json::Value {
    ceradoc::load_artifact(&artifact_text()).expect("artifact loads")
}

fn fixture(name: &str) -> (String, serde_json::Value) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let input = fs::read_to_string(dir.join(format!("{name}.input.adoc"))).expect("input");
    let raw = fs::read_to_string(dir.join(format!("{name}.raw.json"))).expect("raw fixture");
    let expected = serde_json::from_str(&raw).expect("raw fixture json");
    (input, expected)
}

#[test]
fn artifact_carries_the_bindings_table() {
    let artifact = artifact();
    let table = ceradoc::ModelBindings::from_artifact(&artifact).expect("bindings table");
    assert!(!table.rules.is_empty(), "the adoc artifact embeds rules");
}

#[test]
fn raw_tree_matches_ruby_for_simple_section() {
    parity("simple-section");
}

#[test]
fn raw_tree_matches_ruby_for_inline_markup() {
    parity("inline-markup");
}

#[test]
fn raw_tree_matches_ruby_for_list() {
    parity("list");
}

/// The full-vector parity lane (#390 deliverable 4): every sealed adoc
/// vector input — the handcrafted trio plus the whole hub and
/// format-model corpus — parses to the identical raw tree in Rust and
/// Ruby. A failing fixture names itself; the set only grows.
#[test]
fn raw_tree_matches_ruby_for_every_sealed_vector() {
    let artifact = artifact_text();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut checked = 0usize;
    let mut failures = Vec::new();
    for entry in fs::read_dir(&dir).expect("fixtures dir") {
        let path = entry.expect("dir entry").path();
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) if n.ends_with(".input.adoc") => n.trim_end_matches(".input.adoc").to_string(),
            _ => continue,
        };
        let input = fs::read_to_string(&path).expect("input");
        let expected_text = fs::read_to_string(dir.join(format!("{name}.raw.json"))).expect("raw");
        let expected: serde_json::Value = serde_json::from_str(&expected_text).expect("raw json");
        match ceradoc::parse_shape(&artifact, "document", &input) {
            Ok(actual) => {
                let actual = normalize_terminals(&actual);
                if actual != expected {
                    failures.push(name);
                }
                checked += 1;
            }
            Err(e) => failures.push(format!("{name} (parse error: {e})")),
        }
    }
    assert!(checked > 100, "expected the full vector set, checked {checked}");
    assert!(failures.is_empty(), "{} divergent fixtures: {failures:?}", failures.len());
}

#[test]
fn inflate_runs_on_corpus_inputs() {
    let artifact = artifact_text();
    for name in ["simple-section", "inline-markup", "list"] {
        let (input, _) = fixture(name);
        let inflated = ceradoc::parse(&artifact, "document", &input)
            .unwrap_or_else(|e| panic!("{name}: inflate failed: {e}"));
        let text = serde_json::to_string(&inflated).expect("serializes");
        assert!(!text.is_empty());
    }
}

fn parity(name: &str) {
    let (input, expected) = fixture(name);
    let actual = ceradoc::parse_shape(&artifact_text(), "document", &input)
        .unwrap_or_else(|e| panic!("{name}: parse failed: {e}"));
    // The slice-to-string contract (diff_ceradoc.rb): the raw tree's
    // position-annotated terminals normalize to their text — offsets and
    // positions are not part of the cross-runtime contract.
    let actual = normalize_terminals(&actual);
    assert_eq!(actual, expected, "{name}: rust raw tree diverges from ruby");
}

/// Engine terminals arrive as `{value, line, column, offset, length}`;
/// the contract keeps the text only.
fn normalize_terminals(value: &serde_json::Value) -> serde_json::Value {
    use serde_json::{json, Map, Value};
    match value {
        Value::Object(map) if is_terminal(map) => {
            json!(map.get("value").cloned().unwrap_or(Value::Null))
        }
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                out.insert(key.clone(), normalize_terminals(item));
            }
            Value::Object(out)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(normalize_terminals).collect())
        }
        other => other.clone(),
    }
}

fn is_terminal(map: &Map<String, serde_json::Value>) -> bool {
    map.len() == 5
        && map.contains_key("value")
        && map.contains_key("line")
        && map.contains_key("column")
        && map.contains_key("offset")
        && map.contains_key("length")
}
