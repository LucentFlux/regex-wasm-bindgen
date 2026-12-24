//! UTF-8 <-> UTF-16 offset mapping.
//!
//! `exec` reports UTF-16 code-unit indices; the public API promises UTF-8 byte
//! offsets. Both scales increase monotonically along the string, so conversion
//! is a forward scan with a cursor that never revisits earlier text within one
//! operation -- and, for iteration, never within a whole iteration
//! (DESIGN.md 6.2).
//!
//! This module has no JS dependencies, so it compiles (and is tested) on every
//! target even though only the web backend uses it in anger.

/// A monotonic cursor over one haystack.
///
/// Queries are expected to arrive in non-decreasing order; an out-of-order query
/// still returns the right answer, it just costs a rescan from the start.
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

    /// Restarts the scan. Iterators call this only when a search restarts
    /// behind the cursor, which the execution algorithm never does.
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
                None => {
                    // Past the end: clamp rather than panic. A JS engine cannot
                    // report an index beyond the string it was handed, so this
                    // is unreachable in practice.
                    break;
                }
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

    /// Converts a UTF-16 code-unit index into a UTF-8 byte offset.
    pub fn to_utf8(&mut self, utf16: usize) -> usize {
        self.advance_to_utf16(utf16);
        self.utf8
    }

    /// As `to_utf8`, but also reports whether the index actually landed on a
    /// character boundary. It will not when it points between the two halves of
    /// a surrogate pair -- a position the JS engine can scan to and `regex`
    /// cannot, so the runtime has to notice and skip it.
    pub fn to_utf8_checked(&mut self, utf16: usize) -> (usize, bool) {
        self.advance_to_utf16(utf16);
        (self.utf8, self.utf16 == utf16)
    }

    /// Converts a UTF-8 byte offset into a UTF-16 code-unit index.
    ///
    /// An offset inside a character rounds up to the next boundary. That is
    /// what upstream's `*_at` methods amount to: they accept such a start, but
    /// never report a match that begins inside a character.
    pub fn to_utf16(&mut self, utf8: usize) -> usize {
        self.advance_to_utf8(utf8);
        self.utf16
    }
}

/// The number of UTF-16 code units in the character starting at `utf16` in
/// `haystack`, or 1 at/after the end.
///
/// Used to step past an empty match by exactly one character, which is what
/// upstream's iterators do (they step one *byte*, but the engine refuses to
/// report empty matches inside a character, so the observable effect is the
/// same).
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
        // "é" is 2 bytes / 1 unit; "😀" is 4 bytes / 2 units.
        let h = "aé😀b";
        let mut m = OffsetMap::new(h);
        assert_eq!(m.to_utf8(0), 0);
        assert_eq!(m.to_utf8(1), 1); // after 'a'
        assert_eq!(m.to_utf8(2), 3); // after 'é'
        assert_eq!(m.to_utf8(4), 7); // after the astral char
        assert_eq!(m.to_utf8(5), 8); // after 'b'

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
        // Byte offset -> UTF-16 index of the first boundary at or after it.
        let expected = [0, 1, 2, 2, 4, 4, 4, 4, 5];
        for (utf8, &utf16) in expected.iter().enumerate() {
            assert_eq!(OffsetMap::new(h).to_utf16(utf8), utf16, "byte {}", utf8);
        }
        // The same answers from one cursor, which rounding leaves *past* the
        // offset asked for, in both directions.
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
