//! `Ast` -> `JsProgram`.
//!
//! Every construct whose Rust and JavaScript meanings differ is rewritten
//! structurally rather than mapped onto the nearest JS flag: `.` becomes an
//! explicit class, `(?m)^` becomes a lookbehind alternation, `\d`/`\s`/`\w`
//! become the Unicode properties `regex` defines them as, and `\b` becomes a
//! pair of lookarounds over the Unicode word class. The result is that the only
//! JS flags we ever set are `v`, `d`, `g` and (conditionally) `i`
//! (DESIGN.md 5.1).

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::syntax::analyze::{is_cased_char, range_is_cased, Analysis, CaseMode, GroupMap};
use crate::syntax::ast::*;
use crate::syntax::error::Error;
use crate::syntax::unicode::{self, ResolveError, Resolved};

/// A compiled JS program: everything needed to build a `RegExp` and interpret
/// its results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsProgram {
    pub source: String,
    pub flags: String,
    pub groups: GroupMap,
    /// `Regex::static_captures_len` minus the implicit whole-match group.
    pub static_explicit_captures_len: Option<usize>,
}

/// `regex`'s definition of `\w`, spelled for a `v`-mode engine.
const WORD: &str = concat!(
    "\\p{Alphabetic}",
    "\\p{General_Category=Mark}",
    "\\p{General_Category=Decimal_Number}",
    "\\p{General_Category=Connector_Punctuation}",
    "\\p{Join_Control}",
);
const WORD_ASCII: &str = "0-9A-Za-z_";

const DIGIT: &str = "\\p{General_Category=Decimal_Number}";
const NOT_DIGIT: &str = "\\P{General_Category=Decimal_Number}";
const DIGIT_ASCII: &str = "0-9";
const SPACE: &str = "\\p{White_Space}";
const NOT_SPACE: &str = "\\P{White_Space}";
const SPACE_ASCII: &str = "\\u{9}-\\u{D}\\u{20}";
const UNASSIGNED: &str = "\\p{General_Category=Unassigned}";
const EVERY_CHAR: &str = "\\u{0}-\\u{10FFFF}";

pub fn emit(
    pattern: &str,
    ast: &Ast,
    opts: &Options,
    analysis: &Analysis,
) -> Result<JsProgram, Error> {
    let mut e = Emitter {
        pattern,
        opts,
        case_mode: analysis.case_mode,
        out: String::new(),
    };
    e.ast(ast, Prec::Top)?;
    let mut flags = String::from("dgv");
    if analysis.case_mode == CaseMode::UniformFlag {
        flags.push('i');
    }
    Ok(JsProgram {
        source: e.out,
        flags,
        groups: analysis.groups.clone(),
        static_explicit_captures_len: analysis.static_explicit_captures_len,
    })
}

/// Where a subexpression sits, which decides whether it needs `(?:...)`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Prec {
    Top,
    /// Directly under a quantifier: must be a single atom.
    Atom,
    /// Inside a concatenation: alternations must be grouped.
    Concat,
}

struct Emitter<'a> {
    pattern: &'a str,
    opts: &'a Options,
    case_mode: CaseMode,
    out: String,
}

impl<'a> Emitter<'a> {
    fn unsupported<T>(&self, span: Span, msg: impl Into<String>) -> Result<T, Error> {
        Err(Error::unsupported(self.pattern, span, msg))
    }

    fn err<T>(&self, span: Span, msg: impl Into<String>) -> Result<T, Error> {
        Err(Error::syntax(self.pattern, span, msg))
    }

    /// True when this node has to be folded by hand rather than by the flag.
    fn folds_here(&self, flags: &Flags) -> bool {
        self.case_mode == CaseMode::PerNode && flags.case_insensitive
    }

    fn ast(&mut self, ast: &Ast, prec: Prec) -> Result<(), Error> {
        match *ast {
            Ast::Empty => {
                if prec == Prec::Atom {
                    self.out.push_str("(?:)");
                }
            }
            Ast::Literal(ref lit) => self.literal(lit)?,
            Ast::Dot(ref dot) => self.dot(dot)?,
            Ast::Class(ref cls) => {
                let s = self.class_node(cls)?;
                self.out.push_str(&s);
            }
            Ast::Assertion(ref a) => {
                // `^*` is legal in Rust and "Nothing to repeat" in JS, so an
                // assertion under a quantifier always gets a group to hang off.
                let s = self.assertion(a)?;
                if prec == Prec::Atom {
                    self.out.push_str("(?:");
                    self.out.push_str(&s);
                    self.out.push(')');
                } else {
                    self.out.push_str(&s);
                }
            }
            Ast::Group(ref g) => {
                match g.kind {
                    // Named groups are emitted unnamed on purpose: JS identifier
                    // rules are narrower than Rust's, and the name -> index map
                    // lives Rust-side anyway (DESIGN.md 7.3).
                    GroupKind::Capture { .. } => self.out.push('('),
                    GroupKind::NonCapturing => self.out.push_str("(?:"),
                }
                self.ast(&g.ast, Prec::Top)?;
                self.out.push(')');
            }
            Ast::Repeat(ref r) => {
                // A greedy `E?` whose body can never fail is just `E`: the
                // zero-iteration branch is only ever reached after `E`'s own
                // empty path has already failed the continuation at the same
                // position, so it can never succeed where `E` did not. Emitting
                // it as `E` keeps JavaScript from discarding the iteration's
                // captures (DESIGN.md 5.3, and `analyze::check_repeat`).
                let (min, max) = crate::syntax::analyze::bounds(r.kind);
                if min == 0
                    && max == Some(1)
                    && r.greedy
                    && crate::syntax::analyze::always_succeeds(&r.ast)
                {
                    return self.ast(&r.ast, prec);
                }
                // `x{0}{0}` is legal in Rust and "Nothing to repeat" in JS.
                let grouped = prec == Prec::Atom;
                if grouped {
                    self.out.push_str("(?:");
                }
                self.ast(&r.ast, Prec::Atom)?;
                match r.kind {
                    RepeatKind::ZeroOrOne => self.out.push('?'),
                    RepeatKind::ZeroOrMore => self.out.push('*'),
                    RepeatKind::OneOrMore => self.out.push('+'),
                    RepeatKind::Range { min, max } => match max {
                        Some(max) if max == min => {
                            self.out.push_str(&alloc::format!("{{{}}}", min))
                        }
                        Some(max) => self.out.push_str(&alloc::format!("{{{},{}}}", min, max)),
                        None => self.out.push_str(&alloc::format!("{{{},}}", min)),
                    },
                }
                if !r.greedy {
                    self.out.push('?');
                }
                if grouped {
                    self.out.push(')');
                }
            }
            Ast::Concat(ref xs) => {
                let grouped = prec == Prec::Atom;
                if grouped {
                    self.out.push_str("(?:");
                }
                for x in xs {
                    self.ast(x, Prec::Concat)?;
                }
                if grouped {
                    self.out.push(')');
                }
            }
            Ast::Alternate(ref xs) => {
                let grouped = prec != Prec::Top;
                if grouped {
                    self.out.push_str("(?:");
                }
                for (i, x) in xs.iter().enumerate() {
                    if i > 0 {
                        self.out.push('|');
                    }
                    self.ast(x, Prec::Concat)?;
                }
                if grouped {
                    self.out.push(')');
                }
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------- literals

    fn literal(&mut self, lit: &Literal) -> Result<(), Error> {
        if self.folds_here(&lit.flags) && is_cased_char(lit.ch) {
            let mut chars = Vec::new();
            fold_char(lit.ch, lit.flags.unicode, &mut chars).map_err(|_| {
                Error::unsupported(
                    self.pattern,
                    lit.span,
                    "scoped case-insensitivity over non-ASCII text is not supported",
                )
            })?;
            if chars.len() == 1 {
                push_char(&mut self.out, chars[0], false);
            } else {
                self.out.push('[');
                for c in chars {
                    push_char(&mut self.out, c, true);
                }
                self.out.push(']');
            }
            return Ok(());
        }
        push_char(&mut self.out, lit.ch, false);
        Ok(())
    }

    fn dot(&mut self, dot: &Dot) -> Result<(), Error> {
        if dot.flags.dot_matches_new_line {
            self.out.push('[');
            self.out.push_str(EVERY_CHAR);
            self.out.push(']');
        } else if dot.flags.crlf {
            self.out.push_str("[^\\u{A}\\u{D}]");
        } else {
            if !self.opts.line_terminator.is_ascii() {
                return self.err(dot.span, "invalid line terminator, must be ASCII");
            }
            self.out.push_str("[^");
            push_char(&mut self.out, self.opts.line_terminator as char, true);
            self.out.push(']');
        }
        Ok(())
    }

    // ------------------------------------------------------------ assertions

    fn assertion(&mut self, a: &Assertion) -> Result<String, Error> {
        let word = if a.flags.unicode {
            alloc::format!("[{}]", WORD)
        } else {
            alloc::format!("[{}]", WORD_ASCII)
        };
        // Everything below is wrapped so that `\b*` -- legal in Rust, and a
        // syntax error in JS if a lookaround is quantified directly -- still
        // emits something quantifiable.
        let s = match a.kind {
            AssertionKind::StartText => "^".to_string(),
            AssertionKind::EndText => "$".to_string(),
            AssertionKind::Caret => {
                if !a.flags.multi_line {
                    "^".to_string()
                } else if a.flags.crlf {
                    // A line starts after \n, or after a \r that is not part of
                    // a \r\n pair.
                    "(?:^|(?<=\\u{A})|(?<=\\u{D})(?!\\u{A}))".to_string()
                } else {
                    let t = self.line_terminator(a.span)?;
                    alloc::format!("(?:^|(?<={}))", t)
                }
            }
            AssertionKind::Dollar => {
                if !a.flags.multi_line {
                    "$".to_string()
                } else if a.flags.crlf {
                    "(?:$|(?=\\u{D})|(?<!\\u{D})(?=\\u{A}))".to_string()
                } else {
                    let t = self.line_terminator(a.span)?;
                    alloc::format!("(?:$|(?={}))", t)
                }
            }
            AssertionKind::WordBoundary => {
                alloc::format!("(?:(?<={w})(?!{w})|(?<!{w})(?={w}))", w = word)
            }
            AssertionKind::NotWordBoundary => {
                alloc::format!("(?:(?<={w})(?={w})|(?<!{w})(?!{w}))", w = word)
            }
            AssertionKind::WordStart => alloc::format!("(?:(?<!{})(?={}))", word, word),
            AssertionKind::WordEnd => alloc::format!("(?:(?<={})(?!{}))", word, word),
            AssertionKind::WordStartHalf => alloc::format!("(?:(?<!{}))", word),
            AssertionKind::WordEndHalf => alloc::format!("(?:(?!{}))", word),
        };
        Ok(s)
    }

    fn line_terminator(&self, span: Span) -> Result<String, Error> {
        if !self.opts.line_terminator.is_ascii() {
            return self.err(span, "invalid line terminator, must be ASCII");
        }
        let mut s = String::new();
        push_char(&mut s, self.opts.line_terminator as char, false);
        Ok(s)
    }

    // --------------------------------------------------------------- classes

    fn class_node(&mut self, cls: &ClassNode) -> Result<String, Error> {
        let fold = self.folds_here(&cls.flags);
        // A single non-negated `\p{...}`-style item needs no brackets, which
        // keeps the common `\d` / `\w` cases readable in golden tests.
        if !cls.set.negated && !fold {
            if let ClassSetKind::Union(ref items) = cls.set.kind {
                if let [item] = &items[..] {
                    if let Some(atom) = self.atomic_item(item, &cls.flags)? {
                        return Ok(atom);
                    }
                }
            }
        }
        self.class_set(&cls.set, &cls.flags, fold)
    }

    /// The bracket-free spelling of an item, when it has one.
    fn atomic_item(&self, item: &ClassItem, flags: &Flags) -> Result<Option<String>, Error> {
        Ok(match *item {
            ClassItem::Perl { kind, negated } if flags.unicode => Some(match (kind, negated) {
                (PerlKind::Digit, false) => DIGIT.to_string(),
                (PerlKind::Digit, true) => NOT_DIGIT.to_string(),
                (PerlKind::Space, false) => SPACE.to_string(),
                (PerlKind::Space, true) => NOT_SPACE.to_string(),
                (PerlKind::Word, false) => alloc::format!("[{}]", WORD),
                (PerlKind::Word, true) => alloc::format!("[^{}]", WORD),
            }),
            ClassItem::Prop(ref p) => match self.resolve_prop(p)? {
                Resolved::Prop(body) => Some(alloc::format!(
                    "\\{}{{{}}}",
                    if p.negated { 'P' } else { 'p' },
                    body
                )),
                _ => None,
            },
            _ => None,
        })
    }

    fn class_set(&mut self, set: &ClassSet, flags: &Flags, fold: bool) -> Result<String, Error> {
        let body = self.class_kind_body(&set.kind, flags, fold)?;
        Ok(if set.negated {
            alloc::format!("[^{}]", body)
        } else {
            alloc::format!("[{}]", body)
        })
    }

    /// The *contents* of a bracketed class (no surrounding brackets).
    fn class_kind_body(
        &mut self,
        kind: &ClassSetKind,
        flags: &Flags,
        fold: bool,
    ) -> Result<String, Error> {
        match *kind {
            ClassSetKind::Union(ref items) => {
                let mut out = String::new();
                for item in items {
                    out.push_str(&self.class_item(item, flags, fold)?);
                }
                Ok(out)
            }
            ClassSetKind::BinOp {
                op,
                ref lhs,
                ref rhs,
            } => {
                let l = self.class_operand(lhs, flags, fold)?;
                let r = self.class_operand(rhs, flags, fold)?;
                Ok(match op {
                    SetOp::Intersection => alloc::format!("{}&&{}", l, r),
                    SetOp::Difference => alloc::format!("{}--{}", l, r),
                    // `v` mode has no `~~`; (A--B) | (B--A) is the same set.
                    SetOp::SymmetricDifference => {
                        alloc::format!("[{}--{}][{}--{}]", l, r, r, l)
                    }
                })
            }
        }
    }

    /// An operand of a `v`-mode set operator, always bracketed so that a union
    /// of several items cannot bind wrongly.
    fn class_operand(
        &mut self,
        kind: &ClassSetKind,
        flags: &Flags,
        fold: bool,
    ) -> Result<String, Error> {
        let body = self.class_kind_body(kind, flags, fold)?;
        Ok(alloc::format!("[{}]", body))
    }

    fn class_item(&mut self, item: &ClassItem, flags: &Flags, fold: bool) -> Result<String, Error> {
        Ok(match *item {
            ClassItem::Literal(c) => {
                if fold && is_cased_char(c) {
                    let mut chars = Vec::new();
                    fold_char(c, flags.unicode, &mut chars).map_err(|_| self.fold_error(c))?;
                    let mut s = String::new();
                    for c in chars {
                        push_char(&mut s, c, true);
                    }
                    s
                } else {
                    let mut s = String::new();
                    push_char(&mut s, c, true);
                    s
                }
            }
            ClassItem::Range(lo, hi) => {
                let mut s = String::new();
                push_char(&mut s, lo, true);
                s.push('-');
                push_char(&mut s, hi, true);
                if fold && range_is_cased(lo, hi) {
                    if !lo.is_ascii() || !hi.is_ascii() {
                        return Err(self.fold_error(lo));
                    }
                    for extra in fold_range_extras(lo, hi, flags.unicode) {
                        match extra {
                            FoldExtra::Range(a, b) => {
                                push_char(&mut s, a, true);
                                s.push('-');
                                push_char(&mut s, b, true);
                            }
                            FoldExtra::Char(c) => push_char(&mut s, c, true),
                        }
                    }
                }
                s
            }
            ClassItem::Perl { kind, negated } => self.perl_item(kind, negated, flags),
            ClassItem::Posix { kind, negated } => {
                let mut body = String::new();
                for &(lo, hi) in kind.ranges() {
                    push_range(&mut body, lo, hi);
                    if fold && range_is_cased(lo, hi) {
                        for extra in fold_range_extras(lo, hi, flags.unicode) {
                            match extra {
                                FoldExtra::Range(a, b) => push_range(&mut body, a, b),
                                FoldExtra::Char(c) => push_char(&mut body, c, true),
                            }
                        }
                    }
                }
                if negated {
                    alloc::format!("[^{}]", body)
                } else {
                    alloc::format!("[{}]", body)
                }
            }
            ClassItem::Prop(ref p) => {
                if fold {
                    // Folding an arbitrary property needs case-folding tables,
                    // which is exactly what this crate exists to avoid.
                    return self.unsupported(
                        p.span,
                        "scoped case-insensitivity over a Unicode property class \
                         is not supported",
                    );
                }
                match self.resolve_prop(p)? {
                    Resolved::Prop(body) => {
                        alloc::format!("\\{}{{{}}}", if p.negated { 'P' } else { 'p' }, body)
                    }
                    Resolved::Any => {
                        if p.negated {
                            String::from("[]")
                        } else {
                            alloc::format!("[{}]", EVERY_CHAR)
                        }
                    }
                    Resolved::Ascii => {
                        if p.negated {
                            String::from("[^\\u{0}-\\u{7F}]")
                        } else {
                            String::from("[\\u{0}-\\u{7F}]")
                        }
                    }
                    Resolved::Assigned => {
                        if p.negated {
                            alloc::format!("[{}]", UNASSIGNED)
                        } else {
                            alloc::format!("[^{}]", UNASSIGNED)
                        }
                    }
                }
            }
            ClassItem::Bracketed(ref set) => self.class_set(set, flags, fold)?,
        })
    }

    fn perl_item(&self, kind: PerlKind, negated: bool, flags: &Flags) -> String {
        let (pos, neg): (String, String) = if flags.unicode {
            match kind {
                PerlKind::Digit => (DIGIT.to_string(), NOT_DIGIT.to_string()),
                PerlKind::Space => (SPACE.to_string(), NOT_SPACE.to_string()),
                PerlKind::Word => (alloc::format!("[{}]", WORD), alloc::format!("[^{}]", WORD)),
            }
        } else {
            let body = match kind {
                PerlKind::Digit => DIGIT_ASCII,
                PerlKind::Space => SPACE_ASCII,
                PerlKind::Word => WORD_ASCII,
            };
            (alloc::format!("[{}]", body), alloc::format!("[^{}]", body))
        };
        if negated {
            neg
        } else {
            pos
        }
    }

    fn resolve_prop(&self, p: &Prop) -> Result<Resolved, Error> {
        match unicode::resolve(p) {
            Ok(r) => Ok(r),
            Err(ResolveError::NotFound) => self.err(p.span, "Unicode property not found"),
            Err(ResolveError::Unsupported(msg)) => self.unsupported(p.span, msg),
        }
    }

    fn fold_error(&self, c: char) -> Error {
        Error::unsupported(
            self.pattern,
            Span::default(),
            alloc::format!(
                "scoped case-insensitivity over non-ASCII text (U+{:04X}) is not supported",
                c as u32
            ),
        )
    }
}

// ------------------------------------------------------------------ escaping

/// Emits one character.
///
/// `v` mode is strict about identity escapes -- `\-` is a syntax error outside a
/// class, `[a-]` is one inside -- so anything that is not an ASCII alphanumeric
/// goes out as `\u{HEX}`, which is unambiguous everywhere. Non-ASCII is emitted
/// raw: `v`-mode reserved syntax is entirely ASCII.
fn push_char(out: &mut String, c: char, _in_class: bool) {
    if c.is_ascii_alphanumeric() || !c.is_ascii() {
        out.push(c);
    } else {
        out.push_str("\\u{");
        push_hex(out, c as u32);
        out.push('}');
    }
}

fn push_range(out: &mut String, lo: char, hi: char) {
    if lo == hi {
        push_char(out, lo, true);
    } else {
        push_char(out, lo, true);
        out.push('-');
        push_char(out, hi, true);
    }
}

fn push_hex(out: &mut String, mut v: u32) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut buf = [0u8; 8];
    let mut n = 0;
    loop {
        buf[n] = HEX[(v & 0xF) as usize];
        v >>= 4;
        n += 1;
        if v == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        out.push(buf[i] as char);
    }
}

// --------------------------------------------------------------- case folding

/// Marker for "this needs case-folding tables we deliberately do not ship".
pub struct NeedsFoldTable;

/// The simple-fold closure of `c`, for the cases we can compute without tables.
///
/// ASCII folding is closed over ASCII, so `(?i-u)` content is always exact. In
/// Unicode mode only ASCII input is answerable: `k`/`s` additionally fold with
/// U+212A KELVIN SIGN and U+017F LATIN SMALL LETTER LONG S, and every other
/// ASCII letter folds only with its own case (DESIGN.md 5.4).
fn fold_char(c: char, unicode: bool, out: &mut Vec<char>) -> Result<(), NeedsFoldTable> {
    if !c.is_ascii() {
        if unicode {
            return Err(NeedsFoldTable);
        }
        // ASCII-only folding leaves non-ASCII alone.
        out.push(c);
        return Ok(());
    }
    out.push(c);
    if let Some(partner) = ascii_case_partner(c) {
        out.push(partner);
    }
    if unicode {
        for &extra in unicode_fold_extras(c) {
            out.push(extra);
        }
    }
    Ok(())
}

fn ascii_case_partner(c: char) -> Option<char> {
    if c.is_ascii_lowercase() {
        Some(c.to_ascii_uppercase())
    } else if c.is_ascii_uppercase() {
        Some(c.to_ascii_lowercase())
    } else {
        None
    }
}

fn unicode_fold_extras(c: char) -> &'static [char] {
    match c {
        'k' | 'K' => &['\u{212A}'],
        's' | 'S' => &['\u{17F}'],
        _ => &[],
    }
}

enum FoldExtra {
    Range(char, char),
    Char(char),
}

/// The extra members a cased ASCII range gains under folding.
fn fold_range_extras(lo: char, hi: char, unicode: bool) -> Vec<FoldExtra> {
    let mut out = Vec::new();
    let intersect = |a: char, b: char| -> Option<(char, char)> {
        let s = lo.max(a);
        let e = hi.min(b);
        if s <= e {
            Some((s, e))
        } else {
            None
        }
    };
    if let Some((s, e)) = intersect('a', 'z') {
        out.push(FoldExtra::Range(
            s.to_ascii_uppercase(),
            e.to_ascii_uppercase(),
        ));
    }
    if let Some((s, e)) = intersect('A', 'Z') {
        out.push(FoldExtra::Range(
            s.to_ascii_lowercase(),
            e.to_ascii_lowercase(),
        ));
    }
    if unicode {
        if intersect('k', 'k').is_some() || intersect('K', 'K').is_some() {
            out.push(FoldExtra::Char('\u{212A}'));
        }
        if intersect('s', 's').is_some() || intersect('S', 'S').is_some() {
            out.push(FoldExtra::Char('\u{17F}'));
        }
    }
    out
}
