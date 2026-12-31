//! Syntax-neutral document-profile labels (ceradoc-ruby#783).
//!
//! The same constructs carry the same `document_profile` label from every
//! carrier syntax, and the label survives the Mirror projection.

use serde_json::Value;
use std::collections::BTreeMap;

fn collect_profiles(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let Some(profile) = map.get("document_profile").and_then(Value::as_str) {
                out.push(profile.to_string());
            }
            for child in map.values() {
                collect_profiles(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_profiles(item, out);
            }
        }
        _ => {}
    }
}

fn collect_section_labels(value: &Value, out: &mut BTreeMap<String, String>) {
    match value {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("SectionElement") {
                if let (Some(title), Some(profile)) = (
                    map.get("title").and_then(Value::as_str),
                    map.get("document_profile").and_then(Value::as_str),
                ) {
                    out.insert(title.to_string(), profile.to_string());
                }
            }
            for child in map.values() {
                collect_section_labels(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_section_labels(item, out);
            }
        }
        _ => {}
    }
}

fn profile_tally(value: &Value) -> BTreeMap<String, usize> {
    let mut profiles = Vec::new();
    collect_profiles(value, &mut profiles);
    let mut tally = BTreeMap::new();
    for profile in profiles {
        *tally.entry(profile).or_insert(0) += 1;
    }
    tally
}

fn expected_sections() -> BTreeMap<String, String> {
    [
        ("Bibliography", "bibliography"),
        ("Scope", "scope"),
        ("Terms and definitions", "terms"),
        ("Sampling", "clause"),
        ("Annex A (informative) Determination of defects", "annex"),
    ]
    .into_iter()
    .map(|(title, profile)| (title.to_string(), profile.to_string()))
    .collect()
}

const ASCIIDOC: &str = "\
= Rice

[bibliography]
== Bibliography

[NOTE]
====
A note.
====

[example]
====
An example.
====

== Scope

== Terms and definitions

== Sampling

== Annex A (informative) Determination of defects
";

const MARKDOWN: &str = "\
# Bibliography

::: note
A note.
:::

::: example
An example.
:::

# Scope

# Terms and definitions

# Sampling

# Annex A (informative) Determination of defects
";

const SELAGRAPH: &str = "\
~~ Bibliography
type: iso-standard.section.bibliography

{
type: admonition
kind: note

A note.
}

{
type: example
title: An example

An example.
}

~~ Scope
type: iso-standard.section.scope

~~ Terms and definitions
type: iso-standard.section.terms

~~ Sampling
type: iso-standard.section.clause

~~ Annex A (informative) Determination of defects
type: iso-standard.section.annex
";

#[test]
fn every_syntax_assigns_the_same_document_profiles() {
    let adoc_engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("adoc engine");
    let selagraph_engine =
        ceradoc::Engine::new(ceradoc::SELAGRAPH_ARTIFACT).expect("selagraph engine");

    let adoc = adoc_engine.parse_to_core(ASCIIDOC).expect("adoc core");
    let markdown = adoc_engine
        .parse_markdown_to_core(MARKDOWN)
        .expect("markdown core");
    let selagraph = selagraph_engine
        .parse_selagraph_to_core(SELAGRAPH)
        .expect("selagraph core");

    for (name, core) in [
        ("asciidoc", &adoc),
        ("markdown", &markdown),
        ("selagraph", &selagraph),
    ] {
        let mut sections = BTreeMap::new();
        collect_section_labels(core, &mut sections);
        assert_eq!(sections, expected_sections(), "{name}: section labels");
        let tally = profile_tally(core);
        assert_eq!(tally.get("note"), Some(&1), "{name}: note label");
        assert_eq!(tally.get("example"), Some(&1), "{name}: example label");
    }

    assert_eq!(profile_tally(&adoc), profile_tally(&markdown));
    assert_eq!(profile_tally(&adoc), profile_tally(&selagraph));
}

#[test]
fn mirror_projection_carries_the_document_profile() {
    let adoc_engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("adoc engine");
    let core = adoc_engine.parse_to_core(ASCIIDOC).expect("adoc core");
    let mirror = ceradoc::mirror::core_to_mirror(&core).expect("mirror");

    let mut attrs_profiles = Vec::new();
    fn walk(value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(map) => {
                if let Some(profile) = map
                    .get("attrs")
                    .and_then(|attrs| attrs.get("document_profile"))
                    .and_then(Value::as_str)
                {
                    out.push(profile.to_string());
                }
                for child in map.values() {
                    walk(child, out);
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }
    walk(&mirror, &mut attrs_profiles);
    for profile in [
        "bibliography",
        "scope",
        "terms",
        "clause",
        "annex",
        "note",
        "example",
    ] {
        assert!(
            attrs_profiles.iter().any(|p| p == profile),
            "mirror attrs missing {profile}: {attrs_profiles:?}"
        );
    }
}
