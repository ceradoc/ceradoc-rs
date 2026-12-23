//! Runtime-neutral needs/provides view over a CoreModel hub JSON tree.
//!
//! - `needs` — what a node references: `anchors` (anchor navigation
//!   targets) and `bib` (citation targets with an optional clause
//!   locator).
//! - `provides` — what a node anchors: `clause` entries pairing the
//!   canonical id with the document-local ordered key (the node id).
//!
//! The document-level view returns `{ "nodes": [...] }` in document
//! order; each entry carries the node id and the needs aggregated over
//! that node's subtree.

use serde_json::{Map, Value};

/// Document-level needs/provides view: `{ "nodes": [ {id, needs, provides} ] }`.
pub fn needs_provides(core: &Value) -> Value {
    let mut nodes: Vec<Value> = Vec::new();
    collect_nodes(core, &mut nodes);
    let mut out = Map::new();
    out.insert("nodes".to_string(), Value::Array(nodes));
    Value::Object(out)
}

/// Single-node view: `{id?, needs, provides}` for the node's subtree.
pub fn node_needs_provides(node: &Value) -> Value {
    let mut entry = Map::new();
    if let Some(id) = node_id(node) {
        entry.insert("id".to_string(), Value::String(id.clone()));
        entry.insert("needs".to_string(), needs_value(subtree_needs(node)));
        entry.insert("provides".to_string(), provides_value(&id));
    } else {
        entry.insert("needs".to_string(), needs_value(subtree_needs(node)));
        entry.insert("provides".to_string(), empty_object());
    }
    Value::Object(entry)
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

fn node_id(value: &Value) -> Option<String> {
    let map = value.as_object()?;
    map.get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|id| !id.is_empty())
}

fn collect_nodes(value: &Value, out: &mut Vec<Value>) {
    match value {
        Value::Object(map) => {
            if let Some(id) = node_id(value) {
                let mut entry = Map::new();
                entry.insert("id".to_string(), Value::String(id.clone()));
                entry.insert("needs".to_string(), needs_value(subtree_needs(value)));
                entry.insert("provides".to_string(), provides_value(&id));
                out.push(Value::Object(entry));
            }
            for child in map.values() {
                collect_nodes(child, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_nodes(item, out);
            }
        }
        _ => {}
    }
}

#[derive(Default)]
struct NeedsAcc {
    anchors: Vec<String>,
    bib: Vec<(String, String)>,
}

fn subtree_needs(value: &Value) -> NeedsAcc {
    let mut acc = NeedsAcc::default();
    collect_needs(value, &mut acc);
    acc
}

fn collect_needs(value: &Value, acc: &mut NeedsAcc) {
    match value {
        Value::Object(map) => {
            let mut has_edges = false;
            if let Some(Value::Array(edges)) = map.get("edges") {
                has_edges = !edges.is_empty();
                for edge in edges {
                    record_edge(edge, acc);
                }
            }
            if !has_edges && map.get("type").and_then(Value::as_str) == Some("CrossReferenceElement") {
                record_cross_reference_fallback(map, acc);
            }
            for child in map.values() {
                collect_needs(child, acc);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_needs(item, acc);
            }
        }
        _ => {}
    }
}

fn record_edge(edge: &Value, acc: &mut NeedsAcc) {
    let Some(map) = edge.as_object() else {
        return;
    };
    let kind = map.get("kind").and_then(Value::as_str).unwrap_or("");
    let Some(address) = map.get("address").and_then(Value::as_object) else {
        return;
    };
    let target = address
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if target.is_empty() {
        return;
    }
    match kind {
        "citation" => {
            let clause = address
                .get("fragment")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            push_bib(acc, target, clause);
        }
        "navigation" => {
            let scheme = address.get("scheme").and_then(Value::as_str).unwrap_or("");
            if scheme == "anchor" {
                push_anchor(acc, target);
            }
        }
        _ => {}
    }
}

fn record_cross_reference_fallback(map: &Map<String, Value>, acc: &mut NeedsAcc) {
    let target = map
        .get("target")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if target.is_empty() {
        return;
    }
    let mut clause: Option<String> = None;
    let mut named_any = false;
    if let Some(Value::Array(args)) = map.get("reference_args") {
        for arg in args {
            let name = arg.get("name").and_then(Value::as_str).unwrap_or("");
            let value = arg.get("value").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() {
                named_any = true;
                if clause.is_none() && name == "clause" {
                    clause = Some(value.to_string());
                } else if clause.is_none() {
                    clause = Some(value.to_string());
                }
            }
        }
    }
    if named_any {
        push_bib(acc, target, clause.unwrap_or_default());
    } else {
        push_anchor(acc, target);
    }
}

fn push_anchor(acc: &mut NeedsAcc, target: String) {
    if !acc.anchors.contains(&target) {
        acc.anchors.push(target);
    }
}

fn push_bib(acc: &mut NeedsAcc, id: String, clause: String) {
    let key = (id.clone(), clause.clone());
    if !acc.bib.contains(&key) {
        acc.bib.push(key);
    }
}

fn needs_value(acc: NeedsAcc) -> Value {
    let mut map = Map::new();
    if !acc.anchors.is_empty() {
        map.insert(
            "anchors".to_string(),
            Value::Array(acc.anchors.into_iter().map(Value::String).collect()),
        );
    }
    if !acc.bib.is_empty() {
        let bib = acc
            .bib
            .into_iter()
            .map(|(id, clause)| {
                let mut entry = Map::new();
                entry.insert("id".to_string(), Value::String(id));
                if !clause.is_empty() {
                    entry.insert("clause".to_string(), Value::String(clause));
                }
                Value::Object(entry)
            })
            .collect();
        map.insert("bib".to_string(), Value::Array(bib));
    }
    Value::Object(map)
}

fn provides_value(id: &str) -> Value {
    let canonical = id.trim_start_matches('_');
    let canonical = if canonical.is_empty() { id } else { canonical };
    let mut entry = Map::new();
    entry.insert("id".to_string(), Value::String(canonical.to_string()));
    entry.insert("clause".to_string(), Value::String(id.to_string()));
    let mut provides = Map::new();
    provides.insert("clause".to_string(), Value::Array(vec![Value::Object(entry)]));
    Value::Object(provides)
}
