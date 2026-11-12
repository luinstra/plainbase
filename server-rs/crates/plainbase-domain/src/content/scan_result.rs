//! Port of `server/src/main/kotlin/com/plainbase/domain/content/ScanResult.kt`.

use crate::content::{ContentFile, ContentFolder, TreePath};

/// The outcome of a content store tree scan: the indexed entries plus any [`ScanIssue`]s that the scan
/// surfaced (e.g. an NFC path collision).
///
/// `files` holds exactly the entries that own their [`TreePath`]: collision *losers* are excluded here and
/// recorded only as issues. Each [`ContentFile`] retains its raw on-disk name so reads reach the winner's
/// bytes, never a name re-derived from the NFC path.
///
/// Kotlin defaults `complete` to true; Rust has no default arguments, so every construction names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ScanResult {
    pub files: Vec<ContentFile>,
    pub folders: Vec<ContentFolder>,
    pub issues: Vec<ScanIssue>,
    /// Did this walk see the whole tree or only part of it? Walk completeness is required evidence for
    /// inferred absence; it is not by itself a deletion proof. An incomplete scan can still supply readable
    /// pages, but cannot grant new absence authority for entries it did not reach. The OBJECT_LIST consumer
    /// additionally requires successful reads of every selected Markdown candidate and its binding and
    /// proof checks.
    ///
    /// A local walk can be incomplete: LocalContentStore.kt:362 skips a child it cannot stat, including one that
    /// vanished after listing, and sets this false. An unreadable directory instead raises out of the walk.
    /// The object backend can also answer false: its reads are served from a local MIRROR, and a boot
    /// hydration that DEFERRED an object (a transient GET or write failure) leaves that mirror missing pages
    /// the bucket still holds, indistinguishable, to a walk, from pages the operator deleted.
    pub complete: bool,
}

/// A problem detected during a scan that does not abort the scan but must be surfaced (persisted as
/// `IdentityIssue`s for the admin issues list).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ScanIssue {
    /// Two distinct on-disk files normalize to one [`TreePath`]. Possible only on a
    /// normalization-preserving filesystem (Linux ext4 et al.). The deterministic winner is the file whose
    /// raw filename bytes sort first (`RawByteOrder`); the loser is excluded from the index and its content
    /// is unreachable through Plainbase, which is exactly the condition this issue exists to surface.
    ///
    /// `winner_raw_name` and `loser_raw_name` record both raw byte-forms (as filename strings) so the issue
    /// is actionable.
    PathCollision {
        /// The single [`TreePath`] both colliding files normalize to.
        path: TreePath,
        winner_raw_name: String,
        loser_raw_name: String,
    },
}

impl ScanIssue {
    /// The single [`TreePath`] both colliding files normalize to.
    pub fn path(&self) -> &TreePath {
        match self {
            Self::PathCollision { path, .. } => path,
        }
    }
}
