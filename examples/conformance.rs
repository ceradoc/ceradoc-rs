//! Cross-runtime conformance runner over the sealed parity vector corpus
//! (#670); see `ceradoc::conformance_runner`.
//!
//! ```console
//! cargo run --example conformance -- --vectors roundtrip/vectors
//! ```
//!
//! The same runner is the `conformance` workspace package:
//! `cargo run -p conformance -- --vectors roundtrip/vectors`.

fn main() -> std::process::ExitCode {
    ceradoc::conformance_runner::main()
}
