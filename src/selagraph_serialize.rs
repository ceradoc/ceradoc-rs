//! Selagraph format-model JSON -> Selagraph text.
//!
//! The Rust port of `Ceradoc::Selagraph::Serializer` plus the two spelling
//! helpers it leans on — `Ceradoc::Selagraph::DeclarationList` (the
//! `key: value` items of a `[...]` block attribute line) and
//! `Ceradoc::Selagraph::Expression::Display` (the expression AST's canonical
//! source text). The rendering is byte-equal to the Ruby serializer's
//! canonical output, which is what the sealed round-trip corpus pins.
//!
//! The serializer takes the Selagraph MODEL, never CoreModel: turning
//! CoreModel back into Selagraph is `selagraph_core::from_core`'s job, and
//! the two concerns stay separate. An unknown node class is an `Err`, never
//! a silently accepted `to_s` — a missing serializer must fail loudly.

use serde_json::Value;

use crate::wire;

/// The reserved element-attribute name a verbatim `[...]` block attribute
/// line is carried under (`Ceradoc::Selagraph::BLOCK_ATTRIBUTE_KEY`).
pub const BLOCK_ATTRIBUTE_KEY: &str = "selagraph.block_attribute";

/// The declaration keys the Selagraph specification names
/// (`DeclarationList::KEYS`): `type:` types the block, `lang:`/`script:`
/// state its localization, `tag:` aligns a variant with the construct it
/// restates. Any other `key: value` item of a declaration list is an
/// undeclared declaration and is carried the same way.
const DECLARATION_KEYS: [&str; 4] = ["type", "lang", "script", "tag"];

/// A source term field name mapped to its canonical field name
/// (`TermFields::CANONICAL_NAMES`); `None` is an extra field. `term` is
/// skipped outright, not mapped.
fn canonical_term_field(name: &str) -> Option<&'static str> {
    match name {
        "r" | "anchor" => Some("r"),
        "alt" => Some("alt"),
        "deprecated" => Some("deprecated"),
        "domain" => Some("domain"),
        "def" | "definition" => Some("def"),
        "example" => Some("example"),
        "language" => Some("language"),
        "source" => Some("source"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Serialize a Selagraph format-model value (a `Document` or any single
/// node) to Selagraph text.
pub fn serialize_selagraph_model(model: &Value) -> Result<String, String> {
    match model {
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.push(serialize_node(item)?);
            }
            Ok(out.join(""))
        }
        value if is_model(value, "Document") => serialize_document(value),
        value if model_name(value).is_some() => serialize_node(value),
        other => Err(format!(
            "cannot serialize {} as Selagraph",
            summarize(other)
        )),
    }
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn model_name(v: &Value) -> Option<&str> {
    get(v, "model").and_then(Value::as_str)
}

fn is_model(v: &Value, name: &str) -> bool {
    model_name(v) == Some(name)
}

fn summarize(v: &Value) -> String {
    match v {
        Value::Null => "nil".to_string(),
        Value::String(s) => format!("String {s:?}"),
        Value::Object(_) => v.to_string(),
        other => format!("{other}"),
    }
}

/// Ruby `Object#to_s` for a JSON scalar (the `#{value}` interpolation).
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

fn text_field<'a>(v: &'a Value, key: &str) -> String {
    to_s(get(v, key))
}

fn items_of<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

/// Ruby truthiness of a JSON value (`nil` and `false` are falsy).
fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

/// Ruby `Array#compact.join(sep)` over a scalar field.
fn compact_join(parts: &[Option<String>], sep: &str) -> String {
    parts
        .iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join(sep)
}

fn opt_scalar(v: &Value, key: &str) -> Option<String> {
    match get(v, key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => Some(to_s(Some(other))),
    }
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

/// Ruby `String#strip` (ASCII whitespace + NUL).
fn ruby_strip(s: &str) -> String {
    s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
        .to_string()
}

/// Whether the model class declares the attribute (`attribute_exist?`).
fn attribute_exist(model: &str, attr: &str) -> bool {
    wire::has_attr("selagraph", model, attr)
}

// ---------------------------------------------------------------------------
// Document / block serialization
// ---------------------------------------------------------------------------

fn serialize_document(document: &Value) -> Result<String, String> {
    let mut out = String::new();
    let shebang = get(document, "shebang");
    if truthy(shebang) {
        out.push_str(&format!(
            "#!{}\n\n",
            shebang.map(|s| text_field(s, "text")).unwrap_or_default()
        ));
    }
    out.push_str(&serialize_siblings(items_of(document, "blocks"))?);
    Ok(out)
}

/// Sibling blocks are separated by a blank line, which is how the corpus
/// writes them and what keeps a heading's attribute block unambiguous.
fn serialize_siblings(blocks: &[Value]) -> Result<String, String> {
    let bodies: Vec<String> = blocks
        .iter()
        .map(|node| serialize_node(node).map(|body| ruby_chomp(&body)))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|body| !body.is_empty())
        .collect();
    if bodies.is_empty() {
        return Ok(String::new());
    }
    Ok(format!("{}\n", bodies.join("\n\n")))
}

fn serialize_children(blocks: &[Value]) -> Result<String, String> {
    serialize_siblings(blocks)
}

fn serialize_node(node: &Value) -> Result<String, String> {
    let body = serialize_body(node)?;
    Ok(attach_header(node, &body))
}

fn serialize_body(node: &Value) -> Result<String, String> {
    let Some(model) = model_name(node) else {
        return Err(format!(
            "cannot serialize {} as Selagraph",
            summarize(node)
        ));
    };
    match model {
        "Section" => serialize_section(node),
        "Paragraph" => Ok(format!("{}\n", serialize_inlines(items_of(node, "inlines"))?)),
        "Term" => serialize_term(node),
        "ReviewAnnotation" => serialize_review(node),
        "Admonition" => {
            let kind = opt_scalar(node, "admonition_type").ok_or_else(|| {
                format!("Selagraph Admonition without an admonition_type at {node}")
            })?;
            Ok(format!(
                "{}: {}\n",
                kind.to_uppercase(),
                text_field(node, "text")
            ))
        }
        "CommentLine" => Ok(format!("//{}", text_field(node, "text"))),
        "CommentBlock" => Ok(format!(
            "////\n{}\n////",
            comment_block_text(node)
        )),
        "Image" => Ok(format!(
            "image::{}[{}]",
            text_field(node, "target"),
            text_field(node, "attributes")
        )),
        "Table" => serialize_table(node),
        "List" => serialize_list(node),
        "Bibliography" => serialize_bibliography(node),
        "Definition" => Ok(format!(
            "{}:: {}\n",
            text_field(node, "term"),
            text_field(node, "definition")
        )),
        "DelimitedBlock" => serialize_delimited(node),
        "Insertion" => Ok(format!("<{}>", text_field(node, "target"))),
        "Interpolation" => Ok(format!("{{ {} }}", text_field(node, "path"))),
        "ModuleImport" => {
            let from = text_field(node, "from");
            if from.is_empty() {
                Ok(format!("use {}", text_field(node, "name")))
            } else {
                Ok(format!("use {} from \"{from}\"", text_field(node, "name")))
            }
        }
        "Preamble" => Ok(format!("`{}", text_field(node, "directive"))),
        "ModeDirective" => Ok(format!("mode: {}", text_field(node, "mode"))),
        "ModuleDeclaration" => serialize_module_declaration(node),
        "RuleDeclaration" => serialize_rule(node),
        "AssertStatement" => Ok(format!("assert {}\n", expression_source(node)?)),
        "Shebang" => Ok(format!("#!{}", text_field(node, "text"))),
        "Assignment" => Ok(format!(
            "{} = {}",
            text_field(node, "name"),
            text_field(node, "expression")
        )),
        "Attribute" => serialize_attribute(node),
        "DocumentAttribute" => {
            let value = opt_scalar(node, "value");
            match value {
                Some(value) => Ok(format!(":{}: {}", text_field(node, "key"), value)),
                None => Ok(format!(":{}:", text_field(node, "key"))),
            }
        }
        "MetadataBlock" => {
            let name = compact_join(
                &[opt_scalar(node, "namespace"), Some("meta".to_string())],
                ".",
            );
            serialize_brace_block(node, &name)
        }
        "ModuleConfig" => serialize_brace_block(node, &text_field(node, "module_name")),
        "TypedBlock" => serialize_typed_block(node),
        "MethodCall" => serialize_method_call(node),
        // Inline nodes share this entry point; `serialize_inline` errors for
        // anything genuinely unknown.
        _ => serialize_inline(node),
    }
}

fn comment_block_text(node: &Value) -> String {
    let lines = items_of(node, "lines");
    lines
        .iter()
        .map(|line| to_s(Some(line)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A `DelimitedBlock`'s body text (`Model::DelimitedBlock#text`).
fn delimited_text(node: &Value) -> String {
    comment_block_text(node)
}

fn attach_header(node: &Value, body: &str) -> String {
    let mut out = String::new();
    for anchor in items_of(node, "anchors") {
        out.push_str(&format!("[[{}]]\n", to_s(Some(anchor))));
    }
    for line in declaration_line(node) {
        out.push_str(&format!("[{line}]\n"));
    }
    for text in items_of(node, "block_attributes") {
        out.push_str(&format!("[{}]\n", to_s(Some(text))));
    }
    let title = get(node, "title");
    if truthy(title) && !is_model(node, "Section") {
        out.push_str(&format!(".{}\n", to_s(title)));
    }
    out.push_str(body);
    out
}

/// The declaration list of a node rebuilt from CoreModel, which has the
/// declarations as data and no verbatim block attribute line. A parsed node
/// keeps its line in `block_attributes`, so the declarations are not
/// written twice.
fn declaration_line(node: &Value) -> Vec<String> {
    let Some(model) = model_name(node) else {
        return vec![];
    };
    if !attribute_exist(model, "declarations") {
        return vec![];
    }
    let declarations = items_of(node, "declarations");
    if declarations.is_empty() {
        return vec![];
    }
    if items_of(node, "block_attributes")
        .iter()
        .any(|text| declaration_list_is(text))
    {
        return vec![];
    }
    vec![declaration_list_render(declarations)]
}

fn serialize_section(section: &Value) -> Result<String, String> {
    let mut out = String::new();
    // Level 0 is the document title, spelled the AsciiDoc way; a section
    // carries as many tildes as its level.
    let level = level_of(section);
    if level == 0 {
        out.push('=');
    } else {
        out.push_str(&"~".repeat(level));
    }
    let title = get(section, "title");
    if truthy(title) && !to_s(title).is_empty() {
        out.push_str(&format!(" {}", to_s(title)));
    }
    out.push('\n');
    let attributes = items_of(section, "attributes");
    for attribute in attributes {
        out.push_str(&serialize_attribute(attribute)?);
    }
    if !attributes.is_empty() {
        out.push('\n');
    }
    out.push_str(&serialize_children(items_of(section, "blocks"))?);
    Ok(out)
}

fn level_of(section: &Value) -> usize {
    match get(section, "level") {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0) as usize,
        Some(Value::String(s)) => s.trim().parse::<usize>().unwrap_or(0),
        _ => 0,
    }
}

fn serialize_attribute(attribute: &Value) -> Result<String, String> {
    let value = opt_scalar(attribute, "value");
    match value {
        Some(value) if !value.is_empty() => {
            Ok(format!("{}: {value}\n", text_field(attribute, "key")))
        }
        _ => Ok(format!("{}:\n", text_field(attribute, "key"))),
    }
}

fn serialize_field(field: &Value) -> Result<String, String> {
    let value = opt_scalar(field, "value");
    match value {
        Some(value) if !value.is_empty() => {
            Ok(format!("{}: {value}\n", text_field(field, "name")))
        }
        _ => Ok(format!("{}:\n", text_field(field, "name"))),
    }
}

fn serialize_term(term: &Value) -> Result<String, String> {
    let mut out = String::new();
    let anchor = opt_scalar(term, "anchor");
    let anchors = items_of(term, "anchors");
    if let Some(anchor) = &anchor {
        if !anchor.is_empty() && !anchors.iter().any(|a| to_s(Some(a)) == *anchor) {
            out.push_str(&format!("[[{anchor}]]\n"));
        }
    }
    out.push_str(&format!("~~~ {}\n", text_field(term, "text")));
    for (name, value) in term_fields(term) {
        match value {
            Some(value) if !value.is_empty() => out.push_str(&format!("{name}: {value}\n")),
            _ => out.push_str(&format!("{name}:\n")),
        }
    }
    let body = items_of(term, "body");
    if !body.is_empty() {
        out.push('\n');
        out.push_str(&serialize_children(body)?);
    }
    Ok(out)
}

/// The canonical field lines of a Selagraph term (`TermFields.of`). The
/// authored field order of `term.fields` leads, mapped to canonical names
/// and filled from the typed slots; any typed field the source lacked is
/// appended in canonical order. Both the serializer and the hub use this one
/// canonical list, so either spelling writes the same field lines and
/// re-reads to the same typed attributes.
pub fn term_fields(term: &Value) -> Vec<(String, Option<String>)> {
    let alternatives = match get(term, "alternatives") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| to_s(Some(item)))
            .collect::<Vec<_>>()
            .join(", "),
        None | Some(Value::Null) => String::new(),
        Some(other) => to_s(Some(other)),
    };
    let typed: Vec<(&str, Option<String>)> = vec![
        ("r", opt_scalar(term, "anchor")),
        ("alt", Some(alternatives)),
        ("deprecated", opt_scalar(term, "deprecated")),
        ("domain", opt_scalar(term, "domain")),
        ("def", opt_scalar(term, "definition")),
        ("example", opt_scalar(term, "example")),
        ("language", opt_scalar(term, "language")),
        ("source", opt_scalar(term, "source")),
    ];
    let mut fields: Vec<(String, Option<String>)> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    if attribute_exist("Term", "fields") {
        for field in items_of(term, "fields") {
            let raw = text_field(field, "name");
            if raw == BLOCK_ATTRIBUTE_KEY || raw == "term" {
                continue;
            }
            if let Some(canonical) = canonical_term_field(&raw) {
                if seen.contains(&canonical) {
                    continue;
                }
                seen.push(canonical);
                let typed_value = typed
                    .iter()
                    .find(|(name, _)| *name == canonical)
                    .and_then(|(_, value)| value.clone());
                let value = typed_value.or_else(|| opt_scalar(field, "value"));
                add_term_field(&mut fields, canonical, value);
            } else {
                add_term_field(&mut fields, &raw, opt_scalar(field, "value"));
            }
        }
    }
    for (name, value) in &typed {
        if seen.contains(name) {
            continue;
        }
        add_term_field(&mut fields, name, value.clone());
    }
    fields
}

/// `TermFields.add`: a nil or empty value writes no field line.
fn add_term_field(fields: &mut Vec<(String, Option<String>)>, name: &str, value: Option<String>) {
    if let Some(value) = value {
        if !value.is_empty() {
            fields.push((name.to_string(), Some(value)));
        }
    }
}

fn serialize_review(review: &Value) -> Result<String, String> {
    let mut out = String::from("review(");
    let mut parts = Vec::new();
    for argument in items_of(review, "arguments") {
        parts.push(serialize_argument(argument)?);
    }
    out.push_str(&parts.join(", "));
    out.push_str(") {\n");
    let mut bodies = Vec::new();
    for node in items_of(review, "body") {
        bodies.push(serialize_node(node)?);
    }
    out.push_str(&bodies.join("\n"));
    out.push_str("\n}\n");
    Ok(out)
}

fn serialize_argument(argument: &Value) -> Result<String, String> {
    let name = opt_scalar(argument, "name");
    let Some(name) = name else {
        return Ok(to_s(get(argument, "value")));
    };
    let body = items_of(argument, "body");
    if !body.is_empty() {
        Ok(format!(
            "{name} {{\n{}}}\n  }}",
            serialize_children(body)?
        ))
    } else {
        Ok(format!("{name}: {}", to_s(get(argument, "value"))))
    }
}

fn serialize_table(table: &Value) -> Result<String, String> {
    let mut out = String::from("|===\n");
    for row in items_of(table, "rows") {
        let mut cells = Vec::new();
        for cell in items_of(row, "cells") {
            cells.push(serialize_table_cell(cell));
        }
        out.push_str(&cells.join(" "));
        out.push('\n');
    }
    out.push_str("|===\n");
    Ok(out)
}

/// Every PSV cell begins with its own `|`; a span/alignment specifier sits
/// immediately before that `|` (`4+^| text`), so the two are one unit.
fn serialize_table_cell(cell: &Value) -> String {
    format!("{}| {}", to_s(get(cell, "format")), text_field(cell, "text"))
}

fn serialize_list(list: &Value) -> Result<String, String> {
    let marker = if truthy(get(list, "ordered")) {
        '.'
    } else {
        '*'
    };
    let mut out = String::new();
    for item in items_of(list, "items") {
        out.push_str(&format!(
            "{marker} {}\n",
            serialize_inlines(items_of(item, "inlines"))?
        ));
    }
    Ok(out)
}

fn serialize_bibliography(bibliography: &Value) -> Result<String, String> {
    let mut out = String::new();
    for entry in items_of(bibliography, "entries") {
        let id = compact_join(
            &[
                opt_scalar(entry, "anchor_name"),
                opt_scalar(entry, "document_id"),
            ],
            ",",
        );
        out.push_str(&format!(
            "* [[[{id}]]], {}\n",
            text_field(entry, "ref_text")
        ));
    }
    Ok(out)
}

/// A delimited block is written with its fence on both sides, whether its
/// body is line-verbatim (`----`, `====`) or markup (`~~~~`). A typed
/// block's field lines come first, at the head of the body, exactly as they
/// were authored.
fn serialize_delimited(block: &Value) -> Result<String, String> {
    let delimiter = text_field(block, "delimiter");
    let mut out = format!("{delimiter}\n");
    let fields = items_of(block, "fields");
    for field in fields {
        out.push_str(&serialize_field(field)?);
    }
    let blocks = items_of(block, "blocks");
    let text = delimited_text(block);
    let content = !blocks.is_empty() || !text.is_empty();
    if !fields.is_empty() && content {
        out.push('\n');
    }
    if !blocks.is_empty() {
        out.push_str(&serialize_children(blocks)?);
    } else if text.is_empty() {
        // An empty verbatim block keeps the blank line the corpus writes
        // between its fences; a block whose body is only field lines does
        // not add one.
        if fields.is_empty() {
            out.push('\n');
        }
    } else {
        out.push_str(&format!("{text}\n"));
    }
    out.push_str(&format!("{delimiter}\n"));
    Ok(out)
}

fn serialize_brace_block(block: &Value, name: &str) -> Result<String, String> {
    let mut out = format!("{name} {{\n");
    out.push_str(&serialize_entries(items_of(block, "entries"), 2)?);
    out.push_str("}\n");
    Ok(out)
}

fn serialize_entries(entries: &[Value], indent: usize) -> Result<String, String> {
    let pad = " ".repeat(indent);
    let mut out = String::new();
    for entry in entries {
        let children = items_of(entry, "entries");
        let key = text_field(entry, "key");
        let map_value = truthy(get(entry, "map_value"));
        if !children.is_empty() {
            let opener = if map_value {
                format!("{key}: {{")
            } else {
                format!("{key} {{")
            };
            out.push_str(&format!(
                "{pad}{opener}\n{}{pad}}}\n",
                serialize_entries(children, indent + 2)?
            ));
        } else if map_value {
            out.push_str(&format!("{pad}{key}: {{\n{pad}}}\n"));
        } else {
            let value = opt_scalar(entry, "value");
            match value {
                Some(value) if !value.is_empty() => out.push_str(&format!("{pad}{key}: {value}\n")),
                _ => out.push_str(&format!("{pad}{key}:\n")),
            }
        }
    }
    Ok(out)
}

/// Edition 5 typed brace block (`{ type: … }`; ceradoc-ruby#781). The type
/// line leads, the remaining entries follow at the block's own indentation,
/// then the body run verbatim (nested typed blocks and blank lines in source
/// order).
fn serialize_typed_block(block: &Value) -> Result<String, String> {
    let mut out = String::from("{\n");
    if truthy(get(block, "type_name")) {
        out.push_str(&format!("type: {}\n", text_field(block, "type_name")));
    }
    out.push_str(&serialize_entries(items_of(block, "entries"), 0)?);
    for item in items_of(block, "body") {
        if is_model(item, "TypedBlock") {
            out.push_str(&serialize_typed_block(item)?);
        } else if is_model(item, "Text") {
            out.push_str(&text_field(item, "text"));
            out.push('\n');
        } else {
            out.push_str(&ruby_chomp(&serialize_node(item)?));
            out.push('\n');
        }
    }
    out.push_str("}\n");
    Ok(out)
}

/// Edition 5 typed brace inline node (`{ type: … | … }`).
fn serialize_typed_node(node: &Value) -> Result<String, String> {
    let mut head = format!("type: {}", text_field(node, "type_name"));
    for field in items_of(node, "fields") {
        head.push_str(&format!(
            ", {}: {}",
            text_field(field, "name"),
            text_field(field, "value")
        ));
    }
    let mut body = text_field(node, "content");
    if body.is_empty() {
        body = serialize_inlines(items_of(node, "inlines"))?;
    }
    if body.is_empty() {
        Ok(format!("{{ {head} | }}"))
    } else {
        Ok(format!("{{ {head} | {body} }}"))
    }
}

fn serialize_method_call(call: &Value) -> Result<String, String> {
    let mut out = format!("{}(", text_field(call, "path"));
    let mut parts = Vec::new();
    for argument in items_of(call, "arguments") {
        parts.push(serialize_argument(argument)?);
    }
    out.push_str(&parts.join(", "));
    let close = opt_scalar(call, "close").unwrap_or_else(|| ")".to_string());
    out.push_str(&close);
    let body = items_of(call, "body");
    if !body.is_empty() {
        let mut bodies = Vec::new();
        for node in body {
            bodies.push(serialize_node(node)?);
        }
        out.push_str(&format!(" {{\n{}\n}}\n", bodies.join("\n")));
    } else {
        out.push('\n');
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Inline serialization
// ---------------------------------------------------------------------------

fn serialize_inlines(nodes: &[Value]) -> Result<String, String> {
    let mut out = String::new();
    for node in nodes {
        out.push_str(&serialize_inline(node)?);
    }
    Ok(out)
}

fn serialize_inline(node: &Value) -> Result<String, String> {
    let Some(model) = model_name(node) else {
        return Err(format!(
            "unknown Selagraph inline: {}",
            summarize(node)
        ));
    };
    match model {
        "Text" => Ok(text_field(node, "text")),
        "Interpolation" => Ok(format!("{{ {} }}", text_field(node, "path"))),
        "Insertion" => Ok(format!("<{}>", text_field(node, "target"))),
        "CrossReference" => {
            if opt_scalar(node, "style").as_deref() == Some("angle") {
                Ok(format!("<{}>", text_field(node, "target")))
            } else {
                Ok(format!("<<{}>>", text_field(node, "target")))
            }
        }
        "Stem" => Ok(format!(
            "{}:[{}]",
            text_field(node, "stem_type"),
            text_field(node, "content")
        )),
        "Footnote" => {
            let note_id = opt_scalar(node, "note_id");
            match note_id {
                Some(note_id) => Ok(format!(
                    "footnote:{note_id}[{}]",
                    text_field(node, "content")
                )),
                None => Ok(format!("footnote:[{}]", text_field(node, "content"))),
            }
        }
        "FootnoteReference" => {
            let content = opt_scalar(node, "content");
            match content {
                Some(content) => Ok(format!(
                    "footnoteref:[{},{}]",
                    text_field(node, "target"),
                    content
                )),
                None => Ok(format!("footnoteref:[{}]", text_field(node, "target"))),
            }
        }
        "RoleSpan" => Ok(format!(
            "[{}]#{}#",
            text_field(node, "role"),
            text_field(node, "text")
        )),
        "Entity" => Ok(format!("&{};", text_field(node, "name"))),
        "Escape" => Ok(format!("\\{}", text_field(node, "text"))),
        "Bold" => wrap(node, "*"),
        "Italic" => italic(node),
        "Monospace" => wrap(node, "`"),
        "Superscript" => wrap(node, "^"),
        "Subscript" => wrap(node, "~"),
        "Link" => Ok(to_s(get(node, "target"))),
        "TypedNode" => serialize_typed_node(node),
        other => Err(format!("unknown Selagraph inline: {other}")),
    }
}

fn wrap(node: &Value, marker: &str) -> Result<String, String> {
    let text = serialize_inlines(items_of(node, "children"))?;
    Ok(format!("{marker}{text}{marker}"))
}

/// Italic has two spellings and the grammar reads both, but only `__text__`
/// (unconstrained) reads back regardless of what it wraps: `_text_` refuses
/// a run that starts with an underscore or a space, or that holds an
/// underscore or a blank line. Writing the constrained form where it does not
/// apply shifts the pairing of an adjacent underscore run, so the delimiters
/// lose a character on every serialize pass and the output is never a fixed
/// point (ceradoc/ceradoc-ruby#733).
fn italic(node: &Value) -> Result<String, String> {
    let text = serialize_inlines(items_of(node, "children"))?;
    let marker = if constrained_italic(&text) {
        "_"
    } else {
        "__"
    };
    Ok(format!("{marker}{text}{marker}"))
}

fn constrained_italic(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('_')
        && !text.starts_with(' ')
        && !text.contains('_')
        && !text.contains("\n\n")
}

// ---------------------------------------------------------------------------
// Declaration lists (`Ceradoc::Selagraph::DeclarationList`)
// ---------------------------------------------------------------------------

/// Whether `name` is a declaration key the specification names. The hub
/// carries declarations and a typed block's field lines as element
/// attributes of the same node; this is how the way back tells one from the
/// other.
pub fn declaration_key_p(name: &str) -> bool {
    DECLARATION_KEYS.contains(&name)
}

/// True when the block attribute line carries at least one declaration. An
/// AsciiDoc-inherited attribute line (`[source,ruby]`, `[cols="<,^"]`)
/// carries none.
pub fn declaration_list_is(text: &Value) -> bool {
    !declaration_list_declarations(text).is_empty()
}

/// The declarations of a block attribute line, in source order, as
/// `key`/`value` pairs.
fn declaration_list_declarations(text: &Value) -> Vec<(String, String)> {
    declaration_list_items(text)
        .into_iter()
        .filter_map(|item| read_declaration(&item))
        .collect()
}

/// The items of a block attribute line that are not declarations — the
/// AsciiDoc-inherited styling channel (`source`, `ruby`, `cols="<,^"`), one
/// item per comma-separated entry.
pub fn declaration_list_attributes(text: &Value) -> Vec<String> {
    declaration_list_items(text)
        .into_iter()
        .filter(|item| read_declaration(item).is_none())
        .collect()
}

/// The canonical spelling of a declaration list.
fn declaration_list_render(declarations: &[Value]) -> String {
    declarations
        .iter()
        .map(|declaration| {
            render_entry(&text_field(declaration, "key"), opt_scalar(declaration, "value"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_entry(key: &str, value: Option<String>) -> String {
    match value {
        Some(value) if !value.is_empty() => format!("{key}: {value}"),
        _ => format!("{key}:"),
    }
}

/// Split a bracket attribute line on the commas that separate its items. A
/// comma inside a quoted AsciiDoc value (`cols="<,^,^"`) belongs to the
/// value, not to the item list.
fn declaration_list_items(text: &Value) -> Vec<String> {
    let source = to_s(Some(text));
    if ruby_strip(&source).is_empty() {
        return vec![];
    }
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for character in source.chars() {
        if let Some(active) = quote {
            current.push(character);
            if character == active {
                quote = None;
            }
        } else if character == '"' || character == '\'' {
            quote = Some(character);
            current.push(character);
        } else if character == ',' {
            items.push(ruby_strip(&current));
            current = String::new();
        } else {
            current.push(character);
        }
    }
    items.push(ruby_strip(&current));
    items.into_iter().filter(|i| !i.is_empty()).collect()
}

/// `DECLARATION = /\A\s*(#{NAME})\s*:\s*(.*)\z/m`, where `NAME` is `name`
/// or a dotted `module.name`.
fn read_declaration(item: &str) -> Option<(String, String)> {
    let trimmed = item.trim_start();
    let (name, rest) = split_dotted_name(trimmed)?;
    let rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\0');
    let rest = rest.strip_prefix(':')?;
    Some((name.to_string(), ruby_strip(rest)))
}

fn split_dotted_name(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    loop {
        let start = i;
        while i < bytes.len() && is_name_byte(bytes[i]) {
            i += 1;
        }
        if i == start {
            return None;
        }
        if i < bytes.len() && bytes[i] == b'.' {
            i += 1;
            continue;
        }
        return Some((&text[..i], &text[i..]));
    }
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

// ---------------------------------------------------------------------------
// Interpretive layer
// ---------------------------------------------------------------------------

fn serialize_module_declaration(node: &Value) -> Result<String, String> {
    let mut out = format!("module {} {{\n", text_field(node, "name"));
    for kind in items_of(node, "types") {
        out.push_str(&format!("  {}\n", serialize_type_declaration(kind)));
    }
    for meta in items_of(node, "metas") {
        out.push_str(&format!(
            "  {}\n",
            serialize_meta_declaration(meta)?
        ));
    }
    for function in items_of(node, "functions") {
        out.push_str(&format!(
            "  {}\n",
            serialize_function_declaration(function)
        ));
    }
    out.push_str("}\n");
    Ok(out)
}

fn serialize_type_declaration(node: &Value) -> String {
    let properties = type_properties(node);
    let mut out = format!("type {}", text_field(node, "name"));
    let extends = opt_scalar(node, "extends");
    if let Some(extends) = extends {
        if !extends.is_empty() {
            out.push_str(&format!(" extends {extends}"));
        }
    }
    if properties.is_empty() {
        out.push_str(" {}");
    } else {
        out.push_str(&format!(" {{ {} }}", properties.join(", ")));
    }
    out
}

fn type_properties(node: &Value) -> Vec<String> {
    let mut properties = Vec::new();
    let requires = items_of(node, "requires");
    if !requires.is_empty() {
        properties.push(format!(
            "requires: {}",
            requires
                .iter()
                .map(|r| to_s(Some(r)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let allows = items_of(node, "allows");
    if !allows.is_empty() {
        properties.push(format!(
            "allows: [{}]",
            allows
                .iter()
                .map(|a| to_s(Some(a)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Some(title_mode) = opt_scalar(node, "title_mode") {
        properties.push(format!("title: {title_mode}"));
    }
    properties
}

fn serialize_meta_declaration(node: &Value) -> Result<String, String> {
    let fields: Vec<String> = items_of(node, "fields")
        .iter()
        .map(|field| {
            format!(
                "{}: {}",
                text_field(field, "name"),
                text_field(field, "type")
            )
        })
        .collect();
    if fields.is_empty() {
        Ok(format!("meta {} {{}}", text_field(node, "name")))
    } else {
        Ok(format!(
            "meta {} {{ {} }}",
            text_field(node, "name"),
            fields.join(", ")
        ))
    }
}

fn serialize_function_declaration(node: &Value) -> String {
    let params: Vec<String> = items_of(node, "params")
        .iter()
        .map(|param| {
            format!(
                "{}: {}",
                text_field(param, "name"),
                text_field(param, "type")
            )
        })
        .collect();
    format!(
        "fn {}({}) -> {}",
        text_field(node, "name"),
        params.join(", "),
        text_field(node, "result")
    )
}

fn serialize_rule(node: &Value) -> Result<String, String> {
    let mut lines = Vec::new();
    for expression in items_of(node, "expressions") {
        lines.push(expression_display(expression)?);
    }
    if lines.is_empty() {
        lines = text_field(node, "source")
            .split('\n')
            .map(str::to_string)
            .collect();
    }
    let depth = opt_scalar(node, "depth");
    let mut out = match depth {
        Some(depth) if !depth.is_empty() => {
            format!("rule {} depth: {} {{\n", text_field(node, "name"), depth)
        }
        _ => format!("rule {} {{\n", text_field(node, "name")),
    };
    for line in &lines {
        out.push_str(&format!("  {line}\n"));
    }
    out.push_str("}\n");
    Ok(out)
}

fn expression_source(node: &Value) -> Result<String, String> {
    match get(node, "expression") {
        Some(expression) if !expression.is_null() => expression_display(expression),
        _ => Ok(text_field(node, "source")),
    }
}

// ---------------------------------------------------------------------------
// Expression display (`Ceradoc::Selagraph::Expression::Display`)
// ---------------------------------------------------------------------------

/// Expression AST -> canonical source text. The rendering is stable:
/// parsing the rendered text yields the same AST, so an expression survives
/// the round trip through CoreModel as source.
pub fn expression_display(node: &Value) -> Result<String, String> {
    if node.is_null() {
        return Ok(String::new());
    }
    let Some(model) = model_name(node) else {
        return Err(format!("cannot render {} as an expression", summarize(node)));
    };
    match model {
        "LiteralExpression" => Ok(render_literal(node)),
        "PathExpression" => Ok(render_path(node)?),
        "BinaryExpression" => Ok(format!(
            "{} {} {}",
            operand(get(node, "left"))?,
            text_field(node, "operator"),
            operand(get(node, "right"))?
        )),
        "UnaryExpression" => Ok(format!("not {}", operand(get(node, "operand"))?)),
        "CallExpression" => {
            let mut arguments = Vec::new();
            for argument in items_of(node, "arguments") {
                arguments.push(expression_display(argument)?);
            }
            Ok(format!(
                "{}({})",
                text_field(node, "name"),
                arguments.join(", ")
            ))
        }
        "ListExpression" => {
            let mut items = Vec::new();
            for item in items_of(node, "items") {
                items.push(expression_display(item)?);
            }
            Ok(format!("[{}]", items.join(", ")))
        }
        "ForExpression" => {
            let mut out = format!(
                "for {} in {}",
                text_field(node, "variable"),
                operand(get(node, "source"))?
            );
            if let Some(where_clause) = get(node, "where") {
                if !where_clause.is_null() {
                    out.push_str(&format!(" where {}", expression_display(where_clause)?));
                }
            }
            let mut body = Vec::new();
            for expression in items_of(node, "body") {
                body.push(expression_display(expression)?);
            }
            out.push_str(&format!(" {{ {} }}", body.join("; ")));
            Ok(out)
        }
        other => Err(format!("cannot render {other} as an expression")),
    }
}

fn render_literal(node: &Value) -> String {
    match opt_scalar(node, "literal_type").as_deref() {
        Some("string") => quote(&text_field(node, "value")),
        Some("nil") => "nil".to_string(),
        _ => text_field(node, "value"),
    }
}

fn quote(value: &str) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    format!("\"{escaped}\"")
}

fn render_path(node: &Value) -> Result<String, String> {
    let mut steps = Vec::new();
    for step in items_of(node, "steps") {
        steps.push(render_step(step)?);
    }
    Ok(steps.join("."))
}

fn render_step(step: &Value) -> Result<String, String> {
    let mut predicates = String::new();
    for predicate in items_of(step, "predicates") {
        predicates.push_str(&format!("[{}]", expression_display(predicate)?));
    }
    Ok(format!("{}{predicates}", text_field(step, "name")))
}

/// A nested operand that needs its own parentheses to keep the same parse.
fn operand(node: Option<&Value>) -> Result<String, String> {
    let Some(node) = node else {
        return Ok(String::new());
    };
    if node.is_null() {
        return Ok(String::new());
    }
    let parenthesised = matches!(
        model_name(node),
        Some("BinaryExpression") | Some("UnaryExpression") | Some("ForExpression")
    );
    let rendered = expression_display(node)?;
    if parenthesised {
        Ok(format!("({rendered})"))
    } else {
        Ok(rendered)
    }
}
