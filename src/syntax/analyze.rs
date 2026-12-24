use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::syntax::error::{Error, ErrorCode};
use crate::syntax::options::Options;
use crate::syntax::parser::Parsed;
use crate::syntax::tape::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseMode {
    None,
    UniformFlag,
    PerNode,
}

/// Rust capture index -> the JS capture indices it may live in, plus the name
/// table.
///
/// Usually the mapping is the identity: both languages number by opening
/// parenthesis, and most of what we emit is a one-for-one transcription. The
/// nullable-repetition fill (`emit::fill`) breaks that -- it duplicates the
/// body of a repetition, so one Rust group can end up spelled as several JS
/// groups, of which at most a few participate in any given match. Each Rust
/// group therefore maps to a *priority list*: the first entry that participated
/// is the one whose span upstream would have reported.
///
/// The lists are stored flat rather than as a `Vec<Vec<u32>>`: a `Vec` per
/// group is an allocation per group for a list that is one element long in
/// almost every pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMap {
    /// Every group's candidates, concatenated.
    to_js: Vec<u32>,
    /// `starts[k]..starts[k + 1]` is group `k`'s slice of `to_js`. One longer
    /// than the number of groups.
    starts: Vec<u32>,
    pub names: Vec<Option<String>>,
}

impl GroupMap {
    /// Builds the map from the `(rust group, JS group)` pairs the emitter
    /// recorded, which are already in priority order.
    pub fn new(names: Vec<Option<String>>, caps: &[(u32, u32)]) -> GroupMap {
        let mut to_js = Vec::with_capacity(names.len());
        let mut starts = Vec::with_capacity(names.len() + 1);
        starts.push(0);
        for k in 0..names.len() as u32 {
            // Group 0 is the whole match, which is JS group 0 and is never
            // emitted as a parenthesis.
            if k == 0 {
                to_js.push(0);
            } else {
                for &(rust, js) in caps {
                    if rust == k {
                        to_js.push(js);
                    }
                }
            }
            starts.push(to_js.len() as u32);
        }
        GroupMap {
            to_js,
            starts,
            names,
        }
    }

    pub fn len(&self) -> usize {
        self.starts.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The JS groups Rust group `k` may live in, most-preferred first.
    ///
    /// Several can participate in one match -- both mandatory copies in
    /// `X(.?){2,3}Y` always do -- which is why the order matters: the first one
    /// that participated is the one upstream's last iteration would have
    /// written. None may participate either, when the group is unset or upstream
    /// deleted it along with a `{0}` repetition.
    pub fn candidates(&self, k: usize) -> &[u32] {
        // `get` rather than `[lo..hi]`: a slice range that is out of bounds
        // panics with a *formatted* message, which is what would drag
        // `core::fmt` into every web binary (`syntax::fmt`, and the symbol
        // check in `ci/size-report.sh`).
        let lo = self.starts.get(k).copied().unwrap_or(0) as usize;
        let hi = self.starts.get(k + 1).copied().unwrap_or(0) as usize;
        self.to_js.get(lo..hi).unwrap_or(&[])
    }

    pub fn index_of_name(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n.as_deref() == Some(name))
    }
}

pub const NULLABLE: u8 = 1 << 0;
pub const SUCCEEDS: u8 = 1 << 1;
pub const EMPTY: u8 = 1 << 2;
pub const CAPTURES: u8 = 1 << 3;
pub const CONDITIONAL: u8 = 1 << 4;
/// Do all of its empty alternatives come after all of its consuming ones?
/// Trivially so when it is never empty, or never anything else. This is what
/// decides whether a nullable repetition body can be rewritten at all
/// (`emit::check_tail`).
pub const EMPTY_LAST: u8 = 1 << 5;

/// Do all of its matches span the same number of characters? Conservative: an
/// alternation only counts when its branches are all empty or all [`ONE`].
pub const FIXED: u8 = 1 << 6;
/// Does every match of it span exactly one character? Implies [`FIXED`].
pub const ONE: u8 = 1 << 7;

pub struct Props(Vec<u8>);

impl Props {
    pub fn get(&self, i: u32) -> u8 {
        self.0.get(i as usize).copied().unwrap_or(0)
    }

    pub fn has(&self, i: u32, bit: u8) -> bool {
        self.get(i) & bit != 0
    }
}

pub struct Analysis {
    pub case_mode: CaseMode,
    /// The capture names, indexed by Rust group, already truncated to the
    /// groups upstream keeps. The emitter turns this into a [`GroupMap`] once
    /// it knows which JS groups each one landed in.
    pub names: Vec<Option<String>>,
    pub static_explicit_captures_len: Option<usize>,
    pub props: Props,
}

pub fn analyze(pattern: &str, parsed: &Parsed, opts: &Options) -> Result<Analysis, Error> {
    let tape = &parsed.tape;
    let props = fold(tape);
    let static_explicit_captures_len = static_captures(tape);

    let mut ctx = Ctx {
        pattern,
        opts,
        tape,
        props: &props,
        needs_fold: false,
        flag_unusable: false,
    };
    ctx.check()?;

    let case_mode = if !ctx.needs_fold {
        CaseMode::None
    } else if ctx.flag_unusable {
        CaseMode::PerNode
    } else {
        CaseMode::UniformFlag
    };

    // `{0}` deletes its captures/names without shifting later indices;
    // trailing dead groups shrink `captures_len`.
    let dead = dead_captures(tape);
    let total = parsed.capture_names.len();
    let live_len = (1..total)
        .rev()
        .find(|i| !dead.contains(&(*i as u32)))
        .map(|i| i + 1)
        .unwrap_or(1);
    let mut names: Vec<Option<String>> = Vec::with_capacity(live_len);
    for (i, span) in parsed.capture_names.iter().take(live_len).enumerate() {
        let named = !span.is_empty() && !dead.contains(&(i as u32));
        names.push(named.then(|| {
            String::from(
                pattern
                    .get(span.start as usize..span.end as usize)
                    .unwrap_or(""),
            )
        }));
    }

    Ok(Analysis {
        case_mode,
        names,
        static_explicit_captures_len,
        props,
    })
}

fn fold(tape: &Tape) -> Props {
    let nodes = tape.nodes();
    let mut props = vec![0u8; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        let i = i as u32;
        let structural = NULLABLE | SUCCEEDS | EMPTY | EMPTY_LAST | FIXED;
        let mut bits = match node.kind {
            NodeKind::Empty => NULLABLE | SUCCEEDS | EMPTY,
            NodeKind::Assertion => NULLABLE | EMPTY,
            NodeKind::Literal | NodeKind::Dot | NodeKind::Class => FIXED | ONE,
            NodeKind::Capture => props[(i - 1) as usize] | CAPTURES,
            NodeKind::NonCapturing => props[(i - 1) as usize],
            NodeKind::ZeroOrOne | NodeKind::ZeroOrMore | NodeKind::OneOrMore | NodeKind::Range => {
                let (min, max) = node.bounds();
                let dead = max == Some(0);
                let body = props[(i - 1) as usize];
                let mut bits = 0;
                // A lazy quantifier that may run zero times prefers the empty
                // alternative first.
                if node.has(GREEDY) || min > 0 {
                    bits |= body & EMPTY_LAST;
                }
                if min == 0 || body & NULLABLE != 0 {
                    bits |= NULLABLE;
                }
                if min == 0 || body & SUCCEEDS != 0 {
                    bits |= SUCCEEDS;
                }
                if dead || body & EMPTY != 0 {
                    bits |= EMPTY;
                }
                if max == Some(min) {
                    bits |= body & FIXED;
                }
                if !dead && body & CAPTURES != 0 {
                    bits |= CAPTURES;
                    if min == 0 || body & CONDITIONAL != 0 {
                        bits |= CONDITIONAL;
                    }
                }
                bits
            }
            NodeKind::Concat => {
                let (all, any) = combine(tape, &props, i);
                (all & structural) | (any & (CAPTURES | CONDITIONAL))
            }
            NodeKind::Alternate => {
                let (all, any) = combine(tape, &props, i);
                let mut bits = (any & (NULLABLE | SUCCEEDS | CAPTURES)) | (all & (EMPTY | ONE));
                if all & ONE != 0 {
                    bits |= FIXED;
                }
                if bits & CAPTURES != 0 {
                    bits |= CONDITIONAL;
                }
                if all & EMPTY_LAST != 0 && empties_trail(tape, &props, i) {
                    bits |= EMPTY_LAST;
                }
                bits
            }
            _ => 0,
        };
        let pure = bits & NULLABLE == 0 || bits & EMPTY != 0;
        if pure {
            bits |= EMPTY_LAST;
        }
        if bits & EMPTY != 0 {
            bits |= FIXED;
        }
        props[i as usize] = bits;
    }
    Props(props)
}

fn combine(tape: &Tape, props: &[u8], i: u32) -> (u8, u8) {
    let mut all = 0xff;
    let mut any = 0;
    for c in tape.children_rev(i) {
        let bits = props.get(c as usize).copied().unwrap_or(0);
        all &= bits;
        any |= bits;
    }
    (all, any)
}

/// Once a branch of the alternation `i` can match empty, is every later branch
/// always empty? Otherwise a consuming alternative sits behind an empty one.
fn empties_trail(tape: &Tape, props: &[u8], i: u32) -> bool {
    let mut consuming_after = false;
    for c in tape.children_rev(i) {
        let bits = props.get(c as usize).copied().unwrap_or(0);
        if bits & NULLABLE != 0 && consuming_after {
            return false;
        }
        consuming_after = consuming_after || bits & EMPTY == 0;
    }
    true
}

fn static_captures(tape: &Tape) -> Option<usize> {
    const UNKNOWN: u32 = u32::MAX;
    let nodes = tape.nodes();
    let mut counts = vec![0u32; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        let i = i as u32;
        let child = |counts: &[u32]| counts[(i - 1) as usize];
        counts[i as usize] = match node.kind {
            NodeKind::Capture => match child(&counts) {
                UNKNOWN => UNKNOWN,
                n => n.saturating_add(1),
            },
            NodeKind::NonCapturing => child(&counts),
            NodeKind::ZeroOrOne | NodeKind::ZeroOrMore | NodeKind::OneOrMore | NodeKind::Range => {
                let inner = child(&counts);
                let (min, max) = node.bounds();
                if inner != UNKNOWN && min == 0 && inner > 0 {
                    if max == Some(0) {
                        0
                    } else {
                        UNKNOWN
                    }
                } else {
                    inner
                }
            }
            NodeKind::Concat => {
                let mut total = 0u32;
                for c in tape.children_rev(i) {
                    let n = counts[c as usize];
                    total = if n == UNKNOWN {
                        UNKNOWN
                    } else {
                        total.saturating_add(n)
                    };
                    if total == UNKNOWN {
                        break;
                    }
                }
                total
            }
            NodeKind::Alternate => {
                let mut branches = tape.children_rev(i);
                let first = branches.next().map_or(0, |c| counts[c as usize]);
                let mut out = first;
                for c in branches {
                    if counts[c as usize] != first {
                        out = UNKNOWN;
                    }
                }
                out
            }
            _ => 0,
        };
    }
    match counts.last().copied().unwrap_or(0) {
        UNKNOWN => None,
        n => Some(n as usize),
    }
}

fn dead_captures(tape: &Tape) -> Vec<u32> {
    let mut dead = Vec::new();
    let nodes = tape.nodes();
    for (i, node) in nodes.iter().enumerate() {
        if !node.is_dead_repeat() {
            continue;
        }
        let start = tape.subtree_start(i as u32) as usize;
        for inner in nodes.get(start..i).unwrap_or(&[]) {
            if inner.kind == NodeKind::Capture {
                dead.push(inner.a);
            }
        }
    }
    dead
}

struct Ctx<'a> {
    pattern: &'a str,
    opts: &'a Options,
    tape: &'a Tape,
    props: &'a Props,
    needs_fold: bool,
    flag_unusable: bool,
}

impl Ctx<'_> {
    fn err<T>(&self, span: Span, code: ErrorCode) -> Result<T, Error> {
        Err(Error::new(self.pattern, span, code))
    }

    // `regex` does not case-fold custom line terminators, so a cased terminator forbids JS's global `i` flag.
    fn line_terminator_is_cased(&self) -> bool {
        self.opts.line_terminator.is_ascii_alphabetic()
    }

    fn note(&mut self, case_sensitive: bool, flags: NodeFlags) {
        if !case_sensitive {
            return;
        }
        if flags.case_insensitive() {
            self.needs_fold = true;
        }
        if !(flags.case_insensitive() && flags.unicode()) {
            self.flag_unusable = true;
        }
    }

    fn check(&mut self) -> Result<(), Error> {
        let mut stack = vec![self.tape.root()];
        while let Some(i) = stack.pop() {
            let node = *self.tape.get(i);
            match node.kind {
                NodeKind::Literal => {
                    // Under `(?-u)`, non-ASCII `\xHH` matches a raw invalid-UTF-8 byte,
                    // whereas `\x{FF}` and raw non-ASCII chars match UTF-8.
                    if !node.flags.unicode() && node.has(BYTE_ESCAPE) && !node.ch().is_ascii() {
                        return self.err(node.span, ErrorCode::MatchesInvalidUtf8);
                    }
                    self.note(is_cased_char(node.ch()), node.flags);
                }
                NodeKind::Dot => {
                    if !node.flags.unicode() {
                        return self.err(node.span, ErrorCode::MatchesInvalidUtf8);
                    }
                    if !node.flags.dot_matches_new_line() && !node.flags.crlf() {
                        if !self.opts.line_terminator.is_ascii() {
                            return self.err(node.span, ErrorCode::LineTerminatorNotAscii);
                        }
                        if self.line_terminator_is_cased() {
                            self.flag_unusable = true;
                        }
                    }
                }
                NodeKind::Assertion => self.check_assertion(&node)?,
                NodeKind::Class => {
                    self.check_class(i)?;
                    continue;
                }
                NodeKind::ZeroOrOne
                | NodeKind::ZeroOrMore
                | NodeKind::OneOrMore
                | NodeKind::Range
                    if !node.is_dead_repeat() =>
                {
                    self.check_repeat(i, &node)?;
                }
                _ => {}
            }
            for c in self.tape.children_rev(i) {
                stack.push(c);
            }
        }
        Ok(())
    }

    fn check_assertion(&mut self, node: &Node) -> Result<(), Error> {
        let kind = node.assertion();
        // ASCII `\w` is not closed under Unicode folding (`k` would gain U+212A), blocking `UniformFlag`.
        if kind.is_word() && !node.flags.unicode() {
            self.flag_unusable = true;
        }
        if kind.is_line() && node.flags.multi_line() && !node.flags.crlf() {
            if !self.opts.line_terminator.is_ascii() {
                return self.err(node.span, ErrorCode::LineTerminatorNotAscii);
            }
            if self.line_terminator_is_cased() {
                self.flag_unusable = true;
            }
        }
        Ok(())
    }

    // JS clears captures each iteration (fails on `CONDITIONAL`). This runs on the original
    // pattern, before any of `emit`'s rewrites. The nullable-repetition fill relies on it: it
    // maps one Rust group onto several JS ones and resolves them by "first participating wins",
    // which is upstream's overwrite rule only because every path through the body sets every
    // group in it.
    fn check_repeat(&self, i: u32, node: &Node) -> Result<(), Error> {
        let (_, max) = node.bounds();
        let body = self.tape.only_child(i);
        if max.map_or(true, |max| max > 1) && self.props.has(body, CONDITIONAL) {
            return self.err(node.span, ErrorCode::RepeatConditionalCapture);
        }
        Ok(())
    }

    fn check_class(&mut self, i: u32) -> Result<(), Error> {
        let cls = *self.tape.get(i);
        let flags = cls.flags;
        let start = self.tape.subtree_start(i);
        let mut negated = cls.has(NEGATED);
        let mut cased = false;

        for j in start..i {
            let item = self.tape.get(j);
            match item.kind {
                NodeKind::ClassLiteral => {
                    if !flags.unicode() && !item.ch().is_ascii() {
                        return self.err(cls.span, ErrorCode::UnicodeNotAllowed);
                    }
                    cased = cased || is_cased_char(item.ch());
                }
                NodeKind::ClassRange => {
                    if !flags.unicode() && (!item.ch().is_ascii() || !item.ch_b().is_ascii()) {
                        return self.err(cls.span, ErrorCode::UnicodeNotAllowed);
                    }
                    cased = cased || range_is_cased(item.ch(), item.ch_b());
                }
                NodeKind::Prop => {
                    if !flags.unicode() {
                        return self.err(item.span, ErrorCode::UnicodeNotAllowed);
                    }
                    negated = negated || item.has(NEGATED);
                    cased = true;
                }
                NodeKind::Perl => {
                    negated = negated || item.has(NEGATED);
                    cased = cased || (!flags.unicode() && item.perl() == PerlKind::Word);
                }
                NodeKind::Posix => {
                    negated = negated || item.has(NEGATED);
                    cased = cased || item.posix().has_letters();
                }
                NodeKind::Class => negated = negated || item.has(NEGATED),
                _ => {}
            }
        }

        if !flags.unicode() && negated {
            // Under `(?-u)`, upstream rejects negated classes immediately before outer
            // intersections can restrict them (so `(?-u)[[^a]&&[b]]` errors).
            return self.err(cls.span, ErrorCode::MatchesInvalidUtf8);
        }
        self.note(cased, flags);
        Ok(())
    }
}

pub fn is_cased_char(c: char) -> bool {
    c.is_ascii_alphabetic() || !c.is_ascii()
}

pub fn range_is_cased(lo: char, hi: char) -> bool {
    let overlaps = |a: char, b: char| lo <= b && a <= hi;
    overlaps('A', 'Z') || overlaps('a', 'z') || hi > '\x7F'
}
