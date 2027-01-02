//! AsciiDoc format-model JSON -> CoreModel hub JSON transform.
//!
//! This is a Rust port of the Ruby `Ceradoc::AsciiDoc::Transform::ToCoreModel`
//! pipeline (`ceradoc/lib/ceradoc/asciidoc/transform/`): document, section,
//! block, list, table, inline, and other element transformers plus the
//! text-extraction / inline-visitor / callout-merger / frontmatter helpers.
//!
//! The input is the inflated AsciiDoc format-model wire JSON produced by
//! `Engine::parse("document", input)`; the output is the CoreModel hub wire
//! JSON (`"type"` discriminator) that Ruby's `Ceradoc.parse(input,
//! format: :asciidoc).to_json` emits.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::wire;
use crate::Engine;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Transform an AsciiDoc format-model `Document` JSON value into the
/// CoreModel `DocumentElement` JSON value.
///
/// Inline re-parsing (nested marks, definition-list terms) needs the grammar
/// artifact, so this convenience entry point lazily builds an engine from the
/// sealed artifact embedded at compile time. Callers that already hold an
/// [`Engine`] should use [`transform_with_engine`] (or
/// [`Engine::parse_to_core`]) to reuse it.
pub fn adoc_to_core(format_model: &Value) -> Result<Value, String> {
    let engine = embedded_engine()?;
    transform_with_engine(engine, format_model)
}

/// Transform a format-model document using an existing engine for inline
/// re-parsing.
pub fn transform_with_engine(engine: &Engine, format_model: &Value) -> Result<Value, String> {
    Xf { engine, rich: false, doc_attributes: None }.transform_document(format_model)
}

/// Transform a single AsciiDoc format-model node (or array) to its
/// CoreModel wire representation, using the embedded engine for inline
/// re-parsing. Documents route through the full document transform.
pub fn adoc_element_to_core(format_model: &Value) -> Result<Value, String> {
    let engine = embedded_engine()?;
    let xf = Xf { engine, rich: false, doc_attributes: None };
    let mut value = xf
        .transform_value(format_model)?
        .ok_or_else(|| "transform produced no value".to_string())?;
    crate::document_profile::assign(&mut value);
    Ok(value)
}


/// Like [`transform_with_engine`] but carries the in-memory
/// `term_children`/`definition_children` collections on DefinitionItem
/// nodes (the fields Ruby's DefinitionItem keeps outside the wire
/// serialization), used by the Rust cross-format conversion fast path.
pub fn transform_with_engine_rich(
    engine: &Engine,
    format_model: &Value,
) -> Result<Value, String> {
    Xf { engine, rich: true, doc_attributes: None }.transform_document(format_model)
}

static EMBEDDED_ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();

/// The embedded AsciiDoc artifact's engine, loaded once (the batch lane's
/// default AsciiDoc engine).
pub(crate) fn embedded_engine() -> Result<&'static Engine, String> {
    match EMBEDDED_ENGINE.get_or_init(|| {
        let artifact = include_str!("../grammar/ceradoc-adoc.artifact.json");
        Engine::new(artifact)
    }) {
        Ok(engine) => Ok(engine),
        Err(err) => Err(err.clone()),
    }
}

// ---------------------------------------------------------------------------
// Small JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn field_or_null(v: &Value, key: &str) -> Value {
    get(v, key).cloned().unwrap_or(Value::Null)
}

fn model_of(v: &Value) -> Option<&str> {
    v.as_object()
        .and_then(|m| m.get("model"))
        .and_then(Value::as_str)
}

fn type_of(v: &Value) -> Option<&str> {
    v.as_object()
        .and_then(|m| m.get("type"))
        .and_then(Value::as_str)
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    match get(v, key) {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn str_or_empty(v: &Value, key: &str) -> String {
    str_field(v, key).unwrap_or_default()
}

fn sv(s: &str) -> Value {
    Value::String(s.to_string())
}

fn sopt(s: Option<String>) -> Value {
    match s {
        Some(s) => Value::String(s),
        None => Value::Null,
    }
}

fn nopt(n: Option<i64>) -> Value {
    match n {
        Some(n) => Value::Number(n.into()),
        None => Value::Null,
    }
}

fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

fn value_to_s(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Array(items)) => items.iter().map(|x| value_to_s(Some(x))).collect(),
        Some(Value::Object(_)) => String::new(),
    }
}

fn is_ruby_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0c' | '\x0b')
}

/// Ruby `String#strip` (ASCII whitespace + NUL).
fn ruby_strip(s: &str) -> String {
    s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
        .to_string()
}

fn trim_start_ruby(s: &str) -> &str {
    s.trim_start_matches(is_ruby_space)
}

fn trim_end_ruby(s: &str) -> &str {
    s.trim_end_matches(is_ruby_space)
}

fn ruby_to_i_and_rest(s: &str) -> i64 {
    let trimmed = s.trim_start();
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

fn level_is_zero(v: &Value) -> bool {
    match get(v, "level") {
        None | Some(Value::Null) => true,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) == 0,
        Some(Value::String(s)) => ruby_to_i_and_rest(s) == 0,
        Some(_) => false,
    }
}

fn core(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), v);
    }
    wire::materialize("core", model, &map)
}

fn text_content(text: &str) -> Value {
    core("TextContent", vec![("text", sv(text))])
}

fn is_core_inline_element_type(t: &str) -> bool {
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
            | "TextElement"
            | "SpanElement"
            | "TermElement"
            | "HardLineBreakElement"
            | "LineBreakElement"
    )
}

fn is_block_type(t: &str) -> bool {
    matches!(
        t,
        "Block"
            | "ParagraphBlock"
            | "SourceBlock"
            | "ListingBlock"
            | "LiteralBlock"
            | "PassBlock"
            | "StemBlock"
            | "ExampleBlock"
            | "QuoteBlock"
            | "SidebarBlock"
            | "OpenBlock"
            | "AnnotationBlock"
            | "ReviewerBlock"
            | "AbstractBlock"
            | "PartintroBlock"
            | "VerseBlock"
            | "CommentBlock"
            | "FrontmatterBlock"
            | "HorizontalRuleBlock"
            | "TableCell"
    )
}

fn is_adoc_block_level(m: &str) -> bool {
    matches!(
        m,
        "Admonition"
            | "Paragraph"
            | "CommentBlock"
            | "Image::BlockImage"
            | "List::Unordered"
            | "List::Ordered"
            | "List::Definition"
            | "List::Core"
            | "Section"
            | "Table"
            | "Attached"
    ) || m.starts_with("Block::")
}

fn is_adoc_image_core(m: &str) -> bool {
    matches!(
        m,
        "Image::Core" | "Image::BlockImage" | "Image::InlineImage"
    )
}

fn adoc_has_content_attr(m: &str) -> bool {
    matches!(
        m,
        "Paragraph"
            | "Admonition"
            | "List::Item"
            | "Title"
            | "Section"
            | "Table"
            | "TableCell"
            | "ReviewerNote"
            | "Inline::Bold"
            | "Inline::Italic"
            | "Inline::Monospace"
            | "Inline::Highlight"
            | "Inline::Strikethrough"
            | "Inline::Subscript"
            | "Inline::Superscript"
            | "Inline::Quotation"
            | "Inline::Passthrough"
    )
}

fn alt_or_src(v: &Value) -> String {
    match get(v, "alt") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => match get(v, "src") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        },
        Some(other) => value_to_s(Some(other)),
    }
}

fn link_text(v: &Value) -> String {
    match get(v, "name") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => match get(v, "path") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        },
        Some(other) => value_to_s(Some(other)),
    }
}

// ---------------------------------------------------------------------------
// Text extract visitor (port of Transform::TextExtractVisitor)
// ---------------------------------------------------------------------------

pub(crate) fn extract_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(items) => extract_text_array(items),
        Value::Object(_) => {
            if let Some(m) = model_of(v) {
                return match m {
                    "TextElement" => match get(v, "content") {
                        Some(c) => extract_text(c),
                        None => String::new(),
                    },
                    "Term" => value_to_s(get(v, "term")),
                    "Inline::Link" => link_text(v),
                    "Inline::CrossReference" => str_field(v, "href").unwrap_or_default(),
                    "Inline::Citation" => {
                        crate::citation::string_list(get(v, "keys")).join(",")
                    }
                    "Inline::Stem" => value_to_s(get(v, "content")),
                    "Inline::Footnote" => match get(v, "text") {
                        None | Some(Value::Null) => String::new(),
                        Some(t) => extract_text(t),
                    },
                    "Inline::AttributeReference" => {
                        format!("{{{}}}", value_to_s(get(v, "name")))
                    }
                    _ if is_adoc_image_core(m) => alt_or_src(v),
                    "Inline::Span" => value_to_s(get(v, "text")),
                    "Inline::Macro" => {
                        let name = str_field(v, "name").unwrap_or_default();
                        let target = value_to_s(get(v, "target"));
                        let text = value_to_s(get(v, "text"));
                        if name == "term" && !target.is_empty() {
                            if text.is_empty() {
                                target
                            } else {
                                format!("{target},{text}")
                            }
                        } else {
                            text
                        }
                    }
                    "List::Core" | "List::Unordered" | "List::Ordered" | "List::Definition" => {
                        match get(v, "items") {
                            Some(items) => extract_text(items),
                            None => String::new(),
                        }
                    }
                    "List::DefinitionItem" => {
                        let terms = match get(v, "terms") {
                            Some(x) => extract_text(x),
                            None => String::new(),
                        };
                        let contents = match get(v, "contents") {
                            Some(x) => extract_text(x),
                            None => String::new(),
                        };
                        let parts: Vec<&str> = [terms.as_str(), contents.as_str()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect();
                        parts.join(": ")
                    }
                    _ if m.starts_with("Block::") => match get(v, "lines") {
                        Some(lines) => extract_text(lines),
                        None => String::new(),
                    },
                    "LineBreak" | "CommentLine" | "CommentBlock" => String::new(),
                    _ => {
                        if adoc_has_content_attr(m) {
                            match get(v, "content") {
                                Some(Value::Null) | None => String::new(),
                                Some(c) => extract_text(c),
                            }
                        } else {
                            String::new()
                        }
                    }
                };
            }
            if let Some(t) = type_of(v) {
                // CoreModel nodes: TextContent, Image, InlineElement, ListBlock.
                return match t {
                    "TextContent" => str_or_empty(v, "text"),
                    "Image" => alt_or_src(v),
                    "ListBlock" => extract_core_listblock(v),
                    _ if is_core_inline_element_type(t) => str_or_empty(v, "content"),
                    _ => String::new(),
                };
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn extract_text_array(items: &[Value]) -> String {
    let len = items.len();
    let mut parts: Vec<String> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let text = extract_text(item);
        if text.is_empty() {
            continue;
        }
        parts.push(text);
        if idx == len - 1 {
            continue;
        }
        if model_of(item) == Some("TextElement") && text_element_line_break(item) == "\n" {
            parts.push(" ".to_string());
        }
    }
    parts.concat()
}

fn text_element_line_break(v: &Value) -> String {
    match get(v, "line_break") {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn extract_core_listblock(v: &Value) -> String {
    let Some(items) = get(v, "items").and_then(Value::as_array) else {
        return String::new();
    };
    let rendered: Vec<String> = items
        .iter()
        .map(|item| match get(item, "content") {
            Some(c) => extract_text(c),
            None => String::new(),
        })
        .collect();
    rendered.join(" ")
}

// ---------------------------------------------------------------------------
// Ruby model to_s / to_adoc subset needed by definition-list text extraction
// ---------------------------------------------------------------------------

fn escape_characters(content: &str, ch: char) -> String {
    let mut out = String::new();
    let mut prev: Option<char> = None;
    for c in content.chars() {
        if c == ch && prev != Some('\\') {
            out.push('\\');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_punct_char(c: char) -> bool {
    c.is_ascii_punctuation()
}

/// Escape plain-text `#` runs that could form AsciiDoc highlight markup
/// on re-parse (ceradoc-ruby#719): a run of two or more pairs with a later
/// `##` run on the same line (the unconstrained `##text##` form); a single
/// `#` pairs with the next `#` on its line when the opener is not preceded
/// by a word character, the content is not empty and the closer is not
/// followed by a word character. A lone `#` with no partner (e.g. `#376`)
/// stays untouched.
fn escape_hash_delimiters(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut dangerous = vec![false; chars.len()];
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '#' || (i > 0 && chars[i - 1] == '\\') {
            i += 1;
            continue;
        }
        let mut stop = i;
        while stop < chars.len() && chars[stop] == '#' {
            stop += 1;
        }
        if stop - i >= 2 {
            if let Some(closing) = hash_unconstrained_close(&chars, stop) {
                for flag in dangerous.iter_mut().take(stop).skip(i) {
                    *flag = true;
                }
                let closing_end = hash_run_end(&chars, closing);
                for flag in dangerous.iter_mut().take(closing_end).skip(closing) {
                    *flag = true;
                }
            }
        } else if i == 0 || !is_word_char(chars[i - 1]) {
            if let Some(closer) = hash_pair_closer(&chars, i) {
                dangerous[i] = true;
                dangerous[closer] = true;
            }
        }
        i = stop;
    }
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.iter().enumerate() {
        if dangerous[index] {
            out.push('\\');
        }
        out.push(*ch);
    }
    out
}

fn hash_pair_closer(chars: &[char], index: usize) -> Option<usize> {
    let first = *chars.get(index + 1)?;
    if first == '#' || first == '\n' {
        return None;
    }
    let mut closer = index + 2;
    while closer < chars.len() && chars[closer] != '\n' && chars[closer] != '#' {
        closer += 1;
    }
    if closer >= chars.len() || chars[closer] != '#' {
        return None;
    }
    if chars[closer - 1] == '\\' || closer <= index + 1 {
        return None;
    }
    if let Some(&after) = chars.get(closer + 1) {
        if after == '#' || is_word_char(after) {
            return None;
        }
    }
    Some(closer)
}

fn hash_run_end(chars: &[char], start: usize) -> usize {
    let mut stop = start;
    while stop < chars.len() && chars[stop] == '#' {
        stop += 1;
    }
    stop
}

/// The start of the `##` run that closes the unconstrained highlight
/// opened at the run ending at `stop`, or `None` when no closing run
/// follows on the same line.
fn hash_unconstrained_close(chars: &[char], stop: usize) -> Option<usize> {
    let first = *chars.get(stop)?;
    if first == '\n' {
        return None;
    }
    let mut k = stop;
    while k < chars.len() && chars[k] != '\n' && chars[k] != '#' {
        k += 1;
    }
    if k >= chars.len() || chars[k] != '#' {
        return None;
    }
    if k > 0 && chars[k - 1] == '\\' {
        return None;
    }
    if hash_run_end(chars, k) - k < 2 {
        return None;
    }
    Some(k)
}

/// Ruby `Ceradoc::Util::AsciiDoc.escape_text_delimiters`.
fn escape_text_delimiters(text: &str) -> String {
    let text = escape_hash_delimiters(text);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '`' | '*' | '_' | '~' | '^') && (i == 0 || chars[i - 1] != '\\') {
            let start = i;
            let mut j = i;
            while j < chars.len() && matches!(chars[j], '`' | '*' | '_' | '~' | '^') {
                j += 1;
            }
            let run = &chars[start..j];
            let before = if start == 0 {
                None
            } else {
                Some(chars[start - 1])
            };
            let after = if j >= chars.len() {
                None
            } else {
                Some(chars[j])
            };
            let boundary = |c: Option<char>| c.is_none() || c.map(is_ruby_space).unwrap_or(true);
            let word = |c: Option<char>| c.map(is_word_char).unwrap_or(false);
            let punct = |c: Option<char>| c.map(is_punct_char).unwrap_or(false);
            let opens = boundary(before) && word(after);
            let closes = word(before) && (boundary(after) || punct(after));
            let transition = opens || closes;
            let dangerous = match run[0] {
                '`' => true,
                '^' => transition,
                _ => run.len() >= 2 || transition,
            };
            if dangerous {
                for ch in run {
                    out.push('\\');
                    out.push(*ch);
                }
            } else {
                for ch in run {
                    out.push(*ch);
                }
            }
            i = j;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// XML-like helper structs for the transform context
// ---------------------------------------------------------------------------

struct Xf<'a> {
    engine: &'a Engine,
    rich: bool,
    /// Document attributes (`:stem:` and friends) for the block transforms
    /// that resolve a format default from the document header.
    doc_attributes: Option<&'a HashMap<String, String>>,
}

impl<'a> Xf<'a> {
    // -- Inline re-parse through the grammar artifact -----------------------

    fn engine_text_any(&self, text: &str) -> Result<Option<Value>, String> {
        match self.engine.parse_shape("text_any", text) {
            Ok(raw) => match self.engine.inflate(&raw) {
                Ok(value) => Ok(Some(value)),
                Err(err) => Err(err),
            },
            Err(_) => Ok(None),
        }
    }

    /// `ToCoreModel.parse_inline_text` — returns the parsed adoc inline
    /// content array (or `[raw]` when the text is plain / fails to parse).
    fn parse_inline_text(&self, raw: &str) -> Result<Vec<Value>, String> {
        if ruby_strip(raw).is_empty() {
            return Ok(vec![]);
        }
        let text = raw.to_string();
        match self.engine_text_any(&text)? {
            None => Ok(vec![Value::String(text)]),
            Some(value) => match value {
                Value::Array(items) => Ok(items),
                Value::Object(_) if model_of(&value) == Some("TextElement") => {
                    match get(&value, "content") {
                        Some(Value::Array(items)) => Ok(items.clone()),
                        Some(other) => Ok(vec![other.clone()]),
                        None => Ok(vec![Value::Null]),
                    }
                }
                Value::Object(_) if model_of(&value).is_some() => Ok(vec![value]),
                _ => Ok(vec![Value::String(text)]),
            },
        }
    }

    /// `ToCoreModel.parse_and_transform_inline` — returns a String when the
    /// transformed content is all TextContent, else the CoreModel array.
    fn parse_and_transform_inline(&self, text: &str) -> Result<Value, String> {
        if ruby_strip(text).is_empty() {
            return Ok(Value::String(text.to_string()));
        }
        let stripped = ruby_strip(text);
        let content_array: Vec<Value> = if stripped.is_empty() {
            vec![Value::String(String::new())]
        } else {
            match self.engine_text_any(&stripped)? {
                None => vec![Value::String(stripped.clone())],
                Some(value) => match value {
                    Value::Array(items) => items,
                    other => vec![other],
                },
            }
        };
        let transformed = self.transform_inline_content(&Value::Array(content_array))?;
        let all_text = transformed
            .iter()
            .all(|node| type_of(node) == Some("TextContent"));
        if all_text {
            let joined: String = transformed
                .iter()
                .map(|n| str_or_empty(n, "text"))
                .collect();
            Ok(Value::String(joined))
        } else {
            Ok(Value::Array(transformed))
        }
    }

    // -- Document title / id / metadata helpers -----------------------------

    // Inline nodes of a section title: the format model keeps `title.content`
    // as plain text, so parse it through the inline grammar to carry xrefs,
    // formatting and macros as typed CoreModel children.
    fn title_inline_children(&self, title: &Value) -> Result<Vec<Value>, String> {
        if title.is_null() {
            return Ok(vec![]);
        }
        let content = if model_of(title) == Some("Title") {
            field_or_null(title, "content")
        } else {
            title.clone()
        };
        let text = match &content {
            Value::String(s) => s.clone(),
            Value::Array(items) => items.iter().map(extract_text).collect(),
            Value::Null => return Ok(vec![]),
            other => extract_text(other),
        };
        if text.is_empty() {
            return Ok(vec![]);
        }
        match self.parse_and_transform_inline(&text)? {
            Value::Array(items) => Ok(items),
            Value::String(s) => {
                if s.is_empty() {
                    Ok(vec![])
                } else {
                    Ok(vec![text_content(&s)])
                }
            }
            Value::Null => Ok(vec![]),
            other => Ok(vec![other]),
        }
    }

    fn extract_title_text(&self, title: &Value) -> Option<String> {
        if title.is_null() {
            return None;
        }
        if model_of(title) != Some("Title") {
            return Some(match title {
                Value::String(s) => s.clone(),
                other => value_to_s(Some(other)),
            });
        }
        let content = field_or_null(title, "content");
        if content.is_null() {
            return Some(String::new());
        }
        if let Value::String(s) = &content {
            return Some(s.clone());
        }
        if let Value::Array(items) = &content {
            let joined: String = items.iter().map(extract_text).collect();
            return Some(joined);
        }
        Some(extract_text(&content))
    }

    fn document_title(&self, doc: &Value) -> Result<Option<String>, String> {
        match get(doc, "header") {
            None => Ok(Some(String::new())), // default Header(title: Title(content: ''))
            Some(Value::Null) => Ok(None),
            Some(header) => match get(header, "title") {
                None | Some(Value::Null) => Ok(None),
                Some(t) => Ok(self.extract_title_text(t)),
            },
        }
    }

    // -- Document transform -------------------------------------------------

    fn transform_document(&self, doc: &Value) -> Result<Value, String> {
        // A named footnote reference (`footnote:name[]`) repeats the named
        // footnote's text, as Asciidoctor does (ceradoc-ruby#756): resolve it
        // in the format model so both the inline children and the flat
        // content strings carry the repeated text.
        let resolved = has_named_footnote(doc).then(|| {
            let mut cloned = doc.clone();
            resolve_named_footnote_texts(&mut cloned);
            cloned
        });
        let doc = resolved.as_ref().unwrap_or(doc);

        // DocumentAttributeEntries.hoist! (only fires when TextElement
        // content is a scalar String on the wire).
        let mut hoisted: Vec<(String, String)> = Vec::new();
        let mut sections_values: Vec<Value> = match get(doc, "sections") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        sections_values = hoist_walk(&sections_values, &mut hoisted);
        sections_values = normalize_section_forest(sections_values);

        // Document attributes metadata.
        let (attributes_value, attributes_map) = self.build_document_attributes(doc, &hoisted);

        // Title / header.
        let title_text = self.document_title(doc)?;

        let child_xf = Xf {
            engine: self.engine,
            rich: self.rich,
            doc_attributes: Some(&attributes_map),
        };
        let mut children = child_xf.transform_array(&sections_values)?;
        children = callout_merge(children);

        // Prepend frontmatter block. A block that carries no mapping (a
        // bare YAML sequence, or empty) still models as an empty
        // FrontmatterBlock: dropping it would lose the block on the
        // round trip (ceradoc-ruby#723).
        if let Some(Value::String(frontmatter)) = get(doc, "frontmatter") {
            let block = self.frontmatter_block(frontmatter)?;
            children.insert(0, block);
        }

        // Insert the level-0 title heading after any frontmatter blocks.
        children = self.insert_title_heading(children, &title_text, &doc_id(doc));

        // Resolve `{name}` attribute references in the body.
        children = self.resolve_attribute_references(children, &attributes_value, &attributes_map);

        let doc_id_value = match get(doc, "id") {
            Some(Value::String(s)) => sv(s),
            Some(Value::Null) | None => Value::Null,
            Some(other) => other.clone(),
        };

        let mut result = core(
            "DocumentElement",
            vec![
                ("id", doc_id_value),
                ("title", sopt(title_text)),
                ("attributes", attributes_value),
                ("children", Value::Array(children)),
            ],
        );
        crate::document_profile::assign(&mut result);
        Ok(result)
    }

    fn build_document_attributes(
        &self,
        doc: &Value,
        hoisted: &[(String, String)],
    ) -> (Value, HashMap<String, String>) {
        let field = get(doc, "document_attributes");
        let explicitly_nil = matches!(field, Some(Value::Null));

        let mut entries: Vec<MetaEntry> = Vec::new();
        if let Some(attrs) = field {
            if let Some(map) = attrs.as_object() {
                if let Some(Value::Array(data)) = map.get("data") {
                    for attr in data {
                        metadata_add_from_attribute(&mut entries, attr);
                    }
                }
            }
        }
        for (key, value) in hoisted {
            metadata_add(&mut entries, Some(key.clone()), Some(value.clone()));
        }

        let attributes_value = if explicitly_nil && hoisted.is_empty() {
            Value::Null
        } else {
            metadata_value(&entries)
        };

        let mut lookup: HashMap<String, String> = HashMap::new();
        for (key, value) in &entries {
            if let Some(k) = key {
                lookup
                    .entry(k.clone())
                    .or_insert_with(|| value.clone().unwrap_or_default());
            }
        }
        (attributes_value, lookup)
    }

    fn insert_title_heading(
        &self,
        mut children: Vec<Value>,
        title_text: &Option<String>,
        doc_id: &Option<String>,
    ) -> Vec<Value> {
        let Some(title) = title_text else {
            return children;
        };
        if ruby_strip(title).is_empty() {
            return children;
        }
        let already = children
            .iter()
            .any(|child| type_of(child) == Some("HeaderElement") && level_is_zero(child));
        if already {
            return children;
        }
        let title_id = match doc_id {
            Some(id) => Some(id.clone()),
            None => generate_id(Some(title.as_str()), None),
        };
        let title_children = self.title_inline_children(&sv(title)).unwrap_or_default();
        let mut attrs: Vec<(&str, Value)> = vec![
            ("level", Value::Number(0.into())),
            ("title", sv(title)),
            ("content", sv(title)),
            ("id", sopt(title_id)),
        ];
        if !title_children.is_empty() {
            attrs.push(("title_children", Value::Array(title_children)));
        }
        let heading = core("HeaderElement", attrs);
        let frontmatter_count = children
            .iter()
            .filter(|c| type_of(c) == Some("FrontmatterBlock"))
            .count();
        let index = frontmatter_count.min(children.len());
        children.insert(index, heading);
        children
    }

    // -- Section transform --------------------------------------------------

    fn transform_section(&self, section: &Value, parent_id: Option<&str>) -> Result<Value, String> {
        let title_value = field_or_null(section, "title");
        let title_text = self.extract_title_text(&title_value);
        let title_children = self.title_inline_children(&title_value)?;

        let raw_id = get(section, "id");
        let explicit_id = matches!(raw_id, Some(Value::String(s)) if !s.is_empty());
        let section_id: Option<String> = match raw_id {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) | None => generate_id(title_text.as_deref(), parent_id),
            Some(other) => generate_id(title_text.as_deref(), parent_id)
                .or_else(|| Some(value_to_s(Some(other)))),
        };

        let contents: Vec<Value> = match get(section, "contents") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let mut content_children = self.transform_array(&contents)?;
        content_children = callout_merge(content_children);

        let nested: Vec<Value> = match get(section, "sections") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let mut nested_sections = Vec::new();
        for child in &nested {
            nested_sections.push(self.transform_section(child, section_id.as_deref())?);
        }

        let mut children = content_children;
        children.extend(nested_sections);

        let attribute_list = as_attribute_list(get(section, "attribute_list"));
        let attrs_value = match attribute_list {
            Some(list) => metadata_value(&attribute_list_metadata_entries(list)),
            None => Value::Null,
        };
        let lang = attribute_list.and_then(lang_from_attribute_list);

        let level: Value = match get(section, "title") {
            Some(Value::Object(_)) => match get(get(section, "title").unwrap(), "level_int") {
                Some(Value::Number(n)) => Value::Number(n.clone()),
                Some(Value::String(s)) => Value::String(s.clone()),
                Some(Value::Null) | None => Value::Null,
                Some(other) => other.clone(),
            },
            _ => Value::Null,
        };

        let mut attrs: Vec<(&str, Value)> = vec![
            ("id", sopt(section_id)),
            ("level", level),
            ("title", sopt(title_text)),
            ("children", Value::Array(children)),
            ("attributes", attrs_value),
            ("lang", sopt(lang)),
            ("source_line", field_or_null(section, "source_line")),
        ];
        if explicit_id {
            attrs.push(("explicit_id", Value::Bool(true)));
        }
        if !title_children.is_empty() {
            attrs.push(("title_children", Value::Array(title_children)));
        }
        Ok(core("SectionElement", attrs))
    }

    // -- Array / single dispatch -------------------------------------------

    fn transform_array(&self, items: &[Value]) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        for item in items {
            if let Some(value) = self.transform_value(item)? {
                out.push(value);
            }
        }
        Ok(out)
    }

    fn transform_value(&self, value: &Value) -> Result<Option<Value>, String> {
        match value {
            Value::Object(map) if map.contains_key("model") => self.transform_model(value),
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    if let Some(converted) = self.transform_value(item)? {
                        out.push(converted);
                    }
                }
                Ok(Some(Value::Array(out)))
            }
            other => Ok(Some(other.clone())),
        }
    }

    // -- Attribute reference resolver --------------------------------------

    fn resolve_attribute_references(
        &self,
        children: Vec<Value>,
        attributes_value: &Value,
        attributes: &HashMap<String, String>,
    ) -> Vec<Value> {
        if attributes.is_empty() {
            return children;
        }
        let _ = attributes_value;
        children
            .iter()
            .map(|child| self.resolve_visit(child, attributes))
            .collect()
    }

    fn resolve_visit(&self, node: &Value, attributes: &HashMap<String, String>) -> Value {
        if let Value::Array(items) = node {
            return Value::Array(
                items
                    .iter()
                    .map(|item| self.resolve_visit(item, attributes))
                    .collect(),
            );
        }
        let Some(t) = type_of(node) else {
            return node.clone();
        };
        if t == "DocumentElement" || t == "SectionElement" {
            return self.resolve_rebuild_children(node, attributes);
        }
        if t == "Table" {
            return self.resolve_rebuild_collection(node, "rows", attributes);
        }
        if t == "TableRow" {
            return self.resolve_rebuild_collection(node, "cells", attributes);
        }
        if is_block_type(t) {
            return self.resolve_rebuild_block(node, attributes);
        }
        if is_core_inline_element_type(t) {
            return self.resolve_inline(node, attributes);
        }
        node.clone()
    }

    fn resolve_rebuild_children(
        &self,
        node: &Value,
        attributes: &HashMap<String, String>,
    ) -> Value {
        let Some(children) = get(node, "children") else {
            return node.clone();
        };
        if children.is_null() {
            return node.clone();
        }
        let updated = if let Value::Array(items) = children {
            Value::Array(
                items
                    .iter()
                    .map(|c| self.resolve_visit(c, attributes))
                    .collect(),
            )
        } else {
            self.resolve_visit(children, attributes)
        };
        if &updated == children {
            return node.clone();
        }
        let mut copy = node.clone();
        if let Some(map) = copy.as_object_mut() {
            map.insert("children".to_string(), updated);
        }
        copy
    }

    fn resolve_rebuild_collection(
        &self,
        node: &Value,
        attr_name: &str,
        attributes: &HashMap<String, String>,
    ) -> Value {
        let Some(original) = get(node, attr_name) else {
            return node.clone();
        };
        if original.is_null() {
            return node.clone();
        }
        let updated = if let Value::Array(items) = original {
            Value::Array(
                items
                    .iter()
                    .map(|c| self.resolve_visit(c, attributes))
                    .collect(),
            )
        } else {
            self.resolve_visit(original, attributes)
        };
        if &updated == original {
            return node.clone();
        }
        let mut copy = node.clone();
        if let Some(map) = copy.as_object_mut() {
            map.insert(attr_name.to_string(), updated);
        }
        copy
    }

    fn resolve_rebuild_block(&self, node: &Value, attributes: &HashMap<String, String>) -> Value {
        if type_of(node) == Some("RawInlineElement") {
            return node.clone();
        }
        let Some(original_children) = get(node, "children") else {
            return node.clone();
        };
        if original_children.is_null() {
            return node.clone();
        }
        let updated_children = if let Value::Array(items) = original_children {
            Value::Array(
                items
                    .iter()
                    .map(|c| self.resolve_visit(c, attributes))
                    .collect(),
            )
        } else {
            self.resolve_visit(original_children, attributes)
        };

        let inline_resolvable = matches!(get(node, "content"), Some(Value::String(_)));
        let original_content = get(node, "content").cloned().unwrap_or(Value::Null);
        let updated_content = if inline_resolvable {
            if let Value::String(s) = &original_content {
                Value::String(resolve_content_string(s, attributes))
            } else {
                original_content.clone()
            }
        } else {
            original_content.clone()
        };

        let original_lines: Vec<Value> = match get(node, "lines") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let updated_lines: Vec<Value> = original_lines
            .iter()
            .map(|line| match line {
                Value::String(s) => Value::String(resolve_content_string(s, attributes)),
                other => other.clone(),
            })
            .collect();

        let children_changed = &updated_children != original_children;
        let content_changed = inline_resolvable && updated_content != original_content;
        let lines_changed = updated_lines != original_lines;
        if !children_changed && !content_changed && !lines_changed {
            return node.clone();
        }
        let mut copy = node.clone();
        if let Some(map) = copy.as_object_mut() {
            map.insert("children".to_string(), updated_children);
            if inline_resolvable {
                map.insert("content".to_string(), updated_content);
            }
            if lines_changed {
                map.insert("lines".to_string(), Value::Array(updated_lines));
            }
        }
        copy
    }

    fn resolve_inline(&self, node: &Value, attributes: &HashMap<String, String>) -> Value {
        let Some(t) = type_of(node) else {
            return node.clone();
        };
        if t == "RawInlineElement" {
            return node.clone();
        }
        let is_attr_ref = if t == "InlineElement" {
            get(node, "format_type").and_then(Value::as_str) == Some("attribute_reference")
        } else {
            false
        };
        if !is_attr_ref {
            return node.clone();
        }
        let Some(target) = get(node, "target").and_then(Value::as_str) else {
            return node.clone();
        };
        if target.is_empty() {
            return node.clone();
        }
        match attributes.get(target) {
            Some(value) => text_content(value),
            None => node.clone(),
        }
    }

    // -- Frontmatter --------------------------------------------------------

    #[cfg(not(target_arch = "wasm32"))]
    fn frontmatter_block(&self, text: &str) -> Result<Value, String> {
        frontmatter_block_native(text)
    }

    #[cfg(target_arch = "wasm32")]
    fn frontmatter_block(&self, text: &str) -> Result<Value, String> {
        Ok(crate::md_transform::frontmatter_block_from_yaml(text))
    }
}

// ---------------------------------------------------------------------------
// Document attribute hoisting (port of DocumentAttributeEntries)
// ---------------------------------------------------------------------------

fn normalize_section_forest(sections: Vec<Value>) -> Vec<Value> {
    let mut flat: Vec<Value> = Vec::new();
    for section in sections {
        flatten_sections(&section, &mut flat);
    }
    let mut roots: Vec<Value> = Vec::new();
    let mut stack: Vec<(i64, Value)> = Vec::new();
    for section in flat {
        let level = section_format_level(&section);
        loop {
            let top_level = match stack.last() {
                Some((top_level, _)) => *top_level,
                None => break,
            };
            if top_level < level {
                break;
            }
            let (_, finished) = stack.pop().unwrap();
            attach_section(&mut stack, &mut roots, finished);
        }
        let mut clean = section;
        if let Some(map) = clean.as_object_mut() {
            map.insert("sections".to_string(), Value::Array(Vec::new()));
        }
        stack.push((level, clean));
    }
    while let Some((_, finished)) = stack.pop() {
        attach_section(&mut stack, &mut roots, finished);
    }
    roots
}

fn flatten_sections(section: &Value, out: &mut Vec<Value>) {
    if model_of(section) == Some("Section") {
        let mut clean = section.clone();
        let children = match get(section, "sections").and_then(Value::as_array) {
            Some(items) => items.clone(),
            None => Vec::new(),
        };
        if let Some(map) = clean.as_object_mut() {
            map.insert("sections".to_string(), Value::Array(Vec::new()));
        }
        out.push(clean);
        for child in children {
            flatten_sections(&child, out);
        }
    } else {
        out.push(section.clone());
    }
}

fn section_format_level(section: &Value) -> i64 {
    get(section, "title")
        .and_then(|title| get(title, "level_int"))
        .and_then(Value::as_i64)
        .unwrap_or(1)
}

fn attach_section(stack: &mut Vec<(i64, Value)>, roots: &mut Vec<Value>, section: Value) {
    if let Some((_, parent)) = stack.last_mut() {
        if let Some(map) = parent.as_object_mut() {
            let mut children = match map.get("sections").and_then(Value::as_array) {
                Some(items) => items.clone(),
                None => Vec::new(),
            };
            children.push(section);
            map.insert("sections".to_string(), Value::Array(children));
            return;
        }
    }
    roots.push(section);
}

fn hoist_walk(nodes: &[Value], entries: &mut Vec<(String, String)>) -> Vec<Value> {
    let mut out = Vec::new();
    for node in nodes {
        match model_of(node) {
            Some("Paragraph") => {
                if let Some(cleaned) = hoist_clean_paragraph(node, entries) {
                    out.push(cleaned);
                }
            }
            Some("Section") => {
                let mut copy = node.clone();
                if let Some(map) = copy.as_object_mut() {
                    let contents: Vec<Value> = match map.get("contents").and_then(Value::as_array) {
                        Some(items) => items.clone(),
                        None => vec![],
                    };
                    let contents = hoist_walk(&contents, entries);
                    map.insert("contents".to_string(), Value::Array(contents));
                    let sections: Vec<Value> = match map.get("sections").and_then(Value::as_array) {
                        Some(items) => items.clone(),
                        None => vec![],
                    };
                    let sections = hoist_walk(&sections, entries);
                    map.insert("sections".to_string(), Value::Array(sections));
                }
                out.push(copy);
            }
            _ => out.push(node.clone()),
        }
    }
    out
}

fn hoist_clean_paragraph(paragraph: &Value, entries: &mut Vec<(String, String)>) -> Option<Value> {
    let items: Vec<Value> = match get(paragraph, "content") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Null) | None => vec![],
        Some(other) => vec![other.clone()],
    };
    let mut kept: Vec<Value> = Vec::new();
    for item in &items {
        if let Some((key, value)) = hoist_entry_item(item) {
            entries.push((key, value));
        } else {
            kept.push(item.clone());
        }
    }
    if kept.is_empty() && !items.is_empty() {
        return None;
    }
    let mut copy = paragraph.clone();
    if kept.len() != items.len() {
        if let Some(map) = copy.as_object_mut() {
            map.insert("content".to_string(), Value::Array(kept));
        }
    }
    Some(copy)
}

fn hoist_entry_item(item: &Value) -> Option<(String, String)> {
    if model_of(item) != Some("TextElement") {
        return None;
    }
    let Some(Value::String(text)) = get(item, "content") else {
        return None;
    };
    match_attr_entry_text(text)
}

fn match_attr_entry_text(text: &str) -> Option<(String, String)> {
    if !text.starts_with(':') {
        return None;
    }
    let rest = &text[1..];
    let mut key_end = 0usize;
    for (idx, ch) in rest.char_indices() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            key_end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if key_end == 0 {
        return None;
    }
    let after = &rest[key_end..];
    if !after.starts_with(':') {
        return None;
    }
    let value = &after[1..];
    if value.contains('\n') {
        return None;
    }
    let trimmed = trim_start_ruby(value);
    Some((rest[..key_end].to_string(), trimmed.to_string()))
}

// ---------------------------------------------------------------------------
// Metadata helpers
// ---------------------------------------------------------------------------

type MetaEntry = (Option<String>, Option<String>);

fn metadata_add(entries: &mut Vec<MetaEntry>, key: Option<String>, value: Option<String>) {
    if let Some(existing) = entries.iter_mut().find(|(k, _)| *k == key) {
        existing.1 = value;
    } else {
        entries.push((key, value));
    }
}

fn metadata_add_from_attribute(entries: &mut Vec<MetaEntry>, attr: &Value) {
    let key = match get(attr, "key") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => value_to_s(Some(other)),
    };
    let value = match get(attr, "value") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => value_to_s(Some(other)),
    };
    metadata_add(entries, Some(key), Some(value));
}

fn metadata_value(entries: &[MetaEntry]) -> Value {
    if entries.is_empty() {
        return core("Metadata", vec![]);
    }
    let items: Vec<Value> = entries
        .iter()
        .map(|(key, value)| {
            core(
                "MetadataEntry",
                vec![("key", sopt(key.clone())), ("value", sopt(value.clone()))],
            )
        })
        .collect();
    core("Metadata", vec![("entries", Value::Array(items))])
}

fn as_attribute_list(v: Option<&Value>) -> Option<&Value> {
    match v {
        Some(value) if value.is_object() && model_of(value) == Some("AttributeList") => Some(value),
        _ => None,
    }
}

/// A named attribute's first value from an AttributeList model.
fn attribute_list_named_value(attrs: &Value, name: &str) -> Option<String> {
    let named = get(attrs, "named").and_then(Value::as_array)?;
    let entry = named.iter().find(|n| value_to_s(get(n, "name")) == name)?;
    let first = match get(entry, "value") {
        Some(Value::Array(items)) => items.first()?,
        Some(Value::Null) | None => return None,
        Some(other) => other,
    };
    if first.is_null() {
        return None;
    }
    Some(value_to_s(Some(first)))
}

/// The table's `cols` specification as one entry per column
/// (`cols="1,1,3"` -> `["1", "1", "3"]`). The adoc Table model holds the
/// block attribute list in `attrs`, and a named attribute's value keeps the
/// quoting it was written with.
fn table_cols(table: &Value) -> Vec<String> {
    let Some(attrs) = as_attribute_list(get(table, "attrs")) else {
        return vec![];
    };
    let Some(spec) = attribute_list_named_value(attrs, "cols") else {
        return vec![];
    };
    spec.trim_matches('"')
        .split(',')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn attribute_list_metadata_entries(list: &Value) -> Vec<MetaEntry> {
    let mut entries: Vec<MetaEntry> = Vec::new();
    if let Some(Value::Array(positional)) = get(list, "positional") {
        if let Some(first) = positional.first() {
            let value: Option<String> = match get(first, "value") {
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Null) | None => None,
                Some(other) => Some(value_to_s(Some(other))),
            };
            metadata_add(&mut entries, Some("style".to_string()), value);
        }
    }
    if let Some(Value::Array(named)) = get(list, "named") {
        for entry in named {
            let Some(Value::Array(values)) = get(entry, "value") else {
                continue;
            };
            if values.is_empty() {
                continue;
            }
            let value = Some(value_to_s(values.first()));
            let key = match get(entry, "name") {
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Null) | None => None,
                Some(other) => Some(value_to_s(Some(other))),
            };
            metadata_add(&mut entries, key, value);
        }
    }
    entries
}

fn lang_from_attribute_list(list: &Value) -> Option<String> {
    let named = get(list, "named").and_then(Value::as_array)?;
    let found = named
        .iter()
        .find(|n| get(n, "name").and_then(Value::as_str) == Some("lang"))?;
    let values = get(found, "value").and_then(Value::as_array)?;
    if values.is_empty() {
        return None;
    }
    let raw = value_to_s(values.first());
    Some(if raw == "jp" { "ja".to_string() } else { raw })
}

// ---------------------------------------------------------------------------
// Id generation
// ---------------------------------------------------------------------------

fn generate_id(title: Option<&str>, parent_id: Option<&str>) -> Option<String> {
    let title = title?;
    if ruby_strip(title).is_empty() {
        return None;
    }
    let mut filtered = String::new();
    for c in title.chars() {
        if c.is_ascii_uppercase() {
            filtered.push(c.to_ascii_lowercase());
        } else if c.is_ascii_lowercase() || c.is_ascii_digit() || is_ruby_space(c) {
            filtered.push(c);
        }
    }
    let mut suffix = String::new();
    let mut in_ws = false;
    for c in filtered.chars() {
        if is_ruby_space(c) {
            if !in_ws {
                suffix.push('_');
                in_ws = true;
            }
        } else {
            suffix.push(c);
            in_ws = false;
        }
    }
    let suffix = suffix.trim_matches('_');
    let parent_empty = match parent_id {
        None => true,
        Some(p) => ruby_strip(p).is_empty(),
    };
    if parent_empty {
        Some(format!("_{suffix}"))
    } else {
        Some(format!("{}_{}", parent_id.unwrap_or(""), suffix))
    }
}

fn doc_id(doc: &Value) -> Option<String> {
    match get(doc, "id") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

static ATTR_REF_RE: OnceLock<Regex> = OnceLock::new();

fn resolve_content_string(content: &str, attributes: &HashMap<String, String>) -> String {
    let re = ATTR_REF_RE.get_or_init(|| Regex::new(r"\{([a-zA-Z0-9_-]+)\}").unwrap());
    re.replace_all(content, |caps: &regex::Captures| {
        let name = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        match attributes.get(name) {
            Some(value) => value.clone(),
            None => caps
                .get(0)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
        }
    })
    .into_owned()
}

// ---------------------------------------------------------------------------
// Callout merger (port of Transform::CalloutMerger)
// ---------------------------------------------------------------------------

fn callout_merge(children: Vec<Value>) -> Vec<Value> {
    let mut result: Vec<Value> = Vec::new();
    for child in children {
        let annotations = extract_annotations(&child);
        let target_is_verbatim = result.last().map(|last| {
            matches!(
                type_of(last),
                Some("SourceBlock") | Some("ListingBlock") | Some("LiteralBlock")
            )
        });
        if let Some(annotations) = annotations {
            if target_is_verbatim == Some(true) {
                if let Some(last) = result.last_mut() {
                    append_callouts(last, annotations);
                }
                continue;
            }
            if !result.is_empty() {
                result.push(callout_list(&annotations));
                continue;
            }
            result.push(child);
        } else {
            result.push(child);
        }
    }
    result
}

fn append_callouts(target: &mut Value, annotations: Vec<Value>) {
    if let Some(map) = target.as_object_mut() {
        let mut existing = match map.get("callouts") {
            Some(Value::Array(items)) => items.clone(),
            _ => vec![],
        };
        existing.extend(annotations);
        map.insert("callouts".to_string(), Value::Array(existing));
    }
}

fn callout_list(annotations: &[Value]) -> Value {
    let mut ordered: Vec<Value> = annotations.to_vec();
    ordered.sort_by_key(|c| match get(c, "index") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(i64::MAX),
        _ => i64::MAX,
    });
    let items: Vec<Value> = ordered
        .iter()
        .map(|callout| {
            let content = value_to_s(get(callout, "content"));
            core(
                "ListItem",
                vec![("marker", sv(".")), ("content", sv(&content))],
            )
        })
        .collect();
    core(
        "ListBlock",
        vec![
            ("marker_type", sv("ordered")),
            ("marker_level", Value::Number(1.into())),
            ("items", Value::Array(items)),
        ],
    )
}

fn extract_annotations(child: &Value) -> Option<Vec<Value>> {
    if type_of(child) != Some("ParagraphBlock") {
        return None;
    }
    let text = paragraph_flat_text(child);
    let lines = split_annotation_lines(&text);
    if lines.is_empty() {
        return None;
    }
    let mut callouts = Vec::new();
    for line in &lines {
        match parse_annotation_line(line) {
            Some((index, content)) => {
                callouts.push(core(
                    "Callout",
                    vec![
                        ("index", Value::Number(index.into())),
                        ("content", sv(&content)),
                    ],
                ));
            }
            None => return None,
        }
    }
    Some(callouts)
}

fn paragraph_flat_text(paragraph: &Value) -> String {
    let children = get(paragraph, "children");
    let content = get(paragraph, "content");
    match children {
        None | Some(Value::Null) => content.map(|c| value_to_s(Some(c))).unwrap_or_default(),
        Some(Value::Array(items)) if items.is_empty() => {
            content.map(|c| value_to_s(Some(c))).unwrap_or_default()
        }
        Some(Value::Array(items)) => {
            let all_text = items.iter().all(|c| type_of(c) == Some("TextContent"));
            if content.is_some() && !content.unwrap().is_null() && all_text {
                return value_to_s(content);
            }
            let mut out = String::new();
            for child in items {
                out.push_str(&core_child_flat_text(child));
            }
            out
        }
        Some(other) => core_child_flat_text(other),
    }
}

fn core_child_flat_text(child: &Value) -> String {
    if let Value::String(s) = child {
        return s.clone();
    }
    match type_of(child) {
        Some("TextContent") => str_or_empty(child, "text"),
        Some("LinkElement") => format!(
            "{}{}",
            str_or_empty(child, "content"),
            str_or_empty(child, "target")
        ),
        Some("Image") => format!(
            "{}{}",
            str_or_empty(child, "alt"),
            str_or_empty(child, "src")
        ),
        Some(t) if is_core_inline_element_type(t) => str_or_empty(child, "content"),
        _ => String::new(),
    }
}

fn split_annotation_lines(text: &str) -> Vec<String> {
    if ruby_strip(text).is_empty() {
        return vec![];
    }
    let stripped = ruby_strip(text);
    let chunks = split_annotation_chunks(&stripped);
    chunks
        .into_iter()
        .map(|c| ruby_strip(&c))
        .filter(|c| !c.is_empty())
        .collect()
}

fn split_annotation_chunks(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut starts: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j] == b'>' {
                starts.push(i);
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    if starts.is_empty() {
        return vec![text.to_string()];
    }
    let mut chunks = Vec::new();
    if starts[0] > 0 {
        chunks.push(text[..starts[0]].to_string());
    }
    for idx in 0..starts.len() {
        let start = starts[idx];
        let end = if idx + 1 < starts.len() {
            starts[idx + 1]
        } else {
            text.len()
        };
        chunks.push(text[start..end].to_string());
    }
    chunks
}

fn parse_annotation_line(line: &str) -> Option<(i64, String)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j] == b'>' {
                let index: i64 = line[i + 1..j].parse().unwrap_or(0);
                let rest = &line[j + 1..];
                let after = trim_start_ruby(rest);
                if let Some(pos) = after.find('\n') {
                    let content = trim_end_ruby(&after[..pos]).to_string();
                    if !after[pos..].chars().all(is_ruby_space) {
                        return None;
                    }
                    return Some((index, content));
                }
                return Some((index, trim_end_ruby(after).to_string()));
            }
        }
        i += 1;
    }
    None
}

impl<'a> Xf<'a> {
    fn transform_model(&self, value: &Value) -> Result<Option<Value>, String> {
        let Some(m) = model_of(value) else {
            return Ok(Some(value.clone()));
        };
        match m {
            "Document" => Ok(Some(self.transform_document(value)?)),
            "Section" => Ok(Some(self.transform_section(value, None)?)),
            "Paragraph" => Ok(Some(self.transform_paragraph(value)?)),
            "Block::SourceCode" => Ok(Some(self.transform_verbatim_block(
                value,
                "SourceBlock",
                None,
            )?)),
            "Block::Quote" => Ok(Some(
                self.transform_with_admonition_check(value, "QuoteBlock")?,
            )),
            "Block::Example" => Ok(Some(
                self.transform_with_admonition_check(value, "ExampleBlock")?,
            )),
            "Block::Side" => Ok(Some(
                self.transform_with_admonition_check(value, "SidebarBlock")?,
            )),
            "Block::Literal" => Ok(Some(self.transform_verbatim_block(
                value,
                "LiteralBlock",
                None,
            )?)),
            "Block::Pass" => Ok(Some(self.transform_pass_block(value)?)),
            "Block::Open" => Ok(Some(
                self.transform_with_admonition_check(value, "OpenBlock")?,
            )),
            "Block::ReviewerComment" => Ok(Some(self.transform_reviewer_block(value)?)),
            "Block::Core" => Ok(Some(self.transform_core_block(value)?)),
            "CommentBlock" => Ok(Some(self.transform_comment_block(value)?)),
            "CommentLine" => Ok(Some(self.transform_comment_line(value)?)),
            "List::Unordered" => Ok(Some(self.transform_list(value, "unordered")?)),
            "List::Ordered" => Ok(Some(self.transform_list(value, "ordered")?)),
            "List::Definition" => Ok(Some(self.transform_list(value, "definition")?)),
            "Inline::Bold" => Ok(Some(self.transform_inline(value, "bold")?)),
            "Inline::Italic" => Ok(Some(self.transform_inline(value, "italic")?)),
            "Inline::Monospace" => Ok(Some(self.transform_inline(value, "monospace")?)),
            "Inline::Highlight" => Ok(Some(self.transform_inline(value, "highlight")?)),
            "Inline::Strikethrough" => Ok(Some(self.transform_inline(value, "strikethrough")?)),
            "Inline::Subscript" => Ok(Some(self.transform_inline(value, "subscript")?)),
            "Inline::Superscript" => Ok(Some(self.transform_inline(value, "superscript")?)),
            "Inline::Underline" => Ok(Some(self.transform_inline_text(value, "underline")?)),
            "Inline::Link" => Ok(Some(self.transform_link(value)?)),
            "Inline::CrossReference" => Ok(Some(self.transform_cross_reference(value)?)),
            "Inline::Anchor" => Ok(Some(self.transform_inline_anchor(value)?)),
            "Inline::Citation" => Ok(Some(self.transform_citation(value)?)),
            "Inline::Footnote" => Ok(Some(self.transform_inline_footnote(value)?)),
            "Inline::Stem" => Ok(Some(self.transform_stem(value)?)),
            "Inline::AttributeReference" => Ok(Some(self.transform_attribute_reference(value)?)),
            "Inline::Passthrough" => Ok(Some(self.transform_passthrough(value)?)),
            "Inline::HardLineBreak" => Ok(Some(self.transform_hard_line_break(value)?)),
            "Inline::Span" => Ok(Some(self.transform_span(value)?)),
            "Inline::Macro" => Ok(Some(self.transform_macro(value)?)),
            "Table" => Ok(Some(self.transform_table(value)?)),
            "TableRow" => Ok(Some(self.transform_table_row(value)?)),
            "TableCell" => Ok(Some(self.transform_table_cell(value)?)),
            "Term" => Ok(Some(self.transform_term(value)?)),
            "Admonition" => Ok(Some(self.transform_admonition(value)?)),
            "Image::BlockImage" => Ok(Some(self.transform_image(value, false)?)),
            "Image::InlineImage" => Ok(Some(self.transform_image(value, true)?)),
            "Bibliography" => Ok(Some(self.transform_bibliography(value)?)),
            "BibliographyEntry" => Ok(Some(self.transform_bibliography_entry(value)?)),
            "Embed" => Ok(Some(self.transform_include_like(value, "Embed", "embed")?)),
            "Include" => Ok(Some(
                self.transform_include_like(value, "Include", "include")?,
            )),
            "Audio" | "Video" | "ContentList" | "Tag" | "LineBreak" => Ok(None),
            "Break::PageBreak" => Ok(Some(self.transform_page_break(value)?)),
            _ if m.starts_with("Block::") => Ok(Some(self.transform_core_block(value)?)),
            _ => Ok(Some(value.clone())),
        }
    }

    // -- Paragraph ----------------------------------------------------------

    fn transform_paragraph(&self, para: &Value) -> Result<Value, String> {
        let content = field_or_null(para, "content");
        let children = self.transform_inline_content(&content)?;
        let text = extract_text(&content);
        let lines: Vec<Value> = if text.is_empty() {
            vec![]
        } else {
            vec![sv(&text)]
        };
        // A paragraph's block title (`.Foreword`) is part of its meaning and
        // CoreModel::Base carries `title`; dropping it loses the text on the
        // round trip (ceradoc-ruby#727).
        let title = self.extract_title_text(&field_or_null(para, "title"));
        let mut attrs: Vec<(&str, Value)> = vec![
            ("id", field_or_null(para, "id")),
            ("title", sopt(title)),
            ("content", sv(&text)),
            ("lines", Value::Array(lines)),
            ("source_line", field_or_null(para, "source_line")),
            ("children", Value::Array(children)),
        ];
        // The paragraph's block attribute list (`[example]`, `[align=center]`,
        // `[#id.role]`, ...) is block meaning; dropping it loses the style and
        // named attributes on the round trip (ceradoc-ruby#750, ceradoc-rs#62).
        attrs.extend(self.block_attribute_extras(para));
        Ok(core("ParagraphBlock", attrs))
    }

    // -- Blocks -------------------------------------------------------------

    fn extract_block_language(&self, block: &Value) -> Option<String> {
        if let Some(Value::String(lang)) = get(block, "lang") {
            if !lang.is_empty() {
                return Some(lang.clone());
            }
        }
        let attrs = as_attribute_list(get(block, "attributes"))?;
        if let Some(Value::Array(named)) = get(attrs, "named") {
            if let Some(entry) = named
                .iter()
                .find(|n| get(n, "name").and_then(Value::as_str) == Some("language"))
            {
                if let Some(Value::Array(values)) = get(entry, "value") {
                    if let Some(first) = values.first() {
                        if !first.is_null() {
                            return Some(value_to_s(Some(first)));
                        }
                    }
                }
            }
        }
        if let Some(Value::Array(positional)) = get(attrs, "positional") {
            if positional.len() > 1 {
                return match get(&positional[1], "value") {
                    Some(Value::String(s)) => Some(s.clone()),
                    Some(Value::Null) | None => None,
                    Some(other) => Some(value_to_s(Some(other))),
                };
            }
        }
        None
    }

    fn first_positional_attr(&self, block: &Value) -> Option<String> {
        let attrs = as_attribute_list(get(block, "attributes"))?;
        let positional = get(attrs, "positional").and_then(Value::as_array)?;
        let first = positional.first()?;
        if model_of(first) != Some("AttributeListAttribute") {
            return None;
        }
        Some(match get(first, "value") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        })
    }

    // Preserves the block attribute list when its style is not a
    // structural AsciiDoc style consumed into the CoreModel type: the
    // style becomes block_semantic_type and the named attributes
    // become element_attributes (leading `requirement`-style semantics
    // for generic objects such as Metanorma requirement blocks).
    fn block_attribute_extras(&self, block: &Value) -> Vec<(&'static str, Value)> {
        let Some(attrs) = as_attribute_list(get(block, "attributes")) else {
            return Vec::new();
        };
        let mut extras: Vec<(&'static str, Value)> = Vec::new();
        let mut entries: Vec<Value> = Vec::new();
        if let Some(style) = self.first_positional_attr(block) {
            if !style.is_empty() {
                if let Some(role) = role_shorthand_from_token(&style) {
                    entries.push(block_element_attribute("role", &role));
                } else {
                    extras.push(("block_semantic_type", sv(&style)));
                }
            }
        }
        if let Some(Value::Array(positional)) = get(attrs, "positional") {
            for entry in positional.iter().skip(1) {
                let value = match get(entry, "value") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if !value.is_empty() {
                    entries.push(block_element_attribute("positional", &value));
                }
            }
        }
        if let Some(Value::Array(named)) = get(attrs, "named") {
            for entry in named {
                let name = match get(entry, "name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if name.is_empty() {
                    continue;
                }
                let values: Vec<Value> = match get(entry, "value") {
                    Some(Value::Array(items)) => items.clone(),
                    Some(Value::Null) | None => vec![],
                    Some(other) => vec![other.clone()],
                };
                for value in values {
                    let text = match value {
                        Value::String(s) => unquote_attribute_value(&s),
                        Value::Null => String::new(),
                        other => value_to_s(Some(&other)),
                    };
                    entries.push(block_element_attribute(&name, &text));
                }
            }
        }
        if !entries.is_empty() {
            extras.push(("element_attributes", Value::Array(entries)));
        }
        extras
    }

    // The named and trailing-positional attributes of a block whose leading
    // style is already carried by the CoreModel type (the ExampleBlock,
    // SidebarBlock, AnnotationBlock, ... class or annotation_type): the
    // style is not repeated as block_semantic_type, but `[example,align=center]`
    // keeps its `align=center` (ceradoc-rs#62).
    fn block_attribute_residual_extras(&self, block: &Value) -> Vec<(&'static str, Value)> {
        self.block_attribute_extras(block)
            .into_iter()
            .filter(|(key, _)| *key != "block_semantic_type")
            .collect()
    }

    // Residual block attributes of a verbatim block (PassBlock, LiteralBlock,
    // SourceBlock, ListingBlock): the leading style token is consumed into the
    // CoreModel type (and for source/listing the language positional into
    // `language`), while a role shorthand (`[.role]`), trailing positionals
    // and named attributes (`[format=html]`, `[subs=attributes]`) stay on
    // element_attributes so the block role/format survives the hub
    // (ceradoc-ruby#754, #756; ceradoc-rs#62).
    fn verbatim_block_extras(&self, block: &Value, core_type: &str) -> Vec<(&'static str, Value)> {
        let Some(attrs) = as_attribute_list(get(block, "attributes")) else {
            return Vec::new();
        };
        let mut entries: Vec<Value> = Vec::new();
        let is_source_like = matches!(core_type, "SourceBlock" | "ListingBlock");
        if let Some(style) = self.first_positional_attr(block) {
            if let Some(role) = role_shorthand_from_token(&style) {
                entries.push(block_element_attribute("role", &role));
            }
        }
        let skip = if is_source_like { 2 } else { 1 };
        if let Some(Value::Array(positional)) = get(attrs, "positional") {
            for entry in positional.iter().skip(skip) {
                let value = match get(entry, "value") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if !value.is_empty() {
                    entries.push(block_element_attribute("positional", &value));
                }
            }
        }
        if let Some(Value::Array(named)) = get(attrs, "named") {
            for entry in named {
                let name = match get(entry, "name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if name.is_empty() {
                    continue;
                }
                if is_source_like && name == "language" {
                    continue;
                }
                let values: Vec<Value> = match get(entry, "value") {
                    Some(Value::Array(items)) => items.clone(),
                    Some(Value::Null) | None => vec![],
                    Some(other) => vec![other.clone()],
                };
                for value in values {
                    let text = match value {
                        Value::String(s) => unquote_attribute_value(&s),
                        Value::Null => String::new(),
                        other => value_to_s(Some(&other)),
                    };
                    entries.push(block_element_attribute(&name, &text));
                }
            }
        }
        if entries.is_empty() {
            Vec::new()
        } else {
            vec![("element_attributes", Value::Array(entries))]
        }
    }

    // A list's block attribute list (`[horizontal]`, `[quote]`, ...) has no
    // dedicated CoreModel slot; keep every positional and named attribute
    // in element_attributes so a re-parse of the serialized output sees the
    // same list attributes and list boundaries (ceradoc-ruby#719).
    fn list_attribute_entries(&self, list: &Value) -> Vec<Value> {
        let Some(attrs) = as_attribute_list(get(list, "attrs")) else {
            return Vec::new();
        };
        let mut entries: Vec<Value> = Vec::new();
        if let Some(Value::Array(positional)) = get(attrs, "positional") {
            for entry in positional {
                let value = match get(entry, "value") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if !value.is_empty() {
                    entries.push(block_element_attribute("positional", &value));
                }
            }
        }
        if let Some(Value::Array(named)) = get(attrs, "named") {
            for entry in named {
                let name = match get(entry, "name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if name.is_empty() {
                    continue;
                }
                let values: Vec<Value> = match get(entry, "value") {
                    Some(Value::Array(items)) => items.clone(),
                    Some(Value::Null) | None => vec![],
                    Some(other) => vec![other.clone()],
                };
                for value in values {
                    let text = match value {
                        Value::String(s) => unquote_attribute_value(&s),
                        Value::Null => String::new(),
                        other => value_to_s(Some(&other)),
                    };
                    entries.push(block_element_attribute(&name, &text));
                }
            }
        }
        entries
    }

    // A table's block attribute list (`[%unnumbered]`, `[options="header"]`,
    // ...) has no dedicated CoreModel slot beyond `cols`: its positional
    // attributes and residual named attributes ride element_attributes so the
    // style and options survive the hub and re-serialize
    // (ceradoc-ruby#756). `cols` stays in the typed `cols` attribute.
    fn table_attribute_extras(&self, table: &Value) -> Vec<(&'static str, Value)> {
        let Some(attrs) = as_attribute_list(get(table, "attrs")) else {
            return Vec::new();
        };
        let mut entries: Vec<Value> = Vec::new();
        if let Some(Value::Array(positional)) = get(attrs, "positional") {
            for entry in positional {
                let value = match get(entry, "value") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if !value.is_empty() {
                    entries.push(block_element_attribute("positional", &value));
                }
            }
        }
        if let Some(Value::Array(named)) = get(attrs, "named") {
            for entry in named {
                let name = match get(entry, "name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if name.is_empty() || name == "cols" {
                    continue;
                }
                let values: Vec<Value> = match get(entry, "value") {
                    Some(Value::Array(items)) => items.clone(),
                    Some(Value::Null) | None => vec![],
                    Some(other) => vec![other.clone()],
                };
                for value in values {
                    let text = match value {
                        Value::String(s) => unquote_attribute_value(&s),
                        Value::Null => String::new(),
                        other => value_to_s(Some(&other)),
                    };
                    entries.push(block_element_attribute(&name, &text));
                }
            }
        }
        if entries.is_empty() {
            Vec::new()
        } else {
            vec![("element_attributes", Value::Array(entries))]
        }
    }

    fn named_attribute_value(&self, block: &Value, name: &str) -> Option<String> {
        let attrs = as_attribute_list(get(block, "attributes"))?;
        let named = get(attrs, "named").and_then(Value::as_array)?;
        let entry = named.iter().find(|n| value_to_s(get(n, "name")) == name)?;
        let values: Vec<Value> = match get(entry, "value") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let first = values.first()?;
        if first.is_null() {
            return None;
        }
        Some(value_to_s(Some(first)))
    }

    fn extract_source_lines(lines_val: &Value) -> Vec<String> {
        let items: Vec<Value> = match lines_val {
            Value::Array(items) => items.clone(),
            Value::Null => vec![],
            other => vec![other.clone()],
        };
        let mut out = Vec::new();
        for item in &items {
            let m = model_of(item);
            if m == Some("LineBreak") || m == Some("Break::PageBreak") {
                continue;
            }
            out.push(extract_text(item));
        }
        out
    }

    fn transform_verbatim_block(
        &self,
        block: &Value,
        core_type: &str,
        language_override: Option<String>,
    ) -> Result<Value, String> {
        let lines = Self::extract_source_lines(&field_or_null(block, "lines"));
        let content = lines.join("\n");
        let language = language_override.or_else(|| self.extract_block_language(block));
        let title = self.extract_title_text(&field_or_null(block, "title"));
        let mut attrs: Vec<(&str, Value)> = vec![
            ("id", field_or_null(block, "id")),
            ("title", sopt(title)),
            ("content", sv(&content)),
            (
                "lines",
                Value::Array(lines.into_iter().map(Value::String).collect()),
            ),
            ("language", sopt(language)),
            ("source_line", field_or_null(block, "source_line")),
        ];
        // A stem block writes its own residual attribute list
        // (stem_block_extras); the other verbatim blocks keep their role,
        // trailing positionals and named attributes here.
        if core_type != "StemBlock" {
            attrs.extend(self.verbatim_block_extras(block, core_type));
        }
        Ok(core(core_type, attrs))
    }

    /// Split an AsciiDoc attribute-list style shorthand into its style and
    /// `%option` shorthands: `stem%unnumbered` -> ("stem", ["unnumbered"]).
    fn split_style_options(raw: &str) -> (&str, Vec<String>) {
        match raw.find('%') {
            Some(index) => {
                let style = &raw[..index];
                let options: Vec<String> = raw[index + 1..]
                    .split('%')
                    .map(|part| part.trim().to_string())
                    .filter(|part| !part.is_empty())
                    .collect();
                (style, options)
            }
            None => (raw, Vec::new()),
        }
    }

    fn is_stem_style(style: &str) -> bool {
        matches!(
            style.trim().to_lowercase().as_str(),
            "stem" | "latexmath" | "asciimath"
        )
    }

    /// The document's `:stem:` attribute value, lower-cased (nil when the
    /// attribute is absent or empty).
    fn stem_document_notation(&self) -> Option<String> {
        let raw = self.doc_attributes?.get("stem")?;
        let lower = raw.trim().to_lowercase();
        if lower.is_empty() {
            None
        } else {
            Some(lower)
        }
    }

    /// The CoreModel `language` for a stem notation name: `latexmath` /
    /// `latex` -> `latex`, `asciimath` -> `asciimath`. An explicit block
    /// notation the model does not know is kept as written; a document
    /// attribute falls back to the AsciiDoc default (AsciiMath).
    fn stem_notation_name(raw: &str, preserve_unknown: bool) -> Option<String> {
        let lower = raw.trim().to_lowercase();
        match lower.as_str() {
            "asciimath" => Some("asciimath".to_string()),
            "latexmath" | "latex" => Some("latex".to_string()),
            "" => None,
            _ if preserve_unknown => Some(lower),
            _ => None,
        }
    }

    fn transform_stem_block(
        &self,
        block: &Value,
        style: &str,
        options: &[String],
    ) -> Result<Value, String> {
        let style_lower = style.trim().to_lowercase();
        let language = if style_lower == "asciimath" {
            "asciimath".to_string()
        } else if style_lower == "latexmath" || style_lower == "latex" {
            "latex".to_string()
        } else {
            // `[stem]`: an explicit positional notation wins, then the
            // document's `:stem:` attribute, then default AsciiMath.
            match self
                .extract_block_language(block)
                .and_then(|notation| Self::stem_notation_name(&notation, true))
            {
                Some(notation) => notation,
                None => self
                    .stem_document_notation()
                    .and_then(|notation| Self::stem_notation_name(&notation, false))
                    .unwrap_or_else(|| "asciimath".to_string()),
            }
        };
        let mut value = self.transform_verbatim_block(block, "StemBlock", Some(language))?;
        if let Value::Object(map) = &mut value {
            // The style is consumed into the StemBlock type (its notation is
            // `language`); like the other structural styles it is not
            // repeated as `block_semantic_type`. The residual block
            // attributes (the `%option` shorthands, named attributes) stay on
            // the node (ceradoc-rs#62, ceradoc-ruby#755).
            let extras = self.stem_block_extras(block, options);
            if !extras.is_empty() {
                map.insert("element_attributes".to_string(), Value::Array(extras));
            }
        }
        Ok(value)
    }

    /// The residual block attributes of a stem block: the `%option` shorthands
    /// of the style token, the positionals after the notation, and the named
    /// attributes (ceradoc-ruby#755, ceradoc-rs#62).
    fn stem_block_extras(&self, block: &Value, options: &[String]) -> Vec<Value> {
        let mut entries: Vec<Value> = Vec::new();
        for option in options {
            if !option.is_empty() {
                entries.push(block_element_attribute("option", option));
            }
        }
        let Some(attrs) = as_attribute_list(get(block, "attributes")) else {
            return entries;
        };
        if let Some(Value::Array(positional)) = get(attrs, "positional") {
            // positional[0] is the style/option shorthand; positional[1] is
            // the notation promoted into `language`.
            for entry in positional.iter().skip(2) {
                let value = match get(entry, "value") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if !value.is_empty() {
                    entries.push(block_element_attribute("positional", &value));
                }
            }
        }
        if let Some(Value::Array(named)) = get(attrs, "named") {
            for entry in named {
                let name = match get(entry, "name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(Some(other)),
                };
                if name.is_empty() {
                    continue;
                }
                let values: Vec<Value> = match get(entry, "value") {
                    Some(Value::Array(items)) => items.clone(),
                    Some(Value::Null) | None => vec![],
                    Some(other) => vec![other.clone()],
                };
                for value in values {
                    let text = match value {
                        Value::String(s) => unquote_attribute_value(&s),
                        Value::Null => String::new(),
                        other => value_to_s(Some(&other)),
                    };
                    entries.push(block_element_attribute(&name, &text));
                }
            }
        }
        entries
    }

    fn transform_pass_block(&self, block: &Value) -> Result<Value, String> {
        if let Some(raw) = self.first_positional_attr(block) {
            let (style, options) = Self::split_style_options(&raw);
            if Self::is_stem_style(style) {
                return self.transform_stem_block(block, style, &options);
            }
        }
        self.transform_verbatim_block(block, "PassBlock", None)
    }

    fn transform_admonition_block(
        &self,
        block: &Value,
        type_opt: Option<&str>,
    ) -> Result<Value, String> {
        let canonical = match type_opt {
            Some(style) if is_admonition_style(style) => style.to_uppercase(),
            Some(style) => style.to_string(),
            None => String::new(),
        };
        let mut extra: Vec<(&str, Value)> = vec![("annotation_type", sv(&canonical))];
        extra.extend(self.block_attribute_residual_extras(block));
        self.transform_typed_block(block, "AnnotationBlock", extra)
    }

    fn transform_with_admonition_check(
        &self,
        block: &Value,
        native_type: &str,
    ) -> Result<Value, String> {
        enum Semantic {
            Admonition,
            Stem,
            Source,
            Listing,
            Literal,
            Typed,
        }
        let raw_style_opt = self.first_positional_attr(block);
        let (style_opt, style_options) = match &raw_style_opt {
            Some(raw) => {
                let (style, options) = Self::split_style_options(raw);
                let style = style.trim().to_string();
                (
                    if style.is_empty() { None } else { Some(style) },
                    options,
                )
            }
            None => (None, Vec::new()),
        };
        let semantic = match &style_opt {
            None => None,
            Some(style) => {
                let lower = style.to_lowercase();
                if is_admonition_style(style) {
                    Some(Semantic::Admonition)
                } else if matches!(lower.as_str(), "stem" | "latexmath" | "asciimath") {
                    Some(Semantic::Stem)
                } else if matches!(
                    lower.as_str(),
                    "sidebar" | "example" | "quote" | "abstract" | "partintro"
                ) {
                    Some(Semantic::Typed)
                } else if lower == "source" {
                    Some(Semantic::Source)
                } else if lower == "listing" {
                    Some(Semantic::Listing)
                } else if lower == "literal" {
                    Some(Semantic::Literal)
                } else {
                    None
                }
            }
        };
        match semantic {
            Some(Semantic::Admonition) => {
                self.transform_admonition_block(block, style_opt.as_deref())
            }
            Some(Semantic::Stem) => self.transform_stem_block(
                block,
                style_opt.as_deref().unwrap_or(""),
                &style_options,
            ),
            Some(Semantic::Source) => self.transform_verbatim_block(block, "SourceBlock", None),
            Some(Semantic::Listing) => self.transform_verbatim_block(block, "ListingBlock", None),
            Some(Semantic::Literal) => self.transform_verbatim_block(block, "LiteralBlock", None),
            Some(Semantic::Typed) => {
                let style = style_opt.as_deref().unwrap_or("").to_lowercase();
                let core_type = match style.as_str() {
                    "sidebar" => "SidebarBlock",
                    "example" => "ExampleBlock",
                    "quote" => "QuoteBlock",
                    "abstract" => "AbstractBlock",
                    "partintro" => "PartintroBlock",
                    _ => native_type,
                };
                let extras = self.block_attribute_residual_extras(block);
                self.transform_typed_block(block, core_type, extras)
            }
            None => {
                let extras = self.block_attribute_extras(block);
                self.transform_typed_block(block, native_type, extras)
            }
        }
    }

    fn transform_reviewer_block(&self, block: &Value) -> Result<Value, String> {
        let label = self.named_attribute_value(block, "reviewer");
        // The reviewer annotation's block attribute list — `reviewer`, `from`,
        // `to`, `date` — rides on element_attributes alongside the
        // annotation_label, so FromCoreModel re-emits the full list
        // (ceradoc-ruby#750 point 2, ceradoc-rs#62).
        let mut extra: Vec<(&str, Value)> = vec![
            ("annotation_type", sv("reviewer")),
            ("annotation_label", sopt(label)),
        ];
        extra.extend(self.block_attribute_residual_extras(block));
        self.transform_typed_block(block, "ReviewerBlock", extra)
    }

    fn transform_typed_block(
        &self,
        block: &Value,
        core_type: &str,
        extra: Vec<(&str, Value)>,
    ) -> Result<Value, String> {
        let lines_val = field_or_null(block, "lines");
        let (children, content_opt) = self.build_typed_block_children(&lines_val)?;
        let title = self.extract_title_text(&field_or_null(block, "title"));
        let language = self.extract_block_language(block);
        // The AnnotationBlock wire carries no delimiter: FromCoreModel
        // collapses a single-paragraph delimited admonition to the
        // `NOTE:` line form, so recording the fence here would break the
        // round trip (ceradoc/ceradoc-rs#79).
        let delimiter_type = if core_type == "AnnotationBlock" {
            None
        } else {
            block_delimiter_type(block)
        };
        let mut attrs: Vec<(&str, Value)> = vec![
            ("id", field_or_null(block, "id")),
            ("title", sopt(title)),
            ("content", sopt(content_opt)),
            ("children", Value::Array(children)),
            ("language", sopt(language)),
            ("delimiter_type", sopt(delimiter_type)),
            ("source_line", field_or_null(block, "source_line")),
        ];
        attrs.extend(extra);
        Ok(core(core_type, attrs))
    }

    fn build_typed_block_children(
        &self,
        lines_val: &Value,
    ) -> Result<(Vec<Value>, Option<String>), String> {
        let lines: Vec<Value> = match lines_val {
            Value::Array(items) => items.clone(),
            Value::Null => vec![],
            other => vec![other.clone()],
        };
        let mut children: Vec<Value> = Vec::new();
        let mut paragraph_texts: Vec<String> = Vec::new();
        let mut pending: Vec<Value> = Vec::new();
        for line in lines {
            let m = model_of(&line);
            if m == Some("Break::PageBreak") {
                self.flush_inline_paragraph(&pending, &mut children, &mut paragraph_texts)?;
                pending.clear();
                if let Some(dispatched) = self.transform_value(&line)? {
                    children.push(dispatched);
                }
            } else if m == Some("LineBreak") {
                self.flush_inline_paragraph(&pending, &mut children, &mut paragraph_texts)?;
                pending.clear();
            } else if is_adoc_block_level_child(&line) {
                self.flush_inline_paragraph(&pending, &mut children, &mut paragraph_texts)?;
                pending.clear();
                if let Some(dispatched) = self.transform_value(&line)? {
                    children.push(dispatched);
                }
            } else {
                pending.push(line);
            }
        }
        self.flush_inline_paragraph(&pending, &mut children, &mut paragraph_texts)?;
        let content = if paragraph_texts.is_empty() {
            None
        } else {
            Some(paragraph_texts.join("\n\n"))
        };
        Ok((children, content))
    }

    fn flush_inline_paragraph(
        &self,
        pending: &[Value],
        children: &mut Vec<Value>,
        paragraph_texts: &mut Vec<String>,
    ) -> Result<(), String> {
        if pending.is_empty() {
            return Ok(());
        }
        let pending_val = Value::Array(pending.to_vec());
        let mut inline = self.transform_inline_content(&pending_val)?;
        if inline.is_empty() {
            inline.push(text_content(""));
        }
        let text = extract_text(&pending_val);
        paragraph_texts.push(text.clone());
        let source_line = extract_source_line(pending);
        let paragraph = core(
            "ParagraphBlock",
            vec![
                ("content", sv(&text)),
                ("children", Value::Array(inline)),
                ("source_line", source_line.unwrap_or(Value::Null)),
            ],
        );
        children.push(paragraph);
        Ok(())
    }

    fn transform_core_block(&self, block: &Value) -> Result<Value, String> {
        let delimiter = match get(block, "delimiter") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        };
        let lines = Self::extract_source_lines(&field_or_null(block, "lines"));
        let semantic = asciidoc_delimiter_to_semantic(&delimiter);
        let title = self.extract_title_text(&field_or_null(block, "title"));
        let language = self.extract_block_language(block);
        Ok(core(
            "Block",
            vec![
                ("block_semantic_type", sv(semantic)),
                ("delimiter_type", sv(&delimiter)),
                ("id", field_or_null(block, "id")),
                ("title", sopt(title)),
                ("content", sv(&lines.join("\n"))),
                (
                    "lines",
                    Value::Array(lines.into_iter().map(Value::String).collect()),
                ),
                ("language", sopt(language)),
                ("source_line", field_or_null(block, "source_line")),
            ],
        ))
    }

    // -- Lists --------------------------------------------------------------

    fn transform_list(&self, list: &Value, marker_type: &str) -> Result<Value, String> {
        let items: Vec<Value> = match get(list, "items") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let mut out = Vec::new();
        for item in &items {
            if model_of(item) == Some("List::DefinitionItem") {
                out.push(self.transform_definition_item(item)?);
            } else {
                out.push(self.transform_list_item(item)?);
            }
        }
        let title = field_or_null(list, "title");
        let source_line = field_or_null(list, "source_line");
        let mut attrs: Vec<(&str, Value)> = vec![
            ("title", title),
            ("items", Value::Array(out)),
            ("source_line", source_line),
        ];
        let entries = self.list_attribute_entries(list);
        if !entries.is_empty() {
            attrs.push(("element_attributes", Value::Array(entries)));
        }
        if marker_type == "definition" {
            Ok(core("DefinitionList", attrs))
        } else {
            attrs.push(("marker_type", sv(marker_type)));
            Ok(core("ListBlock", attrs))
        }
    }

    fn transform_attached(&self, item: &Value) -> Result<Vec<Value>, String> {
        let attached: Vec<Value> = match get(item, "attached") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let mut out = Vec::new();
        for block in &attached {
            if let Some(converted) = self.transform_value(block)? {
                out.push(converted);
            }
        }
        Ok(out)
    }

    fn transform_list_item(&self, item: &Value) -> Result<Value, String> {
        let content_val = field_or_null(item, "content");
        let inline_children = self.transform_inline_content(&content_val)?;
        let attached_children = self.transform_attached(item)?;
        let content_text = extract_text(&content_val);
        let mut children = inline_children;
        children.extend(attached_children);

        let nested_lists = self.extract_nested_lists(item)?;
        let nested_list = if nested_lists.len() == 1 {
            nested_lists.into_iter().next()
        } else {
            None
        };

        let mut attrs: Vec<(&str, Value)> = vec![
            ("id", field_or_null(item, "id")),
            ("content", sv(&content_text)),
            ("marker", field_or_null(item, "marker")),
            ("source_line", field_or_null(item, "source_line")),
            ("children", Value::Array(children)),
        ];
        if let Some(nl) = nested_list {
            attrs.push(("nested_list", nl));
        }
        Ok(core("ListItem", attrs))
    }

    fn extract_nested_lists(&self, item: &Value) -> Result<Vec<Value>, String> {
        let nested = match get(item, "nested") {
            None | Some(Value::Null) => return Ok(vec![]),
            Some(Value::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
        };
        let mut out = Vec::new();
        for n in &nested {
            match model_of(n) {
                Some("List::Core") | Some("List::Ordered") | Some("List::Unordered") => {
                    let marker_type = list_marker_type(model_of(n).unwrap_or(""));
                    out.push(self.transform_list(n, marker_type)?);
                }
                _ => {}
            }
        }
        Ok(out)
    }

    fn transform_definition_item(&self, item: &Value) -> Result<Value, String> {
        let term_parts: Vec<Value> = match get(item, "terms") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let mut term_strings: Vec<String> = Vec::new();
        let mut primary_term_children: Vec<Value> = Vec::new();
        for (index, part) in term_parts.iter().enumerate() {
            let raw = value_to_s(Some(part));
            let parsed = self.parse_inline_text(&raw)?;
            let transformed = self.transform_inline_content(&Value::Array(parsed))?;
            if index == 0 {
                primary_term_children = transformed.clone();
            }
            term_strings.push(extract_text(&Value::Array(transformed)));
        }

        let contents_items: Vec<Value> = match get(item, "contents") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        // Inline images are only carried by the raw format-model subtree, so
        // take the direct rich path for it. Ordinary text keeps the
        // escape-normalizing string round trip (an escaped delimiter emitted
        // by the serializer must re-parse to the same literal text; see
        // ceradoc-ruby#861).
        let def_children = if contents_items.iter().any(contains_inline_image) {
            self.inline_visit_content(&Value::Array(contents_items))?
        } else {
            let def_text: String = contents_items
                .iter()
                .map(|c| adoc_text_element_to_s(c))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if def_text.is_empty() {
                vec![]
            } else {
                let parsed_defs = self.parse_inline_text(&def_text)?;
                self.transform_inline_content(&Value::Array(parsed_defs))?
            }
        };
        let has_definition = !def_children.is_empty();
        let attached_children = self.transform_attached(item)?;
        let primary_term = term_strings.first().cloned().unwrap_or_default();

        let definitions: Vec<Value> = if has_definition {
            vec![sv(&extract_text(&Value::Array(def_children.clone())))]
        } else {
            vec![]
        };

        let nested_val = self.definition_item_nested(item)?;

        let mut attrs: Vec<(&str, Value)> = vec![
            ("term", sv(&primary_term)),
            (
                "terms",
                Value::Array(term_strings.into_iter().map(Value::String).collect()),
            ),
            ("definitions", Value::Array(definitions)),
            ("attached_children", Value::Array(attached_children)),
            ("source_line", field_or_null(item, "source_line")),
        ];
        if let Some(id) = get(item, "id") {
            if !id.is_null() {
                attrs.push(("id", id.clone()));
            }
        }
        if let Some(nested) = nested_val {
            attrs.push(("nested", nested));
        }
        let mut value = core("DefinitionItem", attrs);
        if self.rich {
            if let Some(map) = value.as_object_mut() {
                map.insert(
                    "term_children".to_string(),
                    Value::Array(primary_term_children),
                );
                map.insert(
                    "definition_children".to_string(),
                    Value::Array(def_children),
                );
            }
        }
        Ok(value)
    }

    fn definition_item_nested(&self, item: &Value) -> Result<Option<Value>, String> {
        let nested = match get(item, "nested") {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
        };
        for n in &nested {
            if model_of(n) == Some("List::Definition") {
                let has_items = matches!(
                    get(n, "items").and_then(Value::as_array),
                    Some(items) if !items.is_empty()
                );
                if has_items {
                    return Ok(Some(self.transform_list(n, "definition")?));
                }
            }
        }
        Ok(None)
    }

    // -- Tables -------------------------------------------------------------

    fn transform_table(&self, table: &Value) -> Result<Value, String> {
        let rows_in: Vec<Value> = match get(table, "rows") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let mut rows = Vec::new();
        for row in &rows_in {
            rows.push(self.transform_table_row(row)?);
        }
        let title: Option<String> = match get(table, "title") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) | None => None,
            Some(other) => Some(value_to_s(Some(other))),
        };
        // The column specification (`[cols="1,1,3"]`) is table meaning, not
        // formatting noise: CoreModel::Table carries it as `cols`, one entry
        // per column (ceradoc-ruby#727). A table without one carries no
        // `cols` key at all.
        let cols: Vec<Value> = table_cols(table)
            .into_iter()
            .map(Value::String)
            .collect();
        let mut pairs: Vec<(&str, Value)> = vec![
            ("id", field_or_null(table, "id")),
            ("title", sopt(title)),
        ];
        if !cols.is_empty() {
            pairs.push(("cols", Value::Array(cols)));
        }
        pairs.push(("rows", Value::Array(rows)));
        pairs.push(("source_line", field_or_null(table, "source_line")));
        pairs.extend(self.table_attribute_extras(table));
        Ok(core("Table", pairs))
    }

    fn transform_table_row(&self, row: &Value) -> Result<Value, String> {
        let cells_in: Vec<Value> = match get(row, "columns") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let mut cells = Vec::new();
        for cell in &cells_in {
            cells.push(self.transform_table_cell(cell)?);
        }
        let header = match get(row, "header") {
            Some(Value::Bool(b)) => *b,
            Some(Value::Null) | None => false,
            Some(_) => truthy(get(row, "header")),
        };
        Ok(core(
            "TableRow",
            vec![
                ("cells", Value::Array(cells)),
                ("header", Value::Bool(header)),
                ("source_line", field_or_null(row, "source_line")),
            ],
        ))
    }

    fn transform_table_cell(&self, cell: &Value) -> Result<Value, String> {
        let content_val = field_or_null(cell, "content");
        let mut children = self.transform_inline_content(&content_val)?;
        if children.len() != 1 || type_of(&children[0]) != Some("TextContent") {
            for child in &mut children {
                if type_of(child) == Some("TextContent") {
                    if let Value::Object(map) = child {
                        if let Some(Value::String(text)) = map.get_mut("text") {
                            *text = fold_cell_newlines(text);
                        }
                    }
                }
            }
        }
        let content_text = extract_text(&content_val);
        let alignment = match str_field(cell, "halign") {
            Some(h) => match h.as_str() {
                "<" => Some("left".to_string()),
                "^" => Some("center".to_string()),
                ">" => Some("right".to_string()),
                _ => None,
            },
            None => None,
        };
        let vertical_alignment = match str_field(cell, "valign") {
            Some(v) => match v.as_str() {
                "<" => Some("top".to_string()),
                "^" => Some("middle".to_string()),
                ">" => Some("bottom".to_string()),
                _ => None,
            },
            None => None,
        };
        let raw_style = str_field(cell, "style");
        // A cell's `h` style spec marks a header cell; it is the header
        // flag, not a content style (ceradoc-ruby#756).
        let header = truthy(get(cell, "header")) || raw_style.as_deref() == Some("h");
        let style = match raw_style.as_deref() {
            Some("d") => Some("default".to_string()),
            Some("s") => Some("strong".to_string()),
            Some("e") => Some("emphasis".to_string()),
            Some("m") => Some("monospace".to_string()),
            Some("a") => Some("asciidoc".to_string()),
            Some("l") => Some("literal".to_string()),
            Some("v") => Some("verse".to_string()),
            _ => None,
        };
        Ok(core(
            "TableCell",
            vec![
                ("content", sv(&content_text)),
                ("alignment", sopt(alignment)),
                ("vertical_alignment", sopt(vertical_alignment)),
                ("colspan", field_or_null(cell, "colspan")),
                ("rowspan", field_or_null(cell, "rowspan")),
                ("header", Value::Bool(header)),
                ("style", sopt(style)),
                ("children", Value::Array(children)),
                ("source_line", field_or_null(cell, "source_line")),
            ],
        ))
    }
}

impl<'a> Xf<'a> {
    // -- Inline transform visitor -------------------------------------------

    fn transform_inline_content(&self, content: &Value) -> Result<Vec<Value>, String> {
        self.inline_visit_content(content)
    }

    fn inline_visit_content(&self, content: &Value) -> Result<Vec<Value>, String> {
        match content {
            Value::Null => Ok(vec![]),
            Value::Array(items) => self.inline_visit_array(items),
            Value::String(s) => {
                if s.is_empty() {
                    Ok(vec![])
                } else {
                    Ok(vec![text_content(&decode_entities(s))])
                }
            }
            Value::Object(map) if map.contains_key("model") => {
                let m = model_of(content).unwrap_or("");
                if m == "TextElement" {
                    let inner = field_or_null(content, "content");
                    return self.inline_visit_content(&inner);
                }
                if m == "Term" {
                    let term_text = decode_entities(&value_to_s(get(content, "term")));
                    let format_type = match get(content, "type") {
                        Some(Value::String(s)) => Some(s.clone()),
                        Some(Value::Null) | None => None,
                        Some(other) => Some(value_to_s(Some(other))),
                    };
                    return Ok(vec![core(
                        "TermElement",
                        vec![
                            ("content", sv(&term_text)),
                            ("format_type", sopt(format_type)),
                        ],
                    )]);
                }
                match self.transform_model(content)? {
                    Some(node) => Ok(vec![node]),
                    None => Ok(vec![Value::Null]),
                }
            }
            other => {
                let text = decode_entities(&extract_text(other));
                if text.is_empty() {
                    Ok(vec![])
                } else {
                    Ok(vec![text_content(&text)])
                }
            }
        }
    }

    fn inline_visit_array(&self, items: &[Value]) -> Result<Vec<Value>, String> {
        let mut result: Vec<Value> = Vec::new();
        let mut previous: Option<&Value> = None;
        for item in items {
            let transformed = self.inline_visit_content(item)?;
            if transformed.is_empty() {
                continue;
            }
            if line_break_between(previous, item) && !ends_with_hard_line_break(&result) {
                fold_soft_break(&mut result, transformed);
            } else {
                result.extend(transformed);
            }
            previous = Some(item);
        }
        Ok(merge_escaped_fragments(result))
    }

    fn recorded_constraint(&self, inline: &Value) -> Option<String> {
        let m = model_of(inline)?;
        let has_unconstrained = matches!(
            m,
            "Inline::Bold"
                | "Inline::Italic"
                | "Inline::Monospace"
                | "Inline::Highlight"
                | "Inline::Strikethrough"
                | "Inline::Span"
        );
        if !has_unconstrained {
            return None;
        }
        let unconstrained = match get(inline, "unconstrained") {
            Some(Value::Null) => false,
            Some(value) => truthy(Some(value)),
            None => matches!(m, "Inline::Bold" | "Inline::Italic" | "Inline::Monospace"),
        };
        Some(if unconstrained {
            "unconstrained".to_string()
        } else {
            "constrained".to_string()
        })
    }

    fn parse_nested_inline_children(&self, text: &str) -> Result<Vec<Value>, String> {
        if text.is_empty() {
            return Ok(vec![]);
        }
        let parsed = self.parse_and_transform_inline(text)?;
        let Value::Array(items) = parsed else {
            return Ok(vec![]);
        };
        let has_marks = items.iter().any(|child| {
            type_of(child)
                .map(is_core_inline_element_type)
                .unwrap_or(false)
        });
        if has_marks {
            Ok(items)
        } else {
            Ok(vec![])
        }
    }

    /// Reparse the body of an italic span with a synthetic word-boundary
    /// sentinel around it. The outer `_` delimiter is a WORD character, so
    /// constrained marks touching either edge stay literal, matching
    /// Asciidoctor (`_*foo* bar_` keeps `*foo*` literal, `_x *y* z_` nests
    /// bold). The sentinel is a control character no other inline rule
    /// accepts, and is stripped from the resulting edge text runs.
    fn parse_nested_inline_children_bounded(&self, text: &str) -> Result<Vec<Value>, String> {
        if text.is_empty() {
            return Ok(vec![]);
        }
        let wrapped = format!("\u{1}{text}\u{1}");
        let parsed = self.parse_and_transform_inline(&wrapped)?;
        let Value::Array(mut items) = parsed else {
            return Ok(vec![]);
        };
        strip_nested_sentinel(&mut items);
        let has_marks = items.iter().any(|child| {
            type_of(child)
                .map(is_core_inline_element_type)
                .unwrap_or(false)
        });
        if has_marks {
            Ok(items)
        } else {
            Ok(vec![])
        }
    }

    fn transform_inline(&self, inline: &Value, format_type: &str) -> Result<Value, String> {
        let core_type = core_inline_type_for(format_type);
        let content = field_or_null(inline, "content");
        let structured = matches!(
            &content,
            Value::Array(items)
                if items.iter().any(|item| {
                    matches!(item, Value::Object(map) if map.contains_key("model"))
                })
        );
        let (raw_content, children) = if structured {
            let transformed = self.inline_visit_content(&content)?;
            let has_marks = transformed.iter().any(|child| {
                type_of(child).map(is_core_inline_element_type).unwrap_or(false)
            });
            let text: String = transformed
                .iter()
                .map(|child| {
                    if type_of(child) == Some("TextContent") {
                        str_or_empty(child, "text")
                    } else {
                        extract_text(child)
                    }
                })
                .collect();
            if has_marks {
                (text, transformed)
            } else {
                let reparsed = if format_type == "italic" {
                    self.parse_nested_inline_children_bounded(&text)?
                } else {
                    self.parse_nested_inline_children(&text)?
                };
                (text, reparsed)
            }
        } else {
            let raw = extract_text(&content);
            let children = if format_type == "italic" {
                self.parse_nested_inline_children_bounded(&raw)?
            } else {
                self.parse_nested_inline_children(&raw)?
            };
            (raw, children)
        };
        let mut attrs: Vec<(&str, Value)> = vec![
            ("content", sv(&raw_content)),
            ("source_line", field_or_null(inline, "source_line")),
        ];
        if !children.is_empty() {
            attrs.push(("children", Value::Array(children)));
        }
        if let Some(constraint) = self.recorded_constraint(inline) {
            attrs.push(("constraint", sv(&constraint)));
        }
        Ok(core(core_type, attrs))
    }

    fn transform_inline_text(&self, inline: &Value, format_type: &str) -> Result<Value, String> {
        let text = match get(inline, "text") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        };
        let core_type = core_inline_type_for(format_type);
        Ok(core(
            core_type,
            vec![
                ("content", sv(&text)),
                ("source_line", field_or_null(inline, "source_line")),
            ],
        ))
    }

    // `<<<`: a page break is a block-level CoreModel node carrying the
    // `page_break` semantic type (the hub shape the DOCX lane emits and
    // FromCoreModel re-emits as `<<<`), ceradoc-ruby#756.
    fn transform_page_break(&self, value: &Value) -> Result<Value, String> {
        Ok(core(
            "Block",
            vec![
                ("block_semantic_type", sv("page_break")),
                ("source_line", field_or_null(value, "source_line")),
            ],
        ))
    }

    fn transform_inline_footnote(&self, footnote: &Value) -> Result<Value, String> {
        let footnote_text = match get(footnote, "text") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        };
        let parsed = self.parse_and_transform_inline(&footnote_text)?;
        let (content, children) = match parsed {
            Value::Array(items) => {
                let text = extract_text(&Value::Array(items.clone()));
                (text, items)
            }
            other => {
                let text = match &other {
                    Value::String(s) => s.clone(),
                    other => value_to_s(Some(other)),
                };
                (text, vec![])
            }
        };
        let target = opt_string_field(footnote, "id");
        let mut value = core(
            "FootnoteElement",
            vec![
                ("target", sopt(target.clone())),
                ("content", sv(&content)),
                ("children", Value::Array(children)),
                ("source_line", field_or_null(footnote, "source_line")),
            ],
        );
        let edges = footnote_edges(target.as_deref(), None);
        set_edges(&mut value, edges);
        Ok(value)
    }

    fn transform_link(&self, link: &Value) -> Result<Value, String> {
        let target = opt_string_field(link, "path");
        let name = opt_string_field(link, "name");
        let content = match name {
            Some(n) => Some(n),
            None => target.clone(),
        };
        let mut value = core(
            "LinkElement",
            vec![
                ("target", sopt(target.clone())),
                ("content", sopt(content.clone())),
                ("source_line", field_or_null(link, "source_line")),
            ],
        );
        let mut edges = Vec::new();
        if let Some(t) = &target {
            if !t.is_empty() {
                if let Some(address) = parse_address(t, None) {
                    edges.push(build_edge(
                        "link",
                        address_to_value(&address),
                        None,
                        content.as_deref(),
                        link_options(),
                    ));
                }
            }
        }
        set_edges(&mut value, edges);
        Ok(value)
    }

    fn transform_inline_anchor(&self, anchor: &Value) -> Result<Value, String> {
        let id = value_to_s(get(anchor, "id"));
        Ok(core(
            "InlineElement",
            vec![
                ("format_type", sv("anchor")),
                ("target", sv(&id)),
                ("content", sv("")),
                ("source_line", field_or_null(anchor, "source_line")),
            ],
        ))
    }

    fn transform_cross_reference(&self, xref: &Value) -> Result<Value, String> {
        let target = opt_string_field(xref, "href");
        let parsed = parse_xref_args(get(xref, "args").unwrap_or(&Value::Null));
        let content = match &parsed.display {
            Some(display) => Some(decode_entities(&unescape_asciidoc(display))),
            None if parsed.named.is_empty() => target.clone(),
            None => None,
        };
        let reference_args: Vec<Value> = parsed
            .named
            .iter()
            .map(|(name, value)| {
                let mut map = Map::new();
                map.insert("type".to_string(), sv("ReferenceArg"));
                map.insert("name".to_string(), sv(name));
                map.insert(
                    "value".to_string(),
                    sv(&unescape_asciidoc(&decode_entities(value))),
                );
                Value::Object(map)
            })
            .collect();
        let mut value = core(
            "CrossReferenceElement",
            vec![
                ("target", sopt(target.clone())),
                ("content", sopt(content.clone())),
                ("source_line", field_or_null(xref, "source_line")),
                ("reference_args", Value::Array(reference_args)),
            ],
        );
        let mut edges = Vec::new();
        if let Some(t) = &target {
            if !t.is_empty() {
                let hint = xref_hint(t);
                if let Some(mut address) = parse_address(t, Some(hint)) {
                    let label = content.as_deref();
                    if parsed.named.is_empty() {
                        edges.push(build_edge(
                            "navigation",
                            address_to_value(&address),
                            None,
                            label,
                            navigation_options(),
                        ));
                    } else {
                        if let Some((_, locator)) =
                            parsed.named.iter().find(|(name, _)| name == "clause")
                        {
                            address.fragment = Some(locator.clone());
                        } else if let Some((_, locator)) = parsed.named.first() {
                            address.fragment = Some(locator.clone());
                        }
                        edges.push(build_edge(
                            "citation",
                            address_to_value(&address),
                            None,
                            label,
                            citation_options(),
                        ));
                    }
                }
            }
        }
        set_edges(&mut value, edges);
        Ok(value)
    }

    fn transform_citation(&self, citation: &Value) -> Result<Value, String> {
        let keys = crate::citation::string_list(get(citation, "keys"));
        let locator = crate::citation::string_field(get(citation, "locator"));
        let prefix = crate::citation::string_field(get(citation, "prefix"));
        let suffix = crate::citation::string_field(get(citation, "suffix"));
        let content = keys.join(",");
        let mut attrs: Vec<(&str, Value)> = vec![
            ("content", sv(&content)),
            ("source_line", field_or_null(citation, "source_line")),
            (
                "keys",
                Value::Array(keys.iter().map(|key| sv(key)).collect()),
            ),
        ];
        if let Some(locator) = &locator {
            attrs.push(("locator", sv(locator)));
        }
        if let Some(prefix) = &prefix {
            attrs.push(("prefix", sv(prefix)));
        }
        if let Some(suffix) = &suffix {
            attrs.push(("suffix", sv(suffix)));
        }
        let id = opt_string_field(citation, "id");
        let edges = derive_citation_edges(&keys, locator.as_deref(), id.as_deref());
        if !edges.is_empty() {
            attrs.push(("edges", Value::Array(edges)));
        }
        Ok(core("CitationElement", attrs))
    }

    fn transform_stem(&self, stem: &Value) -> Result<Value, String> {
        let content = match get(stem, "content") {
            Some(Value::Null) | None => None,
            Some(other) => Some(decode_entities(&value_to_s(Some(other)))),
        };
        let stem_type = match get(stem, "type") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => "stem".to_string(),
            Some(other) => value_to_s(Some(other)),
        };
        Ok(core(
            "StemElement",
            vec![
                ("content", sopt(content)),
                ("stem_type", sv(&stem_type)),
                ("source_line", field_or_null(stem, "source_line")),
            ],
        ))
    }

    fn transform_attribute_reference(&self, reference: &Value) -> Result<Value, String> {
        let name = match get(reference, "name") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        };
        let content = format!("{{{name}}}");
        Ok(core(
            "InlineElement",
            vec![
                ("format_type", sv("attribute_reference")),
                ("target", sv(&name)),
                ("content", sv(&content)),
            ],
        ))
    }

    fn transform_passthrough(&self, passthrough: &Value) -> Result<Value, String> {
        let content = match get(passthrough, "content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        };
        Ok(core("RawInlineElement", vec![("content", sv(&content))]))
    }

    fn transform_hard_line_break(&self, _value: &Value) -> Result<Value, String> {
        Ok(core("HardLineBreakElement", vec![("content", sv(""))]))
    }

    fn transform_span(&self, span: &Value) -> Result<Value, String> {
        let text = match get(span, "text") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        };
        let mut attrs: Vec<(&str, Value)> = vec![
            ("content", sv(&text)),
            ("source_line", field_or_null(span, "source_line")),
        ];
        if let Some(constraint) = self.recorded_constraint(span) {
            attrs.push(("constraint", sv(&constraint)));
        }
        let entries = span_attribute_entries(get(span, "attributes"));
        if !entries.is_empty() {
            attrs.push(("element_attributes", Value::Array(entries)));
        }
        Ok(core("SpanElement", attrs))
    }

    /// Metanorma inline macros (`span:`, `term:`, `index:`, designation
    /// macros, `lang:`, `autonumber:`):
    ///
    /// - `span:class[text]` -> SpanElement carrying the class list in its
    ///   `class` element attribute;
    /// - `term:name[display]` -> TermElement with the `name,display`
    ///   reference text (`term:[name, display]`'s shape);
    /// - `alt:`/`admitted:`/`deprecated:`/`domain:`/`preferred:name[text]`
    ///   -> TermElement whose `format_type` is the designation;
    /// - `index:`/`lang:`/`autonumber:` -> InlineElement with that
    ///   `format_type`, `target` and `content` (nested inline markup kept
    ///   in `children`).
    fn transform_macro(&self, mac: &Value) -> Result<Value, String> {
        let name = str_or_empty(mac, "name").to_lowercase();
        let target = str_or_empty(mac, "target");
        let text = str_or_empty(mac, "text");
        let source_line = field_or_null(mac, "source_line");
        match name.as_str() {
            "span" => {
                let children = self.parse_nested_inline_children(&text)?;
                let mut attrs: Vec<(&str, Value)> = vec![
                    ("content", sv(&text)),
                    (
                        "element_attributes",
                        Value::Array(vec![block_element_attribute("class", &target)]),
                    ),
                    ("source_line", source_line),
                ];
                if !children.is_empty() {
                    attrs.push(("children", Value::Array(children)));
                }
                Ok(core("SpanElement", attrs))
            }
            "term" => {
                let content = if text.is_empty() {
                    target.clone()
                } else {
                    format!("{target},{text}")
                };
                Ok(core(
                    "TermElement",
                    vec![
                        ("content", sv(&content)),
                        ("format_type", sv("term")),
                        ("source_line", source_line),
                    ],
                ))
            }
            "alt" | "admitted" | "deprecated" | "domain" | "preferred" => {
                let mut attrs: Vec<(&str, Value)> = vec![
                    ("content", sv(&text)),
                    ("format_type", sv(&name)),
                    ("source_line", source_line),
                ];
                if !target.is_empty() {
                    attrs.push(("target", sv(&target)));
                }
                Ok(core("TermElement", attrs))
            }
            "inherit" => {
                let children = if text.contains("<<") {
                    self.parse_nested_inline_children(&text)?
                } else {
                    vec![text_content(&text)]
                };
                let mut attrs: Vec<(&str, Value)> = vec![
                    ("format_type", sv("inherit")),
                    ("content", sv(&text)),
                    ("source_line", source_line),
                ];
                if !children.is_empty() {
                    attrs.push(("children", Value::Array(children)));
                }
                Ok(core("InlineElement", attrs))
            }
            "concept" => {
                Ok(core(
                    "TermElement",
                    vec![
                        ("content", sv(&text)),
                        ("format_type", sv("term")),
                        ("source_line", source_line),
                    ],
                ))
            }
            "index-concealed" | "index-visible" => {
                let format = if name == "index-visible" {
                    "index-visible"
                } else {
                    "index-concealed"
                };
                let children = self.parse_nested_inline_children(&text)?;
                let mut attrs: Vec<(&str, Value)> = vec![
                    ("format_type", sv(format)),
                    ("content", sv(&text)),
                    ("source_line", source_line),
                ];
                if !children.is_empty() {
                    attrs.push(("children", Value::Array(children)));
                }
                Ok(core("InlineElement", attrs))
            }
            "index-range" => {
                let inner = strip_index_wrappers(&text);
                let children = self.parse_nested_inline_children(&inner)?;
                let mut attrs: Vec<(&str, Value)> = vec![
                    ("format_type", sv("index-range")),
                    ("content", sv(&inner)),
                    ("target", sv(&target)),
                    ("source_line", source_line),
                ];
                if !children.is_empty() {
                    attrs.push(("children", Value::Array(children)));
                }
                Ok(core("InlineElement", attrs))
            }
            "index" | "lang" | "autonumber" => {
                let children = self.parse_nested_inline_children(&text)?;
                let mut attrs: Vec<(&str, Value)> = vec![
                    ("format_type", sv(&name)),
                    ("content", sv(&text)),
                    ("target", sv(&target)),
                    ("source_line", source_line),
                ];
                if !children.is_empty() {
                    attrs.push(("children", Value::Array(children)));
                }
                Ok(core("InlineElement", attrs))
            }
            _ => Ok(text_content(&format!("{name}:{target}[{text}]"))),
        }
    }

    // -- Other transformers -------------------------------------------------

    fn transform_term(&self, term: &Value) -> Result<Value, String> {
        let text = value_to_s(get(term, "term"));
        let term_type = match get(term, "type") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => "preferred".to_string(),
            Some(other) => value_to_s(Some(other)),
        };
        let lang = match get(term, "lang") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => "en".to_string(),
            Some(other) => value_to_s(Some(other)),
        };
        Ok(core(
            "Term",
            vec![
                ("text", sv(&text)),
                ("term_type", sv(&term_type)),
                ("lang", sv(&lang)),
                ("source_line", field_or_null(term, "source_line")),
            ],
        ))
    }

    fn transform_comment_block(&self, comment: &Value) -> Result<Value, String> {
        let text = value_to_s(get(comment, "text"));
        Ok(core("CommentBlock", vec![("content", sv(&text))]))
    }

    fn transform_comment_line(&self, comment: &Value) -> Result<Value, String> {
        let text = value_to_s(get(comment, "text"));
        Ok(core("CommentLine", vec![("text", sv(&text))]))
    }

    fn transform_admonition(&self, admonition: &Value) -> Result<Value, String> {
        let atype = match get(admonition, "type") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Null) | None => None,
            Some(other) => Some(value_to_s(Some(other))),
        };
        let canonical = match &atype {
            Some(style) if is_admonition_style(style) => style.to_uppercase(),
            Some(style) => style.clone(),
            None => String::new(),
        };
        let content_val = field_or_null(admonition, "content");
        let mut inline = self.transform_inline_content(&content_val)?;
        if inline.is_empty() {
            inline.push(text_content(""));
        }
        let content_text = extract_text(&content_val);
        let source_line = field_or_null(admonition, "source_line");
        let paragraph = core(
            "ParagraphBlock",
            vec![
                ("content", sv(&content_text)),
                ("children", Value::Array(inline)),
                ("source_line", source_line.clone()),
            ],
        );
        let mut attrs: Vec<(&str, Value)> = vec![
            ("annotation_type", sv(&canonical)),
            ("content", sv(&content_text)),
            ("children", Value::Array(vec![paragraph])),
            ("source_line", source_line),
        ];
        // An admonition whose model carries a block attribute list keeps it
        // on the AnnotationBlock the same way the delimited-block style does
        // (ceradoc-rs#62).
        attrs.extend(self.block_attribute_extras(admonition));
        Ok(core("AnnotationBlock", attrs))
    }

    fn transform_image(&self, image: &Value, inline: bool) -> Result<Value, String> {
        let src_raw = match get(image, "src") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        };
        let src = match src_raw.strip_prefix(':') {
            Some(rest) => rest.to_string(),
            None => src_raw,
        };
        let alt = opt_string_field(image, "alt");
        let title = opt_string_field(image, "title");
        let caption = opt_string_field(image, "caption");
        let width = opt_string_field(image, "width");
        let height = opt_string_field(image, "height");
        let link = opt_string_field(image, "link");
        let role = opt_string_field(image, "role");
        let mut value = core(
            "Image",
            vec![
                ("src", sv(&src)),
                ("alt", sopt(alt.clone())),
                ("title", sopt(title)),
                ("caption", sopt(caption)),
                ("width", sopt(width)),
                ("height", sopt(height)),
                ("link", sopt(link)),
                ("role", sopt(role)),
                ("inline", Value::Bool(inline)),
                ("source_line", field_or_null(image, "source_line")),
            ],
        );
        let mut edges = Vec::new();
        if !src.is_empty() {
            let hint = path_or_url_hint(&src);
            if let Some(address) = parse_address(&src, Some(hint)) {
                edges.push(build_edge(
                    "image_ref",
                    address_to_value(&address),
                    None,
                    alt.as_deref(),
                    image_ref_options(alt.as_deref()),
                ));
            }
        }
        set_edges(&mut value, edges);
        Ok(value)
    }

    fn transform_bibliography(&self, bib: &Value) -> Result<Value, String> {
        let entries_in: Vec<Value> = match get(bib, "entries") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        let mut entries = Vec::new();
        for entry in &entries_in {
            entries.push(self.transform_bibliography_entry(entry)?);
        }
        let title = value_to_s(get(bib, "title"));
        // An intro paragraph between the title and the entries rides the
        // Bibliography's children as its inline runs (ceradoc/ceradoc-rs#78).
        let content_val = field_or_null(bib, "content");
        let children = if content_val.is_null() {
            Vec::new()
        } else {
            self.transform_inline_content(&content_val)?
        };
        let mut attrs: Vec<(&str, Value)> = vec![
            ("id", field_or_null(bib, "id")),
            ("title", sv(&title)),
            ("entries", Value::Array(entries)),
            ("source_line", field_or_null(bib, "source_line")),
        ];
        if !children.is_empty() {
            attrs.push(("children", Value::Array(children)));
        }
        Ok(core("Bibliography", attrs))
    }

    fn transform_bibliography_entry(&self, entry: &Value) -> Result<Value, String> {
        let content = get(entry, "content");
        let ref_text = match get(entry, "ref_text") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => {
                let inner = field_or_null(entry, "content");
                if inner.is_null() {
                    String::new()
                } else {
                    extract_text(&inner)
                }
            }
            Some(other) => value_to_s(Some(other)),
        };
        let children = match content {
            Some(value) if !value.is_null() => self.transform_inline_content(value)?,
            _ => {
                if ref_text.is_empty() {
                    vec![]
                } else {
                    vec![text_content(&ref_text)]
                }
            }
        };
        Ok(core(
            "BibliographyEntry",
            vec![
                ("anchor_name", field_or_null(entry, "anchor_name")),
                ("document_id", field_or_null(entry, "document_id")),
                ("ref_text", sv(&ref_text)),
                ("children", Value::Array(children)),
                ("source_line", field_or_null(entry, "source_line")),
            ],
        ))
    }

    // -- Include / Embed ----------------------------------------------------

    fn transform_include_like(
        &self,
        model: &Value,
        core_type: &str,
        kind: &str,
    ) -> Result<Value, String> {
        let attrs_val = get(model, "attributes");
        let options = build_include_options(attrs_val);
        let raw_options = extract_raw_options(attrs_val);
        let target = match get(model, "path") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(Some(other)),
        };
        let line_break = match get(model, "line_break") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) => String::new(),
            None => "\n".to_string(),
            Some(other) => value_to_s(Some(other)),
        };
        let mut value = core(
            core_type,
            vec![
                ("target", sv(&target)),
                ("options", options.clone()),
                ("raw_options", sv(&raw_options)),
                ("line_break", sv(&line_break)),
                ("source_line", field_or_null(model, "source_line")),
            ],
        );
        let mut edges = Vec::new();
        if !target.is_empty() {
            let hint = path_or_url_hint(&target);
            if let Some(address) = parse_address(&target, Some(hint)) {
                edges.push(build_edge(
                    kind,
                    address_to_value(&address),
                    None,
                    None,
                    edge_include_options(&options),
                ));
            }
        }
        set_edges(&mut value, edges);
        Ok(value)
    }
}

fn opt_string_field(v: &Value, key: &str) -> Option<String> {
    match get(v, key) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Null) | None => None,
        Some(other) => Some(value_to_s(Some(other))),
    }
}

/// A hard line break already separates the next inline run; a soft-wrap
/// space must not be inserted after it (ceradoc/ceradoc-rs#76).
fn ends_with_hard_line_break(result: &[Value]) -> bool {
    result
        .last()
        .map(|v| type_of(v) == Some("HardLineBreakElement"))
        .unwrap_or(false)
}

fn line_break_between(previous: Option<&Value>, current: &Value) -> bool {
    let Some(prev) = previous else {
        return false;
    };
    if model_of(prev) != Some("TextElement") {
        return false;
    }
    if model_of(current) == Some("TextElement") && text_element_line_break(current) == "+" {
        return false;
    }
    !text_element_line_break(prev).is_empty()
}

fn fold_soft_break(result: &mut Vec<Value>, transformed: Vec<Value>) {
    if result.is_empty() {
        result.extend(transformed);
        return;
    }
    let last_is_text = result
        .last()
        .map(|v| type_of(v) == Some("TextContent"))
        .unwrap_or(false);
    let first_is_text = transformed
        .first()
        .map(|v| type_of(v) == Some("TextContent"))
        .unwrap_or(false);
    if last_is_text {
        let last_text = str_or_empty(result.last().unwrap(), "text");
        if first_is_text {
            let first_text = str_or_empty(&transformed[0], "text");
            if let Some(last) = result.last_mut() {
                *last = text_content(&format!("{last_text} {first_text}"));
            }
            result.extend(transformed.into_iter().skip(1));
        } else {
            if let Some(last) = result.last_mut() {
                *last = text_content(&format!("{last_text} "));
            }
            result.extend(transformed);
        }
    } else if first_is_text {
        let first_text = str_or_empty(&transformed[0], "text");
        result.push(text_content(&format!(" {first_text}")));
        result.extend(transformed.into_iter().skip(1));
    } else {
        result.push(text_content(" "));
        result.extend(transformed);
    }
}

fn strip_nested_sentinel(items: &mut Vec<Value>) {
    fn strip_prefix(value: &mut Value) {
        if type_of(value) != Some("TextContent") {
            return;
        }
        let Value::Object(map) = value else {
            return;
        };
        if let Some(Value::String(text)) = map.get_mut("text") {
            if let Some(rest) = text.strip_prefix('\u{1}') {
                *text = rest.to_string();
            }
        }
    }
    fn strip_suffix(value: &mut Value) {
        if type_of(value) != Some("TextContent") {
            return;
        }
        let Value::Object(map) = value else {
            return;
        };
        if let Some(Value::String(text)) = map.get_mut("text") {
            if let Some(rest) = text.strip_suffix('\u{1}') {
                *text = rest.to_string();
            }
        }
    }
    fn is_empty_text(value: &Value) -> bool {
        type_of(value) == Some("TextContent")
            && get(value, "text")
                .and_then(Value::as_str)
                .is_some_and(str::is_empty)
    }
    if let Some(first) = items.first_mut() {
        strip_prefix(first);
    }
    if items.first().is_some_and(is_empty_text) {
        items.remove(0);
    }
    if let Some(last) = items.last_mut() {
        strip_suffix(last);
    }
    if items.last().is_some_and(is_empty_text) {
        items.pop();
    }
}

/// Collapse line breaks and surrounding horizontal whitespace inside a
/// table cell's top-level text run into one space, matching the legacy
/// front end's paragraph text for multiline cells.
fn fold_cell_newlines(text: &str) -> String {
    if !text.contains('\n') && !text.contains('\r') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' || c == '\r' {
            if c == '\r' && matches!(chars.peek(), Some('\n')) {
                chars.next();
            }
            while out.ends_with(' ') || out.ends_with('\t') {
                out.pop();
            }
            while let Some(&next) = chars.peek() {
                if next == '\n' || next == '\r' || next == ' ' || next == '\t' {
                    chars.next();
                } else {
                    break;
                }
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

const ESCAPABLE_DELIMITERS: &str = "!\"#$%&'()*+,-./:;=?@[]^_`{|}~";

fn merge_escaped_fragments(children: Vec<Value>) -> Vec<Value> {
    let mut groups: Vec<Vec<Value>> = Vec::new();
    for child in children {
        let is_text = type_of(&child) == Some("TextContent");
        let last_is_text_group = groups
            .last()
            .and_then(|group| group.last())
            .map(|c| type_of(c) == Some("TextContent"))
            .unwrap_or(false);
        if is_text && last_is_text_group {
            groups.last_mut().unwrap().push(child);
        } else {
            groups.push(vec![child]);
        }
    }
    let mut out = Vec::new();
    for group in groups {
        if escaped_fragment_group(&group) {
            let joined: String = group.iter().map(|c| str_or_empty(c, "text")).collect();
            out.push(text_content(&joined));
        } else {
            out.extend(group);
        }
    }
    out
}

fn escaped_fragment_group(group: &[Value]) -> bool {
    if group.len() < 2 {
        return false;
    }
    let texts: Vec<String> = group.iter().map(|c| str_or_empty(c, "text")).collect();
    if texts.iter().any(|t| {
        t.chars()
            .any(|c| matches!(c, '\u{201c}' | '\u{201d}' | '\u{2018}' | '\u{2019}'))
    }) {
        return false;
    }
    texts.iter().any(|t| {
        let mut chars = t.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => ESCAPABLE_DELIMITERS.contains(c),
            _ => false,
        }
    })
}

// AsciiDoc positional attribute-list shorthand: `.role` / `.a.b` (and the
// compact `#id.role` form) carries block/inline roles, not a style token.
// A single role stays as-is; dotted roles join with a space, matching the
// Asciidoctor `role` attribute.
fn role_shorthand_from_token(token: &str) -> Option<String> {
    let token = token.trim();
    if !(token.starts_with('.') || token.starts_with('#')) {
        return None;
    }
    let role_part = match token.find('#') {
        Some(index) => {
            let after = &token[index + 1..];
            match after.find('.') {
                Some(dot) => &after[dot + 1..],
                None => "",
            }
        }
        None => token,
    };
    let roles: Vec<&str> = role_part
        .split('.')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if roles.is_empty() {
        None
    } else {
        Some(roles.join(" "))
    }
}

fn block_element_attribute(name: &str, value: &str) -> Value {
    core(
        "ElementAttribute",
        vec![("name", sv(name)), ("value", sv(value))],
    )
}

fn unquote_attribute_value(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

fn span_attribute_entries(attrs: Option<&Value>) -> Vec<Value> {
    let Some(attrs) = attrs else {
        return vec![];
    };
    if attrs.is_null() {
        return vec![];
    }
    let mut out = Vec::new();
    if let Some(positional) = get(attrs, "positional").and_then(Value::as_array) {
        for entry in positional {
            let value = match get(entry, "value") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => value_to_s(Some(other)),
            };
            out.push(core(
                "ElementAttribute",
                vec![("name", sv("positional")), ("value", sv(&value))],
            ));
        }
    }
    if let Some(named) = get(attrs, "named").and_then(Value::as_array) {
        for entry in named {
            let name = match get(entry, "name") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => String::new(),
                Some(other) => value_to_s(Some(other)),
            };
            let values: Vec<Value> = match get(entry, "value") {
                Some(Value::Array(items)) => items.clone(),
                Some(Value::Null) | None => vec![],
                Some(other) => vec![other.clone()],
            };
            for value in values {
                let text = match value {
                    Value::String(s) => s,
                    Value::Null => String::new(),
                    other => value_to_s(Some(&other)),
                };
                out.push(core(
                    "ElementAttribute",
                    vec![("name", sv(&name)), ("value", sv(&text))],
                ));
            }
        }
    }
    out
}

fn core_inline_type_for(format_type: &str) -> &'static str {
    match format_type {
        "bold" => "BoldElement",
        "italic" => "ItalicElement",
        "monospace" => "MonospaceElement",
        "underline" => "UnderlineElement",
        "strikethrough" => "StrikethroughElement",
        "subscript" => "SubscriptElement",
        "superscript" => "SuperscriptElement",
        "highlight" => "HighlightElement",
        "link" => "LinkElement",
        "xref" => "CrossReferenceElement",
        "citation" => "CitationElement",
        "stem" => "StemElement",
        "footnote" => "FootnoteElement",
        "hard_line_break" => "HardLineBreakElement",
        "text" => "TextElement",
        "span" => "SpanElement",
        "term" => "TermElement",
        "line_break" => "LineBreakElement",
        _ => "InlineElement",
    }
}

// ---------------------------------------------------------------------------
// AsciiDoc model to_s / to_adoc subset
// ---------------------------------------------------------------------------

fn contains_inline_image(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(contains_inline_image),
        Value::Object(map) => {
            model_of(value) == Some("Image::InlineImage")
                || map.values().any(contains_inline_image)
        }
        _ => false,
    }
}

fn adoc_text_element_to_s(value: &Value) -> String {
    if model_of(value) != Some("TextElement") {
        return match value {
            Value::String(s) => s.clone(),
            _ => String::new(),
        };
    }
    let content = field_or_null(value, "content");
    match content {
        Value::String(s) => s,
        Value::Array(items) => items.iter().map(adoc_element_to_s).collect(),
        Value::Null => String::new(),
        Value::Object(_) => adoc_model_to_adoc(&content),
        other => value_to_s(Some(&other)),
    }
}

fn adoc_element_to_s(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Array(items) => items.iter().map(adoc_element_to_s).collect(),
        Value::Object(_) => match model_of(value) {
            Some("TextElement") => adoc_text_element_to_s(value),
            Some(_) => adoc_model_to_adoc(value),
            None => String::new(),
        },
        other => value_to_s(Some(other)),
    }
}

fn adoc_serialize_content(value: &Value) -> String {
    match value {
        Value::Array(items) => items.iter().map(adoc_serialize_content).collect(),
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Object(_) => adoc_model_to_adoc(value),
        other => value_to_s(Some(other)),
    }
}

fn adoc_text_element_to_adoc(value: &Value) -> String {
    let id_prefix = match get(value, "id") {
        Some(Value::String(s)) => format!("[[{s}]] "),
        Some(Value::Null) | None => String::new(),
        Some(other) => format!("[[{}]] ", value_to_s(Some(other))),
    };
    let content_val = field_or_null(value, "content");
    let content = adoc_serialize_content(&content_val);
    let plain = match &content_val {
        Value::String(_) => true,
        Value::Array(items) => items.iter().all(|x| x.is_string()),
        _ => false,
    };
    let content = if plain {
        escape_text_delimiters(&content)
    } else {
        content
    };
    let line_break = match get(value, "line_break") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => value_to_s(Some(other)),
    };
    format!("{id_prefix}{content}{line_break}")
}

#[allow(clippy::too_many_arguments)]
fn adoc_wrap_to_adoc(
    value: &Value,
    open: &str,
    close: &str,
    escape: Option<char>,
    unconstrained: Option<&str>,
    field: &str,
    has_unconstrained_attr: bool,
    default_unconstrained: bool,
) -> String {
    let content = adoc_serialize_content(&field_or_null(value, field));
    let content = match escape {
        Some(ch) => escape_characters(&content, ch),
        None => content,
    };
    if content.is_empty() {
        return String::new();
    }
    let doubled = match unconstrained {
        Some(_) if has_unconstrained_attr => match get(value, "unconstrained") {
            Some(Value::Null) => false,
            Some(v) => truthy(Some(v)),
            None => default_unconstrained,
        },
        _ => false,
    };
    if let (true, Some(un)) = (doubled, unconstrained) {
        format!("{un}{content}{un}")
    } else {
        format!("{open}{content}{close}")
    }
}

fn adoc_span_to_adoc(value: &Value) -> String {
    let unconstrained = truthy(get(value, "unconstrained"));
    let text = value_to_s(get(value, "text"));
    if let Some(attrs) = get(value, "attributes") {
        if !attrs.is_null() {
            let attr_string = attribute_list_to_adoc(attrs, true);
            if unconstrained {
                return format!("{attr_string}##{text}##");
            }
            return format!("{attr_string}#{text}#");
        }
    }
    if let Some(role) = opt_string_field(value, "role") {
        if unconstrained {
            return format!("[.{role}]##{text}##");
        }
        return format!("[.{role}]#{text}#");
    }
    text
}

fn adoc_cross_reference_to_adoc(value: &Value) -> String {
    let href = value_to_s(get(value, "href"));
    if let Some(Value::Array(args)) = get(value, "args") {
        if !args.is_empty() {
            let rendered: Vec<String> = args
                .iter()
                .map(|a| value_to_s(Some(a)))
                .filter(|s| !s.is_empty())
                .collect();
            if rendered.is_empty() {
                return format!("<<{href}>>");
            }
            return format!("<<{href},{}>>", rendered.join(","));
        }
    }
    format!("<<{href}>>")
}

fn adoc_link_to_adoc(value: &Value) -> String {
    let path = opt_string_field(value, "path").unwrap_or_default();
    let mut link = path.clone();
    // URI::DEFAULT_PARSER.make_regexp: scheme-prefixed absolute URIs.
    let has_scheme = {
        let mut chars = path.chars();
        match chars.next() {
            Some(c) if c.is_ascii_alphabetic() => {
                path[1..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                    .count()
                    > 0
                    && path.contains(':')
            }
            _ => false,
        }
    };
    if !has_scheme {
        link = format!("link:{link}");
    }
    let name = opt_string_field(value, "name");
    let title = opt_string_field(value, "title");
    let name_empty = name.as_deref().map(|s| s.is_empty()).unwrap_or(true);
    let title_empty = title.as_deref().map(|s| s.is_empty()).unwrap_or(true);
    let right_constrain = truthy(get(value, "right_constrain"));
    let valid_empty_name_link = link.starts_with("http://") || link.starts_with("https://");
    if name_empty && !title_empty {
        link.push_str(&format!("[{}]", title.unwrap_or_default()));
    } else if !name_empty {
        link.push_str(&format!("[{}]", name.unwrap_or_default()));
    } else if valid_empty_name_link && !right_constrain {
        // bare URL
    } else {
        link.push_str("[]");
    }
    link
}

fn adoc_footnote_to_adoc(value: &Value) -> String {
    let text = value_to_s(get(value, "text"));
    match opt_string_field(value, "id") {
        Some(id) => format!("footnote:{id}[{text}]"),
        None => format!("footnote:[{text}]"),
    }
}

fn adoc_model_to_adoc(value: &Value) -> String {
    let m = model_of(value).unwrap_or("");
    match m {
        "TextElement" => adoc_text_element_to_adoc(value),
        "Inline::Bold" => adoc_wrap_to_adoc(
            value,
            "*",
            "*",
            Some('*'),
            Some("**"),
            "content",
            true,
            true,
        ),
        "Inline::Italic" => adoc_wrap_to_adoc(
            value,
            "_",
            "_",
            Some('_'),
            Some("__"),
            "content",
            true,
            true,
        ),
        "Inline::Monospace" => adoc_wrap_to_adoc(
            value,
            "`",
            "`",
            Some('`'),
            Some("``"),
            "content",
            true,
            true,
        ),
        "Inline::Highlight" => adoc_wrap_to_adoc(
            value,
            "#",
            "#",
            Some('#'),
            Some("##"),
            "content",
            true,
            false,
        ),
        "Inline::Subscript" => adoc_wrap_to_adoc(
            value,
            "~",
            "~",
            Some('~'),
            Some("~~"),
            "content",
            true,
            false,
        ),
        "Inline::Superscript" => {
            adoc_wrap_to_adoc(value, "^", "^", None, None, "content", false, false)
        }
        "Inline::Underline" => {
            let content = adoc_serialize_content(&field_or_null(value, "text"));
            if content.is_empty() {
                String::new()
            } else {
                format!("[.underline]#{content}#")
            }
        }
        "Inline::Stem" => {
            let content = adoc_serialize_content(&field_or_null(value, "content"));
            let stem_type = match get(value, "type") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Null) | None => "stem".to_string(),
                Some(other) => value_to_s(Some(other)),
            };
            format!("{stem_type}:[{content}]")
        }
        "Inline::AttributeReference" => {
            format!("{{{}}}", value_to_s(get(value, "name")))
        }
        "Inline::HardLineBreak" => " +\n".to_string(),
        "Inline::Span" => adoc_span_to_adoc(value),
        "Inline::CrossReference" => adoc_cross_reference_to_adoc(value),
        "Inline::Citation" => crate::citation::format_from_model(value),
        "Inline::Link" => adoc_link_to_adoc(value),
        "Inline::Footnote" => adoc_footnote_to_adoc(value),
        _ => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Include options + raw options
// ---------------------------------------------------------------------------

fn serialize_named_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| value_to_s(Some(v)))
            .collect::<Vec<_>>()
            .join(";"),
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => value_to_s(Some(other)),
    }
}

fn extract_options_hash(attrs_val: Option<&Value>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(attrs) = attrs_val else {
        return out;
    };
    if attrs.is_null() || model_of(attrs) != Some("AttributeList") {
        return out;
    }
    if let Some(Value::Array(named)) = get(attrs, "named") {
        for entry in named {
            let name = value_to_s(get(entry, "name"));
            let value = serialize_named_value(get(entry, "value"));
            out.insert(name, value);
        }
    }
    out
}

fn parse_tags(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else {
        return vec![];
    };
    let trimmed = ruby_strip(raw);
    if trimmed.is_empty() || trimmed == "*" || trimmed == "**" {
        return vec![];
    }
    trimmed
        .split(';')
        .map(ruby_strip)
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_level_offset_value(raw: Option<&str>) -> Option<Value> {
    let raw = raw?;
    let trimmed = ruby_strip(raw);
    if trimmed.is_empty() {
        return None;
    }
    let (sign, digits) = if let Some(rest) = trimmed.strip_prefix('+') {
        ("+", rest)
    } else if let Some(rest) = trimmed.strip_prefix('-') {
        ("-", rest)
    } else {
        ("", trimmed.as_str())
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let magnitude: i64 = digits.parse().ok()?;
    let delta = if sign == "-" { -magnitude } else { magnitude };
    let mode = if sign.is_empty() {
        "absolute"
    } else {
        "relative"
    };
    Some(core(
        "IncludeLevelOffset",
        vec![("mode", sv(mode)), ("delta", Value::Number(delta.into()))],
    ))
}

fn parse_ruby_integer(raw: Option<&str>) -> Option<i64> {
    let raw = raw?;
    let trimmed = ruby_strip(raw);
    if trimmed.is_empty() {
        return None;
    }
    let mut rest = trimmed.as_str();
    let mut sign = 1i64;
    if let Some(c) = rest.chars().next() {
        if c == '+' || c == '-' {
            if c == '-' {
                sign = -1;
            }
            rest = &rest[1..];
        }
    }
    let mut digits = String::new();
    let mut prev_digit = false;
    for c in rest.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
            prev_digit = true;
        } else if c == '_' && prev_digit {
            prev_digit = false;
        } else {
            return None;
        }
    }
    if digits.is_empty() || !prev_digit {
        return None;
    }
    digits.parse::<i64>().ok().map(|n| n * sign)
}

fn build_include_options(attrs_val: Option<&Value>) -> Value {
    let raw_hash = extract_options_hash(attrs_val);
    let mut cleaned: HashMap<String, String> = HashMap::new();
    for (k, v) in raw_hash {
        cleaned.insert(ruby_strip(&k), ruby_strip(&v));
    }
    let tags_raw = cleaned.get("tags").map(String::as_str);
    let tags = parse_tags(tags_raw);
    let tags_wildcard = tags_raw.map(|s| ruby_strip(s) == "*").unwrap_or(false);
    let tags_inverted = tags_raw.map(|s| ruby_strip(s) == "**").unwrap_or(false);
    let lines_spec = cleaned.get("lines").cloned();
    let leveloffset = parse_level_offset_value(cleaned.get("leveloffset").map(String::as_str));
    let indent = parse_ruby_integer(cleaned.get("indent").map(String::as_str));
    let file_encoding = cleaned.get("encoding").cloned();

    core(
        "IncludeOptions",
        vec![
            (
                "tags",
                Value::Array(tags.into_iter().map(Value::String).collect()),
            ),
            ("tags_wildcard", Value::Bool(tags_wildcard)),
            ("tags_inverted", Value::Bool(tags_inverted)),
            ("lines_spec", sopt(lines_spec)),
            ("leveloffset", leveloffset.unwrap_or(Value::Null)),
            ("indent", nopt(indent)),
            ("file_encoding", sopt(file_encoding)),
        ],
    )
}

fn attribute_list_to_adoc(attrs: &Value, show_empty: bool) -> String {
    let positional: Vec<Value> = get(attrs, "positional")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rejected_positional: Vec<Value> = get(attrs, "rejected_positional")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let named: Vec<Value> = get(attrs, "named")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let rejected_named: Vec<Value> = get(attrs, "rejected_named")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut parts: Vec<String> = Vec::new();
    for (idx, entry) in positional.iter().enumerate() {
        let rejected = rejected_positional
            .iter()
            .any(|r| get(r, "position").and_then(Value::as_i64) == Some(idx as i64));
        if rejected {
            continue;
        }
        let rendered = match get(entry, "value") {
            Some(Value::String(s)) => {
                if s.is_empty() {
                    "\"\"".to_string()
                } else {
                    s.clone()
                }
            }
            Some(Value::Null) | None => "\"\"".to_string(),
            Some(other) => {
                let s = value_to_s(Some(other));
                if s.is_empty() {
                    "\"\"".to_string()
                } else {
                    s
                }
            }
        };
        parts.push(rendered);
    }
    for entry in &named {
        let name_opt = get(entry, "name").and_then(Value::as_str);
        let rejected = rejected_named
            .iter()
            .any(|r| get(r, "name").and_then(Value::as_str) == name_opt);
        if rejected {
            continue;
        }
        let name = value_to_s(get(entry, "name"));
        let values: Vec<Value> = match get(entry, "value") {
            Some(Value::Array(items)) => items.clone(),
            Some(Value::Null) | None => vec![],
            Some(other) => vec![other.clone()],
        };
        if values.len() == 1 {
            parts.push(format!("{}={}", name, value_to_s(values.first())));
        } else {
            let joined = values
                .iter()
                .map(|v| value_to_s(Some(v)))
                .collect::<Vec<_>>()
                .join(" ");
            parts.push(format!("{}=\"{}\"", name, joined));
        }
    }
    let adoc = parts.join(",");
    if adoc.is_empty() {
        if show_empty {
            "[]".to_string()
        } else {
            String::new()
        }
    } else {
        format!("[{adoc}]")
    }
}

fn extract_raw_options(attrs_val: Option<&Value>) -> String {
    let Some(attrs) = attrs_val else {
        return String::new();
    };
    if attrs.is_null() || model_of(attrs) != Some("AttributeList") {
        return String::new();
    }
    let adoc = attribute_list_to_adoc(attrs, false);
    let mut s = adoc.as_str();
    if let Some(rest) = s.strip_prefix('[') {
        s = rest;
    }
    let mut out = s.to_string();
    if out.ends_with(']') {
        out.pop();
    }
    out
}

// ---------------------------------------------------------------------------
// Reference addresses / edges (port of Reference::Address and Edge)
// ---------------------------------------------------------------------------

static URL_RE: OnceLock<Regex> = OnceLock::new();
static DOI_RE: OnceLock<Regex> = OnceLock::new();
static ISBN_RE: OnceLock<Regex> = OnceLock::new();
static SCOPED_RE: OnceLock<Regex> = OnceLock::new();
static DOC_ID_RE: OnceLock<Regex> = OnceLock::new();
static ANCHOR_RE: OnceLock<Regex> = OnceLock::new();
static PATH_LOOSE_RE: OnceLock<Regex> = OnceLock::new();

fn url_re() -> &'static Regex {
    URL_RE.get_or_init(|| Regex::new(r"(?i)\A([a-z][a-z0-9+\-.]*)://([^#]+)(?:#(.*))?\z").unwrap())
}
fn doi_re() -> &'static Regex {
    DOI_RE.get_or_init(|| Regex::new(r"\A(10\.\d{4,}/[^\s#]+)(?:#(.*))?\z").unwrap())
}
fn isbn_re() -> &'static Regex {
    ISBN_RE.get_or_init(|| Regex::new(r"(?i)\A(?:ISBN\s+)?(\d[\d\-Xx]{8,16})\z").unwrap())
}
fn scoped_re() -> &'static Regex {
    SCOPED_RE.get_or_init(|| Regex::new(r"\A([A-Z][A-Z0-9_\-]*):([\d:]+)(?:#(.*))?\z").unwrap())
}
fn doc_id_re() -> &'static Regex {
    DOC_ID_RE.get_or_init(|| Regex::new(r"\A[A-Z][A-Z0-9_\-]*\z").unwrap())
}
fn anchor_re() -> &'static Regex {
    ANCHOR_RE.get_or_init(|| Regex::new(r"\A[A-Za-z0-9_.\-]+\z").unwrap())
}
fn path_loose_re() -> &'static Regex {
    PATH_LOOSE_RE.get_or_init(|| Regex::new(r"\A([^#]+)(?:#(.*))?\z").unwrap())
}

#[derive(Clone, Copy)]
enum SchemeHint {
    Url,
    Path,
    Anchor,
}

struct Address {
    scheme: &'static str,
    target: String,
    fragment: Option<String>,
    scope: Option<String>,
}

fn url_matches(raw: &str) -> bool {
    !raw.is_empty() && url_re().is_match(raw)
}

fn path_matches(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    if raw.contains('/') {
        return true;
    }
    let id_part = raw.split('#').next().unwrap_or("");
    doc_id_re().is_match(id_part) && id_part.chars().any(|c| c.is_ascii_digit())
}

fn anchor_matches(raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    if raw == "#" {
        return false;
    }
    if raw.starts_with('#') {
        return true;
    }
    anchor_re().is_match(raw)
}

fn parse_address(raw: &str, hint: Option<SchemeHint>) -> Option<Address> {
    match hint {
        None => {
            if url_matches(raw) {
                parse_address_url(raw)
            } else if !raw.is_empty() && doi_re().is_match(raw) {
                parse_address_doi(raw)
            } else if !raw.is_empty() && isbn_re().is_match(raw) {
                parse_address_isbn(raw)
            } else if !raw.is_empty() && scoped_re().is_match(raw) {
                parse_address_scoped(raw)
            } else if path_matches(raw) {
                parse_address_path(raw)
            } else if anchor_matches(raw) {
                Some(parse_address_anchor(raw))
            } else {
                None
            }
        }
        Some(SchemeHint::Url) => parse_address_url(raw),
        Some(SchemeHint::Path) => parse_address_path(raw),
        Some(SchemeHint::Anchor) => Some(parse_address_anchor(raw)),
    }
}

fn parse_address_url(raw: &str) -> Option<Address> {
    let caps = url_re().captures(raw)?;
    let scheme_part = caps.get(1)?.as_str();
    let rest = caps.get(2)?.as_str();
    Some(Address {
        scheme: "url",
        target: format!("{scheme_part}://{rest}"),
        fragment: caps.get(3).map(|m| m.as_str().to_string()),
        scope: None,
    })
}

fn parse_address_doi(raw: &str) -> Option<Address> {
    let caps = doi_re().captures(raw)?;
    Some(Address {
        scheme: "doi",
        target: caps.get(1)?.as_str().to_string(),
        fragment: caps.get(2).map(|m| m.as_str().to_string()),
        scope: None,
    })
}

fn parse_address_isbn(raw: &str) -> Option<Address> {
    let caps = isbn_re().captures(raw)?;
    Some(Address {
        scheme: "isbn",
        target: caps.get(1)?.as_str().to_string(),
        fragment: None,
        scope: None,
    })
}

fn parse_address_scoped(raw: &str) -> Option<Address> {
    let caps = scoped_re().captures(raw)?;
    Some(Address {
        scheme: "scoped_path",
        target: caps.get(2)?.as_str().to_string(),
        fragment: caps.get(3).map(|m| m.as_str().to_string()),
        scope: Some(caps.get(1)?.as_str().to_string()),
    })
}

fn parse_address_path(raw: &str) -> Option<Address> {
    let caps = path_loose_re().captures(raw)?;
    let fragment = caps
        .get(2)
        .map(|m| m.as_str().to_string())
        .filter(|f| !f.is_empty());
    Some(Address {
        scheme: "path",
        target: caps.get(1)?.as_str().to_string(),
        fragment,
        scope: None,
    })
}

fn parse_address_anchor(raw: &str) -> Address {
    let target = raw.strip_prefix('#').unwrap_or(raw).to_string();
    Address {
        scheme: "anchor",
        target,
        fragment: None,
        scope: None,
    }
}

struct ParsedXrefArgs {
    display: Option<String>,
    named: Vec<(String, String)>,
}

fn parse_xref_args(args: &Value) -> ParsedXrefArgs {
    let mut pieces: Vec<String> = Vec::new();
    match args {
        Value::Array(items) => {
            for item in items {
                if item.is_null() {
                    continue;
                }
                let text = value_to_s(Some(item));
                pieces.extend(text.split(',').map(str::to_string));
            }
        }
        Value::String(text) => {
            pieces.extend(text.split(',').map(str::to_string));
        }
        _ => {}
    }
    let mut display_parts: Vec<String> = Vec::new();
    let mut named: Vec<(String, String)> = Vec::new();
    for piece in pieces {
        let trimmed = piece.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(named_arg) = parse_xref_named_arg(trimmed) {
            named.push(named_arg);
        } else {
            display_parts.push(piece);
        }
    }
    let display = if display_parts.is_empty() {
        None
    } else {
        Some(display_parts.join(","))
    };
    ParsedXrefArgs { display, named }
}

// A reference locator argument: `key=value` with a word key. Anything
// else is display text.
fn parse_xref_named_arg(piece: &str) -> Option<(String, String)> {
    let (key, value) = piece.split_once('=')?;
    let key = key.trim();
    let mut chars = key.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    Some((key.to_string(), strip_matching_quotes(value.trim())))
}

fn unescape_asciidoc(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            let rest: String = chars[i + 1..].iter().take(8).collect();
            let is_url = rest.starts_with("http://")
                || rest.starts_with("https://")
                || rest.starts_with("ftp://")
                || rest.starts_with("mailto:")
                || rest.starts_with("link:");
            if is_url || next.is_ascii_punctuation() {
                i += 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        let decoded = if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = entity.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some('\u{a0}'),
                "ndash" => Some('\u{2013}'),
                "mdash" => Some('\u{2014}'),
                "lsquo" => Some('\u{2018}'),
                "rsquo" => Some('\u{2019}'),
                "ldquo" => Some('\u{201c}'),
                "rdquo" => Some('\u{201d}'),
                "hellip" => Some('\u{2026}'),
                "laquo" => Some('\u{ab}'),
                "raquo" => Some('\u{bb}'),
                "times" => Some('\u{d7}'),
                "divide" => Some('\u{f7}'),
                "deg" => Some('\u{b0}'),
                "plusmn" => Some('\u{b1}'),
                "micro" => Some('\u{b5}'),
                "middot" => Some('\u{b7}'),
                "bull" => Some('\u{2022}'),
                "copy" => Some('\u{a9}'),
                "reg" => Some('\u{ae}'),
                "sect" => Some('\u{a7}'),
                "para" => Some('\u{b6}'),
                _ => None,
            }
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn strip_index_wrappers(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.starts_with("(((") && trimmed.ends_with(")))") && trimmed.len() >= 6 {
        trimmed[3..trimmed.len() - 3].trim().to_string()
    } else if trimmed.starts_with("((") && trimmed.ends_with("))") && trimmed.len() >= 4 {
        trimmed[2..trimmed.len() - 2].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn strip_matching_quotes(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

fn xref_hint(raw: &str) -> SchemeHint {
    if url_matches(raw) {
        SchemeHint::Url
    } else if raw.contains('#') && !raw.starts_with('#') {
        SchemeHint::Path
    } else {
        SchemeHint::Anchor
    }
}

fn path_or_url_hint(raw: &str) -> SchemeHint {
    if url_matches(raw) {
        SchemeHint::Url
    } else {
        SchemeHint::Path
    }
}

fn address_to_value(address: &Address) -> Value {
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

fn navigation_options() -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), sv("NavigationOptions"));
    Value::Object(map)
}

fn citation_options() -> Value {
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

fn footnote_ref_options(footnote_id: Option<&str>) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), sv("FootnoteRefOptions"));
    if let Some(id) = footnote_id {
        if !id.is_empty() {
            map.insert("footnote_id".to_string(), sv(id));
        }
    }
    Value::Object(map)
}

fn edge_include_options(include_options: &Value) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), sv("IncludeOptions"));
    map.insert("include_options".to_string(), include_options.clone());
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

fn derive_citation_edges(
    keys: &[String],
    locator: Option<&str>,
    id: Option<&str>,
) -> Vec<Value> {
    let Some(key) = keys.first() else {
        return vec![];
    };
    if key.is_empty() {
        return vec![];
    }
    let Some(mut address) = parse_address(key, Some(SchemeHint::Anchor)) else {
        return vec![];
    };
    if let Some(locator) = locator {
        if !locator.is_empty() {
            address.fragment = Some(locator.to_string());
        }
    }
    vec![build_edge(
        "citation",
        address_to_value(&address),
        id,
        Some(key.as_str()),
        citation_options(),
    )]
}

fn has_named_footnote(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(has_named_footnote),
        Value::Object(map) => {
            if map.get("model").and_then(Value::as_str) == Some("Inline::Footnote")
                && map
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty())
            {
                return true;
            }
            map.values().any(has_named_footnote)
        }
        _ => false,
    }
}

// A named footnote reference (`footnote:name[]`) repeats the text of the
// named footnote definition it refers to, as Asciidoctor does: the first
// occurrence of `name` defines the text, later occurrences copy it (a later
// occurrence that writes its own text is treated as a reference too —
// Asciidoctor ignores content for an already-defined name). Anonymous
// footnotes are untouched.
fn resolve_named_footnote_texts(value: &mut Value) {
    let mut definitions: HashMap<String, String> = HashMap::new();
    resolve_named_footnote_texts_walk(value, &mut definitions);
}

fn resolve_named_footnote_texts_walk(
    value: &mut Value,
    definitions: &mut HashMap<String, String>,
) {
    match value {
        Value::Array(items) => {
            for item in items {
                resolve_named_footnote_texts_walk(item, definitions);
            }
        }
        Value::Object(map) => {
            if map.get("model").and_then(Value::as_str) == Some("Inline::Footnote") {
                let id = map
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_string);
                if let Some(id) = id {
                    let text = map
                        .get("text")
                        .map(|t| value_to_s(Some(t)))
                        .unwrap_or_default();
                    if let Some(definition) = definitions.get(&id) {
                        map.insert("text".to_string(), sv(definition));
                    } else if !text.is_empty() {
                        definitions.insert(id, text);
                    }
                }
            }
            for item in map.values_mut() {
                resolve_named_footnote_texts_walk(item, definitions);
            }
        }
        _ => {}
    }
}

pub(crate) fn footnote_edges(target: Option<&str>, id: Option<&str>) -> Vec<Value> {
    let anchor = match target {
        Some(t) if !t.is_empty() => Some(t),
        _ => match id {
            Some(i) if !i.is_empty() => Some(i),
            _ => None,
        },
    };
    let Some(anchor) = anchor else {
        return vec![];
    };
    let Some(address) = parse_address(anchor, Some(SchemeHint::Anchor)) else {
        return vec![];
    };
    vec![build_edge(
        "footnote_ref",
        address_to_value(&address),
        id,
        None,
        footnote_ref_options(id),
    )]
}

fn set_edges(value: &mut Value, edges: Vec<Value>) {
    if let Some(map) = value.as_object_mut() {
        map.insert("edges".to_string(), Value::Array(edges));
    }
}

// ---------------------------------------------------------------------------
// Frontmatter YAML -> FrontmatterBlock
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
enum YamlNode {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(String),
    Seq(Vec<YamlNode>),
    Map(Vec<(String, YamlNode)>),
    Tagged(Box<YamlNode>),
}

#[cfg(not(target_arch = "wasm32"))]
fn yaml_key_to_string(key: yeptris::Value) -> String {
    use yeptris::Value as Y;
    match key {
        Y::String(s) => s,
        Y::Bool(b) => b.to_string(),
        Y::Number(n) => match n {
            yeptris::Number::I64(v) => v.to_string(),
            yeptris::Number::U64(v) => v.to_string(),
            yeptris::Number::F64(v) => v.to_string(),
        },
        Y::Null => String::new(),
        Y::Tagged(t) => yaml_key_to_string(t.value),
        other => yaml_node_scalar_string(&yaml_node_from_yeptris(other)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn yaml_node_from_yeptris(value: yeptris::Value) -> YamlNode {
    use yeptris::Value as Y;
    match value {
        Y::Null => YamlNode::Null,
        Y::Bool(b) => YamlNode::Bool(b),
        Y::Number(n) => match n {
            yeptris::Number::I64(v) => YamlNode::Int(v),
            yeptris::Number::U64(v) => YamlNode::UInt(v),
            yeptris::Number::F64(v) => YamlNode::Float(v),
        },
        Y::String(s) => YamlNode::Str(s),
        Y::Sequence(items) => {
            YamlNode::Seq(items.into_iter().map(yaml_node_from_yeptris).collect())
        }
        Y::Mapping(mapping) => YamlNode::Map(
            mapping
                .0
                .into_iter()
                .map(|(k, v)| (yaml_key_to_string(k), yaml_node_from_yeptris(v)))
                .collect(),
        ),
        Y::Tagged(tagged) => YamlNode::Tagged(Box::new(yaml_node_from_yeptris(tagged.value))),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn yaml_node_scalar_string(node: &YamlNode) -> String {
    match node {
        YamlNode::Null => String::new(),
        YamlNode::Bool(b) => b.to_string(),
        YamlNode::Int(v) => v.to_string(),
        YamlNode::UInt(v) => v.to_string(),
        YamlNode::Float(v) => v.to_string(),
        YamlNode::Str(s) => s.clone(),
        YamlNode::Tagged(inner) => yaml_node_scalar_string(inner),
        _ => String::new(),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn yaml_node_to_string(node: &YamlNode) -> Option<String> {
    match node {
        YamlNode::Null => None,
        other => Some(yaml_node_scalar_string(other)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
static DATE_RE: OnceLock<Regex> = OnceLock::new();
#[cfg(not(target_arch = "wasm32"))]
static TIME_RE: OnceLock<Regex> = OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
fn unquoted_in_yaml(text: &str, value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    let mut idx = 0usize;
    while let Some(pos) = text[idx..].find(value) {
        let abs = idx + pos;
        let before = text[..abs].chars().next_back();
        let after = text[abs + value.len()..].chars().next();
        let before_ok = match before {
            None => true,
            Some(c) => c.is_whitespace() || c == ':' || c == '[' || c == ',' || c == '{',
        };
        let after_ok = match after {
            None => true,
            Some(c) => c.is_whitespace() || c == ',' || c == ']' || c == '}' || c == '#',
        };
        if before_ok && after_ok {
            return true;
        }
        idx = abs + value.len().max(1);
    }
    false
}

#[cfg(not(target_arch = "wasm32"))]
fn detect_temporal(value: &str, yaml_text: &str) -> Option<(&'static str, String)> {
    if !unquoted_in_yaml(yaml_text, value) {
        return None;
    }
    let date_re = DATE_RE.get_or_init(|| Regex::new(r"\A\d{4}-\d{2}-\d{2}\z").unwrap());
    if date_re.is_match(value) {
        return Some(("date", value.to_string()));
    }
    let time_re = TIME_RE.get_or_init(|| {
        Regex::new(
            r"\A(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(?:\s*([+-])(\d{2}):?(\d{2}))?\z",
        )
        .unwrap()
    });
    let caps = time_re.captures(value)?;
    let out = format!(
        "{}-{}-{}T{}:{}:{}",
        caps.get(1)?.as_str(),
        caps.get(2)?.as_str(),
        caps.get(3)?.as_str(),
        caps.get(4)?.as_str(),
        caps.get(5)?.as_str(),
        caps.get(6)?.as_str()
    );
    let offset = match (caps.get(7), caps.get(8), caps.get(9)) {
        (Some(sign), Some(hh), Some(mm)) => {
            format!("{}{}:{}", sign.as_str(), hh.as_str(), mm.as_str())
        }
        _ => String::new(),
    };
    Some(("time", format!("{out}{offset}")))
}

#[cfg(not(target_arch = "wasm32"))]
fn yaml_node_to_fm_value(node: &YamlNode, yaml_text: &str) -> Value {
    match node {
        YamlNode::Null => core("FrontmatterValue", vec![("value_type", sv("nil"))]),
        YamlNode::Bool(b) => core(
            "FrontmatterValue",
            vec![
                ("value_type", sv("boolean")),
                ("boolean_value", Value::Bool(*b)),
            ],
        ),
        YamlNode::Int(n) => core(
            "FrontmatterValue",
            vec![
                ("value_type", sv("integer")),
                ("integer_value", Value::Number((*n).into())),
            ],
        ),
        YamlNode::UInt(n) => core(
            "FrontmatterValue",
            vec![
                ("value_type", sv("integer")),
                ("integer_value", Value::Number((*n).into())),
            ],
        ),
        YamlNode::Float(f) => match serde_json::Number::from_f64(*f) {
            Some(number) => core(
                "FrontmatterValue",
                vec![
                    ("value_type", sv("float")),
                    ("float_value", Value::Number(number)),
                ],
            ),
            None => core("FrontmatterValue", vec![("value_type", sv("nil"))]),
        },
        YamlNode::Str(s) => {
            if let Some((kind, rendered)) = detect_temporal(s, yaml_text) {
                if kind == "date" {
                    core(
                        "FrontmatterValue",
                        vec![("value_type", sv("date")), ("date_value", sv(&rendered))],
                    )
                } else {
                    core(
                        "FrontmatterValue",
                        vec![("value_type", sv("time")), ("time_value", sv(&rendered))],
                    )
                }
            } else {
                core(
                    "FrontmatterValue",
                    vec![("value_type", sv("string")), ("string_value", sv(s))],
                )
            }
        }
        YamlNode::Seq(items) => {
            let mapped: Vec<Value> = items
                .iter()
                .map(|item| yaml_node_to_fm_value(item, yaml_text))
                .collect();
            core(
                "FrontmatterValue",
                vec![("value_type", sv("array")), ("items", Value::Array(mapped))],
            )
        }
        YamlNode::Map(entries) => {
            let mapped: Vec<Value> = entries
                .iter()
                .map(|(key, value)| {
                    core(
                        "FrontmatterEntry",
                        vec![
                            ("key", sv(key)),
                            ("value", yaml_node_to_fm_value(value, yaml_text)),
                        ],
                    )
                })
                .collect();
            core(
                "FrontmatterValue",
                vec![("value_type", sv("map")), ("entries", Value::Array(mapped))],
            )
        }
        YamlNode::Tagged(inner) => yaml_node_to_fm_value(inner, yaml_text),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn frontmatter_block_native(text: &str) -> Result<Value, String> {
    let documents = match yeptris::parse_stream(text.as_bytes()) {
        Ok(docs) => docs,
        Err(_) => return Ok(core("FrontmatterBlock", vec![])),
    };
    if documents.is_empty() {
        return Ok(core("FrontmatterBlock", vec![]));
    }
    let mut node = yaml_node_from_yeptris(documents.into_iter().next().unwrap());
    while let YamlNode::Tagged(inner) = node {
        node = *inner;
    }
    let YamlNode::Map(entries) = node else {
        return Ok(core("FrontmatterBlock", vec![]));
    };
    let mut schema: Option<String> = None;
    let mut fm_entries: Vec<Value> = Vec::new();
    for (key, value) in entries {
        if key == "$schema" {
            schema = yaml_node_to_string(&value);
            continue;
        }
        fm_entries.push(core(
            "FrontmatterEntry",
            vec![
                ("key", sv(&key)),
                ("value", yaml_node_to_fm_value(&value, text)),
            ],
        ));
    }
    Ok(core(
        "FrontmatterBlock",
        vec![
            ("schema", sopt(schema)),
            ("entries", Value::Array(fm_entries)),
        ],
    ))
}

fn is_admonition_style(style: &str) -> bool {
    matches!(
        style.to_lowercase().as_str(),
        "note" | "tip" | "warning" | "caution" | "important" | "editor" | "todo" | "admonition"
    )
}

fn is_adoc_block_level_child(line: &Value) -> bool {
    model_of(line).map(is_adoc_block_level).unwrap_or(false)
}

fn extract_source_line(items: &[Value]) -> Option<Value> {
    for item in items {
        if model_of(item).is_some() {
            if let Some(line) = get(item, "source_line") {
                if !line.is_null() {
                    return Some(line.clone());
                }
            }
        }
    }
    None
}

/// The source delimiter run of a delimited block model (`delimiter` when
/// present, else `delimiter_char` repeated `delimiter_len` times). Carried
/// into the CoreModel `delimiter_type` so a nested delimited block re-emits
/// its own fence length (ceradoc/ceradoc-rs#79).
fn block_delimiter_type(block: &Value) -> Option<String> {
    if let Some(Value::String(d)) = get(block, "delimiter") {
        if !d.is_empty() {
            return Some(d.clone());
        }
    }
    let ch = match get(block, "delimiter_char") {
        Some(Value::String(s)) => s.chars().next(),
        _ => None,
    }?;
    let len = match get(block, "delimiter_len") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    if len <= 0 {
        return None;
    }
    Some(ch.to_string().repeat(len as usize))
}

fn asciidoc_delimiter_to_semantic(delimiter: &str) -> &'static str {
    if delimiter.chars().count() < 4 {
        return "open";
    }
    match delimiter.chars().next() {
        Some('-') => "source_code",
        Some('=') => "example",
        Some('_') => "quote",
        Some('*') => "sidebar",
        Some('.') => "literal",
        Some('+') => "pass",
        _ => "open",
    }
}

fn list_marker_type(model: &str) -> &'static str {
    match model {
        "List::Ordered" => "ordered",
        "List::Definition" => "definition",
        _ => "unordered",
    }
}
