//! AsciiDoc format-model -> AsciiDoc text parity: the Rust serializer port
//! must equal Ruby's `to_adoc` output for every sealed format-model vector.

use serde_json::Value;
use std::collections::HashMap;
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

#[test]
fn adoc_serializer_matches_every_format_model_vector() {
    let fixture_path = repo_root().join(
        "tests/fixtures/adoc_serializer_expected.json",
    );
    let fixture: Value =
        serde_json::from_str(&fs::read_to_string(&fixture_path).expect("serializer fixture"))
            .expect("fixture json");
    let expected: HashMap<String, String> = fixture
        .as_object()
        .expect("fixture object")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().expect("string").to_string()))
        .collect();

    let root = repo_root().join("roundtrip/vectors/asciidoc/format-model");
    let mut files = Vec::new();
    collect_json(&root, &mut files);
    files.sort();
    assert_eq!(
        files.len(),
        109,
        "expected the sealed format-model vector set (109), got {}",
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
            .trim_end_matches(".json")
            .to_string();
        let model: Value =
            serde_json::from_str(&fs::read_to_string(path).expect("format-model json"))
                .expect("model parses");
        let want = expected
            .get(&rel)
            .unwrap_or_else(|| panic!("missing expected serializer output for {rel}"));
        match ceradoc::adoc_serialize::serialize_adoc_model(&model) {
            Ok(actual) => {
                checked += 1;
                if &actual != want {
                    let prefix = actual
                        .chars()
                        .zip(want.chars())
                        .take_while(|(a, b)| a == b)
                        .count();
                    failures.push(format!(
                        "{rel}: diverges at char {prefix}\n  rust: {:?}\n  ruby: {:?}",
                        actual.chars().skip(prefix).take(120).collect::<String>(),
                        want.chars().skip(prefix).take(120).collect::<String>()
                    ));
                }
            }
            Err(err) => failures.push(format!("{rel}: serializer failed: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} format-model vectors diverge:\n{}",
        failures.len(),
        files.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(checked, 109, "expected 109 checked format-model vectors");
    println!("checked {checked} format-model vectors, 0 diffs");
}
