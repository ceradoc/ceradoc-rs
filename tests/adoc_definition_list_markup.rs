//! Definition-list inline markup, anchors, inline images and attached
//! blocks through the rich CoreModel surface (ceradoc-ruby#861).

use serde_json::Value;

fn engine() -> ceradoc::Engine {
    ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads")
}

fn find_type<'a>(value: &'a Value, wanted: &str) -> Option<&'a Value> {
    match value {
        Value::Array(items) => items.iter().find_map(|item| find_type(item, wanted)),
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(wanted) {
                return Some(value);
            }
            map.values().find_map(|item| find_type(item, wanted))
        }
        _ => None,
    }
}

fn find_all_type<'a>(value: &'a Value, wanted: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Array(items) => {
            for item in items {
                find_all_type(item, wanted, out);
            }
        }
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(wanted) {
                out.push(value);
            }
            for item in map.values() {
                find_all_type(item, wanted, out);
            }
        }
        _ => {}
    }
}

fn definitions(source: &str) -> (Value, String) {
    let engine = engine();
    let core = engine
        .parse_to_core_rich(source)
        .expect("parse_to_core_rich");
    let serialized = engine
        .serialize_core_to_adoc(&core)
        .expect("serialize_core_to_adoc");
    (core, serialized)
}

#[test]
fn definition_children_keep_bold_xref_and_stem_markup() {
    let engine = engine();
    for (source, expected) in [
        ("Term:: *bold* definition", "Term:: *bold* definition"),
        ("Term:: <<ref>> definition", "Term:: <<ref>> definition"),
        ("Term:: stem:[x] definition", "Term:: stem:[x] definition"),
    ] {
        let input = format!("= T\n\n{source}\n");
        let core = engine.parse_to_core_rich(&input).expect("parse");
        let item = find_type(&core, "DefinitionItem").expect("definition item");
        let children = item["definition_children"]
            .as_array()
            .expect("definition_children");
        assert!(!children.is_empty(), "rich children: {source}");
        let output = engine.serialize_core_to_adoc(&core).expect("serialize");
        assert!(
            output.contains(expected),
            "{source}\n  expected fragment: {expected:?}\n  got: {output:?}"
        );
        assert_eq!(engine.to_adoc(&input).expect("to_adoc"), output);
        let reparsed = engine.parse_to_core_rich(&output).expect("reparse");
        assert_eq!(
            engine.serialize_core_to_adoc(&reparsed).expect("reserialize"),
            output,
            "canonical fixed point for {source}"
        );
    }
}

#[test]
fn definition_item_keeps_its_anchor() {
    let (core, serialized) = definitions("= T\n\n[[id1]]Term:: definition\n");
    let item = find_type(&core, "DefinitionItem").expect("definition item");
    assert_eq!(item["id"], "id1");
    assert!(
        serialized.contains("[[id1]]Term:: definition"),
        "anchor serialized: {serialized:?}"
    );
}

#[test]
fn definition_item_keeps_inline_image_only_definition() {
    let (core, serialized) = definitions("= T\n\nhtml:: image:a.png[200,300]\n");
    let item = find_type(&core, "DefinitionItem").expect("definition item");
    let mut images = Vec::new();
    find_all_type(item, "Image", &mut images);
    assert_eq!(images.len(), 1, "inline image child: {item}");
    assert_eq!(images[0]["src"], "a.png");
    assert!(
        serialized.contains("html:: image:a.png[200,300]"),
        "inline image serialized: {serialized:?}"
    );
}

#[test]
fn definition_item_keeps_link_target_and_label() {
    let (_core, serialized) =
        definitions("= T\n\nidentifier:: http://example.com/req[*req/core*]\n");
    assert!(
        serialized.contains("identifier:: http://example.com/req[*req/core*]"),
        "link serialized: {serialized:?}"
    );
}
