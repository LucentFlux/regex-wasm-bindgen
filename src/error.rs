//! Error types for regex compilation.

use std::fmt;

/// An error that occurred during parsing or compiling a regular expression.
#[derive(Clone, Debug)]
pub struct Error {
    kind: ErrorKind,
    #[allow(dead_code)]
    pattern: String,
    #[allow(dead_code)]
    message: String,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
enum ErrorKind {
    /// A syntax error in the regular expression.
    Syntax,
    /// The compiled program exceeded the size limit.
    CompiledTooBig(usize),
}

#[allow(dead_code)]
impl Error {
    /// Create a new syntax error.
    pub(crate) fn syntax(pattern: &str, message: String) -> Self {
        Error {
            kind: ErrorKind::Syntax,
            pattern: pattern.to_string(),
            message,
        }
    }

    /// Create a new "compiled too big" error.
    pub(crate) fn compiled_too_big(pattern: &str, limit: usize) -> Self {
        Error {
            kind: ErrorKind::CompiledTooBig(limit),
            pattern: pattern.to_string(),
            message: format!("compiled regex exceeds size limit of {} bytes", limit),
        }
    }
}

impl std::error::Error for Error {}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ErrorKind::Syntax => {
                write!(f, "regex parse error:\n    {}\n\n{}", self.pattern, self.message)
            }
            ErrorKind::CompiledTooBig(limit) => {
                write!(
                    f,
                    "compiled regex exceeds size limit of {} bytes",
                    limit
                )
            }
        }
    }
}
