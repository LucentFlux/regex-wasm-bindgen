#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
cd "$here/size-probe"

# Seeded from the root lockfile so the probe's `wasm-bindgen` matches the pinned `wasm-bindgen-cli`.
cp "$here/../Cargo.lock" Cargo.lock

TARGET=wasm32-unknown-unknown
BUDGET_KIB=50
# Raised once, from 83, and only once: the nullable-repetition rewrite
# (`emit::fill`) costs ~9 KiB -- the piece split, the `{n,m}` unroll and the
# shadow-group bookkeeping -- and buys 89 entries off the vendored suite's skip
# list, which is the parity metric this project is actually built around. There
# was no headroom to absorb it: the crate measured 84,297 B against an 83 KiB
# ceiling, and 93,665 B with the rewrite on the same toolchain.
#
# This is a ratchet, not a budget: it exists to be lowered.
CEILING_KIB=92

FORBIDDEN_SYMBOLS=(4core3fmt5write "core::fmt::write")

build() {
    local features="$1" out="$2" named="${3:-}"
    # `${keep[@]+"${keep[@]}"}` avoids unbound-variable errors on empty arrays in bash < 4.4 (macOS) under `set -u`.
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
build web /tmp/probe-web-named.wasm named

symbols="$here/wasm-symbols.py"
largest=$(python3 "$symbols" --top 10 /tmp/probe-web-named.wasm)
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
