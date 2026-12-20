//! Rust-side PARG compile + seal: compile a `.parg` source to its sealed
//! artifact envelope against `parsanol-rs`, with the same canonical
//! semantics as the Ruby `Parsanol::PARG::Compiler`.
//!
//! The portable Rust frontend compiles the grammar body; this module
//! adds the host-only layer the Ruby compiler emits (custom atom
//! declarations become `CustomRef` atoms + the `customs` map), then
//! re-derives `semantics_hash` and `checksum` from the canonical payload
//! and seals the byte tier exactly like the Ruby `Compiler.seal_json`:
//! the final serialization carries a trailing newline and a `byte_checksum`
//! over the text with its own digest region zeroed.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

use crate::Error;

/// Envelope members excluded from `semantics_hash` — the same list the
/// Ruby compiler uses (`ParserCompiler::SEMANTICS_EXCLUDED`): the
/// checksum tiers, producer stamps, the validation receipt, embedded
/// model bindings (additive metadata), and the envelope schema version.
const SEMANTICS_EXCLUDED: [&str; 8] = [
    "checksum",
    "byte_checksum",
    "compiler_version",
    "unicode_tables",
    "semantics_hash",
    "validated",
    "model_bindings",
    "schema_version",
];

/// Atom members that hold atom indices directly (`atom`, `expr`,
/// `default_target`, `target`) or as a list/mapping (`atoms`,
/// `arm_targets`) — remapped when custom declaration atoms are folded
/// away.
const INDEX_KEYS: [&str; 4] = ["atom", "expr", "default_target", "target"];

/// Compile `.parg` source and seal the resulting artifact JSON text.
///
/// When `bindings` is given it is embedded as `model_bindings` (the
/// `Ceradoc::BindingInflater` table) and the canonical checksum is
/// re-derived, mirroring `Parsanol::PARG::ModelBindings.embed`.
pub fn compile_artifact(source: &str, bindings: Option<&Value>) -> Result<String, Error> {
    let mut envelope = parsanol::parg::frontend::envelope::compile_source(source)
        .map_err(|e| format!("parg compile: {e}"))?;
    fold_custom_declarations(&mut envelope, source)?;
    refresh_hashes(&mut envelope)?;
    if let Some(table) = bindings {
        embed_model_bindings(&mut envelope, table)?;
    }
    seal_artifact(&envelope)
}

/// Embed a model-bindings table under `model_bindings` and re-derive
/// the canonical checksum over the extended payload.
pub fn embed_model_bindings(envelope: &mut Value, table: &Value) -> Result<(), Error> {
    {
        let map = envelope
            .as_object_mut()
            .ok_or("envelope: not a JSON object")?;
        map.insert("model_bindings".to_string(), table.clone());
    }
    let checksum = canonical_checksum(envelope, &["checksum", "byte_checksum"])?;
    envelope
        .as_object_mut()
        .expect("checked above")
        .insert("checksum".to_string(), Value::String(checksum));
    Ok(())
}

/// Seal an envelope for writing: stamp the byte-level checksum over the
/// exact file bytes (compact JSON + trailing newline, with the digest's
/// own 64-hex region zeroed) and return the text to write.
pub fn seal_artifact(envelope: &Value) -> Result<String, Error> {
    let mut sealed = envelope.clone();
    {
        let map = sealed
            .as_object_mut()
            .ok_or("envelope: not a JSON object")?;
        map.insert("byte_checksum".to_string(), Value::String("0".repeat(64)));
    }
    let placeholder_text = format!(
        "{}\n",
        serde_json::to_string(&sealed).map_err(|e| format!("envelope json: {e}"))?
    );
    let digest = sha256_hex(placeholder_text.as_bytes());
    sealed.as_object_mut().expect("checked above").insert(
        "byte_checksum".to_string(),
        Value::String(format!("sha256:{digest}")),
    );
    let mut text = serde_json::to_string(&sealed).map_err(|e| format!("envelope json: {e}"))?;
    text.push('\n');
    Ok(text)
}

/// Re-derive `semantics_hash` and `checksum` from the current envelope
/// payload (after any custom-atom folding or envelope edits).
pub fn refresh_hashes(envelope: &mut Value) -> Result<(), Error> {
    let semantics = canonical_checksum(envelope, &SEMANTICS_EXCLUDED)?;
    envelope
        .as_object_mut()
        .ok_or("envelope: not a JSON object")?
        .insert("semantics_hash".to_string(), Value::String(semantics));
    let checksum = canonical_checksum(envelope, &["checksum", "byte_checksum"])?;
    envelope
        .as_object_mut()
        .ok_or("envelope: not a JSON object")?
        .insert("checksum".to_string(), Value::String(checksum));
    Ok(())
}

/// The `sha256:...` canonical checksum of an envelope with `excluded`
/// keys left out — the same digest contract as the Ruby compiler's
/// `Compiler.checksum` / `Compiler.semantics_hash`.
fn canonical_checksum(envelope: &Value, excluded: &[&str]) -> Result<String, Error> {
    let map = envelope.as_object().ok_or("envelope: not a JSON object")?;
    let mut payload = map.clone();
    for key in excluded {
        payload.remove(*key);
    }
    let text = parsanol::parg::canonical_json(&Value::Object(payload))
        .map_err(|e| format!("canonical json: {e}"))?;
    Ok(format!("sha256:{}", sha256_hex(text.as_bytes())))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// A `custom <name> = "<class path>"` declaration in a PARG source.
#[derive(Debug, Clone)]
struct CustomDecl {
    name: String,
    class: String,
}

fn custom_declarations(source: &str) -> Vec<CustomDecl> {
    let mut out = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix("custom ") else {
            continue;
        };
        let name_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let name = &rest[..name_end];
        let Some(after) = rest[name_end..].trim_start().strip_prefix('=') else {
            continue;
        };
        let Some(after) = after.trim_start().strip_prefix('"') else {
            continue;
        };
        let Some(end) = after.find('"') else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        out.push(CustomDecl {
            name: name.to_string(),
            class: after[..end].to_string(),
        });
    }
    out
}

/// Fold the host-only `custom` declarations into the Rust-compiled
/// envelope: the Rust frontend has no `custom` keyword and compiles a
/// declaration as a literal rule, so fold each declared class-string
/// rule atom away, replace its references with `CustomRef`, and carry
/// the `customs` map + `host_only` marker the Ruby compiler emits.
fn fold_custom_declarations(envelope: &mut Value, source: &str) -> Result<(), Error> {
    let declarations = custom_declarations(source);
    if declarations.is_empty() {
        return Ok(());
    }
    let class_to_name: HashMap<&str, &str> = declarations
        .iter()
        .map(|decl| (decl.class.as_str(), decl.name.as_str()))
        .collect();

    let entries = envelope
        .get_mut("entries")
        .and_then(Value::as_object_mut)
        .ok_or("envelope: missing entries mapping")?;
    for entry in entries.values_mut() {
        let Some(grammar) = entry.get_mut("grammar") else {
            continue;
        };
        fold_entry_grammar(grammar, &class_to_name)?;
    }

    let map = envelope
        .as_object_mut()
        .ok_or("envelope: not a JSON object")?;
    let mut customs = Map::new();
    for decl in &declarations {
        customs.insert(decl.name.clone(), Value::String(decl.class.clone()));
    }
    map.insert("customs".to_string(), Value::Object(customs));
    map.insert("host_only".to_string(), Value::Bool(true));
    map.insert("dynamic".to_string(), Value::Bool(true));
    Ok(())
}

fn fold_entry_grammar(
    grammar: &mut Value,
    class_to_name: &HashMap<&str, &str>,
) -> Result<(), Error> {
    let atoms = grammar
        .get("atoms")
        .and_then(Value::as_array)
        .cloned()
        .ok_or("entry grammar: missing atoms")?;

    let mut custom_roots: HashMap<usize, String> = HashMap::new();
    for (index, atom) in atoms.iter().enumerate() {
        if let Some(class) = atom
            .get("Str")
            .and_then(|s| s.get("pattern"))
            .and_then(Value::as_str)
        {
            if let Some(name) = class_to_name.get(class) {
                custom_roots.insert(index, (*name).to_string());
            }
        }
    }
    if custom_roots.is_empty() {
        return Ok(());
    }

    let mut remap: HashMap<usize, usize> = HashMap::new();
    let mut next = 0usize;
    for old in 0..atoms.len() {
        if !custom_roots.contains_key(&old) {
            remap.insert(old, next);
            next += 1;
        }
    }

    let mut new_atoms = Vec::with_capacity(next);
    for (old, atom) in atoms.iter().enumerate() {
        if custom_roots.contains_key(&old) {
            continue;
        }
        new_atoms.push(rewrite_atom(atom, &remap, &custom_roots));
    }

    let old_root = grammar
        .get("root")
        .and_then(Value::as_u64)
        .ok_or("entry grammar: missing root")? as usize;
    let new_root = *remap
        .get(&old_root)
        .ok_or("entry grammar: root is inside a folded custom atom")?;

    let grammar_map = grammar
        .as_object_mut()
        .ok_or("entry grammar: not an object")?;
    grammar_map.insert("atoms".to_string(), Value::Array(new_atoms));
    grammar_map.insert("root".to_string(), Value::Number(new_root.into()));
    Ok(())
}

/// Recursively rewrite one atom: an `Entity` aimed at a folded custom
/// root becomes `CustomRef`, and every atom index is remapped.
fn rewrite_atom(
    value: &Value,
    remap: &HashMap<usize, usize>,
    custom_roots: &HashMap<usize, String>,
) -> Value {
    match value {
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(target) = map
                    .get("Entity")
                    .and_then(|e| e.get("atom"))
                    .and_then(Value::as_u64)
                {
                    if let Some(name) = custom_roots.get(&(target as usize)) {
                        let mut inner = Map::new();
                        inner.insert("name".to_string(), Value::String(name.clone()));
                        let mut out = Map::new();
                        out.insert("CustomRef".to_string(), Value::Object(inner));
                        return Value::Object(out);
                    }
                }
            }
            let mut out = Map::new();
            for (key, item) in map {
                let rewritten = if INDEX_KEYS.contains(&key.as_str()) {
                    if let Some(index) = item.as_u64() {
                        Value::Number(remap_index(remap, index).into())
                    } else {
                        rewrite_atom(item, remap, custom_roots)
                    }
                } else if key == "atoms" {
                    match item {
                        Value::Array(items) => Value::Array(
                            items
                                .iter()
                                .map(|entry| match entry.as_u64() {
                                    Some(index) => Value::Number(remap_index(remap, index).into()),
                                    None => rewrite_atom(entry, remap, custom_roots),
                                })
                                .collect(),
                        ),
                        other => rewrite_atom(other, remap, custom_roots),
                    }
                } else if key == "arm_targets" {
                    match item {
                        Value::Object(targets) => {
                            let mut remapped = Map::new();
                            for (arm, target) in targets {
                                let rewritten = match target.as_u64() {
                                    Some(index) => Value::Number(remap_index(remap, index).into()),
                                    None => rewrite_atom(target, remap, custom_roots),
                                };
                                remapped.insert(arm.clone(), rewritten);
                            }
                            Value::Object(remapped)
                        }
                        other => rewrite_atom(other, remap, custom_roots),
                    }
                } else {
                    rewrite_atom(item, remap, custom_roots)
                };
                out.insert(key.clone(), rewritten);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| rewrite_atom(item, remap, custom_roots))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn remap_index(remap: &HashMap<usize, usize>, index: u64) -> u64 {
    *remap.get(&(index as usize)).unwrap_or(&(index as usize)) as u64
}

/// The set of `custom` declaration names a source declares, for callers
/// that need to know whether a grammar is host-only before compiling.
pub fn custom_declaration_names(source: &str) -> HashSet<String> {
    custom_declarations(source)
        .into_iter()
        .map(|decl| decl.name)
        .collect()
}
