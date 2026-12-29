//! `[stem]` block notation and block attributes (ceradoc-ruby#755):
//! the document `:stem:` attribute determines the stem notation, the
//! `[stem%unnumbered]` option shorthand keeps the style and the option,
//! and plain `++++` passthrough blocks stay PassBlock.

use serde_json::Value;

fn engine() -> ceradoc::Engine {
    ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads")
}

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

fn stem_block<'a>(core: &'a Value) -> &'a Value {
    core["children"]
        .as_array()
        .and_then(|items| items.iter().find(|c| c["type"] == "StemBlock"))
        .expect("StemBlock")
}

#[test]
fn stem_block_notation_comes_from_the_document_attribute() {
    let engine = engine();
    for (notation, expected) in [
        ("", "asciimath"),
        (":stem: asciimath\n", "asciimath"),
        (":stem: latexmath\n", "latex"),
    ] {
        let src = format!("= T\n{notation}\n[stem]\n++++\nx = 1\n++++\n");
        let core = engine.parse_to_core(&src).expect("parse_to_core");
        let stem = stem_block(&core);
        assert_eq!(stem["language"], expected, "notation {notation:?}");
    }
}

#[test]
fn stem_block_style_and_positional_notation_are_honoured() {
    let engine = engine();
    for (style, expected) in [
        ("[stem,latexmath]", "latex"),
        ("[stem,asciimath]", "asciimath"),
        ("[asciimath]", "asciimath"),
        ("[latexmath]", "latex"),
    ] {
        let src = format!("= T\n\n{style}\n++++\nx = 1\n++++\n");
        let core = engine.parse_to_core(&src).expect("parse_to_core");
        let stem = stem_block(&core);
        assert_eq!(stem["language"], expected, "style {style}");
    }
}

#[test]
fn stem_unnumbered_option_keeps_the_style_and_option() {
    let engine = engine();
    let src = "= T\n:stem: asciimath\n\n[stem%unnumbered]\n++++\ny = 2\n++++\n";
    let core = engine.parse_to_core(src).expect("parse_to_core");
    let stem = stem_block(&core);
    assert_eq!(stem["language"], "asciimath");
    assert!(stem.get("block_semantic_type").is_none());
    assert_eq!(
        attr_pairs(stem),
        vec![("option".to_string(), "unnumbered".to_string())]
    );

    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(
        serialized.contains("[asciimath%unnumbered]"),
        "the option shorthand must be re-emitted:\n{serialized}"
    );
    let reparsed = engine.parse_to_core(&serialized).expect("reparse");
    assert_eq!(stem_block(&reparsed)["language"], "asciimath");
    assert_eq!(attr_pairs(stem_block(&reparsed)), attr_pairs(stem));
}

#[test]
fn stem_unnumbered_with_the_latexmath_document_attribute_round_trips() {
    let engine = engine();
    let src = "= T\n:stem: latexmath\n\n[stem%unnumbered]\n++++\ny = 2\n++++\n";
    let core = engine.parse_to_core(src).expect("parse_to_core");
    let stem = stem_block(&core);
    assert_eq!(stem["language"], "latex");
    assert_eq!(
        attr_pairs(stem),
        vec![("option".to_string(), "unnumbered".to_string())]
    );

    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(
        serialized.contains("[stem%unnumbered,latexmath]"),
        "the option and notation must be re-emitted:\n{serialized}"
    );
    let reparsed = engine.parse_to_core(&serialized).expect("reparse");
    assert_eq!(stem_block(&reparsed)["language"], "latex");
    assert_eq!(attr_pairs(stem_block(&reparsed)), attr_pairs(stem));
}

#[test]
fn plain_passthrough_blocks_stay_pass_blocks() {
    let engine = engine();
    let core = engine.parse_to_core("= T\n\n++++\n<b>raw</b>\n++++\n").expect("parse_to_core");
    let block = core["children"]
        .as_array()
        .and_then(|items| items.iter().find(|c| c["type"] == "PassBlock"))
        .expect("PassBlock");
    assert_eq!(block["content"], "<b>raw</b>");
}
