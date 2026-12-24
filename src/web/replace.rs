use alloc::borrow::Cow;
use alloc::string::String;

use crate::expand::no_expansion;
use crate::web::regex::Captures;

pub trait Replacer {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String);

    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        None
    }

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
