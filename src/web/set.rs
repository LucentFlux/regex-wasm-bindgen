use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::syntax::{Flags, Options};
use crate::web::error::Error;
use crate::web::regex::{Regex, RegexBuilder};

#[derive(Clone)]
pub struct RegexSet {
    patterns: Vec<String>,
    regexes: Vec<Regex>,
}

impl RegexSet {
    pub fn new<I, S>(exprs: I) -> Result<RegexSet, Error>
    where
        S: AsRef<str>,
        I: IntoIterator<Item = S>,
    {
        RegexSetBuilder::new(exprs).build()
    }

    pub fn empty() -> RegexSet {
        RegexSet {
            patterns: Vec::new(),
            regexes: Vec::new(),
        }
    }

    pub fn is_match(&self, haystack: &str) -> bool {
        self.regexes.iter().any(|re| re.is_match(haystack))
    }

    pub fn matches(&self, haystack: &str) -> SetMatches {
        let matched: Vec<bool> = self
            .regexes
            .iter()
            .map(|re| re.is_match(haystack))
            .collect();
        SetMatches {
            matched_any: matched.iter().any(|&b| b),
            matched,
        }
    }

    pub fn len(&self) -> usize {
        self.regexes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.regexes.is_empty()
    }

    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }
}

impl fmt::Debug for RegexSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RegexSet({:?})", self.patterns)
    }
}

impl Default for RegexSet {
    fn default() -> RegexSet {
        RegexSet::empty()
    }
}

#[derive(Clone, Debug)]
pub struct SetMatches {
    matched_any: bool,
    matched: Vec<bool>,
}

impl SetMatches {
    pub fn matched_any(&self) -> bool {
        self.matched_any
    }

    pub fn matched(&self, index: usize) -> bool {
        self.matched[index]
    }

    pub fn len(&self) -> usize {
        self.matched.len()
    }

    pub fn is_empty(&self) -> bool {
        self.matched.is_empty()
    }

    pub fn iter(&self) -> SetMatchesIter<'_> {
        SetMatchesIter {
            matched: &self.matched,
            at: 0,
        }
    }
}

impl IntoIterator for SetMatches {
    type IntoIter = SetMatchesIntoIter;
    type Item = usize;

    fn into_iter(self) -> SetMatchesIntoIter {
        SetMatchesIntoIter {
            matched: self.matched,
            at: 0,
        }
    }
}

impl<'a> IntoIterator for &'a SetMatches {
    type IntoIter = SetMatchesIter<'a>;
    type Item = usize;

    fn into_iter(self) -> SetMatchesIter<'a> {
        self.iter()
    }
}

#[derive(Clone, Debug)]
pub struct SetMatchesIntoIter {
    matched: Vec<bool>,
    at: usize,
}

impl Iterator for SetMatchesIntoIter {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        while self.at < self.matched.len() {
            let i = self.at;
            self.at += 1;
            if self.matched[i] {
                return Some(i);
            }
        }
        None
    }
}

impl core::iter::FusedIterator for SetMatchesIntoIter {}

#[derive(Clone, Debug)]
pub struct SetMatchesIter<'a> {
    matched: &'a [bool],
    at: usize,
}

impl Iterator for SetMatchesIter<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        while self.at < self.matched.len() {
            let i = self.at;
            self.at += 1;
            if self.matched[i] {
                return Some(i);
            }
        }
        None
    }
}

impl core::iter::FusedIterator for SetMatchesIter<'_> {}

#[derive(Clone, Debug)]
pub struct RegexSetBuilder {
    patterns: Vec<String>,
    opts: Options,
}

impl RegexSetBuilder {
    pub fn new<I, S>(patterns: I) -> RegexSetBuilder
    where
        S: AsRef<str>,
        I: IntoIterator<Item = S>,
    {
        RegexSetBuilder {
            patterns: patterns
                .into_iter()
                .map(|p| String::from(p.as_ref()))
                .collect(),
            opts: Options::default(),
        }
    }

    pub fn build(&self) -> Result<RegexSet, Error> {
        let mut regexes = Vec::with_capacity(self.patterns.len());
        for pattern in &self.patterns {
            let mut builder = RegexBuilder::new(pattern);
            apply(&mut builder, &self.opts);
            regexes.push(builder.build()?);
        }
        Ok(RegexSet {
            patterns: self.patterns.clone(),
            regexes,
        })
    }

    fn flags(&mut self) -> &mut Flags {
        &mut self.opts.flags
    }

    pub fn case_insensitive(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().case_insensitive = yes;
        self
    }

    pub fn multi_line(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().multi_line = yes;
        self
    }

    pub fn dot_matches_new_line(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().dot_matches_new_line = yes;
        self
    }

    pub fn crlf(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().crlf = yes;
        self
    }

    pub fn line_terminator(&mut self, byte: u8) -> &mut RegexSetBuilder {
        self.opts.line_terminator = byte;
        self
    }

    pub fn swap_greed(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().swap_greed = yes;
        self
    }

    pub fn ignore_whitespace(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().ignore_whitespace = yes;
        self
    }

    pub fn unicode(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().unicode = yes;
        self
    }

    pub fn octal(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.opts.octal = yes;
        self
    }

    pub fn size_limit(&mut self, _limit: usize) -> &mut RegexSetBuilder {
        self
    }

    pub fn dfa_size_limit(&mut self, _limit: usize) -> &mut RegexSetBuilder {
        self
    }

    pub fn nest_limit(&mut self, limit: u32) -> &mut RegexSetBuilder {
        self.opts.nest_limit = limit;
        self
    }
}

fn apply(builder: &mut RegexBuilder, opts: &Options) {
    builder
        .case_insensitive(opts.flags.case_insensitive)
        .multi_line(opts.flags.multi_line)
        .dot_matches_new_line(opts.flags.dot_matches_new_line)
        .swap_greed(opts.flags.swap_greed)
        .ignore_whitespace(opts.flags.ignore_whitespace)
        .unicode(opts.flags.unicode)
        .crlf(opts.flags.crlf)
        .octal(opts.octal)
        .nest_limit(opts.nest_limit)
        .line_terminator(opts.line_terminator);
}
