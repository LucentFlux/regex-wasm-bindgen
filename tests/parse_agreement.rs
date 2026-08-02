//! The hand-rolled parser must accept and reject exactly what `regex` does.
//!
//! Runs on the host only (it needs the real crate to compare against), and
//! needs neither Node nor a wasm toolchain, so it is part of the fast inner
//! loop. The differential fuzzer covers the same ground on generated input;
//! this file pins the edge cases by hand.

// Kept as a braced group rather than a bare `regex_wasm_bindgen::RegexBuilder`:
// rustfmt versions disagree about whether `__internal` sorts before or after an
// unbraced sibling segment, and a braced group sorts last under all of them.
use regex_wasm_bindgen::__internal::{escape_hand_rolled, transpile, Options};
use regex_wasm_bindgen::{escape, RegexBuilder};

/// Patterns exercising the corners of the grammar, valid and invalid alike.
const PATTERNS: &[&str] = &[
    // escapes
    r"\A",
    r"\z",
    r"\Z",
    r"\b",
    r"\B",
    r"\<",
    r"\>",
    r"\b{start}",
    r"\b{end}",
    r"\b{start-half}",
    r"\b{end-half}",
    r"\b{nope}",
    r"\b{5}",
    r"\e",
    r"\G",
    r"\K",
    r"\Q",
    r"\h",
    r"\R",
    r"\N",
    r"\X",
    r"\0",
    r"\1",
    r"\12",
    r"\-",
    r"\/",
    r"\ ",
    r"\#",
    r"\%",
    r"\~",
    r"\_",
    r"\a",
    r"\f",
    r"\v",
    r"\x",
    r"\x4",
    r"\x41",
    r"\x{}",
    r"\x{41}",
    r"\x{110000}",
    r"A",
    r"\u{41}",
    r"\U00000041",
    r"\U{41}",
    r"\p",
    r"\pL",
    r"\p{L}",
    r"\p{^L}",
    r"\P{L}",
    r"\p{}",
    r"\p{Nope}",
    r"\p{sc=Greek}",
    r"\p{sc!=Greek}",
    r"\p{scx:Katakana}",
    r"\p{blk=Greek}",
    r"\p{age=3.2}",
    r"\p{gcb=Extend}",
    r"\p{word}",
    r"\p{digit}",
    r"\p{space}",
    r"\p{ascii}",
    r"\p{any}",
    r"\p{assigned}",
    r"\p{Lu}",
    r"\p{isGreek}",
    r"\p{ Uppercase_Letter }",
    r"\é",
    r"\☃",
    // repetition
    "a?",
    "a*",
    "a+",
    "a{2}",
    "a{2,}",
    "a{2,3}",
    "a{,5}",
    "a{2,1}",
    "a{}",
    "a{",
    "a{2",
    "{",
    "{2}",
    "*a",
    "+a",
    "?a",
    "a**",
    "a{2}{3}",
    r"\b*",
    r"(?:\b)*",
    "(?i){2}",
    "a??",
    "a{2,3}?",
    "a{4294967296}",
    // groups and flags
    "(a)",
    "(?:a)",
    "(?<n>a)",
    "(?P<n>a)",
    "(?'n'a)",
    "(?<n>a)(?<n>b)",
    "(?<1a>a)",
    "(?<>a)",
    "(?<n.x>a)",
    "(?<n[0]>a)",
    "(?=a)",
    "(?!a)",
    "(?<=a)",
    "(?<!a)",
    "(?P=n)",
    "(?i)",
    "(?)",
    "(?-)",
    "(?i-)",
    "(?-i)",
    "(?ii)",
    "(?i-i)",
    "(?x-i:a)",
    "(?q)",
    "(?i:a)",
    "(a",
    "a)",
    "()",
    "(?:)",
    "(?#comment)",
    "(?U)a+",
    "(?R).",
    "(?u)a",
    "(?-u)a",
    // classes
    "[a]",
    "[]",
    "[]a]",
    "[^]]",
    "[-a]",
    "[a-]",
    "[a-z]",
    "[z-a]",
    "[a-\\d]",
    "[\\d-a]",
    "[\\b]",
    "[[:alpha:]]",
    "[[:^alpha:]]",
    "[[:nope:]]",
    "[:alpha:]",
    "[[[:alpha:]]]",
    "[a&&b]",
    "[a--b]",
    "[a~~b]",
    "[&&&&]",
    "[a&&]",
    "[\\^&&^]",
    "[\\&&&&]",
    "[a[b]c]",
    "[^[a]]",
    "[",
    "[a",
    "[[",
    "[a-b-c]",
    "[\\-a]",
    "[\\]]",
    "[é]",
    "[😀-😂]",
    // ascii mode
    r"(?-u)\w",
    r"(?-u)\W",
    r"(?-u)\d",
    r"(?-u)\D",
    r"(?-u)\s",
    r"(?-u)\S",
    r"(?-u).",
    r"(?-u)[^a]",
    r"(?-u)[[:^alpha:]]",
    r"(?-u)[\D&&[a-z]]",
    r"(?-u)\xFF",
    r"(?-u)\x{FF}",
    r"(?-u)é",
    r"(?-u)[é]",
    r"(?-u)\p{L}",
    r"(?-u)\b",
    // whitespace mode
    "(?x) a b",
    "(?x)[a b]",
    "(?x)a\\ b",
    "(?x)a#c\nb",
    "(?x)a{ 2 , 3 }",
    // assorted
    "",
    "|",
    "a|",
    "|a",
    "a||b",
    "^",
    "$",
    ".",
    "(?s).",
    "a.b",
    "((((((a))))))",
    "\u{1F600}",
    "\\Qab\\E",
];

#[test]
fn accept_reject_matches_upstream() {
    let mut disagreements = Vec::new();
    for &pattern in PATTERNS {
        for octal in [false, true] {
            for unicode in [true, false] {
                let mut opts = Options {
                    octal,
                    ..Options::default()
                };
                opts.flags.unicode = unicode;
                let upstream = RegexBuilder::new(pattern)
                    .octal(octal)
                    .unicode(unicode)
                    .build()
                    .is_ok();
                let ours = transpile(pattern, &opts);
                let accepted = ours.is_ok();
                // A documented web-backend rejection is allowed to differ:
                // upstream accepts it, we refuse it loudly. Nothing else may.
                let allowed = upstream
                    && ours
                        .as_ref()
                        .err()
                        .map(|e| e.is_unsupported())
                        .unwrap_or(false);
                if upstream != accepted && !allowed {
                    disagreements.push(format!(
                        "{:?} (octal={}, unicode={}): upstream {}, ours {}{}",
                        pattern,
                        octal,
                        unicode,
                        if upstream { "accepts" } else { "rejects" },
                        if accepted { "accepts" } else { "rejects" },
                        match ours {
                            Err(ref e) =>
                                format!("\n    {}", e.to_string().replace('\n', "\n    ")),
                            Ok(ref p) => format!("\n    emitted /{}/{}", p.source, p.flags),
                        }
                    ));
                }
            }
        }
    }
    assert!(
        disagreements.is_empty(),
        "{} parser disagreements:\n{}",
        disagreements.len(),
        disagreements.join("\n")
    );
}

/// The nest limit is honoured, and is the same default as upstream.
#[test]
fn nest_limit() {
    let deep = format!("{}a{}", "(".repeat(300), ")".repeat(300));
    assert!(RegexBuilder::new(&deep).build().is_err());
    assert!(transpile(&deep, &Options::default()).is_err());

    let shallow = format!("{}a{}", "(".repeat(20), ")".repeat(20));
    assert!(RegexBuilder::new(&shallow).build().is_ok());
    assert!(transpile(&shallow, &Options::default()).is_ok());

    let opts = Options {
        nest_limit: 5,
        ..Options::default()
    };
    assert!(transpile(&shallow, &opts).is_err());

    // Stacked quantifiers nest too. Beyond the acceptance divergence, an
    // uncounted chain overflows the stack in the recursive analyze/emit/`Drop`
    // passes instead of returning an `Error` -- which in wasm traps the module.
    // 5000 is deliberately past the depth that used to abort the process.
    for n in [300usize, 1000, 5000] {
        let pattern = format!("a{}", "?".repeat(n));
        assert_eq!(
            RegexBuilder::new(&pattern).build().is_ok(),
            transpile(&pattern, &Options::default()).is_ok(),
            "nest limit disagreement for `a` followed by {} `?`s",
            n
        );
    }
    // Same for counted repetitions and for class nesting.
    let counted = format!("a{}", "{1}".repeat(1000));
    assert!(transpile(&counted, &Options::default()).is_err());
    let classes = format!("{}a{}", "[".repeat(400), "]".repeat(400));
    assert_eq!(
        RegexBuilder::new(&classes).build().is_ok(),
        transpile(&classes, &Options::default()).is_ok()
    );
}

/// The hand-rolled `escape` must be byte-identical to upstream's, over all of
/// ASCII plus a Unicode sample: native re-exports upstream's implementation and
/// the web backend uses ours, so the drop-in claim depends on exact agreement.
#[test]
fn escape_is_byte_identical_to_upstream() {
    let mut sample: Vec<String> = (0u8..=127).map(|b| (b as char).to_string()).collect();
    sample.extend(
        [
            "é",
            "☃",
            "😀",
            "\u{212A}",
            "\u{17F}",
            "αβγ",
            "アイウ",
            "a.b*c",
            "[]{}()|^$",
            "a-b~c#d&e",
            "",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    for text in &sample {
        assert_eq!(
            escape(text),
            escape_hand_rolled(text),
            "escape disagreed on {:?}",
            text
        );
    }
}
