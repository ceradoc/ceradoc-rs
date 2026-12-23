//! Markdown `FromCoreModel` parity: the Rust transform on every sealed
//! Markdown hub vector must equal the Ruby-generated expected
//! format-model JSON fixture (structural comparison).

use serde_json::Value;
use std::collections::BTreeMap;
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
fn markdown_from_core_matches_every_expected_fixture() {
    let fixture_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/markdown_from_core.json");
    let expected_all: BTreeMap<String, Value> =
        serde_json::from_str(&fs::read_to_string(&fixture_path).expect("fixture"))
            .expect("fixture parses");
    assert_eq!(expected_all.len(), 249, "expected 249 from_core fixtures");

    let hub_root = repo_root().join("roundtrip/vectors/markdown/hub");
    let mut files = Vec::new();
    collect_json(&hub_root, &mut files);
    files.sort();
    assert_eq!(files.len(), 249, "expected 249 sealed hub vectors");

    let mut failures = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(&hub_root)
            .unwrap_or(path)
            .display()
            .to_string();
        let core: Value = serde_json::from_str(&fs::read_to_string(path).expect("hub vector json"))
            .expect("hub json parses");
        let Some(expected) = expected_all.get(&rel) else {
            failures.push(format!("{rel}: no expected fixture entry"));
            continue;
        };
        match ceradoc::md_from_core(&core) {
            Ok(value) => {
                if let Some(diff) = first_difference(&value, expected, "$") {
                    failures.push(format!("{rel}: {diff}"));
                }
            }
            Err(err) => failures.push(format!("{rel}: transform failed: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} vectors diverge:\n{}",
        failures.len(),
        files.len(),
        failures
            .iter()
            .take(25)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    println!(
        "checked {} markdown from_core vectors, 0 diffs",
        files.len()
    );
}
