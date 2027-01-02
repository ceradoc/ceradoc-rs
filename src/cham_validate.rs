//! CHAM format-level validation (port of the Ruby
//! `Ceradoc::Cham::Validator`): CHAM001–CHAM012 diagnostics over a parsed
//! CHAM format-model document (the JSON produced by `parse_cham`).

use serde_json::{Map, Value};

const ROLES: [&str; 5] = ["author", "editor", "annotator", "translator", "commentator"];
const NATURES: [&str; 17] = [
    "zhuan",
    "gu",
    "zhu",
    "zhangju",
    "jian",
    "jijie",
    "jizhu",
    "shu",
    "zhengyi",
    "yinyi",
    "kaozheng",
    "pingdian",
    "commentary",
    "translation",
    "annotation",
    "exegesis",
    "notes",
];
const GENRES: [&str; 4] = ["poetry", "prose", "mixed", "drama"];

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn str_field(v: &Value, key: &str) -> String {
    match get(v, key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

fn array_field<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    get(v, key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn int_field(v: &Value, key: &str) -> Option<i64> {
    match get(v, key) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
}

fn diagnostic(
    code: &str,
    message: &str,
    anchor: &str,
    line: Option<i64>,
    column: Option<i64>,
    severity: &str,
) -> Value {
    let mut map = Map::new();
    map.insert("code".to_string(), Value::String(code.to_string()));
    map.insert("anchor".to_string(), Value::String(anchor.to_string()));
    if let Some(line) = line {
        map.insert("line".to_string(), Value::Number(line.into()));
    }
    if let Some(column) = column {
        map.insert("column".to_string(), Value::Number(column.into()));
    }
    map.insert("severity".to_string(), Value::String(severity.to_string()));
    map.insert("message".to_string(), Value::String(message.to_string()));
    Value::Object(map)
}

/// Validate a CHAM format-model document (the wire JSON of
/// `Engine::parse_cham`). Returns the diagnostic array in the same shape as
/// the parser diagnostics (`code`, `anchor`, `line`, `column`, `severity`,
/// `message`).
pub fn validate_cham(format_model: &Value) -> Vec<Value> {
    let mut diagnostics: Vec<Value> = array_field(format_model, "diagnostics").to_vec();
    let anchor = str_field(
        get(format_model, "frontmatter").unwrap_or(&Value::Null),
        "id",
    );
    let anchor = if anchor.is_empty() {
        "cham".to_string()
    } else {
        anchor
    };
    validate_frontmatter(format_model, &anchor, &mut diagnostics);
    validate_markers(format_model, &anchor, &mut diagnostics);
    validate_annotations(format_model, &anchor, &mut diagnostics);
    diagnostics
}

fn validate_frontmatter(format_model: &Value, anchor: &str, diagnostics: &mut Vec<Value>) {
    let Some(frontmatter) = get(format_model, "frontmatter").filter(|v| !v.is_null()) else {
        diagnostics.push(diagnostic(
            "CHAM001",
            "missing CHAM frontmatter",
            anchor,
            None,
            None,
            "error",
        ));
        return;
    };
    let doc_type = if get(frontmatter, "base").is_some() {
        "secondary"
    } else if get(frontmatter, "part").is_some() {
        "part"
    } else {
        "primary"
    };
    match doc_type {
        "primary" => {
            if str_field(frontmatter, "title").is_empty() {
                diagnostics.push(diagnostic(
                    "CHAM001",
                    "primary CHAM frontmatter missing title",
                    anchor,
                    None,
                    None,
                    "error",
                ));
            }
            if str_field(frontmatter, "id").is_empty() {
                diagnostics.push(diagnostic(
                    "CHAM001",
                    "primary CHAM frontmatter missing id",
                    anchor,
                    None,
                    None,
                    "error",
                ));
            }
            let genre = str_field(frontmatter, "genre");
            if !genre.is_empty() && !GENRES.contains(&genre.as_str()) {
                diagnostics.push(diagnostic(
                    "CHAM002",
                    &format!("unknown CHAM genre {genre:?}"),
                    anchor,
                    None,
                    None,
                    "warning",
                ));
            }
            for contributor in array_field(frontmatter, "contributors") {
                let role = str_field(contributor, "role");
                if !role.is_empty() && !ROLES.contains(&role.as_str()) {
                    diagnostics.push(diagnostic(
                        "CHAM002",
                        &format!("unknown contributor role {role:?}"),
                        anchor,
                        None,
                        None,
                        "warning",
                    ));
                }
            }
        }
        "secondary" => {
            if str_field(frontmatter, "base").is_empty() {
                diagnostics.push(diagnostic(
                    "CHAM001",
                    "secondary CHAM frontmatter missing base",
                    anchor,
                    None,
                    None,
                    "error",
                ));
            }
            if str_field(frontmatter, "contributor").is_empty() {
                diagnostics.push(diagnostic(
                    "CHAM002",
                    "secondary CHAM frontmatter missing contributor",
                    anchor,
                    None,
                    None,
                    "warning",
                ));
            }
            if str_field(frontmatter, "role").is_empty() {
                diagnostics.push(diagnostic(
                    "CHAM002",
                    "secondary CHAM frontmatter missing role",
                    anchor,
                    None,
                    None,
                    "warning",
                ));
            }
            let role = str_field(frontmatter, "role");
            if !role.is_empty() && !ROLES.contains(&role.as_str()) {
                diagnostics.push(diagnostic(
                    "CHAM002",
                    &format!("unknown contributor role {role:?}"),
                    anchor,
                    None,
                    None,
                    "warning",
                ));
            }
            let nature = str_field(frontmatter, "nature");
            if !nature.is_empty() && !NATURES.contains(&nature.as_str()) {
                diagnostics.push(diagnostic(
                    "CHAM004",
                    &format!("unknown annotation nature {nature:?}"),
                    anchor,
                    None,
                    None,
                    "warning",
                ));
            }
        }
        "part" => {
            let part = int_field(frontmatter, "part");
            if !matches!(part, Some(n) if n >= 1) {
                diagnostics.push(diagnostic(
                    "CHAM001",
                    "part CHAM frontmatter missing required field: part (positive integer)",
                    anchor,
                    None,
                    None,
                    "error",
                ));
            }
        }
        _ => {}
    }
}

fn utf16_slice(text: &str, offset: i64, length: i64) -> String {
    if length <= 0 || offset < 0 {
        return String::new();
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = (offset as usize).min(units.len());
    let end = ((offset + length) as usize).min(units.len());
    String::from_utf16_lossy(&units[start..end])
}

fn validate_markers(format_model: &Value, anchor: &str, diagnostics: &mut Vec<Value>) {
    let markers = array_field(format_model, "markers");
    let blocks = array_field(format_model, "text_blocks");
    let mut seen: Vec<i64> = Vec::new();
    for marker in markers {
        let Some(id) = int_field(marker, "id") else {
            continue;
        };
        let line = int_field(marker, "line");
        let column = int_field(marker, "column");
        if seen.contains(&id) {
            diagnostics.push(diagnostic(
                "CHAM003",
                &format!("duplicate CHAM marker ID {id}"),
                anchor,
                line,
                column,
                "error",
            ));
        }
        seen.push(id);
        let length = int_field(marker, "length").unwrap_or(0);
        if length <= 0 {
            continue;
        }
        let Some(block) = int_field(marker, "block_index").and_then(|index| blocks.get(index as usize))
        else {
            continue;
        };
        let Some(expected) = get(marker, "text").filter(|v| !v.is_null()) else {
            continue;
        };
        let expected = expected.as_str().unwrap_or("").to_string();
        let actual = utf16_slice(
            &str_field(block, "text"),
            int_field(marker, "offset").unwrap_or(0),
            length,
        );
        if actual != expected {
            diagnostics.push(diagnostic(
                "CHAM003",
                &format!(
                    "marker {id} text mismatch: expected {expected:?}, got {actual:?}"
                ),
                anchor,
                line,
                column,
                "error",
            ));
        }
    }

    // CHAM012: warn on gaps between consecutive marker IDs (sorted, unique).
    let mut ids: Vec<i64> = seen.clone();
    ids.sort_unstable();
    ids.dedup();
    for pair in ids.windows(2) {
        let (previous_id, next_id) = (pair[0], pair[1]);
        if next_id == previous_id + 1 {
            continue;
        }
        let marker = markers
            .iter()
            .find(|m| int_field(m, "id") == Some(next_id));
        diagnostics.push(diagnostic(
            "CHAM012",
            &format!("Non-sequential marker numbering: {previous_id} → {next_id} (gap detected)"),
            anchor,
            marker.and_then(|m| int_field(m, "line")),
            marker.and_then(|m| int_field(m, "column")),
            "warning",
        ));
    }
}

fn validate_annotations(format_model: &Value, anchor: &str, diagnostics: &mut Vec<Value>) {
    let marker_ids: Vec<i64> = array_field(format_model, "markers")
        .iter()
        .filter_map(|marker| int_field(marker, "id"))
        .collect();
    let selection_context = selection_context(format_model);
    for section in array_field(format_model, "sections") {
        let section_line = int_field(section, "line");
        let section_column = int_field(section, "column");
        if let Some(meta) = get(section, "meta") {
            let nature = str_field(meta, "nature");
            if !nature.is_empty() && !NATURES.contains(&nature.as_str()) {
                diagnostics.push(diagnostic(
                    "CHAM004",
                    &format!("unknown annotation nature {nature:?}"),
                    anchor,
                    section_line,
                    section_column,
                    "warning",
                ));
            }
        }
        for entry in array_field(section, "entries") {
            let line = int_field(entry, "line");
            let column = int_field(entry, "column");
            if let Some(target) = get(entry, "target") {
                let target_type = str_field(target, "type");
                if target_type == "marker" {
                    if let Some(marker_id) = int_field(target, "marker_id") {
                        if !marker_ids.contains(&marker_id) {
                            diagnostics.push(diagnostic(
                                "CHAM005",
                                &format!(
                                    "annotation references missing marker {{{marker_id}}}"
                                ),
                                anchor,
                                line,
                                column,
                                "error",
                            ));
                        }
                    }
                }
                if target_type == "range" {
                    match crate::cham_target::range_selection_from_target(target) {
                        Some(selection) => {
                            if let Err(error) =
                                crate::cham_selection::resolve_range(&selection_context, &selection)
                            {
                                diagnostics.push(diagnostic(
                                    error.code, &error.message, anchor, line, column, "error",
                                ));
                            }
                        }
                        None => diagnostics.push(diagnostic(
                            "CHAM013",
                            "malformed CHAM range target",
                            anchor,
                            line,
                            column,
                            "error",
                        )),
                    }
                }
            }
            if str_field(entry, "kind").is_empty() {
                diagnostics.push(diagnostic(
                    "CHAM006",
                    "annotation entry missing kind",
                    anchor,
                    line,
                    column,
                    "error",
                ));
            }
        }
    }
}

fn selection_context(format_model: &Value) -> crate::cham_selection::SelectionContext {
    use crate::cham_selection::{
        SelectionBlock, SelectionContext, SelectionMarker, SelectionTextSection,
    };
    let blocks = array_field(format_model, "text_blocks")
        .iter()
        .map(|block| SelectionBlock {
            text: str_field(block, "text"),
            display: str_field(block, "display"),
        })
        .collect();
    let markers = array_field(format_model, "markers")
        .iter()
        .filter_map(|marker| {
            Some(SelectionMarker {
                id: int_field(marker, "id")?,
                block_index: int_field(marker, "block_index")?,
                offset: int_field(marker, "offset")?,
                length: int_field(marker, "length")?,
            })
        })
        .collect();
    let text_sections = array_field(format_model, "text_sections")
        .iter()
        .filter_map(|section| {
            Some(SelectionTextSection {
                index: int_field(section, "index")?,
                start_block: int_field(section, "start_block")?,
                end_block: int_field(section, "end_block")?,
            })
        })
        .collect();
    let section_entry_counts = array_field(format_model, "sections")
        .iter()
        .map(|section| array_field(section, "entries").len())
        .collect();
    SelectionContext {
        blocks,
        markers,
        text_sections,
        section_entry_counts,
    }
}
