use alloc::string::String;
use alloc::vec::Vec;

use crate::syntax::analyze::SUCCEEDS;
use crate::syntax::analyze::{is_cased_char, range_is_cased, Analysis, CaseMode, GroupMap, Props};
use crate::syntax::error::{Error, ErrorCode};
use crate::syntax::fmt::{push_dec, push_hex};
use crate::syntax::options::Options;
use crate::syntax::tape::*;
use crate::syntax::unicode::{self, ResolveError, Resolved};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsProgram {
    pub source: String,
    pub flags: String,
    pub groups: GroupMap,
    pub static_explicit_captures_len: Option<usize>,
}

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
    tape: &Tape,
    opts: &Options,
    analysis: &Analysis,
) -> Result<JsProgram, Error> {
    let mut e = Emitter {
        pattern,
        opts,
        tape,
        props: &analysis.props,
        case_mode: analysis.case_mode,
        out: String::new(),
    };
    e.run()?;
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prec {
    Top,
    Atom,
    Concat,
}

#[derive(Clone, Copy)]
enum Work {
    Node(u32, Prec),
    Item(u32),
    Body(u32),
    Operand(u32),
    Quant(u32, bool),
    Text(&'static str),
}

struct Emitter<'a> {
    pattern: &'a str,
    opts: &'a Options,
    tape: &'a Tape,
    props: &'a Props,
    case_mode: CaseMode,
    out: String,
}

impl<'a> Emitter<'a> {
    fn err<T>(&self, span: Span, code: ErrorCode) -> Result<T, Error> {
        Err(Error::new(self.pattern, span, code))
    }

    fn folds_here(&self, flags: NodeFlags) -> bool {
        self.case_mode == CaseMode::PerNode && flags.case_insensitive()
    }

    fn run(&mut self) -> Result<(), Error> {
        let mut stack = Vec::new();
        stack.push(Work::Node(self.tape.root(), Prec::Top));
        while let Some(work) = stack.pop() {
            match work {
                Work::Text(text) => self.out.push_str(text),
                Work::Node(i, prec) => self.node(i, prec, &mut stack)?,
                Work::Quant(i, grouped) => self.quantifier(i, grouped),
                Work::Item(i) => self.item(i, &mut stack)?,
                Work::Body(i) => self.body(i, &mut stack),
                Work::Operand(i) => {
                    self.out.push('[');
                    stack.push(Work::Text("]"));
                    stack.push(Work::Body(i));
                }
            }
        }
        Ok(())
    }

    fn node(&mut self, i: u32, prec: Prec, stack: &mut Vec<Work>) -> Result<(), Error> {
        let tape = self.tape;
        let node = *tape.get(i);
        match node.kind {
            NodeKind::Empty => {
                if prec == Prec::Atom {
                    self.out.push_str("(?:)");
                }
            }
            NodeKind::Literal => self.literal(&node)?,
            NodeKind::Dot => self.dot(&node)?,
            NodeKind::Class => self.class_node(i, &node, stack)?,
            // `^*`/`\b*` are legal in Rust but invalid to quantify directly in JS, so wrap under `Prec::Atom`.
            NodeKind::Assertion => self.assertion(&node, prec)?,
            // Named groups are emitted unnamed because JS identifier rules are narrower than Rust's.
            NodeKind::Capture | NodeKind::NonCapturing => {
                self.out.push_str(if node.kind == NodeKind::Capture {
                    "("
                } else {
                    "(?:"
                });
                stack.push(Work::Text(")"));
                stack.push(Work::Node(tape.only_child(i), Prec::Top));
            }
            NodeKind::ZeroOrOne | NodeKind::ZeroOrMore | NodeKind::OneOrMore | NodeKind::Range => {
                let body = tape.only_child(i);
                // Emit infallible greedy `E?` as bare `E` so JS doesn't drop captures on an empty iteration.
                let (min, max) = node.bounds();
                if min == 0 && max == Some(1) && node.has(GREEDY) && self.props.has(body, SUCCEEDS)
                {
                    stack.push(Work::Node(body, prec));
                    return Ok(());
                }
                // Stacked quantifiers like `x{0}{0}` are "Nothing to repeat" in JS without `(?:...)`.
                let grouped = prec == Prec::Atom;
                if grouped {
                    self.out.push_str("(?:");
                }
                stack.push(Work::Quant(i, grouped));
                stack.push(Work::Node(body, Prec::Atom));
            }
            NodeKind::Concat => {
                let grouped = prec == Prec::Atom;
                if grouped {
                    self.out.push_str("(?:");
                    stack.push(Work::Text(")"));
                }
                for c in tape.children_rev(i) {
                    stack.push(Work::Node(c, Prec::Concat));
                }
            }
            NodeKind::Alternate => {
                let grouped = prec != Prec::Top;
                if grouped {
                    self.out.push_str("(?:");
                    stack.push(Work::Text(")"));
                }
                let mut left = node.a;
                for c in tape.children_rev(i) {
                    left -= 1;
                    stack.push(Work::Node(c, Prec::Concat));
                    if left > 0 {
                        stack.push(Work::Text("|"));
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn quantifier(&mut self, i: u32, grouped: bool) {
        let node = *self.tape.get(i);
        match node.kind {
            NodeKind::ZeroOrOne => self.out.push('?'),
            NodeKind::ZeroOrMore => self.out.push('*'),
            NodeKind::OneOrMore => self.out.push('+'),
            _ => {
                let (min, max) = node.bounds();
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
        if !node.has(GREEDY) {
            self.out.push('?');
        }
        if grouped {
            self.out.push(')');
        }
    }

    fn literal(&mut self, node: &Node) -> Result<(), Error> {
        let ch = node.ch();
        if self.folds_here(node.flags) && is_cased_char(ch) {
            let mut folded = ['\0'; MAX_FOLD];
            let n = fold_char(ch, node.flags.unicode(), &mut folded)
                .map_err(|_| Error::new(self.pattern, node.span, ErrorCode::FoldNonAscii))?;
            if n == 1 {
                push_char(&mut self.out, folded[0]);
            } else {
                self.out.push('[');
                for &c in folded.get(..n).unwrap_or(&[]) {
                    push_char(&mut self.out, c);
                }
                self.out.push(']');
            }
            return Ok(());
        }
        push_char(&mut self.out, ch);
        Ok(())
    }

    fn dot(&mut self, node: &Node) -> Result<(), Error> {
        if node.flags.dot_matches_new_line() {
            self.out.push('[');
            self.out.push_str(EVERY_CHAR);
            self.out.push(']');
        } else if node.flags.crlf() {
            self.out.push_str("[^\\u{A}\\u{D}]");
        } else {
            self.check_line_terminator(node.span)?;
            self.out.push_str("[^");
            push_char(&mut self.out, self.opts.line_terminator as char);
            self.out.push(']');
        }
        Ok(())
    }

    fn assertion(&mut self, node: &Node, prec: Prec) -> Result<(), Error> {
        let kind = node.assertion();
        let flags = node.flags;
        if kind.is_line() && flags.multi_line() && !flags.crlf() {
            self.check_line_terminator(node.span)?;
        }
        let grouped = prec == Prec::Atom;
        if grouped {
            self.out.push_str("(?:");
        }
        match kind {
            AssertionKind::StartText => self.out.push('^'),
            AssertionKind::EndText => self.out.push('$'),
            AssertionKind::Caret => {
                if !flags.multi_line() {
                    self.out.push('^');
                } else if flags.crlf() {
                    // `\r` only starts a line when not followed by `\n`.
                    self.out.push_str("(?:^|(?<=\\u{A})|(?<=\\u{D})(?!\\u{A}))");
                } else {
                    self.out.push_str("(?:^|(?<=");
                    push_char(&mut self.out, self.opts.line_terminator as char);
                    self.out.push_str("))");
                }
            }
            AssertionKind::Dollar => {
                if !flags.multi_line() {
                    self.out.push('$');
                } else if flags.crlf() {
                    self.out.push_str("(?:$|(?=\\u{D})|(?<!\\u{D})(?=\\u{A}))");
                } else {
                    self.out.push_str("(?:$|(?=");
                    push_char(&mut self.out, self.opts.line_terminator as char);
                    self.out.push_str("))");
                }
            }
            AssertionKind::WordBoundary => {
                self.out.push_str("(?:(?<=");
                self.push_word(flags);
                self.out.push_str(")(?!");
                self.push_word(flags);
                self.out.push_str(")|(?<!");
                self.push_word(flags);
                self.out.push_str(")(?=");
                self.push_word(flags);
                self.out.push_str("))");
            }
            AssertionKind::NotWordBoundary => {
                self.out.push_str("(?:(?<=");
                self.push_word(flags);
                self.out.push_str(")(?=");
                self.push_word(flags);
                self.out.push_str(")|(?<!");
                self.push_word(flags);
                self.out.push_str(")(?!");
                self.push_word(flags);
                self.out.push_str("))");
            }
            AssertionKind::WordStart => {
                self.out.push_str("(?:(?<!");
                self.push_word(flags);
                self.out.push_str(")(?=");
                self.push_word(flags);
                self.out.push_str("))");
            }
            AssertionKind::WordEnd => {
                self.out.push_str("(?:(?<=");
                self.push_word(flags);
                self.out.push_str(")(?!");
                self.push_word(flags);
                self.out.push_str("))");
            }
            AssertionKind::WordStartHalf => {
                self.out.push_str("(?:(?<!");
                self.push_word(flags);
                self.out.push_str("))");
            }
            AssertionKind::WordEndHalf => {
                self.out.push_str("(?:(?!");
                self.push_word(flags);
                self.out.push_str("))");
            }
        }
        if grouped {
            self.out.push(')');
        }
        Ok(())
    }

    fn push_word(&mut self, flags: NodeFlags) {
        self.out.push('[');
        self.out
            .push_str(if flags.unicode() { WORD } else { WORD_ASCII });
        self.out.push(']');
    }

    fn check_line_terminator(&self, span: Span) -> Result<(), Error> {
        if !self.opts.line_terminator.is_ascii() {
            return self.err(span, ErrorCode::LineTerminatorNotAscii);
        }
        Ok(())
    }

    fn class_node(&mut self, i: u32, node: &Node, stack: &mut Vec<Work>) -> Result<(), Error> {
        if !node.has(NEGATED) && !self.folds_here(node.flags) {
            let body = self.tape.only_child(i);
            let body_node = self.tape.get(body);
            if body_node.kind == NodeKind::Union
                && body_node.a == 1
                && self.atomic_item(self.tape.only_child(body))?
            {
                return Ok(());
            }
        }
        stack.push(Work::Item(i));
        Ok(())
    }

    fn atomic_item(&mut self, i: u32) -> Result<bool, Error> {
        let node = *self.tape.get(i);
        match node.kind {
            NodeKind::Perl if node.flags.unicode() => {
                let negated = node.has(NEGATED);
                match node.perl() {
                    PerlKind::Digit => self.out.push_str(if negated { NOT_DIGIT } else { DIGIT }),
                    PerlKind::Space => self.out.push_str(if negated { NOT_SPACE } else { SPACE }),
                    PerlKind::Word => self.push_bracketed(negated, WORD),
                }
                Ok(true)
            }
            NodeKind::Prop => match self.resolve_prop(&node)? {
                Resolved::Prop { key, spelling } => {
                    self.push_prop(node.has(NEGATED), key, spelling);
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

    fn body(&mut self, i: u32, stack: &mut Vec<Work>) {
        let tape = self.tape;
        let node = *tape.get(i);
        if node.kind == NodeKind::Union {
            for c in tape.children_rev(i) {
                stack.push(Work::Item(c));
            }
            return;
        }
        let (lhs, rhs) = tape.operands(i);
        match node.op() {
            SetOp::Intersection | SetOp::Difference => {
                let op = if node.op() == SetOp::Intersection {
                    "&&"
                } else {
                    "--"
                };
                stack.push(Work::Operand(rhs));
                stack.push(Work::Text(op));
                stack.push(Work::Operand(lhs));
            }
            // JS `v` mode has no `~~`; rewrite as `(A--B)|(B--A)`.
            SetOp::SymmetricDifference => {
                self.out.push('[');
                stack.push(Work::Text("]"));
                stack.push(Work::Operand(lhs));
                stack.push(Work::Text("--"));
                stack.push(Work::Operand(rhs));
                stack.push(Work::Text("]["));
                stack.push(Work::Operand(rhs));
                stack.push(Work::Text("--"));
                stack.push(Work::Operand(lhs));
            }
        }
    }

    fn item(&mut self, i: u32, stack: &mut Vec<Work>) -> Result<(), Error> {
        let node = *self.tape.get(i);
        let flags = node.flags;
        let fold = self.folds_here(flags);
        match node.kind {
            NodeKind::Class => {
                self.out.push('[');
                if node.has(NEGATED) {
                    self.out.push('^');
                }
                stack.push(Work::Text("]"));
                stack.push(Work::Body(self.tape.only_child(i)));
            }
            NodeKind::ClassLiteral => {
                let c = node.ch();
                if fold && is_cased_char(c) {
                    let mut folded = ['\0'; MAX_FOLD];
                    let n = fold_char(c, flags.unicode(), &mut folded)
                        .map_err(|_| self.fold_error(c))?;
                    for &c in folded.get(..n).unwrap_or(&[]) {
                        push_char(&mut self.out, c);
                    }
                } else {
                    push_char(&mut self.out, c);
                }
            }
            NodeKind::ClassRange => {
                let (lo, hi) = (node.ch(), node.ch_b());
                push_char(&mut self.out, lo);
                self.out.push('-');
                push_char(&mut self.out, hi);
                if fold && range_is_cased(lo, hi) {
                    if !lo.is_ascii() || !hi.is_ascii() {
                        return Err(self.fold_error(lo));
                    }
                    let mut extras = Extras::new();
                    fold_range_extras(lo, hi, flags.unicode(), &mut extras);
                    for extra in extras.iter() {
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
            NodeKind::Perl => self.perl_item(node.perl(), node.has(NEGATED), flags),
            NodeKind::Posix => {
                self.out.push('[');
                if node.has(NEGATED) {
                    self.out.push('^');
                }
                for &(lo, hi) in node.posix().ranges() {
                    push_range(&mut self.out, lo, hi);
                    if fold && range_is_cased(lo, hi) {
                        let mut extras = Extras::new();
                        fold_range_extras(lo, hi, flags.unicode(), &mut extras);
                        for extra in extras.iter() {
                            match extra {
                                FoldExtra::Range(a, b) => push_range(&mut self.out, a, b),
                                FoldExtra::Char(c) => push_char(&mut self.out, c),
                            }
                        }
                    }
                }
                self.out.push(']');
            }
            NodeKind::Prop => {
                if fold {
                    return self.err(node.span, ErrorCode::FoldPropClass);
                }
                let negated = node.has(NEGATED);
                match self.resolve_prop(&node)? {
                    Resolved::Prop { key, spelling } => self.push_prop(negated, key, spelling),
                    Resolved::Any => {
                        if negated {
                            self.out.push_str("[]");
                        } else {
                            self.push_bracketed(false, EVERY_CHAR);
                        }
                    }
                    Resolved::Ascii => self.push_bracketed(negated, ASCII_RANGE),
                    Resolved::Assigned => self.push_bracketed(!negated, UNASSIGNED),
                }
            }
            _ => {}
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

    fn perl_item(&mut self, kind: PerlKind, negated: bool, flags: NodeFlags) {
        if flags.unicode() {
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

    fn resolve_prop(&self, node: &Node) -> Result<Resolved, Error> {
        let (key, value) = self.tape.prop(node);
        match unicode::resolve(key, value) {
            Ok(r) => Ok(r),
            Err(ResolveError::NotFound) => self.err(node.span, ErrorCode::PropNotFound),
            Err(ResolveError::Unsupported(body)) => Err(Error::with_prop(
                self.pattern,
                node.span,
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

// JS `v` mode rejects identity escapes like `\-` outside classes and `[a-]` inside,
// so non-alphanumeric ASCII emits as `\u{HEX}`.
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

pub struct NeedsFoldTable;

const MAX_FOLD: usize = 3;

fn fold_char(c: char, unicode: bool, out: &mut [char; MAX_FOLD]) -> Result<usize, NeedsFoldTable> {
    if !c.is_ascii() {
        if unicode {
            return Err(NeedsFoldTable);
        }
        out[0] = c;
        return Ok(1);
    }
    out[0] = c;
    let mut n = 1;
    if let Some(partner) = ascii_case_partner(c) {
        out[n] = partner;
        n += 1;
    }
    if unicode {
        for &extra in unicode_fold_extras(c) {
            out[n] = extra;
            n += 1;
        }
    }
    Ok(n)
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

#[derive(Clone, Copy)]
enum FoldExtra {
    Range(char, char),
    Char(char),
}

struct Extras {
    items: [FoldExtra; 4],
    len: usize,
}

impl Extras {
    fn new() -> Extras {
        Extras {
            items: [FoldExtra::Char('\0'); 4],
            len: 0,
        }
    }

    fn push(&mut self, extra: FoldExtra) {
        self.items[self.len] = extra;
        self.len += 1;
    }

    fn iter(&self) -> impl Iterator<Item = FoldExtra> + '_ {
        self.items.get(..self.len).unwrap_or(&[]).iter().copied()
    }
}

fn fold_range_extras(lo: char, hi: char, unicode: bool, out: &mut Extras) {
    let intersect = |a: char, b: char| -> Option<(char, char)> {
        let s = if lo > a { lo } else { a };
        let e = if hi < b { hi } else { b };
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
}
