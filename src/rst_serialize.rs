//! reStructuredText format-model JSON -> reStructuredText text.
//!
//! The Rust port of `Ceradoc::Rst::Serializer`: one `serialize_rst_model`
//! entry point, per-element emission dispatched on the model class. Input is
//! the RST model only — converting from CoreModel is `rst_core`'s job, the
//! same transform-then-serialize seam every other lane keeps. An unmodelled
//! class is an `Err`, never a silently accepted `to_s`.

use serde_json::Value;

/// One level of body indentation.
const INDENT: &str = "   ";

/// docutils' section-adornment order: a level with no recorded adornment
/// serializes with the character at its position.
const ADORNMENTS: [&str; 14] = [
    "=", "-", "~", "^", "\"", "'", "`", ":", "+", "*", "_", "#", "<", ">",
];

/// An enumerated list whose recorded enumerator starts with this character
/// numbers automatically.
const AUTOBULLET: &str = "#.";

/// The minimum width of a grid/simple table column.
const TABLE_MIN_WIDTH: usize = 3;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Serialize an RST format-model `Document` to reStructuredText source.
pub fn serialize_rst_model(model: &Value) -> Result<String, String> {
    match type_of(model) {
        Some("Document") => serialize_document(model),
        Some(other) => Err(format!(
            "expected Ceradoc::Rst::Model::Document, got {other}"
        )),
        None => Err(format!(
            "expected Ceradoc::Rst::Model::Document, got {}",
            summarize(model)
        )),
    }
}

/// The adornment character for a 1-based level, `offset` positions already
/// taken (a document title occupies the first one, because reStructuredText
/// assigns hierarchy by order of first use of an adornment style).
pub(crate) fn adornment_for(level: i64, offset: i64) -> &'static str {
    let index = (level - 1 + offset).clamp(0, ADORNMENTS.len() as i64 - 1);
    ADORNMENTS[index as usize]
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
    get(v, key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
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

/// Ruby `Integer#to_i` for an absent or non-numeric attribute.
fn int_of(v: &Value, key: &str) -> i64 {
    match get(v, key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// Ruby `String#strip`.
fn ruby_strip(s: &str) -> String {
    s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
        .to_string()
}

/// Ruby `String#ljust`.
fn ljust(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len >= width {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(width - len))
    }
}

/// Ruby `String#length` counts characters, not bytes.
fn char_len(s: &str) -> usize {
    s.chars().count()
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

/// Serialize one node by its model class. `TableRow` and `TableCell` are
/// absent on purpose: a table renders its own cells, so reaching one
/// standalone is a bug and is an `Err`.
fn serialize_node(node: &Value) -> Result<String, String> {
    match type_of(node) {
        Some("Document") => serialize_document(node),
        Some("Title") => serialize_title(node),
        Some("Section") => serialize_section(node),
        Some("Paragraph") => serialize_paragraph(node),
        Some("Transition") => Ok(transition(node)),
        Some("Comment") => serialize_comment(node),
        Some("BlockQuote") => Ok(indent(&emit_blocks(items_of(node, "blocks"))?)),
        Some("LiteralBlock") => serialize_literal_block(node),
        Some("DoctestBlock") | Some("RawBlock") => Ok(text_of(node, "content")),
        Some("BulletList") => serialize_bullet_list(node),
        Some("EnumeratedList") => serialize_enumerated_list(node),
        Some("ListItem") => serialize_list_item(node, None),
        Some("DefinitionList") => serialize_definition_list(node),
        Some("DefinitionTerm") => serialize_definition_term(node),
        Some("Definition") => Ok(indent(&emit_blocks(items_of(node, "blocks"))?)),
        Some("FieldList") => serialize_field_list(node),
        Some("Field") => serialize_field(node),
        Some("LineBlock") => serialize_line_block(node),
        Some("LineBlockLine") => serialize_line_block_line(node),
        Some("Directive") => serialize_directive(node),
        Some("DirectiveOption") => Ok(directive_option(node)),
        Some("Footnote") | Some("Citation") => serialize_labeled_block(node),
        Some("SubstitutionDefinition") => Ok(substitution_definition(node)),
        Some("Target") => Ok(target(node)),
        // The base Table class renders as the grid flavour; the two concrete
        // subclasses carry no entry of their own beyond the flavour split.
        Some("Table") | Some("GridTable") => serialize_grid_table(node),
        Some("SimpleTable") => serialize_simple_table(node),
        Some("Text") => Ok(escape_text(&text_of(node, "text"))),
        Some("Emphasis") => Ok(format!("*{}*", emit_inlines(items_of(node, "children"))?)),
        Some("Strong") => Ok(format!("**{}**", emit_inlines(items_of(node, "children"))?)),
        Some("Literal") => Ok(format!("``{}``", text_of(node, "text"))),
        Some("InterpretedText") => serialize_interpreted_text(node),
        Some("Reference") => serialize_reference(node),
        Some("FootnoteReference") | Some("CitationReference") => {
            Ok(format!("[{}]_", text_of(node, "label")))
        }
        Some("SubstitutionReference") => Ok(format!("|{}|", text_of(node, "name"))),
        Some("InlineTarget") => Ok(format!("_`{}`", text_of(node, "name"))),
        Some(other) => Err(format!("no RST serializer for {other}")),
        None => Err(format!("no RST serializer for {}", summarize(node))),
    }
}

/// Blocks are separated by one blank line.
fn emit_blocks(blocks: &[Value]) -> Result<String, String> {
    let mut parts = Vec::new();
    for block in blocks {
        parts.push(serialize_node(block)?);
    }
    Ok(parts.join("\n\n"))
}

fn emit_inlines(nodes: &[Value]) -> Result<String, String> {
    let mut out = String::new();
    for node in nodes {
        out.push_str(&serialize_node(node)?);
    }
    Ok(out)
}

/// Indents a nested body by one level, leaving blank lines empty.
fn indent(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("{INDENT}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ---------------------------------------------------------------------------
// Block emission
// ---------------------------------------------------------------------------

fn serialize_document(node: &Value) -> Result<String, String> {
    let mut parts = Vec::new();
    if let Some(title) = get(node, "title").filter(|t| !t.is_null()) {
        parts.push(serialize_title(title)?);
    }
    let blocks = items_of(node, "blocks");
    if !blocks.is_empty() {
        parts.push(emit_blocks(blocks)?);
    }
    Ok(format!("{}\n", parts.join("\n\n")))
}

/// A title line underlined with the level's adornment character, repeated to
/// at least the title's width. An overline is written when the section
/// declares one.
fn serialize_section(node: &Value) -> Result<String, String> {
    let recorded = text_of(node, "adornment");
    // The recorded adornment is a single character; a level with none
    // serializes with the character at its position.
    let adornment: String = if recorded.is_empty() {
        adornment_for(int_of(node, "level"), 0).to_string()
    } else {
        recorded.chars().take(1).collect()
    };
    let title = text_of(node, "title");
    let width = char_len(&title).max(1);
    let mut lines = Vec::new();
    if truthy(get(node, "overline")) {
        lines.push(adornment.repeat(width));
    }
    lines.push(title);
    lines.push(adornment.repeat(width));
    let body = emit_blocks(items_of(node, "blocks"))?;
    if !body.is_empty() {
        lines.push(String::new());
        lines.push(body);
    }
    Ok(lines.join("\n"))
}

/// The promoted document title: same spelling, always underlined.
fn serialize_title(node: &Value) -> Result<String, String> {
    let text = text_of(node, "text");
    let recorded = text_of(node, "adornment");
    let adornment: String = if recorded.is_empty() {
        ADORNMENTS[0].to_string()
    } else {
        recorded.chars().take(1).collect()
    };
    let width = char_len(&text).max(1);
    Ok(format!("{text}\n{}", adornment.repeat(width)))
}

fn serialize_paragraph(node: &Value) -> Result<String, String> {
    let inlines = emit_inlines(items_of(node, "children"))?;
    if inlines.is_empty() {
        Ok(text_of(node, "text"))
    } else {
        Ok(inlines)
    }
}

/// Four or more adornment characters.
fn transition(node: &Value) -> String {
    let adornment = text_of(node, "adornment");
    let adornment = if adornment.is_empty() {
        "-"
    } else {
        &adornment
    };
    adornment.repeat(4)
}

/// `.. text`, with any body indented under it.
fn serialize_comment(node: &Value) -> Result<String, String> {
    let mut lines = vec![ruby_strip(&format!(".. {}", text_of(node, "text")))];
    let body = emit_blocks(items_of(node, "blocks"))?;
    if !body.is_empty() {
        lines.push(String::new());
        lines.push(indent(&body));
    }
    Ok(lines.join("\n"))
}

fn serialize_literal_block(node: &Value) -> Result<String, String> {
    let directive = text_of(node, "directive");
    if directive.is_empty() {
        // A bare `::` line owns the indented block that follows it.
        let content = text_of(node, "content");
        if content.is_empty() {
            return Ok(String::new());
        }
        return Ok(format!("::\n\n{}", indent(&content)));
    }
    // A `.. code:: language` / `.. parsed-literal::` body.
    let language = text_of(node, "language");
    let head = if language.is_empty() {
        format!(".. {directive}::")
    } else {
        format!(".. {directive}:: {language}")
    };
    let content = text_of(node, "content");
    if content.is_empty() {
        Ok(head)
    } else {
        Ok(format!("{head}\n\n{}", indent(&content)))
    }
}

fn serialize_bullet_list(node: &Value) -> Result<String, String> {
    join_items(items_of(node, "items"), None)
}

/// The enumerator family comes from the recorded first marker; the numbering
/// restarts at 1. Ruby writes the computed marker back onto the item, which
/// is not needed here — the marker is passed to the item serializer instead.
fn serialize_enumerated_list(node: &Value) -> Result<String, String> {
    let pattern = {
        let recorded = text_of(node, "enumerator");
        if recorded.is_empty() {
            AUTOBULLET.to_string()
        } else {
            recorded
        }
    };
    join_items(items_of(node, "items"), Some(&pattern))
}

fn join_items(items: &[Value], enumerator: Option<&str>) -> Result<String, String> {
    let mut parts = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let marker = enumerator.map(|pattern| enumerator_for(pattern, index));
        parts.push(serialize_list_item(item, marker.as_deref())?);
    }
    Ok(parts.join("\n"))
}

fn enumerator_for(pattern: &str, index: usize) -> String {
    if pattern.starts_with('#') {
        return pattern.to_string();
    }
    let suffix = if pattern.ends_with(')') { ")" } else { "." };
    // `pattern[/\A[0-9a-zA-Z]*/]`
    let body: String = pattern
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    format!("{}{suffix}", number(&body, index))
}

fn number(body: &str, index: usize) -> String {
    if body.is_empty() {
        return (index + 1).to_string();
    }
    let all_digits = body.chars().all(|c| c.is_ascii_digit());
    if all_digits {
        return (body.parse::<i64>().unwrap_or(0) + index as i64).to_string();
    }
    let mut chars = body.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_lowercase() || c.is_ascii_uppercase() => {
            char::from_u32(c as u32 + index as u32)
                .unwrap_or(c)
                .to_string()
        }
        _ => (index + 1).to_string(),
    }
}

/// List item: `marker text`, nested blocks indented under it.
fn serialize_list_item(node: &Value, marker: Option<&str>) -> Result<String, String> {
    let marker = marker
        .map(str::to_string)
        .unwrap_or_else(|| default_marker(node));
    let inlines = emit_inlines(items_of(node, "children"))?;
    let text = if inlines.is_empty() {
        text_of(node, "text")
    } else {
        inlines
    };
    let mut lines = vec![format!("{marker} {text}")];
    let body = emit_blocks(items_of(node, "blocks"))?;
    if !body.is_empty() {
        lines.push(String::new());
        lines.push(indent(&body));
    }
    Ok(lines.join("\n"))
}

fn default_marker(node: &Value) -> String {
    let marker = text_of(node, "marker");
    if marker.is_empty() {
        "-".to_string()
    } else {
        marker
    }
}

fn serialize_definition_list(node: &Value) -> Result<String, String> {
    let mut parts = Vec::new();
    for item in items_of(node, "items") {
        parts.push(serialize_definition_term(item)?);
    }
    Ok(parts.join("\n"))
}

/// Unindented term, indented definitions.
fn serialize_definition_term(node: &Value) -> Result<String, String> {
    let inlines = emit_inlines(items_of(node, "children"))?;
    let term = if inlines.is_empty() {
        text_of(node, "text")
    } else {
        inlines
    };
    let mut parts = vec![term];
    for definition in items_of(node, "definitions") {
        parts.push(indent(&emit_blocks(items_of(definition, "blocks"))?));
    }
    Ok(parts.join("\n"))
}

fn serialize_field_list(node: &Value) -> Result<String, String> {
    let mut parts = Vec::new();
    for field in items_of(node, "fields") {
        parts.push(serialize_field(field)?);
    }
    Ok(parts.join("\n"))
}

fn serialize_field(node: &Value) -> Result<String, String> {
    let mut lines = vec![ruby_strip(&format!(
        ":{}: {}",
        text_of(node, "name"),
        text_of(node, "value")
    ))];
    let body = emit_blocks(items_of(node, "blocks"))?;
    if !body.is_empty() {
        lines.push(String::new());
        lines.push(indent(&body));
    }
    Ok(lines.join("\n"))
}

/// One `|` per preserved line break.
fn serialize_line_block(node: &Value) -> Result<String, String> {
    let mut parts = Vec::new();
    for line in items_of(node, "lines") {
        parts.push(serialize_line_block_line(line)?);
    }
    Ok(parts.join("\n"))
}

fn serialize_line_block_line(node: &Value) -> Result<String, String> {
    let inlines = emit_inlines(items_of(node, "children"))?;
    let text = if inlines.is_empty() {
        text_of(node, "text")
    } else {
        inlines
    };
    Ok(ruby_strip(&format!(
        "{}| {text}",
        " ".repeat(int_of(node, "indent").max(0) as usize)
    )))
}

/// `.. name:: argument`, options, indented content.
fn serialize_directive(node: &Value) -> Result<String, String> {
    let mut head = format!(".. {}::", text_of(node, "name"));
    let argument = text_of(node, "argument");
    if !argument.is_empty() {
        head = format!("{head} {argument}");
    }
    let mut lines = vec![head];
    for option in items_of(node, "options") {
        lines.push(format!("{INDENT}{}", directive_option(option)));
    }
    let body = emit_blocks(items_of(node, "blocks"))?;
    if !body.is_empty() {
        lines.push(String::new());
        lines.push(indent(&body));
    }
    Ok(lines.join("\n"))
}

fn directive_option(node: &Value) -> String {
    ruby_strip(&format!(
        ":{}: {}",
        text_of(node, "name"),
        text_of(node, "value")
    ))
}

/// Footnote and citation definitions: `.. [label] body`.
fn serialize_labeled_block(node: &Value) -> Result<String, String> {
    let mut lines = vec![ruby_strip(&format!(
        ".. [{}] {}",
        text_of(node, "label"),
        text_of(node, "content")
    ))];
    let body = emit_blocks(items_of(node, "blocks"))?;
    if !body.is_empty() {
        lines.push(String::new());
        lines.push(indent(&body));
    }
    Ok(lines.join("\n"))
}

fn substitution_definition(node: &Value) -> String {
    let mut head = format!(
        ".. |{}| {}::",
        text_of(node, "name"),
        text_of(node, "directive")
    );
    let argument = text_of(node, "argument");
    if !argument.is_empty() {
        head = format!("{head} {argument}");
    }
    head
}

/// `.. _name: uri`, or `.. _name:` for an internal anchor.
fn target(node: &Value) -> String {
    let uri = text_of(node, "uri");
    if uri.is_empty() {
        format!(".. _{}:", text_of(node, "name"))
    } else {
        format!(".. _{}: {uri}", text_of(node, "name"))
    }
}

// ---------------------------------------------------------------------------
// Inline emission
// ---------------------------------------------------------------------------

/// Markup characters are backslash-escaped so the parser reads them back as
/// literal text instead of opening inline markup.
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '|' | '[') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `` `text` `` or `` :role:`text` ``.
fn serialize_interpreted_text(node: &Value) -> Result<String, String> {
    let text = inline_text(node)?;
    let role = text_of(node, "role");
    if role.is_empty() {
        Ok(format!("`{text}`"))
    } else {
        Ok(format!(":{role}:`{text}`"))
    }
}

/// `` `text <uri>`_ ``, `` `text`_ `` or the anonymous `` `text`__ ``.
fn serialize_reference(node: &Value) -> Result<String, String> {
    let text = inline_text(node)?;
    let target = text_of(node, "target");
    if !target.is_empty() {
        return Ok(format!("`{} <{target}>`_", ruby_strip(&text)));
    }
    if truthy(get(node, "anonymous")) {
        return Ok(format!("`{text}`__"));
    }
    Ok(format!("`{text}`_"))
}

/// The grammar captures interpreted-text and reference content literally (no
/// escape processing), so the recorded source spelling is what round-trips;
/// the typed children are only the fallback.
fn inline_text(node: &Value) -> Result<String, String> {
    let text = text_of(node, "text");
    if text.is_empty() {
        emit_inlines(items_of(node, "children"))
    } else {
        Ok(text)
    }
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

// ---------------------------------------------------------------------------
// Tables — shared column geometry of the two flavours
// ---------------------------------------------------------------------------

fn colspan(cell: &Value) -> usize {
    let value = int_of(cell, "colspan");
    if value > 0 {
        value as usize
    } else {
        1
    }
}

fn column_count(rows: &[Value]) -> usize {
    rows.iter()
        .map(|row| items_of(row, "cells").iter().map(colspan).sum::<usize>())
        .max()
        .unwrap_or(0)
}

fn column_widths(rows: &[Value], minimum: usize) -> Vec<usize> {
    let mut widths = vec![minimum; column_count(rows)];
    for row in rows {
        let mut index = 0usize;
        for cell in items_of(row, "cells") {
            let remaining = widths.len().saturating_sub(index);
            if remaining == 0 {
                break;
            }
            let span = colspan(cell).min(remaining);
            widen(&mut widths, index, span, char_len(&text_of(cell, "text")));
            index += span;
        }
    }
    widths
}

/// A spanning cell needs its whole covered column run to be wide enough:
/// merging two adjacent cells into one drops a `| ` + ` ` separator pair,
/// i.e. 3 characters.
fn widen(widths: &mut [usize], index: usize, span: usize, length: usize) {
    if span == 1 {
        widths[index] = widths[index].max(length);
        return;
    }
    let available: usize = widths[index..index + span].iter().sum::<usize>() + 3 * (span - 1);
    let deficit = length.saturating_sub(available);
    if deficit > 0 {
        widths[index + span - 1] += deficit;
    }
}

fn span_width(widths: &[usize], index: usize, span: usize) -> usize {
    widths[index..index + span].iter().sum::<usize>() + 3 * (span - 1)
}

/// The border closing a header row is the header separator. The explicit
/// `header_rows` count decides the boundary for a parsed table (whose rows
/// carry no per-row flag); when the model carries no count, the row flags
/// decide, and consecutive header rows keep going until the last one.
fn closes_header(rows: &[Value], index: usize, header_rows: i64) -> bool {
    if header_rows > 0 {
        index + 1 == (header_rows as usize).min(rows.len())
    } else {
        truthy(get(&rows[index], "header"))
            && !rows
                .get(index + 1)
                .is_some_and(|next| truthy(get(next, "header")))
    }
}

/// Grid table: `+---+` borders, `|`-delimited cells.
fn serialize_grid_table(node: &Value) -> Result<String, String> {
    let rows = items_of(node, "rows");
    if rows.is_empty() {
        return Ok(String::new());
    }
    let header_rows = int_of(node, "header_rows");
    let widths = column_widths(rows, TABLE_MIN_WIDTH);
    let mut lines = vec![grid_border(&widths, '-')];
    for (index, row) in rows.iter().enumerate() {
        lines.push(grid_row_line(row, &widths));
        lines.push(grid_border(
            &widths,
            if closes_header(rows, index, header_rows) {
                '='
            } else {
                '-'
            },
        ));
    }
    Ok(lines.join("\n"))
}

fn grid_border(widths: &[usize], dash: char) -> String {
    let mut out = String::new();
    for width in widths {
        out.push('+');
        out.push_str(&dash.to_string().repeat(width + 2));
    }
    out.push('+');
    out
}

fn grid_row_line(row: &Value, widths: &[usize]) -> String {
    let mut cells = Vec::new();
    let mut index = 0usize;
    for cell in items_of(row, "cells") {
        if index >= widths.len() {
            break;
        }
        let span = colspan(cell).min(widths.len() - index);
        let width = span_width(widths, index, span);
        cells.push(format!("| {} ", ljust(&text_of(cell, "text"), width)));
        index += span;
    }
    while index < widths.len() {
        cells.push(format!("| {} ", ljust("", widths[index])));
        index += 1;
    }
    format!("{}|", cells.join(""))
}

/// Simple table: `====  ====` column-run borders.
fn serialize_simple_table(node: &Value) -> Result<String, String> {
    let rows = items_of(node, "rows");
    if rows.is_empty() {
        return Ok(String::new());
    }
    let header_rows = int_of(node, "header_rows");
    let widths = column_widths(rows, TABLE_MIN_WIDTH);
    let mut lines = vec![simple_border(&widths)];
    for (index, row) in rows.iter().enumerate() {
        lines.push(simple_row_line(row, &widths));
        if closes_header(rows, index, header_rows) {
            lines.push(simple_border(&widths));
        }
    }
    lines.push(simple_border(&widths));
    Ok(lines.join("\n"))
}

fn simple_border(widths: &[usize]) -> String {
    widths
        .iter()
        .map(|width| "=".repeat(*width))
        .collect::<Vec<_>>()
        .join("  ")
}

fn simple_row_line(row: &Value, widths: &[usize]) -> String {
    items_of(row, "cells")
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            let width = widths.get(index).copied().unwrap_or(0);
            ljust(&text_of(cell, "text"), width)
        })
        .collect::<Vec<_>>()
        .join("  ")
        .trim_end()
        .to_string()
}
