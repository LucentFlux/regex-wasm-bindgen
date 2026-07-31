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

Usage:

    ci/gen-unicode-names.py \\
        ~/.cargo/registry/src/*/regex-syntax-0.8.11/src \\
        > src/syntax/unicode_names.rs
"""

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

# Handled structurally by the emitter, not by a `\p{...}` passthrough.
GENCAT_SPECIALS = {"any", "assigned", "ascii"}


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


def node_supports(candidates):
    """Return the subset of `\\p{...}` bodies the local node build accepts."""
    script = """
const xs = JSON.parse(require('fs').readFileSync(0, 'utf8'));
const ok = xs.filter(x => { try { new RegExp("\\\\p{" + x + "}", "v"); return true; }
                           catch { return false; } });
console.log(JSON.stringify(ok));
"""
    proc = subprocess.run(
        ["node", "-e", script],
        input=json.dumps(candidates),
        capture_output=True,
        text=True,
        check=True,
    )
    return set(json.loads(proc.stdout))


def rust_str(s: str) -> str:
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def main() -> int:
    if len(sys.argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    src = Path(sys.argv[1])

    prop_names = parse_property_names(src)
    prop_values = parse_property_values(src)
    bool_props = parse_bool_properties(src)

    unicode_version = re.search(
        r"Unicode version: (\d+(?:\.\d+)*)",
        (src / "unicode_tables" / "property_values.rs").read_text(),
    ).group(1)

    # --- which spellings does this engine understand? -----------------------
    gencat_vals = sorted({v for _, v in prop_values["General_Category"]})
    script_vals = sorted({v for _, v in prop_values["Script"]})
    js_ok = node_supports(
        [f"General_Category={v}" for v in gencat_vals]
        + [f"Script={v}" for v in script_vals]
        + [f"Script_Extensions={v}" for v in script_vals]
        + list(bool_props)
    )

    spellings: list[str] = []

    def spelling_id(s: str) -> int:
        if s not in spellings:
            spellings.append(s)
        return spellings.index(s)

    # --- general category ---------------------------------------------------
    gencat, gencat_rejected = [], []
    for alias, value in prop_values["General_Category"]:
        if alias in GENCAT_SPECIALS:
            continue
        if f"General_Category={value}" in js_ok:
            gencat.append((alias, spelling_id(value)))
        else:
            gencat_rejected.append(alias)

    # --- scripts ------------------------------------------------------------
    script, script_rejected = [], []
    for alias, value in prop_values["Script"]:
        if f"Script={value}" in js_ok and f"Script_Extensions={value}" in js_ok:
            script.append((alias, spelling_id(value)))
        else:
            script_rejected.append(alias)

    # --- binary properties --------------------------------------------------
    canonical_bool = set(bool_props)
    binary, binary_rejected = [], []
    for alias, canon in prop_names:
        if canon not in canonical_bool:
            continue
        if canon in js_ok:
            binary.append((alias, spelling_id(canon)))
        else:
            binary_rejected.append(alias)

    # --- property keys ------------------------------------------------------
    keys = []
    for alias, canon in prop_names:
        if canon in SUPPORTED_KEYS:
            keys.append((alias, SUPPORTED_KEYS[canon], canon))
        elif canon in REJECTED_KEYS:
            keys.append((alias, "Rejected", canon))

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

    def emit_table(name, rows):
        print(f"pub static {name}: &[(&str, u16)] = &[")
        for alias, sid in sorted(set(rows)):
            print(f"    ({rust_str(alias)}, {sid}),")
        print("];")
        print()

    def emit_list(name, rows, doc=None, sort=True):
        if doc:
            print(f"/// {doc}")
        print(f"pub static {name}: &[&str] = &[")
        for row in (sorted(set(rows)) if sort else rows):
            print(f"    {rust_str(row)},")
        print("];")
        print()

    print("// @generated by ci/gen-unicode-names.py -- do not edit by hand.")
    print("//")
    print("// Property *name* mappings only: `regex` matches Unicode property names")
    print("// loosely, JavaScript demands one exact spelling, and this table bridges the")
    print("// two. There is deliberately no code-point data here -- classifying code")
    print("// points is the host engine's job (DESIGN.md 5.2), which is what keeps the")
    print("// web backend's size budget (DESIGN.md 10) achievable.")
    print("//")
    print(f"// Alias data: regex-syntax, UCD {unicode_version}.")
    print("// JS-acceptance filter: the `node` build this was generated against.")
    print()
    print("/// What a `\\p{key=value}` key resolves to.")
    print("#[derive(Clone, Copy, PartialEq, Eq, Debug)]")
    print("pub enum PropKey {")
    print("    GeneralCategory,")
    print("    Script,")
    print("    ScriptExtensions,")
    print("    /// Parses upstream, but the host engine has no equivalent.")
    print("    Rejected(&'static str),")
    print("}")
    print()
    print("pub static PROP_KEYS: &[(&str, PropKey)] = &[")
    for alias, kind, canon in sorted(set(keys)):
        arg = f"({rust_str(canon)})" if kind == "Rejected" else ""
        print(f"    ({rust_str(alias)}, PropKey::{kind}{arg}),")
    print("];")
    print()
    emit_table("GENERAL_CATEGORY", gencat)
    emit_table("SCRIPT", script)
    emit_table("BINARY", binary)
    emit_list(
        "SPELLINGS",
        spellings,
        doc="Canonical JS spellings, indexed by the tables above.",
        sort=False,
    )
    emit_list(
        "REJECTED_VALUES",
        gencat_rejected + script_rejected + binary_rejected,
        doc="Names `regex` accepts that the JS engine has no equivalent for.",
    )
    emit_list(
        "SHADOWED_BY_PROPERTY_NAME",
        shadowed,
        doc=(
            "Bare names upstream resolves as a (non-binary) property *name* before "
            "trying category/script values, so they must keep erroring here too."
        ),
    )

    print(f"pub const UCD_VERSION: &str = {rust_str(unicode_version)};")
    return 0


if __name__ == "__main__":
    sys.exit(main())
