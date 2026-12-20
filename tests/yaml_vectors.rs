//! YAML parity over the sealed vector set (#542): every sealed YAML
//! serialization parses through yeptris-rs into the same JSON value as
//! its sibling sealed JSON serialization.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect_yaml(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("vectors dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_yaml(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("yaml") {
            out.push(path);
        }
    }
}

#[test]
fn sealed_yaml_vectors_match_their_json_twins_through_yeptris() {
    let root = repo_root().join("roundtrip/vectors");
    let mut yaml_files = Vec::new();
    collect_yaml(&root, &mut yaml_files);
    yaml_files.sort();
    assert!(
        yaml_files.len() >= 300,
        "expected the sealed YAML vectors, found {}",
        yaml_files.len()
    );

    let mut failures = Vec::new();
    for yaml_path in &yaml_files {
        let json_path = yaml_path.with_extension("json");
        if !json_path.exists() {
            continue;
        }
        let yaml_text = fs::read_to_string(yaml_path).expect("yaml text");
        let json_text = fs::read_to_string(&json_path).expect("json text");
        let json_value: Value = serde_json::from_str(&json_text).expect("json value");
        match ceradoc::yaml::parse_yaml(&yaml_text) {
            Ok(yaml_value) => {
                if yaml_value != json_value {
                    failures.push(format!(
                        "{}: YAML value differs from JSON twin",
                        yaml_path.display()
                    ));
                }
            }
            Err(error) => failures.push(format!("{}: {error}", yaml_path.display())),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} YAML vectors failed:\n{}",
        failures.len(),
        yaml_files.len(),
        failures.iter().take(10).cloned().collect::<Vec<_>>().join("\n")
    );
}
