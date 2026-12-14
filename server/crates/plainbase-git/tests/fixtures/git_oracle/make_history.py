"""Writes history.fi, the fast-import stream the oracle tests import.

Run from this directory: python3 -I make_history.py history.fi
Every data frame is byte-counted and raw.bin holds non-UTF-8 bytes, so edit this script, not the stream.
"""
import sys

out = bytearray()


def line(text):
    out.extend(text.encode("utf-8") + b"\n")


def data(raw):
    if isinstance(raw, str):
        raw = raw.encode("utf-8")
    line(f"data {len(raw)}")
    out.extend(raw)
    out.extend(b"\n")


def commit(ref, mark, author, committer, message, parent=None, merge=None):
    line(f"commit {ref}")
    line(f"mark :{mark}")
    line(f"author {author}")
    line(f"committer {committer}")
    data(message)
    if parent:
        line(f"from :{parent}")
    if merge:
        line(f"merge :{merge}")


def inline(mode, path, raw):
    line(f"M {mode} inline {path}")
    data(raw)


line("blob")
line("mark :1")
data("v1\n")
line("blob")
line("mark :2")
data(b"line one\r\nnul\x00byte\rlone cr \xff\xfe no newline")

commit("refs/heads/main", 10,
       "Alice Author <alice@example.com> 1780272000 +0000",
       "Bob Committer <bob@example.com> 1780272060 +0200",
       "first commit\n\nbody line\n")
line("M 100644 :1 docs/page.md")
line("M 100644 :2 raw.bin")
inline("100644", "keep.md", "keep\n")
line("")

commit("refs/heads/main", 11,
       "Plainbase <plainbase@localhost> 1780272100 -0700",
       "Plainbase <plainbase@localhost> 1780272100 -0700",
       "second", parent=10)
inline("100644", "docs/page.md", "v2\n")
line("D raw.bin")
inline("100755", "keep.md", "keep\n")
inline("100644", "～.md", "fullwidth tilde\n")
inline("100644", "\U0001F642.md", "smile\n")
line("")

commit("refs/heads/side", 12,
       "Carol Side <carol@example.com> 1780272200 +0530",
       "Carol Side <carol@example.com> 1780272200 +0530",
       "side\n", parent=10)
inline("100644", "side.md", "side\n")
line("")

commit("refs/heads/main", 13,
       "Plainbase <plainbase@localhost> 1780272300 +0000",
       "Plainbase <plainbase@localhost> 1780272300 +0000",
       "merge side\n", parent=11, merge=12)
inline("100644", "side.md", "side\n")
line("")

commit("refs/heads/skew", 20,
       "Plainbase <plainbase@localhost> 1780271000 +0000",
       "Plainbase <plainbase@localhost> 1780271000 +0000",
       "skew 1\n", parent=10)
inline("100644", "skew.md", "1\n")
line("")

commit("refs/heads/skew", 21,
       "Plainbase <plainbase@localhost> 1780271000 +0000",
       "Plainbase <plainbase@localhost> 1780271000 +0000",
       "skew 2\n", parent=20)
inline("100644", "skew.md", "2\n")
line("")

line("reset refs/tags/v1")
line("from :10")
line("")

with open(sys.argv[1], "wb") as handle:
    handle.write(out)
