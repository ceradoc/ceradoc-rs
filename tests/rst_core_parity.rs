//! reStructuredText CoreModel parity, both directions, over the sealed vector
//! corpus (`roundtrip/vectors/rst`):
//!
//! * `to_core(format-model vector)` must equal the sealed `hub` vector
//!   (value-equal) — the Rust port of
//!   `Ceradoc::Rst::Transform::ToCoreModel.transform`.
//! * `serialize(from_core(hub vector))` must equal Ruby's canonical RST bytes
//!   (byte-equal) — the Rust port of
//!   `Ceradoc::Rst::Transform::FromCoreModel` + `Serializer`.
//! * `Engine::to_rst(input)` must produce the same canonical bytes end to
//!   end, which also pins the parse lane the transform consumes.
//!
//! A mismatch names the vector and the node path of the first difference.

use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ceradoc::{rst_from_core, rst_to_core, serialize_rst_model};

/// The sealed RST vector set: 38 cases per layer.
const VECTORS: usize = 38;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect(dir: &Path, suffix: &str, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("vector dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect(&path, suffix, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some(suffix) {
            out.push(path);
        }
    }
}

/// `<layer>/<case>.json` -> `(<case>, json)`, for every sealed vector.
fn sealed_layer(layer: &str) -> Vec<(String, Value)> {
    let root = repo_root().join("roundtrip/vectors/rst").join(layer);
    let mut files = Vec::new();
    collect(&root, "json", &mut files);
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let case = path
                .strip_prefix(&root)
                .expect("under layer root")
                .with_extension("")
                .to_string_lossy()
                .replace('\\', "/");
            let text = fs::read_to_string(&path).expect("vector json");
            let value: serde_json::Value = serde_json::from_str(&text).expect("vector parses");
            (case, value)
        })
        .collect()
}

fn canonical_outputs() -> HashMap<String, String> {
    let path = repo_root().join("tests/fixtures/rst_roundtrip_expected.json");
    let fixture: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("roundtrip fixture"))
            .expect("fixture json");
    fixture
        .as_object()
        .expect("fixture object")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().expect("string").to_string()))
        .collect()
}

/// The first differing node of two JSON trees, with its path.
fn first_difference(a: &Value, b: &Value, path: &str) -> Option<String> {
    if a == b {
        return None;
    }
    match (a, b) {
        (Value::Object(ma), Value::Object(mb)) => {
            for key in ma
                .keys()
                .chain(mb.keys().filter(|key| !ma.contains_key(*key)))
            {
                match (ma.get(key), mb.get(key)) {
                    (Some(x), Some(y)) => {
                        if let Some(diff) = first_difference(x, y, &format!("{path}.{key}")) {
                            return Some(diff);
                        }
                    }
                    (x, y) => {
                        return Some(format!(
                            "{path}.{key}: rust={} expected={}",
                            x.map(Value::to_string)
                                .unwrap_or_else(|| "<missing>".into()),
                            y.map(Value::to_string)
                                .unwrap_or_else(|| "<missing>".into())
                        ));
                    }
                }
            }
            None
        }
        (Value::Array(la), Value::Array(lb)) => {
            for i in 0..la.len().max(lb.len()) {
                match (la.get(i), lb.get(i)) {
                    (Some(x), Some(y)) => {
                        if let Some(diff) = first_difference(x, y, &format!("{path}[{i}]")) {
                            return Some(diff);
                        }
                    }
                    (x, y) => {
                        return Some(format!(
                            "{path}[{i}]: rust={} expected={}",
                            x.map(Value::to_string)
                                .unwrap_or_else(|| "<missing>".into()),
                            y.map(Value::to_string)
                                .unwrap_or_else(|| "<missing>".into())
                        ));
                    }
                }
            }
            None
        }
        _ => Some(format!("{path}: rust={a} expected={b}")),
    }
}

/// The first differing byte of two texts, with the line it sits on.
fn first_byte_difference(rust: &str, expected: &str) -> String {
    let offset = rust
        .chars()
        .zip(expected.chars())
        .position(|(a, b)| a != b)
        .unwrap_or(rust.chars().count().min(expected.chars().count()));
    let line = rust[..offset].matches('\n').count() + 1;
    let snippet: String = rust[offset..].chars().take(60).collect();
    let expected_snippet: String = expected[offset..].chars().take(60).collect();
    format!("line {line} at byte {offset}: rust={snippet:?} expected={expected_snippet:?}")
}

#[test]
fn to_core_model_matches_every_format_model_vector() {
    let hub: HashMap<String, Value> = sealed_layer("hub").into_iter().collect();
    let vectors = sealed_layer("format-model");
    assert_eq!(
        vectors.len(),
        VECTORS,
        "expected {VECTORS} sealed format-model vectors"
    );

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for (case, format_model) in &vectors {
        let Some(expected) = hub.get(case) else {
            failures.push(format!("{case}: no sealed hub vector"));
            continue;
        };
        match rst_to_core(format_model) {
            Ok(actual) => {
                if let Some(diff) = first_difference(&actual, expected, "$") {
                    failures.push(format!("{case} at {diff}"));
                } else {
                    checked += 1;
                }
            }
            Err(err) => failures.push(format!("{case}: {err}")),
        }
    }
    if !failures.is_empty() {
        panic!(
            "{} of {} RST vectors diverge:\n{}",
            failures.len(),
            vectors.len(),
            failures.join("\n")
        );
    }
    assert_eq!(checked, VECTORS, "expected {VECTORS} checked hub vectors");
}

#[test]
fn from_core_model_serializes_every_hub_vector_byte_for_byte() {
    let expected = canonical_outputs();
    assert_eq!(
        expected.len(),
        VECTORS,
        "expected {VECTORS} sealed canonical outputs"
    );

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for (case, hub) in sealed_layer("hub") {
        let Some(canonical) = expected.get(&case) else {
            failures.push(format!("{case}: no sealed canonical output"));
            continue;
        };
        let outcome = rst_from_core(&hub).and_then(|model| serialize_rst_model(&model));
        match outcome {
            Ok(actual) if &actual == canonical => checked += 1,
            Ok(actual) => failures.push(format!(
                "{case}: {}",
                first_byte_difference(&actual, canonical)
            )),
            Err(err) => failures.push(format!("{case}: {err}")),
        }
    }
    if !failures.is_empty() {
        panic!(
            "{} of {} RST hub vectors diverge:\n{}",
            failures.len(),
            expected.len(),
            failures.join("\n")
        );
    }
    assert_eq!(checked, VECTORS, "expected {VECTORS} checked hub vectors");
}

#[test]
fn engine_to_rst_matches_ruby_canonical_bytes() {
    let expected = canonical_outputs();
    let engine = ceradoc::Engine::new(ceradoc::RST_ARTIFACT).expect("engine loads");

    let root = repo_root().join("roundtrip/vectors/rst/hub");
    let mut inputs = Vec::new();
    collect(&root, "input", &mut inputs);
    inputs.sort();
    assert_eq!(
        inputs.len(),
        VECTORS,
        "expected the sealed input vector set ({VECTORS})"
    );

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for path in &inputs {
        let case = path
            .strip_prefix(&root)
            .expect("under hub root")
            .with_extension("")
            .to_string_lossy()
            .replace('\\', "/");
        let input = fs::read_to_string(path).expect("vector input");
        let Some(canonical) = expected.get(&case) else {
            failures.push(format!("{case}: no sealed canonical output"));
            continue;
        };
        match engine.to_rst(&input) {
            Ok(actual) if &actual == canonical => checked += 1,
            Ok(actual) => failures.push(format!(
                "{case}: {}",
                first_byte_difference(&actual, canonical)
            )),
            Err(err) => failures.push(format!("{case}: {err}")),
        }
    }
    if !failures.is_empty() {
        panic!(
            "{} of {} RST inputs diverge:\n{}",
            failures.len(),
            inputs.len(),
            failures.join("\n")
        );
    }
    assert_eq!(checked, VECTORS, "expected {VECTORS} checked input vectors");
}

/// `CoreModel::DefinitionItem#term_children` and `#definition_children` are
/// plain Ruby instance variables, not model attributes: they never reach the
/// wire. A hub-mediated round trip therefore reads only the flat
/// `definitions` strings back, and a definition body whose source spelling
/// contains markup characters is re-escaped on the way out.
///
/// Ruby behaves identically over the wire — `DocumentElement.from_json(...)`
/// then `Ceradoc::Rst.serialize` diverges on exactly this case too — so this
/// is the lane's actual contract, not a port defect. The exception is listed
/// so it acts as a ratchet: if the case starts holding, the entry must go.
const WIREFORM_FIXED_POINT_EXCEPTIONS: [&str; 1] = ["ceradoc/spec/fixtures/rst/document.rst"];

/// The RST lane's canonical form is a fixed point through the wire, modulo
/// the documented `DefinitionItem` gap above.
#[test]
fn to_rst_is_a_canonical_fixed_point_over_the_wire() {
    let engine = ceradoc::Engine::new(ceradoc::RST_ARTIFACT).expect("engine loads");
    let mut unexpected_failures = Vec::new();
    let mut unexpected_passes = Vec::new();
    for (case, hub) in sealed_layer("hub") {
        let first = rst_from_core(&hub)
            .and_then(|model| serialize_rst_model(&model))
            .expect("hub serializes");
        let second = engine
            .to_rst(&first)
            .unwrap_or_else(|err| panic!("{case}: reparse failed: {err}"));
        let listed = WIREFORM_FIXED_POINT_EXCEPTIONS.contains(&case.as_str());
        match (first == second, listed) {
            (true, true) => unexpected_passes.push(case),
            (false, false) => unexpected_failures.push(format!(
                "{case}: {}",
                first_byte_difference(&second, &first)
            )),
            _ => {}
        }
    }
    assert!(
        unexpected_failures.is_empty(),
        "canonical form stopped being a fixed point:\n{}",
        unexpected_failures.join("\n")
    );
    assert!(
        unexpected_passes.is_empty(),
        "these cases now hold over the wire — drop them from \
         WIREFORM_FIXED_POINT_EXCEPTIONS: {unexpected_passes:?}"
    );
}

/// A malformed model must be reported, never a panic and never a silent
/// `to_s` of the input.
#[test]
fn malformed_input_returns_errors() {
    assert!(serialize_rst_model(&serde_json::json!({"type": "Nope"})).is_err());
    assert!(serialize_rst_model(&serde_json::json!(null)).is_err());
    assert!(serialize_rst_model(&serde_json::json!(42)).is_err());
    assert!(serialize_rst_model(&serde_json::json!({
        "type": "Document",
        "blocks": [{"type": "Nope"}]
    }))
    .is_err());
    // A table row/cell reached standalone is a bug, not a document.
    assert!(serialize_rst_model(&serde_json::json!({"type": "TableCell"})).is_err());
    assert!(rst_to_core(&serde_json::json!({
        "type": "Document",
        "blocks": [{"type": "Nope"}]
    }))
    .is_err());
}

/// A CoreModel inline carrier that reaches BLOCK position is a paragraph of
/// its own, whatever its specific class — the correspondence table's
/// per-class inline hooks describe the inline position only. The sealed
/// corpus never exercises this, so it is pinned here instead.
#[test]
fn inline_carriers_at_block_position_become_paragraphs() {
    let core = serde_json::json!({
        "type": "DocumentElement",
        "title": "Doc",
        "children": [
            {
                "type": "BoldElement",
                "content": "bold",
                "children": [{"type": "TextContent", "text": "bold"}]
            },
            {"type": "LinkElement", "target": "https://example.com", "content": "link"},
            {"type": "FootnoteElement", "id": "1", "target": "1", "content": "1"}
        ]
    });
    let document = rst_from_core(&core).expect("from_core");
    let blocks = document
        .get("blocks")
        .and_then(Value::as_array)
        .expect("blocks array");
    // The FootnoteElement carries an id, so an anchor Target precedes its
    // block; it is not a conversion of the node.
    let kinds: Vec<&str> = blocks
        .iter()
        .filter_map(|b| b.get("type").and_then(Value::as_str))
        .filter(|t| *t != "Target")
        .collect();
    assert!(!kinds.is_empty());
    assert!(
        kinds.iter().all(|t| *t == "Paragraph"),
        "expected only paragraphs, got {kinds:?}"
    );
}

/// The same inline classes keep their inline construct in inline position.
#[test]
fn inline_carriers_keep_their_construct_inline() {
    let core = serde_json::json!({
        "type": "DocumentElement",
        "children": [{
            "type": "ParagraphBlock",
            "content": "bold",
            "children": [{
                "type": "BoldElement",
                "content": "bold",
                "children": [{"type": "TextContent", "text": "bold"}]
            }]
        }]
    });
    let document = rst_from_core(&core).expect("from_core");
    let paragraph = document
        .get("blocks")
        .and_then(Value::as_array)
        .and_then(|b| b.first())
        .expect("first block");
    let first_child = paragraph
        .get("children")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .expect("first inline child");
    assert_eq!(first_child.get("type").and_then(Value::as_str), Some("Strong"));
}
