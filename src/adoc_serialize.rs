//! AsciiDoc CoreModel -> format-model transform and format-model ->
//! AsciiDoc text serializer (the Rust ports of Ruby's
//! `Ceradoc::AsciiDoc::Transform::FromCoreModel` and
//! `Ceradoc::AsciiDoc::Serializer` pipelines).
//!
//! Both halves are pure Rust over the shared wire JSON (`serde_json`
//! `Value`): no filesystem access, wasm-compatible.

mod from_core;
mod serializer;

pub use from_core::from_core_model;
pub(crate) use from_core::{core_frontmatter_to_yaml, emit_yaml_map_to_string, FmVal};
pub use serializer::serialize_adoc_model;

use serde_json::{Map, Value};

use crate::wire;

/// Convenience: CoreModel hub JSON -> AsciiDoc text via the format model.
pub fn adoc_to_adoc(core: &Value) -> Result<String, String> {
    let format_model = from_core_model(core)?;
    serialize_adoc_model(&format_model)
}

// ---------------------------------------------------------------------------
// Shared JSON / Ruby-string semantics helpers
// ---------------------------------------------------------------------------

pub(crate) fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|m| m.get(key))
}

pub(crate) fn model_of(v: &Value) -> Option<&str> {
    v.as_object()
        .and_then(|m| m.get("model"))
        .and_then(Value::as_str)
}

pub(crate) fn type_of(v: &Value) -> Option<&str> {
    v.as_object()
        .and_then(|m| m.get("type"))
        .and_then(Value::as_str)
}

pub(crate) fn sv(s: &str) -> Value {
    Value::String(s.to_string())
}

pub(crate) fn is_ruby_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0c' | '\x0b')
}

/// Ruby `String#strip` (ASCII whitespace + NUL).
pub(crate) fn ruby_strip(s: &str) -> String {
    s.trim_matches(|c: char| c == '\0' || matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c' | '\x0b'))
        .to_string()
}

/// Ruby truthiness: only `nil` and `false` are falsy.
pub(crate) fn ruby_truthy(v: &Value) -> bool {
    !matches!(v, Value::Null | Value::Bool(false))
}

pub(crate) fn value_to_s(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items.iter().map(value_to_s).collect(),
        Value::Object(_) => String::new(),
    }
}

/// Ruby `Array(value)` for the wire shapes we handle.
pub(crate) fn ruby_array(v: Option<&Value>) -> Vec<Value> {
    match v {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(items)) => items.clone(),
        Some(other) => vec![other.clone()],
    }
}

// ---------------------------------------------------------------------------
// Wire model field accessors with class-default fallback
// ---------------------------------------------------------------------------

/// The value of an adoc model attribute: explicit value (including null)
/// if on the wire, otherwise the class default from the shared schema.
pub(crate) fn attr_value(v: &Value, key: &str) -> Value {
    if let Some(val) = get(v, key) {
        return val.clone();
    }
    let model = model_of(v).unwrap_or("");
    wire::default_wire("adoc", model)
        .and_then(|d| d.get(key).cloned())
        .unwrap_or(Value::Null)
}

pub(crate) fn attr_string(v: &Value, key: &str) -> String {
    match attr_value(v, key) {
        Value::Null => String::new(),
        Value::String(s) => s,
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items.iter().map(value_to_s).collect(),
        Value::Object(_) => String::new(),
    }
}

/// Attribute value as `Option<String>`: absent/null -> None, string -> Some.
pub(crate) fn attr_opt_string(v: &Value, key: &str) -> Option<String> {
    match attr_value(v, key) {
        Value::Null => None,
        Value::String(s) => Some(s),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub(crate) fn attr_bool(v: &Value, key: &str) -> bool {
    ruby_truthy(&attr_value(v, key))
}

pub(crate) fn attr_array(v: &Value, key: &str) -> Vec<Value> {
    ruby_array(Some(&attr_value(v, key)))
}

pub(crate) fn attr_i64(v: &Value, key: &str) -> Option<i64> {
    match attr_value(v, key) {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => {
            let t = s.trim();
            t.parse::<i64>().ok().or_else(|| {
                let digits: String = t
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '-' || *c == '+')
                    .collect();
                digits.parse::<i64>().ok()
            })
        }
        _ => None,
    }
}

/// `Anchorable` anchor: an explicit anchor string, or the derived
/// `[[id]]` default when an id is present (the Ruby initializer).
pub(crate) fn anchor_of(v: &Value) -> Option<String> {
    if let Some(Value::String(s)) = get(v, "anchor") {
        return Some(s.clone());
    }
    if matches!(get(v, "anchor"), Some(Value::Null)) {
        // explicit null: Anchorable's `@anchor ||= default_anchor` still
        // derives one from the id.
    }
    let id = get(v, "id");
    match id {
        Some(Value::Null) | None => None,
        Some(other) => Some(format!("[[{}]]", value_to_s(other))),
    }
}

// ---------------------------------------------------------------------------
// Ruby string / collection semantics
// ---------------------------------------------------------------------------

/// Ruby `String#chomp` (default record separator `\n`, also strips `\r\n`).
pub(crate) fn ruby_chomp(s: &str) -> String {
    if let Some(rest) = s.strip_suffix("\r\n") {
        return rest.to_string();
    }
    if let Some(rest) = s.strip_suffix('\n') {
        return rest.to_string();
    }
    if let Some(rest) = s.strip_suffix('\r') {
        return rest.to_string();
    }
    s.to_string()
}

/// Ruby `String#split("\n")` — trailing empty fields are dropped.
pub(crate) fn ruby_split_lines(s: &str) -> Vec<String> {
    if s.is_empty() {
        return vec![];
    }
    let mut parts: Vec<String> = s.split('\n').map(str::to_string).collect();
    while parts.last().map(|p| p.is_empty()).unwrap_or(false) {
        parts.pop();
    }
    parts
}

/// Ruby `String#split("\n", -1)` — trailing empty fields preserved.
pub(crate) fn ruby_split_lines_preserve(s: &str) -> Vec<String> {
    if s.is_empty() {
        return vec![];
    }
    s.split('\n').map(str::to_string).collect()
}

fn is_unicode_space_separator(c: char) -> bool {
    matches!(
        c,
        '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Ruby `Ceradoc.strip_unicode(string, only:)` — `sub(/\A\p{Zs}+/, '')`
/// followed by `sub(/\p{Zs}+\z/, '')`.
///
/// `\A` and `\z` anchor the string, not a line, so only the run at the very
/// start (resp. very end) of the string goes; every interior line keeps the
/// indentation it carries. That is the contract the callers rely on — a
/// table cell's content edges, a list item's `only: :begin` / `only: :end`
/// edges — and it is what keeps a wrapped cell paragraph stable across
/// serialize -> parse: the line-anchored `^`/`$` spelling this replaces
/// (ceradoc/ceradoc-rs#45) fired on the first line that carried a run, ate a
/// continuation line's indentation and changed the CoreModel on re-parse
/// (ceradoc/ceradoc-rs#44).
pub(crate) fn strip_unicode(s: &str, only_begin: bool, only_end: bool) -> String {
    let mut out = s;
    if only_begin || !only_begin && !only_end {
        out = out.trim_start_matches(is_unicode_space_separator);
    }
    if only_end || !only_begin && !only_end {
        out = out.trim_end_matches(is_unicode_space_separator);
    }
    out.to_string()
}

/// Ruby `Ceradoc::Util::AsciiDoc.escape_characters` for a set of chars.
pub(crate) fn escape_characters(content: &str, chars: &[char]) -> String {
    let mut result = content.to_string();
    for &ch in chars {
        let mut out = String::with_capacity(result.len());
        let mut prev: Option<char> = None;
        for c in result.chars() {
            if c == ch && prev != Some('\\') {
                out.push('\\');
            }
            out.push(c);
            prev = Some(c);
        }
        result = out;
    }
    result
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_punct_char(c: char) -> bool {
    if c.is_ascii_punctuation() {
        return true;
    }
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\A\p{P}\z").expect("unicode punct regex"));
    let mut buf = [0u8; 4];
    re.is_match(c.encode_utf8(&mut buf))
}

/// Escape plain-text `#` runs that could form AsciiDoc highlight markup
/// on re-parse (ceradoc-ruby#719): a run of two or more pairs with a later
/// `##` run on the same line (the unconstrained `##text##` form); a single
/// `#` pairs with the next `#` on its line when the opener is not preceded
/// by a word character, the content is not empty and the closer is not
/// followed by a word character. A lone `#` with no partner (e.g. `#376`)
/// stays untouched.
pub(crate) fn escape_hash_delimiters(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut dangerous = vec![false; chars.len()];
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '#' || (i > 0 && chars[i - 1] == '\\') {
            i += 1;
            continue;
        }
        let mut stop = i;
        while stop < chars.len() && chars[stop] == '#' {
            stop += 1;
        }
        if stop - i >= 2 {
            if let Some(closing) = hash_unconstrained_close(&chars, stop) {
                for flag in dangerous.iter_mut().take(stop).skip(i) {
                    *flag = true;
                }
                let closing_end = hash_run_end(&chars, closing);
                for flag in dangerous.iter_mut().take(closing_end).skip(closing) {
                    *flag = true;
                }
            }
        } else if i == 0 || !is_word_char(chars[i - 1]) {
            if let Some(closer) = hash_pair_closer(&chars, i) {
                dangerous[i] = true;
                dangerous[closer] = true;
            }
        }
        i = stop;
    }
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.iter().enumerate() {
        if dangerous[index] {
            out.push('\\');
        }
        out.push(*ch);
    }
    out
}

fn hash_pair_closer(chars: &[char], index: usize) -> Option<usize> {
    let first = *chars.get(index + 1)?;
    if first == '#' || first == '\n' {
        return None;
    }
    let mut closer = index + 2;
    while closer < chars.len() && chars[closer] != '\n' && chars[closer] != '#' {
        closer += 1;
    }
    if closer >= chars.len() || chars[closer] != '#' {
        return None;
    }
    if chars[closer - 1] == '\\' || closer <= index + 1 {
        return None;
    }
    if let Some(&after) = chars.get(closer + 1) {
        if after == '#' || is_word_char(after) {
            return None;
        }
    }
    Some(closer)
}

fn hash_run_end(chars: &[char], start: usize) -> usize {
    let mut stop = start;
    while stop < chars.len() && chars[stop] == '#' {
        stop += 1;
    }
    stop
}

/// The start of the `##` run that closes the unconstrained highlight
/// opened at the run ending at `stop`, or `None` when no closing run
/// follows on the same line.
fn hash_unconstrained_close(chars: &[char], stop: usize) -> Option<usize> {
    let first = *chars.get(stop)?;
    if first == '\n' {
        return None;
    }
    let mut k = stop;
    while k < chars.len() && chars[k] != '\n' && chars[k] != '#' {
        k += 1;
    }
    if k >= chars.len() || chars[k] != '#' {
        return None;
    }
    if k > 0 && chars[k - 1] == '\\' {
        return None;
    }
    if hash_run_end(chars, k) - k < 2 {
        return None;
    }
    Some(k)
}

/// Ruby `Ceradoc::Util::AsciiDoc.escape_text_delimiters`.
pub(crate) fn escape_text_delimiters(text: &str) -> String {
    let text = escape_hash_delimiters(text);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '`' | '*' | '_' | '~' | '^') && (i == 0 || chars[i - 1] != '\\') {
            let start = i;
            let mut j = i;
            while j < chars.len() && matches!(chars[j], '`' | '*' | '_' | '~' | '^') {
                j += 1;
            }
            let run = &chars[start..j];
            let before = if start == 0 {
                None
            } else {
                Some(chars[start - 1])
            };
            let after = chars.get(j).copied();
            let boundary = |c: Option<char>| c.is_none() || c.map(is_ruby_space).unwrap_or(true);
            let word = |c: Option<char>| c.map(is_word_char).unwrap_or(false);
            let punct = |c: Option<char>| c.map(is_punct_char).unwrap_or(false);
            let opens = boundary(before) && word(after);
            let closes = word(before) && (boundary(after) || punct(after));
            let transition = opens || closes;
            let dangerous = match run[0] {
                '`' => true,
                '^' => transition,
                _ => run.len() >= 2 || transition,
            };
            if dangerous {
                for ch in run {
                    out.push('\\');
                    out.push(*ch);
                }
            } else {
                for ch in run {
                    out.push(*ch);
                }
            }
            i = j;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Model construction (shared by FromCoreModel)
// ---------------------------------------------------------------------------

/// Build an adoc format-model wire object from the given attributes using
/// the shared schema defaults (`wire::materialize`).
pub(crate) fn adoc_model(model: &str, pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), v);
    }
    wire::materialize("adoc", model, &map)
}

/// Whether an AttributeList model value has no positional/named entries.
pub(crate) fn attribute_list_empty(v: &Value) -> bool {
    let positional = get(v, "positional")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    let named = get(v, "named")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    positional == 0 && named == 0
}

/// Ruby `Declared#empty_value?` for the model classes we serialize.
pub(crate) fn empty_value(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(_) => match model_of(v) {
            Some("AttributeList") | Some("Image::Core::AttributeList") => attribute_list_empty(v),
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod strip_unicode_tests {
    use super::strip_unicode;

    // Every row is `Ceradoc.strip_unicode(input, only:)` evaluated by Ruby
    // with the edge-anchored `\A`/`\z` subs: the expected strings are the
    // Ruby results, not an interpretation of them. Only the run at the very
    // start / very end of the string is removed — interior line indentation
    // is never touched (ceradoc/ceradoc-rs#44).
    #[test]
    fn matches_ruby_edge_anchored_space_separator_subs() {
        let cases = [
            // A wrapped table-cell paragraph keeps every line's indentation.
            (
                "abc exercise\n  non-canonical def\n  already",
                false,
                false,
                "abc exercise\n  non-canonical def\n  already",
            ),
            // The string's own edge runs still go.
            ("  leading\n  next", true, false, "leading\n  next"),
            ("  padded cell  ", false, false, "padded cell"),
            ("  only begin", true, false, "only begin"),
            ("only end  ", false, true, "only end"),
            // Runs before a newline, and after one, are interior runs.
            ("abc  \nrest  ", false, false, "abc  \nrest"),
            ("trail \n", false, true, "trail \n"),
            (
                "line one\n   indented two\n",
                false,
                false,
                "line one\n   indented two\n",
            ),
            ("a\n  \n  b", false, false, "a\n  \n  b"),
            ("one\n two\n three", false, false, "one\n two\n three"),
            // An all-separator string is one edge run.
            ("   ", false, false, ""),
            // Tab is not a `\p{Zs}` space separator.
            (
                "tab\tkept\n\ttab line",
                false,
                false,
                "tab\tkept\n\ttab line",
            ),
            ("no edges at all", false, false, "no edges at all"),
            ("", false, false, ""),
        ];

        for (input, only_begin, only_end, expected) in cases {
            assert_eq!(
                strip_unicode(input, only_begin, only_end),
                expected,
                "strip_unicode({input:?}, {only_begin}, {only_end})"
            );
        }
    }
}
