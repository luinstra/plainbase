//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/Reanchor.kt`.

use super::{
    Anchor, AnchorLimits, Entry, EntryError, HeadingPath, KmpMatcher, Occurrences, Placement,
    QuoteCapture, SourceLines, strict_utf8,
};
use crate::page::{FrontmatterBlock, Heading};

/// A half-open byte range for a matched quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MatchRange {
    pub byte_start: usize,
    pub byte_end: usize,
}

/// The outcome of comparing an anchor with the current page.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum AnchorMatch {
    PageLevel,
    Exact { range: MatchRange },
    Moved { range: MatchRange },
    Ambiguous(Ambiguous),
    Changed { placement: Placement },
}

/// Kotlin `AnchorMatch.Ambiguous`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Ambiguous {
    pub count: usize,
    pub candidates: Vec<MatchRange>,
    pub truncated: bool,
}

/// A page snapshot and derived location metadata used to re-anchor quote targets.
#[derive(Debug)]
pub struct ReanchorPage {
    /// The source bytes, which callers treat as immutable for the lifetime of this page view.
    raw: Vec<u8>,
    body_start: usize,
    line_count: i64,
    headings: Vec<Heading>,
}

impl ReanchorPage {
    /// Takes ownership of `raw` and `headings`, which the Kotlin page view holds by reference.
    pub fn of(raw: Vec<u8>, headings: Vec<Heading>) -> ReanchorPage {
        let body_start = FrontmatterBlock::detect(&raw).body_start();
        let line_count = SourceLines::line_count(&raw);
        ReanchorPage {
            raw,
            body_start,
            line_count,
            headings,
        }
    }

    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    pub fn body_start(&self) -> usize {
        self.body_start
    }

    pub fn line_count(&self) -> i64 {
        self.line_count
    }

    pub fn unique_heading_id(&self, path: &HeadingPath) -> Result<Option<&str>, EntryError> {
        if path.entries.is_empty() {
            return Ok(None);
        }
        let mut stack: Vec<Entry> = Vec::new();
        let mut matched = None;
        let mut count = 0;
        for heading in &self.headings {
            while stack.last().is_some_and(|it| it.level() >= heading.level) {
                stack.pop();
            }
            stack.push(Entry::new(heading.level, heading.text.clone())?);
            if stack == path.entries {
                count += 1;
                if count == 1 {
                    matched = Some(heading.id.as_str());
                }
            }
        }
        Ok(matched.filter(|_| count == 1))
    }
}

#[derive(Debug)]
pub struct Reanchor;

impl Reanchor {
    /// Kotlin `Reanchor.match`; `match` is a Rust keyword, so the name is a raw identifier.
    pub fn r#match(anchor: &Anchor, page: &ReanchorPage) -> Result<AnchorMatch, EntryError> {
        match anchor {
            Anchor::Page { .. } => Ok(AnchorMatch::PageLevel),
            Anchor::Quote(quote) => Self::match_quote(&quote.capture, page),
        }
    }

    fn match_quote(capture: &QuoteCapture, page: &ReanchorPage) -> Result<AnchorMatch, EntryError> {
        let fields = capture.fields();
        let quote = strict_utf8(&fields.quote);
        let prefix = strict_utf8(&fields.prefix);
        let suffix = strict_utf8(&fields.suffix);
        // `QuoteCapture` guarantees `0 <= body_start <= byte_start`, so this cannot overflow.
        let relative_offset = fields.byte_start - fields.body_start;
        // Both offsets are nonnegative; saturating_add matches the JVM server's clamp at i64::MAX.
        // Slice indices are at most isize::MAX, so widening here and in the start comparisons is exact.
        let expected = (page.body_start as i64).saturating_add(relative_offset);
        let pattern = [prefix, quote, suffix].concat();
        let contextual_matcher = KmpMatcher::new(&pattern);
        // QuoteCapture bounds the quote to 1..=MAX_QUOTE_BYTES and each context to MAX_CONTEXT_BYTES, so the pattern is
        // nonempty and small enough to build, and ReanchorPage detects its body start inside its own bytes.
        let contextual = contextual_matcher
            .scan(
                &page.raw,
                page.body_start,
                page.raw.len(),
                AnchorLimits::MAX_CANDIDATES,
            )
            .expect("a nonempty capture and page boundary form a valid scan");
        if contextual.count > 1 {
            return Ok(AnchorMatch::Ambiguous(Self::to_ambiguous(
                &contextual,
                prefix.len(),
                quote.len(),
            )));
        }
        if contextual.count == 1 {
            let start = contextual.first[0] + prefix.len();
            let range = MatchRange {
                byte_start: start,
                byte_end: start + quote.len(),
            };
            return Ok(if start as i64 == expected {
                AnchorMatch::Exact { range }
            } else {
                AnchorMatch::Moved { range }
            });
        }

        let bare_matcher =
            (!prefix.is_empty() || !suffix.is_empty()).then(|| KmpMatcher::new(quote));
        // QuoteCapture bounds the quote to 1..=MAX_QUOTE_BYTES and each context to MAX_CONTEXT_BYTES, so the pattern is
        // nonempty and small enough to build, and ReanchorPage detects its body start inside its own bytes.
        let bare = bare_matcher
            .as_ref()
            .unwrap_or(&contextual_matcher)
            .scan(
                &page.raw,
                page.body_start,
                page.raw.len(),
                AnchorLimits::MAX_CANDIDATES,
            )
            .expect("a nonempty capture and page boundary form a valid scan");
        if bare.count > 1 {
            return Ok(AnchorMatch::Ambiguous(Self::to_ambiguous(
                &bare,
                0,
                quote.len(),
            )));
        }
        if bare.count == 1 {
            let start = bare.first[0];
            let range = MatchRange {
                byte_start: start,
                byte_end: start + quote.len(),
            };
            return Ok(if start as i64 == expected {
                AnchorMatch::Exact { range }
            } else {
                AnchorMatch::Moved { range }
            });
        }
        Ok(AnchorMatch::Changed {
            placement: Placement::of(&fields.heading_path, fields.line, page)?,
        })
    }

    fn to_ambiguous(occurrences: &Occurrences, prefix_size: usize, quote_size: usize) -> Ambiguous {
        let candidates: Vec<MatchRange> = occurrences
            .first
            .iter()
            .map(|&start| {
                let quote_start = start + prefix_size;
                MatchRange {
                    byte_start: quote_start,
                    byte_end: quote_start + quote_size,
                }
            })
            .collect();
        Ambiguous {
            count: occurrences.count,
            truncated: occurrences.count > candidates.len(),
            candidates,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use time::OffsetDateTime;

    use super::*;
    use crate::discussion::{
        Actor, AnchorSelection, Quote, QuoteCaptureFields, Reattachment, effective_anchor,
    };
    use crate::principal::SubjectKey;

    fn zero_hash() -> String {
        format!("sha256:{}", "0".repeat(64))
    }

    fn heading(
        id: &str,
        level: i32,
        text: &str,
        byte_start: Option<usize>,
        byte_end: Option<usize>,
    ) -> Heading {
        Heading {
            id: id.to_owned(),
            level,
            text: text.to_owned(),
            byte_start,
            byte_end,
        }
    }

    fn page(raw: impl Into<Vec<u8>>) -> ReanchorPage {
        ReanchorPage::of(raw.into(), Vec::new())
    }

    fn capture(
        quote: String,
        prefix: String,
        suffix: String,
        byte_start: i64,
        byte_end: i64,
        line: i64,
    ) -> QuoteCapture {
        QuoteCapture::new(QuoteCaptureFields {
            quote,
            prefix,
            suffix,
            byte_start,
            byte_end,
            body_start: 0,
            line,
            selection: AnchorSelection::Narrowed,
            heading_path: HeadingPath::EMPTY,
        })
        .unwrap()
    }

    fn quote_anchor(page: &str, quote: &str, headings: &[Heading], occurrence: usize) -> Quote {
        let mut start = 0;
        let mut from = 0;
        for _ in 0..=occurrence {
            start = from + page[from..].find(quote).expect("the quote occurs");
            from = start + quote.len();
        }
        let end = start + quote.len();
        let capture = QuoteCapture::at(
            page.as_bytes(),
            start,
            end,
            headings,
            AnchorSelection::Narrowed,
        )
        .unwrap();
        Quote {
            content_hash: zero_hash(),
            commit: Some("main".to_owned()),
            capture,
        }
    }

    fn quote_anchor_first(page: &str, quote: &str) -> Quote {
        quote_anchor(page, quote, &[], 0)
    }

    fn capture_start(anchor: &Quote) -> usize {
        usize::try_from(anchor.capture.fields().byte_start).unwrap()
    }

    fn range_at(start: usize, anchor: &Quote) -> MatchRange {
        MatchRange {
            byte_start: start,
            byte_end: start + anchor.capture.fields().quote.len(),
        }
    }

    fn exact_at(result: AnchorMatch, start: usize, anchor: &Quote) {
        assert_eq!(
            result,
            AnchorMatch::Exact {
                range: range_at(start, anchor)
            }
        );
    }

    fn moved_at(result: AnchorMatch, start: usize, anchor: &Quote) {
        assert_eq!(
            result,
            AnchorMatch::Moved {
                range: range_at(start, anchor)
            }
        );
    }

    fn ambiguous_at(result: AnchorMatch, starts: &[usize], quote_length: usize) {
        assert_eq!(
            result,
            AnchorMatch::Ambiguous(Ambiguous {
                count: starts.len(),
                candidates: starts
                    .iter()
                    .map(|&it| MatchRange {
                        byte_start: it,
                        byte_end: it + quote_length
                    })
                    .collect(),
                truncated: false,
            })
        );
    }

    fn match_quote(anchor: &Quote, page: &ReanchorPage) -> AnchorMatch {
        Reanchor::r#match(&Anchor::Quote(anchor.clone()), page).unwrap()
    }

    fn changed_at_line(line: i64) -> AnchorMatch {
        AnchorMatch::Changed {
            placement: Placement::Line { line },
        }
    }

    #[test]
    fn invalid_heading_levels_return_a_typed_reanchor_error() {
        let path = HeadingPath {
            entries: vec![Entry::new(1, "Setup").unwrap()],
        };
        let anchor = Anchor::Quote(Quote {
            content_hash: zero_hash(),
            commit: None,
            capture: QuoteCapture::new(QuoteCaptureFields {
                heading_path: path.clone(),
                ..capture("old".to_owned(), String::new(), String::new(), 0, 3, 1)
                    .fields()
                    .clone()
            })
            .unwrap(),
        });
        for level in [0, 7] {
            let page = ReanchorPage::of(
                b"new".to_vec(),
                vec![heading("setup", level, "Setup", None, None)],
            );
            assert_eq!(page.unique_heading_id(&path), Err(EntryError::Level));
            assert_eq!(Reanchor::r#match(&anchor, &page), Err(EntryError::Level));
        }
    }

    #[test]
    fn an_empty_prefix_and_stale_suffix_still_scan_the_bare_quote() {
        let anchor = quote_anchor_first("quote old suffix", "quote");
        assert!(anchor.capture.fields().prefix.is_empty());
        assert!(!anchor.capture.fields().suffix.is_empty());
        exact_at(match_quote(&anchor, &page("quote new suffix")), 0, &anchor);
        moved_at(
            match_quote(&anchor, &page("a quote new suffix")),
            2,
            &anchor,
        );
        ambiguous_at(
            match_quote(&anchor, &page("quote new suffix quote")),
            &[0, 17],
            5,
        );
    }

    fn reattachment(replacement: &Quote) -> Reattachment {
        Reattachment {
            by: Actor {
                subject: SubjectKey::new("human", "1").unwrap(),
                label: "Alex".to_owned(),
            },
            // 2026-09-24T12:00:00Z
            at: OffsetDateTime::from_unix_timestamp(1_790_251_200).unwrap(),
            anchor: replacement.clone(),
        }
    }

    #[test]
    fn crlf_conversion_against_an_lf_quote_is_changed() {
        let before = "# Setup\n\nfirst line\nsecond line\n";
        let after = before.replace('\n', "\r\n");
        let anchor = quote_anchor(
            before,
            "first line\nsecond line",
            &[heading("setup", 1, "Setup", Some(0), Some(7))],
            0,
        );
        let result = match_quote(
            &anchor,
            &ReanchorPage::of(
                after.into_bytes(),
                vec![heading("setup", 1, "Setup", None, None)],
            ),
        );
        assert_eq!(
            result,
            AnchorMatch::Changed {
                placement: Placement::Heading {
                    id: "setup".to_owned()
                }
            }
        );
    }

    #[test]
    fn adding_a_bom_keeps_the_match_exact() {
        let before = "Intro.\n\nKeep this sentence.\n";
        let anchor = quote_anchor_first(before, "Keep this sentence.");
        let after = format!("\u{FEFF}{before}");
        exact_at(
            match_quote(&anchor, &page(after)),
            capture_start(&anchor) + 3,
            &anchor,
        );
    }

    #[test]
    fn a_frontmatter_only_edit_keeps_the_match_exact() {
        let before = "---\ntitle: A\n---\nIntro.\n\nKeep this sentence.\n";
        let anchor = quote_anchor_first(before, "Keep this sentence.");
        let after = before.replace("title: A", "title: A longer title");
        // Kotlin subtracts UTF-16 lengths; these strings are ASCII, so they equal byte lengths.
        let delta = "title: A longer title".len() - "title: A".len();
        exact_at(
            match_quote(&anchor, &page(after)),
            capture_start(&anchor) + delta,
            &anchor,
        );
    }

    #[test]
    fn adopt_inserting_an_id_line_keeps_the_match_exact() {
        let before = "---\ntitle: A\n---\nIntro.\n\nKeep this sentence.\n";
        let anchor = quote_anchor_first(before, "Keep this sentence.");
        let after = "---\nid: 0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a\ntitle: A\n---\nIntro.\n\nKeep this sentence.\n";
        let delta = after.find("Intro.").unwrap() - before.find("Intro.").unwrap();
        exact_at(
            match_quote(&anchor, &page(after)),
            capture_start(&anchor) + delta,
            &anchor,
        );
    }

    #[test]
    fn adopt_adding_a_frontmatter_block_keeps_the_match_exact() {
        let before = "Intro.\n\nKeep this sentence.\n";
        let anchor = quote_anchor_first(before, "Keep this sentence.");
        let after = format!("---\nid: 0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a\n---\n{before}");
        let body_start = FrontmatterBlock::detect(after.as_bytes()).body_start();
        exact_at(
            match_quote(&anchor, &page(after)),
            capture_start(&anchor) + body_start,
            &anchor,
        );
    }

    #[test]
    fn a_context_unique_quote_after_an_insertion_is_moved() {
        let before = "Build:\n\nRun make.\n\nDeploy:\n\nRun make.\n";
        let anchor = quote_anchor(before, "Run make.", &[], 1);
        let insertion = "New intro paragraph.\n\n";
        // The clipped 28-byte prefix excludes the earlier occurrence.
        let result = match_quote(&anchor, &page(format!("{insertion}{before}")));
        moved_at(result, capture_start(&anchor) + insertion.len(), &anchor);
    }

    #[test]
    fn identical_copies_with_identical_context_are_ambiguous() {
        let unit = format!("{}\n\nRun make.\n{}\n\n", "x".repeat(78), "x".repeat(78));
        let before = format!("{unit}{unit}");
        let anchor = quote_anchor(&before, "Run make.", &[], 1);
        let result = match_quote(&anchor, &page(before));
        ambiguous_at(result, &[80, 250], 9);
    }

    #[test]
    fn offset_never_breaks_an_ambiguity_tie() {
        let unit = format!("{}\n\nRun make.\n{}\n\n", "x".repeat(78), "x".repeat(78));
        let before = format!("{unit}{unit}");
        let anchor = quote_anchor(&before, "Run make.", &[], 1);
        let after = format!("{}\n\n{before}", "z".repeat(168));
        let result = match_quote(&anchor, &page(after));
        ambiguous_at(result, &[250, 420], 9);
    }

    #[test]
    fn a_substring_of_a_longer_paragraph_is_exact() {
        let before = "The quick brown fox jumps over the lazy dog.\n";
        let anchor = quote_anchor_first(before, "brown fox");
        exact_at(
            match_quote(&anchor, &page(before)),
            capture_start(&anchor),
            &anchor,
        );
    }

    #[test]
    fn a_quote_now_spanning_the_frontmatter_boundary_is_changed() {
        let before = "---\nKeep this line.\n";
        let anchor = quote_anchor_first(before, "---\nKeep");
        let after = "---\nKeep this line.\n---\nTail.\n";
        assert_eq!(match_quote(&anchor, &page(after)), changed_at_line(1));
    }

    #[test]
    fn a_page_anchor_is_page_level() {
        let anchor = Anchor::Page {
            content_hash: zero_hash(),
            commit: None,
        };
        assert_eq!(
            Reanchor::r#match(&anchor, &page("page")).unwrap(),
            AnchorMatch::PageLevel
        );
    }

    #[test]
    fn a_reattachment_matches_its_current_text() {
        let before = "Old wording.\n";
        let after = "New wording.\n";
        let original = quote_anchor_first(before, "Old wording.");
        let replacement = quote_anchor_first(after, "New wording.");
        let reattachment = reattachment(&replacement);
        let effective = effective_anchor(&Anchor::Quote(original), Some(&reattachment));
        exact_at(
            Reanchor::r#match(&effective, &page(after)).unwrap(),
            capture_start(&replacement),
            &replacement,
        );
    }

    #[test]
    fn the_original_anchor_stays_changed_beside_its_reattachment() {
        let before = "Old wording.\n";
        let after = "New wording.\n";
        let original = quote_anchor_first(before, "Old wording.");
        let replacement = quote_anchor_first(after, "New wording.");
        let _reattachment = reattachment(&replacement);
        assert_eq!(match_quote(&original, &page(after)), changed_at_line(1));
    }

    #[test]
    fn broken_context_at_the_same_offset_is_exact() {
        let before = "Alpha.\n\nTarget sentence.\n\nOmega.\n";
        let after = "Gamma.\n\nTarget sentence.\n\nDelta.\n";
        let anchor = quote_anchor_first(before, "Target sentence.");
        exact_at(
            match_quote(&anchor, &page(after)),
            capture_start(&anchor),
            &anchor,
        );
    }

    #[test]
    fn broken_context_elsewhere_is_moved() {
        let before = "Alpha.\n\nTarget sentence.\n\nOmega.\n";
        let after = "Gamma.\n\nNew line.\n\nTarget sentence.\n\nDelta.\n";
        let anchor = quote_anchor_first(before, "Target sentence.");
        moved_at(match_quote(&anchor, &page(after)), 19, &anchor);
    }

    #[test]
    fn broken_context_with_two_bare_copies_is_ambiguous() {
        let before = "Alpha.\n\nTarget sentence.\n\nOmega.\n";
        let after = "Gamma.\n\nTarget sentence.\n\nTarget sentence.\n\nDelta.\n";
        let anchor = quote_anchor_first(before, "Target sentence.");
        let result = match_quote(&anchor, &page(after));
        ambiguous_at(result, &[8, 26], 16);
    }

    #[test]
    fn a_one_byte_quote_with_5000_occurrences_is_ambiguous_and_truncated() {
        let capture = capture("x".to_owned(), String::new(), String::new(), 0, 1, 1);
        let anchor = Quote {
            content_hash: zero_hash(),
            commit: None,
            capture,
        };
        let result = match_quote(&anchor, &page("x".repeat(5_000)));
        assert_eq!(
            result,
            AnchorMatch::Ambiguous(Ambiguous {
                count: 5_000,
                candidates: (0..AnchorLimits::MAX_CANDIDATES)
                    .map(|it| MatchRange {
                        byte_start: it,
                        byte_end: it + 1
                    })
                    .collect(),
                truncated: true,
            })
        );
    }

    #[test]
    fn a_crlf_quote_on_a_crlf_page_moves() {
        let before = "Build:\r\n\r\nRun make.\r\n\r\nDeploy:\r\n\r\nRun make.\r\n";
        let anchor = quote_anchor(before, "Run make.", &[], 1);
        let insertion = "New intro paragraph.\r\n\r\n";
        moved_at(
            match_quote(&anchor, &page(format!("{insertion}{before}"))),
            capture_start(&anchor) + insertion.len(),
            &anchor,
        );
    }

    #[test]
    fn a_multibyte_quote_moves_by_the_inserted_byte_count() {
        let before = "前文\n\n😀 café 漢字\n";
        let anchor = quote_anchor_first(before, "café 漢字");
        let after = format!("é{before}");
        moved_at(
            match_quote(&anchor, &page(after)),
            capture_start(&anchor) + 2,
            &anchor,
        );
    }

    #[test]
    fn decomposed_text_does_not_match_a_composed_quote() {
        let before = "Visit café.\n";
        let anchor = quote_anchor_first(before, "café");
        let after = "Visit cafe\u{0301}.\n";
        assert_eq!(match_quote(&anchor, &page(after)), changed_at_line(1));
    }

    #[test]
    fn a_page_turned_non_strict_utf8_still_matches_bytewise() {
        let before = "The quick brown fox jumps over the lazy dog.\n";
        let anchor = quote_anchor_first(before, "brown fox");
        let after = [&[0xFF][..], before.as_bytes()].concat();
        moved_at(
            match_quote(&anchor, &page(after)),
            capture_start(&anchor) + 1,
            &anchor,
        );
    }

    #[test]
    fn context_filtered_quote_a_over_a_run_of_a_is_ambiguous() {
        let capture = capture("a".to_owned(), "a".repeat(64), "a".repeat(64), 64, 65, 1);
        let anchor = Quote {
            content_hash: zero_hash(),
            commit: None,
            capture,
        };
        let result = match_quote(&anchor, &page("a".repeat(1_048_576)));
        assert_eq!(
            result,
            AnchorMatch::Ambiguous(Ambiguous {
                count: 1_048_448,
                candidates: (64..84)
                    .map(|it| MatchRange {
                        byte_start: it,
                        byte_end: it + 1
                    })
                    .collect(),
                truncated: true,
            })
        );
    }

    fn adversarial_capture(path: HeadingPath) -> QuoteCapture {
        QuoteCapture::new(QuoteCaptureFields {
            quote: format!("{}b", "a".repeat(16_383)),
            prefix: "a".repeat(64),
            suffix: "a".repeat(64),
            byte_start: 64,
            byte_end: 16_448,
            body_start: 0,
            line: 1,
            selection: AnchorSelection::Narrowed,
            heading_path: path,
        })
        .unwrap()
    }

    // Rust has no thread interrupt. A child lets the deadline stop even a matcher stuck inside a pass.
    fn run_probe(name: &str, deadline: Duration, stdout: Stdio, body: impl FnOnce(&Path)) -> bool {
        const READY: &str = "PLAINBASE_REANCHOR_WORKER_READY";
        if let Some(ready) = std::env::var_os(READY) {
            body(Path::new(&ready));
            return true;
        }

        let temp = tempfile::tempdir().unwrap();
        let ready = temp.path().join("ready");
        let module = module_path!().split_once("::").unwrap().1;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::{name}"),
                "--nocapture",
                "--quiet",
            ])
            .env(READY, &ready)
            .stdout(stdout)
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn the matcher worker");

        // Allow setup separately so constructing the input doesn't consume the matching deadline.
        let started = Instant::now();
        while !ready.is_dir() {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("matcher worker exited before it was ready: {status}");
            }
            if started.elapsed() >= Duration::from_secs(5) {
                stop_probe(&mut child);
                panic!("matcher worker did not become ready");
            }
            thread::sleep(Duration::from_millis(5));
        }
        match wait_for_probe(&mut child, deadline) {
            Some(status) => {
                assert!(status.success(), "matcher worker failed: {status}");
                true
            }
            None => false,
        }
    }

    fn wait_for_probe(child: &mut Child, deadline: Duration) -> Option<ExitStatus> {
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                return Some(status);
            }
            let remaining = deadline.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                stop_probe(child);
                return None;
            }
            thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    }

    fn stop_probe(child: &mut Child) {
        // A worker can exit on its own as the deadline expires. Wait even if the kill races with exit.
        let killed = child.kill();
        let status = child.wait().expect("reap the matcher worker");
        assert!(
            killed.is_ok() || status.success(),
            "stop the matcher worker: {killed:?}"
        );
    }

    #[test]
    fn linear_matching_finishes_the_adversarial_quote_inside_its_deadline() {
        assert!(
            run_probe(
                "linear_matching_finishes_the_adversarial_quote_inside_its_deadline",
                Duration::from_secs(5),
                Stdio::null(),
                |ready| {
                    let anchor = Anchor::Quote(Quote {
                        content_hash: zero_hash(),
                        commit: None,
                        capture: adversarial_capture(HeadingPath::EMPTY),
                    });
                    let page = page("a".repeat(1_048_576));

                    std::fs::create_dir(ready).unwrap();
                    assert_eq!(
                        Reanchor::r#match(&anchor, &page).unwrap(),
                        changed_at_line(1)
                    );
                },
            ),
            "reanchor-linear-check did not finish within 5000 ms"
        );
    }

    #[test]
    fn a_matcher_worker_that_stalls_between_passes_is_reaped() {
        let finished = run_probe(
            "a_matcher_worker_that_stalls_between_passes_is_reaped",
            Duration::from_millis(50),
            Stdio::null(),
            |ready| {
                let anchor = quote_anchor_first("A quote", "quote");
                assert!(matches!(
                    match_quote(&anchor, &page("A quote")),
                    AnchorMatch::Exact { .. }
                ));
                std::fs::create_dir(ready).unwrap();
                // Outlast the deadline and still exit if the parent dies before stopping the worker.
                thread::sleep(Duration::from_secs(30));
            },
        );
        assert!(!finished);
    }

    /// The measurement reports 200 Discussions on an 8 MiB page. MEETS keeps re-anchoring on the read path.
    /// MISSES is valid evidence to add page-change pre-warming in a later slice. The owner also rules on pages larger
    /// than 1 MiB. The per-pass budget is `D x N / 1,048,576` milliseconds, or 1 ms per Discussion-MiB.
    /// Reaching MEETS must not involve replacing KMP, skipping the bare pass, special-casing the fixture,
    /// moving per-Discussion work into `ReanchorPage`, or shrinking the workload.
    #[test]
    fn reanchor_probe_200_discussions_on_8_mib() {
        // Kotlin enables this test only when PLAINBASE_REANCHOR_PROBE is "1"; otherwise it does not run.
        if std::env::var("PLAINBASE_REANCHOR_PROBE").as_deref() != Ok("1") {
            return;
        }
        assert!(
            run_probe(
                "reanchor_probe_200_discussions_on_8_mib",
                Duration::from_secs(64),
                Stdio::inherit(),
                measure_reanchor_probe,
            ),
            "reanchor-probe did not finish within 64000 ms"
        );
    }

    fn measure_reanchor_probe(ready: &Path) {
        let mut sections = Vec::new();
        let mut headings = Vec::new();
        for index in 0..256 {
            let number = format!("{index:04}");
            let header = format!("## Section {number}\n\n");
            let section = format!("{header}{}\n\n", "a".repeat(32_768 - header.len() - 2));
            assert_eq!(section.len(), 32_768);
            sections.push(section);
            headings.push(heading(
                &format!("section-{number}"),
                2,
                &format!("Section {number}"),
                None,
                None,
            ));
        }
        let raw = sections.concat().into_bytes();
        assert_eq!(raw.len(), 8_388_608);
        let raw_size = raw.len();
        let page = ReanchorPage::of(raw, headings);
        let path = HeadingPath {
            entries: vec![Entry::new(1, "Gone").unwrap()],
        };
        let capture = adversarial_capture(path);
        let discussions: Vec<Anchor> = (0..200)
            .map(|_| {
                Anchor::Quote(Quote {
                    content_hash: zero_hash(),
                    commit: None,
                    capture: capture.clone(),
                })
            })
            .collect();

        let mut durations = Vec::new();
        let mut last_pass_results = Vec::new();
        std::fs::create_dir(ready).unwrap();
        for pass in 0..4 {
            let started = Instant::now();
            last_pass_results = discussions
                .iter()
                .map(|it| Reanchor::r#match(it, &page).unwrap())
                .collect();
            let elapsed = started.elapsed();
            if pass > 0 {
                durations.push(elapsed);
            }
        }

        let expected = changed_at_line(1);
        assert_eq!(last_pass_results, vec![expected; 200]);
        let mut sorted = durations;
        sorted.sort();
        let median_ms = sorted[1].as_secs_f64() * 1_000.0;
        let budget_ms = 200.0 * raw_size as f64 / 1_048_576.0;
        let throughput = 2.0 * 200.0 * raw_size as f64 / 1_048_576.0 / (median_ms / 1_000.0);
        let verdict = if median_ms <= budget_ms {
            "MEETS"
        } else {
            "MISSES"
        };
        println!(
            "reanchor-probe: D=200 N={raw_size} H=256 median={median_ms:.1} budget={budget_ms:.0} ms \
             throughput={throughput:.1} MiB/s verdict={verdict}"
        );
    }
}
