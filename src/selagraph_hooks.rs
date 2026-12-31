//! Native Rust implementations of the Selagraph bindings hooks
//! (`grammar/ceradoc-selagraph.bindings.yml`): the semantic residue of
//! `Ceradoc::Selagraph::Parser::TreeBuilder` and `…::InlineBuilder`, applied
//! to the inflated capture tree.
//!
//! The Selagraph block layer is captured flat — a section's `level` decides
//! its parent, a run of `[[anchor]]` / `[attribute]` / `.Title` lines belongs
//! to the block that follows it, and the `key: value` run directly under a
//! heading is that section's attribute block. Those three placements are
//! positional rather than lexical, so the per-construct hooks build the
//! typed nodes and the `document` / `tilde_block` hooks run the one pass that
//! nests them ({`Ctx::place_blocks`}), exactly as the Ruby `TreeBuilder`
//! does.
//!
//! Hooks receive the rule's declared captures; a rule that declares none gets
//! the node's sole capture as `node` (see `bindings::Inflater`), so each hook
//! reads its payload the way the Ruby builder reads `kind, body = node.first`.

use serde_json::{Map, Value};

use crate::hooks::{
    capture_items, capture_text, field, is_node, is_node_named, node_name, ruby_strip, ruby_to_i,
    HookEnv,
};
use crate::wire;

/// Apply a named Selagraph hook to the inflated attributes of one bound node.
pub(crate) fn apply(
    name: &str,
    attrs: &Map<String, Value>,
    env: &HookEnv,
) -> Result<Value, crate::Error> {
    let ctx = Ctx {
        layer: env.layer,
        env,
    };
    let payload = attrs.get("node").unwrap_or(&Value::Null);
    match name {
        // -- document frame -------------------------------------------------
        "document" => ctx.document(payload),
        "shebang" => ctx.shebang(payload),
        "heading" => ctx.heading(payload, false),
        "document_title" => ctx.heading(payload, true),
        "preamble" => ctx.preamble(payload),
        "mode_directive" => ctx.mode_directive(payload),
        "module_import" => ctx.module_import(payload),
        "brace_block" => ctx.brace_block(payload),

        // -- structure ------------------------------------------------------
        "attribute_line" => ctx.attribute_line(payload, "Attribute"),
        "document_attribute" => ctx.attribute_line(payload, "DocumentAttribute"),
        "paragraph" => ctx.paragraph(payload),
        "admonition" => ctx.admonition(payload),
        "comment_line" => ctx.comment_line(payload),
        "comment_block" => ctx.comment_block(payload),
        "delimited_block" => ctx.delimited_block(payload),
        "tilde_block" => ctx.tilde_block(payload),
        "typed_block" => ctx.typed_block(payload),
        "typed_brace_block" => ctx.typed_brace_block(payload),
        "block_image" => ctx.block_image(payload),
        "table" => ctx.table(payload),
        "table_row" => ctx.table_row(payload),
        "table_cell" => ctx.table_cell(payload),
        "list" => ctx.list(payload),
        "list_item" => ctx.list_item(payload),
        "bibliography" => ctx.bibliography(payload),
        "bibliography_entry" => ctx.bibliography_entry(payload),
        "definition" => ctx.definition(payload),

        // -- statements and the interpretive layer ---------------------------
        "assignment" => ctx.assignment(payload),
        "method_call" => ctx.method_call(payload),
        "review_annotation" => ctx.review_annotation(payload),
        "term" => ctx.term_constructor(payload),
        "argument" => ctx.argument(payload),
        "statement" => ctx.statement(payload),
        "module_declaration" => ctx.module_declaration(payload),
        "rule_declaration" => ctx.rule_declaration(payload),
        "assert_statement" => ctx.assert_statement(payload),

        // -- inline layer ----------------------------------------------------
        "nested_inline" => ctx.nested_inline(payload),
        "interpolation" => ctx.interpolation(payload),
        "insertion" => ctx.insertion(payload),
        "typed_inline" => ctx.typed_inline(payload),
        "cross_reference_xref" => ctx.cross_reference(payload, "xref"),
        "cross_reference_angle" => ctx.cross_reference(payload, "angle"),
        "stem" => ctx.stem(payload),
        "footnote" => ctx.footnote(payload),
        "footnoteref" => ctx.footnoteref(payload),
        "role_span" => ctx.role_span(payload),
        "link" => ctx.link(payload),
        "entity" => ctx.entity(payload),
        "escape" => ctx.escape(payload),
        other => Err(format!("unknown Selagraph hook {other:?}")),
    }
}

/// The hook set, bound to the layer it materializes through and the engine
/// it re-enters for the inline layer.
struct Ctx<'a, 'b> {
    layer: &'static str,
    env: &'a HookEnv<'b>,
}

// ---------------------------------------------------------------------------
// Capture-tree helpers
// ---------------------------------------------------------------------------

/// `text_of(node, key)`: the capture's text, or nil when it is absent or
/// empty (the Ruby builder's `value.empty? ? nil : value`).
fn text_field(payload: &Value, key: &str) -> Value {
    match field(payload, key) {
        Some(value) => {
            let text = capture_text(value);
            if text.is_empty() {
                Value::Null
            } else {
                Value::String(text)
            }
        }
        None => Value::Null,
    }
}

/// `text_of(node, key)&.strip`: the capture's text stripped, nil when it is
/// absent or empty.
fn stripped_text_field(payload: &Value, key: &str) -> Value {
    match text_field(payload, key) {
        Value::String(text) => Value::String(ruby_strip(&text)),
        other => other,
    }
}

/// `Ceradoc::Selagraph::TypedHead.parse`: the head of an edition 5 typed
/// brace form is `type` followed by comma-separated `key: value` fields.
/// Commas inside a quoted value or a nested bracket/brace belong to the
/// value.
fn typed_head_parse(head: &str) -> (String, Vec<(String, String)>) {
    let parts = typed_head_parts(&ruby_strip(head));
    let mut iter = parts.into_iter();
    let type_name = iter.next().map(|part| ruby_strip(&part)).unwrap_or_default();
    let fields = iter
        .filter_map(|part| {
            let (key, value) = part.split_once(':')?;
            Some((ruby_strip(key), ruby_strip(value)))
        })
        .collect();
    (type_name, fields)
}

fn typed_head_parts(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote = false;
    let mut escaped = false;
    let mut depth: i32 = 0;
    for character in text.chars() {
        if escaped {
            current.push(character);
            escaped = false;
        } else if character == '\\' {
            current.push(character);
            escaped = true;
        } else if character == '"' {
            quote = !quote;
            current.push(character);
        } else if !quote && matches!(character, '(' | '[' | '{') {
            depth += 1;
            current.push(character);
        } else if !quote && matches!(character, ')' | ']' | '}') {
            if depth > 0 {
                depth -= 1;
            }
            current.push(character);
        } else if character == ',' && !quote && depth == 0 {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(character);
        }
    }
    parts.push(current);
    parts
        .into_iter()
        .filter(|part| !ruby_strip(part).is_empty())
        .collect()
}

/// `lines_of(node, key)`: a repeated line capture as the strings it spelled.
fn lines_of(payload: &Value, key: &str) -> Vec<Value> {
    capture_items(field(payload, key).unwrap_or(&Value::Null))
        .into_iter()
        .map(|line| Value::String(capture_text(line)))
        .collect()
}

/// `split_list`: a `[a, b]` or `a, b` spelling as its items.
fn split_list(value: &Value) -> Vec<Value> {
    let text = capture_text(value);
    let text = text.strip_prefix('[').unwrap_or(&text);
    let text = text.strip_suffix(']').unwrap_or(text);
    text.split(',')
        .map(ruby_strip)
        .filter(|item| !item.is_empty())
        .map(Value::String)
        .collect()
}

/// The model nodes of a captured run, dropping the layout noise.
fn nodes_of(value: &Value) -> Vec<Value> {
    capture_items(value)
        .into_iter()
        .filter(|item| is_node(item))
        .cloned()
        .collect()
}

/// The nodes of a captured run that name `name`: a run may interleave other
/// captures (a comment between a table's rows), which the Ruby builders drop
/// by reading one capture label off each item.
fn nodes_named(value: &Value, name: &str) -> Vec<Value> {
    capture_items(value)
        .into_iter()
        .filter(|item| is_node_named(item, name))
        .cloned()
        .collect()
}

fn set(node: &mut Value, key: &str, value: Value) {
    if let Some(map) = node.as_object_mut() {
        map.insert(key.to_string(), value);
    }
}

impl Ctx<'_, '_> {
    fn mat<const N: usize>(&self, model: &str, pairs: [(&str, Value); N]) -> Value {
        let mut attrs = Map::new();
        for (key, value) in pairs {
            attrs.insert(key.to_string(), value);
        }
        wire::materialize(self.layer, model, &attrs)
    }

    /// Parse a text run into inline model nodes
    /// (`Ceradoc::Selagraph::Parser#parse_inlines`): a run the inline layer
    /// cannot read in full falls back to a single Text node, so an exotic
    /// line never loses content.
    fn parse_inlines(&self, text: &str) -> Vec<Value> {
        if text.is_empty() {
            return Vec::new();
        }
        let nodes = match self.env.parse_entry("inline", text) {
            // The `inline` entry's root capture is `content` directly.
            Ok(value) => nodes_of(field(&value, "content").unwrap_or(&Value::Null)),
            Err(_) => Vec::new(),
        };
        if nodes.is_empty() {
            return vec![self.mat(
                "Text",
                [("text", Value::String(text.to_string()))],
            )];
        }
        nodes
    }

    /// Parse an expression's text into its typed AST; text the reader cannot
    /// read yields no AST, so the model keeps the source and the evaluator
    /// reports the diagnostic (`parse_expression`).
    fn parse_expression(&self, text: &Value) -> Value {
        match text {
            Value::String(source) => {
                crate::selagraph_expression::parse(source, self.layer).unwrap_or(Value::Null)
            }
            _ => Value::Null,
        }
    }

    // -- document frame ------------------------------------------------------

    /// The document: its shebang, and the block run nested into sections.
    fn document(&self, payload: &Value) -> Result<Value, crate::Error> {
        let captured: Vec<Value> = capture_items(field(payload, "blocks").unwrap_or(&Value::Null))
            .into_iter()
            .cloned()
            .collect();
        let blocks = self.place_blocks(&captured)?;
        let shebang = match field(payload, "shebang") {
            Some(node) => self.shebang(node)?,
            None => Value::Null,
        };
        Ok(self.mat(
            "Document",
            [("shebang", shebang), ("blocks", Value::Array(blocks))],
        ))
    }

    fn shebang(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Shebang",
            [("text", Value::String(capture_text(payload)))],
        ))
    }

    /// `~~ Scope` — a section. The level is the number of leading tildes; the
    /// document title (`= T`) is level 0.
    fn heading(&self, payload: &Value, document_title: bool) -> Result<Value, crate::Error> {
        let level = if document_title {
            0
        } else {
            capture_text(field(payload, "level").unwrap_or(&Value::Null))
                .chars()
                .count() as i64
        };
        let title = text_field(payload, "title");
        let title_inlines = match &title {
            Value::String(text) => Value::Array(self.parse_inlines(text)),
            _ => Value::Null,
        };
        Ok(self.mat(
            "Section",
            [
                ("level", Value::Number(level.into())),
                ("title", title),
                ("title_inlines", title_inlines),
            ],
        ))
    }

    fn preamble(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat("Preamble", [("directive", text_field(payload, "name"))]))
    }

    fn mode_directive(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat("ModeDirective", [("mode", text_field(payload, "mode"))]))
    }

    fn module_import(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "ModuleImport",
            [
                ("name", text_field(payload, "module")),
                ("from", text_field(payload, "from")),
            ],
        ))
    }

    /// `meta { … }` / `iso-standard.meta { … }` is a metadata block, any other
    /// named brace block configures a module: the split is made on the
    /// declared name, which is the syntax's own namespacing rule.
    fn brace_block(&self, payload: &Value) -> Result<Value, crate::Error> {
        let name = capture_text(field(payload, "name").unwrap_or(&Value::Null));
        let entries = self.config_tree(field(payload, "entries").unwrap_or(&Value::Null));
        if name == "meta" || name.ends_with(".meta") {
            let namespace = if name == "meta" {
                Value::Null
            } else {
                Value::String(name.trim_end_matches(".meta").to_string())
            };
            Ok(self.mat(
                "MetadataBlock",
                [
                    ("namespace", namespace),
                    ("entries", Value::Array(entries)),
                ],
            ))
        } else {
            Ok(self.mat(
                "ModuleConfig",
                [
                    ("module_name", Value::String(name)),
                    ("entries", Value::Array(entries)),
                ],
            ))
        }
    }

    /// Nest brace-block entries: `key { … }` recursed through its own
    /// capture and `key:` followed by a more-indented run both produce the
    /// same entry tree (`build_config_tree`).
    fn config_tree(&self, entries: &Value) -> Vec<Value> {
        let mut roots: Vec<Value> = Vec::new();
        let mut stack: Vec<ConfigFrame> = Vec::new();
        for node in capture_items(entries) {
            let Some(raw) = field(node, "entry") else {
                continue;
            };
            let depth = capture_text(field(raw, "indent").unwrap_or(&Value::Null))
                .chars()
                .count();
            let braced = self.config_tree(field(raw, "entries").unwrap_or(&Value::Null));
            while let Some(top) = stack.last() {
                if top.depth >= depth {
                    let frame = stack.pop().expect("checked above");
                    self.close_config(frame, &mut stack, &mut roots);
                } else {
                    break;
                }
            }
            stack.push(ConfigFrame {
                depth,
                key: stripped_text_field(raw, "key"),
                value: stripped_text_field(raw, "value"),
                map_value: if field(raw, "map_open").is_some() {
                    Value::Bool(true)
                } else {
                    Value::Null
                },
                entries: braced,
            });
        }
        while let Some(frame) = stack.pop() {
            self.close_config(frame, &mut stack, &mut roots);
        }
        roots
    }

    /// Close one brace-block entry: its braced children come first, then the
    /// more-indented run that followed it.
    fn close_config(
        &self,
        frame: ConfigFrame,
        stack: &mut Vec<ConfigFrame>,
        roots: &mut Vec<Value>,
    ) {
        let entry = self.mat(
            "ConfigEntry",
            [
                ("key", frame.key),
                ("value", frame.value),
                ("map_value", frame.map_value),
                ("entries", Value::Array(frame.entries)),
            ],
        );
        match stack.last_mut() {
            Some(parent) => parent.entries.push(entry),
            None => roots.push(entry),
        }
    }

    // -- structure -----------------------------------------------------------

    /// A `key: value` line. The same shape carries a section's semantic type,
    /// a term's fields and module-level data: which of those it is follows
    /// from where it sits, so the line is built as typed data and the tree
    /// pass places it.
    fn attribute_line(&self, payload: &Value, model: &str) -> Result<Value, crate::Error> {
        Ok(self.mat(
            model,
            [
                ("key", text_field(payload, "key")),
                ("value", text_field(payload, "value")),
            ],
        ))
    }

    fn paragraph(&self, payload: &Value) -> Result<Value, crate::Error> {
        let lines = lines_of(payload, "lines");
        let joined = lines
            .iter()
            .map(|line| capture_text(line))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(self.mat(
            "Paragraph",
            [
                ("lines", Value::Array(lines)),
                ("inlines", Value::Array(self.parse_inlines(&joined))),
            ],
        ))
    }

    fn admonition(&self, payload: &Value) -> Result<Value, crate::Error> {
        let text = text_field(payload, "text");
        let inlines = self.parse_inlines(&capture_text(&text));
        Ok(self.mat(
            "Admonition",
            [
                ("admonition_type", text_field(payload, "admonition_type")),
                ("text", text),
                ("inlines", Value::Array(inlines)),
            ],
        ))
    }

    fn comment_line(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "CommentLine",
            [("text", Value::String(ruby_strip(&capture_text(payload))))],
        ))
    }

    fn comment_block(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "CommentBlock",
            [("lines", Value::Array(lines_of(payload, "lines")))],
        ))
    }

    /// `--` / `++++` / `_____`: the body is line-verbatim.
    fn delimited_block(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "DelimitedBlock",
            [
                ("delimiter", text_field(payload, "delimiter")),
                ("lines", Value::Array(lines_of(payload, "lines"))),
            ],
        ))
    }

    /// A bare `~~~~` block holds markup, so its body is parsed as blocks: the
    /// identical dispatch runs over the body, with a fresh block header.
    fn tilde_block(&self, payload: &Value) -> Result<Value, crate::Error> {
        let content: Vec<Value> = capture_items(field(payload, "content").unwrap_or(&Value::Null))
            .into_iter()
            // `tilde_block_line` wraps each parsed body block in a `block`
            // capture, which the unwrap removes first.
            .map(|node| field(node, "block").unwrap_or(node).clone())
            .collect();
        let blocks = self.place_blocks(&content)?;
        Ok(self.mat(
            "DelimitedBlock",
            [
                ("delimiter", text_field(payload, "delimiter")),
                ("blocks", Value::Array(blocks)),
            ],
        ))
    }

    /// A typed block: the declaration list that types it is the block
    /// attribute line of the fence that follows, so the fence carries it and
    /// its leading field lines become the block's fields.
    fn typed_block(&self, payload: &Value) -> Result<Value, crate::Error> {
        let mut block = match field(payload, "tilde_block") {
            Some(block) if is_node_named(block, "DelimitedBlock") => block.clone(),
            _ => self.tilde_block(field(payload, "tilde_block").unwrap_or(&Value::Null))?,
        };
        if let Some(declaration) = field(payload, "declaration_list") {
            let text = capture_text(declaration);
            let block_attributes = vec![Value::String(text.clone())];
            let declarations = self.declarations_of(&block_attributes);
            set(&mut block, "block_attributes", Value::Array(block_attributes));
            set(&mut block, "declarations", Value::Array(declarations));
        }
        self.promote_fields(&mut block);
        Ok(block)
    }

    /// Edition 5 typed brace block (`{ type: … }`; ceradoc-ruby#781). The
    /// one-line spelling carries only a head; the block spelling carries its
    /// entry tree and its ordered body run.
    fn typed_brace_block(&self, payload: &Value) -> Result<Value, crate::Error> {
        if let Some(head) = field(payload, "head") {
            let (type_name, fields) = typed_head_parse(&capture_text(head));
            let entries = fields
                .into_iter()
                .map(|(name, value)| {
                    self.mat(
                        "ConfigEntry",
                        [
                            ("key", Value::String(name)),
                            ("value", Value::String(value)),
                        ],
                    )
                })
                .collect();
            return Ok(self.mat(
                "TypedBlock",
                [
                    ("type_name", Value::String(type_name)),
                    ("entries", Value::Array(entries)),
                    ("body", Value::Array(vec![])),
                ],
            ));
        }
        let mut entries = self.config_tree(field(payload, "entries").unwrap_or(&Value::Null));
        let type_index = entries
            .iter()
            .position(|entry| field(entry, "key").and_then(Value::as_str) == Some("type"));
        let type_name = type_index
            .and_then(|index| entries.get(index))
            .and_then(|entry| field(entry, "value").cloned())
            .unwrap_or(Value::Null);
        if let Some(index) = type_index {
            entries.remove(index);
        }
        let body = self.typed_brace_body(field(payload, "body").unwrap_or(&Value::Null));
        Ok(self.mat(
            "TypedBlock",
            [
                ("type_name", type_name),
                ("entries", Value::Array(entries)),
                ("body", Value::Array(body)),
            ],
        ))
    }

    /// The body run of a typed brace block: a raw line is a `Text` node
    /// (blank lines included, so the authored separation after the fields
    /// survives), a nested typed brace block is built recursively.
    fn typed_brace_body(&self, body: &Value) -> Vec<Value> {
        capture_items(body)
            .into_iter()
            .filter_map(|node| {
                if is_node_named(node, "TypedBlock") {
                    Some(node.clone())
                } else if let Some(text) = field(node, "text") {
                    Some(self.mat(
                        "Text",
                        [("text", Value::String(capture_text(text)))],
                    ))
                } else {
                    None
                }
            })
            .collect()
    }

    fn block_image(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Image",
            [
                ("target", text_field(payload, "target")),
                ("attributes", text_field(payload, "attributes")),
            ],
        ))
    }

    fn table(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Table",
            [(
                "rows",
                Value::Array(nodes_named(
                    field(payload, "rows").unwrap_or(&Value::Null),
                    "TableRow",
                )),
            )],
        ))
    }

    fn table_row(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "TableRow",
            [(
                "cells",
                Value::Array(nodes_named(
                    field(payload, "cells").unwrap_or(&Value::Null),
                    "TableCell",
                )),
            )],
        ))
    }

    /// A cell's content is captured once per line — the grammar splits lines
    /// at the `+` hard-break rule but leaves the break itself out of the
    /// capture — so the cell text is rebuilt with the `+\n` spelling between
    /// lines and a hard break survives into the model.
    fn table_cell(&self, payload: &Value) -> Result<Value, crate::Error> {
        let parts = capture_items(field(payload, "text").unwrap_or(&Value::Null))
            .into_iter()
            .map(|part| capture_text(part))
            .collect::<Vec<_>>();
        let text = ruby_strip(&parts.join("+\n"));
        let inlines = self.parse_inlines(&text);
        Ok(self.mat(
            "TableCell",
            [
                ("format", text_field(payload, "cell_format")),
                ("text", Value::String(text)),
                ("inlines", Value::Array(inlines)),
            ],
        ))
    }

    /// `*` items and `.` items are two list families; the marker family is
    /// the list family. The grammar wraps a list in its own capture, so the
    /// inner node may already be the built List.
    fn list(&self, payload: &Value) -> Result<Value, crate::Error> {
        if is_node_named(payload, "List") {
            return Ok(payload.clone());
        }
        let inner = field(payload, "list").unwrap_or(payload);
        let (ordered, items) = match (
            field(inner, "ordered").is_some(),
            field(inner, "unordered").is_some(),
        ) {
            (true, _) => (
                true,
                nodes_named(field(inner, "ordered").unwrap_or(&Value::Null), "ListItem"),
            ),
            (_, _) => (
                false,
                nodes_named(field(inner, "unordered").unwrap_or(&Value::Null), "ListItem"),
            ),
        };
        Ok(self.mat(
            "List",
            [
                ("ordered", Value::Bool(ordered)),
                ("items", Value::Array(items)),
            ],
        ))
    }

    fn list_item(&self, payload: &Value) -> Result<Value, crate::Error> {
        let mut lines = vec![text_field(payload, "text")];
        lines.extend(lines_of(payload, "continuation"));
        let joined = lines
            .iter()
            .map(|line| capture_text(line))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(self.mat(
            "ListItem",
            [
                ("marker", text_field(payload, "marker")),
                ("lines", Value::Array(lines)),
                ("inlines", Value::Array(self.parse_inlines(&joined))),
            ],
        ))
    }

    fn bibliography(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Bibliography",
            [(
                "entries",
                Value::Array(nodes_named(payload, "BibliographyEntry")),
            )],
        ))
    }

    fn bibliography_entry(&self, payload: &Value) -> Result<Value, crate::Error> {
        let ref_text = text_field(payload, "ref_text");
        let inlines = self.parse_inlines(&capture_text(&ref_text));
        Ok(self.mat(
            "BibliographyEntry",
            [
                ("anchor_name", text_field(payload, "anchor_name")),
                ("document_id", text_field(payload, "document_id")),
                ("ref_text", ref_text),
                ("inlines", Value::Array(inlines)),
            ],
        ))
    }

    fn definition(&self, payload: &Value) -> Result<Value, crate::Error> {
        let definition = text_field(payload, "definition");
        let inlines = self.parse_inlines(&capture_text(&definition));
        Ok(self.mat(
            "Definition",
            [
                ("term", text_field(payload, "term")),
                ("definition", definition),
                ("inlines", Value::Array(inlines)),
            ],
        ))
    }

    // -- statements and the interpretive layer -------------------------------

    fn assignment(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Assignment",
            [
                ("name", text_field(payload, "name")),
                ("expression", text_field(payload, "expression")),
            ],
        ))
    }

    fn method_call(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "MethodCall",
            [
                ("path", text_field(payload, "path")),
                (
                    "arguments",
                    Value::Array(nodes_named(
                        field(payload, "arguments").unwrap_or(&Value::Null),
                        "Argument",
                    )),
                ),
                ("close", text_field(payload, "close")),
                (
                    "body",
                    Value::Array(self.statements(field(payload, "body").unwrap_or(&Value::Null))),
                ),
            ],
        ))
    }

    fn review_annotation(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "ReviewAnnotation",
            [
                (
                    "arguments",
                    Value::Array(nodes_named(
                        field(payload, "arguments").unwrap_or(&Value::Null),
                        "Argument",
                    )),
                ),
                (
                    "body",
                    Value::Array(self.statements(field(payload, "body").unwrap_or(&Value::Null))),
                ),
            ],
        ))
    }

    fn argument(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Argument",
            [
                ("name", text_field(payload, "name")),
                ("value", text_field(payload, "value")),
                (
                    "body",
                    Value::Array(self.statements(field(payload, "body").unwrap_or(&Value::Null))),
                ),
            ],
        ))
    }

    /// A `{ … }` body statement carries exactly one built node, so the rule
    /// unwraps it before the body pass sees it (`build_statement`). A `rule`
    /// body line is captured under the same name and carries no node of its
    /// own: it reaches its hook as the raw capture it is.
    fn statement(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(payload.clone())
    }

    /// `module iso-standard { type …; meta …; fn … }` — a vocabulary authored
    /// in Selagraph itself, its members parsed into typed slots.
    fn module_declaration(&self, payload: &Value) -> Result<Value, crate::Error> {
        let mut types = Vec::new();
        let mut metas = Vec::new();
        let mut functions = Vec::new();
        for member in capture_items(field(payload, "members").unwrap_or(&Value::Null)) {
            let Some(raw) = field(member, "member") else {
                continue;
            };
            if let Some(declaration) = field(raw, "type_declaration") {
                types.push(self.type_declaration(declaration)?);
            }
            if let Some(declaration) = field(raw, "meta_declaration") {
                metas.push(self.meta_declaration(declaration)?);
            }
            if let Some(declaration) = field(raw, "fn_declaration") {
                functions.push(self.function_declaration(declaration)?);
            }
        }
        Ok(self.mat(
            "ModuleDeclaration",
            [
                ("name", text_field(payload, "name")),
                ("types", Value::Array(types)),
                ("metas", Value::Array(metas)),
                ("functions", Value::Array(functions)),
            ],
        ))
    }

    fn type_declaration(&self, payload: &Value) -> Result<Value, crate::Error> {
        let properties = properties_of(&capture_text(
            field(payload, "body").unwrap_or(&Value::Null),
        ));
        Ok(self.mat(
            "TypeDeclaration",
            [
                ("name", text_field(payload, "name")),
                ("extends", text_field(payload, "parent")),
                (
                    "requires",
                    Value::Array(split_list(&property(&properties, "requires"))),
                ),
                ("allows", Value::Array(split_list(&property(&properties, "allows")))),
                ("title_mode", property(&properties, "title")),
            ],
        ))
    }

    fn meta_declaration(&self, payload: &Value) -> Result<Value, crate::Error> {
        let fields = property_parts(&capture_text(
            field(payload, "body").unwrap_or(&Value::Null),
        ))
        .into_iter()
        .filter_map(|part| {
            let (name, kind) = part.split_once(':')?;
            Some(self.mat(
                "MetaField",
                [
                    ("name", Value::String(ruby_strip(name))),
                    ("type", Value::String(ruby_strip(kind))),
                ],
            ))
        })
        .collect();
        Ok(self.mat(
            "MetaDeclaration",
            [
                ("name", text_field(payload, "name")),
                ("fields", Value::Array(fields)),
            ],
        ))
    }

    fn function_declaration(&self, payload: &Value) -> Result<Value, crate::Error> {
        let params = capture_items(field(payload, "params").unwrap_or(&Value::Null))
            .into_iter()
            .filter_map(|node| {
                let param = field(node, "param")?;
                Some(self.mat(
                    "FunctionParameter",
                    [
                        ("name", text_field(param, "name")),
                        ("type", text_field(param, "type")),
                    ],
                ))
            })
            .collect();
        Ok(self.mat(
            "FunctionDeclaration",
            [
                ("name", text_field(payload, "name")),
                ("params", Value::Array(params)),
                ("result", text_field(payload, "result")),
            ],
        ))
    }

    /// `rule toc { … }` — a derivation: each non-blank body line is one
    /// expression, held in source order alongside the source itself.
    fn rule_declaration(&self, payload: &Value) -> Result<Value, crate::Error> {
        let lines: Vec<String> = capture_items(field(payload, "statements").unwrap_or(&Value::Null))
            .into_iter()
            .filter_map(|node| {
                // The statement wrapper is already unwrapped by its rule.
                let raw = field(node, "statement").unwrap_or(node);
                match text_field(raw, "expression") {
                    Value::String(text) => Some(text),
                    _ => None,
                }
            })
            .collect();
        let expressions: Vec<Value> = lines
            .iter()
            .filter_map(|line| {
                crate::selagraph_expression::parse(line, self.layer)
            })
            .collect();
        let depth = match text_field(payload, "depth") {
            Value::String(text) => Value::Number(ruby_to_i(&text).into()),
            _ => Value::Null,
        };
        Ok(self.mat(
            "RuleDeclaration",
            [
                ("name", text_field(payload, "name")),
                ("depth", depth),
                ("expressions", Value::Array(expressions)),
                ("source", Value::String(lines.join("\n"))),
            ],
        ))
    }

    /// `assert <expression>` — an executable conformance statement.
    fn assert_statement(&self, payload: &Value) -> Result<Value, crate::Error> {
        let source = text_field(payload, "expression");
        let expression = self.parse_expression(&source);
        Ok(self.mat(
            "AssertStatement",
            [("expression", expression), ("source", source)],
        ))
    }

    /// `iso-standard.term(term = paddy, alt = […], definition = …)`: the
    /// constructor's arguments are the term's fields.
    fn term_constructor(&self, payload: &Value) -> Result<Value, crate::Error> {
        let arguments = nodes_named(field(payload, "arguments").unwrap_or(&Value::Null), "Argument");
        let mut fields: Vec<(String, Value)> = Vec::new();
        for argument in &arguments {
            let name = field(argument, "name").and_then(Value::as_str);
            let Some(name) = name else {
                continue;
            };
            let value = field_clone(argument, "value");
            if let Some(body) = field(argument, "body") {
                fields.push((format!("{name}_body"), body.clone()));
            }
            fields.push((name.to_string(), value));
        }
        let field_value = |key: &str| {
            fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
                .unwrap_or(Value::Null)
        };
        let named: Vec<Value> = arguments
            .iter()
            .filter_map(|argument| {
                let name = field(argument, "name").and_then(Value::as_str)?;
                Some(self.mat(
                    "NamedValue",
                    [
                        ("name", Value::String(name.to_string())),
                        ("value", field_clone(argument, "value")),
                    ],
                ))
            })
            .collect();
        Ok(self.mat(
            "Term",
            [
                ("module_name", text_field(payload, "module")),
                ("anchor", field_value("anchor")),
                ("text", field_value("term")),
                ("alternatives", Value::Array(split_list(&field_value("alt")))),
                ("deprecated", field_value("deprecated")),
                ("domain", field_value("domain")),
                ("definition", field_value("definition")),
                ("example", field_value("example")),
                ("language", field_value("language")),
                ("source", self.term_source(&field_value)),
                ("fields", Value::Array(named)),
            ],
        ))
    }

    /// `source { document = iso7301.section(3.1) }` — the source is the
    /// nested block's `document` assignment (`term_source`).
    fn term_source(&self, field_value: &dyn Fn(&str) -> Value) -> Value {
        let body = field_value("source_body");
        if !body.is_null() {
            if let Some(assignment) = capture_items(&body).into_iter().find(|node| {
                is_node_named(node, "Assignment")
                    && field(node, "name").and_then(Value::as_str) == Some("document")
            }) {
                let expression = field_clone(assignment, "expression");
                if !expression.is_null() {
                    return expression;
                }
            }
        }
        field_value("source")
    }

    /// A `{ … }` body: consecutive text statements are one prose run, and a
    /// blank line breaks the run into paragraphs (`build_statements`).
    fn statements(&self, body: &Value) -> Vec<Value> {
        let mut out: Vec<Value> = Vec::new();
        for node in capture_items(body) {
            // A `gap` capture is a blank line: it breaks the prose run.
            if field(node, "gap").is_some() {
                out.push(Value::Null);
                continue;
            }
            // Each statement wrapper is already unwrapped by its own rule.
            let built = node.clone();
            if !is_node(&built) {
                continue;
            }
            if is_node_named(&built, "Text") {
                let text = capture_text(&built);
                match out.last_mut() {
                    Some(last) if is_node_named(last, "Paragraph") => {
                        if let Some(lines) = last
                            .as_object_mut()
                            .and_then(|map| map.get_mut("lines"))
                            .and_then(Value::as_array_mut)
                        {
                            lines.push(Value::String(text));
                        }
                    }
                    _ => out.push(self.mat(
                        "Paragraph",
                        [("lines", Value::Array(vec![Value::String(text)]))],
                    )),
                }
            } else {
                out.push(built);
            }
        }
        let mut compacted: Vec<Value> = out.into_iter().filter(|node| !node.is_null()).collect();
        for node in &mut compacted {
            if !is_node_named(node, "Paragraph") {
                continue;
            }
            let text = lines_of(node, "lines")
                .iter()
                .map(|line| capture_text(line))
                .collect::<Vec<_>>()
                .join("\n");
            let inlines = self.parse_inlines(&text);
            set(node, "inlines", Value::Array(inlines));
        }
        compacted
    }

    // -- inline layer ---------------------------------------------------------

    /// The emphasis captures hold the marked-up run as flat text, so the run
    /// is re-parsed for nested markup (strictly shorter input each time).
    fn nested_inline(&self, payload: &Value) -> Result<Value, crate::Error> {
        let text = capture_text(field(payload, "text").unwrap_or(&Value::Null));
        let mut attrs = Map::new();
        attrs.insert("children".to_string(), Value::Array(self.parse_inlines(&text)));
        Ok(Value::Object(attrs))
    }

    fn interpolation(&self, payload: &Value) -> Result<Value, crate::Error> {
        // The `{ … }` padding spaces are not part of the reference.
        Ok(self.mat(
            "Interpolation",
            [(
                "path",
                Value::String(ruby_strip(&capture_text(
                    field(payload, "path").unwrap_or(&Value::Null),
                ))),
            )],
        ))
    }

    fn insertion(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat("Insertion", [("target", text_field(payload, "target"))]))
    }

    /// `{ type: math.formula, surface: asciimath | w_max }` — an edition 5
    /// typed brace node. The head carries the type and its slots, the run
    /// after the bar is content (parsed for nested markup and typed nodes).
    fn typed_inline(&self, payload: &Value) -> Result<Value, crate::Error> {
        let head = capture_text(field(payload, "head").unwrap_or(&Value::Null));
        let (type_name, fields) = typed_head_parse(&head);
        let content = ruby_strip(&capture_text(
            field(payload, "content").unwrap_or(&Value::Null),
        ));
        let inlines = if content.is_empty() {
            Vec::new()
        } else {
            self.parse_inlines(&content)
        };
        let fields: Vec<Value> = fields
            .into_iter()
            .map(|(name, value)| self.named_value(name, Value::String(value)))
            .collect();
        Ok(self.mat(
            "TypedNode",
            [
                ("type_name", Value::String(type_name)),
                ("fields", Value::Array(fields)),
                ("content", Value::String(content)),
                ("inlines", Value::Array(inlines)),
            ],
        ))
    }

    /// `<hdk>` and `<<paddy>>`: two spellings, one meaning; the capture name
    /// records which, so the serializer can put each back the way it was
    /// written.
    fn cross_reference(&self, payload: &Value, style: &str) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "CrossReference",
            [
                ("target", text_field(payload, "target")),
                ("style", Value::String(style.to_string())),
            ],
        ))
    }

    fn stem(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Stem",
            [
                ("stem_type", text_field(payload, "stem_type")),
                ("content", text_field(payload, "content")),
            ],
        ))
    }

    fn footnote(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Footnote",
            [
                ("note_id", text_field(payload, "id")),
                ("content", text_field(payload, "content")),
            ],
        ))
    }

    fn footnoteref(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "FootnoteReference",
            [
                ("target", text_field(payload, "target")),
                ("content", text_field(payload, "content")),
            ],
        ))
    }

    fn role_span(&self, payload: &Value) -> Result<Value, crate::Error> {
        let text = text_field(payload, "text");
        let inlines = self.parse_inlines(&capture_text(&text));
        Ok(self.mat(
            "RoleSpan",
            [
                ("role", text_field(payload, "role")),
                ("text", text),
                ("inlines", Value::Array(inlines)),
            ],
        ))
    }

    fn link(&self, payload: &Value) -> Result<Value, crate::Error> {
        let target = text_field(payload, "target");
        let text = capture_text(&target);
        let children = vec![self.mat("Text", [("text", Value::String(text))])];
        Ok(self.mat(
            "Link",
            [
                ("target", target),
                ("children", Value::Array(children)),
            ],
        ))
    }

    fn entity(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat("Entity", [("name", text_field(payload, "name"))]))
    }

    fn escape(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat("Escape", [("text", text_field(payload, "text"))]))
    }

    // -- the tree pass ---------------------------------------------------------

    /// Read a block-attribute line's `key: value` declarations
    /// (`DeclarationList.declarations`), as typed entries.
    fn declarations_of(&self, block_attributes: &[Value]) -> Vec<Value> {
        block_attributes
            .iter()
            .flat_map(|line| declaration_items(&capture_text(line)))
            .map(|(key, value)| {
                self.mat(
                    "Attribute",
                    [
                        ("key", Value::String(key)),
                        ("value", Value::String(value)),
                    ],
                )
            })
            .collect()
    }

    /// The block-header lines a node inherits: the anchors, block attributes
    /// and title that precede it (`attach_header`).
    fn attach_header(&self, node: &mut Value, pending: &mut Pending) {
        // The key/value atom classes are the declaration entries themselves
        // and carry no declarations.
        let carries_declarations =
            !matches!(node_name(node), Some("Attribute") | Some("NamedValue"));
        let Some(map) = node.as_object_mut() else {
            return;
        };
        let mut block_attributes: Vec<Value> = pending
            .block_attributes
            .iter()
            .cloned()
            .map(Value::String)
            .collect();
        // A typed block's declaration list is its own block attribute line;
        // the lines before it come first.
        if let Some(Value::Array(existing)) = map.get("block_attributes") {
            block_attributes.extend(existing.iter().cloned());
        }
        let anchors: Vec<Value> = pending
            .anchors
            .iter()
            .cloned()
            .map(Value::String)
            .collect();
        map.insert("anchors".to_string(), Value::Array(anchors));
        // `node.title ||= pending[:title]`: an absent block title leaves the
        // node's own (nil, and therefore absent from the wire).
        let title = pending.title.take();
        if map.get("title").map(Value::is_null).unwrap_or(true) {
            if let Some(title) = title {
                map.insert("title".to_string(), Value::String(title));
            }
        }
        let declarations = self.declarations_of(&block_attributes);
        map.insert(
            "block_attributes".to_string(),
            Value::Array(block_attributes),
        );
        if carries_declarations {
            map.insert("declarations".to_string(), Value::Array(declarations));
        }
        pending.clear();
    }

    /// Assemble the flat block capture into the typed tree: nest sections by
    /// level, attach each block header to the block it precedes, keep a
    /// heading's own attribute run as that section's attribute block, and
    /// promote a terms section's children into terms
    /// (`TreeBuilder#build`).
    fn place_blocks(&self, nodes: &[Value]) -> Result<Vec<Value>, crate::Error> {
        let mut root: Vec<Value> = Vec::new();
        let mut stack: Vec<Frame> = Vec::new();
        let mut pending = Pending::default();
        let mut attribute_target: bool = false;

        for node in nodes {
            // A capture-free match (a blank line inside a `~~~~` body)
            // reaches here as a bare Slice; there is nothing to build from it.
            let Some(map) = node.as_object() else {
                continue;
            };
            if !is_node(node) {
                match map.keys().next().map(String::as_str) {
                    Some("anchor") => pending
                        .anchors
                        .push(capture_text(field(node, "anchor").unwrap_or(node))),
                    Some("block_attribute") => pending
                        .block_attributes
                        .push(capture_text(field(node, "block_attribute").unwrap_or(node))),
                    Some("block_title") => {
                        pending.title = Some(capture_text(
                            field(node, "block_title").unwrap_or(node),
                        ))
                    }
                    _ => {}
                }
                continue;
            }
            match node_name(node) {
                Some("Section") => {
                    let level = field(node, "level").and_then(Value::as_i64).unwrap_or(0);
                    while let Some(top) = stack.last() {
                        if top.level >= level {
                            close_frame(&mut stack, &mut root);
                        } else {
                            break;
                        }
                    }
                    let mut section = node.clone();
                    self.attach_header(&mut section, &mut pending);
                    stack.push(Frame {
                        level,
                        section,
                        blocks: Vec::new(),
                        attributes: Vec::new(),
                    });
                    attribute_target = true;
                }
                Some("Attribute") if attribute_target => {
                    if let Some(frame) = stack.last_mut() {
                        frame.attributes.push(node.clone());
                    } else {
                        root.push(node.clone());
                    }
                }
                _ => {
                    attribute_target = false;
                    let mut block = node.clone();
                    self.attach_header(&mut block, &mut pending);
                    self.promote_fields(&mut block);
                    match stack.last_mut() {
                        Some(frame) => frame.blocks.push(block),
                        None => root.push(block),
                    }
                }
            }
        }
        while !stack.is_empty() {
            close_frame(&mut stack, &mut root);
        }
        self.promote_terms(&mut root);
        Ok(root)
    }
}

/// One open section: its level, the model node, and what it collects.
struct Frame {
    level: i64,
    section: Value,
    blocks: Vec<Value>,
    attributes: Vec<Value>,
}

/// One open brace-block entry: its indent, its key/value, and the entries
/// collected under it.
struct ConfigFrame {
    depth: usize,
    key: Value,
    value: Value,
    map_value: Value,
    entries: Vec<Value>,
}

/// The block-header lines waiting for the block they belong to.
#[derive(Default)]
struct Pending {
    anchors: Vec<String>,
    block_attributes: Vec<String>,
    title: Option<String>,
}

impl Pending {
    fn clear(&mut self) {
        self.anchors.clear();
        self.block_attributes.clear();
        self.title = None;
    }
}

/// Close the innermost open section: its collected blocks and attribute
/// block become the section's own, and the section joins its parent.
fn close_frame(stack: &mut Vec<Frame>, root: &mut Vec<Value>) {
    let Some(frame) = stack.pop() else {
        return;
    };
    let mut section = frame.section;
    if let Some(map) = section.as_object_mut() {
        if !frame.attributes.is_empty() {
            map.insert("attributes".to_string(), Value::Array(frame.attributes));
        }
        map.insert("blocks".to_string(), Value::Array(frame.blocks));
    }
    match stack.last_mut() {
        Some(parent) => parent.blocks.push(section),
        None => root.push(section),
    }
}

impl Ctx<'_, '_> {
    /// The field lines at the head of a typed block fill its type's slots,
    /// so they are the block's fields and not content; a block with no
    /// `type:` declaration is untyped and keeps the lines as content
    /// (`promote_fields`).
    fn promote_fields(&self, block: &mut Value) {
        if !is_node_named(block, "DelimitedBlock") || semantic_type(block).is_none() {
            return;
        }
        let Some(blocks) = block
            .as_object_mut()
            .and_then(|map| map.get_mut("blocks"))
            .and_then(Value::as_array_mut)
        else {
            return;
        };
        let mut fields = Vec::new();
        while let Some(first) = blocks.first() {
            if !is_node_named(first, "Attribute") {
                break;
            }
            let key = capture_text(field(first, "key").unwrap_or(&Value::Null));
            let value = field_clone(first, "value");
            fields.push(self.named_value(key, value));
            blocks.remove(0);
        }
        if fields.is_empty() {
            return;
        }
        set(block, "fields", Value::Array(fields));
    }

    /// A `~~~` child of a terms section is a term: the parent's *declared*
    /// semantic type decides, so the same heading stays a sub-section
    /// everywhere else. Runs after the tree is built, because a term's
    /// fields are the attribute lines of its own body (`promote_terms`).
    fn promote_terms(&self, nodes: &mut Vec<Value>) {
        for node in nodes.iter_mut() {
            if !is_node_named(node, "Section") {
                continue;
            }
            let terms = semantic_type(node)
                .map(|kind| kind.ends_with(TERMS_TYPE_SUFFIX))
                .unwrap_or(false);
            let level = field(node, "level").and_then(Value::as_i64).unwrap_or(0);
            let Some(blocks) = node
                .as_object_mut()
                .and_then(|map| map.get_mut("blocks"))
                .and_then(Value::as_array_mut)
            else {
                continue;
            };
            for child in blocks.iter_mut() {
                if terms
                    && is_node_named(child, "Section")
                    && field(child, "level").and_then(Value::as_i64) == Some(level + 1)
                {
                    *child = self.term_from_section(child);
                }
            }
            self.promote_terms(blocks);
        }
    }

    /// Build a term from a terms section: every attribute line of the
    /// heading's block is a term field, whether it landed in the section's
    /// attribute block or in its body (`build_term_from_section`).
    fn term_from_section(&self, section: &Value) -> Value {
        let mut fields: Vec<(String, Value)> = Vec::new();
        let push = |key: String, value: Value, fields: &mut Vec<(String, Value)>| {
            match fields.iter_mut().find(|(name, _)| *name == key) {
                Some((_, existing)) => *existing = value,
                None => fields.push((key, value)),
            }
        };
        for attribute in capture_items(field(section, "attributes").unwrap_or(&Value::Null)) {
            let key = capture_text(field(attribute, "key").unwrap_or(&Value::Null));
            let value = field_clone(attribute, "value");
            push(key, value, &mut fields);
        }
        let mut body = Vec::new();
        for child in capture_items(field(section, "blocks").unwrap_or(&Value::Null)) {
            if is_node_named(child, "Attribute") {
                let key = capture_text(field(child, "key").unwrap_or(&Value::Null));
                let value = field_clone(child, "value");
                push(key, value, &mut fields);
            } else {
                body.push(child.clone());
            }
        }
        let value_of = |key: &str, fields: &Vec<(String, Value)>| {
            fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
                .unwrap_or(Value::Null)
        };
        let named: Vec<Value> = fields
            .iter()
            .map(|(key, value)| self.named_value(key.clone(), value.clone()))
            .collect();
        let anchor = {
            let r = value_of("r", &fields);
            if !r.is_null() {
                r
            } else {
                capture_items(field(section, "anchors").unwrap_or(&Value::Null))
                    .first()
                    .map(|item| (*item).clone())
                    .unwrap_or(Value::Null)
            }
        };
        let text = match field(section, "title") {
            Some(Value::String(text)) => Value::String(text.clone()),
            _ => Value::Null,
        };
        self.mat(
            "Term",
            [
                ("anchor", anchor),
                ("text", text),
                ("alternatives", Value::Array(split_list(&value_of("alt", &fields)))),
                ("deprecated", value_of("deprecated", &fields)),
                ("domain", value_of("domain", &fields)),
                ("definition", value_of("def", &fields)),
                ("example", value_of("example", &fields)),
                ("language", value_of("language", &fields)),
                ("source", value_of("source", &fields)),
                ("fields", Value::Array(named)),
                ("body", Value::Array(body)),
            ],
        )
    }

    /// A `key: value` field pair as its typed model.
    fn named_value(&self, key: String, value: Value) -> Value {
        self.mat(
            "NamedValue",
            [("name", Value::String(key)), ("value", value)],
        )
    }
}

/// The `type:` suffix that turns a section's `~~~` children into terms
/// (`Ceradoc::Selagraph::Parser::TERMS_TYPE_SUFFIX`).
const TERMS_TYPE_SUFFIX: &str = ".terms_and_defs";

/// The value of a node's `type:` declaration — a section reads its own
/// attribute block first, then the lines before it (`Section#declaration`).
fn semantic_type(node: &Value) -> Option<String> {
    let lists = ["attributes", "declarations"];
    lists.iter().find_map(|list| {
        capture_items(field(node, list).unwrap_or(&Value::Null))
            .into_iter()
            .find(|entry| field(entry, "key").and_then(Value::as_str) == Some("type"))
            .map(|entry| capture_text(field(entry, "value").unwrap_or(&Value::Null)))
            .filter(|value| !value.is_empty())
    })
}

// ---------------------------------------------------------------------------
// Declaration lists and property lists
// ---------------------------------------------------------------------------

/// The `key: value` declarations of a block attribute line, in source order
/// (`DeclarationList.declarations`). A comma inside a quoted AsciiDoc value
/// belongs to the value, not to the item list.
fn declaration_items(text: &str) -> Vec<(String, String)> {
    declaration_parts(text)
        .into_iter()
        .filter_map(|item| {
            let (name, value) = item.split_once(':')?;
            if !is_declaration_name(name.trim()) {
                return None;
            }
            Some((name.trim().to_string(), ruby_strip(value)))
        })
        .collect()
}

fn declaration_parts(text: &str) -> Vec<String> {
    if ruby_strip(text).is_empty() {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for character in text.chars() {
        match quote {
            Some(open) => {
                current.push(character);
                if character == open {
                    quote = None;
                }
            }
            None if character == '"' || character == '\'' => {
                quote = Some(character);
                current.push(character);
            }
            None if character == ',' => {
                items.push(ruby_strip(&current));
                current = String::new();
            }
            None => current.push(character),
        }
    }
    items.push(ruby_strip(&current));
    items.retain(|item| !item.is_empty());
    items
}

/// `name` or a dotted `module.name`, exactly the names the grammar's
/// `dotted_name` accepts (`DeclarationList::NAME`).
fn is_declaration_name(name: &str) -> bool {
    let segments: Vec<&str> = name.split('.').collect();
    !segments.is_empty()
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        })
}

/// A declaration's property list — `requires: title, allows: [paragraph,
/// list]` — as its key/value pairs (`properties_of`).
fn properties_of(body: &str) -> Vec<(String, String)> {
    property_parts(body)
        .into_iter()
        .filter_map(|part| {
            let (key, value) = part.split_once(':')?;
            Some((ruby_strip(key), ruby_strip(value)))
        })
        .collect()
}

/// The parts of a property list: commas or newlines separate properties,
/// while a comma inside brackets or parentheses belongs to the value
/// (`property_parts`).
fn property_parts(body: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for character in body.chars() {
        match character {
            '[' | '(' => {
                depth += 1;
                current.push(character);
            }
            ']' | ')' => {
                depth -= 1;
                current.push(character);
            }
            ',' | '\n' if depth == 0 => {
                parts.push(current.clone());
                current = String::new();
            }
            _ => current.push(character),
        }
    }
    parts.push(current);
    parts
        .into_iter()
        .map(|part| ruby_strip(&part))
        .filter(|part| !part.is_empty())
        .collect()
}

fn property<'a>(properties: &'a [(String, String)], key: &str) -> Value {
    properties
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| Value::String(value.clone()))
        .unwrap_or(Value::Null)
}

fn field_clone(value: &Value, key: &str) -> Value {
    field(value, key).cloned().unwrap_or(Value::Null)
}
