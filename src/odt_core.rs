//! OpenDocument Text (ODT) -> CoreModel hub JSON.
//!
//! The Rust port of the Ruby ODT spoke: `Ceradoc::Odt::Package`
//! (ZIP/XML container), `Ceradoc::Odt::Parser` (typed ODT parsing model)
//! and `Ceradoc::Odt::Transform::ToCoreModel`. ODT is an input format
//! only — there is no ODT writer in the Ruby lane, and none here.
//!
//! The package is read in memory: the ZIP central directory is walked
//! and `content.xml`, `styles.xml` and `meta.xml` are parsed with
//! moxml's dependency-free XML 1.0 reader. The parser mirrors the Ruby
//! lane's element and style mapping element for element; diagnostics
//! are not reported (the Ruby parser's diagnostics are advisory and do
//! not affect the model).

use std::collections::HashMap;

use moxml::document::{Child, Document, NodeId};
use serde_json::{Map, Value};

use crate::wire;
use crate::zip::{Archive, ZipError};

// ---------------------------------------------------------------------------
// Typed ODT parsing model (Ceradoc::Odt::Model)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Style {
    bold: bool,
    italic: bool,
    underline: bool,
    monospace: bool,
}

#[derive(Debug, Clone, Default)]
struct Inline {
    kind: String,
    content: Option<String>,
    target: Option<String>,
    children: Vec<Inline>,
}

#[derive(Debug, Clone, Default)]
struct TableCell {
    blocks: Vec<Block>,
    header: bool,
    colspan: Option<i64>,
    rowspan: Option<i64>,
}

#[derive(Debug, Clone, Default)]
struct TableRow {
    cells: Vec<TableCell>,
    header: bool,
}

#[derive(Debug, Clone, Default)]
struct Block {
    kind: String,
    level: Option<i64>,
    content: Option<String>,
    list_style: Option<String>,
    inlines: Vec<Inline>,
    blocks: Vec<Block>,
    items: Vec<Block>,
    rows: Vec<TableRow>,
}

#[derive(Debug, Clone, Default)]
struct Metadata {
    title: Option<String>,
    creator: Option<String>,
    description: Option<String>,
    language: Option<String>,
    date: Option<String>,
    subject: Option<String>,
    keywords: Vec<String>,
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Parse an ODT package (ZIP bytes) into the CoreModel hub JSON (the
/// Rust counterpart of Ruby `Ceradoc.parse(bytes, format: :odt)`).
pub fn odt_to_core(bytes: &[u8]) -> Result<Value, String> {
    let model = parse_document(bytes)?;
    Ok(transform_to_core(&model))
}

// ---------------------------------------------------------------------------
// ODT package parser
// ---------------------------------------------------------------------------

struct OdtParser {
    styles: HashMap<String, Style>,
    list_styles: HashMap<String, bool>,
}

fn parse_xml(bytes: &[u8], label: &str) -> Result<Document, String> {
    Document::parse(bytes).map_err(|e| format!("malformed ODT XML in {label}: {e}"))
}

fn map_zip_error(error: ZipError) -> String {
    match error {
        ZipError::Encrypted(message) => format!("encrypted ODT package: {message}"),
        ZipError::Format(message) => format!("malformed ODT package: {message}"),
    }
}

fn parse_document(bytes: &[u8]) -> Result<DocumentModel, String> {
    let archive = Archive::new(bytes).map_err(map_zip_error)?;
    if archive.encrypted() {
        return Err("encrypted ODT package".to_string());
    }
    let content = archive
        .read("content.xml")
        .map_err(map_zip_error)?
        .filter(|data| !data.is_empty())
        .ok_or_else(|| "ODT package missing content.xml".to_string())?;
    let content_doc = parse_xml(&content, "content.xml")?;
    let mut parser = OdtParser {
        styles: HashMap::new(),
        list_styles: HashMap::new(),
    };
    parser.collect_styles(&content_doc);

    if let Some(styles_xml) = archive.read("styles.xml").map_err(map_zip_error)? {
        if !styles_xml.is_empty() {
            let styles_doc = parse_xml(&styles_xml, "styles.xml")?;
            parser.collect_styles(&styles_doc);
        }
    }

    let metadata = match archive.read("meta.xml").map_err(map_zip_error)? {
        Some(xml) if !xml.is_empty() => {
            let meta_doc = parse_xml(&xml, "meta.xml")?;
            parse_metadata(&meta_doc)
        }
        _ => Metadata::default(),
    };

    let blocks = match find_text(&content_doc) {
        Some(container) => parser.parse_text_container(&content_doc, container),
        None => Vec::new(),
    };

    Ok(DocumentModel { metadata, blocks })
}

struct DocumentModel {
    metadata: Metadata,
    blocks: Vec<Block>,
}

// ---------------------------------------------------------------------------
// XML helpers (mirroring the REXML reads of the Ruby parser)
// ---------------------------------------------------------------------------

fn local_name(doc: &Document, id: NodeId) -> String {
    doc.name(id)
        .map(|name| name.local.clone())
        .unwrap_or_default()
}

fn attr(doc: &Document, id: NodeId, local: &str) -> Option<String> {
    doc.attributes(id).ok()?.iter().find_map(|attribute| {
        (attribute.name.local == local).then(|| attribute.value.clone())
    })
}

fn ruby_to_i(text: &str) -> i64 {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    let mut sign = 1i64;
    if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
        if chars[i] == '-' {
            sign = -1;
        }
        i += 1;
    }
    let mut value: i64 = 0;
    let mut digits = 0;
    while i < chars.len() && chars[i].is_ascii_digit() {
        value = value
            .saturating_mul(10)
            .saturating_add((chars[i] as u8 - b'0') as i64);
        digits += 1;
        i += 1;
    }
    if digits == 0 {
        0
    } else {
        value.saturating_mul(sign)
    }
}

fn int_attr(doc: &Document, id: NodeId, local: &str) -> Option<i64> {
    match attr(doc, id, local) {
        None => None,
        Some(text) if text.is_empty() => None,
        Some(text) => Some(ruby_to_i(&text)),
    }
}

fn element_children(doc: &Document, id: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    if let Ok(children) = doc.children(id) {
        for child in children {
            if let Child::Element(child_id) = child {
                out.push(child_id);
            }
        }
    }
    out
}

fn first_child_named(doc: &Document, id: NodeId, name: &str) -> Option<NodeId> {
    element_children(doc, id)
        .into_iter()
        .find(|&child| local_name(doc, child) == name)
}

fn find_first_named(doc: &Document, id: NodeId, name: &str) -> Option<NodeId> {
    if local_name(doc, id) == name {
        return Some(id);
    }
    for child in element_children(doc, id) {
        if let Some(found) = find_first_named(doc, child, name) {
            return Some(found);
        }
    }
    None
}

fn each_element(doc: &Document, id: NodeId, visit: &mut dyn FnMut(NodeId)) {
    for child in element_children(doc, id) {
        visit(child);
        each_element(doc, child, visit);
    }
}

fn find_text(doc: &Document) -> Option<NodeId> {
    find_first_named(doc, doc.root(), "text")
}

fn element_text(doc: &Document, id: NodeId) -> String {
    doc.text(id).unwrap_or_default()
}

fn parse_metadata(doc: &Document) -> Metadata {
    let mut metadata = Metadata::default();
    each_element(doc, doc.root(), &mut |element| {
        match local_name(doc, element).as_str() {
            "title" => {
                if metadata.title.is_none() {
                    metadata.title = Some(element_text(doc, element));
                }
            }
            "creator" | "initial-creator" => {
                if metadata.creator.is_none() {
                    metadata.creator = Some(element_text(doc, element));
                }
            }
            "description" => {
                if metadata.description.is_none() {
                    metadata.description = Some(element_text(doc, element));
                }
            }
            "language" => {
                if metadata.language.is_none() {
                    metadata.language = Some(element_text(doc, element));
                }
            }
            "date" => {
                if metadata.date.is_none() {
                    metadata.date = Some(element_text(doc, element));
                }
            }
            "subject" => {
                if metadata.subject.is_none() {
                    metadata.subject = Some(element_text(doc, element));
                }
            }
            "keyword" => metadata.keywords.push(element_text(doc, element)),
            _ => {}
        }
    });
    metadata
}

// ---------------------------------------------------------------------------
// Styles and lists
// ---------------------------------------------------------------------------

impl OdtParser {
    fn collect_styles(&mut self, doc: &Document) {
        each_element(doc, doc.root(), &mut |element| {
            match local_name(doc, element).as_str() {
                "style" => self.collect_style(doc, element),
                "list-style" => self.collect_list_style(doc, element),
                _ => {}
            }
        });
    }

    fn collect_style(&mut self, doc: &Document, element: NodeId) {
        let Some(name) = attr(doc, element, "name") else {
            return;
        };
        let props = first_child_named(doc, element, "text-properties");
        let (bold, italic, underline, monospace) = match props {
            None => (false, false, false, false),
            Some(props) => {
                let weight = attr(doc, props, "font-weight");
                let bold = weight
                    .as_deref()
                    .is_some_and(|w| matches!(w, "bold" | "700" | "800" | "900"));
                let italic = attr(doc, props, "font-style").as_deref() == Some("italic");
                // Ruby: `props && !%w[none].include?(attribute_value(...).to_s)`
                // — a style with text-properties but no underline-style is
                // treated as underlined.
                let underline = attr(doc, props, "text-underline-style").as_deref() != Some("none");
                let family = attr(doc, props, "font-family").unwrap_or_default();
                let lower = family.to_lowercase();
                let monospace = lower.contains("mono") || lower.contains("courier");
                (bold, italic, underline, monospace)
            }
        };
        self.styles.insert(
            name,
            Style {
                bold,
                italic,
                underline,
                monospace,
            },
        );
    }

    fn collect_list_style(&mut self, doc: &Document, element: NodeId) {
        let Some(name) = attr(doc, element, "name") else {
            return;
        };
        let ordered = element_children(doc, element)
            .into_iter()
            .any(|child| local_name(doc, child) == "list-level-style-number");
        self.list_styles.insert(name, ordered);
    }

    fn style_for(&self, name: Option<&str>) -> Option<&Style> {
        let name = name?;
        if name.is_empty() {
            return None;
        }
        self.styles.get(name)
    }

    fn apply_style(&self, style: &Style, mut inlines: Vec<Inline>) -> Vec<Inline> {
        // Ruby order: monospace, underline, italic, bold — each wraps the
        // previous result, so bold ends up outermost.
        if style.monospace {
            inlines = vec![Inline {
                kind: "monospace".to_string(),
                children: inlines,
                ..Inline::default()
            }];
        }
        if style.underline {
            inlines = vec![Inline {
                kind: "underline".to_string(),
                children: inlines,
                ..Inline::default()
            }];
        }
        if style.italic {
            inlines = vec![Inline {
                kind: "italic".to_string(),
                children: inlines,
                ..Inline::default()
            }];
        }
        if style.bold {
            inlines = vec![Inline {
                kind: "bold".to_string(),
                children: inlines,
                ..Inline::default()
            }];
        }
        inlines
    }

    // -----------------------------------------------------------------------
    // Text content
    // -----------------------------------------------------------------------

    fn parse_text_container(&self, doc: &Document, container: NodeId) -> Vec<Block> {
        let mut blocks = Vec::new();
        for element in element_children(doc, container) {
            match local_name(doc, element).as_str() {
                "h" => blocks.push(self.parse_paragraph(doc, element, "heading")),
                "p" => blocks.push(self.parse_paragraph(doc, element, "paragraph")),
                "list" => blocks.push(self.parse_list(doc, element)),
                "table" => blocks.push(self.parse_table(doc, element)),
                "section" => blocks.extend(self.parse_text_container(doc, element)),
                _ => {}
            }
        }
        blocks
    }

    fn parse_paragraph(&self, doc: &Document, element: NodeId, kind: &str) -> Block {
        let mut inlines = self.parse_inlines(doc, element);
        let style_name = attr(doc, element, "style-name");
        if let Some(style) = self.style_for(style_name.as_deref()) {
            inlines = self.apply_style(style, inlines);
        }
        let content = inline_text(&inlines);
        Block {
            kind: kind.to_string(),
            level: int_attr(doc, element, "outline-level"),
            content: Some(content),
            list_style: None,
            inlines,
            blocks: Vec::new(),
            items: Vec::new(),
            rows: Vec::new(),
        }
    }

    fn parse_list(&self, doc: &Document, element: NodeId) -> Block {
        let list_style = attr(doc, element, "style-name");
        let ordered = self
            .list_styles
            .get(list_style.as_deref().unwrap_or(""))
            .copied()
            .unwrap_or(false);
        let mut items = Vec::new();
        for child in element_children(doc, element) {
            let child_name = local_name(doc, child);
            if child_name != "list-item" && child_name != "list-header" {
                continue;
            }
            let mut blocks = Vec::new();
            for part in element_children(doc, child) {
                match local_name(doc, part).as_str() {
                    "h" | "p" => blocks.push(self.parse_paragraph(doc, part, "paragraph")),
                    "list" => blocks.push(self.parse_list(doc, part)),
                    _ => {}
                }
            }
            let content: String = blocks
                .iter()
                .map(|block| block.content.clone().unwrap_or_default())
                .collect();
            items.push(Block {
                kind: "list_item".to_string(),
                content: Some(content),
                blocks,
                ..Block::default()
            });
        }
        Block {
            kind: "list".to_string(),
            list_style: Some(if ordered { "ordered" } else { "unordered" }.to_string()),
            items,
            ..Block::default()
        }
    }

    fn parse_table(&self, doc: &Document, element: NodeId) -> Block {
        let mut rows = Vec::new();
        for child in element_children(doc, element) {
            match local_name(doc, child).as_str() {
                "table-row" => rows.push(self.parse_row(doc, child, false)),
                "table-header-rows" => {
                    for row in element_children(doc, child) {
                        if local_name(doc, row) == "table-row" {
                            rows.push(self.parse_row(doc, row, true));
                        }
                    }
                }
                _ => {}
            }
        }
        Block {
            kind: "table".to_string(),
            rows,
            ..Block::default()
        }
    }

    fn parse_row(&self, doc: &Document, element: NodeId, header: bool) -> TableRow {
        let mut cells = Vec::new();
        for child in element_children(doc, element) {
            let name = local_name(doc, child);
            if name != "table-cell" && name != "covered-table-cell" {
                continue;
            }
            cells.push(TableCell {
                blocks: self.parse_text_container(doc, child),
                header,
                colspan: int_attr(doc, child, "number-columns-spanned"),
                rowspan: int_attr(doc, child, "number-rows-spanned"),
            });
        }
        TableRow { cells, header }
    }

    // -----------------------------------------------------------------------
    // Inline content
    // -----------------------------------------------------------------------

    fn parse_inlines(&self, doc: &Document, element: NodeId) -> Vec<Inline> {
        let mut inlines = Vec::new();
        let Ok(children) = doc.children(element) else {
            return inlines;
        };
        for child in children {
            match child {
                Child::Text(text) | Child::CData(text) => {
                    if !text.is_empty() {
                        inlines.push(Inline {
                            kind: "text".to_string(),
                            content: Some(text),
                            ..Inline::default()
                        });
                    }
                }
                Child::Element(child_id) => {
                    inlines.extend(self.parse_inline_element(doc, child_id));
                }
                _ => {}
            }
        }
        inlines
    }

    fn parse_inline_element(&self, doc: &Document, element: NodeId) -> Vec<Inline> {
        match local_name(doc, element).as_str() {
            "span" => {
                let style = self.style_for(attr(doc, element, "style-name").as_deref());
                let content = self.parse_inlines(doc, element);
                match style {
                    Some(style) => self.apply_style(style, content),
                    None => content,
                }
            }
            "a" => vec![Inline {
                kind: "link".to_string(),
                target: attr(doc, element, "href"),
                children: self.parse_inlines(doc, element),
                ..Inline::default()
            }],
            "line-break" => vec![Inline {
                kind: "linebreak".to_string(),
                ..Inline::default()
            }],
            "s" => vec![Inline {
                kind: "text".to_string(),
                content: Some(" ".repeat(int_attr(doc, element, "c").unwrap_or(1).max(0) as usize)),
                ..Inline::default()
            }],
            "tab" => vec![Inline {
                kind: "text".to_string(),
                content: Some("\t".to_string()),
                ..Inline::default()
            }],
            "note" => vec![self.parse_note(doc, element)],
            "frame" => match first_child_named(doc, element, "image") {
                Some(image) => vec![image_inline(doc, image)],
                None => Vec::new(),
            },
            "image" => vec![image_inline(doc, element)],
            _ => Vec::new(),
        }
    }

    fn parse_note(&self, doc: &Document, element: NodeId) -> Inline {
        let mut children = Vec::new();
        if let Some(body) = first_child_named(doc, element, "note-body") {
            for paragraph in element_children(doc, body) {
                if local_name(doc, paragraph) == "p" {
                    children.extend(self.parse_inlines(doc, paragraph));
                }
            }
        }
        let content = inline_text(&children);
        Inline {
            kind: "footnote".to_string(),
            content: Some(content),
            children,
            ..Inline::default()
        }
    }
}

fn image_inline(doc: &Document, element: NodeId) -> Inline {
    let href = attr(doc, element, "href");
    Inline {
        kind: "image".to_string(),
        content: href.clone(),
        target: href,
        ..Inline::default()
    }
}

fn inline_text(inlines: &[Inline]) -> String {
    let mut text = String::new();
    for inline in inlines {
        match inline.kind.as_str() {
            "text" => text.push_str(inline.content.as_deref().unwrap_or("")),
            "linebreak" => text.push('\n'),
            "image" => text.push_str(inline.content.as_deref().unwrap_or("")),
            _ => {
                let children = inline_text(&inline.children);
                if children.is_empty() {
                    text.push_str(inline.content.as_deref().unwrap_or(""));
                } else {
                    text.push_str(&children);
                }
            }
        }
    }
    text
}

// ---------------------------------------------------------------------------
// Odt model -> CoreModel hub JSON (Ceradoc::Odt::Transform::ToCoreModel)
// ---------------------------------------------------------------------------

fn core(model: &str, attrs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in attrs {
        map.insert(key.to_string(), value);
    }
    wire::materialize("core", model, &map)
}

fn str_value(value: &str) -> Value {
    Value::String(value.to_string())
}

fn transform_to_core(doc: &DocumentModel) -> Value {
    let mut metadata_entries: Vec<Value> = Vec::new();
    let mut push_metadata = |key: &str, value: &str| {
        metadata_entries.push(core(
            "MetadataEntry",
            vec![("key", str_value(key)), ("value", str_value(value))],
        ));
    };
    if let Some(value) = doc.metadata.title.as_deref() {
        push_metadata("odt-title", value);
    }
    if let Some(value) = doc.metadata.creator.as_deref() {
        push_metadata("odt-creator", value);
    }
    if let Some(value) = doc.metadata.description.as_deref() {
        push_metadata("odt-description", value);
    }
    if let Some(value) = doc.metadata.language.as_deref() {
        push_metadata("odt-language", value);
    }
    if let Some(value) = doc.metadata.date.as_deref() {
        push_metadata("odt-date", value);
    }
    if let Some(value) = doc.metadata.subject.as_deref() {
        push_metadata("odt-subject", value);
    }
    if !doc.metadata.keywords.is_empty() {
        push_metadata("odt-keywords", &doc.metadata.keywords.join(", "));
    }

    let mut index = 0usize;
    let children = build_children(&doc.blocks, &mut index, 0);

    let mut attrs: Vec<(&str, Value)> = Vec::new();
    if let Some(title) = doc.metadata.title.as_deref() {
        attrs.push(("title", str_value(title)));
    }
    attrs.push(("children", Value::Array(children)));
    if !metadata_entries.is_empty() {
        attrs.push((
            "attributes",
            core("Metadata", vec![("entries", Value::Array(metadata_entries))]),
        ));
    }
    core("DocumentElement", attrs)
}

/// Nest headings into `SectionElement`s the way the Ruby stack walk
/// does: a heading closes every section at the same or deeper level.
fn build_children(blocks: &[Block], index: &mut usize, parent_level: i64) -> Vec<Value> {
    let mut children = Vec::new();
    while *index < blocks.len() {
        let block = &blocks[*index];
        if block.kind == "heading" {
            let mut level = block.level.unwrap_or(0);
            if level <= 0 {
                level = 1;
            }
            if level <= parent_level {
                break;
            }
            *index += 1;
            let title = block.content.clone().unwrap_or_default();
            let section_children = build_children(blocks, index, level);
            children.push(core(
                "SectionElement",
                vec![
                    ("level", Value::from(level)),
                    ("title", str_value(&title)),
                    ("children", Value::Array(section_children)),
                ],
            ));
        } else {
            *index += 1;
            if let Some(converted) = convert_block(block) {
                children.push(converted.value);
            }
        }
    }
    children
}

struct Converted {
    value: Value,
    /// `flat_text` of the converted CoreModel node (used by table cells).
    flat_text: String,
}

fn convert_block(block: &Block) -> Option<Converted> {
    match block.kind.as_str() {
        "paragraph" => {
            let children = convert_inlines(&block.inlines);
            let content = block.content.clone().unwrap_or_default();
            let value = core(
                "ParagraphBlock",
                vec![
                    ("content", str_value(&content)),
                    ("children", Value::Array(children)),
                ],
            );
            let flat_text = wire::core_flat_text(&value);
            Some(Converted { value, flat_text })
        }
        "list" => {
            let marker_type = if block.list_style.as_deref() == Some("ordered") {
                "ordered"
            } else {
                "unordered"
            };
            let mut items = Vec::new();
            for item in &block.items {
                let children: Vec<Value> = item
                    .blocks
                    .iter()
                    .filter_map(|child| convert_block(child).map(|c| c.value))
                    .collect();
                items.push(core(
                    "ListItem",
                    vec![
                        ("content", str_value(item.content.as_deref().unwrap_or(""))),
                        ("children", Value::Array(children)),
                    ],
                ));
            }
            let value = core(
                "ListBlock",
                vec![
                    ("marker_type", str_value(marker_type)),
                    ("items", Value::Array(items)),
                ],
            );
            Some(Converted {
                value,
                flat_text: String::new(),
            })
        }
        "table" => {
            let value = convert_table(block);
            Some(Converted {
                value,
                flat_text: String::new(),
            })
        }
        _ => None,
    }
}

fn convert_table(block: &Block) -> Value {
    let mut rows = Vec::new();
    for row in &block.rows {
        let mut cells = Vec::new();
        for cell in &row.cells {
            let converted: Vec<Converted> = cell
                .blocks
                .iter()
                .filter_map(convert_block)
                .collect();
            // Ruby: children.map { |child| child.is_a?(Block) ? child.flat_text
            // : child.content.to_s }.join — every converted block is a
            // ParagraphBlock (a Block subclass) for ODT text containers.
            let content: String = converted.iter().map(|c| c.flat_text.clone()).collect();
            let children: Vec<Value> = converted.into_iter().map(|c| c.value).collect();
            let mut attrs: Vec<(&str, Value)> = vec![
                ("content", str_value(&content)),
                ("children", Value::Array(children)),
                ("header", Value::Bool(cell.header)),
            ];
            if let Some(colspan) = cell.colspan {
                attrs.push(("colspan", Value::from(colspan)));
            }
            if let Some(rowspan) = cell.rowspan {
                attrs.push(("rowspan", Value::from(rowspan)));
            }
            cells.push(core("TableCell", attrs));
        }
        rows.push(core(
            "TableRow",
            vec![
                ("cells", Value::Array(cells)),
                ("header", Value::Bool(row.header)),
            ],
        ));
    }
    core("Table", vec![("rows", Value::Array(rows))])
}

fn convert_inlines(inlines: &[Inline]) -> Vec<Value> {
    let mut out = Vec::new();
    for inline in inlines {
        match inline.kind.as_str() {
            "text" => out.push(core(
                "TextContent",
                vec![("text", str_value(inline.content.as_deref().unwrap_or("")))],
            )),
            "bold" => out.push(core(
                "BoldElement",
                vec![("children", Value::Array(convert_inlines(&inline.children)))],
            )),
            "italic" => out.push(core(
                "ItalicElement",
                vec![("children", Value::Array(convert_inlines(&inline.children)))],
            )),
            "underline" => out.push(core(
                "UnderlineElement",
                vec![("children", Value::Array(convert_inlines(&inline.children)))],
            )),
            "monospace" => out.push(core(
                "MonospaceElement",
                vec![("children", Value::Array(convert_inlines(&inline.children)))],
            )),
            "link" => {
                let mut attrs: Vec<(&str, Value)> = vec![(
                    "children",
                    Value::Array(convert_inlines(&inline.children)),
                )];
                if let Some(target) = inline.target.as_deref() {
                    attrs.push(("target", str_value(target)));
                }
                // LinkElement#derive_edge (no hint; content is unset).
                let edges = crate::md_transform::derive_selagraph_link_edges(
                    inline.target.as_deref().unwrap_or(""),
                    "",
                );
                if !edges.is_empty() {
                    attrs.push(("edges", Value::Array(edges)));
                }
                out.push(core("LinkElement", attrs));
            }
            "linebreak" => out.push(core("HardLineBreakElement", vec![])),
            "footnote" => {
                let content = inline.content.clone().unwrap_or_default();
                out.push(core(
                    "Footnote",
                    vec![
                        ("content", str_value(&content)),
                        ("inline_content", Value::Array(vec![str_value(&content)])),
                    ],
                ));
            }
            "image" => {
                let mut attrs: Vec<(&str, Value)> = vec![("inline", Value::Bool(true))];
                if let Some(src) = inline.target.as_deref() {
                    attrs.push(("src", str_value(src)));
                }
                if let Some(alt) = inline.content.as_deref() {
                    attrs.push(("alt", str_value(alt)));
                }
                let edges = crate::md_transform::derive_selagraph_image_edges(
                    inline.target.as_deref(),
                    inline.content.as_deref(),
                    None,
                );
                if !edges.is_empty() {
                    attrs.push(("edges", Value::Array(edges)));
                }
                out.push(core("Image", attrs));
            }
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------------------
// CoreModel `flat_text` (ChildrenContent) over wire JSON
// ---------------------------------------------------------------------------
