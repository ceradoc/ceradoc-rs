//! CHAM format-model JSON -> CHAM text.
//!
//! The Rust port of `Ceradoc::Cham::Serializer`. Input is the CHAM
//! format-model `Document` only: converting from CoreModel is
//! `cham_core`'s job, the same seam the Markdown, AsciiDoc, LaTeX,
//! Selagraph and reStructuredText lanes keep.
//!
//! The frontmatter YAML is emitted by the same Psych-compatible block
//! emitter the `CoreModel::FrontmatterBlock::Codec` uses:
//! `Ceradoc::Cham::Serializer#frontmatter` is
//! `YAML.dump(meta.to_hash + configuration)` and the serializer's wire is
//! `"---\n#{yaml}\n---"`.

use serde_json::Value;

use crate::adoc_serialize::{emit_yaml_map_to_string, FmVal};
use crate::wire;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Serialize a CHAM format-model `Document` to CHAM text, in the
/// representation the model carries (`"adoc"` or `"markdown"`).
pub fn serialize_cham_model(model: &Value) -> Result<String, String> {
    serialize_cham_model_with_representation(model, None)
}

/// Serialize a CHAM format-model `Document` to CHAM text in the requested
/// representation (`Ceradoc::Cham.serialize(model, representation:)`).
pub fn serialize_cham_model_with_representation(
    model: &Value,
    representation: Option<&str>,
) -> Result<String, String> {
    let model_representation = get(model, "representation")
        .and_then(Value::as_str)
        .unwrap_or("markdown");
    let representation = normalize_representation(representation.unwrap_or(model_representation));
    let mut parts: Vec<String> = vec![frontmatter(get(model, "frontmatter"), model)?];
    let text = serialize_text_blocks(model)?;
    if !text.is_empty() {
        parts.push(text);
    }
    for section in items_of(model, "sections") {
        parts.push(String::new());
        parts.push(serialize_section(section, representation)?);
    }
    Ok(parts.join("\n\n"))
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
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

fn normalize_representation(value: &str) -> &'static str {
    if value == "adoc" {
        "adoc"
    } else {
        "markdown"
    }
}

fn int_of(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        _ => 0,
    }
}

fn drop_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// CHAM model attributes whose explicit empty collection survives
/// serialization (`map 'hierarchy', to: :hierarchy, render_empty: true`).
fn keeps_empty_collection(model: &str, attr: &str) -> bool {
    model == "Frontmatter" && attr == "hierarchy"
}

fn drop_empty_attr(model: &str, attr: &str, value: &Value) -> bool {
    if matches!(value, Value::Array(items) if items.is_empty()) && keeps_empty_collection(model, attr) {
        false
    } else {
        drop_empty(value)
    }
}

// ---------------------------------------------------------------------------
// Frontmatter (Psych-compatible YAML)
// ---------------------------------------------------------------------------

fn frontmatter(meta: Option<&Value>, document: &Value) -> Result<String, String> {
    let empty = Value::Object(serde_json::Map::new());
    let meta = match meta {
        Some(Value::Null) | None => &empty,
        Some(value) => value,
    };
    let mut entries = ordered_model_entries("Frontmatter", meta);
    // add_configuration: book/layers/lexicons/registries come from the
    // document's configuration attributes, appended after the frontmatter.
    for (key, model, collection) in [
        ("book", "BookConfiguration", false),
        ("layers", "Layer", true),
        ("lexicons", "Lexicon", true),
        ("registries", "Registry", true),
    ] {
        let Some(value) = get(document, key) else {
            continue;
        };
        if drop_empty(value) {
            continue;
        }
        let fm_value = if collection {
            match value.as_array() {
                Some(items) => FmVal::Seq(
                    items
                        .iter()
                        .map(|item| FmVal::Map(ordered_model_entries(model, item)))
                        .collect(),
                ),
                None => continue,
            }
        } else {
            FmVal::Map(ordered_model_entries(model, value))
        };
        entries.push((key.to_string(), fm_value));
    }
    let yaml = if entries.is_empty() {
        // `YAML.dump({})` is `--- {}\n`; the leading `---\n` substitution
        // does not match, so the text stays `--- {}`.
        "--- {}".to_string()
    } else {
        emit_yaml_map_to_string(&entries)?
            .trim_end_matches('\n')
            .to_string()
    };
    Ok(format!("---\n{yaml}\n---"))
}

/// The wire entries of a CHAM model in the generated mapping's declaration
/// order (the schema's attribute order with each attribute's wire name).
fn ordered_model_entries(model: &str, value: &Value) -> Vec<(String, FmVal)> {
    let Some(object) = value.as_object() else {
        return Vec::new();
    };
    let mut entries: Vec<(String, FmVal)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    if let Some(records) = wire::attr_records("cham", model).and_then(Value::as_array) {
        for record in records {
            let name = record.get("name").and_then(Value::as_str).unwrap_or("");
            let wire_name = record
                .get("wire_name")
                .and_then(Value::as_str)
                .unwrap_or(name);
            let kind = record
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("scalar");
            let collection = record
                .get("collection")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let Some(item) = object.get(wire_name) else {
                continue;
            };
            if drop_empty_attr(model, name, item) {
                continue;
            }
            let fm_value = model_value_fm(record, kind, collection, item);
            entries.push((wire_name.to_string(), fm_value));
            seen.push(wire_name.to_string());
        }
    }
    for (key, item) in object {
        if seen.iter().any(|seen_key| seen_key == key) || drop_empty(item) {
            continue;
        }
        entries.push((key.clone(), fm_val_from_json(item)));
    }
    entries
}

fn model_value_fm(record: &Value, kind: &str, collection: bool, value: &Value) -> FmVal {
    let model_wire = record
        .get("model_wire")
        .and_then(Value::as_str)
        .unwrap_or("");
    if collection {
        if let Some(items) = value.as_array() {
            return FmVal::Seq(
                items
                    .iter()
                    .map(|item| {
                        if kind == "model" && item.is_object() {
                            FmVal::Map(ordered_model_entries(model_wire, item))
                        } else {
                            fm_val_from_json(item)
                        }
                    })
                    .collect(),
            );
        }
    }
    if kind == "model" && value.is_object() {
        return FmVal::Map(ordered_model_entries(model_wire, value));
    }
    fm_val_from_json(value)
}

fn fm_val_from_json(value: &Value) -> FmVal {
    match value {
        Value::Null => FmVal::Null,
        Value::Bool(flag) => FmVal::Bool(*flag),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                FmVal::Int(int.to_string())
            } else if let Some(uint) = number.as_u64() {
                FmVal::Int(uint.to_string())
            } else {
                FmVal::Float(number.to_string())
            }
        }
        Value::String(text) => FmVal::Str(text.clone()),
        Value::Array(items) => FmVal::Seq(items.iter().map(fm_val_from_json).collect()),
        Value::Object(map) => FmVal::Map(
            map.iter()
                .map(|(key, item)| (key.clone(), fm_val_from_json(item)))
                .collect(),
        ),
    }
}

// ---------------------------------------------------------------------------
// Text blocks
// ---------------------------------------------------------------------------

fn serialize_text_blocks(document: &Value) -> Result<String, String> {
    let blocks = items_of(document, "text_blocks");
    if blocks.is_empty() {
        return Ok(String::new());
    }
    let mut markers_by_block: std::collections::HashMap<i64, Vec<&Value>> =
        std::collections::HashMap::new();
    for marker in items_of(document, "markers") {
        let block_index = int_of(get(marker, "block_index"));
        markers_by_block
            .entry(block_index)
            .or_default()
            .push(marker);
    }
    let mut sections_by_start: std::collections::HashMap<i64, &Value> =
        std::collections::HashMap::new();
    for section in items_of(document, "text_sections") {
        sections_by_start.insert(int_of(get(section, "start_block")), section);
    }
    let mut lines: Vec<String> = Vec::new();
    let mut previous_section = get(&blocks[0], "section_index").and_then(Value::as_i64);
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            lines.push(String::new());
            let section_index = get(block, "section_index").and_then(Value::as_i64);
            if section_index != previous_section || sections_by_start.contains_key(&(index as i64))
            {
                lines.push(String::new());
            }
        }
        if let Some(text_section) = sections_by_start.get(&(index as i64)) {
            let label = match get(text_section, "label") {
                Some(Value::Null) | None => String::new(),
                Some(other) => format!(":{}", to_s(Some(other))),
            };
            let level = to_s(get(text_section, "level"));
            lines.push(format!("### {level}{label}"));
            lines.push(String::new());
        }
        let mut markers: Vec<&Value> = markers_by_block
            .get(&(index as i64))
            .cloned()
            .unwrap_or_default();
        markers.sort_by_key(|marker| (int_of(get(marker, "offset")), int_of(get(marker, "id"))));
        let text = to_s(get(block, "text"));
        lines.push(insert_markers(&text, &markers));
        previous_section = get(block, "section_index").and_then(Value::as_i64);
    }
    Ok(lines.join("\n"))
}

/// Convert a UTF-16 code-unit offset (CHAM §07) into a character index.
fn utf16_to_char_index(text: &str, units: i64) -> usize {
    if units <= 0 {
        return 0;
    }
    let mut acc: i64 = 0;
    for (index, c) in text.chars().enumerate() {
        if acc >= units {
            return index;
        }
        acc += c.len_utf16() as i64;
    }
    text.chars().count()
}

fn insert_markers(text: &str, markers: &[&Value]) -> String {
    let mut events: std::collections::BTreeMap<i64, (Vec<i64>, Vec<i64>)> =
        std::collections::BTreeMap::new();
    for marker in markers {
        let length = int_of(get(marker, "length"));
        if length <= 0 {
            continue;
        }
        // Marker offsets/lengths are UTF-16 code units; map them to
        // character indices for splicing.
        let offset = utf16_to_char_index(text, int_of(get(marker, "offset"))) as i64;
        let end = utf16_to_char_index(text, int_of(get(marker, "offset")) + length) as i64;
        let id = int_of(get(marker, "id"));
        events.entry(offset).or_default().1.push(id);
        events.entry(end).or_default().0.push(id);
    }
    if events.is_empty() {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut result = String::new();
    for offset in 0..=chars.len() {
        if let Some((mut closes, mut opens)) = events.get(&(offset as i64)).cloned() {
            closes.sort_by(|a, b| b.cmp(a));
            opens.sort();
            for id in closes {
                result.push_str(&format!("{{/{id}}}"));
            }
            for id in opens {
                result.push_str(&format!("{{{id}}}"));
            }
        }
        if offset < chars.len() {
            result.push(chars[offset]);
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Annotation sections and entries
// ---------------------------------------------------------------------------

fn serialize_section(section: &Value, representation: &str) -> Result<String, String> {
    let heading = if representation == "adoc" { "==" } else { "##" };
    let mut lines: Vec<String> = vec![format!("{heading} {}", to_s(get(section, "name")))];
    let empty = Value::Object(serde_json::Map::new());
    let meta = match get(section, "meta") {
        Some(Value::Null) | None => &empty,
        Some(value) => value,
    };
    for (key, attr) in [
        ("contributor", "contributor"),
        ("role", "role"),
        ("dynasty", "dynasty"),
        ("era", "era"),
        ("eraCode", "era_code"),
        ("era_year", "era_year"),
        ("iso", "iso"),
        ("nature", "nature"),
    ] {
        let value = get(meta, attr).filter(|v| !v.is_null());
        if let Some(value) = value {
            lines.push(format!("@{key}: {}", to_s(Some(value))));
        }
    }
    for param in items_of(meta, "extra") {
        lines.push(format!(
            "@{}: {}",
            to_s(get(param, "key")),
            to_s(get(param, "value"))
        ));
    }
    for entry in items_of(section, "entries") {
        lines.push(String::new());
        lines.push(serialize_entry(entry)?);
    }
    Ok(lines.join("\n"))
}

fn serialize_entry(entry: &Value) -> Result<String, String> {
    let target = serialize_target(get(entry, "target").unwrap_or(&Value::Null))?;
    let params: Vec<String> = items_of(entry, "params")
        .iter()
        .map(|param| format!("{}:{}", to_s(get(param, "key")), to_s(get(param, "value"))))
        .collect();
    let param_text = if params.is_empty() {
        String::new()
    } else {
        format!(" {}", params.join(" "))
    };
    let value = to_s(get(entry, "value"));
    let headword = get(entry, "headword").filter(|v| !v.is_null());
    let bracket = serialize_bracket(&value, headword.map(|h| to_s(Some(h))));
    Ok(format!(
        "{target} {}{param_text} {bracket}",
        to_s(get(entry, "kind"))
    ))
}

fn serialize_target(target: &Value) -> Result<String, String> {
    let target_type = get(target, "type").and_then(Value::as_str).unwrap_or("");
    match target_type {
        "marker" => Ok(format!("{{{}}}", int_of(get(target, "marker_id")))),
        "title" => Ok("@title".to_string()),
        "full" => Ok("@full".to_string()),
        "verse" => {
            let ending = match get(target, "end_offset") {
                Some(Value::Null) | None => String::new(),
                Some(value) => format!("-{}", to_s(Some(value))),
            };
            let char = match get(target, "char") {
                Some(Value::Null) | None => 0,
                Some(value) => int_of(Some(value)),
            };
            Ok(format!(
                "@verse:{}:{char}{ending}",
                int_of(get(target, "line"))
            ))
        }
        "verse-all" => Ok(format!("@v:{}", int_of(get(target, "line")))),
        "text" => {
            let prefix = match get(target, "verse_hint") {
                Some(Value::Null) | None => "@".to_string(),
                Some(value) => format!("@{}", to_s(Some(value))),
            };
            Ok(format!("{prefix}[{}]", to_s(get(target, "quote"))))
        }
        "range" => {
            let selection = crate::cham_target::range_selection_from_target(target)
                .ok_or_else(|| "Malformed CHAM range target".to_string())?;
            crate::cham_target::serialize_range_selection(&selection)
        }
        other => Err(format!("Unknown CHAM target type: {other:?}")),
    }
}

fn serialize_bracket(value: &str, headword: Option<String>) -> String {
    let headword_part = match &headword {
        Some(headword) => format!("[{headword}]"),
        None => String::new(),
    };
    if value.contains('\n') {
        let clean = value.trim_start_matches('\n').trim_end_matches('\n');
        format!("{headword_part}[\n{clean}\n]")
    } else if let Some(headword) = headword {
        format!("[{headword}][{value}]")
    } else {
        format!("[{value}]")
    }
}
