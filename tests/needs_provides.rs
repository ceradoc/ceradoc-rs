use serde_json::Value;

fn example_core() -> Value {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    let input = "== title\n\nusing an anchor like <<external-anchor>>, external <<bib,clause=123>>\n";
    engine.parse_to_core(input).expect("parse_to_core")
}

#[test]
fn needs_provides_view_matches_the_graph_example() {
    let core = example_core();
    let view = ceradoc::needs_provides(&core);
    let nodes = view["nodes"].as_array().expect("nodes array");
    let section = nodes
        .iter()
        .find(|node| node["id"] == "_title")
        .expect("section node entry");

    assert_eq!(
        section["needs"],
        serde_json::json!({
            "anchors": ["external-anchor"],
            "bib": [{"id": "bib", "clause": "123"}]
        })
    );
    assert_eq!(
        section["provides"],
        serde_json::json!({
            "clause": [{"id": "title", "clause": "_title"}]
        })
    );

    let single = ceradoc::node_needs_provides(&core["children"][0]);
    assert_eq!(single["id"], "_title");
    assert_eq!(single["needs"], section["needs"]);
    assert_eq!(single["provides"], section["provides"]);
}

#[test]
fn xref_args_are_structured_and_classify_citations() {
    let core = example_core();
    let paragraph = &core["children"][0]["children"][0];
    let xrefs: Vec<&Value> = paragraph["children"]
        .as_array()
        .expect("inline children")
        .iter()
        .filter(|child| child["type"] == "CrossReferenceElement")
        .collect();
    assert_eq!(xrefs.len(), 2);

    let anchor = xrefs[0];
    assert_eq!(anchor["content"], "external-anchor");
    assert_eq!(anchor["edges"][0]["kind"], "navigation");
    assert_eq!(anchor["edges"][0]["address"]["target"], "external-anchor");

    let bib = xrefs[1];
    assert!(bib.get("content").is_none(), "locator is not display text");
    assert_eq!(
        bib["reference_args"],
        serde_json::json!([
            {"type": "ReferenceArg", "name": "clause", "value": "123"}
        ])
    );
    assert_eq!(bib["edges"][0]["kind"], "citation");
    assert_eq!(bib["edges"][0]["address"]["scheme"], "anchor");
    assert_eq!(bib["edges"][0]["address"]["target"], "bib");
    assert_eq!(bib["edges"][0]["address"]["fragment"], "123");
    assert_eq!(bib["edges"][0]["options"]["type"], "CitationOptions");
}

#[test]
fn xref_args_round_trip_through_asciidoc() {
    let engine = ceradoc::Engine::new(ceradoc::ADOC_ARTIFACT).expect("engine loads");
    for input in [
        "see <<ISO7301,clause=3.1>> and <<ref13, fn>> and <<plain>>\n",
        "see <<ISO20483,annex=C;and!table=C.1>>\n",
        "see <<ISO7301,Table 1>>\n",
    ] {
        let core = engine.parse_to_core(input).expect("parse_to_core");
        let serialized = engine.serialize_core_to_adoc(&core).expect("serialize");
        assert!(
            serialized.contains(input.trim()),
            "xref args must round-trip: input {input:?} got {serialized:?}"
        );
    }
}

#[test]
fn markdown_xref_derives_a_navigation_edge() {
    let model = serde_json::json!({
        "model": "CrossReference",
        "attributes": [],
        "text": "see anchor",
        "target": "#anchor"
    });
    let core = ceradoc::md_to_core(&model).expect("md_to_core");
    assert_eq!(core["type"], "CrossReferenceElement");
    assert_eq!(core["target"], "#anchor");
    assert_eq!(core["edges"][0]["kind"], "navigation");
    assert_eq!(core["edges"][0]["address"]["scheme"], "anchor");
    assert_eq!(core["edges"][0]["address"]["target"], "anchor");

    let view = ceradoc::node_needs_provides(&core);
    assert_eq!(view["needs"]["anchors"], serde_json::json!(["anchor"]));
}
