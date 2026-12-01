//! Port of `server/src/main/kotlin/com/plainbase/domain/content/ContentRoot.kt`.

use crate::content::{Nfc, TreePath};

/// The SINGLE traversal guard (no second containment check anywhere).
///
/// [`ContentRoot`] performs root-anchored **lexical** resolution of a decoded path, collapsing `.` and
/// `..` segments without touching the filesystem, and rejects any input whose resolution escapes the root.
/// This is PB-LINK-1 step 4 and the render-time traversal guard, distilled to pure logic.
///
/// Where [`TreePath`] refuses to even *hold* a `..`, [`ContentRoot`] is the place that *accepts* paths
/// containing `..` or `.` (which arise legitimately from relative links such as `../infra/kubernetes.md`),
/// collapses them, and decides containment. Encoded traversal (`%2e%2e`) arrives here as literal `..`
/// after `PercentCoding::decode_once` and is contained identically to literal `..`.
///
/// The content root is conceptual (the path is always tree-relative); no absolute filesystem path is
/// needed for the lexical guarantee, so this type is pure domain code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ContentRoot;

/// Outcome of a lexical resolution: either a contained [`TreePath`] or an escape.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ResolveResult {
    Resolved(TreePath),
    /// The input resolved to the root itself (empty path): valid but not a [`TreePath`].
    Root,
    /// The input escaped the content root (`..` above the root). PB-LINK-1 `outside_content_root`.
    Outside,
}

impl ContentRoot {
    /// Resolves `target` lexically.
    ///
    ///  - A leading `/` resolves against the root, ignoring `base_dir`.
    ///  - Otherwise `target` resolves against `base_dir` (the directory of the current page), which must
    ///    itself be a contained [`TreePath`] (or `None` for the root directory).
    ///
    /// `.` segments are dropped; `..` pops the last segment, and popping above the root is an escape. Empty
    /// segments (from `//` or a trailing `/`) are dropped. The decoded, NFC-normalized result is returned as
    /// a [`TreePath`], or [`ResolveResult::Root`] when it collapses to the root, or
    /// [`ResolveResult::Outside`] on escape.
    ///
    /// `target` is expected to be already percent-decoded; each surviving segment is NFC-normalized here
    /// so a link typed in NFD resolves to the NFC-indexed file.
    pub fn resolve(base_dir: Option<&TreePath>, target: &str) -> ResolveResult {
        let mut stack: Vec<String> = Vec::new();

        // Only one leading `/` is removed, as Kotlin's `removePrefix`; any further one is an empty segment.
        let body = match target.strip_prefix('/') {
            Some(rest) => rest,
            None => {
                if let Some(base_dir) = base_dir {
                    stack.extend_from_slice(base_dir.segments());
                }
                target
            }
        };

        for raw in body.split('/') {
            match raw {
                "" | "." => {} // collapse empty and current-dir segments
                ".." => {
                    if stack.pop().is_none() {
                        return ResolveResult::Outside;
                    }
                }
                _ => stack.push(Nfc::normalize(raw)),
            }
        }

        if stack.is_empty() {
            return ResolveResult::Root;
        }
        // Reconstruct via TreePath::of so the structural invariants hold for the result. It refuses a
        // segment holding NUL, which the collapse above lets through, so this arm is reachable.
        match TreePath::of(&stack.join("/")) {
            Some(resolved) => ResolveResult::Resolved(resolved),
            None => ResolveResult::Outside,
        }
    }

    /// True iff `target` resolves to a path contained within the root (or the root itself).
    pub fn contains(base_dir: Option<&TreePath>, target: &str) -> bool {
        Self::resolve(base_dir, target) != ResolveResult::Outside
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Non-ASCII path literals use \u escapes so an editor cannot silently re-normalize them.

    fn resolved_path(base_dir: Option<&TreePath>, target: &str) -> String {
        match ContentRoot::resolve(base_dir, target) {
            ResolveResult::Resolved(path) => path.value(),
            ResolveResult::Root => String::new(),
            ResolveResult::Outside => {
                panic!("expected contained resolution, got Outside for '{target}'")
            }
        }
    }

    fn guides() -> TreePath {
        TreePath::require("guides").unwrap()
    }

    // ---- relative resolution against a base directory (PB-LINK-1 rows 1, 2) ----

    #[test]
    fn relative_dot_dot_resolves_into_a_sibling_directory() {
        assert_eq!(
            resolved_path(Some(&guides()), "../infra/kubernetes.md"),
            "infra/kubernetes.md"
        );
    }

    #[test]
    fn relative_same_dir_resolves() {
        assert_eq!(
            resolved_path(Some(&guides()), "setup.md"),
            "guides/setup.md"
        );
        assert_eq!(
            resolved_path(Some(&guides()), "./setup.md"),
            "guides/setup.md"
        );
    }

    // ---- absolute-from-root (PB-LINK-1 row 4) ----

    #[test]
    fn leading_slash_resolves_against_the_root_ignoring_base_dir() {
        assert_eq!(
            resolved_path(Some(&guides()), "/api/rest.md"),
            "api/rest.md"
        );
    }

    // ---- escape detection (PB-LINK-1 row 10) ----

    #[test]
    fn dot_dot_above_the_root_escapes() {
        assert_eq!(
            ContentRoot::resolve(Some(&guides()), "../../outside.txt"),
            ResolveResult::Outside
        );
        assert!(!ContentRoot::contains(Some(&guides()), "../../outside.txt"));
    }

    #[test]
    fn dot_dot_from_root_escapes_immediately() {
        assert_eq!(ContentRoot::resolve(None, "../x"), ResolveResult::Outside);
    }

    #[test]
    fn absolute_dot_dot_escape_is_caught() {
        assert_eq!(
            ContentRoot::resolve(Some(&guides()), "/../outside.txt"),
            ResolveResult::Outside
        );
    }

    // ---- encoded traversal is contained IDENTICALLY to literal (rows 26, 27) ----

    #[test]
    fn row_27_decoded_literal_dot_dot_escapes_just_like_raw_dot_dot() {
        // PercentCoding::decode_once("%2e%2e/%2e%2e/outside.txt") -> "../../outside.txt".
        let decoded = "../../outside.txt";
        assert_eq!(
            ContentRoot::resolve(Some(&guides()), decoded),
            ResolveResult::Outside
        );
    }

    #[test]
    fn row_26_double_decoded_literal_directory_name_does_not_traverse() {
        // "%2e%2e" is an ordinary segment name, never a traversal: it stays contained.
        let notes = TreePath::require("notes").unwrap();
        assert_eq!(
            resolved_path(Some(&notes), "%2e%2e/secret.md"),
            "notes/%2e%2e/secret.md"
        );
    }

    // ---- collapse semantics ----

    #[test]
    fn resolution_to_the_root_yields_root() {
        assert_eq!(
            ContentRoot::resolve(Some(&guides()), "../"),
            ResolveResult::Root
        );
        assert_eq!(ContentRoot::resolve(None, ""), ResolveResult::Root);
    }

    #[test]
    fn interior_dot_dot_collapses_lexically() {
        assert_eq!(resolved_path(None, "a/b/../c.md"), "a/c.md");
        assert_eq!(resolved_path(None, "a/b/c/../.."), "a");
    }

    #[test]
    fn trailing_and_double_slashes_are_collapsed() {
        assert_eq!(resolved_path(None, "a//b/"), "a/b");
    }

    #[test]
    fn contains_is_true_for_a_contained_relative_path() {
        assert!(ContentRoot::contains(Some(&guides()), "../infra/x.md"));
        assert!(ContentRoot::contains(None, "a/b.md"));
    }

    #[test]
    fn resolution_nfc_normalizes_surviving_segments() {
        assert_eq!(
            resolved_path(None, "notes/re\u{0301}union.md"),
            "notes/r\u{00e9}union.md"
        );
    }

    // ---- behavior the Kotlin tests leave implicit, pinned from the Kotlin source ----

    #[test]
    fn a_nul_in_a_surviving_segment_is_outside() {
        assert_eq!(ContentRoot::resolve(None, "a/b\0c"), ResolveResult::Outside);
        // A NUL segment that a later `..` pops never reaches the TreePath check.
        assert_eq!(resolved_path(None, "a/b\0c/../d"), "a/d");
    }

    #[test]
    fn only_one_leading_slash_is_stripped_and_the_rest_collapse() {
        assert_eq!(resolved_path(Some(&guides()), "//api"), "api");
    }
}
