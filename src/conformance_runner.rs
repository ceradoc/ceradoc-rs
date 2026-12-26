//! Command-line cross-runtime conformance runner over the sealed parity
//! vector corpus (#670).
//!
//! Replays every vector whose format has a native lane
//! (`native_lane_formats` in the corpus manifest) through this crate's
//! public parse/serialize entry points, at both model layers:
//!
//! - `model`       the materialized model equals the sealed `.json`
//!                 (a failure names the vector id and the diverging node path);
//! - `canonical`   the canonical serialization (sorted-key compact JSON)
//!                 equals the sealed canonical output;
//! - `integrity`   the input and sealed files match the manifest checksums.
//!
//! Formats without a native lane are reported as "not covered", never as
//! a pass. The coverage statement is generated from the manifest.
//!
//! The same runner is exposed by the Python and TypeScript bindings; both
//! call the shared manifest/diff helpers in [`crate::conformance`].
//!
//! Usage:
//!
//! ```console
//! cargo run -p conformance -- --vectors roundtrip/vectors
//! cargo run -p conformance -- --ref main --report conformance-report.json
//! ```

use crate::conformance::{canonical_json, first_difference, parse_manifest, VectorEntry};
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

/// Per-format outcome, generated from the manifest and the run.
#[derive(Debug, Clone, Serialize)]
pub struct FormatResult {
    pub format: String,
    pub covered: bool,
    pub vectors: usize,
    pub passed: usize,
    pub failed: usize,
}

/// The machine-readable conformance report (the nightly drift artifact).
#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub runtime: String,
    pub vectors: String,
    pub schema: u64,
    pub native_lane_formats: Vec<String>,
    pub coverage: Vec<String>,
    pub formats: Vec<FormatResult>,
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
     Formats without a native lane are reported as not covered, never as a pass."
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
/// return the report. Uncovered formats are counted, never passed.
pub fn evaluate(runtime: &str, dir: &Path) -> Result<RunReport, String> {
    let manifest_path = dir.join("manifest.yml");
    let manifest_text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("cannot read {}: {e}", manifest_path.display()))?;
    let manifest = parse_manifest(&manifest_text)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    if manifest.native_vectors() == 0 {
        return Err(format!(
            "manifest lists no vectors for native_lane_formats ({})",
            manifest.native_lane_formats.join(", ")
        ));
    }
    let engine = Engine::new(crate::ADOC_ARTIFACT)?;

    let mut per_format: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut failures: Vec<Failure> = Vec::new();
    let mut checked = 0usize;
    let mut passed = 0usize;
    let mut failed = 0usize;

    for entry in &manifest.entries {
        let mut messages: Vec<String> = Vec::new();
        let input = read_text(dir, &entry.input);
        let sealed_json = read_text(dir, &entry.sealed.json);
        let sealed_yaml = fs::read(dir.join(&entry.sealed.yaml));
        match &input {
            Ok(text) => check_checksum(
                &mut messages,
                "input",
                &entry.input,
                text.as_bytes(),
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

        if manifest.covers(&entry.format) {
            checked += 1;
            if let (Ok(input), Ok(sealed_text)) = (&input, &sealed_json) {
                check_model(&engine, entry, input, sealed_text, &mut messages);
            }
            let counts = per_format.entry(entry.format.clone()).or_insert((0, 0));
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

    let formats: Vec<FormatResult> = manifest
        .formats
        .iter()
        .map(|coverage| {
            let (format_passed, format_failed) = if coverage.covered {
                per_format.get(&coverage.format).copied().unwrap_or((0, 0))
            } else {
                (0, 0)
            };
            FormatResult {
                format: coverage.format.clone(),
                covered: coverage.covered,
                vectors: coverage.vectors,
                passed: format_passed,
                failed: format_failed,
            }
        })
        .collect();

    let result = if failures.is_empty() { "pass" } else { "fail" };
    Ok(RunReport {
        runtime: runtime.to_string(),
        vectors: dir.display().to_string(),
        schema: manifest.schema,
        native_lane_formats: manifest.native_lane_formats.clone(),
        coverage: manifest.coverage.clone(),
        formats,
        entries: manifest.entries.len(),
        covered: checked,
        uncovered: manifest.uncovered_vectors(),
        passed,
        failed,
        failures,
        result: result.to_string(),
    })
}

/// Compare the runtime's materialized model with the sealed vector: deep
/// model parity (first diverging node path) and canonical bytes.
fn check_model(
    engine: &Engine,
    entry: &VectorEntry,
    input: &str,
    sealed_text: &str,
    messages: &mut Vec<String>,
) {
    let model = match parse_model(engine, entry, input) {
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

fn parse_model(engine: &Engine, entry: &VectorEntry, input: &str) -> Result<Value, String> {
    match (entry.layer.as_str(), entry.format.as_str()) {
        ("hub", "asciidoc") => engine.parse_to_core(input),
        ("format-model", "asciidoc") => engine.parse("document", input),
        ("hub", "markdown") => engine.parse_markdown_to_core(input),
        ("format-model", "markdown") => engine.parse_markdown(input),
        (layer, format) => Err(format!("no native lane parse for {layer}/{format}")),
    }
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

/// Print the human-readable report (the coverage statement is generated
/// from the manifest's `native_lane_formats`).
pub fn print_report(report: &RunReport) {
    println!(
        "conformance: runtime={} vectors={} schema={} entries={}",
        report.runtime, report.vectors, report.schema, report.entries
    );
    println!(
        "native_lane_formats: {}",
        report.native_lane_formats.join(", ")
    );
    println!("coverage:");
    for line in &report.coverage {
        println!("  {line}");
    }
    for failure in &report.failures {
        for message in &failure.messages {
            println!("FAIL {}: {message}", failure.vector);
        }
    }
    for format in &report.formats {
        if format.covered {
            println!(
                "format {}: {} passed, {} failed",
                format.format, format.passed, format.failed
            );
        } else {
            println!(
                "format {}: not covered ({} vectors)",
                format.format, format.vectors
            );
        }
    }
    if report.result == "pass" {
        println!(
            "result: PASS — {}/{} native-lane vectors conform ({} not covered: no native lane)",
            report.passed, report.covered, report.uncovered
        );
    } else if report.failed == 0 {
        println!(
            "result: FAIL — {} vector(s) failed integrity checks ({} not covered: no native lane)",
            report.failures.len(),
            report.uncovered
        );
    } else {
        println!(
            "result: FAIL — {}/{} native-lane vectors failed ({} not covered: no native lane)",
            report.failed, report.covered, report.uncovered
        );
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
