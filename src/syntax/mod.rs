//! Pattern -> JavaScript translation.
//!
//! This module compiles on **every** target and has no JS dependencies at all
//! (DESIGN.md 4). Translation is a pure function of `(pattern, options)`, so the
//! entire transpiler is testable with a plain `cargo test` on the host, and the
//! differential fuzzer can compare it against the real `regex` crate without a
//! wasm toolchain in the loop.

pub mod analyze;
pub mod emit;
pub mod error;
pub mod fmt;
pub mod options;
pub mod parser;
pub mod tape;
pub mod unicode;

#[rustfmt::skip]
mod unicode_names;

pub use crate::syntax::analyze::{CaseMode, GroupMap};
pub use crate::syntax::emit::JsProgram;
pub use crate::syntax::error::{Error, ErrorCode, ErrorKind, UNSUPPORTED_PREFIX};
pub use crate::syntax::options::{Flags, Options};
pub use crate::syntax::unicode_names::UCD_VERSION;

/// Translates a `regex` pattern into an equivalent JavaScript `RegExp` program.
///
/// Errors are either ordinary syntax errors (upstream rejects the pattern too)
/// or web-backend rejections (upstream accepts it, JS cannot express it);
/// `Error::is_unsupported` tells them apart.
pub fn transpile(pattern: &str, opts: &Options) -> Result<JsProgram, Error> {
    let parsed = parser::parse(pattern, opts)?;
    let analysis = analyze::analyze(pattern, &parsed, opts)?;
    emit::emit(pattern, &parsed.tape, opts, &analysis)
}
