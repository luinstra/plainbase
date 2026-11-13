//! Port of `server/src/main/kotlin/com/plainbase/domain/service/WritePipeline.kt`.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;

use indexmap::IndexMap;

use super::support::source_chain;
use crate::content::{
    CasResult, ContentPathPolicy, ContentRead, ContentStore, CreateResult, TreePath,
    allows_rooted_file,
};
use crate::history::{CommitIdentity, HistoryError};
use crate::kt;
use crate::model::{Conflict, WriteOutcome};
use crate::page::{FrontmatterParser, PageId, PageIndex, RootSection};
use crate::principal::{CreateGrant, EditGrant};
use crate::render::HeadingSlugger;
use crate::repository::{
    DirtyPage, DirtyPageRepository, IdMapRepository, Stage, StoreError, Supersession,
};
use crate::root::{
    RootAvailability, RootName, RootedPageId, RootedPath, Snapshot, UnavailableCause,
};
use crate::service::{
    AbsenceClassifier, AbsenceUnverified, CanonicalUrlBuilder, CitationFactory,
    ContentWriteMonitor, IndexBuilder, RootLossClassifier, RootStoreError, RootUnavailable,
    ServiceError, UrlAliasRegistry,
};

/// The per-root content trees: the store for a root, or `None` when this pipeline has none for it.
pub type RootStoreLookup = Box<dyn Fn(&RootName) -> Option<Arc<dyn ContentStore>> + Send + Sync>;

/// What [`WritePipeline::new`] wires together. Kotlin's constructor parameters become fields, because that many
/// positional parameters fail the `too_many_arguments` lint. Kotlin's defaults, for the two fields that have one: a
/// `history_hook` that records nothing and returns no SHA, and a fresh `monitor` (production passes the one the
/// discussion writer holds).
pub struct WritePipelinePorts {
    /// The per-root content trees. ONE pipeline, N roots: cross-root writes serialize on the single monitor - the
    /// simple, correct default. The [`IndexBuilder`] monitor is separate from this pipeline monitor. The root is never
    /// guessed and never taken from a client path: it rides on the intent, having come from the snapshot page the gate
    /// authorized (an edit) or the validated request field (a create).
    pub stores: RootStoreLookup,
    pub index_builder: Arc<IndexBuilder>,
    pub citations: CitationFactory,
    pub frontmatter_parser: Arc<dyn FrontmatterParser>,
    pub dirty_pages: Arc<dyn DirtyPageRepository>,
    pub id_map: Arc<dyn IdMapRepository>,
    pub alias_registry: Arc<UrlAliasRegistry>,
    /// The availability HOLDER, both directions: the reconcile arms READ it, the post-write absorbers MARK through it.
    pub availability: Arc<RootAvailability>,
    pub history_hook: Arc<dyn WriteHistoryHook>,
    pub policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    pub monitor: Arc<ContentWriteMonitor>,
}

impl std::fmt::Debug for WritePipelinePorts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WritePipelinePorts").finish_non_exhaustive()
    }
}

/// The serialized write pipeline (PB-WRITE-1): the single funnel for a content-mutating save. Every
/// [`write`](Self::write) runs under the shared [`ContentWriteMonitor`], which page saves and Discussion writes both
/// hold. The disk write is a single atomic, disk-authoritative compare-and-swap, and the index update is a targeted
/// reindex of the changed page. Pure domain; no framework imports.
///
/// The critical section, in order:
///  0. **Edit-classification guard**: a buffer that changes `id`/`slug`/`redirect_from` is a RENAME, not an edit -
///     REJECTED with [`WriteOutcome::UnsupportedEdit`], never silently fixed and never rebuild()-fallen-back. This is
///     what makes the targeted reindex's skip-the-checkpoint sound by construction.
///  1. **Write-ahead dirty mark**: the page is marked dirty with the about-to-be written bytes' hash BEFORE the disk
///     write, so a crash between the write and the post-steps is recoverable.
///  2. **Atomic, disk-authoritative CAS** ([`ContentStore::compare_and_swap_write`]): one operation resolves + rechecks
///     identity + renames. No read-then-write TOCTOU window.
///  3. **Targeted reindex** ([`IndexBuilder::reindex`]): one page re-rendered and single-page search upsert; FAILS on a
///     vanished save-path page (contained as [`WriteOutcome::WrittenButUnindexed`]).
///  4. **Clear the mark** only after every post-step succeeds.
///
/// Lock-ordering topology: the pipeline monitor calls into the [`IndexBuilder`] monitor (via
/// [`IndexBuilder::reindex`]) - strictly one-directional, no back-edge, so no deadlock with a concurrent watcher
/// `rebuild()` (which takes only the IndexBuilder monitor).
// hazard 12: Kotlin's monitors are reentrant and neither std `Mutex` is, so the one-directional order has to hold on
// one thread too. Traced: under the pipeline monitor run the journal, the id map and the store calls, the absence
// classifier, the history hook, `IndexBuilder::current` (the holder's read lock, never the builder's monitor), the
// root-loss probe, and the builder's `reindex` and `rebuild_after_create`, which take the builder's monitor. Under that
// monitor the builder calls its publication listeners (search `sync`, the checkpoint replace and the discussion signal)
// and its page listeners (the discussion signal), plus `SearchIndexer::sync_page`. The signal forwards to
// `AnchorPrecompute::published` and `reindexed`, which take only the precompute's own lock and arm its alarm
// (AnchorPrecompute.kt:57-78); search and the checkpoint touch only their databases. None of them takes the
// `ContentWriteMonitor` or calls back into the pipeline, and nothing holding the builder's monitor waits for this one.
// The history hook's git adapter takes its repo-write monitor under this one, the order the discussion writer uses too.
pub struct WritePipeline {
    stores: RootStoreLookup,
    index_builder: Arc<IndexBuilder>,
    citations: CitationFactory,
    frontmatter_parser: Arc<dyn FrontmatterParser>,
    dirty_pages: Arc<dyn DirtyPageRepository>,
    alias_registry: Arc<UrlAliasRegistry>,
    availability: Arc<RootAvailability>,
    history_hook: Arc<dyn WriteHistoryHook>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    monitor: Arc<ContentWriteMonitor>,
    id_map: Arc<dyn IdMapRepository>,
    /// The shared probe-and-mark rule, over the SAME holder (see [`mark_if_root_gone`](Self::mark_if_root_gone)).
    root_loss: RootLossClassifier,
    /// The ONE 404-vs-503 rule, over the SAME durable index this pipeline binds into. Never re-derived here.
    absence: AbsenceClassifier,
}

impl std::fmt::Debug for WritePipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WritePipeline").finish_non_exhaustive()
    }
}

impl WritePipeline {
    pub fn new(ports: WritePipelinePorts) -> WritePipeline {
        let WritePipelinePorts {
            stores,
            index_builder,
            citations,
            frontmatter_parser,
            dirty_pages,
            id_map,
            alias_registry,
            availability,
            history_hook,
            policies,
            monitor,
        } = ports;
        let root_loss = RootLossClassifier::new(Arc::clone(&availability));
        let absence = AbsenceClassifier::new(Arc::clone(&id_map), policies.clone());
        WritePipeline {
            stores,
            index_builder,
            citations,
            frontmatter_parser,
            dirty_pages,
            alias_registry,
            availability,
            history_hook,
            policies,
            monitor,
            id_map,
            root_loss,
            absence,
        }
    }

    /// One save. `_grant` is an unused compile-time witness that `PolicyService::check_edit` ran: the gated mutator
    /// CANNOT be reached without a minted grant.
    // hazard 11: Kotlin throws a root loss from the CAS, an unverified absence, and the journal's, the id map's and the
    // store lookup's failures, none of them caught here; each is an `Err`. Its callers (GuardedMutatingFacade.kt:349,
    // and ProposalService's apply through it) let them reach the edge funnel: 503 `root_unavailable` or
    // `absence_unverified`, otherwise the catch-all 500.
    pub fn write(
        &self,
        _grant: &EditGrant,
        intent: &WriteIntent,
    ) -> Result<WriteOutcome, ServiceError> {
        self.monitor.with_lock(|| self.write_locked(intent))
    }

    fn write_locked(&self, intent: &WriteIntent) -> Result<WriteOutcome, ServiceError> {
        // (0) Edit-classification guard - a rename is rejected, never half-applied.
        if let Some(rejected) = self.classify_edit(intent) {
            return Ok(rejected);
        }
        let rooted_page = RootedPageId {
            root: intent.root.clone(),
            id: intent.page_id,
        };
        let target = RootedPath {
            root: intent.root.clone(),
            path: intent.path.clone(),
        };

        // Capture any prior dirty row (a real WrittenButUnindexed recovery record from an earlier attempt) BEFORE the
        // write-ahead mark overwrites it. A NO-WRITE outcome restores it rather than clobbering/clearing it, so a
        // not-actually-written attempt never destroys a prior record.
        let prior = self.dirty_pages.get(&rooted_page)?;

        // (1) Write-ahead: mark dirty with the new bytes' hash BEFORE the disk write.
        self.dirty_pages.mark(
            intent.page_id,
            &target,
            &self.citations.content_hash(&intent.bytes),
            Stage::Writing,
        )?;

        // (2) Atomic, disk-authoritative CAS, against the GATED root's tree.
        let store = self.require_store(&intent.root)?;
        let hasher = |bytes: &[u8]| self.citations.content_hash(bytes);
        let cas = match store.compare_and_swap_write(
            &intent.path,
            &intent.base_hash,
            &intent.bytes,
            &hasher,
        ) {
            Ok(cas) => cas,
            // hazard 11: Kotlin catches only `RootUnavailable` here (WritePipeline.kt:108); any other store failure
            // passes uncaught and leaves the write-ahead mark, as the last arm does.
            Err(RootStoreError::Unavailable(unavailable)) => {
                // A root-loss THROW is a nothing-written outcome that never reaches the `match` below, so it must undo
                // the write-ahead mark itself: leaving it would journal a WRITING row whose expected hash names bytes
                // that never touched disk - a permanently misleading recovery record minted by a request that wrote
                // nothing, and it would have CLOBBERED any real prior record on the way. Restore, then fail: the 503
                // still lands.
                self.restore_or_clear(&rooted_page, prior.as_ref())?;
                // hazard 11: Kotlin rethrows (:114) to the edge's 503 `root_unavailable` (RouteSupport.kt:401).
                return Err(unavailable.into());
            }
            Err(failure) => return Err(failure.into()),
        };
        match cas {
            // Nothing was written for Deleted/Mismatch and a non-mutated Unreadable - restore the prior recovery record,
            // or clear.
            CasResult::Deleted => {
                self.restore_or_clear(&rooted_page, prior.as_ref())?;
                // `CasResult::Deleted` means the CAS resolved NO FILE to swap - a no-bytes observation, arriving by a
                // different road than a classified read, and it gets the same answer: only the durable INDEX may turn
                // it into "this page was deleted". Reporting `page_deleted` for a page whose binding is still live is
                // the write path's version of the 404 lie - it tells the editor its content has no home and offers to
                // save it as a NEW page, minting a second permalink for a page that is sitting safe on an unmounted
                // disk. So an unverified absence 503s and the buffer survives to be saved again.
                // hazard 11: Kotlin throws `AbsenceUnverified` (:129), and the id map's failure from `absenceAt`,
                // outside any catch; RouteSupport.kt:411 answers the first 503 `absence_unverified`, the second reaches
                // the catch-all 500.
                if self.absence.absence_at(&target)? == ContentRead::AbsenceUnknown {
                    return Err(AbsenceUnverified::at(&target).into());
                }
                Ok(WriteOutcome::Conflict(self.conflict(
                    intent,
                    "page_deleted",
                    None,
                )))
            }
            CasResult::Mismatch { current_bytes, .. } => {
                self.restore_or_clear(&rooted_page, prior.as_ref())?;
                Ok(WriteOutcome::Conflict(self.conflict(
                    intent,
                    "content_changed",
                    current_bytes.as_deref(),
                )))
            }
            CasResult::Unreadable {
                cause,
                target_mutated,
            } => {
                // A mutated target (a non-atomic copy-fallback that may have truncated/partially replaced the file)
                // KEEPS the write-ahead mark set at (1) - expected hash = the INTENDED bytes' hash - so reconcile
                // commits a fully-landed copy or drift-skips a partial. Only a NON-mutated Unreadable (nothing landed)
                // restores-or-clears.
                if !target_mutated {
                    self.restore_or_clear(&rooted_page, prior.as_ref())?;
                }
                Ok(WriteOutcome::Unreadable { cause })
            }
            CasResult::Written { new_hash } => self.commit_and_index(intent, new_hash),
        }
    }

    /// One new-page creation (PB-WRITE-1), on the SAME monitor as [`write`](Self::write) so a create serializes with
    /// every edit through this pipeline monitor. Watcher rebuilds use the separate [`IndexBuilder`] monitor. A create
    /// has no prior content to classify and no `base_hash` - the collision check is the filesystem's own exclusive
    /// create ([`ContentStore::create_exclusive`]), a pipeline outcome, never a route pre-check.
    ///
    /// The critical section mirrors [`write`](Self::write)'s write-ahead-then-post-steps shape:
    ///  0. **Canonical-URL collision guard**: the prospective page/folder canonical URL, read against the published
    ///     snapshot, must not be owned by a DIFFERENT page/folder/live-alias - a hit is [`WriteOutcome::SlugConflict`],
    ///     NOTHING written. The race safety is the shared [`ContentWriteMonitor`], which page saves and Discussion
    ///     writes both hold: it serializes WHOLE create sequences, so two concurrent colliding creates can't interleave
    ///     their check-then-create - the second sees the first's published rebuild and loses cleanly. (The snapshot
    ///     read itself is lock-free - a load of a deeply-immutable index - so this is NOT "read under the rebuild's
    ///     lock"; correctness comes from serializing the create, not from the read.) The residual window is a create
    ///     overlapping an EXTERNAL watcher-driven rebuild (the watcher uses the separate IndexBuilder monitor and a
    ///     file can appear on disk between our read and create) - accepted best-effort like the asset route's
    ///     write-time TOCTOU: never corruption, because the create's own rebuild + [`CanonicalUrlBuilder`]
    ///     deterministically resolve the collision afterward; only the HTTP status can be 201-instead-of-409. This is
    ///     the right home for the check (not a route pre-check): slugs/URLs are snapshot-authoritative, so the verdict
    ///     belongs inside the serialized create, exactly like the CAS for content.
    ///  1. write-ahead dirty mark with the about-to-be-written bytes' hash (a fresh page id has no prior journal row,
    ///     so the no-write branches just clear);
    ///  2. exclusive create - [`CreateResult::Exists`] is [`WriteOutcome::AlreadyExists`]; [`CreateResult::Rejected`]
    ///     is [`WriteOutcome::InvalidLocation`] (containment); [`CreateResult::Unreadable`] is
    ///     [`WriteOutcome::Unreadable`]; [`CreateResult::Created`] runs the post-steps;
    ///  3. bind identity, run the history hook (no-op until Git history), index via a full
    ///     [`IndexBuilder::rebuild_after_create`] (its own scan picks up the just-created file, sidestepping the
    ///     indexed-only read gate and reusing every collision/alias/checkpoint rule), then a targeted
    ///     [`IndexBuilder::reindex`] whose PROPAGATING single-page search upsert surfaces an FTS-sync failure. A
    ///     post-step failure is contained as [`WriteOutcome::WrittenButUnindexed`] (the bytes ARE on disk, the page IS
    ///     dirty).
    ///
    /// `_grant` is an unused compile-time witness that `PolicyService::check_create` ran.
    // hazard 11: Kotlin throws a root loss from the create and the journal's and the store lookup's failures, uncaught
    // here; each is an `Err`, and the create route and the proposal apply let them reach the edge funnel as for `write`.
    pub fn create(
        &self,
        _grant: &CreateGrant,
        intent: &CreateIntent,
    ) -> Result<WriteOutcome, ServiceError> {
        self.monitor.with_lock(|| self.create_locked(intent))
    }

    fn create_locked(&self, intent: &CreateIntent) -> Result<WriteOutcome, ServiceError> {
        // (0) Canonical-URL collision guard, under the monitor against the fresh snapshot - BEFORE any write or dirty
        // mark, so a no-write conflict never touches the journal at all.
        if let Some(url_path) = self.canonical_url_collision(intent) {
            return Ok(WriteOutcome::SlugConflict { url_path });
        }
        let rooted_page = RootedPageId {
            root: intent.root.clone(),
            id: intent.page_id,
        };

        // (1) Write-ahead: mark dirty with the new bytes' hash BEFORE the disk create. A fresh page id has no prior
        // recovery row, so a no-write outcome simply clears the mark.
        self.dirty_pages.mark(
            intent.page_id,
            &RootedPath {
                root: intent.root.clone(),
                path: intent.path.clone(),
            },
            &self.citations.content_hash(&intent.bytes),
            Stage::Writing,
        )?;

        // (2) Exclusive create (write-if-absent) - collision is a race-safe pipeline outcome, not a pre-check.
        let store = self.require_store(&intent.root)?;
        let hasher = |bytes: &[u8]| self.citations.content_hash(bytes);
        let create = match store.create_exclusive(&intent.path, &intent.bytes, &hasher) {
            Ok(create) => create,
            // hazard 11: Kotlin catches only `RootUnavailable` here (WritePipeline.kt:202).
            Err(RootStoreError::Unavailable(unavailable)) => {
                // The write()-arm rule, for the create: a root-loss failure wrote nothing, so it clears the write-ahead
                // mark (a fresh page id has no prior row to restore) rather than journaling a WRITING row for a create
                // that never happened. Then fail - the 503 still reaches the wire.
                self.dirty_pages.clear(&rooted_page)?;
                // hazard 11: Kotlin rethrows (:207) to the edge's 503 `root_unavailable`.
                return Err(unavailable.into());
            }
            Err(failure) => return Err(failure.into()),
        };
        match create {
            CreateResult::Exists { path } => {
                self.dirty_pages.clear(&rooted_page)?;
                Ok(WriteOutcome::AlreadyExists { path })
            }
            CreateResult::Rejected { reason } => {
                // an uncreatable location - NOTHING written
                self.dirty_pages.clear(&rooted_page)?;
                Ok(WriteOutcome::InvalidLocation { reason })
            }
            CreateResult::Unreadable {
                cause,
                target_mutated,
            } => {
                // A mutated target (the authority may already hold the created bytes) KEEPS the write-ahead mark set at
                // (1), mirroring write()'s CAS arm, so reconcile commits a fully-landed create or drift-skips. Only a
                // nothing-landed Unreadable clears.
                if !target_mutated {
                    self.dirty_pages.clear(&rooted_page)?;
                }
                Ok(WriteOutcome::Unreadable { cause })
            }
            CreateResult::Created { new_hash } => self.create_and_index(intent, new_hash),
            // ParentMissing is produced ONLY by `ContentStore::write_asset_exclusive` (asset writes); the page create
            // path uses `create_exclusive`, which creates parents and never returns it. Unreachable here.
            // hazard 11: Kotlin's `error()` (:228) is outside any catch, so it reaches the edge's catch-all 500 (or the
            // proposal apply's recovery, which catches every failure); this panic is that 500.
            CreateResult::ParentMissing => {
                panic!("createExclusive never returns ParentMissing; it is asset-write-only (W3b)")
            }
        }
    }

    /// (3) Post-create steps; the bytes are already durably on disk and the page already marked dirty.
    // hazard 11: Kotlin's `runCatching` (WritePipeline.kt:234) contains every Exception of the body as
    // WrittenButUnindexed. The body's checks (the availability belt at :248, the builder's refusals) are `Err`s, and it
    // runs under `catch_unwind` because the journal mark is durable recovery state: a panic gets the same recovery.
    fn create_and_index(
        &self,
        intent: &CreateIntent,
        new_hash: String,
    ) -> Result<WriteOutcome, ServiceError> {
        let target = RootedPath {
            root: intent.root.clone(),
            path: intent.path.clone(),
        };
        let attempt = contained(|| {
            // the create composed the id INTO frontmatter
            // Kotlin's `bind` defaults its supersession to NONE: a bind that states no authority displaces nobody.
            self.id_map
                .bind(&target, intent.page_id, true, &Supersession::none())?;
            // The create's commit SHA (None off Git). A plain POST /pages leaves author/committer None (server
            // identity); create-apply threads the proposer->author + approver->committer (an in-glob agent: both =
            // agent).
            let commit = self.history_hook.commit(
                &intent.root,
                &intent.path,
                &intent.bytes,
                intent.author.as_ref(),
                intent.committer.as_ref(),
            )?;
            // The full pass may use the CREATE-only unchanged-binding confirmation when its evidence is eligible.
            self.index_builder.rebuild_after_create(&target)?;
            // A rebuild no longer FAILS on a lost root - it probes, marks, skips, carries and returns normally - so
            // `it returned, so it worked` is no longer true and a containment around it is not a guard. Re-read the
            // mark the rebuild itself just made: a create into a root that died mid-request must never answer success.
            // Today this is a BELT (the reindex below always fails first, because the just-created page cannot be in a
            // carried-forward section that predates it), but that safety is emergent, and a plausible "why do we index
            // twice?" refactor would silently remove it.
            if !self.availability.current().is_available(&intent.root) {
                // hazard 11: Kotlin throws RootUnavailable (:248) into the containment below.
                return Err(RootUnavailable {
                    root: intent.root.clone(),
                    reason: UnavailableCause::Vanished,
                }
                .into());
            }
            // rebuild()'s publication-listener search sync is best-effort (its listener failures are swallowed+logged),
            // so a failed FTS sync would otherwise yield a clean 201 with the page missing from search and no retry. A
            // targeted reindex() of the now-published page upserts it via the PROPAGATING `SearchIndexer::sync_page` -
            // a search-sync failure fails here, so it lands in the containment below as WrittenButUnindexed (the SAME
            // guarantee PUT gives) and the dirty mark is RETAINED for reconcile. Idempotent on success (a second
            // single-page upsert).
            //
            // Pinned to the LOCATION the bytes went to, never to the page id: the rebuild just above is itself the
            // window in which ANOTHER root can legally begin holding this same id (ADR-0012), and an id-addressed
            // reindex would then have to pick a root and could index a file this create never wrote.
            self.index_builder.reindex(&target)?;
            // every post-step succeeded - clear the write-ahead mark
            self.dirty_pages.clear(&RootedPageId {
                root: intent.root.clone(),
                id: intent.page_id,
            })?;
            Ok(WriteOutcome::Written {
                new_hash: new_hash.clone(),
                commit,
            })
        });
        let failure = match attempt {
            Ok(outcome) => return Ok(outcome),
            Err(failure) => failure,
        };
        // hazard 11: Kotlin rethrows a JVM `Error` here (:263); its Rust counterparts (out of memory, stack overflow)
        // abort the process instead, so there is nothing to rethrow.
        // The bytes ARE on disk and the page is ALREADY marked dirty (write-ahead). Leave the mark; the next startup
        // reconciles. The cause is mapped to a structured code at the create route.
        self.mark_if_root_gone(&intent.root)?;
        // hazard 11: Kotlin logs the throwable with its causes (:267); the source chain is that text.
        tracing::error!(
            error = %source_chain(&failure),
            "create wrote {} but a post-write step failed; left dirty for reconcile",
            intent.path.value()
        );
        Ok(WriteOutcome::WrittenButUnindexed {
            new_hash,
            // hazard 13: Kotlin stores `failure.message ?: failure::class.simpleName ?: "unknown"` (:268). Every Rust
            // failure has a message: `to_string()` through the transparent `ServiceError` is the failure's own text,
            // and a caught panic carries its `panic!` text, or "unknown" when its payload is not text (it has no class
            // name to fall back to).
            cause: failure.to_string(),
        })
    }

    /// The first prospective canonical URL the create would claim that a DIFFERENT existing entry already owns (so
    /// publishing would displace it or leave the newcomer URL-less), as a `/`-joined string, or `None` when the whole
    /// footprint is free. SNAPSHOT-authoritative and grounded in the same machinery rebuild uses
    /// ([`CanonicalUrlBuilder`]/[`HeadingSlugger`]); evaluated under the create monitor against the fresh
    /// [`IndexBuilder::current`], so two concurrent URL-colliding creates serialize - the second sees the first's
    /// published claim. Same-role per ADR-0002:
    ///  - each NEW (not-yet-indexed) FOLDER segment's URL vs existing FOLDER URLs;
    ///  - the new PAGE's URL vs existing PAGE URLs and LIVE aliases (a dangling alias whose target id is absent from
    ///    the snapshot is ignored - the next rebuild's shadow-sweep drops it, so it must not permanently block the
    ///    create).
    ///
    /// The new page's frontmatter `slug` and the on-disk path come straight from `intent` (the route composed the
    /// bytes), so the computed URL is byte-identical to what the page would publish at.
    fn canonical_url_collision(&self, intent: &CreateIntent) -> Option<String> {
        // Root-scoped end to end: URL space is per root, so the walk, the page-URL probe and the alias probe all read
        // the INTENT's root's section - the root the gate authorized, carried on the intent. The snapshot read is a
        // DELIBERATE fresh one (that is what makes two concurrent URL-colliding creates serialize under the monitor);
        // freshness is the feature, and the ROOT is pinned, so a rebuild landing under it can change WHICH pages it
        // sees but never WHICH root it consults.
        let snapshot = self.index_builder.current();
        let section = snapshot.section(&intent.root);
        let frontmatter = self.frontmatter_parser.parse(&intent.bytes);
        let slug_override = frontmatter.scalar("slug");
        match walk_folder_urls(intent.path.parent().as_ref(), &section) {
            FolderUrlWalk::Unavailable => None,
            FolderUrlWalk::Collision(url) => Some(url),
            FolderUrlWalk::Available(prefix) => {
                self.page_url_collision(intent, prefix.as_ref(), slug_override, &snapshot)
            }
        }
    }

    fn page_url_collision(
        &self,
        intent: &CreateIntent,
        prefix: Option<&TreePath>,
        slug_override: Option<&str>,
        snapshot: &PageIndex,
    ) -> Option<String> {
        // The new page's full canonical URL: the (possibly None = root) prefix + the page slug.
        let name = intent.path.name();
        let page_slug = HeadingSlugger::slugify(
            slug_override.unwrap_or_else(|| name.strip_suffix(".md").unwrap_or(name)),
            HeadingSlugger::PAGE_FALLBACK,
        );
        // hazard 11: Kotlin's `resolveChild` and `TreePath.require` (:334) throw IllegalArgumentException only for an
        // invalid segment, and a slug has no `/`, is never empty or a dot segment, and holds no NUL; the panic marks
        // that impossible case as the bug it would be.
        let page_url =
            TreePath::child_of(prefix, &page_slug).unwrap_or_else(|error| panic!("{error}"));
        let probe = RootedPath {
            root: intent.root.clone(),
            path: page_url,
        };
        let page_owner = snapshot.by_url_path().get(&probe);
        // Only a LIVE alias blocks: a row pointing at a page id no longer in THIS root is dangling (the shadow-sweep
        // hasn't dropped it yet) and must not permanently wedge the URL. Liveness is judged in the alias's OWN root - an
        // alias is a within-root redirect, so a page that now holds the id under a DIFFERENT root (its own page, legal
        // since ADR-0012) leaves this row just as dangling as an absent id would, and a bare-page-id probe would read it
        // as live and 409 a create that should have succeeded.
        // hazard 7: not a regex match; `find` is the alias registry lookup.
        let alias_target = self.alias_registry.find(&probe);
        let live_alias = alias_target.is_some_and(|target| {
            snapshot
                .page_at(&RootedPageId {
                    root: intent.root.clone(),
                    id: target.id,
                })
                .is_some()
        });
        if page_owner.is_some_and(|owner| owner.path != intent.path) || live_alias {
            // page-page, or a live alias
            Some(probe.path.value())
        } else {
            None
        }
    }

    /// A no-write outcome restores any prior dirty row rather than clearing it (the dirty-row-clobber fix): the
    /// write-ahead [`mark`](DirtyPageRepository::mark) overwrote it with THIS attempt's hash, but nothing was actually
    /// written, so the earlier on-disk-but-unindexed recovery record must survive. With no prior row, the page simply
    /// clears (nothing to reconcile).
    fn restore_or_clear(
        &self,
        page_id: &RootedPageId,
        prior: Option<&DirtyPage>,
    ) -> Result<(), StoreError> {
        match prior {
            Some(prior) => self.dirty_pages.mark(
                prior.page_id,
                &prior.path,
                &prior.expected_hash,
                prior.stage,
            ),
            None => self.dirty_pages.clear(page_id),
        }
    }

    /// Deterministic startup reconciliation of a prior interrupted save, once, under the pipeline monitor. It cannot
    /// race an in-flight save (the engine is not serving yet); a watcher `rebuild()` may race but is safe by the
    /// one-directional lock order.
    ///
    /// Drift-skip: a page whose on-disk hash no longer matches the recorded [`DirtyPage::expected_hash`] had an
    /// external edit land after the crash - do NOT re-commit or re-index the stale intent; leave the mark for an
    /// operator. A failed step leaves the page dirty for the next boot (idempotent) - never crashing serve().
    ///
    /// **A row is never CLEARED on evidence a missing root could not supply (ADR-0011 D5).** The journal row is an
    /// interrupted save's ONLY recovery record, so it is skipped-and-WARNed rather than cleared whenever the root cannot
    /// answer for its page: when the root is DETACHED (there is no store to read at all), when it is already marked
    /// UNAVAILABLE, and - the arm the two status checks CANNOT cover - when the classified read comes back `RootDown`,
    /// i.e. the root went away and nothing has marked it yet. Not even a genuine deletion under a LIVE root clears it
    /// here: only an absence proof does.
    // hazard 11: Kotlin throws the journal's failure from `all()` (:385) and a failing root probe from inside the
    // per-page catch (:395), which ends the loop; both leave here as the `Err`. The boot caller (Application.kt:504)
    // runs inside the serve run's catch at Application.kt:527, which records it as the boot's failure.
    pub fn reconcile_dirty_pages(&self) -> Result<(), ServiceError> {
        self.monitor
            .with_lock(|| self.reconcile_dirty_pages_locked())
    }

    fn reconcile_dirty_pages_locked(&self) -> Result<(), ServiceError> {
        let dirty = self.dirty_pages.all()?;
        if dirty.is_empty() {
            return Ok(());
        }
        tracing::info!(
            "reconciling {} dirty page(s) from a prior interrupted save",
            dirty.len()
        );
        let available = self.availability.current();
        for page in &dirty {
            let root = &page.path.root;
            // hazard 11: Kotlin's per-page `runCatching` (WritePipeline.kt:391) contains each page's Exception, so one
            // page's failure never stops the others. The body runs under `catch_unwind` because the row it protects is
            // durable recovery state: a panic gets the same recovery.
            let Err(failure) = contained(|| self.reconcile_dirty_page(page, &available)) else {
                continue;
            };
            // hazard 11: Kotlin rethrows a JVM `Error` here (:394); its Rust counterparts abort the process instead.
            self.mark_if_root_gone(root)?;
            // hazard 11: Kotlin logs the throwable with its causes (:396); the source chain is that text.
            tracing::error!(
                error = %source_chain(&failure),
                "reconciliation of {} failed; leaving it dirty for the next startup",
                page.path.path.value()
            );
        }
        Ok(())
    }

    fn reconcile_dirty_page(
        &self,
        page: &DirtyPage,
        available: &Snapshot,
    ) -> Result<(), ServiceError> {
        let root = &page.path.root;
        if !allows_rooted_file(&self.policies, &page.path) {
            tracing::debug!(
                "dirty page {} is hidden by root policy for '{root}'; leaving it journaled without reading or rewriting \
                 it",
                page.path.path.value()
            );
            return Ok(());
        }
        // The cheap status arms, first: DETACHED (a root whose rows outlive its name in `roots {}` - it has no store, so
        // there is nothing to read) and already-marked UNAVAILABLE. Neither may clear.
        // The store found here is the one Kotlin looks up again for the read (:424); one lookup answers both.
        let Some(store) = self.known_store(root) else {
            tracing::warn!(
                "dirty page {} belongs to root '{root}', which is not configured; leaving it journaled for a boot where \
                 that root is back",
                page.path.path.value()
            );
            return Ok(());
        };
        if !available.is_available(root) {
            tracing::warn!(
                "dirty page {} belongs to root '{root}', which is not serving; leaving it journaled for a boot where \
                 that root is back",
                page.path.path.value()
            );
            return Ok(());
        }
        match self.absence.read(&*store, &page.path)? {
            ContentRead::Bytes(bytes) => self.reconcile_dirty_bytes(page, &bytes),
            // The status arms passed and the root STILL turned out to be gone - the unmarked window. A bare absence here
            // would have taken a clear arm and silently destroyed an interrupted save's recovery record because the
            // whole disk was missing.
            ContentRead::RootDown => {
                tracing::warn!(
                    "dirty page {}: root '{root}' went away under the reconcile; leaving it journaled (nothing is \
                     cleared for a root that cannot answer for its pages)",
                    page.path.path.value()
                );
                Ok(())
            }
            // **NEITHER absence clears, and they are one arm because they have one answer.** "The file is not there" is
            // not "the page was deleted" - it is equally what a failed submount, a partial restore and a decoy tree look
            // like - and this row is an interrupted save's ONLY recovery record. It is USER CONTENT. Even
            // `ConfirmedAbsent` does not clear it: "the index does not have this page" is not the same fact as "we are
            // authorized to destroy its recovery record", and for a page whose save was interrupted BEFORE its bind the
            // index never had it in the first place - so a clear-on-confirmed rule would destroy exactly the rows most in
            // need of recovery. It is cleared in ONE place, the proof-apply transaction, alongside the retirement of the
            // binding it belongs to (`RetirementRepository::apply_proofs`) - never on a bare read.
            ContentRead::AbsenceUnknown | ContentRead::ConfirmedAbsent => {
                tracing::warn!(
                    "dirty page {} is not on disk under a live root '{root}'; leaving it journaled. Nothing but an \
                     absence PROOF may destroy an interrupted save's recovery record, and in C0 there is no proof \
                     source - if the page really was deleted, the row is cleared when one arrives.",
                    page.path.path.value()
                );
                Ok(())
            }
        }
    }

    fn reconcile_dirty_bytes(&self, page: &DirtyPage, on_disk: &[u8]) -> Result<(), ServiceError> {
        if self.citations.content_hash(on_disk) != page.expected_hash {
            tracing::warn!(
                "dirty page {} drifted on disk since the interrupted save; skipping reconcile (left marked)",
                page.path.path.value()
            );
            return Ok(());
        }
        let root = &page.path.root;
        // idempotent commit recovery
        self.history_hook
            .commit_unattributed(root, &page.path.path, on_disk)?;
        // The journal row's OWN RootedPath - the location the interrupted save wrote to. This path is ungated and runs
        // at boot against a snapshot the startup rebuild has already published, so an id-addressed reindex here would be
        // the same cross-root re-derivation the write path forbids.
        // tolerated to fail only if the page truly vanished - contained by the caller
        self.index_builder.reindex(&page.path)?;
        self.dirty_pages.clear(&RootedPageId {
            root: root.clone(),
            id: page.page_id,
        })?;
        Ok(())
    }

    /// The store for `root`, or `None` when this pipeline has none. A root name read back off a DURABLE ROW is
    /// UNTRUSTED: `plainbase.db` outlives `roots {}`, so a row can name a root the registry has never heard of, and the
    /// per-root store map is registry-built.
    // hazard 11: Kotlin's `runCatching { stores(root) }` (:477, :492) absorbs the lookup's IllegalArgumentException for
    // an unregistered root; the lookup returns `None` for it here.
    fn known_store(&self, root: &RootName) -> Option<Arc<dyn ContentStore>> {
        (self.stores)(root)
    }

    /// The store for a root the caller already resolved: an edit's root is its gated snapshot page's, and the route
    /// validated a create's.
    // hazard 11: Kotlin's bare `stores(root)` (:105, :201) throws IllegalArgumentException for an unregistered root
    // (RootStores.kt:11-13), outside any catch, so the write-ahead mark stays and the edge answers its catch-all 500;
    // this is that `Err`, with the composition root's message.
    fn require_store(&self, root: &RootName) -> Result<Arc<dyn ContentStore>, ServiceError> {
        self.known_store(root).ok_or_else(|| {
            ServiceError::Internal(
                format!(
                    "no store for root '{root}': a per-root lookup ran on an unregistered root - resolve \
                     PageRootResolver.statusOf first"
                )
                .into(),
            )
        })
    }

    /// Probe `root` and MARK it if it is gone - called at the TOP of each post-write containment, before the outcome
    /// is built. The OUTCOMES those containments produce are correct and settled (bytes on disk, dirty mark retained, a
    /// 503-class answer); what was missing is the MARK, so reads kept serving a root that was no longer there. Marking
    /// and answering are separate obligations, which is why this MARKS but does not fail on a gone root - the shared
    /// [`RootLossClassifier`] owns the probe-and-mark itself, so the rule has one implementation.
    ///
    /// It is what covers the COMMIT-HOOK arm, which the index builder's own classifiers cannot reach - git can fail on
    /// a vanished root before `reindex` is ever called.
    // hazard 11: Kotlin lets a throwing probe out of here and out of the catch that called it (:266, :395, :513),
    // replacing the outcome; the probe's failure is this `Err`.
    fn mark_if_root_gone(&self, root: &RootName) -> Result<(), RootStoreError> {
        // A root name off a DURABLE ROW may name a root this pipeline has no store for (see `known_store`) - there is
        // nothing to probe there, and nothing to mark.
        // hazard 11: Kotlin's `runCatching { stores(root) }.getOrNull()` (:492) absorbs the lookup's throw; here it is
        // the lookup's `None`.
        let Some(store) = self.known_store(root) else {
            return Ok(());
        };
        self.root_loss.mark_if_gone(root, &*store)?;
        Ok(())
    }

    /// (3)+(4) Post-write steps; the bytes are already durably on disk and the page already marked dirty.
    // hazard 11: Kotlin's `runCatching` (WritePipeline.kt:498) contains every Exception of the body as
    // WrittenButUnindexed. The body runs under `catch_unwind` because the journal mark is durable recovery state: a panic
    // gets the same recovery.
    fn commit_and_index(
        &self,
        intent: &WriteIntent,
        new_hash: String,
    ) -> Result<WriteOutcome, ServiceError> {
        let attempt = contained(|| {
            // The save's commit SHA (None off Git). Threads the proposer->author + approver->committer attribution from
            // the apply call site through [`WriteIntent`]; a plain PUT leaves them None (server identity).
            let commit = self.history_hook.commit(
                &intent.root,
                &intent.path,
                &intent.bytes,
                intent.author.as_ref(),
                intent.committer.as_ref(),
            )?;
            // Targeted reindex; FAILS on a vanished save-path page. Addressed by the LOCATION the CAS just wrote to -
            // never by the page id, which a concurrent rebuild can make AMBIGUOUS by admitting that same id under
            // another root between the CAS and this call, sending the reindex at a file these bytes never touched.
            self.index_builder.reindex(&RootedPath {
                root: intent.root.clone(),
                path: intent.path.clone(),
            })?;
            // every post-step succeeded - clear the write-ahead mark
            self.dirty_pages.clear(&RootedPageId {
                root: intent.root.clone(),
                id: intent.page_id,
            })?;
            Ok(WriteOutcome::Written {
                new_hash: new_hash.clone(),
                commit,
            })
        });
        let failure = match attempt {
            Ok(outcome) => return Ok(outcome),
            Err(failure) => failure,
        };
        // hazard 11: Kotlin rethrows a JVM `Error` here (:510); its Rust counterparts abort the process instead.
        // The bytes ARE on disk and the page is ALREADY marked dirty (write-ahead). Leave the mark; the next startup
        // reconciles. The cause is mapped to a structured code at the wire route.
        self.mark_if_root_gone(&intent.root)?;
        // hazard 11: Kotlin logs the throwable with its causes (:514); the source chain is that text.
        tracing::error!(
            error = %source_chain(&failure),
            "save wrote {} but a post-write step failed; left dirty for reconcile",
            intent.path.value()
        );
        Ok(WriteOutcome::WrittenButUnindexed {
            new_hash,
            // hazard 13: Kotlin stores `failure.message ?: failure::class.simpleName ?: "unknown"` (:515); see
            // `create_and_index` for how each Rust failure supplies it.
            cause: failure.to_string(),
        })
    }

    /// The id/slug/redirect_from rename guard: any change to a URL/identity-deriving field is a rename, returned as
    /// [`WriteOutcome::UnsupportedEdit`]; a pure content edit returns `None`. An unknown page returns `None` too - the
    /// CAS then reports `page_deleted`.
    ///
    /// id/slug/redirect_from are all compared like-for-like against the CURRENT published frontmatter, so REMOVING a
    /// materialized `id:` line (None vs present) is a change and rejected, and a body-only edit to a page whose on-disk
    /// id legitimately differs from its assigned page id (a duplicate/adopted page) is ALLOWED - the comparison is
    /// against the file's own current id, never the page id.
    ///
    /// The comparison TARGET is the page the bytes are about to land on - [`RootedPath`], the same pinned target the CAS
    /// and the reindex take - never the bare page id. A guard is only as good as what it compares against: another root
    /// can begin holding that same id between the gate and this call (ADR-0012), and an id-addressed lookup would then
    /// diff the submitted frontmatter against a DIFFERENT page's, letting a rename through whenever the foreign page
    /// happens to carry the new value (and rejecting a legitimate body edit whenever it does not). It never decides
    /// WHERE the bytes go - which is exactly why this looked benign - but a rename that gets PERMITTED is then written
    /// and preserved by the (root-pinned) reindex, so the identity/URL fields drift from disk with no error anywhere.
    fn classify_edit(&self, intent: &WriteIntent) -> Option<WriteOutcome> {
        let snapshot = self.index_builder.current();
        let current = snapshot.by_path().get(&RootedPath {
            root: intent.root.clone(),
            path: intent.path.clone(),
        })?;
        let submitted = self.frontmatter_parser.parse(&intent.bytes);
        let unsupported = |field: &str| {
            Some(WriteOutcome::UnsupportedEdit {
                field: field.to_owned(),
            })
        };
        if submitted.scalar("id") != current.frontmatter.scalar("id") {
            return unsupported("id");
        }
        if submitted.scalar("slug") != current.frontmatter.scalar("slug") {
            return unsupported("slug");
        }
        if submitted.strings("redirect_from") != current.frontmatter.strings("redirect_from") {
            return unsupported("redirect_from");
        }
        None
    }

    /// Shapes a CAS conflict into the wire-neutral outcome - lenient UTF-8 to match `IndexedPage::markdown`.
    ///
    /// The conflict's `current_path` is the location the CAS actually read `current` from, i.e. the intent's own pinned
    /// target - not a snapshot lookup. A bare-page-id lookup here was wrong for the
    /// [`classify_edit`](Self::classify_edit) reason AND had nothing to look up: the conflicting bytes came from THIS
    /// root's THIS path, and a bare id may be held by SEVERAL roots (ADR-0012), so the snapshot could have named a
    /// foreign root's file as the thing to rebase onto. A `page_deleted` (no current bytes) carries no path at all,
    /// which is also the shape the wire freezes.
    fn conflict(&self, intent: &WriteIntent, reason: &str, current: Option<&[u8]>) -> Conflict {
        Conflict {
            reason: reason.to_owned(),
            // Kotlin `String(bytes, Charsets.UTF_8)`: the JDK's replacing decoder, as `decodeToString`.
            current_content: current.map(kt::decode_to_string),
            current_hash: current.map(|bytes| self.citations.content_hash(bytes)),
            current_path: current.map(|_| intent.path.clone()),
        }
    }
}

/// Runs one contained step: its own `Err`, or a caught panic as the failure it stands for (a Kotlin
/// RuntimeException), carrying the `panic!` text.
fn contained<T>(step: impl FnOnce() -> Result<T, ServiceError>) -> Result<T, ServiceError> {
    panic::catch_unwind(AssertUnwindSafe(step))
        .unwrap_or_else(|payload| Err(ServiceError::Internal(panic_text(payload).into())))
}

/// A panic payload's text: the `panic!` message, or "unknown" for a payload that is not text, which has neither a
/// message nor a class name.
fn panic_text(payload: Box<dyn Any + Send>) -> String {
    super::support::panic_text(&*payload, "unknown").to_owned()
}

/// The ancestor-folder walk of a create's canonical-URL guard.
enum FolderUrlWalk {
    Unavailable,
    Collision(String),
    Available(Option<TreePath>),
}

fn walk_folder_urls(folder_path: Option<&TreePath>, section: &RootSection) -> FolderUrlWalk {
    let existing_folder_urls = CanonicalUrlBuilder::folder_url_paths(&section.folders);
    // hazard 3: Kotlin's `toSet()` (:304) is only probed.
    let indexed_folder_paths: HashSet<&TreePath> =
        section.folders.iter().map(|folder| &folder.path).collect();
    // hazard 3: Kotlin's `toMap()` (:305) is only looked up; collecting keeps its last-wins value for a repeated URL.
    let folder_url_owner: HashMap<&TreePath, &TreePath> = existing_folder_urls
        .iter()
        .filter_map(|(path, url)| url.as_ref().map(|url| (url, path)))
        .collect();

    // Walk the ancestor folders root-first, building the URL prefix the way the index does: an indexed ancestor
    // contributes its OWN canonical URL whole (None means a lost-collision subtree, so no collision is possible: stop);
    // a new ancestor contributes slugify(dir name) and must not displace an existing folder's URL.
    let Some(folder_path) = folder_path else {
        return FolderUrlWalk::Available(None);
    };
    let mut prefix: Option<TreePath> = None;
    for taken in 1..=folder_path.segments().len() {
        // hazard 1: Kotlin's `take(i)` (:313) takes list elements (path segments), not string units.
        // hazard 11: Kotlin's `TreePath.require` (:313) throws only for an invalid path, and the leading segments of a
        // valid path rejoin into a valid one; the panic marks that impossible case as the bug it would be.
        let ancestor = TreePath::require(&folder_path.segments()[..taken].join("/"))
            .unwrap_or_else(|error| panic!("{error}"));
        if indexed_folder_paths.contains(&ancestor) {
            match existing_folder_urls.get(&ancestor) {
                Some(Some(url)) => prefix = Some(url.clone()),
                _ => return FolderUrlWalk::Unavailable,
            }
        } else {
            let segment = HeadingSlugger::slugify(ancestor.name(), HeadingSlugger::FOLDER_FALLBACK);
            // hazard 11: as above for `resolveChild` and `TreePath.require` (:318): a slug is always a valid segment.
            let url = TreePath::child_of(prefix.as_ref(), &segment)
                .unwrap_or_else(|error| panic!("{error}"));
            if folder_url_owner
                .get(&url)
                .is_some_and(|owner| **owner != ancestor)
            {
                return FolderUrlWalk::Collision(url.value());
            }
            prefix = Some(url);
        }
    }
    FolderUrlWalk::Available(prefix)
}

/// One content-mutating save. `root`+`path` is the on-disk location; `page_id` the immutable identity at that path;
/// `base_hash` the frozen `CitationFactory::content_hash` the client computed over the bytes it last saw; `bytes` the
/// EXACT full document buffer to write VERBATIM - never reserialized, never patched. `author`/`committer` are the
/// optional git attribution threaded from the apply call site (the proposer->author, approver->committer); a plain PUT
/// leaves them `None`, the server default identity.
///
/// `root` comes from the SERVER side, always: it is the root of the snapshot page the write gate authorized, threaded
/// here off the SAME snapshot object the gate read. Gate-root and write-root are therefore one object's answer by
/// construction, so a rebuild that admits the id under another root mid-request cannot make them disagree - the race
/// is unreachable rather than detected.
// Array field on a one-shot param (never a map key). Kotlin's generated equality compares `bytes` by array identity,
// where the derived PartialEq compares contents; nothing compares two intents, so the difference is unobservable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WriteIntent {
    pub page_id: PageId,
    pub root: RootName,
    pub path: TreePath,
    pub base_hash: String,
    pub bytes: Vec<u8>,
    pub author: Option<CommitIdentity>,
    pub committer: Option<CommitIdentity>,
}

/// One new-page creation (PB-WRITE-1). `root`+`path` is the server-derived on-disk location, `page_id` the freshly
/// minted identity (materialized into `bytes`' frontmatter from birth), `bytes` the EXACT composed document buffer to
/// write VERBATIM (frontmatter + body) - never reserialized. `author`/`committer` are the optional git attribution
/// threaded from the create-apply call site (the proposer->author, approver->committer); a plain POST /pages leaves
/// them `None`, the server default identity (and an in-glob COMMIT agent direct create stamps the agent identity as
/// BOTH).
///
/// A create is the ONE write whose root comes from the REQUEST rather than from a resolved page - explicitly, in its own
/// `root` field, never inferred from the first path segment. Silently retargeting a WRITE because a folder name happens
/// to match a root name is not acceptable for mutations: explicit beats inference where bytes land. The route validates
/// the declared name against the registry (400 `invalid_root`) BEFORE the gate, so this field always names a registered
/// root.
// Array field on a one-shot param (never a map key); its derived equality compares contents, as on `WriteIntent`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CreateIntent {
    pub page_id: PageId,
    pub root: RootName,
    pub path: TreePath,
    pub bytes: Vec<u8>,
    pub author: Option<CommitIdentity>,
    pub committer: Option<CommitIdentity>,
}

/// The Git seam (PB-WRITE-1): a no-op in the base write layer, keeping the `WrittenButUnindexed`/commit-recovery paths
/// real and testable WITHOUT a history provider. The Git/history integration wires its real `HistoryProvider::commit`
/// adapter in at the composition root - a wiring change, not a signature change.
///
/// Returns the recorded commit SHA: the save's new commit in Git mode, or `None` when history is off / the no-op. The
/// SHA threads into [`WriteOutcome::Written`]'s `commit` so the wire response carries the save's commit. A plain
/// `Option<String>` (not a domain `Commit`) keeps this seam framework-free.
///
/// `author`/`committer` carry the optional git attribution: the proposer (author) + approver (committer) on the apply
/// path; `None` elsewhere, the server default identity. The no-attribution callers use
/// [`<dyn WriteHistoryHook>::commit_unattributed`], Kotlin's no-arg extension.
///
/// `root` selects WHICH root's history provider records the commit: history is per-root topology (a root may have none
/// at all, and Plainbase never commits into a repo it does not own), so the composition root dispatches over the
/// per-root provider map rather than closing over one.
pub trait WriteHistoryHook: Send + Sync {
    // hazard 11: Kotlin throws; WritePipeline.kt:234-269 (create) and :498-516 (save) contain every failure as
    // WrittenButUnindexed with the failure's message, and the reconcile's per-page catch (:391-397) logs it and leaves
    // the page dirty.
    fn commit(
        &self,
        root: &RootName,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError>;
}

impl dyn WriteHistoryHook {
    /// A no-attribution commit (the PUT/create/reconcile paths): the server default identity.
    // Kotlin's extension `WriteHistoryHook.commit(root, path, bytes)`, renamed: Rust has no overloading.
    pub fn commit_unattributed(
        &self,
        root: &RootName,
        path: &TreePath,
        bytes: &[u8],
    ) -> Result<Option<String>, HistoryError> {
        self.commit(root, path, bytes, None, None)
    }
}

#[cfg(test)]
mod tests {
    //! The pipeline over in-crate fakes. Kotlin's WritePipeline tests run on IndexHarness (the local content store,
    //! Flexmark and the SQLDelight repositories), which waits for the testkit; these drive the same code paths through an
    //! in-memory tree with a real compare-and-swap and exclusive create, an in-memory journal, and a real `IndexBuilder`
    //! over them.

    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;

    use indexmap::IndexSet;

    use super::*;
    use crate::content::{
        ContentEntry, ContentFile, ContentFolder, ContentStat, ScanResult, StoreRead,
        WatchCallbacks, WatchHandle,
    };
    use crate::history::{Commit, CommitOutcome, FileDiff, HistoryChange, HistoryProvider};
    use crate::model::IdentityIssue;
    use crate::page::{Frontmatter, FrontmatterValue, IndexedPage, PageIndexView, Scalar};
    use crate::principal::{create_grant_for_tests, grant_for_tests};
    use crate::render::{MarkdownRenderer, RenderedPage};
    use crate::repository::{
        BindOutcome, ClaimantState, IdBinding, NoRetirements, NoTopology, PageCheckpointRepository,
        RetirementRepository, UrlAlias, UrlAliasRepository,
    };
    use crate::root::{
        BindingLatch, HistoryMode, ObservationEpoch, RetiredBinding, Root, RootBackend,
        RootConvergence, RootLimbo,
    };
    use crate::service::absence_classifier::tests::MemIdMap;
    use crate::service::{
        FrontmatterPatcher, IndexBuilderPorts, IndexBuilderSource, PageIdentityService,
        UuidV7IdProvider,
    };

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197b555-1111-7222-8333-444455556666";
    const G: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c";

    fn docs() -> RootName {
        RootName::PRIMARY
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn pid(raw: &str) -> PageId {
        PageId::require(raw).unwrap()
    }

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn rooted(root: RootName, raw: &str) -> RootedPath {
        RootedPath {
            root,
            path: path(raw),
        }
    }

    fn hash(bytes: &[u8]) -> String {
        CitationFactory.content_hash(bytes)
    }

    /// A page: the `front` frontmatter lines, then one H1.
    fn doc(front: &str, heading: &str) -> Vec<u8> {
        format!("---\n{front}\n---\n# {heading}\n").into_bytes()
    }

    fn row(id: &str, raw: &str, expected_hash: &str) -> DirtyPage {
        DirtyPage {
            page_id: pid(id),
            path: rooted(docs(), raw),
            expected_hash: expected_hash.to_owned(),
            stage: Stage::Writing,
        }
    }

    fn edit(raw: &str, id: &str, base_hash: String, bytes: Vec<u8>) -> WriteIntent {
        WriteIntent {
            page_id: pid(id),
            root: docs(),
            path: path(raw),
            base_hash,
            bytes,
            author: None,
            committer: None,
        }
    }

    fn new_page(raw: &str, id: &str, bytes: Vec<u8>) -> CreateIntent {
        CreateIntent {
            page_id: pid(id),
            root: docs(),
            path: path(raw),
            bytes,
            author: None,
            committer: None,
        }
    }

    fn unavailable() -> RootStoreError {
        RootStoreError::Unavailable(RootUnavailable {
            root: docs(),
            reason: UnavailableCause::Vanished,
        })
    }

    fn internal_text(result: Result<impl std::fmt::Debug, ServiceError>) -> String {
        match result {
            Err(ServiceError::Internal(cause)) => cause.to_string(),
            other => panic!("expected Internal, got {other:?}"),
        }
    }

    /// One root's tree in memory, with a real compare-and-swap and exclusive create over its files, a scripted answer
    /// for the next of either, and switches for a downed root and a failing probe.
    #[derive(Default)]
    struct Disk {
        files: Mutex<IndexMap<TreePath, Vec<u8>>>,
        folders: Mutex<Vec<ContentFolder>>,
        /// Classified reads answer `RootDown` and the probe answers unavailable.
        down: AtomicBool,
        /// The probe itself fails, as a rebind whose epoch revoke fails does.
        probe_fails: AtomicBool,
        reads: AtomicUsize,
        cas: Mutex<Option<Result<CasResult, RootStoreError>>>,
        create: Mutex<Option<Result<CreateResult, RootStoreError>>>,
        /// Runs as `create_exclusive` is entered, before its answer: observes what the caller did first.
        on_create: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    }

    impl Disk {
        fn put(&self, raw: &str, bytes: Vec<u8>) {
            self.files.lock().unwrap().insert(path(raw), bytes);
        }

        fn bytes(&self, raw: &str) -> Option<Vec<u8>> {
            self.files.lock().unwrap().get(&path(raw)).cloned()
        }

        fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
        }

        fn unscripted(operation: &str) -> RootStoreError {
            RootStoreError::Other(format!("Disk does not script {operation}").into())
        }
    }

    impl ContentStore for Disk {
        fn available(&self) -> Result<bool, RootStoreError> {
            if self.probe_fails.load(Ordering::SeqCst) {
                return Err(RootStoreError::Other("epoch revoke failed".into()));
            }
            Ok(!self.down.load(Ordering::SeqCst))
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            Ok(ScanResult {
                files: self
                    .files
                    .lock()
                    .unwrap()
                    .keys()
                    .map(|path| ContentFile {
                        path: path.clone(),
                        raw_name: path.name().to_owned(),
                    })
                    .collect(),
                folders: self.folders.lock().unwrap().clone(),
                issues: Vec::new(),
                complete: true,
            })
        }

        fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            Ok(self.files.lock().unwrap().get(path).cloned())
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if self.down.load(Ordering::SeqCst) {
                return Ok(StoreRead::RootDown);
            }
            Ok(match self.files.lock().unwrap().get(path) {
                Some(bytes) => StoreRead::Bytes(bytes.clone()),
                None => StoreRead::NoBytes,
            })
        }

        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            panic!("Disk does not script list")
        }

        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            panic!("Disk does not script stat")
        }

        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            Err(Self::unscripted("write"))
        }

        fn compare_and_swap_write(
            &self,
            path: &TreePath,
            base_hash: &str,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            if let Some(answer) = self.cas.lock().unwrap().take() {
                return answer;
            }
            let mut files = self.files.lock().unwrap();
            let Some(current) = files.get(path) else {
                return Ok(CasResult::Deleted);
            };
            let current_hash = hasher(current);
            if current_hash != base_hash {
                return Ok(CasResult::Mismatch {
                    current_bytes: Some(current.clone()),
                    current_hash: Some(current_hash),
                });
            }
            files.insert(path.clone(), bytes.to_vec());
            Ok(CasResult::Written {
                new_hash: hasher(bytes),
            })
        }

        fn create_exclusive(
            &self,
            path: &TreePath,
            bytes: &[u8],
            hasher: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            if let Some(observe) = self.on_create.lock().unwrap().as_ref() {
                observe();
            }
            if let Some(answer) = self.create.lock().unwrap().take() {
                return answer;
            }
            let mut files = self.files.lock().unwrap();
            if files.contains_key(path) {
                return Ok(CreateResult::Exists { path: path.clone() });
            }
            files.insert(path.clone(), bytes.to_vec());
            Ok(CreateResult::Created {
                new_hash: hasher(bytes),
            })
        }

        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            Err(Self::unscripted("write_asset_exclusive"))
        }

        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            Err(Self::unscripted("watch"))
        }
    }

    /// The dirty-page journal in memory, keyed like the table's `PRIMARY KEY (root, id)`.
    #[derive(Default)]
    struct Journal {
        rows: Mutex<IndexMap<RootedPageId, DirtyPage>>,
        /// `all` fails, as a locked database does.
        broken: AtomicBool,
    }

    impl Journal {
        fn rows(&self) -> Vec<DirtyPage> {
            self.rows.lock().unwrap().values().cloned().collect()
        }

        fn seed(&self, page: &DirtyPage) {
            self.mark(page.page_id, &page.path, &page.expected_hash, page.stage)
                .unwrap();
        }
    }

    impl DirtyPageRepository for Journal {
        fn mark(
            &self,
            page_id: PageId,
            path: &RootedPath,
            expected_hash: &str,
            stage: Stage,
        ) -> Result<(), StoreError> {
            let key = RootedPageId {
                root: path.root.clone(),
                id: page_id,
            };
            let page = DirtyPage {
                page_id,
                path: path.clone(),
                expected_hash: expected_hash.to_owned(),
                stage,
            };
            self.rows.lock().unwrap().insert(key, page);
            Ok(())
        }

        fn all(&self) -> Result<Vec<DirtyPage>, StoreError> {
            if self.broken.load(Ordering::SeqCst) {
                return Err(StoreError::new("database is locked"));
            }
            Ok(self.rows())
        }

        fn is_dirty(&self, path: &RootedPath) -> Result<bool, StoreError> {
            Ok(self
                .rows
                .lock()
                .unwrap()
                .values()
                .any(|row| row.path == *path))
        }

        fn get(&self, page_id: &RootedPageId) -> Result<Option<DirtyPage>, StoreError> {
            Ok(self.rows.lock().unwrap().get(page_id).cloned())
        }

        fn clear(&self, page_id: &RootedPageId) -> Result<(), StoreError> {
            self.rows.lock().unwrap().shift_remove(page_id);
            Ok(())
        }
    }

    /// [`MemIdMap`] plus what a rebuild needs of an id map: every binding, no tombstones, recorded issues dropped, and a
    /// switch that fails every bind.
    #[derive(Default)]
    struct Ids {
        inner: MemIdMap,
        rows: Mutex<Vec<IdBinding>>,
        bind_fails: AtomicBool,
    }

    impl Ids {
        fn seed(&self, path: RootedPath, id: &str) {
            self.bind(&path, pid(id), true, &Supersession::none())
                .unwrap();
        }
    }

    impl IdMapRepository for Ids {
        fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
            self.inner.find(path)
        }
        fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
            self.inner.roots_holding_id(id)
        }
        fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
            self.inner.retired_roots_holding_id(id)
        }
        fn retired_at(
            &self,
            _: &RootName,
            _: PageId,
        ) -> Result<Option<RetiredBinding>, StoreError> {
            Ok(None)
        }
        fn binding_in_root(
            &self,
            root: &RootName,
            id: PageId,
        ) -> Result<Option<IdBinding>, StoreError> {
            self.inner.binding_in_root(root, id)
        }
        fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
            self.inner.retired_unbound_ids()
        }
        fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError> {
            self.inner.is_retired_unbound(rooted)
        }
        fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
            self.inner.retired_bindings()
        }
        fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
            self.inner.claimant_state(id)
        }
        fn bind(
            &self,
            path: &RootedPath,
            id: PageId,
            materialized: bool,
            supersession: &Supersession,
        ) -> Result<BindOutcome, StoreError> {
            if self.bind_fails.load(Ordering::SeqCst) {
                return Err(StoreError::new("database is locked"));
            }
            let outcome = self.inner.bind(path, id, materialized, supersession)?;
            let mut rows = self.rows.lock().unwrap();
            rows.retain(|row| row.path != *path);
            rows.push(IdBinding {
                path: path.clone(),
                id,
                materialized,
            });
            Ok(outcome)
        }
        fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
            self.inner.mark_materialized(path)
        }
        fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
            Ok(self.rows.lock().unwrap().clone())
        }
        fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
            self.inner.roots()
        }
        fn record(&self, _: &IdentityIssue) -> Result<(), StoreError> {
            Ok(())
        }
        fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
            Ok(Vec::new())
        }
    }

    type Script = Box<dyn Fn(&TreePath) -> Result<Option<String>, HistoryError> + Send + Sync>;

    /// One hook call: the root, the path, the author and the committer.
    type Call = (
        RootName,
        TreePath,
        Option<CommitIdentity>,
        Option<CommitIdentity>,
    );

    /// The commit hook: answers by path through `script`, recording each call and the bytes it was handed first.
    struct Hook {
        script: Script,
        calls: Mutex<Vec<Call>>,
        bytes: Mutex<Vec<Vec<u8>>>,
    }

    impl Hook {
        fn new(
            script: impl Fn(&TreePath) -> Result<Option<String>, HistoryError> + Send + Sync + 'static,
        ) -> Arc<Hook> {
            Arc::new(Hook {
                script: Box::new(script),
                calls: Mutex::new(Vec::new()),
                bytes: Mutex::new(Vec::new()),
            })
        }

        /// The bytes of each call, in order.
        fn bytes(&self) -> Vec<Vec<u8>> {
            self.bytes.lock().unwrap().clone()
        }

        /// Kotlin's default hook: records nothing and returns no SHA.
        fn quiet() -> Arc<Hook> {
            Hook::new(|_| Ok(None))
        }

        fn failing(message: &'static str) -> Arc<Hook> {
            Hook::new(move |_| Err(HistoryError::Other(message.into())))
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl WriteHistoryHook for Hook {
        fn commit(
            &self,
            root: &RootName,
            path: &TreePath,
            bytes: &[u8],
            author: Option<&CommitIdentity>,
            committer: Option<&CommitIdentity>,
        ) -> Result<Option<String>, HistoryError> {
            self.calls.lock().unwrap().push((
                root.clone(),
                path.clone(),
                author.cloned(),
                committer.cloned(),
            ));
            self.bytes.lock().unwrap().push(bytes.to_vec());
            (self.script)(path)
        }
    }

    /// History off, for the builder's source: no commits, no log.
    struct NoHistory;

    impl HistoryProvider for NoHistory {
        fn enabled(&self) -> bool {
            false
        }
        fn commit(
            &self,
            _: &TreePath,
            _: &[u8],
            _: Option<&CommitIdentity>,
            _: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            unreachable!("the builder never commits")
        }
        fn commit_changes(
            &self,
            _: &[HistoryChange],
            _: &str,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            unreachable!("the builder never commits")
        }
        fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            Ok(IndexMap::new())
        }
        fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            Ok(Vec::new())
        }
        fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
            unreachable!("the builder never diffs")
        }
        fn prepare(&self) -> Result<(), HistoryError> {
            Ok(())
        }
        fn gate_check(&self) -> Result<(), HistoryError> {
            Ok(())
        }
        fn current_head(&self) -> Option<String> {
            None
        }
        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            false
        }
        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            None
        }
    }

    #[derive(Default)]
    struct Aliases(Mutex<Vec<UrlAlias>>);

    impl UrlAliasRepository for Aliases {
        fn register(&self, path: &RootedPath, target: &RootedPageId) -> Result<(), StoreError> {
            let mut aliases = self.0.lock().unwrap();
            aliases.retain(|alias| alias.path != *path);
            aliases.push(UrlAlias {
                path: path.clone(),
                target: target.clone(),
            });
            Ok(())
        }
        fn find(&self, path: &RootedPath) -> Result<Option<RootedPageId>, StoreError> {
            let aliases = self.0.lock().unwrap();
            Ok(aliases
                .iter()
                .find(|alias| alias.path == *path)
                .map(|alias| alias.target.clone()))
        }
        fn aliases(&self) -> Result<Vec<UrlAlias>, StoreError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn drop_shadowed(
            &self,
            canonical_path: &RootedPath,
        ) -> Result<Option<UrlAlias>, StoreError> {
            let mut aliases = self.0.lock().unwrap();
            let dropped = aliases
                .iter()
                .position(|alias| alias.path == *canonical_path);
            Ok(dropped.map(|at| aliases.remove(at)))
        }
    }

    struct NoCheckpoints;

    impl PageCheckpointRepository for NoCheckpoints {
        fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
            IndexMap::new()
        }
        fn replace(&self, _: &IndexMap<RootedPageId, Option<TreePath>>) -> Result<(), StoreError> {
            Ok(())
        }
    }

    /// Reads each `key: value` line of a leading `---` block as a scalar: enough for `id`, `slug`, `title` and a
    /// one-item `redirect_from`.
    struct LineFrontmatter;

    impl FrontmatterParser for LineFrontmatter {
        fn parse(&self, source: &[u8]) -> Frontmatter {
            let text = kt::decode_to_string(source);
            let mut values = IndexMap::new();
            if let Some((block, _)) = text
                .strip_prefix("---\n")
                .and_then(|rest| rest.split_once("\n---"))
            {
                for line in block.split('\n') {
                    if let Some((key, value)) = line.split_once(": ") {
                        let scalar = FrontmatterValue::Scalar(Scalar {
                            value: value.to_owned(),
                        });
                        values.insert(key.to_owned(), scalar);
                    }
                }
            }
            Frontmatter { values }
        }
    }

    struct PlainRenderer;

    impl MarkdownRenderer for PlainRenderer {
        fn render(&self, source_path: &TreePath, _: &[u8]) -> RenderedPage {
            RenderedPage {
                html: format!("<p>{}</p>", source_path.value()),
                headings: Vec::new(),
                links: Vec::new(),
                sections: Vec::new(),
                blocks: Vec::new(),
            }
        }

        fn render_fragment(&self, _: &TreePath, markdown: &str) -> String {
            markdown.to_owned()
        }
    }

    /// The renderer factory, as a named fn: a closure does not infer the factory's higher-ranked signature.
    fn plain_renderer<'v>(_view: &'v dyn PageIndexView) -> Box<dyn MarkdownRenderer + 'v> {
        Box::new(PlainRenderer)
    }

    /// One local root, `docs`, its tree, and the builder and repositories a pipeline over it shares, as IndexHarness's
    /// world does. The builder's other collaborators take Kotlin's defaults (no retirements, no topology).
    struct World {
        disk: Arc<Disk>,
        journal: Arc<Journal>,
        ids: Arc<Ids>,
        availability: Arc<RootAvailability>,
        aliases: Arc<UrlAliasRegistry>,
        builder: Arc<IndexBuilder>,
        policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    }

    impl World {
        fn new() -> World {
            World::with_policy(ContentPathPolicy::all())
        }

        fn with_policy(policy: Arc<ContentPathPolicy>) -> World {
            let disk = Arc::new(Disk::default());
            let ids = Arc::new(Ids::default());
            let availability = Arc::new(RootAvailability::new(Arc::new(kt::SystemClock)));
            let aliases = Arc::new(UrlAliasRegistry::new(Arc::new(Aliases::default())).unwrap());
            let policies = IndexMap::from([(docs(), policy)]);
            let backend = RootBackend::Local {
                path: PathBuf::from("/roots/docs"),
            };
            let root = Root::new(docs(), backend, true, HistoryMode::Off);
            let source = IndexBuilderSource::new(root, disk.clone(), Arc::new(NoHistory));
            let retirements: Arc<dyn RetirementRepository> = Arc::new(NoRetirements);
            let ports = IndexBuilderPorts {
                frontmatter_parser: Arc::new(LineFrontmatter),
                renderer_factory: Arc::new(plain_renderer),
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: ids.clone(),
                alias_registry: aliases.clone(),
                checkpoint: Arc::new(NoCheckpoints),
                citations: CitationFactory,
                registered_roots: HashSet::from([docs()]),
                listeners: Vec::new(),
                page_listeners: Vec::new(),
                search_indexer: None,
                availability: availability.clone(),
                retirements: retirements.clone(),
                limbo: Arc::new(RootLimbo::default()),
                epochs: Arc::new(ObservationEpoch::new(
                    retirements,
                    Arc::new(RootConvergence::new()),
                )),
                bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
                policies: policies.clone(),
            };
            let rank = |name: &RootName| if *name == docs() { 0 } else { -1 };
            let builder = Arc::new(IndexBuilder::new(vec![source], &rank, ports).unwrap());
            World {
                disk,
                journal: Arc::default(),
                ids,
                availability,
                aliases,
                builder,
                policies,
            }
        }

        /// A pipeline over this world with `hook`; the store lookup knows only `docs`.
        fn pipeline(&self, hook: Arc<Hook>) -> WritePipeline {
            let disk = self.disk.clone();
            WritePipeline::new(WritePipelinePorts {
                stores: Box::new(move |root: &RootName| {
                    (*root == RootName::PRIMARY).then(|| disk.clone() as Arc<dyn ContentStore>)
                }),
                index_builder: self.builder.clone(),
                citations: CitationFactory,
                frontmatter_parser: Arc::new(LineFrontmatter),
                dirty_pages: self.journal.clone(),
                id_map: self.ids.clone(),
                alias_registry: self.aliases.clone(),
                availability: self.availability.clone(),
                history_hook: hook,
                policies: self.policies.clone(),
                monitor: Arc::new(ContentWriteMonitor::default()),
            })
        }

        fn rebuild(&self) {
            self.builder.rebuild().unwrap();
        }

        fn current(&self, raw: &str) -> Option<Arc<IndexedPage>> {
            self.builder
                .current()
                .by_path()
                .get(&rooted(docs(), raw))
                .cloned()
        }
    }

    /// `guides/edit-me.md`, bound to X and indexed.
    fn seeded() -> World {
        let world = World::new();
        world.disk.put("guides/edit-me.md", edit_me("Edit Me"));
        world.rebuild();
        world
    }

    fn edit_me(heading: &str) -> Vec<u8> {
        doc(&format!("id: {X}\ntitle: Edit Me"), heading)
    }

    /// The indexed page's content hash: the base a client last saw.
    fn base(world: &World) -> String {
        world
            .current("guides/edit-me.md")
            .expect("seeded page")
            .content_hash
            .clone()
    }

    // ---- the save (WritePipeline.kt:82-146) and its post-write containment (:497-516) ----

    // Not in the Kotlin suite (WritePipelineTest's save tests need IndexHarness).
    #[test]
    fn a_save_writes_its_bytes_reindexes_the_page_and_clears_its_write_ahead_mark() {
        let world = seeded();
        assert_eq!(world.current("guides/edit-me.md").unwrap().id, pid(X));
        let hook = Hook::new(|_| Ok(Some("c0ffee".to_owned())));
        let saved = edit_me("Saved");
        let author = CommitIdentity {
            name: "Ada".to_owned(),
            email: "ada@example.com".to_owned(),
        };
        let intent = WriteIntent {
            author: Some(author.clone()),
            ..edit("guides/edit-me.md", X, base(&world), saved.clone())
        };

        let outcome = world
            .pipeline(hook.clone())
            .write(&grant_for_tests(), &intent);

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::Written {
                new_hash: hash(&saved),
                commit: Some("c0ffee".to_owned()),
            }
        );
        assert_eq!(world.disk.bytes("guides/edit-me.md"), Some(saved.clone()));
        assert_eq!(
            world.current("guides/edit-me.md").unwrap().content_hash,
            hash(&saved)
        );
        assert!(world.journal.rows().is_empty());
        assert_eq!(
            hook.calls(),
            [(docs(), path("guides/edit-me.md"), Some(author), None)]
        );
        // The hook commits the intent's own buffer, never a re-read.
        assert_eq!(hook.bytes(), [saved]);
    }

    // Not in the Kotlin suite. The D3 save site: an `Err` after the CAS is WrittenButUnindexed carrying the failure's own
    // text (rule 8), with the bytes on disk and the write-ahead mark kept.
    #[test]
    fn a_failed_post_write_step_is_written_but_unindexed_with_its_message_and_keeps_the_mark() {
        let world = seeded();
        let saved = edit_me("Saved but unindexed");

        let outcome = world.pipeline(Hook::failing("commit blew up")).write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, base(&world), saved.clone()),
        );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&saved),
                cause: "commit blew up".to_owned(),
            }
        );
        assert_eq!(world.disk.bytes("guides/edit-me.md"), Some(saved.clone()));
        assert_eq!(
            world.journal.rows(),
            [row(X, "guides/edit-me.md", &hash(&saved))]
        );
        assert!(world.availability.current().unavailable().is_empty());
    }

    // Not in the Kotlin suite. The builder's own refusal crosses `ServiceError::Internal` untouched: the stored cause is
    // IndexBuilder.kt:610's message.
    #[test]
    fn a_reindex_refusal_reaches_the_outcome_as_its_own_message() {
        let world = World::new();
        let original = doc(&format!("id: {X}"), "Never indexed");
        world.disk.put("doc.md", original.clone());
        let saved = doc(&format!("id: {X}"), "Saved");

        let outcome = world.pipeline(Hook::quiet()).write(
            &grant_for_tests(),
            &edit("doc.md", X, hash(&original), saved.clone()),
        );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&saved),
                cause: "reindex(RootedPath(root=docs, path=doc.md)): page not in the published snapshot \u{2014} \
                        a save-path invariant violation"
                    .to_owned(),
            }
        );
        assert_eq!(world.journal.rows(), [row(X, "doc.md", &hash(&saved))]);
    }

    // Not in the Kotlin suite. The save body runs under `catch_unwind`: a panic gets the same recovery as an `Err`, its
    // text is the cause, and the monitor serves the next save.
    #[test]
    fn a_panicking_post_write_step_is_contained_keeps_the_mark_and_frees_the_monitor() {
        let world = seeded();
        let attempts = AtomicUsize::new(0);
        let pipeline = world.pipeline(Hook::new(move |_| {
            if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("commit panicked");
            }
            Ok(None)
        }));
        let saved = edit_me("Panicked");

        let first = pipeline.write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, base(&world), saved.clone()),
        );
        assert_eq!(
            first.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&saved),
                cause: "commit panicked".to_owned(),
            }
        );
        assert_eq!(
            world.journal.rows(),
            [row(X, "guides/edit-me.md", &hash(&saved))]
        );

        let again = edit_me("Saved again");
        let second = pipeline.write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, hash(&saved), again.clone()),
        );
        assert_eq!(
            second.unwrap(),
            WriteOutcome::Written {
                new_hash: hash(&again),
                commit: None,
            }
        );
        assert!(world.journal.rows().is_empty());
    }

    // Not in the Kotlin suite. A panic whose payload is not text has neither a message nor a class name: Kotlin's last
    // fallback, "unknown".
    #[test]
    fn a_panic_without_text_is_stored_as_unknown() {
        let world = seeded();
        let saved = edit_me("Opaque panic");

        let outcome = world
            .pipeline(Hook::new(|_| std::panic::panic_any(7_u8)))
            .write(
                &grant_for_tests(),
                &edit("guides/edit-me.md", X, base(&world), saved.clone()),
            );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&saved),
                cause: "unknown".to_owned(),
            }
        );
    }

    // Not in the Kotlin suite. WritePipeline.kt:513: the containment probes the root and MARKS it before it answers.
    #[test]
    fn a_post_write_failure_on_a_vanished_root_marks_it_before_answering() {
        let world = seeded();
        let disk = world.disk.clone();
        let hook = Hook::new(move |_| {
            disk.down.store(true, Ordering::SeqCst);
            Err(HistoryError::Io(std::io::Error::other("not a work tree")))
        });
        let saved = edit_me("Vanished");

        let outcome = world.pipeline(hook).write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, base(&world), saved.clone()),
        );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&saved),
                cause: "not a work tree".to_owned(),
            }
        );
        assert_eq!(
            world.availability.current().unavailable()[&docs()].cause,
            UnavailableCause::Vanished
        );
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:45 throws out of the catch at WritePipeline.kt:513, replacing the
    // outcome; the mark stays.
    #[test]
    fn a_failing_root_probe_replaces_the_outcome_with_its_failure() {
        let world = seeded();
        let disk = world.disk.clone();
        let hook = Hook::new(move |_| {
            disk.probe_fails.store(true, Ordering::SeqCst);
            Err(HistoryError::Other("commit blew up".into()))
        });
        let saved = edit_me("Probe fails");

        let outcome = world.pipeline(hook).write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, base(&world), saved.clone()),
        );

        assert_eq!(internal_text(outcome), "epoch revoke failed");
        assert_eq!(
            world.journal.rows(),
            [row(X, "guides/edit-me.md", &hash(&saved))]
        );
    }

    // Not in the Kotlin suite. WritePipeline.kt:509-516 has no rethrow arm, so the wildcard absorbs a RootUnavailable too
    // (D3 rule 3): a root marked gone during the save fails the reindex (IndexBuilder.kt:614), and the save still answers
    // WrittenButUnindexed, not the 503.
    #[test]
    fn a_save_absorbs_a_root_unavailable_from_the_reindex() {
        let world = seeded();
        let availability = world.availability.clone();
        let hook = Hook::new(move |_| {
            availability.mark_unavailable(&docs(), UnavailableCause::Vanished);
            Ok(None)
        });
        let saved = edit_me("Root died mid-save");

        let outcome = world.pipeline(hook).write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, base(&world), saved.clone()),
        );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&saved),
                cause: "root 'docs' is not serving (VANISHED)".to_owned(),
            }
        );
        assert_eq!(
            world.journal.rows(),
            [row(X, "guides/edit-me.md", &hash(&saved))]
        );
    }

    // Not in the Kotlin suite. WritePipeline.kt:106-115: a root loss from the CAS wrote nothing, so the prior recovery
    // row is restored (or the mark cleared) before the 503.
    #[test]
    fn a_root_loss_from_the_compare_and_swap_restores_the_prior_row_and_fails() {
        let world = seeded();
        let prior = DirtyPage {
            stage: Stage::Committing,
            ..row(X, "guides/edit-me.md", "sha256:prior")
        };
        world.journal.seed(&prior);
        *world.disk.cas.lock().unwrap() = Some(Err(unavailable()));
        let pipeline = world.pipeline(Hook::quiet());
        let intent = edit("guides/edit-me.md", X, base(&world), edit_me("Lost"));

        match pipeline.write(&grant_for_tests(), &intent) {
            Err(ServiceError::RootUnavailable(unavailable)) => {
                assert_eq!(unavailable.root, docs());
                assert_eq!(unavailable.reason, UnavailableCause::Vanished);
            }
            other => panic!("expected RootUnavailable, got {other:?}"),
        }
        assert_eq!(world.journal.rows(), [prior]);

        world.journal.rows.lock().unwrap().clear();
        *world.disk.cas.lock().unwrap() = Some(Err(unavailable()));
        assert!(pipeline.write(&grant_for_tests(), &intent).is_err());
        assert!(world.journal.rows().is_empty());
    }

    // Not in the Kotlin suite. Kotlin catches only RootUnavailable around the CAS (WritePipeline.kt:108): an IO failure
    // passes uncaught and leaves this attempt's write-ahead mark in place of the prior row.
    #[test]
    fn an_io_failure_from_the_compare_and_swap_passes_uncaught_and_keeps_the_write_ahead_mark() {
        let world = seeded();
        world
            .journal
            .seed(&row(X, "guides/edit-me.md", "sha256:prior"));
        *world.disk.cas.lock().unwrap() =
            Some(Err(RootStoreError::Io(std::io::Error::other("EIO"))));
        let attempted = edit_me("EIO");

        let outcome = world.pipeline(Hook::quiet()).write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, base(&world), attempted.clone()),
        );

        assert_eq!(internal_text(outcome), "EIO");
        assert_eq!(
            world.journal.rows(),
            [row(X, "guides/edit-me.md", &hash(&attempted))]
        );
    }

    // Not in the Kotlin suite (WritePipelineReconcileTest's restore case needs IndexHarness). A stale base writes
    // nothing: the prior recovery row survives intact, and the conflict carries the bytes the CAS read and their path.
    #[test]
    fn a_stale_base_restores_the_prior_row_and_reports_the_current_bytes() {
        let world = seeded();
        let prior = row(X, "guides/edit-me.md", "sha256:bytes-b");
        world.journal.seed(&prior);
        let on_disk = edit_me("Edit Me");

        let outcome = world.pipeline(Hook::quiet()).write(
            &grant_for_tests(),
            &edit(
                "guides/edit-me.md",
                X,
                "sha256:stale-base".to_owned(),
                edit_me("Never written"),
            ),
        );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::Conflict(Conflict {
                reason: "content_changed".to_owned(),
                current_content: Some(kt::decode_to_string(&on_disk)),
                current_hash: Some(hash(&on_disk)),
                current_path: Some(path("guides/edit-me.md")),
            })
        );
        assert_eq!(world.journal.rows(), [prior]);
        assert_eq!(world.disk.bytes("guides/edit-me.md"), Some(on_disk));
    }

    // Not in the Kotlin suite. WritePipeline.kt:119-131: a file the CAS cannot find is `page_deleted` only when the
    // durable index does not bind it; a bound one is an unverified absence.
    #[test]
    fn a_missing_page_is_unverified_while_the_index_binds_it_and_page_deleted_otherwise() {
        let world = World::new();
        world.ids.seed(rooted(docs(), "bound.md"), X);
        let pipeline = world.pipeline(Hook::quiet());
        let bytes = doc(&format!("id: {X}"), "Bound");

        match pipeline.write(
            &grant_for_tests(),
            &edit("bound.md", X, "sha256:base".to_owned(), bytes),
        ) {
            Err(ServiceError::AbsenceUnverified(absence)) => {
                assert_eq!(absence.root, docs());
                assert_eq!(absence.subject, "bound.md");
            }
            other => panic!("expected AbsenceUnverified, got {other:?}"),
        }
        assert!(world.journal.rows().is_empty());

        let outcome = pipeline.write(
            &grant_for_tests(),
            &edit(
                "gone.md",
                Y,
                "sha256:base".to_owned(),
                doc(&format!("id: {Y}"), "Gone"),
            ),
        );
        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::Conflict(Conflict {
                reason: "page_deleted".to_owned(),
                current_content: None,
                current_hash: None,
                current_path: None,
            })
        );
        assert!(world.journal.rows().is_empty());
        assert_eq!(world.disk.bytes("gone.md"), None);
    }

    // Not in the Kotlin suite (WritePipelineTest's Unreadable tests need IndexHarness). A mutated target keeps the mark;
    // a clean Unreadable restores the row the mark replaced.
    #[test]
    fn a_mutated_unreadable_keeps_the_write_ahead_mark_and_a_clean_one_restores() {
        let world = seeded();
        let pipeline = world.pipeline(Hook::quiet());
        let partial = edit_me("Partial copy");
        *world.disk.cas.lock().unwrap() = Some(Ok(CasResult::Unreadable {
            cause: "copy failed midway".to_owned(),
            target_mutated: true,
        }));

        let mutated = pipeline.write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, base(&world), partial.clone()),
        );
        assert_eq!(
            mutated.unwrap(),
            WriteOutcome::Unreadable {
                cause: "copy failed midway".to_owned(),
            }
        );
        let kept = row(X, "guides/edit-me.md", &hash(&partial));
        assert_eq!(world.journal.rows(), std::slice::from_ref(&kept));

        *world.disk.cas.lock().unwrap() = Some(Ok(CasResult::unreadable("EACCES")));
        let clean = pipeline.write(
            &grant_for_tests(),
            &edit("guides/edit-me.md", X, base(&world), edit_me("Locked")),
        );
        assert_eq!(
            clean.unwrap(),
            WriteOutcome::Unreadable {
                cause: "EACCES".to_owned(),
            }
        );
        assert_eq!(world.journal.rows(), [kept]);
    }

    // Not in the Kotlin suite (WritePipelineTest's rename tests need IndexHarness). WritePipeline.kt:537-546: id, slug
    // and redirect_from compare against the published page, and a change is refused before the journal or disk.
    #[test]
    fn a_rename_is_refused_before_anything_is_journaled_or_written() {
        let world = World::new();
        let front = |id: &str, slug: &str, redirect: &str| {
            doc(
                &format!("id: {id}\nslug: {slug}\nredirect_from: {redirect}"),
                "Page",
            )
        };
        let original = front(X, "page", "/old");
        world.disk.put("page.md", original.clone());
        world.rebuild();
        let pipeline = world.pipeline(Hook::quiet());
        let save = |bytes: Vec<u8>| {
            pipeline
                .write(
                    &grant_for_tests(),
                    &edit("page.md", X, hash(&original), bytes),
                )
                .unwrap()
        };
        let refused = |field: &str| WriteOutcome::UnsupportedEdit {
            field: field.to_owned(),
        };

        assert_eq!(save(front(Y, "page", "/old")), refused("id"));
        assert_eq!(save(front(X, "renamed", "/old")), refused("slug"));
        assert_eq!(
            save(front(X, "page", "/elsewhere")),
            refused("redirect_from")
        );
        assert_eq!(
            save(doc("slug: page\nredirect_from: /old", "No id")),
            refused("id")
        );
        assert!(world.journal.rows().is_empty());
        assert_eq!(world.disk.bytes("page.md"), Some(original));
    }

    // Not in the Kotlin suite. WritePipeline.kt:105: an unregistered root's lookup fails after the write-ahead mark,
    // outside any catch; the mark stays, as Kotlin's does.
    #[test]
    fn a_write_to_a_root_without_a_store_fails_and_leaves_its_mark() {
        let world = World::new();
        let bytes = doc(&format!("id: {X}"), "Elsewhere");
        let intent = WriteIntent {
            root: extra(),
            ..edit("doc.md", X, "sha256:base".to_owned(), bytes.clone())
        };

        let outcome = world
            .pipeline(Hook::quiet())
            .write(&grant_for_tests(), &intent);

        assert_eq!(
            internal_text(outcome),
            "no store for root 'extra': a per-root lookup ran on an unregistered root - resolve \
             PageRootResolver.statusOf first"
        );
        assert_eq!(
            world.journal.rows(),
            [DirtyPage {
                path: rooted(extra(), "doc.md"),
                ..row(X, "doc.md", &hash(&bytes))
            }]
        );
    }

    // Not in the Kotlin suite (WritePipelineConcurrencyTest needs IndexHarness). Two threads save two pages through one
    // pipeline: both land, and neither waits forever on the two monitors.
    #[test]
    fn concurrent_saves_to_two_pages_both_land() {
        let world = World::new();
        world.disk.put("a.md", doc(&format!("id: {X}"), "A"));
        world.disk.put("b.md", doc(&format!("id: {Y}"), "B"));
        world.rebuild();
        let pipeline = Arc::new(world.pipeline(Hook::quiet()));
        let saves: Vec<_> = [("a.md", X), ("b.md", Y)]
            .into_iter()
            .map(|(raw, id)| {
                let pipeline = Arc::clone(&pipeline);
                let base = world.current(raw).unwrap().content_hash.clone();
                thread::spawn(move || {
                    let bytes = doc(&format!("id: {id}"), "Saved");
                    pipeline.write(&grant_for_tests(), &edit(raw, id, base, bytes))
                })
            })
            .collect();

        for save in saves {
            assert!(matches!(
                save.join().unwrap().unwrap(),
                WriteOutcome::Written { .. }
            ));
        }
        assert!(world.journal.rows().is_empty());
    }

    // ---- the create (WritePipeline.kt:181-230) and its post-create containment (:233-269) ----

    // Not in the Kotlin suite (WritePipelineTest's create tests need IndexHarness).
    #[test]
    fn a_create_binds_indexes_threads_its_attribution_and_clears_its_mark() {
        let world = World::new();
        world.rebuild();
        let bytes = doc(&format!("id: {Y}\ntitle: New"), "New");
        let author = CommitIdentity {
            name: "Proposer".to_owned(),
            email: "p@example.com".to_owned(),
        };
        let committer = CommitIdentity {
            name: "Approver".to_owned(),
            email: "a@example.com".to_owned(),
        };
        let intent = CreateIntent {
            author: Some(author.clone()),
            committer: Some(committer.clone()),
            ..new_page("guides/new.md", Y, bytes.clone())
        };
        let hook = Hook::quiet();

        let outcome = world
            .pipeline(hook.clone())
            .create(&create_grant_for_tests(), &intent);

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::Written {
                new_hash: hash(&bytes),
                commit: None,
            }
        );
        assert_eq!(world.disk.bytes("guides/new.md"), Some(bytes.clone()));
        assert_eq!(world.current("guides/new.md").unwrap().id, pid(Y));
        let binding = world
            .ids
            .find(&rooted(docs(), "guides/new.md"))
            .unwrap()
            .unwrap();
        assert!(binding.materialized);
        assert!(world.journal.rows().is_empty());
        assert_eq!(
            hook.calls(),
            [(docs(), path("guides/new.md"), Some(author), Some(committer))]
        );
        // The hook commits the intent's own buffer, never a re-read.
        assert_eq!(hook.bytes(), [bytes]);
    }

    // Not in the Kotlin suite. The D3 create site: the bind failure is WrittenButUnindexed with its own text, the bytes
    // stay on disk and the mark stays.
    #[test]
    fn a_failed_post_create_step_is_written_but_unindexed_with_its_message_and_keeps_the_mark() {
        let world = World::new();
        world.rebuild();
        world.ids.bind_fails.store(true, Ordering::SeqCst);
        let bytes = doc(&format!("id: {Y}"), "New");
        let hook = Hook::quiet();

        let outcome = world.pipeline(hook.clone()).create(
            &create_grant_for_tests(),
            &new_page("new.md", Y, bytes.clone()),
        );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&bytes),
                cause: "database is locked".to_owned(),
            }
        );
        assert_eq!(world.disk.bytes("new.md"), Some(bytes.clone()));
        assert_eq!(world.journal.rows(), [row(Y, "new.md", &hash(&bytes))]);
        assert!(world.current("new.md").is_none());
        assert!(hook.calls().is_empty());
    }

    // Not in the Kotlin suite. WritePipeline.kt:248: a root marked gone during the create fails the availability belt
    // after the rebuild returns, so the create never answers success.
    #[test]
    fn a_create_into_a_root_that_died_mid_request_never_answers_success() {
        let world = World::new();
        world.rebuild();
        let availability = world.availability.clone();
        let hook = Hook::new(move |_| {
            availability.mark_unavailable(&docs(), UnavailableCause::Vanished);
            Ok(None)
        });
        let bytes = doc(&format!("id: {Y}"), "New");

        let outcome = world.pipeline(hook).create(
            &create_grant_for_tests(),
            &new_page("new.md", Y, bytes.clone()),
        );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&bytes),
                cause: "root 'docs' is not serving (VANISHED)".to_owned(),
            }
        );
        assert_eq!(world.journal.rows(), [row(Y, "new.md", &hash(&bytes))]);
    }

    // Not in the Kotlin suite. The create body runs under `catch_unwind`, as the save's does.
    #[test]
    fn a_panicking_post_create_step_is_contained_and_keeps_the_mark() {
        let world = World::new();
        world.rebuild();
        let bytes = doc(&format!("id: {Y}"), "New");

        let outcome = world
            .pipeline(Hook::new(|_| panic!("commit panicked")))
            .create(
                &create_grant_for_tests(),
                &new_page("new.md", Y, bytes.clone()),
            );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::WrittenButUnindexed {
                new_hash: hash(&bytes),
                cause: "commit panicked".to_owned(),
            }
        );
        assert_eq!(world.journal.rows(), [row(Y, "new.md", &hash(&bytes))]);
    }

    // Not in the Kotlin suite (WritePipelineTest's create Unreadable test needs IndexHarness). WritePipeline.kt:209-224.
    #[test]
    fn a_create_that_writes_nothing_clears_its_mark_and_a_mutated_unreadable_keeps_it() {
        let world = World::new();
        world
            .disk
            .put("taken.md", doc(&format!("id: {X}"), "Taken"));
        let pipeline = world.pipeline(Hook::quiet());
        let bytes = doc(&format!("id: {Y}"), "New");
        let create = |raw: &str| {
            pipeline
                .create(&create_grant_for_tests(), &new_page(raw, Y, bytes.clone()))
                .unwrap()
        };

        assert_eq!(
            create("taken.md"),
            WriteOutcome::AlreadyExists {
                path: path("taken.md"),
            }
        );
        assert!(world.journal.rows().is_empty());

        *world.disk.create.lock().unwrap() = Some(Ok(CreateResult::Rejected {
            reason: "symlinked ancestor".to_owned(),
        }));
        assert_eq!(
            create("link/new.md"),
            WriteOutcome::InvalidLocation {
                reason: "symlinked ancestor".to_owned(),
            }
        );
        assert!(world.journal.rows().is_empty());

        *world.disk.create.lock().unwrap() = Some(Ok(CreateResult::unreadable("EACCES")));
        assert_eq!(
            create("new.md"),
            WriteOutcome::Unreadable {
                cause: "EACCES".to_owned(),
            }
        );
        assert!(world.journal.rows().is_empty());

        *world.disk.create.lock().unwrap() = Some(Ok(CreateResult::Unreadable {
            cause: "apply failed".to_owned(),
            target_mutated: true,
        }));
        assert_eq!(
            create("new.md"),
            WriteOutcome::Unreadable {
                cause: "apply failed".to_owned(),
            }
        );
        assert_eq!(world.journal.rows(), [row(Y, "new.md", &hash(&bytes))]);
    }

    // Not in the Kotlin suite. WritePipeline.kt:200-208: a root loss from the create clears the mark before the 503.
    #[test]
    fn a_root_loss_from_the_create_clears_the_mark_and_fails() {
        let world = World::new();
        *world.disk.create.lock().unwrap() = Some(Err(unavailable()));

        let outcome = world.pipeline(Hook::quiet()).create(
            &create_grant_for_tests(),
            &new_page("new.md", Y, doc(&format!("id: {Y}"), "New")),
        );

        assert!(matches!(outcome, Err(ServiceError::RootUnavailable(_))));
        assert!(world.journal.rows().is_empty());
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:45 throws out of the create's catch at WritePipeline.kt:266,
    // replacing the outcome; the mark stays.
    #[test]
    fn a_failing_root_probe_replaces_the_create_outcome_with_its_failure() {
        let world = World::new();
        world.rebuild();
        let disk = world.disk.clone();
        let hook = Hook::new(move |_| {
            disk.probe_fails.store(true, Ordering::SeqCst);
            Err(HistoryError::Other("commit blew up".into()))
        });
        let bytes = doc(&format!("id: {Y}"), "New");

        let outcome = world.pipeline(hook).create(
            &create_grant_for_tests(),
            &new_page("new.md", Y, bytes.clone()),
        );

        assert_eq!(internal_text(outcome), "epoch revoke failed");
        assert_eq!(world.journal.rows(), [row(Y, "new.md", &hash(&bytes))]);
    }

    // Not in the Kotlin suite. Kotlin catches only RootUnavailable around the create (WritePipeline.kt:202): an IO failure
    // passes uncaught and leaves the write-ahead mark.
    #[test]
    fn an_io_failure_from_the_create_passes_uncaught_and_keeps_the_write_ahead_mark() {
        let world = World::new();
        *world.disk.create.lock().unwrap() =
            Some(Err(RootStoreError::Io(std::io::Error::other("EIO"))));
        let bytes = doc(&format!("id: {Y}"), "New");

        let outcome = world.pipeline(Hook::quiet()).create(
            &create_grant_for_tests(),
            &new_page("new.md", Y, bytes.clone()),
        );

        assert_eq!(internal_text(outcome), "EIO");
        assert_eq!(world.journal.rows(), [row(Y, "new.md", &hash(&bytes))]);
    }

    // Not in the Kotlin suite. WritePipeline.kt:239 and :261: the create's commit SHA reaches `Written`.
    #[test]
    fn a_create_carries_its_commit_sha_into_written() {
        let world = World::new();
        world.rebuild();
        let bytes = doc(&format!("id: {Y}"), "New");

        let outcome = world
            .pipeline(Hook::new(|_| Ok(Some("c0ffee".to_owned()))))
            .create(
                &create_grant_for_tests(),
                &new_page("new.md", Y, bytes.clone()),
            );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::Written {
                new_hash: hash(&bytes),
                commit: Some("c0ffee".to_owned()),
            }
        );
    }

    // Not in the Kotlin suite. WritePipeline.kt:190-201: the write-ahead mark is journaled BEFORE the exclusive create,
    // so a create that fails (here with an uncaught IO failure) still leaves its recovery record.
    #[test]
    fn the_create_marks_the_journal_before_the_exclusive_create_runs() {
        let world = World::new();
        let seen: Arc<Mutex<Option<Vec<DirtyPage>>>> = Arc::default();
        let (journal, observed) = (world.journal.clone(), seen.clone());
        *world.disk.on_create.lock().unwrap() = Some(Box::new(move || {
            *observed.lock().unwrap() = Some(journal.rows());
        }));
        *world.disk.create.lock().unwrap() =
            Some(Err(RootStoreError::Io(std::io::Error::other("EIO"))));
        let bytes = doc(&format!("id: {Y}"), "New");

        let outcome = world.pipeline(Hook::quiet()).create(
            &create_grant_for_tests(),
            &new_page("new.md", Y, bytes.clone()),
        );

        assert!(outcome.is_err());
        let mark = row(Y, "new.md", &hash(&bytes));
        assert_eq!(*seen.lock().unwrap(), Some(vec![mark.clone()]));
        assert_eq!(world.journal.rows(), [mark]);
    }

    // Not in the Kotlin suite. WritePipeline.kt:228: ParentMissing from a page create is a bug, with Kotlin's text.
    #[test]
    fn parent_missing_from_a_page_create_is_a_bug() {
        let world = World::new();
        *world.disk.create.lock().unwrap() = Some(Ok(CreateResult::ParentMissing));
        let pipeline = world.pipeline(Hook::quiet());

        let payload = panic::catch_unwind(AssertUnwindSafe(|| {
            pipeline.create(
                &create_grant_for_tests(),
                &new_page("new.md", Y, doc(&format!("id: {Y}"), "New")),
            )
        }))
        .expect_err("ParentMissing must panic");

        assert_eq!(
            panic_text(payload),
            "createExclusive never returns ParentMissing; it is asset-write-only (W3b)"
        );
        // The monitor recovers from the poison, as a Kotlin monitor is released by a throw.
        assert!(
            pipeline
                .create(
                    &create_grant_for_tests(),
                    &new_page("other.md", G, doc(&format!("id: {G}"), "Other")),
                )
                .is_ok()
        );
    }

    // Not in the Kotlin suite (WriteRouteCreateTest's slug-conflict rows need the REST harness). WritePipeline.kt:326-347.
    #[test]
    fn a_create_whose_url_another_page_owns_is_a_slug_conflict_and_writes_nothing() {
        let world = World::new();
        world.disk.put("foo.md", doc(&format!("id: {X}"), "Foo"));
        world.rebuild();

        let outcome = world.pipeline(Hook::quiet()).create(
            &create_grant_for_tests(),
            &new_page("bar.md", Y, doc(&format!("id: {Y}\nslug: foo"), "Bar")),
        );

        assert_eq!(
            outcome.unwrap(),
            WriteOutcome::SlugConflict {
                url_path: "foo".to_owned(),
            }
        );
        assert_eq!(world.disk.bytes("bar.md"), None);
        assert!(world.journal.rows().is_empty());
        assert!(world.ids.find(&rooted(docs(), "bar.md")).unwrap().is_none());
    }

    // Not in the Kotlin suite. WritePipeline.kt:302-324: a new folder whose slug an indexed folder owns collides; an
    // indexed ancestor contributes its own URL and lets a create under it through.
    #[test]
    fn a_new_folder_whose_url_an_indexed_folder_owns_is_a_slug_conflict() {
        let world = World::new();
        world.disk.put("guides/a.md", doc(&format!("id: {X}"), "A"));
        world
            .disk
            .folders
            .lock()
            .unwrap()
            .push(ContentFolder::new(path("guides")));
        world.rebuild();
        let pipeline = world.pipeline(Hook::quiet());

        let colliding = pipeline.create(
            &create_grant_for_tests(),
            &new_page("Guides/b.md", Y, doc(&format!("id: {Y}"), "B")),
        );
        assert_eq!(
            colliding.unwrap(),
            WriteOutcome::SlugConflict {
                url_path: "guides".to_owned(),
            }
        );
        assert_eq!(world.disk.bytes("Guides/b.md"), None);

        let nested = pipeline.create(
            &create_grant_for_tests(),
            &new_page("guides/c.md", G, doc(&format!("id: {G}"), "C")),
        );
        assert!(matches!(nested.unwrap(), WriteOutcome::Written { .. }));
    }

    // Not in the Kotlin suite. WritePipeline.kt:336-342: an alias blocks only while its target is a page of this root.
    #[test]
    fn only_a_live_alias_blocks_a_create() {
        let world = World::new();
        world.disk.put("live.md", doc(&format!("id: {X}"), "Live"));
        world.rebuild();
        let register = |raw: &str, id: &str| {
            world
                .aliases
                .register(
                    &rooted(docs(), raw),
                    &RootedPageId {
                        root: docs(),
                        id: pid(id),
                    },
                )
                .unwrap()
        };
        register("old", X);
        register("stale", Y);
        let pipeline = world.pipeline(Hook::quiet());

        let blocked = pipeline.create(
            &create_grant_for_tests(),
            &new_page("old.md", G, doc(&format!("id: {G}"), "Old")),
        );
        assert_eq!(
            blocked.unwrap(),
            WriteOutcome::SlugConflict {
                url_path: "old".to_owned(),
            }
        );

        let through = pipeline.create(
            &create_grant_for_tests(),
            &new_page("stale.md", G, doc(&format!("id: {G}"), "Stale")),
        );
        assert!(matches!(through.unwrap(), WriteOutcome::Written { .. }));
    }

    // ---- the boot reconcile (WritePipeline.kt:382-470) and its per-page containment (:391-397) ----

    // Not in the Kotlin suite: invariant I7. WritePipeline.kt:434-448: neither absence clears a dirty_page row, bound
    // (AbsenceUnknown) or unbound (ConfirmedAbsent), and nor does a root that goes away under the read. Every row was
    // read, so the absence arms kept them, not a status arm; only the proof-apply transaction clears one.
    #[test]
    fn an_absence_never_clears_a_dirty_page_row() {
        let world = World::new();
        world.ids.seed(rooted(docs(), "bound.md"), X);
        let rows = [
            row(X, "bound.md", "sha256:bound"),
            row(Y, "unbound.md", "sha256:unbound"),
        ];
        for page in &rows {
            world.journal.seed(page);
        }
        let hook = Hook::quiet();
        let pipeline = world.pipeline(hook.clone());

        pipeline.reconcile_dirty_pages().unwrap();
        assert_eq!(world.journal.rows(), rows);
        assert_eq!(world.disk.reads(), 2);

        world.disk.down.store(true, Ordering::SeqCst);
        pipeline.reconcile_dirty_pages().unwrap();
        assert_eq!(world.journal.rows(), rows);
        assert_eq!(world.disk.reads(), 4);
        assert!(hook.calls().is_empty());
    }

    // Not in the Kotlin suite (WritePipelineReconcileTest needs IndexHarness).
    #[test]
    fn reconcile_recovers_a_matching_page_and_leaves_a_drifted_one_marked() {
        let world = World::new();
        let matching = doc(&format!("id: {X}"), "Match");
        world.disk.put("match.md", matching.clone());
        world
            .disk
            .put("drift.md", doc(&format!("id: {Y}"), "Drift"));
        world.rebuild();
        let drifted = row(Y, "drift.md", "sha256:neverwritten");
        world.journal.seed(&row(X, "match.md", &hash(&matching)));
        world.journal.seed(&drifted);
        let hook = Hook::quiet();

        world
            .pipeline(hook.clone())
            .reconcile_dirty_pages()
            .unwrap();

        assert_eq!(world.journal.rows(), [drifted]);
        assert_eq!(hook.calls(), [(docs(), path("match.md"), None, None)]);
        assert_eq!(
            world.current("match.md").unwrap().content_hash,
            hash(&matching)
        );
        // The recovery commit takes the bytes read back off disk.
        assert_eq!(hook.bytes(), [matching]);
    }

    // Not in the Kotlin suite. The D3 reconcile site: one page's `Err` or panic leaves its row and never stops the
    // pages after it.
    #[test]
    fn one_failed_page_keeps_its_row_and_never_stops_the_reconcile() {
        let world = World::new();
        let rows = [("a.md", X), ("b.md", Y), ("c.md", G)].map(|(raw, id)| {
            let bytes = doc(&format!("id: {id}"), raw);
            world.disk.put(raw, bytes.clone());
            row(id, raw, &hash(&bytes))
        });
        world.rebuild();
        for page in &rows {
            world.journal.seed(page);
        }
        let hook = Hook::new(|path| match path.value().as_str() {
            "a.md" => Err(HistoryError::Other("recovery commit failed".into())),
            "b.md" => panic!("recovery commit panicked"),
            _ => Ok(None),
        });

        world
            .pipeline(hook.clone())
            .reconcile_dirty_pages()
            .unwrap();

        assert_eq!(world.journal.rows(), rows[..2]);
        assert_eq!(hook.calls().len(), 3);
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:45 throws out of the per-page catch (WritePipeline.kt:395), so the
    // loop ends with the probe's failure and the later pages are not reached.
    #[test]
    fn a_failing_root_probe_ends_the_reconcile_with_its_failure() {
        let world = World::new();
        let first = doc(&format!("id: {X}"), "A");
        let second = doc(&format!("id: {Y}"), "B");
        world.disk.put("a.md", first.clone());
        world.disk.put("b.md", second.clone());
        world.rebuild();
        let rows = [
            row(X, "a.md", &hash(&first)),
            row(Y, "b.md", &hash(&second)),
        ];
        for page in &rows {
            world.journal.seed(page);
        }
        let disk = world.disk.clone();
        let hook = Hook::new(move |_| {
            disk.probe_fails.store(true, Ordering::SeqCst);
            Err(HistoryError::Other("recovery commit failed".into()))
        });

        let outcome = world.pipeline(hook.clone()).reconcile_dirty_pages();

        assert_eq!(internal_text(outcome), "epoch revoke failed");
        assert_eq!(world.journal.rows(), rows);
        assert_eq!(hook.calls().len(), 1);
    }

    // Not in the Kotlin suite (WritePipelineReconcileTest's foreign-root case needs IndexHarness, whose policies omit
    // the foreign root, so that row stops at the policy arm). WritePipeline.kt:
    // 410-422: a root with no store and a root already marked unavailable keep their rows without a read. `extra` gets
    // an allow-all policy, so its row passes the policy check and reaches the no-store arm.
    #[test]
    fn the_status_arms_keep_their_rows_without_reading_them() {
        let mut world = World::new();
        world.policies.insert(extra(), ContentPathPolicy::all());
        let rows = [
            DirtyPage {
                path: rooted(extra(), "doc.md"),
                ..row(X, "doc.md", "sha256:extra")
            },
            row(Y, "doc.md", "sha256:docs"),
        ];
        for page in &rows {
            world.journal.seed(page);
        }
        world
            .availability
            .mark_unavailable(&docs(), UnavailableCause::WatcherFailed);
        let hook = Hook::quiet();

        world
            .pipeline(hook.clone())
            .reconcile_dirty_pages()
            .unwrap();

        assert_eq!(world.journal.rows(), rows);
        assert_eq!(world.disk.reads(), 0);
        assert!(hook.calls().is_empty());
    }

    // Not in the Kotlin suite (WritePipelineReconcileTest's hidden-row case needs IndexHarness). WritePipeline.kt:403-409.
    #[test]
    fn a_hidden_recovery_row_is_neither_read_nor_recommitted() {
        let world = World::with_policy(Arc::new(ContentPathPolicy::create(
            |_| false,
            |_| false,
            |_| false,
        )));
        let bytes = doc(&format!("id: {X}"), "Hidden");
        world.disk.put("doc.md", bytes.clone());
        let hidden = row(X, "doc.md", &hash(&bytes));
        world.journal.seed(&hidden);
        let hook = Hook::quiet();

        world
            .pipeline(hook.clone())
            .reconcile_dirty_pages()
            .unwrap();

        assert_eq!(world.journal.rows(), [hidden]);
        assert_eq!(world.disk.reads(), 0);
        assert!(hook.calls().is_empty());
    }

    // Not in the Kotlin suite. WritePipeline.kt:385 reads the journal outside the per-page catch.
    #[test]
    fn a_journal_that_cannot_be_read_fails_the_reconcile() {
        let world = World::new();
        world.journal.broken.store(true, Ordering::SeqCst);

        let outcome = world.pipeline(Hook::quiet()).reconcile_dirty_pages();

        assert_eq!(internal_text(outcome), "database is locked");
    }
}
