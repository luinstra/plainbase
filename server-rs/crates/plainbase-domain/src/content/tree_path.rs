//! Port of `server/src/main/kotlin/com/plainbase/domain/content/TreePath.kt`.

use std::fmt;

use crate::content::Nfc;

/// Why a [`TreePath`] could not be built. Kotlin throws `IllegalArgumentException` with these messages.
#[derive(Debug, Clone, PartialEq, Eq, Hash, thiserror::Error)]
pub enum TreePathError {
    /// [`TreePath::resolve_child`] got something that is not a single valid segment.
    #[error("invalid path segment: '{0}'")]
    InvalidSegment(String),
    /// [`TreePath::require`] got something [`TreePath::of`] refuses.
    #[error("not a valid content-relative path: '{0}'")]
    InvalidPath(String),
}

/// A content-root-relative path: NFC-normalized, `/`-separated, validated.
///
/// A [`TreePath`] **structurally cannot** express traversal or absoluteness: there is no valid instance
/// whose segments contain `..`, `.`, an empty segment, or that begins with `/`. Construction of any such
/// input fails ([`TreePath::of`] returns `None`, [`TreePath::require`] returns `Err`), so no valid
/// [`TreePath`] can ever escape the content tree by itself. (Lexical resolution against a `ContentRoot`
/// is the separate, second guard.)
///
/// The canonical text form ([`TreePath::value`]) is the NFC, `/`-joined segments with no leading slash:
/// the form used for citations and `path` fields.
// Kotlin's `hashCode` is the segment list's hash. The derived `Hash` covers the same segments,
// so equal paths hash equally, but the number differs: nothing may persist it or order by it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TreePath {
    /// The NFC-normalized path segments, root-first; never empty, never contains `..`, `.` or ``.
    segments: Vec<String>,
}

impl TreePath {
    /// The NFC-normalized path segments, root-first; never empty, never contains `..`, `.` or ``.
    pub fn segments(&self) -> &[String] {
        &self.segments
    }

    /// The proper ancestor paths, root-first.
    pub(crate) fn proper_prefixes(&self) -> impl Iterator<Item = Self> + '_ {
        (1..self.segments.len()).map(|len| Self {
            segments: self.segments[..len].to_vec(),
        })
    }

    /// The canonical text form: NFC segments joined by `/`, no leading slash.
    pub fn value(&self) -> String {
        self.segments.join("/")
    }

    /// The final segment (the file or directory name).
    pub fn name(&self) -> &str {
        // The segments are private, and every constructor keeps at least one.
        self.segments
            .last()
            .expect("a TreePath always has at least one segment")
    }

    /// The parent path, or `None` when this path is a single top-level segment.
    pub fn parent(&self) -> Option<TreePath> {
        match self.segments.split_last() {
            Some((_, rest)) if !rest.is_empty() => Some(TreePath {
                segments: rest.to_vec(),
            }),
            _ => None,
        }
    }

    /// Appends `child` (a single validated segment) to this path.
    ///
    /// The segment is validated BEFORE it is normalized, as in Kotlin.
    // Invalid input is returned to the caller; the JVM server reports the same refusal as an argument error.
    pub fn resolve_child(&self, child: &str) -> Result<TreePath, TreePathError> {
        if !Self::is_valid_segment(child) {
            return Err(TreePathError::InvalidSegment(child.to_owned()));
        }
        let mut segments = self.segments.clone();
        segments.push(Nfc::normalize(child));
        Ok(TreePath { segments })
    }

    /// Builds a [`TreePath`] from a raw, already-decoded relative path string, or returns `None` if it is
    /// absolute, empty, or contains any `.`, `..` or empty segment.
    ///
    /// Each segment is NFC-normalized (the boundary rule). A leading `/` is rejected rather than silently
    /// stripped: absoluteness is a structural error here, not a normalization concern.
    pub fn of(raw: &str) -> Option<TreePath> {
        if raw.is_empty() || raw.starts_with('/') {
            return None;
        }
        // Kotlin's `split("/")` keeps empty and trailing parts, as `str::split` does.
        let parts: Vec<&str> = raw.split('/').collect();
        if !parts.iter().all(|part| Self::is_valid_segment(part)) {
            return None;
        }
        Some(TreePath {
            segments: parts.into_iter().map(Nfc::normalize).collect(),
        })
    }

    /// Like [`TreePath::of`] but returns [`TreePathError::InvalidPath`] on invalid input.
    // Invalid input is returned to the caller; the JVM server reports the same refusal as an argument error.
    pub fn require(raw: &str) -> Result<TreePath, TreePathError> {
        Self::of(raw).ok_or_else(|| TreePathError::InvalidPath(raw.to_owned()))
    }

    /// Resolves a single validated `name` under `parent`, or as a top-level path when `parent` is `None`.
    ///
    /// As in Kotlin, the top-level case goes through [`TreePath::require`], so it accepts a multi-segment
    /// `name` such as `a/b` that [`TreePath::resolve_child`] refuses.
    // Either resolution path can report invalid input to the caller.
    pub fn child_of(parent: Option<&TreePath>, name: &str) -> Result<TreePath, TreePathError> {
        match parent {
            Some(parent) => parent.resolve_child(name),
            None => Self::require(name),
        }
    }

    /// A segment is valid iff it is non-empty, is neither `.` nor `..`, has no `/`, and contains no NUL.
    /// NUL is the ONE byte universally illegal in a filesystem name; rejecting it here keeps
    /// [`TreePath::of`] total so no caller leaks a 500. Other control characters (`\t`, `\n`) ARE legal
    /// POSIX and macOS filenames, so this SHARED scan and read gate must NOT reject them: an existing
    /// control-character-named file must still index. Stricter create-input validation lives at the
    /// create route, not on this shared path.
    fn is_valid_segment(segment: &str) -> bool {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && !segment.contains('/')
            && !segment.contains('\0')
    }
}

impl fmt::Display for TreePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, segment) in self.segments.iter().enumerate() {
            if index > 0 {
                f.write_str("/")?;
            }
            f.write_str(segment)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    use super::*;

    // Non-ASCII path literals use \u escapes so an editor cannot silently re-normalize them.

    fn hash_of(path: &TreePath) -> u64 {
        let mut hasher = DefaultHasher::new();
        path.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn valid_relative_path_constructs() {
        let p = TreePath::of("guides/setup.md").expect("valid path");
        assert_eq!(p.value(), "guides/setup.md");
        assert_eq!(p.segments(), ["guides", "setup.md"]);
        assert_eq!(p.name(), "setup.md");
    }

    #[test]
    fn dot_dot_segment_cannot_be_constructed() {
        assert_eq!(TreePath::of("../x"), None);
        assert_eq!(TreePath::of("guides/../secret.md"), None);
        assert_eq!(TreePath::of(".."), None);
    }

    #[test]
    fn single_dot_segment_cannot_be_constructed() {
        assert_eq!(TreePath::of("./x"), None);
        assert_eq!(TreePath::of("a/./b"), None);
        assert_eq!(TreePath::of("."), None);
    }

    #[test]
    fn absolute_path_cannot_be_constructed() {
        assert_eq!(TreePath::of("/api/rest.md"), None);
        assert_eq!(TreePath::of("/"), None);
    }

    #[test]
    fn empty_path_cannot_be_constructed() {
        assert_eq!(TreePath::of(""), None);
    }

    #[test]
    fn empty_interior_segment_cannot_be_constructed() {
        assert_eq!(TreePath::of("a//b"), None);
        assert_eq!(TreePath::of("a/"), None);
    }

    #[test]
    fn require_throws_on_invalid_input() {
        let error = TreePath::require("../escape").unwrap_err();
        assert_eq!(error, TreePathError::InvalidPath("../escape".to_owned()));
        assert_eq!(
            error.to_string(),
            "not a valid content-relative path: '../escape'"
        );
    }

    #[test]
    fn segments_are_nfc_normalized_at_construction() {
        // NFD input (r, e, U+0301 COMBINING ACUTE) folds to precomposed NFC U+00E9 at construction.
        let p = TreePath::of("notes/re\u{0301}union.md").expect("valid path");
        assert_eq!(p.value(), "notes/r\u{00e9}union.md");
        assert_eq!(p.name(), "r\u{00e9}union.md");
    }

    #[test]
    fn parent_and_resolve_child_compose() {
        let p = TreePath::require("a/b/c.md").unwrap();
        assert_eq!(p.parent().map(|it| it.value()).as_deref(), Some("a/b"));
        let grandparent = p.parent().and_then(|it| it.parent());
        assert_eq!(
            grandparent.as_ref().map(TreePath::value).as_deref(),
            Some("a")
        );
        assert_eq!(grandparent.and_then(|it| it.parent()), None);

        let child = TreePath::require("a/b")
            .unwrap()
            .resolve_child("c.md")
            .unwrap();
        assert_eq!(child.value(), "a/b/c.md");
    }

    #[test]
    fn resolve_child_rejects_traversal_segments() {
        let p = TreePath::require("a").unwrap();
        for bad in ["..", ".", "b/c"] {
            let error = p.resolve_child(bad).unwrap_err();
            assert_eq!(error, TreePathError::InvalidSegment(bad.to_owned()));
            assert_eq!(error.to_string(), format!("invalid path segment: '{bad}'"));
        }
    }

    #[test]
    fn equality_is_value_based_and_nfc_insensitive_to_input_form() {
        // Left side NFD, right side NFC: equal ONLY because both normalize to NFC.
        let nfd = TreePath::of("notes/re\u{0301}union.md");
        let nfc = TreePath::of("notes/r\u{00e9}union.md");
        assert_eq!(nfd, nfc);
        assert_eq!(nfd.as_ref().map(hash_of), nfc.as_ref().map(hash_of));
    }

    // ---- behavior the Kotlin tests leave implicit, pinned from the Kotlin source ----

    #[test]
    fn nul_is_refused_but_other_control_characters_are_legal_segments() {
        assert_eq!(TreePath::of("a/b\0c"), None);
        assert_eq!(
            TreePath::of("a/tab\there/new\nline")
                .map(|it| it.value())
                .as_deref(),
            Some("a/tab\there/new\nline")
        );
        assert!(
            TreePath::require("a")
                .unwrap()
                .resolve_child("x\0")
                .is_err()
        );
    }

    #[test]
    fn child_of_resolves_under_a_parent_or_parses_a_whole_top_level_path() {
        let a = TreePath::require("a").unwrap();
        assert_eq!(TreePath::child_of(Some(&a), "b").unwrap().value(), "a/b");
        assert_eq!(
            TreePath::child_of(Some(&a), "b/c"),
            Err(TreePathError::InvalidSegment("b/c".to_owned()))
        );
        assert_eq!(TreePath::child_of(None, "b/c").unwrap().value(), "b/c");
        assert_eq!(
            TreePath::child_of(None, ".."),
            Err(TreePathError::InvalidPath("..".to_owned()))
        );
    }

    #[test]
    fn resolve_child_normalizes_the_new_segment_and_display_is_the_value() {
        let child = TreePath::require("notes")
            .unwrap()
            .resolve_child("re\u{0301}union.md")
            .unwrap();
        assert_eq!(child.to_string(), "notes/r\u{00e9}union.md");
    }
}
