//! The pattern AST.
//!
//! Flags are resolved during parsing rather than kept as AST nodes: every node
//! that cares carries the *effective* flags for its position (DESIGN.md 4.1), so
//! the emitter never has to track scopes.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// Byte range into the original pattern, used for error spans.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Span {
        Span { start, end }
    }
}

/// The inline-toggleable flags, resolved for one AST position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flags {
    /// `i`
    pub case_insensitive: bool,
    /// `m`
    pub multi_line: bool,
    /// `s`
    pub dot_matches_new_line: bool,
    /// `U`
    pub swap_greed: bool,
    /// `x`
    pub ignore_whitespace: bool,
    /// `u`
    pub unicode: bool,
    /// `R`
    pub crlf: bool,
}

impl Default for Flags {
    fn default() -> Flags {
        Flags {
            case_insensitive: false,
            multi_line: false,
            dot_matches_new_line: false,
            swap_greed: false,
            ignore_whitespace: false,
            unicode: true,
            crlf: false,
        }
    }
}

/// Everything `RegexBuilder` can configure that reaches the transpiler.
///
/// `size_limit`/`dfa_size_limit` are absent on purpose: there is no compiled
/// program to bound on the web backend (DESIGN.md 6.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub flags: Flags,
    pub octal: bool,
    pub nest_limit: u32,
    pub line_terminator: u8,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            flags: Flags::default(),
            octal: false,
            nest_limit: 250,
            line_terminator: b'\n',
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ast {
    /// Matches the empty string. Also the body of e.g. `(?:)` and `a|`.
    Empty,
    Literal(Literal),
    Dot(Dot),
    Class(ClassNode),
    Assertion(Assertion),
    Group(Group),
    Repeat(Repeat),
    Concat(Vec<Ast>),
    Alternate(Vec<Ast>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Literal {
    pub ch: char,
    pub flags: Flags,
    pub span: Span,
    /// Written as `\\xHH`, which upstream reads as a single *byte* rather
    /// than a character. Only observable inside `(?-u)`, where `\\xFF` is
    /// rejected (it would match invalid UTF-8) while `\\x{FF}` and a raw
    /// non-ASCII character are both fine.
    pub byte_escape: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dot {
    pub flags: Flags,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assertion {
    pub kind: AssertionKind,
    pub flags: Flags,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssertionKind {
    /// `^` -- start of haystack, or of a line under `m`.
    Caret,
    /// `$` -- end of haystack, or of a line under `m`.
    Dollar,
    /// `\A`
    StartText,
    /// `\z`
    EndText,
    /// `\b`
    WordBoundary,
    /// `\B`
    NotWordBoundary,
    /// `\b{start}` / `\<`
    WordStart,
    /// `\b{end}` / `\>`
    WordEnd,
    /// `\b{start-half}`
    WordStartHalf,
    /// `\b{end-half}`
    WordEndHalf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub kind: GroupKind,
    pub ast: Box<Ast>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupKind {
    /// `(...)`, `(?<name>...)`. Named groups are emitted as plain numbered
    /// groups; the name lives Rust-side (DESIGN.md 7.3).
    Capture { index: u32, name: Option<String> },
    /// `(?:...)`, `(?flags:...)`
    NonCapturing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repeat {
    pub kind: RepeatKind,
    /// Already resolved against `U` (swap_greed); the emitter just appends `?`
    /// when this is false.
    pub greedy: bool,
    pub ast: Box<Ast>,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatKind {
    ZeroOrOne,
    ZeroOrMore,
    OneOrMore,
    Range { min: u32, max: Option<u32> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassNode {
    pub set: ClassSet,
    pub flags: Flags,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassSet {
    pub negated: bool,
    pub kind: ClassSetKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClassSetKind {
    Union(Vec<ClassItem>),
    /// `&&`, `--`, `~~`. All three share one precedence level and associate to
    /// the left, matching upstream.
    BinOp {
        op: SetOp,
        lhs: Box<ClassSetKind>,
        rhs: Box<ClassSetKind>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetOp {
    Intersection,
    Difference,
    SymmetricDifference,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClassItem {
    Literal(char),
    Range(char, char),
    Perl { kind: PerlKind, negated: bool },
    Posix { kind: PosixKind, negated: bool },
    Prop(Prop),
    Bracketed(ClassSet),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerlKind {
    /// `\d`
    Digit,
    /// `\s`
    Space,
    /// `\w`
    Word,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PosixKind {
    Alnum,
    Alpha,
    Ascii,
    Blank,
    Cntrl,
    Digit,
    Graph,
    Lower,
    Print,
    Punct,
    Space,
    Upper,
    Word,
    Xdigit,
}

impl PosixKind {
    pub fn from_name(name: &str) -> Option<PosixKind> {
        Some(match name {
            "alnum" => PosixKind::Alnum,
            "alpha" => PosixKind::Alpha,
            "ascii" => PosixKind::Ascii,
            "blank" => PosixKind::Blank,
            "cntrl" => PosixKind::Cntrl,
            "digit" => PosixKind::Digit,
            "graph" => PosixKind::Graph,
            "lower" => PosixKind::Lower,
            "print" => PosixKind::Print,
            "punct" => PosixKind::Punct,
            "space" => PosixKind::Space,
            "upper" => PosixKind::Upper,
            "word" => PosixKind::Word,
            "xdigit" => PosixKind::Xdigit,
            _ => return None,
        })
    }

    /// POSIX classes are ASCII-only in `regex`, so they expand to explicit
    /// ranges and never need engine Unicode data (DESIGN.md 5.2).
    pub fn ranges(self) -> &'static [(char, char)] {
        match self {
            PosixKind::Alnum => &[('0', '9'), ('A', 'Z'), ('a', 'z')],
            PosixKind::Alpha => &[('A', 'Z'), ('a', 'z')],
            PosixKind::Ascii => &[('\0', '\x7F')],
            PosixKind::Blank => &[('\t', '\t'), (' ', ' ')],
            PosixKind::Cntrl => &[('\0', '\x1F'), ('\x7F', '\x7F')],
            PosixKind::Digit => &[('0', '9')],
            PosixKind::Graph => &[('!', '~')],
            PosixKind::Lower => &[('a', 'z')],
            PosixKind::Print => &[(' ', '~')],
            PosixKind::Punct => &[('!', '/'), (':', '@'), ('[', '`'), ('{', '~')],
            PosixKind::Space => &[('\t', '\r'), (' ', ' ')],
            PosixKind::Upper => &[('A', 'Z')],
            PosixKind::Word => &[('0', '9'), ('A', 'Z'), ('_', '_'), ('a', 'z')],
            PosixKind::Xdigit => &[('0', '9'), ('A', 'F'), ('a', 'f')],
        }
    }
}

/// A `\p{...}` query, exactly as written (canonicalization happens at emit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prop {
    pub negated: bool,
    pub key: Option<String>,
    pub value: String,
    pub span: Span,
}
