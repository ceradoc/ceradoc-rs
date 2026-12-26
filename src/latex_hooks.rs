//! Native Rust implementations of the LaTeX bindings hooks
//! (`grammar/ceradoc-latex.bindings.yml`): the semantic residue of
//! `Ceradoc::Latex::Parser` and `Ceradoc::Latex::TableParser`, applied to
//! the inflated capture tree.
//!
//! Every capture arrives already transformed: a terminal is its text, a
//! bound construct is its materialized model (`{"type": "Section", …}`),
//! and a construct the table leaves unbound is its raw capture map. A
//! capture the LaTeX model does not carry — a `\label` outside a float, a
//! skipped preamble command, a layout blank — therefore reaches a parent
//! as a raw map, and the block-list builders keep only model nodes, which
//! is the bindings-lane spelling of Ruby's "carried by a parent construct,
//! or layout noise".
//!
//! Hooks receive the rule's declared captures; a rule that declares none
//! gets the node's sole capture as `node` (see `bindings::Inflater`), so
//! each hook reads its payload exactly as the Ruby builder reads
//! `label, payload = node.first`.

use serde_json::{Map, Value};

use crate::hooks::{
    capture_items, capture_text, field, field_clone, is_node, is_node_named, ruby_lstrip,
    ruby_strip, ruby_to_i, HookEnv,
};
use crate::wire;

/// Apply a named LaTeX hook to the inflated attributes of one bound node.
pub(crate) fn apply(
    name: &str,
    attrs: &Map<String, Value>,
    env: &HookEnv,
) -> Result<Value, crate::Error> {
    let hooks = Hooks {
        layer: env.layer,
    };
    let payload = attrs.get("node").unwrap_or(&Value::Null);
    match name {
        "document" => hooks.document(attrs),
        "section" => hooks.section(payload),
        "paragraph" => hooks.paragraph(payload),
        "inline_run" => hooks.inline_run(payload, "inlines"),
        "inline_container" => hooks.inline_run(payload, "children"),
        "brace_group" => hooks.brace_group(payload),
        "inline_math" => hooks.inline_math(payload),
        "citation" => hooks.citation(payload),
        "href" => hooks.href(payload),
        "multicolumn" => hooks.multicolumn(payload),
        "list" => hooks.list(payload),
        "list_item" => hooks.list_item(payload),
        "quote" => hooks.quote(payload),
        "figure" => hooks.figure(payload),
        "verbatim" => hooks.verbatim(payload),
        "math_block" => hooks.math_block(payload, false),
        "math_environment" => hooks.math_block(payload, true),
        "tabular" => hooks.tabular(payload),
        "table_row" => hooks.table_row(payload),
        "table_cell" => hooks.table_cell(payload),
        "alignment" => hooks.alignment(payload),
        "raw_environment" => hooks.raw_environment(payload),
        "image" => hooks.image(payload),
        other => Err(format!("unknown LaTeX hook {other:?}")),
    }
}

/// The hook set, bound to the layer it materializes through.
struct Hooks {
    layer: &'static str,
}

// ---------------------------------------------------------------------------
// Capture-tree helpers
// ---------------------------------------------------------------------------

fn is_named(value: &Value, name: &str) -> bool {
    is_node_named(value, name)
}

fn items(value: &Value) -> Vec<&Value> {
    capture_items(value)
}

fn text_of(value: &Value) -> String {
    capture_text(value)
}

/// The inline run a capture holds, flattened: a balanced brace pair
/// expands to several nodes, so one capture may hold a nested run (Ruby
/// `build_inlines` is a `flat_map`).
fn inlines_of(value: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for item in items(value) {
        match item {
            Value::Array(_) => out.extend(inlines_of(item)),
            other if is_node(other) => out.push(other.clone()),
            _ => {}
        }
    }
    out
}

/// The model nodes of a captured block run: Ruby `build_blocks` drops the
/// captures a parent construct carries and the layout noise.
fn blocks_of(layer: &str, value: &Value) -> Vec<Value> {
    items(value)
        .into_iter()
        .filter_map(|item| {
            if !is_node(item) {
                return None;
            }
            // A caption with nothing to caption keeps its text (Ruby
            // `build_block(:caption)`).
            Some(if is_named(item, "Caption") {
                mat(
                    layer,
                    "Paragraph",
                    [("inlines", field_clone(item, "inlines"))],
                )
            } else {
                item.clone()
            })
        })
        .collect()
}

/// Materialize a model of `layer` from attribute pairs.
fn mat<'a>(
    layer: &str,
    model: &str,
    pairs: impl IntoIterator<Item = (&'a str, Value)>,
) -> Value {
    let mut attrs = Map::new();
    for (key, value) in pairs {
        attrs.insert(key.to_string(), value);
    }
    wire::materialize(layer, model, &attrs)
}

impl Hooks {
    fn mat<'a>(&self, model: &str, pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
        mat(self.layer, model, pairs)
    }

    // -- document ----------------------------------------------------------

    /// The document environment (or a bare body) plus its preamble.
    fn document(&self, attrs: &Map<String, Value>) -> Result<Value, crate::Error> {
        let captured = attrs.get("preamble").unwrap_or(&Value::Null);
        let body = attrs.get("body").unwrap_or(&Value::Null);
        // `tree[:preamble] || body[:preamble]`: an empty preamble capture is
        // still the preamble (Ruby truthiness).
        let preamble = if captured.is_null() {
            field(body, "preamble").unwrap_or(&Value::Null)
        } else {
            captured
        };
        let mut metadata = Map::new();
        for node in items(preamble) {
            let Some((label, payload)) = node.as_object().and_then(|map| map.iter().next()) else {
                continue;
            };
            let Some((_, attribute)) = METADATA_ATTRIBUTES
                .iter()
                .find(|(name, _)| *name == label.as_str())
            else {
                continue;
            };
            let argument = field_clone(field(payload, "value").unwrap_or(&Value::Null), "argument");
            metadata.insert(
                attribute.to_string(),
                Value::String(ruby_strip(&text_of(&argument))),
            );
        }
        let mut attrs = Map::new();
        attrs.insert(
            "metadata".to_string(),
            wire::materialize(self.layer, "Metadata", &metadata),
        );
        attrs.insert(
            "blocks".to_string(),
            Value::Array(blocks_of(self.layer, field(body, "blocks").unwrap_or(&Value::Null))),
        );
        Ok(wire::materialize(self.layer, "Document", &attrs))
    }

    // -- blocks ------------------------------------------------------------

    /// `\section` … `\paragraph`: the sectioning command decides the level.
    fn section(&self, payload: &Value) -> Result<Value, crate::Error> {
        let command = text_of(field(payload, "command").unwrap_or(&Value::Null));
        let level = SECTION_LEVELS
            .iter()
            .find(|(name, _)| *name == command)
            .map(|(_, level)| *level)
            .unwrap_or(1);
        let label = field(payload, "label")
            .map(|label| {
                Value::String(ruby_strip(&text_of(
                    field(label, "argument").unwrap_or(&Value::Null),
                )))
            })
            .unwrap_or(Value::Null);
        Ok(self.mat(
            "Section",
            [
                ("level", Value::Number(level.into())),
                ("label", label),
                (
                    "inlines",
                    Value::Array(inlines_of(
                        field(field(payload, "title").unwrap_or(&Value::Null), "content")
                            .unwrap_or(&Value::Null),
                    )),
                ),
            ],
        ))
    }

    fn paragraph(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat("Paragraph", [("inlines", Value::Array(inlines_of(payload)))])
        )
    }

    /// `\begin{itemize}` / `enumerate` / `description`: the environment
    /// name decides the list class.
    fn list(&self, payload: &Value) -> Result<Value, crate::Error> {
        let kind = text_of(field(payload, "kind").unwrap_or(&Value::Null));
        let model = match kind.as_str() {
            "enumerate" => "OrderedList",
            "description" => "DescriptionList",
            _ => "UnorderedList",
        };
        let list_items = items(field(payload, "items").unwrap_or(&Value::Null))
            .into_iter()
            .filter(|item| is_named(item, "ListItem"))
            .cloned()
            .collect();
        Ok(self.mat(model, [("items", Value::Array(list_items))]))
    }

    fn list_item(&self, payload: &Value) -> Result<Value, crate::Error> {
        let label = field(payload, "label")
            .map(|label| Value::String(text_of(label)))
            .unwrap_or(Value::Null);
        let mut blocks = blocks_of(self.layer, field(payload, "blocks").unwrap_or(&Value::Null));
        strip_item_padding(&mut blocks);
        Ok(self.mat(
            "ListItem",
            [("label", label), ("blocks", Value::Array(blocks))],
        ))
    }

    fn quote(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "QuoteBlock",
            [(
                "blocks",
                Value::Array(blocks_of(
                    self.layer,
                    field(payload, "blocks").unwrap_or(&Value::Null),
                )),
            )],
        ))
    }

    /// A float body interleaves `\caption` / `\label` with ordinary blocks.
    fn figure(&self, payload: &Value) -> Result<Value, crate::Error> {
        let mut caption = Value::Null;
        let mut label = Value::Null;
        let mut blocks = Vec::new();
        for item in items(field(payload, "body").unwrap_or(&Value::Null)) {
            if is_named(item, "Caption") {
                caption = item.clone();
            } else if !is_node(item) {
                // `\label{…}` inside the float is the figure's own label.
                if let Some(argument) = field(item, "label") {
                    label = Value::String(ruby_strip(&text_of(
                        field(argument, "argument").unwrap_or(&Value::Null),
                    )));
                }
            } else {
                blocks.push(item.clone());
            }
        }
        Ok(self.mat(
            "Figure",
            [
                ("caption", caption),
                ("label", label),
                ("blocks", Value::Array(blocks)),
            ],
        ))
    }

    fn verbatim(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Verbatim",
            [(
                "content",
                Value::String(environment_body(field(payload, "content").unwrap_or(&Value::Null))),
            )],
        ))
    }

    /// `\[ … \]` / `$$ … $$` carry the delimited body as written; a math
    /// environment carries its own body, without the delimiters' line
    /// endings.
    fn math_block(&self, payload: &Value, environment: bool) -> Result<Value, crate::Error> {
        let content = field(payload, "content").unwrap_or(&Value::Null);
        let content = if environment {
            environment_body(content)
        } else {
            text_of(content)
        };
        Ok(self.mat(
            "MathBlock",
            [
                ("content", Value::String(content)),
                ("language", Value::String("latex".to_string())),
            ],
        ))
    }

    /// `\begin{tabular}{|ll|}`: the column specification is the group's
    /// source text (`TableParser#column_spec`).
    fn tabular(&self, payload: &Value) -> Result<Value, crate::Error> {
        let columns = field(payload, "columns")
            .and_then(|columns| field(columns, "content"))
            .map(|content| {
                items(content)
                    .into_iter()
                    .filter(|item| is_named(item, "Text"))
                    .map(|item| text_of(item))
                    .collect::<Vec<_>>()
                    .join("")
            })
            .filter(|text| !text.is_empty())
            .map(Value::String)
            .unwrap_or(Value::Null);
        let rows = items(field(payload, "rows").unwrap_or(&Value::Null))
            .into_iter()
            .filter(|row| is_named(row, "TableRow"))
            .cloned()
            .collect();
        Ok(self.mat("Table", [("columns", columns), ("rows", Value::Array(rows))]))
    }

    fn table_row(&self, payload: &Value) -> Result<Value, crate::Error> {
        let cells = items(payload)
            .into_iter()
            .filter(|cell| is_named(cell, "TableCell"))
            .cloned()
            .collect();
        Ok(self.mat("TableRow", [("cells", Value::Array(cells))]))
    }

    fn table_cell(&self, payload: &Value) -> Result<Value, crate::Error> {
        let mut inlines = inlines_of(payload);
        strip_inline_padding(&mut inlines);
        Ok(self.mat("TableCell", [("inlines", Value::Array(inlines))]))
    }

    fn alignment(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Environment",
            [
                (
                    "name",
                    Value::String(text_of(field(payload, "kind").unwrap_or(&Value::Null))),
                ),
                (
                    "blocks",
                    Value::Array(blocks_of(
                    self.layer,
                    field(payload, "blocks").unwrap_or(&Value::Null),
                )),
                ),
            ],
        ))
    }

    fn raw_environment(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "RawEnvironment",
            [
                (
                    "name",
                    Value::String(text_of(field(payload, "env").unwrap_or(&Value::Null))),
                ),
                (
                    "content",
                    Value::String(text_of(field(payload, "content").unwrap_or(&Value::Null))),
                ),
            ],
        ))
    }

    fn image(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Image",
            [(
                "src",
                Value::String(ruby_strip(&text_of(
                    field(field(payload, "path").unwrap_or(&Value::Null), "argument")
                        .unwrap_or(&Value::Null),
                ))),
            )],
        ))
    }

    // -- inlines -----------------------------------------------------------

    /// A captured inline run assigned to one of the model's inline
    /// collections: `inlines` for `\caption{…}`, `children` for the
    /// emphasis commands and `\footnote`.
    fn inline_run(&self, payload: &Value, attr: &str) -> Result<Value, crate::Error> {
        let run = field(payload, "content").unwrap_or(payload);
        let mut attrs = Map::new();
        attrs.insert(attr.to_string(), Value::Array(inlines_of(run)));
        Ok(Value::Object(attrs))
    }

    /// A balanced `{…}` that is not a command argument: the braces are text
    /// in the source, so they are text in the model (`brace_inlines`).
    fn brace_group(&self, payload: &Value) -> Result<Value, crate::Error> {
        let mut out = vec![self.mat("Text", [("content", Value::String("{".to_string()))])];
        out.extend(inlines_of(
            field(payload, "content").unwrap_or(&Value::Null),
        ));
        out.push(self.mat("Text", [("content", Value::String("}".to_string()))]));
        Ok(Value::Array(out))
    }

    fn inline_math(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "InlineMath",
            [(
                "content",
                Value::String(text_of(field(payload, "content").unwrap_or(&Value::Null))),
            )],
        ))
    }

    /// `\cite[p.~3]{key}`: an absent optional argument is no locator at
    /// all, not an empty one — `""` would ride the wire and serialize back
    /// as `\cite[]{…}` (`present_or_nil`).
    fn citation(&self, payload: &Value) -> Result<Value, crate::Error> {
        let target = ruby_strip(&text_of(field(payload, "argument").unwrap_or(&Value::Null)));
        let locator = match field(payload, "optional") {
            Some(optional) => {
                let text = ruby_strip(&text_of(optional));
                if text.is_empty() {
                    Value::Null
                } else {
                    Value::String(text)
                }
            }
            None => Value::Null,
        };
        Ok(self.mat(
            "Citation",
            [("target", Value::String(target)), ("locator", locator)],
        ))
    }

    /// `\href{destination}{label}`: the destination is raw, the label is
    /// inline content.
    fn href(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Link",
            [
                (
                    "target",
                    Value::String(ruby_strip(&text_of(
                        field(payload, "target").unwrap_or(&Value::Null),
                    ))),
                ),
                (
                    "children",
                    Value::Array(inlines_of(field(payload, "content").unwrap_or(&Value::Null))),
                ),
            ],
        ))
    }

    /// `\multicolumn{span}{column spec}{content}`.
    fn multicolumn(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Multicolumn",
            [
                (
                    "colspan",
                    Value::Number(
                        ruby_to_i(&ruby_strip(&text_of(
                            field(payload, "span").unwrap_or(&Value::Null),
                        )))
                        .into(),
                    ),
                ),
                (
                    "column_spec",
                    Value::String(ruby_strip(&text_of(
                        field(payload, "spec").unwrap_or(&Value::Null),
                    ))),
                ),
                (
                    "children",
                    Value::Array(inlines_of(field(payload, "content").unwrap_or(&Value::Null))),
                ),
            ],
        ))
    }
}

/// `\section` … `\paragraph`: the sectioning command decides the document
/// level (`SECTION_LEVELS`).
const SECTION_LEVELS: [(&str, i64); 5] = [
    ("chapter", 0),
    ("section", 1),
    ("subsection", 2),
    ("subsubsection", 3),
    ("paragraph", 4),
];

/// The preamble declarations Ceradoc models, and the typed attribute each
/// one fills (`METADATA_ATTRIBUTES`).
const METADATA_ATTRIBUTES: [(&str, &str); 4] = [
    ("title", "title"),
    ("author", "author"),
    ("date", "date"),
    ("documentclass", "document_class"),
];

/// The body of a `\begin{…}` environment: the line endings around it belong
/// to the delimiters, not to the body (`environment_body`).
fn environment_body(content: &Value) -> String {
    let text = text_of(content);
    let text = match text.strip_prefix("\r\n") {
        Some(rest) => rest,
        None => text.strip_prefix('\n').unwrap_or(&text),
    };
    match text.strip_suffix("\r\n") {
        Some(rest) => rest.to_string(),
        None => text
            .strip_suffix('\n')
            .unwrap_or(text)
            .to_string(),
    }
}

/// Layout whitespace around a run of inline content separates constructs;
/// it is not part of their content (`strip_inline_padding`).
fn strip_inline_padding(inlines: &mut Vec<Value>) {
    while inlines
        .first()
        .is_some_and(|node| is_named(node, "Text") && ruby_strip(&text_of(node)).is_empty())
    {
        inlines.remove(0);
    }
    while inlines
        .last()
        .is_some_and(|node| is_named(node, "Text") && ruby_strip(&text_of(node)).is_empty())
    {
        inlines.pop();
    }
    if let Some(first) = inlines.first_mut() {
        strip_edge(first, ruby_lstrip);
    }
    if let Some(last) = inlines.last_mut() {
        strip_edge(last, |text| {
            text.trim_end_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
                .to_string()
        });
    }
}

/// Trim one end of a text node's content in place.
fn strip_edge(node: &mut Value, trim: fn(&str) -> String) {
    if !is_named(node, "Text") {
        return;
    }
    let text = node
        .as_object()
        .and_then(|map| map.get("content"))
        .and_then(Value::as_str)
        .map(trim);
    let Some(text) = text else {
        return;
    };
    if let Some(map) = node.as_object_mut() {
        map.insert("content".to_string(), Value::String(text));
    }
}

/// The space between `\item` and its text separates marker from content
/// (`strip_item_padding`).
fn strip_item_padding(blocks: &mut [Value]) {
    let Some(first) = blocks.first_mut() else {
        return;
    };
    if !is_named(first, "Paragraph") {
        return;
    }
    let Some(inlines) = first
        .as_object_mut()
        .and_then(|map| map.get_mut("inlines"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    strip_inline_padding(inlines);
}
