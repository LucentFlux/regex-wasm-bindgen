// Differential-test shim (DESIGN.md 9.4).
//
// Reads newline-delimited JSON cases on stdin, replays the execution algorithm
// this crate's web runtime uses (DESIGN.md 6.3) against the host `RegExp`, and
// writes newline-delimited JSON results back. Offsets are UTF-16 code units;
// the Rust side converts them and compares against the real `regex` crate.
//
// Keeping this separate from the wasm build is the point: a failing case prints
// the pattern, the emitted JS and both result sets without a wasm toolchain in
// the loop. Because this shim re-implements the runtime's iteration loop, it
// cannot catch a bug the two share -- the corpus web leg (tests/corpus.rs built
// for wasm32-unknown-unknown) is what covers the real runtime.

import { createInterface } from "node:readline";

/** One code point's worth of UTF-16 units at `i` (1 unless a surrogate pair). */
function charLenAt(s, i) {
  if (i >= s.length) return 1;
  const c = s.codePointAt(i);
  return c > 0xffff ? 2 : 1;
}

/** True if `i` splits a surrogate pair -- a position Rust could never match at. */
function isMidPair(s, i) {
  if (i <= 0 || i >= s.length) return false;
  const hi = s.charCodeAt(i - 1);
  const lo = s.charCodeAt(i);
  return hi >= 0xd800 && hi <= 0xdbff && lo >= 0xdc00 && lo <= 0xdfff;
}

/**
 * `exec` from `start`, skipping matches that begin inside a surrogate pair.
 *
 * `regex` scans character boundaries; JS scans code units, so it will happily
 * report e.g. an empty `\B` match, or a lone-surrogate character match, at an
 * index halfway through an astral code point. Resuming at the next boundary
 * reproduces upstream's scan order exactly: JS scans upward, so every boundary
 * before the rejected index has already been tried and failed.
 */
function execAt(re, haystack, start) {
  let at = start;
  for (;;) {
    if (at > haystack.length) return null;
    re.lastIndex = at;
    const m = re.exec(haystack);
    if (m === null) return null;
    const s = m.indices[0][0];
    if (!isMidPair(haystack, s)) return m;
    at = s + 1;
  }
}

function spans(m) {
  // `d` gives us [start, end] per group; unmatched groups come back undefined.
  return m.indices.map((pair) => (pair === undefined ? null : [pair[0], pair[1]]));
}

/**
 * Upstream's iteration rule: search from the end of the previous match, and
 * when an empty match lands exactly where the previous match ended, step one
 * character forward and search again.
 */
function iterate(re, haystack) {
  const out = [];
  let start = 0;
  let lastEnd = null;
  for (;;) {
    let m = execAt(re, haystack, start);
    if (m === null) break;
    const s = m.indices[0][0];
    const e = m.indices[0][1];
    if (s === e && lastEnd === e) {
      start = s + charLenAt(haystack, s);
      m = execAt(re, haystack, start);
      if (m === null) break;
    }
    out.push(spans(m));
    start = m.indices[0][1];
    lastEnd = m.indices[0][1];
  }
  return out;
}

// Output is a compact single-line format rather than JSON so the Rust side
// needs no JSON parser:
//
//   err<TAB><message>
//   ok<TAB><0|1 is_match><TAB><matches><TAB><at>
//
//   matches := match (";" match)*      -- empty when there are none
//   match   := group ("," group)*
//   group   := <start> ":" <end>  |  "-"   (unmatched)
//   at      := "-" (no match) | match | "" (not requested)
function encodeMatch(groups) {
  return groups.map((g) => (g === null ? "-" : `${g[0]}:${g[1]}`)).join(",");
}

function run(spec) {
  let re;
  try {
    re = new RegExp(spec.source, spec.flags);
  } catch (e) {
    return `err\t${e && e.message ? e.message : e}`;
  }
  const h = spec.haystack;
  try {
    const isMatch = execAt(re, h, 0) !== null ? "1" : "0";
    const matches = iterate(re, h).map(encodeMatch).join(";");
    let at = "";
    if (spec.at !== undefined && spec.at !== null) {
      const m = execAt(re, h, spec.at);
      at = m === null ? "-" : encodeMatch(spans(m));
    }
    return `ok\t${isMatch}\t${matches}\t${at}`;
  } catch (e) {
    return `err\t${e && e.message ? e.message : e}`;
  }
}

const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
const out = [];
for await (const line of rl) {
  if (line.length === 0) continue;
  out.push(run(JSON.parse(line)));
}
process.stdout.write(out.join("\n") + (out.length ? "\n" : ""));
