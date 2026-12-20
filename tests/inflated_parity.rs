//! Inflated-tree parity for AsciiDoc (#541): parsing through the
//! engine's raw tree + native Rust bindings hooks produces the same
//! wire JSON as the sealed format-model vectors (the Ruby
//! `Ceradoc::AsciiDoc.parse` lane serialized through the generated
//! lutaml mappings).

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn engine() -> ceradoc::Engine {
    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
            .expect("adoc artifact");
    ceradoc::Engine::new(&artifact).expect("engine loads")
}

fn collect_json(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("vector dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_json(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("json") {
            out.push(path);
        }
    }
}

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

fn has_hook_marker(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            map.contains_key("_hook")
                || map.contains_key("_then")
                || map.values().any(has_hook_marker)
        }
        Value::Array(items) => items.iter().any(has_hook_marker),
        _ => false,
    }
}

#[test]
fn asciidoc_inflated_tree_matches_every_sealed_vector() {
    let engine = engine();
    let root = repo_root().join("roundtrip/vectors/asciidoc/format-model");
    let mut files = Vec::new();
    collect_json(&root, &mut files);
    files.sort();
    assert!(
        files.len() >= 100,
        "expected the sealed vector set, got {}",
        files.len()
    );

    let mut failures = Vec::new();
    for path in &files {
        let json = fs::read_to_string(path).expect("vector json");
        let expected: Value = serde_json::from_str(&json).expect("vector parses");
        let input_path = path.with_extension("input");
        let input = fs::read_to_string(&input_path).expect("vector input");
        let name = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        match engine.parse("document", &input) {
            Ok(actual) => {
                if has_hook_marker(&actual) {
                    failures.push(format!("{name}: hook marker leaked into the inflated tree"));
                }
                if let Some(diff) = first_difference(&actual, &expected, "$") {
                    failures.push(format!("{name}: {diff}"));
                }
            }
            Err(err) => failures.push(format!("{name}: parse failed: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} vectors diverge:\n{}",
        failures.len(),
        files.len(),
        failures
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn inflated_tree_has_no_hook_markers() {
    let engine = engine();
    let input = fs::read_to_string(
        repo_root().join("roundtrip/vectors/asciidoc/format-model/README.adoc.input"),
    )
    .expect("input");
    let value = engine.parse("document", &input).expect("parses");
    assert!(!has_hook_marker(&value));
}
