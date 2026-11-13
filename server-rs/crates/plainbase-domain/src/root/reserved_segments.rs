//! Port of `server/src/main/kotlin/com/plainbase/domain/root/ReservedSegments.kt`.

use std::sync::LazyLock;

use indexmap::IndexSet;

use crate::root::RootName;

/// The top-level segments a root may not take, checked at REGISTRATION - config load, `root add`, and the
/// `RootsConfig` snapshot constructor - and never inside [`RootName::of`]. A word added here can only refuse a NEW
/// registration; it never makes an already-persisted name unparseable. Tightening [`RootName`]'s SHAPE does exactly
/// that, and this release did tighten it, which is the asymmetry the split turns on rather than a promise it
/// breaks: a shape change is paid once, by a reindex, while a growing word list would re-break installs forever.
/// [`RootName`]'s documentation carries the full argument.
///
/// Reservation is UNCONDITIONAL. Every auth, session, setup and admin surface in the binary is registered
/// conditionally on `auth.mode`, so a mode-aware list would let an `auth.mode=off` install take `session` and
/// then break the day the operator switches to builtin.
///
/// The WORD list only buys pretty names. The real reservoir is SHAPE, which is infinite and needs no enumeration:
/// a future global surface either nests under an already-reserved aggregator (`/admin`, `/api`, `/auth`,
/// `/settings`) or takes a shape that never reaches a root. Most of that reservoir is [`RootName`]'s own grammar
/// (dots, underscores, digit-leading, single-character); the two [`ReservedSegments::PREFIXES`] and the version
/// shape are the shapes that parse as legal names and are refused here instead. That split matters because the
/// word list has a one-way ratchet on it from the first real install: growing it boot-refuses an install whose
/// root already took the new word, so it effectively freezes at 1.0 and today's generosity is the whole
/// mechanism. The shape rules carry the same ratchet, which is why they are broad now.
#[derive(Debug)]
pub struct ReservedSegments;

// hazard 3: Kotlin `setOf` keeps insertion order and `words` is public, so the order is observable. An IndexSet
// keeps the declaration order that a HashSet would scramble.
static WORDS: LazyLock<IndexSet<&'static str>> = LazyLock::new(|| {
    IndexSet::from([
        // Live non-SPA top-level routes, enforced by FrontendBundleTest via ServerTopLevel.
        "api",
        "assets",
        "browse",
        "healthz",
        "p",
        // The embedded bundle's fonts directory, enforced by FrontendBundleTest's bundle reservation row.
        "fonts",
        // Live SPA top-level routes, enforced by FrontendBundleTest via SpaTopLevel.
        "admin",
        "discussions",
        "new",
        "review",
        // Product-owned, and the stems of the prefixes below.
        "pb",
        "plainbase",
        // The former primary name is frozen into migration-stamped rows, so no live root may bind over those rows.
        "main",
        // Foreseeable cross-root auth, admin, ops and discovery surfaces: each reads as a CAPABILITY rather
        // than as content a docs corpus would own, which is why `guides`, `changelog` and `team` are not here.
        "account",
        "accounts",
        "auth",
        "callback",
        "debug",
        "embed",
        "export",
        "favicon",
        "feed",
        "graphql",
        "health",
        "import",
        "livez",
        "login",
        "logout",
        "manifest",
        "mcp",
        "metrics",
        "notifications",
        "oauth",
        "oidc",
        "openapi",
        "password",
        "preview",
        "profile",
        "readyz",
        "register",
        "robots",
        "rpc",
        "saml",
        "search",
        "session",
        "sessions",
        "settings",
        "setup",
        "signin",
        "signout",
        "sitemap",
        "sso",
        "static",
        "status",
        "users",
        "webhooks",
        "well-known",
    ])
});

impl ReservedSegments {
    /// The reserved words. `docs` is the primary root's own name, so reserving it would boot-refuse the required
    /// primary on every install. `p` is here as belt and braces only: what actually reserves the single-character
    /// namespace is [`RootName`]'s minimum length of 2, and the tests pin that.
    pub fn words() -> &'static IndexSet<&'static str> {
        &WORDS
    }

    /// Namespaces the product can grow into without touching the words again. Their stems are reserved too.
    pub const PREFIXES: &'static [&'static str] = &["pb-", "plainbase-"];

    /// Whether `name` may not be registered as a root: a reserved word (whole-name match), a reserved prefix
    /// (`startsWith`), or the version shape (whole-string match, see [`is_version_shape`]).
    pub fn is_reserved(name: &RootName) -> bool {
        let value = name.value();
        WORDS.contains(value)
            || Self::PREFIXES
                .iter()
                .any(|prefix| value.starts_with(prefix))
            || is_version_shape(value)
    }
}

/// Java `Regex("v[0-9]+").matches(value)`, hand-written: the whole string must be a `v` followed by one or more
/// ASCII digits. `[0-9]` is an explicit ASCII range, so Arabic-Indic and fullwidth digits do not match, and
/// `is_ascii_digit` rejects every byte of a multi-byte character. The bare `v` fails because the digit run is empty.
///
/// The API-version SHAPE: a `v` followed by digits and NOTHING else, so `v1` through `v999` and every longer
/// digit run are closed at once, with no enumeration and no word-list growth. Deliberately bounded: `v2beta`,
/// `v2-beta` and `v1alpha1` are legal root names and are NOT reserved. Say that plainly rather than claiming
/// every version spelling, which is the false-comment shape this rule was added to remove.
///
/// Loosening a reservation later is additive and breaks nothing; tightening one boot-refuses an install that
/// already took the name, so this is claimed now rather than argued about later.
// hazard 7: `VERSION.matches` is a whole-string match. A search for `v[0-9]+` would reserve `dev1`.
fn is_version_shape(value: &str) -> bool {
    value
        .strip_prefix('v')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reserved(raw: &str) -> bool {
        ReservedSegments::is_reserved(&RootName::require(raw).unwrap())
    }

    #[test]
    fn the_product_prefixes_are_reserved_and_so_are_their_stems() {
        assert!(reserved("pb-docs"));
        assert!(reserved("plainbase-internal"));
        assert!(reserved("pb"));
        assert!(reserved("plainbase"));
    }

    #[test]
    fn a_name_that_merely_starts_with_a_stem_is_not_reserved_the_prefix_rule_needs_the_hyphen() {
        // Without these the prefix rows pass under a bare `startsWith("pb")`, which would eat every root name
        // beginning with those letters.
        assert!(!reserved("pbx"));
        assert!(!reserved("pbdocs"));
        assert!(!reserved("plainbased"));
    }

    #[test]
    fn every_letter_v_plus_digits_spelling_is_reserved_so_an_api_version_can_never_want_a_taken_segment()
     {
        for raw in ["v1", "v2", "v10"] {
            assert!(reserved(raw), "{raw}");
        }
    }

    #[test]
    fn a_name_that_merely_starts_with_v_is_not_reserved_the_version_rule_needs_the_digits_and_nothing_after()
     {
        // Without these the version rows pass under a bare `startsWith("v")`, which would eat every root name
        // beginning with that letter.
        assert!(!reserved("vector"));
        assert!(!reserved("v1x"));
        // Bare `v` never reaches the predicate at all, and for the same reason `p` does not: minimum length 2.
        assert_eq!(RootName::of("v"), None);
    }

    #[test]
    fn the_primary_roots_own_name_is_not_reserved_or_every_install_would_boot_refuse_it() {
        assert!(!reserved("docs"));
    }

    #[test]
    fn the_former_primary_name_is_reserved_because_migration_stamps_freeze_main() {
        assert!(reserved("main"));
    }

    #[test]
    fn the_discussions_inbox_cannot_be_registered_as_a_content_root() {
        assert!(reserved("discussions"));
    }

    #[test]
    fn corpus_vocabulary_a_docs_tree_plausibly_owns_stays_legal() {
        for raw in [
            "guides",
            "notes",
            "changelog",
            "team",
            "handbook",
            "memoria",
        ] {
            assert!(!reserved(raw), "{raw}");
        }
    }

    #[test]
    fn every_word_in_the_list_is_itself_a_legal_root_name_except_the_one_the_grammar_already_reserves()
     {
        let unparseable: IndexSet<&str> = ReservedSegments::words()
            .iter()
            .copied()
            .filter(|word| RootName::of(word).is_none())
            .collect();
        assert_eq!(unparseable, IndexSet::from(["p"]));
    }

    #[test]
    fn version_matcher_agrees_with_java_regex_matches() {
        // Expected values from `java.util.regex.Pattern.compile("v[0-9]+").matcher(s).matches()` on JDK 25, the same
        // whole-input match Kotlin's `Regex.matches` makes.
        let cases: &[(&str, bool)] = &[
            ("", false),
            ("v", false),
            ("v0", true),
            ("v1", true),
            ("v01", true),
            ("v10", true),
            ("vv1", false),
            ("V1", false),
            ("v1x", false),
            ("v-1", false),
            ("v1-", false),
            ("v1\n", false),
            ("\nv1", false),
            ("x1", false),
            ("1v1", false),
            ("\u{663}", false),
            ("v\u{663}", false),
            ("v\u{ff11}", false),
            ("\u{661}\u{662}", false),
            ("v8963\u{663}0", false),
            ("v\u{663}\u{663}3a", false),
            ("va4--1", false),
            ("v318-8", false),
            ("v78-", false),
            ("v4487", true),
            ("v97", true),
            ("v8", true),
            ("v3", true),
            ("v18", true),
            ("v6", true),
            ("v0261\u{663}9", false),
        ];
        for (text, expected) in cases {
            assert_eq!(is_version_shape(text), *expected, "{text:?}");
        }
    }

    #[test]
    fn version_matcher_edges_long_digit_runs_and_a_trailing_character() {
        let forty_digits = format!("v{}", "9".repeat(40));
        assert!(is_version_shape(&forty_digits));
        assert!(!is_version_shape(&format!("{forty_digits}x")));
        assert!(!is_version_shape(""));
        assert!(!is_version_shape("v\u{e9}"));
    }

    #[test]
    fn prefixes_are_the_two_kotlin_prefixes_in_order() {
        assert_eq!(ReservedSegments::PREFIXES, ["pb-", "plainbase-"]);
    }

    #[test]
    fn words_keep_the_kotlin_set_order_and_size() {
        // Iteration order of the compiled Kotlin `ReservedSegments.words` (57 entries), read by reflection on
        // kotlin-stdlib 2.4.20 and the server classes.
        let expected = [
            "api",
            "assets",
            "browse",
            "healthz",
            "p",
            "fonts",
            "admin",
            "discussions",
            "new",
            "review",
            "pb",
            "plainbase",
            "main",
            "account",
            "accounts",
            "auth",
            "callback",
            "debug",
            "embed",
            "export",
            "favicon",
            "feed",
            "graphql",
            "health",
            "import",
            "livez",
            "login",
            "logout",
            "manifest",
            "mcp",
            "metrics",
            "notifications",
            "oauth",
            "oidc",
            "openapi",
            "password",
            "preview",
            "profile",
            "readyz",
            "register",
            "robots",
            "rpc",
            "saml",
            "search",
            "session",
            "sessions",
            "settings",
            "setup",
            "signin",
            "signout",
            "sitemap",
            "sso",
            "static",
            "status",
            "users",
            "webhooks",
            "well-known",
        ];
        assert_eq!(
            ReservedSegments::words()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            expected
        );
    }
}
