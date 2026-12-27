//! Markdown format-model JSON -> Markdown text serializer.
//!
//! Rust port of `Ceradoc::Markdown::Serializer` with the default `:gfm`
//! flavor configuration (`admonition_style: :github`,
//! `definition_list_nested: :html`, `suppress_comments: true`,
//! `autolinks: true`). Pure JSON -> text, wasm-compatible.

use serde_json::Value;

use crate::md_transform::{
    as_array_or_empty, get, model_of, ruby_chomp, ruby_lines, ruby_rstrip, ruby_split_literal,
    ruby_split_newline_all, ruby_strip, str_or_empty, truthy,
};

/// Serialize a Markdown format-model JSON value to Markdown text
/// (Ruby `Ceradoc::Markdown.serialize(model)` / `Serializer.call`).
pub fn serialize_md_model(format_model: &Value) -> Result<String, String> {
    serialize(format_model)
}

fn serialize(element: &Value) -> Result<String, String> {
    match element {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&serialize(item)?);
            }
            Ok(out)
        }
        Value::Bool(_) | Value::Number(_) => {
            Err(format!("Unknown element type for serialization: {element}"))
        }
        Value::Object(_) => {
            let Some(model) = model_of(element) else {
                return Err(format!(
                    "Unknown element type for serialization: {}",
                    element
                ));
            };
            match model {
                "Document" => serialize_document(element),
                "Heading" => serialize_heading(element),
                "Paragraph" => serialize_paragraph(element),
                "List" => serialize_list(element),
                "CodeBlock" => serialize_code_block(element),
                "Blockquote" => serialize_blockquote(element),
                "Link" => serialize_link(element),
                "Image" => serialize_image(element),
                "HorizontalRule" => Ok("* * *".to_string()),
                "Table" => serialize_table(element),
                "Emphasis" => Ok(format!(
                    "*{}*",
                    escape_stars(&str_or_empty(get(element, "text")))
                )),
                "Text" => Ok(str_or_empty(get(element, "content"))),
                "Strong" => Ok(format!(
                    "**{}**",
                    escape_stars(&str_or_empty(get(element, "text")))
                )),
                "Code" => Ok(serialize_code_span(&str_or_empty(get(element, "text")))),
                "Strikethrough" => Ok(format!("~~{}~~", str_or_empty(get(element, "text")))),
                "Highlight" => Ok(format!("=={}==", str_or_empty(get(element, "text")))),
                "Subscript" => Ok(format!("<sub>{}</sub>", str_or_empty(get(element, "text")))),
                "Superscript" => Ok(format!("<sup>{}</sup>", str_or_empty(get(element, "text")))),
                "Underline" => Ok(format!("<u>{}</u>", str_or_empty(get(element, "text")))),
                "CrossReference" => Ok(format!(
                    "[{}](#{})",
                    str_or_empty(get(element, "text")),
                    str_or_empty(get(element, "target"))
                )),
                "Citation" => Ok(crate::citation::format_from_model(element)),
                "AttributeList" => serialize_attribute_list(element),
                "Math" => serialize_math(element),
                "Extension" => serialize_extension(element),
                "ExtensionBlock" => serialize_extension_block(element),
                "DefinitionList" => serialize_definition_list(element),
                "Footnote" => serialize_footnote(element),
                "FootnoteReference" => Ok(format!("[^{}]", str_or_empty(get(element, "id")))),
                "Abbreviation" => Ok(format!(
                    "*[{}]: {}",
                    str_or_empty(get(element, "term")),
                    str_or_empty(get(element, "definition"))
                )),
                "Comment" => Ok(String::new()), // suppress_comments: true
                "Admonition" => serialize_admonition(element),
                "ExampleBlock" => serialize_example_block(element),
                "OpenBlock" => serialize_open_block(element),
                "Sidebar" => serialize_sidebar(element),
                "Verse" => serialize_verse(element),
                "Pass" => serialize_pass(element),
                "Literal" => serialize_literal(element),
                "HardLineBreak" => Ok("  \n".to_string()),
                "Include" => Ok(format!(
                    "include::{}[{}]",
                    str_or_empty(get(element, "target")),
                    str_or_empty(get(element, "raw_options"))
                )),
                "Embed" => Ok(format!(
                    "embed::{}[{}]",
                    str_or_empty(get(element, "target")),
                    str_or_empty(get(element, "raw_options"))
                )),
                other => Err(format!("Unknown element type for serialization: {other}")),
            }
        }
    }
}

fn escape_stars(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut escaped = false;
    for ch in text.chars() {
        if ch == '*' && !escaped {
            out.push('\\');
        }
        out.push(ch);
        escaped = if ch == '\\' { !escaped } else { false };
    }
    out
}

fn serialize_code_span(text: &str) -> String {
    let mut max_run = 0usize;
    let mut current = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            max_run = max_run.max(current);
        } else {
            current = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    let all_spaces = !text.is_empty() && text.chars().all(|c| c == ' ');
    let pad = text.starts_with('`')
        || text.ends_with('`')
        || (text.starts_with(' ') && text.ends_with(' ') && !all_spaces);
    if pad {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

fn serialize_inline(element: &Value) -> Result<String, String> {
    match element {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.clone()),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&serialize_inline(item)?);
            }
            Ok(out)
        }
        Value::Object(_) => serialize(element),
        Value::Bool(_) | Value::Number(_) => Err(format!(
            "Cannot serialize inline content of type {element}. Expected String, known inline model, or Base subclass."
        )),
    }
}

fn serialize_document(element: &Value) -> Result<String, String> {
    let blocks = as_array_or_empty(get(element, "blocks"));
    let mut body = String::new();
    for (i, block) in blocks.iter().enumerate() {
        let rendered = serialize(block)?;
        if i == 0 {
            body.push_str(&rendered);
        } else {
            let prev = &blocks[i - 1];
            let gap = if model_of(prev) == Some("List") && model_of(block) == Some("List") {
                "\n\n\n"
            } else if model_of(prev) == Some("DefinitionList")
                && model_of(block) == Some("DefinitionList")
            {
                "\n\n^\n\n"
            } else {
                "\n\n"
            };
            body.push_str(gap);
            body.push_str(&rendered);
        }
    }
    let frontmatter = match get(element, "frontmatter") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        _ => return Ok(body),
    };
    let combined = format!("---\n{frontmatter}---\n\n{body}");
    Ok(ruby_strip(&combined))
}

fn serialize_heading(element: &Value) -> Result<String, String> {
    let level = get(element, "level").and_then(Value::as_i64).unwrap_or(1);
    let hashes = "#".repeat(level.max(0) as usize);
    Ok(format!("{hashes} {}", str_or_empty(get(element, "text"))))
}

fn is_markdown_emphasis(element: &Value) -> bool {
    matches!(model_of(element), Some("Emphasis") | Some("Strong"))
}

fn escape_boundary_stars(text: &str, escape_leading: bool, escape_trailing: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (idx, ch) in chars.iter().enumerate() {
        if *ch == '*' {
            let leading_run = escape_leading && chars[..=idx].iter().all(|c| *c == '*');
            let trailing_run = escape_trailing && chars[idx..].iter().all(|c| *c == '*');
            if leading_run || trailing_run {
                out.push('\\');
            }
        }
        out.push(*ch);
    }
    out
}

/// A paragraph text run: a `Text` model, or the bare string the
/// from_core wire carries for a plain text run. Ruby materializes that
/// string as a `Ceradoc::Markdown::Text` node, so both shapes are the
/// same run and take the same boundary escaping.
fn markdown_text_run(child: &Value) -> Option<String> {
    match child {
        Value::String(text) => Some(text.clone()),
        Value::Object(_) if model_of(child) == Some("Text") => {
            Some(str_or_empty(get(child, "content")))
        }
        _ => None,
    }
}

fn serialize_paragraph(element: &Value) -> Result<String, String> {
    let children = as_array_or_empty(get(element, "children"));
    if !children.is_empty() {
        let mut out = String::new();
        for (idx, child) in children.iter().enumerate() {
            if let Some(text) = markdown_text_run(child) {
                let escape_leading = idx > 0 && is_markdown_emphasis(&children[idx - 1]);
                let escape_trailing = children
                    .get(idx + 1)
                    .map(is_markdown_emphasis)
                    .unwrap_or(false);
                out.push_str(&escape_boundary_stars(
                    &text,
                    escape_leading,
                    escape_trailing,
                ));
            } else {
                out.push_str(&serialize_inline(child)?);
            }
        }
        Ok(out)
    } else {
        Ok(str_or_empty(get(element, "text")))
    }
}

fn ruby_split_newline_default(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = s.split('\n').map(str::to_string).collect();
    while parts.last().map(|p| p.is_empty()).unwrap_or(false) {
        parts.pop();
    }
    parts
}

fn serialize_list(element: &Value) -> Result<String, String> {
    let ordered = get(element, "ordered")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let marker = if ordered { "1." } else { "-" };
    let items = as_array_or_empty(get(element, "items"));
    let mut out_lines: Vec<String> = Vec::new();
    for item in items {
        let rendered = render_item(item, marker)?;
        out_lines.push(rendered);
        if let Some(sublist) = get(item, "sublist") {
            if !sublist.is_null() {
                let sub = serialize(sublist)?;
                for line in ruby_split_newline_default(&sub) {
                    out_lines.push(format!("    {line}"));
                }
            }
        }
    }
    Ok(out_lines.join("\n"))
}

fn strip_task_marker(first: &str) -> String {
    for prefix in ["- [ ] ", "- [x] "] {
        if let Some(rest) = first.strip_prefix(prefix) {
            return rest.to_string();
        }
    }
    first.to_string()
}

fn render_item(item: &Value, marker: &str) -> Result<String, String> {
    let children = as_array_or_empty(get(item, "children"));
    let text = if !children.is_empty() {
        let mut out = String::new();
        for child in children {
            out.push_str(&serialize_inline(child)?);
        }
        out
    } else {
        str_or_empty(get(item, "text"))
    };
    let mut lines = ruby_split_newline_all(&text);
    let first = if lines.is_empty() {
        String::new()
    } else {
        lines.remove(0)
    };
    let head = match get(item, "checked") {
        Some(Value::Bool(true)) => format!("- [x] {}", strip_task_marker(&first)),
        Some(Value::Bool(false)) => format!("- [ ] {}", strip_task_marker(&first)),
        _ => format!("{marker} {first}"),
    };
    if lines.is_empty() {
        return Ok(head);
    }
    let mut parts = vec![head];
    for line in lines {
        if line.is_empty() {
            parts.push(String::new());
        } else {
            parts.push(format!("    {line}"));
        }
    }
    Ok(parts.join("\n"))
}

fn serialize_code_block(element: &Value) -> Result<String, String> {
    Ok(format!(
        "```{}\n{}\n```",
        str_or_empty(get(element, "language")),
        str_or_empty(get(element, "code"))
    ))
}

fn serialize_blockquote(element: &Value) -> Result<String, String> {
    let content = str_or_empty(get(element, "content"));
    let mut out = String::new();
    for (idx, line) in ruby_lines(&content).into_iter().enumerate() {
        let bare = line.trim_end_matches(['\n', '\r']);
        let trimmed = bare.trim_start();
        let lazy = idx > 0 && trimmed == "-";
        if lazy {
            out.push_str(&line);
        } else {
            out.push_str("> ");
            out.push_str(&line);
        }
    }
    Ok(out)
}

fn serialize_link(element: &Value) -> Result<String, String> {
    let url = str_or_empty(get(element, "url"));
    let text = str_or_empty(get(element, "text"));
    let title_suffix = match get(element, "title") {
        Some(v) if truthy(Some(v)) => format!(" \"{}\"", str_or_empty(Some(v))),
        _ => String::new(),
    };
    let autolink = ruby_strip(&url) == ruby_strip(&text) && !url.contains('_');
    if autolink {
        Ok(format!("<{url}>"))
    } else {
        Ok(format!("[{text}]({url}{title_suffix})"))
    }
}

fn serialize_image(element: &Value) -> Result<String, String> {
    let alt = str_or_empty(get(element, "alt"));
    let src = str_or_empty(get(element, "src"));
    let title_suffix = match get(element, "title") {
        Some(v) if truthy(Some(v)) => format!(" \"{}\"", str_or_empty(Some(v))),
        _ => String::new(),
    };
    Ok(format!("![{alt}]({src}{title_suffix})"))
}

fn escape_cell(cell: &str) -> String {
    cell.replace('|', "\\|")
}

fn row_cells(row: &Value) -> Vec<String> {
    match row {
        Value::Array(items) => items.iter().map(|c| str_or_empty(Some(c))).collect(),
        other => ruby_split_literal(&str_or_empty(Some(other)), " | "),
    }
}

fn serialize_table(element: &Value) -> Result<String, String> {
    let headers: Vec<String> = as_array_or_empty(get(element, "headers"))
        .iter()
        .map(|h| str_or_empty(Some(h)))
        .collect();
    let rows = as_array_or_empty(get(element, "rows"));
    let cols = rows
        .iter()
        .map(|r| row_cells(r).len())
        .chain(std::iter::once(headers.len()))
        .max()
        .unwrap_or(0);
    if cols == 0 {
        return Ok(String::new());
    }
    let headers_out: Vec<String> = if headers.is_empty() {
        vec![String::new(); cols]
    } else {
        headers
    };
    let header_row = format!(
        "| {} |",
        headers_out
            .iter()
            .map(|c| escape_cell(c))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let separator = format!(
        "| {} |",
        headers_out
            .iter()
            .map(|_| "---".to_string())
            .collect::<Vec<_>>()
            .join(" | ")
    );
    let mut lines = vec![header_row, separator];
    for row in rows {
        let mut cells = row_cells(row);
        while cells.len() < cols {
            cells.push(String::new());
        }
        lines.push(format!(
            "| {} |",
            cells
                .iter()
                .map(|c| escape_cell(c))
                .collect::<Vec<_>>()
                .join(" | ")
        ));
    }
    Ok(lines.join("\n"))
}

fn serialize_attribute_list(element: &Value) -> Result<String, String> {
    let id = get(element, "id").filter(|v| truthy(Some(v)));
    let classes = as_array_or_empty(get(element, "classes"));
    let attributes = as_array_or_empty(get(element, "attributes"));
    if id.is_none() && classes.is_empty() && attributes.is_empty() {
        return Ok(String::new());
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(id) = id {
        parts.push(format!("#{}", str_or_empty(Some(id))));
    }
    for cls in classes {
        parts.push(format!(".{}", str_or_empty(Some(cls))));
    }
    for nv in attributes {
        parts.push(format!(
            "{}=\"{}\"",
            str_or_empty(get(nv, "name")),
            str_or_empty(get(nv, "value"))
        ));
    }
    Ok(format!("{{:{}}}", parts.join(" ")))
}

fn serialize_math(element: &Value) -> Result<String, String> {
    let content = str_or_empty(get(element, "content"));
    let inline = matches!(get(element, "inline"), Some(Value::Bool(true)));
    if inline {
        Ok(format!("$${content}$$"))
    } else {
        Ok(format!("$$\n{content}\n$$"))
    }
}

fn serialize_extension(element: &Value) -> Result<String, String> {
    let name = str_or_empty(get(element, "name"));
    let options = as_array_or_empty(get(element, "options"));
    let opts = if options.is_empty() {
        String::new()
    } else {
        let rendered: Vec<String> = options
            .iter()
            .map(|nv| {
                format!(
                    "{}=\"{}\"",
                    str_or_empty(get(nv, "name")),
                    str_or_empty(get(nv, "value"))
                )
            })
            .collect();
        format!(" {}", rendered.join(" "))
    };
    let self_closing = match get(element, "content") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(_) => false,
    };
    if self_closing {
        Ok(format!("{{::{name}{opts} /}}"))
    } else {
        Ok(format!(
            "{{::{name}{opts}}}{}{{:/}}",
            str_or_empty(get(element, "content"))
        ))
    }
}

fn serialize_extension_block(element: &Value) -> Result<String, String> {
    let name = str_or_empty(get(element, "name"));
    let mut parts: Vec<String> = Vec::new();
    if let Some(id) = get(element, "id").filter(|v| truthy(Some(v))) {
        parts.push(format!("#{}", str_or_empty(Some(id))));
    }
    for cls in as_array_or_empty(get(element, "classes")) {
        parts.push(format!(".{}", str_or_empty(Some(cls))));
    }
    for nv in as_array_or_empty(get(element, "attributes")) {
        parts.push(format!(
            "{}=\"{}\"",
            str_or_empty(get(nv, "name")),
            str_or_empty(get(nv, "value"))
        ));
    }
    let attrs = if parts.is_empty() {
        String::new()
    } else {
        format!("{{{}}}", parts.join(" "))
    };
    let content = str_or_empty(get(element, "content"));
    let newline = if content.is_empty() || content.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    Ok(format!("::: {name}{attrs}\n{content}{newline}:::"))
}

fn serialize_footnote(element: &Value) -> Result<String, String> {
    let content = str_or_empty(get(element, "content"));
    let lines = ruby_lines(&content);
    let indented: String = lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                line.clone()
            } else {
                format!("    {line}")
            }
        })
        .collect();
    Ok(format!(
        "[^{}]: {indented}",
        str_or_empty(get(element, "id"))
    ))
}

fn serialize_admonition(element: &Value) -> Result<String, String> {
    let admonition_type = str_or_empty(get(element, "admonition_type")).to_uppercase();
    let children = as_array_or_empty(get(element, "children"));
    let mut body = if children.is_empty() {
        str_or_empty(get(element, "content"))
    } else {
        let mut out = String::new();
        for child in children {
            out.push_str(&serialize_inline(child)?);
        }
        out
    };
    if let Some(title) = get(element, "title") {
        if truthy(Some(title)) {
            let title_str = str_or_empty(Some(title));
            if !ruby_strip(&title_str).is_empty() {
                body = format!("**{title_str}**\n\n{body}");
            }
        }
    }
    Ok(format!("> **{admonition_type}:** {body}"))
}

fn serialize_example_block(element: &Value) -> Result<String, String> {
    let children = as_array_or_empty(get(element, "children"));
    let body = if children.is_empty() {
        str_or_empty(get(element, "content"))
    } else {
        let mut rendered: Vec<String> = Vec::new();
        for child in children {
            rendered.push(serialize(child)?);
        }
        rendered.join("\n\n")
    };
    let caption_html = match get(element, "caption") {
        Some(v) if truthy(Some(v)) => {
            format!("<h4>Example: {}</h4>\n", str_or_empty(Some(v)))
        }
        _ => String::new(),
    };
    let inner = if !children.is_empty() {
        body
    } else {
        format!("<p>{body}</p>")
    };
    Ok(format!(
        "<div class=\"example\">\n{caption_html}{inner}\n</div>"
    ))
}

fn serialize_open_block(element: &Value) -> Result<String, String> {
    let children = as_array_or_empty(get(element, "children"));
    let mut rendered: Vec<String> = Vec::new();
    for child in children {
        rendered.push(serialize(child)?);
    }
    let children_md = rendered.join("\n\n");
    let id = get(element, "id").filter(|v| truthy(Some(v)));
    let classes = as_array_or_empty(get(element, "classes"));
    let needs_wrapper = id.is_some() || !classes.is_empty();
    if !needs_wrapper {
        return Ok(children_md);
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(id) = id {
        parts.push(format!("id=\"{}\"", str_or_empty(Some(id))));
    }
    for cls in classes {
        parts.push(format!("class=\"{}\"", str_or_empty(Some(cls))));
    }
    let attrs = if parts.is_empty() {
        String::new()
    } else {
        format!(" {}", parts.join(" "))
    };
    Ok(format!("<div{attrs}>\n{children_md}\n</div>"))
}

fn serialize_sidebar(element: &Value) -> Result<String, String> {
    let title = str_or_empty(get(element, "title"));
    let header = if title.is_empty() {
        String::new()
    } else {
        format!(" {title}")
    };
    let children = as_array_or_empty(get(element, "children"));
    let body = if children.is_empty() {
        ruby_chomp(&str_or_empty(get(element, "content")))
    } else {
        let mut rendered: Vec<String> = Vec::new();
        for child in children {
            rendered.push(serialize(child)?);
        }
        ruby_chomp(&rendered.join("\n\n"))
    };
    Ok(format!(":::info{header}\n{body}\n:::"))
}

fn serialize_verse(element: &Value) -> Result<String, String> {
    let body = str_or_empty(get(element, "content"));
    let attribution = get(element, "attribution").filter(|v| truthy(Some(v)));
    let citetitle = get(element, "citetitle").filter(|v| truthy(Some(v)));
    let attribution_line = if let (Some(attribution), Some(citetitle)) = (attribution, citetitle) {
        format!(
            "\n>\n> — {}, <cite>{}</cite>",
            str_or_empty(Some(attribution)),
            str_or_empty(Some(citetitle))
        )
    } else if let Some(attribution) = attribution {
        format!("\n>\n> — {}", str_or_empty(Some(attribution)))
    } else {
        String::new()
    };
    let mut lines: Vec<String> = Vec::new();
    for line in ruby_lines(&body) {
        lines.push(ruby_rstrip(&format!("> {line}")));
    }
    let joined = lines.join("\n");
    Ok(format!("{joined}{attribution_line}"))
}

fn serialize_pass(element: &Value) -> Result<String, String> {
    let content = str_or_empty(get(element, "content"));
    let stripped = content.trim_start_matches('\n').trim_end_matches('\n');
    let comment_body = if stripped.is_empty() {
        String::new()
    } else {
        format!(" {stripped} ")
    };
    Ok(format!("<!--{comment_body}-->"))
}

fn serialize_literal(element: &Value) -> Result<String, String> {
    let mut body = str_or_empty(get(element, "content"));
    if !body.ends_with('\n') {
        body = format!("{}\n", ruby_chomp(&body));
    }
    Ok(format!("```\n{body}```\n"))
}

fn any_nested(items: &[Value]) -> bool {
    items.iter().any(|term| {
        get(term, "nested")
            .map(|v| truthy(Some(v)))
            .unwrap_or(false)
    })
}

fn serialize_definition_list(element: &Value) -> Result<String, String> {
    let items = as_array_or_empty(get(element, "items"));
    if any_nested(items) {
        render_nested_html_list(items)
    } else {
        render_flat_definition_list(items)
    }
}

fn render_flat_definition_list(items: &[Value]) -> Result<String, String> {
    let mut rendered_items: Vec<String> = Vec::new();
    for term in items {
        let mut lines: Vec<String> = Vec::new();
        let text_children = as_array_or_empty(get(term, "text_children"));
        let term_line = if text_children.is_empty() {
            str_or_empty(get(term, "text"))
        } else {
            let mut out = String::new();
            for child in text_children {
                out.push_str(&serialize_inline(child)?);
            }
            out
        };
        lines.push(term_line);
        for defn in as_array_or_empty(get(term, "definitions")) {
            let inline_content = as_array_or_empty(get(defn, "inline_content"));
            let content_str = if inline_content.is_empty() {
                str_or_empty(get(defn, "content"))
            } else {
                let mut out = String::new();
                for child in inline_content {
                    out.push_str(&serialize_inline(child)?);
                }
                out
            };
            for (i, line) in ruby_lines(&content_str).iter().enumerate() {
                let stripped = ruby_rstrip(line);
                if i > 0 && stripped.is_empty() {
                    continue;
                }
                lines.push(format!(": {stripped}"));
            }
        }
        rendered_items.push(lines.join("\n"));
    }
    Ok(rendered_items.join("\n\n"))
}

fn render_nested_html_list(items: &[Value]) -> Result<String, String> {
    let mut out = String::from("<dl>\n");
    for term in items {
        out.push_str(&render_nested_html_term(term)?);
    }
    out.push_str("</dl>");
    Ok(out)
}

fn render_nested_html_term(term: &Value) -> Result<String, String> {
    let dt = format!("<dt>{}</dt>", str_or_empty(get(term, "text")));
    let mut dds = String::new();
    for defn in as_array_or_empty(get(term, "definitions")) {
        let content_str = ruby_strip(&str_or_empty(get(defn, "content")));
        dds.push_str(&format!("<dd>\n  {content_str}\n</dd>"));
    }
    let nested = match get(term, "nested") {
        Some(nested) if truthy(Some(nested)) => {
            let nested_items = as_array_or_empty(get(nested, "items"));
            format!("\n  {}", render_nested_html_list(nested_items)?)
        }
        _ => String::new(),
    };
    Ok(format!("{dt}\n{dds}{nested}"))
}
