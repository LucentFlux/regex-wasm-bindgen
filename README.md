# regex-wasm-bindgen

A drop-in replacement for the [`regex`](https://docs.rs/regex) crate that cuts hundreds
of KiB from web `.wasm` binaries.

On every target except `wasm32-unknown-unknown` this crate **is** `regex`: it re-exports
it wholesale, so native behaviour is upstream's by construction rather than by imitation.
On `wasm32-unknown-unknown` it hand-translates patterns into equivalent JavaScript
`RegExp` programs and runs them in the host engine through `wasm-bindgen`. The browser
already ships a regex engine; the automata and Unicode tables that make `regex` fast do
not need to ship again inside your `.wasm`.

```toml
[dependencies]
regex = { package = "regex-wasm-bindgen", version = "1.11" }
```

Your code then compiles and behaves identically on every target -- `use regex::Regex;`
and the rest keep working verbatim.

## Binary size

Measured by [`ci/size-report.sh`](ci/size-report.sh), which builds the same program twice
and runs the real pipeline (`cargo build` → `wasm-bindgen` → `wasm-opt -Oz`). The brotli
column is the same binary at `brotli -q 11` -- maximum compression, which is how
production servers actually serve `.wasm`:

| Build | `.wasm` | brotli -q 11 | added by the regex engine |
|---|---:|---:|---:|
| baseline (no regex engine) | 17 KB | 6.6 KB | -- |
| upstream `regex` | 790 KB | 197 KB | 755 KiB |
| this crate (web backend) | 83 KB | 35 KB | 65 KiB |

**89% smaller -- 82% smaller over the wire.** The numbers are reported on every PR from
the job summary, because binary size is the point of the crate and so is measured rather
than assumed. (The "added" column depends on how small the baseline build itself gets,
which moves with the toolchain; the total is the stable figure, and it is the one CI
enforces.)

The engine's share splits as roughly 62 KiB of code (parser, emitter, runtime) and 17 KiB
of data (mostly the `\p{...}` name table). That is above the 50 KiB budget the design set,
and shrinking it is the top open item -- see [Status](#status). CI fails above a hard
ceiling of 83 KiB total, so the figure can only move down from here, and it fails if
`core::fmt::write` reappears in the probe -- the formatting machinery cannot be
dead-code-eliminated once anything reachable formats, so keeping it out is enforced
rather than hoped for.

## Speed

The size win is paid for in throughput, and the price is measured rather than left as
folklore: [`ci/bench-report.sh`](ci/bench-report.sh) builds the same probe program the
size report measures -- both engines, through the same shipping pipeline -- and times
both under Node on every PR. A representative run (Node 22, ~23 KiB of log-shaped
haystack per call):

| Engine | per `probe` call | calls/s |
|---|---:|---:|
| upstream `regex` | 4.2 ms | ~240 |
| this crate (web backend) | 21.8 ms | ~46 |

Roughly **5x slower** on this workload, which is the documented trade (see
[What differs on the web](#what-differs-on-the-web)): haystacks are copied across the
wasm/JS boundary and offsets mapped between UTF-8 and UTF-16, in exchange for the size
win above. The numbers are advisory, like the size budget; the only thing the benchmark
*fails* on is the two engines disagreeing about the workload's answers, because then the
timings would compare different work.

## Compatibility

| This crate | Tracks `regex` |
|---|---|
| `1.11.x` | `1.11` |

The major.minor version tracks upstream; the patch component is ours, so transpiler and
runtime fixes ship independently of upstream releases.

**MSRV: 1.77**, which is `max(regex's MSRV, wasm-bindgen's MSRV)`. CI enforces it.

### Targets and features

| Target | Backend |
|---|---|
| anything not `wasm32` | native (`pub use regex::*`) |
| `wasm32-wasip1` / `wasm32-wasip2` | native -- no browser is guaranteed |
| `wasm32-unknown-unknown` + `js` (default) | **web backend** |
| `wasm32-unknown-unknown` without `js` | a hard `compile_error!` explaining the `js` feature |

`wasm32-unknown-unknown` is also used by non-JS embedders, so the web backend is opt-out
rather than implied by the target -- the same model `getrandom` uses. There is
deliberately no native fallback on that target: Cargo cannot pull in `regex` based on a
feature being *off*, and shipping it unconditionally would put its compile cost and code
size on every web user.

Every upstream feature (`std`, `perf`, `perf-dfa`, `unicode`, `unicode-case`, …) exists
here and forwards to `regex` wherever that dependency is active, so an existing
`Cargo.toml` feature selection keeps working verbatim. On the web backend they are inert:
Unicode is always fully on, and there is no compiled program to size-limit.

### JavaScript engine baseline

The emitted programs use the `v` (unicodeSets), `d` (hasIndices), `g` and `i` flags:
**Node 20+, Safari 17+, evergreen Chrome/Firefox**. The `v` flag is what gives us native
class set operations and `\p{...}` inside set expressions, which is why this crate ships
no Unicode code-point tables at all. An older engine fails at `Regex::new` with an error
that includes the emitted source, the flags and the baseline requirement.

`\p{...}` is emitted in the shortest spelling the standard requires engines to accept, so
`\p{Script=Adlam}` goes out as `\p{sc=Adlm}` -- the same class, in a name table a third of
the size. The two spellings are interchangeable to an engine, but the short one is what
appears in error messages and in anything else that shows the emitted source.

## What differs on the web

Match *results* never differ silently. The handful of patterns the web backend cannot
translate faithfully fail at `Regex::new` with a message beginning
`unsupported on web backend:` -- loudly, the first time a web build runs, rather than by
matching differently in production. [`SUPPORT.md`](SUPPORT.md) has the complete list; it
is generated from the same table the tests execute, so it cannot drift.

The behavioural caveats that do exist:

1. **No linear-time guarantee.** JS engines backtrack. A pattern that is ReDoS-safe with
   `regex` on native may backtrack catastrophically on the web. Treat untrusted-pattern
   use cases as native-only.
2. **Performance profile.** Haystacks are copied across the wasm/JS boundary, offsets are
   mapped between UTF-8 and UTF-16, and `RegexSet` probes its patterns one at a time
   instead of running one multi-pattern automaton. Binary size is the goal; speed is the
   accepted cost.
3. **`size_limit` is inert**, and `Error::CompiledTooBig` is therefore never returned --
   there is no compiled program to bound.
4. **`shortest_match` may report a later end offset** than upstream. Upstream can stop as
   soon as *some* match is known to end (`a+` on `"aaa"` gives `Some(1)`); a JS `exec`
   can only report the full leftmost-first match (`Some(3)`). Upstream's contract
   promises only "an end offset of a match", so this satisfies it, but the number
   differs.
5. **Rejection asymmetry.** A few patterns compile natively and not on the web; see
   `SUPPORT.md`.
6. **`regex::bytes` is native-only** in this release. Web code that uses it fails to
   *compile*, which is the loud failure we want. It is the one documented API hole.
7. **Unicode-version skew.** `\p{...}` classes and case folding are evaluated against the
   *host engine's* Unicode tables, which vary by engine and version and will generally
   differ from the UCD snapshot vendored by upstream `regex`; newly assigned code points
   in particular can classify differently. Parity is therefore claimed relative to the
   Unicode version of the engine under test (CI pins Node 22). Exact parity across
   arbitrary engines is not achievable without shipping our own tables, which would
   defeat the point.

## How it works

```
src/
  lib.rs        cfg dispatch: native re-export vs web implementation
  escape.rs     regex::escape, hand-rolled (the web backend needs its own)
  syntax/       ALWAYS COMPILED, zero JS dependencies -- host-testable
    parser.rs     hand-rolled parser for the regex 1.11 grammar -> Ast
    ast.rs        the tree; every node carries its effective flags
    analyze.rs    capture metadata, UTF-8 validity, the case-folding strategy
    emit.rs       Ast -> JsProgram { source, flags, group map }
    unicode.rs    \p{...} name canonicalization (names only, no code points)
    error.rs      error codes; messages rendered only when asked for
    fmt.rs        push_dec / push_hex -- the reason nothing here uses format!
  web/          cfg(wasm32-unknown-unknown + feature "js")
    bindings.rs   the JS surface: RegExp, exec, lastIndex, the `d` indices array
    runtime.rs    the compiled-handle registry and the execution loop
    offsets.rs    UTF-8 <-> UTF-16 offset mapping
    expand.rs     $name / ${name} / $1 interpolation
    regex.rs      Regex, Match, Captures, CaptureLocations, iterators
    replace.rs    the Replacer trait and its impls
    set.rs        RegexSet
    error.rs      Error
```

The layering decision that matters: **`syntax/` has no JS dependencies and compiles on
every target.** Pattern → JS-source translation is a pure function, so the whole
transpiler is unit-testable with plain `cargo test`. `offsets.rs` and `expand.rs` are the
same -- they live under `web/` because that is where they are used, but they compile
everywhere so the host test layers exercise the real implementations rather than copies.

Constructs whose Rust and JavaScript meanings differ are rewritten *structurally* rather
than mapped onto the nearest JS flag. `.` becomes `[^\n]`, because JS's `.` also excludes
`\r` and U+2028/U+2029. `(?m)^` becomes `(?:^|(?<=\n))`, because JS's `m` breaks on those
too. `\d` becomes `\p{Nd}`, because JS's `\d` is ASCII. `\b` becomes a pair of lookarounds
over `regex`'s Unicode word class. The upshot is that the only JS flags ever set are `v`,
`d`, `g`, and -- when case-insensitivity is uniform across the pattern -- `i`.

`Regex` stays `Send + Sync` (which `static`/`OnceLock`/`lazy_static` usage depends on) by
storing only plain data plus an id; the `RegExp` object itself lives in a thread-local
registry that compiles it on first use per thread.

## Testing

Six layers, each with a distinct failure mode it exists to catch:

| Layer | Command | Catches |
|---|---|---|
| Transpiler goldens | `cargo test --test golden` | any change to the emitted program, as a reviewable diff |
| Parse agreement | `cargo test --test parse_agreement` | the parser accepting or rejecting something `regex` does not |
| Conformance corpus, native leg | `cargo test --test corpus` | a wrong *expectation* -- it runs against the real `regex` |
| Conformance corpus, web leg | `cargo test --target wasm32-unknown-unknown --test corpus` | the web backend disagreeing with upstream |
| Upstream suite, both legs | `cargo test --test upstream` (per target) | drift from `regex`'s own vendored `testdata/*.toml` |
| Differential fuzzing | `cargo test --release --test differential` | translation bugs on generated patterns |

The corpus is one declarative file run by both legs. The native leg machine-checks every
expectation in it against upstream `regex`, so the hand-written entries cannot drift from
upstream reality; the web leg then runs the same file against this crate compiled to wasm
under Node. Passing both is what "`us-on-web` == `upstream-on-native`" means, byte offsets
included. (Writing the corpus, four of the hand-written expectations were wrong; the
native leg caught all four.)

The upstream suite is `regex` 1.11.3's own `testdata/*.toml`, vendored verbatim under
`tests/upstream/` and driven by upstream's own `regex-test` harness, ported to build this
crate instead. It runs the same two-leg scheme as the corpus: the native leg runs every
test with no skips, proving the vendored data and the ported harness still agree with
upstream reality, and the web leg runs behind the `SKIP_WEB` list in `tests/upstream.rs`.
That list is the parity metric -- 126 of the suite's tests today, every one a documented
compile-time rejection (empty-matchable repetition bodies, captures inside repetition,
`\p{...}` properties JS lacks; see `SUPPORT.md`) and none a behavioural mismatch -- and it
should only shrink. The web leg still exercises ~2,400 probes against the web backend.

The differential fuzzer is the layer most likely to catch real bugs. It generates patterns
from the supported grammar, runs them through the real `regex` for the expected answer,
and runs the *emitted JS program* through Node for the actual one -- deliberately without
wasm in the loop, so a failing case prints the pattern, the haystack, the emitted JS, both
result sets and a reproducing seed.

Regenerate goldens and `SUPPORT.md` with `UPDATE_GOLDEN=1 cargo test --test golden`, and
the `\p{...}` name table with `ci/gen-unicode-names.py` (which needs `node` and a
`regex-syntax` checkout; `--check` re-derives the table and diffs it against the committed
one instead of writing it).

## Status

Working and tested end to end: the corpus and the vendored upstream suite pass on both
backends, the API-parity suite compiles and passes against both, and the differential
fuzzer runs clean over tens of thousands of generated cases.

Known gaps:

- **Size budget.** Still above the 50 KiB target (see above), and shrinking it is the
  top open item. Packing the `\p{...}` alias table took 15.4 KiB of data down to
  5.0 KiB; building the emitted program and every error message by hand -- no
  `format!`, so `core::fmt::write` is not in the binary at all -- took 15 KiB off the
  total; and replacing the boxed-tree `Ast` with a flat node tape
  (`src/syntax/tape.rs`) took a further 2.3 KiB, all of it code. That last one came in
  well under the 8-12 KiB
  [issue #6](https://github.com/LucentFlux/regex-wasm-bindgen/issues/6) estimated,
  because two of the three things that estimate priced in -- the byte cursor and
  span-based group names -- had already landed with the emitter rewrite, and because
  the walk machinery a tape needs (a work stack, a per-node property byte) is not free
  either. What is left is mostly the grammar itself. Of the remainder, ~5 KiB is
  dlmalloc, which belongs to the final binary rather than to this crate: a smaller
  allocator (`lol_alloc`, `talc`) is a user-side lever. Around 6 KiB of `core::fmt`
  also survives -- `Formatter::pad` and the `Debug` ecosystem, though not
  `core::fmt::write` -- retained through the indirect call table by something the
  profile has not yet pinned down; finding it is the next lever worth pulling.
- **`regex::bytes`** is native-only, as designed for this release.
- **The upstream skip-list is 126 entries long.** All of them are compile-time
  rejections of constructs the web backend deliberately refuses (see `SUPPORT.md`);
  supporting the rewritable ones -- bounded empty-matchable repetitions especially --
  would shrink the list.

See [DESIGN.md](DESIGN.md) for the full design rationale, and `SUPPORT.md` for the
construct-by-construct matrix.

## License

MIT OR Apache-2.0, matching upstream `regex`.
