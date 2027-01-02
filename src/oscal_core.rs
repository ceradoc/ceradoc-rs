//! CoreModel hub JSON -> OSCAL catalog model JSON.
//!
//! The Rust port of `Ceradoc::Oscal::Transform::FromCoreModel` and its
//! declared correspondence table (`ceradoc/grammar/ceradoc-oscal.correspondences.yml`):
//! a CoreModel document projects to an OSCAL catalog — its direct sections
//! become groups, their sections controls, theirs parts — with definition
//! lists projected to OSCAL properties and block prose collected per part.
//!
//! OSCAL is a serializer lane only: there is no OSCAL parser, and no
//! format-model layer. The catalog wire this produces is what
//! `oscal_serialize` writes as JSON, YAML or XML (`Ceradoc::Oscal.serialize`).

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Default OSCAL version stamped into the metadata when none is given.
const DEFAULT_OSCAL_VERSION: &str = "1.0.0";

/// Project a CoreModel document into the OSCAL catalog model wire (the
/// `Ceradoc::Oscal::Catalog#to_hash` shape — the serializer wraps it under
/// the `catalog` root key).
pub fn oscal_from_core(core: &Value) -> Result<Value, String> {
    oscal_from_core_with_uuid(core, None)
}

/// Like [`oscal_from_core`], with an explicit catalog UUID
/// (`Ceradoc.serialize(core, to: :oscal, uuid: ...)`).
pub fn oscal_from_core_with_uuid(core: &Value, uuid: Option<&str>) -> Result<Value, String> {
    let mut transform = Transform {
        id_counters: BTreeMap::new(),
        explicit_uuid: uuid.map(str::to_string),
    };
    transform.transform(core, None)
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn type_of(v: &Value) -> Option<&str> {
    get(v, "type").and_then(Value::as_str)
}

fn items_of<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn to_s(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Array(items)) => items.iter().map(|x| to_s(Some(x))).collect(),
        Some(Value::Object(_)) => String::new(),
    }
}

/// Ruby `String#strip`: ASCII whitespace plus NUL.
fn ruby_strip(text: &str) -> String {
    text.trim_matches(|c: char| {
        matches!(c, '\0' | ' ' | '\t' | '\n' | '\r' | '\u{000B}' | '\u{000C}')
    })
    .to_string()
}

fn truthy_value(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

fn is_empty_value(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// Insert a field, dropping the empty values the generated lutaml writer
/// leaves off the wire.
fn insert(map: &mut Map<String, Value>, key: &str, value: Value) {
    if !is_empty_value(&value) {
        map.insert(key.to_string(), value);
    }
}

// ---------------------------------------------------------------------------
// Correspondence: CoreModel class -> projection hook
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hook {
    Document,
    Section,
    DefinitionList,
    Block,
    ListBlock,
    ListItem,
    Table,
    TextContent,
}

/// The declared correspondence table resolved through the CoreModel class
/// ancestors (`Correspondence.from_core`): the nearest ancestor that names a
/// hook wins; an unlisted class has no projection and is an error.
fn hook_for(type_name: &str) -> Option<Hook> {
    match type_name {
        "DocumentElement" => Some(Hook::Document),
        "SectionElement" => Some(Hook::Section),
        "DefinitionList" => Some(Hook::DefinitionList),
        "ListBlock" => Some(Hook::ListBlock),
        "ListItem" => Some(Hook::ListItem),
        "Table" => Some(Hook::Table),
        "TextContent" => Some(Hook::TextContent),
        // Block and every Block subclass (the resolved correspondence walk).
        "Block"
        | "AbstractBlock"
        | "AnnotationBlock"
        | "CommentBlock"
        | "EmbeddedContent"
        | "ExampleBlock"
        | "FrontmatterBlock"
        | "HorizontalRuleBlock"
        | "ListingBlock"
        | "LiteralBlock"
        | "OpenBlock"
        | "ParagraphBlock"
        | "PartintroBlock"
        | "PassBlock"
        | "QuoteBlock"
        | "ReviewerBlock"
        | "SidebarBlock"
        | "SourceBlock"
        | "StemBlock"
        | "VerseBlock" => Some(Hook::Block),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// CoreModel -> OSCAL catalog
// ---------------------------------------------------------------------------

struct Transform {
    id_counters: BTreeMap<String, i64>,
    explicit_uuid: Option<String>,
}

impl Transform {
    fn project_document(&mut self, document: &Value) -> Result<Value, String> {
        let uuid = self.explicit_uuid.clone();
        let mut catalog = Map::new();
        insert(
            &mut catalog,
            "uuid",
            Value::String(self.catalog_uuid(document, uuid.as_deref())),
        );
        insert(&mut catalog, "metadata", build_metadata(document));
        let mut groups = Vec::new();
        for section in direct_sections(document) {
            groups.push(self.build_section(section, Role::Group)?);
        }
        insert(&mut catalog, "groups", Value::Array(groups));
        Ok(Value::Object(catalog))
    }

    fn transform(&mut self, node: &Value, role: Option<Role>) -> Result<Value, String> {
        if let Some(items) = node.as_array() {
            let mut out = Vec::new();
            for item in items {
                let value = self.transform(item, role)?;
                if !value.is_null() {
                    out.push(value);
                }
            }
            return Ok(Value::Array(out));
        }
        let type_name = type_of(node).unwrap_or("");
        let hook = hook_for(type_name).ok_or_else(|| {
            format!(
                "Unsupported CoreModel node for OSCAL: {}",
                if type_name.is_empty() {
                    "nil/unknown"
                } else {
                    type_name
                }
            )
        })?;
        match hook {
            Hook::Document => self.project_document(node),
            Hook::Section => match role.unwrap_or(Role::Group) {
                Role::Group => self.build_section(node, Role::Group),
                Role::Control => self.build_section(node, Role::Control),
                Role::Part => self.build_section(node, Role::Part),
            },
            Hook::DefinitionList => Ok(self.project_definition_list(node)),
            Hook::Block => Ok(Value::String(project_block(node))),
            Hook::ListBlock => Ok(Value::String(project_list_block(node))),
            Hook::ListItem => Ok(Value::String(project_list_item(node))),
            Hook::Table => Ok(Value::String(project_table(node))),
            Hook::TextContent => Ok(Value::String(to_s(get(node, "text")))),
        }
    }

    fn build_section(&mut self, section: &Value, role: Role) -> Result<Value, String> {
        match role {
            Role::Group => self.build_group(section),
            Role::Control => self.build_control(section),
            Role::Part => self.build_part(section),
        }
    }

    fn build_group(&mut self, section: &Value) -> Result<Value, String> {
        let id = self.node_id(section, "group");
        let mut group = Map::new();
        insert(&mut group, "id", Value::String(id.clone()));
        let title = section_title(section).unwrap_or_else(|| id.clone());
        insert(&mut group, "title", Value::String(title));
        insert(&mut group, "props", Value::Array(self.props_for(section)?));
        let mut controls = Vec::new();
        for child in direct_sections(section) {
            let control = self.transform(child, Some(Role::Control))?;
            controls.push(control);
        }
        insert(&mut group, "controls", Value::Array(controls));
        Ok(Value::Object(group))
    }

    fn build_control(&mut self, section: &Value) -> Result<Value, String> {
        let id = self.node_id(section, "control");
        let mut control = Map::new();
        insert(&mut control, "id", Value::String(id));
        if let Some(title) = section_title(section) {
            insert(&mut control, "title", Value::String(title));
        }
        insert(
            &mut control,
            "props",
            Value::Array(self.props_for(section)?),
        );
        let mut parts = Vec::new();
        for child in direct_sections(section) {
            let part = self.transform(child, Some(Role::Part))?;
            parts.push(part);
        }
        insert(&mut control, "parts", Value::Array(parts));
        Ok(Value::Object(control))
    }

    fn build_part(&mut self, section: &Value) -> Result<Value, String> {
        let id = self.node_id(section, "part");
        let mut part = Map::new();
        insert(&mut part, "id", Value::String(id.clone()));
        let name = section_title(section).unwrap_or_else(|| id.clone());
        insert(&mut part, "name", Value::String(name));
        if let Some(prose) = self.prose_for(section)? {
            insert(&mut part, "prose", Value::String(prose));
        }
        insert(&mut part, "props", Value::Array(self.props_for(section)?));
        let mut parts = Vec::new();
        for child in direct_sections(section) {
            let nested = self.transform(child, Some(Role::Part))?;
            parts.push(nested);
        }
        insert(&mut part, "parts", Value::Array(parts));
        Ok(Value::Object(part))
    }

    fn props_for(&mut self, section: &Value) -> Result<Vec<Value>, String> {
        let mut props = Vec::new();
        for child in direct_children(section) {
            if type_of(child) == Some("DefinitionList") {
                let value = self.transform(child, None)?;
                if let Value::Array(items) = value {
                    props.extend(items);
                }
            }
        }
        Ok(props)
    }

    fn prose_for(&mut self, section: &Value) -> Result<Option<String>, String> {
        let mut texts: Vec<String> = Vec::new();
        for child in direct_children(section) {
            let Some(hook) = type_of(child).and_then(hook_for) else {
                continue;
            };
            if !matches!(hook, Hook::Block | Hook::ListBlock | Hook::Table) {
                continue;
            }
            let value = self.transform(child, None)?;
            let text = to_s(Some(&value));
            if !text.is_empty() {
                texts.push(text);
            }
        }
        if texts.is_empty() {
            Ok(None)
        } else {
            Ok(Some(texts.join("\n\n")))
        }
    }

    fn project_definition_list(&mut self, list: &Value) -> Value {
        let items: Vec<Value> = items_of(list, "items")
            .iter()
            .filter_map(build_property)
            .collect();
        Value::Array(items)
    }

    fn node_id(&mut self, node: &Value, prefix: &str) -> String {
        if let Some(explicit) = get(node, "id") {
            let text = ruby_strip(&to_s(Some(explicit)));
            if !text.is_empty() {
                return text;
            }
        }
        let counter = self.id_counters.entry(prefix.to_string()).or_insert(0);
        *counter += 1;
        format!("{prefix}_{counter}")
    }

    fn catalog_uuid(&self, document: &Value, explicit: Option<&str>) -> String {
        let attrs = metadata_attrs(document);
        let from_option = explicit.map(str::to_string);
        let from_attrs = attrs.and_then(|attrs| metadata_value(Some(attrs), &["uuid"]));
        let explicit = from_option.or(from_attrs);
        if let Some(explicit) = explicit {
            if !explicit.is_empty() {
                return explicit;
            }
        }
        let seed = format!(
            "{}:{}",
            to_s(get(document, "title")),
            core_to_ruby_json(document)
        );
        let digest = Sha256::digest(seed.as_bytes());
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        let mut chars: Vec<char> = hex.chars().take(32).collect();
        chars[12] = '5';
        let variant = chars[16].to_digit(16).unwrap_or(0) % 4;
        chars[16] = ['8', '9', 'a', 'b'][variant as usize];
        let text: String = chars.iter().collect();
        format!(
            "{}-{}-{}-{}-{}",
            &text[0..8],
            &text[8..12],
            &text[12..16],
            &text[16..20],
            &text[20..32]
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Group,
    Control,
    Part,
}

fn direct_children(node: &Value) -> &[Value] {
    items_of(node, "children")
}

fn direct_sections(node: &Value) -> Vec<&Value> {
    direct_children(node)
        .iter()
        .filter(|child| type_of(child).and_then(hook_for) == Some(Hook::Section))
        .collect()
}

fn section_title(section: &Value) -> Option<String> {
    let title = to_s(get(section, "title"));
    if title.is_empty() {
        None
    } else {
        Some(title)
    }
}

fn metadata_attrs(document: &Value) -> Option<&Value> {
    get(document, "attributes").filter(|attrs| type_of(attrs) == Some("Metadata"))
}

fn metadata_value(attrs: Option<&Value>, keys: &[&str]) -> Option<String> {
    let attrs = attrs?;
    let entries = items_of(attrs, "entries");
    let key = keys.iter().find(|candidate| {
        entries
            .iter()
            .any(|entry| to_s(get(entry, "key")) == **candidate)
    })?;
    let entry = entries
        .iter()
        .find(|entry| to_s(get(entry, "key")) == **key)?;
    Some(unquote(&to_s(get(entry, "value"))))
}

fn unquote(value: &str) -> String {
    let stripped = ruby_strip(value);
    let chars: Vec<char> = stripped.chars().collect();
    if chars.len() >= 2 {
        let first = chars[0];
        let last = chars[chars.len() - 1];
        if (first == '\'' && last == '\'') || (first == '"' && last == '"') {
            return chars[1..chars.len() - 1].iter().collect();
        }
    }
    stripped
}

fn build_metadata(document: &Value) -> Value {
    let attrs = metadata_attrs(document);
    let mut title = to_s(get(document, "title"));
    if title.is_empty() {
        title = metadata_value(attrs, &["title", "doctitle"]).unwrap_or_default();
    }
    let mut metadata = Map::new();
    insert(&mut metadata, "title", Value::String(title));
    for (key, candidates) in [
        ("published", vec!["published"]),
        ("last-modified", vec!["last-modified", "last_modified"]),
        ("version", vec!["version"]),
        ("oscal-version", vec!["oscal-version", "oscal_version"]),
        ("remarks", vec!["remarks"]),
    ] {
        if let Some(value) = metadata_value(attrs, &candidates) {
            insert(&mut metadata, key, Value::String(value));
        }
    }
    if !metadata.contains_key("oscal-version") {
        insert(
            &mut metadata,
            "oscal-version",
            Value::String(DEFAULT_OSCAL_VERSION.to_string()),
        );
    }
    if let Some(annotations) = annotation_remarks(document) {
        let remarks = match metadata.get("remarks").and_then(Value::as_str) {
            Some(existing) if !existing.is_empty() => format!("{existing}\n{annotations}"),
            _ => annotations,
        };
        metadata.insert("remarks".to_string(), Value::String(remarks));
    }
    Value::Object(metadata)
}

/// Render a CHAM annotation layer carried on a CoreModel `DocumentElement`
/// into OSCAL metadata `remarks`, so catalog output does not silently drop
/// annotations.
fn annotation_remarks(document: &Value) -> Option<String> {
    let annotations = items_of(document, "annotations");
    if annotations.is_empty() || type_of(document) != Some("DocumentElement") {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    for annotation in annotations {
        let section = to_s(get(annotation, "section_name"));
        let section = if section.is_empty() {
            "注釋".to_string()
        } else {
            section
        };
        let kind = to_s(get(annotation, "kind"));
        let target = to_s(get(annotation, "target"));
        let headword = to_s(get(annotation, "headword"));
        let value = to_s(get(annotation, "value"))
            .replace('\n', " ")
            .trim()
            .to_string();
        let mut line = format!("[{section}] {kind}");
        if !target.is_empty() {
            line.push_str(&format!(" ({target})"));
        }
        let params: Vec<String> = items_of(annotation, "params")
            .iter()
            .chain(items_of(annotation, "extra_params").iter())
            .filter_map(|param| {
                let key = to_s(get(param, "key"));
                if key.is_empty() {
                    return None;
                }
                let value = to_s(get(param, "value"));
                Some(format!("{key}: {value}"))
            })
            .collect();
        if !params.is_empty() {
            line.push_str(&format!(" [{}]", params.join(", ")));
        }
        if !headword.is_empty() {
            line.push_str(&format!(" {headword}"));
        }
        if !value.is_empty() {
            line.push_str(&format!(": {value}"));
        }
        lines.push(line);
    }
    Some(lines.join("\n"))
}

fn build_property(item: &Value) -> Option<Value> {
    let terms = items_of(item, "terms");
    let term = terms
        .iter()
        .find(|value| !to_s(Some(value)).is_empty())
        .cloned()
        .or_else(|| get(item, "term").cloned())
        .unwrap_or(Value::Null);
    let name = to_s(Some(&term)).to_lowercase();
    let name = ruby_strip(&name);
    if name.is_empty() {
        return None;
    }
    let value = items_of(item, "definitions")
        .iter()
        .map(|definition| to_s(Some(definition)))
        .collect::<Vec<_>>()
        .join(" ");
    let mut property = Map::new();
    insert(&mut property, "name", Value::String(name));
    insert(&mut property, "value", Value::String(value));
    Some(Value::Object(property))
}

// ---------------------------------------------------------------------------
// Block / list / table text
// ---------------------------------------------------------------------------

fn block_flat_text(node: &Value) -> String {
    let content = get(node, "content");
    let children = items_of(node, "children");
    let content_truthy = truthy_value(content);
    if children.is_empty() {
        return to_s(content);
    }
    if content_truthy
        && children
            .iter()
            .all(|child| type_of(child) == Some("TextContent"))
    {
        return to_s(content);
    }
    children
        .iter()
        .map(extract_child_text)
        .collect::<Vec<_>>()
        .join("")
}

fn extract_child_text(child: &Value) -> String {
    match child {
        Value::String(text) => text.clone(),
        Value::Object(_) => match type_of(child) {
            Some("TextContent") => to_s(get(child, "text")),
            Some(_) => block_flat_text(child),
            None => to_s(Some(child)),
        },
        other => to_s(Some(other)),
    }
}

fn project_block(block: &Value) -> String {
    let mut text = block_flat_text(block);
    if text.is_empty() {
        text = to_s(get(block, "content"));
    }
    text
}

fn project_list_block(list: &Value) -> String {
    items_of(list, "items")
        .iter()
        .map(|item| {
            let mut text = to_s(get(item, "content"));
            if text.is_empty() {
                text = block_flat_text(item);
            }
            text
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn project_list_item(item: &Value) -> String {
    let mut text = to_s(get(item, "content"));
    if text.is_empty() {
        text = block_flat_text(item);
    }
    let nested = match get(item, "nested_list") {
        Some(value) if truthy_value(Some(value)) => format!("\n{}", project_list_block(value)),
        _ => String::new(),
    };
    format!("{text}{nested}")
}

fn project_table(table: &Value) -> String {
    items_of(table, "rows")
        .iter()
        .map(|row| {
            items_of(row, "cells")
                .iter()
                .map(|cell| {
                    let mut value = to_s(get(cell, "content"));
                    if value.is_empty() {
                        value = block_flat_text(cell);
                    }
                    value
                })
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// Ruby CoreModel#to_json — the UUID seed
// ---------------------------------------------------------------------------

/// Ruby's `JSON.generate` over a CoreModel model tree: keys in the
/// generated key_value mapping order (`type` discriminator first, then the
/// schema attribute declaration order), UTF-8 passthrough, unset values
/// omitted. The catalog UUID seeds on `"#{title}:#{document.to_json}"`.
pub(crate) fn core_to_ruby_json(value: &Value) -> String {
    let mut out = String::new();
    core_ruby_json_into(value, &mut out);
    out
}

fn core_ruby_json_into(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => push_json_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                core_ruby_json_into(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let type_name = map.get("type").and_then(Value::as_str);
            let mut keys: Vec<String> = Vec::new();
            if let Some(type_name) = type_name {
                if map.contains_key("type") {
                    keys.push("type".to_string());
                }
                if let Some(records) =
                    crate::wire::attr_records("core", type_name).and_then(Value::as_array)
                {
                    for record in records {
                        let Some(name) = record.get("name").and_then(Value::as_str) else {
                            continue;
                        };
                        if map.contains_key(name) && !keys.iter().any(|key| key == name) {
                            keys.push(name.to_string());
                        }
                    }
                }
            }
            for key in map.keys() {
                if !keys.iter().any(|seen| seen == key) {
                    keys.push(key.clone());
                }
            }
            out.push('{');
            let mut first = true;
            for key in keys {
                let Some(item) = map.get(&key) else {
                    continue;
                };
                if item.is_null() {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                push_json_string(&key, out);
                out.push(':');
                core_ruby_json_into(item, out);
            }
            out.push('}');
        }
    }
}

pub(crate) fn push_json_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod cham_annotation_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn carries_cham_annotations_into_metadata_remarks() {
        let core = json!({
            "type": "DocumentElement",
            "title": "測試",
            "children": [{
                "type": "SectionElement",
                "title": "第一章",
                "children": [{
                    "type": "ParagraphBlock",
                    "content": "正文。",
                    "children": [{"type": "TextContent", "text": "正文。"}]
                }]
            }],
            "annotations": [{
                "type": "AnnotationSpan",
                "section_name": "注釋",
                "target": "@range:block:0-block:0",
                "kind": "meaning",
                "headword": "全篇",
                "value": "整體說明"
            }]
        });
        let catalog = oscal_from_core(&core).unwrap();
        let remarks = catalog["metadata"]["remarks"].as_str().unwrap();
        assert!(remarks.contains("[注釋] meaning"), "{remarks}");
        assert!(remarks.contains("@range:block:0-block:0"), "{remarks}");
        assert!(remarks.contains("全篇: 整體說明"), "{remarks}");
    }
}
