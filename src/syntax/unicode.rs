use alloc::string::String;
use core::cmp::Ordering;
use core::ops::Range;

use crate::syntax::unicode_names as names;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolved {
    Prop {
        key: &'static str,
        spelling: &'static str,
    },
    Any,
    Ascii,
    Assigned,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveError {
    NotFound,
    Unsupported(String),
}

enum PropKey {
    GeneralCategory,
    Script,
    ScriptExtensions,
    Rejected(&'static str),
}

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
    // `ISO_Comment`'s `isc` would otherwise collapse to `c` and shadow General Category `c`.
    if starts_with_is && out == "c" {
        return String::from("isc");
    }
    out
}

fn find(stream: Range<usize>, payload: usize, key: &str) -> Option<usize> {
    let key = key.as_bytes();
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
            Ordering::Greater => return None,
            Ordering::Less => at += payload,
        }
    }
    None
}

fn arena_str(arena: usize, index: usize) -> &'static str {
    let mut at = arena;
    for _ in 0..index {
        at += 1 + names::BLOB[at] as usize;
    }
    let len = names::BLOB[at] as usize;
    core::str::from_utf8(&names::BLOB[at + 1..at + 1 + len]).unwrap_or("")
}

fn lookup(stream: Range<usize>, base: usize, key: &str) -> Option<&'static str> {
    find(stream, 1, key).map(|at| arena_str(names::SPELLINGS, base + names::BLOB[at] as usize))
}

fn listed(stream: Range<usize>, key: &str) -> bool {
    find(stream, 0, key).is_some()
}

fn prop_key(key: &str) -> Option<PropKey> {
    let at = find(names::PROP_KEYS, 1, key)?;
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

fn joined(key: &str, value: &str) -> String {
    let mut out = String::with_capacity(key.len() + 1 + value.len());
    out.push_str(key);
    out.push('=');
    out.push_str(value);
    out
}

pub fn resolve(key: Option<&str>, value: &str) -> Result<Resolved, ResolveError> {
    match key {
        Some(key) => resolve_keyed(&normalize(key), &normalize(value)),
        None => resolve_bare(&normalize(value)),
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

fn resolve_bare(value: &str) -> Result<Resolved, ResolveError> {
    // Bare `\p{X}` checks shadowed property names before category/script,
    // and `cf`/`sc`/`lc` skip binary properties to match upstream.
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

    fn body(key: Option<&str>, value: &str) -> String {
        match resolve(key, value) {
            Ok(Resolved::Prop { key: "", spelling }) => String::from(spelling),
            Ok(Resolved::Prop { key, spelling }) => joined(key, spelling),
            other => panic!("{:?}", other),
        }
    }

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
        assert_eq!(body(None, "lu"), "gc=Lu");
        assert_eq!(body(None, "greek"), "sc=Grek");
    }

    #[test]
    fn separates_absent_from_unsupported() {
        assert_eq!(
            resolve(None, "definitely not a property"),
            Err(ResolveError::NotFound)
        );
        let err = resolve(None, "oalpha").unwrap_err();
        assert!(matches!(err, ResolveError::Unsupported(_)), "{:?}", err);
        let err = resolve(Some("age"), "3.2").unwrap_err();
        match err {
            ResolveError::Unsupported(body) => assert_eq!(body, "Age=3.2"),
            other => panic!("{:?}", other),
        }
    }

    #[test]
    fn resolves_the_structural_specials() {
        assert_eq!(resolve(None, "any"), Ok(Resolved::Any));
        assert_eq!(resolve(Some("gc"), "ascii"), Ok(Resolved::Ascii));
        assert_eq!(resolve(None, "Assigned"), Ok(Resolved::Assigned));
    }
}
