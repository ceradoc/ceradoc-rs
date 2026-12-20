//! Markdown `ToCoreModel` parity: the Rust transform on every sealed
//! Markdown format-model vector must equal the sealed Markdown hub vector
//! byte-structurally (compared as parsed JSON values).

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
fn markdown_to_core_matches_every_hub_vector() {
    let root = repo_root().join("roundtrip/vectors/markdown");
    let format_model_root = root.join("format-model");
    let hub_root = root.join("hub");
    let mut files = Vec::new();
    collect_json(&format_model_root, &mut files);
    files.sort();
    assert_eq!(
        files.len(),
        239,
        "expected the sealed markdown vector set (239), got {}",
        files.len()
    );

    let mut failures = Vec::new();
    for path in &files {
        let rel = path.strip_prefix(&format_model_root).unwrap_or(path);
        let name = rel.display().to_string();
        let actual = match serde_json::from_str::<Value>(
            &fs::read_to_string(path).expect("format-model json"),
        ) {
            Ok(value) => value,
            Err(err) => {
                failures.push(format!("{name}: format-model parse failed: {err}"));
                continue;
            }
        };
        let mut hub_path = hub_root.join(rel);
        hub_path.set_extension("json");
        let expected = match serde_json::from_str::<Value>(
            &fs::read_to_string(&hub_path).expect("hub json"),
        ) {
            Ok(value) => value,
            Err(err) => {
                failures.push(format!("{name}: hub parse failed: {err}"));
                continue;
            }
        };
        match ceradoc::md_to_core(&actual) {
            Ok(value) => {
                if let Some(diff) = first_difference(&value, &expected, "$") {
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
            .take(25)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    println!("checked {} markdown hub vectors, 0 diffs", files.len());
}
