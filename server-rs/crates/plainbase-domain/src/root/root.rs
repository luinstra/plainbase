//! Port of `server/src/main/kotlin/com/plainbase/domain/root/Root.kt`.

use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::root::RootName;

/// How a root records page history (ADR-0011 D4), ENFORCED: the per-root history provider is selected from
/// this mode, and `git.enabled` keeps its full tri-state meaning only INSIDE main's `AUTO` arm.
/// - `Off`: no history; the default for extra roots (Plainbase never commits into a repo it does not own).
/// - `Auto`: today's repo auto-detection, grandfathered for `main` (including its deliberate
///   .git-as-file worktree acceptance). A boot VALIDATION ERROR on an extra root: detect-and-maybe-init
///   with lax worktree acceptance is exactly what D4 exists to deny extras.
/// - `Native`: the operator explicitly claims the root's repo; the strict four-check fail-closed guard
///   runs at boot and the provider never `git init`s a repo it does not own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryMode {
    Off,
    Auto,
    Native,
}

/// Where a root's authoritative content lives. A topology descriptor only: the domain never touches the filesystem.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RootBackend {
    /// A local directory: the DECLARED path, absolute and normalized but never symlink-resolved
    /// (ADR-0011 D8). Validation canonicalizes with `toRealPath` for its comparisons and discards the
    /// result, so served paths match what the operator wrote.
    // hazard 10: Kotlin `java.nio.file.Path` becomes `PathBuf`. `PathBuf` equality compares components, where
    // Java compares the normalized string, so the two differ for an interior `.` component (`a/./b` against
    // `a/b`: equal here, unequal in Java). The KDoc above says the declared path is absolute and normalized,
    // and `ManagedRootChange.kt:36` normalizes it; the other Kotlin construction sites were not all traced, so
    // this difference is open for them. A `PathBuf` keeps non-UTF-8 names as bytes, as a Java `Path` does.
    Local { path: PathBuf },
    /// An S3-compatible bucket. Shape-only in v1 (ADR-0011 D10): the synthesized object-mode `main`
    /// carries it, nothing reads its fields yet, and `bucket` may be empty for directly-constructed
    /// test configs. An explicit `roots {}` block cannot declare it.
    Object { bucket: String, prefix: String },
}

/// One document directory: its name, where its content lives, and its per-root policy knobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub name: RootName,
    pub backend: RootBackend,
    /// Whether page-mutation write classes are allowed here; never gates browsing/search (ADR-0011 D6).
    ///
    /// Editable is TOPOLOGY, not authorization: the gate fires in every auth mode, `off` included, so a
    /// loopback-dev deployment (and CI, which runs auth-off) exercises the flag exactly as production does.
    pub editable: bool,
    pub history: HistoryMode,
    /// Optional operator-facing label; the stable root name remains the URL and identity.
    pub display_name: Option<String>,
    /// `None` means the legacy default include policy; an empty list intentionally admits no files.
    pub includes: Option<Vec<String>>,
    pub excludes: Vec<String>,
    /// Exact NFC-normalized relative folder paths to their display labels.
    // hazard 3: Kotlin `Map` iterates in insertion order and the labels reach the wire, so this is an IndexMap.
    // Its equality ignores order, as Kotlin's does. It is not `Hash`: an order-sensitive hash would break the
    // `Eq` contract for two equal maps.
    pub folder_labels: IndexMap<String, String>,
    /// Discussion topology only; disabling preserves authoritative files and page capabilities.
    pub discussions_enabled: bool,
}

impl Root {
    /// Discussion-only eligibility; ordinary content and history keep their own rules.
    pub fn supports_discussions(&self) -> bool {
        self.discussions_enabled
            && self.editable
            && matches!(self.backend, RootBackend::Local { .. })
    }

    /// The root's local filesystem path, or `None` for an object-backed root. Saves caller-side matches in the wiring.
    pub fn local_path(&self) -> Option<&Path> {
        match &self.backend {
            RootBackend::Local { path } => Some(path),
            RootBackend::Object { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(name: &str, path: &str) -> Root {
        Root {
            name: RootName::require(name).unwrap(),
            backend: RootBackend::Local {
                path: PathBuf::from(path),
            },
            editable: true,
            history: HistoryMode::Off,
            display_name: None,
            includes: None,
            excludes: Vec::new(),
            folder_labels: IndexMap::new(),
            discussions_enabled: true,
        }
    }

    #[test]
    fn supports_discussions_needs_enabled_editable_and_a_local_backend() {
        let mut root = local("notes", "/roots/notes");
        assert!(root.supports_discussions());
        root.discussions_enabled = false;
        assert!(!root.supports_discussions());
        root.discussions_enabled = true;
        root.editable = false;
        assert!(!root.supports_discussions());
        root.editable = true;
        root.backend = RootBackend::Object {
            bucket: "b".to_owned(),
            prefix: String::new(),
        };
        assert!(!root.supports_discussions());
    }

    #[test]
    fn local_path_is_the_declared_path_and_none_for_an_object_root() {
        let root = local("notes", "/roots/notes");
        assert_eq!(root.local_path(), Some(Path::new("/roots/notes")));
        let object = Root {
            backend: RootBackend::Object {
                bucket: String::new(),
                prefix: "p/".to_owned(),
            },
            ..root
        };
        assert_eq!(object.local_path(), None);
    }
}
