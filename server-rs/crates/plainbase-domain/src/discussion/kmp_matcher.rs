//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/KmpMatcher.kt`.

/// Finds overlapping byte matches within a bounded source range.
pub struct KmpMatcher;

/// Kotlin `KmpMatcher.Occurrences`: the match count and the first `keep` match starts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Occurrences {
    pub count: usize,
    pub first: Vec<usize>,
}

impl KmpMatcher {
    /// Finds overlapping byte matches wholly within the half-open window `[from, until)`.
    ///
    /// Kotlin defaults `keep` to `AnchorLimits.MAX_CANDIDATES`; Rust has no default arguments, so every call names it.
    pub fn scan(
        text: &[u8],
        from: usize,
        until: usize,
        pattern: &[u8],
        keep: usize,
    ) -> Occurrences {
        // hazard 11: Kotlin's `require` throws IllegalArgumentException and no caller catches it. Every caller passes
        // a non-empty pattern and a window inside `text` (Reanchor.kt:68 and :76, SelectionResolver.kt:77 and :110),
        // so a failure is a caller bug and panics with the Kotlin message. A negative `keep` cannot be a `usize`.
        assert!(!pattern.is_empty(), "Failed requirement.");
        assert!(from <= until && until <= text.len(), "Failed requirement.");

        if pattern.len() > until - from {
            return Occurrences {
                count: 0,
                first: Vec::new(),
            };
        }

        let mut failure = vec![0; pattern.len()];
        let mut matched = 0;
        for (i, &byte) in pattern.iter().enumerate().skip(1) {
            while matched > 0 && byte != pattern[matched] {
                matched = failure[matched - 1];
            }
            if byte == pattern[matched] {
                matched += 1;
            }
            failure[i] = matched;
        }

        let mut count = 0;
        let mut first = Vec::with_capacity(keep.min(until - from));
        matched = 0;
        for (offset, &byte) in text[from..until].iter().enumerate() {
            while matched > 0 && byte != pattern[matched] {
                matched = failure[matched - 1];
            }
            if byte == pattern[matched] {
                matched += 1;
            }
            if matched == pattern.len() {
                let start = from + offset + 1 - pattern.len();
                count += 1;
                if first.len() < keep {
                    first.push(start);
                }
                matched = failure[matched - 1];
            }
        }
        Occurrences { count, first }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::discussion::AnchorLimits;

    /// Kotlin `Random(seed)`: kotlin-stdlib's XorWow generator with its `nextInt(from, until)` and `nextBoolean`, so
    /// the seeded loops below draw exactly the inputs the Kotlin tests draw.
    pub(crate) struct KotlinRandom {
        x: i32,
        y: i32,
        z: i32,
        w: i32,
        v: i32,
        addend: i32,
    }

    impl KotlinRandom {
        pub(crate) fn new(seed: i32) -> Self {
            let (seed1, seed2) = (seed, seed >> 31);
            let mut random = Self {
                x: seed1,
                y: seed2,
                z: 0,
                w: 0,
                v: !seed1,
                addend: (seed1 << 10) ^ ((seed2 as u32) >> 4) as i32,
            };
            for _ in 0..64 {
                random.next_int();
            }
            random
        }

        fn next_int(&mut self) -> i32 {
            let mut t = self.x;
            t ^= ((t as u32) >> 2) as i32;
            self.x = self.y;
            self.y = self.z;
            self.z = self.w;
            let v0 = self.v;
            self.w = v0;
            t = (t ^ (t << 1)) ^ v0 ^ (v0 << 4);
            self.v = t;
            self.addend = self.addend.wrapping_add(362_437);
            t.wrapping_add(self.addend)
        }

        /// Kotlin `nextBits`: the upper `bit_count` bits of one draw, with Java's shift-by-32-is-zero rule.
        fn next_bits(&mut self, bit_count: u32) -> i32 {
            let value = self.next_int() as u32;
            (value.wrapping_shr(32 - bit_count) as i32) & ((-(bit_count as i32)) >> 31)
        }

        pub(crate) fn next_int_between(&mut self, from: i32, until: i32) -> i32 {
            assert!(until > from, "the Kotlin range check");
            let n = until.wrapping_sub(from);
            if n > 0 || n == i32::MIN {
                let rnd = if n & n.wrapping_neg() == n {
                    self.next_bits(31 - n.leading_zeros())
                } else {
                    loop {
                        let bits = ((self.next_int() as u32) >> 1) as i32;
                        let v = bits % n;
                        if bits.wrapping_sub(v).wrapping_add(n - 1) >= 0 {
                            break v;
                        }
                    }
                };
                from.wrapping_add(rnd)
            } else {
                loop {
                    let rnd = self.next_int();
                    if (from..until).contains(&rnd) {
                        return rnd;
                    }
                }
            }
        }

        pub(crate) fn next_int_until(&mut self, until: i32) -> i32 {
            self.next_int_between(0, until)
        }

        pub(crate) fn next_boolean(&mut self) -> bool {
            self.next_bits(1) != 0
        }

        /// `ByteArray(size) { if (random.nextBoolean()) 'a' else 'b' }`.
        pub(crate) fn ab_bytes(&mut self, size: i32) -> Vec<u8> {
            (0..size)
                .map(|_| if self.next_boolean() { b'a' } else { b'b' })
                .collect()
        }
    }

    fn index(value: i32) -> usize {
        usize::try_from(value).expect("a Kotlin size or index is not negative")
    }

    fn naive(text: &[u8], from: usize, until: usize, pattern: &[u8]) -> Vec<usize> {
        (from..=until)
            .filter(|&start| start + pattern.len() <= until && matches_at(text, start, pattern))
            .collect()
    }

    fn matches_at(text: &[u8], start: usize, pattern: &[u8]) -> bool {
        start + pattern.len() <= text.len() && text[start..start + pattern.len()] == *pattern
    }

    #[test]
    fn kotlin_random_draws_the_kotlin_sequence() {
        // Expected values from kotlin-stdlib 2.4.20 `Random(seed)` on JDK 25.0.2, drawn in this order.
        let cases: [(i32, [i64; 12]); 7] = [
            (0, [135, 0, 1, 6, 2, 7, 0, 208, 5, -587_880_378, 3, 165]),
            (1, [120, 1, 1, 6, 4, 7, 0, 285, 1, 970_147_242, 0, 182]),
            (-1, [93, 1, 1, 3, 1, 7, 0, 30, 14, -179_223_823, 4, 152]),
            (42, [182, 0, 1, 8, 1, 7, 0, 44, 2, 274_632_774, -3, 68]),
            (999, [49, 1, 0, 4, 3, 7, 0, 136, 1, 1_683_178_615, -1, 28]),
            (
                i32::MIN,
                [79, 1, 0, 4, 2, 7, 0, 131, 2, -1_930_336_187, 3, 82],
            ),
            (
                i32::MAX,
                [77, 0, 0, 6, 0, 7, 0, 289, 11, -1_521_124_622, -5, 230],
            ),
        ];
        for (seed, expected) in cases {
            let mut random = KotlinRandom::new(seed);
            let drawn = [
                random.next_int_between(0, 201),
                i32::from(random.next_boolean()),
                i32::from(random.next_boolean()),
                random.next_int_between(1, 9),
                random.next_int_until(5),
                random.next_int_between(7, 8),
                random.next_int_between(0, 1),
                random.next_int_between(3, 300),
                random.next_int_until(16),
                random.next_int_between(i32::MIN, i32::MAX),
                random.next_int_between(-5, 5),
                random.next_int_between(1, 301),
            ];
            assert_eq!(drawn.map(i64::from), expected, "seed {seed}");
        }
    }

    #[test]
    fn overlapping_matches_are_counted() {
        let found = KmpMatcher::scan(b"banana", 0, 6, b"ana", AnchorLimits::MAX_CANDIDATES);
        assert_eq!(found.count, 2);
        assert_eq!(found.first, [1, 3]);
    }

    #[test]
    fn matches_crossing_either_window_edge_are_excluded() {
        let text = b"xabcx";
        assert_eq!(
            KmpMatcher::scan(text, 2, 4, b"ab", AnchorLimits::MAX_CANDIDATES).count,
            0
        );
        assert_eq!(
            KmpMatcher::scan(text, 1, 3, b"bc", AnchorLimits::MAX_CANDIDATES).count,
            0
        );
    }

    #[test]
    fn a_pattern_longer_than_its_window_has_no_matches() {
        assert_eq!(
            KmpMatcher::scan(b"abc", 0, 2, b"abc", AnchorLimits::MAX_CANDIDATES).count,
            0
        );
    }

    #[test]
    fn the_first_list_is_capped_without_capping_the_count() {
        let found = KmpMatcher::scan(b"aaaaa", 0, 5, b"a", 2);
        assert_eq!(found.count, 5);
        assert_eq!(found.first, [0, 1]);
    }

    #[test]
    fn kmp_agrees_with_a_naive_matcher() {
        for seed in 0..1_000 {
            let mut random = KotlinRandom::new(seed);
            let size = random.next_int_between(0, 201);
            let text = random.ab_bytes(size);
            let pattern_size = random.next_int_between(1, 9);
            let pattern = random.ab_bytes(pattern_size);
            let from = random.next_int_until(size + 1);
            let until = random.next_int_between(from, size + 1);
            let (from, until) = (index(from), index(until));
            let expected = naive(&text, from, until, &pattern);
            let actual =
                KmpMatcher::scan(&text, from, until, &pattern, AnchorLimits::MAX_CANDIDATES);
            assert_eq!(actual.count, expected.len(), "seed {seed}");
            assert_eq!(
                actual.first,
                expected[..expected.len().min(AnchorLimits::MAX_CANDIDATES)],
                "seed {seed}"
            );
        }
    }

    #[test]
    fn context_filtering_agrees_with_a_naive_per_occurrence_pass() {
        for seed in 0..1_000 {
            let mut random = KotlinRandom::new(seed);
            let size = random.next_int_between(0, 201);
            let text = random.ab_bytes(size);
            let quote_size = random.next_int_between(1, 9);
            let quote = random.ab_bytes(quote_size);
            let prefix_size = random.next_int_between(0, 9);
            let prefix = random.ab_bytes(prefix_size);
            let suffix_size = random.next_int_between(0, 9);
            let suffix = random.ab_bytes(suffix_size);
            let body_start = index(random.next_int_until(size + 1));
            let expected: Vec<usize> = (body_start..=text.len())
                .filter(|&start| {
                    start + quote.len() <= text.len()
                        && matches_at(&text, start, &quote)
                        && start
                            .checked_sub(prefix.len())
                            .is_some_and(|at| at >= body_start && matches_at(&text, at, &prefix))
                        && matches_at(&text, start + quote.len(), &suffix)
                })
                .collect();
            let pattern = [prefix.as_slice(), &quote, &suffix].concat();
            let actual: Vec<usize> = KmpMatcher::scan(
                &text,
                body_start,
                text.len(),
                &pattern,
                AnchorLimits::MAX_CANDIDATES,
            )
            .first
            .iter()
            .map(|it| it + prefix.len())
            .collect();
            assert_eq!(
                actual,
                expected[..expected.len().min(AnchorLimits::MAX_CANDIDATES)],
                "seed {seed}"
            );
            assert_eq!(
                KmpMatcher::scan(
                    &text,
                    body_start,
                    text.len(),
                    &pattern,
                    AnchorLimits::MAX_CANDIDATES
                )
                .count,
                expected.len(),
                "seed {seed}"
            );
        }
    }
}
