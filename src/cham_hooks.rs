//! Native Rust implementation of the CHAM bindings hook
//! (`grammar/ceradoc-cham.bindings.yml`): the port of
//! `Ceradoc::Cham::Parser` and `Ceradoc::Cham::MarkerScanner`, applied to
//! the inflated token sequence of the sealed CHAM artifact
//! (ceradoc/ceradoc-rs#31).
//!
//! CHAM's grammar is a line tokenizer (`fence`, `structural`,
//! `annotation_adoc`, `annotation_md`, `metadata`, `line`). The root rule
//! wraps the whole token sequence in one named capture, so `document`
//! receives the token list as `node`; the hook re-joins the token text
//! (the Ruby `Parser#tokenized_source` re-join) and hydrates the typed
//! CHAM `Document`: frontmatter YAML, blank-line text blocks, zero-width
//! markers, text sections and annotation sections/entries.

use serde_json::{Map, Value};

use crate::hooks::{self, HookEnv};
use crate::wire;

/// Apply a named CHAM hook to the inflated attributes of one bound node.
pub(crate) fn apply(
    name: &str,
    attrs: &Map<String, Value>,
    _env: &HookEnv,
) -> Result<Value, crate::Error> {
    match name {
        "document" => {
            let payload = attrs.get("node").cloned().unwrap_or(Value::Null);
            let source = payload_source(&payload);
            document(&source)
        }
        other => Err(format!("unknown CHAM hook {other:?}")),
    }
}

/// Ruby `Object#to_s` for the payload values is not what the re-join does:
/// the token rule captures carry their matched text as a plain string
/// (`{"line": "…"}`, `{"fence": "---\n"}`), and the token stream is the
/// concatenation of those texts.
fn payload_source(payload: &Value) -> String {
    let mut out = String::new();
    match payload {
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Object(map) => {
                        if let Some((_, value)) = map.iter().next() {
                            out.push_str(&hooks::ruby_to_s(value));
                        }
                    }
                    other => out.push_str(&hooks::ruby_to_s(other)),
                }
            }
        }
        Value::Object(map) => {
            for value in map.values() {
                out.push_str(&hooks::ruby_to_s(value));
            }
        }
        other => out.push_str(&hooks::ruby_to_s(other)),
    }
    out
}

// ---------------------------------------------------------------------------
// Ruby string semantics
// ---------------------------------------------------------------------------

/// ECMAScript whitespace: the `String.prototype.trim` / regex `\s` set
/// (Unicode WhiteSpace + LineTerminator code points, plus U+FEFF). Matches
/// the CHAM reference implementation (`@hanology/cham`), which trims text
/// blocks with JavaScript `String#trim`.
fn js_ws(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// Whitespace test (the name is kept from the original Ruby-port naming).
pub(crate) fn ruby_ws(c: char) -> bool {
    js_ws(c)
}

fn ruby_strip(text: &str) -> String {
    text.trim_matches(js_ws).to_string()
}

fn ruby_lstrip(text: &str) -> String {
    text.trim_start_matches(js_ws).to_string()
}

/// Ruby `String#lines`: split after each `\n`, keeping the separator; a
/// trailing piece without a newline is kept, the empty string has no lines.
fn ruby_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (index, c) in text.char_indices() {
        if c == '\n' {
            out.push(text[start..=index].to_string());
            start = index + 1;
        }
    }
    if start < text.len() {
        out.push(text[start..].to_string());
    }
    out
}

/// Ruby `String#chomp`.
fn ruby_chomp(line: &str) -> String {
    if let Some(stripped) = line.strip_suffix("\r\n") {
        stripped.to_string()
    } else if let Some(stripped) = line.strip_suffix('\n') {
        stripped.to_string()
    } else if let Some(stripped) = line.strip_suffix('\r') {
        stripped.to_string()
    } else {
        line.to_string()
    }
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn char_slice_from(text: &str, start: usize) -> String {
    text.chars().skip(start).collect()
}

// ---------------------------------------------------------------------------
// CHAM wire materializer (the generated CHAM lutaml serialization rules)
// ---------------------------------------------------------------------------

/// Materialize a CHAM model wire node from attribute pairs, applying the
/// generated lutaml writer's rules: an unset scalar, an empty string, an
/// empty collection and an empty model all serialize as an absent key.
/// CHAM model attributes whose explicit empty collection survives
/// serialization (`map 'hierarchy', to: :hierarchy, render_empty: true` in
/// the Ruby model).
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

pub(crate) fn cham_mat<'a>(model: &str, pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    let attrs: Map<String, Value> = pairs
        .into_iter()
        .filter(|(key, value)| !drop_empty_attr(model, key, value))
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    cham_mat_map(model, &attrs)
}

fn cham_mat_map(model: &str, attrs: &Map<String, Value>) -> Value {
    let filtered: Map<String, Value> = attrs
        .iter()
        .filter(|(key, value)| !drop_empty_attr(model, key, value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut wire = wire::materialize("cham", model, &filtered);
    if let Some(map) = wire.as_object_mut() {
        map.retain(|key, value| !drop_empty_attr(model, key, value));
    }
    wire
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

fn json_int(value: i64) -> Value {
    Value::Number(value.into())
}

fn json_opt_str(value: &Option<String>) -> Value {
    match value {
        Some(text) => Value::String(text.clone()),
        None => Value::Null,
    }
}

fn json_opt_int(value: Option<i64>) -> Value {
    match value {
        Some(number) => json_int(number),
        None => Value::Null,
    }
}

// ---------------------------------------------------------------------------
// Document hydration
// ---------------------------------------------------------------------------

struct Config {
    book: Option<Value>,
    layers: Vec<Value>,
    lexicons: Vec<Value>,
    registries: Vec<Value>,
}

struct Ctx {
    diagnostics: Vec<Value>,
}

impl Ctx {
    fn diagnostic(&mut self, code: &str, message: &str, line: i64, column: Option<i64>) {
        let mut entry = Map::new();
        entry.insert("code".to_string(), Value::String(code.to_string()));
        entry.insert("anchor".to_string(), Value::String("cham".to_string()));
        entry.insert("line".to_string(), json_int(line));
        if let Some(column) = column {
            entry.insert("column".to_string(), json_int(column));
        }
        entry.insert("severity".to_string(), Value::String("error".to_string()));
        entry.insert("message".to_string(), Value::String(message.to_string()));
        self.diagnostics.push(Value::Object(entry));
    }
}

fn document(source: &str) -> Result<Value, String> {
    let text = source
        .strip_prefix('\u{feff}')
        .unwrap_or(source)
        .to_string();
    let (meta_text, body, body_start_line) = split_frontmatter(&text);
    let representation = normalize_representation(&body);
    let (frontmatter, config) = build_frontmatter(&meta_text)?;
    let (text_body, annotation_body, annotation_line) =
        split_body_and_annotations(&body, representation, body_start_line);
    let mut ctx = Ctx {
        diagnostics: Vec::new(),
    };
    let (blocks, markers, text_sections) = parse_text_body(&text_body, body_start_line, &mut ctx);
    let sections =
        parse_annotation_sections(&annotation_body, representation, annotation_line, &mut ctx);

    let mut attrs: Map<String, Value> = Map::new();
    if let Some(frontmatter) = &frontmatter {
        if !drop_empty(frontmatter) {
            attrs.insert("frontmatter".to_string(), frontmatter.clone());
        }
    }
    if !blocks.is_empty() {
        attrs.insert("text_blocks".to_string(), Value::Array(blocks));
    }
    if !markers.is_empty() {
        attrs.insert("markers".to_string(), Value::Array(markers));
    }
    if !text_sections.is_empty() {
        attrs.insert("text_sections".to_string(), Value::Array(text_sections));
    }
    if !sections.is_empty() {
        attrs.insert("sections".to_string(), Value::Array(sections));
    }
    attrs.insert(
        "representation".to_string(),
        Value::String(representation.to_string()),
    );
    if let Some(book) = &config.book {
        if !drop_empty(book) {
            attrs.insert("book".to_string(), book.clone());
        }
    }
    if !config.layers.is_empty() {
        attrs.insert("layers".to_string(), Value::Array(config.layers.clone()));
    }
    if !config.lexicons.is_empty() {
        attrs.insert(
            "lexicons".to_string(),
            Value::Array(config.lexicons.clone()),
        );
    }
    if !config.registries.is_empty() {
        attrs.insert(
            "registries".to_string(),
            Value::Array(config.registries.clone()),
        );
    }
    if !ctx.diagnostics.is_empty() {
        attrs.insert("diagnostics".to_string(), Value::Array(ctx.diagnostics));
    }
    Ok(cham_mat_map("Document", &attrs))
}

fn normalize_representation(body: &str) -> &'static str {
    // CHAM's only normative representation is Markdown (`.cham.md`). The
    // `cham.adoc` extension is inferred only when the body carries no
    // Markdown annotation heading and does carry an AsciiDoc-style section
    // heading; a `== ` text line in markdown text is content.
    let lines = ruby_lines(body);
    let has_markdown_heading = lines.iter().any(|line| line.starts_with("## "));
    let has_adoc_heading = lines.iter().any(|line| {
        line.strip_prefix("==")
            .and_then(|rest| rest.chars().next())
            .is_some_and(ruby_ws)
    });
    if !has_markdown_heading && has_adoc_heading {
        "adoc"
    } else {
        "markdown"
    }
}

fn split_frontmatter(source: &str) -> (String, String, i64) {
    if !source.starts_with("---") {
        return (String::new(), source.to_string(), 1);
    }
    let lines = ruby_lines(source);
    if lines
        .first()
        .map(|line| ruby_strip(line) != "---")
        .unwrap_or(true)
    {
        return (String::new(), source.to_string(), 1);
    }
    let Some(tail_index) = lines[1..].iter().position(|line| ruby_strip(line) == "---") else {
        return (String::new(), source.to_string(), 1);
    };
    let end_index = tail_index + 1;
    let meta = lines[1..end_index].concat();
    let body = if end_index + 1 < lines.len() {
        lines[(end_index + 1)..].concat()
    } else {
        String::new()
    };
    (meta, body, (end_index + 2) as i64)
}

fn split_body_and_annotations(
    body: &str,
    representation: &str,
    base_line: i64,
) -> (String, String, i64) {
    let lines = ruby_lines(body);
    let marker = if representation == "adoc" {
        "== "
    } else {
        "## "
    };
    let split_index = lines.iter().position(|line| line.starts_with(marker));
    match split_index {
        None => (body.to_string(), String::new(), base_line),
        Some(index) => (
            lines[..index].concat(),
            lines[index..].concat(),
            base_line + index as i64,
        ),
    }
}

// ---------------------------------------------------------------------------
// Frontmatter
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
fn parse_yaml_value(text: &str) -> Result<Value, String> {
    crate::yaml::parse_yaml(text)
}

#[cfg(target_arch = "wasm32")]
fn parse_yaml_value(text: &str) -> Result<Value, String> {
    crate::md_transform::parse_yaml_json(text).ok_or_else(|| "yaml parse failed".to_string())
}

fn stringify_keys(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                out.insert(key.to_string(), stringify_keys(item));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn normalize_alias_key(map: &mut Map<String, Value>, legacy: &str, canonical: &str) {
    if !map.contains_key(legacy) {
        return;
    }
    if !map.contains_key(canonical) {
        if let Some(value) = map.remove(legacy) {
            map.insert(canonical.to_string(), value);
        }
    }
}

fn normalize_entry_list(map: &mut Map<String, Value>, key: &str, required: &[&str]) {
    let raw_is_empty_array = matches!(map.get(key), Some(Value::Array(items)) if items.is_empty());
    let entries: Vec<Value> = match map.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                let Value::Object(entry) = item else {
                    return None;
                };
                let stringified = stringify_keys(item);
                let Value::Object(object) = &stringified else {
                    return None;
                };
                if required.iter().all(|req| object.contains_key(*req)) {
                    Some(Value::Object(entry.clone()))
                } else {
                    None
                }
            })
            .collect(),
        _ => Vec::new(),
    };
    if entries.is_empty() {
        // An explicit empty list (`hierarchy: []`) is data; only drop the
        // key when the source is not an empty array.
        if raw_is_empty_array {
            map.insert(key.to_string(), Value::Array(Vec::new()));
        } else {
            map.remove(key);
        }
    } else {
        map.insert(key.to_string(), Value::Array(entries));
    }
}

fn integer_or_nil(value: &Value) -> Option<i64> {
    match value {
        Value::Null => None,
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn build_frontmatter(meta_text: &str) -> Result<(Option<Value>, Config), String> {
    let raw: Value = if meta_text.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        let parsed =
            parse_yaml_value(meta_text).map_err(|e| format!("invalid CHAM frontmatter: {e}"))?;
        if parsed.is_null() {
            Value::Object(Map::new())
        } else {
            parsed
        }
    };
    let Value::Object(raw_map) = &raw else {
        // Non-hash YAML payload: an empty frontmatter.
        let empty = Config {
            book: None,
            layers: Vec::new(),
            lexicons: Vec::new(),
            registries: Vec::new(),
        };
        return Ok((None, empty));
    };

    let mut hash = Map::new();
    for (key, value) in raw_map {
        hash.insert(key.to_string(), value.clone());
    }
    // normalize_frontmatter_hash
    normalize_alias_key(&mut hash, "era_code", "eraCode");
    normalize_alias_key(&mut hash, "title_en", "title-en");
    normalize_date_hash(&mut hash);
    normalize_source_hash(&mut hash);
    normalize_entry_list(&mut hash, "contributors", &["ref"]);
    normalize_entry_list(&mut hash, "hierarchy", &["level", "index"]);

    let config = extract_configuration(&mut hash);
    let frontmatter = build_model("Frontmatter", &Value::Object(hash.clone()))?;
    Ok((Some(frontmatter), config))
}

fn normalize_date_hash(hash: &mut Map<String, Value>) {
    match hash.get("date").cloned() {
        Some(Value::Object(date)) => {
            let mut date = stringify_keys(&Value::Object(date));
            if let Value::Object(map) = &mut date {
                normalize_alias_key(map, "era_code", "eraCode");
            }
            hash.insert("date".to_string(), date);
        }
        _ => {
            hash.remove("date");
        }
    }
}

fn normalize_source_hash(hash: &mut Map<String, Value>) {
    match hash.get("source").cloned() {
        Some(Value::Object(source)) => {
            let mut source = stringify_keys(&Value::Object(source));
            if let Value::Object(map) = &mut source {
                normalize_alias_key(map, "text_ref", "textRef");
                normalize_alias_key(map, "piece_ref", "pieceRef");
            }
            hash.insert("source".to_string(), source);
        }
        _ => {
            hash.remove("source");
        }
    }
}

fn extract_configuration(hash: &mut Map<String, Value>) -> Config {
    let book_raw = hash.remove("book");
    let layers_raw = hash.remove("layers");
    let lexicons_raw = match hash.remove("lexicons") {
        Some(value) if !value.is_null() => Some(value),
        _ => hash.remove("lexicon"),
    };
    let registries_raw = match hash.remove("registries") {
        Some(value) if !value.is_null() => Some(value),
        _ => hash.remove("registry"),
    };
    let book = match &book_raw {
        Some(Value::Object(raw)) => build_book_configuration(raw).ok(),
        _ => None,
    };
    let layers = collection_models(layers_raw.as_ref(), "Layer");
    let lexicons = collection_models(lexicons_raw.as_ref(), "Lexicon");
    let registries = collection_models(registries_raw.as_ref(), "Registry");
    Config {
        book,
        layers,
        lexicons,
        registries,
    }
}

fn collection_models(raw: Option<&Value>, model: &str) -> Vec<Value> {
    let Some(Value::Array(items)) = raw else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item {
            Value::Object(_) => build_model(model, item).ok(),
            _ => None,
        })
        .filter(|value| !drop_empty(value))
        .collect()
}

fn build_book_configuration(raw: &Map<String, Value>) -> Result<Value, String> {
    build_model(
        "BookConfiguration",
        &stringify_keys(&Value::Object(raw.clone())),
    )
}

/// Build a CHAM model wire node from a source hash whose keys are the
/// model's `key_value` mapping (wire) names: known attributes coerce to
/// their declared type, unknown keys are carried through as lutaml's
/// unmapped attributes are.
fn build_model(model: &str, raw: &Value) -> Result<Value, String> {
    let Value::Object(source) = raw else {
        return Ok(cham_mat(model, [] as [(&str, Value); 0]));
    };
    let mut attrs: Map<String, Value> = Map::new();
    let mut unmapped: Vec<(String, Value)> = Vec::new();
    let records = wire::attr_records("cham", model)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (key, value) in source {
        let record = records.iter().find(|record| {
            let wire_name = record
                .get("wire_name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| record.get("name").and_then(Value::as_str).unwrap_or(""));
            wire_name == key
        });
        let Some(record) = record else {
            if !value.is_null() {
                unmapped.push((key.clone(), value.clone()));
            }
            continue;
        };
        let Some(attr) = record.get("name").and_then(Value::as_str) else {
            continue;
        };
        let kind = record
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("scalar");
        let collection = record
            .get("collection")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if collection {
            let Some(items) = value.as_array() else {
                continue;
            };
            let mut built = Vec::new();
            for item in items {
                if kind == "model" {
                    if item.is_object() {
                        let model_wire = record
                            .get("model_wire")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let child = build_model(model_wire, item)?;
                        if !drop_empty(&child) {
                            built.push(child);
                        }
                    }
                } else {
                    built.push(item.clone());
                }
            }
            if !built.is_empty() || keeps_empty_collection(model, attr) {
                attrs.insert(attr.to_string(), Value::Array(built));
            }
            continue;
        }
        match kind {
            "model" => {
                if value.is_object() {
                    let model_wire = record
                        .get("model_wire")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let child = build_model(model_wire, value)?;
                    if !drop_empty(&child) {
                        attrs.insert(attr.to_string(), child);
                    }
                }
            }
            "passthrough" => {
                // Untyped scalar (`id`, `hierarchy[].parent`): keep the
                // source scalar's type (integer vs string).
                if !value.is_null() {
                    attrs.insert(attr.to_string(), value.clone());
                }
            }
            _ => {
                let scalar = record
                    .get("scalar")
                    .and_then(Value::as_str)
                    .unwrap_or("string");
                if let Some(coerced) = coerce_scalar(scalar, value) {
                    attrs.insert(attr.to_string(), coerced);
                }
            }
        }
    }
    let mut wire_value = cham_mat_map(model, &attrs);
    if let Some(map) = wire_value.as_object_mut() {
        for (key, value) in unmapped {
            map.insert(key, value);
        }
    }
    Ok(wire_value)
}

fn coerce_scalar(scalar: &str, value: &Value) -> Option<Value> {
    match scalar {
        "integer" => match value {
            Value::Number(number) => number.as_i64().map(json_int),
            Value::String(text) => text.trim().parse::<i64>().ok().map(json_int),
            _ => None,
        },
        "boolean" => match value {
            Value::Bool(flag) => Some(Value::Bool(*flag)),
            Value::String(text) => match text.trim() {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            },
            _ => None,
        },
        _ => match value {
            Value::Null => None,
            Value::String(text) => Some(Value::String(text.clone())),
            Value::Number(number) => Some(Value::String(number.to_string())),
            Value::Bool(flag) => Some(Value::String(flag.to_string())),
            other => Some(other.clone()),
        },
    }
}

// ---------------------------------------------------------------------------
// Text body: blocks, markers, text sections
// ---------------------------------------------------------------------------

struct TextSectionDraft {
    level: String,
    label: Option<String>,
    index: i64,
    start_block: i64,
    end_block: i64,
}

fn parse_text_body(
    body: &str,
    base_line: i64,
    ctx: &mut Ctx,
) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let mut blocks: Vec<Value> = Vec::new();
    let mut markers: Vec<Value> = Vec::new();
    let mut text_sections: Vec<TextSectionDraft> = Vec::new();
    let mut section_block_counts: std::collections::HashMap<usize, i64> =
        std::collections::HashMap::new();
    let mut active_text_section_index: Option<usize> = None;
    let mut section_counter = 0i64;
    let mut global_block_index = 0i64;

    for (section_index, (section_text, section_offset)) in
        split_newline_runs(body, 3).into_iter().enumerate()
    {
        if ruby_strip(&section_text).is_empty() {
            continue;
        }
        for (block_source, block_relative_offset) in split_newline_runs(&section_text, 2) {
            let trimmed = ruby_strip(&block_source);
            if trimmed.is_empty() {
                continue;
            }
            if let Some(header) = parse_structural_heading(&trimmed) {
                if let Some(active) = active_text_section_index {
                    text_sections[active].end_block = global_block_index;
                }
                section_counter += 1;
                active_text_section_index = Some(text_sections.len());
                text_sections.push(TextSectionDraft {
                    level: header.level,
                    label: header.label,
                    index: section_counter,
                    start_block: global_block_index,
                    end_block: -1,
                });
                continue;
            }
            let count = section_block_counts.entry(section_index).or_insert(0);
            let block_index_in_section = *count;
            *count += 1;
            // 1-based file line of the block's first content character.
            let lead = block_source
                .char_indices()
                .find(|(_, c)| !js_ws(*c))
                .map(|(idx, _)| idx)
                .unwrap_or(0);
            let content_offset = section_offset + block_relative_offset + lead;
            let block_line_start =
                base_line + body[..content_offset].matches('\n').count() as i64;
            let lines_in_block = trimmed.split('\n').count() as i64;
            let (clean, positions) = parse_markers(&trimmed, block_line_start, ctx);
            let flat_text: String = clean.chars().filter(|c| *c != '\n').collect();
            let block = cham_mat(
                "TextBlock",
                [
                    ("section_index", json_int(section_index as i64)),
                    ("block_index_in_section", json_int(block_index_in_section)),
                    ("text", Value::String(flat_text.clone())),
                    ("display", Value::String(clean.clone())),
                    ("source", Value::String(trimmed.clone())),
                    ("line_start", json_int(block_line_start)),
                    ("line_end", json_int(block_line_start + lines_in_block - 1)),
                    (
                        "text_section_index",
                        json_opt_int(active_text_section_index.map(|idx| idx as i64)),
                    ),
                ],
            );
            blocks.push(block);
            markers.extend(extract_markers(
                &positions,
                &clean,
                &flat_text,
                section_index as i64,
                global_block_index,
                block_index_in_section,
                ctx,
            ));
            global_block_index += 1;
        }
    }
    if let Some(active) = active_text_section_index {
        text_sections[active].end_block = global_block_index;
    }
    let text_section_values = text_sections
        .into_iter()
        .map(|section| {
            cham_mat(
                "TextSection",
                [
                    ("level", Value::String(section.level)),
                    ("label", json_opt_str(&section.label)),
                    ("index", json_int(section.index)),
                    ("start_block", json_int(section.start_block)),
                    ("end_block", json_int(section.end_block)),
                ],
            )
        })
        .collect();
    (blocks, markers, text_section_values)
}

/// Split `text` on maximal runs of at least `min_run` newlines, returning
/// each chunk with its starting byte offset in `text` (trailing empty
/// chunks dropped, like Ruby `String#split`).
fn split_newline_runs(text: &str, min_run: usize) -> Vec<(String, usize)> {
    let bytes = text.as_bytes();
    let mut out: Vec<(String, usize)> = Vec::new();
    let mut chunk_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let mut j = i;
            while j < bytes.len() && bytes[j] == b'\n' {
                j += 1;
            }
            if j - i >= min_run {
                out.push((text[chunk_start..i].to_string(), chunk_start));
                chunk_start = j;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    out.push((text[chunk_start..].to_string(), chunk_start));
    while out.last().is_some_and(|(chunk, _)| chunk.is_empty()) {
        out.pop();
    }
    out
}

struct StructuralHeading {
    level: String,
    label: Option<String>,
}

fn parse_structural_heading(trimmed: &str) -> Option<StructuralHeading> {
    if trimmed.contains('\n') {
        return None;
    }
    let rest = trimmed
        .strip_prefix("###")
        .or_else(|| trimmed.strip_prefix("==="))?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    if !ruby_ws(first) {
        return None;
    }
    let mut after_ws = String::new();
    let mut started = false;
    for c in chars {
        if !started && ruby_ws(c) {
            continue;
        }
        started = true;
        after_ws.push(c);
    }
    let content = ruby_strip(&after_ws);
    let content_chars: Vec<char> = content.chars().collect();
    if let Some(colon) = content_chars.iter().position(|c| *c == '：' || *c == ':') {
        let level: String = content_chars[..colon].iter().collect();
        let label: String = content_chars[(colon + 1)..].iter().collect();
        return Some(StructuralHeading {
            level: ruby_strip(&level),
            label: non_empty(&label),
        });
    }
    if let Some(space) = content_chars.iter().position(|c| *c == ' ') {
        let level: String = content_chars[..space].iter().collect();
        let label: String = content_chars[(space + 1)..].iter().collect();
        return Some(StructuralHeading {
            level: ruby_strip(&level),
            label: non_empty(&label),
        });
    }
    Some(StructuralHeading {
        level: content,
        label: None,
    })
}

fn non_empty(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

// ---------------------------------------------------------------------------
// Marker scanner
// ---------------------------------------------------------------------------

struct MarkerPos {
    id: i64,
    is_open: bool,
    /// Character offset within the marker-stripped block text (used for
    /// slicing); persisted marker offsets are UTF-16 code units.
    offset: usize,
    line: i64,
    column: i64,
}

/// CHAM §07 offset unit: UTF-16 code units (JavaScript string length).
fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn parse_markers(source: &str, line_start: i64, ctx: &mut Ctx) -> (String, Vec<MarkerPos>) {
    let chars: Vec<char> = source.chars().collect();
    let mut positions: Vec<MarkerPos> = Vec::new();
    let mut out = String::new();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == '{' {
            let close = chars[index + 1..]
                .iter()
                .position(|c| *c == '}')
                .map(|pos| pos + index + 1);
            if let Some(close_index) = close {
                let inner: String = chars[(index + 1)..close_index].iter().collect();
                if let Some((id, is_open)) = marker_token(&inner) {
                    let (line, column) = line_column(&chars, index, line_start);
                    positions.push(MarkerPos {
                        id,
                        is_open,
                        offset: char_count(&out),
                        line,
                        column,
                    });
                    index = close_index + 1;
                    continue;
                } else if malformed_marker_inner(&inner) {
                    let (line, column) = line_column(&chars, index, line_start);
                    ctx.diagnostic(
                        "CHAM007",
                        &format!("malformed CHAM marker {{{inner}}}"),
                        line,
                        Some(column),
                    );
                }
            } else if malformed_marker_start(&chars, index) {
                let (line, column) = line_column(&chars, index, line_start);
                ctx.diagnostic("CHAM007", "unclosed CHAM marker", line, Some(column));
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    (out, positions)
}

fn marker_token(inner: &str) -> Option<(i64, bool)> {
    if let Some(number) = inner.strip_prefix('/') {
        if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
            return Some((number.parse::<i64>().unwrap_or(0), false));
        }
    } else if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit()) {
        return Some((inner.parse::<i64>().unwrap_or(0), true));
    }
    None
}

fn malformed_marker_inner(inner: &str) -> bool {
    inner.starts_with('/') || inner.chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn malformed_marker_start(chars: &[char], index: usize) -> bool {
    match chars.get(index + 1) {
        Some('/') => chars.get(index + 2).is_some_and(|c| c.is_ascii_digit()),
        Some(c) => c.is_ascii_digit(),
        None => false,
    }
}

fn line_column(chars: &[char], index: usize, line_start: i64) -> (i64, i64) {
    let prefix: String = chars[..index].iter().collect();
    let line = line_start + prefix.matches('\n').count() as i64;
    let last_newline = chars[..index].iter().rposition(|c| *c == '\n');
    let column = match last_newline {
        Some(pos) => (index - pos) as i64,
        None => (index + 1) as i64,
    };
    (line, column)
}

fn extract_markers(
    positions: &[MarkerPos],
    clean: &str,
    flat_text: &str,
    section_index: i64,
    block_index: i64,
    block_index_in_section: i64,
    ctx: &mut Ctx,
) -> Vec<Value> {
    let mut open_positions: Vec<(i64, &MarkerPos)> = Vec::new();
    let mut close_positions: Vec<(i64, &MarkerPos)> = Vec::new();
    for pos in positions {
        if pos.is_open {
            if let Some(existing) = open_positions.iter_mut().find(|(id, _)| *id == pos.id) {
                ctx.diagnostic(
                    "CHAM003",
                    &format!("duplicate CHAM marker ID {}", pos.id),
                    pos.line,
                    Some(pos.column),
                );
                existing.1 = pos;
            } else {
                open_positions.push((pos.id, pos));
            }
        } else if let Some(existing) = close_positions.iter_mut().find(|(id, _)| *id == pos.id) {
            existing.1 = pos;
        } else {
            close_positions.push((pos.id, pos));
        }
    }
    let mut ids: Vec<i64> = Vec::new();
    for (id, _) in &open_positions {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    for (id, _) in &close_positions {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    let clean_chars: Vec<char> = clean.chars().collect();
    let flat_chars: Vec<char> = flat_text.chars().collect();
    let flat_prefix = |offset: usize| -> String {
        clean_chars[..offset.min(clean_chars.len())]
            .iter()
            .filter(|c| **c != '\n')
            .collect()
    };
    let mut out = Vec::new();
    for id in ids {
        let open_pos = open_positions
            .iter()
            .find(|(marker_id, _)| *marker_id == id)
            .map(|(_, pos)| *pos);
        let close_pos = close_positions
            .iter()
            .find(|(marker_id, _)| *marker_id == id)
            .map(|(_, pos)| *pos);
        if let (Some(open_pos), Some(close_pos)) = (open_pos, close_pos) {
            if close_pos.offset >= open_pos.offset {
                let flat_open = flat_prefix(open_pos.offset);
                let flat_close = flat_prefix(close_pos.offset);
                let char_open = flat_open.chars().count();
                let char_close = flat_close.chars().count();
                let offset = utf16_len(&flat_open);
                let length = utf16_len(&flat_close) as i64 - offset as i64;
                if length == 0 {
                    ctx.diagnostic(
                        "CHAM007",
                        &format!("zero-length CHAM marker {{{id}}}"),
                        open_pos.line,
                        Some(open_pos.column),
                    );
                }
                let text: String = flat_chars
                    .iter()
                    .skip(char_open)
                    .take(char_close.saturating_sub(char_open))
                    .collect();
                out.push(cham_mat(
                    "Marker",
                    [
                        ("id", json_int(id)),
                        ("section_index", json_int(section_index)),
                        ("block_index", json_int(block_index)),
                        ("block_index_in_section", json_int(block_index_in_section)),
                        ("offset", json_int(offset as i64)),
                        ("length", json_int(length)),
                        ("text", Value::String(text)),
                        ("line", json_int(open_pos.line)),
                        ("column", json_int(open_pos.column)),
                    ],
                ));
                continue;
            }
        }
        if let Some(open_pos) = open_pos {
            ctx.diagnostic(
                "CHAM007",
                &format!("unclosed CHAM marker {{{id}}}"),
                open_pos.line,
                Some(open_pos.column),
            );
        } else if let Some(close_pos) = close_pos {
            ctx.diagnostic(
                "CHAM007",
                &format!("unexpected closing marker {{/{id}}}"),
                close_pos.line,
                Some(close_pos.column),
            );
            let flat_close = flat_prefix(close_pos.offset);
            out.push(cham_mat(
                "Marker",
                [
                    ("id", json_int(id)),
                    ("section_index", json_int(section_index)),
                    ("block_index", json_int(block_index)),
                    ("block_index_in_section", json_int(block_index_in_section)),
                    ("offset", json_int(utf16_len(&flat_close) as i64)),
                    ("length", json_int(0)),
                    ("line", json_int(close_pos.line)),
                    ("column", json_int(close_pos.column)),
                ],
            ));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Annotation sections and entries
// ---------------------------------------------------------------------------

fn annotation_heading(line: &str, representation: &str) -> Option<String> {
    let marker = if representation == "adoc" { "==" } else { "##" };
    let rest = line.strip_prefix(marker)?;
    let mut chars = rest.chars();
    let first = chars.next()?;
    if !ruby_ws(first) {
        return None;
    }
    let mut started = false;
    let mut group = String::new();
    for c in chars {
        if !started && ruby_ws(c) {
            continue;
        }
        started = true;
        group.push(c);
    }
    Some(ruby_strip(&group))
}

fn is_annotation_target_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('@') else {
        return false;
    };
    let boundary_after = |prefix: &str| -> bool {
        rest.strip_prefix(prefix)
            .is_some_and(|after| after.chars().next().map_or(true, ruby_ws))
    };
    if boundary_after("title") || boundary_after("full") {
        return true;
    }
    if rest.starts_with("range:") {
        return true;
    }
    if rest.starts_with("verse:") || rest.starts_with("position:") || rest.starts_with("v:") {
        return true;
    }
    if rest.starts_with('[') {
        return true;
    }
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && rest.chars().nth(digits) == Some('[')
}

struct SectionMeta {
    contributor: Option<String>,
    role: Option<String>,
    dynasty: Option<String>,
    era: Option<String>,
    era_code: Option<String>,
    era_year: Option<i64>,
    iso: Option<i64>,
    nature: Option<String>,
    extra: Vec<(String, String)>,
}

fn parse_annotation_sections(
    body: &str,
    representation: &str,
    base_line: i64,
    ctx: &mut Ctx,
) -> Vec<Value> {
    let lines: Vec<String> = ruby_lines(body).iter().map(|l| ruby_chomp(l)).collect();
    let mut sections = Vec::new();
    let mut index = 0usize;
    while index < lines.len() {
        let line = &lines[index];
        let line_number = base_line + index as i64;
        if let Some(heading) = annotation_heading(line, representation) {
            index += 1;
            let (meta, next) = parse_section_meta(&lines, index);
            index = next;
            let (entries, next) =
                parse_section_entries(&lines, index, representation, base_line, ctx);
            index = next;
            let mut attrs: Map<String, Value> = Map::new();
            attrs.insert("name".to_string(), Value::String(heading));
            if let Some(meta) = meta_wire(meta) {
                attrs.insert("meta".to_string(), meta);
            }
            if !entries.is_empty() {
                attrs.insert("entries".to_string(), Value::Array(entries));
            }
            attrs.insert("line".to_string(), json_int(line_number));
            attrs.insert("column".to_string(), json_int(1));
            sections.push(cham_mat_map("AnnotationSection", &attrs));
        } else {
            if line.starts_with('@') || line.starts_with('{') {
                ctx.diagnostic(
                    "CHAM009",
                    "malformed CHAM annotation content",
                    line_number,
                    Some(1),
                );
            }
            index += 1;
        }
    }
    sections
}

fn meta_wire(meta: SectionMeta) -> Option<Value> {
    let extra: Vec<Value> = meta
        .extra
        .iter()
        .map(|(key, value)| {
            cham_mat(
                "AnnotationParam",
                [
                    ("key", Value::String(key.clone())),
                    ("value", Value::String(value.clone())),
                ],
            )
        })
        .collect();
    let wire = cham_mat(
        "AnnotationSectionMeta",
        [
            ("contributor", json_opt_str(&meta.contributor)),
            ("role", json_opt_str(&meta.role)),
            ("dynasty", json_opt_str(&meta.dynasty)),
            ("era", json_opt_str(&meta.era)),
            ("era_code", json_opt_str(&meta.era_code)),
            ("era_year", json_opt_int(meta.era_year)),
            ("iso", json_opt_int(meta.iso)),
            ("nature", json_opt_str(&meta.nature)),
            ("extra", Value::Array(extra)),
        ],
    );
    if drop_empty(&wire) {
        None
    } else {
        Some(wire)
    }
}

fn parse_section_meta(lines: &[String], mut index: usize) -> (SectionMeta, usize) {
    let mut meta = SectionMeta {
        contributor: None,
        role: None,
        dynasty: None,
        era: None,
        era_code: None,
        era_year: None,
        iso: None,
        nature: None,
        extra: Vec::new(),
    };
    while index < lines.len() {
        let line = &lines[index];
        if !line.starts_with('@') {
            break;
        }
        if is_annotation_target_line(line) {
            break;
        }
        let Some((key, value)) = parse_metadata_line(line) else {
            break;
        };
        match key.as_str() {
            "contributor" => meta.contributor = Some(value),
            "role" => meta.role = Some(value),
            "dynasty" => meta.dynasty = Some(value),
            "era" => meta.era = Some(value),
            "era_code" | "eraCode" => meta.era_code = Some(value),
            "era_year" => {
                meta.era_year = integer_or_nil(&Value::String(value));
            }
            "iso" => {
                meta.iso = integer_or_nil(&Value::String(value));
            }
            "nature" => meta.nature = Some(value),
            _ => meta.extra.push((key, value)),
        }
        index += 1;
    }
    (meta, index)
}

/// `@key: value` — `/\A@([A-Za-z0-9_]+):\s*(.*)\z/`.
fn parse_metadata_line(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix('@')?;
    let key_len = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .count();
    if key_len == 0 {
        return None;
    }
    let key: String = rest.chars().take(key_len).collect();
    let after = rest.chars().skip(key_len).collect::<String>();
    let after = after.strip_prefix(':')?;
    let value = ruby_strip(after);
    Some((key, value))
}

fn parse_section_entries(
    lines: &[String],
    mut index: usize,
    representation: &str,
    base_line: i64,
    ctx: &mut Ctx,
) -> (Vec<Value>, usize) {
    let mut entries = Vec::new();
    let mut pending: Option<String> = None;
    let mut pending_line: Option<i64> = None;
    let mut pending_column: Option<i64> = None;
    while index < lines.len() {
        let line = &lines[index];
        let line_number = base_line + index as i64;
        if annotation_heading(line, representation).is_some() {
            break;
        }
        if let Some(mut buffered) = pending.take() {
            if ruby_strip(line) == "]" {
                buffered.push_str("\n]");
                if let Some(entry) = parse_annotation_entry(
                    &buffered,
                    pending_line,
                    Some(pending_column.unwrap_or(1)),
                    ctx,
                ) {
                    entries.push(entry);
                }
            } else {
                buffered.push('\n');
                buffered.push_str(line);
                pending = Some(buffered);
            }
            index += 1;
            continue;
        }
        let trimmed = ruby_strip(line);
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if unbalanced_brackets(&trimmed) {
            pending = Some(trimmed);
            pending_line = Some(line_number);
            pending_column = Some(1);
        } else if let Some(entry) =
            parse_annotation_entry(&trimmed, Some(line_number), Some(1), ctx)
        {
            entries.push(entry);
        }
        index += 1;
    }
    if pending.is_some() {
        ctx.diagnostic(
            "CHAM008",
            "unclosed annotation bracket value",
            pending_line.unwrap_or(1),
            pending_column,
        );
    }
    (entries, index)
}

fn unbalanced_brackets(line: &str) -> bool {
    line.matches('[').count() > line.matches(']').count()
}

fn parse_annotation_entry(
    line: &str,
    line_number: Option<i64>,
    column: Option<i64>,
    ctx: &mut Ctx,
) -> Option<Value> {
    let (target, consumed) = match parse_target(line) {
        Some(found) => found,
        None => {
            if line.starts_with('@') || line.starts_with('{') {
                ctx.diagnostic(
                    "CHAM009",
                    "malformed CHAM annotation target",
                    line_number.unwrap_or(1),
                    column,
                );
            }
            return None;
        }
    };
    let rest = ruby_lstrip(&char_slice_from(line, consumed));
    let rest_chars: Vec<char> = rest.chars().collect();
    let kind_len = rest_chars
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || **c == '_' || **c == '-')
        .count();
    if kind_len == 0 {
        ctx.diagnostic(
            "CHAM006",
            "annotation entry missing kind",
            line_number.unwrap_or(1),
            column,
        );
        return None;
    }
    let kind: String = rest_chars[..kind_len].iter().collect();
    let mut rest_index = kind_len;
    while rest_index < rest_chars.len() && ruby_ws(rest_chars[rest_index]) {
        rest_index += 1;
    }
    let rest: String = rest_chars[rest_index..].iter().collect();
    let (params, rest) = parse_params(&rest);
    let bracket = parse_bracket_value(&rest, line_number, column, ctx);
    let params_wire: Vec<Value> = params
        .iter()
        .map(|(key, value)| {
            cham_mat(
                "AnnotationParam",
                [
                    ("key", Value::String(key.clone())),
                    ("value", Value::String(value.clone())),
                ],
            )
        })
        .collect();
    let mut attrs: Map<String, Value> = Map::new();
    attrs.insert("target".to_string(), target);
    attrs.insert("kind".to_string(), Value::String(kind));
    if !params_wire.is_empty() {
        attrs.insert("params".to_string(), Value::Array(params_wire));
    }
    if let Some(headword) = bracket.headword {
        attrs.insert("headword".to_string(), Value::String(headword));
    }
    attrs.insert("value".to_string(), Value::String(bracket.value));
    if let Some(line_number) = line_number {
        attrs.insert("line".to_string(), json_int(line_number));
    }
    if let Some(column) = column {
        attrs.insert("column".to_string(), json_int(column));
    }
    Some(cham_mat_map("AnnotationEntry", &attrs))
}

fn parse_params(text: &str) -> (Vec<(String, String)>, String) {
    let mut params = Vec::new();
    let mut rest = text.to_string();
    loop {
        let chars: Vec<char> = rest.chars().collect();
        let key_len = chars
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
            .count();
        if key_len == 0 || chars.get(key_len) != Some(&':') {
            break;
        }
        let value_start = key_len + 1;
        let value_len = chars[value_start..]
            .iter()
            .take_while(|c| !ruby_ws(**c))
            .count();
        if value_len == 0 {
            break;
        }
        let key: String = chars[..key_len].iter().collect();
        let value: String = chars[value_start..value_start + value_len].iter().collect();
        params.push((key, value));
        let mut next = value_start + value_len;
        while next < chars.len() && ruby_ws(chars[next]) {
            next += 1;
        }
        rest = chars[next..].iter().collect();
    }
    (params, rest)
}

struct BracketValue {
    headword: Option<String>,
    value: String,
}

fn parse_bracket_value(
    text: &str,
    line_number: Option<i64>,
    column: Option<i64>,
    ctx: &mut Ctx,
) -> BracketValue {
    let text = ruby_lstrip(text);
    let chars: Vec<char> = text.chars().collect();
    if chars.first() != Some(&'[') {
        return BracketValue {
            headword: None,
            value: String::new(),
        };
    }
    let first_end = find_matching_bracket(&chars, 0);
    if first_end < 0 {
        ctx.diagnostic(
            "CHAM008",
            "unclosed annotation bracket value",
            line_number.unwrap_or(1),
            column,
        );
        return BracketValue {
            headword: None,
            value: String::new(),
        };
    }
    let first: String = chars[1..first_end as usize].iter().collect();
    let after_first = ruby_lstrip(&chars[(first_end as usize + 1)..].iter().collect::<String>());
    let after_chars: Vec<char> = after_first.chars().collect();
    if after_chars.first() == Some(&'[') {
        let second_end = find_matching_bracket(&after_chars, 0);
        if second_end < 0 {
            ctx.diagnostic(
                "CHAM008",
                "unclosed annotation bracket value",
                line_number.unwrap_or(1),
                column,
            );
            return BracketValue {
                headword: Some(first),
                value: String::new(),
            };
        }
        BracketValue {
            headword: Some(first),
            value: after_chars[1..second_end as usize].iter().collect(),
        }
    } else {
        BracketValue {
            headword: None,
            value: first,
        }
    }
}

fn find_matching_bracket(chars: &[char], start: usize) -> i64 {
    if chars.get(start) != Some(&'[') {
        return -1;
    }
    let after_open: Vec<char> = chars[(start + 1)..].to_vec();
    let first_close = after_open.iter().position(|c| *c == ']');
    let first_newline = after_open.iter().position(|c| *c == '\n');
    if let Some(close) = first_close {
        if first_newline.is_none() || close < first_newline.unwrap() {
            return (start + 1 + close) as i64;
        }
    }
    let mut offset = 0usize;
    let mut line_start = 0usize;
    let mut lines: Vec<&[char]> = Vec::new();
    for (position, c) in after_open.iter().enumerate() {
        if *c == '\n' {
            lines.push(&after_open[line_start..position]);
            line_start = position + 1;
        }
    }
    lines.push(&after_open[line_start..]);
    for line in lines {
        let text: String = line.iter().collect();
        if ruby_strip(&text) == "]" {
            if let Some(position) = line.iter().position(|c| *c == ']') {
                return (start + 1 + offset + position) as i64;
            }
        }
        offset += line.len() + 1;
    }
    if let Some(last_close) = after_open.iter().rposition(|c| *c == ']') {
        (start + 1 + last_close) as i64
    } else {
        -1
    }
}

fn boundary_at(chars: &[char], index: usize) -> bool {
    match chars.get(index) {
        None => true,
        Some(c) => ruby_ws(*c),
    }
}

fn parse_target(line: &str) -> Option<(Value, usize)> {
    let chars: Vec<char> = line.chars().collect();
    // `\A\{(\d+)\}`
    if chars.first() == Some(&'{') {
        let digits = chars[1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && chars.get(1 + digits) == Some(&'}') {
            let id: String = chars[1..1 + digits].iter().collect();
            let target = cham_mat(
                "AnnotationTarget",
                [
                    ("type", Value::String("marker".to_string())),
                    ("marker_id", json_int(id.parse::<i64>().unwrap_or(0))),
                ],
            );
            return Some((target, 2 + digits));
        }
    }
    if chars.first() != Some(&'@') {
        return None;
    }
    let prefix_matches = |literal: &str| -> bool {
        line.starts_with(literal) && boundary_at(&chars, char_count(literal))
    };
    if prefix_matches("@title") {
        return Some((
            cham_mat(
                "AnnotationTarget",
                [("type", Value::String("title".to_string()))],
            ),
            6,
        ));
    }
    if prefix_matches("@full") {
        return Some((
            cham_mat(
                "AnnotationTarget",
                [("type", Value::String("full".to_string()))],
            ),
            5,
        ));
    }
    if line.starts_with("@range:") {
        let (selection, consumed) = crate::cham_target::parse_range_target(line)?;
        return Some((crate::cham_target::range_target_value(&selection), consumed));
    }
    if line.starts_with("@verse:") || line.starts_with("@position:") {
        let prefix = if line.starts_with("@verse:") {
            "@verse:"
        } else {
            "@position:"
        };
        let prefix_len = char_count(prefix);
        let tail: String = chars[prefix_len..].iter().collect();
        let spec: String = tail
            .split(|c: char| ruby_ws(c))
            .next()
            .unwrap_or("")
            .to_string();
        let spec_chars: Vec<char> = spec.chars().collect();
        let digits1 = spec_chars.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits1 == 0 {
            return None;
        }
        let mut cursor = digits1;
        let mut char_offset: Option<i64> = None;
        let mut end_offset: Option<i64> = None;
        if spec_chars.get(cursor) == Some(&':') {
            let digits2 = spec_chars[cursor + 1..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if digits2 == 0 {
                return None;
            }
            let parsed: String = spec_chars[cursor + 1..cursor + 1 + digits2]
                .iter()
                .collect();
            char_offset = parsed.parse::<i64>().ok();
            cursor += 1 + digits2;
            if spec_chars.get(cursor) == Some(&'-') {
                let digits3 = spec_chars[cursor + 1..]
                    .iter()
                    .take_while(|c| c.is_ascii_digit())
                    .count();
                if digits3 == 0 {
                    return None;
                }
                let parsed: String = spec_chars[cursor + 1..cursor + 1 + digits3]
                    .iter()
                    .collect();
                end_offset = parsed.parse::<i64>().ok();
                cursor += 1 + digits3;
            }
        }
        if cursor != spec_chars.len() {
            return None;
        }
        if !boundary_at(&chars, prefix_len + spec_chars.len()) {
            return None;
        }
        let line_no: String = spec_chars[..digits1].iter().collect();
        let target = match char_offset {
            Some(char_offset) => cham_mat(
                "AnnotationTarget",
                [
                    ("type", Value::String("verse".to_string())),
                    ("line", json_int(line_no.parse::<i64>().unwrap_or(0))),
                    ("char", json_int(char_offset)),
                    ("end_offset", json_opt_int(end_offset)),
                ],
            ),
            None => cham_mat(
                "AnnotationTarget",
                [
                    ("type", Value::String("verse-all".to_string())),
                    ("line", json_int(line_no.parse::<i64>().unwrap_or(0))),
                ],
            ),
        };
        return Some((target, prefix_len + spec_chars.len()));
    }
    if line.starts_with("@v:") {
        let tail: String = chars[3..].iter().collect();
        let spec: String = tail
            .split(|c: char| ruby_ws(c))
            .next()
            .unwrap_or("")
            .to_string();
        if spec.is_empty() || !spec.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let spec_len = char_count(&spec);
        if !boundary_at(&chars, 3 + spec_len) {
            return None;
        }
        let target = cham_mat(
            "AnnotationTarget",
            [
                ("type", Value::String("verse-all".to_string())),
                ("line", json_int(spec.parse::<i64>().unwrap_or(0))),
            ],
        );
        return Some((target, 3 + spec_len));
    }
    let paren_digits = chars[1..].iter().take_while(|c| c.is_ascii_digit()).count();
    if paren_digits > 0 && chars.get(1 + paren_digits) == Some(&'[') {
        let hint: String = chars[1..1 + paren_digits].iter().collect();
        return parse_text_target(
            &chars,
            Some(hint.parse::<i64>().unwrap_or(0)),
            2 + paren_digits,
        );
    }
    if chars.get(1) == Some(&'[') {
        return parse_text_target(&chars, None, 2);
    }
    None
}

fn parse_text_target(
    chars: &[char],
    verse_hint: Option<i64>,
    bracket_start: usize,
) -> Option<(Value, usize)> {
    let close_index = chars[bracket_start..]
        .iter()
        .position(|c| *c == ']')
        .map(|pos| pos + bracket_start)?;
    let quote: String = chars[bracket_start..close_index].iter().collect();
    if quote.is_empty() {
        return None;
    }
    let target = cham_mat(
        "AnnotationTarget",
        [
            ("type", Value::String("text".to_string())),
            ("quote", Value::String(quote)),
            ("verse_hint", json_opt_int(verse_hint)),
        ],
    );
    Some((target, close_index + 1))
}
