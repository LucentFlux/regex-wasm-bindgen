//! Upstream `regex`'s own test suite, vendored and run against whatever
//! backend this target has.
//!
//! `tests/upstream/testdata/` is a verbatim copy of `testdata/` from the
//! `regex` 1.11.3 release -- exactly the files upstream's `tests/lib.rs`
//! loads -- and the two `default` runs below are ports of upstream's
//! `tests/suite_string.rs` and `tests/suite_string_set.rs`, pointed at this
//! crate instead of `regex`. Like the conformance corpus, the suite runs as
//! two legs:
//!
//! * on the host, `regex_wasm_bindgen` *is* `regex`, so this leg proves the
//!   vendored data and the ported harness still agree with upstream reality
//!   -- nothing is skipped here, ever;
//! * on `wasm32-unknown-unknown` under Node, the same expectations run
//!   against the web backend, minus the entries in [`SKIP_WEB`].
//!
//! The skip-list is the point of the exercise: every known divergence from
//! upstream becomes a named entry with a reason, and the list length is the
//! parity metric -- it should only shrink.

use regex_test::{CompiledRegex, Match, RegexTest, RegexTests, Span, TestResult, TestRunner};
use regex_wasm_bindgen::{RegexBuilder, RegexSetBuilder};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

/// Suite entries the web backend is known not to pass, as substrings of full
/// test names (`group/name/probe`), each with the reason it is here.
///
/// An entry belongs on this list only if it is a *documented* divergence --
/// a pattern the web backend rejects (SUPPORT.md), or a behavioural caveat
/// from README "Compatibility". A failure with no such story is a bug to fix,
/// not an entry to add.
/// Entries end in `/` so that `foo/repeat2/` cannot accidentally also skip
/// `foo/repeat2-no-multi/...` -- an over-broad entry silently hides coverage.
///
/// Every entry today is a *compile-time rejection*: the pattern builds
/// upstream and is refused by the web transpiler with an "unsupported on web
/// backend" error. No entry is a behavioural mismatch -- as of the initial
/// run, everything the web backend accepts, it answers identically to
/// upstream.
const SKIP_WEB: &[&str] = &[
    // A repetition whose body can match the empty string (`(a*)*`,
    // `(a|)+`, `X(.?){1,8}Y`, ...). JavaScript abandons empty iterations
    // instead of ending the loop, so these are rejected rather than
    // mistranslated.
    "crazy/greedy-many-many/",
    "crazy/greedy-many-optional/",
    "crazy/greedy-one-many-many/",
    "crazy/greedy-one-many-optional/",
    "crazy/greedy-range-many/",
    "crazy/greedy-range-min-many/",
    "crazy/lazy-many-many/",
    "crazy/lazy-many-optional/",
    "crazy/lazy-one-many-many/",
    "crazy/lazy-one-many-optional/",
    "crazy/lazy-range-many/",
    "crazy/lazy-range-min-many/",
    "empty/600/",
    "empty/610/",
    "fowler/basic/basic133/",
    "fowler/basic/basic134/",
    "fowler/basic/basic135/",
    "fowler/basic/basic140/",
    "fowler/basic/basic146/",
    "fowler/nullsubexpr/nullsubexpr10/",
    "fowler/nullsubexpr/nullsubexpr20/",
    "fowler/nullsubexpr/nullsubexpr21/",
    "fowler/nullsubexpr/nullsubexpr22/",
    "fowler/nullsubexpr/nullsubexpr23/",
    "fowler/nullsubexpr/nullsubexpr24/",
    "fowler/nullsubexpr/nullsubexpr25/",
    "fowler/nullsubexpr/nullsubexpr26/",
    "fowler/nullsubexpr/nullsubexpr27/",
    "fowler/nullsubexpr/nullsubexpr28/",
    "fowler/nullsubexpr/nullsubexpr29/",
    "fowler/nullsubexpr/nullsubexpr3/",
    "fowler/nullsubexpr/nullsubexpr30/",
    "fowler/nullsubexpr/nullsubexpr31/",
    "fowler/nullsubexpr/nullsubexpr32/",
    "fowler/nullsubexpr/nullsubexpr33/",
    "fowler/nullsubexpr/nullsubexpr34/",
    "fowler/nullsubexpr/nullsubexpr35/",
    "fowler/nullsubexpr/nullsubexpr36/",
    "fowler/nullsubexpr/nullsubexpr37/",
    "fowler/nullsubexpr/nullsubexpr38/",
    "fowler/nullsubexpr/nullsubexpr39/",
    "fowler/nullsubexpr/nullsubexpr4/",
    "fowler/nullsubexpr/nullsubexpr40/",
    "fowler/nullsubexpr/nullsubexpr41/",
    "fowler/nullsubexpr/nullsubexpr42/",
    "fowler/nullsubexpr/nullsubexpr43/",
    "fowler/nullsubexpr/nullsubexpr5/",
    "fowler/nullsubexpr/nullsubexpr6/",
    "fowler/nullsubexpr/nullsubexpr64/",
    "fowler/nullsubexpr/nullsubexpr65/",
    "fowler/nullsubexpr/nullsubexpr66/",
    "fowler/nullsubexpr/nullsubexpr68/",
    "fowler/nullsubexpr/nullsubexpr69/",
    "fowler/nullsubexpr/nullsubexpr7/",
    "fowler/nullsubexpr/nullsubexpr70/",
    "fowler/nullsubexpr/nullsubexpr8/",
    "fowler/nullsubexpr/nullsubexpr9/",
    "fowler/repetition/repetition-expensive100/",
    "fowler/repetition/repetition-expensive102/",
    "fowler/repetition/repetition-expensive104/",
    "fowler/repetition/repetition-expensive106/",
    "fowler/repetition/repetition-expensive108/",
    "fowler/repetition/repetition-expensive110/",
    "fowler/repetition/repetition-expensive112/",
    "fowler/repetition/repetition-expensive114/",
    "fowler/repetition/repetition-expensive90/",
    "fowler/repetition/repetition-expensive91/",
    "fowler/repetition/repetition-expensive92/",
    "fowler/repetition/repetition-expensive93/",
    "fowler/repetition/repetition-expensive94/",
    "fowler/repetition/repetition-expensive95/",
    "fowler/repetition/repetition-expensive96/",
    "fowler/repetition/repetition-expensive97/",
    "fowler/repetition/repetition-expensive98/",
    "multiline/repeat2/",
    "multiline/repeat2-crlf/",
    "multiline/repeat2-crlf-cr/",
    "multiline/repeat2-no-multi/",
    "multiline/repeat2-no-multi-crlf/",
    "multiline/repeat2-no-multi-crlf-cr/",
    "multiline/repeat3/",
    "multiline/repeat3-crlf/",
    "multiline/repeat3-crlf-cr/",
    "multiline/repeat3-no-multi/",
    "multiline/repeat3-no-multi-crlf/",
    "multiline/repeat3-no-multi-crlf-cr/",
    "overlapping/start-end-rep-all/",
    "regression/captures-after-dfa-premature-end-100/",
    "regression/i429-3-utf8/",
    // A repeated group containing a capture that some alternative leaves
    // unset. JavaScript clears capture groups on every iteration, so the
    // final capture values could not match upstream's.
    "fowler/nullsubexpr/nullsubexpr46/",
    "fowler/repetition/repetition15/",
    "fowler/repetition/repetition16/",
    "fowler/repetition/repetition18/",
    "fowler/repetition/repetition25/",
    "fowler/repetition/repetition26/",
    "fowler/repetition/repetition28/",
    "fowler/repetition/repetition35/",
    "fowler/repetition/repetition36/",
    "fowler/repetition/repetition38/",
    "fowler/repetition/repetition46/",
    "fowler/repetition/repetition47/",
    "fowler/repetition/repetition50/",
    "fowler/repetition/repetition57/",
    "fowler/repetition/repetition59/",
    "fowler/repetition/repetition61/",
    "fowler/repetition/repetition68/",
    "fowler/repetition/repetition70/",
    "fowler/repetition/repetition73/",
    "fowler/repetition/repetition80/",
    "fowler/repetition/repetition81/",
    "fowler/repetition/repetition83/",
    // `\p{...}` properties with no JavaScript equivalent: JS `RegExp` exposes
    // no Grapheme_Cluster_Break, Sentence_Break or Word_Break properties, and
    // shipping their tables would defeat the crate's purpose.
    "unicode/class-gcb1/",
    "unicode/class-gcb2/",
    "unicode/class-gcb3/",
    "unicode/class-gcb5/",
    "unicode/class-gcb6/",
    "unicode/class-sentence-break1/",
    "unicode/class-sentence-break2/",
    "unicode/class-sentence-break3/",
    "unicode/class-sentence-break4/",
    "unicode/class-sentence-break5/",
    "unicode/class-word-break1/",
    "unicode/class-word-break2/",
    "unicode/class-word-break3/",
    "unicode/class-word-break4/",
    "unicode/class-word-break5/",
];

/// The native leg runs everything: it is the machine-check that the vendored
/// testdata and the ported harness match upstream, so it must never skip.
fn skip_list() -> &'static [&'static str] {
    if cfg!(target_arch = "wasm32") {
        SKIP_WEB
    } else {
        &[]
    }
}

/// The same load list as upstream's `tests/lib.rs`.
fn suite() -> RegexTests {
    let mut tests = RegexTests::new();
    macro_rules! load {
        ($name:expr) => {{
            const DATA: &[u8] = include_bytes!(concat!("upstream/testdata/", $name, ".toml"));
            tests
                .load_slice($name, DATA)
                .unwrap_or_else(|e| panic!("failed to load {}: {}", $name, e));
        }};
    }

    load!("anchored");
    load!("bytes");
    load!("crazy");
    load!("crlf");
    load!("earliest");
    load!("empty");
    load!("expensive");
    load!("flags");
    load!("iter");
    load!("leftmost-all");
    load!("line-terminator");
    load!("misc");
    load!("multiline");
    load!("no-unicode");
    load!("overlapping");
    load!("regression");
    load!("set");
    load!("substring");
    load!("unicode");
    load!("utf8");
    load!("word-boundary");
    load!("word-boundary-special");
    load!("fowler/basic");
    load!("fowler/nullsubexpr");
    load!("fowler/repetition");

    tests
}

/// Upstream `tests/suite_string.rs`, against this crate's `Regex`.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn suite_string() {
    let mut runner = TestRunner::new().unwrap();
    runner
        .expand(&["is_match", "find", "captures"], |test| test.compiles())
        .blacklist_iter(skip_list())
        .test_iter(suite().iter(), string_compiler)
        .assert();
}

/// Upstream `tests/suite_string_set.rs`, against this crate's `RegexSet`.
#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test)]
fn suite_string_set() {
    let mut runner = TestRunner::new().unwrap();
    runner
        .expand(&["is_match", "which"], |test| test.compiles())
        .blacklist_iter(skip_list())
        .test_iter(suite().iter(), set_compiler)
        .assert();
}

fn run_string_test(re: &regex_wasm_bindgen::Regex, test: &RegexTest) -> TestResult {
    let hay = match std::str::from_utf8(test.haystack()) {
        Ok(hay) => hay,
        Err(err) => {
            return TestResult::fail(&format!("haystack is not valid UTF-8: {}", err));
        }
    };
    match test.additional_name() {
        "is_match" => TestResult::matched(re.is_match(hay)),
        "find" => TestResult::matches(
            re.find_iter(hay)
                .take(test.match_limit().unwrap_or(usize::MAX))
                .map(|m| Match {
                    id: 0,
                    span: Span {
                        start: m.start(),
                        end: m.end(),
                    },
                }),
        ),
        "captures" => {
            let it = re
                .captures_iter(hay)
                .take(test.match_limit().unwrap_or(usize::MAX))
                .map(|caps| testify_captures(&caps));
            TestResult::captures(it)
        }
        name => TestResult::fail(&format!("unrecognized test name: {}", name)),
    }
}

/// Upstream's `compiler` from `tests/suite_string.rs`, verbatim except for the
/// crate it builds. The skips here are *API-shape* skips -- probes the plain
/// `Regex` API cannot express on any backend -- and are the same on both legs.
/// Web-backend divergences do not belong here; they go in [`SKIP_WEB`].
fn string_compiler(test: &RegexTest, _patterns: &[String]) -> anyhow::Result<CompiledRegex> {
    let skip = Ok(CompiledRegex::skip());

    // Regex supports one pattern only.
    let pattern = match test.regexes().len() {
        1 => &test.regexes()[0],
        _ => return skip,
    };
    // We only test is_match, find_iter and captures_iter. All of those are
    // leftmost searches.
    if !matches!(test.search_kind(), regex_test::SearchKind::Leftmost) {
        return skip;
    }
    // The top-level single-pattern regex API always uses leftmost-first.
    if !matches!(test.match_kind(), regex_test::MatchKind::LeftmostFirst) {
        return skip;
    }
    // The top-level regex API always runs unanchored searches. ... But we can
    // handle tests that are anchored but have only one match.
    if test.anchored() && test.match_limit() != Some(1) {
        return skip;
    }
    // We don't support tests with explicit search bounds. We could probably
    // support this by using the 'find_at' (and such) APIs.
    let bounds = test.bounds();
    if !(bounds.start == 0 && bounds.end == test.haystack().len()) {
        return skip;
    }
    // The Regex API specifically does not support disabling UTF-8 mode because
    // it can only search &str which is always valid UTF-8.
    if !test.utf8() {
        return skip;
    }
    // If the test requires Unicode but the Unicode feature isn't enabled,
    // skip it. This is a little aggressive, but the test suite doesn't
    // have any easy way of communicating which Unicode features are needed.
    if test.unicode() && !cfg!(feature = "unicode") {
        return skip;
    }
    // Not `?`: without the `std` feature the native `Error` has no
    // `std::error::Error` impl for anyhow to convert through.
    let re = RegexBuilder::new(pattern)
        .case_insensitive(test.case_insensitive())
        .unicode(test.unicode())
        .line_terminator(test.line_terminator())
        .build()
        .map_err(|err| anyhow::anyhow!("{}", err))?;
    Ok(CompiledRegex::compiled(move |test| {
        run_string_test(&re, test)
    }))
}

fn run_set_test(re: &regex_wasm_bindgen::RegexSet, test: &RegexTest) -> TestResult {
    let hay = match std::str::from_utf8(test.haystack()) {
        Ok(hay) => hay,
        Err(err) => {
            return TestResult::fail(&format!("haystack is not valid UTF-8: {}", err));
        }
    };
    match test.additional_name() {
        "is_match" => TestResult::matched(re.is_match(hay)),
        "which" => TestResult::which(re.matches(hay).iter()),
        name => TestResult::fail(&format!("unrecognized test name: {}", name)),
    }
}

/// Upstream's `compiler` from `tests/suite_string_set.rs`, same deal as
/// [`string_compiler`].
fn set_compiler(test: &RegexTest, _patterns: &[String]) -> anyhow::Result<CompiledRegex> {
    let skip = Ok(CompiledRegex::skip());

    // The top-level RegexSet API only supports "overlapping" semantics.
    if !matches!(test.search_kind(), regex_test::SearchKind::Overlapping) {
        return skip;
    }
    // The top-level RegexSet API only supports "all" semantics.
    if !matches!(test.match_kind(), regex_test::MatchKind::All) {
        return skip;
    }
    // The top-level RegexSet API always runs unanchored searches.
    if test.anchored() {
        return skip;
    }
    // We don't support tests with explicit search bounds.
    let bounds = test.bounds();
    if !(bounds.start == 0 && bounds.end == test.haystack().len()) {
        return skip;
    }
    // The RegexSet API specifically does not support disabling UTF-8 mode
    // because it can only search &str which is always valid UTF-8.
    if !test.utf8() {
        return skip;
    }
    // If the test requires Unicode but the Unicode feature isn't enabled,
    // skip it. This is a little aggressive, but the test suite doesn't
    // have any easy way of communicating which Unicode features are needed.
    if test.unicode() && !cfg!(feature = "unicode") {
        return skip;
    }
    let re = RegexSetBuilder::new(test.regexes())
        .case_insensitive(test.case_insensitive())
        .unicode(test.unicode())
        .line_terminator(test.line_terminator())
        .build()
        .map_err(|err| anyhow::anyhow!("{}", err))?;
    Ok(CompiledRegex::compiled(move |test| run_set_test(&re, test)))
}

/// Convert `Captures` into the test suite's capture values.
fn testify_captures(caps: &regex_wasm_bindgen::Captures<'_>) -> regex_test::Captures {
    let spans = caps.iter().map(|group| {
        group.map(|m| Span {
            start: m.start(),
            end: m.end(),
        })
    });
    // This unwrap is OK because we assume our 'caps' represents a match, and
    // a match always gives a non-zero number of groups with the first group
    // being non-None.
    regex_test::Captures::new(0, spans).unwrap()
}
