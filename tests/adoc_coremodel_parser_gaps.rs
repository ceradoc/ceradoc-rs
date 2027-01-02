//! AsciiDoc CoreModel parser gaps from the ISO directives and
//! technical-report corpora (ceradoc-ruby#756).

use serde_json::Value;

fn engine() -> ceradoc::Engine {
    ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads")
}

fn parse(engine: &ceradoc::Engine, input: &str) -> Value {
    engine.parse_to_core(input).expect("parse_to_core")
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

#[test]
fn nested_list_items_are_kept() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n* outer item\n** inner a\n** inner b\n* outer 2\n",
    );
    let list = find_type(&core, "ListBlock").expect("list block");
    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["content"], "outer item");
    assert_eq!(items[1]["content"], "outer 2");
    let nested = &items[0]["nested_list"];
    assert_eq!(nested["type"], "ListBlock");
    let nested_items = nested["items"].as_array().expect("nested items");
    assert_eq!(nested_items[0]["content"], "inner a");
    assert_eq!(nested_items[1]["content"], "inner b");
}

#[test]
fn list_item_anchor_lands_on_the_item_and_out_of_the_text() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n1. [[scls-1-1g]]coordination of the technical work\n2. second\n",
    );
    let item = find_type(&core, "ListItem").expect("list item");
    assert_eq!(item["id"], "scls-1-1g");
    assert_eq!(item["content"], "coordination of the technical work");

    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(serialized.contains("1. [[scls-1-1g]]coordination of the technical work"));
}

#[test]
fn named_footnote_reference_repeats_the_definition_text() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\nA footnote:f1[first note] B footnote:f1[] C\n",
    );
    let mut footnotes = Vec::new();
    find_all_type(&core, "FootnoteElement", &mut footnotes);
    assert_eq!(footnotes.len(), 2);
    for footnote in &footnotes {
        assert_eq!(footnote["target"], "f1");
        assert_eq!(footnote["content"], "first note");
    }
    let para = find_type(&core, "ParagraphBlock").expect("paragraph");
    assert_eq!(para["content"], "A first note B first note C");
}

#[test]
fn table_cell_header_spec_is_decoded_outside_the_first_row() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n[cols=\"3*\"]\n|===\nh| A | B | C\nh| D | E | F\n|===\n",
    );
    let table = find_type(&core, "Table").expect("table");
    let rows = table["rows"].as_array().expect("rows");
    let row2 = rows[1]["cells"].as_array().expect("row2 cells");
    assert_eq!(row2[0]["header"], true);
    assert_eq!(row2[0]["content"], "D");
    assert_eq!(row2[1]["header"], false);
    assert_eq!(row2[2]["header"], false);
}

#[test]
fn table_rows_group_by_column_slots_accounting_for_rowspans() {
    let engine = engine();
    let input = "= T\n\n|===\n\
.2+^.^h| Project stage 2+^.^h| Associated document\n\
^.^h| Name ^.^h| Abbreviation\n\
\n\
h| Preliminary stage | Preliminary work item footnote:f1[note] | PWI\n\
h| Proposal stage | New work item proposal footnote:f1[] | NP\n\
|===\n";
    let core = parse(&engine, input);
    let table = find_type(&core, "Table").expect("table");
    let rows = table["rows"].as_array().expect("rows");
    let counts: Vec<usize> = rows
        .iter()
        .map(|row| row["cells"].as_array().map(Vec::len).unwrap_or(0))
        .collect();
    assert_eq!(counts, vec![2, 2, 3, 3]);

    let row2 = rows[1]["cells"].as_array().unwrap();
    assert_eq!(row2[0]["content"], "Name");
    assert_eq!(row2[1]["content"], "Abbreviation");

    let row3 = rows[2]["cells"].as_array().unwrap();
    assert_eq!(row3[0]["content"], "Preliminary stage");
    assert_eq!(row3[1]["content"], "Preliminary work item note");
    assert_eq!(row3[2]["content"], "PWI");
    let row4 = rows[3]["cells"].as_array().unwrap();
    assert_eq!(row4[1]["content"], "New work item proposal note");
}

#[test]
fn table_unnumbered_block_attribute_is_recorded_and_round_trips() {
    let engine = engine();
    let core = parse(&engine, "= T\n\n[%unnumbered]\n|===\n| A | B\n|===\n");
    let table = find_type(&core, "Table").expect("table");
    let attrs = table["element_attributes"].as_array().expect("attrs");
    assert!(attrs
        .iter()
        .any(|a| a["name"] == "positional" && a["value"] == "%unnumbered"));

    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(serialized.contains("[%unnumbered]\n|===\n"));
}

#[test]
fn list_directly_after_a_paragraph_line_in_a_delimited_block_stays_text() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n[NOTE]\n====\n\
This Technical Report distinguishes four translation types:\n\
* one way ODF to OOXML translation;\n\
* round trip.\n\
====\n",
    );
    let note = find_type(&core, "AnnotationBlock").expect("annotation block");
    let children = note["children"].as_array().expect("children");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0]["type"], "ParagraphBlock");
    assert_eq!(
        children[0]["content"],
        "This Technical Report distinguishes four translation types: \
* one way ODF to OOXML translation; * round trip."
    );
}

#[test]
fn page_break_becomes_a_page_break_block() {
    let engine = engine();
    let core = parse(&engine, "= T\n\nbefore\n<<<\nafter\n");
    let children = core["children"].as_array().expect("children");
    let page_break = children
        .iter()
        .find(|child| child["block_semantic_type"] == "page_break")
        .expect("page break block");
    assert_eq!(page_break["type"], "Block");

    let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
    assert!(serialized.contains("<<<"));
    let reparsed = parse(&engine, &serialized);
    assert_eq!(
        reparsed["children"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|child| child["block_semantic_type"] == "page_break")
            .count(),
        1
    );
}

#[test]
fn link_target_drops_trailing_sentence_punctuation() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\nSee https://www.iec.ch/dyn/www/f?p=103:47:0::::FSP_ORG_ID,FSP_LANG_ID:3228,25.\n",
    );
    let link = find_type(&core, "LinkElement").expect("link");
    assert_eq!(
        link["target"],
        "https://www.iec.ch/dyn/www/f?p=103:47:0::::FSP_ORG_ID,FSP_LANG_ID:3228,25"
    );
    let para = find_type(&core, "ParagraphBlock").expect("paragraph");
    assert_eq!(
        para["content"],
        "See https://www.iec.ch/dyn/www/f?p=103:47:0::::FSP_ORG_ID,FSP_LANG_ID:3228,25."
    );
}

#[test]
fn whitespace_only_line_inside_example_block_keeps_following_section() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n=== Top\n\n====\nfoo\n \nbar\n====\n\n==== Next\n\ntext\n",
    );
    let mut sections = Vec::new();
    find_all_type(&core, "SectionElement", &mut sections);
    let titles: Vec<&str> = sections
        .iter()
        .filter_map(|section| section["title"].as_str())
        .collect();
    assert_eq!(titles, vec!["Top", "Next"]);
    let example = find_type(&core, "ExampleBlock").expect("example block");
    let paragraphs: Vec<&str> = example["children"]
        .as_array()
        .expect("children")
        .iter()
        .filter_map(|child| child["content"].as_str())
        .collect();
    assert_eq!(paragraphs, vec!["foo", "bar"]);
}

#[test]
fn consecutive_block_anchors_keep_section_with_last_authored_id() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n:docfile: t.adoc\n\n\
[[SE_Part_Art_Sect_Div]]\n\
[[SE_Part]]\n\
[[SE_Art]]\n\
[[SE_Sect]]\n\
[[SE_Div]]\n\
==== Part Art\n\nText.\n\n== Next\n\nNext text.\n",
    );
    let mut sections = Vec::new();
    find_all_type(&core, "SectionElement", &mut sections);
    let titles: Vec<&str> = sections
        .iter()
        .filter_map(|section| section["title"].as_str())
        .collect();
    assert_eq!(titles, vec!["Part Art", "Next"]);
    let part = sections
        .iter()
        .find(|section| section["title"] == "Part Art")
        .expect("Part Art section");
    assert_eq!(part["id"], "SE_Div");
    assert_eq!(part["explicit_id"], true);
    let next = sections
        .iter()
        .find(|section| section["title"] == "Next")
        .expect("Next section");
    assert_eq!(next["id"], "_next");
    assert!(
        next.get("explicit_id").is_none(),
        "generated section omits explicit_id: {next}"
    );
    assert!(
        !core["children"]
            .as_array()
            .expect("children")
            .iter()
            .any(|child| child["content"] == "[SE_Part_Art_Sect_Div]]"),
        "anchor lines must not be paragraph text: {core}"
    );
}

#[test]
fn table_cell_spec_parses_colspan_before_rowspan() {
    let engine = engine();
    let with_rowspan = parse(
        &engine,
        "= T\n\n[cols=\"5*\"]\n|===\n3.2+a| Span cell | B | C\n|===\n",
    );
    let table = find_type(&with_rowspan, "Table").expect("table");
    let cell = &table["rows"][0]["cells"][0];
    assert_eq!(cell["colspan"], 3, "cell: {cell}");
    assert_eq!(cell["rowspan"], 2, "cell: {cell}");

    let colspan_only = parse(
        &engine,
        "= T\n\n[cols=\"16*\"]\n|===\n16+a| Wide cell\n|===\n",
    );
    let table = find_type(&colspan_only, "Table").expect("table");
    let cell = &table["rows"][0]["cells"][0];
    assert_eq!(cell["colspan"], 16, "cell: {cell}");
    assert_eq!(cell["rowspan"], Value::Null, "cell: {cell}");
}

#[test]
fn equals_without_space_is_paragraph_text_not_a_heading() {
    let engine = engine();
    let core = parse(&engine, "=TCM2_RC_VALUE\n");
    assert!(
        find_type(&core, "HeaderElement").is_none(),
        "no-space equals line must not be a document title: {core}"
    );
    let paragraph = find_type(&core, "ParagraphBlock").expect("paragraph");
    assert_eq!(paragraph["content"], "=TCM2_RC_VALUE");

    let sectionless = parse(&engine, "= T\n\n==NotASection\n\nbody\n");
    assert!(
        find_type(&sectionless, "SectionElement").is_none(),
        "no-space equals line must not be a section title: {sectionless}"
    );
}

#[test]
fn listing_block_keeps_shorter_delimiter_line_inside_longer_fence() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n[source%unnumbered,subs=\"+macros\"]\n------------\nSCHEMA geometric_model_schema;\n(* remark\n----------\n*)\nEND_SCHEMA;\n------------\n",
    );
    let mut blocks = Vec::new();
    find_all_type(&core, "SourceBlock", &mut blocks);
    assert_eq!(blocks.len(), 1, "listing blocks: {core}");
    let content = blocks[0]["content"].as_str().expect("content");
    assert!(content.contains("(* remark\n----------\n*)"), "content: {content}");
    assert!(content.contains("END_SCHEMA;"), "content: {content}");
    assert!(
        find_type(&core, "ParagraphBlock").is_none(),
        "shorter dash line must stay inside the listing: {core}"
    );
}

#[test]
fn listing_block_keeps_a_longer_delimiter_run_as_content() {
    let engine = engine();
    let core = parse(&engine, "= T\n\n------------\nline one\n--------------\nEND_SCHEMA\n");
    let block = find_type(&core, "SourceBlock").expect("source block");
    let content = block["content"].as_str().expect("content");
    assert!(content.starts_with("line one\n--------------"), "content: {content}");
    assert!(content.contains("END_SCHEMA"), "content: {content}");
    assert!(find_type(&core, "ParagraphBlock").is_none(), "core: {core}");
}

#[test]
fn literal_block_keeps_shorter_dot_line_inside_longer_fence() {
    let engine = engine();
    let core = parse(&engine, "= T\n\n............\nline one\n..........\nEND\n............\n");
    let mut blocks = Vec::new();
    find_all_type(&core, "LiteralBlock", &mut blocks);
    assert_eq!(blocks.len(), 1, "literal blocks: {core}");
    assert_eq!(blocks[0]["content"], "line one\n..........\nEND");
}

#[test]
fn literal_block_keeps_a_longer_dot_run_as_content() {
    let engine = engine();
    let core = parse(&engine, "= T\n\n....\nline one\n..........\nEND\n");
    let block = find_type(&core, "LiteralBlock").expect("literal block");
    let content = block["content"].as_str().expect("content");
    assert!(content.starts_with("line one\n.........."), "content: {content}");
    assert!(content.contains("END"), "content: {content}");
    assert!(find_type(&core, "ParagraphBlock").is_none(), "core: {core}");
}

#[test]
fn table_cell_parses_cross_line_emphasis_and_hard_breaks() {
    let engine = engine();
    let italic = parse(
        &engine,
        "= T\n\n|===\na| first\n_emph\nacross_\n|===\n",
    );
    let cell = find_type(&italic, "TableCell").expect("table cell");
    let mut inlines = Vec::new();
    find_all_type(cell, "ItalicElement", &mut inlines);
    assert_eq!(inlines.len(), 1, "italic cell: {cell}");
    assert_eq!(inlines[0]["content"], "emph\nacross");

    let broken = parse(
        &engine,
        "= T\n\n|===\na| first +\n_emph\nacross_\n|===\n",
    );
    let cell = find_type(&broken, "TableCell").expect("table cell");
    assert!(
        find_type(cell, "HardLineBreakElement").is_some(),
        "hard break cell: {cell}"
    );
    let mut inlines = Vec::new();
    find_all_type(cell, "ItalicElement", &mut inlines);
    assert_eq!(inlines.len(), 1, "broken cell: {cell}");
    assert_eq!(inlines[0]["content"], "emph\nacross");
}

#[test]
fn inline_and_block_images_keep_non_ascii_path() {
    let engine = engine();
    let path = "Figure-017/Cubic_Bézier_curves_generated_by_the_v_operator.svg";
    let core = parse(
        &engine,
        &format!("= T\n\nimage:{path}[\"alt inline\"]\n\nimage::{path}[\"alt block\"]\n"),
    );
    let mut images = Vec::new();
    find_all_type(&core, "Image", &mut images);
    assert_eq!(images.len(), 2, "images: {core}");
    assert_eq!(images[0]["src"], path);
    assert_eq!(images[0]["inline"], true);
    assert_eq!(images[1]["src"], path);
    assert_eq!(images[1]["inline"], false);

    let mut texts = Vec::new();
    find_all_type(&core, "TextElement", &mut texts);
    for text in texts {
        let content = text["content"].as_str().unwrap_or("");
        assert!(
            !content.contains("zier_curves"),
            "inline image path must not leak into text: {core}"
        );
    }
}

#[test]
fn footnote_body_keeps_keyword_words_as_text() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\nText footnote:nm[Body deprecated.] after.\n",
    );
    let mut footnotes = Vec::new();
    find_all_type(&core, "FootnoteElement", &mut footnotes);
    assert_eq!(footnotes.len(), 1, "footnotes: {core}");
    assert_eq!(footnotes[0]["target"], "nm");
    assert_eq!(footnotes[0]["content"], "Body deprecated.");
    let para = find_type(&core, "ParagraphBlock").expect("paragraph");
    assert_eq!(para["content"], "Text Body deprecated. after.");
}

#[test]
fn footnote_body_allows_nested_inline_macro_brackets() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\nText footnote:[x span:requirement[shall not] y.] after.\n",
    );
    let mut footnotes = Vec::new();
    find_all_type(&core, "FootnoteElement", &mut footnotes);
    assert_eq!(footnotes.len(), 1, "footnotes: {core}");
    assert_eq!(footnotes[0]["content"], "x shall not y.");
    let child = find_type(&footnotes[0], "SpanElement");
    assert!(child.is_some(), "footnote keeps span child: {core}");
    let para = find_type(&core, "ParagraphBlock").expect("paragraph");
    assert_eq!(
        para["content"],
        "Text x span:requirement[shall not] y. after."
    );
}

#[test]
fn footnote_named_body_handles_macros_and_deprecated_word() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n|===\n| Cell footnote:deprecated_subfilters[The values were deprecated in PDF 2.0.] span:requirement[shall] be used. footnote:deprecated_subfilters[] |\n|===\n",
    );
    let mut footnotes = Vec::new();
    find_all_type(&core, "FootnoteElement", &mut footnotes);
    assert_eq!(footnotes.len(), 2, "footnotes: {core}");
    assert_eq!(
        footnotes[0]["content"],
        "The values were deprecated in PDF 2.0."
    );
    assert_eq!(footnotes[1]["target"], "deprecated_subfilters");
    assert_eq!(
        footnotes[1]["content"],
        "The values were deprecated in PDF 2.0."
    );
}

#[test]
fn multiline_table_cell_parses_nested_inline_markup_in_emphasis() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n[cols=\"1a\"]\n|===\na| (_Optional; meaningful only if *Cap* is span:pdf-keyword[true]; PDF 1.7_) An array that span:requirement[shall] be used.\n\nDefault value: `[ 0.0 0.0 ]`.\n|===\n",
    );
    let cell = find_type(&core, "TableCell").expect("table cell");
    let italic = find_type(cell, "ItalicElement").expect("italic");
    assert_eq!(
        italic["content"],
        "Optional; meaningful only if *Cap* is span:pdf-keyword[true]; PDF 1.7"
    );
    let mut bold = Vec::new();
    find_all_type(italic, "BoldElement", &mut bold);
    assert_eq!(bold.len(), 1, "nested bold inside italic: {italic}");
    assert_eq!(bold[0]["content"], "Cap");
    let span = find_type(italic, "SpanElement").expect("nested span inside italic");
    assert_eq!(span["content"], "true");
    let mut spans = Vec::new();
    find_all_type(cell, "SpanElement", &mut spans);
    assert!(spans.iter().any(|s| s["content"] == "shall"), "outer span: {cell}");

    let texts: Vec<&str> = cell["children"]
        .as_array()
        .expect("cell children")
        .iter()
        .filter(|child| child["type"] == "TextContent")
        .filter_map(|child| child["text"].as_str())
        .collect();
    assert!(
        texts.iter().any(|text| text.contains("be used. Default value:")),
        "cell text: {cell}"
    );
    assert!(
        texts.iter().all(|text| !text.contains('\n')),
        "cell text keeps no raw newline: {cell}"
    );
}

#[test]
fn italic_keeps_constrained_bold_adjacent_to_its_delimiters_literal() {
    let engine = engine();
    for (source, literal) in [
        ("_*foo* bar_", true),
        ("_bar *foo*_", true),
        ("_x *foo*_", true),
        ("_*(Note: OCEAN CHARTS ...)*_", true),
        ("_x *y* z_", false),
    ] {
        let core = parse(&engine, &format!("= T\n\n{source}\n"));
        let italic = find_type(&core, "ItalicElement").expect("italic");
        let mut bold = Vec::new();
        find_all_type(italic, "BoldElement", &mut bold);
        assert_eq!(
            !bold.is_empty(),
            !literal,
            "{source} bold nodes: {italic}"
        );
    }

    let mixed = parse(&engine, "= T\n\n_*foo* x *bar* y_\n");
    let italic = find_type(&mixed, "ItalicElement").expect("italic");
    let mut bold = Vec::new();
    find_all_type(italic, "BoldElement", &mut bold);
    assert_eq!(bold.len(), 1, "only the inner bold parses: {italic}");
    assert_eq!(bold[0]["content"], "bar");
    let children = italic["children"].as_array().expect("italic children");
    assert_eq!(children.len(), 3, "mixed children: {italic}");
    assert_eq!(children[0]["type"], "TextContent");
    assert_eq!(children[0]["text"], "*foo* x ");
    assert_eq!(children[1]["type"], "BoldElement");
    assert_eq!(children[1]["content"], "bar");
    assert_eq!(children[2]["type"], "TextContent");
    assert_eq!(children[2]["text"], " y");
}

#[test]
fn hard_break_continuation_line_stays_paragraph_text_in_multiline_cell() {
    let engine = engine();
    let core = parse(
        &engine,
        "= T\n\n[cols=\"4*\"]\n|===\n4+| NOTES: 1. \\* The scale bands may be varied to suit regional needs. +\n2. The blocks of numbers listed above include numbers already in use. +\n3. In the event of 4 digits not providing sufficient INT numbers for a region, a\n5th digit may be added at the unit end of the existing allocated 4 digit numbers.\nAlphabetical prefixes or suffixes should not be used.\n|===\n",
    );
    let cell = find_type(&core, "TableCell").expect("table cell");
    assert!(
        find_type(cell, "ListBlock").is_none(),
        "continuation line must not become a list: {cell}"
    );
    let mut breaks = Vec::new();
    find_all_type(cell, "HardLineBreakElement", &mut breaks);
    assert_eq!(breaks.len(), 2, "hard breaks: {cell}");
    let last = cell["children"]
        .as_array()
        .expect("cell children")
        .last()
        .expect("last child");
    assert_eq!(last["type"], "TextContent");
    let text = last["text"].as_str().expect("text");
    assert!(
        text.starts_with("3. In the event of 4 digits") &&
            text.contains(" a 5th digit may be added") &&
            !text.contains('\n'),
        "continuation text: {text:?}"
    );
}
