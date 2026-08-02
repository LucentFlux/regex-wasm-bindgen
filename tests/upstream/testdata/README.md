# Vendored upstream testdata

A verbatim copy of `testdata/` from the [`regex` 1.11.3
release](https://crates.io/crates/regex/1.11.3) -- exactly the files upstream's
`tests/lib.rs` loads, no local edits. `tests/upstream.rs` runs them against
both backends; web-backend divergences are recorded in its `SKIP_WEB` list,
never by editing these files.

To update: copy the `testdata/` directory from the new upstream release over
this one, sync the `load!` list in `tests/upstream.rs` with upstream's
`tests/lib.rs`, and re-run both legs.

These files are upstream `regex`'s, under the same MIT OR Apache-2.0 terms as
the rest of this crate.
