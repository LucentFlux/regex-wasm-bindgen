//! `regex::Error`, re-declared.
//!
//! The variants and `#[non_exhaustive]` match upstream exactly (DESIGN.md 7.5).
//! `CompiledTooBig` exists but is never produced here: there is no compiled
//! program to bound, so `size_limit` is inert on the web backend.
//!
//! `Display` and `Debug` are hand-written rather than `write!`-based, and for
//! the same reason the transpiler's messages are: this is the type every
//! `Regex::new(..).unwrap()` formats, so a `{}` on the `usize` here would put
//! `Formatter::pad_integral` -- and the rest of `core::fmt` behind it -- in
//! every user's `.wasm`.

use alloc::string::String;
use core::fmt;

use crate::syntax::fmt::push_dec;

/// An error that occurred during parsing or compiling a regular expression.
#[non_exhaustive]
#[derive(Clone, PartialEq)]
pub enum Error {
    /// A syntax error.
    ///
    /// On the web backend this also carries the constructs that parse fine but
    /// cannot be translated faithfully; those messages begin with
    /// `unsupported on web backend:` (see `SUPPORT.md`).
    Syntax(String),
    /// The compiled program exceeded the set size limit.
    ///
    /// Never returned by the web backend.
    CompiledTooBig(usize),
}

impl Error {
    fn too_big(limit: usize) -> String {
        let mut out = String::from("Compiled regex exceeds size limit of ");
        push_dec(&mut out, limit);
        out.push_str(" bytes.");
        out
    }
}

impl std::error::Error for Error {}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::Syntax(ref err) => f.write_str(err),
            Error::CompiledTooBig(limit) => f.write_str(&Error::too_big(limit)),
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::Syntax(ref err) => {
                f.write_str("Syntax(\n")?;
                f.write_str(err)?;
                f.write_str("\n)")
            }
            Error::CompiledTooBig(limit) => {
                f.write_str("CompiledTooBig(")?;
                let mut n = String::new();
                push_dec(&mut n, limit);
                f.write_str(&n)?;
                f.write_str(")")
            }
        }
    }
}

impl From<crate::syntax::Error> for Error {
    fn from(err: crate::syntax::Error) -> Error {
        Error::Syntax(err.render())
    }
}
