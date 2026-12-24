#!/usr/bin/env bash
# Builds `ci/size-probe` twice -- against this crate's web backend and against
# upstream `regex` -- and reports the `.wasm` sizes. Binary size is the reason
# this crate exists, so it is measured on every PR rather than assumed
# (DESIGN.md 10).
#
# Writes a table to $GITHUB_STEP_SUMMARY when running in Actions, stdout
# otherwise. Non-blocking: the budget is a review gate, not a CI failure.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
cd "$here/size-probe"

# Seed the probe's gitignored lockfile from the root Cargo.lock so it stays on
# the same `wasm-bindgen` version that CI installs (`wasm-bindgen-cli` requires
# an exact version match) rather than drifting to newer crates.io releases.
cp "$here/../Cargo.lock" Cargo.lock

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
CEILING_KIB=83

# Symbols whose presence means the formatting machinery is back in the binary.
#
# `core::fmt::write` is the root of it: every `format!`/`write!` reaches it, it
# dispatches through `&dyn` vtables held in the indirect call table, and DCE is
# structurally unable to remove it once one call site survives -- it costs ~8 KiB
# of code plus several KiB of `.rodata` in format templates and Unicode tables.
# Keeping it out is what the hand-written emitter and error renderer buy, so it
# is asserted rather than hoped for. Both manglings, since `-Z symbol-mangling`
# can pick either.
FORBIDDEN_SYMBOLS=(4core3fmt5write "core::fmt::write")

# Models the pipeline a user actually ships: cargo build, then `wasm-bindgen`
# (which strips its own linking metadata -- worth ~170 KiB of custom sections
# that never reach a browser), then `wasm-opt -Oz`.
# Third argument, when non-empty, keeps the name section all the way through, so
# the result can be attributed function by function. The code section comes out
# the same size either way; only the names ride along.
build() {
    local features="$1" out="$2" named="${3:-}"
    # Expanded as ${keep[@]+"${keep[@]}"} below: bash before 4.4 -- which is
    # what `/bin/bash` still is on macOS -- treats "${empty[@]}" as an unbound
    # variable under `set -u`.
    local keep=() opt=()
    if [ -n "$named" ]; then
        export CARGO_PROFILE_RELEASE_STRIP=none
        keep=(--keep-debug)
        opt=(-g)
    else
        unset CARGO_PROFILE_RELEASE_STRIP
    fi
    cargo build --release --target "$TARGET" --no-default-features --features "$features" >&2
    local wasm="target/$TARGET/release/size_probe.wasm"
    if command -v wasm-bindgen >/dev/null 2>&1; then
        rm -rf /tmp/size-probe-bindgen
        wasm-bindgen --target web --no-typescript ${keep[@]+"${keep[@]}"} \
            --out-dir /tmp/size-probe-bindgen "$wasm" >&2
        wasm="/tmp/size-probe-bindgen/size_probe_bg.wasm"
    else
        echo "note: wasm-bindgen not found; sizes include linking metadata" >&2
    fi
    if command -v wasm-opt >/dev/null 2>&1; then
        wasm-opt -Oz ${opt[@]+"${opt[@]}"} "$wasm" -o "$out" \
            --enable-bulk-memory --enable-nontrapping-float-to-int >&2
    else
        echo "note: wasm-opt not found; reporting unoptimized sizes" >&2
        cp "$wasm" "$out"
    fi
}

# The size a browser actually downloads: production servers serve `.wasm`
# brotli-encoded, so each build is also reported at brotli's maximum quality
# (-q 11). Prefers the CLI; falls back to Node's built-in zlib bindings, which
# wrap the same library and produce the same stream.
brotli_size() {
    local file="$1"
    if command -v brotli >/dev/null 2>&1; then
        brotli -f -q 11 -o "$file.br" "$file"
    elif command -v node >/dev/null 2>&1; then
        node - "$file" <<'EOF'
const z = require("zlib"), fs = require("fs");
const file = process.argv[2]; // argv[1] is "-", the read-from-stdin marker
fs.writeFileSync(file + ".br", z.brotliCompressSync(fs.readFileSync(file), {
    params: { [z.constants.BROTLI_PARAM_QUALITY]: z.constants.BROTLI_MAX_QUALITY },
}));
EOF
    else
        return 1
    fi
    stat -c %s "$file.br"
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
# Same code, names retained: the attribution table and the `core::fmt` guard.
build web /tmp/probe-web-named.wasm named

symbols="$here/wasm-symbols.py"
largest=$(python3 "$symbols" --top 10 /tmp/probe-web-named.wasm)
# `--find` exits 0 when it finds *nothing*, so the success branch is the good
# one -- the opposite of grep, and deliberately so: a clean binary is a pass.
if forbidden=$(python3 "$symbols" --find "${FORBIDDEN_SYMBOLS[@]}" /tmp/probe-web-named.wasm); then
    fmt_status="\`core::fmt::write\` is absent, as intended."
else
    fmt_status="**\`core::fmt::write\` is back in the binary.**"
fi

base=$(stat -c %s /tmp/probe-baseline.wasm)
web=$(stat -c %s /tmp/probe-web.wasm)
upstream=$(stat -c %s /tmp/probe-upstream.wasm)
web_added=$((web - base))
upstream_added=$((upstream - base))
saved=$((upstream - web))
pct=$((saved * 100 / upstream))
budget=$((BUDGET_KIB * 1024))
ceiling=$((CEILING_KIB * 1024))

if base_br=$(brotli_size /tmp/probe-baseline.wasm); then
    web_br=$(brotli_size /tmp/probe-web.wasm)
    upstream_br=$(brotli_size /tmp/probe-upstream.wasm)
    saved_br=$((upstream_br - web_br))
    pct_br=$((saved_br * 100 / upstream_br))
else
    echo "note: neither brotli nor node found; compressed sizes not reported" >&2
    base_br="" web_br="" upstream_br=""
fi

# A brotli cell, or n/a when no compressor was available.
br_cell() {
    if [ -n "$1" ]; then printf '%s B' "$1"; else printf 'n/a'; fi
}

summary() {
    echo "### wasm size report"
    echo
    echo "| Build | \`.wasm\` size | brotli -q 11 | added by the engine |"
    echo "|---|---:|---:|---:|"
    printf '| baseline (no regex engine) | %s B | %s | -- |\n' "$base" "$(br_cell "$base_br")"
    printf '| upstream `regex` | %s B | %s | %s B |\n' "$upstream" "$(br_cell "$upstream_br")" "$upstream_added"
    printf '| this crate (web backend) | %s B | %s | %s B |\n' "$web" "$(br_cell "$web_br")" "$web_added"
    echo
    printf 'Saved %s B (%d%%) of total \`.wasm\` against upstream' "$saved" "$pct"
    if [ -n "$web_br" ]; then
        printf -- ' -- %s B (%d%%) over the wire at brotli -q 11, which is how production servers ship \`.wasm\`' "$saved_br" "$pct_br"
    fi
    printf '.\n'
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
    echo
    echo "$fmt_status"
    if [ -n "$forbidden" ]; then
        echo
        echo '```'
        echo "$forbidden"
        echo '```'
    fi
    echo
    echo "<details><summary>Largest functions</summary>"
    echo
    echo '```'
    echo "$largest"
    echo '```'
    echo
    echo "</details>"
}

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    summary >> "$GITHUB_STEP_SUMMARY"
fi
summary

if [ -n "$forbidden" ]; then
    echo >&2
    echo >&2 "error: the formatting machinery is reachable from the web probe again:"
    echo >&2 "$forbidden"
    echo >&2
    echo >&2 "\`core::fmt::write\` cannot be dead-code-eliminated once anything reachable"
    echo >&2 "formats: it dispatches through the indirect call table, and it brings the"
    echo >&2 "whole \`Formatter\` ecosystem and its string tables with it (~8 KiB of code)."
    echo >&2 "Build the string by hand instead -- see \`src/syntax/fmt.rs\` -- or, if this is"
    echo >&2 "deliberate, drop the symbol from FORBIDDEN_SYMBOLS above."
    exit 1
fi

if [ "$web" -gt "$ceiling" ]; then
    echo >&2
    echo >&2 "error: the web build is $((web / 1024)) KiB, over the hard ceiling of ${CEILING_KIB} KiB."
    echo >&2 "Binary size is this crate's reason to exist; shrink it, or raise CEILING_KIB deliberately."
    exit 1
fi
