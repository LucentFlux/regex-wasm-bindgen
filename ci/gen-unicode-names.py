#!/usr/bin/env python3
"""Regenerate `src/syntax/unicode_names.rs`.

The web backend never ships Unicode code-point tables (DESIGN.md 5.2): `\\p{...}`
classes are handed to the host engine verbatim. What it *does* need is a
name-mapping table, because `regex` matches property names loosely
(case/whitespace/underscore/hyphen-insensitive, plus every UCD alias) while
JavaScript demands one exact spelling.

This script builds that mapping from two sources:

  * `regex-syntax`'s own generated alias tables, so our loose matching accepts
    exactly the names upstream accepts; and
  * a live `node` binary, which decides -- by construction -- which canonical
    spellings the JS engine actually understands. Names upstream supports but JS
    lacks land in the rejection list instead (DESIGN.md 5.5).

The output is one packed `&[u8]` blob rather than slices of `(&str, u16)`: on
wasm32 a tuple entry costs 12 bytes of pointer and padding before a single
character of the name it points at, which is more than half of what the table
used to weigh. The blob spends ~1 byte per entry on framing instead, front-codes
the (sorted) aliases against their predecessors, and stores the *shortest*
spelling each engine accepts -- `Lu`, not `Uppercase_Letter`. `syntax/unicode.rs`
decodes it. See that file for the wire format.

Every spelling it emits is put to `node` twice -- once to check the engine accepts
it at all, once to check it holds exactly the code points the long spelling does --
which is a minute or so of work, and the reason the output is committed.

Usage:

    ci/gen-unicode-names.py \\
        ~/.cargo/registry/src/*/regex-syntax-0.8.11/src \\
        > src/syntax/unicode_names.rs

`--check FILE` regenerates without writing and exits non-zero if `FILE` differs,
which is how the committed table is held to what this script actually produces:

    ci/gen-unicode-names.py SRC --check src/syntax/unicode_names.rs
"""

import difflib
import json
import re
import subprocess
import sys
from pathlib import Path

# Properties whose *values* upstream can look up. Anything outside this list has
# no value table upstream either, so `\p{key=value}` is an ordinary parse error.
# `Age`/`Grapheme_Cluster_Break`/`Word_Break`/`Sentence_Break` parse fine upstream
# but have no JS equivalent, so they become web-backend rejections.
SUPPORTED_KEYS = {
    "General_Category": "GeneralCategory",
    "Script": "Script",
    "Script_Extensions": "ScriptExtensions",
}
REJECTED_KEYS = ["Age", "Grapheme_Cluster_Break", "Word_Break", "Sentence_Break"]

# The `\p{key=...}` spellings we emit. Short forms, verified below like every
# other spelling; a longer one is only ever a size regression.
KEY_SPELLINGS = {
    "General_Category": "gc",
    "Script": "sc",
    "Script_Extensions": "scx",
}

# Handled structurally by the emitter, not by a `\p{...}` passthrough.
GENCAT_SPECIALS = {"any", "assigned", "ascii"}

# `PropKey` discriminants, mirrored by `syntax/unicode.rs`.
KIND_GENERAL_CATEGORY = 0
KIND_SCRIPT = 1
KIND_SCRIPT_EXTENSIONS = 2
KIND_REJECTED = 0x80

# An alias longer than this cannot be a front-coded entry (the escape byte holds
# a `u8`), and the decoder's reconstruction buffer is sized from the real
# maximum anyway.
MAX_SUFFIX = 255

# Beyond this an exhaustive casing search stops being worth it -- long aliases
# are spelled-out names, not the abbreviations we are hunting for.
MAX_ABBREV_LEN = 8


def normalize(name: str) -> str:
    """Port of regex-syntax's `symbolic_name_normalize`."""
    start = 0
    starts_with_is = name[:2].lower() == "is"
    if starts_with_is:
        start = 2
    out = []
    for ch in name[start:]:
        if ch in " _-":
            continue
        if ord(ch) > 0x7F:
            continue
        out.append(ch.lower())
    if starts_with_is and out == ["c"]:
        return "isc"
    return "".join(out)


def parse_property_names(src: Path):
    text = (src / "unicode_tables" / "property_names.rs").read_text()
    return re.findall(r'\("([^"]+)", "([^"]+)"\)', text)


def parse_property_values(src: Path):
    text = (src / "unicode_tables" / "property_values.rs").read_text()
    # Top-level entries look like:  ( "Age", &[ ("1.1", "V1_1"), ... ] ),
    out = {}
    for m in re.finditer(r'\(\s*"([A-Za-z_]+)",\s*&\[(.*?)\n        \],', text, re.S):
        prop, body = m.group(1), m.group(2)
        out[prop] = re.findall(r'\("([^"]*)", "([^"]*)"\)', body)
    return out


def parse_bool_properties(src: Path):
    text = (src / "unicode_tables" / "property_bool.rs").read_text()
    body = re.search(r"pub const BY_NAME[^=]*=\s*&\[(.*?)\n\];", text, re.S).group(1)
    return [m.group(1) for m in re.finditer(r'\("([^"]+)",', body)]


def node(script: str, payload) -> object:
    proc = subprocess.run(
        ["node", "-e", script],
        input=json.dumps(payload),
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(proc.stdout)


def node_supports(candidates):
    """Return the subset of `\\p{...}` bodies the local node build accepts."""
    return set(
        node(
            """
const xs = JSON.parse(require('fs').readFileSync(0, 'utf8'));
const ok = xs.filter(x => { try { new RegExp("\\\\p{" + x + "}", "v"); return true; }
                           catch { return false; } });
console.log(JSON.stringify(ok));
""",
            sorted(candidates),
        )
    )


def node_equivalent(pairs):
    """Which `[a, b]` pairs of `\\p{...}` bodies match the same code points?

    Acceptance alone would not prove that `\\p{Lu}` *means* `\\p{Uppercase_Letter}`,
    so every shortening is checked against the engine's own answer for all
    1,114,112 code points. Each candidate is compared by deleting everything it
    does not match from a string of every code point (newline-separated, so that
    adjacent surrogates cannot pair up into something else); two properties that
    survive with identical text hold identical code points.

    Under the `v` flag the emitter ships, and not `u`: a spelling accepted under
    one and not the other is exactly the kind of thing this is here to catch. A
    body that will not compile at all (a property of strings, say, which `\\P{}`
    rejects outright) counts as not equivalent, which puts it back on the
    keep-the-long-spelling path rather than ending the run.
    """
    return node(
        """
const pairs = JSON.parse(require('fs').readFileSync(0, 'utf8'));
const all = [];
for (let cp = 0; cp <= 0x10FFFF; cp++) all.push(String.fromCodePoint(cp));
const universe = all.join("\\n");
const members = p => {
  try { return universe.replace(new RegExp("\\\\P{" + p + "}", "gv"), ""); }
  catch { return null; }
};
console.log(JSON.stringify(pairs.map(([a, b]) => {
  const held = members(a);
  return held !== null && held === members(b);
})));
""",
        pairs,
    )


def abbreviations(alias: str, max_len: int):
    """Plausible exact spellings of a normalized alias, shortest first.

    Normalization threw away the case and the underscores that JavaScript
    matches exactly, so they have to be guessed back: `ahex` was `AHex`, `patws`
    was `Pat_WS`. Every guess is put to `node` before it is believed, and the
    canonical long form is always available as a fallback, so an incomplete
    search costs bytes and never correctness. UCD names always start a word with
    a capital, which keeps the search a few thousand strings wide.
    """
    n = len(alias)
    if n > MAX_ABBREV_LEN:
        return set()
    out = set()
    for gaps in range(1 << (n - 1)):
        words, cur = [], alias[0]
        for i in range(n - 1):
            if gaps & (1 << i):
                words.append(cur)
                cur = ""
            cur += alias[i + 1]
        words.append(cur)
        if sum(len(w) for w in words) + len(words) - 1 > max_len:
            continue
        # First letter of every word is a capital; the rest are free.
        for case in range(1 << (n - len(words))):
            bit, spelled = 0, []
            for w in words:
                s = w[0].upper()
                for ch in w[1:]:
                    s += ch.upper() if case & (1 << bit) else ch
                    bit += 1
                spelled.append(s)
            out.add("_".join(spelled))
    return out


class Shortener:
    """Picks the shortest spelling `node` accepts *and* agrees is the same set.

    Candidates for every property are gathered first and tested in two batched
    `node` runs, because a subprocess per property would take minutes.
    """

    def __init__(self):
        self.requests = []

    def request(self, canonical: str, aliases, wrap):
        """Register a property. `wrap` renders a spelling as `\\p{...}` bodies."""
        assert all(canonical != c for c, _, _ in self.requests), canonical
        cands = set()
        for alias in aliases:
            cands |= abbreviations(alias, len(canonical) - 1)
        self.requests.append((canonical, sorted(cands), wrap))

    def resolve(self):
        accepted = node_supports(
            {body for _, cands, wrap in self.requests for c in cands for body in wrap(c)}
        )
        # Shortest first, ties broken lexicographically: the table has to be a
        # function of its inputs alone, or `--check` would flap against a table
        # that is perfectly good.
        shortlist = []
        for canonical, cands, wrap in self.requests:
            ok = [c for c in cands if all(b in accepted for b in wrap(c))]
            ok.sort(key=lambda c: (len(c), c))
            shortlist.append(ok[0] if ok else canonical)
        checks = [
            (a, b)
            for short, (canonical, _, wrap) in zip(shortlist, self.requests)
            if short != canonical
            for a, b in zip(wrap(short), wrap(canonical))
        ]
        verdicts = dict(zip(map(tuple, checks), node_equivalent(checks)))
        out = {}
        for short, (canonical, _, wrap) in zip(shortlist, self.requests):
            if short != canonical and not all(
                verdicts[(a, b)] for a, b in zip(wrap(short), wrap(canonical))
            ):
                print(
                    f"warning: {short!r} is accepted but is not {canonical!r};"
                    " keeping the long spelling",
                    file=sys.stderr,
                )
                short = canonical
            out[canonical] = short
        return out


class Blob:
    """The packed name table. See `syntax/unicode.rs` for the wire format."""

    def __init__(self):
        self.data = bytearray()
        self.streams = {}
        self.arenas = {}
        self.max_alias = 0

    def stream(self, name: str, entries):
        """A front-coded run of `(alias, payload bytes)`, in sorted order."""
        start = len(self.data)
        previous = ""
        for alias, payload in sorted(entries):
            assert alias == normalize(alias), alias
            shared = 0
            # A 4-bit field, so a longer shared prefix is simply not shared.
            while shared < min(len(previous), len(alias), 15):
                if previous[shared] != alias[shared]:
                    break
                shared += 1
            suffix = alias[shared:].encode()
            assert len(suffix) <= MAX_SUFFIX, alias
            if len(suffix) < 15:
                self.data.append(shared << 4 | len(suffix))
            else:
                self.data.append(shared << 4 | 15)
                self.data.append(len(suffix))
            self.data += suffix
            self.data += payload
            previous = alias
            self.max_alias = max(self.max_alias, len(alias))
        self.streams[name] = (start, len(self.data))

    def arena(self, name: str, strings):
        """Length-prefixed strings, addressed by their index."""
        self.arenas[name] = len(self.data)
        for s in strings:
            assert len(s) < 256, s
            self.data.append(len(s))
            self.data += s.encode()

    def literal(self, width=24) -> list[str]:
        """The blob as Rust byte-string source, one `\\`-continued line at a time.

        The first byte of every line is escaped unconditionally: a continuation
        eats the leading whitespace of the line that follows it, which would
        silently swallow a `0x20` header byte.
        """
        lines = []
        for i in range(0, len(self.data), width):
            chunk = self.data[i : i + width]
            out = []
            for j, b in enumerate(chunk):
                ch = chr(b)
                if j and 0x21 <= b <= 0x7E and ch not in '"\\':
                    out.append(ch)
                else:
                    out.append(f"\\x{b:02x}")
            lines.append("".join(out))
        return lines


def rust_str(s: str) -> str:
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def main() -> int:
    args = sys.argv[1:]
    check = None
    if len(args) == 3 and args[1] == "--check":
        check = Path(args[2])
        args = args[:1]
    if len(args) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    src = Path(args[0])

    prop_names = parse_property_names(src)
    prop_values = parse_property_values(src)
    bool_props = parse_bool_properties(src)

    unicode_version = re.search(
        r"Unicode version: (\d+(?:\.\d+)*)",
        (src / "unicode_tables" / "property_values.rs").read_text(),
    ).group(1)

    # --- which key spellings does this engine understand? -------------------
    # `gc=`/`sc=`/`scx=` are spec-mandated, but the point of this generator is
    # that nothing about the host engine is assumed. These are settled first
    # because every probe below goes through them: what is put to `node` is then
    # the exact body the emitter will write, key and value together, rather than
    # two shortenings verified apart and composed on trust.
    def key_probe(canonical: str, key: str) -> str:
        return f"{key}={'Letter' if canonical == 'General_Category' else 'Adlam'}"

    probe = node_supports([key_probe(c, k) for c, k in KEY_SPELLINGS.items()])
    keys = {}
    for canonical, short in KEY_SPELLINGS.items():
        if key_probe(canonical, short) in probe:
            keys[canonical] = short
        else:
            print(f"warning: `{short}=` rejected; keeping `{canonical}=`", file=sys.stderr)
            keys[canonical] = canonical

    def gc_body(value: str) -> str:
        return f"{keys['General_Category']}={value}"

    def sc_body(value: str) -> str:
        return f"{keys['Script']}={value}"

    def scx_body(value: str) -> str:
        return f"{keys['Script_Extensions']}={value}"

    # --- which value spellings does it understand? --------------------------
    gencat_vals = sorted({v for _, v in prop_values["General_Category"]})
    script_vals = sorted({v for _, v in prop_values["Script"]})
    js_ok = node_supports(
        [gc_body(v) for v in gencat_vals]
        + [sc_body(v) for v in script_vals]
        + [scx_body(v) for v in script_vals]
        + list(bool_props)
    )

    # --- and what is the shortest spelling it understands? ------------------
    aliases_of: dict[str, set[str]] = {}
    for alias, value in prop_values["General_Category"] + prop_values["Script"]:
        aliases_of.setdefault(value, set()).add(alias)
    for alias, canon in prop_names:
        aliases_of.setdefault(canon, set()).add(alias)

    shortener = Shortener()
    for value in gencat_vals:
        if gc_body(value) in js_ok:
            shortener.request(value, aliases_of[value], lambda s: [gc_body(s)])
    for value in script_vals:
        if sc_body(value) in js_ok and scx_body(value) in js_ok:
            shortener.request(
                value, aliases_of[value], lambda s: [sc_body(s), scx_body(s)]
            )
    for canon in bool_props:
        if canon in js_ok:
            shortener.request(canon, aliases_of.get(canon, set()), lambda s: [s])
    shortest = shortener.resolve()

    # --- spellings arena ----------------------------------------------------
    # Grouped by table so that each table's ids fit in a byte, which is what
    # makes an entry's payload one byte wide instead of two.
    spellings: list[str] = []
    bases: dict[str, int] = {}

    def group(table: str):
        bases[table] = len(spellings)
        ids: dict[str, int] = {}

        def spelling_id(canonical: str) -> bytes:
            s = shortest[canonical]
            if s not in ids:
                ids[s] = len(spellings) - bases[table]
                spellings.append(s)
            assert ids[s] < 256, table
            return bytes([ids[s]])

        return spelling_id

    # --- general category ---------------------------------------------------
    gencat_id = group("GENERAL_CATEGORY")
    gencat, gencat_rejected = [], []
    for alias, value in prop_values["General_Category"]:
        if alias in GENCAT_SPECIALS:
            continue
        if gc_body(value) in js_ok:
            gencat.append((alias, gencat_id(value)))
        else:
            gencat_rejected.append(alias)

    # --- scripts ------------------------------------------------------------
    script_id = group("SCRIPT")
    script, script_rejected = [], []
    for alias, value in prop_values["Script"]:
        if sc_body(value) in js_ok and scx_body(value) in js_ok:
            script.append((alias, script_id(value)))
        else:
            script_rejected.append(alias)

    # --- binary properties --------------------------------------------------
    binary_id = group("BINARY")
    canonical_bool = set(bool_props)
    binary, binary_rejected = [], []
    for alias, canon in prop_names:
        if canon not in canonical_bool:
            continue
        if canon in js_ok:
            binary.append((alias, binary_id(canon)))
        else:
            binary_rejected.append(alias)

    # --- property keys ------------------------------------------------------
    prop_keys = []
    for alias, canon in prop_names:
        if canon in SUPPORTED_KEYS:
            kind = {
                "General_Category": KIND_GENERAL_CATEGORY,
                "Script": KIND_SCRIPT,
                "Script_Extensions": KIND_SCRIPT_EXTENSIONS,
            }[canon]
            prop_keys.append((alias, bytes([kind])))
        elif canon in REJECTED_KEYS:
            prop_keys.append((alias, bytes([KIND_REJECTED | REJECTED_KEYS.index(canon)])))

    # A bare `\p{X}` is resolved by upstream as a *property name* first (except
    # for the cf/sc/lc special cases), and only then as a general-category or
    # script value. So any property-name alias that also names a category or
    # script value must keep erroring the way upstream errors.
    value_aliases = {a for a, _ in gencat} | {a for a, _ in script}
    shadowed = sorted(
        {
            alias
            for alias, canon in prop_names
            if canon not in canonical_bool
            and alias in value_aliases
            and alias not in ("cf", "sc", "lc")
        }
    )

    blob = Blob()
    blob.stream("PROP_KEYS", set(prop_keys))
    blob.stream("GENERAL_CATEGORY", set(gencat))
    blob.stream("SCRIPT", set(script))
    blob.stream("BINARY", set(binary))
    blob.stream("REJECTED_VALUES", {(a, b"") for a in gencat_rejected + script_rejected + binary_rejected})
    blob.stream("SHADOWED_BY_PROPERTY_NAME", {(a, b"") for a in shadowed})
    blob.arena("SPELLINGS", spellings)
    blob.arena("REJECTED_KEY_NAMES", REJECTED_KEYS)

    out = []
    w = out.append
    w("// @generated by ci/gen-unicode-names.py -- do not edit by hand.")
    w("//")
    w("// Property *name* mappings only: `regex` matches Unicode property names")
    w("// loosely, JavaScript demands one exact spelling, and this table bridges the")
    w("// two. There is deliberately no code-point data here -- classifying code")
    w("// points is the host engine's job (DESIGN.md 5.2), which is what keeps the")
    w("// web backend's size budget (DESIGN.md 10) achievable.")
    w("//")
    w("// Everything is packed into one byte blob, because slices of `(&str, u16)`")
    w("// spend more than half their bytes on pointers and padding. `syntax/unicode.rs`")
    w("// documents the wire format and decodes it.")
    w("//")
    w(f"// Alias data: regex-syntax, UCD {unicode_version}.")
    w("// JS-acceptance filter: the `node` build this was generated against.")
    w("")
    w("use core::ops::Range;")
    w("")
    w('pub static BLOB: &[u8] = b"\\')
    lines = blob.literal()
    for i, line in enumerate(lines):
        w(f"    {line}" + ("\\" if i + 1 < len(lines) else '";'))
    w("")
    w("/// Front-coded alias streams, each carrying a one-byte spelling id")
    w("/// (`REJECTED_VALUES` and `SHADOWED_BY_PROPERTY_NAME` carry no payload).")
    for name, (start, end) in blob.streams.items():
        w(f"pub const {name}: Range<usize> = {start}..{end};")
    w("")
    w("/// Length-prefixed string arenas, addressed by index from these offsets.")
    for name, start in blob.arenas.items():
        w(f"pub const {name}: usize = {start};")
    w("")
    w("/// Where each table's spelling ids start within [`SPELLINGS`].")
    for name, base in bases.items():
        w(f"pub const {name}_BASE: usize = {base};")
    w("")
    w("/// Long enough for the longest alias the streams reconstruct.")
    w(f"pub const MAX_ALIAS_LEN: usize = {blob.max_alias};")
    w("")
    w("/// The `\\p{key=value}` keys we emit, shortest spelling the engine accepts.")
    for canonical, short in keys.items():
        name = {
            "General_Category": "GENERAL_CATEGORY_KEY",
            "Script": "SCRIPT_KEY",
            "Script_Extensions": "SCRIPT_EXTENSIONS_KEY",
        }[canonical]
        w(f"pub const {name}: &str = {rust_str(short)};")
    w("")
    w(f"pub const UCD_VERSION: &str = {rust_str(unicode_version)};")
    source = "".join(line + "\n" for line in out)

    print(
        f"note: blob is {len(blob.data)} B"
        f" ({', '.join(f'{n} {e - s}' for n, (s, e) in blob.streams.items())})",
        file=sys.stderr,
    )

    if check is None:
        sys.stdout.write(source)
        return 0
    if check.read_text() == source:
        print(f"note: {check} is up to date", file=sys.stderr)
        return 0
    print(f"error: {check} is not what this script generates:", file=sys.stderr)
    diff = difflib.unified_diff(
        check.read_text().splitlines(), source.splitlines(), str(check), "regenerated"
    )
    for line in list(diff)[:40]:
        print(line, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
