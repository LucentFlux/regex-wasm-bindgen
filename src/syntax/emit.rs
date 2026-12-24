use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::syntax::analyze::{is_cased_char, range_is_cased, Analysis, CaseMode, GroupMap, Props};
use crate::syntax::analyze::{CAPTURES, EMPTY, EMPTY_LAST, FIXED, NULLABLE, SUCCEEDS};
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

const FILL_BUDGET: usize = 256;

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
        caps: Vec::new(),
        next_js: 1,
        marks: Vec::new(),
        budget: FILL_BUDGET,
        filling: NONE,
        pieces: Pieces::default(),
    };
    e.run()?;
    let mut flags = String::from("dgv");
    if analysis.case_mode == CaseMode::UniformFlag {
        flags.push('i');
    }
    Ok(JsProgram {
        source: e.out,
        flags,
        groups: GroupMap::new(analysis.names.clone(), &e.caps),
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
    Piece(u32),
    Loop(u32),
    QuantAtLeastOne(u32),
    Mark,
    Promote,
    Unmark,
    EndFill(u32),
}

const NONE: u32 = u32::MAX;

struct Emitter<'a> {
    pattern: &'a str,
    opts: &'a Options,
    tape: &'a Tape,
    props: &'a Props,
    case_mode: CaseMode,
    out: String,
    caps: Vec<(u32, u32)>,
    next_js: u32,
    marks: Vec<usize>,
    budget: usize,
    filling: u32,
    pieces: Pieces,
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
                Work::Piece(p) => self.piece(p, &mut stack)?,
                Work::Loop(p) => self.piece_loop(p, &mut stack),
                Work::QuantAtLeastOne(i) => self.quantifier_at_least_one(i),
                Work::Mark => self.marks.push(self.caps.len()),
                Work::Promote => self.promote(),
                Work::Unmark => {
                    self.marks.pop();
                }
                Work::EndFill(outer) => self.filling = outer,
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
            NodeKind::Capture | NodeKind::NonCapturing => {
                self.open_group(&node);
                stack.push(Work::Text(")"));
                stack.push(Work::Node(tape.only_child(i), Prec::Top));
            }
            NodeKind::ZeroOrOne | NodeKind::ZeroOrMore | NodeKind::OneOrMore | NodeKind::Range => {
                self.repeat(i, &node, prec, stack)?;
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

    // Named groups are emitted unnamed because JS identifier rules are narrower than Rust's.
    fn open_group(&mut self, node: &Node) {
        if node.kind == NodeKind::Capture {
            self.caps.push((node.a, self.next_js));
            self.next_js += 1;
            self.out.push('(');
        } else {
            self.out.push_str("(?:");
        }
    }

    fn promote(&mut self) {
        debug_assert!(self.marks.len() >= 2);
        let mid = self.marks.pop().unwrap_or(0);
        let start = self.marks.last().copied().unwrap_or(0);
        if let Some(run) = self.caps.get_mut(start..) {
            run.rotate_left(mid - start);
        }
    }

    fn fill_err<T>(&self, code: ErrorCode) -> Result<T, Error> {
        self.err(self.tape.get(self.filling).span, code)
    }

    fn spend(&mut self, n: usize) -> Result<(), Error> {
        if n > self.budget {
            return self.fill_err(ErrorCode::RepeatFillTooLarge);
        }
        self.budget -= n;
        Ok(())
    }

    fn repeat(
        &mut self,
        i: u32,
        node: &Node,
        prec: Prec,
        stack: &mut Vec<Work>,
    ) -> Result<(), Error> {
        let body = self.tape.only_child(i);
        let props = self.props.get(body);
        let (min, max) = node.bounds();
        // Emit infallible greedy `E?` as bare `E` so JS doesn't drop captures on an empty iteration.
        if min == 0 && max == Some(1) && node.has(GREEDY) && props & SUCCEEDS != 0 {
            stack.push(Work::Node(body, prec));
            return Ok(());
        }
        if props & NULLABLE == 0 || max == Some(min) || props & (EMPTY | CAPTURES) == EMPTY {
            // Stacked quantifiers like `x{0}{0}` are "Nothing to repeat" in JS without `(?:...)`.
            let grouped = prec == Prec::Atom;
            if grouped {
                self.out.push_str("(?:");
            }
            stack.push(Work::Quant(i, grouped));
            stack.push(Work::Node(body, Prec::Atom));
            return Ok(());
        }
        let outer = core::mem::replace(&mut self.filling, i);
        if outer == NONE {
            self.budget = FILL_BUDGET;
        }
        let at = stack.len();
        match max {
            Some(max) => self.unroll(body, node.has(GREEDY), min, max, stack)?,
            None => self.fill(body, node.has(GREEDY), min, stack)?,
        }
        stack.push(Work::EndFill(outer));
        reverse_from(stack, at);
        Ok(())
    }

    fn unroll(
        &mut self,
        body: u32,
        greedy: bool,
        min: u32,
        max: u32,
        steps: &mut Vec<Work>,
    ) -> Result<(), Error> {
        self.spend(max as usize)?;
        steps.push(Work::Mark);
        for i in 0..max {
            if i >= min {
                steps.push(Work::Text(if greedy { "(?:" } else { "(?:|" }));
            }
            steps.push(Work::Mark);
            steps.push(Work::Node(body, Prec::Concat));
            steps.push(Work::Promote);
        }
        for _ in min..max {
            steps.push(Work::Text(if greedy { "|)" } else { ")" }));
        }
        steps.push(Work::Unmark);
        Ok(())
    }

    fn fill(
        &mut self,
        body: u32,
        greedy: bool,
        min: u32,
        steps: &mut Vec<Work>,
    ) -> Result<(), Error> {
        self.check_tail(body)?;
        let pieces = self.split(body)?;
        let copies = min.saturating_sub(1);
        self.spend(copies as usize)?;
        steps.push(Work::Mark);
        for _ in 0..copies {
            steps.push(Work::Mark);
            steps.push(Work::Node(body, Prec::Concat));
            steps.push(Work::Promote);
        }
        steps.push(Work::Mark);
        self.fill_alternation(&pieces, greedy, min == 0, steps);
        steps.push(Work::Promote);
        steps.push(Work::Unmark);
        Ok(())
    }

    fn fill_alternation(
        &mut self,
        pieces: &[u32],
        greedy: bool,
        star: bool,
        steps: &mut Vec<Work>,
    ) {
        let factored = self.consuming_run_unbroken(pieces);
        let tail = self.loop_over(pieces, greedy, factored);
        let mut looped = false;
        steps.push(Work::Text("(?:"));
        let mut sep = star && !greedy;
        for &p in pieces {
            let empty = self.pieces.is_empty(p);
            if factored && !empty && looped {
                continue;
            }
            if sep {
                steps.push(Work::Text("|"));
            }
            sep = true;
            if empty {
                steps.push(Work::Piece(p));
            } else if factored {
                looped = true;
                steps.push(Work::Loop(tail));
            } else {
                steps.push(Work::Mark);
                steps.push(Work::Piece(p));
                steps.push(Work::Mark);
                steps.push(Work::Loop(tail));
                steps.push(Work::Promote);
                steps.push(Work::Unmark);
            }
        }
        steps.push(Work::Text(if star && greedy { "|)" } else { ")" }));
    }

    fn piece_loop(&mut self, p: u32, stack: &mut Vec<Work>) {
        if let Piece::Loop {
            start,
            end,
            greedy,
            plus,
        } = self.pieces.get(p)
        {
            self.out.push_str("(?:");
            stack.push(Work::Text(match (plus, greedy) {
                (true, true) => ")+",
                (true, false) => ")+?",
                (false, true) => ")*",
                (false, false) => ")*?",
            }));
            let body = self.pieces.loops.get(start as usize..end as usize);
            for (k, &q) in body.unwrap_or(&[]).iter().enumerate().rev() {
                stack.push(Work::Piece(q));
                if k > 0 {
                    stack.push(Work::Text("|"));
                }
            }
        }
    }

    fn piece(&mut self, p: u32, stack: &mut Vec<Work>) -> Result<(), Error> {
        self.spend(1)?;
        match self.pieces.get(p) {
            Piece::Empty => {}
            Piece::Node(i) => stack.push(Work::Node(i, Prec::Concat)),
            Piece::AtLeastOne(i) => {
                let body = self.tape.only_child(i);
                if self.tape.get(i).bounds().1 == Some(1) {
                    stack.push(Work::Node(body, Prec::Concat));
                } else {
                    stack.push(Work::QuantAtLeastOne(i));
                    stack.push(Work::Node(body, Prec::Atom));
                }
            }
            Piece::Loop { .. } => self.piece_loop(p, stack),
            Piece::Group(i, inner) => {
                let node = *self.tape.get(i);
                self.open_group(&node);
                stack.push(Work::Text(")"));
                stack.push(Work::Piece(inner));
            }
            Piece::Concat(last) => {
                stack.push(Work::Unmark);
                let mut at = last;
                while let Some(&link) = self.pieces.links.get(at as usize) {
                    stack.push(Work::Promote);
                    stack.push(Work::Piece(link.piece));
                    stack.push(Work::Mark);
                    at = link.prev;
                }
                stack.push(Work::Mark);
            }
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
                self.range_quantifier(min, max);
            }
        }
        if !node.has(GREEDY) {
            self.out.push('?');
        }
        if grouped {
            self.out.push(')');
        }
    }

    fn quantifier_at_least_one(&mut self, i: u32) {
        let node = *self.tape.get(i);
        match node.bounds().1 {
            None => self.out.push('+'),
            max => self.range_quantifier(1, max),
        }
        if !node.has(GREEDY) {
            self.out.push('?');
        }
    }

    fn range_quantifier(&mut self, min: u32, max: Option<u32>) {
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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Width {
    Empty,
    Fixed,
    Variable,
}

impl Width {
    fn of(props: u8) -> Width {
        if props & EMPTY != 0 {
            Width::Empty
        } else if props & FIXED != 0 {
            Width::Fixed
        } else {
            Width::Variable
        }
    }
}

#[derive(Clone, Copy)]
enum Piece {
    Empty,
    Node(u32),
    AtLeastOne(u32),
    Loop {
        start: u32,
        end: u32,
        greedy: bool,
        plus: bool,
    },
    Group(u32, u32),
    Concat(u32),
}

#[derive(Clone, Copy)]
struct Link {
    prev: u32,
    piece: u32,
    width: Width,
}

#[derive(Default)]
struct Pieces {
    items: Vec<(Piece, Width)>,
    links: Vec<Link>,
    loops: Vec<u32>,
}

impl Pieces {
    fn add(&mut self, piece: Piece, width: Width) -> u32 {
        self.items.push((piece, width));
        self.items.len() as u32 - 1
    }

    fn get(&self, p: u32) -> Piece {
        debug_assert!((p as usize) < self.items.len());
        self.items.get(p as usize).map_or(Piece::Empty, |x| x.0)
    }

    fn is_empty(&self, p: u32) -> bool {
        self.width(p) == Width::Empty
    }

    fn width(&self, p: u32) -> Width {
        self.items.get(p as usize).map_or(Width::Empty, |x| x.1)
    }

    fn chain_width(&self, last: u32) -> Width {
        self.links
            .get(last as usize)
            .map_or(Width::Empty, |l| l.width)
    }

    fn link(&mut self, prev: u32, piece: u32) -> u32 {
        let width = self.chain_width(prev).max(self.width(piece));
        self.links.push(Link { prev, piece, width });
        self.links.len() as u32 - 1
    }

    fn concats(&mut self, chains: Vec<u32>) -> Vec<u32> {
        let mut out = Vec::with_capacity(chains.len());
        for last in chains {
            let width = self.chain_width(last);
            out.push(self.add(Piece::Concat(last), width));
        }
        out
    }
}

fn reverse_from(stack: &mut [Work], at: usize) {
    if let Some(steps) = stack.get_mut(at..) {
        steps.reverse();
    }
}

impl Emitter<'_> {
    // Upstream can leave the loop mid-iteration if the rest of the body prefers empty; JS can't.
    fn check_tail(&self, body: u32) -> Result<(), Error> {
        let tape = self.tape;
        let mut stack = vec![(body, false)];
        while let Some((i, consumed)) = stack.pop() {
            if consumed && !self.props.has(i, EMPTY_LAST) {
                return self.fill_err(ErrorCode::RepeatEmptyOrder);
            }
            let node = tape.get(i);
            match node.kind {
                NodeKind::Capture | NodeKind::NonCapturing | NodeKind::Alternate => {
                    for c in tape.children_rev(i) {
                        stack.push((c, consumed));
                    }
                }
                NodeKind::Concat => {
                    let mut first = NONE;
                    for c in tape.children_rev(i) {
                        if !self.props.has(c, EMPTY) {
                            first = c;
                        }
                    }
                    for c in tape.children_rev(i) {
                        stack.push((c, consumed || c > first));
                    }
                }
                NodeKind::ZeroOrOne
                | NodeKind::ZeroOrMore
                | NodeKind::OneOrMore
                | NodeKind::Range => {
                    let (min, max) = node.bounds();
                    if max.is_none() && min == 0 && !node.has(GREEDY) {
                        return self.fill_err(ErrorCode::RepeatEmptyOrder);
                    }
                    let inner = tape.only_child(i);
                    let again = max != Some(1) && !self.props.has(inner, EMPTY);
                    stack.push((inner, consumed || again));
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn split(&mut self, i: u32) -> Result<Vec<u32>, Error> {
        self.spend(1)?;
        let tape = self.tape;
        let node = *tape.get(i);
        let props = self.props.get(i);
        if props & NULLABLE == 0 || props & EMPTY != 0 {
            let width = Width::of(props);
            return Ok(vec![self.pieces.add(Piece::Node(i), width)]);
        }
        match node.kind {
            NodeKind::Capture | NodeKind::NonCapturing => {
                let mut out = self.split(tape.only_child(i))?;
                for p in &mut out {
                    let width = self.pieces.width(*p);
                    *p = self.pieces.add(Piece::Group(i, *p), width);
                }
                Ok(out)
            }
            NodeKind::Concat | NodeKind::Alternate => {
                let mut children: Vec<u32> = tape.children_rev(i).collect();
                children.reverse();
                if node.kind == NodeKind::Alternate {
                    let mut out = Vec::new();
                    for c in children {
                        out.append(&mut self.split(c)?);
                    }
                    return Ok(out);
                }
                let mut acc = vec![NONE];
                for c in children {
                    let next = self.split(c)?;
                    acc = self.distribute(&acc, &next)?;
                }
                Ok(self.pieces.concats(acc))
            }
            _ => self.split_repeat(i, &node),
        }
    }

    // `Xp|Xq` only keeps the preference order of `X(p|q)` if every match of `X` has the same width.
    fn distribute(&mut self, acc: &[u32], next: &[u32]) -> Result<Vec<u32>, Error> {
        if next.len() > 1
            && acc
                .iter()
                .any(|&x| self.pieces.chain_width(x) == Width::Variable)
        {
            return self.fill_err(ErrorCode::RepeatVariableWidth);
        }
        self.spend(acc.len().saturating_mul(next.len()))?;
        let mut out = Vec::with_capacity(acc.len() * next.len());
        for &prefix in acc {
            for &p in next {
                out.push(self.pieces.link(prefix, p));
            }
        }
        Ok(out)
    }

    fn split_repeat(&mut self, i: u32, node: &Node) -> Result<Vec<u32>, Error> {
        let body = self.tape.only_child(i);
        let greedy = node.has(GREEDY);
        let (min, max) = node.bounds();
        if !self.props.has(body, NULLABLE) {
            let width = match max {
                Some(1) => Width::of(self.props.get(body)),
                _ => Width::Variable,
            };
            let mut out = vec![self.pieces.add(Piece::AtLeastOne(i), width)];
            self.add_empty(&mut out, greedy);
            return Ok(out);
        }
        let pieces = self.split(body)?;
        let (copies, tail) = match max {
            Some(max) => {
                let mut tail = vec![self.pieces.add(Piece::Empty, Width::Empty)];
                for _ in min..max {
                    let acc = self.distribute(&[NONE], &pieces)?;
                    let acc = self.distribute(&acc, &tail)?;
                    tail = self.pieces.concats(acc);
                    self.add_empty(&mut tail, greedy);
                }
                (min, tail)
            }
            None => {
                self.check_tail(body)?;
                let factored = self.consuming_run_unbroken(&pieces);
                let tail = self.loop_over(&pieces, greedy, factored);
                let mut looped = false;
                let mut out = Vec::new();
                for &p in &pieces {
                    if self.pieces.is_empty(p) {
                        out.push(p);
                    } else if !factored {
                        let first = self.pieces.link(NONE, p);
                        let last = self.pieces.link(first, tail);
                        out.push(self.pieces.add(Piece::Concat(last), Width::Variable));
                    } else if !looped {
                        looped = true;
                        out.push(tail);
                    }
                }
                if min == 0 {
                    self.add_empty(&mut out, greedy);
                }
                if min < 2 {
                    return Ok(out);
                }
                (min - 1, out)
            }
        };
        let mut acc = vec![NONE];
        for _ in 0..copies {
            acc = self.distribute(&acc, &pieces)?;
        }
        let acc = self.distribute(&acc, &tail)?;
        Ok(self.pieces.concats(acc))
    }

    fn add_empty(&mut self, out: &mut Vec<u32>, greedy: bool) {
        let empty = self.pieces.add(Piece::Empty, Width::Empty);
        out.insert(if greedy { out.len() } else { 0 }, empty);
    }

    fn loop_over(&mut self, pieces: &[u32], greedy: bool, plus: bool) -> u32 {
        let start = self.pieces.loops.len() as u32;
        for &p in pieces {
            if !self.pieces.is_empty(p) {
                self.pieces.loops.push(p);
            }
        }
        let end = self.pieces.loops.len() as u32;
        self.pieces.add(
            Piece::Loop {
                start,
                end,
                greedy,
                plus,
            },
            Width::Variable,
        )
    }

    fn consuming_run_unbroken(&self, pieces: &[u32]) -> bool {
        let mut runs = 0;
        let mut inside = false;
        for &p in pieces {
            let consuming = !self.pieces.is_empty(p);
            if consuming && !inside {
                runs += 1;
            }
            inside = consuming;
        }
        runs < 2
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
