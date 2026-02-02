//! WASM-bindgen tests for the regex-wasm-bindgen crate.
//!
//! These tests are designed to be run in a browser environment via wasm-pack.
//! They test the API compatibility with the `regex` crate.

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::*;

wasm_bindgen_test_configure!(run_in_browser);

use regex_wasm_bindgen::{escape, Captures, Match, Regex, RegexBuilder};

// ============================================================================
// Basic matching tests
// ============================================================================

mod basic_matching {
    use super::*;

    #[wasm_bindgen_test]
    fn test_is_match_simple() {
        let re = Regex::new(r"\d+").unwrap();
        assert!(re.is_match("foo 123 bar"));
        assert!(!re.is_match("foo bar"));
    }

    #[wasm_bindgen_test]
    fn test_is_match_at_start() {
        let re = Regex::new(r"^\d+").unwrap();
        assert!(re.is_match("123 foo"));
        assert!(!re.is_match("foo 123"));
    }

    #[wasm_bindgen_test]
    fn test_is_match_at_end() {
        let re = Regex::new(r"\d+$").unwrap();
        assert!(re.is_match("foo 123"));
        assert!(!re.is_match("123 foo"));
    }

    #[wasm_bindgen_test]
    fn test_is_match_empty_pattern() {
        let re = Regex::new(r"").unwrap();
        assert!(re.is_match("foo"));
        assert!(re.is_match(""));
    }

    #[wasm_bindgen_test]
    fn test_is_match_word_boundary() {
        let re = Regex::new(r"\bword\b").unwrap();
        assert!(re.is_match("a word here"));
        assert!(!re.is_match("awordhere"));
    }

    #[wasm_bindgen_test]
    fn test_is_match_alternation() {
        let re = Regex::new(r"cat|dog").unwrap();
        assert!(re.is_match("I have a cat"));
        assert!(re.is_match("I have a dog"));
        assert!(!re.is_match("I have a bird"));
    }

    #[wasm_bindgen_test]
    fn test_is_match_character_class() {
        let re = Regex::new(r"[aeiou]").unwrap();
        assert!(re.is_match("hello"));
        assert!(!re.is_match("xyz"));
    }

    #[wasm_bindgen_test]
    fn test_is_match_negated_class() {
        let re = Regex::new(r"[^aeiou]+").unwrap();
        assert!(re.is_match("xyz"));
        assert!(re.is_match("hello")); // matches 'h', 'l', 'l'
    }

    #[wasm_bindgen_test]
    fn test_is_match_quantifiers() {
        let re_star = Regex::new(r"a*").unwrap();
        let re_plus = Regex::new(r"a+").unwrap();
        let re_question = Regex::new(r"a?b").unwrap();

        assert!(re_star.is_match(""));
        assert!(re_star.is_match("aaa"));
        assert!(!re_plus.is_match(""));
        assert!(re_plus.is_match("aaa"));
        assert!(re_question.is_match("b"));
        assert!(re_question.is_match("ab"));
    }

    #[wasm_bindgen_test]
    fn test_is_match_repetition() {
        let re = Regex::new(r"a{2,4}").unwrap();
        assert!(!re.is_match("a"));
        assert!(re.is_match("aa"));
        assert!(re.is_match("aaa"));
        assert!(re.is_match("aaaa"));
        assert!(re.is_match("aaaaa")); // matches first 4
    }
}

// ============================================================================
// Find tests
// ============================================================================

mod find {
    use super::*;

    #[wasm_bindgen_test]
    fn test_find_simple() {
        let re = Regex::new(r"\d+").unwrap();
        let m = re.find("foo 123 bar").unwrap();
        assert_eq!(m.as_str(), "123");
        assert_eq!(m.start(), 4);
        assert_eq!(m.end(), 7);
    }

    #[wasm_bindgen_test]
    fn test_find_no_match() {
        let re = Regex::new(r"\d+").unwrap();
        assert!(re.find("foo bar").is_none());
    }

    #[wasm_bindgen_test]
    fn test_find_at_start() {
        let re = Regex::new(r"\d+").unwrap();
        let m = re.find("123 foo").unwrap();
        assert_eq!(m.start(), 0);
    }

    #[wasm_bindgen_test]
    fn test_find_empty_match() {
        let re = Regex::new(r"").unwrap();
        let m = re.find("foo").unwrap();
        assert_eq!(m.start(), 0);
        assert_eq!(m.end(), 0);
        assert!(m.is_empty());
    }

    #[wasm_bindgen_test]
    fn test_find_range() {
        let re = Regex::new(r"\d+").unwrap();
        let m = re.find("foo 123 bar").unwrap();
        assert_eq!(m.range(), 4..7);
    }

    #[wasm_bindgen_test]
    fn test_find_len() {
        let re = Regex::new(r"\d+").unwrap();
        let m = re.find("foo 123 bar").unwrap();
        assert_eq!(m.len(), 3);
    }
}

// ============================================================================
// Find iterator tests
// ============================================================================

mod find_iter {
    use super::*;

    #[wasm_bindgen_test]
    fn test_find_iter_basic() {
        let re = Regex::new(r"\d+").unwrap();
        let matches: Vec<&str> = re.find_iter("a1b2c3").map(|m| m.as_str()).collect();
        assert_eq!(matches, vec!["1", "2", "3"]);
    }

    #[wasm_bindgen_test]
    fn test_find_iter_no_matches() {
        let re = Regex::new(r"\d+").unwrap();
        let matches: Vec<&str> = re.find_iter("abc").map(|m| m.as_str()).collect();
        assert!(matches.is_empty());
    }

    #[wasm_bindgen_test]
    fn test_find_iter_overlapping() {
        let re = Regex::new(r"\w+").unwrap();
        let matches: Vec<&str> = re.find_iter("foo bar baz").map(|m| m.as_str()).collect();
        assert_eq!(matches, vec!["foo", "bar", "baz"]);
    }

    #[wasm_bindgen_test]
    fn test_find_iter_positions() {
        let re = Regex::new(r"\d+").unwrap();
        let positions: Vec<(usize, usize)> = re
            .find_iter("a1b22c333")
            .map(|m| (m.start(), m.end()))
            .collect();
        assert_eq!(positions, vec![(1, 2), (3, 5), (6, 9)]);
    }
}

// ============================================================================
// Captures tests
// ============================================================================

mod captures {
    use super::*;

    #[wasm_bindgen_test]
    fn test_captures_basic() {
        let re = Regex::new(r"(\d{4})-(\d{2})-(\d{2})").unwrap();
        let caps = re.captures("Date: 2024-01-15").unwrap();
        assert_eq!(&caps[0], "2024-01-15");
        assert_eq!(&caps[1], "2024");
        assert_eq!(&caps[2], "01");
        assert_eq!(&caps[3], "15");
    }

    #[wasm_bindgen_test]
    fn test_captures_get() {
        let re = Regex::new(r"(\w+)").unwrap();
        let caps = re.captures("hello").unwrap();
        assert!(caps.get(0).is_some());
        assert!(caps.get(1).is_some());
        assert!(caps.get(2).is_none());
    }

    #[wasm_bindgen_test]
    fn test_captures_len() {
        let re = Regex::new(r"(a)(b)(c)").unwrap();
        let caps = re.captures("abc").unwrap();
        assert_eq!(caps.len(), 4); // full match + 3 groups
    }

    #[wasm_bindgen_test]
    fn test_captures_no_match() {
        let re = Regex::new(r"(\d+)").unwrap();
        assert!(re.captures("foo").is_none());
    }

    #[wasm_bindgen_test]
    fn test_captures_iter() {
        let re = Regex::new(r"(a)(b)").unwrap();
        let caps = re.captures("ab").unwrap();
        let groups: Vec<Option<&str>> = caps.iter().map(|m| m.map(|m| m.as_str())).collect();
        assert_eq!(groups.len(), 3);
    }

    #[wasm_bindgen_test]
    fn test_captures_nested() {
        let re = Regex::new(r"((a)(b))").unwrap();
        let caps = re.captures("ab").unwrap();
        assert_eq!(&caps[0], "ab");
        assert_eq!(&caps[1], "ab");
        assert_eq!(&caps[2], "a");
        assert_eq!(&caps[3], "b");
    }
}

// ============================================================================
// Captures iterator tests
// ============================================================================

mod captures_iter {
    use super::*;

    #[wasm_bindgen_test]
    fn test_captures_iter_basic() {
        let re = Regex::new(r"(\w)(\w)").unwrap();
        let all_caps: Vec<_> = re.captures_iter("aabbcc").collect();
        assert_eq!(all_caps.len(), 3);
        assert_eq!(&all_caps[0][0], "aa");
        assert_eq!(&all_caps[1][0], "bb");
        assert_eq!(&all_caps[2][0], "cc");
    }

    #[wasm_bindgen_test]
    fn test_captures_iter_groups() {
        let re = Regex::new(r"(\d+)-(\d+)").unwrap();
        for caps in re.captures_iter("1-2, 3-4, 5-6") {
            assert!(caps.get(1).is_some());
            assert!(caps.get(2).is_some());
        }
    }
}

// ============================================================================
// Named captures tests
// ============================================================================

mod named_captures {
    use super::*;

    #[wasm_bindgen_test]
    fn test_named_capture_basic() {
        let re = Regex::new(r"(?<year>\d{4})-(?<month>\d{2})-(?<day>\d{2})").unwrap();
        let caps = re.captures("2024-01-15").unwrap();
        assert_eq!(caps.name("year").unwrap().as_str(), "2024");
        assert_eq!(caps.name("month").unwrap().as_str(), "01");
        assert_eq!(caps.name("day").unwrap().as_str(), "15");
    }

    #[wasm_bindgen_test]
    fn test_named_capture_index() {
        let re = Regex::new(r"(?<name>\w+)").unwrap();
        let caps = re.captures("hello").unwrap();
        // Should be accessible by both name and index
        assert_eq!(caps.name("name").unwrap().as_str(), "hello");
        assert_eq!(&caps[1], "hello");
    }

    #[wasm_bindgen_test]
    fn test_named_capture_missing() {
        let re = Regex::new(r"(?<foo>\w+)").unwrap();
        let caps = re.captures("hello").unwrap();
        assert!(caps.name("bar").is_none());
    }
}

// ============================================================================
// Split tests
// ============================================================================

mod split {
    use super::*;

    #[wasm_bindgen_test]
    fn test_split_basic() {
        let re = Regex::new(r"[ ,]+").unwrap();
        let fields: Vec<&str> = re.split("a b,c  d").collect();
        assert_eq!(fields, vec!["a", "b", "c", "d"]);
    }

    #[wasm_bindgen_test]
    fn test_split_no_match() {
        let re = Regex::new(r"\d+").unwrap();
        let fields: Vec<&str> = re.split("foo bar").collect();
        assert_eq!(fields, vec!["foo bar"]);
    }

    #[wasm_bindgen_test]
    fn test_split_at_start() {
        let re = Regex::new(r",").unwrap();
        let fields: Vec<&str> = re.split(",a,b").collect();
        assert_eq!(fields, vec!["", "a", "b"]);
    }

    #[wasm_bindgen_test]
    fn test_split_at_end() {
        let re = Regex::new(r",").unwrap();
        let fields: Vec<&str> = re.split("a,b,").collect();
        assert_eq!(fields, vec!["a", "b", ""]);
    }

    #[wasm_bindgen_test]
    fn test_splitn_basic() {
        let re = Regex::new(r"[ ,]+").unwrap();
        let fields: Vec<&str> = re.splitn("a b,c  d", 2).collect();
        assert_eq!(fields, vec!["a", "b,c  d"]);
    }

    #[wasm_bindgen_test]
    fn test_splitn_more_than_matches() {
        let re = Regex::new(r",").unwrap();
        let fields: Vec<&str> = re.splitn("a,b", 10).collect();
        assert_eq!(fields, vec!["a", "b"]);
    }

    #[wasm_bindgen_test]
    fn test_splitn_zero() {
        let re = Regex::new(r",").unwrap();
        let fields: Vec<&str> = re.splitn("a,b,c", 0).collect();
        assert!(fields.is_empty());
    }
}

// ============================================================================
// Replace tests
// ============================================================================

mod replace {
    use super::*;

    #[wasm_bindgen_test]
    fn test_replace_simple() {
        let re = Regex::new(r"\d+").unwrap();
        assert_eq!(re.replace("foo 123 bar", "XXX"), "foo XXX bar");
    }

    #[wasm_bindgen_test]
    fn test_replace_no_match() {
        let re = Regex::new(r"\d+").unwrap();
        let result = re.replace("foo bar", "XXX");
        assert_eq!(result, "foo bar");
    }

    #[wasm_bindgen_test]
    fn test_replace_with_capture() {
        let re = Regex::new(r"(\w+)@(\w+)").unwrap();
        let result = re.replace("user@domain", "$2@$1");
        assert_eq!(result, "domain@user");
    }

    #[wasm_bindgen_test]
    fn test_replace_with_named_capture() {
        let re = Regex::new(r"(?<first>\w+) (?<last>\w+)").unwrap();
        let result = re.replace("John Doe", "$last, $first");
        assert_eq!(result, "Doe, John");
    }

    #[wasm_bindgen_test]
    fn test_replace_dollar_escape() {
        let re = Regex::new(r"foo").unwrap();
        let result = re.replace("foo", "$$bar");
        assert_eq!(result, "$bar");
    }

    #[wasm_bindgen_test]
    fn test_replace_all_basic() {
        let re = Regex::new(r"\d+").unwrap();
        assert_eq!(re.replace_all("1 2 3", "X"), "X X X");
    }

    #[wasm_bindgen_test]
    fn test_replace_all_no_match() {
        let re = Regex::new(r"\d+").unwrap();
        let result = re.replace_all("foo bar", "X");
        assert_eq!(result, "foo bar");
    }

    #[wasm_bindgen_test]
    fn test_replacen_basic() {
        let re = Regex::new(r"\d+").unwrap();
        assert_eq!(re.replacen("1 2 3 4", 2, "X"), "X X 3 4");
    }

    #[wasm_bindgen_test]
    fn test_replacen_zero() {
        let re = Regex::new(r"\d+").unwrap();
        let result = re.replacen("1 2 3", 0, "X");
        assert_eq!(result, "1 2 3");
    }
}

// ============================================================================
// RegexBuilder tests
// ============================================================================

mod builder {
    use super::*;

    #[wasm_bindgen_test]
    fn test_builder_case_insensitive() {
        let re = RegexBuilder::new(r"hello")
            .case_insensitive(true)
            .build()
            .unwrap();
        assert!(re.is_match("HELLO"));
        assert!(re.is_match("hello"));
        assert!(re.is_match("HeLLo"));
    }

    #[wasm_bindgen_test]
    fn test_builder_multi_line() {
        let re = RegexBuilder::new(r"^foo")
            .multi_line(true)
            .build()
            .unwrap();
        assert!(re.is_match("bar\nfoo"));
    }

    #[wasm_bindgen_test]
    fn test_builder_dot_matches_newline() {
        let re = RegexBuilder::new(r"a.b")
            .dot_matches_new_line(true)
            .build()
            .unwrap();
        assert!(re.is_match("a\nb"));
    }

    #[wasm_bindgen_test]
    fn test_builder_default_no_dot_newline() {
        let re = Regex::new(r"a.b").unwrap();
        assert!(!re.is_match("a\nb"));
        assert!(re.is_match("axb"));
    }
}

// ============================================================================
// Escape function tests
// ============================================================================

mod escape_tests {
    use super::*;

    #[wasm_bindgen_test]
    fn test_escape_metacharacters() {
        assert_eq!(escape(".+*?^$[]{}()|\\"), "\\.\\+\\*\\?\\^\\$\\[\\]\\{\\}\\(\\)\\|\\\\");
    }

    #[wasm_bindgen_test]
    fn test_escape_normal_text() {
        assert_eq!(escape("hello world"), "hello world");
    }

    #[wasm_bindgen_test]
    fn test_escape_mixed() {
        assert_eq!(escape("hello.world"), "hello\\.world");
    }

    #[wasm_bindgen_test]
    fn test_escape_empty() {
        assert_eq!(escape(""), "");
    }

    #[wasm_bindgen_test]
    fn test_escape_roundtrip() {
        let pattern = "test.file[1]";
        let escaped = escape(pattern);
        let re = Regex::new(&escaped).unwrap();
        assert!(re.is_match(pattern));
        assert!(!re.is_match("testxfile1"));
    }
}

// ============================================================================
// Unicode tests
// ============================================================================

mod unicode {
    use super::*;

    #[wasm_bindgen_test]
    fn test_unicode_match() {
        let re = Regex::new(r"café").unwrap();
        assert!(re.is_match("I love café"));
    }

    #[wasm_bindgen_test]
    fn test_unicode_emoji() {
        let re = Regex::new(r"😀+").unwrap();
        assert!(re.is_match("Hello 😀😀😀"));
    }

    #[wasm_bindgen_test]
    fn test_unicode_character_class() {
        let re = Regex::new(r"[äöü]+").unwrap();
        assert!(re.is_match("Größe"));
    }

    #[wasm_bindgen_test]
    fn test_unicode_find_position() {
        let re = Regex::new(r"world").unwrap();
        let m = re.find("こんにちは world").unwrap();
        assert_eq!(m.as_str(), "world");
    }
}

// ============================================================================
// Edge cases and regression tests
// ============================================================================

mod edge_cases {
    use super::*;

    #[wasm_bindgen_test]
    fn test_empty_string_match() {
        let re = Regex::new(r"").unwrap();
        assert!(re.is_match(""));
    }

    #[wasm_bindgen_test]
    fn test_empty_string_find() {
        let re = Regex::new(r"a*").unwrap();
        let m = re.find("").unwrap();
        assert_eq!(m.as_str(), "");
    }

    #[wasm_bindgen_test]
    fn test_consecutive_matches() {
        let re = Regex::new(r"a").unwrap();
        let matches: Vec<&str> = re.find_iter("aaa").map(|m| m.as_str()).collect();
        assert_eq!(matches, vec!["a", "a", "a"]);
    }

    #[wasm_bindgen_test]
    fn test_regex_as_str() {
        let re = Regex::new(r"\d+").unwrap();
        assert_eq!(re.as_str(), r"\d+");
    }

    #[wasm_bindgen_test]
    fn test_regex_display() {
        let re = Regex::new(r"\d+").unwrap();
        assert_eq!(format!("{}", re), r"\d+");
    }

    #[wasm_bindgen_test]
    fn test_match_positions_byte_based() {
        let re = Regex::new(r"b").unwrap();
        let m = re.find("abc").unwrap();
        assert_eq!(m.start(), 1);
        assert_eq!(m.end(), 2);
    }

    #[wasm_bindgen_test]
    fn test_non_capturing_group() {
        let re = Regex::new(r"(?:abc)+").unwrap();
        assert!(re.is_match("abcabc"));
    }

    #[wasm_bindgen_test]
    fn test_lookahead() {
        let re = Regex::new(r"foo(?=bar)").unwrap();
        assert!(re.is_match("foobar"));
        assert!(!re.is_match("foobaz"));
    }

    #[wasm_bindgen_test]
    fn test_negative_lookahead() {
        let re = Regex::new(r"foo(?!bar)").unwrap();
        assert!(!re.is_match("foobar"));
        assert!(re.is_match("foobaz"));
    }
}

// ============================================================================
// Regex crate compatibility tests
// ============================================================================

mod regex_compat {
    use super::*;

    // These tests verify behavior matches the `regex` crate

    #[wasm_bindgen_test]
    fn test_captures_len_method() {
        let re = Regex::new(r"(a)(b)(c)").unwrap();
        // captures_len includes the full match group
        assert_eq!(re.captures_len(), 4);
    }

    #[wasm_bindgen_test]
    fn test_shortest_match() {
        let re = Regex::new(r"\d+").unwrap();
        let end = re.shortest_match("foo 123 bar");
        assert!(end.is_some());
    }

    #[wasm_bindgen_test]
    fn test_capture_names_iterator() {
        let re = Regex::new(r"(?<a>\d)(?<b>\d)").unwrap();
        let names: Vec<_> = re.capture_names().collect();
        // First is None (group 0), then named groups
        assert_eq!(names.len(), 3);
    }
}
