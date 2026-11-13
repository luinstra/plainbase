//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/Anchor.kt`.

use time::OffsetDateTime;

use super::{Actor, HeadingPath, SourceLines};
use crate::kt;
use crate::page::{FrontmatterBlock, Heading};

const UTF8_CONTINUATION_MASK: u8 = 0xC0;
const UTF8_CONTINUATION_PREFIX: u8 = 0x80;

/// A page-level or quote-level target captured from a page revision.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Anchor {
    /// An anchor that refers to the page as a whole.
    Page {
        content_hash: String,
        commit: Option<String>,
    },
    /// An anchor that refers to a captured quote and its surrounding context.
    Quote(Quote),
}

/// Kotlin `Anchor.Quote`: an anchor that refers to a captured quote and its surrounding context.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Quote {
    pub content_hash: String,
    pub commit: Option<String>,
    pub capture: QuoteCapture,
}

impl Anchor {
    /// The caller-verified content hash for the revision that supplied the target.
    pub fn content_hash(&self) -> &str {
        match self {
            Anchor::Page { content_hash, .. } => content_hash,
            Anchor::Quote(quote) => &quote.content_hash,
        }
    }

    /// Optional revision provenance; it does not participate in matching.
    pub fn commit(&self) -> Option<&str> {
        match self {
            Anchor::Page { commit, .. } => commit.as_deref(),
            Anchor::Quote(quote) => quote.commit.as_deref(),
        }
    }
}

/// Whether a captured quote was narrowed to verbatim text or snapped to a rendered source block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnchorSelection {
    Narrowed,
    Snapped,
}

impl AnchorSelection {
    /// Kotlin `entries`, in declaration order.
    pub const ENTRIES: [AnchorSelection; 2] = [AnchorSelection::Narrowed, AnchorSelection::Snapped];

    pub fn wire(self) -> &'static str {
        match self {
            AnchorSelection::Narrowed => "narrowed",
            AnchorSelection::Snapped => "snapped",
        }
    }
}

/// A strict UTF-8 quote and its bounded context, with absolute byte offsets and the original line and heading path.
/// Offsets refer to the raw page bytes, including any frontmatter and BOM.
///
/// Built only through [`QuoteCapture::new`] or [`QuoteCapture::at`], which check the Kotlin `init` rules.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QuoteCapture {
    fields: QuoteCaptureFields,
}

/// The Kotlin constructor parameters of `QuoteCapture`, in order. They are a struct because nine arguments exceed
/// Clippy's argument limit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QuoteCaptureFields {
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
    pub byte_start: i64,
    pub byte_end: i64,
    pub body_start: i64,
    pub line: i64,
    pub selection: AnchorSelection,
    pub heading_path: HeadingPath,
}

/// The failures of `QuoteCapture`'s `init` and of `QuoteCapture.at`. Each `require` keeps Kotlin's message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QuoteCaptureError {
    /// The quote is empty or longer than `AnchorLimits::MAX_QUOTE_BYTES`.
    #[error("Failed requirement.")]
    QuoteSize,
    /// The prefix is longer than `AnchorLimits::MAX_CONTEXT_BYTES`.
    #[error("Failed requirement.")]
    PrefixSize,
    /// The suffix is longer than `AnchorLimits::MAX_CONTEXT_BYTES`.
    #[error("Failed requirement.")]
    SuffixSize,
    /// The offsets are not `0 <= body_start <= byte_start <= byte_end`.
    #[error("Failed requirement.")]
    Offsets,
    /// `byte_end - byte_start` is not the quote's byte length.
    #[error("Failed requirement.")]
    Span,
    /// The line is below 1.
    #[error("Failed requirement.")]
    Line,
    /// `at`: the range is empty or reaches past `raw`.
    #[error("Failed requirement.")]
    Range,
    /// `at`: the range starts before the body.
    #[error("Failed requirement.")]
    BeforeBody,
    /// `at`: a captured slice is not strict UTF-8. Kotlin throws the JDK decoder's `MalformedInputException`, whose
    /// message names the length of the first malformed sequence.
    #[error("Input length = {input_length}")]
    Malformed { input_length: usize },
}

impl QuoteCapture {
    /// Kotlin throws `IllegalArgumentException` from `init`; this returns the error instead. Kotlin also refuses a
    /// quote, prefix or suffix holding a lone surrogate (`strictUtf8`); a Rust string cannot hold one.
    // hazard 11: Kotlin throws; DiscussionCodec.kt:491-497 contains it with `runCatching` as a null quote anchor, which
    // decodes as bad value "invalid quote" (DiscussionCodec.kt:217) or "invalid reattachment group" (:221). `at` below
    // returns it to SelectionResolver.kt:82 and :122, which never reach it: they refuse a quote over MAX_QUOTE_BYTES first.
    pub fn new(fields: QuoteCaptureFields) -> Result<Self, QuoteCaptureError> {
        // hazard 1: Kotlin measures `strictUtf8(...).size`, the UTF-8 byte count, which is `str::len`.
        let quote_bytes = fields.quote.len();
        if !(1..=AnchorLimits::MAX_QUOTE_BYTES).contains(&quote_bytes) {
            return Err(QuoteCaptureError::QuoteSize);
        }
        if fields.prefix.len() > AnchorLimits::MAX_CONTEXT_BYTES {
            return Err(QuoteCaptureError::PrefixSize);
        }
        if fields.suffix.len() > AnchorLimits::MAX_CONTEXT_BYTES {
            return Err(QuoteCaptureError::SuffixSize);
        }
        if !(fields.body_start >= 0
            && fields.byte_start >= fields.body_start
            && fields.byte_end >= fields.byte_start)
        {
            return Err(QuoteCaptureError::Offsets);
        }
        // hazard 8: Kotlin widens `size` with `toLong()`; `quote_bytes` is at most MAX_QUOTE_BYTES here, so `as i64` is
        // exact. The subtraction cannot overflow: the line above ordered both offsets from zero.
        if fields.byte_end - fields.byte_start != quote_bytes as i64 {
            return Err(QuoteCaptureError::Span);
        }
        if fields.line < 1 {
            return Err(QuoteCaptureError::Line);
        }
        Ok(Self { fields })
    }

    pub fn fields(&self) -> &QuoteCaptureFields {
        &self.fields
    }

    /// Captures `raw[start..end]` with up to `AnchorLimits::MAX_CONTEXT_BYTES` of context on each side, trimmed inward
    /// to UTF-8 character boundaries. The prefix never reaches before the body start.
    // hazard 11: Kotlin throws IllegalArgumentException for the `require`s and the `init` rules and
    // CharacterCodingException for malformed UTF-8; nothing in the discussion domain catches either. The Kotlin
    // caller, SelectionResolver.kt:82 and :122, returns through GuardedDiscussionFacade.kt:359, so the throw reaches
    // KtorServer.kt:605-614 as a 500 `internal_error` (REST) or PlainbaseMcpServer.kt:219-226 as an internal tool
    // error (MCP). SelectionResolver passes in-bounds body ranges of at most MAX_QUOTE_BYTES, so only malformed UTF-8
    // inside the captured slices can reach it. The port of SelectionResolver must not `.expect()` this.
    pub fn at(
        raw: &[u8],
        start: usize,
        end: usize,
        headings: &[Heading],
        selection: AnchorSelection,
    ) -> Result<QuoteCapture, QuoteCaptureError> {
        if !(start < end && end <= raw.len()) {
            return Err(QuoteCaptureError::Range);
        }
        let body_start = FrontmatterBlock::detect(raw).body_start();
        if start < body_start {
            return Err(QuoteCaptureError::BeforeBody);
        }
        let left = start - AnchorLimits::MAX_CONTEXT_BYTES.min(start - body_start);
        let mut context_start = left;
        while context_start < start && is_continuation(raw[context_start]) {
            context_start += 1;
        }
        let right = end + AnchorLimits::MAX_CONTEXT_BYTES.min(raw.len() - end);
        let mut context_end = right;
        while context_end > end && context_end < raw.len() && is_continuation(raw[context_end]) {
            context_end -= 1;
        }
        // hazard 8: Kotlin widens with `Int.toLong()`; a slice index is at most `isize::MAX`, so `as i64` is exact too.
        // hazard 9: each slice must be strict UTF-8, with the JDK decoder's acceptance set (see `decode_strict`).
        QuoteCapture::new(QuoteCaptureFields {
            quote: decode_strict(&raw[start..end])?,
            prefix: decode_strict(&raw[context_start..start])?,
            suffix: decode_strict(&raw[end..context_end])?,
            byte_start: start as i64,
            byte_end: end as i64,
            body_start: body_start as i64,
            line: SourceLines::line_of(raw, start),
            selection,
            heading_path: HeadingPath::capture(headings, start),
        })
    }
}

fn is_continuation(byte: u8) -> bool {
    // hazard 8: Kotlin's `byte.toInt()` sign-extends, and the 0xC0 mask drops the extension, so the unsigned byte
    // gives the same answer.
    (byte & UTF8_CONTINUATION_MASK) == UTF8_CONTINUATION_PREFIX
}

// hazard 9: `kt::decode_to_string_strict` is Kotlin `decodeToString(throwOnInvalidSequence = true)`, checked through
// `QuoteCapture.at` on 40,000 random pages with no difference.
fn decode_strict(bytes: &[u8]) -> Result<String, QuoteCaptureError> {
    kt::decode_to_string_strict(bytes)
        .map_err(|input_length| QuoteCaptureError::Malformed { input_length })
}

/// A later quote target that supersedes the original quote for matching while preserving the original anchor.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reattachment {
    pub by: Actor,
    pub at: OffsetDateTime,
    pub anchor: Quote,
}

/// Returns the latest quote target when present, otherwise the original anchor.
pub fn effective_anchor(anchor: &Anchor, reattachment: Option<&Reattachment>) -> Anchor {
    reattachment.map_or_else(|| anchor.clone(), |it| Anchor::Quote(it.anchor.clone()))
}

/// Size bounds shared by capture, selection resolution, and re-anchoring.
pub struct AnchorLimits;

impl AnchorLimits {
    pub const MAX_QUOTE_BYTES: usize = 16_384;
    pub const MAX_CONTEXT_BYTES: usize = 64;
    pub const MAX_CANDIDATES: usize = 20;
}

/// Kotlin `strictUtf8`: the UTF-8 bytes of `value`.
// hazard 11: Kotlin throws IllegalArgumentException("text must be valid UTF-8") for a string holding a lone surrogate.
// A Rust `&str` cannot hold one, so this cannot fail; that refusal moves to wherever text enters as UTF-16 (JSON
// `\uD800` escapes), which the request parser's port must decide.
pub fn strict_utf8(value: &str) -> &[u8] {
    value.as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::RngSeed;

    type CaptureCase = (String, usize, usize, String, String, String, i64, i64);

    fn narrowed(raw: &[u8], start: usize, end: usize) -> QuoteCapture {
        QuoteCapture::at(raw, start, end, &[], AnchorSelection::Narrowed).unwrap()
    }

    /// The SelectionResolverTest helper: the byte length a UTF-8 lead byte announces.
    fn utf8_character_length_or_null(lead_byte: u8) -> Option<usize> {
        match lead_byte {
            0x00..=0x7F => Some(1),
            0xC2..=0xDF => Some(2),
            0xE0..=0xEF => Some(3),
            0xF0..=0xF4 => Some(4),
            _ => None,
        }
    }

    fn utf8_character_length(lead_byte: u8) -> usize {
        utf8_character_length_or_null(lead_byte)
            .unwrap_or_else(|| panic!("invalid UTF-8 leading byte: {lead_byte}"))
    }

    fn previous_utf8_character_length(raw: &[u8], end: usize, lower_bound: usize) -> usize {
        (1..=4)
            .find(|&length| {
                end.checked_sub(length).is_some_and(|start| {
                    start >= lower_bound
                        && utf8_character_length_or_null(raw[start]) == Some(length)
                        && !std::str::from_utf8(&raw[start..end])
                            .expect("strict UTF-8")
                            .is_empty()
                })
            })
            .expect("a previous character")
    }

    // These SelectionResolverTest cases exercise `QuoteCapture.at`.

    #[test]
    fn prefix_never_includes_frontmatter() {
        let raw = b"---\nt: 1\n---\nAll.";
        let start = FrontmatterBlock::detect(raw).body_start();
        let capture = narrowed(raw, start, raw.len());
        assert_eq!(capture.fields().prefix, "");
    }

    #[test]
    fn context_bounds_clip_at_the_body_start_and_at_eof() {
        let raw = b"---\nt: 1\n---\nAll.";
        let start = FrontmatterBlock::detect(raw).body_start();
        let capture = narrowed(raw, start, raw.len());
        assert_eq!(capture.fields().prefix, "");
        assert_eq!(capture.fields().suffix, "");
        assert_eq!(capture.fields().quote, "All.");
    }

    fn assert_context_clipping(raw: &[u8], start: usize, end: usize) -> QuoteCapture {
        let body_start = FrontmatterBlock::detect(raw).body_start();
        let capture = narrowed(raw, start, end);
        let prefix = capture.fields().prefix.as_bytes();
        let quote = capture.fields().quote.as_bytes();
        let suffix = capture.fields().suffix.as_bytes();
        let prefix_start = start - prefix.len();
        let suffix_end = end + suffix.len();
        assert_eq!(
            std::str::from_utf8(prefix),
            Ok(capture.fields().prefix.as_str())
        );
        assert_eq!(
            std::str::from_utf8(suffix),
            Ok(capture.fields().suffix.as_str())
        );
        assert_eq!(&raw[prefix_start..start], prefix);
        assert_eq!(&raw[end..suffix_end], suffix);
        assert!(prefix.len() <= AnchorLimits::MAX_CONTEXT_BYTES);
        assert!(suffix.len() <= AnchorLimits::MAX_CONTEXT_BYTES);
        if prefix_start > body_start {
            let previous_character_size =
                previous_utf8_character_length(raw, prefix_start, body_start);
            assert!(
                prefix.len() + previous_character_size > AnchorLimits::MAX_CONTEXT_BYTES
                    || prefix_start < body_start + previous_character_size,
                "context must be maximal within the byte limit"
            );
        }
        if suffix_end < raw.len() {
            let next_character_size = utf8_character_length(raw[suffix_end]);
            assert!(
                suffix.len() + next_character_size > AnchorLimits::MAX_CONTEXT_BYTES
                    || suffix_end + next_character_size > raw.len(),
                "context must be maximal within the byte limit"
            );
        }
        assert_eq!(&raw[start..end], quote);
        assert_eq!(quote.len(), end - start);
        capture
    }

    #[test]
    fn context_clipping_keeps_whole_characters() {
        // The Kotlin test's `Random(seed)` inputs and their captures, frozen; the row index is the seed.
        let cases: Vec<CaptureCase> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion/kotlin_capture.jsonl"
        ))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
        assert_eq!(cases.len(), 1000);
        for (seed, (raw, start, end, prefix, quote, suffix, body_start, line)) in
            cases.into_iter().enumerate()
        {
            let capture = assert_context_clipping(raw.as_bytes(), start, end);
            assert_eq!(
                capture.fields(),
                &QuoteCaptureFields {
                    quote: quote.to_owned(),
                    prefix: prefix.to_owned(),
                    suffix: suffix.to_owned(),
                    byte_start: start as i64,
                    byte_end: end as i64,
                    body_start,
                    line,
                    selection: AnchorSelection::Narrowed,
                    heading_path: HeadingPath::EMPTY,
                },
                "seed {seed}"
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 1000,
            rng_seed: RngSeed::Fixed(0),
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn generated_context_clipping_keeps_whole_characters(
            tokens in proptest::collection::vec(
                proptest::sample::select(vec!["a", "é", "漢", "😀", "\n"]), 1..301,
            ),
            start_choice in any::<usize>(),
            end_choice in any::<usize>(),
        ) {
            let frontmatter = "---\ntitle: Context\n---\n";
            let raw = format!("{frontmatter}{}", tokens.concat());
            let start_token = start_choice % tokens.len();
            let end_token = start_token + 1 + end_choice % (tokens.len() - start_token);
            let start = frontmatter.len() + tokens[..start_token].concat().len();
            let end = frontmatter.len() + tokens[..end_token].concat().len();
            assert_context_clipping(raw.as_bytes(), start, end);
        }
    }

    // A SelectionResolverNativeTest case whose subject is `QuoteCapture.at`.
    #[test]
    fn multibyte_narrowed_quote_and_context_decode_exactly() {
        for quote in ["é", "漢", "😀"] {
            let character_bytes = quote.len();
            let prefix_source = format!(
                "{}{quote}{}",
                "x".repeat(65 - character_bytes),
                "x".repeat(63)
            );
            let suffix_source = format!(
                "{}{quote}{}",
                "x".repeat(65 - character_bytes),
                "x".repeat(63)
            );
            let raw = format!("{prefix_source}{quote}{suffix_source}").into_bytes();
            let start = prefix_source.len();
            let end = start + character_bytes;

            let capture = narrowed(&raw, start, end);
            let prefix_size = capture.fields().prefix.len();
            let suffix_size = capture.fields().suffix.len();
            let context_start = start - prefix_size;
            let context_end = end + suffix_size;
            let expected =
                std::str::from_utf8(&raw[context_start..context_end]).expect("strict UTF-8");

            assert_eq!(prefix_size, 63);
            assert_eq!(suffix_size, 65 - character_bytes);
            assert!(prefix_size <= AnchorLimits::MAX_CONTEXT_BYTES);
            assert!(suffix_size <= AnchorLimits::MAX_CONTEXT_BYTES);
            let fields = capture.fields();
            assert_eq!(
                expected,
                format!("{}{}{}", fields.prefix, fields.quote, fields.suffix)
            );
            assert_eq!(quote, fields.quote);
        }
    }

    // Not in the Kotlin suite. Expected lengths from JDK 25.0.2 `MalformedInputException` on the same bytes.
    #[test]
    fn at_reports_the_jdk_malformed_input_length() {
        let cases: &[(&[u8], usize)] = &[
            (b"\xFF", 1),
            (b"\x80", 1),
            (b"\xC3\x28", 1),
            (b"\xE2\x82", 2),
            (b"\xE2\x82\x41", 2),
            (b"\xED\xA0\x80", 3),
            (b"\xF0\x9F\x98", 3),
            (b"\xF4\x90\x80\x80", 1),
            (b"\xC0\x80", 1),
            (b"\xE0\x80\x80", 1),
            (b"\x41\xF0\x9F", 2),
            (b"\xF0\x9F\x98\x41", 3),
            (b"\xC3", 1),
        ];
        for &(bytes, input_length) in cases {
            let error = QuoteCapture::at(bytes, 0, bytes.len(), &[], AnchorSelection::Narrowed)
                .unwrap_err();
            assert_eq!(
                error,
                QuoteCaptureError::Malformed { input_length },
                "{bytes:02X?}"
            );
            assert_eq!(error.to_string(), format!("Input length = {input_length}"));
        }
    }

    // Not in the Kotlin suite: one case per `init` and `at` rule.
    #[test]
    fn new_and_at_refuse_what_kotlin_requires() {
        let valid = QuoteCaptureFields {
            quote: "ab".to_owned(),
            prefix: String::new(),
            suffix: String::new(),
            byte_start: 3,
            byte_end: 5,
            body_start: 3,
            line: 1,
            selection: AnchorSelection::Snapped,
            heading_path: HeadingPath::EMPTY,
        };
        assert!(QuoteCapture::new(valid.clone()).is_ok());
        let refused = [
            (
                QuoteCaptureFields {
                    quote: String::new(),
                    byte_end: 3,
                    ..valid.clone()
                },
                QuoteCaptureError::QuoteSize,
            ),
            (
                QuoteCaptureFields {
                    quote: "a".repeat(16_385),
                    byte_end: 16_388,
                    ..valid.clone()
                },
                QuoteCaptureError::QuoteSize,
            ),
            (
                QuoteCaptureFields {
                    prefix: "a".repeat(65),
                    ..valid.clone()
                },
                QuoteCaptureError::PrefixSize,
            ),
            (
                QuoteCaptureFields {
                    suffix: "a".repeat(65),
                    ..valid.clone()
                },
                QuoteCaptureError::SuffixSize,
            ),
            (
                QuoteCaptureFields {
                    body_start: -1,
                    ..valid.clone()
                },
                QuoteCaptureError::Offsets,
            ),
            (
                QuoteCaptureFields {
                    body_start: 4,
                    ..valid.clone()
                },
                QuoteCaptureError::Offsets,
            ),
            (
                QuoteCaptureFields {
                    byte_end: 2,
                    ..valid.clone()
                },
                QuoteCaptureError::Offsets,
            ),
            (
                QuoteCaptureFields {
                    byte_end: 6,
                    ..valid.clone()
                },
                QuoteCaptureError::Span,
            ),
            (
                QuoteCaptureFields {
                    line: 0,
                    ..valid.clone()
                },
                QuoteCaptureError::Line,
            ),
        ];
        for (fields, error) in refused {
            assert_eq!(QuoteCapture::new(fields), Err(error));
        }
        let raw = b"---\na\n---\nbody";
        let at = |start, end| QuoteCapture::at(raw, start, end, &[], AnchorSelection::Narrowed);
        assert_eq!(at(10, 10), Err(QuoteCaptureError::Range));
        assert_eq!(at(10, 15), Err(QuoteCaptureError::Range));
        assert_eq!(at(9, 11), Err(QuoteCaptureError::BeforeBody));
        assert_eq!(at(10, 14).map(|it| it.fields().body_start), Ok(10));
    }
}
