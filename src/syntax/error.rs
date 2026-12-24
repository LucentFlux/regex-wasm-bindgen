use alloc::string::String;
use core::fmt;

use crate::syntax::fmt::{push_dec, push_hex4};
use crate::syntax::tape::Span;

pub const UNSUPPORTED_PREFIX: &str = "unsupported on web backend: ";

#[derive(Clone, PartialEq, Eq)]
pub struct Error {
    code: ErrorCode,
    detail: u32,
    prop: Option<String>,
    pattern: String,
    span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Syntax,
    Unsupported,
}

macro_rules! error_codes {
    ($(
        $name:ident: $kind:ident = $head:literal $(, $tail:literal)? ;
    )*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum ErrorCode {
            $($name,)*
        }

        impl ErrorCode {
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$name,)*];

            pub fn kind(self) -> ErrorKind {
                match self {
                    $(ErrorCode::$name => ErrorKind::$kind,)*
                }
            }

            fn text(self) -> &'static str {
                match self {
                    $(ErrorCode::$name => concat!($head $(, $tail)?),)*
                }
            }

            fn payload_at(self) -> usize {
                match self {
                    $(ErrorCode::$name => $head.len(),)*
                }
            }
        }
    };
}

error_codes! {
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
    RepetitionMissingExpression: Syntax = "repetition operator missing expression";
    UnclosedCountedRepetition: Syntax = "unclosed counted repetition";
    RepetitionExpectsDecimal: Syntax = "repetition quantifier expects a valid decimal";
    RepetitionCountOutOfOrder: Syntax = "invalid repetition count range, the start must be <= the end";
    DecimalTooLarge: Syntax = "decimal literal is too large";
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
    UnclosedClass: Syntax = "unclosed character class";
    RangeBoundaryNotLiteral: Syntax = "invalid range boundary, must be a literal";
    ClassRangeOutOfOrder: Syntax = "invalid character class range, the start must be <= the end";
    EscapeInClass: Syntax = "invalid escape sequence in character class";
    PropNotFound: Syntax = "Unicode property not found";
    MatchesInvalidUtf8: Syntax = "pattern can match invalid UTF-8";
    LineTerminatorNotAscii: Syntax = "invalid line terminator, must be ASCII";
    UnicodeNotAllowed: Syntax = "Unicode not allowed here";
    RepeatConditionalCapture: Unsupported = "a repeated group containing a capture that some alternative leaves unset is not supported (JavaScript clears capture groups on every iteration)";
    RepeatEmptyOrder: Unsupported = "a repetition whose body prefers to match the empty string before consuming is not supported (the loop can end mid-iteration, which no JavaScript quantifier expresses)";
    RepeatVariableWidth: Unsupported = "a repetition whose body has a variable-width part before an optional one is not supported (it could match differently)";
    RepeatFillTooLarge: Unsupported = "a repetition whose body can match the empty string expands to too many alternatives to emit";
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

    pub fn with_detail(pattern: &str, span: Span, code: ErrorCode, detail: u32) -> Error {
        Error {
            detail,
            ..Error::new(pattern, span, code)
        }
    }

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

    pub fn is_unsupported(&self) -> bool {
        self.kind() == ErrorKind::Unsupported
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        match self.kind() {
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

// Hand-written: derived `Debug` pulls `char::escape_debug` / `core::unicode::printable`
// (~2 KiB) into binaries that `.unwrap()` `Regex::new`.
impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render())
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;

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
                ErrorCode::RepeatEmptyOrder,
                ErrorCode::RepeatVariableWidth,
                ErrorCode::RepeatFillTooLarge,
                ErrorCode::FoldNonAscii,
                ErrorCode::FoldNonAsciiChar,
                ErrorCode::FoldPropClass,
                ErrorCode::PropNoJsEquivalent,
            ]
        );
    }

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

    #[test]
    fn eof_spans_still_point_somewhere() {
        let rendered = Error::new("a(", Span::new(2, 2), ErrorCode::UnclosedGroup).render();
        assert_eq!(
            rendered,
            "regex parse error:\n    a(\n      ^\nerror: unclosed group"
        );
    }
}
