//! `\p{...}` name canonicalization.
//!
//! `regex` matches property names loosely and JavaScript demands one exact
//! spelling, so this resolves the former into the latter using nothing but a
//! name table (DESIGN.md 5.2). Deciding *which code points* are in a class
//! stays the host engine's job, which is the whole reason the web backend is
//! small.

use alloc::string::String;

use crate::syntax::ast::Prop;
use crate::syntax::unicode_names as names;
use crate::syntax::unicode_names::PropKey;

/// What a resolved `\p{...}` should turn into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// Pass through to the engine as `\p{body}` (or `\P{body}`).
    Prop(String),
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
    /// (DESIGN.md 5.5). Carries a human-readable description.
    Unsupported(String),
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

fn lookup(table: &[(&str, u16)], key: &str) -> Option<&'static str> {
    table
        .binary_search_by(|probe| probe.0.cmp(key))
        .ok()
        .map(|i| names::SPELLINGS[table[i].1 as usize])
}

pub fn resolve(prop: &Prop) -> Result<Resolved, ResolveError> {
    match prop.key {
        Some(ref key) => resolve_keyed(&normalize(key), &normalize(&prop.value)),
        None => resolve_bare(&normalize(&prop.value)),
    }
}

fn resolve_keyed(key: &str, value: &str) -> Result<Resolved, ResolveError> {
    let key = names::PROP_KEYS
        .binary_search_by(|probe| probe.0.cmp(key))
        .ok()
        .map(|i| names::PROP_KEYS[i].1)
        .ok_or(ResolveError::NotFound)?;
    match key {
        PropKey::GeneralCategory => match value {
            "any" => Ok(Resolved::Any),
            "assigned" => Ok(Resolved::Assigned),
            "ascii" => Ok(Resolved::Ascii),
            _ => lookup(names::GENERAL_CATEGORY, value)
                .map(|s| Resolved::Prop(alloc::format!("General_Category={}", s)))
                .ok_or_else(|| rejected_or_not_found(value)),
        },
        PropKey::Script => lookup(names::SCRIPT, value)
            .map(|s| Resolved::Prop(alloc::format!("Script={}", s)))
            .ok_or_else(|| rejected_or_not_found(value)),
        PropKey::ScriptExtensions => lookup(names::SCRIPT, value)
            .map(|s| Resolved::Prop(alloc::format!("Script_Extensions={}", s)))
            .ok_or_else(|| rejected_or_not_found(value)),
        PropKey::Rejected(name) => Err(ResolveError::Unsupported(alloc::format!(
            "Unicode property '{}={}' has no JavaScript equivalent",
            name,
            value
        ))),
    }
}

/// A bare `\p{X}`. Upstream tries the binary properties first (modulo three
/// abbreviations that would otherwise be captured by a non-class property),
/// then general categories, then scripts -- and so do we.
fn resolve_bare(value: &str) -> Result<Resolved, ResolveError> {
    // Names upstream resolves as a non-binary property *name* never reach the
    // category/script tables there, so they must not reach ours either.
    if names::SHADOWED_BY_PROPERTY_NAME
        .binary_search(&value)
        .is_ok()
    {
        return Err(ResolveError::NotFound);
    }
    if !matches!(value, "cf" | "sc" | "lc") {
        if let Some(spelling) = lookup(names::BINARY, value) {
            return Ok(Resolved::Prop(String::from(spelling)));
        }
    }
    match value {
        "any" => return Ok(Resolved::Any),
        "assigned" => return Ok(Resolved::Assigned),
        "ascii" => return Ok(Resolved::Ascii),
        _ => {}
    }
    if let Some(spelling) = lookup(names::GENERAL_CATEGORY, value) {
        return Ok(Resolved::Prop(alloc::format!(
            "General_Category={}",
            spelling
        )));
    }
    if let Some(spelling) = lookup(names::SCRIPT, value) {
        return Ok(Resolved::Prop(alloc::format!("Script={}", spelling)));
    }
    Err(rejected_or_not_found(value))
}

fn rejected_or_not_found(value: &str) -> ResolveError {
    if names::REJECTED_VALUES.binary_search(&value).is_ok() {
        ResolveError::Unsupported(alloc::format!(
            "Unicode property '{}' has no JavaScript equivalent",
            value
        ))
    } else {
        ResolveError::NotFound
    }
}
