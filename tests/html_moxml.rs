#![cfg(all(not(target_arch = "wasm32"), not(target_os = "windows")))]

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
    let core = ceradoc::html::html_to_core(
        "<h1>Title</h1><p>Hello <strong>world</strong>.</p><ul><li>one</li><li>two</li></ul>",
    )
    .expect("html_to_core");
    assert_eq!(core["type"], "DocumentElement");
    let children = core["children"].as_array().expect("children");
    assert_eq!(children[0]["type"], "SectionElement");
    assert_eq!(children[0]["title"], "Title");
    assert_eq!(children[1]["type"], "ParagraphBlock");
    assert_eq!(children[1]["children"][1]["type"], "BoldElement");
    assert_eq!(children[2]["type"], "ListBlock");
    assert_eq!(children[2]["items"].as_array().unwrap().len(), 2);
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
}
