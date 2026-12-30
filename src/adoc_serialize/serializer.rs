//! Port of the Ruby `Ceradoc::AsciiDoc::Serializer` pipeline:
//! AsciiDoc format-model JSON -> AsciiDoc text.

use super::*;
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Ctx {
    pub last_element: bool,
}

impl Default for Ctx {
    fn default() -> Self {
        Ctx { last_element: false }
    }
}

impl Ctx {
    fn for_child(&self, index: usize, total: usize) -> Ctx {
        Ctx {
            last_element: index + 1 == total,
        }
    }
}

/// Serialize an AsciiDoc format-model wire JSON value to AsciiDoc text.
pub fn serialize_adoc_model(format_model: &Value) -> Result<String, String> {
    serialize_child(format_model, &Ctx::default())
}

// ---------------------------------------------------------------------------
// Dispatch / generic content writers
// ---------------------------------------------------------------------------

fn serialize_child(v: &Value, ctx: &Ctx) -> Result<String, String> {
    match v {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        Value::Object(_) => {
            let model = model_of(v)
                .ok_or_else(|| format!("unknown AsciiDoc model value: {v}"))?
                .to_string();
            serialize_model(v, &model, ctx)
        }
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&serialize_child(item, ctx)?);
            }
            Ok(out)
        }
        other => Ok(value_to_s(other)),
    }
}

/// `Serializers::Base#serialize_children`
fn serialize_children(v: &Value, ctx: &Ctx) -> Result<String, String> {
    match v {
        Value::Null => Ok(String::new()),
        Value::Array(items) => {
            if items.is_empty() {
                return Ok(String::new());
            }
            let total = items.len();
            let mut out = String::new();
            for (i, item) in items.iter().enumerate() {
                out.push_str(&serialize_child(item, &ctx.for_child(i, total))?);
            }
            Ok(out)
        }
        other => serialize_child(other, ctx),
    }
}

/// `Serializers::Base#serialize_content` (default context for children).
fn serialize_content(v: &Value) -> Result<String, String> {
    match v {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&serialize_content(item)?);
            }
            Ok(out)
        }
        Value::Object(_) => {
            let model = model_of(v)
                .ok_or_else(|| format!("cannot serialize content value: {v}"))?;
            serialize_model(v, model, &Ctx::default())
        }
        other => Ok(value_to_s(other)),
    }
}

/// `Serializers::Base#serialize_block_stream` boundary normalization.
fn normalize_boundary(acc: &str, chunk: &str) -> String {
    if acc.is_empty() {
        return chunk.to_string();
    }
    let trailing = acc.chars().rev().take_while(|c| *c == '\n').count();
    let leading = chunk.chars().take_while(|c| *c == '\n').count();
    if trailing == 0 || leading == 0 || trailing + leading <= 2 {
        return chunk.to_string();
    }
    chunk[leading..].to_string()
}

fn serialize_block_stream(v: &Value, ctx: &Ctx) -> Result<String, String> {
    match v {
        Value::Null => Ok(String::new()),
        Value::Array(items) => {
            if items.is_empty() {
                return Ok(String::new());
            }
            let total = items.len();
            let mut acc = String::new();
            for (i, item) in items.iter().enumerate() {
                let chunk = serialize_child(item, &ctx.for_child(i, total))?;
                acc.push_str(&normalize_boundary(&acc, &chunk));
            }
            Ok(acc)
        }
        other => serialize_child(other, ctx),
    }
}

fn serialize_model(v: &Value, model: &str, ctx: &Ctx) -> Result<String, String> {
    match model {
        "Document" => serialize_document(v, ctx),
        "Section" => serialize_section(v, ctx),
        "Paragraph" => serialize_paragraph(v, ctx),
        "Header" => serialize_header(v, ctx),
        "Title" => serialize_title(v, ctx),
        "TextElement" => serialize_text_element(v),
        "Highlight" => serialize_adoc_highlight(v),
        "Admonition" => serialize_admonition(v),
        "CommentBlock" => Ok(serialize_comment_block(v)),
        "CommentLine" => Ok(serialize_comment_line(v)),
        "DocumentAttributes" => serialize_document_attributes(v),
        "Attribute" => Ok(serialize_attribute(v)),
        "AttributeList" | "Image::Core::AttributeList" | "Image::BlockImage::AttributeList" => {
            Ok(render_attribute_list(v, true, ctx))
        }
        "AttributeListAttribute" => Ok(serialize_attribute_list_attribute(v)),
        "NamedAttribute" => Ok(serialize_named_attribute(v)),
        "Include" => serialize_directive(v, "include"),
        "Embed" => serialize_directive(v, "embed"),
        "LineBreak" => Ok(attr_string(v, "line_break")),
        "Term" => Ok(serialize_term(v)),
        "Table" => serialize_table(v, ctx),
        "TableRow" => serialize_table_row(v),
        "TableCell" => serialize_table_cell(v, ctx),
        "Author" => Ok(serialize_author(v)),
        "Revision" => Ok(serialize_revision(v)),
        "ReviewerNote" => serialize_reviewer_note(v),
        "Tag" => Ok(serialize_tag(v)),
        "Audio" => serialize_audio_video(v, "audio"),
        "Video" => serialize_audio_video(v, "video"),
        "Bibliography" => serialize_bibliography(v),
        "BibliographyEntry" => Ok(serialize_bibliography_entry(v)),
        "Break::ThematicBreak" => Ok("\n* * *\n".to_string()),
        "Break::PageBreak" => Ok("\n<<<\n".to_string()),
        "Block::Core" | "Block::Example" | "Block::Literal" | "Block::Pass" | "Block::Quote"
        | "Block::ReviewerComment" | "Block::Open" => serialize_block(v, BlockKind::Core),
        "Block::Listing" => serialize_block(v, BlockKind::Listing),
        "Block::SourceCode" => serialize_block(v, BlockKind::SourceCode),
        "Block::Side" => serialize_block(v, BlockKind::Side),
        "List::Unordered" => serialize_list_core(v, false),
        "List::Ordered" => serialize_list_core(v, true),
        "List::Core" => serialize_list_core(v, false),
        "List::Definition" => serialize_list_definition(v),
        "List::DefinitionItem" => serialize_definition_item(v, None, &Ctx::default()),
        "List::Item" => serialize_list_item(v),
        "Image::BlockImage" | "Image::InlineImage" | "Image::Core" => serialize_image(v, model),
        "Inline::Bold" => Ok(wrap_to_adoc(
            v, "*", "*", &['*'], Some("**"), "content", true, true,
        )),
        "Inline::Italic" => Ok(wrap_to_adoc(
            v, "_", "_", &['_'], Some("__"), "content", true, true,
        )),
        "Inline::Monospace" => Ok(wrap_to_adoc(
            v, "`", "`", &['`'], Some("``"), "content", true, true,
        )),
        "Inline::Highlight" => Ok(wrap_to_adoc(
            v, "#", "#", &['#'], Some("##"), "content", true, false,
        )),
        "Inline::Subscript" => Ok(wrap_to_adoc(
            v, "~", "~", &['~'], Some("~~"), "content", false, false,
        )),
        "Inline::Superscript" => Ok(wrap_to_adoc(v, "^", "^", &[], None, "content", false, false)),
        "Inline::Passthrough" => Ok(wrap_to_adoc(v, "+++", "+++", &[], None, "content", false, false)),
        "Inline::Small" => Ok(wrap_to_adoc(v, "[.small]#", "#", &[], None, "text", false, false)),
        "Inline::Underline" => Ok(wrap_to_adoc(
            v,
            "[.underline]#",
            "#",
            &[],
            None,
            "text",
            false,
            false,
        )),
        "Inline::Strikethrough" => serialize_strikethrough(v),
        "Inline::Quotation" => serialize_quotation(v),
        "Inline::Span" => Ok(serialize_span(v)),
        "Inline::Macro" => Ok(serialize_macro(v)),
        "Inline::Link" => Ok(serialize_link(v)),
        "Inline::CrossReference" => serialize_cross_reference(v),
        "Inline::Citation" => Ok(crate::citation::format_from_model(v)),
        "Inline::Footnote" => Ok(serialize_footnote(v)),
        "Inline::Stem" => serialize_stem(v),
        "Inline::AttributeReference" => Ok(format!("{{{}}}", attr_string(v, "name"))),
        "Inline::HardLineBreak" => Ok(" +\n".to_string()),
        "Inline::Anchor" => Ok(format!("[[{}]]", attr_string(v, "id"))),
        other if other.ends_with("AttributeList") => Ok(render_attribute_list(v, true, ctx)),
        other => Err(format!("no AsciiDoc serializer for model {other}")),
    }
}

// ---------------------------------------------------------------------------
// Document / structural
// ---------------------------------------------------------------------------

fn default_header_value() -> Value {
    json!({
        "model": "Header",
        "title": {"model": "Title", "content": "", "line_break": "\n"},
        "author": null,
        "revision": null
    })
}

fn title_to_s(v: &Value) -> Result<String, String> {
    match get(v, "content") {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Array(items)) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&ruby_to_s(item)?);
            }
            Ok(out)
        }
        Some(other) => ruby_to_s(other),
    }
}

fn ruby_to_s(v: &Value) -> Result<String, String> {
    match v {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&ruby_to_s(item)?);
            }
            Ok(out)
        }
        Value::Bool(b) => Ok(b.to_string()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Object(_) => match model_of(v) {
            Some("TextElement") => text_element_to_s(v),
            Some("Title") => title_to_s(v),
            _ => Ok(String::new()),
        },
    }
}

fn text_element_to_s(v: &Value) -> Result<String, String> {
    match attr_value(v, "content") {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&text_element_element_to_s(&item)?);
            }
            Ok(out)
        }
        Value::Object(_) => ruby_to_s(v),
        other => Ok(value_to_s(&other)),
    }
}

fn text_element_element_to_s(v: &Value) -> Result<String, String> {
    match v {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&text_element_element_to_s(item)?);
            }
            Ok(out)
        }
        Value::Object(_) => match model_of(v) {
            Some("TextElement") => text_element_to_s(v),
            Some(m) => serialize_model(v, m, &Ctx::default()),
            None => Ok(String::new()),
        },
        other => Ok(value_to_s(other)),
    }
}

fn serialize_document(v: &Value, ctx: &Ctx) -> Result<String, String> {
    let mut parts = String::new();

    // Frontmatter prefix.
    if let Some(Value::String(fm)) = get(v, "frontmatter") {
        if !ruby_strip(fm).is_empty() {
            parts.push_str(&format!("---\n{}\n---\n\n", ruby_chomp(fm)));
        } else {
            // An empty block still writes its delimiters, otherwise the
            // re-parse loses the block (ceradoc-ruby#723).
            parts.push_str("---\n---\n\n");
        }
    }

    let sections = attr_array(v, "sections");

    let header: Option<Value> = match get(v, "header") {
        None => Some(default_header_value()),
        Some(Value::Null) => None,
        Some(other) => Some(other.clone()),
    };
    let header_truthy = header.is_some();

    let header_title_nonempty = match &header {
        None => false,
        Some(h) => match get(h, "title") {
            None | Some(Value::Null) => false,
            Some(t) => !ruby_to_s(t)?.is_empty(),
        },
    };

    if !sections.is_empty() && !header_truthy {
        parts.push('\n');
    }

    if header_title_nonempty {
        let header_val = header.as_ref().unwrap();
        parts.push_str(&serialize_child(header_val, ctx)?);
    }

    // document_attributes: serialize only when present with non-empty data.
    if let Some(Value::Object(_)) = get(v, "document_attributes") {
        let attrs = get(v, "document_attributes").unwrap();
        let data = get(attrs, "data");
        if let Some(Value::Array(items)) = data {
            if !items.is_empty() {
                parts.push_str(&serialize_child(attrs, ctx)?);
            }
        }
    }

    if !sections.is_empty() {
        let total = sections.len();
        let mut acc = String::new();
        for (i, section) in sections.iter().enumerate() {
            let chunk = serialize_child(section, &ctx.for_child(i, total))?;
            acc.push_str(&normalize_boundary(&acc, &chunk));
        }
        parts.push_str(&acc);
    }

    if header_title_nonempty {
        let trimmed = parts.trim_start_matches('\n').to_string();
        return Ok(trimmed);
    }
    Ok(parts)
}

fn serialize_section(v: &Value, ctx: &Ctx) -> Result<String, String> {
    let mut parts = String::new();
    parts.push('\n');

    if let Some(anchor) = anchor_of(v) {
        let rendered = serialize_child(&Value::String(anchor), ctx)?;
        parts.push_str(&format!("{}\n", rendered));
    }

    let attrs = attr_array(v, "attrs");
    if !attrs.is_empty() {
        let mut rendered = Vec::new();
        for a in &attrs {
            rendered.push(serialize_child(a, ctx)?);
        }
        parts.push_str(&format!("{}\n", rendered.join(",")));
    }

    if let Some(Value::Object(_)) = get(v, "attribute_list") {
        let al = get(v, "attribute_list").unwrap();
        if !attribute_list_empty(al) {
            let rendered = serialize_child(al, ctx)?;
            parts.push_str(&format!("{}\n", rendered));
        }
    } else if let Some(Value::String(s)) = get(v, "attribute_list") {
        if !s.is_empty() {
            parts.push_str(&format!("{}\n", s));
        }
    }

    if let Some(Value::Object(_)) = get(v, "title") {
        parts.push_str(&serialize_child(get(v, "title").unwrap(), ctx)?);
    } else if let Some(Value::String(s)) = get(v, "title") {
        parts.push_str(&serialize_child(&Value::String(s.clone()), ctx)?);
    }

    let contents_val = get(v, "contents").cloned().unwrap_or(Value::Null);
    let mut content_str = serialize_block_stream(&contents_val, ctx)?;
    if content_str.starts_with(" +\n") {
        content_str = format!("&nbsp;{}", content_str);
    }
    parts.push_str(&content_str);

    let sections_val = get(v, "sections").cloned().unwrap_or(Value::Null);
    parts.push_str(&serialize_block_stream(&sections_val, ctx)?);
    parts.push('\n');
    Ok(parts)
}

fn serialize_title(v: &Value, ctx: &Ctx) -> Result<String, String> {
    let mut out = String::new();
    if let Some(anchor) = anchor_of(v) {
        let rendered = serialize_child(&Value::String(anchor), ctx)?;
        out.push_str(&format!("{}\n", rendered));
    }
    let content = get(v, "content").cloned().unwrap_or(Value::Null);
    let rendered_content = serialize_children(&content, ctx)?;

    let style = attr_opt_string(v, "style");
    let level_int = attr_i64(v, "level_int");
    let line_break = attr_string(v, "line_break");

    if style.as_deref() == Some("atx") {
        let n = level_int.unwrap_or(0) + 1;
        let markers = "#".repeat(n.max(0) as usize);
        out.push_str(&format!("{} {}{}", markers, rendered_content, line_break));
        return Ok(out);
    }

    let level_str = match level_int {
        None => String::new(),
        Some(l) if l <= 5 => "=".repeat((l + 1).max(0) as usize),
        Some(_) => "======".to_string(),
    };
    let style_str = match level_int {
        None => String::new(),
        Some(l) => {
            let mut styles: Vec<String> = Vec::new();
            if let Some(s) = &style {
                if s != "atx" {
                    styles.push(s.clone());
                }
            }
            if l > 5 {
                styles.push(format!("level={}", l));
            }
            if styles.is_empty() {
                String::new()
            } else {
                format!("[{}]\n", styles.join(","))
            }
        }
    };
    out.push_str(&style_str);
    out.push_str(&level_str);
    out.push(' ');
    out.push_str(&rendered_content);
    out.push_str(&line_break);
    Ok(out)
}

fn serialize_header(v: &Value, _ctx: &Ctx) -> Result<String, String> {
    let mut out = String::new();
    // id line: format '[[%s]]', when present
    let id = attr_value(v, "id");
    if !empty_value(&id) {
        out.push_str(&format!("[[{}]]\n", value_to_s(&id)));
    }
    // title line: format '= %s' (no when guard)
    let title = attr_value(v, "title");
    let title_s = ruby_to_s(&title)?;
    out.push_str(&format!("= {}\n", title_s));
    // author: render :adoc, newline: false
    let author = attr_value(v, "author");
    if !empty_value(&author) {
        out.push_str(&serialize_child(&author, &Ctx::default())?);
    }
    let revision = attr_value(v, "revision");
    if !empty_value(&revision) {
        out.push_str(&serialize_child(&revision, &Ctx::default())?);
    }
    Ok(out)
}

fn serialize_paragraph(v: &Value, ctx: &Ctx) -> Result<String, String> {
    let mut out = String::new();
    let single_line = attr_bool(v, "tdsinglepara");

    // title line: format '.%s', render :child, when :present
    let title_val = attr_value(v, "title");
    if !empty_value(&title_val) {
        let rendered = serialize_child(&title_val, ctx)?;
        out.push_str(&format!(".{}\n", rendered));
    }

    // anchor line: render :anchor, newline: false
    let id_val = attr_value(v, "id");
    let id_ok = match &id_val {
        Value::Null => false,
        other => !value_to_s(other).is_empty(),
    };
    if id_ok {
        if let Some(anchor) = anchor_of(v) {
            let anchor_str = serialize_child(&Value::String(anchor), ctx)?;
            if !anchor_str.is_empty() {
                out.push_str(&anchor_str);
                out.push('\n');
            }
        }
    }

    // attributes line: render :adoc, when :present, unless_single_line
    if !single_line {
        let attributes = attr_value(v, "attributes");
        if !empty_value(&attributes) {
            let rendered = serialize_child(&attributes, ctx)?;
            out.push_str(&rendered);
            out.push('\n');
        }
    }

    // content line
    let content = attr_value(v, "content");
    let mut text = serialize_content(&content)?;
    // A paragraph line starting with `=` markers is read back as a section
    // title (ceradoc-ruby#720). Escape the first `=` so the text stays a
    // paragraph; `\=` is the AsciiDoc one-character escape.
    if text.starts_with('=') {
        text.insert(0, '\\');
    }
    out.push_str(&text);

    // spacing policy :paragraph
    if single_line || ctx.last_element {
        return Ok(out);
    }
    let trailing = attr_value(v, "trailing_newlines");
    match trailing {
        Value::Null => {
            if !out.ends_with("\n\n") {
                out = format!("{}\n\n", ruby_chomp(&out));
            }
        }
        other => out.push_str(&value_to_s(&other)),
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Text / inline
// ---------------------------------------------------------------------------

fn serialize_text_element(v: &Value) -> Result<String, String> {
    let mut result = String::new();
    if let Some(idv) = get(v, "id") {
        if ruby_truthy(idv) {
            result.push_str(&format!("[[{}]] ", value_to_s(idv)));
        }
    }
    let content_val = attr_value(v, "content");
    let mut content = serialize_content(&content_val)?;
    let plain = match &content_val {
        Value::String(_) => true,
        Value::Array(items) => items.iter().all(Value::is_string),
        _ => false,
    };
    if plain {
        content = escape_text_delimiters(&content);
    }
    result.push_str(&content);
    result.push_str(&attr_string(v, "line_break"));
    Ok(result)
}

fn serialize_adoc_highlight(v: &Value) -> Result<String, String> {
    let mut result = String::new();
    if let Some(idv) = get(v, "id") {
        if ruby_truthy(idv) {
            result.push_str(&format!("[[{}]] ", value_to_s(idv)));
        }
    }
    let content = attr_value(v, "content");
    result.push_str(&serialize_content(&content)?);
    result.push_str(&attr_string(v, "line_break"));
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
fn wrap_to_adoc(
    v: &Value,
    open: &str,
    close: &str,
    escape: &[char],
    unconstrained: Option<&str>,
    field: &str,
    has_unconstrained_attr: bool,
    default_unconstrained: bool,
) -> String {
    let raw = attr_value(v, field);
    let mut content = serialize_content(&raw).unwrap_or_default();
    if !escape.is_empty() {
        content = escape_characters(&content, escape);
    }
    if content.is_empty() {
        return String::new();
    }
    let doubled = match unconstrained {
        Some(_) if has_unconstrained_attr => match get(v, "unconstrained") {
            Some(Value::Null) => false,
            Some(val) => ruby_truthy(val),
            None => default_unconstrained,
        },
        _ => false,
    };
    if doubled {
        if let Some(un) = unconstrained {
            return format!("{un}{content}{un}");
        }
    }
    format!("{open}{content}{close}")
}

fn serialize_strikethrough(v: &Value) -> Result<String, String> {
    let raw_content = attr_value(v, "content");
    let content_val = if ruby_truthy(&raw_content) {
        raw_content
    } else {
        attr_value(v, "text")
    };
    let content = serialize_content(&content_val)?;
    if content.is_empty() {
        return Ok(String::new());
    }
    let unconstrained = attr_bool(v, "unconstrained");
    if unconstrained {
        Ok(format!(
            "[.line-through]#[.line-through]#{content}[.line-through]#[.line-through]#"
        ))
    } else {
        Ok(format!("[.line-through]#{content}#"))
    }
}

fn serialize_quotation(v: &Value) -> Result<String, String> {
    let content_val = attr_value(v, "content");
    let content = serialize_content(&content_val)?;
    // Ruby: "#{_content[/^\s*/]}\"#{_content.strip}\"#{_content[/(?<!\s)\s*+$/]}"
    let leading_count = content.chars().take_while(|c| is_ruby_space(*c)).count();
    let leading: String = content.chars().take(leading_count).collect();
    let after_leading: String = content.chars().skip(leading_count).collect();
    let stripped = ruby_strip(&content);
    // trailing whitespace run not preceded by whitespace
    let chars: Vec<char> = after_leading.chars().collect();
    let mut trailing = String::new();
    let mut idx = chars.len();
    while idx > 0 && is_ruby_space(chars[idx - 1]) {
        idx -= 1;
    }
    if idx < chars.len() && idx > 0 && !is_ruby_space(chars[idx - 1]) {
        trailing = chars[idx..].iter().collect();
    }
    Ok(format!("{}\"{}\"{}", leading, stripped, trailing))
}

fn serialize_span(v: &Value) -> String {
    let text = attr_string(v, "text");
    let unconstrained = attr_bool(v, "unconstrained");
    if let Some(attrs) = get(v, "attributes") {
        if !attrs.is_null() {
            let attr_string = render_attribute_list(attrs, true, &Ctx::default());
            if unconstrained {
                return format!("{}##{}##", attr_string, text);
            }
            return format!("{}#{}#", attr_string, text);
        }
    }
    if let Some(role) = attr_opt_string(v, "role") {
        // role only falls through when non-nil; empty string is truthy
        if unconstrained {
            return format!("[.{}]##{}##", role, text);
        }
        return format!("[.{}]#{}#", role, text);
    }
    text
}

fn serialize_macro(v: &Value) -> String {
    let name = attr_string(v, "name");
    let text = attr_string(v, "text");
    match name.as_str() {
        // AsciiDoc index terms and the Metanorma concept macro have their
        // own notation; the generic `name:target[text]` form is for the
        // remaining macros.
        "index-visible" => format!("(({text}))"),
        "index-concealed" => format!("((({text})))"),
        "concept" => format!("{{{{{text}}}}}"),
        _ => format!("{}:{}[{}]", name, attr_string(v, "target"), text),
    }
}

fn serialize_link(v: &Value) -> String {
    let path = attr_opt_string(v, "path").unwrap_or_default();
    let mut link = path.clone();
    if !path_matches_uri(&path) {
        link = format!("link:{}", link);
    }
    let name = attr_opt_string(v, "name");
    let title = attr_opt_string(v, "title");
    let name_empty = name.as_deref().map(str::is_empty).unwrap_or(true);
    let title_empty = title.as_deref().map(str::is_empty).unwrap_or(true);
    let right_constrain = attr_bool(v, "right_constrain");
    let valid_empty_name_link = link.starts_with("http://") || link.starts_with("https://");
    // A link whose text is its own target is the canonical bare-URL form:
    // writing `URL[URL]` repeats the address and rewrites `span:uri[URL]`
    // into `span:uri[URL[URL]]` (ceradoc-ruby#727).
    let name_is_bare_url = name.as_deref() == Some(path.as_str()) && path_matches_uri(&path);
    if name_is_bare_url && !right_constrain {
        // bare URL
    } else if name_empty && !title_empty {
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

/// Ruby `URI::DEFAULT_PARSER.make_regexp` substring match (scheme colon).
fn path_matches_uri(path: &str) -> bool {
    let chars: Vec<char> = path.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_alphabetic() {
            let mut j = i + 1;
            while j < chars.len()
                && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], '+' | '-' | '.'))
            {
                j += 1;
            }
            if j < chars.len() && chars[j] == ':' {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn serialize_cross_reference(v: &Value) -> Result<String, String> {
    let href = attr_string(v, "href");
    if let Some(Value::Array(args)) = get(v, "args") {
        if !args.is_empty() {
            let mut rendered = Vec::new();
            for a in args {
                // reject(&:empty?)
                let empty = match a {
                    Value::String(s) => s.is_empty(),
                    Value::Null => false,
                    _ => false,
                };
                if empty {
                    continue;
                }
                rendered.push(serialize_child(a, &Ctx::default())?);
            }
            if rendered.is_empty() {
                return Ok(format!("<<{}>>", href));
            }
            return Ok(format!("<<{},{}>>", href, rendered.join(",")));
        }
    }
    Ok(format!("<<{}>>", href))
}

fn serialize_footnote(v: &Value) -> String {
    let text = attr_string(v, "text");
    match get(v, "id") {
        Some(idv) if ruby_truthy(idv) => format!("footnote:{}[{}]", value_to_s(idv), text),
        _ => format!("footnote:[{}]", text),
    }
}

fn serialize_stem(v: &Value) -> Result<String, String> {
    let content_val = attr_value(v, "content");
    let content = serialize_content(&content_val)?;
    let stem_type = match attr_value(v, "type") {
        Value::Null => "stem".to_string(),
        other => value_to_s(&other),
    };
    Ok(format!("{}:[{}]", stem_type, content))
}

// ---------------------------------------------------------------------------
// Attribute lists / misc leaves
// ---------------------------------------------------------------------------

fn render_attribute_list(v: &Value, show_empty: bool, ctx: &Ctx) -> String {
    let positional = attr_array(v, "positional");
    let rejected_positional = attr_array(v, "rejected_positional");
    let named = attr_array(v, "named");
    let rejected_named = attr_array(v, "rejected_named");

    let mut parts: Vec<String> = Vec::new();
    for (idx, entry) in positional.iter().enumerate() {
        let rejected = rejected_positional.iter().any(|r| {
            get(r, "position")
                .and_then(Value::as_i64)
                .map(|p| p == idx as i64)
                .unwrap_or(false)
        });
        if rejected {
            continue;
        }
        parts.push(serialize_attribute_list_attribute(entry));
    }
    for entry in &named {
        let name_val = get(entry, "name").cloned().unwrap_or(Value::Null);
        let rejected = rejected_named.iter().any(|r| {
            let rname = get(r, "name").cloned().unwrap_or(Value::Null);
            rname == name_val
        });
        if rejected {
            continue;
        }
        parts.push(serialize_named_attribute(entry));
    }
    let _ = ctx;
    let adoc = parts.join(",");
    if adoc.is_empty() {
        if show_empty {
            "[]".to_string()
        } else {
            String::new()
        }
    } else {
        format!("[{}]", adoc)
    }
}

fn serialize_attribute_list_attribute(v: &Value) -> String {
    match get(v, "value") {
        None | Some(Value::Null) => "\"\"".to_string(),
        Some(Value::String(s)) => {
            if s.is_empty() {
                "\"\"".to_string()
            } else {
                s.clone()
            }
        }
        Some(other) => {
            let s = value_to_s(other);
            if s.is_empty() {
                "\"\"".to_string()
            } else {
                s
            }
        }
    }
}

fn serialize_named_attribute(v: &Value) -> String {
    let name = attr_string(v, "name");
    let values = attr_array(v, "value");
    if values.len() == 1 {
        format!(
            "{}={}",
            name,
            quote_named_attribute_value(&value_to_s(&values[0]))
        )
    } else {
        let joined = values
            .iter()
            .map(value_to_s)
            .collect::<Vec<_>>()
            .join(" ");
        format!("{}=\"{}\"", name, joined)
    }
}

/// A named attribute's value is written unquoted when the attribute-list
/// grammar can read it back; a comma or `]` ends an unquoted value, so such
/// a value is quoted (`options="header,footer"`), ceradoc-ruby#756.
fn quote_named_attribute_value(value: &str) -> String {
    let already_quoted = value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')));
    if already_quoted {
        return value.to_string();
    }
    let needs_quotes = value.contains(',')
        || value.contains(']')
        || value.starts_with(' ')
        || value.ends_with(' ')
        || value.contains('\n');
    if !needs_quotes {
        return value.to_string();
    }
    if !value.contains('"') {
        format!("\"{value}\"")
    } else {
        format!("'{}'", value.replace('\'', ""))
    }
}

fn serialize_attribute(v: &Value) -> String {
    let value_raw = attr_string(v, "value");
    let value = strip_edge_single_quotes(&value_raw);
    let key = attr_string(v, "key");
    let v_part = if value.is_empty() {
        String::new()
    } else {
        format!(" {}", value)
    };
    format!(":{}:{}{}", key, v_part, attr_string(v, "line_break"))
}

fn strip_edge_single_quotes(s: &str) -> String {
    // Ruby gsub(/^'|'$/, '') with per-line anchors.
    if !s.contains('\'') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    let mut first = true;
    loop {
        let (line, sep) = match rest.find('\n') {
            Some(i) => (&rest[..i], Some('\n')),
            None => (rest, None),
        };
        if !first {
            // newline was already emitted with the previous line's sep
        }
        let mut ln = line;
        if let Some(r) = ln.strip_prefix('\'') {
            ln = r;
        }
        if let Some(r) = ln.strip_suffix('\'') {
            ln = r;
        }
        out.push_str(ln);
        if let Some(c) = sep {
            out.push(c);
        }
        first = false;
        match sep {
            Some(_) => rest = &rest[line.len() + 1..],
            None => break,
        }
    }
    out
}

fn serialize_document_attributes(v: &Value) -> Result<String, String> {
    let data_val = attr_value(v, "data");
    match &data_val {
        Value::Null => Ok(String::new()),
        Value::Array(items) => {
            if items.is_empty() {
                return Ok("\n".to_string());
            }
            let mut out = String::new();
            for attr in items {
                out.push_str(&serialize_child(attr, &Ctx::default())?);
            }
            out.push('\n');
            Ok(out)
        }
        _ => Ok(String::new()),
    }
}

fn serialize_directive(v: &Value, kind: &str) -> Result<String, String> {
    let attrs = get(v, "attributes");
    let attrs_str = match attrs {
        Some(Value::Object(_)) => render_attribute_list(attrs.unwrap(), true, &Ctx::default()),
        _ => "[]".to_string(),
    };
    Ok(format!(
        "{}::{}{}{}",
        kind,
        attr_string(v, "path"),
        attrs_str,
        attr_string(v, "line_break")
    ))
}

fn serialize_term(v: &Value) -> String {
    let term_type = attr_string(v, "type");
    let term = attr_string(v, "term");
    let lang = attr_string(v, "lang");
    let line_break = attr_string(v, "line_break");
    if lang == "en" {
        format!("{}:[{}]{}", term_type, term, line_break)
    } else {
        format!("[{}]#{}#{}", term_type, term, line_break)
    }
}

fn serialize_admonition(v: &Value) -> Result<String, String> {
    let content_val = attr_value(v, "content");
    let content = ruby_strip(&serialize_children(&content_val, &Ctx::default())?);
    let atype = attr_string(v, "type").to_uppercase();
    Ok(format!(
        "{}: {}{}",
        atype,
        content,
        attr_string(v, "line_break")
    ))
}

fn serialize_comment_block(v: &Value) -> String {
    format!(
        "////\n{}\n////{}",
        attr_string(v, "text"),
        attr_string(v, "line_break")
    )
}

fn serialize_comment_line(v: &Value) -> String {
    let text = attr_opt_string(v, "text");
    let line_break = attr_string(v, "line_break");
    match text {
        None => format!("//{}", line_break),
        Some(t) => {
            if ruby_strip(&t).is_empty() {
                format!("//{}", line_break)
            } else {
                format!("// {}{}", t, line_break)
            }
        }
    }
}

fn serialize_author(v: &Value) -> String {
    let mut names: Vec<String> = Vec::new();
    for key in ["first_name", "middle_name", "last_name"] {
        if let Some(s) = attr_opt_string(v, key) {
            names.push(s);
        }
    }
    let mut adoc = names.join(" ");
    if let Some(email) = attr_opt_string(v, "email") {
        adoc.push_str(&format!(" <{}>\n", email));
    }
    adoc
}

fn serialize_revision(v: &Value) -> String {
    let number = attr_string(v, "number");
    let date = attr_opt_string(v, "date");
    let remark = attr_opt_string(v, "remark");
    match (date, remark) {
        (None, None) => format!("v{}\n", number),
        (Some(d), None) => format!("{}, {}\n", number, d),
        (None, Some(r)) => format!("{}: {}\n", number, r),
        (Some(d), Some(r)) => format!("{}, {}: {}\n", number, d, r),
    }
}

fn serialize_reviewer_note(v: &Value) -> Result<String, String> {
    let mut attrs: Vec<String> = Vec::new();
    for key in ["reviewer", "date", "from", "to"] {
        if let Some(val) = attr_opt_string(v, key) {
            attrs.push(format!("{}={}", key, val));
        }
    }
    let mut result = format!("[{}]\n", attrs.join(","));
    result.push_str("****\n");
    if let Some(content) = get(v, "content") {
        if !content.is_null() {
            result.push_str(&serialize_children(content, &Ctx::default())?);
        }
    }
    result.push_str("****\n");
    Ok(result)
}

fn serialize_tag(v: &Value) -> String {
    let attrs = get(v, "attrs");
    let attrs_str = match attrs {
        None | Some(Value::Null) => String::new(),
        Some(Value::Object(_)) => render_attribute_list(attrs.unwrap(), true, &Ctx::default()),
        Some(other) => value_to_s(other),
    };
    format!(
        "// {}::{}{}{}",
        attr_string(v, "prefix"),
        attr_string(v, "name"),
        attrs_str,
        attr_string(v, "line_break")
    )
}

fn serialize_audio_video(v: &Value, kind: &str) -> Result<String, String> {
    let anchor = match anchor_of(v) {
        Some(s) if !s.is_empty() => format!("{}\n", s),
        _ => String::new(),
    };
    let title = match attr_opt_string(v, "title") {
        Some(t) if !t.is_empty() => format!(".{}\n", t),
        _ => String::new(),
    };
    let attrs_obj = get(v, "attributes").cloned().unwrap_or(Value::Null);
    let attrs_str = if attrs_obj.is_null() {
        "[]".to_string()
    } else if kind == "audio" && attribute_list_empty(&attrs_obj) {
        "[]".to_string()
    } else {
        render_attribute_list(&attrs_obj, true, &Ctx::default())
    };
    Ok(format!(
        "{}{}{}::{}{}{}",
        anchor,
        title,
        kind,
        attr_string(v, "src"),
        attrs_str,
        attr_string(v, "line_break")
    ))
}

fn serialize_bibliography(v: &Value) -> Result<String, String> {
    let anchor = anchor_of(v).unwrap_or_default();
    let mut adoc = if anchor.is_empty() {
        String::new()
    } else {
        format!("{anchor}\n")
    };
    adoc.push_str("[bibliography]\n");
    adoc.push_str(&format!("== {}\n\n", attr_string(v, "title")));
    // The optional intro paragraph before the entries (#78).
    if let Some(content) = get(v, "content") {
        if !content.is_null() {
            let intro = serialize_children(content, &Ctx::default())?;
            if !intro.trim().is_empty() {
                adoc.push_str(intro.trim_end());
                adoc.push_str("\n\n");
            }
        }
    }
    if let Some(Value::Array(entries)) = get(v, "entries") {
        for entry in entries {
            let serialized = serialize_child(entry, &Ctx::default())?;
            adoc.push_str(&serialized);
            if !serialized.ends_with('\n') {
                adoc.push('\n');
            }
        }
    }
    Ok(adoc)
}

fn serialize_bibliography_entry(v: &Value) -> String {
    let mut adoc = format!("* [[[{}", attr_string(v, "anchor_name"));
    if let Some(Value::String(doc_id)) = get(v, "document_id") {
        adoc.push_str(&format!(",{}", doc_id));
    } else if let Some(other) = get(v, "document_id") {
        if !other.is_null() {
            adoc.push_str(&format!(",{}", value_to_s(other)));
        }
    }
    adoc.push_str("]]]");
    // The structured inline runs are the source when the format model
    // carries them (#750); the plain `ref_text` stays the fallback.
    let from_content = match get(v, "content") {
        Some(Value::Array(items)) if !items.is_empty() => {
            serialize_children(&Value::Array(items.clone()), &Ctx::default()).unwrap_or_default()
        }
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        _ => String::new(),
    };
    let text = if !from_content.is_empty() {
        from_content
    } else {
        let ref_text = get(v, "ref_text");
        let has_ref = match ref_text {
            None | Some(Value::Null) => false,
            Some(Value::Bool(false)) => false,
            _ => true,
        };
        if has_ref {
            serialize_children(ref_text.unwrap(), &Ctx::default()).unwrap_or_default()
        } else {
            String::new()
        }
    };
    if !text.is_empty() {
        adoc.push_str(", ");
        adoc.push_str(&text);
    }
    let line_break = match attr_value(v, "line_break") {
        Value::Null => "\n".to_string(),
        other if ruby_truthy(&other) => value_to_s(&other),
        _ => "\n".to_string(),
    };
    adoc.push_str(&line_break);
    adoc
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum BlockKind {
    Core,
    Listing,
    SourceCode,
    Side,
}

fn block_gen_anchor(v: &Value) -> Result<String, String> {
    match anchor_of(v) {
        None => Ok(String::new()),
        Some(s) => {
            let anchor_str = if s.is_empty() { s } else { s };
            Ok(format!("{}\n", anchor_str))
        }
    }
}

fn block_gen_title(v: &Value) -> Result<String, String> {
    let title = get(v, "title").cloned().unwrap_or(Value::Null);
    let t = serialize_children(&title, &Ctx::default())?;
    if t.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!(".{}\n", t))
    }
}

fn block_gen_attributes(v: &Value) -> String {
    match get(v, "attributes") {
        None | Some(Value::Null) => String::new(),
        Some(Value::Object(_)) => {
            let attrs = render_attribute_list(get(v, "attributes").unwrap(), false, &Ctx::default());
            if attrs.is_empty() {
                String::new()
            } else {
                format!("{}\n", attrs)
            }
        }
        Some(Value::String(s)) => {
            if s.is_empty() {
                String::new()
            } else {
                format!("{}\n", s)
            }
        }
        _ => String::new(),
    }
}

fn block_gen_delimiter(v: &Value) -> String {
    let ch_val = attr_value(v, "delimiter_char");
    let len_val = attr_value(v, "delimiter_len");
    if ch_val.is_null() || len_val.is_null() {
        return String::new();
    }
    let ch = value_to_s(&ch_val);
    let len = match len_val {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(s) => s.parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    if len <= 0 {
        return String::new();
    }
    // Mirrors the Ruby serializer (gen_delimiter): the delimiter is
    // emitted at its declared length, never lengthened for content —
    // the two lanes must stay byte-identical (shadow lane).
    ch.repeat(len as usize)
}

fn block_gen_lines(v: &Value) -> Result<String, String> {
    let lines = attr_array(v, "lines");
    let mut result = String::new();
    for line in &lines {
        let serialized = serialize_child(line, &Ctx::default())?;
        if !serialized.ends_with('\n') {
            result.push_str(&serialized);
            result.push('\n');
        } else {
            result.push_str(&serialized);
        }
    }
    Ok(ruby_chomp(&result))
}

fn serialize_block(v: &Value, kind: BlockKind) -> Result<String, String> {
    let anchor = block_gen_anchor(v)?;
    let title = block_gen_title(v)?;
    let attrs = block_gen_attributes(v);
    let lines = block_gen_lines(v)?;
    let delim = block_gen_delimiter(v);

    match kind {
        BlockKind::Core => Ok(format!(
            "\n\n{}{}{}{}\n{}\n{}\n\n",
            anchor, title, attrs, delim, lines, delim
        )),
        BlockKind::Listing => Ok(format!(
            "\n\n{}{}{}\n{}\n{}\n{}\n\n",
            anchor, title, attrs, delim, lines, delim
        )),
        BlockKind::Side => Ok(format!(
            "\n\n{}{}{}{}\n\n\n{}\n\n{}\n\n",
            anchor, title, attrs, delim, lines, delim
        )),
        BlockKind::SourceCode => {
            let lang = ruby_strip(&attr_string(v, "lang"));
            let header = if lang.is_empty() {
                "[source]".to_string()
            } else {
                format!("[source,{}]", lang)
            };
            Ok(format!(
                "\n\n{}{}{}\n{}\n{}\n{}\n\n",
                anchor, title, header, delim, lines, delim
            ))
        }
    }
}

// ---------------------------------------------------------------------------
// Lists
// ---------------------------------------------------------------------------

fn list_attrs_string(v: &Value) -> String {
    match get(v, "attrs") {
        None | Some(Value::Null) => String::new(),
        Some(Value::Object(_)) => render_attribute_list(get(v, "attrs").unwrap(), false, &Ctx::default()),
        Some(other) => value_to_s(other),
    }
}

fn list_title_string(v: &Value) -> String {
    match attr_value(v, "title") {
        Value::Null => String::new(),
        other => {
            let s = value_to_s(&other);
            if s.is_empty() {
                String::new()
            } else {
                format!(".{}\n", s)
            }
        }
    }
}

fn ordered_prefix(v: &Value) -> String {
    let marker = attr_value(v, "marker");
    if ruby_truthy(&marker) {
        return value_to_s(&marker);
    }
    let count = attr_i64(v, "ol_count").unwrap_or(1).max(1);
    ".".repeat(count as usize)
}

fn unordered_prefix(v: &Value) -> String {
    let items = attr_array(v, "items");
    if let Some(first) = items.first() {
        let marker = attr_value(first, "marker");
        if ruby_truthy(&marker) {
            return value_to_s(&marker);
        }
    }
    let marker = attr_value(v, "marker");
    if ruby_truthy(&marker) {
        return value_to_s(&marker);
    }
    let count = attr_i64(v, "ol_count").unwrap_or(1).max(1);
    "*".repeat(count as usize)
}

fn serialize_list_core(v: &Value, ordered: bool) -> Result<String, String> {
    let title = list_title_string(v);
    let anchor = anchor_of(v).map(|s| value_to_s(&Value::String(s))).unwrap_or_default();
    let attrs = list_attrs_string(v);
    let mut content = String::from("\n");
    let prefix = if ordered {
        ordered_prefix(v)
    } else {
        unordered_prefix(v)
    };
    let items = attr_array(v, "items");
    for item in &items {
        let c = serialize_child(item, &Ctx::default())?;
        if c.is_empty() {
            continue;
        }
        let m = model_of(item).unwrap_or("");
        let is_list = matches!(m, "List::Core" | "List::Ordered" | "List::Unordered");
        if !is_list {
            let item_marker_val = attr_value(item, "marker");
            let item_marker = if ruby_truthy(&item_marker_val) {
                value_to_s(&item_marker_val)
            } else {
                prefix.clone()
            };
            content.push_str(&item_marker);
            if !c.starts_with(' ') {
                content.push(' ');
            }
        }
        content.push_str(&c);
    }
    Ok(format!("{}{}{}{}\n", title, anchor, attrs, content))
}

fn serialize_list_definition(v: &Value) -> Result<String, String> {
    let title = list_title_string(v);
    let attrs = list_attrs_string(v);
    let prefix = if attrs.is_empty() {
        String::new()
    } else {
        format!("{}\n", attrs)
    };
    let mut content = format!("\n{}{}", title, prefix);
    let delimiter = attr_value(v, "delimiter");
    for item in attr_array(v, "items") {
        let serialized = serialize_definition_item(&item, Some(&delimiter), &Ctx::default())?;
        content.push_str(&serialized);
    }
    Ok(format!("{}\n", content))
}

fn serialize_definition_item(
    v: &Value,
    delimiter_option: Option<&Value>,
    ctx: &Ctx,
) -> Result<String, String> {
    let mut delimiter = attr_string(v, "delimiter");
    if delimiter.is_empty() {
        delimiter = match delimiter_option {
            Some(Value::Null) => String::new(),
            Some(other) => value_to_s(other),
            None => "::".to_string(),
        };
    }
    let anchor = anchor_of(v)
        .map(|s| serialize_child(&Value::String(s), ctx))
        .transpose()?
        .unwrap_or_default();
    let mut content = String::new();
    let terms = attr_array(v, "terms");
    if terms.len() == 1 {
        let t = serialize_child(&terms[0], ctx)?;
        content.push_str(&format!("{}{}{} ", anchor, t, delimiter));
    } else if terms.len() > 1 {
        for term in &terms {
            let t = serialize_child(term, ctx)?;
            content.push_str(&format!("{}{}\n", t, delimiter));
        }
    }
    let contents_val = attr_value(v, "contents");
    let d = if ruby_truthy(&contents_val) {
        serialize_children(&contents_val, ctx)?
    } else {
        String::new()
    };
    content.push_str(&format!("{}\n", d));

    let nested_delimiter = format!("{}:", delimiter);
    for nested_list in attr_array(v, "nested") {
        if model_of(&nested_list) != Some("List::Definition") {
            continue;
        }
        for nested_item in attr_array(&nested_list, "items") {
            let opt = Value::String(nested_delimiter.clone());
            let s = serialize_definition_item(&nested_item, Some(&opt), ctx)?;
            content.push_str(&s);
        }
    }
    Ok(content)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InlineKind {
    True,
    False,
    Hardbreak,
    Init,
    End,
}

fn inline_kind(v: &Value) -> InlineKind {
    match v {
        Value::String(_) => InlineKind::True,
        Value::Object(_) => match model_of(v) {
            Some("Inline::HardLineBreak") => InlineKind::Hardbreak,
            Some("TextElement") | Some("Image::InlineImage") => InlineKind::True,
            Some(m) if m == "Inline::Base" || m.starts_with("Inline::") => InlineKind::True,
            _ => InlineKind::False,
        },
        _ => InlineKind::False,
    }
}

fn flatten_compact(v: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    match v {
        Value::Null => {}
        Value::Array(items) => {
            for item in items {
                match item {
                    Value::Null => {}
                    Value::Array(_) => out.extend(flatten_compact(item)),
                    other => out.push(other.clone()),
                }
            }
        }
        other => out.push(other.clone()),
    }
    out
}

fn section_safe_to_collapse(v: &Value) -> bool {
    let title = attr_value(v, "title");
    let sections = attr_array(v, "sections");
    title.is_null() && sections.is_empty()
}

fn serialize_list_item(v: &Value) -> Result<String, String> {
    let anchor = match anchor_of(v) {
        None => String::new(),
        Some(s) => s,
    };

    let content_val = attr_value(v, "content");
    let mut content = flatten_compact(&content_val);
    loop {
        if content.len() == 1
            && model_of(&content[0]) == Some("Section")
            && section_safe_to_collapse(&content[0])
        {
            let contents = attr_value(&content[0], "contents");
            content = ruby_array(Some(&contents));
        } else {
            break;
        }
    }

    let mut out = String::new();
    let mut prev = InlineKind::Init;
    for (idx, subitem) in content.iter().enumerate() {
        // A bare String is plain text: it carries no inline models, so its
        // markup characters are literal and must be escaped exactly as the
        // TextElement serializer escapes its own plain content
        // (ceradoc-ruby#721).
        let mut subcontent = match subitem {
            Value::String(s) => escape_text_delimiters(s),
            Value::Object(_) => {
                let m = model_of(subitem)
                    .ok_or_else(|| format!("cannot serialize list item content: {subitem}"))?;
                serialize_model(subitem, m, &Ctx::default())?
            }
            other => value_to_s(other),
        };
        let inline = inline_kind(subitem);
        let next = if idx + 1 == content.len() {
            InlineKind::End
        } else {
            inline_kind(&content[idx + 1])
        };
        if model_of(subitem) == Some("TextElement") {
            if matches!(prev, InlineKind::Hardbreak | InlineKind::Init | InlineKind::False) {
                subcontent = strip_unicode(&subcontent, true, false);
            }
            if matches!(next, InlineKind::Hardbreak | InlineKind::End | InlineKind::False) {
                subcontent = strip_unicode(&subcontent, false, true);
            }
        }
        match inline {
            InlineKind::True => {
                if prev == InlineKind::False {
                    out.push_str("\n+\n");
                }
                out.push_str(&subcontent);
            }
            InlineKind::False => {
                let stripped = ruby_strip(&subcontent);
                match prev {
                    InlineKind::Hardbreak => out.push_str(&stripped),
                    InlineKind::Init => {
                        out.push_str("{empty}\n+\n");
                        out.push_str(&stripped);
                    }
                    _ => {
                        out.push_str("\n+\n");
                        out.push_str(&stripped);
                    }
                }
            }
            InlineKind::Hardbreak => {
                if !matches!(prev, InlineKind::Hardbreak | InlineKind::Init) {
                    out.push_str("\n+\n");
                }
            }
            InlineKind::Init | InlineKind::End => {}
        }
        prev = inline;
    }
    if prev == InlineKind::Hardbreak {
        out.push_str("{empty}");
    }
    if out.is_empty() {
        out = "{empty}".to_string();
    }

    let attached = attr_array(v, "attached");
    let mut attach = String::new();
    for elem in &attached {
        let m = model_of(elem).ok_or_else(|| format!("cannot serialize attached: {elem}"))?;
        attach.push_str("+\n");
        attach.push_str(&serialize_model(elem, m, &Ctx::default())?);
    }

    let nested_val = attr_value(v, "nested");
    let mut nest = match &nested_val {
        Value::Null => String::new(),
        Value::Array(items) if items.is_empty() => String::new(),
        other => serialize_child(other, &Ctx::default())?,
    };
    nest = nest.trim_start_matches('\n').to_string();
    let trailing_nl = nest.chars().rev().take_while(|c| *c == '\n').count();
    if trailing_nl > 0 {
        let keep_len = nest.len() - trailing_nl; // newlines are single-byte
        nest.truncate(keep_len);
        nest.push('\n');
    }

    let line_break = match attr_value(v, "line_break") {
        Value::Null => String::new(),
        other => value_to_s(&other),
    };

    let mut result = format!(" {}{}{}", anchor, out, line_break);
    result.push_str(&attach);
    result.push_str(&nest);
    Ok(result)
}

// ---------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------

fn serialize_table(v: &Value, ctx: &Ctx) -> Result<String, String> {
    let anchor = match anchor_of(v) {
        Some(s) => {
            let rendered = serialize_child(&Value::String(s), &Ctx::default())?;
            format!("{}\n", rendered)
        }
        None => String::new(),
    };
    let attrs_str = match get(v, "attrs") {
        None | Some(Value::Null) => String::new(),
        Some(Value::Object(_)) => {
            let rendered = render_attribute_list(get(v, "attrs").unwrap(), true, &Ctx::default());
            if rendered.is_empty() {
                String::new()
            } else {
                format!("{}\n", rendered)
            }
        }
        Some(Value::String(s)) => format!("{}\n", s),
        _ => String::new(),
    };
    let title = match attr_value(v, "title") {
        Value::Null => String::new(),
        other => {
            let s = value_to_s(&other);
            if s.is_empty() {
                String::new()
            } else {
                format!(".{}\n", serialize_child(&other, &Ctx::default())?)
            }
        }
    };
    let mut content = String::new();
    for row in attr_array(v, "rows") {
        content.push_str(&serialize_child(&row, &Ctx::default())?);
    }
    let separator = if ctx.last_element { "" } else { "\n" };
    Ok(format!(
        "\n\n{}{}{}|===\n{}|===\n{}",
        anchor, attrs_str, title, content, separator
    ))
}

fn serialize_table_row(v: &Value) -> Result<String, String> {
    let columns = attr_array(v, "columns");
    let asciidoc = columns.iter().any(|c| cell_asciidoc(c));
    let delim = " ";
    let mut rendered = Vec::new();
    for cell in &columns {
        let m = model_of(cell).unwrap_or("TableCell");
        rendered.push(serialize_model(cell, m, &Ctx::default())?);
    }
    let mut result = format!("{}\n", rendered.join(delim));
    let header = attr_bool(v, "header");
    if header || asciidoc {
        result.push('\n');
    }
    Ok(result)
}

fn cell_asciidoc(cell: &Value) -> bool {
    model_of(cell) == Some("TableCell")
        && attr_opt_string(cell, "style").as_deref() == Some("a")
}

/// Escape a table cell's active delimiter (`|`) when it is not already
/// escaped — Ruby `Serializers::TableCell#escape_cell_delimiter`.
fn escape_cell_delimiter(content: &str) -> String {
    let mut escaped = String::with_capacity(content.len());
    let mut prev: Option<char> = None;
    for c in content.chars() {
        if c == '|' && prev != Some('\\') {
            escaped.push('\\');
        }
        escaped.push(c);
        prev = Some(c);
    }
    escaped
}

fn serialize_table_cell(v: &Value, _ctx: &Ctx) -> Result<String, String> {
    let anchor = anchor_of(v).unwrap_or_default();
    let content_val = attr_value(v, "content");
    let content = match &content_val {
        Value::String(s) => strip_unicode(s, false, false),
        Value::Array(items)
            if items.len() == 1 && items[0].is_string() =>
        {
            strip_unicode(items[0].as_str().unwrap_or(""), false, false)
        }
        other => serialize_children(other, &Ctx::default())?,
    };
    let style = attr_opt_string(v, "style");
    // A literal cell delimiter in the content would split the row when the
    // serialized table is parsed again. AsciiDoc escapes it with a
    // backslash; AsciiDoc-style (`a`) cells hold block content whose own
    // serializers write nested structure, so those are left untouched
    // (Ruby `Serializers::TableCell#to_adoc`).
    let content = if style.as_deref() == Some("a") {
        content
    } else {
        escape_cell_delimiter(&content)
    };

    let mut spec = String::new();
    let colspan = attr_i64(v, "colspan");
    let rowspan = attr_i64(v, "rowspan");
    let halign = attr_opt_string(v, "halign");
    let valign = attr_opt_string(v, "valign");
    let repeat = attr_bool(v, "repeat");

    if let Some(c) = colspan {
        if c > 1 {
            spec.push_str(&c.to_string());
        }
    }
    if let Some(r) = rowspan {
        if r > 1 {
            spec.push_str(&format!(".{}", r));
        }
    }
    if !spec.is_empty() {
        spec.push('+');
    }
    if let Some(h) = &halign {
        if matches!(h.as_str(), "<" | "^" | ">") {
            spec.push_str(h);
        }
    }
    if let Some(val) = &valign {
        if matches!(val.as_str(), "<" | "^" | ">") {
            spec.push_str(&format!(".{}", val));
        }
    }
    if let Some(st) = &style {
        if matches!(st.as_str(), "d" | "s" | "e" | "m" | "a" | "l" | "v" | "h") {
            spec.push_str(st);
        }
    }
    if repeat {
        spec.push('*');
    }

    if spec.is_empty() {
        let colrow = attr_value(v, "colrowattr");
        let alignattr = attr_value(v, "alignattr");
        let style_val = attr_value(v, "style");
        if ruby_truthy(&colrow) || ruby_truthy(&alignattr) || ruby_truthy(&style_val) {
            spec.push_str(&value_to_s(&colrow));
            spec.push_str(&value_to_s(&alignattr));
        }
    }

    Ok(format!("{}| {}{}", spec, anchor, content))
}

// ---------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------

fn serialize_image(v: &Value, model: &str) -> Result<String, String> {
    let missing = match attr_opt_string(v, "annotate_missing") {
        Some(s) => format!("// Missing image: {}\n", s),
        None => String::new(),
    };
    let anchor = match anchor_of(v) {
        Some(s) => format!("{}\n", serialize_child(&Value::String(s), &Ctx::default())?),
        None => String::new(),
    };
    let title = match attr_opt_string(v, "title") {
        Some(t) if !t.is_empty() => format!(".{}\n", t),
        _ => String::new(),
    };

    // AttributeExtractor.compose(model)
    let promoted_positional: &[&str] = if model == "Image::BlockImage" {
        &["alt", "caption"]
    } else if model == "Image::InlineImage" {
        &["alt", "role"]
    } else {
        &["alt"]
    };
    let promoted_named = ["width", "height", "link", "role"];

    let mut positional: Vec<Value> = Vec::new();
    let mut filled: Vec<&str> = Vec::new();
    for name in promoted_positional {
        if let Some(val) = attr_opt_string(v, name) {
            if !val.is_empty() {
                positional.push(json!({"model": "AttributeListAttribute", "value": val}));
                filled.push(name);
            }
        }
    }
    let mut named: Vec<Value> = Vec::new();
    for name in promoted_named {
        if filled.contains(&name) {
            continue;
        }
        if let Some(val) = attr_opt_string(v, name) {
            if !val.is_empty() {
                named.push(json!({"model": "NamedAttribute", "name": name, "value": [val]}));
            }
        }
    }
    // append residual attributes
    if let Some(attrs) = get(v, "attributes") {
        if attrs.is_object() {
            for p in attr_array(attrs, "positional") {
                let val = get(&p, "value").cloned().unwrap_or(Value::Null);
                positional.push(json!({"model": "AttributeListAttribute", "value": val}));
            }
            for n in attr_array(attrs, "named") {
                let name = get(&n, "name").cloned().unwrap_or(Value::Null);
                let vals = attr_array(&n, "value");
                named.push(json!({"model": "NamedAttribute", "name": name, "value": vals}));
            }
        }
    }
    let composed = json!({
        "model": "AttributeList",
        "positional": positional,
        "named": named,
        "rejected_positional": [],
        "rejected_named": []
    });
    let attrs = render_attribute_list(&composed, true, &Ctx::default());

    Ok(format!(
        "{}{}{}{}{}{}{}{}",
        missing,
        anchor,
        title,
        "image",
        attr_string(v, "colons"),
        attr_string(v, "src"),
        attrs,
        attr_string(v, "line_break")
    ))
}
