//! ODT and DOCX fixture parity: the Rust hub lanes must materialize the
//! same CoreModel as the Ruby lane. The expected `.core.json` files are
//! `CoreModel#to_json` produced by the Ruby lane (`CERADOC_NATIVE=0`) for
//! the same package bytes.
//!
//! Models are compared as parsed JSON values and by canonical
//! serialization (sorted keys, compact), the parity property the sealed
//! vector conformance runner uses.

use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn canonical(value: &Value) -> String {
    fn sort(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(String, Value)> = map
                    .iter()
                    .map(|(key, value)| (key.clone(), sort(value)))
                    .collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                let mut out = serde_json::Map::new();
                for (key, value) in entries {
                    out.insert(key, value);
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(sort).collect()),
            other => other.clone(),
        }
    }
    serde_json::to_string(&sort(value)).unwrap_or_default()
}

fn first_difference(a: &Value, b: &Value, path: &str) -> Option<String> {
    if a == b {
        return None;
    }
    match (a, b) {
        (Value::Object(ma), Value::Object(mb)) => {
            for key in ma.keys().chain(mb.keys().filter(|k| !ma.contains_key(*k))) {
                match (ma.get(key), mb.get(key)) {
                    (Some(x), Some(y)) => {
                        if let Some(diff) = first_difference(x, y, &format!("{path}.{key}")) {
                            return Some(diff);
                        }
                    }
                    (x, y) => {
                        return Some(format!(
                            "{path}.{key}: rust={} expected={}",
                            x.map(Value::to_string).unwrap_or_else(|| "<missing>".into()),
                            y.map(Value::to_string).unwrap_or_else(|| "<missing>".into())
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
                            x.map(Value::to_string).unwrap_or_else(|| "<missing>".into()),
                            y.map(Value::to_string).unwrap_or_else(|| "<missing>".into())
                        ));
                    }
                }
            }
            None
        }
        _ => Some(format!("{path}: rust={a} expected={b}")),
    }
}

fn check_fixture(name: &str, actual: Result<Value, String>) {
    let expected_text = fs::read_to_string(fixtures_dir().join(format!("{name}.core.json")))
        .expect("expected core json fixture");
    let expected: Value = serde_json::from_str(&expected_text).expect("expected json parses");
    let actual = actual.unwrap_or_else(|error| panic!("{name}: lane failed: {error}"));
    if let Some(diff) = first_difference(&actual, &expected, "$") {
        panic!("{name}: CoreModel diverges at {diff}");
    }
    assert_eq!(
        canonical(&actual),
        canonical(&expected),
        "{name}: canonical CoreModel JSON differs from Ruby"
    );
}

#[test]
fn odt_to_core_matches_ruby_core_model() {
    for name in ["odt_sample", "odt_rich"] {
        let bytes = fs::read(fixtures_dir().join(format!("{name}.odt"))).expect("odt fixture");
        check_fixture(name, ceradoc::odt_to_core(&bytes));
    }
}

fn docx_names() -> Vec<&'static str> {
    vec![
        "docx_headings",
        "docx_table",
        "docx_table_styled",
        "docx_formatting",
        "docx_rich_formatting",
        "docx_list",
        "docx_ordered_list",
        "docx_styles",
        "docx_pagebreak",
        "docx_complex",
    ]
}

#[test]
fn docx_to_core_matches_ruby_core_model() {
    for name in docx_names() {
        let bytes = fs::read(fixtures_dir().join(format!("{name}.docx"))).expect("docx fixture");
        check_fixture(name, ceradoc::docx_to_core(&bytes));
    }
}

#[test]
fn core_to_docx_roundtrips_like_ruby() {
    // The golden is Ruby's `parse -> FromCoreModel/serialize -> parse`
    // CoreModel JSON for each fixture.
    for name in docx_names() {
        let expected_text = fs::read_to_string(
            fixtures_dir().join(format!("{name}.roundtrip.core.json")),
        )
        .expect("roundtrip core json fixture");
        let expected: Value = serde_json::from_str(&expected_text).expect("golden json parses");
        let source_bytes =
            fs::read(fixtures_dir().join(format!("{name}.docx"))).expect("docx fixture");
        let core = ceradoc::docx_to_core(&source_bytes)
            .unwrap_or_else(|error| panic!("{name}: parse failed: {error}"));
        let serialized = ceradoc::core_to_docx(&core)
            .unwrap_or_else(|error| panic!("{name}: serialize failed: {error}"));
        let reparsed = ceradoc::docx_to_core(&serialized)
            .unwrap_or_else(|error| panic!("{name}: reparse failed: {error}"));
        if let Some(diff) = first_difference(&reparsed, &expected, "$") {
            panic!("{name}: roundtrip CoreModel diverges at {diff}");
        }
        assert_eq!(
            canonical(&reparsed),
            canonical(&expected),
            "{name}: roundtrip canonical CoreModel diverges from Ruby"
        );
        // Serialization is deterministic.
        assert_eq!(
            serialized,
            ceradoc::core_to_docx(&core).expect("serialize again"),
            "{name}: core_to_docx is not deterministic"
        );
    }
}

#[test]
fn malformed_containers_are_loud_errors() {
    let odt_error = ceradoc::odt_to_core(b"not a zip").expect_err("odt must fail");
    assert!(odt_error.contains("malformed ODT package"), "{odt_error}");
    let docx_error = ceradoc::docx_to_core(b"not a zip").expect_err("docx must fail");
    assert!(docx_error.contains("malformed DOCX package"), "{docx_error}");
    let odt = fs::read(fixtures_dir().join("odt_sample.odt")).expect("odt fixture");
    assert!(ceradoc::docx_to_core(&odt).is_err());
}
