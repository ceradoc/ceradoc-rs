//! LML model-schema import and fill-in (ceradoc/ceradoc-rs#33, #56).
//!
//! Selagraph is a model-authoring language: a document imports a model
//! schema written in **LML** (the LutaML Model Language) as its
//! vocabulary and then fills that schema in — the document is the data,
//! the imported model is the shape.
//!
//! # Scope (ceradoc/ceradoc-rs#73)
//!
//! This module is a Ceradoc-owned compatibility and processor surface for
//! the LutaML Model Language (LML) model-schema lane. It is not the
//! document-profile mechanism and parses no Selagraph syntax: a *document
//! profile* is the Metanorma flavour document scheme — the labels Ceradoc
//! assigns to CoreModel nodes for downstream processing, whatever carrier
//! syntax the document arrived in — and is not LutaML LML. The Selagraph
//! language engine is `selagraph-rs`; Ceradoc owns carrier-syntax
//! processing.
//!
//! Everything in this module delegates to `lutaml_rs::lml::LmlRuntime`
//! (`lutaml-rs`'s own LML parser, compiled model, executable codecs,
//! schema generator and transfers): no LML text is parsed in this crate,
//! and no LutaML parser reads Selagraph profile syntax. The wire is JSON in
//! / JSON out, following `crate::wire` conventions, and stays the same
//! across the bindings until the `selagraph-rs` engine is exposed to the
//! Ceradoc runtimes (README, "Scope and ownership").
//!
//! - [`lml_import`] compiles LML schema text into a sealed **vocabulary
//!   table**: namespaces, classes with their attributes (resolved type,
//!   cardinality, required/optional, collection, default, value set,
//!   pattern, mapping facets), enums, data types, primitives, grammars
//!   and the declared XML/key-value mappings, plus the LML transfer
//!   document the table is derived from. The table carries a `sha256:`
//!   checksum over its key-sorted canonical JSON so a vocabulary can be
//!   pinned and compared across runtimes.
//! - [`lml_describe`] answers `model.describe(<class>)` from that same
//!   table: the interpretive mode introspects exactly the vocabulary the
//!   processing mode resolved.
//! - [`lml_fill`] hydrates an instance of a class from a data JSON
//!   (attribute map / metadata block) and returns it as the runtime's
//!   JSON wire, validating required attributes, cardinality, value sets,
//!   patterns and casts.
//! - [`lml_materialize`] serializes the filled instance through the
//!   imported model's own mappings as JSON, YAML, TOML or XML.
//! - [`lml_validate`] returns the validation diagnostics as a typed JSON
//!   list (`code`, `severity`, `message`, `path`, `attribute`), empty
//!   when the data is valid.
//! - [`lml_schema_json`] exposes the runtime's JSON Schema for the
//!   vocabulary.

use lutaml_rs::lml::{
    CompiledAttribute, CompiledClass, CompiledDataType, CompiledEnum, CompiledTypeRef, LmlError,
    LmlErrorKind, LmlLiteral, LmlNamespace, LmlRuntime,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::Error;

/// The `format` discriminator of a vocabulary table emitted by
/// [`lml_import`].
pub const VOCABULARY_FORMAT: &str = "ceradoc.lml.vocabulary/1";

/// Compile LML schema text into the resolved vocabulary table: the
/// classes, attributes, enums, data types, primitives, namespaces and
/// declared mappings the runtime resolved, with a `sha256:` checksum.
///
/// The table is a JSON document:
///
/// - `format` — [`VOCABULARY_FORMAT`];
/// - `model`, `versions` — the declared model name and version map;
/// - `namespaces` — `{name, uri, prefix}` in declaration-name order;
/// - `classes` — one entry per compiled class (`name`, `parent`,
///   `abstract`, `visibility`, `definition`, `comments`, `attributes`,
///   `operations`, `xml_namespace`, `xml_mappings`,
///   `key_value_mappings`);
/// - `enums`, `data_types`, `primitives`, `grammars`;
/// - `document` — the LML transfer document the table is derived from
///   (the runtime's own `transfer::to_json` output), from which
///   [`lml_fill`], [`lml_materialize`], [`lml_validate`] and
///   [`lml_schema_json`] recompile the model;
/// - `checksum` — `sha256:<hex>` over the key-sorted canonical JSON of
///   the table without `checksum`.
pub fn lml_import(lml_text: &str) -> Result<String, Error> {
    let runtime = LmlRuntime::from_lml(lml_text).map_err(|error| error.to_string())?;
    let table = vocabulary_table(&runtime)?;
    serialize(&table)
}

/// One class's definition from a [`lml_import`] vocabulary table — the
/// `model.describe(<class>)` answer: the class's own entry in the table
/// (attributes, cardinalities, defaults, mappings).
pub fn lml_describe(import_json: &str, class_name: &str) -> Result<String, Error> {
    let table = parse_import(import_json)?;
    let class = table
        .get("classes")
        .and_then(Value::as_array)
        .and_then(|classes| {
            classes
                .iter()
                .find(|class| class.get("name").and_then(Value::as_str) == Some(class_name))
        })
        .ok_or_else(|| format!("unknown class: {class_name}"))?;
    serialize(class)
}

/// Hydrate/fill an instance of `class_name` from a data JSON (the
/// metadata block / attribute map) and return the materialized instance
/// as the runtime's JSON wire.
pub fn lml_fill(import_json: &str, class_name: &str, data_json: &str) -> Result<String, Error> {
    let runtime = runtime_from_import(import_json)?;
    let codec = runtime
        .codec(class_name)
        .map_err(|error| error.to_string())?;
    let data = parse_data_json(data_json)?;
    let instance = codec.from_json(&data).map_err(|error| error.to_string())?;
    codec.to_json(&instance).map_err(|error| error.to_string())
}

/// Fill an instance of `class_name` from a data JSON and serialize it
/// through the imported model's own mappings as `json`, `yaml`, `toml`
/// or `xml`.
pub fn lml_materialize(
    import_json: &str,
    class_name: &str,
    data_json: &str,
    format: &str,
) -> Result<String, Error> {
    let runtime = runtime_from_import(import_json)?;
    let codec = runtime
        .codec(class_name)
        .map_err(|error| error.to_string())?;
    let data = parse_data_json(data_json)?;
    let instance = codec.from_json(&data).map_err(|error| error.to_string())?;
    match format {
        "json" => codec.to_json(&instance),
        "yaml" => codec.to_yaml(&instance),
        "toml" => codec.to_toml(&instance),
        "xml" => codec.to_xml(&instance),
        other => {
            return Err(format!(
                "unsupported LML materialize format: {other} (expected json, yaml, toml or xml)"
            ))
        }
    }
    .map_err(|error| error.to_string())
}

/// Validate a data JSON against the imported class schema and return the
/// diagnostics as a typed JSON list — empty (`[]`) when the data is
/// valid.
///
/// Each diagnostic is `{code, severity, message, path, attribute}`:
/// `code` is a stable ceradoc code (`unknown_class`, `unknown_attribute`,
/// `required_attribute`, `cardinality_violation`, `enum_violation`,
/// `pattern_mismatch`, `type_mismatch`, or the runtime error kind),
/// `path` is the class-qualified attribute path the runtime reports
/// (`Ceramic.location`) or the class name, and `attribute` is the
/// attribute name when the diagnostic names one.
///
/// The runtime's own validation answers one error at a time, so a list
/// holds the first violation it reports, plus any undeclared data
/// attribute the runtime's JSON hydrate silently drops (the resolved
/// vocabulary's wire names are checked before validation); a valid
/// instance is `[]`.
pub fn lml_validate(import_json: &str, class_name: &str, data_json: &str) -> Result<String, Error> {
    let table = parse_import(import_json)?;
    let runtime = runtime_from_import_table(&table)?;
    let codec = match runtime.codec(class_name) {
        Ok(codec) => codec,
        Err(error) => {
            let diagnostic = json!({
                "code": "unknown_class",
                "severity": "error",
                "message": error.to_string(),
                "path": class_name,
                "attribute": Value::Null,
            });
            return serialize(&Value::Array(vec![diagnostic]));
        }
    };
    let data = parse_data_json(data_json)?;
    let mut diagnostics = Vec::new();
    match codec.from_json(&data) {
        Ok(_) => {}
        Err(error) => diagnostics.push(diagnostic_value(&error, class_name)),
    }
    let parsed: Value =
        serde_json::from_str(&data).map_err(|error| format!("data json: {error}"))?;
    unknown_attribute_diagnostics(&runtime, class_name, &parsed, &mut diagnostics);
    serialize(&Value::Array(diagnostics))
}

/// The runtime's JSON Schema for the imported vocabulary, as the runtime
/// generates it. `root` names the schema root; the empty string selects
/// the runtime's inferred root.
pub fn lml_schema_json(import_json: &str, root: &str) -> Result<String, Error> {
    let runtime = runtime_from_import(import_json)?;
    let schema = if root.is_empty() {
        runtime.to_json_schema()
    } else {
        runtime.to_json_schema_for(root)
    };
    schema.map_err(|error| error.to_string())
}

// ---------------------------------------------------------------------------
// Vocabulary table
// ---------------------------------------------------------------------------

fn vocabulary_table(runtime: &LmlRuntime) -> Result<Value, Error> {
    let model = runtime.model();
    let namespaces: Vec<Value> = model
        .namespaces
        .iter()
        .map(|(key, namespace)| namespace_entry(key, namespace))
        .collect();
    let classes: Vec<Value> = model.classes.values().map(class_value).collect();
    let enums: Vec<Value> = model.enums.values().map(enum_value).collect();
    let data_types: Vec<Value> = model.data_types.values().map(data_type_value).collect();
    let primitives: Vec<Value> = model
        .primitives
        .values()
        .map(|primitive| json!({ "name": primitive.name }))
        .collect();
    let grammars: Vec<Value> = model
        .grammars
        .iter()
        .map(|grammar| json!(grammar))
        .collect();
    let transfer =
        lutaml_rs::lml::transfer::to_json(runtime.document()).map_err(|error| error.to_string())?;
    let document: Value =
        serde_json::from_str(&transfer).map_err(|error| format!("document json: {error}"))?;

    let mut table = Map::new();
    table.insert("format".to_string(), json!(VOCABULARY_FORMAT));
    table.insert("model".to_string(), json!(model.name));
    table.insert("versions".to_string(), json!(model.versions));
    table.insert("namespaces".to_string(), Value::Array(namespaces));
    table.insert("classes".to_string(), Value::Array(classes));
    table.insert("enums".to_string(), Value::Array(enums));
    table.insert("data_types".to_string(), Value::Array(data_types));
    table.insert("primitives".to_string(), Value::Array(primitives));
    table.insert("grammars".to_string(), Value::Array(grammars));
    table.insert("document".to_string(), document);
    let mut table = Value::Object(table);
    let checksum = vocabulary_checksum(&table);
    if let Some(map) = table.as_object_mut() {
        map.insert("checksum".to_string(), json!(checksum));
    }
    Ok(table)
}

fn class_value(class: &CompiledClass) -> Value {
    json!({
        "name": class.name,
        "parent": class.parent,
        "abstract": class.is_abstract,
        "visibility": class.visibility,
        "definition": class.definition,
        "comments": class.comments,
        "attributes": class.attributes.iter().map(attribute_value).collect::<Vec<_>>(),
        "operations": class.operations,
        "xml_namespace": class.xml_namespace.as_ref().map(namespace_value),
        "xml_mappings": class.xml_mappings,
        "key_value_mappings": class.key_value_mappings,
    })
}

fn enum_value(enumeration: &CompiledEnum) -> Value {
    json!({
        "name": enumeration.name,
        "definition": enumeration.definition,
        "values": enumeration.values,
        "members": enumeration
            .members
            .iter()
            .map(attribute_value)
            .collect::<Vec<_>>(),
        "member_fields": enumeration
            .member_fields
            .iter()
            .map(|field| json!({ "name": field.name, "type": field.r#type }))
            .collect::<Vec<_>>(),
        "from_table_name": enumeration.from_table_name,
        "from_table_artifact": enumeration.from_table_artifact,
    })
}

fn data_type_value(data_type: &CompiledDataType) -> Value {
    json!({
        "name": data_type.name,
        "definition": data_type.definition,
        "attributes": data_type
            .attributes
            .iter()
            .map(attribute_value)
            .collect::<Vec<_>>(),
        "xml_namespace": data_type.xml_namespace.as_ref().map(namespace_value),
        "xml_mappings": data_type.xml_mappings,
        "key_value_mappings": data_type.key_value_mappings,
    })
}

fn attribute_value(attribute: &CompiledAttribute) -> Value {
    json!({
        "name": attribute.name,
        "type": attribute.type_name,
        "resolved_type": type_ref_value(&attribute.resolved_type),
        "required": attribute.required,
        "optional": !attribute.required,
        "collection": attribute.collection,
        "cardinality": attribute.cardinality,
        "literal": attribute.literal_type,
        "default": attribute
            .default
            .as_ref()
            .map(literal_value),
        "values": attribute.values,
        "pattern": attribute.pattern,
        "xml_role": attribute.xml_role,
        "render_nil": attribute.render_nil,
        "definition": attribute.definition,
    })
}

fn type_ref_value(type_ref: &CompiledTypeRef) -> Value {
    match type_ref {
        CompiledTypeRef::Builtin(name) => {
            json!({ "kind": "builtin", "name": name })
        }
        CompiledTypeRef::Model(name) => json!({ "kind": "model", "name": name }),
        CompiledTypeRef::Unknown(name) => json!({ "kind": "unknown", "name": name }),
        CompiledTypeRef::Collection(inner) => json!({
            "kind": "collection",
            "name": type_ref.type_name(),
            "element": type_ref_value(inner),
        }),
    }
}

fn literal_value(literal: &LmlLiteral) -> Value {
    literal.0.clone()
}

fn namespace_value(namespace: &LmlNamespace) -> Value {
    json!({
        "name": namespace.name,
        "uri": namespace.uri,
        "prefix": namespace.prefix,
    })
}

fn namespace_entry(key: &str, namespace: &LmlNamespace) -> Value {
    json!({
        "name": namespace.name.clone().unwrap_or_else(|| key.to_string()),
        "uri": namespace.uri,
        "prefix": namespace.prefix,
    })
}

/// The key-sorted canonical JSON of a value: object keys sorted at every
/// depth, no insignificant whitespace. Independent of the JSON map
/// implementation's iteration order, so a checksum computed over it is
/// stable across runtimes.
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).expect("json string key"));
                out.push(':');
                out.push_str(&canonical_json(&map[*key]));
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let mut out = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_json(item));
            }
            out.push(']');
            out
        }
        scalar => serde_json::to_string(scalar).expect("json scalar"),
    }
}

fn vocabulary_checksum(table: &Value) -> String {
    let mut unsigned = table.clone();
    if let Some(map) = unsigned.as_object_mut() {
        map.remove("checksum");
    }
    let canonical = canonical_json(&unsigned);
    format!("sha256:{}", sha256_hex(canonical.as_bytes()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

// ---------------------------------------------------------------------------
// Wire helpers
// ---------------------------------------------------------------------------

fn serialize(value: &Value) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|error| format!("json: {error}"))
}

fn parse_import(import_json: &str) -> Result<Value, Error> {
    let table: Value =
        serde_json::from_str(import_json).map_err(|error| format!("import json: {error}"))?;
    if table.get("format").and_then(Value::as_str) != Some(VOCABULARY_FORMAT) {
        return Err(format!(
            "import json: expected a {VOCABULARY_FORMAT} vocabulary table"
        ));
    }
    Ok(table)
}

fn runtime_from_import(import_json: &str) -> Result<LmlRuntime, Error> {
    let table = parse_import(import_json)?;
    runtime_from_import_table(&table)
}

fn runtime_from_import_table(table: &Value) -> Result<LmlRuntime, Error> {
    let document = table
        .get("document")
        .ok_or_else(|| "import json: missing document".to_string())?;
    let text =
        serde_json::to_string(document).map_err(|error| format!("import document: {error}"))?;
    LmlRuntime::from_json(&text).map_err(|error| error.to_string())
}

/// A data payload must be valid JSON; malformed JSON is a call error, not
/// a validation diagnostic.
fn parse_data_json(data_json: &str) -> Result<String, Error> {
    let value: Value =
        serde_json::from_str(data_json).map_err(|error| format!("data json: {error}"))?;
    serde_json::to_string(&value).map_err(|error| format!("data json: {error}"))
}

// ---------------------------------------------------------------------------
// Validation diagnostics
// ---------------------------------------------------------------------------

/// Map one runtime validation error to the wire diagnostic.
fn diagnostic_value(error: &LmlError, class_name: &str) -> Value {
    let (path, attribute) = attribute_path(&error.message);
    json!({
        "code": diagnostic_code(error),
        "severity": "error",
        "message": error.message,
        "path": path.unwrap_or_else(|| class_name.to_string()),
        "attribute": attribute,
    })
}

/// The class-qualified attribute path the runtime's validation messages
/// carry (`Ceramic.location: required attribute is missing`).
fn attribute_path(message: &str) -> (Option<String>, Option<String>) {
    let Some((prefix, _)) = message.split_once(": ") else {
        return (None, None);
    };
    let Some((class, attribute)) = prefix.rsplit_once('.') else {
        return (None, None);
    };
    if class.is_empty() || attribute.is_empty() || class.contains(' ') || attribute.contains(' ') {
        return (None, None);
    }
    (
        Some(format!("{class}.{attribute}")),
        Some(attribute.to_string()),
    )
}

/// A stable ceradoc diagnostic code, classified from the runtime's
/// validation message and error kind.
fn diagnostic_code(error: &LmlError) -> &'static str {
    let message = error.message.as_str();
    if message.contains("attribute is not declared") {
        return "unknown_attribute";
    }
    if message.contains("required attribute is missing") {
        return "required_attribute";
    }
    if message.contains("expected at least") || message.contains("expected at most") {
        return "cardinality_violation";
    }
    if message.contains("is not one of [") {
        return "enum_violation";
    }
    if message.contains("does not match pattern") {
        return "pattern_mismatch";
    }
    if message.contains("unknown model class") || message.contains("unknown nested class") {
        return "unknown_class";
    }
    if message.contains("expected a collection value")
        || message.contains("expected a scalar value")
        || message.contains("expected an instance of")
        || message.contains("expected a nested")
        || message.contains(": expected ")
    {
        return "type_mismatch";
    }
    match error.kind {
        LmlErrorKind::Cast => "type_mismatch",
        LmlErrorKind::Validation => "validation",
        LmlErrorKind::Invalid => "invalid",
        LmlErrorKind::Security => "security",
        LmlErrorKind::Parse => "parse",
        LmlErrorKind::Transfer => "transfer",
        LmlErrorKind::Io => "io",
    }
}

/// Undeclared data attributes: the runtime's JSON hydrate silently drops
/// keys that name no wire attribute, so the resolved vocabulary's wire
/// names are checked against the data before validation and every
/// undeclared key becomes an `unknown_attribute` diagnostic. Nested
/// model-typed attributes are walked recursively.
fn unknown_attribute_diagnostics(
    runtime: &LmlRuntime,
    class_name: &str,
    value: &Value,
    diagnostics: &mut Vec<Value>,
) {
    let Some(class) = runtime.model().classes.get(class_name) else {
        return;
    };
    let Some(object) = value.as_object() else {
        return;
    };
    let wire_names = json_wire_names(class);
    for (key, child) in object {
        let Some((_, attribute_name)) = wire_names.iter().find(|(wire, _)| wire == key) else {
            diagnostics.push(json!({
                "code": "unknown_attribute",
                "severity": "error",
                "message": format!("{class_name}.{key}: attribute is not declared"),
                "path": format!("{class_name}.{key}"),
                "attribute": key,
            }));
            continue;
        };
        let Some(attribute) = class
            .attributes
            .iter()
            .find(|attribute| &attribute.name == attribute_name)
        else {
            continue;
        };
        if let Some(target) = model_target(&attribute.resolved_type) {
            if runtime.model().classes.contains_key(target) {
                match child {
                    Value::Object(_) => {
                        unknown_attribute_diagnostics(runtime, target, child, diagnostics)
                    }
                    Value::Array(items) => {
                        for item in items {
                            unknown_attribute_diagnostics(runtime, target, item, diagnostics);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// The nested model class an attribute type resolves to (through a
/// collection's element type, if any).
fn model_target(type_ref: &CompiledTypeRef) -> Option<&str> {
    match type_ref {
        CompiledTypeRef::Model(name) => Some(name),
        CompiledTypeRef::Collection(inner) => model_target(inner),
        _ => None,
    }
}

/// The JSON wire names of a class's attributes (`wire -> attribute`),
/// resolved the same way the runtime's key-value hydrate resolves them:
/// a `json` serialization mapping, else a `key_value`/`hash` mapping,
/// else the class's `key_value` wire mappings, else the attribute names.
fn json_wire_names(class: &CompiledClass) -> Vec<(String, String)> {
    let mapping = class
        .xml_mappings
        .iter()
        .find(|mapping| mapping.format.as_deref() == Some("json"))
        .or_else(|| {
            class.xml_mappings.iter().find(|mapping| {
                matches!(mapping.format.as_deref(), Some("key_value") | Some("hash"))
            })
        });
    if let Some(mapping) = mapping {
        let names: Vec<(String, String)> = mapping
            .rules
            .iter()
            .filter(|rule| rule.kind.as_deref().unwrap_or("map") == "map")
            .filter_map(|rule| {
                let field = rule.field.clone()?;
                let wire = rule.wire.clone().unwrap_or_else(|| field.clone());
                Some((wire, field))
            })
            .collect();
        if !names.is_empty() {
            return names;
        }
    }
    let names: Vec<(String, String)> = class
        .key_value_mappings
        .iter()
        .filter(|entry| {
            entry
                .format
                .as_deref()
                .is_some_and(|format| format == "json" || format == "key_value" || format == "hash")
        })
        .filter_map(|entry| {
            let field = entry.to.clone()?;
            let wire = entry.wire.clone().unwrap_or_else(|| field.clone());
            Some((wire, field))
        })
        .collect();
    if !names.is_empty() {
        return names;
    }
    class
        .attributes
        .iter()
        .map(|attribute| (attribute.name.clone(), attribute.name.clone()))
        .collect()
}
