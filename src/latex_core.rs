//! LaTeX format-model JSON <-> CoreModel hub JSON transforms.
//!
//! The Rust port of the Ruby LaTeX spokes:
//! `Ceradoc::Latex::Transform::ToCoreModel` (LaTeX format model -> CoreModel
//! hub) and `Ceradoc::Latex::Transform::FromCoreModel` (CoreModel hub ->
//! LaTeX format model).
//!
//! Dispatch is on the model class through the correspondence table
//! `ceradoc/grammar/ceradoc-latex.correspondences.yml`: there is no element
//! `type` string to compare, so an unmodelled element cannot slip through as
//! an untyped node — it is an `Err`.

use serde_json::{Map, Value};
use std::sync::OnceLock;

use crate::wire;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// The embedded LaTeX artifact's engine, loaded once (the batch lane's
/// LaTeX engine).
pub(crate) fn embedded_engine() -> Result<&'static crate::Engine, String> {
    static EMBEDDED: OnceLock<Result<crate::Engine, String>> = OnceLock::new();
    match EMBEDDED.get_or_init(|| crate::Engine::new(crate::LATEX_ARTIFACT)) {
        Ok(engine) => Ok(engine),
        Err(err) => Err(err.clone()),
    }
}

/// Transform a LaTeX format-model `Document` into the CoreModel hub JSON.
pub fn latex_to_core(format_model: &Value) -> Result<Value, String> {
    let mut root = core(
        "DocumentElement",
        vec![
            ("title", sopt(metadata_title(format_model))),
            ("children", Value::Array(vec![])),
        ],
    );
    add_metadata(&mut root, format_model)?;

    // The sectioning hook opens a nesting level, so the attachment point is
    // the child-index path of the innermost open section — one tree, mutated
    // in place, exactly as the Ruby stack of live node references does.
    let mut stack: Vec<(i64, Vec<usize>)> = vec![(0, vec![])];
    for block in items_of(format_model, "blocks") {
        let Some(converted) = dispatch_block(block, Some(&mut stack), &mut root)? else {
            continue;
        };
        let path = stack.last().expect("stack is never empty").1.clone();
        let children = children_mut(&mut root, &path).expect("path addresses the open parent");
        children.extend(converted);
    }
    Ok(root)
}

/// The `children` array at a child-index path from the document root.
fn children_mut<'a>(root: &'a mut Value, path: &[usize]) -> Option<&'a mut Vec<Value>> {
    let mut node = root;
    for index in path {
        node = node
            .get_mut("children")?
            .as_array_mut()?
            .get_mut(*index)?;
    }
    node.get_mut("children")?.as_array_mut()
}

/// Transform a CoreModel hub JSON value into the LaTeX format-model JSON
/// value (Ruby `FromCoreModel`).
pub fn latex_from_core(core_model: &Value) -> Result<Value, String> {
    // Historical behaviour for a non-document root: read it as a document
    // frame (its metadata and children become the document).
    document_from(core_model)
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

/// CoreModel::Metadata keys for the LaTeX document declarations CoreModel has
/// no typed slot of its own for. Declared once: both transform directions
/// read this table, so a key can never be misspelled at one end and silently
/// dropped at the other.
const METADATA_KEYS: [(&str, &str); 3] = [
    ("author", "latex-author"),
    ("date", "latex-date"),
    ("document_class", "latex-documentclass"),
];

/// Single-column alignment letters a `tabular` preamble uses, and the
/// CoreModel alignment name each one means.
const COLUMN_ALIGNMENTS: [(&str, &str); 3] = [("l", "left"), ("c", "center"), ("r", "right")];

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn type_of(v: &Value) -> Option<&str> {
    get(v, "type").and_then(Value::as_str)
}

fn core_type(v: &Value) -> Option<&str> {
    type_of(v)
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

/// The LaTeX layer's wire key is `type`, not `model`, so the same
/// materializer applies with the layer swapped.
fn latex(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    wire::materialize("latex", model, &map)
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

// ===========================================================================
// ToCoreModel — LaTeX format model -> CoreModel
// ===========================================================================

fn metadata_title(document: &Value) -> Option<String> {
    get(document, "metadata").and_then(|m| opt_scalar(m, "title"))
}

fn add_metadata(root: &mut Value, document: &Value) -> Result<(), String> {
    let Some(metadata) = get(document, "metadata") else {
        return Ok(());
    };
    if metadata.is_null() {
        return Ok(());
    }
    let mut entries = Vec::new();
    for (attribute, key) in METADATA_KEYS {
        if let Some(value) = opt_scalar(metadata, attribute) {
            entries.push(core(
                "MetadataEntry",
                vec![("key", sv(key)), ("value", sv(&value))],
            ));
        }
    }
    if !entries.is_empty() {
        set_key(
            root,
            "attributes",
            core("Metadata", vec![("entries", Value::Array(entries))]),
        );
    }
    Ok(())
}

fn dispatch_block(
    block: &Value,
    stack: Option<&mut Vec<(i64, Vec<usize>)>>,
    root: &mut Value,
) -> Result<Option<Vec<Value>>, String> {
    match type_of(block) {
        Some("Section") => {
            convert_section(block, stack, root)?;
            Ok(None)
        }
        Some("Paragraph") => Ok(Some(vec![convert_paragraph(block)?])),
        Some("QuoteBlock") => Ok(Some(vec![core(
            "QuoteBlock",
            vec![(
                "children",
                Value::Array(convert_blocks(items_of(block, "blocks"))?),
            )],
        )])),
        Some("Verbatim") => Ok(Some(vec![core(
            "SourceBlock",
            vec![
                ("content", sv(&text_of(block, "content"))),
                ("language", sopt(opt_scalar(block, "language"))),
            ],
        )])),
        Some("MathBlock") => Ok(Some(vec![core(
            "StemBlock",
            vec![
                ("content", sv(&text_of(block, "content"))),
                (
                    "language",
                    sv(&opt_scalar(block, "language").unwrap_or_else(|| "latex".to_string())),
                ),
            ],
        )])),
        Some("Figure") => Ok(Some(apply_figure_caption(
            convert_blocks(items_of(block, "blocks"))?,
            get(block, "caption").filter(|c| !c.is_null()),
            opt_scalar(block, "label"),
        ))),
        Some("Environment") => Ok(Some(convert_blocks(items_of(block, "blocks"))?)),
        // The parser's RawEnvironment content is the exact source span
        // between the opening tag and `\end{…}`, so the delimiters are
        // restored without adding whitespace the author did not write.
        Some("RawEnvironment") => {
            let name = text_of(block, "name");
            Ok(Some(vec![core(
                "PassBlock",
                vec![(
                    "content",
                    sv(&format!(
                        "\\begin{{{name}}}{}\\end{{{name}}}",
                        text_of(block, "content")
                    )),
                )],
            )]))
        }
        Some("RawBlock") => Ok(Some(vec![core(
            "PassBlock",
            vec![("content", sv(&text_of(block, "content")))],
        )])),
        Some("OrderedList") | Some("UnorderedList") => {
            Ok(Some(vec![convert_list(block)?]))
        }
        Some("DescriptionList") => Ok(Some(vec![convert_description_list(block)?])),
        Some("Image") => Ok(Some(vec![convert_image(block)?])),
        Some("Table") => Ok(Some(vec![convert_table(block)?])),
        Some(other) => Err(format!("unmodelled LaTeX block: {other}")),
        None => Err(format!(
            "unmodelled LaTeX block: {}",
            summarize(block)
        )),
    }
}

fn convert_blocks(blocks: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for block in blocks {
        // A nested container has no sectioning context to open, exactly as
        // the Ruby hook's `stack: nil` guard refuses one.
        if let Some(converted) = dispatch_block(block, None, &mut Value::Null)? {
            out.extend(converted);
        }
    }
    Ok(out)
}

/// Sectioning commands open a nesting level: pop the stack to the new
/// parent, attach the section there and push the new level.
fn convert_section(
    block: &Value,
    stack: Option<&mut Vec<(i64, Vec<usize>)>>,
    root: &mut Value,
) -> Result<(), String> {
    let Some(stack) = stack else {
        return Err("unmodelled LaTeX block: Section".to_string());
    };
    let mut level = match get(block, "level") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    if level <= 0 {
        level = 1;
    }
    while stack.len() > 1 && stack.last().expect("non-empty").0 >= level {
        stack.pop();
    }
    let section = core(
        "SectionElement",
        vec![
            ("level", Value::Number(serde_json::Number::from(level))),
            ("title", sv(&plain_text(items_of(block, "inlines")))),
            ("id", sopt(opt_scalar(block, "label"))),
            ("children", Value::Array(vec![])),
        ],
    );
    let parent_path = stack.last().expect("stack is never empty").1.clone();
    let children = children_mut(root, &parent_path).expect("path addresses the open parent");
    let index = children.len();
    children.push(section);
    let mut path = parent_path;
    path.push(index);
    stack.push((level, path));
    Ok(())
}

fn convert_paragraph(block: &Value) -> Result<Value, String> {
    let inlines = items_of(block, "inlines");
    Ok(core(
        "ParagraphBlock",
        vec![
            ("content", sv(&ruby_strip(&plain_text(inlines)))),
            ("children", Value::Array(convert_inlines(inlines)?)),
        ],
    ))
}

fn convert_list(block: &Value) -> Result<Value, String> {
    let marker_type = if type_of(block) == Some("OrderedList") {
        "ordered"
    } else {
        "unordered"
    };
    let mut items = Vec::new();
    for item in items_of(block, "items") {
        items.push(convert_list_item(item)?);
    }
    Ok(core(
        "ListBlock",
        vec![
            ("marker_type", sv(marker_type)),
            ("items", Value::Array(items)),
        ],
    ))
}

/// A `\item` holds its own prose plus any blocks attached to it. A nested
/// list environment goes to the canonical `nested_list` slot every other
/// lane reads and the engine renders; the remaining blocks stay its children.
fn convert_list_item(item: &Value) -> Result<Value, String> {
    let blocks = items_of(item, "blocks");
    let nested = blocks.iter().find(|block| list_block_p(block));
    let remaining: Vec<Value> = match nested {
        Some(nested) => blocks
            .iter()
            .filter(|block| !std::ptr::eq(*block, nested))
            .cloned()
            .collect(),
        None => blocks.to_vec(),
    };
    let nested_list = match nested {
        Some(nested) => Some(convert_list(nested)?),
        None => None,
    };
    let marker = opt_scalar(item, "label");

    if remaining.iter().all(|block| type_of(block) == Some("Paragraph")) {
        let inlines: Vec<Value> = remaining
            .iter()
            .flat_map(|block| items_of(block, "inlines").iter().cloned())
            .collect();
        Ok(core(
            "ListItem",
            vec![
                ("content", sv(&ruby_strip(&plain_text(&inlines)))),
                ("marker", sopt(marker)),
                ("children", Value::Array(convert_inlines(&inlines)?)),
                ("nested_list", nested_list.unwrap_or(Value::Null)),
            ],
        ))
    } else {
        Ok(core(
            "ListItem",
            vec![
                ("content", sv(&item_text(&remaining))),
                ("marker", sopt(marker)),
                ("children", Value::Array(convert_blocks(&remaining)?)),
                ("nested_list", nested_list.unwrap_or(Value::Null)),
            ],
        ))
    }
}

fn list_block_p(block: &Value) -> bool {
    matches!(type_of(block), Some("OrderedList") | Some("UnorderedList"))
}

/// A description environment is a definition list: the `\item[Term]` label
/// is the term and the item body is the definition.
fn convert_description_list(block: &Value) -> Result<Value, String> {
    let mut items = Vec::new();
    for item in items_of(block, "items") {
        let label = opt_scalar(item, "label");
        let terms = match &label {
            Some(label) if !label.is_empty() => Value::Array(vec![sv(label)]),
            _ => Value::Array(vec![]),
        };
        items.push(core(
            "DefinitionItem",
            vec![
                ("term", sopt(label)),
                ("terms", terms),
                (
                    "definitions",
                    Value::Array(
                        definition_texts(items_of(item, "blocks"))?
                            .into_iter()
                            .map(|d| sv(&d))
                            .collect(),
                    ),
                ),
            ],
        ));
    }
    Ok(core(
        "DefinitionList",
        vec![("items", Value::Array(items))],
    ))
}

/// One definition per paragraph block; a non-paragraph body (a quote, a
/// nested list) contributes its flat text as one definition.
fn definition_texts(blocks: &[Value]) -> Result<Vec<String>, String> {
    if !blocks.iter().all(|block| type_of(block) == Some("Paragraph")) {
        return Ok(vec![ruby_strip(&item_text(blocks))]);
    }
    Ok(blocks
        .iter()
        .map(|block| ruby_strip(&plain_text(items_of(block, "inlines"))))
        .collect())
}

fn convert_image(block: &Value) -> Result<Value, String> {
    let src = opt_scalar(block, "src");
    let alt = opt_scalar(block, "alt");
    let id = opt_scalar(block, "label");
    let mut value = core(
        "Image",
        vec![
            ("src", sopt(src.clone())),
            ("alt", sopt(alt.clone())),
            ("caption", sopt(caption_text(get(block, "caption"))?)),
            ("id", sopt(id.clone())),
        ],
    );
    let edges = crate::md_transform::derive_selagraph_image_edges(
        src.as_deref(),
        alt.as_deref(),
        id.as_deref(),
    );
    if !edges.is_empty() {
        set_key(&mut value, "edges", Value::Array(edges));
    }
    Ok(value)
}

fn apply_figure_caption(
    converted: Vec<Value>,
    caption: Option<&Value>,
    label: Option<String>,
) -> Vec<Value> {
    let Some(caption) = caption else {
        return converted;
    };
    let caption = caption_text(Some(caption)).unwrap_or_default().unwrap_or_default();
    let mut result = converted;
    let images: Vec<usize> = result
        .iter()
        .enumerate()
        .filter(|(_, node)| type_of(node) == Some("Image"))
        .map(|(index, _)| index)
        .collect();
    if images.is_empty() {
        result.push(core(
            "ParagraphBlock",
            vec![("content", sv(&caption))],
        ));
    } else {
        for index in images {
            let mut image = result[index].clone();
            if text_of(&image, "caption").is_empty() {
                set_key(&mut image, "caption", sv(&caption));
            }
            if let Some(label) = &label {
                if get(&image, "id").is_none() || get(&image, "id").is_some_and(Value::is_null) {
                    set_key(&mut image, "id", sv(label));
                    // `CoreModel::Image#derive_edge` reads the id, so the
                    // edge is re-derived once the label has landed on it.
                    let edges = crate::md_transform::derive_selagraph_image_edges(
                        opt_scalar(&image, "src").as_deref(),
                        opt_scalar(&image, "alt").as_deref(),
                        opt_scalar(&image, "id").as_deref(),
                    );
                    set_key(&mut image, "edges", Value::Array(edges));
                }
            }
            result[index] = image;
        }
    }
    result
}

fn caption_text(caption: Option<&Value>) -> Result<Option<String>, String> {
    match caption {
        None => Ok(None),
        Some(caption) => Ok(Some(plain_text(items_of(caption, "inlines")))),
    }
}

fn convert_table(block: &Value) -> Result<Value, String> {
    let mut rows = Vec::new();
    for row in items_of(block, "rows") {
        let mut cells = Vec::new();
        for cell in items_of(row, "cells") {
            cells.push(convert_table_cell(cell)?);
        }
        rows.push(core("TableRow", vec![("cells", Value::Array(cells))]));
    }
    let columns: Vec<Value> = text_of(block, "columns")
        .chars()
        .map(|c| sv(&c.to_string()))
        .collect();
    Ok(core(
        "Table",
        vec![
            ("rows", Value::Array(rows)),
            ("cols", Value::Array(columns)),
        ],
    ))
}

/// A `\multicolumn{span}{spec}{content}` cell becomes a CoreModel cell
/// carrying its typed `colspan` and the alignment the column spec names, so
/// the span is a table property rather than raw text.
fn convert_table_cell(cell: &Value) -> Result<Value, String> {
    let inlines = items_of(cell, "inlines");
    let multi = inlines.iter().find(|inline| type_of(inline) == Some("Multicolumn"));
    match multi {
        Some(multi) => {
            let children = items_of(multi, "children");
            let colspan = match get(multi, "colspan") {
                Some(Value::Number(n)) => Some(n.as_u64().unwrap_or(0) as u32),
                Some(Value::String(s)) => s.parse().ok(),
                _ => None,
            };
            Ok(core(
                "TableCell",
                vec![
                    ("content", sv(&ruby_strip(&plain_text(children)))),
                    ("children", Value::Array(convert_inlines(children)?)),
                    (
                        "colspan",
                        colspan.map(Value::from).unwrap_or(Value::Null),
                    ),
                    (
                        "alignment",
                        sopt(column_alignment(&text_of(multi, "column_spec"))),
                    ),
                ],
            ))
        }
        None => Ok(core(
            "TableCell",
            vec![
                ("content", sv(&ruby_strip(&plain_text(inlines)))),
                ("children", Value::Array(convert_inlines(inlines)?)),
            ],
        )),
    }
}

fn column_alignment(spec: &str) -> Option<String> {
    let column = spec
        .chars()
        .find(|c| COLUMN_ALIGNMENTS.iter().any(|(letter, _)| letter == &c.to_string()))?;
    COLUMN_ALIGNMENTS
        .iter()
        .find(|(letter, _)| *letter == column.to_string())
        .map(|(_, name)| name.to_string())
}

// ---- inline ----

fn convert_inlines(inlines: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for inline in inlines {
        out.push(convert_inline(inline)?);
    }
    Ok(out)
}

fn convert_inline(inline: &Value) -> Result<Value, String> {
    match type_of(inline) {
        Some("Text") => Ok(text_content(&text_of(inline, "content"))),
        Some("Bold") => styled_inline("BoldElement", inline),
        Some("Italic") => styled_inline("ItalicElement", inline),
        Some("Monospace") => styled_inline("MonospaceElement", inline),
        Some("Underline") => styled_inline("UnderlineElement", inline),
        Some("Strikethrough") => styled_inline("StrikethroughElement", inline),
        // Small caps travels as a role-tagged span: the span name is the
        // format-neutral slot, the role attribute is what lets the LaTeX lane
        // write `\textsc` back instead of flat text.
        Some("Smallcaps") => {
            let children = items_of(inline, "children");
            Ok(core(
                "SpanElement",
                vec![
                    ("content", sv(&plain_text(children))),
                    ("children", Value::Array(convert_inlines(children)?)),
                    (
                        "element_attributes",
                        Value::Array(vec![core(
                            "ElementAttribute",
                            vec![("name", sv("role")), ("value", sv("smallcaps"))],
                        )]),
                    ),
                ],
            ))
        }
        Some("CrossReference") => {
            let target = text_of(inline, "target");
            let mut value = core(
                "CrossReferenceElement",
                vec![("target", sv(&target)), ("content", sv(&target))],
            );
            let edges =
                crate::md_transform::derive_selagraph_xref_edges(&target, None);
            set_key(&mut value, "edges", Value::Array(edges));
            Ok(value)
        }
        // A citation is its own typed node, not a cross-reference: landing it
        // on CrossReferenceElement is what returned `\cite{key}` from the hub
        // as `\ref{key}` (#615).
        Some("Citation") => {
            let target = text_of(inline, "target");
            let locator = opt_scalar(inline, "locator");
            let keys: Vec<String> = target
                .split(',')
                .map(ruby_strip)
                .filter(|key| !key.is_empty())
                .collect();
            let mut value = core(
                "CitationElement",
                vec![
                    (
                        "keys",
                        Value::Array(keys.iter().map(|k| sv(k)).collect()),
                    ),
                    ("locator", sopt(locator.clone())),
                    ("content", sv(&target)),
                ],
            );
            let edges = crate::md_transform::derive_citation_edges(&keys, locator.as_deref());
            if !edges.is_empty() {
                set_key(&mut value, "edges", Value::Array(edges));
            }
            Ok(value)
        }
        Some("Link") => {
            // `\url{…}` has no labelled run: its own target is the text.
            let children = items_of(inline, "children");
            let mut text = plain_text(children);
            let target = text_of(inline, "target");
            if text.is_empty() {
                text = target.clone();
            }
            let mut value = core(
                "LinkElement",
                vec![
                    ("target", sv(&target)),
                    ("content", sv(&text)),
                    ("children", Value::Array(convert_inlines(children)?)),
                ],
            );
            let edges =
                crate::md_transform::derive_selagraph_link_edges(&target, &text);
            if !edges.is_empty() {
                set_key(&mut value, "edges", Value::Array(edges));
            }
            Ok(value)
        }
        Some("InlineMath") => Ok(core(
            "StemElement",
            vec![
                ("content", sv(&text_of(inline, "content"))),
                ("stem_type", sv("LaTeX")),
            ],
        )),
        // A `\multicolumn` outside a table grid has no span to apply; its
        // content still reaches the hub as a plain span.
        Some("Multicolumn") => Ok(core(
            "SpanElement",
            vec![("content", sv(&plain_text(items_of(inline, "children"))))],
        )),
        Some("Footnote") => {
            let text = plain_text(items_of(inline, "children"));
            Ok(core(
                "Footnote",
                vec![
                    ("content", sv(&text)),
                    ("inline_content", Value::Array(vec![sv(&text)])),
                ],
            ))
        }
        Some("LineBreak") => Ok(core("HardLineBreakElement", vec![])),
        Some("RawInline") => Ok(core(
            "RawInlineElement",
            vec![("content", sv(&text_of(inline, "content")))],
        )),
        Some(other) => Err(format!("unmodelled LaTeX inline: {other}")),
        None => Err(format!(
            "unmodelled LaTeX inline: {}",
            summarize(inline)
        )),
    }
}

/// A CoreModel inline carries its flat text in `content` — the field every
/// lane's renderer reads — and its structured run in `children` for the lanes
/// that can express one.
fn styled_inline(model: &str, node: &Value) -> Result<Value, String> {
    let children = items_of(node, "children");
    Ok(core(
        model,
        vec![
            ("content", sv(&plain_text(children))),
            ("children", Value::Array(convert_inlines(children)?)),
        ],
    ))
}

/// Flat text of an inline run — the rendering every CoreModel string
/// attribute needs.
fn plain_text(inlines: &[Value]) -> String {
    let mut out = String::new();
    for inline in inlines {
        out.push_str(&match type_of(inline) {
            Some("Text") | Some("RawInline") => text_of(inline, "content"),
            Some("InlineMath") => format!("${}$", text_of(inline, "content")),
            Some("CrossReference") | Some("Citation") => text_of(inline, "target"),
            Some("Link") => {
                let child = plain_text(items_of(inline, "children"));
                if child.is_empty() {
                    text_of(inline, "target")
                } else {
                    child
                }
            }
            Some("LineBreak") => "\n".to_string(),
            _ => plain_text(items_of(inline, "children")),
        });
    }
    out
}

/// Flat text of an item's attached blocks — the rendering `ListItem#content`
/// needs. A block container contributes the text of its own blocks rather
/// than a `content` it does not have (#626).
fn item_text(blocks: &[Value]) -> String {
    let mut out = String::new();
    for block in blocks {
        out.push_str(&match type_of(block) {
            Some("Paragraph") => plain_text(items_of(block, "inlines")),
            Some("BlockContainer") => item_text(items_of(block, "blocks")),
            Some("Verbatim") | Some("MathBlock") | Some("RawBlock")
            | Some("RawEnvironment") => text_of(block, "content"),
            _ => String::new(),
        });
    }
    out
}

// ===========================================================================
// FromCoreModel — CoreModel -> LaTeX format model
// ===========================================================================

fn document_from(core_model: &Value) -> Result<Value, String> {
    let mut pairs: Vec<(&str, Value)> = vec![(
        "blocks",
        Value::Array(convert_nodes(items_of(core_model, "children"))?),
    )];
    let metadata = convert_metadata(core_model);
    if metadata.is_object() {
        pairs.insert(0, ("metadata", metadata));
    }
    Ok(latex("Document", pairs))
}

fn convert_metadata(core_model: &Value) -> Value {
    let mut pairs: Vec<(&str, Value)> = vec![("title", sopt(opt_scalar(core_model, "title")))];
    if let Some(metadata) = get(core_model, "attributes") {
        if type_of(metadata) == Some("Metadata") {
            for (attribute, key) in METADATA_KEYS {
                if let Some(value) = items_of(metadata, "entries")
                    .iter()
                    .find(|entry| text_of(entry, "key") == key)
                    .and_then(|entry| opt_scalar(entry, "value"))
                {
                    pairs.push((attribute, sv(&value)));
                }
            }
        }
    }
    latex("Metadata", pairs)
}

/// CoreModel inline run -> LaTeX inline model. `String` children are flat
/// text from a lane that carries no structured run.
fn convert_core_inlines(nodes: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        if let Value::String(text) = node {
            out.push(latex_text(text));
        } else {
            out.extend(convert_node_inline(node)?);
        }
    }
    Ok(out)
}

/// The `inline: true` dispatch the correspondence hooks for inlines receive.
fn convert_node_inline(node: &Value) -> Result<Vec<Value>, String> {
    if core_type(node) == Some("TextContent") {
        return Ok(vec![latex_text(&text_of(node, "text"))]);
    }
    convert_node(node)
}

fn convert_nodes(nodes: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        out.extend(convert_node(node)?);
    }
    Ok(out)
}

fn convert_node(node: &Value) -> Result<Vec<Value>, String> {
    match core_type(node) {
        Some("SectionElement") => {
            let title = text_of(node, "title");
            let mut out = vec![latex(
                "Section",
                vec![
                    (
                        "level",
                        get(node, "level").cloned().unwrap_or(Value::Null),
                    ),
                    ("label", sopt(opt_scalar(node, "id"))),
                    ("inlines", Value::Array(vec![latex_text(&title)])),
                ],
            )];
            out.extend(convert_nodes(items_of(node, "children"))?);
            Ok(out)
        }
        Some("ParagraphBlock") => Ok(vec![latex(
            "Paragraph",
            vec![(
                "inlines",
                Value::Array(convert_core_inlines(items_of(node, "children"))?),
            )],
        )]),
        Some("QuoteBlock") => Ok(vec![latex(
            "QuoteBlock",
            vec![(
                "blocks",
                Value::Array(convert_nodes(items_of(node, "children"))?),
            )],
        )]),
        Some("SourceBlock") => Ok(vec![latex(
            "Verbatim",
            vec![
                ("content", sv(&text_of(node, "content"))),
                ("language", sopt(opt_scalar(node, "language"))),
            ],
        )]),
        Some("StemBlock") => Ok(vec![latex(
            "MathBlock",
            vec![
                ("content", sv(&text_of(node, "content"))),
                ("language", sopt(opt_scalar(node, "language"))),
            ],
        )]),
        Some("DefinitionList") => {
            let mut items = Vec::new();
            for item in items_of(node, "items") {
                let blocks: Vec<Value> = items_of(item, "definitions")
                    .iter()
                    .map(|definition| {
                        latex(
                            "Paragraph",
                            vec![(
                                "inlines",
                                Value::Array(vec![latex_text(&to_s(Some(definition)))]),
                            )],
                        )
                    })
                    .collect();
                items.push(latex(
                    "ListItem",
                    vec![
                        ("label", sopt(opt_scalar(item, "term"))),
                        ("blocks", Value::Array(blocks)),
                    ],
                ));
            }
            Ok(vec![latex(
                "DescriptionList",
                vec![("items", Value::Array(items))],
            )])
        }
        // A generic CoreModel::Block carries no structure beyond its text, so
        // it becomes a paragraph — never a fake table or a typed node whose
        // shape the source did not have.
        Some("Block") => {
            let content = text_of(node, "content");
            if content.is_empty() {
                return Ok(vec![]);
            }
            Ok(vec![latex(
                "Paragraph",
                vec![("inlines", Value::Array(vec![latex_text(&content)]))],
            )])
        }
        // A PassBlock is passthrough source: its content reaches the
        // serializer verbatim as a raw block, never reread as prose (#633).
        Some("PassBlock") => Ok(vec![latex(
            "RawBlock",
            vec![("content", sv(&text_of(node, "content")))],
        )]),
        Some("Image") => Ok(vec![latex(
            "Image",
            vec![
                ("src", sopt(opt_scalar(node, "src"))),
                ("alt", sopt(opt_scalar(node, "alt"))),
                ("caption", caption_from(node)),
                ("label", sopt(opt_scalar(node, "id"))),
            ],
        )]),
        Some("Table") => {
            let mut rows = Vec::new();
            for row in items_of(node, "rows") {
                let mut cells = Vec::new();
                for cell in items_of(row, "cells") {
                    cells.push(convert_table_cell_from_core(cell)?);
                }
                rows.push(latex("TableRow", vec![("cells", Value::Array(cells))]));
            }
            let columns: String = items_of(node, "cols")
                .iter()
                .map(|c| to_s(Some(c)))
                .collect();
            // `convert_table` returns the table directly, not an array.
            return Ok(vec![latex(
                "Table",
                vec![
                    ("rows", Value::Array(rows)),
                    ("columns", sv(&columns)),
                ],
            )]);
        }
        Some("StructuralElement") => convert_nodes(items_of(node, "children")),
        Some("TextContent") => Ok(vec![latex(
            "Paragraph",
            vec![("inlines", Value::Array(vec![latex_text(&text_of(node, "text"))]))],
        )]),
        Some("ListBlock") => Ok(vec![convert_list_from_core(node)?]),
        Some("SpanElement") => {
            if smallcaps_span_p(node) {
                Ok(vec![latex(
                    "Smallcaps",
                    vec![("children", Value::Array(inline_children(node)?))],
                )])
            } else {
                Ok(vec![latex_text(&text_of(node, "content"))])
            }
        }
        Some("BoldElement") => Ok(vec![styled("Bold", node)?]),
        Some("ItalicElement") => Ok(vec![styled("Italic", node)?]),
        Some("MonospaceElement") => Ok(vec![styled("Monospace", node)?]),
        Some("UnderlineElement") => Ok(vec![styled("Underline", node)?]),
        Some("StrikethroughElement") => Ok(vec![styled("Strikethrough", node)?]),
        Some("CrossReferenceElement") => Ok(vec![latex(
            "CrossReference",
            vec![("target", sopt(opt_scalar(node, "target")))],
        )]),
        // The typed citation comes back out as `\cite`, never `\ref`.
        Some("CitationElement") => Ok(vec![latex(
            "Citation",
            vec![
                (
                    "target",
                    sv(&items_of(node, "keys")
                        .iter()
                        .map(|k| to_s(Some(k)))
                        .collect::<Vec<_>>()
                        .join(",")),
                ),
                ("locator", sopt(opt_scalar(node, "locator"))),
            ],
        )]),
        // A bare `\url{…}` has no label: its CoreModel link content is the
        // target itself and its children are empty. Keeping that link
        // label-less lets the serializer write `\url` back instead of the
        // equivalent `\href{target}{target}`, so the first and second parse
        // agree.
        Some("LinkElement") => {
            let mut children = convert_core_inlines(items_of(node, "children"))?;
            let content = text_of(node, "content");
            if children.is_empty() && !content.is_empty() && content != text_of(node, "target") {
                children = vec![latex_text(&content)];
            }
            Ok(vec![latex(
                "Link",
                vec![
                    ("target", sopt(opt_scalar(node, "target"))),
                    ("children", Value::Array(children)),
                ],
            )])
        }
        Some("StemElement") => Ok(vec![latex(
            "InlineMath",
            vec![("content", sopt(opt_scalar(node, "content")))],
        )]),
        // The correspondence table maps both the inline element and the
        // block-level `Footnote` to the same hook.
        Some("FootnoteElement") | Some("Footnote") => Ok(vec![latex(
            "Footnote",
            vec![("children", Value::Array(vec![latex_text(&text_of(node, "content"))]))],
        )]),
        Some("HardLineBreakElement") => Ok(vec![latex("LineBreak", vec![])]),
        Some("RawInlineElement") => Ok(vec![latex(
            "RawInline",
            vec![("content", sopt(opt_scalar(node, "content")))],
        )]),
        Some(_) if is_inline_element(node) => Ok(vec![latex_text(&text_of(node, "content"))]),
        Some(other) => Err(format!("unmodelled CoreModel node: {other}")),
        None => Err(format!(
            "unmodelled CoreModel node: {}",
            summarize(node)
        )),
    }
}

fn latex_text(text: &str) -> Value {
    latex("Text", vec![("content", sv(text))])
}

fn caption_from(node: &Value) -> Value {
    match opt_scalar(node, "caption") {
        Some(caption) => latex(
            "Caption",
            vec![("inlines", Value::Array(vec![latex_text(&caption)]))],
        ),
        None => Value::Null,
    }
}

fn convert_list_from_core(node: &Value) -> Result<Value, String> {
    let mut items = Vec::new();
    for item in items_of(node, "items") {
        let mut children = convert_item_children(item)?;
        children.extend(nested_list_blocks(item)?);
        let content = text_of(item, "content");
        if children.is_empty() && !content.is_empty() {
            children = vec![latex(
                "Paragraph",
                vec![("inlines", Value::Array(vec![latex_text(&content)]))],
            )];
        }
        items.push(latex(
            "ListItem",
            vec![
                ("label", sopt(opt_scalar(item, "marker"))),
                ("blocks", Value::Array(children)),
            ],
        ));
    }
    let model = if text_of(node, "marker_type") == "ordered" {
        "OrderedList"
    } else {
        "UnorderedList"
    };
    Ok(latex(model, vec![("items", Value::Array(items))]))
}

/// A list item's children are an inline run (the shape the HTML and LaTeX
/// lanes produce for item text) or attached blocks. Converting an inline run
/// through the block dispatch leaves an inline model in the item's `blocks`
/// collection, which the serializer refuses; the run becomes one paragraph
/// instead.
fn convert_item_children(item: &Value) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    let mut run: Vec<Value> = Vec::new();
    let mut run_inline = None;
    for node in items_of(item, "children") {
        let inline = inline_node_p(node);
        if run_inline.is_some_and(|previous| previous != inline) {
            out.extend(flush_run(&run, run_inline)?);
            run.clear();
        }
        run_inline = Some(inline);
        run.push(node.clone());
    }
    if let Some(inline) = run_inline {
        out.extend(flush_run(&run, Some(inline))?);
    }
    Ok(out)
}

fn flush_run(run: &[Value], inline: Option<bool>) -> Result<Vec<Value>, String> {
    match inline {
        Some(true) => Ok(vec![latex(
            "Paragraph",
            vec![("inlines", Value::Array(convert_core_inlines(run)?))],
        )]),
        _ => convert_nodes(run),
    }
}

fn inline_node_p(node: &Value) -> bool {
    node.is_string() || matches!(core_type(node), Some("TextContent")) || is_inline_element(node)
}

/// The `CoreModel::InlineElement` subclasses, in declaration order.
const INLINE_ELEMENTS: [&str; 18] = [
    "BoldElement",
    "ItalicElement",
    "MonospaceElement",
    "UnderlineElement",
    "StrikethroughElement",
    "SubscriptElement",
    "SuperscriptElement",
    "HighlightElement",
    "LinkElement",
    "CrossReferenceElement",
    "CitationElement",
    "StemElement",
    "FootnoteElement",
    "HardLineBreakElement",
    "TextElement",
    "SpanElement",
    "TermElement",
    "LineBreakElement",
];

fn is_inline_element(node: &Value) -> bool {
    core_type(node).is_some_and(|name| INLINE_ELEMENTS.contains(&name))
}

/// A nested list lives in the canonical `nested_list` slot, not among the
/// item's children, so it is read back as its own environment (#626).
fn nested_list_blocks(item: &Value) -> Result<Vec<Value>, String> {
    match get(item, "nested_list") {
        Some(nested) if !nested.is_null() => convert_nodes(std::slice::from_ref(nested)),
        _ => Ok(vec![]),
    }
}

fn styled(model: &str, node: &Value) -> Result<Value, String> {
    Ok(latex(
        model,
        vec![("children", Value::Array(inline_children(node)?))],
    ))
}

/// A span is either the role-tagged small-caps run LaTeX itself writes
/// (`\textsc`) or an opaque span from another lane, whose text is all the
/// LaTeX model can carry.
fn smallcaps_span_p(node: &Value) -> bool {
    items_of(node, "element_attributes").iter().any(|attribute| {
        text_of(attribute, "name") == "role" && text_of(attribute, "value") == "smallcaps"
    })
}

/// The inline run of a node, from its children where the source lane declared
/// them. A lane that carries only flat text leaves the children empty, and
/// its text still has to reach the LaTeX model — otherwise `\textbf{x}`
/// written from `*x*` comes back as `\textbf{}` (#626).
fn inline_children(node: &Value) -> Result<Vec<Value>, String> {
    let children = convert_core_inlines(items_of(node, "children"))?;
    if !children.is_empty() {
        return Ok(children);
    }
    let content = text_of(node, "content");
    if content.is_empty() {
        return Ok(children);
    }
    Ok(vec![latex_text(&content)])
}

/// A cell with a `colspan` goes back to a `\multicolumn` cell; the column
/// spec is rebuilt from the alignment (default centred).
fn convert_table_cell_from_core(cell: &Value) -> Result<Value, String> {
    let mut inlines = convert_core_inlines(items_of(cell, "children"))?;
    let content = text_of(cell, "content");
    if inlines.is_empty() && !content.is_empty() {
        inlines = vec![latex_text(&content)];
    }
    let colspan = match get(cell, "colspan") {
        Some(Value::Number(n)) => n.as_u64().map(|n| n as u32),
        Some(Value::String(s)) => s.parse().ok(),
        _ => None,
    };
    if let Some(colspan) = colspan.filter(|c| *c > 0) {
        inlines = vec![latex(
            "Multicolumn",
            vec![
                ("colspan", Value::Number(serde_json::Number::from(colspan))),
                (
                    "column_spec",
                    sv(&column_spec(&text_of(cell, "alignment"))),
                ),
                ("children", Value::Array(inlines)),
            ],
        )];
    }
    Ok(latex("TableCell", vec![("inlines", Value::Array(inlines))]))
}

fn column_spec(alignment: &str) -> String {
    match alignment {
        "left" => "l".to_string(),
        "center" => "c".to_string(),
        "right" => "r".to_string(),
        _ => "c".to_string(),
    }
}
