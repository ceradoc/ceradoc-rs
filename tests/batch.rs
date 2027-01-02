//! Batch conversion (#47): `convert_many` returns one result per request
//! in request order, isolates a failing item (unknown format, failed
//! conversion, panic) as data, and converts the same documents the
//! single-document lanes do.

use ceradoc::batch::{
    convert_many, convert_many_with_artifact, ConvertRequest, CONVERSION_FAILED,
    UNSUPPORTED_CONVERSION,
};
use ceradoc::Engine;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

const ADOC: &str = "= Title\n\nHello *world*.\n\n* a\n* b\n";
const ADOC_PLAIN: &str = "Hello *world*.\n\n* a\n* b\n";
const MD: &str = "# Title\n\nHello **world**.\n\n- a\n- b\n";
const MD_PLAIN: &str = "Hello **world**.\n\n- a\n- b\n";
const SELAGRAPH: &str = "= T\n\nSome *bold*, _italic_, `mono`.\n";
const SELAGRAPH_PLAIN: &str = "Some *bold*, _italic_, `mono`.\n";
const LATEX: &str = "\\documentclass{article}\n\\begin{document}\n\nJust text\\end{document}\n";
const RST: &str = "T\n=\n\n  quoted\n";
const RST_PLAIN: &str = "quoted\n";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn request(input: &str, from: &str, to: &str) -> ConvertRequest {
    ConvertRequest::new(input, from, to)
}

#[test]
fn mixed_batch_returns_one_result_per_request_in_order() {
    let requests = [
        request(ADOC, "asciidoc", "markdown"),
        request(MD, "markdown", "asciidoc"),
        request(ADOC, "asciidoc", "docx"),
    ];
    let results = convert_many(&requests);
    assert_eq!(results.len(), 3);

    let adoc_engine = Engine::new(ceradoc::ADOC_ARTIFACT).expect("adoc engine");
    assert!(results[0].is_ok(), "{:?}", results[0].error);
    assert_eq!(
        results[0].output(),
        Some(
            adoc_engine
                .convert_asciidoc_to_markdown(ADOC)
                .unwrap()
                .as_str()
        )
    );
    assert!(results[1].is_ok(), "{:?}", results[1].error);
    let adoc = results[1].output().unwrap();
    assert!(adoc.starts_with("= Title"), "{adoc}");
    assert_eq!(results[2].output(), None);
    assert!(!results[2].is_ok());
    assert_eq!(results[2].error_code(), Some(UNSUPPORTED_CONVERSION));
    assert!(
        results[2].error_message().unwrap().contains("docx"),
        "{:?}",
        results[2].error
    );
}

#[test]
fn unknown_source_format_is_an_item_error() {
    let results = convert_many(&[request(ADOC, "docx", "markdown")]);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].error_code(), Some(UNSUPPORTED_CONVERSION));
    assert!(results[0].error_message().unwrap().contains("docx"));
}

#[test]
fn empty_batch_is_empty() {
    assert!(convert_many(&[]).is_empty());
    assert!(convert_many_with_artifact(&[], Some("not an artifact")).is_empty());
}

#[test]
fn a_failing_item_does_not_stop_the_rest() {
    // The AsciiDoc artifact override does not load: every AsciiDoc-source
    // request fails while the Markdown lane still converts (it needs no
    // artifact).
    let requests = [
        request(ADOC, "asciidoc", "markdown"),
        request(MD, "markdown", "asciidoc"),
        request(ADOC, "adoc", "md"),
    ];
    let results = convert_many_with_artifact(&requests, Some("{not a sealed artifact}"));
    assert_eq!(results.len(), 3);
    assert!(!results[0].is_ok());
    assert_eq!(results[0].error_code(), Some(CONVERSION_FAILED));
    assert!(results[1].is_ok(), "{:?}", results[1].error);
    assert!(results[1].output().unwrap().contains("= Title"));
    assert!(!results[2].is_ok());
    assert_eq!(results[2].error_code(), Some(CONVERSION_FAILED));
}

#[test]
fn every_pair_of_the_five_formats_converts_a_plain_document() {
    let samples = [
        ("asciidoc", ADOC_PLAIN),
        ("markdown", MD_PLAIN),
        ("selagraph", SELAGRAPH_PLAIN),
        ("latex", LATEX),
        ("rst", RST_PLAIN),
    ];
    let mut requests = Vec::new();
    for (from, input) in samples {
        for (to, _) in samples {
            requests.push(request(input, from, to));
        }
    }
    let results = convert_many(&requests);
    assert_eq!(results.len(), 25);
    for (request, result) in requests.iter().zip(&results) {
        assert!(
            result.is_ok(),
            "{} -> {}: {:?}",
            request.from,
            request.to,
            result.error
        );
    }
}

#[test]
fn a_document_the_target_lane_cannot_model_is_an_item_error() {
    // Every pair is routed (no pair is an unsupported conversion), but a
    // document the target lane does not model fails that item only: the
    // AsciiDoc header is an unmodelled CoreModel node on the LaTeX lane.
    let samples = [
        ("asciidoc", ADOC),
        ("markdown", MD),
        ("selagraph", SELAGRAPH),
        ("latex", LATEX),
        ("rst", RST),
    ];
    let mut requests = Vec::new();
    for (from, input) in samples {
        for (to, _) in samples {
            requests.push(request(input, from, to));
        }
    }
    let results = convert_many(&requests);
    assert_eq!(results.len(), 25);
    for (request, result) in requests.iter().zip(&results) {
        assert_ne!(
            result.error_code(),
            Some(UNSUPPORTED_CONVERSION),
            "{} -> {}: {:?}",
            request.from,
            request.to,
            result.error
        );
        if request.from == "asciidoc" && request.to == "latex" {
            assert_eq!(result.error_code(), Some(CONVERSION_FAILED));
            assert!(
                result.error_message().unwrap().contains("HeaderElement"),
                "{:?}",
                result.error
            );
        } else {
            assert!(
                result.is_ok(),
                "{} -> {}: {:?}",
                request.from,
                request.to,
                result.error
            );
        }
    }
}

#[test]
fn format_aliases_and_case_are_accepted() {
    let canonical = convert_many(&[request(ADOC, "asciidoc", "markdown")]);
    let aliased = convert_many(&[
        request(ADOC, "adoc", "md"),
        request(ADOC, "AsciiDoc", "Markdown"),
        request(MD, "md", "adoc"),
        request(SELAGRAPH, "sel", "markdown"),
        request(LATEX, "tex", "asciidoc"),
        request(RST, "restructuredtext", "markdown"),
    ]);
    for result in &aliased {
        assert!(result.is_ok(), "{:?}", result.error);
    }
    assert_eq!(aliased[0].output(), canonical[0].output());
    assert_eq!(aliased[1].output(), canonical[0].output());
}

#[test]
fn request_and_result_wire_shape() {
    let request: ConvertRequest = serde_json::from_value(serde_json::json!({
        "input": ADOC,
        "from": "asciidoc",
        "to": "markdown",
    }))
    .expect("request json");
    assert_eq!(request, ConvertRequest::new(ADOC, "asciidoc", "markdown"));

    let results = convert_many(&[request, ConvertRequest::new(ADOC, "asciidoc", "docx")]);

    let ok = serde_json::to_value(&results[0]).unwrap();
    assert_eq!(ok["ok"], serde_json::json!(true));
    assert!(ok["output"].is_string(), "{ok}");
    assert!(ok.get("error").is_none(), "{ok}");

    let bad = serde_json::to_value(&results[1]).unwrap();
    assert_eq!(bad["ok"], serde_json::json!(false));
    assert!(bad.get("output").is_none(), "{bad}");
    assert_eq!(
        bad["error"]["code"],
        serde_json::json!(UNSUPPORTED_CONVERSION)
    );
    assert!(bad["error"]["message"].is_string(), "{bad}");
}

#[test]
fn shared_batch_fixture_replays_identically() {
    // The mixed fixture the Python and TypeScript runtimes replay too:
    // good items on several lanes plus an unknown target format, with the
    // exact per-item results (same order, same error codes and messages).
    let fixture_text =
        fs::read_to_string(repo_root().join("tests/fixtures/batch_mixed.json")).expect("fixture");
    let fixture: Value = serde_json::from_str(&fixture_text).expect("fixture json");
    let requests: Vec<ConvertRequest> =
        serde_json::from_value(fixture["requests"].clone()).expect("fixture requests");
    let expected = &fixture["results"];

    let results = convert_many(&requests);
    let actual = serde_json::to_value(&results).expect("results json");
    assert_eq!(&actual, expected);
}

#[test]
fn batch_matches_the_single_document_lanes() {
    let results = convert_many(&[
        request(ADOC, "asciidoc", "asciidoc"),
        request(ADOC, "asciidoc", "markdown"),
        request(MD, "markdown", "asciidoc"),
    ]);
    let engine = Engine::new(ceradoc::ADOC_ARTIFACT).expect("adoc engine");
    assert_eq!(
        results[0].output(),
        Some(engine.to_adoc(ADOC).unwrap().as_str())
    );
    assert_eq!(
        results[1].output(),
        Some(engine.convert_asciidoc_to_markdown(ADOC).unwrap().as_str())
    );
    assert_eq!(
        results[2].output(),
        Some(engine.convert_markdown_to_asciidoc(MD).unwrap().as_str())
    );
}

#[test]
fn parallel_batch_matches_single_document_conversion_in_order() {
    let documents: Vec<String> = (0..64)
        .map(|i| {
            format!(
                "= Document {i}\n\nHello *world* {i}.\n\n{}\n* a\n* b\n",
                "paragraph\n\n".repeat(i % 5)
            )
        })
        .collect();
    let requests: Vec<ConvertRequest> = documents
        .iter()
        .map(|doc| ConvertRequest::new(doc.clone(), "asciidoc", "markdown"))
        .collect();
    let results = convert_many(&requests);
    assert_eq!(results.len(), documents.len());

    let engine = Engine::new(ceradoc::ADOC_ARTIFACT).expect("adoc engine");
    for (i, result) in results.iter().enumerate() {
        assert!(result.is_ok(), "item {i}: {:?}", result.error);
        assert_eq!(
            result.output(),
            Some(
                engine
                    .convert_asciidoc_to_markdown(&documents[i])
                    .unwrap()
                    .as_str()
            ),
            "item {i}"
        );
    }
}

#[test]
fn parallel_mixed_batch_keeps_request_order() {
    let requests: Vec<ConvertRequest> = (0..32)
        .flat_map(|i| {
            let adoc = format!("= Doc {i}\n\nParagraph {i}.\n");
            let md = format!("# Doc {i}\n\nParagraph {i}.\n");
            let bad = format!("= Doc {i}\n");
            vec![
                ConvertRequest::new(adoc.clone(), "asciidoc", "markdown"),
                ConvertRequest::new(md, "markdown", "asciidoc"),
                ConvertRequest::new(bad, "asciidoc", "docx"),
            ]
        })
        .collect();
    let results = convert_many(&requests);
    assert_eq!(results.len(), requests.len());
    for (i, (request, result)) in requests.iter().zip(&results).enumerate() {
        if request.to == "docx" {
            assert_eq!(
                result.error_code(),
                Some(UNSUPPORTED_CONVERSION),
                "item {i}"
            );
        } else {
            assert!(result.is_ok(), "item {i}: {:?}", result.error);
            assert!(
                result.output().unwrap().contains(&format!("Doc {}", i / 3)),
                "item {i}: {:?}",
                result.output()
            );
        }
    }
}

const CHAM: &str = "---\nid: 1\ntitle: 小池\ngenre: poetry\n---\n\n{1}泉眼{/1}無聲惜細流。\n\n## 注釋\n\n{1} meaning [泉眼][泉水的出口。]\n";

#[test]
fn cham_is_a_batch_format() {
    let requests = [
        request(CHAM, "cham", "markdown"),
        request(CHAM, "cham", "asciidoc"),
        request("# T\n\nSome **text**.\n", "markdown", "cham"),
        request(CHAM, "cham", "cham"),
    ];
    let results = convert_many(&requests);
    assert_eq!(results.len(), 4);
    for (index, result) in results.iter().enumerate() {
        assert!(result.is_ok(), "request {index} failed: {:?}", result.error);
    }
    let cham_engine = Engine::new(ceradoc::CHAM_ARTIFACT).expect("cham engine");
    assert_eq!(
        results[3].output(),
        Some(cham_engine.to_cham(CHAM).unwrap().as_str())
    );
    assert!(results[0].output().unwrap().contains("泉眼無聲惜細流"));
    assert!(results[1].output().unwrap().contains("泉眼無聲惜細流"));
    assert!(results[2].output().unwrap().contains("---"));
}
