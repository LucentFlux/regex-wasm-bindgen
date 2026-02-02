//! Captures type representing capture groups from a match.

use crate::match_impl::Match;
use std::collections::HashMap;

/// Represents the capture groups for a single match.
///
/// The `0`th capture always corresponds to the entire match.
/// Each subsequent index corresponds to the Nth capture group,
/// ordered by the position of the opening parenthesis.
#[derive(Clone, Debug)]
pub struct Captures<'h> {
    haystack: &'h str,
    /// Vector of (start, end) byte offsets. None means the group didn't participate.
    groups: Vec<Option<(usize, usize)>>,
    /// Map from group name to group index.
    named_groups: HashMap<String, usize>,
}

impl<'h> Captures<'h> {
    /// Creates new Captures.
    pub(crate) fn new(
        haystack: &'h str,
        groups: Vec<Option<(usize, usize)>>,
        named_groups: HashMap<String, usize>,
    ) -> Self {
        Captures {
            haystack,
            groups,
            named_groups,
        }
    }

    /// Returns the match associated with the capture group at index `i`.
    ///
    /// If `i` does not correspond to a capture group, or if the capture group
    /// did not participate in the match, then `None` is returned.
    ///
    /// # Panics
    ///
    /// Does not panic, but returns `None` for out-of-bounds indices.
    pub fn get(&self, i: usize) -> Option<Match<'h>> {
        self.groups.get(i).and_then(|opt| {
            opt.map(|(start, end)| Match::new(self.haystack, start, end))
        })
    }

    /// Returns the match for the capture group named `name`.
    ///
    /// If `name` isn't a valid capture group or didn't match anything,
    /// then `None` is returned.
    pub fn name(&self, name: &str) -> Option<Match<'h>> {
        self.named_groups.get(name).and_then(|&i| self.get(i))
    }

    /// Returns the number of captured groups.
    ///
    /// This is always at least `1`, since every regex has at least one capture
    /// group that corresponds to the full match.
    #[inline]
    pub fn len(&self) -> usize {
        self.groups.len()
    }

    /// Returns an iterator over all capture groups.
    ///
    /// This includes both the overall match (at index 0) and any capture
    /// groups in the regex.
    pub fn iter(&'h self) -> CapturesIter<'h> {
        CapturesIter {
            caps: self,
            idx: 0,
        }
    }

    /// Expands all instances of `$name` and `$N` in `replacement` to the
    /// corresponding capture group and writes them to `dst`.
    ///
    /// `$name` refers to a named capture group, while `$N` (where N is a
    /// non-negative integer) refers to an unnamed capture group.
    ///
    /// If a capture group doesn't exist or didn't match, it is replaced with
    /// the empty string.
    ///
    /// To write a literal `$`, use `$$`.
    pub fn expand(&self, replacement: &str, dst: &mut String) {
        let mut chars = replacement.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '$' {
                match chars.peek() {
                    Some('$') => {
                        dst.push('$');
                        chars.next();
                    }
                    Some(&c) if c.is_ascii_digit() => {
                        // Parse number
                        let mut num = String::new();
                        while let Some(&c) = chars.peek() {
                            if c.is_ascii_digit() {
                                num.push(c);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        if let Ok(idx) = num.parse::<usize>() {
                            if let Some(m) = self.get(idx) {
                                dst.push_str(m.as_str());
                            }
                        }
                    }
                    Some('{') => {
                        chars.next(); // consume '{'
                        let mut name = String::new();
                        while let Some(&c) = chars.peek() {
                            if c == '}' {
                                chars.next();
                                break;
                            } else {
                                name.push(c);
                                chars.next();
                            }
                        }
                        // Try as number first, then as name
                        if let Ok(idx) = name.parse::<usize>() {
                            if let Some(m) = self.get(idx) {
                                dst.push_str(m.as_str());
                            }
                        } else if let Some(m) = self.name(&name) {
                            dst.push_str(m.as_str());
                        }
                    }
                    Some(&c) if c.is_alphabetic() || c == '_' => {
                        // Parse name without braces
                        let mut name = String::new();
                        while let Some(&c) = chars.peek() {
                            if c.is_alphanumeric() || c == '_' {
                                name.push(c);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        if let Some(m) = self.name(&name) {
                            dst.push_str(m.as_str());
                        }
                    }
                    _ => {
                        dst.push('$');
                    }
                }
            } else {
                dst.push(c);
            }
        }
    }
}

impl<'h> std::ops::Index<usize> for Captures<'h> {
    type Output = str;

    /// Get the text of the capture group at index `i`.
    ///
    /// # Panics
    ///
    /// Panics if `i` is not a valid capture group or if the capture group
    /// did not match.
    fn index(&self, i: usize) -> &str {
        self.get(i)
            .map(|m| m.as_str())
            .unwrap_or_else(|| panic!("no capture group at index {}", i))
    }
}

impl<'h, 'n> std::ops::Index<&'n str> for Captures<'h> {
    type Output = str;

    /// Get the text of the capture group with name `name`.
    ///
    /// # Panics
    ///
    /// Panics if there is no capture group named `name` or if the capture
    /// group did not match.
    fn index(&self, name: &'n str) -> &str {
        self.name(name)
            .map(|m| m.as_str())
            .unwrap_or_else(|| panic!("no capture group named '{}'", name))
    }
}

/// An iterator over capture groups.
pub struct CapturesIter<'h> {
    caps: &'h Captures<'h>,
    idx: usize,
}

impl<'h> Iterator for CapturesIter<'h> {
    type Item = Option<Match<'h>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.idx >= self.caps.len() {
            None
        } else {
            let item = self.caps.get(self.idx);
            self.idx += 1;
            Some(item)
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.caps.len() - self.idx;
        (remaining, Some(remaining))
    }
}

impl<'h> ExactSizeIterator for CapturesIter<'h> {}
