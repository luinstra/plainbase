`tinted-regex.tsv`, `discussion-regex.tsv` and `frontmatter-regex.tsv` record the match outcomes of Plainbase 0.7's
own compiled regular expressions for the tinted-scheme parser, the discussion codec and the frontmatter patcher.
`RegexOracle.java` is the historical source of those values. The Rust reader is `assert_cases` in
`server-rs/crates/plainbase-domain/src/regex_oracle.rs`.

## What the generator records

The program reflects each private `kotlin.text.Regex` field in `TintedSchemes`, `DiscussionCodec`,
`DiscussionCodecKt` and `FrontmatterPatcher`, calls `toPattern()`, then `Matcher.find()` for `topEntry`,
`paletteEntry` and `headPattern`, or `Matcher.matches()` for every other expression. No patterns are retyped in the
generator.

TSV columns: field name, hex UTF-8 input, 1/0 acceptance, then hex UTF-8 capture groups 1..N (`-` for an unmatched
optional group; an empty field is an empty capture).

Inputs: valid and malformed seeds for each grammar, 1023/1024/1025-character keys, UUID and hash shapes,
leading/trailing spaces, tabs, all Java line terminators (LF, CR, CRLF, NEL, LS, PS; LF and CRLF also doubled),
every ASCII character plus NEL, NBSP, LS, PS, U+001C, é, emoji and Arabic/fullwidth/supplementary digits inserted at
each seed's start/middle/end, and 300 random strings of length 0..24 per expression from that alphabet using
`java.util.Random(0x5265676578L)`. Insertion points that would split a surrogate pair are skipped because Rust `str`
holds Unicode scalar values. A `LinkedHashSet` deduplicates inputs in order.

## Regenerating

Regenerate in a disposable output directory under this worktree. Set `JAVA_HOME` to the GraalVM 25.3.4.1 JDK,
`KOTLIN_CLASSES` to the compiled Plainbase 0.7 server classes (`server/build/classes/kotlin/main`), and
`KOTLIN_STDLIB` to the cached `kotlin-stdlib-2.4.20.jar`. Set `ORACLE` to the absolute path of `RegexOracle.java` in
this directory, then run in the output directory (the classpath entries must be absolute):

```sh
"$JAVA_HOME/bin/java" --class-path "$KOTLIN_CLASSES:$KOTLIN_STDLIB" "$ORACLE"
```

From the repository root, set `RAW` to that output directory and run the reduction, which writes the three fixtures
into this directory:

```sh
python3 server-rs/crates/plainbase-domain/tests/fixtures/regex/reduce.py "$RAW"
```

`reduce.py` copies the discussion and frontmatter output unchanged and keeps all tinted inputs up to 1000 scalar
values. For longer keys, it keeps the first row per expression, input shape, acceptance, capture shapes and
`topEntry` prefix length (before the first colon, capped at 1025: the first over-limit length). Shape collapses
repeated a-runs and equivalent ASCII letters/digits/invalid key characters; positions, colon/space/tab/CR/LF,
hyphen/underscore and every non-ASCII character stay distinct. This retains the 1023/1024/1025 key boundaries and
long unbounded palette keys. Short rows cover every individual ASCII insertion; retained rows and their exact
captures are never rewritten.
