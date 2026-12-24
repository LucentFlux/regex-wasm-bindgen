extern crate alloc;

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
