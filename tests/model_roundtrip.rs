//! Generated-model round-trip over the full sealed vector set (#390):
//! every sealed JSON vector across all three model layers (CoreModel
//! hub, AsciiDoc format-model, Markdown format-model — 644 vectors
//! total) deserializes into the generated typed Rust structs and
//! round-trips without loss.

use ceradoc::models_gen::adoc::AdocModel;
use ceradoc::models_gen::core::CoreModel;
use ceradoc::models_gen::md::MdModel;
use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

fn collect_json_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("vector dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_json_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("json") {
            out.push(path);
        }
    }
}

fn check_layer<T: DeserializeOwned + Serialize + PartialEq + std::fmt::Debug>(
    label: &str,
    rel_dir: &str,
    min_expected: usize,
) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("roundtrip/vectors")
        .join(rel_dir);
    let mut files = Vec::new();
    collect_json_files(&root, &mut files);
    files.sort();
    assert!(
        files.len() >= min_expected,
        "{label}: expected at least {min_expected} vectors, found {}",
        files.len()
    );

    let mut failures = Vec::new();
    for path in &files {
        let text = fs::read_to_string(path).expect("read vector");
        let name = path.strip_prefix(&root).unwrap_or(path).display().to_string();
        match serde_json::from_str::<T>(&text) {
            Ok(model) => {
                let reserialized = serde_json::to_string(&model).expect("re-serialize");
                match serde_json::from_str::<T>(&reserialized) {
                    Ok(reloaded) if reloaded == model => {}
                    Ok(_) => failures.push(format!("{name}: reloaded model differs")),
                    Err(e) => failures.push(format!("{name}: reload failed: {e}")),
                }
            }
            Err(e) => failures.push(format!("{name}: decode failed: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{label}: {}/{} vectors failed:\n{}",
        failures.len(),
        files.len(),
        failures.iter().take(15).cloned().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn core_model_hub_asciidoc_vectors_round_trip_as_typed_rust_structs() {
    check_layer::<CoreModel>("hub/asciidoc", "asciidoc/hub", 80);
}

#[test]
fn core_model_hub_markdown_vectors_round_trip_as_typed_rust_structs() {
    check_layer::<CoreModel>("hub/markdown", "markdown/hub", 230);
}

#[test]
fn asciidoc_format_model_vectors_round_trip_as_typed_rust_structs() {
    check_layer::<AdocModel>("format-model/asciidoc", "asciidoc/format-model", 80);
}

#[test]
fn markdown_format_model_vectors_round_trip_as_typed_rust_structs() {
    check_layer::<MdModel>("format-model/markdown", "markdown/format-model", 230);
}
