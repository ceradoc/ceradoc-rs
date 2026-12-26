//! The `conformance` package: replays the sealed parity vector corpus
//! from ceradoc-ruby through the ceradoc-rs engine (#670).
//!
//! ```console
//! cargo run -p conformance -- --vectors roundtrip/vectors
//! ```

fn main() -> std::process::ExitCode {
    ceradoc::conformance_runner::main()
}
