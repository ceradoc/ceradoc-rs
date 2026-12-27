//! Regression coverage for ceradoc/ceradoc-ruby#705: a literal `*` in a
//! paragraph text run that would merge into an adjacent emphasis/strong
//! delimiter run is backslash-escaped.
//!
//! The rule is the Ruby Markdown serializer's
//! `Ceradoc::Markdown::Serializer::Escaping.escape_boundary_stars`, driven
//! by `Serializers::Paragraph`: a text run escapes its leading star run
//! when the previous sibling is an emphasis or a strong, and its trailing
//! star run when the next sibling is. A from_core wire carries a plain
//! text run as a bare JSON string (Ruby materializes that same string as a
//! `Ceradoc::Markdown::Text` node before serializing), so both shapes take
//! the rule.
//!
//! Every expected string below is the Ruby serializer's byte-for-byte
//! output for the same paragraph.

use serde_json::{json, Value};
use std::path::Path;

fn markdown(core: &Value) -> String {
    let model = ceradoc::md_from_core(core).expect("md_from_core");
    ceradoc::serialize_md_model(&model).expect("serialize_md_model")
}

/// A document holding one paragraph whose inline content is `children`.
/// `content` is omitted so the paragraph keeps its inline children.
fn paragraph_document(children: Value) -> Value {
    json!({
        "type": "DocumentElement",
        "title": "",
        "children": [
            {"type": "ParagraphBlock", "children": children, "callouts": []}
        ]
    })
}

fn text(content: &str) -> Value {
    json!({"type": "TextContent", "text": content})
}

fn strong(content: &str) -> Value {
    json!({"type": "BoldElement", "children": [], "content": content})
}

fn emphasis(content: &str) -> Value {
    json!({"type": "ItalicElement", "children": [], "content": content})
}

fn adoc_engine() -> ceradoc::Engine {
    let artifact = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("grammar/ceradoc-adoc.artifact.json"),
    )
    .expect("adoc artifact");
    ceradoc::Engine::new(&artifact).expect("engine loads")
}

/// Every `content` of a CoreModel node of `type`, in document order.
fn contents_of_type<'a>(value: &'a Value, type_name: &str, out: &mut Vec<&'a str>) {
    match value {
        Value::Array(items) => {
            for item in items {
                contents_of_type(item, type_name, out);
            }
        }
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(type_name) {
                if let Some(Value::String(content)) = map.get("content") {
                    out.push(content);
                }
                if let Some(Value::String(text)) = map.get("text") {
                    out.push(text);
                }
            }
            for child in map.values() {
                contents_of_type(child, type_name, out);
            }
        }
        _ => {}
    }
}

fn typed(value: &Value, type_name: &str) -> Vec<String> {
    let mut out = Vec::new();
    contents_of_type(value, type_name, &mut out);
    out.into_iter().map(str::to_string).collect()
}

#[test]
fn a_literal_star_after_a_strong_is_escaped() {
    // The #705 paragraph: TextContent("*Coridoc has been renamed ") +
    // BoldElement("Ceradoc") + TextContent("* (2026-11-25).").
    let core = paragraph_document(json!([
        text("*Coridoc has been renamed "),
        strong("Ceradoc"),
        text("* (2026-11-25).")
    ]));
    assert_eq!(
        markdown(&core),
        "*Coridoc has been renamed **Ceradoc**\\* (2026-11-25)."
    );
}

#[test]
fn a_literal_star_directly_before_a_strong_is_escaped() {
    // The symmetric case: the text run's trailing star would merge into the
    // strong's opening delimiter run.
    let core = paragraph_document(json!([
        text("renamed to *"),
        strong("Ceradoc"),
        text(" today.")
    ]));
    assert_eq!(markdown(&core), "renamed to \\***Ceradoc** today.");
}

#[test]
fn star_runs_on_both_sides_of_a_strong_are_escaped() {
    let core = paragraph_document(json!([text("*"), strong("Ceradoc"), text("*")]));
    assert_eq!(markdown(&core), "\\***Ceradoc**\\*");

    let core = paragraph_document(json!([text("**"), strong("S"), text("**")]));
    assert_eq!(markdown(&core), "\\*\\***S**\\*\\*");
}

#[test]
fn a_literal_star_around_an_emphasis_is_escaped() {
    let core = paragraph_document(json!([text("a "), emphasis("b"), text("*tail")]));
    assert_eq!(markdown(&core), "a *b*\\*tail");
}

#[test]
fn a_bare_text_run_and_a_text_model_take_the_same_rule() {
    // The from_core wire's bare string and Ruby's materialized `Text` node
    // are the same run, so neither shape may skip the rule.
    let expected = "*Coridoc has been renamed **Ceradoc**\\* (2026-11-25).";

    let bare = json!({
        "model": "Paragraph",
        "children": [
            "*Coridoc has been renamed ",
            {"model": "Strong", "text": "Ceradoc"},
            "* (2026-11-25)."
        ]
    });
    assert_eq!(
        ceradoc::serialize_md_model(&bare).expect("serialize"),
        expected
    );

    let typed = json!({
        "model": "Paragraph",
        "children": [
            {"model": "Text", "content": "*Coridoc has been renamed "},
            {"model": "Strong", "text": "Ceradoc"},
            {"model": "Text", "content": "* (2026-11-25)."}
        ]
    });
    assert_eq!(
        ceradoc::serialize_md_model(&typed).expect("serialize"),
        expected
    );
}

#[test]
fn underscores_are_left_alone_like_ruby() {
    // `escape_boundary_stars` only knows stars, so the Ruby serializer
    // leaves an underscore at an emphasis boundary untouched.
    let core = paragraph_document(json!([
        text("_Coridoc has been renamed "),
        strong("Ceradoc"),
        text("_ (2026-11-25).")
    ]));
    assert_eq!(
        markdown(&core),
        "_Coridoc has been renamed **Ceradoc**_ (2026-11-25)."
    );

    let core = paragraph_document(json!([
        text("renamed to _"),
        strong("Ceradoc"),
        text(" today.")
    ]));
    assert_eq!(markdown(&core), "renamed to _**Ceradoc** today.");
}

#[test]
fn a_star_that_is_not_at_an_emphasis_boundary_stays_unescaped() {
    // An interior star, a star in a paragraph with no emphasis sibling, and
    // a star next to a non-emphasis inline.
    let core = paragraph_document(json!([text("a *b c"), strong("Ceradoc")]));
    assert_eq!(markdown(&core), "a *b c**Ceradoc**");

    let core = paragraph_document(json!([text("5 * 3")]));
    assert_eq!(markdown(&core), "5 * 3");

    let code = json!({"type": "MonospaceElement", "children": [], "content": "x"});
    let core = paragraph_document(json!([text("5 * 3"), code]));
    assert_eq!(markdown(&core), "5 * 3`x`");
}

#[test]
fn asciidoc_bytes_out_match_the_ruby_lane() {
    let engine = adoc_engine();

    let adoc = "[IMPORTANT]\n====\n*Coridoc has been renamed **Ceradoc*** (2026-11-25).\n====\n";
    let md = engine.convert_asciidoc_to_markdown(adoc).expect("convert");
    assert_eq!(
        md,
        "> **IMPORTANT:** *Coridoc has been renamed **Ceradoc**\\* (2026-11-25)."
    );
}

#[test]
fn the_emitted_bytes_read_back_with_both_literal_stars() {
    let engine = adoc_engine();
    let core = paragraph_document(json!([
        text("*Coridoc has been renamed "),
        strong("Ceradoc"),
        text("* (2026-11-25).")
    ]));
    let md = markdown(&core);
    assert_eq!(md, "*Coridoc has been renamed **Ceradoc**\\* (2026-11-25).");

    // Read the emitted bytes back through the engine's own Markdown parser:
    // before the fix the trailing run of three closed a new emphasis around
    // the strong, and both literal stars were gone.
    let model = engine.parse_markdown(&md).expect("parse_markdown");
    let reread = ceradoc::md_to_core(&model).expect("md_to_core");

    assert!(
        typed(&reread, "ItalicElement").is_empty(),
        "the trailing stars closed an emphasis: {reread}"
    );
    assert_eq!(typed(&reread, "BoldElement"), ["Ceradoc"]);
    // Both literal stars come back as text (the parser keeps the leading one
    // as its own run), and no run was swallowed by a delimiter run.
    let texts = typed(&reread, "TextContent");
    assert_eq!(texts.join(""), "*Coridoc has been renamed * (2026-11-25).");
    assert_eq!(
        texts.iter().filter(|t| t.contains('*')).count(),
        2,
        "expected two literal stars to survive: {texts:?}"
    );
}
