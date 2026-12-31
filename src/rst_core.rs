//! reStructuredText format-model JSON <-> CoreModel hub JSON transforms.
//!
//! The Rust port of the Ruby RST spokes:
//! `Ceradoc::Rst::Transform::ToCoreModel` (RST format model -> CoreModel hub)
//! and `Ceradoc::Rst::Transform::FromCoreModel` (CoreModel hub -> RST format
//! model).
//!
//! Typed both ways: dispatch is on the model class, whose short name IS the
//! wire `type` discriminator. The arms below mirror the pairs declared in
//! `ceradoc/grammar/ceradoc-rst.correspondences.yml` one for one; an
//! unmodelled class is an `Err`, never a silently accepted untyped node.

use serde_json::{Map, Value};
use std::sync::OnceLock;

use crate::wire;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// The embedded reStructuredText artifact's engine, loaded once (the batch
/// lane's RST engine).
pub(crate) fn embedded_engine() -> Result<&'static crate::Engine, String> {
    static EMBEDDED: OnceLock<Result<crate::Engine, String>> = OnceLock::new();
    match EMBEDDED.get_or_init(|| crate::Engine::new(crate::RST_ARTIFACT)) {
        Ok(engine) => Ok(engine),
        Err(err) => Err(err.clone()),
    }
}

/// Transform an RST format-model `Document` into the CoreModel hub JSON.
pub fn rst_to_core(format_model: &Value) -> Result<Value, String> {
    let title = get(format_model, "title")
        .filter(|t| !t.is_null())
        .map(|t| text_of(t, "text"));
    let mut root = core(
        "DocumentElement",
        vec![("title", sopt(title)), ("children", Value::Array(vec![]))],
    );

    let mut blocks: &[Value] = items_of(format_model, "blocks");
    // A leading field list is the reStructuredText docinfo block: its fields
    // become the document's typed Metadata.
    if blocks
        .first()
        .is_some_and(|b| type_of(b) == Some("FieldList"))
    {
        let entries = items_of(&blocks[0], "fields")
            .iter()
            .map(|field| {
                core(
                    "MetadataEntry",
                    vec![
                        ("key", sv(&text_of(field, "name"))),
                        ("value", sv(&text_of(field, "value"))),
                    ],
                )
            })
            .collect();
        set_key(
            &mut root,
            "attributes",
            core("Metadata", vec![("entries", Value::Array(entries))]),
        );
        blocks = &blocks[1..];
    }

    let children = convert_blocks(blocks)?;
    set_key(&mut root, "children", Value::Array(children));
    Ok(root)
}

/// Transform a CoreModel hub JSON value into the RST format-model JSON value
/// (Ruby `FromCoreModel`).
pub fn rst_from_core(core_model: &Value) -> Result<Value, String> {
    // A document title takes the first adornment position: sections start one
    // below it (see `adornment_for`).
    let title = text_of(core_model, "title");
    let titled = !ruby_strip(&title).is_empty();
    let offset = if titled { 1 } else { 0 };

    let mut document = rst(
        "Document",
        vec![("blocks", Value::Array(vec![])), ("title", Value::Null)],
    );
    if titled {
        set_key(
            &mut document,
            "title",
            rst(
                "Title",
                vec![
                    ("text", sv(&title)),
                    (
                        "children",
                        Value::Array(vec![rst("Text", vec![("text", sv(&title))])]),
                    ),
                    ("adornment", sv(ADORNMENTS_FIRST)),
                ],
            ),
        );
    }

    let mut blocks = Vec::new();
    blocks.extend(docinfo_fields(core_model)?);
    blocks.extend(convert_core_blocks(body_children(core_model), offset)?);
    set_key(&mut document, "blocks", Value::Array(blocks));
    Ok(document)
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

/// docutils' first adornment character: the one a promoted document title
/// takes.
const ADORNMENTS_FIRST: &str = "=";

/// Pygments' lexer name for an interactive Python session: a doctest block IS
/// a Python console transcript, so that is what its SourceBlock#language says.
const DOCTEST_LANGUAGE: &str = "pycon";

/// Inline roles that mean "a cross-reference to a document anchor".
const XREF_ROLES: [&str; 5] = ["ref", "doc", "eq", "term", "refnum"];

/// Admonition directives, which map onto the typed AnnotationBlock —
/// CoreModel's editorial-note node.
const ADMONITION_DIRECTIVES: [&str; 10] = [
    "attention",
    "caution",
    "danger",
    "error",
    "hint",
    "important",
    "note",
    "tip",
    "warning",
    "seealso",
];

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

fn sv(s: &str) -> Value {
    Value::String(s.to_string())
}

fn sopt(s: Option<String>) -> Value {
    match s {
        Some(s) => Value::String(s),
        None => Value::Null,
    }
}

/// Ruby `String#strip` (ASCII whitespace + NUL).
fn ruby_strip(s: &str) -> String {
    s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
        .to_string()
}

/// Ruby `Integer#to_i` for an absent or non-numeric attribute.
fn to_i(v: &Value, key: &str) -> i64 {
    match get(v, key) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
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
// Wire construction
// ---------------------------------------------------------------------------

fn core(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    wire::materialize("core", model, &map)
}

fn rst(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    wire::materialize("rst", model, &map)
}

/// Assign an attribute on an already-materialized node with the generated
/// serializer's own nil rule.
fn set_key(target: &mut Value, key: &str, value: Value) {
    let Some(map) = target.as_object_mut() else {
        return;
    };
    if value.is_null() {
        map.remove(key);
    } else {
        map.insert(key.to_string(), value);
    }
}

fn text_content(text: &str) -> Value {
    core("TextContent", vec![("text", sv(text))])
}

fn text_node(text: &str) -> Value {
    rst("Text", vec![("text", sv(text))])
}

fn text_nodes(text: &str) -> Vec<Value> {
    if text.is_empty() {
        vec![]
    } else {
        vec![text_node(text)]
    }
}

// ===========================================================================
// ToCoreModel — RST format model -> CoreModel
// ===========================================================================

/// An internal target (`.. _name:`) anchors the block after it; an internal
/// target with no following block keeps its source spelling rather than being
/// dropped.
fn convert_blocks(blocks: &[Value]) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = Vec::new();
    let mut pending_target: Option<String> = None;
    for node in blocks {
        if internal_target(node) {
            pending_target = Some(text_of(node, "name"));
            continue;
        }
        let converted = dispatch_block(node)?;
        for mut child in converted {
            if let Some(target) = &pending_target {
                let has_id = get(&child, "id").is_some_and(|v| !v.is_null());
                if !has_id {
                    set_key(&mut child, "id", sv(target));
                    // The edges were derived before the anchor was folded in,
                    // and every CoreModel edge carries `source_id: id` — the
                    // model derives them lazily, so they see the final id.
                    stamp_edge_source_id(&mut child, target);
                }
            }
            out.push(child);
        }
        pending_target = None;
    }
    if let Some(target) = pending_target {
        out.push(core(
            "PassBlock",
            vec![("content", sv(&format!(".. _{target}:")))],
        ));
    }
    Ok(out)
}

/// Write the node's freshly assigned id onto every edge it declares.
fn stamp_edge_source_id(node: &mut Value, id: &str) {
    let Some(edges) = get_mut(node, "edges").and_then(Value::as_array_mut) else {
        return;
    };
    for edge in edges {
        set_key(edge, "source_id", sv(id));
    }
}

fn get_mut<'a>(v: &'a mut Value, key: &str) -> Option<&'a mut Value> {
    v.as_object_mut().and_then(|m| m.get_mut(key))
}

fn internal_target(node: &Value) -> bool {
    type_of(node) == Some("Target")
        && get(node, "uri").is_none_or(Value::is_null)
        && !text_of(node, "name").is_empty()
}

fn dispatch_block(node: &Value) -> Result<Vec<Value>, String> {
    match type_of(node) {
        Some("Section") => Ok(vec![core(
            "SectionElement",
            vec![
                ("level", json_int(to_i(node, "level"))),
                ("title", sv(&text_of(node, "title"))),
                (
                    "children",
                    Value::Array(convert_blocks(items_of(node, "blocks"))?),
                ),
            ],
        )]),
        Some("Paragraph") => Ok(vec![core(
            "ParagraphBlock",
            vec![
                ("content", sv(&text_of(node, "text"))),
                (
                    "children",
                    Value::Array(convert_inlines(items_of(node, "children"))?),
                ),
            ],
        )]),
        Some("Transition") => Ok(vec![core("HorizontalRuleBlock", vec![])]),
        Some("BulletList") => list_block("unordered", items_of(node, "items")),
        Some("EnumeratedList") => list_block("ordered", items_of(node, "items")),
        Some("DefinitionList") => Ok(vec![convert_definition_list(node)?]),
        Some("FieldList") => Ok(vec![convert_field_list(node)?]),
        Some("BlockQuote") => Ok(vec![core(
            "QuoteBlock",
            vec![(
                "children",
                Value::Array(convert_blocks(items_of(node, "blocks"))?),
            )],
        )]),
        Some("LineBlock") => Ok(vec![verse_block(node)]),
        Some("LiteralBlock") => Ok(vec![literal_block(node)]),
        Some("DoctestBlock") => Ok(vec![core(
            "SourceBlock",
            vec![
                ("content", sv(&text_of(node, "content"))),
                ("language", sv(DOCTEST_LANGUAGE)),
            ],
        )]),
        Some("Directive") => directive(node),
        Some("Footnote") => Ok(vec![core(
            "Footnote",
            vec![
                ("id", sv(&text_of(node, "label"))),
                ("content", sv(&text_of(node, "content"))),
                (
                    "inline_content",
                    Value::Array(vec![sv(&plain_text(items_of(node, "children")))]),
                ),
            ],
        )]),
        Some("Citation") => Ok(vec![core(
            "Bibliography",
            vec![(
                "entries",
                Value::Array(vec![core(
                    "BibliographyEntry",
                    vec![
                        ("anchor_name", sv(&text_of(node, "label"))),
                        ("ref_text", sv(&text_of(node, "content"))),
                    ],
                )]),
            )],
        )]),
        Some("SubstitutionDefinition") => Ok(vec![core(
            "PassBlock",
            vec![(
                "content",
                sv(&format!(
                    ".. |{}| {}:: {}",
                    text_of(node, "name"),
                    text_of(node, "directive"),
                    text_of(node, "argument")
                )),
            )],
        )]),
        // An external target is a reference definition CoreModel has no node
        // for; keep the source spelling instead of dropping it.
        Some("Target") => Ok(vec![core(
            "PassBlock",
            vec![(
                "content",
                sv(&format!(
                    ".. _{}: {}",
                    text_of(node, "name"),
                    text_of(node, "uri")
                )),
            )],
        )]),
        Some("Comment") => Ok(vec![core(
            "CommentBlock",
            vec![("content", sv(&text_of(node, "text")))],
        )]),
        // GridTable and SimpleTable carry no arm of their own: they resolve
        // here, exactly as they resolve to Table's hook in the table.
        Some("Table") | Some("GridTable") | Some("SimpleTable") => Ok(vec![convert_table(node)?]),
        Some(other) => Err(format!("no CoreModel mapping for {other}")),
        None => Err(format!("no CoreModel mapping for {}", summarize(node))),
    }
}

fn summarize(v: &Value) -> String {
    match v {
        Value::Null => "nil".to_string(),
        Value::String(s) => format!("String {s:?}"),
        other => format!("{other}"),
    }
}

fn json_int(value: i64) -> Value {
    Value::Number(value.into())
}

fn list_block(marker_type: &str, items: &[Value]) -> Result<Vec<Value>, String> {
    let mut converted = Vec::new();
    for item in items {
        let mut children = convert_inlines(items_of(item, "children"))?;
        children.extend(convert_blocks(items_of(item, "blocks"))?);
        converted.push(core(
            "ListItem",
            vec![
                ("marker", sv(&text_of(item, "marker"))),
                ("content", sv(&text_of(item, "text"))),
                ("children", Value::Array(children)),
            ],
        ));
    }
    Ok(vec![core(
        "ListBlock",
        vec![
            ("marker_type", sv(marker_type)),
            ("items", Value::Array(converted)),
        ],
    )])
}

fn convert_definition_list(node: &Value) -> Result<Value, String> {
    let mut items = Vec::new();
    for term in items_of(node, "items") {
        let mut definitions = Vec::new();
        let mut definition_children = Vec::new();
        for definition in items_of(term, "definitions") {
            definitions.extend(definition_bodies(definition));
            definition_children.extend(convert_blocks(items_of(definition, "blocks"))?);
        }
        let term_text = text_of(term, "text");
        items.push(core(
            "DefinitionItem",
            vec![
                ("term", sv(&term_text)),
                ("terms", Value::Array(vec![sv(&term_text)])),
                (
                    "term_children",
                    Value::Array(convert_inlines(items_of(term, "children"))?),
                ),
                ("definitions", Value::Array(definitions)),
                ("definition_children", Value::Array(definition_children)),
            ],
        ));
    }
    Ok(core("DefinitionList", vec![("items", Value::Array(items))]))
}

fn definition_bodies(definition: &Value) -> Vec<Value> {
    let bodies: Vec<Value> = items_of(definition, "blocks")
        .iter()
        .filter(|block| type_of(block) == Some("Paragraph"))
        .map(|block| sv(&text_of(block, "text")))
        .collect();
    if bodies.is_empty() {
        vec![sv("")]
    } else {
        bodies
    }
}

/// A field list outside the docinfo position is a definition list whose terms
/// are field names.
fn convert_field_list(node: &Value) -> Result<Value, String> {
    let mut items = Vec::new();
    for field in items_of(node, "fields") {
        let name = text_of(field, "name");
        let value = text_of(field, "value");
        let mut definition_children = field_value_blocks(field)?;
        definition_children.extend(convert_blocks(items_of(field, "blocks"))?);
        items.push(core(
            "DefinitionItem",
            vec![
                ("term", sv(&name)),
                ("terms", Value::Array(vec![sv(&name)])),
                ("term_children", Value::Array(vec![text_content(&name)])),
                ("definitions", Value::Array(vec![sv(&value)])),
                ("definition_children", Value::Array(definition_children)),
            ],
        ));
    }
    Ok(core("DefinitionList", vec![("items", Value::Array(items))]))
}

/// The field's value is the first definition block; its inline children carry
/// any markup the value had.
fn field_value_blocks(field: &Value) -> Result<Vec<Value>, String> {
    let children = convert_inlines(items_of(field, "children"))?;
    let value = text_of(field, "value");
    if value.is_empty() && children.is_empty() {
        return Ok(vec![]);
    }
    Ok(vec![core(
        "ParagraphBlock",
        vec![
            ("content", sv(&value)),
            ("children", Value::Array(children)),
        ],
    )])
}

/// A line block preserves explicit line breaks; VerseBlock is the CoreModel
/// node carrying that semantics. Only the text is carried: a verse block is
/// line-structured, not inline-structured, so other lanes read `content`/
/// `lines` and never have to walk children.
fn verse_block(node: &Value) -> Value {
    let lines: Vec<Value> = items_of(node, "lines")
        .iter()
        .map(|line| sv(&text_of(line, "text")))
        .collect();
    let joined = lines
        .iter()
        .map(|line| to_s(Some(line)))
        .collect::<Vec<_>>()
        .join("\n");
    core(
        "VerseBlock",
        vec![("content", sv(&joined)), ("lines", Value::Array(lines))],
    )
}

fn literal_block(node: &Value) -> Value {
    let language = text_of(node, "language");
    let content = text_of(node, "content");
    if !language.is_empty() {
        core(
            "SourceBlock",
            vec![("content", sv(&content)), ("language", sv(&language))],
        )
    } else {
        core("LiteralBlock", vec![("content", sv(&content))])
    }
}

fn directive(node: &Value) -> Result<Vec<Value>, String> {
    let name = text_of(node, "name");
    match name.as_str() {
        "image" | "figure" => Ok(vec![image_directive(node)?]),
        "contents" | "toc" => Ok(vec![core("Toc", vec![])]),
        "title" => Ok(vec![core(
            "ParagraphBlock",
            vec![("content", sv(&text_of(node, "argument")))],
        )]),
        other if ADMONITION_DIRECTIVES.contains(&other) => {
            let element_attributes = directive_attributes(node);
            let children = convert_blocks(items_of(node, "blocks"))?;
            Ok(vec![core(
                "AnnotationBlock",
                vec![
                    ("annotation_type", sv(other)),
                    ("annotation_label", sopt(opt_arg(node))),
                    ("element_attributes", Value::Array(element_attributes)),
                    ("children", Value::Array(children)),
                ],
            )])
        }
        _ => {
            let element_attributes = directive_attributes(node);
            let children = convert_blocks(items_of(node, "blocks"))?;
            Ok(vec![core(
                "OpenBlock",
                vec![
                    ("title", sv(&name)),
                    ("element_attributes", Value::Array(element_attributes)),
                    ("children", Value::Array(children)),
                ],
            )])
        }
    }
}

/// `node.argument` is nil when the directive carries none, and CoreModel's
/// AnnotationBlock keeps the distinction.
fn opt_arg(node: &Value) -> Option<String> {
    get(node, "argument")
        .filter(|v| !v.is_null())
        .map(|v| to_s(Some(v)))
}

fn image_directive(node: &Value) -> Result<Value, String> {
    let options = items_of(node, "options");
    let src = text_of(node, "argument");
    let alt = option_value(options, "alt").unwrap_or_else(|| src.clone());
    let caption = option_value(options, "caption").or_else(|| figure_caption(node));
    let mut value = core(
        "Image",
        vec![
            ("src", sv(&src)),
            ("alt", sv(&alt)),
            ("width", sopt(option_value(options, "width"))),
            ("height", sopt(option_value(options, "height"))),
            ("caption", sopt(caption)),
            (
                "element_attributes",
                Value::Array(directive_options(options)),
            ),
        ],
    );
    let edges = crate::md_transform::derive_selagraph_image_edges(Some(&src), Some(&alt), None);
    if !edges.is_empty() {
        set_key(&mut value, "edges", Value::Array(edges));
    }
    Ok(value)
}

fn figure_caption(node: &Value) -> Option<String> {
    items_of(node, "blocks")
        .iter()
        .find(|block| type_of(block) == Some("Paragraph"))
        .map(|block| text_of(block, "text"))
}

/// The directive's own identity travels as typed element attributes, so it
/// survives the hub whatever class the node maps onto.
fn directive_attributes(node: &Value) -> Vec<Value> {
    let mut attrs = vec![element_attribute("directive", &text_of(node, "name"))];
    if let Some(argument) = opt_arg(node) {
        attrs.push(element_attribute("argument", &argument));
    }
    attrs.extend(directive_options(items_of(node, "options")));
    attrs
}

fn directive_options(options: &[Value]) -> Vec<Value> {
    options
        .iter()
        .map(|option| element_attribute(&text_of(option, "name"), &text_of(option, "value")))
        .collect()
}

fn element_attribute(name: &str, value: &str) -> Value {
    core(
        "ElementAttribute",
        vec![("name", sv(name)), ("value", sv(value))],
    )
}

fn option_value(options: &[Value], name: &str) -> Option<String> {
    options
        .iter()
        .find(|option| text_of(option, "name") == name)
        .map(|option| text_of(option, "value"))
        .filter(|v| !v.is_empty())
}

fn convert_table(node: &Value) -> Result<Value, String> {
    let header_rows = to_i(node, "header_rows");
    let mut rows = Vec::new();
    for (index, row) in items_of(node, "rows").iter().enumerate() {
        let header = (index as i64) < header_rows;
        let mut cells = Vec::new();
        for cell in items_of(row, "cells") {
            cells.push(core(
                "TableCell",
                vec![
                    ("content", sv(&text_of(cell, "text"))),
                    ("colspan", json_int(to_i(cell, "colspan"))),
                    ("header", Value::Bool(header)),
                    (
                        "children",
                        Value::Array(convert_inlines(items_of(cell, "children"))?),
                    ),
                ],
            ));
        }
        rows.push(core(
            "TableRow",
            vec![
                ("header", Value::Bool(header)),
                ("cells", Value::Array(cells)),
            ],
        ));
    }
    Ok(core("Table", vec![("rows", Value::Array(rows))]))
}

// ---- ToCoreModel inlines ----

fn convert_inlines(nodes: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        out.push(dispatch_inline(node)?);
    }
    Ok(out)
}

fn dispatch_inline(node: &Value) -> Result<Value, String> {
    match type_of(node) {
        Some("Text") => Ok(text_content(&text_of(node, "text"))),
        Some("Emphasis") => emphasis_like("ItalicElement", node),
        Some("Strong") => emphasis_like("BoldElement", node),
        Some("Literal") => Ok(core(
            "MonospaceElement",
            vec![("content", sv(&text_of(node, "text")))],
        )),
        Some("InterpretedText") => Ok(interpreted(node)?),
        Some("Reference") => reference(node),
        Some("FootnoteReference") => {
            let label = text_of(node, "label");
            let mut value = core(
                "FootnoteElement",
                vec![
                    ("id", sv(&label)),
                    ("target", sv(&label)),
                    ("content", sv(&label)),
                ],
            );
            let edges = crate::adoc_core::footnote_edges(Some(&label), Some(&label));
            if !edges.is_empty() {
                set_key(&mut value, "edges", Value::Array(edges));
            }
            Ok(value)
        }
        // A citation is a cross-reference with a named argument — the shape
        // CoreModel documents for citation edges. That typed argument is what
        // tells it apart from a hyperlink on the way back.
        Some("CitationReference") => {
            let label = text_of(node, "label");
            let mut value = core(
                "CrossReferenceElement",
                vec![
                    ("target", sv(&label)),
                    ("content", sv(&label)),
                    (
                        "reference_args",
                        Value::Array(vec![core(
                            "ReferenceArg",
                            vec![("name", sv("citation")), ("value", sv(&label))],
                        )]),
                    ),
                ],
            );
            let edges = crate::md_transform::derive_selagraph_xref_edges(&label, Some(&label));
            if !edges.is_empty() {
                set_key(&mut value, "edges", Value::Array(edges));
            }
            Ok(value)
        }
        Some("SubstitutionReference") => {
            let name = text_of(node, "name");
            Ok(core(
                "SpanElement",
                vec![
                    ("content", sv(&name)),
                    (
                        "element_attributes",
                        Value::Array(vec![element_attribute("substitution", &name)]),
                    ),
                ],
            ))
        }
        Some("InlineTarget") => Ok(core(
            "SpanElement",
            vec![("content", sv("")), ("id", sv(&text_of(node, "name")))],
        )),
        Some(other) => Err(format!("no CoreModel mapping for {other}")),
        None => Err(format!("no CoreModel mapping for {}", summarize(node))),
    }
}

/// The role travels as a typed element attribute so it survives the hub
/// whatever class the node maps onto.
fn role_attribute(role: &str) -> Vec<Value> {
    if role.is_empty() {
        vec![]
    } else {
        vec![element_attribute("role", role)]
    }
}

fn interpreted(node: &Value) -> Result<Value, String> {
    let text = text_of(node, "text");
    let role = text_of(node, "role");
    let element_attributes = Value::Array(role_attribute(&role));
    if XREF_ROLES.contains(&role.as_str()) {
        let mut value = cross_reference_with_edges(&text, &text, None)?;
        set_key(&mut value, "element_attributes", element_attributes);
        Ok(value)
    } else {
        Ok(core(
            "SpanElement",
            vec![
                ("content", sv(&text)),
                ("element_attributes", element_attributes),
            ],
        ))
    }
}

/// Emphasis-like inlines carry their text in BOTH `content` and typed
/// `children`: the hub's own flatteners read `children`, while other formats'
/// serializers read `content`.
fn emphasis_like(model: &str, node: &Value) -> Result<Value, String> {
    let children = items_of(node, "children");
    Ok(core(
        model,
        vec![
            ("content", sv(&plain_text(children))),
            ("children", Value::Array(convert_inlines(children)?)),
        ],
    ))
}

fn reference(node: &Value) -> Result<Value, String> {
    let text = text_of(node, "text");
    let target = text_of(node, "target");
    if !target.is_empty() {
        let mut value = core(
            "LinkElement",
            vec![("target", sv(&target)), ("content", sv(&text))],
        );
        let edges = crate::md_transform::derive_selagraph_link_edges(&target, &text);
        if !edges.is_empty() {
            set_key(&mut value, "edges", Value::Array(edges));
        }
        return Ok(value);
    }
    cross_reference_with_edges(&text, &text, None)
}

/// `CoreModel::CrossReferenceElement#derive_edge`: a bare target is a
/// document-internal anchor (navigation), and a named reference argument
/// turns the edge into a citation whose locator rides on `Address#fragment`.
fn cross_reference_with_edges(
    target: &str,
    content: &str,
    args: Option<&[Value]>,
) -> Result<Value, String> {
    let mut pairs = vec![("target", sv(target)), ("content", sv(content))];
    let locator = args.and_then(|args| {
        args.iter()
            .find(|arg| text_of(arg, "name") == "clause")
            .or_else(|| args.first())
            .map(|arg| text_of(arg, "value"))
            .filter(|value| !value.is_empty())
    });
    let mut value = core("CrossReferenceElement", std::mem::take(&mut pairs));
    let edges = crate::md_transform::derive_selagraph_xref_edges(target, locator.as_deref());
    if !edges.is_empty() {
        set_key(&mut value, "edges", Value::Array(edges));
    }
    Ok(value)
}

/// Flattens typed inline nodes to plain text (CoreModel#content strings,
/// footnote inline_content).
fn plain_text(inlines: &[Value]) -> String {
    let mut out = String::new();
    for node in inlines {
        match type_of(node) {
            Some("Text") | Some("Literal") | Some("InterpretedText") | Some("Reference") => {
                out.push_str(&text_of(node, "text"))
            }
            Some("Emphasis") | Some("Strong") => {
                out.push_str(&plain_text(items_of(node, "children")))
            }
            Some("FootnoteReference") | Some("CitationReference") => {
                out.push_str(&format!("[{}]", text_of(node, "label")))
            }
            Some("SubstitutionReference") => out.push_str(&format!("|{}|", text_of(node, "name"))),
            _ => {}
        }
    }
    out
}

// ===========================================================================
// FromCoreModel — CoreModel -> RST format model
// ===========================================================================

/// A format that models the document title as a level-1 section (Markdown's
/// `# Title`) reaches the hub as both `title` and a SectionElement. Emitting
/// both would print the title twice, so the duplicate leading section is
/// dropped when it restates the title.
fn body_children(core_model: &Value) -> &[Value] {
    let children = items_of(core_model, "children");
    match children.first() {
        Some(first) if title_restated(core_model, first) => &children[1..],
        _ => children,
    }
}

fn title_restated(core_model: &Value, node: &Value) -> bool {
    type_of(node) == Some("SectionElement")
        && to_i(node, "level") == 1
        && text_of(node, "title") == text_of(core_model, "title")
        && items_of(node, "children").is_empty()
}

/// Document metadata round-trips as the leading docinfo field list.
fn docinfo_fields(core_model: &Value) -> Result<Vec<Value>, String> {
    let Some(metadata) = get(core_model, "attributes") else {
        return Ok(vec![]);
    };
    if type_of(metadata) != Some("Metadata") {
        return Ok(vec![]);
    }
    let mut fields = Vec::new();
    for entry in items_of(metadata, "entries") {
        let value = text_of(entry, "value");
        fields.push(rst(
            "Field",
            vec![
                ("name", sv(&text_of(entry, "key"))),
                ("value", sv(&value)),
                ("children", Value::Array(text_nodes(&value))),
            ],
        ));
    }
    if fields.is_empty() {
        return Ok(vec![]);
    }
    Ok(vec![rst(
        "FieldList",
        vec![("fields", Value::Array(fields))],
    )])
}

fn convert_core_blocks(nodes: &[Value], offset: i64) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        let converted = convert_core_node(node, offset)?;
        if let Some(anchor) = anchor_target(node) {
            if !converted.is_empty() {
                out.push(anchor);
            }
        }
        out.extend(converted);
    }
    Ok(out)
}

/// ToCoreModel folds an internal target (`.. _id:`) into the id of the block
/// it anchors. Write the target back before that block so the anchor survives
/// the hub. A Footnote's id is its label, not an anchor, so it is not written
/// as a target.
fn anchor_target(node: &Value) -> Option<Value> {
    if type_of(node) == Some("Footnote") {
        return None;
    }
    let id = text_of(node, "id");
    if id.is_empty() {
        return None;
    }
    Some(rst("Target", vec![("name", sv(&id))]))
}

fn convert_core_node(node: &Value, offset: i64) -> Result<Vec<Value>, String> {
    // The per-class inline hooks describe the INLINE position only. A
    // CoreModel inline carrier that reaches block position is a paragraph of
    // its own whatever its specific class, so block dispatch resolves it to
    // the generic entry — which is dual-position and knows it.
    if is_inline_subclass(node) && type_of(node) != Some("InlineElement") {
        return Ok(vec![core_paragraph(node)?]);
    }
    match type_of(node) {
        Some("SectionElement") => Ok(vec![core_section(node, offset)?]),
        // Document/Preamble/Header: a structural container contributes its
        // children.
        Some("DocumentElement") | Some("PreambleElement") | Some("HeaderElement") => {
            convert_core_blocks(items_of(node, "children"), offset)
        }
        Some("ParagraphBlock") => Ok(vec![core_paragraph(node)?]),
        Some("ListBlock") => Ok(vec![core_list(node, offset)?]),
        Some("DefinitionList") => Ok(vec![core_definition_list(node, offset)?]),
        Some("QuoteBlock") => Ok(vec![rst(
            "BlockQuote",
            vec![("blocks", Value::Array(block_content(node, offset)?))],
        )]),
        Some("VerseBlock") => Ok(vec![core_line_block(node)]),
        Some("LiteralBlock") => Ok(vec![rst(
            "LiteralBlock",
            vec![("content", sv(&text_of(node, "content")))],
        )]),
        Some("SourceBlock") => Ok(vec![core_source_block(node)]),
        Some("ListingBlock") => Ok(vec![rst(
            "LiteralBlock",
            vec![
                ("content", sv(&text_of(node, "content"))),
                ("language", sv(&text_of(node, "language"))),
                ("directive", sv("code")),
            ],
        )]),
        Some("StemBlock") => Ok(vec![rst(
            "Directive",
            vec![
                ("name", sv("math")),
                ("blocks", Value::Array(vec![])),
                ("content", sv(&text_of(node, "content"))),
            ],
        )]),
        Some("HorizontalRuleBlock") => Ok(vec![rst("Transition", vec![("adornment", sv("-"))])]),
        Some("Image") => Ok(vec![core_image(node)]),
        Some("Table") => Ok(vec![core_table(node)]),
        Some("Footnote") => Ok(vec![rst(
            "Footnote",
            vec![
                ("label", sv(&text_of(node, "id"))),
                ("content", sv(&text_of(node, "content"))),
                (
                    "children",
                    Value::Array(convert_core_inlines(items_of(node, "inline_content"))?),
                ),
            ],
        )]),
        Some("Bibliography") => core_bibliography(node),
        Some("Toc") => Ok(vec![rst("Directive", vec![("name", sv("contents"))])]),
        Some("CommentBlock") | Some("CommentLine") => Ok(vec![rst(
            "Comment",
            vec![("text", sv(&text_of(node, "content")))],
        )]),
        Some("AnnotationBlock") => {
            let annotation_type = text_of(node, "annotation_type");
            let name = if annotation_type.is_empty() {
                "note".to_string()
            } else {
                annotation_type
            };
            Ok(vec![rst(
                "Directive",
                vec![
                    ("name", sv(&name)),
                    ("argument", sv(&text_of(node, "annotation_label"))),
                    ("options", Value::Array(core_directive_options(node))),
                    ("blocks", Value::Array(block_content(node, offset)?)),
                ],
            )])
        }
        Some("OpenBlock") => {
            let name = attribute_value(node, "directive")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "container".to_string());
            Ok(vec![rst(
                "Directive",
                vec![
                    ("name", sv(&name)),
                    (
                        "argument",
                        sv(&attribute_value(node, "argument").unwrap_or_default()),
                    ),
                    ("options", Value::Array(core_directive_options(node))),
                    ("blocks", Value::Array(block_content(node, offset)?)),
                ],
            )])
        }
        // An example, sidebar and abstract are all quoted matter
        // reStructuredText has no dedicated construct for.
        Some("ExampleBlock") | Some("SidebarBlock") | Some("AbstractBlock") => Ok(vec![rst(
            "BlockQuote",
            vec![("blocks", Value::Array(block_content(node, offset)?))],
        )]),
        // Passthrough content stays raw: a PassBlock is carried verbatim as
        // an RST RawBlock, never reread as ordinary block content.
        Some("PassBlock") => Ok(vec![rst(
            "RawBlock",
            vec![("content", sv(&text_of(node, "content")))],
        )]),
        // A CoreModel text or inline node reaching block position is a
        // paragraph of its own.
        Some("TextContent") | Some("InlineElement") => Ok(vec![core_paragraph(node)?]),
        Some(other) => Err(format!("no RST mapping for {other}")),
        None => Err(format!("no RST mapping for {}", summarize(node))),
    }
}

fn core_section(node: &Value, offset: i64) -> Result<Value, String> {
    let level = match get(node, "level") {
        Some(Value::Number(n)) if n.as_i64().is_some() => n.as_i64().unwrap_or(1),
        _ => 1,
    };
    let title = text_of(node, "title");
    Ok(rst(
        "Section",
        vec![
            ("level", json_int(level)),
            ("title", sv(&title)),
            ("children", Value::Array(text_nodes(&title))),
            (
                "blocks",
                Value::Array(convert_core_blocks(items_of(node, "children"), offset)?),
            ),
            (
                "adornment",
                sv(crate::rst_serialize::adornment_for(level, offset)),
            ),
        ],
    ))
}

fn core_paragraph(node: &Value) -> Result<Value, String> {
    let raw_children = items_of(node, "children");
    let children = if raw_children.is_empty() {
        vec![]
    } else {
        convert_core_inlines(raw_children)?
    };
    let mut text = text_of(node, "content");
    if text.is_empty() {
        text = generic_plain_text(&children);
    }
    Ok(rst(
        "Paragraph",
        vec![
            ("text", sv(&text)),
            (
                "children",
                Value::Array(if children.is_empty() {
                    text_nodes(&text)
                } else {
                    children
                }),
            ),
        ],
    ))
}

fn core_list(node: &Value, offset: i64) -> Result<Value, String> {
    let ordered = text_of(node, "marker_type") == "ordered";
    let mut items = Vec::new();
    for item in items_of(node, "items") {
        items.push(core_list_item(item, ordered, offset)?);
    }
    if ordered {
        let enumerator = items
            .first()
            .and_then(|first| get(first, "marker"))
            .map(|v| to_s(Some(v)));
        Ok(rst(
            "EnumeratedList",
            vec![
                ("enumerator", sopt(enumerator)),
                ("items", Value::Array(items)),
            ],
        ))
    } else {
        Ok(rst("BulletList", vec![("items", Value::Array(items))]))
    }
}

/// A ListItem's CoreModel children mix inlines (its own text) with attached
/// blocks; the nested_list slot carries a nested list.
fn core_list_item(item: &Value, ordered: bool, offset: i64) -> Result<Value, String> {
    let mut inlines = Vec::new();
    let mut blocks = Vec::new();
    for child in items_of(item, "children") {
        if inline_node(child) {
            inlines.push(child.clone());
        } else {
            blocks.push(child.clone());
        }
    }
    let mut text = text_of(item, "content");
    if text.is_empty() {
        text = generic_plain_text(&inlines);
    }
    let children = if inlines.is_empty() {
        text_nodes(&text)
    } else {
        convert_core_inlines(&inlines)?
    };
    let mut item_blocks = convert_core_blocks(&blocks, offset)?;
    if let Some(nested) = get(item, "nested_list").filter(|v| !v.is_null()) {
        item_blocks.push(core_list(nested, offset)?);
    }
    let marker = {
        let recorded = text_of(item, "marker");
        if recorded.is_empty() {
            if ordered { "1." } else { "-" }.to_string()
        } else {
            recorded
        }
    };
    Ok(rst(
        "ListItem",
        vec![
            ("marker", sv(&marker)),
            ("text", sv(&text)),
            ("children", Value::Array(children)),
            ("blocks", Value::Array(item_blocks)),
        ],
    ))
}

fn inline_node(node: &Value) -> bool {
    matches!(type_of(node), Some("TextContent") | Some("InlineElement")) || is_inline_subclass(node)
}

/// The concrete inline element classes are subclasses of InlineElement in
/// Ruby, so the partition must recognise them too.
fn is_inline_subclass(node: &Value) -> bool {
    let Some(model) = type_of(node) else {
        return false;
    };
    matches!(
        model,
        "BoldElement"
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
            | "InlineElement"
    )
}

fn core_definition_list(node: &Value, offset: i64) -> Result<Value, String> {
    let mut items = Vec::new();
    for item in items_of(node, "items") {
        items.push(rst(
            "DefinitionTerm",
            vec![
                ("text", sv(&text_of(item, "term"))),
                ("children", Value::Array(core_term_children(item)?)),
                ("definitions", Value::Array(core_definition_blocks(item, offset)?)),
            ],
        ));
    }
    Ok(rst("DefinitionList", vec![("items", Value::Array(items))]))
}

/// Typed term/definition children, when the lane carried them, keep inline
/// markup and block structure instead of flattening to the plain strings in
/// `term`/`definitions`.
fn core_term_children(item: &Value) -> Result<Vec<Value>, String> {
    let raw = items_of(item, "term_children");
    let children = if raw.is_empty() {
        vec![]
    } else {
        convert_core_inlines(raw)?
    };
    if children.is_empty() {
        Ok(text_nodes(&text_of(item, "term")))
    } else {
        Ok(children)
    }
}

fn core_definition_blocks(item: &Value, offset: i64) -> Result<Vec<Value>, String> {
    let children = items_of(item, "definition_children");
    if !children.is_empty() && children.iter().all(is_core_block) {
        return Ok(vec![rst(
            "Definition",
            vec![("blocks", Value::Array(convert_core_blocks(children, offset)?))],
        )]);
    }
    let mut out = Vec::new();
    for text in items_of(item, "definitions") {
        let text = to_s(Some(text));
        out.push(rst(
            "Definition",
            vec![("blocks", Value::Array(vec![paragraph_text(&text)]))],
        ));
    }
    Ok(out)
}

/// Whether a CoreModel node is a `Block` subclass (the definition-children
/// test in FromCoreModel).
/// Ruby `node.is_a?(CoreModel::Block)` — the Block subclasses only. The
/// siblings that merely carry `content` (Image, Table, ListBlock,
/// DefinitionList, Footnote, Bibliography, Toc, CommentLine) are `< Base`,
/// not `< Block`, so a content attribute is NOT the test.
fn is_core_block(node: &Value) -> bool {
    matches!(
        type_of(node),
        Some(
            "ParagraphBlock"
                | "LiteralBlock"
                | "SourceBlock"
                | "ListingBlock"
                | "StemBlock"
                | "QuoteBlock"
                | "VerseBlock"
                | "ExampleBlock"
                | "SidebarBlock"
                | "AbstractBlock"
                | "OpenBlock"
                | "AnnotationBlock"
                | "CommentBlock"
                | "PassBlock"
                | "HorizontalRuleBlock"
                | "PartintroBlock"
                | "EmbeddedContent"
                | "FrontmatterBlock"
        )
    )
}

/// Formats differ on whether a block carries its text in `content` or in
/// typed children: prefer the children, fall back to content.
fn block_content(node: &Value, offset: i64) -> Result<Vec<Value>, String> {
    let children = convert_core_blocks(items_of(node, "children"), offset)?;
    if !children.is_empty() {
        return Ok(children);
    }
    let content = text_of(node, "content");
    if ruby_strip(&content).is_empty() {
        return Ok(vec![]);
    }
    Ok(vec![paragraph_text(&content)])
}

fn paragraph_text(text: &str) -> Value {
    rst(
        "Paragraph",
        vec![
            ("text", sv(text)),
            ("children", Value::Array(text_nodes(text))),
        ],
    )
}

fn core_line_block(node: &Value) -> Value {
    let content = text_of(node, "content");
    let lines: Vec<String> = if content.is_empty() {
        items_of(node, "lines")
            .iter()
            .map(|l| to_s(Some(l)))
            .collect()
    } else {
        content.split('\n').map(str::to_string).collect()
    };
    let lines: Vec<Value> = lines
        .iter()
        .map(|text| {
            rst(
                "LineBlockLine",
                vec![
                    ("text", sv(text)),
                    ("children", Value::Array(text_nodes(text))),
                ],
            )
        })
        .collect();
    rst("LineBlock", vec![("lines", Value::Array(lines))])
}

fn core_source_block(node: &Value) -> Value {
    let content = text_of(node, "content");
    let language = text_of(node, "language");
    if language == DOCTEST_LANGUAGE {
        rst("DoctestBlock", vec![("content", sv(&content))])
    } else if language.is_empty() {
        rst("LiteralBlock", vec![("content", sv(&content))])
    } else {
        rst(
            "LiteralBlock",
            vec![
                ("content", sv(&content)),
                ("language", sv(&language)),
                ("directive", sv("code")),
            ],
        )
    }
}

fn core_image(node: &Value) -> Value {
    let mut options = Vec::new();
    for name in ["width", "height"] {
        let value = text_of(node, name);
        if !value.is_empty() {
            options.push(rst(
                "DirectiveOption",
                vec![("name", sv(name)), ("value", sv(&value))],
            ));
        }
    }
    if let Some(alt) = image_alt(node) {
        options.push(rst(
            "DirectiveOption",
            vec![("name", sv("alt")), ("value", sv(&alt))],
        ));
    }
    options.extend(core_image_options(node));
    let caption = text_of(node, "caption");
    rst(
        "Directive",
        vec![
            (
                "name",
                sv(if caption.is_empty() {
                    "image"
                } else {
                    "figure"
                }),
            ),
            ("argument", sv(&text_of(node, "src"))),
            ("options", Value::Array(options)),
            (
                "blocks",
                Value::Array(if caption.is_empty() {
                    vec![]
                } else {
                    vec![paragraph_text(&caption)]
                }),
            ),
        ],
    )
}

fn core_table(node: &Value) -> Value {
    let mut rows = Vec::new();
    let mut header_count = 0i64;
    for row in items_of(node, "rows") {
        let header = truthy(get(row, "header"));
        if header {
            header_count += 1;
        }
        let cells: Vec<Value> = items_of(row, "cells")
            .iter()
            .map(|cell| {
                let text = text_of(cell, "content");
                rst(
                    "TableCell",
                    vec![
                        ("text", sv(&text)),
                        ("children", Value::Array(text_nodes(&text))),
                        (
                            "colspan",
                            json_int({
                                let span = to_i(cell, "colspan");
                                if span == 0 {
                                    1
                                } else {
                                    span
                                }
                            }),
                        ),
                    ],
                )
            })
            .collect();
        rows.push(rst(
            "TableRow",
            vec![
                ("header", Value::Bool(header)),
                ("cells", Value::Array(cells)),
            ],
        ));
    }
    rst(
        "GridTable",
        vec![
            ("rows", Value::Array(rows)),
            ("header_rows", json_int(header_count)),
        ],
    )
}

fn core_bibliography(node: &Value) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for entry in items_of(node, "entries") {
        let anchor = text_of(entry, "anchor_name");
        let ref_text = text_of(entry, "ref_text");
        let text = if ref_text.is_empty() {
            anchor.clone()
        } else {
            ref_text
        };
        out.push(rst(
            "Citation",
            vec![
                ("label", sv(&anchor)),
                ("content", sv(&text)),
                ("children", Value::Array(text_nodes(&text))),
            ],
        ));
    }
    Ok(out)
}

fn core_directive_options(node: &Value) -> Vec<Value> {
    items_of(node, "element_attributes")
        .iter()
        .filter(|attr| !matches!(text_of(attr, "name").as_str(), "directive" | "argument"))
        .map(|attr| {
            rst(
                "DirectiveOption",
                vec![
                    ("name", sv(&text_of(attr, "name"))),
                    ("value", sv(&text_of(attr, "value"))),
                ],
            )
        })
        .collect()
}

/// The authored `:alt:` option. A parsed image keeps the explicit option in
/// element_attributes (to_core_model also derives a default alt from the
/// path); write back only the explicit one, or an alt a caller set to a
/// value different from the path.
fn image_alt(node: &Value) -> Option<String> {
    if let Some(explicit) = items_of(node, "element_attributes")
        .iter()
        .find(|attribute| text_of(attribute, "name") == "alt")
    {
        return get(explicit, "value")
            .filter(|value| !value.is_null())
            .map(|value| to_s(Some(value)));
    }
    let alt = get(node, "alt")?;
    if alt.is_null() {
        return None;
    }
    let alt = to_s(Some(alt));
    if alt == text_of(node, "src") {
        return None;
    }
    Some(alt)
}

/// The image directive options the parse lifted into `element_attributes`
/// because no typed slot of their own exists (`:align:`, a misspelt
/// `:wi—dth:`). Dropped on the way back, the option silently leaves the
/// document and the image re-parses with fewer attributes than it was read
/// with (ceradoc/ceradoc-ruby#731). The options a typed slot carries are
/// written by that slot instead.
fn core_image_options(node: &Value) -> Vec<Value> {
    items_of(node, "element_attributes")
        .iter()
        .filter(|attr| {
            !matches!(
                text_of(attr, "name").as_str(),
                "width" | "height" | "alt" | "caption"
            )
        })
        .map(|attr| {
            rst(
                "DirectiveOption",
                vec![
                    ("name", sv(&text_of(attr, "name"))),
                    ("value", sv(&text_of(attr, "value"))),
                ],
            )
        })
        .collect()
}

fn attribute_value(node: &Value, name: &str) -> Option<String> {
    items_of(node, "element_attributes")
        .iter()
        .find(|attr| text_of(attr, "name") == name)
        .map(|attr| text_of(attr, "value"))
}

// ---- FromCoreModel inlines ----

fn convert_core_inlines(nodes: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        if let Value::String(text) = node {
            out.extend(text_nodes(text));
            continue;
        }
        let hook = core_inline_hook(node);
        let Some(model) = hook else {
            // A class the correspondence table does not cover keeps its
            // plain-text fallback: inline content carries nodes from every
            // other lane (an Image, a Callout), and the text is all RST can
            // say about them.
            out.extend(text_nodes(&generic_plain_text(std::slice::from_ref(node))));
            continue;
        };
        out.extend(convert_core_inline(model, node)?);
    }
    Ok(out)
}

/// The inline dispatch: the `type` short name IS the class the table keys on.
fn core_inline_hook(node: &Value) -> Option<&'static str> {
    match type_of(node)? {
        "TextContent" => Some("TextContent"),
        "BoldElement" => Some("BoldElement"),
        "ItalicElement" => Some("ItalicElement"),
        "MonospaceElement" => Some("MonospaceElement"),
        "LinkElement" => Some("LinkElement"),
        "CrossReferenceElement" => Some("CrossReferenceElement"),
        "FootnoteElement" => Some("FootnoteElement"),
        "SpanElement" => Some("SpanElement"),
        "StemElement" => Some("StemElement"),
        "RawInlineElement" => Some("RawInlineElement"),
        "HardLineBreakElement" | "LineBreakElement" => Some("LineBreak"),
        // The remaining inline classes resolve to the generic InlineElement
        // entry through the ancestor walk.
        "UnderlineElement"
        | "StrikethroughElement"
        | "SubscriptElement"
        | "SuperscriptElement"
        | "HighlightElement"
        | "CitationElement"
        | "TextElement"
        | "TermElement"
        | "InlineElement" => Some("InlineElement"),
        _ => None,
    }
}

fn convert_core_inline(model: &str, node: &Value) -> Result<Vec<Value>, String> {
    match model {
        "TextContent" => Ok(text_nodes(&text_of(node, "text"))),
        "BoldElement" => Ok(vec![rst(
            "Strong",
            vec![("children", Value::Array(inline_children(node)?))],
        )]),
        "ItalicElement" => Ok(vec![rst(
            "Emphasis",
            vec![("children", Value::Array(inline_children(node)?))],
        )]),
        "MonospaceElement" => Ok(vec![rst(
            "Literal",
            vec![("text", sv(&inline_text(node)?))],
        )]),
        "LinkElement" => {
            let text = inline_text(node)?;
            Ok(vec![rst(
                "Reference",
                vec![
                    ("text", sv(&text)),
                    ("target", sv(&text_of(node, "target"))),
                    ("children", Value::Array(text_nodes(&text))),
                ],
            )])
        }
        "CrossReferenceElement" => core_cross_reference(node),
        "FootnoteElement" => {
            let label = {
                let target = text_of(node, "target");
                if target.is_empty() {
                    text_of(node, "id")
                } else {
                    target
                }
            };
            Ok(vec![rst("FootnoteReference", vec![("label", sv(&label))])])
        }
        "SpanElement" => Ok(vec![core_span(node)?]),
        "StemElement" => {
            let content = text_of(node, "content");
            Ok(vec![rst(
                "InterpretedText",
                vec![
                    ("role", sv("math")),
                    ("text", sv(&content)),
                    ("children", Value::Array(text_nodes(&content))),
                ],
            )])
        }
        "RawInlineElement" => Ok(text_nodes(&text_of(node, "content"))),
        "LineBreak" => Ok(text_nodes(" ")),
        "InlineElement" => Ok(text_nodes(&inline_text(node)?)),
        other => Err(format!("no RST mapping for {other}")),
    }
}

/// An interpreted-text role survives the hub as a `role` element attribute, a
/// substitution as a `substitution` one — both are typed ElementAttribute
/// entries.
fn core_span(node: &Value) -> Result<Value, String> {
    let text = inline_text(node)?;
    match span_attribute(node, "substitution") {
        Some(name) => Ok(rst("SubstitutionReference", vec![("name", sv(&name))])),
        None => {
            let role = span_attribute(node, "role").unwrap_or_default();
            Ok(rst(
                "InterpretedText",
                vec![
                    ("role", sv(&role)),
                    ("text", sv(&text)),
                    ("children", Value::Array(text_nodes(&text))),
                ],
            ))
        }
    }
}

/// A cross-reference comes back as whichever RST construct it was: an
/// interpreted-text role when the role travelled with it, a citation reference
/// when it carries a named argument, and a hyperlink phrase reference
/// otherwise.
fn core_cross_reference(node: &Value) -> Result<Vec<Value>, String> {
    let target = text_of(node, "target");
    if let Some(role) = span_attribute(node, "role") {
        return Ok(vec![rst(
            "InterpretedText",
            vec![
                ("role", sv(&role)),
                ("text", sv(&target)),
                ("children", Value::Array(text_nodes(&target))),
            ],
        )]);
    }
    if items_of(node, "reference_args").is_empty() {
        Ok(vec![rst(
            "Reference",
            vec![
                ("text", sv(&target)),
                ("children", Value::Array(text_nodes(&target))),
            ],
        )])
    } else {
        Ok(vec![rst("CitationReference", vec![("label", sv(&target))])])
    }
}

fn span_attribute(node: &Value, name: &str) -> Option<String> {
    attribute_value(node, name).filter(|v| !v.is_empty())
}

fn inline_text(node: &Value) -> Result<String, String> {
    let content = text_of(node, "content");
    if content.is_empty() {
        Ok(generic_plain_text(items_of(node, "children")))
    } else {
        Ok(content)
    }
}

fn inline_children(node: &Value) -> Result<Vec<Value>, String> {
    let children = convert_core_inlines(items_of(node, "children"))?;
    if children.is_empty() {
        Ok(text_nodes(&inline_text(node)?))
    } else {
        Ok(children)
    }
}

/// Flattens inline nodes to plain text — Ruby `FromCoreModel#plain_text`,
/// whose walk is class-attribute-driven rather than an explicit case list:
/// a node that declares a `content` attribute contributes it, anything else
/// contributes its children. The same walk therefore reads CoreModel nodes
/// and already-converted RST nodes (the `paragraph` fallback calls it on
/// both), so the layer is resolved per node.
fn generic_plain_text(nodes: &[Value]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Value::String(text) => out.push_str(text),
            Value::Null => {}
            _ => out.push_str(&generic_plain_text_node(node)),
        }
    }
    out
}

fn generic_plain_text_node(node: &Value) -> String {
    match type_of(node) {
        Some("TextContent") => text_of(node, "text"),
        Some("LinkElement") => text_of(node, "content"),
        Some("Image") => text_of(node, "alt"),
        Some(_) if is_inline_subclass(node) => {
            let content = text_of(node, "content");
            if content.is_empty() {
                generic_plain_text(items_of(node, "children"))
            } else {
                content
            }
        }
        // `node.class.attributes.key?(:content)`: only a class that declares
        // the attribute may be read for it. An RST node resolves against the
        // RST layer, so e.g. `RawBlock` contributes its content while `Text`
        // contributes nothing and walks its (empty) children.
        Some(model) => {
            if declares_content(model) {
                text_of(node, "content")
            } else {
                generic_plain_text(items_of(node, "children"))
            }
        }
        None => String::new(),
    }
}

fn declares_content(model: &str) -> bool {
    wire::has_attr("rst", model, "content") || wire::has_attr("core", model, "content")
}
