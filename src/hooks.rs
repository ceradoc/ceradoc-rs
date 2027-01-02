//! Native Rust implementations of the named semantic hooks the sealed
//! bindings tables reference (`via:` strings and `then:` hooks).
//!
//! The hooks mirror the Ruby hook modules (`AsciiDoc::Bindings::Hooks`,
//! `AsciiDoc::Bindings::StructureHooks`, `Markdown::Bindings::Hooks`)
//! over the inflated JSON tree: every capture arrives already
//! transformed and materialized, nested model nodes are JSON objects
//! carrying their `model` discriminator, and every hook returns either
//! an attributes map (materialized into the rule's model by the caller)
//! or a fully constructed model node.

use serde_json::{Map, Value};

use crate::wire;

pub(crate) type HookResult = Result<Value, crate::Error>;

/// Context a hook needs beyond its capture attributes: the format layer
/// and the loaded engine (or, for the free-function path, the sealed
/// artifact text) for recursive entry parses (table-cell inline parsing).
pub(crate) struct HookEnv<'a> {
    pub layer: &'static str,
    pub artifact_json: Option<&'a str>,
    pub engine: Option<&'a crate::Engine>,
}

impl HookEnv<'_> {
    /// Parse + inflate `input` from the artifact's `entry` — the recursive
    /// path a hook needs for a nested layer (a table cell's or a paragraph's
    /// inline run).
    pub(crate) fn parse_entry(&self, entry: &str, input: &str) -> Result<Value, String> {
        if let Some(engine) = self.engine {
            let raw = engine
                .parse_shape(entry, input)
                .map_err(|e| e.to_string())?;
            return engine.inflate(&raw).map_err(|e| e.to_string());
        }
        let artifact = self
            .artifact_json
            .ok_or_else(|| "hook needs artifact context".to_string())?;
        crate::parse_entry_inflated(artifact, entry, input).map_err(|e| e.to_string())
    }
}

/// Whether this hook name belongs to the AsciiDoc layer.
pub(crate) fn is_asciidoc_hook(name: &str) -> bool {
    matches!(
        name,
        "header_id"
            | "paragraph"
            | "list_item"
            | "dlist_term"
            | "definition_list_item"
            | "definition_list"
            | "formatting"
            | "script"
            | "inline_image"
            | "typographic_quote"
            | "block"
            | "admonition"
            | "block_image"
            | "table_cell"
            | "table"
            | "title"
            | "section"
            | "bibliography"
            | "document"
            | "comment_line"
            | "attribute_list"
            | "citation"
    )
}

/// Whether this hook name belongs to the Markdown layer.
pub(crate) fn is_markdown_hook(name: &str) -> bool {
    matches!(
        name,
        "heading"
            | "code_block"
            | "block_quote"
            | "paragraph"
            | "list"
            | "definition_list"
            | "table"
            | "footnote"
            | "extension"
            | "math"
            | "ald_definition"
            | "ial_reference"
            | "strong"
            | "emphasis"
            | "link"
            | "image"
            | "citation"
    )
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

pub(crate) fn model_name(value: &Value) -> Option<&str> {
    value.as_object()?.get("model")?.as_str()
}

pub(crate) fn is_model(value: &Value) -> bool {
    model_name(value).is_some()
}

pub(crate) fn is_model_named(value: &Value, name: &str) -> bool {
    model_name(value) == Some(name)
}

// The wire keys the format layers name their model classes by: `model` on
// the AsciiDoc, Markdown and Selagraph wires, `type` on the LaTeX and
// CoreModel wires.
const WIRE_KEYS: [&str; 2] = ["model", "type"];

/// The name a materialized node declares itself with, on either wire key.
pub(crate) fn node_name(value: &Value) -> Option<&str> {
    let map = value.as_object()?;
    WIRE_KEYS
        .iter()
        .filter_map(|key| map.get(*key))
        .find_map(Value::as_str)
}

/// Whether the value is a materialized model node (of either wire shape).
pub(crate) fn is_node(value: &Value) -> bool {
    node_name(value).is_some()
}

/// Whether the value is a materialized node naming `name`.
pub(crate) fn is_node_named(value: &Value, name: &str) -> bool {
    node_name(value) == Some(name)
}

/// The items of a captured repetition: a repeated capture arrives as an
/// array, an optional single capture as itself (or nil).
pub(crate) fn capture_items(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(list) => list.iter().collect(),
        Value::Null => Vec::new(),
        other => vec![other],
    }
}

/// The text of a capture, the way the format builders read one: a terminal
/// is itself, a raw capture map concatenates its values, and a
/// materialized text node contributes the text it carries (`content` on the
/// LaTeX wire, `text` on the Selagraph wire).
pub(crate) fn capture_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(list) => list.iter().map(capture_text).collect::<Vec<_>>().join(""),
        Value::Object(map) => {
            if is_node(value) {
                return map
                    .get("content")
                    .or_else(|| map.get("text"))
                    .map(capture_text)
                    .unwrap_or_default();
            }
            map.values()
                .map(capture_text)
                .collect::<Vec<_>>()
                .join("")
        }
        other => ruby_to_s(other),
    }
}

pub(crate) fn truthy(value: &Value) -> bool {
    !matches!(value, Value::Null | Value::Bool(false))
}

pub(crate) fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object()?.get(key)
}

pub(crate) fn field_clone(value: &Value, key: &str) -> Value {
    field(value, key).cloned().unwrap_or(Value::Null)
}

fn raw_hash(value: &Value) -> Option<&Map<String, Value>> {
    let map = value.as_object()?;
    if map.contains_key("model") {
        None
    } else {
        Some(map)
    }
}

/// Ruby `String#strip` (ASCII whitespace plus NUL).
pub(crate) fn ruby_strip(text: &str) -> String {
    text.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
        .to_string()
}

pub(crate) fn ruby_lstrip(text: &str) -> String {
    text.trim_start_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
        .to_string()
}

pub(crate) fn ruby_to_i(text: &str) -> i64 {
    let trimmed = text.trim_start();
    let mut chars = trimmed.chars().peekable();
    let mut sign = 1i64;
    if let Some(&c) = chars.peek() {
        if c == '-' {
            sign = -1;
            chars.next();
        } else if c == '+' {
            chars.next();
        }
    }
    let mut digits = String::new();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            digits.push(c);
            chars.next();
        } else {
            break;
        }
    }
    digits.parse::<i64>().map(|n| n * sign).unwrap_or(0)
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit())
}

fn starts_with_digits_before(text: &str, suffix: char) -> bool {
    let mut count = 0usize;
    for c in text.chars() {
        if c.is_ascii_digit() {
            count += 1;
        } else {
            return count > 0 && c == suffix;
        }
    }
    false
}

/// Ruby `Object#to_s` for the value shapes hooks touch.
pub(crate) fn ruby_to_s(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(true) => "true".to_string(),
        Value::Bool(false) => "false".to_string(),
        Value::Number(number) => number.to_string(),
        Value::Array(items) => items.iter().map(ruby_to_s).collect::<Vec<_>>().join(""),
        Value::Object(map) => {
            if let Some(model) = map.get("model").and_then(Value::as_str) {
                match model {
                    "TextElement" => text_element_to_s(value),
                    "Title" => title_to_s(value),
                    _ => model_default_to_s(map),
                }
            } else {
                String::new()
            }
        }
    }
}

fn model_default_to_s(map: &Map<String, Value>) -> String {
    if let Some(content) = map.get("content") {
        ruby_to_s(content)
    } else if let Some(text) = map.get("text") {
        ruby_to_s(text)
    } else {
        String::new()
    }
}

fn text_element_to_s(value: &Value) -> String {
    match field(value, "content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items.iter().map(element_to_s).collect::<Vec<_>>().join(""),
        Some(other) if is_model(other) => element_to_s(other),
        _ => String::new(),
    }
}

fn element_to_s(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Array(items) => items.iter().map(element_to_s).collect::<Vec<_>>().join(""),
        Value::Object(map) if map.contains_key("model") => {
            if model_name(value) == Some("TextElement") {
                text_element_to_s(value)
            } else {
                model_default_to_s(map)
            }
        }
        other => ruby_to_s(other),
    }
}

fn title_to_s(value: &Value) -> String {
    match field(value, "content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items.iter().map(ruby_to_s).collect::<Vec<_>>().join(""),
        Some(Value::Null) | None => String::new(),
        Some(other) => ruby_to_s(other),
    }
}

fn mat(layer: &str, model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    wire::materialize(layer, model, &map)
}

fn mat_map(layer: &str, model: &str, map: &Map<String, Value>) -> Value {
    wire::materialize(layer, model, map)
}

fn text_element(layer: &str, content: Value) -> Value {
    mat(layer, "TextElement", vec![("content", content)])
}

// ---------------------------------------------------------------------------
// Attribute lists
// ---------------------------------------------------------------------------

fn make_positional_attr(value: Value) -> Value {
    mat("adoc", "AttributeListAttribute", vec![("value", value)])
}

fn make_named_attr(name: Value, value: Value) -> Value {
    mat(
        "adoc",
        "NamedAttribute",
        vec![("name", name), ("value", value)],
    )
}

fn add_named(list_named: &mut Vec<Value>, name: Value, value: Value) {
    let array = match value {
        Value::Array(_) => value,
        other => Value::Array(vec![other]),
    };
    list_named.push(make_named_attr(name, array));
}

fn empty_attrlist() -> Value {
    mat("adoc", "AttributeList", vec![])
}

fn coerce_attrlist(value: Option<&Value>) -> Value {
    let Some(value) = value else {
        return Value::Null;
    };
    match value {
        Value::Null => Value::Null,
        Value::Object(_) if is_model_named(value, "AttributeList") => value.clone(),
        Value::Array(items) => {
            let mut lists = Vec::new();
            for entry in items {
                if is_model_named(entry, "AttributeList") {
                    lists.push(entry.clone());
                } else if let Some(map) = raw_hash(entry) {
                    if let Some(inner) = map.get("attribute_list") {
                        if !inner.is_null() {
                            lists.push(inner.clone());
                        }
                    }
                }
            }
            if lists.is_empty() {
                Value::Null
            } else if lists.len() == 1 {
                lists.remove(0)
            } else {
                merge_attrlists(&lists)
            }
        }
        other => other.clone(),
    }
}

fn merge_attrlists(lists: &[Value]) -> Value {
    let mut positional = Vec::new();
    let mut named = Vec::new();
    for list in lists {
        if !is_model_named(list, "AttributeList") {
            continue;
        }
        if let Some(Value::Array(items)) = field(list, "positional") {
            for item in items {
                positional.push(make_positional_attr(field_clone(item, "value")));
            }
        }
        if let Some(Value::Array(items)) = field(list, "named") {
            for item in items {
                add_named(
                    &mut named,
                    field_clone(item, "name"),
                    field_clone(item, "value"),
                );
            }
        }
    }
    let mut map = Map::new();
    if !positional.is_empty() {
        map.insert("positional".to_string(), Value::Array(positional));
    }
    if !named.is_empty() {
        map.insert("named".to_string(), Value::Array(named));
    }
    mat_map("adoc", "AttributeList", &map)
}

// ---------------------------------------------------------------------------
// AsciiDoc helpers: lines → TextElements, definition-list trees, tables
// ---------------------------------------------------------------------------

fn lines_to_text_elements(lines: Option<&Value>) -> Vec<Value> {
    let normalized: Vec<Value> = match lines {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(other @ Value::Object(_)) => vec![other.clone()],
        Some(other) => vec![other.clone()],
    };
    normalized
        .into_iter()
        .map(|line| {
            let Some(map) = raw_hash(&line) else {
                return line;
            };
            let Some(text_content) = map.get("text") else {
                return line;
            };
            let text_content = text_content.clone();
            let text_array: Vec<Value> = match text_content {
                Value::Array(items) => items,
                other @ Value::Object(_) => vec![other],
                Value::String(text) => {
                    vec![map_with("text", Value::String(text))]
                }
                other => vec![map_with("text", Value::String(ruby_to_s(&other)))],
            };
            let mut transformed: Vec<Value> = text_array
                .into_iter()
                .map(|item| {
                    if let Some(raw) = raw_hash(&item) {
                        if let Some(text) = raw.get("text") {
                            return materialize_text_content("adoc", text.clone());
                        }
                    }
                    item
                })
                .collect();
            // A `+` (or backslash) hard line break at the end of a list
            // body line is captured beside `text`/`line_break` rather than
            // inside the inline text run (the paragraph rule parses the
            // break as an inline element). Materialize it as the same
            // `Inline::HardLineBreak` inline node so the CoreModel keeps
            // the break (ceradoc/ceradoc-rs#76). The inline node already
            // serializes its own trailing newline, so the line's
            // `line_break` is empty — otherwise the format-model serializer
            // would emit a blank line after the `+` and end the list item.
            let hard_break = field(&line, "hard_line_break").is_some_and(|v| !v.is_null());
            let line_break = if hard_break {
                transformed.push(mat("adoc", "Inline::HardLineBreak", vec![]));
                Value::String(String::new())
            } else {
                field_clone(&line, "line_break")
            };
            mat(
                "adoc",
                "TextElement",
                vec![
                    ("content", Value::Array(transformed)),
                    ("line_break", line_break),
                ],
            )
        })
        .collect()
}

fn map_with(key: &str, value: Value) -> Value {
    let mut map = Map::new();
    map.insert(key.to_string(), value);
    Value::Object(map)
}

/// `text` binding: TextElement(content: capture) — a scalar content is
/// wrapped into the collection by the materializer.
fn materialize_text_content(layer: &str, content: Value) -> Value {
    text_element(layer, content)
}

fn flatten_term_text(text: Option<&Value>) -> String {
    match text {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(value) if is_model_named(value, "TextElement") => text_element_to_s(value),
        Some(Value::Array(items)) => items
            .iter()
            .map(|part| match part {
                Value::String(text) => text.clone(),
                other => ruby_to_s(other),
            })
            .collect::<Vec<_>>()
            .join(""),
        Some(other) => ruby_to_s(other),
    }
}

fn dlist_depth(delimiter: &str) -> i64 {
    if delimiter == ";;" || delimiter.is_empty() {
        return 1;
    }
    let colons = delimiter.matches(':').count() as i64;
    (colons - 1).max(1)
}

fn item_is_term_only(item: &Value) -> bool {
    let contents_present =
        matches!(field(item, "contents"), Some(Value::Array(a)) if !a.is_empty());
    if contents_present {
        return false;
    }
    let attached_present =
        matches!(field(item, "attached"), Some(Value::Array(a)) if !a.is_empty());
    if attached_present {
        return false;
    }
    if let Some(Value::Array(nested)) = field(item, "nested") {
        if nested.iter().any(|n| {
            is_model_named(n, "List::Definition")
                && field(n, "items")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty())
        }) {
            return false;
        }
    }
    true
}

fn merge_terms_into(last: &mut Value, current: &Value) {
    let Some(map) = last.as_object_mut() else {
        return;
    };
    // terms.concat(current.terms)
    let mut terms = match map.get("terms") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    if let Some(Value::Array(items)) = field(current, "terms") {
        terms.extend(items.iter().cloned());
    }
    map.insert("terms".to_string(), Value::Array(terms));
    // contents.concat(current.contents.to_a)
    let mut contents = match map.get("contents") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    if let Some(Value::Array(items)) = field(current, "contents") {
        contents.extend(items.iter().cloned());
    }
    map.insert("contents".to_string(), Value::Array(contents));
    // attached.concat(current.attached.to_a)
    let mut attached = match map.get("attached") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    if let Some(Value::Array(items)) = field(current, "attached") {
        attached.extend(items.iter().cloned());
    }
    map.insert("attached".to_string(), Value::Array(attached));
}

fn prune_empty_nested(list: &mut Value) {
    let Some(map) = list.as_object_mut() else {
        return;
    };
    let Some(Value::Array(items)) = map.get_mut("items") else {
        return;
    };
    for item in items.iter_mut() {
        if let Some(item_map) = item.as_object_mut() {
            if let Some(Value::Array(nested)) = item_map.get_mut("nested") {
                nested.retain(|n| {
                    is_model_named(n, "List::Definition")
                        && field(n, "items")
                            .and_then(Value::as_array)
                            .is_some_and(|a| !a.is_empty())
                });
                for inner in nested.iter_mut() {
                    prune_empty_nested(inner);
                }
            }
        }
    }
}

fn build_dlist_tree(items: &[Value]) -> Value {
    let mut root_items: Vec<Value> = Vec::new();
    let _ = &mut root_items;
    // Stack of (list Value reference path); implemented via an arena of
    // mutable JSON values addressed by a path of item indices.
    // The tree structure is built with an explicit stack of (path, depth)
    // where a path is a Vec of item indices from the root list.
    let mut root = mat(
        "adoc",
        "List::Definition",
        vec![("items", Value::Array(Vec::new()))],
    );
    let mut stack: Vec<(Vec<usize>, i64)> = vec![(Vec::new(), 0)];

    fn get_list_mut<'a>(root: &'a mut Value, path: &[usize]) -> &'a mut Value {
        if path.is_empty() {
            return root;
        }
        let mut current = root;
        for &index in path {
            let Some(items) = current
                .as_object_mut()
                .and_then(|m| m.get_mut("items"))
                .and_then(Value::as_array_mut)
            else {
                unreachable!("dlist path");
            };
            current = &mut items[index];
            current = current
                .as_object_mut()
                .and_then(|m| m.get_mut("nested"))
                .and_then(Value::as_array_mut)
                .and_then(|nested| nested.last_mut())
                .expect("nested definition list");
        }
        current
    }

    for item in items {
        let mut current_item = item.clone();
        let delimiter = field(&current_item, "delimiter")
            .map(ruby_to_s)
            .unwrap_or_default();
        let depth = dlist_depth(&delimiter);
        while stack.last().is_some_and(|(_, d)| *d >= depth) {
            stack.pop();
        }
        let (parent_path, _) = stack.last().expect("root on stack").clone();
        let parent = get_list_mut(&mut root, &parent_path);
        let items_so_far = parent
            .as_object()
            .and_then(|m| m.get("items"))
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let merge = if items_so_far > 0 {
            let last_item = parent
                .as_object()
                .and_then(|m| m.get("items"))
                .and_then(Value::as_array)
                .and_then(|a| a.get(items_so_far - 1))
                .cloned()
                .unwrap_or(Value::Null);
            let last_delim = field(&last_item, "delimiter")
                .map(ruby_to_s)
                .unwrap_or_default();
            last_delim == delimiter && item_is_term_only(&last_item)
        } else {
            false
        };
        if merge {
            let items_mut = parent
                .as_object_mut()
                .and_then(|m| m.get_mut("items"))
                .and_then(Value::as_array_mut)
                .expect("items");
            let last_item = items_mut.last_mut().expect("last");
            merge_terms_into(last_item, &current_item);
        } else {
            // item.nested << Model::List::Definition.new(items: [])
            let nested_definition = mat(
                "adoc",
                "List::Definition",
                vec![("items", Value::Array(Vec::new()))],
            );
            if let Some(map) = current_item.as_object_mut() {
                let nested = map
                    .entry("nested".to_string())
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Value::Array(list) = nested {
                    list.push(nested_definition);
                } else {
                    *nested = Value::Array(vec![nested_definition]);
                }
            }
            let items_mut = parent
                .as_object_mut()
                .and_then(|m| m.get_mut("items"))
                .and_then(Value::as_array_mut)
                .expect("items");
            let new_index = items_mut.len();
            items_mut.push(current_item);
            let mut child_path = parent_path.clone();
            child_path.push(new_index);
            stack.push((child_path, depth));
        }
    }
    prune_empty_nested(&mut root);
    root
}

// ---------------------------------------------------------------------------
// Table cell parsing / layout helpers
// ---------------------------------------------------------------------------

fn cell_content_to_string(content: &Value) -> String {
    match content {
        Value::Null => String::new(),
        Value::Array(items) => items.iter().map(ruby_to_s).collect::<Vec<_>>().join(""),
        other => ruby_to_s(other),
    }
}

fn unescape_cell_content(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && "|!,:;".contains(chars[i + 1]) {
            out.push(chars[i + 1]);
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn parse_format(format: &Value, opts: &mut Map<String, Value>) -> Option<String> {
    match format {
        Value::Object(map) if !map.contains_key("model") => parse_format_hash(map, opts),
        Value::String(text) => parse_format_string(text, opts),
        _ => None,
    }
}

fn parse_format_hash(format: &Map<String, Value>, opts: &mut Map<String, Value>) -> Option<String> {
    if let Some(colspan) = format.get("colspan") {
        if truthy(colspan) {
            let n = match colspan {
                Value::Number(number) => number.as_i64().unwrap_or(0),
                other => ruby_to_i(&ruby_to_s(other)),
            };
            opts.insert("colspan".to_string(), Value::Number(n.into()));
        }
    }
    if let Some(rowspan) = format.get("rowspan") {
        if truthy(rowspan) {
            let s = ruby_to_s(rowspan);
            let stripped = s.strip_prefix('.').unwrap_or(&s).to_string();
            if all_digits(&stripped) {
                let n = stripped.parse::<i64>().unwrap_or(0);
                opts.insert("rowspan".to_string(), Value::Number(n.into()));
            }
        }
    }
    if let Some(halign) = format.get("halign") {
        if truthy(halign) {
            opts.insert("halign".to_string(), Value::String(ruby_to_s(halign)));
        }
    }
    if let Some(valign) = format.get("valign") {
        if truthy(valign) {
            let s = ruby_to_s(valign);
            let stripped = s.strip_prefix('.').unwrap_or(&s).to_string();
            if matches!(stripped.as_str(), "<" | "^" | ">") {
                opts.insert("valign".to_string(), Value::String(stripped));
            }
        }
    }
    let style = match format.get("style") {
        Some(value) if truthy(value) => Some(ruby_to_s(value)),
        _ => None,
    };
    opts.insert(
        "style".to_string(),
        style.clone().map(Value::String).unwrap_or(Value::Null),
    );
    if format.get("repeat").is_some_and(truthy) {
        opts.insert("repeat".to_string(), Value::Bool(true));
    }
    style
}

fn parse_format_string(format: &str, opts: &mut Map<String, Value>) -> Option<String> {
    // The span prefix before `+` is `[colspan][.rowspan]`: `3.2+a`
    // carries both a colspan of 3 and a rowspan of 2, `.2+` carries only
    // the rowspan, and `16+a` carries only the colspan. Parsing the
    // prefix as a pair keeps a following rowspan from being mistaken for
    // the whole span spec.
    let span = format.split('+').next().unwrap_or(format);
    let mut parts = span.splitn(2, '.');
    let col = parts.next().unwrap_or("");
    if !col.is_empty() && col.chars().all(|c| c.is_ascii_digit()) {
        opts.insert("colspan".to_string(), Value::Number(ruby_to_i(col).into()));
    }
    if let Some(row) = parts.next() {
        let digits: String = row.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            opts.insert(
                "rowspan".to_string(),
                Value::Number(ruby_to_i(&digits).into()),
            );
        }
    }
    if let Some(ch) = format.chars().find(|c| matches!(c, '<' | '>' | '^')) {
        opts.insert("halign".to_string(), Value::String(ch.to_string()));
    }
    // /\.[.^<>]/ — valign is the character after a dot (anywhere in the string).
    let chars: Vec<char> = format.chars().collect();
    for pair in chars.windows(2) {
        if pair[0] == '.' && matches!(pair[1], '.' | '^' | '<' | '>') {
            opts.insert("valign".to_string(), Value::String(pair[1].to_string()));
            break;
        }
    }
    let style = format
        .chars()
        .find(|c| "dsemalhv".contains(*c))
        .map(|c| c.to_string());
    opts.insert(
        "style".to_string(),
        style.clone().map(Value::String).unwrap_or(Value::Null),
    );
    if format.contains('*') {
        opts.insert("repeat".to_string(), Value::Bool(true));
    }
    style
}

fn parse_inline_content(
    text: &str,
    style: Option<&str>,
    env: &HookEnv,
) -> Result<Vec<Value>, crate::Error> {
    let text = if style == Some("l") {
        text.to_string()
    } else {
        ruby_strip(text)
    };
    if text.is_empty() {
        return Ok(vec![text_element("adoc", Value::String(String::new()))]);
    }
    if style == Some("a") {
        return parse_block_content(&text, env);
    }
    if style == Some("l") {
        return Ok(vec![text_element("adoc", Value::String(text))]);
    }
    match parse_cell_inline_entry(env, &text) {
        Some(transformed) => Ok(vec![text_element("adoc", transformed)]),
        None => Ok(vec![text_element("adoc", Value::String(text))]),
    }
}

/// Parse a table cell's inline content. The single-line entry keeps the
/// existing format-model shape for every cell it accepts. A multiline cell
/// switches to the multiline entry only when that parse actually forms an
/// inline span crossing a line break (or a hard line break), so ordinary
/// multiline cells keep their previous raw-text model (#839).
fn parse_cell_inline_entry(env: &HookEnv, text: &str) -> Option<Value> {
    if let Ok(transformed) = env.parse_entry("text_any", text) {
        return Some(match transformed {
            Value::Array(_) => transformed,
            other => Value::Array(vec![other]),
        });
    }
    if let Ok(transformed) = env.parse_entry("text_multiline", text) {
        if has_cross_line_inline(&transformed) {
            return Some(match transformed {
                Value::Array(_) => transformed,
                other => Value::Array(vec![other]),
            });
        }
    }
    None
}

fn has_cross_line_inline(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(has_cross_line_inline),
        Value::Object(map) => {
            if let Some(model) = map.get("model").and_then(Value::as_str) {
                if model == "TextElement" {
                    return false;
                }
                if model == "Inline::HardLineBreak" {
                    return true;
                }
                return value_contains_newline(value);
            }
            map.values().any(has_cross_line_inline)
        }
        _ => false,
    }
}

fn value_contains_newline(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(value_contains_newline),
        Value::Object(map) => map.values().any(value_contains_newline),
        Value::String(text) => text.contains('\n'),
        _ => false,
    }
}

fn parse_block_content(text: &str, env: &HookEnv) -> Result<Vec<Value>, crate::Error> {
    if ruby_strip(text).is_empty() {
        return Ok(vec![text_element("adoc", Value::String(String::new()))]);
    }
    // An AsciiDoc (`a`) cell whose content begins with a list item: the
    // list starts on the line right after the `a|` delimiter, so there is
    // no leading newline to split on and the whole run is the list
    // (ceradoc/ceradoc-rs#77). Splitting on the first newline before a
    // marker would peel the first item off as a paragraph.
    let first_chars: Vec<char> = text.chars().collect();
    if list_marker_len(&first_chars, 0) > 0 {
        if let Ok(transformed) = env.parse_entry("list", text) {
            return Ok(vec![transformed]);
        }
    }
    if has_multiline_list_marker(text) {
        if let Some((before, list_text)) = split_newline_list(text) {
            if let Ok(transformed) = env.parse_entry("list", &list_text) {
                let before_list = ruby_strip(&before);
                let mut before_elements = Vec::new();
                if !before_list.is_empty() {
                    before_elements = match parse_cell_inline_entry(env, &before_list) {
                        Some(before_array) => vec![text_element("adoc", before_array)],
                        None => vec![text_element("adoc", Value::String(before_list))],
                    };
                }
                let mut out = before_elements;
                out.push(transformed);
                return Ok(out);
            }
        }
    }
    match parse_cell_inline_entry(env, text) {
        Some(content_array) => Ok(vec![text_element("adoc", content_array)]),
        None => Ok(vec![text_element("adoc", Value::String(text.to_string()))]),
    }
}

fn list_marker_len(chars: &[char], start: usize) -> usize {
    if start >= chars.len() {
        return 0;
    }
    let first = chars[start];
    if first == '*' || first == '-' {
        let mut j = start + 1;
        while j < chars.len() && chars[j] == first {
            j += 1;
        }
        return j - start;
    }
    if first.is_ascii_digit() {
        let mut j = start + 1;
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
        if j < chars.len() && chars[j] == '.' {
            return j + 1 - start;
        }
    }
    0
}

/// `/^(\*+|-+|\d+\.)/m` — does any line start with a list marker?
fn has_multiline_list_marker(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut line_start = true;
    let mut i = 0;
    while i < chars.len() {
        if line_start && list_marker_len(&chars, i) > 0 {
            return true;
        }
        line_start = chars[i] == '\n';
        i += 1;
    }
    false
}

/// Ruby `text_str.match(/\n(\*+|-+|\d+\.)(.*)$/m)`: returns
/// `(before_list, list_text)` where the before text is everything up to
/// (and including) the preceding line's content, and list_text starts at
/// the marker after the first matching newline.
fn split_newline_list(text: &str) -> Option<(String, String)> {
    let chars: Vec<char> = text.chars().collect();
    for i in 0..chars.len() {
        if chars[i] == '\n' && list_marker_len(&chars, i + 1) > 0 {
            let before: String = chars[..i].iter().collect();
            let list_text: String = chars[(i + 1)..].iter().collect();
            return Some((before, list_text));
        }
    }
    None
}

fn cell_colspan(cell: &Value) -> Option<i64> {
    if model_name(cell) == Some("TableCell") {
        match field(cell, "colspan") {
            Some(Value::Number(number)) => number.as_i64(),
            Some(Value::Null) | None => None,
            Some(other) => Some(ruby_to_i(&ruby_to_s(other))),
        }
    } else {
        None
    }
}

fn cell_rowspan(cell: &Value) -> Option<i64> {
    if model_name(cell) == Some("TableCell") {
        match field(cell, "rowspan") {
            Some(Value::Number(number)) => number.as_i64(),
            Some(Value::Null) | None => None,
            Some(other) => Some(ruby_to_i(&ruby_to_s(other))),
        }
    } else {
        None
    }
}

fn normalize_cell(cell: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
    if model_name(cell) == Some("TableCell") {
        return Ok(cell.clone());
    }
    if let Some(map) = raw_hash(cell) {
        let content = map
            .get("text")
            .filter(|v| truthy(v))
            .or_else(|| map.get("content").filter(|v| truthy(v)))
            .cloned()
            .unwrap_or(Value::String(String::new()));
        let text = cell_content_to_string(&content);
        let parsed = parse_inline_content(&text, None, env)?;
        return Ok(mat(
            "adoc",
            "TableCell",
            vec![("content", Value::Array(parsed))],
        ));
    }
    let text = cell_content_to_string(cell);
    let parsed = parse_inline_content(&text, None, env)?;
    Ok(mat(
        "adoc",
        "TableCell",
        vec![("content", Value::Array(parsed))],
    ))
}

fn parse_cols_attribute(attrs: &Value) -> Option<i64> {
    if attrs.is_null() {
        return None;
    }
    let cols_value: Option<Value> = if is_model_named(attrs, "AttributeList") {
        field(attrs, "named")
            .and_then(Value::as_array)
            .and_then(|named| {
                named
                    .iter()
                    .find(|entry| field(entry, "name").map(ruby_to_s).as_deref() == Some("cols"))
            })
            .map(|entry| field_clone(entry, "value"))
    } else if let Some(map) = attrs.as_object() {
        map.get("cols").cloned()
    } else {
        None
    };
    let cols_value = cols_value?;
    if cols_value.is_null() {
        return None;
    }
    let mut cols_str = match &cols_value {
        Value::Array(items) => items.first().map(ruby_to_s).unwrap_or_default(),
        other => ruby_to_s(other),
    };
    // gsub(/^["']|["']$/, '')
    if cols_str.starts_with('"') || cols_str.starts_with('\'') {
        cols_str.remove(0);
    }
    if cols_str.ends_with('"') || cols_str.ends_with('\'') {
        cols_str.pop();
    }
    if starts_with_digits_before(&cols_str, '*') {
        let digits: String = cols_str
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        return Some(ruby_to_i(&digits));
    }
    if cols_str.contains(',') {
        return Some(cols_str.split(',').count() as i64);
    }
    if all_digits(&cols_str) {
        return Some(ruby_to_i(&cols_str));
    }
    None
}

fn infer_column_count(cells: &[Value]) -> Option<i64> {
    if cells.is_empty() {
        return None;
    }
    let col_slots: Vec<i64> = cells
        .iter()
        .map(|cell| cell_colspan(cell).unwrap_or(1))
        .collect();
    let total: i64 = col_slots.iter().sum();
    let max_candidate = total.min(12);
    let mut possible = Vec::new();
    for candidate in 1..=max_candidate {
        if total % candidate != 0 {
            continue;
        }
        let mut slots_used = 0i64;
        let mut valid = true;
        for slots in &col_slots {
            slots_used += slots;
            if slots_used == candidate {
                slots_used = 0;
            } else if slots_used > candidate {
                valid = false;
                break;
            }
        }
        if valid && slots_used == 0 {
            possible.push(candidate);
        }
    }
    possible
        .last()
        .copied()
        .or_else(|| col_slots.first().copied())
        .or(Some(1))
}

fn group_cells_into_rows(
    cells: &[Value],
    explicit_col_count: Option<i64>,
    env: &HookEnv,
) -> Result<Vec<Value>, crate::Error> {
    if cells.is_empty() {
        return Ok(Vec::new());
    }
    let mut normalized = Vec::with_capacity(cells.len());
    for cell in cells {
        normalized.push(normalize_cell(cell, env)?);
    }
    let mut col_count = explicit_col_count;
    if col_count.is_none() || col_count == Some(0) {
        col_count = infer_column_count(&normalized);
    }
    if col_count.is_none() || col_count == Some(0) {
        col_count = Some(normalized.len() as i64);
    }
    let col_count = col_count.unwrap_or(1).max(1) as usize;

    // Row-spanning cells reserve their column slots in the rows below, so
    // the cell stream groups into rows by column slots *accounting for the
    // reservations*: a rowspan cell on row N leaves its columns occupied at
    // the start of row N+1, and the row after holds only the remaining cells
    // (ceradoc-ruby#756, the ISO directives tables).
    let mut reserved: Vec<Vec<bool>> = vec![vec![false; col_count]];
    let mut rows: Vec<Value> = Vec::new();
    let mut current_row: Vec<Value> = Vec::new();
    for cell in normalized {
        // A row is complete once every column is filled or reserved by a
        // rowspan from an earlier row; the next cell starts the next row,
        // which inherits the still-active rowspan reservations.
        if reserved[0].iter().all(|slot| *slot) {
            rows.push(mat(
                "adoc",
                "TableRow",
                vec![("columns", Value::Array(std::mem::take(&mut current_row)))],
            ));
            reserved.remove(0);
            if reserved.is_empty() {
                reserved.push(vec![false; col_count]);
            }
        }
        let start = match (0..col_count).find(|col| !reserved[0][*col]) {
            Some(col) => col,
            None => continue,
        };
        let colspan = cell_colspan(&cell).unwrap_or(1).max(1) as usize;
        let rowspan = cell_rowspan(&cell).unwrap_or(1).max(1) as usize;
        while reserved.len() < rowspan {
            reserved.push(vec![false; col_count]);
        }
        let end = (start + colspan).min(col_count);
        for row_slots in reserved.iter_mut().take(rowspan) {
            for slot in row_slots[start..end].iter_mut() {
                *slot = true;
            }
        }
        current_row.push(cell);
    }
    if !current_row.is_empty() {
        rows.push(mat(
            "adoc",
            "TableRow",
            vec![("columns", Value::Array(current_row))],
        ));
    }
    Ok(rows)
}

fn regroup_table_rows(
    rows: &[Value],
    attrs: &Value,
    env: &HookEnv,
) -> Result<Vec<Value>, crate::Error> {
    if rows.is_empty() {
        return Ok(rows.to_vec());
    }
    let mut col_count = parse_cols_attribute(attrs);
    if col_count.is_none() {
        if let Some(first) = rows.first() {
            if model_name(first) == Some("TableRow") {
                if let Some(Value::Array(columns)) = field(first, "columns") {
                    if !columns.is_empty() {
                        let sum: i64 = columns
                            .iter()
                            .map(|cell| cell_colspan(cell).unwrap_or(1))
                            .sum();
                        col_count = Some(sum);
                    }
                }
            }
        }
    }
    let mut all_cells = Vec::new();
    for row in rows {
        if model_name(row) == Some("TableRow") {
            if let Some(Value::Array(columns)) = field(row, "columns") {
                all_cells.extend(columns.iter().cloned());
            }
        }
    }
    if all_cells.is_empty() {
        return Ok(rows.to_vec());
    }
    let mut grouped = group_cells_into_rows(&all_cells, col_count, env)?;
    if let Some(first) = grouped.first_mut() {
        if let Some(map) = first.as_object_mut() {
            map.insert("header".to_string(), Value::Bool(true));
        }
    }
    Ok(grouped)
}

// ---------------------------------------------------------------------------
// Image attribute promotion
// ---------------------------------------------------------------------------

fn extract_image_attributes(attribute_list: Value, target: &str) -> (Map<String, Value>, Value) {
    let source = if is_model_named(&attribute_list, "AttributeList") {
        attribute_list
    } else {
        empty_attrlist()
    };
    let promoted_positional: &[&str] = match target {
        "Image::InlineImage" => &["alt", "role"],
        "Image::BlockImage" => &["alt", "caption"],
        _ => &["alt"],
    };
    let promoted_named = ["width", "height", "link", "role"];
    let mut extracted: Map<String, Value> = Map::new();
    let mut residual_positional: Vec<Value> = Vec::new();
    let mut residual_named: Vec<Value> = Vec::new();

    if let Some(Value::Array(items)) = field(&source, "positional") {
        for (index, entry) in items.iter().enumerate() {
            let value = field_clone(entry, "value");
            let value_str = ruby_to_s(&value);
            match promoted_positional.get(index) {
                Some(attr_name) if !value_str.is_empty() => {
                    extracted.insert((*attr_name).to_string(), Value::String(value_str));
                }
                _ => residual_positional.push(make_positional_attr(value)),
            }
        }
    }
    if let Some(Value::Array(items)) = field(&source, "named") {
        for entry in items {
            let name_str = field(entry, "name").map(ruby_to_s).unwrap_or_default();
            if !promoted_named.contains(&name_str.as_str()) {
                residual_named.push(make_named_attr(
                    field_clone(entry, "name"),
                    field_clone(entry, "value"),
                ));
                continue;
            }
            if extracted.contains_key(&name_str) {
                continue;
            }
            let value = field(entry, "value")
                .and_then(Value::as_array)
                .and_then(|values| values.first())
                .map(ruby_to_s)
                .unwrap_or_default();
            if value.is_empty() {
                continue;
            }
            extracted.insert(name_str, Value::String(value));
        }
    }
    let mut residual_map = Map::new();
    if !residual_positional.is_empty() {
        residual_map.insert("positional".to_string(), Value::Array(residual_positional));
    }
    if !residual_named.is_empty() {
        residual_map.insert("named".to_string(), Value::Array(residual_named));
    }
    let residual = mat_map("adoc", "AttributeList", &residual_map);
    (extracted, residual)
}

// ---------------------------------------------------------------------------
// Document assembly
// ---------------------------------------------------------------------------

fn merge_line_breaks(sections: &mut Vec<Value>) {
    while sections
        .first()
        .is_some_and(|s| is_model_named(s, "LineBreak"))
    {
        sections.remove(0);
    }
    let mut i = 0;
    while i < sections.len() {
        let is_line_break = is_model_named(&sections[i], "LineBreak");
        if is_line_break && i > 0 {
            let prev_is_line_break = is_model_named(&sections[i - 1], "LineBreak");
            if prev_is_line_break {
                sections.remove(i);
                continue;
            }
            let prev_model = model_name(&sections[i - 1]).map(str::to_string);
            let has_line_break_attr = prev_model
                .as_deref()
                .is_some_and(|model| wire::has_attr("adoc", model, "line_break"));
            if has_line_break_attr {
                let prev_lb = field(&sections[i - 1], "line_break")
                    .map(ruby_to_s)
                    .unwrap_or_default();
                let current_lb = field(&sections[i], "line_break")
                    .map(ruby_to_s)
                    .unwrap_or_default();
                if let Some(map) = sections[i - 1].as_object_mut() {
                    map.insert(
                        "line_break".to_string(),
                        Value::String(format!("{prev_lb}{current_lb}")),
                    );
                }
                sections.remove(i);
                continue;
            }
        }
        i += 1;
    }
}

fn document_from_ast(raw: Value) -> Value {
    let elements: Vec<Value> = match raw {
        Value::Array(items) => items,
        other => vec![other],
    };
    let mut sections: Vec<Value> = Vec::new();
    let mut document_attributes: Option<Value> = None;
    let mut header: Option<Value> = None;
    for element in elements {
        if is_model_named(&element, "DocumentAttributes") {
            document_attributes = Some(element);
        } else if is_model_named(&element, "Header") {
            header = Some(element);
        } else if is_model(&element) {
            sections.push(element);
        }
    }
    merge_line_breaks(&mut sections);
    let mut attrs = Map::new();
    attrs.insert("sections".to_string(), Value::Array(sections));
    if let Some(document_attributes) = document_attributes {
        attrs.insert("document_attributes".to_string(), document_attributes);
    }
    if let Some(header) = header {
        attrs.insert("header".to_string(), header);
    }
    mat_map("adoc", "Document", &attrs)
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

/// Apply a named hook to the inflated attributes of one bound node.
///
/// The format layer owns its hook table: a LaTeX, Selagraph or
/// reStructuredText rule's `via:` resolves in that layer's module, so two
/// formats may spell a hook the same way (`document`, `section`) without
/// shadowing each other. The AsciiDoc and Markdown tables predate the layer
/// switch and are matched by name, in that order.
pub(crate) fn apply(name: &str, attrs: Map<String, Value>, env: &HookEnv) -> HookResult {
    match env.layer {
        "latex" => crate::latex_hooks::apply(name, &attrs, env),
        "selagraph" => crate::selagraph_hooks::apply(name, &attrs, env),
        "rst" => crate::rst_hooks::apply(name, &attrs, env),
        "cham" => crate::cham_hooks::apply(name, &attrs, env),
        _ if is_asciidoc_hook(name) => apply_asciidoc(name, attrs, env),
        _ if is_markdown_hook(name) => crate::markdown_hooks::apply(name, attrs),
        _ => Err(format!("unknown binding hook {name:?}")),
    }
}

fn apply_asciidoc(name: &str, attrs: Map<String, Value>, env: &HookEnv) -> HookResult {
    match name {
        "header_id" => hook_header_id(attrs),
        "paragraph" => hook_paragraph(&attrs),
        "list_item" => hook_list_item(&attrs),
        "dlist_term" => hook_dlist_term(&attrs),
        "definition_list_item" => hook_definition_list_item(&attrs),
        "definition_list" => hook_definition_list(&attrs),
        "formatting" => hook_formatting(&attrs),
        "script" => hook_script(&attrs),
        "inline_image" => hook_inline_image(&attrs),
        "typographic_quote" => hook_typographic_quote(&attrs),
        "block" => hook_block(&attrs),
        "admonition" => hook_admonition(&attrs),
        "block_image" => hook_block_image(&attrs),
        "table_cell" => hook_table_cell(&attrs, env),
        "table" => hook_table(&attrs, env),
        "title" => hook_title(&attrs),
        "section" => hook_section(&attrs),
        "bibliography" => hook_bibliography(&attrs),
        "document" => hook_document(&attrs),
        "comment_line" => hook_comment_line(&attrs),
        "attribute_list" => hook_attribute_list(&attrs),
        "citation" => hook_citation(&attrs),
        other => Err(format!("unknown AsciiDoc hook {other:?}")),
    }
}

fn hook_header_id(mut attrs: Map<String, Value>) -> HookResult {
    let raw_title = attrs.get("title").cloned().unwrap_or(Value::Null);
    let title = coerce_title(raw_title);
    let mut id = attrs.get("id").cloned().unwrap_or(Value::Null);
    if is_model_named(&title, "Title") {
        if let Some(title_id) = field(&title, "id") {
            if truthy(title_id) && !truthy(&id) {
                id = title_id.clone();
            }
        }
    }
    let id = if id.is_null() {
        Value::Null
    } else {
        Value::String(ruby_to_s(&id))
    };
    let id = match &id {
        Value::String(text) if text.is_empty() => Value::Null,
        _ => id,
    };
    attrs.insert("title".to_string(), title);
    attrs.insert("id".to_string(), id);
    Ok(Value::Object(attrs))
}

fn coerce_title(raw: Value) -> Value {
    if is_model_named(&raw, "Title") || raw.is_null() {
        return raw;
    }
    let content = if is_model_named(&raw, "TextElement") {
        raw
    } else {
        let content = text_element("adoc", Value::String(ruby_to_s(&raw)));
        content
    };
    mat(
        "adoc",
        "Title",
        vec![("content", content), ("level_int", Value::Number(0.into()))],
    )
}

fn hook_paragraph(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("paragraph").cloned().unwrap_or(Value::Null);
    if raw.is_null() {
        return Ok(raw);
    }
    let lines = field(&raw, "lines");
    let content = Value::Array(lines_to_text_elements(lines));
    let mut out = Map::new();
    out.insert("content".to_string(), content);
    out.insert("id".to_string(), field_clone(&raw, "id"));
    out.insert(
        "attributes".to_string(),
        coerce_attrlist(field(&raw, "attribute_list")),
    );
    out.insert("title".to_string(), field_clone(&raw, "title"));
    Ok(Value::Object(out))
}

fn hook_list_item(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("list_item").cloned().unwrap_or(Value::Null);
    if raw.is_null() {
        return Ok(raw);
    }
    let lines = field(&raw, "lines");
    let content = match lines {
        Some(value) if !value.is_null() => Value::Array(lines_to_text_elements(Some(value))),
        _ => Value::String(field(&raw, "text").map(ruby_to_s).unwrap_or_default()),
    };
    let marker = match field(&raw, "marker") {
        Some(value) if !value.is_null() => Value::String(ruby_to_s(value)),
        _ => Value::Null,
    };
    let attached = field(&raw, "attached")
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    let nested = nest_list_items(field(&raw, "nested"));
    let mut out = Map::new();
    out.insert("content".to_string(), content);
    out.insert("id".to_string(), field_clone(&raw, "id"));
    out.insert("marker".to_string(), marker);
    out.insert("attached".to_string(), attached);
    out.insert("nested".to_string(), nested);
    out.insert("line_break".to_string(), field_clone(&raw, "line_break"));
    Ok(Value::Object(out))
}

fn nest_list_items(nested: Option<&Value>) -> Value {
    let Some(nested) = nested else {
        return Value::Null;
    };
    let Value::Array(items) = nested else {
        return nested.clone();
    };
    if items.is_empty() {
        return Value::Null;
    }
    let all_list_core = items.iter().all(|item| {
        matches!(
            model_name(item),
            Some("List::Unordered") | Some("List::Ordered")
        )
    });
    if all_list_core {
        return items.first().cloned().unwrap_or(Value::Null);
    }
    let all_list_item = items
        .iter()
        .all(|item| model_name(item) == Some("List::Item"));
    if all_list_item {
        let marker = items
            .first()
            .and_then(|item| field(item, "marker"))
            .map(ruby_to_s)
            .unwrap_or_default();
        let ordered = ruby_lstrip(&marker)
            .chars()
            .next()
            .is_some_and(|c| matches!(c, '.' | '1' | 'a' | 'A' | 'i' | 'I'));
        let model = if ordered {
            "List::Ordered"
        } else {
            "List::Unordered"
        };
        return mat("adoc", model, vec![("items", Value::Array(items.clone()))]);
    }
    nested.clone()
}

fn hook_dlist_term(attrs: &Map<String, Value>) -> HookResult {
    let term = attrs.get("term").cloned().unwrap_or(Value::Null);
    let delimiter = attrs.get("delimiter").map(ruby_to_s).unwrap_or_default();
    let (text, id) = match &term {
        Value::Object(_) if !is_model(&term) => {
            let map = term.as_object().unwrap();
            (
                flatten_term_text(map.get("text")),
                match map.get("id") {
                    Some(v) if !v.is_null() => Value::String(ruby_to_s(v)),
                    _ => Value::Null,
                },
            )
        }
        value if is_model_named(value, "TextElement") => (
            flatten_term_text(Some(value)),
            field(value, "id").cloned().unwrap_or(Value::Null),
        ),
        other => (flatten_term_text(Some(other)), Value::Null),
    };
    let mut out = Map::new();
    out.insert("text".to_string(), Value::String(text));
    out.insert("id".to_string(), id);
    out.insert("delimiter".to_string(), Value::String(delimiter));
    Ok(Value::Object(out))
}

fn split_lines_on_hard_break(lines: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for line in lines {
        let Some(map) = raw_hash(line) else {
            out.push(line.clone());
            continue;
        };
        let Some(Value::Array(parts)) = map.get("text") else {
            out.push(line.clone());
            continue;
        };
        let has_hard = parts
            .iter()
            .any(|part| raw_hash(part).is_some_and(|m| m.contains_key("hard_line_break")));
        if !has_hard {
            out.push(line.clone());
            continue;
        }
        let mut segments: Vec<Value> = Vec::new();
        let mut current_text: Vec<Value> = Vec::new();
        let mut current_break: Option<Value> = None;
        let mut had_hard = false;
        for part in parts {
            if let Some(part_map) = raw_hash(part) {
                if let Some(hard) = part_map.get("hard_line_break") {
                    let mut seg = Map::new();
                    seg.insert(
                        "text".to_string(),
                        Value::Array(std::mem::take(&mut current_text)),
                    );
                    seg.insert("line_break".to_string(), hard.clone());
                    segments.push(Value::Object(seg));
                    current_break = Some(hard.clone());
                    had_hard = true;
                    continue;
                }
            }
            current_text.push(part.clone());
        }
        let final_break = if had_hard {
            Value::String("\n".to_string())
        } else {
            map.get("line_break").cloned().unwrap_or(Value::Null)
        };
        let mut last = Map::new();
        last.insert("text".to_string(), Value::Array(current_text));
        last.insert("line_break".to_string(), final_break);
        segments.push(Value::Object(last));
        // Drop leading empty segment only if it is not the final one.
        let count = segments.len();
        for (index, seg) in segments.into_iter().enumerate() {
            let is_empty = field(&seg, "text")
                .and_then(Value::as_array)
                .is_some_and(|a| a.is_empty());
            if is_empty && index + 1 != count {
                continue;
            }
            out.push(seg);
        }
        let _ = current_break;
    }
    out
}

fn hook_definition_list_item(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("item").cloned().unwrap_or(Value::Null);
    let (data, raw_terms, raw_lines) = if raw.is_object() && !is_model(&raw) {
        let map = raw.as_object().unwrap();
        (
            raw.clone(),
            map.get("terms").cloned().unwrap_or(Value::Null),
            map.get("lines").cloned().unwrap_or(Value::Null),
        )
    } else {
        let terms = match raw.clone() {
            Value::Array(items) => Value::Array(items),
            other => Value::Array(vec![other]),
        };
        let mut map = Map::new();
        map.insert("terms".to_string(), terms.clone());
        map.insert("lines".to_string(), Value::Array(Vec::new()));
        (Value::Object(map), terms, Value::Array(Vec::new()))
    };
    let _ = data;
    let lines_vec: Vec<Value> = match &raw_lines {
        Value::Array(items) => items.clone(),
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    };
    let split = split_lines_on_hard_break(&lines_vec);
    let contents = Value::Array(lines_to_text_elements(Some(&Value::Array(split))));

    let mut id: Value = Value::Null;
    let mut delimiter = String::from("::");
    let mut terms_out: Vec<String> = Vec::new();
    let term_items: Vec<Value> = match raw_terms {
        Value::Array(items) => items,
        Value::Null => Vec::new(),
        other => vec![other],
    };
    for term in term_items {
        if let Some(map) = raw_hash(&term) {
            if id.is_null() {
                if let Some(term_id) = map.get("id") {
                    if truthy(term_id) {
                        id = Value::String(ruby_to_s(term_id));
                    }
                }
            }
            if let Some(term_delim) = map.get("delimiter") {
                if truthy(term_delim) {
                    delimiter = ruby_to_s(term_delim);
                }
            }
            terms_out.push(flatten_term_text(map.get("text")));
        } else {
            terms_out.push(flatten_term_text(Some(&term)));
        }
    }
    let attached = match field(&raw, "attached") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![other.clone()],
    };
    let mut out = Map::new();
    out.insert(
        "terms".to_string(),
        Value::Array(terms_out.into_iter().map(Value::String).collect()),
    );
    out.insert("contents".to_string(), contents);
    out.insert("id".to_string(), id);
    out.insert("delimiter".to_string(), Value::String(delimiter));
    out.insert("attached".to_string(), Value::Array(attached));
    Ok(Value::Object(out))
}

fn hook_definition_list(attrs: &Map<String, Value>) -> HookResult {
    let items = match attrs.get("items") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![other.clone()],
    };
    let mut tree = build_dlist_tree(&items);
    if let Some(attrs_val) = attrs.get("attrs") {
        if truthy(attrs_val) {
            if let Some(map) = tree.as_object_mut() {
                map.insert("attrs".to_string(), attrs_val.clone());
            }
        }
    }
    if let Some(title) = attrs.get("title") {
        let title_s = ruby_to_s(title);
        if !title_s.is_empty() {
            if let Some(map) = tree.as_object_mut() {
                map.insert("title".to_string(), Value::String(title_s));
            }
        }
    }
    Ok(tree)
}

fn extract_inline_content(data: &Value) -> Value {
    if let Some(map) = raw_hash(data) {
        if let Some(content) = map.get("content") {
            return content.clone();
        }
    }
    if let Value::Array(items) = data {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            if let Some(map) = raw_hash(item) {
                if let Some(text) = map.get("text") {
                    if is_model(text) {
                        if field(text, "content").is_some() {
                            out.push(field_clone(text, "content"));
                        } else {
                            out.push(text.clone());
                        }
                    } else {
                        out.push(Value::String(ruby_to_s(text)));
                    }
                    continue;
                }
            }
            out.push(item.clone());
        }
        return Value::Array(out);
    }
    data.clone()
}

fn extract_simple_inline_content(data: &Value) -> Value {
    if let Some(map) = raw_hash(data) {
        if let Some(content) = map.get("content") {
            return content.clone();
        }
    }
    if let Value::Array(items) = data {
        let joined: String = items
            .iter()
            .map(|item| {
                if let Some(map) = raw_hash(item) {
                    if let Some(text) = map.get("text") {
                        return ruby_to_s(text);
                    }
                }
                ruby_to_s(item)
            })
            .collect::<Vec<_>>()
            .join("");
        return Value::String(joined);
    }
    data.clone()
}

fn hook_formatting(attrs: &Map<String, Value>) -> HookResult {
    let subtree = attrs.get("subtree").cloned().unwrap_or(Value::Null);
    let mut out = Map::new();
    out.insert("content".to_string(), extract_inline_content(&subtree));
    out.insert(
        "unconstrained".to_string(),
        attrs.get("unconstrained").cloned().unwrap_or(Value::Null),
    );
    Ok(Value::Object(out))
}

fn hook_script(attrs: &Map<String, Value>) -> HookResult {
    let script = attrs.get("script").cloned().unwrap_or(Value::Null);
    let mut out = Map::new();
    out.insert(
        "content".to_string(),
        extract_simple_inline_content(&script),
    );
    Ok(Value::Object(out))
}

fn hook_inline_image(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("inline_image").cloned().unwrap_or(Value::Null);
    if raw.is_null() {
        return Ok(raw);
    }
    let attribute_list = coerce_attrlist(field(&raw, "attribute_list"));
    let (promoted, residual) = extract_image_attributes(attribute_list, "Image::InlineImage");
    let mut out = Map::new();
    out.insert("src".to_string(), field_clone(&raw, "path"));
    out.insert("attributes".to_string(), residual);
    for (key, value) in promoted {
        out.insert(key, value);
    }
    Ok(Value::Object(out))
}

fn hook_citation(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("citation").map(ruby_to_s).unwrap_or_default();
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

fn hook_typographic_quote(attrs: &Map<String, Value>) -> HookResult {
    let pattern = attrs.get("pattern").map(ruby_to_s).unwrap_or_default();
    let ch = match pattern.as_str() {
        "\"`" => "\u{201C}",
        "`\"" => "\u{201D}",
        "'`" => "\u{2018}",
        "`'" => "\u{2019}",
        other => other,
    };
    let mut out = Map::new();
    out.insert("content".to_string(), Value::String(ch.to_string()));
    Ok(Value::Object(out))
}

fn hook_block(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("block").cloned().unwrap_or(Value::Null);
    if raw.is_null() {
        return Ok(Value::Null);
    }
    let Some(map) = raw.as_object() else {
        return Ok(raw);
    };
    let attribute_list = coerce_attrlist(map.get("attribute_list"));
    let delimiter = map.get("delimiter").map(ruby_to_s).unwrap_or_default();
    let delimiter_len = delimiter.chars().count() as i64;
    let mut opts = Map::new();
    opts.insert(
        "id".to_string(),
        map.get("id").cloned().unwrap_or(Value::Null),
    );
    opts.insert(
        "title".to_string(),
        map.get("title").cloned().unwrap_or(Value::Null),
    );
    opts.insert(
        "delimiter_len".to_string(),
        Value::Number(delimiter_len.into()),
    );
    opts.insert(
        "lines".to_string(),
        map.get("lines")
            .cloned()
            .unwrap_or(Value::Array(Vec::new())),
    );
    let ordering: Vec<Value> = map
        .keys()
        .filter(|key| matches!(key.as_str(), "id" | "title" | "attribute_list"))
        .map(|key| Value::String(key.clone()))
        .collect();
    opts.insert("ordering".to_string(), Value::Array(ordering));
    if let Some(language) = map.get("language") {
        if !language.is_null() {
            opts.insert("lang".to_string(), Value::String(ruby_to_s(language)));
        }
    }
    let mut model = classify_block(&delimiter, delimiter_len, &attribute_list);
    let Some(model_name) = model.take() else {
        return Ok(Value::Null);
    };
    opts.insert("attributes".to_string(), attribute_list.clone());
    if model_name == "Block::SourceCode" && delimiter.starts_with('`') {
        opts.insert("delimiter_char".to_string(), Value::String("`".to_string()));
    }
    Ok(mat_map("adoc", model_name, &opts))
}

fn classify_block(delimiter: &str, len: i64, attribute_list: &Value) -> Option<&'static str> {
    let ch = delimiter.chars().next()?;
    match ch {
        '*' if len >= 4 => {
            let reviewer = is_model_named(attribute_list, "AttributeList")
                && field(attribute_list, "positional")
                    .and_then(Value::as_array)
                    .is_some_and(|a| a.is_empty())
                && field(attribute_list, "named")
                    .and_then(Value::as_array)
                    .and_then(|named| named.first())
                    .and_then(|entry| field(entry, "name"))
                    .map(ruby_to_s)
                    .as_deref()
                    == Some("reviewer");
            Some(if reviewer {
                "Block::ReviewerComment"
            } else {
                "Block::Side"
            })
        }
        '=' if len >= 4 => Some("Block::Example"),
        '+' if len >= 4 => Some("Block::Pass"),
        '.' if len >= 4 => Some("Block::Literal"),
        '_' if len >= 4 => Some("Block::Quote"),
        '-' if len >= 4 => Some("Block::SourceCode"),
        '-' if len == 2 => Some("Block::Open"),
        '`' if len >= 3 => Some("Block::SourceCode"),
        _ => None,
    }
}

fn hook_admonition(attrs: &Map<String, Value>) -> HookResult {
    let content = attrs.get("content").cloned().unwrap_or(Value::Null);
    let content = match content {
        Value::Array(mut items) if items.len() == 1 => items.remove(0),
        other => other,
    };
    let style = attrs.get("type").map(ruby_to_s).unwrap_or_default();
    let canonical = canonicalize_admonition(&style);
    let mut out = Map::new();
    out.insert("content".to_string(), content);
    out.insert(
        "type".to_string(),
        canonical.map(Value::String).unwrap_or(Value::Null),
    );
    Ok(Value::Object(out))
}

fn canonicalize_admonition(style: &str) -> Option<String> {
    let lower = style.to_ascii_lowercase();
    const BUILTIN: [&str; 8] = [
        "note",
        "tip",
        "warning",
        "caution",
        "important",
        "editor",
        "todo",
        "admonition",
    ];
    if BUILTIN.contains(&lower.as_str()) {
        Some(style.to_ascii_uppercase())
    } else {
        None
    }
}

fn hook_block_image(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("block_image").cloned().unwrap_or(Value::Null);
    if raw.is_null() {
        return Ok(raw);
    }
    let attribute_list = coerce_attrlist(field(&raw, "attribute_list_macro"));
    let (promoted, residual) = extract_image_attributes(attribute_list, "Image::BlockImage");
    let mut out = Map::new();
    out.insert("title".to_string(), field_clone(&raw, "title"));
    out.insert("id".to_string(), field_clone(&raw, "id"));
    out.insert("src".to_string(), field_clone(&raw, "path"));
    out.insert("attributes".to_string(), residual);
    out.insert("line_break".to_string(), Value::String("\n".to_string()));
    for (key, value) in promoted {
        out.insert(key, value);
    }
    Ok(Value::Object(out))
}

fn hook_table_cell(attrs: &Map<String, Value>, env: &HookEnv) -> HookResult {
    let format = attrs.get("format").cloned().unwrap_or(Value::Null);
    let content = attrs.get("text").cloned().unwrap_or(Value::Null);
    let mut opts = Map::new();
    let style = parse_format(&format, &mut opts);
    let text = unescape_cell_content(&cell_content_to_string(&content));
    let parsed = parse_inline_content(&text, style.as_deref(), env)?;
    opts.insert("content".to_string(), Value::Array(parsed));
    Ok(mat_map("adoc", "TableCell", &opts))
}

fn hook_table(attrs: &Map<String, Value>, env: &HookEnv) -> HookResult {
    let raw = attrs.get("table").cloned().unwrap_or(Value::Null);
    if !raw.is_object() || is_model(&raw) {
        return Ok(raw);
    }
    let map = raw.as_object().unwrap();
    let attribute_list = coerce_attrlist(map.get("attribute_list"));
    let rows_raw = match map.get("rows") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![other.clone()],
    };
    let regrouped = regroup_table_rows(&rows_raw, &attribute_list, env)?;
    let mut opts = Map::new();
    opts.insert("rows".to_string(), Value::Array(regrouped));
    opts.insert("attrs".to_string(), attribute_list);
    if let Some(id) = map.get("id") {
        if truthy(id) {
            opts.insert("id".to_string(), Value::String(ruby_to_s(id)));
        }
    }
    if let Some(title) = map.get("title") {
        let title_s = ruby_to_s(title);
        if !title_s.is_empty() {
            opts.insert("title".to_string(), Value::String(title_s));
        }
    }
    Ok(mat_map("adoc", "Table", &opts))
}

fn hook_title(attrs: &Map<String, Value>) -> HookResult {
    let text = attrs.get("text").cloned().unwrap_or(Value::Null);
    let level = attrs.get("level").map(ruby_to_s).unwrap_or_default();
    let level_int = level.chars().count() as i64 - 1;
    let mut out = Map::new();
    out.insert("content".to_string(), text);
    out.insert("level_int".to_string(), Value::Number(level_int.into()));
    out.insert(
        "line_break".to_string(),
        attrs.get("line_break").cloned().unwrap_or(Value::Null),
    );
    Ok(Value::Object(out))
}

fn hook_section(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("section").cloned().unwrap_or(Value::Null);
    if !raw.is_object() || is_model(&raw) {
        return Ok(raw);
    }
    let map = raw.as_object().unwrap();
    let title = map.get("title").cloned().unwrap_or(Value::Null);
    let mut id = map.get("id").cloned().unwrap_or(Value::Null);
    if is_model_named(&title, "Title") {
        if let Some(title_id) = field(&title, "id") {
            if truthy(title_id) && !truthy(&id) {
                id = title_id.clone();
            }
        }
    }
    let contents = match map.get("contents") {
        Some(value) if !value.is_null() => value.clone(),
        _ => Value::Array(Vec::new()),
    };
    let mut out = Map::new();
    out.insert("title".to_string(), title);
    out.insert("id".to_string(), id);
    out.insert(
        "attribute_list".to_string(),
        coerce_attrlist(map.get("attribute_list")),
    );
    out.insert("contents".to_string(), contents);
    out.insert(
        "sections".to_string(),
        map.get("sections").cloned().unwrap_or(Value::Null),
    );
    Ok(mat_map("adoc", "Section", &out))
}

/// `[bibliography]` section: title text plus bulleted entries whose text
/// starts with a bibliographic anchor (`* [[[anchor_name(,document_id)]]],
/// ref text`). The entry's trailing inline text is kept both as the
/// rendered `ref_text` and as its structured inline runs in `content`
/// (ceradoc-ruby#750), so emphasis, links and spans survive the hub.
fn hook_bibliography(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("bibliography").cloned().unwrap_or(Value::Null);
    if !raw.is_object() || is_model(&raw) {
        return Ok(raw);
    }
    let map = raw.as_object().unwrap();
    let title = match map.get("title") {
        Some(value) if is_model_named(value, "Title") => {
            ruby_to_s(&field_clone(value, "content")).trim().to_string()
        }
        Some(value) => ruby_to_s(value),
        None => String::new(),
    };
    let entries_in = match map.get("entries") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![other.clone()],
    };
    let entries: Vec<Value> = entries_in
        .iter()
        .map(|item| {
            let entry = field(item, "bibliography_entry").unwrap_or(item);
            let mut out = Map::new();
            out.insert("anchor_name".to_string(), field_clone(entry, "anchor_name"));
            out.insert("document_id".to_string(), field_clone(entry, "document_id"));
            let (ref_text, content) = bibliography_ref_text(entry.get("ref_text"));
            out.insert("ref_text".to_string(), Value::String(ref_text));
            out.insert("content".to_string(), Value::Array(content));
            out.insert("line_break".to_string(), Value::String(String::new()));
            mat_map("adoc", "BibliographyEntry", &out)
        })
        .collect();
    // The section's anchor may sit before `[bibliography]` (`element_id`
    // captures `id`), between the attribute line and the section title
    // (`anchor_title`), or between the title and the entry list (`anchor_id`;
    // ITU-T Editing Guidelines).
    let id = match map.get("id") {
        Some(value) if truthy(value) => value.clone(),
        _ => match map.get("anchor_title") {
            Some(value) if truthy(value) => value.clone(),
            _ => map.get("anchor_id").cloned().unwrap_or(Value::Null),
        },
    };
    // An optional intro paragraph between the title and the entry list
    // (ITU-T P.Imp863-201912): its inline runs ride the Bibliography's
    // `content` so the paragraph survives the CoreModel round trip.
    let content: Vec<Value> = match map.get("intro") {
        Some(intro) if is_model_named(intro, "Paragraph") => match field(intro, "content") {
            Some(Value::Array(items)) => items.clone(),
            Some(other) if !other.is_null() => vec![other.clone()],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let mut out = Map::new();
    out.insert("id".to_string(), id);
    out.insert("title".to_string(), Value::String(title));
    out.insert("content".to_string(), Value::Array(content));
    out.insert("entries".to_string(), Value::Array(entries));
    Ok(mat_map("adoc", "Bibliography", &out))
}

/// The entry reference text as `(rendered_text, inline_runs)`: the flat
/// string the pre-#750 hook produced, and the typed inline model runs
/// (TextElement / Inline::* nodes) with the selector comma and the edge
/// whitespace trimmed off the same way.
fn bibliography_ref_text(raw: Option<&Value>) -> (String, Vec<Value>) {
    let full = flatten_ref_text(raw);
    // The flat trim: strip, then the optional selector comma, then
    // leading whitespace again (`flat.trim()` / `strip_prefix(',')` /
    // `trim_start()`).
    let chars: Vec<char> = full.chars().collect();
    let mut start = 0usize;
    while start < chars.len() && chars[start].is_whitespace() {
        start += 1;
    }
    let mut end = chars.len();
    while end > start && chars[end - 1].is_whitespace() {
        end -= 1;
    }
    if start < end && chars[start] == ',' {
        start += 1;
        while start < end && chars[start].is_whitespace() {
            start += 1;
        }
    }
    let flat: String = chars[start..end].iter().collect();

    let mut items = match raw {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => normalize_inline_items(items.clone()),
        Some(other) => normalize_inline_items(vec![other.clone()]),
    };
    let mut prefix = start;
    let mut suffix = chars.len() - end;
    let mut i = 0usize;
    while prefix > 0 && i < items.len() {
        if strip_leading_chars(&mut items[i], &mut prefix) {
            i += 1;
        } else {
            items.remove(i);
        }
    }
    let mut j = items.len();
    while suffix > 0 && j > 0 {
        if strip_trailing_chars(&mut items[j - 1], &mut suffix) {
            j -= 1;
        } else {
            items.remove(j - 1);
            j -= 1;
        }
    }
    // An edge separator that lived inside inline markup (or a captured
    // shape with no inline model) cannot be trimmed structurally: keep
    // the rendered text as one plain run so `content` always flattens
    // back to `ref_text`.
    let content_flat = crate::adoc_core::extract_text(&Value::Array(items.clone()));
    if content_flat != flat {
        items = if flat.is_empty() {
            Vec::new()
        } else {
            vec![text_element("adoc", Value::String(flat.clone()))]
        };
    }
    (flat, items)
}

/// Flatten nested capture arrays and wrap any bare `{ text: … }` leaf as
/// a TextElement (raw captures whose rule has no model binding do not
/// reach the serializer).
fn normalize_inline_items(items: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::Array(inner) => out.extend(normalize_inline_items(inner)),
            Value::String(text) => out.push(text_element("adoc", Value::String(text))),
            Value::Object(ref map) if !map.contains_key("model") => {
                if let Some(Value::String(text)) = map.get("text") {
                    out.push(text_element("adoc", Value::String(text.clone())));
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Consume up to `*remaining` characters from the front of the text
/// projection of `value`; returns whether the item stays in the run.
fn strip_leading_chars(value: &mut Value, remaining: &mut usize) -> bool {
    match value {
        Value::String(text) => trim_text_prefix(text, remaining),
        Value::Array(items) => {
            let mut i = 0usize;
            while i < items.len() && *remaining > 0 {
                if strip_leading_chars(&mut items[i], remaining) {
                    i += 1;
                } else {
                    items.remove(i);
                }
            }
            !items.is_empty()
        }
        Value::Null => false,
        Value::Object(map) => strip_object_edge(map, remaining, true),
        _ => true,
    }
}

/// Consume up to `*remaining` characters from the back of the text
/// projection of `value`; returns whether the item stays in the run.
fn strip_trailing_chars(value: &mut Value, remaining: &mut usize) -> bool {
    match value {
        Value::String(text) => trim_text_suffix(text, remaining),
        Value::Array(items) => {
            let mut i = items.len();
            while i > 0 && *remaining > 0 {
                if strip_trailing_chars(&mut items[i - 1], remaining) {
                    i -= 1;
                } else {
                    items.remove(i - 1);
                    i -= 1;
                }
            }
            !items.is_empty()
        }
        Value::Null => false,
        Value::Object(map) => strip_object_edge(map, remaining, false),
        _ => true,
    }
}

fn trim_text_prefix(text: &mut String, remaining: &mut usize) -> bool {
    if *remaining > 0 && !text.is_empty() {
        let take = text.chars().count().min(*remaining);
        let cut = text
            .char_indices()
            .nth(take)
            .map(|(idx, _)| idx)
            .unwrap_or(text.len());
        text.replace_range(..cut, "");
        *remaining -= take;
    }
    !text.is_empty()
}

fn trim_text_suffix(text: &mut String, remaining: &mut usize) -> bool {
    if *remaining > 0 && !text.is_empty() {
        let total = text.chars().count();
        let take = total.min(*remaining);
        let keep = total - take;
        let cut = text
            .char_indices()
            .nth(keep)
            .map(|(idx, _)| idx)
            .unwrap_or(text.len());
        text.truncate(cut);
        *remaining -= take;
    }
    !text.is_empty()
}

/// Trim one model's text-carrying field — the same field
/// `flatten_ref_text`/`extract_text` project the item's text from.
fn strip_object_edge(map: &mut Map<String, Value>, remaining: &mut usize, leading: bool) -> bool {
    let strip = |value: &mut Value, remaining: &mut usize| -> bool {
        if leading {
            strip_leading_chars(value, remaining)
        } else {
            strip_trailing_chars(value, remaining)
        }
    };
    if let Some(text) = map.get_mut("text") {
        if !text.is_null() {
            return strip(text, remaining);
        }
    }
    let model = map
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    match model.as_deref() {
        Some("Inline::Link") => {
            if matches!(map.get("name"), Some(Value::String(_)) | Some(Value::Number(_))) {
                if let Some(name) = map.get_mut("name") {
                    return strip(name, remaining);
                }
                return true;
            }
            if let Some(path) = map.get_mut("path") {
                return strip(path, remaining);
            }
            true
        }
        Some("Inline::CrossReference") => match map.get_mut("href") {
            Some(href) => strip(href, remaining),
            None => true,
        },
        Some("Term") => match map.get_mut("term") {
            Some(term) => strip(term, remaining),
            None => true,
        },
        Some("Image::Core") | Some("Image::BlockImage") | Some("Image::InlineImage") => {
            if matches!(map.get("alt"), Some(Value::String(_))) {
                if let Some(alt) = map.get_mut("alt") {
                    return strip(alt, remaining);
                }
                return true;
            }
            match map.get_mut("src") {
                Some(src) => strip(src, remaining),
                None => true,
            }
        }
        Some("Inline::Citation") | Some("Inline::AttributeReference") | Some("Inline::HardLineBreak") => true,
        _ => match map.get_mut("content") {
            Some(content) if !content.is_null() => strip(content, remaining),
            _ => match map.get_mut("text") {
                Some(text) => strip(text, remaining),
                None => true,
            },
        },
    }
}

/// Flatten an entry's trailing inline capture (`text_any`) to text.
fn flatten_ref_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| flatten_ref_text(Some(item)))
            .collect::<Vec<_>>()
            .join(""),
        Some(Value::Object(map)) => {
            if let Some(text) = map.get("text") {
                flatten_ref_text(Some(text))
            } else if map.contains_key("model") || map.contains_key("type") {
                crate::adoc_core::extract_text(value.unwrap())
            } else {
                String::new()
            }
        }
        Some(other) => ruby_to_s(other),
    }
}

fn hook_document(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("document").cloned().unwrap_or(Value::Null);
    Ok(document_from_ast(raw))
}

fn hook_comment_line(attrs: &Map<String, Value>) -> HookResult {
    let raw = attrs.get("comment_line").cloned().unwrap_or(Value::Null);
    if !raw.is_object() || is_model(&raw) {
        return Ok(attrs.get("comment_line").cloned().unwrap_or(raw));
    }
    let map = raw.as_object().unwrap();
    let mut out = Map::new();
    out.insert(
        "text".to_string(),
        map.get("comment_text").cloned().unwrap_or(Value::Null),
    );
    out.insert(
        "line_break".to_string(),
        map.get("line_break").cloned().unwrap_or(Value::Null),
    );
    Ok(mat_map("adoc", "CommentLine", &out))
}

fn hook_attribute_list(attrs: &Map<String, Value>) -> HookResult {
    let array = match attrs.get("attribute_array") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![other.clone()],
    };
    let mut positional: Vec<Value> = Vec::new();
    let mut named: Vec<Value> = Vec::new();
    for item in array {
        if let Some(map) = raw_hash(&item) {
            if let Some(pos) = map.get("positional") {
                positional.push(make_positional_attr(Value::String(ruby_to_s(pos))));
                continue;
            }
            if is_model_named(&item, "Attribute") {
                let key = field_clone(&item, "key");
                let value = field_clone(&item, "value");
                add_named(&mut named, key, value);
            }
            continue;
        }
        if item.is_string() {
            positional.push(make_positional_attr(item));
            continue;
        }
        if is_model_named(&item, "Attribute") {
            let key = field_clone(&item, "key");
            let value = field_clone(&item, "value");
            add_named(&mut named, key, value);
        }
    }
    let mut map = Map::new();
    if !positional.is_empty() {
        map.insert("positional".to_string(), Value::Array(positional));
    }
    if !named.is_empty() {
        map.insert("named".to_string(), Value::Array(named));
    }
    Ok(mat_map("adoc", "AttributeList", &map))
}
