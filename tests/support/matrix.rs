#![allow(dead_code)]

pub struct Row {
    pub construct: &'static str,
    pub translation: &'static str,
}

pub struct Rejection {
    pub example: &'static str,
    pub message: &'static str,
    pub reason: &'static str,
}

pub const SUPPORTED: &[(&str, &[Row])] = &[
    (
        "Literals and escapes",
        &[
            Row {
                construct: "literal text",
                translation: "emitted verbatim; anything that is not an ASCII alphanumeric goes out as `\\u{HEX}`, which is unambiguous in every `v`-mode position",
            },
            Row {
                construct: "`\\a \\f \\t \\n \\r \\v`",
                translation: "`\\u{HEX}`",
            },
            Row {
                construct: "`\\xHH`, `\\x{HEX}`, `\\uHHHH`, `\\u{HEX}`, `\\UHHHHHHHH`, `\\U{HEX}`",
                translation: "`\\u{HEX}` (one canonical form)",
            },
            Row {
                construct: "octal escapes (`RegexBuilder::octal(true)`)",
                translation: "parsed here, emitted as `\\u{HEX}` -- no JS octal is ever emitted",
            },
            Row {
                construct: "identity escapes (`\\-`, `\\~`, `\\#`, ...)",
                translation: "re-escaped per `v`-mode rules",
            },
        ],
    ),
    (
        "Character classes",
        &[
            Row {
                construct: "`[...]`, `[^...]`, ranges",
                translation: "direct, re-escaped for `v` mode",
            },
            Row {
                construct: "`\\d` / `\\D`",
                translation: "`\\p{General_Category=Decimal_Number}` / `\\P{...}` (JS `\\d` is ASCII and is never emitted)",
            },
            Row {
                construct: "`\\s` / `\\S`",
                translation: "`\\p{White_Space}` / `\\P{White_Space}` (JS `\\s` includes U+FEFF and is never emitted)",
            },
            Row {
                construct: "`\\w` / `\\W`",
                translation: "`[\\p{Alphabetic}\\p{M}\\p{Nd}\\p{Pc}\\p{Join_Control}]`, negated for `\\W`",
            },
            Row {
                construct: "ASCII-mode perl classes under `(?-u)`",
                translation: "explicit ASCII ranges `[0-9]`, `[\\t\\n\\v\\f\\r ]`, `[0-9A-Za-z_]`",
            },
            Row {
                construct: "POSIX classes `[[:alpha:]]` ... `[[:xdigit:]]` and negations",
                translation: "expanded to explicit ASCII ranges (they are ASCII-only in `regex`)",
            },
            Row {
                construct: "`\\p{...}`: categories, scripts, script extensions, binary properties",
                translation: "`\\p{...}` with the name canonicalized to the exact spelling JS wants",
            },
            Row {
                construct: "`\\p{Any}`, `\\p{ascii}`, `\\p{assigned}`",
                translation: "`[\\u{0}-\\u{10FFFF}]`, `[\\u{0}-\\u{7F}]`, `[^\\p{Cn}]`",
            },
            Row {
                construct: "class set ops: nesting, `&&`, `--`",
                translation: "native `v`-flag set expressions",
            },
            Row {
                construct: "symmetric difference `~~`",
                translation: "rewritten as `[[A--B][B--A]]` (`v` mode has no `~~`)",
            },
        ],
    ),
    (
        "Anchors and boundaries",
        &[
            Row {
                construct: "`^` / `$` (non-multiline), `\\A` / `\\z`",
                translation: "`^` / `$` -- JS `m` is never emitted",
            },
            Row {
                construct: "`(?m)^` / `(?m)$`",
                translation: "`(?:^|(?<=\\n))` / `(?:$|(?=\\n))`; JS `m` also breaks at `\\r`/U+2028/U+2029, which `regex` does not",
            },
            Row {
                construct: "`(?mR)^` / `(?mR)$` (CRLF mode)",
                translation: "structural rewrites that treat `\\r\\n` as one terminator",
            },
            Row {
                construct: "`RegexBuilder::line_terminator(b)`",
                translation: "the same rewrites with `b` substituted",
            },
            Row {
                construct: "`\\b` / `\\B`",
                translation: "lookaround pairs over the Unicode word class",
            },
            Row {
                construct: "`\\b{start}`, `\\b{end}`, `\\b{start-half}`, `\\b{end-half}`, `\\<`, `\\>`",
                translation: "half-boundary lookarounds",
            },
        ],
    ),
    (
        "Groups, flags, repetition",
        &[
            Row {
                construct: "`(...)`, `(?:...)`",
                translation: "identical; group numbering matches, because both languages number by opening parenthesis",
            },
            Row {
                construct: "`(?P<name>...)` / `(?<name>...)`",
                translation: "emitted as a plain numbered group; the name lives Rust-side, so JS identifier rules never apply",
            },
            Row {
                construct: "`(?flags)`, `(?flags:...)` for `m s U x R u`",
                translation: "resolved in the parser; every node carries its effective flags",
            },
            Row {
                construct: "`(?i)` uniform over the pattern, in Unicode mode",
                translation: "the JS `i` flag (under `v`, JS folds with Unicode simple folding, the same folding `regex` uses)",
            },
            Row {
                construct: "`(?i)` in mixed scopes, or under `(?-u)`",
                translation: "per-character class expansion, including the `k`/U+212A and `s`/U+017F fold pairs",
            },
            Row {
                construct: "`.`",
                translation: "`[^\\n]` (JS `.` also excludes `\\r`/U+2028/U+2029 and is never emitted)",
            },
            Row {
                construct: "`(?s).` / `(?R).`",
                translation: "`[\\u{0}-\\u{10FFFF}]` / `[^\\r\\n]`",
            },
            Row {
                construct: "`? * + {n} {n,} {n,m}` and lazy variants",
                translation: "identical syntax and identical greedy/lazy preference order",
            },
            Row {
                construct: "a repetition whose body can match the empty string (`(a*)*`, `(?:|a)+`, `X(.?){0,8}Y`)",
                translation: "rewritten so no JavaScript quantifier ever has a nullable body: `{n,m}` unrolls into alternation-encoded copies, and an unbounded one becomes `(?:empty alternatives | (?:consuming alternatives)+ | ...)`. One Rust group can end up as several JS groups, resolved by priority at match time",
            },
            Row {
                construct: "alternation, concatenation, the empty pattern",
                translation: "identical; leftmost-first alternation preference is the same in both languages",
            },
        ],
    ),
];

pub const REJECTIONS: &[Rejection] = &[
    Rejection {
        example: "(?i:é)x",
        message: "scoped case-insensitivity over non-ASCII text",
        reason: "Folding one scope by hand needs Unicode case-folding tables, and shipping those \
                 fights the reason this crate exists. A `(?i)` that covers the *whole* pattern \
                 rides the JS `i` flag instead and has no such limit.",
    },
    Rejection {
        example: r"(?i:\p{L})x",
        message: "scoped case-insensitivity over a Unicode property class",
        reason: "Same cause: folding a property class by hand needs fold tables.",
    },
    Rejection {
        example: r"\p{gcb=Extend}",
        message: "has no JavaScript equivalent",
        reason: "`Grapheme_Cluster_Break`, `Word_Break`, `Sentence_Break`, `Age` and a handful of \
                 other properties are absent from ECMA-262, and supplying them would mean shipping \
                 code-point tables.",
    },
    Rejection {
        example: "(?:a*b*?)*",
        message: "a repetition whose body prefers to match the empty string before consuming",
        reason: "Nullable repetition bodies are rewritten rather than refused (see the table \
                 above), but some shapes resist it. Upstream can leave the loop in the *middle* \
                 of an iteration, as soon as what is left of the body has an empty alternative \
                 it prefers to a consuming one: `(?:a*b*?)*` over `\"ab\"` matches `\"a\"`, \
                 because after the `a` the lazy `b*?` prefers to stop. A JavaScript quantifier \
                 has nowhere to put an exit that sits halfway through its own body, so a body \
                 that can reach that state -- a nullable, empty-first subexpression after \
                 something that consumes -- is refused instead. An unbounded *lazy* \
                 quantifier anywhere in the body (`(?:\\w*?|x)+?`) is refused for the mirror \
                 image: upstream will not re-enter the body through a loop the current \
                 iteration is already inside, so that loop grows the iteration it is in \
                 instead of starting another one.",
    },
    Rejection {
        example: "(?:.*a*)+",
        message: "a repetition whose body has a variable-width part before an optional one",
        reason: "The same rewrite splits an unbounded repetition's body into alternatives that \
                 always or never consume, which turns `.*a*` into `.+a+|.+|a+`. That is only \
                 faithful when what comes before the split has a single place to end: `regex` \
                 keeps the longest `.*` and lets `a*` match nothing, while `.+a+` would make \
                 `.+` give characters back first. So a part that can match more than one length \
                 must not be followed by one that can be empty or not. Fixed-width parts \
                 (`(?:(?:a|b)?c*)*`) are unaffected. The test is structural and errs on the side \
                 of refusing: `(?:a*b*)*` would in fact survive the split.",
    },
    Rejection {
        example: "(?:(?:a|b|){0,20}){0,20}",
        message: "expands to too many alternatives to emit",
        reason: "The rewrite for a nullable repetition body distributes concatenation over its \
                 factors' alternatives and unrolls `{n,m}` into `m` copies, both of which can \
                 blow up. Past a fixed budget the pattern is refused rather than turned into \
                 megabytes of `RegExp` source -- this is the one place `size_limit` has a \
                 meaning on the web backend.",
    },
    Rejection {
        example: "(?:(a)|b)+",
        message: "a repeated group containing a capture",
        reason: "JavaScript clears the capture groups inside a quantified body before every \
                 iteration; `regex` leaves them alone. On `\"ab\"` this pattern keeps group 1 in \
                 Rust and drops it in JS. Bodies that set every group on every path -- `(\\w)+`, \
                 `(?:(a)b)+` -- are unaffected.",
    },
];
