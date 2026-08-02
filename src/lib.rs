/*!
A drop-in replacement for the [`regex`](https://docs.rs/regex) crate.

On every target except `wasm32-unknown-unknown` this crate *is* `regex`: it
re-exports it wholesale, so native behaviour is upstream's by construction
rather than by imitation.

On `wasm32-unknown-unknown` (with the default `js` feature) it instead
hand-translates patterns into equivalent JavaScript `RegExp` programs and runs
them in the host engine through `wasm-bindgen`. The point is binary size: the
automata engines and Unicode tables that make `regex` fast contribute hundreds
of KiB to a `.wasm`, and the browser already ships a regex engine.

```toml
[dependencies]
regex = { package = "regex-wasm-bindgen", version = "1.11" }
```

# What differs on the web

Match *results* never differ silently. Patterns the web backend cannot translate
faithfully fail at `Regex::new` with an error beginning
`unsupported on web backend:` -- see `SUPPORT.md` for the complete list, which is
five rows long. The behavioural caveats that do exist (no linear-time guarantee,
an inert `size_limit`, `shortest_match` end offsets, and Unicode-version skew
against the host engine) are documented in the README.

`regex::bytes` is native-only in this release.
*/

extern crate alloc;

// `wasm32-unknown-unknown` is also used by non-JS embedders, so the web backend
// is opt-out rather than implied by the target -- the `getrandom` model. There
// is deliberately no native fallback here: Cargo cannot pull in `regex` based on
// a feature being *off*, and shipping it unconditionally would put its compile
// cost and code size on every web user (DESIGN.md 2.2).
#[cfg(all(target_arch = "wasm32", target_os = "unknown", not(feature = "js")))]
compile_error!(
    "regex-wasm-bindgen targets wasm32-unknown-unknown but the `js` feature is disabled.\n\
     \n\
     The `js` feature enables the JavaScript-backed regex engine, which is the only \
     backend available on this target. Enable it with:\n\
     \n\
         regex = { package = \"regex-wasm-bindgen\", version = \"1.11\", features = [\"js\"] }\n\
     \n\
     If you are targeting a non-browser wasm embedder, prefer wasm32-wasip1 or \
     wasm32-wasip2, where this crate uses the real `regex` crate."
);

mod escape;
mod syntax;

// Two pieces of the web runtime carry no JS dependencies: offset mapping and
// replacement interpolation. They live under `web/` because that is where they
// are used, but they are compiled on every target so the host-side test layers
// exercise the real implementations rather than a copy of them.
#[path = "web/expand.rs"]
mod expand;
#[path = "web/offsets.rs"]
mod offsets;

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
pub use regex::*;

#[cfg(all(target_arch = "wasm32", target_os = "unknown", feature = "js"))]
mod web;

#[cfg(all(target_arch = "wasm32", target_os = "unknown", feature = "js"))]
pub use crate::web::*;

/// Transpiler internals, exposed for this crate's own test harnesses.
///
/// Compiled on all targets; carries no stability promise whatsoever.
#[doc(hidden)]
pub mod __internal {
    pub use crate::escape::{escape as escape_hand_rolled, is_meta_character};
    pub use crate::expand::{interpolate, no_expansion};
    pub use crate::offsets::{utf16_char_len_at, OffsetMap};
    pub use crate::syntax::{
        transpile, CaseMode, Error, ErrorCode, ErrorKind, Flags, GroupMap, JsProgram, Options,
        UCD_VERSION, UNSUPPORTED_PREFIX,
    };
}
