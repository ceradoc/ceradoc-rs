//! Shared CHAM conformance corpus (hanologyorg/cham-format conformance/cham).
//!
//! The corpus lives in the specification repository and is consumed by
//! `@hanology/cham` and all ceradoc runtimes. Locate it through
//! `CHAM_CONFORMANCE_DIR` or a sibling `../cham-format` checkout; in CI set
//! `REQUIRE_CHAM_CONFORMANCE=1` so a missing corpus fails instead of skipping.

use ceradoc::{Engine, CHAM_ARTIFACT};
use std::path::PathBuf;

#[derive(Debug)]
struct ExpectedDiagnostic {
    code: String,
    severity: String,
}

#[derive(Debug)]
struct Case {
    name: String,
    path: String,
    valid: bool,
    diagnostics: Vec<ExpectedDiagnostic>,
}

fn corpus_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("CHAM_CONFORMANCE_DIR") {
        return Some(PathBuf::from(dir));
    }
    let sibling = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../cham-format/conformance/cham");
    if sibling.exists() {
        Some(sibling)
    } else {
        None
    }
}

fn parse_manifest(text: &str) -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    let mut current: Option<Case> = None;
    let mut pending_code: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(name) = trimmed.strip_prefix("- name: ") {
            if let Some(case) = current.take() {
                cases.push(case);
            }
            current = Some(Case {
                name: name.trim().to_string(),
                path: String::new(),
                valid: true,
                diagnostics: Vec::new(),
            });
            pending_code = None;
        } else if let Some(case) = current.as_mut() {
            if let Some(path) = trimmed.strip_prefix("path: ") {
                case.path = path.trim().to_string();
            } else if let Some(valid) = trimmed.strip_prefix("valid: ") {
                case.valid = valid.trim() == "true";
            } else if let Some(code) = trimmed.strip_prefix("- code: ") {
                pending_code = Some(code.trim().to_string());
            } else if let Some(severity) = trimmed.strip_prefix("severity: ") {
                if let Some(code) = pending_code.take() {
                    case.diagnostics.push(ExpectedDiagnostic {
                        code,
                        severity: severity.trim().to_string(),
                    });
                }
            }
        }
    }
    if let Some(case) = current.take() {
        cases.push(case);
    }
    cases
}

fn diagnostics_for(engine: &Engine, source: &str) -> Vec<(String, String)> {
    let diagnostics = engine.validate_cham(source).expect("validate_cham");
    diagnostics
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| {
            Some((
                d.get("code")?.as_str()?.to_string(),
                d.get("severity")?.as_str()?.to_string(),
            ))
        })
        .collect()
}

#[test]
fn cham_shared_conformance_corpus() {
    let Some(dir) = corpus_dir() else {
        if std::env::var("REQUIRE_CHAM_CONFORMANCE").as_deref() == Ok("1") {
            panic!("CHAM conformance corpus not found; set CHAM_CONFORMANCE_DIR");
        }
        eprintln!("skipping: CHAM conformance corpus not found");
        return;
    };
    let manifest = std::fs::read_to_string(dir.join("manifest.yaml"))
        .expect("read conformance manifest");
    let cases = parse_manifest(&manifest);
    assert!(!cases.is_empty(), "conformance manifest has no cases");

    let engine = Engine::new(CHAM_ARTIFACT).expect("CHAM engine loads");
    for case in cases {
        let source = std::fs::read_to_string(dir.join(&case.path))
            .unwrap_or_else(|e| panic!("{}: read {}: {e}", case.name, case.path));
        let actual = diagnostics_for(&engine, &source);
        let has_error = actual.iter().any(|(_, severity)| severity == "error");
        assert_eq!(
            !has_error, case.valid,
            "{}: expected valid={} but diagnostics={:?}",
            case.name, case.valid, actual
        );
        for expected in &case.diagnostics {
            assert!(
                actual
                    .iter()
                    .any(|(code, severity)| code == &expected.code && severity == &expected.severity),
                "{}: missing expected {} {} in {:?}",
                case.name,
                expected.code,
                expected.severity,
                actual
            );
        }
    }
}
