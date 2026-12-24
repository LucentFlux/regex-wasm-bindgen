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

/// How many pieces, and how many unrolled copies of a body, one repetition may
/// expand into before the fill is refused.
///
/// Both blow-ups are real: distributing a concatenation over its factors'
/// pieces is a cross product, and `E{0,m}` unrolls into `m` copies, so nesting
/// two of them multiplies. The allowance is per outermost repetition and is
/// shared by everything nested inside it, which bounds the emitted program at
/// `FILL_BUDGET` times the pattern rather than exponentially in it. It is fixed:
/// the builder's `size_limit` is ignored on this backend and does not move it.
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
    /// One alternative of a filled repetition's body.
    Piece(u32),
    /// The same for a [`Piece::Loop`], without charging the budget for the loop
    /// itself.
    Loop(u32),
    /// The quantifier of a [`Piece::AtLeastOne`].
    QuantAtLeastOne(u32),
    /// Remembers where in `caps` the next run of capture records begins.
    Mark,
    /// Closes the latest `Mark`, moving the records since it in front of the
    /// ones since the `Mark` before -- see [`Emitter::promote`].
    Promote,
    /// Closes the latest `Mark`, leaving the records where they are.
    Unmark,
    /// The end of a rewritten repetition; the payload is the one around it.
    EndFill(u32),
}

/// "No such index", for the `u32` links below.
const NONE: u32 = u32::MAX;

struct Emitter<'a> {
    pattern: &'a str,
    opts: &'a Options,
    tape: &'a Tape,
    props: &'a Props,
    case_mode: CaseMode,
    out: String,
    /// `(Rust group, JS group)` for every capturing parenthesis emitted, in
    /// *priority* order rather than emission order -- see [`Emitter::promote`].
    caps: Vec<(u32, u32)>,
    /// The next JS group number. JS numbers by opening parenthesis and emission
    /// is strictly left to right, so this is bumped exactly where a `(` goes
    /// out.
    next_js: u32,
    /// The open `Work::Mark`s, as offsets into `caps`.
    marks: Vec<usize>,
    /// How much more the fill may emit. Charged per unrolled copy and per piece
    /// that reaches the output, so a nest of rewrites cannot multiply its way
    /// past it.
    budget: usize,
    /// The innermost repetition being rewritten, or `NONE`. The budget is
    /// charged to the outermost one rather than reset by every nested rewrite,
    /// and its error names the innermost.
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

    // ---------------------------------------------------------------- groups

    /// Writes a group's opening parenthesis, claiming a JS group number for a
    /// capturing one.
    ///
    /// Named groups are emitted unnamed on purpose: JS identifier rules are
    /// narrower than Rust's, and the name -> index map lives Rust-side anyway
    /// (DESIGN.md 7.3).
    fn open_group(&mut self, node: &Node) {
        if node.kind == NodeKind::Capture {
            self.caps.push((node.a, self.next_js));
            self.next_js += 1;
            self.out.push('(');
        } else {
            self.out.push_str("(?:");
        }
    }

    /// Moves the capture records emitted since the latest mark in front of
    /// those emitted between it and the mark before.
    ///
    /// Priority order and emission order are the same everywhere except where a
    /// rewrite emits the *same* subtree more than once: there the later copy is
    /// the one upstream's last iteration would have written, so it has to come
    /// first. Callers emit copy after copy and promote each one over what is
    /// already there, which reverses the run without buffering it.
    fn promote(&mut self) {
        debug_assert!(self.marks.len() >= 2);
        let mid = self.marks.pop().unwrap_or(0);
        let start = self.marks.last().copied().unwrap_or(0);
        if let Some(run) = self.caps.get_mut(start..) {
            run.rotate_left(mid - start);
        }
    }

    // ------------------------------------------------------------ repetition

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

    /// Emits a repetition, rewriting it when its body can match the empty
    /// string.
    ///
    /// `regex` (like Perl) lets an empty iteration happen and ends the loop
    /// there, keeping whatever that iteration captured; JavaScript treats an
    /// empty iteration as a *failure* and backtracks into the body's other
    /// alternatives. The two are reconciled structurally, by never handing
    /// JavaScript a quantifier whose body can match empty:
    ///
    /// * a bounded `E{n,m}` unrolls into copies, with each optional copy spelled
    ///   as an *alternation* (`(?:E rest|)`) -- JS's empty-iteration check
    ///   applies to quantifier iterations only, never to alternation, and
    ///   unrolling is how upstream compiles `{n,m}` anyway;
    /// * an unbounded `E*`/`E+`/`E{n,}` is split into pieces that each either
    ///   never match empty or only match empty, and rebuilt so that the empty
    ///   ones end the loop instead of iterating in it ([`Emitter::fill`]).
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
        // A greedy `E?` whose body can never fail is just `E`: the
        // zero-iteration branch is only ever reached after `E`'s own empty path
        // has already failed the continuation at the same position, so it can
        // never succeed where `E` did not. Emitting it as `E` keeps JavaScript
        // from discarding the iteration's captures (DESIGN.md 5.3).
        if min == 0 && max == Some(1) && node.has(GREEDY) && props & SUCCEEDS != 0 {
            stack.push(Work::Node(body, prec));
            return Ok(());
        }
        // These leave the quantifier alone.
        //
        // * a non-nullable body never reaches JS's empty-iteration check;
        // * an exact count expands to a concatenation on both sides, so every
        //   iteration is mandatory and the check is again unreachable;
        // * a body that is always zero-width and captures nothing (`(?:\b)*`)
        //   makes an abandoned iteration indistinguishable from a kept one.
        if props & NULLABLE == 0 || max == Some(min) || props & (EMPTY | CAPTURES) == EMPTY {
            // `x{0}{0}` is legal in Rust and "Nothing to repeat" in JS.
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
        // The rewrites push their steps in reading order; the stack wants them
        // the other way round.
        let at = stack.len();
        match max {
            Some(max) => self.unroll(body, node.has(GREEDY), min, max, stack)?,
            None => self.fill(body, node.has(GREEDY), min, stack)?,
        }
        stack.push(Work::EndFill(outer));
        reverse_from(stack, at);
        Ok(())
    }

    /// `E{n,m}` as `n` mandatory copies followed by `m - n` alternation-encoded
    /// optional ones, which is how upstream compiles it.
    ///
    /// `(?:E(?:E|)|)` rather than `E{0,2}`: the copies are alternatives, so
    /// JavaScript's empty-iteration check never applies, and the preference
    /// order of alternation backtracking is identical in both languages. A
    /// group set by several copies resolves to the deepest one, which is the
    /// iteration upstream would have written last.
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

    /// An unbounded repetition whose body can match the empty string.
    ///
    /// `E{n,}` is `n - 1` mandatory copies followed by the `E+` form, again
    /// mirroring upstream's compilation.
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

    /// The alternation a filled unbounded repetition becomes:
    ///
    /// ```text
    /// (?: p1 T | p2 | p3 T | ... [| ] )      T = (?:nonempty pieces)*
    /// ```
    ///
    /// -- one branch per piece, in the body's own preference order, with the
    /// nonempty ones followed by a loop over the nonempty pieces and the empty
    /// ones falling straight through to whatever comes after the repetition.
    ///
    /// That is a direct reading of what upstream's ε-closure does. Entering the
    /// loop, it walks the body's alternatives in preference order; one that
    /// matches empty arrives at the loop head having consumed nothing, and the
    /// loop head's way back into the body is a state this closure has already
    /// visited -- so the only way on is out, and an empty *first* iteration
    /// ends the loop keeping whatever it captured. That is the head of the
    /// alternation.
    ///
    /// After an iteration has consumed something, finishing the body reaches
    /// the loop head again, and now re-entering the body is what the closure
    /// tries first. Any empty alternative of the re-entered body leads straight
    /// back to that loop head, which is *this* time already visited, so it
    /// dies: from the second iteration on, only the consuming alternatives can
    /// iterate and the loop leaves when they run out. That is `T`.
    ///
    /// When the nonempty pieces are consecutive -- which they are for nearly
    /// every real pattern -- the branches sharing `T` are factored back
    /// together into a single `(?:...)+`, so the body is emitted once instead
    /// of once per branch.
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
        // A lazy `E*?` tries zero iterations before anything else; a greedy one
        // tries them last.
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
                // The tail is the later iterations, so its copy of a group is
                // the one upstream would have written last.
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

    /// `(?:n1|...|nj)+` (or `*`) over a [`Piece::Loop`]'s body.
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
                    // `E?` with its minimum raised is just `E`.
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
                // The factors can be copies of one unrolled body, in which case
                // the later copy is the one upstream wrote last.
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

    /// The quantifier of `i`, whose minimum is zero, with that minimum raised.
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

// A *piece* is one alternative of a subexpression, split far enough that it is
// pure: either it can never match the empty string, or every match of it is
// empty. Splitting stops as soon as that holds, so `ab`, `a+` and `(?:\b|$)`
// are each a single piece and only genuinely mixed subexpressions cost
// anything.
//
// `split(E)` is ordered: `E` is equivalent to its pieces alternated, with the
// same preference order. That is what lets a repetition be rebuilt out of them.
//
// Pieces follow the tape's example: they are `Copy`, they live in one arena,
// and they name each other -- and the tape nodes they stand for -- by index. A
// piece that several alternatives share is therefore stored once.

/// How far matches of a piece can reach. Ordered, so that a chain of factors is
/// as loose as its loosest one.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Width {
    /// Every match is empty.
    Empty,
    /// Every match spans the same number of characters, not zero.
    Fixed,
    /// Matches can differ in length.
    Variable,
}

impl Width {
    /// The width of a node with these `analyze` properties.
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

/// One alternative of a repetition body.
#[derive(Clone, Copy)]
enum Piece {
    /// Matches the empty string unconditionally.
    Empty,
    /// A tape node, emitted by the ordinary path.
    Node(u32),
    /// A repetition node with its minimum raised to one, so this piece cannot
    /// match empty. Its own greediness is kept: the piece is still that
    /// quantifier, however the loop it ends up in is quantified.
    AtLeastOne(u32),
    /// The `(?:...)+` or `(?:...)*` the nonempty pieces of a filled repetition
    /// become: `start..end` of [`Pieces::loops`].
    Loop {
        start: u32,
        end: u32,
        greedy: bool,
        plus: bool,
    },
    /// A group node, around one piece of its body.
    Group(u32, u32),
    /// The last [`Link`] of a chain of factors.
    Concat(u32),
}

/// One factor of a [`Piece::Concat`], linked to the one on its left. Chains
/// share their prefixes, which is what makes distributing one factor over many
/// alternatives cheap, and right to left is the order the work stack wants.
#[derive(Clone, Copy)]
struct Link {
    /// The factor to the left, or `NONE`.
    prev: u32,
    piece: u32,
    /// The combined width of every factor up to and including this one.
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

    /// Every match of this piece is empty.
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

    /// Closes factor chains off into pieces.
    fn concats(&mut self, chains: Vec<u32>) -> Vec<u32> {
        let mut out = Vec::with_capacity(chains.len());
        for last in chains {
            let width = self.chain_width(last);
            out.push(self.add(Piece::Concat(last), width));
        }
        out
    }
}

/// Reverses everything pushed since the stack was `at` long.
fn reverse_from(stack: &mut [Work], at: usize) {
    if let Some(steps) = stack.get_mut(at..) {
        steps.reverse();
    }
}

impl Emitter<'_> {
    /// Refuses the shapes the branch-and-tail rewrite cannot reproduce. Both
    /// come from the same place: an iteration that is *part way* through the
    /// body when the loop's fate is decided.
    ///
    /// The tail loop assumes that once an iteration has consumed something, the
    /// only way on is another nonempty alternative, and that leaving the loop
    /// is what happens when they all fail. Upstream agrees -- unless the
    /// unfinished iteration can itself reach the end of the body through an
    /// alternative it prefers to a consuming one. Then upstream offers the exit
    /// at that point, ahead of the consuming alternative, and a plain
    /// quantifier has nowhere to put it: `(?:a*b*?)*` over "ab" matches "a"
    /// upstream and would match "ab" here.
    ///
    /// So: anything that can be reached after consuming must prefer its empty
    /// alternatives last (`analyze::EMPTY_LAST`). The `bool` on the stack tracks
    /// that. The repetition arm adds the mirror-image case.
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
                    // A factor comes after something that consumed when any
                    // factor to its left can. Right to left, so find the
                    // leftmost of those first.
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
                    // An unbounded lazy quantifier is the same problem reached
                    // from the other side. It compiles to a loop, an iteration
                    // of the *outer* repetition can end inside that loop, and
                    // upstream then refuses to re-enter the body through a
                    // state it has already visited -- so the inner loop grows
                    // the iteration it is already in rather than starting a new
                    // one. Preferring fewer characters first, that is
                    // observable: `(?:\w*?|x)+?` over "abc" leaves a group
                    // inside it spanning all three characters upstream and only
                    // the last one here. (A greedy loop takes the longest
                    // iteration first, so the split it would disagree about is
                    // only ever reached after a shorter total has already
                    // failed.)
                    if max.is_none() && min == 0 && !node.has(GREEDY) {
                        return self.fill_err(ErrorCode::RepeatEmptyOrder);
                    }
                    // A repetition that can run twice puts its own body after
                    // something that consumed.
                    let inner = tape.only_child(i);
                    let again = max != Some(1) && !self.props.has(inner, EMPTY);
                    stack.push((inner, consumed || again));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The ordered pieces of the subexpression `i`.
    ///
    /// Recursive, unlike the rest of the emitter, but every call is charged to
    /// the budget -- so `FILL_BUDGET` bounds the depth, whatever the pattern's
    /// nesting.
    fn split(&mut self, i: u32) -> Result<Vec<u32>, Error> {
        self.spend(1)?;
        let tape = self.tape;
        let node = *tape.get(i);
        let props = self.props.get(i);
        // Already pure: no split can make it purer, and this is where the
        // recursion stops for every subexpression that is not itself mixed.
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
                // The leftmost factor's choice of piece is the outermost one,
                // as it is for backtracking. `distribute` refuses the cases
                // where a choice made *inside* a piece would matter too.
                let mut acc = vec![NONE];
                for c in children {
                    let next = self.split(c)?;
                    acc = self.distribute(&acc, &next)?;
                }
                Ok(self.pieces.concats(acc))
            }
            // Everything but a repetition is either non-nullable or always
            // empty, and was returned whole above.
            _ => self.split_repeat(i, &node),
        }
    }

    /// Every chain in `acc` extended by every piece in `next`.
    ///
    /// `X(p|q)` tries both `p` and `q` before `X` backtracks, while `Xp|Xq`
    /// tries every way of matching `X` with `p` before it tries `q` at all. The
    /// two agree when every match of `X` ends in the same place: what follows
    /// then succeeds or fails the same way whichever of them came before it, so
    /// only the first is ever used. A fixed width guarantees that; anything
    /// else is refused, because `(?:.*a*)+` really does match differently once
    /// split.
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
            // `min` is zero here: a non-nullable body with a positive minimum
            // makes the whole repetition non-nullable, which never gets split.
            // `E?` with its minimum raised is just `E`; any other maximum leaves
            // the count open.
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
            // The unrolled form, distributed. Exponential in `max - min`, which
            // is what the budget is for.
            Some(max) => {
                // The optional copies, built innermost first: each wraps the
                // last in `(?: E rest | )`.
                let mut tail = vec![self.pieces.add(Piece::Empty, Width::Empty)];
                for _ in min..max {
                    let acc = self.distribute(&[NONE], &pieces)?;
                    let acc = self.distribute(&acc, &tail)?;
                    tail = self.pieces.concats(acc);
                    self.add_empty(&mut tail, greedy);
                }
                (min, tail)
            }
            // The filled form's own pieces: the branches of the alternation
            // `fill_alternation` emits.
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
                // `E{n,}` is `n - 1` mandatory copies then the `E+` form.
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

    /// Adds the zero-iterations alternative: last when greedy, first when lazy.
    fn add_empty(&mut self, out: &mut Vec<u32>, greedy: bool) {
        let empty = self.pieces.add(Piece::Empty, Width::Empty);
        out.insert(if greedy { out.len() } else { 0 }, empty);
    }

    /// The loop over the nonempty pieces of `pieces`.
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

    /// Are the nonempty pieces consecutive?
    ///
    /// When they are -- which is so for nearly every real pattern -- the
    /// branches that would each carry a copy of the tail loop are adjacent, so
    /// they can be factored back into one `(?:...)+` and the body is emitted
    /// once instead of once per branch.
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
