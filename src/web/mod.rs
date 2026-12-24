//! The web backend: the public `regex` API, implemented over the host engine.
//!
//! Only this module touches `wasm-bindgen`/`js-sys`. Everything it needs that is
//! pure Rust -- the transpiler, offset mapping, replacement interpolation --
//! lives outside it so the host test layers can exercise the real code
//! (DESIGN.md 4).

#[macro_use]
mod macros;

mod bindings;
mod error;
mod regex;
mod replace;
mod runtime;
mod set;

pub use crate::escape::escape;
pub use crate::web::error::Error;
pub use crate::web::macros::__private;
#[doc(hidden)]
pub use crate::web::regex::Locations;
pub use crate::web::regex::{
    CaptureLocations, CaptureMatches, CaptureNames, Captures, Match, Matches, Regex, RegexBuilder,
    Split, SplitN, SubCaptureMatches,
};
pub use crate::web::replace::{NoExpand, Replacer, ReplacerRef};
pub use crate::web::set::{
    RegexSet, RegexSetBuilder, SetMatches, SetMatchesIntoIter, SetMatchesIter,
};
