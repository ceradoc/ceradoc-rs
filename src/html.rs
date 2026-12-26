//! HTML conversion through the moxml processing model, backed by the
//! leptris-rs HTML engine (`moxml` with `leptris-engine`, no quick-xml).
//!
//! CoreModel -> HTML builds a moxml arena via `Document::build` and
//! serializes it with the HTML method. HTML -> CoreModel parses through
//! the leptris HTML4 compatibility lane and walks the moxml element rows.

use moxml::document::{ContentRow, ContentSpec, Document, ElementRow, ElementSpec, QName};
use serde_json::{Map, Value};

use crate::wire;

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn type_of(v: &Value) -> &str {
    get(v, "type").and_then(Value::as_str).unwrap_or("")
}

fn str_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn str_field(v: &Value, key: &str) -> String {
    str_of(get(v, key))
}

fn bool_field(v: &Value, key: &str) -> bool {
    matches!(get(v, key), Some(Value::Bool(true)))
}

fn int_field(v: &Value, key: &str) -> Option<i64> {
    match get(v, key) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    }
}

fn array_field<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn core_node(model: &str, attrs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in attrs {
        map.insert(key.to_string(), value);
    }
    wire::materialize("core", model, &map)
}

// ---------------------------------------------------------------------------
// CoreModel -> HTML
// ---------------------------------------------------------------------------

fn element(name: &str) -> ElementSpec {
    ElementSpec::new(QName::local(name))
}

fn with_attr(spec: ElementSpec, name: &str, value: &str) -> ElementSpec {
    if value.is_empty() {
        spec
    } else {
        spec.attr(QName::local(name), value)
    }
}

fn push_element(parent: &mut ElementSpec, child: ElementSpec) {
    parent.content.push(ContentSpec::Element(child));
}

fn push_text(parent: &mut ElementSpec, text: &str) {
    if !text.is_empty() {
        parent.content.push(ContentSpec::Text(text.to_string()));
    }
}

fn append_node(parent: &mut ElementSpec, node: &Value) -> Result<(), String> {
    let ty = type_of(node);
    if ty == "TextContent" {
        push_text(parent, &str_field(node, "text"));
        return Ok(());
    }
    if ty == "FrontmatterBlock" || ty == "ElementAttribute" || ty == "Metadata" {
        return Ok(());
    }
    push_element(parent, node_to_element(node)?);
    Ok(())
}

fn append_children(spec: &mut ElementSpec, node: &Value) -> Result<(), String> {
    let children = array_field(node, "children");
    if !children.is_empty() {
        for child in children {
            append_node(spec, child)?;
        }
        return Ok(());
    }
    let nested = array_field(node, "nested_elements");
    if !nested.is_empty() {
        for child in nested {
            append_node(spec, child)?;
        }
        return Ok(());
    }
    push_text(spec, &str_field(node, "content"));
    Ok(())
}

fn block_lines_text(node: &Value) -> String {
    let content = str_field(node, "content");
    if !content.is_empty() {
        return content;
    }
    let lines = array_field(node, "lines");
    if !lines.is_empty() {
        return lines
            .iter()
            .map(|line| str_of(Some(line)))
            .collect::<Vec<_>>()
            .join("\n");
    }
    String::new()
}

fn inline_tag(format_type: &str) -> &'static str {
    match format_type {
        "bold" => "strong",
        "italic" => "em",
        "monospace" => "code",
        "highlight" => "mark",
        "strikethrough" => "del",
        "subscript" => "sub",
        "superscript" => "sup",
        "link" | "xref" => "a",
        "stem" => "code",
        "break" => "br",
        "span" => "span",
        _ => "span",
    }
}

fn image_element(node: &Value, inline: bool) -> ElementSpec {
    let src = str_field(node, "src");
    let alt = str_field(node, "alt");
    let width = str_field(node, "width");
    let height = str_field(node, "height");
    let mut img = with_attr(element("img"), "src", &src);
    img = with_attr(img, "alt", &alt);
    img = with_attr(img, "width", &width);
    img = with_attr(img, "height", &height);
    if inline {
        return img;
    }
    let mut figure = with_attr(element("figure"), "id", &str_field(node, "id"));
    push_element(&mut figure, img);
    let caption = str_field(node, "caption");
    if !caption.is_empty() {
        push_element(&mut figure, element("figcaption").text(&caption));
    }
    figure
}

fn list_element(node: &Value) -> ElementSpec {
    let ordered = str_field(node, "marker_type") == "ordered";
    let tag = if ordered { "ol" } else { "ul" };
    let mut list = with_attr(element(tag), "id", &str_field(node, "id"));
    let title = str_field(node, "title");
    if !title.is_empty() {
        list = with_attr(list, "title", &title);
    }
    if ordered {
        if let Some(start) = int_field(node, "start") {
            if start > 1 {
                list = with_attr(list, "start", &start.to_string());
            }
        }
    }
    for item in array_field(node, "items") {
        let mut li = element("li");
        let children = array_field(item, "children");
        if !children.is_empty() {
            for child in children {
                let _ = append_node(&mut li, child);
            }
        } else {
            push_text(&mut li, &str_field(item, "content"));
        }
        let nested = get(item, "nested_list");
        if let Some(nested) = nested {
            if !nested.is_null() {
                if let Ok(spec) = node_to_element(nested) {
                    push_element(&mut li, spec);
                }
            }
        }
        push_element(&mut list, li);
    }
    list
}

fn definition_list_element(node: &Value) -> ElementSpec {
    let mut dl = with_attr(element("dl"), "id", &str_field(node, "id"));
    for item in array_field(node, "items") {
        let term = {
            let term = str_field(item, "term");
            if term.is_empty() {
                array_field(item, "terms")
                    .iter()
                    .map(|t| str_of(Some(t)))
                    .collect::<Vec<_>>()
                    .join(", ")
            } else {
                term
            }
        };
        let mut dt = element("dt");
        push_text(&mut dt, &term);
        push_element(&mut dl, dt);
        let defs = array_field(item, "definitions");
        let mut dd = element("dd");
        if defs.is_empty() {
            if let Some(children) = get(item, "children") {
                if children.is_array() {
                    for child in array_field(item, "children") {
                        let _ = append_node(&mut dd, child);
                    }
                }
            }
        } else {
            for def in defs {
                push_text(&mut dd, &str_of(Some(def)));
            }
        }
        push_element(&mut dl, dd);
    }
    dl
}

fn table_element(node: &Value) -> ElementSpec {
    let mut table = with_attr(element("table"), "id", &str_field(node, "id"));
    let title = str_field(node, "title");
    if !title.is_empty() {
        table = with_attr(table, "title", &title);
    }
    for row in array_field(node, "rows") {
        let header = bool_field(row, "header");
        let mut tr = element("tr");
        for cell in array_field(row, "cells") {
            let mut cell_tag = if header || bool_field(cell, "header") {
                element("th")
            } else {
                element("td")
            };
            if let Some(colspan) = int_field(cell, "colspan") {
                if colspan > 1 {
                    cell_tag = with_attr(cell_tag, "colspan", &colspan.to_string());
                }
            }
            if let Some(rowspan) = int_field(cell, "rowspan") {
                if rowspan > 1 {
                    cell_tag = with_attr(cell_tag, "rowspan", &rowspan.to_string());
                }
            }
            let style = str_field(cell, "style");
            cell_tag = with_attr(cell_tag, "style", &style);
            let children = array_field(cell, "children");
            if !children.is_empty() {
                for child in children {
                    let _ = append_node(&mut cell_tag, child);
                }
            } else {
                push_text(&mut cell_tag, &str_field(cell, "content"));
            }
            push_element(&mut tr, cell_tag);
        }
        if header {
            let mut thead = element("thead");
            push_element(&mut thead, tr);
            push_element(&mut table, thead);
        } else {
            push_element(&mut table, tr);
        }
    }
    table
}

fn node_to_element(node: &Value) -> Result<ElementSpec, String> {
    let ty = type_of(node);
    let fmt = str_field(node, "format_type");
    Ok(match ty {
        "SectionElement" => {
            let mut section = with_attr(element("section"), "id", &str_field(node, "id"));
            let title = str_field(node, "title");
            if !title.is_empty() {
                let level = (int_field(node, "level").unwrap_or(1) + 1).clamp(1, 6);
                push_element(&mut section, element(&format!("h{level}")).text(&title));
            }
            append_children(&mut section, node)?;
            section
        }
        "HeaderElement" => {
            let mut header = with_attr(element("header"), "id", &str_field(node, "id"));
            append_children(&mut header, node)?;
            header
        }
        "ParagraphBlock" => {
            let mut para = with_attr(element("p"), "id", &str_field(node, "id"));
            let title = str_field(node, "title");
            para = with_attr(para, "title", &title);
            let children = array_field(node, "children");
            if children.is_empty() {
                push_text(&mut para, &str_field(node, "content"));
            } else {
                for child in children {
                    append_node(&mut para, child)?;
                }
            }
            para
        }
        "Section" | "Subsection" => {
            let mut section = with_attr(element("section"), "id", &str_field(node, "id"));
            append_children(&mut section, node)?;
            section
        }
        "ListBlock" | "List::Ordered" | "List::Unordered" | "List::Core" => list_element(node),
        "ListItem" => {
            let mut li = element("li");
            append_children(&mut li, node)?;
            li
        }
        "DefinitionList" => definition_list_element(node),
        "DefinitionItem" | "Term" => {
            let mut dt = element("dt");
            push_text(&mut dt, &str_field(node, "term"));
            dt
        }
        "Table" => table_element(node),
        "TableRow" => {
            let mut tr = element("tr");
            if let Some(children) = get(node, "cells") {
                if children.is_array() {
                    for cell in array_field(node, "cells") {
                        let header = bool_field(cell, "header");
                        let mut c = element(if header { "th" } else { "td" });
                        push_text(&mut c, &str_field(cell, "content"));
                        push_element(&mut tr, c);
                    }
                }
            }
            tr
        }
        "TableCell" => {
            let mut cell = element(if bool_field(node, "header") {
                "th"
            } else {
                "td"
            });
            append_children(&mut cell, node)?;
            cell
        }
        "SourceBlock" => {
            let mut pre = with_attr(element("pre"), "id", &str_field(node, "id"));
            pre = with_attr(pre, "title", &str_field(node, "title"));
            let lang = str_field(node, "language");
            let mut code = with_attr(element("code"), "data-lang", &lang);
            push_text(&mut code, &block_lines_text(node));
            push_element(&mut pre, code);
            pre
        }
        "ListingBlock" | "LiteralBlock" | "PassBlock" => {
            let mut pre = with_attr(element("pre"), "id", &str_field(node, "id"));
            pre = with_attr(pre, "title", &str_field(node, "title"));
            if ty == "LiteralBlock" {
                pre = with_attr(pre, "class", "literal");
            }
            push_text(&mut pre, &block_lines_text(node));
            pre
        }
        "QuoteBlock" => {
            let mut quote = with_attr(element("blockquote"), "id", &str_field(node, "id"));
            quote = with_attr(quote, "title", &str_field(node, "title"));
            let children = array_field(node, "children");
            if children.is_empty() {
                push_text(&mut quote, &block_lines_text(node));
            } else {
                for child in children {
                    append_node(&mut quote, child)?;
                }
            }
            quote
        }
        "AnnotationBlock" | "AdmonitionBlock" => {
            let annotation_type = {
                let a = str_field(node, "annotation_type");
                if a.is_empty() {
                    str_field(node, "admonition_type")
                } else {
                    a
                }
            };
            let class = if annotation_type.is_empty() {
                "admonition".to_string()
            } else {
                format!("admonition {annotation_type}")
            };
            let mut div = with_attr(element("div"), "id", &str_field(node, "id"));
            div = with_attr(div, "class", &class);
            let title = str_field(node, "title");
            if !title.is_empty() {
                push_element(&mut div, element("strong").text(&title));
            }
            append_children(&mut div, node)?;
            div
        }
        "ExampleBlock" | "Example" => {
            let mut div = with_attr(element("div"), "id", &str_field(node, "id"));
            div = with_attr(div, "class", "example");
            div = with_attr(div, "title", &str_field(node, "title"));
            append_children(&mut div, node)?;
            div
        }
        "SidebarBlock" | "SideBlock" | "Sidebar" => {
            let mut aside = with_attr(element("aside"), "id", &str_field(node, "id"));
            aside = with_attr(aside, "class", "sidebar");
            aside = with_attr(aside, "title", &str_field(node, "title"));
            append_children(&mut aside, node)?;
            aside
        }
        "AbstractBlock" | "PartIntro" => {
            let mut div = with_attr(element("div"), "id", &str_field(node, "id"));
            div = with_attr(div, "class", "abstract");
            append_children(&mut div, node)?;
            div
        }
        "OpenBlock" | "Block" | "Block::Core" => {
            let mut div = with_attr(element("div"), "id", &str_field(node, "id"));
            div = with_attr(div, "title", &str_field(node, "title"));
            append_children(&mut div, node)?;
            div
        }
        "StemBlock" => {
            let mut div = with_attr(element("div"), "class", "stem");
            push_text(&mut div, &block_lines_text(node));
            div
        }
        "HorizontalRuleBlock" | "ThematicBreak" => element("hr"),
        "Image" => image_element(node, bool_field(node, "inline")),
        "TextContent" => element("span").text(&str_field(node, "text")),
        "BoldElement" => {
            let mut el = element("strong");
            append_children(&mut el, node)?;
            el
        }
        "ItalicElement" => {
            let mut el = element("em");
            append_children(&mut el, node)?;
            el
        }
        "MonospaceElement" => {
            let mut el = element("code");
            append_children(&mut el, node)?;
            el
        }
        "HighlightElement" => {
            let mut el = element("mark");
            append_children(&mut el, node)?;
            el
        }
        "StrikethroughElement" => {
            let mut el = element("del");
            append_children(&mut el, node)?;
            el
        }
        "SubscriptElement" => {
            let mut el = element("sub");
            append_children(&mut el, node)?;
            el
        }
        "SuperscriptElement" => {
            let mut el = element("sup");
            append_children(&mut el, node)?;
            el
        }
        "HardLineBreakElement" => element("br"),
        "LinkElement" => {
            let mut a = element("a");
            a = with_attr(a, "href", &str_field(node, "target"));
            append_children(&mut a, node)?;
            a
        }
        "CrossReferenceElement" => {
            let target = str_field(node, "target");
            let mut a = element("a");
            a = with_attr(a, "href", &format!("#{target}"));
            append_children(&mut a, node)?;
            a
        }
        "StemElement" => {
            let mut el = with_attr(element("code"), "class", "stem");
            append_children(&mut el, node)?;
            el
        }
        "RawInlineElement" => element("span").text(&str_field(node, "content")),
        "InlineElement" => {
            let tag = inline_tag(&fmt);
            let mut el = element(tag);
            if tag == "a" {
                let target = str_field(node, "target");
                let href = if fmt == "xref" && !target.starts_with('#') {
                    format!("#{target}")
                } else {
                    target
                };
                el = with_attr(el, "href", &href);
            }
            if tag == "span" && !fmt.is_empty() {
                el = with_attr(el, "class", &fmt);
            }
            if tag == "br" {
                el
            } else {
                append_children(&mut el, node)?;
                el
            }
        }
        other => {
            let mut div = with_attr(element("div"), "id", &str_field(node, "id"));
            div = with_attr(div, "title", &str_field(node, "title"));
            div = with_attr(div, "class", &format!("element element-{other}"));
            append_children(&mut div, node)?;
            div
        }
    })
}

/// Convert a CoreModel document (or node) to HTML through moxml-rs +
/// leptris-rs.
pub fn core_to_html(core: &Value) -> Result<String, String> {
    let is_document = type_of(core) == "DocumentElement";
    let title = if is_document {
        str_field(core, "title")
    } else {
        String::new()
    };

    let mut html = element("html").attr(QName::local("lang"), "en");
    let mut head = element("head");
    push_element(
        &mut head,
        element("meta").attr(QName::local("charset"), "UTF-8"),
    );
    push_element(
        &mut head,
        element("meta").attr(QName::local("name"), "viewport").attr(
            QName::local("content"),
            "width=device-width, initial-scale=1.0",
        ),
    );
    if !title.is_empty() {
        push_element(&mut head, element("title").text(&title));
    }
    push_element(&mut html, head);

    let mut body = element("body");
    let mut container = element("div").attr(QName::local("class"), "document");
    if is_document {
        if !title.is_empty() {
            push_element(&mut container, element("h1").text(&title));
        }
        for child in array_field(core, "children") {
            append_node(&mut container, child)?;
        }
    } else {
        append_node(&mut container, core)?;
    }
    push_element(&mut body, container);
    push_element(&mut html, body);

    let doc = Document::build(html).map_err(|e| format!("html document: {e}"))?;
    doc.to_html().map_err(|e| format!("html serialize: {e}"))
}

// ---------------------------------------------------------------------------
// HTML -> CoreModel
// ---------------------------------------------------------------------------

fn attr_of<'a>(row: &'a ElementRow, name: &str) -> Option<&'a str> {
    row.attributes
        .iter()
        .find(|a| a.name.local == name)
        .map(|a| a.value.as_str())
}

fn child_rows<'a>(rows: &'a [ElementRow], row: &ElementRow) -> Vec<&'a ElementRow> {
    row.content
        .iter()
        .filter_map(|item| match item {
            ContentRow::Element(ordinal) => rows.get(*ordinal),
            _ => None,
        })
        .collect()
}

fn find_row(rows: &[ElementRow], ordinal: usize, tag: &str) -> Option<usize> {
    let row = rows.get(ordinal)?;
    if row.name.local == tag {
        return Some(ordinal);
    }
    for child in child_rows(rows, row) {
        if let Some(found) = find_row(rows, child.ordinal, tag) {
            return Some(found);
        }
    }
    None
}

fn row_plain_text(rows: &[ElementRow], row: &ElementRow) -> String {
    let mut out = String::new();
    for item in &row.content {
        match item {
            ContentRow::Text(text) | ContentRow::CData(text) => out.push_str(text),
            ContentRow::Element(ordinal) => {
                if let Some(child) = rows.get(*ordinal) {
                    out.push_str(&row_plain_text(rows, child));
                }
            }
            _ => {}
        }
    }
    out
}

fn inline_children(rows: &[ElementRow], row: &ElementRow) -> Vec<Value> {
    let mut out = Vec::new();
    for item in &row.content {
        match item {
            ContentRow::Text(text) | ContentRow::CData(text) => {
                if !text.is_empty() {
                    out.push(core_node(
                        "TextContent",
                        vec![("text", Value::String(text.clone()))],
                    ));
                }
            }
            ContentRow::Element(ordinal) => {
                if let Some(child) = rows.get(*ordinal) {
                    out.push(inline_node(rows, child));
                }
            }
            _ => {}
        }
    }
    out
}

fn inline_node(rows: &[ElementRow], row: &ElementRow) -> Value {
    let tag = row.name.local.as_str();
    let text = row_plain_text(rows, row);
    let children = inline_children(rows, row);
    let with_children = |model: &str, mut attrs: Vec<(&str, Value)>| -> Value {
        if !children.is_empty() {
            attrs.push(("children", Value::Array(children.clone())));
        }
        if !text.is_empty() {
            attrs.push(("content", Value::String(text.clone())));
        }
        core_node(model, attrs)
    };
    match tag {
        "strong" | "b" => with_children("BoldElement", vec![]),
        "em" | "i" => with_children("ItalicElement", vec![]),
        "code" => with_children("MonospaceElement", vec![]),
        "mark" => with_children("HighlightElement", vec![]),
        "del" | "s" => with_children("StrikethroughElement", vec![]),
        "sub" => with_children("SubscriptElement", vec![]),
        "sup" => with_children("SuperscriptElement", vec![]),
        "br" => core_node("HardLineBreakElement", vec![]),
        "img" => core_node(
            "Image",
            vec![
                (
                    "src",
                    Value::String(attr_of(row, "src").unwrap_or_default().into()),
                ),
                (
                    "alt",
                    Value::String(attr_of(row, "alt").unwrap_or_default().into()),
                ),
                ("inline", Value::Bool(true)),
            ],
        ),
        "a" => {
            let href = attr_of(row, "href").unwrap_or_default();
            if let Some(target) = href.strip_prefix('#') {
                with_children(
                    "CrossReferenceElement",
                    vec![("target", Value::String(target.to_string()))],
                )
            } else {
                with_children(
                    "LinkElement",
                    vec![("target", Value::String(href.to_string()))],
                )
            }
        }
        _ => with_children(
            "InlineElement",
            vec![("format_type", Value::String(tag.to_string()))],
        ),
    }
}

fn list_item_node(rows: &[ElementRow], row: &ElementRow) -> Value {
    let children = inline_children(rows, row);
    let text = row_plain_text(rows, row);
    let mut attrs = vec![("content", Value::String(text))];
    if !children.is_empty() {
        attrs.push(("children", Value::Array(children)));
    }
    core_node("ListItem", attrs)
}

fn table_rows<'a>(rows: &'a [ElementRow], table: &ElementRow) -> Vec<&'a ElementRow> {
    let mut out = Vec::new();
    for child in child_rows(rows, table) {
        match child.name.local.as_str() {
            "thead" | "tbody" | "tfoot" => out.extend(table_rows(rows, child)),
            "tr" => out.push(child),
            _ => {}
        }
    }
    out
}

fn convert_block(rows: &[ElementRow], row: &ElementRow) -> Vec<Value> {
    let tag = row.name.local.as_str();
    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let n: i64 = tag[1..].parse().unwrap_or(1);
            let text = row_plain_text(rows, row);
            let mut attrs = vec![
                ("title", Value::String(text)),
                (
                    "level",
                    Value::Number(serde_json::Number::from((n - 1).max(0))),
                ),
            ];
            if let Some(id) = attr_of(row, "id") {
                attrs.push(("id", Value::String(id.to_string())));
            }
            vec![core_node("SectionElement", attrs)]
        }
        "p" => {
            let children = inline_children(rows, row);
            let text = row_plain_text(rows, row);
            let mut attrs = vec![("content", Value::String(text))];
            if !children.is_empty() {
                attrs.push(("children", Value::Array(children)));
            }
            vec![core_node("ParagraphBlock", attrs)]
        }
        "ul" | "ol" => {
            let items: Vec<Value> = child_rows(rows, row)
                .into_iter()
                .filter(|r| r.name.local == "li")
                .map(|r| list_item_node(rows, r))
                .collect();
            let marker = if tag == "ol" { "ordered" } else { "unordered" };
            vec![core_node(
                "ListBlock",
                vec![
                    ("marker_type", Value::String(marker.to_string())),
                    ("items", Value::Array(items)),
                ],
            )]
        }
        "dl" => {
            let mut items = Vec::new();
            let mut current_term: Option<String> = None;
            for child in child_rows(rows, row) {
                match child.name.local.as_str() {
                    "dt" => current_term = Some(row_plain_text(rows, child)),
                    "dd" => {
                        let term = current_term.take().unwrap_or_default();
                        let definition = row_plain_text(rows, child);
                        items.push(core_node(
                            "DefinitionItem",
                            vec![
                                ("term", Value::String(term)),
                                ("definitions", Value::Array(vec![Value::String(definition)])),
                            ],
                        ));
                    }
                    _ => {}
                }
            }
            vec![core_node(
                "DefinitionList",
                vec![("items", Value::Array(items))],
            )]
        }
        "table" => {
            let mut rows_out = Vec::new();
            for tr in table_rows(rows, row) {
                let mut cells = Vec::new();
                let mut header_row = true;
                let mut saw_cell = false;
                for cell in child_rows(rows, tr) {
                    let is_header = cell.name.local == "th";
                    saw_cell = true;
                    header_row &= is_header;
                    cells.push(core_node(
                        "TableCell",
                        vec![
                            ("header", Value::Bool(is_header)),
                            ("content", Value::String(row_plain_text(rows, cell))),
                        ],
                    ));
                }
                if saw_cell {
                    rows_out.push(core_node(
                        "TableRow",
                        vec![
                            ("header", Value::Bool(header_row)),
                            ("cells", Value::Array(cells)),
                        ],
                    ));
                }
            }
            vec![core_node("Table", vec![("rows", Value::Array(rows_out))])]
        }
        "pre" => {
            let language = child_rows(rows, row)
                .iter()
                .find(|r| r.name.local == "code")
                .and_then(|r| attr_of(r, "data-lang"))
                .unwrap_or_default()
                .to_string();
            let content = row_plain_text(rows, row);
            let mut attrs = vec![
                ("content", Value::String(content)),
                ("language", Value::String(language)),
            ];
            if let Some(id) = attr_of(row, "id") {
                attrs.push(("id", Value::String(id.to_string())));
            }
            vec![core_node("SourceBlock", attrs)]
        }
        "blockquote" => vec![core_node(
            "QuoteBlock",
            vec![("content", Value::String(row_plain_text(rows, row)))],
        )],
        "figure" => {
            let img = child_rows(rows, row)
                .into_iter()
                .find(|r| r.name.local == "img");
            let caption = child_rows(rows, row)
                .into_iter()
                .find(|r| r.name.local == "figcaption")
                .map(|r| row_plain_text(rows, r))
                .unwrap_or_default();
            let (src, alt) = match img {
                Some(img) => (
                    attr_of(img, "src").unwrap_or_default().to_string(),
                    attr_of(img, "alt").unwrap_or_default().to_string(),
                ),
                None => (String::new(), String::new()),
            };
            vec![core_node(
                "Image",
                vec![
                    ("src", Value::String(src)),
                    ("alt", Value::String(alt)),
                    ("caption", Value::String(caption)),
                    ("inline", Value::Bool(false)),
                ],
            )]
        }
        "img" => vec![core_node(
            "Image",
            vec![
                (
                    "src",
                    Value::String(attr_of(row, "src").unwrap_or_default().into()),
                ),
                (
                    "alt",
                    Value::String(attr_of(row, "alt").unwrap_or_default().into()),
                ),
                ("inline", Value::Bool(true)),
            ],
        )],
        "hr" => vec![core_node("HorizontalRuleBlock", vec![])],
        "html" | "body" | "div" | "main" | "article" | "section" | "header" | "footer" | "nav"
        | "aside" | "thead" | "tbody" | "tfoot" => {
            let mut out = Vec::new();
            for child in child_rows(rows, row) {
                out.extend(convert_block(rows, child));
            }
            out
        }
        _ => {
            let children = inline_children(rows, row);
            let text = row_plain_text(rows, row);
            let mut attrs = vec![("content", Value::String(text))];
            if !children.is_empty() {
                attrs.push(("children", Value::Array(children)));
            }
            vec![core_node("ParagraphBlock", attrs)]
        }
    }
}

/// Parse HTML through moxml-rs + leptris-rs into CoreModel wire JSON.
pub fn html_to_core(html: &str) -> Result<Value, String> {
    let doc = Document::parse_html4(html.as_bytes()).map_err(|e| format!("html parse: {e}"))?;
    let rows = doc.element_rows();
    if rows.is_empty() {
        return Ok(core_node("DocumentElement", vec![]));
    }
    let body_ordinal = find_row(&rows, 0, "body").unwrap_or(0);
    let body = &rows[body_ordinal];
    let mut children = Vec::new();
    for child in child_rows(&rows, body) {
        children.extend(convert_block(&rows, child));
    }
    let title = children
        .first()
        .filter(|n| type_of(n) == "SectionElement" && int_field(n, "level") == Some(0))
        .map(|n| str_field(n, "title"))
        .unwrap_or_default();
    Ok(core_node(
        "DocumentElement",
        vec![
            ("title", Value::String(title)),
            ("children", Value::Array(children)),
        ],
    ))
}
