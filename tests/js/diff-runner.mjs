import { createInterface } from "node:readline";

function charLenAt(s, i) {
  if (i >= s.length) return 1;
  const c = s.codePointAt(i);
  return c > 0xffff ? 2 : 1;
}

function isMidPair(s, i) {
  if (i <= 0 || i >= s.length) return false;
  const hi = s.charCodeAt(i - 1);
  const lo = s.charCodeAt(i);
  return hi >= 0xd800 && hi <= 0xdbff && lo >= 0xdc00 && lo <= 0xdfff;
}

// Skip matches starting inside a UTF-16 surrogate pair and resume at s + 1.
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
  return m.indices.map((pair) => (pair === undefined ? null : [pair[0], pair[1]]));
}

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
