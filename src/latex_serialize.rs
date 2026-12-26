//! LaTeX format-model JSON -> LaTeX text.
//!
//! The Rust port of `Ceradoc::Latex::Serializer`. Input is the LaTeX model
//! only: converting from CoreModel is `latex_core`'s job, the same seam the
//! Markdown, AsciiDoc and Selagraph lanes keep. Dispatch is on the model
//! class, and an unmodelled class is an `Err` — never a silently accepted
//! `to_s`.

use serde_json::Value;

/// The `\chapter`/`\section`/… command each sectioning level spells.
const SECTION_COMMANDS: [(&str, &str); 4] = [
    ("0", "chapter"),
    ("1", "section"),
    ("2", "subsection"),
    ("3", "subsubsection"),
];

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Serialize a LaTeX format-model `Document` to LaTeX source.
pub fn serialize_latex_model(model: &Value) -> Result<String, String> {
    match type_of(model) {
        Some("Document") => serialize_document(model),
        Some(other) => Err(format!(
            "expected Ceradoc::Latex::Model::Document, got {other}"
        )),
        None => Err(format!(
            "expected Ceradoc::Latex::Model::Document, got {}",
            summarize(model)
        )),
    }
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn type_of(v: &Value) -> Option<&str> {
    get(v, "type").and_then(Value::as_str)
}

fn items_of<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn summarize(v: &Value) -> String {
    match v {
        Value::Null => "nil".to_string(),
        Value::String(s) => format!("String {s:?}"),
        other => format!("{other}"),
    }
}

/// Ruby `Object#to_s` for a JSON scalar.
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

fn text_of(v: &Value, key: &str) -> String {
    to_s(get(v, key))
}

fn opt_scalar(v: &Value, key: &str) -> Option<String> {
    match get(v, key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(other) => Some(to_s(Some(other))),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
}

/// `Serializer#escape` — the model already holds unescaped source, so the
/// writer puts it back verbatim.
fn escape(value: Option<&Value>) -> String {
    to_s(value)
}

// ---------------------------------------------------------------------------
// Document / block serialization
// ---------------------------------------------------------------------------

fn serialize_document(document: &Value) -> Result<String, String> {
    let mut lines: Vec<String> = Vec::new();
    append_metadata(&mut lines, get(document, "metadata"));
    for block in items_of(document, "blocks") {
        append_block(&mut lines, block)?;
    }
    lines.push("\\end{document}".to_string());
    Ok(lines.join("\n"))
}

/// Only an explicit `\documentclass` is written: a fragment with none must
/// not gain one on re-parse (a synthesized preamble changes the document
/// metadata and stops the model being a fixed point).
fn append_metadata(lines: &mut Vec<String>, metadata: Option<&Value>) {
    let empty = serde_json::json!({"type": "Metadata"});
    let metadata = metadata.unwrap_or(&empty);
    if let Some(document_class) = opt_scalar(metadata, "document_class") {
        lines.push(format!("\\documentclass{{{}}}", escape(Some(&Value::String(document_class)))));
    }
    if let Some(title) = opt_scalar(metadata, "title") {
        lines.push(format!("\\title{{{}}}", escape(Some(&Value::String(title)))));
    }
    if let Some(author) = opt_scalar(metadata, "author") {
        lines.push(format!("\\author{{{}}}", escape(Some(&Value::String(author)))));
    }
    if let Some(date) = opt_scalar(metadata, "date") {
        lines.push(format!("\\date{{{}}}", escape(Some(&Value::String(date)))));
    }
    lines.push("\\begin{document}".to_string());
    lines.push(String::new());
}

fn append_block(lines: &mut Vec<String>, block: &Value) -> Result<(), String> {
    match type_of(block) {
        Some("Section") => append_section(lines, block)?,
        Some("Paragraph") => {
            lines.push(inline_text(items_of(block, "inlines"))?);
            lines.push(String::new());
        }
        Some("OrderedList") => append_list(lines, block, "enumerate")?,
        Some("UnorderedList") => append_list(lines, block, "itemize")?,
        Some("DescriptionList") => append_list(lines, block, "description")?,
        Some("QuoteBlock") => append_environment(lines, block, "quote")?,
        Some("Verbatim") => {
            lines.push("\\begin{verbatim}".to_string());
            lines.push(text_of(block, "content"));
            lines.push("\\end{verbatim}".to_string());
            lines.push(String::new());
        }
        Some("MathBlock") => {
            lines.push(format!("\\[{}\\]", text_of(block, "content")));
            lines.push(String::new());
        }
        Some("Image") => append_image(lines, block)?,
        Some("Figure") => append_figure(lines, block)?,
        Some("Environment") => {
            let name = text_of(block, "name");
            append_environment(lines, block, &name)?
        }
        Some("RawEnvironment") => {
            lines.push(format!("\\begin{{{}}}", text_of(block, "name")));
            let content = text_of(block, "content");
            if !content.is_empty() {
                lines.push(content);
            }
            lines.push(format!("\\end{{{}}}", text_of(block, "name")));
            lines.push(String::new());
        }
        Some("Table") => append_table(lines, block)?,
        Some("RawBlock") => {
            lines.push(text_of(block, "content"));
            lines.push(String::new());
        }
        Some(other) => return Err(format!("unmodelled LaTeX block: {other}")),
        None => {
            return Err(format!(
                "unmodelled LaTeX block: {}",
                summarize(block)
            ))
        }
    }
    Ok(())
}

fn append_blocks(lines: &mut Vec<String>, blocks: &[Value]) -> Result<(), String> {
    for block in blocks {
        append_block(lines, block)?;
    }
    Ok(())
}

/// The grammar reads a section's `\label` only when it follows the heading
/// command immediately (`\section{Title}\label{id}`), so the label is written
/// on the same line.
fn append_section(lines: &mut Vec<String>, section: &Value) -> Result<(), String> {
    let level = text_of(section, "level");
    let command = SECTION_COMMANDS
        .iter()
        .find(|(at, _)| *at == level)
        .map(|(_, command)| *command)
        .unwrap_or("paragraph");
    let mut heading = format!("\\{command}{{{}}}", inline_text(items_of(section, "inlines"))?);
    if let Some(label) = opt_scalar(section, "label") {
        heading.push_str(&format!("\\label{{{}}}", escape(Some(&Value::String(label)))));
    }
    lines.push(heading);
    lines.push(String::new());
    Ok(())
}

fn append_list(
    lines: &mut Vec<String>,
    list: &Value,
    environment: &str,
) -> Result<(), String> {
    lines.push(format!("\\begin{{{environment}}}"));
    for item in items_of(list, "items") {
        append_list_item(lines, item)?;
    }
    lines.push(format!("\\end{{{environment}}}"));
    lines.push(String::new());
    Ok(())
}

fn append_list_item(lines: &mut Vec<String>, item: &Value) -> Result<(), String> {
    let label = match opt_scalar(item, "label") {
        Some(label) => format!("[{}]", escape(Some(&Value::String(label)))),
        None => String::new(),
    };
    let mut blocks: &[Value] = items_of(item, "blocks");
    if type_of(blocks.first().unwrap_or(&Value::Null)) == Some("Paragraph") {
        lines.push(format!(
            "\\item{label} {}",
            inline_text(items_of(&blocks[0], "inlines"))?
        ));
        blocks = &blocks[1..];
    } else {
        lines.push(format!("\\item{label}"));
    }
    for child in blocks {
        if type_of(child) == Some("Paragraph") {
            // A blank line keeps an attached paragraph from being read as a
            // continuation of the item's first line.
            lines.push(String::new());
            lines.push(inline_text(items_of(child, "inlines"))?);
        } else {
            append_block(lines, child)?;
        }
    }
    Ok(())
}

fn append_environment(
    lines: &mut Vec<String>,
    block: &Value,
    environment: &str,
) -> Result<(), String> {
    lines.push(format!("\\begin{{{environment}}}"));
    append_blocks(lines, items_of(block, "blocks"))?;
    lines.push(format!("\\end{{{environment}}}"));
    lines.push(String::new());
    Ok(())
}

fn append_image(lines: &mut Vec<String>, image: &Value) -> Result<(), String> {
    let graphics = format!(
        "\\includegraphics{{{}}}",
        escape(Some(&Value::String(text_of(image, "src"))))
    );
    if truthy(get(image, "caption")) {
        let caption = get(image, "caption").expect("caption present");
        append_float(lines, &graphics, Some(caption), opt_scalar(image, "label"))?
    } else {
        lines.push(graphics);
        if let Some(label) = opt_scalar(image, "label") {
            lines.push(format!("\\label{{{}}}", escape(Some(&Value::String(label)))));
        }
        lines.push(String::new());
    }
    Ok(())
}

fn append_figure(lines: &mut Vec<String>, figure: &Value) -> Result<(), String> {
    let mut body = Vec::new();
    append_blocks(&mut body, items_of(figure, "blocks"))?;
    append_float(
        lines,
        &body.join("\n"),
        get(figure, "caption").filter(|c| !c.is_null()),
        opt_scalar(figure, "label"),
    )
}

fn append_float(
    lines: &mut Vec<String>,
    body: &str,
    caption: Option<&Value>,
    label: Option<String>,
) -> Result<(), String> {
    lines.push("\\begin{figure}".to_string());
    lines.push(body.to_string());
    if let Some(caption) = caption {
        lines.push(format!(
            "\\caption{{{}}}",
            inline_text(items_of(caption, "inlines"))?
        ));
    }
    if let Some(label) = label {
        lines.push(format!("\\label{{{}}}", escape(Some(&Value::String(label)))));
    }
    lines.push("\\end{figure}".to_string());
    lines.push(String::new());
    Ok(())
}

fn append_table(lines: &mut Vec<String>, table: &Value) -> Result<(), String> {
    let mut columns = text_of(table, "columns");
    if columns.is_empty() {
        let width = items_of(table, "rows")
            .iter()
            .map(|row| items_of(row, "cells").len())
            .max()
            .unwrap_or(1)
            .max(1);
        columns = "l".repeat(width);
    }
    lines.push(format!("\\begin{{tabular}}{{{columns}}}"));
    for row in items_of(table, "rows") {
        let mut cells = Vec::new();
        for cell in items_of(row, "cells") {
            cells.push(inline_text(items_of(cell, "inlines"))?);
        }
        lines.push(format!("{} \\\\", cells.join(" & ")));
    }
    lines.push("\\end{tabular}".to_string());
    lines.push(String::new());
    Ok(())
}

// ---------------------------------------------------------------------------
// Inline serialization
// ---------------------------------------------------------------------------

fn inline_text(inlines: &[Value]) -> Result<String, String> {
    let mut out = String::new();
    for inline in inlines {
        out.push_str(&inline_latex(inline)?);
    }
    Ok(out)
}

fn wrap(node: &Value, command: &str) -> Result<String, String> {
    Ok(format!(
        "\\{command}{{{}}}",
        inline_text(items_of(node, "children"))?
    ))
}

fn inline_latex(inline: &Value) -> Result<String, String> {
    match type_of(inline) {
        Some("Text") => Ok(escape(get(inline, "content"))),
        Some("RawInline") => Ok(text_of(inline, "content")),
        Some("Bold") => wrap(inline, "textbf"),
        Some("Italic") => wrap(inline, "emph"),
        Some("Monospace") => wrap(inline, "texttt"),
        Some("Underline") => wrap(inline, "underline"),
        Some("Smallcaps") => wrap(inline, "textsc"),
        Some("Strikethrough") => wrap(inline, "sout"),
        Some("CrossReference") => Ok(format!(
            "\\ref{{{}}}",
            escape(get(inline, "target"))
        )),
        Some("Citation") => Ok(format!(
            "\\cite{}{{{}}}",
            optional_argument(get(inline, "locator")),
            escape(get(inline, "target"))
        )),
        Some("Link") => {
            let label = inline_text(items_of(inline, "children"))?;
            if label.is_empty() {
                Ok(format!("\\url{{{}}}", escape(get(inline, "target"))))
            } else {
                Ok(format!(
                    "\\href{{{}}}{{{label}}}",
                    escape(get(inline, "target"))
                ))
            }
        }
        Some("Multicolumn") => Ok(format!(
            "\\multicolumn{{{}}}{{{}}}{{{}}}",
            text_of(inline, "colspan"),
            escape(get(inline, "column_spec")),
            inline_text(items_of(inline, "children"))?
        )),
        Some("InlineMath") => Ok(format!("${}$", text_of(inline, "content"))),
        Some("Footnote") => Ok(format!(
            "\\footnote{{{}}}",
            inline_text(items_of(inline, "children"))?
        )),
        Some("LineBreak") => Ok("\\\\".to_string()),
        Some(other) => Err(format!("unmodelled LaTeX inline: {other}")),
        None => Err(format!(
            "unmodelled LaTeX inline: {}",
            summarize(inline)
        )),
    }
}

/// The `[…]` of an optional argument, or nothing when the model carries no
/// value for it.
fn optional_argument(value: Option<&Value>) -> String {
    let value = to_s(value);
    if value.is_empty() {
        String::new()
    } else {
        format!("[{value}]")
    }
}
