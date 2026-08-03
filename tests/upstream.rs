use regex_test::{CompiledRegex, Match, RegexTest, RegexTests, Span, TestResult, TestRunner};
use regex_wasm_bindgen::{RegexBuilder, RegexSetBuilder};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test;

// Entries end in `/` to prevent prefix collisions (e.g. `foo/repeat2/` vs `foo/repeat2-no-multi/`).
const SKIP_WEB: &[&str] = &[
    // Repeated conditional capture.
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
    // Unicode properties with no JS equivalent.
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

fn skip_list() -> &'static [&'static str] {
    if cfg!(target_arch = "wasm32") {
        SKIP_WEB
    } else {
        &[]
    }
}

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

fn string_compiler(test: &RegexTest, _patterns: &[String]) -> anyhow::Result<CompiledRegex> {
    let skip = Ok(CompiledRegex::skip());

    let pattern = match test.regexes().len() {
        1 => &test.regexes()[0],
        _ => return skip,
    };
    if !matches!(test.search_kind(), regex_test::SearchKind::Leftmost) {
        return skip;
    }
    if !matches!(test.match_kind(), regex_test::MatchKind::LeftmostFirst) {
        return skip;
    }
    if test.anchored() && test.match_limit() != Some(1) {
        return skip;
    }
    let bounds = test.bounds();
    if !(bounds.start == 0 && bounds.end == test.haystack().len()) {
        return skip;
    }
    if !test.utf8() {
        return skip;
    }
    if test.unicode() && !cfg!(feature = "unicode") {
        return skip;
    }
    // Without `std`, native `Error` lacks `std::error::Error`, so convert via `map_err` instead of `?`.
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

fn set_compiler(test: &RegexTest, _patterns: &[String]) -> anyhow::Result<CompiledRegex> {
    let skip = Ok(CompiledRegex::skip());

    if !matches!(test.search_kind(), regex_test::SearchKind::Overlapping) {
        return skip;
    }
    if !matches!(test.match_kind(), regex_test::MatchKind::All) {
        return skip;
    }
    if test.anchored() {
        return skip;
    }
    let bounds = test.bounds();
    if !(bounds.start == 0 && bounds.end == test.haystack().len()) {
        return skip;
    }
    if !test.utf8() {
        return skip;
    }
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

fn testify_captures(caps: &regex_wasm_bindgen::Captures<'_>) -> regex_test::Captures {
    let spans = caps.iter().map(|group| {
        group.map(|m| Span {
            start: m.start(),
            end: m.end(),
        })
    });
    regex_test::Captures::new(0, spans).unwrap()
}
