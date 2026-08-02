//! Transpiler errors.
//!
//! Two flavours, kept apart because they mean very different things to a user:
//! an ordinary pattern syntax error (upstream would reject it too), and a
//! web-backend rejection (upstream accepts it, we cannot express it in JS).
//! Both surface through `regex::Error::Syntax` so the public `Error` enum stays
//! layout-identical to upstream's (DESIGN.md 7.5).
//!
//! # Codes, not strings
//!
//! An error is a fieldless [`ErrorCode`] plus a span; the message text lives in
//! one `static` table that only [`Error::render`] consults. Constructing an
//! error therefore allocates nothing beyond the captured pattern, no error path
//! monomorphises over `impl Into<String>`, and -- the point -- nothing in the
//! parser, the analyzer or the emitter reaches `core::fmt`. Rendering is
//! hand-written for the same reason: `write!(f, "{}", n)` is what drags in
//! `Formatter::pad_integral`, and a derived `Debug` is what drags
//! `char::escape_debug` and its Unicode tables into every binary that calls
//! `Regex::new(..).unwrap()`.

use alloc::string::String;
use core::fmt;

use crate::syntax::ast::Span;
use crate::syntax::fmt::{push_dec, push_hex4};

/// Every web-backend rejection message starts with this, so callers can detect
/// "would have worked natively" programmatically (DESIGN.md 5.5).
pub const UNSUPPORTED_PREFIX: &str = "unsupported on web backend: ";

#[derive(Clone, PartialEq, Eq)]
pub struct Error {
    code: ErrorCode,
    /// The one number a message quotes: the nesting budget for
    /// `ExceededNestLimit`, the scalar value for `FoldNonAsciiChar`, and zero
    /// for every other code.
    detail: u32,
    /// The `\p{...}` body `PropNoJsEquivalent` quotes, canonicalized. `None`
    /// for every other code, which is every code the parser can raise.
    prop: Option<String>,
    pattern: String,
    span: Span,
}

/// Which of the two flavours an error is.
///
/// Fieldless: the message it used to carry now lives in [`ErrorCode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The pattern is not valid `regex` syntax. Upstream rejects it too.
    Syntax,
    /// Valid `regex` syntax that the JS emission target cannot express
    /// faithfully (DESIGN.md 5.5).
    Unsupported,
}

/// Every failure the transpiler can report.
///
/// The variants below `RepeatConditionalCapture` are the web-backend
/// rejections; everything above is a plain syntax error, and
/// [`ErrorCode::kind`] is the single place that split is written down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    // ------------------------------------------------------------- structure
    UnopenedGroup,
    UnclosedGroup,
    UnclosedCaptureName,
    EmptyCaptureName,
    InvalidCaptureChar,
    DuplicateCaptureName,
    Lookaround,
    UnrecognizedFlag,
    DuplicateFlag,
    DanglingFlagNegation,
    ExceededNestLimit,
    // ------------------------------------------------------------ repetition
    RepetitionMissingExpression,
    UnclosedCountedRepetition,
    RepetitionExpectsDecimal,
    RepetitionCountOutOfOrder,
    DecimalTooLarge,
    // --------------------------------------------------------------- escapes
    IncompleteEscape,
    UnrecognizedEscape,
    Backreference,
    InvalidHexDigit,
    HexLiteralTooLarge,
    HexLiteralEmpty,
    HexNotScalarValue,
    UnclosedWordBoundary,
    InvalidWordBoundary,
    InvalidUnicodeClass,
    // --------------------------------------------------------------- classes
    UnclosedClass,
    RangeBoundaryNotLiteral,
    ClassRangeOutOfOrder,
    EscapeInClass,
    PropNotFound,
    // ------------------------------------------------------------- semantics
    MatchesInvalidUtf8,
    LineTerminatorNotAscii,
    UnicodeNotAllowed,
    // ---------------------------------------------------- web-only rejections
    RepeatConditionalCapture,
    RepeatNullableBody,
    FoldNonAscii,
    FoldNonAsciiChar,
    FoldPropClass,
    PropNoJsEquivalent,
}

impl ErrorCode {
    pub fn kind(self) -> ErrorKind {
        use ErrorCode::*;
        match self {
            RepeatConditionalCapture
            | RepeatNullableBody
            | FoldNonAscii
            | FoldNonAsciiChar
            | FoldPropClass
            | PropNoJsEquivalent => ErrorKind::Unsupported,
            _ => ErrorKind::Syntax,
        }
    }

    /// The whole message, for the codes that have no runtime payload.
    ///
    /// The three that do (`ExceededNestLimit`, `FoldNonAsciiChar`,
    /// `PropNoJsEquivalent`) are assembled by `Error::push_message` and never
    /// read this.
    fn text(self) -> &'static str {
        use ErrorCode::*;
        match self {
            UnopenedGroup => "unopened group",
            UnclosedGroup => "unclosed group",
            UnclosedCaptureName => "unclosed capture group name",
            EmptyCaptureName => "empty capture group name",
            InvalidCaptureChar => "invalid capture group character",
            DuplicateCaptureName => "duplicate capture group name",
            Lookaround => "look-around, including look-ahead and look-behind, is not supported",
            UnrecognizedFlag => "unrecognized flag",
            DuplicateFlag => "duplicate flag",
            DanglingFlagNegation => "dangling flag negation operator",
            RepetitionMissingExpression => "repetition operator missing expression",
            UnclosedCountedRepetition => "unclosed counted repetition",
            RepetitionExpectsDecimal => "repetition quantifier expects a valid decimal",
            RepetitionCountOutOfOrder => {
                "invalid repetition count range, the start must be <= the end"
            }
            DecimalTooLarge => "decimal literal is too large",
            IncompleteEscape => "incomplete escape sequence",
            UnrecognizedEscape => "unrecognized escape sequence",
            Backreference => "backreferences are not supported",
            InvalidHexDigit => "invalid hexadecimal digit",
            HexLiteralTooLarge => "hexadecimal literal is too large",
            HexLiteralEmpty => "hexadecimal literal empty",
            HexNotScalarValue => "hexadecimal escape is not a valid Unicode scalar value",
            UnclosedWordBoundary => "unclosed word boundary assertion",
            InvalidWordBoundary => {
                "invalid word boundary assertion; expected one of \
                                    start, end, start-half or end-half"
            }
            InvalidUnicodeClass => "invalid Unicode character class",
            UnclosedClass => "unclosed character class",
            RangeBoundaryNotLiteral => "invalid range boundary, must be a literal",
            ClassRangeOutOfOrder => "invalid character class range, the start must be <= the end",
            EscapeInClass => "invalid escape sequence in character class",
            PropNotFound => "Unicode property not found",
            MatchesInvalidUtf8 => "pattern can match invalid UTF-8",
            LineTerminatorNotAscii => "invalid line terminator, must be ASCII",
            UnicodeNotAllowed => "Unicode not allowed here",
            RepeatConditionalCapture => {
                "a repeated group containing a capture that some \
                                         alternative leaves unset is not supported (JavaScript \
                                         clears capture groups on every iteration)"
            }
            RepeatNullableBody => {
                "a repetition whose body can match the empty string is not \
                                   supported (JavaScript abandons empty iterations instead of \
                                   ending the loop)"
            }
            FoldNonAscii => "scoped case-insensitivity over non-ASCII text is not supported",
            FoldPropClass => {
                "scoped case-insensitivity over a Unicode property class \
                              is not supported"
            }
            // Assembled in `push_message`; unreachable here.
            ExceededNestLimit | FoldNonAsciiChar | PropNoJsEquivalent => "",
        }
    }
}

impl Error {
    pub fn new(pattern: &str, span: Span, code: ErrorCode) -> Error {
        Error {
            code,
            detail: 0,
            prop: None,
            pattern: String::from(pattern),
            span,
        }
    }

    /// For the two codes whose message quotes a number.
    pub fn with_detail(pattern: &str, span: Span, code: ErrorCode, detail: u32) -> Error {
        Error {
            detail,
            ..Error::new(pattern, span, code)
        }
    }

    /// For `PropNoJsEquivalent`, whose message quotes the canonicalized
    /// `\p{...}` body the host engine has no equivalent for.
    pub fn with_prop(pattern: &str, span: Span, code: ErrorCode, prop: String) -> Error {
        Error {
            prop: Some(prop),
            ..Error::new(pattern, span, code)
        }
    }

    pub fn code(&self) -> ErrorCode {
        self.code
    }

    pub fn kind(&self) -> ErrorKind {
        self.code.kind()
    }

    pub fn span(&self) -> Span {
        self.span
    }

    /// True for constructs upstream accepts but the web backend rejects.
    pub fn is_unsupported(&self) -> bool {
        self.kind() == ErrorKind::Unsupported
    }

    /// The user-visible message, built without touching `core::fmt`.
    ///
    /// `Display` and `Debug` are thin wrappers over this, and so is the
    /// conversion into the public `Error`, which is where the string a caller
    /// actually sees is produced.
    pub fn render(&self) -> String {
        let mut out = String::new();
        match self.kind() {
            // Deliberately single-line and prefix-first: DESIGN.md 5.5 promises
            // the message *begins* with the marker.
            ErrorKind::Unsupported => {
                out.push_str(UNSUPPORTED_PREFIX);
                self.push_message(&mut out);
                out.push_str(" (at bytes ");
                push_dec(&mut out, self.span.start);
                out.push_str("..");
                push_dec(&mut out, self.span.end);
                out.push_str(" of `");
                out.push_str(&self.pattern);
                out.push_str("`); see SUPPORT.md");
            }
            ErrorKind::Syntax => {
                out.push_str("regex parse error:\n    ");
                out.push_str(&self.pattern);
                out.push_str("\n    ");
                for (offset, ch) in self.pattern.char_indices() {
                    if offset >= self.span.end {
                        break;
                    }
                    if offset < self.span.start {
                        // Keep the carets under the right characters for
                        // anything that isn't full-width; good enough for a
                        // terminal, and never wrong about *which* bytes.
                        out.push(if ch == '\t' { '\t' } else { ' ' });
                    } else {
                        out.push('^');
                    }
                }
                if self.span.start >= self.pattern.len() {
                    out.push('^');
                }
                out.push_str("\nerror: ");
                self.push_message(&mut out);
            }
        }
        out
    }

    fn push_message(&self, out: &mut String) {
        match self.code {
            ErrorCode::ExceededNestLimit => {
                out.push_str("exceeded the maximum nesting depth (");
                push_dec(out, self.detail as usize);
                out.push(')');
            }
            ErrorCode::FoldNonAsciiChar => {
                out.push_str("scoped case-insensitivity over non-ASCII text (U+");
                push_hex4(out, self.detail);
                out.push_str(") is not supported");
            }
            ErrorCode::PropNoJsEquivalent => {
                out.push_str("Unicode property '");
                out.push_str(self.prop.as_deref().unwrap_or(""));
                out.push_str("' has no JavaScript equivalent");
            }
            code => out.push_str(code.text()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render())
    }
}

/// Hand-written, and delegating: a derived `Debug` would pull
/// `char::escape_debug` -- and the ~2 KiB `core::unicode::printable` table
/// behind it -- into every binary whose `Regex::new(..).unwrap()` can panic.
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render())
    }
}

impl std::error::Error for Error {}
