//! Syntax-neutral document-profile labels (ceradoc-ruby#783).
//!
//! A document profile is the Metanorma flavour document scheme: the label
//! that says what a node means for downstream processing, whatever carrier
//! syntax the document arrived in. This is the Rust counterpart of Ruby's
//! `Ceradoc::CoreModel::DocumentProfile`: after a format lane produces the
//! CoreModel hub JSON, [`assign`] stamps the typed `document_profile`
//! attribute on every node whose CoreModel construct declares a profile —
//! a section's declared type or style, its conventional heading, an
//! admonition's annotation type, an example block, or a typed block.
//!
//! The label assignment is idempotent and runs only on the lanes Ruby also
//! stamps (AsciiDoc, Markdown, Selagraph), so the Rust hub JSON matches the
//! sealed vectors byte for value.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

/// Assign the document-profile label to every node of a CoreModel JSON tree.
pub fn assign(value: &mut Value) {
    match value {
        Value::Array(items) => {
            for item in items {
                assign(item);
            }
        }
        Value::Object(map) => {
            if let Some(label) = label_for(map) {
                map.insert(
                    "document_profile".to_string(),
                    Value::String(label.to_string()),
                );
            }
            for (key, child) in map.iter_mut() {
                if key == "document_profile" {
                    continue;
                }
                assign(child);
            }
        }
        _ => {}
    }
}

/// The profile label of one CoreModel node, or `None` when the node has no
/// document-profile meaning.
fn label_for(map: &Map<String, Value>) -> Option<&'static str> {
    let type_name = str_field(map, "type").unwrap_or("");
    match type_name {
        "SectionElement" => Some(section_label(map).unwrap_or("clause")),
        "AnnotationBlock" => annotation_label(map),
        "ExampleBlock" => Some("example"),
        "TypedBlock" => typed_block_label(map),
        _ => block_label(map),
    }
}

fn str_field<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

/// Declared type/style/annotation spellings mapped to profile labels.
fn style_labels(spelling: &str) -> Option<&'static str> {
    match spelling {
        "bibliography" | "references" => Some("bibliography"),
        "appendix" | "annex" => Some("annex"),
        "abstract" => Some("abstract"),
        "glossary" | "glossary_and_definitions" => Some("glossary"),
        "preface" => Some("preface"),
        "introduction" => Some("introduction"),
        "foreword" => Some("foreword"),
        "acknowledgements" | "acknowledgments" => Some("acknowledgements"),
        "normref" | "normative_references" => Some("normref"),
        "scope" => Some("scope"),
        "terms" | "terms_and_defs" | "definitions" => Some("terms"),
        "clause" => Some("clause"),
        "example" => Some("example"),
        "note" => Some("note"),
        "tip" => Some("tip"),
        "warning" => Some("warning"),
        "important" => Some("important"),
        "caution" => Some("caution"),
        _ => None,
    }
}

/// `iso-standard.section.scope` -> `scope`; `*.terms_and_defs` -> `terms`.
fn style_label(type_name: &str) -> Option<&'static str> {
    let segment = type_name.rsplit('.').next().unwrap_or("").to_lowercase();
    if let Some(label) = style_labels(&segment) {
        return Some(label);
    }
    let underscored = segment.replace('-', "_");
    style_labels(&underscored)
}

fn section_label(map: &Map<String, Value>) -> Option<&'static str> {
    declared_section_label(map)
        .or_else(|| heading_label(str_field(map, "title").unwrap_or("")))
        .or_else(|| heading_label(metadata_value(map, "heading").unwrap_or("")))
}

fn declared_section_label(map: &Map<String, Value>) -> Option<&'static str> {
    let style = metadata_value(map, "style").or_else(|| metadata_value(map, "role"));
    if let Some(style) = style {
        if let Some(label) = style_labels(&style.to_lowercase()) {
            return Some(label);
        }
    }
    if let Some(Value::Array(attributes)) = map.get("element_attributes") {
        for attribute in attributes {
            let Some(attribute) = attribute.as_object() else {
                continue;
            };
            if str_field(attribute, "name") != Some("type") {
                continue;
            }
            if let Some(label) = style_label(str_field(attribute, "value").unwrap_or("")) {
                return Some(label);
            }
        }
    }
    None
}

fn metadata_value<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    let metadata = map.get("attributes")?.as_object()?;
    if str_field(metadata, "type") != Some("Metadata") {
        return None;
    }
    let entries = metadata.get("entries")?.as_array()?;
    for entry in entries {
        let Some(entry) = entry.as_object() else {
            continue;
        };
        if str_field(entry, "key") == Some(key) {
            return entry.get("value").and_then(Value::as_str);
        }
    }
    None
}

fn heading_label(title: &str) -> Option<&'static str> {
    let text = normalize_heading(title);
    if text.is_empty() {
        return None;
    }
    heading_patterns()
        .iter()
        .find(|(pattern, _)| pattern.is_match(&text))
        .map(|(_, label)| *label)
}

fn heading_patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            (r"(?i)^foreword\b", "foreword"),
            (r"(?i)^introduction\b", "introduction"),
            (r"(?i)^scope\b", "scope"),
            (r"(?i)^normative references\b", "normref"),
            (r"(?i)^terms and definitions\b", "terms"),
            (r"(?i)^terms & definitions\b", "terms"),
            (r"(?i)^terms\z", "terms"),
            (r"(?i)^bibliography\b", "bibliography"),
            (r"(?i)^annex\b", "annex"),
            (r"(?i)^appendix\b", "annex"),
        ]
        .into_iter()
        .map(|(pattern, label)| (Regex::new(pattern).expect("heading pattern"), label))
        .collect()
    })
}

/// Strip section numbering and decoration before matching a conventional
/// heading: `1 Scope`, `4.1 Terms and definitions`, `Annex A (informative)`,
/// `Scope =`.
fn normalize_heading(title: &str) -> String {
    static NUMBERING: OnceLock<Regex> = OnceLock::new();
    static LEADING: OnceLock<Regex> = OnceLock::new();
    static TRAILING: OnceLock<Regex> = OnceLock::new();
    let numbering = NUMBERING.get_or_init(|| {
        Regex::new(r"(?i)^(?:[A-Z]?\d+(?:\.\d+)*\.?|[IVXLCDM]+\.)\s+")
            .expect("numbering pattern")
    });
    let leading = LEADING.get_or_init(|| Regex::new(r"^[.=\-~\s]+").expect("leading pattern"));
    let trailing = TRAILING.get_or_init(|| Regex::new(r"[.=\-~\s]+$").expect("trailing pattern"));
    let stripped = title.trim();
    let stripped = numbering.replace(stripped, "");
    let stripped = leading.replace(&stripped, "");
    trailing.replace(&stripped, "").into_owned()
}

fn admonition_label(spelling: &str) -> Option<&'static str> {
    let lowered = spelling.to_lowercase();
    match lowered.as_str() {
        "note" => Some("note"),
        "tip" => Some("tip"),
        "warning" => Some("warning"),
        "important" => Some("important"),
        "caution" => Some("caution"),
        _ => None,
    }
}

fn annotation_label(map: &Map<String, Value>) -> Option<&'static str> {
    admonition_label(str_field(map, "annotation_type").unwrap_or(""))
}

fn typed_block_label(map: &Map<String, Value>) -> Option<&'static str> {
    let type_name = str_field(map, "type_name").unwrap_or("");
    let segment = type_name.rsplit('.').next().unwrap_or("").to_lowercase();
    if segment == "admonition" {
        let kind = map
            .get("entries")
            .and_then(Value::as_array)
            .and_then(|entries| {
                entries.iter().find_map(|entry| {
                    let entry = entry.as_object()?;
                    if str_field(entry, "key") == Some("kind") {
                        entry.get("value").and_then(Value::as_str)
                    } else {
                        None
                    }
                })
            })
            .unwrap_or("");
        return Some(admonition_label(kind).unwrap_or("note"));
    }
    if let Some(label) = style_labels(&segment) {
        return Some(label);
    }
    let underscored = segment.replace('-', "_");
    style_labels(&underscored)
}

/// A generic Block whose `block_semantic_type` names a profile label
/// (`example`, `note`, a section role) carries that label.
fn block_label(map: &Map<String, Value>) -> Option<&'static str> {
    let semantic = str_field(map, "block_semantic_type")?.to_lowercase();
    if semantic.is_empty() {
        return None;
    }
    if let Some(label) = style_labels(&semantic) {
        return Some(label);
    }
    let underscored = semantic.replace('-', "_");
    style_labels(&underscored)
}
