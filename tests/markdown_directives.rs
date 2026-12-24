use serde_json::json;

#[test]
fn markdown_include_and_embed_round_trip_through_core() {
    let model = json!({
        "model": "Document",
        "attributes": [],
        "blocks": [
            {"model": "Include", "attributes": [], "target": "part.adoc", "raw_options": "lines=1..2"},
            {"model": "Embed", "attributes": [], "target": "notes.md", "raw_options": ""}
        ]
    });
    assert_eq!(model["blocks"].as_array().map(Vec::len), Some(2));
    let core = ceradoc::md_to_core(&model).expect("md_to_core");
    let children = core["children"].as_array().expect("children");
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["type"], "Include");
    assert_eq!(children[0]["target"], "part.adoc");
    assert_eq!(children[0]["raw_options"], "lines=1..2");
    assert_eq!(children[1]["type"], "Embed");
    assert_eq!(children[1]["target"], "notes.md");

    let back = ceradoc::md_from_core(&core).expect("md_from_core");
    let text = ceradoc::serialize_md_model(&back).expect("serialize");
    assert!(
        text.contains("include::part.adoc[lines=1..2]"),
        "missing include directive in {text:?}"
    );
    assert!(
        text.contains("embed::notes.md[]"),
        "missing embed directive in {text:?}"
    );
}
