//! Inflated-tree parity for the LaTeX, Selagraph and reStructuredText
//! bindings lanes
//! (ceradoc/ceradoc-rs#30): parsing either sealed artifact through the
//! engine's raw tree + native hooks produces the same wire JSON as the
//! sealed format-model vectors (the Ruby `Ceradoc::Latex.parse` /
//! `Ceradoc::Selagraph.parse` lanes serialized through their generated
//! lutaml mappings).

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn engine(artifact: &str) -> ceradoc::Engine {
    ceradoc::Engine::new(artifact).expect("engine loads")
}

fn collect_json(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("vector dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            collect_json(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("json") {
            out.push(path);
        }
    }
}

fn first_difference(a: &Value, b: &Value, path: &str) -> Option<String> {
    if a == b {
        return None;
    }
    match (a, b) {
        (Value::Object(ma), Value::Object(mb)) => {
            for key in ma
                .keys()
                .chain(mb.keys().filter(|key| !ma.contains_key(*key)))
            {
                match (ma.get(key), mb.get(key)) {
                    (Some(x), Some(y)) => {
                        if let Some(diff) = first_difference(x, y, &format!("{path}.{key}")) {
                            return Some(diff);
                        }
                    }
                    (x, y) => {
                        return Some(format!(
                            "{path}.{key}: rust={} expected={}",
                            x.map(Value::to_string)
                                .unwrap_or_else(|| "<missing>".into()),
                            y.map(Value::to_string)
                                .unwrap_or_else(|| "<missing>".into())
                        ));
                    }
                }
            }
            None
        }
        (Value::Array(la), Value::Array(lb)) => {
            for i in 0..la.len().max(lb.len()) {
                match (la.get(i), lb.get(i)) {
                    (Some(x), Some(y)) => {
                        if let Some(diff) = first_difference(x, y, &format!("{path}[{i}]")) {
                            return Some(diff);
                        }
                    }
                    (x, y) => {
                        return Some(format!(
                            "{path}[{i}]: rust={} expected={}",
                            x.map(Value::to_string)
                                .unwrap_or_else(|| "<missing>".into()),
                            y.map(Value::to_string)
                                .unwrap_or_else(|| "<missing>".into())
                        ));
                    }
                }
            }
            None
        }
        _ => Some(format!("{path}: rust={a} expected={b}")),
    }
}

/// Every sealed `<format>` format-model vector, parsed through the format's
/// sealed artifact, must equal the vector's JSON. A vector named in
/// `divergences` is compared by its own test instead.
fn assert_format_parity(format: &str, artifact: &str, minimum: usize) {
    let engine = engine(artifact);
    let root = repo_root().join(format!("roundtrip/vectors/{format}/format-model"));
    let mut files = Vec::new();
    collect_json(&root, &mut files);
    files.sort();
    assert!(
        files.len() >= minimum,
        "{format}: expected {minimum} sealed vectors, found {}",
        files.len()
    );

    let mut failures = Vec::new();
    for path in files.iter().filter(|path| !divergences().contains(path)) {
        let json = fs::read_to_string(path).expect("vector json");
        let expected: Value = serde_json::from_str(&json).expect("vector parses");
        let input = fs::read_to_string(path.with_extension("input")).expect("vector input");
        let name = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        match engine.parse("document", &input) {
            Ok(actual) => {
                if let Some(diff) = first_difference(&actual, &expected, "$") {
                    failures.push(format!("{name}: {diff}"));
                }
            }
            Err(err) => failures.push(format!("{name}: parse failed: {err}")),
        }
    }
    let compared = files.len() - divergences().len();
    assert!(
        failures.is_empty(),
        "{format}: {} of {compared} vectors diverge:\n{}",
        failures.len(),
        failures
            .iter()
            .take(10)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn latex_inflated_tree_matches_every_sealed_vector() {
    assert_format_parity("latex", ceradoc::LATEX_ARTIFACT, 27);
}

#[test]
fn rst_inflated_tree_matches_every_sealed_vector() {
    assert_format_parity("rst", ceradoc::RST_ARTIFACT, 38);
}

#[test]
fn cham_inflated_tree_matches_every_sealed_vector() {
    assert_format_parity("cham", ceradoc::CHAM_ARTIFACT, 19);
}

#[test]
fn selagraph_inflated_tree_matches_every_sealed_vector() {
    assert_format_parity(
        "selagraph",
        ceradoc::SELAGRAPH_ARTIFACT,
        28,
    );
}

/// Sealed vectors the two PARG engines disagree on before any binding runs
/// (ceradoc/ceradoc-ruby#669), each difference pinned by its own test.
/// Never add an entry to make a test pass.
fn divergences() -> Vec<PathBuf> {
    vec![repo_root().join(
        "roundtrip/vectors/selagraph/format-model/ceradoc/spec/fixtures/selagraph/rice.sel.json",
    )]
}

#[test]
fn selagraph_table_comment_row_divergence_stays_pinned() {
    // The Ruby PARG engine that sealed the vectors swallows a PSV table row
    // that follows a comment line between rows; the Rust engine keeps both
    // (ceradoc/ceradoc-ruby#669). The row the Rust engine recovers is real
    // content (`| Extraneous matter: inorganic …` in rice.sel), so this side
    // is not wrong — the vector is lossy. Everything else in the 27 KB
    // document must agree, so remove that one row and compare hard.
    let path = &divergences()[0];
    let expected: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("vector json")).expect("vector");
    let input = fs::read_to_string(path.with_extension("input")).expect("vector input");
    let mut actual = engine(ceradoc::SELAGRAPH_ARTIFACT)
        .parse("document", &input)
        .expect("parses");

    let rows = actual
        .pointer_mut("/blocks/17/blocks/1/blocks/1/blocks/1/rows")
        .and_then(Value::as_array_mut)
        .expect("the annex table");
    let sealed_rows = expected
        .pointer("/blocks/17/blocks/1/blocks/1/blocks/1/rows")
        .and_then(Value::as_array)
        .expect("the sealed annex table")
        .len();
    assert_eq!(
        rows.len(),
        sealed_rows + 1,
        "the recovered row count changed — retire this divergence"
    );
    let recovered = rows.remove(3);
    assert_eq!(
        recovered.pointer("/cells/0/text").and_then(Value::as_str),
        Some(
            "Extraneous matter: inorganic footnote:[Inorganic extraneous matter includes stones, sand, dust, etc.]"
        ),
        "a different row diverged"
    );
    assert_eq!(actual, expected);
}

#[test]
fn latex_parses_a_bare_body_and_a_sealed_document_alike() {
    let engine = engine(ceradoc::LATEX_ARTIFACT);
    let sealed = engine
        .parse(
            "document",
            "\\begin{document}\n\\section{A}\n\ntext\n\\end{document}\n",
        )
        .expect("parses");
    assert_eq!(sealed["type"], "Document");
    assert_eq!(sealed["blocks"][0]["type"], "Section");
    assert_eq!(sealed["blocks"][0]["level"], 1);

    let bare = engine
        .parse("document", "\\section{A}\n\ntext\n")
        .expect("parses");
    assert_eq!(bare["blocks"], sealed["blocks"]);
}

#[test]
fn latex_leaves_frontmatter_alone() {
    // `---` is an em dash in LaTeX, not a frontmatter block.
    let engine = engine(ceradoc::LATEX_ARTIFACT);
    let value = engine.parse("document", "---\ntext\n---\n").expect("parses");
    let text = serde_json::to_string(&value).expect("serializes");
    assert!(text.contains("---"), "the dashes are content: {text}");
}

#[test]
fn selagraph_reads_the_interpretive_layer() {
    // `module` / `type` / `meta` / `fn` author a vocabulary, `rule` derives
    // content and `assert` states conformance, and `{ … }` is a real
    // expression: the hook set reads all of it, the expressions through the
    // twin of `Ceradoc::Selagraph::Expression::Parser`.
    let source = "\
mode: interpretive

module iso-standard {
  type clause extends section { requires: title, allows: [paragraph, list] }
  meta identifier { docnumber: string, edition: integer }
  fn boilerplate(only: below) -> block
}

rule toc {
  for s in sections { entry(s.title, s.id) }
}

assert count(sections) > 0
";
    let engine = engine(ceradoc::SELAGRAPH_ARTIFACT);
    let value = engine.parse("document", source).expect("parses");

    let module = &value["blocks"][1];
    assert_eq!(module["model"], "ModuleDeclaration");
    assert_eq!(module["name"], "iso-standard");
    assert_eq!(module["types"][0]["model"], "TypeDeclaration");
    assert_eq!(module["types"][0]["extends"], "section");
    assert_eq!(module["types"][0]["requires"], serde_json::json!(["title"]));
    assert_eq!(
        module["types"][0]["allows"],
        serde_json::json!(["paragraph", "list"])
    );
    assert_eq!(module["metas"][0]["fields"][0]["type"], "string");
    assert_eq!(module["functions"][0]["result"], "block");

    let rule = &value["blocks"][2];
    assert_eq!(rule["model"], "RuleDeclaration");
    assert_eq!(rule["source"], "for s in sections { entry(s.title, s.id) }");
    let for_expression = &rule["expressions"][0];
    assert_eq!(for_expression["model"], "ForExpression");
    assert_eq!(for_expression["variable"], "s");
    assert_eq!(
        for_expression["source"]["steps"][0]["name"],
        "sections"
    );
    assert_eq!(for_expression["body"][0]["name"], "entry");
    assert_eq!(
        for_expression["body"][0]["arguments"][1]["steps"][1]["name"],
        "id"
    );

    let assertion = &value["blocks"][3];
    assert_eq!(assertion["model"], "AssertStatement");
    assert_eq!(assertion["source"], "count(sections) > 0");
    assert_eq!(assertion["expression"]["operator"], ">");
    assert_eq!(assertion["expression"]["left"]["name"], "count");
    assert_eq!(
        assertion["expression"]["right"],
        serde_json::json!({"model": "LiteralExpression", "value": "0", "literal_type": "integer"})
    );
}

#[test]
fn selagraph_reads_declaration_lists_and_field_promotion() {
    // A typed block's declaration list types the fence that follows it, and
    // its leading field lines become the block's fields rather than content.
    let source = "[type: iso-standard.requirement, cols=\"<,^\"]\n~~~~\nobligation: normative\nsubject: milled rice\n\nThe mass fraction shall not exceed 15 %.\n~~~~\n";
    let engine = engine(ceradoc::SELAGRAPH_ARTIFACT);
    let value = engine.parse("document", source).expect("parses");

    let block = &value["blocks"][0];
    assert_eq!(block["model"], "DelimitedBlock");
    assert_eq!(block["delimiter"], "~~~~");
    assert_eq!(
        block["block_attributes"],
        serde_json::json!(["type: iso-standard.requirement, cols=\"<,^\""])
    );
    // `cols="<,^"` is an AsciiDoc attribute, not a `key: value` declaration.
    assert_eq!(
        block["declarations"],
        serde_json::json!([
            {"model": "Attribute", "key": "type", "value": "iso-standard.requirement"}
        ])
    );
    assert_eq!(
        block["fields"],
        serde_json::json!([
            {"model": "NamedValue", "name": "obligation", "value": "normative"},
            {"model": "NamedValue", "name": "subject", "value": "milled rice"}
        ])
    );
    assert_eq!(block["blocks"][0]["model"], "Paragraph");
    assert_eq!(
        block["blocks"][0]["inlines"][0]["text"],
        "The mass fraction shall not exceed 15 %."
    );
}
