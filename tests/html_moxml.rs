#![cfg(not(target_os = "windows"))]

use serde_json::json;

#[test]
fn core_to_html_uses_moxml_and_leptris() {
    let core = json!({
        "type": "DocumentElement",
        "title": "Title",
        "children": [
            {
                "type": "SectionElement",
                "title": "Scope",
                "level": 1,
                "children": [
                    {
                        "type": "ParagraphBlock",
                        "content": "Hello world.",
                        "children": [
                            {"type": "TextContent", "text": "Hello "},
                            {
                                "type": "BoldElement",
                                "children": [{"type": "TextContent", "text": "world"}]
                            },
                            {"type": "TextContent", "text": "."}
                        ]
                    },
                    {
                        "type": "SourceBlock",
                        "language": "ruby",
                        "content": "puts 1"
                    }
                ]
            }
        ]
    });
    let html = ceradoc::html::core_to_html(&core).expect("core_to_html");
    assert!(html.starts_with("<html lang=\"en\">"), "{html}");
    assert!(html.contains("<title>Title</title>"), "{html}");
    assert!(html.contains("<h2>Scope</h2>"), "{html}");
    assert!(html.contains("<strong>world</strong>"), "{html}");
    assert!(
        html.contains("<pre><code data-lang=\"ruby\">puts 1</code></pre>"),
        "{html}"
    );
}

#[test]
fn html_to_core_uses_moxml_and_leptris() {
    // The Ruby HTML lane's shape: a leading h1 is lifted to the document
    // title, inline runs are TextElement nodes (flat `content` plus a
    // `nested_elements` subtree for styled runs), and list items carry
    // `children`.
    let core = ceradoc::html::html_to_core(
        "<h1>Title</h1><p>Hello <strong>world</strong>.</p><ul><li>one</li><li>two</li></ul>",
    )
    .expect("html_to_core");
    assert_eq!(core["type"], "DocumentElement");
    assert_eq!(core["title"], "Title");
    let children = core["children"].as_array().expect("children");
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["type"], "ParagraphBlock");
    assert_eq!(children[0]["children"][0]["type"], "TextElement");
    assert_eq!(children[0]["children"][0]["content"], "Hello ");
    assert_eq!(children[0]["children"][1]["type"], "BoldElement");
    assert_eq!(children[0]["children"][1]["content"], "world");
    assert_eq!(
        children[0]["children"][1]["nested_elements"][0],
        json!({"type": "TextElement", "children": [], "content": "world"})
    );
    assert_eq!(children[1]["type"], "ListBlock");
    assert_eq!(children[1]["marker_type"], "unordered");
    assert_eq!(children[1]["items"].as_array().unwrap().len(), 2);
    assert_eq!(children[1]["items"][0]["children"][0]["content"], "one");
}

#[test]
fn html_to_core_matches_the_ruby_lane_for_every_construct() {
    // The sealed-corpus shapes (ceradoc-ruby roundtrip/corpus/html): headings,
    // paragraph inline markup, links with derived edges, lists, preformatted
    // code, tables and blockquotes.
    let core = ceradoc::html::html_to_core(
        "<h1>Release Notes</h1>\n<h2>Scope</h2>\n<p>This release covers the <strong>engine</strong> and the <em>bindings</em>.</p>\n<h3>Details</h3>\n<p>Run <code>cargo test</code> and see <a href=\"https://example.com/docs\">the docs</a>.</p>\n",
    )
    .expect("html_to_core");
    assert_eq!(core["title"], "Release Notes");
    let children = core["children"].as_array().unwrap();
    assert_eq!(children[0]["type"], "SectionElement");
    assert_eq!(children[0]["id"], "scope");
    assert_eq!(children[0]["level"], 1);
    assert_eq!(children[0]["children"], json!([]));
    assert_eq!(children[2]["id"], "details");
    assert_eq!(children[2]["level"], 2);
    let link = &children[3]["children"][3];
    assert_eq!(link["type"], "LinkElement");
    assert_eq!(link["target"], "https://example.com/docs");
    assert_eq!(link["content"], "the docs");
    assert_eq!(
        link["edges"],
        json!([{
            "kind": "link",
            "address": {"scheme": "url", "target": "https://example.com/docs"},
            "label": "the docs",
            "options": {"type": "LinkOptions"}
        }])
    );

    let table = ceradoc::html::html_to_core(
        "<h2>Values</h2>\n<table><tr><th>Name</th><th>Value</th></tr><tr><td>alpha</td><td>1</td></tr></table>\n",
    )
    .expect("html_to_core");
    let rows = table["children"][1]["rows"].as_array().unwrap();
    assert_eq!(rows[0]["header"], true);
    assert_eq!(rows[0]["cells"][0]["header"], true);
    assert_eq!(rows[0]["cells"][0]["content"], "Name");
    assert_eq!(rows[1]["header"], false);
    assert_eq!(rows[1]["cells"][1]["header"], false);

    let quote = ceradoc::html::html_to_core(
        "<h2>Notes</h2>\n<blockquote><p>A quoted remark.</p></blockquote>\n",
    )
    .expect("html_to_core");
    assert_eq!(quote["children"][1]["type"], "QuoteBlock");
    assert_eq!(quote["children"][1]["children"][0]["type"], "ParagraphBlock");

    let code = ceradoc::html::html_to_core("<h2>Code</h2>\n<pre>puts 1</pre>\n")
        .expect("html_to_core");
    assert_eq!(code["children"][1]["type"], "LiteralBlock");
    assert_eq!(code["children"][1]["content"], "puts 1");
}

#[test]
fn engine_converters_route_html_through_moxml() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine");
    let html = engine
        .convert_asciidoc_to_html("= Title\n\n== Scope\n\nHello *world*.\n")
        .expect("adoc -> html");
    assert!(html.contains("<h1>Title</h1>"), "{html}");
    assert!(html.contains("<h2>Scope</h2>"), "{html}");
    assert!(html.contains("<strong>world</strong>"), "{html}");

    let md_html = engine
        .convert_markdown_to_html("# Title\n\n## Scope\n\nHello **world**.\n")
        .expect("md -> html");
    assert!(md_html.contains("<h1>Title</h1>"), "{md_html}");
    assert!(md_html.contains("<strong>world</strong>"), "{md_html}");

    // Every other lane routes through the same hub -> HTML serializer.
    let selagraph = ceradoc::Engine::new(ceradoc::SELAGRAPH_ARTIFACT).expect("engine");
    let selagraph_html = selagraph
        .convert_selagraph_to_html("= Title\n\nHello world.\n")
        .expect("selagraph -> html");
    assert!(selagraph_html.contains("Hello world"), "{selagraph_html}");

    let latex = ceradoc::Engine::new(ceradoc::LATEX_ARTIFACT).expect("engine");
    let latex_html = latex
        .convert_latex_to_html(
            "\\documentclass{article}\n\\begin{document}\n\nHello world.\n\\end{document}\n",
        )
        .expect("latex -> html");
    assert!(latex_html.contains("Hello world"), "{latex_html}");

    let rst = ceradoc::Engine::new(ceradoc::RST_ARTIFACT).expect("engine");
    let rst_html = rst
        .convert_rst_to_html("Title\n=====\n\nHello world.\n")
        .expect("rst -> html");
    assert!(rst_html.contains("Hello world"), "{rst_html}");

    let cham = ceradoc::Engine::new(ceradoc::CHAM_ARTIFACT).expect("engine");
    let cham_html = cham
        .convert_cham_to_html("Just text\n")
        .expect("cham -> html");
    assert!(cham_html.contains("Just text"), "{cham_html}");
}
