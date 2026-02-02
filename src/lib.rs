//! A regex crate API implementation that uses the browser's native RegExp.
//!
//! This crate provides the same API as the [`regex`](https://crates.io/crates/regex) crate,
//! but delegates to the browser's built-in JavaScript `RegExp` for pattern matching.
//!
//! # Example
//!
//! ```
//! use regex_wasm_bindgen::Regex;
//!
//! let re = Regex::new(r"\d+").unwrap();
//! assert!(re.is_match("abc 123 def"));
//! ```

mod error;
mod regex_impl;
mod captures;
mod match_impl;
mod builder;
mod iterators;

pub use error::Error;
pub use regex_impl::Regex;
pub use captures::Captures;
pub use match_impl::Match;
pub use builder::RegexBuilder;
pub use iterators::{CaptureMatches, Matches, Split, SplitN};

/// Escapes all regular expression meta characters in the given string.
///
/// This is useful when you want to match a literal string that may contain
/// special regex characters.
pub fn escape(text: &str) -> String {
    let mut result = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        match c {
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$' => {
                result.push('\\');
                result.push(c);
            }
            _ => result.push(c),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape() {
        assert_eq!(escape("hello"), "hello");
        assert_eq!(escape("hello.world"), "hello\\.world");
        assert_eq!(escape("a+b*c?"), "a\\+b\\*c\\?");
        assert_eq!(escape("[a-z]"), "\\[a-z\\]");
    }
}
