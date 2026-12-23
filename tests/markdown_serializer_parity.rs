//! Markdown serializer parity: the Rust serializer on every sealed
//! Markdown format-model vector must equal the Ruby-generated expected
//! Markdown text exactly (UTF-8 string equality).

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

fn first_char_diff(actual: &str, expected: &str) -> Option<String> {
    if actual == expected {
        return None;
    }
    let a: Vec<char> = actual.chars().collect();
    let e: Vec<char> = expected.chars().collect();
    let n = a.len().min(e.len());
    for i in 0..n {
        if a[i] != e[i] {
            let start = i.saturating_sub(30);
            let a_end = (i + 30).min(a.len());
            let e_end = (i + 30).min(e.len());
            let a_snip: String = a[start..a_end].iter().collect();
            let e_snip: String = e[start..e_end].iter().collect();
            return Some(format!(
                "first diff at char {i}: rust={:?} expected={:?}\n  rust: {a_snip:?}\n  expected: {e_snip:?}",
                a[i], e[i]
            ));
        }
    }
    Some(format!(
        "length differs: rust={} expected={} (common prefix up to {n} chars)\n  rust tail: {:?}\n  expected tail: {:?}",
        a.len(),
        e.len(),
        a[n..].iter().collect::<String>(),
        e[n..].iter().collect::<String>()
    ))
}

#[test]
fn markdown_serializer_matches_every_expected_text() {
    let fixture_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/markdown_serialized.json");
    let expected_all: BTreeMap<String, String> =
        serde_json::from_str(&fs::read_to_string(&fixture_path).expect("fixture"))
            .expect("fixture parses");
    assert_eq!(expected_all.len(), 249, "expected 249 serialized fixtures");

    let root = repo_root().join("roundtrip/vectors/markdown/format-model");
    let mut files = Vec::new();
    collect_json(&root, &mut files);
    files.sort();
    assert_eq!(files.len(), 249, "expected 249 sealed format-model vectors");

    let mut failures = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        let model: Value =
            serde_json::from_str(&fs::read_to_string(path).expect("format-model vector json"))
                .expect("format-model json parses");
        let Some(expected) = expected_all.get(&rel) else {
            failures.push(format!("{rel}: no expected fixture entry"));
            continue;
        };
        match ceradoc::serialize_md_model(&model) {
            Ok(actual) => {
                if let Some(diff) = first_char_diff(&actual, expected) {
                    failures.push(format!("{rel}: {diff}"));
                }
            }
            Err(err) => failures.push(format!("{rel}: serialize failed: {err}")),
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
            .join("\n\n")
    );
    println!(
        "checked {} markdown serialized vectors, 0 diffs",
        files.len()
    );
}
