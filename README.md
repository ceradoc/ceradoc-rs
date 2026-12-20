# ceradoc-rs

The Rust core for Ceradoc: a sealed-PARG PEG engine (parsanol-rs) executing
the AsciiDoc and Markdown grammars, typed wire IR, and the AsciiDoc/Markdown
to/from CoreModel transforms and serializers.

```rust
let artifact = std::fs::read_to_string("grammar/ceradoc-adoc.artifact.json")?;
let inflated = ceradoc::parse(&artifact, "document", "= Title\n\nhello\n")?;
```

Other runtimes bind this crate from their own repositories:
`ceradoc-ruby` (magnus), `ceradoc-py` (pyo3), `ceradoc-ts` (wasm-bindgen).
