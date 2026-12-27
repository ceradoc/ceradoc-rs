//! Bytes-in → bytes-out parity for the AsciiDoc → Markdown conversion
//! fast path (#542): `Engine::convert_asciidoc_to_markdown` must equal
//! Ruby `Ceradoc.convert(input, from: :asciidoc, to: :markdown)` for
//! every sealed AsciiDoc hub vector.
//!
//! Excluded from the fixture, because both lanes refuse them with the
//! `MDTBL001` policy error (ceradoc/ceradoc-ruby#704 — a cell holding a
//! bullet list cannot be represented by a GFM cell):
//! `roundtrip/corpus/iso/rice2023/{body/body-fr,
//! sections-en/04-specifications, sections-fr/04-specifications}.adoc`.
//! Their refusal is covered by `tests/markdown_table_cell_policy.rs`.

use serde_json::Value;
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn asciidoc_to_markdown_matches_ruby_for_every_hub_vector() {
    let artifact = fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
        .expect("adoc artifact");
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");
    let fixture_text = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/adoc_to_markdown_expected.json"),
    )
    .expect("conversion fixture");
    let expected: Value = serde_json::from_str(&fixture_text).expect("fixture json");
    let expected = expected.as_object().expect("fixture mapping");
    assert_eq!(expected.len(), 110, "expected 110 conversion vectors");

    let root = repo_root().join("roundtrip/vectors/asciidoc/hub");
    let mut failures = Vec::new();
    let mut checked = 0usize;
    for (rel, want) in expected {
        let input_path = root.join(format!("{rel}.input"));
        let input = fs::read_to_string(&input_path)
            .unwrap_or_else(|e| panic!("{}: {e}", input_path.display()));
        match engine.convert_asciidoc_to_markdown(&input) {
            Ok(actual) => {
                checked += 1;
                let want = want.as_str().unwrap_or_default();
                if actual != want {
                    let a: Vec<char> = actual.chars().collect();
                    let e: Vec<char> = want.chars().collect();
                    let idx = a
                        .iter()
                        .zip(e.iter())
                        .position(|(x, y)| x != y)
                        .unwrap_or_else(|| a.len().min(e.len()));
                    let start = idx.saturating_sub(60);
                    failures.push(format!(
                        "{rel}: first diff at char {idx}\n  rust: {:?}\n  ruby: {:?}",
                        a[start..(idx + 120).min(a.len())]
                            .iter()
                            .collect::<String>(),
                        e[start..(idx + 120).min(e.len())]
                            .iter()
                            .collect::<String>()
                    ));
                }
            }
            Err(error) => failures.push(format!("{rel}: transform failed: {error}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} vectors diverge:\n{}",
        failures.len(),
        expected.len(),
        failures
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(checked, 110);
}
