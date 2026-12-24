//! `RegexSet`, emulated as N independent programs.
//!
//! Upstream compiles a set into one multi-pattern automaton; here `is_match`
//! probes until the first hit and `matches` probes all N (DESIGN.md 7.4). The
//! observable contract -- *which* patterns matched, not where -- is fully
//! expressible; only the performance profile differs, which the README notes.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::iter::Enumerate;
use core::ops::Range;
use core::slice;

use crate::syntax::{Flags, Options};
use crate::web::error::Error;
use crate::web::regex::{Regex, RegexBuilder};
use crate::web::runtime::check_start;

/// A set of regexes, matched against a haystack in one call.
#[derive(Clone)]
pub struct RegexSet {
    patterns: Vec<String>,
    regexes: Vec<Regex>,
}

impl RegexSet {
    /// Compiles a set of patterns.
    pub fn new<I, S>(exprs: I) -> Result<RegexSet, Error>
    where
        S: AsRef<str>,
        I: IntoIterator<Item = S>,
    {
        RegexSetBuilder::new(exprs).build()
    }

    /// A set that matches nothing.
    pub fn empty() -> RegexSet {
        RegexSet {
            patterns: Vec::new(),
            regexes: Vec::new(),
        }
    }

    /// True if any pattern in the set matches.
    pub fn is_match(&self, haystack: &str) -> bool {
        self.is_match_at(haystack, 0)
    }

    /// Like `is_match`, but starts the search at the given byte offset, with
    /// the same treatment of context as [`Regex::is_match_at`].
    pub fn is_match_at(&self, haystack: &str, start: usize) -> bool {
        // Checked here too because an empty set never reaches a search.
        check_start(haystack, start);
        self.regexes
            .iter()
            .any(|re| re.is_match_at(haystack, start))
    }

    /// Which patterns in the set match.
    pub fn matches(&self, haystack: &str) -> SetMatches {
        self.matches_at(haystack, 0)
    }

    /// Like `matches`, but starts the search at the given byte offset, with the
    /// same treatment of context as [`Regex::is_match_at`].
    pub fn matches_at(&self, haystack: &str, start: usize) -> SetMatches {
        let mut matched = alloc::vec![false; self.len()];
        SetMatches {
            matched_any: self.matches_read_at(&mut matched, haystack, start),
            matched,
        }
    }

    /// Sets `matches[i]` for every pattern `i` that matches, and leaves the
    /// other entries as the caller had them. Returns whether any matched.
    #[doc(hidden)]
    pub fn matches_read_at(&self, matches: &mut [bool], haystack: &str, start: usize) -> bool {
        check_start(haystack, start);
        let mut any = false;
        for (i, re) in self.regexes.iter().enumerate() {
            if re.is_match_at(haystack, start) {
                matches[i] = true;
                any = true;
            }
        }
        any
    }

    #[doc(hidden)]
    pub fn read_matches_at(&self, matches: &mut [bool], haystack: &str, start: usize) -> bool {
        self.matches_read_at(matches, haystack, start)
    }

    /// The number of patterns in the set.
    pub fn len(&self) -> usize {
        self.regexes.len()
    }

    /// True if the set is empty.
    pub fn is_empty(&self) -> bool {
        self.regexes.is_empty()
    }

    /// The patterns the set was built from.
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

/// The result of matching a [`RegexSet`] against a haystack.
#[derive(Clone, Debug)]
pub struct SetMatches {
    matched_any: bool,
    matched: Vec<bool>,
}

impl SetMatches {
    /// True if any pattern matched.
    pub fn matched_any(&self) -> bool {
        self.matched_any
    }

    /// True if every pattern matched, which an empty set's trivially did.
    pub fn matched_all(&self) -> bool {
        self.matched.iter().all(|&b| b)
    }

    /// True if the pattern at `index` matched.
    ///
    /// # Panics
    ///
    /// If `index` is out of range, matching upstream -- returning `false` there
    /// would turn a caller's off-by-one into a silently wrong answer.
    pub fn matched(&self, index: usize) -> bool {
        self.matched[index]
    }

    /// The number of patterns in the originating set.
    pub fn len(&self) -> usize {
        self.matched.len()
    }

    /// True if the originating set was empty.
    pub fn is_empty(&self) -> bool {
        self.matched.is_empty()
    }

    /// The indices of the patterns that matched.
    pub fn iter(&self) -> SetMatchesIter<'_> {
        SetMatchesIter {
            it: self.matched.iter().enumerate(),
        }
    }
}

impl IntoIterator for SetMatches {
    type IntoIter = SetMatchesIntoIter;
    type Item = usize;

    fn into_iter(self) -> SetMatchesIntoIter {
        SetMatchesIntoIter {
            it: 0..self.matched.len(),
            matched: self.matched,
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

/// An owning iterator over the indices that matched.
#[derive(Clone, Debug)]
pub struct SetMatchesIntoIter {
    matched: Vec<bool>,
    it: Range<usize>,
}

impl Iterator for SetMatchesIntoIter {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        self.it.by_ref().find(|&i| self.matched[i])
    }

    // Counts the patterns left to look at, matched or not, as upstream does.
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }
}

impl DoubleEndedIterator for SetMatchesIntoIter {
    fn next_back(&mut self) -> Option<usize> {
        self.it.by_ref().rfind(|&i| self.matched[i])
    }
}

impl core::iter::FusedIterator for SetMatchesIntoIter {}

/// A borrowing iterator over the indices that matched.
#[derive(Clone, Debug)]
pub struct SetMatchesIter<'a> {
    it: Enumerate<slice::Iter<'a, bool>>,
}

impl Iterator for SetMatchesIter<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        self.it.find(|&(_, &yes)| yes).map(|(i, _)| i)
    }

    // Counts the patterns left to look at, matched or not, as upstream does.
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }
}

impl DoubleEndedIterator for SetMatchesIter<'_> {
    fn next_back(&mut self) -> Option<usize> {
        self.it.rfind(|&(_, &yes)| yes).map(|(i, _)| i)
    }
}

impl core::iter::FusedIterator for SetMatchesIter<'_> {}

/// A configurable builder for a [`RegexSet`].
#[derive(Clone, Debug)]
pub struct RegexSetBuilder {
    patterns: Vec<String>,
    opts: Options,
}

impl RegexSetBuilder {
    /// Starts building a set from the given patterns.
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

    /// Compiles every pattern in the set.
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

    /// `i`
    pub fn case_insensitive(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().case_insensitive = yes;
        self
    }

    /// `m`
    pub fn multi_line(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().multi_line = yes;
        self
    }

    /// `s`
    pub fn dot_matches_new_line(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().dot_matches_new_line = yes;
        self
    }

    /// `R`
    pub fn crlf(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().crlf = yes;
        self
    }

    /// The byte that `.` excludes and that `(?m)^`/`$` break on.
    pub fn line_terminator(&mut self, byte: u8) -> &mut RegexSetBuilder {
        self.opts.line_terminator = byte;
        self
    }

    /// `U`
    pub fn swap_greed(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().swap_greed = yes;
        self
    }

    /// `x`
    pub fn ignore_whitespace(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().ignore_whitespace = yes;
        self
    }

    /// `u`
    pub fn unicode(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.flags().unicode = yes;
        self
    }

    /// Whether to treat `\1` as an octal escape rather than an error.
    pub fn octal(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.opts.octal = yes;
        self
    }

    /// Accepted and ignored on the web backend.
    pub fn size_limit(&mut self, _limit: usize) -> &mut RegexSetBuilder {
        self
    }

    /// Accepted and ignored on the web backend.
    pub fn dfa_size_limit(&mut self, _limit: usize) -> &mut RegexSetBuilder {
        self
    }

    /// The maximum nesting depth the parser will accept.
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
