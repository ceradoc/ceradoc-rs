//! Shared `cite:[...]` citation syntax for the AsciiDoc and Markdown lanes.
//!
//! A citation is written as an inline macro whose attribute list carries the
//! cited keys and the optional locator/prefix/suffix:
//!
//! ```text
//! cite:[ISO712]
//! cite:[a,b,locator=p.~3,prefix=see,suffix=and the corrigendum]
//! ```
//!
//! The parser splits the bracket content on top-level commas (double-quoted
//! values may contain commas), treats the named entries `locator`, `prefix`
//! and `suffix` as citation fields, and collects the remaining entries as the
//! citation keys. The formatter emits the canonical spelling.

use serde_json::Value;

/// The parsed parts of a `cite:[...]` citation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CitationParts {
    pub keys: Vec<String>,
    pub locator: Option<String>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
}

pub(crate) fn parse(content: &str) -> CitationParts {
    let mut parts = CitationParts::default();
    for raw_item in split_top_level(content) {
        let item = raw_item.trim();
        if item.is_empty() {
            continue;
        }
        if let Some((name, value)) = split_named(item) {
            let value = unquote(value.trim());
            let value = if value.is_empty() { None } else { Some(value) };
            match name.trim() {
                "locator" => parts.locator = value,
                "prefix" => parts.prefix = value,
                "suffix" => parts.suffix = value,
                _ => parts.keys.push(unquote(item)),
            }
        } else {
            let key = unquote(item);
            if !key.is_empty() {
                parts.keys.push(key);
            }
        }
    }
    parts
}

pub(crate) fn format(parts: &CitationParts) -> String {
    let mut items: Vec<String> = parts
        .keys
        .iter()
        .filter(|key| !key.is_empty())
        .map(|key| quote_if_needed(key))
        .collect();
    if let Some(locator) = non_empty(&parts.locator) {
        items.push(format!("locator={}", quote_if_needed(locator)));
    }
    if let Some(prefix) = non_empty(&parts.prefix) {
        items.push(format!("prefix={}", quote_if_needed(prefix)));
    }
    if let Some(suffix) = non_empty(&parts.suffix) {
        items.push(format!("suffix={}", quote_if_needed(suffix)));
    }
    format!("cite:[{}]", items.join(","))
}

/// Format a citation model node (AsciiDoc `Inline::Citation` or Markdown
/// `Citation`) whose fields are `keys`, `locator`, `prefix`, `suffix`.
pub(crate) fn format_from_model(model: &Value) -> String {
    let parts = CitationParts {
        keys: string_list(model.get("keys")),
        locator: string_field(model.get("locator")),
        prefix: string_field(model.get("prefix")),
        suffix: string_field(model.get("suffix")),
    };
    format(&parts)
}

/// Read a model attribute as a list of strings (`keys`), accepting the
/// scalar/array shapes the wire can carry.
pub(crate) fn string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(s)) => {
            if s.is_empty() {
                Vec::new()
            } else {
                vec![s.clone()]
            }
        }
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(s) if !s.is_empty() => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        Some(other) => vec![other.to_string()],
    }
}

/// Read a model attribute as an optional non-empty string.
pub(crate) fn string_field(value: Option<&Value>) -> Option<String> {
    let text = match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    };
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn split_top_level(text: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_quotes {
            if escaped {
                current.push(ch);
                escaped = false;
            } else if ch == '\\' {
                current.push(ch);
                escaped = true;
            } else if ch == '"' {
                current.push(ch);
                in_quotes = false;
            } else {
                current.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
            current.push(ch);
        } else if ch == ',' {
            items.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    items.push(current);
    items
}

fn split_named(item: &str) -> Option<(&str, &str)> {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, ch) in item.char_indices() {
        if in_quotes {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_quotes = false;
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == '=' {
            return Some((&item[..idx], &item[idx + 1..]));
        }
    }
    None
}

fn unquote(text: &str) -> String {
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        let inner = &text[1..text.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut escaped = false;
        for ch in inner.chars() {
            if escaped {
                out.push(ch);
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        text.to_string()
    }
}

fn quote_if_needed(value: &str) -> String {
    let needs_quotes = value.trim() != value
        || value.contains(',')
        || value.contains('"')
        || value.contains('\\')
        || value.contains('=');
    if !needs_quotes {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        if ch == '"' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_named_fields() {
        let parts = parse("a,b,locator=p. 3,prefix=see,suffix=and the corrigendum");
        assert_eq!(parts.keys, vec!["a", "b"]);
        assert_eq!(parts.locator.as_deref(), Some("p. 3"));
        assert_eq!(parts.prefix.as_deref(), Some("see"));
        assert_eq!(parts.suffix.as_deref(), Some("and the corrigendum"));
    }

    #[test]
    fn quoted_values_round_trip_through_format_and_parse() {
        let parts = CitationParts {
            keys: vec!["ISO712".to_string()],
            locator: Some("p. 3, clause 4".to_string()),
            prefix: Some("see, e.g.".to_string()),
            suffix: None,
        };
        let text = format(&parts);
        assert_eq!(parse(&text[6..text.len() - 1]), parts);
    }

    #[test]
    fn keys_only_has_no_named_fields() {
        let parts = parse("a,b");
        assert_eq!(parts.keys, vec!["a", "b"]);
        assert_eq!(parts.locator, None);
        assert_eq!(parts.prefix, None);
        assert_eq!(parts.suffix, None);
        assert_eq!(format(&parts), "cite:[a,b]");
    }
}
