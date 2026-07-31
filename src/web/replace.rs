//! The `Replacer` trait and its blanket impls.
//!
//! Replacement is done entirely Rust-side: upstream's `$1`/`$name`/`${name}`
//! syntax is not JavaScript's `$<name>`, so `String.replace` is never used
//! (DESIGN.md 6.3). The interpolation itself lives in `web/expand.rs`, which is
//! target-independent.

use alloc::borrow::Cow;
use alloc::string::String;

use crate::expand::no_expansion;
use crate::web::regex::Captures;

/// Something that can produce the replacement text for a match.
pub trait Replacer {
    /// Appends the replacement for `caps` to `dst`.
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String);

    /// If the replacement is a fixed string with no capture references, returns
    /// it -- which lets `replace_all` skip collecting capture groups entirely.
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        None
    }

    /// Borrows this replacer, so it can be reused across calls.
    fn by_ref(&mut self) -> ReplacerRef<'_, Self>
    where
        Self: Sized,
    {
        ReplacerRef(self)
    }
}

impl Replacer for &str {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        caps.expand(self, dst);
    }

    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        if no_expansion(self) {
            Some(Cow::Borrowed(self))
        } else {
            None
        }
    }
}

impl Replacer for &String {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        self.as_str().replace_append(caps, dst)
    }

    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        if no_expansion(self) {
            Some(Cow::Borrowed(self.as_str()))
        } else {
            None
        }
    }
}

impl Replacer for String {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        self.as_str().replace_append(caps, dst)
    }

    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        if no_expansion(self) {
            Some(Cow::Borrowed(self.as_str()))
        } else {
            None
        }
    }
}

impl Replacer for Cow<'_, str> {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        (&**self).replace_append(caps, dst)
    }

    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        if no_expansion(self) {
            Some(Cow::Borrowed(&**self))
        } else {
            None
        }
    }
}

impl Replacer for &Cow<'_, str> {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        (&***self).replace_append(caps, dst)
    }

    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        if no_expansion(self) {
            Some(Cow::Borrowed(&***self))
        } else {
            None
        }
    }
}

impl<F, T> Replacer for F
where
    F: FnMut(&Captures<'_>) -> T,
    T: AsRef<str>,
{
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        dst.push_str((*self)(caps).as_ref());
    }
}

/// A borrowed `Replacer`, produced by [`Replacer::by_ref`].
#[derive(Debug)]
pub struct ReplacerRef<'a, R: ?Sized>(&'a mut R);

impl<R: Replacer + ?Sized> Replacer for ReplacerRef<'_, R> {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        self.0.replace_append(caps, dst)
    }

    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        self.0.no_expansion()
    }
}

/// Wraps a replacement string so that `$` is never interpreted.
#[derive(Clone, Debug)]
pub struct NoExpand<'s>(pub &'s str);

impl Replacer for NoExpand<'_> {
    fn replace_append(&mut self, _: &Captures<'_>, dst: &mut String) {
        dst.push_str(self.0);
    }

    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(self.0))
    }
}
