#!/usr/bin/env python3
"""Reads function names and body sizes out of a `.wasm` module.

Used by `ci/size-report.sh` for two jobs: printing the largest functions in the
job summary (so an over-budget report says what to go and shrink), and asserting
that `core::fmt::write` is not in the binary. Both need the name section, so the
module has to be built with `CARGO_PROFILE_RELEASE_STRIP=none` and optimised
with `wasm-opt -g`.

This is a few dozen lines of section walking rather than a `twiggy` dependency:
it needs no network, no toolchain, and no version pin, and the two questions it
answers are exactly the two the size report asks.

    wasm-symbols.py --top 10 module.wasm
    wasm-symbols.py --find 4core3fmt5write module.wasm

`--find`'s exit status is the opposite of grep's, because here a match is the
failure: it exits 0 when it finds nothing (the binary is clean) and 1 when it
finds something, printing the offending names. That way the caller's success
branch is the good one and an assertion is a plain `if`.
"""

import sys


def leb(b, i):
    r = s = 0
    while True:
        x = b[i]
        i += 1
        r |= (x & 0x7F) << s
        s += 7
        if not x & 0x80:
            return r, i


def sections(b):
    i = 8
    while i < len(b):
        sid = b[i]
        i += 1
        size, i = leb(b, i)
        yield sid, b[i : i + size]
        i += size


def imported_functions(payload):
    """Imported functions occupy the low function indices, before the code
    section's own, so the name map cannot be read without counting them."""
    count, i = leb(payload, 0)
    funcs = 0
    for _ in range(count):
        for _ in range(2):  # module, field
            n, i = leb(payload, i)
            i += n
        kind = payload[i]
        i += 1
        if kind == 0:  # function
            funcs += 1
            _, i = leb(payload, i)
        elif kind == 1:  # table
            i += 1
            limits = payload[i]
            i += 1
            _, i = leb(payload, i)
            if limits & 1:
                _, i = leb(payload, i)
        elif kind == 2:  # memory
            limits = payload[i]
            i += 1
            _, i = leb(payload, i)
            if limits & 1:
                _, i = leb(payload, i)
        elif kind == 3:  # global
            i += 2
        else:
            raise SystemExit(f"unhandled import kind {kind}")
    return funcs


def body_sizes(payload):
    count, i = leb(payload, 0)
    out = []
    for _ in range(count):
        size, i = leb(payload, i)
        out.append(size)
        i += size
    return out


def function_names(payload):
    """Subsection 1 of the `name` custom section: index -> name."""
    n, i = leb(payload, 0)
    if payload[i : i + n] != b"name":
        return {}
    i += n
    names = {}
    while i < len(payload):
        sub = payload[i]
        i += 1
        size, i = leb(payload, i)
        if sub == 1:
            j = i
            count, j = leb(payload, j)
            for _ in range(count):
                idx, j = leb(payload, j)
                ln, j = leb(payload, j)
                names[idx] = payload[j : j + ln].decode("utf-8", "replace")
                j += ln
        i += size
    return names


ESCAPES = {
    "$LT$": "<",
    "$GT$": ">",
    "$LP$": "(",
    "$RP$": ")",
    "$C$": ",",
    "$u20$": " ",
    "$u27$": "'",
    "$u5b$": "[",
    "$u5d$": "]",
    "$u7b$": "{",
    "$u7d$": "}",
    "..": "::",
}


def strip_hash(name):
    """Drops the trailing `::h<16 hex>` disambiguator."""
    i = name.rfind("::h")
    if i != -1 and len(name) - i == 19 and all(c in "0123456789abcdef" for c in name[i + 3 :]):
        return name[:i]
    return name


def demangle(name):
    """Legacy Rust mangling (`_ZN<len><part>...E`), enough for a summary table.

    Anything that does not parse comes back unchanged, which is the right answer
    for `probe`, for the wasm-bindgen shims, and for the names wasm-bindgen has
    already demangled on its way through.
    """
    if not name.startswith("_ZN") or not name.endswith("E"):
        return strip_hash(name)
    parts, i, body = [], 3, name[:-1]
    while i < len(body):
        j = i
        while j < len(body) and body[j].isdigit():
            j += 1
        if j == i:
            return name
        n = int(body[i:j])
        parts.append(body[j : j + n])
        i = j + n
    if parts and len(parts[-1]) == 17 and parts[-1].startswith("h"):
        parts.pop()  # the trailing disambiguating hash
    out = "::".join(parts)
    for k, v in ESCAPES.items():
        out = out.replace(k, v)
    return out


def read(path):
    b = open(path, "rb").read()
    imports = 0
    names = {}
    sizes = []
    for sid, payload in sections(b):
        if sid == 2:
            imports = imported_functions(payload)
        elif sid == 10:
            sizes = body_sizes(payload)
        elif sid == 0:
            names.update(function_names(payload))
    return [(names.get(imports + n, f"<function {imports + n}>"), s) for n, s in enumerate(sizes)]


def main(argv):
    if len(argv) < 4 or argv[1] not in ("--top", "--find"):
        raise SystemExit(__doc__)
    funcs = read(argv[-1])
    if not any("::" in n or n.startswith("_ZN") for n, _ in funcs):
        raise SystemExit("error: no name section; build with -g and STRIP=none")
    if argv[1] == "--top":
        for name, size in sorted(funcs, key=lambda f: -f[1])[: int(argv[2])]:
            print(f"{size:>8}  {demangle(name)}")
        return 0
    hits = [demangle(n) for n, _ in funcs if any(pat in n for pat in argv[2:-1])]
    for name in sorted(set(hits)):
        print(name)
    return 1 if hits else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
