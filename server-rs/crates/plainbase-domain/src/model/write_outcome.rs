//! Port of `server/src/main/kotlin/com/plainbase/domain/model/WriteOutcome.kt`.

use crate::content::TreePath;

/// The outcome of a write pipeline `write` (PB-WRITE-1). Pure domain: the wire mapping (HTTP status, JSON shape,
/// structured `reason` and error codes) is the create and wire-mapping layer's job, never decided here. The
/// write pipeline produces the cases below; the wire layer maps each `cause` or `field` to a structured code and
/// surfaces diagnostics only as that code, never raw.
///
/// `Written` and four non-success cases were the first set. A not-found outcome stays folded into
/// [`WriteOutcome::Conflict`] (`reason = "page_deleted"`); [`WriteOutcome::UnsupportedEdit`] and
/// [`WriteOutcome::Unreadable`] were added later, and the create-only cases follow them.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WriteOutcome {
    /// Disk write and every post-write step (reindex, and the commit) succeeded. `commit` is the recorded Git
    /// commit SHA the save produced, and `None` when history is off (the write-history hook returns `None` for
    /// the no-op adapter).
    Written {
        new_hash: String,
        commit: Option<String>,
    },
    /// An edit whose base hash no longer matches the bytes on disk. See [`Conflict`].
    Conflict(Conflict),
    /// The submitted buffer changed an immutable URL or identity field (`id`, `slug` or `redirect_from`). That is
    /// a RENAME (the deferred move/rename workflow), not an edit, so NOTHING is written and the pipeline never
    /// falls back to a full rebuild. This is what makes the targeted reindex's skip-the-checkpoint sound by
    /// construction. The wire layer maps it to a structured 409 or 422 reason (e.g. `slug_change_unsupported`).
    UnsupportedEdit { field: String },
    /// The on-disk file could not be read (permission, locked, partial or transient filesystem error), so NOTHING
    /// was written. The wire layer maps it to a retryable code; `cause` is diagnostic, mapped to a structured
    /// code, never surfaced raw.
    Unreadable { cause: String },
    /// The bytes ARE durably on disk, but a post-write step (reindex, or the Git-mode commit) failed. The page is
    /// marked dirty write-ahead (app DB) and reconciled at the next startup. This is a REAL surfaced outcome, never
    /// a 500 and never a fake success. `cause` is mapped to a structured code at the wire route, never surfaced
    /// raw.
    WrittenButUnindexed { new_hash: String, cause: String },
    /// Create: an exclusive create found a file ALREADY at `path` on disk, so NOTHING was written. Distinct from
    /// [`WriteOutcome::Conflict`] (a drift on an EDIT): a create has no base hash and no prior identity, so this
    /// is its own case. Produced ONLY by the create path; the create route maps it to 409 `page_exists`. The PUT
    /// route never produces it.
    AlreadyExists { path: TreePath },
    /// Create (containment): the requested location can never name content, either an ignored or excluded segment
    /// or a symlinked or outside-root existing ancestor (links are not content). NOTHING was written. Produced
    /// ONLY by the create path; the create route maps it to 400 `invalid_create_request`. The PUT route never
    /// produces it.
    InvalidLocation { reason: String },
    /// Create (canonical-URL collision): the prospective canonical URL (`url_path`, a `/`-joined slug path) is
    /// already owned by a DIFFERENT published page, folder or live alias. Publishing would leave the newcomer
    /// URL-less or silently DISPLACE the existing entry's routing. NOTHING was written. Evaluated under the create
    /// monitor against the fresh published snapshot, so a second concurrent URL-colliding create, serialized after
    /// the first's rebuild, sees the claim. Produced ONLY by the create path; the create route maps it to 409
    /// `slug_conflict`. The PUT route never produces it.
    SlugConflict { url_path: String },
}

/// The atomic compare-and-swap found the on-disk file no longer matched the client's `base_hash`, so NOTHING was
/// written.
///
/// `reason` is `content_changed` (the bytes on disk drifted since the client read them) or `page_deleted` (the
/// indexed file is gone). `current_content` and `current_hash` are `None` for `page_deleted`, and so is
/// `current_path`: it is the location the compare-and-swap read the current bytes from (the save's own target), so
/// with no current bytes there is no path to rebase against.
///
/// A named type rather than a struct variant because the Kotlin write pipeline names `WriteOutcome.Conflict` as a
/// return type (`WritePipeline.conflict`), not only as a constructor.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Conflict {
    pub reason: String,
    pub current_content: Option<String>,
    pub current_hash: Option<String>,
    pub current_path: Option<TreePath>,
}
