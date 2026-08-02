//! Post-parse analysis: UTF-8 validity, the case-insensitivity strategy, and
//! the capture-group metadata the runtime needs.
//!
//! Nothing here touches JS. The one decision that shapes the emitted program is
//! `CaseMode` (DESIGN.md 5.4): whether the whole pattern can ride the JS `i`
//! flag, or whether each `(?i)` scope has to be expanded per character.

use alloc::string::String;
use alloc::vec::Vec;

use crate::syntax::ast::*;
use crate::syntax::error::Error;
use crate::syntax::parser::Parsed;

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

pub struct Analysis {
    pub case_mode: CaseMode,
    pub groups: GroupMap,
    /// `Regex::static_captures_len` minus the implicit whole-match group.
    pub static_explicit_captures_len: Option<usize>,
}

pub fn analyze(pattern: &str, parsed: &Parsed, opts: &Options) -> Result<Analysis, Error> {
    let mut ctx = Ctx {
        pattern,
        opts,
        needs_fold: false,
        flag_unusable: false,
        dead_depth: 0,
        dead: Vec::new(),
    };
    ctx.check(&parsed.ast)?;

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
    let mut names = parsed.capture_names.clone();
    for &i in &ctx.dead {
        names[i as usize] = None;
    }
    let live_len = (1..names.len())
        .rev()
        .find(|i| !ctx.dead.contains(&(*i as u32)))
        .map(|i| i + 1)
        .unwrap_or(1);
    names.truncate(live_len);

    Ok(Analysis {
        case_mode,
        groups: GroupMap {
            to_js: (0..live_len as u32).collect(),
            names,
        },
        static_explicit_captures_len: static_captures(&parsed.ast),
    })
}

struct Ctx<'a> {
    pattern: &'a str,
    opts: &'a Options,
    /// Some case-relevant node is under `(?i)`, so folding has to happen.
    needs_fold: bool,
    /// Some node would be *changed* by a global Unicode `i` flag in a way
    /// `regex` would not change it.
    flag_unusable: bool,
    /// Nesting depth inside `{0}` repetitions, whose contents upstream deletes.
    dead_depth: u32,
    /// Capture indices deleted along with a `{0}` repetition.
    dead: Vec<u32>,
}

impl<'a> Ctx<'a> {
    fn err<T>(&self, span: Span, msg: &str) -> Result<T, Error> {
        Err(Error::syntax(self.pattern, span, msg))
    }

    /// The `.`/`(?m)^` rewrites splice the line terminator into the emitted
    /// program literally. If it is a cased letter, a global `i` flag would fold
    /// it -- `regex` does not fold line terminators -- so the flag is off the
    /// table for patterns that mention one.
    fn line_terminator_is_cased(&self) -> bool {
        self.opts.line_terminator.is_ascii_alphabetic()
    }

    fn note(&mut self, case_sensitive: bool, flags: &Flags) {
        if !case_sensitive {
            return;
        }
        if flags.case_insensitive {
            self.needs_fold = true;
        }
        if !(flags.case_insensitive && flags.unicode) {
            self.flag_unusable = true;
        }
    }

    fn check(&mut self, ast: &Ast) -> Result<(), Error> {
        match *ast {
            Ast::Empty => {}
            Ast::Literal(ref lit) => {
                // A non-ASCII *character* is fine inside `(?-u)`: upstream
                // encodes it as its UTF-8 bytes, which can only ever match valid
                // UTF-8. A `\xHH` byte escape above 0x7F is not -- that really is
                // a lone byte.
                if !lit.flags.unicode && lit.byte_escape && !lit.ch.is_ascii() {
                    return self.err(lit.span, "pattern can match invalid UTF-8");
                }
                self.note(is_cased_char(lit.ch), &lit.flags);
            }
            Ast::Dot(ref dot) => {
                if !dot.flags.unicode {
                    return self.err(dot.span, "pattern can match invalid UTF-8");
                }
                if !dot.flags.dot_matches_new_line && !dot.flags.crlf {
                    if !self.opts.line_terminator.is_ascii() {
                        return self.err(dot.span, "invalid line terminator, must be ASCII");
                    }
                    if self.line_terminator_is_cased() {
                        self.flag_unusable = true;
                    }
                }
            }
            Ast::Assertion(ref a) => {
                let word = matches!(
                    a.kind,
                    AssertionKind::WordBoundary
                        | AssertionKind::NotWordBoundary
                        | AssertionKind::WordStart
                        | AssertionKind::WordEnd
                        | AssertionKind::WordStartHalf
                        | AssertionKind::WordEndHalf
                );
                // An ASCII word class is *not* closed under Unicode folding
                // (`k` would gain U+212A), so it blocks the uniform flag.
                if word && !a.flags.unicode {
                    self.flag_unusable = true;
                }
                let line = matches!(a.kind, AssertionKind::Caret | AssertionKind::Dollar)
                    && a.flags.multi_line
                    && !a.flags.crlf;
                if line {
                    if !self.opts.line_terminator.is_ascii() {
                        return self.err(a.span, "invalid line terminator, must be ASCII");
                    }
                    if self.line_terminator_is_cased() {
                        self.flag_unusable = true;
                    }
                }
            }
            Ast::Class(ref cls) => {
                self.check_set(&cls.set, &cls.flags, cls.span)?;
                if !cls.flags.unicode && has_negation(&cls.set) {
                    // A `Regex` may never match invalid UTF-8. In ASCII mode
                    // every class atom is ASCII-only, so complementing one always
                    // pulls in 0x80..=0xFF -- and upstream validates each class
                    // right after its own negation, before any surrounding
                    // intersection could bring it back into range. So `(?-u)\D`,
                    // `(?-u)[^a]`, `(?-u)[[:^alpha:]]` and even
                    // `(?-u)[[^a]&&[b]]` are all errors.
                    return self.err(cls.span, "pattern can match invalid UTF-8");
                }
                let cased = set_is_cased(&cls.set, &cls.flags);
                self.note(cased, &cls.flags);
            }
            Ast::Group(ref g) => {
                if let GroupKind::Capture { index, .. } = g.kind {
                    if self.dead_depth > 0 {
                        self.dead.push(index);
                    }
                }
                self.check(&g.ast)?
            }
            Ast::Repeat(ref r) => {
                let dead = matches!(r.kind, RepeatKind::Range { max: Some(0), .. });
                if dead {
                    self.dead_depth += 1;
                }
                if !dead {
                    self.check_repeat(r)?;
                }
                self.check(&r.ast)?;
                if dead {
                    self.dead_depth -= 1;
                }
            }
            Ast::Concat(ref xs) | Ast::Alternate(ref xs) => {
                for x in xs {
                    self.check(x)?;
                }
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
    fn check_repeat(&self, r: &Repeat) -> Result<(), Error> {
        let (rmin, rmax) = bounds(r.kind);
        // JavaScript clears the capture groups inside a quantified body before
        // *every* iteration; `regex` (like Perl) leaves them alone. The two only
        // disagree when a later iteration can succeed without re-setting a group
        // an earlier one set -- `(?:(a)|b)+` on "ab" keeps group 1 in Rust and
        // drops it in JS -- which is exactly "some path through the body does not
        // set this group". Bodies that set every group on every path, and
        // quantifiers that can only run once, are unaffected.
        if rmax.map_or(true, |max| max > 1) && has_conditional_capture(&r.ast) {
            return Err(Error::unsupported(
                self.pattern,
                r.span,
                "a repeated group containing a capture that some alternative \
                 leaves unset is not supported (JavaScript clears capture \
                 groups on every iteration)",
            ));
        }
        if !nullable(&r.ast) {
            return Ok(());
        }
        let (min, max) = (rmin, rmax);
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
            if !r.greedy || always_succeeds(&r.ast) {
                return Ok(());
            }
        }
        if always_empty(&r.ast) && !has_captures(&r.ast) {
            return Ok(());
        }
        Err(Error::unsupported(
            self.pattern,
            r.span,
            "a repetition whose body can match the empty string is not supported \
             (JavaScript abandons empty iterations instead of ending the loop)",
        ))
    }

    /// `(?-u)` promises the pattern only matches ASCII, because a `Regex` (as
    /// opposed to `bytes::Regex`) may never match invalid UTF-8. Upstream
    /// enforces that; so do we, with the same shape of error.
    fn check_set(&mut self, set: &ClassSet, flags: &Flags, span: Span) -> Result<(), Error> {
        self.check_kind(&set.kind, flags, span)
    }

    fn check_kind(&mut self, kind: &ClassSetKind, flags: &Flags, span: Span) -> Result<(), Error> {
        match *kind {
            ClassSetKind::Union(ref items) => {
                for item in items {
                    match *item {
                        ClassItem::Literal(c) => {
                            if !flags.unicode && !c.is_ascii() {
                                return self.err(span, "Unicode not allowed here");
                            }
                        }
                        ClassItem::Range(lo, hi) => {
                            if !flags.unicode && (!lo.is_ascii() || !hi.is_ascii()) {
                                return self.err(span, "Unicode not allowed here");
                            }
                        }
                        ClassItem::Prop(ref p) => {
                            if !flags.unicode {
                                return self.err(p.span, "Unicode not allowed here");
                            }
                        }
                        ClassItem::Perl { .. } | ClassItem::Posix { .. } => {}
                        ClassItem::Bracketed(ref nested) => {
                            self.check_set(nested, flags, span)?;
                        }
                    }
                }
            }
            ClassSetKind::BinOp {
                ref lhs, ref rhs, ..
            } => {
                self.check_kind(lhs, flags, span)?;
                self.check_kind(rhs, flags, span)?;
            }
        }
        Ok(())
    }
}

pub fn bounds(kind: RepeatKind) -> (u32, Option<u32>) {
    match kind {
        RepeatKind::ZeroOrOne => (0, Some(1)),
        RepeatKind::ZeroOrMore => (0, None),
        RepeatKind::OneOrMore => (1, None),
        RepeatKind::Range { min, max } => (min, max),
    }
}

/// Can this subexpression match the empty string?
pub fn nullable(ast: &Ast) -> bool {
    match *ast {
        Ast::Empty | Ast::Assertion(_) => true,
        Ast::Literal(_) | Ast::Dot(_) | Ast::Class(_) => false,
        Ast::Group(ref g) => nullable(&g.ast),
        Ast::Repeat(ref r) => bounds(r.kind).0 == 0 || nullable(&r.ast),
        Ast::Concat(ref xs) => xs.iter().all(nullable),
        Ast::Alternate(ref xs) => xs.iter().any(nullable),
    }
}

/// Does this subexpression match (possibly empty) at *every* position?
///
/// Not the same as `nullable`: `\z` matches the empty string, but only at the
/// end of the haystack.
pub fn always_succeeds(ast: &Ast) -> bool {
    match *ast {
        Ast::Empty => true,
        Ast::Assertion(_) | Ast::Literal(_) | Ast::Dot(_) | Ast::Class(_) => false,
        Ast::Group(ref g) => always_succeeds(&g.ast),
        Ast::Repeat(ref r) => bounds(r.kind).0 == 0 || always_succeeds(&r.ast),
        Ast::Concat(ref xs) => xs.iter().all(always_succeeds),
        Ast::Alternate(ref xs) => xs.iter().any(always_succeeds),
    }
}

/// Is *every* match of this subexpression empty?
pub fn always_empty(ast: &Ast) -> bool {
    match *ast {
        Ast::Empty | Ast::Assertion(_) => true,
        Ast::Literal(_) | Ast::Dot(_) | Ast::Class(_) => false,
        Ast::Group(ref g) => always_empty(&g.ast),
        // A `{0}` repetition is deleted outright, so its body's width is
        // irrelevant: `(?:a{0})*` is `(?:)*`, which is fine to quantify.
        Ast::Repeat(ref r) => bounds(r.kind).1 == Some(0) || always_empty(&r.ast),
        Ast::Concat(ref xs) => xs.iter().all(always_empty),
        Ast::Alternate(ref xs) => xs.iter().all(always_empty),
    }
}

pub fn has_captures(ast: &Ast) -> bool {
    match *ast {
        Ast::Empty | Ast::Assertion(_) | Ast::Literal(_) | Ast::Dot(_) | Ast::Class(_) => false,
        Ast::Group(ref g) => matches!(g.kind, GroupKind::Capture { .. }) || has_captures(&g.ast),
        // Captures inside a `{0}` are deleted with it, so they cannot be
        // observed and cannot diverge.
        Ast::Repeat(ref r) => bounds(r.kind).1 != Some(0) && has_captures(&r.ast),
        Ast::Concat(ref xs) | Ast::Alternate(ref xs) => xs.iter().any(has_captures),
    }
}

/// True if some capture group inside `ast` is left unset by at least one path
/// through it.
fn has_conditional_capture(ast: &Ast) -> bool {
    let mut all = Vec::new();
    collect_captures(ast, &mut all);
    if all.is_empty() {
        return false;
    }
    let certain = certain_captures(ast);
    all.iter().any(|g| !certain.contains(g))
}

fn collect_captures(ast: &Ast, out: &mut Vec<u32>) {
    match *ast {
        Ast::Empty | Ast::Assertion(_) | Ast::Literal(_) | Ast::Dot(_) | Ast::Class(_) => {}
        Ast::Group(ref g) => {
            if let GroupKind::Capture { index, .. } = g.kind {
                out.push(index);
            }
            collect_captures(&g.ast, out);
        }
        // Deleted along with the `{0}`, so not a capture any alternative could
        // leave conditionally unset.
        Ast::Repeat(ref r) => {
            if bounds(r.kind).1 != Some(0) {
                collect_captures(&r.ast, out)
            }
        }
        Ast::Concat(ref xs) | Ast::Alternate(ref xs) => {
            for x in xs {
                collect_captures(x, out);
            }
        }
    }
}

/// The groups every successful match of `ast` necessarily sets.
fn certain_captures(ast: &Ast) -> Vec<u32> {
    match *ast {
        Ast::Empty | Ast::Assertion(_) | Ast::Literal(_) | Ast::Dot(_) | Ast::Class(_) => {
            Vec::new()
        }
        Ast::Group(ref g) => {
            let mut out = certain_captures(&g.ast);
            if let GroupKind::Capture { index, .. } = g.kind {
                out.push(index);
            }
            out
        }
        Ast::Repeat(ref r) => {
            if bounds(r.kind).0 >= 1 {
                certain_captures(&r.ast)
            } else {
                Vec::new()
            }
        }
        Ast::Concat(ref xs) => {
            let mut out = Vec::new();
            for x in xs {
                out.extend(certain_captures(x));
            }
            out
        }
        Ast::Alternate(ref xs) => {
            let mut it = xs.iter();
            let mut out = match it.next() {
                None => return Vec::new(),
                Some(first) => certain_captures(first),
            };
            for x in it {
                let other = certain_captures(x);
                out.retain(|g| other.contains(g));
            }
            out
        }
    }
}

/// True if any part of this class is complemented -- the class itself, a
/// nested bracket, `\D`/`\S`/`\W`, or `[:^alpha:]`.
fn has_negation(set: &ClassSet) -> bool {
    set.negated || kind_has_negation(&set.kind)
}

fn kind_has_negation(kind: &ClassSetKind) -> bool {
    match *kind {
        ClassSetKind::Union(ref items) => items.iter().any(item_has_negation),
        ClassSetKind::BinOp {
            ref lhs, ref rhs, ..
        } => kind_has_negation(lhs) || kind_has_negation(rhs),
    }
}

fn item_has_negation(item: &ClassItem) -> bool {
    match *item {
        ClassItem::Literal(_) | ClassItem::Range(..) => false,
        ClassItem::Perl { negated, .. } | ClassItem::Posix { negated, .. } => negated,
        ClassItem::Prop(ref p) => p.negated,
        ClassItem::Bracketed(ref set) => has_negation(set),
    }
}

/// Conservatively: could Unicode simple case folding change what this character
/// matches? ASCII letters certainly can; for non-ASCII we assume yes rather
/// than ship a fold table to find out.
pub fn is_cased_char(c: char) -> bool {
    c.is_ascii_alphabetic() || !c.is_ascii()
}

pub fn set_is_cased(set: &ClassSet, flags: &Flags) -> bool {
    kind_is_cased(&set.kind, flags)
}

fn kind_is_cased(kind: &ClassSetKind, flags: &Flags) -> bool {
    match *kind {
        ClassSetKind::Union(ref items) => items.iter().any(|i| item_is_cased(i, flags)),
        ClassSetKind::BinOp {
            ref lhs, ref rhs, ..
        } => kind_is_cased(lhs, flags) || kind_is_cased(rhs, flags),
    }
}

fn item_is_cased(item: &ClassItem, flags: &Flags) -> bool {
    match *item {
        ClassItem::Literal(c) => is_cased_char(c),
        ClassItem::Range(lo, hi) => range_is_cased(lo, hi),
        // In Unicode mode `\w`/`\d`/`\s` expand to properties that are closed
        // under simple folding; in ASCII mode `\w` expands to a literal
        // `[0-9A-Za-z_]`, which is not.
        ClassItem::Perl { kind, .. } => !flags.unicode && kind == PerlKind::Word,
        ClassItem::Posix { kind, .. } => posix_has_letters(kind),
        ClassItem::Prop(_) => true,
        ClassItem::Bracketed(ref set) => set_is_cased(set, flags),
    }
}

pub fn range_is_cased(lo: char, hi: char) -> bool {
    let overlaps = |a: char, b: char| lo <= b && a <= hi;
    overlaps('A', 'Z') || overlaps('a', 'z') || hi > '\x7F'
}

fn posix_has_letters(kind: PosixKind) -> bool {
    matches!(
        kind,
        PosixKind::Alnum
            | PosixKind::Alpha
            | PosixKind::Ascii
            | PosixKind::Graph
            | PosixKind::Lower
            | PosixKind::Print
            | PosixKind::Upper
            | PosixKind::Word
            | PosixKind::Xdigit
    )
}

/// Port of `regex-syntax`'s `Properties::static_explicit_captures_len`, which is
/// what `Regex::static_captures_len` reports (plus one for the whole match).
fn static_captures(ast: &Ast) -> Option<usize> {
    match *ast {
        Ast::Empty | Ast::Literal(_) | Ast::Dot(_) | Ast::Class(_) | Ast::Assertion(_) => Some(0),
        Ast::Group(ref g) => {
            let inner = static_captures(&g.ast)?;
            match g.kind {
                GroupKind::Capture { .. } => Some(inner.saturating_add(1)),
                GroupKind::NonCapturing => Some(inner),
            }
        }
        Ast::Concat(ref xs) => {
            let mut total = 0usize;
            for x in xs {
                total = total.saturating_add(static_captures(x)?);
            }
            Some(total)
        }
        Ast::Alternate(ref xs) => {
            let first = static_captures(xs.first()?)?;
            for x in &xs[1..] {
                if static_captures(x) != Some(first) {
                    return None;
                }
            }
            Some(first)
        }
        Ast::Repeat(ref r) => {
            let inner = static_captures(&r.ast)?;
            let (min, max) = match r.kind {
                RepeatKind::ZeroOrOne => (0, Some(1)),
                RepeatKind::ZeroOrMore => (0, None),
                RepeatKind::OneOrMore => (1, None),
                RepeatKind::Range { min, max } => (min, max),
            };
            if min == 0 && inner > 0 {
                // Repeating zero times means zero groups; anything else and the
                // count depends on the haystack.
                if max == Some(0) {
                    Some(0)
                } else {
                    None
                }
            } else {
                Some(inner)
            }
        }
    }
}
