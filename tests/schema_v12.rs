//! Schema v1.2 evaluator completeness (#390 stage 5): unit tests over
//! synthetic model-bindings tables exercising every table feature the
//! Ruby `BindingInflater` interprets — the `children` feed, `then:`
//! hook composition, defaults merged under flatten/promote results,
//! model stamping on via results, group filtering, optional-key
//! expansion and the promote spec shorthand. Rule shapes mirror the
//! real tables (captures reference the node's own keys).

use ceradoc::bindings::{compile, Inflater};
use ceradoc::{inflate_with_groups, ModelBindings};
use serde_json::{json, Value};

fn table(rules: serde_json::Value) -> ModelBindings {
    let artifact = json!({
        "model_bindings": {
            "version": "1.2",
            "hooks": {},
            "rules": rules
        }
    });
    ModelBindings::from_artifact(&artifact).expect("table loads")
}

fn inflate_with(table: &ModelBindings, raw: &Value) -> Value {
    Inflater::new(table)
        .expect("compiles")
        .inflate(raw)
        .expect("inflates")
}

fn terminal(value: &str) -> Value {
    json!({"value": value, "line": 1, "column": 1, "offset": 0, "length": value.len()})
}

#[test]
fn children_feed_assigns_nested_node_captures() {
    let bindings = table(json!({
        "logo": {
            "keys": ["logo"],
            "model": "Image::InlineImage",
            "children": {"src": "logo"}
        }
    }));
    let out = inflate_with(
        &bindings,
        &json!({
            "logo": terminal("a.png")
        }),
    );
    // The child capture is assigned and materialized through the shared
    // schema (defaults included), with no hook marker on the wire.
    assert_eq!(out["model"], "Image::InlineImage");
    assert_eq!(out["src"], "a.png");
    assert_eq!(out["line_break"], "");
    assert_eq!(out["colons"], ":");
    assert!(out.get("_hook").is_none());
}

#[test]
fn flatten_with_sole_capture_merges_defaults_and_carries_then() {
    let bindings = table(json!({
        "header": {
            "keys": ["header"],
            "model": "Header",
            "children": {"header": "header"},
            "via": {"verb": "flatten", "then": "header_id"}
        }
    }));
    let out = inflate_with(
        &bindings,
        &json!({
            "header": {"title": terminal("T"), "author": "", "revision": ""}
        }),
    );
    // The native `header_id` then-hook coerces the title into a Title
    // model and the Header is materialized through the shared schema.
    assert_eq!(out["model"], "Header");
    assert_eq!(out["title"]["model"], "Title");
    assert_eq!(out["title"]["content"]["model"], "TextElement");
    assert_eq!(out["title"]["content"]["content"], json!(["T"]));
    assert_eq!(out["title"]["level_int"], 0);
    assert!(out.get("_then").is_none());
}

#[test]
fn flatten_with_explicit_key_merges_defaults_under_the_result() {
    let bindings = table(json!({
        "block": {
            "keys": ["block"],
            "model": "Block::SourceCode",
            "children": {"block": "block"},
            "defaults": {"delimiter_char": "x", "delimiter_len": 7},
            "via": {"verb": "flatten", "key": "block"}
        }
    }));
    let out = inflate_with(
        &bindings,
        &json!({
            "block": {"title": "T", "delimiter_char": "-", "delimiter_len": 4}
        }),
    );
    // The verb result wins over the merged-in defaults.
    assert_eq!(out["model"], "Block::SourceCode");
    assert_eq!(out["title"], "T");
    assert_eq!(out["delimiter_char"], "-");
    assert_eq!(out["delimiter_len"], 4);
}

#[test]
fn promote_result_carries_defaults_and_the_model_stamp() {
    let bindings = table(json!({
        "link": {
            "keys": ["link"],
            "model": "Inline::Link",
            "children": {"link": "link"},
            "defaults": {"right_constrain": true},
            "via": {"verb": "promote", "source": "link",
                    "attrs": {"path": {"as": "string"}}}
        }
    }));
    let out = inflate_with(
        &bindings,
        &json!({
            "link": {"path": terminal("a.png")}
        }),
    );
    assert_eq!(out["model"], "Inline::Link");
    assert_eq!(out["path"], "a.png");
    assert_eq!(out["right_constrain"], true);
}

#[test]
fn unknown_hook_names_are_rejected_at_inflate_time() {
    let bindings = table(json!({
        "unparsed": {
            "keys": ["unparsed"],
            "captures": {"text": "unparsed"},
            "via": {"verb": "string", "capture": "text", "then": "scrub"}
        }
    }));
    let inflater = Inflater::new(&bindings).expect("compiles");
    let err = inflater
        .inflate(&json!({"unparsed": terminal("raw")}))
        .expect_err("unknown hook is rejected");
    assert!(err.contains("scrub"), "{err}");
}

#[test]
fn group_filter_excludes_tagged_rules_and_keeps_untagged() {
    let artifact = json!({
        "model_bindings": {
            "version": "1.2",
            "hooks": {},
            "rules": {
                "tagged": {"keys": ["tagged"], "model": "Tagged", "group": "block"},
                "untagged": {"keys": ["untagged"], "model": "Untagged"}
            }
        }
    });
    let groups = vec!["inline".to_string()];
    let filtered =
        ModelBindings::from_artifact_with_groups(&artifact, Some(&groups)).expect("table loads");
    let names: Vec<&str> = filtered.rules.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["untagged"]);

    let kept = ModelBindings::from_artifact_with_groups(&artifact, Some(&["block".to_string()]))
        .expect("table loads");
    assert_eq!(kept.rules.len(), 2);

    let unfiltered = ModelBindings::from_artifact(&artifact).expect("table loads");
    assert_eq!(unfiltered.rules.len(), 2);
}

#[test]
fn optional_expansion_keeps_only_present_captures() {
    let bindings = table(json!({
        "heading": {
            "keys": ["heading", "text", "ial"],
            "model": "Title",
            "captures": {"text": "text"},
            "raw": {"ial": "ial"},
            "optional": ["text", "ial"]
        }
    }));
    let compiled = compile(&bindings).expect("compiles");
    assert_eq!(compiled.len(), 4, "one binding per present/absent set");
    let bare = compiled
        .iter()
        .find(|b| b.keys == vec!["heading"])
        .expect("bare set");
    assert!(bare.captures.is_empty() && bare.raw.is_empty());

    let out = inflate_with(&bindings, &json!({"heading": {"heading": terminal("##")}}));
    assert_eq!(out["model"], "Title");
    assert_eq!(out["line_break"], "\n");
    assert!(out.get("_hook").is_none());
}

#[test]
fn inflate_with_groups_runs_the_filtered_table_end_to_end() {
    let artifact = json!({
        "model_bindings": {
            "version": "1.2",
            "hooks": {},
            "rules": {
                "tagged": {"keys": ["tagged"], "model": "Tagged", "group": "block"},
                "keep": {"keys": ["keep"], "model": "Keep"}
            }
        }
    });
    let text = serde_json::to_string(&artifact).expect("serializes");
    let out = inflate_with_groups(&text, &json!({"keep": {}}), &["inline".to_string()])
        .expect("inflates");
    assert_eq!(out["model"], "Keep");
}

#[test]
fn promote_shorthand_and_default_key_specs_agree() {
    let bindings = table(json!({
        "span": {
            "keys": ["span"],
            "model": "Inline::Span",
            "children": {"body": "span"},
            "via": {"verb": "promote", "source": "body",
                    "attrs": {"text": "text", "attributes": {"as": "string"}}}
        }
    }));
    let out = inflate_with(
        &bindings,
        &json!({
            "span": {"text": "body", "attributes": ".note"}
        }),
    );
    assert_eq!(out["text"], "body");
    assert_eq!(out["attributes"], ".note");
}

#[test]
fn joined_converter_splices_terminal_arrays() {
    let bindings = table(json!({
        "attribute": {
            "keys": ["key", "value"],
            "model": "Attribute",
            "captures": {"key": "key", "value": "value"},
            "via": {"verb": "promote", "attrs": {"key": {"as": "string"}, "value": {"as": "joined"}}}
        }
    }));
    let out = inflate_with(
        &bindings,
        &json!({
            "key": terminal("name"),
            "value": [terminal("a"), terminal("b")]
        }),
    );
    assert_eq!(out["model"], "Attribute");
    assert_eq!(out["key"], "name");
    assert_eq!(out["value"], "ab");
}

#[test]
fn wrap_mirrors_the_field_truthiness_with_its_default() {
    let bindings = table(json!({
        "cross_reference": {
            "keys": ["xref"],
            "model": "Inline::CrossReference",
            "children": {"xref": "xref"},
            "via": {"verb": "promote", "source": "xref",
                    "attrs": {"args": {"key": "text", "as": "string", "wrap": true, "default": []}}}
        }
    }));
    let with_text = inflate_with(&bindings, &json!({"xref": {"text": terminal("Label")}}));
    assert_eq!(with_text["args"], json!(["Label"]));

    let without = inflate_with(&bindings, &json!({"xref": {}}));
    assert_eq!(without["args"], json!([]));
}

#[test]
fn unbound_nodes_pass_through_untouched() {
    let bindings = table(json!({
        "bound": {"keys": ["bound"], "model": "Bound"}
    }));
    let out = inflate_with(&bindings, &json!({"other": {"free": "form"}}));
    assert_eq!(out, json!({"other": {"free": "form"}}));
}

#[test]
fn unknown_verbs_are_rejected_at_compile_time() {
    let bindings = table(json!({
        "bad": {"keys": ["bad"], "via": {"verb": "explode"}}
    }));
    assert!(Inflater::new(&bindings).is_err(), "unknown verb rejected");
}
