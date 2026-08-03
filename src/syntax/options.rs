//! What `RegexBuilder` can configure that reaches the transpiler.
//!
//! These are the *builder-facing* types: one instance per `Regex`, so they are
//! written for legibility rather than for size. The per-node copy the tape
//! carries is [`crate::syntax::tape::NodeFlags`], a single byte.

/// The inline-toggleable flags, as the builder sees them.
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
