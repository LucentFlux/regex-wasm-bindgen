# `regex-wasm-bindgen` — Design Document

A drop-in replacement for the [`regex`](https://docs.rs/regex) crate that proxies to the
real `regex` crate on native targets and, on web targets, hand-translates Rust regex
patterns into equivalent JavaScript `RegExp` programs executed by the host JS engine via
`wasm-bindgen`. The payoff is a drastic binary-size reduction on web targets: the `regex`
crate's automata engines and Unicode tables (typically hundreds of KiB of `.wasm`) are
replaced by a small hand-rolled transpiler and a thin runtime over the browser's regex
engine.

Users point Cargo at this crate unconditionally:

```toml
[dependencies]
regex = { package = "regex-wasm-bindgen", version = "1.11" }
```

and their code compiles and behaves identically on every target.

---

## 1. Goals

1. **Exact API parity** with `regex` 1.x (`regex::bytes` deferred, see §3): every public
   type, method, trait impl, and trait bound compiles identically against this crate.
2. **Exact observable behavior** for every pattern the web backend accepts: same matches,
   same **UTF-8 byte offsets**, same capture contents, same iteration order, same
   empty-match handling, same replacement expansion.
3. **Loud, compile-time (i.e. `Regex::new`-time) failure** on web for the small set of
   patterns we cannot translate faithfully — never silently divergent match results.
4. **Full Unicode parity**: `\d`, `\w`, `\s`, `\b`, case-insensitivity, and `\p{...}`
   behave with Rust's Unicode-aware semantics on web, not JavaScript's ASCII defaults.
5. **Minimal web dependency tree**: `wasm-bindgen` + `js-sys` only. All pattern parsing,
   analysis, and translation is hand-rolled in this crate — no `regex-syntax`, no `regex`
   of any kind in the web build.
6. **A testing story that proves parity**, not just exercises code: differential testing
   against the real `regex` crate, plus its own vendored test suite, run under Node in
   GitHub CI.

### Non-goals

- **Web performance.** Binary size is the goal. Per-call string copies into JS,
  UTF-16↔UTF-8 offset mapping, and `RegexSet` probing are accepted costs. We avoid
  gratuitous waste, but we never trade correctness or size for speed.
- **Linear-time guarantees on web.** JS engines backtrack; a pattern that is ReDoS-safe
  on native may be catastrophic on web. Documented loudly (§8.1); not mitigated in v1.
- **`regex::bytes` in v1** (§12).
- **Engines older than the `v`-flag baseline** (§2.3).

---

## 2. User-facing contract

### 2.1 Drop-in usage and versioning

The crate is published as `regex-wasm-bindgen`, versioned to **track upstream `regex`
major.minor**: our `1.11.x` line mirrors the API of `regex 1.11`. The patch component is
ours (bug fixes in the transpiler/runtime bump it independently of upstream). When
upstream releases `1.12`, we release `1.12.0` after auditing the API delta. The README
carries an explicit compatibility table.

On native targets the crate is `pub use regex::*;` over a pinned-compatible upstream
requirement (`regex = "~1.11"` for our `1.11.x` line), so native behavior is upstream's
by construction, not by imitation.

### 2.2 Target gating and features

The web backend activates only for **`wasm32-unknown-unknown`** with the **`js`** feature
(on by default) — following the `getrandom` precedent, since `wasm32-unknown-unknown` is
also used by non-JS embedders:

| Target | Backend |
|---|---|
| Anything not `wasm32` | native (`pub use regex::*`) |
| `wasm32-wasip1` / `wasip2` | native — no browser is guaranteed |
| `wasm32-unknown-unknown` + `js` (default) | **web backend** |
| `wasm32-unknown-unknown` without `js` | **hard `compile_error!`** with a message explaining the `js` feature — the `getrandom` model. There is no native fallback on this target: Cargo cannot conditionally include `regex` based on a feature being *off*, and unconditionally shipping it to wasm just to cover this config would impose its compile cost on every web user |

```toml
[features]
default = ["js", "std", "perf", "unicode"]
# Enables the web backend on wasm32-unknown-unknown; see the table above for
# what happens without it on that target.
js = ["dep:wasm-bindgen", "dep:js-sys"]
# Upstream passthrough features: forwarded to `regex` where that dependency is
# active (all native targets); no-ops on web (unicode is always fully on there).
std = ["regex/std"]
perf = ["regex/perf"]
unicode = ["regex/unicode"]
logging = ["regex/logging"]
# ...plus every upstream sub-feature (perf-dfa, unicode-case, ...), same shape.
```

Every upstream feature (`perf-dfa`, `unicode-case`, …) exists here and forwards to
`regex` on native so existing `Cargo.toml` feature selections keep working verbatim.

```toml
[target.'cfg(not(all(target_arch = "wasm32", target_os = "unknown")))'.dependencies]
regex = "~1.11"

[target.'cfg(all(target_arch = "wasm32", target_os = "unknown"))'.dependencies]
wasm-bindgen = { version = "0.2", optional = true }
js-sys = { version = "0.3", optional = true }
```

(The `regex/std`-style forwarding entries reference the target-specific dependency and
apply only where it is active; if a Cargo edge case makes this awkward in practice, the
fallback is making `regex` optional on native and using `regex?/std` syntax — either
way the behavior table above is the contract, to be locked in by M1's CI.)

MSRV: `max(regex MSRV, wasm-bindgen MSRV)`, CI-enforced, documented in the README.

### 2.3 JS engine baseline

The emitter may use the **`v` (unicodeSets), `d` (hasIndices), `g`, and `i`** flags.
Baseline: **Node 20+, Safari 17+, and evergreen Chrome/Firefox**. The `v` flag gives us
native class set operations and `\p{...}` inside set expressions; `d` gives capture-group
index pairs. Engines below the baseline fail at `Regex::new` with a clear error from the
`RegExp` constructor. The baseline is documented in the README and checked by a
`SyntaxError`-probing diagnostic in the error path (§7.6).

---

## 3. API surface (v1)

Everything `regex 1.11` exports at the crate root, with identical signatures, trait
impls, and bounds:

| Category | Items |
|---|---|
| Core | `Regex`, `Match<'h>`, `Captures<'h>`, `CaptureLocations` |
| Builder | `RegexBuilder` — all knobs honored where meaningful (§6.4); `size_limit`/`dfa_size_limit` accepted and ignored on web |
| Iterators | `Matches`, `CaptureMatches`, `Split`, `SplitN`, `CaptureNames`, `SubCaptureMatches` |
| Replacement | `Replacer` trait (+ blanket impls for closures, `&str`, `String`, `Cow`), `ReplacerRef`, `NoExpand` |
| Sets | `RegexSet`, `RegexSetBuilder`, `SetMatches`, `SetMatchesIter`, `SetMatchesIntoIter` |
| Free functions | `escape` |
| Errors | `Error` (`Syntax`, `CompiledTooBig`, `#[non_exhaustive]`) |
| Trait impls | `Regex: Clone + Debug + Display + FromStr + Send + Sync`; `Error: std::error::Error`; all iterator trait impls (`Iterator`, `FusedIterator`, `DoubleEndedIterator` where upstream has them) |

Method-level parity includes the lower-level API: `find_at`, `captures_at`,
`captures_read`, `captures_read_at`, `is_match_at`, `shortest_match`,
`shortest_match_at`, `capture_names`, `captures_len`, `static_captures_len`,
`capture_locations`, `as_str`.

**Deferred to v2:** the entire `regex::bytes` module (§12). Native builds still expose it
(it comes with `pub use regex::*`); the web build omits it, and this asymmetry is the one
documented API hole in v1. Code using `regex::bytes` on web fails to *compile*, which is
the loud failure mode we want.

A `#[doc(hidden)] pub mod __internal` exposes the transpiler entry point
(`fn transpile(pattern: &str, opts: &Options) -> Result<JsProgram, Error>`) for the test
harnesses (§9); it is compiled on **all** targets and carries no stability promise.

---

## 4. Architecture

```
src/
  lib.rs            # cfg dispatch: native re-export vs web implementation
  escape.rs         # shared: regex::escape (trivial, hand-rolled, used by web; native re-exports upstream's)
  syntax/           # ALWAYS COMPILED (pure Rust, no JS types) — host-testable
    parser.rs       #   hand-rolled pattern parser -> Ast (flags, classes, nesting limit)
    ast.rs          #   Ast, ClassSet algebra, flag-scoping resolution
    analyze.rs      #   capture-group numbering/naming, feature detection, rejection pass
    emit.rs         #   Ast -> JsProgram { source: String, flags: String, groups: GroupMap }
    unicode.rs      #   perl-class expansions, \p name canonicalization, POSIX classes
  web/              # cfg(all(wasm32, target_os="unknown", feature="js"))
    bindings.rs     #   js-sys RegExp/exec surface + tiny extern helpers
    runtime.rs      #   compiled-handle registry, exec loop, lastIndex mgmt
    offsets.rs      #   UTF-8 <-> UTF-16 offset mapping
    regex.rs        #   Regex, Match, Captures, CaptureLocations, iterators
    replace.rs      #   Replacer, expansion of $name/$1 syntax (pure Rust)
    set.rs          #   RegexSet emulation
    error.rs        #   Error construction helpers
```

The critical layering decision: **`syntax/` has zero JS dependencies and compiles on
every target.** Pattern → JS-source translation is a pure function, so the entire
transpiler is unit-testable with plain `cargo test` on the host — the fast inner loop.
Only `web/` touches `wasm-bindgen`/`js-sys`.

### 4.1 Translation pipeline

```
&str pattern + RegexBuilder options
  │  parse (hand-rolled; enforces nest_limit, validates group names,
  │         resolves (?flags) scoping into per-node effective flags)
  ▼
Ast (every node annotated with effective {i, m, s, U, u, x, R} flags)
  │  analyze (assign group indices; collect names; detect constructs
  │           requiring rejection; compute class-set algebra where cheaper
  │           to flatten than to emit)
  ▼
emit → JsProgram {
  source: String,        // JS pattern source, v-flag dialect
  flags:  String,        // subset of "vdgi" — see §5.1
  groups: GroupMap,      // Rust group index -> JS group index; name -> index
}
```

`Regex` stores the original pattern (for `as_str`/`Display`), the `JsProgram`, and the
group map. The JS `RegExp` object itself is **not** stored in `Regex` (§7.1).

---

## 5. Pattern translation

The web backend accepts exactly the `regex 1.11` pattern grammar (Unicode mode, plus
every `RegexBuilder` toggle), minus the explicit rejection list in §5.5. Because we own
the parser, *Rust-side* syntax is never the limitation — rejections happen only when the
**JS emission target** cannot express the semantics.

### 5.1 Emitted flags

| JS flag | Use |
|---|---|
| `v` | always — code-point semantics, `\p{...}`, class set operations |
| `d` | always — capture-group index pairs for `Match` offsets of groups |
| `g` | always — `exec` honors `lastIndex`, which we manage for iteration and `*_at` |
| `i` | only when case-insensitivity is **uniform** across the whole pattern (§5.4) |
| `m`, `s`, `u`, `y` | **never** — `m`/`s` semantics are synthesized structurally (their JS meanings differ from Rust's); `u` is subsumed by `v`; `y` is unnecessary given `g` + our own anchoring |

Under `v`+`i`, JS applies Unicode simple case folding — the same folding `regex` uses —
so uniform case-insensitivity maps directly.

### 5.2 Syntax translation matrix

Notation: **⇒** faithful translation; **✗** rejected (§5.5). `W` denotes the emitted
Unicode word class `[\p{Alphabetic}\p{M}\p{Nd}\p{Pc}\p{Join_Control}]` (Rust's `\w`
definition).

#### Literals and escapes

| Rust construct | Translation |
|---|---|
| literal char / verbatim text | ⇒ emitted with `v`-mode escaping: outside classes escape `^$\.*+?()[]{}\|/`; inside classes additionally escape `-`, the `v`-mode punctuators, and reserved double-punctuator sequences (`&&`, `~~`, `--`, …). Escape aggressively; over-escaping is always legal in `v` mode for these sets |
| `\a \f \t \n \r \v` | ⇒ `\x07` `\f` `\t` `\n` `\r` `\v` |
| `\xHH`, `\x{HEX}`, `\uHHHH`, `\u{HEX}`, `\UHHHHHHHH`, `\U{HEX}` | ⇒ `\u{HEX}` (single canonical form) |
| octal escapes (`RegexBuilder::octal(true)`) | ⇒ parsed by us, emitted as `\u{HEX}` — no JS octal ever emitted |
| `\` + ASCII punctuation (identity escapes) | ⇒ re-escaped per `v`-mode rules (JS `u`/`v` mode forbids undefined identity escapes, so the emitter whitelists exactly what it emits) |

#### Character classes

| Rust construct | Translation |
|---|---|
| `[...]`, `[^...]`, ranges | ⇒ direct, re-escaped for `v` mode |
| `\d` / `\D` | ⇒ `\p{Nd}` / `\P{Nd}` (JS `\d` is ASCII — never emitted) |
| `\s` / `\S` | ⇒ `\p{White_Space}` / `\P{White_Space}` (JS `\s` includes U+FEFF, which is not `White_Space` — never emitted) |
| `\w` / `\W` | ⇒ `W` / `[^` `W` `]` |
| ASCII-mode perl classes (under `(?-u)` or `RegexBuilder::unicode(false)`) | ⇒ explicit ASCII classes `[0-9]`, `[\t\n\v\f\r ]`, `[0-9A-Za-z_]` |
| POSIX classes `[[:alpha:]]` … `[[:xdigit:]]` (and negations) | ⇒ expanded to explicit ASCII ranges (they are ASCII-only in Rust) |
| `\p{L}` / `\pL` / `\p{Greek}` / `\p{sc=Greek}` / `\p{scx:Katakana}` and negations | ⇒ `\p{...}` with **canonicalized names**: Rust's loose matching (case/whitespace/underscore-insensitive, aliases) is resolved by our own canonicalization table to the exact names JS requires (`General_Category`, `Script`, `Script_Extensions`, binary properties). The table is name-mapping only — no code-point data — and is a few KiB |
| `\p{Any}`, `\p{ascii}`, `\p{assigned}` | ⇒ `[\0-\u{10FFFF}]`, `[\0-\x7F]`, `[^\p{Cn}]` |
| `\p{word}`, `\p{digit}`, `\p{space}` (Rust special classes) | ⇒ same expansions as `\w`, `\d`, `\s` |
| Class set ops: nesting `[x[^y]]`, intersection `&&`, difference `--` | ⇒ native `v`-flag set expressions |
| Symmetric difference `~~` | ⇒ rewritten as `[[A--B][B--A]]` (JS `v` has no `~~`; nested union of two differences is equivalent) |
| Perl/`\p` classes *inside* set expressions | ⇒ native — `v` mode supports `[\p{Greek}&&\p{Lu}]` etc., so **no Unicode code-point tables are ever needed in this crate** |

#### Anchors and boundaries

| Rust construct | Translation |
|---|---|
| `^` / `$` (default, non-multiline) and `\A` / `\z` | ⇒ `^` / `$` (JS default = whole-string anchors; we never emit JS `m`) |
| `(?m)^` | ⇒ `(?:^\|(?<=\n))` — JS `m` also breaks at `\r`, U+2028, U+2029, which Rust does not; structural rewrite matches Rust exactly |
| `(?m)$` | ⇒ `(?:$\|(?=\n))` |
| `(?mR)^` (CRLF mode) | ⇒ `(?:^\|(?<=\n)\|(?<=\r)(?!\n))` — line starts after `\n` or `\r`, but not between `\r\n` |
| `(?mR)$` | ⇒ `(?:$\|(?=\r)\|(?<!\r)(?=\n))` |
| `RegexBuilder::line_terminator(b)` | ⇒ same structural rewrites with `b` substituted; validation (ASCII requirement in Unicode mode) mirrors upstream |
| `\b` / `\B` | ⇒ `(?:(?<=W)(?!W)\|(?<!W)(?=W))` / `(?:(?<=W)(?=W)\|(?<!W)(?!W))` — Unicode-correct because `W` is the Unicode word class. (Rust patterns cannot contain lookarounds, but our *emitter* may use JS's) |
| `\b{start}`, `\b{end}`, `\b{start-half}`, `\b{end-half}` | ⇒ `(?<!W)(?=W)`, `(?<=W)(?!W)`, `(?<!W)`, `(?!W)` |
| ASCII `\b` (under `(?-u)`) | ⇒ same rewrites with `[0-9A-Za-z_]` |

#### Groups, flags, repetition

| Rust construct | Translation |
|---|---|
| `(...)` capturing | ⇒ `(...)` — same JS group number. Group numbering is identical because both languages number by left-parenthesis order |
| `(?P<name>...)` / `(?<name>...)` | ⇒ emitted as a **plain numbered group**; the name→index map lives Rust-side (§7.3). This sidesteps JS identifier restrictions (Rust allows `.`, `[`, `]` in names) and duplicate-name rules entirely. Rust-side validation (name syntax, duplicates) mirrors upstream |
| `(?:...)` | ⇒ `(?:...)` |
| `(?flags)`, `(?flags:...)` for `m s U x R` | ⇒ resolved in the parser; each AST node carries effective flags and is emitted per the rows above (`x` never reaches the emitter; `U` flips the lazy suffix on quantifiers in scope; `s`/`m`/`R` select the dot/anchor rewrites) |
| `(?i)` / `(?i:...)` / `(?-i)` — **uniform** over the whole pattern **and Unicode-mode** | ⇒ JS `i` flag |
| `(?i:...)` — mixed casing scopes, or `i` inside `(?-u)` | ⇒ per-character class expansion per §5.4 (`[Aa]`-style; ASCII-only folds in `(?-u)` scopes; `k`/`s` Unicode fold classes in Unicode-mode scopes); Unicode-mode `i` scopes covering non-ASCII cased characters or classes are **rejected** (§5.5) |
| `(?u)` / `(?-u)` scopes | ⇒ resolved in parser; ASCII-mode rows above apply within `(?-u)` scope. (In Unicode `Regex`, upstream already rejects `(?-u)` uses that could match invalid UTF-8; we mirror that validation) |
| `.` (default) | ⇒ `[^\n]` — exact Rust semantics; JS un-flagged `.` also excludes `\r`, U+2028, U+2029, so JS `.` is never emitted |
| `(?s).` | ⇒ `[\0-\u{10FFFF}]` |
| `(?R).` (CRLF mode) | ⇒ `[^\r\n]` |
| `? * + {n} {n,} {n,m}` and lazy variants | ⇒ identical syntax and identical greedy/lazy preference-order semantics |
| alternation, concatenation, empty pattern | ⇒ identical; leftmost-first alternation preference is the same in both languages (§5.3) |

### 5.3 Why the translation is faithful: the semantics argument

Rust `regex` implements **leftmost-first (Perl-style) match semantics**: earliest start
position wins, then alternation prefers earlier branches and quantifiers honor
greedy/lazy preference. JS `RegExp` is a backtracking engine with exactly those
preference rules. For the pattern language Rust supports — crucially, **no
backreferences and no user-written lookarounds** — the preference-order semantics of a
backtracking engine coincide with `regex`'s leftmost-first semantics: both define the
same unique match for every (pattern, haystack, start) triple. The lookarounds *we*
synthesize (`\b`, `(?m)` anchors) are zero-width, deterministic, single-alternative
assertions that cannot introduce preference divergence.

This is the core correctness claim of the whole project, and it is exactly what the
differential fuzzer (§9.4) exists to attack.

### 5.4 Case-insensitivity strategy

1. Parser resolves flag scopes → every literal/class node knows its effective `i` **and
   `u`** flags. Both matter: Rust's folding is Unicode simple folding in Unicode mode but
   ASCII-only inside `(?-u)` scopes.
2. If **no** node is `i`: emit plainly, no `i` flag.
3. **Uniform fast path**: if all case-relevant nodes are `i` *and in Unicode mode*, emit
   the JS `i` flag (under `v`, JS applies Unicode simple case folding — the same folding
   Rust uses in Unicode mode). The Unicode-mode requirement is essential: the JS `i`
   flag cannot express ASCII-only folding (`/k/iv` matches U+212A KELVIN SIGN, while
   Rust's `(?i-u)k` matches only `k`/`K`), so `i` content inside `(?-u)` scopes never
   rides the flag.
4. **`i` ∧ `(?-u)` content** — including the common
   `RegexBuilder::case_insensitive(true).unicode(false)` configuration — is expanded
   per character into `[Kk]`-style classes. ASCII folding is closed over ASCII, so this
   expansion is exactly correct with no special cases.
5. **Mixed scopes, Unicode-mode `i` over ASCII-cased content**: per-character expansion
   with the two Unicode fold special cases included — `k`/`K` expand to `[kK\u{212A}]`
   (KELVIN SIGN) and `s`/`S` to `[sS\u{17F}]` (LATIN SMALL LETTER LONG S) — because
   Unicode simple folding puts those code points in the same fold classes and a bare
   `[Kk]` expansion would silently under-match relative to Rust.
6. Unicode-mode `i` scopes containing non-ASCII cased characters, ranges over cased
   characters, or `\p` classes are **rejected** — doing this faithfully requires
   shipping Unicode case-folding tables, which fights the crate's reason to exist.
   Revisit in v1.x with a compact fold table or the JS pattern-modifiers proposal
   `(?i:...)` once Safari ships it (§13).

When the uniform `i` flag is emitted, JS also folds the *synthesized* classes — the `W`
class inside the `\b` lookaround rewrites and the `\p{...}` perl-class expansions —
whereas Rust defines `\b` as unaffected by `(?i)`. This is sound only because those
classes are closed under Unicode simple case folding (folding a code point never moves
it across the word/non-word or White_Space/Nd boundaries); the conformance corpus pins
the assumption with `(?i)…\b…` entries near cased non-ASCII text (including `K` U+212A
and `ſ` U+017F).

### 5.5 Rejected constructs (web backend returns `Error`)

The complete list — everything else in the `regex 1.11` grammar translates:

| Construct | Reason | Error message sketch |
|---|---|---|
| Mixed-case-scope with non-ASCII content (§5.4) | needs case-folding tables | `scoped case-insensitivity over non-ASCII text is not supported on the web backend` |
| `\p{...}` properties JS lacks: `Grapheme_Cluster_Break`, `Word_Break`, `Sentence_Break`, `Age`, and any other regex-supported property absent from ECMA-262/UTS#18-in-JS | needs code-point tables | `Unicode property 'gcb=Extend' is not supported on the web backend` |

Rejections surface as `Error::Syntax(msg)` where `msg` begins with
`"unsupported on web backend: ..."` and names the construct, its span in the pattern, and
a pointer to the support matrix. Reusing `Syntax` keeps the `#[non_exhaustive]` `Error`
enum layout-identical to upstream (§7.5); the distinctive prefix keeps it programmatically
detectable. Native builds compile these patterns fine — this divergence is the accepted
cost of the "loud, not silent" policy, caught the first time a web build runs.

Documentation ships a **complete support matrix** (a `SUPPORT.md` generated from the same
tables the test suite consumes, so docs and tests cannot drift).

---

## 6. Runtime design (web backend)

### 6.1 JS surface consumed

Via `js-sys`: `RegExp` (construct, `exec`, `last_index`/`set_last_index`, `source`,
`flags`), the `exec` result array (`Array`, element access, `index` property), and the
`d`-flag `indices` array. Where `js-sys`'s typed API is awkward (notably the `indices`
structure), access goes through `js_sys::Reflect`; if profiling shows boundary
chattiness, a small `#[wasm_bindgen(inline_js = ...)]` helper (e.g. flattening a
match's index pairs into a single `Int32Array`) is an acceptable escalation — a plain
extern shim can only bind existing globals, so a "pairs in one call" helper genuinely
requires `inline_js`. Anything we add stays inside `web/bindings.rs`.

Strings cross the boundary as `JsString` copies (UTF-8 → UTF-16). Single-shot calls
(`is_match`, `find`, `captures`) copy the haystack once. Iterators copy once at iterator
construction and reuse the `JsString` for the whole iteration.

### 6.2 Offset mapping (UTF-8 ⇄ UTF-16)

`exec` reports UTF-16 code-unit indices; the public API promises UTF-8 byte offsets.
Both scales increase monotonically along the string, so conversion is a linear scan that
never revisits earlier text within one operation:

- Single match: walk the `&str` from byte 0, advancing a `(utf8, utf16)` cursor to each
  requested UTF-16 index. Capture-group indices within a match are gathered, sorted, and
  resolved in the same single pass.
- Iteration: the cursor persists across `next()` calls, giving O(|haystack|) total
  mapping cost for a full iteration, not O(n·matches).

The inverse direction (`*_at(haystack, start)` takes a UTF-8 byte offset) uses the same
cursor to compute the UTF-16 `lastIndex`. A `start` that is not a char boundary panics
exactly as upstream does (slice-index panic semantics).

### 6.3 Execution semantics

- **Search from position** (`find_at` etc.): set `lastIndex` (UTF-16) and `exec` with the
  `g`-flag semantics — scan forward from `lastIndex`. This matches upstream's `*_at`
  contract, including context sensitivity: JS `^`/`$` (our `\A`/`\z` translations) still
  refer to the true string boundaries regardless of `lastIndex`, and synthesized
  lookbehinds may inspect text before `lastIndex` — exactly upstream's "the starting
  point takes surrounding context into consideration."
- **Iteration** (`find_iter`, `captures_iter`): driven entirely from Rust; we never use
  `matchAll`. After each match, resume at match end; after an **empty** match, mirror
  upstream's rule — an empty match at the end position of the previous match is skipped
  by advancing one **char** (one code point = 1 or 2 UTF-16 units) and re-searching.
  Conformance tests pin this against upstream's exact outputs, including the classic
  `a*`-on-`"aaa"`-style corpora.
- **`shortest_match`**: upstream stops at the first position where *any* match is known
  to end (`a+` on `"aaa"` → `Some(1)`); JS `exec` can only report the full
  leftmost-first match (end 3). Upstream's contract promises only "an end offset of a
  match, possibly less than the leftmost-first end", so returning the full-match end
  satisfies the contract but can exceed upstream's value. **v1 decision**: implement via
  the ordinary full-match `exec` and document the divergence. This is the single
  knowingly inexact method; it is listed in SUPPORT.md and excluded from differential
  comparison. (Open question §13: a second, quantifier-lazified emitted program could
  narrow the gap if real-world usage turns out to depend on the exact offset.)
- **`replace`/`replace_all`/`replacen`**: implemented Rust-side over `captures_iter` +
  our own `$name`/`${name}`/`$1` expansion (upstream's expansion syntax, which differs
  from JS's `$<name>`). JS `String.replace` is never used. `Replacer`, `NoExpand`,
  closure impls: pure Rust, shared logic with what upstream defines.
- **`split`/`splitn`**: Rust-side over `find_iter`, mirroring upstream's edge cases
  (leading/trailing empties, empty pattern).

### 6.4 `RegexBuilder` knob disposition (web)

| Knob | Disposition |
|---|---|
| `case_insensitive`, `multi_line`, `dot_matches_new_line`, `swap_greed`, `ignore_whitespace`, `unicode`, `octal`, `crlf`, `line_terminator` | honored — parser-level, per §5 |
| `nest_limit` | honored by our parser (default 250, as upstream) |
| `size_limit`, `dfa_size_limit` | accepted, ignored — no compiled-program size exists; `Error::CompiledTooBig` is consequently never returned on web (documented) |

---

## 7. Cross-cutting design points

### 7.1 `Send + Sync` without lying: the lazy compile registry

`regex::Regex: Send + Sync` is load-bearing — `static` / `OnceLock` / `lazy_static`
usage is ubiquitous. A cached `JsValue` is neither. Design:

- `Regex` stores only `Send + Sync` data: pattern string, `JsProgram`, group map, and an
  `Arc<CompileToken>` — a unique ID shared by clones (clones share compilations).
- A **thread-local registry** `HashMap<TokenId, RegExp>` compiles the JS `RegExp` on
  first use per thread and caches it. Today's `wasm32-unknown-unknown` is single-threaded,
  so this is one lazy compile per `Regex` in practice; if a future build enables wasm
  threads, the design remains sound (per-thread recompile, no UB) instead of becoming
  undefined behavior. Registry entries are dropped when the last `Arc<CompileToken>`
  drops. Liveness tracking must work cross-thread — `Drop` may run on a different
  thread than the one(s) holding a compiled entry, so any thread-local tombstone
  scheme leaks. Instead each registry entry stores a `Weak<CompileToken>` alongside
  the `RegExp`; a thread's registry opportunistically sweeps its own map (on insert,
  or every N accesses) and evicts entries whose `Weak` is dead. No cross-thread
  signaling is needed at all, eviction is at worst deferred to the owning thread's
  next sweep, and on today's single-threaded wasm this degenerates to the trivial
  case.
- `Regex::new` performs **parse + translate eagerly** (so errors surface at `new`, per
  the fidelity policy) and also eagerly constructs the `RegExp` once on the calling
  thread — catching engine-level `SyntaxError` (e.g. below-baseline engine) at `new`
  rather than first match.

### 7.2 The `Match`/`Captures` lifetimes

`Match<'h>` holds `&'h str` + byte range — identical to upstream, sliced from the
haystack after offset mapping. No JS values live in public types, which keeps all public
types `Send`/`Sync`/borrow-check-compatible exactly as upstream.

### 7.3 Group naming

Name→index and index→name maps live in `Regex` (built by `analyze`). `captures.name("x")`
resolves Rust-side then indexes the JS match array. `capture_names()` iterates the stored
`Vec<Option<Box<str>>>`. JS never sees group names (§5.2), so JS naming restrictions are
irrelevant.

### 7.4 `RegexSet`

Compiled as N independent programs. `is_match` probes until first hit; `matches` probes
all N. Upstream's contract (which patterns matched, not where) is fully expressible.
Documented perf note: native `RegexSet` is a single multi-pattern automaton; web is O(N)
scans. `RegexSetBuilder` shares the builder plumbing. Empty set, `len`, `is_empty`,
`patterns` — direct.

### 7.5 `Error` parity

The enum is re-declared identically (`Syntax(String)`, `CompiledTooBig(usize)`,
`#[non_exhaustive]`) with matching `Display`/`Debug`/`std::error::Error` impls. Web
rejections use `Syntax` with the `unsupported on web backend:` prefix (§5.5).
`CompiledTooBig` is constructed only by native (via re-export) — on web the variant
exists but is never produced.

### 7.6 Diagnostics

If the engine's `RegExp` constructor throws on our emitted program (below-baseline
engine, or an emitter bug), the error message includes the emitted source, the flags,
and the baseline requirement — turning "weird SyntaxError in production" into an
actionable report.

---

## 8. Documented semantic caveats (web)

Collected in one README section; each is loud, none is silent-divergence in match
*results*:

1. **ReDoS**: no linear-time guarantee on web; a safe-on-native pattern may backtrack
   catastrophically in JS. Guidance: treat untrusted-pattern use cases as native-only.
2. **Performance profile**: boundary copies, offset scans, O(N) `RegexSet`.
3. **`size_limit` inert / `CompiledTooBig` unreachable** on web.
4. **`shortest_match` end offset** may exceed upstream's (§6.3).
5. **Rejection asymmetry**: a few patterns compile native-only (§5.5).
6. **`regex::bytes` absent** on web until v2.
7. **Unicode-version skew**: `\p{...}` classes and case folding are evaluated against
   the *host engine's* Unicode tables, which vary by engine and version and will
   generally differ from the UCD snapshot vendored by the pinned upstream `regex` —
   newly assigned code points in particular can classify differently. Goal 2's parity
   claim is therefore relative to the Unicode version of the engine under test (CI
   pins Node 22, §9.6); exact parity across arbitrary engines is not achievable
   without shipping our own tables, which would defeat the crate's purpose.

---

## 9. Testing strategy

Five layers, each with a distinct failure mode it exists to catch. Layers 1–2 run on the
host with no wasm toolchain; layers 3–5 involve Node.

### 9.1 Transpiler golden tests (host, `cargo test`)

Pure `syntax/` tests: pattern in → exact emitted `(source, flags, group-map)` out, plus
rejection tests asserting every documented-unsupported construct fails with the right
message. Golden files reviewed in PRs — translation changes are always visible diffs.
This is the fast inner loop and runs on every platform in the matrix.

### 9.2 Conformance corpus — native leg (host, `cargo test`)

A single declarative corpus (`tests/corpus/*.toml`) of
`(pattern, builder-options, haystack, expected: matches/spans/captures/split/replace)`
entries, hand-curated around every subtlety this document names: empty-match iteration,
`(?m)`/CRLF anchors, `\b` near non-ASCII, `*_at` context, class set algebra, offset
correctness on multi-byte/astral text, replacement expansion syntax, and the full
case-folding matrix of §5.4 — uniform vs scoped `(?i)`, `(?i-u)` ASCII-only folding,
haystacks containing `k`/`s`/`K` (U+212A)/`ſ` (U+017F), and `(?i)` interaction with
`\b`.

The native leg runs the corpus against the **real `regex` crate** (a dev-dependency) —
validating the *corpus itself*: every `expected` value is machine-checked against
upstream, so our expectations can never drift from upstream reality. Corpus entries are
therefore hand-written but upstream-verified.

The native leg additionally asserts the hand-rolled `escape` (§4) is byte-identical to
`regex::escape` over all of ASCII plus a Unicode sample set — `escape` output is
observable as a string, and native re-exports upstream's implementation while web uses
ours, so the drop-in claim requires exact agreement.

### 9.3 Conformance corpus — web leg (Node, `wasm-bindgen-test`)

The same corpus files, embedded via `include_str!`, executed against this crate compiled
to `wasm32-unknown-unknown`, run by `wasm-bindgen-test-runner` under **Node** (configured
via `.cargo/config.toml` runner + `wasm_bindgen_test_configure!` defaulting to Node's
JS-only mode). Together with 9.2 this proves: `us-on-web ≡ upstream-on-native` for every
corpus entry, byte offsets included.

### 9.4 Differential fuzzing (host + Node subprocess)

The layer most likely to catch real transpiler bugs. A seeded, hand-rolled generator
(dev-only) produces random ASTs from the **supported** grammar — including `(?i:...)`
and `(?-u:...)` scope productions — renders them to Rust pattern strings, and generates
adversarial haystacks (boundary chars, astral plane, `\r\n`, empties, near-miss
prefixes, and fold-sensitive characters like `K` U+212A and `ſ` U+017F). For each case:

- **expected**: run through real `regex` on the host;
- **actual**: transpile via `__internal::transpile`, then execute the emitted JS program
  in a **Node subprocess** (`tests/js/diff-runner.mjs` — a ~100-line shim that reads
  `(source, flags, haystack, ops)` as JSON on stdin, replays our documented execution
  algorithm from §6.3, and emits UTF-16 spans as JSON, which the host converts and
  compares).

This deliberately tests **translation semantics without wasm in the loop** (fast,
debuggable — a failing case prints pattern, haystack, emitted JS, both result sets, and
the reproducing seed). The shim does re-implement the §6.3 execution algorithm, so a
bug shared by the spec and the shim would pass it silently; to close that loop, the
nightly run also routes a **sample of generated cases through the real wasm build** —
written out as a fixture consumed by a `wasm-bindgen-test` target on Node, asserting
the crate's actual public-API output against native `regex` end-to-end. CI runs a
fixed-seed smoke batch per PR (~10⁴ cases) and a scheduled nightly long run (~10⁶)
whose failing seeds upload as artifacts and become permanent corpus entries. Per §8
caveat 7, all differential parity claims are relative to the pinned CI engine's
Unicode version.

`shortest_match` is excluded (§6.3); everything else — `is_match`, `find`, `find_iter`,
`captures(_iter)` with all group spans, `split`, `replace_all` — is compared exactly.

### 9.5 Upstream suite import (host + Node)

Vendor the applicable portion of upstream's `testdata/*.toml` (the `regex` repo's own
cross-engine test corpus; MIT/Apache-2.0, headers retained) plus a small dev-only parser
for its format. A checked-in skip-list (with reasons: `bytes`-only, unsupported
construct, `size_limit`-dependent…) filters it; everything not skipped runs through both
the native leg (sanity) and the web leg (the real assertion). Skip-list shrinkage over
time is a tracked metric — it is the objective measure of parity coverage.

### 9.6 GitHub CI

```yaml
# .github/workflows/ci.yml (sketch)
name: CI
on: [push, pull_request]

jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: rustup target add wasm32-unknown-unknown
      - run: cargo fmt --check
      - run: cargo clippy --all-targets -- -D warnings
      - run: cargo clippy --all-targets --no-default-features -- -D warnings
      - run: cargo clippy --target wasm32-unknown-unknown -- -D warnings
      # js-less wasm is a deliberate compile_error! (§2.2) — assert it stays one:
      - run: "! cargo check --target wasm32-unknown-unknown --no-default-features"

  test-host:                     # layers 9.1, 9.2, native leg of 9.5
    strategy:
      matrix: { rust: [stable, "<MSRV>"] }
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: rustup toolchain install ${{ matrix.rust }}
      - run: cargo +${{ matrix.rust }} test

  test-web-node:                 # layers 9.3, web leg of 9.5
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: 22 }
      - run: rustup target add wasm32-unknown-unknown
      - uses: taiki-e/install-action@v2
        with: { tool: wasm-bindgen-cli@<pinned to wasm-bindgen dep version> }
      - run: cargo test --target wasm32-unknown-unknown
        env:
          CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER: wasm-bindgen-test-runner

  test-differential:             # layer 9.4, fixed-seed smoke batch
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with: { node-version: 22 }
      - run: cargo test --test differential -- --seed-batch smoke

  size-report:                   # non-blocking; posts to job summary
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: rustup target add wasm32-unknown-unknown
      - uses: taiki-e/install-action@v2
        with: { tool: wasm-opt }
      - run: ./ci/size-report.sh   # builds examples/size-probe twice:
                                   # against this crate (web backend) and against
                                   # upstream regex; wasm-opt -Oz both; emits a
                                   # size table into $GITHUB_STEP_SUMMARY

# separate workflow: nightly cron running the 10^6-case differential batch,
# uploading failing seeds as artifacts.
```

Notes: `wasm-bindgen-cli` must be version-pinned to the `wasm-bindgen` dependency
(runner/macro version coupling); Node 22 comfortably exceeds the `v`-flag baseline. No
browser jobs in v1 — Node is the CI contract and browser `RegExp` behavior is
spec-conformant across engines; a headless-browser job is a cheap later addition via
`wasm-bindgen-test`'s browser mode if evidence ever demands it.

---

## 10. Binary size story

The point of the crate, so it is measured, not assumed. Expectations to validate with
the `size-report` job from day one:

- Upstream `regex` (default features) contributes roughly 300–700 KiB to an
  `-Oz`+`wasm-opt` `.wasm` depending on features and usage (automata engines, Unicode
  tables, `aho-corasick`, `memchr`).
- This crate's web backend budget: **≤ 50 KiB** added `.wasm` for parser + emitter +
  runtime + the `\p`-name canonicalization table (name strings only — the deliberate
  absence of any code-point tables (§5.2) is what keeps this small).

The size-report job tracks both numbers on every PR; the budget is a review gate, not a
hard CI failure, until the implementation stabilizes.

---

## 11. Milestones

| # | Deliverable | Exit criterion |
|---|---|---|
| M1 | Crate skeleton: target gating, feature plumbing, native re-export, CI (lint + host tests) green | native build is a working `regex` drop-in on all non-web targets |
| M2 | `syntax/`: parser, AST, analyze, emitter; golden tests (9.1); SUPPORT.md generation | full grammar parses; matrix rows implemented or rejected as specified |
| M3 | `web/` core: bindings, registry, offsets, `Regex` single-shot API (`is_match`/`find`/`captures` + `*_at`), corpus running both legs (9.2/9.3) in CI | corpus green on Node |
| M4 | Iterators, `split*`, `replace*`/`Replacer`, `CaptureLocations`, remaining methods | full method parity minus `RegexSet` |
| M5 | `RegexSet`, `Error` parity polish, builder knob completeness | API-parity compile test (a crate that exercises every public item against both backends) passes |
| M6 | Differential fuzzer + Node shim (9.4), upstream suite import (9.5), nightly cron | smoke batch in PR CI; skip-list reviewed |
| M7 | Size probe + report job, README (caveats §8, support matrix, compat table), publish `1.11.0` | size budget met; docs complete |

---

## 12. Future work: `regex::bytes` (v2 sketch)

`bytes::Regex` matches on arbitrary `&[u8]`. JS strings cannot hold arbitrary bytes, but
a latin-1-style embedding can: map each byte `b` to code point `U+00b`, pattern-side
rewrite every construct to byte semantics (`(?-u)` mode is the natural core), and match
the embedded haystack with offsets mapping 1:1. Unicode-mode constructs over multi-byte
UTF-8 would need re-expression as byte-sequence alternations — the significant
sub-project that justified deferral. The v1 architecture reserves room: the emitter is
already parameterized over a "semantic mode" (Unicode/ASCII), and byte mode becomes a
third.

## 13. Open questions (tracked as issues at repo creation)

1. `shortest_match` divergence (§6.3): accept documented divergence vs. emit a second
   lazified program — measure whether any real-world crater-style usage depends on the
   exact offset.
2. Adopt JS pattern modifiers `(?i:...)` (shipping in V8; not yet Safari) to lift the
   §5.4 rejection once the baseline allows.
3. Headless-browser CI job: add if any Node-vs-browser `RegExp` divergence is ever
   reported.
4. Whether to publish the pure `syntax/` transpiler as its own internal crate for reuse
   (e.g. by non-wasm-bindgen JS toolchains).
