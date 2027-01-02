//! ceradoc-rs — the Rust core for Ceradoc (#390).
//!
//! Stage 1 (this crate): execute a sealed PARG artifact's grammar
//! through the parsanol engine and apply the embedded `model_bindings`
//! table in Rust — parse + inflate with no Ruby in the loop.
//!
//! # Scope and ownership (ceradoc/ceradoc-rs#73)
//!
//! Ceradoc is the processor for multiple carrier syntaxes: sealed-PARG
//! parsing and serialization, the per-format CoreModel transforms and
//! serializers, and the container, HTML, Mirror and OSCAL lanes. The
//! Selagraph language model layer (evaluation, contexts, rule derivation,
//! assertions, LML vocabulary tables and instance materialization) belongs
//! to the Selagraph engine (`selagraph-rs`); Metanorma consumes the
//! canonical model. A document profile (the Metanorma flavour document
//! scheme — the labels Ceradoc assigns to CoreModel nodes for downstream
//! processing, whatever carrier syntax the document arrived in) is not
//! LutaML LML; the opt-in `lml` module is a Ceradoc-owned compatibility
//! surface that delegates LML model-schema compilation to `lutaml-rs`, and
//! no LutaML parser reads Selagraph profile syntax.
//!
//! ```no_run
//! use std::fs;
//! let text = fs::read_to_string("grammar/ceradoc-adoc.artifact.json").unwrap();
//! let inflated = ceradoc::parse(&text, "document", "= T\n\ntext\n").unwrap();
//! ```

pub mod adoc_core;
pub mod adoc_serialize;
pub mod artifact;
pub mod batch;
pub mod bindings;
pub mod cham_core;
mod cham_hooks;
mod cham_selection;
mod cham_target;
#[cfg(not(target_arch = "wasm32"))]
pub mod cham_piece;
pub mod cham_serialize;
pub mod cham_validate;
#[cfg(not(target_arch = "wasm32"))]
pub mod capi;
mod citation;
pub mod compile;
pub mod conformance;
#[cfg(not(target_arch = "wasm32"))]
pub mod conformance_runner;
pub mod diff;
pub mod docx_core;
pub mod document_profile;
pub mod hooks;
#[cfg(not(target_os = "windows"))]
pub mod html;
pub mod latex_core;
mod latex_hooks;
pub mod latex_serialize;
#[cfg(feature = "lml")]
pub mod lml;
mod markdown_hooks;
mod md_entities;
mod md_inflate;
pub mod md_parse;
pub mod md_serializer;
pub mod md_transform;
pub mod mirror;
pub mod models_gen;
pub mod needs_provides;
pub mod odt_core;
pub mod oscal_core;
pub mod oscal_serialize;
pub mod rst_core;
mod rst_hooks;
pub mod rst_serialize;
pub mod selagraph_core;
mod selagraph_expression;
mod selagraph_hooks;
pub mod selagraph_serialize;
pub(crate) mod symbol_font;
pub mod wire;
pub(crate) mod zip;
#[cfg(not(target_arch = "wasm32"))]
pub mod yaml;

/// The sealed AsciiDoc grammar artifact shipped with the crate.
pub const ADOC_ARTIFACT: &str = include_str!("../grammar/ceradoc-adoc.artifact.json");

/// The sealed Markdown grammar artifact shipped with the crate.
pub const MARKDOWN_ARTIFACT: &str = include_str!("../grammar/ceradoc-markdown.artifact.json");

/// The sealed LaTeX grammar artifact shipped with the crate.
pub const LATEX_ARTIFACT: &str = include_str!("../grammar/ceradoc-latex.artifact.json");

/// The sealed Selagraph grammar artifact shipped with the crate.
pub const SELAGRAPH_ARTIFACT: &str = include_str!("../grammar/ceradoc-selagraph.artifact.json");

/// The sealed reStructuredText grammar artifact shipped with the crate.
pub const RST_ARTIFACT: &str = include_str!("../grammar/ceradoc-rst.artifact.json");

/// The sealed CHAM grammar artifact shipped with the crate.
pub const CHAM_ARTIFACT: &str = include_str!("../grammar/ceradoc-cham.artifact.json");

pub use artifact::{load_artifact, ModelBindings};
pub use batch::{
    convert_many, convert_many_with_artifact, ConvertError, ConvertRequest, ConvertResult,
    CONVERSION_FAILED, UNSUPPORTED_CONVERSION,
};
pub use bindings::{Binding, Inflater, Via};
pub use cham_core::{cham_from_core, cham_to_core};
pub use cham_serialize::serialize_cham_model;
pub use cham_validate::validate_cham;
pub use compile::{compile_artifact, embed_model_bindings, seal_artifact};
pub use diff::{compare_core, diff_core, diff_core_report, Change, Report, KINDS};
pub use latex_core::{latex_from_core, latex_to_core};
pub use latex_serialize::serialize_latex_model;
#[cfg(feature = "lml")]
pub use lml::{
    lml_describe, lml_fill, lml_import, lml_materialize, lml_schema_json, lml_validate,
    VOCABULARY_FORMAT,
};
pub use md_serializer::serialize_md_model;
pub use md_transform::{md_from_core, md_to_core};
pub use docx_core::{core_to_docx, docx_to_core};
pub use needs_provides::{needs_provides, node_needs_provides};
pub use odt_core::odt_to_core;
pub use oscal_core::{oscal_from_core, oscal_from_core_with_uuid};
pub use oscal_serialize::{core_to_oscal, serialize_oscal_model};
pub use rst_core::{rst_from_core, rst_to_core};
pub use rst_serialize::serialize_rst_model;
pub use selagraph_core::{selagraph_from_core, selagraph_from_core_with_engine, selagraph_to_core};
pub use selagraph_serialize::serialize_selagraph_model;

use serde_json::Value;

pub type Error = String;

/// Parse Markdown input into the format-model wire JSON (standalone
/// form of `Engine::parse_markdown`).
pub fn parse_markdown(input: &str) -> Result<Value, Error> {
    md_inflate::parse_markdown_model(input)
}

/// Parse `input` from the artifact's named entry and inflate the raw
/// capture tree through the embedded model-bindings table.
///
/// The artifact must be its original sealed text: the engine verifies
/// the byte checksum before executing.
pub fn parse(artifact_json: &str, entry: &str, input: &str) -> Result<Value, Error> {
    let artifact = load_artifact(artifact_json)?;
    if !carries_frontmatter(&artifact) {
        let raw = parse_shape(artifact_json, entry, input)?;
        return inflate(artifact_json, &raw);
    }
    let (frontmatter, body) = split_frontmatter(input);
    let raw = parse_shape(artifact_json, entry, &body)?;
    let mut value = inflate(artifact_json, &raw)?;
    attach_frontmatter(&mut value, entry, frontmatter);
    Ok(value)
}

/// Whether the artifact's format carries a `---` frontmatter block the
/// document model holds as text. Only the AsciiDoc lane declares one: for
/// every other format a leading `---` is ordinary content, and splitting it
/// off would lose it.
fn carries_frontmatter(artifact: &Value) -> bool {
    layer_of(artifact) == "adoc"
}

/// The format-agnostic `---\n...\n---\n` frontmatter split (the
/// shared `CoreModel::FrontmatterBlock::TextSplitter` convention).
pub fn split_frontmatter(text: &str) -> (Option<String>, String) {
    if text.is_empty() {
        return (None, String::new());
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let opens = lines.first().is_some_and(|line| line.trim() == "---");
    if !opens {
        return (None, text.to_string());
    }
    let close = (1..lines.len()).find(|&i| {
        let trimmed = lines[i].trim();
        trimmed == "---" || trimmed == "..."
    });
    let Some(close) = close else {
        return (None, text.to_string());
    };
    let frontmatter: String = lines[1..close].concat();
    let mut body: String = lines[(close + 1)..].concat();
    if body.starts_with('\n') {
        body = body.trim_start_matches('\n').to_string();
    }
    (Some(frontmatter), body)
}

fn attach_frontmatter(value: &mut Value, entry: &str, frontmatter: Option<String>) {
    if entry != "document" {
        return;
    }
    let Some(frontmatter) = frontmatter else {
        return;
    };
    // An empty `---\n---\n` block is still a frontmatter block: keeping it
    // makes the block survive the round trip (ceradoc-ruby#723).
    if let Some(map) = value.as_object_mut() {
        if map.get("model").and_then(Value::as_str) == Some("Document") {
            map.insert("frontmatter".to_string(), Value::String(frontmatter));
        }
    }
}

/// Parse + inflate with a rule-group filter: a rule tagged `group:` is
/// included only when its tag is listed; untagged rules always run.
pub fn parse_with_groups(
    artifact_json: &str,
    entry: &str,
    input: &str,
    groups: &[String],
) -> Result<Value, Error> {
    let raw = parse_shape(artifact_json, entry, input)?;
    inflate_with_groups(artifact_json, &raw, groups)
}

/// The raw capture tree (the Ruby `GrammarBackend.parse` surface).
pub fn parse_shape(artifact_json: &str, entry: &str, input: &str) -> Result<Value, Error> {
    let parg = parsanol::parg::PargArtifact::from_json(artifact_json).map_err(|e| e.to_string())?;
    parg.parse_shape(entry, input).map_err(|e| e.to_string())
}

/// Apply the embedded model-bindings table to a raw capture tree.
pub fn inflate(artifact_json: &str, raw: &Value) -> Result<Value, Error> {
    inflate_with_groups(artifact_json, raw, &[])
}

/// Apply the table with a rule-group filter (empty slice = every rule).
pub fn inflate_with_groups(
    artifact_json: &str,
    raw: &Value,
    groups: &[String],
) -> Result<Value, Error> {
    let artifact = load_artifact(artifact_json)?;
    let filter = if groups.is_empty() {
        None
    } else {
        Some(groups)
    };
    let table = ModelBindings::from_artifact_with_groups(&artifact, filter)?;
    let layer = layer_of(&artifact);
    let inflater = Inflater::for_layer(&table, layer, Some(artifact_json.to_string()))?;
    inflater.inflate(raw)
}

/// Parse a named artifact entry and inflate it (the recursive path the
/// table-cell inline hook needs).
pub(crate) fn parse_entry_inflated(
    artifact_json: &str,
    entry: &str,
    input: &str,
) -> Result<Value, Error> {
    let raw = parse_shape(artifact_json, entry, input)?;
    inflate(artifact_json, &raw)
}

/// A loaded artifact engine: the parsed PARG artifact, its embedded
/// model-bindings table, and the inflater — built once and reused
/// across inputs (the handle-backed engine surface the bindings wrap).
pub struct Engine {
    parg: parsanol::parg::PargArtifact,
    inflater: Inflater,
    frontmatter: bool,
    pub layer: &'static str,
}

fn strip_definition_term_children(value: &mut Value) {
    match value {
        Value::Array(items) => {
            for item in items {
                strip_definition_term_children(item);
            }
        }
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("DefinitionItem") {
                map.remove("term_children");
            }
            for item in map.values_mut() {
                strip_definition_term_children(item);
            }
        }
        _ => {}
    }
}

impl Engine {
    pub fn new(artifact_json: &str) -> Result<Self, Error> {
        let parg =
            parsanol::parg::PargArtifact::from_json(artifact_json).map_err(|e| e.to_string())?;
        let artifact = load_artifact(artifact_json)?;
        let table = ModelBindings::from_artifact_with_groups(&artifact, None)?;
        let layer = layer_of(&artifact);
        let inflater = Inflater::for_layer(&table, layer, None)?;
        Ok(Self {
            parg,
            inflater,
            frontmatter: carries_frontmatter(&artifact),
            layer,
        })
    }

    pub fn parse_shape(&self, entry: &str, input: &str) -> Result<Value, Error> {
        self.parg
            .parse_shape(entry, input)
            .map_err(|e| e.to_string())
    }

    pub fn inflate(&self, raw: &Value) -> Result<Value, Error> {
        // The inflater keeps a reference to this engine so recursive
        // entry parses (table-cell inline parsing) reuse the parsed
        // artifact and bindings.
        self.inflater.inflate_with_engine(raw, self)
    }

    pub fn parse(&self, entry: &str, input: &str) -> Result<Value, Error> {
        if !self.frontmatter {
            let raw = self.parse_shape(entry, input)?;
            return self.inflate(&raw);
        }
        let (frontmatter, body) = split_frontmatter(input);
        let raw = self.parse_shape(entry, &body)?;
        let mut value = self.inflate(&raw)?;
        attach_frontmatter(&mut value, entry, frontmatter);
        Ok(value)
    }

    /// Parse Markdown input into the format-model wire JSON (the Rust
    /// counterpart of Ruby `Ceradoc::Markdown.parse(input).to_json`).
    /// The Markdown grammar does not use the bound artifact; the method
    /// ignores `self` and runs the crate's dedicated Markdown parser.
    pub fn parse_markdown(&self, input: &str) -> Result<Value, Error> {
        md_inflate::parse_markdown_model(input)
    }

    /// Parse AsciiDoc input from the `document` entry and transform the
    /// resulting format-model JSON into the CoreModel hub JSON (the Rust
    /// port of Ruby's `Ceradoc.parse(input, format: :asciidoc)`).
    pub fn parse_to_core(&self, input: &str) -> Result<Value, Error> {
        let format_model = self.parse("document", input)?;
        crate::adoc_core::transform_with_engine(self, &format_model)
    }

    /// Like `parse_to_core`, carrying the in-memory definition-list inline
    /// children fields (`term_children`, `definition_children`) used by the
    /// Ruby DefinitionItem model and the Markdown serializer.
    pub fn parse_to_core_rich(&self, input: &str) -> Result<Value, Error> {
        let format_model = self.parse("document", input)?;
        crate::adoc_core::transform_with_engine_rich(self, &format_model)
    }

    /// Bytes-in → bytes-out AsciiDoc to Markdown conversion through the
    /// shared engine (the Rust fast path for `Ceradoc.convert`).
    pub fn convert_asciidoc_to_markdown(&self, input: &str) -> Result<String, Error> {
        let parsed = self.parse("document", input)?;
        let core = crate::adoc_core::transform_with_engine_rich(self, &parsed)?;
        let format_model = crate::md_transform::md_from_core(&core)?;
        crate::md_serializer::serialize_md_model(&format_model)
    }

    /// Parse AsciiDoc input to the CoreModel hub JSON and serialize it
    /// back to AsciiDoc text through the Rust FromCoreModel + Serializer
    /// ports (the Rust counterpart of Ruby
    /// `Ceradoc::AsciiDoc.serialize(Ceradoc.parse(input, format: :asciidoc))`).
    pub fn to_adoc(&self, input: &str) -> Result<String, Error> {
        let parsed = self.parse("document", input)?;
        let mut core = crate::adoc_core::transform_with_engine_rich(self, &parsed)?;
        // The rich parse carries definition-list inline children. Only the
        // definition children are serialized: term markup stays on the
        // recorded `terms` strings, matching the Ruby serializer wire
        // (ceradoc-ruby#861).
        strip_definition_term_children(&mut core);
        crate::adoc_serialize::adoc_to_adoc(&core)
    }

    /// Serialize CoreModel hub JSON to AsciiDoc text.
    pub fn serialize_core_to_adoc(&self, core: &Value) -> Result<String, Error> {
        crate::adoc_serialize::adoc_to_adoc(core)
    }

    /// Parse Markdown input directly to the CoreModel hub JSON.
    pub fn parse_markdown_to_core(&self, input: &str) -> Result<Value, Error> {
        let format_model = self.parse_markdown(input)?;
        crate::md_transform::md_to_core(&format_model)
    }

    /// Serialize CoreModel hub JSON to Markdown text.
    pub fn serialize_core_to_markdown(&self, core: &Value) -> Result<String, Error> {
        let format_model = crate::md_transform::md_from_core(core)?;
        crate::md_serializer::serialize_md_model(&format_model)
    }

    /// Bytes-in → bytes-out Markdown to AsciiDoc conversion through the
    /// shared engine.
    pub fn convert_markdown_to_asciidoc(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_markdown_to_core(input)?;
        crate::adoc_serialize::adoc_to_adoc(&core)
    }

    /// Parse Selagraph input from the `document` entry and transform the
    /// resulting format-model JSON into the CoreModel hub JSON (the Rust
    /// port of Ruby's `Ceradoc.parse(input, format: :selagraph)`).
    pub fn parse_selagraph_to_core(&self, input: &str) -> Result<Value, Error> {
        let format_model = self.parse("document", input)?;
        crate::selagraph_core::selagraph_to_core(&format_model)
    }

    /// Serialize CoreModel hub JSON to Selagraph text.
    pub fn serialize_core_to_selagraph(&self, core: &Value) -> Result<String, Error> {
        let format_model = crate::selagraph_core::selagraph_from_core_with_engine(self, core)?;
        crate::selagraph_serialize::serialize_selagraph_model(&format_model)
    }

    /// Parse Selagraph input to the CoreModel hub JSON and serialize it back
    /// to Selagraph text (the Rust counterpart of Ruby
    /// `Ceradoc::Selagraph.serialize(Ceradoc.parse(input, format: :selagraph))`).
    pub fn to_selagraph(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_selagraph_to_core(input)?;
        self.serialize_core_to_selagraph(&core)
    }

    /// Bytes-in → bytes-out Selagraph to Markdown conversion through the
    /// shared engine.
    pub fn convert_selagraph_to_markdown(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_selagraph_to_core(input)?;
        self.serialize_core_to_markdown(&core)
    }

    /// Bytes-in → bytes-out Selagraph to AsciiDoc conversion through the
    /// shared engine.
    pub fn convert_selagraph_to_asciidoc(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_selagraph_to_core(input)?;
        crate::adoc_serialize::adoc_to_adoc(&core)
    }

    /// Bytes-in → bytes-out Selagraph to HTML conversion through the shared
    /// engine and the moxml HTML serializer.
    #[cfg(not(target_os = "windows"))]
    pub fn convert_selagraph_to_html(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_selagraph_to_core(input)?;
        crate::html::core_to_html(&core)
    }

    /// Parse LaTeX input from the `document` entry and transform the
    /// resulting format-model JSON into the CoreModel hub JSON (the Rust
    /// port of Ruby's `Ceradoc.parse(input, format: :latex)`).
    pub fn parse_latex_to_core(&self, input: &str) -> Result<Value, Error> {
        let format_model = self.parse("document", input)?;
        crate::latex_core::latex_to_core(&format_model)
    }

    /// Serialize CoreModel hub JSON to LaTeX text.
    pub fn serialize_core_to_latex(&self, core: &Value) -> Result<String, Error> {
        let format_model = crate::latex_core::latex_from_core(core)?;
        crate::latex_serialize::serialize_latex_model(&format_model)
    }

    /// Parse LaTeX input to the CoreModel hub JSON and serialize it back to
    /// LaTeX text.
    pub fn to_latex(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_latex_to_core(input)?;
        self.serialize_core_to_latex(&core)
    }

    /// Bytes-in → bytes-out LaTeX to Markdown conversion through the shared
    /// engine.
    pub fn convert_latex_to_markdown(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_latex_to_core(input)?;
        self.serialize_core_to_markdown(&core)
    }

    /// Bytes-in → bytes-out LaTeX to AsciiDoc conversion through the shared
    /// engine.
    pub fn convert_latex_to_asciidoc(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_latex_to_core(input)?;
        crate::adoc_serialize::adoc_to_adoc(&core)
    }

    /// Bytes-in → bytes-out LaTeX to HTML conversion through the shared
    /// engine and the moxml HTML serializer.
    #[cfg(not(target_os = "windows"))]
    pub fn convert_latex_to_html(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_latex_to_core(input)?;
        crate::html::core_to_html(&core)
    }

    /// Parse reStructuredText input from the `document` entry into the RST
    /// format-model wire JSON (the Rust counterpart of Ruby
    /// `Ceradoc::Rst.parse(input)`).
    pub fn parse_rst(&self, input: &str) -> Result<Value, Error> {
        self.parse("document", input)
    }

    /// Parse reStructuredText input from the `document` entry and transform
    /// the resulting format-model JSON into the CoreModel hub JSON (the Rust
    /// port of Ruby's `Ceradoc.parse(input, format: :rst)`).
    pub fn parse_rst_to_core(&self, input: &str) -> Result<Value, Error> {
        let format_model = self.parse("document", input)?;
        crate::rst_core::rst_to_core(&format_model)
    }

    /// Serialize CoreModel hub JSON to reStructuredText text.
    pub fn serialize_core_to_rst(&self, core: &Value) -> Result<String, Error> {
        let format_model = crate::rst_core::rst_from_core(core)?;
        crate::rst_serialize::serialize_rst_model(&format_model)
    }

    /// Parse reStructuredText input to the CoreModel hub JSON and serialize
    /// it back to reStructuredText text.
    pub fn to_rst(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_rst_to_core(input)?;
        self.serialize_core_to_rst(&core)
    }

    /// Bytes-in → bytes-out reStructuredText to Markdown conversion through
    /// the shared engine.
    pub fn convert_rst_to_markdown(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_rst_to_core(input)?;
        self.serialize_core_to_markdown(&core)
    }

    /// Bytes-in → bytes-out reStructuredText to AsciiDoc conversion through
    /// the shared engine.
    pub fn convert_rst_to_asciidoc(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_rst_to_core(input)?;
        crate::adoc_serialize::adoc_to_adoc(&core)
    }

    /// Bytes-in → bytes-out reStructuredText to HTML conversion through the
    /// shared engine and the moxml HTML serializer.
    #[cfg(not(target_os = "windows"))]
    pub fn convert_rst_to_html(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_rst_to_core(input)?;
        crate::html::core_to_html(&core)
    }

    /// Parse CHAM input from the `document` entry into the CHAM format-model
    /// wire JSON (the Rust counterpart of Ruby `Ceradoc::Cham.parse(input)`).
    pub fn parse_cham(&self, input: &str) -> Result<Value, Error> {
        self.parse("document", input)
    }

    /// Parse CHAM input from the `document` entry and transform the
    /// resulting format-model JSON into the CoreModel hub JSON (the Rust
    /// port of Ruby's `Ceradoc.parse(input, format: :cham)`).
    pub fn parse_cham_to_core(&self, input: &str) -> Result<Value, Error> {
        let format_model = self.parse("document", input)?;
        crate::cham_core::cham_to_core(&format_model)
    }

    /// Load a CHAM piece folder (native builds): the primary `text.cham.md`
    /// merged with its secondary `*.cham.md` annotation files and
    /// `part-*.cham.md` parts, with `contributors` / `date` / `genre`
    /// inherited from the nearest ancestor `book.yaml` when unset (§04,
    /// §10, §18). Returns the merged CHAM format-model JSON.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_cham_piece(&self, dir: &std::path::Path) -> Result<Value, Error> {
        crate::cham_piece::load_piece_with(self, dir)
    }

    /// Validate CHAM input and return the diagnostic list (the JSON array
    /// of `code` / `anchor` / `line` / `column` / `severity` / `message`
    /// objects, CHAM001–CHAM012): the Rust counterpart of Ruby
    /// `Ceradoc::Cham.validate(Ceradoc::Cham.parse(input))`.
    pub fn validate_cham(&self, input: &str) -> Result<Value, Error> {
        let format_model = self.parse_cham(input)?;
        Ok(Value::Array(crate::cham_validate::validate_cham(&format_model)))
    }

    /// Serialize CoreModel hub JSON to CHAM text.
    pub fn serialize_core_to_cham(&self, core: &Value) -> Result<String, Error> {
        let format_model = crate::cham_core::cham_from_core(core)?;
        crate::cham_serialize::serialize_cham_model(&format_model)
    }

    /// Serialize CoreModel hub JSON to CHAM text in the requested
    /// representation (`"markdown"` or `"adoc"`).
    pub fn serialize_core_to_cham_with_representation(
        &self,
        core: &Value,
        representation: &str,
    ) -> Result<String, Error> {
        let format_model = crate::cham_core::cham_from_core(core)?;
        crate::cham_serialize::serialize_cham_model_with_representation(
            &format_model,
            Some(representation),
        )
    }

    /// Parse CHAM input to the CoreModel hub JSON and serialize it back to
    /// CHAM text.
    pub fn to_cham(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_cham_to_core(input)?;
        self.serialize_core_to_cham(&core)
    }

    /// Bytes-in → bytes-out CHAM to Markdown conversion through the shared
    /// engine.
    pub fn convert_cham_to_markdown(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_cham_to_core(input)?;
        let mut markdown = self.serialize_core_to_markdown(&core)?;
        let appendix = crate::cham_core::cham_annotation_appendix(&core, false);
        if !appendix.is_empty() {
            if !markdown.is_empty() && !markdown.ends_with('\n') {
                markdown.push('\n');
            }
            if !markdown.is_empty() {
                markdown.push('\n');
            }
            markdown.push_str(&appendix);
            markdown.push('\n');
        }
        Ok(markdown)
    }

    /// Bytes-in → bytes-out CHAM to AsciiDoc conversion through the shared
    /// engine.
    pub fn convert_cham_to_asciidoc(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_cham_to_core(input)?;
        let mut asciidoc = crate::adoc_serialize::adoc_to_adoc(&core)?;
        let appendix = crate::cham_core::cham_annotation_appendix(&core, true);
        if !appendix.is_empty() {
            if !asciidoc.is_empty() && !asciidoc.ends_with('\n') {
                asciidoc.push('\n');
            }
            if !asciidoc.is_empty() {
                asciidoc.push('\n');
            }
            asciidoc.push_str(&appendix);
            asciidoc.push('\n');
        }
        Ok(asciidoc)
    }

    /// Bytes-in → bytes-out CHAM to HTML conversion through the shared
    /// engine and the moxml HTML serializer.
    #[cfg(not(target_os = "windows"))]
    pub fn convert_cham_to_html(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_cham_to_core(input)?;
        crate::html::core_to_html(&core)
    }

    /// Project a CoreModel hub JSON document to the OSCAL catalog model
    /// wire (`Ceradoc::Oscal.to_catalog(core).to_hash`).
    pub fn oscal_from_core(&self, core: &Value) -> Result<Value, Error> {
        crate::oscal_core::oscal_from_core(core)
    }

    /// Serialize a CoreModel hub JSON document to OSCAL text in the
    /// requested format (`"yaml"` default, `"json"` or `"xml"`), the Rust
    /// port of `Ceradoc.serialize(core, to: :oscal, format:, pretty:, uuid:)`.
    pub fn core_to_oscal(
        &self,
        core: &Value,
        format: &str,
        pretty: bool,
        uuid: Option<&str>,
    ) -> Result<String, Error> {
        crate::oscal_serialize::core_to_oscal(core, format, pretty, uuid)
    }

    /// Parse HTML to CoreModel wire JSON through moxml-rs + leptris-rs.
    #[cfg(not(target_os = "windows"))]
    pub fn parse_html_to_core(&self, input: &str) -> Result<Value, Error> {
        crate::html::html_to_core(input)
    }

    /// Serialize CoreModel wire JSON to HTML through moxml-rs + leptris-rs.
    #[cfg(not(target_os = "windows"))]
    pub fn core_to_html(&self, core: &Value) -> Result<String, Error> {
        crate::html::core_to_html(core)
    }

    /// Bytes-in → bytes-out AsciiDoc to HTML conversion through the shared
    /// engine and the moxml HTML serializer.
    #[cfg(not(target_os = "windows"))]
    pub fn convert_asciidoc_to_html(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_to_core(input)?;
        crate::html::core_to_html(&core)
    }

    /// Bytes-in → bytes-out Markdown to HTML conversion through the shared
    /// engine and the moxml HTML serializer.
    #[cfg(not(target_os = "windows"))]
    pub fn convert_markdown_to_html(&self, input: &str) -> Result<String, Error> {
        let core = self.parse_markdown_to_core(input)?;
        crate::html::core_to_html(&core)
    }

    /// Serialize a CoreModel hub JSON document to the Mirror node wire
    /// JSON — the Rust port of Ruby's `Ceradoc::Mirror.transform(core)`.
    pub fn core_to_mirror(&self, core: &Value) -> Result<Value, Error> {
        crate::mirror::core_to_mirror(core)
    }

    /// Parse an ODT package (ZIP bytes) into the CoreModel hub JSON (the
    /// Rust counterpart of Ruby `Ceradoc.parse(bytes, format: :odt)`).
    pub fn parse_odt_to_core(&self, input: &[u8]) -> Result<Value, Error> {
        crate::odt_core::odt_to_core(input)
    }

    /// Parse a DOCX package (ZIP bytes) into the CoreModel hub JSON (the
    /// Rust counterpart of Ruby `Ceradoc::Docx.parse_to_core(input)`).
    pub fn parse_docx_to_core(&self, input: &[u8]) -> Result<Value, Error> {
        crate::docx_core::docx_to_core(input)
    }

    /// Serialize CoreModel hub JSON to DOCX package bytes (the Rust
    /// counterpart of Ruby `Ceradoc::Docx.serialize(core, output_path: ...)`).
    pub fn serialize_core_to_docx(&self, core: &Value) -> Result<Vec<u8>, Error> {
        crate::docx_core::core_to_docx(core)
    }

    /// Needs/provides view over a CoreModel hub JSON document.
    pub fn needs_provides(&self, core: &Value) -> Result<Value, Error> {
        Ok(crate::needs_provides::needs_provides(core))
    }

    /// Needs/provides view over a single CoreModel node subtree.
    pub fn node_needs_provides(&self, node: &Value) -> Result<Value, Error> {
        Ok(crate::needs_provides::node_needs_provides(node))
    }

    /// Semantic diff of two CoreModel hub JSON documents (ceradoc-rs#50):
    /// the `{"changes": [...]}` report, the same changes at the same
    /// paths as Ruby's `Ceradoc::Diff.compare(a, b)`.
    pub fn diff_core(&self, a_core: &Value, b_core: &Value) -> Result<Value, Error> {
        Ok(crate::diff::report_value(&crate::diff::compare_core(
            a_core, b_core,
        )))
    }

    /// Compile LML schema text into the sealed vocabulary table
    /// (ceradoc-rs#33). The LML lane is artifact-independent; the handle
    /// method mirrors the module-level [`lml_import`].
    #[cfg(feature = "lml")]
    pub fn lml_import(&self, lml_text: &str) -> Result<String, Error> {
        crate::lml::lml_import(lml_text)
    }

    /// One class's definition from an [`lml_import`] vocabulary table.
    #[cfg(feature = "lml")]
    pub fn lml_describe(&self, import_json: &str, class_name: &str) -> Result<String, Error> {
        crate::lml::lml_describe(import_json, class_name)
    }

    /// Hydrate an instance of `class_name` from a data JSON.
    #[cfg(feature = "lml")]
    pub fn lml_fill(
        &self,
        import_json: &str,
        class_name: &str,
        data_json: &str,
    ) -> Result<String, Error> {
        crate::lml::lml_fill(import_json, class_name, data_json)
    }

    /// Fill and serialize an instance through the model's mappings.
    #[cfg(feature = "lml")]
    pub fn lml_materialize(
        &self,
        import_json: &str,
        class_name: &str,
        data_json: &str,
        format: &str,
    ) -> Result<String, Error> {
        crate::lml::lml_materialize(import_json, class_name, data_json, format)
    }

    /// Validate a data JSON against the imported class schema.
    #[cfg(feature = "lml")]
    pub fn lml_validate(
        &self,
        import_json: &str,
        class_name: &str,
        data_json: &str,
    ) -> Result<String, Error> {
        crate::lml::lml_validate(import_json, class_name, data_json)
    }

    /// The runtime's JSON Schema for the imported vocabulary.
    #[cfg(feature = "lml")]
    pub fn lml_schema_json(&self, import_json: &str, root: &str) -> Result<String, Error> {
        crate::lml::lml_schema_json(import_json, root)
    }
}

/// The model layer an artifact's wire speaks, read off its grammar name:
/// the layer decides which hook table a `via:` resolves in and which model
/// classes the inflater materializes (`schema/model_schema.json`).
fn layer_of(artifact: &Value) -> &'static str {
    match artifact.get("grammar").and_then(Value::as_str) {
        Some("CeradocMarkdown") => "md",
        Some("CeradocLatex") => "latex",
        Some("CeradocSelagraph") => "selagraph",
        Some("CeradocRst") => "rst",
        Some("CeradocCham") => "cham",
        _ => "adoc",
    }
}
