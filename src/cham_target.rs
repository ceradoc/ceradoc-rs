//! CHAM selection reference algebra (`@range:` targets, spec §08).
//!
//! Shared syntax layer for the parser (`cham_hooks`), the CoreModel bridge
//! (`cham_core`), the serializer (`cham_serialize`) and the validation /
//! rendering resolvers (`cham_validate`, `html`). One grammar
//! implementation for every lane.

use serde_json::Value;

use crate::cham_hooks::{cham_mat, ruby_ws};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RangeRef {
    pub kind: String,
    pub block: Option<i64>,
    pub offset: Option<i64>,
    pub line: Option<i64>,
    pub marker_id: Option<i64>,
    pub section: Option<i64>,
    pub entry: Option<i64>,
    pub quote: Option<String>,
    pub extension_name: Option<String>,
    pub args: Option<String>,
}

impl RangeRef {
    fn new(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            block: None,
            offset: None,
            line: None,
            marker_id: None,
            section: None,
            entry: None,
            quote: None,
            extension_name: None,
            args: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelectionOperand {
    pub reference: RangeRef,
    pub edge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RangeSelection {
    pub start: SelectionOperand,
    pub end: Option<SelectionOperand>,
}

const KEYWORDS: [&str; 7] = ["marker", "section", "block", "quote", "char", "line", "note"];

fn starts_with_chars(chars: &[char], pos: usize, literal: &str) -> bool {
    let mut cursor = pos;
    for c in literal.chars() {
        if chars.get(cursor) != Some(&c) {
            return false;
        }
        cursor += 1;
    }
    true
}

fn read_uint(chars: &[char], pos: usize) -> Option<(i64, usize)> {
    let mut cursor = pos;
    while let Some(c) = chars.get(cursor) {
        if !c.is_ascii_digit() {
            break;
        }
        cursor += 1;
    }
    if cursor == pos {
        return None;
    }
    let text: String = chars[pos..cursor].iter().collect();
    Some((text.parse::<i64>().ok()?, cursor))
}

fn read_name(chars: &[char], pos: usize) -> Option<(String, usize)> {
    let mut cursor = pos;
    while let Some(c) = chars.get(cursor) {
        if !(c.is_ascii_alphanumeric() || *c == '_') {
            break;
        }
        cursor += 1;
    }
    if cursor == pos {
        return None;
    }
    Some((chars[pos..cursor].iter().collect(), cursor))
}

fn is_operand_boundary(chars: &[char], pos: usize) -> bool {
    match chars.get(pos) {
        None => true,
        Some(c) => *c == '-' || *c == '.' || ruby_ws(*c),
    }
}

fn is_end_boundary(chars: &[char], pos: usize) -> bool {
    match chars.get(pos) {
        None => true,
        Some(c) => ruby_ws(*c),
    }
}

fn keyword_boundary(chars: &[char], pos: usize) -> bool {
    is_operand_boundary(chars, pos)
}

fn parse_ref(chars: &[char], pos: usize) -> Option<(RangeRef, usize)> {
    // Extension kind: x-NAME[:ARG]*
    if chars.get(pos) == Some(&'x') && chars.get(pos + 1) == Some(&'-') {
        let (name, mut cursor) = read_name(chars, pos + 2)?;
        let mut args: Vec<String> = Vec::new();
        loop {
            if chars.get(cursor) != Some(&':') {
                break;
            }
            let Some((arg, next)) = read_name(chars, cursor + 1) else {
                break;
            };
            args.push(arg);
            cursor = next;
        }
        if !is_operand_boundary(chars, cursor) {
            return None;
        }
        let mut reference = RangeRef::new("extension");
        reference.extension_name = Some(name);
        if !args.is_empty() {
            reference.args = Some(args.join(":"));
        }
        return Some((reference, cursor));
    }

    // Keyword refs without arguments: piece, title
    for keyword in ["piece", "title"] {
        if starts_with_chars(chars, pos, keyword) {
            let cursor = pos + keyword.len();
            if keyword_boundary(chars, cursor) {
                return Some((RangeRef::new(keyword), cursor));
            }
        }
    }

    for keyword in KEYWORDS {
        let prefix = format!("{keyword}:");
        if !starts_with_chars(chars, pos, &prefix) {
            continue;
        }
        let mut cursor = pos + prefix.chars().count();
        if keyword == "quote" {
            let mut block: Option<i64> = None;
            if chars.get(cursor) != Some(&'[') {
                let (value, next) = read_uint(chars, cursor)?;
                if chars.get(next) != Some(&':') {
                    return None;
                }
                block = Some(value);
                cursor = next + 1;
            }
            if chars.get(cursor) != Some(&'[') {
                return None;
            }
            let quote_start = cursor + 1;
            let mut close = quote_start;
            while let Some(c) = chars.get(close) {
                if *c == ']' || *c == '\n' {
                    break;
                }
                close += 1;
            }
            if chars.get(close) != Some(&']') || close == quote_start {
                return None;
            }
            let quote: String = chars[quote_start..close].iter().collect();
            let mut reference = RangeRef::new("quote");
            reference.quote = Some(quote);
            reference.block = block;
            return Some((reference, close + 1));
        }
        let (first, next) = read_uint(chars, cursor)?;
        cursor = next;
        match keyword {
            "block" => {
                let mut reference = RangeRef::new("block");
                reference.block = Some(first);
                return Some((reference, cursor));
            }
            "marker" => {
                let mut reference = RangeRef::new("marker");
                reference.marker_id = Some(first);
                return Some((reference, cursor));
            }
            "section" => {
                let mut reference = RangeRef::new("section");
                reference.section = Some(first);
                return Some((reference, cursor));
            }
            _ => {}
        }
        if chars.get(cursor) != Some(&':') {
            return None;
        }
        let (second, after_second) = read_uint(chars, cursor + 1)?;
        let mut reference = RangeRef::new(keyword);
        match keyword {
            "char" => {
                reference.block = Some(first);
                reference.offset = Some(second);
            }
            "line" => {
                reference.block = Some(first);
                reference.line = Some(second);
            }
            "note" => {
                reference.section = Some(first);
                reference.entry = Some(second);
            }
            _ => return None,
        }
        return Some((reference, after_second));
    }
    None
}

fn parse_edge(chars: &[char], pos: usize) -> Option<(&'static str, usize)> {
    for edge in ["start", "end"] {
        if chars.get(pos) == Some(&'.') && starts_with_chars(chars, pos + 1, edge) {
            let next = pos + 1 + edge.chars().count();
            if is_operand_boundary(chars, next) {
                return Some((edge, next));
            }
        }
    }
    None
}

fn parse_operand(chars: &[char], pos: usize) -> Option<(SelectionOperand, usize)> {
    let (reference, cursor) = parse_ref(chars, pos)?;
    let (edge, cursor) = match parse_edge(chars, cursor) {
        Some((edge, next)) => (Some(edge.to_string()), next),
        None => (None, cursor),
    };
    Some((SelectionOperand { reference, edge }, cursor))
}

/// Parse a `@range:…` annotation target line. Returns the selection and the
/// number of characters consumed from the start of `line`.
pub(crate) fn parse_range_target(line: &str) -> Option<(RangeSelection, usize)> {
    let chars: Vec<char> = line.chars().collect();
    if !starts_with_chars(&chars, 0, "@range:") {
        return None;
    }
    let mut pos = "@range:".chars().count();
    if pos >= chars.len() || ruby_ws(chars[pos]) {
        return None;
    }
    let (start, next) = parse_operand(&chars, pos)?;
    pos = next;
    let mut end = None;
    if chars.get(pos) == Some(&'-') {
        let (end_operand, next) = parse_operand(&chars, pos + 1)?;
        end = Some(end_operand);
        pos = next;
    }
    if !is_end_boundary(&chars, pos) {
        return None;
    }
    Some((RangeSelection { start, end }, pos))
}

/// Parse a standalone `@range:…` string (no trailing entry text).
pub(crate) fn parse_range_exact(raw: &str) -> Option<RangeSelection> {
    if !raw.starts_with("@range:") {
        return None;
    }
    let (selection, consumed) = parse_range_target(raw)?;
    if consumed != raw.chars().count() {
        return None;
    }
    Some(selection)
}

fn serialize_ref(reference: &RangeRef) -> Result<String, String> {
    let number = |value: Option<i64>, field: &str| -> Result<String, String> {
        value
            .map(|v| v.to_string())
            .ok_or_else(|| format!("Malformed CHAM range reference: missing {field}"))
    };
    match reference.kind.as_str() {
        "block" => Ok(format!("block:{}", number(reference.block, "block")?)),
        "char" => Ok(format!(
            "char:{}:{}",
            number(reference.block, "block")?,
            number(reference.offset, "offset")?
        )),
        "line" => Ok(format!(
            "line:{}:{}",
            number(reference.block, "block")?,
            number(reference.line, "line")?
        )),
        "marker" => Ok(format!(
            "marker:{}",
            number(reference.marker_id, "marker_id")?
        )),
        "section" => Ok(format!(
            "section:{}",
            number(reference.section, "section")?
        )),
        "quote" => {
            let quote = reference
                .quote
                .as_deref()
                .ok_or_else(|| "Malformed CHAM range reference: missing quote".to_string())?;
            if quote.is_empty() || quote.contains('\n') || quote.contains(']') {
                return Err("Malformed CHAM range reference: invalid quote".to_string());
            }
            match reference.block {
                Some(block) => Ok(format!("quote:{block}:[{quote}]")),
                None => Ok(format!("quote:[{quote}]")),
            }
        }
        "piece" => Ok("piece".to_string()),
        "title" => Ok("title".to_string()),
        "note" => Ok(format!(
            "note:{}:{}",
            number(reference.section, "section")?,
            number(reference.entry, "entry")?
        )),
        "extension" => {
            let name = reference
                .extension_name
                .as_deref()
                .ok_or_else(|| "Malformed CHAM range reference: missing extension name".to_string())?;
            let mut out = format!("x-{name}");
            if let Some(args) = reference.args.as_deref() {
                for arg in args.split(':').filter(|part| !part.is_empty()) {
                    out.push(':');
                    out.push_str(arg);
                }
            }
            Ok(out)
        }
        other => Err(format!("Unknown CHAM selection reference kind: {other:?}")),
    }
}

fn serialize_operand(operand: &SelectionOperand) -> Result<String, String> {
    let reference = serialize_ref(&operand.reference)?;
    match operand.edge.as_deref() {
        Some(edge @ ("start" | "end")) => Ok(format!("{reference}.{edge}")),
        Some(edge) => Err(format!("Unknown CHAM selection edge: {edge:?}")),
        None => Ok(reference),
    }
}

pub(crate) fn serialize_range_selection(selection: &RangeSelection) -> Result<String, String> {
    let start = serialize_operand(&selection.start)?;
    match &selection.end {
        Some(end) => Ok(format!(
            "@range:{start}-{}",
            serialize_operand(end)?
        )),
        None => Ok(format!("@range:{start}")),
    }
}

fn operand_value(operand: &SelectionOperand) -> Value {
    let mut pairs: Vec<(&str, Value)> = vec![("ref", ref_value(&operand.reference))];
    if let Some(edge) = operand.edge.as_deref() {
        pairs.push(("edge", Value::String(edge.to_string())));
    }
    cham_mat("SelectionOperand", pairs)
}

fn ref_value(reference: &RangeRef) -> Value {
    let mut pairs: Vec<(&str, Value)> = vec![("kind", Value::String(reference.kind.clone()))];
    if let Some(value) = reference.block {
        pairs.push(("block", Value::Number(value.into())));
    }
    if let Some(value) = reference.offset {
        pairs.push(("offset", Value::Number(value.into())));
    }
    if let Some(value) = reference.line {
        pairs.push(("line", Value::Number(value.into())));
    }
    if let Some(value) = reference.marker_id {
        pairs.push(("marker_id", Value::Number(value.into())));
    }
    if let Some(value) = reference.section {
        pairs.push(("section", Value::Number(value.into())));
    }
    if let Some(value) = reference.entry {
        pairs.push(("entry", Value::Number(value.into())));
    }
    if let Some(value) = reference.quote.as_deref() {
        pairs.push(("quote", Value::String(value.to_string())));
    }
    if let Some(value) = reference.extension_name.as_deref() {
        pairs.push(("extension_name", Value::String(value.to_string())));
    }
    if let Some(value) = reference.args.as_deref() {
        pairs.push(("args", Value::String(value.to_string())));
    }
    cham_mat("SelectionRef", pairs)
}

pub(crate) fn range_target_value(selection: &RangeSelection) -> Value {
    let mut pairs: Vec<(&str, Value)> = vec![
        ("type", Value::String("range".to_string())),
        ("start_operand", operand_value(&selection.start)),
    ];
    if let Some(end) = &selection.end {
        pairs.push(("end_operand", operand_value(end)));
    }
    cham_mat("AnnotationTarget", pairs)
}

fn value_i64(value: Option<&Value>) -> Option<i64> {
    match value {
        Some(Value::Number(number)) => number.as_i64(),
        Some(Value::String(text)) => text.parse::<i64>().ok(),
        _ => None,
    }
}

fn value_string(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn map_get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|map| map.get(key))
}

fn ref_from_value(value: &Value) -> Option<RangeRef> {
    let kind = value_string(map_get(value, "kind"))?;
    let mut reference = RangeRef::new(&kind);
    reference.block = value_i64(map_get(value, "block"));
    reference.offset = value_i64(map_get(value, "offset"));
    reference.line = value_i64(map_get(value, "line"));
    reference.marker_id = value_i64(map_get(value, "marker_id"));
    reference.section = value_i64(map_get(value, "section"));
    reference.entry = value_i64(map_get(value, "entry"));
    reference.quote = value_string(map_get(value, "quote"));
    reference.extension_name = value_string(map_get(value, "extension_name"));
    reference.args = value_string(map_get(value, "args"));
    Some(reference)
}

fn operand_from_value(value: &Value) -> Option<SelectionOperand> {
    let reference = ref_from_value(map_get(value, "ref")?)?;
    let edge = value_string(map_get(value, "edge"));
    Some(SelectionOperand { reference, edge })
}

/// Rebuild a range selection from a format-model `AnnotationTarget` value.
pub(crate) fn range_selection_from_target(target: &Value) -> Option<RangeSelection> {
    if value_string(map_get(target, "type")).as_deref() != Some("range") {
        return None;
    }
    let start = operand_from_value(map_get(target, "start_operand")?)?;
    let end = match map_get(target, "end_operand") {
        Some(value) if !value.is_null() => Some(operand_from_value(value)?),
        _ => None,
    };
    Some(RangeSelection { start, end })
}

/// Parse a range target from a CoreModel annotation span `target` string.
pub(crate) fn range_selection_from_raw(raw: &str) -> Option<RangeSelection> {
    parse_range_exact(raw)
}
