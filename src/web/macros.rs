#[macro_export]
macro_rules! regex {
    ($re:literal) => {{
        static REGEX: $crate::__private::Lazy<$crate::Regex> = $crate::__private::Lazy::new(|| {
            $crate::Regex::new($re).expect("invalid regex pattern")
        });

        // Not `&REGEX` directly: that would make `Lazy` part of the macro's public type.
        let re: &$crate::Regex = &REGEX;
        re
    }};
}

#[doc(hidden)]
pub mod __private {
    use std::sync::OnceLock;

    // `std::sync::LazyLock` is newer than this crate's MSRV.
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
