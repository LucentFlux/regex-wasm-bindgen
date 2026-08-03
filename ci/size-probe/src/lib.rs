//! A realistic-ish regex workload, so the size comparison measures what a user
//! would actually pull in rather than an empty crate.

#![cfg_attr(feature = "baseline", allow(unused))]

#[cfg(feature = "upstream")]
use regex::Regex;
#[cfg(feature = "web")]
use regex_wasm_bindgen::Regex;

use std::sync::OnceLock;

// The baseline build keeps the same shape and the same string handling, minus
// any regex engine, so the difference is attributable to the engine alone.
#[cfg(feature = "baseline")]
mod baseline_stub {
    pub struct Regex(&'static str);
    impl Regex {
        pub fn new(p: &'static str) -> Result<Regex, ()> {
            Ok(Regex(p))
        }
        pub fn is_match(&self, h: &str) -> bool {
            h.contains(self.0)
        }
        pub fn captures<'h>(&self, _h: &'h str) -> Option<Caps<'h>> {
            None
        }
        pub fn find_iter<'h>(&self, h: &'h str) -> std::str::Split<'h, char> {
            h.split(' ')
        }
        pub fn replace_all<'h>(&self, h: &'h str, _r: &str) -> &'h str {
            h
        }
        pub fn split<'h>(&self, h: &'h str) -> std::str::Split<'h, char> {
            h.split(' ')
        }
    }
    pub struct Caps<'h>(&'h str);
    impl<'h> Caps<'h> {
        pub fn name(&self, _n: &str) -> Option<&'h str> {
            None
        }
    }
}
#[cfg(feature = "baseline")]
use baseline_stub::Regex;

fn ident() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\p{Alphabetic}_][\w-]*$").unwrap())
}

fn timestamp() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?<y>\d{4})-(?<m>\d{2})-(?<d>\d{2})[T ](\d{2}):(\d{2}):(\d{2})").unwrap()
    })
}

fn words() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b\w+\b").unwrap())
}

/// Leaks a buffer for `ci/bench-report.sh` to write its haystack into. Bench
/// builds only: the size builds must stay exactly the shipped shape.
#[cfg(feature = "bench")]
#[no_mangle]
pub extern "C" fn bench_alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::<u8>::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// # Safety
/// `ptr`/`len` must describe a valid UTF-8 buffer.
#[no_mangle]
pub unsafe extern "C" fn probe(ptr: *const u8, len: usize) -> u32 {
    let text = match std::str::from_utf8(std::slice::from_raw_parts(ptr, len)) {
        Ok(t) => t,
        Err(_) => return 0,
    };
    let mut score = 0u32;
    if ident().is_match(text) {
        score += 1;
    }
    if let Some(caps) = timestamp().captures(text) {
        score += caps.name("y").map(|m| m.len() as u32).unwrap_or(0);
    }
    score += words().find_iter(text).count() as u32;
    score += timestamp().replace_all(text, "$y/$m/$d").len() as u32;
    score += words().split(text).count() as u32;
    score
}
