//! The node tape: the parsed pattern, flat.
//!
//! There is no tree here, and deliberately so. A boxed `enum Ast` with a
//! `Vec` of children per branch node multiplies machinery per variant -- a
//! `RawVec` grow/drop chain for every distinct child list, a recursive `Drop`
//! for the whole shape, a `Clone` and a `PartialEq` if anything derives them --
//! and the parser, the analyzer and the emitter then each recurse over it, once
//! per node kind. Measured on the size probe, that was the second-largest
//! avoidable cost in the web backend after `core::fmt` (issue #6).
//!
//! So the pattern is one `Vec<Node>` of 24-byte PODs in **post-order**: every
//! subtree is contiguous and ends at its own root, and a node records
//! [`Node::len`], the length of the subtree it terminates. That is all three
//! passes need:
//!
//! * a node's subtree is `nodes[i + 1 - len ..= i]`, so "everything under this
//!   node" is a slice -- which is how the analyzer checks a character class and
//!   collects the captures a `{0}` deletes, with no walk at all;
//! * its children are found by hopping backwards from `i - 1` by each child's
//!   own `len`, which is what [`Tape::children_rev`] does -- right to left,
//!   which is the order a work-stack wants to *push* them in anyway;
//! * a bottom-up fold (nullability, capture certainty) is a plain forward
//!   `for` loop over the slice, because post-order *is* the fold order.
//!
//! Nothing owns anything, so there is no recursive `Drop`; the analyzer and the
//! emitter walk with an explicit stack, so neither has a call depth that grows
//! with the pattern's nesting; and no node carries a `String`, so group names
//! and `\p{...}` bodies cost no allocation each. (The *parser* is still
//! recursive descent, and the nesting budget still bounds it. What that budget
//! no longer has to protect is everything downstream of it.)

use alloc::string::String;
use alloc::vec::Vec;

use crate::syntax::options::Flags;

/// Byte range into the original pattern, used for error spans.
///
/// `u32` rather than `usize`: it lives inside every node, and a pattern past
/// 4 GiB is not addressable on the target this crate exists for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Span {
        Span {
            start: start as u32,
            end: end as u32,
        }
    }

    /// An empty span, which is also the "this group has no name" sentinel: a
    /// capture name is always at least one character, and always preceded by
    /// `(?<`, so a real one can be neither empty nor at offset zero.
    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

/// The inline-toggleable flags that still mean something once parsing is over,
/// resolved for one tape position.
///
/// A bitset rather than [`Flags`]'s `bool`s, because this is the copy that is
/// stored per node. Two of the seven are missing on purpose: `U` is already
/// resolved into each quantifier's `GREEDY` bit, and `x` is purely lexical, so
/// neither has any meaning after the parser.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct NodeFlags(u8);

macro_rules! node_flags {
    ($($bit:expr => $name:ident from $field:ident;)*) => {
        impl NodeFlags {
            $(
                pub fn $name(self) -> bool {
                    self.0 & (1 << $bit) != 0
                }
            )*

            pub fn new(flags: &Flags) -> NodeFlags {
                let mut bits = 0u8;
                $(
                    if flags.$field {
                        bits |= 1 << $bit;
                    }
                )*
                NodeFlags(bits)
            }
        }
    };
}

node_flags! {
    0 => case_insensitive from case_insensitive;
    1 => multi_line from multi_line;
    2 => dot_matches_new_line from dot_matches_new_line;
    3 => unicode from unicode;
    4 => crlf from crlf;
}

/// What a node is.
///
/// Both halves of the grammar live in one enum: the top-level expression kinds
/// (`Empty` through `Alternate`) and the character-class kinds (`Class`
/// through `Prop`). They never mix -- a class subtree hangs under exactly one
/// [`NodeKind::Class`] -- but sharing the tape is what lets the analyzer treat
/// a whole class as a slice.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeKind {
    /// Matches the empty string. Also the body of e.g. `(?:)` and `a|`.
    Empty,
    /// `a`. `a` = the scalar value; `BYTE_ESCAPE` when written `\xHH`.
    Literal,
    /// `.`
    Dot,
    /// `a` = an [`AssertionKind`].
    Assertion,
    /// `(...)`, `(?<name>...)`. `a` = the capture index; one child.
    ///
    /// Named groups are emitted as plain numbered groups, and the name lives in
    /// `Parsed::capture_names` rather than here -- nothing downstream of the
    /// parser needs it, and a `String` per node is what the tape exists to
    /// avoid (DESIGN.md 7.3).
    Capture,
    /// `(?:...)`, `(?flags:...)`. One child.
    NonCapturing,
    /// `?`. One child; `GREEDY` unless lazy.
    ZeroOrOne,
    /// `*`
    ZeroOrMore,
    /// `+`
    OneOrMore,
    /// `{m,n}`. `a` = min, `b` = max when `HAS_MAX`.
    Range,
    /// `a` = the number of children.
    Concat,
    /// `a` = the number of branches.
    Alternate,
    /// A bracketed class, and equally a bracketed class *inside* one: `NEGATED`
    /// for `[^...]`, and one child, which is a `Union` or a `BinOp`.
    Class,
    /// `a` = the number of items.
    Union,
    /// `&&`, `--`, `~~`. `a` = a [`SetOp`]; two children.
    BinOp,
    /// `a` = the scalar value.
    ClassLiteral,
    /// `a`-`b`, both scalar values.
    ClassRange,
    /// `\d`/`\s`/`\w`. `a` = a [`PerlKind`]; `NEGATED` for the uppercase form.
    Perl,
    /// `[:alpha:]`. `a` = a [`PosixKind`]; `NEGATED` for `[:^alpha:]`.
    Posix,
    /// `\p{...}`. `a` = an index into [`Tape::aux`]; `NEGATED` for `\P`, and
    /// `HAS_KEY` when the body was written `key=value` rather than bare.
    Prop,
}

/// `\P{...}`, `[^...]`, `\D`, `[:^alpha:]`.
pub const NEGATED: u8 = 1 << 0;
/// A quantifier without a trailing `?` -- already resolved against `(?U)`.
pub const GREEDY: u8 = 1 << 1;
/// Written as `\xHH`, which upstream reads as a single *byte* rather than a
/// character. Only observable inside `(?-u)`, where `\xFF` is rejected (it
/// would match invalid UTF-8) while `\x{FF}` and a raw non-ASCII character are
/// both fine.
pub const BYTE_ESCAPE: u8 = 1 << 2;
/// `{m,n}` has an `n`; without it the repetition is unbounded.
pub const HAS_MAX: u8 = 1 << 3;
/// `\p{key=value}`, as opposed to `\p{value}`. The two resolve differently, so
/// an *empty* key (`\p{=Greek}`) is not the same as no key at all.
pub const HAS_KEY: u8 = 1 << 4;

/// Declares an enum that travels through a node's `u32` payload.
///
/// `tag`/`from_tag` are generated from one variant list, so the two cannot
/// disagree about the numbering -- which they silently could if the reverse
/// direction were written out by hand against `#[repr(u8)]` ordering.
macro_rules! tagged {
    ($(
        $(#[$emeta:meta])*
        pub enum $name:ident { $( $(#[$vmeta:meta])* $variant:ident, )* }
    )*) => {$(
        $(#[$emeta])*
        #[derive(Clone, Copy, PartialEq, Eq)]
        #[repr(u8)]
        pub enum $name { $( $(#[$vmeta])* $variant, )* }

        impl $name {
            /// What a node stores in its payload.
            pub fn tag(self) -> u32 {
                self as u32
            }

            /// The inverse. Payloads only ever come from `tag`, so the
            /// fallback is unreachable -- and it costs nothing, where an
            /// `expect` would compile in a panic and its message. The assert
            /// keeps a stale payload from silently decoding as the first
            /// variant in the native test suite.
            pub fn from_tag(tag: u32) -> $name {
                const ALL: &[$name] = &[$($name::$variant,)*];
                const FIRST: $name = ALL[0];
                debug_assert!((tag as usize) < ALL.len());
                match ALL.get(tag as usize) {
                    Some(&kind) => kind,
                    None => FIRST,
                }
            }
        }
    )*};
}

tagged! {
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

    /// `&&`, `--`, `~~`. All three share one precedence level and associate to
    /// the left, matching upstream.
    pub enum SetOp {
        Intersection,
        Difference,
        SymmetricDifference,
    }

    pub enum PerlKind {
        /// `\d`
        Digit,
        /// `\s`
        Space,
        /// `\w`
        Word,
    }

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
}

impl AssertionKind {
    /// The six that are defined in terms of the word class, which is *not*
    /// closed under Unicode folding when it is the ASCII one.
    pub fn is_word(self) -> bool {
        matches!(
            self,
            AssertionKind::WordBoundary
                | AssertionKind::NotWordBoundary
                | AssertionKind::WordStart
                | AssertionKind::WordEnd
                | AssertionKind::WordStartHalf
                | AssertionKind::WordEndHalf
        )
    }

    /// The two whose `(?m)` rewrite splices the line terminator into the
    /// emitted program.
    pub fn is_line(self) -> bool {
        matches!(self, AssertionKind::Caret | AssertionKind::Dollar)
    }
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

    /// Whether the class contains a cased letter, and so is changed by folding.
    pub fn has_letters(self) -> bool {
        matches!(
            self,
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
}

/// One tape entry. 24 bytes, `Copy`, and with no destructor.
#[derive(Clone, Copy)]
pub struct Node {
    pub kind: NodeKind,
    /// The *effective* flags at this position: inline `(?i)` is resolved during
    /// parsing rather than kept as a node, so nothing downstream tracks scopes
    /// (DESIGN.md 4.1).
    pub flags: NodeFlags,
    /// The per-kind bit payload: `NEGATED`, `GREEDY`, `BYTE_ESCAPE`, `HAS_MAX`,
    /// `HAS_KEY`.
    pub info: u8,
    pub a: u32,
    pub b: u32,
    pub span: Span,
    /// How many entries this node's subtree occupies, itself included. Always
    /// at least 1.
    pub len: u32,
}

impl Node {
    pub fn new(kind: NodeKind, flags: NodeFlags, span: Span) -> Node {
        Node {
            kind,
            flags,
            info: 0,
            a: 0,
            b: 0,
            span,
            len: 1,
        }
    }

    pub fn a(mut self, a: u32) -> Node {
        self.a = a;
        self
    }

    pub fn b(mut self, b: u32) -> Node {
        self.b = b;
        self
    }

    pub fn info(mut self, info: u8) -> Node {
        self.info |= info;
        self
    }

    pub fn has(&self, bit: u8) -> bool {
        self.info & bit != 0
    }

    /// The scalar value in `a`, for the kinds that hold one.
    pub fn ch(&self) -> char {
        // Every producer writes a value that came out of a `char`, so the
        // fallback is unreachable -- and it costs nothing, where `expect` would
        // compile in a panic and its message.
        char::from_u32(self.a).unwrap_or('\0')
    }

    /// The high end of a `ClassRange`.
    pub fn ch_b(&self) -> char {
        char::from_u32(self.b).unwrap_or('\0')
    }

    /// The payload enum in `a`, for the kinds that hold one.
    pub fn assertion(&self) -> AssertionKind {
        AssertionKind::from_tag(self.a)
    }

    pub fn perl(&self) -> PerlKind {
        PerlKind::from_tag(self.a)
    }

    pub fn posix(&self) -> PosixKind {
        PosixKind::from_tag(self.a)
    }

    pub fn op(&self) -> SetOp {
        SetOp::from_tag(self.a)
    }

    /// `(min, max)` for the four repetition kinds.
    pub fn bounds(&self) -> (u32, Option<u32>) {
        match self.kind {
            NodeKind::ZeroOrOne => (0, Some(1)),
            NodeKind::ZeroOrMore => (0, None),
            NodeKind::OneOrMore => (1, None),
            _ => (
                self.a,
                if self.has(HAS_MAX) {
                    Some(self.b)
                } else {
                    None
                },
            ),
        }
    }

    /// True for a `{0}`, whose body upstream deletes outright.
    pub fn is_dead_repeat(&self) -> bool {
        self.kind == NodeKind::Range && self.has(HAS_MAX) && self.b == 0
    }
}

/// The parsed pattern.
pub struct Tape {
    nodes: Vec<Node>,
    /// Overflow payloads. Only `\p{...}` needs one, and it needs four: the
    /// key and value ranges into `text`.
    aux: Vec<u32>,
    /// The `\p{...}` bodies, with `x`-mode whitespace and comments already
    /// removed -- which is why they cannot be spans into the pattern the way
    /// group names are.
    text: String,
}

impl Tape {
    pub fn new() -> Tape {
        Tape {
            nodes: Vec::new(),
            aux: Vec::new(),
            text: String::new(),
        }
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn get(&self, i: u32) -> &Node {
        // Indices only ever come from the tape itself, so this cannot miss.
        // `get` rather than `[..]` keeps the slice-index panic (and its message
        // strings) out of the binary; the assert makes a violated invariant
        // fail loudly under the native test suite instead of degrading into a
        // wrong program.
        debug_assert!((i as usize) < self.nodes.len());
        self.nodes.get(i as usize).unwrap_or(&EMPTY_NODE)
    }

    /// The index of the whole pattern's root, which post-order puts last.
    /// The parser always pushes at least one node, so the tape is never empty.
    pub fn root(&self) -> u32 {
        debug_assert!(!self.nodes.is_empty());
        self.nodes.len() as u32 - 1
    }

    /// Where the next subtree will begin. Hand it back to [`Tape::push`] to
    /// close that subtree off.
    pub fn mark(&self) -> u32 {
        self.nodes.len() as u32
    }

    /// Appends `node` as the root of the subtree that began at `mark`.
    pub fn push(&mut self, mark: u32, mut node: Node) -> u32 {
        node.len = self.nodes.len() as u32 + 1 - mark;
        self.nodes.push(node);
        self.nodes.len() as u32 - 1
    }

    /// Appends a childless node.
    pub fn leaf(&mut self, node: Node) -> u32 {
        let mark = self.mark();
        self.push(mark, node)
    }

    /// The kind of the most recently appended node, which is the root of
    /// whatever was last parsed.
    pub fn last_kind(&self) -> NodeKind {
        self.nodes.last().map_or(NodeKind::Empty, |n| n.kind)
    }

    /// The first index of `i`'s subtree; `i` itself is the last.
    pub fn subtree_start(&self, i: u32) -> u32 {
        i + 1 - self.get(i).len
    }

    /// The single child of a one-child kind (`Capture`, the repetitions,
    /// `Class`), which post-order puts immediately before its parent.
    pub fn only_child(&self, i: u32) -> u32 {
        debug_assert!(self.get(i).len > 1, "leaf node has no child");
        i - 1
    }

    /// The two children of a `BinOp`, left first.
    pub fn operands(&self, i: u32) -> (u32, u32) {
        let rhs = i - 1;
        (self.subtree_start(rhs) - 1, rhs)
    }

    /// `i`'s children, rightmost first -- the order a work-stack pushes them
    /// in to pop them left to right.
    pub fn children_rev(&self, i: u32) -> ChildrenRev<'_> {
        ChildrenRev {
            tape: self,
            at: i,
            start: self.subtree_start(i),
        }
    }

    // ------------------------------------------------------------------- aux

    /// Records a `\p{...}` body, returning the payload index the node stores.
    ///
    /// `key` is `None` for a bare `\p{value}`; the two are distinguishable
    /// because an explicitly empty key resolves differently.
    pub fn push_prop(&mut self, key: Option<(u32, u32)>, value: (u32, u32)) -> u32 {
        let at = self.aux.len() as u32;
        let (ks, ke) = key.unwrap_or((value.0, value.0));
        self.aux.push(ks);
        self.aux.push(ke);
        self.aux.push(value.0);
        self.aux.push(value.1);
        at
    }

    /// The key and value of a `Prop` node, as they were written.
    pub fn prop(&self, node: &Node) -> (Option<&str>, &str) {
        let at = node.a as usize;
        let slice = |lo: usize, hi: usize| self.text.get(lo..hi).unwrap_or("");
        let bound = |i: usize| self.aux.get(i).copied().unwrap_or(0) as usize;
        let key = slice(bound(at), bound(at + 1));
        let value = slice(bound(at + 2), bound(at + 3));
        (if node.has(HAS_KEY) { Some(key) } else { None }, value)
    }

    /// Appends one character of a `\p{...}` body. The parser adds them one at
    /// a time because `x` mode can put whitespace, and whole comments, in the
    /// middle of one.
    pub fn push_text(&mut self, c: char) {
        self.text.push(c);
    }

    pub fn text_len(&self) -> usize {
        self.text.len()
    }

    /// Everything appended by [`Tape::push_text`], for the split that turns a
    /// body into a key and a value.
    pub fn text_str(&self) -> &str {
        &self.text
    }
}

/// Stands in for an out-of-range index, which cannot happen.
static EMPTY_NODE: Node = Node {
    kind: NodeKind::Empty,
    flags: NodeFlags(0),
    info: 0,
    a: 0,
    b: 0,
    span: Span { start: 0, end: 0 },
    len: 1,
};

pub struct ChildrenRev<'t> {
    tape: &'t Tape,
    /// One past the end of the children still to yield.
    at: u32,
    start: u32,
}

impl Iterator for ChildrenRev<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        if self.at <= self.start {
            return None;
        }
        let child = self.at - 1;
        self.at = self.tape.subtree_start(child);
        Some(child)
    }
}
