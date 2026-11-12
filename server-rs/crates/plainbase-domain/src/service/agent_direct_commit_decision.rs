//! Port of `server/src/main/kotlin/com/plainbase/domain/service/AgentDirectCommitDecision.kt`.

use crate::content::{Nfc, TreePath};
use crate::kt;
use crate::repository::AgentMode;
use crate::root::RootName;

/// The PURE decision core for an agent's `PUT /api/v1/pages/{id}` write: does a COMMIT-capable agent's write to
/// `target_path` land DIRECTLY (it falls inside `agentDirectCommit.globs`), or DEGRADE to a human-reviewed proposal?
///
/// Domain-pure (no IO, no clock, no repo; covered by `DomainPurityTest`), and deliberately NOT a port: it is a total
/// function over its three inputs. `GuardedMutatingFacade` consults it on the agent DIRECT_PUT path only; the match
/// target is the SERVER-RESOLVED `current.path` the pipeline writes (never a client-supplied path), so "passes a glob
/// iff the pipeline writes there" is true BY CONSTRUCTION (the `target_path` identity).
///
/// Fail-safe direction: every ambiguity resolves to [`AgentWriteDecision::DegradeToProposal`]. A wrong degrade is an
/// unnecessary human review (safe); a wrong direct-commit is an unreviewed privileged write (escalation).
// hazard 13: Kotlin pins `decision.targetPath === targetPath`, reference identity. Both arms borrow the caller's path
// instead of owning a copy, so the identity holds by construction and `std::ptr::eq` is the Rust `===`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentWriteDecision<'a> {
    /// The write to `target_path` lands directly (a COMMIT agent, `target_path` inside an `agentDirectCommit` glob).
    DirectCommit { target_path: &'a TreePath },
    /// The write to `target_path` is filed as a proposal for human review (any non-COMMIT mode, or out-of-glob).
    DegradeToProposal { target_path: &'a TreePath },
}

/// The decision: a [`AgentMode::Commit`] agent whose `target_path` matches SOME `globs` entry declared for
/// `target_root` commits directly; every other case (`PROPOSE`/`READ_ONLY`, COMMIT out-of-glob, no glob for this
/// root, or empty `globs`) degrades to a proposal. Both arms carry `target_path` so the facade can assert reference
/// identity against the WriteIntent's path on either branch.
///
/// The root filter is what makes the per-root glob block an AUTHORIZATION boundary rather than a naming
/// convention: a pattern declared for main authorizes nothing in an extra root, and vice versa (ADR-0011 D6).
pub fn agent_write_decision<'a>(
    mode: AgentMode,
    globs: &[CommitGlob],
    target_root: &RootName,
    target_path: &'a TreePath,
) -> AgentWriteDecision<'a> {
    // The Kotlin `it.matches` is `CommitGlob.matches`, the hand-written matcher below, not `Regex.matches`.
    if mode == AgentMode::Commit
        && globs
            .iter()
            .any(|glob| glob.root == *target_root && glob.matches(target_path))
    {
        AgentWriteDecision::DirectCommit { target_path }
    } else {
        AgentWriteDecision::DegradeToProposal { target_path }
    }
}

/// Why [`CommitGlob::parse`] refused a pattern. Kotlin throws `IllegalArgumentException` with these messages, each
/// naming the bad pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
pub enum CommitGlobError {
    #[error("agentDirectCommit glob must not be blank: '{0}'")]
    Blank(String),
    #[error("agentDirectCommit glob has an empty segment: '{0}'")]
    EmptySegment(String),
    #[error("agentDirectCommit glob must not contain a '.' or '..' segment: '{0}'")]
    DotSegment(String),
}

/// A parsed, validated, NFC-normalized `agentDirectCommit.globs` pattern with a hand-rolled, case-SENSITIVE matcher
/// over [`TreePath::segments`].
///
/// Hand-rolled, NOT `java.nio.file.PathMatcher` (the security crux): PathMatcher carries the OS-default FileSystem's
/// case + separator semantics (case-INSENSITIVE on macOS, `\` on Windows), a platform-variant surface on a privilege
/// gate. Matching over the SAME `/`-separated NFC segments the content tree uses keeps the gate deterministic across
/// platforms and identical to the path the pipeline writes. No glob/path dependency (the allowlist gate forbids it).
///
/// Wildcard grammar (case-sensitive throughout, post-NFC):
///  - `*` matches zero-or-more non-`/` chars WITHIN one segment (never crosses a `/`);
///  - `?` matches exactly one non-`/` char;
///  - `**` matches ZERO OR MORE WHOLE segments: a `docs` prefix with a trailing `**` matches `docs` itself
///    (zero segments), `docs/a.md` (one), and `docs/a/b.md` (two);
///  - a plain segment matches a path segment iff byte-equal (post-NFC).
///
/// A "char" above is a Kotlin `Char`, one UTF-16 unit (see `segment_matches`).
///
/// **`root` comes from WHICH CONFIG KEY declared the pattern, never from the pattern text** (ADR-0011 D6, and this
/// is a security property, not a style choice). A colon is a legal `TreePath` segment character AND a legal glob
/// character - a directory literally named `archive:2024` indexes, serves, and is glob-matchable today - so a
/// `<root>:<pattern>` in-string grammar would silently RETARGET such an operator's existing pattern the day they add
/// a root named `archive`: revoking it in main, and granting it, unasked, inside the new root. That is a privilege
/// change produced by a version bump and nothing else. No printable separator is unambiguous against the path
/// charset, so the root arrives STRUCTURALLY instead: `auth.agentDirectCommit.globs` is main's list (unchanged
/// meaning, forever) and `auth.agentDirectCommit.roots.<name>` is the ONLY way to grant an extra root. A pattern is
/// never split on any character but the path separator.
// Kotlin's `CommitGlob` is a plain class with identity equality, so no `PartialEq` is derived.
#[derive(Debug, Clone)]
pub struct CommitGlob {
    segments: Vec<String>,
    root: RootName,
}

impl CommitGlob {
    const DOUBLE_STAR: &'static str = "**";
    const STAR: u16 = '*' as u16;
    const QUESTION: u16 = '?' as u16;

    /// The root whose config key declared this pattern.
    pub fn root(&self) -> &RootName {
        &self.root
    }

    /// True iff this glob matches `path`'s segment list under the [`CommitGlob`] grammar.
    pub fn matches(&self, path: &TreePath) -> bool {
        self.match_segments(0, path.segments(), 0)
    }

    /// Two-pointer segment match with `**` consuming zero-or-more WHOLE segments. Recursing on each `**` split point
    /// keeps the fail-safe invariant honest: a path matches ONLY when some split makes the whole pattern consume the
    /// whole path, so any structural uncertainty falls through to `false` (degrade).
    fn match_segments(&self, pattern_index: usize, path: &[String], path_index: usize) -> bool {
        let mut pi = pattern_index;
        let mut si = path_index;
        while let Some(pattern) = self.segments.get(pi) {
            // Only the exact segment `**` spans segments; `***` or `a**b` is a within-segment pattern.
            if pattern == Self::DOUBLE_STAR {
                // `**` absorbs zero-or-more whole segments: try every split of the remaining path.
                return (si..=path.len())
                    .any(|consumed| self.match_segments(pi + 1, path, consumed));
            }
            if si >= path.len() || !Self::segment_matches(pattern, &path[si]) {
                return false;
            }
            pi += 1;
            si += 1;
        }
        si == path.len()
    }

    /// Within-ONE-segment wildcard match (`*` = zero+ chars, `?` = one char, else literal); no `/` ever appears here.
    // hazard 1: Kotlin indexes `String` chars, which are UTF-16 units, so `?` takes ONE unit and an astral character
    // (a surrogate pair) needs `??`; a lone `?` never matches it, and `*` may stop between the two halves. Both sides
    // are encoded to UTF-16 and matched unit by unit to keep that: a code-point `?` would widen what this privilege
    // gate lets an agent commit without review.
    fn segment_matches(pattern: &str, text: &str) -> bool {
        let pattern: Vec<u16> = pattern.encode_utf16().collect();
        let text: Vec<u16> = text.encode_utf16().collect();
        Self::match_chars(&pattern, 0, &text, 0)
    }

    fn match_chars(pattern: &[u16], pattern_index: usize, text: &[u16], text_index: usize) -> bool {
        let mut pi = pattern_index;
        let mut ti = text_index;
        while let Some(&unit) = pattern.get(pi) {
            match unit {
                Self::STAR => {
                    return (ti..=text.len())
                        .any(|index| Self::match_chars(pattern, pi + 1, text, index));
                }
                Self::QUESTION if ti >= text.len() => return false,
                Self::QUESTION => {}
                _ if ti >= text.len() || text[ti] != unit => return false,
                _ => {}
            }
            pi += 1;
            ti += 1;
        }
        ti == text.len()
    }

    /// Parses `raw` into a [`CommitGlob`], failing (naming the bad pattern) on a malformed input: the
    /// `requireParseableCidrs` fail-fast idiom, called at config load. A single leading `/` is stripped (operator
    /// convenience; absoluteness is meaningless here); a single trailing `/` (empty trailing segment) is dropped; an
    /// interior empty segment, a `.`/`..` segment, a blank pattern, or a pattern that normalizes to zero segments is
    /// REJECTED. Each surviving segment is NFC-normalized (so an operator's NFD-form glob matches the always-NFC
    /// [`TreePath::value`]); the wildcard metacharacters stay literal in the segment.
    ///
    /// `root` is the root the DECLARING config key names. Kotlin defaults it to [`RootName::PRIMARY`] so the grammar,
    /// the matcher and every call site written before per-root globs existed stay byte-identical, and an existing
    /// `globs` list keeps meaning exactly what it means today. Rust has no default arguments, so callers pass it.
    // hazard 11: Kotlin throws IllegalArgumentException. ConfigDecoder.kt:252 (`requireParseableGlobs`, reached from
    // :170 and :295) lets it out of config decoding to ConfigLoader.loadForCommand (ConfigLoader.kt:437), which
    // prints `<command>: <message>` and returns null, so the command refuses to run (`serve` at Application.kt:135).
    // ConfigValuePolicy.kt:33-36 re-parses at wiring (RestModule.kt:209) only lists that decoding already accepted.
    // DesktopServeCommand.kt:202 loads config outside `loadForCommand`; what contains it there was not traced.
    pub fn parse(raw: &str, root: RootName) -> Result<CommitGlob, CommitGlobError> {
        // hazard 5: Kotlin `isNotBlank`, whose whitespace set counts U+001C..U+001F and not U+0085.
        if kt::is_blank(raw) {
            return Err(CommitGlobError::Blank(raw.to_owned()));
        }
        // Kotlin `removePrefix("/")` strips one slash; `split("/")` keeps empty and trailing parts, as `str::split` does.
        let mut parts: Vec<&str> = raw.strip_prefix('/').unwrap_or(raw).split('/').collect();
        // Kotlin's `size` and `lastIndex` here count list parts, not UTF-16 units, and `isEmpty` is the same on both.
        if parts.len() > 1 && parts.last().is_some_and(|last| last.is_empty()) {
            parts.pop(); // a single trailing '/'
        }
        if parts.is_empty() || parts.iter().any(|part| part.is_empty()) {
            return Err(CommitGlobError::EmptySegment(raw.to_owned()));
        }
        if parts.iter().any(|part| *part == "." || *part == "..") {
            return Err(CommitGlobError::DotSegment(raw.to_owned()));
        }
        Ok(CommitGlob {
            // hazard 4: Kotlin normalizes with the JDK's Unicode tables; `Nfc` uses the crate's (provisional until
            // D7). A combining mark newer than the JDK's Unicode version is reordered and composed here but not in
            // Kotlin, so glob `caf\u{e9}*` matches path `cafe\u{1AEB}\u{301}.md` only in Rust.
            segments: parts.into_iter().map(Nfc::normalize).collect(),
            root,
        })
    }
}

/// The PURE decision core and glob matcher. The load-bearing invariant is FAIL-SAFE: every matcher ambiguity resolves
/// to NO-MATCH, then DEGRADE. A wrong degrade is an unnecessary human review (safe); a wrong direct commit is an
/// unreviewed privileged write (escalation). The adversarial matrix below pins every escape edge to DEGRADE, and the
/// truth table pins COMMIT-in-glob alone to a direct commit.
#[cfg(test)]
mod tests {
    use super::*;

    // Non-ASCII literals use \u escapes so an editor cannot silently re-normalize them.
    const ASTRAL: &str = "\u{1F600}";

    fn glob(raw: &str) -> CommitGlob {
        CommitGlob::parse(raw, RootName::PRIMARY).expect("valid glob")
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).expect("valid path")
    }

    fn matches(glob_raw: &str, path_raw: &str) -> bool {
        glob(glob_raw).matches(&path(path_raw))
    }

    fn parse_message(raw: &str) -> String {
        CommitGlob::parse(raw, RootName::PRIMARY)
            .expect_err("rejected glob")
            .to_string()
    }

    // ---- the matcher matrix (case-sensitive, post-NFC) ----

    #[test]
    fn a_plain_multi_segment_glob_matches_the_exact_path_only() {
        assert!(matches("docs/guide.md", "docs/guide.md"));
        assert!(!matches("docs/guide.md", "docs/other.md"));
        assert!(!matches("docs/guide.md", "docs/guide.md/extra"));
    }

    /// Kotlin: "`*` matches within ONE segment and NEVER crosses `/`".
    #[test]
    fn matches_within_one_segment_and_never_crosses() {
        assert!(matches("docs/*", "docs/a.md"));
        assert!(matches("docs/*", "docs/a-long-name.md"));
        assert!(!matches("docs/*", "docs/a/b.md")); // the crux: * does not cross /
        assert!(!matches("docs/*", "docs")); // * needs a segment to match
    }

    /// Kotlin: "`?` matches exactly one non-`/` char".
    #[test]
    fn matches_exactly_one_non_char() {
        assert!(matches("docs/?.md", "docs/a.md"));
        assert!(!matches("docs/?.md", "docs/ab.md"));
        assert!(!matches("docs/?.md", "docs/.md"));
    }

    /// Kotlin: "`**` matches ZERO OR MORE whole segments - both directions".
    #[test]
    fn matches_zero_or_more_whole_segments_both_directions() {
        assert!(matches("docs/**", "docs")); // ZERO segments (PINNED)
        assert!(matches("docs/**", "docs/a.md")); // one
        assert!(matches("docs/**", "docs/a/b.md")); // two
        assert!(!matches("docs/**", "other/a.md"));
    }

    /// Kotlin: "`**/foo.md` matches foo.md at root AND nested".
    #[test]
    fn foo_md_matches_foo_md_at_root_and_nested() {
        assert!(matches("**/foo.md", "foo.md")); // ** absorbs zero segments
        assert!(matches("**/foo.md", "a/b/foo.md"));
        assert!(!matches("**/foo.md", "a/foo.md.bak"));
    }

    /// Kotlin: "a `**` in the middle absorbs zero-or-more segments".
    #[test]
    fn a_in_the_middle_absorbs_zero_or_more_segments() {
        assert!(matches("docs/**/x.md", "docs/x.md"));
        assert!(matches("docs/**/x.md", "docs/a/b/x.md"));
        assert!(!matches("docs/**/x.md", "docs/a/x.md.bak"));
    }

    #[test]
    fn matching_is_case_sensitive_a_case_mismatch_degrades() {
        assert!(!matches("Docs/**", "docs/x.md"));
        assert!(!matches("docs/Guide.md", "docs/guide.md"));
    }

    // ---- parse normalization (leading/trailing slash, NFC) ----

    /// Kotlin: "a leading `/` is stripped at parse (equivalent to the slash-free glob)".
    #[test]
    fn a_leading_is_stripped_at_parse_equivalent_to_the_slash_free_glob() {
        assert!(matches("/docs/**", "docs/a.md"));
        assert!(matches("/docs/**", "docs"));
    }

    /// Kotlin: "a single trailing `/` drops the empty trailing segment".
    #[test]
    fn a_single_trailing_drops_the_empty_trailing_segment() {
        assert!(matches("docs/", "docs"));
        assert!(!matches("docs/", "docs/a.md")); // `docs/` is the single segment `docs`, NOT `docs/**`
    }

    #[test]
    fn an_nfd_form_glob_is_nfc_normalized_at_parse_so_it_matches_the_always_nfc_tree_path() {
        // "cafe-acute/notes.md" authored via escapes so the input is unambiguously NFD regardless of how this source
        // file is normalized on disk. TreePath.value is always NFC, so without the parse-time NFC normalize an NFD
        // glob would silently NEVER match the NFC path.
        let nfd = "caf\u{0065}\u{0301}/notes.md"; // ASCII e + U+0301 combining acute (decomposed, NFD)
        let nfc_path = "caf\u{00e9}/notes.md"; // precomposed U+00E9 (composed, NFC)
        assert!(nfd != Nfc::normalize(nfd)); // the input really was NFD
        assert!(
            CommitGlob::parse(nfd, RootName::PRIMARY)
                .unwrap()
                .matches(&TreePath::require(nfc_path).unwrap())
        );
    }

    // ---- parse rejections (fail-fast, naming the bad pattern) ----

    /// Kotlin: "a blank, empty, `..`, `.`, or empty-interior-segment glob is rejected naming the pattern".
    #[test]
    fn a_blank_empty_or_empty_interior_segment_glob_is_rejected_naming_the_pattern() {
        assert!(parse_message("").contains("blank"));
        assert!(parse_message("   ").contains("blank"));
        assert!(parse_message("docs/../secrets").contains("docs/../secrets"));
        assert!(parse_message("docs/./x").contains("docs/./x"));
        assert!(parse_message("docs//x").contains("docs//x"));
        assert!(parse_message("/").contains("empty segment"));
    }

    // ---- the decision truth table ----

    /// Kotlin: "agentWriteDecision: COMMIT in-glob -> DirectCommit; everything else -> DegradeToProposal".
    #[test]
    fn agent_write_decision_commit_in_glob_direct_commit_everything_else_degrade_to_proposal() {
        let globs = [glob("docs/**")];
        let in_glob = path("docs/a.md");
        let out_glob = path("guides/a.md");
        let primary = RootName::PRIMARY;

        assert!(matches!(
            agent_write_decision(AgentMode::Commit, &globs, &primary, &in_glob),
            AgentWriteDecision::DirectCommit { .. }
        ));
        assert!(matches!(
            agent_write_decision(AgentMode::Commit, &globs, &primary, &out_glob),
            AgentWriteDecision::DegradeToProposal { .. }
        ));
        assert!(matches!(
            agent_write_decision(AgentMode::Propose, &globs, &primary, &in_glob),
            AgentWriteDecision::DegradeToProposal { .. }
        ));
        assert!(matches!(
            agent_write_decision(AgentMode::ReadOnly, &globs, &primary, &in_glob),
            AgentWriteDecision::DegradeToProposal { .. }
        ));
        assert!(matches!(
            agent_write_decision(AgentMode::Commit, &[], &primary, &in_glob),
            AgentWriteDecision::DegradeToProposal { .. }
        ));
    }

    /// Kotlin: "no-divergence: the decision's targetPath is the SAME object passed in (reference identity, WI-3)".
    #[test]
    fn no_divergence_the_decisions_target_path_is_the_same_object_passed_in_reference_identity_wi_3()
     {
        let target = path("docs/a.md");
        let decision = agent_write_decision(
            AgentMode::Commit,
            &[glob("docs/**")],
            &RootName::PRIMARY,
            &target,
        );
        let AgentWriteDecision::DirectCommit { target_path } = decision else {
            panic!("expected DirectCommit, got {decision:?}");
        };
        // The facade builds the WriteIntent from decision.targetPath, so identity here means matched path is written
        // path.
        // hazard 13: `std::ptr::eq` is Kotlin's `===`.
        assert!(std::ptr::eq(target_path, &target));
    }

    // ---- ported from frameworks/config/DirectCommitGlobConfigTest.kt ----

    #[test]
    fn a_colon_is_a_literal_in_the_pattern_grammar_a_glob_is_never_split_on_anything_but_the_path_separator()
     {
        let glob = CommitGlob::parse("archive:2024/**", RootName::PRIMARY).unwrap();
        assert!(glob.matches(&TreePath::require("archive:2024/plan.md").unwrap()));
        assert!(!glob.matches(&TreePath::require("2024/plan.md").unwrap()));
    }

    // ---- behavior the Kotlin tests leave implicit ----

    /// Expected values from the compiled Kotlin `CommitGlob` (kotlin-stdlib 2.4.20, JDK 25.0.2).
    #[test]
    fn matcher_agrees_with_the_kotlin_oracle_on_utf16_units_and_segment_shapes() {
        let cases: &[(&str, &str, bool)] = &[
            ("?", ASTRAL, false),
            ("??", ASTRAL, true),
            ("???", ASTRAL, false),
            ("*", ASTRAL, true),
            ("a?", "a\u{1F600}", false),
            ("a??", "a\u{1F600}", true),
            ("?a", "\u{1F600}a", false),
            ("??a", "\u{1F600}a", true),
            (ASTRAL, ASTRAL, true),
            ("?\u{1F600}", "a\u{1F600}", true),
            ("*\u{1F600}", "\u{1F600}\u{1F600}", true),
            ("docs/?.md", "docs/\u{1F600}.md", false),
            ("docs/??.md", "docs/\u{1F600}.md", true),
            ("docs/***", "docs", false),
            ("docs/***", "docs/a", true),
            ("docs/***", "docs/a/b", false),
            ("docs/a**b", "docs/ab", true),
            ("docs/a**b", "docs/a/b", false),
            ("docs/**a", "docs/xa", true),
            ("docs/**a", "docs/x/a", false),
            ("**", "a", true),
            ("**", "a/b/c", true),
            ("**/**", "a", true),
            ("*/**", "a", true),
            ("*/**", "a/b", true),
            ("**/*", "a", true),
            ("a/**/**/b", "a/b", true),
            ("a/**/**/b", "a/x/y/b", true),
            ("docs/", "docs", true),
            ("/docs/", "docs", true),
            ("...", "...", true),
            ("\u{0085}", "\u{0085}", true),
            ("\u{212B}/x", "\u{00C5}/x", true),
            ("e\u{0301}", "\u{00E9}", true),
            ("\u{00E9}", "e\u{0301}", true),
            ("Docs/**", "docs/x.md", false),
            ("archive:2024/**", "archive:2024/a.md", true),
            ("*", "*", true),
            ("\\*", "\\*", true),
            ("a\\b", "a\\b", true),
        ];
        for &(glob_raw, path_raw, expected) in cases {
            assert_eq!(
                matches(glob_raw, path_raw),
                expected,
                "{glob_raw:?} vs {path_raw:?}"
            );
        }
    }

    /// Expected messages from the compiled Kotlin `CommitGlob.parse`.
    #[test]
    fn parse_rejections_carry_the_kotlin_messages() {
        let cases: &[(&str, CommitGlobError, &str)] = &[
            (
                "//docs",
                CommitGlobError::EmptySegment("//docs".to_owned()),
                "agentDirectCommit glob has an empty segment: '//docs'",
            ),
            (
                "docs//",
                CommitGlobError::EmptySegment("docs//".to_owned()),
                "agentDirectCommit glob has an empty segment: 'docs//'",
            ),
            (
                "./",
                CommitGlobError::DotSegment("./".to_owned()),
                "agentDirectCommit glob must not contain a '.' or '..' segment: './'",
            ),
            (
                "\u{001F}",
                CommitGlobError::Blank("\u{001F}".to_owned()),
                "agentDirectCommit glob must not be blank: '\u{001F}'",
            ),
            (
                "\u{3000}",
                CommitGlobError::Blank("\u{3000}".to_owned()),
                "agentDirectCommit glob must not be blank: '\u{3000}'",
            ),
            (
                "\u{00A0}",
                CommitGlobError::Blank("\u{00A0}".to_owned()),
                "agentDirectCommit glob must not be blank: '\u{00A0}'",
            ),
            (
                "/",
                CommitGlobError::EmptySegment("/".to_owned()),
                "agentDirectCommit glob has an empty segment: '/'",
            ),
            (
                "//",
                CommitGlobError::EmptySegment("//".to_owned()),
                "agentDirectCommit glob has an empty segment: '//'",
            ),
        ];
        for (raw, error, message) in cases {
            let refused = CommitGlob::parse(raw, RootName::PRIMARY).unwrap_err();
            assert_eq!(&refused, error, "{raw:?}");
            assert_eq!(refused.to_string(), *message, "{raw:?}");
        }
        // U+0085 is not Kotlin whitespace, so it is a one-segment glob, not a blank one.
        assert!(CommitGlob::parse("\u{0085}", RootName::PRIMARY).is_ok());
    }

    /// Rust-only. NFC must be the JDK's Unicode 16: under Unicode 18 data, U+1AEB reorders before U+0301 and `e` plus
    /// U+0301 composes to the glob's precomposed U+00E9, which would grant a direct commit that Kotlin sends to review
    /// (found by the round 3 validator's differential against the compiled Kotlin, which degrades).
    #[test]
    fn a_mark_unassigned_in_unicode_16_does_not_widen_a_direct_commit_glob() {
        let globs = [CommitGlob::parse("docs/caf\u{e9}*", RootName::PRIMARY).unwrap()];
        let target = path("docs/cafe\u{1AEB}\u{0301}.md");
        assert!(matches!(
            agent_write_decision(AgentMode::Commit, &globs, &RootName::PRIMARY, &target),
            AgentWriteDecision::DegradeToProposal { .. }
        ));
    }

    /// The decision half of `RootPolicyAuthzMatrixTest` test 7, on its inputs: a pattern declared for the primary
    /// authorizes nothing in the extra root `open`, and the same pattern under `open`'s key does.
    #[test]
    fn a_glob_authorizes_only_the_root_whose_key_declared_it() {
        let open = RootName::require("open").unwrap();
        let rollback = path("notes/rollback.md");
        let primary_globs = [CommitGlob::parse("notes/**", RootName::PRIMARY).unwrap()];
        assert!(matches!(
            agent_write_decision(AgentMode::Commit, &primary_globs, &open, &rollback),
            AgentWriteDecision::DegradeToProposal { .. }
        ));
        let open_globs = [CommitGlob::parse("notes/**", open.clone()).unwrap()];
        assert_eq!(open_globs[0].root(), &open);
        assert!(matches!(
            agent_write_decision(AgentMode::Commit, &open_globs, &open, &rollback),
            AgentWriteDecision::DirectCommit { .. }
        ));
        assert!(matches!(
            agent_write_decision(
                AgentMode::Commit,
                &open_globs,
                &RootName::PRIMARY,
                &rollback
            ),
            AgentWriteDecision::DegradeToProposal { .. }
        ));
    }

    /// Replays a file the JVM differential harness wrote by running the compiled Kotlin `CommitGlob.parse`,
    /// `CommitGlob.matches` and `agentWriteDecision` on fixed, exhaustive and seeded random inputs. Set
    /// `PLAINBASE_TEST_COMMIT_GLOB_ORACLE` to the file; without it this test checks nothing. Lines, tab-separated,
    /// strings as hex UTF-8:
    ///
    /// `M glob path (ok | err:<message>) (ok | invalid) (1 | 0 | -)` and
    /// `D MODE targetRoot path k (root glob){k} (direct | degrade)`.
    #[test]
    #[ignore = "needs a Kotlin oracle file named by PLAINBASE_TEST_COMMIT_GLOB_ORACLE"]
    fn matcher_and_decision_replay_the_kotlin_oracle_file() {
        let file = std::env::var_os("PLAINBASE_TEST_COMMIT_GLOB_ORACLE")
            .expect("PLAINBASE_TEST_COMMIT_GLOB_ORACLE must name the Kotlin oracle file");
        let text = std::fs::read_to_string(file).expect("oracle file");
        let unhex = |field: &str| -> String {
            let bytes: Vec<u8> = (0..field.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&field[at..at + 2], 16).expect("hex"))
                .collect();
            String::from_utf8(bytes).expect("UTF-8")
        };
        let (mut checked, mut matched, mut unmatched) = (0usize, 0usize, 0usize);
        let mut mismatches = Vec::new();
        for line in text.split('\n').filter(|line| !line.is_empty()) {
            let fields: Vec<&str> = line.split('\t').collect();
            checked += 1;
            if fields[0] == "M" {
                let (glob_raw, path_raw) = (unhex(fields[1]), unhex(fields[2]));
                let parsed = CommitGlob::parse(&glob_raw, RootName::PRIMARY);
                let parse_field = match &parsed {
                    Ok(_) => "ok".to_owned(),
                    Err(error) => format!("err:{error}"),
                };
                let expected_parse = match fields[3].strip_prefix("err:") {
                    Some(message) => format!("err:{}", unhex(message)),
                    None => fields[3].to_owned(),
                };
                let tree = TreePath::of(&path_raw);
                let match_field = match (&parsed, &tree) {
                    (Ok(glob), Some(tree)) if glob.matches(tree) => "1",
                    (Ok(_), Some(_)) => "0",
                    _ => "-",
                };
                match match_field {
                    "1" => matched += 1,
                    "0" => unmatched += 1,
                    _ => {}
                }
                let actual = (
                    parse_field,
                    if tree.is_some() { "ok" } else { "invalid" },
                    match_field,
                );
                if actual != (expected_parse, fields[4], fields[5]) {
                    mismatches.push(format!(
                        "{glob_raw:?} vs {path_raw:?}: {actual:?} from {line}"
                    ));
                }
            } else {
                let mode = AgentMode::ENTRIES
                    .into_iter()
                    .find(|mode| mode.name() == fields[1])
                    .expect("mode");
                let target_root = RootName::require(fields[2]).expect("root");
                let target = TreePath::require(&unhex(fields[3])).expect("oracle paths are valid");
                let count: usize = fields[4].parse().expect("glob count");
                let globs: Vec<CommitGlob> = (0..count)
                    .map(|index| {
                        let root = RootName::require(fields[5 + 2 * index]).expect("root");
                        CommitGlob::parse(&unhex(fields[6 + 2 * index]), root)
                            .expect("oracle globs are valid")
                    })
                    .collect();
                let actual = match agent_write_decision(mode, &globs, &target_root, &target) {
                    AgentWriteDecision::DirectCommit { .. } => "direct",
                    AgentWriteDecision::DegradeToProposal { .. } => "degrade",
                };
                if actual != fields[5 + 2 * count] {
                    mismatches.push(format!("decision {actual} from {line}"));
                }
            }
        }
        assert!(
            mismatches.is_empty(),
            "{} of {checked} differ, first: {:#?}",
            mismatches.len(),
            &mismatches[..mismatches.len().min(20)]
        );
        assert!(
            checked > 0 && matched > 0 && unmatched > 0,
            "the oracle file holds both outcomes"
        );
    }
}
