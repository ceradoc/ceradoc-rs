//! OSCAL catalog model JSON -> OSCAL JSON / YAML / XML text.
//!
//! The Rust port of `Ceradoc::Oscal.serialize`: the catalog wire is wrapped
//! under the `catalog` root key and written in the requested output format.
//! JSON and YAML follow the generated `key_value` mapping declaration order
//! (`Catalog`, `Metadata`, `Group`, `Control`, `Part`, `Property`); XML
//! follows the declared `xml` element/attribute mappings.

use serde_json::Value;

use crate::adoc_serialize::{emit_yaml_map_to_string, FmVal};
use crate::oscal_core::push_json_string;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Serialize an OSCAL catalog model wire (the `Catalog#to_hash` shape) in
/// the requested format: `"json"`, `"yaml"` (default) or `"xml"`.
pub fn serialize_oscal_model(model: &Value, format: &str, pretty: bool) -> Result<String, String> {
    let format = match format {
        "" | "yaml" => "yaml",
        other => other,
    };
    match format {
        "yaml" => serialize_yaml(model),
        "json" => Ok(serialize_json(model, pretty)),
        "xml" => serialize_xml(model),
        other => Err(format!("Unsupported OSCAL output format: {other:?}")),
    }
}

/// The whole CoreModel -> OSCAL pipeline: project the CoreModel document to
/// a catalog and write it in `format`.
pub fn core_to_oscal(
    core: &Value,
    format: &str,
    pretty: bool,
    uuid: Option<&str>,
) -> Result<String, String> {
    let catalog = crate::oscal_core::oscal_from_core_with_uuid(core, uuid)?;
    serialize_oscal_model(&catalog, format, pretty)
}

// ---------------------------------------------------------------------------
// Ordered OS value (the mapping declaration order)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Catalog,
    Metadata,
    Group,
    Control,
    Part,
    Property,
    Scalar,
}

#[derive(Clone)]
enum Os {
    Null,
    Bool(bool),
    Num { text: String, is_float: bool },
    Str(String),
    Arr(Vec<Os>),
    Obj(Vec<(String, Os)>),
}

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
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

fn scalar_os(v: &Value) -> Os {
    match v {
        Value::Null => Os::Null,
        Value::Bool(flag) => Os::Bool(*flag),
        Value::Number(number) => {
            let is_float = number.as_i64().is_none() && number.as_u64().is_none();
            Os::Num {
                text: number.to_string(),
                is_float,
            }
        }
        Value::String(s) => Os::Str(s.clone()),
        other => generic_os(other),
    }
}

fn generic_os(v: &Value) -> Os {
    match v {
        Value::Null => Os::Null,
        Value::Bool(flag) => Os::Bool(*flag),
        Value::Number(number) => {
            let is_float = number.as_i64().is_none() && number.as_u64().is_none();
            Os::Num {
                text: number.to_string(),
                is_float,
            }
        }
        Value::String(s) => Os::Str(s.clone()),
        Value::Array(items) => Os::Arr(items.iter().map(generic_os).collect()),
        Value::Object(map) => Os::Obj(
            map.iter()
                .map(|(key, item)| (key.clone(), generic_os(item)))
                .collect(),
        ),
    }
}

/// The mapping order of a model's fields: `(wire key, field kind)`.
fn fields_for(kind: Kind) -> &'static [(&'static str, Kind)] {
    match kind {
        Kind::Catalog => &[
            ("uuid", Kind::Scalar),
            ("metadata", Kind::Metadata),
            ("groups", Kind::Group),
            ("controls", Kind::Control),
        ],
        Kind::Metadata => &[
            ("title", Kind::Scalar),
            ("published", Kind::Scalar),
            ("last-modified", Kind::Scalar),
            ("version", Kind::Scalar),
            ("oscal-version", Kind::Scalar),
            ("remarks", Kind::Scalar),
        ],
        Kind::Group => &[
            ("id", Kind::Scalar),
            ("title", Kind::Scalar),
            ("props", Kind::Property),
            ("controls", Kind::Control),
            ("groups", Kind::Group),
            ("parts", Kind::Part),
        ],
        Kind::Control => &[
            ("id", Kind::Scalar),
            ("title", Kind::Scalar),
            ("props", Kind::Property),
            ("parts", Kind::Part),
            ("controls", Kind::Control),
        ],
        Kind::Part => &[
            ("id", Kind::Scalar),
            ("name", Kind::Scalar),
            ("prose", Kind::Scalar),
            ("props", Kind::Property),
            ("parts", Kind::Part),
        ],
        Kind::Property => &[("name", Kind::Scalar), ("value", Kind::Scalar)],
        Kind::Scalar => &[],
    }
}

/// Whether the field is a collection element of the child kind (arrays).
fn is_collection_field(parent: Kind, key: &str) -> bool {
    match parent {
        Kind::Catalog => matches!(key, "groups" | "controls"),
        Kind::Group => matches!(key, "props" | "controls" | "groups" | "parts"),
        Kind::Control => matches!(key, "props" | "parts" | "controls"),
        Kind::Part => matches!(key, "props" | "parts"),
        _ => false,
    }
}

fn model_os(kind: Kind, value: &Value) -> Os {
    let Some(map) = value.as_object() else {
        return generic_os(value);
    };
    let mut entries: Vec<(String, Os)> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for (key, child_kind) in fields_for(kind) {
        let Some(item) = map.get(*key) else {
            continue;
        };
        if is_empty_value(item) {
            continue;
        }
        let os = if *child_kind == Kind::Scalar {
            scalar_os(item)
        } else if is_collection_field(kind, key) {
            match item.as_array() {
                Some(items) => Os::Arr(items.iter().map(|i| model_os(*child_kind, i)).collect()),
                None => continue,
            }
        } else {
            model_os(*child_kind, item)
        };
        entries.push((key.to_string(), os));
        seen.push(key);
    }
    for (key, item) in map {
        if seen.iter().any(|seen_key| *seen_key == key) || is_empty_value(item) {
            continue;
        }
        entries.push((key.clone(), generic_os(item)));
    }
    Os::Obj(entries)
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

fn serialize_json(model: &Value, pretty: bool) -> String {
    let root = Os::Obj(vec![(
        "catalog".to_string(),
        model_os(Kind::Catalog, model),
    )]);
    let mut out = String::new();
    emit_json(&root, pretty, 0, &mut out);
    out
}

fn emit_json(value: &Os, pretty: bool, indent: usize, out: &mut String) {
    match value {
        Os::Null => out.push_str("null"),
        Os::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Os::Num { text, .. } => out.push_str(text),
        Os::Str(text) => push_json_string(text, out),
        Os::Arr(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if pretty {
                    if index > 0 {
                        out.push(',');
                    }
                    out.push('\n');
                    out.push_str(&" ".repeat(indent + 2));
                } else if index > 0 {
                    out.push(',');
                }
                emit_json(item, pretty, indent + 2, out);
            }
            if pretty {
                out.push('\n');
                out.push_str(&" ".repeat(indent));
            }
            out.push(']');
        }
        Os::Obj(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (index, (key, item)) in entries.iter().enumerate() {
                if pretty {
                    if index > 0 {
                        out.push(',');
                    }
                    out.push('\n');
                    out.push_str(&" ".repeat(indent + 2));
                } else if index > 0 {
                    out.push(',');
                }
                push_json_string(key, out);
                out.push(':');
                if pretty {
                    out.push(' ');
                }
                emit_json(item, pretty, indent + 2, out);
            }
            if pretty {
                out.push('\n');
                out.push_str(&" ".repeat(indent));
            }
            out.push('}');
        }
    }
}

// ---------------------------------------------------------------------------
// YAML
// ---------------------------------------------------------------------------

fn os_to_fm(value: &Os) -> FmVal {
    match value {
        Os::Null => FmVal::Null,
        Os::Bool(flag) => FmVal::Bool(*flag),
        Os::Num { text, is_float } => {
            if *is_float {
                FmVal::Float(text.clone())
            } else {
                FmVal::Int(text.clone())
            }
        }
        Os::Str(text) => FmVal::Str(text.clone()),
        Os::Arr(items) => FmVal::Seq(items.iter().map(os_to_fm).collect()),
        Os::Obj(entries) => FmVal::Map(
            entries
                .iter()
                .map(|(key, item)| (key.clone(), os_to_fm(item)))
                .collect(),
        ),
    }
}

fn serialize_yaml(model: &Value) -> Result<String, String> {
    let catalog = os_to_fm(&model_os(Kind::Catalog, model));
    let entries = vec![("catalog".to_string(), catalog)];
    let body = emit_yaml_map_to_string(&entries)?;
    Ok(format!("---\n{body}"))
}

// ---------------------------------------------------------------------------
// XML
// ---------------------------------------------------------------------------

fn xml_tag(kind: Kind) -> &'static str {
    match kind {
        Kind::Catalog => "catalog",
        Kind::Metadata => "metadata",
        Kind::Group => "group",
        Kind::Control => "control",
        Kind::Part => "part",
        Kind::Property => "prop",
        Kind::Scalar => "",
    }
}

/// The XML attributes a model's `xml` mapping declares (order preserved).
fn xml_attributes(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::Catalog => &["uuid"],
        Kind::Group => &["id"],
        Kind::Control => &["id", "title"],
        Kind::Part => &["id", "name"],
        Kind::Property => &["name", "value"],
        _ => &[],
    }
}

/// XML child elements in mapping order: `(wire key, child kind, is_collection)`.
fn xml_children(kind: Kind) -> &'static [(&'static str, Kind, bool)] {
    match kind {
        Kind::Catalog => &[
            ("metadata", Kind::Metadata, false),
            ("groups", Kind::Group, true),
            ("controls", Kind::Control, true),
        ],
        Kind::Metadata => &[
            ("title", Kind::Scalar, false),
            ("published", Kind::Scalar, false),
            ("last-modified", Kind::Scalar, false),
            ("version", Kind::Scalar, false),
            ("oscal-version", Kind::Scalar, false),
            ("remarks", Kind::Scalar, false),
        ],
        Kind::Group => &[
            ("title", Kind::Scalar, false),
            ("props", Kind::Property, true),
            ("controls", Kind::Control, true),
            ("groups", Kind::Group, true),
            ("parts", Kind::Part, true),
        ],
        Kind::Control => &[
            ("props", Kind::Property, true),
            ("parts", Kind::Part, true),
            ("controls", Kind::Control, true),
        ],
        Kind::Part => &[
            ("prose", Kind::Scalar, false),
            ("props", Kind::Property, true),
            ("parts", Kind::Part, true),
        ],
        _ => &[],
    }
}

fn xml_escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn xml_escape_attr(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

fn serialize_xml(model: &Value) -> Result<String, String> {
    let mut out = String::new();
    emit_xml_element(Kind::Catalog, model, 0, &mut out)?;
    Ok(out)
}

fn emit_xml_element(
    kind: Kind,
    value: &Value,
    indent: usize,
    out: &mut String,
) -> Result<(), String> {
    let tag = xml_tag(kind);
    let mut attrs = String::new();
    if let Some(map) = value.as_object() {
        for attr in xml_attributes(kind) {
            if let Some(item) = map.get(*attr) {
                if !is_empty_value(item) {
                    attrs.push(' ');
                    attrs.push_str(attr);
                    attrs.push_str("=\"");
                    attrs.push_str(&xml_escape_attr(&scalar_text(item)));
                    attrs.push('"');
                }
            }
        }
    }
    let pad = " ".repeat(indent);
    let mut children: Vec<String> = Vec::new();
    for (key, child_kind, collection) in xml_children(kind) {
        let Some(item) = get(value, key) else {
            continue;
        };
        if is_empty_value(item) {
            continue;
        }
        if *child_kind == Kind::Scalar {
            children.push(format!(
                "{pad}  <{key}>{}</{key}>",
                xml_escape_text(&scalar_text(item))
            ));
            continue;
        }
        if *collection {
            if let Some(items) = item.as_array() {
                for entry in items {
                    let mut rendered = String::new();
                    emit_xml_element(*child_kind, entry, indent + 2, &mut rendered)?;
                    children.push(rendered);
                }
            }
        } else {
            let mut rendered = String::new();
            emit_xml_element(*child_kind, item, indent + 2, &mut rendered)?;
            children.push(rendered);
        }
    }
    if children.is_empty() {
        out.push_str(&format!("{pad}<{tag}{attrs}/>"));
        return Ok(());
    }
    out.push_str(&format!("{pad}<{tag}{attrs}>\n"));
    out.push_str(&children.join("\n"));
    out.push('\n');
    out.push_str(&format!("{pad}</{tag}>"));
    Ok(())
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}
