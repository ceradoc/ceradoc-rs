//! Rust PARG compile/seal parity (#541): compiling the repository's
//! `.parg` sources through `ceradoc::compile_artifact` reproduces
//! the Ruby compiler's semantics hash and source hash, embeds the
//! model-bindings table, and seals an artifact that `parsanol` loads
//! and verifies.

use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn repo_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        
        .join(rel)
}

fn fixture() -> Value {
    let text = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compile_parity.json"),
    )
    .expect("compile parity fixture");
    serde_json::from_str(&text).expect("fixture json")
}

fn compile_and_check(grammar: &str, fixture_key: &str) {
    let source = fs::read_to_string(repo_path(&format!("grammar/{grammar}.parg")))
        .expect("parg source");
    let stored_artifact = fs::read_to_string(repo_path(&format!(
        "grammar/{grammar}.artifact.json"
    )))
    .expect("stored artifact");
    let stored: Value = serde_json::from_str(&stored_artifact).expect("stored json");
    let bindings = stored.get("model_bindings").expect("model_bindings");

    let text = ceradoc::compile_artifact(&source, Some(bindings)).expect("compiles");
    let envelope: Value = serde_json::from_str(&text).expect("compiled json");
    let expected = &fixture()[fixture_key];

    assert_eq!(
        envelope["source_hash"], expected["source_hash"],
        "{grammar}: source_hash must match the Ruby compiler"
    );
    assert_eq!(
        envelope["semantics_hash"], expected["semantics_hash"],
        "{grammar}: semantics_hash must match the Ruby compiler"
    );
    assert_eq!(
        envelope["model_bindings"], *bindings,
        "{grammar}: bindings table must be embedded"
    );

    // The sealed artifact must pass parsanol's checksum tiers and parse.
    let artifact = parsanol::parg::PargArtifact::from_json(&text)
        .unwrap_or_else(|e| panic!("{grammar}: sealed artifact does not load: {e}"));
    assert_eq!(
        artifact.envelope_value()["semantics_hash"],
        expected["semantics_hash"]
    );
    // Host-only grammars carry Ruby-tier custom atoms the portable Rust
    // parser cannot execute; portable ones must parse through it.
    if envelope
        .get("host_only")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        assert!(envelope["customs"]
            .as_object()
            .is_some_and(|c| !c.is_empty()));
    } else {
        ceradoc::parse_shape(&text, "document", "= T\n\nhello\n")
            .unwrap_or_else(|e| panic!("{grammar}: compiled artifact does not parse: {e}"));
    }
}

#[test]
fn asciidoc_compile_matches_ruby_semantics() {
    compile_and_check("ceradoc-adoc", "asciidoc");
}

#[test]
fn markdown_compile_matches_ruby_semantics_with_custom_atoms() {
    compile_and_check("ceradoc-markdown", "markdown");
}

#[test]
fn compiled_markdown_artifact_carries_customs_and_host_only() {
    let source = fs::read_to_string(repo_path("grammar/ceradoc-markdown.parg"))
        .expect("parg source");
    let stored: Value = serde_json::from_str(
        &fs::read_to_string(repo_path("grammar/ceradoc-markdown.artifact.json"))
            .expect("stored artifact"),
    )
    .expect("stored json");
    let text =
        ceradoc::compile_artifact(&source, stored.get("model_bindings")).expect("compiles");
    let envelope: Value = serde_json::from_str(&text).expect("compiled json");
    assert_eq!(envelope["host_only"], Value::Bool(true));
    let customs = envelope["customs"].as_object().expect("customs map");
    assert_eq!(
        customs.get("line_ending").and_then(Value::as_str),
        Some("Ceradoc::Markdown::Parser::Ign::LineEnding")
    );
    assert!(envelope["entries"]["document"]["grammar"]["atoms"]
        .as_array()
        .expect("atoms")
        .iter()
        .any(|atom| atom.get("CustomRef").is_some()));
}

#[test]
fn sealing_detects_a_tampered_artifact() {
    let source =
        fs::read_to_string(repo_path("grammar/ceradoc-adoc.parg")).expect("parg source");
    let text = ceradoc::compile_artifact(&source, None).expect("compiles");
    let tampered = text.replace("\"version\":\"", "\"version\": \"");
    assert!(parsanol::parg::PargArtifact::from_json(&tampered).is_err());
}
