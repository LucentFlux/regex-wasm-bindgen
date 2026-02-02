//! Iterator types for regex matching.

use crate::captures::Captures;
use crate::match_impl::Match;
use crate::regex_impl::Regex;

/// An iterator over all non-overlapping matches in a haystack.
///
/// This struct is created by the [`Regex::find_iter`] method.
pub struct Matches<'r, 'h> {
    regex: &'r Regex,
    haystack: &'h str,
    last_end: usize,
    last_match_empty: bool,
}

impl<'r, 'h> Matches<'r, 'h> {
    pub(crate) fn new(regex: &'r Regex, haystack: &'h str) -> Self {
        Matches {
            regex,
            haystack,
            last_end: 0,
            last_match_empty: false,
        }
    }
}

impl<'r, 'h> Iterator for Matches<'r, 'h> {
    type Item = Match<'h>;

    fn next(&mut self) -> Option<Match<'h>> {
        if self.last_end > self.haystack.len() {
            return None;
        }

        let m = self.regex.find_at(self.haystack, self.last_end)?;

        // Handle empty matches to avoid infinite loops
        if m.is_empty() {
            if self.last_match_empty {
                // Move forward by one character
                if self.last_end < self.haystack.len() {
                    let next_char_boundary = self.haystack[self.last_end..]
                        .char_indices()
                        .nth(1)
                        .map(|(i, _)| self.last_end + i)
                        .unwrap_or(self.haystack.len());
                    self.last_end = next_char_boundary;
                    self.last_match_empty = false;
                    return self.next();
                } else {
                    return None;
                }
            }
            self.last_match_empty = true;
            self.last_end = m.end();
        } else {
            self.last_match_empty = false;
            self.last_end = m.end();
        }

        Some(m)
    }
}

/// An iterator over all capture groups for all matches in a haystack.
///
/// This struct is created by the [`Regex::captures_iter`] method.
pub struct CaptureMatches<'r, 'h> {
    regex: &'r Regex,
    haystack: &'h str,
    last_end: usize,
    last_match_empty: bool,
}

impl<'r, 'h> CaptureMatches<'r, 'h> {
    pub(crate) fn new(regex: &'r Regex, haystack: &'h str) -> Self {
        CaptureMatches {
            regex,
            haystack,
            last_end: 0,
            last_match_empty: false,
        }
    }
}

impl<'r, 'h> Iterator for CaptureMatches<'r, 'h> {
    type Item = Captures<'h>;

    fn next(&mut self) -> Option<Captures<'h>> {
        if self.last_end > self.haystack.len() {
            return None;
        }

        let caps = self.regex.captures_at(self.haystack, self.last_end)?;
        let m = caps.get(0)?;

        // Handle empty matches to avoid infinite loops
        if m.is_empty() {
            if self.last_match_empty {
                // Move forward by one character
                if self.last_end < self.haystack.len() {
                    let next_char_boundary = self.haystack[self.last_end..]
                        .char_indices()
                        .nth(1)
                        .map(|(i, _)| self.last_end + i)
                        .unwrap_or(self.haystack.len());
                    self.last_end = next_char_boundary;
                    self.last_match_empty = false;
                    return self.next();
                } else {
                    return None;
                }
            }
            self.last_match_empty = true;
            self.last_end = m.end();
        } else {
            self.last_match_empty = false;
            self.last_end = m.end();
        }

        Some(caps)
    }
}

/// An iterator over substrings of a haystack delimited by regex matches.
///
/// This struct is created by the [`Regex::split`] method.
pub struct Split<'r, 'h> {
    finder: Matches<'r, 'h>,
    haystack: &'h str,
    last_end: usize,
    done: bool,
}

impl<'r, 'h> Split<'r, 'h> {
    pub(crate) fn new(regex: &'r Regex, haystack: &'h str) -> Self {
        Split {
            finder: Matches::new(regex, haystack),
            haystack,
            last_end: 0,
            done: false,
        }
    }
}

impl<'r, 'h> Iterator for Split<'r, 'h> {
    type Item = &'h str;

    fn next(&mut self) -> Option<&'h str> {
        if self.done {
            return None;
        }

        match self.finder.next() {
            Some(m) => {
                let text = &self.haystack[self.last_end..m.start()];
                self.last_end = m.end();
                Some(text)
            }
            None => {
                self.done = true;
                Some(&self.haystack[self.last_end..])
            }
        }
    }
}

/// An iterator over at most N substrings of a haystack delimited by regex matches.
///
/// This struct is created by the [`Regex::splitn`] method.
pub struct SplitN<'r, 'h> {
    split: Split<'r, 'h>,
    limit: usize,
    count: usize,
}

impl<'r, 'h> SplitN<'r, 'h> {
    pub(crate) fn new(regex: &'r Regex, haystack: &'h str, limit: usize) -> Self {
        SplitN {
            split: Split::new(regex, haystack),
            limit,
            count: 0,
        }
    }
}

impl<'r, 'h> Iterator for SplitN<'r, 'h> {
    type Item = &'h str;

    fn next(&mut self) -> Option<&'h str> {
        if self.count >= self.limit {
            return None;
        }

        self.count += 1;

        if self.count == self.limit {
            // Return the rest of the string
            if self.split.done {
                None
            } else {
                self.split.done = true;
                Some(&self.split.haystack[self.split.last_end..])
            }
        } else {
            self.split.next()
        }
    }
}
