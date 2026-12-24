#![allow(dead_code)]

use regex_wasm_bindgen::__internal::{Flags, Options};

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(if seed == 0 { 0x9E3779B97F4A7C15 } else { seed })
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn fork(&mut self) -> Rng {
        Rng::new(self.next_u64())
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn chance(&mut self, one_in: usize) -> bool {
        self.below(one_in) == 0
    }

    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }

    pub fn pick_str(&mut self, xs: &[&'static str]) -> &'static str {
        xs[self.below(xs.len())]
    }
}

const ASCII_LITERALS: &[&str] = &[
    "a", "b", "c", "x", "y", "z", "A", "B", "K", "S", "k", "s", "0", "1", "9", "_", " ", "@", "!",
    "%", "/", ",", ":", ";", "<", ">", "=", "'", "\"", "`",
];

const ESCAPED_LITERALS: &[&str] = &[
    "\\.",
    "\\*",
    "\\+",
    "\\?",
    "\\(",
    "\\)",
    "\\[",
    "\\]",
    "\\{",
    "\\}",
    "\\|",
    "\\^",
    "\\$",
    "\\\\",
    "\\-",
    "\\~",
    "\\&",
    "\\#",
    "\\t",
    "\\n",
    "\\r",
    "\\a",
    "\\f",
    "\\v",
    "\\x41",
    "\\x{2603}",
    "\\u{263A}",
];

const NON_ASCII_LITERALS: &[&str] = &[
    "\u{e9}",
    "\u{df}",
    "\u{3c3}",
    "\u{3a3}",
    "\u{17f}",
    "\u{212a}",
    "\u{2603}",
    "\u{1F600}",
    "\u{301}",
    "\u{200D}",
    "\u{30a2}",
];

const PERL_CLASSES: &[&str] = &["\\d", "\\D", "\\s", "\\S", "\\w", "\\W"];

const PROPERTIES: &[&str] = &[
    "\\p{L}",
    "\\P{L}",
    "\\pL",
    "\\p{Lu}",
    "\\p{Ll}",
    "\\p{Nd}",
    "\\p{Alphabetic}",
    "\\p{White_Space}",
    "\\p{Greek}",
    "\\p{sc=Latin}",
    "\\p{scx=Katakana}",
    "\\p{Any}",
    "\\p{Assigned}",
    "\\p{ascii}",
    "\\p{digit}",
    "\\p{space}",
    "\\p{Cyrillic}",
    "\\p{General_Category=Punctuation}",
];

const POSIX_CLASSES: &[&str] = &[
    "[:alnum:]",
    "[:alpha:]",
    "[:ascii:]",
    "[:blank:]",
    "[:cntrl:]",
    "[:digit:]",
    "[:graph:]",
    "[:lower:]",
    "[:print:]",
    "[:punct:]",
    "[:space:]",
    "[:upper:]",
    "[:word:]",
    "[:xdigit:]",
    "[:^alpha:]",
    "[:^digit:]",
];

const ASSERTIONS: &[&str] = &[
    "^",
    "$",
    "\\A",
    "\\z",
    "\\b",
    "\\B",
    "\\b{start}",
    "\\b{end}",
    "\\b{start-half}",
    "\\b{end-half}",
    "\\<",
    "\\>",
];

const HAYSTACK_ALPHABET: &[&str] = &[
    "a",
    "b",
    "c",
    "A",
    "B",
    "k",
    "K",
    "s",
    "S",
    "0",
    "1",
    "_",
    " ",
    "\t",
    "\n",
    "\r",
    "-",
    ".",
    "\u{212a}",
    "\u{17f}",
    "\u{e9}",
    "\u{df}",
    "\u{3c3}",
    "\u{3a3}",
    "\u{3c2}",
    "\u{2603}",
    "\u{1F600}",
    "\u{301}",
    "\u{200D}",
    "\u{30a2}",
    "\u{a0}",
];

/// Leaves for [`Generator::dense`]. The repeats are the weights.
const DENSE_LEAVES: &[&str] = &[
    "a", "a", "a", "a", "b", "b", "b", "b", ".", ".", "", "^", "$", "\\b", "\\B",
];

pub struct Generator {
    rng: Rng,
    depth: u32,
    groups: u32,
    ascii_only: bool,
    named: bool,
    dense: bool,
}

impl Generator {
    pub fn new(rng: Rng) -> Generator {
        Generator {
            rng,
            depth: 0,
            groups: 0,
            ascii_only: false,
            named: false,
            dense: false,
        }
    }

    /// Small alphabets, short haystacks and many quantifiers.
    ///
    /// Preference-order mistakes only show when neighbouring factors compete
    /// for the same characters, as in `(?:.*a*)+`. The full grammar draws from
    /// alphabets so wide that they almost never do, so it is run alongside this
    /// one rather than instead of it.
    pub fn dense(rng: Rng) -> Generator {
        Generator {
            dense: true,
            ..Generator::new(rng)
        }
    }

    pub fn pattern(&mut self) -> (String, Options) {
        let opts = self.options();
        self.ascii_only = !opts.flags.unicode;
        let pattern = self.alternation();
        (pattern, opts)
    }

    fn options(&mut self) -> Options {
        let mut o = Options::default();
        if self.dense {
            return o;
        }
        if self.rng.chance(3) {
            o.flags = Flags {
                case_insensitive: self.rng.chance(3),
                multi_line: self.rng.chance(3),
                dot_matches_new_line: self.rng.chance(4),
                swap_greed: self.rng.chance(6),
                ignore_whitespace: self.rng.chance(8),
                unicode: !self.rng.chance(6),
                crlf: self.rng.chance(6),
            };
        }
        if self.rng.chance(12) {
            o.octal = true;
        }
        if self.rng.chance(20) {
            o.line_terminator = *self.rng.pick(b"\n\r\0;x");
        }
        o
    }

    pub fn haystack(&mut self) -> String {
        if self.dense {
            let len = self.rng.below(6);
            return (0..len).map(|_| self.rng.pick_str(&["a", "b"])).collect();
        }
        let len = self.rng.below(14);
        let mut s = String::new();
        for _ in 0..len {
            s.push_str(self.rng.pick_str(HAYSTACK_ALPHABET));
        }
        s
    }

    fn alternation(&mut self) -> String {
        let n = 1 + self.rng.below(3);
        let mut parts = Vec::new();
        for _ in 0..n {
            parts.push(self.concat());
        }
        parts.join("|")
    }

    fn concat(&mut self) -> String {
        // An empty alternation branch makes everything around it nullable, and
        // a nullable body under a quantifier is the shape `emit::fill` rewrites
        // -- the subtlest thing the emitter does, so it is worth reaching often.
        let n = if self.rng.chance(4) {
            0
        } else {
            1 + self.rng.below(3)
        };
        let mut s = String::new();
        for _ in 0..n {
            s.push_str(&self.repeat());
        }
        s
    }

    fn repeat(&mut self) -> String {
        let atom = self.atom();
        // About two thirds of atoms in dense mode, one third otherwise.
        let quantified = self.rng.chance(3) != self.dense;
        // An empty leaf needs something for the quantifier to hang off.
        let atom = if self.dense && atom.is_empty() {
            "(?:)".to_string()
        } else {
            atom
        };
        if quantified {
            let q = match self.rng.below(6) {
                0 => "?".to_string(),
                1 => "*".to_string(),
                2 => "+".to_string(),
                3 => format!("{{{}}}", self.rng.below(4)),
                4 => format!("{{{},}}", self.rng.below(3)),
                _ => {
                    let lo = self.rng.below(3);
                    format!("{{{},{}}}", lo, lo + self.rng.below(3))
                }
            };
            let lazy = if self.rng.chance(3) { "?" } else { "" };
            format!("{}{}{}", atom, q, lazy)
        } else {
            atom
        }
    }

    fn atom(&mut self) -> String {
        if self.depth >= 3 {
            return self.leaf();
        }
        if self.dense {
            return match self.rng.below(5) {
                0 => self.group("("),
                1 => self.group("(?:"),
                _ => self.leaf(),
            };
        }
        match self.rng.below(12) {
            0 => self.group("("),
            1 => self.group("(?:"),
            2 => {
                if self.named {
                    self.group("(?:")
                } else {
                    self.named = true;
                    self.group("(?<g>")
                }
            }
            3 => self.flag_group(),
            4 | 5 => self.class(),
            _ => self.leaf(),
        }
    }

    fn group(&mut self, open: &str) -> String {
        self.depth += 1;
        self.groups += 1;
        let inner = self.alternation();
        self.depth -= 1;
        format!("{}{})", open, inner)
    }

    fn flag_group(&mut self) -> String {
        let was_ascii = self.ascii_only;
        let mut on = String::new();
        let mut off = String::new();
        for (ch, one_in) in [('i', 2), ('m', 3), ('s', 3), ('U', 4), ('R', 5)] {
            if self.rng.chance(one_in) {
                if self.rng.chance(3) {
                    off.push(ch);
                } else {
                    on.push(ch);
                }
            }
        }
        if self.rng.chance(4) {
            if was_ascii {
                on.push('u');
                self.ascii_only = false;
            } else {
                off.push('u');
                self.ascii_only = true;
            }
        }
        if on.is_empty() && off.is_empty() {
            on.push('i');
        }
        let spec = if off.is_empty() {
            on
        } else {
            format!("{}-{}", on, off)
        };
        self.depth += 1;
        let inner = self.alternation();
        self.depth -= 1;
        self.ascii_only = was_ascii;
        format!("(?{}:{})", spec, inner)
    }

    fn leaf(&mut self) -> String {
        if self.dense {
            return self.rng.pick_str(DENSE_LEAVES).to_string();
        }
        match self.rng.below(10) {
            0 => self.rng.pick_str(ASSERTIONS).to_string(),
            1 => self.rng.pick_str(PERL_CLASSES).to_string(),
            2 if !self.ascii_only => self.rng.pick_str(PROPERTIES).to_string(),
            3 => ".".to_string(),
            4 => self.rng.pick_str(ESCAPED_LITERALS).to_string(),
            5 if !self.ascii_only => self.rng.pick_str(NON_ASCII_LITERALS).to_string(),
            _ => self.rng.pick_str(ASCII_LITERALS).to_string(),
        }
    }

    fn class(&mut self) -> String {
        let negated = if self.rng.chance(3) { "^" } else { "" };
        let body = self.class_body();
        if self.rng.chance(4) {
            let op = *self.rng.pick(&["&&", "--", "~~"]);
            let rhs = self.class_body();
            format!("[{}{}{}{}]", negated, body, op, rhs)
        } else {
            format!("[{}{}]", negated, body)
        }
    }

    fn class_body(&mut self) -> String {
        let n = 1 + self.rng.below(3);
        let mut s = String::new();
        for _ in 0..n {
            match self.rng.below(8) {
                0 => s.push_str(self.rng.pick_str(PERL_CLASSES)),
                1 if !self.ascii_only => s.push_str(self.rng.pick_str(PROPERTIES)),
                2 => s.push_str(self.rng.pick_str(POSIX_CLASSES)),
                3 => {
                    let (lo, hi) = *self.rng.pick(&[
                        ('a', 'f'),
                        ('a', 'z'),
                        ('A', 'Z'),
                        ('0', '9'),
                        ('k', 'k'),
                        ('s', 't'),
                        (' ', '/'),
                    ]);
                    s.push(lo);
                    s.push('-');
                    s.push(hi);
                }
                4 if self.depth < 3 => {
                    self.depth += 1;
                    let inner = self.class_body();
                    self.depth -= 1;
                    s.push_str(&format!("[{}]", inner));
                }
                5 if !self.ascii_only => s.push_str(self.rng.pick_str(NON_ASCII_LITERALS)),
                6 => s.push_str(self.rng.pick_str(ESCAPED_LITERALS)),
                _ => s.push_str(self.rng.pick_str(ASCII_LITERALS)),
            }
        }
        s
    }
}
