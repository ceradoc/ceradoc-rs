//! Selagraph CoreModel parity, both directions, over the sealed vector
//! corpus (`roundtrip/vectors/selagraph`):
//!
//! * `to_core(format-model vector)` must equal the sealed `hub` vector
//!   (value-equal) — the Rust port of
//!   `Ceradoc::Selagraph::Transform::ToCoreModel.transform`.
//! * `serialize(from_core(hub vector))` must equal Ruby's canonical
//!   Selagraph bytes (byte-equal) — the Rust port of
//!   `Ceradoc::Selagraph::Transform::FromCoreModel` + `Serializer`.
//! * `Engine::to_selagraph(input)` must produce the same canonical bytes
//!   end to end, which also pins the parse lane the transform consumes.
//!
//! A mismatch names the vector and the node path of the first difference.

use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ceradoc::{selagraph_from_core, selagraph_to_core, serialize_selagraph_model};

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
    let root = repo_root().join("roundtrip/vectors/selagraph").join(layer);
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
    let path = repo_root().join("tests/fixtures/selagraph_roundtrip_expected.json");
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
    let near = &rust[offset..];
    let snippet: String = near.chars().take(60).collect();
    let expected_snippet: String = expected[offset..].chars().take(60).collect();
    format!(
        "line {line} at byte {offset}: rust={snippet:?} expected={expected_snippet:?}"
    )
}

#[test]
fn to_core_model_matches_every_format_model_vector() {
    let hub: HashMap<String, Value> = sealed_layer("hub").into_iter().collect();
    let vectors = sealed_layer("format-model");
    assert_eq!(vectors.len(), 28, "expected 28 sealed format-model vectors");

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for (case, format_model) in &vectors {
        let Some(expected) = hub.get(case) else {
            failures.push(format!("{case}: no sealed hub vector"));
            continue;
        };
        match selagraph_to_core(format_model) {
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
            "{} of {} Selagraph vectors diverge:\n{}",
            failures.len(),
            vectors.len(),
            failures.join("\n")
        );
    }
    assert_eq!(checked, 28, "expected 28 checked hub vectors");
}

#[test]
fn from_core_model_serializes_every_hub_vector_byte_for_byte() {
    let expected = canonical_outputs();
    assert_eq!(expected.len(), 28, "expected 28 sealed canonical outputs");

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for (case, hub) in sealed_layer("hub") {
        let Some(canonical) = expected.get(&case) else {
            failures.push(format!("{case}: no sealed canonical output"));
            continue;
        };
        let outcome = selagraph_from_core(&hub)
            .and_then(|model| serialize_selagraph_model(&model));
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
            "{} of {} Selagraph hub vectors diverge:\n{}",
            failures.len(),
            expected.len(),
            failures.join("\n")
        );
    }
    assert_eq!(checked, 28, "expected 28 checked hub vectors");
}

/// The one sealed input whose parse the two PARG engines disagree on
/// (ceradoc/ceradoc-ruby#669): the Ruby engine that sealed the vectors
/// swallows a PSV table row that follows a comment line between rows, and the
/// Rust engine keeps it. `tests/format_bindings_parity.rs` pins the same
/// divergence at the parse layer; this pins how it surfaces end to end — the
/// recovered row, and nothing else.
fn known_engine_divergence() -> &'static str {
    "ceradoc/spec/fixtures/selagraph/rice.sel"
}

fn recovered_row() -> &'static str {
    "| Extraneous matter: inorganic footnote:[Inorganic extraneous matter includes stones, sand, dust, etc.] | 0,5 | 0,5 | 0,5 | 0,5\n"
}

#[test]
fn engine_to_selagraph_matches_ruby_canonical_bytes() {
    let expected = canonical_outputs();
    let engine = ceradoc::Engine::new(ceradoc::SELAGRAPH_ARTIFACT).expect("engine loads");

    let root = repo_root().join("roundtrip/vectors/selagraph/hub");
    let mut inputs = Vec::new();
    collect(&root, "input", &mut inputs);
    inputs.sort();
    assert_eq!(inputs.len(), 28, "expected the sealed input vector set (28)");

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
        match engine.to_selagraph(&input) {
            Ok(actual) if &actual == canonical => checked += 1,
            Ok(actual) if case == known_engine_divergence() => {
                // The Rust engine recovers exactly one row the sealing
                // engine lost; with it removed the documents agree.
                let without = actual.replace(recovered_row(), "");
                if without == *canonical {
                    checked += 1;
                } else {
                    failures.push(format!(
                        "{case}: diverges past the #669 recovered row: {}",
                        first_byte_difference(&without, canonical)
                    ));
                }
            }
            Ok(actual) => failures.push(format!(
                "{case}: {}",
                first_byte_difference(&actual, canonical)
            )),
            Err(err) => failures.push(format!("{case}: {err}")),
        }
    }
    if !failures.is_empty() {
        panic!(
            "{} of {} Selagraph inputs diverge:\n{}",
            failures.len(),
            inputs.len(),
            failures.join("\n")
        );
    }
    assert_eq!(checked, 28, "expected 28 checked input vectors");
}

/// The Selagraph lane is a fixed point: serializing the hub and re-reading
/// the result through the parser yields the same canonical bytes again (the
/// round-trip harness's "canonical fixed point" property).
#[test]
fn to_selagraph_is_a_canonical_fixed_point() {
    let engine = ceradoc::Engine::new(ceradoc::SELAGRAPH_ARTIFACT).expect("engine loads");
    let mut failures = Vec::new();
    for (case, hub) in sealed_layer("hub") {
        let first = selagraph_from_core(&hub)
            .and_then(|model| serialize_selagraph_model(&model))
            .expect("hub serializes");
        let second = engine
            .to_selagraph(&first)
            .unwrap_or_else(|err| panic!("{case}: reparse failed: {err}"));
        if first != second {
            failures.push(format!("{case}: {}", first_byte_difference(&second, &first)));
        }
    }
    if !failures.is_empty() {
        panic!("canonical form is not a fixed point:\n{}", failures.join("\n"));
    }
}

/// A malformed model must be reported, never a panic and never a silent
/// `to_s` of the input.
#[test]
fn malformed_input_returns_errors() {
    assert!(serialize_selagraph_model(&serde_json::json!({"model": "Nope"})).is_err());
    assert!(serialize_selagraph_model(&serde_json::json!(null)).is_err());
    assert!(serialize_selagraph_model(&serde_json::json!(42)).is_err());
    assert!(selagraph_to_core(&serde_json::json!({"model": "Admonition"})).is_err());
    assert!(selagraph_to_core(&serde_json::json!("text")).is_err());
    assert!(selagraph_from_core(&serde_json::json!({"type": "PassBlock"})).is_ok());
}
