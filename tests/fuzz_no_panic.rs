//! Fuzz / no-panic gate (#544): malformed document inputs, malformed
//! raw trees, and malformed grammar sources must never panic — they
//! return `Ok` or a deterministic `Err` from the engine.

use serde_json::{json, Map, Value};
use std::fs;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn adoc_artifact() -> String {
    fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
        .expect("adoc artifact")
}

/// Small deterministic xorshift PRNG so the corpus is reproducible.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

const TOKENS: [&str; 45] = [
    "=", "==", "===", "*", "**", "***", "_", "__", "`", "```", "[", "]", "[source,ruby]",
    "|", "|===", "---", "-", ".", "..", ":", "::", ":::", "\n", "\n\n", " ", "\t", "a",
    "é", "1", "#", "#", "{", "}", "<", ">", "\"", "//", "// ", "+", "^", "~", "\\",
    "include::x[]", "footnote:[x]", "xref:a[",
];

#[test]
fn random_document_text_never_panics() {
    let artifact = adoc_artifact();
    let engine = catch_unwind(|| ceradoc::Engine::new(&artifact))
        .expect("engine construction panicked")
        .expect("engine loads");

    let mut rng = Rng(0x5eed_1234_abcd_ef01);
    let mut failures = Vec::new();
    for case in 0..160 {
        let len = rng.below(36);
        let mut input = String::new();
        for _ in 0..len {
            if rng.below(8) == 0 {
                let ch = char::from_u32(0x20 + rng.below(0x2000) as u32).unwrap_or('x');
                input.push(ch);
            } else {
                input.push_str(TOKENS[rng.below(TOKENS.len())]);
            }
        }
        let result = catch_unwind(AssertUnwindSafe(|| {
            let _ = engine.parse("document", &input);
            let _ = engine.parse_shape("document", &input);
        }));
        if result.is_err() {
            failures.push(format!("case {case}: {input:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "parser panicked on {} inputs:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn random_json(rng: &mut Rng, depth: usize) -> Value {
    if depth == 0 {
        match rng.below(6) {
            0 => Value::Null,
            1 => Value::Bool(rng.below(2) == 0),
            2 => json!(rng.below(1000) as i64),
            3 => json!(format!("text-{}", rng.below(100))),
            4 => json!([rng.below(10)]),
            _ => Value::Object(Map::new()),
        }
    } else {
        match rng.below(4) {
            0 => {
                let mut map = Map::new();
                for _ in 0..rng.below(5) {
                    let key = ["model", "lines", "text", "paragraph", "value", "line"]
                        [rng.below(6)];
                    map.insert(key.to_string(), random_json(rng, depth - 1));
                }
                Value::Object(map)
            }
            1 => {
                let mut items = Vec::new();
                for _ in 0..rng.below(4) {
                    items.push(random_json(rng, depth - 1));
                }
                Value::Array(items)
            }
            _ => random_json(rng, 0),
        }
    }
}

#[test]
fn random_raw_trees_never_panic_in_inflate() {
    let artifact = adoc_artifact();
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");
    let mut rng = Rng(0x0bad_c0de_1234_5678);
    let mut panics = Vec::new();
    for case in 0..160 {
        let raw = random_json(&mut rng, 3);
        if catch_unwind(AssertUnwindSafe(|| {
            let _ = engine.inflate(&raw);
        }))
        .is_err()
        {
            panics.push(format!("case {case}: {raw}"));
        }
    }
    assert!(
        panics.is_empty(),
        "inflate panicked on {} raw trees:\n{}",
        panics.len(),
        panics.join("\n")
    );
}

#[test]
fn malformed_artifacts_and_sources_are_errors_not_panics() {
    let mut rng = Rng(0xfeed_face_0000_0001);
    for case in 0..80 {
        let len = rng.below(120);
        let garbage: String = (0..len)
            .map(|_| char::from_u32(1 + rng.below(126) as u32).unwrap_or('x'))
            .collect();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let _ = ceradoc::Engine::new(&garbage);
            let _ = ceradoc::compile_artifact(&garbage, None);
        }));
        assert!(result.is_ok(), "case {case}: panicked on {garbage:?}");
    }
}

#[test]
fn truncated_artifact_is_rejected_without_panic() {
    let artifact = adoc_artifact();
    for fraction in [0usize, 1, 100, 1000, 5000] {
        let cut = (artifact.len() * fraction / 10000).min(artifact.len());
        let truncated = &artifact[..cut];
        let result = catch_unwind(|| ceradoc::Engine::new(truncated));
        assert!(result.is_ok(), "panicked at cut {cut}");
        assert!(result.unwrap().is_err(), "truncated artifact accepted at {cut}");
    }
}
