//! Runtime-neutral model wire helpers backed by the shared schema
//! (`schema/model_schema.json`, embedded at compile time). The schema is
//! the single source for the per-class attribute list, the
//! default-constructed wire JSON, and the `render_nil` serialization flag
//! the generated Ruby lutaml mappings use.

use serde_json::{Map, Value};
use std::sync::OnceLock;

static SCHEMA: OnceLock<Value> = OnceLock::new();

fn schema() -> &'static Value {
    SCHEMA.get_or_init(|| {
        serde_json::from_str(include_str!("../schema/model_schema.json"))
            .expect("embedded model schema")
    })
}

fn layer(id: &str) -> Option<&'static Value> {
    schema()
        .get("layers")?
        .as_array()?
        .iter()
        .find(|layer| layer.get("id").and_then(Value::as_str) == Some(id))
}

/// The wire JSON of a default-constructed model class (the serialization
/// the generated lutaml mapping emits before any attribute is assigned).
pub fn default_wire(layer_id: &str, model: &str) -> Option<Value> {
    layer(layer_id)?.get("default_wire")?.get(model).cloned()
}

/// The declared attributes of a model class (attribute name → record).
pub fn attr_records(layer_id: &str, model: &str) -> Option<&'static Value> {
    layer(layer_id)?.get("classes")?.get(model)
}

/// Whether explicit nil for this attribute serializes as JSON null.
pub fn render_nil(layer_id: &str, model: &str, attr: &str) -> bool {
    attr_records(layer_id, model)
        .and_then(Value::as_array)
        .map(|attrs| {
            attrs.iter().any(|record| {
                record.get("name").and_then(Value::as_str) == Some(attr)
                    && record.get("render_nil").and_then(Value::as_bool) == Some(true)
            })
        })
        .unwrap_or(false)
}

/// Whether the attribute is declared as a collection.
pub fn is_collection(layer_id: &str, model: &str, attr: &str) -> bool {
    attr_records(layer_id, model)
        .and_then(Value::as_array)
        .map(|attrs| {
            attrs.iter().any(|record| {
                record.get("name").and_then(Value::as_str) == Some(attr)
                    && record.get("collection").and_then(Value::as_bool) == Some(true)
            })
        })
        .unwrap_or(false)
}

/// The declared attribute kind (`scalar`, `model`, `poly`, `poly_scalar`,
/// `passthrough`).
pub fn attr_kind<'a>(layer_id: &str, model: &str, attr: &str) -> Option<&'a str> {
    let records = attr_records(layer_id, model)?;
    records.as_array()?.iter().find_map(|record| {
        (record.get("name").and_then(Value::as_str) == Some(attr))
            .then(|| record.get("kind").and_then(Value::as_str))
            .flatten()
    })
}

/// Whether the model class declares an attribute of that name.
pub fn has_attr(layer_id: &str, model: &str, attr: &str) -> bool {
    attr_records(layer_id, model)
        .and_then(Value::as_array)
        .map(|attrs| {
            attrs
                .iter()
                .any(|record| record.get("name").and_then(Value::as_str) == Some(attr))
        })
        .unwrap_or(false)
}

/// The model's serializable attribute names in declaration order.
pub fn attr_names(layer_id: &str, model: &str) -> Vec<String> {
    attr_records(layer_id, model)
        .and_then(Value::as_array)
        .map(|attrs| {
            attrs
                .iter()
                .filter_map(|record| {
                    record
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The wire key an attribute serializes under: the `key_value` mapping
/// name when the model renames it (`wire_name` in the schema), else the
/// attribute name itself. Every layer but CHAM maps names one-to-one.
pub fn attribute_wire_name(layer_id: &str, model: &str, attr: &str) -> String {
    attr_records(layer_id, model)
        .and_then(Value::as_array)
        .and_then(|records| {
            records.iter().find(|record| {
                record.get("name").and_then(Value::as_str) == Some(attr)
            })
        })
        .and_then(|record| record.get("wire_name").and_then(Value::as_str))
        .unwrap_or(attr)
        .to_string()
}

/// Materialize a model instance on the wire from the attributes a parse
/// produced: start from the default-constructed wire object and apply
/// each explicit attribute with the generated serializer's semantics.
pub fn materialize(layer_id: &str, model: &str, attrs: &Map<String, Value>) -> Value {
    // A layer whose classes carry no discriminator (CHAM: the typed model
    // has no `type`/`model` attribute, and `AnnotationTarget#type` is an
    // ordinary attribute) declares `wire_key: null`.
    let wire_key = layer(layer_id)
        .and_then(|layer| layer.get("wire_key"))
        .and_then(Value::as_str);
    let discriminator_attr = layer(layer_id)
        .and_then(|layer| layer.get("discriminator_attr"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut object = default_wire(layer_id, model)
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    if let Some(wire_key) = wire_key {
        object
            .entry(wire_key.to_string())
            .or_insert_with(|| Value::String(model.to_string()));
    }

    for (key, raw_value) in attrs {
        if key == "model"
            || wire_key.is_some_and(|wire_key| key == wire_key)
            || key == discriminator_attr
        {
            continue;
        }
        // Unknown constructor keywords are ignored by the generated
        // lutaml models (e.g. the block hook's `ordering` bookkeeping).
        if !has_attr(layer_id, model, key) && !key.starts_with("__") {
            continue;
        }
        let wire_name = attribute_wire_name(layer_id, model, key);
        if raw_value.is_null() {
            if render_nil(layer_id, model, key) {
                object.insert(wire_name, Value::Null);
            } else {
                object.remove(&wire_name);
            }
            continue;
        }
        // An empty string assigned to a model-typed attribute acts as an
        // absent value in the generated lutaml writer (e.g. a header
        // with no author arrives as `author: ""` and serializes without
        // the key).
        if let Value::String(text) = raw_value {
            if text.is_empty()
                && matches!(
                    attr_kind(layer_id, model, key),
                    Some("model") | Some("poly")
                )
                && !is_collection(layer_id, model, key)
            {
                object.remove(&wire_name);
                continue;
            }
        }
        let value = if is_collection(layer_id, model, key) && !raw_value.is_array() {
            Value::Array(vec![raw_value.clone()])
        } else {
            raw_value.clone()
        };
        object.insert(wire_name, value);
    }
    // `Anchorable` (any model declaring an `anchor` attribute): the
    // initializer derives the default `[[id]]` anchor from a non-nil id.
    if has_attr(layer_id, model, "anchor") {
        let anchor_missing = matches!(object.get("anchor"), None | Some(Value::Null));
        let id_present = matches!(object.get("id"), Some(value) if !value.is_null());
        if anchor_missing && id_present {
            let id = match object.get("id") {
                Some(Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            object.insert("anchor".to_string(), Value::String(format!("[[{id}]]")));
        }
    }
    Value::Object(object)
}

// ---------------------------------------------------------------------------
// CoreModel `flat_text` over wire JSON (ChildrenContent / Base)
// ---------------------------------------------------------------------------

fn value_type(value: &Value) -> &str {
    value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn value_str(value: &Value, key: &str) -> Option<String> {
    match value.get(key) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string()),
    }
}

fn value_array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// `CoreModel::Base#flat_text` — the ChildrenContent flattening for the
/// models that carry mixed content; models without it flatten to ''.
pub(crate) fn core_flat_text(value: &Value) -> String {
    match value_type(value) {
        "TextContent" => value_str(value, "text").unwrap_or_default(),
        "LinkElement" => {
            let content = value_str(value, "content").unwrap_or_default();
            let target = value_str(value, "target").unwrap_or_default();
            format!("{content}{target}")
        }
        "Image" => {
            let alt = value_str(value, "alt").unwrap_or_default();
            let src = value_str(value, "src").unwrap_or_default();
            format!("{alt}{src}")
        }
        "ParagraphBlock"
        | "Block"
        | "BoldElement"
        | "ItalicElement"
        | "UnderlineElement"
        | "MonospaceElement"
        | "StrikethroughElement"
        | "HighlightElement"
        | "SubscriptElement"
        | "SuperscriptElement"
        | "HardLineBreakElement"
        | "InlineElement"
        | "ListItem"
        | "TableCell" => children_content_flat_text(value),
        _ => String::new(),
    }
}

fn children_content_flat_text(value: &Value) -> String {
    let children = value_array(value, "children");
    let content = value_str(value, "content");
    if children.is_empty() {
        return content.unwrap_or_default();
    }
    if content.is_some() && children.iter().all(|child| value_type(child) == "TextContent") {
        return content.unwrap_or_default();
    }
    children
        .iter()
        .map(core_flat_text)
        .collect::<String>()
}
