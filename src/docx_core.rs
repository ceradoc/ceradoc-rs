//! DOCX (OOXML WordprocessingML) <-> CoreModel hub JSON.
//!
//! The Rust port of the Ruby DOCX spoke: `Ceradoc::Docx::Transform::ToCoreModel`
//! (plus the Uniword reads it relies on) and `Ceradoc::Docx::Transform::FromCoreModel`
//! (plus the OOXML parts its builder emits).
//!
//! A `.docx` is an OPC ZIP container. The parser reads `word/document.xml`,
//! `word/styles.xml`, `word/numbering.xml` and `word/footnotes.xml` with
//! moxml's dependency-free XML 1.0 reader; the serializer builds the
//! minimal package (document, styles, numbering, footnotes, content types
//! and relationships) and zips it deterministically.
//!
//! Deliberate divergences from the Ruby/Uniword lane, all outside the
//! fixture set:
//! - OMML math (`m:oMath`) is not converted to LaTeX (the Ruby lane uses
//!   the external omml gem);
//! - header/footer text is not lifted into document metadata.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use moxml::document::{Child, Document, NodeId};
use regex::Regex;
use serde_json::{Map, Value};

use crate::symbol_font;
use crate::wire;
use crate::zip::{write_zip, Archive, ZipError};

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Parse a DOCX package (ZIP bytes) into the CoreModel hub JSON (the Rust
/// counterpart of Ruby `Ceradoc::Docx.parse_to_core(input)`).
pub fn docx_to_core(bytes: &[u8]) -> Result<Value, Error> {
    let archive = Archive::new(bytes).map_err(map_zip_error)?;
    let document_xml = archive
        .read("word/document.xml")
        .map_err(map_zip_error)?
        .filter(|data| !data.is_empty())
        .ok_or_else(|| "DOCX package missing word/document.xml".to_string())?;
    let doc = parse_xml(&document_xml, "word/document.xml")?;

    let styles = match archive.read("word/styles.xml").map_err(map_zip_error)? {
        Some(xml) if !xml.is_empty() => {
            let styles_doc = parse_xml(&xml, "word/styles.xml")?;
            StyleResolver::parse(&styles_doc)
        }
        _ => StyleResolver::default(),
    };
    let numbering = match archive.read("word/numbering.xml").map_err(map_zip_error)? {
        Some(xml) if !xml.is_empty() => {
            let numbering_doc = parse_xml(&xml, "word/numbering.xml")?;
            NumberingResolver::parse(&numbering_doc)
        }
        _ => NumberingResolver::default(),
    };
    let footnote_entries = match archive.read("word/footnotes.xml").map_err(map_zip_error)? {
        Some(xml) if !xml.is_empty() => {
            let footnotes_doc = parse_xml(&xml, "word/footnotes.xml")?;
            parse_footnote_entries(&footnotes_doc)
        }
        _ => Vec::new(),
    };

    let parser = Parser {
        doc: &doc,
        styles,
        numbering,
    };
    Ok(parser.transform_document(&footnote_entries))
}

/// Serialize CoreModel hub JSON to a DOCX package (ZIP bytes) — the Rust
/// counterpart of Ruby `Ceradoc::Docx.serialize(core, output_path: ...)`.
pub fn core_to_docx(core: &Value) -> Result<Vec<u8>, Error> {
    if value_type(core) != "DocumentElement" {
        return Err(format!(
            "core_to_docx expects a DocumentElement, got {:?}",
            value_type(core)
        ));
    }
    Ok(serialize_document(core))
}

type Error = String;

fn parse_xml(bytes: &[u8], label: &str) -> Result<Document, Error> {
    Document::parse(bytes).map_err(|e| format!("malformed DOCX XML in {label}: {e}"))
}

fn map_zip_error(error: ZipError) -> Error {
    match error {
        ZipError::Encrypted(message) => format!("malformed DOCX package: {message}"),
        ZipError::Format(message) => format!("malformed DOCX package: {message}"),
    }
}

// ---------------------------------------------------------------------------
// XML helpers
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

fn ruby_strip(text: &str) -> &str {
    text.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{000b}' | '\u{000c}' | '\0'))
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

// ---------------------------------------------------------------------------
// Tiny JSON helpers
// ---------------------------------------------------------------------------

fn value_type(value: &Value) -> &str {
    value.get("type").and_then(Value::as_str).unwrap_or("")
}

fn value_str(value: &Value, key: &str) -> Option<String> {
    match value.get(key) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string()),
    }
}

fn value_array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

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

// ---------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct RunFonts {
    ascii: Option<String>,
    h_ansi: Option<String>,
    east_asia: Option<String>,
    cs: Option<String>,
}

impl RunFonts {
    fn from_element(doc: &Document, id: NodeId) -> RunFonts {
        RunFonts {
            ascii: attr(doc, id, "ascii"),
            h_ansi: attr(doc, id, "hAnsi"),
            east_asia: attr(doc, id, "eastAsia"),
            cs: attr(doc, id, "cs"),
        }
    }

    /// `SymbolFont.font_name(fonts)`: first non-empty of ascii, hAnsi,
    /// eastAsia, cs.
    fn font_name(&self) -> Option<String> {
        [
            &self.ascii,
            &self.h_ansi,
            &self.east_asia,
            &self.cs,
        ]
        .into_iter()
        .find_map(|value| value.as_ref().filter(|text| !text.is_empty()).cloned())
    }
}

#[derive(Debug, Clone, Default)]
struct RunProps {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: bool,
    strike: bool,
    double_strike: bool,
    vertical_align: Option<String>,
    small_caps: bool,
    caps: bool,
    hidden: bool,
    highlight: bool,
    rstyle: Option<String>,
    fonts: Option<RunFonts>,
}

impl RunProps {
    fn parse(doc: &Document, rpr: NodeId) -> RunProps {
        let mut props = RunProps::default();
        for child in element_children(doc, rpr) {
            let name = local_name(doc, child);
            match name.as_str() {
                "rStyle" => props.rstyle = attr(doc, child, "val"),
                "rFonts" => props.fonts = Some(RunFonts::from_element(doc, child)),
                "b" => props.bold = Some(boolean_toggle(doc, child)),
                "i" => props.italic = Some(boolean_toggle(doc, child)),
                "u" => props.underline = true,
                "strike" => props.strike = true,
                "dstrike" => props.double_strike = true,
                "vertAlign" => {
                    props.vertical_align = Some(attr(doc, child, "val").unwrap_or_default())
                }
                "smallCaps" => props.small_caps = true,
                "caps" => props.caps = true,
                "vanish" => props.hidden = true,
                "highlight" => props.highlight = true,
                _ => {}
            }
        }
        props
    }

    fn plain(&self) -> bool {
        self.bold.is_none()
            && self.italic.is_none()
            && !self.underline
            && !self.strike
            && !self.double_strike
            && self.vertical_align.is_none()
            && !self.small_caps
            && !self.caps
            && !self.hidden
            && !self.highlight
    }

    fn bold_on(&self) -> bool {
        self.bold == Some(true)
    }

    fn italic_on(&self) -> bool {
        self.italic == Some(true)
    }
}

/// ST_OnOff: absent val (or anything outside the off spellings) is on.
fn boolean_toggle(doc: &Document, element: NodeId) -> bool {
    match attr(doc, element, "val") {
        None => true,
        Some(value) => !matches!(value.as_str(), "0" | "false" | "off"),
    }
}

// ---------------------------------------------------------------------------
// Styles (StyleResolver)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct StyleDef {
    id: String,
    name: Option<String>,
    based_on: Option<String>,
    outline_level: Option<i64>,
    rpr_fonts: Option<RunFonts>,
}

#[derive(Default)]
struct StyleResolver {
    style_map: HashMap<String, String>,
    styles: Vec<StyleDef>,
}

fn heading_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(heading|h)\s*(\d+)$").expect("heading regex"))
}

fn heading_level_of(name: &str) -> Option<i64> {
    heading_regex()
        .captures(name)
        .and_then(|caps| caps.get(2))
        .and_then(|m| m.as_str().parse::<i64>().ok())
}

impl StyleResolver {
    fn parse(doc: &Document) -> StyleResolver {
        let mut resolver = StyleResolver::default();
        let root = doc.root();
        for style_el in element_children(doc, root) {
            if local_name(doc, style_el) != "style" {
                continue;
            }
            let Some(id) = attr(doc, style_el, "styleId") else {
                continue;
            };
            let name = first_child_named(doc, style_el, "name")
                .and_then(|name_el| attr(doc, name_el, "val"));
            let based_on = first_child_named(doc, style_el, "basedOn")
                .and_then(|based_el| attr(doc, based_el, "val"));
            let outline_level = first_child_named(doc, style_el, "pPr")
                .and_then(|ppr| first_child_named(doc, ppr, "outlineLvl"))
                .map(|ol| {
                    attr(doc, ol, "val")
                        .map(|v| ruby_to_i(&v))
                        .unwrap_or(0)
                });
            let rpr_fonts = first_child_named(doc, style_el, "rPr")
                .and_then(|rpr| first_child_named(doc, rpr, "rFonts"))
                .map(|fonts| RunFonts::from_element(doc, fonts));
            resolver.styles.push(StyleDef {
                id,
                name,
                based_on,
                outline_level,
                rpr_fonts,
            });
        }

        let mut style_map = HashMap::new();
        for style in &resolver.styles {
            let Some(name) = style.name.clone() else {
                continue;
            };
            if style.id.is_empty() {
                continue;
            }
            style_map.insert(style.id.clone(), name);
            if resolver.heading_by_based_on(style) {
                let level = resolver.heading_level_from_chain(style);
                style_map.insert(style.id.clone(), format!("Heading{level}"));
            }
        }
        resolver.style_map = style_map;
        resolver
    }

    fn find_style(&self, id: &str) -> Option<&StyleDef> {
        self.styles.iter().find(|style| style.id == id)
    }

    fn heading_by_based_on(&self, style: &StyleDef) -> bool {
        let Some(_) = style.based_on else {
            return false;
        };
        let mut visited: HashSet<&str> = HashSet::new();
        let mut current = Some(style);
        while let Some(entry) = current {
            if !visited.insert(entry.id.as_str()) {
                break;
            }
            let Some(parent_id) = entry.based_on.as_deref() else {
                break;
            };
            if heading_regex().is_match(parent_id) {
                return true;
            }
            current = self.find_style(parent_id);
        }
        false
    }

    fn heading_level_from_chain(&self, style: &StyleDef) -> i64 {
        let mut visited: HashSet<&str> = HashSet::new();
        let mut current = Some(style);
        while let Some(entry) = current {
            if !visited.insert(entry.id.as_str()) {
                break;
            }
            if let Some(name) = entry.name.as_deref() {
                if let Some(level) = heading_level_of(name) {
                    return level;
                }
            }
            let Some(parent_id) = entry.based_on.as_deref() else {
                break;
            };
            current = self.find_style(parent_id);
        }
        1
    }

    fn resolve_style_name(&self, doc: &Document, paragraph: NodeId) -> String {
        let value = paragraph_style_value(doc, paragraph);
        self.style_map
            .get(&value)
            .cloned()
            .unwrap_or(value)
    }

    fn heading(&self, doc: &Document, paragraph: NodeId) -> bool {
        if paragraph_properties(doc, paragraph).is_none() {
            return false;
        }
        let style_name = self.resolve_style_name(doc, paragraph);
        if heading_regex().is_match(&style_name) {
            return true;
        }
        if let Some(level) = outline_level_of_paragraph(doc, paragraph) {
            if level > 0 {
                return true;
            }
        }
        let style_id = paragraph_style_value(doc, paragraph);
        if let Some(style) = self.find_style(&style_id) {
            if style.outline_level.unwrap_or(0) > 0 {
                return true;
            }
        }
        false
    }

    fn heading_level(&self, doc: &Document, paragraph: NodeId) -> Option<i64> {
        let style_name = self.resolve_style_name(doc, paragraph);
        if let Some(level) = heading_level_of(&style_name) {
            return Some(level);
        }
        if let Some(level) = outline_level_of_paragraph(doc, paragraph) {
            if level > 0 {
                return Some(level);
            }
        }
        None
    }

    fn list_item(&self, doc: &Document, paragraph: NodeId) -> bool {
        if paragraph_properties(doc, paragraph).is_none() {
            return false;
        }
        paragraph_num_id(doc, paragraph).is_some_and(|num_id| num_id > 0)
    }

    fn role_from_style(&self, doc: &Document, paragraph: NodeId) -> Option<&'static str> {
        let style_name = self.resolve_style_name(doc, paragraph);
        static QUOTE: OnceLock<Regex> = OnceLock::new();
        static CODE: OnceLock<Regex> = OnceLock::new();
        static LITERAL: OnceLock<Regex> = OnceLock::new();
        static EXAMPLE: OnceLock<Regex> = OnceLock::new();
        let quote = QUOTE.get_or_init(|| Regex::new(r"(?i)\bquote\b").unwrap());
        let code = CODE.get_or_init(|| Regex::new(r"(?i)\b(code|source|listing)\b").unwrap());
        let literal = LITERAL.get_or_init(|| Regex::new(r"(?i)\bliteral\b").unwrap());
        let example = EXAMPLE.get_or_init(|| Regex::new(r"(?i)\bexample\b").unwrap());
        if quote.is_match(&style_name) {
            Some("quote")
        } else if code.is_match(&style_name) {
            Some("source")
        } else if literal.is_match(&style_name) {
            Some("literal")
        } else if example.is_match(&style_name) {
            Some("example")
        } else {
            None
        }
    }

    fn run_semantic_role(&self, doc: &Document, paragraph: NodeId) -> Option<&'static str> {
        let rpr = run_properties_element(doc, paragraph)?;
        let rstyle = first_child_named(doc, rpr, "rStyle")?;
        let value = attr(doc, rstyle, "val").unwrap_or_default();
        let style_name = self.style_map.get(&value).cloned().unwrap_or(value);
        static CODE: OnceLock<Regex> = OnceLock::new();
        static STRONG: OnceLock<Regex> = OnceLock::new();
        static EM: OnceLock<Regex> = OnceLock::new();
        static CITATION: OnceLock<Regex> = OnceLock::new();
        let code = CODE.get_or_init(|| {
            Regex::new(r"(?i)\b(code|verbatim|teletype|keyboard)\b").unwrap()
        });
        let strong = STRONG.get_or_init(|| Regex::new(r"(?i)\bstrong\b").unwrap());
        let em = EM.get_or_init(|| Regex::new(r"(?i)\b(emphasis|em)\b").unwrap());
        let citation = CITATION.get_or_init(|| Regex::new(r"(?i)\bcitation\b").unwrap());
        if code.is_match(&style_name) {
            Some("monospace")
        } else if strong.is_match(&style_name) {
            Some("bold")
        } else if em.is_match(&style_name) || citation.is_match(&style_name) {
            Some("italic")
        } else {
            None
        }
    }

    fn run_style_font_name(&self, doc: &Document, paragraph: NodeId) -> Option<String> {
        let rpr = run_properties_element(doc, paragraph)?;
        let rstyle = first_child_named(doc, rpr, "rStyle")?;
        let style_id = attr(doc, rstyle, "val").unwrap_or_default();
        if style_id.is_empty() {
            return None;
        }
        let mut visited: HashSet<&str> = HashSet::new();
        let mut current = Some(style_id.as_str());
        while let Some(id) = current {
            if !visited.insert(id) {
                break;
            }
            let style = self.find_style(id)?;
            if let Some(fonts) = &style.rpr_fonts {
                if let Some(name) = fonts.font_name() {
                    return Some(name);
                }
            }
            current = style.based_on.as_deref();
        }
        None
    }
}

// ---------------------------------------------------------------------------
// Paragraph property reads
// ---------------------------------------------------------------------------

fn paragraph_properties(doc: &Document, paragraph: NodeId) -> Option<NodeId> {
    first_child_named(doc, paragraph, "pPr")
}

fn paragraph_style_value(doc: &Document, paragraph: NodeId) -> String {
    paragraph_properties(doc, paragraph)
        .and_then(|props| first_child_named(doc, props, "pStyle"))
        .and_then(|style| attr(doc, style, "val"))
        .unwrap_or_default()
}

fn outline_level_of_paragraph(doc: &Document, paragraph: NodeId) -> Option<i64> {
    paragraph_properties(doc, paragraph)
        .and_then(|props| first_child_named(doc, props, "outlineLvl"))
        .map(|level| {
            attr(doc, level, "val")
                .map(|value| ruby_to_i(&value))
                .unwrap_or(0)
        })
}

fn numbering_value(doc: &Document, paragraph: NodeId, child_name: &str) -> Option<i64> {
    let props = paragraph_properties(doc, paragraph)?;
    let num_pr = first_child_named(doc, props, "numPr")?;
    let child = first_child_named(doc, num_pr, child_name)?;
    let value = attr(doc, child, "val")?;
    Some(ruby_to_i(&value))
}

fn paragraph_num_id(doc: &Document, paragraph: NodeId) -> Option<i64> {
    numbering_value(doc, paragraph, "numId")
}

fn paragraph_ilvl(doc: &Document, paragraph: NodeId) -> Option<i64> {
    numbering_value(doc, paragraph, "ilvl")
}

fn bookmark_id(doc: &Document, paragraph: NodeId) -> Option<String> {
    element_children(doc, paragraph)
        .into_iter()
        .find(|&child| local_name(doc, child) == "bookmarkStart")
        .and_then(|start| attr(doc, start, "id"))
}

fn section_break(doc: &Document, paragraph: NodeId) -> bool {
    paragraph_properties(doc, paragraph)
        .and_then(|props| first_child_named(doc, props, "sectPr"))
        .is_some_and(|sect| first_child_named(doc, sect, "type").is_some())
}

fn run_properties_element(doc: &Document, run: NodeId) -> Option<NodeId> {
    first_child_named(doc, run, "rPr")
}

// ---------------------------------------------------------------------------
// Numbering (NumberingResolver)
// ---------------------------------------------------------------------------

const ORDERED_FORMATS: [&str; 13] = [
    "decimal",
    "lowerLetter",
    "upperLetter",
    "lowerRoman",
    "upperRoman",
    "russianLower",
    "russianUpper",
    "hebrew1",
    "hebrew2",
    "thaiLetters",
    "japaneseDigitalTenji",
    "japaneseKorean",
    "chineseCounting",
];

fn marker_type_for(fmt: &str) -> &'static str {
    match fmt {
        "decimal" => "ordered",
        "lowerLetter" => "lower_alpha",
        "upperLetter" => "upper_alpha",
        "lowerRoman" => "lower_roman",
        "upperRoman" => "upper_roman",
        "bullet" => "unordered",
        _ => "ordered",
    }
}

#[derive(Default)]
struct NumberingResolver {
    map: HashMap<i64, &'static str>,
}

impl NumberingResolver {
    fn parse(doc: &Document) -> NumberingResolver {
        let mut resolver = NumberingResolver::default();
        let root = doc.root();

        // abstractNumId -> first level's numFmt
        let mut definitions: HashMap<String, Option<String>> = HashMap::new();
        let mut instances: Vec<(i64, String)> = Vec::new();
        for child in element_children(doc, root) {
            match local_name(doc, child).as_str() {
                "abstractNum" => {
                    let Some(id) = attr(doc, child, "abstractNumId") else {
                        continue;
                    };
                    let first_level = element_children(doc, child)
                        .into_iter()
                        .find(|&level| local_name(doc, level) == "lvl");
                    let fmt = first_level.map(|level| {
                        first_child_named(doc, level, "numFmt")
                            .and_then(|num_fmt| attr(doc, num_fmt, "val"))
                            .unwrap_or_else(|| "bullet".to_string())
                    });
                    definitions.insert(id, fmt);
                }
                "num" => {
                    let Some(num_id) = attr(doc, child, "numId") else {
                        continue;
                    };
                    let Some(abstract_id) = first_child_named(doc, child, "abstractNumId")
                        .and_then(|abstract_el| attr(doc, abstract_el, "val"))
                    else {
                        continue;
                    };
                    instances.push((ruby_to_i(&num_id), abstract_id));
                }
                _ => {}
            }
        }

        for (num_id, abstract_id) in instances {
            let Some(Some(fmt)) = definitions.get(&abstract_id) else {
                continue;
            };
            let ordered = ORDERED_FORMATS.contains(&fmt.as_str());
            let marker_type = marker_type_for(fmt);
            // The ordered flag only matters to the resolvers that expose
            // it; the transform reads marker_type. Keep both consistent
            // with Ruby by deriving the marker from the format string.
            let _ = ordered;
            resolver.map.insert(num_id, marker_type);
        }
        resolver
    }

    fn marker_type(&self, num_id: i64) -> &'static str {
        self.map.get(&num_id).copied().unwrap_or("asterisk")
    }
}

// ---------------------------------------------------------------------------
// Footnotes part
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct FootnoteEntry {
    id: Option<String>,
    type_attr: Option<String>,
    paragraphs: Vec<String>,
}

fn paragraph_runs_text(doc: &Document, paragraph: NodeId) -> String {
    let mut text = String::new();
    for child in element_children(doc, paragraph) {
        if local_name(doc, child) != "r" {
            continue;
        }
        for run_child in element_children(doc, child) {
            if local_name(doc, run_child) == "t" {
                text.push_str(&doc.text(run_child).unwrap_or_default());
            }
        }
    }
    text
}

fn parse_footnote_entries(doc: &Document) -> Vec<FootnoteEntry> {
    let mut entries = Vec::new();
    for child in element_children(doc, doc.root()) {
        if local_name(doc, child) != "footnote" {
            continue;
        }
        let paragraphs = element_children(doc, child)
            .into_iter()
            .filter(|&para| local_name(doc, para) == "p")
            .map(|para| paragraph_runs_text(doc, para))
            .collect();
        entries.push(FootnoteEntry {
            id: attr(doc, child, "id"),
            type_attr: attr(doc, child, "type"),
            paragraphs,
        });
    }
    entries
}

// ---------------------------------------------------------------------------
// ToCoreModel transform
// ---------------------------------------------------------------------------

/// One transformed paragraph-content item before TextContent wrapping.
enum Item {
    Text(String),
    Node(Value),
}

impl Item {
    fn into_value(self) -> Value {
        match self {
            Item::Text(text) => core("TextContent", vec![("text", str_value(&text))]),
            Item::Node(value) => value,
        }
    }
}

struct Parser<'a> {
    doc: &'a Document,
    styles: StyleResolver,
    numbering: NumberingResolver,
}

enum Dispatch {
    None,
    One(Value),
    Consumed(usize, Vec<Value>),
}

impl<'a> Parser<'a> {
    fn doc(&self) -> &'a Document {
        self.doc
    }

    fn transform_document(&self, footnote_entries: &[FootnoteEntry]) -> Value {
        let doc = self.doc();
        let body = first_child_named(doc, doc.root(), "body");

        let doc_title = body.and_then(|body| self.extract_document_title(body));
        let mut children = match body {
            Some(body) => self.transform_body(body),
            None => Vec::new(),
        };

        // Footnote definitions ride along as document-level children.
        let definitions: Vec<Value> = footnote_entries
            .iter()
            .filter(|entry| entry.type_attr.is_none())
            .filter_map(|entry| {
                let id = entry.id.clone()?;
                let text = entry.paragraphs.join("\n");
                if ruby_strip(&text).is_empty() {
                    return None;
                }
                Some(core(
                    "Footnote",
                    vec![("id", str_value(&id)), ("content", str_value(&text))],
                ))
            })
            .collect();
        children.extend(definitions);

        if let Some(title) = doc_title.as_deref() {
            if let Some(first) = children.first() {
                let is_h1_section = value_type(first) == "SectionElement"
                    && value_str(first, "title").as_deref() == Some(title)
                    && first.get("level").and_then(Value::as_i64) == Some(1);
                if is_h1_section {
                    children.remove(0);
                }
            }
        }

        let mut attrs: Vec<(&str, Value)> = Vec::new();
        if let Some(title) = doc_title {
            attrs.push(("title", str_value(&title)));
        }
        attrs.push(("children", Value::Array(children)));
        core("DocumentElement", attrs)
    }

    fn extract_document_title(&self, body: NodeId) -> Option<String> {
        let doc = self.doc();
        for child in element_children(doc, body) {
            if local_name(doc, child) != "p" {
                continue;
            }
            if !self.styles.heading(doc, child) {
                continue;
            }
            if self.styles.heading_level(doc, child) != Some(1) {
                continue;
            }
            return Some(paragraph_runs_text(doc, child));
        }
        None
    }

    fn transform_body(&self, body: NodeId) -> Vec<Value> {
        let doc = self.doc();
        let elements: Vec<NodeId> = element_children(doc, body)
            .into_iter()
            .filter(|&child| matches!(local_name(doc, child).as_str(), "p" | "tbl" | "sdt"))
            .collect();

        let mut result = Vec::new();
        let mut index = 0usize;
        while index < elements.len() {
            let element = elements[index];
            let dispatch = self.dispatch_element(element, index, &elements);
            match dispatch {
                Dispatch::None => index += 1,
                Dispatch::One(value) => {
                    result.push(value);
                    index += 1;
                }
                Dispatch::Consumed(consumed, values) => {
                    result.extend(values);
                    index += consumed.max(1).min(elements.len() - index);
                }
            }
        }
        result
    }

    fn is_paragraph(&self, element: NodeId) -> bool {
        local_name(self.doc(), element) == "p"
    }

    fn dispatch_element(&self, element: NodeId, index: usize, elements: &[NodeId]) -> Dispatch {
        if self.is_paragraph(element) {
            return self.dispatch_paragraph(element, index, elements);
        }
        Dispatch::One(self.transform_table(element))
    }

    fn dispatch_paragraph(
        &self,
        paragraph: NodeId,
        index: usize,
        elements: &[NodeId],
    ) -> Dispatch {
        let doc = self.doc();
        if section_break(doc, paragraph) {
            // Section break: content first when present; a standalone
            // section break becomes a thematic break.
            let content: String = element_children(doc, paragraph)
                .into_iter()
                .filter(|&child| local_name(doc, child) == "r")
                .map(|run| {
                    element_children(doc, run)
                        .into_iter()
                        .filter(|&c| local_name(doc, c) == "t")
                        .map(|t| doc.text(t).unwrap_or_default())
                        .collect::<String>()
                })
                .collect();
            if !ruby_strip(&content).is_empty() {
                return Dispatch::One(self.transform_paragraph(paragraph));
            }
            return Dispatch::One(core(
                "Block",
                vec![("block_semantic_type", str_value("thematic_break"))],
            ));
        }
        if self.styles.heading(doc, paragraph) {
            return Dispatch::One(self.transform_heading(paragraph));
        }
        if self.styles.list_item(doc, paragraph) {
            return self.group_list(elements, index);
        }
        Dispatch::One(self.transform_paragraph(paragraph))
    }

    fn group_list(&self, elements: &[NodeId], start_index: usize) -> Dispatch {
        let doc = self.doc();
        let first = elements[start_index];
        let num_id = paragraph_num_id(doc, first).unwrap_or(0);
        let mut items = Vec::new();
        let mut consumed = 0usize;
        let mut index = start_index;
        while index < elements.len() {
            let para = elements[index];
            if !self.is_paragraph(para) {
                break;
            }
            if !self.styles.list_item(doc, para) {
                break;
            }
            if paragraph_num_id(doc, para).unwrap_or(0) != num_id {
                break;
            }
            items.push(self.transform_list_item(para));
            consumed += 1;
            index += 1;
        }
        let list_block = core(
            "ListBlock",
            vec![
                ("marker_type", str_value(self.numbering.marker_type(num_id))),
                ("items", Value::Array(items)),
            ],
        );
        Dispatch::Consumed(consumed, vec![list_block])
    }

    fn transform_heading(&self, paragraph: NodeId) -> Value {
        let level = self
            .styles
            .heading_level(self.doc(), paragraph)
            .unwrap_or(1);
        let children = self.transform_paragraph_content(paragraph);
        let title = extract_plain_text(&children);
        let mut attrs: Vec<(&str, Value)> = vec![
            ("level", Value::from(level)),
            ("title", str_value(&title)),
        ];
        if let Some(id) = bookmark_id(self.doc(), paragraph) {
            attrs.push(("id", str_value(&id)));
        }
        core("SectionElement", attrs)
    }

    fn transform_list_item(&self, paragraph: NodeId) -> Value {
        let ilvl = paragraph_ilvl(self.doc(), paragraph).unwrap_or(0);
        let children = self.transform_paragraph_content(paragraph);
        let content = extract_plain_text(&children);
        let marker = if ilvl == 0 {
            "*".to_string()
        } else {
            "*".repeat((ilvl + 1).max(0) as usize)
        };
        core(
            "ListItem",
            vec![
                ("marker", str_value(&marker)),
                ("content", str_value(&content)),
                ("children", Value::Array(children)),
            ],
        )
    }

    fn transform_paragraph(&self, paragraph: NodeId) -> Value {
        let doc = self.doc();
        let block_type = self
            .styles
            .role_from_style(doc, paragraph)
            .unwrap_or("paragraph");
        let children = self.transform_paragraph_content(paragraph);
        let content = extract_plain_text(&children);
        let mut attrs: Vec<(&str, Value)> = vec![
            ("block_semantic_type", str_value(block_type)),
            ("content", str_value(&content)),
            ("children", Value::Array(children)),
        ];
        if let Some(id) = bookmark_id(doc, paragraph) {
            attrs.push(("id", str_value(&id)));
        }
        core("Block", attrs)
    }

    fn transform_paragraph_content(&self, paragraph: NodeId) -> Vec<Value> {
        let doc = self.doc();
        let mut out = Vec::new();
        for child in element_children(doc, paragraph) {
            let items: Vec<Item> = match local_name(doc, child).as_str() {
                "r" => self.transform_run(child).into_iter().collect(),
                "hyperlink" => self.transform_hyperlink(child).into_iter().collect(),
                "sdt" => match self.transform_sdt_dispatch(child) {
                    Dispatch::None => Vec::new(),
                    Dispatch::One(value) => vec![Item::Node(value)],
                    Dispatch::Consumed(_, values) => {
                        values.into_iter().map(Item::Node).collect()
                    }
                },
                "fldSimple" => self.transform_simple_field(child).into_iter().collect(),
                // proofErr, oMath/oMathPara (unsupported), pPr, bookmarks
                // and the remaining mixed-content tags are skipped.
                _ => Vec::new(),
            };
            for item in items {
                out.push(item.into_value());
            }
        }
        out
    }

    // -- runs -------------------------------------------------------------

    fn transform_run(&self, run: NodeId) -> Option<Item> {
        let doc = self.doc();
        let mut non_text: Vec<Value> = Vec::new();
        let mut text = String::new();

        for child in element_children(doc, run) {
            match local_name(doc, child).as_str() {
                "t" => text.push_str(&doc.text(child).unwrap_or_default()),
                _ => {}
            }
        }

        // Ruby collects non-text children in collection order: breaks,
        // footnoteReference, endnoteReference (unhandled), drawings, tab,
        // oMath, delText, sym, noBreakHyphen, alternateContent.
        for child in element_children(doc, run) {
            if local_name(doc, child) == "br" {
                non_text.push(self.transform_break(child));
            }
        }
        if let Some(reference) = first_child_named(doc, run, "footnoteReference") {
            non_text.push(self.transform_footnote_reference(reference));
        }
        for child in element_children(doc, run) {
            if local_name(doc, child) == "drawing" {
                non_text.push(self.transform_drawing(child));
            }
        }
        if first_child_named(doc, run, "tab").is_some() {
            non_text.push(str_value("\t"));
        }
        if let Some(del_text) = first_child_named(doc, run, "delText") {
            let deleted = doc.text(del_text).unwrap_or_default();
            if !deleted.is_empty() {
                non_text.push(core(
                    "InlineElement",
                    vec![
                        ("format_type", str_value("strikethrough")),
                        ("content", str_value(&deleted)),
                    ],
                ));
            }
        }
        if let Some(sym) = first_child_named(doc, run, "sym") {
            let mapped = symbol_font::map_char_code(
                attr(doc, sym, "char").as_deref(),
                attr(doc, sym, "font").as_deref(),
            );
            if !mapped.is_empty() {
                non_text.push(str_value(&mapped));
            }
        }
        if first_child_named(doc, run, "noBreakHyphen").is_some() {
            non_text.push(str_value("\u{2011}"));
        }

        if !non_text.is_empty() && text.is_empty() {
            return Some(Item::Node(non_text.swap_remove(0)));
        }
        if text.is_empty() && non_text.is_empty() {
            return Some(Item::Text(String::new()));
        }

        let props = run_properties_element(doc, run).map(|rpr| RunProps::parse(doc, rpr));
        let font_name = props
            .as_ref()
            .and_then(|props| props.fonts.as_ref())
            .and_then(|fonts| fonts.font_name())
            .or_else(|| self.styles.run_style_font_name(doc, run))
            .or_else(|| {
                props
                    .as_ref()
                    .and_then(|props| props.fonts.as_ref())
                    .and_then(|fonts| fonts.font_name())
            });
        let text = match (&font_name, text.is_empty()) {
            (Some(font), false) => symbol_font::map_text(&text, font),
            _ => text,
        };

        let plain = match &props {
            None => true,
            Some(props) => props.plain(),
        };
        if plain {
            return Some(Item::Text(text));
        }
        let props = props.as_ref()?;
        let fmt = self.run_format_type(doc, run, props);
        match fmt {
            Some(fmt) => Some(Item::Node(core(
                "InlineElement",
                vec![
                    ("format_type", str_value(fmt)),
                    ("content", str_value(&text)),
                ],
            ))),
            None => Some(Item::Text(text)),
        }
    }

    fn run_format_type(&self, doc: &Document, run: NodeId, props: &RunProps) -> Option<&'static str> {
        if let Some(role) = self.styles.run_semantic_role(doc, run) {
            match role {
                "monospace" => return Some("monospace"),
                "bold" => return Some("bold"),
                "italic" => return Some("italic"),
                _ => {}
            }
        }
        if props.bold_on() {
            Some("bold")
        } else if props.italic_on() {
            Some("italic")
        } else if props.underline {
            Some("underline")
        } else if props.strike || props.double_strike {
            Some("strikethrough")
        } else if props.vertical_align.as_deref() == Some("subscript") {
            Some("subscript")
        } else if props.vertical_align.as_deref() == Some("superscript") {
            Some("superscript")
        } else if props.small_caps {
            Some("small")
        } else if props.caps {
            Some("bold")
        } else if props.highlight {
            Some("highlight")
        } else if props.hidden {
            None
        } else {
            None
        }
    }

    fn transform_break(&self, br: NodeId) -> Value {
        let doc = self.doc();
        if attr(doc, br, "type").as_deref() == Some("page") {
            core("Block", vec![("block_semantic_type", str_value("page_break"))])
        } else {
            core(
                "InlineElement",
                vec![("format_type", str_value("hard_line_break"))],
            )
        }
    }

    fn transform_footnote_reference(&self, reference: NodeId) -> Value {
        let mut attrs: Vec<(&str, Value)> = Vec::new();
        if let Some(id) = attr(self.doc(), reference, "id") {
            attrs.push(("id", str_value(&id)));
        }
        core("FootnoteReference", attrs)
    }

    fn transform_hyperlink(&self, hyperlink: NodeId) -> Option<Item> {
        let doc = self.doc();
        let mut content: Vec<Item> = Vec::new();
        for child in element_children(doc, hyperlink) {
            if local_name(doc, child) == "r" {
                if let Some(item) = self.transform_run(child) {
                    content.push(item);
                }
            }
        }
        let text: String = content
            .iter()
            .map(|item| match item {
                Item::Text(text) => text.clone(),
                Item::Node(value) => value_str(value, "content").unwrap_or_default(),
            })
            .collect();
        let target = match attr(doc, hyperlink, "id") {
            Some(id) if !id.is_empty() => Some(id),
            _ => attr(doc, hyperlink, "anchor").map(|anchor| format!("#{anchor}")),
        };
        let mut attrs: Vec<(&str, Value)> = vec![
            ("format_type", str_value("link")),
            ("content", str_value(&text)),
        ];
        if let Some(target) = target {
            attrs.push(("target", str_value(&target)));
        }
        Some(Item::Node(core("InlineElement", attrs)))
    }

    fn transform_simple_field(&self, field: NodeId) -> Option<Item> {
        let doc = self.doc();
        let runs: Vec<NodeId> = element_children(doc, field)
            .into_iter()
            .filter(|&child| local_name(doc, child) == "r")
            .collect();
        if runs.is_empty() {
            return None;
        }
        let text: String = runs
            .iter()
            .map(|&run| {
                element_children(doc, run)
                    .into_iter()
                    .filter(|&child| local_name(doc, child) == "t")
                    .map(|t| doc.text(t).unwrap_or_default())
                    .collect::<String>()
            })
            .collect();
        if text.is_empty() {
            return None;
        }
        let instr = attr(doc, field, "instr").unwrap_or_default();
        static METADATA: OnceLock<Regex> = OnceLock::new();
        static PAGE: OnceLock<Regex> = OnceLock::new();
        static HYPERLINK: OnceLock<Regex> = OnceLock::new();
        static TOC: OnceLock<Regex> = OnceLock::new();
        static HYPERLINK_URL: OnceLock<Regex> = OnceLock::new();
        let metadata = METADATA.get_or_init(|| {
            Regex::new(r"(?i)^(TITLE|AUTHOR|SUBJECT|KEYWORDS|DOCPROPERTY)\b").unwrap()
        });
        let page = PAGE.get_or_init(|| Regex::new(r"(?i)^(PAGE|NUMPAGES)\b").unwrap());
        let hyperlink = HYPERLINK.get_or_init(|| Regex::new(r"(?i)^HYPERLINK\b").unwrap());
        let toc = TOC.get_or_init(|| {
            Regex::new(r"(?i)^(TOC|PAGEREF|REF|NOTEREF)\b").unwrap()
        });
        let hyperlink_url = HYPERLINK_URL
            .get_or_init(|| Regex::new(r#"(?i)HYPERLINK\s+"([^"]+)""#).unwrap());
        if metadata.is_match(&instr) {
            Some(Item::Text(text))
        } else if page.is_match(&instr) {
            None
        } else if hyperlink.is_match(&instr) {
            match hyperlink_url
                .captures(&instr)
                .and_then(|caps| caps.get(1))
                .map(|m| m.as_str().to_string())
            {
                Some(url) => Some(Item::Node(core(
                    "InlineElement",
                    vec![
                        ("format_type", str_value("link")),
                        ("content", str_value(&text)),
                        ("target", str_value(&url)),
                    ],
                ))),
                None => Some(Item::Text(text)),
            }
        } else if toc.is_match(&instr) {
            None
        } else {
            Some(Item::Text(text))
        }
    }

    // -- images -----------------------------------------------------------

    fn transform_drawing(&self, drawing: NodeId) -> Value {
        let doc = self.doc();
        if let Some(inline) = first_child_named(doc, drawing, "inline") {
            self.image_from_frame(inline, true)
        } else if let Some(anchor) = first_child_named(doc, drawing, "anchor") {
            self.image_from_frame(anchor, false)
        } else {
            image_value(None, None, None, None, true)
        }
    }

    fn image_from_frame(&self, frame: NodeId, inline: bool) -> Value {
        let doc = self.doc();
        let extent = first_child_named(doc, frame, "extent");
        let width = extent.and_then(|extent| extent_px(doc, extent, "cx"));
        let height = extent.and_then(|extent| extent_px(doc, extent, "cy"));
        let doc_pr = first_child_named(doc, frame, "docPr");
        let alt = doc_pr.and_then(|doc_pr| {
            attr(doc, doc_pr, "name").or_else(|| attr(doc, doc_pr, "id"))
        });
        let src = first_child_named(doc, frame, "graphic")
            .and_then(|graphic| first_child_named(doc, graphic, "graphicData"))
            .and_then(|data| first_child_named(doc, data, "pic"))
            .and_then(|pic| first_child_named(doc, pic, "blipFill"))
            .and_then(|fill| first_child_named(doc, fill, "blip"))
            .and_then(|blip| attr(doc, blip, "embed"));
        image_value(src.as_deref(), alt.as_deref(), width.as_deref(), height.as_deref(), inline)
    }

    // -- tables -----------------------------------------------------------

    fn transform_table(&self, table: NodeId) -> Value {
        let doc = self.doc();
        let rows: Vec<NodeId> = element_children(doc, table)
            .into_iter()
            .filter(|&child| local_name(doc, child) == "tr")
            .collect();

        #[derive(Clone, Copy)]
        struct CellSpec {
            colspan: i64,
            rowspan: i64,
            covered: bool,
        }

        // Grid geometry: colspan from w:gridSpan, rowspan grown over the
        // vMerge continuations below a restart cell.
        let mut specs: Vec<Vec<CellSpec>> = Vec::new();
        let mut row_cells: Vec<Vec<NodeId>> = Vec::new();
        for row in &rows {
            let cells: Vec<NodeId> = element_children(doc, *row)
                .into_iter()
                .filter(|&child| local_name(doc, child) == "tc")
                .collect();
            row_cells.push(cells);
            specs.push(Vec::new());
        }
        for (r, cells) in row_cells.iter().enumerate() {
            for cell in cells {
                let tc_pr = first_child_named(doc, *cell, "tcPr");
                let grid_span = tc_pr
                    .and_then(|props| first_child_named(doc, props, "gridSpan"))
                    .and_then(|span| attr(doc, span, "val"))
                    .map(|value| ruby_to_i(&value))
                    .unwrap_or(0);
                let colspan = if grid_span < 1 { 1 } else { grid_span };
                let v_merge = tc_pr.and_then(|props| first_child_named(doc, props, "vMerge"));
                let covered = match v_merge {
                    None => false,
                    Some(merge) => attr(doc, merge, "val").as_deref() != Some("restart"),
                };
                specs[r].push(CellSpec {
                    colspan,
                    rowspan: 1,
                    covered,
                });
            }
        }
        for r in 0..rows.len() {
            for ci in 0..specs[r].len() {
                if specs[r][ci].covered {
                    continue;
                }
                let column: i64 = specs[r][..ci].iter().map(|spec| spec.colspan).sum();
                for below in (r + 1)..rows.len() {
                    let mut cursor = 0i64;
                    let covering = specs[below].iter().position(|spec| {
                        let covers = cursor <= column && column < cursor + spec.colspan;
                        cursor += spec.colspan;
                        covers
                    });
                    match covering {
                        Some(index) if specs[below][index].covered => {
                            specs[r][ci].rowspan += 1;
                        }
                        _ => break,
                    }
                }
            }
        }

        let mut row_values = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            let mut cells = Vec::new();
            for (ci, cell) in row_cells[r].iter().enumerate() {
                let spec = specs[r][ci];
                if spec.covered {
                    continue;
                }
                cells.push(self.transform_cell(*cell, spec.colspan, spec.rowspan));
            }
            let header = row_header(doc, *row);
            row_values.push(core(
                "TableRow",
                vec![
                    ("cells", Value::Array(cells)),
                    ("header", Value::Bool(header)),
                ],
            ));
        }
        core("Table", vec![("rows", Value::Array(row_values))])
    }

    fn transform_cell(&self, cell: NodeId, colspan: i64, rowspan: i64) -> Value {
        let doc = self.doc();
        let mut inline_children: Vec<Value> = Vec::new();
        for paragraph in element_children(doc, cell) {
            if local_name(doc, paragraph) != "p" {
                continue;
            }
            inline_children.push(core(
                "InlineElement",
                vec![("format_type", str_value("hard_line_break"))],
            ));
            inline_children.extend(self.extract_inline_from_paragraph(paragraph));
        }
        if !inline_children.is_empty() {
            inline_children.remove(0);
        }
        let content = extract_plain_text(&inline_children);
        let tc_pr = first_child_named(doc, cell, "tcPr");
        let alignment = tc_pr
            .and_then(|props| first_child_named(doc, props, "vAlign"))
            .map(|valign| attr(doc, valign, "val").unwrap_or_default());
        let header = tc_pr
            .and_then(|props| first_child_named(doc, props, "vMerge"))
            .and_then(|merge| attr(doc, merge, "val"))
            .as_deref()
            == Some("restart");
        let mut attrs: Vec<(&str, Value)> = vec![
            ("content", str_value(&content)),
            ("children", Value::Array(inline_children)),
            ("colspan", Value::from(colspan)),
            ("rowspan", Value::from(rowspan)),
            ("header", Value::Bool(header)),
        ];
        if let Some(alignment) = alignment {
            attrs.push(("alignment", str_value(&alignment)));
        }
        core("TableCell", attrs)
    }

    fn extract_inline_from_paragraph(&self, paragraph: NodeId) -> Vec<Value> {
        let transformed = self.transform_paragraph(paragraph);
        let children = value_array(&transformed, "children");
        if !children.is_empty() {
            return children.to_vec();
        }
        let content = value_str(&transformed, "content").unwrap_or_default();
        vec![core("TextContent", vec![("text", str_value(&content))])]
    }

    // -- structured document tags ----------------------------------------

    fn transform_sdt_dispatch(&self, sdt: NodeId) -> Dispatch {
        let doc = self.doc();
        let Some(content) = first_child_named(doc, sdt, "sdtContent") else {
            return Dispatch::None;
        };
        let mut results = Vec::new();
        for child in element_children(doc, content) {
            match local_name(doc, child).as_str() {
                "p" => results.push(self.transform_paragraph(child)),
                "tbl" => results.push(self.transform_table(child)),
                _ => {}
            }
        }
        match results.len() {
            0 => Dispatch::Consumed(1, vec![]),
            1 => Dispatch::One(results.remove(0)),
            _ => {
                let consumed = results.len();
                Dispatch::Consumed(consumed, results)
            }
        }
    }
}

fn row_header(doc: &Document, row: NodeId) -> bool {
    let Some(tr_pr) = first_child_named(doc, row, "trPr") else {
        return false;
    };
    let Some(tbl_header) = first_child_named(doc, tr_pr, "tblHeader") else {
        return false;
    };
    match attr(doc, tbl_header, "val") {
        None => true,
        Some(value) => ruby_to_i(&value) > 0,
    }
}

fn extent_px(doc: &Document, extent: NodeId, dimension: &str) -> Option<String> {
    let raw = attr(doc, extent, dimension)?;
    let value = ruby_to_i(&raw);
    let px = value / 9525;
    if px > 0 {
        Some(format!("{px}px"))
    } else {
        None
    }
}

fn image_value(
    src: Option<&str>,
    alt: Option<&str>,
    width: Option<&str>,
    height: Option<&str>,
    inline: bool,
) -> Value {
    let mut attrs: Vec<(&str, Value)> = vec![("inline", Value::Bool(inline))];
    if let Some(src) = src {
        attrs.push(("src", str_value(src)));
    }
    if let Some(alt) = alt {
        attrs.push(("alt", str_value(alt)));
    }
    if let Some(width) = width {
        attrs.push(("width", str_value(width)));
    }
    if let Some(height) = height {
        attrs.push(("height", str_value(height)));
    }
    let edges = crate::md_transform::derive_selagraph_image_edges(src, alt, None);
    if !edges.is_empty() {
        attrs.push(("edges", Value::Array(edges)));
    }
    core("Image", attrs)
}

/// `OrderedContent#extract_plain_text` over transformed paragraph children.
///
/// Every child flattens through its display text — the parsers' `content`
/// convention (`CoreModel::Base#display_text`, ceradoc-ruby#745): inline
/// markup and blocks carry their `content`, an `Image` its alt text and a
/// `FootnoteReference` its `[^id]` reference marker. Never `Object#to_s`,
/// whose heap address made the enclosing block's content nondeterministic.
fn extract_plain_text(children: &[Value]) -> String {
    let mut text = String::new();
    for child in children {
        match value_type(child) {
            "TextContent" => text.push_str(&value_str(child, "text").unwrap_or_default()),
            ty if is_inline_element_type(ty) => {
                text.push_str(&value_str(child, "content").unwrap_or_default());
            }
            ty if is_block_type(ty) => {
                text.push_str(&value_str(child, "content").unwrap_or_default());
            }
            _ => text.push_str(&display_text(child)),
        }
    }
    text
}

/// `CoreModel::Base#display_text` for the children the explicit arms above
/// do not name: `Image` contributes its alt text, `FootnoteReference` its
/// `[^id]` marker; every other leaf falls back to its `flat_text` (mostly
/// the empty string).
fn display_text(child: &Value) -> String {
    match value_type(child) {
        "Image" => value_str(child, "alt").unwrap_or_default(),
        "FootnoteReference" => format!("[^{}]", value_str(child, "id").unwrap_or_default()),
        _ => crate::wire::core_flat_text(child),
    }
}

fn is_inline_element_type(ty: &str) -> bool {
    matches!(
        ty,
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
            | "HardLineBreakElement"
    )
}

fn is_block_type(ty: &str) -> bool {
    matches!(
        ty,
        "Block"
            | "ParagraphBlock"
            | "SourceBlock"
            | "ListingBlock"
            | "LiteralBlock"
            | "QuoteBlock"
            | "ExampleBlock"
            | "OpenBlock"
            | "SidebarBlock"
            | "PassBlock"
            | "StemBlock"
            | "VerseBlock"
            | "HorizontalRuleBlock"
            | "AnnotationBlock"
            | "CommentBlock"
            | "FrontmatterBlock"
            | "PartIntroBlock"
            | "ReviewerBlock"
            | "AbstractBlock"
    )
}

// ---------------------------------------------------------------------------
// FromCoreModel -> OOXML document parts
// ---------------------------------------------------------------------------

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn xml_escape_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn xml_escape_attr(text: &str) -> String {
    xml_escape_text(text).replace('"', "&quot;")
}

fn run_xml(text: &str, rpr: &str) -> String {
    let preserve = if text.chars().next().is_some_and(char::is_whitespace)
        || text.chars().last().is_some_and(char::is_whitespace)
        || text.contains("  ")
    {
        " xml:space=\"preserve\""
    } else {
        ""
    };
    format!(
        "<w:r>{rpr}<w:t{preserve}>{}</w:t></w:r>",
        xml_escape_text(text)
    )
}

fn paragraph_xml(runs: &str) -> String {
    if runs.is_empty() {
        "<w:p/>".to_string()
    } else {
        format!("<w:p>{runs}</w:p>")
    }
}

#[derive(Clone, PartialEq, Eq)]
enum RenderContent<'a> {
    Text(String),
    Children(&'a [Value]),
}

fn renderable_content(node: &Value) -> RenderContent<'_> {
    let children = value_array(node, "children");
    let content = value_str(node, "content");
    if children.is_empty() {
        return RenderContent::Text(content.unwrap_or_default());
    }
    if content.is_some() && children.iter().all(|child| value_type(child) == "TextContent") {
        return RenderContent::Text(content.unwrap_or_default());
    }
    RenderContent::Children(children)
}

fn text_content(node: &Value) -> String {
    value_str(node, "text").unwrap_or_default()
}

fn format_type_of(inline: &Value) -> String {
    match value_type(inline) {
        "BoldElement" => "bold".to_string(),
        "ItalicElement" => "italic".to_string(),
        "MonospaceElement" => "monospace".to_string(),
        "UnderlineElement" => "underline".to_string(),
        "StrikethroughElement" => "strikethrough".to_string(),
        "SubscriptElement" => "subscript".to_string(),
        "SuperscriptElement" => "superscript".to_string(),
        "HighlightElement" => "highlight".to_string(),
        "LinkElement" => "link".to_string(),
        "CrossReferenceElement" => "xref".to_string(),
        _ => value_str(inline, "format_type").unwrap_or_default(),
    }
}

fn run_with_format(format_type: &str, text: &str) -> String {
    let rpr = match format_type {
        "bold" => "<w:rPr><w:b/></w:rPr>".to_string(),
        "italic" => "<w:rPr><w:i/></w:rPr>".to_string(),
        "underline" => "<w:rPr><w:u w:val=\"single\"/></w:rPr>".to_string(),
        "strikethrough" => "<w:rPr><w:strike/></w:rPr>".to_string(),
        "subscript" | "superscript" => format!(
            "<w:rPr><w:vertAlign w:val=\"{format_type}\"/></w:rPr>"
        ),
        "monospace" => "<w:rPr><w:rFonts w:ascii=\"Courier New\"/></w:rPr>".to_string(),
        "highlight" => "<w:rPr><w:highlight w:val=\"yellow\"/></w:rPr>".to_string(),
        _ => String::new(),
    };
    run_xml(text, &rpr)
}

fn footnote_reference_run(id: &str) -> String {
    format!(
        "<w:r><w:footnoteReference w:id=\"{}\"/></w:r>",
        xml_escape_attr(id)
    )
}

/// `FromCoreModel#content_runs`: inline children -> OOXML runs.
fn content_runs(content: RenderContent<'_>) -> String {
    match content {
        RenderContent::Text(text) => {
            if text.is_empty() {
                String::new()
            } else {
                run_xml(&text, "")
            }
        }
        RenderContent::Children(children) => {
            let mut runs = String::new();
            for child in children {
                match value_type(child) {
                    "TextContent" => runs.push_str(&run_xml(&text_content(child), "")),
                    "InlineElement" => runs.push_str(&run_with_format(
                        &format_type_of(child),
                        &value_str(child, "content").unwrap_or_default(),
                    )),
                    "FootnoteReference" => {
                        if let Some(id) = value_str(child, "id") {
                            runs.push_str(&footnote_reference_run(&id));
                        }
                    }
                    _ => {}
                }
            }
            runs
        }
    }
}

/// `FromCoreModel#add_paragraph_to_builder` runs (`build_inline_text`).
fn paragraph_runs(block: &Value) -> String {
    match renderable_content(block) {
        RenderContent::Children(children)
            if children.iter().any(|child| value_type(child) != "TextContent") =>
        {
            let mut runs = String::new();
            for child in children {
                match value_type(child) {
                    "TextContent" => runs.push_str(&run_xml(&text_content(child), "")),
                    "InlineElement" => runs.push_str(&run_with_format(
                        &format_type_of(child),
                        &value_str(child, "content").unwrap_or_default(),
                    )),
                    "FootnoteReference" => {
                        if let Some(id) = value_str(child, "id") {
                            runs.push_str(&footnote_reference_run(&id));
                        }
                    }
                    _ => {}
                }
            }
            runs
        }
        RenderContent::Children(children) => {
            let text: String = children.iter().map(text_content).collect();
            if text.is_empty() {
                String::new()
            } else {
                run_xml(&text, "")
            }
        }
        RenderContent::Text(text) => {
            if text.is_empty() {
                String::new()
            } else {
                run_xml(&text, "")
            }
        }
    }
}

fn heading_xml(title: &str, level: i64) -> String {
    format!(
        "<w:p><w:pPr><w:pStyle w:val=\"Heading{level}\"/></w:pPr>{}</w:p>",
        run_xml(title, "")
    )
}

fn list_items_xml(items: &[Value], num_id: i64, ilvl: i64) -> String {
    let mut out = String::new();
    for item in items {
        let runs = content_runs(renderable_content(item));
        out.push_str(&format!(
            "<w:p><w:pPr><w:numPr><w:ilvl w:val=\"{ilvl}\"/><w:numId w:val=\"{num_id}\"/></w:numPr></w:pPr>{runs}</w:p>"
        ));
    }
    out
}

fn has_nested_cell_blocks(cell: &Value) -> bool {
    value_array(cell, "children").iter().any(|child| {
        let ty = value_type(child);
        is_block_type(ty) || matches!(ty, "ListBlock" | "Table" | "Image" | "SectionElement" | "DocumentElement")
    })
}

struct Serializer {
    lists: bool,
    footnotes: Vec<(String, String)>,
}

impl Serializer {
    fn document_children(&mut self, children: &[Value]) -> String {
        let mut out = String::new();
        for child in children {
            match value_type(child) {
                "Footnote" => {
                    if let Some(id) = value_str(child, "id") {
                        let content = value_str(child, "content").unwrap_or_default();
                        self.footnotes.push((id, content));
                    }
                }
                "SectionElement" | "DocumentElement" => {
                    if let Some(title) = value_str(child, "title") {
                        let level = child
                            .get("level")
                            .and_then(Value::as_i64)
                            .unwrap_or(1);
                        out.push_str(&heading_xml(&title, level));
                    }
                    out.push_str(&self.document_children(value_array(child, "children")));
                }
                "AnnotationBlock" => {
                    let annotation_type = value_str(child, "annotation_type").unwrap_or_default();
                    let flat = crate::wire::core_flat_text(child);
                    let text = format!("{annotation_type}: {flat}");
                    out.push_str(&format!(
                        "<w:p>{}</w:p>",
                        run_xml(&text, "<w:rPr><w:b/></w:rPr>")
                    ));
                }
                ty if is_block_type(ty) => {
                    if value_str(child, "block_semantic_type").as_deref() == Some("page_break") {
                        out.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>");
                    } else {
                        out.push_str(&paragraph_xml(&paragraph_runs(child)));
                    }
                }
                "ListBlock" => {
                    self.lists = true;
                    let ordered = value_str(child, "marker_type").as_deref() == Some("ordered");
                    let num_id = if ordered { 2 } else { 1 };
                    out.push_str(&list_items_xml(value_array(child, "items"), num_id, 0));
                }
                "Table" => out.push_str(&self.table_xml(child)),
                "Image" => {
                    let text = image_placeholder(child);
                    out.push_str(&paragraph_xml(&run_xml(&text, "")));
                }
                _ => {}
            }
        }
        out
    }

    fn table_xml(&mut self, table: &Value) -> String {
        let mut out = String::from("<w:tbl>");
        for row in value_array(table, "rows") {
            out.push_str("<w:tr>");
            if row.get("header").and_then(Value::as_bool) == Some(true) {
                out.push_str("<w:trPr><w:tblHeader w:val=\"1\"/></w:trPr>");
            }
            for cell in value_array(row, "cells") {
                out.push_str("<w:tc>");
                if has_nested_cell_blocks(cell) {
                    out.push_str(&self.cell_blocks_xml(value_array(cell, "children")));
                } else {
                    let text = crate::wire::core_flat_text(cell);
                    if !text.is_empty() {
                        out.push_str(&format!(
                            "<w:p>{}</w:p>",
                            run_xml(&text, "")
                        ));
                    } else {
                        out.push_str("<w:p/>");
                    }
                }
                out.push_str("</w:tc>");
            }
            out.push_str("</w:tr>");
        }
        out.push_str("</w:tbl>");
        out
    }

    fn cell_blocks_xml(&mut self, children: &[Value]) -> String {
        let mut out = String::new();
        for child in children {
            match value_type(child) {
                "ListBlock" => {
                    self.lists = true;
                    let marker_level = child
                        .get("marker_level")
                        .and_then(Value::as_i64)
                        .unwrap_or(1);
                    let ilvl = (marker_level - 1).max(0);
                    out.push_str(&list_items_xml(value_array(child, "items"), 1, ilvl));
                }
                "Table" => out.push_str(&self.table_xml(child)),
                "Image" => {
                    let text = image_placeholder(child);
                    out.push_str(&paragraph_xml(&run_xml(&text, "")));
                }
                "SectionElement" | "DocumentElement" => {
                    if let Some(title) = value_str(child, "title") {
                        let level = child
                            .get("level")
                            .and_then(Value::as_i64)
                            .unwrap_or(1);
                        out.push_str(&heading_xml(&title, level));
                    }
                    out.push_str(&self.cell_blocks_xml(value_array(child, "children")));
                }
                ty if is_block_type(ty) => {
                    if value_str(child, "block_semantic_type").as_deref() == Some("page_break") {
                        out.push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>");
                    } else {
                        out.push_str(&paragraph_xml(&paragraph_runs(child)));
                    }
                }
                _ => {}
            }
        }
        out
    }
}

fn image_placeholder(image: &Value) -> String {
    let alt = value_str(image, "alt");
    let src = value_str(image, "src");
    let inner = alt.or(src).unwrap_or_default();
    format!("[Image: {inner}]")
}

fn frontmatter_scalar(value: &Value) -> Option<String> {
    match value_type(value) {
        "FrontmatterValue" => {
            for key in [
                "string_value",
                "date_value",
                "datetime_value",
                "time_value",
                "symbol_value",
            ] {
                if let Some(text) = value_str(value, key) {
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
            for key in ["integer_value", "float_value", "boolean_value"] {
                if let Some(field) = value.get(key) {
                    if !field.is_null() {
                        return Some(match field {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        });
                    }
                }
            }
            let items = value_array(value, "items");
            if !items.is_empty() {
                let parts: Vec<String> = items
                    .iter()
                    .filter_map(frontmatter_scalar)
                    .filter(|text| !text.is_empty())
                    .collect();
                if !parts.is_empty() {
                    return Some(parts.join(", "));
                }
            }
            None
        }
        _ => value_str(value, "value").or_else(|| value.as_str().map(str::to_string)),
    }
}

fn frontmatter_core_properties(document: &Value) -> HashMap<String, String> {
    let mut props = HashMap::new();
    let Some(block) = value_array(document, "children")
        .iter()
        .find(|child| value_type(child) == "FrontmatterBlock")
    else {
        return props;
    };
    let mut scalars: Vec<(String, String)> = Vec::new();
    for entry in value_array(block, "entries") {
        let Some(key) = value_str(entry, "key") else {
            continue;
        };
        let Some(value) = entry.get("value") else {
            continue;
        };
        if let Some(text) = frontmatter_scalar(value) {
            if !text.is_empty() {
                scalars.push((key, text));
            }
        }
    }
    let find = |keys: &[&str]| -> Option<String> {
        scalars
            .iter()
            .find(|(key, _)| keys.contains(&key.as_str()))
            .map(|(_, value)| value.clone())
    };
    if let Some(value) = find(&["tags", "categories"]) {
        props.insert("keywords".to_string(), value);
    }
    if let Some(value) = find(&["author"]) {
        props.insert("creator".to_string(), value);
    }
    if let Some(value) = find(&["subject"]) {
        props.insert("subject".to_string(), value);
    }
    if let Some(value) = find(&["description", "excerpt"]) {
        props.insert("description".to_string(), value);
    }
    if let Some(value) = find(&["date"]) {
        props.insert("created".to_string(), value);
    }
    props
}

/// Render a CHAM annotation layer carried on a CoreModel `DocumentElement`
/// as an appendix of paragraphs, grouped under their annotation section
/// names, so DOCX conversion does not silently drop annotations.
fn cham_annotation_appendix_xml(core: &Value) -> String {
    let annotations = value_array(core, "annotations");
    if annotations.is_empty() || value_type(core) != "DocumentElement" {
        return String::new();
    }
    let mut order: Vec<String> = Vec::new();
    for annotation in annotations {
        let name = value_str(annotation, "section_name")
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "注釋".to_string());
        if !order.contains(&name) {
            order.push(name);
        }
    }
    let mut out = String::new();
    for name in order {
        out.push_str(&heading_xml(&name, 2));
        for annotation in annotations {
            let section_name = value_str(annotation, "section_name")
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "注釋".to_string());
            if section_name != name {
                continue;
            }
            let kind = value_str(annotation, "kind").unwrap_or_default();
            let target = value_str(annotation, "target").unwrap_or_default();
            let mut params: Vec<String> = value_array(annotation, "params")
                .iter()
                .chain(value_array(annotation, "extra_params").iter())
                .filter_map(|param| {
                    let key = value_str(param, "key")?;
                    if key.is_empty() {
                        return None;
                    }
                    let value = value_str(param, "value").unwrap_or_default();
                    Some(format!("{key}: {value}"))
                })
                .collect();
            let mut meta: Vec<String> = Vec::new();
            for (key, label) in [
                ("contributor", "contributor"),
                ("role", "role"),
                ("dynasty", "dynasty"),
                ("era", "era"),
                ("era_code", "eraCode"),
                ("era_year", "era_year"),
                ("iso", "iso"),
                ("nature", "nature"),
            ] {
                if let Some(value) = value_str(annotation, key) {
                    if !value.is_empty() {
                        meta.push(format!("{label}: {value}"));
                    }
                }
            }
            let headword = value_str(annotation, "headword").unwrap_or_default();
            let value = value_str(annotation, "value")
                .unwrap_or_default()
                .replace('\n', " ")
                .trim()
                .to_string();
            let mut runs = String::new();
            if !kind.is_empty() {
                runs.push_str(&run_xml(&kind, "<w:rPr><w:b/></w:rPr>"));
            }
            if !target.is_empty() {
                runs.push_str(&run_xml(&format!(" ({target})"), ""));
            }
            if !params.is_empty() {
                params.sort();
                runs.push_str(&run_xml(&format!(" [{}]", params.join(", ")), ""));
            }
            if !headword.is_empty() {
                runs.push_str(&run_xml(&format!(" {headword}"), "<w:rPr><w:b/></w:rPr>"));
            }
            if !value.is_empty() {
                runs.push_str(&run_xml(&format!(": {value}"), ""));
            }
            if !meta.is_empty() {
                runs.push_str(&run_xml(&format!(" — {}", meta.join(", ")), ""));
            }
            out.push_str(&format!("<w:p>{runs}</w:p>"));
        }
    }
    out
}

fn serialize_document(core: &Value) -> Vec<u8> {
    let mut serializer = Serializer {
        lists: false,
        footnotes: Vec::new(),
    };
    let mut body = serializer.document_children(value_array(core, "children"));
    body.push_str(&cham_annotation_appendix_xml(core));

    // Core properties: document title first, then frontmatter fields.
    let mut core_props: Vec<(String, String)> = Vec::new();
    if let Some(title) = value_str(core, "title") {
        core_props.push(("title".to_string(), title));
    }
    let frontmatter = frontmatter_core_properties(core);
    for key in ["keywords", "creator", "subject", "description", "created"] {
        if let Some(value) = frontmatter.get(key) {
            core_props.push((key.to_string(), value.clone()));
        }
    }

    let document_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <w:document xmlns:w=\"{W_NS}\"><w:body>{body}</w:body></w:document>"
    );

    let styles_xml = {
        let mut styles = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
             <w:styles xmlns:w=\"{W_NS}\">\
             <w:style w:type=\"paragraph\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>"
        );
        for level in 1..=9 {
            styles.push_str(&format!(
                "<w:style w:type=\"paragraph\" w:styleId=\"Heading{level}\">\
                 <w:name w:val=\"Heading {level}\"/><w:basedOn w:val=\"Normal\"/>\
                 <w:pPr><w:outlineLvl w:val=\"{}\"/></w:pPr></w:style>",
                level - 1
            ));
        }
        styles.push_str("</w:styles>");
        styles
    };

    let mut entries: Vec<(&str, Vec<u8>)> = Vec::new();
    let mut content_types = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
         <Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>",
    );
    let mut package_rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>",
    );
    let mut document_rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
    );
    let mut next_rel = 2;

    if !core_props.is_empty() {
        let mut parts = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
             <cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
             xmlns:dc=\"http://purl.org/dc/elements/1.1/\">",
        );
        for (key, value) in &core_props {
            let tag = match key.as_str() {
                "title" => "dc:title",
                "creator" => "dc:creator",
                "subject" => "dc:subject",
                "description" => "dc:description",
                "keywords" => "cp:keywords",
                "created" => "dc:date",
                _ => continue,
            };
            parts.push_str(&format!("<{tag}>{}</{tag}>", xml_escape_text(value)));
        }
        parts.push_str("</cp:coreProperties>");
        entries.push(("docProps/core.xml", parts.into_bytes()));
        content_types.push_str(
            "<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>",
        );
        package_rels.push_str(&format!(
            "<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>"
        ));
    }
    if serializer.lists {
        let numbering = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
             <w:numbering xmlns:w=\"{W_NS}\">\
             <w:abstractNum w:abstractNumId=\"0\"><w:lvl w:ilvl=\"0\"><w:start w:val=\"1\"/>\
             <w:numFmt w:val=\"bullet\"/><w:lvlText w:val=\"\u{2022}\"/></w:lvl></w:abstractNum>\
             <w:abstractNum w:abstractNumId=\"1\"><w:lvl w:ilvl=\"0\"><w:start w:val=\"1\"/>\
             <w:numFmt w:val=\"decimal\"/><w:lvlText w:val=\"%1.\"/></w:lvl></w:abstractNum>\
             <w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>\
             <w:num w:numId=\"2\"><w:abstractNumId w:val=\"1\"/></w:num></w:numbering>"
        );
        entries.push(("word/numbering.xml", numbering.into_bytes()));
        content_types.push_str(
            "<Override PartName=\"/word/numbering.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml\"/>",
        );
        document_rels.push_str(&format!(
            "<Relationship Id=\"rId{next_rel}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering\" Target=\"numbering.xml\"/>"
        ));
        next_rel += 1;
    }
    if !serializer.footnotes.is_empty() {
        let mut footnotes = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
             <w:footnotes xmlns:w=\"{W_NS}\">"
        );
        for (id, content) in &serializer.footnotes {
            footnotes.push_str(&format!(
                "<w:footnote w:id=\"{}\"><w:p>{}</w:p></w:footnote>",
                xml_escape_attr(id),
                run_xml(content, "")
            ));
        }
        footnotes.push_str("</w:footnotes>");
        entries.push(("word/footnotes.xml", footnotes.into_bytes()));
        content_types.push_str(
            "<Override PartName=\"/word/footnotes.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml\"/>",
        );
        document_rels.push_str(&format!(
            "<Relationship Id=\"rId{next_rel}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes\" Target=\"footnotes.xml\"/>"
        ));
    }
    content_types.push_str("</Types>");
    package_rels.push_str("</Relationships>");
    document_rels.push_str("</Relationships>");

    entries.push(("[Content_Types].xml", content_types.into_bytes()));
    entries.push(("_rels/.rels", package_rels.into_bytes()));
    entries.push(("word/document.xml", document_xml.into_bytes()));
    entries.push(("word/styles.xml", styles_xml.into_bytes()));
    entries.push(("word/_rels/document.xml.rels", document_rels.into_bytes()));
    entries.sort_by(|a, b| a.0.cmp(b.0));

    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(name, data)| (*name, data.as_slice()))
        .collect();
    write_zip(&refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_plain_text_flattens_image_and_footnote_by_display_text() {
        let children = vec![
            core("TextContent", vec![("text", str_value("Body with note "))]),
            core("FootnoteReference", vec![("id", str_value("1"))]),
            core("TextContent", vec![("text", str_value(" end."))]),
            core("Image", vec![("alt", str_value("Diagram"))]),
        ];

        assert_eq!(
            extract_plain_text(&children),
            "Body with note [^1] end.Diagram"
        );
    }

    #[test]
    fn extract_plain_text_image_without_alt_contributes_nothing() {
        assert_eq!(extract_plain_text(&[core("Image", vec![])]), "");
    }
}

#[cfg(test)]
mod cham_annotation_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_cham_annotation_appendix_into_docx_body() {
        let core = json!({
            "type": "DocumentElement",
            "title": "測試",
            "children": [{
                "type": "ParagraphBlock",
                "content": "第一段。",
                "children": [{"type": "TextContent", "text": "第一段。"}]
            }],
            "annotations": [
                {
                    "type": "AnnotationSpan",
                    "section_name": "注釋",
                    "target": "@range:block:0-block:0",
                    "kind": "meaning",
                    "headword": "全篇",
                    "value": "整體說明",
                    "params": [{"type": "AnnotationParam", "key": "lang", "value": "cmn"}],
                    "contributor": "A001"
                }
            ]
        });
        let xml = cham_annotation_appendix_xml(&core);
        assert!(xml.contains("注釋"), "{xml}");
        assert!(xml.contains("meaning"), "{xml}");
        assert!(xml.contains("@range:block:0-block:0"), "{xml}");
        assert!(xml.contains("全篇"), "{xml}");
        assert!(xml.contains("整體說明"), "{xml}");
        assert!(xml.contains("lang: cmn"), "{xml}");
        assert!(xml.contains("contributor: A001"), "{xml}");

        let docx = serialize_document(&core);
        assert!(docx.starts_with(b"PK"));
    }
}
