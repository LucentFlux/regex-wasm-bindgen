//! API-parity test (DESIGN.md 11, M5).
//!
//! Exercises every public item this crate promises, and compiles on *both*
//! backends: on the host it type-checks against the real `regex` re-export, on
//! `wasm32-unknown-unknown` against the hand-written web backend. A signature
//! that drifts on one side stops compiling.

use std::borrow::Cow;

use regex_wasm_bindgen::{
    escape, CaptureLocations, CaptureMatches, CaptureNames, Captures, Error, Match, Matches,
    NoExpand, Regex, RegexBuilder, RegexSet, RegexSetBuilder, Replacer, ReplacerRef, SetMatches,
    SetMatchesIntoIter, SetMatchesIter, Split, SplitN, SubCaptureMatches,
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

/// `Replacer` must be usable as a bound, not just through the blanket impls.
fn _replacer_bound<R: Replacer>(re: &Regex, haystack: &str, rep: R) -> String {
    re.replace_all(haystack, rep).into_owned()
}
