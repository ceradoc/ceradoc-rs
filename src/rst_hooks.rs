//! Native Rust implementations of the reStructuredText bindings hooks
//! (`grammar/ceradoc-rst.bindings.yml`): the semantic residue of
//! `Ceradoc::Rst::Parser` and `Ceradoc::Rst::TableBuilder`, applied to the
//! inflated capture tree (ceradoc/ceradoc-rs#31).
//!
//! reStructuredText is a STRUCTURAL grammar: every block rule wraps its
//! captures in one named capture, so every rule is keyed on that single name
//! and declares no `captures` — the evaluator hands each hook the wrapped
//! payload as `node`, which is the `node[kind]` the Ruby builder reads.
//!
//! The two recursive re-entries the Ruby parser makes are the engine's own
//! entry parses: a nested, de-indented body re-parses through the artifact's
//! `blocks` entry (`Parser#parse_body`), and a paragraph's inline run through
//! its `inline` entry (`Parser#parse_inline`). `document` — the root — is a
//! third entry, so a nested body never builds a second Document node and the
//! document-wide transforms (title promotion, section-level normalization)
//! run exactly once.

use serde_json::{Map, Value};

use crate::hooks::{
    capture_items, capture_text, field, field_clone, is_node, is_node_named, ruby_strip, HookEnv,
};
use crate::wire;

/// Apply a named reStructuredText hook to the inflated attributes of one
/// bound node.
pub(crate) fn apply(
    name: &str,
    attrs: &Map<String, Value>,
    env: &HookEnv,
) -> Result<Value, crate::Error> {
    let hooks = Hooks { layer: env.layer };
    let payload = attrs.get("node").unwrap_or(&Value::Null);
    match name {
        "document" => hooks.document(payload, env),
        "section" => hooks.section(payload, env),
        "transition" => hooks.transition(payload),
        "paragraph" => hooks.paragraph(payload, env),
        "bullet_list" => hooks.bullet_list(payload),
        "enumerated_list" => hooks.enumerated_list(payload),
        "list_item" => hooks.list_item(payload, env),
        "definition_term" => hooks.definition_term(payload, env),
        "definition_list" => hooks.definition_list(payload),
        "field" => hooks.field(payload, env),
        "field_list" => hooks.field_list(payload),
        "block_quote" => hooks.block_quote(payload, env),
        "line_block" => hooks.line_block(payload, env),
        "literal_block" => hooks.literal_block(payload),
        "doctest_block" => hooks.doctest_block(payload),
        "directive" => hooks.directive(payload, env),
        "directive_option" => hooks.directive_option(payload),
        "labeled" => hooks.labeled(payload, env),
        "substitution" => hooks.substitution(payload, env),
        "target" => hooks.target(payload),
        "comment" => hooks.comment(payload, env),
        "grid_table" => hooks.table(payload, env, TableStyle::Grid),
        "simple_table" => hooks.table(payload, env, TableStyle::Simple),
        "inline_text" => hooks.inline_text(payload),
        "escaped" => hooks.escaped(payload),
        "inline_container" => hooks.inline_container(payload),
        "literal" => hooks.literal(payload),
        "interpreted" => hooks.interpreted(payload, env),
        "reference" => hooks.reference(payload, env, false),
        "anonymous_reference" => hooks.reference(payload, env, true),
        "footnote_reference" => hooks.labelled_reference(payload, "FootnoteReference"),
        "citation_reference" => hooks.labelled_reference(payload, "CitationReference"),
        "substitution_reference" => hooks.named_reference(payload, "SubstitutionReference"),
        "inline_target" => hooks.named_reference(payload, "InlineTarget"),
        other => Err(format!("unknown reStructuredText hook {other:?}")),
    }
}

/// The hook set, bound to the layer it materializes through.
struct Hooks {
    layer: &'static str,
}

// ---------------------------------------------------------------------------
// Capture-tree helpers (the Ruby parser's private accessors)
// ---------------------------------------------------------------------------

/// Ruby `Parser#text_of`: a capture's plain text.
fn text_of(value: &Value) -> String {
    capture_text(value)
}

/// Ruby `Parser#lines_of`: the captured lines of a raw body, blank lines
/// kept — they are significant inside literal and directive bodies.
fn lines_of(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                lines_of(item, out);
            }
        }
        Value::Object(map) => {
            if let Some(line) = map.get("ln") {
                out.push(text_of(line));
                return;
            }
            // A line capture the inline `text` rule also claims (`doctest_line`)
            // arrives materialized; its text is still the line.
            if is_node(value) {
                out.push(capture_text(value));
                return;
            }
            for item in map.values() {
                lines_of(item, out);
            }
        }
        other => out.push(text_of(other)),
    }
}

fn lines(value: &Value) -> Vec<String> {
    let mut out = Vec::new();
    lines_of(value, &mut out);
    out
}

/// Ruby `Parser#trim_trailing_blanks`.
fn trim_trailing_blanks(lines: Vec<String>) -> Vec<String> {
    let last = lines.iter().rposition(|line| !ruby_strip(line).is_empty());
    match last {
        None => lines,
        Some(last) => lines.into_iter().take(last + 1).collect(),
    }
}

/// Ruby `Parser#deindent`: strip the body's common indentation.
fn deindent(lines: Vec<String>) -> Vec<String> {
    let min = lines
        .iter()
        .filter(|line| !ruby_strip(line).is_empty())
        .map(|line| leading_spaces(line))
        .min()
        .unwrap_or(0);
    if min == 0 {
        return lines;
    }
    lines
        .into_iter()
        .map(|line| {
            let length = line.chars().count();
            if length <= min {
                String::new()
            } else {
                line.chars().skip(min).collect()
            }
        })
        .collect()
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|char| *char == ' ').count()
}

/// Ruby `Parser#body_text`: a captured body's de-indented text.
fn body_text(value: &Value) -> String {
    deindent(trim_trailing_blanks(lines(value))).join("\n")
}

/// Ruby `Parser#present`: an empty capture is an absent one.
fn present(text: String) -> Value {
    if text.is_empty() {
        Value::Null
    } else {
        Value::String(text)
    }
}

/// Ruby `Parser#plain_text`: the plain-text projection of a capture that
/// also carries inline markup.
///
/// The block rules capture a line verbatim — backslash escapes included —
/// while the inline entry reads `\|` as `|`. `text`, which the serializers
/// that escape inline markup write back, must carry the text the escapes
/// spell: keeping the backslashes there makes every serialize pass escape
/// them again and the output stops being a fixed point
/// (ceradoc/ceradoc-ruby#731, #732). Only the nodes whose serializer
/// re-escapes `children` unescape.
fn plain_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(char) = chars.next() {
        if char == '\\' {
            if let Some(escaped) = chars.next() {
                out.push(escaped);
                continue;
            }
        }
        out.push(char);
    }
    out
}

/// Ruby `Parser#fold_lines`: reStructuredText has no inline hard break.
fn fold_lines(text: &str) -> String {
    text.replace("\r\n", " ").replace('\n', " ")
}

/// Ruby `String#[]` at index 0: the first character, or nothing.
fn first_char(text: &str) -> Value {
    match text.chars().next() {
        Some(char) => Value::String(char.to_string()),
        None => Value::Null,
    }
}

/// Materialize a model of `layer` from attribute pairs, dropping the
/// attributes the generated lutaml writer leaves off the wire (an unset
/// scalar and an empty collection both serialize as an absent key).
fn mat<'a>(layer: &str, model: &str, pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    wire::materialize(layer, model, &attrs_of(pairs))
}

/// The attribute map a hook hands back, with the absent values removed: the
/// generated lutaml writer serializes neither an unset scalar nor an empty
/// collection.
fn attrs_of<'a>(pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Map<String, Value> {
    let mut attrs = Map::new();
    for (key, value) in pairs {
        match &value {
            Value::Null => continue,
            Value::Array(items) if items.is_empty() => continue,
            _ => {}
        }
        attrs.insert(key.to_string(), value);
    }
    attrs
}

impl Hooks {
    fn mat<'a>(&self, model: &str, pairs: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
        mat(self.layer, model, pairs)
    }

    // -- recursive re-entries ----------------------------------------------

    /// Ruby `Parser#parse_inline`: re-enter the artifact's `inline` entry on
    /// the paragraph's folded text (reStructuredText has no inline hard
    /// break, so its line endings fold to spaces first).
    fn parse_inlines(&self, env: &HookEnv, text: &str) -> Result<Vec<Value>, crate::Error> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let folded = text.replace("\r\n", " ").replace('\n', " ");
        let run = env
            .parse_entry("inline", &folded)
            .map_err(|err| format!("inline entry: {err}"))?;
        let mut inlines = Vec::new();
        for node in capture_items(&run) {
            merge_inline(&mut inlines, self.build_inline(node, env)?);
        }
        Ok(inlines)
    }

    /// Ruby `Parser#build_inline`: an unbound capture is its own text.
    fn build_inline(&self, node: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        if !node.is_object() || !is_node(node) {
            return Ok(self.mat("Text", [("text", Value::String(text_of(node)))]));
        }
        let _ = env;
        Ok(node.clone())
    }

    /// Ruby `Parser#parse_body`: re-enter the artifact's `blocks` entry on a
    /// nested body's de-indented text.
    fn parse_body(&self, env: &HookEnv, value: &Value) -> Result<Vec<Value>, crate::Error> {
        let text = body_text(value);
        if ruby_strip(&text).is_empty() {
            return Ok(Vec::new());
        }
        let blocks = env
            .parse_entry("blocks", &text)
            .map_err(|err| format!("blocks entry: {err}"))?;
        Ok(blocks_of(&blocks))
    }

    // -- root --------------------------------------------------------------

    /// The root block sequence, assembled into a Document and run through the
    /// two document-wide transforms the Ruby parser applies once per
    /// document: docutils' document-title promotion and the section-level
    /// normalization that makes the outermost section level 1.
    fn document(&self, node: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let _ = env;
        let mut blocks = blocks_of(node);
        // reStructuredText assigns section hierarchy by order of first use of
        // an adornment style, so the levels are a document-wide walk in
        // document order — the order the Ruby builder assigns them in.
        let mut levels: Vec<String> = Vec::new();
        for block in &mut blocks {
            assign_section_levels(block, &mut levels);
        }
        let title = promote_document_title(self.layer, &mut blocks);
        normalize_section_levels(&mut blocks);
        Ok(self.mat(
            "Document",
            [
                ("title", title.unwrap_or(Value::Null)),
                ("blocks", Value::Array(blocks)),
            ],
        ))
    }

    // -- sections ----------------------------------------------------------

    /// A title line underlined (and optionally overlined) with one repeated
    /// adornment character. The hierarchy level is assigned per document by
    /// {Hooks::document}; the hook carries the adornment it is derived from.
    fn section(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let overline = text_of(field(payload, "overline").unwrap_or(&Value::Null));
        let underline = first_char(&text_of(
            field(payload, "underline").unwrap_or(&Value::Null),
        ));
        let title = ruby_strip(&text_of(field(payload, "title").unwrap_or(&Value::Null)));
        let children = self.parse_inlines(env, &title)?;
        Ok(self.mat(
            "Section",
            [
                ("level", Value::Number(1.into())),
                ("title", Value::String(title)),
                ("children", Value::Array(children)),
                ("adornment", underline),
                ("overline", Value::Bool(!overline.is_empty())),
            ],
        ))
    }

    fn transition(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat("Transition", [("adornment", first_char(&text_of(payload)))]))
    }

    // -- blocks ------------------------------------------------------------

    fn paragraph(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let raw = ruby_strip(&lines(payload).join("\n"));
        // The plain-text projection folds the line endings exactly as the
        // inline entry does: the serializer writes the folded run, so a
        // `content` that still held the source's line breaks would differ
        // from it on every re-parse (ceradoc/ceradoc-ruby#731).
        let text = plain_text(&fold_lines(&raw));
        let children = self.parse_inlines(env, &raw)?;
        Ok(self.mat(
            "Paragraph",
            [
                ("text", Value::String(text)),
                ("children", Value::Array(children)),
            ],
        ))
    }

    /// Ruby `Parser#items_of`: the typed items of a captured list.
    fn items_of(payload: &Value, model: &str) -> Vec<Value> {
        capture_items(payload)
            .into_iter()
            .filter(|item| is_node_named(item, model))
            .cloned()
            .collect()
    }

    fn bullet_list(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "BulletList",
            [("items", Value::Array(Self::items_of(payload, "ListItem")))],
        ))
    }

    /// One hook builds several models: the grammar gathers every
    /// blank-line-separated enumerated item into one list, and docutils
    /// starts a new list whenever the enumerator family changes (`1.` arabic
    /// vs `a.` alpha vs `#.` auto, and the `.` vs `)` suffix), so the merged
    /// run splits back apart here (`split_enumerator_families`).
    fn enumerated_list(&self, payload: &Value) -> Result<Value, crate::Error> {
        let items = Self::items_of(payload, "ListItem");
        let mut out: Vec<Value> = Vec::new();
        for group in split_enumerator_families(&items) {
            let enumerator = group
                .first()
                .and_then(|item| field(item, "marker"))
                .cloned()
                .unwrap_or(Value::Null);
            out.push(self.mat(
                "EnumeratedList",
                [("enumerator", enumerator), ("items", Value::Array(group))],
            ));
        }
        Ok(Value::Array(out))
    }

    fn list_item(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let raw = ruby_strip(&text_of(field(payload, "text").unwrap_or(&Value::Null)));
        let children = self.parse_inlines(env, &raw)?;
        let blocks = self.parse_body(env, field(payload, "body").unwrap_or(&Value::Null))?;
        Ok(self.mat(
            "ListItem",
            [
                (
                    "marker",
                    present(text_of(field(payload, "marker").unwrap_or(&Value::Null))),
                ),
                ("text", Value::String(plain_text(&raw))),
                ("children", Value::Array(children)),
                ("blocks", Value::Array(blocks)),
            ],
        ))
    }

    /// One definition-list entry: a term and the single definition the
    /// grammar attaches to it (`build_definition_list`).
    fn definition_term(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let raw = ruby_strip(&text_of(field(payload, "term").unwrap_or(&Value::Null)));
        let children = self.parse_inlines(env, &raw)?;
        let blocks = self.parse_body(env, field(payload, "definition").unwrap_or(&Value::Null))?;
        let definition = self.mat("Definition", [("blocks", Value::Array(blocks))]);
        Ok(self.mat(
            "DefinitionTerm",
            [
                ("text", Value::String(plain_text(&raw))),
                ("children", Value::Array(children)),
                ("definitions", Value::Array(vec![definition])),
            ],
        ))
    }

    fn definition_list(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "DefinitionList",
            [(
                "items",
                Value::Array(Self::items_of(payload, "DefinitionTerm")),
            )],
        ))
    }

    /// A docinfo / field-list field: its value line is inline content, its
    /// body is nested blocks (`build_field_list`).
    fn field(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let value = ruby_strip(&text_of(field(payload, "text").unwrap_or(&Value::Null)));
        let children = self.parse_inlines(env, &value)?;
        let blocks = self.parse_body(env, field(payload, "body").unwrap_or(&Value::Null))?;
        Ok(self.mat(
            "Field",
            [
                (
                    "name",
                    Value::String(ruby_strip(&text_of(
                        field(payload, "name").unwrap_or(&Value::Null),
                    ))),
                ),
                ("value", Value::String(value)),
                ("children", Value::Array(children)),
                ("blocks", Value::Array(blocks)),
            ],
        ))
    }

    fn field_list(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "FieldList",
            [("fields", Value::Array(Self::items_of(payload, "Field")))],
        ))
    }

    fn block_quote(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let blocks = self.parse_body(env, payload)?;
        Ok(self.mat("BlockQuote", [("blocks", Value::Array(blocks))]))
    }

    /// A line block's lines: the grammar merges each line's captures into the
    /// block's own payload, so the hook filters the line captures out itself
    /// (`build_line_block`).
    fn line_block(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let mut out = Vec::new();
        for line in capture_items(payload) {
            let Some(text_value) = field(line, "text") else {
                continue;
            };
            let text = text_of(text_value);
            let indent = text_of(field(line, "indent").unwrap_or(&Value::Null))
                .chars()
                .count();
            let children = self.parse_inlines(env, &text)?;
            out.push(self.mat(
                "LineBlockLine",
                [
                    ("indent", Value::Number((indent as i64).into())),
                    ("text", Value::String(plain_text(&text))),
                    ("children", Value::Array(children)),
                ],
            ));
        }
        Ok(self.mat("LineBlock", [("lines", Value::Array(out))]))
    }

    fn literal_block(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "LiteralBlock",
            [(
                "content",
                Value::String(body_text(field(payload, "content").unwrap_or(&Value::Null))),
            )],
        ))
    }

    fn doctest_block(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "DoctestBlock",
            [(
                "content",
                Value::String(ruby_strip(&lines(payload).join("\n"))),
            )],
        ))
    }

    /// `.. name:: argument` with its options and body. A directive whose body
    /// is verbatim source code is a literal block carrying the directive and
    /// its language (`CODE_DIRECTIVES`).
    fn directive(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let name = text_of(field(payload, "name").unwrap_or(&Value::Null));
        let argument = present(ruby_strip(&text_of(
            field(payload, "argument").unwrap_or(&Value::Null),
        )));
        let content = body_text(field(payload, "body").unwrap_or(&Value::Null));
        if CODE_DIRECTIVES.contains(&name.as_str()) {
            return Ok(self.mat(
                "LiteralBlock",
                [
                    ("content", Value::String(content)),
                    ("language", argument),
                    ("directive", Value::String(name)),
                ],
            ));
        }
        let options = Self::items_of(
            field(payload, "options").unwrap_or(&Value::Null),
            "DirectiveOption",
        );
        let blocks = self.parse_body(env, field(payload, "body").unwrap_or(&Value::Null))?;
        // `content` declares `''` as its default, so an empty one is an
        // absent value on the wire.
        let content = if content.is_empty() {
            Value::Null
        } else {
            Value::String(content)
        };
        Ok(self.mat(
            "Directive",
            [
                ("name", Value::String(name)),
                ("argument", argument),
                ("options", Value::Array(options)),
                ("content", content),
                ("blocks", Value::Array(blocks)),
            ],
        ))
    }

    fn directive_option(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "DirectiveOption",
            [
                (
                    "name",
                    Value::String(text_of(field(payload, "name").unwrap_or(&Value::Null))),
                ),
                (
                    "value",
                    present(text_of(field(payload, "value").unwrap_or(&Value::Null))),
                ),
            ],
        ))
    }

    /// `.. [label] text` — a footnote and a citation are built alike
    /// (`build_labeled`); the rule's `model` decides which class results.
    fn labeled(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let text = present(text_of(field(payload, "text").unwrap_or(&Value::Null)));
        let children = if text.is_null() {
            Vec::new()
        } else {
            self.parse_inlines(env, &text_of(&text))?
        };
        let content = if text.is_null() {
            Value::String(body_text(field(payload, "body").unwrap_or(&Value::Null)))
        } else {
            text
        };
        let blocks = self.parse_body(env, field(payload, "body").unwrap_or(&Value::Null))?;
        // The hook serves two rules; the rule's `model` names the class.
        Ok(Value::Object(attrs_of([
            (
                "label",
                Value::String(text_of(field(payload, "label").unwrap_or(&Value::Null))),
            ),
            ("content", content),
            ("children", Value::Array(children)),
            ("blocks", Value::Array(blocks)),
        ])))
    }

    fn substitution(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let argument = present(text_of(field(payload, "argument").unwrap_or(&Value::Null)));
        let children = if argument.is_null() {
            Vec::new()
        } else {
            self.parse_inlines(env, &text_of(&argument))?
        };
        Ok(self.mat(
            "SubstitutionDefinition",
            [
                (
                    "name",
                    Value::String(text_of(field(payload, "name").unwrap_or(&Value::Null))),
                ),
                (
                    "directive",
                    Value::String(text_of(field(payload, "directive").unwrap_or(&Value::Null))),
                ),
                ("argument", argument),
                ("children", Value::Array(children)),
            ],
        ))
    }

    /// An internal target (`.. _name: uri`); its backquotes are spelling.
    fn target(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Target",
            [
                (
                    "name",
                    present(
                        text_of(field(payload, "name").unwrap_or(&Value::Null)).replace('`', ""),
                    ),
                ),
                (
                    "uri",
                    present(text_of(field(payload, "uri").unwrap_or(&Value::Null))),
                ),
            ],
        ))
    }

    fn comment(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let blocks = self.parse_body(env, field(payload, "body").unwrap_or(&Value::Null))?;
        Ok(self.mat(
            "Comment",
            [
                (
                    "text",
                    present(text_of(field(payload, "text").unwrap_or(&Value::Null))),
                ),
                ("blocks", Value::Array(blocks)),
            ],
        ))
    }

    /// A grid (`+---+`) or simple (`====  ====`) table: the grammar
    /// recognizes the flavour, the hook works out the cell geometry
    /// (`Ceradoc::Rst::TableBuilder`).
    fn table(&self, payload: &Value, env: &HookEnv, style: TableStyle) -> Result<Value, Error> {
        let lines = lines(payload);
        let (rows, header_rows) = match style {
            TableStyle::Grid => build_grid(&lines, self, env)?,
            TableStyle::Simple => build_simple(&lines, self, env)?,
        };
        let model = match style {
            TableStyle::Grid => "GridTable",
            TableStyle::Simple => "SimpleTable",
        };
        Ok(self.mat(
            model,
            [
                ("rows", Value::Array(rows)),
                ("header_rows", Value::Number(header_rows.into())),
            ],
        ))
    }

    // -- inlines -----------------------------------------------------------

    fn inline_text(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat("Text", [("text", Value::String(text_of(payload)))]))
    }

    /// `\x`: the escape character is not part of the text.
    fn escaped(&self, payload: &Value) -> Result<Value, crate::Error> {
        let text = text_of(payload);
        let text = text.chars().skip(1).collect::<String>();
        Ok(self.mat("Text", [("text", Value::String(text))]))
    }

    /// An emphasis/strong run: its captured children are the model's own
    /// inline collection.
    fn inline_container(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(Value::Object(attrs_of([(
            "children",
            Value::Array(inline_run(self.layer, payload)),
        )])))
    }

    /// ``` ``text`` ```: the text as written, with no nested run.
    fn literal(&self, payload: &Value) -> Result<Value, crate::Error> {
        Ok(self.mat(
            "Literal",
            [(
                "text",
                Value::String(text_of(field(payload, "text").unwrap_or(&Value::Null))),
            )],
        ))
    }

    /// `:role:`text`` and the role-less `` `text` `` spelling.
    fn interpreted(&self, payload: &Value, env: &HookEnv) -> Result<Value, crate::Error> {
        let text = text_of(field(payload, "text").unwrap_or(&Value::Null));
        let children = self.parse_inlines(env, &text)?;
        Ok(self.mat(
            "InterpretedText",
            [
                (
                    "role",
                    present(text_of(field(payload, "role").unwrap_or(&Value::Null))),
                ),
                ("text", Value::String(text)),
                ("children", Value::Array(children)),
            ],
        ))
    }

    /// `` `text <target>`_ `` and its phrase and anonymous spellings.
    fn reference(&self, payload: &Value, env: &HookEnv, anonymous: bool) -> Result<Value, Error> {
        let text = text_of(field(payload, "text").unwrap_or(&Value::Null));
        let children = self.parse_inlines(env, &text)?;
        Ok(self.mat(
            "Reference",
            [
                ("text", Value::String(text)),
                (
                    "target",
                    present(text_of(field(payload, "target").unwrap_or(&Value::Null))),
                ),
                ("anonymous", Value::Bool(anonymous)),
                ("children", Value::Array(children)),
            ],
        ))
    }

    fn labelled_reference(&self, payload: &Value, model: &str) -> Result<Value, crate::Error> {
        Ok(self.mat(
            model,
            [(
                "label",
                Value::String(text_of(field(payload, "label").unwrap_or(&Value::Null))),
            )],
        ))
    }

    fn named_reference(&self, payload: &Value, model: &str) -> Result<Value, crate::Error> {
        Ok(self.mat(
            model,
            [(
                "name",
                Value::String(text_of(field(payload, "name").unwrap_or(&Value::Null))),
            )],
        ))
    }
}

/// The model nodes of a captured block run: Ruby `build_blocks` concatenates
/// the models a rule built (a hook may build several) and drops the captures
/// no rule claims.
fn blocks_of(value: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for item in capture_items(value) {
        match item {
            Value::Array(_) => out.extend(blocks_of(item)),
            other if is_node(other) => out.push(other.clone()),
            _ => {}
        }
    }
    out
}

/// The inline run a capture holds, flattened (Ruby `build_inlines` is a
/// `flat_map`).
fn inline_run(layer: &str, value: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for item in capture_items(value) {
        match item {
            Value::Array(_) => out.extend(inline_run(layer, item)),
            other if is_node(other) => merge_inline(&mut out, other.clone()),
            other => merge_inline(
                &mut out,
                mat(layer, "Text", [("text", Value::String(text_of(other)))]),
            ),
        }
    }
    out
}

/// Ruby `Parser#merge_inline`: adjacent text runs are one run — the grammar
/// restarts a text capture at every potential markup character.
fn merge_inline(inlines: &mut Vec<Value>, inline: Value) {
    if let (Some(last), true) = (inlines.last_mut(), is_node_named(&inline, "Text")) {
        if is_node_named(last, "Text") {
            let joined = format!("{}{}", text_of(last), text_of(&inline));
            if let Some(map) = last.as_object_mut() {
                map.insert("text".to_string(), Value::String(joined));
            }
            return;
        }
    }
    inlines.push(inline);
}

// ---------------------------------------------------------------------------
// Document-wide section levels
// ---------------------------------------------------------------------------

/// The adornment styles already used, in order of first use — docutils'
/// document-wide section hierarchy (`Parser#level_for`).
fn level_for(levels: &mut Vec<String>, key: String) -> i64 {
    match levels.iter().position(|used| *used == key) {
        Some(index) => (index + 1) as i64,
        None => {
            levels.push(key);
            levels.len() as i64
        }
    }
}

/// Assign every section its document-wide hierarchy level, walking the tree
/// in document order — the order the Ruby builder assigns them in, since a
/// nested body is parsed at the point its parent block is built.
fn assign_section_levels(value: &mut Value, levels: &mut Vec<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                assign_section_levels(item, levels);
            }
        }
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("Section") {
                let adornment = map
                    .get("adornment")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let overline = map
                    .get("overline")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                // A section's overline repeats its underline character
                // (docutils requires the pair to match), so the flag and the
                // adornment identify the style.
                let key = if overline {
                    format!("{adornment}\u{8}{adornment}")
                } else {
                    format!("\u{8}{adornment}")
                };
                let level = level_for(levels, key);
                map.insert("level".to_string(), Value::Number(level.into()));
            }
            for child in map.values_mut() {
                assign_section_levels(child, levels);
            }
        }
        _ => {}
    }
}

/// docutils' "document title" transform: a document whose only top-level
/// section is also its first block promotes that section's title to the
/// document title (`Parser#promote_document_title`).
fn promote_document_title(layer: &str, blocks: &mut Vec<Value>) -> Option<Value> {
    if !blocks
        .first()
        .is_some_and(|block| is_node_named(block, "Section"))
    {
        return None;
    }
    let top = blocks[0].get("level").cloned();
    let shares_top = blocks[1..]
        .iter()
        .any(|block| is_node_named(block, "Section") && block.get("level") == top.as_ref());
    if shares_top {
        return None;
    }
    let section = blocks.remove(0);
    let attrs = attrs_of([
        ("text", field_clone(&section, "title")),
        ("children", field_clone(&section, "children")),
        ("adornment", field_clone(&section, "adornment")),
    ]);
    // The promoted section's own blocks (always empty: the grammar spells a
    // section as a title alone) would become the document's first blocks.
    if let Some(nested) = field(&section, "blocks").and_then(Value::as_array) {
        let nested = nested.to_vec();
        for (index, block) in nested.into_iter().enumerate() {
            blocks.insert(index, block);
        }
    }
    Some(wire::materialize(layer, "Title", &attrs))
}

/// Renumber the top-level sections so the outermost is level 1 — the level
/// the other spokes use (`Parser#normalize_section_levels`). Only the
/// document's own blocks are renumbered: a section nested in a directive or
/// a list item keeps its document-wide level, exactly as the Ruby lane
/// leaves it.
fn normalize_section_levels(blocks: &mut [Value]) {
    let mut mapping: Vec<i64> = Vec::new();
    for block in blocks.iter_mut() {
        if !is_node_named(block, "Section") {
            continue;
        }
        let raw = block.get("level").and_then(Value::as_i64).unwrap_or(1);
        let level = match mapping.iter().position(|used| *used == raw) {
            Some(index) => (index + 1) as i64,
            None => {
                mapping.push(raw);
                mapping.len() as i64
            }
        };
        if let Some(map) = block.as_object_mut() {
            map.insert("level".to_string(), Value::Number(level.into()));
        }
    }
}

// ---------------------------------------------------------------------------
// Enumerated-list families
// ---------------------------------------------------------------------------

/// docutils starts a new enumerated list whenever the enumerator family
/// changes, so a merged run splits apart (`Parser#split_enumerator_families`,
/// a `chunk_while` over consecutive pairs).
fn split_enumerator_families(items: &[Value]) -> Vec<Vec<Value>> {
    let mut groups: Vec<Vec<Value>> = Vec::new();
    for item in items {
        let family = enumerator_family(field(item, "marker").and_then(Value::as_str).unwrap_or(""));
        match groups.last_mut() {
            Some(group)
                if group.last().is_some_and(|last| {
                    enumerator_family(field(last, "marker").and_then(Value::as_str).unwrap_or(""))
                        == family
                }) =>
            {
                group.push(item.clone())
            }
            _ => groups.push(vec![item.clone()]),
        }
    }
    groups
}

/// `Parser#enumerator_family`: the numeral kind and the delimiter suffix.
fn enumerator_family(marker: &str) -> (Family, char) {
    let body: String = marker
        .chars()
        .take_while(|char| *char != '.' && *char != ')')
        .collect();
    let suffix = if marker.ends_with(')') { ')' } else { '.' };
    let family = if body.chars().all(|char| char == '#') && !body.is_empty() {
        Family::Auto
    } else if !body.is_empty() && body.chars().all(|char| char.is_ascii_digit()) {
        Family::Arabic
    } else if !body.is_empty() && body.chars().all(|char| char.is_ascii_lowercase()) {
        Family::LowerAlpha
    } else if !body.is_empty() && body.chars().all(|char| char.is_ascii_uppercase()) {
        Family::UpperAlpha
    } else {
        Family::Other
    };
    (family, suffix)
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Family {
    Auto,
    Arabic,
    LowerAlpha,
    UpperAlpha,
    Other,
}

/// Directives whose body is verbatim source code (`Parser::CODE_DIRECTIVES`).
const CODE_DIRECTIVES: [&str; 4] = ["code", "code-block", "sourcecode", "highlight"];

// ---------------------------------------------------------------------------
// Tables (`Ceradoc::Rst::TableBuilder`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum TableStyle {
    Grid,
    Simple,
}

type Error = crate::Error;

/// `+---+` borders, `|`-delimited cells. A cell spans a column when no line
/// of the row marks that column boundary with `|`.
fn build_grid(lines: &[String], hooks: &Hooks, env: &HookEnv) -> Result<(Vec<Value>, i64), Error> {
    let columns = plus_positions(lines.first().map(String::as_str).unwrap_or(""));
    if columns.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let mut rows = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut header_rows = 0i64;
    for line in lines {
        if grid_border(line) {
            if !current.is_empty() {
                rows.push(grid_row(&current, &columns, hooks, env)?);
                current.clear();
            }
            if line.contains('=') {
                header_rows = rows.len() as i64;
            }
        } else if line.starts_with('|') || line.starts_with('+') {
            current.push(line.as_str());
        }
    }
    if !current.is_empty() {
        rows.push(grid_row(&current, &columns, hooks, env)?);
    }
    Ok((rows, header_rows))
}

fn grid_row(
    lines: &[&str],
    columns: &[usize],
    hooks: &Hooks,
    env: &HookEnv,
) -> Result<Value, Error> {
    let mut cells = Vec::new();
    let mut index = 0usize;
    while index < columns.len() - 1 {
        let mut span = 1usize;
        while index + span < columns.len() - 1
            && !lines
                .iter()
                .any(|line| char_at(line, columns[index + span]) == Some('|'))
        {
            span += 1;
        }
        let left = columns[index];
        let right = columns[index + span];
        let text = lines
            .iter()
            .map(|line| slice(line, left + 1, right))
            .collect::<Vec<_>>()
            .join("\n");
        cells.push(table_cell(&ruby_strip(&text), span, hooks, env)?);
        index += span;
    }
    Ok(hooks.mat("TableRow", [("cells", Value::Array(cells))]))
}

fn plus_positions(line: &str) -> Vec<usize> {
    line.chars()
        .enumerate()
        .filter_map(|(index, char)| (char == '+').then_some(index))
        .collect()
}

/// Ruby `line[from...to].to_s.ljust(to - from)`.
fn slice(line: &str, from: usize, to: usize) -> String {
    let mut out: String = line.chars().skip(from).take(to - from).collect();
    let width = to - from;
    while out.chars().count() < width {
        out.push(' ');
    }
    out
}

fn char_at(line: &str, index: usize) -> Option<char> {
    line.chars().nth(index)
}

fn grid_border(line: &str) -> bool {
    line.starts_with('+')
        && line
            .chars()
            .all(|char| char == '+' || char == '=' || char == '-')
        && !line.is_empty()
}

/// `====  ====` column-run borders. A header split exists only when a third
/// border follows body content; two borders mean the table has no header.
fn build_simple(
    lines: &[String],
    hooks: &Hooks,
    env: &HookEnv,
) -> Result<(Vec<Value>, i64), Error> {
    let borders: Vec<usize> = (0..lines.len())
        .filter(|index| simple_border(&lines[*index]))
        .collect();
    if borders.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let ranges = column_ranges(&lines[borders[0]]);
    let mut rows = Vec::new();
    for line in lines.iter().filter(|line| !simple_border(line)) {
        rows.push(simple_row(line, &ranges, hooks, env)?);
    }
    let header_rows = if borders.len() >= 3 {
        rows.len() as i64 - (lines.len() - borders.len() - 1) as i64
    } else {
        0
    };
    Ok((rows, header_rows))
}

fn simple_row(
    line: &str,
    ranges: &[(usize, Option<usize>)],
    hooks: &Hooks,
    env: &HookEnv,
) -> Result<Value, Error> {
    let mut cells = Vec::new();
    for (from, to) in ranges {
        let text = match to {
            None => line.chars().skip(*from).collect::<String>(),
            Some(to) => line.chars().skip(*from).take(to - from).collect::<String>(),
        };
        cells.push(table_cell(&ruby_strip(&text), 1, hooks, env)?);
    }
    Ok(hooks.mat("TableRow", [("cells", Value::Array(cells))]))
}

/// The `=` runs of a border line. The last run is unbounded: docutils lets
/// the rightmost simple-table column run to the line end.
fn column_ranges(line: &str) -> Vec<(usize, Option<usize>)> {
    let mut ranges: Vec<(usize, Option<usize>)> = Vec::new();
    let mut start: Option<usize> = None;
    for (index, char) in line.chars().enumerate() {
        if char == '=' {
            if start.is_none() {
                start = Some(index);
            }
        } else if let Some(from) = start.take() {
            ranges.push((from, Some(index)));
        }
    }
    if let Some(from) = start {
        ranges.push((from, Some(line.chars().count())));
    }
    if let Some(last) = ranges.last_mut() {
        last.1 = None;
    }
    ranges
}

/// Ruby `/\A=+(\s+=+)+\s*\z/`: two or more `=` runs separated by whitespace.
/// Requiring a second run is what keeps a single `====` section underline out
/// of the simple-table rule.
fn simple_border(line: &str) -> bool {
    let Some(mut rest) = strip_run(line, '=') else {
        return false;
    };
    let mut runs = 1usize;
    loop {
        let Some(after_space) = strip_space(rest) else {
            break;
        };
        let Some(after_run) = strip_run(after_space, '=') else {
            break;
        };
        rest = after_run;
        runs += 1;
    }
    runs >= 2 && rest.trim_end().is_empty()
}

/// The text after a run of `char`, or nothing when there is no run.
fn strip_run<'text>(text: &'text str, char: char) -> Option<&'text str> {
    strip_while(text, |c| c == char)
}

fn strip_space(text: &str) -> Option<&str> {
    strip_while(text, char::is_whitespace)
}

/// The text after the leading run `keep` accepts, or nothing when the run is
/// empty. The offset is a byte offset: a run may include multibyte
/// whitespace.
fn strip_while<'text>(text: &'text str, keep: impl Fn(char) -> bool) -> Option<&'text str> {
    let offset = text
        .char_indices()
        .find(|(_, char)| !keep(*char))
        .map(|(offset, _)| offset)
        .unwrap_or(text.len());
    (offset > 0).then(|| &text[offset..])
}

fn table_cell(text: &str, colspan: usize, hooks: &Hooks, env: &HookEnv) -> Result<Value, Error> {
    let children = hooks.parse_inlines(env, text)?;
    Ok(hooks.mat(
        "TableCell",
        [
            ("text", Value::String(text.to_string())),
            ("children", Value::Array(children)),
            ("colspan", Value::Number((colspan as i64).into())),
        ],
    ))
}
