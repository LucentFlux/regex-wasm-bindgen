//! Differential fuzzing against the real `regex` crate (DESIGN.md 9.4).
//!
//! The core correctness claim of this crate is that leftmost-first semantics
//! survive translation into a backtracking JS engine. This is the layer that
//! attacks it: generate patterns from the supported grammar, run them through
//! upstream `regex` on the host for the expected answer, and run the *emitted
//! JS program* through Node for the actual one.
//!
//! Deliberately no wasm in the loop -- a failing case prints the pattern, the
//! haystack, the emitted JS, both result sets and a reproducing seed.
//!
//! The cost of that is real: this file re-derives `split`/`replace_all` from raw
//! spans, and `diff-runner.mjs` re-implements the iteration loop, so neither
//! exercises `web/regex.rs`. The check that does is the corpus *web* leg
//! (`tests/corpus.rs` on `wasm32-unknown-unknown`), which drives the real
//! `Regex` API through the real runtime -- that is where a bug shared by this
//! harness and the runtime gets caught, and where `SplitN`'s duplicate-tail bug
//! was caught.
//!
//! Runs with `harness = false` so it can take `--seed-batch`/`--cases`/`--seed`.

#[path = "support/mod.rs"]
mod support;

#[path = "support/gen.rs"]
mod gen;

use std::fmt::Write as _;

use regex_wasm_bindgen::__internal::{interpolate, transpile, Options};
use regex_wasm_bindgen::{Regex, RegexBuilder};

use gen::{Generator, Rng};
use support::{js_case, run_js, JsOutcome, Spans};

const BATCH: usize = 512;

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
            // libtest-style flags CI might pass through.
            "--nocapture" | "--quiet" | "-q" => {}
            other => panic!("unknown argument {:?}", other),
        }
    }

    let mut report = Report::default();
    run_fixed_corpus(&mut report);
    run_generated(seed, cases, &mut report);
    report.finish(seed);
}

#[derive(Default)]
struct Report {
    compared: usize,
    /// Patterns upstream accepts that the web backend deliberately rejects
    /// (SUPPORT.md). Expected, but worth watching: the histogram is the metric
    /// that says whether a rejection rule is pulling its weight.
    rejected: Vec<(String, usize)>,
    failures: Vec<String>,
}

impl Report {
    fn reject(&mut self, reason: &str) {
        // Collapse to the leading clause; the rest is pattern-specific.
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
        if !self.failures.is_empty() {
            for f in &self.failures {
                eprintln!("\n{}", f);
            }
            eprintln!("\nreproduce with: --seed {}", seed);
            std::process::exit(1);
        }
    }
}

/// Patterns and haystacks aimed at everything DESIGN.md calls out as subtle.
/// These run on every invocation, seed or no seed.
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
        // empty-match iteration
        "(?:)",
        "b*",
        "\\b",
        "\\B",
        "(?:a|)",
        // anchors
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
        // dot
        ".",
        "(?s).",
        "(?R).",
        "a.b",
        // word boundaries near non-ASCII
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
        // classes and set algebra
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
        // perl classes
        "\\d",
        "\\D",
        "\\s",
        "\\S",
        "\\w",
        "\\W",
        "(?-u)\\d",
        "(?-u)\\s",
        "(?-u)\\w",
        // unicode properties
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
        // case folding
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
        // groups and flags
        "(?<name>a)",
        "(?P<name>a)",
        "(?:a)",
        "(?i:a)",
        "(?U)a+",
        "(?U)a+?",
        "(?x) a  b # comment\n c",
        "(?x)[a b]",
        // repetition edge cases
        "a{0}",
        "a{0,}",
        "a{1,1}",
        "(a){0}",
        "(a)*",
        "(a)?",
        "(a){2}",
        // astral and multibyte
        "\u{1F600}",
        "[\u{1F600}-\u{1F602}]",
        "\u{e9}",
        "[\u{e9}]",
        "\\x{1F600}",
        "\\u{263A}",
        // nested
        "((a)(b(c)))",
        "(a|b)+",
        "(?:a|b)*c",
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
    // Builder-driven configurations that inline flags cannot express.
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

fn run_generated(seed: u64, count: usize, report: &mut Report) {
    let mut rng = Rng::new(seed);
    let mut pending = Vec::with_capacity(BATCH);
    for i in 0..count {
        let mut g = Generator::new(rng.fork());
        let (pattern, opts) = g.pattern();
        let haystack = g.haystack();
        pending.push((pattern, opts, haystack));
        if pending.len() == BATCH || i + 1 == count {
            compare_all(&pending, report);
            pending.clear();
            if !report.failures.is_empty() {
                return;
            }
        }
    }
}

type Case = (String, Options, String);

fn compare_all(cases: &[Case], report: &mut Report) {
    let mut js_cases = Vec::new();
    // The third element is the number of capture slots we claim; the shim
    // reports every JS group, and a `{0}` group is one upstream deletes.
    let mut live: Vec<(&Case, Regex, usize)> = Vec::new();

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
                    live.push((case, re, program.groups.len()));
                }
                Err(e) => report.fail(format!("transpile became unstable: {}", e)),
            },
        }
    }

    let outcomes = run_js(&js_cases);
    for ((case, re, groups), outcome) in live.into_iter().zip(outcomes) {
        report.compared += 1;
        if re.captures_len() != groups {
            report.fail(describe(
                case,
                &format!(
                    "captures_len: upstream {} vs web {}",
                    re.captures_len(),
                    groups
                ),
            ));
            continue;
        }
        if let Some(msg) = compare_one(case, &re, &outcome, groups) {
            report.fail(msg);
        }
    }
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

fn compare_one(case: &Case, re: &Regex, outcome: &JsOutcome, groups: usize) -> Option<String> {
    let (_, _, haystack) = case;
    let (is_match, matches) = match outcome {
        JsOutcome::Error(msg) => {
            return Some(describe(
                case,
                &format!("the host engine rejected the emitted program: {}", msg),
            ))
        }
        JsOutcome::Ok {
            is_match, matches, ..
        } => (*is_match, matches),
    };
    let matches: &Vec<Spans> = &matches
        .iter()
        .map(|m| m.iter().copied().take(groups).collect())
        .collect::<Vec<Spans>>();

    let want_is_match = re.is_match(haystack);
    if want_is_match != is_match {
        return Some(describe(
            case,
            &format!("is_match: upstream {} vs web {}", want_is_match, is_match),
        ));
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
        return Some(describe(
            case,
            &format!(
                "captures_iter:\n  upstream {:?}\n  web      {:?}",
                want, matches
            ),
        ));
    }

    // `split` and `replace_all` are Rust-side derivations on top of the match
    // data, so comparing them exercises our own logic too.
    let want_split: Vec<&str> = re.split(haystack).collect();
    let got_split = split_from(haystack, matches);
    if want_split != got_split {
        return Some(describe(
            case,
            &format!(
                "split:\n  upstream {:?}\n  web      {:?}",
                want_split, got_split
            ),
        ));
    }

    const REPL: &str = "<$0|$1|${name}|$$>";
    let want_replace = re.replace_all(haystack, REPL).into_owned();
    let got_replace = replace_all_from(re, haystack, matches, REPL);
    if want_replace != got_replace {
        return Some(describe(
            case,
            &format!(
                "replace_all:\n  upstream {:?}\n  web      {:?}",
                want_replace, got_replace
            ),
        ));
    }
    None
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
