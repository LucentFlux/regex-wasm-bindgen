//! Shared host-side test plumbing: drive the Node shim, and translate its
//! UTF-16 answers into the UTF-8 offsets the public API promises.
//!
//! Only compiled on native targets (it shells out to `node`).

#![allow(dead_code)]

use std::io::Write;
use std::process::{Command, Stdio};

use regex_wasm_bindgen::__internal::{transpile, Error, OffsetMap, Options};

/// One case handed to the shim.
#[derive(Clone, Debug)]
pub struct JsCase {
    pub source: String,
    pub flags: String,
    pub haystack: String,
    /// UTF-16 start offset for an `*_at`-style probe, if any.
    pub at: Option<usize>,
}

/// A match, as capture-group spans in UTF-8 byte offsets.
pub type Spans = Vec<Option<(usize, usize)>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsOutcome {
    Error(String),
    Ok {
        is_match: bool,
        matches: Vec<Spans>,
        at: Option<Option<Spans>>,
    },
}

/// Runs a whole batch through one `node` process.
pub fn run_js(cases: &[JsCase]) -> Vec<JsOutcome> {
    if cases.is_empty() {
        return Vec::new();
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
    let out = child.wait_with_output().expect("node exited");
    assert!(out.status.success(), "node runner failed");
    let text = String::from_utf8(out.stdout).expect("node emits UTF-8");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        cases.len(),
        "node returned {} results for {} cases",
        lines.len(),
        cases.len()
    );
    lines
        .iter()
        .zip(cases)
        .map(|(line, case)| parse_outcome(line, &case.haystack))
        .collect()
}

fn parse_outcome(line: &str, haystack: &str) -> JsOutcome {
    let mut fields = line.split('\t');
    match fields.next() {
        Some("err") => JsOutcome::Error(fields.next().unwrap_or("").to_string()),
        Some("ok") => {
            let is_match = fields.next() == Some("1");
            let matches_raw = fields.next().unwrap_or("");
            let at_raw = fields.next().unwrap_or("");
            // One cursor for the whole result set: offsets arrive in order, so
            // this is a single linear pass over the haystack.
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
    // Group spans within one match are not sorted, so resolve them against a
    // scratch cursor that is allowed to rewind.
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

/// Transpiles and packages a pattern for the shim.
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
