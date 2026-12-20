//! YAML 1.2 parsing/emission through yeptris-rs (#542). The shared
//! engine's YAML lane (frontmatter and YAML wire serialization) goes
//! through `yeptris`'s serde face instead of any ad-hoc YAML handling.
//!
//! Native targets only: `yeptris`'s vendored engine is built for the
//! host; the wasm projection leaves YAML out of its feature surface.

use serde_json::{Map, Number, Value};

/// Parse a YAML 1.2 document into the shared JSON `Value` model.
///
/// Uses yeptris's DOM value model (`parse_stream`) rather than the
/// serde visitor path so explicit core tags (e.g. `!!str '<<'`) unwrap
/// to their JSON scalar instead of failing as an opaque enum.
pub fn parse_yaml(text: &str) -> Result<Value, String> {
    let mut documents =
        yeptris::parse_stream(text.as_bytes()).map_err(|e| format!("yaml parse: {e}"))?;
    if documents.is_empty() {
        return Ok(Value::Null);
    }
    yaml_value_to_json(documents.remove(0))
}

fn yaml_value_to_json(value: yeptris::Value) -> Result<Value, String> {
    use yeptris::Value as Y;
    match value {
        Y::Null => Ok(Value::Null),
        Y::Bool(flag) => Ok(Value::Bool(flag)),
        Y::Number(number) => {
            use yeptris::Number as N;
            match number {
                N::I64(n) => Ok(Value::Number(Number::from(n))),
                N::U64(n) => Ok(Value::Number(Number::from(n))),
                N::F64(n) => {
                    let number =
                        Number::from_f64(n).ok_or_else(|| format!("yaml number {n} is not finite"))?;
                    Ok(Value::Number(number))
                }
            }
        }
        Y::String(text) => Ok(Value::String(text)),
        Y::Sequence(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(yaml_value_to_json(item)?);
            }
            Ok(Value::Array(out))
        }
        Y::Mapping(mapping) => {
            let mut out = Map::new();
            for (key, item) in mapping.0 {
                let key = match key {
                    Y::String(text) => text,
                    Y::Number(number) => match number {
                        yeptris::Number::I64(n) => n.to_string(),
                        yeptris::Number::U64(n) => n.to_string(),
                        yeptris::Number::F64(n) => n.to_string(),
                    },
                    Y::Bool(flag) => flag.to_string(),
                    other => yaml_value_to_json(other)?.to_string(),
                };
                out.insert(key, yaml_value_to_json(item)?);
            }
            Ok(Value::Object(out))
        }
        Y::Tagged(tagged) => yaml_value_to_json(tagged.value),
    }
}

/// Emit a JSON `Value` as YAML 1.2 text.
pub fn to_yaml(value: &Value) -> Result<String, String> {
    let yaml_value =
        yeptris::to_value(value).map_err(|e| format!("yaml value: {e}"))?;
    yeptris::to_string(&yaml_value).map_err(|e| format!("yaml emit: {e}"))
}

/// Parse a YAML frontmatter body (the text between the `---`
/// delimiters) into JSON. `None` when the body is empty/blank.
pub fn parse_frontmatter(frontmatter: &str) -> Result<Option<Value>, String> {
    if frontmatter.trim().is_empty() {
        return Ok(None);
    }
    parse_yaml(frontmatter).map(Some)
}
