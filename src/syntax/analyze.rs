//! Post-parse analysis: UTF-8 validity, the case-insensitivity strategy, and
//! the capture-group metadata the runtime needs.
//!
//! Nothing here touches JS. The one decision that shapes the emitted program is
//! `CaseMode` (DESIGN.md 5.4): whether the whole pattern can ride the JS `i`
//! flag, or whether each `(?i)` scope has to be expanded per character.
//!
//! # Three passes over a slice, no recursion
//!
//! The tape's post-order is exactly a bottom-up fold order, so the structural
//! facts every later check wants -- can this match the empty string, does it
//! always succeed, does it capture -- are computed by one forward `for` loop
//! into [`Props`], a byte per node. The checks themselves are a second,
//! pre-order pass (an explicit stack, so error *order* is unchanged from the
//! recursive version this replaces), and the captures a `{0}` deletes are a
//! third: a `{0}`'s body is a contiguous slice, so finding them is a scan
//! rather than a walk.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::syntax::error::{Error, ErrorCode};
use crate::syntax::options::Options;
use crate::syntax::parser::Parsed;
use crate::syntax::tape::*;

/// How case-insensitivity is realised for this pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseMode {
    /// Nothing case-relevant is under `(?i)`; emit plainly, no `i` flag.
    None,
    /// Every case-relevant node is `(?i)` *and* in Unicode mode, so JS's `i`
    /// flag (which folds with Unicode simple folding under `v`) is exact.
    UniformFlag,
    /// Mixed scopes, or ASCII-only folding: expand each `(?i)` node into an
    /// explicit class instead of setting a global flag.
    PerNode,
}

/// Rust capture index -> JS capture index, plus the name table.
///
/// The mapping is the identity today -- both languages number by opening
/// parenthesis and every group we synthesize is non-capturing -- but the
/// runtime goes through it rather than assuming, so adding a construct that
/// needs a shadow group later cannot silently corrupt offsets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMap {
    pub to_js: Vec<u32>,
    pub names: Vec<Option<String>>,
}

impl GroupMap {
    pub fn len(&self) -> usize {
        self.to_js.len()
    }

    pub fn is_empty(&self) -> bool {
        self.to_js.is_empty()
    }

    pub fn index_of_name(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n.as_deref() == Some(name))
    }
}

/// Can this subexpression match the empty string?
pub const NULLABLE: u8 = 1 << 0;
/// Does it match (possibly empty) at *every* position? Not the same as
/// `NULLABLE`: `\z` matches the empty string, but only at the end of the
/// haystack.
pub const SUCCEEDS: u8 = 1 << 1;
/// Is *every* match of it empty?
pub const EMPTY: u8 = 1 << 2;
/// Does it contain a capture group that can be observed? Captures inside a
/// `{0}` are deleted with it, so they do not count.
pub const CAPTURES: u8 = 1 << 3;
/// Is some capture inside it left unset by at least one path through it?
pub const CONDITIONAL: u8 = 1 << 4;

/// One byte of structural facts per tape node.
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
    pub groups: GroupMap,
    /// `Regex::static_captures_len` minus the implicit whole-match group.
    pub static_explicit_captures_len: Option<usize>,
    /// Needed again at emit, for the one rewrite that depends on structure:
    /// a greedy `E?` whose body can never fail is emitted as bare `E`.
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

    // A `{0}` repetition is deleted outright by upstream's HIR constructors,
    // taking its capture groups (and their names) with it -- but *not* the
    // indices of later groups. `(a){0}(b)` therefore has three slots, of which
    // the middle one is permanently unset and unnamed, while a trailing dead
    // group shrinks `captures_len` instead. Reproduce both.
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
        groups: GroupMap {
            to_js: (0..live_len as u32).collect(),
            names,
        },
        static_explicit_captures_len,
        props,
    })
}

// ------------------------------------------------------------ bottom-up fold

/// Computes [`Props`] for every node in one forward pass.
///
/// Post-order guarantees a node's children are already done when it is reached,
/// so this is the whole of what used to be five mutually recursive predicates
/// plus a pair of capture-set builders.
fn fold(tape: &Tape) -> Props {
    let nodes = tape.nodes();
    let mut props = vec![0u8; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        let i = i as u32;
        let structural = NULLABLE | SUCCEEDS | EMPTY;
        let bits = match node.kind {
            NodeKind::Empty => NULLABLE | SUCCEEDS | EMPTY,
            NodeKind::Assertion => NULLABLE | EMPTY,
            NodeKind::Literal | NodeKind::Dot | NodeKind::Class => 0,
            // A capture is set by every successful match of its body, so it
            // adds a capture without making one conditional.
            NodeKind::Capture => props[(i - 1) as usize] | CAPTURES,
            NodeKind::NonCapturing => props[(i - 1) as usize],
            NodeKind::ZeroOrOne | NodeKind::ZeroOrMore | NodeKind::OneOrMore | NodeKind::Range => {
                let (min, max) = node.bounds();
                let dead = max == Some(0);
                let body = props[(i - 1) as usize];
                let mut bits = 0;
                if min == 0 || body & NULLABLE != 0 {
                    bits |= NULLABLE;
                }
                if min == 0 || body & SUCCEEDS != 0 {
                    bits |= SUCCEEDS;
                }
                // A `{0}` is deleted outright, so its body's width is
                // irrelevant: `(?:a{0})*` is `(?:)*`, which is fine to quantify.
                if dead || body & EMPTY != 0 {
                    bits |= EMPTY;
                }
                if !dead && body & CAPTURES != 0 {
                    bits |= CAPTURES;
                    // Below one guaranteed iteration nothing is certain, so
                    // every capture in the body becomes conditional.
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
                let mut bits = (any & (NULLABLE | SUCCEEDS | CAPTURES)) | (all & EMPTY);
                // Capture indices are unique, so a group in one branch is
                // missing from every other branch's certain set, and an
                // alternation always has at least two branches: any capture
                // under one is a capture some path leaves unset.
                if bits & CAPTURES != 0 {
                    bits |= CONDITIONAL;
                }
                bits
            }
            // Everything inside a character class; nothing asks these.
            _ => 0,
        };
        props[i as usize] = bits;
    }
    Props(props)
}

/// The intersection and the union of `i`'s children's bits.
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

/// Port of `regex-syntax`'s `Properties::static_explicit_captures_len`, which is
/// what `Regex::static_captures_len` reports (plus one for the whole match).
///
/// `None` -- "the count depends on the haystack" -- is `u32::MAX` on the way
/// through, which no real count can reach.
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
                    // Repeating zero times means zero groups; anything else and
                    // the count depends on the haystack.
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

/// The capture indices a `{0}` deletes along with its body.
///
/// A `{0}`'s body is the slice that ends just before it, so this is a scan
/// rather than a walk. Nested `{0}`s report the same index twice, which is
/// harmless: the result is only ever membership-tested.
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

// ------------------------------------------------------------------- checking

struct Ctx<'a> {
    pattern: &'a str,
    opts: &'a Options,
    tape: &'a Tape,
    props: &'a Props,
    /// Some case-relevant node is under `(?i)`, so folding has to happen.
    needs_fold: bool,
    /// Some node would be *changed* by a global Unicode `i` flag in a way
    /// `regex` would not change it.
    flag_unusable: bool,
}

impl Ctx<'_> {
    fn err<T>(&self, span: Span, code: ErrorCode) -> Result<T, Error> {
        Err(Error::new(self.pattern, span, code))
    }

    /// The `.`/`(?m)^` rewrites splice the line terminator into the emitted
    /// program literally. If it is a cased letter, a global `i` flag would fold
    /// it -- `regex` does not fold line terminators -- so the flag is off the
    /// table for patterns that mention one.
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

    /// A pre-order walk, so an error names the outermost offending construct
    /// exactly as the recursive version did.
    fn check(&mut self) -> Result<(), Error> {
        let mut stack = vec![self.tape.root()];
        while let Some(i) = stack.pop() {
            let node = *self.tape.get(i);
            match node.kind {
                NodeKind::Literal => {
                    // A non-ASCII *character* is fine inside `(?-u)`: upstream
                    // encodes it as its UTF-8 bytes, which can only ever match
                    // valid UTF-8. A `\xHH` byte escape above 0x7F is not --
                    // that really is a lone byte.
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
                    // The class's contents were just checked as a slice; the
                    // walk has no business inside it.
                    continue;
                }
                // A dead `{0}` falls through to the catch-all: its body is
                // deleted upstream, so there is nothing to check -- but the
                // walk still descends into it below, exactly as before.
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
        // An ASCII word class is *not* closed under Unicode folding (`k` would
        // gain U+212A), so it blocks the uniform flag.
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

    /// Rust and JavaScript disagree about quantifiers whose body can match the
    /// empty string, and the disagreement is not expressible as a rewrite.
    ///
    /// `regex` (like Perl) lets an empty iteration happen and ends the loop
    /// there, keeping whatever that iteration captured. JavaScript treats an
    /// empty iteration as a *failure* and backtracks into the body's other
    /// alternatives -- so `(?:|a)*` matches `""` in Rust and `"a"` in JS, and
    /// `(a?)*` on `""` leaves group 1 set in Rust and unset in JS.
    ///
    /// Three shapes are still safe, and everything else is rejected loudly
    /// rather than silently mismatching:
    ///
    /// * at most one iteration (`?`, `{0,1}`, `{1}`) -- a greedy `E?` with
    ///   nullable `E` is emitted as bare `E`, which is exactly equivalent
    ///   because `E` always succeeds, and a lazy `E??` already tries zero
    ///   iterations first;
    /// * `{0}`, whose body upstream deletes outright;
    /// * a body that is *always* zero-width and captures nothing (`(?:\b)*`),
    ///   where an abandoned iteration is indistinguishable from a kept one.
    fn check_repeat(&self, i: u32, node: &Node) -> Result<(), Error> {
        let (min, max) = node.bounds();
        let body = self.props.get(self.tape.only_child(i));
        // JavaScript clears the capture groups inside a quantified body before
        // *every* iteration; `regex` (like Perl) leaves them alone. The two only
        // disagree when a later iteration can succeed without re-setting a group
        // an earlier one set -- `(?:(a)|b)+` on "ab" keeps group 1 in Rust and
        // drops it in JS -- which is exactly "some path through the body does not
        // set this group". Bodies that set every group on every path, and
        // quantifiers that can only run once, are unaffected.
        if max.map_or(true, |max| max > 1) && body & CONDITIONAL != 0 {
            return self.err(node.span, ErrorCode::RepeatConditionalCapture);
        }
        if body & NULLABLE == 0 {
            return Ok(());
        }
        // An exact count expands to a concatenation on both sides: every
        // iteration is mandatory, so JavaScript never reaches its empty-check.
        if max == Some(min) {
            return Ok(());
        }
        if min == 0 && max == Some(1) {
            // Lazy `E??` tries zero iterations first, so an abandoned empty
            // iteration is indistinguishable from the branch already taken.
            // Greedy `E?` is rewritten to bare `E`, which is only equivalent
            // when `E` cannot fail -- `\z?` must keep its `?`.
            if !node.has(GREEDY) || body & SUCCEEDS != 0 {
                return Ok(());
            }
        }
        if body & EMPTY != 0 && body & CAPTURES == 0 {
            return Ok(());
        }
        self.err(node.span, ErrorCode::RepeatNullableBody)
    }

    /// Everything a bracketed class needs, over its subtree as a slice.
    ///
    /// The three questions -- is any atom outside ASCII under `(?-u)`, is any
    /// part of it complemented, is any part of it cased -- are all per-atom, and
    /// nesting changes none of them, so the tree structure is irrelevant here.
    /// Slice order is item order, which is what keeps the errors in the order
    /// the recursive version reported them.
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
                // In Unicode mode `\w`/`\d`/`\s` expand to properties that are
                // closed under simple folding; in ASCII mode `\w` expands to a
                // literal `[0-9A-Za-z_]`, which is not.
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
            // A `Regex` may never match invalid UTF-8. In ASCII mode every
            // class atom is ASCII-only, so complementing one always pulls in
            // 0x80..=0xFF -- and upstream validates each class right after its
            // own negation, before any surrounding intersection could bring it
            // back into range. So `(?-u)\D`, `(?-u)[^a]`, `(?-u)[[:^alpha:]]`
            // and even `(?-u)[[^a]&&[b]]` are all errors.
            return self.err(cls.span, ErrorCode::MatchesInvalidUtf8);
        }
        self.note(cased, flags);
        Ok(())
    }
}

/// Conservatively: could Unicode simple case folding change what this character
/// matches? ASCII letters certainly can; for non-ASCII we assume yes rather
/// than ship a fold table to find out.
pub fn is_cased_char(c: char) -> bool {
    c.is_ascii_alphabetic() || !c.is_ascii()
}

pub fn range_is_cased(lo: char, hi: char) -> bool {
    let overlaps = |a: char, b: char| lo <= b && a <= hi;
    overlaps('A', 'Z') || overlaps('a', 'z') || hi > '\x7F'
}
