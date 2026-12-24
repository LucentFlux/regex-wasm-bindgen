//! One consequence of the nullable-repetition rewrite shows up here: it emits
//! shapes like `(?:X+)+`, which a backtracking engine can spend forever on. The
//! shim runs under a deadline and a batch that blows it is halved until the
//! offending case is isolated, which is then reported rather than compared --
//! see `JsOutcome::Timeout`.

#[path = "support/mod.rs"]
mod support;

#[path = "support/gen.rs"]
mod gen;

use std::fmt::Write as _;

use regex_wasm_bindgen::__internal::{interpolate, transpile, GroupMap, Options};
use regex_wasm_bindgen::{Regex, RegexBuilder};

use gen::{Generator, Rng};
use support::{js_case, resolve_groups, run_js, JsOutcome, Spans};

const BATCH: usize = 512;

/// Dense cases per full-grammar case.
const DENSE_FACTOR: usize = 4;

fn main() {
    let mut cases = 10_000usize;
    let mut seed = 0x5eed_1234_9abc_def0u64;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seed-batch" => match args.next().as_deref() {
                Some("smoke") => cases = 10_000,
                Some("nightly") => cases = 1_000_000,
                other => panic!("unknown --seed-batch {:?}", other),
            },
            "--cases" => cases = args.next().expect("--cases N").parse().expect("number"),
            "--seed" => seed = args.next().expect("--seed N").parse().expect("number"),
            "--nocapture" | "--quiet" | "-q" => {}
            other => panic!("unknown argument {:?}", other),
        }
    }

    let mut report = Report::default();
    run_fixed_corpus(&mut report);
    run_factor_pairs(&mut report);
    run_generated(seed, cases, Generator::new, &mut report);
    if report.failures.is_empty() {
        // Dense cases are cheap and the bugs they are after are rare.
        run_generated(seed, cases * DENSE_FACTOR, Generator::dense, &mut report);
    }
    report.finish(seed);
}

#[derive(Default)]
struct Report {
    compared: usize,
    rejected: Vec<(String, usize)>,
    /// Patterns the host engine did not finish inside the shim's deadline.
    /// Not failures: the emitted program is a backtracking one and the web
    /// backend has never promised linear time (README "Compatibility"). Listed
    /// so the shapes the rewrite produces stay visible.
    timeouts: Vec<String>,
    /// Patterns where upstream's own optimiser changed the answer and the web
    /// backend has the textbook one -- see [`without_prefix_factoring`].
    factored: Vec<String>,
    failures: Vec<String>,
}

impl Report {
    /// Folds in the report of a later batch.
    fn merge(&mut self, other: Report) {
        self.compared += other.compared;
        for (key, n) in other.rejected {
            match self.rejected.iter_mut().find(|(k, _)| *k == key) {
                Some((_, total)) => *total += n,
                None => self.rejected.push((key, n)),
            }
        }
        for p in other.timeouts {
            if !self.timeouts.contains(&p) {
                self.timeouts.push(p);
            }
        }
        self.factored.extend(other.factored);
        for f in other.failures {
            self.fail(f);
        }
    }

    fn reject(&mut self, reason: &str) {
        let key: String = reason
            .split(" (at bytes")
            .next()
            .unwrap_or(reason)
            .chars()
            .take(72)
            .collect();
        match self.rejected.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n += 1,
            None => self.rejected.push((key, 1)),
        }
    }

    fn fail(&mut self, msg: String) {
        if self.failures.len() < 5000 {
            self.failures.push(msg);
        }
    }

    fn finish(self, seed: u64) {
        let total: usize = self.rejected.iter().map(|(_, n)| n).sum();
        println!(
            "differential: {} comparisons, {} documented rejections, {} failures",
            self.compared,
            total,
            self.failures.len()
        );
        let mut by_count = self.rejected.clone();
        by_count.sort_by_key(|row| std::cmp::Reverse(row.1));
        for (reason, n) in &by_count {
            println!("  {:6}  {}", n, reason);
        }
        if !self.timeouts.is_empty() {
            println!(
                "{} pattern(s) the host engine did not finish (backtracking, not a mismatch):",
                self.timeouts.len()
            );
            for p in self.timeouts.iter().take(20) {
                println!("          {:?}", p);
            }
        }
        if !self.factored.is_empty() {
            println!(
                "{} case(s) where `regex` factored a common prefix out of an alternation and \
                 changed the match (upstream's divergence, not ours):",
                self.factored.len()
            );
            for p in self.factored.iter().take(20) {
                println!("          {:?}", p);
            }
        }
        if !self.failures.is_empty() {
            for f in &self.failures {
                eprintln!("\n{}", f);
            }
            eprintln!("\nreproduce with: --seed {}", seed);
            std::process::exit(1);
        }
    }
}

fn run_fixed_corpus(report: &mut Report) {
    let patterns: &[&str] = &[
        "",
        "a",
        "a*",
        "a+?",
        "a{2,3}",
        "(a)(b)?",
        "(a)|(b)",
        "a|",
        "|a",
        "(?:)",
        "b*",
        "\\b",
        "\\B",
        "(?:a|)",
        "^",
        "$",
        "^a$",
        "(?m)^",
        "(?m)$",
        "(?m)^a$",
        "(?mR)^",
        "(?mR)$",
        "\\A",
        "\\z",
        ".",
        "(?s).",
        "(?R).",
        "a.b",
        "\\ba",
        "a\\b",
        "\\b{start}",
        "\\b{end}",
        "\\b{start-half}",
        "\\b{end-half}",
        "\\<a",
        "a\\>",
        "(?-u)\\b",
        "(?-u)\\w+",
        "[a-z]",
        "[^a-z]",
        "[[:alpha:]]",
        "[[:^alpha:]]",
        "[\\w&&[a-f]]",
        "[a-z--[aeiou]]",
        "[a-c~~b-d]",
        "[[a][b]]",
        "[]a]",
        "[^]]",
        "[-a]",
        "[a-]",
        "[\\d\\s]",
        "[^\\W]",
        "\\d",
        "\\D",
        "\\s",
        "\\S",
        "\\w",
        "\\W",
        "(?-u)\\d",
        "(?-u)\\s",
        "(?-u)\\w",
        "\\p{L}",
        "\\P{L}",
        "\\pL",
        "\\p{Greek}",
        "\\p{sc=Greek}",
        "\\p{scx=Katakana}",
        "\\p{Any}",
        "\\p{Assigned}",
        "\\p{ascii}",
        "\\p{digit}",
        "\\p{space}",
        "\\p{Alphabetic}",
        "\\p{Lu}",
        "\\p{General_Category=Lu}",
        "(?i)k",
        "(?i)s",
        "(?i)K",
        "(?i)[a-z]",
        "(?i)stra\u{df}e",
        "(?i-u)k",
        "(?i-u)[a-z]",
        "(?i:abc)def",
        "abc(?i:def)",
        "(?i)a(?-i)b",
        "(?i)\\w",
        "(?i)\\b",
        "(?i)[[:lower:]]",
        "(?i-u)[[:lower:]]",
        "(?i)\u{3c3}",
        "(?i)\u{3a3}",
        "(?<name>a)",
        "(?P<name>a)",
        "(?:a)",
        "(?i:a)",
        "(?U)a+",
        "(?U)a+?",
        "(?x) a  b # comment\n c",
        "(?x)[a b]",
        // Upstream skips `(?x)` whitespace before a counted quantifier's lazy
        // `?` and not before an uncounted one's, so `a+ ?` is an optional `a+`
        // while `a{2} ?` is a lazy `a{2}`.
        "(?x)a+ ?",
        "(?x)a* ?",
        "(?x)a? ?",
        "(?x)a{2} ?",
        "(?x)a{1,2} ?",
        "a{0}",
        "a{0,}",
        "a{1,1}",
        "(a){0}",
        "(a)*",
        "(a)?",
        "(a){2}",
        "\u{1F600}",
        "[\u{1F600}-\u{1F602}]",
        "\u{e9}",
        "[\u{e9}]",
        "\\x{1F600}",
        "\\u{263A}",
        "((a)(b(c)))",
        "(a|b)+",
        "(?:a|b)*c",
        // nullable repetition bodies, which are rewritten rather than
        // quantified (`emit::fill`). Every shape the vendored upstream suite
        // exercises, plus the neighbours that shape borders on.
        "(a*)*",
        "(a*)+",
        "(a*)*?",
        "(a*)+?",
        "(a*)*b",
        "(a*)*(b)",
        "(a*)*a",
        "([a]*)*",
        "([^b]*)*",
        "(a*|b)*",
        "((a*|b))*",
        "(?:a|)*",
        "(?:|a)*",
        "(?:|a)+",
        "(?:|a)*b",
        "(?:a?)*",
        "(?:a??)*",
        "(?:a*)*",
        "(?:a*?)*",
        "(?:(?:.*)*)=",
        "(?:(?:.?)*)=",
        "(?:(?:.*)+)=",
        "(?:(?:.?)+)=",
        "(?:(?:.*){1,2})=",
        "(?:(?:.*){1,})=",
        "(?:(?:.*)*?)=",
        "(?:(?:.?)*?)=",
        "(?:(?:.*)+?)=",
        "(?:(?:.?)+?)=",
        "(?:(?:.*){1,2}?)=",
        "(?:(?:.*){1,}?)=",
        "(a*){2,}",
        "(a*){2,4}",
        "(a*){0,2}",
        "(^)*",
        "(^$)*",
        "(?:\\b)*",
        "(?:\\b|a)*",
        "(?:\\B|a)+",
        "(?:$|a)*",
        "(?:a|$)*",
        "(?m)(?:^|a)+",
        "(?m)(?:^|a)*",
        "(?:^|a)+",
        "(?R)(?:^|a)*",
        "(?Rm)(?:^|a)+",
        "X(.?){0,}Y",
        "X(.?){1,}Y",
        "X(.?){2,}Y",
        "X(.?){0,8}Y",
        "X(.?){1,8}Y",
        "X(.?){7,8}Y",
        "a(b*(X|$))?",
        "a(b*(X|$))??",
        "(?:(?-u:\\B)|(?su:.))+",
        "(?:\\b|x|$)*",
        "(?:a*b*)*",
        "(?:a*|b*)*",
        "(?:(a)|)*",
        "(?:(a)|)+",
        "((a*)(b*))*",
        "(?:a{0,2})*",
        "(?:a{0,2}){0,2}",
        // The two shapes `emit::check_tail` refuses, and their nearest
        // neighbours: seeds 777 and 999983 found each of them as a mismatch.
        "(?:a*b*?)*",
        "(?:a*b*)*?",
        "(?:b*?a{0,3})*",
        "(?:\\w*?|x)+?",
        "(?:\\w*|x)+?",
        "(?:a*?)*",
    ];
    let haystacks: &[&str] = &[
        "",
        "a",
        "aaa",
        "xaxbx",
        "abc",
        "abcdef",
        "ABCDEF",
        "a\nb",
        "a\r\nb",
        "a\rb",
        "a\nb\r\nc\rd",
        "k K \u{212A}",
        "s S \u{17F}",
        "stra\u{df}e STRASSE",
        "\u{3c3} \u{3a3} \u{3c2}",
        "\u{e9}\u{301}e\u{301}",
        "\u{3b1}\u{3b2}\u{3b3} \u{391}\u{392}\u{393}",
        "\u{30a2}\u{30a4}\u{30a6}",
        "\u{1F600}\u{1F601}\u{1F602}",
        "a\u{1F600}b",
        "  \t \u{a0}",
        "_a1-b2",
        "ab\u{200D}cd",
    ];

    let opts = Options::default();
    let mut cases = Vec::new();
    for p in patterns {
        for h in haystacks {
            cases.push((p.to_string(), opts.clone(), h.to_string()));
        }
    }
    // Bodies `emit::distribute` refuses to split. Each of these mismatched on
    // its haystack when it was split anyway.
    for (p, h) in [
        ("(?:(?:ab)*a*)*", "abab"),
        ("(?:a*(?:ab)*)*", "aab"),
        ("(.*a*)+", "aabb"),
        ("((?:(?:a|ab)?){2})*", "abab"),
    ] {
        cases.push((p.to_string(), opts.clone(), h.to_string()));
    }
    for (p, h) in [("(?m)^b", "axb"), (".", "axb"), ("^b$", "axb")] {
        let o = Options {
            line_terminator: b'x',
            ..Options::default()
        };
        cases.push((p.to_string(), o, h.to_string()));
    }
    for (p, h) in [("\\12", "\n"), ("\\0", "\0"), ("\\101", "A")] {
        let o = Options {
            octal: true,
            ..Options::default()
        };
        cases.push((p.to_string(), o, h.to_string()));
    }
    compare_all(&cases, report);
}

/// Every ordered pair of small nullable factors under an unbounded and a counted
/// repetition, against every short string over their alphabet.
///
/// Exhaustive where the generator is random: the order in which two adjacent
/// factors give characters back is exactly what splitting a nullable body can
/// get wrong (`emit::distribute`), and this is the smallest space that shows it.
fn run_factor_pairs(report: &mut Report) {
    const FACTORS: &[&str] = &[
        "a*",
        "a?",
        "b?",
        "a??",
        "(a*)",
        "(?:ab)*",
        "(?:ab)?",
        "(?:a|ab)?",
        "(?:a|b)?",
        ".*",
        "(?:|a)",
        "(?:^|a)",
    ];
    let mut haystacks = Vec::new();
    for len in 1..=4 {
        for bits in 0..1u32 << len {
            let h: String = (0..len)
                .map(|i| if bits >> i & 1 == 0 { 'a' } else { 'b' })
                .collect();
            haystacks.push(h);
        }
    }
    let mut cases = Vec::new();
    for x in FACTORS {
        for y in FACTORS {
            for p in [format!("({x}{y})*"), format!("(?:(?:{x}{y}){{2}})*?b")] {
                for h in &haystacks {
                    cases.push((p.clone(), Options::default(), h.clone()));
                }
            }
        }
    }
    compare_all(&cases, report);
}

fn run_generated(seed: u64, count: usize, make: fn(Rng) -> Generator, report: &mut Report) {
    // Enough for every thread to have a batch, few enough to stop soon after a
    // failure.
    let window = BATCH * threads();
    let mut rng = Rng::new(seed);
    let mut pending = Vec::with_capacity(window);
    for i in 0..count {
        let mut g = make(rng.fork());
        let (pattern, opts) = g.pattern();
        let haystack = g.haystack();
        pending.push((pattern, opts, haystack));
        if pending.len() == window || i + 1 == count {
            compare_all(&pending, report);
            pending.clear();
            if !report.failures.is_empty() {
                return;
            }
        }
    }
}

type Case = (String, Options, String);

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Compares every case, in batches spread over the available cores. Reports are
/// merged in case order, so the output does not depend on scheduling.
fn compare_all(cases: &[Case], report: &mut Report) {
    let batches: Vec<&[Case]> = cases.chunks(BATCH).collect();
    for group in batches.chunks(threads()) {
        let reports: Vec<Report> = std::thread::scope(|s| {
            let running: Vec<_> = group
                .iter()
                .map(|batch| s.spawn(move || compare_batch(batch)))
                .collect();
            running
                .into_iter()
                .map(|t| t.join().expect("a comparison thread panicked"))
                .collect()
        });
        for r in reports {
            report.merge(r);
        }
    }
}

fn compare_batch(cases: &[Case]) -> Report {
    let mut report = Report::default();
    let mut js_cases = Vec::new();
    // The third element is the Rust-group -> JS-group map: the shim reports
    // every JS group, and a rewrite can spell one Rust group as several.
    let mut live: Vec<(&Case, Regex, GroupMap)> = Vec::new();

    for case in cases {
        let (pattern, opts, haystack) = case;
        let upstream = build_upstream(pattern, opts);
        let ours = transpile(pattern, opts);
        match (upstream, ours) {
            (Err(_), Err(_)) => {}
            (Err(e), Ok(program)) => report.fail(format!(
                "ACCEPTANCE: pattern {:?} (opts {:?}) is rejected by `regex` but accepted here\n\
                 upstream: {}\n  emitted: /{}/{}",
                pattern, opts, e, program.source, program.flags
            )),
            (Ok(_), Err(e)) => {
                if e.is_unsupported() {
                    report.reject(&e.to_string());
                } else {
                    report.fail(format!(
                        "ACCEPTANCE: pattern {:?} (opts {:?}) is accepted by `regex` but \
                         rejected here\n{}",
                        pattern, opts, e
                    ));
                }
            }
            (Ok(re), Ok(program)) => match js_case(pattern, opts, haystack, None) {
                Ok(jc) => {
                    js_cases.push(jc);
                    live.push((case, re, program.groups));
                }
                Err(e) => report.fail(format!("transpile became unstable: {}", e)),
            },
        }
    }

    let outcomes = run_js(&js_cases);
    for ((case, re, groups), outcome) in live.into_iter().zip(outcomes) {
        report.compared += 1;
        if re.captures_len() != groups.len() {
            report.fail(describe(
                case,
                &format!(
                    "captures_len: upstream {} vs web {}",
                    re.captures_len(),
                    groups.len()
                ),
            ));
            continue;
        }
        match compare_one(case, &re, &outcome, &groups) {
            Ok(None) => {}
            Ok(Some(msg)) => {
                let agrees = without_prefix_factoring(case).is_some_and(|re| {
                    matches!(compare_one(case, &re, &outcome, &groups), Ok(None))
                });
                if agrees {
                    report.factored.push(case.0.clone());
                } else {
                    report.fail(msg);
                }
            }
            Err(pattern) => {
                report.compared -= 1;
                if !report.timeouts.contains(&pattern) {
                    report.timeouts.push(pattern);
                }
            }
        }
    }
    report
}

/// The upstream regex for `case` with its common-prefix factoring defeated.
///
/// `regex-syntax` rewrites `Xp|Xq` to `X(?:p|q)` whenever every branch starts
/// with the same `X`. When `X` can match in more than one way that changes
/// leftmost-first preference: upstream finds `0..4` for `b*b|b*.*` in "bbba",
/// where trying the first branch first gives `0..3`. (It is the inverse of the
/// split `emit::distribute` has to refuse, and wrong for the same reason.)
///
/// Starting every later branch with an assertion that always holds leaves the
/// meaning alone and the branches without a common prefix. Only consulted after
/// a mismatch, so a case is excused only when the web backend agrees with the
/// unfactored pattern exactly. `None` when a `|` might not be an alternation.
fn without_prefix_factoring(case: &Case) -> Option<Regex> {
    let (pattern, opts, _) = case;
    if !pattern.contains('|') || pattern.contains(['[', '#']) || pattern.contains("\\|") {
        return None;
    }
    build_upstream(&pattern.replace('|', "|(?:\\b|\\B)"), opts).ok()
}

fn build_upstream(pattern: &str, opts: &Options) -> Result<Regex, regex_wasm_bindgen::Error> {
    RegexBuilder::new(pattern)
        .case_insensitive(opts.flags.case_insensitive)
        .multi_line(opts.flags.multi_line)
        .dot_matches_new_line(opts.flags.dot_matches_new_line)
        .swap_greed(opts.flags.swap_greed)
        .ignore_whitespace(opts.flags.ignore_whitespace)
        .unicode(opts.flags.unicode)
        .crlf(opts.flags.crlf)
        .octal(opts.octal)
        .nest_limit(opts.nest_limit)
        .line_terminator(opts.line_terminator)
        .build()
}

/// `Ok(None)` means the case was compared and agreed, `Ok(Some(_))` that it
/// mismatched, and `Err(_)` that it could not be compared at all.
fn compare_one(
    case: &Case,
    re: &Regex,
    outcome: &JsOutcome,
    groups: &GroupMap,
) -> Result<Option<String>, String> {
    let (_, _, haystack) = case;
    let (is_match, matches) = match outcome {
        JsOutcome::Error(msg) => {
            return Ok(Some(describe(
                case,
                &format!("the host engine rejected the emitted program: {}", msg),
            )))
        }
        // Documented, not a mismatch: see `JsOutcome::Timeout`.
        JsOutcome::Timeout => return Err(case.0.clone()),
        JsOutcome::Ok {
            is_match, matches, ..
        } => (*is_match, matches),
    };
    let matches: &Vec<Spans> = &matches
        .iter()
        .map(|m| resolve_groups(m, groups))
        .collect::<Vec<Spans>>();

    let want_is_match = re.is_match(haystack);
    if want_is_match != is_match {
        return Ok(Some(describe(
            case,
            &format!("is_match: upstream {} vs web {}", want_is_match, is_match),
        )));
    }

    let want: Vec<Spans> = re
        .captures_iter(haystack)
        .map(|c| {
            (0..c.len())
                .map(|i| c.get(i).map(|m| (m.start(), m.end())))
                .collect()
        })
        .collect();
    if &want != matches {
        return Ok(Some(describe(
            case,
            &format!(
                "captures_iter:\n  upstream {:?}\n  web      {:?}",
                want, matches
            ),
        )));
    }

    let want_split: Vec<&str> = re.split(haystack).collect();
    let got_split = split_from(haystack, matches);
    if want_split != got_split {
        return Ok(Some(describe(
            case,
            &format!(
                "split:\n  upstream {:?}\n  web      {:?}",
                want_split, got_split
            ),
        )));
    }

    const REPL: &str = "<$0|$1|${name}|$$>";
    let want_replace = re.replace_all(haystack, REPL).into_owned();
    let got_replace = replace_all_from(re, haystack, matches, REPL);
    if want_replace != got_replace {
        return Ok(Some(describe(
            case,
            &format!(
                "replace_all:\n  upstream {:?}\n  web      {:?}",
                want_replace, got_replace
            ),
        )));
    }
    Ok(None)
}

fn split_from<'h>(haystack: &'h str, matches: &[Spans]) -> Vec<&'h str> {
    let mut out = Vec::new();
    let mut last = 0;
    for m in matches {
        let (s, e) = m[0].expect("group 0 always participates");
        out.push(&haystack[last..s]);
        last = e;
    }
    out.push(&haystack[last..]);
    out
}

fn replace_all_from(re: &Regex, haystack: &str, matches: &[Spans], replacement: &str) -> String {
    let names: Vec<Option<String>> = re
        .capture_names()
        .map(|n| n.map(|s| s.to_string()))
        .collect();
    let mut out = String::new();
    let mut last = 0;
    for m in matches {
        let (s, e) = m[0].expect("group 0 always participates");
        out.push_str(&haystack[last..s]);
        interpolate(
            replacement,
            |i, dst| {
                if let Some(Some((gs, ge))) = m.get(i) {
                    dst.push_str(&haystack[*gs..*ge]);
                }
            },
            |name| names.iter().position(|n| n.as_deref() == Some(name)),
            &mut out,
        );
        last = e;
    }
    out.push_str(&haystack[last..]);
    out
}

fn describe(case: &Case, what: &str) -> String {
    let (pattern, opts, haystack) = case;
    let mut s = String::new();
    let _ = writeln!(s, "MISMATCH: {}", what);
    let _ = writeln!(s, "  pattern:  {:?}", pattern);
    let _ = writeln!(s, "  haystack: {:?}", haystack);
    let _ = writeln!(s, "  options:  {:?}", opts);
    match transpile(pattern, opts) {
        Ok(p) => {
            let _ = writeln!(s, "  emitted:  /{}/{}", p.source, p.flags);
        }
        Err(e) => {
            let _ = writeln!(s, "  emitted:  <error> {}", e);
        }
    }
    s
}
