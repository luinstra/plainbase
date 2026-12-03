//! Port of `server/src/main/kotlin/com/plainbase/domain/service/FrontmatterPatcher.kt`.

use std::sync::LazyLock;

use regex::Regex;

use crate::compat;
use crate::page::{Detection, FrontmatterBlock, PageId, Present};

/// PB-PATCH-1, the surgical frontmatter patcher: the **only** code path that ever writes frontmatter
/// programmatically. It splices a single `id:` line into a byte sequence and guarantees a pure single-point
/// insertion (`output = input[0..k) + insertion + input[k..n)`): every original byte survives in order, with
/// no re-encoding, EOL normalization, trailing-newline addition, quoting change, BOM change, or YAML
/// reserialization. Atomic write is the content store's job, not this one's.
///
/// **Asymmetric freeze (governing):** acceptances are permanently frozen. A byte sequence the patcher
/// accepts, and the insertion it produces, can never change. Refusals may later be relaxed to acceptances by
/// a documented revision, never the reverse. This is what makes the conservative strictest-subset grammar
/// free: `adopt --dry-run` measures refusal rates and a documented relaxation can follow without breaking
/// any frozen acceptance.
///
/// **Evaluation order (frozen):** block detection, invalid_encoding, block_too_large, mapping check,
/// id-presence, insertion, post-patch re-extraction. The mapping and encoding checks run BEFORE the
/// id-presence check, so an `id:value`-only block is `Refused(not_a_mapping)`, not `AlreadyPresent`:
/// `AlreadyPresent` would mark the page materialized while a frontmatter parser cannot read an id from a
/// plain-scalar document.
///
/// Shares the single [`FrontmatterBlock`] grammar with the renderer (no second frontmatter detector). Pure
/// domain code: no framework type, no I/O.
#[derive(Debug, Clone, Copy)]
pub struct FrontmatterPatcher {
    max_block_bytes: usize,
}

/// PB-PATCH-1's frozen refusal classes (the case table). Kotlin `FrontmatterPatcher.RefusalReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefusalReason {
    /// Case 8: the block region is not valid strict UTF-8.
    InvalidEncoding,
    /// Case 10: the block exceeds the sanity bound (default 64 KiB).
    BlockTooLarge,
    /// Case 9: the block is not provably a top-level block mapping under the strictest subset.
    NotAMapping,
    /// Case 11: the post-patch re-extraction invariant failed on the computed output (the backstop).
    PostCheckFailed,
}

/// The outcome of [`FrontmatterPatcher::patch`]: a single-point insertion, an idempotent no-op, or a safe
/// refusal. Kotlin `FrontmatterPatcher.PatchResult`.
// Equality and hashing use the byte contents, as in the JVM server; no caller observes its integer hash code.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PatchResult {
    /// The patched bytes: the input with exactly one `id:` line inserted (cases 1 to 4).
    Patched { bytes: Vec<u8> },
    /// A column-0 `id:` key already exists; the bytes are input-identical (idempotent, case 5).
    AlreadyPresent,
    /// A safe refusal: the page keeps its `id_map` identity; `message` names the rule.
    Refused {
        reason: RefusalReason,
        message: String,
    },
}

/// The node kind a continuation line reads as: one nested block is ONE node, so runs must not mix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContinuationShape {
    MappingEntry,
    SequenceEntry,
    PlainScalar,
}

/// The default sanity bound for the block's inner region (64 KiB).
const DEFAULT_MAX_BLOCK_BYTES: usize = 64 * 1024;

// Signed and unsigned byte representations have identical CR/LF bit patterns for equality checks.
// A bare CR ends the first line, as in the JVM server; `str::lines` would not preserve that behavior.
const LF: u8 = b'\n';
const CR: u8 = b'\r';

/// The YAML-indicator exclusion set: a column-0 key may not START with any of these. Covers sequences
/// (`-`), complex keys (`?`), mapping and flow punctuation, comments (`#`), anchors and aliases (`&`/`*`),
/// tags (`!`), block scalars (`|`/`>`), quotes (`'`/`"`), directives (`%`), and `@`/`` ` `` (reserved).
// Indicator characters are only tested for membership; iteration order is unobserved.
const INDICATOR_CHARS: &str = "-?:,[]{}#&*!|>'\"%@`";

/// The `ns-plain-first` exemptions: `-` `?` `:` may begin a plain scalar when a non-space follows (`-1`, `?x`,
/// `:8080`).
const PLAIN_FIRST_EXEMPT: &str = "-?:";

/// YAML 1.1's extra line-break characters (NEL, LS, PS): a real parser breaks lines there; this CR/LF model
/// never does.
const YAML_1_1_EXTRA_BREAKS: [char; 3] = ['\u{0085}', '\u{2028}', '\u{2029}'];

// The id-line match consumes the whole input; Java dot excludes five line terminators.
static ID_KEY_LINE: LazyLock<Regex> = LazyLock::new(|| {
    // The pattern is a fixed literal compiled by the id-key regex test.
    Regex::new(r"\Aid[ \t]*:[^\n\r\x{0085}\x{2028}\x{2029}]*\z").expect("ID_KEY_LINE regex")
});
static ID_VALUE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    // The pattern is a fixed literal compiled by the id-value regex test.
    Regex::new(r"\Aid[ \t]*:([ \t][^\n\r\x{0085}\x{2028}\x{2029}]*)?\z")
        .expect("ID_VALUE_LINE regex")
});

/// The rule-naming case-9 refusal message: operators must learn what to change.
// The separator is U+2014 written as an escape: the bytes reach users through the create-proposal refusal and
// the persisted adoption issue, so they must equal Kotlin's.
const NOT_A_MAPPING_MESSAGE: &str = concat!(
    "frontmatter keys and values must be plain unquoted scalars \u{2014} quoted, flow, anchor/alias, tag, ",
    "and block-scalar syntax is not supported for in-place id insertion",
);

impl Default for FrontmatterPatcher {
    /// A patcher with the default 64 KiB sanity bound: Kotlin's `FrontmatterPatcher()`.
    fn default() -> Self {
        Self::new(DEFAULT_MAX_BLOCK_BYTES)
    }
}

impl FrontmatterPatcher {
    /// A patcher whose case-10 sanity bound is `max_block_bytes`: Kotlin's `FrontmatterPatcher(maxBlockBytes)`.
    // The JVM server accepts a negative bound and refuses every block; `usize` excludes that unused input.
    // Existing callers use the default or a small positive test bound.
    pub fn new(max_block_bytes: usize) -> Self {
        Self { max_block_bytes }
    }

    /// Patches `original` to carry `id` as its frontmatter `id`, per the case table and evaluation order.
    /// Pure function: no I/O, `original` is never mutated.
    pub fn patch(&self, original: &[u8], id: PageId) -> PatchResult {
        match FrontmatterBlock::detect(original) {
            Detection::Present(block) => self.patch_present(original, block, id),
            Detection::Absent(absent) => {
                self.insert(original, absent.bom_length, &new_block(original, id), id)
            }
        }
    }

    /// Cases 1, 4, 5, 8, 9 and 10: a block exists; run the frozen checks in order, then insert as the first
    /// line.
    fn patch_present(&self, original: &[u8], block: Present, id: PageId) -> PatchResult {
        let inner = &original[block.inner_start..block.inner_end];

        // Case 8, invalid_encoding: the block region must decode as strict UTF-8. Per the frozen order, the
        // encoding check precedes the size bound (a block that is both oversized and malformed reports
        // invalid_encoding).
        let Some(inner_text) = strict_utf8(inner) else {
            return PatchResult::Refused {
                reason: RefusalReason::InvalidEncoding,
                message: "frontmatter block is not valid UTF-8".to_owned(),
            };
        };
        if inner.len() > self.max_block_bytes {
            PatchResult::Refused {
                reason: RefusalReason::BlockTooLarge,
                message: format!(
                    "frontmatter block exceeds the {}-byte sanity bound",
                    self.max_block_bytes
                ),
            }
        } else if !is_block_mapping(inner_text) {
            PatchResult::Refused {
                reason: RefusalReason::NotAMapping,
                message: NOT_A_MAPPING_MESSAGE.to_owned(),
            }
        } else if has_id_key(inner_text) {
            PatchResult::AlreadyPresent
        } else {
            let eol = opener_terminator(original, block);
            self.insert(original, block.inner_start, &id_line(id, eol), id)
        }
    }

    /// Computes the single-point insertion at `offset`, runs the case-11 post-extraction invariant on the
    /// result, and returns [`PatchResult::Patched`] only if the backstop holds. The insertion offset is the
    /// one `k` from the byte-fidelity guarantee: cases 1 and 4 insert at the block's inner start, cases 2 and
    /// 3 at the post-BOM offset.
    fn insert(&self, original: &[u8], offset: usize, insertion: &[u8], id: PageId) -> PatchResult {
        let output = [&original[..offset], insertion, &original[offset..]].concat();
        if self.post_check_holds(original, &output, id) {
            PatchResult::Patched { bytes: output }
        } else {
            PatchResult::Refused {
                reason: RefusalReason::PostCheckFailed,
                message: "post-patch re-extraction invariant failed; nothing written".to_owned(),
            }
        }
    }

    /// Reads the raw value of the column-0 `id` key in `original`'s frontmatter block, or `None` when there
    /// is no block or no such key exists. This is the patcher's own case-5 line grammar (the single
    /// id-detection grammar in the tree), exposed for adoption, which feeds the value through the id shape
    /// gate itself.
    ///
    /// **Lenient decode (the raw round-trip law).** The block is decoded with the SAME lenient UTF-8 the
    /// reader uses for an indexed page's markdown: invalid sequences become U+FFFD, never a refusal. This is
    /// deliberately NOT the strict decode the [`patch`](Self::patch) and
    /// [`post_check_holds`](Self::post_check_holds) paths run (case-8 `invalid_encoding` stays frozen): an
    /// `id:` line that is itself clean ASCII must still be read out of a file whose block carries
    /// leniently-accepted invalid bytes elsewhere. Otherwise the `PUT` id-tamper check would re-create the
    /// strict-versus-lenient asymmetry that raw transport exists to eliminate (a file the reader serves but no
    /// `PUT` could ever match). A column-0 `id:` line is pure ASCII by the grammar below, so leniency widens
    /// what is readable without ever altering an id's text.
    ///
    /// The colon must terminate like a mapping colon: an `id:value` line (no space after the colon) is a
    /// plain scalar a YAML parser cannot read an id from, so it is never honored as identity, the same
    /// reasoning that makes the evaluation order refuse it rather than report [`PatchResult::AlreadyPresent`].
    #[must_use = "the extracted identity must be checked by the caller"]
    pub fn read_id_value(&self, original: &[u8]) -> Option<String> {
        let Detection::Present(detection) = FrontmatterBlock::detect(original) else {
            return None;
        };
        // Kotlin `String(bytes, Charsets.UTF_8)`, the same call as `decodeToString`.
        let inner_text =
            compat::decode_to_string(&original[detection.inner_start..detection.inner_end]);
        // Lines also end at bare CR, matching the JVM server. No CR remains within a line, so the subsequent
        // CR trim is redundant but preserved.
        compat::lines(&inner_text)
            .find(|line| is_id_value_line(line.trim_end_matches('\r')))
            // Use the JVM whitespace set for compatibility.
            .map(|line| compat::trim(substring_after_colon(line)).to_owned())
    }

    /// Case 11: re-run the shared detector and the id extraction over the OUTPUT and require (1) a valid
    /// block is still found; (2) the extracted id equals the inserted UUID text exactly; (3) the body after
    /// the block is byte-identical to the input body. The backstop, not the fix.
    ///
    /// Public (Kotlin `internal`) so the case-11 test can feed a deliberately corrupt output (the "injected
    /// faulty insertion" the contract mandates): a correct patcher never trips this organically, so the only
    /// honest way to exercise the refusal is to hand it a damaged output directly.
    #[must_use]
    pub fn post_check_holds(&self, input: &[u8], output: &[u8], id: PageId) -> bool {
        let Detection::Present(detection) = FrontmatterBlock::detect(output) else {
            return false;
        };
        let Some(inner_text) = strict_utf8(&output[detection.inner_start..detection.inner_end])
        else {
            return false;
        };
        if extract_id(inner_text) != Some(id.value().as_str()) {
            return false;
        }

        // The body after the output block must equal the input body (case 1: the input bytes after the input
        // block; cases 2 to 4: the input bytes after the BOM, if any).
        let output_body = &output[detection.body_start..];
        let input_body = &input[input_body_start(input)..];
        output_body == input_body
    }
}

/// The input offset the output body must match: the input block's body start, or the post-BOM offset.
fn input_body_start(input: &[u8]) -> usize {
    // Kotlin matches Present to `bodyStart` and Absent to `bomLength`; `Detection::body_start` is both.
    FrontmatterBlock::detect(input).body_start()
}

/// Case-9 strictest-subset mapping check: the block is a top-level block mapping iff its first content line
/// is a column-0 key, EVERY column-0 content line is an unquoted-simple-key line ([`is_simple_key_line`]),
/// and every space-indented continuation run is provably the nested block of the key line directly above it
/// ([`continuation_run_allowed`]). Blank lines and full-line `#` comments (at any indentation; YAML allows
/// both anywhere) never gate; a genuinely content-free block (case 4) accepts vacuously: the `id:` line
/// becomes the first.
///
/// **Blank is ASCII-blank**: empty or all `' '`/`'\t'`, nothing wider. A Unicode-whitespace-only line
/// (U+2000, U+00A0, U+3000, ...) is CONTENT a real parser chokes on, so it must survive the filter and refuse
/// below; a Unicode-aware blank test once dropped it here.
///
/// **One line model**: this grammar breaks lines at CR and LF only, but YAML 1.1 parsers also break at NEL,
/// LS and PS, silently shifting the structure out from under the byte-offset splice; any occurrence of those
/// anywhere in the block refuses outright.
///
/// **Only `' '` indents**: a TAB never legally indents YAML (the parser rejects a tab in indentation
/// position outright), so a `\t`-led line makes the block not provably a mapping, and it refuses. A line led
/// by any other character (Unicode whitespace like U+2000 or U+3000 included) reaches [`is_simple_key_line`],
/// whose own whitespace check on the first character then refuses it.
///
/// The first-line rule closes a hole the differential oracle found: a continuation run BEFORE the first key
/// (` indented` then `title: x`) is an indented root scalar a real parser rejects against the column-0 key
/// that follows, so inserting `id:` above it corrupts the document. It subsumes the earlier anchoring rule
/// (` indented scalar` alone is an indented plain SCALAR, not a mapping).
#[must_use]
fn is_block_mapping(inner_text: &str) -> bool {
    // Split on CR/LF. Blank filtering uses only ASCII space and tab; comment filtering removes leading spaces
    // only, so a tab followed by `#` is content.
    let lines: Vec<&str> = compat::lines(inner_text)
        .filter(|line| line.chars().any(|c| c != ' ' && c != '\t'))
        .filter(|line| !line.trim_start_matches(' ').starts_with('#'))
        .collect();
    let key_indices: Vec<usize> = (0..lines.len())
        .filter(|&i| !lines[i].starts_with(' '))
        .collect();
    // The order of these checks is Kotlin's `when` order: a comment-only block holding a YAML 1.1 break, or a
    // block whose only content is a tab-led line, must refuse before the empty block accepts.
    if inner_text.contains(YAML_1_1_EXTRA_BREAKS) || lines.iter().any(|line| line.starts_with('\t'))
    {
        return false;
    }
    let Some(first) = lines.first() else {
        return true;
    };
    if first.starts_with(' ') || !key_indices.iter().all(|&i| is_simple_key_line(lines[i])) {
        return false;
    }
    key_indices.iter().enumerate().all(|(ordinal, &key_index)| {
        let run_end = key_indices.get(ordinal + 1).copied().unwrap_or(lines.len());
        continuation_run_allowed(lines[key_index], &lines[key_index + 1..run_end])
    })
}

/// Whether `key_line` may carry the space-indented continuation `run` that follows it. Each rule mirrors a
/// YAML hard error the differential oracle surfaced; refusing more than a real parser would (plain-scalar
/// folding under `key: value`, block scalars under `key: |`) stays safe and relaxable under the asymmetric
/// freeze:
///
///  - **only a value-less key opens a nested block**: under `key: value` the value is already a scalar, and
///    an indented `nested: w` after it is YAML's "mapping values are not allowed here";
///  - **one indent**: a run varying its indentation mixes plain-scalar continuation with nested structure
///    (`key:` + `␣cont` + `␣␣nested: v`), which no single YAML node can be;
///  - **one shape**: a nested block is ONE node, so every run line must read as the same
///    [`ContinuationShape`]: a mapping entry and a sequence entry cannot share a block.
#[must_use]
fn continuation_run_allowed(key_line: &str, run: &[&str]) -> bool {
    if run.is_empty() {
        return true;
    }
    // Use the JVM whitespace set for compatibility.
    if !compat::is_blank(substring_after_colon(before_inline_comment(key_line))) {
        return false;
    }
    // Leading ASCII spaces each occupy one UTF-16 unit and one byte, so the count is also the content byte offset.
    let indents: Vec<usize> = run
        .iter()
        .map(|line| line.len() - line.trim_start_matches(' ').len())
        .collect();
    // The run is non-empty; distinct indentation counts only test whether an indent differs from the first.
    if indents.iter().any(|&indent| indent != indents[0]) {
        return false;
    }
    let shapes: Vec<Option<ContinuationShape>> = run
        .iter()
        .map(|line| continuation_shape(&line[indents[0]..]))
        .collect();
    // Only equality of the node shapes matters; their iteration order is unobserved.
    !shapes.contains(&None) && shapes.iter().all(|&shape| shape == shapes[0])
}

/// The single node kind `content` (a continuation line, indentation stripped) provably reads as, or `None`
/// when there is none: an indicator-led line, a scalar carrying a mapping colon, or a tab still sitting in
/// indentation position prove nothing and refuse the block.
#[must_use = "an unrecognized continuation must refuse the block"]
fn continuation_shape(content: &str) -> Option<ContinuationShape> {
    if is_simple_key_line(content) {
        return Some(ContinuationShape::MappingEntry);
    }
    if is_sequence_entry(content) {
        return Some(ContinuationShape::SequenceEntry);
    }
    let first = content.chars().next()?;
    let plain = !compat::is_whitespace(first)
        && !is_indicator(first)
        && has_no_mapping_colon(before_inline_comment(content));
    plain.then_some(ContinuationShape::PlainScalar)
}

/// Whether `content` is provably a single-node sequence entry: a bare `-` (a null item, exactly what the
/// reference parser reads), or `- ` followed by a plain scalar or one simple `key: plainvalue` pair. An item
/// opening anything else (`- [x`, `- "x`, `- *a`, `- !x`) hands the block to a construct this grammar does
/// not model: the sequence twin of the value rule in [`is_simple_key_line`], and the same refusal.
#[must_use]
fn is_sequence_entry(content: &str) -> bool {
    if content == "-" {
        return true;
    }
    // The sequence prefix is two ASCII characters, so skipping it removes two bytes.
    let Some(rest) = content.strip_prefix("- ") else {
        return false;
    };
    // Strip only ASCII space and tab, as in the JVM server.
    let item = rest.trim_start_matches([' ', '\t']);
    // An empty item is plain, so `is_simple_key_line` only ever sees a non-empty one.
    is_plain_scalar(item) || is_simple_key_line(item)
}

/// The single frozen acceptance pattern: an unquoted simple key anchored at column 0. The first character
/// is neither whitespace nor any YAML indicator (`- ? : , [ ] { } # & * ! | > ' " % @` `` ` ``), the key
/// contains no colon, the colon is terminated by whitespace or end-of-line, and the value is a plain scalar
/// or absent ([`is_plain_scalar`]). There is deliberately no second pattern: quoted keys, complex keys,
/// anchors and aliases, tags, block scalars, directives, flow collections, and `key:value` (no space after
/// the colon) all refuse via this gate.
///
/// The value rule was found twice over, by the oracle and by review: `k: v: w` is YAML's "mapping values are
/// not allowed here" error, not a mapping entry, and a value that OPENS a non-plain node (`title:
/// "unterminated`, `tags: [a, b`, `r: *a`, `s: |`) hands the rest of the document to a construct this grammar
/// does not model, so only a PLAIN value proves a mapping entry. `url: http://x` (extra colons never
/// whitespace-terminated) and `order: -1` stay accepted.
#[must_use]
fn is_simple_key_line(line: &str) -> bool {
    let Some(first) = line.chars().next() else {
        return false;
    };
    if compat::is_whitespace(first) || is_indicator(first) {
        return false;
    }
    // Strip any YAML inline comment first: it begins at the first `#` preceded by whitespace, so a `:` living
    // inside the comment (e.g. `just text # why: because`) must not be read as a mapping colon. A non-comment
    // `#` (e.g. `title: foo#bar`) is not preceded by whitespace and survives.
    let content = before_inline_comment(line);
    // The first colon is the mapping colon (so the key itself contains none); it must terminate.
    // This local byte offset identifies the same ASCII colon as the JVM UTF-16 index.
    let Some(colon) = content.find(':') else {
        return false;
    };
    is_mapping_colon_at(content, colon) && is_plain_scalar(&content[colon + 1..])
}

/// Whether `content` provably reads as a PLAIN scalar, or is empty once its inline comment and leading ASCII
/// separation are stripped: the value-less form (the only one that may open a nested block). The first
/// character must be plain-legal per YAML's `ns-plain-first`: not an indicator, except `-` `?` `:`
/// immediately followed by a non-space (`order: -1`, `?x`, `:8080` stay plain, while `- item` and a lone `-`
/// are "sequence entries are not allowed here"). Everything non-plain (quoted, flow, anchor or alias, tag,
/// block scalar) refuses: there is deliberately no tokenizer for quote termination or flow nesting (ADR
/// 0001), so the whole class refuses, well-formed (`k: "quoted"`) and unterminated (`k: "untermin`) alike.
/// Finally, a plain scalar carries no mapping colon ([`has_no_mapping_colon`], the `k: v: w` rule).
#[must_use]
fn is_plain_scalar(content: &str) -> bool {
    // Strip only ASCII space and tab, as in the JVM server.
    let scalar = before_inline_comment(content).trim_start_matches([' ', '\t']);
    let mut chars = scalar.chars();
    let Some(first) = chars.next() else {
        return true;
    };
    // After an ASCII first character, the next byte is space or tab exactly when the next UTF-16 unit is.
    // This preserves the JVM plain-scalar check without indexing UTF-16 units.
    let plain_first = !is_indicator(first)
        || (PLAIN_FIRST_EXEMPT.contains(first)
            && chars
                .next()
                .is_some_and(|second| second != ' ' && second != '\t'));
    plain_first && has_no_mapping_colon(scalar)
}

/// A `:` is a MAPPING colon only when terminated by space, tab, or end-of-line.
// The colon is ASCII. Its next byte is space or tab exactly when its next character is: no UTF-8 multi-byte
// sequence contains a byte below 0x80. It is the final character in both byte and UTF-16 indexing at once.
#[must_use]
fn is_mapping_colon_at(content: &str, index: usize) -> bool {
    matches!(content.as_bytes().get(index + 1), None | Some(b' ' | b'\t'))
}

/// Whether `content` carries no mapping colon: what separates a plain scalar (`http://x`) from `b: c`.
#[must_use]
fn has_no_mapping_colon(content: &str) -> bool {
    !content
        .match_indices(':')
        .any(|(index, _)| is_mapping_colon_at(content, index))
}

/// `line` truncated at its YAML inline comment (a `#` at line start or preceded by whitespace), or whole if
/// none.
// `#`, space and tab are ASCII, so byte and UTF-16 searches find the same first qualifying `#`,
// and the cut is on a character boundary.
fn before_inline_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let hash = (0..bytes.len())
        .find(|&i| bytes[i] == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t'));
    hash.map_or(line, |hash| &line[..hash])
}

/// Case 5: a column-0 `id` key, `^id[ \t]*:` (quoted `id` keys never reach here; case 9 refuses first).
#[must_use]
fn has_id_key(inner_text: &str) -> bool {
    compat::lines(inner_text).any(is_id_key_line)
}

/// Extracts the value of the column-0 `id` key for the post-check (case 11). Mirrors the simple-key grammar:
/// the first column-0 `id:` line wins; the value is everything after the colon, trimmed.
#[must_use = "the extracted identity must be checked against the inserted id"]
fn extract_id(inner_text: &str) -> Option<&str> {
    // Split at CR/LF and trim the value with the JVM whitespace set for compatibility.
    compat::lines(inner_text)
        .find(|line| is_id_key_line(line))
        .map(|line| compat::trim(substring_after_colon(line)))
}

#[must_use]
fn is_id_key_line(line: &str) -> bool {
    ID_KEY_LINE.is_match(line)
}

// `read_id_value` runs no mapping check, so Java line terminators must refuse here too.
#[must_use]
fn is_id_value_line(line: &str) -> bool {
    ID_VALUE_LINE.is_match(line)
}

/// Kotlin `substringAfter(':')`: the text after the first colon, or the whole text when there is none.
fn substring_after_colon(text: &str) -> &str {
    text.split_once(':').map_or(text, |(_, after)| after)
}

#[must_use]
fn is_indicator(c: char) -> bool {
    INDICATOR_CHARS.contains(c)
}

/// Case 2 and 3: a complete block, `---{EOL}id: ...{EOL}---{EOL}`. EOL is the file's first terminator (`\n`
/// if none).
fn new_block(original: &[u8], id: PageId) -> Vec<u8> {
    let eol = first_line_terminator(original);
    // The delimiter is ASCII, so UTF-8 and US-ASCII produce identical bytes.
    [b"---".as_slice(), eol, &id_line(id, eol), b"---", eol].concat()
}

/// The inserted mapping line: `id: ` + the 36-byte canonical UUID + the terminator. All ASCII.
fn id_line(id: PageId, eol: &[u8]) -> Vec<u8> {
    // The canonical UUID is lowercase hex and hyphens, so UTF-8 and US-ASCII produce identical bytes.
    [format!("id: {}", id.value()).as_bytes(), eol].concat()
}

/// Case-1 `{EOL}` rule: copy the terminator of the opening `---` line (the line immediately before the
/// insertion point). The opener spans `bom_length..inner_start`; its terminator is the trailing CR/LF run.
fn opener_terminator(original: &[u8], block: Present) -> &[u8] {
    terminator_of(original, block.bom_length, block.inner_start)
}

/// Case-2 `{EOL}` rule: copy the file's FIRST line terminator; a file with no terminator at all uses `\n`
/// (case 3, the empty file, falls here too). The first line spans from the post-BOM offset to its
/// terminator.
fn first_line_terminator(original: &[u8]) -> &[u8] {
    let from = FrontmatterBlock::detect(original).bom_length();
    let content_end = original[from..]
        .iter()
        .position(|&b| b == LF || b == CR)
        .map_or(original.len(), |at| from + at);
    terminator_of(original, from, line_end_after(original, content_end))
}

/// The CR/LF run at the end of `start..line_end`, or `\n` when there is none (EOF without a terminator).
fn terminator_of(original: &[u8], start: usize, line_end: usize) -> &[u8] {
    // Walk back over a trailing LF then CR (covers \n, \r, \r\n) without crossing the line content.
    // Check before decrementing so a terminator at the start cannot underflow `usize`.
    let mut term_start = line_end;
    if term_start > start && original[term_start - 1] == LF {
        term_start -= 1;
    }
    if term_start > start && original[term_start - 1] == CR {
        term_start -= 1;
    }
    let terminator = &original[term_start..line_end];
    if terminator.is_empty() {
        b"\n"
    } else {
        terminator
    }
}

/// Given an index sitting on the first CR/LF (or at EOF), returns the offset just past the full terminator.
fn line_end_after(original: &[u8], content_end: usize) -> usize {
    let mut i = content_end;
    if original.get(i) == Some(&CR) {
        i += 1;
    }
    if original.get(i) == Some(&LF) {
        i += 1;
    }
    i
}

/// Strict UTF-8 decode (the JDK decoder with REPORT on malformed and unmappable input), or `None`; never
/// emits U+FFFD.
// The Rust and JVM strict UTF-8 decoders both reject overlong forms, encoded surrogates, values above U+10FFFF
// and truncated sequences, and preserve a BOM as U+FEFF. Checked against JDK 25 over every byte string of one
// to three bytes and a four-byte boundary set. Decode errors become `None` locally and never escape.
#[must_use = "invalid UTF-8 must refuse the block"]
fn strict_utf8(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok()
}

#[cfg(test)]
use crate::regex_oracle;

#[cfg(test)]
mod tests {
    #[test]
    fn empty_lines_have_no_mapping_or_continuation_shape() {
        assert!(!is_simple_key_line(""));
        assert_eq!(continuation_shape(""), None);
        assert!(is_block_mapping("\n \n\t\n  # comment\n"));
        assert!(is_sequence_entry("- "));
    }

    #[test]
    fn jvm_regex_id_key() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/frontmatter-regex.tsv"
            )),
            "ID_KEY_LINE",
            2377,
            |text| is_id_key_line(text).then(Vec::new),
        );
    }

    #[test]
    fn jvm_regex_id_value() {
        regex_oracle::assert_cases(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/regex/frontmatter-regex.tsv"
            )),
            "ID_VALUE_LINE",
            2377,
            |text| {
                is_id_value_line(text).then(|| {
                    ID_VALUE_LINE
                        .captures(text)
                        .expect("id value captures")
                        .iter()
                        .skip(1)
                        .map(|value| value.map(|value| value.as_str().to_owned()))
                        .collect()
                })
            },
        );
    }

    use super::*;
    use proptest::prelude::*;

    const ID_TEXT: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    fn id() -> PageId {
        PageId::require(ID_TEXT).unwrap()
    }

    fn patcher() -> FrontmatterPatcher {
        FrontmatterPatcher::default()
    }

    /// Kotlin `shouldBeInstanceOf<PatchResult.Patched>()`, returning its bytes.
    fn patched(result: PatchResult) -> Vec<u8> {
        match result {
            PatchResult::Patched { bytes } => bytes,
            other => panic!("expected Patched, got {other:?}"),
        }
    }

    /// Kotlin `shouldBeInstanceOf<PatchResult.Refused>()`, returning its reason and message.
    fn refused(result: PatchResult) -> (RefusalReason, String) {
        match result {
            PatchResult::Refused { reason, message } => (reason, message),
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    /// The length of the longest common byte prefix of `a` and `b`: the insertion offset `k`.
    fn common_prefix_length(a: &[u8], b: &[u8]) -> usize {
        a.iter().zip(b).take_while(|(x, y)| x == y).count()
    }

    #[test]
    fn case_10_a_block_over_the_sanity_bound_is_refused_block_too_large() {
        // A tiny bound makes the case testable without a giant committed fixture.
        let tight_patcher = FrontmatterPatcher::new(8);
        let input = b"---\ntitle: a long enough value\n---\nbody\n";
        let (reason, _) = refused(tight_patcher.patch(input, id()));
        assert_eq!(reason, RefusalReason::BlockTooLarge);
    }

    #[test]
    fn case_10_a_block_over_the_default_64_kib_bound_is_refused_block_too_large() {
        // Exercise the default-constructed patcher's own bound (no committed >64 KiB fixture): build an
        // in-memory block whose inner region exceeds the default with a single long value.
        let oversized = "x".repeat(64 * 1024 + 1);
        let input = format!("---\ntitle: {oversized}\n---\nbody\n");
        let (reason, _) = refused(patcher().patch(input.as_bytes(), id()));
        assert_eq!(reason, RefusalReason::BlockTooLarge);
    }

    #[test]
    fn case_9_the_refusal_message_names_the_violated_rule_a3_actionable_output() {
        let input = b"---\n'quoted': value\n---\nbody\n";
        let (reason, message) = refused(patcher().patch(input, id()));
        assert_eq!(reason, RefusalReason::NotAMapping);
        assert!(message.contains("plain unquoted scalars"), "{message}");
    }

    #[test]
    fn case_11_an_injected_faulty_insertion_is_caught_by_the_post_extraction_backstop() {
        // The "injected faulty insertion" the contract mandates: a correct patcher never produces an output
        // that fails the post-check, so hand post_check_holds a deliberately damaged output.
        let patcher = patcher();
        let id = id();
        let input = b"---\ntitle: x\n---\nbody\n";

        // (a) the inserted id text does not match -> fail.
        let wrong_id = b"---\nid: ffffffff-ffff-7fff-bfff-ffffffffffff\ntitle: x\n---\nbody\n";
        assert!(!patcher.post_check_holds(input, wrong_id, id));

        // (b) the body was mutated -> fail.
        let mutated_body = format!("---\nid: {}\ntitle: x\n---\nMUTATED body\n", id.value());
        assert!(!patcher.post_check_holds(input, mutated_body.as_bytes(), id));

        // (c) the block was destroyed -> fail.
        assert!(!patcher.post_check_holds(input, b"no frontmatter at all\n", id));

        // The honest correct output passes the same backstop.
        let good = format!("---\nid: {}\ntitle: x\n---\nbody\n", id.value());
        assert!(patcher.post_check_holds(input, good.as_bytes(), id));
    }

    #[test]
    fn idempotence_patch_patch_x_inserts_exactly_once() {
        let input = b"---\ntitle: x\n---\nbody\n";
        let once = patched(patcher().patch(input, id()));
        // Re-patching the already-id'd output is a no-op.
        assert_eq!(patcher().patch(&once, id()), PatchResult::AlreadyPresent);
    }

    fn assert_single_point_insertion(
        key_val: &str,
        body: &str,
    ) -> proptest::test_runner::TestCaseResult {
        // The generator is printable ASCII, so this filter matches isLetterOrDigit on its inputs.
        let filtered: String = key_val
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect();
        // Keep empty strings and `id` from producing a missing key or an AlreadyPresent result.
        let safe_key = if filtered.is_empty() || filtered == "id" {
            "title"
        } else {
            &filtered
        };
        let safe_body: String = body.chars().filter(|&c| c != '-' && c != '\r').collect();
        let input = format!("---\n{safe_key}: value\n---\n{safe_body}").into_bytes();

        let id = id();
        let output = patched(patcher().patch(&input, id));
        // Locate the insertion by the common prefix, then verify that removing it recovers all input bytes.
        let k = common_prefix_length(&input, &output);
        let tail = output.len() - input.len();
        prop_assert_eq!(&output[..k], &input[..k]);
        prop_assert_eq!(&output[k + tail..], &input[k..]);
        prop_assert!(compat::decode_to_string(&output[k..k + tail]).contains(&id.value()));
        prop_assert!(patcher().post_check_holds(&input, &output, id));
        Ok(())
    }

    proptest! {
        // Kotlin's `checkAll(200, ...)` sets no seed, so neither does this; the failure file is off so a
        // counterexample is not written into the crate.
        #![proptest_config(ProptestConfig {
            cases: 200,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        /// Kotlin `Arb.string(0, 20)` and `Arb.string(0, 40)`: Kotest 6.2.5's default codepoints are
        /// `printableAscii`, U+0020 to U+007E.
        #[test]
        fn property_every_patched_output_is_a_pure_single_point_insertion_satisfying_the_post_check(
            key_val in "[ -~]{0,20}",
            body in "[ -~]{0,40}",
        ) {
            assert_single_point_insertion(&key_val, &body)?;
        }
    }

    #[test]
    fn the_insertion_property_holds_at_the_string_generator_boundaries() {
        // Kotest's string edge sampler chooses the minimum length or one above it, using a printable ASCII codepoint.
        assert_single_point_insertion("", "").unwrap();
        for ch in ' '..='~' {
            let edge = ch.to_string();
            assert_single_point_insertion(&edge, "").unwrap();
            assert_single_point_insertion("", &edge).unwrap();
        }
        assert_single_point_insertion(&"k".repeat(20), &"b".repeat(40)).unwrap();
    }

    #[test]
    fn differential_oracle_every_patched_block_is_a_real_top_level_yaml_mapping_spliced_intact() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/frontmatter-patcher/patcher-oracle.tsv"
        ));
        // SnakeYAML checked the mapping and all retained pairs on the JVM before these outputs were frozen.
        // The refusal rows also catch a port that starts accepting a block outside the vetted set.
        let mut distinct = 0;
        let mut generated = 0;
        for row in corpus.split_terminator('\n').skip(1) {
            distinct += 1;
            let mut fields = row.split('\t');
            generated += fields.next().unwrap().parse::<usize>().unwrap();
            let inner = base16ct::lower::decode_vec(fields.next().unwrap()).unwrap();
            let document = [b"---\n".as_slice(), &inner, b"\n---\nbody\n"].concat();
            let actual = patcher().patch(&document, id());
            match (fields.next().unwrap(), actual) {
                ("Patched", PatchResult::Patched { bytes }) => {
                    let expected = base16ct::lower::decode_vec(fields.next().unwrap()).unwrap();
                    assert_eq!(bytes, expected, "oracle row {distinct}: {row}");
                }
                ("AlreadyPresent", PatchResult::AlreadyPresent) => {}
                (
                    "NOT_A_MAPPING",
                    PatchResult::Refused {
                        reason: RefusalReason::NotAMapping,
                        ..
                    },
                ) => {}
                (expected, actual) => {
                    panic!("oracle row {distinct}: expected {expected}, got {actual:?}: {row}")
                }
            }
            assert_eq!(fields.next(), None, "oracle row {distinct}: {row}");
        }
        assert_eq!(distinct, 4_981);
        assert_eq!(generated, 6_000);
    }

    #[test]
    fn read_id_value_reads_the_column_0_id_keys_raw_value() {
        let id = id();
        let with_id = format!("---\nid: {}\ntitle: x\n---\nbody\n", id.value());
        assert_eq!(
            patcher().read_id_value(with_id.as_bytes()),
            Some(id.value())
        );
        // Raw means raw: validity is the id resolver's concern, not the reader's.
        assert_eq!(
            patcher()
                .read_id_value(b"---\nid: not-a-uuid\n---\n")
                .as_deref(),
            Some("not-a-uuid")
        );
        let crlf = format!("---\r\nid: {}\r\n---\r\n", id.value());
        assert_eq!(patcher().read_id_value(crlf.as_bytes()), Some(id.value()));
    }

    #[test]
    fn read_id_value_never_honors_id_value_a_plain_scalar_no_yaml_parser_reads_an_id_from() {
        let input = format!("---\nid:{}\n---\nbody\n", id().value());
        assert_eq!(patcher().read_id_value(input.as_bytes()), None);
    }

    #[test]
    fn read_id_value_is_null_without_a_block_without_an_id_key_or_with_no_id_line_in_an_invalid_utf_8_block()
     {
        assert_eq!(patcher().read_id_value(b"just a body\n"), None);
        assert_eq!(patcher().read_id_value(b"---\ntitle: x\n---\nbody\n"), None);
        assert_eq!(patcher().read_id_value(b"---\nno closer"), None);
        // A block carrying invalid UTF-8 but NO id line still reads null: there is simply no id key.
        let invalid_utf8_no_id = [b"---\n".as_slice(), &[0xFF, 0xFE, b'\n'], b"---\n"].concat();
        assert_eq!(patcher().read_id_value(&invalid_utf8_no_id), None);
    }

    // The raw round-trip law: the reader is lenient, so read_id_value must read a clean ASCII id line out of a
    // block that ALSO carries leniently-accepted invalid bytes elsewhere, never a strict-decode None that
    // would make such a file impossible to PUT.
    #[test]
    fn read_id_value_reads_a_clean_id_line_from_an_otherwise_invalid_utf_8_block_lenient_matching_the_reader()
     {
        let id = id();
        let head = format!("---\nid: {}\ndesc: ", id.value());
        let with_id = [head.as_bytes(), &[0xFF, 0xFE], b"\n---\nbody\n"].concat();
        assert_eq!(patcher().read_id_value(&with_id), Some(id.value()));
    }

    // ---- The byte-pair golden suite, read in place from the Kotlin test resources ----------------------

    // Each `.out` here is permanently frozen: an accepted input and its insertion can never change. A
    // `.refused` case may LATER become an acceptance via a documented relaxation (never the reverse), so a
    // future revision adding a `.out` for a today-refused case is legal; flipping an `.out` is not.

    fn golden(file: &str) -> Vec<u8> {
        let path = format!("{}/{file}", golden_dir());
        std::fs::read(&path).unwrap_or_else(|error| panic!("missing golden {path}: {error}"))
    }

    fn golden_dir() -> String {
        format!(
            "{}/../../../server/src/test/resources/golden/patcher",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn input_of(case: &str) -> Vec<u8> {
        golden(&format!("{case}.in"))
    }

    /// Kotlin `RefusalReason.valueOf(name)`, which throws on an unknown name.
    fn refusal_reason_value_of(name: &str) -> RefusalReason {
        match name {
            "INVALID_ENCODING" => RefusalReason::InvalidEncoding,
            "BLOCK_TOO_LARGE" => RefusalReason::BlockTooLarge,
            "NOT_A_MAPPING" => RefusalReason::NotAMapping,
            "POST_CHECK_FAILED" => RefusalReason::PostCheckFailed,
            _ => panic!("No enum constant RefusalReason.{name}"),
        }
    }

    /// Kotlin context "Patched byte-pairs (.in/.out) are byte-identical to the golden".
    fn assert_golden_patched(case: &str) {
        let result = patched(patcher().patch(&input_of(case), id()));
        assert_eq!(result, golden(&format!("{case}.out")), "{case}");
    }

    /// Kotlin context "AlreadyPresent cases return input-identical bytes (idempotent)".
    fn assert_golden_already_present(case: &str) {
        let input = input_of(case);
        assert_eq!(
            patcher().patch(&input, id()),
            PatchResult::AlreadyPresent,
            "{case}"
        );
        // Idempotence: patching twice still inserts nothing (the contract's patch(patch(x))).
        assert_eq!(
            patcher().patch(&input, id()),
            PatchResult::AlreadyPresent,
            "{case}"
        );
    }

    /// Kotlin context "Refused cases carry the frozen reason named in the golden". `named` is the reason the
    /// Kotlin test name carries (read from the same file), so the Rust test name cannot drift from it.
    fn assert_golden_refused(case: &str, named: &str) {
        // Kotlin `File.readText().trim()`: a lenient UTF-8 decode, then the JDK whitespace trim.
        let text = compat::decode_to_string(&golden(&format!("{case}.refused")));
        let name = compat::trim(&text);
        assert_eq!(name, named, "{case}");
        let expected = refusal_reason_value_of(name);
        let (reason, message) = refused(patcher().patch(&input_of(case), id()));
        assert_eq!(reason, expected, "{case}");
        // Every refusal carries a non-empty rule-naming message (the actionable-output requirement).
        assert!(!compat::is_blank(&message), "{case}");
    }

    /// One test per fixture, named as Kotest names the generated test. Kotlin enumerates the fixture
    /// directory; `the_golden_fixture_directory_holds_exactly_the_ported_cases` keeps this list equal to it.
    macro_rules! golden_tests {
        ($($name:ident => $check:ident($case:literal $(, $reason:literal)?);)*) => {
            $(
                #[test]
                fn $name() {
                    $check($case $(, $reason)?);
                }
            )*

            const PORTED_GOLDEN_CASES: &[(&str, &str)] = &[$(($case, stringify!($check))),*];
        };
    }

    golden_tests! {
        case_mixed_eol_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case-mixed-eol");
        case_no_trailing_newline_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case-no-trailing-newline");
        case01_insert_first_line_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case01-insert-first-line");
        case02_no_frontmatter_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case02-no-frontmatter");
        case02b_unclosed_opener_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case02b-unclosed-opener");
        case03_empty_file_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case03-empty-file");
        case04_empty_block_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case04-empty-block");
        case06_crlf_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case06-crlf");
        case07_bom_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case07-bom");
        case09aa_negative_number_accepted_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case09aa-negative-number-accepted");
        case09n_inline_comment_accepted_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case09n-inline-comment-accepted");
        case09v_nested_block_accepted_single_point_insertion_matches_the_golden_bytes =>
            assert_golden_patched("case09v-nested-block-accepted");

        case05_already_present_already_present_no_op =>
            assert_golden_already_present("case05-already-present");

        case08_invalid_encoding_refused_invalid_encoding =>
            assert_golden_refused("case08-invalid-encoding", "INVALID_ENCODING");
        case09a_sequence_refused_not_a_mapping =>
            assert_golden_refused("case09a-sequence", "NOT_A_MAPPING");
        case09b_bare_scalar_refused_not_a_mapping =>
            assert_golden_refused("case09b-bare-scalar", "NOT_A_MAPPING");
        case09c_quoted_key_refused_not_a_mapping =>
            assert_golden_refused("case09c-quoted-key", "NOT_A_MAPPING");
        case09d_escape_quote_refused_not_a_mapping =>
            assert_golden_refused("case09d-escape-quote", "NOT_A_MAPPING");
        case09e_complex_key_refused_not_a_mapping =>
            assert_golden_refused("case09e-complex-key", "NOT_A_MAPPING");
        case09f_anchor_refused_not_a_mapping =>
            assert_golden_refused("case09f-anchor", "NOT_A_MAPPING");
        case09g_flow_mapping_refused_not_a_mapping =>
            assert_golden_refused("case09g-flow-mapping", "NOT_A_MAPPING");
        case09h_flow_sequence_refused_not_a_mapping =>
            assert_golden_refused("case09h-flow-sequence", "NOT_A_MAPPING");
        case09i_no_space_refused_not_a_mapping =>
            assert_golden_refused("case09i-no-space", "NOT_A_MAPPING");
        case09j_tag_refused_not_a_mapping =>
            assert_golden_refused("case09j-tag", "NOT_A_MAPPING");
        case09k_id_no_space_p2_refused_not_a_mapping =>
            assert_golden_refused("case09k-id-no-space-p2", "NOT_A_MAPPING");
        case09l_unicode_space_scalar_refused_not_a_mapping =>
            assert_golden_refused("case09l-unicode-space-scalar", "NOT_A_MAPPING");
        case09m_inline_comment_scalar_refused_not_a_mapping =>
            assert_golden_refused("case09m-inline-comment-scalar", "NOT_A_MAPPING");
        case09o_tab_indented_only_refused_not_a_mapping =>
            assert_golden_refused("case09o-tab-indented-only", "NOT_A_MAPPING");
        case09p_space_indented_scalar_only_refused_not_a_mapping =>
            assert_golden_refused("case09p-space-indented-scalar-only", "NOT_A_MAPPING");
        case09q_multi_colon_value_refused_not_a_mapping =>
            assert_golden_refused("case09q-multi-colon-value", "NOT_A_MAPPING");
        case09r_continuation_under_valued_key_refused_not_a_mapping =>
            assert_golden_refused("case09r-continuation-under-valued-key", "NOT_A_MAPPING");
        case09s_continuation_before_first_key_refused_not_a_mapping =>
            assert_golden_refused("case09s-continuation-before-first-key", "NOT_A_MAPPING");
        case09t_mixed_indent_run_refused_not_a_mapping =>
            assert_golden_refused("case09t-mixed-indent-run", "NOT_A_MAPPING");
        case09u_mixed_shape_run_refused_not_a_mapping =>
            assert_golden_refused("case09u-mixed-shape-run", "NOT_A_MAPPING");
        case09w_quoted_value_refused_not_a_mapping =>
            assert_golden_refused("case09w-quoted-value", "NOT_A_MAPPING");
        case09x_flow_value_refused_not_a_mapping =>
            assert_golden_refused("case09x-flow-value", "NOT_A_MAPPING");
        case09y_seq_flow_item_refused_not_a_mapping =>
            assert_golden_refused("case09y-seq-flow-item", "NOT_A_MAPPING");
        case09z_unicode_space_only_refused_not_a_mapping =>
            assert_golden_refused("case09z-unicode-space-only", "NOT_A_MAPPING");
    }

    // The tests below are not in the Kotlin suite. Their expected values were produced by running the compiled
    // Kotlin `FrontmatterPatcher` on the same bytes.

    /// Kotlin builds its golden tests from the directory listing, so a new fixture is tested without a code
    /// change. This keeps the hand-listed Rust cases equal to that listing.
    #[test]
    fn the_golden_fixture_directory_holds_exactly_the_ported_cases() {
        let mut listed: Vec<(String, &str)> = std::fs::read_dir(golden_dir())
            .expect("the golden directory exists")
            .filter_map(|entry| {
                let name = entry
                    .expect("a readable entry")
                    .file_name()
                    .into_string()
                    .expect("an ASCII name");
                let (stem, suffix) = name.rsplit_once('.')?;
                let check = match suffix {
                    "out" => "assert_golden_patched",
                    "alreadypresent" => "assert_golden_already_present",
                    "refused" => "assert_golden_refused",
                    _ => return None,
                };
                Some((stem.to_owned(), check))
            })
            .collect();
        listed.sort();
        let mut ported: Vec<(String, &str)> = PORTED_GOLDEN_CASES
            .iter()
            .map(|&(case, check)| (case.to_owned(), check))
            .collect();
        ported.sort();
        assert_eq!(listed, ported);
        // The forever-API suite requires at least 38 golden tests.
        assert_eq!(ported.len(), 38);
    }

    #[test]
    fn each_refusal_carries_the_kotlin_message() {
        let (reason, message) = refused(patcher().patch(b"---\ntitle: caf\xE9\n---\nbody\n", id()));
        assert_eq!(reason, RefusalReason::InvalidEncoding);
        assert_eq!(message, "frontmatter block is not valid UTF-8");
        let (reason, message) =
            refused(FrontmatterPatcher::new(8).patch(b"---\ntitle: long value\n---\n", id()));
        assert_eq!(reason, RefusalReason::BlockTooLarge);
        assert_eq!(message, "frontmatter block exceeds the 8-byte sanity bound");
        let (reason, message) = refused(patcher().patch(b"---\nkey:value\n---\n", id()));
        assert_eq!(reason, RefusalReason::NotAMapping);
        assert_eq!(
            message.as_bytes(),
            b"frontmatter keys and values must be plain unquoted scalars \xE2\x80\x94 quoted, flow, \
              anchor/alias, tag, and block-scalar syntax is not supported for in-place id insertion"
        );
    }

    #[test]
    fn the_encoding_check_runs_before_the_size_bound() {
        let (reason, _) = refused(FrontmatterPatcher::new(1).patch(b"---\nk: \xFF\n---\n", id()));
        assert_eq!(reason, RefusalReason::InvalidEncoding);
    }

    #[test]
    fn the_strict_decode_refuses_what_the_jdk_decoder_reports() {
        // An encoded surrogate, an overlong NUL, a value above U+10FFFF, a truncated sequence and a lone
        // continuation byte are all invalid_encoding. A BOM inside the block decodes to U+FEFF, which is
        // neither whitespace nor an indicator, so it may even lead a key line.
        for bad in [
            b"\xED\xA0\x80".as_slice(),
            b"\xC0\x80",
            b"\xF4\x90\x80\x80",
            b"\xE2\x82",
            b"\x80",
        ] {
            let input = [b"---\nk: v".as_slice(), bad, b"\n---\n"].concat();
            assert_eq!(
                refused(patcher().patch(&input, id())).0,
                RefusalReason::InvalidEncoding,
                "{bad:02X?}"
            );
        }
        let bom_key = patched(patcher().patch(b"---\n\xEF\xBB\xBFk: v\n---\n", id()));
        assert_eq!(
            bom_key,
            [
                b"---\nid: ".as_slice(),
                ID_TEXT.as_bytes(),
                b"\n\xEF\xBB\xBFk: v\n---\n"
            ]
            .concat()
        );
        let bom_value = patched(patcher().patch(b"---\nk: \xEF\xBB\xBFv\n---\n", id()));
        assert_eq!(
            bom_value,
            [
                b"---\nid: ".as_slice(),
                ID_TEXT.as_bytes(),
                b"\nk: \xEF\xBB\xBFv\n---\n"
            ]
            .concat()
        );
    }

    #[test]
    fn read_id_value_skips_a_line_that_java_dot_does_not_match() {
        // U+2028, U+2029 and U+0085 end a line for Java `.` without DOTALL, so the line is not an id line, and
        // the first id line after it wins. Vertical tab, form feed and U+001F are matched by `.` and trimmed.
        for separator in ["\u{2028}", "\u{2029}", "\u{0085}"] {
            let input = format!("---\nid: a{separator}b\nid: second\n---\n");
            assert_eq!(
                patcher().read_id_value(input.as_bytes()).as_deref(),
                Some("second"),
                "{separator:?}"
            );
        }
        assert_eq!(
            patcher()
                .read_id_value("---\nid: \u{000B}a\u{000C}\u{001F}\n---\n".as_bytes())
                .as_deref(),
            Some("a")
        );
        assert_eq!(
            patcher()
                .read_id_value(b"---\nid \t: \tx \n---\n")
                .as_deref(),
            Some("x")
        );
        assert_eq!(
            patcher().read_id_value(b"---\nid:\n---\n").as_deref(),
            Some("")
        );
        // Leniently decoded bytes after the colon are part of the raw value, one U+FFFD per JDK replacement.
        assert_eq!(
            patcher()
                .read_id_value(b"---\nid: \xED\xA0\x80x\xFF\n---\n")
                .as_deref(),
            Some("\u{FFFD}x\u{FFFD}")
        );
    }

    #[test]
    fn a_tab_after_an_exempt_indicator_or_before_a_quoted_value_is_not_plain() {
        // A tab is separation like a space: after `-` it makes a sequence entry, and before `"x"` it is stripped
        // ahead of the quote. `-x` stays plain.
        for input in [
            b"---\nk: -\tx\n---\n".as_slice(),
            b"---\nk: - x\n---\n",
            b"---\nk:\t\"x\"\n---\n",
        ] {
            assert_eq!(
                refused(patcher().patch(input, id())).0,
                RefusalReason::NotAMapping,
                "{}",
                input.escape_ascii()
            );
        }
        assert_eq!(
            patched(patcher().patch(b"---\nk: -x\n---\n", id())),
            format!("---\nid: {ID_TEXT}\nk: -x\n---\n").into_bytes()
        );
    }

    #[test]
    fn the_post_check_skips_an_id_line_that_java_dot_does_not_match() {
        // The post-check reads the id with `ID_KEY_LINE`, whose `.*` stops at U+0085, so a line holding one is not an
        // id line and the next one wins. `patch` cannot reach this (the mapping check refuses NEL first); a direct
        // call can. The control's first line is an ordinary id line, which wins and does not match.
        let input = b"---\ntitle: x\n---\nbody\n";
        let nel_first = format!("---\nid: a\u{0085}b\nid: {ID_TEXT}\ntitle: x\n---\nbody\n");
        assert!(patcher().post_check_holds(input, nel_first.as_bytes(), id()));
        let plain_first = format!("---\nid: ab\nid: {ID_TEXT}\ntitle: x\n---\nbody\n");
        assert!(!patcher().post_check_holds(input, plain_first.as_bytes(), id()));
    }

    #[test]
    fn eol_rules_copy_the_opener_or_first_terminator() {
        let id_line = |eol: &str| format!("id: {ID_TEXT}{eol}");
        // A CR-only opener is copied into the block.
        assert_eq!(
            patched(patcher().patch(b"---\rk: v\r---\rbody", id())),
            format!("---\r{}k: v\r---\rbody", id_line("\r")).into_bytes()
        );
        // `\n\r` after the opener ends the opener at the LF.
        assert_eq!(
            patched(patcher().patch(b"---\n\r---\n", id())),
            format!("---\n{}\r---\n", id_line("\n")).into_bytes()
        );
        // No block: the first terminator of the file is used, after a BOM.
        assert_eq!(
            patched(patcher().patch(b"\xEF\xBB\xBFtext\r\nmore\n", id())),
            [
                b"\xEF\xBB\xBF---\r\n".as_slice(),
                id_line("\r\n").as_bytes(),
                b"---\r\ntext\r\nmore\n"
            ]
            .concat()
        );
        assert_eq!(
            patched(patcher().patch(b"\rtext", id())),
            format!("---\r{}---\r\rtext", id_line("\r")).into_bytes()
        );
    }

    /// The patcher half of ProposalApplyAuthzRouteTest's "explicit malformed create propose -> 400
    /// invalid_create_content; a no-frontmatter blob is ACCEPTED; an agent-supplied id -> 400", with its
    /// three proposed contents. The route and its proposal repository are not ported yet.
    #[test]
    fn the_create_proposal_route_inputs_refuse_already_present_and_patch() {
        let (reason, _) = refused(patcher().patch(b"---\n\"quoted key\": v\n---\n\nbody\n", id()));
        assert_eq!(reason, RefusalReason::NotAMapping);
        assert_eq!(
            patcher().patch(
                b"---\nid: 0190ffff-ffff-7fff-8fff-ffffffffffff\n---\n\nbody\n",
                id()
            ),
            PatchResult::AlreadyPresent
        );
        assert_eq!(
            patched(patcher().patch(b"# Just a heading\n", id())),
            format!("---\nid: {ID_TEXT}\n---\n# Just a heading\n").into_bytes()
        );
    }

    /// The patcher half of ProposalRouteTest's "the happy propose(create) path stores a PENDING create
    /// proposal over an empty base" and "BOM/CRLF in the source survives verbatim through the proposed_content
    /// BLOB (diff well-formed over it)", with their proposed contents: the 201 needs a Patched result, and
    /// the BOM and CRLF survive with the block inserted after the BOM in the file's own terminator.
    #[test]
    fn the_create_proposal_route_bodies_patch_verbatim() {
        assert_eq!(
            patched(patcher().patch(b"# New\n\nx\n", id())),
            format!("---\nid: {ID_TEXT}\n---\n# New\n\nx\n").into_bytes()
        );
        assert_eq!(
            patched(patcher().patch("\u{FEFF}# Title\r\nbody\r\n".as_bytes(), id())),
            format!("\u{FEFF}---\r\nid: {ID_TEXT}\r\n---\r\n# Title\r\nbody\r\n").into_bytes()
        );
    }

    #[test]
    fn a_block_exactly_at_the_bound_still_patches() {
        let input = b"---\nk: abcd\n---\nbody\n";
        assert_eq!(
            patched(FrontmatterPatcher::new(8).patch(input, id())),
            format!("---\nid: {ID_TEXT}\nk: abcd\n---\nbody\n").into_bytes()
        );
        assert_eq!(
            refused(FrontmatterPatcher::new(7).patch(input, id())),
            (
                RefusalReason::BlockTooLarge,
                "frontmatter block exceeds the 7-byte sanity bound".to_owned()
            )
        );
    }

    /// The patcher half of AdoptCommandTest's `withCliTree` three-page tree: two patchable pages and one
    /// case-9 refusal whose message the dry-run listing prints. The CLI and its adapters are not ported yet.
    #[test]
    fn the_adopt_cli_tree_patches_two_pages_and_refuses_the_quoted_key_one() {
        assert_eq!(
            patched(patcher().patch(b"# Plain\n\nNo frontmatter here.\n", id())),
            format!("---\nid: {ID_TEXT}\n---\n# Plain\n\nNo frontmatter here.\n").into_bytes()
        );
        assert_eq!(
            patched(patcher().patch(b"---\ntitle: Titled\n---\n# Titled\n", id())),
            format!("---\nid: {ID_TEXT}\ntitle: Titled\n---\n# Titled\n").into_bytes()
        );
        let (reason, message) = refused(patcher().patch(b"---\n'quoted': key\n---\nbody\n", id()));
        assert_eq!(reason, RefusalReason::NotAMapping);
        assert!(message.starts_with("frontmatter keys and values must be plain unquoted scalars"));
    }
}
