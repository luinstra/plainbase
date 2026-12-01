//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/KmpMatcher.kt`.

use aho_corasick::{AhoCorasick, AhoCorasickKind, MatchKind};

/// Finds overlapping byte matches within a bounded source range.
#[derive(Debug)]
pub struct KmpMatcher {
    matcher: Result<AhoCorasick, KmpMatcherError>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KmpMatcherError {
    #[error("Failed requirement.")]
    EmptyPattern,
    #[error("Failed requirement.")]
    Range,
    #[error("Failed to build matcher: {0}")]
    Build(String),
}

/// Kotlin `KmpMatcher.Occurrences`: the match count and the first `keep` match starts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Occurrences {
    pub count: usize,
    pub first: Vec<usize>,
}

impl KmpMatcher {
    pub fn new(pattern: &[u8]) -> Self {
        let matcher = if pattern.is_empty() {
            Err(KmpMatcherError::EmptyPattern)
        } else {
            // Avoid the default DFA's slow construction on long repeated prefixes.
            AhoCorasick::builder()
                .kind(Some(AhoCorasickKind::ContiguousNFA))
                .match_kind(MatchKind::Standard)
                .build([pattern])
                .map_err(|error| KmpMatcherError::Build(error.to_string()))
        };
        Self { matcher }
    }

    /// Finds overlapping byte matches wholly within the half-open window `[from, until)`.
    ///
    /// Kotlin defaults `keep` to `AnchorLimits.MAX_CANDIDATES`; Rust has no default arguments, so every call names it.
    pub fn scan(
        &self,
        text: &[u8],
        from: usize,
        until: usize,
        keep: usize,
    ) -> Result<Occurrences, KmpMatcherError> {
        let matcher = self.matcher.as_ref().map_err(Clone::clone)?;
        let window = text.get(from..until).ok_or(KmpMatcherError::Range)?;

        let mut count = 0;
        let mut first = Vec::with_capacity(keep.min(window.len()));
        for found in matcher.find_overlapping_iter(window) {
            count += 1;
            if first.len() < keep {
                first.push(from + found.start());
            }
        }
        Ok(Occurrences { count, first })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discussion::AnchorLimits;
    use proptest::prelude::*;
    use proptest::test_runner::RngSeed;

    type ScanCase = (String, usize, usize, String, Vec<usize>);
    type ContextCase = (String, usize, String, String, String, Vec<usize>);

    fn scan(text: &[u8], from: usize, until: usize, pattern: &[u8], keep: usize) -> Occurrences {
        KmpMatcher::new(pattern)
            .scan(text, from, until, keep)
            .unwrap()
    }

    fn naive(text: &[u8], from: usize, until: usize, pattern: &[u8]) -> Vec<usize> {
        (from..=until)
            .filter(|&start| start + pattern.len() <= until && matches_at(text, start, pattern))
            .collect()
    }

    fn matches_at(text: &[u8], start: usize, pattern: &[u8]) -> bool {
        start + pattern.len() <= text.len() && text[start..start + pattern.len()] == *pattern
    }

    fn naive_context(
        text: &[u8],
        body_start: usize,
        quote: &[u8],
        prefix: &[u8],
        suffix: &[u8],
    ) -> Vec<usize> {
        (body_start..=text.len())
            .filter(|&start| {
                start + quote.len() <= text.len()
                    && matches_at(text, start, quote)
                    && start
                        .checked_sub(prefix.len())
                        .is_some_and(|at| at >= body_start && matches_at(text, at, prefix))
                    && matches_at(text, start + quote.len(), suffix)
            })
            .collect()
    }

    fn assert_occurrences(actual: &Occurrences, expected: &[usize], keep: usize) {
        assert_eq!(actual.count, expected.len());
        assert_eq!(actual.first, expected[..expected.len().min(keep)]);
    }

    fn assert_context(
        text: &[u8],
        body_start: usize,
        quote: &[u8],
        prefix: &[u8],
        suffix: &[u8],
        expected: &[usize],
    ) {
        let pattern = [prefix, quote, suffix].concat();
        let mut actual = scan(
            text,
            body_start,
            text.len(),
            &pattern,
            AnchorLimits::MAX_CANDIDATES,
        );
        for start in &mut actual.first {
            *start += prefix.len();
        }
        assert_occurrences(&actual, expected, AnchorLimits::MAX_CANDIDATES);
    }

    #[test]
    fn overlapping_matches_are_counted() {
        let found = scan(b"banana", 0, 6, b"ana", AnchorLimits::MAX_CANDIDATES);
        assert_eq!(found.count, 2);
        assert_eq!(found.first, [1, 3]);
    }

    #[test]
    fn matcher_is_reused_across_windows_and_pages() {
        let matcher = KmpMatcher::new(b"aba");
        assert_eq!(
            matcher.scan(b"abababa", 0, 7, 2).unwrap(),
            Occurrences {
                count: 3,
                first: vec![0, 2],
            }
        );
        assert_eq!(matcher.scan(b"abababa", 1, 6, 5).unwrap().first, [2]);
        assert_eq!(matcher.scan(b"xaba", 0, 4, 5).unwrap().first, [1]);
    }

    #[test]
    fn invalid_patterns_and_windows_return_typed_errors() {
        assert_eq!(
            KmpMatcher::new(b"").scan(b"a", 0, 1, 1),
            Err(KmpMatcherError::EmptyPattern)
        );
        let matcher = KmpMatcher::new(b"a");
        for (from, until) in [(2, 1), (0, 2)] {
            assert_eq!(
                matcher.scan(b"a", from, until, 1),
                Err(KmpMatcherError::Range)
            );
        }
    }

    #[test]
    fn stored_build_errors_are_returned_by_scan() {
        let error = KmpMatcherError::Build("state identifier overflow".to_owned());
        let matcher = KmpMatcher {
            matcher: Err(error.clone()),
        };
        assert_eq!(matcher.scan(b"a", 0, 1, 1), Err(error));
    }

    #[test]
    fn matches_crossing_either_window_edge_are_excluded() {
        let text = b"xabcx";
        assert_eq!(
            scan(text, 2, 4, b"ab", AnchorLimits::MAX_CANDIDATES).count,
            0
        );
        assert_eq!(
            scan(text, 1, 3, b"bc", AnchorLimits::MAX_CANDIDATES).count,
            0
        );
    }

    #[test]
    fn a_pattern_longer_than_its_window_has_no_matches() {
        assert_eq!(
            scan(b"abc", 0, 2, b"abc", AnchorLimits::MAX_CANDIDATES).count,
            0
        );
    }

    #[test]
    fn the_first_list_is_capped_without_capping_the_count() {
        let found = scan(b"aaaaa", 0, 5, b"a", 2);
        assert_eq!(found.count, 5);
        assert_eq!(found.first, [0, 1]);
    }

    #[test]
    fn kmp_agrees_with_a_naive_matcher() {
        // The Kotlin test's `Random(seed)` inputs, frozen; the row index is the seed.
        let cases: Vec<ScanCase> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion/kotlin_scan.jsonl"
        ))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
        assert_eq!(cases.len(), 1000);
        for (seed, (text, from, until, pattern, expected)) in cases.into_iter().enumerate() {
            let (text, pattern, expected) =
                (text.as_bytes(), pattern.as_bytes(), expected.as_slice());
            assert_eq!(naive(text, from, until, pattern), expected, "seed {seed}");
            let actual = scan(text, from, until, pattern, AnchorLimits::MAX_CANDIDATES);
            assert_occurrences(&actual, expected, AnchorLimits::MAX_CANDIDATES);
        }
    }

    #[test]
    fn context_filtering_agrees_with_a_naive_per_occurrence_pass() {
        // The Kotlin test's `Random(seed)` inputs, frozen; the row index is the seed.
        let cases: Vec<ContextCase> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion/kotlin_context.jsonl"
        ))
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
        assert_eq!(cases.len(), 1000);
        for (seed, (text, body_start, quote, prefix, suffix, expected)) in
            cases.into_iter().enumerate()
        {
            let (text, quote, prefix, suffix, expected) = (
                text.as_bytes(),
                quote.as_bytes(),
                prefix.as_bytes(),
                suffix.as_bytes(),
                expected.as_slice(),
            );
            assert_eq!(
                naive_context(text, body_start, quote, prefix, suffix),
                expected,
                "seed {seed}"
            );
            assert_context(text, body_start, quote, prefix, suffix, expected);
        }
    }

    fn byte() -> impl Strategy<Value = u8> {
        prop_oneof![4 => Just(b'a'), 4 => Just(b'b'), 1 => any::<u8>()]
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 1000,
            rng_seed: RngSeed::Fixed(0),
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn generated_matches_agree_with_a_naive_matcher(
            text in proptest::collection::vec(byte(), 0..201),
            pattern in proptest::collection::vec(byte(), 1..9),
            left in any::<usize>(),
            right in any::<usize>(),
            keep in 0usize..=AnchorLimits::MAX_CANDIDATES + 1,
        ) {
            let from = left % (text.len() + 1);
            let until = from + right % (text.len() - from + 1);
            let expected = naive(&text, from, until, &pattern);
            let actual = scan(&text, from, until, &pattern, keep);
            assert_occurrences(&actual, &expected, keep);
        }

        #[test]
        fn generated_context_filtering_agrees_with_a_naive_per_occurrence_pass(
            text in proptest::collection::vec(byte(), 0..201),
            quote in proptest::collection::vec(byte(), 1..9),
            prefix in proptest::collection::vec(byte(), 0..9),
            suffix in proptest::collection::vec(byte(), 0..9),
            body_choice in any::<usize>(),
        ) {
            let body_start = body_choice % (text.len() + 1);
            let expected = naive_context(&text, body_start, &quote, &prefix, &suffix);
            assert_context(&text, body_start, &quote, &prefix, &suffix, &expected);
        }
    }
}
