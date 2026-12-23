//! Markdown parse parity: the Rust parser on every sealed Markdown
//! format-model vector must equal the sealed wire JSON (structural
//! comparison, the same shape Ruby `Ceradoc::Markdown.parse(input).to_json`
//! emits).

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
fn markdown_parse_matches_every_format_model_vector() {
    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
            .expect("adoc artifact");
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");

    let root = repo_root().join("roundtrip/vectors/markdown/format-model");
    let mut files = Vec::new();
    collect_json(&root, &mut files);
    files.sort();
    assert_eq!(files.len(), 249, "expected 249 sealed format-model vectors");

    let mut failures = Vec::new();
    let mut passed = 0usize;
    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        let input_path = path.with_extension("input");
        let input = fs::read_to_string(&input_path)
            .unwrap_or_else(|e| panic!("{}: {e}", input_path.display()));
        let expected: Value =
            serde_json::from_str(&fs::read_to_string(path).expect("format-model vector json"))
                .expect("format-model json parses");
        match engine.parse_markdown(&input) {
            Ok(actual) => {
                if let Some(diff) = first_difference(&actual, &expected, "$") {
                    failures.push(format!("{rel}: {diff}"));
                } else {
                    passed += 1;
                }
            }
            Err(err) => failures.push(format!("{rel}: parse failed: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} vectors diverge ({} passed):\n{}",
        failures.len(),
        files.len(),
        passed,
        failures
            .iter()
            .take(12)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(passed, 249);
}
