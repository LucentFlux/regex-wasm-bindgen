mod builder;
mod captures;
mod error;
mod iterators;
mod match_impl;
mod regex_impl;

pub use builder::RegexBuilder;
pub use captures::Captures;
pub use error::Error;
pub use iterators::{CaptureMatches, Matches, Split, SplitN};
pub use match_impl::Match;
pub use regex_impl::Regex;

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
