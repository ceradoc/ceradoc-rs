//! Semantic diff at the CoreModel level (ceradoc-rs#50): the Rust port
//! of Ruby's `Ceradoc::Diff` (ceradoc-ruby#707, #711). Two CoreModel hub
//! JSON documents go in, the ordered change list comes out — the same
//! changes, at the same paths, as `ceradoc diff --format json`.
//!
//! # Matching
//!
//! The container children of every element (the blocks of a structural
//! element, the items of a list, the rows of a table, the cells of a row)
//! are aligned with a longest-common-subsequence over a cheap key: the
//! element class, its summary text and the number of its container
//! children.
//!
//! 1. An aligned pair (same key) is the same element: it recurses.
//! 2. The same key left unmatched on both sides is the same element
//!    reordered: it is reported as `moved`, carrying the old path.
//! 3. The remaining pairs of the same class, in order, are `changed`.
//! 4. What is left over is `removed` (old side) or `added` (new side).
//!
//! "Changed" compares the element's own declared attributes — the
//! `core` layer of the shared model schema — with the volatile
//! `source_line` excluded at every depth and the descended slots
//! (`rows`, `cells`, `items`, `nested_list`) left to the recursion. The
//! inline part of a mixed `children` collection stays an own attribute,
//! so a changed paragraph is one change at the paragraph path, never a
//! change per text run.
//!
//! # Paths
//!
//! A path is `/`-separated segments `name[n]`: `name` is the selector
//! spelling the Ruby query API matches (`element_type` where the model
//! declares one — `document`, `header`, `section`, `paragraph` — else
//! the snake_cased class name — `list_block`, `list_item`, `table_row`,
//! `table_cell`); `n` is the 1-based ordinal among like-named siblings.
//! A change's path indexes the NEW document (`added`, `changed`,
//! `moved`) or the OLD one (`removed`); `moved` carries the old path as
//! `from_path`. The root's own attributes sit at the root name
//! (`document`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::wire;

/// The change kinds, in the order Ruby's `Ceradoc::Diff::Change::KINDS`
/// lists them.
pub const KINDS: [&str; 4] = ["added", "removed", "changed", "moved"];

/// Bookkeeping attributes, not meaning: a reformat moves source lines
/// without changing the document, and `explicit_id` records whether the
/// authored source spelled an anchor for an id that serialization emits
/// either way.
const VOLATILE: [&str; 2] = ["source_line", "explicit_id"];

/// The schema layer the CoreModel classes are declared in.
const CORE_LAYER: &str = "core";

/// Summary text is bounded to this many characters (then `…`).
const SUMMARY_MAX_LENGTH: usize = 80;
/// Structure that carries no text of its own summarizes its first
/// container children.
const SUMMARY_MAX_CHILDREN: usize = 3;

/// One difference between two CoreModel documents — the wire shape of
/// Ruby's `Ceradoc::Diff::Change`: `path`, `kind`, `element_class`,
/// `before`/`after` summaries (omitted when nil or empty, as lutaml's
/// default key-value mapping drops them) and `from_path` for `moved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// Structural path: in the new document for `added`/`changed`/
    /// `moved`, in the old document for `removed`.
    pub path: String,
    /// One of [`KINDS`].
    pub kind: String,
    /// Demodulized CoreModel class name (`ParagraphBlock`, `TableRow`, …).
    pub element_class: String,
    /// The old element's summary (nil for `added`).
    #[serde(default, skip_serializing_if = "is_blank")]
    pub before: Option<String>,
    /// The new element's summary (nil for `removed`).
    #[serde(default, skip_serializing_if = "is_blank")]
    pub after: Option<String>,
    /// The old path of a `moved` element.
    #[serde(default, skip_serializing_if = "is_blank")]
    pub from_path: Option<String>,
}

/// Whether a change field is omitted on the wire: nil or the empty
/// string, which lutaml drops from the generated JSON by default.
fn is_blank(value: &Option<String>) -> bool {
    value.as_deref().is_none_or(str::is_empty)
}

impl Change {
    /// The result of comparing two documents: the ordered changes.
    pub fn is_added(&self) -> bool {
        self.kind == "added"
    }

    pub fn is_removed(&self) -> bool {
        self.kind == "removed"
    }

    pub fn is_changed(&self) -> bool {
        self.kind == "changed"
    }

    pub fn is_moved(&self) -> bool {
        self.kind == "moved"
    }
}

/// The report document Ruby's `ceradoc diff --format json` emits: the
/// `changes` collection is always on the wire, empty included.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Report {
    #[serde(default)]
    pub changes: Vec<Change>,
}

impl Report {
    /// Whether the documents differ semantically.
    pub fn changed(&self) -> bool {
        !self.changes.is_empty()
    }
}

/// Semantic diff of two CoreModel hub JSON documents: the ordered list
/// of changes, byte-identical (as JSON values) to Ruby's
/// `Ceradoc::Diff.compare(a, b).changes`.
pub fn diff_core(a_core_json: &str, b_core_json: &str) -> Result<Vec<Change>, String> {
    let a = parse_core(a_core_json, "a")?;
    let b = parse_core(b_core_json, "b")?;
    Ok(compare_core(&a, &b))
}

/// Like [`diff_core`], returning the Ruby `Report` wire document
/// (`{"changes": [...]}`) as a JSON value.
pub fn diff_core_report(a_core_json: &str, b_core_json: &str) -> Result<Value, String> {
    Ok(report_value(&diff_core(a_core_json, b_core_json)?))
}

/// Semantic diff of two parsed CoreModel hub JSON documents.
pub fn compare_core(a: &Value, b: &Value) -> Vec<Change> {
    Comparator::default().compare(a, b)
}

/// The JSON value of a change list in the Ruby `Report` wire shape:
/// `{"changes": []}` when the documents are semantically equal.
pub fn report_value(changes: &[Change]) -> Value {
    serde_json::to_value(Report {
        changes: changes.to_vec(),
    })
    .expect("report serializes")
}

fn parse_core(json: &str, side: &str) -> Result<Value, String> {
    serde_json::from_str(json).map_err(|e| format!("{side} core json: {e}"))
}

// ---------------------------------------------------------------------------
// The comparator — the Ruby `Ceradoc::Diff::Comparator` walk
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Comparator {
    changes: Vec<Change>,
}

impl Comparator {
    fn compare(mut self, old_root: &Value, new_root: &Value) -> Vec<Change> {
        self.compare_roots(old_root, new_root);
        self.changes
    }

    fn compare_roots(&mut self, old_root: &Value, new_root: &Value) {
        match (is_model(old_root), is_model(new_root)) {
            (false, false) => {}
            (false, true) => {
                let path = element_name(new_root);
                self.changes.push(Change::added(&path, new_root));
            }
            (true, false) => {
                let path = element_name(old_root);
                self.changes.push(Change::removed(&path, old_root));
            }
            (true, true) if class_of(old_root) != class_of(new_root) => {
                let old_path = element_name(old_root);
                let new_path = element_name(new_root);
                self.changes.push(Change::removed(&old_path, old_root));
                self.changes.push(Change::added(&new_path, new_root));
            }
            _ => self.compare_root_pair(old_root, new_root),
        }
    }

    /// The root's own attributes (document title, metadata) sit at the
    /// root's name; its children start at the first segment.
    fn compare_root_pair(&mut self, old_root: &Value, new_root: &Value) {
        if !own_equal(old_root, new_root) {
            let path = element_name(old_root);
            self.changes
                .push(Change::changed(&path, old_root, new_root));
        }
        self.compare_children(old_root, new_root, &Path::default());
    }

    fn compare_pair(&mut self, old_element: &Value, new_element: &Value, path: &Path) {
        if !own_equal(old_element, new_element) {
            self.changes
                .push(Change::changed(&path.to_string(), old_element, new_element));
        }
        self.compare_children(old_element, new_element, path);
    }

    fn compare_children(&mut self, old_parent: &Value, new_parent: &Value, path: &Path) {
        let old_children = container_children(old_parent);
        let new_children = container_children(new_parent);
        if old_children.is_empty() && new_children.is_empty() {
            return;
        }

        let alignment = Alignment::new(&old_children, &new_children);
        let mut pending_removed = alignment.removed.clone();

        for (new_index, new_child) in new_children.iter().enumerate() {
            let Some((kind, old_index)) = alignment.matches[new_index] else {
                let path = child_path(&new_children, new_index, path);
                self.changes
                    .push(Change::added(&path.to_string(), new_child));
                continue;
            };

            let old_child = old_children[old_index];
            self.flush_removed(&old_children, &mut pending_removed, old_index, path);
            let next_path = child_path(&new_children, new_index, path);
            if kind == MatchKind::Moved {
                let from_path = child_path(&old_children, old_index, path);
                self.changes.push(Change::moved(
                    &next_path.to_string(),
                    old_child,
                    new_child,
                    &from_path.to_string(),
                ));
            }
            self.compare_pair(old_child, new_child, &next_path);
        }

        self.flush_removed(
            &old_children,
            &mut pending_removed,
            old_children.len(),
            path,
        );
    }

    /// Removals before the matched old child are emitted at their old
    /// positions so the report reads in document order.
    fn flush_removed(
        &mut self,
        old_children: &[&Value],
        pending_removed: &mut Vec<usize>,
        limit: usize,
        path: &Path,
    ) {
        let due: Vec<usize> = pending_removed
            .iter()
            .copied()
            .filter(|&index| index < limit)
            .collect();
        for index in due {
            pending_removed.retain(|&pending| pending != index);
            let old_path = child_path(old_children, index, path);
            self.changes
                .push(Change::removed(&old_path.to_string(), old_children[index]));
        }
    }
}

// ---------------------------------------------------------------------------
// Alignment — the Ruby `Ceradoc::Diff::Alignment` + `Lcs`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MatchKind {
    Same,
    Moved,
    Changed,
}

/// A new sibling index pairs with an old sibling index.
type Match = Option<(MatchKind, usize)>;

struct Alignment {
    /// new index => (kind, old index)
    matches: Vec<Match>,
    /// old indexes that pair with nothing, in old order
    removed: Vec<usize>,
}

impl Alignment {
    fn new(old_children: &[&Value], new_children: &[&Value]) -> Self {
        let old_keys: Vec<String> = old_children.iter().map(|child| key(child)).collect();
        let new_keys: Vec<String> = new_children.iter().map(|child| key(child)).collect();
        let mut matches: Vec<Match> = vec![None; new_children.len()];

        // Step 1: the LCS over the keys.
        let mut matched_old = vec![false; old_children.len()];
        for (old_index, new_index) in lcs_pairs(&old_keys, &new_keys) {
            matches[new_index] = Some((MatchKind::Same, old_index));
            matched_old[old_index] = true;
        }
        let mut free_old: Vec<usize> = (0..old_children.len())
            .filter(|&index| !matched_old[index])
            .collect();
        let mut free_new: Vec<usize> = (0..new_children.len())
            .filter(|&index| matches[index].is_none())
            .collect();

        // Step 2: identical keys out of order are the same element moved.
        free_new.retain(|&new_index| {
            let found = free_old
                .iter()
                .copied()
                .find(|&candidate| old_keys[candidate] == new_keys[new_index]);
            let Some(old_index) = found else {
                return true;
            };
            matches[new_index] = Some((MatchKind::Moved, old_index));
            free_old.retain(|&candidate| candidate != old_index);
            false
        });

        // Step 3: the remaining same-class pairs, in order, are changed.
        for new_index in free_new {
            let found = free_old.iter().copied().find(|&candidate| {
                class_of(old_children[candidate]) == class_of(new_children[new_index])
            });
            let Some(old_index) = found else {
                continue;
            };
            matches[new_index] = Some((MatchKind::Changed, old_index));
            free_old.retain(|&candidate| candidate != old_index);
        }

        Alignment {
            matches,
            removed: free_old,
        }
    }
}

/// The cheap alignment key of a container child: its class, its summary
/// text and the number of its container children.
fn key(element: &Value) -> String {
    format!(
        "{}|{}|{}",
        class_of(element),
        summary(element),
        container_children(element).len()
    )
}

/// Longest-common-subsequence alignment of two key sequences: one
/// longest common subsequence as index pairs, in order.
fn lcs_pairs(left: &[String], right: &[String]) -> Vec<(usize, usize)> {
    if left.is_empty() || right.is_empty() {
        return Vec::new();
    }
    let n = left.len();
    let m = right.len();
    // table[i][j] is the LCS length of left[i..] and right[j..].
    let mut table = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if left[i] == right[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if left[i] == right[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

// ---------------------------------------------------------------------------
// Paths — the Ruby `Ceradoc::Diff::Path`
// ---------------------------------------------------------------------------

/// A structural path: `/`-separated `name[ordinal]` segments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Path {
    segments: Vec<(String, usize)>,
}

impl Path {
    fn child(&self, name: &str, ordinal: usize) -> Self {
        let mut segments = self.segments.clone();
        segments.push((name.to_string(), ordinal));
        Self { segments }
    }

    fn display(&self) -> String {
        self.segments
            .iter()
            .map(|(name, ordinal)| format!("{name}[{ordinal}]"))
            .collect::<Vec<_>>()
            .join("/")
    }
}

impl std::fmt::Display for Path {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.display())
    }
}

fn child_path(siblings: &[&Value], index: usize, parent: &Path) -> Path {
    let name = element_name(siblings[index]);
    let ordinal = siblings[..=index]
        .iter()
        .filter(|sibling| element_name(sibling) == name)
        .count();
    parent.child(&name, ordinal)
}

// ---------------------------------------------------------------------------
// The model helpers — CoreModel JSON is `{"type": <class>, ...}` maps
// ---------------------------------------------------------------------------

fn is_model(value: &Value) -> bool {
    value
        .as_object()
        .and_then(|map| map.get("type"))
        .is_some_and(Value::is_string)
}

fn class_of(value: &Value) -> &str {
    value
        .as_object()
        .and_then(|map| map.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn string_attr<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    value.get(name).and_then(Value::as_str)
}

fn is_structural_class(class: &str) -> bool {
    matches!(
        class,
        "DocumentElement" | "SectionElement" | "PreambleElement" | "HeaderElement"
    )
}

/// The `element_type_name` of a StructuralElement subclass.
fn structural_element_type(class: &str) -> Option<&'static str> {
    match class {
        "DocumentElement" => Some("document"),
        "SectionElement" => Some("section"),
        "PreambleElement" => Some("preamble"),
        "HeaderElement" => Some("header"),
        _ => None,
    }
}

/// The `self.semantic_type` a Block subclass overrides.
fn block_semantic_type(class: &str) -> Option<&'static str> {
    match class {
        "AbstractBlock" => Some("abstract"),
        "CommentBlock" => Some("comment"),
        "EmbeddedContent" => Some("embedded_content"),
        "ExampleBlock" => Some("example"),
        "FrontmatterBlock" => Some("frontmatter"),
        "HorizontalRuleBlock" => Some("horizontal_rule"),
        "ListingBlock" => Some("listing"),
        "LiteralBlock" => Some("literal"),
        "OpenBlock" => Some("open"),
        "ParagraphBlock" => Some("paragraph"),
        "PartintroBlock" => Some("partintro"),
        "PassBlock" => Some("pass"),
        "QuoteBlock" => Some("quote"),
        "ReviewerBlock" => Some("reviewer"),
        "SidebarBlock" => Some("sidebar"),
        "SourceBlock" => Some("source_code"),
        "StemBlock" => Some("stem"),
        "VerseBlock" => Some("verse"),
        _ => None,
    }
}

/// Block and every Block subclass (`class X < Block`).
fn is_block_class(class: &str) -> bool {
    class == "Block" || class == "AnnotationBlock" || block_semantic_type(class).is_some()
}

/// The classes that include `ChildrenContent` (and so `HasChildren`):
/// Block subclasses, ListItem, TableCell, BibliographyEntry and
/// InlineElement subclasses.
fn includes_children_content(class: &str) -> bool {
    is_block_class(class)
        || matches!(class, "ListItem" | "TableCell" | "BibliographyEntry")
        || is_inline_class(class)
}

/// InlineElement and its typed subclasses (`is_a?(CoreModel::InlineElement)`).
fn is_inline_class(class: &str) -> bool {
    matches!(
        class,
        "InlineElement"
            | "BoldElement"
            | "ItalicElement"
            | "MonospaceElement"
            | "UnderlineElement"
            | "StrikethroughElement"
            | "SubscriptElement"
            | "SuperscriptElement"
            | "HighlightElement"
            | "LinkElement"
            | "CrossReferenceElement"
            | "CitationElement"
            | "StemElement"
            | "FootnoteElement"
            | "HardLineBreakElement"
            | "TextElement"
            | "SpanElement"
            | "TermElement"
            | "LineBreakElement"
            | "RawInlineElement"
    )
}

/// `include HasChildren`: StructuralElement, the `ChildrenContent`
/// classes and Term.
fn has_children(class: &str) -> bool {
    is_structural_class(class) || includes_children_content(class) || class == "Term"
}

fn is_inline(value: &Value) -> bool {
    !is_model(value) || matches!(class_of(value), "TextContent") || is_inline_class(class_of(value))
}

/// The selector spelling of an element — Ruby's `Query.element_name`.
fn element_name(value: &Value) -> String {
    let class = class_of(value);
    if let Some(name) = structural_element_type(class) {
        return name.to_string();
    }
    if is_block_class(class) {
        if let Some(name) = block_semantic_type(class) {
            return name.to_string();
        }
        if let Some(semantic) = string_attr(value, "block_semantic_type") {
            return semantic.to_lowercase();
        }
    }
    snake_case(class)
}

/// `Selector.class_to_query_name`: demodulized, snake_cased
/// (`ListItem -> list_item`).
fn snake_case(class: &str) -> String {
    let mut out = String::new();
    for ch in class.chars() {
        if ch.is_ascii_uppercase() {
            out.push('_');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    if out.starts_with('_') {
        out.remove(0);
    }
    out.to_lowercase()
}

// ---------------------------------------------------------------------------
// Slots — the Ruby `Ceradoc::Diff::Slots`
// ---------------------------------------------------------------------------

/// The container children the comparator descends, in document order.
fn container_children(value: &Value) -> Vec<&Value> {
    match class_of(value) {
        "Table" => model_items(value, "rows"),
        "TableRow" => model_items(value, "cells"),
        "ListBlock" => model_items(value, "items"),
        "ListItem" => {
            let mut out = block_children(value);
            if let Some(nested) = value.get("nested_list") {
                if is_model(nested) {
                    out.push(nested);
                }
            }
            out
        }
        class if is_structural_class(class) || has_children(class) => block_children(value),
        _ => Vec::new(),
    }
}

fn model_items<'a>(value: &'a Value, key: &str) -> Vec<&'a Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter(|item| is_model(item)).collect())
        .unwrap_or_default()
}

fn children_of(value: &Value) -> Vec<&Value> {
    value
        .get("children")
        .and_then(Value::as_array)
        .map(|items| items.iter().collect())
        .unwrap_or_default()
}

fn block_children(value: &Value) -> Vec<&Value> {
    children_of(value)
        .into_iter()
        .filter(|child| !is_inline(child))
        .collect()
}

/// The inline children of an element — the part of a mixed `children`
/// collection that is compared as an own attribute.
fn inline_children(value: &Value) -> Vec<&Value> {
    if !has_children(class_of(value)) {
        return Vec::new();
    }
    children_of(value)
        .into_iter()
        .filter(|child| is_inline(child))
        .collect()
}

/// The attributes of a class the comparator handles as a whole
/// container slot.
fn slot_attributes(class: &str) -> &'static [&'static str] {
    match class {
        "Table" => &["rows"],
        "TableRow" => &["cells"],
        "ListBlock" => &["items"],
        "ListItem" => &["nested_list"],
        _ => &[],
    }
}

// ---------------------------------------------------------------------------
// Summary — the Ruby `Ceradoc::Diff::Summary`
// ---------------------------------------------------------------------------

/// The human text of an element: its title where it has one, else its
/// display text, else the text of its first container children —
/// whitespace-collapsed and bounded. Empty for structure that carries no
/// text at all.
fn summary(element: &Value) -> String {
    let text = collapse_whitespace(&text_of(element));
    let length = text.chars().count();
    if length > SUMMARY_MAX_LENGTH {
        let mut bounded: String = text.chars().take(SUMMARY_MAX_LENGTH).collect();
        bounded.push('…');
        bounded
    } else {
        text
    }
}

fn text_of(element: &Value) -> String {
    if !is_model(element) {
        return scalar_text(element);
    }
    let title = ruby_strip(string_attr(element, "title").unwrap_or(""));
    if !title.is_empty() {
        return title.to_string();
    }
    let display = display_text(element);
    let text = ruby_strip(&display);
    if !text.is_empty() {
        return text.to_string();
    }
    container_children(element)
        .into_iter()
        .take(SUMMARY_MAX_CHILDREN)
        .map(summary)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" | ")
}

/// `Base#display_text`: `ChildrenContent` classes flatten `content` or
/// their children; Link/Image show their label; TextContent its text.
fn display_text(element: &Value) -> String {
    match class_of(element) {
        "TextContent" => string_attr(element, "text").unwrap_or("").to_string(),
        "LinkElement" => string_attr(element, "content").unwrap_or("").to_string(),
        "Image" => string_attr(element, "alt").unwrap_or("").to_string(),
        "BibliographyEntry" => {
            let label = ["document_id", "anchor_name"]
                .iter()
                .find_map(|name| string_attr(element, name))
                .unwrap_or("");
            let reference = string_attr(element, "ref_text").unwrap_or("");
            if label.is_empty() {
                reference.to_string()
            } else {
                format!("{label}: {reference}")
            }
        }
        class if includes_children_content(class) => children_content_display_text(element),
        _ => String::new(),
    }
}

/// `ChildrenContent#display_text`: `content` when there are no children
/// or they are all plain text, else the children's display text.
fn children_content_display_text(element: &Value) -> String {
    let children = children_of(element);
    let content = string_attr(element, "content");
    if children.is_empty() {
        return content.unwrap_or("").to_string();
    }
    let all_text = children
        .iter()
        .all(|child| is_model(child) && class_of(child) == "TextContent");
    if let (Some(content), true) = (content, all_text) {
        return content.to_string();
    }
    children
        .into_iter()
        .map(child_display_text)
        .collect::<String>()
}

fn child_display_text(child: &Value) -> String {
    if is_model(child) {
        display_text(child)
    } else {
        scalar_text(child)
    }
}

/// Ruby `to_s` of a scalar JSON value (and the JSON text of a structure).
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Ruby `String#strip`: whitespace and NUL at the edges.
fn ruby_strip(text: &str) -> &str {
    fn edge(ch: char) -> bool {
        matches!(ch, ' ' | '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | '\0')
    }
    text.trim_matches(edge)
}

/// Ruby `gsub(/\s+/, ' ')` over ASCII whitespace.
fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r') {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    ruby_strip(&out).to_string()
}

// ---------------------------------------------------------------------------
// Own-attribute equality — CoreModel generated equality minus volatile
// and descended slots
// ---------------------------------------------------------------------------

/// The element's own attribute names: every declared attribute except
/// the volatile source line and the container slots the comparator
/// descends.
fn own_attribute_names(class: &str, element: &Value, other: &Value) -> Vec<String> {
    let slots = slot_attributes(class);
    let declared = declared_attribute_names(class, element, other);
    declared
        .into_iter()
        .filter(|name| !VOLATILE.contains(&name.as_str()) && !slots.contains(&name.as_str()))
        .collect()
}

fn declared_attribute_names(class: &str, element: &Value, other: &Value) -> Vec<String> {
    if let Some(records) = wire::attr_records(CORE_LAYER, class) {
        if let Some(records) = records.as_array() {
            return records
                .iter()
                .filter_map(|record| record.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect();
        }
    }
    // Unknown class: fall back to the keys the two sides carry.
    let mut names: Vec<String> = Vec::new();
    for map in [element.as_object(), other.as_object()]
        .into_iter()
        .flatten()
    {
        for key in map.keys() {
            if !names.contains(key) {
                names.push(key.clone());
            }
        }
    }
    names
}

fn own_equal(old_element: &Value, new_element: &Value) -> bool {
    if !is_model(old_element) || !is_model(new_element) {
        return false;
    }
    let class = class_of(old_element);
    if class != class_of(new_element) {
        return false;
    }
    own_attribute_names(class, old_element, new_element)
        .iter()
        .all(|name| own_value_equal(old_element, new_element, name))
}

fn own_value_equal(old_element: &Value, new_element: &Value, name: &str) -> bool {
    if name == "children" {
        let old_inline = inline_children(old_element);
        let new_inline = inline_children(new_element);
        return old_inline.len() == new_inline.len()
            && old_inline
                .iter()
                .zip(&new_inline)
                .all(|(left, right)| value_equal(left, right));
    }
    let class = class_of(old_element);
    match (attr_value(old_element, name), attr_value(new_element, name)) {
        (Some(left), Some(right)) => value_equal(left, right),
        (None, None) => true,
        (Some(left), None) => value_equal(left, &default_value(class, name)),
        (None, Some(right)) => value_equal(&default_value(class, name), right),
    }
}

/// The attribute value on the wire; JSON null is the Ruby nil.
fn attr_value<'a>(element: &'a Value, name: &str) -> Option<&'a Value> {
    element.get(name).filter(|value| !value.is_null())
}

/// The default-constructed value of an attribute (the schema's
/// `default_wire`), or nil when the model declares no default.
fn default_value(class: &str, name: &str) -> Value {
    wire::default_wire(CORE_LAYER, class)
        .and_then(|defaults| defaults.get(name).cloned())
        .unwrap_or(Value::Null)
}

/// Semantic equality of an attribute value: CoreModel nodes compare by
/// their own attributes recursively, with the volatile source line
/// excluded at every depth.
fn value_equal(left: &Value, right: &Value) -> bool {
    if is_model(left) {
        return is_model(right) && class_of(left) == class_of(right) && own_equal(left, right);
    }
    match (left, right) {
        (Value::Array(left_items), Value::Array(right_items)) => {
            left_items.len() == right_items.len()
                && left_items
                    .iter()
                    .zip(right_items)
                    .all(|(a, b)| value_equal(a, b))
        }
        (Value::Array(_), _) => false,
        _ => left == right,
    }
}

// ---------------------------------------------------------------------------
// Change constructors
// ---------------------------------------------------------------------------

impl Change {
    fn added(path: &str, element: &Value) -> Self {
        Self {
            path: path.to_string(),
            kind: "added".to_string(),
            element_class: class_of(element).to_string(),
            before: None,
            after: Some(summary(element)),
            from_path: None,
        }
    }

    fn removed(path: &str, element: &Value) -> Self {
        Self {
            path: path.to_string(),
            kind: "removed".to_string(),
            element_class: class_of(element).to_string(),
            before: Some(summary(element)),
            after: None,
            from_path: None,
        }
    }

    fn changed(path: &str, old_element: &Value, new_element: &Value) -> Self {
        Self {
            path: path.to_string(),
            kind: "changed".to_string(),
            element_class: class_of(old_element).to_string(),
            before: Some(summary(old_element)),
            after: Some(summary(new_element)),
            from_path: None,
        }
    }

    fn moved(path: &str, old_element: &Value, new_element: &Value, from_path: &str) -> Self {
        Self {
            path: path.to_string(),
            kind: "moved".to_string(),
            element_class: class_of(old_element).to_string(),
            before: Some(summary(old_element)),
            after: Some(summary(new_element)),
            from_path: Some(from_path.to_string()),
        }
    }
}
