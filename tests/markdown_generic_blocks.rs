use serde_json::Value;

fn attr_pairs(node: &Value) -> Vec<(String, String)> {
    node["element_attributes"]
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
fn triple_colon_extension_block_parses_and_round_trips() {
    let input = "::: requirement{#req-1 identifier=/req/pdf/header}\nThe processor SHALL implement all CommonMark features.\n:::\n";
    let model = ceradoc::parse_markdown(input).expect("parse_markdown");
    let block = &model["blocks"][0];
    assert_eq!(block["model"], "ExtensionBlock");
    assert_eq!(block["name"], "requirement");
    assert_eq!(block["id"], "req-1");
    let attrs = block["attributes"].as_array().unwrap();
    assert_eq!(attrs.len(), 1);
    assert_eq!(attrs[0]["name"], "identifier");
    assert_eq!(attrs[0]["value"], "/req/pdf/header");

    let core = ceradoc::md_to_core(&model).expect("md_to_core");
    let node = &core["children"][0];
    assert_eq!(node["type"], "Block");
    assert_eq!(node["block_semantic_type"], "requirement");
    assert_eq!(node["id"], "req-1");
    assert!(attr_pairs(node).contains(&("identifier".to_string(), "/req/pdf/header".to_string())));

    let back = ceradoc::md_from_core(&core).expect("md_from_core");
    let text = ceradoc::serialize_md_model(&back).expect("serialize");
    assert_eq!(
        text,
        "::: requirement{#req-1 identifier=\"/req/pdf/header\"}\nThe processor SHALL implement all CommonMark features.\n:::"
    );
}

#[test]
fn leading_ial_applies_to_following_block() {
    let input = "{:.requirement #req-1 identifier=/req/pdf/header}\nThe statement.\n";
    let model = ceradoc::parse_markdown(input).expect("parse_markdown");
    assert_eq!(model["blocks"][0]["model"], "AttributeList");

    let core = ceradoc::md_to_core(&model).expect("md_to_core");
    let node = &core["children"][0];
    assert_eq!(node["type"], "ParagraphBlock");
    assert_eq!(node["id"], "req-1");
    let attrs = attr_pairs(node);
    assert!(attrs.contains(&("id".to_string(), "req-1".to_string())));
    assert!(attrs.contains(&("class".to_string(), "requirement".to_string())));
    assert!(attrs.contains(&("identifier".to_string(), "/req/pdf/header".to_string())));
}

#[test]
fn mn_attribute_list_without_kramdown_colon_is_recognized() {
    let input = "{.requirement #req-1 identifier=/req/pdf/header}\nThe statement.\n";
    let model = ceradoc::parse_markdown(input).expect("parse_markdown");
    assert_eq!(model["blocks"][0]["model"], "AttributeList");
    assert_eq!(model["blocks"][0]["id"], "req-1");
    assert_eq!(model["blocks"][0]["classes"][0], "requirement");
}

#[test]
fn example_extension_block_round_trips_and_keeps_its_profile() {
    let input = "::: example\nAn example.\n:::\n";
    let model = ceradoc::parse_markdown(input).expect("parse_markdown");
    let core = ceradoc::md_to_core(&model).expect("md_to_core");
    let node = &core["children"][0];
    assert_eq!(node["type"], "Block");
    assert_eq!(node["block_semantic_type"], "example");
    assert_eq!(node["document_profile"], "example");

    let back = ceradoc::md_from_core(&core).expect("md_from_core");
    let text = ceradoc::serialize_md_model(&back).expect("serialize");
    assert_eq!(text, "::: example\nAn example.\n:::");

    let reparsed = ceradoc::parse_markdown(&text).expect("reparse");
    let core2 = ceradoc::md_to_core(&reparsed).expect("md_to_core");
    assert_eq!(core2["children"][0]["type"], "Block");
    assert_eq!(core2["children"][0]["block_semantic_type"], "example");
    assert_eq!(core2["children"][0]["document_profile"], "example");
}
