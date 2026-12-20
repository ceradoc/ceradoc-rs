//! The sealed PARG artifact envelope: the grammar plus the embedded
//! model-bindings table a format ships (`rake grammar:compile` seals
//! both into one JSON document).

use serde_json::Value;

pub type ArtifactError = String;

/// The `model_bindings` section: rule name -> rule mapping.
#[derive(Debug, Clone)]
pub struct ModelBindings {
    pub version: Option<String>,
    pub rules: Vec<(String, Value)>,
    pub hooks: Value,
}

impl ModelBindings {
    pub fn from_artifact(artifact: &Value) -> Result<Self, ArtifactError> {
        Self::from_artifact_with_groups(artifact, None)
    }

    /// Load the table filtered by rule group: a rule tagged `group:` is
    /// included only when its tag is listed; untagged rules (shared
    /// between inflaters, or the whole of a single-inflater grammar)
    /// are always included. `None` keeps every rule — the Ruby
    /// `BindingInflater.from_table` groups contract.
    pub fn from_artifact_with_groups(
        artifact: &Value,
        groups: Option<&[String]>,
    ) -> Result<Self, ArtifactError> {
        let table = artifact
            .get("model_bindings")
            .ok_or("artifact carries no model_bindings table")?;
        let version = table
            .get("version")
            .and_then(Value::as_str)
            .map(str::to_string);
        let hooks = table.get("hooks").cloned().unwrap_or(Value::Null);
        let rules_obj = table
            .get("rules")
            .and_then(Value::as_object)
            .ok_or("model_bindings: missing rules mapping")?;
        let mut rules = Vec::new();
        for (name, rule) in rules_obj {
            match (groups, rule.get("group").and_then(Value::as_str)) {
                (Some(groups), Some(tag)) if !groups.iter().any(|g| g == tag) => continue,
                _ => rules.push((name.clone(), rule.clone())),
            }
        }
        Ok(Self { version, rules, hooks })
    }
}

/// Load a sealed artifact from its JSON text.
pub fn load_artifact(text: &str) -> Result<Value, ArtifactError> {
    serde_json::from_str(text).map_err(|e| format!("artifact json: {e}"))
}
