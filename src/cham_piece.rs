//! CHAM piece-folder loading: the multi-file and part assembly rules of the
//! CHAM specification.
//!
//! * §10 multi-file mode: a piece folder holds `text.cham.md` (the primary
//!   document) plus secondary `*.cham.md` files whose frontmatter carries a
//!   `base` field. Secondary entries must reference markers defined by the
//!   primary text; all secondary annotation sections are merged into the
//!   primary document.
//! * §18 parts: `part-*.cham.md` files whose frontmatter carries a `part`
//!   number are collected into `parts`, sorted by part number.
//! * §04 inheritance: `contributors`, `date` and `genre` fall back to the
//!   nearest ancestor `book.yaml`.
//!
//! Native builds only (reads the filesystem); returns the merged CHAM
//! format-model JSON (`Document`).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::Engine;

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

fn array_items<'a>(v: &'a Value, key: &str) -> &'a [Value] {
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

fn non_empty_string(v: &Value, key: &str) -> bool {
    get(v, key)
        .and_then(Value::as_str)
        .map(|s| !s.is_empty())
        .unwrap_or(false)
}

/// Load a CHAM piece folder (primary text + secondary files + part files +
/// nearest-ancestor `book.yaml` defaults) into one merged format-model
/// document.
pub fn load_piece(dir: &Path) -> Result<Value, String> {
    load_piece_with(crate::cham_core::embedded_engine()?, dir)
}

/// Like [`load_piece`], through a caller-provided [`Engine`].
pub fn load_piece_with(engine: &Engine, dir: &Path) -> Result<Value, String> {
    let primary_path = dir.join("text.cham.md");
    if !primary_path.is_file() {
        return Err(format!(
            "missing text.cham.md in piece directory {}",
            dir.display()
        ));
    }
    let primary_source = fs::read_to_string(&primary_path)
        .map_err(|e| format!("read {}: {e}", primary_path.display()))?;
    let mut primary = engine.parse_cham(&primary_source)?;
    {
        let frontmatter = get(&primary, "frontmatter").unwrap_or(&Value::Null);
        if non_empty_string(frontmatter, "base") || get(frontmatter, "part").is_some() {
            return Err(format!(
                "{}: expected primary frontmatter in text.cham.md",
                primary_path.display()
            ));
        }
    }

    let marker_ids: Vec<i64> = array_items(&primary, "markers")
        .iter()
        .filter_map(|marker| int_field(marker, "id"))
        .collect();

    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| format!("read_dir {}: {e}", dir.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.ends_with(".cham.md"))
                .unwrap_or(false)
        })
        .collect();
    entries.sort();

    let mut merged_sections: Vec<Value> = array_items(&primary, "sections").to_vec();
    let mut parts: Vec<(i64, Value)> = Vec::new();

    for path in entries {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_string();
        if name == "text.cham.md" {
            continue;
        }
        let source =
            fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let doc = engine.parse_cham(&source)?;
        let frontmatter = get(&doc, "frontmatter").cloned().unwrap_or(Value::Null);
        let is_part_file = name.starts_with("part-") && get(&frontmatter, "part").is_some();
        if is_part_file {
            let order = int_field(&frontmatter, "part").unwrap_or(0);
            parts.push((order, doc));
            continue;
        }
        if !non_empty_string(&frontmatter, "base") {
            continue;
        }
        for section in array_items(&doc, "sections") {
            for entry in array_items(section, "entries") {
                if let Some(target) = get(entry, "target") {
                    if get(target, "type").and_then(Value::as_str) == Some("marker") {
                        if let Some(marker_id) = int_field(target, "marker_id") {
                            if !marker_ids.contains(&marker_id) {
                                return Err(format!(
                                    "Subordinate {name} references marker {{{marker_id}}} not in primary text"
                                ));
                            }
                        }
                    }
                }
            }
        }
        merged_sections.extend(array_items(&doc, "sections").iter().cloned());
    }

    if let Some(object) = primary.as_object_mut() {
        if !merged_sections.is_empty() {
            object.insert("sections".to_string(), Value::Array(merged_sections));
        }
        if !parts.is_empty() {
            parts.sort_by_key(|(order, _)| *order);
            object.insert(
                "parts".to_string(),
                Value::Array(parts.into_iter().map(|(_, doc)| doc).collect()),
            );
        }
    }

    apply_book_defaults(dir, &mut primary);
    Ok(primary)
}

/// Find the nearest ancestor `book.yaml` and apply its `contributors`,
/// `date` and `genre` to fields the primary frontmatter leaves unset (§04).
fn apply_book_defaults(dir: &Path, primary: &mut Value) {
    let Some(book_yaml) = find_book_yaml(dir) else {
        return;
    };
    let Ok(text) = fs::read_to_string(&book_yaml) else {
        return;
    };
    let Ok(Value::Object(book)) = crate::yaml::parse_yaml(&text) else {
        return;
    };
    let Some(Value::Object(frontmatter)) = primary
        .as_object_mut()
        .and_then(|object| object.get_mut("frontmatter"))
    else {
        return;
    };
    let is_unset = |frontmatter: &Map<String, Value>, key: &str| match frontmatter.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        _ => false,
    };
    for key in ["contributors", "genre", "date"] {
        if is_unset(frontmatter, key) {
            if let Some(value) = book.get(key) {
                if !matches!(value, Value::Null) {
                    frontmatter.insert(key.to_string(), value.clone());
                }
            }
        }
    }
}

fn find_book_yaml(dir: &Path) -> Option<PathBuf> {
    for ancestor in dir.ancestors() {
        let candidate = ancestor.join("book.yaml");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
