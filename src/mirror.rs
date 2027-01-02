//! CoreModel → Mirror (ProseMirror-compatible JSON) serialization — the
//! Rust port of Ruby's `Ceradoc::Mirror::CoreModelToMirror` (#31).
//!
//! The input is CoreModel hub wire JSON (the shape `Engine::parse_to_core`
//! produces); the output is the Mirror node wire JSON
//! (`Ceradoc::Mirror.transform(core).to_json`). The port follows the Ruby
//! handler registry (`ceradoc/lib/ceradoc/mirror/handlers/*`) and the node
//! mappings (`node.rb`, `mark.rb`) literally: empty strings, nil values and
//! empty collections are omitted on the wire, exactly as the lutaml
//! mappings emit them.
//!
//! Mirror is a serializer-side projection: there is no Mirror parse lane.
//! The reverse builder (`Ceradoc::Mirror::MirrorToCoreModel`) is not ported
//! here.

use serde_json::{Map, Value};

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn type_of(v: &Value) -> &str {
    get(v, "type").and_then(Value::as_str).unwrap_or("")
}

fn raw_str(v: &Value, key: &str) -> String {
    match get(v, key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// A non-empty string attribute, or None (lutaml omits nil and '' values).
fn str_opt(v: &Value, key: &str) -> Option<String> {
    let text = raw_str(v, key);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn bool_of(v: &Value, key: &str) -> bool {
    matches!(get(v, key), Some(Value::Bool(true)))
}

fn int_of(v: &Value, key: &str) -> Option<i64> {
    match get(v, key) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    }
}

fn is_structural(type_name: &str) -> bool {
    matches!(
        type_name,
        "DocumentElement" | "SectionElement" | "PreambleElement" | "HeaderElement"
    )
}

fn is_block(type_name: &str) -> bool {
    type_name.ends_with("Block")
}

/// The CoreModel inline element classes (`Ceradoc::CoreModel::InlineElement`
/// and its subclasses).
fn is_inline(type_name: &str) -> bool {
    matches!(
        type_name,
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

/// Classes that include `HasChildren` (structural elements, mixed-content
/// blocks, list items, table cells, terms, inline elements and tables).
fn has_children(type_name: &str) -> bool {
    type_name.ends_with("Element")
        || type_name.ends_with("Block")
        || matches!(type_name, "ListItem" | "TableCell" | "Term" | "Table")
}

// ---------------------------------------------------------------------------
// Node construction (the lutaml wire shape)
// ---------------------------------------------------------------------------

/// A node's `attrs` object: only explicitly-set, non-empty values ride the
/// wire (lutaml omits nil and empty strings; empty attrs objects are
/// omitted entirely).
#[derive(Default)]
struct Attrs(Map<String, Value>);

impl Attrs {
    fn new() -> Self {
        Self::default()
    }

    fn str(&mut self, key: &str, value: Option<String>) {
        if let Some(text) = value {
            if !text.is_empty() {
                self.0.insert(key.to_string(), Value::String(text));
            }
        }
    }

    fn int(&mut self, key: &str, value: Option<i64>) {
        if let Some(number) = value {
            self.0.insert(key.to_string(), Value::Number(number.into()));
        }
    }

    fn boolean(&mut self, key: &str, value: Option<bool>) {
        if let Some(flag) = value {
            self.0.insert(key.to_string(), Value::Bool(flag));
        }
    }

    fn raw(&mut self, key: &str, value: Option<Value>) {
        if let Some(value) = value {
            if !value.is_null() {
                self.0.insert(key.to_string(), value);
            }
        }
    }

    fn into_value(self) -> Option<Value> {
        if self.0.is_empty() {
            None
        } else {
            Some(Value::Object(self.0))
        }
    }
}

fn node(
    type_name: &str,
    attrs: Attrs,
    content: Vec<Value>,
    marks: Vec<Value>,
) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String(type_name.to_string()));
    if let Some(attrs) = attrs.into_value() {
        map.insert("attrs".to_string(), attrs);
    }
    if !content.is_empty() {
        map.insert("content".to_string(), Value::Array(content));
    }
    if !marks.is_empty() {
        map.insert("marks".to_string(), Value::Array(marks));
    }
    Value::Object(map)
}

/// A text node: `{"type":"text","text":...}` (the text key is omitted when
/// empty, as lutaml does for an empty string attribute).
fn text_node(text: &str) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String("text".to_string()));
    if !text.is_empty() {
        map.insert("text".to_string(), Value::String(text.to_string()));
    }
    Value::Object(map)
}

fn text_node_marks(text: &str, marks: Vec<Value>) -> Value {
    let mut value = text_node(text);
    if !marks.is_empty() {
        if let Some(map) = value.as_object_mut() {
            map.insert("marks".to_string(), Value::Array(marks));
        }
    }
    value
}

fn simple_mark(type_name: &str) -> Option<Value> {
    let pm = match type_name {
        "BoldElement" | "TermElement" => "strong",
        "ItalicElement" => "emphasis",
        "MonospaceElement" => "code",
        "UnderlineElement" => "underline",
        "StrikethroughElement" => "strike",
        "SubscriptElement" => "subscript",
        "SuperscriptElement" => "superscript",
        "HighlightElement" => "highlight",
        _ => return None,
    };
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String(pm.to_string()));
    Some(Value::Object(map))
}

fn mark_with_attrs(type_name: &str, attrs: Attrs) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String(type_name.to_string()));
    if let Some(attrs) = attrs.into_value() {
        map.insert("attrs".to_string(), attrs);
    }
    Value::Object(map)
}

// ---------------------------------------------------------------------------
// CoreModelToMirror context
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Ctx {
    footnote_counter: i64,
    footnotes: Vec<FootnoteData>,
}

struct FootnoteData {
    id: String,
    ref_id: String,
    number: i64,
    content: Vec<Value>,
}

impl Ctx {
    fn extract_content(&mut self, element: &Value) -> Vec<Value> {
        let children = element_children(element);
        if !children.is_empty() {
            let mut content = Vec::new();
            for child in children {
                content.extend(self.handle_element(child));
            }
            return content;
        }
        if element_has_text_content(element) {
            return self.process_inline_content(element);
        }
        Vec::new()
    }

    fn process_inline_content(&mut self, element: &Value) -> Vec<Value> {
        let children = inline_children_for(element);
        let mut out = Vec::new();
        for child in children {
            out.extend(self.process_child(&child));
        }
        out
    }

    fn handle_element(&mut self, element: &Value) -> Vec<Value> {
        let type_name = type_of(element);
        match type_name {
            "SectionElement" => self.section(element),
            "PreambleElement" => {
                let content = self.extract_content(element);
                vec![node("preface", Attrs::new(), content, vec![])]
            }
            "HeaderElement" => {
                let content = self.extract_content(element);
                let mut attrs = Attrs::new();
                attrs.str("id", str_opt(element, "id"));
                attrs.str("title", str_opt(element, "title"));
                attrs.int("level", Some(heading_level(element)));
                vec![node("floating_title", attrs, content, vec![])]
            }
            "ParagraphBlock" => {
                let content = self.process_inline_content(element);
                if content.is_empty() {
                    vec![]
                } else {
                    vec![node("paragraph", Attrs::new(), content, vec![])]
                }
            }
            "SourceBlock" => self.code_block(element, "sourcecode", false),
            "ListingBlock" => self.code_block(element, "sourcecode", false),
            "LiteralBlock" => self.code_block(element, "literal", false),
            "PassBlock" => self.code_block(element, "pass", true),
            "StemBlock" => self.code_block(element, "stem", false),
            "QuoteBlock" => {
                let content = self.extract_content(element);
                if content.is_empty() {
                    return vec![];
                }
                let mut attrs = Attrs::new();
                attrs.str("attribution", str_opt(element, "attribution"));
                vec![node("quote", attrs, content, vec![])]
            }
            "ExampleBlock" => self.titled_block(element, "example"),
            "TypedBlock" => self.typed_block(element),
            "SidebarBlock" => self.titled_block(element, "sidebar"),
            "AbstractBlock" => self.titled_block(element, "abstract_block"),
            "PartintroBlock" => self.titled_block(element, "partintro_block"),
            "OpenBlock" => {
                let content = self.extract_content(element);
                if content.is_empty() {
                    vec![]
                } else {
                    vec![node("open_block", Attrs::new(), content, vec![])]
                }
            }
            "VerseBlock" => {
                let text = if str_opt(element, "content").is_some() {
                    block_flat_text(element)
                } else {
                    String::new()
                };
                let mut attrs = Attrs::new();
                attrs.str("attribution", str_opt(element, "attribution"));
                vec![node(
                    "verse",
                    attrs,
                    vec![text_node(&text)],
                    vec![],
                )]
            }
            "CommentBlock" | "CommentLine" => {
                let text = if type_name == "CommentLine" {
                    str_opt(element, "text").unwrap_or_default()
                } else {
                    raw_str(element, "content")
                };
                let mut attrs = Attrs::new();
                attrs.str("text", Some(text).filter(|t| !t.is_empty()));
                attrs.boolean("block", Some(type_name != "CommentLine"));
                vec![node("comment", attrs, vec![], vec![])]
            }
            "HorizontalRuleBlock" => {
                vec![node("horizontal_rule", Attrs::new(), vec![], vec![])]
            }
            "ReviewerBlock" => vec![],
            "AnnotationBlock" => {
                let content = self.extract_content(element);
                if content.is_empty() {
                    return vec![];
                }
                let mut attrs = Attrs::new();
                // The wire attr is `type` (the @metanorma/mirror JS contract);
                // the CoreModel attribute is `annotation_type`.
                attrs.str("type", str_opt(element, "annotation_type"));
                attrs.str("title", str_opt(element, "title"));
                attrs.str("label", str_opt(element, "annotation_label"));
                attrs.str("id", str_opt(element, "id"));
                attrs.str(
                    "document_profile",
                    str_opt(element, "document_profile"),
                );
                vec![node("admonition", attrs, content, vec![])]
            }
            "ListBlock" => self.list(element),
            "DefinitionList" => self.definition_list(element),
            "Table" => self.table(element),
            "Image" => vec![self.image(element)],
            "TextContent" => {
                let text = raw_str(element, "text");
                if text.is_empty() {
                    vec![]
                } else {
                    vec![text_node(&text)]
                }
            }
            "Footnote" => vec![self.register_footnote(element)],
            "FootnoteReference" => vec![self.resolve_footnote_reference(element)],
            _ if is_inline(type_name) => self.dispatch_inline(element),
            "Bibliography" => self.bibliography(element),
            "Toc" => self.toc(element),
            _ => self.generic_dispatch(element, type_name),
        }
    }

    fn generic_dispatch(&mut self, element: &Value, type_name: &str) -> Vec<Value> {
        // The Ruby registry falls through to the generic Block handler for
        // any block subclass not registered by name.
        if is_block(type_name) {
            return self.generic_block(element);
        }
        vec![]
    }

    fn section(&mut self, element: &Value) -> Vec<Value> {
        let content = self.extract_content(element);
        let mut attrs = Attrs::new();
        attrs.str("id", str_opt(element, "id"));
        attrs.str("title", str_opt(element, "title"));
        attrs.int("level", Some(heading_level(element)));
        attrs.str(
            "document_profile",
            str_opt(element, "document_profile"),
        );
        vec![node("section", attrs, content, vec![])]
    }

    fn titled_block(&mut self, element: &Value, type_name: &str) -> Vec<Value> {
        let content = self.extract_content(element);
        if content.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("title", str_opt(element, "title"));
        attrs.str("id", str_opt(element, "id"));
        if type_name == "example" {
            attrs.str(
                "document_profile",
                str_opt(element, "document_profile"),
            );
        }
        vec![node(type_name, attrs, content, vec![])]
    }

    fn typed_block(&mut self, element: &Value) -> Vec<Value> {
        let mut groups: Vec<Vec<String>> = Vec::new();
        let mut current: Vec<String> = Vec::new();
        for item in array(element, "body") {
            if type_of(item) != "TypedLine" {
                continue;
            }
            let text = raw_str(item, "text");
            if text.trim().is_empty() {
                if !current.is_empty() {
                    groups.push(std::mem::take(&mut current));
                }
            } else {
                current.push(text);
            }
        }
        if !current.is_empty() {
            groups.push(current);
        }
        let content: Vec<Value> = groups
            .into_iter()
            .map(|lines| {
                let text = lines.join("\n");
                node("paragraph", Attrs::new(), vec![text_node(&text)], vec![])
            })
            .collect();
        let mut attrs = Attrs::new();
        attrs.str("semantic_type", str_opt(element, "type_name"));
        attrs.str("title", str_opt(element, "title"));
        attrs.str("id", str_opt(element, "id"));
        attrs.str(
            "document_profile",
            str_opt(element, "document_profile"),
        );
        vec![node("generic_block", attrs, content, vec![])]
    }

    fn code_block(&mut self, element: &Value, type_name: &str, passthrough: bool) -> Vec<Value> {
        let text = code_block_text(element);
        let mut attrs = Attrs::new();
        attrs.str("title", str_opt(element, "title"));
        attrs.str("language", str_opt(element, "language"));
        attrs.boolean("passthrough", if passthrough { Some(true) } else { None });
        vec![node(
            type_name,
            attrs,
            vec![text_node(&text)],
            vec![],
        )]
    }

    fn generic_block(&mut self, element: &Value) -> Vec<Value> {
        let content = self.extract_content(element);
        if content.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("semantic_type", str_opt(element, "block_semantic_type"));
        attrs.str("title", str_opt(element, "title"));
        attrs.str("id", str_opt(element, "id"));
        attrs.str(
            "document_profile",
            str_opt(element, "document_profile"),
        );
        vec![node("generic_block", attrs, content, vec![])]
    }

    // ---- lists ----

    fn list(&mut self, element: &Value) -> Vec<Value> {
        let mut items = Vec::new();
        for item in array(element, "items") {
            if let Some(node) = self.list_item(item) {
                items.push(node);
            }
        }
        if items.is_empty() {
            return vec![];
        }
        let ordered = raw_str(element, "marker_type") == "ordered";
        let type_name = if ordered {
            "ordered_list"
        } else {
            "bullet_list"
        };
        let mut attrs = Attrs::new();
        attrs.str("id", str_opt(element, "id"));
        if type_of(element) == "ListBlock" {
            attrs.int("start", int_of(element, "start"));
        }
        vec![node(type_name, attrs, items, vec![])]
    }

    fn list_item(&mut self, item: &Value) -> Option<Value> {
        let mut content = self.list_item_content(item);
        if content.is_empty() {
            return None;
        }
        if let Some(nested) = get(item, "nested_list") {
            if nested.is_object() {
                content.extend(self.list(nested));
            }
        }
        let mut attrs = Attrs::new();
        attrs.str("id", str_opt(item, "id"));
        attrs.str("marker", str_opt(item, "marker"));
        Some(node("list_item", attrs, content, vec![]))
    }

    fn list_item_content(&mut self, item: &Value) -> Vec<Value> {
        let mut content = Vec::new();
        let children = array(item, "children");
        if !children.is_empty() {
            for child in children {
                content.extend(self.list_item_child(child));
            }
        } else if let Some(text) = str_opt(item, "content") {
            content.push(text_node(&text));
        }
        content
    }

    fn list_item_child(&mut self, child: &Value) -> Vec<Value> {
        let type_name = type_of(child);
        match type_name {
            "TextContent" => {
                let text = raw_str(child, "text");
                if text.is_empty() {
                    vec![]
                } else {
                    vec![text_node(&text)]
                }
            }
            _ if is_inline(type_name) => self.dispatch_inline(child),
            _ if is_block(type_name) || is_structural(type_name) => self.handle_element(child),
            _ => vec![],
        }
    }

    // ---- definition lists ----

    fn definition_list(&mut self, element: &Value) -> Vec<Value> {
        let mut entries = Vec::new();
        for item in array(element, "items") {
            entries.extend(self.definition_entry(item));
        }
        if entries.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("id", str_opt(element, "id"));
        vec![node("dl", attrs, entries, vec![])]
    }

    fn definition_entry(&mut self, item: &Value) -> Vec<Value> {
        let mut term_nodes = self.build_terms(item);
        let desc_node = self.build_description(item);
        if term_nodes.is_empty() && desc_node.is_none() {
            return vec![];
        }
        if let Some(desc) = desc_node {
            term_nodes.push(desc);
        }
        term_nodes
    }

    fn build_terms(&mut self, item: &Value) -> Vec<Value> {
        let terms = definition_terms(item);
        terms
            .into_iter()
            .map(|term| node("dt", Attrs::new(), vec![text_node(&term)], vec![]))
            .collect()
    }

    fn build_description(&mut self, item: &Value) -> Option<Value> {
        let mut all = self.description_nodes(item);
        for block in array(item, "attached_children") {
            all.extend(self.handle_element(block));
        }
        if let Some(nested) = get(item, "nested") {
            if nested.is_object() && !array(nested, "items").is_empty() {
                all.extend(self.definition_list(nested));
            }
        }
        if all.is_empty() {
            None
        } else {
            Some(node("dd", Attrs::new(), all, vec![]))
        }
    }

    fn description_nodes(&mut self, item: &Value) -> Vec<Value> {
        array(item, "definitions")
            .iter()
            .map(|definition| text_node(&raw_value_string(definition)))
            .collect()
    }

    // ---- tables ----

    fn table(&mut self, element: &Value) -> Vec<Value> {
        let rows = array(element, "rows");
        if rows.is_empty() {
            return vec![];
        }
        let head: Vec<&Value> = rows
            .iter()
            .filter(|row| type_of(row) == "TableRow" && bool_of(row, "header"))
            .collect();
        let body: Vec<&Value> = rows
            .iter()
            .filter(|row| !(type_of(row) == "TableRow" && bool_of(row, "header")))
            .collect();
        let mut content = Vec::new();
        if !head.is_empty() {
            let cells: Vec<Value> = head.iter().map(|row| self.table_row(row)).collect();
            content.push(node("table_head", Attrs::new(), cells, vec![]));
        }
        if !body.is_empty() {
            let cells: Vec<Value> = body.iter().map(|row| self.table_row(row)).collect();
            content.push(node("table_body", Attrs::new(), cells, vec![]));
        }
        if content.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("id", str_opt(element, "id"));
        attrs.str("title", str_opt(element, "title"));
        attrs.str("width", str_opt(element, "width"));
        vec![node("table", attrs, content, vec![])]
    }

    fn table_row(&mut self, row: &Value) -> Value {
        let mut cells = Vec::new();
        for cell in array(row, "cells") {
            cells.push(self.table_cell(cell));
        }
        let mut attrs = Attrs::new();
        attrs.boolean(
            "header",
            if bool_of(row, "header") {
                Some(true)
            } else {
                None
            },
        );
        node("table_row", attrs, cells, vec![])
    }

    fn table_cell(&mut self, cell: &Value) -> Value {
        let content = self.table_cell_content(cell);
        let mut attrs = Attrs::new();
        attrs.int("colspan", int_of(cell, "colspan"));
        attrs.int("rowspan", int_of(cell, "rowspan"));
        attrs.str("alignment", str_opt(cell, "alignment"));
        attrs.boolean(
            "header",
            if bool_of(cell, "header") {
                Some(true)
            } else {
                None
            },
        );
        node("table_cell", attrs, content, vec![])
    }

    fn table_cell_content(&mut self, cell: &Value) -> Vec<Value> {
        let children = array(cell, "children");
        if !children.is_empty() {
            let mut out = Vec::new();
            for child in children {
                out.extend(self.process_child(child));
            }
            return out;
        }
        match str_opt(cell, "content") {
            Some(text) => vec![text_node(&text)],
            None => vec![],
        }
    }

    // ---- inline ----

    fn process_child(&mut self, child: &Value) -> Vec<Value> {
        let type_name = type_of(child);
        match type_name {
            "TextContent" => {
                let text = raw_str(child, "text");
                if text.is_empty() {
                    vec![]
                } else {
                    vec![text_node(&text)]
                }
            }
            "FootnoteReference" => vec![self.resolve_footnote_reference(child)],
            "Image" => vec![self.image(child)],
            _ if is_inline(type_name) => self.dispatch_inline(child),
            _ if is_block(type_name) || is_structural(type_name) => self.handle_element(child),
            _ => vec![],
        }
    }

    fn dispatch_inline(&mut self, element: &Value) -> Vec<Value> {
        let type_name = type_of(element);
        if let Some(mark) = simple_mark(type_name) {
            return self.build_simple_mark(element, mark);
        }
        match type_name {
            "LinkElement" => self.build_link_mark(element),
            "CrossReferenceElement" => self.build_xref_mark(element),
            "StemElement" => self.build_stem_mark(element),
            "SpanElement" => self.build_span_mark(element),
            "FootnoteElement" => vec![self.register_footnote_inline(element)],
            "HardLineBreakElement" => {
                vec![node("hard_break", Attrs::new(), vec![], vec![])]
            }
            "LineBreakElement" => vec![node("soft_break", Attrs::new(), vec![], vec![])],
            "TextElement" => {
                let text = extract_inline_text(element);
                if text.is_empty() {
                    vec![]
                } else {
                    vec![text_node(&text)]
                }
            }
            "RawInlineElement" => {
                let text = raw_str(element, "content");
                if text.is_empty() {
                    return vec![];
                }
                let mut map = Map::new();
                map.insert("type".to_string(), Value::String("raw_inline".to_string()));
                map.insert("text".to_string(), Value::String(text));
                vec![Value::Object(map)]
            }
            "InlineElement" => {
                let text = raw_str(element, "content");
                if text.is_empty() {
                    vec![]
                } else {
                    vec![text_node(&text)]
                }
            }
            _ => vec![],
        }
    }

    fn build_simple_mark(&mut self, element: &Value, mark: Value) -> Vec<Value> {
        let children = array(element, "children");
        if children.is_empty() {
            let text = extract_inline_text(element);
            if text.is_empty() {
                return vec![];
            }
            return vec![text_node_marks(&text, vec![mark])];
        }
        self.flatten_marked_children(children, vec![mark])
    }

    fn flatten_marked_children(
        &mut self,
        children: &[Value],
        active_marks: Vec<Value>,
    ) -> Vec<Value> {
        let mut result = Vec::new();
        for child in children {
            let type_name = type_of(child);
            match type_name {
                "TextContent" => {
                    let text = raw_str(child, "text");
                    if text.is_empty() {
                        continue;
                    }
                    result.push(text_node_marks(&text, active_marks.clone()));
                }
                _ if is_inline(type_name) => {
                    if let Some(mark) = simple_mark(type_name) {
                        let grand = array(child, "children");
                        if !grand.is_empty() {
                            let mut combined = active_marks.clone();
                            combined.push(mark);
                            result.extend(self.flatten_marked_children(grand, combined));
                        } else {
                            let text = extract_inline_text(child);
                            if text.is_empty() {
                                continue;
                            }
                            let mut combined = active_marks.clone();
                            combined.push(mark);
                            result.push(text_node_marks(&text, combined));
                        }
                    } else {
                        result.extend(self.dispatch_inline(child));
                    }
                }
                _ => {}
            }
        }
        result
    }

    fn build_link_mark(&mut self, element: &Value) -> Vec<Value> {
        let mut text = extract_inline_text(element);
        if text.is_empty() {
            if let Some(target) = str_opt(element, "target") {
                text = target;
            }
        }
        if text.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("href", str_opt(element, "target"));
        let mark = mark_with_attrs("link", attrs);
        vec![text_node_marks(&text, vec![mark])]
    }

    fn build_xref_mark(&mut self, element: &Value) -> Vec<Value> {
        let text = extract_inline_text(element);
        let target = str_opt(element, "target");
        let display = if text.is_empty() {
            target.clone().unwrap_or_default()
        } else {
            text.clone()
        };
        if display.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("target", target);
        attrs.str("resolved", if text.is_empty() { None } else { Some(text) });
        let mark = mark_with_attrs("xref", attrs);
        vec![text_node_marks(&display, vec![mark])]
    }

    fn build_stem_mark(&mut self, element: &Value) -> Vec<Value> {
        let text = extract_inline_text(element);
        if text.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("stem_type", str_opt(element, "stem_type"));
        let mark = mark_with_attrs("stem", attrs);
        vec![text_node_marks(&text, vec![mark])]
    }

    fn build_span_mark(&mut self, element: &Value) -> Vec<Value> {
        let text = extract_inline_text(element);
        if text.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("role", metadata_attr(element, "role"));
        let mark = mark_with_attrs("span", attrs);
        vec![text_node_marks(&text, vec![mark])]
    }

    // ---- media / references ----

    fn image(&mut self, element: &Value) -> Value {
        let mut attrs = Attrs::new();
        attrs.str("src", str_opt(element, "src"));
        attrs.str("alt", str_opt(element, "alt"));
        attrs.str("title", str_opt(element, "title"));
        attrs.str("caption", str_opt(element, "caption"));
        attrs.str("width", str_opt(element, "width"));
        attrs.str("height", str_opt(element, "height"));
        attrs.str("role", str_opt(element, "role"));
        attrs.str("link", str_opt(element, "link"));
        match get(element, "inline") {
            Some(Value::Bool(flag)) => attrs.boolean("inline", Some(*flag)),
            _ => {}
        }
        node("image", attrs, vec![], vec![])
    }

    fn bibliography(&mut self, element: &Value) -> Vec<Value> {
        let mut entries = Vec::new();
        for entry in array(element, "entries") {
            let text = bibliography_display_text(entry);
            if text.is_empty() {
                continue;
            }
            let mut attrs = Attrs::new();
            attrs.str("anchor_name", str_opt(entry, "anchor_name"));
            attrs.str("document_id", str_opt(entry, "document_id"));
            attrs.str("url", str_opt(entry, "url"));
            entries.push(node(
                "biblio_entry",
                attrs,
                vec![text_node(&text)],
                vec![],
            ));
        }
        if entries.is_empty() {
            return vec![];
        }
        let mut attrs = Attrs::new();
        attrs.str("id", str_opt(element, "id"));
        attrs.str("title", str_opt(element, "title"));
        attrs.int("level", int_of(element, "level"));
        vec![node("bibliography", attrs, entries, vec![])]
    }

    fn toc(&mut self, element: &Value) -> Vec<Value> {
        let mut entries = Vec::new();
        if type_of(element) == "Toc" {
            for entry in array(element, "entries") {
                if let Some(node) = self.toc_entry(entry) {
                    entries.push(node);
                }
            }
        }
        let mut attrs = Attrs::new();
        attrs.str("title", str_opt(element, "title"));
        vec![node("toc", attrs, entries, vec![])]
    }

    fn toc_entry(&mut self, entry: &Value) -> Option<Value> {
        let mut children = Vec::new();
        if type_of(entry) == "TocEntry" {
            for child in array(entry, "children") {
                if let Some(node) = self.toc_entry(child) {
                    children.push(node);
                }
            }
        }
        let content = if children.is_empty() {
            vec![text_node(&raw_str(entry, "title"))]
        } else {
            children
        };
        let mut attrs = Attrs::new();
        if type_of(entry) == "TocEntry" {
            attrs.str("id", str_opt(entry, "id"));
            attrs.str("title", str_opt(entry, "title"));
            attrs.int("level", int_of(entry, "level"));
        }
        Some(node("toc_entry", attrs, content, vec![]))
    }

    // ---- footnotes ----

    fn register_footnote(&mut self, element: &Value) -> Value {
        self.footnote_counter += 1;
        let num = self.footnote_counter;
        let id = str_opt(element, "id").unwrap_or_else(|| format!("fn-{num}"));
        let ref_id = format!("fn-ref-{num}");
        let content = match str_opt(element, "content") {
            Some(text) => vec![text_node(&text)],
            None => vec![],
        };
        self.footnotes.push(FootnoteData {
            id: id.clone(),
            ref_id: ref_id.clone(),
            number: num,
            content,
        });
        let mut attrs = Attrs::new();
        attrs.str("id", Some(id));
        attrs.str("ref_id", Some(ref_id));
        attrs.int("number", Some(num));
        node("footnote_marker", attrs, vec![], vec![])
    }

    fn register_footnote_inline(&mut self, element: &Value) -> Value {
        self.footnote_counter += 1;
        let num = self.footnote_counter;
        let id = metadata_attr(element, "id").unwrap_or_else(|| format!("fn-{num}"));
        let ref_id = format!("fn-ref-{num}");
        let content = match str_opt(element, "content") {
            Some(text) => vec![text_node(&text)],
            None => vec![],
        };
        self.footnotes.push(FootnoteData {
            id: id.clone(),
            ref_id: ref_id.clone(),
            number: num,
            content,
        });
        let mut attrs = Attrs::new();
        attrs.str("id", Some(id));
        attrs.str("ref_id", Some(ref_id));
        attrs.int("number", Some(num));
        node("footnote_marker", attrs, vec![], vec![])
    }

    fn resolve_footnote_reference(&mut self, element: &Value) -> Value {
        let target = str_opt(element, "id");
        if let Some(entry) = target
            .as_deref()
            .and_then(|id| self.footnotes.iter().find(|fn_data| fn_data.id == id))
        {
            let mut attrs = Attrs::new();
            attrs.str("id", Some(entry.id.clone()));
            attrs.str(
                "ref_id",
                Some(format!("fn-ref-{}-dup-{}", entry.number, self.footnote_counter)),
            );
            attrs.int("number", Some(entry.number));
            return node("footnote_marker", attrs, vec![], vec![]);
        }
        let label = match target {
            Some(id) => format!("[{id}]"),
            None => "[footnote]".to_string(),
        };
        text_node(&label)
    }

    fn flush_footnotes(&mut self) -> Option<Value> {
        if self.footnotes.is_empty() {
            return None;
        }
        let entries: Vec<Value> = self
            .footnotes
            .drain(..)
            .map(|fn_data| {
                let mut attrs = Attrs::new();
                attrs.str("id", Some(fn_data.id));
                attrs.str("ref_id", Some(fn_data.ref_id));
                attrs.int("number", Some(fn_data.number));
                node("footnote_entry", attrs, fn_data.content, vec![])
            })
            .collect();
        Some(node("footnotes", Attrs::new(), entries, vec![]))
    }
}

// ---------------------------------------------------------------------------
// Shared field helpers (mirroring the CoreModel methods the Ruby handlers call)
// ---------------------------------------------------------------------------

/// `StructuralElement#heading_level` — `level || 1` (0 is a real level).
fn heading_level(element: &Value) -> i64 {
    int_of(element, "level").unwrap_or(1)
}

fn element_has_text_content(element: &Value) -> bool {
    is_block(type_of(element)) && str_opt(element, "content").is_some()
}

fn element_children(element: &Value) -> Vec<&Value> {
    if has_children(type_of(element)) {
        let children = array(element, "children");
        if !children.is_empty() {
            return children.iter().collect();
        }
    }
    let accessor = match type_of(element) {
        "ListBlock" | "DefinitionList" => Some("items"),
        "Table" => Some("rows"),
        "Bibliography" => Some("entries"),
        _ => None,
    };
    match accessor {
        Some(key) => array(element, key).iter().collect(),
        None => Vec::new(),
    }
}

/// The inline-content children a handler walks: the element's children, or
/// its `content` string wrapped as one text run.
fn inline_children_for(element: &Value) -> Vec<Value> {
    let type_name = type_of(element);
    let is_container = is_inline(type_name)
        || is_block(type_name)
        || type_name == "TableCell"
        || is_structural(type_name);
    if is_container {
        let children = array(element, "children");
        if !children.is_empty() {
            return children.to_vec();
        }
    }
    if is_inline(type_name) || is_block(type_name) {
        if let Some(content) = str_opt(element, "content") {
            let mut synthetic = Map::new();
            synthetic.insert("type".to_string(), Value::String("TextContent".to_string()));
            synthetic.insert("text".to_string(), Value::String(content));
            return vec![Value::Object(synthetic)];
        }
    }
    Vec::new()
}

/// `Handlers::Inline.extract_inline_text`.
fn extract_inline_text(element: &Value) -> String {
    if let Some(content) = str_opt(element, "content") {
        return content;
    }
    let type_name = type_of(element);
    if is_inline(type_name) {
        let nested = array(element, "nested_elements");
        if !nested.is_empty() {
            return nested
                .iter()
                .map(extract_inline_text)
                .collect::<Vec<_>>()
                .join("");
        }
    }
    if is_inline(type_name) || is_block(type_name) {
        let children = array(element, "children");
        if !children.is_empty() {
            return children
                .iter()
                .map(|child| match type_of(child) {
                    "TextContent" => raw_str(child, "text"),
                    _ if is_inline(type_of(child)) => extract_inline_text(child),
                    _ => String::new(),
                })
                .collect::<Vec<_>>()
                .join("");
        }
    }
    String::new()
}

/// `Handlers::CodeBlock.extract_text`: content, else lines joined.
fn code_block_text(element: &Value) -> String {
    if str_opt(element, "content").is_some() {
        return block_flat_text(element);
    }
    let lines = array(element, "lines");
    if !lines.is_empty() {
        return lines
            .iter()
            .map(|line| raw_value_string(line))
            .collect::<Vec<_>>()
            .join("\n");
    }
    String::new()
}

/// `ChildrenContent#flat_text` for a block: its content when children are
/// empty or all plain text (the common parse shape), else child text joined.
fn block_flat_text(element: &Value) -> String {
    let content = raw_str(element, "content");
    let children = array(element, "children");
    if children.is_empty() {
        return content;
    }
    let all_text = children
        .iter()
        .all(|child| type_of(child) == "TextContent");
    if all_text && !content.is_empty() {
        return content;
    }
    children
        .iter()
        .map(|child| match type_of(child) {
            "TextContent" => raw_str(child, "text"),
            _ if is_inline(type_of(child)) => extract_inline_text(child),
            _ => raw_str(child, "content"),
        })
        .collect::<Vec<_>>()
        .join("")
}

fn raw_value_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn definition_terms(item: &Value) -> Vec<String> {
    let terms: Vec<String> = array(item, "terms")
        .iter()
        .map(raw_value_string)
        .collect();
    if !terms.is_empty() {
        return terms;
    }
    if let Some(term) = str_opt(item, "term") {
        return vec![term];
    }
    Vec::new()
}

fn bibliography_display_text(entry: &Value) -> String {
    let label = str_opt(entry, "document_id")
        .or_else(|| str_opt(entry, "anchor_name"))
        .unwrap_or_default();
    let reference = str_opt(entry, "ref_text").unwrap_or_default();
    if label.is_empty() {
        reference
    } else {
        format!("{label}: {reference}")
    }
}

/// `element.attr(name)` — an element attribute by key from the CoreModel's
/// `element_attributes` collection (name/value pairs).
fn metadata_attr(element: &Value, name: &str) -> Option<String> {
    for attr in array(element, "element_attributes") {
        if raw_str(attr, "name") == name {
            if let Some(value) = str_opt(attr, "value") {
                return Some(value);
            }
        }
    }
    None
}

fn metadata_entries(document: &Value) -> Vec<Value> {
    let Some(attributes) = get(document, "attributes") else {
        return Vec::new();
    };
    if !attributes.is_object() {
        return Vec::new();
    }
    let mut entries = Vec::new();
    for entry in array(attributes, "entries") {
        let key = raw_str(entry, "key");
        let value = raw_str(entry, "value");
        if key.is_empty() && value.is_empty() {
            continue;
        }
        let mut map = Map::new();
        if !key.is_empty() {
            map.insert("key".to_string(), Value::String(key));
        }
        if !value.is_empty() {
            map.insert("value".to_string(), Value::String(value));
        }
        entries.push(Value::Object(map));
    }
    entries
}

/// Annotation parameter entries (`AnnotationParam`): key/value pairs with
/// empty keys and values omitted (lutaml omits nil and empty strings).
fn annotation_params(items: &[Value]) -> Option<Value> {
    let mut out = Vec::new();
    for item in items {
        let key = raw_str(item, "key");
        let value = raw_str(item, "value");
        if key.is_empty() && value.is_empty() {
            continue;
        }
        let mut map = Map::new();
        if !key.is_empty() {
            map.insert("key".to_string(), Value::String(key));
        }
        if !value.is_empty() {
            map.insert("value".to_string(), Value::String(value));
        }
        out.push(Value::Object(map));
    }
    if out.is_empty() {
        None
    } else {
        Some(Value::Array(out))
    }
}

fn annotation_section_name(annotation: &Value) -> String {
    match str_opt(annotation, "section_name") {
        Some(name) => name,
        None => "注釋".to_string(),
    }
}

/// Section-level attrs shared by `annotation_section` nodes, read from an
/// `AnnotationSection` descriptor or (legacy/descriptor-less cores) from
/// the first `AnnotationSpan` in the group.
fn annotation_section_attrs(source: &Value) -> Attrs {
    let mut attrs = Attrs::new();
    let name = str_opt(source, "name")
        .or_else(|| str_opt(source, "section_name"))
        .unwrap_or_else(|| "注釋".to_string());
    attrs.str("name", Some(name));
    for key in ["contributor", "role", "dynasty", "era", "era_code", "nature"] {
        attrs.str(key, str_opt(source, key));
    }
    for key in ["era_year", "iso"] {
        attrs.int(key, int_of(source, key));
    }
    attrs.raw("extra_params", annotation_params(array(source, "extra_params")));
    attrs
}

fn annotation_node(annotation: &Value) -> Value {
    let mut attrs = Attrs::new();
    attrs.str("target", str_opt(annotation, "target"));
    attrs.str("kind", str_opt(annotation, "kind"));
    attrs.int("marker_id", int_of(annotation, "marker_id"));
    attrs.raw("params", annotation_params(array(annotation, "params")));
    attrs.str("headword", str_opt(annotation, "headword"));
    attrs.str("value", str_opt(annotation, "value"));
    node("annotation", attrs, vec![], vec![])
}

fn annotation_section_node(source: &Value, annotations: &[&Value]) -> Value {
    let content: Vec<Value> = annotations.iter().map(|a| annotation_node(a)).collect();
    node(
        "annotation_section",
        annotation_section_attrs(source),
        content,
        vec![],
    )
}

/// CHAM annotation layer as Mirror nodes: one `annotation_section` node per
/// annotation section, each carrying its `annotation` entry nodes. When the
/// CoreModel has section descriptors (`annotation_sections`), entries are
/// grouped by each descriptor's `entry_count` exactly as the CHAM
/// FromCoreModel serializer does; otherwise entries are grouped by
/// `section_name` in first-seen order.
fn document_annotation_nodes(document: &Value) -> Vec<Value> {
    if type_of(document) != "DocumentElement" {
        return vec![];
    }
    let spans = array(document, "annotations");
    let descriptors = array(document, "annotation_sections");
    if descriptors.is_empty() {
        if spans.is_empty() {
            return vec![];
        }
        let mut order: Vec<String> = Vec::new();
        for span in spans {
            let name = annotation_section_name(span);
            if !order.contains(&name) {
                order.push(name);
            }
        }
        let mut out = Vec::new();
        for name in order {
            let group: Vec<&Value> = spans
                .iter()
                .filter(|span| annotation_section_name(span) == name)
                .collect();
            if let Some(first) = group.first() {
                out.push(annotation_section_node(first, &group));
            }
        }
        return out;
    }
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for descriptor in descriptors {
        let entry_count = int_of(descriptor, "entry_count").unwrap_or(0).max(0) as usize;
        let end = (cursor + entry_count).min(spans.len());
        let group: Vec<&Value> = spans[cursor..end].iter().collect();
        cursor = end;
        out.push(annotation_section_node(descriptor, &group));
    }
    out
}

fn document_attrs(document: &Value) -> Attrs {
    let mut attrs = Attrs::new();
    attrs.str("title", str_opt(document, "title"));
    attrs.str("id", str_opt(document, "id"));
    let entries = metadata_entries(document);
    if !entries.is_empty() {
        attrs.raw("entries", Some(Value::Array(entries)));
    }
    attrs
}

/// Serialize a CoreModel hub JSON document to the Mirror node wire JSON
/// (the Rust counterpart of Ruby `Ceradoc::Mirror.transform(core).to_json`).
pub fn core_to_mirror(core: &Value) -> Result<Value, String> {
    if !core.is_object() {
        return Err("core model must be a JSON object".to_string());
    }
    let mut ctx = Ctx::default();
    let mut content = ctx.extract_content(core);
    if let Some(footnotes) = ctx.flush_footnotes() {
        content.push(footnotes);
    }
    content.extend(document_annotation_nodes(core));
    let attrs = document_attrs(core);
    Ok(node("doc", attrs, content, vec![]))
}
