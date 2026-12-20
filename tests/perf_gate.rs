//! Performance regression smoke gate (#544): the shared engine must stay
//! far from pathological on the canonical README document and artifact
//! initialization. Thresholds are intentionally generous — this catches
//! order-of-magnitude regressions, not micro-benchmark noise.

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn engine_initialization_and_parse_throughput_gate() {
    let artifact =
        fs::read_to_string(repo_root().join("grammar/ceradoc-adoc.artifact.json"))
            .expect("artifact");
    let input = fs::read_to_string(
        repo_root().join("roundtrip/vectors/asciidoc/format-model/README.adoc.input"),
    )
    .expect("README vector input");

    let started = Instant::now();
    let engine = ceradoc::Engine::new(&artifact).expect("engine loads");
    let init = started.elapsed();
    assert!(
        init.as_secs_f64() < 5.0,
        "engine initialization took {init:?} (budget 5s)"
    );

    let started = Instant::now();
    for iteration in 0..10 {
        let value = engine
            .parse("document", &input)
            .unwrap_or_else(|e| panic!("iteration {iteration}: {e}"));
        assert_eq!(value["model"], "Document");
    }
    let parse = started.elapsed();
    assert!(
        parse.as_secs_f64() < 15.0,
        "10 README parses took {parse:?} (budget 15s)"
    );
    println!(
        "perf gate: init {:.1}ms, 10 README parses {:.1}ms",
        init.as_secs_f64() * 1000.0,
        parse.as_secs_f64() * 1000.0
    );
}
