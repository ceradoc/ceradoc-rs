//! The ceradoc model-bindings evaluator (#390 stage 1): the Rust twin
//! of the Ruby `Ceradoc::BindingInflater`. A sealed PARG artifact embeds
//! a `model_bindings` table (rules keyed by capture-name set); this
//! module matches a parsed node's exact key set to a rule, assigns the
//! declared captures, and applies the rule's verb (`unwrap`, `flatten`,
//! `promote`, `string` — the same shapes the Ruby `BindingVerbs`
//! interprets) or its declared hook name. Models are emitted as
//! `{"model": <name>, ...attrs}` maps: the LML-generated model structs
//! replace the maps in a later stage.

use serde_json::{Map, Value};
use std::collections::BTreeMap;

use crate::artifact::ModelBindings;
use crate::hooks::HookEnv;

pub type BindError = String;

/// The verb catalog (schema 1.2): the shapes the evaluator interprets,
/// mirroring `Ceradoc::BindingVerbs::VERBS`.
pub const VERBS: [&str; 4] = ["unwrap", "flatten", "promote", "string"];

/// One compiled rule: the node's exact capture-key set and its parts.
#[derive(Debug, Clone)]
pub struct Binding {
    pub keys: Vec<String>,
    pub model: Option<String>,
    pub captures: BTreeMap<String, String>,
    pub defaults: Map<String, Value>,
    pub raw: BTreeMap<String, String>,
    pub via: Option<Via>,
    pub optional: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum Via {
    Hook(String),
    Verb {
        verb: String,
        config: Map<String, Value>,
        then: Option<String>,
    },
}

/// Compile the artifact's `model_bindings.rules` section.
///
/// A rule keyed by `optional:` expands to one binding per
/// present/absent combination, mirroring the Ruby inflater.
pub fn compile(table: &ModelBindings) -> Result<Vec<Binding>, BindError> {
    let mut out = Vec::new();
    for (name, rule) in &table.rules {
        let rule = rule
            .as_object()
            .ok_or_else(|| format!("rule {name}: not a mapping"))?;
        let base_keys: Vec<String> = rule
            .get("keys")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("rule {name}: missing keys"))?
            .iter()
            .filter_map(|k| k.as_str().map(str::to_string))
            .collect();
        let optional: Vec<String> = rule
            .get("optional")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|k| k.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        let via = match rule.get("via") {
            None => None,
            Some(Value::String(hook)) => Some(Via::Hook(hook.clone())),
            Some(Value::Object(map)) => {
                let verb = map
                    .get("verb")
                    .and_then(Value::as_str)
                    .ok_or_else(|| format!("rule {name}: via mapping without verb"))?
                    .to_string();
                if !VERBS.contains(&verb.as_str()) {
                    return Err(format!("rule {name}: unknown verb {verb}"));
                }
                let mut config = map.clone();
                config.remove("verb");
                let then = config
                    .remove("then")
                    .and_then(|v| v.as_str().map(str::to_string));
                Some(Via::Verb { verb, config, then })
            }
            Some(other) => {
                return Err(format!("rule {name}: unsupported via shape {other}"));
            }
        };

        // `captures` and `children` feed the same recursive inflation:
        // scalar captures and nested-node captures alike assign their
        // attribute from the named capture key.
        let mut feed = capture_map(rule.get("captures"))?;
        for (attr, capture) in capture_map(rule.get("children"))? {
            feed.insert(attr, capture);
        }

        let binding = Binding {
            keys: base_keys.clone(),
            model: rule
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_string),
            captures: feed,
            defaults: rule
                .get("defaults")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            raw: capture_map(rule.get("raw"))?,
            via,
            optional: optional.clone(),
        };

        // Expand `optional:` into one binding per present/absent set, the
        // Ruby `key_sets(keys, optional)` contract: `required = keys -
        // optional`, then one key set per subset of `optional` added to
        // `required` (the optional captures may be declared outside `keys`).
        let required: Vec<String> = base_keys
            .iter()
            .filter(|key| !optional.contains(key))
            .cloned()
            .collect();
        for mask in 0..(1usize << optional.len()) {
            let mut b = binding.clone();
            let mut keys = required.clone();
            for (i, key) in optional.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    keys.push(key.clone());
                }
            }
            keys.sort();
            b.keys = keys;
            b.captures.retain(|_, capture| b.keys.contains(capture));
            b.raw.retain(|_, capture| b.keys.contains(capture));
            out.push(b);
        }
    }
    Ok(out)
}

fn capture_map(value: Option<&Value>) -> Result<BTreeMap<String, String>, BindError> {
    let mut map = BTreeMap::new();
    if let Some(Value::Object(obj)) = value {
        for (attr, capture) in obj {
            match capture {
                Value::String(capture) => {
                    map.insert(attr.clone(), capture.clone());
                }
                other => return Err(format!("capture {attr}: unsupported shape {other}")),
            }
        }
    }
    Ok(map)
}

/// The compiled table + interpreter. A bound node's captures are
/// already transformed (children first, the Parsanol Transform order);
/// the node's rule verb/hook builds its attributes and the shared
/// schema materializes the model wire node.
struct Out {
    value: Value,
    line: Option<i64>,
}

fn line_of_json(value: &Value) -> Option<i64> {
    match value {
        Value::Object(map) if map.contains_key("model") => {
            map.get("source_line").and_then(Value::as_i64)
        }
        Value::Object(map) => map.values().find_map(line_of_json),
        Value::Array(items) => items.iter().find_map(line_of_json),
        _ => None,
    }
}

pub struct Inflater {
    pub bindings: Vec<Binding>,
    pub layer: &'static str,
    pub artifact_json: Option<String>,
}

impl Inflater {
    pub fn new(table: &ModelBindings) -> Result<Self, BindError> {
        Self::for_layer(table, "adoc", None)
    }

    pub fn for_layer(
        table: &ModelBindings,
        layer: &'static str,
        artifact_json: Option<String>,
    ) -> Result<Self, BindError> {
        Ok(Self {
            bindings: compile(table)?,
            layer,
            artifact_json,
        })
    }

    fn find(&self, node: &Map<String, Value>) -> Option<&Binding> {
        let mut keys: Vec<&String> = node.keys().collect();
        keys.sort();
        self.bindings
            .iter()
            .find(|b| b.keys.iter().eq(keys.iter().copied()))
    }

    /// Inflate one parsed node (a capture-keyed mapping) — the public
    /// entry point used by the tests and the parse pipeline.
    pub fn inflate(&self, node: &Value) -> Result<Value, BindError> {
        let env = HookEnv {
            layer: self.layer,
            artifact_json: self.artifact_json.as_deref(),
            engine: None,
        };
        Ok(self.transform(node, &env)?.value)
    }

    /// Inflate through a loaded engine: recursive entry parses reuse the
    /// engine's parsed artifact and bindings instead of re-parsing the
    /// sealed JSON per call (the table-cell hot path).
    pub(crate) fn inflate_with_engine(
        &self,
        node: &Value,
        engine: &crate::Engine,
    ) -> Result<Value, BindError> {
        let env = HookEnv {
            layer: self.layer,
            artifact_json: None,
            engine: Some(engine),
        };
        Ok(self.transform(node, &env)?.value)
    }

    /// Transform one raw subtree bottom-up: children first, then the
    /// node's binding (verbs + native hooks + model materialization) and
    /// the source-line injection.
    fn transform(&self, node: &Value, env: &HookEnv) -> Result<Out, BindError> {
        match node {
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                let mut line: Option<i64> = None;
                for item in items {
                    let child = self.transform(item, env)?;
                    if line.is_none() {
                        line = child.line;
                    }
                    out.push(child.value);
                }
                Ok(Out {
                    value: Value::Array(out),
                    line,
                })
            }
            Value::Object(map) if is_terminal(map) => {
                let line = map.get("line").and_then(Value::as_i64);
                Ok(Out {
                    value: map.get("value").cloned().unwrap_or(Value::Null),
                    line,
                })
            }
            Value::Object(map) => {
                let mut children: Map<String, Value> = Map::with_capacity(map.len());
                let mut first_line: Option<i64> = None;
                for (key, value) in map {
                    let child = self.transform(value, env)?;
                    if first_line.is_none() {
                        first_line = child.line;
                    }
                    children.insert(key.clone(), child.value);
                }
                match self.find(map) {
                    None => Ok(Out {
                        value: Value::Object(children),
                        line: first_line,
                    }),
                    Some(binding) => self.apply_binding(binding, &children, first_line, env),
                }
            }
            other => Ok(Out {
                value: other.clone(),
                line: None,
            }),
        }
    }

    fn apply_binding(
        &self,
        binding: &Binding,
        children: &Map<String, Value>,
        first_line: Option<i64>,
        env: &HookEnv,
    ) -> Result<Out, BindError> {
        let mut attrs: Map<String, Value> = binding.defaults.clone();
        for (attr, capture) in &binding.captures {
            if let Some(value) = children.get(capture) {
                attrs.insert(attr.clone(), value.clone());
            }
        }
        for (attr, capture) in &binding.raw {
            if let Some(value) = children.get(capture) {
                attrs.insert(attr.clone(), value.clone());
            }
        }
        // A rule that declares no capture and has a `via` receives the
        // node's sole capture as `node`: the `{label => payload}` shape
        // every construct of a structural grammar emits then reads in the
        // hook the way the Ruby builders read it (`label, payload =
        // node.first`), with no capture wiring restating the label.
        if binding.via.is_some() && binding.captures.is_empty() && binding.raw.is_empty() {
            if let [sole] = children.values().collect::<Vec<_>>()[..] {
                attrs.insert("node".to_string(), sole.clone());
            }
        }

        let mut result = match &binding.via {
            None => {
                if let Some(model) = &binding.model {
                    crate::wire::materialize(self.layer, model, &attrs)
                } else {
                    Value::Object(attrs)
                }
            }
            Some(Via::Hook(hook)) => {
                let value = crate::hooks::apply(hook, attrs, env)?;
                if let Some(model) = &binding.model {
                    match value {
                        Value::Object(map) => crate::wire::materialize(self.layer, model, &map),
                        other => other,
                    }
                } else {
                    value
                }
            }
            Some(Via::Verb { verb, config, then }) => {
                let mut value = apply_verb(verb, config, attrs, children)?;
                if matches!(verb.as_str(), "flatten" | "promote") && !binding.defaults.is_empty() {
                    if let Value::Object(map) = value {
                        let mut merged = binding.defaults.clone();
                        for (key, item) in map {
                            merged.insert(key, item);
                        }
                        value = Value::Object(merged);
                    }
                }
                if let Some(then_hook) = then {
                    let hook_attrs = match value {
                        Value::Object(map) => map,
                        other => {
                            let mut map = Map::new();
                            map.insert("value".to_string(), other);
                            map
                        }
                    };
                    let hooked = crate::hooks::apply(then_hook, hook_attrs, env)?;
                    value = match (&binding.model, hooked) {
                        (Some(model), Value::Object(map)) => {
                            crate::wire::materialize(self.layer, model, &map)
                        }
                        (_, other) => other,
                    };
                } else if let Some(model) = &binding.model {
                    if let Value::Object(map) = value {
                        value = crate::wire::materialize(self.layer, model, &map);
                    }
                }
                value
            }
        };

        // Only the AsciiDoc lane stamps the source line a node was parsed
        // from: its Ruby parser does, and the other formats' models leave the
        // attribute at its default.
        let is_model_map = self.layer == "adoc"
            && result
                .as_object()
                .map(|map| map.get("model").and_then(Value::as_str).is_some())
                .unwrap_or(false);
        if is_model_map {
            let needs_line = result
                .as_object()
                .map(|map| match map.get("source_line") {
                    None | Some(Value::Null) => true,
                    _ => false,
                })
                .unwrap_or(false);
            if needs_line {
                if let Some(line) = first_line {
                    if let Some(map) = result.as_object_mut() {
                        map.insert("source_line".to_string(), Value::Number(line.into()));
                    }
                }
            }
        }
        let out_line = if is_model_map {
            result.get("source_line").and_then(Value::as_i64)
        } else {
            line_of_json(&result)
        };
        Ok(Out {
            value: result,
            line: out_line,
        })
    }
}

/// Ruby truthiness: only nil and false are falsey.
fn truthy(value: &Value) -> bool {
    !matches!(value, Value::Null | Value::Bool(false))
}

fn apply_verb(
    verb: &str,
    config: &Map<String, Value>,
    mut attrs: Map<String, Value>,
    _node: &Map<String, Value>,
) -> Result<Value, BindError> {
    match verb {
        "unwrap" => {
            let key = config
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| sole_capture(&attrs, "unwrap"))
                .ok_or("verb unwrap: no key")?;
            attrs
                .remove(&key)
                .ok_or_else(|| format!("verb unwrap: capture {key} missing"))
        }
        "flatten" => {
            let key = config
                .get("key")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| sole_capture(&attrs, "flatten"))
                .ok_or("verb flatten: no key")?;
            match attrs.remove(&key) {
                Some(Value::Object(child)) if !child.contains_key("model") => {
                    Ok(Value::Object(child))
                }
                Some(other) => Err(format!(
                    "verb flatten: capture {key} is not a mapping: {other}"
                )),
                None => Err(format!("verb flatten: capture {key} missing")),
            }
        }
        "string" => {
            let capture = config
                .get("capture")
                .and_then(Value::as_str)
                .ok_or("verb string: no capture")?;
            match attrs.get(capture) {
                Some(value) => Ok(Value::String(crate::hooks::ruby_to_s(value))),
                None => Err(format!("verb string: capture {capture} missing")),
            }
        }
        "promote" => {
            let source = match config.get("source").and_then(Value::as_str) {
                Some(source) => attrs
                    .get(source)
                    .and_then(Value::as_object)
                    .ok_or_else(|| format!("verb promote: source {source} missing"))?
                    .clone(),
                None => attrs.clone(),
            };
            let specs = config
                .get("attrs")
                .and_then(Value::as_object)
                .ok_or("verb promote: no attrs spec")?;
            let mut out = Map::new();
            for (attr, spec) in specs {
                let empty_map = Map::new();
                let (key, spec_map): (&str, &Map<String, Value>) = match spec {
                    Value::String(k) => (k.as_str(), &empty_map),
                    Value::Object(map) => (
                        map.get("key")
                            .and_then(Value::as_str)
                            .unwrap_or(attr.as_str()),
                        map,
                    ),
                    other => {
                        return Err(format!("verb promote: spec {attr} invalid shape {other}"));
                    }
                };
                let raw = source.get(key);
                let mut converted = match spec_map.get("as").and_then(Value::as_str) {
                    None | Some("copy") => raw.cloned().unwrap_or(Value::Null),
                    Some("string") => {
                        Value::String(raw.map(crate::hooks::ruby_to_s).unwrap_or_default())
                    }
                    Some("string_or_nil") => match raw {
                        Some(value) if !value.is_null() => {
                            Value::String(crate::hooks::ruby_to_s(value))
                        }
                        _ => Value::Null,
                    },
                    Some("joined") => Value::String(match raw {
                        Some(Value::Array(items)) => items
                            .iter()
                            .map(crate::hooks::ruby_to_s)
                            .collect::<Vec<_>>()
                            .join(""),
                        Some(value) => crate::hooks::ruby_to_s(value),
                        None => String::new(),
                    }),
                    Some(other) => {
                        return Err(format!(
                            "verb promote: spec {attr}: unknown converter {other}"
                        ));
                    }
                };
                if spec_map
                    .get("strip")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    if let Value::String(text) = &mut converted {
                        *text = text
                            .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
                            .to_string();
                    }
                }
                if let Some(wrap) = spec_map.get("wrap").and_then(Value::as_bool) {
                    if wrap {
                        converted = match raw {
                            Some(value) if truthy(value) => Value::Array(vec![converted]),
                            _ => spec_map
                                .get("default")
                                .cloned()
                                .unwrap_or_else(|| Value::Array(Vec::new())),
                        };
                    }
                }
                out.insert(attr.clone(), converted);
            }
            Ok(Value::Object(out))
        }
        other => Err(format!("verb {other}: not implemented")),
    }
}

fn sole_capture(attrs: &Map<String, Value>, verb: &str) -> Option<String> {
    let mut keys = attrs.keys();
    let first = keys.next()?;
    if keys.next().is_none() {
        let _ = verb;
        Some(first.clone())
    } else {
        None
    }
}

fn is_terminal(map: &Map<String, Value>) -> bool {
    map.len() == 5
        && map.contains_key("value")
        && map.contains_key("line")
        && map.contains_key("column")
        && map.contains_key("offset")
        && map.contains_key("length")
}
