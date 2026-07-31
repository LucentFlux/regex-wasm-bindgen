//! `regex::Error`, re-declared.
//!
//! The variants and `#[non_exhaustive]` match upstream exactly (DESIGN.md 7.5).
//! `CompiledTooBig` exists but is never produced here: there is no compiled
//! program to bound, so `size_limit` is inert on the web backend.

use alloc::string::String;
use core::fmt;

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

impl std::error::Error for Error {}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::Syntax(ref err) => err.fmt(f),
            Error::CompiledTooBig(limit) => {
                write!(f, "Compiled regex exceeds size limit of {} bytes.", limit)
            }
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::Syntax(ref err) => {
                writeln!(f, "Syntax(")?;
                writeln!(f, "{}", err)?;
                write!(f, ")")
            }
            Error::CompiledTooBig(limit) => f.debug_tuple("CompiledTooBig").field(&limit).finish(),
        }
    }
}

impl From<crate::syntax::Error> for Error {
    fn from(err: crate::syntax::Error) -> Error {
        use alloc::string::ToString;
        Error::Syntax(err.to_string())
    }
}
