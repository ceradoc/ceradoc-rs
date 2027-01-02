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


// ---------------------------------------------------------------------------
// CHAM annotation rendering
// ---------------------------------------------------------------------------

/// Convert a UTF-16 code-unit offset (CHAM §07) to a character index.
fn cham_utf16_to_char_index(text: &str, units: i64) -> usize {
    if units <= 0 {
        return 0;
    }
    let mut acc: i64 = 0;
    for (index, c) in text.chars().enumerate() {
        if acc >= units {
            return index;
        }
        acc += c.len_utf16() as i64;
    }
    text.chars().count()
}

/// One annotated range within a text block (character offsets).
#[derive(Debug, Clone)]
struct ChamRange {
    start: usize,
    end: usize,
    ann_ids: Vec<i64>,
    marker_ids: Vec<i64>,
}

/// The CHAM annotation layer carried on a CoreModel `DocumentElement`
/// (`annotations`, `annotation_markers`): rendered as inline marker spans
/// around the marked text and a notes section listing every annotation.
#[derive(Debug, Default)]
struct ChamHtmlContext {
    annotations: Vec<Value>,
    block_ranges: Vec<Vec<ChamRange>>,
    title_ann_ids: Vec<i64>,
    full_ann_ids: Vec<i64>,
}

impl ChamHtmlContext {
    fn build(core: &Value) -> Option<Self> {
        let annotations: Vec<Value> = array_field(core, "annotations").to_vec();
        if annotations.is_empty() {
            return None;
        }
        let block_texts: Vec<String> = array_field(core, "children")
            .iter()
            .filter(|child| type_of(child) == "ParagraphBlock")
            .map(paragraph_plain_text)
            .collect();
        let mut block_ranges: Vec<Vec<ChamRange>> = vec![Vec::new(); block_texts.len()];
        let selection_context = cham_selection_context(core, &block_texts);

        let mut title_ann_ids = Vec::new();
        let mut full_ann_ids = Vec::new();

        for (index, annotation) in annotations.iter().enumerate() {
            let ann_id = (index + 1) as i64;
            let target = str_field(annotation, "target");
            if target == "@title" {
                title_ann_ids.push(ann_id);
                continue;
            }
            if target == "@full" {
                full_ann_ids.push(ann_id);
                continue;
            }
            if target.starts_with("@range:") {
                if let Some(selection) = crate::cham_target::range_selection_from_raw(&target) {
                    if let Ok(resolved) =
                        crate::cham_selection::resolve_range(&selection_context, &selection)
                    {
                        match resolved.space {
                            crate::cham_selection::SelectionSpace::Title => {
                                title_ann_ids.push(ann_id);
                            }
                            crate::cham_selection::SelectionSpace::Notes => {}
                            crate::cham_selection::SelectionSpace::Text => {
                                for segment in resolved.segments {
                                    let Some(text) = block_texts.get(segment.block) else {
                                        continue;
                                    };
                                    let start = crate::cham_selection::utf16_to_char_index(
                                        text,
                                        segment.start,
                                    );
                                    let end = crate::cham_selection::utf16_to_char_index(
                                        text,
                                        segment.end,
                                    );
                                    if end <= start {
                                        continue;
                                    }
                                    block_ranges[segment.block].push(ChamRange {
                                        start,
                                        end,
                                        ann_ids: vec![ann_id],
                                        marker_ids: Vec::new(),
                                    });
                                }
                            }
                        }
                    }
                }
                continue;
            }
            if let Some(rest) = target.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
                if let Ok(marker_id) = rest.parse::<i64>() {
                    // Attach to the marker range(s) with that id.
                    let mut attached = false;
                    for marker in array_field(core, "annotation_markers") {
                        if int_field(marker, "id") != Some(marker_id) {
                            continue;
                        }
                        let Some(block) = int_field(marker, "block_index") else {
                            continue;
                        };
                        let Some(text) = block_texts.get(block as usize) else {
                            continue;
                        };
                        let offset = int_field(marker, "offset").unwrap_or(0);
                        let length = int_field(marker, "length").unwrap_or(0);
                        let start = cham_utf16_to_char_index(text, offset);
                        let end = cham_utf16_to_char_index(text, offset + length);
                        block_ranges[block as usize].push(ChamRange {
                            start,
                            end,
                            ann_ids: vec![ann_id],
                            marker_ids: vec![marker_id],
                        });
                        attached = true;
                    }
                    if attached {
                        continue;
                    }
                }
            }
            if let Some((block, start, end)) = resolve_cham_range(&target, &block_texts) {
                block_ranges[block].push(ChamRange {
                    start,
                    end,
                    ann_ids: vec![ann_id],
                    marker_ids: Vec::new(),
                });
            }
        }
        // Merge ranges sharing the same (block, start, end, marker set) so a
        // marker annotated by several entries renders as one span.
        for ranges in &mut block_ranges {
            let mut merged: Vec<ChamRange> = Vec::new();
            for range in ranges.drain(..) {
                if let Some(existing) = merged.iter_mut().find(|r| {
                    r.start == range.start && r.end == range.end && r.marker_ids == range.marker_ids
                }) {
                    existing.ann_ids.extend(range.ann_ids);
                    existing.ann_ids.sort_unstable();
                    existing.ann_ids.dedup();
                } else {
                    merged.push(range);
                }
            }
            *ranges = merged;
        }
        Some(Self {
            annotations,
            block_ranges,
            title_ann_ids,
            full_ann_ids,
        })
    }

    fn ranges_for_block(&self, block: usize) -> &[ChamRange] {
        self.block_ranges
            .get(block)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn notes_element(&self) -> ElementSpec {
        let mut section =
            with_attr(element("section"), "id", "annotations").attr(
                QName::local("class"),
                "annotations",
            );
        let mut order: Vec<String> = Vec::new();
        for annotation in &self.annotations {
            let name = str_field(annotation, "section_name");
            let name = if name.is_empty() {
                "Annotations".to_string()
            } else {
                name
            };
            if !order.contains(&name) {
                order.push(name);
            }
        }
        for name in order {
            push_element(
                &mut section,
                element("h2")
                    .attr(QName::local("class"), "annotations-section")
                    .text(&name),
            );
            for (index, annotation) in self.annotations.iter().enumerate() {
                let section_name = str_field(annotation, "section_name");
                let section_name = if section_name.is_empty() {
                    "Annotations".to_string()
                } else {
                    section_name
                };
                if section_name != name {
                    continue;
                }
                let ann_id = index + 1;
                let kind = str_field(annotation, "kind");
                let target = str_field(annotation, "target");
                let mut article = element("article");
                article = with_attr(article, "id", &format!("ann-{ann_id}"));
                article = with_attr(article, "class", "annotation");
                article = with_attr(article, "data-ann-id", &ann_id.to_string());
                article = with_attr(article, "data-kind", &kind);
                article = with_attr(article, "data-target", &target);
                if let Some(marker_id) = int_field(annotation, "marker_id") {
                    article = with_attr(article, "data-marker-id", &marker_id.to_string());
                }
                let mut header = element("header");
                header = with_attr(header, "class", "annotation-header");
                push_element(
                    &mut header,
                    element("span")
                        .attr(QName::local("class"), "annotation-kind")
                        .text(&kind),
                );
                push_element(
                    &mut header,
                    element("span")
                        .attr(QName::local("class"), "annotation-target")
                        .text(&target),
                );
                push_element(&mut article, header);

                let params = array_field(annotation, "params");
                let extra_params = array_field(annotation, "extra_params");
                if !params.is_empty() || !extra_params.is_empty() {
                    let mut dl = element("dl").attr(QName::local("class"), "annotation-params");
                    for param in params.iter().chain(extra_params.iter()) {
                        let key = str_field(param, "key");
                        let value = str_field(param, "value");
                        if key.is_empty() {
                            continue;
                        }
                        push_element(&mut dl, element("dt").text(&key));
                        push_element(&mut dl, element("dd").text(&value));
                    }
                    push_element(&mut article, dl);
                }

                let headword = str_field(annotation, "headword");
                let value = str_field(annotation, "value");
                if !headword.is_empty() || !value.is_empty() {
                    let mut p = element("p").attr(QName::local("class"), "annotation-value");
                    if !headword.is_empty() {
                        let mut hw = element("span");
                        hw = with_attr(hw, "class", "annotation-headword");
                        push_text(&mut hw, &headword);
                        push_element(&mut p, hw);
                    }
                    let value = value.trim_start_matches('\n').trim_end_matches('\n');
                    push_text(&mut p, value);
                    push_element(&mut article, p);
                }

                let meta_fields: [(&str, &str); 8] = [
                    ("contributor", "contributor"),
                    ("role", "role"),
                    ("dynasty", "dynasty"),
                    ("era", "era"),
                    ("era_code", "eraCode"),
                    ("era_year", "era_year"),
                    ("iso", "iso"),
                    ("nature", "nature"),
                ];
                let present: Vec<(&str, String)> = meta_fields
                    .iter()
                    .filter_map(|(key, label)| {
                        let value = str_field(annotation, key);
                        if value.is_empty() {
                            None
                        } else {
                            Some((*label, value))
                        }
                    })
                    .collect();
                if !present.is_empty() {
                    let mut dl = element("dl").attr(QName::local("class"), "annotation-meta");
                    for (label, value) in present {
                        push_element(&mut dl, element("dt").text(label));
                        push_element(&mut dl, element("dd").text(&value));
                    }
                    push_element(&mut article, dl);
                }
                push_element(&mut section, article);
            }
        }
        section
    }
}

fn paragraph_plain_text(node: &Value) -> String {
    let children = array_field(node, "children");
    if children.is_empty() {
        return str_field(node, "content");
    }
    let mut out = String::new();
    for child in children {
        if type_of(child) == "TextContent" {
            out.push_str(&str_field(child, "text"));
        } else {
            out.push_str(&str_field(child, "content"));
        }
    }
    if out.is_empty() {
        str_field(node, "content")
    } else {
        out
    }
}

fn cham_selection_context(core: &Value, blocks: &[String]) -> crate::cham_selection::SelectionContext {
    use crate::cham_selection::{
        SelectionBlock, SelectionContext, SelectionMarker, SelectionTextSection,
    };
    let markers = array_field(core, "annotation_markers")
        .iter()
        .filter_map(|marker| {
            Some(SelectionMarker {
                id: int_field(marker, "id")?,
                block_index: int_field(marker, "block_index")?,
                offset: int_field(marker, "offset")?,
                length: int_field(marker, "length")?,
            })
        })
        .collect();
    let text_sections = array_field(core, "annotation_text_sections")
        .iter()
        .filter_map(|section| {
            Some(SelectionTextSection {
                index: int_field(section, "index")?,
                start_block: int_field(section, "start_block")?,
                end_block: int_field(section, "end_block")?,
            })
        })
        .collect();
    let section_entry_counts = array_field(core, "annotation_sections")
        .iter()
        .map(|section| int_field(section, "entry_count").unwrap_or(0).max(0) as usize)
        .collect();
    SelectionContext {
        blocks: blocks
            .iter()
            .map(|text| SelectionBlock {
                text: text.clone(),
                display: text.clone(),
            })
            .collect(),
        markers,
        text_sections,
        section_entry_counts,
    }
}

/// Resolve a positional CHAM target (`@verse:L:C[-E]`, `@position:…`,
/// `@v:L`, `@[quote]`, `@L[quote]`) to `(block, start_char, end_char)`.
fn resolve_cham_range(target: &str, blocks: &[String]) -> Option<(usize, usize, usize)> {
    if let Some(rest) = target
        .strip_prefix("@verse:")
        .or_else(|| target.strip_prefix("@position:"))
    {
        let mut parts = rest.splitn(2, ':');
        let line = parts.next()?.parse::<usize>().ok()?;
        let text = blocks.get(line)?;
        let spec = match parts.next() {
            Some(spec) => spec,
            None => return Some((line, 0, text.chars().count())),
        };
        let (char_part, end_part) = match spec.split_once('-') {
            Some((c, e)) => (c, Some(e)),
            None => (spec, None),
        };
        let char_offset = if char_part.is_empty() {
            0
        } else {
            char_part.parse::<i64>().ok()?
        };
        let end_utf16 = match end_part {
            Some(end) => end.parse::<i64>().ok()?,
            None => char_offset + 1,
        };
        let start = cham_utf16_to_char_index(text, char_offset);
        let end = cham_utf16_to_char_index(text, end_utf16);
        return Some((line, start, end.max(start)));
    }
    if let Some(rest) = target.strip_prefix("@v:") {
        let line = rest.parse::<usize>().ok()?;
        let text = blocks.get(line)?;
        return Some((line, 0, text.chars().count()));
    }
    if let Some(rest) = target.strip_prefix('@') {
        if let Some(open) = rest.find('[') {
            if rest.ends_with(']') {
                let hint = &rest[..open];
                let quote = &rest[open + 1..rest.len() - 1];
                if quote.is_empty() {
                    return None;
                }
                let candidates: Vec<(usize, usize, usize)> = blocks
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| hint.is_empty() || hint.parse::<usize>().ok() == Some(*index))
                    .filter_map(|(index, text)| {
                        let char_start = text.find(quote)?;
                        let char_index = text[..char_start].chars().count();
                        let char_len = quote.chars().count();
                        Some((index, char_index, char_index + char_len))
                    })
                    .collect();
                if candidates.len() == 1 {
                    return Some(candidates[0]);
                }
            }
        }
    }
    None
}

/// Push `text` into `parent`, wrapping ranges covered by CHAM annotation
/// ranges in `<span class="cham-annotation" data-marker-ids="…"
/// data-ann-ids="…">`.
fn push_annotated_text(parent: &mut ElementSpec, text: &str, ranges: &[ChamRange]) {
    if ranges.is_empty() {
        push_text(parent, text);
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut boundaries: Vec<usize> = vec![0, chars.len()];
    for range in ranges {
        boundaries.push(range.start.min(chars.len()));
        boundaries.push(range.end.min(chars.len()));
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    for pair in boundaries.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end {
            continue;
        }
        let mut ann_ids: Vec<i64> = Vec::new();
        let mut marker_ids: Vec<i64> = Vec::new();
        for range in ranges {
            if range.start <= start && end <= range.end && range.end > range.start {
                ann_ids.extend(range.ann_ids.iter().copied());
                marker_ids.extend(range.marker_ids.iter().copied());
            }
        }
        ann_ids.sort_unstable();
        ann_ids.dedup();
        marker_ids.sort_unstable();
        marker_ids.dedup();
        let segment: String = chars[start..end].iter().collect();
        if ann_ids.is_empty() && marker_ids.is_empty() {
            push_text(parent, &segment);
        } else {
            let mut span = element("span").attr(QName::local("class"), "cham-annotation");
            if !marker_ids.is_empty() {
                span = with_attr(
                    span,
                    "data-marker-ids",
                    &marker_ids
                        .iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            if !ann_ids.is_empty() {
                span = with_attr(
                    span,
                    "data-ann-ids",
                    &ann_ids
                        .iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            push_text(&mut span, &segment);
            push_element(parent, span);
        }
    }
}

fn cham_annotated_span(ann_ids: &[i64], text: &str) -> ElementSpec {
    let mut span = element("span").attr(QName::local("class"), "cham-annotation");
    span = with_attr(
        span,
        "data-ann-ids",
        &ann_ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(" "),
    );
    push_text(&mut span, text);
    span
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

    let cham_ctx = if is_document {
        ChamHtmlContext::build(core)
    } else {
        None
    };

    let mut body = element("body");
    let mut container = element("div").attr(QName::local("class"), "document");
    if is_document {
        if let Some(ctx) = &cham_ctx {
            if !ctx.full_ann_ids.is_empty() {
                container = with_attr(
                    container,
                    "data-ann-ids",
                    &ctx.full_ann_ids
                        .iter()
                        .map(|id| id.to_string())
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
        }
        if !title.is_empty() {
            let mut h1 = element("h1");
            match &cham_ctx {
                Some(ctx) if !ctx.title_ann_ids.is_empty() => {
                    push_element(&mut h1, cham_annotated_span(&ctx.title_ann_ids, &title));
                }
                _ => push_text(&mut h1, &title),
            }
            push_element(&mut container, h1);
        }
        let mut paragraph_index = 0usize;
        for child in array_field(core, "children") {
            let is_paragraph = type_of(child) == "ParagraphBlock";
            let ranges: &[ChamRange] = match &cham_ctx {
                Some(ctx) if is_paragraph => ctx.ranges_for_block(paragraph_index),
                _ => &[],
            };
            if !ranges.is_empty() {
                let mut para = with_attr(element("p"), "id", &str_field(child, "id"));
                para = with_attr(para, "title", &str_field(child, "title"));
                push_annotated_text(&mut para, &paragraph_plain_text(child), ranges);
                push_element(&mut container, para);
            } else {
                append_node(&mut container, child)?;
            }
            if is_paragraph {
                paragraph_index += 1;
            }
        }
        if let Some(ctx) = &cham_ctx {
            push_element(&mut container, ctx.notes_element());
        }
    } else {
        append_node(&mut container, core)?;
    }
    push_element(&mut body, container);
    push_element(&mut html, body);

    let doc = Document::build(html).map_err(|e| format!("html document: {e}"))?;
    serialize_html_document(&doc)
}

/// Serializes a built arena with the HTML method.
///
/// moxml 0.1.19 gates its HTML face (`parse_html4` / `to_html`) off
/// wasm32 together with its leptris engine, so wasm serializes the
/// arena through the leptris crate's HTML method directly.
fn serialize_html_document(doc: &Document) -> Result<String, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        doc.to_html().map_err(|e| format!("html serialize: {e}"))
    }
    #[cfg(target_arch = "wasm32")]
    {
        serialize_rows_html(&doc.element_rows())
    }
}

#[cfg(target_arch = "wasm32")]
fn serialize_rows_html(rows: &[ElementRow]) -> Result<String, String> {
    if rows.is_empty() {
        return Err("html document: no root element".to_string());
    }
    let ldoc = leptris::Document::parse_html(b"").map_err(|e| format!("html document: {e}"))?;
    let root = leptris_node_from_row(&ldoc, rows, 0)?;
    ldoc.set_root(root)
        .map_err(|e| format!("html document: {e}"))?;
    leptris::serialize_html(&ldoc, 0, false, false).map_err(|e| format!("html serialize: {e}"))
}

#[cfg(target_arch = "wasm32")]
fn leptris_node_from_row<'a>(
    ldoc: &'a leptris::Document,
    rows: &[ElementRow],
    ordinal: usize,
) -> Result<leptris::Node<'a>, String> {
    let row = rows
        .get(ordinal)
        .ok_or_else(|| "html document: missing row".to_string())?;
    let name = row.name.qualified();
    let node = ldoc
        .create_element(&name)
        .map_err(|e| format!("html document: {name}: {e}"))?;
    let elem = node
        .element()
        .ok_or_else(|| "html document: element creation failed".to_string())?;
    for decl in &row.namespaces {
        elem.add_namespace_definition(decl.prefix.as_deref(), &decl.uri)
            .map_err(|e| format!("html document: {e}"))?;
    }
    for attr in &row.attributes {
        let attr_name = attr.name.qualified();
        elem.set_attribute(&attr_name, &attr.value)
            .map_err(|e| format!("html document: {attr_name}: {e}"))?;
    }
    for item in &row.content {
        let child = match item {
            ContentRow::Element(child) => leptris_node_from_row(ldoc, rows, *child)?,
            ContentRow::Text(text) => ldoc
                .create_text(text)
                .map_err(|e| format!("html document: {e}"))?,
            ContentRow::CData(text) => ldoc
                .create_cdata(text)
                .map_err(|e| format!("html document: {e}"))?,
            ContentRow::Comment(text) => ldoc
                .create_comment(text)
                .map_err(|e| format!("html document: {e}"))?,
            ContentRow::ProcessingInstruction { target, data } => ldoc
                .create_pi(target, data)
                .map_err(|e| format!("html document: {e}"))?,
            ContentRow::EntityReference(name) => ldoc
                .create_text(&format!("&{name};"))
                .map_err(|e| format!("html document: {e}"))?,
        };
        elem.add_child(child)
            .map_err(|e| format!("html document: {e}"))?;
    }
    Ok(node)
}

/// Parses HTML through the HTML4 compatibility lane into element rows.
///
/// moxml 0.1.19 gates its HTML face (`parse_html4` / `to_html`) off
/// wasm32 together with its leptris engine; there the leptris crate is
/// used directly and its DOM is flattened into the same row shape.
fn html_rows(html: &str) -> Result<Vec<ElementRow>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let doc =
            Document::parse_html4(html.as_bytes()).map_err(|e| format!("html parse: {e}"))?;
        Ok(doc.element_rows())
    }
    #[cfg(target_arch = "wasm32")]
    {
        html_rows_from_leptris(html)
    }
}

#[cfg(target_arch = "wasm32")]
fn html_rows_from_leptris(html: &str) -> Result<Vec<ElementRow>, String> {
    let doc = leptris::Document::parse_html4(html.as_bytes())
        .map_err(|e| format!("html parse: {e}"))?;
    let mut rows = Vec::new();
    if let Some(root) = doc.root() {
        collect_leptris_row(&root, None, 0, &mut rows)?;
    }
    Ok(rows)
}

#[cfg(target_arch = "wasm32")]
fn collect_leptris_row(
    elem: &leptris::Element<'_>,
    parent: Option<usize>,
    depth: usize,
    rows: &mut Vec<ElementRow>,
) -> Result<usize, String> {
    use moxml::document::{Attribute, NamespaceDecl};
    use std::sync::Arc;

    let ordinal = rows.len();
    let attributes: Vec<Attribute> = elem
        .attribute_rows()
        .map_err(|e| format!("html parse: {e}"))?
        .into_iter()
        .map(|row| {
            let (prefix, local) = match row.prefix.as_deref() {
                Some(p) => {
                    let stripped = row
                        .name
                        .strip_prefix(p)
                        .and_then(|rest| rest.strip_prefix(':'))
                        .unwrap_or(&row.name)
                        .to_string();
                    (Some(p.to_string()), stripped)
                }
                None => (None, row.name.clone()),
            };
            Attribute::new(
                QName {
                    prefix,
                    local,
                    namespace: row.namespace.map(Arc::from),
                },
                &row.value,
            )
        })
        .collect();
    let attribute_spans = vec![None; attributes.len()];
    let namespaces: Vec<NamespaceDecl> = elem
        .namespace_declarations()
        .into_iter()
        .map(|decl| NamespaceDecl {
            prefix: decl.prefix.map(str::to_string),
            uri: decl.uri.to_string(),
        })
        .collect();
    rows.push(ElementRow {
        ordinal,
        parent,
        depth,
        name: QName {
            prefix: elem.prefix().map(str::to_string),
            local: elem.name().to_string(),
            namespace: elem.namespace_uri().map(Arc::from),
        },
        namespaces,
        attributes,
        content: Vec::new(),
        span: None,
        attribute_spans,
    });
    let mut content = Vec::new();
    for node in elem.child_nodes() {
        match node.kind() {
            leptris::NodeKind::Element => {
                let child = node
                    .element()
                    .ok_or_else(|| "html parse: invalid element node".to_string())?;
                let child_ordinal = collect_leptris_row(&child, Some(ordinal), depth + 1, rows)?;
                content.push(ContentRow::Element(child_ordinal));
            }
            leptris::NodeKind::Text => content.push(ContentRow::Text(
                node.text().unwrap_or("").to_string(),
            )),
            leptris::NodeKind::CData => content.push(ContentRow::CData(
                node.text().unwrap_or("").to_string(),
            )),
            leptris::NodeKind::Comment => content.push(ContentRow::Comment(
                node.text().unwrap_or("").to_string(),
            )),
            leptris::NodeKind::Pi => content.push(ContentRow::ProcessingInstruction {
                target: node.pi_target().unwrap_or("").to_string(),
                data: node.text().unwrap_or("").to_string(),
            }),
            _ => {}
        }
    }
    rows[ordinal].content = content;
    Ok(ordinal)
}

// ---------------------------------------------------------------------------
// HTML -> CoreModel (the Rust port of Ruby's Ceradoc::Html converters)
//
// The shape follows the Ruby lane (`Ceradoc::Html.parse_to_core`) exactly:
// inline runs are `TextElement` nodes (flat `content` plus a
// `nested_elements` subtree for styled runs), headings are `SectionElement`
// nodes with a title-generated id, and a leading h1 is lifted to the
// document title. The handler behavior mirrors the Ruby converter classes
// (p, h, ul/ol/li, pre, table/tr/td/th, blockquote, strong/em/code, a).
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

/// `Handlers::Inline`-style text extraction over a built CoreModel wire node
/// (`CoreModel::InlineContent.text_of`).
fn inline_text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Object(_) => {
            let ty = type_of(value);
            match ty {
                "TextContent" => str_field(value, "text"),
                "DocumentElement" | "SectionElement" | "PreambleElement" | "HeaderElement" => {
                    array_field(value, "children")
                        .iter()
                        .map(inline_text_of)
                        .collect::<Vec<_>>()
                        .join("")
                }
                t if t.ends_with("Element") => {
                    let content = str_field(value, "content");
                    if !content.is_empty() {
                        return content;
                    }
                    let nested = array_field(value, "nested_elements");
                    if !nested.is_empty() {
                        return nested.iter().map(inline_text_of).collect::<Vec<_>>().join("");
                    }
                    array_field(value, "children")
                        .iter()
                        .map(inline_text_of)
                        .collect::<Vec<_>>()
                        .join("")
                }
                t if t.ends_with("Block") => {
                    let children = array_field(value, "children");
                    if !children.is_empty() {
                        children.iter().map(inline_text_of).collect::<Vec<_>>().join("")
                    } else {
                        str_field(value, "content")
                    }
                }
                _ => {
                    let content = str_field(value, "content");
                    if !content.is_empty() {
                        content
                    } else {
                        str_field(value, "title")
                    }
                }
            }
        }
        other => other.to_string(),
    }
}

fn is_inline_model(type_name: &str) -> bool {
    type_name.ends_with("Element")
        && !matches!(
            type_name,
            "DocumentElement" | "SectionElement" | "PreambleElement" | "HeaderElement"
        )
}

fn escape_link_markers(text: &str) -> String {
    if !text.contains("<<") {
        return text.to_string();
    }
    use regex::Regex;
    use std::sync::OnceLock;
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"<<([^ ][^>]*)>>").expect("regex"));
    re.replace_all(text, "\\<<$1>>").to_string()
}

/// The Ruby Text converter's `cleanup_html_text`.
fn clean_text(text: &str) -> String {
    let text = text.replace('\u{A0}', "&nbsp;");
    let text = text.trim_matches('\n');
    let mut inner = String::new();
    for ch in text.chars() {
        let c = if ch == '\n' || ch == '\t' { ' ' } else { ch };
        if c == ' ' && inner.ends_with(' ') {
            continue;
        }
        inner.push(c);
    }
    escape_link_markers(&inner)
}

fn text_element(content: &str) -> Value {
    core_node(
        "TextElement",
        vec![("content", Value::String(content.to_string()))],
    )
}

fn text_value(text: &str) -> Option<Value> {
    if text.trim().is_empty() {
        return None;
    }
    Some(text_element(&clean_text(text)))
}

fn bypass_tag(tag: &str) -> bool {
    matches!(
        tag,
        "html"
            | "body"
            | "document"
            | "span"
            | "thead"
            | "tbody"
            | "tfoot"
            | "abbr"
            | "acronym"
            | "address"
            | "main"
            | "header"
            | "footer"
            | "nav"
            | "section"
            | "article"
            | "small"
            | "big"
            | "del"
            | "ins"
            | "s"
            | "strike"
            | "details"
            | "summary"
            | "figure"
            | "form"
            | "label"
            | "fieldset"
            | "legend"
            | "option"
            | "optgroup"
            | "select"
            | "dialog"
            | "dl-menu"
    )
}

fn convert_children(
    rows: &[ElementRow],
    row: &ElementRow,
    ancestors: &[String],
    skip_a: bool,
) -> Vec<Value> {
    let mut out = Vec::new();
    for item in &row.content {
        match item {
            ContentRow::Text(text) | ContentRow::CData(text) => {
                if let Some(node) = text_value(text) {
                    out.push(node);
                }
            }
            ContentRow::Element(ordinal) => {
                let Some(child) = rows.get(*ordinal) else {
                    continue;
                };
                if skip_a && child.name.local == "a" {
                    continue;
                }
                out.extend(convert_element(rows, child, ancestors));
            }
            _ => {}
        }
    }
    out
}

fn convert_element(
    rows: &[ElementRow],
    row: &ElementRow,
    ancestors: &[String],
) -> Vec<Value> {
    let tag = row.name.local.as_str();
    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => vec![heading(rows, row, ancestors)],
        "p" => vec![paragraph(rows, row, ancestors)],
        "ul" | "ol" | "dir" => vec![list_block(rows, row, ancestors, tag)],
        "li" => vec![list_item(rows, row, ancestors)],
        "pre" => vec![pre_block(rows, row)],
        "table" => vec![table_block(rows, row, ancestors)],
        "blockquote" => vec![quote_block(rows, row, ancestors)],
        "strong" | "b" => {
            markup(rows, row, ancestors, "BoldElement", &["strong", "b"])
        }
        "em" | "i" | "cite" => {
            markup(rows, row, ancestors, "ItalicElement", &["em", "i", "cite"])
        }
        "code" | "tt" | "kbd" | "samp" | "var" => markup(
            rows,
            row,
            ancestors,
            "MonospaceElement",
            &["code", "tt", "kbd", "samp", "var"],
        ),
        "a" => link(rows, row, ancestors),
        "br" => vec![core_node("HardLineBreakElement", vec![])],
        "hr" => vec![core_node("HorizontalRuleBlock", vec![])],
        "div" => vec![open_block(rows, row, ancestors)],
        "aside" => vec![sidebar_block(rows, row, ancestors)],
        _ if bypass_tag(tag) => convert_children(rows, row, ancestors, false),
        _ => convert_children(rows, row, ancestors, false),
    }
}

fn heading(rows: &[ElementRow], row: &ElementRow, ancestors: &[String]) -> Value {
    let level_int: i64 = row
        .name
        .local
        .as_str()
        .get(1..)
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    let content = convert_children(rows, row, ancestors, true);
    let title = content
        .iter()
        .map(inline_text_of)
        .collect::<String>()
        .trim()
        .to_string();
    // CoreModel section levels are 0-based for the markup heading number:
    // h1 (document title) is level 0, h2 the first body section is level 1.
    let level = (level_int - 1).max(0);
    let mut attrs = vec![
        ("title", Value::String(title)),
        ("level", Value::Number(level.into())),
        ("children", Value::Array(vec![])),
    ];
    if let Some(id) = attr_of(row, "id") {
        if !id.is_empty() {
            attrs.push(("id", Value::String(id.to_string())));
        }
    }
    core_node("SectionElement", attrs)
}

fn paragraph(rows: &[ElementRow], row: &ElementRow, ancestors: &[String]) -> Value {
    let mut children = convert_children(rows, row, ancestors, false);
    children = strip_fullwidth(children);
    children = strip_edges(children);
    children = reject_empty_inline(children);
    let mut attrs = vec![("children", Value::Array(children))];
    if let Some(id) = attr_of(row, "id") {
        if !id.is_empty() {
            attrs.push(("id", Value::String(id.to_string())));
        }
    }
    core_node("ParagraphBlock", attrs)
}

/// P converter's `strip_fullwidth_per_element`: trim CJK fullwidth spaces at
/// the edges of an inline element's content.
fn strip_fullwidth(children: Vec<Value>) -> Vec<Value> {
    children
        .into_iter()
        .map(|mut child| {
            if is_inline_model(type_of(&child)) {
                let content = str_field(&child, "content");
                if !content.is_empty() {
                    let stripped = content
                        .trim_matches('\u{3000}')
                        .to_string();
                    if stripped != content {
                        if let Some(map) = child.as_object_mut() {
                            map.insert("content".to_string(), Value::String(stripped));
                        }
                    }
                }
            }
            child
        })
        .collect()
}

/// `CoreModel::InlineContent.strip_edges`: strip leading whitespace from the
/// first text carrier and trailing from the last.
fn strip_edges(mut children: Vec<Value>) -> Vec<Value> {
    // InlineContent.text_carrier?: a String or any InlineElement (styled
    // runs carry a flat `content` string too).
    let carriers: Vec<usize> = children
        .iter()
        .enumerate()
        .filter(|(_, child)| matches!(child, Value::String(_)) || is_inline_model(type_of(child)))
        .map(|(index, _)| index)
        .collect();
    let (Some(&first), Some(&last)) = (carriers.first(), carriers.last()) else {
        return children;
    };
    strip_text_edge(&mut children[first], true);
    if last != first {
        strip_text_edge(&mut children[last], false);
    } else {
        strip_text_edge(&mut children[last], false);
    }
    children
}

fn strip_text_edge(node: &mut Value, leading: bool) {
    match node {
        Value::String(text) => {
            *text = if leading {
                text.trim_start().to_string()
            } else {
                text.trim_end().to_string()
            };
        }
        Value::Object(map) => {
            if let Some(Value::String(text)) = map.get("content").cloned() {
                let stripped = if leading {
                    text.trim_start().to_string()
                } else {
                    text.trim_end().to_string()
                };
                map.insert("content".to_string(), Value::String(stripped));
            }
        }
        _ => {}
    }
}

fn reject_empty_inline(children: Vec<Value>) -> Vec<Value> {
    children
        .into_iter()
        .filter(|child| match child {
            Value::String(text) => !text.is_empty(),
            Value::Object(_) if is_inline_model(type_of(child)) => {
                let has_content = !str_field(child, "content").is_empty();
                let has_nested = !array_field(child, "nested_elements").is_empty()
                    || !array_field(child, "children").is_empty();
                has_content || has_nested
            }
            _ => true,
        })
        .collect()
}

fn list_block(
    rows: &[ElementRow],
    row: &ElementRow,
    ancestors: &[String],
    tag: &str,
) -> Value {
    let items = convert_children(rows, row, ancestors, false);
    let marker_type = if tag == "ol" { "ordered" } else { "unordered" };
    let mut attrs = vec![
        ("marker_type", Value::String(marker_type.to_string())),
        ("items", Value::Array(items)),
    ];
    if let Some(id) = attr_of(row, "id") {
        if !id.is_empty() {
            attrs.push(("id", Value::String(id.to_string())));
        }
    }
    if let Some(start) = attr_of(row, "start") {
        let value: i64 = start.trim().parse().unwrap_or(0);
        attrs.push(("start", Value::Number(value.into())));
    }
    core_node("ListBlock", attrs)
}

fn list_item(rows: &[ElementRow], row: &ElementRow, ancestors: &[String]) -> Value {
    // Li converter: a single <p> child is unwrapped to its inline children.
    let p_children: Vec<&ElementRow> = child_rows(rows, row)
        .into_iter()
        .filter(|child| child.name.local == "p")
        .collect();
    let non_empty_children: Vec<&ElementRow> = child_rows(rows, row)
        .into_iter()
        .filter(|child| !(row_plain_text(rows, child).trim().is_empty() && child.content.is_empty()))
        .collect();
    let content = if p_children.len() == 1 && p_children.len() == non_empty_children.len() {
        convert_children(rows, p_children[0], ancestors, false)
    } else {
        convert_children(rows, row, ancestors, false)
    };
    let mut nested: Option<Value> = None;
    let mut children = Vec::new();
    for value in content {
        if nested.is_none() && type_of(&value) == "ListBlock" {
            nested = Some(value);
        } else {
            children.push(value);
        }
    }
    let mut attrs = vec![("children", Value::Array(children))];
    if let Some(nested) = nested {
        attrs.push(("nested_list", nested));
    }
    if let Some(id) = attr_of(row, "id") {
        if !id.is_empty() {
            attrs.push(("id", Value::String(id.to_string())));
        }
    }
    core_node("ListItem", attrs)
}

fn source_language(rows: &[ElementRow], row: &ElementRow, tag: &str) -> Option<String> {
    let _ = tag;
    // parent class highlight-<lang>
    if let Some(parent_ordinal) = row.parent {
        if let Some(parent) = rows.get(parent_ordinal) {
            if let Some(class) = attr_of(parent, "class") {
                if let Some(lang) = highlight_class_language(class) {
                    return Some(lang);
                }
            }
        }
    }
    if let Some(class) = attr_of(row, "class") {
        if let Some(index) = class.find("brush:") {
            let rest = &class[index + "brush:".len()..];
            let trimmed = rest.trim_start();
            if let Some(end) = trimmed.find(';') {
                let lang = trimmed[..end].trim();
                if !lang.is_empty() {
                    return Some(lang.to_string());
                }
            }
        }
    }
    None
}

fn highlight_class_language(class: &str) -> Option<String> {
    let index = class.find("highlight-")?;
    let rest = &class[index + "highlight-".len()..];
    let lang: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    if lang.is_empty() {
        None
    } else {
        Some(lang)
    }
}

fn pre_block(rows: &[ElementRow], row: &ElementRow) -> Value {
    let text = row_plain_text(rows, row);
    let language = source_language(rows, row, "pre");
    let mut attrs = vec![("content", Value::String(text))];
    if let Some(id) = attr_of(row, "id") {
        if !id.is_empty() {
            attrs.push(("id", Value::String(id.to_string())));
        }
    }
    match language {
        Some(language) => {
            attrs.push(("language", Value::String(language)));
            core_node("SourceBlock", attrs)
        }
        None => core_node("LiteralBlock", attrs),
    }
}

fn table_block(rows: &[ElementRow], row: &ElementRow, ancestors: &[String]) -> Value {
    let mut title: Option<String> = None;
    let mut table_rows: Vec<Value> = Vec::new();
    let mut tr_index = 0usize;
    for item in &row.content {
        let ContentRow::Element(ordinal) = item else {
            continue;
        };
        let Some(child) = rows.get(*ordinal) else {
            continue;
        };
        let tag = child.name.local.as_str();
        match tag {
            "caption" => {
                let text = row_plain_text(rows, child).trim().to_string();
                if !text.is_empty() {
                    title = Some(text);
                }
            }
            "tr" => {
                table_rows.push(table_row(rows, child, ancestors, tr_index == 0));
                tr_index += 1;
            }
            "thead" | "tbody" | "tfoot" => {
                let mut inner_index = 0usize;
                for inner in &child.content {
                    let ContentRow::Element(inner_ordinal) = inner else {
                        continue;
                    };
                    let Some(tr) = rows.get(*inner_ordinal) else {
                        continue;
                    };
                    if tr.name.local == "tr" {
                        table_rows.push(table_row(rows, tr, ancestors, inner_index == 0));
                        inner_index += 1;
                    }
                }
            }
            _ => {}
        }
    }
    let mut attrs = vec![("rows", Value::Array(table_rows))];
    if let Some(title) = title {
        attrs.push(("title", Value::String(title)));
    }
    if let Some(id) = attr_of(row, "id") {
        if !id.is_empty() {
            attrs.push(("id", Value::String(id.to_string())));
        }
    }
    core_node("Table", attrs)
}

fn table_row(
    rows: &[ElementRow],
    row: &ElementRow,
    ancestors: &[String],
    header: bool,
) -> Value {
    let mut cells = Vec::new();
    for item in &row.content {
        let ContentRow::Element(ordinal) = item else {
            continue;
        };
        let Some(child) = rows.get(*ordinal) else {
            continue;
        };
        let tag = child.name.local.as_str();
        if tag == "td" || tag == "th" {
            cells.push(table_cell(rows, child, ancestors, tag == "th"));
        }
    }
    let attrs = vec![
        ("cells", Value::Array(cells)),
        ("header", Value::Bool(header)),
    ];
    core_node("TableRow", attrs)
}

fn table_cell(
    rows: &[ElementRow],
    row: &ElementRow,
    ancestors: &[String],
    header: bool,
) -> Value {
    let children = convert_children(rows, row, ancestors, false);
    let text = children
        .iter()
        .map(inline_text_of)
        .collect::<String>();
    let alignment = match attr_of(row, "align") {
        Some("left") => Some("left"),
        Some("center") => Some("center"),
        Some("right") => Some("right"),
        _ => None,
    };
    let colspan = attr_of(row, "colspan")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| *n > 1);
    let rowspan = attr_of(row, "rowspan")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| *n > 1);
    let mut attrs = vec![
        ("content", Value::String(text)),
        ("header", Value::Bool(header)),
    ];
    if let Some(alignment) = alignment {
        attrs.push(("alignment", Value::String(alignment.to_string())));
    }
    if let Some(colspan) = colspan {
        attrs.push(("colspan", Value::Number(colspan.into())));
    }
    if let Some(rowspan) = rowspan {
        attrs.push(("rowspan", Value::Number(rowspan.into())));
    }
    core_node("TableCell", attrs)
}

fn quote_block(rows: &[ElementRow], row: &ElementRow, ancestors: &[String]) -> Value {
    let children = convert_children(rows, row, ancestors, false);
    let mut attrs = vec![("children", Value::Array(children))];
    if let Some(cite) = attr_of(row, "cite") {
        if !cite.is_empty() {
            attrs.push(("attribution", Value::String(cite.to_string())));
        }
    }
    if let Some(id) = attr_of(row, "id") {
        if !id.is_empty() {
            attrs.push(("id", Value::String(id.to_string())));
        }
    }
    core_node("QuoteBlock", attrs)
}

fn open_block(rows: &[ElementRow], row: &ElementRow, ancestors: &[String]) -> Value {
    let children = convert_children(rows, row, ancestors, false);
    let mut attrs = vec![("children", Value::Array(children))];
    if let Some(id) = attr_of(row, "id") {
        if !id.is_empty() {
            attrs.push(("id", Value::String(id.to_string())));
        }
    }
    core_node("OpenBlock", attrs)
}

fn sidebar_block(rows: &[ElementRow], row: &ElementRow, ancestors: &[String]) -> Value {
    let children = convert_children(rows, row, ancestors, false);
    core_node("SidebarBlock", vec![("children", Value::Array(children))])
}

fn markup(
    rows: &[ElementRow],
    row: &ElementRow,
    ancestors: &[String],
    model: &str,
    same_tags: &[&str],
) -> Vec<Value> {
    let raw = row_plain_text(rows, row);
    let leading = raw
        .chars()
        .next()
        .is_some_and(|c| c.is_whitespace());
    let trailing = raw
        .chars()
        .last()
        .is_some_and(|c| c.is_whitespace());

    let mut next_ancestors = ancestors.to_vec();
    next_ancestors.push(row.name.local.clone());
    let mut content = convert_children(rows, row, &next_ancestors, false);
    if leading {
        if let Some(first) = content.iter_mut().find(|child| {
            matches!(type_of(child), "TextElement" | "TextContent")
        }) {
            strip_text_leading(first);
        }
    }
    if trailing {
        if let Some(last) = content.iter_mut().rev().find(|child| {
            matches!(type_of(child), "TextElement" | "TextContent")
        }) {
            strip_text_trailing(last);
        }
    }

    if ancestors
        .iter()
        .any(|ancestor| same_tags.contains(&ancestor.as_str()))
    {
        return content;
    }

    if row.content.is_empty() {
        return if leading {
            vec![text_element(" ")]
        } else {
            vec![]
        };
    }

    let text: String = content.iter().map(inline_text_of).collect();
    let mut nested = Vec::new();
    for child in &content {
        if is_inline_model(type_of(child)) {
            nested.push(child.clone());
        }
    }
    let mut attrs = vec![("content", Value::String(text))];
    if !nested.is_empty() {
        attrs.push(("nested_elements", Value::Array(nested)));
    }
    let element = core_node(model, attrs);

    let mut result = Vec::new();
    if leading {
        result.push(text_element(" "));
    }
    result.push(element);
    if trailing {
        result.push(text_element(" "));
    }
    result
}

fn strip_text_leading(node: &mut Value) {
    if let Value::Object(map) = node {
        if let Some(Value::String(text)) = map.get("content").cloned() {
            map.insert(
                "content".to_string(),
                Value::String(text.trim_start().to_string()),
            );
        }
    }
}

fn strip_text_trailing(node: &mut Value) {
    if let Value::Object(map) = node {
        if let Some(Value::String(text)) = map.get("content").cloned() {
            map.insert(
                "content".to_string(),
                Value::String(text.trim_end().to_string()),
            );
        }
    }
}

fn is_ambiguous_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || c == '_'
        || matches!(c, '?' | '&' | '#' | '=' | '%' | ';' | '[' | '.')
        || (c as u32) >= 0xff
}

fn previous_text_ends_with_word(rows: &[ElementRow], row: &ElementRow) -> bool {
    let Some(parent_ordinal) = row.parent else {
        return false;
    };
    let Some(parent) = rows.get(parent_ordinal) else {
        return false;
    };
    let mut previous: Option<&ContentRow> = None;
    for item in &parent.content {
        match item {
            ContentRow::Element(ordinal) if *ordinal == row.ordinal => break,
            other => previous = Some(other),
        }
    }
    match previous {
        Some(ContentRow::Text(text)) | Some(ContentRow::CData(text)) => {
            text.chars().last().is_some_and(is_ambiguous_char)
        }
        _ => false,
    }
}

fn link(rows: &[ElementRow], row: &ElementRow, ancestors: &[String]) -> Vec<Value> {
    let content = convert_children(rows, row, ancestors, false);
    let href = attr_of(row, "href").unwrap_or("").to_string();
    let mut id = attr_of(row, "id")
        .or_else(|| attr_of(row, "name"))
        .unwrap_or("")
        .to_string();
    if !id.is_empty() {
        id = id.chars().filter(|c| !c.is_whitespace()).collect();
        while id.contains("__") {
            id = id.replace("__", "_");
        }
    }
    if id == "_GoBack"
        || (id.starts_with("_Toc")
            && id.len() > 4
            && id[4..].chars().all(|c| c.is_ascii_digit()))
    {
        return vec![];
    }
    if !id.is_empty() {
        // Inline anchor: a generic InlineElement with format_type anchor.
        return vec![core_node(
            "InlineElement",
            vec![
                ("format_type", Value::String("anchor".to_string())),
                ("target", Value::String(id)),
            ],
        )];
    }
    if let Some(fragment) = href.strip_prefix('#') {
        let ref_id: String = fragment
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .replace("__", "_");
        let text = content
            .iter()
            .map(inline_text_of)
            .collect::<String>()
            .trim()
            .to_string();
        let mut attrs = vec![("target", Value::String(ref_id.clone()))];
        if !text.is_empty() {
            attrs.push(("content", Value::String(text.clone())));
        }
        let edges = crate::md_transform::derive_xref_edges(&ref_id, &text);
        if !edges.is_empty() {
            attrs.push(("edges", Value::Array(edges)));
        }
        return vec![core_node("CrossReferenceElement", attrs)];
    }
    if href.is_empty() {
        return vec![];
    }
    let text = content
        .iter()
        .map(inline_text_of)
        .collect::<String>()
        .trim()
        .to_string();
    let mut out = Vec::new();
    if previous_text_ends_with_word(rows, row) {
        out.push(text_element(" "));
    }
    let mut attrs = vec![
        ("content", Value::String(text.clone())),
        ("target", Value::String(href.clone())),
    ];
    let edges = crate::md_transform::derive_link_edges(Some(&Value::String(href)), &text);
    if !edges.is_empty() {
        attrs.push(("edges", Value::Array(edges)));
    }
    out.push(core_node("LinkElement", attrs));
    out
}

// ---------------------------------------------------------------------------
// normalize_top_level + parse_to_core
// ---------------------------------------------------------------------------

fn normalize_top_level(children: Vec<Value>) -> Vec<Value> {
    let mut seen_ids: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    let mut out = Vec::new();
    for child in children {
        match type_of(&child) {
            "TextElement" => {
                let trimmed = str_field(&child, "content")
                    .trim_matches(|c: char| matches!(c, ' ' | '\t' | '\r' | '\n'))
                    .to_string();
                if trimmed.is_empty() {
                    continue;
                }
                let mut node = child;
                if let Some(map) = node.as_object_mut() {
                    map.insert("content".to_string(), Value::String(trimmed));
                }
                out.push(node);
            }
            "SectionElement" => {
                let mut node = child;
                normalize_section(&mut node, &mut seen_ids);
                out.push(node);
            }
            _ => out.push(child),
        }
    }
    out
}

fn slug_from_title(title: &str) -> String {
    let lowered = title.to_lowercase();
    let cleaned: String = lowered
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c.is_whitespace())
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join("_")
}

fn normalize_section(section: &mut Value, seen_ids: &mut std::collections::HashMap<String, bool>) {
    let title = str_field(section, "title");
    let mut id = str_field(section, "id").trim().to_string();
    if id.is_empty() {
        id = slug_from_title(&title);
    }
    if id.is_empty() {
        if let Some(map) = section.as_object_mut() {
            map.remove("id");
        }
    } else {
        let original = id.clone();
        let mut counter = 1;
        while seen_ids.contains_key(&id) {
            id = format!("{original}_{counter}");
            counter += 1;
        }
        if let Some(map) = section.as_object_mut() {
            map.insert("id".to_string(), Value::String(id.clone()));
        }
        seen_ids.insert(id, true);
    }
    if let Some(map) = section.as_object_mut() {
        if let Some(Value::Array(children)) = map.get_mut("children") {
            for child in children.iter_mut() {
                if type_of(child) == "SectionElement" {
                    normalize_section(child, seen_ids);
                }
            }
        }
    }
}

/// Parse HTML through moxml-rs + leptris-rs into CoreModel wire JSON — the
/// Rust counterpart of Ruby `Ceradoc::Html.parse_to_core`.
pub fn html_to_core(html: &str) -> Result<Value, String> {
    let empty = || {
        core_node(
            "DocumentElement",
            vec![("children", Value::Array(vec![]))],
        )
    };
    if html.trim().is_empty() {
        return Ok(empty());
    }
    let rows = html_rows(html)?;
    if rows.is_empty() {
        return Ok(empty());
    }
    let body_ordinal = find_row(&rows, 0, "body").unwrap_or(0);
    let body = &rows[body_ordinal];
    let children = normalize_top_level(convert_children(&rows, body, &[], false));

    // Html.parse_to_core lifts a leading h1 section (CoreModel level 0) to
    // the document title and splices its children into the body.
    let mut out_children = children;
    let mut title: Option<String> = None;
    if let Some(first) = out_children.first() {
        if type_of(first) == "SectionElement" && int_field(first, "level") == Some(0) {
            title = Some(str_field(first, "title"));
            let first_children = array_field(first, "children").to_vec();
            let rest = out_children[1..].to_vec();
            out_children = first_children;
            out_children.extend(rest);
        }
    }
    let mut attrs: Vec<(&str, Value)> = vec![("children", Value::Array(out_children))];
    if let Some(title) = title {
        attrs.push(("title", Value::String(title)));
    }
    Ok(core_node("DocumentElement", attrs))
}
