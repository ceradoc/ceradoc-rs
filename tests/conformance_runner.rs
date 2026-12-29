//! The conformance runner over a miniature sealed corpus: a materialized
//! model that matches the sealed `.json` passes; a doctored sealed vector
//! fails naming the vector id and the diverging node path; a lane the
//! manifest does not cover (here LaTeX's hub lane, whose parse lane IS
//! covered) is reported as not covered, never as a pass.

use ceradoc::conformance_runner::evaluate;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

struct Temp(PathBuf);

impl Temp {
    /// A private corpus directory. The serial keeps two tests started in
    /// the same clock tick (the wall clock has microsecond resolution on
    /// macOS) from sharing a directory and overwriting each other's
    /// manifest.
    fn new() -> Self {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "ceradoc-conformance-test-{}-{nonce}-{serial}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("temp dir");
        Temp(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

const VECTOR_ID: &str = "asciidoc:adversarial/block-title-attrs@format-model";
const UNCOVERED_ID: &str = "latex:edge/blank@hub";

fn write_file(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent dir");
    }
    fs::write(path, bytes).expect("write corpus file");
}

/// Write the miniature corpus; returns the sealed json path.
/// `doctor_json` replaces the sealed json bytes, while `manifest_json_sha`
/// overrides the checksum the manifest records for them (defaults to the
/// checksum of the bytes actually written).
fn write_corpus(
    root: &Path,
    doctor_json: Option<&str>,
    manifest_json_sha: Option<&str>,
) -> PathBuf {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "roundtrip/vectors/asciidoc/format-model/adversarial/block-title-attrs",
    );
    let input = fs::read(source.with_extension("input")).expect("fixture input");
    let json = fs::read(source.with_extension("json")).expect("fixture json");
    let yaml = fs::read(source.with_extension("yaml")).expect("fixture yaml");
    let json = match doctor_json {
        Some(doctored) => doctored.as_bytes().to_vec(),
        None => json,
    };
    let recorded_json_sha = manifest_json_sha
        .map(str::to_string)
        .unwrap_or_else(|| sha256_hex(&json));

    let input_rel = "asciidoc/format-model/adversarial/block-title-attrs.input";
    let json_rel = "asciidoc/format-model/adversarial/block-title-attrs.json";
    let yaml_rel = "asciidoc/format-model/adversarial/block-title-attrs.yaml";
    write_file(root, input_rel, &input);
    write_file(root, json_rel, &json);
    write_file(root, yaml_rel, &yaml);

    let uncovered_input = b"x\n";
    let uncovered_json = b"{}";
    let uncovered_yaml = b"---\n{}\n";
    write_file(root, "latex/hub/edge/blank.input", uncovered_input);
    write_file(root, "latex/hub/edge/blank.json", uncovered_json);
    write_file(root, "latex/hub/edge/blank.yaml", uncovered_yaml);

    let manifest = format!(
        "---\n\
         generated_by: conformance runner test\n\
         schema: 1\n\
         native_reach:\n\
         \x20 asciidoc:\n\
         \x20   parse: true\n\
         \x20   hub: true\n\
         \x20 latex:\n\
         \x20   parse: true\n\
         \x20   hub: false\n\
         native_lane_formats:\n\
         - asciidoc\n\
         counts:\n\
         \x20 format-model/asciidoc: 1\n\
         entry_total: 2\n\
         entries:\n\
         \x20 {VECTOR_ID}:\n\
         \x20   layer: format-model\n\
         \x20   format: asciidoc\n\
         \x20   input: {input_rel}\n\
         \x20   sealed:\n\
         \x20     json: {json_rel}\n\
         \x20     yaml: {yaml_rel}\n\
         \x20   sha256:\n\
         \x20     input: {}\n\
         \x20     json: {}\n\
         \x20     yaml: {}\n\
         \x20 {UNCOVERED_ID}:\n\
         \x20   layer: hub\n\
         \x20   format: latex\n\
         \x20   input: latex/hub/edge/blank.input\n\
         \x20   sealed:\n\
         \x20     json: latex/hub/edge/blank.json\n\
         \x20     yaml: latex/hub/edge/blank.yaml\n\
         \x20   sha256:\n\
         \x20     input: {}\n\
         \x20     json: {}\n\
         \x20     yaml: {}\n",
        sha256_hex(&input),
        recorded_json_sha,
        sha256_hex(&yaml),
        sha256_hex(uncovered_input),
        sha256_hex(uncovered_json),
        sha256_hex(uncovered_yaml),
    );
    write_file(root, "manifest.yml", manifest.as_bytes());
    root.join(json_rel)
}

#[test]
fn matching_models_pass_and_uncovered_lanes_are_reported_not_passed() {
    let temp = Temp::new();
    write_corpus(temp.path(), None, None);
    let report = evaluate("test-runtime", temp.path()).expect("evaluate");
    assert_eq!(report.result, "pass", "{report:?}");
    assert_eq!(report.covered, 1);
    assert_eq!(report.uncovered, 1);
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 0);
    assert_eq!(report.native_lane_formats, ["asciidoc"]);
    assert_eq!(
        report.coverage,
        [
            "asciidoc/format-model: covered (native lane; 1 vectors)",
            "asciidoc/hub: covered (native lane; 0 vectors)",
            "latex/format-model: covered (native lane; 0 vectors)",
            "latex/hub: not covered (no native lane; 1 vectors)",
        ]
    );
    let asciidoc = report
        .lanes
        .iter()
        .find(|l| l.key() == "asciidoc/format-model")
        .unwrap();
    assert!(asciidoc.covered);
    assert_eq!((asciidoc.passed, asciidoc.failed), (1, 0));
    // LaTeX parses natively but its hub lane is not declared native: the
    // one LaTeX vector is uncovered, and uncovered is not a pass.
    let latex_parse = report
        .lanes
        .iter()
        .find(|l| l.key() == "latex/format-model")
        .unwrap();
    assert!(latex_parse.covered);
    assert_eq!((latex_parse.vectors, latex_parse.passed), (0, 0));
    let latex_hub = report
        .lanes
        .iter()
        .find(|l| l.key() == "latex/hub")
        .unwrap();
    assert!(!latex_hub.covered);
    assert_eq!((latex_hub.vectors, latex_hub.passed, latex_hub.failed), (1, 0, 0));
    assert_eq!(report.native_reach["latex"].parse, true);
    assert_eq!(report.native_reach["latex"].hub, false);
}

#[test]
fn doctored_sealed_vector_names_the_vector_id_and_node_path() {
    let temp = Temp::new();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "roundtrip/vectors/asciidoc/format-model/adversarial/block-title-attrs.json",
    );
    let sealed = fs::read_to_string(source).expect("fixture json");
    let doctored = sealed.replace("\"Block title\"", "\"Block title (doctored)\"");
    assert_ne!(doctored, sealed);
    // The manifest still records the genuine checksum: integrity fails too.
    write_corpus(
        temp.path(),
        Some(&doctored),
        Some(&sha256_hex(sealed.as_bytes())),
    );

    let report = evaluate("test-runtime", temp.path()).expect("evaluate");
    assert_eq!(report.result, "fail");
    assert_eq!(report.failed, 1);
    let failure = report
        .failures
        .iter()
        .find(|failure| failure.vector == VECTOR_ID)
        .expect("failure names the vector id");
    assert!(
        failure.messages.iter().any(|m| m.contains("integrity: sha256 mismatch")),
        "{:?}",
        failure.messages
    );
    assert!(
        failure
            .messages
            .iter()
            .any(|m| m.contains("model diverges at $.sections[0].title")),
        "{:?}",
        failure.messages
    );
}

#[test]
fn doctored_sealed_vector_with_matching_checksum_fails_on_model_parity() {
    let temp = Temp::new();
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
        "roundtrip/vectors/asciidoc/format-model/adversarial/block-title-attrs.json",
    );
    let sealed = fs::read_to_string(source).expect("fixture json");
    let doctored = sealed.replace("\"Block title\"", "\"Block title (doctored)\"");
    // write_corpus records sha256 of the doctored bytes, so only the model
    // parity check can catch it.
    write_corpus(temp.path(), Some(&doctored), None);

    let report = evaluate("test-runtime", temp.path()).expect("evaluate");
    assert_eq!(report.result, "fail");
    let failure = report
        .failures
        .iter()
        .find(|failure| failure.vector == VECTOR_ID)
        .expect("failure names the vector id");
    assert!(
        !failure.messages.iter().any(|m| m.contains("integrity")),
        "{:?}",
        failure.messages
    );
    let divergence = failure
        .messages
        .iter()
        .find(|m| m.starts_with("model diverges at "))
        .expect("model divergence message");
    assert!(divergence.contains("$.sections[0].title"), "{divergence}");
}

const PARSE_ONLY_VECTOR: &str = "latex:edge/blank-lines-only@format-model";

/// A corpus for a parse-only format: a genuine sealed LaTeX format-model
/// vector, plus a LaTeX hub vector whose sealed json is doctored to `{}` —
/// it must never be compared, because the manifest does not cover the
/// hub lane.
fn write_parse_only_corpus(root: &Path) {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("roundtrip/vectors/latex/format-model/edge/blank-lines-only");
    let input = fs::read(source.with_extension("input")).expect("fixture input");
    let json = fs::read(source.with_extension("json")).expect("fixture json");
    let yaml = fs::read(source.with_extension("yaml")).expect("fixture yaml");
    let input_rel = "latex/format-model/edge/blank-lines-only.input";
    let json_rel = "latex/format-model/edge/blank-lines-only.json";
    let yaml_rel = "latex/format-model/edge/blank-lines-only.yaml";
    write_file(root, input_rel, &input);
    write_file(root, json_rel, &json);
    write_file(root, yaml_rel, &yaml);

    let hub_input = b"x\n";
    let hub_json = b"{}";
    let hub_yaml = b"---\n{}\n";
    write_file(root, "latex/hub/edge/blank.input", hub_input);
    write_file(root, "latex/hub/edge/blank.json", hub_json);
    write_file(root, "latex/hub/edge/blank.yaml", hub_yaml);

    let manifest = format!(
        "---\n\
         generated_by: conformance runner test\n\
         schema: 1\n\
         native_reach:\n\
         \x20 latex:\n\
         \x20   parse: true\n\
         \x20   hub: false\n\
         native_lane_formats: []\n\
         counts:\n\
         \x20 format-model/latex: 1\n\
         \x20 hub/latex: 1\n\
         entry_total: 2\n\
         entries:\n\
         \x20 {PARSE_ONLY_VECTOR}:\n\
         \x20   layer: format-model\n\
         \x20   format: latex\n\
         \x20   input: {input_rel}\n\
         \x20   sealed:\n\
         \x20     json: {json_rel}\n\
         \x20     yaml: {yaml_rel}\n\
         \x20   sha256:\n\
         \x20     input: {}\n\
         \x20     json: {}\n\
         \x20     yaml: {}\n\
         \x20 {UNCOVERED_ID}:\n\
         \x20   layer: hub\n\
         \x20   format: latex\n\
         \x20   input: latex/hub/edge/blank.input\n\
         \x20   sealed:\n\
         \x20     json: latex/hub/edge/blank.json\n\
         \x20     yaml: latex/hub/edge/blank.yaml\n\
         \x20   sha256:\n\
         \x20     input: {}\n\
         \x20     json: {}\n\
         \x20     yaml: {}\n",
        sha256_hex(&input),
        sha256_hex(&json),
        sha256_hex(&yaml),
        sha256_hex(hub_input),
        sha256_hex(hub_json),
        sha256_hex(hub_yaml),
    );
    write_file(root, "manifest.yml", manifest.as_bytes());
}

#[test]
fn a_parse_only_format_runs_its_format_model_vectors_and_reports_the_hub_not_covered() {
    let temp = Temp::new();
    write_parse_only_corpus(temp.path());
    let report = evaluate("test-runtime", temp.path()).expect("evaluate");

    // The format-model vector went through the engine's LaTeX parse lane.
    assert_eq!(report.result, "pass", "{report:?}");
    assert_eq!((report.covered, report.uncovered), (1, 1));
    assert_eq!((report.passed, report.failed), (1, 0));
    let parse_lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "latex/format-model")
        .unwrap();
    assert_eq!((parse_lane.covered, parse_lane.vectors, parse_lane.passed), (true, 1, 1));
    // The doctored hub vector was never compared: not covered, not passed.
    let hub_lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "latex/hub")
        .unwrap();
    assert_eq!(
        (hub_lane.covered, hub_lane.vectors, hub_lane.passed, hub_lane.failed),
        (false, 1, 0, 0)
    );
    assert!(report.native_lane_formats.is_empty());
}

/// A one-entry corpus for a single (format, layer) lane with the reach the
/// manifest states. The sealed bytes are checksummed but otherwise opaque.
fn write_lane_corpus(
    root: &Path,
    id: &str,
    layer: &str,
    format: &str,
    input_rel: &str,
    input: &[u8],
    sealed: &[u8],
    reach_yaml: &str,
) {
    let json_rel = format!("{}/{}/{}.json", format, layer, id.rsplit('/').next().unwrap_or("case"));
    let yaml_rel = format!("{}/{}/{}.yaml", format, layer, id.rsplit('/').next().unwrap_or("case"));
    write_file(root, input_rel, input);
    write_file(root, &json_rel, sealed);
    write_file(root, &yaml_rel, b"---\n{}\n");
    let manifest = format!(
        "---\n\
         generated_by: conformance runner test\n\
         schema: 1\n\
         native_reach:\n\
         {reach_yaml}\
         native_lane_formats: []\n\
         counts:\n\
         \x20 {layer}/{format}: 1\n\
         entry_total: 1\n\
         entries:\n\
         \x20 {id}:\n\
         \x20   layer: {layer}\n\
         \x20   format: {format}\n\
         \x20   input: {input_rel}\n\
         \x20   sealed:\n\
         \x20     json: {json_rel}\n\
         \x20     yaml: {yaml_rel}\n\
         \x20   sha256:\n\
         \x20     input: {}\n\
         \x20     json: {}\n\
         \x20     yaml: {}\n",
        sha256_hex(input),
        sha256_hex(sealed),
        sha256_hex(b"---\n{}\n"),
    );
    write_file(root, "manifest.yml", manifest.as_bytes());
}

#[test]
fn a_mirror_lane_vector_runs_the_engine_serializer_and_is_covered() {
    let temp = Temp::new();
    let text = b"Some *bold* and _italic_.\n";
    let core = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT)
        .expect("engine")
        .parse_to_core(std::str::from_utf8(text).unwrap())
        .expect("parse_to_core");
    let mirror = ceradoc::mirror::core_to_mirror(&core).expect("core_to_mirror");
    let sealed = serde_json::to_string(&mirror).expect("json").into_bytes();
    write_lane_corpus(
        temp.path(),
        "asciidoc:edge/mirror@mirror",
        "mirror",
        "asciidoc",
        "asciidoc/mirror/edge/mirror.input",
        text,
        &sealed,
        " \x20asciidoc:\n \x20  parse: false\n \x20  hub: false\n \x20  mirror: true\n",
    );
    let report = evaluate("test-runtime", temp.path()).expect("evaluate");
    assert_eq!(report.result, "pass", "{report:?}");
    assert_eq!((report.covered, report.passed, report.failed), (1, 1, 0));
    let lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "asciidoc/mirror")
        .expect("mirror lane reported");
    assert_eq!((lane.covered, lane.vectors, lane.passed), (true, 1, 1));
    assert!(
        report
            .coverage
            .contains(&"asciidoc/mirror: covered (native lane; 1 vectors)".to_string()),
        "{:?}",
        report.coverage
    );
    assert_eq!(report.native_reach["asciidoc"].mirror, Some(true));
}

#[cfg(not(target_os = "windows"))]
#[test]
fn an_html_hub_vector_runs_the_moxml_lane_and_is_covered() {
    let temp = Temp::new();
    let html = b"<h1>Title</h1><p>Hello <strong>world</strong>.</p>";
    let core = ceradoc::html::html_to_core(std::str::from_utf8(html).unwrap()).expect("html");
    let sealed = serde_json::to_string(&core).expect("json").into_bytes();
    write_lane_corpus(
        temp.path(),
        "html:edge/sample@hub",
        "hub",
        "html",
        "html/hub/edge/sample.input",
        html,
        &sealed,
        " \x20html:\n \x20  parse: false\n \x20  hub: true\n",
    );
    let report = evaluate("test-runtime", temp.path()).expect("evaluate");
    assert_eq!(report.result, "pass", "{report:?}");
    assert_eq!((report.covered, report.passed, report.failed), (1, 1, 0));
    let lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "html/hub")
        .expect("html hub lane reported");
    assert_eq!((lane.covered, lane.vectors, lane.passed), (true, 1, 1));
    let parse_lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "html/format-model")
        .expect("html format-model lane reported");
    assert!(!parse_lane.covered);
}

/// The binary container lanes: ODT and DOCX vectors carry raw ZIP bytes
/// as their input (not UTF-8 text); the runner reads the input as bytes
/// and replays the hub lanes through the package parsers.
fn write_binary_hub_corpus(root: &Path, format: &str, basename: &str, extension: &str) {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let input = fs::read(fixtures.join(format!("{basename}.{extension}"))).expect("fixture input");
    let sealed = fs::read(fixtures.join(format!("{basename}.core.json"))).expect("fixture json");
    write_lane_corpus(
        root,
        &format!("{format}:edge/{basename}@hub"),
        "hub",
        format,
        &format!("{format}/hub/{basename}.input"),
        &input,
        &sealed,
        &format!(" \x20{format}:\n \x20  parse: false\n \x20  hub: true\n"),
    );
}

#[test]
fn an_odt_hub_vector_parses_the_package_bytes() {
    let temp = Temp::new();
    write_binary_hub_corpus(temp.path(), "odt", "odt_rich", "odt");
    let report = evaluate("test-runtime", temp.path()).expect("evaluate");
    assert_eq!(report.result, "pass", "{report:?}");
    assert_eq!((report.covered, report.passed, report.failed), (1, 1, 0));
    let lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "odt/hub")
        .expect("odt hub lane reported");
    assert_eq!((lane.covered, lane.vectors, lane.passed), (true, 1, 1));
    let parse_lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "odt/format-model")
        .expect("odt format-model lane reported");
    assert!(!parse_lane.covered);
    assert!(
        report
            .coverage
            .contains(&"odt/hub: covered (native lane; 1 vectors)".to_string()),
        "{:?}",
        report.coverage
    );
}

#[test]
fn a_docx_hub_vector_parses_the_package_bytes() {
    let temp = Temp::new();
    write_binary_hub_corpus(temp.path(), "docx", "docx_complex", "docx");
    let report = evaluate("test-runtime", temp.path()).expect("evaluate");
    assert_eq!(report.result, "pass", "{report:?}");
    assert_eq!((report.covered, report.passed, report.failed), (1, 1, 0));
    let lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "docx/hub")
        .expect("docx hub lane reported");
    assert_eq!((lane.covered, lane.vectors, lane.passed), (true, 1, 1));
    let parse_lane = report
        .lanes
        .iter()
        .find(|l| l.key() == "docx/format-model")
        .expect("docx format-model lane reported");
    assert!(!parse_lane.covered);
    assert!(
        report
            .coverage
            .contains(&"docx/hub: covered (native lane; 1 vectors)".to_string()),
        "{:?}",
        report.coverage
    );
}
