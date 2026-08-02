//! Hand-rolled parser for the `regex 1.11` pattern grammar.
//!
//! It exists so the web build never pulls in `regex-syntax` (DESIGN.md 1, goal
//! 5). It is deliberately shaped to accept and reject exactly what upstream
//! accepts and rejects -- `tests/parse_agreement.rs` pins that against the real
//! crate on native.
//!
//! Inline flags are resolved here rather than kept in the tree: `(?i)` mutates
//! the flag set for the remainder of the enclosing group (later alternation
//! branches included, matching upstream), and every node records the effective
//! flags at its position.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::syntax::ast::*;
use crate::syntax::error::Error;

pub struct Parsed {
    pub ast: Ast,
    /// Indexed by capture-group number; slot 0 is the implicit whole-match
    /// group and is always `None`.
    pub capture_names: Vec<Option<String>>,
}

pub fn parse(pattern: &str, opts: &Options) -> Result<Parsed, Error> {
    Parser::new(pattern, opts).parse()
}

/// The primitive an escape sequence denotes, before we know whether we are
/// inside a character class (where assertions are illegal).
enum Prim {
    Literal(char),
    /// `\xHH`: upstream reads this as a raw byte, not a character.
    ByteLiteral(char),
    Perl {
        kind: PerlKind,
        negated: bool,
    },
    Prop(Prop),
    Assertion(AssertionKind),
}

struct Parser<'p> {
    pattern: &'p str,
    chars: Vec<(usize, char)>,
    pos: usize,
    opts: Options,
    capture_index: u32,
    capture_names: Vec<Option<String>>,
    depth: u32,
}

impl<'p> Parser<'p> {
    fn new(pattern: &'p str, opts: &Options) -> Parser<'p> {
        Parser {
            pattern,
            chars: pattern.char_indices().collect(),
            pos: 0,
            opts: opts.clone(),
            capture_index: 0,
            capture_names: vec![None],
            depth: 0,
        }
    }

    // ---------------------------------------------------------------- cursor

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).map(|&(_, c)| c)
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).map(|&(_, c)| c)
    }

    /// Byte offset of the cursor (end of pattern at EOF).
    fn offset(&self) -> usize {
        self.chars
            .get(self.pos)
            .map(|&(o, _)| o)
            .unwrap_or(self.pattern.len())
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn eat(&mut self, want: char) -> bool {
        if self.peek() == Some(want) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn span_from(&self, start: usize) -> Span {
        Span::new(start, self.offset())
    }

    fn span_here(&self) -> Span {
        let start = self.offset();
        let end = self
            .chars
            .get(self.pos)
            .map(|&(o, c)| o + c.len_utf8())
            .unwrap_or(self.pattern.len());
        Span::new(start, end)
    }

    /// `x` mode: whitespace and `#` comments are ignored, inside character
    /// classes as well as outside them (upstream does the same).
    fn skip_space(&mut self, flags: &Flags) {
        if !flags.ignore_whitespace {
            return;
        }
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += 1;
            } else if c == '#' {
                self.pos += 1;
                while let Some(c) = self.bump() {
                    if c == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    // ---------------------------------------------------------------- errors

    fn err<T>(&self, span: Span, msg: impl Into<String>) -> Result<T, Error> {
        Err(Error::syntax(self.pattern, span, msg))
    }

    fn enter(&mut self, span: Span) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > self.opts.nest_limit {
            return self.err(
                span,
                alloc::format!(
                    "exceeded the maximum nesting depth ({})",
                    self.opts.nest_limit
                ),
            );
        }
        Ok(())
    }

    // ----------------------------------------------------------------- entry

    fn parse(mut self) -> Result<Parsed, Error> {
        let mut flags = self.opts.flags;
        let ast = self.parse_alternate(&mut flags)?;
        if self.peek().is_some() {
            // The only way to stop early is an unmatched `)`.
            return self.err(self.span_here(), "unopened group");
        }
        Ok(Parsed {
            ast,
            capture_names: self.capture_names,
        })
    }

    fn parse_alternate(&mut self, flags: &mut Flags) -> Result<Ast, Error> {
        let mut branches = Vec::new();
        loop {
            branches.push(self.parse_concat(flags)?);
            if !self.eat('|') {
                break;
            }
        }
        Ok(if branches.len() == 1 {
            branches.pop().unwrap()
        } else {
            Ast::Alternate(branches)
        })
    }

    fn parse_concat(&mut self, flags: &mut Flags) -> Result<Ast, Error> {
        let mut items: Vec<Ast> = Vec::new();
        loop {
            self.skip_space(flags);
            let c = match self.peek() {
                None => break,
                Some(c) => c,
            };
            match c {
                '|' | ')' => break,
                '*' | '+' | '?' => {
                    return self.err(self.span_here(), "repetition operator missing expression")
                }
                // A `{` reaching the top of this loop has nothing before it to
                // repeat -- `parse_repeat_suffix` would have eaten it
                // otherwise. Upstream treats that as an error rather than as a
                // literal brace, and so does a bare `(?i){2}`.
                '{' => return self.err(self.span_here(), "repetition operator missing expression"),
                _ => {}
            }
            let start = self.offset();
            match self.parse_atom(flags)? {
                // A bare `(?i)` directive contributes no node; it has already
                // rewritten `flags` for everything that follows.
                None => continue,
                Some(ast) => {
                    let ast = self.parse_repeat_suffix(ast, start, flags)?;
                    items.push(ast);
                }
            }
        }
        Ok(match items.len() {
            0 => Ast::Empty,
            1 => items.pop().unwrap(),
            _ => Ast::Concat(items),
        })
    }

    // ------------------------------------------------------------ repetition

    /// Stacked quantifiers (`a`, then `?`, then `?`, ...) nest just like groups
    /// do, so each one spends a level of the nesting budget. Without this,
    /// `a` followed by thousands of `?`s is accepted where upstream rejects it,
    /// and the deep `Ast` chain then overflows the stack in the recursive
    /// analyze/emit/`Drop` passes -- an unrecoverable trap in wasm, reachable
    /// from an attacker-controlled pattern.
    fn parse_repeat_suffix(&mut self, ast: Ast, start: usize, flags: &Flags) -> Result<Ast, Error> {
        let base = self.depth;
        let out = self.parse_repeat_chain(ast, start, flags);
        // The chain ends with this atom, so release its levels before the next
        // one: `a*b*c*` is three atoms side by side, not three levels deep.
        self.depth = base;
        out
    }

    fn parse_repeat_chain(
        &mut self,
        mut ast: Ast,
        start: usize,
        flags: &Flags,
    ) -> Result<Ast, Error> {
        loop {
            self.skip_space(flags);
            let kind = match self.peek() {
                Some('?') => RepeatKind::ZeroOrOne,
                Some('*') => RepeatKind::ZeroOrMore,
                Some('+') => RepeatKind::OneOrMore,
                Some('{') => {
                    self.enter(self.span_here())?;
                    ast = self.parse_counted_repetition(ast, flags)?;
                    continue;
                }
                _ => break,
            };
            self.enter(self.span_here())?;
            self.bump();
            let greedy = self.parse_greedy(flags);
            ast = Ast::Repeat(Repeat {
                kind,
                greedy,
                ast: Box::new(ast),
                span: self.span_from(start),
            });
        }
        Ok(ast)
    }

    /// `?` after a quantifier makes it lazy; `(?U)` swaps the default.
    fn parse_greedy(&mut self, flags: &Flags) -> bool {
        self.skip_space(flags);
        let mut greedy = true;
        if self.peek() == Some('?') {
            self.bump();
            greedy = false;
        }
        if flags.swap_greed {
            greedy = !greedy;
        }
        greedy
    }

    fn parse_counted_repetition(&mut self, ast: Ast, flags: &Flags) -> Result<Ast, Error> {
        let start = self.offset();
        debug_assert_eq!(self.peek(), Some('{'));
        if matches!(ast, Ast::Empty) {
            return self.err(self.span_here(), "repetition operator missing expression");
        }
        self.bump();
        self.skip_space(flags);
        let min = self.parse_decimal(flags, start)?;
        self.skip_space(flags);
        let kind = if self.eat(',') {
            self.skip_space(flags);
            if self.peek() == Some('}') {
                RepeatKind::Range {
                    min: self.require_decimal(min, start)?,
                    max: None,
                }
            } else {
                let max = self.parse_decimal(flags, start)?;
                RepeatKind::Range {
                    min: self.require_decimal(min, start)?,
                    max: Some(self.require_decimal(max, start)?),
                }
            }
        } else {
            let n = self.require_decimal(min, start)?;
            RepeatKind::Range {
                min: n,
                max: Some(n),
            }
        };
        self.skip_space(flags);
        if !self.eat('}') {
            return self.err(self.span_from(start), "unclosed counted repetition");
        }
        if let RepeatKind::Range {
            min,
            max: Some(max),
        } = kind
        {
            if min > max {
                return self.err(
                    self.span_from(start),
                    "invalid repetition count range, the start must be <= the end",
                );
            }
        }
        let greedy = self.parse_greedy(flags);
        Ok(Ast::Repeat(Repeat {
            kind,
            greedy,
            ast: Box::new(ast),
            span: self.span_from(start),
        }))
    }

    fn parse_decimal(&mut self, flags: &Flags, start: usize) -> Result<Option<u32>, Error> {
        let mut digits = String::new();
        loop {
            self.skip_space(flags);
            match self.peek() {
                Some(c) if c.is_ascii_digit() => {
                    digits.push(c);
                    self.bump();
                }
                None => return self.err(self.span_from(start), "unclosed counted repetition"),
                _ => break,
            }
        }
        if digits.is_empty() {
            return Ok(None);
        }
        match digits.parse::<u32>() {
            Ok(n) => Ok(Some(n)),
            Err(_) => self.err(self.span_from(start), "decimal literal is too large"),
        }
    }

    fn require_decimal(&self, value: Option<u32>, start: usize) -> Result<u32, Error> {
        match value {
            Some(n) => Ok(n),
            None => self.err(
                self.span_from(start),
                "repetition quantifier expects a valid decimal",
            ),
        }
    }

    // ------------------------------------------------------------------ atom

    fn parse_atom(&mut self, flags: &mut Flags) -> Result<Option<Ast>, Error> {
        let start = self.offset();
        let c = self.peek().expect("parse_atom at EOF");
        match c {
            '(' => self.parse_group(flags),
            '[' => {
                let set = self.parse_class(*flags)?;
                Ok(Some(Ast::Class(ClassNode {
                    set,
                    flags: *flags,
                    span: self.span_from(start),
                })))
            }
            '.' => {
                self.bump();
                Ok(Some(Ast::Dot(Dot {
                    flags: *flags,
                    span: self.span_from(start),
                })))
            }
            '^' => {
                self.bump();
                Ok(Some(Ast::Assertion(Assertion {
                    kind: AssertionKind::Caret,
                    flags: *flags,
                    span: self.span_from(start),
                })))
            }
            '$' => {
                self.bump();
                Ok(Some(Ast::Assertion(Assertion {
                    kind: AssertionKind::Dollar,
                    flags: *flags,
                    span: self.span_from(start),
                })))
            }
            '\\' => {
                let prim = self.parse_escape(flags)?;
                let span = self.span_from(start);
                let byte_escape = matches!(prim, Prim::ByteLiteral(_));
                Ok(Some(match prim {
                    Prim::Literal(ch) | Prim::ByteLiteral(ch) => Ast::Literal(Literal {
                        ch,
                        flags: *flags,
                        span,
                        byte_escape,
                    }),
                    Prim::Assertion(kind) => Ast::Assertion(Assertion {
                        kind,
                        flags: *flags,
                        span,
                    }),
                    Prim::Perl { kind, negated } => Ast::Class(ClassNode {
                        set: ClassSet {
                            negated: false,
                            kind: ClassSetKind::Union(vec![ClassItem::Perl { kind, negated }]),
                        },
                        flags: *flags,
                        span,
                    }),
                    Prim::Prop(prop) => Ast::Class(ClassNode {
                        set: ClassSet {
                            negated: false,
                            kind: ClassSetKind::Union(vec![ClassItem::Prop(prop)]),
                        },
                        flags: *flags,
                        span,
                    }),
                }))
            }
            _ => {
                self.bump();
                Ok(Some(Ast::Literal(Literal {
                    ch: c,
                    flags: *flags,
                    span: self.span_from(start),
                    byte_escape: false,
                })))
            }
        }
    }

    // ----------------------------------------------------------------- group

    fn parse_group(&mut self, outer_flags: &mut Flags) -> Result<Option<Ast>, Error> {
        let start = self.offset();
        self.bump(); // '('
        self.enter(self.span_from(start))?;
        let result = self.parse_group_body(outer_flags, start);
        self.depth -= 1;
        result
    }

    fn parse_group_body(
        &mut self,
        outer_flags: &mut Flags,
        start: usize,
    ) -> Result<Option<Ast>, Error> {
        if self.peek() != Some('?') {
            let index = self.next_capture(None, Span::new(start, start))?;
            let mut inner = *outer_flags;
            let ast = self.parse_alternate(&mut inner)?;
            self.expect_group_close(start)?;
            return Ok(Some(Ast::Group(Group {
                kind: GroupKind::Capture { index, name: None },
                ast: Box::new(ast),
                span: self.span_from(start),
            })));
        }
        self.bump(); // '?'
        match self.peek() {
            None => self.err(self.span_from(start), "unclosed group"),
            Some('=') | Some('!') => self.err(
                self.span_from(start),
                "look-around, including look-ahead and look-behind, is not supported",
            ),
            Some('P') => {
                self.bump();
                if self.peek() != Some('<') {
                    return self.err(self.span_here(), "unrecognized flag");
                }
                self.parse_named_group(outer_flags, start)
            }
            Some('<') if matches!(self.peek_at(1), Some('=') | Some('!')) => self.err(
                self.span_from(start),
                "look-around, including look-ahead and look-behind, is not supported",
            ),
            Some('<') => self.parse_named_group(outer_flags, start),
            _ => self.parse_flag_group(outer_flags, start),
        }
    }

    fn parse_named_group(
        &mut self,
        outer_flags: &mut Flags,
        start: usize,
    ) -> Result<Option<Ast>, Error> {
        debug_assert_eq!(self.peek(), Some('<'));
        self.bump();
        let name_start = self.offset();
        let mut name = String::new();
        loop {
            match self.peek() {
                None => return self.err(self.span_from(start), "unclosed capture group name"),
                Some('>') => {
                    self.bump();
                    break;
                }
                Some(c) => {
                    if !is_capture_char(c, name.is_empty()) {
                        return self.err(self.span_here(), "invalid capture group character");
                    }
                    name.push(c);
                    self.bump();
                }
            }
        }
        if name.is_empty() {
            return self.err(
                Span::new(name_start, self.offset()),
                "empty capture group name",
            );
        }
        let name_span = Span::new(name_start, self.offset());
        let index = self.next_capture(Some(name), name_span)?;
        let mut inner = *outer_flags;
        let ast = self.parse_alternate(&mut inner)?;
        self.expect_group_close(start)?;
        Ok(Some(Ast::Group(Group {
            kind: GroupKind::Capture {
                index,
                name: self.capture_names[index as usize].clone(),
            },
            ast: Box::new(ast),
            span: self.span_from(start),
        })))
    }

    /// `(?flags)` (a directive) or `(?flags:...)` / `(?:...)` (a scoped group).
    fn parse_flag_group(
        &mut self,
        outer_flags: &mut Flags,
        start: usize,
    ) -> Result<Option<Ast>, Error> {
        let mut flags = *outer_flags;
        let mut negating = false;
        let mut seen: Vec<char> = Vec::new();
        let mut negated_any = false;
        loop {
            let c = match self.peek() {
                None => return self.err(self.span_from(start), "unclosed group"),
                Some(c) => c,
            };
            match c {
                ':' | ')' => break,
                '-' => {
                    if negating {
                        return self.err(self.span_here(), "unrecognized flag");
                    }
                    negating = true;
                    negated_any = false;
                    self.bump();
                }
                _ => {
                    let slot: &mut bool = match c {
                        'i' => &mut flags.case_insensitive,
                        'm' => &mut flags.multi_line,
                        's' => &mut flags.dot_matches_new_line,
                        'U' => &mut flags.swap_greed,
                        'u' => &mut flags.unicode,
                        'x' => &mut flags.ignore_whitespace,
                        'R' => &mut flags.crlf,
                        _ => return self.err(self.span_here(), "unrecognized flag"),
                    };
                    if seen.contains(&c) {
                        return self.err(self.span_here(), "duplicate flag");
                    }
                    seen.push(c);
                    *slot = !negating;
                    negated_any = negated_any || negating;
                    self.bump();
                }
            }
        }
        if negating && !negated_any {
            return self.err(self.span_here(), "dangling flag negation operator");
        }
        if self.eat(')') {
            if seen.is_empty() {
                // `(?)` has nothing to say.
                return self.err(
                    self.span_from(start),
                    "repetition operator missing expression",
                );
            }
            *outer_flags = flags;
            return Ok(None);
        }
        debug_assert_eq!(self.peek(), Some(':'));
        self.bump();
        let mut inner = flags;
        let ast = self.parse_alternate(&mut inner)?;
        self.expect_group_close(start)?;
        Ok(Some(Ast::Group(Group {
            kind: GroupKind::NonCapturing,
            ast: Box::new(ast),
            span: self.span_from(start),
        })))
    }

    fn expect_group_close(&mut self, start: usize) -> Result<(), Error> {
        if !self.eat(')') {
            return self.err(self.span_from(start), "unclosed group");
        }
        Ok(())
    }

    fn next_capture(&mut self, name: Option<String>, span: Span) -> Result<u32, Error> {
        if let Some(ref n) = name {
            if self.capture_names.iter().flatten().any(|e| e == n) {
                return self.err(span, "duplicate capture group name");
            }
        }
        self.capture_index += 1;
        self.capture_names.push(name);
        Ok(self.capture_index)
    }

    // ---------------------------------------------------------------- escape

    fn parse_escape(&mut self, flags: &Flags) -> Result<Prim, Error> {
        let start = self.offset();
        debug_assert_eq!(self.peek(), Some('\\'));
        self.bump();
        let c = match self.peek() {
            None => return self.err(self.span_from(start), "incomplete escape sequence"),
            Some(c) => c,
        };
        match c {
            '0'..='9' => {
                if !self.opts.octal {
                    self.bump();
                    return self.err(self.span_from(start), "backreferences are not supported");
                }
                if c > '7' {
                    // With octal enabled `\8`/`\9` are not backreferences --
                    // they are simply not valid escapes, which is what upstream
                    // reports.
                    self.bump();
                    return self.err(self.span_from(start), "unrecognized escape sequence");
                }
                return Ok(Prim::Literal(self.parse_octal()));
            }
            'x' | 'u' | 'U' => {
                let (ch, byte_escape) = self.parse_hex(flags, start)?;
                return Ok(if byte_escape {
                    Prim::ByteLiteral(ch)
                } else {
                    Prim::Literal(ch)
                });
            }
            'p' | 'P' => return Ok(Prim::Prop(self.parse_prop(flags, start)?)),
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => {
                self.bump();
                let kind = match c.to_ascii_lowercase() {
                    'd' => PerlKind::Digit,
                    's' => PerlKind::Space,
                    _ => PerlKind::Word,
                };
                return Ok(Prim::Perl {
                    kind,
                    negated: c.is_ascii_uppercase(),
                });
            }
            _ => {}
        }
        self.bump();
        if is_meta_character(c) || is_escapeable_character(c) {
            return Ok(Prim::Literal(c));
        }
        Ok(match c {
            'a' => Prim::Literal('\x07'),
            'f' => Prim::Literal('\x0C'),
            't' => Prim::Literal('\t'),
            'n' => Prim::Literal('\n'),
            'r' => Prim::Literal('\r'),
            'v' => Prim::Literal('\x0B'),
            'A' => Prim::Assertion(AssertionKind::StartText),
            'z' => Prim::Assertion(AssertionKind::EndText),
            'B' => Prim::Assertion(AssertionKind::NotWordBoundary),
            '<' => Prim::Assertion(AssertionKind::WordStart),
            '>' => Prim::Assertion(AssertionKind::WordEnd),
            'b' => Prim::Assertion(self.parse_word_boundary(start)?),
            _ => return self.err(self.span_from(start), "unrecognized escape sequence"),
        })
    }

    /// `\b`, or one of `\b{start}`, `\b{end}`, `\b{start-half}`, `\b{end-half}`.
    ///
    /// `\b{5}` must stay a *repetition* of `\b`, so a brace whose contents do
    /// not look like a boundary name is left for the quantifier parser.
    fn parse_word_boundary(&mut self, start: usize) -> Result<AssertionKind, Error> {
        if self.peek() != Some('{') {
            return Ok(AssertionKind::WordBoundary);
        }
        // Only commit if the first byte inside could not begin a repetition.
        match self.peek_at(1) {
            Some(c) if c.is_ascii_alphabetic() => {}
            _ => return Ok(AssertionKind::WordBoundary),
        }
        let brace = self.pos;
        self.bump();
        let mut name = String::new();
        loop {
            match self.bump() {
                None => {
                    self.pos = brace;
                    return self.err(self.span_from(start), "unclosed word boundary assertion");
                }
                Some('}') => break,
                Some(c) => name.push(c),
            }
        }
        Ok(match name.as_str() {
            "start" => AssertionKind::WordStart,
            "end" => AssertionKind::WordEnd,
            "start-half" => AssertionKind::WordStartHalf,
            "end-half" => AssertionKind::WordEndHalf,
            _ => {
                return self.err(
                    self.span_from(start),
                    "invalid word boundary assertion; expected one of \
                     start, end, start-half or end-half",
                )
            }
        })
    }

    fn parse_octal(&mut self) -> char {
        let mut value: u32 = 0;
        let mut digits = 0;
        while digits < 3 {
            match self.peek() {
                Some(c) if ('0'..='7').contains(&c) => {
                    value = value * 8 + c.to_digit(8).unwrap();
                    self.bump();
                    digits += 1;
                }
                _ => break,
            }
        }
        // At most 0o777, always a valid scalar value.
        char::from_u32(value).expect("octal escape is always <= 0o777")
    }

    /// Returns the character, plus whether it was written in the fixed
    /// two-digit `\xHH` form that upstream treats as a raw byte.
    fn parse_hex(&mut self, flags: &Flags, start: usize) -> Result<(char, bool), Error> {
        let kind = self.bump().expect("hex escape introducer");
        self.skip_space(flags);
        let digits = match kind {
            'x' => 2,
            'u' => 4,
            _ => 8,
        };
        let mut value: u32 = 0;
        let mut byte_escape = false;
        if self.peek() == Some('{') {
            self.bump();
            let mut any = false;
            loop {
                self.skip_space(flags);
                match self.peek() {
                    None => return self.err(self.span_from(start), "incomplete escape sequence"),
                    Some('}') => {
                        self.bump();
                        break;
                    }
                    Some(c) => match c.to_digit(16) {
                        None => {
                            return self.err(self.span_here(), "invalid hexadecimal digit");
                        }
                        Some(d) => {
                            value = match value.checked_mul(16).and_then(|v| v.checked_add(d)) {
                                Some(v) => v,
                                None => {
                                    return self.err(
                                        self.span_from(start),
                                        "hexadecimal literal is too large",
                                    )
                                }
                            };
                            any = true;
                            self.bump();
                        }
                    },
                }
            }
            if !any {
                return self.err(self.span_from(start), "hexadecimal literal empty");
            }
        } else {
            byte_escape = kind == 'x';
            for i in 0..digits {
                if i > 0 {
                    self.skip_space(flags);
                }
                match self.peek().and_then(|c| c.to_digit(16)) {
                    None if self.peek().is_none() => {
                        return self.err(self.span_from(start), "incomplete escape sequence")
                    }
                    None => return self.err(self.span_here(), "invalid hexadecimal digit"),
                    Some(d) => {
                        value = value * 16 + d;
                        self.bump();
                    }
                }
            }
        }
        match char::from_u32(value) {
            Some(c) => Ok((c, byte_escape)),
            None => self.err(
                self.span_from(start),
                "hexadecimal escape is not a valid Unicode scalar value",
            ),
        }
    }

    fn parse_prop(&mut self, flags: &Flags, start: usize) -> Result<Prop, Error> {
        let negated = self.peek() == Some('P');
        self.bump();
        self.skip_space(flags);
        let (key, value, not_equal) = match self.peek() {
            None => return self.err(self.span_from(start), "incomplete escape sequence"),
            Some('{') => {
                self.bump();
                let mut body = String::new();
                loop {
                    self.skip_space(flags);
                    match self.bump() {
                        None => {
                            return self.err(self.span_from(start), "incomplete escape sequence")
                        }
                        Some('}') => break,
                        Some(c) => body.push(c),
                    }
                }
                split_prop_body(body)
            }
            Some('\\') => {
                return self.err(self.span_here(), "invalid Unicode character class");
            }
            Some(c) => {
                self.bump();
                (None, c.to_string(), false)
            }
        };
        Ok(Prop {
            // `\p{sc!=Greek}` is `\P{sc=Greek}`, and `\P{sc!=Greek}` un-negates.
            negated: negated ^ not_equal,
            key,
            value,
            span: self.span_from(start),
        })
    }

    // ------------------------------------------------------------- character
    // ------------------------------------------------------------- classes

    /// Parses a bracketed class, cursor at the opening `[`.
    fn parse_class(&mut self, flags: Flags) -> Result<ClassSet, Error> {
        let start = self.offset();
        debug_assert_eq!(self.peek(), Some('['));
        self.enter(self.span_here())?;
        let result = self.parse_class_inner(flags, start);
        self.depth -= 1;
        result
    }

    // The final `flush!` clears `pending` on the way out; that write is dead
    // by construction rather than by accident.
    #[allow(unused_assignments)]
    fn parse_class_inner(&mut self, flags: Flags, start: usize) -> Result<ClassSet, Error> {
        self.bump(); // '['
        self.skip_space(&flags);
        let negated = self.eat('^');
        self.skip_space(&flags);

        // Leading `-`s, and a leading `]`, are literals: an empty class cannot
        // be written, so those positions are unambiguous.
        let mut union: Vec<ClassItem> = Vec::new();
        while self.peek() == Some('-') {
            union.push(ClassItem::Literal('-'));
            self.bump();
            self.skip_space(&flags);
        }
        if union.is_empty() && self.peek() == Some(']') {
            union.push(ClassItem::Literal(']'));
            self.bump();
        }

        let mut acc: Option<Box<ClassSetKind>> = None;
        let mut pending: Option<SetOp> = None;

        macro_rules! flush {
            ($op:expr) => {{
                let rhs = ClassSetKind::Union(core::mem::take(&mut union));
                acc = Some(Box::new(match (acc.take(), pending.take()) {
                    (Some(lhs), Some(op)) => ClassSetKind::BinOp {
                        op,
                        lhs,
                        rhs: Box::new(rhs),
                    },
                    _ => rhs,
                }));
                pending = $op;
            }};
        }

        loop {
            self.skip_space(&flags);
            let c = match self.peek() {
                None => return self.err(Span::new(start, start + 1), "unclosed character class"),
                Some(c) => c,
            };
            match c {
                ']' => {
                    self.bump();
                    flush!(None);
                    let kind = *acc.take().expect("class body is never empty");
                    return Ok(ClassSet { negated, kind });
                }
                '[' => {
                    if let Some(item) = self.maybe_parse_posix_class() {
                        union.push(item);
                    } else {
                        let nested = self.parse_class(flags)?;
                        union.push(ClassItem::Bracketed(nested));
                    }
                }
                '&' if self.peek_at(1) == Some('&') => {
                    self.bump();
                    self.bump();
                    flush!(Some(SetOp::Intersection));
                }
                '-' if self.peek_at(1) == Some('-') => {
                    self.bump();
                    self.bump();
                    flush!(Some(SetOp::Difference));
                }
                '~' if self.peek_at(1) == Some('~') => {
                    self.bump();
                    self.bump();
                    flush!(Some(SetOp::SymmetricDifference));
                }
                _ => union.push(self.parse_class_range(&flags)?),
            }
        }
    }

    /// `[:alpha:]` / `[:^alpha:]`. Does not advance unless it matches.
    fn maybe_parse_posix_class(&mut self) -> Option<ClassItem> {
        let save = self.pos;
        self.bump(); // '['
        if !self.eat(':') {
            self.pos = save;
            return None;
        }
        let negated = self.eat('^');
        let mut name = String::new();
        loop {
            match self.peek() {
                Some(':') => break,
                Some(c) if c.is_ascii_alphabetic() => {
                    name.push(c);
                    self.bump();
                }
                _ => {
                    self.pos = save;
                    return None;
                }
            }
        }
        if !(self.eat(':') && self.eat(']')) {
            self.pos = save;
            return None;
        }
        match PosixKind::from_name(&name) {
            Some(kind) => Some(ClassItem::Posix { kind, negated }),
            None => {
                self.pos = save;
                None
            }
        }
    }

    fn parse_class_range(&mut self, flags: &Flags) -> Result<ClassItem, Error> {
        let start = self.offset();
        let first = self.parse_class_item(flags)?;
        self.skip_space(flags);
        let is_range =
            self.peek() == Some('-') && !matches!(self.peek_at(1), Some(']') | Some('-') | None);
        if !is_range {
            return Ok(self.class_item(first, start));
        }
        self.bump(); // '-'
        self.skip_space(flags);
        let second = self.parse_class_item(flags)?;
        let (lo, hi) = match (first, second) {
            (Prim::Literal(a) | Prim::ByteLiteral(a), Prim::Literal(b) | Prim::ByteLiteral(b)) => {
                (a, b)
            }
            _ => {
                return self.err(
                    self.span_from(start),
                    "invalid range boundary, must be a literal",
                )
            }
        };
        if lo > hi {
            return self.err(
                self.span_from(start),
                "invalid character class range, the start must be <= the end",
            );
        }
        Ok(ClassItem::Range(lo, hi))
    }

    fn class_item(&self, prim: Prim, _start: usize) -> ClassItem {
        match prim {
            Prim::Literal(c) | Prim::ByteLiteral(c) => ClassItem::Literal(c),
            Prim::Perl { kind, negated } => ClassItem::Perl { kind, negated },
            Prim::Prop(p) => ClassItem::Prop(p),
            Prim::Assertion(_) => unreachable!("assertions are rejected in classes"),
        }
    }

    fn parse_class_item(&mut self, flags: &Flags) -> Result<Prim, Error> {
        let start = self.offset();
        if self.peek() == Some('\\') {
            let prim = self.parse_escape(flags)?;
            if matches!(prim, Prim::Assertion(_)) {
                return self.err(
                    self.span_from(start),
                    "invalid escape sequence in character class",
                );
            }
            return Ok(prim);
        }
        match self.bump() {
            None => self.err(self.span_from(start), "unclosed character class"),
            Some(c) => Ok(Prim::Literal(c)),
        }
    }
}

/// Splits a `\p{...}` body into `(key, value, is_not_equal)`. Upstream checks
/// the three separators in exactly this order.
fn split_prop_body(body: String) -> (Option<String>, String, bool) {
    if let Some(i) = body.find("!=") {
        return (Some(body[..i].to_string()), body[i + 2..].to_string(), true);
    }
    if let Some(i) = body.find(':') {
        return (
            Some(body[..i].to_string()),
            body[i + 1..].to_string(),
            false,
        );
    }
    if let Some(i) = body.find('=') {
        return (
            Some(body[..i].to_string()),
            body[i + 1..].to_string(),
            false,
        );
    }
    (None, body, false)
}

fn is_capture_char(c: char, first: bool) -> bool {
    if first {
        c == '_' || c.is_alphabetic()
    } else {
        c == '_' || c == '.' || c == '[' || c == ']' || c.is_alphanumeric()
    }
}

fn is_meta_character(c: char) -> bool {
    matches!(
        c,
        '\\' | '.'
            | '+'
            | '*'
            | '?'
            | '('
            | ')'
            | '|'
            | '['
            | ']'
            | '{'
            | '}'
            | '^'
            | '$'
            | '#'
            | '&'
            | '-'
            | '~'
    )
}

fn is_escapeable_character(c: char) -> bool {
    if is_meta_character(c) {
        return true;
    }
    if !c.is_ascii() {
        return false;
    }
    // Letters and digits stay reserved (digits are octal or an error), and
    // `<`/`>` are word-boundary assertions.
    !matches!(c, '0'..='9' | 'A'..='Z' | 'a'..='z' | '<' | '>')
}
