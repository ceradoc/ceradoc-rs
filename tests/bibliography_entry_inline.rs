//! Bibliography entries keep their inline markup through the AsciiDoc
//! lanes (#750): the format model carries the typed runs in `content`,
//! the CoreModel carries them in `children` alongside the flattened
//! `ref_text`, and the serializer writes the markup back.

use ceradoc::Engine;
use serde_json::Value;

fn source() -> &'static str {
    "[bibliography]\n== Bibliography\n\n\
     * [[[ip_309,nofetch(IP 309)]]], _Diesel and domestic heating fuels -- \
     Determination of cold filter plugging point_ and *bold* and `code`\n"
}

fn child_types(entry: &Value) -> Vec<String> {
    entry["children"]
        .as_array()
        .expect("children array")
        .iter()
        .map(|child| child["type"].as_str().unwrap_or("").to_string())
        .collect()
}

#[test]
fn format_model_keeps_the_typed_inline_runs() {
    let model = ceradoc::parse(ceradoc::ADOC_ARTIFACT, "document", source()).expect("parse");
    let entry = &model["sections"][0]["entries"][0];
    let models: Vec<&str> = entry["content"]
        .as_array()
        .expect("content array")
        .iter()
        .map(|item| item["model"].as_str().unwrap_or(""))
        .collect();

    assert_eq!(models, vec!["Inline::Italic", "TextElement", "Inline::Bold", "TextElement", "Inline::Monospace"]);
    assert_eq!(
        entry["ref_text"],
        "Diesel and domestic heating fuels -- Determination of cold filter plugging point and bold and code"
    );
}

#[test]
fn core_model_keeps_the_typed_inline_children_and_round_trips() {
    let engine = Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine");
    let core = engine.parse_to_core(source()).expect("parse_to_core");
    let entry = &core["children"][0]["entries"][0];

    assert_eq!(
        child_types(entry),
        vec!["ItalicElement", "TextContent", "BoldElement", "TextContent", "MonospaceElement"]
    );
    assert_eq!(entry["children"][0]["content"], "Diesel and domestic heating fuels -- Determination of cold filter plugging point");
    assert_eq!(
        entry["ref_text"],
        "Diesel and domestic heating fuels -- Determination of cold filter plugging point and bold and code"
    );

    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(serialized.contains("_Diesel and domestic heating fuels -- Determination of cold filter plugging point_"), "{serialized}");
    assert!(serialized.contains("and *bold* and `code`"), "{serialized}");

    let reparsed = engine.parse_to_core(&serialized).expect("reparse");
    assert_eq!(
        child_types(&reparsed["children"][0]["entries"][0]),
        vec!["ItalicElement", "TextContent", "BoldElement", "TextContent", "MonospaceElement"]
    );
    let reserialized = engine.serialize_core_to_adoc(&reparsed).expect("reserialize");
    assert_eq!(serialized, reserialized);
}
