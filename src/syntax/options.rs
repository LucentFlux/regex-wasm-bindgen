#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flags {
    pub case_insensitive: bool,
    pub multi_line: bool,
    pub dot_matches_new_line: bool,
    pub swap_greed: bool,
    pub ignore_whitespace: bool,
    pub unicode: bool,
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
