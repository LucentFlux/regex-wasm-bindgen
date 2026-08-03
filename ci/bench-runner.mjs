// Times the size probe's `probe` entry point through the wasm-bindgen glue
// that `ci/bench-report.sh` generated. One argument: the glue's .js path; the
// matching `_bg.wasm` sits next to it.
//
// Prints a single line, `<score> <ms_per_call> <calls_per_sec>`. The score is
// the probe's checksum over the haystack: bench-report.sh asserts it is equal
// across engines, so the comparison is known to time the same answers rather
// than two workloads that quietly diverged.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

// The same log-shaped text for every engine and every run: timestamps for the
// capture/replace patterns, plenty of words for the iteration patterns, and a
// sprinkle of non-ASCII so the web backend's UTF-8<->UTF-16 offset mapping is
// in the loop rather than skipped by an all-ASCII fast path.
function haystack() {
  const lines = [];
  for (let i = 0; i < 400; i++) {
    const d = String((i % 28) + 1).padStart(2, "0");
    const h = String(i % 24).padStart(2, "0");
    const s = String(i % 60).padStart(2, "0");
    const word = i % 10 === 0 ? "réponse-naïve" : `worker_${i}`;
    lines.push(
      `2024-03-${d} ${h}:26:${s} ${word} finished batch ${i * 7} in ${i % 90}s`,
    );
  }
  return lines.join("\n");
}

const gluePath = process.argv[2];
const glue = await import(pathToFileURL(gluePath));
const wasmBytes = readFileSync(gluePath.replace(/\.js$/, "_bg.wasm"));
const wasm = await glue.default({ module_or_path: wasmBytes });

const bytes = new TextEncoder().encode(haystack());
const ptr = wasm.bench_alloc(bytes.length);
new Uint8Array(wasm.memory.buffer).set(bytes, ptr);

const score = wasm.probe(ptr, bytes.length) >>> 0;

// `sink` keeps every call's result live so nothing can be optimized away.
let sink = 0;
function round(minMs) {
  let calls = 0;
  const t0 = performance.now();
  let t;
  do {
    sink += wasm.probe(ptr, bytes.length);
    calls += 1;
    t = performance.now();
  } while (t - t0 < minMs);
  return (t - t0) / calls;
}

// Warm up past first-call costs (regex compilation, JIT tiers), then take the
// median of five rounds so one scheduler hiccup cannot set the headline number.
round(300);
const rounds = Array.from({ length: 5 }, () => round(400)).sort((a, b) => a - b);
const msPerCall = rounds[2];

if (sink === Infinity) console.error("unreachable, keeps `sink` observed");
console.log(`${score} ${msPerCall.toFixed(2)} ${(1000 / msPerCall).toFixed(1)}`);
