//! LML model-schema import and fill-in (ceradoc/ceradoc-rs#33): the
//! shared Ceramics fixture replayed through `lml_import` / `lml_describe`
//! / `lml_fill` / `lml_materialize` / `lml_validate` / `lml_schema_json`,
//! plus the error paths. Every value comes from lutaml-rs's own
//! `LmlRuntime`; the fixture is the same one Python and TypeScript replay.

#![cfg(feature = "lml")]

use std::fs;
use std::path::PathBuf;

use serde_json::Value;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn fixture() -> Value {
    let text =
        fs::read_to_string(repo_root().join("tests/fixtures/lml_import.json")).expect("fixture");
    serde_json::from_str(&text).expect("fixture json")
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).expect("valid json")
}

fn import_text(fixture: &Value) -> String {
    let lml = fixture["lml"].as_str().expect("lml text");
    ceradoc::lml_import(lml).expect("lml_import")
}

#[test]
fn shared_lml_fixture_replays_identically() {
    let fixture = fixture();
    let class_name = fixture["class_name"].as_str().expect("class name");
    let data = fixture["data"].to_string();

    let import_text = import_text(&fixture);
    let import = json_of(&import_text);
    assert_eq!(import, fixture["import"], "vocabulary table");
    assert_eq!(import["format"], ceradoc::VOCABULARY_FORMAT);
    assert!(
        import["checksum"]
            .as_str()
            .expect("checksum")
            .starts_with("sha256:"),
        "the vocabulary table carries a sha256 checksum: {}",
        import["checksum"]
    );
    assert_eq!(
        ceradoc::lml_import(fixture["lml"].as_str().expect("lml text")).expect("lml_import"),
        import_text,
        "the vocabulary table is byte-deterministic"
    );

    let describe = json_of(&ceradoc::lml_describe(&import_text, class_name).expect("lml_describe"));
    assert_eq!(describe, fixture["describe"], "describe");
    assert_eq!(
        describe, import["classes"][0],
        "describe is the class entry of the same resolved vocabulary table"
    );

    let fill_text = ceradoc::lml_fill(&import_text, class_name, &data).expect("lml_fill");
    assert_eq!(json_of(&fill_text), fixture["fill"], "fill");

    let materialize_json =
        ceradoc::lml_materialize(&import_text, class_name, &data, "json").expect("json");
    assert_eq!(json_of(&materialize_json), fixture["materialize"]["json"]);
    assert_eq!(materialize_json, fill_text, "materialize json == fill");

    let yaml = ceradoc::lml_materialize(&import_text, class_name, &data, "yaml").expect("yaml");
    assert_eq!(
        yaml,
        fixture["materialize"]["yaml"]
            .as_str()
            .expect("yaml fixture")
    );

    let xml = ceradoc::lml_materialize(&import_text, class_name, &data, "xml").expect("xml");
    assert_eq!(
        xml,
        fixture["materialize"]["xml"].as_str().expect("xml fixture")
    );

    for case in fixture["validate"].as_array().expect("validate cases") {
        let name = case["name"].as_str().expect("case name");
        let class = case["class_name"].as_str().unwrap_or(class_name);
        let diagnostics = ceradoc::lml_validate(&import_text, class, &case["data"].to_string())
            .unwrap_or_else(|error| panic!("validate {name}: {error}"));
        assert_eq!(
            json_of(&diagnostics),
            case["diagnostics"],
            "validate {name}"
        );
    }

    let schema = ceradoc::lml_schema_json(&import_text, "").expect("lml_schema_json");
    assert_eq!(json_of(&schema), fixture["schema"], "json schema");
    assert_eq!(
        ceradoc::lml_schema_json(&import_text, class_name).expect("named root"),
        schema,
        "the named root selects the same single root schema"
    );
}

/// The exact Ceramics example of ceradoc-ruby#635 imports, describes and
/// fills.
#[test]
fn ceradoc_ruby_635_ceramics_example_imports_and_fills() {
    const CERAMICS_635: &str = r#"models Ceramics {
  namespace CeramicsNs {
    uri "http://example.com/ceramics"
    prefix "cer"
  }

  class Ceramic {
    attribute location, String
    attribute kiln, String
  }
}

mapping xml Ceramic {
  element "ceramic"
  namespace CeramicsNs
  map_element "location" location
}
"#;

    let import = ceradoc::lml_import(CERAMICS_635).expect("import the #635 example");
    let table = json_of(&import);
    assert_eq!(table["model"], "Ceramics");
    assert_eq!(table["namespaces"][0]["uri"], "http://example.com/ceramics");
    assert_eq!(table["namespaces"][0]["prefix"], "cer");
    assert_eq!(table["classes"][0]["name"], "Ceramic");

    let describe = json_of(&ceradoc::lml_describe(&import, "Ceramic").expect("describe"));
    let attributes: Vec<&str> = describe["attributes"]
        .as_array()
        .expect("attributes")
        .iter()
        .map(|attribute| attribute["name"].as_str().expect("attribute name"))
        .collect();
    assert_eq!(attributes, ["location", "kiln"]);
    assert_eq!(describe["xml_mappings"][0]["element_name"], "ceramic");
    assert_eq!(describe["xml_mappings"][0]["rules"][0]["wire"], "location");

    let data = r#"{"location":"Kyoto","kiln":"Noborigama"}"#;
    assert_eq!(
        json_of(&ceradoc::lml_fill(&import, "Ceramic", data).expect("fill")),
        json_of(data)
    );
    let xml = ceradoc::lml_materialize(&import, "Ceramic", data, "xml").expect("xml");
    assert!(
        xml.starts_with(r#"<ceramic xmlns="http://example.com/ceramics">"#),
        "{xml}"
    );
    assert!(xml.contains("<location>Kyoto</location>"), "{xml}");
}

#[test]
fn malformed_lml_is_rejected() {
    let error = ceradoc::lml_import("this is not lml at all").expect_err("malformed LML");
    assert!(
        error.contains("parse/LML"),
        "the runtime's structured parse code is reported: {error}"
    );
}

#[test]
fn unknown_class_is_an_error_for_describe_fill_and_materialize() {
    let fixture = fixture();
    let import = import_text(&fixture);

    let error = ceradoc::lml_describe(&import, "Nope").expect_err("unknown class describe");
    assert!(error.contains("unknown class: Nope"), "{error}");

    let error = ceradoc::lml_fill(&import, "Nope", "{}").expect_err("unknown class fill");
    assert!(error.contains("unknown model class Nope"), "{error}");

    let error =
        ceradoc::lml_materialize(&import, "Nope", "{}", "xml").expect_err("unknown class xml");
    assert!(error.contains("unknown model class Nope"), "{error}");

    let diagnostics = json_of(&ceradoc::lml_validate(&import, "Nope", "{}").expect("validate"));
    assert_eq!(diagnostics[0]["code"], "unknown_class");
    assert_eq!(diagnostics[0]["path"], "Nope");
}

#[test]
fn missing_required_attribute_fails_fill() {
    let fixture = fixture();
    let import = import_text(&fixture);
    let error = ceradoc::lml_fill(&import, "Ceramic", r#"{"kiln":"Noborigama"}"#)
        .expect_err("missing required attribute");
    assert!(
        error.contains("required attribute is missing"),
        "the runtime's message names the missing attribute: {error}"
    );
}

#[test]
fn malformed_data_and_vocabulary_tables_are_call_errors() {
    let fixture = fixture();
    let import = import_text(&fixture);

    let error = ceradoc::lml_fill(&import, "Ceramic", "{").expect_err("malformed data json");
    assert!(error.contains("data json"), "{error}");
    let error = ceradoc::lml_validate(&import, "Ceramic", "{").expect_err("malformed data json");
    assert!(error.contains("data json"), "{error}");

    let error = ceradoc::lml_fill("not json", "Ceramic", "{}").expect_err("malformed table");
    assert!(error.contains("import json"), "{error}");
    let error = ceradoc::lml_fill("{}", "Ceramic", "{}").expect_err("foreign json is not a table");
    assert!(error.contains("vocabulary table"), "{error}");
}

#[test]
fn materialize_rejects_an_unknown_format() {
    let fixture = fixture();
    let import = import_text(&fixture);
    let error = ceradoc::lml_materialize(&import, "Ceramic", r#"{"location":"Kyoto"}"#, "pdf")
        .expect_err("unsupported format");
    assert!(
        error.contains("unsupported LML materialize format"),
        "{error}"
    );
}

#[test]
fn engine_handle_methods_mirror_the_module_functions() {
    let fixture = fixture();
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let lml = fixture["lml"].as_str().expect("lml text");
    let data = fixture["data"].to_string();

    let import = engine.lml_import(lml).expect("engine.lml_import");
    assert_eq!(json_of(&import), fixture["import"]);
    assert_eq!(
        engine.lml_describe(&import, "Ceramic").expect("describe"),
        ceradoc::lml_describe(&import, "Ceramic").expect("describe")
    );
    assert_eq!(
        engine
            .lml_fill(&import, "Ceramic", &data)
            .expect("engine.lml_fill"),
        ceradoc::lml_fill(&import, "Ceramic", &data).expect("lml_fill")
    );
    assert_eq!(
        engine
            .lml_materialize(&import, "Ceramic", &data, "xml")
            .expect("engine.lml_materialize"),
        ceradoc::lml_materialize(&import, "Ceramic", &data, "xml").expect("lml_materialize")
    );
    assert_eq!(
        engine
            .lml_validate(&import, "Ceramic", r#"{"kiln":"Noborigama"}"#)
            .expect("engine.lml_validate"),
        ceradoc::lml_validate(&import, "Ceramic", r#"{"kiln":"Noborigama"}"#).expect("validate")
    );
    assert_eq!(
        engine
            .lml_schema_json(&import, "")
            .expect("engine.lml_schema_json"),
        ceradoc::lml_schema_json(&import, "").expect("lml_schema_json")
    );
}
