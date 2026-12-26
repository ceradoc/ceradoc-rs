//! Markdown format-model inflation: the Rust port of the Ruby
//! `Ceradoc::Markdown::Bindings` hooks, the document-scoped ALD `Scope`,
//! and the `BindingInflater` table (embedded in the sealed artifact's
//! `model_bindings`). Produces the format-model wire JSON the vectors
//! seal.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::md_parse;
use crate::wire;

const MD_ARTIFACT: &str =
    include_str!("../grammar/ceradoc-markdown.artifact.json");

// ---------------------------------------------------------------------------
// Bindings table compilation (artifact `model_bindings`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum MdVia {
    Hook(String),
    Verb {
        verb: String,
        config: Value,
    },
}

#[derive(Debug, Clone)]
struct MdBinding {
    keys: Vec<String>, // sorted exact key set
    model: Option<String>,
    captures: Vec<(String, String)>, // attr -> capture
    raw: Vec<(String, String)>,      // attr -> capture
    defaults: Map<String, Value>,
    via: Option<MdVia>,
    scoped: bool,
}

struct MdBindings {
    block: Vec<MdBinding>,
    inline: Vec<MdBinding>,
}

fn string_array(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn pair_map(v: Option<&Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(Value::Object(map)) = v {
        for (k, v) in map {
            if let Some(s) = v.as_str() {
                out.push((k.clone(), s.to_string()));
            }
        }
    }
    out
}

fn compile_rule(rule: &Value) -> Result<Vec<MdBinding>, String> {
    let obj = rule
        .as_object()
        .ok_or_else(|| "markdown binding rule is not an object".to_string())?;
    let base_keys = string_array(obj.get("keys").ok_or("missing keys")?);
    let optional = obj
        .get("optional")
        .map(string_array)
        .unwrap_or_default();
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let defaults = obj
        .get("defaults")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut captures = pair_map(obj.get("captures"));
    captures.extend(pair_map(obj.get("children")));
    let raw = pair_map(obj.get("raw"));
    let via = match obj.get("via") {
        None | Some(Value::Null) => None,
        Some(Value::String(hook)) => Some(MdVia::Hook(hook.clone())),
        Some(Value::Object(map)) => {
            let verb = map
                .get("verb")
                .and_then(Value::as_str)
                .ok_or("via mapping without verb")?
                .to_string();
            Some(MdVia::Verb {
                verb,
                config: Value::Object(map.clone()),
            })
        }
        Some(other) => return Err(format!("unsupported via shape {other}")),
    };
    let scoped = obj
        .get("scoped")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let required: Vec<String> = base_keys
        .iter()
        .filter(|k| !optional.contains(k))
        .cloned()
        .collect();
    let mut out = Vec::new();
    for mask in 0usize..(1usize << optional.len()) {
        let mut keys = required.clone();
        for (i, key) in optional.iter().enumerate() {
            if mask & (1 << i) != 0 {
                keys.push(key.clone());
            }
        }
        keys.sort();
        keys.dedup();
        let binding = MdBinding {
            keys: keys.clone(),
            model: model.clone(),
            captures: captures
                .iter()
                .filter(|(_, capture)| keys.contains(capture))
                .cloned()
                .collect(),
            raw: raw
                .iter()
                .filter(|(_, capture)| keys.contains(capture))
                .cloned()
                .collect(),
            defaults: defaults.clone(),
            via: via.clone(),
            scoped,
        };
        out.push(binding);
    }
    Ok(out)
}

fn compile_bindings() -> MdBindings {
    let artifact: Value =
        serde_json::from_str(MD_ARTIFACT).expect("embedded markdown artifact parses");
    let table = artifact
        .get("model_bindings")
        .expect("embedded markdown artifact carries model_bindings");
    let rules = table
        .get("rules")
        .and_then(Value::as_object)
        .expect("markdown model_bindings rules");
    let mut block = Vec::new();
    let mut inline = Vec::new();
    for (_name, rule) in rules {
        let compiled = compile_rule(rule).expect("markdown binding rule compiles");
        let group = rule.get("group").and_then(Value::as_str);
        match group {
            Some("block") => block.extend(compiled),
            Some("inline") => inline.extend(compiled),
            _ => {
                block.extend(compiled.clone());
                inline.extend(compiled);
            }
        }
    }
    MdBindings { block, inline }
}

fn bindings() -> &'static MdBindings {
    static BINDINGS: OnceLock<MdBindings> = OnceLock::new();
    BINDINGS.get_or_init(compile_bindings)
}

fn find_binding(list: &'static [MdBinding], map: &Map<String, Value>) -> Option<&'static MdBinding> {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    list.iter()
        .find(|b| b.keys.iter().eq(keys.iter().map(|s| *s)))
}

// ---------------------------------------------------------------------------
// Ruby-semantics value helpers
// ---------------------------------------------------------------------------

fn ruby_strip(text: &str) -> String {
    text.trim_matches(|c: char| {
        c == '\0' || matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{0b}' | '\u{0c}')
    })
    .to_string()
}

fn is_ruby_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{0b}' | '\u{0c}')
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_word_or_dash(c: char) -> bool {
    is_word_char(c) || c == '-'
}

fn value_to_s(v: &Value) -> String {
    md_parse::ruby_to_s(v)
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

fn obj<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn materialize_md(model: &str, attrs: &Map<String, Value>) -> Value {
    if model == "Extension" {
        // Ruby's lutaml collection cast turns an options Hash into a
        // single default NamedValue.
        if matches!(attrs.get("options"), Some(Value::Object(_))) {
            let mut adjusted = attrs.clone();
            let default = wire::default_wire("md", "NamedValue")
                .unwrap_or_else(|| Value::Object(Map::new()));
            adjusted.insert("options".to_string(), Value::Array(vec![default]));
            return wire::materialize("md", model, &adjusted);
        }
    }
    wire::materialize("md", model, attrs)
}

fn mat_attrs(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), v);
    }
    materialize_md(model, &map)
}

// ---------------------------------------------------------------------------
// HTML-ish extraction helpers (Ruby Bindings::Captures)
// ---------------------------------------------------------------------------

fn extract_text(content: &Value) -> String {
    if let Some((text, _)) = md_parse::slice_parts(content) {
        return text.to_string();
    }
    match content {
        Value::Array(items) => items.iter().map(extract_text).collect::<Vec<_>>().join(""),
        Value::Object(map) => {
            if let Some(t) = map.get("text") {
                value_to_s(t)
            } else if let Some(l) = map.get("ln") {
                value_to_s(l)
            } else {
                map.values().map(extract_text).collect::<Vec<_>>().join("")
            }
        }
        other => value_to_s(other),
    }
}

fn extract_text_from_p(para: &Value) -> String {
    if let Some((text, _)) = md_parse::slice_parts(para) {
        return text.to_string();
    }
    match para {
        Value::Object(map) => value_to_s(map.get("ln").unwrap_or(&Value::Null)),
        Value::Array(items) => items
            .iter()
            .map(|l| match l {
                Value::Object(map) => value_to_s(map.get("ln").unwrap_or(&Value::Null)),
                other => value_to_s(other),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => value_to_s(other),
    }
}

fn extract_code(code_block: &Value) -> String {
    if let Some((text, _)) = md_parse::slice_parts(code_block) {
        return text.to_string();
    }
    match code_block {
        Value::Array(items) => items
            .iter()
            .map(|l| match l {
                Value::Object(map) => value_to_s(map.get("ln").unwrap_or(&Value::Null)),
                other => value_to_s(other),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(map) => value_to_s(map.get("ln").unwrap_or(&Value::Null)),
        other => value_to_s(other),
    }
}

fn ruby_array(v: Option<&Value>) -> Vec<Value> {
    if let Some(val) = v {
        if md_parse::slice_parts(val).is_some() {
            return vec![val.clone()];
        }
    }
    match v {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| Value::Array(vec![Value::String(k.clone()), v.clone()]))
            .collect(),
        Some(other) => vec![other.clone()],
    }
}

fn extract_row_cells(row: Option<&Value>) -> Vec<String> {
    if let Some(val) = row {
        if md_parse::is_hash_value(val) {
            // Ruby `Array(hash)` yields [key, value] pairs; each pair is
            // not a Hash so `.to_s` is Array#inspect. The row hash comes
            // from the table_row grammar sequence, whose insertion order
            // is `cell, row_rest, last_cell` (the JSON map sorts keys).
            let map = val.as_object().unwrap();
            let mut order: Vec<String> = Vec::new();
            for key in ["cell", "row_rest", "last_cell"] {
                if map.contains_key(key) {
                    order.push(key.to_string());
                }
            }
            for key in map.keys() {
                if !order.contains(key) {
                    order.push(key.clone());
                }
            }
            return order
                .iter()
                .map(|key| {
                    let v = map.get(key).unwrap();
                    let pair = format!(
                        "[{}, {}]",
                        md_parse::ruby_symbol_inspect(key),
                        md_parse::json_ruby_inspect(v)
                    );
                    ruby_strip(&pair)
                })
                .collect();
        }
    }
    ruby_array(row)
        .iter()
        .map(|cell| {
            let raw = if md_parse::is_hash_value(cell) {
                cell.as_object()
                    .unwrap()
                    .get("cell")
                    .cloned()
                    .unwrap_or(Value::Null)
            } else {
                cell.clone()
            };
            ruby_strip(&value_to_s(&raw))
        })
        .collect()
}

fn flatten_inline_text(subtree: &Value) -> String {
    if let Some((text, _)) = md_parse::slice_parts(subtree) {
        return text.to_string();
    }
    match subtree {
        Value::Array(items) => items
            .iter()
            .map(flatten_inline_text)
            .collect::<Vec<_>>()
            .join(""),
        Value::Object(map) => {
            if let Some(t) = map.get("text") {
                value_to_s(t)
            } else if let Some(code) = map.get("code") {
                format!("`{}`", value_to_s(code))
            } else if let Some(link) = map.get("link").filter(|v| v.is_object()) {
                format!(
                    "[{}]({})",
                    flatten_inline_text(obj(link, "link_text").unwrap_or(&Value::Null)),
                    flatten_inline_text(obj(link, "link_url").unwrap_or(&Value::Null))
                )
            } else if let Some(image) = map.get("image").filter(|v| v.is_object()) {
                format!(
                    "![{}]({})",
                    flatten_inline_text(obj(image, "link_text").unwrap_or(&Value::Null)),
                    flatten_inline_text(obj(image, "link_url").unwrap_or(&Value::Null))
                )
            } else {
                map.values()
                    .map(flatten_inline_text)
                    .collect::<Vec<_>>()
                    .join("")
            }
        }
        other => value_to_s(other),
    }
}

fn heading_level(heading: &str) -> i64 {
    if heading.starts_with('#') {
        heading.chars().count() as i64
    } else if heading.starts_with('=') {
        1
    } else if heading.starts_with('-') {
        2
    } else {
        heading.chars().count() as i64
    }
}

// ---------------------------------------------------------------------------
// IAL / extension-options scanners
// ---------------------------------------------------------------------------

struct IalParsed {
    id: Option<String>,
    classes: Vec<String>,
    attributes: Vec<(String, String)>,
}

fn char_len_at(s: &str, i: usize) -> usize {
    s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(0)
}

fn char_at_idx(s: &str, i: usize) -> Option<char> {
    s[i..].chars().next()
}

fn skip_ruby_space(s: &str, mut i: usize) -> usize {
    while let Some(c) = char_at_idx(s, i) {
        if is_ruby_space(c) {
            i += c.len_utf8();
        } else {
            break;
        }
    }
    i
}

fn scan_ial_class(s: &str, i: usize) -> Option<(usize, String)> {
    let bytes = s.as_bytes();
    if i >= bytes.len() || bytes[i] != b'.' {
        return None;
    }
    let mut j = i + 1;
    if j < bytes.len() && bytes[j] == b'-' {
        j += 1;
    }
    let c = char_at_idx(s, j)?;
    if !is_word_char(c) {
        return None;
    }
    j += c.len_utf8();
    while let Some(c) = char_at_idx(s, j) {
        if is_word_or_dash(c) {
            j += c.len_utf8();
        } else {
            break;
        }
    }
    Some((j, s[i + 1..j].to_string()))
}

fn scan_ial_id(s: &str, i: usize) -> Option<(usize, String)> {
    let bytes = s.as_bytes();
    if i >= bytes.len() || bytes[i] != b'#' {
        return None;
    }
    let mut j = i + 1;
    let c = char_at_idx(s, j)?;
    if !is_word_char(c) {
        return None;
    }
    j += c.len_utf8();
    while let Some(c) = char_at_idx(s, j) {
        if is_word_or_dash(c) {
            j += c.len_utf8();
        } else {
            break;
        }
    }
    Some((j, s[i + 1..j].to_string()))
}

/// `(\w[\w-]*)\s*=\s*` — returns (end, key).
fn scan_key_eq(s: &str, i: usize) -> Option<(usize, String)> {
    let mut j = i;
    let c = char_at_idx(s, j)?;
    if !is_word_char(c) {
        return None;
    }
    j += c.len_utf8();
    while let Some(c) = char_at_idx(s, j) {
        if is_word_or_dash(c) {
            j += c.len_utf8();
        } else {
            break;
        }
    }
    let key = s[i..j].to_string();
    let mut k = j;
    while let Some(c) = char_at_idx(s, k) {
        if is_ruby_space(c) {
            k += c.len_utf8();
        } else {
            break;
        }
    }
    if k >= s.len() || s.as_bytes()[k] != b'=' {
        return None;
    }
    k += 1;
    while let Some(c) = char_at_idx(s, k) {
        if is_ruby_space(c) {
            k += c.len_utf8();
        } else {
            break;
        }
    }
    Some((k, key))
}

fn scan_quoted_value(s: &str, i: usize, handle_escapes: bool) -> Option<(usize, String)> {
    if i >= s.len() {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[i] == b'"' {
        let mut j = i + 1;
        loop {
            if j >= s.len() {
                return None;
            }
            let c = char_at_idx(s, j)?;
            if c == '"' {
                let raw = &s[i + 1..j];
                let value = if handle_escapes {
                    raw.replace("\\\"", "\"")
                } else {
                    raw.to_string()
                };
                return Some((j + 1, value));
            }
            if c == '\\' {
                if j + 1 >= s.len() {
                    return None;
                }
                let next = char_at_idx(s, j + 1)?;
                j = j + 1 + next.len_utf8();
            } else {
                j += c.len_utf8();
            }
        }
    }
    if bytes[i] == b'\'' {
        let mut j = i + 1;
        loop {
            if j >= s.len() {
                return None;
            }
            let c = char_at_idx(s, j)?;
            if c == '\'' {
                let raw = &s[i + 1..j];
                let value = if handle_escapes {
                    raw.replace("\\'", "'")
                } else {
                    raw.to_string()
                };
                return Some((j + 1, value));
            }
            if c == '\\' {
                if j + 1 >= s.len() {
                    return None;
                }
                let next = char_at_idx(s, j + 1)?;
                j = j + 1 + next.len_utf8();
            } else {
                j += c.len_utf8();
            }
        }
    }
    // (\S+)
    let mut j = i;
    while let Some(c) = char_at_idx(s, j) {
        if is_ruby_space(c) {
            break;
        }
        j += c.len_utf8();
    }
    if j == i {
        return None;
    }
    Some((j, s[i..j].to_string()))
}

fn parse_ial_content(content: &str) -> IalParsed {
    let mut out = IalParsed {
        id: None,
        classes: Vec::new(),
        attributes: Vec::new(),
    };
    let mut i = 0usize;
    while i < content.len() {
        i = skip_ruby_space(content, i);
        if i >= content.len() {
            break;
        }
        if let Some((j, class)) = scan_ial_class(content, i) {
            out.classes.push(class);
            i = j;
            continue;
        }
        if let Some((j, id)) = scan_ial_id(content, i) {
            out.id = Some(id);
            i = j;
            continue;
        }
        if let Some((j, key)) = scan_key_eq(content, i) {
            i = j;
            if let Some((k, value)) = scan_quoted_value(content, i, true) {
                i = k;
                if let Some(existing) = out.attributes.iter_mut().find(|(ek, _)| *ek == key) {
                    existing.1 = value;
                } else {
                    out.attributes.push((key, value));
                }
            } else if let Some(existing) = out.attributes.iter_mut().find(|(ek, _)| *ek == key) {
                existing.1 = String::new();
            } else {
                out.attributes.push((key, String::new()));
            }
            continue;
        }
        // Skip one unknown non-space token (\S+).
        let start = i;
        while let Some(c) = char_at_idx(content, i) {
            if is_ruby_space(c) {
                break;
            }
            i += c.len_utf8();
        }
        if i == start {
            i += char_len_at(content, i).max(1);
        }
    }
    out
}

fn parse_extension_options(content: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0usize;
    while i < content.len() {
        i = skip_ruby_space(content, i);
        if i >= content.len() {
            break;
        }
        if let Some((j, key)) = scan_key_eq(content, i) {
            i = j;
            let value = if let Some((k, v)) = scan_ext_option_value(content, i) {
                i = k;
                v
            } else {
                String::new()
            };
            if let Some(existing) = out.iter_mut().find(|(ek, _)| *ek == key) {
                existing.1 = value;
            } else {
                out.push((key, value));
            }
        } else {
            let len = char_len_at(content, i).max(1);
            i += len;
        }
    }
    out
}

fn scan_ext_option_value(s: &str, i: usize) -> Option<(usize, String)> {
    if i >= s.len() {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[i] == b'"' {
        let mut j = i + 1;
        while j < s.len() {
            match bytes[j] {
                b'"' => return Some((j + 1, s[i + 1..j].to_string())),
                b'\\' => return None,
                _ => j += char_len_at(s, j),
            }
        }
        return None;
    }
    if bytes[i] == b'\'' {
        let mut j = i + 1;
        while j < s.len() {
            match bytes[j] {
                b'\'' => return Some((j + 1, s[i + 1..j].to_string())),
                b'\\' => return None,
                _ => j += char_len_at(s, j),
            }
        }
        return None;
    }
    let mut j = i;
    while let Some(c) = char_at_idx(s, j) {
        if is_ruby_space(c) {
            break;
        }
        j += c.len_utf8();
    }
    if j == i {
        Some((i, String::new()))
    } else {
        Some((j, s[i..j].to_string()))
    }
}

fn named_values(pairs: &[(String, String)]) -> Vec<Value> {
    pairs
        .iter()
        .map(|(name, value)| {
            mat_attrs(
                "NamedValue",
                vec![
                    ("name", Value::String(name.clone())),
                    ("value", Value::String(value.clone())),
                ],
            )
        })
        .collect()
}

fn attribute_list_map(parsed: &IalParsed) -> Map<String, Value> {
    let mut map = Map::new();
    if let Some(id) = &parsed.id {
        map.insert("id".to_string(), Value::String(id.clone()));
    }
    map.insert(
        "classes".to_string(),
        Value::Array(
            parsed
                .classes
                .iter()
                .map(|c| Value::String(c.clone()))
                .collect(),
        ),
    );
    map.insert(
        "attributes".to_string(),
        Value::Array(named_values(&parsed.attributes)),
    );
    map
}

fn ial_attrs(attrs: &Map<String, Value>) -> Map<String, Value> {
    if !attrs.contains_key("ial") {
        return Map::new();
    }
    let content = value_to_s(attrs.get("ial").unwrap());
    let parsed = parse_ial_content(&content);
    let mut out = Map::new();
    if let Some(id) = parsed.id {
        out.insert("id".to_string(), Value::String(id));
    }
    out.insert(
        "classes".to_string(),
        Value::Array(
            parsed
                .classes
                .iter()
                .map(|c| Value::String(c.clone()))
                .collect(),
        ),
    );
    out.insert(
        "attributes".to_string(),
        Value::Array(named_values(&parsed.attributes)),
    );
    out
}

// ---------------------------------------------------------------------------
// Document scope (ALD definitions)
// ---------------------------------------------------------------------------

struct MdScope {
    definitions: HashMap<String, Value>,
}

impl MdScope {
    fn new() -> Self {
        Self {
            definitions: HashMap::new(),
        }
    }

    fn define(&mut self, name: &str, parsed: &IalParsed) {
        let mut map = attribute_list_map(parsed);
        map.insert("name".to_string(), Value::String(name.to_string()));
        self.definitions
            .insert(name.to_string(), materialize_md("AttributeList", &map));
    }

    fn resolve(&self, ial_content: &str) -> Value {
        let content = ruby_strip(ial_content);
        let is_word = !content.is_empty() && content.chars().all(is_word_char);
        if is_word {
            if let Some(v) = self.definitions.get(&content) {
                return v.clone();
            }
        }
        let parsed = parse_ial_content(&content);
        let map = attribute_list_map(&parsed);
        materialize_md("AttributeList", &map)
    }
}

// ---------------------------------------------------------------------------
// Inflater context
// ---------------------------------------------------------------------------

struct MdCtx {
    scope: MdScope,
    block_bindings: &'static [MdBinding],
    inline_bindings: &'static [MdBinding],
}

impl MdCtx {
    fn new() -> Self {
        let bindings = bindings();
        Self {
            scope: MdScope::new(),
            block_bindings: &bindings.block,
            inline_bindings: &bindings.inline,
        }
    }

    // -- block inflater ----------------------------------------------------

    fn inflate_block(&mut self, node: &Value) -> Result<Option<Value>, String> {
        if md_parse::is_hash_value(node) {
            if let Value::Object(map) = node {
                if let Some(binding) = find_binding(self.block_bindings, map) {
                    return self.apply_binding(binding, node, false);
                }
            }
        }
        Ok(None)
    }

    fn transform_block_element(&mut self, value: &Value) -> Result<Option<Value>, String> {
        match value {
            Value::Null => Ok(None),
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    if let Some(v) = self.transform_block_element(item)? {
                        out.push(v);
                    }
                }
                Ok(Some(Value::Array(out)))
            }
            Value::Object(_) if md_parse::is_hash_value(value) => self.inflate_block(value),
            Value::Object(_) => Ok(Some(mat_attrs(
                "Text",
                vec![("content", Value::String(value_to_s(value)))],
            ))),
            other => Ok(Some(mat_attrs(
                "Text",
                vec![("content", Value::String(value_to_s(other)))],
            ))),
        }
    }

    // -- inline inflater ---------------------------------------------------

    fn inflate_inline(&mut self, node: &Value) -> Result<Value, String> {
        if md_parse::is_hash_value(node) {
            if let Value::Object(map) = node {
                if let Some(binding) = find_binding(self.inline_bindings, map) {
                    let result = self.apply_binding(binding, node, true)?;
                    return Ok(result.unwrap_or(Value::Null));
                }
            }
        }
        let content = if md_parse::is_hash_value(node) {
            flatten_inline_text(&Value::Array(vec![node.clone()]))
        } else {
            value_to_s(node)
        };
        Ok(mat_attrs(
            "Text",
            vec![("content", Value::String(content))],
        ))
    }

    fn inflate_capture_value(
        &mut self,
        value: &Value,
        inline: bool,
    ) -> Result<Value, String> {
        match value {
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.push(self.inflate_capture_value(item, inline)?);
                }
                Ok(Value::Array(out))
            }
            Value::Object(_) => {
                if inline {
                    self.inflate_inline(value)
                } else {
                    Ok(self.inflate_block(value)?.unwrap_or(Value::Null))
                }
            }
            other => Ok(other.clone()),
        }
    }

    fn apply_binding(
        &mut self,
        binding: &MdBinding,
        node: &Value,
        inline: bool,
    ) -> Result<Option<Value>, String> {
        let map = node.as_object();
        let mut attrs = binding.defaults.clone();
        for (attr, capture) in &binding.captures {
            if let Some(v) = map.and_then(|m| m.get(capture)) {
                let inflated = self.inflate_capture_value(v, inline)?;
                attrs.insert(attr.clone(), inflated);
            }
        }
        for (attr, capture) in &binding.raw {
            if let Some(v) = map.and_then(|m| m.get(capture)) {
                attrs.insert(attr.clone(), v.clone());
            } else {
                attrs.insert(attr.clone(), Value::Null);
            }
        }

        let hook_result: Option<Value> = match &binding.via {
            None => Some(Value::Object(attrs.clone())),
            Some(MdVia::Hook(name)) => {
                let scoped = binding.scoped;
                let value = self.call_hook(name, attrs.clone(), scoped)?;
                if value.is_null() {
                    None
                } else {
                    Some(value)
                }
            }
            Some(MdVia::Verb { verb, config }) => {
                let value = self.apply_verb(verb, config, attrs.clone(), &binding.defaults)?;
                Some(value)
            }
        };

        let value = match hook_result {
            None => return Ok(None),
            Some(v) => v,
        };
        match &binding.model {
            Some(model) => Ok(Some(self.materialize_model(model, value))),
            None => Ok(Some(value)),
        }
    }

    fn materialize_model(&self, model: &str, value: Value) -> Value {
        match value {
            Value::Object(map) => {
                if map.contains_key("model") {
                    Value::Object(map)
                } else {
                    materialize_md(model, &map)
                }
            }
            other => other,
        }
    }

    fn apply_verb(
        &mut self,
        verb: &str,
        config: &Value,
        attrs: Map<String, Value>,
        defaults: &Map<String, Value>,
    ) -> Result<Value, String> {
        match verb {
            "promote" => {
                let source: Map<String, Value> = match obj(config, "source")
                    .and_then(Value::as_str)
                {
                    Some(src) => attrs
                        .get(src)
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default(),
                    None => attrs.clone(),
                };
                let specs = obj(config, "attrs")
                    .and_then(Value::as_object)
                    .ok_or("promote: no attrs spec")?;
                let mut out = Map::new();
                for (attr, spec) in specs {
                    let (key, as_kind, strip, wrap, default) = match spec {
                        Value::String(k) => (k.clone(), None, false, false, None),
                        Value::Object(sm) => {
                            let key = sm
                                .get("key")
                                .and_then(Value::as_str)
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| attr.clone());
                            let as_kind = sm
                                .get("as")
                                .and_then(Value::as_str)
                                .map(|s| s.to_string());
                            let strip = sm
                                .get("strip")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let wrap = sm
                                .get("wrap")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            let default = sm.get("default").cloned();
                            (key, as_kind, strip, wrap, default)
                        }
                        _ => return Err("promote: invalid spec".to_string()),
                    };
                    let raw = source.get(&key).cloned().unwrap_or(Value::Null);
                    let mut converted = match as_kind.as_deref() {
                        None | Some("copy") => raw.clone(),
                        Some("string") => Value::String(value_to_s(&raw)),
                        Some("string_or_nil") => {
                            if raw.is_null() {
                                Value::Null
                            } else {
                                Value::String(value_to_s(&raw))
                            }
                        }
                        Some("joined") => match &raw {
                            Value::Array(items) => Value::String(
                                items.iter().map(value_to_s).collect::<Vec<_>>().join(""),
                            ),
                            other => Value::String(value_to_s(other)),
                        },
                        Some(other) => {
                            return Err(format!("promote: unknown converter {other}"));
                        }
                    };
                    if strip {
                        if let Value::String(text) = &converted {
                            converted = Value::String(ruby_strip(text));
                        }
                    }
                    if wrap {
                        converted = if truthy(&raw) {
                            Value::Array(vec![converted])
                        } else {
                            default.unwrap_or_else(|| Value::Array(Vec::new()))
                        };
                    }
                    out.insert(attr.clone(), converted);
                }
                let mut merged = defaults.clone();
                for (k, v) in out {
                    merged.insert(k, v);
                }
                Ok(Value::Object(merged))
            }
            "string" => {
                let capture = obj(config, "capture")
                    .and_then(Value::as_str)
                    .ok_or("string verb: no capture")?;
                let raw = attrs.get(capture).cloned().unwrap_or(Value::Null);
                Ok(Value::String(value_to_s(&raw)))
            }
            "unwrap" => {
                let key = obj(config, "key")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string())
                    .or_else(|| {
                        if attrs.len() == 1 {
                            attrs.keys().next().cloned()
                        } else {
                            None
                        }
                    })
                    .ok_or("unwrap: no key")?;
                Ok(attrs.get(&key).cloned().unwrap_or(Value::Null))
            }
            "flatten" => {
                let key = obj(config, "key")
                    .and_then(Value::as_str)
                    .map(|s| s.to_string())
                    .or_else(|| {
                        if attrs.len() == 1 {
                            attrs.keys().next().cloned()
                        } else {
                            None
                        }
                    })
                    .ok_or("flatten: no key")?;
                let child = attrs.get(&key).cloned().unwrap_or(Value::Null);
                if let Value::Object(map) = child {
                    let mut merged = defaults.clone();
                    for (k, v) in map {
                        merged.insert(k, v);
                    }
                    Ok(Value::Object(merged))
                } else {
                    Err(format!("flatten: capture {key} is not a mapping"))
                }
            }
            other => Err(format!("unknown binding verb {other}")),
        }
    }

    // -- inline models -----------------------------------------------------

    fn parse_inline_nodes(&mut self, line: &str) -> Result<Vec<Value>, String> {
        let tree = md_parse::parse_inline_plain(line)?;
        match tree {
            Value::Array(items) => Ok(items),
            other => Ok(vec![other]),
        }
    }

    fn inline_model(&mut self, node: &Value) -> Result<Value, String> {
        self.inflate_inline(node)
    }

    fn inline_models(&mut self, paragraph: &Value) -> Result<Vec<Value>, String> {
        let lines: Vec<Value> = if md_parse::is_hash_value(paragraph) {
            let map = paragraph.as_object().unwrap();
            vec![map.get("ln").cloned().unwrap_or(Value::Null)]
        } else {
            match paragraph {
                Value::Array(items) => items
                    .iter()
                    .map(|l| {
                        if md_parse::is_hash_value(l) {
                            l.as_object()
                                .unwrap()
                                .get("ln")
                                .cloned()
                                .unwrap_or(Value::Null)
                        } else {
                            l.clone()
                        }
                    })
                    .collect(),
                Value::Null => Vec::new(),
                other => vec![other.clone()],
            }
        };
        let lines: Vec<Value> = lines.into_iter().filter(|v| !v.is_null()).collect();
        let mut out: Vec<Value> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            let line_str = value_to_s(line);
            let nodes = self.parse_inline_nodes(&line_str)?;
            let mut models: Vec<Value> = Vec::new();
            for node in &nodes {
                let m = self.inline_model(node)?;
                match m {
                    Value::Array(items) => models.extend(items),
                    other => models.push(other),
                }
            }
            if index == 0 {
                out.extend(models);
            } else {
                out.push(mat_attrs(
                    "Text",
                    vec![("content", Value::String("\n".to_string()))],
                ));
                out.extend(models);
            }
        }
        Ok(out)
    }

    // -- hooks -------------------------------------------------------------

    fn call_hook(
        &mut self,
        name: &str,
        attrs: Map<String, Value>,
        _scoped: bool,
    ) -> Result<Value, String> {
        match name {
            "heading" => self.hook_heading(&attrs),
            "code_block" => self.hook_code_block(&attrs),
            "block_quote" => self.hook_block_quote(&attrs),
            "paragraph" => self.hook_paragraph(&attrs),
            "list" => self.hook_list(&attrs),
            "definition_list" => self.hook_definition_list(&attrs),
            "table" => self.hook_table(&attrs),
            "footnote" => self.hook_footnote(&attrs),
            "extension" => self.hook_extension(&attrs),
            "triple_extension" => self.hook_triple_extension(&attrs),
            "math" => self.hook_math(&attrs),
            "ald_definition" => self.hook_ald_definition(&attrs),
            "ial_reference" => self.hook_ial_reference(&attrs),
            "strong" => self.hook_strong(&attrs),
            "emphasis" => self.hook_emphasis(&attrs),
            "link" => self.hook_link(&attrs),
            "image" => self.hook_image(&attrs),
            "citation" => self.hook_citation(&attrs),
            other => Err(format!("unknown markdown hook {other:?}")),
        }
    }

    fn hook_heading(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let heading_s = value_to_s(attrs.get("heading").unwrap_or(&Value::Null));
        let level = heading_level(&heading_s);
        let text = if attrs.contains_key("text") {
            ruby_strip(&extract_text(attrs.get("text").unwrap()))
        } else {
            String::new()
        };
        let mut out = Map::new();
        out.insert("level".to_string(), Value::Number(level.into()));
        out.insert("text".to_string(), Value::String(text));
        for (k, v) in ial_attrs(attrs) {
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }

    fn hook_code_block(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let mut out = Map::new();
        if attrs.contains_key("info") {
            let lang = ruby_strip(&value_to_s(attrs.get("info").unwrap()));
            out.insert("language".to_string(), Value::String(lang));
        }
        let code = extract_code(attrs.get("code_block").unwrap_or(&Value::Null));
        out.insert("code".to_string(), Value::String(code));
        for (k, v) in ial_attrs(attrs) {
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }

    fn hook_block_quote(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let content = attrs.get("block_quote").cloned().unwrap_or(Value::Null);
        let nodes: Vec<Value> = match content {
            Value::Array(items) => items,
            other => vec![other],
        };
        let mut texts: Vec<String> = Vec::new();
        for node in &nodes {
            if let Some(child) = self.transform_block_element(node)? {
                let model_name = child.get("model").and_then(Value::as_str);
                match model_name {
                    Some(model) if wire::has_attr("md", model, "text") => {
                        let text_val = child.get("text").cloned().unwrap_or(Value::Null);
                        texts.push(if text_val.is_null() {
                            String::new()
                        } else {
                            value_to_s(&text_val)
                        });
                    }
                    Some(_) => {
                        let serialized = crate::md_serializer::serialize_md_model(&child)?;
                        texts.push(serialized);
                    }
                    None => texts.push(value_to_s(&child)),
                }
            }
        }
        let mut out = Map::new();
        out.insert("content".to_string(), Value::String(texts.join("\n\n")));
        for (k, v) in ial_attrs(attrs) {
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }

    fn hook_paragraph(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let p = attrs.get("p").cloned().unwrap_or(Value::Null);
        let text = extract_text_from_p(&p);
        let children = self.inline_models(&p)?;
        let mut out = Map::new();
        out.insert("text".to_string(), Value::String(text));
        out.insert("children".to_string(), Value::Array(children));
        for (k, v) in ial_attrs(attrs) {
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }

    fn list_attributes(&mut self, items: &Value, ordered: bool) -> Result<Map<String, Value>, String> {
        let items_list: Vec<Value> = match items {
            Value::Array(a) => a.clone(),
            other => vec![other.clone()],
        };
        let mut mapped = Vec::new();
        for node in &items_list {
            let item_node = match node {
                Value::Object(map) => map.get("li").cloned().unwrap_or(Value::Null),
                other => other.clone(),
            };
            mapped.push(self.list_item(&item_node)?);
        }
        let mut out = Map::new();
        out.insert("ordered".to_string(), Value::Bool(ordered));
        out.insert("items".to_string(), Value::Array(mapped));
        Ok(out)
    }

    fn list_item(&mut self, item_node: &Value) -> Result<Value, String> {
        let nodes: Vec<Value> = match item_node {
            Value::Array(items) => items.clone(),
            other => vec![other.clone()],
        };
        let mut text_parts: Vec<String> = Vec::new();
        let mut children: Vec<Value> = Vec::new();
        let mut sublist: Option<Value> = None;
        for node in &nodes {
            if md_parse::is_hash_value(node) {
                let map = node.as_object().unwrap();
                if let Some(p) = map.get("p") {
                    text_parts.push(extract_text_from_p(p));
                    children.extend(self.inline_models(p)?);
                } else if let Some(ul) = map.get("ul") {
                    let attrs = self.list_attributes(ul, false)?;
                    sublist = Some(materialize_md("List", &attrs));
                } else if let Some(ol) = map.get("ol") {
                    let attrs = self.list_attributes(ol, true)?;
                    sublist = Some(materialize_md("List", &attrs));
                }
            } else {
                text_parts.push(value_to_s(node));
            }
        }
        let text = ruby_strip(&text_parts.join(" "));
        let mut item = mat_attrs(
            "ListItem",
            vec![
                ("text", Value::String(text)),
                ("children", Value::Array(children)),
            ],
        );
        if let Some(sub) = sublist {
            if let Some(map) = item.as_object_mut() {
                map.insert("sublist".to_string(), sub);
            }
        }
        Ok(item)
    }

    fn hook_list(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let ordered = attrs.contains_key("ol");
        let items = attrs
            .get(if ordered { "ol" } else { "ul" })
            .cloned()
            .unwrap_or(Value::Null);
        let map = self.list_attributes(&items, ordered)?;
        Ok(Value::Object(map))
    }

    fn hook_definition_list(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let mut entries: Vec<(String, Vec<Value>)> = Vec::new();
        for node in ruby_array(attrs.get("dl")) {
            let map = match &node {
                Value::Object(m) => m,
                _ => continue,
            };
            if let Some(def_term) = map.get("def_term") {
                entries.push((
                    ruby_strip(&extract_text(def_term)),
                    Vec::new(),
                ));
            } else if let Some(def_content) = map.get("def_content") {
                if let Some(last) = entries.last_mut() {
                    last.1.push(mat_attrs(
                        "DefinitionItem",
                        vec![(
                            "content",
                            Value::String(ruby_strip(&extract_text(def_content))),
                        )],
                    ));
                }
            }
        }
        let items: Vec<Value> = entries
            .into_iter()
            .map(|(text, definitions)| {
                mat_attrs(
                    "DefinitionTerm",
                    vec![
                        ("text", Value::String(text)),
                        ("definitions", Value::Array(definitions)),
                    ],
                )
            })
            .collect();
        let mut out = Map::new();
        out.insert("items".to_string(), Value::Array(items));
        Ok(Value::Object(out))
    }

    fn hook_table(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let body = attrs.get("table_body").cloned().unwrap_or(Value::Null);
        let rows: Vec<Value> = ruby_array(Some(&body))
            .iter()
            .map(|node| {
                let row = obj(node, "table_body_row").and_then(|r| obj(r, "row"));
                let cells = extract_row_cells(row);
                Value::String(cells.join(" | "))
            })
            .collect();
        let header_row = attrs
            .get("table_header")
            .and_then(|h| obj(h, "row"));
        let headers: Vec<Value> = extract_row_cells(header_row)
            .into_iter()
            .map(Value::String)
            .collect();
        let mut out = Map::new();
        out.insert("headers".to_string(), Value::Array(headers));
        out.insert("rows".to_string(), Value::Array(rows));
        Ok(Value::Object(out))
    }

    fn hook_footnote(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let mut lines: Vec<Value> = vec![attrs.get("fn_content").cloned().unwrap_or(Value::Null)];
        if let Some(cont) = attrs.get("fn_content_continued") {
            if truthy(cont) {
                lines.extend(ruby_array(Some(cont)));
            }
        }
        let content = lines
            .iter()
            .map(|line| extract_text(line))
            .collect::<Vec<_>>()
            .join("\n");
        let mut out = Map::new();
        out.insert(
            "id".to_string(),
            Value::String(value_to_s(attrs.get("fn_id").unwrap_or(&Value::Null))),
        );
        out.insert("content".to_string(), Value::String(ruby_strip(&content)));
        Ok(Value::Object(out))
    }

    fn hook_extension(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let node = match attrs.get("extension") {
            Some(v) if truthy(v) => v.clone(),
            _ => Value::Object(attrs.clone()),
        };
        let opts = obj(&node, "ext_options");
        let empty = match opts {
            None | Some(Value::Null) => true,
            Some(Value::Array(a)) => a.is_empty(),
            _ => false,
        };
        let options: Value = if empty {
            Value::Object(Map::new())
        } else {
            let pairs = parse_extension_options(&value_to_s(opts.unwrap()));
            let mut map = Map::new();
            for (k, v) in pairs {
                map.insert(k, Value::String(v));
            }
            Value::Object(map)
        };
        let mut out = Map::new();
        out.insert(
            "name".to_string(),
            Value::String(value_to_s(obj(&node, "ext_name").unwrap_or(&Value::Null))),
        );
        out.insert("options".to_string(), options);
        if let Some(body) = obj(&node, "ext_body") {
            if !body.is_null() {
                out.insert("content".to_string(), Value::String(value_to_s(body)));
            }
        }
        Ok(Value::Object(out))
    }

    fn hook_triple_extension(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let node = match attrs.get("triple_extension") {
            Some(v) if truthy(v) => v.clone(),
            _ => Value::Object(attrs.clone()),
        };
        let mut out = Map::new();
        out.insert(
            "name".to_string(),
            Value::String(value_to_s(obj(&node, "ext_name").unwrap_or(&Value::Null))),
        );
        if let Some(ial) = obj(&node, "ext_ial") {
            if !ial.is_null() {
                let parsed = parse_ial_content(&value_to_s(ial));
                if let Some(id) = parsed.id {
                    out.insert("id".to_string(), Value::String(id));
                }
                out.insert(
                    "classes".to_string(),
                    Value::Array(
                        parsed
                            .classes
                            .iter()
                            .map(|c| Value::String(c.clone()))
                            .collect(),
                    ),
                );
                out.insert(
                    "attributes".to_string(),
                    Value::Array(named_values(&parsed.attributes)),
                );
            }
        }
        if let Some(body) = obj(&node, "ext_body") {
            if !body.is_null() {
                out.insert("content".to_string(), Value::String(value_to_s(body)));
            }
        }
        Ok(Value::Object(out))
    }

    fn hook_math(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let mut out = Map::new();
        out.insert(
            "content".to_string(),
            Value::String(extract_text(attrs.get("math_content").unwrap_or(&Value::Null))),
        );
        out.insert("inline".to_string(), Value::Bool(false));
        Ok(Value::Object(out))
    }

    fn hook_ald_definition(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let name = value_to_s(attrs.get("ald_name").unwrap_or(&Value::Null));
        let ial = value_to_s(attrs.get("ial").unwrap_or(&Value::Null));
        let parsed = parse_ial_content(&ial);
        self.scope.define(&name, &parsed);
        Ok(Value::Null)
    }

    fn hook_ial_reference(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let ial = value_to_s(attrs.get("ial").unwrap_or(&Value::Null));
        Ok(self.scope.resolve(&ial))
    }

    fn hook_strong(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let text = flatten_inline_text(attrs.get("strong").unwrap_or(&Value::Null));
        let mut out = Map::new();
        out.insert("text".to_string(), Value::String(text));
        Ok(Value::Object(out))
    }

    fn hook_emphasis(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let text = flatten_inline_text(attrs.get("emph").unwrap_or(&Value::Null));
        let mut out = Map::new();
        out.insert("text".to_string(), Value::String(text));
        Ok(Value::Object(out))
    }

    fn hook_link(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let node = attrs.get("link").cloned().unwrap_or(Value::Null);
        if !md_parse::is_hash_value(&node) {
            let mut out = Map::new();
            out.insert("content".to_string(), Value::String(value_to_s(&node)));
            return Ok(Value::Object(out));
        }
        match &node {
            Value::Object(map) => Ok(mat_attrs(
                "Link",
                vec![
                    (
                        "text",
                        Value::String(value_to_s(
                            map.get("link_text").unwrap_or(&Value::Null),
                        )),
                    ),
                    (
                        "url",
                        Value::String(value_to_s(map.get("link_url").unwrap_or(&Value::Null))),
                    ),
                ],
            )),
            other => {
                let mut out = Map::new();
                out.insert("content".to_string(), Value::String(value_to_s(other)));
                Ok(Value::Object(out))
            }
        }
    }

    fn hook_citation(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let raw = value_to_s(attrs.get("citation").unwrap_or(&Value::Null));
        let parts = crate::citation::parse(&raw);
        let mut out = Map::new();
        out.insert(
            "keys".to_string(),
            Value::Array(parts.keys.into_iter().map(Value::String).collect()),
        );
        if let Some(locator) = parts.locator {
            out.insert("locator".to_string(), Value::String(locator));
        }
        if let Some(prefix) = parts.prefix {
            out.insert("prefix".to_string(), Value::String(prefix));
        }
        if let Some(suffix) = parts.suffix {
            out.insert("suffix".to_string(), Value::String(suffix));
        }
        Ok(Value::Object(out))
    }

    fn hook_image(&mut self, attrs: &Map<String, Value>) -> Result<Value, String> {
        let node = attrs.get("image").cloned().unwrap_or(Value::Null);
        if !md_parse::is_hash_value(&node) {
            let mut out = Map::new();
            out.insert("content".to_string(), Value::String(value_to_s(&node)));
            return Ok(Value::Object(out));
        }
        match &node {
            Value::Object(map) => Ok(mat_attrs(
                "Image",
                vec![
                    (
                        "alt",
                        Value::String(value_to_s(
                            map.get("link_text").unwrap_or(&Value::Null),
                        )),
                    ),
                    (
                        "src",
                        Value::String(value_to_s(map.get("link_url").unwrap_or(&Value::Null))),
                    ),
                ],
            )),
            other => {
                let mut out = Map::new();
                out.insert("content".to_string(), Value::String(value_to_s(other)));
                Ok(Value::Object(out))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Document pipeline
// ---------------------------------------------------------------------------

fn transform_document(plain: &Value) -> Result<Value, String> {
    let mut ctx = MdCtx::new();
    let elements: Vec<Value> = match plain {
        Value::Array(items) => items.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    };
    let mut blocks = Vec::new();
    for element in &elements {
        if let Some(block) = ctx.transform_block_element(element)? {
            blocks.push(block);
        }
    }
    let mut attrs = Map::new();
    attrs.insert("blocks".to_string(), Value::Array(blocks));
    Ok(materialize_md("Document", &attrs))
}

/// Parse Markdown input into the format-model wire JSON (the Rust
/// counterpart of Ruby `Ceradoc::Markdown.parse(input).to_json`).
pub(crate) fn parse_markdown_model(input: &str) -> Result<Value, String> {
    let (frontmatter, body) = crate::split_frontmatter(input);
    let plain = md_parse::parse_entry_plain("document", &body)?;
    let mut doc = transform_document(&plain)?;
    if let Some(fm) = frontmatter {
        if !fm.is_empty() {
            if let Some(map) = doc.as_object_mut() {
                map.insert("frontmatter".to_string(), Value::String(fm));
            }
        }
    }
    Ok(doc)
}
