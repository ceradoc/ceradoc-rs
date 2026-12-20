//! CoreModel hub JSON -> AsciiDoc format-model wire JSON parity: the Rust
//! FromCoreModel port must equal Ruby's
//! `Ceradoc::AsciiDoc::Transform::FromCoreModel.transform(core)` wire JSON
//! for every sealed hub vector.

use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect_inputs(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("vector dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_inputs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("input") {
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
fn from_core_model_matches_every_hub_vector() {
    let fixture_path =
        repo_root().join("tests/fixtures/adoc_from_core_expected.json");
    let fixture: Value =
        serde_json::from_str(&fs::read_to_string(&fixture_path).expect("from-core fixture"))
            .expect("fixture json");
    let expected: HashMap<String, Value> = fixture
        .as_object()
        .expect("fixture object")
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    let root = repo_root().join("roundtrip/vectors/asciidoc/hub");
    let mut files = Vec::new();
    collect_inputs(&root, &mut files);
    files.sort();
    assert_eq!(
        files.len(),
        109,
        "expected the sealed hub vector set (109), got {}",
        files.len()
    );

    let mut checked = 0usize;
    let mut failures = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .display()
            .to_string()
            .trim_end_matches(".input")
            .to_string();
        let core_path = path.with_extension("json");
        let core: Value = serde_json::from_str(
            &fs::read_to_string(&core_path).expect("hub core json"),
        )
        .expect("hub core json parses");
        let want = expected
            .get(&rel)
            .unwrap_or_else(|| panic!("missing expected FromCoreModel output for {rel}"));
        match ceradoc::adoc_serialize::from_core_model(&core) {
            Ok(actual) => {
                checked += 1;
                if let Some(diff) = first_difference(&actual, want, "$") {
                    failures.push(format!("{rel}: {diff}"));
                }
            }
            Err(err) => failures.push(format!("{rel}: from_core_model failed: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} hub vectors diverge:\n{}",
        failures.len(),
        files.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(checked, 109, "expected 109 checked hub vectors");
    println!("checked {checked} hub vectors, 0 diffs");
}
