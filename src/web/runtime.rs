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

use crate::offsets::OffsetMap;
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
            return Ok(f(&reg[i].1.re));
        }
        let re = compile(&shared.source, &shared.flags, &shared.pattern)?;
        // Opportunistic sweep: entries whose owner has been dropped can go.
        reg.retain(|(_, e)| e.owner.strong_count() > 0);
        reg.push((
            shared.id,
            Entry {
                owner: Arc::downgrade(shared),
                re,
            },
        ));
        let last = reg.len() - 1;
        Ok(f(&reg[last].1.re))
    })
}

pub fn compile(source: &str, flags: &str, pattern: &str) -> Result<CheckedRegExp, Error> {
    CheckedRegExp::new(source, flags).map_err(|err| {
        Error::Syntax(alloc::format!(
            "the JavaScript engine rejected the program compiled from `{}`.\n\
             \n\
             emitted source: /{}/{}\n\
             engine error:   {}\n\
             \n\
             This backend requires an engine with RegExp `v` (unicodeSets) and \
             `d` (hasIndices) support: Node 20+, Safari 17+, or evergreen \
             Chrome/Firefox. If your engine meets that baseline, this is a bug \
             in regex-wasm-bindgen -- please report it with the emitted source \
             above.",
            pattern,
            source,
            flags,
            bindings::describe_exception(&err),
        ))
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
        // Group spans are not sorted, so they are resolved against a cursor
        // that is allowed to rewind; the whole-match span keeps the shared
        // cursor moving forward for the next iteration step.
        let mut spans: Spans = Vec::with_capacity(ngroups);
        let mut scratch = OffsetMap::new(map.haystack());
        for g in 0..ngroups {
            spans.push(
                bindings::index_pair(&indices, g as u32)
                    .map(|(gs, ge)| (scratch.to_utf8(gs), scratch.to_utf8(ge))),
            );
        }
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
            let step = char_len_utf16(self.map.haystack(), &mut self.map, s);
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

/// UTF-16 length of the character starting at `utf16` (1, or 2 for astral).
fn char_len_utf16(haystack: &str, map: &mut OffsetMap<'_>, utf16: usize) -> usize {
    let byte = map.to_utf8(utf16);
    match haystack[byte..].chars().next() {
        Some(c) => c.len_utf16(),
        None => 1,
    }
}

/// A single search starting at a UTF-8 byte offset.
pub fn search_at(
    re: &CheckedRegExp,
    haystack: &str,
    start: usize,
    ngroups: usize,
) -> Option<Spans> {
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
