`tinted-regex.tsv`, `discussion-regex.tsv` and `frontmatter-regex.tsv` record the match outcomes of Plainbase 0.7's
own compiled regular expressions for the tinted-scheme parser, the discussion codec and the frontmatter patcher.
The outcomes were recorded from the pre-0.8 server; the generating program was removed after commit 4e295244.
The Rust reader is `assert_cases` in `server-rs/crates/plainbase-domain/src/regex_oracle.rs`.

## What the generator recorded

The program read each private compiled regular expression of the tinted-scheme parser, the discussion codec and the
frontmatter patcher, then ran a partial-match search for `topEntry`, `paletteEntry` and `headPattern`, or a
whole-input match for every other expression. No patterns were retyped in the generator.

TSV columns: field name, hex UTF-8 input, 1/0 acceptance, then hex UTF-8 capture groups 1..N (`-` for an unmatched
optional group; an empty field is an empty capture).

Inputs: valid and malformed seeds for each grammar, 1023/1024/1025-character keys, UUID and hash shapes,
leading/trailing spaces, tabs, every line terminator Plainbase 0.7's regular expressions recognized (LF, CR, CRLF,
NEL, LS, PS; LF and CRLF also doubled), every ASCII character plus NEL, NBSP, LS, PS, U+001C, é, emoji and
Arabic/fullwidth/supplementary digits inserted at each seed's start/middle/end, and 300 random strings of length
0..24 per expression from that alphabet using the fixed seed `0x5265676578`. Insertion points that would split a
surrogate pair were skipped because Rust `str` holds Unicode scalar values. Inputs were deduplicated in order.

## Reduction

A reduction script, removed with the generator, reduced its output to the three fixtures. It copied the discussion and
frontmatter output unchanged and kept all tinted inputs up to 1000 scalar values. For longer keys, it kept the first
row per expression, input shape, acceptance, capture shapes and `topEntry` prefix length (before the first colon,
capped at 1025: the first over-limit length). Shape collapsed repeated a-runs and equivalent ASCII
letters/digits/invalid key characters; positions, colon/space/tab/CR/LF, hyphen/underscore and every non-ASCII
character stayed distinct. This retained the 1023/1024/1025 key boundaries and long unbounded palette keys. Short rows
cover every individual ASCII insertion; retained rows and their exact captures were never rewritten.
