#!/usr/bin/env bash
# Builds `ci/size-probe` against this crate's web backend and against upstream
# `regex` -- the same program the size report measures -- and times both under
# Node. Speed is the accepted cost of the size win (README "Speed"); this
# measures the cost on every PR instead of leaving it folklore.
#
# Writes a table to $GITHUB_STEP_SUMMARY when running in Actions, stdout
# otherwise. Advisory: the numbers inform review, nothing here gates on them.
# What *does* fail is the two engines disagreeing on the workload's checksum,
# because then the timings are of two different computations.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
cd "$here/size-probe"

# Seed the probe's gitignored lockfile from the root Cargo.lock so it stays on
# the same `wasm-bindgen` version that CI installs (`wasm-bindgen-cli` requires
# an exact version match) rather than drifting to newer crates.io releases.
cp "$here/../Cargo.lock" Cargo.lock

TARGET=wasm32-unknown-unknown

# The same pipeline as the size report -- cargo build, wasm-bindgen, wasm-opt
# -Oz -- so what is timed is the binary a user would actually ship, plus the
# `bench` feature for the haystack-handoff export the runner needs.
build() {
    local features="$1" outdir="$2"
    cargo build --release --target "$TARGET" --no-default-features \
        --features "$features,bench" >&2
    rm -rf "$outdir"
    wasm-bindgen --target web --no-typescript --out-dir "$outdir" \
        "target/$TARGET/release/size_probe.wasm" >&2
    if command -v wasm-opt >/dev/null 2>&1; then
        wasm-opt -Oz "$outdir/size_probe_bg.wasm" -o "$outdir/size_probe_bg.wasm" \
            --enable-bulk-memory --enable-nontrapping-float-to-int >&2
    else
        echo "note: wasm-opt not found; timing unoptimized binaries" >&2
    fi
}

# Unlike the size report there is no degraded mode: the web backend cannot run
# without the wasm-bindgen glue, and the whole point is to run it.
for tool in wasm-bindgen node; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "error: $tool is required to run the benchmark" >&2
        exit 1
    }
done

build web /tmp/bench-web
build upstream /tmp/bench-upstream

read -r web_score web_ms web_hz < <(node "$here/bench-runner.mjs" /tmp/bench-web/size_probe.js)
read -r up_score up_ms up_hz < <(node "$here/bench-runner.mjs" /tmp/bench-upstream/size_probe.js)

if [ "$web_score" != "$up_score" ]; then
    echo >&2 "error: the two engines computed different scores over the same haystack"
    echo >&2 "(web: $web_score, upstream: $up_score); the timings would compare"
    echo >&2 "different work. Fix the disagreement first."
    exit 1
fi

ratio=$(awk -v w="$web_ms" -v u="$up_ms" 'BEGIN { printf "%.1f", w / u }')

summary() {
    echo "### wasm speed report"
    echo
    echo "The size probe's workload (\`is_match\`, named captures, \`find_iter\`,"
    echo "\`replace_all\`, \`split\` over ~23 KiB of log-shaped text), built with the"
    echo "shipping pipeline and timed under Node $(node --version | tr -d v)."
    echo
    echo "| Engine | per \`probe\` call | calls/s |"
    echo "|---|---:|---:|"
    printf '| upstream `regex` | %s ms | %s |\n' "$up_ms" "$up_hz"
    printf '| this crate (web backend) | %s ms | %s |\n' "$web_ms" "$web_hz"
    echo
    echo "The web backend is ${ratio}x slower than upstream on this workload -- the"
    echo "documented trade: haystacks are copied across the wasm/JS boundary and"
    echo "offsets mapped between UTF-8 and UTF-16, in exchange for the size win the"
    echo "size report measures. Both engines agreed on the workload's checksum"
    echo "($web_score), so the timings compare the same answers."
}

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    summary >> "$GITHUB_STEP_SUMMARY"
fi
summary
