use alloc::string::String;
use alloc::sync::Arc;
use core::fmt;
use core::ops::{Index, Range};
use core::str::FromStr;

use crate::syntax::{self, Flags, Options};
use crate::web::error::Error;
use crate::web::replace::Replacer;
use crate::web::runtime::{self, Searcher, Shared, Spans};

#[derive(Clone)]
pub struct Regex {
    shared: Arc<Shared>,
}

impl Regex {
    pub fn new(re: &str) -> Result<Regex, Error> {
        RegexBuilder::new(re).build()
    }

    fn build(pattern: &str, opts: &Options) -> Result<Regex, Error> {
        let program = syntax::transpile(pattern, opts)?;
        // Compile eagerly so engine/baseline errors surface in `Regex::new`.
        runtime::compile(&program.source, &program.flags, pattern)?;
        Ok(Regex {
            shared: Arc::new(Shared {
                pattern: runtime::boxed(pattern),
                source: runtime::boxed(&program.source),
                flags: runtime::boxed(&program.flags),
                groups: program.groups,
                static_explicit_captures_len: program.static_explicit_captures_len,
                id: runtime::next_id(),
            }),
        })
    }

    fn ngroups(&self) -> usize {
        self.shared.groups.len()
    }

    fn search(&self, haystack: &str, start: usize, groups: usize) -> Option<Spans> {
        runtime::check_start(haystack, start);
        runtime::with_regexp(&self.shared, |re| {
            runtime::search_at(re, haystack, start, &self.shared.groups, groups)
        })
        .expect("the pattern compiled successfully in Regex::new")
    }

    fn searcher<'h>(&self, haystack: &'h str, groups: usize) -> Searcher<'h> {
        Searcher::new(haystack, groups)
    }

    fn advance(&self, it: &mut Searcher<'_>) -> Option<Spans> {
        runtime::with_regexp(&self.shared, |re| it.next(re, &self.shared.groups))
            .expect("the pattern compiled successfully in Regex::new")
    }

    pub fn is_match(&self, haystack: &str) -> bool {
        self.is_match_at(haystack, 0)
    }

    pub fn find<'h>(&self, haystack: &'h str) -> Option<Match<'h>> {
        self.find_at(haystack, 0)
    }

    pub fn find_iter<'r, 'h>(&'r self, haystack: &'h str) -> Matches<'r, 'h> {
        Matches {
            re: self,
            it: self.searcher(haystack, 1),
        }
    }

    pub fn captures<'h>(&self, haystack: &'h str) -> Option<Captures<'h>> {
        self.captures_at(haystack, 0)
    }

    pub fn captures_iter<'r, 'h>(&'r self, haystack: &'h str) -> CaptureMatches<'r, 'h> {
        CaptureMatches {
            re: self,
            it: self.searcher(haystack, self.ngroups()),
        }
    }

    pub fn split<'r, 'h>(&'r self, haystack: &'h str) -> Split<'r, 'h> {
        Split {
            finder: self.find_iter(haystack),
            last: 0,
            done: false,
            haystack,
        }
    }

    pub fn splitn<'r, 'h>(&'r self, haystack: &'h str, limit: usize) -> SplitN<'r, 'h> {
        SplitN {
            splits: self.split(haystack),
            limit,
        }
    }

    pub fn is_match_at(&self, haystack: &str, start: usize) -> bool {
        self.search(haystack, start, 1).is_some()
    }

    pub fn find_at<'h>(&self, haystack: &'h str, start: usize) -> Option<Match<'h>> {
        let spans = self.search(haystack, start, 1)?;
        let (s, e) = spans[0]?;
        Some(Match::new(haystack, s, e))
    }

    pub fn captures_at<'h>(&self, haystack: &'h str, start: usize) -> Option<Captures<'h>> {
        let spans = self.search(haystack, start, self.ngroups())?;
        Some(Captures {
            haystack,
            spans,
            shared: Arc::clone(&self.shared),
        })
    }

    pub fn captures_read<'h>(
        &self,
        locs: &mut CaptureLocations,
        haystack: &'h str,
    ) -> Option<Match<'h>> {
        self.captures_read_at(locs, haystack, 0)
    }

    pub fn captures_read_at<'h>(
        &self,
        locs: &mut CaptureLocations,
        haystack: &'h str,
        start: usize,
    ) -> Option<Match<'h>> {
        let spans = match self.search(haystack, start, self.ngroups()) {
            Some(spans) => spans,
            None => {
                // Clear stale capture slots on miss to match upstream when reusing `CaptureLocations`.
                locs.spans.iter_mut().for_each(|slot| *slot = None);
                return None;
            }
        };
        let (s, e) = spans[0]?;
        locs.spans = spans;
        Some(Match::new(haystack, s, e))
    }

    #[doc(hidden)]
    pub fn read_captures_at<'h>(
        &self,
        locs: &mut CaptureLocations,
        haystack: &'h str,
        start: usize,
    ) -> Option<Match<'h>> {
        self.captures_read_at(locs, haystack, start)
    }

    pub fn shortest_match(&self, haystack: &str) -> Option<usize> {
        self.shortest_match_at(haystack, 0)
    }

    pub fn shortest_match_at(&self, haystack: &str, start: usize) -> Option<usize> {
        self.find_at(haystack, start).map(|m| m.end())
    }

    pub fn replace<'h, R: Replacer>(&self, haystack: &'h str, rep: R) -> std::borrow::Cow<'h, str> {
        self.replacen(haystack, 1, rep)
    }

    pub fn replace_all<'h, R: Replacer>(
        &self,
        haystack: &'h str,
        rep: R,
    ) -> std::borrow::Cow<'h, str> {
        self.replacen(haystack, 0, rep)
    }

    pub fn replacen<'h, R: Replacer>(
        &self,
        haystack: &'h str,
        limit: usize,
        mut rep: R,
    ) -> std::borrow::Cow<'h, str> {
        if let Some(literal) = rep.no_expansion() {
            let mut it = self.find_iter(haystack).enumerate().peekable();
            if it.peek().is_none() {
                return std::borrow::Cow::Borrowed(haystack);
            }
            let mut new = String::with_capacity(haystack.len());
            let mut last = 0;
            for (i, m) in it {
                if limit > 0 && i >= limit {
                    break;
                }
                new.push_str(&haystack[last..m.start()]);
                new.push_str(&literal);
                last = m.end();
            }
            new.push_str(&haystack[last..]);
            return std::borrow::Cow::Owned(new);
        }

        let mut it = self.captures_iter(haystack).enumerate().peekable();
        if it.peek().is_none() {
            return std::borrow::Cow::Borrowed(haystack);
        }
        let mut new = String::with_capacity(haystack.len());
        let mut last = 0;
        for (i, caps) in it {
            if limit > 0 && i >= limit {
                break;
            }
            let m = caps.get(0).expect("group 0 always participates");
            new.push_str(&haystack[last..m.start()]);
            rep.replace_append(&caps, &mut new);
            last = m.end();
        }
        new.push_str(&haystack[last..]);
        std::borrow::Cow::Owned(new)
    }

    pub fn as_str(&self) -> &str {
        &self.shared.pattern
    }

    pub fn capture_names(&self) -> CaptureNames<'_> {
        CaptureNames {
            names: &self.shared.groups.names,
            at: 0,
        }
    }

    pub fn captures_len(&self) -> usize {
        self.ngroups()
    }

    pub fn static_captures_len(&self) -> Option<usize> {
        self.shared.static_explicit_captures_len.map(|n| n + 1)
    }

    pub fn capture_locations(&self) -> CaptureLocations {
        CaptureLocations {
            spans: alloc::vec![None; self.ngroups()],
        }
    }

    #[doc(hidden)]
    pub fn locations(&self) -> CaptureLocations {
        self.capture_locations()
    }
}

impl fmt::Debug for Regex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Regex").field(&self.as_str()).finish()
    }
}

impl fmt::Display for Regex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl FromStr for Regex {
    type Err = Error;

    fn from_str(s: &str) -> Result<Regex, Error> {
        Regex::new(s)
    }
}

impl TryFrom<&str> for Regex {
    type Error = Error;

    fn try_from(s: &str) -> Result<Regex, Error> {
        Regex::new(s)
    }
}

impl TryFrom<String> for Regex {
    type Error = Error;

    fn try_from(s: String) -> Result<Regex, Error> {
        Regex::new(&s)
    }
}

#[derive(Copy, Clone, Eq, PartialEq)]
pub struct Match<'h> {
    haystack: &'h str,
    start: usize,
    end: usize,
}

impl<'h> Match<'h> {
    fn new(haystack: &'h str, start: usize, end: usize) -> Match<'h> {
        Match {
            haystack,
            start,
            end,
        }
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn end(&self) -> usize {
        self.end
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    pub fn as_str(&self) -> &'h str {
        &self.haystack[self.range()]
    }
}

impl fmt::Debug for Match<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Match")
            .field("start", &self.start)
            .field("end", &self.end)
            .field("string", &self.as_str())
            .finish()
    }
}

impl<'h> From<Match<'h>> for &'h str {
    fn from(m: Match<'h>) -> &'h str {
        m.as_str()
    }
}

impl From<Match<'_>> for Range<usize> {
    fn from(m: Match<'_>) -> Range<usize> {
        m.range()
    }
}

pub struct Captures<'h> {
    haystack: &'h str,
    spans: Spans,
    shared: Arc<Shared>,
}

impl<'h> Captures<'h> {
    pub fn get(&self, i: usize) -> Option<Match<'h>> {
        self.spans
            .get(i)
            .copied()
            .flatten()
            .map(|(s, e)| Match::new(self.haystack, s, e))
    }

    pub fn get_match(&self) -> Match<'h> {
        self.get(0).expect("group 0 always participates")
    }

    pub fn name(&self, name: &str) -> Option<Match<'h>> {
        let i = self.shared.groups.index_of_name(name)?;
        self.get(i)
    }

    pub fn iter<'c>(&'c self) -> SubCaptureMatches<'c, 'h> {
        SubCaptureMatches { caps: self, at: 0 }
    }

    // Upstream has no `is_empty`, so calling one must not compile here either.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn expand(&self, replacement: &str, dst: &mut String) {
        crate::expand::interpolate(
            replacement,
            |i, out| {
                if let Some(m) = self.get(i) {
                    out.push_str(m.as_str());
                }
            },
            |name| self.shared.groups.index_of_name(name),
            dst,
        );
    }

    pub fn extract<const N: usize>(&self) -> (&'h str, [&'h str; N]) {
        let len = self.len();
        assert_eq!(
            N + 1,
            len,
            "asked for {} groups from a regex with {} (including the implicit one)",
            N,
            len
        );
        let mut out = [""; N];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self
                .get(i + 1)
                .expect("all capture groups must participate")
                .as_str();
        }
        (
            self.get(0).expect("group 0 always participates").as_str(),
            out,
        )
    }
}

impl fmt::Debug for Captures<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Captures").field(&DebugMap(self)).finish()
    }
}

struct DebugMap<'c, 'h>(&'c Captures<'h>);

impl fmt::Debug for DebugMap<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for (i, name) in self.0.shared.groups.names.iter().enumerate() {
            let key = DebugKey(i, name.as_deref());
            match self.0.get(i) {
                Some(m) => map.entry(&key, &DebugValue(m)),
                None => map.entry(&key, &None::<()>),
            };
        }
        map.finish()
    }
}

struct DebugKey<'c>(usize, Option<&'c str>);

impl fmt::Debug for DebugKey<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)?;
        match self.1 {
            Some(name) => write!(f, "/{:?}", name),
            None => Ok(()),
        }
    }
}

struct DebugValue<'h>(Match<'h>);

impl fmt::Debug for DebugValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = &self.0;
        write!(f, "{}..{}/{:?}", m.start(), m.end(), m.as_str())
    }
}

impl<'h> Index<usize> for Captures<'h> {
    type Output = str;

    fn index(&self, i: usize) -> &str {
        self.get(i)
            .map(|m| m.as_str())
            .unwrap_or_else(|| panic!("no group at index '{}'", i))
    }
}

impl<'h> Index<&str> for Captures<'h> {
    type Output = str;

    fn index(&self, name: &str) -> &str {
        self.name(name)
            .map(|m| m.as_str())
            .unwrap_or_else(|| panic!("no group named '{}'", name))
    }
}

#[doc(hidden)]
pub type Locations = CaptureLocations;

#[derive(Clone, Debug)]
pub struct CaptureLocations {
    spans: Spans,
}

impl CaptureLocations {
    pub fn get(&self, i: usize) -> Option<(usize, usize)> {
        self.spans.get(i).copied().flatten()
    }

    #[doc(hidden)]
    pub fn pos(&self, i: usize) -> Option<(usize, usize)> {
        self.get(i)
    }

    // Upstream has no `is_empty`, so calling one must not compile here either.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.spans.len()
    }
}

#[derive(Debug)]
pub struct Matches<'r, 'h> {
    re: &'r Regex,
    it: Searcher<'h>,
}

impl<'r, 'h> Iterator for Matches<'r, 'h> {
    type Item = Match<'h>;

    fn next(&mut self) -> Option<Match<'h>> {
        let haystack = self.it.haystack();
        let spans = self.re.advance(&mut self.it)?;
        let (s, e) = spans[0]?;
        Some(Match::new(haystack, s, e))
    }
}

impl core::iter::FusedIterator for Matches<'_, '_> {}

#[derive(Debug)]
pub struct CaptureMatches<'r, 'h> {
    re: &'r Regex,
    it: Searcher<'h>,
}

impl<'r, 'h> Iterator for CaptureMatches<'r, 'h> {
    type Item = Captures<'h>;

    fn next(&mut self) -> Option<Captures<'h>> {
        let haystack = self.it.haystack();
        let spans = self.re.advance(&mut self.it)?;
        Some(Captures {
            haystack,
            spans,
            shared: Arc::clone(&self.re.shared),
        })
    }
}

impl core::iter::FusedIterator for CaptureMatches<'_, '_> {}

#[derive(Debug)]
pub struct Split<'r, 'h> {
    finder: Matches<'r, 'h>,
    haystack: &'h str,
    last: usize,
    done: bool,
}

impl<'r, 'h> Iterator for Split<'r, 'h> {
    type Item = &'h str;

    fn next(&mut self) -> Option<&'h str> {
        if self.done {
            return None;
        }
        match self.finder.next() {
            None => {
                self.done = true;
                Some(&self.haystack[self.last..])
            }
            Some(m) => {
                let piece = &self.haystack[self.last..m.start()];
                self.last = m.end();
                Some(piece)
            }
        }
    }
}

impl core::iter::FusedIterator for Split<'_, '_> {}

#[derive(Debug)]
pub struct SplitN<'r, 'h> {
    splits: Split<'r, 'h>,
    limit: usize,
}

impl<'r, 'h> Iterator for SplitN<'r, 'h> {
    type Item = &'h str;

    fn next(&mut self) -> Option<&'h str> {
        if self.limit == 0 {
            return None;
        }
        self.limit -= 1;
        if self.limit > 0 {
            return self.splits.next();
        }
        // Return `None` if `Split` already finished, so a limit above the piece
        // count doesn't re-emit the tail and violate `FusedIterator`.
        if self.splits.done {
            return None;
        }
        let last = self.splits.last;
        let haystack = self.splits.haystack;
        self.splits.done = true;
        Some(&haystack[last..])
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.limit))
    }
}

impl core::iter::FusedIterator for SplitN<'_, '_> {}

#[derive(Clone, Debug)]
pub struct CaptureNames<'r> {
    names: &'r [Option<String>],
    at: usize,
}

impl<'r> Iterator for CaptureNames<'r> {
    type Item = Option<&'r str>;

    fn next(&mut self) -> Option<Option<&'r str>> {
        let name = self.names.get(self.at)?;
        self.at += 1;
        Some(name.as_deref())
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.names.len() - self.at;
        (n, Some(n))
    }

    fn count(self) -> usize {
        self.names.len() - self.at
    }
}

impl ExactSizeIterator for CaptureNames<'_> {}
impl core::iter::FusedIterator for CaptureNames<'_> {}

#[derive(Clone, Debug)]
pub struct SubCaptureMatches<'c, 'h> {
    caps: &'c Captures<'h>,
    at: usize,
}

impl<'c, 'h> Iterator for SubCaptureMatches<'c, 'h> {
    type Item = Option<Match<'h>>;

    fn next(&mut self) -> Option<Option<Match<'h>>> {
        if self.at >= self.caps.len() {
            return None;
        }
        let m = self.caps.get(self.at);
        self.at += 1;
        Some(m)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.caps.len() - self.at;
        (n, Some(n))
    }

    fn count(self) -> usize {
        self.caps.len() - self.at
    }
}

impl ExactSizeIterator for SubCaptureMatches<'_, '_> {}
impl core::iter::FusedIterator for SubCaptureMatches<'_, '_> {}

#[derive(Clone, Debug)]
pub struct RegexBuilder {
    pattern: String,
    opts: Options,
}

impl RegexBuilder {
    pub fn new(pattern: &str) -> RegexBuilder {
        RegexBuilder {
            pattern: String::from(pattern),
            opts: Options::default(),
        }
    }

    pub fn build(&self) -> Result<Regex, Error> {
        Regex::build(&self.pattern, &self.opts)
    }

    fn flags(&mut self) -> &mut Flags {
        &mut self.opts.flags
    }

    pub fn case_insensitive(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags().case_insensitive = yes;
        self
    }

    pub fn multi_line(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags().multi_line = yes;
        self
    }

    pub fn dot_matches_new_line(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags().dot_matches_new_line = yes;
        self
    }

    pub fn crlf(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags().crlf = yes;
        self
    }

    pub fn line_terminator(&mut self, byte: u8) -> &mut RegexBuilder {
        self.opts.line_terminator = byte;
        self
    }

    pub fn swap_greed(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags().swap_greed = yes;
        self
    }

    pub fn ignore_whitespace(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags().ignore_whitespace = yes;
        self
    }

    pub fn unicode(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags().unicode = yes;
        self
    }

    pub fn octal(&mut self, yes: bool) -> &mut RegexBuilder {
        self.opts.octal = yes;
        self
    }

    pub fn size_limit(&mut self, _limit: usize) -> &mut RegexBuilder {
        self
    }

    pub fn dfa_size_limit(&mut self, _limit: usize) -> &mut RegexBuilder {
        self
    }

    pub fn nest_limit(&mut self, limit: u32) -> &mut RegexBuilder {
        self.opts.nest_limit = limit;
        self
    }
}
