//! Port of the Ruby `Ceradoc::AsciiDoc::Transform::FromCoreModel`
//! pipeline: CoreModel hub JSON -> AsciiDoc format-model wire JSON.

use super::*;
use serde_json::{json, Value};

/// Transform a CoreModel hub JSON value into an AsciiDoc format-model
/// `Document` wire JSON value.
pub fn from_core_model(core: &Value) -> Result<Value, String> {
    let mut prepared = core.clone();
    escape_table_cell_pipes(&mut prepared, false);
    restore_verbatim_language_style(&mut prepared);
    transform_core(&prepared)
}

/// Ruby `Transform::TableCellEscaping` (ceradoc-ruby#628): a literal pipe
/// in a table cell's text is escaped so it does not split the cell when
/// the serialized table is parsed again. The parser consumes the escape,
/// so CoreModel stores the semantic text and serialization restores it.
/// Only string attributes named content/text/title inside a TableCell are
/// escaped; an already escaped pipe is left alone.
fn escape_table_cell_pipes(value: &mut Value, in_cell: bool) {
    match value {
        Value::Array(items) => {
            for item in items {
                escape_table_cell_pipes(item, in_cell);
            }
        }
        Value::Object(map) => {
            let in_cell = in_cell
                || map.get("type").and_then(Value::as_str) == Some("TableCell");
            if in_cell {
                for key in ["content", "text", "title"] {
                    if let Some(Value::String(text)) = map.get(key) {
                        let escaped = escape_pipes(text);
                        if escaped != *text {
                            map.insert(key.to_string(), Value::String(escaped));
                        }
                    }
                }
            }
            for child in map.values_mut() {
                if child.is_array() || child.is_object() {
                    escape_table_cell_pipes(child, in_cell);
                }
            }
        }
        _ => {}
    }
}

fn escape_pipes(text: &str) -> String {
    if !text.contains('|') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if c == '|' && prev != Some('\\') {
            out.push('\\');
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

/// Ruby `Transform::VerbatimLanguageStyle` (ceradoc-ruby#799): a verbatim
/// block whose block header carried a style plus a language arrives with
/// the language repeated as a positional element attribute and the style
/// discarded. Restore the leading style on the copy so the attribute list
/// serializes as `[source,language]`. Copy-on-write at the Ruby layer keeps
/// the caller's tree intact; the clone above gives the same guarantee.
fn restore_verbatim_language_style(value: &mut Value) {
    match value {
        Value::Array(items) => {
            for item in items {
                restore_verbatim_language_style(item);
            }
        }
        Value::Object(map) => {
            let is_verbatim = matches!(
                map.get("type").and_then(Value::as_str),
                Some("PassBlock" | "LiteralBlock")
            );
            if is_verbatim {
                let semantic_missing = match map.get("block_semantic_type") {
                    None | Some(Value::Null) => true,
                    Some(Value::String(s)) => s.is_empty(),
                    _ => false,
                };
                let language = match map.get("language") {
                    Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
                    _ => None,
                };
                if semantic_missing {
                    if let Some(language) = language {
                        let repeated_positional = map
                            .get("element_attributes")
                            .and_then(Value::as_array)
                            .is_some_and(|attrs| {
                                attrs.iter().any(|attr| {
                                    let is_attribute_class = match get(attr, "type") {
                                        Some(Value::String(t)) => t == "ElementAttribute",
                                        None | Some(Value::Null) => true,
                                        _ => false,
                                    };
                                    is_attribute_class
                                        && get(attr, "name").and_then(Value::as_str)
                                            == Some("positional")
                                        && get(attr, "value")
                                            == Some(&Value::String(language.clone()))
                                })
                            });
                        if repeated_positional {
                            map.insert("block_semantic_type".to_string(), sv("source"));
                        }
                    }
                }
            }
            for child in map.values_mut() {
                restore_verbatim_language_style(child);
            }
        }
        _ => {}
    }
}

fn transform_core(v: &Value) -> Result<Value, String> {
    match v {
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.push(transform_core(item)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(_) => match type_of(v) {
            Some(t) => transform_typed(v, t),
            None => Ok(v.clone()),
        },
        other => Ok(other.clone()),
    }
}

fn is_core_inline_type(t: &str) -> bool {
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
            | "RawInlineElement"
    )
}

fn is_core_block_type(t: &str) -> bool {
    matches!(
        t,
        "Block"
            | "ParagraphBlock"
            | "SourceBlock"
            | "ListingBlock"
            | "LiteralBlock"
            | "PassBlock"
            | "StemBlock"
            | "QuoteBlock"
            | "OpenBlock"
            | "ExampleBlock"
            | "SidebarBlock"
            | "VerseBlock"
            | "PartintroBlock"
            | "AbstractBlock"
            | "HorizontalRuleBlock"
            | "ReviewerBlock"
            | "AnnotationBlock"
            | "CommentBlock"
            | "FrontmatterBlock"
    )
}

fn inline_format_type_for_type(t: &str) -> Option<&'static str> {
    match t {
        "BoldElement" => Some("bold"),
        "ItalicElement" => Some("italic"),
        "MonospaceElement" => Some("monospace"),
        "UnderlineElement" => Some("underline"),
        "StrikethroughElement" => Some("strikethrough"),
        "SubscriptElement" => Some("subscript"),
        "SuperscriptElement" => Some("superscript"),
        "HighlightElement" => Some("highlight"),
        "LinkElement" => Some("link"),
        "CrossReferenceElement" => Some("xref"),
        "CitationElement" => Some("citation"),
        "StemElement" => Some("stem"),
        "FootnoteElement" => Some("footnote"),
        "HardLineBreakElement" => Some("hard_line_break"),
        "TextElement" => Some("text"),
        "SpanElement" => Some("span"),
        "TermElement" => Some("term"),
        "LineBreakElement" => Some("line_break"),
        "RawInlineElement" => Some("raw_inline"),
        _ => None,
    }
}

fn resolve_format_type(v: &Value) -> Option<String> {
    let t = type_of(v)?;
    if let Some(ft) = inline_format_type_for_type(t) {
        return Some(ft.to_string());
    }
    match get(v, "format_type") {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn class_semantic_type(t: &str) -> Option<&'static str> {
    match t {
        "ParagraphBlock" => Some("paragraph"),
        "SourceBlock" => Some("source_code"),
        "ListingBlock" => Some("listing"),
        "LiteralBlock" => Some("literal"),
        "PassBlock" => Some("pass"),
        "StemBlock" => Some("stem"),
        "QuoteBlock" => Some("quote"),
        "OpenBlock" => Some("open"),
        "ExampleBlock" => Some("example"),
        "SidebarBlock" => Some("sidebar"),
        "VerseBlock" => Some("verse"),
        "PartintroBlock" => Some("partintro"),
        "AbstractBlock" => Some("abstract"),
        "HorizontalRuleBlock" => Some("horizontal_rule"),
        "ReviewerBlock" => Some("reviewer"),
        "CommentBlock" => Some("comment"),
        "FrontmatterBlock" => Some("frontmatter"),
        _ => None,
    }
}

fn delimiter_to_semantic(delim: &str) -> Option<String> {
    if delim.is_empty() {
        return None;
    }
    match delim {
        "comment" => return Some("comment".to_string()),
        "[verse]" => return Some("verse".to_string()),
        ">" => return Some("quote".to_string()),
        "'''" | "---" | "___" | "***" => return Some("horizontal_rule".to_string()),
        _ => {}
    }
    let ch = delim.chars().next()?;
    let semantic = match ch {
        '-' => "source_code",
        '=' => "example",
        '_' => "quote",
        '*' => "sidebar",
        '.' => "literal",
        '+' => "pass",
        _ => return None,
    };
    Some(semantic.to_string())
}

fn resolve_semantic_type(v: &Value) -> Option<String> {
    let t = type_of(v)?;
    if let Some(sem) = class_semantic_type(t) {
        return Some(sem.to_string());
    }
    if matches!(get(v, "block_semantic_type"), Some(Value::String(_))) {
        if let Some(Value::String(s)) = get(v, "block_semantic_type") {
            return Some(s.clone());
        }
    }
    let delim = match get(v, "delimiter_type") {
        Some(Value::String(s)) => s.clone(),
        _ => return None,
    };
    if delim.is_empty() {
        return None;
    }
    delimiter_to_semantic(&delim)
}

// ---------------------------------------------------------------------------
// CoreModel field helpers
// ---------------------------------------------------------------------------

fn children_of(v: &Value) -> Vec<Value> {
    ruby_array(get(v, "children"))
}

fn content_of(v: &Value) -> Value {
    get(v, "content").cloned().unwrap_or(Value::Null)
}

/// `ChildrenContent#renderable_content`
fn renderable_content(v: &Value) -> Value {
    let children = children_of(v);
    let content = content_of(v);
    if children.is_empty() {
        return content;
    }
    if ruby_truthy(&content) && children.iter().all(|c| type_of(c) == Some("TextContent")) {
        return content;
    }
    Value::Array(children)
}

/// `ChildrenContent#flat_text` plus the `Image` / `LinkElement` overrides.
fn flat_text(v: &Value) -> String {
    let t = type_of(v).unwrap_or("");
    match t {
        "TextContent" => match get(v, "text") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => value_to_s(other),
            None => String::new(),
        },
        "Image" => {
            let alt = get(v, "alt").map(value_to_s).unwrap_or_default();
            let src = get(v, "src").map(value_to_s).unwrap_or_default();
            format!("{}{}", alt, src)
        }
        "LinkElement" => {
            let content = get(v, "content").map(value_to_s).unwrap_or_default();
            let target = get(v, "target").map(value_to_s).unwrap_or_default();
            format!("{}{}", content, target)
        }
        t if is_core_inline_type(t)
            || is_core_block_type(t)
            || t == "TableCell"
            || t == "ListItem" =>
        {
            let rc = renderable_content(v);
            match rc {
                Value::String(s) => s,
                Value::Array(items) => items.iter().map(extract_child_text).collect(),
                Value::Null => String::new(),
                other => value_to_s(&other),
            }
        }
        _ => String::new(),
    }
}

fn extract_child_text(child: &Value) -> String {
    match child {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Object(_) => match type_of(child) {
            Some("TextContent") => match get(child, "text") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => value_to_s(other),
                None => String::new(),
            },
            Some(_) => flat_text(child),
            None => String::new(),
        },
        other => value_to_s(other),
    }
}

fn safe_content_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(safe_content_to_string).collect(),
        Value::Null => String::new(),
        Value::Object(_) => flat_text(v),
        _ => String::new(),
    }
}

fn ruby_level_zero(v: &Value) -> bool {
    match get(v, "level") {
        None | Some(Value::Null) => true,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) == 0,
        Some(Value::String(s)) => {
            let t = s.trim_start();
            let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<i64>().unwrap_or(0) == 0
        }
        _ => false,
    }
}

fn metadata_entries(v: &Value) -> Vec<Value> {
    match get(v, "attributes") {
        Some(Value::Object(_)) => {
            let attrs = get(v, "attributes").unwrap();
            ruby_array(get(attrs, "entries"))
        }
        _ => vec![],
    }
}

fn metadata_value(v: &Value, key: &str) -> Option<Value> {
    let attrs = match get(v, "attributes") {
        Some(Value::Object(_)) => get(v, "attributes").unwrap(),
        _ => return None,
    };
    let entries = ruby_array(get(attrs, "entries"));
    entries
        .iter()
        .find(|e| get(e, "key").and_then(Value::as_str) == Some(key))
        .and_then(|e| get(e, "value"))
        .cloned()
}

// ---------------------------------------------------------------------------
// Element constructors
// ---------------------------------------------------------------------------

fn empty_attribute_list_value() -> Value {
    adoc_model("AttributeList", vec![])
}

fn attribute_list_value(positional: Vec<String>, named: Vec<(String, Vec<Value>)>) -> Value {
    let pos: Vec<Value> = positional
        .into_iter()
        .map(|v| adoc_model("AttributeListAttribute", vec![("value", sv(&v))]))
        .collect();
    let named_vals: Vec<Value> = named
        .into_iter()
        .map(|(name, values)| {
            adoc_model(
                "NamedAttribute",
                vec![("name", sv(&name)), ("value", Value::Array(values))],
            )
        })
        .collect();
    adoc_model(
        "AttributeList",
        vec![
            ("positional", Value::Array(pos)),
            ("named", Value::Array(named_vals)),
        ],
    )
}

fn attribute_list_value_raw(positional: Vec<Value>, named: Vec<Value>) -> Value {
    adoc_model(
        "AttributeList",
        vec![
            ("positional", Value::Array(positional)),
            ("named", Value::Array(named)),
        ],
    )
}

fn create_title(text: Option<&Value>, level: Option<&Value>) -> Result<Value, String> {
    let text = match text {
        None | Some(Value::Null) => return Ok(Value::Null),
        Some(t) => t,
    };
    let level_int = match level {
        Some(Value::Null) | None => json!(1),
        Some(Value::Number(n)) => Value::Number(n.clone()),
        Some(Value::String(s)) => s
            .parse::<i64>()
            .map(|n| json!(n))
            .unwrap_or_else(|_| json!(1)),
        Some(other) => other.clone(),
    };
    Ok(adoc_model(
        "Title",
        vec![("content", text.clone()), ("level_int", level_int)],
    ))
}

// ---------------------------------------------------------------------------
// Document / section
// ---------------------------------------------------------------------------

fn extract_frontmatter(children: &[Value]) -> Result<(Vec<Value>, Option<String>), String> {
    let first = match children.first() {
        Some(c) if type_of(c) == Some("FrontmatterBlock") => c,
        _ => return Ok((children.to_vec(), None)),
    };
    let yaml = core_frontmatter_to_yaml(first)?;
    let remaining = children[1..].to_vec();
    // The block's presence is the information: an empty block (frontmatter
    // whose YAML is not a mapping) still writes its `---` delimiters, so the
    // re-parse yields the same block (ceradoc-ruby#723).
    Ok((remaining, Some(yaml)))
}

fn extract_title_heading(children: Vec<Value>, fallback_title: Value) -> (Vec<Value>, Value) {
    let title_idx = children
        .iter()
        .position(|c| type_of(c) == Some("HeaderElement") && ruby_level_zero(c));
    match title_idx {
        None => (children, fallback_title),
        Some(idx) => {
            let heading = children[idx].clone();
            let title_text = match get(&heading, "title") {
                Some(t) if ruby_truthy(t) => t.clone(),
                _ => fallback_title,
            };
            let mut remaining = children;
            remaining.remove(idx);
            (remaining, title_text)
        }
    }
}

fn build_document_attributes(element: &Value) -> Value {
    let entries = metadata_entries(element);
    if entries.is_empty() {
        return Value::Null;
    }
    let data: Vec<Value> = entries
        .iter()
        .map(|entry| {
            let key = match get(entry, "key") {
                Some(Value::Null) | None => sv(""),
                Some(other) => sv(&value_to_s(other)),
            };
            let value = match get(entry, "value") {
                Some(Value::Null) | None => sv(""),
                Some(other) => sv(&value_to_s(other)),
            };
            adoc_model("Attribute", vec![("key", key), ("value", value)])
        })
        .collect();
    adoc_model("DocumentAttributes", vec![("data", Value::Array(data))])
}

fn section_attribute_list(element: &Value) -> Value {
    let entries = metadata_entries(element);
    let lang = get(element, "lang").filter(|v| !v.is_null()).cloned();
    if entries.is_empty() && lang.is_none() {
        return Value::Null;
    }
    let mut positional: Vec<String> = Vec::new();
    let mut named: Vec<(String, Vec<Value>)> = Vec::new();

    if let Some(style) = metadata_value(element, "style") {
        if ruby_truthy(&style) {
            positional.push(value_to_s(&style));
        }
    }
    for entry in &entries {
        let key = match get(entry, "key") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => value_to_s(other),
            None => String::new(),
        };
        if key == "style" {
            continue;
        }
        let value = get(entry, "value").cloned().unwrap_or(Value::Null);
        named.push((key, vec![value]));
    }
    if let Some(lang) = lang {
        named.push(("lang".to_string(), vec![lang]));
    }
    attribute_list_value(positional, named)
}

fn transform_structural_element(element: &Value) -> Result<Value, String> {
    let t = type_of(element).unwrap_or("");
    match t {
        "DocumentElement" => {
            let children = children_of(element);
            let (children, frontmatter) = extract_frontmatter(&children)?;
            let fallback_title = get(element, "title").cloned().unwrap_or(Value::Null);
            let (remaining, title_text) = extract_title_heading(children, fallback_title);

            let header = if ruby_truthy(&title_text) {
                let title = adoc_model(
                    "Title",
                    vec![("content", title_text.clone()), ("level_int", json!(0))],
                );
                adoc_model("Header", vec![("title", title)])
            } else {
                adoc_model("Header", vec![("title", sv(""))])
            };

            let sections = flatten_children(&remaining)?;
            let id = get(element, "id").cloned().unwrap_or(Value::Null);
            let fm = match frontmatter {
                Some(s) => sv(&s),
                None => Value::Null,
            };
            Ok(adoc_model(
                "Document",
                vec![
                    ("id", id),
                    ("header", header),
                    ("sections", Value::Array(sections)),
                    ("frontmatter", fm),
                    ("document_attributes", build_document_attributes(element)),
                ],
            ))
        }
        "SectionElement" => {
            let id = get(element, "id").cloned().unwrap_or(Value::Null);
            let level = get(element, "level").cloned().unwrap_or(Value::Null);
            let text = get(element, "title").cloned().unwrap_or(Value::Null);
            let level_opt = if matches!(level, Value::Null) {
                None
            } else {
                Some(level.clone())
            };
            let mut title = create_title(Some(&text), level_opt.as_ref())?;
            if ruby_truthy(&level) {
                if title.is_object() {
                    title["level_int"] = level.clone();
                } else {
                    title = adoc_model(
                        "Title",
                        vec![("content", sv("")), ("level_int", level.clone())],
                    );
                }
            }
            let contents = flatten_children(&children_of(element))?;
            Ok(adoc_model(
                "Section",
                vec![
                    ("id", id),
                    ("title", title),
                    ("attribute_list", section_attribute_list(element)),
                    ("contents", Value::Array(contents)),
                ],
            ))
        }
        _ => {
            let id = get(element, "id").cloned().unwrap_or(Value::Null);
            let text = get(element, "title").cloned().unwrap_or(Value::Null);
            let title = create_title(Some(&text), Some(&json!(1)))?;
            let contents = flatten_children(&children_of(element))?;
            Ok(adoc_model(
                "Section",
                vec![
                    ("id", id),
                    ("title", title),
                    ("contents", Value::Array(contents)),
                ],
            ))
        }
    }
}

fn flatten_children(children: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for child in children {
        let transformed = transform_core(child)?;
        match transformed {
            Value::Array(items) => out.extend(items),
            other => out.push(other),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

fn transform_block(block: &Value) -> Result<Value, String> {
    let content = renderable_content(block);
    let semantic = resolve_semantic_type(block);

    match semantic.as_deref() {
        Some("paragraph") => {
            let id = get(block, "id").cloned().unwrap_or(Value::Null);
            // The block title (`.Foreword`) rides on CoreModel::Base#title
            // (ceradoc-ruby#727).
            let title = get(block, "title").cloned().unwrap_or(Value::Null);
            let text_elems = create_text_elements(&content)?;
            let model = adoc_model(
                "Paragraph",
                vec![("id", id), ("title", title), ("content", text_elems)],
            );
            return Ok(attach_block_attribute_list(block, model));
        }
        Some("comment") => {
            let text = safe_content_to_string(&content);
            return Ok(adoc_model("CommentBlock", vec![("text", sv(&text))]));
        }
        Some("page_break") => {
            return Ok(adoc_model("Break::PageBreak", vec![]));
        }
        _ => {}
    }

    let content_text = safe_content_to_string(&content);
    let result = build_verbatim_block(semantic.as_deref(), block, &content_text)?;
    // A stem block writes its own attribute list (notation + options +
    // residual attributes) in build_verbatim_block; attaching the generic
    // residual list again would duplicate the style/notation.
    let result = if semantic.as_deref() == Some("stem") {
        result
    } else {
        attach_block_attribute_list(block, result)
    };
    if verbatim_with_callouts(semantic.as_deref(), block) {
        let callouts = ruby_array(get(block, "callouts"));
        let paragraphs = build_callout_paragraphs(&callouts)?;
        let mut out = vec![result];
        out.extend(paragraphs);
        Ok(Value::Array(out))
    } else {
        Ok(result)
    }
}

// Rebuilds the AsciiDoc block attribute list from the CoreModel generic
// semantics: block_semantic_type is the style (when it is not the
// class's own semantic type) and element_attributes are the named
// attributes ("positional" entries stay positional).
fn block_attribute_list_value(block: &Value) -> Option<Value> {
    let class_semantic = class_semantic_type(type_of(block).unwrap_or(""));
    let mut positional: Vec<String> = Vec::new();
    // A generic Block's block_semantic_type is the hub's own semantic
    // type (what picks the adoc block model), not an AsciiDoc style;
    // only a typed class carries a residual style.
    if class_semantic.is_some() {
        if let Some(style) = get(block, "block_semantic_type").and_then(Value::as_str) {
            if !style.is_empty() && Some(style) != class_semantic {
                positional.push(style.to_string());
            }
        }
    }
    let mut grouped: Vec<(String, Vec<Value>)> = Vec::new();
    let role_shorthand_allowed = positional.is_empty();
    for attr in ruby_array(get(block, "element_attributes")) {
        let name = get(&attr, "name").and_then(Value::as_str).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let value = match get(&attr, "value") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => value_to_s(other),
        };
        if name == "positional" {
            positional.push(value);
            continue;
        }
        // A role element attribute is the `.role` shorthand on the block
        // (`[.svgmap]`, `[.source]`) when no style positional precedes it;
        // writing the shorthand keeps the block header spelling.
        if name == "role" && role_shorthand_allowed && positional.is_empty() {
            let shorthand: Vec<String> = value
                .split_whitespace()
                .map(|role| format!(".{role}"))
                .collect();
            if !shorthand.is_empty() {
                positional.push(shorthand.join(""));
                continue;
            }
        }
        if let Some(entry) = grouped.iter_mut().find(|(n, _)| n == name) {
            entry.1.push(sv(&value));
        } else {
            grouped.push((name.to_string(), vec![sv(&value)]));
        }
    }
    if positional.is_empty() && grouped.is_empty() {
        return None;
    }
    let pos_models: Vec<Value> = positional
        .into_iter()
        .map(|v| adoc_model("AttributeListAttribute", vec![("value", sv(&v))]))
        .collect();
    let named_models: Vec<Value> = grouped
        .into_iter()
        .map(|(name, values)| {
            adoc_model(
                "NamedAttribute",
                vec![("name", sv(&name)), ("value", Value::Array(values))],
            )
        })
        .collect();
    Some(adoc_model(
        "AttributeList",
        vec![
            ("positional", Value::Array(pos_models)),
            ("named", Value::Array(named_models)),
        ],
    ))
}

fn attach_block_attribute_list(block: &Value, result: Value) -> Value {
    let Some(attrs) = block_attribute_list_value(block) else {
        return result;
    };
    match result {
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| merge_block_attribute_list(item, &attrs))
                .collect(),
        ),
        other => merge_block_attribute_list(other, &attrs),
    }
}

fn merge_block_attribute_list(model: Value, attrs: &Value) -> Value {
    let Value::Object(mut map) = model else {
        return model;
    };
    let is_block = map
        .get("model")
        .and_then(Value::as_str)
        .map(|m| m.starts_with("Block::") || m == "Paragraph")
        .unwrap_or(false);
    if !is_block {
        return Value::Object(map);
    }
    let existing = map.get("attributes").cloned().unwrap_or(Value::Null);
    let merged = merge_attribute_lists(&existing, attrs);
    map.insert("attributes".to_string(), merged);
    Value::Object(map)
}

fn merge_attribute_lists(existing: &Value, extra: &Value) -> Value {
    let mut positional: Vec<Value> = Vec::new();
    let mut named: Vec<Value> = Vec::new();
    for list in [existing, extra] {
        if let Value::Object(obj) = list {
            positional.extend(ruby_array(obj.get("positional")));
            named.extend(ruby_array(obj.get("named")));
        }
    }
    adoc_model(
        "AttributeList",
        vec![
            ("positional", Value::Array(positional)),
            ("named", Value::Array(named)),
        ],
    )
}

fn build_callout_paragraphs(callouts: &[Value]) -> Result<Vec<Value>, String> {
    let mut sorted: Vec<&Value> = callouts.iter().collect();
    sorted.sort_by_key(|c| match get(c, "index") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(i64::MAX),
        Some(Value::String(s)) => s.parse::<i64>().unwrap_or(i64::MAX),
        _ => i64::MAX,
    });
    let mut out = Vec::new();
    for callout in sorted {
        let index = get(callout, "index").map(value_to_s).unwrap_or_default();
        let content = get(callout, "content").map(value_to_s).unwrap_or_default();
        let text = format!("<{}> {}", index, content);
        let text_elems = create_text_elements(&Value::String(text))?;
        out.push(adoc_model("Paragraph", vec![("content", text_elems)]));
    }
    Ok(out)
}

fn verbatim_with_callouts(semantic: Option<&str>, block: &Value) -> bool {
    if !matches!(semantic, Some("source_code") | Some("listing")) {
        return false;
    }
    match get(block, "callouts") {
        None | Some(Value::Null) => false,
        Some(Value::Array(items)) => !items.is_empty(),
        Some(_) => true,
    }
}

fn build_verbatim_block(
    semantic: Option<&str>,
    block: &Value,
    content_text: &str,
) -> Result<Value, String> {
    let id = get(block, "id").cloned().unwrap_or(Value::Null);
    let title = get(block, "title").cloned().unwrap_or(Value::Null);
    let lines_split = || -> Vec<Value> {
        ruby_split_lines(content_text)
            .into_iter()
            .map(Value::String)
            .collect()
    };
    let clines = || -> Result<Vec<Value>, String> { container_lines(block, content_text) };

    match semantic {
        Some("source_code") => {
            let lang = get(block, "language").cloned().unwrap_or(Value::Null);
            Ok(adoc_model(
                "Block::SourceCode",
                vec![
                    ("id", id),
                    ("title", title),
                    ("lang", lang),
                    ("lines", Value::Array(lines_split())),
                    ("attributes", empty_attribute_list_value()),
                ],
            ))
        }
        Some("abstract") | Some("partintro") => {
            let style = semantic.unwrap_or("").to_string();
            let attrs = attribute_list_value(vec![style], vec![]);
            Ok(adoc_model(
                "Block::Open",
                vec![
                    ("id", id),
                    ("title", title),
                    ("lines", Value::Array(clines()?)),
                    ("attributes", attrs),
                ],
            ))
        }
        Some("quote") => {
            let (delim_char, delim_len) = delimiter_fields(block, "_", 4);
            let language = get(block, "language")
                .filter(|value| !value.is_null())
                .map(value_to_s)
                .unwrap_or_default();
            // The quote's language is the second positional of `[quote,...]`.
            // When element_attributes already carries that positional (the
            // engine's block_attribute_extras records every trailing
            // positional, e.g. `[quote, ISO, "ISO7301,clause 1"]`), it merges
            // through block_attribute_list_value; adding it again here would
            // duplicate the positional.
            let carried_by_extras = !language.is_empty()
                && ruby_array(get(block, "element_attributes")).iter().any(|attr| {
                    get(attr, "value").map(value_to_s).as_deref() == Some(language.as_str())
                });
            let attributes = if language.is_empty() {
                Value::Null
            } else if carried_by_extras {
                attribute_list_value(vec!["quote".to_string()], vec![])
            } else {
                attribute_list_value(vec!["quote".to_string(), language], vec![])
            };
            Ok(adoc_model(
                "Block::Quote",
                vec![
                    ("id", id),
                    ("title", title),
                    ("delimiter_char", delim_char),
                    ("delimiter_len", delim_len),
                    ("lines", Value::Array(clines()?)),
                    ("attributes", attributes),
                ],
            ))
        }
        Some("example") => {
            let (delim_char, delim_len) = delimiter_fields(block, "=", 4);
            Ok(adoc_model(
                "Block::Example",
                vec![
                    ("id", id),
                    ("title", title),
                    ("delimiter_char", delim_char),
                    ("delimiter_len", delim_len),
                    ("lines", Value::Array(clines()?)),
                ],
            ))
        }
        Some("sidebar") => {
            let (delim_char, delim_len) = delimiter_fields(block, "*", 4);
            Ok(adoc_model(
                "Block::Side",
                vec![
                    ("id", id),
                    ("title", title),
                    ("delimiter_char", delim_char),
                    ("delimiter_len", delim_len),
                    ("lines", Value::Array(clines()?)),
                ],
            ))
        }
        Some("literal") => Ok(adoc_model(
            "Block::Literal",
            vec![
                ("id", id),
                ("title", title),
                ("lines", Value::Array(lines_split())),
            ],
        )),
        Some("open") => {
            let (delim_char, delim_len) = delimiter_fields(block, "-", 2);
            Ok(adoc_model(
                "Block::Open",
                vec![
                    ("id", id),
                    ("title", title),
                    ("delimiter_char", delim_char),
                    ("delimiter_len", delim_len),
                    ("lines", Value::Array(clines()?)),
                ],
            ))
        }
        Some("pass") => Ok(adoc_model(
            "Block::Pass",
            vec![
                ("id", id),
                ("title", title),
                ("lines", Value::Array(lines_split())),
            ],
        )),
        Some("stem") => {
            let lang = get(block, "language").map(value_to_s).unwrap_or_default();
            let lang_lower = lang.trim().to_lowercase();
            let mut positional: Vec<String> = if lang_lower == "asciimath" || lang_lower.is_empty() {
                vec!["asciimath".to_string()]
            } else if lang_lower == "latex" || lang_lower == "latexmath" {
                vec!["stem".to_string(), "latexmath".to_string()]
            } else {
                vec!["stem".to_string(), lang_lower.clone()]
            };
            let mut named: Vec<(String, Vec<Value>)> = Vec::new();
            for attr in ruby_array(get(block, "element_attributes")) {
                let name = get(&attr, "name").and_then(Value::as_str).unwrap_or("");
                let value = match get(&attr, "value") {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => value_to_s(other),
                };
                match name {
                    "option" => {
                        if let Some(first) = positional.first_mut() {
                            if !value.is_empty() {
                                first.push('%');
                                first.push_str(&value);
                            }
                        }
                    }
                    "positional" => {
                        if !value.is_empty() {
                            positional.push(value);
                        }
                    }
                    "" => {}
                    other => {
                        if let Some(entry) = named.iter_mut().find(|(n, _)| n == other) {
                            entry.1.push(sv(&value));
                        } else {
                            named.push((other.to_string(), vec![sv(&value)]));
                        }
                    }
                }
            }
            let attrs = attribute_list_value(positional, named);
            Ok(adoc_model(
                "Block::Pass",
                vec![
                    ("id", id),
                    ("title", title),
                    ("lines", Value::Array(lines_split())),
                    ("attributes", attrs),
                ],
            ))
        }
        Some("listing") => Ok(adoc_model(
            "Block::Listing",
            vec![
                ("id", id),
                ("title", title),
                ("lines", Value::Array(lines_split())),
            ],
        )),
        Some("verse") => Ok(adoc_model(
            "Block::Quote",
            vec![
                ("id", id),
                ("title", title),
                ("lines", Value::Array(clines()?)),
                ("delimiter", sv("[verse]")),
            ],
        )),
        Some("reviewer") => {
            let label = get(block, "annotation_label")
                .filter(|v| ruby_truthy(v))
                .map(value_to_s)
                .unwrap_or_default();
            // The block attribute list carries `reviewer` itself when the
            // engine emitted it on element_attributes (with `from`/`to`/
            // `date`); the annotation_label fallback only fills in a
            // hand-built ReviewerBlock that has no attribute list.
            let has_reviewer_attribute = ruby_array(get(block, "element_attributes"))
                .iter()
                .any(|attr| get(attr, "name").and_then(Value::as_str) == Some("reviewer"));
            let named = if label.is_empty() || has_reviewer_attribute {
                vec![]
            } else {
                vec![("reviewer".to_string(), vec![sv(&label)])]
            };
            let attrs = attribute_list_value(vec![], named);
            Ok(adoc_model(
                "Block::ReviewerComment",
                vec![
                    ("id", id),
                    ("title", title),
                    ("lines", Value::Array(container_block_lines(block)?)),
                    ("attributes", attrs),
                ],
            ))
        }
        _ => {
            let delim = match get(block, "delimiter_type") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => value_to_s(other),
                None => String::new(),
            };
            let delim_char = delim
                .chars()
                .next()
                .map(|c| sv(&c.to_string()))
                .unwrap_or(Value::Null);
            let delim_len = delim.chars().count();
            Ok(adoc_model(
                "Block::Core",
                vec![
                    ("id", id),
                    ("title", title),
                    ("delimiter", sv(&delim)),
                    ("delimiter_char", delim_char),
                    ("delimiter_len", json!(delim_len)),
                    ("lines", Value::Array(lines_split())),
                ],
            ))
        }
    }
}

fn container_children(block: &Value) -> bool {
    let children = children_of(block);
    // More than one child block (e.g. two paragraphs) cannot be flattened
    // to one text run: each child keeps its own block separation on
    // serialization (ceradoc/ceradoc-rs#79).
    if children.len() > 1 {
        return true;
    }
    children.iter().any(|child| {
        if type_of(child) != Some("ParagraphBlock") {
            return true;
        }
        children_of(child)
            .iter()
            .any(|kid| type_of(kid).map(is_core_inline_type).unwrap_or(false))
    })
}

fn container_lines(block: &Value, content_text: &str) -> Result<Vec<Value>, String> {
    if container_children(block) {
        container_block_lines(block)
    } else {
        Ok(ruby_split_lines(content_text)
            .into_iter()
            .map(Value::String)
            .collect())
    }
}

fn container_block_lines(block: &Value) -> Result<Vec<Value>, String> {
    let models = flatten_children(&children_of(block))?;
    let mut rendered = String::new();
    for model in &models {
        rendered.push_str(&super::serialize_adoc_model(model)?);
    }
    let mut lines = ruby_split_lines_preserve(&rendered);
    while lines.len() > 1 && lines.first().map(|l| l.is_empty()).unwrap_or(false) {
        lines.remove(0);
    }
    while lines.len() > 1 && lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    Ok(lines.into_iter().map(Value::String).collect())
}

fn transform_annotation(annotation: &Value) -> Result<Value, String> {
    let atype = get(annotation, "annotation_type")
        .map(value_to_s)
        .unwrap_or_default()
        .to_uppercase();
    let children = children_of(annotation);
    // An annotation whose block attribute list carries named attributes
    // (`[NOTE,align=center]`, ...) has no way to spell them on the one-line
    // Admonition model; the delimited Block::Example model carries the list
    // (ceradoc-rs#62).
    let has_block_attributes = !ruby_array(get(annotation, "element_attributes")).is_empty();
    let needs_example = has_block_attributes
        || children.len() > 1
        || children
            .iter()
            .any(|child| type_of(child) != Some("ParagraphBlock"));
    if needs_example {
        let attrs = attribute_list_value(vec![atype], vec![]);
        let id = get(annotation, "id").cloned().unwrap_or(Value::Null);
        let title = get(annotation, "title").cloned().unwrap_or(Value::Null);
        let model = adoc_model(
            "Block::Example",
            vec![
                ("id", id),
                ("title", title),
                ("lines", Value::Array(container_block_lines(annotation)?)),
                ("attributes", attrs),
            ],
        );
        Ok(attach_block_attribute_list(annotation, model))
    } else {
        let content = renderable_content(annotation);
        let text_elems = create_text_elements(&content)?;
        Ok(adoc_model(
            "Admonition",
            vec![
                ("type", sv(&atype)),
                ("content", text_elems),
                ("line_break", sv("\n\n")),
            ],
        ))
    }
}

// ---------------------------------------------------------------------------
// Tables / lists / images / misc
// ---------------------------------------------------------------------------

fn table_cell_content(cell: &Value) -> Result<Value, String> {
    let rc = renderable_content(cell);
    if let Value::Array(items) = &rc {
        if items
            .iter()
            .any(|item| type_of(item) != Some("TextContent"))
        {
            return create_text_elements(&rc);
        }
    }
    Ok(Value::String(flat_text(cell)))
}

fn halign_char(v: Option<&Value>) -> Value {
    match v.and_then(Value::as_str) {
        Some("left") => sv("<"),
        Some("center") => sv("^"),
        Some("right") => sv(">"),
        _ => Value::Null,
    }
}

fn valign_char(v: Option<&Value>) -> Value {
    match v.and_then(Value::as_str) {
        Some("top") => sv("<"),
        Some("middle") => sv("^"),
        Some("bottom") => sv(">"),
        _ => Value::Null,
    }
}

fn style_char(v: Option<&Value>) -> Value {
    match v.and_then(Value::as_str) {
        Some("default") => sv("d"),
        Some("strong") => sv("s"),
        Some("emphasis") => sv("e"),
        Some("monospace") => sv("m"),
        Some("asciidoc") => sv("a"),
        Some("literal") => sv("l"),
        Some("verse") => sv("v"),
        _ => Value::Null,
    }
}

fn transform_table(table: &Value) -> Result<Value, String> {
    let mut rows = Vec::new();
    for row in ruby_array(get(table, "rows")) {
        let mut cells = Vec::new();
        for cell in ruby_array(get(&row, "cells")) {
            let content = table_cell_content(&cell)?;
            let header = get(&cell, "header").map(ruby_truthy).unwrap_or(false);
            let style = if header {
                sv("h")
            } else {
                style_char(get(&cell, "style"))
            };
            cells.push(adoc_model(
                "TableCell",
                vec![
                    ("content", content),
                    (
                        "colspan",
                        get(&cell, "colspan").cloned().unwrap_or(Value::Null),
                    ),
                    (
                        "rowspan",
                        get(&cell, "rowspan").cloned().unwrap_or(Value::Null),
                    ),
                    ("halign", halign_char(get(&cell, "alignment"))),
                    ("valign", valign_char(get(&cell, "vertical_alignment"))),
                    ("style", style),
                ],
            ));
        }
        let row_header = matches!(get(&row, "header"), Some(Value::Bool(true)));
        rows.push(adoc_model(
            "TableRow",
            vec![
                ("columns", Value::Array(cells)),
                ("header", Value::Bool(row_header)),
            ],
        ));
    }
    let id = get(table, "id").cloned().unwrap_or(Value::Null);
    let title = get(table, "title").cloned().unwrap_or(Value::Null);
    // Rebuild the block attribute list from the column specification
    // (ceradoc-ruby#727).
    let cols: Vec<String> = ruby_array(get(table, "cols"))
        .iter()
        .map(value_to_s)
        .filter(|c| !c.is_empty())
        .collect();
    let mut pairs: Vec<(&str, Value)> =
        vec![("id", id), ("title", title), ("rows", Value::Array(rows))];
    let mut attrs_value = if !cols.is_empty() {
        // An unquoted attribute value cannot carry a comma
        // (`named_value_noquote`), and the model keeps the quoting it was
        // written with — so a multi-column spec is written quoted.
        let joined = cols.join(",");
        let spec = if joined.contains(',') {
            sv(&format!("\"{joined}\""))
        } else {
            sv(&joined)
        };
        Some(attribute_list_value(
            Vec::new(),
            vec![("cols".to_string(), vec![spec])],
        ))
    } else {
        None
    };
    // The table's block attribute list (`[%unnumbered]`, `[options=...]`, ...)
    // rides element_attributes on the hub (ceradoc-ruby#756): merge it with
    // the column specification rebuilt above.
    if let Some(block_attrs) = block_attribute_list_value(table) {
        attrs_value = Some(match attrs_value {
            Some(cols_attrs) => merge_attribute_lists(&cols_attrs, &block_attrs),
            None => block_attrs,
        });
    }
    if let Some(attrs) = attrs_value {
        pairs.push(("attrs", attrs));
    }
    Ok(adoc_model("Table", pairs))
}

/// The fence spelling of a delimited CoreModel block (`delimiter_type`,
/// e.g. `=====` for a nested example) as `(delimiter_char, delimiter_len)`.
/// Null when the model carries no delimiter, so the adoc model's default
/// fence applies (ceradoc/ceradoc-rs#79).
fn delimiter_fields(block: &Value, default_char: &str, default_len: i64) -> (Value, Value) {
    if let Some(Value::String(d)) = get(block, "delimiter_type") {
        if !d.is_empty() {
            let ch = d
                .chars()
                .next()
                .map(|c| sv(&c.to_string()))
                .unwrap_or(Value::Null);
            let len = d.chars().count();
            return (ch, json!(len));
        }
    }
    // A CoreModel block produced by another carrier lane (Markdown, HTML,
    // ...) carries no AsciiDoc delimiter: use the adoc model's schema
    // default so the delimiter is still emitted.
    (sv(default_char), json!(default_len))
}

fn transform_list_item(item: &Value) -> Result<Value, String> {
    let content = inline_text(item)?;
    let marker = get(item, "marker").cloned().unwrap_or(Value::Null);
    let id = get(item, "id").cloned().unwrap_or(Value::Null);
    Ok(adoc_model(
        "List::Item",
        vec![("id", id), ("content", content), ("marker", marker)],
    ))
}

fn inline_text(item: &Value) -> Result<Value, String> {
    let rc = renderable_content(item);
    match rc {
        Value::String(s) => Ok(Value::String(s)),
        Value::Array(items) => {
            let inline_children: Vec<Value> = items
                .iter()
                .filter(|child| {
                    let t = type_of(child).unwrap_or("");
                    !is_core_block_type(t) && t != "ListBlock"
                })
                .cloned()
                .collect();
            if inline_children
                .iter()
                .any(|child| type_of(child).map(is_core_inline_type).unwrap_or(false))
            {
                let elems = create_text_elements(&Value::Array(inline_children))?;
                Ok(adoc_model("TextElement", vec![("content", elems)]))
            } else {
                let mut out = String::new();
                for child in inline_children {
                    match &child {
                        Value::String(s) => out.push_str(s),
                        Value::Object(_) => match type_of(&child) {
                            Some("TextContent") => {
                                if let Some(Value::String(s)) = get(&child, "text") {
                                    out.push_str(s);
                                } else if let Some(other) = get(&child, "text") {
                                    out.push_str(&value_to_s(other));
                                }
                            }
                            Some(_) => out.push_str(&flat_text(&child)),
                            None => {}
                        },
                        _ => {}
                    }
                }
                Ok(Value::String(out))
            }
        }
        _ => Ok(Value::String(String::new())),
    }
}

fn text_blank(text: &Value) -> bool {
    match text {
        Value::String(s) => s.is_empty(),
        Value::Object(_) if model_of(text) == Some("TextElement") => {
            let content = attr_value(text, "content");
            match content {
                Value::Array(items) => items
                    .iter()
                    .map(|item| match item {
                        Value::String(s) => s.clone(),
                        Value::Null => String::new(),
                        Value::Object(_) => "x".to_string(),
                        other => value_to_s(other),
                    })
                    .collect::<String>()
                    .is_empty(),
                Value::String(s) => s.is_empty(),
                Value::Null => true,
                Value::Object(_) => false,
                other => value_to_s(&other).is_empty(),
            }
        }
        Value::Null => true,
        _ => false,
    }
}

fn attached_blocks(item: &Value) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for child in children_of(item) {
        if type_of(&child).map(is_core_block_type).unwrap_or(false) {
            out.extend(flatten_children(&[child])?);
        }
    }
    Ok(out)
}

fn default_marker(marker_type: Option<&str>) -> &'static str {
    match marker_type {
        Some("ordered") => ".",
        _ => "*",
    }
}

fn transform_list(list: &Value, depth: usize) -> Result<Value, String> {
    let marker_type = get(list, "marker_type").and_then(Value::as_str);
    let mut items: Vec<Value> = Vec::new();
    for item in ruby_array(get(list, "items")) {
        let mut nested_blocks: Vec<Value> = Vec::new();
        if let Some(nl) = get(&item, "nested_list") {
            if !nl.is_null() {
                nested_blocks.push(nl.clone());
            }
        }
        for child in children_of(&item) {
            if type_of(&child) == Some("ListBlock") {
                nested_blocks.push(child);
            }
        }
        let text = inline_text(&item)?;
        let attached = attached_blocks(&item)?;
        if text_blank(&text) && attached.is_empty() && !nested_blocks.is_empty() {
            for child in &nested_blocks {
                let child_marker = get(child, "marker_type").and_then(Value::as_str);
                let child_depth = if child_marker == marker_type {
                    depth
                } else {
                    1
                };
                let transformed = transform_list(child, child_depth)?;
                if let Value::Array(sub_items) = attr_value(&transformed, "items") {
                    items.extend(sub_items);
                }
            }
            continue;
        }
        let marker = match get(&item, "marker") {
            Some(v) if ruby_truthy(v) => v.clone(),
            _ => sv(&default_marker(marker_type).repeat(depth)),
        };
        items.push(adoc_model(
            "List::Item",
            vec![
                ("id", get(&item, "id").cloned().unwrap_or(Value::Null)),
                ("content", text),
                ("marker", marker),
                ("attached", Value::Array(attached)),
            ],
        ));
        for child in &nested_blocks {
            let child_marker = get(child, "marker_type").and_then(Value::as_str);
            let child_depth = if child_marker == marker_type {
                depth + 1
            } else {
                1
            };
            let transformed = transform_list(child, child_depth)?;
            if let Value::Array(sub_items) = attr_value(&transformed, "items") {
                items.extend(sub_items);
            }
        }
    }
    let title = get(list, "title").cloned().unwrap_or(Value::Null);
    let model = match marker_type {
        Some("ordered") => "List::Ordered",
        Some("definition") => "List::Definition",
        _ => "List::Unordered",
    };
    let mut pairs: Vec<(&str, Value)> = vec![("title", title), ("items", Value::Array(items))];
    if let Some(attrs) = block_attribute_list_value(list) {
        pairs.push(("attrs", attrs));
    }
    Ok(adoc_model(model, pairs))
}

fn transform_definition_list(list: &Value, depth: usize) -> Result<Value, String> {
    let delimiter = ":".repeat(depth + 1);
    let mut items = Vec::new();
    for item in ruby_array(get(list, "items")) {
        items.push(transform_definition_item(&item, depth)?);
    }
    let title = get(list, "title").cloned().unwrap_or(Value::Null);
    let mut pairs: Vec<(&str, Value)> = vec![
        ("title", title),
        ("items", Value::Array(items)),
        ("delimiter", sv(&delimiter)),
    ];
    if let Some(attrs) = block_attribute_list_value(list) {
        pairs.push(("attrs", attrs));
    }
    Ok(adoc_model("List::Definition", pairs))
}

fn terms_for(item: &Value) -> Vec<Value> {
    let terms = ruby_array(get(item, "terms"));
    if !terms.is_empty() {
        return terms;
    }
    let primary = get(item, "term").cloned().unwrap_or(Value::Null);
    let s = value_to_s(&primary);
    if s.is_empty() {
        vec![]
    } else {
        vec![sv(&s)]
    }
}

fn definition_term_text(term: &str) -> String {
    if !term.is_empty() && (term.starts_with(':') || term.ends_with(':')) && !term.contains('`') {
        format!("`{term}`")
    } else {
        term.to_string()
    }
}

fn transform_definition_item(item: &Value, depth: usize) -> Result<Value, String> {
    let delimiter = ":".repeat(depth + 1);
    let base_terms = terms_for(item);
    let term_strings: Vec<Value> = if base_terms.len() <= 1 {
        let rich = ruby_array(get(item, "term_children"));
        if !rich.is_empty() {
            let elements = create_text_elements(&Value::Array(rich))?;
            let mut rendered = String::new();
            for element in elements.as_array().map(Vec::as_slice).unwrap_or(&[]) {
                rendered.push_str(&crate::adoc_serialize::serialize_adoc_model(element)?);
            }
            vec![sv(&rendered)]
        } else {
            base_terms
                .iter()
                .map(|t| sv(&definition_term_text(&value_to_s(t))))
                .collect()
        }
    } else {
        base_terms
            .iter()
            .map(|t| sv(&definition_term_text(&value_to_s(t))))
            .collect()
    };
    let rich_definitions = ruby_array(get(item, "definition_children"));
    let contents = if !rich_definitions.is_empty() {
        match create_text_elements(&Value::Array(rich_definitions))? {
            Value::Array(items) => items,
            other => vec![other],
        }
    } else {
        let mut out = Vec::new();
        for defn in ruby_array(get(item, "definitions")) {
            let text = value_to_s(&defn);
            out.push(adoc_model("TextElement", vec![("content", sv(&text))]));
        }
        out
    };
    let mut nested_list: Vec<Value> = Vec::new();
    let nested_val = get(item, "nested").cloned().unwrap_or(Value::Null);
    let nested_items = attr_array(&nested_val, "items");
    if !nested_items.is_empty() {
        nested_list.push(transform_definition_list(&nested_val, depth + 1)?);
    }
    Ok(adoc_model(
        "List::DefinitionItem",
        vec![
            ("id", get(item, "id").cloned().unwrap_or(Value::Null)),
            ("terms", Value::Array(term_strings)),
            ("contents", Value::Array(contents)),
            ("delimiter", sv(&delimiter)),
            ("nested", Value::Array(nested_list)),
        ],
    ))
}

// ---------------------------------------------------------------------------
// Inline transform
// ---------------------------------------------------------------------------

fn inline_subtree(inline: &Value) -> Vec<Value> {
    let kids = ruby_array(get(inline, "children"));
    if !kids.is_empty() {
        return kids;
    }
    ruby_array(get(inline, "nested_elements"))
}

fn inline_content_payload(inline: &Value) -> Result<Value, String> {
    let subtree = inline_subtree(inline);
    if subtree.is_empty() {
        Ok(get(inline, "content").cloned().unwrap_or(Value::Null))
    } else {
        create_text_elements(&Value::Array(subtree))
    }
}

fn monospace_content_payload(inline: &Value) -> Result<Value, String> {
    let subtree = inline_subtree(inline);
    if subtree.is_empty() {
        return Ok(get(inline, "content").cloned().unwrap_or(Value::Null));
    }
    let mut out = Vec::new();
    for (idx, item) in subtree.iter().enumerate() {
        if type_of(item) == Some("LinkElement")
            && value_to_s(get(item, "content").unwrap_or(&Value::Null))
                == value_to_s(get(item, "target").unwrap_or(&Value::Null))
        {
            let target = get(item, "target").cloned().unwrap_or(Value::Null);
            out.push(adoc_model("Inline::Link", vec![("path", target)]));
        } else if is_core_inline_type(type_of(item).unwrap_or("")) {
            out.push(transform_inline(item, Some(&subtree), idx)?);
        } else {
            out.push(create_text_elements(item)?);
        }
    }
    Ok(Value::Array(out))
}

fn converted_inline_content(inline: &Value) -> Result<Value, String> {
    let subtree = inline_subtree(inline);
    if subtree.is_empty() {
        let content = get(inline, "content").cloned().unwrap_or(Value::Null);
        return Ok(sv(&value_to_s(&content)));
    }
    create_text_elements(&Value::Array(subtree))
}

fn converted_inline_markup(inline: &Value) -> Result<String, String> {
    let content = converted_inline_content(inline)?;
    match content {
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&super::serialize_adoc_model(&item)?);
            }
            Ok(out)
        }
        Value::String(s) => Ok(s),
        other => Ok(value_to_s(&other)),
    }
}

fn create_text_elements(content: &Value) -> Result<Value, String> {
    match content {
        Value::Array(items) => {
            let mut out = Vec::new();
            for (i, item) in items.iter().enumerate() {
                if type_of(item).map(is_core_inline_type).unwrap_or(false) {
                    out.push(transform_inline(item, Some(items), i)?);
                } else {
                    out.push(create_text_elements(item)?);
                }
            }
            Ok(Value::Array(out))
        }
        Value::Object(_) => {
            let t = type_of(content).unwrap_or("");
            if is_core_inline_type(t) {
                transform_inline(content, None, 0)
            } else if t == "TextContent" {
                let text = get(content, "text").map(value_to_s).unwrap_or_default();
                Ok(adoc_model("TextElement", vec![("content", sv(&text))]))
            } else {
                transform_core(content)
            }
        }
        Value::String(s) => Ok(adoc_model("TextElement", vec![("content", sv(s))])),
        Value::Null => Ok(adoc_model("TextElement", vec![("content", sv(""))])),
        other => Ok(adoc_model(
            "TextElement",
            vec![("content", sv(&value_to_s(other)))],
        )),
    }
}

fn sibling_edge(items: &[Value], index: usize, last: bool) -> Option<char> {
    let item = items.get(index)?;
    let text = match item {
        Value::String(s) => s.clone(),
        Value::Object(_) => match type_of(item) {
            Some("TextContent") => get(item, "text").map(value_to_s).unwrap_or_default(),
            t if t.map(is_core_inline_type).unwrap_or(false) => {
                get(item, "content").map(value_to_s).unwrap_or_default()
            }
            _ => return None,
        },
        _ => return None,
    };
    if text.is_empty() {
        return None;
    }
    if last {
        text.chars().last()
    } else {
        text.chars().next()
    }
}

fn unconstrained_flanks(left: Option<char>, right: Option<char>) -> bool {
    let left_ok = left.map(is_ruby_space).unwrap_or(true);
    let right_ok = match right {
        None => true,
        Some(c) => is_ruby_space(c) || is_punct_char(c),
    };
    !(left_ok && right_ok)
}

fn is_punct_char(c: char) -> bool {
    if c.is_ascii_punctuation() {
        return true;
    }
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\A\p{P}\z").expect("unicode punct regex"));
    let mut buf = [0u8; 4];
    re.is_match(c.encode_utf8(&mut buf))
}

fn transform_inline(
    inline: &Value,
    siblings: Option<&[Value]>,
    index: usize,
) -> Result<Value, String> {
    let left = match siblings {
        Some(items) if index > 0 => sibling_edge(items, index - 1, true),
        _ => None,
    };
    let right = match siblings {
        Some(items) => sibling_edge(items, index + 1, false),
        None => None,
    };
    let unconstrained = match get(inline, "constraint").and_then(Value::as_str) {
        Some("unconstrained") => true,
        Some("constrained") => false,
        _ => unconstrained_flanks(left, right),
    };

    let format_type = resolve_format_type(inline);
    match format_type.as_deref() {
        Some("bold") => inline_model("Inline::Bold", inline, unconstrained),
        Some("italic") => {
            if let Some(v) = swap_emphasis_nesting(inline, unconstrained)? {
                Ok(v)
            } else {
                inline_model("Inline::Italic", inline, unconstrained)
            }
        }
        Some("monospace") => adoc_model(
            "Inline::Monospace",
            vec![
                ("content", monospace_content_payload(inline)?),
                ("unconstrained", Value::Bool(unconstrained)),
            ],
        )
        .pipe_ok(),
        Some("highlight") => adoc_model(
            "Inline::Highlight",
            vec![
                ("content", inline_content_payload(inline)?),
                ("unconstrained", Value::Bool(unconstrained)),
            ],
        )
        .pipe_ok(),
        Some("strikethrough") => adoc_model(
            "Inline::Strikethrough",
            vec![("content", inline_content_payload(inline)?)],
        )
        .pipe_ok(),
        Some("subscript") => adoc_model(
            "Inline::Subscript",
            vec![("content", inline_content_payload(inline)?)],
        )
        .pipe_ok(),
        Some("superscript") => adoc_model(
            "Inline::Superscript",
            vec![("content", inline_content_payload(inline)?)],
        )
        .pipe_ok(),
        Some("underline") => {
            let markup = converted_inline_markup(inline)?;
            Ok(adoc_model("Inline::Underline", vec![("text", sv(&markup))]))
        }
        Some("link") => {
            let path = get(inline, "target").cloned().unwrap_or(Value::Null);
            let markup = converted_inline_markup(inline)?;
            Ok(adoc_model(
                "Inline::Link",
                vec![("path", path), ("name", sv(&markup))],
            ))
        }
        Some("term") => {
            let mut spelling = match get(inline, "format_type") {
                Some(Value::String(s)) => s.clone(),
                _ => String::new(),
            };
            if spelling.is_empty() {
                spelling = "alt".to_string();
            }
            let term = get(inline, "content").map(value_to_s).unwrap_or_default();
            let target = get(inline, "target").map(value_to_s).unwrap_or_default();
            if !target.is_empty() {
                // The targeted designation/term macro form
                // (`alt:name[text]`, `term:name[display]`): emit the macro.
                return Ok(adoc_model(
                    "Inline::Macro",
                    vec![
                        ("name", sv(&spelling)),
                        ("target", sv(&target)),
                        ("text", sv(&term)),
                    ],
                ));
            }
            Ok(adoc_model(
                "Term",
                vec![("term", sv(&term)), ("type", sv(&spelling))],
            ))
        }
        Some("xref") => {
            let label = get(inline, "content").map(value_to_s).unwrap_or_default();
            let target_val = get(inline, "target").cloned().unwrap_or(Value::Null);
            let target_s = value_to_s(&target_val);
            let mut arg_values: Vec<Value> = Vec::new();
            if !label.is_empty() && label != target_s {
                arg_values.push(sv(&label));
            }
            if let Some(Value::Array(ref_args)) = get(inline, "reference_args") {
                for ra in ref_args {
                    let name = value_to_s(get(ra, "name").unwrap_or(&Value::Null));
                    let value = value_to_s(get(ra, "value").unwrap_or(&Value::Null));
                    arg_values.push(sv(&format!("{name}={value}")));
                }
            }
            let args = if arg_values.is_empty() {
                Value::Null
            } else {
                Value::Array(arg_values)
            };
            Ok(adoc_model(
                "Inline::CrossReference",
                vec![("href", target_val), ("args", args)],
            ))
        }
        Some("citation") => {
            let keys = crate::citation::string_list(get(inline, "keys"));
            let mut pairs: Vec<(&str, Value)> =
                vec![("keys", Value::Array(keys.iter().map(|k| sv(k)).collect()))];
            if let Some(locator) = crate::citation::string_field(get(inline, "locator")) {
                pairs.push(("locator", sv(&locator)));
            }
            if let Some(prefix) = crate::citation::string_field(get(inline, "prefix")) {
                pairs.push(("prefix", sv(&prefix)));
            }
            if let Some(suffix) = crate::citation::string_field(get(inline, "suffix")) {
                pairs.push(("suffix", sv(&suffix)));
            }
            Ok(adoc_model("Inline::Citation", pairs))
        }
        Some("footnote") => {
            let id = get(inline, "target").cloned().unwrap_or(Value::Null);
            let markup = converted_inline_markup(inline)?;
            Ok(adoc_model(
                "Inline::Footnote",
                vec![("id", id), ("text", sv(&markup))],
            ))
        }
        Some("stem") => {
            let stem_type = match get(inline, "stem_type") {
                Some(Value::String(s)) => sv(s),
                _ => sv("latexmath"),
            };
            let markup = converted_inline_markup(inline)?;
            Ok(adoc_model(
                "Inline::Stem",
                vec![("type", stem_type), ("content", sv(&markup))],
            ))
        }
        Some("raw_inline") => {
            let markup = converted_inline_markup(inline)?;
            Ok(adoc_model(
                "Inline::Passthrough",
                vec![("content", sv(&markup))],
            ))
        }
        Some("hard_line_break") => Ok(adoc_model("Inline::HardLineBreak", vec![])),
        Some("span") => {
            if let Some(class) = span_macro_class(inline) {
                let markup = converted_inline_markup(inline)?;
                return Ok(adoc_model(
                    "Inline::Macro",
                    vec![
                        ("name", sv("span")),
                        ("target", sv(&class)),
                        ("text", sv(&markup)),
                    ],
                ));
            }
            let text = get(inline, "content").map(value_to_s).unwrap_or_default();
            let attrs = span_attribute_list(inline);
            Ok(adoc_model(
                "Inline::Span",
                vec![
                    ("text", sv(&text)),
                    ("attributes", attrs),
                    ("unconstrained", Value::Bool(unconstrained)),
                ],
            ))
        }
        Some("index") | Some("lang") | Some("autonumber") => {
            let name = format_type.as_deref().unwrap_or("");
            let target = get(inline, "target").map(value_to_s).unwrap_or_default();
            let markup = converted_inline_markup(inline)?;
            Ok(adoc_model(
                "Inline::Macro",
                vec![
                    ("name", sv(name)),
                    ("target", sv(&target)),
                    ("text", sv(&markup)),
                ],
            ))
        }
        Some("anchor") => {
            let id = get(inline, "target").cloned().unwrap_or(Value::Null);
            Ok(adoc_model("Inline::Anchor", vec![("id", id)]))
        }
        Some("index-visible") | Some("index-concealed") | Some("concept") | Some("inherit") => {
            let name = format_type.as_deref().unwrap_or("");
            let markup = converted_inline_markup(inline)?;
            Ok(adoc_model(
                "Inline::Macro",
                vec![
                    ("name", sv(name)),
                    ("target", sv("")),
                    ("text", sv(&markup)),
                ],
            ))
        }
        Some("index-range") => {
            let target = get(inline, "target").map(value_to_s).unwrap_or_default();
            let markup = converted_inline_markup(inline)?;
            Ok(adoc_model(
                "Inline::Macro",
                vec![
                    ("name", sv("index-range")),
                    ("target", sv(&target)),
                    ("text", sv(&markup)),
                ],
            ))
        }
        _ => {
            let payload = inline_content_payload(inline)?;
            Ok(adoc_model("TextElement", vec![("content", payload)]))
        }
    }
}

trait PipeOk {
    fn pipe_ok(self) -> Result<Value, String>;
}
impl PipeOk for Value {
    fn pipe_ok(self) -> Result<Value, String> {
        Ok(self)
    }
}

fn inline_model(model: &str, inline: &Value, unconstrained: bool) -> Result<Value, String> {
    Ok(adoc_model(
        model,
        vec![
            ("content", inline_content_payload(inline)?),
            ("unconstrained", Value::Bool(unconstrained)),
        ],
    ))
}

fn swap_emphasis_nesting(inline: &Value, unconstrained: bool) -> Result<Option<Value>, String> {
    let children = inline_subtree(inline);
    if children.len() != 1 {
        return Ok(None);
    }
    let only = &children[0];
    if !type_of(only).map(is_core_inline_type).unwrap_or(false) {
        return Ok(None);
    }
    let inner_kids = inline_subtree(only);
    if !inner_kids.is_empty()
        && !inner_kids
            .iter()
            .all(|kid| matches!(type_of(kid), Some("TextContent") | Some("TextElement")))
    {
        return Ok(None);
    }
    let outer_type = match resolve_format_type(inline) {
        Some(t) => t,
        None => return Ok(None),
    };
    let inner_type = match resolve_format_type(only) {
        Some(t) => t,
        None => return Ok(None),
    };
    let is_emph = |t: &str| t == "bold" || t == "italic";
    if !is_emph(&outer_type) || outer_type == inner_type || !is_emph(&inner_type) {
        return Ok(None);
    }
    let model_name = |t: &str| {
        if t == "bold" {
            "Inline::Bold"
        } else {
            "Inline::Italic"
        }
    };
    let inner_content = if inner_kids.is_empty() {
        let c = get(only, "content").map(value_to_s).unwrap_or_default();
        sv(&c)
    } else {
        create_text_elements(&Value::Array(inner_kids))?
    };
    let inner = adoc_model(
        model_name(&outer_type),
        vec![
            ("content", inner_content),
            ("unconstrained", Value::Bool(false)),
        ],
    );
    let outer = adoc_model(
        model_name(&inner_type),
        vec![
            ("content", inner),
            ("unconstrained", Value::Bool(unconstrained)),
        ],
    );
    Ok(Some(outer))
}

/// The class list of a `span:class[text]` macro span: a SpanElement whose
/// element attributes are exactly one named `class` entry.
fn span_macro_class(inline: &Value) -> Option<String> {
    let entries = ruby_array(get(inline, "element_attributes"));
    if entries.len() != 1 {
        return None;
    }
    let attr = &entries[0];
    if get(attr, "name").and_then(Value::as_str) != Some("class") {
        return None;
    }
    Some(get(attr, "value").map(value_to_s).unwrap_or_default())
}

fn span_attribute_list(inline: &Value) -> Value {
    let entries = ruby_array(get(inline, "element_attributes"));
    if entries.is_empty() {
        return Value::Null;
    }
    let mut positional: Vec<Value> = Vec::new();
    let mut named_entries: Vec<(String, String)> = Vec::new();
    for attribute in entries {
        let name = get(&attribute, "name").map(value_to_s).unwrap_or_default();
        let value = get(&attribute, "value").map(value_to_s).unwrap_or_default();
        if name == "positional" {
            positional.push(adoc_model(
                "AttributeListAttribute",
                vec![("value", sv(&value))],
            ));
        } else {
            named_entries.push((name, value));
        }
    }
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for (name, value) in named_entries {
        if let Some(last) = groups.last_mut() {
            if last.0 == name {
                last.1.push(sv(&value));
                continue;
            }
        }
        groups.push((name, vec![sv(&value)]));
    }
    let named: Vec<Value> = groups
        .into_iter()
        .map(|(name, values)| {
            adoc_model(
                "NamedAttribute",
                vec![("name", sv(&name)), ("value", Value::Array(values))],
            )
        })
        .collect();
    attribute_list_value_raw(positional, named)
}

// ---------------------------------------------------------------------------
// Other CoreModel transformers
// ---------------------------------------------------------------------------

fn transform_image(image: &Value) -> Result<Value, String> {
    let inline = get(image, "inline").map(ruby_truthy).unwrap_or(false);
    let target = if inline {
        "Image::InlineImage"
    } else {
        "Image::BlockImage"
    };
    let line_break = if inline { sv("") } else { sv("\n") };
    Ok(adoc_model(
        target,
        vec![
            ("src", get(image, "src").cloned().unwrap_or(Value::Null)),
            ("alt", get(image, "alt").cloned().unwrap_or(Value::Null)),
            ("title", get(image, "title").cloned().unwrap_or(Value::Null)),
            (
                "caption",
                get(image, "caption").cloned().unwrap_or(Value::Null),
            ),
            ("width", get(image, "width").cloned().unwrap_or(Value::Null)),
            (
                "height",
                get(image, "height").cloned().unwrap_or(Value::Null),
            ),
            ("link", get(image, "link").cloned().unwrap_or(Value::Null)),
            ("role", get(image, "role").cloned().unwrap_or(Value::Null)),
            ("line_break", line_break),
        ],
    ))
}

fn transform_footnote(v: &Value) -> Result<Value, String> {
    let id = get(v, "id").cloned().unwrap_or(Value::Null);
    let content = get(v, "content").map(value_to_s).unwrap_or_default();
    Ok(adoc_model(
        "Inline::Footnote",
        vec![("id", id), ("text", sv(&content))],
    ))
}

fn transform_footnote_reference(v: &Value) -> Result<Value, String> {
    let id = get(v, "id").cloned().unwrap_or(Value::Null);
    Ok(adoc_model("Inline::Footnote", vec![("id", id)]))
}

fn transform_abbreviation(v: &Value) -> Result<Value, String> {
    let term = get(v, "term").map(value_to_s).unwrap_or_default();
    let mut content = term;
    if let Some(def) = get(v, "definition") {
        if ruby_truthy(def) {
            content.push_str(&format!(" ({})", value_to_s(def)));
        }
    }
    Ok(adoc_model("TextElement", vec![("content", sv(&content))]))
}

fn transform_term(v: &Value) -> Result<Value, String> {
    let text = get(v, "text").map(value_to_s).unwrap_or_default();
    let term_type = match get(v, "type") {
        Some(Value::Null) | None => "preferred".to_string(),
        Some(other) => value_to_s(other),
    };
    let lang = match get(v, "lang") {
        Some(Value::Null) | None => "en".to_string(),
        Some(other) => value_to_s(other),
    };
    Ok(adoc_model(
        "Term",
        vec![
            ("term", sv(&text)),
            ("type", sv(&term_type)),
            ("lang", sv(&lang)),
        ],
    ))
}

fn transform_bibliography(v: &Value) -> Result<Value, String> {
    let mut entries = Vec::new();
    for entry in ruby_array(get(v, "entries")) {
        entries.push(transform_bibliography_entry(&entry)?);
    }
    // The optional intro paragraph's inline runs (ceradoc/ceradoc-rs#78).
    let children = children_of(v);
    let content = if children.is_empty() {
        Value::Array(Vec::new())
    } else {
        create_text_elements(&Value::Array(children))?
    };
    Ok(adoc_model(
        "Bibliography",
        vec![
            ("id", get(v, "id").cloned().unwrap_or(Value::Null)),
            ("title", get(v, "title").cloned().unwrap_or(Value::Null)),
            ("content", content),
            ("entries", Value::Array(entries)),
        ],
    ))
}

fn transform_bibliography_entry(v: &Value) -> Result<Value, String> {
    let content = bibliography_entry_content(v)?;
    let ref_text = match get(v, "ref_text") {
        Some(Value::String(text)) => sv(text),
        Some(Value::Null) | None => {
            let children = children_of(v);
            sv(&children.iter().map(flat_text).collect::<String>())
        }
        Some(other) => other.clone(),
    };
    Ok(adoc_model(
        "BibliographyEntry",
        vec![
            (
                "anchor_name",
                get(v, "anchor_name").cloned().unwrap_or(Value::Null),
            ),
            (
                "document_id",
                get(v, "document_id").cloned().unwrap_or(Value::Null),
            ),
            ("ref_text", ref_text),
            ("content", content),
        ],
    ))
}

/// The AsciiDoc inline runs of a CoreModel bibliography entry: its
/// inline `children` (TextContent / InlineElement nodes), or its
/// `ref_text` wrapped as one plain TextElement when the entry carries
/// no children (#750).
fn bibliography_entry_content(v: &Value) -> Result<Value, String> {
    let children = children_of(v);
    if !children.is_empty() {
        return create_text_elements(&Value::Array(children));
    }
    let ref_text = match get(v, "ref_text") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => value_to_s(other),
    };
    if ref_text.is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    Ok(Value::Array(vec![adoc_model(
        "TextElement",
        vec![("content", sv(&ref_text))],
    )]))
}

fn transform_comment_line(v: &Value) -> Result<Value, String> {
    let text = get(v, "text").map(value_to_s).unwrap_or_default();
    Ok(adoc_model("CommentLine", vec![("text", sv(&text))]))
}

fn include_leveloffset_string(offset: &Value) -> String {
    let mode = get(offset, "mode").and_then(Value::as_str);
    let delta = get(offset, "delta").and_then(Value::as_i64).unwrap_or(0);
    match mode {
        Some("relative") => format!("{:+}", delta),
        Some("absolute") => delta.to_string(),
        _ => String::new(),
    }
}

fn transform_include_like(v: &Value, model: &str) -> Result<Value, String> {
    let path = get(v, "target").map(value_to_s).unwrap_or_default();
    let positional: Vec<String> = Vec::new();
    let mut named: Vec<(String, Vec<Value>)> = Vec::new();
    if let Some(options) = get(v, "options") {
        if options.is_object() {
            let tags_wildcard = get(options, "tags_wildcard")
                .map(ruby_truthy)
                .unwrap_or(false);
            let tags_inverted = get(options, "tags_inverted")
                .map(ruby_truthy)
                .unwrap_or(false);
            let tags = ruby_array(get(options, "tags"));
            if tags_wildcard {
                named.push(("tags".to_string(), vec![sv("*")]));
            } else if tags_inverted {
                named.push(("tags".to_string(), vec![sv("**")]));
            } else if !tags.is_empty() {
                let joined = tags.iter().map(value_to_s).collect::<Vec<_>>().join(";");
                named.push(("tags".to_string(), vec![sv(&joined)]));
            }
            if let Some(Value::String(lines)) = get(options, "lines_spec") {
                if !lines.is_empty() {
                    named.push(("lines".to_string(), vec![sv(lines)]));
                }
            }
            if let Some(lvl) = get(options, "leveloffset") {
                if !lvl.is_null() {
                    let s = include_leveloffset_string(lvl);
                    named.push(("leveloffset".to_string(), vec![sv(&s)]));
                }
            }
            if let Some(indent) = get(options, "indent") {
                if !indent.is_null() {
                    let s = value_to_s(indent);
                    if !s.is_empty() {
                        named.push(("indent".to_string(), vec![sv(&s)]));
                    }
                }
            }
            if let Some(Value::String(enc)) = get(options, "file_encoding") {
                if !enc.is_empty() {
                    named.push(("encoding".to_string(), vec![sv(enc)]));
                }
            }
        }
    }
    let attrs = attribute_list_value(positional, named);
    let line_break = get(v, "line_break").map(value_to_s).unwrap_or_default();
    Ok(adoc_model(
        model,
        vec![
            ("path", sv(&path)),
            ("attributes", attrs),
            ("line_break", sv(&line_break)),
        ],
    ))
}

fn transform_typed(v: &Value, t: &str) -> Result<Value, String> {
    match t {
        "DocumentElement" | "SectionElement" | "HeaderElement" | "PreambleElement"
        | "StructuralElement" => transform_structural_element(v),
        "ReviewerBlock" => transform_block(v),
        "AnnotationBlock" => transform_annotation(v),
        _ if is_core_block_type(t) => transform_block(v),
        "ListBlock" => transform_list(v, 1),
        "ListItem" => transform_list_item(v),
        "DefinitionList" => transform_definition_list(v, 1),
        "DefinitionItem" => transform_definition_item(v, 1),
        _ if is_core_inline_type(t) => transform_inline(v, None, 0),
        "Table" => transform_table(v),
        "Term" => transform_term(v),
        "Image" => transform_image(v),
        "Footnote" => transform_footnote(v),
        "FootnoteReference" => transform_footnote_reference(v),
        "Abbreviation" => transform_abbreviation(v),
        "Toc" => Ok(adoc_model("TextElement", vec![("content", sv("toc::[]"))])),
        "TocEntry" => {
            let title = get(v, "title").map(value_to_s).unwrap_or_default();
            Ok(adoc_model("TextElement", vec![("content", sv(&title))]))
        }
        "Bibliography" => transform_bibliography(v),
        "BibliographyEntry" => transform_bibliography_entry(v),
        "CommentLine" => transform_comment_line(v),
        "Embed" => transform_include_like(v, "Embed"),
        "Include" => transform_include_like(v, "Include"),
        _ => Ok(v.clone()),
    }
}

// ---------------------------------------------------------------------------
// Frontmatter YAML (CoreModel::FrontmatterBlock::Codec.to_yaml)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) enum FmVal {
    Str(String),
    Int(String),
    Float(String),
    Bool(bool),
    Null,
    Date(String),
    DateTime(String),
    Time(String),
    Symbol(String),
    Seq(Vec<FmVal>),
    Map(Vec<(String, FmVal)>),
}

fn fm_value_from(v: &Value) -> FmVal {
    if !v.is_object() || type_of(v) != Some("FrontmatterValue") {
        return FmVal::Null;
    }
    let value_type = get(v, "value_type").and_then(Value::as_str).unwrap_or("");
    match value_type {
        "string" => FmVal::Str(get(v, "string_value").map(value_to_s).unwrap_or_default()),
        "integer" => FmVal::Int(get(v, "integer_value").map(value_to_s).unwrap_or_default()),
        "float" => FmVal::Float(get(v, "float_value").map(value_to_s).unwrap_or_default()),
        "boolean" => FmVal::Bool(matches!(get(v, "boolean_value"), Some(Value::Bool(true)))),
        "date" => FmVal::Date(get(v, "date_value").map(value_to_s).unwrap_or_default()),
        "datetime" => FmVal::DateTime(get(v, "datetime_value").map(value_to_s).unwrap_or_default()),
        "time" => FmVal::Time(get(v, "time_value").map(value_to_s).unwrap_or_default()),
        "symbol" => FmVal::Symbol(get(v, "symbol_value").map(value_to_s).unwrap_or_default()),
        "nil" => FmVal::Null,
        "array" => {
            let items = ruby_array(get(v, "items"));
            FmVal::Seq(items.iter().map(fm_value_from).collect())
        }
        "map" => {
            let entries = ruby_array(get(v, "entries"));
            FmVal::Map(
                entries
                    .iter()
                    .map(|e| {
                        let key = get(e, "key").map(value_to_s).unwrap_or_default();
                        let val = get(e, "value").map(fm_value_from).unwrap_or(FmVal::Null);
                        (key, val)
                    })
                    .collect(),
            )
        }
        _ => FmVal::Null,
    }
}

pub(crate) fn core_frontmatter_to_yaml(block: &Value) -> Result<String, String> {
    let mut entries: Vec<(String, FmVal)> = Vec::new();
    if let Some(schema) = get(block, "schema") {
        if ruby_truthy(schema) {
            entries.push(("$schema".to_string(), FmVal::Str(value_to_s(schema))));
        }
    }
    for entry in ruby_array(get(block, "entries")) {
        let key = get(&entry, "key").map(value_to_s).unwrap_or_default();
        let value = get(&entry, "value")
            .map(fm_value_from)
            .unwrap_or(FmVal::Null);
        entries.push((key, value));
    }
    if entries.is_empty() {
        return Ok(String::new());
    }
    let mut out = String::new();
    emit_yaml_map(&entries, 0, false, &mut out)?;
    Ok(out)
}

fn is_yaml_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn yaml_token_like_non_string(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~"
    ) {
        return true;
    }
    if s.starts_with(':') && s.chars().count() > 1 {
        return true;
    }
    // Numeric-looking scalars (integer / float / sexagesimal) and dates/times.
    let signed = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    let numeric = !signed.is_empty()
        && signed
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '_' | ',' | '.' | 'e' | 'E' | ':'))
        && signed.chars().any(|c| c.is_ascii_digit())
        && {
            // Exclude strings like "1.2.3" that are not plain numbers? The
            // scanner would return string for those; approximate by requiring
            // one of the numeric recognizable shapes.
            let digits_only = signed.chars().all(|c| c.is_ascii_digit());
            digits_only || signed.chars().filter(|c| *c == '.').count() <= 1 || signed.contains(':')
        };
    if numeric {
        return true;
    }
    if s.len() >= 4
        && s.chars().take(4).all(|c| c.is_ascii_digit())
        && s.chars().nth(4) == Some('-')
    {
        return true;
    }
    if s.as_bytes().starts_with(b"0") {
        // 0-prefixed values that the scanner treats as octal
        if s.chars().any(|c| c == '8' || c == '9') {
            return true;
        }
    }
    false
}

fn yaml_plain_safe(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    if s.starts_with(' ') || s.ends_with(' ') {
        return false;
    }
    if s.contains('\n') || s.contains('\r') || s.contains('\t') {
        return false;
    }
    let first = s.chars().next().unwrap();
    if matches!(
        first,
        '-' | '?'
            | ':'
            | ','
            | '['
            | ']'
            | '{'
            | '}'
            | '#'
            | '&'
            | '*'
            | '!'
            | '|'
            | '>'
            | '\''
            | '"'
            | '%'
            | '@'
            | '`'
    ) {
        return false;
    }
    if s.contains(": ") || s.ends_with(':') {
        return false;
    }
    if s.contains(" #") {
        return false;
    }
    if s.chars().any(|c| c.is_control()) {
        return false;
    }
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum YamlStyle {
    Plain,
    Single,
    Double,
    Literal,
}

fn yaml_string_style(s: &str) -> YamlStyle {
    if s.contains('\n') && !s.ends_with('\n') {
        return YamlStyle::Literal;
    }
    if s == "<<" {
        return YamlStyle::Single;
    }
    if matches!(s, "y" | "Y" | "n" | "N") {
        return YamlStyle::Double;
    }
    if let Some(first) = s.chars().next() {
        if !is_yaml_word_char(first) && !s.contains('"') {
            return YamlStyle::Double;
        }
    }
    if yaml_token_like_non_string(s) {
        if s.chars().all(|c| c.is_ascii_digit()) && !s.starts_with('0') {
            // plain-looking integers from actual Integer are not String;
            // a String "123" is tokenized as Integer and single-quoted.
            return YamlStyle::Single;
        }
        return YamlStyle::Single;
    }
    if !yaml_plain_safe(s) {
        return YamlStyle::Single;
    }
    YamlStyle::Plain
}

fn yaml_quote_single(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn yaml_quote_double(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

fn current_column(out: &str) -> usize {
    match out.rfind('\n') {
        Some(i) => out[i + 1..].chars().count(),
        None => out.chars().count(),
    }
}

fn emit_plain(s: &str, cont_indent: usize, out: &mut String) {
    for c in s.chars() {
        if c == ' ' && current_column(out) > 80 {
            out.push('\n');
            out.push_str(&" ".repeat(cont_indent));
            continue;
        }
        out.push(c);
    }
}

fn format_time_for_yaml(value: &str) -> String {
    // Input comes from the wire (`2018-08-24T20:37:38+07:00`); Psych's
    // Time#strftime("%Y-%m-%d %H:%M:%S.%9N %:z") renders it with
    // nanoseconds and a colon offset (or " Z" for UTC).
    let (date, rest) = match value.split_once('T') {
        Some((d, r)) => (d, r),
        None => match value.split_once(' ') {
            Some((d, r)) => (d, r),
            None => return value.to_string(),
        },
    };
    let (time_part, offset_raw) = split_offset(rest);
    let (hms, frac) = match time_part.split_once('.') {
        Some((t, f)) => (t, f.to_string()),
        None => (time_part, String::new()),
    };
    let mut nanos = frac;
    while nanos.len() < 9 {
        nanos.push('0');
    }
    nanos.truncate(9);
    let offset = format_yaml_offset(offset_raw);
    format!("{} {}.{} {}", date, hms, nanos, offset)
}

fn split_offset(rest: &str) -> (&str, &str) {
    if let Some(stripped) = rest.strip_suffix('Z') {
        return (stripped, "Z");
    }
    // Find a + or - after the time part.
    let chars: Vec<char> = rest.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && (*c == '+' || *c == '-') {
            let byte_idx: usize = chars[..i].iter().map(|c| c.len_utf8()).sum();
            return (&rest[..byte_idx], &rest[byte_idx..]);
        }
    }
    (rest, "")
}

fn format_yaml_offset(offset: &str) -> String {
    if offset.is_empty() || offset == "Z" || offset == "+00:00" {
        if offset == "Z" {
            return "Z".to_string();
        }
        return "Z".to_string();
    }
    if offset.contains(':') {
        return offset.to_string();
    }
    if offset.len() == 5 && (offset.starts_with('+') || offset.starts_with('-')) {
        // +0700 -> +07:00
        let (sign, digits) = offset.split_at(1);
        return format!("{}:{}{}", sign, &digits[..2], &digits[2..]);
    }
    offset.to_string()
}

fn emit_yaml_scalar(val: &FmVal, cont_indent: usize, out: &mut String) -> Result<(), String> {
    match val {
        FmVal::Str(s) => match yaml_string_style(s) {
            YamlStyle::Plain => emit_plain(s, cont_indent, out),
            YamlStyle::Single => out.push_str(&yaml_quote_single(s)),
            YamlStyle::Double => out.push_str(&yaml_quote_double(s)),
            YamlStyle::Literal => {
                // Psych emits a strip block (`|-`) for a string that does
                // not end in a newline, and leaves blank lines unindented.
                out.push_str("|-\n");
                let inner_indent = cont_indent;
                for line in s.split('\n') {
                    if !line.is_empty() {
                        out.push_str(&" ".repeat(inner_indent));
                        out.push_str(line);
                    }
                    out.push('\n');
                }
                // the caller does not append a newline for literal
                return Ok(());
            }
        },
        FmVal::Int(s) | FmVal::Float(s) => out.push_str(s),
        FmVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        FmVal::Null => out.push('~'),
        FmVal::Date(s) => out.push_str(s),
        FmVal::Time(s) => out.push_str(&format_time_for_yaml(s)),
        FmVal::DateTime(s) => out.push_str(s),
        FmVal::Symbol(s) => {
            out.push(':');
            out.push_str(s);
        }
        FmVal::Seq(_) | FmVal::Map(_) => {
            return Err("nested collection not supported in scalar position".to_string())
        }
    }
    Ok(())
}

fn emit_yaml_value(val: &FmVal, key_indent: usize, out: &mut String) -> Result<(), String> {
    match val {
        FmVal::Map(entries) if !entries.is_empty() => {
            out.push('\n');
            emit_yaml_map(entries, key_indent + 2, false, out)?;
        }
        FmVal::Map(_) => out.push_str(" {}\n"),
        FmVal::Seq(items) if !items.is_empty() => {
            out.push('\n');
            emit_yaml_seq(items, key_indent, out)?;
        }
        FmVal::Seq(_) => out.push_str(" []\n"),
        scalar => {
            out.push(' ');
            emit_yaml_scalar(scalar, key_indent + 2, out)?;
            if !matches!(scalar, FmVal::Str(s) if yaml_string_style(s) == YamlStyle::Literal) {
                out.push('\n');
            }
        }
    }
    Ok(())
}

fn emit_yaml_key(key: &str, out: &mut String) -> Result<(), String> {
    // Keys are scalar strings in Psych's plain/fallback emission.
    let style = yaml_string_style(key);
    match style {
        YamlStyle::Plain => out.push_str(key),
        YamlStyle::Single => out.push_str(&yaml_quote_single(key)),
        YamlStyle::Double => out.push_str(&yaml_quote_double(key)),
        YamlStyle::Literal => out.push_str(&yaml_quote_single(key)),
    }
    Ok(())
}

fn emit_yaml_map(
    entries: &[(String, FmVal)],
    indent: usize,
    first_inline: bool,
    out: &mut String,
) -> Result<(), String> {
    for (i, (key, val)) in entries.iter().enumerate() {
        if !(i == 0 && first_inline) {
            out.push_str(&" ".repeat(indent));
        }
        emit_yaml_key(key, out)?;
        out.push(':');
        emit_yaml_value(val, indent, out)?;
    }
    Ok(())
}

fn emit_yaml_seq(items: &[FmVal], indent: usize, out: &mut String) -> Result<(), String> {
    for item in items {
        out.push_str(&" ".repeat(indent));
        out.push('-');
        match item {
            FmVal::Map(entries) if !entries.is_empty() => {
                out.push(' ');
                emit_yaml_map(entries, indent + 2, true, out)?;
            }
            FmVal::Map(_) => out.push_str(" {}\n"),
            FmVal::Seq(sub) if !sub.is_empty() => {
                out.push('\n');
                emit_yaml_seq(sub, indent + 2, out)?;
            }
            FmVal::Seq(_) => out.push_str(" []\n"),
            scalar => {
                out.push(' ');
                emit_yaml_scalar(scalar, indent + 2, out)?;
                if !matches!(scalar, FmVal::Str(s) if yaml_string_style(s) == YamlStyle::Literal) {
                    out.push('\n');
                }
            }
        }
    }
    Ok(())
}

/// Emit an ordered list of `(key, FmVal)` entries as the Psych-compatible
/// block map text (no leading `---` line) — the same emitter
/// `core_frontmatter_to_yaml` uses, shared with the CHAM frontmatter
/// serializer (`Ceradoc::Cham::Serializer` writes `YAML.dump(hash)`).
pub(crate) fn emit_yaml_map_to_string(entries: &[(String, FmVal)]) -> Result<String, String> {
    let mut out = String::new();
    emit_yaml_map(entries, 0, false, &mut out)?;
    Ok(out)
}
