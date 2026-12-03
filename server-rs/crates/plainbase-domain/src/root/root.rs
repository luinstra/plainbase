//! A root: one document directory, its backend, its history mode and its per-root policy.

use std::fmt;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;

use crate::root::RootName;

/// How a root records page history, ENFORCED: the per-root history provider is selected from
/// this mode, and `git.enabled` keeps its full tri-state meaning only INSIDE main's `AUTO` arm.
/// - `Off`: no history; the default for extra roots (Plainbase never commits into a repo it does not own).
/// - `Auto`: today's repo auto-detection, grandfathered for `main` (including its deliberate
///   .git-as-file worktree acceptance). A boot VALIDATION ERROR on an extra root: detect-and-maybe-init
///   with lax worktree acceptance must never run on extra roots.
/// - `Native`: the operator explicitly claims the root's repo; the strict four-check fail-closed guard
///   runs at boot and the provider never `git init`s a repo it does not own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryMode {
    Off,
    Auto,
    Native,
}

impl HistoryMode {
    /// Every mode in declaration order.
    pub const ENTRIES: [HistoryMode; 3] =
        [HistoryMode::Off, HistoryMode::Auto, HistoryMode::Native];

    /// The mode's upper-case name. Config files, the root commands and the migration inventory write it lowercased.
    pub const fn name(self) -> &'static str {
        match self {
            HistoryMode::Off => "OFF",
            HistoryMode::Auto => "AUTO",
            HistoryMode::Native => "NATIVE",
        }
    }
}

/// Displays the mode's upper-case name.
impl fmt::Display for HistoryMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Where a root's authoritative content lives. A topology descriptor only: the domain never touches the filesystem.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RootBackend {
    /// A local directory: the DECLARED path, absolute and normalized but never symlink-resolved.
    /// Validation canonicalizes (resolving symlinks) for its comparisons and discards the
    /// result, so served paths match what the operator wrote.
    // `PathBuf` equality compares components, so an interior `.` component compares equal (`a/./b` against
    // `a/b`), where Plainbase 0.7 compared the normalized string and called them unequal. The doc above says the
    // declared path is absolute and normalized, and managed root changes normalize it; other construction sites
    // were not all checked, so this difference is open for them. A `PathBuf` keeps non-UTF-8 names as bytes.
    Local { path: PathBuf },
    /// An S3-compatible bucket. Shape-only in v1: the synthesized object-mode `main`
    /// carries it, nothing reads its fields yet, and `bucket` may be empty for directly-constructed
    /// test configs. An explicit `roots {}` block cannot declare it.
    Object { bucket: String, prefix: String },
}

/// One document directory: its name, where its content lives, and its per-root policy knobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub name: RootName,
    pub backend: RootBackend,
    /// Whether page-mutation write classes are allowed here; never gates browsing/search.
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
    // The labels reach the wire in insertion order, so this is an IndexMap.
    // Its equality ignores order. It is not `Hash`: an order-sensitive hash would break the
    // `Eq` contract for two equal maps.
    pub folder_labels: IndexMap<String, String>,
    /// Discussion topology only; disabling preserves authoritative files and page capabilities.
    pub discussions_enabled: bool,
}

impl Root {
    /// A root with the default policy: no display name, the legacy include policy (`None`), no
    /// excludes, no folder labels, and discussions enabled.
    pub fn new(name: RootName, backend: RootBackend, editable: bool, history: HistoryMode) -> Self {
        Root {
            name,
            backend,
            editable,
            history,
            display_name: None,
            includes: None,
            excludes: Vec::new(),
            folder_labels: IndexMap::new(),
            discussions_enabled: true,
        }
    }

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

    // The expected defaults were recorded from Plainbase 0.7's four-argument root constructor.
    #[test]
    fn new_fills_the_default_policy() {
        let root = Root::new(
            RootName::require("notes").unwrap(),
            RootBackend::Local {
                path: PathBuf::from("/roots/notes"),
            },
            true,
            HistoryMode::Native,
        );
        assert_eq!(
            root,
            Root {
                name: RootName::require("notes").unwrap(),
                backend: RootBackend::Local {
                    path: PathBuf::from("/roots/notes"),
                },
                editable: true,
                history: HistoryMode::Native,
                display_name: None,
                includes: None,
                excludes: Vec::new(),
                folder_labels: IndexMap::new(),
                discussions_enabled: true,
            }
        );
    }

    // Names and order were recorded from Plainbase 0.7's history modes, with each mode's name and display text.
    #[test]
    fn history_mode_entries_names_and_display_are_the_upper_case_constants() {
        let shown: Vec<(&str, String)> = HistoryMode::ENTRIES
            .iter()
            .map(|mode| (mode.name(), mode.to_string()))
            .collect();
        assert_eq!(
            shown,
            [
                ("OFF", "OFF".to_owned()),
                ("AUTO", "AUTO".to_owned()),
                ("NATIVE", "NATIVE".to_owned()),
            ]
        );
    }
}
