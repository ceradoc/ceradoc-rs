use serde_json::Value;

fn attr_pairs(block: &Value) -> Vec<(String, String)> {
    block["element_attributes"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|a| {
                    (
                        a["name"].as_str().unwrap_or("").to_string(),
                        a["value"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn requirement_block_keeps_its_attribute_list() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[[req-1]]\n[requirement,model=ogc,type=\"general\"]\n====\nA conforming file shall do the thing.\n====\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let block = &core["children"][0];

    assert_eq!(block["type"], "ExampleBlock");
    assert_eq!(block["id"], "req-1");
    assert_eq!(block["block_semantic_type"], "requirement");
    assert_eq!(
        attr_pairs(block),
        vec![
            ("model".to_string(), "ogc".to_string()),
            ("type".to_string(), "general".to_string()),
        ]
    );

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[requirement,model=ogc,type=general]"),
        "block attribute list must be re-emitted:\n{serialized}"
    );
}

#[test]
fn structural_styles_are_not_repeated_as_semantic_types() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[source,ruby]\n----\nputs 1\n----\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let block = &core["children"][0];

    assert_eq!(block["type"], "SourceBlock");
    assert_eq!(block["language"], "ruby");
    assert!(block.get("block_semantic_type").is_none());
    assert!(block.get("element_attributes").is_none());
}
