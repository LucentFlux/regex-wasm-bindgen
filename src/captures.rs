use crate::match_impl::Match;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Captures<'h> {
    haystack: &'h str,
    groups: Vec<Option<(usize, usize)>>,
    named_groups: HashMap<String, usize>,
}

impl<'h> Captures<'h> {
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

    pub fn get(&self, i: usize) -> Option<Match<'h>> {
        self.groups.get(i).and_then(|opt| {
            opt.map(|(start, end)| Match::new(self.haystack, start, end))
        })
    }

    pub fn name(&self, name: &str) -> Option<Match<'h>> {
        self.named_groups.get(name).and_then(|&i| self.get(i))
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.groups.len()
    }

    pub fn iter(&'h self) -> CapturesIter<'h> {
        CapturesIter {
            caps: self,
            idx: 0,
        }
    }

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
                        chars.next();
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
                        if let Ok(idx) = name.parse::<usize>() {
                            if let Some(m) = self.get(idx) {
                                dst.push_str(m.as_str());
                            }
                        } else if let Some(m) = self.name(&name) {
                            dst.push_str(m.as_str());
                        }
                    }
                    Some(&c) if c.is_alphabetic() || c == '_' => {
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

    fn index(&self, i: usize) -> &str {
        self.get(i)
            .map(|m| m.as_str())
            .unwrap_or_else(|| panic!("no capture group at index {}", i))
    }
}

impl<'h, 'n> std::ops::Index<&'n str> for Captures<'h> {
    type Output = str;

    fn index(&self, name: &'n str) -> &str {
        self.name(name)
            .map(|m| m.as_str())
            .unwrap_or_else(|| panic!("no capture group named '{}'", name))
    }
}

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
