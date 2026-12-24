#[derive(Debug)]
pub struct OffsetMap<'h> {
    haystack: &'h str,
    utf8: usize,
    utf16: usize,
}

impl<'h> OffsetMap<'h> {
    pub fn new(haystack: &'h str) -> OffsetMap<'h> {
        OffsetMap {
            haystack,
            utf8: 0,
            utf16: 0,
        }
    }

    pub fn haystack(&self) -> &'h str {
        self.haystack
    }

    pub fn reset(&mut self) {
        self.utf8 = 0;
        self.utf16 = 0;
    }

    fn advance_to_utf16(&mut self, target: usize) {
        if target < self.utf16 {
            self.reset();
        }
        while self.utf16 < target {
            match self.haystack[self.utf8..].chars().next() {
                None => break,
                Some(c) => {
                    self.utf8 += c.len_utf8();
                    self.utf16 += c.len_utf16();
                }
            }
        }
    }

    fn advance_to_utf8(&mut self, target: usize) {
        if target < self.utf8 {
            self.reset();
        }
        while self.utf8 < target {
            match self.haystack[self.utf8..].chars().next() {
                None => break,
                Some(c) => {
                    self.utf8 += c.len_utf8();
                    self.utf16 += c.len_utf16();
                }
            }
        }
    }

    pub fn to_utf8(&mut self, utf16: usize) -> usize {
        self.advance_to_utf16(utf16);
        self.utf8
    }

    pub fn to_utf8_checked(&mut self, utf16: usize) -> (usize, bool) {
        self.advance_to_utf16(utf16);
        (self.utf8, self.utf16 == utf16)
    }

    // An offset inside a character rounds up, matching upstream's `*_at` methods.
    pub fn to_utf16(&mut self, utf8: usize) -> usize {
        self.advance_to_utf8(utf8);
        self.utf16
    }
}

pub fn utf16_char_len_at(haystack: &str, utf16: usize) -> usize {
    let mut map = OffsetMap::new(haystack);
    let byte = map.to_utf8(utf16);
    match haystack[byte..].chars().next() {
        Some(c) => c.len_utf16(),
        None => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_is_identity() {
        let mut m = OffsetMap::new("hello");
        for i in 0..=5 {
            assert_eq!(m.to_utf8(i), i);
        }
        let mut m = OffsetMap::new("hello");
        for i in 0..=5 {
            assert_eq!(m.to_utf16(i), i);
        }
    }

    #[test]
    fn multibyte_and_astral() {
        let h = "aé😀b";
        let mut m = OffsetMap::new(h);
        assert_eq!(m.to_utf8(0), 0);
        assert_eq!(m.to_utf8(1), 1);
        assert_eq!(m.to_utf8(2), 3);
        assert_eq!(m.to_utf8(4), 7);
        assert_eq!(m.to_utf8(5), 8);

        let mut m = OffsetMap::new(h);
        assert_eq!(m.to_utf16(0), 0);
        assert_eq!(m.to_utf16(1), 1);
        assert_eq!(m.to_utf16(3), 2);
        assert_eq!(m.to_utf16(7), 4);
        assert_eq!(m.to_utf16(8), 5);
    }

    #[test]
    fn mid_character_offsets_round_up() {
        let h = "aé😀b";
        let expected = [0, 1, 2, 2, 4, 4, 4, 4, 5];
        for (utf8, &utf16) in expected.iter().enumerate() {
            assert_eq!(OffsetMap::new(h).to_utf16(utf8), utf16, "byte {}", utf8);
        }
        // Rounding leaves a reused cursor *past* the offset asked for.
        let mut m = OffsetMap::new(h);
        for (utf8, &utf16) in expected.iter().enumerate() {
            assert_eq!(m.to_utf16(utf8), utf16, "byte {}", utf8);
        }
        for (utf8, &utf16) in expected.iter().enumerate().rev() {
            assert_eq!(m.to_utf16(utf8), utf16, "byte {}", utf8);
        }
    }

    #[test]
    fn out_of_order_queries_rescan() {
        let h = "aé😀b";
        let mut m = OffsetMap::new(h);
        assert_eq!(m.to_utf8(5), 8);
        assert_eq!(m.to_utf8(2), 3);
        assert_eq!(m.to_utf8(4), 7);
    }

    #[test]
    fn char_len_at() {
        let h = "aé😀b";
        assert_eq!(utf16_char_len_at(h, 0), 1);
        assert_eq!(utf16_char_len_at(h, 1), 1);
        assert_eq!(utf16_char_len_at(h, 2), 2);
        assert_eq!(utf16_char_len_at(h, 4), 1);
        assert_eq!(utf16_char_len_at(h, 5), 1);
    }
}
