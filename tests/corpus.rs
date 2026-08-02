//! The conformance corpus, run against whatever backend this target has
//! (DESIGN.md 9.2 and 9.3).
//!
//! One file, two legs, and that is the whole point:
//!
//! * on the host, `regex_wasm_bindgen` *is* `regex`, so this run machine-checks
//!   the corpus itself -- no expectation below can drift from upstream reality;
//! * on `wasm32-unknown-unknown` under Node, the same expectations run against
//!   the web backend.
//!
//! Passing both means `us-on-web == upstream-on-native` for every entry, byte
//! offsets included.

#[path = "support/corpus.rs"]
mod corpus;

use regex_wasm_bindgen::{Regex, RegexBuilder};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

const CORE: &str = include_str!("corpus/core.toml");

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn conformance() {
    let cases = corpus::parse(CORE);
    assert!(cases.len() > 50, "the corpus looks truncated");
    let mut failures = Vec::new();
    for case in &cases {
        if let Err(msg) = run(case) {
            failures.push(format!("[{}] {}", case.name(), msg));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} corpus cases failed:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

fn build(case: &corpus::Case) -> Regex {
    let mut b = RegexBuilder::new(case.get("pattern").expect("pattern").as_str());
    b.case_insensitive(case.flag("case_insensitive"))
        .multi_line(case.flag("multi_line"))
        .dot_matches_new_line(case.flag("dot_matches_new_line"))
        .swap_greed(case.flag("swap_greed"))
        .ignore_whitespace(case.flag("ignore_whitespace"))
        .crlf(case.flag("crlf"))
        .octal(case.flag("octal"));
    if let Some(v) = case.get("unicode") {
        b.unicode(v.as_bool());
    }
    if let Some(v) = case.get("line_terminator") {
        b.line_terminator(v.as_int() as u8);
    }
    b.build()
        .unwrap_or_else(|e| panic!("[{}] failed to compile: {}", case.name(), e))
}

fn run(case: &corpus::Case) -> Result<(), String> {
    let re = build(case);
    let haystack = case.get("haystack").expect("haystack").as_str();

    let want = case.matches();
    let got: Vec<(usize, usize)> = re
        .find_iter(haystack)
        .map(|m| (m.start(), m.end()))
        .collect();
    if want != got {
        return Err(format!("matches: want {:?}, got {:?}", want, got));
    }

    // `is_match` must agree with whether `find_iter` produced anything.
    if re.is_match(haystack) == want.is_empty() {
        return Err(format!(
            "is_match: want {}, got {}",
            !want.is_empty(),
            re.is_match(haystack)
        ));
    }

    // Starting a search at each match's own offset must find that same match:
    // this is the `*_at` context-sensitivity contract.
    for &(s, e) in &want {
        match re.find_at(haystack, s) {
            Some(m) if (m.start(), m.end()) == (s, e) => {}
            other => {
                return Err(format!(
                    "find_at({}): want Some(({}, {})), got {:?}",
                    s,
                    s,
                    e,
                    other.map(|m| (m.start(), m.end()))
                ))
            }
        }
    }

    if let Some(want) = case.captures() {
        let got: Vec<corpus::Spans> = re
            .captures_iter(haystack)
            .map(|c| {
                (0..c.len())
                    .map(|i| c.get(i).map(|m| (m.start(), m.end())))
                    .collect()
            })
            .collect();
        if want != got {
            return Err(format!("captures: want {:?}, got {:?}", want, got));
        }
        if let Some(first) = want.first() {
            if re.captures_len() != first.len() {
                return Err(format!(
                    "captures_len: want {}, got {}",
                    first.len(),
                    re.captures_len()
                ));
            }
        }
    }

    if let Some(want) = case.get("split") {
        let want: Vec<&str> = want.as_array().iter().map(|v| v.as_str()).collect();
        let got: Vec<&str> = re.split(haystack).collect();
        if want != got {
            return Err(format!("split: want {:?}, got {:?}", want, got));
        }
    }

    if let Some(spec) = case.get("splitn") {
        let spec = spec.as_array();
        let limit = spec[0].as_int() as usize;
        let want: Vec<&str> = spec[1..].iter().map(|v| v.as_str()).collect();
        let got: Vec<&str> = re.splitn(haystack, limit).collect();
        if want != got {
            return Err(format!("splitn({}): want {:?}, got {:?}", limit, want, got));
        }
        // `SplitN` is documented `FusedIterator`; a limit above the piece count
        // used to re-emit the tail forever.
        let mut it = re.splitn(haystack, limit);
        let drained = it.by_ref().count();
        assert_eq!(drained, got.len());
        if it.next().is_some() {
            return Err(String::from("splitn yielded a value after returning None"));
        }
    }

    if let Some(spec) = case.get("replacen") {
        let spec = spec.as_array();
        let limit = spec[0].as_int() as usize;
        let (replacement, want) = (spec[1].as_str(), spec[2].as_str());
        let got = re.replacen(haystack, limit, replacement);
        if got != want {
            return Err(format!(
                "replacen({}, {:?}): want {:?}, got {:?}",
                limit, replacement, want, got
            ));
        }
    }

    if let Some(spec) = case.get("replace_all") {
        let spec = spec.as_array();
        let (replacement, want) = (spec[0].as_str(), spec[1].as_str());
        let got = re.replace_all(haystack, replacement);
        if got != want {
            return Err(format!(
                "replace_all({:?}): want {:?}, got {:?}",
                replacement, want, got
            ));
        }
    }

    Ok(())
}

/// `CaptureLocations` and `captures_read` must agree with `captures`.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn capture_locations_agree() {
    let re = Regex::new(r"(?<a>\w+)-(\d+)?").unwrap();
    let haystack = "abc-";
    let mut locs = re.capture_locations();
    let m = re.captures_read(&mut locs, haystack).expect("a match");
    assert_eq!((m.start(), m.end()), (0, 4));
    assert_eq!(locs.len(), re.captures_len());
    let caps = re.captures(haystack).expect("a match");
    for i in 0..re.captures_len() {
        assert_eq!(locs.get(i), caps.get(i).map(|m| (m.start(), m.end())));
    }
    assert_eq!(caps.name("a").map(|m| m.as_str()), Some("abc"));
    assert_eq!(&caps["a"], "abc");
    assert_eq!(
        re.capture_names().collect::<Vec<_>>(),
        vec![None, Some("a"), None]
    );
}

/// A failed search must clear the capture slots rather than leave the previous
/// match's offsets readable -- a silent wrong answer is exactly the failure mode
/// this crate otherwise avoids.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn captures_read_clears_on_miss() {
    let re = Regex::new(r"(a)(b)?").unwrap();
    let mut locs = re.capture_locations();
    assert!(re.captures_read(&mut locs, "ab").is_some());
    assert_eq!(locs.get(0), Some((0, 2)));
    assert_eq!(locs.get(1), Some((0, 1)));

    assert!(re.captures_read(&mut locs, "zzz").is_none());
    for i in 0..locs.len() {
        assert_eq!(locs.get(i), None, "slot {} survived a failed search", i);
    }

    // Same for the `*_at` form, whose failure path is reached by starting past
    // the only match.
    assert!(re.captures_read(&mut locs, "ab").is_some());
    assert!(re.captures_read_at(&mut locs, "ab", 2).is_none());
    for i in 0..locs.len() {
        assert_eq!(locs.get(i), None, "slot {} survived a failed search_at", i);
    }
}

/// `static_captures_len` follows upstream's structural rule, including the
/// alternation and zero-repetition cases.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn static_captures_len_matches_upstream() {
    for (pattern, want) in [
        ("(a)(b)", Some(3)),
        ("(a)|(b)", Some(2)),
        ("(a)?", None),
        ("(?:a)", Some(1)),
        ("(a){0}", Some(1)),
        ("(a){2}", Some(2)),
    ] {
        let re = Regex::new(pattern).unwrap();
        assert_eq!(re.static_captures_len(), want, "for {:?}", pattern);
    }
}

/// A `Regex` must be usable from a `static`, which is what makes the whole
/// `Send + Sync` design load-bearing.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn regex_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Regex>();

    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\d+").unwrap());
    assert_eq!(re.find("abc 123").map(|m| m.as_str()), Some("123"));
    // A clone shares the compiled handle rather than recompiling.
    assert_eq!(re.clone().find("42").map(|m| m.as_str()), Some("42"));
}

/// Escaping is observable output, and native re-exports upstream's `escape`
/// while the web backend uses our own, so the two must agree exactly.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn escape_round_trips() {
    for text in ["a.b*c", "[]{}()|^$", "\\", "a-b~c#d&e", "héllo ☃", ""] {
        let escaped = regex_wasm_bindgen::escape(text);
        let re = Regex::new(&escaped).unwrap_or_else(|e| panic!("{:?}: {}", escaped, e));
        assert_eq!(
            re.find(text).map(|m| m.as_str()),
            Some(text),
            "escape({:?}) = {:?} did not match its input",
            text,
            escaped
        );
    }
}
