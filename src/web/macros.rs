//! `regex!`, re-declared.
//!
//! Compiled for the web backend only: everywhere else `pub use regex::*`
//! re-exports upstream's own macro, which this would clash with.

/// Builds a `&'static Regex` from a string literal, compiling it once, on first
/// use.
///
/// The pattern is *not* checked at compile time: an invalid one panics when the
/// `regex!` expression is first evaluated.
///
/// ```ignore
/// use regex::{regex, Regex};
///
/// let re: &'static Regex = regex!(r"(\d{3})-(\d{4})");
/// assert_eq!(&re.captures("867-5309").unwrap()[1], "867");
/// ```
#[macro_export]
macro_rules! regex {
    ($re:literal) => {{
        static REGEX: $crate::__private::Lazy<$crate::Regex> = $crate::__private::Lazy::new(|| {
            $crate::Regex::new($re).expect("invalid regex pattern")
        });

        // Not `&REGEX` directly: that would make `Lazy` part of the macro's
        // public type.
        let re: &$crate::Regex = &REGEX;
        re
    }};
}

/// What the expansion of `regex!` names. Not public API.
#[doc(hidden)]
pub mod __private {
    use std::sync::OnceLock;

    /// `std::sync::LazyLock`, which is newer than this crate's MSRV.
    #[derive(Debug)]
    pub struct Lazy<T, F = fn() -> T> {
        cell: OnceLock<T>,
        init: F,
    }

    impl<T, F> Lazy<T, F> {
        pub const fn new(init: F) -> Lazy<T, F> {
            Lazy {
                cell: OnceLock::new(),
                init,
            }
        }
    }

    impl<T, F: Fn() -> T> core::ops::Deref for Lazy<T, F> {
        type Target = T;

        fn deref(&self) -> &T {
            self.cell.get_or_init(&self.init)
        }
    }
}
