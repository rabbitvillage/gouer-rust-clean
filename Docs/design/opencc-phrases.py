#!/usr/bin/env python3
"""Build assets/t2s_phrases.json from OpenCC's tw2sp dictionaries (09-29).

OpenCC's tw2sp (Taiwan Traditional to Mainland Simplified, with phrases)
segments with TSPhrases, converts Taiwan terms and variants first
(TWPhrasesRev, TWVariantsRevPhrases, TWVariantsRev: the first dictionary with
a match wins), then Traditional phrases and characters (TSPhrases, then
TSCharacters, already in assets/t2s.json). This keeps each dictionary's first
value per key, as OpenCC does, and writes them for src/bot/lang.rs.

Usage (from the repo root), with the OpenCC files downloaded into DIR:
    python3 Docs/design/opencc-phrases.py DIR

DIR holds TSPhrases.txt, TWPhrasesRev.txt, TWVariantsRevPhrases.txt,
TWVariants.txt and TSCharacters.txt from https://github.com/BYVoid/OpenCC
data/dictionary at COMMIT; their SHA-256 must match SOURCES. Source, version
and licence: assets/licenses/OpenCC-t2s.md.
"""
import hashlib
import json
import sys
from pathlib import Path

COMMIT = "2939943bd6f4d459b46d7fdcf07a885ab3f01761"
SOURCES = {
    "TSPhrases.txt": "fce978bb4c5f3b06f093147a7d7ebfdd" "60f9a34fd9c8b05806a136b0e1317986",
    "TWPhrasesRev.txt": "2c13969308cf4b9216cfb0145cefb9da" "96c5d0329a393850c2a63b341caaf4bd",
    "TWVariantsRevPhrases.txt": "5ebfb4bdc938c2b14e01ace378988d5d" "3dc12462b3496ef1d424951ccd371256",
    "TWVariants.txt": "245b94eb5842957e735dd44b7e7d4ff4" "69a3643126cc8fa511adda5281e9cb86",
    "TSCharacters.txt": "9ff46a7d30e5765375eb13d33f2b03a3" "4d298913caf2b120380679f33ae1642d",
}
PREFER = "# @reverse-prefer:"


def entries(path):
    """(key, values) per line, in file order; comments and blanks skipped."""
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("#") or not line.strip():
            continue
        key, values = line.split("\t", 1)
        yield key, values.split(" ")


def first_values(path):
    table = {}
    for key, values in entries(path):
        table.setdefault(key, values[0])
    return table


def reversed_first_values(path):
    """OpenCC's reverse.py: every value points back to its keys in file
    order, a `# @reverse-prefer: value key` line moves that key first."""
    back = {}
    for key, values in entries(path):
        for value in values:
            back.setdefault(value, []).append(key)
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith(PREFER):
            fields = line[len(PREFER):].split()
            value, key = fields[0], fields[-1]
            keys = back[value]
            keys.insert(0, keys.pop(keys.index(key)))
    return {value: keys[0] for value, keys in back.items()}


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    folder = Path(sys.argv[1])
    for name, digest in SOURCES.items():
        actual = hashlib.sha256((folder / name).read_bytes()).hexdigest()
        if actual != digest:
            sys.exit(f"{name}: SHA-256 {actual} is not the pinned {digest}")
    table = {
        "source": f"OpenCC {COMMIT} data/dictionary (tw2sp)",
        "phrases": first_values(folder / "TSPhrases.txt"),
        "taiwan": [
            first_values(folder / "TWPhrasesRev.txt"),
            first_values(folder / "TWVariantsRevPhrases.txt"),
            reversed_first_values(folder / "TWVariants.txt"),
        ],
    }
    out = Path("assets/t2s_phrases.json")
    text = json.dumps(table, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    out.write_text(text + "\n", encoding="utf-8")
    sizes = [len(table["phrases"])] + [len(t) for t in table["taiwan"]]
    print(f"{out}: {out.stat().st_size} bytes; entries {sizes}")
    print("SHA-256", hashlib.sha256(out.read_bytes()).hexdigest())


if __name__ == "__main__":
    main()
