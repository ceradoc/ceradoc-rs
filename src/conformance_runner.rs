//! Command-line cross-runtime conformance runner over the sealed parity
//! vector corpus (#670).
//!
//! Replays every vector whose (format, layer) has a native lane
//! (`native_reach` in the corpus manifest) through this crate's public
//! parse/serialize entry points (the binary ODT/DOCX hub lanes read the
//! vector input as package bytes):
//!
//! - `model`       the materialized model equals the sealed `.json`
//!                 (a failure names the vector id and the diverging node path);
//! - `canonical`   the canonical serialization (sorted-key compact JSON)
//!                 equals the sealed canonical output;
//! - `integrity`   the input and sealed files match the manifest checksums.
//!
//! Reach is decided per layer, so a format whose parse lane is native but
//! whose hub lane is not runs its format-model vectors and has its hub
//! vectors reported as "not covered", never as a pass. The coverage
//! statement is generated from the manifest.
//!
//! The same runner is exposed by the Python and TypeScript bindings; both
//! call the shared manifest/diff helpers in [`crate::conformance].
//!
//! Usage:
//!
//! ```console
//! cargo run -p conformance -- --vectors roundtrip/vectors
//! cargo run -p conformance -- --ref main --report conformance-report.json
//! ```

use crate::conformance::{canonical_json, first_difference, parse_manifest, LayerReach, VectorEntry};
use crate::Engine;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

/// The runtime name reported by the Rust lane.
pub const RUNTIME: &str = "ceradoc-rs";

/// One vector's failure messages (empty = conforms).
#[derive(Debug, Clone, Serialize)]
pub struct Failure {
    pub vector: String,
    pub messages: Vec<String>,
}

/// Per-(format, layer) outcome, generated from the manifest and the run.
/// A lane that is not covered carries zero passed and zero failed: its
/// vectors are counted as uncovered, never as a pass.
#[derive(Debug, Clone, Serialize)]
pub struct LaneResult {
    pub format: String,
    pub layer: String,
    pub covered: bool,
    pub vectors: usize,
    pub passed: usize,
    pub failed: usize,
}

impl LaneResult {
    /// `format/layer`, the id the report names a lane by.
    pub fn key(&self) -> String {
        format!("{}/{}", self.format, self.layer)
    }
}

/// The machine-readable conformance report (the nightly drift artifact).
#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub runtime: String,
    pub vectors: String,
    pub schema: u64,
    /// Native reach per format, as the manifest states it.
    pub native_reach: BTreeMap<String, LayerReach>,
    /// The derived per-format view (`native_lane_formats`).
    pub native_lane_formats: Vec<String>,
    /// The reach statement, one line per (format, layer).
    pub coverage: Vec<String>,
    pub lanes: Vec<LaneResult>,
    pub entries: usize,
    pub covered: usize,
    pub uncovered: usize,
    pub passed: usize,
    pub failed: usize,
    pub failures: Vec<Failure>,
    pub result: String,
}

fn usage() -> String {
    "usage: conformance [--vectors <dir>] [--ref <ceradoc-ruby-ref>] [--report <json>]\n\
     \n\
     Replays the sealed parity vector corpus through the ceradoc-rs engine.\n\
     --vectors <dir>  directory holding manifest.yml (default: roundtrip/vectors)\n\
     --ref <ref>      fetch ceradoc-ruby's roundtrip/vectors at <ref> (commit, tag or branch)\n\
     --report <path>  write the JSON report (drift artifact) to <path>\n\
     \n\
     Coverage is decided per (format, layer) from the manifest's native_reach;\n\
     a lane without a native lane is reported as not covered, never as a pass."
        .to_string()
}

/// Runs the CLI with the given arguments (program name already stripped).
pub fn run_cli(args: impl Iterator<Item = String>) -> ExitCode {
    let mut vectors: Option<PathBuf> = None;
    let mut reference: Option<String> = None;
    let mut report: Option<PathBuf> = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--vectors" => match args.next() {
                Some(dir) => vectors = Some(PathBuf::from(dir)),
                None => return usage_error("--vectors needs a directory"),
            },
            "--ref" => match args.next() {
                Some(value) => reference = Some(value),
                None => return usage_error("--ref needs a commit, tag or branch"),
            },
            "--report" => match args.next() {
                Some(path) => report = Some(PathBuf::from(path)),
                None => return usage_error("--report needs a path"),
            },
            "-h" | "--help" => {
                println!("{}", usage());
                return ExitCode::SUCCESS;
            }
            other => return usage_error(&format!("unknown argument `{other}`")),
        }
    }
    if vectors.is_some() && reference.is_some() {
        return usage_error("--vectors and --ref are mutually exclusive");
    }

    let fetched = match &reference {
        Some(value) => match fetch_corpus(value) {
            Ok(corpus) => Some(corpus),
            Err(message) => return error_exit(&message),
        },
        None => None,
    };
    let dir = fetched
        .as_ref()
        .map(|corpus| corpus.vectors.clone())
        .unwrap_or_else(|| vectors.unwrap_or_else(|| PathBuf::from("roundtrip/vectors")));

    let report_data = match evaluate(RUNTIME, &dir) {
        Ok(data) => data,
        Err(message) => return error_exit(&message),
    };
    print_report(&report_data);
    if let Some(path) = report {
        let json = match serde_json::to_string_pretty(&report_data) {
            Ok(json) => json,
            Err(error) => return error_exit(&format!("cannot serialize report: {error}")),
        };
        if let Err(error) = fs::write(&path, format!("{json}\n")) {
            return error_exit(&format!("cannot write report {}: {error}", path.display()));
        }
    }
    if report_data.result == "pass" {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn usage_error(message: &str) -> ExitCode {
    eprintln!("conformance: {message}");
    eprintln!("{}", usage());
    ExitCode::from(2)
}

fn error_exit(message: &str) -> ExitCode {
    eprintln!("conformance: {message}");
    ExitCode::from(2)
}

/// The `main` of the `conformance` package and the `conformance` example.
pub fn main() -> ExitCode {
    run_cli(std::env::args().skip(1))
}

/// Replay every vector under `dir` (`manifest.yml` + sealed vectors) and
/// return the report. Vectors of a lane the manifest does not cover are
/// counted as uncovered, never passed.
pub fn evaluate(runtime: &str, dir: &Path) -> Result<RunReport, String> {
    let manifest_path = dir.join("manifest.yml");
    let manifest_text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("cannot read {}: {e}", manifest_path.display()))?;
    let manifest = parse_manifest(&manifest_text)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    if manifest.native_vectors() == 0 {
        return Err(format!(
            "manifest lists no vectors for a native lane ({})",
            manifest
                .coverage
                .iter()
                .filter(|line| line.contains(": covered"))
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut engines = Engines::default();

    let mut per_lane: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
    let mut failures: Vec<Failure> = Vec::new();
    let mut checked = 0usize;
    let mut passed = 0usize;
    let mut failed = 0usize;

    for entry in &manifest.entries {
        let mut messages: Vec<String> = Vec::new();
        // The input is read as raw bytes: ODT and DOCX vectors are ZIP
        // packages, not UTF-8 text.
        let input = fs::read(dir.join(&entry.input)).map_err(|e| e.to_string());
        let sealed_json = read_text(dir, &entry.sealed.json);
        let sealed_yaml = fs::read(dir.join(&entry.sealed.yaml));
        match &input {
            Ok(bytes) => check_checksum(
                &mut messages,
                "input",
                &entry.input,
                bytes,
                &entry.sha256.input,
            ),
            Err(error) => messages.push(format!(
                "integrity: cannot read input `{}`: {error}",
                entry.input
            )),
        }
        match &sealed_json {
            Ok(text) => check_checksum(
                &mut messages,
                "sealed json",
                &entry.sealed.json,
                text.as_bytes(),
                &entry.sha256.json,
            ),
            Err(error) => messages.push(format!(
                "integrity: cannot read sealed json `{}`: {error}",
                entry.sealed.json
            )),
        }
        match &sealed_yaml {
            Ok(bytes) => check_checksum(
                &mut messages,
                "sealed yaml",
                &entry.sealed.yaml,
                bytes,
                &entry.sha256.yaml,
            ),
            Err(error) => messages.push(format!(
                "integrity: cannot read sealed yaml `{}`: {error}",
                entry.sealed.yaml
            )),
        }

        // Coverage is decided per (format, layer), from the manifest.
        if manifest.covers(&entry.format, &entry.layer) {
            checked += 1;
            if let (Ok(input), Ok(sealed_text)) = (&input, &sealed_json) {
                check_model(&mut engines, entry, input, sealed_text, &mut messages);
            }
            let counts = per_lane
                .entry((entry.format.clone(), entry.layer.clone()))
                .or_insert((0, 0));
            if messages.is_empty() {
                passed += 1;
                counts.0 += 1;
            } else {
                failed += 1;
                counts.1 += 1;
            }
        }
        if !messages.is_empty() {
            failures.push(Failure {
                vector: entry.id.clone(),
                messages,
            });
        }
    }

    let lanes: Vec<LaneResult> = manifest
        .lanes
        .iter()
        .map(|coverage| {
            let (lane_passed, lane_failed) = if coverage.covered {
                per_lane
                    .get(&(coverage.format.clone(), coverage.layer.clone()))
                    .copied()
                    .unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            LaneResult {
                format: coverage.format.clone(),
                layer: coverage.layer.clone(),
                covered: coverage.covered,
                vectors: coverage.vectors,
                passed: lane_passed,
                failed: lane_failed,
            }
        })
        .collect();

    let result = if failures.is_empty() { "pass" } else { "fail" };
    let uncovered = manifest.uncovered_vectors();
    Ok(RunReport {
        runtime: runtime.to_string(),
        vectors: dir.display().to_string(),
        schema: manifest.schema,
        native_reach: manifest.native_reach,
        native_lane_formats: manifest.native_lane_formats,
        coverage: manifest.coverage,
        lanes,
        entries: manifest.entries.len(),
        covered: checked,
        uncovered,
        passed,
        failed,
        failures,
        result: result.to_string(),
    })
}

/// An engine per bundled artifact, built on first use: compiling an
/// artifact is not free, and a corpus may not touch every format.
#[derive(Default)]
struct Engines {
    engines: BTreeMap<String, Engine>,
}

impl Engines {
    fn for_format(&mut self, format: &str) -> Result<&Engine, String> {
        if !self.engines.contains_key(format) {
            let artifact = match format {
                // Markdown never reaches here: parse_model runs the crate's
                // dedicated parser for it on both layers.
                "asciidoc" => crate::ADOC_ARTIFACT,
                "latex" => crate::LATEX_ARTIFACT,
                "selagraph" => crate::SELAGRAPH_ARTIFACT,
                "rst" => crate::RST_ARTIFACT,
                "cham" => crate::CHAM_ARTIFACT,
                other => return Err(format!("no bundled artifact for format `{other}`")),
            };
            let engine = Engine::new(artifact)
                .map_err(|e| format!("cannot build the {format} engine: {e}"))?;
            self.engines.insert(format.to_string(), engine);
        }
        Ok(&self.engines[format])
    }
}

/// Compare the runtime's materialized model with the sealed vector: deep
/// model parity (first diverging node path) and canonical bytes.
fn check_model(
    engines: &mut Engines,
    entry: &VectorEntry,
    input: &[u8],
    sealed_text: &str,
    messages: &mut Vec<String>,
) {
    let model = match parse_model(engines, entry, input) {
        Ok(model) => model,
        Err(error) => {
            messages.push(format!("parse failed: {error}"));
            return;
        }
    };
    let sealed_value: Result<Value, _> = serde_json::from_str(sealed_text);
    match &sealed_value {
        Ok(sealed) => {
            if let Some(divergence) = first_difference(sealed, &model) {
                messages.push(format!(
                    "model diverges at {}: runtime={} sealed={}",
                    divergence.path, divergence.runtime, divergence.sealed
                ));
            }
        }
        Err(error) => messages.push(format!("sealed json does not parse: {error}")),
    }
    let actual_text = match serde_json::to_string(&model) {
        Ok(text) => text,
        Err(error) => {
            messages.push(format!("serialization failed: {error}"));
            return;
        }
    };
    match (canonical_json(&actual_text), canonical_json(sealed_text)) {
        (Ok(actual), Ok(sealed)) => {
            if actual != sealed {
                let offset = first_byte_difference(&actual, &sealed);
                messages.push(format!(
                    "canonical serialization differs from the sealed output at byte {offset} \
                     (runtime {} bytes, sealed {} bytes)",
                    actual.len(),
                    sealed.len()
                ));
            }
        }
        (Err(error), _) => messages.push(format!("cannot canonicalize runtime model: {error}")),
        (_, Err(error)) => messages.push(format!("sealed json does not parse: {error}")),
    }
}

/// The hub (CoreModel) parse for one source format: every lane the manifest
/// may declare native has an arm here, so declaring a lane is what turns its
/// vectors into a cross-runtime check.
fn parse_hub(engines: &mut Engines, format: &str, input: &str) -> Result<Value, String> {
    // Markdown runs the crate's dedicated parser; no artifact engine is
    // built for it.
    if format == "markdown" {
        let model = crate::parse_markdown(input)?;
        return crate::md_transform::md_to_core(&model);
    }
    // HTML goes through moxml-rs + leptris-rs; no artifact engine either.
    #[cfg(not(target_os = "windows"))]
    if format == "html" {
        return crate::html::html_to_core(input);
    }
    let engine = engines.for_format(format)?;
    match format {
        "asciidoc" => engine.parse_to_core(input),
        "latex" => engine.parse_latex_to_core(input),
        "selagraph" => engine.parse_selagraph_to_core(input),
        "rst" => engine.parse_rst_to_core(input),
        "cham" => engine.parse_cham_to_core(input),
        other => Err(format!("no native lane parse for hub/{other}")),
    }
}

/// The lane's parse for one (layer, format): every lane the manifest may
/// declare native has an arm here, so declaring a lane is what turns its
/// vectors into a cross-runtime check.
fn parse_model(
    engines: &mut Engines,
    entry: &VectorEntry,
    input: &[u8],
) -> Result<Value, String> {
    match entry.layer.as_str() {
        // The Mirror layer is serializer-side: the source format parses to
        // the CoreModel hub, which the engine projects to Mirror JSON.
        "mirror" => {
            let core = parse_hub_bytes(engines, &entry.format, input)?;
            crate::mirror::core_to_mirror(&core)
        }
        "hub" => parse_hub_bytes(engines, &entry.format, input),
        // The format-model lane: the artifact's bindings table inflates
        // the parse tree into the format's typed model nodes (Markdown runs
        // the dedicated parser).
        "format-model" => {
            let input = text_input(input)?;
            if entry.format == "markdown" {
                return crate::parse_markdown(input);
            }
            let engine = engines.for_format(&entry.format)?;
            engine.parse("document", input)
        }
        layer => Err(format!("no native lane parse for {layer}/{}", entry.format)),
    }
}

/// The hub parse over raw vector input bytes: ODT and DOCX vectors are
/// ZIP packages, not UTF-8 text; every other lane is text.
fn parse_hub_bytes(
    engines: &mut Engines,
    format: &str,
    input: &[u8],
) -> Result<Value, String> {
    match format {
        "odt" => return crate::odt_core::odt_to_core(input),
        "docx" => return crate::docx_core::docx_to_core(input),
        _ => {}
    }
    parse_hub(engines, format, text_input(input)?)
}

fn text_input(input: &[u8]) -> Result<&str, String> {
    std::str::from_utf8(input).map_err(|e| format!("not UTF-8: {e}"))
}

fn check_checksum(
    messages: &mut Vec<String>,
    kind: &str,
    relative: &str,
    bytes: &[u8],
    expected: &str,
) {
    let actual = sha256_hex(bytes);
    if actual != expected {
        messages.push(format!(
            "integrity: sha256 mismatch for {kind} `{relative}` (manifest {expected}, actual {actual})"
        ));
    }
}

fn read_text(dir: &Path, relative: &str) -> Result<String, String> {
    let bytes = fs::read(dir.join(relative)).map_err(|e| e.to_string())?;
    String::from_utf8(bytes).map_err(|e| format!("not UTF-8: {e}"))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn first_byte_difference(actual: &str, sealed: &str) -> usize {
    let (left, right) = (actual.as_bytes(), sealed.as_bytes());
    let common = left.len().min(right.len());
    for index in 0..common {
        if left[index] != right[index] {
            return index;
        }
    }
    common
}

/// Print the human-readable report: the reach as the manifest states it,
/// the per-lane coverage statement, then each lane's outcome. A lane that
/// is not covered is printed as such, never as a pass.
pub fn print_report(report: &RunReport) {
    println!(
        "conformance: runtime={} vectors={} schema={} entries={}",
        report.runtime, report.vectors, report.schema, report.entries
    );
    println!("native_reach ({}):", report.native_lane_formats.join(", "));
    for (format, reach) in &report.native_reach {
        let mirror = match reach.mirror {
            Some(flag) => format!(" mirror={}", yes_no(flag)),
            None => String::new(),
        };
        println!(
            "  {format}: parse={} hub={}{mirror}",
            yes_no(reach.parse),
            yes_no(reach.hub)
        );
    }
    println!("coverage:");
    for line in &report.coverage {
        println!("  {line}");
    }
    for failure in &report.failures {
        for message in &failure.messages {
            println!("FAIL {}: {message}", failure.vector);
        }
    }
    for lane in &report.lanes {
        if lane.covered {
            println!(
                "lane {}: {} passed, {} failed",
                lane.key(),
                lane.passed,
                lane.failed
            );
        } else {
            println!(
                "lane {}: not covered ({} vectors)",
                lane.key(),
                lane.vectors
            );
        }
    }
    let uncovered = format!("{} not covered: no native lane", report.uncovered);
    if report.result == "pass" {
        println!(
            "result: PASS — {}/{} native-lane vectors conform ({uncovered})",
            report.passed, report.covered
        );
    } else if report.failed == 0 {
        println!(
            "result: FAIL — {} vector(s) failed integrity checks ({uncovered})",
            report.failures.len(),
        );
    } else {
        println!(
            "result: FAIL — {}/{} native-lane vectors failed ({uncovered})",
            report.failed, report.covered
        );
    }
}

fn yes_no(flag: bool) -> &'static str {
    if flag {
        "yes"
    } else {
        "no"
    }
}

/// A downloaded corpus: removed when dropped.
struct Fetched {
    _temp: TempDir,
    vectors: PathBuf,
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Fetch `ceradoc-ruby`'s `roundtrip/vectors` at `reference` (a commit,
/// tag or branch) from the GitHub tarball so every runtime replays the
/// identical corpus.
fn fetch_corpus(reference: &str) -> Result<Fetched, String> {
    if reference.is_empty()
        || reference.starts_with('-')
        || reference.contains("..")
        || reference.chars().any(char::is_whitespace)
    {
        return Err(format!("invalid ref `{reference}`"));
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "ceradoc-conformance-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    let temp = TempDir(root.clone());
    let archive = root.join("corpus.tar.gz");
    let url = format!("https://codeload.github.com/ceradoc/ceradoc-ruby/tar.gz/{reference}");
    let status = Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&archive)
        .arg(&url)
        .status()
        .map_err(|e| format!("cannot run curl: {e}"))?;
    if !status.success() {
        return Err(format!(
            "cannot download corpus at {reference} from {url}: curl exited {status}"
        ));
    }
    let top = format!("ceradoc-ruby-{}", reference.replace('/', "-"));
    let member = format!("{top}/roundtrip/vectors");
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&root)
        .arg("--strip-components=2")
        .arg(&member)
        .status()
        .map_err(|e| format!("cannot run tar: {e}"))?;
    if !status.success() {
        return Err(format!(
            "cannot extract {member} from the corpus archive: tar exited {status}"
        ));
    }
    let vectors = root.join("vectors");
    if !vectors.join("manifest.yml").is_file() {
        return Err(format!(
            "corpus at {reference} does not contain roundtrip/vectors/manifest.yml"
        ));
    }
    Ok(Fetched {
        _temp: temp,
        vectors,
    })
}
