//! CHAM CoreModel parity, both directions, over the sealed vector corpus
//! (`roundtrip/vectors/cham`):
//!
//! * `to_core(format-model vector)` must equal the sealed `hub` vector
//!   (value-equal) — the Rust port of
//!   `Ceradoc::Cham::Transform::ToCoreModel.transform`.
//! * `serialize(from_core(hub vector))` must equal Ruby's canonical CHAM
//!   bytes (byte-equal) — the Rust port of
//!   `Ceradoc::Cham::Transform::FromCoreModel` + `Serializer`.
//! * `Engine::to_cham(input)` must produce the same canonical bytes end to
//!   end, which also pins the parse lane the transform consumes.
//!
//! A mismatch names the vector and the node path of the first difference.

use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ceradoc::{cham_from_core, cham_to_core, serialize_cham_model};

/// The sealed CHAM vector set: 20 cases per layer.
const VECTORS: usize = 20;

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
    let root = repo_root().join("roundtrip/vectors/cham").join(layer);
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
    let path = repo_root().join("tests/fixtures/cham_roundtrip_expected.json");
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
        match cham_to_core(format_model) {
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
            "{} of {} CHAM vectors diverge:\n{}",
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
        let outcome = cham_from_core(&hub).and_then(|model| serialize_cham_model(&model));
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
            "{} of {} CHAM hub vectors diverge:\n{}",
            failures.len(),
            expected.len(),
            failures.join("\n")
        );
    }
    assert_eq!(checked, VECTORS, "expected {VECTORS} checked hub vectors");
}

#[test]
fn engine_to_cham_matches_ruby_canonical_bytes() {
    let expected = canonical_outputs();
    let engine = ceradoc::Engine::new(ceradoc::CHAM_ARTIFACT).expect("engine loads");

    let root = repo_root().join("roundtrip/vectors/cham/hub");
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
        match engine.to_cham(&input) {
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
            "{} of {} CHAM inputs diverge:\n{}",
            failures.len(),
            expected.len(),
            failures.join("\n")
        );
    }
    assert_eq!(checked, VECTORS, "expected {VECTORS} checked inputs");
}

#[test]
fn adoc_representation_serializes_with_eq_headings() {
    let expected = canonical_outputs();
    let hub_root = repo_root().join("roundtrip/vectors/cham/hub");
    let path = hub_root.join("ceradoc/spec/fixtures/cham/adoc.cham.adoc.json");
    let hub: Value = serde_json::from_str(&fs::read_to_string(&path).expect("adoc hub vector"))
        .expect("hub json");
    let model = cham_from_core(&hub).expect("from core");
    let adoc =
        ceradoc::cham_serialize::serialize_cham_model_with_representation(&model, Some("adoc"))
            .expect("serialize adoc");
    assert!(adoc.contains("\n== 注釋\n"), "{adoc}");
    let markdown = serialize_cham_model(&model).expect("serialize markdown");
    assert_eq!(
        markdown,
        *expected
            .get("ceradoc/spec/fixtures/cham/adoc.cham.adoc")
            .expect("canonical")
    );
    assert!(markdown.contains("\n## 注釋\n"), "{markdown}");
}
