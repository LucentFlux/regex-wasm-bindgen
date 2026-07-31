# regex-wasm-bindgen

A drop-in replacement for the [`regex`](https://docs.rs/regex) crate: on native targets
it re-exports `regex` verbatim; on `wasm32-unknown-unknown` web builds it hand-translates
patterns to JavaScript `RegExp` and executes them in the host engine via `wasm-bindgen`,
cutting hundreds of KiB from `.wasm` binaries.

```toml
[dependencies]
regex = { package = "regex-wasm-bindgen", version = "1.11" }
```

**Status: design phase.** See [DESIGN.md](DESIGN.md) for the full design, including the
pattern-translation matrix, semantic-parity argument, runtime architecture, and the
Node-based differential testing story.
