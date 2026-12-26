//! Packaging / integrity gate (#544): the sealed grammar artifacts
//! verify through parsanol's checksum tiers and carry their embedded
//! model-bindings tables; the shared model schema's default wire
//! records cover every declared model class.

use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn sealed_artifacts_verify_and_embed_bindings() {
    for name in [
        "ceradoc-adoc",
        "ceradoc-markdown",
        "ceradoc-latex",
        "ceradoc-selagraph",
    ] {
        let text = fs::read_to_string(
            repo_root().join(format!("grammar/{name}.artifact.json")),
        )
        .unwrap_or_else(|e| panic!("{name}: {e}"));
        let artifact = parsanol::parg::PargArtifact::from_json(&text)
            .unwrap_or_else(|e| panic!("{name}: artifact does not verify: {e}"));
        let envelope = artifact.envelope_value();
        assert!(
            envelope.get("checksum").and_then(Value::as_str).is_some(),
            "{name}: canonical checksum missing"
        );
        assert!(
            envelope
                .get("byte_checksum")
                .and_then(Value::as_str)
                .is_some(),
            "{name}: byte checksum missing"
        );
        let bindings = envelope
            .get("model_bindings")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{name}: model_bindings missing"));
        assert_eq!(bindings.get("version").and_then(Value::as_str), Some("1.2"));
        let rules = bindings
            .get("rules")
            .and_then(Value::as_object)
            .expect("rules mapping");
        assert!(!rules.is_empty(), "{name}: bindings rules empty");
        let hooks = bindings
            .get("hooks")
            .and_then(Value::as_object)
            .expect("hooks mapping");
        for (rule_name, rule) in rules {
            if let Some(hook) = rule.get("via").and_then(Value::as_str) {
                assert!(
                    hooks.contains_key(hook),
                    "{name}: rule {rule_name} references undeclared hook {hook}"
                );
            }
            if let Some(then) = rule
                .get("via")
                .and_then(|v| v.get("then"))
                .and_then(Value::as_str)
            {
                assert!(
                    hooks.contains_key(then),
                    "{name}: rule {rule_name} references undeclared then-hook {then}"
                );
            }
        }
    }
}

#[test]
fn model_schema_defaults_cover_every_class() {
    let schema: Value =
        serde_json::from_str(include_str!("../schema/model_schema.json")).expect("schema json");
    let layers = schema["layers"].as_array().expect("layers");
    assert_eq!(layers.len(), 6);
    for layer in layers {
        let id = layer["id"].as_str().expect("layer id");
        let wire_key = layer["wire_key"].as_str().expect("wire key");
        let classes = layer["classes"].as_object().expect("classes");
        let defaults = layer["default_wire"].as_object().expect("default_wire");
        assert_eq!(
            classes.len(),
            defaults.len(),
            "{id}: default_wire must cover every class"
        );
        for (class_name, attrs) in classes {
            let default = defaults
                .get(class_name)
                .unwrap_or_else(|| panic!("{id}/{class_name}: default_wire missing"));
            assert_eq!(
                default.get(wire_key).and_then(Value::as_str),
                Some(class_name.as_str()),
                "{id}/{class_name}: default_wire discriminator"
            );
            for attr in attrs.as_array().expect("attrs array") {
                assert!(attr["name"].is_string());
                assert!(attr["kind"].is_string());
                assert!(attr["collection"].is_boolean());
                assert!(attr["render_nil"].is_boolean());
            }
        }
    }
}

#[test]
fn bundled_artifacts_match_shipped_grammar_files() {
    for (name, bundled) in [
        ("ceradoc-adoc.artifact.json", ceradoc::ADOC_ARTIFACT),
        ("ceradoc-markdown.artifact.json", ceradoc::MARKDOWN_ARTIFACT),
        ("ceradoc-latex.artifact.json", ceradoc::LATEX_ARTIFACT),
        ("ceradoc-selagraph.artifact.json", ceradoc::SELAGRAPH_ARTIFACT),
        ("ceradoc-rst.artifact.json", ceradoc::RST_ARTIFACT),
    ] {
        let on_disk = fs::read_to_string(repo_root().join("grammar").join(name))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(bundled.replace("\r\n", "\n"), on_disk.replace("\r\n", "\n"), "{name}");
    }
}
