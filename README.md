# regex-wasm-bindgen

Drop-in replacement for [`regex`](https://docs.rs/regex) (`1.13.x`, MSRV 1.77) for smaller web `.wasm` binaries. Re-exports `regex` on native and WASI targets; on `wasm32-unknown-unknown` (default `js` feature; disabling it is a `compile_error!`), translates patterns to JavaScript `RegExp` (`v`/`d` flags -- Node 20+, Safari 17+, evergreen Chrome/Firefox).

```toml
[dependencies]
regex = { package = "regex-wasm-bindgen", version = "1.13" }
```

## Binary size

[`ci/size-report.sh`](ci/size-report.sh): **88% smaller** raw, **80% smaller** over the wire.

| Build | `.wasm` | brotli -q 11 | added by the regex engine |
|---|---:|---:|---:|
| baseline (no regex engine) | 17 KB | 6.6 KB | -- |
| upstream `regex` | 790 KB | 197 KB | 755 KiB |
| this crate (web backend) | 92 KB | 38 KB | 74 KiB |

## Speed

[`ci/bench-report.sh`](ci/bench-report.sh): **~5x slower** due to wasm/JS boundary copies and UTF-8/UTF-16 offset mapping.

| Engine | per `probe` call | calls/s |
|---|---:|---:|
| upstream `regex` | 4.2 ms | ~240 |
| this crate (web backend) | 21.8 ms | ~46 |

## Caveats

On the web backend, JS engines backtrack (no linear-time guarantee; repetitions whose body can match empty, like `(a*)*`, are rewritten into shapes especially prone to catastrophic backtracking), `RegexSet` probes patterns sequentially, `size_limit` is inert (though the empty-body repetition rewrite has its own fixed expansion budget), `shortest_match` returns the full leftmost-first end offset, Unicode properties and case folding follow the host engine's Unicode version, and `regex::bytes` (`bytes::regex!` included) is native-only. Unsupported patterns fail at `Regex::new` (`unsupported on web backend:`) -- see [`SUPPORT.md`](SUPPORT.md) for the construct and rejection matrix.

## License

MIT OR Apache-2.0
