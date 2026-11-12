//! Port of `server/src/main/kotlin/com/plainbase/domain/service/MutatingFacade.kt`.

use std::sync::Arc;

use super::policy_service::ServiceError;
use super::write_pipeline::CreateIntent;
use crate::content::TreePath;
use crate::history::CommitIdentity;
use crate::model::WriteOutcome;
use crate::page::{PageId, PageIndex, ProposalId};
use crate::principal::Principal;
use crate::root::RootName;

/// The guarded MUTATING surface, the one choke point for writes. Every method takes a [`Principal`] and calls the
/// matching `PolicyService.check*` FIRST, which mints an unforgeable typed grant on success, records the pre-effect audit row,
/// and fails with `AccessDenied` on deny. It then delegates to the raw mutator WITH the grant. The mutator REQUIRES the
/// grant, so a bypassed check is a compile error. The action and resource pair is INTRINSIC to each method (`save` is
/// always EDIT on the page id, `create` always CREATE on "page", `write_asset` EDIT on the asset path, `rescan` and
/// `reindex` MANAGE on "admin"). The route never passes an action.
///
/// The impl (`frameworks/ktor/GuardedMutatingFacade.kt`) holds the raw `WritePipeline`, `ContentStore` and
/// `IndexBuilder`, and `PolicyService`, as PRIVATE deps, and owns the `AccessDenied` to 401/403 mapping. No route can
/// reach the raw mutators.
///
/// Every method fails with a `ServiceError`. The `# Errors` note on each method lists the variants it can produce.
pub trait MutatingFacade: Send + Sync {
    /// EDIT: `PolicyService.checkEdit` FIRST (audited: a denied save writes the denied-EDIT row BEFORE any read), THEN
    /// the snapshot resolution + the PB-WRITE-1 id-tamper validation + `WritePipeline.write(grant, ...)`, all inside the
    /// facade so the route NEVER does a read-check ahead of the audited edit-check. The route hands the RAW
    /// [`SaveRequest`] (id + base_hash + the exact submitted bytes); the facade resolves the page's current path from the
    /// snapshot internally and returns a [`SaveResult`] the route maps to status (a denied edit makes the facade fail
    /// with `AccessDenied` BEFORE this returns; an allowed edit on a missing page is [`SaveResult::PageNotFound`]).
    ///
    /// # Errors
    /// `Denied` from `checkEdit`. `AmbiguousPageId`, `RootUnavailable` and `AbsenceUnverified` from the root and absence
    /// gates. `Internal` for a pipeline or proposal failure.
    // hazard 11: Kotlin throws these out of GuardedMutatingFacade.save. The REST route (PageWriteRoutes.kt:110) runs
    // inside `guarded` (RouteSupport.kt:372-456), which maps `Denied` to 401/403, `AmbiguousPageId` to 409, and the rest
    // to their edge answers. Anything else reaches the catch-all 500 (KtorServer.kt:593-614).
    fn save(&self, principal: &Principal, request: SaveRequest)
    -> Result<SaveResult, ServiceError>;

    /// CREATE: agent direct-commit-vs-degrade (DIRECT_PUT) OR a straight pipeline create (PROPOSAL_APPLY / Human /
    /// Anonymous). Returns a [`CreateOutcome`] the route maps to status: a direct create's pipeline outcome, a degrade to
    /// a create-proposal (202), or a degrade refusal (400). The apply path passes [`WriteOrigin::ProposalApply`] to
    /// bypass the agent glob decision entirely. Kotlin defaults `origin` to [`WriteOrigin::DirectPut`] (the create route
    /// relies on it); Rust has no default argument, so every caller passes it.
    ///
    /// # Errors
    /// `Denied` from `checkCreate`, `RootUnavailable` from the availability gate, `Internal` for a pipeline or proposal
    /// failure.
    // hazard 11: Kotlin throws these out of GuardedMutatingFacade.create. The route (PageCreateRoutes.kt:189) runs
    // inside `guarded` (RouteSupport.kt:372-456), which maps `Denied` to 401/403 and `RootUnavailable` to 503. Anything
    // else reaches the catch-all 500 (KtorServer.kt:593-614).
    fn create(
        &self,
        principal: &Principal,
        intent: CreateIntent,
        origin: WriteOrigin,
    ) -> Result<CreateOutcome, ServiceError>;

    /// EDIT: the WHOLE asset write under one check: resolve the page's folder from the snapshot, the stale-page recheck,
    /// the no-clobber `ContentStore.writeAssetExclusive(grant, ...)`, and (on a fresh or orphan write) the post-write
    /// `IndexBuilder.rebuild()` that makes the asset reachable. Returns an [`AssetWriteOutcome`] the route maps to status.
    /// All raw-mutator and snapshot access stays INSIDE the facade impl. `filename` is the route-validated single segment
    /// (the facade composes the path), and `hasher` is the frozen content hash.
    ///
    /// `expected_root` is the `?root=` pin: `None` resolves the page's owning root id_map-first. A present pin is
    /// durable-validated (registered-and-live) AFTER `checkEdit`, so an unregistered or non-owner pin answers the audited
    /// 404 PageMissing rather than leaking registration pre-auth.
    ///
    /// It carries NO default, deliberately. It is a write-path SAFETY input, and the only value a default could take is
    /// the permissive one (unpinned, resolve-from-id), so a future call site that forgot the pin would silently widen
    /// which root a write may touch instead of failing to compile. The rule belongs in the SIGNATURE: pass an explicit
    /// `None` where unpinned is genuinely right, so the choice is visible at the call site.
    ///
    /// # Errors
    /// `Denied` from `checkEdit`. `AmbiguousPageId`, `RootUnavailable` and `AbsenceUnverified` from the gates and the
    /// on-disk recheck. `Internal` for a write or rebuild failure that is not contained as an outcome.
    // hazard 11: Kotlin throws these out of GuardedMutatingFacade.writeAsset. The route (PageWriteRoutes.kt:172) runs
    // inside `guarded` (RouteSupport.kt:372-456), which answers as for `save`. The rebuild's own failure is contained
    // one level down as `WrittenButUnindexed` (GuardedMutatingFacade.kt:561-567).
    fn write_asset(
        &self,
        principal: &Principal,
        page_id: PageId,
        filename: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        expected_root: Option<&RootName>,
    ) -> Result<AssetWriteOutcome, ServiceError>;

    /// MANAGE: `PolicyService.checkManage`, then `IndexBuilder.rebuild(grant)` (the admin rescan).
    ///
    /// # Errors
    /// `Denied` from `checkManage`, and whatever the rebuild fails with.
    // hazard 11: Kotlin throws these out of GuardedMutatingFacade.rescan. The admin route (AdminRoute.kt:31) runs inside
    // `guarded` (RouteSupport.kt:372-456).
    fn rescan(&self, principal: &Principal) -> Result<Arc<PageIndex>, ServiceError>;

    /// MANAGE: `PolicyService.checkManage` (fails with `AccessDenied` on deny), then the single-flighted
    /// `IndexBuilder.rebuildSearchIndex(grant)`. The single-flight flag lives INSIDE the impl (never exposed to a route):
    /// a concurrent call returns [`ReindexResult::InFlight`]; otherwise [`ReindexResult::Done`] with the page count.
    /// Blocking JDBC: the route runs this on `Dispatchers.IO`.
    ///
    /// # Errors
    /// `Denied` from `checkManage`, and whatever `rebuild_search_index` fails with.
    // hazard 11: Kotlin throws these out of GuardedMutatingFacade.reindex. The admin route (AdminRoute.kt:41) runs inside
    // `guarded` (RouteSupport.kt:372-456). The single-flight flag is released in a finally (GuardedMutatingFacade.kt:629-633).
    fn reindex(&self, principal: &Principal) -> Result<ReindexResult, ServiceError>;
}

/// The RAW input to [`MutatingFacade::save`] (PB-WRITE-1 PUT): the path-param `page_id` (the identity authority), the
/// `If-Match` `base_hash`, and the EXACT submitted document `bytes`. The facade resolves the page's current path from the
/// snapshot INTERNALLY. The route never reads it ahead of the audited edit-check, so a denied save is audited as a denied
/// EDIT, not swallowed by an unaudited read.
///
/// `author` and `committer` carry the optional git attribution the apply coordinator supplies (the proposer and the
/// approver). [`SaveRequest::new`] fills them with `None`, so the existing PUT route builds a request unchanged (server
/// identity).
///
/// `expected_root` pins WHICH root's page this save is allowed to touch, and it is NEVER trusted blind: the facade
/// durable-validates every pin through `PageRootResolver.resolvePinned` (registered-and-live) and fails CLOSED, so a pin
/// that no longer binds the id reads as GONE from the pinned root rather than walking the write into whichever root now
/// holds it (ADR-0012: the same id may be live under SEVERAL roots at once, so an id alone does not name a file; two
/// checkouts of one repo hold byte-identical files, so `base_hash` would not have caught the difference).
///
/// Both callers supply it. The PUT route sets it from `?root=` (absent gives `None`, the bare form, where the id IS the
/// address and the id_map-first resolve decides the owner). The proposal-APPLY path always names one: it decided its root
/// at PROPOSE time, showed that root to the approving admin, and gated on it, so the apply must land in exactly that root
/// or nowhere. That is why three other comments send the reader here for the reasoning.
#[derive(Debug)]
pub struct SaveRequest {
    pub page_id: PageId,
    pub base_hash: String,
    pub bytes: Vec<u8>,
    /// NO default, for [`MutatingFacade::write_asset`]'s reason: the only value a pin could default to is the permissive
    /// unpinned one, so an omitted pin must be a compile error rather than a silent widening of which root a write may
    /// touch. Every construction site names it: `None` where the bare id-is-the-address form is meant.
    pub expected_root: Option<RootName>,
    pub author: Option<CommitIdentity>,
    pub committer: Option<CommitIdentity>,
    pub origin: WriteOrigin,
}

impl SaveRequest {
    /// The Kotlin constructor with `author`, `committer` and `origin` at their defaults (`null`, `null`, `DIRECT_PUT`).
    /// `expected_root` has no default and stays a parameter.
    pub fn new(
        page_id: PageId,
        base_hash: String,
        bytes: Vec<u8>,
        expected_root: Option<RootName>,
    ) -> Self {
        Self {
            page_id,
            base_hash,
            bytes,
            expected_root,
            author: None,
            committer: None,
            origin: WriteOrigin::DirectPut,
        }
    }
}

/// Which write entrypoint a write came from. It is carried by both [`SaveRequest::origin`] (an edit) and the
/// [`MutatingFacade::create`] `origin` argument (a create). The agent direct-commit decision is consulted ONLY for
/// [`WriteOrigin::DirectPut`]. A [`WriteOrigin::ProposalApply`] write (an EDIT save OR a CREATE) carries already-approved,
/// already-reviewed content and ALWAYS direct-writes through the pipeline, bypassing the glob decision REGARDLESS of the
/// caller's principal type or mode (the apply path can pass a `Principal::Agent` in `auth.mode=off`, where everyone is
/// permitted). For a create-apply this is load-bearing: an approved OUT-OF-GLOB create MUST land, not re-degrade into a
/// second proposal (a dead-letter).
///
/// SECURITY INVARIANT: `origin` is SERVER-SET ONLY. Neither [`SaveRequest`] nor the create `origin` is deserialized from a
/// request body (the routes construct them server-side), so an agent cannot smuggle `ProposalApply` over the wire to bypass
/// the glob gate. A future refactor that made either one deserializable would silently open exactly that bypass. Do NOT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriteOrigin {
    DirectPut,
    ProposalApply,
}

/// The outcome of [`MutatingFacade::save`]. A DENIED edit never reaches here: the facade's `checkEdit` fails with
/// `AccessDenied` (audited) first. The two facade-resolved pre-pipeline outcomes ([`SaveResult::PageNotFound`] and
/// [`SaveResult::IdMismatch`]) are split from [`SaveResult::Written`], so the route maps each to its frozen status WITHOUT
/// doing its own read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveResult {
    /// The id is absent from the published snapshot (the audited edit was allowed, but there is no such page): 404.
    PageNotFound,
    /// The submitted body's frontmatter `id:` denotes a DIFFERENT identity than the page's on-disk id: 422 (a rename).
    IdMismatch,
    /// The edit reached the pipeline. The outcome is mapped through the frozen `toWire`.
    Written(WriteOutcome),
    /// An agent COMMIT write OUTSIDE `agentDirectCommit.globs` was degraded to a proposal (202 Accepted).
    DegradedToProposal {
        proposal_id: ProposalId,
        unified_diff: String,
    },
    /// The degrade's `proposeEdit` hit a stale base_hash or a missing target: 400 stale_base (no proposal stored).
    DegradeStaleBase,
}

/// The outcome of [`MutatingFacade::create`]: a direct create (the pipeline [`WriteOutcome`]) or a degrade to a
/// create-proposal (202). It is split from [`WriteOutcome`] so the create wire shapes do not pollute the pipeline outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateOutcome {
    /// The create reached the pipeline (Human, Anonymous, an in-glob COMMIT agent, or the apply path). The outcome maps to
    /// status.
    DirectCreated(WriteOutcome),
    /// An agent direct create OUTSIDE `agentDirectCommit.globs` (or non-COMMIT, or a null mode) was degraded to a proposal
    /// (202 Accepted).
    DegradedToProposal {
        proposal_id: ProposalId,
        unified_diff: String,
    },
    /// The degrade's `proposeCreate` refused the blob (FrontmatterPatcher): 400 invalid_create_content. The create route
    /// composes valid bytes, so the degrade path does not hit this in practice; it is present for total mapping.
    InvalidContent(String),
}

/// The outcome of [`MutatingFacade::reindex`]: `Done` with the rebuilt page count, or `InFlight` (the route's 409).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReindexResult {
    Done(usize),
    InFlight,
}

/// The outcome of [`MutatingFacade::write_asset`]. It is the facade's own type, so the asset route maps it to status
/// without touching a raw mutator. It collapses the `CreateResult` variants plus the post-write rebuild result:
/// - `Created`: the bytes landed AND the post-write rebuild published them. `url` is the reachable asset URL.
/// - `WrittenButUnindexed`: the bytes are durably on disk, but the post-write rebuild failed (the route's 503).
/// - `Exists`: a file already occupies the path (`path` is the real attempted target). The orphan self-heal rebuild, if
///   any, already ran inside the facade.
/// - `PageMissing`: the page id is unknown, or its folder vanished on disk (404).
/// - `Rejected`: the location can never hold content (400).
/// - `Unreadable`: the write or recheck failed on a transient FS fault (503).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetWriteOutcome {
    Created {
        path: TreePath,
        url: String,
        content_hash: String,
    },
    WrittenButUnindexed(TreePath),
    Exists(TreePath),
    PageMissing,
    Rejected(String),
    Unreadable,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutating_facade_is_object_safe_and_thread_safe() {
        fn assert_send_sync<T: ?Sized + Send + Sync>() {}
        assert_send_sync::<dyn MutatingFacade>();
        let _unused: Option<Arc<dyn MutatingFacade>> = None;
    }

    #[test]
    fn save_request_new_fills_the_kotlin_defaults_and_keeps_the_pin_explicit() {
        let page_id =
            PageId::require("0197bbbb-0000-7000-8000-000000000003").expect("valid page id");
        let request = SaveRequest::new(page_id, "base".to_owned(), b"body".to_vec(), None);
        assert_eq!(request.expected_root, None);
        assert_eq!(request.author, None);
        assert_eq!(request.committer, None);
        assert_eq!(request.origin, WriteOrigin::DirectPut);

        let pinned = SaveRequest::new(page_id, String::new(), Vec::new(), Some(RootName::PRIMARY));
        assert_eq!(pinned.expected_root, Some(RootName::PRIMARY));
    }
}
