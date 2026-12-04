import re
import sys
from pathlib import Path

def decode(value: str) -> str:
    return bytes.fromhex(value).decode("utf-8")

def shape(text: str) -> tuple[str, ...]:
    return tuple(
        "run" if len(c) > 1 else
        "letter" if c.isascii() and c.isalpha() else
        "digit" if c in "0123456789" else
        "other-ascii" if c.isascii() and c not in ": _-\t\n\r" else c
        for c in re.findall(r"a{2,}|.", text, re.S)
    )

target = Path("server-rs/crates/plainbase-domain/tests/fixtures/regex")
target.mkdir(parents=True, exist_ok=True)
for name in ("tinted", "discussion", "frontmatter"):
    source = Path(sys.argv[1]) / f"{name}-regex.tsv"
    if name != "tinted":
        (target / source.name).write_bytes(source.read_bytes())
        continue
    seen = set()
    kept = []
    for line in source.read_text().splitlines(keepends=True):
        expression, encoded, accepted, *captures = line.rstrip("\n").split("\t")
        text = decode(encoded)
        if len(text) > 1000:
            boundary = min(len(text.split(":", 1)[0]), 1025) if expression == "topEntry" else None
            key = (expression, boundary, shape(text), accepted,
                   tuple(None if c == "-" else shape(decode(c)) for c in captures))
            if key in seen:
                continue
            seen.add(key)
        kept.append(line)
    (target / source.name).write_text("".join(kept))
