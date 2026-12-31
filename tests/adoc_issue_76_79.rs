//! Regression tests for the AsciiDoc CoreModel gaps reported in
//! ceradoc/ceradoc-rs#76 (hard line breaks in lists), #77 (lists inside
//! `a|` table cells), #78 (bibliography heading option, intro paragraph,
//! anchor line and `+` continuation entries) and #79 (nested example
//! blocks with their own delimiter length).

use ceradoc::Engine;
use serde_json::Value;

fn engine() -> Engine {
    Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads")
}

fn strip_source_lines(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.remove("source_line");
            map.remove("explicit_id");
            for child in map.values_mut() {
                strip_source_lines(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_source_lines(item);
            }
        }
        _ => {}
    }
}

fn nodes_of_type<'a>(v: &'a Value, type_name: &str, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some(type_name) {
                out.push(v);
            }
            for child in map.values() {
                nodes_of_type(child, type_name, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                nodes_of_type(item, type_name, out);
            }
        }
        _ => {}
    }
}

/// parse -> serialize -> reparse produces the same CoreModel (ignoring
/// source line numbers, which the canonical text shifts by removing blank
/// lines), and serialization is a fixed point.
fn assert_round_trips(engine: &Engine, input: &str) -> Value {
    let core = engine.parse_to_core(input).expect("parse_to_core");
    let once = engine.serialize_core_to_adoc(&core).expect("serialize");
    let core2 = engine.parse_to_core(&once).expect("reparse");
    let mut a = core.clone();
    let mut b = core2.clone();
    strip_source_lines(&mut a);
    strip_source_lines(&mut b);
    assert_eq!(a, b, "CoreModel changed on re-parse\nserialized:\n{once}");
    let twice = engine
        .serialize_core_to_adoc(&core2)
        .expect("reserialize");
    assert_eq!(once, twice, "serialization is not a fixed point");
    core
}

#[test]
fn list_item_hard_line_break_reaches_core_and_round_trips() {
    let engine = engine();
    let input = "* item one +\n  item two\n* item three\n";
    let core = assert_round_trips(&engine, input);

    let mut items = Vec::new();
    nodes_of_type(&core, "ListItem", &mut items);
    assert_eq!(items.len(), 2, "two list items: {core}");
    let first = items[0];
    let children = first["children"].as_array().expect("children");
    let kinds: Vec<&str> = children
        .iter()
        .map(|c| c["type"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        kinds,
        vec!["TextContent", "HardLineBreakElement", "TextContent"],
        "hard break between the two lines: {first}"
    );
    assert_eq!(children[0]["text"], "item one");
    assert_eq!(children[2]["text"], "item two");

    // The second item has no break.
    let second = items[1];
    assert_eq!(second["content"], "item three");
    assert!(
        second["children"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["type"] != "HardLineBreakElement"),
        "second item carries no hard break: {second}"
    );

    let adoc = engine.serialize_core_to_adoc(&core).unwrap();
    assert!(
        adoc.contains("item one +"),
        "serializer writes the break back: {adoc:?}"
    );
}

#[test]
fn paragraph_hard_line_break_still_reaches_core() {
    let engine = engine();
    let core = assert_round_trips(&engine, "foo\nbar +\nbaz.\n");
    let mut breaks = Vec::new();
    nodes_of_type(&core, "HardLineBreakElement", &mut breaks);
    assert_eq!(breaks.len(), 1, "one hard break: {core}");
}

#[test]
fn asciidoc_cell_with_leading_bullet_list_builds_list_block() {
    let engine = engine();
    let input = "|===\nh| Eligibility a|\n* Not for profit\n* Legal entity\n|===\n";
    let core = assert_round_trips(&engine, input);

    let mut tables = Vec::new();
    nodes_of_type(&core, "Table", &mut tables);
    assert_eq!(tables.len(), 1);
    let cells = tables[0]["rows"][0]["cells"].as_array().expect("cells");
    assert_eq!(cells.len(), 2);
    let list_cell = &cells[1];
    assert_eq!(list_cell["style"], "asciidoc");
    let child_types: Vec<&str> = list_cell["children"]
        .as_array()
        .expect("cell children")
        .iter()
        .map(|c| c["type"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        child_types,
        vec!["ListBlock"],
        "bullet list is a ListBlock child: {list_cell}"
    );
    let list = &list_cell["children"][0];
    assert_eq!(list["marker_type"], "unordered");
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["content"], "Not for profit");
    assert_eq!(items[1]["content"], "Legal entity");

    let adoc = engine.serialize_core_to_adoc(&core).unwrap();
    assert!(adoc.contains("* Not for profit"), "list written back: {adoc:?}");
    assert!(adoc.contains("* Legal entity"), "list written back: {adoc:?}");
}

const BIB_TITLE_WITH_HEADING_OPTION: &str = "[bibliography,heading=\"Bibliography\"]\n== References\n\n* [[[wto,1]]], WTO TRIPS definition.\n\n* [[[summary,2]]], Summary of discussions.\n";

#[test]
fn bibliography_with_heading_attribute_parses_all_entries() {
    let engine = engine();
    let core = assert_round_trips(&engine, BIB_TITLE_WITH_HEADING_OPTION);
    let mut bibs = Vec::new();
    nodes_of_type(&core, "Bibliography", &mut bibs);
    assert_eq!(bibs.len(), 1, "one Bibliography: {core}");
    assert_eq!(bibs[0]["title"], "References");
    assert_eq!(
        bibs[0]["entries"].as_array().unwrap().len(),
        2,
        "both entries parsed: {}",
        bibs[0]
    );
    assert_eq!(bibs[0]["source_line"], 1, "source position recorded");
}

#[test]
fn bibliography_with_intro_paragraph_keeps_it_and_entries() {
    let engine = engine();
    let input = "[bibliography]\n== References\n\nThis document refers to the following ITU-T publications:\n\n* [[[p863,ITU-T P.863]]]\n\n* [[[p-imp863,ITU-T P.Imp863]]], _Implementers' guide for P.863._\n\n== Nomenclature\n\nText.\n";
    let core = assert_round_trips(&engine, input);
    let mut bibs = Vec::new();
    nodes_of_type(&core, "Bibliography", &mut bibs);
    assert_eq!(bibs.len(), 1, "one Bibliography: {core}");
    let bib = bibs[0];
    assert_eq!(bib["entries"].as_array().unwrap().len(), 2, "{bib}");
    let intro = bib["children"]
        .as_array()
        .expect("intro children")
        .iter()
        .filter_map(|c| c["text"].as_str())
        .collect::<String>();
    assert_eq!(
        intro, "This document refers to the following ITU-T publications:",
        "intro paragraph rides the Bibliography children"
    );
    let adoc = engine.serialize_core_to_adoc(&core).unwrap();
    assert!(
        adoc.contains("This document refers to the following ITU-T publications:"),
        "intro written back: {adoc:?}"
    );
    assert!(adoc.contains("* [[[p863,ITU-T P.863]]]"), "{adoc:?}");
}

#[test]
fn bibliography_with_anchor_line_before_title() {
    let engine = engine();
    let input = "[bibliography]\n[[Bibliography]]\n== Bibliography\n\n* [[[b-ITU-T_A.1,ITU-T A.1]]], Recommendation ITU-T A.1.\n";
    let core = assert_round_trips(&engine, input);
    let mut bibs = Vec::new();
    nodes_of_type(&core, "Bibliography", &mut bibs);
    assert_eq!(bibs.len(), 1, "{core}");
    assert_eq!(bibs[0]["id"], "Bibliography");
    assert_eq!(bibs[0]["title"], "Bibliography");
    assert_eq!(bibs[0]["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn bibliography_with_anchor_line_before_entries() {
    let engine = engine();
    let input = "[bibliography]\n== References\n\n[[Anchor]]\n\n* [[[a,1]]], First ref.\n\n* [[[b,2]]], Second ref.\n";
    let core = assert_round_trips(&engine, input);
    let mut bibs = Vec::new();
    nodes_of_type(&core, "Bibliography", &mut bibs);
    assert_eq!(bibs.len(), 1, "{core}");
    assert_eq!(bibs[0]["id"], "Anchor");
    assert_eq!(bibs[0]["entries"].as_array().unwrap().len(), 2);
}

#[test]
fn bibliography_entry_with_hard_break_continuation() {
    let engine = engine();
    let input = "[bibliography]\n== References\n\n* [[[b-ITU-T_Rap,ITU-T Rap]]], ITU-T, _Manual for Rapporteurs and Editors_, 12 February 2010. +\nhttp://www.itu.int/oth/T0A0F000006/en\n\n* [[[b-ISO_704,ISO 704]]], ISO 704:2009.\n";
    let core = assert_round_trips(&engine, input);
    let mut bibs = Vec::new();
    nodes_of_type(&core, "Bibliography", &mut bibs);
    let bib = bibs[0];
    let entries = bib["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "two entries, not literal paragraphs: {bib}");
    let first = &entries[0];
    let mut breaks = Vec::new();
    nodes_of_type(first, "HardLineBreakElement", &mut breaks);
    assert_eq!(
        breaks.len(),
        1,
        "the + continuation is a hard break inside the entry: {first}"
    );
    assert!(
        first["ref_text"]
            .as_str()
            .unwrap_or("")
            .contains("http://www.itu.int/oth/T0A0F000006/en"),
        "continuation line kept in the reference text: {first}"
    );
}

#[test]
fn nested_example_block_inside_longer_outer_keeps_its_title_and_delimiter() {
    let engine = engine();
    let input = ".Derived names for the _RMS_ specification\n====\nThe following derived predicates are defined.\n\n[pseudocode]\n[%unnumbered]\n=====\n_Mode_ =~def~  {_exclusive_, _shared_}\n=====\n\n====\n";
    let core = assert_round_trips(&engine, input);
    let mut examples = Vec::new();
    nodes_of_type(&core, "ExampleBlock", &mut examples);
    assert_eq!(examples.len(), 2, "outer + nested example: {core}");
    let outer = examples
        .iter()
        .find(|e| e["title"] == "Derived names for the _RMS_ specification")
        .expect("outer example carries its title");
    let mut nested = Vec::new();
    nodes_of_type(outer, "ExampleBlock", &mut nested);
    assert_eq!(
        nested.len(),
        2,
        "the nested example is a child of the outer example: {outer}"
    );
    // The nested example was delimited by `=====`; it keeps its own fence
    // length on serialization.
    assert_eq!(nested[1]["delimiter_type"], "=====");

    let adoc = engine.serialize_core_to_adoc(&core).unwrap();
    assert!(
        adoc.contains("\n=====\n_Mode_"),
        "nested example written with its delimiter: {adoc:?}"
    );
}

#[test]
fn nested_example_block_inside_five_char_outer_round_trips() {
    let engine = engine();
    let input = "=====\nOuter title\n\n====\nInner title\n\nInner text.\n====\n\nOuter text.\n=====\n";
    let core = assert_round_trips(&engine, input);
    let mut examples = Vec::new();
    nodes_of_type(&core, "ExampleBlock", &mut examples);
    assert_eq!(examples.len(), 2, "outer + nested example: {core}");
    let outer = examples
        .iter()
        .find(|e| e["delimiter_type"] == "=====")
        .expect("outer delimiter kept");
    let mut inner = Vec::new();
    nodes_of_type(outer, "ExampleBlock", &mut inner);
    assert_eq!(
        inner.len(),
        2,
        "inner example nested in the outer: {outer}"
    );
    assert_eq!(inner[1]["delimiter_type"], "====");
}
