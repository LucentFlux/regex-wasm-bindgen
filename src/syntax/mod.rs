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

pub fn transpile(pattern: &str, opts: &Options) -> Result<JsProgram, Error> {
    let parsed = parser::parse(pattern, opts)?;
    let analysis = analyze::analyze(pattern, &parsed, opts)?;
    emit::emit(pattern, &parsed.tape, opts, &analysis)
}
