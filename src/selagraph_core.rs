//! Selagraph format-model JSON <-> CoreModel hub JSON transforms.
//!
//! The Rust port of the Ruby Selagraph spokes:
//! `Ceradoc::Selagraph::Transform::ToCoreModel` (Selagraph format model ->
//! CoreModel hub) and `Ceradoc::Selagraph::Transform::FromCoreModel`
//! (CoreModel hub -> Selagraph format model).
//!
//! Typed end to end: every Selagraph node maps to a CoreModel class, and the
//! namespaced semantic `type:` a section declares is carried as data on a
//! typed `ElementAttribute` — never sniffed out of prose and never compared
//! as a string later. Constructs with no CoreModel equivalent (a method
//! call, an assignment, an interpretive declaration) become a `PassBlock`
//! whose content is the Selagraph source spelling, which is what "pass this
//! through" means; `from_core` re-reads it through the parser, so nothing is
//! lost and no format-specific discriminator is invented.
//!
//! Each dispatch arm below is the `hook:` that
//! `ceradoc/grammar/ceradoc-selagraph.correspondences.yml` names for the
//! class pair; lookup walks the same precedence the Ruby `case`/`when`
//! encoded with its arm order.

use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::selagraph_serialize::{self as ser, BLOCK_ATTRIBUTE_KEY};
use crate::wire;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Transform a Selagraph format-model value (a `Document`, a single node or
/// an array of nodes) into the CoreModel hub JSON value.
pub fn selagraph_to_core(format_model: &Value) -> Result<Value, String> {
    let mut result = match format_model {
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.push(selagraph_to_core(item)?);
            }
            Value::Array(out)
        }
        value if model_is(value, "Document") => transform_document(value)?,
        value if model_of(value).is_some() => Value::Array(convert_blocks(&[value.clone()])?),
        other => {
            return Err(format!(
                "expected a Selagraph::Model::Document, got {}",
                summarize(other)
            ))
        }
    };
    crate::document_profile::assign(&mut result);
    Ok(result)
}

/// Transform a CoreModel hub JSON value into the Selagraph format-model JSON
/// value (Ruby `FromCoreModel`), reparsing pass blocks through the sealed
/// grammar shipped with the crate.
pub fn selagraph_from_core(core: &Value) -> Result<Value, String> {
    selagraph_from_core_with_engine(embedded_engine()?, core)
}

/// Like [`selagraph_from_core`], reusing a caller-owned engine for the
/// pass-block reparse.
pub fn selagraph_from_core_with_engine(
    engine: &crate::Engine,
    core: &Value,
) -> Result<Value, String> {
    match core {
        Value::Array(items) => {
            let mut out = Vec::new();
            for item in items {
                out.push(transform_one(engine, item)?);
            }
            Ok(Value::Array(out))
        }
        value => transform_one(engine, value),
    }
}

static EMBEDDED_ENGINE: OnceLock<Result<crate::Engine, String>> = OnceLock::new();

/// The embedded Selagraph artifact's engine, loaded once (the batch lane's
/// Selagraph engine).
pub(crate) fn embedded_engine() -> Result<&'static crate::Engine, String> {
    match EMBEDDED_ENGINE.get_or_init(|| crate::Engine::new(crate::SELAGRAPH_ARTIFACT)) {
        Ok(engine) => Ok(engine),
        Err(err) => Err(err.clone()),
    }
}

fn transform_one(engine: &crate::Engine, core: &Value) -> Result<Value, String> {
    if core_is(core, "DocumentElement") {
        let shebang = shebang_of(core);
        let blocks = frame_and_children(engine, core)?;
        return Ok(document(blocks, shebang));
    }
    let blocks = convert_all(engine, &[core.clone()])?;
    Ok(document(blocks, None))
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

const META_SEGMENT: &str = "meta";

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn model_of(v: &Value) -> Option<&str> {
    get(v, "model").and_then(Value::as_str)
}

fn model_is(v: &Value, name: &str) -> bool {
    model_of(v) == Some(name)
}

fn core_type(v: &Value) -> Option<&str> {
    get(v, "type").and_then(Value::as_str)
}

fn core_is(v: &Value, name: &str) -> bool {
    core_type(v) == Some(name)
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

/// Ruby `Object#to_s` for a JSON scalar (the `#{value}` interpolation).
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

/// A scalar attribute read with its declared default: a hydrated CoreModel
/// node carries `Term#lang` even when the hub JSON never mentions it, and the
/// way back has to see the same value the Ruby model would.
fn scalar_with_default(v: &Value, model: &str, key: &str) -> Option<String> {
    match opt_scalar(v, key) {
        Some(value) => Some(value),
        None => wire::default_wire("core", model)
            .and_then(|wire| opt_scalar(&wire, key)),
    }
}

fn truthy(v: Option<&Value>) -> bool {
    !matches!(v, None | Some(Value::Null) | Some(Value::Bool(false)))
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

fn num(n: u32) -> Value {
    Value::Number(serde_json::Number::from(n))
}

/// Ruby `String#strip` (ASCII whitespace + NUL).
fn ruby_strip(s: &str) -> String {
    s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
        .to_string()
}

/// Ruby `String#split("\n")`: trailing empty fields are dropped, and an
/// empty string splits to an empty array.
fn ruby_split_lines(s: &str) -> Vec<String> {
    let mut parts: Vec<String> = s.split('\n').map(str::to_string).collect();
    while parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    parts
}

/// Ruby `String#split(',')` with the same trailing-empty rule.
fn ruby_split_commas(s: &str) -> Vec<String> {
    let mut parts: Vec<String> = s.split(',').map(str::to_string).collect();
    while parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    parts
}

// ---------------------------------------------------------------------------
// Wire construction
// ---------------------------------------------------------------------------

/// Materialize a CoreModel node from the attributes the transform produced:
/// the shared schema supplies the default-constructed wire (empty
/// collections, `header: false`, `lang: "en"`) and the nil-omission rules, so
/// a Rust-built node serializes exactly as the generated Ruby model does.
fn core(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    wire::materialize("core", model, &map)
}

/// The same, for a Selagraph format-model node.
fn model(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    wire::materialize("selagraph", model, &map)
}

/// Assign an attribute on an already-materialized node, with the generated
/// serializer's own nil rule: an explicit `nil` removes the key unless the
/// schema says the attribute renders its nil.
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

fn element_attribute(name: &str, value: Option<String>) -> Value {
    core(
        "ElementAttribute",
        vec![("name", sv(name)), ("value", sopt(value))],
    )
}

fn text_content(text: &str) -> Value {
    core("TextContent", vec![("text", sv(text))])
}

fn document(blocks: Vec<Value>, shebang: Option<Value>) -> Value {
    model(
        "Document",
        vec![
            ("blocks", Value::Array(blocks)),
            ("shebang", shebang.unwrap_or(Value::Null)),
        ],
    )
}

fn attribute_exist(model: &str, attr: &str) -> bool {
    wire::has_attr("selagraph", model, attr)
}

// ===========================================================================
// ToCoreModel — Selagraph format model -> CoreModel
// ===========================================================================

fn transform_document(document: &Value) -> Result<Value, String> {
    let blocks = body_blocks(items_of(document, "blocks"));
    let mut root = core("DocumentElement", vec![("children", Value::Array(vec![]))]);
    apply_document_frame(&mut root, document, &blocks)?;

    let mut children = Vec::new();
    for node in &blocks {
        if frame_node_p(node) {
            continue;
        }
        children.extend(convert_blocks(&[node.clone()])?);
    }
    set_key(&mut root, "children", Value::Array(children));

    let title = document_title(document);
    if let Some(title) = title {
        set_key(&mut root, "title", sv(&title));
    }
    Ok(root)
}

/// The document frame — everything that describes the document rather than
/// sitting in its body — is folded into CoreModel metadata and element
/// attributes, and is therefore not converted again as a block.
fn apply_document_frame(
    root: &mut Value,
    document: &Value,
    blocks: &[Value],
) -> Result<(), String> {
    let mut entries: Vec<Value> = Vec::new();
    let mut element_attributes: Vec<Value> = Vec::new();

    // `Metadata#[]=` upserts, keeping the insertion position of an existing
    // key.
    let set_entry = |entries: &mut Vec<Value>, key: String, value: String| {
        let replacement = core(
            "MetadataEntry",
            vec![("key", sv(&key)), ("value", sv(&value))],
        );
        match entries
            .iter()
            .position(|entry| text_of(entry, "key") == key)
        {
            Some(index) => entries[index] = replacement,
            None => entries.push(replacement),
        }
    };

    // The interpreter line lives on the document, not in its block list.
    let shebang = get(document, "shebang");
    if truthy(shebang) {
        set_entry(
            &mut entries,
            "selagraph.shebang".to_string(),
            shebang.map(|s| text_of(s, "text")).unwrap_or_default(),
        );
    }

    for node in blocks {
        match model_of(node) {
            Some("Shebang") => set_entry(
                &mut entries,
                "selagraph.shebang".to_string(),
                text_of(node, "text"),
            ),
            Some("Preamble") => set_entry(
                &mut entries,
                "selagraph.preamble".to_string(),
                text_of(node, "directive"),
            ),
            Some("ModuleImport") => {
                let name = text_of(node, "name");
                element_attributes.push(element_attribute("use", Some(name.clone())));
                let from = text_of(node, "from");
                if !from.is_empty() {
                    element_attributes.push(element_attribute(
                        &format!("use.from.{name}"),
                        Some(from),
                    ));
                }
            }
            Some("MetadataBlock") => {
                let namespace = opt_scalar(node, "namespace");
                let prefix = match namespace {
                    Some(namespace) if !namespace.is_empty() => {
                        format!("{namespace}.{META_SEGMENT}")
                    }
                    _ => META_SEGMENT.to_string(),
                };
                flatten_entries(items_of(node, "entries"), &prefix, &mut entries);
            }
            Some("ModuleConfig") => flatten_attributes(
                items_of(node, "entries"),
                &text_of(node, "module_name"),
                &mut element_attributes,
            ),
            Some("DocumentAttribute") => set_entry(
                &mut entries,
                text_of(node, "key"),
                text_of(node, "value"),
            ),
            Some("ModeDirective") => set_entry(
                &mut entries,
                "selagraph.mode".to_string(),
                text_of(node, "mode"),
            ),
            _ => {}
        }
    }

    if !entries.is_empty() {
        let metadata = core("Metadata", vec![("entries", Value::Array(entries))]);
        set_key(root, "attributes", metadata);
    }
    if !element_attributes.is_empty() {
        set_key(
            root,
            "element_attributes",
            Value::Array(element_attributes),
        );
    }
    Ok(())
}

fn frame_node_p(node: &Value) -> bool {
    matches!(
        model_of(node),
        Some("Shebang")
            | Some("Preamble")
            | Some("ModuleImport")
            | Some("MetadataBlock")
            | Some("ModuleConfig")
            | Some("DocumentAttribute")
            | Some("ModeDirective")
    )
}

/// `= Title` is the document title, not a body section: it becomes the
/// document element's own title so no format duplicates it.
fn title_node_p(node: &Value) -> bool {
    model_is(node, "Section") && level_of(node) == 0
}

/// The parser nests the whole document under `= Title` (that is what a
/// document title means in Selagraph), so the title section's own blocks ARE
/// the body. They are lifted to the top level here: dropping the title
/// section outright would drop everything under it.
fn body_blocks(blocks: &[Value]) -> Vec<Value> {
    let title = blocks.iter().position(|node| title_node_p(node));
    let mut out = Vec::new();
    for (index, node) in blocks.iter().enumerate() {
        if Some(index) == title {
            out.extend(items_of(node, "blocks").iter().cloned());
        } else {
            out.push(node.clone());
        }
    }
    out
}

fn document_title(document: &Value) -> Option<String> {
    items_of(document, "blocks")
        .iter()
        .find(|node| title_node_p(node))
        .and_then(|node| opt_scalar(node, "title"))
}

fn level_of(node: &Value) -> i64 {
    match get(node, "level") {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

/// Metadata blocks flatten into the syntax's own dotted key space, so
/// `{ iso-standard.meta.identifier.docnumber }` is a reference into exactly
/// these keys.
fn flatten_entries(entries: &[Value], prefix: &str, out: &mut Vec<Value>) {
    for entry in entries {
        let key = text_of(entry, "key");
        let path = format!("{prefix}.{key}");
        if let Some(value) = opt_scalar(entry, "value") {
            let replacement = core(
                "MetadataEntry",
                vec![("key", sv(&path)), ("value", sv(&value))],
            );
            match out
                .iter()
                .position(|existing| text_of(existing, "key") == path)
            {
                Some(index) => out[index] = replacement,
                None => out.push(replacement),
            }
        }
        flatten_entries(items_of(entry, "entries"), &path, out);
    }
}

/// Module configuration is a different channel from metadata: it configures
/// the vocabulary rather than describing the document, so it rides on typed
/// element attributes under a `config.` prefix and the two never collide on
/// the way back.
fn flatten_attributes(entries: &[Value], prefix: &str, out: &mut Vec<Value>) {
    for entry in entries {
        let key = text_of(entry, "key");
        let path = format!("{prefix}.{key}");
        if let Some(value) = opt_scalar(entry, "value") {
            out.push(element_attribute(&format!("config.{path}"), Some(value)));
        }
        flatten_attributes(items_of(entry, "entries"), &path, out);
    }
}

// ---- blocks ----

fn convert_blocks(nodes: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        for converted in convert_node(node)? {
            out.push(attach_declarations(converted, node));
        }
    }
    Ok(out)
}

/// A block's declaration list and a typed block's field lines travel as
/// typed element attributes of the converted node, whatever its CoreModel
/// class — the canonical model records the meaning and not the spelling. A
/// section's declarations are already carried by its attribute block, and a
/// term's by its own field mapping.
fn attach_declarations(converted: Value, node: &Value) -> Value {
    if !converted.is_object() || model_is(node, "Section") {
        return converted;
    }
    let mut extra = declaration_attributes(node);
    if !model_is(node, "Term") {
        extra.extend(field_attributes(node));
    }
    extra.extend(block_attribute_attributes(node));
    if extra.is_empty() {
        return converted;
    }
    let mut result = converted;
    let mut existing = items_of(&result, "element_attributes").to_vec();
    existing.extend(extra);
    set_key(&mut result, "element_attributes", Value::Array(existing));
    result
}

fn declaration_attributes(node: &Value) -> Vec<Value> {
    let Some(model) = model_of(node) else {
        return vec![];
    };
    if !attribute_exist(&model, "declarations") {
        return vec![];
    }
    items_of(node, "declarations")
        .iter()
        .map(|declaration| {
            element_attribute(
                &text_of(declaration, "key"),
                opt_scalar(declaration, "value"),
            )
        })
        .collect()
}

fn field_attributes(node: &Value) -> Vec<Value> {
    let Some(model) = model_of(node) else {
        return vec![];
    };
    if !attribute_exist(model, "fields") {
        return vec![];
    }
    items_of(node, "fields")
        .iter()
        .map(|field| {
            element_attribute(&text_of(field, "name"), opt_scalar(field, "value"))
        })
        .collect()
}

/// A block attribute line that is not a declaration list — `[cols=…]`,
/// `[%inline-header]`, `[appendix,obligation=normative]` — is carried
/// verbatim, because it is spelling the CoreModel has no typed slot for; the
/// way back restores the `[...]` line from it.
fn block_attribute_attributes(node: &Value) -> Vec<Value> {
    let Some(model) = model_of(node) else {
        return vec![];
    };
    if !attribute_exist(model, "block_attributes") {
        return vec![];
    }
    items_of(node, "block_attributes")
        .iter()
        .filter(|text| !ser::declaration_list_is(text))
        .map(|text| element_attribute(BLOCK_ATTRIBUTE_KEY, Some(to_s(Some(text)))))
        .collect()
}

fn convert_node(node: &Value) -> Result<Vec<Value>, String> {
    match model_of(node) {
        Some("Section") => Ok(vec![convert_section(node)?]),
        Some("Paragraph") => convert_paragraph_node(node),
        Some("Term") => Ok(vec![convert_term(node)?]),
        Some("ReviewAnnotation") => Ok(vec![convert_review(node)?]),
        Some("Admonition") => Ok(vec![convert_admonition(node)?]),
        Some("CommentLine") => Ok(vec![core(
            "CommentLine",
            vec![
                ("text", sv(&text_of(node, "text"))),
                ("id", sopt(anchor_of(node))),
            ],
        )]),
        Some("CommentBlock") => Ok(vec![core(
            "CommentBlock",
            vec![
                ("content", sv(&lines_text(node))),
                ("id", sopt(anchor_of(node))),
            ],
        )]),
        Some("Image") => Ok(vec![convert_image(node)]),
        Some("Table") => Ok(vec![convert_table(node)?]),
        Some("List") => Ok(vec![convert_list(node)?]),
        Some("Bibliography") => Ok(vec![convert_bibliography(node)?]),
        Some("Definition") => Ok(vec![convert_definition(node)?]),
        Some("TypedBlock") => Ok(vec![convert_typed_block(node)?]),
        Some("DelimitedBlock") => convert_delimited(node),
        // An insertion pulls in a module-declared element, not a file, so it
        // is passed through with its spelling rather than registered as a
        // file include the resolver would try to open.
        Some("Insertion") => Ok(vec![insertion_pass(node, node)]),
        Some("ModuleDeclaration") | Some("RuleDeclaration") | Some("AssertStatement") => {
            Ok(vec![pass_through(node)?])
        }
        Some(
            "MethodCall"
            | "Assignment"
            | "Attribute"
            | "ModuleImport"
            | "MetadataBlock"
            | "ModuleConfig"
            | "DocumentAttribute"
            | "Preamble"
            | "Shebang",
        ) => Ok(vec![pass_through(node)?]),
        _ => Ok(vec![]),
    }
}

/// An interpretive declaration (`module`, `rule`, `assert`) has no CoreModel
/// counterpart; it passes through with its Selagraph source spelling,
/// exactly like a method call, and `from_core` re-reads it through the
/// parser so the node returns with its own class.
fn pass_through(node: &Value) -> Result<Value, String> {
    Ok(core(
        "PassBlock",
        vec![
            ("content", sv(&ser::serialize_selagraph_model(node)?)),
            ("id", sopt(anchor_of(node))),
        ],
    ))
}

fn insertion_pass(node: &Value, anchor_node: &Value) -> Value {
    core(
        "PassBlock",
        vec![
            ("content", sv(&format!("<{}>\n", text_of(node, "target")))),
            ("id", sopt(anchor_of(anchor_node))),
        ],
    )
}

fn lines_text(node: &Value) -> String {
    items_of(node, "lines")
        .iter()
        .map(|line| to_s(Some(line)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn convert_section(node: &Value) -> Result<Value, String> {
    // A level-0 section that is not the document title (a second `=` line,
    // or one inside a `~~~~` body) is a body section: it keeps its title and
    // its blocks at the first sectioning level.
    let mut attributes = semantic_attributes(node);
    attributes.extend(declaration_attributes(node));
    attributes.extend(block_attribute_attributes(node));
    let children = convert_blocks(items_of(node, "blocks"))?;
    let level = level_of(node).max(1);
    Ok(core(
        "SectionElement",
        vec![
            (
                "level",
                Value::Number(serde_json::Number::from(level)),
            ),
            ("title", sopt(opt_scalar(node, "title"))),
            ("id", sopt(anchor_of(node))),
            ("element_attributes", Value::Array(attributes)),
            ("children", Value::Array(children)),
        ],
    ))
}

/// The declared `type:` of a typed section, as data.
fn semantic_attributes(node: &Value) -> Vec<Value> {
    items_of(node, "attributes")
        .iter()
        .map(|attribute| {
            element_attribute(
                &text_of(attribute, "key"),
                opt_scalar(attribute, "value"),
            )
        })
        .collect()
}

/// A paragraph whose only content is an insertion IS the insertion:
/// `<iso-standard.foreword.boilerplate>` stands alone on its line.
fn convert_paragraph_node(node: &Value) -> Result<Vec<Value>, String> {
    let inlines = items_of(node, "inlines");
    if inlines.len() == 1 && model_is(&inlines[0], "Insertion") {
        Ok(vec![insertion_pass(&inlines[0], node)])
    } else {
        Ok(vec![convert_paragraph(node)?])
    }
}

fn convert_paragraph(node: &Value) -> Result<Value, String> {
    let inlines = items_of(node, "inlines");
    Ok(core(
        "ParagraphBlock",
        vec![
            ("content", sv(&plain_text(inlines))),
            ("children", Value::Array(convert_inlines(inlines)?)),
            ("id", sopt(anchor_of(node))),
            ("title", sopt(opt_scalar(node, "title"))),
        ],
    ))
}

fn convert_term(node: &Value) -> Result<Value, String> {
    let children = convert_blocks(items_of(node, "body"))?;
    Ok(core(
        "Term",
        vec![
            ("id", sopt(opt_scalar(node, "anchor"))),
            ("text", sv(&text_of(node, "text"))),
            ("term_type", sv("term")),
            ("definition", sopt(opt_scalar(node, "definition"))),
            ("source", sopt(opt_scalar(node, "source"))),
            ("lang", sopt(opt_scalar(node, "language"))),
            ("children", Value::Array(children)),
            (
                "element_attributes",
                Value::Array(
                    ser::term_fields(node)
                        .into_iter()
                        .map(|(name, value)| element_attribute(&name, value))
                        .collect(),
                ),
            ),
        ],
    ))
}

/// `review(name: ISO, date: 20170101, from: this.foreword) { … }` is a
/// first-class annotation, which CoreModel already has.
fn convert_review(node: &Value) -> Result<Value, String> {
    let children = convert_blocks(items_of(node, "body"))?;
    let mut attributes = Vec::new();
    for argument in items_of(node, "arguments") {
        if let Some(name) = opt_scalar(argument, "name") {
            attributes.push(element_attribute(&name, opt_scalar(argument, "value")));
        }
    }
    Ok(core(
        "AnnotationBlock",
        vec![
            ("annotation_type", sv("review")),
            ("annotation_label", sopt(argument_value(node, "name"))),
            ("children", Value::Array(children)),
            ("element_attributes", Value::Array(attributes)),
            ("id", sopt(anchor_of(node))),
        ],
    ))
}

fn argument_value(node: &Value, name: &str) -> Option<String> {
    items_of(node, "arguments")
        .iter()
        .find(|argument| opt_scalar(argument, "name").as_deref() == Some(name))
        .and_then(|argument| opt_scalar(argument, "value"))
}

fn convert_admonition(node: &Value) -> Result<Value, String> {
    let kind = opt_scalar(node, "admonition_type").ok_or_else(|| {
        format!(
            "Selagraph Admonition without an admonition_type at {}",
            summarize(node)
        )
    })?;
    Ok(core(
        "AnnotationBlock",
        vec![
            ("annotation_type", sv(&kind.to_lowercase())),
            ("content", sv(&text_of(node, "text"))),
            (
                "children",
                Value::Array(convert_inlines(items_of(node, "inlines"))?),
            ),
        ],
    ))
}

/// A block image declares an `image_ref` Edge from its source, exactly as
/// `CoreModel::Image#derive_edge` does on the Ruby side.
fn convert_image(node: &Value) -> Value {
    let src = opt_scalar(node, "target");
    let alt = opt_scalar(node, "attributes");
    let id = anchor_of(node);
    let mut value = core(
        "Image",
        vec![
            ("src", sopt(src.clone())),
            ("alt", sopt(alt.clone())),
            ("caption", sopt(opt_scalar(node, "title"))),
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
    value
}

fn convert_table(node: &Value) -> Result<Value, String> {
    let mut rows = Vec::new();
    for row in items_of(node, "rows") {
        let mut cells = Vec::new();
        for cell in items_of(row, "cells") {
            let format = text_of(cell, "format");
            cells.push(core(
                "TableCell",
                vec![
                    ("content", sv(&text_of(cell, "text"))),
                    (
                        "children",
                        Value::Array(convert_inlines(items_of(cell, "inlines"))?),
                    ),
                    ("alignment", sopt(cell_format::alignment(&format))),
                    (
                        "vertical_alignment",
                        sopt(cell_format::vertical_alignment(&format)),
                    ),
                    ("colspan", span_value(cell_format::colspan(&format))),
                    ("rowspan", span_value(cell_format::rowspan(&format))),
                    ("header", Value::Bool(cell_format::header_p(&format))),
                    ("style", sopt(cell_format::style(&format))),
                ],
            ));
        }
        rows.push(core(
            "TableRow",
            vec![
                ("header", Value::Bool(false)),
                ("cells", Value::Array(cells)),
            ],
        ));
    }
    Ok(core(
        "Table",
        vec![
            (
                "cols",
                Value::Array(column_specs(node).iter().map(|s| sv(s)).collect()),
            ),
            ("rows", Value::Array(rows)),
            ("id", sopt(anchor_of(node))),
            ("title", sopt(opt_scalar(node, "title"))),
        ],
    ))
}

fn span_value(span: Option<u32>) -> Value {
    match span {
        Some(span) => num(span),
        None => Value::Null,
    }
}

fn column_specs(node: &Value) -> Vec<String> {
    let mut specs = Vec::new();
    for text in items_of(node, "block_attributes") {
        let text = to_s(Some(text));
        if !text.starts_with("cols") {
            continue;
        }
        if let Some(spec) = quoted_value(&text) {
            specs.extend(ruby_split_commas(&spec));
        }
    }
    specs
}

/// `text[/cols="([^"]*)"/, 1]` — the value of the first `cols="…"` group.
fn quoted_value(text: &str) -> Option<String> {
    let start = text.find("cols=\"")? + "cols=\"".len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn convert_list(node: &Value) -> Result<Value, String> {
    let mut items = Vec::new();
    for item in items_of(node, "items") {
        let inlines = items_of(item, "inlines");
        items.push(core(
            "ListItem",
            vec![
                ("content", sv(&plain_text(inlines))),
                ("children", Value::Array(convert_inlines(inlines)?)),
                ("marker", sopt(opt_scalar(item, "marker"))),
            ],
        ));
    }
    let marker_type = if truthy(get(node, "ordered")) {
        "ordered"
    } else {
        "unordered"
    };
    Ok(core(
        "ListBlock",
        vec![
            ("marker_type", sv(marker_type)),
            ("items", Value::Array(items)),
            ("id", sopt(anchor_of(node))),
            ("title", sopt(opt_scalar(node, "title"))),
        ],
    ))
}

fn convert_bibliography(node: &Value) -> Result<Value, String> {
    let mut entries = Vec::new();
    for entry in items_of(node, "entries") {
        entries.push(core(
            "BibliographyEntry",
            vec![
                ("anchor_name", sopt(opt_scalar(entry, "anchor_name"))),
                ("document_id", sopt(opt_scalar(entry, "document_id"))),
                ("ref_text", sopt(opt_scalar(entry, "ref_text"))),
            ],
        ));
    }
    Ok(core(
        "Bibliography",
        vec![
            ("entries", Value::Array(entries)),
            ("id", sopt(anchor_of(node))),
            ("title", sopt(opt_scalar(node, "title"))),
        ],
    ))
}

fn convert_definition(node: &Value) -> Result<Value, String> {
    Ok(core(
        "DefinitionList",
        vec![
            (
                "items",
                Value::Array(vec![core(
                    "DefinitionItem",
                    vec![
                        ("term", sv(&text_of(node, "term"))),
                        // `DefinitionItem#initialize` seeds the `terms`
                        // collection from a singular `term:`.
                        ("terms", Value::Array(vec![sv(&text_of(node, "term"))])),
                        (
                            "definitions",
                            Value::Array(vec![sv(&text_of(node, "definition"))]),
                        ),
                    ],
                )]),
            ),
            ("id", sopt(anchor_of(node))),
            ("title", sopt(opt_scalar(node, "title"))),
        ],
    ))
}

/// `--` + `[source,ruby]` is a listing, `++++` + `[stem]` is a stem block,
/// `_____` + `[quote,…]` is a quote. The preceding block attribute line
/// decides, exactly as in AsciiDoc. Any other delimited block — a typed
/// block's `~~~~` body, an unattributed `----`/`====` — keeps its content and
/// its raw delimiter, so the way back can rebuild the same fence instead of
/// dropping it.
fn convert_delimited(node: &Value) -> Result<Vec<Value>, String> {
    let style = style_attributes(node).first().cloned().unwrap_or_default();
    let children = convert_blocks(items_of(node, "blocks"))?;
    let text = lines_text(node);
    let mut block = match style.as_str() {
        "source" | "listing" | "literal" => core(
            "SourceBlock",
            vec![
                ("content", sv(&text)),
                ("language", sopt(language_of(node))),
            ],
        ),
        "stem" => core("StemBlock", vec![("content", sv(&text))]),
        "quote" => core("QuoteBlock", vec![("content", sv(&text))]),
        _ => {
            if items_of(node, "blocks").is_empty() {
                core("LiteralBlock", vec![("content", sv(&text))])
            } else {
                core("OpenBlock", vec![("children", Value::Array(children))])
            }
        }
    };
    set_key(&mut block, "id", sopt(anchor_of(node)));
    set_key(&mut block, "title", sopt(opt_scalar(node, "title")));
    set_key(
        &mut block,
        "delimiter_type",
        sopt(opt_scalar(node, "delimiter")),
    );
    Ok(vec![block])
}

/// The AsciiDoc-inherited styling attributes of a block's declaration list,
/// in source order. A declaration entry (`type:`, `lang:`) is not a style, so
/// a typed block keeps its role even when the two share a line.
fn style_attributes(node: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for text in items_of(node, "block_attributes") {
        out.extend(ser::declaration_list_attributes(text));
    }
    out
}

fn language_of(node: &Value) -> Option<String> {
    style_attributes(node).get(1).map(|s| ruby_strip(s))
}

// ---- typed blocks and typed nodes (edition 5) ----

/// Edition 5 typed brace block (`ceradoc-ruby#781`): the declared type, the
/// entry tree and the ordered body run travel as typed CoreModel nodes.
fn convert_typed_block(node: &Value) -> Result<Value, String> {
    let entries = typed_entries(items_of(node, "entries"));
    let mut body = Vec::new();
    for item in items_of(node, "body") {
        if model_is(item, "TypedBlock") {
            body.push(convert_typed_block(item)?);
        } else if model_is(item, "Text") {
            body.push(core(
                "TypedLine",
                vec![("text", sv(&text_of(item, "text")))],
            ));
        } else {
            let text = ser::ruby_chomp(&ser::serialize_selagraph_model(item)?);
            body.push(core("TypedLine", vec![("text", sv(&text))]));
        }
    }
    Ok(core(
        "TypedBlock",
        vec![
            ("type_name", sopt(opt_scalar(node, "type_name"))),
            ("entries", Value::Array(entries)),
            ("body", Value::Array(body)),
        ],
    ))
}

fn typed_entries(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| {
            core(
                "TypedEntry",
                vec![
                    ("key", sopt(opt_scalar(entry, "key"))),
                    ("value", sopt(opt_scalar(entry, "value"))),
                    (
                        "map_value",
                        if truthy(get(entry, "map_value")) {
                            Value::Bool(true)
                        } else {
                            Value::Null
                        },
                    ),
                    (
                        "entries",
                        Value::Array(typed_entries(items_of(entry, "entries"))),
                    ),
                ],
            )
        })
        .collect()
}

/// The element-attribute marker an edition 5 typed inline node carries on
/// its semantic CoreModel element.
const TYPED_NODE_KEY: &str = "selagraph.typed_node";

/// Edition 5 typed inline node. The semantic types the CoreModel already
/// models lift to their element — a footnote to FootnoteElement (a `reuse:`
/// reference to FootnoteReference), a math formula to StemElement —
/// carrying the `selagraph.typed_node` attribute and the head fields so the
/// way back restores the typed brace spelling. Any other type lands on
/// TypedInline.
fn convert_typed_node(node: &Value) -> Result<Value, String> {
    let fields = items_of(node, "fields");
    let mut attribute_run: Vec<Value> = vec![element_attribute(
        TYPED_NODE_KEY,
        opt_scalar(node, "type_name"),
    )];
    attribute_run.extend(fields.iter().map(|entry| {
        element_attribute(&text_of(entry, "name"), opt_scalar(entry, "value"))
    }));
    let inlines = convert_inlines(items_of(node, "inlines"))?;
    let type_name = text_of(node, "type_name");
    match type_name.as_str() {
        "footnote" => convert_typed_footnote(node, fields, attribute_run, inlines),
        "math.formula" => Ok(core(
            "StemElement",
            vec![
                ("content", sopt(opt_scalar(node, "content"))),
                (
                    "stem_type",
                    sv(&typed_field(fields, "surface")
                        .unwrap_or_else(|| "asciimath".to_string())),
                ),
                ("children", Value::Array(vec![])),
                ("element_attributes", Value::Array(attribute_run)),
            ],
        )),
        _ => {
            let entries: Vec<Value> = fields
                .iter()
                .map(|entry| {
                    core(
                        "TypedEntry",
                        vec![
                            ("key", sopt(opt_scalar(entry, "name"))),
                            ("value", sopt(opt_scalar(entry, "value"))),
                        ],
                    )
                })
                .collect();
            Ok(core(
                "TypedInline",
                vec![
                    ("type_name", sopt(opt_scalar(node, "type_name"))),
                    ("content", sopt(opt_scalar(node, "content"))),
                    ("children", Value::Array(inlines)),
                    ("fields", Value::Array(entries)),
                ],
            ))
        }
    }
}

fn convert_typed_footnote(
    node: &Value,
    fields: &[Value],
    attribute_run: Vec<Value>,
    inlines: Vec<Value>,
) -> Result<Value, String> {
    if let Some(reuse) = typed_field(fields, "reuse") {
        return Ok(core(
            "FootnoteReference",
            vec![
                ("id", sv(&reuse)),
                ("element_attributes", Value::Array(attribute_run)),
            ],
        ));
    }
    let target = typed_field(fields, "id");
    let mut value = core(
        "FootnoteElement",
        vec![
            ("content", sv(&typed_plain_text(node))),
            ("target", sopt(target.clone())),
            ("children", Value::Array(inlines)),
            ("element_attributes", Value::Array(attribute_run)),
        ],
    );
    let edges = crate::adoc_core::footnote_edges(target.as_deref(), None);
    set_key(&mut value, "edges", Value::Array(edges));
    Ok(value)
}

fn typed_field(fields: &[Value], name: &str) -> Option<String> {
    fields
        .iter()
        .find(|field| text_of(field, "name") == name)
        .and_then(|field| opt_scalar(field, "value"))
}

fn typed_plain_text(node: &Value) -> String {
    let text = plain_text(items_of(node, "inlines"));
    if text.is_empty() {
        text_of(node, "content")
    } else {
        text
    }
}

// ---- inline ----

fn convert_inlines(nodes: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        if let Some(converted) = convert_inline(node)? {
            out.push(converted);
        }
    }
    Ok(out)
}

fn convert_inline(node: &Value) -> Result<Option<Value>, String> {
    let converted = match model_of(node) {
        Some("Text") => text_content(&text_of(node, "text")),
        Some("Bold") => styled_inline("BoldElement", node)?,
        Some("Italic") => styled_inline("ItalicElement", node)?,
        Some("Monospace") => styled_inline("MonospaceElement", node)?,
        Some("Superscript") => styled_inline("SuperscriptElement", node)?,
        Some("Subscript") => styled_inline("SubscriptElement", node)?,
        Some("Link") => core(
            "LinkElement",
            vec![
                ("target", sopt(opt_scalar(node, "target"))),
                ("content", sv(&text_of(node, "target"))),
                (
                    "children",
                    Value::Array(convert_inlines(items_of(node, "children"))?),
                ),
            ],
        ),
        Some("CrossReference") => return Ok(Some(convert_cross_reference(node)?)),
        Some("Stem") => core(
            "StemElement",
            vec![
                ("content", sv(&text_of(node, "content"))),
                ("stem_type", sv("asciimath")),
            ],
        ),
        Some("Footnote") => {
            let target = opt_scalar(node, "note_id");
            let mut value = core(
                "FootnoteElement",
                vec![
                    ("content", sv(&text_of(node, "content"))),
                    ("target", sopt(target.clone())),
                ],
            );
            let edges = crate::adoc_core::footnote_edges(target.as_deref(), None);
            set_key(&mut value, "edges", Value::Array(edges));
            value
        }
        Some("FootnoteReference") => core(
            "FootnoteReference",
            vec![("id", sopt(opt_scalar(node, "target")))],
        ),
        Some("Interpolation") => core(
            "SpanElement",
            vec![
                ("content", sv(&text_of(node, "path"))),
                (
                    "element_attributes",
                    Value::Array(vec![element_attribute(
                        "interpolate",
                        Some(text_of(node, "path")),
                    )]),
                ),
            ],
        ),
        Some("RoleSpan") => core(
            "SpanElement",
            vec![
                ("content", sv(&plain_text(items_of(node, "inlines")))),
                (
                    "children",
                    Value::Array(convert_inlines(items_of(node, "inlines"))?),
                ),
                (
                    "element_attributes",
                    Value::Array(vec![element_attribute(
                        "role",
                        Some(text_of(node, "role")),
                    )]),
                ),
            ],
        ),
        Some("Entity") => text_content(&format!("&{};", text_of(node, "name"))),
        Some("Escape") => text_content(&text_of(node, "text")),
        Some("TypedNode") => convert_typed_node(node)?,
        _ => return Ok(None),
    };
    Ok(Some(converted))
}

/// A CoreModel inline carries its flat text in `content` — the field every
/// lane's renderer reads, the engine's Markdown and HTML ports included — and
/// its structured run in `children` for the lanes that can express one.
/// Emitting the children alone leaves the run empty everywhere that reads
/// `content`.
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

/// `<<target>>` navigates; `<<target,locality>>` cites a place inside the
/// referenced document, and the locality rides as a typed reference argument.
fn convert_cross_reference(node: &Value) -> Result<Value, String> {
    let full = text_of(node, "target");
    let (target, locality) = split_reference(&full);
    // A bare `<<target>>` carries no reference arguments at all: the
    // attribute stays at its unset default rather than an empty collection.
    let reference_args = match &locality {
        Some(locality) => Value::Array(vec![core(
            "ReferenceArg",
            vec![("name", sv("locality")), ("value", sv(locality))],
        )]),
        None => Value::Null,
    };
    let mut value = core(
        "CrossReferenceElement",
        vec![
            ("target", sv(&target)),
            ("content", sv(&target)),
            ("reference_args", reference_args),
        ],
    );
    let edges = crate::md_transform::derive_selagraph_xref_edges(&target, locality.as_deref());
    set_key(&mut value, "edges", Value::Array(edges));
    Ok(value)
}

/// `Model::CrossReference#reference` / `#locality`: the parser keeps the
/// whole `<<target,locality>>` reference in `target`.
fn split_reference(target: &str) -> (String, Option<String>) {
    match target.split_once(',') {
        Some((reference, locality)) => (reference.to_string(), Some(locality.to_string())),
        None => (target.to_string(), None),
    }
}

fn plain_text(nodes: &[Value]) -> String {
    let mut out = String::new();
    for node in nodes {
        out.push_str(&plain_text_of(node));
    }
    out
}

fn plain_text_of(node: &Value) -> String {
    match model_of(node) {
        Some("Text") => text_of(node, "text"),
        Some("Entity") => format!("&{};", text_of(node, "name")),
        Some("Escape") => text_of(node, "text"),
        Some("Interpolation") => format!("{{ {} }}", text_of(node, "path")),
        Some("Insertion") => format!("<{}>", text_of(node, "target")),
        Some("CrossReference") => format!("<<{}>>", text_of(node, "target")),
        Some("Stem") => format!("stem:[{}]", text_of(node, "content")),
        Some("Footnote") => format!("footnote:[{}]", text_of(node, "content")),
        Some("FootnoteReference") => format!("footnoteref:[{}]", text_of(node, "target")),
        Some("RoleSpan") => text_of(node, "text"),
        Some("Link") => text_of(node, "target"),
        Some("TypedNode") => typed_plain_text(node),
        Some("Bold") | Some("Italic") | Some("Monospace") | Some("Superscript")
        | Some("Subscript") => plain_text(items_of(node, "children")),
        _ => String::new(),
    }
}

fn anchor_of(node: &Value) -> Option<String> {
    match opt_scalar(node, "id") {
        Some(id) if !id.is_empty() => Some(id),
        _ => items_of(node, "anchors").first().map(|a| to_s(Some(a))),
    }
}

// ===========================================================================
// FromCoreModel — CoreModel -> Selagraph format model
// ===========================================================================

fn frame_and_children(engine: &crate::Engine, document_element: &Value) -> Result<Vec<Value>, String> {
    let mut nodes = frame_nodes(document_element);
    // A document title is always written: a CoreModel that carries it on the
    // document element *and* as a same-titled section keeps two nodes, and
    // dropping the title to avoid the duplicated line loses the document
    // title on the next parse (ceradoc/ceradoc-ruby#733).
    if !text_of(document_element, "title").is_empty() {
        nodes.push(title_section(document_element));
    }
    nodes.extend(convert_all(
        engine,
        items_of(document_element, "children"),
    )?);
    Ok(nodes)
}

fn title_section(document_element: &Value) -> Value {
    model(
        "Section",
        vec![
            ("level", Value::Number(serde_json::Number::from(0))),
            ("blocks", Value::Array(vec![])),
            ("title", sopt(opt_scalar(document_element, "title"))),
        ],
    )
}

fn shebang_of(document_element: &Value) -> Option<Value> {
    metadata_value(document_element, "selagraph.shebang").map(|text| {
        model("Shebang", vec![("text", sv(&text))])
    })
}

fn metadata_value(document_element: &Value, key: &str) -> Option<String> {
    let metadata = get(document_element, "attributes")?;
    if !core_is(metadata, "Metadata") {
        return None;
    }
    items_of(metadata, "entries")
        .iter()
        .find(|entry| text_of(entry, "key") == key)
        .and_then(|entry| opt_scalar(entry, "value"))
}

/// The document frame `ToCoreModel` flattened into CoreModel metadata and
/// element attributes, rebuilt in source order.
fn frame_nodes(document_element: &Value) -> Vec<Value> {
    let mut nodes = Vec::new();
    let mut use_from: Vec<(String, Option<String>)> = Vec::new();
    for attribute in items_of(document_element, "element_attributes") {
        let name = text_of(attribute, "name");
        if name == "use" {
            nodes.push(model(
                "ModuleImport",
                vec![("name", sv(&text_of(attribute, "value")))],
            ));
        } else if let Some(rest) = name.strip_prefix("use.from.") {
            use_from.push((rest.to_string(), opt_scalar(attribute, "value")));
        }
    }
    for node in &mut nodes {
        if !model_is(node, "ModuleImport") {
            continue;
        }
        let name = text_of(node, "name");
        let path = use_from
            .iter()
            .rev()
            .find(|(rest, _)| *rest == name)
            .and_then(|(_, path)| path.clone());
        if let Some(path) = path {
            set_key(node, "from", sv(&path));
        }
    }
    nodes.extend(module_configs(items_of(document_element, "element_attributes")));
    let Some(metadata) = get(document_element, "attributes") else {
        return nodes;
    };
    if !core_is(metadata, "Metadata") {
        return nodes;
    }
    if let Some(preamble) = metadata_value(document_element, "selagraph.preamble") {
        nodes.push(model("Preamble", vec![("directive", sv(&preamble))]));
    }
    if let Some(mode) = metadata_value(document_element, "selagraph.mode") {
        nodes.push(model("ModeDirective", vec![("mode", sv(&mode))]));
    }
    nodes.extend(metadata_blocks(metadata));
    nodes
}

/// Group the flattened dotted metadata keys back into named blocks. Keys of
/// the form `<namespace>.meta.<path>` are a namespaced metadata block;
/// `meta.<path>` is the document-level one.
fn metadata_blocks(metadata: &Value) -> Vec<Value> {
    let mut groups: Vec<(Option<String>, Vec<(String, String)>)> = Vec::new();
    for entry in items_of(metadata, "entries") {
        let key = text_of(entry, "key");
        if key.starts_with("selagraph.") {
            continue;
        }
        let Some(value) = opt_scalar(entry, "value") else {
            continue;
        };
        let (namespace, rest) = namespace_of(&key);
        match groups
            .iter()
            .position(|(existing, _)| *existing == namespace)
        {
            Some(index) => groups[index].1.push((rest, value)),
            None => groups.push((namespace, vec![(rest, value)])),
        }
    }
    groups
        .into_iter()
        .map(|(namespace, values)| {
            // The `meta.` segment is the block's own name, not part of an
            // entry path: strip it before rebuilding the entry tree.
            let paths: Vec<(String, String)> = values
                .into_iter()
                .map(|(key, value)| {
                    (key.strip_prefix("meta.").unwrap_or(&key).to_string(), value)
                })
                .collect();
            model(
                "MetadataBlock",
                vec![
                    ("namespace", sopt(namespace)),
                    ("entries", Value::Array(nest_entries(&paths))),
                ],
            )
        })
        .collect()
}

fn namespace_of(key: &str) -> (Option<String>, String) {
    let (first, rest) = key.split_once('.').unwrap_or((key, ""));
    if first == "meta" {
        return (None, key.to_string());
    }
    (Some(first.to_string()), rest.to_string())
}

/// `config.<module>.<path>` element attributes back into module
/// configuration blocks.
fn module_configs(attributes: &[Value]) -> Vec<Value> {
    let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for attribute in attributes {
        let name = text_of(attribute, "name");
        if !name.starts_with("config.") {
            continue;
        }
        let mut parts = name.splitn(3, '.');
        parts.next();
        let module_name = parts.next().unwrap_or("").to_string();
        let rest = parts.next().unwrap_or("").to_string();
        let Some(value) = opt_scalar(attribute, "value") else {
            continue;
        };
        match groups
            .iter()
            .position(|(existing, _)| *existing == module_name)
        {
            Some(index) => groups[index].1.push((rest, value)),
            None => groups.push((module_name, vec![(rest, value)])),
        }
    }
    groups
        .into_iter()
        .map(|(module_name, values)| {
            model(
                "ModuleConfig",
                vec![
                    ("module_name", sv(&module_name)),
                    ("entries", Value::Array(nest_entries(&values))),
                ],
            )
        })
        .collect()
}

fn nest_entries(values: &[(String, String)]) -> Vec<Value> {
    let keys: Vec<String> = values.iter().map(|(key, _)| key.clone()).collect();
    build_entries(&keys, values, None)
}

/// `keys` is the (already stripped) key list the level walks; `values` stays
/// the full flattened map, because a level's own value is addressed by its
/// dotted prefix and not by its stripped key.
fn build_entries(
    keys: &[String],
    values: &[(String, String)],
    strip: Option<&str>,
) -> Vec<Value> {
    let mut segments: Vec<String> = Vec::new();
    for key in keys {
        let segment = key.split('.').next().unwrap_or("").to_string();
        if !segments.contains(&segment) {
            segments.push(segment);
        }
    }
    segments
        .into_iter()
        .map(|segment| {
            let prefix = match strip {
                Some(strip) => format!("{strip}.{segment}"),
                None => segment.clone(),
            };
            let children: Vec<String> = keys
                .iter()
                .filter(|key| **key != segment)
                .filter(|key| key.starts_with(&format!("{segment}.")))
                .map(|key| {
                    key.strip_prefix(&format!("{segment}."))
                        .unwrap_or(key)
                        .to_string()
                })
                .collect();
            let value = values
                .iter()
                .find(|(key, _)| *key == prefix)
                .and_then(|(_, value)| Some(value.clone()));
            let nested = if children.is_empty() {
                Vec::new()
            } else {
                build_entries(&children, values, Some(&prefix))
            };
            model(
                "ConfigEntry",
                vec![
                    ("key", sv(&segment)),
                    ("value", sopt(value)),
                    ("entries", Value::Array(nested)),
                ],
            )
        })
        .collect()
}

// ---- blocks ----

fn convert_all(engine: &crate::Engine, nodes: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        for rebuilt in convert_core_node(engine, node)? {
            out.push(attach_core_declarations(rebuilt, node));
        }
    }
    Ok(out)
}

/// The declaration list and the field lines `ToCoreModel` attached as
/// element attributes come back off the typed attributes: the keys the
/// specification names are declarations, every other key is a filled slot of
/// a typed block. A section's declarations live in its attribute block, a
/// term's in its own field mapping, and a pass block re-reads its own
/// spelling.
fn attach_core_declarations(rebuilt: Value, node: &Value) -> Value {
    if !rebuilt.is_object() {
        return rebuilt;
    }
    let model = model_of(&rebuilt).map(str::to_string);
    let Some(model) = model else {
        return rebuilt;
    };
    if !attribute_exist(&model, "declarations") {
        return rebuilt;
    }
    if matches!(
        core_type(node),
        Some("SectionElement") | Some("DocumentElement") | Some("Term") | Some("PassBlock")
    ) {
        return rebuilt;
    }

    let (declarations, fields) = declarations_and_fields(node);
    let block_attributes = block_attributes_for(node);
    if declarations.is_empty() && fields.is_empty() && block_attributes.is_empty() {
        return rebuilt;
    }

    let mut result = rebuilt;
    if !declarations.is_empty() {
        set_key(&mut result, "declarations", Value::Array(declarations));
    }
    if model == "DelimitedBlock" && !fields.is_empty() {
        set_key(&mut result, "fields", Value::Array(fields));
    }
    if !block_attributes.is_empty() {
        set_key(
            &mut result,
            "block_attributes",
            Value::Array(block_attributes.into_iter().map(|s| sv(&s)).collect()),
        );
    }
    result
}

fn declarations_and_fields(node: &Value) -> (Vec<Value>, Vec<Value>) {
    let mut declarations = Vec::new();
    let mut fields = Vec::new();
    for attribute in items_of(node, "element_attributes") {
        let name = text_of(attribute, "name");
        if name == BLOCK_ATTRIBUTE_KEY {
            continue;
        }
        let value = opt_scalar(attribute, "value");
        if ser::declaration_key_p(&name) {
            declarations.push(model(
                "Attribute",
                vec![("key", sv(&name)), ("value", sopt(value))],
            ));
        } else {
            fields.push(model(
                "NamedValue",
                vec![("name", sv(&name)), ("value", sopt(value))],
            ));
        }
    }
    (declarations, fields)
}

fn block_attributes_for(node: &Value) -> Vec<String> {
    items_of(node, "element_attributes")
        .iter()
        .filter(|attribute| text_of(attribute, "name") == BLOCK_ATTRIBUTE_KEY)
        .filter_map(|attribute| opt_scalar(attribute, "value"))
        .collect()
}

/// Rebuild a delimited block from its CoreModel node, keeping the raw
/// delimiter `ToCoreModel` carried, so a typed block's `~~~~` body and a
/// `====` localization variant come back with their own fence instead of the
/// generic one.
fn delimited_block(
    node: &Value,
    delimiter: &str,
    block_attributes: Vec<String>,
    lines: Option<Vec<String>>,
    blocks: Vec<Value>,
) -> Value {
    let delimiter = opt_scalar(node, "delimiter_type").unwrap_or_else(|| delimiter.to_string());
    model(
        "DelimitedBlock",
        vec![
            ("delimiter", sv(&delimiter)),
            ("anchors", anchors_of(node)),
            ("title", sopt(opt_scalar(node, "title"))),
            (
                "block_attributes",
                Value::Array(block_attributes.into_iter().map(|s| sv(&s)).collect()),
            ),
            (
                "lines",
                lines.map(|l| Value::Array(l.into_iter().map(|s| sv(&s)).collect()))
                    .unwrap_or(Value::Null),
            ),
            ("blocks", Value::Array(blocks)),
        ],
    )
}

fn anchors_of(node: &Value) -> Value {
    match opt_scalar(node, "id") {
        Some(id) if !id.is_empty() => Value::Array(vec![sv(&id)]),
        _ => Value::Array(vec![]),
    }
}

/// `"source,#{language}".delete_suffix(',')` — a listing with no language
/// carries the bare `source` style, not a trailing separator.
fn source_spec(language: &str) -> String {
    let spec = format!("source,{language}");
    spec.strip_suffix(',').map(str::to_string).unwrap_or(spec)
}

fn convert_core_node(
    engine: &crate::Engine,
    node: &Value,
) -> Result<Vec<Value>, String> {
    match core_type(node) {
        Some("DocumentElement") => frame_and_children(engine, node),
        Some("SectionElement") => Ok(vec![convert_core_section(engine, node)?]),
        Some("ParagraphBlock") => Ok(vec![convert_core_paragraph(node)?]),
        Some("Term") => Ok(vec![convert_core_term(engine, node)?]),
        Some("AnnotationBlock") => Ok(vec![convert_core_annotation(engine, node)?]),
        Some("CommentLine") => Ok(vec![model(
            "CommentLine",
            vec![("text", sv(&text_of(node, "text")))],
        )]),
        Some("CommentBlock") => Ok(vec![model(
            "CommentBlock",
            vec![(
                "lines",
                Value::Array(
                    ruby_split_lines(&text_of(node, "content"))
                        .into_iter()
                        .map(|l| sv(&l))
                        .collect(),
                ),
            )],
        )]),
        Some("Image") => Ok(vec![model(
            "Image",
            vec![
                ("target", sopt(opt_scalar(node, "src"))),
                ("attributes", sopt(opt_scalar(node, "alt"))),
                ("title", sopt(opt_scalar(node, "caption"))),
                ("anchors", anchors_of(node)),
            ],
        )]),
        Some("Table") => Ok(vec![convert_core_table(node)?]),
        Some("ListBlock") => Ok(vec![convert_core_list(node)?]),
        Some("Bibliography") => Ok(vec![convert_core_bibliography(node)?]),
        Some("DefinitionList") => Ok(convert_core_definition_list(node)),
        Some("TypedBlock") => Ok(vec![convert_core_typed_block(node)?]),
        Some("SourceBlock") => Ok(vec![delimited_block(
            node,
            "--",
            vec![source_spec(&text_of(node, "language"))],
            Some(ruby_split_lines(&text_of(node, "content"))),
            vec![],
        )]),
        Some("StemBlock") => Ok(vec![delimited_block(
            node,
            "++++",
            vec!["stem".to_string()],
            Some(ruby_split_lines(&text_of(node, "content"))),
            vec![],
        )]),
        Some("QuoteBlock") => Ok(vec![delimited_block(
            node,
            "_____",
            vec!["quote".to_string()],
            Some(ruby_split_lines(&text_of(node, "content"))),
            vec![],
        )]),
        Some("LiteralBlock") => Ok(vec![delimited_block(
            node,
            "----",
            vec![],
            Some(ruby_split_lines(&text_of(node, "content"))),
            vec![],
        )]),
        Some(
            "ListingBlock" | "OpenBlock" | "ExampleBlock" | "SidebarBlock" | "VerseBlock",
        ) => Ok(vec![delimited_block(
            node,
            "~~~~",
            vec![],
            None,
            convert_all(engine, items_of(node, "children"))?,
        )]),
        Some("PassBlock") => reparsed(engine, &text_of(node, "content")),
        Some("StructuralElement") | Some("Block") => {
            convert_all(engine, items_of(node, "children"))
        }
        _ => Ok(vec![]),
    }
}

/// A `PassBlock` carries Selagraph source spelling; read it back through the
/// parser so the node returns with its own class instead of a
/// format-specific discriminator string.
fn reparsed(engine: &crate::Engine, content: &str) -> Result<Vec<Value>, String> {
    if ruby_strip(content).is_empty() {
        return Ok(vec![]);
    }
    let document = engine.parse("document", content)?;
    Ok(items_of(&document, "blocks").to_vec())
}

fn convert_core_section(engine: &crate::Engine, node: &Value) -> Result<Value, String> {
    let attributes: Vec<Value> = items_of(node, "element_attributes")
        .iter()
        .filter(|attribute| text_of(attribute, "name") != BLOCK_ATTRIBUTE_KEY)
        .map(|attribute| {
            model(
                "Attribute",
                vec![
                    ("key", sv(&text_of(attribute, "name"))),
                    ("value", sopt(opt_scalar(attribute, "value"))),
                ],
            )
        })
        .collect();
    Ok(model(
        "Section",
        vec![
            (
                "level",
                get(node, "level").cloned().unwrap_or(Value::Null),
            ),
            ("anchors", anchors_of(node)),
            (
                "block_attributes",
                Value::Array(
                    block_attributes_for(node).into_iter().map(|s| sv(&s)).collect(),
                ),
            ),
            ("title", sopt(opt_scalar(node, "title"))),
            ("attributes", Value::Array(attributes)),
            (
                "blocks",
                Value::Array(convert_all(engine, items_of(node, "children"))?),
            ),
        ],
    ))
}

fn convert_core_paragraph(node: &Value) -> Result<Value, String> {
    let content = text_of(node, "content");
    let mut inlines = convert_core_inlines(items_of(node, "children"))?;
    if inlines.is_empty() && !content.is_empty() {
        inlines = vec![model("Text", vec![("text", sv(&content))])];
    }
    let text = inline_text(&inlines);
    Ok(model(
        "Paragraph",
        vec![
            (
                "lines",
                Value::Array(
                    ruby_split_lines(&text).into_iter().map(|l| sv(&l)).collect(),
                ),
            ),
            ("inlines", Value::Array(inlines)),
            ("anchors", anchors_of(node)),
            ("title", sopt(opt_scalar(node, "title"))),
        ],
    ))
}

fn convert_core_term(engine: &crate::Engine, node: &Value) -> Result<Value, String> {
    let fields: Vec<Value> = items_of(node, "element_attributes")
        .iter()
        .map(|attribute| {
            model(
                "NamedValue",
                vec![
                    ("name", sv(&text_of(attribute, "name"))),
                    ("value", sopt(opt_scalar(attribute, "value"))),
                ],
            )
        })
        .collect();
    let alternatives: Vec<String> = items_of(node, "element_attributes")
        .iter()
        .filter(|attribute| text_of(attribute, "name") == "alt")
        .flat_map(|attribute| ruby_split_commas(&text_of(attribute, "value")))
        .map(|alternative| ruby_strip(&alternative))
        .collect();
    Ok(model(
        "Term",
        vec![
            ("anchor", sopt(opt_scalar(node, "id"))),
            ("text", sv(&text_of(node, "text"))),
            (
                "alternatives",
                Value::Array(alternatives.into_iter().map(|a| sv(&a)).collect()),
            ),
            ("domain", sopt(field_value(&fields, "domain"))),
            ("deprecated", sopt(field_value(&fields, "deprecated"))),
            ("definition", sopt(opt_scalar(node, "definition"))),
            ("example", sopt(field_value(&fields, "example"))),
            ("language", sopt(scalar_with_default(node, "Term", "lang"))),
            ("source", sopt(opt_scalar(node, "source"))),
            ("fields", Value::Array(fields)),
            (
                "block_attributes",
                Value::Array(
                    block_attributes_for(node).into_iter().map(|s| sv(&s)).collect(),
                ),
            ),
            (
                "body",
                Value::Array(convert_all(engine, items_of(node, "children"))?),
            ),
        ],
    ))
}

fn field_value(fields: &[Value], name: &str) -> Option<String> {
    fields
        .iter()
        .find(|field| text_of(field, "name") == name)
        .and_then(|field| opt_scalar(field, "value"))
}

fn convert_core_annotation(engine: &crate::Engine, node: &Value) -> Result<Value, String> {
    if text_of(node, "annotation_type") == "review" {
        return convert_core_review(engine, node);
    }
    let kind = match opt_scalar(node, "annotation_type") {
        Some(kind) if !kind.is_empty() => kind.to_uppercase(),
        _ => "NOTE".to_string(),
    };
    Ok(model(
        "Admonition",
        vec![
            ("admonition_type", sv(&kind)),
            ("text", sv(&text_of(node, "content"))),
            (
                "inlines",
                Value::Array(convert_core_inlines(items_of(node, "children"))?),
            ),
        ],
    ))
}

fn convert_core_review(engine: &crate::Engine, node: &Value) -> Result<Value, String> {
    let arguments: Vec<Value> = items_of(node, "element_attributes")
        .iter()
        .map(|attribute| {
            model(
                "Argument",
                vec![
                    ("name", sopt(opt_scalar(attribute, "name"))),
                    ("value", sopt(opt_scalar(attribute, "value"))),
                ],
            )
        })
        .collect();
    Ok(model(
        "ReviewAnnotation",
        vec![
            ("arguments", Value::Array(arguments)),
            (
                "body",
                Value::Array(convert_all(engine, items_of(node, "children"))?),
            ),
        ],
    ))
}

fn convert_core_table(node: &Value) -> Result<Value, String> {
    let mut rows = Vec::new();
    for row in items_of(node, "rows") {
        let mut cells = Vec::new();
        for cell in items_of(row, "cells") {
            cells.push(model(
                "TableCell",
                vec![
                    ("format", sopt(cell_format::render(cell))),
                    ("text", sv(&text_of(cell, "content"))),
                    (
                        "inlines",
                        Value::Array(convert_core_inlines(items_of(cell, "children"))?),
                    ),
                ],
            ));
        }
        rows.push(model("TableRow", vec![("cells", Value::Array(cells))]));
    }
    Ok(model(
        "Table",
        vec![
            ("anchors", anchors_of(node)),
            ("title", sopt(opt_scalar(node, "title"))),
            ("rows", Value::Array(rows)),
        ],
    ))
}

fn convert_core_list(node: &Value) -> Result<Value, String> {
    let mut items = Vec::new();
    for item in items_of(node, "items") {
        let content = text_of(item, "content");
        let mut inlines = convert_core_inlines(items_of(item, "children"))?;
        if inlines.is_empty() && !content.is_empty() {
            inlines = vec![model("Text", vec![("text", sv(&content))])];
        }
        let text = inline_text(&inlines);
        items.push(model(
            "ListItem",
            vec![
                ("marker", sopt(opt_scalar(item, "marker"))),
                (
                    "lines",
                    Value::Array(
                        ruby_split_lines(&text).into_iter().map(|l| sv(&l)).collect(),
                    ),
                ),
                ("inlines", Value::Array(inlines)),
            ],
        ));
    }
    Ok(model(
        "List",
        vec![
            (
                "ordered",
                Value::Bool(text_of(node, "marker_type") == "ordered"),
            ),
            ("anchors", anchors_of(node)),
            ("title", sopt(opt_scalar(node, "title"))),
            ("items", Value::Array(items)),
        ],
    ))
}

fn convert_core_bibliography(node: &Value) -> Result<Value, String> {
    let mut entries = Vec::new();
    for entry in items_of(node, "entries") {
        entries.push(model(
            "BibliographyEntry",
            vec![
                ("anchor_name", sopt(opt_scalar(entry, "anchor_name"))),
                ("document_id", sopt(opt_scalar(entry, "document_id"))),
                ("ref_text", sopt(opt_scalar(entry, "ref_text"))),
            ],
        ));
    }
    Ok(model(
        "Bibliography",
        vec![
            ("anchors", anchors_of(node)),
            ("title", sopt(opt_scalar(node, "title"))),
            ("entries", Value::Array(entries)),
        ],
    ))
}

fn convert_core_definition(item: &Value) -> Value {
    let term = text_of(item, "term");
    let definition = items_of(item, "definitions")
        .first()
        .map(|d| to_s(Some(d)))
        .unwrap_or_default();
    model(
        "Definition",
        vec![
            ("term", sv(&term)),
            ("definition", sv(&definition)),
        ],
    )
}

/// A Selagraph definition line is one item; the CoreModel list's block-header
/// id/title belongs to that definition on the way back.
fn convert_core_definition_list(node: &Value) -> Vec<Value> {
    items_of(node, "items")
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let definition = convert_core_definition(item);
            if index != 0 {
                return definition;
            }
            let mut definition = definition;
            set_key(&mut definition, "anchors", anchors_of(node));
            set_key(&mut definition, "title", sopt(opt_scalar(node, "title")));
            definition
        })
        .collect()
}

// ---- inline ----

fn convert_core_inlines(nodes: &[Value]) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for node in nodes {
        out.extend(convert_core_inline(node)?);
    }
    Ok(out)
}

fn convert_core_inline(node: &Value) -> Result<Vec<Value>, String> {
    if let Value::String(text) = node {
        return Ok(vec![model("Text", vec![("text", sv(text))])]);
    }
    let converted = match core_type(node) {
        Some("TextContent") => model("Text", vec![("text", sv(&text_of(node, "text")))]),
        Some("BoldElement") => styled("Bold", node)?,
        Some("ItalicElement") => styled("Italic", node)?,
        Some("MonospaceElement") => styled("Monospace", node)?,
        Some("SuperscriptElement") => styled("Superscript", node)?,
        Some("SubscriptElement") => styled("Subscript", node)?,
        Some("LinkElement") => model(
            "Link",
            vec![
                ("target", sopt(opt_scalar(node, "target"))),
                (
                    "children",
                    Value::Array(convert_core_inlines(items_of(node, "children"))?),
                ),
            ],
        ),
        Some("CrossReferenceElement") => model(
            "CrossReference",
            vec![
                ("target", sv(&cross_reference_target(node))),
                ("style", sv("xref")),
            ],
        ),
        Some("StemElement") => return convert_stem_element(node),
        Some("FootnoteElement") => return convert_footnote_element(node),
        Some("FootnoteReference") => return Ok(convert_footnote_reference(node)),
        Some("TypedInline") => return convert_typed_inline(node),
        Some("SpanElement") => return span_inlines(node),
        // Any other inline element carries its flat text and nothing the
        // Selagraph model has a typed slot for.
        Some(_) if is_inline_element(node) => {
            model("Text", vec![("text", sv(&text_of(node, "content")))])
        }
        _ => return Ok(vec![]),
    };
    Ok(vec![converted])
}

// ---- typed blocks and typed nodes (edition 5) ----

fn convert_core_typed_block(node: &Value) -> Result<Value, String> {
    let entries = convert_core_typed_entries(items_of(node, "entries"));
    let mut body = Vec::new();
    for item in items_of(node, "body") {
        if core_is(item, "TypedBlock") {
            body.push(convert_core_typed_block(item)?);
        } else if core_is(item, "TypedLine") {
            body.push(model(
                "Text",
                vec![("text", sv(&text_of(item, "text")))],
            ));
        } else {
            let inlines = convert_core_inlines(items_of(item, "children"))?;
            body.push(model("Text", vec![("text", sv(&inline_text(&inlines)))]));
        }
    }
    Ok(model(
        "TypedBlock",
        vec![
            ("type_name", sopt(opt_scalar(node, "type_name"))),
            ("entries", Value::Array(entries)),
            ("body", Value::Array(body)),
        ],
    ))
}

fn convert_core_typed_entries(entries: &[Value]) -> Vec<Value> {
    entries
        .iter()
        .map(|entry| {
            model(
                "ConfigEntry",
                vec![
                    ("key", sopt(opt_scalar(entry, "key"))),
                    ("value", sopt(opt_scalar(entry, "value"))),
                    (
                        "map_value",
                        if truthy(get(entry, "map_value")) {
                            Value::Bool(true)
                        } else {
                            Value::Null
                        },
                    ),
                    (
                        "entries",
                        Value::Array(convert_core_typed_entries(items_of(entry, "entries"))),
                    ),
                ],
            )
        })
        .collect()
}

/// The `[type_name, fields]` an edition 5 typed node attached to its
/// semantic CoreModel element, or nil for an ordinary element.
fn typed_marker(node: &Value) -> Option<(String, Vec<Value>)> {
    let attributes = items_of(node, "element_attributes");
    let marker = attributes
        .iter()
        .find(|attribute| text_of(attribute, "name") == TYPED_NODE_KEY)?;
    let fields = attributes
        .iter()
        .filter(|attribute| text_of(attribute, "name") != TYPED_NODE_KEY)
        .map(|attribute| {
            model(
                "NamedValue",
                vec![
                    ("name", sopt(opt_scalar(attribute, "name"))),
                    ("value", sopt(opt_scalar(attribute, "value"))),
                ],
            )
        })
        .collect();
    Some((text_of(marker, "value"), fields))
}

fn with_field(mut fields: Vec<Value>, name: &str, value: Option<String>) -> Vec<Value> {
    let Some(value) = value else {
        return fields;
    };
    if value.is_empty() {
        return fields;
    }
    if fields.iter().any(|field| text_of(field, "name") == name) {
        return fields;
    }
    fields.push(model(
        "NamedValue",
        vec![("name", sv(name)), ("value", sv(&value))],
    ));
    fields
}

fn convert_footnote_element(node: &Value) -> Result<Vec<Value>, String> {
    let ordinary = || {
        vec![model(
            "Footnote",
            vec![
                ("note_id", sopt(opt_scalar(node, "target"))),
                ("content", sv(&text_of(node, "content"))),
            ],
        )]
    };
    let Some((kind, marker_fields)) = typed_marker(node) else {
        return Ok(ordinary());
    };
    if kind != "footnote" {
        return Ok(ordinary());
    }
    let inlines = convert_core_inlines(items_of(node, "children"))?;
    let content = if inlines.is_empty() {
        text_of(node, "content")
    } else {
        inline_text(&inlines)
    };
    let fields = with_field(marker_fields, "id", opt_scalar(node, "target"));
    Ok(vec![model(
        "TypedNode",
        vec![
            ("type_name", sv("footnote")),
            ("fields", Value::Array(fields)),
            ("content", sv(&content)),
            ("inlines", Value::Array(inlines)),
        ],
    )])
}

fn convert_footnote_reference(node: &Value) -> Vec<Value> {
    if let Some((kind, marker_fields)) = typed_marker(node) {
        if kind == "footnote" {
            let fields = with_field(marker_fields, "reuse", opt_scalar(node, "id"));
            return vec![model(
                "TypedNode",
                vec![
                    ("type_name", sv("footnote")),
                    ("fields", Value::Array(fields)),
                    ("content", sv("")),
                    ("inlines", Value::Array(vec![])),
                ],
            )];
        }
    }
    vec![model(
        "FootnoteReference",
        vec![("target", sopt(opt_scalar(node, "id")))],
    )]
}

fn convert_stem_element(node: &Value) -> Result<Vec<Value>, String> {
    let ordinary = || vec![model("Stem", vec![("content", sv(&text_of(node, "content")))])];
    let Some((kind, marker_fields)) = typed_marker(node) else {
        return Ok(ordinary());
    };
    if kind != "math.formula" {
        return Ok(ordinary());
    }
    let inlines = convert_core_inlines(items_of(node, "children"))?;
    let content = if inlines.is_empty() {
        text_of(node, "content")
    } else {
        inline_text(&inlines)
    };
    Ok(vec![model(
        "TypedNode",
        vec![
            ("type_name", sv("math.formula")),
            ("fields", Value::Array(marker_fields)),
            ("content", sv(&content)),
            ("inlines", Value::Array(inlines)),
        ],
    )])
}

fn convert_typed_inline(node: &Value) -> Result<Vec<Value>, String> {
    let inlines = convert_core_inlines(items_of(node, "children"))?;
    let content = if inlines.is_empty() {
        text_of(node, "content")
    } else {
        inline_text(&inlines)
    };
    let fields: Vec<Value> = items_of(node, "fields")
        .iter()
        .map(|field| {
            model(
                "NamedValue",
                vec![
                    ("name", sopt(opt_scalar(field, "key"))),
                    ("value", sopt(opt_scalar(field, "value"))),
                ],
            )
        })
        .collect();
    Ok(vec![model(
        "TypedNode",
        vec![
            ("type_name", sopt(opt_scalar(node, "type_name"))),
            ("fields", Value::Array(fields)),
            ("content", sv(&content)),
            ("inlines", Value::Array(inlines)),
        ],
    )])
}

fn styled(model_name: &str, node: &Value) -> Result<Value, String> {
    Ok(model(
        model_name,
        vec![(
            "children",
            Value::Array(convert_core_inlines(items_of(node, "children"))?),
        )],
    ))
}

/// Whether the CoreModel node is an inline element at all (`is_a?
/// CoreModel::InlineElement`): the catch-all arm that reduces an inline the
/// Selagraph model has no typed slot for to its flat text.
fn is_inline_element(node: &Value) -> bool {
    core_type(node).is_some_and(|name| INLINE_ELEMENTS.contains(&name))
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

fn cross_reference_target(node: &Value) -> String {
    let target = text_of(node, "target");
    match items_of(node, "reference_args").first() {
        Some(locality) => {
            let value = text_of(locality, "value");
            if value.is_empty() {
                target
            } else {
                format!("{target},{value}")
            }
        }
        None => target,
    }
}

/// A `SpanElement` is either a Selagraph interpolation or a role span; the
/// typed `interpolate` / `role` attribute `ToCoreModel` attached says which,
/// so nothing is inferred from the text.
fn span_inlines(node: &Value) -> Result<Vec<Value>, String> {
    let first = items_of(node, "element_attributes").first();
    let name = first.map(|a| text_of(a, "name")).unwrap_or_default();
    let content = text_of(node, "content");
    match name.as_str() {
        "interpolate" => Ok(vec![model(
            "Interpolation",
            vec![("path", sv(&content))],
        )]),
        "role" => Ok(vec![model(
            "RoleSpan",
            vec![
                (
                    "role",
                    sv(&first.map(|a| text_of(a, "value")).unwrap_or_default()),
                ),
                ("text", sv(&content)),
                (
                    "inlines",
                    Value::Array(convert_core_inlines(items_of(node, "children"))?),
                ),
            ],
        )]),
        _ => Ok(vec![model("Text", vec![("text", sv(&content))])]),
    }
}

fn inline_text(nodes: &[Value]) -> String {
    let mut out = String::new();
    for node in nodes {
        out.push_str(&inline_text_of(node));
    }
    out
}

fn inline_text_of(node: &Value) -> String {
    match model_of(node) {
        Some("Text") => text_of(node, "text"),
        Some("Entity") => format!("&{};", text_of(node, "name")),
        Some("Interpolation") => format!("{{ {} }}", text_of(node, "path")),
        Some("Insertion") => format!("<{}>", text_of(node, "target")),
        Some("CrossReference") => format!("<<{}>>", text_of(node, "target")),
        Some("Stem") => format!("stem:[{}]", text_of(node, "content")),
        Some("Footnote") => format!("footnote:[{}]", text_of(node, "content")),
        Some("FootnoteReference") => format!("footnoteref:[{}]", text_of(node, "target")),
        Some("Link") => text_of(node, "target"),
        Some("RoleSpan") => text_of(node, "text"),
        Some("TypedNode") => ser::serialize_selagraph_model(node).unwrap_or_default(),
        Some("Bold") | Some("Italic") | Some("Monospace") | Some("Superscript")
        | Some("Subscript") => inline_text(items_of(node, "children")),
        _ => String::new(),
    }
}

// ===========================================================================
// The AsciiDoc PSV cell format specifier
// (`Ceradoc::Selagraph::TableCellFormat`)
// ===========================================================================

/// `[colspan][.rowspan][+][halign][.valign][style][*]`. The Selagraph model
/// keeps the specifier verbatim on `TableCell#format`; converting to
/// CoreModel reads its typed parts here and the way back renders the same
/// spelling from those parts, so the two directions share one definition of
/// the syntax.
mod cell_format {
    use super::*;

    const STYLE_NAMES: [(&str, &str); 7] = [
        ("d", "default"),
        ("s", "strong"),
        ("e", "emphasis"),
        ("m", "monospace"),
        ("a", "asciidoc"),
        ("l", "literal"),
        ("v", "verse"),
    ];
    const HORIZONTAL: [(&str, &str); 3] = [("<", "left"), ("^", "center"), (">", "right")];
    const VERTICAL: [(&str, &str); 3] = [("<", "top"), ("^", "middle"), (">", "bottom")];

    /// Leading digits before the span `+` / `.rowspan`.
    pub fn colspan(format: &str) -> Option<u32> {
        let digits: String = format
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let value: u32 = digits.parse().ok()?;
        (value > 1).then_some(value)
    }

    /// `.digits` — the leading dot distinguishes a row span from the
    /// horizontal alignment that follows the `+`.
    pub fn rowspan(format: &str) -> Option<u32> {
        let index = format.find('.')?;
        let digits: String = format[index + 1..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let value: u32 = digits.parse().ok()?;
        (value > 1).then_some(value)
    }

    /// The horizontal alignment character, which is not preceded by a dot.
    pub fn alignment(format: &str) -> Option<String> {
        let mut previous = '\0';
        for character in format.chars() {
            if "<^>".contains(character) && previous != '.' {
                return HORIZONTAL
                    .iter()
                    .find(|(c, _)| *c == character.to_string())
                    .map(|(_, name)| name.to_string());
            }
            previous = character;
        }
        None
    }

    /// The vertical alignment character, which follows the row-span dot.
    pub fn vertical_alignment(format: &str) -> Option<String> {
        let index = format.find('.')?;
        let character = format[index + 1..].chars().next()?;
        VERTICAL
            .iter()
            .find(|(c, _)| *c == character.to_string())
            .map(|(_, name)| name.to_string())
    }

    pub fn style(format: &str) -> Option<String> {
        let character = format.chars().find(|c| "dsemalv".contains(*c))?;
        STYLE_NAMES
            .iter()
            .find(|(c, _)| *c == character.to_string())
            .map(|(_, name)| name.to_string())
    }

    pub fn header_p(format: &str) -> bool {
        format.contains('h')
    }

    /// The specifier spelled back from the typed parts; `None` when no part
    /// is set, so an unformatted cell carries no specifier at all.
    pub fn render(cell: &Value) -> Option<String> {
        let colspan = int_field(cell, "colspan");
        let rowspan = int_field(cell, "rowspan");
        let alignment = opt_scalar(cell, "alignment");
        let vertical = opt_scalar(cell, "vertical_alignment");
        let style = opt_scalar(cell, "style");
        let header = truthy(get(cell, "header"));

        let mut span = String::new();
        if let Some(colspan) = colspan.filter(|c| *c > 1) {
            span.push_str(&colspan.to_string());
        }
        if let Some(rowspan) = rowspan.filter(|r| *r > 1) {
            span.push_str(&format!(".{rowspan}"));
        }
        if !span.is_empty() {
            span.push('+');
        }

        let mut spec = span;
        spec.push_str(
            &HORIZONTAL
                .iter()
                .find(|(_, name)| Some(*name) == alignment.as_deref())
                .map(|(c, _)| c.to_string())
                .unwrap_or_default(),
        );
        if let Some(character) = VERTICAL
            .iter()
            .find(|(_, name)| Some(*name) == vertical.as_deref())
            .map(|(c, _)| c.to_string())
        {
            spec.push_str(&format!(".{character}"));
        }
        spec.push_str(
            &STYLE_NAMES
                .iter()
                .find(|(_, name)| Some(*name) == style.as_deref())
                .map(|(c, _)| c.to_string())
                .unwrap_or_default(),
        );
        if header {
            spec.push('h');
        }
        if spec.is_empty() {
            None
        } else {
            Some(spec)
        }
    }

    fn int_field(value: &Value, key: &str) -> Option<u32> {
        match get(value, key) {
            Some(Value::Number(n)) => n.as_u64().map(|n| n as u32),
            Some(Value::String(s)) => s.parse().ok(),
            _ => None,
        }
    }
}
