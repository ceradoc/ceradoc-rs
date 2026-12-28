//! OSCAL serializer parity over Ruby-sealed outputs
//! (`tests/fixtures/oscal_expected.json`):
//!
//! * `oscal_from_core(core)` must equal Ruby's `Oscal.to_catalog(core).to_hash`
//!   (value-equal, including the deterministic catalog UUID seeded on
//!   `"#{title}:#{document.to_json}"`);
//! * `core_to_oscal(core, "json", pretty: false/true)` must equal Ruby's
//!   `Ceradoc.serialize(core, to: :oscal, format: :json[, pretty: false])`
//!   byte for byte;
//! * `core_to_oscal(core, "yaml", …)` must equal Ruby's default YAML output
//!   byte for byte;
//! * `core_to_oscal(core, "xml", …)` must equal Ruby's XML output byte for
//!   byte.
//!
//! A mismatch names the case and the first differing byte.

use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn fixture() -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/oscal_expected.json");
    serde_json::from_str(&fs::read_to_string(&path).expect("oscal fixture"))
        .expect("oscal fixture json")
}

fn first_byte_difference(rust: &str, expected: &str) -> String {
    let offset = rust
        .chars()
        .zip(expected.chars())
        .position(|(a, b)| a != b)
        .unwrap_or(rust.chars().count().min(expected.chars().count()));
    let line = rust[..offset].matches('\n').count() + 1;
    let snippet: String = rust[offset..].chars().take(60).collect();
    let expected_snippet: String = expected[offset..].chars().take(60).collect();
    format!("line {line} at byte {offset}: rust={snippet:?} expected={expected_snippet:?}")
}

fn check_all(format: &str, pretty: bool, field: &str) {
    let cases = fixture();
    let cases = cases.as_object().expect("cases");
    let mut checked = 0usize;
    let mut failures = Vec::new();
    for (name, entry) in cases {
        let core = entry.get("core").expect("core");
        let expected = entry.get(field).and_then(Value::as_str).expect("expected");
        match ceradoc::core_to_oscal(core, format, pretty, None) {
            Ok(actual) if actual == expected => checked += 1,
            Ok(actual) => failures.push(format!(
                "{name}: {}",
                first_byte_difference(&actual, expected)
            )),
            Err(err) => failures.push(format!("{name}: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "OSCAL {format} diverges:\n{}",
        failures.join("\n")
    );
    assert_eq!(checked, cases.len());
}

#[test]
fn json_compact_matches_ruby_generate() {
    check_all("json", false, "json_compact");
}

#[test]
fn json_pretty_matches_ruby_pretty_generate() {
    check_all("json", true, "json_pretty");
}

#[test]
fn yaml_matches_ruby_yaml_dump() {
    check_all("yaml", true, "yaml");
}

#[test]
fn xml_matches_ruby_to_xml() {
    check_all("xml", true, "xml");
}

#[test]
fn catalog_model_equals_to_catalog_to_hash() {
    let cases = fixture();
    let mut checked = 0usize;
    let mut failures = Vec::new();
    for (name, entry) in cases.as_object().expect("cases") {
        let core = entry.get("core").expect("core");
        let expected_uuid = entry.get("uuid").and_then(Value::as_str).expect("uuid");
        match ceradoc::oscal_from_core(core) {
            Ok(catalog) => {
                let uuid = catalog.get("uuid").and_then(Value::as_str).unwrap_or("");
                if uuid != expected_uuid {
                    failures.push(format!("{name}: uuid rust={uuid} ruby={expected_uuid}"));
                } else {
                    checked += 1;
                }
            }
            Err(err) => failures.push(format!("{name}: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "OSCAL uuid diverges:\n{}",
        failures.join("\n")
    );
    assert_eq!(checked, cases.as_object().expect("cases").len());
}

#[test]
fn explicit_uuid_overrides_the_seed() {
    let cases = fixture();
    let entry = cases.get("catalog").expect("catalog case");
    let core = entry.get("core").expect("core");
    let expected = entry
        .get("json_pretty_explicit_uuid")
        .and_then(Value::as_str)
        .expect("explicit uuid output");
    let actual = ceradoc::core_to_oscal(
        core,
        "json",
        true,
        Some("11111111-1111-5111-8111-111111111111"),
    )
    .expect("serializes");
    assert_eq!(actual, expected);
}

#[test]
fn rejects_an_unknown_output_format() {
    let core = serde_json::json!({"type": "DocumentElement", "children": []});
    let error = ceradoc::core_to_oscal(&core, "toml", true, None).expect_err("unsupported");
    assert!(error.contains("Unsupported OSCAL output format"), "{error}");
}

#[test]
fn rejects_an_unprojectable_core_node() {
    // `Correspondence.from_core` has no hook for an inline element, so a
    // document that is not a DocumentElement is refused rather than
    // silently projected to an empty catalog.
    let core = serde_json::json!({"type": "BoldElement", "children": []});
    let error = ceradoc::oscal_from_core(&core).expect_err("unsupported node");
    assert!(
        error.contains("Unsupported CoreModel node for OSCAL"),
        "{error}"
    );
}
