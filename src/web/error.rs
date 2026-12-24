use alloc::string::String;
use core::fmt;

use crate::syntax::fmt::push_dec;

#[non_exhaustive]
#[derive(Clone, PartialEq)]
pub enum Error {
    Syntax(String),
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
