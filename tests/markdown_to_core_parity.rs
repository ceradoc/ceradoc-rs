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
        249,
        "expected the sealed markdown vector set (249), got {}",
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

#[test]
fn engine_markdown_helpers_match_free_functions() {
    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
            .expect("adoc artifact");
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");
    let hub_root = repo_root().join("roundtrip/vectors/markdown/hub");
    let mut files = Vec::new();
    collect_json(&hub_root, &mut files);
    files.sort();
    assert_eq!(files.len(), 249, "expected 249 sealed markdown hub vectors");

    let mut failures = Vec::new();
    for path in &files {
        let name = path.strip_prefix(&hub_root).unwrap_or(path).display().to_string();
        let input = fs::read_to_string(path.with_extension("input")).expect("input");
        let core: Value =
            serde_json::from_str(&fs::read_to_string(path).expect("hub json"))
                .expect("hub json parses");

        let expected_core = ceradoc::parse_markdown(&input)
            .and_then(|model| ceradoc::md_to_core(&model));
        let actual_core = engine.parse_markdown_to_core(&input);
        if actual_core != expected_core {
            failures.push(format!("{name}: parse_markdown_to_core differs from free functions"));
        }

        let expected_md = ceradoc::md_from_core(&core)
            .and_then(|model| ceradoc::serialize_md_model(&model));
        let actual_md = engine.serialize_core_to_markdown(&core);
        if actual_md != expected_md {
            failures.push(format!("{name}: serialize_core_to_markdown differs from free functions"));
        }

        let expected_adoc = expected_core
            .clone()
            .and_then(|core| ceradoc::adoc_serialize::adoc_to_adoc(&core));
        let actual_adoc = engine.convert_markdown_to_asciidoc(&input);
        if actual_adoc != expected_adoc {
            failures.push(format!("{name}: convert_markdown_to_asciidoc differs from free functions"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} vectors diverge:\n{}",
        failures.len(),
        files.len(),
        failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
    );
    println!("checked {} markdown engine helper vectors, 0 diffs", files.len());
}

#[test]
fn markdown_to_asciidoc_matches_expected_fixture() {
    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
            .expect("adoc artifact");
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");
    let fixture: Value = serde_json::from_str(
        &fs::read_to_string(repo_root().join("tests/fixtures/markdown_to_asciidoc_expected.json"))
            .expect("fixture json"),
    )
    .expect("fixture parses");
    let fixtures = fixture.as_object().expect("fixture object");
    let hub_root = repo_root().join("roundtrip/vectors/markdown/hub");
    let mut failures = Vec::new();
    for (rel, want) in fixtures {
        let input = fs::read_to_string(hub_root.join(format!("{rel}.input")))
            .unwrap_or_else(|e| panic!("{rel}: {e}"));
        match engine.convert_markdown_to_asciidoc(&input) {
            Ok(actual) if actual == want.as_str().unwrap_or_default() => {}
            Ok(actual) => failures.push(format!("{rel}: got {:?}, want {:?}", actual, want)),
            Err(err) => failures.push(format!("{rel}: {err}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!("checked {} markdown -> asciidoc fixtures", fixtures.len());
}
