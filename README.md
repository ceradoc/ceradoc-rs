# ceradoc-rs

The Rust core for [Ceradoc](https://www.ceradoc.org): a sealed-PARG PEG
engine executing the AsciiDoc, Markdown, LaTeX, Selagraph, reStructuredText
and CHAM grammars through their embedded model-bindings tables, a typed wire
IR, the per-format CoreModel transforms and serializers, the ODT/DOCX ZIP/XML
container lanes, and the OSCAL catalog serializer.

This crate is the single engine behind all Ceradoc runtime bindings:

- Ruby — [`ceradoc-ruby`](https://github.com/ceradoc/ceradoc-ruby) (`ceradoc` gem)
- Rust — this crate, published on crates.io as `ceradoc`
- Python — [`ceradoc-py`](https://github.com/ceradoc/ceradoc-py) (`ceradoc` wheel)
- TypeScript/WASM — [`ceradoc-ts`](https://github.com/ceradoc/ceradoc-ts) (`ceradoc` npm package)

All projections pass the same sealed parity vector corpus and share the
`schema/model_schema.json` model definitions.

## Scope and ownership

Ceradoc is a **processor for multiple syntaxes**: it reads and writes the
carrier syntaxes (AsciiDoc, Markdown, LaTeX, reStructuredText, Selagraph
syntax and CHAM), transforms each format model to and from the canonical
CoreModel hub, and carries the container, HTML, Mirror and OSCAL lanes above.

- **Ceradoc** (this crate and its runtime bindings) owns carrier-syntax
  processing: sealed-PARG parsing and serialization, the per-format CoreModel
  transforms and serializers, and the shared model-schema definitions.
- **The Selagraph engine** ([`selagraph-rs`](https://github.com/selagraph/selagraph-rs))
  owns the Selagraph language model layer: evaluation of interpretive
  programs, contexts, rule derivation, assertions, LML vocabulary tables and
  materialization of Selagraph model instances. Ceradoc's Selagraph spoke
  carries a Selagraph document between its syntax and the canonical
  CoreModel; it is not a second Selagraph evaluator.
- **Metanorma** is the publishing document, model and graph toolchain that
  consumes Ceradoc's canonical model.

A **document profile** is the Metanorma flavour document scheme — the labels
that say what a node means for downstream processing — assigned at the
Ceradoc layer whatever syntax the document arrived in: an AsciiDoc section
heading `Bibliography` (or the `[bibliography]` style) labels the section
`bibliography`, a `NOTE:` admonition labels the block `note`, an example
block labels it `example`, and a Selagraph typed section carries the same
kind of label (`type: iso-standard.section.scope`). A document profile
belongs to the Ceradoc layer and is consumed within Metanorma. It is **not**
LutaML LML: LML is the model-schema language of the `lml` feature below,
which delegates wholly to `lutaml-rs`; no surface of this crate asks
`lutaml-rs` or any other LutaML parser to read Selagraph profile syntax. The
cross-syntax label layer is tracked in ceradoc/ceradoc-ruby#783.

### The `lml` feature: a Ceradoc-owned compatibility surface

`src/lml.rs` (cargo feature `lml`) is kept as a **Ceradoc-owned
compatibility and processor surface** for the LutaML Model Language
model-schema lane: it compiles an LML schema to the shared vocabulary table
and fills, validates and materializes model instances by delegating to
`lutaml-rs`'s `LmlRuntime` — it implements no Selagraph language rule and
parses no Selagraph or document-profile syntax. The Ruby
`Ceradoc::Selagraph` evaluator and import paths
(`Ceradoc::Selagraph::Evaluator`, `Vocabulary`, `ImportedSchema`) resolve
`use … from` through this same `lml_import`, so Ruby carries no LML reader or
private LML parser of its own.

Migration plan: the module stays behind the same JSON wire across the Rust,
Ruby, Python and TypeScript bindings until the `selagraph-rs` engine is
exposed to the Ceradoc runtimes; that later change can replace the
`ceradoc-rs` delegation with a call into the Selagraph engine without
changing the bindings' surface. Until then, no new LML or document-profile
parsing belongs in `ceradoc-rs`. The decision and this plan are recorded in
ceradoc-rs#73.

## Install

```toml
[dependencies]
ceradoc = "0.1"
```

The crate ships the sealed grammar artifacts and the shared model schema, so
there are no runtime assets to install separately.

## Quick start

```rust
fn main() -> Result<(), ceradoc::Error> {
    // The sealed AsciiDoc grammar ships with the crate.
    let artifact = ceradoc::ADOC_ARTIFACT;

    // Parse + inflate the AsciiDoc format model.
    let model = ceradoc::parse(artifact, "document", "= Title\n\nhello\n")?;

    // AsciiDoc -> CoreModel hub JSON.
    let engine = ceradoc::Engine::new(artifact)?;
    let core = engine.parse_to_core("= Title\n\nhello\n")?;

    // CoreModel -> AsciiDoc text.
    let adoc = engine.serialize_core_to_adoc(&core)?;

    // Bytes-in -> bytes-out AsciiDoc -> Markdown conversion.
    let markdown = engine.convert_asciidoc_to_markdown("= Title\n\nhello\n")?;

    println!("{model}\n{adoc}\n{markdown}");
    Ok(())
}
```

See `examples/quickstart.rs` for a runnable example:

```bash
cargo run --example quickstart
```

## API

| Function | Purpose |
| --- | --- |
| `ADOC_ARTIFACT` / `MARKDOWN_ARTIFACT` | bundled sealed grammar artifacts |
| `LATEX_ARTIFACT` / `SELAGRAPH_ARTIFACT` / `RST_ARTIFACT` / `CHAM_ARTIFACT` | bundled sealed grammar artifacts |
| `cham_to_core(model)` / `cham_from_core(core)` / `serialize_cham_model(model)` | CHAM format model ↔ CoreModel hub and CHAM serializer |
| `oscal_from_core(core)` / `core_to_oscal(core, format, pretty, uuid)` | CoreModel → OSCAL catalog model and JSON/YAML/XML serializer |
| `parse(artifact, entry, input)` | parse + inflate to format-model JSON |
| `parse_shape(artifact, entry, input)` | raw capture tree (position-annotated terminals) |
| `parse_with_groups(artifact, entry, input, groups)` | parse + inflate with a rule-group filter |
| `inflate(artifact, raw)` | apply the embedded model-bindings table |
| `parse_markdown(input)` | parse Markdown into the format-model JSON |
| `md_to_core(model)` / `md_from_core(core)` | Markdown format model ↔ CoreModel hub transforms |
| `serialize_md_model(model)` | Markdown format model → Markdown text |
| `compile_artifact(source, bindings)` | compile a PARG source into a sealed artifact |
| `Engine::new(artifact)` | loaded engine reused across inputs |
| `Engine::parse_to_core(input)` | AsciiDoc → CoreModel hub |
| `Engine::to_adoc(input)` | AsciiDoc → AsciiDoc through CoreModel |
| `Engine::serialize_core_to_adoc(core)` | CoreModel hub → AsciiDoc text |
| `Engine::convert_asciidoc_to_markdown(input)` | bytes-in/bytes-out AsciiDoc → Markdown |
| `Engine::parse_markdown(input)` | Markdown format-model JSON |
| `Engine::parse_markdown_to_core(input)` | Markdown → CoreModel hub |
| `Engine::serialize_core_to_markdown(core)` | CoreModel hub → Markdown text |
| `Engine::convert_markdown_to_asciidoc(input)` | bytes-in/bytes-out Markdown → AsciiDoc |
| `Engine::parse_cham(input)` / `parse_cham_to_core(input)` | CHAM format-model JSON / CHAM → CoreModel hub |
| `Engine::serialize_core_to_cham(core)` / `to_cham(input)` | CoreModel hub → CHAM text / CHAM → CHAM through CoreModel |
| `Engine::oscal_from_core(core)` / `core_to_oscal(core, format, pretty, uuid)` | CoreModel hub → OSCAL catalog / OSCAL text |
| `convert_many(requests)` | batch conversion: one result per request, in request order |
| `convert_many_with_artifact(requests, artifact)` | batch conversion with an AsciiDoc artifact override |
| `diff_core(a_core, b_core)` / `Engine::diff_core(a, b)` | semantic diff of two CoreModel documents, the Ruby `Ceradoc::Diff` report |
| `Engine::parse_html_to_core(input)` / `html::html_to_core(input)` | HTML → CoreModel hub (moxml-rs + leptris-rs) |
| `Engine::core_to_html(core)` / `html::core_to_html(core)` | CoreModel hub → HTML (moxml-rs + leptris-rs) |
| `Engine::core_to_mirror(core)` / `mirror::core_to_mirror(core)` | CoreModel hub → Mirror (ProseMirror-compatible JSON), the Ruby `Ceradoc::Mirror.transform` port |
| `odt_to_core(bytes)` / `Engine::parse_odt_to_core(bytes)` | ODT package (ZIP bytes) → CoreModel hub |
| `docx_to_core(bytes)` / `Engine::parse_docx_to_core(bytes)` | DOCX package (ZIP bytes) → CoreModel hub |
| `core_to_docx(core)` / `Engine::serialize_core_to_docx(core)` | CoreModel hub → DOCX package (ZIP bytes) |
| `lml_import(lml_text)` (feature `lml`) | compile LML schema text into the sealed vocabulary table |
| `lml_describe(import_json, class_name)` (feature `lml`) | one class's definition from the vocabulary table |
| `lml_fill(import_json, class_name, data_json)` (feature `lml`) | hydrate an instance from a data JSON as the runtime's JSON wire |
| `lml_materialize(import_json, class_name, data_json, format)` (feature `lml`) | fill and serialize through the model's mappings (`json`, `yaml`, `toml`, `xml`) |
| `lml_validate(import_json, class_name, data_json)` (feature `lml`) | validation diagnostics as a JSON list |
| `lml_schema_json(import_json, root)` (feature `lml`) | the runtime's JSON Schema for the vocabulary |

The engine is pure Rust over JSON `Value`s and `String`s; the C ABI is exposed
in `capi` for the Ruby FFI fallback, and the WASM/Python crates wrap the same
functions.

### ODT and DOCX

ODT and DOCX are ZIP/XML container formats, not sealed-PARG grammar lanes:
the engine reads the package in memory (central directory, raw-deflate
entries) and parses `content.xml` / `styles.xml` / `meta.xml` (ODT) or
`word/document.xml`, `word/styles.xml`, `word/numbering.xml` and
`word/footnotes.xml` (DOCX) with moxml's dependency-free XML 1.0 reader.
They are the Rust ports of the Ruby `Ceradoc::Odt` spoke
(`Odt::Package` + `Odt::Parser` + `Odt::Transform::ToCoreModel`) and the Ruby
`Ceradoc::Docx` spoke (`Docx::Transform::ToCoreModel` / `FromCoreModel` on
Uniword).

- **ODT** is an input format in both lanes: `odt_to_core` parses the package
  into the CoreModel hub; there is no ODT writer.
- **DOCX** parses and serializes: `docx_to_core` reads the package and
  `core_to_docx` writes a minimal OPC package (document, styles, numbering,
  footnotes, content types and relationships) deterministically. The
  serializer mirrors `FromCoreModel`'s output structure — the document title
  becomes `docProps/core.xml` (not a body heading), headings become
  `w:pStyle` `HeadingN` paragraphs, lists become `w:numPr` paragraphs backed
  by `word/numbering.xml`, table header rows carry `w:tblHeader`.

Neither lane converts OMML math (`m:oMath`) to LaTeX, lifts header/footer
text into document metadata, or reproduces the Ruby/Uniword `Object#to_s`
fallback on inline images and footnote references (the Rust lanes flatten
those nodes deterministically). The fixture set and expectations live in
`tests/fixtures/odt_*` and `tests/fixtures/docx_*`, generated by the Ruby
lane.

### Batch conversion

`convert_many(&requests)` converts many documents in one call and returns one
result per request, in request order. A failing item is that item's result,
never the batch's:

```rust
use ceradoc::batch::{convert_many, ConvertRequest};

let results = convert_many(&[
    ConvertRequest::new("= Title\n\ntext\n", "asciidoc", "markdown"),
    ConvertRequest::new("= Title\n\n", "asciidoc", "docx"),
]);
assert!(results[0].output().unwrap().starts_with("# Title"));
assert_eq!(results[1].error_code(), Some("unsupported_conversion"));
```

Each result is `{"ok": true, "output": "..."}` or
`{"ok": false, "error": {"code": "...", "message": "..."}}`. Accepted `from`
and `to` formats are the engine's five format lanes — `asciidoc`, `markdown`,
`selagraph`, `latex`, `rst` — matched case-insensitively with the Ruby format
catalog's aliases (`adoc`, `md`/`mdown`/`mkd`, `sel`, `tex`, `restructuredtext`);
every pair of the five is routed through the CoreModel hub. An unknown format
is an `unsupported_conversion` item error; a failed conversion — a document
the target lane cannot model — is `conversion_failed`. Native builds convert
the items over `std::thread::scope` and the WASM build runs the same loop
sequentially — the results are identical either way.

### Semantic diff

`diff_core(a_core_json, b_core_json)` compares two CoreModel hub JSON documents
by meaning and returns the ordered changes — the Rust port of Ruby's
`Ceradoc::Diff` (ceradoc-ruby#707), reproducing `ceradoc diff --format json`:

```rust
use ceradoc::{Engine, ADOC_ARTIFACT};

let engine = Engine::new(ADOC_ARTIFACT)?;
let a = engine.parse_to_core("= Doc\n\n* one\n* two\n")?;
let b = engine.parse_to_core("= Doc\n\n* two\n* one\n* three\n")?;
let report = engine.diff_core(&a, &b)?; // {"changes": [...]}
```

Each change is `{path, kind, element_class, before?, after?, from_path?}` with
`kind` one of `added`, `removed`, `changed` or `moved`. The children of every
container (blocks, list items, table rows, table cells) are aligned with an
LCS over a cheap key — element class, summary text and container-child count;
the remaining same-class pairs, in order, are `changed`, and identical keys left
out of order are `moved` with their old path as `from_path`. `changed` compares
the element's own declared attributes (the `core` layer of the shared schema)
with the volatile `source_line` excluded, so a reformatted document has no
changes. Paths are `/`-separated `name[n]` segments in the query selector
spelling (`section[1]/paragraph[2]`, `table[1]/table_row[2]/table_cell[1]`),
indexing the new document (`removed` indexes the old one). The shared fixture
`tests/fixtures/diff_semantic.json` carries two Ruby-parsed documents and
Ruby's report; every runtime replays it.

### LML model-schema import and fill-in

The opt-in `lml` cargo feature (off by default) is the Ceradoc-owned
compatibility surface for the LML (LutaML Model Language) model-schema lane
(ceradoc-rs#56), shared by Rust, Ruby, Python and TypeScript. Everything
delegates to `lutaml-rs`'s `LmlRuntime` (its parser, compiled model,
executable codecs and schema generator): no LML text is parsed in this crate.
LML is a model-schema language, not a document profile (see "Scope and
ownership": a document profile is the Metanorma flavour document scheme —
labels assigned at the Ceradoc layer for any carrier syntax and consumed
downstream); this lane imports LML model schemas, and no LutaML parser reads
Selagraph profile syntax.

```rust
let vocabulary = ceradoc::lml_import(LML)?;               // {"format":"ceradoc.lml.vocabulary/1", ...}
let described = ceradoc::lml_describe(&vocabulary, "Ceramic")?;
let filled = ceradoc::lml_fill(&vocabulary, "Ceramic", r#"{"location":"Kyoto"}"#)?;
let xml = ceradoc::lml_materialize(&vocabulary, "Ceramic", r#"{"location":"Kyoto"}"#, "xml")?;
let diagnostics = ceradoc::lml_validate(&vocabulary, "Ceramic", r#"{"kiln":"x"}"#)?;
```

`lml_import(lml_text)` compiles LML schema text into the resolved vocabulary
table: `namespaces` (`name`, `uri`, `prefix`), `classes` (attributes with the
resolved type, cardinality, `required`/`optional`, collection, default, value
set, pattern, mapping facets and the declared XML/key-value mappings), `enums`,
`data_types`, `primitives`, `grammars`, the runtime's own LML transfer
`document` the table is derived from, and a `sha256:` `checksum` over the
table's key-sorted canonical JSON. `lml_describe` returns one class's entry
from that same table, so the interpretive and processing modes read one
resolved vocabulary. `lml_fill` hydrates a data JSON (the metadata block /
attribute map) through the runtime's JSON wire and validates required
attributes, cardinality, value sets, patterns and casts; `lml_materialize`
serializes the filled instance through the model's own mappings as `json`,
`yaml`, `toml` or `xml`. `lml_validate` returns the diagnostics as a typed
JSON list — empty when valid — each `{code, severity, message, path,
attribute}` with a stable code (`unknown_class`, `unknown_attribute`,
`required_attribute`, `cardinality_violation`, `enum_violation`,
`pattern_mismatch`, `type_mismatch`, …) and a class-qualified `path`
(`Ceramic.location`). `lml_schema_json` exposes the runtime's JSON Schema.

The shared fixture `tests/fixtures/lml_import.json` carries the Ceramics LML
schema and a data document with the expected import, describe, fill,
materialize and validate outputs; the Rust, Python and TypeScript runtimes
replay it.

## Cross-runtime conformance

The sealed parity vector corpus lives in `ceradoc-ruby`
(`roundtrip/vectors/`: `manifest.yml` plus `.input`/`.json`/`.yaml` per
vector). The `conformance` workspace package replays every vector whose
(format, layer) has a native lane (`native_reach` in the manifest: `parse`
names the format-model layer, `hub` the CoreModel layer) through the Rust
engine:

- the materialized model must equal the sealed `.json` — a failure names the
  vector id and the first diverging node path;
- its canonical serialization must equal the sealed canonical output;
- every manifest checksum must match.

A lane without a native lane is reported as "not covered", never as a pass
(a parse-only format runs its format-model vectors and has its hub vectors
reported as not covered); the per-layer coverage statement is generated from
the manifest, which still carries `native_lane_formats` as a derived view for
runners that predate the per-layer statement. The Python and
TypeScript bindings expose the same runner through the shared
`conformance_manifest` / `conformance_compare` / `conformance_canonical`
helpers in `ceradoc::conformance`.

```bash
cargo run -p conformance -- --vectors /path/to/ceradoc-ruby/roundtrip/vectors
cargo run -p conformance -- --ref main --report conformance-report.json
```

`--ref <commit|tag|branch>` fetches `roundtrip/vectors/` from `ceradoc-ruby`
at that ref so every runtime tests the identical corpus. The JSON report is
the nightly drift artifact (`conformance-nightly.yml`).

## Development

```bash
cargo test --release   # parity, artifact integrity, fuzz/no-panic, perf gates
cargo doc --open       # API documentation
```

The test suite covers the sealed AsciiDoc, Markdown, LaTeX and Selagraph
vectors in `roundtrip/vectors/` plus cross-runtime expected fixtures in
`tests/fixtures/`.
The grammar artifacts and `schema/model_schema.json` are the single source of
truth shared with the other runtime repositories.
