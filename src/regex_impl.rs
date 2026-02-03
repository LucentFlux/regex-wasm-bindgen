use crate::captures::Captures;
use crate::error::Error;
use crate::iterators::{CaptureMatches, Matches, Split, SplitN};
use crate::match_impl::Match;
use js_sys::{Reflect, RegExp};
use std::borrow::Cow;
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

#[derive(Clone, Debug)]
pub struct Regex {
    pattern: String,
    regexp: RegExp,
    named_groups: HashMap<String, usize>,
    capture_count: usize,
}

impl Regex {
    pub fn new(pattern: &str) -> Result<Regex, Error> {
        Self::with_flags(pattern, "gu")
    }

    pub(crate) fn with_flags(pattern: &str, flags: &str) -> Result<Regex, Error> {
        let regexp = RegExp::new(pattern, flags);
        let (named_groups, capture_count) = Self::analyze_pattern(pattern);

        Ok(Regex {
            pattern: pattern.to_string(),
            regexp,
            named_groups,
            capture_count,
        })
    }

    fn analyze_pattern(pattern: &str) -> (HashMap<String, usize>, usize) {
        let mut named_groups = HashMap::new();
        let mut group_index = 1;
        let mut chars = pattern.chars().peekable();
        let mut in_char_class = false;

        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    chars.next();
                }
                '[' if !in_char_class => {
                    in_char_class = true;
                }
                ']' if in_char_class => {
                    in_char_class = false;
                }
                '(' if !in_char_class => {
                    if chars.peek() == Some(&'?') {
                        chars.next();
                        match chars.peek() {
                            Some(':') => {
                                chars.next();
                            }
                            Some('<') => {
                                chars.next();
                                if chars.peek() != Some(&'=') && chars.peek() != Some(&'!') {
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
                            }
                            Some('=') | Some('!') => {
                                chars.next();
                            }
                            _ => {
                                group_index += 1;
                            }
                        }
                    } else {
                        group_index += 1;
                    }
                }
                _ => {}
            }
        }

        (named_groups, group_index)
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.regexp.set_last_index(0);
        self.regexp.test(text)
    }

    pub fn is_match_at(&self, text: &str, start: usize) -> bool {
        if start > text.len() {
            return false;
        }
        let char_start = text[..start].chars().count();
        self.regexp.set_last_index(char_start as u32);
        self.regexp.test(text)
    }

    pub fn find<'h>(&self, haystack: &'h str) -> Option<Match<'h>> {
        self.find_at(haystack, 0)
    }

    pub fn find_at<'h>(&self, haystack: &'h str, start: usize) -> Option<Match<'h>> {
        if start > haystack.len() {
            return None;
        }

        let char_start = haystack[..start].chars().count();
        self.regexp.set_last_index(char_start as u32);

        let result = self.regexp.exec(haystack)?;
        let matched_str: String = result.get(0).as_string()?;

        let char_index = Reflect::get(&result, &JsValue::from_str("index"))
            .ok()?
            .as_f64()? as usize;

        let byte_start = haystack
            .char_indices()
            .nth(char_index)
            .map(|(i, _)| i)
            .unwrap_or(haystack.len());
        let byte_end = byte_start + matched_str.len();

        Some(Match::new(haystack, byte_start, byte_end))
    }

    pub fn find_iter<'r, 'h>(&'r self, haystack: &'h str) -> Matches<'r, 'h> {
        Matches::new(self, haystack)
    }

    pub fn captures<'h>(&self, haystack: &'h str) -> Option<Captures<'h>> {
        self.captures_at(haystack, 0)
    }

    pub fn captures_at<'h>(&self, haystack: &'h str, start: usize) -> Option<Captures<'h>> {
        if start > haystack.len() {
            return None;
        }

        let char_start = haystack[..start].chars().count();
        self.regexp.set_last_index(char_start as u32);

        let result = self.regexp.exec(haystack)?;
        let mut groups = Vec::new();

        let match_char_index = Reflect::get(&result, &JsValue::from_str("index"))
            .ok()?
            .as_f64()? as usize;

        let byte_offset = haystack
            .char_indices()
            .nth(match_char_index)
            .map(|(i, _)| i)
            .unwrap_or(haystack.len());

        for i in 0..result.length() {
            let val = result.get(i);
            if val.is_undefined() {
                groups.push(None);
            } else if let Some(s) = val.as_string() {
                if i == 0 {
                    let start = byte_offset;
                    let end = start + s.len();
                    groups.push(Some((start, end)));
                } else {
                    if let Some(pos) = haystack[byte_offset..].find(&s) {
                        let start = byte_offset + pos;
                        let end = start + s.len();
                        groups.push(Some((start, end)));
                    } else {
                        groups.push(Some((byte_offset, byte_offset + s.len())));
                    }
                }
            } else {
                groups.push(None);
            }
        }

        Some(Captures::new(haystack, groups, self.named_groups.clone()))
    }

    pub fn captures_iter<'r, 'h>(&'r self, haystack: &'h str) -> CaptureMatches<'r, 'h> {
        CaptureMatches::new(self, haystack)
    }

    pub fn split<'r, 'h>(&'r self, haystack: &'h str) -> Split<'r, 'h> {
        Split::new(self, haystack)
    }

    pub fn splitn<'r, 'h>(&'r self, haystack: &'h str, limit: usize) -> SplitN<'r, 'h> {
        SplitN::new(self, haystack, limit)
    }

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

    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    pub fn captures_len(&self) -> usize {
        self.capture_count
    }

    pub fn capture_names(&self) -> CaptureNames<'_> {
        CaptureNames {
            named_groups: &self.named_groups,
            idx: 0,
            len: self.capture_count,
        }
    }

    pub fn capture_index(&self, name: &str) -> Option<usize> {
        self.named_groups.get(name).copied()
    }

    pub fn shortest_match(&self, haystack: &str) -> Option<usize> {
        self.find(haystack).map(|m| m.end())
    }

    pub fn shortest_match_at(&self, haystack: &str, start: usize) -> Option<usize> {
        self.find_at(haystack, start).map(|m| m.end())
    }
}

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
