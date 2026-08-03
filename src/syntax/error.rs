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

use crate::syntax::fmt::{push_dec, push_hex4};
use crate::syntax::tape::Span;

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

/// Declares the code table once, and derives the enum, `ALL`, `kind` and the
/// message text from it.
///
/// One list rather than three parallel matches, because each of the three has a
/// failure mode that is silent: a code whose flavour is forgotten renders
/// without the `UNSUPPORTED_PREFIX` that DESIGN.md 5.5 promises, a code missing
/// from `ALL` escapes the tests that walk every message, and a code missing from
/// the text match would not compile but is easy to appease with a placeholder.
/// Here none of the three is expressible: adding a variant means writing its
/// flavour and its message in the same line.
///
/// A message with a runtime payload is written as the two halves that surround
/// it, and `Error::push_message` puts the payload between them. The halves are
/// stored concatenated, with the offset they meet at alongside: one `&str` and
/// one index per code, rather than a slice of slices per code.
macro_rules! error_codes {
    ($(
        $name:ident: $kind:ident = $head:literal $(, $tail:literal)? ;
    )*) => {
        /// Every failure the transpiler can report.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ErrorCode {
            $($name,)*
        }

        impl ErrorCode {
            /// Every code, in declaration order. The tests walk it.
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$name,)*];

            /// Plain syntax error, or web-backend rejection.
            pub fn kind(self) -> ErrorKind {
                match self {
                    $(ErrorCode::$name => ErrorKind::$kind,)*
                }
            }

            /// The whole message, with the payload's slot closed up.
            fn text(self) -> &'static str {
                match self {
                    $(ErrorCode::$name => concat!($head $(, $tail)?),)*
                }
            }

            /// Where the payload goes, which is the end of the message for the
            /// codes that have none.
            fn payload_at(self) -> usize {
                match self {
                    $(ErrorCode::$name => $head.len(),)*
                }
            }
        }
    };
}

error_codes! {
    // -------------------------------------------------------------- structure
    UnopenedGroup: Syntax = "unopened group";
    UnclosedGroup: Syntax = "unclosed group";
    UnclosedCaptureName: Syntax = "unclosed capture group name";
    EmptyCaptureName: Syntax = "empty capture group name";
    InvalidCaptureChar: Syntax = "invalid capture group character";
    DuplicateCaptureName: Syntax = "duplicate capture group name";
    Lookaround: Syntax = "look-around, including look-ahead and look-behind, is not supported";
    UnrecognizedFlag: Syntax = "unrecognized flag";
    DuplicateFlag: Syntax = "duplicate flag";
    DanglingFlagNegation: Syntax = "dangling flag negation operator";
    ExceededNestLimit: Syntax = "exceeded the maximum nesting depth (", ")";
    // ------------------------------------------------------------- repetition
    RepetitionMissingExpression: Syntax = "repetition operator missing expression";
    UnclosedCountedRepetition: Syntax = "unclosed counted repetition";
    RepetitionExpectsDecimal: Syntax = "repetition quantifier expects a valid decimal";
    RepetitionCountOutOfOrder: Syntax = "invalid repetition count range, the start must be <= the end";
    DecimalTooLarge: Syntax = "decimal literal is too large";
    // ---------------------------------------------------------------- escapes
    IncompleteEscape: Syntax = "incomplete escape sequence";
    UnrecognizedEscape: Syntax = "unrecognized escape sequence";
    Backreference: Syntax = "backreferences are not supported";
    InvalidHexDigit: Syntax = "invalid hexadecimal digit";
    HexLiteralTooLarge: Syntax = "hexadecimal literal is too large";
    HexLiteralEmpty: Syntax = "hexadecimal literal empty";
    HexNotScalarValue: Syntax = "hexadecimal escape is not a valid Unicode scalar value";
    UnclosedWordBoundary: Syntax = "unclosed word boundary assertion";
    InvalidWordBoundary: Syntax = "invalid word boundary assertion; expected one of start, end, start-half or end-half";
    InvalidUnicodeClass: Syntax = "invalid Unicode character class";
    // ---------------------------------------------------------------- classes
    UnclosedClass: Syntax = "unclosed character class";
    RangeBoundaryNotLiteral: Syntax = "invalid range boundary, must be a literal";
    ClassRangeOutOfOrder: Syntax = "invalid character class range, the start must be <= the end";
    EscapeInClass: Syntax = "invalid escape sequence in character class";
    PropNotFound: Syntax = "Unicode property not found";
    // -------------------------------------------------------------- semantics
    MatchesInvalidUtf8: Syntax = "pattern can match invalid UTF-8";
    LineTerminatorNotAscii: Syntax = "invalid line terminator, must be ASCII";
    UnicodeNotAllowed: Syntax = "Unicode not allowed here";
    // ----------------------------------------------------- web-only rejections
    RepeatConditionalCapture: Unsupported = "a repeated group containing a capture that some alternative leaves unset is not supported (JavaScript clears capture groups on every iteration)";
    RepeatNullableBody: Unsupported = "a repetition whose body can match the empty string is not supported (JavaScript abandons empty iterations instead of ending the loop)";
    FoldNonAscii: Unsupported = "scoped case-insensitivity over non-ASCII text is not supported";
    FoldNonAsciiChar: Unsupported = "scoped case-insensitivity over non-ASCII text (U+", ") is not supported";
    FoldPropClass: Unsupported = "scoped case-insensitivity over a Unicode property class is not supported";
    PropNoJsEquivalent: Unsupported = "Unicode property '", "' has no JavaScript equivalent";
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
                push_dec(&mut out, self.span.start as usize);
                out.push_str("..");
                push_dec(&mut out, self.span.end as usize);
                out.push_str(" of `");
                out.push_str(&self.pattern);
                out.push_str("`); see SUPPORT.md");
            }
            ErrorKind::Syntax => {
                out.push_str("regex parse error:\n    ");
                out.push_str(&self.pattern);
                out.push_str("\n    ");
                for (offset, ch) in self.pattern.char_indices() {
                    if offset >= self.span.end as usize {
                        break;
                    }
                    if offset < self.span.start as usize {
                        // Keep the carets under the right characters for
                        // anything that isn't full-width; good enough for a
                        // terminal, and never wrong about *which* bytes.
                        out.push(if ch == '\t' { '\t' } else { ' ' });
                    } else {
                        out.push('^');
                    }
                }
                if self.span.start as usize >= self.pattern.len() {
                    out.push('^');
                }
                out.push_str("\nerror: ");
                self.push_message(&mut out);
            }
        }
        out
    }

    fn push_message(&self, out: &mut String) {
        let text = self.code.text();
        let at = self.code.payload_at();
        out.push_str(text.get(..at).unwrap_or(text));
        // A message split before its end is one with a payload in the middle.
        // `payload_codes_render_their_payload` proves every such code puts one
        // there, so a code declared in that shape and forgotten here cannot
        // ship.
        if let Some(tail) = text.get(at..).filter(|t| !t.is_empty()) {
            match self.code {
                ErrorCode::ExceededNestLimit => push_dec(out, self.detail as usize),
                ErrorCode::FoldNonAsciiChar => push_hex4(out, self.detail),
                ErrorCode::PropNoJsEquivalent => out.push_str(self.prop.as_deref().unwrap_or("")),
                _ => {}
            }
            out.push_str(tail);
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

/// The messages are user-visible API, and nothing above `syntax/` pins them:
/// the golden file records only a syntax error's first line, and the rejection
/// matrix in `tests/support` covers only the six unsupported codes. So the
/// table is checked here, code by code.
#[cfg(test)]
mod tests {
    use super::*;

    /// A payload on every field, so a code that quotes one shows it.
    fn err(code: ErrorCode, detail: u32, prop: &str) -> Error {
        Error {
            detail,
            prop: Some(String::from(prop)),
            ..Error::new("pattern", Span::new(1, 3), code)
        }
    }

    fn message(e: &Error) -> String {
        let mut out = String::new();
        e.push_message(&mut out);
        out
    }

    /// Every code renders a non-empty message, and that message reaches the
    /// rendered error whichever flavour it is.
    #[test]
    fn every_code_renders() {
        for &code in ErrorCode::ALL {
            let e = err(code, 7, "Prop");
            let msg = message(&e);
            assert!(!msg.is_empty(), "{:?} renders an empty message", code);
            let full = e.render();
            assert!(
                full.contains(&msg),
                "{:?}: {:?} is not in {:?}",
                code,
                msg,
                full
            );
            let lead = match code.kind() {
                ErrorKind::Unsupported => UNSUPPORTED_PREFIX,
                ErrorKind::Syntax => "regex parse error:",
            };
            assert!(
                full.starts_with(lead),
                "{:?} does not lead with {:?}: {:?}",
                code,
                lead,
                full
            );
        }
    }

    /// The web-only rejections, written down a second time.
    ///
    /// `kind` is self-consistent -- `render` asks it which shape to use -- so
    /// nothing above can notice a code declared with the wrong flavour, and the
    /// consequence is a rejection that upstream users cannot detect because it
    /// lost its `UNSUPPORTED_PREFIX` (DESIGN.md 5.5). `SUPPORT.md` is generated
    /// from a different list and only reaches the codes its matrix rows
    /// exercise, so the set is pinned here: adding a rejection is a deliberate
    /// two-line change, and flipping an existing one fails.
    #[test]
    fn the_unsupported_codes_are_exactly_these() {
        let unsupported: Vec<ErrorCode> = ErrorCode::ALL
            .iter()
            .copied()
            .filter(|c| c.kind() == ErrorKind::Unsupported)
            .collect();
        assert_eq!(
            unsupported,
            [
                ErrorCode::RepeatConditionalCapture,
                ErrorCode::RepeatNullableBody,
                ErrorCode::FoldNonAscii,
                ErrorCode::FoldNonAsciiChar,
                ErrorCode::FoldPropClass,
                ErrorCode::PropNoJsEquivalent,
            ]
        );
    }

    /// A split message exists to wrap a runtime payload, so changing the
    /// payload has to change the rendering. This is what a new payload code
    /// would trip over if `push_message` were not updated with it.
    #[test]
    fn payload_codes_render_their_payload() {
        for &code in ErrorCode::ALL {
            if code.payload_at() == code.text().len() {
                continue;
            }
            assert_ne!(
                message(&err(code, 1, "one")),
                message(&err(code, 2, "two")),
                "{:?} declares a payload it never renders",
                code
            );
        }
    }

    /// The exact bytes a user sees, for one code of each shape.
    #[test]
    fn messages_are_pinned() {
        assert_eq!(
            Error::new("a(b", Span::new(1, 2), ErrorCode::UnclosedGroup).render(),
            "regex parse error:\n    a(b\n     ^\nerror: unclosed group"
        );
        assert_eq!(
            Error::with_prop(
                r"\p{Age=3.2}",
                Span::new(0, 11),
                ErrorCode::PropNoJsEquivalent,
                String::from("Age=3.2"),
            )
            .render(),
            "unsupported on web backend: Unicode property 'Age=3.2' has no JavaScript \
             equivalent (at bytes 0..11 of `\\p{Age=3.2}`); see SUPPORT.md"
        );
        assert_eq!(
            message(&Error::with_detail(
                "",
                Span::default(),
                ErrorCode::ExceededNestLimit,
                250
            )),
            "exceeded the maximum nesting depth (250)"
        );
        assert_eq!(
            message(&Error::with_detail(
                "",
                Span::default(),
                ErrorCode::FoldNonAsciiChar,
                0xE9
            )),
            "scoped case-insensitivity over non-ASCII text (U+00E9) is not supported"
        );
    }

    /// An empty span at the end of the pattern -- where "ran out of input"
    /// errors land -- still gets a caret, just past the last character.
    #[test]
    fn eof_spans_still_point_somewhere() {
        let rendered = Error::new("a(", Span::new(2, 2), ErrorCode::UnclosedGroup).render();
        assert_eq!(
            rendered,
            "regex parse error:\n    a(\n      ^\nerror: unclosed group"
        );
    }
}
