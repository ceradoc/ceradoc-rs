//! Runnable quickstart for the ceradoc crate.
//!
//! cargo run --example quickstart

fn main() -> Result<(), ceradoc::Error> {
    let artifact = ceradoc::ADOC_ARTIFACT;
    let source = "= Title\n\n== Section\n\nHello *world*.\n";

    let model = ceradoc::parse(artifact, "document", source)?;
    println!("format model: {}", model["model"]);

    let engine = ceradoc::Engine::new(artifact)?;
    let core = engine.parse_to_core(source)?;
    println!("core model: {}", core["type"]);

    let adoc = engine.serialize_core_to_adoc(&core)?;
    println!("round-tripped AsciiDoc:\n{adoc}");

    let markdown = engine.convert_asciidoc_to_markdown(source)?;
    println!("Markdown:\n{markdown}");

    let md_model = ceradoc::parse_markdown(&markdown)?;
    let md_core = ceradoc::md_to_core(&md_model)?;
    let md_serialized = ceradoc::serialize_md_model(&md_model)?;
    println!("markdown core model: {}", md_core["type"]);
    println!("markdown serialized model:\n{md_serialized}");

    Ok(())
}
