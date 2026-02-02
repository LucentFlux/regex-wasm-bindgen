//! Builder for configuring and compiling a Regex.

use crate::error::Error;
use crate::regex_impl::Regex;

/// A builder for configuring the compilation of a regex.
///
/// # Example
///
/// ```
/// use regex_wasm_bindgen::RegexBuilder;
///
/// let re = RegexBuilder::new(r"hello")
///     .case_insensitive(true)
///     .build()
///     .unwrap();
/// assert!(re.is_match("HELLO"));
/// ```
#[derive(Clone, Debug)]
pub struct RegexBuilder {
    pattern: String,
    case_insensitive: bool,
    multi_line: bool,
    dot_matches_new_line: bool,
    unicode: bool,
    size_limit: usize,
}

impl RegexBuilder {
    /// Create a new builder with the given pattern.
    pub fn new(pattern: &str) -> RegexBuilder {
        RegexBuilder {
            pattern: pattern.to_string(),
            case_insensitive: false,
            multi_line: false,
            dot_matches_new_line: false,
            unicode: true,
            size_limit: 10 * (1 << 20), // 10 MB default
        }
    }

    /// Compile the regex.
    pub fn build(&self) -> Result<Regex, Error> {
        // Build the flags string
        let mut flags = String::from("g"); // Always global for iteration

        if self.unicode {
            flags.push('u');
        }
        if self.case_insensitive {
            flags.push('i');
        }
        if self.multi_line {
            flags.push('m');
        }
        if self.dot_matches_new_line {
            flags.push('s');
        }

        Regex::with_flags(&self.pattern, &flags)
    }

    /// Set case insensitive mode.
    ///
    /// When enabled, letters in the pattern match both upper and lower case.
    pub fn case_insensitive(&mut self, yes: bool) -> &mut RegexBuilder {
        self.case_insensitive = yes;
        self
    }

    /// Set multi-line mode.
    ///
    /// When enabled, `^` and `$` match the beginning and end of lines
    /// (in addition to the beginning and end of the entire string).
    pub fn multi_line(&mut self, yes: bool) -> &mut RegexBuilder {
        self.multi_line = yes;
        self
    }

    /// Set dot-matches-newline mode.
    ///
    /// When enabled, `.` will match newline characters.
    pub fn dot_matches_new_line(&mut self, yes: bool) -> &mut RegexBuilder {
        self.dot_matches_new_line = yes;
        self
    }

    /// Set Unicode mode.
    ///
    /// When enabled, Unicode features are available in the regex.
    /// This is enabled by default.
    pub fn unicode(&mut self, yes: bool) -> &mut RegexBuilder {
        self.unicode = yes;
        self
    }

    /// Set the approximate size limit of the compiled regular expression.
    ///
    /// Note: This is not enforced in the JavaScript implementation,
    /// but the API is provided for compatibility.
    pub fn size_limit(&mut self, limit: usize) -> &mut RegexBuilder {
        self.size_limit = limit;
        self
    }

    /// Set the approximate size limit of the compiled DFA.
    ///
    /// Note: This is not applicable to JavaScript regex, but provided
    /// for API compatibility.
    pub fn dfa_size_limit(&mut self, _limit: usize) -> &mut RegexBuilder {
        // No-op for JavaScript regex
        self
    }

    /// Set the nesting limit for the regex parser.
    ///
    /// Note: This is not applicable to JavaScript regex, but provided
    /// for API compatibility.
    pub fn nest_limit(&mut self, _limit: u32) -> &mut RegexBuilder {
        // No-op for JavaScript regex
        self
    }

    /// Enable or disable the "swap greed" flag.
    ///
    /// Note: JavaScript regex doesn't support this directly. This is a no-op.
    pub fn swap_greed(&mut self, _yes: bool) -> &mut RegexBuilder {
        // No-op for JavaScript regex
        self
    }

    /// Enable or disable ignoring whitespace in the pattern.
    ///
    /// Note: JavaScript regex doesn't support this directly. This is a no-op.
    pub fn ignore_whitespace(&mut self, _yes: bool) -> &mut RegexBuilder {
        // No-op for JavaScript regex
        self
    }

    /// Enable CRLF mode.
    ///
    /// When enabled, `$` matches before `\r\n` in addition to `\n`.
    ///
    /// Note: JavaScript regex doesn't support this directly. This is a no-op.
    pub fn crlf(&mut self, _yes: bool) -> &mut RegexBuilder {
        // No-op for JavaScript regex
        self
    }

    /// Enable octal syntax.
    ///
    /// Note: JavaScript regex doesn't support this directly. This is a no-op.
    pub fn octal(&mut self, _yes: bool) -> &mut RegexBuilder {
        // No-op for JavaScript regex
        self
    }
}
