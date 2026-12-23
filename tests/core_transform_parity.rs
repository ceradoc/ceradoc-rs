//! CoreModel hub parity for the AsciiDoc `ToCoreModel` transform port:
//! `Engine::parse_to_core` (parse + inflate the format model, then run the
//! Rust transform) must equal every sealed hub vector byte-structurally
//! (compared as parsed JSON values).

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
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

#[test]
fn adoc_to_core_matches_every_hub_vector() {
    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
            .expect("adoc artifact");
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");
    let root = repo_root().join("roundtrip/vectors/asciidoc/hub");
    let mut files = Vec::new();
    collect_json(&root, &mut files);
    files.sort();
    assert_eq!(
        files.len(),
        113,
        "expected the sealed hub vector set (113), got {}",
        files.len()
    );

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for path in &files {
        let json = fs::read_to_string(path).expect("vector json");
        let expected: Value = serde_json::from_str(&json).expect("expected json parses");
        let input_path = path.with_extension("input");
        let input = fs::read_to_string(&input_path).expect("vector input");
        let name = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        match engine.parse_to_core(&input) {
            Ok(actual) => {
                checked += 1;
                if let Some(diff) = first_difference(&actual, &expected, "$") {
                    failures.push(format!("{name}: {diff}"));
                }
            }
            Err(err) => failures.push(format!("{name}: transform failed: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} vectors diverge:\n{}",
        failures.len(),
        files.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(checked, 113, "expected 113 checked hub vectors");
    println!("checked {checked} hub vectors, 0 diffs");
}

#[test]
fn standalone_adoc_to_core_entry_point_matches_a_vector() {
    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
            .expect("adoc artifact");
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");
    let dir = repo_root().join("roundtrip/vectors/asciidoc/hub/edge");
    let json_path = dir.join("inline-markup.json");
    let expected: Value =
        serde_json::from_str(&fs::read_to_string(&json_path).expect("expected json"))
            .expect("expected parses");
    let input = fs::read_to_string(json_path.with_extension("input")).expect("input");
    let format_model = engine
        .parse("document", &input)
        .expect("format model parses");
    let actual =
        ceradoc::adoc_core::adoc_to_core(&format_model).expect("standalone transform succeeds");
    if let Some(diff) = first_difference(&actual, &expected, "$") {
        panic!("standalone adoc_to_core diverges: {diff}");
    }
}
