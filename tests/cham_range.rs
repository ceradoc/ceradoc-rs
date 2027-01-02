//! CHAM selection reference algebra (`@range:` targets, spec §08):
//! parser, serializer, CoreModel round-trip, validator and HTML rendering.

use ceradoc::{Engine, CHAM_ARTIFACT};

fn engine() -> Engine {
    Engine::new(CHAM_ARTIFACT).expect("CHAM engine loads")
}

fn base_source(annotations: &str) -> String {
    format!(
        "---\nid: 1\ntitle: T\ngenre: prose\n---\n\n第一段甲乙丙丁戊。\n\n第二段己庚辛壬癸。\n\n第三段子丑寅卯辰。\n\n## 注釋\n\n{annotations}\n"
    )
}

#[test]
fn parses_range_target_into_typed_selection() {
    let engine = engine();
    let src = base_source("@range:char:0:3-char:2:4 meaning [甲乙][說明]");
    let doc = engine.parse_cham(&src).unwrap();
    let target = &doc["sections"][0]["entries"][0]["target"];
    assert_eq!(target["type"], "range");
    assert_eq!(target["start_operand"]["ref"]["kind"], "char");
    assert_eq!(target["start_operand"]["ref"]["block"], 0);
    assert_eq!(target["start_operand"]["ref"]["offset"], 3);
    assert_eq!(target["end_operand"]["ref"]["kind"], "char");
    assert_eq!(target["end_operand"]["ref"]["block"], 2);
    assert_eq!(target["end_operand"]["ref"]["offset"], 4);
    assert!(target["start_operand"].get("edge").is_none());
}

#[test]
fn parses_edges_quote_hints_and_extensions() {
    let engine = engine();
    let src = base_source(concat!(
        "@range:marker:1.end-block:2.start meaning [x][y]\n\n",
        "@range:quote:1:[第二段] commentary [z][w]\n\n",
        "@range:x-page:3:end-block:1 meaning [q][r]\n\n",
        "@range:note:0:1 meaning [n][m]"
    ));
    let doc = engine.parse_cham(&src).unwrap();
    let entries = doc["sections"][0]["entries"].as_array().unwrap();
    assert_eq!(
        entries[0]["target"]["start_operand"]["edge"], "end",
        "{}",
        entries[0]["target"]
    );
    assert_eq!(entries[0]["target"]["start_operand"]["ref"]["kind"], "marker");
    assert_eq!(entries[0]["target"]["start_operand"]["ref"]["marker_id"], 1);
    assert_eq!(entries[0]["target"]["end_operand"]["edge"], "start");
    assert_eq!(entries[1]["target"]["start_operand"]["ref"]["kind"], "quote");
    assert_eq!(entries[1]["target"]["start_operand"]["ref"]["block"], 1);
    assert_eq!(entries[1]["target"]["start_operand"]["ref"]["quote"], "第二段");
    assert_eq!(
        entries[2]["target"]["start_operand"]["ref"]["extension_name"], "page"
    );
    assert_eq!(entries[2]["target"]["start_operand"]["ref"]["args"], "3:end");
    assert!(entries[2]["target"]["start_operand"].get("edge").is_none());
    assert_eq!(entries[2]["target"]["end_operand"]["ref"]["block"], 1);
    assert_eq!(entries[3]["target"]["start_operand"]["ref"]["kind"], "note");
    assert_eq!(entries[3]["target"]["start_operand"]["ref"]["section"], 0);
    assert_eq!(entries[3]["target"]["start_operand"]["ref"]["entry"], 1);
}

#[test]
fn serializes_range_targets_canonically_and_round_trips() {
    let engine = engine();
    let src = base_source("@range:block:02-block:05 meaning [全篇][說明]");
    let out = engine.to_cham(&src).unwrap();
    assert!(out.contains("@range:block:2-block:5"), "{out}");
    let doc = engine.parse_cham(&out).unwrap();
    let target = &doc["sections"][0]["entries"][0]["target"];
    assert_eq!(target["type"], "range");
    assert_eq!(target["start_operand"]["ref"]["block"], 2);
    assert_eq!(target["end_operand"]["ref"]["block"], 5);

    for line in [
        "@range:marker:1.end-block:2.start meaning [x][y]",
        "@range:line:1:0-char:1:2 commentary [x][y]",
        "@range:quote:[第二段] meaning [x][y]",
        "@range:section:1 meaning [x][y]",
        "@range:piece meaning [x][y]",
        "@range:title meaning [x][y]",
        "@range:note:0:0 meaning [x][y]",
        "@range:x-page:3.end-block:1 meaning [x][y]",
    ] {
        let src = base_source(line);
        let out = engine.to_cham(&src).unwrap();
        assert!(out.contains(line), "expected {line:?} in\n{out}");
        let reparsed = engine.to_cham(&out).unwrap();
        assert_eq!(out, reparsed);
    }
}

#[test]
fn legacy_verse_without_offset_is_whole_block() {
    let engine = engine();
    let src = base_source("@verse:1 meaning [全段][說明]");
    let doc = engine.parse_cham(&src).unwrap();
    let target = &doc["sections"][0]["entries"][0]["target"];
    assert_eq!(target["type"], "verse-all");
    assert_eq!(target["line"], 1);
    let out = engine.to_cham(&src).unwrap();
    assert!(out.contains("@v:1"), "{out}");
}

#[test]
fn range_target_survives_core_model_round_trip() {
    let engine = engine();
    let src = base_source("@range:char:0:3-char:2:4 meaning [甲乙][說明]");
    let core = engine.parse_cham_to_core(&src).unwrap();
    let span = &core["annotations"][0];
    assert_eq!(span["target"], "@range:char:0:3-char:2:4");
    let out = engine.serialize_core_to_cham(&core).unwrap();
    assert!(out.contains("@range:char:0:3-char:2:4"), "{out}");
    let reparsed = engine.parse_cham(&out).unwrap();
    let target = &reparsed["sections"][0]["entries"][0]["target"];
    assert_eq!(target["type"], "range");
    assert_eq!(target["start_operand"]["ref"]["kind"], "char");
    assert_eq!(target["end_operand"]["ref"]["offset"], 4);
}

fn code_messages(engine: &Engine, annotations: &str) -> Vec<(String, String)> {
    let src = base_source(annotations);
    let diagnostics = engine.validate_cham(&src).unwrap();
    diagnostics
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["code"].as_str().unwrap_or("").to_string(),
                d["message"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

#[test]
fn validator_accepts_valid_range_selections() {
    let engine = engine();
    let annotations = concat!(
        "@range:block:0-block:2 meaning [全篇][整體說明]\n\n",
        "@range:char:0:3-char:2:4 commentary [甲乙][說明]\n\n",
        "@range:quote:[第二段] meaning [第二段][說明]\n\n",
        "@range:piece meaning [x][y]"
    );
    let diagnostics = code_messages(&engine, annotations);
    let range_issues: Vec<_> = diagnostics
        .iter()
        .filter(|(code, _)| matches!(code.as_str(), "CHAM013" | "CHAM014" | "CHAM015" | "CHAM016"))
        .collect();
    assert!(range_issues.is_empty(), "{range_issues:?}");
}

#[test]
fn validator_reports_range_errors_with_codes() {
    let engine = engine();
    let cases: [(&str, &str, &str); 8] = [
        (
            "@range:block:2-block:1 meaning [a][b]",
            "CHAM015",
            "Range start is after range end",
        ),
        (
            "@range:char:0:2-char:0:2 meaning [a][b]",
            "CHAM015",
            "Range selection is empty",
        ),
        (
            "@range:char:0:2 meaning [a][b]",
            "CHAM015",
            "Range selection is empty",
        ),
        (
            "@range:block:9 meaning [a][b]",
            "CHAM014",
            "non-existent text block 9",
        ),
        (
            "@range:char:0:99 meaning [a][b]",
            "CHAM014",
            "out of range in block 0",
        ),
        (
            "@range:block:0-title meaning [a][b]",
            "CHAM016",
            "Range endpoints must both be in the text space",
        ),
        (
            "@range:note:0:9 meaning [a][b]",
            "CHAM014",
            "does not exist",
        ),
        (
            "@range:x-foo:1 meaning [a][b]",
            "CHAM013",
            "Unsupported extension reference",
        ),
    ];
    for (annotation, code, message) in cases {
        let diagnostics = code_messages(&engine, annotation);
        assert!(
            diagnostics
                .iter()
                .any(|(c, m)| c == code && m.contains(message)),
            "expected {code} containing {message:?} for {annotation:?}, got {diagnostics:?}"
        );
    }
}

#[test]
fn validator_reports_quote_and_surrogate_offset_errors() {
    let engine = engine();
    let diagnostics = code_messages(&engine, "@range:quote:[不存在] meaning [a][b]");
    assert!(diagnostics
        .iter()
        .any(|(c, m)| c == "CHAM014" && m.contains("not found")));

    let src = format!(
        "---\nid: 1\ntitle: T\ngenre: prose\n---\n\n甲𠀀乙。\n\n## 注釋\n\n@range:char:0:2-char:0:4 meaning [a][b]\n"
    );
    let diagnostics = engine.validate_cham(&src).unwrap();
    assert!(
        diagnostics.as_array().unwrap().iter().any(|d| {
            d["code"] == "CHAM014"
                && d["message"]
                    .as_str()
                    .unwrap()
                    .contains("surrogate pair")
        }),
        "{diagnostics}"
    );
}

#[test]
fn html_renders_multi_block_range_segments() {
    let engine = engine();
    let src = base_source("@range:char:0:3-char:2:4 meaning [甲乙][說明]");
    let html = engine.convert_cham_to_html(&src).unwrap();
    let count = html.matches("data-ann-ids=\"1\"").count();
    assert!(count >= 3, "expected three segment spans, got {count}:\n{html}");
    assert!(html.contains("甲乙丙丁戊。"), "{html}");
    assert!(html.contains("第二段己庚辛壬癸。"), "{html}");
    assert!(html.contains("第三段子"), "{html}");

    let src = base_source("@range:title meaning [題][解]");
    let html = engine.convert_cham_to_html(&src).unwrap();
    assert!(html.contains("data-ann-ids=\"1\""), "{html}");
}

#[test]
fn range_fixture_parse_matches_sealed_format_model_vector() {
    let engine = engine();
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/roundtrip/vectors/cham/format-model/ceradoc/spec/fixtures/cham/range-selection.cham"
    );
    let input = std::fs::read_to_string(format!("{root}.input")).unwrap();
    let expected: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(format!("{root}.json")).unwrap()).unwrap();
    let actual = engine.parse_cham(&input).unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn cham_annotations_reach_docx_and_oscal_outputs() {
    let engine = engine();
    let src = base_source("@range:block:0-block:2 meaning [全篇][整體說明]");
    let core = engine.parse_cham_to_core(&src).unwrap();

    let docx = engine.serialize_core_to_docx(&core).unwrap();
    assert_eq!(&docx[..2], b"PK");

    let oscal = engine.core_to_oscal(&core, "json", true, None).unwrap();
    assert!(oscal.contains("[注釋] meaning"), "{oscal}");
    assert!(oscal.contains("@range:block:0-block:2"), "{oscal}");
    assert!(oscal.contains("全篇: 整體說明"), "{oscal}");
}

#[test]
fn cham_annotations_reach_mirror_output() {
    let engine = engine();
    let src = concat!(
        "---\nid: 1\ntitle: T\ngenre: prose\n---\n\n",
        "第一段甲乙丙丁戊。\n\n第二段己庚辛壬癸。\n\n第三段子丑寅卯辰。\n\n",
        "## 注釋\n@contributor: A001\n@nature: zhu\n\n",
        "@range:block:0-block:2 meaning [全篇][整體說明]\n\n",
        "@title pron type:pinyin lang:cmn [題][tí]"
    ).to_string();
    let core = engine.parse_cham_to_core(&src).unwrap();
    let mirror = engine.core_to_mirror(&core).unwrap();
    let content = mirror["content"].as_array().unwrap();
    let sections: Vec<&serde_json::Value> = content
        .iter()
        .filter(|node| node["type"] == "annotation_section")
        .collect();
    assert_eq!(sections.len(), 1, "{mirror:#}");
    let section = sections[0];
    assert_eq!(section["attrs"]["name"], "注釋");
    assert_eq!(section["attrs"]["contributor"], "A001");
    assert_eq!(section["attrs"]["nature"], "zhu");
    let entries = section["content"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "{section:#}");
    assert_eq!(entries[0]["type"], "annotation");
    assert_eq!(entries[0]["attrs"]["target"], "@range:block:0-block:2");
    assert_eq!(entries[0]["attrs"]["kind"], "meaning");
    assert_eq!(entries[0]["attrs"]["headword"], "全篇");
    assert_eq!(entries[0]["attrs"]["value"], "整體說明");
    assert_eq!(entries[1]["attrs"]["target"], "@title");
    assert_eq!(entries[1]["attrs"]["params"][0]["key"], "type");
    assert_eq!(entries[1]["attrs"]["params"][0]["value"], "pinyin");
}
