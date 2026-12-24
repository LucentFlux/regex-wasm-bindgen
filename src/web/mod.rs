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
