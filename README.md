# regex-wasm-bindgen

A Rust crate that provides the same API as the [`regex`](https://crates.io/crates/regex) crate,
but uses the browser's native `RegExp` implementation via `wasm-bindgen`.

## Motivation

When compiling Rust to WebAssembly, the `regex` crate can significantly increase binary size
due to its pure-Rust implementation. This crate provides a drop-in replacement that delegates
to the browser's built-in regex engine, resulting in smaller WASM bundles while maintaining
API compatibility.

## Implementation Plan

### Phase 1: Core Types (Current)
- [x] `Regex` - compiled regular expression using JS `RegExp`
- [x] `Match` - a single match in a haystack
- [x] `Captures` - capture groups from a match
- [x] `RegexBuilder` - builder for configuring regex compilation
- [x] `Error` - regex compilation errors

### Phase 2: Iterators
- [x] `Matches` - iterator over all non-overlapping matches
- [x] `CaptureMatches` - iterator over all capture groups
- [x] `Split` - iterator over substrings split by matches
- [x] `SplitN` - bounded split iterator

### Phase 3: Advanced Features
- [ ] `RegexSet` - match multiple patterns simultaneously
- [ ] `RegexSetBuilder` - builder for RegexSet
- [ ] Named capture groups
- [ ] Replacer trait and implementations

### Phase 4: Full API Parity
- [ ] `bytes` module for `&[u8]` matching
- [ ] All iterator types from the `regex` crate
- [ ] Full `Replacer` implementation

## Usage

```rust
use regex_wasm_bindgen::Regex;

let re = Regex::new(r"\d+").unwrap();
assert!(re.is_match("abc 123 def"));

let mat = re.find("abc 123 def").unwrap();
assert_eq!(mat.as_str(), "123");
```

## Testing

This crate uses test-driven development with tests imported from the `regex` crate's test suite.
The CI tracks the proportion of passing tests to measure implementation progress.

```bash
# Run tests in a headless browser
wasm-pack test --headless --chrome
```

## Differences from `regex`

1. **Syntax**: JavaScript regex syntax differs slightly from Rust's regex syntax.
   Some patterns may need adjustment.
2. **Unicode**: Browser support for Unicode varies. The `\p{}` syntax may not work
   in all browsers.
3. **Performance**: Performance characteristics differ from the `regex` crate.
4. **No `bytes` module**: Currently, only string matching is supported.

## License

Licensed under either of Apache License, Version 2.0 or MIT license at your option.
