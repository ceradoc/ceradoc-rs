//! A table cell's wrapped paragraph: the AsciiDoc serializer must spell the
//! cell text the way Ruby's `Ceradoc::AsciiDoc::Serializer` does
//! (ceradoc/ceradoc-rs#44).
//!
//! Ruby's `Serializers::TableCell#to_adoc` passes single-string cell content
//! through `Ceradoc.strip_unicode`, whose `sub(/^\p{Zs}+/, '')` is
//! **line**-anchored: the first line that opens with a space separator loses
//! it. In a wrapped cell paragraph that is the first continuation line, and
//! only that one. Trimming the string's own edges instead keeps every
//! continuation line's indentation — the divergence this file pins shut.
//!
//! Raw strings are flush-left on purpose: a backslash-newline continuation
//! would eat the very indentation these fixtures are about.

use ceradoc::Engine;

fn engine() -> Engine {
    Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads")
}

const WRAPPED_CELL: &str = r#"[cols="2,3"]
|===
| Corpus | Status

| `ceradoc/spec/fixtures/`
| Not canonical, by design: these are parser inputs that exercise
  non-canonical spellings. For reStructuredText the formatter
  already agrees with the serializer output exactly
  (`fmt(x) == serialize(parse(x))`).
|===
"#;

// `Ceradoc::AsciiDoc::Serializer.serialize(FromCoreModel(core))` in Ruby:
// the first continuation line's two spaces are gone, the rest stay.
const WRAPPED_CELL_EXPECTED: &str = concat!(
    "\n\n",
    r#"|===
| Corpus | Status

| `ceradoc/spec/fixtures/` | Not canonical, by design: these are parser inputs that exercise
non-canonical spellings. For reStructuredText the formatter
  already agrees with the serializer output exactly
  (`fmt(x) == serialize(parse(x))`).
|===
"#
);

#[test]
fn table_cell_drops_the_first_continuation_lines_indentation() {
    let actual = engine().to_adoc(WRAPPED_CELL).expect("to_adoc");
    assert_eq!(actual, WRAPPED_CELL_EXPECTED);
}

#[test]
fn table_cell_keeps_the_later_continuation_lines_indentation() {
    let adoc = engine().to_adoc(WRAPPED_CELL).expect("to_adoc");
    // One `sub`, one line: the second and third continuation lines keep the
    // two spaces the source gave them.
    assert!(
        adoc.contains("\n  already agrees with the serializer output exactly\n  (`fmt"),
        "{adoc}"
    );
}

const PARAGRAPH_AND_LITERAL: &str = r#"A paragraph whose continuation line is indented
  keeps its leading whitespace outside a table.

[literal]
----
indented
  stays
----
"#;

// Ruby's serialization of the same input: the paragraph folds its
// continuation into the running line (indentation kept), and the literal
// block's lines are byte-identical. Neither goes through `strip_unicode`.
const PARAGRAPH_AND_LITERAL_EXPECTED: &str = concat!(
    "A paragraph whose continuation line is indented",
    "   keeps its leading whitespace outside a table.\n\n",
    r#"[source]
----
indented
  stays
----
"#,
    "\n"
);

#[test]
fn paragraph_and_literal_block_are_untouched() {
    let actual = engine().to_adoc(PARAGRAPH_AND_LITERAL).expect("to_adoc");
    assert_eq!(actual, PARAGRAPH_AND_LITERAL_EXPECTED);
}
