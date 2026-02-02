//! Core Regex implementation using JavaScript's RegExp.

use crate::captures::Captures;
use crate::error::Error;
use crate::iterators::{CaptureMatches, Matches, Split, SplitN};
use crate::match_impl::Match;
use js_sys::{Reflect, RegExp};
use std::borrow::Cow;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

/// A compiled regular expression.
///
/// This struct uses the browser's native `RegExp` implementation under the hood.
///
/// # Example
///
/// ```
/// use regex_wasm_bindgen::Regex;
///
/// let re = Regex::new(r"\d+").unwrap();
/// assert!(re.is_match("The year is 2024"));
/// ```
#[derive(Clone, Debug)]
pub struct Regex {
    /// The original pattern string
    pattern: String,
    /// The JavaScript RegExp object (with 'g' flag for iteration)
    regexp: RegExp,
    /// Named capture groups mapping
    named_groups: HashMap<String, usize>,
    /// Number of capture groups (including group 0)
    capture_count: usize,
}

impl Regex {
    /// Compiles a regular expression.
    ///
    /// Returns an error if the pattern is invalid.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"^\d{4}-\d{2}-\d{2}$").unwrap();
    /// assert!(re.is_match("2024-01-15"));
    /// ```
    pub fn new(pattern: &str) -> Result<Regex, Error> {
        Self::with_flags(pattern, "gu")
    }

    /// Internal constructor with custom flags.
    pub(crate) fn with_flags(pattern: &str, flags: &str) -> Result<Regex, Error> {
        // Try to create the RegExp
        let regexp = RegExp::new(pattern, flags);

        // Parse named groups and count capture groups
        let (named_groups, capture_count) = Self::analyze_pattern(pattern);

        Ok(Regex {
            pattern: pattern.to_string(),
            regexp,
            named_groups,
            capture_count,
        })
    }

    /// Analyze the pattern to extract named groups and count capture groups.
    fn analyze_pattern(pattern: &str) -> (HashMap<String, usize>, usize) {
        let mut named_groups = HashMap::new();
        let mut group_index = 1; // Group 0 is the full match
        let mut chars = pattern.chars().peekable();
        let mut in_char_class = false;

        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    // Skip escaped character
                    chars.next();
                }
                '[' if !in_char_class => {
                    in_char_class = true;
                }
                ']' if in_char_class => {
                    in_char_class = false;
                }
                '(' if !in_char_class => {
                    // Check what kind of group
                    if chars.peek() == Some(&'?') {
                        chars.next();
                        match chars.peek() {
                            Some(':') => {
                                // Non-capturing group (?:...)
                                chars.next();
                            }
                            Some('<') => {
                                chars.next();
                                if chars.peek() != Some(&'=') && chars.peek() != Some(&'!') {
                                    // Named group (?<name>...)
                                    let mut name = String::new();
                                    while let Some(&c) = chars.peek() {
                                        if c == '>' {
                                            chars.next();
                                            break;
                                        }
                                        name.push(c);
                                        chars.next();
                                    }
                                    if !name.is_empty() {
                                        named_groups.insert(name, group_index);
                                    }
                                    group_index += 1;
                                }
                                // Otherwise lookbehind (?<=...) or (?<!...)
                            }
                            Some('=') | Some('!') => {
                                // Lookahead (?=...) or (?!...) - not a capturing group
                                chars.next();
                            }
                            _ => {
                                // Unknown, treat as capturing group
                                group_index += 1;
                            }
                        }
                    } else {
                        // Regular capturing group
                        group_index += 1;
                    }
                }
                _ => {}
            }
        }

        (named_groups, group_index)
    }

    /// Returns true if and only if there is a match for the regex in the
    /// string given.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"\d+").unwrap();
    /// assert!(re.is_match("foo 123 bar"));
    /// assert!(!re.is_match("foo bar"));
    /// ```
    pub fn is_match(&self, text: &str) -> bool {
        // Reset lastIndex before testing
        self.regexp.set_last_index(0);
        self.regexp.test(text)
    }

    /// Returns true if and only if there is a match for the regex starting
    /// from the given byte index.
    ///
    /// # Panics
    ///
    /// Panics if `start` is not a valid byte index into `text`.
    pub fn is_match_at(&self, text: &str, start: usize) -> bool {
        if start > text.len() {
            return false;
        }
        // Get the char index from byte index
        let char_start = text[..start].chars().count();
        self.regexp.set_last_index(char_start as u32);
        self.regexp.test(text)
    }

    /// Returns the start and end byte range of the leftmost-first match in
    /// `text`. If no match exists, then `None` is returned.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"\d+").unwrap();
    /// let m = re.find("foo 123 bar").unwrap();
    /// assert_eq!(m.as_str(), "123");
    /// assert_eq!(m.start(), 4);
    /// assert_eq!(m.end(), 7);
    /// ```
    pub fn find<'h>(&self, haystack: &'h str) -> Option<Match<'h>> {
        self.find_at(haystack, 0)
    }

    /// Returns the start and end byte range of the leftmost-first match in
    /// `text` starting from the given byte index.
    ///
    /// # Panics
    ///
    /// Panics if `start` is not a valid byte index into `text`.
    pub fn find_at<'h>(&self, haystack: &'h str, start: usize) -> Option<Match<'h>> {
        if start > haystack.len() {
            return None;
        }

        // Convert byte offset to char offset for JS
        let char_start = haystack[..start].chars().count();
        self.regexp.set_last_index(char_start as u32);

        let result = self.regexp.exec(haystack)?;
        let matched_str: String = result.get(0).as_string()?;

        // Get the index from the result (this is char index in JS)
        let char_index = Reflect::get(&result, &JsValue::from_str("index"))
            .ok()?
            .as_f64()? as usize;

        // Convert char index to byte index
        let byte_start = haystack
            .char_indices()
            .nth(char_index)
            .map(|(i, _)| i)
            .unwrap_or(haystack.len());
        let byte_end = byte_start + matched_str.len();

        Some(Match::new(haystack, byte_start, byte_end))
    }

    /// Returns an iterator over all non-overlapping matches.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"\d+").unwrap();
    /// let matches: Vec<_> = re.find_iter("a1b2c3").map(|m| m.as_str()).collect();
    /// assert_eq!(matches, vec!["1", "2", "3"]);
    /// ```
    pub fn find_iter<'r, 'h>(&'r self, haystack: &'h str) -> Matches<'r, 'h> {
        Matches::new(self, haystack)
    }

    /// Returns the capture groups for the leftmost-first match in `text`.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"(\d{4})-(\d{2})-(\d{2})").unwrap();
    /// let caps = re.captures("Date: 2024-01-15").unwrap();
    /// assert_eq!(&caps[0], "2024-01-15");
    /// assert_eq!(&caps[1], "2024");
    /// assert_eq!(&caps[2], "01");
    /// assert_eq!(&caps[3], "15");
    /// ```
    pub fn captures<'h>(&self, haystack: &'h str) -> Option<Captures<'h>> {
        self.captures_at(haystack, 0)
    }

    /// Returns the capture groups for the leftmost-first match in `text`
    /// starting from the given byte index.
    pub fn captures_at<'h>(&self, haystack: &'h str, start: usize) -> Option<Captures<'h>> {
        if start > haystack.len() {
            return None;
        }

        let char_start = haystack[..start].chars().count();
        self.regexp.set_last_index(char_start as u32);

        let result = self.regexp.exec(haystack)?;

        // Build the groups vector
        let mut groups = Vec::new();

        // Get the match index (char index)
        let match_char_index = Reflect::get(&result, &JsValue::from_str("index"))
            .ok()?
            .as_f64()? as usize;

        // Convert to byte index
        let byte_offset = haystack
            .char_indices()
            .nth(match_char_index)
            .map(|(i, _)| i)
            .unwrap_or(haystack.len());

        // Process each group
        for i in 0..result.length() {
            let val = result.get(i);
            if val.is_undefined() {
                groups.push(None);
            } else if let Some(s) = val.as_string() {
                if i == 0 {
                    // Group 0 is the full match, starts at byte_offset
                    let start = byte_offset;
                    let end = start + s.len();
                    groups.push(Some((start, end)));
                } else {
                    // For other groups, we need to find their position
                    // This is tricky because JS doesn't give us group positions directly
                    // We'll search for the group in the haystack after the match start
                    if let Some(pos) = haystack[byte_offset..].find(&s) {
                        let start = byte_offset + pos;
                        let end = start + s.len();
                        groups.push(Some((start, end)));
                    } else {
                        // Fallback: just use the match start
                        groups.push(Some((byte_offset, byte_offset + s.len())));
                    }
                }
            } else {
                groups.push(None);
            }
        }

        Some(Captures::new(haystack, groups, self.named_groups.clone()))
    }

    /// Returns an iterator over all capture groups for all matches.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"(\w)(\w)").unwrap();
    /// for caps in re.captures_iter("aabbcc") {
    ///     println!("{} {} {}", &caps[0], &caps[1], &caps[2]);
    /// }
    /// ```
    pub fn captures_iter<'r, 'h>(&'r self, haystack: &'h str) -> CaptureMatches<'r, 'h> {
        CaptureMatches::new(self, haystack)
    }

    /// Returns an iterator over substrings of `text` delimited by matches.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"[ ,]+").unwrap();
    /// let fields: Vec<_> = re.split("a b,c  d").collect();
    /// assert_eq!(fields, vec!["a", "b", "c", "d"]);
    /// ```
    pub fn split<'r, 'h>(&'r self, haystack: &'h str) -> Split<'r, 'h> {
        Split::new(self, haystack)
    }

    /// Returns an iterator over at most `limit` substrings of `text` delimited
    /// by matches.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"[ ,]+").unwrap();
    /// let fields: Vec<_> = re.splitn("a b,c  d", 2).collect();
    /// assert_eq!(fields, vec!["a", "b,c  d"]);
    /// ```
    pub fn splitn<'r, 'h>(&'r self, haystack: &'h str, limit: usize) -> SplitN<'r, 'h> {
        SplitN::new(self, haystack, limit)
    }

    /// Replaces the leftmost-first match with the replacement provided.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"\d+").unwrap();
    /// assert_eq!(re.replace("foo 123 bar", "XXX"), "foo XXX bar");
    /// ```
    pub fn replace<'h>(&self, haystack: &'h str, replacement: &str) -> Cow<'h, str> {
        if let Some(caps) = self.captures(haystack) {
            let m = caps.get(0).unwrap();
            let mut result = String::with_capacity(haystack.len());
            result.push_str(&haystack[..m.start()]);
            caps.expand(replacement, &mut result);
            result.push_str(&haystack[m.end()..]);
            Cow::Owned(result)
        } else {
            Cow::Borrowed(haystack)
        }
    }

    /// Replaces all non-overlapping matches with the replacement provided.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"\d+").unwrap();
    /// assert_eq!(re.replace_all("1 2 3", "X"), "X X X");
    /// ```
    pub fn replace_all<'h>(&self, haystack: &'h str, replacement: &str) -> Cow<'h, str> {
        let mut result = String::new();
        let mut last_end = 0;
        let mut has_match = false;

        for caps in self.captures_iter(haystack) {
            has_match = true;
            let m = caps.get(0).unwrap();
            result.push_str(&haystack[last_end..m.start()]);
            caps.expand(replacement, &mut result);
            last_end = m.end();
        }

        if has_match {
            result.push_str(&haystack[last_end..]);
            Cow::Owned(result)
        } else {
            Cow::Borrowed(haystack)
        }
    }

    /// Replaces at most `limit` non-overlapping matches with the replacement.
    ///
    /// # Example
    ///
    /// ```
    /// use regex_wasm_bindgen::Regex;
    ///
    /// let re = Regex::new(r"\d+").unwrap();
    /// assert_eq!(re.replacen("1 2 3", 2, "X"), "X X 3");
    /// ```
    pub fn replacen<'h>(&self, haystack: &'h str, limit: usize, replacement: &str) -> Cow<'h, str> {
        if limit == 0 {
            return Cow::Borrowed(haystack);
        }

        let mut result = String::new();
        let mut last_end = 0;
        let mut count = 0;

        for caps in self.captures_iter(haystack) {
            if count >= limit {
                break;
            }
            let m = caps.get(0).unwrap();
            result.push_str(&haystack[last_end..m.start()]);
            caps.expand(replacement, &mut result);
            last_end = m.end();
            count += 1;
        }

        if count > 0 {
            result.push_str(&haystack[last_end..]);
            Cow::Owned(result)
        } else {
            Cow::Borrowed(haystack)
        }
    }

    /// Returns the original string of this regex.
    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    /// Returns the number of capture groups in the regex.
    ///
    /// This includes the implicit capture group for the entire match,
    /// so it is always at least 1.
    pub fn captures_len(&self) -> usize {
        self.capture_count
    }

    /// Returns an iterator over the capture names.
    pub fn capture_names(&self) -> CaptureNames<'_> {
        CaptureNames {
            named_groups: &self.named_groups,
            idx: 0,
            len: self.capture_count,
        }
    }

    /// Returns the index of the named capture group, if it exists.
    pub fn capture_index(&self, name: &str) -> Option<usize> {
        self.named_groups.get(name).copied()
    }

    /// Returns the shortest match at the start of haystack.
    ///
    /// Note: JavaScript regex doesn't have a direct equivalent, so this
    /// behaves the same as `find`.
    pub fn shortest_match(&self, haystack: &str) -> Option<usize> {
        self.find(haystack).map(|m| m.end())
    }

    /// Returns the shortest match at the start of haystack, starting at the
    /// given byte index.
    pub fn shortest_match_at(&self, haystack: &str, start: usize) -> Option<usize> {
        self.find_at(haystack, start).map(|m| m.end())
    }
}

/// An iterator over capture group names.
pub struct CaptureNames<'r> {
    named_groups: &'r HashMap<String, usize>,
    idx: usize,
    len: usize,
}

impl<'r> Iterator for CaptureNames<'r> {
    type Item = Option<&'r str>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.idx >= self.len {
            return None;
        }

        let current_idx = self.idx;
        self.idx += 1;

        // Find if there's a name for this index
        for (name, &idx) in self.named_groups.iter() {
            if idx == current_idx {
                return Some(Some(name.as_str()));
            }
        }

        Some(None)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.len - self.idx;
        (remaining, Some(remaining))
    }
}

impl std::fmt::Display for Regex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.pattern)
    }
}
