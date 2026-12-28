//! Cross-runtime conformance over the sealed parity vector corpus (#670).
//!
//! The corpus (`ceradoc-ruby`'s `roundtrip/vectors/`) is a manifest
//! (`manifest.yml`) plus one sealed vector per `<case>@<layer>`: the input
//! text and the JSON/YAML serialization of the model the Ruby lane
//! materialized from it. A runtime conforms when, for every vector whose
//! (format, layer) has a native lane (`native_reach` in the manifest), its
//! own parse materializes the same model as the sealed JSON and its
//! serialization reproduces the sealed bytes.
//!
//! Reach is per layer, not per format: a format whose artifact carries a
//! `model_bindings` table has a native `parse` (format-model) lane long
//! before its `hub` (CoreModel transform + serializer) lane, so the
//! manifest states both flags per format and a `parse`-only format's hub
//! vectors are reported as not covered, never as a pass.
//!
//! This module is the part every runtime shares: reading the manifest —
//! so the coverage statement is generated from `native_reach`, never
//! hand-written — and locating the first diverging node between two
//! materialized models. It is pure string processing so the wasm
//! projection can expose it unchanged; the per-runtime runners add only
//! file I/O and their own parse/serialize entry points.

use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// The layer names a vector may pin (`Ceradoc::Roundtrip::Vector::Capabilities`).
pub const LAYERS: [&str; 3] = ["hub", "format-model", "mirror"];

/// The reach key that names each layer of `native_reach`, in the order the
/// coverage statement lists them: `parse` is the format-model lane, `hub`
/// the CoreModel lane it feeds, `mirror` the CoreModel -> Mirror serializer
/// lane (serializer-side only — there is no Mirror parse lane).
pub const REACH_LAYERS: [(&str, &str); 3] = [
    ("parse", "format-model"),
    ("hub", "hub"),
    ("mirror", "mirror"),
];

/// One format's native reach: whether the engine reaches each layer.
///
/// `mirror` is optional so a manifest sealed before the Mirror lane existed
/// still reads: an absent key means the corpus declares no Mirror layer for
/// the format (it is not reported and does not block `full`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct LayerReach {
    pub parse: bool,
    pub hub: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mirror: Option<bool>,
}

impl LayerReach {
    /// The reach of one layer by its layer name (`hub`, `format-model`,
    /// `mirror`).
    pub fn layer(&self, layer: &str) -> bool {
        match layer {
            "hub" => self.hub,
            "format-model" => self.parse,
            "mirror" => self.mirror.unwrap_or(false),
            _ => false,
        }
    }

    /// Whether every layer has a native lane (the derived
    /// `native_lane_formats` view of the reach).
    pub fn full(&self) -> bool {
        self.parse && self.hub && self.mirror.unwrap_or(true)
    }
}

/// Sealed serialization paths of one vector, relative to the vectors root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SealedPaths {
    pub json: String,
    pub yaml: String,
}

/// Checksums recorded for one vector, as written by the sealer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Checksums {
    pub input: String,
    pub json: String,
    pub yaml: String,
}

/// One sealed vector, as listed in the corpus manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VectorEntry {
    pub id: String,
    pub layer: String,
    pub format: String,
    pub input: String,
    pub sealed: SealedPaths,
    pub sha256: Checksums,
}

/// Coverage of one (format, layer) lane, derived from the manifest's
/// `native_reach`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaneCoverage {
    pub format: String,
    pub layer: String,
    pub covered: bool,
    pub vectors: usize,
}

/// Which (format, layer) lanes the native engine covers and which vectors
/// exist for each; the reach statement is generated from this, never typed
/// by hand.
impl LaneCoverage {
    /// `format/layer`, the id every runner's report names a lane by.
    pub fn key(&self) -> String {
        format!("{}/{}", self.format, self.layer)
    }

    pub fn line(&self) -> String {
        if self.covered {
            format!(
                "{}: covered (native lane; {} vectors)",
                self.key(),
                self.vectors
            )
        } else {
            format!(
                "{}: not covered (no native lane; {} vectors)",
                self.key(),
                self.vectors
            )
        }
    }
}

/// The parsed corpus manifest (`roundtrip/vectors/manifest.yml`).
#[derive(Debug, Clone, Serialize)]
pub struct Manifest {
    pub schema: u64,
    /// Native reach per format, in manifest order.
    pub native_reach: BTreeMap<String, LayerReach>,
    /// The derived one-release view for runners that predate the
    /// per-layer statement: the formats whose every layer is native.
    pub native_lane_formats: Vec<String>,
    /// One entry per (format, layer) lane in the corpus: each declared
    /// format with its `parse` then its `hub` lane, in manifest order,
    /// then the lanes of formats the reach does not mention, sorted.
    pub lanes: Vec<LaneCoverage>,
    /// The reach statement: one line per lane (`LaneCoverage::line`).
    pub coverage: Vec<String>,
    pub entries: Vec<VectorEntry>,
}

impl Manifest {
    /// Whether the native engine reaches `layer` for `format`.
    pub fn covers(&self, format: &str, layer: &str) -> bool {
        self.native_reach
            .get(format)
            .is_some_and(|reach| reach.layer(layer))
    }

    /// Vectors whose (format, layer) has a native lane.
    pub fn native_vectors(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| self.covers(&e.format, &e.layer))
            .count()
    }

    /// Vectors for lanes that have no native lane — reported as
    /// "not covered", never as a pass.
    pub fn uncovered_vectors(&self) -> usize {
        self.entries.len() - self.native_vectors()
    }
}

/// Parse the corpus manifest.
///
/// The manifest is machine-generated by the Ruby sealer
/// (`rake roundtrip:vectors:seal`, Ruby `YAML.dump`), with the fixed
/// shape documented in `docs/_references/parity-vectors.adoc`; this
/// reads that shape without a YAML dependency so the same code runs in
/// the wasm projection. Unknown fields (e.g. `expected_downgrade`, whose
/// long value Psych wraps onto continuation lines) are skipped.
///
/// A manifest sealed before the per-layer statement carries only
/// `native_lane_formats`; its reach is derived (every layer of a listed
/// format is native), so a runner reads either shape.
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    #[derive(Default)]
    struct Pending {
        id: String,
        layer: Option<String>,
        format: Option<String>,
        input: Option<String>,
        sealed_json: Option<String>,
        sealed_yaml: Option<String>,
        sha256_input: Option<String>,
        sha256_json: Option<String>,
        sha256_yaml: Option<String>,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Other,
        NativeFormats,
        NativeReach,
        Entries,
    }

    let mut schema: Option<u64> = None;
    let mut native_lane_formats: Vec<String> = Vec::new();
    let mut native_reach: BTreeMap<String, LayerReach> = BTreeMap::new();
    let mut saw_native_reach = false;
    let mut reach_format: Option<String> = None;
    let mut entries: Vec<VectorEntry> = Vec::new();
    let mut section = Section::Other;
    let mut pending: Option<Pending> = None;
    let mut sub: Option<&str> = None;

    let finish = |pending: Option<Pending>, entries: &mut Vec<VectorEntry>| -> Result<(), String> {
        let Some(entry) = pending else { return Ok(()) };
        let id = entry.id;
        let missing = |field: &str| format!("manifest entry `{id}`: missing `{field}`");
        let layer = entry.layer.ok_or_else(|| missing("layer"))?;
        if !LAYERS.contains(&layer.as_str()) {
            return Err(format!("manifest entry `{id}`: unknown layer `{layer}`"));
        }
        entries.push(VectorEntry {
            id: id.clone(),
            layer,
            format: entry.format.ok_or_else(|| missing("format"))?,
            input: entry.input.ok_or_else(|| missing("input"))?,
            sealed: SealedPaths {
                json: entry.sealed_json.ok_or_else(|| missing("sealed.json"))?,
                yaml: entry.sealed_yaml.ok_or_else(|| missing("sealed.yaml"))?,
            },
            sha256: Checksums {
                input: entry.sha256_input.ok_or_else(|| missing("sha256.input"))?,
                json: entry.sha256_json.ok_or_else(|| missing("sha256.json"))?,
                yaml: entry.sha256_yaml.ok_or_else(|| missing("sha256.yaml"))?,
            },
        });
        Ok(())
    };

    for (number, raw) in text.lines().enumerate() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" {
            continue;
        }
        let indent = line.len() - trimmed.len();
        let error = |message: String| format!("manifest line {}: {message}", number + 1);

        match indent {
            0 => {
                if let Some(item) = trimmed.strip_prefix("- ") {
                    if section == Section::NativeFormats {
                        native_lane_formats.push(scalar(item));
                    }
                    continue;
                }
                finish(pending.take(), &mut entries)?;
                sub = None;
                reach_format = None;
                if let Some(rest) = trimmed.strip_prefix("native_lane_formats:") {
                    section = Section::NativeFormats;
                    let rest = rest.trim();
                    if rest.starts_with('[') && rest.ends_with(']') {
                        let inner = rest[1..rest.len() - 1].trim();
                        if !inner.is_empty() {
                            native_lane_formats.extend(inner.split(',').map(scalar));
                        }
                    }
                } else if let Some(rest) = trimmed.strip_prefix("native_reach:") {
                    section = Section::NativeReach;
                    saw_native_reach = true;
                    // Psych writes the map over indented lines; anything
                    // inline is a shape this reader does not know.
                    if !rest.trim().is_empty() {
                        return Err(error("native_reach: expected an indented map".to_string()));
                    }
                } else if trimmed == "entries:" {
                    section = Section::Entries;
                } else {
                    section = Section::Other;
                    if let Some(rest) = trimmed.strip_prefix("schema:") {
                        schema = Some(rest.trim().parse::<u64>().map_err(|_| {
                            error(format!("schema is not a number: {}", rest.trim()))
                        })?);
                    }
                }
            }
            2 => match section {
                Section::NativeReach => {
                    let name = trimmed.strip_suffix(':').map(scalar).ok_or_else(|| {
                        error(format!("native_reach: expected `<format>:`, got `{trimmed}`"))
                    })?;
                    reach_format = Some(name);
                }
                Section::Entries if trimmed.ends_with(':') => {
                    let id = scalar(&trimmed[..trimmed.len() - 1]);
                    finish(pending.take(), &mut entries)?;
                    pending = Some(Pending {
                        id,
                        ..Pending::default()
                    });
                    sub = None;
                }
                _ => {}
            },
            4 if section == Section::NativeReach => {
                let (key, value) = split_key_value(trimmed);
                let format = reach_format.as_deref().ok_or_else(|| {
                    error(format!("native_reach: `{key}` outside a format block"))
                })?;
                let native = match value {
                    "true" => true,
                    "false" => false,
                    other => {
                        return Err(error(format!(
                            "native_reach.{format}.{key} is not a boolean: {other}"
                        )))
                    }
                };
                let reach = native_reach.entry(format.to_string()).or_default();
                match key {
                    "parse" => reach.parse = native,
                    "hub" => reach.hub = native,
                    "mirror" => reach.mirror = Some(native),
                    _ => return Err(error(format!("native_reach.{format}: unknown layer `{key}`"))),
                }
            }
            4 => {
                let Some(entry) = pending.as_mut() else {
                    continue;
                };
                let (key, value) = split_key_value(trimmed);
                match key {
                    "layer" => entry.layer = Some(scalar(value)),
                    "format" => entry.format = Some(scalar(value)),
                    "input" => entry.input = Some(scalar(value)),
                    "sealed" => sub = Some("sealed"),
                    "sha256" => sub = Some("sha256"),
                    // Any other field is skipped together with its
                    // wrapped continuation lines (`expected_downgrade`).
                    _ => sub = Some("skip"),
                }
            }
            6 => {
                let Some(entry) = pending.as_mut() else {
                    continue;
                };
                let (key, value) = split_key_value(trimmed);
                match (sub, key) {
                    (Some("sealed"), "json") => entry.sealed_json = Some(scalar(value)),
                    (Some("sealed"), "yaml") => entry.sealed_yaml = Some(scalar(value)),
                    (Some("sha256"), "input") => entry.sha256_input = Some(scalar(value)),
                    (Some("sha256"), "json") => entry.sha256_json = Some(scalar(value)),
                    (Some("sha256"), "yaml") => entry.sha256_yaml = Some(scalar(value)),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    finish(pending.take(), &mut entries)?;

    let schema = schema.ok_or_else(|| "manifest: missing `schema`".to_string())?;
    if schema != 1 {
        return Err(format!("manifest: unsupported schema {schema}"));
    }
    if !saw_native_reach {
        // A manifest sealed before the per-layer statement: a listed
        // format had a native lane at every layer, so its reach is full.
        if native_lane_formats.is_empty() {
            // Without either declaration no lane could be claimed covered;
            // a missing field must fail, never silently report zero coverage.
            return Err(
                "manifest: missing or empty `native_reach` and `native_lane_formats`".to_string(),
            );
        }
        for format in &native_lane_formats {
            native_reach.insert(
                format.clone(),
                LayerReach {
                    parse: true,
                    hub: true,
                    mirror: None,
                },
            );
        }
    }
    if native_reach.is_empty() {
        return Err("manifest: missing or empty `native_reach`".to_string());
    }
    for (index, entry) in entries.iter().enumerate() {
        if entries[index + 1..].iter().any(|other| other.id == entry.id) {
            return Err(format!("manifest: duplicate entry `{}`", entry.id));
        }
    }

    // The derived one-release view: when the sealer states both, they agree.
    let derived: Vec<String> = native_reach
        .iter()
        .filter(|(_, reach)| reach.full())
        .map(|(format, _)| format.clone())
        .collect();
    if saw_native_reach && !native_lane_formats.is_empty() && native_lane_formats != derived {
        return Err(format!(
            "manifest: native_lane_formats {native_lane_formats:?} disagrees with native_reach {derived:?}"
        ));
    }
    let native_lane_formats = if native_lane_formats.is_empty() {
        derived
    } else {
        native_lane_formats
    };

    let lanes = lane_coverage(&native_reach, &entries);
    let coverage = lanes.iter().map(LaneCoverage::line).collect();

    Ok(Manifest {
        schema,
        native_reach,
        native_lane_formats,
        lanes,
        coverage,
        entries,
    })
}

/// The coverage of every (format, layer) lane the corpus seals a vector
/// for: each declared format with its `parse` then its `hub` lane, in
/// manifest order, then the lanes of formats the reach does not mention.
fn lane_coverage(
    native_reach: &BTreeMap<String, LayerReach>,
    entries: &[VectorEntry],
) -> Vec<LaneCoverage> {
    let vectors = |format: &str, layer: &str| {
        entries
            .iter()
            .filter(|e| e.format == format && e.layer == layer)
            .count()
    };
    let mut lanes: Vec<LaneCoverage> = native_reach
        .iter()
        .flat_map(|(format, reach)| {
            REACH_LAYERS.iter().filter_map(move |(key, layer)| {
                let count = vectors(format, layer);
                // The Mirror lane is stated only for formats that seal a
                // Mirror vector: a manifest that predates the lane (no
                // `mirror` key) or a format with no Mirror vectors emits no
                // line, and the Ruby coverage statement skips zero-count
                // Mirror lanes the same way.
                if *key == "mirror" && (reach.mirror.is_none() || count == 0) {
                    return None;
                }
                Some(LaneCoverage {
                    format: format.clone(),
                    layer: layer.to_string(),
                    covered: match *key {
                        "parse" => reach.parse,
                        "hub" => reach.hub,
                        _ => reach.mirror.unwrap_or(false),
                    },
                    vectors: count,
                })
            })
        })
        .collect();
    let mut others: Vec<String> = Vec::new();
    for entry in entries {
        if !native_reach.contains_key(&entry.format) && !others.contains(&entry.format) {
            others.push(entry.format.clone());
        }
    }
    others.sort();
    lanes.extend(others.into_iter().flat_map(|format| {
        REACH_LAYERS.iter().filter_map(move |(key, layer)| {
            let count = vectors(&format, layer);
            if *key == "mirror" && count == 0 {
                return None;
            }
            Some(LaneCoverage {
                vectors: count,
                format: format.clone(),
                layer: layer.to_string(),
                covered: false,
            })
        })
    }));
    lanes
}

/// Parse the manifest and render the runtime-neutral plan as JSON: the
/// binding projections expose this so Python and TypeScript share the
/// manifest reading and the generated coverage statement with Rust.
pub fn manifest_json(manifest_yml: &str) -> Result<String, String> {
    let manifest = parse_manifest(manifest_yml)?;
    serde_json::to_string(&manifest).map_err(|e| e.to_string())
}

/// The first node where two materialized models disagree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Divergence {
    /// JSON-path of the diverging node (`$`, `$.children[0]`, ...).
    pub path: String,
    /// The runtime's value, compact JSON (truncated).
    pub runtime: String,
    /// The sealed value, compact JSON (truncated).
    pub sealed: String,
}

/// Result of comparing a runtime's model with the sealed model, as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffReport {
    pub equal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sealed: Option<String>,
}

impl DiffReport {
    pub fn from_divergence(divergence: Option<Divergence>) -> Self {
        match divergence {
            None => Self {
                equal: true,
                path: None,
                runtime: None,
                sealed: None,
            },
            Some(d) => Self {
                equal: false,
                path: Some(d.path),
                runtime: Some(d.runtime),
                sealed: Some(d.sealed),
            },
        }
    }
}

/// Locate the first diverging node between the sealed model and the
/// runtime's model, walking object keys in sealed order then any keys
/// only the runtime emitted.
pub fn first_difference(expected: &Value, actual: &Value) -> Option<Divergence> {
    first_difference_at(expected, actual, "$")
}

fn first_difference_at(expected: &Value, actual: &Value, path: &str) -> Option<Divergence> {
    if expected == actual {
        return None;
    }
    match (expected, actual) {
        (Value::Object(sealed), Value::Object(runtime)) => {
            for key in sealed
                .keys()
                .chain(runtime.keys().filter(|key| !sealed.contains_key(*key)))
            {
                let child = child_path(path, key);
                match (sealed.get(key), runtime.get(key)) {
                    (Some(left), Some(right)) => {
                        if let Some(found) = first_difference_at(left, right, &child) {
                            return Some(found);
                        }
                    }
                    (left, right) => {
                        return Some(Divergence {
                            path: child,
                            runtime: short(right.unwrap_or(&Value::Null), right.is_none()),
                            sealed: short(left.unwrap_or(&Value::Null), left.is_none()),
                        });
                    }
                }
            }
            None
        }
        (Value::Array(sealed), Value::Array(runtime)) => {
            for index in 0..sealed.len().max(runtime.len()) {
                let child = format!("{path}[{index}]");
                match (sealed.get(index), runtime.get(index)) {
                    (Some(left), Some(right)) => {
                        if let Some(found) = first_difference_at(left, right, &child) {
                            return Some(found);
                        }
                    }
                    (left, right) => {
                        return Some(Divergence {
                            path: child,
                            runtime: short(right.unwrap_or(&Value::Null), right.is_none()),
                            sealed: short(left.unwrap_or(&Value::Null), left.is_none()),
                        });
                    }
                }
            }
            None
        }
        _ => Some(Divergence {
            path: path.to_string(),
            runtime: short(actual, false),
            sealed: short(expected, false),
        }),
    }
}

fn child_path(path: &str, key: &str) -> String {
    let simple = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if simple {
        format!("{path}.{key}")
    } else {
        format!("{path}[{:?}]", key)
    }
}

fn short(value: &Value, missing: bool) -> String {
    if missing {
        return "<missing>".to_string();
    }
    let text = value.to_string();
    if text.chars().count() > 160 {
        let mut out: String = text.chars().take(160).collect();
        out.push('…');
        out
    } else {
        text
    }
}

/// Canonical form of a materialized model: compact JSON with every
/// object's keys sorted, so two runtimes' serializations compare
/// byte-for-byte regardless of the key order their serializers emit.
/// The binding projections expose this so every runtime compares the
/// sealed canonical output the same way.
pub fn canonical_json(json_text: &str) -> Result<String, String> {
    let value: Value = serde_json::from_str(json_text).map_err(|e| format!("json: {e}"))?;
    serde_json::to_string(&canonical_value(&value)).map_err(|e| e.to_string())
}

fn canonical_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = serde_json::Map::new();
            for key in keys {
                out.insert(key.clone(), canonical_value(&map[key]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_value).collect()),
        other => other.clone(),
    }
}

/// Compare two materialized models given as JSON text; returns the JSON
/// `DiffReport` (`{"equal":true}` or the first divergence). The binding
/// projections expose this so every runtime reports the same node path.
pub fn compare_json(expected_json: &str, actual_json: &str) -> Result<String, String> {
    let expected: Value =
        serde_json::from_str(expected_json).map_err(|e| format!("sealed json: {e}"))?;
    let actual: Value =
        serde_json::from_str(actual_json).map_err(|e| format!("runtime json: {e}"))?;
    let report = DiffReport::from_divergence(first_difference(&expected, &actual));
    serde_json::to_string(&report).map_err(|e| e.to_string())
}

/// Parse one manifest scalar: plain, single-quoted (`''` escapes the
/// quote), or double-quoted (JSON escapes).
fn scalar(raw: &str) -> String {
    let text = raw.trim();
    if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
        return text[1..text.len() - 1].replace("''", "'");
    }
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        return serde_json::from_str::<String>(text)
            .unwrap_or_else(|_| text[1..text.len() - 1].to_string());
    }
    text.to_string()
}

fn split_key_value(line: &str) -> (&str, &str) {
    match line.split_once(':') {
        Some((key, value)) => (key.trim(), value.trim()),
        None => (line.trim(), ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"---
generated_by: rake roundtrip:vectors:seal
schema: 1
native_reach:
  asciidoc:
    parse: true
    hub: true
  latex:
    parse: true
    hub: false
  markdown:
    parse: true
    hub: true
native_lane_formats:
- asciidoc
- markdown
counts:
  format-model/asciidoc: 1
  format-model/latex: 1
  hub/asciidoc: 1
  total: 2
entries:
  asciidoc:README.adoc@format-model:
    layer: format-model
    format: asciidoc
    input: asciidoc/format-model/README.adoc.input
    sealed:
      json: asciidoc/format-model/README.adoc.json
      yaml: asciidoc/format-model/README.adoc.yaml
    sha256:
      input: ccaa5ddd57d11e0c92a7d947ff9f6ad2a52e878cd98efea685e7274ba31039c02
      json: '061fde8fca18dfbeb093a6ed20619e2160b0c3498252bc6695700f56332f4137'
      yaml: 699f5889ce4d89a9fbb5d431551b7d3751140b0833d21a001dcb4460ad65acb
  latex:edge/blank@hub:
    layer: hub
    format: latex
    input: latex/hub/edge/blank.input
    sealed:
      json: latex/hub/edge/blank.json
      yaml: latex/hub/edge/blank.yaml
    sha256:
      input: aa
      json: bb
      yaml: cc
    expected_downgrade: "a wrapped reason that continues
      onto the next line"
"#;

    #[test]
    fn parses_manifest_and_generates_per_layer_coverage() {
        let manifest = parse_manifest(MANIFEST).expect("manifest parses");
        assert_eq!(manifest.schema, 1);
        assert_eq!(manifest.native_lane_formats, ["asciidoc", "markdown"]);
        assert_eq!(manifest.entries.len(), 2);
        assert_eq!(
            manifest.native_reach,
            [
                (
                    "asciidoc".to_string(),
                    LayerReach {
                        parse: true,
                        hub: true,
                        mirror: None,
                    }
                ),
                (
                    "latex".to_string(),
                    LayerReach {
                        parse: true,
                        hub: false,
                        mirror: None,
                    }
                ),
                (
                    "markdown".to_string(),
                    LayerReach {
                        parse: true,
                        hub: true,
                        mirror: None,
                    }
                ),
            ]
            .into_iter()
            .collect()
        );
        // Reach is per layer: LaTeX parses natively but its hub lane is not
        // declared, so the hub vectors are not covered.
        assert!(manifest.covers("latex", "format-model"));
        assert!(!manifest.covers("latex", "hub"));
        assert!(!manifest.covers("rst", "parse-only-format-not-declared"));
        assert_eq!(manifest.native_vectors(), 1);
        assert_eq!(manifest.uncovered_vectors(), 1);
        assert_eq!(
            manifest.coverage,
            [
                "asciidoc/format-model: covered (native lane; 1 vectors)",
                "asciidoc/hub: covered (native lane; 0 vectors)",
                "latex/format-model: covered (native lane; 0 vectors)",
                "latex/hub: not covered (no native lane; 1 vectors)",
                "markdown/format-model: covered (native lane; 0 vectors)",
                "markdown/hub: covered (native lane; 0 vectors)",
            ]
        );
        let entry = &manifest.entries[0];
        assert_eq!(entry.id, "asciidoc:README.adoc@format-model");
        assert_eq!(entry.layer, "format-model");
        assert_eq!(entry.sealed.json, "asciidoc/format-model/README.adoc.json");
        assert_eq!(
            entry.sha256.json,
            "061fde8fca18dfbeb093a6ed20619e2160b0c3498252bc6695700f56332f4137"
        );

        // The binding projections read the same statement as JSON.
        let json: Value = serde_json::from_str(&manifest_json(MANIFEST).unwrap()).unwrap();
        assert_eq!(json["native_reach"]["latex"], serde_json::json!({"parse": true, "hub": false}));
        assert_eq!(json["lanes"][3]["format"], "latex");
        assert_eq!(json["lanes"][3]["layer"], "hub");
        assert_eq!(json["lanes"][3]["covered"], false);
    }

    #[test]
    fn derives_reach_from_a_legacy_per_format_manifest() {
        // A corpus sealed before the per-layer statement: every layer of a
        // listed format was native, so the reach is derived, not guessed.
        let legacy = MANIFEST
            .replace(
                "native_reach:\n  asciidoc:\n    parse: true\n    hub: true\n  latex:\n    parse: true\n    hub: false\n  markdown:\n    parse: true\n    hub: true\n",
                "",
            )
            .replace("- markdown\n", "- markdown\n- latex\n");
        let manifest = parse_manifest(&legacy).expect("legacy manifest parses");
        assert!(manifest.covers("latex", "hub"));
        assert!(manifest.covers("latex", "format-model"));
        assert_eq!(manifest.native_vectors(), 2);
        assert_eq!(manifest.uncovered_vectors(), 0);
    }

    #[test]
    fn rejects_unknown_layer_and_missing_field() {
        let unknown_layer = MANIFEST.replace("layer: hub", "layer: middle");
        let error = parse_manifest(&unknown_layer).unwrap_err();
        assert!(error.contains("unknown layer"), "{error}");
        let missing = MANIFEST.replace(
            "      json: asciidoc/format-model/README.adoc.json\n",
            "",
        );
        let error = parse_manifest(&missing).unwrap_err();
        assert!(error.contains("sealed.json"), "{error}");
        // Without `native_reach` the legacy per-format list still names
        // the reach (derived, every layer native) ...
        let no_reach = MANIFEST.replace(
            "native_reach:\n  asciidoc:\n    parse: true\n    hub: true\n  latex:\n    parse: true\n    hub: false\n  markdown:\n    parse: true\n    hub: true\n",
            "",
        );
        assert!(parse_manifest(&no_reach)
            .expect("legacy reach")
            .covers("markdown", "hub"));
        // ... but without either declaration no lane can be claimed covered.
        let no_reach_no_formats = no_reach
            .replace("native_lane_formats:\n- asciidoc\n- markdown\n", "");
        let error = parse_manifest(&no_reach_no_formats).unwrap_err();
        assert!(error.contains("native_reach"), "{error}");
        let not_boolean = MANIFEST.replace("    hub: false", "    hub: maybe");
        let error = parse_manifest(&not_boolean).unwrap_err();
        assert!(error.contains("not a boolean"), "{error}");
        let unknown_layer_key = MANIFEST.replace("    hub: false", "    middle: false");
        let error = parse_manifest(&unknown_layer_key).unwrap_err();
        assert!(error.contains("unknown layer"), "{error}");
    }

    #[test]
    fn rejects_a_derived_view_that_disagrees_with_the_reach() {
        let disagreeing = MANIFEST.replace("- markdown\n", "- markdown\n- latex\n");
        let error = parse_manifest(&disagreeing).unwrap_err();
        assert!(error.contains("disagrees with native_reach"), "{error}");
    }

    #[test]
    fn canonical_json_sorts_keys_and_compares_equal() {
        let left = canonical_json(r#"{"b":1,"a":{"z":true,"y":[1,{"q":2,"p":3}]}}"#).unwrap();
        let right = canonical_json(r#"{"a":{"y":[1,{"p":3,"q":2}],"z":true},"b":1}"#).unwrap();
        assert_eq!(left, right);
        assert_eq!(left, r#"{"a":{"y":[1,{"p":3,"q":2}],"z":true},"b":1}"#);
        assert!(canonical_json("not json").is_err());
    }

    #[test]
    fn reports_first_diverging_node_path() {
        let sealed: Value = serde_json::from_str(
            r#"{"type":"DocumentElement","children":[{"type":"ParagraphBlock","lines":["a","b"]}]}"#,
        )
        .unwrap();
        let runtime: Value = serde_json::from_str(
            r#"{"type":"DocumentElement","children":[{"type":"ParagraphBlock","lines":["a","c"]}]}"#,
        )
        .unwrap();
        let divergence = first_difference(&sealed, &runtime).expect("differs");
        assert_eq!(divergence.path, "$.children[0].lines[1]");
        assert_eq!(divergence.sealed, "\"b\"");
        assert_eq!(divergence.runtime, "\"c\"");

        assert!(first_difference(&sealed, &sealed).is_none());
        let report: Value =
            serde_json::from_str(&compare_json(&sealed.to_string(), &runtime.to_string()).unwrap())
                .unwrap();
        assert_eq!(report["equal"], false);
        assert_eq!(report["path"], "$.children[0].lines[1]");
    }
}
