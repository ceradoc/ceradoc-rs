//! Markdown format-model JSON <-> CoreModel hub JSON transforms.
//!
//! Rust port of the Ruby Markdown spokes:
//! `Ceradoc::Markdown::Transform::ToCoreModel` (markdown format-model ->
//! CoreModel hub) and `Ceradoc::Markdown::Transform::FromCoreModel`
//! (CoreModel hub -> markdown format-model). Pure JSON transformations;
//! no filesystem or Ruby runtime needed, wasm-compatible.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::wire;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Transform a Markdown format-model `Document` (or an individual node /
/// array of nodes) JSON value into the CoreModel hub JSON value (Ruby
/// `ToCoreModel`).
pub fn md_to_core(format_model: &Value) -> Result<Value, String> {
    let mut result = match format_model {
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.push(md_to_core(item)?);
            }
            Value::Array(out)
        }
        Value::Object(map) if map.get("model").and_then(Value::as_str) == Some("Document") => {
            let mut core = ToCore.transform_document(format_model)?;
            postprocess_to_core(format_model, &mut core);
            core
        }
        Value::Object(_) => {
            let mut core = ToCore
                .transform_node(format_model)
                .ok_or_else(|| "unsupported Markdown model node".to_string())?;
            postprocess_to_core(format_model, &mut core);
            core
        }
        other => other.clone(),
    };
    crate::document_profile::assign(&mut result);
    Ok(result)
}

/// Transform a CoreModel hub JSON value into the Markdown format-model JSON
/// value (Ruby `FromCoreModel`). Refuses a document whose table cells hold
/// nested block content with `MDTBL001`, the Ruby
/// `Ceradoc::Markdown.guard_nested_table_cell_content!` policy.
pub fn md_from_core(core: &Value) -> Result<Value, String> {
    if let Value::Array(items) = core {
        let mut out = Vec::new();
        for item in items {
            out.push(md_from_core(item)?);
        }
        return Ok(Value::Array(out));
    }
    guard_nested_table_cell_content(core)?;
    let mut value = FromCore.transform_value(core).map(Res::into_value)?;
    postprocess_from_core(core, &mut value);
    Ok(value)
}

// ---------------------------------------------------------------------------
// CoreModel <-> Markdown postprocessing (Ruby `ToCoreModel` /
// `FromCoreModel` fix-ups, ceradoc #800, #801, #802)
// ---------------------------------------------------------------------------

/// The kramdown `{::comment}...{:/}` extension spelling recorded on a
/// CoreModel `CommentBlock` (`ToCoreModel::COMMENT_EXTENSION_DELIMITER`).
const COMMENT_EXTENSION_DELIMITER: &str = "{::comment}";

/// A model node's discriminator for `layer` (`core` uses `type`, the
/// format layers use `model`).
fn layer_node_model<'a>(layer: &str, value: &'a Value) -> Option<&'a str> {
    match layer {
        "core" => ctype(value),
        _ => model_of(value),
    }
}

/// The keys of `value` whose values are nested models or collections, in
/// the Ruby model's attribute declaration order (`Traversal.collect` walks
/// `node.class.attributes`). Unknown models fall back to the JSON keys
/// present.
fn traversal_child_keys(layer: &str, value: &Value) -> Vec<String> {
    let Some(map) = value.as_object() else {
        return Vec::new();
    };
    let mut keys: Vec<String> = Vec::new();
    if let Some(model) = layer_node_model(layer, value) {
        for name in wire::attr_names(layer, model) {
            let wire_name = wire::attribute_wire_name(layer, model, &name);
            if keys.contains(&wire_name) {
                continue;
            }
            if map
                .get(&wire_name)
                .is_some_and(|child| child.is_array() || child.is_object())
            {
                keys.push(wire_name);
            }
        }
    }
    let discriminator = if layer == "core" { "type" } else { "model" };
    for (key, child) in map {
        if key == discriminator || keys.contains(key) {
            continue;
        }
        if child.is_array() || child.is_object() {
            keys.push(key.clone());
        }
    }
    keys
}

/// Collect every model node matching `pred` in document order
/// (`Ceradoc::Markdown::Transform::Traversal.collect`).
fn collect_models<'a>(
    value: &'a Value,
    layer: &str,
    pred: &dyn Fn(&Value) -> bool,
    out: &mut Vec<&'a Value>,
) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_models(item, layer, pred, out);
            }
        }
        Value::Object(_) => {
            if pred(value) {
                out.push(value);
            }
            for key in traversal_child_keys(layer, value) {
                if let Some(child) = get(value, &key) {
                    collect_models(child, layer, pred, out);
                }
            }
        }
        _ => {}
    }
}

/// Visit every model node in document order, mutating it in place. The
/// callback returns `true` to stop descending into the node (a replacement
/// node's children are not visited — Ruby `replace_nodes` returns the
/// replacement directly).
fn walk_models<F>(value: &mut Value, layer: &str, visit: &mut F)
where
    F: FnMut(&mut Value) -> bool,
{
    match value {
        Value::Array(items) => {
            for item in items.iter_mut() {
                walk_models(item, layer, visit);
            }
        }
        Value::Object(_) => {
            let keys = traversal_child_keys(layer, value);
            if visit(value) {
                return;
            }
            for key in keys {
                if let Value::Object(map) = value {
                    if let Some(child) = map.get_mut(&key) {
                        walk_models(child, layer, visit);
                    }
                }
            }
        }
        _ => {}
    }
}

fn tally_remaining(contents: Vec<String>) -> Vec<(String, usize)> {
    let mut remaining: Vec<(String, usize)> = Vec::new();
    for content in contents {
        match remaining.iter_mut().find(|(key, _)| *key == content) {
            Some((_, count)) => *count += 1,
            None => remaining.push((content, 1)),
        }
    }
    remaining
}

fn take_remaining(remaining: &mut [(String, usize)], key: &str) -> bool {
    match remaining.iter_mut().find(|(name, _)| name == key) {
        Some((_, count)) if *count > 0 => {
            *count -= 1;
            true
        }
        _ => false,
    }
}

fn postprocess_to_core(format_model: &Value, core: &mut Value) {
    mark_comment_extensions(format_model, core);
    normalize_list_item_text(core);
}

/// Tag the CoreModel `CommentBlock`s that a kramdown `{::comment}`
/// extension produced with the raw delimiter marker, matching extension
/// contents to comment blocks in document order (#801).
fn mark_comment_extensions(format_model: &Value, core: &mut Value) {
    let mut extensions: Vec<&Value> = Vec::new();
    collect_models(
        format_model,
        "md",
        &|node| {
            model_of(node) == Some("Extension")
                && get(node, "name").and_then(Value::as_str) == Some("comment")
        },
        &mut extensions,
    );
    let contents: Vec<String> = extensions
        .iter()
        .map(|ext| str_or_empty(get(ext, "content")))
        .collect();
    if contents.is_empty() {
        return;
    }
    let mut remaining = tally_remaining(contents);
    walk_models(core, "core", &mut |node| {
        if ctype(node) == Some("CommentBlock") {
            let key = str_or_empty(get(node, "content"));
            if take_remaining(&mut remaining, &key) {
                if let Value::Object(map) = node {
                    map.insert(
                        "delimiter_type".to_string(),
                        sv(COMMENT_EXTENSION_DELIMITER),
                    );
                }
            }
        }
        false
    });
}

/// `*\t...` leaves the tab inside the item's inline text while the parser
/// trims the item content: align the leading whitespace so the item
/// re-serializes to the same child text (#800).
fn normalize_list_item_text(core: &mut Value) {
    walk_models(core, "core", &mut |node| {
        if ctype(node) == Some("ListItem") {
            normalize_list_item(node);
        }
        false
    });
}

fn normalize_list_item(node: &mut Value) {
    let (all_text, joined) = match get(node, "children") {
        Some(Value::Array(children)) if !children.is_empty() => {
            let all_text = children
                .iter()
                .all(|child| ctype(child) == Some("TextContent"));
            if !all_text {
                return;
            }
            let joined: String = children
                .iter()
                .map(|child| str_or_empty(get(child, "text")))
                .collect();
            (true, joined)
        }
        _ => return,
    };
    let _ = all_text;
    let content = str_or_empty(get(node, "content"));
    if joined == content {
        return;
    }
    let trimmed = joined.trim_start_matches(|c| c == ' ' || c == '\t');
    if trimmed != content {
        return;
    }
    let excess = joined.chars().count() - trimmed.chars().count();
    let mut remaining = excess;
    let Value::Object(map) = node else {
        return;
    };
    let Some(Value::Array(children)) = map.get_mut("children") else {
        return;
    };
    for child in children.iter_mut() {
        if remaining == 0 {
            break;
        }
        let text = str_or_empty(get(child, "text"));
        let take = remaining.min(text.chars().count());
        let rest: String = text.chars().skip(take).collect();
        if let Value::Object(child_map) = child {
            child_map.insert("text".to_string(), Value::String(rest));
        }
        remaining -= take;
    }
}

fn postprocess_from_core(core: &Value, md_model: &mut Value) {
    restore_extension_comments(core, md_model);
    protect_paragraph_continuations(md_model);
}

/// A kramdown `{::comment}` block keeps its extension spelling on the way
/// back to Markdown, so the re-parse yields the same CommentBlock instead
/// of the comment-suppression policy dropping it (#801).
fn restore_extension_comments(core: &Value, md_model: &mut Value) {
    let mut blocks: Vec<&Value> = Vec::new();
    collect_models(core, "core", &|node| ctype(node) == Some("CommentBlock"), &mut blocks);
    let marked: Vec<String> = blocks
        .iter()
        .filter(|block| {
            get(block, "delimiter_type").and_then(Value::as_str)
                == Some(COMMENT_EXTENSION_DELIMITER)
        })
        .map(|block| str_or_empty(get(block, "content")))
        .collect();
    if marked.is_empty() {
        return;
    }
    let mut remaining = tally_remaining(marked);
    walk_models(md_model, "md", &mut |node| {
        if model_of(node) == Some("Comment") {
            let key = str_or_empty(get(node, "text"));
            if take_remaining(&mut remaining, &key) {
                *node = md(
                    "Extension",
                    vec![("name", sv("comment")), ("content", sv(&key))],
                );
                return true;
            }
        }
        false
    });
}

/// The parser strips a paragraph continuation line's indentation; the
/// canonical form has to put it back on a line that would otherwise open a
/// new block on re-parse (#800, #802).
fn protect_paragraph_continuations(md_model: &mut Value) {
    walk_models(md_model, "md", &mut |node| {
        if model_of(node) == Some("Paragraph") {
            protect_paragraph(node);
        }
        false
    });
}

fn protect_paragraph(node: &mut Value) {
    let children_empty = match get(node, "children") {
        None | Some(Value::Null) => true,
        Some(Value::Array(children)) => children.is_empty(),
        Some(_) => false,
    };
    if !children_empty {
        return;
    }
    let text = match get(node, "text") {
        Some(Value::String(text)) => text.clone(),
        _ => return,
    };
    if !text.contains('\n') {
        return;
    }
    let protected = protect_lines(&text);
    if protected == text {
        return;
    }
    if let Value::Object(map) = node {
        map.insert("text".to_string(), Value::String(protected));
    }
}

/// Line starts the Markdown block grammar reads as a paragraph interrupt
/// (`FromCoreModel::PARAGRAPH_INTERRUPT_STARTS`).
fn paragraph_interrupt_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"\A {0,3}#{1,6}(?:[ \t]|\z)",      // ATX heading
            r"\A {0,3}(?:-[ \t]*){3,}\z",       // thematic break
            r"\A {0,3}(?:_[ \t]*){3,}\z",
            r"\A {0,3}(?:\*[ \t]*){3,}\z",
            r"\A {0,3}(?:`{3,}|~{3,})",         // fenced code
            r"\A {0,3}>",                       // block quote
            r"\A {0,3}\{::",                    // kramdown extension
            r"\A {0,3}\{[ \t]*:?[.#]",          // IAL (class / id)
            r"\A {0,3}\{[ \t]*:?[ \t]*[A-Za-z0-9_-]+[ \t]*[=:]", // IAL / ALD key
            r"\A {0,3}:{3}",                    // ::: extension block
            r"\A {0,3}[-*+] +",                 // unordered list marker
            r"\A {0,3}[1-9][0-9]*[.)] +",       // ordered list marker
            r"\A {0,3}: +",                     // definition marker
        ]
        .iter()
        .map(|pattern| Regex::new(pattern).expect("paragraph interrupt regex"))
        .collect()
    })
}

fn starts_paragraph_interrupt(line: &str) -> bool {
    paragraph_interrupt_patterns()
        .iter()
        .any(|pattern| pattern.is_match(line))
}

fn protect_lines(text: &str) -> String {
    let mut lines = ruby_split_newline_all(text);
    for line in lines.iter_mut().skip(1) {
        if starts_paragraph_interrupt(line) {
            *line = format!("    {line}");
        }
    }
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// Small JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

pub(crate) fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

pub(crate) fn model_of(v: &Value) -> Option<&str> {
    get(v, "model").and_then(Value::as_str)
}

pub(crate) fn ctype(v: &Value) -> Option<&str> {
    get(v, "type").and_then(Value::as_str)
}

pub(crate) fn as_array_or_empty<'a>(v: Option<&'a Value>) -> &'a [Value] {
    match v {
        Some(Value::Array(items)) => items.as_slice(),
        _ => &[],
    }
}

pub(crate) fn str_or_empty(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        None | Some(Value::Null) => String::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|x| str_or_empty(Some(x)))
            .collect::<Vec<_>>()
            .join(""),
        Some(Value::Object(_)) => String::new(),
    }
}

pub(crate) fn sv(s: &str) -> Value {
    Value::String(s.to_string())
}

pub(crate) fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

fn is_ruby_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

/// Ruby `String#strip` (ASCII whitespace + NUL).
pub(crate) fn ruby_strip(s: &str) -> String {
    s.trim_matches(|c: char| c == '\0' || is_ruby_ws(c))
        .to_string()
}

pub(crate) fn ruby_rstrip(s: &str) -> String {
    s.trim_end_matches(|c: char| c == '\0' || is_ruby_ws(c))
        .to_string()
}

/// Ruby `String#chomp` (one trailing record separator).
pub(crate) fn ruby_chomp(s: &str) -> String {
    if let Some(stripped) = s.strip_suffix("\r\n") {
        stripped.to_string()
    } else if let Some(stripped) = s.strip_suffix('\n') {
        stripped.to_string()
    } else if let Some(stripped) = s.strip_suffix('\r') {
        stripped.to_string()
    } else {
        s.to_string()
    }
}

/// Ruby `String#lines` keeping line terminators.
pub(crate) fn ruby_lines(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        if ch == '\n' {
            let end = idx + ch.len_utf8();
            out.push(s[start..end].to_string());
            start = end;
        }
    }
    if start < s.len() {
        out.push(s[start..].to_string());
    }
    out
}

pub(crate) fn ruby_split_literal(s: &str, sep: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = s.split(sep).map(str::to_string).collect();
    while parts.last().map(|p| p.is_empty()).unwrap_or(false) {
        parts.pop();
    }
    parts
}

/// Ruby `String#split("\n", -1)`.
pub(crate) fn ruby_split_newline_all(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split('\n').map(str::to_string).collect()
}

fn core(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), v);
    }
    wire::materialize("core", model, &map)
}

fn md(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), v);
    }
    wire::materialize("md", model, &map)
}

// ---------------------------------------------------------------------------
// Edge / reference address helpers
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub(crate) struct Address {
    scheme: &'static str,
    target: String,
    fragment: Option<String>,
    scope: Option<String>,
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub(crate) enum SchemeHint {
    Url,
    Path,
    Anchor,
}

fn url_matches(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    let bytes = raw.as_bytes();
    if !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    let mut i = 1usize;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'+' | b'-' | b'.'))
    {
        i += 1;
    }
    if raw[i..].starts_with("://") {
        let rest = &raw[i + 3..];
        let before_hash = rest.split('#').next().unwrap_or("");
        !before_hash.is_empty()
    } else {
        false
    }
}

fn parse_url(raw: &str) -> Option<Address> {
    if !url_matches(raw) {
        return None;
    }
    let scheme_end = raw.find("://")?;
    let scheme = &raw[..scheme_end];
    let rest = &raw[scheme_end + 3..];
    let (body, fragment) = match rest.find('#') {
        Some(pos) => (&rest[..pos], Some(rest[pos + 1..].to_string())),
        None => (rest, None),
    };
    Some(Address {
        scheme: "url",
        target: format!("{scheme}://{body}"),
        fragment,
        scope: None,
    })
}

fn compile_doi(raw: &str) -> Option<(String, Option<String>)> {
    if !raw.starts_with("10.") {
        return None;
    }
    let rest = &raw[3..];
    let slash = rest.find('/')?;
    let digits = &rest[..slash];
    if digits.len() < 4 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let after = &rest[slash + 1..];
    let (body, fragment) = match after.find('#') {
        Some(pos) => (&after[..pos], Some(after[pos + 1..].to_string())),
        None => (after, None),
    };
    if body.is_empty() || body.chars().any(|c| c.is_whitespace()) {
        return None;
    }
    Some((format!("10.{digits}/{body}"), fragment))
}

impl Address {
    fn doi(raw: &str) -> Option<Address> {
        let (target, fragment) = compile_doi(raw)?;
        Some(Address {
            scheme: "doi",
            target,
            fragment,
            scope: None,
        })
    }
}

fn parse_isbn_body(raw: &str) -> Option<Address> {
    let lower = raw.to_ascii_lowercase();
    let body = if lower.starts_with("isbn") {
        let mut idx = 4usize;
        let bytes = raw.as_bytes();
        while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx == 4 {
            raw
        } else {
            &raw[idx..]
        }
    } else {
        raw
    };
    let chars: Vec<char> = body.chars().collect();
    if chars.len() < 9 || chars.len() > 17 {
        return None;
    }
    if !chars[0].is_ascii_digit() {
        return None;
    }
    if !chars[1..]
        .iter()
        .all(|c| c.is_ascii_digit() || *c == '-' || *c == 'x' || *c == 'X')
    {
        return None;
    }
    Some(Address {
        scheme: "isbn",
        target: body.to_string(),
        fragment: None,
        scope: None,
    })
}

fn parse_scoped(raw: &str) -> Option<Address> {
    let colon = raw.find(':')?;
    let scope = &raw[..colon];
    let mut chars = scope.chars();
    if !chars.next()?.is_ascii_uppercase() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '-') {
        return None;
    }
    let rest = &raw[colon + 1..];
    let (body, fragment) = match rest.find('#') {
        Some(pos) => (&rest[..pos], Some(rest[pos + 1..].to_string())),
        None => (rest, None),
    };
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit() || c == ':') {
        return None;
    }
    Some(Address {
        scheme: "scoped_path",
        target: body.to_string(),
        fragment,
        scope: Some(scope.to_string()),
    })
}

fn doc_id_matches(id_part: &str) -> bool {
    if id_part.is_empty() {
        return false;
    }
    let mut chars = id_part.chars();
    let first = chars.next().unwrap();
    if !first.is_ascii_uppercase() {
        return false;
    }
    chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '-')
        && id_part.chars().any(|c| c.is_ascii_digit())
}

fn path_matches(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    if raw.contains('/') {
        return true;
    }
    let id_part = raw.split('#').next().unwrap_or("");
    doc_id_matches(id_part)
}

fn anchor_matches(raw: &str) -> bool {
    if raw.is_empty() || raw == "#" {
        return false;
    }
    if raw.starts_with('#') {
        return true;
    }
    raw.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
}

fn parse_path(raw: &str) -> Option<Address> {
    if raw.is_empty() {
        return None;
    }
    let (body, fragment) = match raw.find('#') {
        Some(pos) => {
            let frag = &raw[pos + 1..];
            (
                &raw[..pos],
                if frag.is_empty() {
                    None
                } else {
                    Some(frag.to_string())
                },
            )
        }
        None => (raw, None),
    };
    Some(Address {
        scheme: "path",
        target: body.to_string(),
        fragment,
        scope: None,
    })
}

fn parse_anchor(raw: &str) -> Address {
    Address {
        scheme: "anchor",
        target: raw.strip_prefix('#').unwrap_or(raw).to_string(),
        fragment: None,
        scope: None,
    }
}

pub(crate) fn parse_address(raw: &str, hint: Option<SchemeHint>) -> Option<Address> {
    match hint {
        None => {
            if url_matches(raw) {
                parse_url(raw)
            } else if !raw.is_empty() && compile_doi(raw).is_some() {
                Address::doi(raw)
            } else if !raw.is_empty() && parse_isbn_body(raw).is_some() {
                parse_isbn_body(raw)
            } else if !raw.is_empty() && parse_scoped(raw).is_some() {
                parse_scoped(raw)
            } else if path_matches(raw) {
                parse_path(raw)
            } else if anchor_matches(raw) {
                Some(parse_anchor(raw))
            } else {
                None
            }
        }
        Some(SchemeHint::Url) => parse_url(raw),
        Some(SchemeHint::Path) => parse_path(raw),
        Some(SchemeHint::Anchor) => Some(parse_anchor(raw)),
    }
}

pub(crate) fn xref_hint(raw: &str) -> SchemeHint {
    if url_matches(raw) {
        SchemeHint::Url
    } else if raw.contains('#') && !raw.starts_with('#') {
        SchemeHint::Path
    } else {
        SchemeHint::Anchor
    }
}

pub(crate) fn address_to_value(address: &Address) -> Value {
    let mut map = Map::new();
    map.insert("scheme".to_string(), sv(address.scheme));
    if !address.target.is_empty() {
        map.insert("target".to_string(), sv(&address.target));
    }
    if let Some(fragment) = &address.fragment {
        if !fragment.is_empty() {
            map.insert("fragment".to_string(), sv(fragment));
        }
    }
    if let Some(scope) = &address.scope {
        if !scope.is_empty() {
            map.insert("scope".to_string(), sv(scope));
        }
    }
    Value::Object(map)
}

fn link_options() -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), sv("LinkOptions"));
    Value::Object(map)
}

pub(crate) fn navigation_options() -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), sv("NavigationOptions"));
    Value::Object(map)
}

pub(crate) fn citation_options() -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), sv("CitationOptions"));
    Value::Object(map)
}

fn image_ref_options(alt: Option<&str>) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), sv("ImageRefOptions"));
    if let Some(alt) = alt {
        if !alt.is_empty() {
            map.insert("alt_text".to_string(), sv(alt));
        }
    }
    Value::Object(map)
}

fn build_edge(
    kind: &str,
    address: Value,
    source_id: Option<&str>,
    label: Option<&str>,
    options: Value,
) -> Value {
    let mut map = Map::new();
    map.insert("kind".to_string(), sv(kind));
    map.insert("address".to_string(), address);
    if let Some(source_id) = source_id {
        if !source_id.is_empty() {
            map.insert("source_id".to_string(), sv(source_id));
        }
    }
    if let Some(label) = label {
        if !label.is_empty() {
            map.insert("label".to_string(), sv(label));
        }
    }
    map.insert("options".to_string(), options);
    Value::Object(map)
}

pub(crate) fn derive_link_edges(target: Option<&Value>, content: &str) -> Vec<Value> {
    let Some(target) = target else {
        return Vec::new();
    };
    if target.is_null() {
        return Vec::new();
    }
    let raw = str_or_empty(Some(target));
    if raw.is_empty() {
        return Vec::new();
    }
    let Some(address) = parse_address(&raw, None) else {
        return Vec::new();
    };
    let label = if content.is_empty() {
        None
    } else {
        Some(content)
    };
    vec![build_edge(
        "link",
        address_to_value(&address),
        None,
        label,
        link_options(),
    )]
}

pub(crate) fn derive_xref_edges(target: &str, content: &str) -> Vec<Value> {
    if target.is_empty() {
        return Vec::new();
    }
    let hint = xref_hint(target);
    let Some(address) = parse_address(target, Some(hint)) else {
        return Vec::new();
    };
    let label = if content.is_empty() {
        None
    } else {
        Some(content)
    };
    vec![build_edge(
        "navigation",
        address_to_value(&address),
        None,
        label,
        navigation_options(),
    )]
}

/// `CoreModel::LinkElement#derive_edge` for a `\url{…}`/`\href{…}{…}`
/// reference: the label is the run's flat text.
pub(crate) fn derive_selagraph_link_edges(target: &str, content: &str) -> Vec<Value> {
    if target.is_empty() {
        return Vec::new();
    }
    let Some(address) = parse_address(target, None) else {
        return Vec::new();
    };
    let label = if content.is_empty() {
        None
    } else {
        Some(content)
    };
    vec![build_edge(
        "link",
        address_to_value(&address),
        None,
        label,
        link_options(),
    )]
}

/// `CoreModel::Image#derive_edge` for a Selagraph block image: a file-like
/// source is a path and a URL stays a URL; the alt text is the label and
/// rides in the options as well.
pub(crate) fn derive_selagraph_image_edges(
    src: Option<&str>,
    alt: Option<&str>,
    id: Option<&str>,
) -> Vec<Value> {
    let Some(src) = src else {
        return Vec::new();
    };
    if src.is_empty() {
        return Vec::new();
    }
    let hint = if url_matches(src) {
        SchemeHint::Url
    } else {
        SchemeHint::Path
    };
    let Some(address) = parse_address(src, Some(hint)) else {
        return Vec::new();
    };
    let label = alt.filter(|alt| !alt.is_empty());
    vec![build_edge(
        "image_ref",
        address_to_value(&address),
        id,
        label,
        image_ref_options(label),
    )]
}

/// `CoreModel::CrossReferenceElement#derive_edge` for a Selagraph
/// `<<target>>` / `<<target,locality>>` reference: bare targets are
/// document-internal anchors, and a locality turns the edge into a citation
/// whose locator rides on `Address#fragment`.
pub(crate) fn derive_selagraph_xref_edges(
    target: &str,
    locality: Option<&str>,
) -> Vec<Value> {
    if target.is_empty() {
        return Vec::new();
    }
    let hint = xref_hint(target);
    let Some(mut address) = parse_address(target, Some(hint)) else {
        return Vec::new();
    };
    let label = if target.is_empty() {
        None
    } else {
        Some(target)
    };
    match locality {
        Some(locality) if !locality.is_empty() => {
            address.fragment = Some(locality.to_string());
            vec![build_edge(
                "citation",
                address_to_value(&address),
                None,
                label,
                citation_options(),
            )]
        }
        _ => vec![build_edge(
            "navigation",
            address_to_value(&address),
            None,
            label,
            navigation_options(),
        )],
    }
}

pub(crate) fn derive_citation_edges(keys: &[String], locator: Option<&str>) -> Vec<Value> {
    let Some(key) = keys.first() else {
        return Vec::new();
    };
    if key.is_empty() {
        return Vec::new();
    }
    let Some(mut address) = parse_address(key, Some(SchemeHint::Anchor)) else {
        return Vec::new();
    };
    if let Some(locator) = locator {
        if !locator.is_empty() {
            address.fragment = Some(locator.to_string());
        }
    }
    vec![build_edge(
        "citation",
        address_to_value(&address),
        None,
        Some(key.as_str()),
        citation_options(),
    )]
}

fn derive_image_edges(src: Option<&Value>, alt: &str) -> Vec<Value> {
    let Some(src) = src else {
        return Vec::new();
    };
    if src.is_null() {
        return Vec::new();
    }
    let raw = str_or_empty(Some(src));
    if raw.is_empty() {
        return Vec::new();
    }
    let hint = if url_matches(&raw) {
        SchemeHint::Url
    } else {
        SchemeHint::Path
    };
    let Some(address) = parse_address(&raw, Some(hint)) else {
        return Vec::new();
    };
    let label = if alt.is_empty() { None } else { Some(alt) };
    vec![build_edge(
        "image_ref",
        address_to_value(&address),
        None,
        label,
        image_ref_options(Some(alt)),
    )]
}

// ---------------------------------------------------------------------------
// CoreModel flat_text / renderable_content
// ---------------------------------------------------------------------------

fn is_inline_core_type(t: &str) -> bool {
    matches!(
        t,
        "InlineElement"
            | "BoldElement"
            | "ItalicElement"
            | "MonospaceElement"
            | "UnderlineElement"
            | "StrikethroughElement"
            | "SubscriptElement"
            | "SuperscriptElement"
            | "HighlightElement"
            | "LinkElement"
            | "CrossReferenceElement"
            | "CitationElement"
            | "StemElement"
            | "FootnoteElement"
            | "HardLineBreakElement"
            | "TextElement"
            | "SpanElement"
            | "TermElement"
            | "LineBreakElement"
    )
}

fn is_block_like_type(t: &str) -> bool {
    matches!(
        t,
        "Block"
            | "AbstractBlock"
            | "AnnotationBlock"
            | "CommentBlock"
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
            | "VerseBlock"
    )
}

fn is_structural_type(t: &str) -> bool {
    matches!(
        t,
        "StructuralElement"
            | "DocumentElement"
            | "SectionElement"
            | "HeaderElement"
            | "PreambleElement"
    )
}

fn is_block_or_structural(v: &Value) -> bool {
    match ctype(v) {
        Some(t) => is_block_like_type(t) || is_structural_type(t),
        None => false,
    }
}

// ---------------------------------------------------------------------------
// GFM table-cell policy (Ruby `Ceradoc::Markdown.guard_nested_table_cell_content!`)
// ---------------------------------------------------------------------------

/// The `MDTBL001` diagnostic, worded exactly as the Ruby policy error.
pub const MDTBL001: &str = "MDTBL001: Markdown table cells cannot represent nested block content";

/// A CoreModel cell child a GFM table cell cannot carry: a structural
/// element, a `Block` subclass, `ListBlock`, `Table` or `Image` (Ruby
/// `Ceradoc::Markdown.block_cell_child?`).
fn is_block_cell_child(child: &Value) -> bool {
    match ctype(child) {
        Some(t) => {
            is_block_like_type(t)
                || is_structural_type(t)
                || matches!(t, "ListBlock" | "Table" | "Image")
        }
        None => false,
    }
}

/// Whether any cell of this CoreModel `Table` carries nested block
/// content (Ruby `Ceradoc::Markdown.nested_table_cell_content?`, which
/// reports the same cells for the table it is walking).
fn nested_table_cell_content(table: &Value) -> bool {
    as_array_or_empty(get(table, "rows")).iter().any(|row| {
        as_array_or_empty(get(row, "cells")).iter().any(|cell| {
            as_array_or_empty(get(cell, "children"))
                .iter()
                .any(is_block_cell_child)
        })
    })
}

/// Refuse a CoreModel document whose table cells hold nested block
/// content (`MDTBL001`), mirroring Ruby
/// `Ceradoc::Markdown.guard_nested_table_cell_content!`, which guards the
/// whole document before serializing. Walking the tree here (rather than
/// only where a table is transformed) also catches a table nested inside
/// a block whose children are flattened by the transform.
fn guard_nested_table_cell_content(value: &Value) -> Result<(), String> {
    match value {
        Value::Array(items) => {
            for item in items {
                guard_nested_table_cell_content(item)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            if ctype(value) == Some("Table") && nested_table_cell_content(value) {
                return Err(MDTBL001.to_string());
            }
            for child in map.values() {
                guard_nested_table_cell_content(child)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn is_core_children_content_type(t: &str) -> bool {
    is_block_like_type(t) || matches!(t, "ListItem" | "TableCell") || is_inline_core_type(t)
}

enum RenderableContent {
    Content,
    Children(Vec<Value>),
}

fn core_renderable_content(v: &Value) -> RenderableContent {
    let children: Vec<Value> = match get(v, "children") {
        Some(Value::Array(items)) if !items.is_empty() => items.clone(),
        _ => return RenderableContent::Content,
    };
    let content = get(v, "content");
    let content_truthy = matches!(content, Some(c) if !c.is_null());
    let all_text = children.iter().all(|c| ctype(c) == Some("TextContent"));
    if content_truthy && all_text {
        return RenderableContent::Content;
    }
    RenderableContent::Children(children)
}

fn core_extract_child_text(child: &Value) -> String {
    match child {
        Value::String(s) => s.clone(),
        Value::Object(_) => match ctype(child) {
            Some("TextContent") => str_or_empty(get(child, "text")),
            Some(_) => core_flat_text(child),
            None => String::new(),
        },
        Value::Null => String::new(),
        other => str_or_empty(Some(other)),
    }
}

fn flatten_child_list(items: &[Value]) -> String {
    items
        .iter()
        .map(core_extract_child_text)
        .collect::<Vec<_>>()
        .join("")
}

/// Flat text of a CoreModel inline: the canonical `content` field when
/// set, else the flattened `children` / `nested_elements` subtree.
fn inline_element_text(v: &Value) -> String {
    let content = str_or_empty(get(v, "content"));
    if !content.is_empty() {
        return content;
    }
    let children = as_array_or_empty(get(v, "children"));
    if !children.is_empty() {
        return flatten_child_list(children);
    }
    flatten_child_list(as_array_or_empty(get(v, "nested_elements")))
}

fn core_flat_text(v: &Value) -> String {
    let Some(t) = ctype(v) else {
        return String::new();
    };
    match t {
        "TextContent" => str_or_empty(get(v, "text")),
        "LinkElement" => format!(
            "{}{}",
            str_or_empty(get(v, "content")),
            str_or_empty(get(v, "target"))
        ),
        "Image" => format!(
            "{}{}",
            str_or_empty(get(v, "alt")),
            str_or_empty(get(v, "src"))
        ),
        _ => {
            if is_core_children_content_type(t) {
                match core_renderable_content(v) {
                    RenderableContent::Content => str_or_empty(get(v, "content")),
                    RenderableContent::Children(children) => flatten_child_list(&children),
                }
            } else {
                String::new()
            }
        }
    }
}

fn core_plain_length(v: &Value) -> usize {
    match v {
        Value::String(s) => s.chars().count(),
        Value::Object(_) if ctype(v) == Some("TextContent") => {
            str_or_empty(get(v, "text")).chars().count()
        }
        _ => core_flat_text(v).chars().count(),
    }
}

// ---------------------------------------------------------------------------
// Minimal YAML frontmatter parser / emitter (pure Rust, wasm-safe)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum YamlVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Date(String),
    Time(String),
    Seq(Vec<YamlVal>),
    Map(Vec<(String, YamlVal)>),
}

fn unescape_double_quoted(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn unquote_yaml_key(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        unescape_double_quoted(&s[1..s.len() - 1])
    } else if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        s[1..s.len() - 1].replace("''", "'")
    } else {
        s.to_string()
    }
}

fn yaml_scalar(raw: &str) -> YamlVal {
    let s = raw.trim();
    if s.is_empty() {
        return YamlVal::Null;
    }
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        return YamlVal::Str(unescape_double_quoted(&s[1..s.len() - 1]));
    }
    if s.len() >= 2 && s.starts_with('\'') && s.ends_with('\'') {
        return YamlVal::Str(s[1..s.len() - 1].replace("''", "'"));
    }
    match s {
        "~" | "null" | "Null" | "NULL" => return YamlVal::Null,
        "true" | "True" | "TRUE" => return YamlVal::Bool(true),
        "false" | "False" | "FALSE" => return YamlVal::Bool(false),
        _ => {}
    }
    let is_int = {
        let t = s.strip_prefix(['+', '-']).unwrap_or(s);
        !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
    };
    if is_int {
        if let Ok(n) = s.parse::<i64>() {
            return YamlVal::Int(n);
        }
    }
    let has_dot_or_exp = s.contains('.') || s.contains('e') || s.contains('E');
    if has_dot_or_exp
        && s.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
    {
        if let Ok(f) = s.parse::<f64>() {
            return YamlVal::Float(f);
        }
    }
    if let Some(time) = parse_yaml_timestamp(s) {
        return YamlVal::Time(time);
    }
    let bytes = s.as_bytes();
    if bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    {
        return YamlVal::Date(s.to_string());
    }
    YamlVal::Str(s.to_string())
}

struct YamlLine {
    indent: usize,
    text: String,
}

fn is_yaml_seq_line(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

fn split_yaml_map_entry(text: &str) -> Option<(&str, &str)> {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if ch == '\'' && !in_double {
            in_single = !in_single;
        } else if ch == '"' && !in_single {
            in_double = !in_double;
        } else if ch == ':' && !in_single && !in_double {
            let after = &text[i + 1..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return Some((&text[..i], after));
            }
        }
        i += 1;
    }
    None
}

/// Parse a YAML timestamp (`YYYY-MM-DD HH:MM:SS [+-]HHMM` / ISO 8601)
/// into the canonical ISO string (`2018-08-24T20:37:38+07:00`).
fn parse_yaml_timestamp(raw: &str) -> Option<String> {
    let s = raw.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    for (index, byte) in bytes.iter().enumerate() {
        if index == 4 || index == 7 || index == 10 || index == 13 || index == 16 {
            continue;
        }
        if index < 19 && !byte.is_ascii_digit() {
            return None;
        }
    }
    let date = &s[..10];
    let time = &s[11..19];
    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        rest = &after_dot[digits..];
    }
    let offset_raw = rest.trim();
    let offset = if offset_raw.is_empty() {
        String::new()
    } else {
        let normalized = offset_raw.strip_prefix(' ').unwrap_or(offset_raw);
        let normalized = normalized.strip_prefix('+').map(|v| format!("+{v}")).unwrap_or_else(|| normalized.to_string());
        if normalized.len() == 5 && normalized.as_bytes()[3].is_ascii_digit() {
            format!("{}:{}", &normalized[..3], &normalized[3..])
        } else if normalized.len() == 6 && normalized.as_bytes()[3] == b':' {
            normalized
        } else {
            return None;
        }
    };
    Some(format!("{date}T{time}{offset}"))
}

fn parse_block_scalar(lines: &[YamlLine], idx: &mut usize, parent_indent: usize, header: &str) -> YamlVal {
    let folded = header.starts_with('>');
    let strip = header.ends_with('-');
    let mut parts: Vec<String> = Vec::new();
    let mut content_indent: Option<usize> = None;
    while *idx < lines.len() && lines[*idx].indent > parent_indent {
        let indent = lines[*idx].indent;
        let base = *content_indent.get_or_insert(indent);
        let text = lines[*idx].text.clone();
        *idx += 1;
        if indent >= base {
            parts.push(text.trim().to_string());
        }
    }
    let value = if folded {
        let mut out = String::new();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                if part.is_empty() || parts[i - 1].is_empty() {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
            out.push_str(part);
        }
        out
    } else {
        parts.join("\n")
    };
    let value = if strip {
        value.trim_end_matches('\n').to_string()
    } else {
        format!("{value}\n")
    };
    YamlVal::Str(value)
}

fn parse_yaml_mapping(
    lines: &[YamlLine],
    idx: &mut usize,
    indent: usize,
    first: Option<String>,
) -> YamlVal {
    let mut entries = Vec::new();
    let mut pending = first;
    loop {
        let text = if let Some(text) = pending.take() {
            text
        } else {
            if *idx >= lines.len() || lines[*idx].indent != indent {
                break;
            }
            if is_yaml_seq_line(&lines[*idx].text) {
                break;
            }
            let text = lines[*idx].text.clone();
            *idx += 1;
            text
        };
        let Some((key_part, after)) = split_yaml_map_entry(&text) else {
            continue;
        };
        let key = unquote_yaml_key(key_part);
        let value_part = after.trim_start();
        let value = if value_part.is_empty() {
            if *idx < lines.len()
                && (lines[*idx].indent > indent
                    || (lines[*idx].indent == indent && is_yaml_seq_line(&lines[*idx].text)))
            {
                let next_indent = lines[*idx].indent;
                parse_yaml_block(lines, idx, next_indent)
            } else {
                YamlVal::Null
            }
        } else if value_part.starts_with('>') || value_part.starts_with('|') {
            parse_block_scalar(lines, idx, indent, value_part)
        } else {
            yaml_scalar(value_part)
        };
        entries.push((key, value));
    }
    YamlVal::Map(entries)
}

fn parse_yaml_sequence(lines: &[YamlLine], idx: &mut usize, indent: usize) -> YamlVal {
    let mut items = Vec::new();
    while *idx < lines.len() && lines[*idx].indent == indent && is_yaml_seq_line(&lines[*idx].text) {
        let line_text = lines[*idx].text.clone();
        let rest = if line_text == "-" {
            ""
        } else {
            line_text[1..].trim_start()
        };
        *idx += 1;
        if rest.is_empty() {
            if *idx < lines.len() && lines[*idx].indent > indent {
                let next_indent = lines[*idx].indent;
                items.push(parse_yaml_block(lines, idx, next_indent));
            } else {
                items.push(YamlVal::Null);
            }
        } else if split_yaml_map_entry(rest).is_some() {
            let map_indent = indent + 2;
            items.push(parse_yaml_mapping(lines, idx, map_indent, Some(rest.to_string())));
        } else if rest.starts_with('>') || rest.starts_with('|') {
            items.push(parse_block_scalar(lines, idx, indent, rest));
        } else {
            items.push(yaml_scalar(rest));
        }
    }
    YamlVal::Seq(items)
}

fn parse_yaml_block(lines: &[YamlLine], idx: &mut usize, indent: usize) -> YamlVal {
    if *idx >= lines.len() || lines[*idx].indent < indent {
        return YamlVal::Null;
    }
    let actual_indent = lines[*idx].indent;
    if is_yaml_seq_line(&lines[*idx].text) {
        return parse_yaml_sequence(lines, idx, actual_indent);
    }
    parse_yaml_mapping(lines, idx, actual_indent, None)
}

fn parse_frontmatter_yaml(text: &str) -> Option<YamlVal> {
    let mut lines = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed_start = line.trim_start_matches(' ');
        if trimmed_start.is_empty() || trimmed_start.starts_with('#') {
            continue;
        }
        let indent = line.len() - trimmed_start.len();
        if line[..indent].contains('\t') {
            return None;
        }
        lines.push(YamlLine {
            indent,
            text: trimmed_start.to_string(),
        });
    }
    if lines.is_empty() {
        return Some(YamlVal::Null);
    }
    let mut idx = 0usize;
    let first_indent = lines[0].indent;
    Some(parse_yaml_block(&lines, &mut idx, first_indent))
}

fn fm_value(node: &YamlVal) -> Value {
    match node {
        YamlVal::Null => core("FrontmatterValue", vec![("value_type", sv("nil"))]),
        YamlVal::Bool(b) => core(
            "FrontmatterValue",
            vec![
                ("value_type", sv("boolean")),
                ("boolean_value", Value::Bool(*b)),
            ],
        ),
        YamlVal::Int(n) => core(
            "FrontmatterValue",
            vec![
                ("value_type", sv("integer")),
                ("integer_value", Value::Number((*n).into())),
            ],
        ),
        YamlVal::Float(f) => match serde_json::Number::from_f64(*f) {
            Some(number) => core(
                "FrontmatterValue",
                vec![
                    ("value_type", sv("float")),
                    ("float_value", Value::Number(number)),
                ],
            ),
            None => core("FrontmatterValue", vec![("value_type", sv("nil"))]),
        },
        YamlVal::Str(s) => core(
            "FrontmatterValue",
            vec![("value_type", sv("string")), ("string_value", sv(s))],
        ),
        YamlVal::Date(s) => core(
            "FrontmatterValue",
            vec![("value_type", sv("date")), ("date_value", sv(s))],
        ),
        YamlVal::Time(s) => core(
            "FrontmatterValue",
            vec![("value_type", sv("time")), ("time_value", sv(s))],
        ),
        YamlVal::Seq(items) => {
            let mapped: Vec<Value> = items.iter().map(fm_value).collect();
            core(
                "FrontmatterValue",
                vec![("value_type", sv("array")), ("items", Value::Array(mapped))],
            )
        }
        YamlVal::Map(entries) => {
            let mapped: Vec<Value> = entries
                .iter()
                .map(|(key, value)| {
                    core(
                        "FrontmatterEntry",
                        vec![("key", sv(key)), ("value", fm_value(value))],
                    )
                })
                .collect();
            core(
                "FrontmatterValue",
                vec![("value_type", sv("map")), ("entries", Value::Array(mapped))],
            )
        }
    }
}

fn yaml_val_to_string(node: &YamlVal) -> String {
    match node {
        YamlVal::Null => String::new(),
        YamlVal::Bool(b) => b.to_string(),
        YamlVal::Int(n) => n.to_string(),
        YamlVal::Float(f) => f.to_string(),
        YamlVal::Str(s) | YamlVal::Date(s) | YamlVal::Time(s) => s.clone(),
        _ => String::new(),
    }
}

/// Parse a YAML frontmatter body into a plain JSON value with the
/// wasm-safe Markdown frontmatter parser (the CHAM hook's wasm lane uses
/// this in place of the native `yaml` module).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn parse_yaml_json(text: &str) -> Option<Value> {
    let node = parse_frontmatter_yaml(text)?;
    Some(yaml_val_to_json(&node))
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn yaml_val_to_json(node: &YamlVal) -> Value {
    match node {
        YamlVal::Null => Value::Null,
        YamlVal::Bool(flag) => Value::Bool(*flag),
        YamlVal::Int(n) => Value::Number((*n).into()),
        YamlVal::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        YamlVal::Str(s) | YamlVal::Date(s) | YamlVal::Time(s) => Value::String(s.clone()),
        YamlVal::Seq(items) => Value::Array(items.iter().map(yaml_val_to_json).collect()),
        YamlVal::Map(entries) => {
            let mut map = serde_json::Map::new();
            for (key, item) in entries {
                map.insert(key.clone(), yaml_val_to_json(item));
            }
            Value::Object(map)
        }
    }
}

pub(crate) fn frontmatter_block_from_yaml(text: &str) -> Value {
    let Some(YamlVal::Map(entries)) = parse_frontmatter_yaml(text) else {
        return core("FrontmatterBlock", vec![]);
    };
    let mut schema: Option<String> = None;
    let mut fm_entries: Vec<Value> = Vec::new();
    for (key, value) in entries {
        if key == "$schema" {
            schema = match value {
                YamlVal::Null => None,
                other => Some(yaml_val_to_string(&other)),
            };
            continue;
        }
        fm_entries.push(core(
            "FrontmatterEntry",
            vec![("key", sv(&key)), ("value", fm_value(&value))],
        ));
    }
    let mut pairs: Vec<(&str, Value)> = Vec::new();
    if let Some(schema) = schema {
        pairs.push(("schema", sv(&schema)));
    }
    pairs.push(("entries", Value::Array(fm_entries)));
    core("FrontmatterBlock", pairs)
}

fn frontmatter_to_yaml(block: &Value) -> String {
    crate::adoc_serialize::core_frontmatter_to_yaml(block).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// ToCoreModel: Markdown format-model -> CoreModel hub
// ---------------------------------------------------------------------------

struct ToCore;

impl ToCore {
    fn transform_document(&self, doc: &Value) -> Result<Value, String> {
        let blocks = as_array_or_empty(get(doc, "blocks"));
        let mut children: Vec<Value> = Vec::new();
        let mut pending_attrs: Vec<Value> = Vec::new();
        for block in blocks {
            if model_of(block) == Some("AttributeList") {
                let attrs = element_attributes_from(block, true);
                if let Some(last) = children.last_mut() {
                    set_id_from_element_attributes(last, &attrs);
                    attach_element_attributes(last, attrs);
                } else {
                    // A leading IAL (no preceding block) applies to the
                    // following block.
                    pending_attrs.extend(attrs);
                }
                continue;
            }
            let Some(mut node) = self.transform_node(block) else {
                continue;
            };
            if !pending_attrs.is_empty() {
                let pending = std::mem::take(&mut pending_attrs);
                set_id_from_element_attributes(&mut node, &pending);
                attach_element_attributes(&mut node, pending);
            }
            if model_of(block) != Some("ExtensionBlock") {
                let attrs = element_attributes_from(block, false);
                attach_element_attributes(&mut node, attrs);
            }
            children.push(node);
        }
        if let Some(Value::String(text)) = get(doc, "frontmatter") {
            if !ruby_strip(text).is_empty() {
                children.insert(0, frontmatter_block_from_yaml(text));
            }
        }
        let title = match blocks.first() {
            Some(first) if model_of(first) == Some("Heading") => {
                Some(extract_text(get(first, "text").unwrap_or(&Value::Null)))
            }
            _ => None,
        };
        let mut pairs: Vec<(&str, Value)> = Vec::new();
        if let Some(id) = get(doc, "id") {
            if !id.is_null() {
                pairs.push(("id", sv(&str_or_empty(Some(id)))));
            }
        }
        if let Some(title) = title {
            pairs.push(("title", sv(&title)));
        }
        pairs.push(("children", Value::Array(children)));
        Ok(core("DocumentElement", pairs))
    }

    fn transform_node(&self, v: &Value) -> Option<Value> {
        let model = model_of(v).unwrap_or("");
        match model {
            "Text" => Some(self.transform_text_content(v)),
            "Heading" => Some(self.transform_heading(v)),
            "Paragraph" => Some(self.transform_paragraph(v)),
            "CodeBlock" => Some(self.transform_code_block(v)),
            "Blockquote" => Some(self.transform_blockquote(v)),
            "List" => Some(self.transform_list(v)),
            "DefinitionList" => Some(self.transform_definition_list(v)),
            "Table" => Some(self.transform_table(v)),
            "Image" => Some(self.transform_image(v)),
            "Link" => Some(self.transform_link(v)),
            "Emphasis" => Some(self.transform_inline(v, "italic")),
            "Strong" => Some(self.transform_inline(v, "bold")),
            "Code" => Some(self.transform_inline(v, "monospace")),
            "Highlight" => Some(self.transform_inline(v, "highlight")),
            "Strikethrough" => Some(self.transform_inline(v, "strikethrough")),
            "Subscript" => Some(self.transform_inline(v, "subscript")),
            "Superscript" => Some(self.transform_inline(v, "superscript")),
            "Underline" => Some(self.transform_inline(v, "underline")),
            "Footnote" => Some(self.transform_footnote(v)),
            "FootnoteReference" => Some(self.transform_footnote_reference(v)),
            "Abbreviation" => Some(self.transform_abbreviation(v)),
            "HorizontalRule" => Some(self.transform_horizontal_rule(v)),
            "Math" => Some(self.transform_math(v)),
            "Extension" => self.transform_extension(v),
            "ExtensionBlock" => Some(self.transform_extension_block(v)),
            "AttributeList" => None,
            "Comment" => Some(self.transform_comment_block(v)),
            "CrossReference" => Some(self.transform_cross_reference(v)),
            "Citation" => Some(self.transform_citation(v)),
            "Include" => Some(self.transform_directive_core(v, "Include")),
            "Embed" => Some(self.transform_directive_core(v, "Embed")),
            "HardLineBreak" => Some(core("HardLineBreakElement", vec![])),
            "Literal" => Some(core(
                "LiteralBlock",
                vec![("content", sv(&str_or_empty(get(v, "content"))))],
            )),
            "Pass" => Some(core(
                "PassBlock",
                vec![("content", sv(&str_or_empty(get(v, "content"))))],
            )),
            "Sidebar" => Some(core(
                "SidebarBlock",
                vec![("content", sv(&str_or_empty(get(v, "content"))))],
            )),
            "Verse" => Some(core(
                "VerseBlock",
                vec![("content", sv(&str_or_empty(get(v, "content"))))],
            )),
            "ExampleBlock" => Some(core(
                "ExampleBlock",
                vec![("content", sv(&str_or_empty(get(v, "content"))))],
            )),
            "OpenBlock" => Some(core(
                "OpenBlock",
                vec![("content", sv(&str_or_empty(get(v, "content"))))],
            )),
            "Admonition" => Some(core(
                "AnnotationBlock",
                vec![
                    ("content", sv(&str_or_empty(get(v, "content")))),
                    (
                        "annotation_type",
                        sv(&str_or_empty(get(v, "admonition_type"))),
                    ),
                ],
            )),
            _ => None,
        }
    }

    fn transform_text_content(&self, v: &Value) -> Value {
        let mut pairs: Vec<(&str, Value)> = Vec::new();
        if let Some(content) = get(v, "content") {
            if !content.is_null() {
                pairs.push(("text", sv(&str_or_empty(Some(content)))));
            }
        }
        core("TextContent", pairs)
    }

    fn transform_heading(&self, v: &Value) -> Value {
        let level = get(v, "level").and_then(Value::as_i64).unwrap_or(1);
        let title = extract_text(get(v, "text").unwrap_or(&Value::Null));
        core(
            "SectionElement",
            vec![
                ("title", sv(&title)),
                ("level", Value::Number(level.into())),
                ("children", Value::Array(Vec::new())),
            ],
        )
    }

    fn transform_paragraph(&self, v: &Value) -> Value {
        let content = extract_text(get(v, "text").unwrap_or(&Value::Null));
        let children: Vec<Value> = as_array_or_empty(get(v, "children"))
            .iter()
            .filter_map(|child| self.transform_node(child))
            .collect();
        core(
            "ParagraphBlock",
            vec![
                ("content", sv(&content)),
                ("children", Value::Array(children)),
            ],
        )
    }

    fn transform_code_block(&self, v: &Value) -> Value {
        let content = str_or_empty(get(v, "code"));
        let mut pairs: Vec<(&str, Value)> = vec![("content", sv(&content))];
        if let Some(lang) = get(v, "language") {
            if !lang.is_null() {
                pairs.push(("language", sv(&str_or_empty(Some(lang)))));
            }
        }
        core("SourceBlock", pairs)
    }

    fn transform_blockquote(&self, v: &Value) -> Value {
        let content = str_or_empty(get(v, "content"));
        core("QuoteBlock", vec![("content", sv(&content))])
    }

    fn transform_list(&self, v: &Value) -> Value {
        let ordered = get(v, "ordered").and_then(Value::as_bool).unwrap_or(false);
        let marker = if ordered { "1." } else { "*" };
        let marker_type = if ordered { "ordered" } else { "unordered" };
        let mut items: Vec<Value> = Vec::new();
        for item in as_array_or_empty(get(v, "items")) {
            let desired = str_or_empty(get(item, "text"));
            let mut core_children: Vec<Value> = as_array_or_empty(get(item, "children"))
                .iter()
                .filter_map(|child| self.transform_node(child))
                .collect();
            align_inline_children(&mut core_children, &desired);
            let content = extract_text(get(item, "text").unwrap_or(&Value::Null));
            let mut pairs: Vec<(&str, Value)> = vec![
                ("content", sv(&content)),
                ("marker", sv(marker)),
                ("children", Value::Array(core_children)),
            ];
            if let Some(sublist) = get(item, "sublist") {
                if !sublist.is_null() {
                    pairs.push(("nested_list", self.transform_list(sublist)));
                }
            }
            items.push(core("ListItem", pairs));
        }
        core(
            "ListBlock",
            vec![
                ("marker_type", sv(marker_type)),
                ("items", Value::Array(items)),
            ],
        )
    }

    fn transform_table(&self, v: &Value) -> Value {
        let mut rows: Vec<Value> = Vec::new();
        let headers = as_array_or_empty(get(v, "headers"));
        if !headers.is_empty() {
            let cells: Vec<Value> = headers
                .iter()
                .map(|h| {
                    core(
                        "TableCell",
                        vec![
                            ("content", sv(&str_or_empty(Some(h)))),
                            ("header", Value::Bool(true)),
                        ],
                    )
                })
                .collect();
            rows.push(core(
                "TableRow",
                vec![
                    ("header", Value::Bool(true)),
                    ("cells", Value::Array(cells)),
                ],
            ));
        }
        for row in as_array_or_empty(get(v, "rows")) {
            let cell_values: Vec<String> = match row {
                Value::Array(cells) => cells.iter().map(|c| str_or_empty(Some(c))).collect(),
                other => ruby_split_literal(&str_or_empty(Some(other)), " | "),
            };
            let cells: Vec<Value> = cell_values
                .iter()
                .map(|c| {
                    core(
                        "TableCell",
                        vec![("content", sv(c)), ("header", Value::Bool(false))],
                    )
                })
                .collect();
            rows.push(core("TableRow", vec![("cells", Value::Array(cells))]));
        }
        core("Table", vec![("rows", Value::Array(rows))])
    }

    fn transform_image(&self, v: &Value) -> Value {
        let src_val = get(v, "src");
        let alt = str_or_empty(get(v, "alt"));
        let mut pairs: Vec<(&str, Value)> = vec![("alt", sv(&alt))];
        if let Some(src) = src_val {
            if !src.is_null() {
                pairs.push(("src", sv(&str_or_empty(Some(src)))));
            }
        }
        pairs.push(("edges", Value::Array(derive_image_edges(src_val, &alt))));
        core("Image", pairs)
    }

    fn transform_link(&self, v: &Value) -> Value {
        let target_val = get(v, "url");
        let content = extract_text(get(v, "text").unwrap_or(&Value::Null));
        let mut pairs: Vec<(&str, Value)> = vec![("content", sv(&content))];
        if let Some(target) = target_val {
            if !target.is_null() {
                pairs.push(("target", sv(&str_or_empty(Some(target)))));
            }
        }
        pairs.push((
            "edges",
            Value::Array(derive_link_edges(target_val, &content)),
        ));
        core("LinkElement", pairs)
    }

    fn transform_inline(&self, v: &Value, format_type: &str) -> Value {
        let core_type = match format_type {
            "bold" => "BoldElement",
            "italic" => "ItalicElement",
            "monospace" => "MonospaceElement",
            "highlight" => "HighlightElement",
            "strikethrough" => "StrikethroughElement",
            "subscript" => "SubscriptElement",
            "superscript" => "SuperscriptElement",
            "underline" => "UnderlineElement",
            _ => "InlineElement",
        };
        let content = extract_text(get(v, "text").unwrap_or(&Value::Null));
        core(core_type, vec![("content", sv(&content))])
    }

    fn transform_cross_reference(&self, v: &Value) -> Value {
        let content = extract_text(get(v, "text").unwrap_or(&Value::Null));
        let target = str_or_empty(get(v, "target"));
        let mut pairs: Vec<(&str, Value)> =
            vec![("content", sv(&content)), ("target", sv(&target))];
        let edges = derive_xref_edges(&target, &content);
        if !edges.is_empty() {
            pairs.push(("edges", Value::Array(edges)));
        }
        core("CrossReferenceElement", pairs)
    }

    fn transform_citation(&self, v: &Value) -> Value {
        let keys = crate::citation::string_list(get(v, "keys"));
        let locator = crate::citation::string_field(get(v, "locator"));
        let prefix = crate::citation::string_field(get(v, "prefix"));
        let suffix = crate::citation::string_field(get(v, "suffix"));
        let content = keys.join(",");
        let mut pairs: Vec<(&str, Value)> = vec![
            ("content", sv(&content)),
            ("keys", Value::Array(keys.iter().map(|key| sv(key)).collect())),
        ];
        if let Some(locator) = &locator {
            pairs.push(("locator", sv(locator)));
        }
        if let Some(prefix) = &prefix {
            pairs.push(("prefix", sv(prefix)));
        }
        if let Some(suffix) = &suffix {
            pairs.push(("suffix", sv(suffix)));
        }
        let edges = derive_citation_edges(&keys, locator.as_deref());
        if !edges.is_empty() {
            pairs.push(("edges", Value::Array(edges)));
        }
        core("CitationElement", pairs)
    }

    fn transform_footnote(&self, v: &Value) -> Value {
        let id = str_or_empty(get(v, "id"));
        let content = str_or_empty(get(v, "content"));
        let backlink = match get(v, "backlink") {
            Some(Value::Bool(b)) => *b,
            _ => true,
        };
        core(
            "Footnote",
            vec![
                ("id", sv(&id)),
                ("content", sv(&content)),
                ("backlink", Value::Bool(backlink)),
            ],
        )
    }

    fn transform_footnote_reference(&self, v: &Value) -> Value {
        let id = str_or_empty(get(v, "id"));
        core("FootnoteReference", vec![("id", sv(&id))])
    }

    fn transform_abbreviation(&self, v: &Value) -> Value {
        core(
            "Abbreviation",
            vec![
                ("term", sv(&str_or_empty(get(v, "term")))),
                ("definition", sv(&str_or_empty(get(v, "definition")))),
            ],
        )
    }

    fn transform_horizontal_rule(&self, _v: &Value) -> Value {
        core("HorizontalRuleBlock", vec![])
    }

    fn transform_math(&self, v: &Value) -> Value {
        let content = str_or_empty(get(v, "content"));
        let inline = matches!(get(v, "inline"), Some(Value::Bool(true)));
        if inline {
            core("StemElement", vec![("content", sv(&content))])
        } else {
            core(
                "PassBlock",
                vec![("content", sv(&content)), ("language", sv("latexmath"))],
            )
        }
    }

    fn transform_extension(&self, v: &Value) -> Option<Value> {
        let name = str_or_empty(get(v, "name"));
        let content = str_or_empty(get(v, "content"));
        match name.as_str() {
            "toc" => Some(core("Toc", vec![])),
            "comment" => Some(core("CommentBlock", vec![("content", sv(&content))])),
            "nomarkdown" => Some(core(
                "PassBlock",
                vec![
                    ("content", sv(&content)),
                    ("language", sv("nomarkdown")),
                ],
            )),
            _ if content.is_empty() => Some(core(
                "ParagraphBlock",
                vec![("content", sv(&format!("{{::{name}/}}")))],
            )),
            _ => Some(core(
                "ParagraphBlock",
                vec![(
                    "content",
                    sv(&format!("{{::{name}}}{content}{{:/{name}}}")),
                )],
            )),
        }
    }

    fn transform_extension_block(&self, v: &Value) -> Value {
        let name = str_or_empty(get(v, "name"));
        let content = str_or_empty(get(v, "content"));
        let mut pairs: Vec<(&str, Value)> = Vec::new();
        if let Some(id) = get(v, "id") {
            if !id.is_null() {
                pairs.push(("id", sv(&str_or_empty(Some(id)))));
            }
        }
        pairs.push(("block_semantic_type", sv(&name)));
        let attrs = element_attributes_from(v, true);
        if !attrs.is_empty() {
            pairs.push(("element_attributes", Value::Array(attrs)));
        }
        pairs.push(("content", sv(&content)));
        core("Block", pairs)
    }

    fn transform_comment_block(&self, v: &Value) -> Value {
        let content = str_or_empty(get(v, "text"));
        core("CommentBlock", vec![("content", sv(&content))])
    }

    fn transform_directive_core(&self, v: &Value, core_type: &str) -> Value {
        core(
            core_type,
            vec![
                ("target", sv(&str_or_empty(get(v, "target")))),
                ("raw_options", sv(&str_or_empty(get(v, "raw_options")))),
            ],
        )
    }

    fn transform_definition_list(&self, v: &Value) -> Value {
        let mut items: Vec<Value> = Vec::new();
        for term in as_array_or_empty(get(v, "items")) {
            let definitions: Vec<String> = as_array_or_empty(get(term, "definitions"))
                .iter()
                .map(|d| str_or_empty(get(d, "content")))
                .collect();
            let term_text = str_or_empty(get(term, "text"));
            let mut pairs: Vec<(&str, Value)> = vec![
                ("term", sv(&term_text)),
                (
                    "definitions",
                    Value::Array(definitions.iter().map(|d| sv(d)).collect()),
                ),
            ];
            if !term_text.is_empty() {
                pairs.push(("terms", Value::Array(vec![sv(&term_text)])));
            }
            items.push(core("DefinitionItem", pairs));
        }
        core("DefinitionList", vec![("items", Value::Array(items))])
    }
}

fn align_inline_children(children: &mut [Value], desired: &str) {
    let total: usize = children.iter().map(core_plain_length).sum();
    let desired_len = desired.chars().count();
    if total <= desired_len {
        return;
    }
    let excess = total - desired_len;
    let Some(last) = children
        .iter_mut()
        .rev()
        .find(|child| ctype(child) == Some("TextContent"))
    else {
        return;
    };
    let text = str_or_empty(get(last, "text"));
    let trailing = " ".repeat(excess);
    if !text.ends_with(&trailing) {
        return;
    }
    let new_len = text.chars().count().saturating_sub(excess);
    let new_text: String = text.chars().take(new_len).collect();
    if let Some(obj) = last.as_object_mut() {
        obj.insert("text".to_string(), sv(&new_text));
    }
}

fn extract_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(_) => {
            if model_of(v) == Some("Text") {
                str_or_empty(get(v, "content"))
            } else {
                String::new()
            }
        }
        other => str_or_empty(Some(other)),
    }
}

fn element_attribute(name: &str, value: &str) -> Value {
    core(
        "ElementAttribute",
        vec![("name", sv(name)), ("value", sv(value))],
    )
}

fn element_attributes_from(block: &Value, include_id: bool) -> Vec<Value> {
    if !matches!(block, Value::Object(_)) {
        return Vec::new();
    }
    let mut attrs: Vec<Value> = Vec::new();
    if include_id {
        if let Some(id) = get(block, "id") {
            if !id.is_null() {
                attrs.push(element_attribute("id", &str_or_empty(Some(id))));
            }
        }
    }
    for nv in as_array_or_empty(get(block, "attributes")) {
        let name = str_or_empty(get(nv, "name"));
        let value = str_or_empty(get(nv, "value"));
        attrs.push(element_attribute(&name, &value));
    }
    for cls in as_array_or_empty(get(block, "classes")) {
        attrs.push(element_attribute("class", &str_or_empty(Some(cls))));
    }
    attrs
}

fn set_id_from_element_attributes(target: &mut Value, attrs: &[Value]) {
    let Some(map) = target.as_object_mut() else {
        return;
    };
    let has_id = map
        .get("id")
        .map(|id| !id.is_null() && !str_or_empty(Some(id)).is_empty())
        .unwrap_or(false);
    if has_id {
        return;
    }
    if let Some(id) = attrs
        .iter()
        .find(|a| get(a, "name").and_then(Value::as_str) == Some("id"))
        .map(|a| str_or_empty(get(a, "value")))
    {
        if !id.is_empty() {
            map.insert("id".to_string(), sv(&id));
        }
    }
}

fn attach_element_attributes(target: &mut Value, attrs: Vec<Value>) {
    if attrs.is_empty() {
        return;
    }
    let Some(map) = target.as_object_mut() else {
        return;
    };
    let existing = if let Some(Value::Array(existing)) = map.get_mut("element_attributes") {
        existing.extend(attrs);
        existing
    } else {
        map.insert("element_attributes".to_string(), Value::Array(attrs));
        match map.get_mut("element_attributes") {
            Some(Value::Array(existing)) => existing,
            _ => return,
        }
    };
    // Canonical order (id, named attributes, classes) matches what an
    // IAL re-parses to, so leading and trailing IALs on one block
    // round-trip to the same order; exact repeats collapse.
    let mut seen: Vec<(String, String)> = Vec::new();
    existing.retain(|attr| {
        let key = (
            str_or_empty(get(attr, "name")),
            str_or_empty(get(attr, "value")),
        );
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    existing.sort_by_key(|attr| match get(attr, "name").and_then(Value::as_str) {
        Some("id") => 0,
        Some("class") => 2,
        _ => 1,
    });
}

// ---------------------------------------------------------------------------
// FromCoreModel: CoreModel hub -> Markdown format-model
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Res {
    Text(String),
    Model(Value),
    List(Vec<Res>),
}

impl Res {
    fn into_value(self) -> Value {
        match self {
            Res::Text(s) => Value::String(s),
            Res::Model(v) => v,
            Res::List(items) => Value::Array(items.into_iter().map(Res::into_value).collect()),
        }
    }
}

fn flatten_res(res: Res, out: &mut Vec<Res>) {
    match res {
        Res::List(items) => {
            for item in items {
                flatten_res(item, out);
            }
        }
        other => out.push(other),
    }
}

struct FromCore;

impl FromCore {
    fn transform_value(&self, core: &Value) -> Result<Res, String> {
        let result = self.dispatch(core)?;
        Ok(self.append_ial(core, result))
    }

    fn dispatch(&self, core: &Value) -> Result<Res, String> {
        let t = ctype(core).unwrap_or("");
        match t {
            "DocumentElement" | "SectionElement" | "StructuralElement" | "HeaderElement"
            | "PreambleElement" => self.transform_structural_element(core),
            "AnnotationBlock" | "ReviewerBlock" => self.transform_admonition_block(core, "note"),
            "CommentBlock" => Ok(Res::Model(self.transform_comment_block(core))),
            "CommentLine" => Ok(Res::Model(self.transform_comment_line(core))),
            "ListBlock" => Ok(Res::Model(self.transform_list(core))),
            "DefinitionList" => Ok(Res::Model(self.transform_definition_list(core))),
            "Table" => Ok(Res::Model(self.transform_table(core))),
            "Image" => Ok(Res::Model(self.transform_image(core))),
            "Footnote" => Ok(Res::Model(self.transform_footnote(core))),
            "FootnoteReference" => Ok(Res::Model(self.transform_footnote_reference(core))),
            "Abbreviation" => Ok(Res::Model(self.transform_abbreviation(core))),
            "Toc" => Ok(Res::Model(self.transform_toc(core))),
            "Term" => Ok(Res::Model(self.transform_term(core))),
            "Bibliography" => Ok(Res::Model(self.transform_bibliography(core))),
            "BibliographyEntry" => Ok(Res::Model(self.transform_bibliography_entry(core))),
            "TocEntry" => Ok(Res::Model(self.transform_toc_entry(core))),
            "Include" => Ok(Res::Model(self.transform_include(core))),
            "Embed" => Ok(Res::Model(self.transform_embed(core))),
            "TextContent" => Ok(Res::Text(str_or_empty(get(core, "text")))),
            "RawInlineElement" => Ok(Res::Text(cgi_escape_html(&str_or_empty(get(core, "content"))))),
            "Block" if extension_block_role(core).is_some() => {
                Ok(Res::Model(self.transform_extension_block_core(core)))
            }
            t if is_block_like_type(t) => self.transform_block(core),
            t if is_inline_core_type(t) => self.transform_inline(core),
            _ => Ok(Res::Model(core.clone())),
        }
    }

    fn append_ial(&self, core: &Value, result: Res) -> Res {
        if !matches!(core, Value::Object(_)) {
            return result;
        }
        if let Res::Model(model) = &result {
            if model_of(model) == Some("ExtensionBlock") {
                // The attribute list is already carried in the block header.
                return result;
            }
        }
        let attrs = as_array_or_empty(get(core, "element_attributes"));
        let Some(ial) = ial_block_for(attrs) else {
            return result;
        };
        if matches!(result, Res::Text(_)) {
            return result;
        }
        Res::List(vec![result, Res::Model(ial)])
    }

    fn transform_structural_element(&self, element: &Value) -> Result<Res, String> {
        match ctype(element).unwrap_or("") {
            "DocumentElement" => Ok(Res::Model(self.transform_document(element)?)),
            "SectionElement" => self.transform_section(element),
            _ => {
                let children = as_array_or_empty(get(element, "children"));
                if !children.is_empty()
                    && children
                        .iter()
                        .all(|c| ctype(c) == Some("ElementAttribute"))
                {
                    match ial_block_for(children) {
                        Some(ial) => Ok(Res::Model(ial)),
                        None => Ok(Res::Model(md("Comment", vec![("text", sv(""))]))),
                    }
                } else {
                    self.transform_generic_element(element)
                }
            }
        }
    }

    fn transform_generic_element(&self, element: &Value) -> Result<Res, String> {
        let mut blocks: Vec<Res> = Vec::new();
        for child in as_array_or_empty(get(element, "children")) {
            let res = self.transform_value(child)?;
            flatten_res(res, &mut blocks);
        }
        let mut pairs: Vec<(&str, Value)> = Vec::new();
        if let Some(id) = get(element, "id") {
            if !id.is_null() {
                pairs.push(("id", sv(&str_or_empty(Some(id)))));
            }
        }
        pairs.push((
            "blocks",
            Value::Array(blocks.into_iter().map(Res::into_value).collect()),
        ));
        Ok(Res::Model(md("Document", pairs)))
    }

    fn transform_document(&self, doc: &Value) -> Result<Value, String> {
        let all_children = as_array_or_empty(get(doc, "children"));
        let (children, frontmatter) = extract_frontmatter(all_children);
        let mut blocks: Vec<Res> = Vec::new();
        for child in children {
            let res = self.transform_value(child)?;
            flatten_res(res, &mut blocks);
        }
        let blocks = self.prepend_title_heading(get(doc, "title"), blocks);
        let mut pairs: Vec<(&str, Value)> = Vec::new();
        if let Some(id) = get(doc, "id") {
            if !id.is_null() {
                pairs.push(("id", sv(&str_or_empty(Some(id)))));
            }
        }
        pairs.push((
            "blocks",
            Value::Array(blocks.into_iter().map(Res::into_value).collect()),
        ));
        if let Some(frontmatter) = frontmatter {
            pairs.push(("frontmatter", sv(&frontmatter)));
        }
        Ok(md("Document", pairs))
    }

    fn prepend_title_heading(&self, title: Option<&Value>, blocks: Vec<Res>) -> Vec<Res> {
        let Some(title_val) = title else {
            return blocks;
        };
        if title_val.is_null() {
            return blocks;
        }
        let title_str = str_or_empty(Some(title_val));
        if ruby_strip(&title_str).is_empty() {
            return blocks;
        }
        let duplicated = match blocks.first() {
            Some(Res::Model(first)) => {
                model_of(first) == Some("Heading") && str_or_empty(get(first, "text")) == title_str
            }
            _ => false,
        };
        if duplicated {
            return blocks;
        }
        let heading = md(
            "Heading",
            vec![("level", Value::Number(1.into())), ("text", sv(&title_str))],
        );
        let mut out = Vec::with_capacity(blocks.len() + 1);
        out.push(Res::Model(heading));
        out.extend(blocks);
        out
    }

    fn transform_section(&self, section: &Value) -> Result<Res, String> {
        let level = get(section, "level").and_then(Value::as_i64).unwrap_or(1);
        let heading = md(
            "Heading",
            vec![
                ("level", Value::Number(level.into())),
                ("text", sv(&str_or_empty(get(section, "title")))),
            ],
        );
        let mut items: Vec<Res> = vec![Res::Model(heading)];
        for child in as_array_or_empty(get(section, "children")) {
            items.push(self.transform_value(child)?);
        }
        Ok(Res::List(items))
    }

    fn transform_extension_block_core(&self, block: &Value) -> Value {
        let role = extension_block_role(block).unwrap_or_default();
        let mut id: Option<String> = get(block, "id")
            .filter(|v| !v.is_null())
            .map(|v| str_or_empty(Some(v)))
            .filter(|s| !s.is_empty());
        let mut classes: Vec<Value> = Vec::new();
        let mut attributes: Vec<Value> = Vec::new();
        for attr in as_array_or_empty(get(block, "element_attributes")) {
            let name = str_or_empty(get(attr, "name"));
            let value = str_or_empty(get(attr, "value"));
            match name.as_str() {
                "id" => {
                    if id.is_none() && !value.is_empty() {
                        id = Some(value);
                    }
                }
                "class" => classes.push(Value::String(value)),
                _ => attributes.push(md(
                    "NamedValue",
                    vec![("name", sv(&name)), ("value", sv(&value))],
                )),
            }
        }
        let content = core_flat_text(block);
        let mut pairs: Vec<(&str, Value)> = vec![("name", sv(&role))];
        if let Some(id) = id {
            pairs.push(("id", sv(&id)));
        }
        if !classes.is_empty() {
            pairs.push(("classes", Value::Array(classes)));
        }
        if !attributes.is_empty() {
            pairs.push(("attributes", Value::Array(attributes)));
        }
        pairs.push(("content", sv(&content)));
        md("ExtensionBlock", pairs)
    }

    fn transform_block(&self, block: &Value) -> Result<Res, String> {
        let semantic = resolve_semantic_type(block);
        match semantic.as_deref() {
            Some("paragraph") => Ok(self.transform_paragraph(block)),
            Some("comment") => Ok(Res::Model(md(
                "Comment",
                vec![("text", sv(&str_or_empty(get(block, "content"))))],
            ))),
            _ => self.transform_delimited_block(block),
        }
    }

    fn transform_delimited_block(&self, block: &Value) -> Result<Res, String> {
        let semantic = resolve_markdown_semantic(block);
        match semantic.as_deref() {
            Some("source_code") | Some("listing") => Ok(self.transform_code_block(block)),
            Some("quote") => Ok(Res::Model(md(
                "Blockquote",
                vec![("content", sv(&core_flat_text(block)))],
            ))),
            Some("verse") => Ok(Res::Model(self.transform_verse_block(block))),
            Some("horizontal_rule") => {
                Ok(Res::Model(md("HorizontalRule", vec![("style", sv("---"))])))
            }
            Some("pass") => Ok(Res::Model(self.transform_pass_block(block))),
            Some("literal") => Ok(self.transform_literal_block(block)),
            Some("example") => Ok(Res::Model(self.transform_example_block(block))),
            Some("sidebar") => Ok(Res::Model(self.transform_sidebar_block(block))),
            Some("open") => Ok(Res::Model(self.transform_open_block(block))),
            Some("reviewer") => self.transform_admonition_block(block, "reviewer"),
            _ => Ok(self.transform_paragraph(block)),
        }
    }

    fn transform_paragraph(&self, block: &Value) -> Res {
        match core_renderable_content(block) {
            RenderableContent::Children(children) => {
                if children.iter().any(is_block_or_structural) {
                    let mut out: Vec<Res> = Vec::new();
                    for child in &children {
                        if ctype(child) == Some("TextContent") {
                            if let Some(Value::String(text)) = get(child, "text") {
                                out.push(Res::Text(text.clone()));
                            }
                        } else if let Value::String(s) = child {
                            if rstrip_is_empty(s) {
                                continue;
                            }
                            out.push(Res::Text(s.clone()));
                        } else if let Ok(res) = self.transform_value(child) {
                            flatten_res(res, &mut out);
                        }
                    }
                    Res::List(out)
                } else {
                    let any_non_text = children.iter().any(|c| ctype(c) != Some("TextContent"));
                    if any_non_text {
                        let children_md: Vec<Value> = children
                            .iter()
                            .map(|c| self.transform_inline_content(c).into_value())
                            .collect();
                        Res::Model(md(
                            "Paragraph",
                            vec![
                                ("text", sv(&core_flat_text(block))),
                                ("children", Value::Array(children_md)),
                            ],
                        ))
                    } else {
                        Res::Model(md("Paragraph", vec![("text", sv(&core_flat_text(block)))]))
                    }
                }
            }
            RenderableContent::Content => {
                Res::Model(md("Paragraph", vec![("text", sv(&core_flat_text(block)))]))
            }
        }
    }

    fn transform_inline_content(&self, element: &Value) -> Res {
        match element {
            Value::String(s) => Res::Text(s.clone()),
            Value::Array(items) => Res::List(
                items
                    .iter()
                    .map(|e| self.transform_inline_content(e))
                    .collect(),
            ),
            Value::Object(_) => {
                let t = ctype(element).unwrap_or("");
                if is_inline_core_type(t) {
                    self.transform_inline(element)
                        .unwrap_or_else(|_| Res::Text(String::new()))
                } else if t == "TextContent" {
                    Res::Text(str_or_empty(get(element, "text")))
                } else {
                    self.transform_value(element)
                        .unwrap_or_else(|_| Res::Text(String::new()))
                }
            }
            Value::Null => Res::Text(String::new()),
            other => Res::Text(str_or_empty(Some(other))),
        }
    }

    fn transform_inline(&self, element: &Value) -> Result<Res, String> {
        let format_type = resolve_format_type(element);
        let content = inline_element_text(element);
        match format_type.as_deref() {
            Some("bold") => Ok(Res::Model(md("Strong", vec![("text", sv(&content))]))),
            Some("italic") => Ok(Res::Model(md("Emphasis", vec![("text", sv(&content))]))),
            Some("monospace") => Ok(Res::Model(md("Code", vec![("text", sv(&content))]))),
            Some("link") => Ok(Res::Model(md(
                "Link",
                vec![
                    ("text", sv(&content)),
                    ("url", sv(&str_or_empty(get(element, "target")))),
                ],
            ))),
            Some("footnote") => Ok(Res::Model(md(
                "FootnoteReference",
                vec![("id", sv(&str_or_empty(get(element, "target"))))],
            ))),
            Some("stem") => Ok(Res::Model(md(
                "Math",
                vec![("content", sv(&content)), ("inline", Value::Bool(true))],
            ))),
            Some("highlight") => Ok(Res::Model(md("Highlight", vec![("text", sv(&content))]))),
            Some("strikethrough") => Ok(Res::Model(md(
                "Strikethrough",
                vec![("text", sv(&content))],
            ))),
            Some("subscript") => Ok(Res::Model(md("Subscript", vec![("text", sv(&content))]))),
            Some("superscript") => Ok(Res::Model(md("Superscript", vec![("text", sv(&content))]))),
            Some("underline") => Ok(Res::Model(md("Underline", vec![("text", sv(&content))]))),
            Some("xref") => {
                let target = str_or_empty(get(element, "target"));
                let text = if content.is_empty() {
                    target.clone()
                } else {
                    content
                };
                Ok(Res::Model(md(
                    "CrossReference",
                    vec![("text", sv(&text)), ("target", sv(&target))],
                )))
            }
            Some("citation") => {
                let keys = crate::citation::string_list(get(element, "keys"));
                let mut pairs: Vec<(&str, Value)> =
                    vec![("keys", Value::Array(keys.iter().map(|k| sv(k)).collect()))];
                if let Some(locator) = crate::citation::string_field(get(element, "locator")) {
                    pairs.push(("locator", sv(&locator)));
                }
                if let Some(prefix) = crate::citation::string_field(get(element, "prefix")) {
                    pairs.push(("prefix", sv(&prefix)));
                }
                if let Some(suffix) = crate::citation::string_field(get(element, "suffix")) {
                    pairs.push(("suffix", sv(&suffix)));
                }
                Ok(Res::Model(md("Citation", pairs)))
            }
            Some("raw_inline") => Ok(Res::Text(cgi_escape_html(&content))),
            _ => Ok(Res::Text(content)),
        }
    }

    fn transform_code_block(&self, block: &Value) -> Res {
        let callouts = as_array_or_empty(get(block, "callouts"));
        let code = strip_callout_markers(&str_or_empty(get(block, "content")), callouts);
        let mut pairs: Vec<(&str, Value)> = vec![("code", sv(&code))];
        if let Some(lang) = get(block, "language") {
            if !lang.is_null() {
                pairs.push(("language", sv(&str_or_empty(Some(lang)))));
            }
        }
        let code_block = md("CodeBlock", pairs);
        if callouts.is_empty() {
            Res::Model(code_block)
        } else {
            Res::List(vec![
                Res::Model(code_block),
                Res::Model(self.transform_callout_list(callouts)),
            ])
        }
    }

    fn transform_callout_list(&self, callouts: &[Value]) -> Value {
        let mut sorted: Vec<&Value> = callouts.iter().collect();
        sorted.sort_by_key(|c| get(c, "index").and_then(Value::as_i64).unwrap_or(i64::MAX));
        let items: Vec<Value> = sorted
            .iter()
            .map(|c| {
                md(
                    "ListItem",
                    vec![("text", sv(&str_or_empty(get(c, "content"))))],
                )
            })
            .collect();
        md(
            "List",
            vec![
                ("ordered", Value::Bool(true)),
                ("items", Value::Array(items)),
            ],
        )
    }

    fn transform_verse_block(&self, block: &Value) -> Value {
        let content = core_flat_text(block);
        let mut pairs: Vec<(&str, Value)> = vec![("content", sv(&content))];
        if ctype(block) == Some("VerseBlock") {
            if let Some(attribution) = get(block, "attribution") {
                if !attribution.is_null() {
                    pairs.push(("attribution", sv(&str_or_empty(Some(attribution)))));
                }
            }
        }
        md("Verse", pairs)
    }

    fn transform_pass_block(&self, block: &Value) -> Value {
        let content = str_or_empty(get(block, "content"));
        if get(block, "language").and_then(Value::as_str) == Some("latexmath") {
            md(
                "Math",
                vec![("content", sv(&content)), ("inline", Value::Bool(false))],
            )
        } else if get(block, "language").and_then(Value::as_str) == Some("nomarkdown") {
            md(
                "Extension",
                vec![("name", sv("nomarkdown")), ("content", sv(&content))],
            )
        } else {
            md("Pass", vec![("content", sv(&content))])
        }
    }

    fn transform_literal_block(&self, block: &Value) -> Res {
        let callouts = as_array_or_empty(get(block, "callouts"));
        let content = strip_callout_markers(&str_or_empty(get(block, "content")), callouts);
        let literal = md("Literal", vec![("content", sv(&content))]);
        if callouts.is_empty() {
            Res::Model(literal)
        } else {
            Res::List(vec![
                Res::Model(literal),
                Res::Model(self.transform_callout_list(callouts)),
            ])
        }
    }

    fn transform_example_block(&self, block: &Value) -> Value {
        let mut children: Vec<Res> = Vec::new();
        for child in as_array_or_empty(get(block, "children")) {
            if let Ok(res) = self.transform_value(child) {
                flatten_res(res, &mut children);
            }
        }
        md(
            "ExampleBlock",
            vec![
                ("content", sv(&core_flat_text(block))),
                ("caption", sv(&str_or_empty(get(block, "title")))),
                (
                    "children",
                    Value::Array(children.into_iter().map(Res::into_value).collect()),
                ),
            ],
        )
    }

    fn transform_sidebar_block(&self, block: &Value) -> Value {
        let mut children: Vec<Res> = Vec::new();
        for child in as_array_or_empty(get(block, "children")) {
            if let Ok(res) = self.transform_value(child) {
                flatten_res(res, &mut children);
            }
        }
        md(
            "Sidebar",
            vec![
                ("content", sv(&core_flat_text(block))),
                ("title", sv(&str_or_empty(get(block, "title")))),
                (
                    "children",
                    Value::Array(children.into_iter().map(Res::into_value).collect()),
                ),
            ],
        )
    }

    fn transform_open_block(&self, block: &Value) -> Value {
        let mut children: Vec<Res> = Vec::new();
        for child in as_array_or_empty(get(block, "children")) {
            if let Ok(res) = self.transform_value(child) {
                flatten_res(res, &mut children);
            }
        }
        if children.is_empty() {
            let content = str_or_empty(get(block, "content"));
            children = paragraphs_from_content(&content)
                .into_iter()
                .map(Res::Model)
                .collect();
        }
        let mut pairs: Vec<(&str, Value)> = vec![(
            "children",
            Value::Array(children.into_iter().map(Res::into_value).collect()),
        )];
        if let Some(id) = get(block, "id") {
            if !id.is_null() {
                pairs.push(("id", sv(&str_or_empty(Some(id)))));
            }
        }
        md("OpenBlock", pairs)
    }

    fn transform_admonition_block(&self, block: &Value, default_type: &str) -> Result<Res, String> {
        let children: Vec<Value> = match core_renderable_content(block) {
            RenderableContent::Children(cs) => cs
                .iter()
                .map(|c| self.transform_inline_content(c).into_value())
                .collect(),
            RenderableContent::Content => Vec::new(),
        };
        let (adm_type, adm_label): (String, Option<Value>) =
            if ctype(block) == Some("AnnotationBlock") || ctype(block) == Some("ReviewerBlock") {
                let t = match get(block, "annotation_type") {
                    Some(v) if !v.is_null() => str_or_empty(Some(v)),
                    _ => default_type.to_string(),
                };
                let label = match get(block, "annotation_label") {
                    Some(v) if !v.is_null() => Some(sv(&str_or_empty(Some(v)))),
                    _ => None,
                };
                (t, label)
            } else {
                (default_type.to_string(), None)
            };
        let mut pairs: Vec<(&str, Value)> = vec![
            ("admonition_type", sv(&adm_type.to_lowercase())),
            ("content", sv(&core_flat_text(block))),
            ("children", Value::Array(children)),
        ];
        if let Some(label) = adm_label {
            pairs.push(("title", label));
        }
        Ok(Res::Model(md("Admonition", pairs)))
    }

    fn transform_definition_list(&self, dl: &Value) -> Value {
        let mut items: Vec<Value> = Vec::new();
        for item in as_array_or_empty(get(dl, "items")) {
            let mut definitions: Vec<Value> = self.build_definition_items(item);
            for attached in as_array_or_empty(get(item, "attached_children")) {
                definitions.push(build_attached_definition_item(attached));
            }
            let nested = match get(item, "nested") {
                Some(v) if !v.is_null() => Some(self.transform_definition_list(v)),
                _ => None,
            };
            let term_children: Vec<Value> = as_array_or_empty(get(item, "term_children"))
                .iter()
                .map(|c| self.transform_inline_content(c).into_value())
                .collect();
            let terms = terms_for(item);
            if terms.is_empty() {
                continue;
            }
            for (idx, term_text) in terms.iter().enumerate() {
                let mut pairs: Vec<(&str, Value)> = vec![
                    ("text", sv(term_text)),
                    ("definitions", Value::Array(definitions.clone())),
                    (
                        "text_children",
                        Value::Array(if idx == 0 {
                            term_children.clone()
                        } else {
                            Vec::new()
                        }),
                    ),
                ];
                if let Some(nested) = &nested {
                    pairs.push(("nested", nested.clone()));
                }
                items.push(md("DefinitionTerm", pairs));
            }
        }
        md("DefinitionList", vec![("items", Value::Array(items))])
    }

    fn build_definition_items(&self, item: &Value) -> Vec<Value> {
        let children = as_array_or_empty(get(item, "definition_children"));
        let inline: Vec<Value> = children
            .iter()
            .map(|c| self.transform_inline_content(c).into_value())
            .collect();
        let texts: Vec<String> = as_array_or_empty(get(item, "definitions"))
            .iter()
            .map(|d| str_or_empty(Some(d)))
            .collect();
        if texts.is_empty() {
            if children.is_empty() {
                return Vec::new();
            }
            return vec![md(
                "DefinitionItem",
                vec![("inline_content", Value::Array(inline))],
            )];
        }
        texts
            .iter()
            .enumerate()
            .map(|(idx, text)| {
                md(
                    "DefinitionItem",
                    vec![
                        ("content", sv(text)),
                        (
                            "inline_content",
                            Value::Array(if idx == 0 { inline.clone() } else { Vec::new() }),
                        ),
                    ],
                )
            })
            .collect()
    }

    fn transform_list(&self, list: &Value) -> Value {
        let ordered = get(list, "marker_type").and_then(Value::as_str) == Some("ordered");
        let mut items: Vec<Value> = Vec::new();
        for item in as_array_or_empty(get(list, "items")) {
            let content = core_renderable_content(item);
            let has_structured = match &content {
                RenderableContent::Children(cs) => {
                    cs.iter().any(|c| ctype(c) != Some("TextContent"))
                }
                RenderableContent::Content => false,
            };
            let text = core_flat_text(item);
            let mut pairs: Vec<(&str, Value)> = vec![("text", sv(&text))];
            if has_structured {
                if let RenderableContent::Children(cs) = content {
                    let child_values: Vec<Value> = cs
                        .iter()
                        .map(|c| self.transform_inline_content(c).into_value())
                        .collect();
                    pairs.push(("children", Value::Array(child_values)));
                }
            }
            if let Some(nested) = get(item, "nested_list") {
                if !nested.is_null() {
                    pairs.push(("sublist", self.transform_list(nested)));
                }
            }
            items.push(md("ListItem", pairs));
        }
        md(
            "List",
            vec![
                ("ordered", Value::Bool(ordered)),
                ("items", Value::Array(items)),
            ],
        )
    }

    /// GFM table cells carry inline content only: a cell holding nested
    /// block content was refused by `guard_nested_table_cell_content`
    /// before this transform runs.
    fn transform_table(&self, table: &Value) -> Value {
        let mut headers: Vec<String> = Vec::new();
        let mut rows: Vec<String> = Vec::new();
        let table_rows = as_array_or_empty(get(table, "rows"));
        if !table_rows.is_empty() {
            let first_row = &table_rows[0];
            let first_row_cells = as_array_or_empty(get(first_row, "cells"));
            let is_header = truthy(get(first_row, "header"))
                || first_row_cells
                    .iter()
                    .any(|cell| truthy(get(cell, "header")));
            let data_rows: &[Value] = if is_header {
                headers = first_row_cells
                    .iter()
                    .map(|cell| strip_cell_callouts(&core_flat_text(cell)))
                    .collect();
                &table_rows[1..]
            } else {
                table_rows
            };
            rows = data_rows
                .iter()
                .map(|row| {
                    as_array_or_empty(get(row, "cells"))
                        .iter()
                        .map(|cell| strip_cell_callouts(&core_flat_text(cell)))
                        .collect::<Vec<_>>()
                        .join(" | ")
                })
                .collect();
        }
        md(
            "Table",
            vec![
                (
                    "headers",
                    Value::Array(headers.iter().map(|h| sv(h)).collect()),
                ),
                ("rows", Value::Array(rows.iter().map(|r| sv(r)).collect())),
            ],
        )
    }

    fn transform_image(&self, image: &Value) -> Value {
        let mut pairs: Vec<(&str, Value)> = vec![("alt", sv(&str_or_empty(get(image, "alt"))))];
        if let Some(src) = get(image, "src") {
            if !src.is_null() {
                pairs.push(("src", sv(&str_or_empty(Some(src)))));
            }
        }
        if let Some(title) = get(image, "title") {
            if !title.is_null() {
                pairs.push(("title", sv(&str_or_empty(Some(title)))));
            }
        }
        md("Image", pairs)
    }

    fn transform_footnote(&self, fn_node: &Value) -> Value {
        let backlink = match get(fn_node, "backlink") {
            Some(Value::Bool(b)) => *b,
            _ => true,
        };
        md(
            "Footnote",
            vec![
                ("id", sv(&str_or_empty(get(fn_node, "id")))),
                ("content", sv(&str_or_empty(get(fn_node, "content")))),
                ("backlink", Value::Bool(backlink)),
            ],
        )
    }

    fn transform_footnote_reference(&self, reference: &Value) -> Value {
        md(
            "FootnoteReference",
            vec![("id", sv(&str_or_empty(get(reference, "id"))))],
        )
    }

    fn transform_abbreviation(&self, abbr: &Value) -> Value {
        md(
            "Abbreviation",
            vec![
                ("term", sv(&str_or_empty(get(abbr, "term")))),
                ("definition", sv(&str_or_empty(get(abbr, "definition")))),
            ],
        )
    }

    fn transform_toc(&self, _toc: &Value) -> Value {
        md("Extension", vec![("name", sv("toc"))])
    }

    fn transform_term(&self, term: &Value) -> Value {
        md(
            "Strong",
            vec![("text", sv(&str_or_empty(get(term, "text"))))],
        )
    }

    fn transform_toc_entry(&self, entry: &Value) -> Value {
        md(
            "Text",
            vec![("content", sv(&str_or_empty(get(entry, "title"))))],
        )
    }

    fn transform_comment_block(&self, block: &Value) -> Value {
        md(
            "Comment",
            vec![("text", sv(&str_or_empty(get(block, "content"))))],
        )
    }

    fn transform_comment_line(&self, line: &Value) -> Value {
        md(
            "Comment",
            vec![("text", sv(&str_or_empty(get(line, "text"))))],
        )
    }

    fn transform_include(&self, element: &Value) -> Value {
        md(
            "Include",
            vec![
                ("target", sv(&str_or_empty(get(element, "target")))),
                ("raw_options", sv(&str_or_empty(get(element, "raw_options")))),
            ],
        )
    }

    fn transform_embed(&self, element: &Value) -> Value {
        md(
            "Embed",
            vec![
                ("target", sv(&str_or_empty(get(element, "target")))),
                ("raw_options", sv(&str_or_empty(get(element, "raw_options")))),
            ],
        )
    }

    fn transform_bibliography(&self, bib: &Value) -> Value {
        let mut blocks: Vec<Res> = Vec::new();
        if let Some(title) = get(bib, "title") {
            if !title.is_null() {
                blocks.push(Res::Model(md(
                    "Heading",
                    vec![
                        ("level", Value::Number(2.into())),
                        ("text", sv(&str_or_empty(Some(title)))),
                    ],
                )));
            }
        }
        for entry in as_array_or_empty(get(bib, "entries")) {
            if let Ok(res) = self.transform_value(entry) {
                flatten_res(res, &mut blocks);
            }
        }
        let mut pairs: Vec<(&str, Value)> = Vec::new();
        if let Some(id) = get(bib, "id") {
            if !id.is_null() {
                pairs.push(("id", sv(&str_or_empty(Some(id)))));
            }
        }
        pairs.push((
            "blocks",
            Value::Array(blocks.into_iter().map(Res::into_value).collect()),
        ));
        md("Document", pairs)
    }

    fn transform_bibliography_entry(&self, entry: &Value) -> Value {
        let document_id = get(entry, "document_id").filter(|v| !v.is_null());
        let anchor_name = get(entry, "anchor_name").filter(|v| !v.is_null());
        let label = document_id
            .or(anchor_name)
            .map(|v| str_or_empty(Some(v)))
            .unwrap_or_default();
        let ref_text = str_or_empty(get(entry, "ref_text"));
        let display = if label.is_empty() {
            ref_text
        } else {
            format!("{label}: {ref_text}")
        };
        let text = convert_asciidoc_markers_to_markdown(&display);
        md("Paragraph", vec![("text", sv(&text))])
    }
}

fn rstrip_is_empty(s: &str) -> bool {
    ruby_strip(s).is_empty()
}

fn paragraphs_from_content(content: &str) -> Vec<Value> {
    if content.is_empty() {
        return Vec::new();
    }
    let re = PARAGRAPH_SPLIT.get_or_init(|| Regex::new(r"\n\s*\n").unwrap());
    let mut parts: Vec<String> = re.split(content).map(str::to_string).collect();
    while parts.last().map(|p| p.is_empty()).unwrap_or(false) {
        parts.pop();
    }
    parts
        .iter()
        .map(|chunk| md("Paragraph", vec![("text", sv(&ruby_strip(chunk)))]))
        .collect()
}

static PARAGRAPH_SPLIT: OnceLock<Regex> = OnceLock::new();

fn build_attached_definition_item(block: &Value) -> Value {
    let content = match ctype(block) {
        Some(t) if is_core_children_content_type(t) => core_flat_text(block),
        _ => String::new(),
    };
    md("DefinitionItem", vec![("content", sv(&content))])
}

fn terms_for(item: &Value) -> Vec<String> {
    let collection = get(item, "terms").and_then(Value::as_array);
    if let Some(terms) = collection {
        if !terms.is_empty() {
            return terms.iter().map(|t| str_or_empty(Some(t))).collect();
        }
    }
    let primary = str_or_empty(get(item, "term"));
    if primary.is_empty() {
        Vec::new()
    } else {
        vec![primary]
    }
}

fn strip_cell_callouts(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    while i < bytes.len() {
        // Try to match `\s*<\d+>(?=\s|\z)` at position i.
        let mut j = i;
        while j < bytes.len() && is_ruby_ws_bytes(bytes[j]) {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'<' {
            let mut k = j + 1;
            let digits_start = k;
            while k < bytes.len() && bytes[k].is_ascii_digit() {
                k += 1;
            }
            if k > digits_start && k < bytes.len() && bytes[k] == b'>' {
                let after = k + 1;
                let followed_ok = after >= bytes.len() || is_ruby_ws_bytes(bytes[after]);
                if followed_ok {
                    i = after;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_ruby_ws_bytes(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn strip_callout_markers(code: &str, callouts: &[Value]) -> String {
    if callouts.is_empty() {
        return code.to_string();
    }
    let mut indices: Vec<i64> = Vec::new();
    for callout in callouts {
        if let Some(idx) = get(callout, "index").and_then(Value::as_i64) {
            if !indices.contains(&idx) {
                indices.push(idx);
            }
        }
    }
    if indices.is_empty() {
        return code.to_string();
    }
    let joined = indices
        .iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join("|");
    let pattern = format!(r"<\s*(?:{joined})\s*>");
    let re = Regex::new(&pattern).expect("callout marker regex");
    code.lines()
        .map(|line| ruby_rstrip(&re.replace_all(line, "")))
        .collect::<Vec<_>>()
        .join("\n")
}

fn resolve_format_type(element: &Value) -> Option<String> {
    match ctype(element).unwrap_or("") {
        "BoldElement" => Some("bold".to_string()),
        "ItalicElement" => Some("italic".to_string()),
        "MonospaceElement" => Some("monospace".to_string()),
        "UnderlineElement" => Some("underline".to_string()),
        "StrikethroughElement" => Some("strikethrough".to_string()),
        "SubscriptElement" => Some("subscript".to_string()),
        "SuperscriptElement" => Some("superscript".to_string()),
        "HighlightElement" => Some("highlight".to_string()),
        "LinkElement" => Some("link".to_string()),
        "CrossReferenceElement" => Some("xref".to_string()),
        "CitationElement" => Some("citation".to_string()),
        "StemElement" => Some("stem".to_string()),
        "FootnoteElement" => Some("footnote".to_string()),
        "HardLineBreakElement" => Some("hard_line_break".to_string()),
        "TextElement" => Some("text".to_string()),
        "SpanElement" => Some("span".to_string()),
        "TermElement" => Some("term".to_string()),
        "LineBreakElement" => Some("line_break".to_string()),
        _ => get(element, "format_type")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

fn semantic_type_of_class(t: &str) -> Option<&'static str> {
    Some(match t {
        "AbstractBlock" => "abstract",
        "CommentBlock" => "comment",
        "ExampleBlock" => "example",
        "FrontmatterBlock" => "frontmatter",
        "HorizontalRuleBlock" => "horizontal_rule",
        "ListingBlock" => "listing",
        "LiteralBlock" => "literal",
        "OpenBlock" => "open",
        "ParagraphBlock" => "paragraph",
        "PartintroBlock" => "partintro",
        "PassBlock" => "pass",
        "QuoteBlock" => "quote",
        "ReviewerBlock" => "reviewer",
        "SidebarBlock" => "sidebar",
        "SourceBlock" => "source_code",
        "StemBlock" => "stem",
        "VerseBlock" => "verse",
        _ => return None,
    })
}

fn resolve_semantic_type(block: &Value) -> Option<String> {
    if let Some(s) = semantic_type_of_class(ctype(block).unwrap_or("")) {
        return Some(s.to_string());
    }
    get(block, "block_semantic_type")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn resolve_markdown_semantic(block: &Value) -> Option<String> {
    if let Some(semantic) = resolve_semantic_type(block) {
        return Some(semantic);
    }
    let delimiter = get(block, "delimiter_type").and_then(Value::as_str)?;
    match delimiter {
        "```" | "~" => Some("source_code".to_string()),
        ">" => Some("quote".to_string()),
        "---" | "***" | "___" => Some("horizontal_rule".to_string()),
        "++++" => Some("pass".to_string()),
        _ => None,
    }
}

// A generic CoreModel::Block whose block_semantic_type names a role
// (not one of the hub's own structural semantics) round-trips through
// the Metanorma Markdown extension-block model.
const INTERNAL_BLOCK_SEMANTICS: &[&str] = &[
    "paragraph",
    "comment",
    "source_code",
    "listing",
    "literal",
    "pass",
    "stem",
    "quote",
    "open",
    "sidebar",
    "verse",
    "partintro",
    "abstract",
    "horizontal_rule",
    "reviewer",
    "frontmatter",
    "table",
    "thematic_break",
    "line_break",
    "page_break",
    "include",
    "unparsed",
    "tag",
    "unknown",
    "generic",
];

fn extension_block_role(block: &Value) -> Option<String> {
    if ctype(block) != Some("Block") {
        return None;
    }
    let role = get(block, "block_semantic_type").and_then(Value::as_str)?;
    let role = role.strip_prefix("markdown_extension:").unwrap_or(role);
    if role.is_empty() || INTERNAL_BLOCK_SEMANTICS.contains(&role) {
        return None;
    }
    Some(role.to_string())
}

fn cgi_escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn convert_asciidoc_markers_to_markdown(text: &str) -> String {
    let mut result = text.to_string();
    // footnote:[text] -> ^[text]
    if let Ok(re) = Regex::new(r"footnote:\[(.*?)\]") {
        result = re.replace_all(&result, "^[$1]").to_string();
    }
    // [smallcap]#text# -> text
    if let Ok(re) = Regex::new(r"\[smallcap\]#(.*?)#") {
        result = re.replace_all(&result, "$1").to_string();
    }
    // *text* -> **text** (avoid **text**)
    let mut out = String::new();
    let chars: Vec<char> = result.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '*'
            && (i == 0 || chars[i - 1] != '*')
            && i + 1 < chars.len()
            && chars[i + 1] != '*'
        {
            if let Some(close) = (i + 1..chars.len())
                .find(|&j| chars[j] == '*' && (j + 1 == chars.len() || chars[j + 1] != '*'))
            {
                out.push_str("**");
                for c in &chars[i + 1..close] {
                    out.push(*c);
                }
                out.push_str("**");
                i = close + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    // _text_ -> *text* (avoid __text__)
    let chars: Vec<char> = out.chars().collect();
    let mut out2 = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '_'
            && (i == 0 || chars[i - 1] != '_')
            && i + 1 < chars.len()
            && chars[i + 1] != '_'
        {
            if let Some(close) = (i + 1..chars.len())
                .find(|&j| chars[j] == '_' && (j + 1 == chars.len() || chars[j + 1] != '_'))
            {
                out2.push('*');
                for c in &chars[i + 1..close] {
                    out2.push(*c);
                }
                out2.push('*');
                i = close + 1;
                continue;
            }
        }
        out2.push(chars[i]);
        i += 1;
    }
    out2
}

fn extract_frontmatter<'a>(children: &'a [Value]) -> (&'a [Value], Option<String>) {
    let Some(first) = children.first() else {
        return (children, None);
    };
    if ctype(first) != Some("FrontmatterBlock") {
        return (children, None);
    }
    let yaml = frontmatter_to_yaml(first);
    let frontmatter = if yaml.is_empty() { None } else { Some(yaml) };
    (&children[1..], frontmatter)
}

fn ial_block_for(attrs: &[Value]) -> Option<Value> {
    if attrs.is_empty() {
        return None;
    }
    let mut id_attr: Option<&Value> = None;
    let mut named: Vec<(String, String)> = Vec::new();
    let mut classes: Vec<String> = Vec::new();
    for attr in attrs {
        let name = get(attr, "name").and_then(Value::as_str).unwrap_or("");
        let value = str_or_empty(get(attr, "value"));
        match name {
            "id" => {
                if id_attr.is_none() {
                    id_attr = Some(attr);
                }
            }
            "class" => classes.push(value),
            other => named.push((other.to_string(), value)),
        }
    }
    let mut id: Option<String> = id_attr.map(|a| str_or_empty(get(a, "value")));
    if let Some(existing) = &id {
        if existing.is_empty() {
            named.push(("id".to_string(), String::new()));
            id = None;
        }
    }
    if id.is_none() && classes.is_empty() && named.is_empty() {
        return None;
    }
    let mut pairs: Vec<(&str, Value)> = Vec::new();
    if let Some(id) = &id {
        pairs.push(("id", sv(id)));
    }
    pairs.push((
        "classes",
        Value::Array(classes.iter().map(|c| sv(c)).collect()),
    ));
    let named_values: Vec<Value> = named
        .iter()
        .map(|(name, value)| md("NamedValue", vec![("name", sv(name)), ("value", sv(value))]))
        .collect();
    pairs.push(("attributes", Value::Array(named_values)));
    Some(md("AttributeList", pairs))
}
