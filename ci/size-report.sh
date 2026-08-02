#!/usr/bin/env bash
# Builds `ci/size-probe` twice -- against this crate's web backend and against
# upstream `regex` -- and reports the `.wasm` sizes. Binary size is the reason
# this crate exists, so it is measured on every PR rather than assumed
# (DESIGN.md 10).
#
# Writes a table to $GITHUB_STEP_SUMMARY when running in Actions, stdout
# otherwise. Non-blocking: the budget is a review gate, not a CI failure.
set -euo pipefail

cd "$(dirname "$0")/size-probe"

TARGET=wasm32-unknown-unknown
# The design's target. Advisory: being over it is a review conversation.
BUDGET_KIB=50
# A hard ceiling that fails the job, so the number can only ever move down --
# otherwise "over budget, non-blocking" quietly becomes a licence to grow.
#
# Enforced on the *total* web `.wasm`, not on the "added" column: how many bytes
# the baseline build itself costs varies with the toolchain (measured: 5 KB on
# one rustc, 16 KB on another), which moves "added" by ~11 KiB without anything
# in this crate changing. The total moved by 0.5% across the same two.
CEILING_KIB=130

# Models the pipeline a user actually ships: cargo build, then `wasm-bindgen`
# (which strips its own linking metadata -- worth ~170 KiB of custom sections
# that never reach a browser), then `wasm-opt -Oz`.
build() {
    local features="$1" out="$2"
    cargo build --release --target "$TARGET" --no-default-features --features "$features" >&2
    local wasm="target/$TARGET/release/size_probe.wasm"
    if command -v wasm-bindgen >/dev/null 2>&1; then
        rm -rf /tmp/size-probe-bindgen
        wasm-bindgen --target web --no-typescript --out-dir /tmp/size-probe-bindgen "$wasm" >&2
        wasm="/tmp/size-probe-bindgen/size_probe_bg.wasm"
    else
        echo "note: wasm-bindgen not found; sizes include linking metadata" >&2
    fi
    if command -v wasm-opt >/dev/null 2>&1; then
        wasm-opt -Oz "$wasm" -o "$out" --enable-bulk-memory --enable-nontrapping-float-to-int >&2
    else
        echo "note: wasm-opt not found; reporting unoptimized sizes" >&2
        cp "$wasm" "$out"
    fi
}

# Where the bytes are, so an over-budget report says what to go and shrink.
sections() {
    python3 - "$1" <<'EOF'
import sys
def leb(b, i):
    r = s = 0
    while True:
        x = b[i]; i += 1; r |= (x & 0x7f) << s; s += 7
        if not x & 0x80: return r, i
b = open(sys.argv[1], 'rb').read()
i, out = 8, []
while i < len(b):
    sid = b[i]; i += 1
    size, i = leb(b, i)
    if sid == 10: out.append(f"{size // 1024} KiB code")
    elif sid == 11: out.append(f"{size // 1024} KiB data")
    i += size
print(", ".join(out))
EOF
}

build baseline /tmp/probe-baseline.wasm
build web /tmp/probe-web.wasm
build upstream /tmp/probe-upstream.wasm

base=$(stat -c %s /tmp/probe-baseline.wasm)
web=$(stat -c %s /tmp/probe-web.wasm)
upstream=$(stat -c %s /tmp/probe-upstream.wasm)
web_added=$((web - base))
upstream_added=$((upstream - base))
saved=$((upstream - web))
pct=$((saved * 100 / upstream))
budget=$((BUDGET_KIB * 1024))
ceiling=$((CEILING_KIB * 1024))

summary() {
    echo "### wasm size report"
    echo
    echo "| Build | \`.wasm\` size | added by the engine |"
    echo "|---|---:|---:|"
    printf '| baseline (no regex engine) | %s B | -- |\n' "$base"
    printf '| upstream `regex` | %s B | %s B |\n' "$upstream" "$upstream_added"
    printf '| this crate (web backend) | %s B | %s B |\n' "$web" "$web_added"
    echo
    printf 'Saved %s B (%d%%) of total \`.wasm\` against upstream.\n' "$saved" "$pct"
    echo
    if [ "$web_added" -le "$budget" ]; then
        echo "The web backend adds $((web_added / 1024)) KiB, within the ${BUDGET_KIB} KiB budget."
    else
        echo "**The web backend adds $((web_added / 1024)) KiB, over the ${BUDGET_KIB} KiB budget.**"
    fi
    echo
    echo "Split: $(sections /tmp/probe-web.wasm)"
    echo
    echo "The budget covers parser + emitter + runtime + the \`\p\` name table"
    echo "(DESIGN.md 10), and is advisory. What fails CI is the ${CEILING_KIB} KiB ceiling on"
    echo "the total above, which -- unlike the \"added\" column -- does not move with the"
    echo "toolchain's baseline."
}

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    summary >> "$GITHUB_STEP_SUMMARY"
fi
summary

if [ "$web" -gt "$ceiling" ]; then
    echo >&2
    echo >&2 "error: the web build is $((web / 1024)) KiB, over the hard ceiling of ${CEILING_KIB} KiB."
    echo >&2 "Binary size is this crate's reason to exist; shrink it, or raise CEILING_KIB deliberately."
    exit 1
fi
