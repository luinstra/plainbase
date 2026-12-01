//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/DirtyPageRepository.kt`.

use crate::page::PageId;
use crate::repository::StoreError;
use crate::root::{RootedPageId, RootedPath};

/// The WRITE-AHEAD dirty-page journal: durable recovery state for a save that wrote bytes to disk but did not finish
/// its post-write steps. It lives in the APP database (`plainbase.db`): recovery truth is app state, exactly like the
/// checkpoint, never in disposable `search.db` (ADR-0004), and never a flat file (which would re-implement the durable
/// atomic storage the app database gives for free).
///
/// The journal is marked BEFORE the disk write and cleared only after every post-step succeeds, so a crash between the
/// write and the post-steps leaves a recoverable record. Its real payoff is Git-mode commit recovery (a write
/// committed to disk but crashed before `git commit`); without Git the startup rebuild already self-heals the index,
/// but the write-ahead record plus the [`DirtyPage::expected_hash`] drift-skip is what the reconciliation correctness
/// rests on.
pub trait DirtyPageRepository: Send + Sync {
    /// Write-ahead: records `page_id` at `path` as in-flight with `expected_hash` (the hash of the about-to-be-written
    /// bytes) and `stage`. Durable and idempotent (upsert): marked BEFORE the disk write, so a crash between the write
    /// and the post-steps is still recoverable. Replaces the row at `(path.root, page_id)`, including path, hash and
    /// stage.
    fn mark(
        &self,
        page_id: PageId,
        path: &RootedPath,
        expected_hash: &str,
        stage: Stage,
    ) -> Result<(), StoreError>;

    /// Every page still dirty, for startup reconciliation.
    // The query has no ORDER BY. Startup reconciliation recovers and logs pages in SQLite's scan order,
    // which is not guaranteed.
    fn all(&self) -> Result<Vec<DirtyPage>, StoreError>;

    /// True iff ANY dirty row currently carries the rooted `path`. An indexed single-row existence check for the
    /// object-mode poll's live dirty-ahead guard: it runs once per poll candidate under the apply monitor, so it must
    /// not materialize the whole journal ([`all`](Self::all)) per candidate. Preserves the guard's correctness
    /// property: it observes a mark added at any point before the decision (mark precedes the compare-and-set).
    fn is_dirty(&self, path: &RootedPath) -> Result<bool, StoreError>;

    /// The current dirty row for `page_id`, or `None` if none. Captured BEFORE a write-ahead [`mark`](Self::mark)
    /// overwrites it, so a no-write attempt can restore a prior recovery record rather than clobber it.
    fn get(&self, page_id: &RootedPageId) -> Result<Option<DirtyPage>, StoreError>;

    /// Deletes only this rooted id's row; a missing row is a no-op. Called once ALL post-steps have succeeded.
    fn clear(&self, page_id: &RootedPageId) -> Result<(), StoreError>;
}

/// The per-stage status of an in-flight save. The write pipeline uses [`Stage::Writing`] then clears on success; the
/// Git layer adds [`Stage::Committing`] for commit recovery. [`Stage::Indexing`] marks the search and reindex step.
/// Stored as the enum name in TEXT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Stage {
    Writing,
    Committing,
    Indexing,
}

impl Stage {
    /// Every stage in declaration order (Kotlin `entries`).
    pub const ENTRIES: [Stage; 3] = [Stage::Writing, Stage::Committing, Stage::Indexing];

    /// The Kotlin enum name, which is also the stored TEXT.
    pub const fn name(self) -> &'static str {
        match self {
            Stage::Writing => "WRITING",
            Stage::Committing => "COMMITTING",
            Stage::Indexing => "INDEXING",
        }
    }

    /// The stage whose name is exactly `name` (Kotlin `valueOf`), or `None` for any other text.
    // Unknown stored names are errors, not absent rows: the store must turn `None` into a `StoreError`.
    // The JVM adapter lets its decode exception escape; `is_dirty` uses EXISTS and parses no stage.
    // Startup reconciliation reads `all()` before its per-page error handler, so a decode failure fails boot.
    // On the write path, `get` failures reach the HTTP 500 `internal_error` or MCP `internal` tool-error handler.
    // In object mode, serve, reindex and adopt supply `dirtyPaths` closures over `all()` to hydration, which
    // propagates failures: serve refuses startup, adopt reports `adopt: <message>`, and reindex exits with status 1.
    pub fn value_of(name: &str) -> Option<Self> {
        Self::ENTRIES.into_iter().find(|stage| stage.name() == name)
    }
}

/// One dirty-journal row: the page, its rooted on-disk path, the hash being written, and the reached [`Stage`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DirtyPage {
    pub page_id: PageId,
    pub path: RootedPath,
    pub expected_hash: String,
    pub stage: Stage,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_names_round_trip_and_match_exactly() {
        assert_eq!(
            Stage::ENTRIES.map(Stage::name),
            ["WRITING", "COMMITTING", "INDEXING"]
        );
        for stage in Stage::ENTRIES {
            assert_eq!(Stage::value_of(stage.name()), Some(stage));
        }
        assert_eq!(Stage::value_of("writing"), None);
    }
}
