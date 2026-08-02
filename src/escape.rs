//! `regex::escape`, hand-rolled.
//!
//! Native builds re-export upstream's implementation, so this only runs on the
//! web backend -- but `escape`'s output is an observable string, so the two must
//! agree byte for byte. `tests/parse_agreement.rs::escape_is_byte_identical_to_upstream`
//! pins that, and `tests/corpus.rs::escape_round_trips` checks the result on
//! both backends.

use alloc::string::String;

/// Escapes all regular expression meta characters in `text`.
///
/// The string returned may be safely used as a literal in a regular expression.
pub fn escape(text: &str) -> String {
    let mut buf = String::new();
    escape_into(text, &mut buf);
    buf
}

/// Escapes all meta characters in `text` and writes the result into `buf`.
pub fn escape_into(text: &str, buf: &mut String) {
    buf.reserve(text.len());
    for c in text.chars() {
        if is_meta_character(c) {
            buf.push('\\');
        }
        buf.push(c);
    }
}

/// Returns true if the given character has significance in a regex.
pub fn is_meta_character(c: char) -> bool {
    matches!(
        c,
        '\\' | '.'
            | '+'
            | '*'
            | '?'
            | '('
            | ')'
            | '|'
            | '['
            | ']'
            | '{'
            | '}'
            | '^'
            | '$'
            | '#'
            | '&'
            | '-'
            | '~'
    )
}
