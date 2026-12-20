//! Native Rust implementations of the Markdown bindings hooks. Filled in
//! by the Markdown inflated-tree parity work; the dispatch entry exists
//! so the shared hook router is complete.

/// Apply a named Markdown hook to the inflated attributes of one bound node.
pub(crate) fn apply(
    name: &str,
    _attrs: serde_json::Map<String, serde_json::Value>,
) -> Result<serde_json::Value, crate::Error> {
    Err(format!(
        "Markdown hook {name:?} is not implemented in Rust yet"
    ))
}
