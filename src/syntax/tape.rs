use alloc::string::String;
use alloc::vec::Vec;

use crate::syntax::options::Flags;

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

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }
}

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

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum NodeKind {
    Empty,
    Literal,
    Dot,
    Assertion,
    Capture,
    NonCapturing,
    ZeroOrOne,
    ZeroOrMore,
    OneOrMore,
    Range,
    Concat,
    Alternate,
    Class,
    Union,
    BinOp,
    ClassLiteral,
    ClassRange,
    Perl,
    Posix,
    Prop,
}

pub const NEGATED: u8 = 1 << 0;
pub const GREEDY: u8 = 1 << 1;
pub const BYTE_ESCAPE: u8 = 1 << 2;
pub const HAS_MAX: u8 = 1 << 3;
// Distinguishes explicit empty key `\p{=Greek}` from bare `\p{Greek}`.
pub const HAS_KEY: u8 = 1 << 4;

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
            pub fn tag(self) -> u32 {
                self as u32
            }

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
        Caret,
        Dollar,
        StartText,
        EndText,
        WordBoundary,
        NotWordBoundary,
        WordStart,
        WordEnd,
        WordStartHalf,
        WordEndHalf,
    }

    pub enum SetOp {
        Intersection,
        Difference,
        SymmetricDifference,
    }

    pub enum PerlKind {
        Digit,
        Space,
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

#[derive(Clone, Copy)]
pub struct Node {
    pub kind: NodeKind,
    pub flags: NodeFlags,
    pub info: u8,
    pub a: u32,
    pub b: u32,
    pub span: Span,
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

    pub fn ch(&self) -> char {
        char::from_u32(self.a).unwrap_or('\0')
    }

    pub fn ch_b(&self) -> char {
        char::from_u32(self.b).unwrap_or('\0')
    }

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

    pub fn is_dead_repeat(&self) -> bool {
        self.kind == NodeKind::Range && self.has(HAS_MAX) && self.b == 0
    }
}

pub struct Tape {
    nodes: Vec<Node>,
    aux: Vec<u32>,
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
        debug_assert!((i as usize) < self.nodes.len());
        self.nodes.get(i as usize).unwrap_or(&EMPTY_NODE)
    }

    pub fn root(&self) -> u32 {
        debug_assert!(!self.nodes.is_empty());
        self.nodes.len() as u32 - 1
    }

    pub fn mark(&self) -> u32 {
        self.nodes.len() as u32
    }

    pub fn push(&mut self, mark: u32, mut node: Node) -> u32 {
        node.len = self.nodes.len() as u32 + 1 - mark;
        self.nodes.push(node);
        self.nodes.len() as u32 - 1
    }

    pub fn leaf(&mut self, node: Node) -> u32 {
        let mark = self.mark();
        self.push(mark, node)
    }

    pub fn last_kind(&self) -> NodeKind {
        self.nodes.last().map_or(NodeKind::Empty, |n| n.kind)
    }

    pub fn subtree_start(&self, i: u32) -> u32 {
        i + 1 - self.get(i).len
    }

    pub fn only_child(&self, i: u32) -> u32 {
        debug_assert!(self.get(i).len > 1, "leaf node has no child");
        i - 1
    }

    pub fn operands(&self, i: u32) -> (u32, u32) {
        let rhs = i - 1;
        (self.subtree_start(rhs) - 1, rhs)
    }

    pub fn children_rev(&self, i: u32) -> ChildrenRev<'_> {
        ChildrenRev {
            tape: self,
            at: i,
            start: self.subtree_start(i),
        }
    }

    pub fn push_prop(&mut self, key: Option<(u32, u32)>, value: (u32, u32)) -> u32 {
        let at = self.aux.len() as u32;
        let (ks, ke) = key.unwrap_or((value.0, value.0));
        self.aux.push(ks);
        self.aux.push(ke);
        self.aux.push(value.0);
        self.aux.push(value.1);
        at
    }

    pub fn prop(&self, node: &Node) -> (Option<&str>, &str) {
        let at = node.a as usize;
        let slice = |lo: usize, hi: usize| self.text.get(lo..hi).unwrap_or("");
        let bound = |i: usize| self.aux.get(i).copied().unwrap_or(0) as usize;
        let key = slice(bound(at), bound(at + 1));
        let value = slice(bound(at + 2), bound(at + 3));
        (if node.has(HAS_KEY) { Some(key) } else { None }, value)
    }

    pub fn push_text(&mut self, c: char) {
        self.text.push(c);
    }

    pub fn text_len(&self) -> usize {
        self.text.len()
    }

    pub fn text_str(&self) -> &str {
        &self.text
    }
}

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
