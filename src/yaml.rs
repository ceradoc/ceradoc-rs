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

/// Convert a JSON `Value` into yeptris's YAML value model directly.
///
/// Walking the `Value` tree instead of going through `yeptris::to_value`
/// (the serde serialization bridge) keeps the conversion independent of
/// serde_json's number representation: with `serde_json`'s
/// `arbitrary_precision` feature selected by another crate in the graph
/// (the opt-in `lml` feature pulls lutaml-rs, which selects it), a
/// `Number` serializes through a private struct a foreign serializer
/// sees as a mapping instead of a scalar.
fn json_to_yaml_value(value: &Value) -> Result<yeptris::Value, String> {
    use yeptris::Value as Y;
    Ok(match value {
        Value::Null => Y::Null,
        Value::Bool(flag) => Y::Bool(*flag),
        Value::Number(number) => Y::Number(if let Some(n) = number.as_i64() {
            yeptris::Number::I64(n)
        } else if let Some(n) = number.as_u64() {
            yeptris::Number::U64(n)
        } else if let Some(n) = number.as_f64() {
            yeptris::Number::F64(n)
        } else {
            return Err(format!("yaml number {number} is not representable"));
        }),
        Value::String(text) => Y::String(text.clone()),
        Value::Array(items) => Y::Sequence(
            items
                .iter()
                .map(json_to_yaml_value)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Value::Object(map) => {
            let mut mapping = yeptris::Mapping::new();
            for (key, item) in map {
                mapping.insert(Y::String(key.clone()), json_to_yaml_value(item)?);
            }
            Y::Mapping(mapping)
        }
    })
}

/// Emit a JSON `Value` as YAML 1.2 text.
pub fn to_yaml(value: &Value) -> Result<String, String> {
    let yaml_value = json_to_yaml_value(value)?;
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
