//! CoreModel -> Mirror serialization parity (#31): the Rust port of Ruby
//! `Ceradoc::Mirror.transform(core)` reproduces the Ruby Mirror node wire
//! JSON exactly for the edge-case corpus inputs (the mirror vectors sealed
//! in ceradoc-ruby).

use serde_json::Value;

fn asciidoc_engine() -> ceradoc::Engine {
    ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine")
}

fn assert_mirror(name: &str, core: &Value, expected: &str) {
    let actual = ceradoc::mirror::core_to_mirror(core).expect("core_to_mirror");
    let want: Value = serde_json::from_str(expected).expect("expected json");
    if want != actual {
        let diff = ceradoc::conformance::first_difference(&want, &actual);
        panic!("{name}: mirror diverges: {diff:?}");
    }
}

#[test]
fn mirror_matches_the_ruby_lane_for_asciidoc_edge_cases() {
    let engine = asciidoc_engine();
    let cases: Vec<(&str, &str, &str)> = vec![
        (r####"paragraph-no-trailing-newline"####, r####"Just text"####, r####"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Just text"}]}]}"####),
        (r####"nested-sections"####, r####"= T

== A

=== B

==== C

text
"####, r####"{"type":"doc","content":[{"type":"floating_title","attrs":{"id":"_t","title":"T","level":0}},{"type":"section","content":[{"type":"section","content":[{"type":"section","content":[{"type":"paragraph","content":[{"type":"text","text":"text"}]}],"attrs":{"title":"C","id":"_a_b_c","level":3,"document_profile":"clause"}}],"attrs":{"title":"B","id":"_a_b","level":2,"document_profile":"clause"}}],"attrs":{"title":"A","id":"_a","level":1,"document_profile":"clause"}}],"attrs":{"title":"T"}}"####),
        (r####"inline-markup"####, r####"Some *bold*, _italic_, `mono`, and ^sup^ ~sub~.
"####, r####"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Some "},{"type":"text","marks":[{"type":"strong"}],"text":"bold"},{"type":"text","text":", "},{"type":"text","marks":[{"type":"emphasis"}],"text":"italic"},{"type":"text","text":", "},{"type":"text","marks":[{"type":"code"}],"text":"mono"},{"type":"text","text":", and "},{"type":"text","marks":[{"type":"superscript"}],"text":"sup"},{"type":"text","text":" "},{"type":"text","marks":[{"type":"subscript"}],"text":"sub"},{"type":"text","text":"."}]}]}"####),
        (r####"nested-unordered"####, r####"* a
** b
*** c
* d
"####, r####"{"type":"doc","content":[{"type":"bullet_list","content":[{"type":"list_item","content":[{"type":"text","text":"a"},{"type":"bullet_list","content":[{"type":"list_item","content":[{"type":"text","text":"b"},{"type":"bullet_list","content":[{"type":"list_item","content":[{"type":"text","text":"c"}],"attrs":{"marker":"***"}}]}],"attrs":{"marker":"**"}}]}],"attrs":{"marker":"*"}},{"type":"list_item","content":[{"type":"text","text":"d"}],"attrs":{"marker":"*"}}]}]}"####),
        (r####"listing-block"####, r####"[source,ruby]
----
puts 1
----
"####, r####"{"type":"doc","content":[{"type":"sourcecode","content":[{"type":"text","text":"puts 1"}],"attrs":{"language":"ruby"}}]}"####),
        (r####"table"####, r####"|===
|a |b

|1 |2
|===
"####, r####"{"type":"doc","content":[{"type":"table","content":[{"type":"table_head","content":[{"type":"table_row","content":[{"type":"table_cell","content":[{"type":"text","text":"a"}]},{"type":"table_cell","content":[{"type":"text","text":"b"}]}],"attrs":{"header":true}}]},{"type":"table_body","content":[{"type":"table_row","content":[{"type":"table_cell","content":[{"type":"text","text":"1"}]},{"type":"table_cell","content":[{"type":"text","text":"2"}]}]}]}]}]}"####),
        (r####"admonition"####, r####"NOTE: be careful
"####, r####"{"type":"doc","content":[{"type":"admonition","content":[{"type":"paragraph","content":[{"type":"text","text":"be careful"}]}],"attrs":{"type":"NOTE","document_profile":"note"}}]}"####),
        (r####"definition-list"####, r####"term:: definition
other:: more
"####, r####"{"type":"doc","content":[{"type":"dl","content":[{"type":"dt","content":[{"type":"text","text":"term"}]},{"type":"dd","content":[{"type":"text","text":"definition"}]},{"type":"dt","content":[{"type":"text","text":"other"}]},{"type":"dd","content":[{"type":"text","text":"more"}]}]}]}"####),
        (r####"link-and-xref"####, r####"https://example.com[Example] and <<anchor,text>>.
"####, r####"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","marks":[{"type":"link","attrs":{"href":"https://example.com"}}],"text":"Example"},{"type":"text","text":" and "},{"type":"text","marks":[{"type":"xref","attrs":{"target":"anchor","resolved":"text"}}],"text":"text"},{"type":"text","text":"."}]}]}"####),
        (r####"title-only"####, r####"= Title
"####, r####"{"type":"doc","content":[{"type":"floating_title","attrs":{"id":"_title","title":"Title","level":0}}],"attrs":{"title":"Title"}}"####),
    ];
    for (name, text, expected) in cases {
        let core = engine.parse_to_core(text).expect("parse_to_core");
        assert_mirror(name, &core, expected);
    }
}

#[test]
fn mirror_matches_the_ruby_lane_for_markdown_edge_cases() {
    let engine = asciidoc_engine();
    let cases: Vec<(&str, &str, &str)> = vec![
        (r####"paragraph-no-trailing-newline"####, r####"Just text"####, r####"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Just text"}]}]}"####),
        (r####"emphasis-markers"####, r####"*a* _b_ **c** __d__ `e`
"####, r####"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","marks":[{"type":"emphasis"}],"text":"a"},{"type":"text","text":" "},{"type":"text","marks":[{"type":"emphasis"}],"text":"b"},{"type":"text","text":" "},{"type":"text","marks":[{"type":"strong"}],"text":"c"},{"type":"text","text":" "},{"type":"text","marks":[{"type":"strong"}],"text":"d"},{"type":"text","text":" "},{"type":"text","marks":[{"type":"code"}],"text":"e"}]}]}"####),
        (r####"fenced-code"####, r####"```ruby
puts 1
```
"####, r####"{"type":"doc","content":[{"type":"sourcecode","content":[{"type":"text","text":"puts 1"}],"attrs":{"language":"ruby"}}]}"####),
        (r####"blockquote"####, r####"> quoted
> more
"####, r####"{"type":"doc","content":[{"type":"quote","content":[{"type":"text","text":"quoted\nmore"}]}]}"####),
        (r####"table"####, r####"| a | b |
|---|---|
| 1 | 2 |
"####, r####"{"type":"doc","content":[{"type":"table","content":[{"type":"table_head","content":[{"type":"table_row","content":[{"type":"table_cell","content":[{"type":"text","text":"a"}],"attrs":{"header":true}},{"type":"table_cell","content":[{"type":"text","text":"b"}],"attrs":{"header":true}}],"attrs":{"header":true}}]},{"type":"table_body","content":[{"type":"table_row","content":[{"type":"table_cell","content":[{"type":"text","text":"1"}]},{"type":"table_cell","content":[{"type":"text","text":"2"}]}]}]}]}]}"####),
        (r####"link-and-image"####, r####"[t](https://example.com "title") ![alt](x.png)
"####, r####"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","marks":[{"type":"link","attrs":{"href":"https://example.com \"title\""}}],"text":"t"},{"type":"text","text":" "},{"type":"image","attrs":{"src":"x.png","alt":"alt","inline":false}}]}]}"####),
        (r####"hard-break"####, r####"line one  
line two
"####, r####"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"line one  "},{"type":"text","text":"\n"},{"type":"text","text":"line two"}]}]}"####),
    ];
    for (name, text, expected) in cases {
        let core = engine.parse_markdown_to_core(text).expect("parse_markdown_to_core");
        assert_mirror(name, &core, expected);
    }
}
