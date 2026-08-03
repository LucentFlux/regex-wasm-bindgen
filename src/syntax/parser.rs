use alloc::vec;
use alloc::vec::Vec;

use crate::syntax::error::{Error, ErrorCode};
use crate::syntax::options::{Flags, Options};
use crate::syntax::tape::*;

pub struct Parsed {
    pub tape: Tape,
    pub capture_names: Vec<Span>,
}

pub fn parse(pattern: &str, opts: &Options) -> Result<Parsed, Error> {
    Parser::new(pattern, opts).parse()
}

#[derive(Clone, Copy)]
enum Prim {
    Literal(char),
    ByteLiteral(char),
    Perl {
        kind: PerlKind,
        negated: bool,
    },
    Prop {
        aux: u32,
        negated: bool,
        has_key: bool,
        span: Span,
    },
    Assertion(AssertionKind),
}

struct Parser<'p> {
    pattern: &'p str,
    pos: usize,
    opts: Options,
    tape: Tape,
    capture_index: u32,
    capture_names: Vec<Span>,
    depth: u32,
}

impl<'p> Parser<'p> {
    fn new(pattern: &'p str, opts: &Options) -> Parser<'p> {
        Parser {
            pattern,
            pos: 0,
            opts: opts.clone(),
            tape: Tape::new(),
            capture_index: 0,
            capture_names: vec![Span::default()],
            depth: 0,
        }
    }

    fn rest(&self) -> &'p str {
        self.pattern.get(self.pos..).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.rest().chars().nth(n)
    }

    fn offset(&self) -> usize {
        self.pos
    }

    fn slice(&self, start: usize, end: usize) -> &'p str {
        self.pattern.get(start..end).unwrap_or("")
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if let Some(c) = c {
            self.pos += c.len_utf8();
        }
        c
    }

    fn eat(&mut self, want: char) -> bool {
        if self.peek() == Some(want) {
            self.pos += want.len_utf8();
            true
        } else {
            false
        }
    }

    fn span_from(&self, start: usize) -> Span {
        Span::new(start, self.offset())
    }

    fn span_here(&self) -> Span {
        let end = match self.peek() {
            Some(c) => self.pos + c.len_utf8(),
            None => self.pattern.len(),
        };
        Span::new(self.pos, end)
    }

    fn skip_space(&mut self, flags: &Flags) {
        if !flags.ignore_whitespace {
            return;
        }
        while let Some(c) = self.peek() {
            if c.is_whitespace() {
                self.pos += c.len_utf8();
            } else if c == '#' {
                self.bump();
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

    fn err<T>(&self, span: Span, code: ErrorCode) -> Result<T, Error> {
        Err(Error::new(self.pattern, span, code))
    }

    fn enter(&mut self, span: Span) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > self.opts.nest_limit {
            return Err(Error::with_detail(
                self.pattern,
                span,
                ErrorCode::ExceededNestLimit,
                self.opts.nest_limit,
            ));
        }
        Ok(())
    }

    fn node(&self, kind: NodeKind, flags: &Flags, span: Span) -> Node {
        Node::new(kind, NodeFlags::new(flags), span)
    }

    fn parse(mut self) -> Result<Parsed, Error> {
        let mut flags = self.opts.flags;
        self.parse_alternate(&mut flags)?;
        if self.peek().is_some() {
            return self.err(self.span_here(), ErrorCode::UnopenedGroup);
        }
        Ok(Parsed {
            tape: self.tape,
            capture_names: self.capture_names,
        })
    }

    fn parse_alternate(&mut self, flags: &mut Flags) -> Result<(), Error> {
        let mark = self.tape.mark();
        let start = self.offset();
        let mut branches = 0u32;
        loop {
            self.parse_concat(flags)?;
            branches += 1;
            if !self.eat('|') {
                break;
            }
        }
        if branches > 1 {
            let node = self
                .node(NodeKind::Alternate, flags, self.span_from(start))
                .a(branches);
            self.tape.push(mark, node);
        }
        Ok(())
    }

    fn parse_concat(&mut self, flags: &mut Flags) -> Result<(), Error> {
        let mark = self.tape.mark();
        let start = self.offset();
        let mut items = 0u32;
        loop {
            self.skip_space(flags);
            let c = match self.peek() {
                None => break,
                Some(c) => c,
            };
            match c {
                '|' | ')' => break,
                // Bare `{` with no preceding atom (including `(?i){2}`) is an error in upstream, not a literal.
                '*' | '+' | '?' | '{' => {
                    return self.err(self.span_here(), ErrorCode::RepetitionMissingExpression)
                }
                _ => {}
            }
            let atom_mark = self.tape.mark();
            let atom_start = self.offset();
            if self.parse_atom(flags)? {
                self.parse_repeat_suffix(atom_mark, atom_start, flags)?;
                items += 1;
            }
        }
        match items {
            0 => {
                let node = self.node(NodeKind::Empty, flags, self.span_from(start));
                self.tape.leaf(node);
            }
            1 => {}
            n => {
                let node = self
                    .node(NodeKind::Concat, flags, self.span_from(start))
                    .a(n);
                self.tape.push(mark, node);
            }
        }
        Ok(())
    }

    // Stacked quantifiers consume nesting depth per quantifier to match upstream `nest_limit`.
    fn parse_repeat_suffix(&mut self, mark: u32, start: usize, flags: &Flags) -> Result<(), Error> {
        let base = self.depth;
        let out = self.parse_repeat_chain(mark, start, flags);
        self.depth = base;
        out
    }

    fn parse_repeat_chain(&mut self, mark: u32, start: usize, flags: &Flags) -> Result<(), Error> {
        loop {
            self.skip_space(flags);
            let kind = match self.peek() {
                Some('?') => NodeKind::ZeroOrOne,
                Some('*') => NodeKind::ZeroOrMore,
                Some('+') => NodeKind::OneOrMore,
                Some('{') => {
                    self.enter(self.span_here())?;
                    self.parse_counted_repetition(mark, flags)?;
                    continue;
                }
                _ => break,
            };
            self.enter(self.span_here())?;
            self.bump();
            let greedy = self.parse_greedy(flags, false);
            let node = self
                .node(kind, flags, self.span_from(start))
                .info(if greedy { GREEDY } else { 0 });
            self.tape.push(mark, node);
        }
        Ok(())
    }

    /// `?` after a quantifier makes it lazy; `(?U)` swaps the default.
    ///
    /// Upstream is asymmetric about `(?x)` whitespace here, and the difference
    /// is observable: `a{2} ?` is a lazy `a{2}`, but `a+ ?` is an optional
    /// `a+`. Only the counted form skips space before the `?`.
    fn parse_greedy(&mut self, flags: &Flags, skip_space: bool) -> bool {
        if skip_space {
            self.skip_space(flags);
        }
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

    fn parse_counted_repetition(&mut self, mark: u32, flags: &Flags) -> Result<(), Error> {
        let start = self.offset();
        debug_assert!(self.peek() == Some('{'));
        if self.tape.last_kind() == NodeKind::Empty {
            return self.err(self.span_here(), ErrorCode::RepetitionMissingExpression);
        }
        self.bump();
        self.skip_space(flags);
        let first = self.parse_decimal(flags, start)?;
        self.skip_space(flags);
        let (min, max) = if self.eat(',') {
            self.skip_space(flags);
            if self.peek() == Some('}') {
                (self.require_decimal(first, start)?, None)
            } else {
                let second = self.parse_decimal(flags, start)?;
                (
                    self.require_decimal(first, start)?,
                    Some(self.require_decimal(second, start)?),
                )
            }
        } else {
            let n = self.require_decimal(first, start)?;
            (n, Some(n))
        };
        self.skip_space(flags);
        if !self.eat('}') {
            return self.err(self.span_from(start), ErrorCode::UnclosedCountedRepetition);
        }
        if let Some(max) = max {
            if min > max {
                return self.err(self.span_from(start), ErrorCode::RepetitionCountOutOfOrder);
            }
        }
        let greedy = self.parse_greedy(flags, true);
        let node = self
            .node(NodeKind::Range, flags, self.span_from(start))
            .a(min)
            .b(max.unwrap_or(0))
            .info(if greedy { GREEDY } else { 0 } | if max.is_some() { HAS_MAX } else { 0 });
        self.tape.push(mark, node);
        Ok(())
    }

    fn parse_decimal(&mut self, flags: &Flags, start: usize) -> Result<Option<u32>, Error> {
        let mut value: u32 = 0;
        let mut any = false;
        let mut overflow = false;
        loop {
            self.skip_space(flags);
            match self.peek() {
                Some(c) if c.is_ascii_digit() => {
                    match value
                        .checked_mul(10)
                        .and_then(|v| v.checked_add(c as u32 - '0' as u32))
                    {
                        Some(v) => value = v,
                        None => overflow = true,
                    }
                    any = true;
                    self.bump();
                }
                None => {
                    return self.err(self.span_from(start), ErrorCode::UnclosedCountedRepetition)
                }
                _ => break,
            }
        }
        if overflow {
            return self.err(self.span_from(start), ErrorCode::DecimalTooLarge);
        }
        Ok(if any { Some(value) } else { None })
    }

    fn require_decimal(&self, value: Option<u32>, start: usize) -> Result<u32, Error> {
        match value {
            Some(n) => Ok(n),
            None => self.err(self.span_from(start), ErrorCode::RepetitionExpectsDecimal),
        }
    }

    fn parse_atom(&mut self, flags: &mut Flags) -> Result<bool, Error> {
        let start = self.offset();
        let c = match self.peek() {
            Some(c) => c,
            None => return Ok(false),
        };
        match c {
            '(' => self.parse_group(flags),
            '[' => {
                self.parse_class(*flags)?;
                Ok(true)
            }
            '.' => {
                self.bump();
                let node = self.node(NodeKind::Dot, flags, self.span_from(start));
                self.tape.leaf(node);
                Ok(true)
            }
            '^' | '$' => {
                self.bump();
                let kind = if c == '^' {
                    AssertionKind::Caret
                } else {
                    AssertionKind::Dollar
                };
                let node = self
                    .node(NodeKind::Assertion, flags, self.span_from(start))
                    .a(kind.tag());
                self.tape.leaf(node);
                Ok(true)
            }
            '\\' => {
                let prim = self.parse_escape(flags)?;
                let span = self.span_from(start);
                self.push_prim(prim, flags, span);
                Ok(true)
            }
            _ => {
                self.bump();
                let node = self
                    .node(NodeKind::Literal, flags, self.span_from(start))
                    .a(c as u32);
                self.tape.leaf(node);
                Ok(true)
            }
        }
    }

    fn push_prim(&mut self, prim: Prim, flags: &Flags, span: Span) {
        let mark = self.tape.mark();
        match prim {
            Prim::Literal(ch) | Prim::ByteLiteral(ch) => {
                let node = self.node(NodeKind::Literal, flags, span).a(ch as u32).info(
                    if matches!(prim, Prim::ByteLiteral(_)) {
                        BYTE_ESCAPE
                    } else {
                        0
                    },
                );
                self.tape.leaf(node);
                return;
            }
            Prim::Assertion(kind) => {
                let node = self.node(NodeKind::Assertion, flags, span).a(kind.tag());
                self.tape.leaf(node);
                return;
            }
            Prim::Perl { .. } | Prim::Prop { .. } => self.push_class_item(prim, flags, span),
        }
        let union = self.node(NodeKind::Union, flags, span).a(1);
        self.tape.push(mark, union);
        let class = self.node(NodeKind::Class, flags, span);
        self.tape.push(mark, class);
    }

    fn parse_group(&mut self, outer_flags: &mut Flags) -> Result<bool, Error> {
        let start = self.offset();
        self.bump();
        self.enter(self.span_from(start))?;
        let result = self.parse_group_body(outer_flags, start);
        self.depth -= 1;
        result
    }

    fn parse_group_body(&mut self, outer_flags: &mut Flags, start: usize) -> Result<bool, Error> {
        if self.peek() != Some('?') {
            let index = self.next_capture(Span::default(), Span::new(start, start))?;
            self.parse_capture_body(outer_flags, start, index)?;
            return Ok(true);
        }
        self.bump();
        match self.peek() {
            None => self.err(self.span_from(start), ErrorCode::UnclosedGroup),
            Some('=') | Some('!') => self.err(self.span_from(start), ErrorCode::Lookaround),
            Some('P') => {
                self.bump();
                if self.peek() != Some('<') {
                    return self.err(self.span_here(), ErrorCode::UnrecognizedFlag);
                }
                self.parse_named_group(outer_flags, start)
            }
            Some('<') if matches!(self.peek_at(1), Some('=') | Some('!')) => {
                self.err(self.span_from(start), ErrorCode::Lookaround)
            }
            Some('<') => self.parse_named_group(outer_flags, start),
            _ => self.parse_flag_group(outer_flags, start),
        }
    }

    fn parse_capture_body(
        &mut self,
        outer_flags: &Flags,
        start: usize,
        index: u32,
    ) -> Result<(), Error> {
        let mark = self.tape.mark();
        let mut inner = *outer_flags;
        self.parse_alternate(&mut inner)?;
        self.expect_group_close(start)?;
        let node = self
            .node(NodeKind::Capture, outer_flags, self.span_from(start))
            .a(index);
        self.tape.push(mark, node);
        Ok(())
    }

    fn parse_named_group(&mut self, outer_flags: &mut Flags, start: usize) -> Result<bool, Error> {
        debug_assert!(self.peek() == Some('<'));
        self.bump();
        let name_start = self.offset();
        let name_end;
        loop {
            match self.peek() {
                None => return self.err(self.span_from(start), ErrorCode::UnclosedCaptureName),
                Some('>') => {
                    name_end = self.offset();
                    self.bump();
                    break;
                }
                Some(c) => {
                    if !is_capture_char(c, self.offset() == name_start) {
                        return self.err(self.span_here(), ErrorCode::InvalidCaptureChar);
                    }
                    self.bump();
                }
            }
        }
        if name_end == name_start {
            return self.err(
                Span::new(name_start, self.offset()),
                ErrorCode::EmptyCaptureName,
            );
        }
        let name = Span::new(name_start, name_end);
        let index = self.next_capture(name, Span::new(name_start, self.offset()))?;
        self.parse_capture_body(outer_flags, start, index)?;
        Ok(true)
    }

    fn parse_flag_group(&mut self, outer_flags: &mut Flags, start: usize) -> Result<bool, Error> {
        let mut flags = *outer_flags;
        let mut negating = false;
        let mut seen: u8 = 0;
        let mut negated_any = false;
        loop {
            let c = match self.peek() {
                None => return self.err(self.span_from(start), ErrorCode::UnclosedGroup),
                Some(c) => c,
            };
            match c {
                ':' | ')' => break,
                '-' => {
                    if negating {
                        return self.err(self.span_here(), ErrorCode::UnrecognizedFlag);
                    }
                    negating = true;
                    negated_any = false;
                    self.bump();
                }
                _ => {
                    let (bit, slot): (u8, &mut bool) = match c {
                        'i' => (1 << 0, &mut flags.case_insensitive),
                        'm' => (1 << 1, &mut flags.multi_line),
                        's' => (1 << 2, &mut flags.dot_matches_new_line),
                        'U' => (1 << 3, &mut flags.swap_greed),
                        'u' => (1 << 4, &mut flags.unicode),
                        'x' => (1 << 5, &mut flags.ignore_whitespace),
                        'R' => (1 << 6, &mut flags.crlf),
                        _ => return self.err(self.span_here(), ErrorCode::UnrecognizedFlag),
                    };
                    if seen & bit != 0 {
                        return self.err(self.span_here(), ErrorCode::DuplicateFlag);
                    }
                    seen |= bit;
                    *slot = !negating;
                    negated_any = negated_any || negating;
                    self.bump();
                }
            }
        }
        if negating && !negated_any {
            return self.err(self.span_here(), ErrorCode::DanglingFlagNegation);
        }
        if self.eat(')') {
            if seen == 0 {
                // Empty `(?)` errors as `RepetitionMissingExpression` in upstream.
                return self.err(
                    self.span_from(start),
                    ErrorCode::RepetitionMissingExpression,
                );
            }
            *outer_flags = flags;
            return Ok(false);
        }
        debug_assert!(self.peek() == Some(':'));
        self.bump();
        let mark = self.tape.mark();
        let mut inner = flags;
        self.parse_alternate(&mut inner)?;
        self.expect_group_close(start)?;
        let node = self.node(NodeKind::NonCapturing, &flags, self.span_from(start));
        self.tape.push(mark, node);
        Ok(true)
    }

    fn expect_group_close(&mut self, start: usize) -> Result<(), Error> {
        if !self.eat(')') {
            return self.err(self.span_from(start), ErrorCode::UnclosedGroup);
        }
        Ok(())
    }

    fn next_capture(&mut self, name: Span, span: Span) -> Result<u32, Error> {
        if !name.is_empty() {
            let text = self.slice(name.start as usize, name.end as usize);
            let clash = self
                .capture_names
                .iter()
                .any(|s| !s.is_empty() && self.slice(s.start as usize, s.end as usize) == text);
            if clash {
                return self.err(span, ErrorCode::DuplicateCaptureName);
            }
        }
        self.capture_index += 1;
        self.capture_names.push(name);
        Ok(self.capture_index)
    }

    fn parse_escape(&mut self, flags: &Flags) -> Result<Prim, Error> {
        let start = self.offset();
        debug_assert!(self.peek() == Some('\\'));
        self.bump();
        let c = match self.peek() {
            None => return self.err(self.span_from(start), ErrorCode::IncompleteEscape),
            Some(c) => c,
        };
        match c {
            '0'..='9' => {
                if !self.opts.octal {
                    self.bump();
                    return self.err(self.span_from(start), ErrorCode::Backreference);
                }
                if c > '7' {
                    // With `octal` enabled, `\8`/`\9` are unrecognized escapes rather than backreferences.
                    self.bump();
                    return self.err(self.span_from(start), ErrorCode::UnrecognizedEscape);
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
            'p' | 'P' => return self.parse_prop(flags, start),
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
            _ => return self.err(self.span_from(start), ErrorCode::UnrecognizedEscape),
        })
    }

    // `\b{5}` must remain a repetition of `\b`; only commit on `{` followed by ASCII alphabetic.
    fn parse_word_boundary(&mut self, start: usize) -> Result<AssertionKind, Error> {
        if self.peek() != Some('{') {
            return Ok(AssertionKind::WordBoundary);
        }
        match self.peek_at(1) {
            Some(c) if c.is_ascii_alphabetic() => {}
            _ => return Ok(AssertionKind::WordBoundary),
        }
        let brace = self.pos;
        self.bump();
        let name_start = self.offset();
        let name_end;
        loop {
            let at = self.offset();
            match self.bump() {
                None => {
                    self.pos = brace;
                    return self.err(self.span_from(start), ErrorCode::UnclosedWordBoundary);
                }
                Some('}') => {
                    name_end = at;
                    break;
                }
                Some(_) => {}
            }
        }
        Ok(match self.slice(name_start, name_end) {
            "start" => AssertionKind::WordStart,
            "end" => AssertionKind::WordEnd,
            "start-half" => AssertionKind::WordStartHalf,
            "end-half" => AssertionKind::WordEndHalf,
            _ => return self.err(self.span_from(start), ErrorCode::InvalidWordBoundary),
        })
    }

    fn parse_octal(&mut self) -> char {
        let mut value: u32 = 0;
        let mut digits = 0;
        while digits < 3 {
            match self.peek() {
                Some(c) if ('0'..='7').contains(&c) => {
                    value = value * 8 + (c as u32 - '0' as u32);
                    self.bump();
                    digits += 1;
                }
                _ => break,
            }
        }
        char::from_u32(value).unwrap_or('\0')
    }

    fn parse_hex(&mut self, flags: &Flags, start: usize) -> Result<(char, bool), Error> {
        let kind = self.bump().unwrap_or('x');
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
                    None => return self.err(self.span_from(start), ErrorCode::IncompleteEscape),
                    Some('}') => {
                        self.bump();
                        break;
                    }
                    Some(c) => match c.to_digit(16) {
                        None => {
                            return self.err(self.span_here(), ErrorCode::InvalidHexDigit);
                        }
                        Some(d) => {
                            value = match value.checked_mul(16).and_then(|v| v.checked_add(d)) {
                                Some(v) => v,
                                None => {
                                    return self
                                        .err(self.span_from(start), ErrorCode::HexLiteralTooLarge)
                                }
                            };
                            any = true;
                            self.bump();
                        }
                    },
                }
            }
            if !any {
                return self.err(self.span_from(start), ErrorCode::HexLiteralEmpty);
            }
        } else {
            byte_escape = kind == 'x';
            for i in 0..digits {
                if i > 0 {
                    self.skip_space(flags);
                }
                match self.peek().and_then(|c| c.to_digit(16)) {
                    None if self.peek().is_none() => {
                        return self.err(self.span_from(start), ErrorCode::IncompleteEscape)
                    }
                    None => return self.err(self.span_here(), ErrorCode::InvalidHexDigit),
                    Some(d) => {
                        value = value * 16 + d;
                        self.bump();
                    }
                }
            }
        }
        match char::from_u32(value) {
            Some(c) => Ok((c, byte_escape)),
            None => self.err(self.span_from(start), ErrorCode::HexNotScalarValue),
        }
    }

    fn parse_prop(&mut self, flags: &Flags, start: usize) -> Result<Prim, Error> {
        let negated = self.peek() == Some('P');
        self.bump();
        self.skip_space(flags);
        let body_start = self.tape.text_len();
        match self.peek() {
            None => return self.err(self.span_from(start), ErrorCode::IncompleteEscape),
            Some('{') => {
                self.bump();
                loop {
                    self.skip_space(flags);
                    match self.bump() {
                        None => {
                            return self.err(self.span_from(start), ErrorCode::IncompleteEscape)
                        }
                        Some('}') => break,
                        Some(c) => self.tape.push_text(c),
                    }
                }
            }
            Some('\\') => {
                return self.err(self.span_here(), ErrorCode::InvalidUnicodeClass);
            }
            Some(c) => {
                self.bump();
                self.tape.push_text(c);
            }
        }
        let (key, value, not_equal) = self.split_prop_body(body_start);
        let aux = self.tape.push_prop(key, value);
        Ok(Prim::Prop {
            aux,
            negated: negated ^ not_equal,
            has_key: key.is_some(),
            span: self.span_from(start),
        })
    }

    // Upstream checks `!=`, `:`, `=` in that exact order.
    #[allow(clippy::type_complexity)]
    fn split_prop_body(&self, body_start: usize) -> (Option<(u32, u32)>, (u32, u32), bool) {
        let end = self.tape.text_len();
        let body = self.tape.text_str().get(body_start..).unwrap_or("");
        let split = |at: usize, sep: usize| {
            (
                Some((body_start as u32, (body_start + at) as u32)),
                ((body_start + at + sep) as u32, end as u32),
            )
        };
        if let Some(i) = body.find("!=") {
            let (k, v) = split(i, 2);
            return (k, v, true);
        }
        for sep in [':', '='] {
            if let Some(i) = body.find(sep) {
                let (k, v) = split(i, 1);
                return (k, v, false);
            }
        }
        (None, (body_start as u32, end as u32), false)
    }

    fn parse_class(&mut self, flags: Flags) -> Result<(), Error> {
        let start = self.offset();
        debug_assert!(self.peek() == Some('['));
        self.enter(self.span_here())?;
        let result = self.parse_class_inner(flags, start);
        self.depth -= 1;
        result
    }

    // The final `flush!` resets the pending union on exit; those writes are dead by design, hence the allow.
    #[allow(unused_assignments)]
    fn parse_class_inner(&mut self, flags: Flags, start: usize) -> Result<(), Error> {
        let mark = self.tape.mark();
        self.bump();
        self.skip_space(&flags);
        let negated = self.eat('^');
        self.skip_space(&flags);

        // Leading `-`s and a leading `]` are literals.
        let mut union_mark = self.tape.mark();
        let mut union_len = 0u32;
        while self.peek() == Some('-') {
            self.push_class_literal('-', &flags);
            union_len += 1;
            self.bump();
            self.skip_space(&flags);
        }
        if union_len == 0 && self.peek() == Some(']') {
            self.push_class_literal(']', &flags);
            union_len = 1;
            self.bump();
        }

        let mut acc = false;
        let mut pending: Option<SetOp> = None;

        macro_rules! flush {
            ($op:expr) => {{
                let union = self
                    .node(NodeKind::Union, &flags, self.span_from(start))
                    .a(union_len);
                self.tape.push(union_mark, union);
                if let (true, Some(op)) = (acc, pending.take()) {
                    let binop = self
                        .node(NodeKind::BinOp, &flags, self.span_from(start))
                        .a(op.tag());
                    self.tape.push(mark, binop);
                }
                acc = true;
                pending = $op;
                union_mark = self.tape.mark();
                union_len = 0;
            }};
        }

        loop {
            self.skip_space(&flags);
            let c = match self.peek() {
                None => return self.err(Span::new(start, start + 1), ErrorCode::UnclosedClass),
                Some(c) => c,
            };
            match c {
                ']' => {
                    self.bump();
                    flush!(None);
                    let node = self
                        .node(NodeKind::Class, &flags, self.span_from(start))
                        .info(if negated { NEGATED } else { 0 });
                    self.tape.push(mark, node);
                    return Ok(());
                }
                '[' => {
                    if !self.maybe_parse_posix_class(&flags)? {
                        self.parse_class(flags)?;
                    }
                    union_len += 1;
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
                _ => {
                    self.parse_class_range(&flags)?;
                    union_len += 1;
                }
            }
        }
    }

    fn push_class_literal(&mut self, c: char, flags: &Flags) {
        let node = self
            .node(NodeKind::ClassLiteral, flags, self.span_here())
            .a(c as u32);
        self.tape.leaf(node);
    }

    fn maybe_parse_posix_class(&mut self, flags: &Flags) -> Result<bool, Error> {
        let save = self.pos;
        self.bump();
        if !self.eat(':') {
            self.pos = save;
            return Ok(false);
        }
        let negated = self.eat('^');
        let name_start = self.offset();
        let name_end;
        loop {
            match self.peek() {
                Some(':') => {
                    name_end = self.offset();
                    break;
                }
                Some(c) if c.is_ascii_alphabetic() => {
                    self.bump();
                }
                _ => {
                    self.pos = save;
                    return Ok(false);
                }
            }
        }
        if !(self.eat(':') && self.eat(']')) {
            self.pos = save;
            return Ok(false);
        }
        match PosixKind::from_name(self.slice(name_start, name_end)) {
            Some(kind) => {
                let node = self
                    .node(NodeKind::Posix, flags, self.span_from(save))
                    .a(kind.tag())
                    .info(if negated { NEGATED } else { 0 });
                self.tape.leaf(node);
                Ok(true)
            }
            None => {
                self.pos = save;
                Ok(false)
            }
        }
    }

    fn parse_class_range(&mut self, flags: &Flags) -> Result<(), Error> {
        let start = self.offset();
        let first = self.parse_class_item(flags)?;
        // Capture `first_span` before `skip_space` so `x`-mode whitespace is excluded.
        let first_span = self.span_from(start);
        self.skip_space(flags);
        let is_range =
            self.peek() == Some('-') && !matches!(self.peek_at(1), Some(']') | Some('-') | None);
        if !is_range {
            self.push_class_item(first, flags, first_span);
            return Ok(());
        }
        self.bump();
        self.skip_space(flags);
        let second = self.parse_class_item(flags)?;
        let (lo, hi) = match (first, second) {
            (Prim::Literal(a) | Prim::ByteLiteral(a), Prim::Literal(b) | Prim::ByteLiteral(b)) => {
                (a, b)
            }
            _ => return self.err(self.span_from(start), ErrorCode::RangeBoundaryNotLiteral),
        };
        if lo > hi {
            return self.err(self.span_from(start), ErrorCode::ClassRangeOutOfOrder);
        }
        let node = self
            .node(NodeKind::ClassRange, flags, self.span_from(start))
            .a(lo as u32)
            .b(hi as u32);
        self.tape.leaf(node);
        Ok(())
    }

    fn push_class_item(&mut self, prim: Prim, flags: &Flags, span: Span) {
        let node = match prim {
            Prim::Perl { kind, negated } => self
                .node(NodeKind::Perl, flags, span)
                .a(kind.tag())
                .info(if negated { NEGATED } else { 0 }),
            Prim::Prop {
                aux,
                negated,
                has_key,
                span,
            } => self
                .node(NodeKind::Prop, flags, span)
                .a(aux)
                .info(if negated { NEGATED } else { 0 } | if has_key { HAS_KEY } else { 0 }),
            Prim::Literal(c) | Prim::ByteLiteral(c) => {
                self.node(NodeKind::ClassLiteral, flags, span).a(c as u32)
            }
            Prim::Assertion(_) => self.node(NodeKind::ClassLiteral, flags, span),
        };
        self.tape.leaf(node);
    }

    fn parse_class_item(&mut self, flags: &Flags) -> Result<Prim, Error> {
        let start = self.offset();
        if self.peek() == Some('\\') {
            let prim = self.parse_escape(flags)?;
            if matches!(prim, Prim::Assertion(_)) {
                return self.err(self.span_from(start), ErrorCode::EscapeInClass);
            }
            return Ok(prim);
        }
        match self.bump() {
            None => self.err(self.span_from(start), ErrorCode::UnclosedClass),
            Some(c) => Ok(Prim::Literal(c)),
        }
    }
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
    !matches!(c, '0'..='9' | 'A'..='Z' | 'a'..='z' | '<' | '>')
}
