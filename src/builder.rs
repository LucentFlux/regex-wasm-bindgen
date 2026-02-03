use crate::error::Error;
use crate::regex_impl::Regex;

#[derive(Clone, Debug)]
pub struct RegexBuilder {
    pattern: String,
    case_insensitive: bool,
    multi_line: bool,
    dot_matches_new_line: bool,
    unicode: bool,
    #[allow(dead_code)]
    size_limit: usize,
}

impl RegexBuilder {
    pub fn new(pattern: &str) -> RegexBuilder {
        RegexBuilder {
            pattern: pattern.to_string(),
            case_insensitive: false,
            multi_line: false,
            dot_matches_new_line: false,
            unicode: true,
            size_limit: 10 * (1 << 20),
        }
    }

    pub fn build(&self) -> Result<Regex, Error> {
        let mut flags = String::from("g");

        if self.unicode {
            flags.push('u');
        }
        if self.case_insensitive {
            flags.push('i');
        }
        if self.multi_line {
            flags.push('m');
        }
        if self.dot_matches_new_line {
            flags.push('s');
        }

        Regex::with_flags(&self.pattern, &flags)
    }

    pub fn case_insensitive(&mut self, yes: bool) -> &mut RegexBuilder {
        self.case_insensitive = yes;
        self
    }

    pub fn multi_line(&mut self, yes: bool) -> &mut RegexBuilder {
        self.multi_line = yes;
        self
    }

    pub fn dot_matches_new_line(&mut self, yes: bool) -> &mut RegexBuilder {
        self.dot_matches_new_line = yes;
        self
    }

    pub fn unicode(&mut self, yes: bool) -> &mut RegexBuilder {
        self.unicode = yes;
        self
    }

    pub fn size_limit(&mut self, limit: usize) -> &mut RegexBuilder {
        self.size_limit = limit;
        self
    }

    pub fn dfa_size_limit(&mut self, _limit: usize) -> &mut RegexBuilder {
        self
    }

    pub fn nest_limit(&mut self, _limit: u32) -> &mut RegexBuilder {
        self
    }

    pub fn swap_greed(&mut self, _yes: bool) -> &mut RegexBuilder {
        self
    }

    pub fn ignore_whitespace(&mut self, _yes: bool) -> &mut RegexBuilder {
        self
    }

    pub fn crlf(&mut self, _yes: bool) -> &mut RegexBuilder {
        self
    }

    pub fn octal(&mut self, _yes: bool) -> &mut RegexBuilder {
        self
    }
}
