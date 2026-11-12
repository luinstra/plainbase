//! Port of `server/src/main/kotlin/com/plainbase/domain/root/RootName.kt`.

use std::borrow::Cow;
use std::fmt;

use indexmap::IndexSet;

use crate::kt;
use crate::page::PageId;

const MIN_LENGTH: usize = 2;
const MAX_LENGTH: usize = 32;

/// A root's name: the stable identity of one document directory, used as its config key and, once it is in
/// URLs, its URL segment.
///
/// The slug is deliberately tight, `[a-z][a-z0-9]*(-[a-z0-9]+)*`, 2 to 32 chars, so a name is always a clean
/// URL segment with no encoding concerns. A root name also cannot parse as a [`PageId`], which keeps the shared
/// `/p/{segments...}` dispatcher unambiguous between bare page ids and rooted permalinks. The shape is also an
/// infinite reservoir the product can build in: a dotted, underscored, digit-leading or single-character
/// segment can never be a root name, so `/favicon.ico`, `/_internal` and `/p` are reserved forever with no list
/// to maintain. `/v2` is NOT one of them: it is a perfectly legal slug, closed instead by [`ReservedSegments`]'s
/// `v[0-9]+` rule, which is a shape too and so needs no list either.
///
/// A tight slug is NOT the same thing as an inert HOCON key, and the difference is a real bug we shipped
/// into review: `include` satisfies this regex and is also a HOCON directive. The writer therefore QUOTES
/// the key (`ManagedRootsFile.serialize`) rather than the name banning a reserved word, because the ban
/// list is the format's, it can grow, and it is not this type's business to track it.
///
/// [`ReservedSegments`] is the same argument applied to the product's own word list, and it is why the rules
/// that make a name UNPARSEABLE live here while the rules that only refuse a NEW registration (the word list,
/// the `pb-`/`plainbase-` prefixes, and the `v[0-9]+` version shape) live there. A shape THIS type rejects is
/// paid for once, by a reindex, while a growing registration refusal would turn every future addition into a
/// database that looks corrupt on an install nobody can tell to reindex.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RootName {
    // A `Cow` so that `PRIMARY` can be a `const`; every other value is owned.
    value: Cow<'static, str>,
}

impl RootName {
    /// The reserved, REQUIRED primary root (ADR-0011 D1): config validation demands it, the CLI refuses to
    /// remove or rename it, and `main` is reserved so no live root can bind over its migration stamps.
    pub const PRIMARY: RootName = RootName {
        value: Cow::Borrowed("docs"),
    };

    /// Builds a [`RootName`] from `raw`, or returns `None` unless it matches the slug rule and is not
    /// page-id-shaped.
    pub fn of(raw: &str) -> Option<RootName> {
        // hazard 1: Kotlin `length` counts UTF-16 units. The slug is ASCII-only, so this only decides between
        // inputs the slug check already rejects; it is counted the Kotlin way anyway.
        let length_fits = (MIN_LENGTH..=MAX_LENGTH).contains(&kt::utf16_len(raw));
        // The page-id guard is NOT subsumed by the shape rules: "a".repeat(32) satisfies every one of them
        // and is a valid 32-hex page id, so this is the only thing that rejects it.
        (length_fits && is_slug(raw) && PageId::of(raw).is_none()).then(|| RootName {
            value: Cow::Owned(raw.to_owned()),
        })
    }

    /// Like [`RootName::of`] but fails when the slug is invalid or the value parses as a page id.
    // hazard 11: Kotlin throws IllegalArgumentException. No caller traced here contains it. Callers in the
    // Kotlin tree: RootNameColumnAdapter.kt:13 (the SQLDelight row decode, no catch in that file),
    // Fts5SearchProvider.kt:134 and :202 (no catch in that file), and JdbcDiscussionRows.kt:278 and :298 (the
    // row mappers `discussionRow` and `entryRow`). The only catch in JdbcDiscussionRows.kt is `jdbcCall`
    // (:202-206), which catches SQLException and so would not contain this. Which callers reach the row
    // mappers inside `jdbcCall` was not traced. What contains the exception above those files was not traced.
    pub fn require(raw: &str) -> Result<RootName, RootNameError> {
        RootName::of(raw).ok_or_else(|| RootNameError::Invalid {
            raw: raw.to_owned(),
        })
    }

    /// The REGISTERED name `raw` denotes, or `None` when `raw` is not a legal slug OR names no root in
    /// `roots`: the ONE wire-string root resolution, shared by every surface that lets a client name a root
    /// (`POST /pages` and the shared propose parser), each answering 400 `invalid_root` on `None`.
    ///
    /// PURE by design: it takes the name SET, never the registry, so the transport-neutral propose parser
    /// stays CALL-FREE and the two entries cannot drift into two hand-rolled two-step checks.
    pub fn registered(raw: &str, roots: &IndexSet<RootName>) -> Option<RootName> {
        RootName::of(raw).filter(|name| roots.contains(name))
    }

    /// The name's text, Kotlin `RootName.value`.
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// Kotlin `toString()`: the name's text.
impl fmt::Display for RootName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value)
    }
}

/// Why [`RootName::require`] refused its input. The message is the Kotlin `require` message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RootNameError {
    #[error(
        "not a valid root name: '{raw}' (a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)*, 2-32 chars, and must not parse as a page id)"
    )]
    Invalid { raw: String },
}

/// Java `Regex("[a-z][a-z0-9]*(-[a-z0-9]+)*").matches(value)`, hand-written because the `regex` crate is not a
/// dependency. Java's `matches` requires the whole string to match, `[a-z]` and `[a-z0-9]` are ASCII ranges
/// with no case folding, and `-` is the only separator. Splitting on `-` leaves segments with no `-` inside, so
/// the pattern holds exactly when the head segment starts with a lowercase letter and holds only lowercase
/// letters and digits, and every later segment is non-empty and holds only lowercase letters and digits. The
/// empty string fails (its head is empty), and so does a leading, trailing or doubled hyphen (an empty segment).
// Letter-leading, no trailing hyphen, no doubled hyphen. This pattern and its 2-32 bound are spelled out again in
// eight hand-maintained places: five operator-facing messages (`RootNameError`'s message here, private
// `RootsConfigParser.parseRoot` in `ConfigDecoder.kt`, the `auth.agentDirectCommit.roots` refusal, and
// `root add`/`root remove`) and three doc copies (`docs/configuration.md`'s shape paragraph AND its
// boot-validation bullets, plus ADR-0011's URL-grammar supersession note). Different frames with different key
// names, so they are copies rather than one awkward shared string. Three of the five MESSAGES are asserted by
// tests (`RootNameTest`, `RootsConfigTest`, `RootCommandTest`); nothing gates the three doc copies. Changing the
// rule means editing all eight by hand, plus the `RootName` documentation and the tests' own restatements of the
// pattern (`RootNameTest`, and `reference_accepts` below).
// hazard 7: `Regex.matches` is a whole-string match; this function is that match, not a search.
fn is_slug(value: &str) -> bool {
    let mut segments = value.split('-');
    let Some(head) = segments.next() else {
        return false;
    };
    let head_ok = head.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && head
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    head_ok
        && segments.all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// An independent reading of the slug rule for the property tests: a character state machine rather than
    /// a split, so the property does not check `is_slug` against itself.
    fn reference_accepts(raw: &str) -> bool {
        #[derive(PartialEq)]
        enum State {
            Start,
            Word,
            Hyphen,
        }
        if !(MIN_LENGTH..=MAX_LENGTH).contains(&raw.encode_utf16().count()) {
            return false;
        }
        let mut state = State::Start;
        for c in raw.chars() {
            state = match (state, c) {
                (State::Start, 'a'..='z') => State::Word,
                (State::Word, 'a'..='z' | '0'..='9') => State::Word,
                (State::Word, '-') => State::Hyphen,
                (State::Hyphen, 'a'..='z' | '0'..='9') => State::Word,
                _ => return false,
            };
        }
        state == State::Word && PageId::of(raw).is_none()
    }

    #[test]
    fn valid_slugs_construct_and_round_trip_their_text() {
        for raw in ["main", "ab", "a-b-1", "memoria", &"g".repeat(32)] {
            let name = RootName::of(raw).expect("valid slug");
            assert_eq!(name.value(), raw);
            assert_eq!(name.to_string(), raw);
        }
    }

    #[test]
    fn invalid_slugs_cannot_be_constructed() {
        let refused = [
            "",
            "Main",
            "-a",
            "a_b",
            "a/b",
            "caf\u{e9}",
            "a b",
            &"a".repeat(33),
            "a",
            "0",
            "9lives",
            "p",
            "a-",
            "a--b",
        ];
        for raw in refused {
            assert_eq!(RootName::of(raw), None, "{raw:?}");
        }
    }

    #[test]
    fn require_throws_naming_the_slug_rule_where_of_returns_null() {
        let failure = RootName::require("Not-Valid").unwrap_err().to_string();
        assert!(failure.contains("Not-Valid"), "{failure}");
        assert!(failure.contains("[a-z][a-z0-9]*(-[a-z0-9]+)*"), "{failure}");
        assert_eq!(RootName::require("docs").unwrap(), RootName::PRIMARY);
        // Expected message from the compiled Kotlin `RootName.require("p")` (kotlin-stdlib 2.4.20).
        assert_eq!(
            RootName::require("p").unwrap_err().to_string(),
            "not a valid root name: 'p' (a lowercase slug [a-z][a-z0-9]*(-[a-z0-9]+)*, 2-32 chars, and must not parse as a page id)"
        );
    }

    #[test]
    fn primary_is_the_reserved_primary() {
        assert_eq!(RootName::PRIMARY.value(), "docs");
        assert_eq!(RootName::of("docs"), Some(RootName::PRIMARY));
    }

    proptest! {
        // Kotest checkAll draws 1000 cases from Arb.string(0..40), whose default alphabet is printable ASCII (32..126).
        #![proptest_config(ProptestConfig::with_cases(1000))]

        #[test]
        fn of_never_accepts_a_string_the_slug_rule_rejects_property(raw in "[ -~]{0,40}") {
            prop_assert_eq!(RootName::of(&raw).is_some(), reference_accepts(&raw));
        }

        #[test]
        fn of_never_accepts_a_string_the_slug_rule_rejects_property_over_slug_like_text(raw in "[a-z0-9_ -]{0,40}") {
            prop_assert_eq!(RootName::of(&raw).is_some(), reference_accepts(&raw));
        }

        #[test]
        fn of_accepts_every_in_rule_string_property_over_the_slug_alphabet(
            length in 2usize..=32,
            seed in 0usize..37,
        ) {
            // Head and tail are drawn WITHOUT the hyphen: a name may not start or end with one. Doubled hyphens are
            // unreachable here by construction (the body's indices walk the alphabet consecutively and '-' occupies
            // exactly one of them), so the no-`--` rule is pinned by the "a--b" literal above and by nothing here.
            let alphabet: Vec<char> = ('a'..='z').chain('0'..='9').chain(['-']).collect();
            let edges: Vec<char> = ('a'..='z').chain('0'..='9').collect();
            let head = char::from(b'a' + (seed % 26) as u8);
            let body: String = (0..length - 2)
                .map(|i| alphabet[(seed + i) % alphabet.len()])
                .collect();
            let tail = edges[(seed + length) % edges.len()];
            let raw = format!("{head}{body}{tail}");
            if PageId::of(&raw).is_none() {
                prop_assert_eq!(RootName::of(&raw).map(|name| name.value().to_owned()), Some(raw.clone()));
            }
        }
    }

    #[test]
    fn the_deterministic_32_hex_overlap_witness_is_rejected() {
        assert_eq!(RootName::of(&"a".repeat(32)), None);
    }

    proptest! {
        // Kotest checkAll draws 1000 cases from Arb.string(0..40), whose default alphabet is printable ASCII (32..126).
        #![proptest_config(ProptestConfig::with_cases(1000))]

        #[test]
        fn every_generated_32_hex_page_id_shape_is_rejected_as_a_root_name(hex32 in "[0-9a-f]{32}") {
            prop_assert_eq!(RootName::of(&hex32), None);
        }

        #[test]
        fn every_accepted_root_name_is_rejected_by_the_page_id_parser(raw in "[ -~]{0,40}") {
            if RootName::of(&raw).is_some() {
                prop_assert_eq!(PageId::of(&raw), None);
            }
        }
    }

    #[test]
    fn slug_matcher_agrees_with_java_regex_matches() {
        // Expected values from `java.util.regex.Pattern.compile("[a-z][a-z0-9]*(-[a-z0-9]+)*").matcher(s).matches()`,
        // the call Kotlin's `Regex.matches` makes on the JVM (JDK 25). The version column is the same run's
        // `v[0-9]+` result, which `reserved_segments` checks against the same strings.
        let cases: &[(&str, bool, bool)] = &[
            ("", false, false),
            ("a", true, false),
            ("ab", true, false),
            ("a-b", true, false),
            ("a--b", false, false),
            ("-a", false, false),
            ("a-", false, false),
            ("9", false, false),
            ("9a", false, false),
            ("A", false, false),
            ("Ab", false, false),
            ("a_b", false, false),
            ("a b", false, false),
            ("a/b", false, false),
            ("a.b", false, false),
            ("v", true, false),
            ("v0", true, true),
            ("v1", true, true),
            ("v01", true, true),
            ("v10", true, true),
            ("vv1", true, false),
            ("V1", false, false),
            ("v1x", true, false),
            ("v-1", true, false),
            ("v1-", false, false),
            ("v1\n", false, false),
            ("\nv1", false, false),
            ("x1", true, false),
            ("1v1", false, false),
            ("\u{e9}", false, false),
            ("a\u{e9}", false, false),
            ("\u{e9}1", false, false),
            ("a\u{663}", false, false),
            ("v\u{663}", false, false),
            ("\u{663}", false, false),
            ("\u{ff41}", false, false),
            ("a\u{ff11}", false, false),
            ("v\u{ff11}", false, false),
            ("a\u{301}", false, false),
            ("a\u{b2}", false, false),
            ("\u{661}\u{662}", false, false),
            ("pb-", false, false),
            ("pb-x", true, false),
            ("pb", true, false),
            ("plainbase-", false, false),
            ("\u{3a9}mega", false, false),
            ("aa", true, false),
            ("\u{10000}", false, false),
            ("a\u{10000}", false, false),
            ("a\u{1d7ce}", false, false),
            ("\u{0}a", false, false),
            ("a\u{0}", false, false),
            ("z", true, false),
            ("c", true, false),
            ("b", true, false),
            ("x", true, false),
            ("y", true, false),
            ("9\u{663}ax\u{ff11}\n\u{2010}c--x\u{663}", false, false),
            ("coch6qtdou25d-r6253scszvpnbbp5o", true, false),
            ("qhoc1gjfertf4w8d84wsbm8o", true, false),
            ("wce-1cc8skbybaffquw0vv0sw-90vkwl55zi", true, false),
            ("5sc1zoz-tw3x9vksy--z9-rwqtc7gjo4fk", false, false),
            ("8lk-0bw98lkhwqj0-vdgbwv0op6kqxr", false, false),
            ("-8ni3msu382xqastl3s0hk", false, false),
            ("0snn5urv1-pbwn4e3m283e5xgaouobermj", false, false),
            ("2avfj7uyn7ig7m81abko3ag8cni", false, false),
            ("9uordstgmy24e6im88c3eo60cugt4l98k", false, false),
            ("26o4jmwpoax3nts-t-qjdv8f9yb4f-tsywl4", false, false),
            ("s24279q6ss6io3bn8n2a2te1-", false, false),
            ("v4487", true, true),
            ("v97", true, true),
            ("v8963\u{663}0", false, false),
            ("v318-8", true, false),
            ("va4--1", false, false),
            ("v\u{663}\u{663}3a", false, false),
            ("v76", true, true),
            ("v2a-80", true, false),
            ("v78-", false, false),
            ("v8", true, true),
            ("v\u{663}31", false, false),
            ("v3", true, true),
            ("v18", true, true),
            ("v6", true, true),
            ("v0261\u{663}9", false, false),
        ];
        for (text, slug, _) in cases {
            assert_eq!(is_slug(text), *slug, "{text:?}");
        }
        // Long runs, built with `repeat` so the lengths are exact: 31 to 34 characters (the cap is 32).
        let long_cases = [
            ("a".repeat(31), true),
            ("a".repeat(32), true),
            ("a".repeat(33), true),
            ("a".repeat(34), true),
            ("ab".repeat(16), true),
            ("ab".repeat(16) + "a", true),
            ("ab".repeat(15) + "-a", true),
            ("a".repeat(31) + "-", false),
            ("a-".to_owned() + &"b".repeat(29), true),
            ("a-".to_owned() + &"b".repeat(30), true),
        ];
        for (text, slug) in long_cases {
            assert_eq!(is_slug(&text), slug, "{text:?}");
        }
    }

    #[test]
    fn slug_matcher_edges_empty_non_ascii_letter_non_ascii_digit_and_length() {
        assert!(!is_slug(""));
        assert!(!is_slug("\u{e9}a"));
        assert!(!is_slug("a\u{663}"));
        assert!(RootName::of(&"g".repeat(32)).is_some());
        assert!(RootName::of(&"g".repeat(33)).is_none());
        assert!(RootName::of(&"g".repeat(2)).is_some());
        assert!(RootName::of("g").is_none());
    }

    #[test]
    fn registered_takes_the_name_only_when_it_is_a_legal_slug_in_the_set() {
        let roots: IndexSet<RootName> = [RootName::PRIMARY, RootName::require("notes").unwrap()]
            .into_iter()
            .collect();
        assert_eq!(
            RootName::registered("notes", &roots),
            Some(RootName::require("notes").unwrap())
        );
        assert_eq!(RootName::registered("absent", &roots), None);
        assert_eq!(RootName::registered("Not-Valid", &roots), None);
    }
}
