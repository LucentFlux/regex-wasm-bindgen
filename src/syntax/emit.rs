//! `Ast` -> `JsProgram`.
//!
//! Every construct whose Rust and JavaScript meanings differ is rewritten
//! structurally rather than mapped onto the nearest JS flag: `.` becomes an
//! explicit class, `(?m)^` becomes a lookbehind alternation, `\d`/`\s`/`\w`
//! become the Unicode properties `regex` defines them as, and `\b` becomes a
//! pair of lookarounds over the Unicode word class. The result is that the only
//! JS flags we ever set are `v`, `d`, `g` and (conditionally) `i`
//! (DESIGN.md 5.1).
//!
//! # Append-only, `format!`-free
//!
//! Emission is a single pass that only ever pushes onto one output `String`:
//! `const` fragments, single characters, and the two numeric helpers in
//! `syntax::fmt`. No helper returns a `String`, so no node allocates, and --
//! the reason it is written this way -- nothing here reaches `core::fmt`, whose
//! `Formatter` machinery is un-DCE-able once a single `format!` survives
//! because it dispatches through the indirect call table.

use alloc::string::String;
use alloc::vec::Vec;

use crate::syntax::analyze::{is_cased_char, range_is_cased, Analysis, CaseMode, GroupMap};
use crate::syntax::ast::*;
use crate::syntax::error::{Error, ErrorCode};
use crate::syntax::fmt::{push_dec, push_hex};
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
const ASCII_RANGE: &str = "\\u{0}-\\u{7F}";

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
    fn err<T>(&self, span: Span, code: ErrorCode) -> Result<T, Error> {
        Err(Error::new(self.pattern, span, code))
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
            Ast::Class(ref cls) => self.class_node(cls)?,
            // `^*` is legal in Rust and "Nothing to repeat" in JS, so an
            // assertion under a quantifier always gets a group to hang off.
            Ast::Assertion(ref a) => self.assertion(a, prec)?,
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
                    RepeatKind::Range { min, max } => {
                        self.out.push('{');
                        push_dec(&mut self.out, min as usize);
                        match max {
                            Some(max) if max == min => {}
                            Some(max) => {
                                self.out.push(',');
                                push_dec(&mut self.out, max as usize);
                            }
                            None => self.out.push(','),
                        }
                        self.out.push('}');
                    }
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
            fold_char(lit.ch, lit.flags.unicode, &mut chars)
                .map_err(|_| Error::new(self.pattern, lit.span, ErrorCode::FoldNonAscii))?;
            if chars.len() == 1 {
                push_char(&mut self.out, chars[0]);
            } else {
                self.out.push('[');
                for c in chars {
                    push_char(&mut self.out, c);
                }
                self.out.push(']');
            }
            return Ok(());
        }
        push_char(&mut self.out, lit.ch);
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
            self.check_line_terminator(dot.span)?;
            self.out.push_str("[^");
            push_char(&mut self.out, self.opts.line_terminator as char);
            self.out.push(']');
        }
        Ok(())
    }

    // ------------------------------------------------------------ assertions

    /// Everything below is wrapped under `Prec::Atom` so that `\b*` -- legal in
    /// Rust, and a syntax error in JS if a lookaround is quantified directly --
    /// still emits something quantifiable.
    fn assertion(&mut self, a: &Assertion, prec: Prec) -> Result<(), Error> {
        // Validated before the first byte goes out, so a rejected pattern never
        // depends on how far emission happened to get.
        if matches!(a.kind, AssertionKind::Caret | AssertionKind::Dollar)
            && a.flags.multi_line
            && !a.flags.crlf
        {
            self.check_line_terminator(a.span)?;
        }
        let grouped = prec == Prec::Atom;
        if grouped {
            self.out.push_str("(?:");
        }
        match a.kind {
            AssertionKind::StartText => self.out.push('^'),
            AssertionKind::EndText => self.out.push('$'),
            AssertionKind::Caret => {
                if !a.flags.multi_line {
                    self.out.push('^');
                } else if a.flags.crlf {
                    // A line starts after \n, or after a \r that is not part of
                    // a \r\n pair.
                    self.out.push_str("(?:^|(?<=\\u{A})|(?<=\\u{D})(?!\\u{A}))");
                } else {
                    self.out.push_str("(?:^|(?<=");
                    push_char(&mut self.out, self.opts.line_terminator as char);
                    self.out.push_str("))");
                }
            }
            AssertionKind::Dollar => {
                if !a.flags.multi_line {
                    self.out.push('$');
                } else if a.flags.crlf {
                    self.out.push_str("(?:$|(?=\\u{D})|(?<!\\u{D})(?=\\u{A}))");
                } else {
                    self.out.push_str("(?:$|(?=");
                    push_char(&mut self.out, self.opts.line_terminator as char);
                    self.out.push_str("))");
                }
            }
            AssertionKind::WordBoundary => {
                self.out.push_str("(?:(?<=");
                self.push_word(&a.flags);
                self.out.push_str(")(?!");
                self.push_word(&a.flags);
                self.out.push_str(")|(?<!");
                self.push_word(&a.flags);
                self.out.push_str(")(?=");
                self.push_word(&a.flags);
                self.out.push_str("))");
            }
            AssertionKind::NotWordBoundary => {
                self.out.push_str("(?:(?<=");
                self.push_word(&a.flags);
                self.out.push_str(")(?=");
                self.push_word(&a.flags);
                self.out.push_str(")|(?<!");
                self.push_word(&a.flags);
                self.out.push_str(")(?!");
                self.push_word(&a.flags);
                self.out.push_str("))");
            }
            AssertionKind::WordStart => {
                self.out.push_str("(?:(?<!");
                self.push_word(&a.flags);
                self.out.push_str(")(?=");
                self.push_word(&a.flags);
                self.out.push_str("))");
            }
            AssertionKind::WordEnd => {
                self.out.push_str("(?:(?<=");
                self.push_word(&a.flags);
                self.out.push_str(")(?!");
                self.push_word(&a.flags);
                self.out.push_str("))");
            }
            AssertionKind::WordStartHalf => {
                self.out.push_str("(?:(?<!");
                self.push_word(&a.flags);
                self.out.push_str("))");
            }
            AssertionKind::WordEndHalf => {
                self.out.push_str("(?:(?!");
                self.push_word(&a.flags);
                self.out.push_str("))");
            }
        }
        if grouped {
            self.out.push(')');
        }
        Ok(())
    }

    fn push_word(&mut self, flags: &Flags) {
        self.out.push('[');
        self.out
            .push_str(if flags.unicode { WORD } else { WORD_ASCII });
        self.out.push(']');
    }

    /// The `.`/`(?m)^` rewrites splice the line terminator into the emitted
    /// program literally, so a non-ASCII one has no spelling here.
    fn check_line_terminator(&self, span: Span) -> Result<(), Error> {
        if !self.opts.line_terminator.is_ascii() {
            return self.err(span, ErrorCode::LineTerminatorNotAscii);
        }
        Ok(())
    }

    // --------------------------------------------------------------- classes

    fn class_node(&mut self, cls: &ClassNode) -> Result<(), Error> {
        let fold = self.folds_here(&cls.flags);
        // A single non-negated `\p{...}`-style item needs no brackets, which
        // keeps the common `\d` / `\w` cases readable in golden tests.
        if !cls.set.negated && !fold {
            if let ClassSetKind::Union(ref items) = cls.set.kind {
                if let [ref item] = items[..] {
                    if self.atomic_item(item, &cls.flags)? {
                        return Ok(());
                    }
                }
            }
        }
        self.class_set(&cls.set, &cls.flags, fold)
    }

    /// Writes the bracket-free spelling of an item when it has one, reporting
    /// whether it did. Nothing is written when it did not, so the caller can
    /// fall back to the bracketed form.
    fn atomic_item(&mut self, item: &ClassItem, flags: &Flags) -> Result<bool, Error> {
        match *item {
            ClassItem::Perl { kind, negated } if flags.unicode => {
                match (kind, negated) {
                    (PerlKind::Digit, false) => self.out.push_str(DIGIT),
                    (PerlKind::Digit, true) => self.out.push_str(NOT_DIGIT),
                    (PerlKind::Space, false) => self.out.push_str(SPACE),
                    (PerlKind::Space, true) => self.out.push_str(NOT_SPACE),
                    (PerlKind::Word, negated) => {
                        self.out.push('[');
                        if negated {
                            self.out.push('^');
                        }
                        self.out.push_str(WORD);
                        self.out.push(']');
                    }
                }
                Ok(true)
            }
            ClassItem::Prop(ref p) => match self.resolve_prop(p)? {
                Resolved::Prop { key, spelling } => {
                    self.push_prop(p.negated, key, spelling);
                    Ok(true)
                }
                _ => Ok(false),
            },
            _ => Ok(false),
        }
    }

    fn push_prop(&mut self, negated: bool, key: &str, spelling: &str) {
        self.out.push('\\');
        self.out.push(if negated { 'P' } else { 'p' });
        self.out.push('{');
        if !key.is_empty() {
            self.out.push_str(key);
            self.out.push('=');
        }
        self.out.push_str(spelling);
        self.out.push('}');
    }

    fn class_set(&mut self, set: &ClassSet, flags: &Flags, fold: bool) -> Result<(), Error> {
        self.out.push('[');
        if set.negated {
            self.out.push('^');
        }
        self.class_kind_body(&set.kind, flags, fold)?;
        self.out.push(']');
        Ok(())
    }

    /// The *contents* of a bracketed class (no surrounding brackets).
    fn class_kind_body(
        &mut self,
        kind: &ClassSetKind,
        flags: &Flags,
        fold: bool,
    ) -> Result<(), Error> {
        match *kind {
            ClassSetKind::Union(ref items) => {
                for item in items {
                    self.class_item(item, flags, fold)?;
                }
            }
            ClassSetKind::BinOp {
                op,
                ref lhs,
                ref rhs,
            } => match op {
                SetOp::Intersection => {
                    self.class_operand(lhs, flags, fold)?;
                    self.out.push_str("&&");
                    self.class_operand(rhs, flags, fold)?;
                }
                SetOp::Difference => {
                    self.class_operand(lhs, flags, fold)?;
                    self.out.push_str("--");
                    self.class_operand(rhs, flags, fold)?;
                }
                // `v` mode has no `~~`; (A--B) | (B--A) is the same set. Each
                // operand appears twice in the output either way, so emitting
                // it twice costs exactly what buffering it once would.
                SetOp::SymmetricDifference => {
                    self.out.push('[');
                    self.class_operand(lhs, flags, fold)?;
                    self.out.push_str("--");
                    self.class_operand(rhs, flags, fold)?;
                    self.out.push_str("][");
                    self.class_operand(rhs, flags, fold)?;
                    self.out.push_str("--");
                    self.class_operand(lhs, flags, fold)?;
                    self.out.push(']');
                }
            },
        }
        Ok(())
    }

    /// An operand of a `v`-mode set operator, always bracketed so that a union
    /// of several items cannot bind wrongly.
    fn class_operand(
        &mut self,
        kind: &ClassSetKind,
        flags: &Flags,
        fold: bool,
    ) -> Result<(), Error> {
        self.out.push('[');
        self.class_kind_body(kind, flags, fold)?;
        self.out.push(']');
        Ok(())
    }

    fn class_item(&mut self, item: &ClassItem, flags: &Flags, fold: bool) -> Result<(), Error> {
        match *item {
            ClassItem::Literal(c) => {
                if fold && is_cased_char(c) {
                    let mut chars = Vec::new();
                    fold_char(c, flags.unicode, &mut chars).map_err(|_| self.fold_error(c))?;
                    for c in chars {
                        push_char(&mut self.out, c);
                    }
                } else {
                    push_char(&mut self.out, c);
                }
            }
            ClassItem::Range(lo, hi) => {
                push_char(&mut self.out, lo);
                self.out.push('-');
                push_char(&mut self.out, hi);
                if fold && range_is_cased(lo, hi) {
                    if !lo.is_ascii() || !hi.is_ascii() {
                        return Err(self.fold_error(lo));
                    }
                    for extra in fold_range_extras(lo, hi, flags.unicode) {
                        match extra {
                            FoldExtra::Range(a, b) => {
                                push_char(&mut self.out, a);
                                self.out.push('-');
                                push_char(&mut self.out, b);
                            }
                            FoldExtra::Char(c) => push_char(&mut self.out, c),
                        }
                    }
                }
            }
            ClassItem::Perl { kind, negated } => self.perl_item(kind, negated, flags),
            ClassItem::Posix { kind, negated } => {
                self.out.push('[');
                if negated {
                    self.out.push('^');
                }
                for &(lo, hi) in kind.ranges() {
                    push_range(&mut self.out, lo, hi);
                    if fold && range_is_cased(lo, hi) {
                        for extra in fold_range_extras(lo, hi, flags.unicode) {
                            match extra {
                                FoldExtra::Range(a, b) => push_range(&mut self.out, a, b),
                                FoldExtra::Char(c) => push_char(&mut self.out, c),
                            }
                        }
                    }
                }
                self.out.push(']');
            }
            ClassItem::Prop(ref p) => {
                if fold {
                    // Folding an arbitrary property needs case-folding tables,
                    // which is exactly what this crate exists to avoid.
                    return self.err(p.span, ErrorCode::FoldPropClass);
                }
                match self.resolve_prop(p)? {
                    Resolved::Prop { key, spelling } => self.push_prop(p.negated, key, spelling),
                    Resolved::Any => {
                        if p.negated {
                            self.out.push_str("[]");
                        } else {
                            self.push_bracketed(false, EVERY_CHAR);
                        }
                    }
                    Resolved::Ascii => self.push_bracketed(p.negated, ASCII_RANGE),
                    // `\p{Assigned}` is everything *except* the unassigned
                    // category, so the brackets negate the other way round.
                    Resolved::Assigned => self.push_bracketed(!p.negated, UNASSIGNED),
                }
            }
            ClassItem::Bracketed(ref set) => self.class_set(set, flags, fold)?,
        }
        Ok(())
    }

    fn push_bracketed(&mut self, negated: bool, body: &str) {
        self.out.push('[');
        if negated {
            self.out.push('^');
        }
        self.out.push_str(body);
        self.out.push(']');
    }

    fn perl_item(&mut self, kind: PerlKind, negated: bool, flags: &Flags) {
        if flags.unicode {
            match kind {
                PerlKind::Digit => self.out.push_str(if negated { NOT_DIGIT } else { DIGIT }),
                PerlKind::Space => self.out.push_str(if negated { NOT_SPACE } else { SPACE }),
                PerlKind::Word => self.push_bracketed(negated, WORD),
            }
        } else {
            let body = match kind {
                PerlKind::Digit => DIGIT_ASCII,
                PerlKind::Space => SPACE_ASCII,
                PerlKind::Word => WORD_ASCII,
            };
            self.push_bracketed(negated, body);
        }
    }

    fn resolve_prop(&self, p: &Prop) -> Result<Resolved, Error> {
        match unicode::resolve(p) {
            Ok(r) => Ok(r),
            Err(ResolveError::NotFound) => self.err(p.span, ErrorCode::PropNotFound),
            Err(ResolveError::Unsupported(body)) => Err(Error::with_prop(
                self.pattern,
                p.span,
                ErrorCode::PropNoJsEquivalent,
                body,
            )),
        }
    }

    fn fold_error(&self, c: char) -> Error {
        Error::with_detail(
            self.pattern,
            Span::default(),
            ErrorCode::FoldNonAsciiChar,
            c as u32,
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
fn push_char(out: &mut String, c: char) {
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
        push_char(out, lo);
    } else {
        push_char(out, lo);
        out.push('-');
        push_char(out, hi);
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
