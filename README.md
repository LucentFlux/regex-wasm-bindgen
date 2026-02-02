# regex-wasm-bindgen

A Rust crate that provides the same API as the [`regex`](https://crates.io/crates/regex) crate, but delegates to the browser's native JavaScript `RegExp` engine via `wasm-bindgen`. This dramatically reduces WASM binary size for browser-targeted WebAssembly applications.

## Motivation

The Rust `regex` crate adds **~500KB-720KB** to WASM binaries, largely due to Unicode table data. In one documented case, removing `regex` reduced a WASM binary from 991KB to just 24KB. When running in a browser, there's already a perfectly capable regex engine available in JavaScript—this crate lets you use it instead.

## Prior Art

| Crate | Approach | Notes |
|-------|----------|-------|
| [`js-regexp`](https://crates.io/crates/js-regexp) | Direct bindings to JS `RegExp` | Different API from `regex` crate; experimental |
| [`regress`](https://github.com/ridiculousfish/regress) | Pure Rust ECMAScript regex | Full WASM binary, but JS-compatible syntax |
| [`fancy-regex`](https://crates.io/crates/fancy-regex) | Extends `regex` with backrefs/lookaround | Full binary size, adds features |
| [`js-sys::RegExp`](https://docs.rs/js-sys/latest/js_sys/struct.RegExp.html) | Raw bindings | Low-level, no ergonomic API |

**This crate aims to be different**: provide a drop-in replacement for the `regex` crate's API while using the browser's regex engine under the hood.

## Key Semantic Differences

### Features Supported in JavaScript but NOT in Rust's `regex` crate

The Rust `regex` crate deliberately excludes these features to guarantee O(m × n) linear-time matching:

| Feature | JavaScript | Rust `regex` |
|---------|------------|--------------|
| Backreferences (`\1`, `\2`) | ✅ | ❌ |
| Lookahead (`(?=...)`, `(?!...)`) | ✅ | ❌ |
| Lookbehind (`(?<=...)`, `(?<!...)`) | ✅ (ES2018+) | ❌ |

**Impact**: Patterns using these features will compile with `regex` but behave as literal text or fail. Our crate could potentially *support* these features since JS handles them natively, but for API compatibility we should reject them at compile time (matching `regex` crate behavior).

### Syntax Differences

| Feature | Rust `regex` | JavaScript |
|---------|--------------|------------|
| Named captures | `(?P<name>...)` | `(?<name>...)` |
| Verbose mode | `(?x)` with `#` comments | Not supported |
| Unicode properties | `\p{Greek}`, `\P{Greek}` | `\p{Script=Greek}` (requires `u` flag) |
| Flags in pattern | `(?i)`, `(?m)`, etc. | Not supported inline |

**Impact**: We must translate patterns at construction time.

### Unicode Handling

This is the trickiest area:

| Aspect | Rust `regex` | JavaScript |
|--------|--------------|------------|
| String encoding | UTF-8 | UTF-16 |
| `\w`, `\d`, `\s` | Unicode-aware by default | ASCII only (unless `u` flag) |
| `\b` (word boundary) | Unicode-aware | ASCII only (unless `u` flag) |
| `.` matches | Any codepoint except `\n` | Any UTF-16 code unit (except `\n`) |
| Unicode properties | Extensive support | ES2018+ with `u` flag |

**Impact**:
- We should always use the `u` flag for Unicode correctness
- Match positions returned by JS are UTF-16 code unit indices; we must convert to UTF-8 byte indices
- Some Unicode property syntax requires translation

### API Mapping

| Rust `regex` | JavaScript `RegExp` | Notes |
|--------------|---------------------|-------|
| `Regex::new(pattern)` | `new RegExp(pattern, flags)` | Need pattern translation |
| `is_match(text)` | `regexp.test(text)` | Direct mapping |
| `find(text)` | `regexp.exec(text)` | Returns match info |
| `find_iter(text)` | `text.matchAll(regexp)` | Requires `g` flag |
| `captures(text)` | `regexp.exec(text)` | Groups in result array |
| `captures_iter(text)` | `text.matchAll(regexp)` | Requires `g` flag |
| `Match::start()` / `end()` | `match.index` / computed | UTF-16 → UTF-8 conversion needed |
| `Captures::name(n)` | `match.groups[n]` | Named groups object |
| `RegexSet` | Multiple `RegExp` objects | No native equivalent |

## Key Implementation Challenges

### 1. Pattern Translation

We need to translate Rust regex syntax to JavaScript regex syntax:

```
(?P<name>...) → (?<name>...)
(?i)pattern   → new RegExp("pattern", "iu")
(?x) mode     → strip comments and whitespace (preprocess)
\p{Greek}     → \p{Script=Greek} (with u flag)
```

Consider using `regex-syntax` crate to parse and validate patterns, then emit JS-compatible syntax.

### 2. Position Index Conversion

JavaScript returns positions as UTF-16 code unit offsets. Rust's `regex` returns UTF-8 byte offsets.

```rust
// JS: "café".indexOf("é") returns 3 (UTF-16 units)
// Rust: we need byte offset 4 (UTF-8 bytes: c=1, a=1, f=1, é=2)
```

For characters outside the BMP (emoji, etc.), this gets more complex—JavaScript uses surrogate pairs (2 UTF-16 units), while Rust uses 4 UTF-8 bytes.

**Solution**: Build an index mapping or convert on-the-fly when returning `Match` objects.

### 3. Stateless Iteration

JavaScript's regex with `g` flag maintains state via `lastIndex`. Rust's iterators are stateless from the user's perspective.

**Solution**: Create fresh `RegExp` objects or reset `lastIndex` for each iterator.

### 4. Unicode Property Mapping

Rust's `regex` and JavaScript use slightly different Unicode property syntax:

```
Rust:       \p{L}           \p{Greek}         \p{Lowercase_Letter}
JavaScript: \p{L}           \p{Script=Greek}  \p{Ll}
```

Need a mapping table for property names.

### 5. Error Handling

Both engines have different error messages. We should catch JS `SyntaxError` and translate to `regex::Error`-compatible errors.

### 6. `RegexSet` Implementation

JavaScript has no native equivalent. Options:
- Multiple `RegExp` objects, test sequentially (simple, slower)
- Combine patterns with alternation `(pat1)|(pat2)|...` and check which group matched (complex, faster)

## Proposed Implementation Plan

### Phase 1: Core Infrastructure

1. **Project setup**
   - Create `Cargo.toml` with `wasm-bindgen`, `js-sys` dependencies
   - Set up conditional compilation for WASM target

2. **Pattern translation module**
   - Parse Rust regex syntax (consider using `regex-syntax` crate)
   - Emit JavaScript-compatible pattern string
   - Handle named groups, flags, Unicode properties

3. **Position conversion utilities**
   - UTF-8 ↔ UTF-16 index conversion
   - Efficient for both single lookups and iteration

### Phase 2: Core Types

4. **`Regex` struct**
   - Wraps `js_sys::RegExp`
   - Stores original pattern and flags
   - Caches UTF-8/UTF-16 mapping data

5. **`Match` struct**
   - Stores matched text, start/end positions (as UTF-8 byte indices)
   - Implements `AsRef<str>`, etc.

6. **`Captures` struct**
   - Wraps JS match result
   - Provides indexed access (`captures.get(0)`)
   - Provides named access (`captures.name("foo")`)

### Phase 3: Iterators

7. **`Matches` iterator** (for `find_iter`)
8. **`CaptureMatches` iterator** (for `captures_iter`)
9. **`Split` and `SplitN` iterators**

### Phase 4: Additional Features

10. **`RegexSet` type**
    - Likely using alternation approach for performance

11. **`RegexBuilder`**
    - Configure case insensitivity, multi-line, etc.

12. **`bytes::Regex`** (stretch goal)
    - May not be fully possible since JS operates on strings

### Phase 5: Testing & Compatibility

13. **Test suite**
    - Port relevant tests from `regex` crate
    - Edge cases: Unicode, empty matches, overlapping patterns

14. **Documentation**
    - Document any semantic differences
    - Provide migration guide

## Feature Parity Checklist

### Must Have (Core API)
- [ ] `Regex::new()`
- [ ] `Regex::is_match()`
- [ ] `Regex::find()` / `find_iter()`
- [ ] `Regex::captures()` / `captures_iter()`
- [ ] `Regex::split()` / `splitn()`
- [ ] `Regex::replace()` / `replace_all()`
- [ ] `Match` type with `start()`, `end()`, `as_str()`
- [ ] `Captures` with index and named access

### Should Have
- [ ] `RegexBuilder`
- [ ] `RegexSet`
- [ ] `Regex::captures_len()`
- [ ] `Regex::capture_names()`

### Nice to Have
- [ ] `bytes::Regex` (for `&[u8]` matching)
- [ ] `Regex::shortest_match()`
- [ ] Full `regex-syntax` compatibility

### Explicitly Out of Scope
- Linear-time guarantees (JS uses backtracking)
- Streaming/incremental matching
- Non-browser WASM environments (e.g., WASI)

## Open Questions

1. **Should we support backreferences/lookaround?**
   - Pro: JS supports them; users might expect them
   - Con: Not API-compatible with `regex` crate; could cause confusion

2. **How to handle patterns that are valid in Rust but not JS?**
   - Option A: Error at construction time
   - Option B: Best-effort translation with documented limitations

3. **Performance characteristics documentation?**
   - JS regex can have exponential backtracking; should we warn users?

4. **Should this be a drop-in replacement or a similar-but-different API?**
   - Full drop-in: users can `use regex_wasm_bindgen as regex`
   - Similar API: some intentional differences for clarity

## References

- [Rust `regex` crate documentation](https://docs.rs/regex/latest/regex/)
- [Rust `regex` GitHub repository](https://github.com/rust-lang/regex)
- [`js-regexp` crate](https://crates.io/crates/js-regexp)
- [`regress` crate](https://github.com/ridiculousfish/regress)
- [`js-sys::RegExp` documentation](https://docs.rs/js-sys/latest/js_sys/struct.RegExp.html)
- [MDN: JavaScript Regular Expressions](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Guide/Regular_expressions)
- [MDN: Unicode property escapes](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Regular_expressions/Unicode_character_class_escape)
- [ECMAScript Unicode Property Escapes Proposal](https://github.com/tc39/proposal-regexp-unicode-property-escapes)
- [Large WASM builds with Rust and regex](https://esimmler.com/large-wasm-builds-with-rust-regex)
- [Leptos: Optimizing WASM Binary Size](https://book.leptos.dev/deployment/binary_size.html)
- [Discussion: Will look-around be supported in Rust regex?](https://github.com/rust-lang/regex/discussions/910)

## License

MIT OR Apache-2.0 (same as the `regex` crate)
