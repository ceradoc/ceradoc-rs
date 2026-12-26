//! End-to-end AsciiDoc round-trip byte parity: `Engine::to_adoc(input)` must
//! equal Ruby's
//! `Ceradoc::AsciiDoc.serialize(Ceradoc.parse(input, format: :asciidoc))`
//! for every sealed input vector.

use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect_inputs(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("vector dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_inputs(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("input") {
            out.push(path);
        }
    }
}

#[test]
fn engine_to_adoc_matches_every_input_vector() {
    let fixture_path =
        repo_root().join("tests/fixtures/adoc_roundtrip_expected.json");
    let fixture: Value =
        serde_json::from_str(&fs::read_to_string(&fixture_path).expect("roundtrip fixture"))
            .expect("fixture json");
    let expected: HashMap<String, String> = fixture
        .as_object()
        .expect("fixture object")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().expect("string").to_string()))
        .collect();

    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
            .expect("adoc artifact");
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");
    let root = repo_root().join("roundtrip/vectors/asciidoc/hub");
    let mut files = Vec::new();
    collect_inputs(&root, &mut files);
    files.sort();
    assert_eq!(
        files.len(),
        113,
        "expected the sealed input vector set (113), got {}",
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
            .trim_end_matches(".input")
            .to_string();
        let input = fs::read_to_string(path).expect("input");
        let want = expected
            .get(&rel)
            .unwrap_or_else(|| panic!("missing expected round-trip output for {rel}"));
        match engine.to_adoc(&input) {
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
                        actual.chars().skip(prefix).take(160).collect::<String>(),
                        want.chars().skip(prefix).take(160).collect::<String>()
                    ));
                }
            }
            Err(err) => failures.push(format!("{rel}: to_adoc failed: {err}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} input vectors diverge:\n{}",
        failures.len(),
        files.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert_eq!(checked, 113, "expected 113 checked input vectors");
    println!("checked {checked} input vectors, 0 diffs");
}

#[test]
fn verbatim_block_delimiter_emits_at_declared_length() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[source,asciidoc]\n-----\n[source,ruby]\n----\nputs 1\n----\n-----\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert_eq!(
        serialized,
        "\n\n[source,asciidoc]\n----\n[source,ruby]\n----\nputs 1\n----\n----\n\n",
        "block delimiters are emitted at the length the model declares, never \
         lengthened for content (shadow-lane parity with the Ruby serializer)"
    );
}

#[test]
fn table_cell_escapes_its_delimiter() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[cols=\"1,1\"]\n|===\n|a `x\\|y` b |c\n|===\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(
        serialized.contains("`x\\|y`"),
        "a table cell's escaped delimiter must stay escaped: {serialized:?}"
    );
    assert_eq!(
        engine.to_adoc(input).expect("to_adoc"),
        serialized,
        "the to_adoc lane must escape the cell delimiter the same way"
    );
    assert_eq!(
        engine
            .serialize_core_to_adoc(&engine.parse_to_core(&serialized).expect("reparse"))
            .expect("reserialize"),
        serialized,
        "the escaped cell must re-parse and serialize as a fixed point"
    );

    // An AsciiDoc-style (`a`) cell holds nested block content, which its
    // own serializers escape; the cell delimiter stays untouched there.
    let table = serde_json::json!({
        "model": "Table",
        "rows": [{
            "model": "TableRow",
            "columns": [
                {"model": "TableCell", "content": ["a|b"]},
                {"model": "TableCell", "content": ["c|d"], "style": "a"}
            ]
        }]
    });
    let rendered = ceradoc::adoc_serialize::serialize_adoc_model(&table).expect("serialize");
    assert!(
        rendered.contains("| a\\|b"),
        "a plain cell escapes its delimiter: {rendered:?}"
    );
    assert!(
        rendered.contains("a| c|d"),
        "an asciidoc cell keeps its content unescaped: {rendered:?}"
    );
}
