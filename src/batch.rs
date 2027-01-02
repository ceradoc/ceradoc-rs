//! Batch conversion (#47): `convert_many` — one result per request, in
//! request order, per-item errors isolated as data. The Rust
//! counterpart of the Ruby `Ceradoc::Batch` contract (ceradoc-ruby#674).
//!
//! A [`ConvertRequest`] names a document, its source format and its
//! target format; a [`ConvertResult`] carries either the converted
//! output or a [`ConvertError`] (`code` + `message`). A request whose
//! format is unknown, or whose conversion fails, is an item-level
//! error: the batch never aborts another item.
//!
//! # Accepted formats
//!
//! `from` and `to` name one of the engine's format lanes, matched
//! case-insensitively and with the Ruby format catalog's aliases:
//!
//! | format | aliases |
//! | --- | --- |
//! | `asciidoc` | `adoc` |
//! | `markdown` | `md`, `mdown`, `mkd` |
//! | `selagraph` | `sel` |
//! | `latex` | `tex` |
//! | `rst` | `restructuredtext` |
//! | `cham` | `cham.md` |
//!
//! Every pair of the six formats is routed through the CoreModel hub:
//! the source lane parses the document to the CoreModel and the target
//! lane serializes it (AsciiDoc to Markdown takes the dedicated
//! `convert_asciidoc_to_markdown` lane, which carries the in-memory
//! definition-list children the Markdown serializer reads). A document
//! the target lane cannot model — an AsciiDoc header on the LaTeX lane,
//! say — is a [`CONVERSION_FAILED`] item error, exactly as the
//! single-document hub path returns it; no pair of the six is an
//! unsupported conversion. The HTML layer exists only on native builds
//! (the WASM build compiles it out), so `html` stays a single-document
//! lane and is not a batch format: a request naming it fails with
//! [`UNSUPPORTED_CONVERSION`] in every runtime, like any other unknown
//! format.
//!
//! # Parallelism
//!
//! Native builds fan the requests over `std::thread::scope` (one chunk
//! per core, the results reassembled in request order); the WASM build
//! runs the same conversion loop sequentially. The results are
//! identical either way.

use std::panic::{catch_unwind, AssertUnwindSafe};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Engine;

/// The error code of a request naming an unknown format.
pub const UNSUPPORTED_CONVERSION: &str = "unsupported_conversion";
/// The error code of a request whose conversion failed.
pub const CONVERSION_FAILED: &str = "conversion_failed";

/// The format names a batch request accepts, in the order the
/// documentation lists them.
const FORMATS: [&str; 6] = ["asciidoc", "markdown", "selagraph", "latex", "rst", "cham"];

/// One unit of batch work: a document, its source format and its target
/// format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertRequest {
    /// The document text.
    pub input: String,
    /// The source format: `asciidoc`, `markdown`, `selagraph`, `latex`,
    /// `rst` or `cham` (the Ruby format aliases are accepted).
    pub from: String,
    /// The target format, from the same set as `from`.
    pub to: String,
}

impl ConvertRequest {
    /// A request converting `input` from `from` to `to`.
    pub fn new(input: impl Into<String>, from: impl Into<String>, to: impl Into<String>) -> Self {
        Self {
            input: input.into(),
            from: from.into(),
            to: to.into(),
        }
    }
}

/// A per-item failure: a machine-readable [`code`](ConvertError::code)
/// — [`UNSUPPORTED_CONVERSION`] for an unknown format,
/// [`CONVERSION_FAILED`] for a failed conversion — and a human
/// message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertError {
    pub code: String,
    pub message: String,
}

/// The outcome of one [`ConvertRequest`]: `ok` plus `output` on
/// success, or the [`ConvertError`] on failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ConvertError>,
}

impl ConvertResult {
    /// A successful result carrying the converted output.
    pub fn ok(output: impl Into<String>) -> Self {
        Self {
            ok: true,
            output: Some(output.into()),
            error: None,
        }
    }

    /// A failed result carrying the error `code` and `message`.
    pub fn error(code: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            output: None,
            error: Some(ConvertError {
                code: code.to_string(),
                message: message.into(),
            }),
        }
    }

    /// Whether the conversion produced an output.
    pub fn is_ok(&self) -> bool {
        self.ok
    }

    /// The converted document, `None` on failure.
    pub fn output(&self) -> Option<&str> {
        self.output.as_deref()
    }

    /// The error code of a failed result, `None` on success.
    pub fn error_code(&self) -> Option<&str> {
        self.error.as_ref().map(|error| error.code.as_str())
    }

    /// The error message of a failed result, `None` on success.
    pub fn error_message(&self) -> Option<&str> {
        self.error.as_ref().map(|error| error.message.as_str())
    }
}

/// The six format lanes a batch request may name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Asciidoc,
    Markdown,
    Selagraph,
    Latex,
    Rst,
    Cham,
}

impl Format {
    /// Resolve a format name (case-insensitive, Ruby catalog aliases).
    fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "asciidoc" | "adoc" => Some(Self::Asciidoc),
            "markdown" | "md" | "mdown" | "mkd" => Some(Self::Markdown),
            "selagraph" | "sel" => Some(Self::Selagraph),
            "latex" | "tex" => Some(Self::Latex),
            "rst" | "restructuredtext" => Some(Self::Rst),
            "cham" | "cham.md" => Some(Self::Cham),
            _ => None,
        }
    }
}

/// Convert a batch of documents: one result per request, in request
/// order. The AsciiDoc lane parses with the crate-embedded
/// [`ADOC_ARTIFACT`](crate::ADOC_ARTIFACT).
///
/// See the [module documentation](self) for the accepted formats and
/// the error codes.
pub fn convert_many(requests: &[ConvertRequest]) -> Vec<ConvertResult> {
    convert_many_with_artifact(requests, None)
}

/// Like [`convert_many`], with an AsciiDoc artifact override: the
/// sealed artifact text the AsciiDoc lane parses with (`None` uses the
/// crate-embedded [`ADOC_ARTIFACT`](crate::ADOC_ARTIFACT)). An artifact
/// that fails to load turns every AsciiDoc-source request into a
/// [`CONVERSION_FAILED`] item error; requests on the other lanes still
/// convert.
pub fn convert_many_with_artifact(
    requests: &[ConvertRequest],
    asciidoc_artifact: Option<&str>,
) -> Vec<ConvertResult> {
    if requests.is_empty() {
        return Vec::new();
    }
    let converter = Converter::new(asciidoc_artifact);
    convert_all(&converter, requests)
}

/// Convert every request: over `std::thread::scope` on native builds,
/// sequentially on WASM (single-threaded, the same conversion loop).
#[cfg(target_arch = "wasm32")]
fn convert_all(converter: &Converter, requests: &[ConvertRequest]) -> Vec<ConvertResult> {
    requests
        .iter()
        .map(|request| convert_request(converter, request))
        .collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn convert_all(converter: &Converter, requests: &[ConvertRequest]) -> Vec<ConvertResult> {
    convert_parallel(converter, requests)
}

/// The engines a batch converts through: the AsciiDoc artifact override
/// (if any) and the embedded per-lane engines, built once per batch.
struct Converter {
    asciidoc: Option<Result<Engine, String>>,
}

impl Converter {
    fn new(asciidoc_artifact: Option<&str>) -> Self {
        Self {
            asciidoc: asciidoc_artifact.map(Engine::new),
        }
    }

    fn asciidoc(&self) -> Result<&Engine, String> {
        match &self.asciidoc {
            Some(Ok(engine)) => Ok(engine),
            Some(Err(error)) => Err(error.clone()),
            None => crate::adoc_core::embedded_engine(),
        }
    }

    fn selagraph(&self) -> Result<&'static Engine, String> {
        crate::selagraph_core::embedded_engine()
    }

    fn latex(&self) -> Result<&'static Engine, String> {
        crate::latex_core::embedded_engine()
    }

    fn rst(&self) -> Result<&'static Engine, String> {
        crate::rst_core::embedded_engine()
    }

    fn cham(&self) -> Result<&'static Engine, String> {
        crate::cham_core::embedded_engine()
    }
}

/// Convert one request: a format error, a conversion error and a
/// conversion panic alike are that item's result, never the batch's.
fn convert_request(converter: &Converter, request: &ConvertRequest) -> ConvertResult {
    let from = match Format::parse(&request.from) {
        Some(format) => format,
        None => return unknown_format("source", &request.from),
    };
    let to = match Format::parse(&request.to) {
        Some(format) => format,
        None => return unknown_format("target", &request.to),
    };
    match catch_unwind(AssertUnwindSafe(|| {
        convert_document(converter, from, to, &request.input)
    })) {
        Ok(Ok(output)) => ConvertResult::ok(output),
        Ok(Err(message)) => ConvertResult::error(CONVERSION_FAILED, message),
        Err(payload) => ConvertResult::error(CONVERSION_FAILED, panic_message(payload.as_ref())),
    }
}

fn unknown_format(side: &str, name: &str) -> ConvertResult {
    ConvertResult::error(
        UNSUPPORTED_CONVERSION,
        format!(
            "unknown {side} format {name:?} (accepted: {})",
            FORMATS.join(", ")
        ),
    )
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        format!("conversion panicked: {text}")
    } else if let Some(text) = payload.downcast_ref::<String>() {
        format!("conversion panicked: {text}")
    } else {
        "conversion panicked".to_string()
    }
}

/// Convert one document through the hub: parse the source lane to the
/// CoreModel, serialize through the target lane. The AsciiDoc ->
/// Markdown pair takes the dedicated `convert_asciidoc_to_markdown`
/// lane (the single-document fast path the other runtimes call).
fn convert_document(
    converter: &Converter,
    from: Format,
    to: Format,
    input: &str,
) -> Result<String, String> {
    if from == Format::Asciidoc && to == Format::Markdown {
        return converter.asciidoc()?.convert_asciidoc_to_markdown(input);
    }
    let core = parse_to_core(converter, from, input)?;
    serialize_core(converter, to, &core)
}

fn parse_to_core(converter: &Converter, format: Format, input: &str) -> Result<Value, String> {
    match format {
        Format::Asciidoc => converter.asciidoc()?.parse_to_core(input),
        Format::Markdown => {
            let format_model = crate::parse_markdown(input)?;
            crate::md_to_core(&format_model)
        }
        Format::Selagraph => converter.selagraph()?.parse_selagraph_to_core(input),
        Format::Latex => converter.latex()?.parse_latex_to_core(input),
        Format::Rst => converter.rst()?.parse_rst_to_core(input),
        Format::Cham => converter.cham()?.parse_cham_to_core(input),
    }
}

fn serialize_core(converter: &Converter, format: Format, core: &Value) -> Result<String, String> {
    match format {
        Format::Asciidoc => crate::adoc_serialize::adoc_to_adoc(core),
        Format::Markdown => {
            let format_model = crate::md_from_core(core)?;
            crate::serialize_md_model(&format_model)
        }
        Format::Selagraph => converter.selagraph()?.serialize_core_to_selagraph(core),
        Format::Latex => converter.latex()?.serialize_core_to_latex(core),
        Format::Rst => converter.rst()?.serialize_core_to_rst(core),
        Format::Cham => converter.cham()?.serialize_core_to_cham(core),
    }
}

/// Run the requests over `std::thread::scope`, one contiguous chunk per
/// core, reassembling the chunk results (already in request order).
#[cfg(not(target_arch = "wasm32"))]
fn convert_parallel(converter: &Converter, requests: &[ConvertRequest]) -> Vec<ConvertResult> {
    let workers = std::thread::available_parallelism()
        .map(|cores| cores.get())
        .unwrap_or(1)
        .min(requests.len());
    if workers <= 1 {
        return requests
            .iter()
            .map(|request| convert_request(converter, request))
            .collect();
    }
    let chunk_size = requests.len().div_ceil(workers);
    let chunks: Vec<&[ConvertRequest]> = requests.chunks(chunk_size).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .iter()
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|request| convert_request(converter, request))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut results = Vec::with_capacity(requests.len());
        for (chunk, handle) in chunks.iter().zip(handles) {
            match handle.join() {
                Ok(part) => results.extend(part),
                // `convert_request` isolates conversion panics; a chunk
                // that panicked outside one still yields per-item errors
                // rather than aborting the batch.
                Err(_) => results.extend(
                    chunk
                        .iter()
                        .map(|_| ConvertResult::error(CONVERSION_FAILED, "batch worker panicked")),
                ),
            }
        }
        results
    })
}
