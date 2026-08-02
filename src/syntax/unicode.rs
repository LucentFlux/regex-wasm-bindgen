//! `\p{...}` name canonicalization.
//!
//! `regex` matches property names loosely and JavaScript demands one exact
//! spelling, so this resolves the former into the latter using nothing but a
//! name table (DESIGN.md 5.2). Deciding *which code points* are in a class
//! stays the host engine's job, which is the whole reason the web backend is
//! small.
//!
//! # The packed name table
//!
//! The table is the largest single piece of data the web backend ships, so it
//! is a byte blob (`unicode_names::BLOB`) rather than slices of `(&str, u16)`:
//! on wasm32 a tuple entry costs 12 bytes of pointer and padding before a
//! single character of the name it points at. The blob is cut into *streams*,
//! one per table, each a run of entries in ascending alias order:
//!
//! ```text
//! [header][suffix bytes][payload]
//!   header: 0bPPPPSSSS -- P = bytes shared with the previous alias (0..=15),
//!                         S = length of the suffix that follows, or 15 to
//!                             mean "the next byte is the real length"
//!   payload: one spelling id for the value tables, nothing for the plain
//!            name lists
//! ```
//!
//! Sharing prefixes pays because the aliases are sorted and Unicode names
//! repeat themselves (`changeswhencasefolded`, `changeswhencasemapped`,
//! `changeswhenlowercased`...). A spelling id indexes a length-prefixed arena
//! of the *shortest* spellings the host engine accepts -- `Lu`, not
//! `Uppercase_Letter` -- from a per-table base, which is what keeps it in one
//! byte.
//!
//! Front coding forfeits binary search, so a lookup is a linear scan (it stops
//! early: the aliases are sorted, so stepping past the key ends it). That runs
//! once per `\p{...}` at parse time and never at match time, which is nothing
//! against the `RegExp` construction it feeds.

use alloc::string::String;
use core::cmp::Ordering;
use core::ops::Range;

use crate::syntax::ast::Prop;
use crate::syntax::unicode_names as names;

/// What a resolved `\p{...}` should turn into.
///
/// `Prop` is two `&'static str`s rather than a formatted body: both halves are
/// already in the binary (the key is a constant, the spelling comes out of the
/// name arena), so the emitter can push them straight into its output and no
/// `\p{...}` costs an allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// Pass through to the engine as `\p{key=spelling}`, or as `\p{spelling}`
    /// when `key` is empty (a binary property).
    Prop {
        key: &'static str,
        spelling: &'static str,
    },
    /// `\p{Any}` -- every scalar value.
    Any,
    /// `\p{ASCII}`
    Ascii,
    /// `\p{Assigned}` -- everything except the unassigned category.
    Assigned,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// No such property; upstream would reject the pattern too.
    NotFound,
    /// Upstream supports it, the host engine has no equivalent
    /// (DESIGN.md 5.5). Carries the canonicalized `key=value` (or bare `value`)
    /// the error message quotes.
    Unsupported(String),
}

/// What a `\p{key=value}` key resolves to.
enum PropKey {
    GeneralCategory,
    Script,
    ScriptExtensions,
    /// Parses upstream, but the host engine has no equivalent.
    Rejected(&'static str),
}

/// Port of `regex-syntax`'s `symbolic_name_normalize`: drop a leading `is`,
/// drop spaces/underscores/hyphens, lowercase, drop non-ASCII.
pub fn normalize(name: &str) -> String {
    let bytes = name.as_bytes();
    let starts_with_is = bytes.len() >= 2
        && bytes[0].eq_ignore_ascii_case(&b'i')
        && bytes[1].eq_ignore_ascii_case(&b's');
    let start = if starts_with_is { 2 } else { 0 };
    let mut out = String::with_capacity(name.len());
    for &b in &bytes[start..] {
        match b {
            b' ' | b'_' | b'-' => {}
            b'A'..=b'Z' => out.push((b + (b'a' - b'A')) as char),
            0..=0x7F => out.push(b as char),
            _ => {}
        }
    }
    // `ISO_Comment`'s `isc` alias would otherwise collapse to `c` and shadow
    // the `Other` general category.
    if starts_with_is && out == "c" {
        return String::from("isc");
    }
    out
}

/// Scans a front-coded stream for `key`, returning the offset of its payload.
fn find(stream: Range<usize>, payload: usize, key: &str) -> Option<usize> {
    let key = key.as_bytes();
    // The aliases are reconstructed in place: each entry keeps the first
    // `prefix` bytes of the one before it and overwrites the rest.
    let mut alias = [0u8; names::MAX_ALIAS_LEN];
    let mut at = stream.start;
    while at < stream.end {
        let header = names::BLOB[at];
        at += 1;
        let prefix = (header >> 4) as usize;
        let mut suffix = (header & 0x0f) as usize;
        if suffix == 0x0f {
            suffix = names::BLOB[at] as usize;
            at += 1;
        }
        let len = prefix + suffix;
        alias[prefix..len].copy_from_slice(&names::BLOB[at..at + suffix]);
        at += suffix;
        match alias[..len].cmp(key) {
            Ordering::Equal => return Some(at),
            // Sorted, so everything left is greater than the key too.
            Ordering::Greater => return None,
            Ordering::Less => at += payload,
        }
    }
    None
}

/// The `index`th string of the length-prefixed arena starting at `arena`.
fn arena_str(arena: usize, index: usize) -> &'static str {
    let mut at = arena;
    for _ in 0..index {
        at += 1 + names::BLOB[at] as usize;
    }
    let len = names::BLOB[at] as usize;
    // The blob is generated ASCII, so the error arm is unreachable -- and it
    // costs nothing, where `expect` would compile in a panic.
    core::str::from_utf8(&names::BLOB[at + 1..at + 1 + len]).unwrap_or("")
}

/// Looks `key` up in a value table, yielding the spelling to emit.
fn lookup(stream: Range<usize>, base: usize, key: &str) -> Option<&'static str> {
    find(stream, 1, key).map(|at| arena_str(names::SPELLINGS, base + names::BLOB[at] as usize))
}

fn listed(stream: Range<usize>, key: &str) -> bool {
    find(stream, 0, key).is_some()
}

fn prop_key(key: &str) -> Option<PropKey> {
    let at = find(names::PROP_KEYS, 1, key)?;
    // The generator writes `0x80 | index` for a rejected key and nothing else
    // above 2, so anything in between is a table that no longer matches this
    // decoder -- better an unknown property than a name sliced out of the
    // arena's neighbours.
    match names::BLOB[at] {
        0 => Some(PropKey::GeneralCategory),
        1 => Some(PropKey::Script),
        2 => Some(PropKey::ScriptExtensions),
        kind if kind & 0x80 != 0 => Some(PropKey::Rejected(arena_str(
            names::REJECTED_KEY_NAMES,
            (kind & 0x7f) as usize,
        ))),
        _ => None,
    }
}

fn keyed(key: &'static str, spelling: &'static str) -> Resolved {
    Resolved::Prop { key, spelling }
}

/// `key=value`, for the two rejection messages that quote one. Built without
/// `format!` -- this is on the hot path for nothing, but it is on the *size*
/// path for everything.
fn joined(key: &str, value: &str) -> String {
    let mut out = String::with_capacity(key.len() + 1 + value.len());
    out.push_str(key);
    out.push('=');
    out.push_str(value);
    out
}

pub fn resolve(prop: &Prop) -> Result<Resolved, ResolveError> {
    match prop.key {
        Some(ref key) => resolve_keyed(&normalize(key), &normalize(&prop.value)),
        None => resolve_bare(&normalize(&prop.value)),
    }
}

fn resolve_keyed(key: &str, value: &str) -> Result<Resolved, ResolveError> {
    match prop_key(key).ok_or(ResolveError::NotFound)? {
        PropKey::GeneralCategory => match value {
            "any" => Ok(Resolved::Any),
            "assigned" => Ok(Resolved::Assigned),
            "ascii" => Ok(Resolved::Ascii),
            _ => general_category(value).ok_or_else(|| rejected_or_not_found(value)),
        },
        PropKey::Script => script(names::SCRIPT_KEY, value),
        PropKey::ScriptExtensions => script(names::SCRIPT_EXTENSIONS_KEY, value),
        PropKey::Rejected(name) => Err(ResolveError::Unsupported(joined(name, value))),
    }
}

fn general_category(value: &str) -> Option<Resolved> {
    lookup(names::GENERAL_CATEGORY, names::GENERAL_CATEGORY_BASE, value)
        .map(|s| keyed(names::GENERAL_CATEGORY_KEY, s))
}

fn script(key: &'static str, value: &str) -> Result<Resolved, ResolveError> {
    lookup(names::SCRIPT, names::SCRIPT_BASE, value)
        .map(|s| keyed(key, s))
        .ok_or_else(|| rejected_or_not_found(value))
}

/// A bare `\p{X}`. Upstream tries the binary properties first (modulo three
/// abbreviations that would otherwise be captured by a non-class property),
/// then general categories, then scripts -- and so do we.
fn resolve_bare(value: &str) -> Result<Resolved, ResolveError> {
    // Names upstream resolves as a non-binary property *name* never reach the
    // category/script tables there, so they must not reach ours either.
    if listed(names::SHADOWED_BY_PROPERTY_NAME, value) {
        return Err(ResolveError::NotFound);
    }
    if !matches!(value, "cf" | "sc" | "lc") {
        if let Some(spelling) = lookup(names::BINARY, names::BINARY_BASE, value) {
            return Ok(Resolved::Prop { key: "", spelling });
        }
    }
    match value {
        "any" => return Ok(Resolved::Any),
        "assigned" => return Ok(Resolved::Assigned),
        "ascii" => return Ok(Resolved::Ascii),
        _ => {}
    }
    if let Some(resolved) = general_category(value) {
        return Ok(resolved);
    }
    script(names::SCRIPT_KEY, value)
}

fn rejected_or_not_found(value: &str) -> ResolveError {
    if listed(names::REJECTED_VALUES, value) {
        ResolveError::Unsupported(String::from(value))
    } else {
        ResolveError::NotFound
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prop(key: Option<&str>, value: &str) -> Prop {
        Prop {
            key: key.map(String::from),
            value: String::from(value),
            negated: false,
            span: Default::default(),
        }
    }

    /// The `\p{...}` body the emitter would write, rejoined for readability.
    fn body(key: Option<&str>, value: &str) -> String {
        match resolve(&prop(key, value)) {
            Ok(Resolved::Prop { key: "", spelling }) => String::from(spelling),
            Ok(Resolved::Prop { key, spelling }) => joined(key, spelling),
            other => panic!("{:?}", other),
        }
    }

    /// The first, last, and a middle entry of each stream, so that a decoder
    /// that lost its place would have to lose it identically everywhere.
    #[test]
    fn decodes_every_stream() {
        assert_eq!(body(Some("gc"), "c"), "gc=C");
        assert_eq!(body(Some("General Category"), "Uppercase_Letter"), "gc=Lu");
        assert_eq!(body(Some("gc"), "zs"), "gc=Zs");
        assert_eq!(body(Some("sc"), "adlam"), "sc=Adlm");
        assert_eq!(body(Some("scx"), "Han"), "scx=Han");
        assert_eq!(body(Some("script"), "zanabazarsquare"), "sc=Zanb");
        assert_eq!(body(None, "ahex"), "AHex");
        assert_eq!(body(None, "ASCII_Hex_Digit"), "AHex");
        assert_eq!(body(None, "xidstart"), "XIDS");
        // Bare names still fall through binary -> category -> script.
        assert_eq!(body(None, "lu"), "gc=Lu");
        assert_eq!(body(None, "greek"), "sc=Grek");
    }

    #[test]
    fn separates_absent_from_unsupported() {
        assert_eq!(
            resolve(&prop(None, "definitely not a property")),
            Err(ResolveError::NotFound)
        );
        // Upstream knows `Other_Alphabetic`; JavaScript does not.
        let err = resolve(&prop(None, "oalpha")).unwrap_err();
        assert!(matches!(err, ResolveError::Unsupported(_)), "{:?}", err);
        let err = resolve(&prop(Some("age"), "3.2")).unwrap_err();
        match err {
            ResolveError::Unsupported(body) => assert_eq!(body, "Age=3.2"),
            other => panic!("{:?}", other),
        }
    }

    #[test]
    fn resolves_the_structural_specials() {
        assert_eq!(resolve(&prop(None, "any")), Ok(Resolved::Any));
        assert_eq!(resolve(&prop(Some("gc"), "ascii")), Ok(Resolved::Ascii));
        assert_eq!(resolve(&prop(None, "Assigned")), Ok(Resolved::Assigned));
    }
}
