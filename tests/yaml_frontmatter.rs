//! YAML/frontmatter lane (#542): parsing and emitting YAML 1.2 through
//! yeptris-rs, and frontmatter bodies from the sealed corpus.

use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn parses_yaml_mappings_into_the_json_model() {
    let value = ceradoc::yaml::parse_yaml(
        "title: Configuration\nparent: Guides\nnav_order: 4\ntags:\n  - docs\n  - guide\n",
    )
    .expect("yaml parses");
    assert_eq!(value["title"], "Configuration");
    assert_eq!(value["parent"], "Guides");
    assert_eq!(value["nav_order"], 4);
    assert_eq!(value["tags"], serde_json::json!(["docs", "guide"]));
}

#[test]
fn emits_yaml_that_round_trips() {
    let value = serde_json::json!({"title": "Doc", "count": 2, "items": ["a", "b"]});
    let text = ceradoc::yaml::to_yaml(&value).expect("yaml emits");
    assert!(text.contains("title: Doc"));
    let parsed = ceradoc::yaml::parse_yaml(&text).expect("emitted yaml parses");
    assert_eq!(parsed, value);
}

#[test]
fn parses_empty_frontmatter_as_none() {
    assert_eq!(
        ceradoc::yaml::parse_frontmatter("  \n").expect("blank"),
        None
    );
}

#[test]
fn parses_sealed_corpus_frontmatter() {
    let input = fs::read_to_string(
        repo_root().join("roundtrip/vectors/asciidoc/format-model/docs/_guides/configuration.adoc.input"),
    )
    .expect("vector input");
    let (frontmatter, body) = ceradoc::split_frontmatter(&input);
    let frontmatter = frontmatter.expect("frontmatter detected");
    let parsed = ceradoc::yaml::parse_frontmatter(&frontmatter)
        .expect("frontmatter yaml parses")
        .expect("frontmatter present");
    assert_eq!(parsed["title"], "Configuration");
    assert_eq!(parsed["nav_order"], 4);
    assert!(body.starts_with("= Configuration Guide"));
}
