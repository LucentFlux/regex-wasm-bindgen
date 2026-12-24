//! API-parity test (DESIGN.md 11, M5).
//!
//! Exercises every public item this crate promises, and compiles on *both*
//! backends: on the host it type-checks against the real `regex` re-export, on
//! `wasm32-unknown-unknown` against the hand-written web backend. A signature
//! that drifts on one side stops compiling.

use std::borrow::Cow;

use regex_wasm_bindgen::{
    escape, regex, CaptureLocations, CaptureMatches, CaptureNames, Captures, Error, Locations,
    Match, Matches, NoExpand, Regex, RegexBuilder, RegexSet, RegexSetBuilder, Replacer,
    ReplacerRef, SetMatches, SetMatchesIntoIter, SetMatchesIter, Split, SplitN, SubCaptureMatches,
};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

fn assert_send_sync<T: Send + Sync>() {}
fn assert_clone<T: Clone>() {}
fn assert_debug<T: std::fmt::Debug>() {}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn trait_impls() {
    assert_send_sync::<Regex>();
    assert_send_sync::<RegexSet>();
    assert_clone::<Regex>();
    assert_clone::<RegexSet>();
    assert_debug::<Regex>();
    assert_debug::<Error>();
    assert_debug::<CaptureLocations>();
    assert_debug::<SetMatches>();

    // `Display`, `FromStr` and `std::error::Error`.
    let re: Regex = "a+".parse().unwrap();
    assert_eq!(format!("{}", re), "a+");
    let re: Regex = Regex::try_from("a+").unwrap();
    assert_eq!(re.as_str(), "a+");
    let re: Regex = String::from("a+").try_into().unwrap();
    assert_eq!(re.as_str(), "a+");
    // Built at runtime so the `invalid_regex` lint does not flag a pattern
    // that is deliberately malformed.
    let bad = String::from("(");
    let err: Error = Regex::new(&bad).unwrap_err();
    // Upstream only implements `std::error::Error` when its `std` feature is on,
    // and this crate forwards that feature, so the bound is gated the same way.
    #[cfg(feature = "std")]
    {
        let _: &dyn std::error::Error = &err;
    }
    assert_eq!(Regex::try_from(bad.as_str()).unwrap_err(), err);
    assert_eq!(Regex::try_from(bad).unwrap_err(), err);
    assert!(!format!("{}", err).is_empty());
    assert!(!format!("{:?}", err).is_empty());
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn regex_surface() {
    let re = Regex::new(r"(?<word>\w+)\s+(\d+)").unwrap();
    let haystack = "abc 123, def 456";

    assert!(re.is_match(haystack));
    assert!(re.is_match_at(haystack, 0));
    assert_eq!(re.as_str(), r"(?<word>\w+)\s+(\d+)");
    assert_eq!(re.captures_len(), 3);
    assert_eq!(re.static_captures_len(), Some(3));
    let names: Vec<Option<&str>> = re.capture_names().collect();
    assert_eq!(names, vec![None, Some("word"), None]);

    let m: Match<'_> = re.find(haystack).unwrap();
    assert_eq!(m.as_str(), "abc 123");
    assert_eq!(
        (m.start(), m.end(), m.len(), m.is_empty()),
        (0, 7, 7, false)
    );
    assert_eq!(m.range(), 0..7);
    let _: &str = m.into();
    let _: std::ops::Range<usize> = m.into();

    assert!(re.find_at(haystack, 9).is_some());
    // `shortest_match` is the one knowingly inexact method: upstream may report
    // an earlier end offset than the leftmost-first match, so only its
    // presence is comparable across backends (SUPPORT.md).
    assert!(re.shortest_match(haystack).is_some());
    assert!(re.shortest_match_at(haystack, 9).is_some());
    assert_eq!(re.shortest_match("nothing here"), None);

    let caps: Captures<'_> = re.captures(haystack).unwrap();
    assert_eq!(&caps[0], "abc 123");
    assert_eq!(&caps["word"], "abc");
    assert_eq!(caps.get(2).unwrap().as_str(), "123");
    assert_eq!(caps.name("word").unwrap().as_str(), "abc");
    assert_eq!(caps.len(), 3);
    let sub: SubCaptureMatches<'_, '_> = caps.iter();
    assert_eq!(sub.count(), 3);
    let (whole, [word, digits]) = caps.extract();
    assert_eq!((whole, word, digits), ("abc 123", "abc", "123"));
    let mut expanded = String::new();
    caps.expand("$word=$2", &mut expanded);
    assert_eq!(expanded, "abc=123");
    assert!(!format!("{:?}", caps).is_empty());

    assert!(re.captures_at(haystack, 9).is_some());

    let mut locs: CaptureLocations = re.capture_locations();
    let m = re.captures_read(&mut locs, haystack).unwrap();
    assert_eq!(m.as_str(), "abc 123");
    assert_eq!(locs.get(1), Some((0, 3)));
    assert_eq!(locs.len(), 3);
    assert!(re.captures_read_at(&mut locs, haystack, 9).is_some());

    let finds: Matches<'_, '_> = re.find_iter(haystack);
    assert_eq!(finds.count(), 2);
    let caps_iter: CaptureMatches<'_, '_> = re.captures_iter(haystack);
    assert_eq!(caps_iter.count(), 2);

    let names: CaptureNames<'_> = re.capture_names();
    assert_eq!(names.len(), 3);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn split_and_replace() {
    let re = Regex::new(r",\s*").unwrap();
    let split: Split<'_, '_> = re.split("a, b,c");
    assert_eq!(split.collect::<Vec<_>>(), vec!["a", "b", "c"]);
    let splitn: SplitN<'_, '_> = re.splitn("a, b,c", 2);
    assert_eq!(splitn.collect::<Vec<_>>(), vec!["a", "b,c"]);

    let re = Regex::new(r"(\w)(\d)").unwrap();
    assert_eq!(re.replace("a1 b2", "$2$1"), "1a b2");
    assert_eq!(re.replace_all("a1 b2", "$2$1"), "1a 2b");
    assert_eq!(re.replacen("a1 b2", 1, "$2$1"), "1a b2");

    // Every `Replacer` impl.
    assert_eq!(re.replace_all("a1", NoExpand("$2")), "$2");
    assert_eq!(re.replace_all("a1", "x"), "x");
    assert_eq!(re.replace_all("a1", String::from("x")), "x");
    assert_eq!(re.replace_all("a1", &String::from("x")), "x");
    assert_eq!(re.replace_all("a1", Cow::Borrowed("x")), "x");
    assert_eq!(re.replace_all("a1", &Cow::Borrowed("x")), "x");
    assert_eq!(
        re.replace_all("a1", |c: &Captures<'_>| format!("<{}>", &c[2])),
        "<1>"
    );

    let mut rep = |c: &Captures<'_>| c[1].to_uppercase();
    let by_ref: ReplacerRef<'_, _> = rep.by_ref();
    assert_eq!(re.replace_all("a1", by_ref), "A");

    // Borrowed when nothing matches.
    let out: Cow<'_, str> = re.replace_all("nothing", "x");
    assert!(matches!(out, Cow::Borrowed(_)));
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn builder_surface() {
    let re = RegexBuilder::new("a.b")
        .case_insensitive(true)
        .multi_line(false)
        .dot_matches_new_line(true)
        .swap_greed(false)
        .ignore_whitespace(false)
        .unicode(true)
        .octal(false)
        .crlf(false)
        .line_terminator(b'\n')
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .nest_limit(50)
        .build()
        .unwrap();
    assert!(re.is_match("A\nB"));
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn set_surface() {
    let set = RegexSet::new([r"\d+", r"[a-z]+", r"^$"]).unwrap();
    assert_eq!(set.len(), 3);
    assert!(!set.is_empty());
    assert_eq!(set.patterns().len(), 3);
    assert!(set.is_match("abc"));

    let matches: SetMatches = set.matches("abc 123");
    assert!(matches.matched_any());
    assert!(matches.matched(0));
    assert!(matches.matched(1));
    assert!(!matches.matched(2));
    assert_eq!(matches.len(), 3);
    let iter: SetMatchesIter<'_> = matches.iter();
    assert_eq!(iter.collect::<Vec<_>>(), vec![0, 1]);
    let into: SetMatchesIntoIter = matches.clone().into_iter();
    assert_eq!(into.collect::<Vec<_>>(), vec![0, 1]);
    assert_eq!((&matches).into_iter().collect::<Vec<_>>(), vec![0, 1]);

    let empty = RegexSet::empty();
    assert!(empty.is_empty());
    assert!(!empty.is_match("anything"));
    assert!(RegexSet::default().is_empty());

    let set = RegexSetBuilder::new([r"a", r"B"])
        .case_insensitive(true)
        .multi_line(false)
        .dot_matches_new_line(false)
        .swap_greed(false)
        .ignore_whitespace(false)
        .unicode(true)
        .octal(false)
        .crlf(false)
        .line_terminator(b'\n')
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .nest_limit(50)
        .build()
        .unwrap();
    assert!(set.matches("b").matched(1));
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn free_functions() {
    assert_eq!(escape("a.b"), r"a\.b");
}

// Attributes are matched as `tt`s: `wasm_bindgen_test` looks for `should_panic`
// by name, and cannot see into an opaque `meta` fragment.
macro_rules! parity_tests {
    ($($(#[$($attr:tt)*])* fn $name:ident() $body:block)*) => {$(
        #[cfg_attr(not(target_arch = "wasm32"), test)]
        #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
        $(#[$($attr)*])*
        fn $name() $body
    )*};
}

/// `regex!`, called from one place so repeated calls share one static.
fn digits() -> &'static Regex {
    regex!(r"\d+")
}

parity_tests! {
    fn regex_macro() {
        // Two in one scope: each expansion's `static` has to be its own.
        let word: &'static Regex = regex!(r"[a-z]+");
        let number: &'static Regex = regex!(r"[0-9]+");
        assert_eq!(word.find("12 ab").unwrap().range(), 3..5);
        assert_eq!(number.find("12 ab").unwrap().range(), 0..2);
        assert!(regex_wasm_bindgen::regex!("(?i)A").is_match("a"));

        // The pattern is compiled once and then shared.
        assert!(std::ptr::eq(digits(), digits()));
        assert_eq!(digits().as_str(), r"\d+");
    }

    // Upstream documents this panic as happening on the first *search*, but its
    // macro hands out a `&Regex`, so the pattern has to compile when the
    // expression is evaluated. What it does is what is pinned here.
    #[should_panic(expected = "invalid regex pattern")]
    #[allow(clippy::invalid_regex)]
    fn regex_macro_invalid_pattern_panics_when_evaluated() {
        let _ = regex!("invalid -> (");
    }

    fn get_match_outlives_its_captures() {
        let haystack = String::from("éa 12");
        let m: Match<'_> = {
            let caps = regex!(r"(\d)(\d)?").captures(&haystack).unwrap();
            assert_eq!(caps.get_match(), caps.get(0).unwrap());
            caps.get_match()
        };
        assert_eq!((m.range(), m.as_str()), (4..6, "12"));
    }

    fn debug_output() {
        assert_eq!(format!("{:?}", Regex::new("a+").unwrap()), r#"Regex("a+")"#);
        assert_eq!(format!("{:?}", Regex::new(r#"\d""#).unwrap()), r#"Regex("\\d\"")"#);
        assert_eq!(format!("{:#?}", Regex::new("a+").unwrap()), "Regex(\n    \"a+\",\n)");

        let re = Regex::new(r"(?<w>\w+)\s(\d)(x)?").unwrap();
        let caps = re.captures("ab 1").unwrap();
        assert_eq!(
            format!("{:?}", caps),
            r#"Captures({0: 0..4/"ab 1", 1/"w": 0..2/"ab", 2: 3..4/"1", 3: None})"#
        );
        assert_eq!(
            format!("{:#?}", caps),
            "Captures(\n    {\n        0: 0..4/\"ab 1\",\n        1/\"w\": 0..2/\"ab\",\n        \
             2: 3..4/\"1\",\n        3: None,\n    },\n)"
        );
    }

    fn hidden_aliases() {
        let re = Regex::new(r"(a)(b)?").unwrap();
        let mut locs: Locations = re.locations();
        assert_eq!(locs.len(), 3);
        let m = re.read_captures_at(&mut locs, "a ab", 1).unwrap();
        assert_eq!(m.range(), 2..4);
        assert_eq!((locs.pos(1), locs.pos(2)), (Some((2, 3)), Some((3, 4))));
        assert_eq!(locs.pos(3), None);
        // A failed search clears the slots.
        assert!(re.read_captures_at(&mut locs, "a ab", 4).is_none());
        assert_eq!((locs.pos(0), locs.pos(1)), (None, None));

        let set = RegexSet::new(["a", "b", "c"]).unwrap();
        // Entries are only ever set, never cleared.
        let mut seen = [false, false, true];
        assert!(set.matches_read_at(&mut seen, "ab", 1));
        assert_eq!(seen, [false, true, true]);
        assert!(set.read_matches_at(&mut seen, "ab", 0));
        assert_eq!(seen, [true, true, true]);
        assert!(!set.read_matches_at(&mut seen, "ab", 2));
        assert_eq!(seen, [true, true, true]);
    }

    fn set_searches_from_an_offset() {
        let set = RegexSet::new([r"^a", r"\bb", r"b", r"$"]).unwrap();
        let which = |start| set.matches_at("ab", start).into_iter().collect::<Vec<_>>();
        assert_eq!(which(0), [0, 2, 3]);
        // `^` and `\b` still see the text before the start.
        assert_eq!(which(1), [2, 3]);
        assert_eq!(which(2), [3]);

        let set = RegexSet::new(["^a", "b"]).unwrap();
        assert!(set.is_match_at("ab", 0));
        assert!(set.is_match_at("ab", 1));
        assert!(!set.is_match_at("ab", 2));

        assert!(set.matches("ab").matched_all());
        let some = set.matches_at("ab", 1);
        assert!(some.matched_any() && !some.matched_all());
        let none = set.matches_at("ab", 2);
        assert!(!none.matched_any() && !none.matched_all());
        // Vacuously true.
        let empty = RegexSet::empty().matches("ab");
        assert!(!empty.matched_any() && empty.matched_all());
    }

    fn set_iterators_from_both_ends() {
        fn check(mut it: impl DoubleEndedIterator<Item = usize>) {
            // The hint counts patterns not yet looked at, not matches.
            assert_eq!(it.size_hint(), (6, Some(6)));
            assert_eq!(it.next(), Some(1));
            assert_eq!(it.size_hint(), (4, Some(4)));
            assert_eq!(it.next_back(), Some(4));
            assert_eq!(it.size_hint(), (2, Some(2)));
            assert_eq!(it.next_back(), Some(2));
            assert_eq!(it.size_hint(), (0, Some(0)));
            assert_eq!((it.next(), it.next_back()), (None, None));
        }
        let set = RegexSet::new(["x", "a", "b", "x", "c", "x"]).unwrap();
        let matches = set.matches("abc");
        check(matches.iter());
        check((&matches).into_iter());
        assert_eq!(matches.iter().rev().collect::<Vec<_>>(), [4, 2, 1]);
        assert_eq!(matches.clone().into_iter().rev().collect::<Vec<_>>(), [4, 2, 1]);
        check(matches.into_iter());

        let set = RegexSet::new(["a", "b", "c"]).unwrap();
        assert_eq!(set.matches("").iter().size_hint(), (3, Some(3)));
        assert_eq!(set.matches("").into_iter().size_hint(), (3, Some(3)));
    }

    fn start_inside_a_character() {
        let re = Regex::new("b").unwrap();
        assert_eq!(re.find_at("éb", 1).unwrap().range(), 2..3);
        assert_eq!(re.captures_at("éb", 1).unwrap().get_match().range(), 2..3);
        let set = RegexSet::new(["b", "é"]).unwrap();
        assert!(set.is_match_at("éb", 1));
        assert_eq!(set.matches_at("éb", 1).iter().collect::<Vec<_>>(), [0]);

        // Every offset behaves as the first boundary at or after it, whatever
        // the pattern: consuming, empty, or looking around.
        let patterns = [
            "", "b", ".", "é", "😀", r"\b", r"\B", "^", "$", r"\w*", r"(\w)|(.)", "[^a]",
        ];
        let set = RegexSet::new(patterns).unwrap();
        for haystack in ["aé😀b", "é", "😀😀", "éé b", ""] {
            for start in 0..=haystack.len() {
                let boundary = (start..).find(|&i| haystack.is_char_boundary(i)).unwrap();
                let ctx = format!("{:?} at {} vs {}", haystack, start, boundary);
                for pattern in patterns {
                    let re = Regex::new(pattern).unwrap();
                    let found = re.find_at(haystack, start);
                    assert_eq!(found, re.find_at(haystack, boundary), "{} {}", pattern, ctx);
                    assert!(found.map_or(true, |m| m.start() >= boundary), "{} {}", pattern, ctx);
                    assert_eq!(found.is_some(), re.is_match_at(haystack, start));
                    assert_eq!(
                        format!("{:?}", re.captures_at(haystack, start)),
                        format!("{:?}", re.captures_at(haystack, boundary)),
                        "{} {}", pattern, ctx
                    );
                }
                assert_eq!(
                    set.matches_at(haystack, start).iter().collect::<Vec<_>>(),
                    set.matches_at(haystack, boundary).iter().collect::<Vec<_>>(),
                    "{}", ctx
                );
            }
        }
    }

    fn start_one_past_the_end_finds_nothing() {
        // Where a caller lands after stepping over an empty match at the end.
        let re = Regex::new("").unwrap();
        let set = RegexSet::new(["", "$"]).unwrap();
        for haystack in ["", "é"] {
            let end = haystack.len();
            assert_eq!(re.find_at(haystack, end).unwrap().range(), end..end);
            assert!(set.matches_at(haystack, end).matched_all());

            assert!(re.find_at(haystack, end + 1).is_none());
            assert!(re.captures_at(haystack, end + 1).is_none());
            assert!(!re.is_match_at(haystack, end + 1));
            assert!(!set.is_match_at(haystack, end + 1));
            assert!(!set.matches_at(haystack, end + 1).matched_any());
        }
    }

    #[should_panic]
    fn find_start_out_of_range_panics() {
        Regex::new("").unwrap().find_at("ab", 4);
    }

    #[should_panic]
    fn set_is_match_start_out_of_range_panics() {
        RegexSet::empty().is_match_at("ab", 4);
    }

    #[should_panic]
    fn set_matches_start_out_of_range_panics() {
        RegexSet::empty().matches_at("ab", 4);
    }
}

/// `regex::bytes` is native-only, but its additions still have to be reachable
/// through this crate there.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn bytes_surface() {
    use regex_wasm_bindgen::bytes;
    let re: &'static bytes::Regex = bytes::regex!(r"(?-u)\xFF(a)");
    let caps = re.captures(b"\xFFa").unwrap();
    assert_eq!(caps.get_match().range(), 0..2);
}

/// Items the web backend must *not* have, because upstream does not: code using
/// one would compile for the web and break natively. This is a compile-time
/// check, and each half stops compiling if the item it is about appears.
fn _absent_items(caps: &Captures<'_>, locs: &CaptureLocations, set: &SetMatches) {
    // An inherent `is_empty` would win over this one and return a `bool`.
    struct NoSuchMethod;
    trait Fallback {
        fn is_empty(&self) -> NoSuchMethod {
            NoSuchMethod
        }
    }
    impl Fallback for Captures<'_> {}
    impl Fallback for CaptureLocations {}
    impl Fallback for SetMatches {}
    let _: [NoSuchMethod; 3] = [caps.is_empty(), locs.is_empty(), set.is_empty()];

    // If the type were `Clone`, both impls would apply and `_` would be
    // ambiguous.
    struct IsClone;
    trait NotClone<Marker> {
        fn check() {}
    }
    impl<T> NotClone<()> for T {}
    impl<T: Clone> NotClone<IsClone> for T {}
    <SetMatchesIntoIter as NotClone<_>>::check();
}

/// `Replacer` must be usable as a bound, not just through the blanket impls.
fn _replacer_bound<R: Replacer>(re: &Regex, haystack: &str, rep: R) -> String {
    re.replace_all(haystack, rep).into_owned()
}
