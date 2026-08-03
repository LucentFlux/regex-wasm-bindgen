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
    owner: Weak<Shared>,
    re: CheckedRegExp,
}

thread_local! {
    static REGISTRY: RefCell<Vec<(u64, Entry)>> = const { RefCell::new(Vec::new()) };
}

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

pub type Spans = Vec<Option<(usize, usize)>>;

fn exec_at(
    re: &CheckedRegExp,
    text: &JsString,
    map: &mut OffsetMap<'_>,
    len_utf16: usize,
    groups: &GroupMap,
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
        // JS scans UTF-16 code units and can match mid-surrogate-pair; skip and resume at `s + 1`.
        if !on_boundary {
            at = s + 1;
            continue;
        }
        // Capture offsets aren't monotonic by group index; sort before mapping to keep `OffsetMap` single-pass.
        let mut raw: Vec<Option<(usize, usize)>> = Vec::with_capacity(ngroups);
        let mut points: Vec<usize> = Vec::with_capacity(ngroups * 2);
        for g in 0..ngroups {
            // A Rust group can be spelled as several JS groups when the
            // nullable-repetition fill duplicated the body it sits in. At most
            // one of them is the one upstream would have reported, and the
            // candidates are in the order that decides which (`GroupMap`).
            let pair = groups
                .candidates(g)
                .iter()
                .find_map(|&j| bindings::index_pair(&indices, j));
            if let Some((gs, ge)) = pair {
                points.push(gs);
                points.push(ge);
            }
            raw.push(pair);
        }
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

    pub fn next(&mut self, re: &CheckedRegExp, groups: &GroupMap) -> Option<Spans> {
        if self.done {
            return None;
        }
        let (mut s, mut e, mut spans) = self.step(re, groups, self.start)?;
        // When an empty match lands at the previous end, advance one full Unicode char (1 or 2 UTF-16 units).
        if s == e && self.last_end == Some(e) {
            let step = utf16_char_len_at(self.map.haystack(), s);
            let (s2, e2, spans2) = self.step(re, groups, s + step)?;
            s = s2;
            e = e2;
            spans = spans2;
        }
        self.start = e;
        self.last_end = Some(e);
        let _ = s;
        Some(spans)
    }

    fn step(
        &mut self,
        re: &CheckedRegExp,
        groups: &GroupMap,
        at: usize,
    ) -> Option<(usize, usize, Spans)> {
        match exec_at(
            re,
            &self.text,
            &mut self.map,
            self.len_utf16,
            groups,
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

// `len + 1` is allowed, as upstream: it is where stepping over an empty match at the end lands.
// Call before `with_regexp`: web panics abort without releasing the registry's borrow.
pub fn check_start(haystack: &str, start: usize) {
    assert!(
        start <= haystack.len() + 1,
        "search start is out of range for the haystack"
    );
}

pub fn search_at(
    re: &CheckedRegExp,
    haystack: &str,
    start: usize,
    groups: &GroupMap,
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
    exec_at(re, &text, &mut map, len_utf16, groups, ngroups, start_utf16).map(|(_, _, spans)| spans)
}

pub fn boxed(s: &str) -> Box<str> {
    String::from(s).into_boxed_str()
}
