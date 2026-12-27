//! Semantic diff at the CoreModel level (ceradoc-rs#50): `diff_core`
//! must reproduce Ruby's `Ceradoc::Diff` (ceradoc-ruby#711) — the same
//! changes at the same paths. The shared fixture carries the two
//! CoreModel documents Ruby parsed and the report `ceradoc diff --format
//! json` emitted; the unit tests below mirror the Ruby `diff_spec.rb`.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use ceradoc::{Change, Engine, Report, ADOC_ARTIFACT, KINDS};
use serde_json::Value;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

/// The CoreModel of an AsciiDoc text through the engine's AsciiDoc lane
/// (Ruby `Ceradoc.parse(text, format: :asciidoc)`).
fn core(input: &str) -> Value {
    ENGINE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let engine = slot.get_or_insert_with(|| Engine::new(ADOC_ARTIFACT).expect("adoc engine"));
        engine.parse_to_core(input).expect("core model")
    })
}

fn report(input_a: &str, input_b: &str) -> Vec<Change> {
    ceradoc::compare_core(&core(input_a), &core(input_b))
}

fn table_doc() -> String {
    "= Doc\n\n|===\n| Name | Value\n| a | 1\n| b | 2\n|===\n".to_string()
}

#[test]
fn shared_diff_fixture_replays_identically() {
    // The fixture the Python and TypeScript runtimes replay too: two
    // Ruby-parsed CoreModel documents and Ruby's diff report.
    let fixture_text =
        fs::read_to_string(repo_root().join("tests/fixtures/diff_semantic.json")).expect("fixture");
    let fixture: Value = serde_json::from_str(&fixture_text).expect("fixture json");

    let changes = ceradoc::diff_core(
        &fixture["a"]["core"].to_string(),
        &fixture["b"]["core"].to_string(),
    )
    .expect("diff");
    assert_eq!(
        ceradoc::diff::report_value(&changes),
        fixture["report"],
        "the Rust change list must equal Ruby's report"
    );

    // ... and every kind is in play.
    for kind in KINDS {
        assert!(
            changes.iter().any(|change| change.kind == kind),
            "fixture exercises {kind}: {changes:?}"
        );
    }
    let moved = changes
        .iter()
        .find(|change| change.is_moved())
        .expect("moved");
    assert_eq!(
        moved.from_path.as_deref(),
        Some("section[1]/list_block[1]/list_item[1]")
    );
}

#[test]
fn fixture_replays_from_source_text_through_the_engine() {
    // The same fixture from the source texts: the engine's AsciiDoc lane
    // lands on Ruby's CoreModel documents, so the diff is the same.
    let fixture: Value = serde_json::from_str(
        &fs::read_to_string(repo_root().join("tests/fixtures/diff_semantic.json"))
            .expect("fixture"),
    )
    .expect("fixture json");
    let a = fixture["a"]["input"].as_str().expect("a input");
    let b = fixture["b"]["input"].as_str().expect("b input");

    let engine = Engine::new(ADOC_ARTIFACT).expect("adoc engine");
    let a_core = engine.parse_to_core(a).expect("a core");
    let b_core = engine.parse_to_core(b).expect("b core");
    assert_eq!(a_core, fixture["a"]["core"], "a core model");
    assert_eq!(b_core, fixture["b"]["core"], "b core model");
    assert_eq!(
        engine.diff_core(&a_core, &b_core).expect("diff"),
        fixture["report"]
    );
}

#[test]
fn a_document_against_itself_has_no_changes() {
    let doc = "= Doc\n\nIntro.\n\n== Section\n\nBody.\n";
    assert!(report(doc, doc).is_empty());
    assert_eq!(
        ceradoc::diff_core_report(&core(doc).to_string(), &core(doc).to_string()).expect("diff"),
        serde_json::json!({ "changes": [] }),
        "the empty changes collection is on the wire"
    );
    let (doc_a, doc_b) = (core(doc), core(doc));
    assert!(!Report {
        changes: ceradoc::compare_core(&doc_a, &doc_b)
    }
    .changed());
}

#[test]
fn a_reformat_that_only_moves_source_lines_has_no_changes() {
    // source_line is volatile: a blank-line run shifts it, not the meaning.
    let a = "= Doc\n\n== Details\n\nOld details.\n";
    let b = "= Doc\n\n\n\n== Details\n\n\nOld details.\n";
    let (a_core, b_core) = (core(a), core(b));
    assert_ne!(a_core, b_core, "the source lines did move");
    assert!(ceradoc::compare_core(&a_core, &b_core).is_empty());

    // Directly over the wire: only source_line differs.
    let mut left = serde_json::json!({
        "type": "DocumentElement",
        "children": [{ "type": "ParagraphBlock", "source_line": 3, "content": "x" }]
    });
    let right = serde_json::json!({
        "type": "DocumentElement",
        "children": [{ "type": "ParagraphBlock", "source_line": 9, "content": "x" }]
    });
    assert!(ceradoc::compare_core(&left, &right).is_empty());
    left["children"][0]["content"] = Value::String("y".into());
    assert_eq!(ceradoc::compare_core(&left, &right)[0].kind, "changed");
}

#[test]
fn changed_is_reported_at_the_element_path() {
    // A renamed section title is one change at the section path.
    let changes = report(
        "= Doc\n\n== Old Title\n\nBody.\n",
        "= Doc\n\n== New Title\n\nBody.\n",
    );
    assert_eq!(changes.len(), 1);
    let change = &changes[0];
    assert_eq!(change.kind, "changed");
    assert!(change.is_changed());
    assert_eq!(change.path, "section[1]");
    assert_eq!(change.element_class, "SectionElement");
    assert_eq!(change.before.as_deref(), Some("Old Title"));
    assert_eq!(change.after.as_deref(), Some("New Title"));
    assert_eq!(change.from_path, None);

    // A changed paragraph is one change at the paragraph path.
    let changes = report(
        "= Doc\n\nIntro one.\n\nSecond.\n",
        "= Doc\n\nIntro two.\n\nSecond.\n",
    );
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "paragraph[1]");
    assert_eq!(changes[0].element_class, "ParagraphBlock");
    assert_eq!(
        (changes[0].before.as_deref(), changes[0].after.as_deref()),
        (Some("Intro one."), Some("Intro two."))
    );
}

#[test]
fn added_is_reported_in_the_new_document() {
    let changes = report(
        "= Doc\n\n* one\n* two\n",
        "= Doc\n\n* one\n* two\n* three\n",
    );
    assert_eq!(changes.len(), 1);
    let change = &changes[0];
    assert_eq!(change.kind, "added");
    assert!(change.is_added());
    assert_eq!(change.path, "list_block[1]/list_item[3]");
    assert_eq!(change.element_class, "ListItem");
    assert_eq!(change.before, None);
    assert_eq!(change.after.as_deref(), Some("three"));

    // An added section is one change at the section path.
    let changes = report("= Doc\n\n== A\n\nx\n", "= Doc\n\n== A\n\nx\n\n== B\n\ny\n");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "added");
    assert_eq!(changes[0].path, "section[2]");
    assert_eq!(changes[0].element_class, "SectionElement");
}

#[test]
fn removed_is_reported_in_the_old_document() {
    let changes = report(&table_doc(), &table_doc().replace("| b | 2\n", ""));
    assert_eq!(changes.len(), 1);
    let change = &changes[0];
    assert_eq!(change.kind, "removed");
    assert!(change.is_removed());
    assert_eq!(change.path, "table[1]/table_row[3]");
    assert_eq!(change.element_class, "TableRow");
    assert_eq!(change.before.as_deref(), Some("b | 2"));
    assert_eq!(change.after, None);
}

#[test]
fn a_changed_table_cell_is_reported_at_the_cell_path() {
    let changes = report(&table_doc(), &table_doc().replace("| a | 1", "| a | 9"));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, "changed");
    assert_eq!(changes[0].path, "table[1]/table_row[2]/table_cell[2]");
    assert_eq!(changes[0].element_class, "TableCell");
    assert_eq!(
        (changes[0].before.as_deref(), changes[0].after.as_deref()),
        (Some("1"), Some("9"))
    );
}

#[test]
fn a_reordered_item_is_moved_with_its_old_path() {
    let changes = report("= Doc\n\n* one\n* two\n", "= Doc\n\n* two\n* one\n");
    assert_eq!(changes.len(), 1);
    let change = &changes[0];
    assert_eq!(change.kind, "moved");
    assert!(change.is_moved());
    assert_eq!(change.path, "list_block[1]/list_item[2]");
    assert_eq!(
        change.from_path.as_deref(),
        Some("list_block[1]/list_item[1]")
    );
    assert_eq!(change.element_class, "ListItem");
    assert_eq!(change.after.as_deref(), Some("one"));
}

#[test]
fn path_segments_count_like_named_siblings_only() {
    // paragraph, listing, paragraph: the third child is the second paragraph.
    let a = "= Doc\n\nfirst\n\n----\ncode\n----\n\nsecond\n";
    let changes = report(a, &a.replace("second", "SECOND"));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "paragraph[2]");
    assert_eq!(changes[0].before.as_deref(), Some("second"));

    // The block keeps its selector spelling: SourceBlock's element_type
    // is `source_code`, not its class name.
    let changes = report(a, &a.replace("code", "CODE"));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "source_code[1]");
    assert_eq!(changes[0].element_class, "SourceBlock");
}

#[test]
fn summaries_are_whitespace_collapsed_and_bounded() {
    let long = "x".repeat(100);
    let a = format!("= Doc\n\n{long}\n");
    let changes = report(&a, &format!("= Doc\n\n{long} plus\n"));
    let before = changes[0].before.as_deref().expect("before");
    assert_eq!(before.chars().count(), 81);
    assert!(before.ends_with('…'));

    // Textless structure summarizes its first container children.
    let changes = report("= Doc\n\n* one\n* two\n", "= Doc\n\ntext\n");
    let removed = changes
        .iter()
        .find(|change| change.is_removed())
        .expect("removed");
    assert_eq!(removed.element_class, "ListBlock");
    assert_eq!(removed.before.as_deref(), Some("one | two"));
}

#[test]
fn change_wire_shape_matches_ruby() {
    // Key order and the omitted nil/empty fields of the Ruby Change model.
    let change = Change {
        path: "section[1]".into(),
        kind: "changed".into(),
        element_class: "SectionElement".into(),
        before: Some("Old".into()),
        after: Some("New".into()),
        from_path: None,
    };
    let text = serde_json::to_string(&change).expect("wire");
    assert_eq!(
        text,
        "{\"path\":\"section[1]\",\"kind\":\"changed\",\"element_class\":\"SectionElement\",\"before\":\"Old\",\"after\":\"New\"}"
    );

    // A textless element omits before/after (lutaml drops empty strings).
    let a = serde_json::json!({ "type": "DocumentElement", "children": [
        { "type": "Table", "grid": "none", "rows": [] }
    ]});
    let b = serde_json::json!({ "type": "DocumentElement", "children": [
        { "type": "Table", "grid": "all", "rows": [] }
    ]});
    let changes = ceradoc::compare_core(&a, &b);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "table[1]");
    assert_eq!(
        (changes[0].before.as_deref(), changes[0].after.as_deref()),
        (Some(""), Some(""))
    );
    assert_eq!(
        serde_json::to_value(&changes[0]).expect("wire"),
        serde_json::json!({ "path": "table[1]", "kind": "changed", "element_class": "Table" })
    );

    // The report round-trips through its own wire shape.
    let changes = report("= Doc\n\none\n", "= Doc\n\ntwo\n");
    let report = ceradoc::diff::report_value(&changes);
    let parsed: Report = serde_json::from_value(report.clone()).expect("report");
    assert!(parsed.changed());
    assert_eq!(parsed.changes, changes);
    assert_eq!(serde_json::to_value(parsed).expect("wire"), report);
}

#[test]
fn own_attributes_compare_models_recursively_without_source_lines() {
    // Document metadata is a typed model: a differing entry is a change
    // at the root name, a differing source line inside it is not.
    let a = serde_json::json!({
        "type": "DocumentElement",
        "attributes": { "type": "Metadata", "entries": [] },
        "children": []
    });
    let b = serde_json::json!({
        "type": "DocumentElement",
        "attributes": { "type": "Metadata", "entries": [
            { "type": "MetadataEntry", "key": "k", "value": "v", "source_line": 1 }
        ]},
        "children": []
    });
    let mut c = b.clone();
    c["attributes"]["entries"][0]["source_line"] = Value::from(7);
    assert_eq!(ceradoc::compare_core(&a, &b)[0].path, "document");
    assert!(ceradoc::compare_core(&b, &c).is_empty());

    // Inline content stays part of its parent: one change, at the paragraph.
    let a = core("= Doc\n\nHello *world*.\n");
    let b = core("= Doc\n\nHello *World*.\n");
    let changes = ceradoc::compare_core(&a, &b);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "paragraph[1]");
}

#[test]
fn roots_of_different_classes_are_removed_and_added() {
    let a = serde_json::json!({ "type": "DocumentElement", "children": [] });
    let b = serde_json::json!({ "type": "SectionElement", "title": "S", "children": [] });
    let changes = ceradoc::compare_core(&a, &b);
    assert_eq!(
        changes
            .iter()
            .map(|c| (c.kind.as_str(), c.path.as_str()))
            .collect::<Vec<_>>(),
        [("removed", "document"), ("added", "section")]
    );
    assert!(ceradoc::compare_core(&Value::Null, &Value::Null).is_empty());
    assert_eq!(ceradoc::compare_core(&a, &Value::Null)[0].kind, "removed");
}

#[test]
fn invalid_input_is_an_error_not_a_panic() {
    let doc = core("= Doc\n\none\n");
    assert!(ceradoc::diff_core("not json", &doc.to_string()).is_err());
    assert!(ceradoc::diff_core(&doc.to_string(), "[").is_err());
    let engine = Engine::new(ADOC_ARTIFACT).expect("adoc engine");
    assert!(engine.diff_core(&doc, &doc).expect("diff")["changes"]
        .as_array()
        .expect("array")
        .is_empty());
}
