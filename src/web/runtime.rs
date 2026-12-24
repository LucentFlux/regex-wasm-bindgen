//! The compiled-handle registry and the execution loop.
//!
//! `regex::Regex: Send + Sync` is load-bearing -- `static`/`OnceLock`/
//! `lazy_static` usage is everywhere -- and a cached `JsValue` is neither. So a
//! `Regex` stores only `Send + Sync` data plus an id, and the actual `RegExp`
//! object lives in a thread-local registry that compiles it on first use per
//! thread (DESIGN.md 7.1).

use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::sync::atomic::{AtomicU64, Ordering};

use js_sys::JsString;

use crate::offsets::{utf16_char_len_at, OffsetMap};
use crate::syntax::GroupMap;
use crate::web::bindings::{self, CheckedRegExp};
use crate::web::error::Error;

/// Everything a `Regex` needs that is `Send + Sync`. Clones share one `Arc`, so
/// they also share the compiled handle.
#[derive(Debug)]
pub struct Shared {
    pub pattern: Box<str>,
    pub source: Box<str>,
    pub flags: Box<str>,
    pub groups: GroupMap,
    pub static_explicit_captures_len: Option<usize>,
    pub id: u64,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

struct Entry {
    /// Liveness has to be observable from any thread: `Drop` may well run on a
    /// thread that never compiled this pattern, so a tombstone written by the
    /// dropping thread would leak. A `Weak` needs no cross-thread signalling at
    /// all -- each registry sweeps its own map and evicts what has died.
    owner: Weak<Shared>,
    re: CheckedRegExp,
}

thread_local! {
    /// A flat list, most-recently-used first. This lookup runs on every search
    /// step of every iterator, and an iterator hits the same entry every time,
    /// so move-to-front makes the hot path a single comparison. A `BTreeMap`
    /// would give O(log n) for a map that holds a handful of entries, at a
    /// measured ~7 KiB of code -- a bad trade in a crate whose reason to exist
    /// is binary size.
    static REGISTRY: RefCell<Vec<(u64, Entry)>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` with this thread's compiled `RegExp`, compiling it if needed.
pub fn with_regexp<T>(
    shared: &Arc<Shared>,
    f: impl FnOnce(&CheckedRegExp) -> T,
) -> Result<T, Error> {
    REGISTRY.with(|reg| {
        let mut reg = reg.borrow_mut();
        if let Some(i) = reg.iter().position(|(id, _)| *id == shared.id) {
            if i > 0 {
                reg.swap(0, i);
            }
            return Ok(f(&reg[0].1.re));
        }
        let re = compile(&shared.source, &shared.flags, &shared.pattern)?;
        // Opportunistic sweep: entries whose owner has been dropped can go.
        // Note this only fires when a *new* pattern is compiled on this thread,
        // so a program that compiles everything up front and later drops it
        // never reclaims -- bounded by the number of patterns it ever built.
        reg.retain(|(_, e)| e.owner.strong_count() > 0);
        reg.insert(
            0,
            (
                shared.id,
                Entry {
                    owner: Arc::downgrade(shared),
                    re,
                },
            ),
        );
        Ok(f(&reg[0].1.re))
    })
}

pub fn compile(source: &str, flags: &str, pattern: &str) -> Result<CheckedRegExp, Error> {
    CheckedRegExp::new(source, flags).map_err(|err| {
        // Assembled by hand: this is on the `Regex::new` path, so a `format!`
        // here would pull `core::fmt` into every web binary (DESIGN.md 10, and
        // `syntax::fmt`).
        let mut msg = String::from("the JavaScript engine rejected the program compiled from `");
        msg.push_str(pattern);
        msg.push_str("`.\n\nemitted source: /");
        msg.push_str(source);
        msg.push('/');
        msg.push_str(flags);
        msg.push_str("\nengine error:   ");
        msg.push_str(&bindings::describe_exception(&err));
        msg.push_str(
            "\n\nThis backend requires an engine with RegExp `v` (unicodeSets) and \
             `d` (hasIndices) support: Node 20+, Safari 17+, or evergreen \
             Chrome/Firefox. If your engine meets that baseline, this is a bug \
             in regex-wasm-bindgen -- please report it with the emitted source \
             above.",
        );
        Error::Syntax(msg)
    })
}

/// A match, as UTF-8 byte spans per capture group. Slot 0 is the whole match.
pub type Spans = Vec<Option<(usize, usize)>>;

/// Drives one search, in the UTF-16 world the engine works in.
///
/// `regex` scans character boundaries; JS scans code units, so a match that
/// starts inside a surrogate pair is one upstream could never report. Skipping
/// it and resuming at the next boundary reproduces upstream's scan order
/// exactly, because JS scans upward: every boundary before the rejected index
/// has already been tried.
fn exec_at(
    re: &CheckedRegExp,
    text: &JsString,
    map: &mut OffsetMap<'_>,
    len_utf16: usize,
    ngroups: usize,
    start_utf16: usize,
) -> Option<(usize, usize, Spans)> {
    let mut at = start_utf16;
    loop {
        if at > len_utf16 {
            return None;
        }
        re.set_last_index(at as u32);
        let result = re.exec_str(text)?;
        let indices = bindings::indices(&result)?;
        let (s, e) = bindings::index_pair(&indices, 0)?;
        let (_, on_boundary) = map.to_utf8_checked(s);
        if !on_boundary {
            at = s + 1;
            continue;
        }
        // Every offset this match mentions lies at or after the match start,
        // and the shared cursor is already there -- so gathering the offsets,
        // sorting them, and walking them in order resolves all of them in a
        // single forward pass (DESIGN.md 6.2). Resolving group spans in
        // *group* order instead would rewind the cursor whenever a later group
        // starts earlier than an earlier one, making capture resolution
        // O(groups x haystack) per match.
        let mut raw: Vec<Option<(usize, usize)>> = Vec::with_capacity(ngroups);
        let mut points: Vec<usize> = Vec::with_capacity(ngroups * 2);
        for g in 0..ngroups {
            let pair = bindings::index_pair(&indices, g as u32);
            if let Some((gs, ge)) = pair {
                points.push(gs);
                points.push(ge);
            }
            raw.push(pair);
        }
        // Insertion sort, and a linear lookup below: `points` holds at most
        // two entries per capture group, so both beat pulling the standard
        // sort and binary search into the binary.
        for i in 1..points.len() {
            let mut j = i;
            while j > 0 && points[j - 1] > points[j] {
                points.swap(j - 1, j);
                j -= 1;
            }
        }
        let mut resolved: Vec<usize> = Vec::with_capacity(points.len());
        for &p in &points {
            resolved.push(map.to_utf8(p));
        }
        let utf8_of = |p: usize| -> usize {
            let i = points
                .iter()
                .position(|&q| q == p)
                .expect("every offset was gathered above");
            resolved[i]
        };
        let spans: Spans = raw
            .into_iter()
            .map(|pair| pair.map(|(gs, ge)| (utf8_of(gs), utf8_of(ge))))
            .collect();
        return Some((s, e, spans));
    }
}

/// Iteration state shared by `find_iter`, `captures_iter`, `split` and
/// `replace*`.
///
/// Mirrors upstream's rule exactly: search from the end of the previous match,
/// and when an empty match lands where the previous one ended, step one
/// character forward and search again (DESIGN.md 6.3).
#[derive(Debug)]
pub struct Searcher<'h> {
    text: JsString,
    map: OffsetMap<'h>,
    len_utf16: usize,
    ngroups: usize,
    start: usize,
    last_end: Option<usize>,
    done: bool,
}

impl<'h> Searcher<'h> {
    pub fn new(haystack: &'h str, ngroups: usize) -> Searcher<'h> {
        let text = JsString::from(haystack);
        let len_utf16 = text.length() as usize;
        Searcher {
            text,
            map: OffsetMap::new(haystack),
            len_utf16,
            ngroups,
            start: 0,
            last_end: None,
            done: false,
        }
    }

    pub fn haystack(&self) -> &'h str {
        self.map.haystack()
    }

    pub fn next(&mut self, re: &CheckedRegExp) -> Option<Spans> {
        if self.done {
            return None;
        }
        let (mut s, mut e, mut spans) = self.step(re, self.start)?;
        if s == e && self.last_end == Some(e) {
            let step = utf16_char_len_at(self.map.haystack(), s);
            let (s2, e2, spans2) = self.step(re, s + step)?;
            s = s2;
            e = e2;
            spans = spans2;
        }
        self.start = e;
        self.last_end = Some(e);
        let _ = s;
        Some(spans)
    }

    fn step(&mut self, re: &CheckedRegExp, at: usize) -> Option<(usize, usize, Spans)> {
        match exec_at(
            re,
            &self.text,
            &mut self.map,
            self.len_utf16,
            self.ngroups,
            at,
        ) {
            None => {
                self.done = true;
                None
            }
            Some(found) => Some(found),
        }
    }
}

/// Panics if `start` is out of range for `haystack`.
///
/// The bound is upstream's, which is one *past* the end: `len + 1` is what a
/// caller stepping over an empty match at the end of the haystack arrives at,
/// and it means "no more matches" rather than a bug.
///
/// Call this *before* `with_regexp`. Web builds abort on panic, so nothing
/// would release the registry's borrow, and a caller that catches the trap on
/// the JS side would find every later search panicking too.
pub fn check_start(haystack: &str, start: usize) {
    assert!(
        start <= haystack.len() + 1,
        "search start is out of range for the haystack"
    );
}

/// A single search starting at a UTF-8 byte offset.
///
/// A `start` inside a character behaves as the next boundary would.
pub fn search_at(
    re: &CheckedRegExp,
    haystack: &str,
    start: usize,
    ngroups: usize,
) -> Option<Spans> {
    if start > haystack.len() {
        return None;
    }
    let text = JsString::from(haystack);
    let len_utf16 = text.length() as usize;
    let mut map = OffsetMap::new(haystack);
    let start_utf16 = map.to_utf16(start);
    map.reset();
    exec_at(re, &text, &mut map, len_utf16, ngroups, start_utf16).map(|(_, _, spans)| spans)
}

/// `String::from` for the pattern text, kept here so `regex.rs` reads cleanly.
pub fn boxed(s: &str) -> Box<str> {
    String::from(s).into_boxed_str()
}
