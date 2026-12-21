use serde_json::Value;

#[test]
fn constrained_italic_spans_a_single_newline() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine");
    let doc = engine
        .parse(
            "document",
            "This International Standard gives the minimum specifications for rice (_Oryza\nsativa_ L.) which is subject to international trade.\n",
        )
        .expect("parse");
    let value: Value = doc;
    let text = serde_json::to_string(&value).expect("json");
    assert!(text.contains("Inline::Italic"), "{text}");
    assert!(text.contains("Oryza"), "{text}");
    assert!(text.contains("sativa"), "{text}");
}
