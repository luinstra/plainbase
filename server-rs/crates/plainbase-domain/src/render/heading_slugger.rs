//! Port of `server/src/main/kotlin/com/plainbase/domain/render/HeadingSlugger.kt`.

use std::collections::{HashMap, HashSet};

use icu_properties::props::GeneralCategory;

use crate::compat;
use crate::content::Nfc;

/// PB-SLUG-1, the frozen heading-ID algorithm, steps 1 to 6 (the per-page dedup, step 7, lives in
/// [`HeadingIdAllocator`]).
///
/// The slugger maps a heading's *text content* to a candidate anchor id. Steps 1 to 6 are also reused
/// verbatim as the segment slugifier for canonical-URL construction: same code, with caller-chosen
/// empty-result fallbacks ([`HeadingSlugger::slugify`] takes the fallback as a parameter;
/// [`HeadingSlugger::heading_id`] hard-codes the `section` fallback for headings).
///
/// **Iteration unit (frozen):** every transform operates on Unicode code points, never UTF-16 units, so
/// surrogate pairs are never split and step 4's category classification applies to the whole code point.
/// A Rust `str` iterates scalar values, which are exactly those code points.
///
/// Pure domain code: imports only [`Nfc`] (the single NFC call site). No framework or Markdown-library type
/// appears here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HeadingSlugger;

impl HeadingSlugger {
    /// The frozen empty-result fallback for HEADING ids (step 6).
    pub const HEADING_FALLBACK: &'static str = "section";

    /// The frozen empty-result fallback for page slugs.
    pub const PAGE_FALLBACK: &'static str = "page";

    /// The frozen empty-result fallback for directory segments.
    pub const FOLDER_FALLBACK: &'static str = "folder";

    /// Runs PB-SLUG-1 steps 1 to 6 over `text`, returning the candidate id (NO dedup: that is the
    /// allocator's job). On an empty result, returns [`Self::HEADING_FALLBACK`] (`section`).
    pub fn heading_id(text: &str) -> String {
        Self::slugify(text, Self::HEADING_FALLBACK)
    }

    /// PB-SLUG-1 steps 1 to 6 as the shared slugifier (also the URL-segment slugifier). `empty_fallback`
    /// is returned when the transform yields an empty string (`section` for headings, `page`/`folder` for
    /// URLs). Output is always NFC and never contains U+0020.
    pub fn slugify(text: &str, empty_fallback: &str) -> String {
        // Kotlin's `lowercase()` is the JDK's root-locale lowercase and `Nfc` is
        // `java.text.Normalizer`, both on Unicode 16.0; `compat::lowercase` (final sigma included) and `Nfc`
        // reproduce them.
        let slug: String = Nfc::normalize(&compat::lowercase(text))
            .chars()
            .filter_map(|c| {
                if is_white_space(c) {
                    Some('-') // White_Space folds straight to a hyphen (no collapsing)
                } else {
                    is_kept(c).then_some(c)
                }
            })
            .collect();
        // Final NFC: deletion can strand a combining mark that must recompose; keeps ids NFC.
        Nfc::normalize(if slug.is_empty() {
            empty_fallback
        } else {
            &slug
        })
    }
}

/// Step 3 predicate: the Unicode `White_Space` property, **pinned by data, not by the JDK's tables**.
/// Neither `Character.isWhitespace` nor `Character.isSpaceChar` matches the property exactly:
///  - U+0085 (NEL) IS White_Space but BOTH JDK predicates return false: they would delete it;
///  - U+001C to U+001F (Cc) are NOT White_Space but `Character.isWhitespace` returns true: it would map
///    them to space, then hyphenate them, where the spec deletes them (not in step 4's keep-set).
///
/// The explicit frozen set below is the Unicode `White_Space=Yes` code points (`PropList.txt`), the 25 of
/// them and nothing else. Data-pinned so Unicode-table drift can never move the boundary.
// Kotlin holds this in a `Set` used for membership only, so its order is never observed.
// Deliberately neither `compat::is_whitespace` nor `char::is_whitespace`.
fn is_white_space(c: char) -> bool {
    matches!(
        c,
        '\u{09}'
            | '\u{0A}'
            | '\u{0B}'
            | '\u{0C}'
            | '\u{0D}'
            | '\u{20}'
            | '\u{85}'
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// Step 4 keep-set: Unicode general category Letter (Lu/Ll/Lt/Lm/Lo), Mark (Mn/Mc/Me), Decimal Number (Nd),
/// or HYPHEN-MINUS / LOW LINE. (Mirrors Ruby `[[:word:]]` = `\p{L}\p{M}\p{Nd}\p{Pc}` plus hyphen, GitHub's
/// effective keep-set, but `\p{Pc}` is narrowed here to exactly LOW LINE per the frozen spec text.) SPACE is
/// in the spec keep-set but unreachable: White_Space folds to a hyphen before this predicate runs.
fn is_kept(c: char) -> bool {
    if c == '-' || c == '_' {
        return true;
    }
    // `Character.getType` on Unicode 16.0, as JDK 25 has it.
    matches!(
        compat::character_get_type(c),
        GeneralCategory::UppercaseLetter
            | GeneralCategory::LowercaseLetter
            | GeneralCategory::TitlecaseLetter
            | GeneralCategory::ModifierLetter
            | GeneralCategory::OtherLetter
            | GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark
            | GeneralCategory::DecimalNumber
    )
}

/// PB-SLUG-1 step 7: per-page dedup with memoized next suffixes. Stateful, single-page-scoped: construct one
/// [`HeadingIdAllocator`] per page and feed it heading text in document order. All heading levels h1 to h6
/// share one namespace per page.
///
/// The probe is provably collision-free: each emitted id is recorded; a clashing candidate gets
/// `{candidate}-1`, `{candidate}-2`, ... until an unused id is found (and the probed suffix is itself
/// recorded). Used ids are never released, so remembering each candidate's next suffix skips only occupied ids
/// and preserves the naive probe's exact sequence. Deterministic, order-dependent and amortized linear.
#[derive(Debug, Clone, Default)]
pub struct HeadingIdAllocator {
    // Membership only, never iterated, so a `HashSet` keeps Kotlin's behavior.
    used: HashSet<String>,
    next_suffix: HashMap<String, u64>,
}

impl HeadingIdAllocator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Slugs `text` via [`HeadingSlugger::heading_id`], then allocates a unique id for this page.
    pub fn allocate(&mut self, text: &str) -> String {
        self.allocate_candidate(&HeadingSlugger::heading_id(text))
    }

    /// Allocates an already-slugged `candidate`, resuming at its next suffix and recording the winner.
    pub fn allocate_candidate(&mut self, candidate: &str) -> String {
        if self.used.insert(candidate.to_owned()) {
            return candidate.to_owned();
        }
        // Kotlin's `Int` counter would wrap only after 2^31 recorded probes, which no page reaches.
        let suffix = self.next_suffix.entry(candidate.to_owned()).or_insert(1);
        loop {
            let probe = format!("{candidate}-{suffix}");
            *suffix += 1;
            if self.used.insert(probe.clone()) {
                return probe;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::RngSeed;
    use std::hint::black_box;
    use std::time::{Duration, Instant};

    fn allocator_cases() -> Vec<(String, String, String)> {
        let cases: Vec<(String, String, String)> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/heading-allocator.json"
        )))
        .unwrap();
        assert_eq!(cases.len(), 32);
        cases
    }

    #[test]
    fn allocator_preserves_mixed_candidates_and_cloned_state() {
        let mut allocator = HeadingIdAllocator::default();
        for (method, input, expected) in allocator_cases() {
            let mut cloned = allocator.clone();
            for current in [&mut allocator, &mut cloned] {
                let actual = match method.as_str() {
                    "candidate" => current.allocate_candidate(&input),
                    "text" => current.allocate(&input),
                    other => panic!("unknown allocation method: {other}"),
                };
                assert_eq!(actual, expected, "{method}: {input:?}");
            }
        }
    }

    fn allocation_inputs() -> impl Strategy<Value = (bool, String)> {
        let collisions = proptest::sample::select(
            allocator_cases()
                .into_iter()
                .map(|(method, input, _)| (method == "text", input))
                .collect::<Vec<_>>(),
        );
        prop_oneof![
            6 => collisions.clone(),
            2 => (any::<bool>(), collisions, 0u8..=4)
                .prop_map(|(text, (_, input), suffix)| (text, format!("{input}-{suffix}"))),
            1 => (any::<bool>(), spicy_strings()),
        ]
    }

    fn naive_allocate(used: &mut HashSet<String>, candidate: &str) -> String {
        let mut id = candidate.to_owned();
        let mut suffix = 1u64;
        while used.contains(&id) {
            id = format!("{candidate}-{suffix}");
            suffix += 1;
        }
        used.insert(id.clone());
        id
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 1000,
            rng_seed: RngSeed::Fixed(20_261_114),
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn allocator_matches_naive_probe(
            sequence in proptest::collection::vec(allocation_inputs(), 0..=128),
        ) {
            let mut allocator = HeadingIdAllocator::new();
            let mut used = HashSet::new();
            for (text, input) in sequence {
                let candidate = if text {
                    HeadingSlugger::heading_id(&input)
                } else {
                    input.clone()
                };
                let expected = naive_allocate(&mut used, &candidate);
                let actual = if text {
                    allocator.allocate(&input)
                } else {
                    allocator.allocate_candidate(&input)
                };
                prop_assert_eq!(actual, expected, "text={}, input={:?}", text, input);
            }
        }
    }

    #[test]
    fn allocator_repeated_text_scales_linearly() {
        fn measure(texts: &[String]) -> Duration {
            let samples = std::array::from_fn::<_, 3, _>(|_| {
                let mut allocator = HeadingIdAllocator::new();
                let start = Instant::now();
                for text in texts {
                    black_box(allocator.allocate(black_box(text)));
                }
                let elapsed = start.elapsed();
                black_box(allocator);
                elapsed
            });
            let minimum = *samples.iter().min().unwrap();
            eprintln!(
                "allocator_repeated_text_scales_linearly: n={}, samples={samples:?}, min={minimum:?}",
                texts.len()
            );
            minimum
        }

        let mut n = 256;
        let baseline = loop {
            let texts = vec!["a".to_owned(); n];
            let elapsed = measure(&texts);
            if elapsed >= Duration::from_millis(20) {
                break elapsed;
            }
            n *= 2;
        };
        let texts = vec!["a".to_owned(); 4 * n];
        let scaled = measure(&texts);
        eprintln!(
            "allocator_repeated_text_scales_linearly: t(4n)/t(n)={:.3}",
            scaled.as_secs_f64() / baseline.as_secs_f64()
        );
        assert!(
            scaled < 10 * baseline,
            "allocator_repeated_text_scales_linearly: n={n}, t(n)={baseline:?}, t(4n)={scaled:?}; required t(4n) < 10 * t(n)"
        );
    }

    // ---- HeadingIdsGoldenTest: golden/heading-ids.tsv -------------------------------------------------

    /// Port of the Kotlin test helper `GoldenTsv.load`: skips blank and `#` lines, splits the rest on tabs
    /// and unescapes `\u{XXXX}` (1 to 6 hex digits) and then the two-character `\t` inside each field.
    fn load_golden(name: &str) -> Vec<Vec<String>> {
        let path = format!(
            "{}/../../../server/src/test/resources/golden/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("golden resource not found: {path}: {e}"));
        compat::lines(&text)
            .filter(|line| !(compat::is_blank(line) || line.starts_with('#')))
            .map(|line| line.split('\t').map(unescape).collect())
            .collect()
    }

    /// Kotlin `Regex("""\\u\{([0-9A-Fa-f]{1,6})}""")` replaced left to right, then `replace("\\t", "\t")`.
    fn unescape(field: &str) -> String {
        let mut out = String::with_capacity(field.len());
        let mut rest = field;
        while let Some(at) = rest.find("\\u{") {
            out.push_str(&rest[..at]);
            let tail = &rest[at + 3..];
            let digits = tail.find('}').map(|close| &tail[..close]);
            match digits
                .filter(|d| (1..=6).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                Some(digits) => {
                    // The pattern admits only 1 to 6 hex digits, so `from_str_radix` never meets
                    // the sign it would accept and Kotlin's `toInt(16)` never sees one either.
                    let cp = u32::from_str_radix(digits, 16).expect("validated hex digits");
                    out.push(char::from_u32(cp).expect("golden escapes name scalar values"));
                    rest = &tail[digits.len() + 1..];
                }
                None => {
                    out.push_str("\\u{");
                    rest = tail;
                }
            }
        }
        out.push_str(rest);
        out.replace("\\t", "\t")
    }

    #[test]
    fn the_golden_corpus_is_fully_transcribed_27_data_rows() {
        // 25 spec entries; row 18 ("a second all-punctuation heading -> section-1") is two physical golden
        // rows, plus the step-6 stranded-mark row (`A!` + U+0301 -> `á`), so the corpus has 27 data rows.
        assert_eq!(load_golden("heading-ids.tsv").len(), 27);
    }

    /// The Kotlin test generates one test per golden row, named `[$group] "$text" -> $expected`. Rows sharing
    /// a group go in document order through ONE allocator, so the dedup rows exercise suffix collisions.
    #[test]
    fn group_text_expected() {
        let mut allocators: HashMap<String, HeadingIdAllocator> = HashMap::new();
        for row in load_golden("heading-ids.tsv") {
            let (group, text) = (&row[0], &row[2]);
            let expected = Nfc::normalize(&row[3]); // ids are always NFC; normalize the literal too
            let allocator = allocators.entry(group.clone()).or_default();
            assert_eq!(
                allocator.allocate(text),
                expected,
                "[{group}] {text:?} -> {expected}"
            );
        }
    }

    #[test]
    fn unescape_matches_the_kotlin_golden_loader() {
        assert_eq!(unescape("re\\u{0301}union"), "re\u{0301}union");
        assert_eq!(unescape("Tabs\\tin"), "Tabs\tin");
        assert_eq!(unescape("\\u{1F680}x\\u{41}"), "\u{1F680}xA");
        // Not an escape: seven digits, no digits, a non-hex digit, no closing brace.
        for literal in ["\\u{1234567}", "\\u{}", "\\u{12G}", "\\u{12"] {
            assert_eq!(unescape(literal), literal);
        }
    }

    // ---- HeadingSluggerPropertyTest --------------------------------------------------------------------

    /// A generator that mixes ASCII, whitespace/punctuation, non-BMP letters (surrogate pairs in UTF-16) and
    /// combining marks, the categories PB-SLUG-1's steps must each handle. It deliberately exercises the
    /// White_Space boundary: U+0085 (NEL, White_Space the JDK predicates miss) and a U+001C control (NOT
    /// White_Space but `Character.isWhitespace` returns true), plus a ccc-220 mark (U+0323, below-attached)
    /// alongside U+0301 (ccc-230) so step 6's final NFC pass sees a canonical-reordering seam.
    const SPICY_CODEPOINTS: [char; 20] = [
        '\u{10437}', // DESERET SMALL LETTER YEE (Lo), a surrogate pair in UTF-16
        '\u{2000B}', // CJK Ext B
        '\u{1F680}', // emoji (symbol -> deleted)
        '\u{1F355}', // emoji
        '\u{0301}',  // COMBINING ACUTE (ccc 230, above)
        '\u{0303}',  // COMBINING TILDE (ccc 230, above)
        '\u{0323}',  // COMBINING DOT BELOW (ccc 220), reordering seam vs the above-marks
        ' ',
        '\t',
        '-',
        '_',
        '!',
        '#',
        '\u{00A0}', // NO-BREAK SPACE (White_Space)
        '\u{0085}', // NEL: White_Space, but BOTH JDK predicates return false
        '\u{001C}', // FILE SEPARATOR (Cc): NOT White_Space, but isWhitespace returns true
        'A',
        'z',
        '5',
        '\u{00E9}', // é precomposed
    ];

    fn string_of(chars: impl Strategy<Value = char>, max: usize) -> impl Strategy<Value = String> {
        proptest::collection::vec(chars, 0..=max).prop_map(|v| v.into_iter().collect())
    }

    /// Kotest `Arb.string(0..12, spicy).merge(Arb.string(0..16, az)).merge(Arb.string(0..12, printableAscii))
    /// .merge(Arb.string(0..10, Arb.codepoints()))`. Each `merge` picks either side evenly, hence the
    /// weights. Kotest's `codepoints()` also yields lone surrogates, which a Rust `String` cannot hold, so
    /// the last arm draws scalar values only.
    fn spicy_strings() -> impl Strategy<Value = String> {
        prop_oneof![
            1 => string_of(proptest::sample::select(SPICY_CODEPOINTS.to_vec()), 12),
            1 => string_of(proptest::char::range('a', 'z'), 16),
            2 => string_of(proptest::char::range('\u{20}', '\u{7E}'), 12),
            4 => string_of(any::<char>(), 10),
        ]
    }

    /// Mirrors HeadingSlugger's keep-set, restricted to the post-transform alphabet (no SPACE survives).
    fn allowed_in_output(c: char) -> bool {
        if c == '-' || c == '_' {
            return true;
        }
        matches!(
            compat::character_get_type(c),
            GeneralCategory::UppercaseLetter
                | GeneralCategory::LowercaseLetter
                | GeneralCategory::TitlecaseLetter
                | GeneralCategory::ModifierLetter
                | GeneralCategory::OtherLetter
                | GeneralCategory::NonspacingMark
                | GeneralCategory::SpacingMark
                | GeneralCategory::EnclosingMark
                | GeneralCategory::DecimalNumber
        )
    }

    proptest! {
        // Kotest's `checkAll` runs 1000 iterations by default; the Kotlin test sets no seed.
        #![proptest_config(ProptestConfig::with_cases(1000))]

        #[test]
        fn slugify_output_is_always_nfc(input in spicy_strings()) {
            let slug = HeadingSlugger::heading_id(&input);
            prop_assert!(Nfc::is_normalized(&slug));
        }

        #[test]
        fn slugify_output_never_contains_u_0020_space(input in spicy_strings()) {
            prop_assert!(!HeadingSlugger::heading_id(&input).contains(' '));
        }

        #[test]
        fn slugify_output_is_never_empty_fallback_guarantees_a_non_empty_id(input in spicy_strings()) {
            prop_assert!(!HeadingSlugger::heading_id(&input).is_empty());
        }

        #[test]
        fn slugify_output_contains_only_kept_code_points_no_disallowed_categories_survive(
            input in spicy_strings(),
        ) {
            let slug = HeadingSlugger::heading_id(&input);
            for c in slug.chars() {
                prop_assert!(allowed_in_output(c), "{:?} in {:?}", c, slug);
            }
        }

        #[test]
        fn allocator_never_emits_a_duplicate_for_any_input_sequence(
            sequence in proptest::collection::vec(spicy_strings(), 0..=20),
        ) {
            let mut allocator = HeadingIdAllocator::new();
            let emitted: Vec<String> = sequence.iter().map(|text| allocator.allocate(text)).collect();
            prop_assert_eq!(emitted.iter().collect::<HashSet<_>>().len(), emitted.len());
        }
    }

    // White_Space property pinned by data, not the JDK's tables. Source-pinned with literal \u escapes (NOT
    // golden bytes) so they cannot be lost to file-byte mangling. They lock the two divergences the JDK
    // predicates produced.

    #[test]
    fn u_0085_nel_is_white_space_maps_to_space_hyphen() {
        // Both Character.isWhitespace and isSpaceChar return false for U+0085; the data-pinned set
        // recognises it, so it becomes a hyphen between the letters rather than being deleted.
        assert_eq!(HeadingSlugger::heading_id("a\u{0085}b"), "a-b");
    }

    #[test]
    fn u_001c_file_separator_is_not_white_space_deleted_not_hyphenated() {
        // Character.isWhitespace returns true for U+001C to U+001F, but they are Cc and NOT in the Unicode
        // White_Space property, so step 3 leaves them; step 4 deletes them (not in keep-set).
        assert_eq!(HeadingSlugger::heading_id("a\u{001C}b"), "ab");
    }

    // Step 6: NFD input -> NFC id, source-pinned (immune to file-byte NFC mangling).

    #[test]
    fn an_nfd_heading_slugs_to_an_nfc_id_re_u_0301_union_nfc_reunion() {
        // \u escapes, not raw bytes: an editor cannot silently NFC-normalize these on save, so this
        // genuinely exercises the NFD->NFC path (the byte fragility of golden row 19).
        assert_eq!(
            HeadingSlugger::heading_id("re\u{0301}union"),
            "r\u{00E9}union"
        );
    }

    #[test]
    fn step_6_final_nfc_composes_a_deletion_stranded_mark_a_u_0301_a_acute() {
        assert_eq!(HeadingSlugger::heading_id("A!\u{0301}"), "\u{00E1}");
    }

    // ---- Rust-only pins -----------------------------------------------------------------------------------

    #[test]
    fn slugs_match_the_jdk_on_case_mapping_and_unassigned_code_points() {
        // Expected values from the compiled Kotlin `HeadingSlugger.slugify(text, "page")` on GraalVM CE
        // 25.3.4.1 (JDK 25.0.4.1, Unicode 16.0).
        let cases: &[(&str, &str)] = &[
            // U+0130 lowercases to i + U+0307, and the mark survives step 4.
            ("\u{0130}stanbul", "i\u{0307}stanbul"),
            // U+1ACF is new in Unicode 17, so Unicode 16 calls it unassigned and step 4 deletes it; the
            // stranded acute then composes with the a.
            ("a\u{1ACF}\u{0301}", "\u{00E1}"),
            // U+A7D2 is a capital letter only from Unicode 17; to the JDK it is unassigned, so it is deleted.
            ("x\u{A7D2}", "x"),
            // Full lowercase: U+1E9E capital sharp s maps to U+00DF.
            ("STRA\u{1E9E}E", "stra\u{00DF}e"),
            // Hangul jamo compose under the first NFC pass.
            ("\u{1100}\u{1161}\u{11A8}", "\u{AC01}"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                HeadingSlugger::slugify(input, HeadingSlugger::PAGE_FALLBACK),
                *expected,
                "{input:?}"
            );
        }
    }

    #[test]
    fn greek_capital_sigma_slugs_like_the_jdk() {
        // Expected values from the compiled Kotlin `HeadingSlugger.slugify(text, "page")` on GraalVM CE
        // 25.3.4.1 (JDK 25.0.4.1): `compat::lowercase` ships the JDK's final-sigma rule. Unicode's Final_Sigma
        // would give `οδος-αθηνας`, `οδος_αθηνας`, `α1σ` and `ας1α` for the first four, so these rows go red
        // if the rule is ever swapped. The last three are controls where both rules agree.
        let cases: &[(&str, &str)] = &[
            ("ΟΔΟΣ-ΑΘΗΝΑΣ", "οδοσ-αθηνας"),
            ("ΟΔΟΣ_ΑΘΗΝΑΣ", "οδοσ_αθηνας"),
            ("Α1Σ", "α1ς"),
            ("ΑΣ1Α", "ασ1α"),
            ("ΟΔΟΣ ΑΘΗΝΑΣ", "οδος-αθηνας"),
            ("ΚΟΣΜΟΣ2024", "κοσμος2024"),
            ("ΣΗΜΕΙΩΣΕΙΣ", "σημειωσεις"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                HeadingSlugger::slugify(input, HeadingSlugger::PAGE_FALLBACK),
                *expected,
                "{input:?}"
            );
        }
    }
}
