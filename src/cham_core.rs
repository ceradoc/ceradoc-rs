//! CHAM format-model JSON <-> CoreModel hub JSON transforms.
//!
//! The Rust port of the Ruby CHAM spokes:
//! `Ceradoc::Cham::Transform::ToCoreModel` (CHAM format model -> CoreModel
//! hub) and `Ceradoc::Cham::Transform::FromCoreModel` (CoreModel hub ->
//! CHAM format model).
//!
//! The CHAM format model is the hydrated `Ceradoc::Cham::Model::Document`
//! wire (`cham_hooks` produces it from the token stream). Its frontmatter
//! crosses into CoreModel as a typed `FrontmatterBlock` (the native hash
//! bridged through `CoreModel::FrontmatterBlock::Codec`), the text blocks
//! become `ParagraphBlock`s, and the annotation section/entries, markers
//! and text sections become the document's typed annotation attributes.

use serde_json::{Map, Value};

use crate::wire;

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// The crate-embedded CHAM engine (sealed grammar artifact), built once.
pub(crate) fn embedded_engine() -> Result<&'static crate::Engine, String> {
    static EMBEDDED: std::sync::OnceLock<Result<crate::Engine, String>> =
        std::sync::OnceLock::new();
    match EMBEDDED.get_or_init(|| crate::Engine::new(crate::CHAM_ARTIFACT)) {
        Ok(engine) => Ok(engine),
        Err(err) => Err(err.clone()),
    }
}

/// Transform a CHAM format-model `Document` into the CoreModel hub JSON.
pub fn cham_to_core(format_model: &Value) -> Result<Value, String> {
    let frontmatter = get(format_model, "frontmatter");
    let mut children: Vec<Value> = Vec::new();
    if frontmatter.is_some() {
        children.push(frontmatter_block(format_model, frontmatter)?);
    }
    for block in items_of(format_model, "text_blocks") {
        let text = get(block, "text").cloned().unwrap_or(Value::Null);
        let text_children = vec![core("TextContent", vec![("text", text.clone())])];
        let mut pairs: Vec<(&str, Value)> =
            vec![("content", text), ("children", Value::Array(text_children))];
        if let Some(source_line) = get(block, "line_start").filter(|v| !v.is_null()) {
            pairs.push(("source_line", source_line.clone()));
        }
        children.push(core("ParagraphBlock", pairs));
    }

    let mut root_pairs: Vec<(&str, Value)> = vec![("children", Value::Array(children))];
    if let Some(frontmatter) = frontmatter {
        // CoreModel `DocumentElement#id` / `#title` are string-typed, so an
        // integer CHAM id is cast to string at the hub boundary.
        if let Some(id) = get(frontmatter, "id").filter(|v| !v.is_null()) {
            root_pairs.push(("id", Value::String(to_s(Some(id)))));
        }
        if let Some(title) = get(frontmatter, "title").filter(|v| !v.is_null()) {
            root_pairs.push(("title", Value::String(to_s(Some(title)))));
        }
    }
    let mut root = core("DocumentElement", root_pairs);

    if let Some(metadata) = metadata_for(frontmatter) {
        set_key(&mut root, "attributes", metadata);
    }
    let annotations = annotation_spans(format_model);
    if !annotations.is_empty() {
        set_key(&mut root, "annotations", Value::Array(annotations));
    }
    let markers = annotation_markers(format_model);
    if !markers.is_empty() {
        set_key(&mut root, "annotation_markers", Value::Array(markers));
    }
    let text_sections = annotation_text_sections(format_model);
    if !text_sections.is_empty() {
        set_key(
            &mut root,
            "annotation_text_sections",
            Value::Array(text_sections),
        );
    }
    let section_descriptors = annotation_section_descriptors(format_model);
    if !section_descriptors.is_empty() {
        set_key(
            &mut root,
            "annotation_sections",
            Value::Array(section_descriptors),
        );
    }
    Ok(root)
}

/// Transform a CoreModel hub JSON value into the CHAM format-model JSON
/// value (Ruby `FromCoreModel`).
pub fn cham_from_core(core_model: &Value) -> Result<Value, String> {
    let (frontmatter, config) = match frontmatter_hash(core_model) {
        Some(hash) => build_frontmatter(core_model, hash)?,
        None => build_fallback_frontmatter(core_model)?,
    };
    let blocks = collect_paragraphs(core_model)
        .into_iter()
        .enumerate()
        .map(|(index, paragraph)| paragraph_block(core_model, paragraph, index))
        .collect::<Vec<_>>();
    let markers = markers_from_core(core_model);
    let text_sections = text_sections_from_core(core_model);
    let sections = transform_annotations(core_model);

    let mut pairs: Vec<(&str, Value)> = vec![
        ("frontmatter", frontmatter),
        ("text_blocks", Value::Array(blocks)),
        ("markers", Value::Array(markers)),
        ("text_sections", Value::Array(text_sections)),
        ("sections", Value::Array(sections)),
        ("representation", Value::String("markdown".to_string())),
    ];
    if let Some(book) = config.book {
        pairs.push(("book", book));
    }
    if !config.layers.is_empty() {
        pairs.push(("layers", Value::Array(config.layers)));
    }
    if !config.lexicons.is_empty() {
        pairs.push(("lexicons", Value::Array(config.lexicons)));
    }
    if !config.registries.is_empty() {
        pairs.push(("registries", Value::Array(config.registries)));
    }
    Ok(cham_mat("Document", pairs))
}

// ---------------------------------------------------------------------------
// JSON / Ruby-semantics helpers
// ---------------------------------------------------------------------------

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

fn sv(s: &str) -> Value {
    Value::String(s.to_string())
}

fn core(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    wire::materialize("core", model, &map)
}

/// `wire::materialize` for the CHAM layer (the model's mapping omits an
/// unset scalar, empty string, empty collection and empty model).
/// CHAM model attributes whose explicit empty collection survives
/// serialization (`map 'hierarchy', to: :hierarchy, render_empty: true`).
fn keeps_empty_collection(model: &str, attr: &str) -> bool {
    model == "Frontmatter" && attr == "hierarchy"
}

fn drop_empty_attr(model: &str, attr: &str, value: &Value) -> bool {
    if matches!(value, Value::Array(items) if items.is_empty()) && keeps_empty_collection(model, attr) {
        false
    } else {
        drop_empty(value)
    }
}

fn cham_mat(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        if drop_empty_attr(model, key, &value) {
            continue;
        }
        map.insert(key.to_string(), value);
    }
    cham_mat_map(model, &map)
}

fn cham_mat_map(model: &str, attrs: &Map<String, Value>) -> Value {
    let filtered: Map<String, Value> = attrs
        .iter()
        .filter(|(key, value)| !drop_empty_attr(model, key, value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut wire_value = wire::materialize("cham", model, &filtered);
    if let Some(object) = wire_value.as_object_mut() {
        object.retain(|key, value| !drop_empty_attr(model, key, value));
    }
    wire_value
}

fn drop_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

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

// ---------------------------------------------------------------------------
// CHAM format model -> CoreModel
// ---------------------------------------------------------------------------

/// The typed `FrontmatterBlock` child (`Codec.from_hash` over the CHAM
/// frontmatter model's hash plus the document configuration).
fn frontmatter_block(format_model: &Value, frontmatter: Option<&Value>) -> Result<Value, String> {
    let empty = Value::Object(Map::new());
    let frontmatter = match frontmatter {
        Some(Value::Null) | None => &empty,
        Some(value) => value,
    };
    let mut ordered: Vec<(String, Value)> = ordered_wire_entries("Frontmatter", frontmatter);
    for key in ["book", "layers", "lexicons", "registries"] {
        let Some(value) = get(format_model, key) else {
            continue;
        };
        if drop_empty(value) {
            continue;
        }
        ordered.push((key.to_string(), value.clone()));
    }
    let entries: Vec<Value> = ordered
        .iter()
        .map(|(key, value)| {
            let model = frontmatter_attr_model(key);
            let fm_value = wire_to_fm_value(value, model.0, model.1);
            core(
                "FrontmatterEntry",
                vec![("key", sv(key)), ("value", fm_value)],
            )
        })
        .collect();
    Ok(core(
        "FrontmatterBlock",
        vec![("entries", Value::Array(entries))],
    ))
}

/// The CHAM model a top-level frontmatter attribute carries (for nested
/// ordering), as `(model wire name, is_collection)`.
fn frontmatter_attr_model(key: &str) -> (Option<&'static str>, bool) {
    match key {
        "contributors" => (Some("Contributor"), true),
        "date" => (Some("Date"), false),
        "source" => (Some("Source"), false),
        "hierarchy" => (Some("HierarchyLevel"), true),
        "book" => (Some("BookConfiguration"), false),
        "layers" => (Some("Layer"), true),
        "lexicons" => (Some("Lexicon"), true),
        "registries" => (Some("Registry"), true),
        _ => (None, false),
    }
}

/// The ordered wire entries of a CHAM model: the schema's declaration order
/// (the generated lutaml mapping order) then any unmapped keys.
fn ordered_wire_entries(model: &str, value: &Value) -> Vec<(String, Value)> {
    let Some(object) = value.as_object() else {
        return Vec::new();
    };
    let mut entries: Vec<(String, Value)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    if let Some(records) = wire::attr_records("cham", model).and_then(Value::as_array) {
        for record in records {
            let name = record.get("name").and_then(Value::as_str).unwrap_or("");
            let wire_name = record
                .get("wire_name")
                .and_then(Value::as_str)
                .unwrap_or(name);
            let Some(item) = object.get(wire_name) else {
                continue;
            };
            if drop_empty_attr(model, name, item) {
                continue;
            }
            entries.push((wire_name.to_string(), item.clone()));
            seen.push(wire_name.to_string());
        }
    }
    for (key, item) in object {
        if seen.iter().any(|seen_key| seen_key == key) || drop_empty(item) {
            continue;
        }
        entries.push((key.clone(), item.clone()));
    }
    entries
}

fn model_attr_shape(model: &str, wire_name: &str) -> (Option<String>, bool) {
    if let Some(records) = wire::attr_records("cham", model).and_then(Value::as_array) {
        for record in records {
            let name = record.get("name").and_then(Value::as_str).unwrap_or("");
            let record_wire = record
                .get("wire_name")
                .and_then(Value::as_str)
                .unwrap_or(name);
            if record_wire != wire_name {
                continue;
            }
            let kind = record
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("scalar");
            let collection = record
                .get("collection")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let child_model = if kind == "model" {
                record
                    .get("model_wire")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            } else {
                None
            };
            return (child_model, collection);
        }
    }
    (None, false)
}

fn wire_to_fm_value(value: &Value, model: Option<&str>, collection: bool) -> Value {
    if collection {
        if let Some(items) = value.as_array() {
            let mapped: Vec<Value> = items
                .iter()
                .map(|item| match model {
                    Some(model) if item.is_object() => map_to_fm_value(item, Some(model)),
                    _ => scalar_to_fm_value(item),
                })
                .collect();
            return core(
                "FrontmatterValue",
                vec![("value_type", sv("array")), ("items", Value::Array(mapped))],
            );
        }
    }
    match model {
        Some(model) if value.is_object() => map_to_fm_value(value, Some(model)),
        _ => scalar_to_fm_value(value),
    }
}

fn map_to_fm_value(value: &Value, model: Option<&str>) -> Value {
    let entries = match model {
        Some(model) => ordered_wire_entries(model, value),
        None => match value.as_object() {
            Some(object) => object
                .iter()
                .filter(|(_, item)| !drop_empty(item))
                .map(|(key, item)| (key.clone(), item.clone()))
                .collect(),
            None => Vec::new(),
        },
    };
    let entry_nodes: Vec<Value> = entries
        .iter()
        .map(|(key, item)| {
            let (child_model, collection) = match model {
                Some(model) => model_attr_shape(model, key),
                None => (None, false),
            };
            let fm_value = wire_to_fm_value(item, child_model.as_deref(), collection);
            core(
                "FrontmatterEntry",
                vec![("key", sv(key)), ("value", fm_value)],
            )
        })
        .collect();
    core(
        "FrontmatterValue",
        vec![
            ("value_type", sv("map")),
            ("entries", Value::Array(entry_nodes)),
        ],
    )
}

fn scalar_to_fm_value(value: &Value) -> Value {
    match value {
        Value::Null => core("FrontmatterValue", vec![("value_type", sv("nil"))]),
        Value::Bool(flag) => core(
            "FrontmatterValue",
            vec![
                ("value_type", sv("boolean")),
                ("boolean_value", Value::Bool(*flag)),
            ],
        ),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                core(
                    "FrontmatterValue",
                    vec![
                        ("value_type", sv("integer")),
                        ("integer_value", Value::Number(int.into())),
                    ],
                )
            } else if let Some(uint) = number.as_u64() {
                core(
                    "FrontmatterValue",
                    vec![
                        ("value_type", sv("integer")),
                        ("integer_value", Value::Number(uint.into())),
                    ],
                )
            } else {
                core(
                    "FrontmatterValue",
                    vec![
                        ("value_type", sv("float")),
                        ("float_value", Value::Number(number.clone())),
                    ],
                )
            }
        }
        Value::String(text) => core(
            "FrontmatterValue",
            vec![("value_type", sv("string")), ("string_value", sv(text))],
        ),
        Value::Array(items) => {
            let mapped: Vec<Value> = items.iter().map(scalar_to_fm_value).collect();
            core(
                "FrontmatterValue",
                vec![("value_type", sv("array")), ("items", Value::Array(mapped))],
            )
        }
        Value::Object(_) => map_to_fm_value(value, None),
    }
}

fn metadata_for(frontmatter: Option<&Value>) -> Option<Value> {
    let frontmatter = frontmatter?;
    let entries = [
        (
            "cham-genre",
            get(frontmatter, "genre").filter(|v| !v.is_null()),
        ),
        (
            "cham-title-en",
            get(frontmatter, "title-en").filter(|v| !v.is_null()),
        ),
        (
            "cham-dynasty",
            get(frontmatter, "date")
                .and_then(|date| get(date, "dynasty"))
                .filter(|v| !v.is_null()),
        ),
        (
            "cham-era",
            get(frontmatter, "date")
                .and_then(|date| get(date, "era"))
                .filter(|v| !v.is_null()),
        ),
    ];
    let nodes: Vec<Value> = entries
        .into_iter()
        .filter_map(|(key, value)| {
            value.map(|value| {
                core(
                    "MetadataEntry",
                    vec![("key", sv(key)), ("value", sv(&to_s(Some(value))))],
                )
            })
        })
        .collect();
    if nodes.is_empty() {
        None
    } else {
        Some(core("Metadata", vec![("entries", Value::Array(nodes))]))
    }
}

fn serialize_target(target: Option<&Value>) -> Value {
    let Some(target) = target else {
        return Value::Null;
    };
    match get(target, "type").and_then(Value::as_str) {
        Some("marker") => sv(&format!(
            "{{{}}}",
            get(target, "marker_id")
                .map(|v| to_s(Some(v)))
                .unwrap_or_default()
        )),
        Some("title") => sv("@title"),
        Some("full") => sv("@full"),
        Some("verse") => {
            let ending = match get(target, "end_offset") {
                Some(Value::Null) | None => String::new(),
                Some(value) => format!("-{}", to_s(Some(value))),
            };
            let char = match get(target, "char") {
                Some(Value::Null) | None => 0,
                Some(value) => to_s(Some(value)).parse::<i64>().unwrap_or(0),
            };
            sv(&format!(
                "@verse:{}:{char}{ending}",
                get(target, "line")
                    .map(|v| to_s(Some(v)))
                    .unwrap_or_default()
            ))
        }
        Some("verse-all") => sv(&format!(
            "@v:{}",
            get(target, "line")
                .map(|v| to_s(Some(v)))
                .unwrap_or_default()
        )),
        Some("text") => {
            let prefix = match get(target, "verse_hint") {
                Some(Value::Null) | None => "@".to_string(),
                Some(value) => format!("@{}", to_s(Some(value))),
            };
            sv(&format!("{prefix}[{}]", to_s(get(target, "quote"))))
        }
        Some("range") => match crate::cham_target::range_selection_from_target(target) {
            Some(selection) => match crate::cham_target::serialize_range_selection(&selection) {
                Ok(text) => sv(&text),
                Err(_) => Value::Null,
            },
            None => Value::Null,
        },
        _ => Value::Null,
    }
}

fn annotation_param_nodes(params: &[Value]) -> Vec<Value> {
    params
        .iter()
        .map(|param| {
            let mut pairs: Vec<(&str, Value)> = Vec::new();
            if let Some(key) = get(param, "key").filter(|v| !v.is_null()) {
                pairs.push(("key", sv(&to_s(Some(key)))));
            }
            if let Some(value) = get(param, "value").filter(|v| !v.is_null()) {
                pairs.push(("value", sv(&to_s(Some(value)))));
            }
            core("AnnotationParam", pairs)
        })
        .collect()
}

fn annotation_spans(document: &Value) -> Vec<Value> {
    let mut spans = Vec::new();
    for section in items_of(document, "sections") {
        let section_name = get(section, "name").cloned().unwrap_or(Value::Null);
        let meta = get(section, "meta");
        let extra_params: Vec<Value> = match meta {
            Some(meta) => annotation_param_nodes(items_of(meta, "extra")),
            None => Vec::new(),
        };
        for entry in items_of(section, "entries") {
            let target = get(entry, "target");
            let mut pairs: Vec<(&str, Value)> = Vec::new();
            pairs.push(("section_name", section_name.clone()));
            if let Some(value) = serialize_target(target).into_non_null() {
                pairs.push(("target", value));
            }
            if let Some(kind) = get(entry, "kind").filter(|v| !v.is_null()) {
                pairs.push(("kind", kind.clone()));
            }
            if let Some(marker_id) = target
                .and_then(|target| get(target, "marker_id"))
                .filter(|v| !v.is_null())
            {
                pairs.push(("marker_id", marker_id.clone()));
            }
            pairs.push((
                "params",
                Value::Array(annotation_param_nodes(items_of(entry, "params"))),
            ));
            pairs.push(("extra_params", Value::Array(extra_params.clone())));
            if let Some(headword) = get(entry, "headword").filter(|v| !v.is_null()) {
                pairs.push(("headword", headword.clone()));
            }
            if let Some(value) = get(entry, "value").filter(|v| !v.is_null()) {
                pairs.push(("value", value.clone()));
            }
            if let Some(meta) = meta {
                for (attr, key) in [
                    ("contributor", "contributor"),
                    ("role", "role"),
                    ("dynasty", "dynasty"),
                    ("era", "era"),
                    ("era_code", "era_code"),
                    ("era_year", "era_year"),
                    ("iso", "iso"),
                    ("nature", "nature"),
                ] {
                    if let Some(value) = get(meta, key).filter(|v| !v.is_null()) {
                        pairs.push((attr, value.clone()));
                    }
                }
            }
            if let Some(line) = get(entry, "line").filter(|v| !v.is_null()) {
                pairs.push(("line", line.clone()));
            }
            if let Some(column) = get(entry, "column").filter(|v| !v.is_null()) {
                pairs.push(("column", column.clone()));
            }
            spans.push(core("AnnotationSpan", pairs));
        }
    }
    spans
}

fn annotation_markers(document: &Value) -> Vec<Value> {
    items_of(document, "markers")
        .iter()
        .map(|marker| {
            let mut pairs: Vec<(&str, Value)> = Vec::new();
            for key in [
                "id",
                "section_index",
                "block_index",
                "block_index_in_section",
                "offset",
                "length",
                "text",
                "line",
                "column",
            ] {
                if let Some(value) = get(marker, key) {
                    pairs.push((key, value.clone()));
                }
            }
            core("AnnotationMarker", pairs)
        })
        .collect()
}

fn annotation_text_sections(document: &Value) -> Vec<Value> {
    items_of(document, "text_sections")
        .iter()
        .map(|section| {
            let mut pairs: Vec<(&str, Value)> = Vec::new();
            for key in ["level", "label", "index", "start_block", "end_block"] {
                if let Some(value) = get(section, key) {
                    pairs.push((key, value.clone()));
                }
            }
            core("AnnotationTextSection", pairs)
        })
        .collect()
}

/// CHAM annotation section descriptors carried through the CoreModel so
/// sections survive the round trip with their metadata, source position and
/// entry count — including sections with no entries.
fn annotation_section_descriptors(document: &Value) -> Vec<Value> {
    items_of(document, "sections")
        .iter()
        .map(|section| {
            let meta = get(section, "meta");
            let mut pairs: Vec<(&str, Value)> = Vec::new();
            if let Some(name) = get(section, "name").filter(|v| !v.is_null()) {
                pairs.push(("name", name.clone()));
            }
            if let Some(meta) = meta {
                for key in [
                    "contributor", "role", "dynasty", "era", "era_code", "era_year", "iso",
                    "nature",
                ] {
                    if let Some(value) = get(meta, key).filter(|v| !v.is_null()) {
                        pairs.push((key, value.clone()));
                    }
                }
            }
            pairs.push((
                "extra_params",
                Value::Array(match meta {
                    Some(meta) => annotation_param_nodes(items_of(meta, "extra")),
                    None => Vec::new(),
                }),
            ));
            if let Some(line) = get(section, "line").filter(|v| !v.is_null()) {
                pairs.push(("line", line.clone()));
            }
            if let Some(column) = get(section, "column").filter(|v| !v.is_null()) {
                pairs.push(("column", column.clone()));
            }
            pairs.push((
                "entry_count",
                Value::Number((items_of(section, "entries").len() as i64).into()),
            ));
            core("AnnotationSection", pairs)
        })
        .collect()
}

/// A small helper so a `Value::Null` target is skipped without cloning.
trait IntoNonNull {
    fn into_non_null(self) -> Option<Value>;
}

impl IntoNonNull for Value {
    fn into_non_null(self) -> Option<Value> {
        if self.is_null() {
            None
        } else {
            Some(self)
        }
    }
}

// ---------------------------------------------------------------------------
// CoreModel -> CHAM format model
// ---------------------------------------------------------------------------

struct Config {
    book: Option<Value>,
    layers: Vec<Value>,
    lexicons: Vec<Value>,
    registries: Vec<Value>,
}

fn empty_config() -> Config {
    Config {
        book: None,
        layers: Vec::new(),
        lexicons: Vec::new(),
        registries: Vec::new(),
    }
}

/// `FromCoreModel#frontmatter_hash`: the first `FrontmatterBlock` child's
/// entries as a native hash (via `Codec.to_hash`), in entry order.
fn frontmatter_hash(core_model: &Value) -> Option<Vec<(String, Value)>> {
    if type_of(core_model) != Some("DocumentElement") {
        return None;
    }
    let block = items_of(core_model, "children")
        .iter()
        .find(|child| type_of(child) == Some("FrontmatterBlock"))?;
    let mut out = Vec::new();
    for entry in items_of(block, "entries") {
        let key = to_s(get(entry, "key"));
        let value = fm_value_to_native(get(entry, "value").unwrap_or(&Value::Null));
        out.push((key, value));
    }
    Some(out)
}

/// `CoreModel::FrontmatterValue#to_native`.
fn fm_value_to_native(value: &Value) -> Value {
    match get(value, "value_type").and_then(Value::as_str) {
        Some("array") => Value::Array(
            items_of(value, "items")
                .iter()
                .map(fm_value_to_native)
                .collect(),
        ),
        Some("map") => {
            let mut map = Map::new();
            for entry in items_of(value, "entries") {
                let key = to_s(get(entry, "key"));
                map.insert(
                    key,
                    fm_value_to_native(get(entry, "value").unwrap_or(&Value::Null)),
                );
            }
            Value::Object(map)
        }
        Some("string") => get(value, "string_value").cloned().unwrap_or(Value::Null),
        Some("integer") => get(value, "integer_value").cloned().unwrap_or(Value::Null),
        Some("float") => get(value, "float_value").cloned().unwrap_or(Value::Null),
        Some("boolean") => get(value, "boolean_value").cloned().unwrap_or(Value::Null),
        Some("date") => get(value, "date_value").cloned().unwrap_or(Value::Null),
        Some("datetime") => get(value, "datetime_value").cloned().unwrap_or(Value::Null),
        Some("time") => get(value, "time_value").cloned().unwrap_or(Value::Null),
        Some("symbol") => get(value, "symbol_value").cloned().unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

fn build_frontmatter(
    core_model: &Value,
    hash: Vec<(String, Value)>,
) -> Result<(Value, Config), String> {
    let mut data: Map<String, Value> = Map::new();
    for (key, value) in hash {
        data.insert(key, value);
    }
    let config = extract_configuration(&mut data)?;
    let mut frontmatter = build_cham_model("Frontmatter", &Value::Object(data.clone()))?;
    // `meta.id = core.id if meta.id.to_s.empty? && core.id`
    let core_id = get(core_model, "id").cloned().unwrap_or(Value::Null);
    let current_id = get(&frontmatter, "id")
        .map(|v| to_s(Some(v)))
        .unwrap_or_default();
    if current_id.is_empty() && !core_id.is_null() {
        if let Some(object) = frontmatter.as_object_mut() {
            object.insert("id".to_string(), core_id);
        }
    }
    let core_title = get(core_model, "title").cloned().unwrap_or(Value::Null);
    let current_title = get(&frontmatter, "title")
        .map(|v| to_s(Some(v)))
        .unwrap_or_default();
    if current_title.is_empty() && !core_title.is_null() {
        if let Some(object) = frontmatter.as_object_mut() {
            object.insert("title".to_string(), core_title);
        }
    }
    Ok((frontmatter, config))
}

fn build_fallback_frontmatter(core_model: &Value) -> Result<(Value, Config), String> {
    let metadata = get(core_model, "attributes").filter(|attrs| type_of(attrs) == Some("Metadata"));
    let metadata_value = |key: &str| -> Option<Value> {
        let attrs = metadata?;
        items_of(attrs, "entries").iter().find_map(|entry| {
            if to_s(get(entry, "key")) == key {
                Some(get(entry, "value").cloned().unwrap_or(Value::Null))
            } else {
                None
            }
        })
    };
    let dynasty = metadata_value("cham-dynasty").filter(|v| !v.is_null());
    let era = metadata_value("cham-era").filter(|v| !v.is_null());
    let date = if dynasty.is_some() || era.is_some() {
        Some(cham_mat(
            "Date",
            vec![
                ("dynasty", dynasty.unwrap_or(Value::Null)),
                ("era", era.unwrap_or(Value::Null)),
            ],
        ))
    } else {
        None
    };
    let mut pairs: Vec<(&str, Value)> = Vec::new();
    if let Some(id) = get(core_model, "id").filter(|v| !v.is_null()) {
        pairs.push(("id", id.clone()));
    }
    if let Some(title) = get(core_model, "title").filter(|v| !v.is_null()) {
        pairs.push(("title", title.clone()));
    }
    if let Some(title_en) = metadata_value("cham-title-en").filter(|v| !v.is_null()) {
        pairs.push(("title_en", title_en));
    }
    if let Some(genre) = metadata_value("cham-genre").filter(|v| !v.is_null()) {
        pairs.push(("genre", genre));
    }
    if let Some(date) = date {
        pairs.push(("date", date));
    }
    Ok((cham_mat("Frontmatter", pairs), empty_config()))
}

fn extract_configuration(data: &mut Map<String, Value>) -> Result<Config, String> {
    let book_raw = data.remove("book");
    let layers_raw = data.remove("layers");
    let lexicons_raw = match data.remove("lexicons") {
        Some(value) if !value.is_null() => Some(value),
        _ => data.remove("lexicon"),
    };
    let registries_raw = match data.remove("registries") {
        Some(value) if !value.is_null() => Some(value),
        _ => data.remove("registry"),
    };
    let book = match &book_raw {
        Some(Value::Object(_)) => Some(build_cham_model(
            "BookConfiguration",
            book_raw.as_ref().unwrap(),
        )?),
        _ => None,
    };
    let layers = collection_models(layers_raw.as_ref(), "Layer")?;
    let lexicons = collection_models(lexicons_raw.as_ref(), "Lexicon")?;
    let registries = collection_models(registries_raw.as_ref(), "Registry")?;
    Ok(Config {
        book: book.filter(|value| !drop_empty(value)),
        layers,
        lexicons,
        registries,
    })
}

fn collection_models(raw: Option<&Value>, model: &str) -> Result<Vec<Value>, String> {
    let Some(Value::Array(items)) = raw else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in items {
        if item.is_object() {
            let built = build_cham_model(model, item)?;
            if !drop_empty(&built) {
                out.push(built);
            }
        }
    }
    Ok(out)
}

/// Build a CHAM model wire from a native hash whose keys are its mapping
/// (wire) names — the Rust counterpart of the lutaml `from_hash` coercion
/// the CHAM transforms call. Unknown keys ride through as lutaml's unmapped
/// attributes do.
fn build_cham_model(model: &str, raw: &Value) -> Result<Value, String> {
    let Some(source) = raw.as_object() else {
        return Ok(cham_mat(model, Vec::new()));
    };
    let records = wire::attr_records("cham", model)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut attrs: Map<String, Value> = Map::new();
    let mut unmapped: Vec<(String, Value)> = Vec::new();
    for (key, value) in source {
        let record = records.iter().find(|record| {
            let wire_name = record
                .get("wire_name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| record.get("name").and_then(Value::as_str).unwrap_or(""));
            wire_name == key
        });
        let Some(record) = record else {
            if !value.is_null() {
                unmapped.push((key.clone(), value.clone()));
            }
            continue;
        };
        let Some(attr) = record.get("name").and_then(Value::as_str) else {
            continue;
        };
        let kind = record
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("scalar");
        let collection = record
            .get("collection")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let model_wire = record
            .get("model_wire")
            .and_then(Value::as_str)
            .unwrap_or("");
        if collection {
            let Some(items) = value.as_array() else {
                continue;
            };
            let mut built = Vec::new();
            for item in items {
                if kind == "model" {
                    if item.is_object() {
                        let child = build_cham_model(model_wire, item)?;
                        if !drop_empty(&child) {
                            built.push(child);
                        }
                    }
                } else if !drop_empty(item) {
                    built.push(item.clone());
                }
            }
            if !built.is_empty() || keeps_empty_collection(model, attr) {
                attrs.insert(attr.to_string(), Value::Array(built));
            }
            continue;
        }
        if kind == "model" {
            if value.is_object() {
                let child = build_cham_model(model_wire, value)?;
                if !drop_empty(&child) {
                    attrs.insert(attr.to_string(), child);
                }
            }
            continue;
        }
        if kind == "passthrough" {
            // Untyped scalar (`id`, `hierarchy[].parent`): keep the source
            // scalar's type (integer vs string).
            if !value.is_null() {
                attrs.insert(attr.to_string(), value.clone());
            }
            continue;
        }
        let scalar = record
            .get("scalar")
            .and_then(Value::as_str)
            .unwrap_or("string");
        if let Some(coerced) = coerce_scalar(scalar, value) {
            attrs.insert(attr.to_string(), coerced);
        }
    }
    let mut wire_value = cham_mat_map(model, &attrs);
    if let Some(object) = wire_value.as_object_mut() {
        for (key, value) in unmapped {
            object.insert(key, value);
        }
    }
    Ok(wire_value)
}

fn coerce_scalar(scalar: &str, value: &Value) -> Option<Value> {
    match scalar {
        "integer" => match value {
            Value::Number(number) => number.as_i64().map(|n| Value::Number(n.into())),
            Value::String(text) => text
                .trim()
                .parse::<i64>()
                .ok()
                .map(|n| Value::Number(n.into())),
            _ => None,
        },
        "boolean" => match value {
            Value::Bool(flag) => Some(Value::Bool(*flag)),
            Value::String(text) => match text.trim() {
                "true" => Some(Value::Bool(true)),
                "false" => Some(Value::Bool(false)),
                _ => None,
            },
            _ => None,
        },
        _ => match value {
            Value::Null => None,
            Value::String(text) => Some(Value::String(text.clone())),
            Value::Number(number) => Some(Value::String(number.to_string())),
            Value::Bool(flag) => Some(Value::String(flag.to_string())),
            other => Some(other.clone()),
        },
    }
}

/// `FromCoreModel#collect_paragraphs`: the paragraph nodes in pre-order,
/// skipping syntax trees and the frontmatter block.
fn collect_paragraphs(core_model: &Value) -> Vec<&Value> {
    let mut acc = Vec::new();
    collect_paragraphs_into(core_model, &mut acc);
    acc
}

fn collect_paragraphs_into<'a>(node: &'a Value, acc: &mut Vec<&'a Value>) {
    let Some(node_type) = type_of(node) else {
        return;
    };
    if node_type == "FrontmatterBlock" {
        return;
    }
    if node_type == "ParagraphBlock" {
        acc.push(node);
    }
    if node_type == "DocumentElement" || wire::has_attr("core", node_type, "children") {
        for child in items_of(node, "children") {
            collect_paragraphs_into(child, acc);
        }
    }
}

fn paragraph_flat_text(paragraph: &Value) -> String {
    let content = get(paragraph, "content")
        .map(|v| to_s(Some(v)))
        .unwrap_or_default();
    let children = items_of(paragraph, "children");
    if children.is_empty()
        || children
            .iter()
            .all(|child| type_of(child) == Some("TextContent"))
    {
        return content;
    }
    let mut out = String::new();
    for child in children {
        out.push_str(&flat_child_text(child));
    }
    out
}

fn flat_child_text(child: &Value) -> String {
    match type_of(child) {
        Some("TextContent") => to_s(get(child, "text")),
        Some(_) => {
            let content = get(child, "content")
                .map(|v| to_s(Some(v)))
                .unwrap_or_default();
            let children = items_of(child, "children");
            if children.is_empty() {
                content
            } else if type_of(child) != Some("ParagraphBlock")
                && type_of(child) != Some("ListItem")
                && children.iter().all(|c| type_of(c) == Some("TextContent"))
            {
                content
            } else {
                children.iter().map(flat_child_text).collect()
            }
        }
        None => to_s(Some(child)),
    }
}

fn paragraph_block(core_model: &Value, paragraph: &Value, index: usize) -> Value {
    let mut text = get(paragraph, "content")
        .map(|v| to_s(Some(v)))
        .unwrap_or_default();
    if text.is_empty() {
        text = paragraph_flat_text(paragraph);
    }
    let marker = items_of(core_model, "annotation_markers")
        .iter()
        .find(|marker| get(marker, "block_index").and_then(Value::as_i64) == Some(index as i64));
    let section_index = marker
        .and_then(|marker| get(marker, "section_index"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let block_index_in_section = marker
        .and_then(|marker| get(marker, "block_index_in_section"))
        .and_then(Value::as_i64)
        .unwrap_or(index as i64);
    let source_line = get(paragraph, "source_line")
        .cloned()
        .unwrap_or(Value::Null);
    cham_mat(
        "TextBlock",
        vec![
            ("section_index", Value::Number(section_index.into())),
            (
                "block_index_in_section",
                Value::Number(block_index_in_section.into()),
            ),
            ("text", sv(&text)),
            ("display", sv(&text)),
            ("source", sv(&text)),
            ("line_start", source_line.clone()),
            ("line_end", source_line),
        ],
    )
}

fn markers_from_core(core_model: &Value) -> Vec<Value> {
    if type_of(core_model) != Some("DocumentElement") {
        return Vec::new();
    }
    items_of(core_model, "annotation_markers")
        .iter()
        .map(|marker| {
            let mut pairs: Vec<(&str, Value)> = Vec::new();
            for key in [
                "id",
                "section_index",
                "block_index",
                "block_index_in_section",
                "offset",
                "length",
                "text",
                "line",
                "column",
            ] {
                if let Some(value) = get(marker, key) {
                    pairs.push((key, value.clone()));
                }
            }
            cham_mat("Marker", pairs)
        })
        .collect()
}

fn text_sections_from_core(core_model: &Value) -> Vec<Value> {
    if type_of(core_model) != Some("DocumentElement") {
        return Vec::new();
    }
    items_of(core_model, "annotation_text_sections")
        .iter()
        .map(|section| {
            let mut pairs: Vec<(&str, Value)> = Vec::new();
            for key in ["level", "label", "index", "start_block", "end_block"] {
                if let Some(value) = get(section, key) {
                    pairs.push((key, value.clone()));
                }
            }
            cham_mat("TextSection", pairs)
        })
        .collect()
}

fn param_nodes_from(params: &[Value]) -> Vec<Value> {
    params
        .iter()
        .map(|param| {
            let mut pairs: Vec<(&str, Value)> = Vec::new();
            if let Some(key) = get(param, "key").filter(|v| !v.is_null()) {
                pairs.push(("key", key.clone()));
            }
            if let Some(value) = get(param, "value").filter(|v| !v.is_null()) {
                pairs.push(("value", value.clone()));
            }
            cham_mat("AnnotationParam", pairs)
        })
        .collect()
}

/// Section metadata from a section descriptor (or, for legacy cores, the
/// first span of a section-name group).
fn section_meta_from(source: &Value) -> Value {
    let mut pairs: Vec<(&str, Value)> = Vec::new();
    for (attr, key) in [
        ("contributor", "contributor"),
        ("role", "role"),
        ("dynasty", "dynasty"),
        ("era", "era"),
        ("era_code", "era_code"),
        ("era_year", "era_year"),
        ("iso", "iso"),
        ("nature", "nature"),
    ] {
        if let Some(value) = get(source, key).filter(|v| !v.is_null()) {
            pairs.push((attr, value.clone()));
        }
    }
    pairs.push((
        "extra",
        Value::Array(param_nodes_from(items_of(source, "extra_params"))),
    ));
    cham_mat("AnnotationSectionMeta", pairs)
}

fn entry_from_span(span: &Value) -> Value {
    let mut pairs: Vec<(&str, Value)> = Vec::new();
    pairs.push(("target", parse_target(span)));
    if let Some(kind) = get(span, "kind").filter(|v| !v.is_null()) {
        pairs.push(("kind", kind.clone()));
    }
    pairs.push((
        "params",
        Value::Array(param_nodes_from(items_of(span, "params"))),
    ));
    if let Some(headword) = get(span, "headword").filter(|v| !v.is_null()) {
        pairs.push(("headword", headword.clone()));
    }
    if let Some(value) = get(span, "value").filter(|v| !v.is_null()) {
        pairs.push(("value", value.clone()));
    }
    if let Some(line) = get(span, "line").filter(|v| !v.is_null()) {
        pairs.push(("line", line.clone()));
    }
    if let Some(column) = get(span, "column").filter(|v| !v.is_null()) {
        pairs.push(("column", column.clone()));
    }
    cham_mat("AnnotationEntry", pairs)
}

fn transform_annotations(core_model: &Value) -> Vec<Value> {
    let is_document = type_of(core_model) == Some("DocumentElement");
    let spans: &[Value] = if is_document {
        items_of(core_model, "annotations")
    } else {
        &[]
    };
    let descriptors: &[Value] = if is_document {
        items_of(core_model, "annotation_sections")
    } else {
        &[]
    };
    if descriptors.is_empty() {
        return transform_annotations_legacy(spans);
    }
    let mut remaining: Vec<&Value> = spans.iter().collect();
    descriptors
        .iter()
        .map(|section| {
            let count = get(section, "entry_count")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0) as usize;
            let take = count.min(remaining.len());
            let group: Vec<&Value> = remaining.drain(..take).collect();
            let entries: Vec<Value> = group.iter().map(|span| entry_from_span(span)).collect();
            let section_name = match get(section, "name") {
                Some(Value::String(name)) => name.clone(),
                Some(Value::Null) | None => "注釋".to_string(),
                Some(other) => to_s(Some(other)),
            };
            let line = get(section, "line")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(Value::Null);
            let column = get(section, "column")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(Value::Number(1.into()));
            cham_mat(
                "AnnotationSection",
                vec![
                    ("name", sv(&section_name)),
                    ("meta", section_meta_from(section)),
                    ("entries", Value::Array(entries)),
                    ("line", line),
                    ("column", column),
                ],
            )
        })
        .collect()
}

/// Cores without `annotation_sections` descriptors (legacy): group the
/// spans by section name, in document order.
fn transform_annotations_legacy(spans: &[Value]) -> Vec<Value> {
    let mut groups: Vec<(Option<String>, Vec<&Value>)> = Vec::new();
    for span in spans {
        let name = get(span, "section_name").and_then(|v| match v {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            other => Some(to_s(Some(other))),
        });
        if let Some((_, group)) = groups.iter_mut().find(|(key, _)| *key == name) {
            group.push(span);
        } else {
            groups.push((name, vec![span]));
        }
    }
    groups
        .into_iter()
        .map(|(name, group)| {
            let first = group[0];
            let entries: Vec<Value> = group.iter().map(|span| entry_from_span(span)).collect();
            let line = group
                .iter()
                .filter_map(|span| get(span, "line").and_then(Value::as_i64))
                .min();
            let section_name = match name {
                Some(name) => name,
                None => "注釋".to_string(),
            };
            cham_mat(
                "AnnotationSection",
                vec![
                    ("name", sv(&section_name)),
                    ("meta", section_meta_from(first)),
                    ("entries", Value::Array(entries)),
                    (
                        "line",
                        line.map(|n| Value::Number(n.into())).unwrap_or(Value::Null),
                    ),
                    ("column", Value::Number(1.into())),
                ],
            )
        })
        .collect()
}

fn parse_target(span: &Value) -> Value {
    let raw = get(span, "target")
        .map(|v| to_s(Some(v)))
        .unwrap_or_default();
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() >= 3 && chars[0] == '{' && chars[chars.len() - 1] == '}' {
        let inner: String = chars[1..chars.len() - 1].iter().collect();
        if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit()) {
            return cham_mat(
                "AnnotationTarget",
                vec![
                    ("type", sv("marker")),
                    (
                        "marker_id",
                        Value::Number(inner.parse::<i64>().unwrap_or(0).into()),
                    ),
                ],
            );
        }
    }
    if raw == "@title" {
        return cham_mat("AnnotationTarget", vec![("type", sv("title"))]);
    }
    if raw == "@full" {
        return cham_mat("AnnotationTarget", vec![("type", sv("full"))]);
    }
    if raw.starts_with("@range:") {
        if let Some(selection) = crate::cham_target::parse_range_exact(&raw) {
            return crate::cham_target::range_target_value(&selection);
        }
    }
    if let Some(rest) = raw.strip_prefix("@verse:") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return cham_mat(
                "AnnotationTarget",
                vec![
                    ("type", sv("verse-all")),
                    (
                        "line",
                        Value::Number(rest.parse::<i64>().unwrap_or(0).into()),
                    ),
                ],
            );
        }
        let parts: Vec<&str> = rest.splitn(2, ':').collect();
        if parts.len() == 2 && !parts[0].is_empty() && parts[0].chars().all(|c| c.is_ascii_digit())
        {
            let tail = parts[1];
            let (char_part, end_part) = match tail.split_once('-') {
                Some((c, e)) => (c, Some(e)),
                None => (tail, None),
            };
            let valid = !char_part.is_empty()
                && char_part.chars().all(|c| c.is_ascii_digit())
                && match end_part {
                    Some(end) => !end.is_empty() && end.chars().all(|c| c.is_ascii_digit()),
                    None => true,
                };
            if valid {
                let mut pairs: Vec<(&str, Value)> = vec![
                    ("type", sv("verse")),
                    (
                        "line",
                        Value::Number(parts[0].parse::<i64>().unwrap_or(0).into()),
                    ),
                    (
                        "char",
                        Value::Number(char_part.parse::<i64>().unwrap_or(0).into()),
                    ),
                ];
                if let Some(end) = end_part {
                    pairs.push((
                        "end_offset",
                        Value::Number(end.parse::<i64>().unwrap_or(0).into()),
                    ));
                }
                return cham_mat("AnnotationTarget", pairs);
            }
        }
    }
    if let Some(rest) = raw.strip_prefix("@v:") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return cham_mat(
                "AnnotationTarget",
                vec![
                    ("type", sv("verse-all")),
                    (
                        "line",
                        Value::Number(rest.parse::<i64>().unwrap_or(0).into()),
                    ),
                ],
            );
        }
    }
    if !raw.contains('\n') {
        if let Some(rest) = raw.strip_prefix('@') {
            if raw.ends_with(']') {
                if let Some(open) = rest.find('[') {
                    let digits = &rest[..open];
                    if digits.chars().all(|c| c.is_ascii_digit()) && open < rest.len() - 1 {
                        let quote = &rest[open + 1..rest.len() - 1];
                        let mut pairs: Vec<(&str, Value)> =
                            vec![("type", sv("text")), ("quote", sv(quote))];
                        if !digits.is_empty() {
                            pairs.push((
                                "verse_hint",
                                Value::Number(digits.parse::<i64>().unwrap_or(0).into()),
                            ));
                        }
                        return cham_mat("AnnotationTarget", pairs);
                    }
                }
            }
        }
    }
    let mut pairs: Vec<(&str, Value)> = vec![("type", sv("marker"))];
    if let Some(marker_id) = get(span, "marker_id").filter(|v| !v.is_null()) {
        pairs.push(("marker_id", marker_id.clone()));
    }
    cham_mat("AnnotationTarget", pairs)
}

/// Render the CHAM annotation layer as a text appendix so CHAM -> Markdown
/// and CHAM -> AsciiDoc conversions do not silently drop annotations.
/// Markdown uses `##` headings and `-` bullets; AsciiDoc uses `==` and `*`.
pub(crate) fn cham_annotation_appendix(core: &Value, asciidoc: bool) -> String {
    let is_document = type_of(core) == Some("DocumentElement");
    let annotations: &[Value] = if is_document {
        items_of(core, "annotations")
    } else {
        &[]
    };
    if annotations.is_empty() {
        return String::new();
    }
    let heading = if asciidoc { "==" } else { "##" };
    let bullet = if asciidoc { "*" } else { "-" };
    let mut order: Vec<String> = Vec::new();
    for annotation in annotations {
        let name = section_name_of(annotation);
        if !order.contains(&name) {
            order.push(name);
        }
    }
    let mut out = String::new();
    for name in order {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&format!("{heading} {name}\n"));
        for annotation in annotations {
            if section_name_of(annotation) != name {
                continue;
            }
            let kind = to_s(get(annotation, "kind"));
            let target = to_s(get(annotation, "target"));
            let params: Vec<String> = items_of(annotation, "params")
                .iter()
                .map(|param| {
                    format!(
                        "{}:{}",
                        to_s(get(param, "key")),
                        to_s(get(param, "value"))
                    )
                })
                .collect();
            let headword = to_s(get(annotation, "headword"));
            let value = to_s(get(annotation, "value"))
                .replace('\n', " ")
                .trim()
                .to_string();
            let mut line = format!("{bullet} `{target}` {kind}");
            if !params.is_empty() {
                line.push_str(&format!(" ({})", params.join(", ")));
            }
            if !headword.is_empty() {
                if asciidoc {
                    line.push_str(&format!(" *{headword}*"));
                } else {
                    line.push_str(&format!(" **{headword}**"));
                }
            }
            if !value.is_empty() {
                line.push_str(&format!(": {value}"));
            }
            let meta: Vec<String> = [
                ("contributor", "contributor"),
                ("role", "role"),
                ("dynasty", "dynasty"),
                ("era", "era"),
                ("era_code", "eraCode"),
                ("era_year", "era_year"),
                ("iso", "iso"),
                ("nature", "nature"),
            ]
            .iter()
            .filter_map(|(key, label)| {
                let value = to_s(get(annotation, key));
                if value.is_empty() {
                    None
                } else {
                    Some(format!("{label}={value}"))
                }
            })
            .collect();
            if !meta.is_empty() {
                line.push_str(&format!(" — {}", meta.join(", ")));
            }
            out.push_str(&line);
            out.push('\n');
        }
    }
    out.trim_end().to_string()
}

fn section_name_of(annotation: &Value) -> String {
    let name = to_s(get(annotation, "section_name"));
    if name.is_empty() {
        "注釋".to_string()
    } else {
        name
    }
}
