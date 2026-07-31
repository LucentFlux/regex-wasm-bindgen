//! Transpiler errors.
//!
//! Two flavours, kept apart because they mean very different things to a user:
//! an ordinary pattern syntax error (upstream would reject it too), and a
//! web-backend rejection (upstream accepts it, we cannot express it in JS).
//! Both surface through `regex::Error::Syntax` so the public `Error` enum stays
//! layout-identical to upstream's (DESIGN.md 7.5).

use crate::syntax::ast::Span;
use alloc::string::String;
use core::fmt;

/// Every web-backend rejection message starts with this, so callers can detect
/// "would have worked natively" programmatically (DESIGN.md 5.5).
pub const UNSUPPORTED_PREFIX: &str = "unsupported on web backend: ";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    pattern: String,
    span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The pattern is not valid `regex` syntax. Upstream rejects it too.
    Syntax(String),
    /// Valid `regex` syntax that the JS emission target cannot express
    /// faithfully (DESIGN.md 5.5).
    Unsupported(String),
}

impl Error {
    pub fn syntax(pattern: &str, span: Span, msg: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::Syntax(msg.into()),
            pattern: String::from(pattern),
            span,
        }
    }

    pub fn unsupported(pattern: &str, span: Span, msg: impl Into<String>) -> Error {
        Error {
            kind: ErrorKind::Unsupported(msg.into()),
            pattern: String::from(pattern),
            span,
        }
    }

    pub fn kind(&self) -> &ErrorKind {
        &self.kind
    }

    pub fn span(&self) -> Span {
        self.span
    }

    /// True for constructs upstream accepts but the web backend rejects.
    pub fn is_unsupported(&self) -> bool {
        matches!(self.kind, ErrorKind::Unsupported(_))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            // Deliberately single-line and prefix-first: DESIGN.md 5.5 promises
            // the message *begins* with the marker.
            ErrorKind::Unsupported(ref msg) => write!(
                f,
                "{}{} (at bytes {}..{} of `{}`); see SUPPORT.md",
                UNSUPPORTED_PREFIX, msg, self.span.start, self.span.end, self.pattern
            ),
            ErrorKind::Syntax(ref msg) => {
                writeln!(f, "regex parse error:")?;
                writeln!(f, "    {}", self.pattern)?;
                write!(f, "    ")?;
                for (offset, ch) in self.pattern.char_indices() {
                    if offset >= self.span.end {
                        break;
                    }
                    if offset < self.span.start {
                        // Keep the carets under the right characters for
                        // anything that isn't full-width; good enough for a
                        // terminal, and never wrong about *which* bytes.
                        write!(f, "{}", if ch == '\t' { '\t' } else { ' ' })?;
                    } else {
                        write!(f, "^")?;
                    }
                }
                if self.span.start >= self.pattern.len() {
                    write!(f, "^")?;
                }
                writeln!(f)?;
                write!(f, "error: {}", msg)
            }
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for Error {}
