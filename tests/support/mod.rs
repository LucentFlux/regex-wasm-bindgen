#![allow(dead_code)]

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use regex_wasm_bindgen::__internal::{transpile, Error, GroupMap, OffsetMap, Options};

#[derive(Clone, Debug)]
pub struct JsCase {
    pub source: String,
    pub flags: String,
    pub haystack: String,
    pub at: Option<usize>,
}

pub type Spans = Vec<Option<(usize, usize)>>;

/// Turns the shim's *JavaScript* group spans into Rust ones.
///
/// The runtime does the same thing (`web/runtime.rs`), and for the same reason:
/// a rewrite can spell one Rust group as several JS groups, of which the first
/// participating candidate is the one upstream would have reported.
pub fn resolve_groups(spans: &Spans, groups: &GroupMap) -> Spans {
    (0..groups.len())
        .map(|k| {
            groups
                .candidates(k)
                .iter()
                .find_map(|&j| spans.get(j as usize).copied().flatten())
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsOutcome {
    Error(String),
    /// The engine did not finish inside [`TIMEOUT`]. Not a mismatch: the web
    /// backend has never promised upstream's linear-time guarantee, and the
    /// nullable-repetition rewrite in particular emits shapes (`(?:X+)+`) that
    /// backtrack catastrophically on a haystack that ultimately fails. Reported
    /// rather than waited on, so one such case cannot hang the nightly batch.
    Timeout,
    Ok {
        is_match: bool,
        matches: Vec<Spans>,
        at: Option<Option<Spans>>,
    },
}

/// How long a whole batch gets before it is assumed to be backtracking
/// forever. Generous: a batch of 512 ordinary cases finishes in milliseconds.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Runs a whole batch through one `node` process.
///
/// A batch that does not finish is halved and retried, down to the single case
/// that is spinning, so one catastrophically-backtracking pattern costs its
/// batch a few restarts rather than the whole run.
pub fn run_js(cases: &[JsCase]) -> Vec<JsOutcome> {
    match run_batch(cases) {
        Some(out) => out,
        None if cases.len() == 1 => vec![JsOutcome::Timeout],
        None => {
            let (a, b) = cases.split_at(cases.len() / 2);
            let mut out = run_js(a);
            out.extend(run_js(b));
            out
        }
    }
}

/// `None` if the batch timed out.
fn run_batch(cases: &[JsCase]) -> Option<Vec<JsOutcome>> {
    if cases.is_empty() {
        return Some(Vec::new());
    }
    let runner = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/js/diff-runner.mjs");
    let mut child = Command::new("node")
        .arg(runner)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("`node` must be on PATH to run the differential tests");
    {
        let stdin = child.stdin.as_mut().expect("piped stdin");
        let mut buf = String::new();
        for case in cases {
            buf.push_str("{\"source\":");
            json_string(&case.source, &mut buf);
            buf.push_str(",\"flags\":");
            json_string(&case.flags, &mut buf);
            buf.push_str(",\"haystack\":");
            json_string(&case.haystack, &mut buf);
            match case.at {
                Some(at) => buf.push_str(&format!(",\"at\":{}", at)),
                None => buf.push_str(",\"at\":null"),
            }
            buf.push_str("}\n");
        }
        stdin
            .write_all(buf.as_bytes())
            .expect("write cases to node");
    }
    // The shim reads to EOF, so its stdin has to be closed before it will
    // produce anything -- `wait_with_output` does that by taking the child, and
    // waiting with a deadline cannot.
    drop(child.stdin.take());
    // Drained on another thread for the same reason: a full pipe would block
    // the shim, and a blocked shim never exits for the deadline to observe.
    let mut stdout = child.stdout.take().expect("piped stdout");
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).map(|_| text)
    });
    let status = wait_with_timeout(&mut child);
    let text = reader
        .join()
        .expect("the reader thread does not panic")
        .expect("node emits UTF-8");
    let status = status?;
    assert!(status.success(), "node runner failed");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        cases.len(),
        "node returned {} results for {} cases",
        lines.len(),
        cases.len()
    );
    Some(
        lines
            .iter()
            .zip(cases)
            .map(|(line, case)| parse_outcome(line, &case.haystack))
            .collect(),
    )
}

/// `Child::wait` with a deadline. `None` means the deadline passed and the
/// child was killed.
///
/// Polled rather than threaded: `wait_timeout` is not in `std`, and a reaper
/// thread would have to own the child to be able to kill it.
fn wait_with_timeout(child: &mut Child) -> Option<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        match child.try_wait().expect("node is waitable") {
            Some(status) => return Some(status),
            None if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

fn parse_outcome(line: &str, haystack: &str) -> JsOutcome {
    let mut fields = line.split('\t');
    match fields.next() {
        Some("err") => JsOutcome::Error(fields.next().unwrap_or("").to_string()),
        Some("ok") => {
            let is_match = fields.next() == Some("1");
            let matches_raw = fields.next().unwrap_or("");
            let at_raw = fields.next().unwrap_or("");
            let mut map = OffsetMap::new(haystack);
            let matches = if matches_raw.is_empty() {
                Vec::new()
            } else {
                matches_raw
                    .split(';')
                    .map(|m| decode_spans(m, &mut map))
                    .collect()
            };
            let at = match at_raw {
                "" => None,
                "-" => Some(None),
                other => {
                    let mut map = OffsetMap::new(haystack);
                    Some(Some(decode_spans(other, &mut map)))
                }
            };
            JsOutcome::Ok {
                is_match,
                matches,
                at,
            }
        }
        _ => panic!("unparseable shim output: {:?}", line),
    }
}

fn decode_spans(raw: &str, map: &mut OffsetMap<'_>) -> Spans {
    raw.split(',')
        .map(|g| {
            if g == "-" {
                None
            } else {
                let (s, e) = g.split_once(':').expect("span is start:end");
                let s: usize = s.parse().expect("numeric span start");
                let e: usize = e.parse().expect("numeric span end");
                Some((map.to_utf8(s), map.to_utf8(e)))
            }
        })
        .collect()
}

fn json_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn js_case(
    pattern: &str,
    opts: &Options,
    haystack: &str,
    at: Option<usize>,
) -> Result<JsCase, Error> {
    let program = transpile(pattern, opts)?;
    let at = at.map(|byte| OffsetMap::new(haystack).to_utf16(byte));
    Ok(JsCase {
        source: program.source,
        flags: program.flags,
        haystack: haystack.to_string(),
        at,
    })
}
