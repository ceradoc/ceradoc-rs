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

// ceradoc-rs#62 / ceradoc-ruby#750: the paragraph's block attribute list
// stays on the CoreModel instead of being dropped.
#[test]
fn paragraph_keeps_its_style_attribute_list() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "=== attribute\n\ninherent characteristic\n\n[example]\nVisual acuity; sensitivity to others; openness.\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let para = &core["children"][0]["children"][1];

    assert_eq!(para["type"], "ParagraphBlock");
    assert_eq!(para["block_semantic_type"], "example");

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[example]\nVisual acuity; sensitivity to others; openness."),
        "the paragraph style must be re-emitted:\n{serialized}"
    );

    let reparsed = engine.parse_to_core(&serialized).expect("reparse");
    assert_eq!(
        reparsed["children"][0]["children"][1]["block_semantic_type"],
        "example"
    );
}

#[test]
fn paragraph_keeps_the_percent_unnumbered_style() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[%unnumbered]\nA paragraph.\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let para = &core["children"][0];

    assert_eq!(para["type"], "ParagraphBlock");
    assert_eq!(para["block_semantic_type"], "%unnumbered");

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[%unnumbered]\nA paragraph."),
        "the paragraph style must be re-emitted:\n{serialized}"
    );
    assert_eq!(
        engine
            .parse_to_core(&serialized)
            .expect("reparse")["children"][0]["block_semantic_type"],
        "%unnumbered"
    );
}

#[test]
fn paragraph_keeps_its_named_attributes() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[align=center]\nA centered paragraph.\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let para = &core["children"][0];

    assert_eq!(para["type"], "ParagraphBlock");
    assert_eq!(
        attr_pairs(para),
        vec![("align".to_string(), "center".to_string())]
    );

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[align=center]\nA centered paragraph."),
        "the attribute list must be re-emitted:\n{serialized}"
    );
}

#[test]
fn paragraph_keeps_the_compact_id_role_header() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[#myid.myrole]\nA role paragraph.\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let para = &core["children"][0];

    assert_eq!(para["type"], "ParagraphBlock");
    assert_eq!(para["id"], "myid.myrole");

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[[myid.myrole]]\nA role paragraph."),
        "the id must be re-emitted:\n{serialized}"
    );
    assert_eq!(
        engine.parse_to_core(&serialized).expect("reparse")["children"][0]["id"],
        "myid.myrole"
    );
}

// The attribute list of a delimited block with a recognised structural
// style is no longer dropped: `[example,align=center]` keeps `align=center`
// while the ExampleBlock type already carries the `example` style.
#[test]
fn recognized_style_block_keeps_its_extra_attributes() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[example,align=center]\n====\nAn example.\n====\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let block = &core["children"][0];

    assert_eq!(block["type"], "ExampleBlock");
    assert!(block.get("block_semantic_type").is_none());
    assert_eq!(
        attr_pairs(block),
        vec![("align".to_string(), "center".to_string())]
    );

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[align=center]\n====\nAn example.\n===="),
        "the residual attribute list must be re-emitted:\n{serialized}"
    );
}

#[test]
fn admonition_block_keeps_its_extra_attributes() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[NOTE,align=center]\n====\nA note.\n====\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let block = &core["children"][0];

    assert_eq!(block["type"], "AnnotationBlock");
    assert_eq!(block["annotation_type"], "NOTE");
    assert_eq!(
        attr_pairs(block),
        vec![("align".to_string(), "center".to_string())]
    );

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[NOTE,align=center]"),
        "the admonition attribute list must be re-emitted:\n{serialized}"
    );
}

// The quote style's second positional is its attribution (which the model
// also exposes as `language`); with extra positionals the full attribute
// list must round-trip without duplicating the language.
#[test]
fn quote_block_keeps_its_positional_attribution() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[quote, ISO, \"ISO7301,clause 1\"]\n____\nA quoted text.\n____\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let block = &core["children"][0];

    assert_eq!(block["type"], "QuoteBlock");
    assert_eq!(block["language"], "ISO");
    assert_eq!(
        attr_pairs(block),
        vec![
            ("positional".to_string(), "ISO".to_string()),
            (
                "positional".to_string(),
                "\"ISO7301,clause 1\"".to_string()
            ),
        ]
    );

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[quote,ISO,\"ISO7301,clause 1\"]"),
        "the quote attribute list must be re-emitted once:\n{serialized}"
    );

    let reparsed = engine.parse_to_core(&serialized).expect("reparse");
    assert_eq!(reparsed["children"][0]["language"], "ISO");
    assert_eq!(attr_pairs(&reparsed["children"][0]), attr_pairs(block));
}

// ceradoc-ruby#750 point 2: the reviewer annotation's reviewer/from/to/date
// attributes ride on element_attributes and survive the round trip.
#[test]
fn reviewer_annotation_keeps_its_named_attributes() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "[[c1]]\n[reviewer=Bob,from=2020-01-01,to=2020-02-01,date=2020-01-15]\n****\nReview comment.\n****\n";
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let block = &core["children"][0];

    assert_eq!(block["type"], "ReviewerBlock");
    assert_eq!(block["annotation_type"], "reviewer");
    assert_eq!(block["annotation_label"], "Bob");
    assert_eq!(
        attr_pairs(block),
        vec![
            ("reviewer".to_string(), "Bob".to_string()),
            ("from".to_string(), "2020-01-01".to_string()),
            ("to".to_string(), "2020-02-01".to_string()),
            ("date".to_string(), "2020-01-15".to_string()),
        ]
    );

    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize");
    assert!(
        serialized.contains("[reviewer=Bob,from=2020-01-01,to=2020-02-01,date=2020-01-15]"),
        "the reviewer attribute list must be re-emitted:\n{serialized}"
    );

    let reparsed = engine.parse_to_core(&serialized).expect("reparse");
    assert_eq!(
        attr_pairs(&reparsed["children"][0]),
        attr_pairs(block)
    );
}

