//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ProposalService.kt`.
//!
//! The proposal lifecycle service and its vocabulary. `synthetic_email` arrived first, from an earlier unit.
//! `ProposedChange` is Rust-only: it groups three inputs Kotlin passes as separate parameters (see its doc).

use std::any::Any;
use std::error::Error;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;

use super::support::source_chain;
use crate::content::{ContentRead, TreePath};
use crate::history::CommitIdentity;
use crate::kt;
use crate::model::WriteOutcome;
use crate::page::{PageId, ProposalId};
use crate::principal::{ApproveGrant, CreateGrant, EditGrant};
use crate::repository::{
    ProposalOperation, ProposalRepository, ProposalRow, ProposalStatus, ProposalSummaryRow,
};
use crate::root::{RootName, RootedPath, UnavailableCause};
use crate::service::{
    AbsenceUnverified, ApplyDisposition, CitationFactory, ProposalBaseReader, ProposalIdProvider,
    RootStatus, RootUnavailable, ServiceError, disposition_of, unified_diff,
};

/// The proposal lifecycle orchestration: pure domain, over the [`ProposalRepository`] port, the injected
/// [`CitationFactory`], [`unified_diff`], the LIVE [`ProposalBaseReader`] read seam and a clock for deterministic golden
/// timestamps. Proposing writes PENDING rows and rejecting writes REJECTED ones. [`ProposalService::apply`] drives the
/// content-tree and Git write through the injected [`ProposalContentWriter`] under the claim, write, stamp order, beside
/// the one-step [`ProposalService::rebase`] of a CONFLICTED row and the boot [`ProposalService::reconcile_applying`]
/// crash recovery. `apply` covers CREATE proposals too: the guarded create write under the proposal-apply write origin,
/// which bypasses the agent glob gate so an approved out-of-glob create still lands. Live disk READS through the base
/// reader (base-hash validation, drift and recovery) are expected throughout.
///
/// The decision methods DEMAND their op-matching grant as a required leading parameter (the `WritePipeline` write
/// floor): a proposal cannot be created without an [`EditGrant`] or [`CreateGrant`] and cannot be rejected without an
/// [`ApproveGrant`], so a grant-free path does not compile. The grant is an unused compile-time witness that the guarded
/// facade ran the matching `PolicyService` check; the repository (a trusted persistence detail) takes no grant.
///
/// The service holds no transaction runner: claim, file write and terminal stamp are three separate repository calls,
/// each one statement, and the stamp is a compare-and-set on APPLYING.
// hazard 11, for every repository call below that returns its `StoreError` through `?`: Kotlin lets the store's
// exception escape every method. GuardedProposalFacade.kt:137, :185, :197-200, :219, :262, :277-281, :328 and :333 do
// not catch it, so KtorServer.kt:605-614 answers the 500 and PlainbaseMcpServer.kt:346-356 `internal`; the boot reconcile
// (Application.kt:508) records it as the boot's failure at :527. `From<StoreError>` makes it `ServiceError::Internal`.
pub struct ProposalService {
    repository: Arc<dyn ProposalRepository>,
    citations: CitationFactory,
    base_reader: Arc<dyn ProposalBaseReader>,
    proposal_id_provider: Arc<dyn ProposalIdProvider>,
    clock: Arc<dyn kt::Clock>,
    root_status: Box<dyn Fn(&RootName) -> RootStatus + Send + Sync>,
    proposal_eligibility: ProposalEligibility,
}

impl std::fmt::Debug for ProposalService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProposalService").finish_non_exhaustive()
    }
}

/// The shared proposal visibility predicate `ProposalService` consults before recovering a row.
type ProposalEligibility = Box<dyn Fn(&ProposalGuard) -> Result<bool, ServiceError> + Send + Sync>;

impl ProposalService {
    /// `root_status` is the serving status of the root a durable ROW names (ADR-0011 D15): a NARROW function over domain
    /// types, not a service graph. The composition root closes over the resolver and the availability holder, exactly as
    /// `PolicyService` takes an `editable_of` and the local content store an `on_root_unavailable`. Kotlin defaults it to
    /// AVAILABLE (every root serves, so a single-root construction stays terse and inert); pass
    /// `Box::new(|_| RootStatus::Available)` for that.
    ///
    /// It is evaluated PER CALL, not once per pass, and that is the more current answer rather than the sloppier one: the
    /// watchers are already live when the boot reconcile runs, so a WATCHER_FAILED flip can land DURING the pass, and a
    /// pass-level snapshot would miss it and then rewrite a row for a root that just went down. Availability is
    /// monotonic, so a per-call read can only ever get MORE unavailable, which is the safe direction for a guard whose
    /// whole job is to NOT rewrite the row.
    ///
    /// `proposal_eligibility` is the shared proposal visibility boundary for recovery. Production closes it over
    /// `PageRootResolver::proposal_eligible`; Kotlin defaults it to always-true to keep policy-free domain fixtures
    /// concise, which is `Box::new(|_| Ok(true))` here.
    // hazard 11: the production eligibility reads `IdMapRepository::claimant_state`, whose Kotlin failure escapes the
    // predicate uncaught, so the predicate returns `Result` and its failure leaves through `?` as Kotlin's would.
    pub fn new(
        repository: Arc<dyn ProposalRepository>,
        citations: CitationFactory,
        base_reader: Arc<dyn ProposalBaseReader>,
        proposal_id_provider: Arc<dyn ProposalIdProvider>,
        clock: Arc<dyn kt::Clock>,
        root_status: Box<dyn Fn(&RootName) -> RootStatus + Send + Sync>,
        proposal_eligibility: ProposalEligibility,
    ) -> ProposalService {
        ProposalService {
            repository,
            citations,
            base_reader,
            proposal_id_provider,
            clock,
            root_status,
            proposal_eligibility,
        }
    }

    /// Propose an EDIT to an existing page. `page_id` is AUTHORITATIVE: the stored `target_path` is the path RESOLVED from
    /// it (a disagreeing client path is rejected upstream at the route). `base_hash` must EQUAL the target's live current
    /// hash (else `StaleBase`) and the target must still be published (else `StaleBase`, target missing). The stored
    /// `diff_artifact` is live base to proposed (so base == current). Nothing is persisted on a `StaleBase`.
    ///
    /// `target` is THREADED from the facade, never re-resolved here (ADR-0012). The facade had to resolve the page anyway
    /// to derive the gate's rooted resource, and `ProposalBaseReader::path_of` is a FRESH read of the published snapshot,
    /// so re-resolving would let a rebuild landing between the gate and this call persist a proposal against a root the
    /// gate never authorized (possibly a non-editable or unavailable one). Gate-root and row-root are one object's answer,
    /// end to end.
    pub fn propose_edit(
        &self,
        _grant: &EditGrant,
        page_id: PageId,
        target: RootedPath,
        base_hash: &str,
        client_target_path: Option<&TreePath>,
        change: ProposedChange,
    ) -> Result<ProposeOutcome, ServiceError> {
        // page_id is authoritative; a client target_path that disagrees with the resolved path is malformed.
        if client_target_path.is_some_and(|path| *path != target.path) {
            return Ok(ProposeOutcome::InvalidRequest {
                message: "target_path disagrees with the page_id-resolved path; the server resolves the path from page_id."
                    .to_owned(),
            });
        }
        let current_bytes = match self.base_reader.current_bytes(&target)? {
            ContentRead::Bytes(bytes) => bytes,
            // NEVER StaleBase: "your base moved" is a lie when the truth is that the disk is unmounted, and it is the
            // kind of lie that makes an agent re-read and re-propose against nothing.
            // hazard 11: Kotlin throws `RootUnavailable`. Neither GuardedProposalFacade.kt:137 nor the degrade path
            // through it (GuardedMutatingFacade.kt:379, :448) catches it: RouteSupport.kt:401 answers 503
            // `root_unavailable` and PlainbaseMcpServer.kt:349 `unavailableResult`.
            ContentRead::RootDown => {
                return Err(RootUnavailable {
                    root: target.root,
                    reason: UnavailableCause::Vanished,
                }
                .into());
            }
            // ...and the same lie, one step subtler: a page whose binding is still live and whose bytes we cannot
            // produce has NOT moved either. `StaleBase` tells the agent to re-read a base that is not there to be
            // re-read; 503 tells it to come back, which is the truth.
            // hazard 11: Kotlin throws `AbsenceUnverified`, uncaught on the same paths: RouteSupport.kt:411 answers 503
            // `absence_unverified` and PlainbaseMcpServer.kt:350 `unverifiedResult`.
            ContentRead::AbsenceUnknown => return Err(AbsenceUnverified::at(&target).into()),
            ContentRead::ConfirmedAbsent => return Ok(ProposeOutcome::StaleBase),
        };
        if self.citations.content_hash(&current_bytes) != base_hash {
            return Ok(ProposeOutcome::StaleBase);
        }

        let diff_artifact = unified_diff(&current_bytes, &change.proposed_content);
        let row = self.new_pending(
            ProposalOperation::Edit,
            page_id,
            target,
            Some(base_hash.to_owned()),
            diff_artifact,
            change,
        );
        let (id, unified_diff) = (row.id, row.diff_artifact.clone());
        self.repository.insert(row)?;
        Ok(ProposeOutcome::Created { id, unified_diff })
    }

    /// Propose a CREATE of a new page at `target` (authoritative: no page exists yet, so `base_hash` is `None`). A pure
    /// store: `page_id` is the SERVER-minted id, already materialized into the proposed content's frontmatter by the
    /// facade (explicit propose) or the create route (degrade); this method NEVER mints or patches. Storing it on the row
    /// preserves the invariant that an APPLYING create row carries a `page_id` (a RESERVATION: no live page exists yet;
    /// `base_drifted` for a CREATE keys on `occupied(target_path)`, never on `page_id`). The diff is computed over an
    /// empty base. Nothing here rejects on collision: that is a LIVE `base_drifted` triage flag the read path derives, and
    /// the real gate is the apply.
    pub fn propose_create(
        &self,
        _grant: &CreateGrant,
        page_id: PageId,
        target: RootedPath,
        change: ProposedChange,
    ) -> Result<ProposeOutcome, ServiceError> {
        let diff_artifact = unified_diff(&[], &change.proposed_content);
        // A CREATE proposal's stored root is AUTHORITATIVE - there is no page yet to resolve one from, so this is what
        // apply will write into. (An EDIT's is authoritative too, for its own reason: see `guard_of`.)
        let row = self.new_pending(
            ProposalOperation::Create,
            page_id,
            target,
            None,
            diff_artifact,
            change,
        );
        let (id, unified_diff) = (row.id, row.diff_artifact.clone());
        self.repository.insert(row)?;
        Ok(ProposeOutcome::Created { id, unified_diff })
    }

    /// Reject a PENDING proposal (terminal; NO content-tree write). The conditional `UPDATE ... WHERE status='PENDING'`
    /// is the single point of truth: a true result is `Rejected`; on false a post-CAS re-read CLASSIFIES the miss
    /// (`NotFound` if the row is gone, else `NotPending`), so there is no TOCTOU between a pre-check and the UPDATE.
    pub fn reject(
        &self,
        _grant: &ApproveGrant,
        id: ProposalId,
        approver: &ProposalApprover,
        comment: Option<&str>,
    ) -> Result<RejectOutcome, ServiceError> {
        let updated = self.repository.reject(
            id,
            &approver.issuer,
            &approver.external_id,
            comment,
            self.clock.now(),
        )?;
        if updated {
            let view = self.get(id, &|_| Ok(true))?.ok_or_else(|| {
                ServiceError::Internal(format!("rejected proposal {id} vanished").into())
            })?;
            return Ok(RejectOutcome::Rejected {
                view: Box::new(view),
            });
        }
        Ok(if self.repository.find_by_id(id)?.is_none() {
            RejectOutcome::NotFound
        } else {
            RejectOutcome::NotPending
        })
    }

    /// Apply a PENDING proposal, an edit or a create. The load-bearing order is **claim (DB), then write (disk and git),
    /// then stamp-terminal (DB)**, the terminal stamp a conditional `WHERE status='APPLYING'` CAS so a crash-recovery
    /// reconcile racing a live apply cannot double-stamp.
    ///
    /// BOTH operations flow through the SAME claim, write, stamp path. The `writer` branches on `row.operation` (the
    /// facade binding): an EDIT routes through the guarded mutating save (resolving the page's CURRENT page-id path); a
    /// CREATE routes through the guarded mutating create under the proposal-apply write origin (bypassing the agent glob
    /// gate). An APPLYING row carries a `page_id` regardless (minted at propose or degrade time for a create; the edit
    /// invariant for an edit), but a fresh create's page is NOT yet resolvable by `path_of(page_id)`, so create recovery
    /// keys on the immutable `target_path`.
    ///
    /// The grant is the demanded witness that the approve check ran; `approver` carries the deciding ADMIN's (issuer,
    /// external id, label).
    pub fn apply(
        &self,
        _grant: &ApproveGrant,
        id: ProposalId,
        approver: &ProposalApprover,
        writer: &dyn ProposalContentWriter,
    ) -> Result<ApplyOutcome, ServiceError> {
        // (1) claim: PENDING -> APPLYING CAS (both EDIT and CREATE).
        if !self.repository.claim_applying(id)? {
            return Ok(if self.repository.find_by_id(id)?.is_none() {
                ApplyOutcome::NotFound
            } else {
                ApplyOutcome::NotPending
            });
        }

        // (2) now APPLYING; page_id is set (an edit resolves its path; a create carries the propose-time id).
        let row = self.repository.find_by_id(id)?.ok_or_else(|| {
            ServiceError::Internal(format!("claimed proposal {id} vanished").into())
        })?;
        let proposer = CommitIdentity {
            name: row.author_label.clone(),
            email: synthetic_email(&row.author_issuer, &row.author_external_id),
        };
        let committer = CommitIdentity {
            name: approver.label.clone(),
            email: synthetic_email(&approver.issuer, &approver.external_id),
        };

        // (3-5) write, map and stamp. The post-claim work is wrapped so an abnormal failure (an `Err` or a panic,
        // distinct from a normal `WriteOutcome`) cannot wedge the row in APPLYING: every later approve, reject or rebase
        // CASes on PENDING or CONFLICTED, so a stuck APPLYING row is undecidable until the next boot reconcile. On a
        // failure we run the SAME single-row inspect-then-decide recovery the boot reconciler uses
        // (`recover_applying_row`): the bytes either landed (APPLIED "recovered") or did not (back to PENDING, decidable
        // again). Then log and pass the failure on, so the route still surfaces it (we are not swallowing the failure,
        // only un-wedging the row).
        // hazard 11: Kotlin's `runCatching` catches every Throwable here. The body runs under `catch_unwind` because the
        // APPLYING row is durable state: a panic runs the same recovery, then resumes.
        let attempt = panic::catch_unwind(AssertUnwindSafe(
            || -> Result<ApplyDisposition, ServiceError> {
                // (3) write: routes through the guarded mutating path (the edit check, then the write pipeline) at the
                // CURRENT page-id path.
                let outcome = writer.write(&row, &proposer, &committer)?;
                match &outcome {
                    // The raw cause is diagnostic and MUST NOT reach the wire or status_reason: log it server-side only.
                    WriteOutcome::Unreadable { cause } => tracing::error!(
                        "apply {id}: the content write was Unreadable (cause logged, never surfaced): {cause}"
                    ),
                    // The raw reason can carry FS detail; `disposition_of` emits only a stable string (the same no-leak
                    // rule).
                    WriteOutcome::InvalidLocation { reason } => tracing::error!(
                        "apply {id}: create InvalidLocation (reason logged, never surfaced): {reason}"
                    ),
                    _ => {}
                }

                // (4) map the outcome through the FROZEN pure table.
                let disposition = disposition_of(
                    &outcome,
                    &self.citations.content_hash(&row.proposed_content),
                );

                // (5) stamp-terminal: a conditional WHERE status='APPLYING' CAS. We CLAIMED this row APPLYING above and
                // the engine is single-writer, so the stamp MUST affect exactly one row: a false here (affected rows != 1)
                // is a real invariant breach (the row left APPLYING out from under us), not a normal race. Fail LOUD,
                // never silently report a terminal the DB did not record. (The reconcile and rebase-loser paths, where a
                // false IS a legitimate lost race, keep returning their not-pending or not-conflicted outcome; they do
                // NOT come through here.)
                let stamped = match &disposition {
                    ApplyDisposition::Applied {
                        commit,
                        reindex_deferred,
                        ..
                    } => self.repository.mark_applied(
                        id,
                        commit.as_deref(),
                        reindex_deferred.then_some("reindex_deferred"),
                        Some(&approver.issuer),
                        Some(&approver.external_id),
                        self.clock.now(),
                    )?,
                    ApplyDisposition::Conflicted { reason, .. } => {
                        self.repository.mark_conflicted(
                            id,
                            Some(reason),
                            Some(&approver.issuer),
                            Some(&approver.external_id),
                            self.clock.now(),
                        )?
                    }
                    ApplyDisposition::Failed { reason } => self.repository.mark_failed(
                        id,
                        reason,
                        Some(&approver.issuer),
                        Some(&approver.external_id),
                        self.clock.now(),
                    )?,
                };
                if !stamped {
                    tracing::error!(
                        "apply {id}: the terminal CAS affected 0 rows \u{2014} the row left APPLYING under the \
                         single-writer (invariant breach)"
                    );
                    // hazard 11: Kotlin's `error()` throws IllegalStateException inside the recovery block, so it is an
                    // `Err` with the same text here; after the recovery GuardedProposalFacade.kt:262 passes it to the
                    // edge's 500.
                    return Err(ServiceError::Internal(
                        format!(
                            "apply {id}: terminal stamp CAS affected != 1 row (the APPLYING claim was lost \u{2014} broken \
                             single-writer invariant)"
                        )
                        .into(),
                    ));
                }
                Ok(disposition)
            },
        ));
        // hazard 11: the Kotlin catch arm logs, recovers and rethrows. A failing recovery replaces the original failure,
        // as Kotlin's throw from `recoverApplyingRow` does. Nothing between GuardedProposalFacade.kt:262 and the edge
        // catches either: the edge answers by type (RouteSupport.kt:372-456) or with its catch-all 500.
        let disposition = match attempt {
            Ok(Ok(disposition)) => disposition,
            Ok(Err(failure)) => {
                tracing::error!(
                    "apply {id}: the post-claim write/stamp threw \u{2014} running single-row recovery so the row is not \
                     wedged in APPLYING: {}",
                    source_chain(&failure)
                );
                self.recover_applying_row(&row)?;
                return Err(failure);
            }
            Err(payload) => {
                tracing::error!(
                    "apply {id}: the post-claim write/stamp threw \u{2014} running single-row recovery so the row is not \
                     wedged in APPLYING: {}",
                    panic_text(payload.as_ref())
                );
                self.recover_applying_row(&row)?;
                panic::resume_unwind(payload);
            }
        };

        // (6) re-read for the wire body (reflects the winning stamp) and return the typed outcome.
        let view = self.get(id, &|_| Ok(true))?.ok_or_else(|| {
            ServiceError::Internal(format!("applied proposal {id} vanished").into())
        })?;
        Ok(match disposition {
            ApplyDisposition::Applied {
                new_hash,
                commit,
                reindex_deferred,
            } => ApplyOutcome::Applied {
                view,
                new_hash,
                commit,
                reindex_deferred,
            },
            ApplyDisposition::Conflicted {
                current_hash,
                current_path,
                ..
            } => ApplyOutcome::Conflicted {
                view,
                current_hash,
                current_path,
            },
            ApplyDisposition::Failed { reason } => ApplyOutcome::Failed { view, reason },
        })
    }

    /// One-step rebase (edits only): re-pin `base_hash` to the CURRENT disk hash, recompute `diff_artifact` (base = the
    /// current disk bytes, showing the clobbered intervening edit; proposed = the UNCHANGED stored bytes), and flip
    /// CONFLICTED to PENDING through the idempotent CAS for a fresh human re-approve. A CONFLICTED row is ALWAYS an EDIT
    /// (creates never apply, so never CONFLICTED), so `page_id` is set and there is no create branch. A rebase whose
    /// target page was DELETED ([`RebaseOutcome::Gone`]) is TERMINAL: the row is stamped FAILED with
    /// `status_reason="rebase_target_gone"` so it is not a dangling CONFLICTED.
    pub fn rebase(
        &self,
        _grant: &ApproveGrant,
        id: ProposalId,
    ) -> Result<RebaseOutcome, ServiceError> {
        let Some(row) = self.repository.find_by_id(id)? else {
            return Ok(RebaseOutcome::NotFound);
        };
        if row.status != ProposalStatus::Conflicted {
            return Ok(RebaseOutcome::NotConflicted);
        }
        // A CONFLICTED row is always an edit, so a missing page_id is a corrupt row, never a deleted target (Gone).
        let page_id = row.page_id.ok_or_else(|| {
            ServiceError::Internal(
                format!("CONFLICTED proposal {id} must be an edit with a non-null page_id").into(),
            )
        })?;
        // Resolved IN THE ROW'S OWN ROOT: a rebase re-pins `base_hash` and recomputes the diff a human then approves, so
        // resolving across roots would silently re-point the whole review at another repository's file.
        // A `None` from path_of needs NO classification, and the proof is worth stating: path_of is SNAPSHOT-derived, so
        // a `None` means the id is in no published section OF THIS ROOT. Under a root whose status the facade's
        // pre-guard already passed, that can only be a never-scanned root (which is MISSING_AT_BOOT and therefore already
        // marked, so the pre-guard fired) or a genuinely absent page under a live root - both the honest Gone (per-root
        // identity means the same id living in another root is that root's own page, never a re-award of this one). It
        // CANNOT be an unmarked-vanished root, because such a root's section is carried forward, so its pages are still
        // in the snapshot's rooted-id map.
        let current = match self.base_reader.path_of(&row.root, page_id) {
            None => None,
            Some(target) => match self.base_reader.current_bytes(&target)? {
                ContentRead::Bytes(bytes) => Some((target, bytes)),
                // The facade's pre-guard is a STATUS check, so the root can vanish after it passes and the read then
                // comes back empty for a reason the status has not heard about. Stamping the row terminally FAILED off
                // THAT would rewrite durable state on evidence a missing root could not supply - and it would FORECLOSE
                // the recovery that restoring the root would otherwise give. Leave it CONFLICTED; answer 503.
                // hazard 11: Kotlin throws `RootUnavailable`; GuardedProposalFacade.kt:281 does not catch it, so
                // RouteSupport.kt:401 answers 503 `root_unavailable`.
                ContentRead::RootDown => {
                    return Err(RootUnavailable {
                        root: target.root,
                        reason: UnavailableCause::Vanished,
                    }
                    .into());
                }
                // The SAME foreclosure, on the SAME durable row, from an absence nobody proved: `rebase_target_gone` is
                // TERMINAL, and a page still bound in the index is not gone. Leave it CONFLICTED and answer 503 - the
                // rebase is decidable again the moment the page is witnessed.
                // hazard 11: Kotlin throws `AbsenceUnverified`, uncaught as above: RouteSupport.kt:411 answers 503
                // `absence_unverified`.
                ContentRead::AbsenceUnknown => return Err(AbsenceUnverified::at(&target).into()),
                ContentRead::ConfirmedAbsent => None,
            },
        };
        let Some((target, current_bytes)) = current else {
            // The target page is gone: stamp terminal FAILED through the CONFLICTED to FAILED CAS. HONOR the CAS result
            // the SAME way the success path honors a lost `rebase_to_pending` CAS: a false means a concurrent rebase or
            // terminal transition won this row after our initial CONFLICTED read, so the row already left CONFLICTED.
            // Report NotConflicted (the idempotent already-transitioned miss), NEVER an unconditional Gone we did not
            // record.
            return Ok(
                if self
                    .repository
                    .fail_conflicted(id, "rebase_target_gone", self.clock.now())?
                {
                    RebaseOutcome::Gone
                } else {
                    RebaseOutcome::NotConflicted
                },
            );
        };
        let new_base_hash = self.citations.content_hash(&current_bytes);
        let new_diff = unified_diff(&current_bytes, &row.proposed_content);
        // Re-pin target_path to the CURRENT path too (the page may have MOVED since propose): otherwise a rebased PENDING
        // row would show a stale propose-time path against a fresh base_hash and diff - mixed staleness (the same class
        // as the stale decision metadata the CAS clears).
        Ok(
            if self
                .repository
                .rebase_to_pending(id, &new_base_hash, &new_diff, &target.path)?
            {
                let view = self.get(id, &|_| Ok(true))?.ok_or_else(|| {
                    ServiceError::Internal(format!("rebased proposal {id} vanished").into())
                })?;
                RebaseOutcome::Rebased {
                    view: Box::new(view),
                }
            } else {
                RebaseOutcome::NotConflicted
            },
        )
    }

    /// The two facts the facade's PRE-CLAIM guards (approve and rebase) need before they act: which root the write would
    /// land in, and whether the row is still ACTIONABLE at all. Both must be answered BEFORE the PENDING to APPLYING
    /// claim, since that claim is itself a durable rewrite that would convert a decidable row into an undecidable one.
    /// Deliberately NOT [`ProposalService::get`], which would compute `base_drifted` and touch the base reader.
    ///
    /// [`ProposalGuard::status`] does NOT become a second source of truth: the CAS in `apply` (and the CONFLICTED check
    /// in `rebase`) still decides, so a row that turns terminal after this read is still caught. It exists so an
    /// ALREADY-DECIDED row can be reported as decided (a 409) without first demanding that its root be up. Reading the
    /// state of a proposal nobody can act on any more needs no disk.
    ///
    /// The root is the STORED one, for BOTH operations (ADR-0011 D15, ADR-0012). A create has no page to resolve one
    /// from. An edit HAS one - and still does not follow it: the same id may be live under SEVERAL roots at once, so
    /// following it would be picking a root rather than reading one, and could walk an approved edit off the root it was
    /// proposed, reviewed and gated against. The apply pins the same stored root (the save request's expected root), so
    /// the guard and the write can never disagree about which root a 503 is about; an id the stored root no longer holds
    /// answers `page_deleted`, so CONFLICTED, instead. The operation and page id travel with the guard so the facade can
    /// also hide an edit whose current durable binding has moved outside configured content scope.
    pub fn guard_of(&self, id: ProposalId) -> Result<Option<ProposalGuard>, ServiceError> {
        Ok(self.repository.find_by_id(id)?.as_ref().map(to_guard))
    }

    /// The inspect-then-decide crash-recovery reconciler, run at startup AFTER the disk and index are ready (replacing
    /// the BLIND [`ProposalRepository::reconcile_applying_to_pending`] for the APPLYING-row case). Every APPLYING row
    /// carries a `page_id` (an edit by the edit invariant; a create from the propose- or degrade-time mint). An EDIT
    /// resolves the page's CURRENT path through `page_id`; a CREATE resolves by the IMMUTABLE `target_path` (its fresh
    /// page is not in the index or id map after a crash). If the disk bytes at the resolved path equal the hash of the
    /// proposed content, the apply's disk write SUCCEEDED before the terminal stamp ran, so stamp APPLIED (with no
    /// approver and `status_reason="recovered"`, since the approver is unknown after a crash); otherwise the write did NOT
    /// land, so return to PENDING for a fresh approve. Cannot race a live apply (the engine is not serving yet), the
    /// write pipeline's dirty-page reconcile guarantee. Detached, unavailable or policy-hidden rows remain APPLYING
    /// because those states cannot supply durable recovery evidence.
    // hazard 11: Kotlin throws any failure out of the loop, aborting the reconcile; Application.kt:508 runs it unwrapped
    // and the catch at :527 records it as the boot's failure.
    pub fn reconcile_applying(&self) -> Result<(), ServiceError> {
        // hazard 2: the repository returns SQLite's scan order (`all_applying`), and rows recover and log in it.
        let applying = self.repository.all_applying()?;
        if applying.is_empty() {
            return Ok(());
        }
        tracing::info!(
            "reconciling {} APPLYING proposal(s) from a prior interrupted apply",
            applying.len()
        );
        for row in &applying {
            self.recover_applying_row(row)?;
        }
        Ok(())
    }

    /// The single-row inspect-then-decide recovery shared by the boot `reconcile_applying` AND the live post-claim
    /// recovery in `apply` (ONE codepath, two callers). An EDIT resolves the page's CURRENT path through `page_id` (it may
    /// have moved); a CREATE resolves by the IMMUTABLE `target_path`: a fresh page is not in the index or id map after a
    /// crash, so `path_of(page_id)` would wrongly miss a landed create. If the disk bytes at the resolved path equal the
    /// hash of the proposed content, the apply's disk write SUCCEEDED before the terminal stamp ran, so stamp APPLIED
    /// (no approver and `status_reason="recovered"`, since the approver is unknown after a crash and uniform with the boot
    /// path); otherwise the write did NOT land, so return to PENDING for a fresh approve. The terminal CAS conditions on
    /// `status='APPLYING'`, so a row that already left APPLYING (a racing winner) is a no-op. The shared proposal
    /// eligibility boundary runs before path or byte reads; hidden rows stay unchanged until re-included.
    fn recover_applying_row(&self, row: &ProposalRow) -> Result<(), ServiceError> {
        // A root name read back off a DURABLE ROW is UNTRUSTED: plainbase.db outlives roots{}. A DETACHED stored root
        // refuses BEFORE anything is resolved through it - it has no store to read AT ALL (its per-root lookup would
        // fail, and the boot reconcile is unwrapped, so the server would die at startup instead of serving).
        if (self.root_status)(&row.root) == RootStatus::Detached {
            tracing::warn!(
                "APPLYING proposal {} targets root '{}', which is not configured; leaving it APPLYING - it is never \
                 stamped off evidence a root that is not serving cannot supply. Re-add the root and restart to decide it.",
                row.id,
                row.root
            );
            return Ok(());
        }
        if !(self.proposal_eligibility)(&to_guard(row))? {
            tracing::debug!(
                "APPLYING proposal {} is outside the configured content scope; leaving it APPLYING until the root and \
                 policy make its durable target eligible again",
                row.id
            );
            return Ok(());
        }
        // EDIT resolves the page's CURRENT path through page_id, WITHIN the row's root (it may have moved inside that
        // root; it may never cross out of it, see `ProposalBaseReader::path_of`); CREATE resolves by the IMMUTABLE
        // target_path: a fresh page is not in the index or id map after a crash, so path_of would wrongly miss a landed
        // create. Both operations carry a page_id (the edit invariant, the propose-time mint).
        let target = match row.operation {
            ProposalOperation::Edit => self.base_reader.path_of(
                &row.root,
                row.page_id.ok_or_else(|| {
                    ServiceError::Internal(
                        format!("APPLYING edit {} must carry a page_id", row.id).into(),
                    )
                })?,
            ),
            ProposalOperation::Create => Some(RootedPath {
                root: row.root.clone(),
                path: row.target_path.clone(),
            }),
        };
        // Every target now resolves inside the row's own root, so THAT root is the one whose evidence decides - and an
        // unavailable root cannot supply the evidence this recovery decides on: leave the row APPLYING and WARN.
        let status = (self.root_status)(&row.root);
        if status != RootStatus::Available {
            tracing::warn!(
                "APPLYING proposal {} targets root '{}' ({status}); leaving it APPLYING - it is never stamped off \
                 evidence a root that is not serving cannot supply. Restore the root and restart to decide it.",
                row.id,
                row.root
            );
            return Ok(());
        }
        let disk_bytes = match target {
            None => None,
            Some(target) => match self.base_reader.current_bytes(&target)? {
                ContentRead::Bytes(bytes) => Some(bytes),
                // The window the status guard CANNOT close: the root vanished after it passed, and nothing has marked
                // it, so a second look at the status would return the same stale AVAILABLE. The window closes at the
                // READ. Stamping PENDING here would rewrite durable state off a `None` a missing root produced.
                ContentRead::RootDown => {
                    tracing::warn!(
                        "APPLYING proposal {}: root '{}' went away under the recovery read; leaving it APPLYING",
                        row.id,
                        row.root
                    );
                    return Ok(());
                }
                // A boot path cannot answer 503 to anybody - so it does the other thing this design always does with an
                // unverified absence: NOTHING. The row stays APPLYING and the next boot decides it. Returning it to
                // PENDING off a page whose binding is still live would be a durable rewrite on an absence nobody proved,
                // and it would discard an apply that may well have LANDED (the bytes are only unreadable, not known
                // gone).
                ContentRead::AbsenceUnknown => {
                    tracing::warn!(
                        "APPLYING proposal {}: '{}' is still bound in the index but its bytes are not there; leaving it \
                         APPLYING - an unverified absence never decides a durable row",
                        row.id,
                        row.target_path.value()
                    );
                    return Ok(());
                }
                ContentRead::ConfirmedAbsent => None,
            },
        };
        if disk_bytes.is_some_and(|bytes| {
            self.citations.content_hash(&bytes)
                == self.citations.content_hash(&row.proposed_content)
        }) {
            self.repository.mark_applied(
                row.id,
                None,
                Some("recovered"),
                None,
                None,
                self.clock.now(),
            )?;
        } else {
            self.repository.mark_pending_from_applying(row.id)?;
        }
        Ok(())
    }

    /// Every proposal as a summary view, newest first, each carrying its LIVE-derived `base_drifted` flag. Kotlin
    /// defaults `eligible` to always-true; pass `&|_| Ok(true)` for that.
    // hazard 11: a failure of `eligible` (the facade binds the resolver's id-map read) or of the base reader escapes, as
    // in Kotlin: GuardedProposalFacade.kt:328 does not catch it and the edge answers 500.
    pub fn list(
        &self,
        eligible: &dyn Fn(&ProposalGuard) -> Result<bool, ServiceError>,
    ) -> Result<Vec<ProposalSummaryView>, ServiceError> {
        // Two passes, as Kotlin's `filter` then `map`: every eligibility call runs before the first drift read.
        let mut visible = Vec::new();
        for row in self.repository.all()? {
            if eligible(&to_summary_guard(&row))? {
                visible.push(row);
            }
        }
        visible
            .into_iter()
            .map(|row| {
                let target = RootedPath {
                    root: row.root.clone(),
                    path: row.target_path.clone(),
                };
                let base_drifted = self.base_drifted(
                    row.status,
                    row.operation,
                    row.page_id,
                    &target,
                    row.base_hash.as_deref(),
                )?;
                Ok(ProposalSummaryView { row, base_drifted })
            })
            .collect()
    }

    /// The full proposal view for `id` (including the stable `unified_diff`) with its LIVE `base_drifted`, or `None`.
    /// Kotlin defaults `eligible` to always-true; pass `&|_| Ok(true)` for that.
    // hazard 11: failures escape as on `list` (GuardedProposalFacade.kt:333).
    pub fn get(
        &self,
        id: ProposalId,
        eligible: &dyn Fn(&ProposalGuard) -> Result<bool, ServiceError>,
    ) -> Result<Option<ProposalView>, ServiceError> {
        let Some(row) = self.repository.find_by_id(id)? else {
            return Ok(None);
        };
        if !eligible(&to_guard(&row))? {
            return Ok(None);
        }
        let target = RootedPath {
            root: row.root.clone(),
            path: row.target_path.clone(),
        };
        let base_drifted = self.base_drifted(
            row.status,
            row.operation,
            row.page_id,
            &target,
            row.base_hash.as_deref(),
        )?;
        Ok(Some(ProposalView { row, base_drifted }))
    }

    fn new_pending(
        &self,
        operation: ProposalOperation,
        page_id: PageId,
        target: RootedPath,
        base_hash: Option<String>,
        diff_artifact: String,
        change: ProposedChange,
    ) -> ProposalRow {
        ProposalRow {
            id: self.proposal_id_provider.next(),
            operation,
            page_id: Some(page_id),
            root: target.root,
            base_hash,
            target_path: target.path,
            proposed_content: change.proposed_content,
            rationale: change.rationale,
            diff_artifact,
            status: ProposalStatus::Pending,
            author_issuer: change.author.issuer,
            author_external_id: change.author.external_id,
            author_label: change.author.label,
            approver_issuer: None,
            approver_external_id: None,
            decision_comment: None,
            created_at: self.clock.now(),
            decided_at: None,
            applied_commit: None,
            status_reason: None,
        }
    }

    /// The LIVE drift flag, derived per row at read time, NEVER stored (NON-AUTHORITATIVE triage). Only an ACTIONABLE row
    /// carries it: a PENDING or CONFLICTED proposal can still be applied or rebased against the live base, so drift is
    /// meaningful. A TERMINAL row (APPLIED, REJECTED, FAILED, and the transient APPLYING) is decided; deriving drift
    /// against a live base would be misleading (an APPLIED row's base ALWAYS "differs" after the apply), so it is fixed to
    /// `false`. For an actionable row:
    ///  - EDIT: the live current hash differs from the stored `base_hash`, OR the target was deleted since propose (no
    ///    current bytes IS drift; do NOT diff against empty here);
    ///  - CREATE: a content file now occupies `target_path` (the file-path collision, pages and assets).
    ///
    /// A `RootDown` read answers `true`, EXPLICITLY, and it must NOT fail: `list` and `get` render the review queue, and
    /// an unavailable root's rows are exactly the ones an operator most needs to see - failing would take the whole queue
    /// down for them. The consequence is named rather than hidden: such a row reads `base_drifted = true`, which under the
    /// existing rule (an unreadable base IS drift) is the honest "not applyable right now". It is an explicitly
    /// NON-AUTHORITATIVE triage datum, and the reviewer sees the real reason directly, because the row carries its `root`
    /// and the tree and health say whether that root is serving.
    // hazard 11: a failing base read is not one of those classified arms: Kotlin lets the reader's exception out
    // (IndexProposalBaseReader.kt:48), and so does the `?` here.
    fn base_drifted(
        &self,
        status: ProposalStatus,
        operation: ProposalOperation,
        page_id: Option<PageId>,
        target: &RootedPath,
        base_hash: Option<&str>,
    ) -> Result<bool, ServiceError> {
        if status != ProposalStatus::Pending && status != ProposalStatus::Conflicted {
            return Ok(false);
        }
        Ok(match operation {
            // Resolved in the row's own root (`target.root`): drift is the reviewer's "is this still applyable" signal,
            // so it must report on the file the apply will actually touch, never on a stranger that happens to hold the
            // id today.
            ProposalOperation::Edit => {
                match page_id.and_then(|id| self.base_reader.path_of(&target.root, id)) {
                    None => true,
                    Some(path) => match self.base_reader.current_bytes(&path)? {
                        ContentRead::Bytes(bytes) => {
                            base_hash != Some(self.citations.content_hash(&bytes).as_str())
                        }
                        // An unreadable base IS drift, whichever way it is unreadable - and NEITHER may fail here. The
                        // whole review queue renders through this, and the rows an operator most needs to see during an
                        // outage are precisely the ones a failure would take the page down for. It is an explicitly
                        // NON-AUTHORITATIVE triage flag: "not applyable right now", which is exactly true of both.
                        ContentRead::RootDown | ContentRead::AbsenceUnknown => true,
                        ContentRead::ConfirmedAbsent => true,
                    },
                }
            }
            ProposalOperation::Create => self.base_reader.occupied(target),
        })
    }
}

/// A panic payload as text: the `panic!` message when it is one.
fn panic_text(payload: &(dyn Any + Send)) -> &str {
    super::support::panic_text(payload, "a panic with a non-text payload")
}

/// A deterministic, non-routable synthetic git email for an issuer and externalId pair. Git requires an email, and
/// there is no real one for an agent token or a proxy subject. The pinned form `<externalId>@<issuer>.plainbase.local`
/// lets the git-attribution test assert it. The builtin human externalId is the GENERATED user id, not the username.
pub fn synthetic_email(issuer: &str, external_id: &str) -> String {
    format!("{external_id}@{issuer}.plainbase.local")
}

/// The content-write seam the apply drives: the FACADE binds it, branching on `row.operation`. An EDIT goes to the
/// guarded mutating save (which mints the real `EditGrant`, audits, resolves the page's CURRENT path by page id and
/// drives the write pipeline's `write`); a CREATE goes to the guarded mutating create under the proposal-apply write
/// origin (which mints the `CreateGrant` and drives the write pipeline's `create`, bypassing the agent glob gate).
/// Domain-side so [`ProposalService`] stays framework-free.
// hazard 11: Kotlin's binding throws what the guarded facade throws (a denial, a downed root, an unverified absence)
// and the `error()` arms of its outcome bridge (GuardedProposalFacade.kt:367-370, :381-384). `ProposalService::apply`
// contains every one of them: it recovers the APPLYING row, then passes the failure on.
pub trait ProposalContentWriter: Send + Sync {
    fn write(
        &self,
        row: &ProposalRow,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<WriteOutcome, ServiceError>;
}

/// Kotlin declares this seam a `fun interface`, so a closure can stand in for a writer.
impl<F> ProposalContentWriter for F
where
    F: Fn(&ProposalRow, &CommitIdentity, &CommitIdentity) -> Result<WriteOutcome, ServiceError>
        + Send
        + Sync,
{
    fn write(
        &self,
        row: &ProposalRow,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<WriteOutcome, ServiceError> {
        self(row, author, committer)
    }
}

/// The snapshotted proposer attribution (issuer, external id, display label), resolved at propose time.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProposalAuthor {
    pub issuer: String,
    pub external_id: String,
    pub label: String,
}

/// The deciding principal's snapshot for a reject or approve (issuer and external id, plus the display label for the
/// git committer).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProposalApprover {
    pub issuer: String,
    pub external_id: String,
    pub label: String,
}

/// What a propose stores besides its target: the proposed bytes, the rationale and the snapshotted author.
///
/// Rust-only. Kotlin passes these three as separate parameters of `proposeEdit`, `proposeCreate` and the private
/// `newPending`; grouping them keeps `propose_edit` and `new_pending` within clippy's argument limit, and
/// `propose_create` takes the same group. Nothing else changes: each field lands on the stored row as it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProposedChange {
    pub proposed_content: Vec<u8>,
    pub rationale: String,
    pub author: ProposalAuthor,
}

/// The outcome of a propose. `Created` carries the minted id and the stored stable diff; `StaleBase` and the two
/// invalid outcomes persisted nothing.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ProposeOutcome {
    Created {
        id: ProposalId,
        unified_diff: String,
    },

    /// An edit's claimed `base_hash` no longer matches the live content, or the target page was deleted (400
    /// `stale_base`).
    StaleBase,

    /// A semantic malformed request carrying its accurate 400 `invalid_propose_request` explanation.
    InvalidRequest { message: String },

    /// A create blob the server could not materialize an id into (a frontmatter patcher refusal, or an agent-supplied id)
    /// (400 `invalid_create_content`).
    InvalidCreateContent { message: String },
}

/// The durable row facts the facade needs for pre-claim and content-scope guards.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProposalGuard {
    pub root: RootName,
    pub status: ProposalStatus,
    pub target_path: TreePath,
    pub operation: ProposalOperation,
    pub page_id: Option<PageId>,
}

fn to_guard(row: &ProposalRow) -> ProposalGuard {
    ProposalGuard {
        root: row.root.clone(),
        status: row.status,
        target_path: row.target_path.clone(),
        operation: row.operation,
        page_id: row.page_id,
    }
}

fn to_summary_guard(row: &ProposalSummaryRow) -> ProposalGuard {
    ProposalGuard {
        root: row.root.clone(),
        status: row.status,
        target_path: row.target_path.clone(),
        operation: row.operation,
        page_id: row.page_id,
    }
}

/// The outcome of an apply (the wire contract maps these).
// Kotlin's data-class variants compare their `view` by identity (ProposalView is a plain class), so no equality is
// derived here or on `ProposalView`.
pub enum ApplyOutcome {
    Applied {
        view: ProposalView,
        new_hash: String,
        commit: Option<String>,
        reindex_deferred: bool,
    },

    Conflicted {
        view: ProposalView,
        current_hash: Option<String>,
        current_path: Option<TreePath>,
    },

    Failed {
        view: ProposalView,
        reason: String,
    },

    /// The row was not PENDING (already terminal or in flight): the double-approve loser.
    NotPending,

    NotFound,
}

impl std::fmt::Debug for ApplyOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Applied {
                view,
                reindex_deferred,
                ..
            } => f
                .debug_struct("Applied")
                .field("view", view)
                .field("reindex_deferred", reindex_deferred)
                .finish_non_exhaustive(),
            Self::Conflicted {
                view, current_path, ..
            } => f
                .debug_struct("Conflicted")
                .field("view", view)
                .field("current_path", current_path)
                .finish_non_exhaustive(),
            Self::Failed { view, .. } => f
                .debug_struct("Failed")
                .field("view", view)
                .finish_non_exhaustive(),
            Self::NotPending => f.write_str("NotPending"),
            Self::NotFound => f.write_str("NotFound"),
        }
    }
}

/// The outcome of a rebase (edits only).
// `Rebased` boxes its view, as does `RejectOutcome::Rejected`: it is the one variant with a payload, hundreds of bytes
// larger than the rest (clippy `large_enum_variant`). Kotlin holds the view by reference anyway.
#[derive(Debug)]
pub enum RebaseOutcome {
    Rebased {
        view: Box<ProposalView>,
    },

    /// Not in CONFLICTED state (already pending or terminal): an idempotent miss.
    NotConflicted,

    /// The target page was deleted: the row is stamped terminal FAILED (`rebase_target_gone`).
    Gone,

    NotFound,
}

/// The outcome of a reject (the wire contract maps these).
#[derive(Debug)]
pub enum RejectOutcome {
    Rejected { view: Box<ProposalView> },

    NotPending,

    NotFound,
}

/// A full proposal row plus its LIVE-derived (never stored) `base_drifted` flag: the `get_change` and reject body.
#[derive(Debug)]
pub struct ProposalView {
    pub row: ProposalRow,
    pub base_drifted: bool,
}

/// A proposal summary plus its LIVE-derived `base_drifted` flag: a `list_changes` element.
#[derive(Debug)]
pub struct ProposalSummaryView {
    pub row: ProposalSummaryRow,
    pub base_drifted: bool,
}

#[cfg(test)]
mod tests {
    //! ProposalServiceTest.kt: the lifecycle and diff logic over a fake base reader, an in-memory repository and a fixed
    //! clock. It exercises base-hash validation (both branches), the page-id path resolve and mismatch, the create base,
    //! the stored-diff freeze (the stored diff survives convergence), and the LIVE `base_drifted`.

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    use indexmap::{IndexMap, IndexSet};
    use time::OffsetDateTime;

    use super::*;
    use crate::model::Conflict;
    use crate::principal::{approve_grant_for_tests, create_grant_for_tests, grant_for_tests};
    use crate::repository::StoreError;
    use crate::service::RootStoreError;

    const OLD: &[u8] = b"# Old\n";
    const PROPOSED: &[u8] = b"# New\n";

    struct FixedClock;

    impl kt::Clock for FixedClock {
        fn now(&self) -> OffsetDateTime {
            OffsetDateTime::from_unix_timestamp_nanos(1_700_000_000_000 * 1_000_000).unwrap()
        }
    }

    fn author() -> ProposalAuthor {
        ProposalAuthor {
            issuer: "agent".to_owned(),
            external_id: "pb_a".to_owned(),
            label: "ci-bot".to_owned(),
        }
    }

    fn approver() -> ProposalApprover {
        ProposalApprover {
            issuer: "builtin".to_owned(),
            external_id: "alice".to_owned(),
            label: "Alice Admin".to_owned(),
        }
    }

    fn page_id() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap()
    }

    fn create_page_id() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b").unwrap()
    }

    fn path() -> TreePath {
        TreePath::require("guides/deploy.md").unwrap()
    }

    fn tree(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    /// Main-rooted, since every fixture here is main's.
    fn rooted(path: TreePath) -> RootedPath {
        RootedPath {
            root: RootName::PRIMARY,
            path,
        }
    }

    fn hash(bytes: &[u8]) -> String {
        CitationFactory.content_hash(bytes)
    }

    fn change(content: &[u8]) -> ProposedChange {
        ProposedChange {
            proposed_content: content.to_vec(),
            rationale: "r".to_owned(),
            author: author(),
        }
    }

    /// TestProposalIdProvider.kt: `01900000-0000-7000-9000-%012d`, counting from 1 for each new provider.
    fn test_proposal_id_provider() -> Arc<dyn ProposalIdProvider> {
        let counter = AtomicU32::new(1);
        Arc::new(move || {
            let n = counter.fetch_add(1, Ordering::SeqCst);
            ProposalId::require(&format!("01900000-0000-7000-9000-{n:012}")).unwrap()
        })
    }

    /// FakeReader's mutable maps; a `None` failure answers every read as scripted.
    #[derive(Default)]
    struct ReaderState {
        path_by_id: IndexMap<PageId, TreePath>,
        bytes_by_path: IndexMap<TreePath, Vec<u8>>,
        occupied_paths: IndexSet<TreePath>,
        /// Paths whose ROOT is not serving: the arm that must never drive a durable rewrite (ADR-0011 D5).
        root_down_paths: IndexSet<TreePath>,
        /// Paths whose bytes are missing while the durable index STILL BINDS the page: the root is healthy, the page is
        /// in LIMBO, and its absence is unproven. The arm that must never become `StaleBase` or `rebase_target_gone` -
        /// both of those are assertions that the page is GONE, and nothing here has established that. A path NOT in
        /// this set and absent from `bytes_by_path` is a real, index-confirmed absence.
        unverified_paths: IndexSet<TreePath>,
        /// Rust-only: every read fails with an `Io` of this text.
        failing_reads: Option<String>,
    }

    /// A base reader double - LEGITIMATE here, and worth saying why: the SUBJECT of these tests is what
    /// `ProposalService` DOES with a classified read, so the reader is the service's COLLABORATOR, not the code under
    /// test. (A test pinning the STORE's own classification would have to run against a real store.) Its maps stay
    /// TreePath-keyed - every root here is main - so the rooted port is an implementation detail of the double rather
    /// than noise in every fixture. The state sits behind a `Mutex` so a test, or a writer, can change it mid-test.
    #[derive(Default)]
    struct FakeReader {
        state: Mutex<ReaderState>,
    }

    impl FakeReader {
        fn update(&self, change: impl FnOnce(&mut ReaderState)) {
            change(&mut self.state.lock().unwrap());
        }
    }

    impl ProposalBaseReader for FakeReader {
        // Root-scoped like the real reader: a page lives in main here, so a lookup under any OTHER root answers None -
        // which is what makes the cross-root tests assert something rather than accidentally pass.
        fn path_of(&self, root: &RootName, page_id: PageId) -> Option<RootedPath> {
            let state = self.state.lock().unwrap();
            state
                .path_by_id
                .get(&page_id)
                .filter(|_| *root == RootName::PRIMARY)
                .map(|path| rooted(path.clone()))
        }

        fn current_bytes(&self, target: &RootedPath) -> Result<ContentRead, RootStoreError> {
            let state = self.state.lock().unwrap();
            if let Some(message) = &state.failing_reads {
                return Err(RootStoreError::Io(std::io::Error::other(message.clone())));
            }
            Ok(if state.root_down_paths.contains(&target.path) {
                ContentRead::RootDown
            } else if state.unverified_paths.contains(&target.path) {
                ContentRead::AbsenceUnknown
            } else {
                state
                    .bytes_by_path
                    .get(&target.path)
                    .map_or(ContentRead::ConfirmedAbsent, |bytes| {
                        ContentRead::Bytes(bytes.clone())
                    })
            })
        }

        fn occupied(&self, target: &RootedPath) -> bool {
            self.state
                .lock()
                .unwrap()
                .occupied_paths
                .contains(&target.path)
        }
    }

    /// `FakeReader(pathById = mapOf(pageId to path), bytesByPath = mapOf(path to bytes))`.
    fn edit_reader(bytes: &[u8]) -> Arc<FakeReader> {
        let reader = Arc::new(FakeReader::default());
        reader.update(|state| {
            state.path_by_id.insert(page_id(), path());
            state.bytes_by_path.insert(path(), bytes.to_vec());
        });
        reader
    }

    /// Kotlin's `replace` starting point: `ProposalRow` derives nothing, so a copy is built field by field.
    fn copy(row: &ProposalRow) -> ProposalRow {
        ProposalRow {
            id: row.id,
            operation: row.operation,
            page_id: row.page_id,
            root: row.root.clone(),
            base_hash: row.base_hash.clone(),
            target_path: row.target_path.clone(),
            proposed_content: row.proposed_content.clone(),
            rationale: row.rationale.clone(),
            diff_artifact: row.diff_artifact.clone(),
            status: row.status,
            author_issuer: row.author_issuer.clone(),
            author_external_id: row.author_external_id.clone(),
            author_label: row.author_label.clone(),
            approver_issuer: row.approver_issuer.clone(),
            approver_external_id: row.approver_external_id.clone(),
            decision_comment: row.decision_comment.clone(),
            created_at: row.created_at,
            decided_at: row.decided_at,
            applied_commit: row.applied_commit.clone(),
            status_reason: row.status_reason.clone(),
        }
    }

    /// A trivial in-memory repository capturing inserts and the status CASes (no SQLite needed). A list with first-match
    /// lookups, as Kotlin's: two rows may share an id (each new id provider restarts its count), and a map would let the
    /// second overwrite the first.
    // Kotlin's `claimApplyingCalls` counter is never read by a test, so it is not ported.
    #[derive(Default)]
    struct MemRepo {
        rows: Mutex<Vec<ProposalRow>>,
        delete_after_status: Mutex<Option<ProposalStatus>>,
    }

    impl MemRepo {
        /// Changes, in place, the first row with `id` whose status is `from`: the conditional UPDATE.
        fn cas(
            &self,
            id: ProposalId,
            from: ProposalStatus,
            mutate: impl FnOnce(&mut ProposalRow),
        ) -> Result<bool, StoreError> {
            let mut rows = self.rows.lock().unwrap();
            let updated = match rows
                .iter_mut()
                .find(|row| row.id == id && row.status == from)
            {
                Some(row) => {
                    mutate(row);
                    if *self.delete_after_status.lock().unwrap() == Some(row.status) {
                        rows.retain(|row| row.id != id);
                    }
                    true
                }
                None => false,
            };
            Ok(updated)
        }

        /// Kotlin's `findById(id)!!`.
        fn row(&self, id: ProposalId) -> ProposalRow {
            self.find_by_id(id).unwrap().expect("the row exists")
        }

        fn len(&self) -> usize {
            self.rows.lock().unwrap().len()
        }
    }

    impl ProposalRepository for MemRepo {
        fn insert(&self, row: ProposalRow) -> Result<(), StoreError> {
            self.rows.lock().unwrap().push(row);
            Ok(())
        }

        fn find_by_id(&self, id: ProposalId) -> Result<Option<ProposalRow>, StoreError> {
            Ok(self
                .rows
                .lock()
                .unwrap()
                .iter()
                .find(|row| row.id == id)
                .map(copy))
        }

        fn all(&self) -> Result<Vec<ProposalSummaryRow>, StoreError> {
            let rows = self.rows.lock().unwrap();
            let mut newest_first: Vec<&ProposalRow> = rows.iter().collect();
            // Kotlin `sortedByDescending` is stable, as `sort_by_key` is.
            newest_first.sort_by_key(|row| std::cmp::Reverse(row.created_at));
            Ok(newest_first
                .into_iter()
                .map(|row| ProposalSummaryRow {
                    id: row.id,
                    operation: row.operation,
                    page_id: row.page_id,
                    target_path: row.target_path.clone(),
                    root: row.root.clone(),
                    base_hash: row.base_hash.clone(),
                    status: row.status,
                    rationale: row.rationale.clone(),
                    author_issuer: row.author_issuer.clone(),
                    author_external_id: row.author_external_id.clone(),
                    author_label: row.author_label.clone(),
                    approver_issuer: row.approver_issuer.clone(),
                    approver_external_id: row.approver_external_id.clone(),
                    decision_comment: row.decision_comment.clone(),
                    created_at: row.created_at,
                    decided_at: row.decided_at,
                })
                .collect())
        }

        fn reject(
            &self,
            id: ProposalId,
            approver_issuer: &str,
            approver_external_id: &str,
            comment: Option<&str>,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            self.cas(id, ProposalStatus::Pending, |row| {
                row.status = ProposalStatus::Rejected;
                row.approver_issuer = Some(approver_issuer.to_owned());
                row.approver_external_id = Some(approver_external_id.to_owned());
                row.decision_comment = comment.map(str::to_owned);
                row.decided_at = Some(at);
            })
        }

        fn claim_applying(&self, id: ProposalId) -> Result<bool, StoreError> {
            self.cas(id, ProposalStatus::Pending, |row| {
                row.status = ProposalStatus::Applying
            })
        }

        fn reconcile_applying_to_pending(&self) -> Result<i32, StoreError> {
            Ok(0)
        }

        fn mark_applied(
            &self,
            id: ProposalId,
            applied_commit: Option<&str>,
            status_reason: Option<&str>,
            approver_issuer: Option<&str>,
            approver_external_id: Option<&str>,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            self.cas(id, ProposalStatus::Applying, |row| {
                row.status = ProposalStatus::Applied;
                row.approver_issuer = approver_issuer.map(str::to_owned);
                row.approver_external_id = approver_external_id.map(str::to_owned);
                row.decided_at = Some(at);
                row.applied_commit = applied_commit.map(str::to_owned);
                row.status_reason = status_reason.map(str::to_owned);
            })
        }

        fn mark_conflicted(
            &self,
            id: ProposalId,
            status_reason: Option<&str>,
            approver_issuer: Option<&str>,
            approver_external_id: Option<&str>,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            self.cas(id, ProposalStatus::Applying, |row| {
                row.status = ProposalStatus::Conflicted;
                row.approver_issuer = approver_issuer.map(str::to_owned);
                row.approver_external_id = approver_external_id.map(str::to_owned);
                row.decided_at = Some(at);
                row.status_reason = status_reason.map(str::to_owned);
            })
        }

        fn mark_failed(
            &self,
            id: ProposalId,
            status_reason: &str,
            approver_issuer: Option<&str>,
            approver_external_id: Option<&str>,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            self.cas(id, ProposalStatus::Applying, |row| {
                row.status = ProposalStatus::Failed;
                row.approver_issuer = approver_issuer.map(str::to_owned);
                row.approver_external_id = approver_external_id.map(str::to_owned);
                row.decided_at = Some(at);
                row.status_reason = Some(status_reason.to_owned());
            })
        }

        fn fail_conflicted(
            &self,
            id: ProposalId,
            status_reason: &str,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            self.cas(id, ProposalStatus::Conflicted, |row| {
                row.status = ProposalStatus::Failed;
                row.decided_at = Some(at);
                row.status_reason = Some(status_reason.to_owned());
            })
        }

        fn rebase_to_pending(
            &self,
            id: ProposalId,
            base_hash: &str,
            diff_artifact: &str,
            target_path: &TreePath,
        ) -> Result<bool, StoreError> {
            self.cas(id, ProposalStatus::Conflicted, |row| {
                // Mirrors the prod query: a rebased-back-to-PENDING row re-pins target_path (the page may have MOVED)
                // and clears the decision metadata mark_conflicted stamped (approver, decided_at), so it is
                // contract-identical to a fresh PENDING row.
                row.status = ProposalStatus::Pending;
                row.base_hash = Some(base_hash.to_owned());
                row.diff_artifact = diff_artifact.to_owned();
                row.target_path = target_path.clone();
                row.status_reason = None;
                row.approver_issuer = None;
                row.approver_external_id = None;
                row.decided_at = None;
            })
        }

        fn mark_pending_from_applying(&self, id: ProposalId) -> Result<bool, StoreError> {
            self.cas(id, ProposalStatus::Applying, |row| {
                row.status = ProposalStatus::Pending
            })
        }

        fn all_applying(&self) -> Result<Vec<ProposalRow>, StoreError> {
            Ok(self
                .rows
                .lock()
                .unwrap()
                .iter()
                .filter(|row| row.status == ProposalStatus::Applying)
                .map(copy)
                .collect())
        }
    }

    /// Which compare-and-set a [`ScriptedRepo`] loses or fails.
    enum Fault {
        /// A concurrent rebase or terminal transition won the row first (ProposalServiceTest's Gone race).
        LoseFailConflicted,
        /// Rust-only: the live apply's terminal stamp affects no row.
        LoseMarkApplied,
        /// Rust-only: the live apply's terminal stamp fails in the store with this text.
        FailMarkApplied(String),
    }

    /// Kotlin's `object : ProposalRepository by backing` with one override: every method delegates to `backing`
    /// except the one `fault` scripts.
    struct ScriptedRepo {
        backing: Arc<MemRepo>,
        fault: Fault,
    }

    impl ProposalRepository for ScriptedRepo {
        fn insert(&self, row: ProposalRow) -> Result<(), StoreError> {
            self.backing.insert(row)
        }

        fn find_by_id(&self, id: ProposalId) -> Result<Option<ProposalRow>, StoreError> {
            self.backing.find_by_id(id)
        }

        fn all(&self) -> Result<Vec<ProposalSummaryRow>, StoreError> {
            self.backing.all()
        }

        fn reject(
            &self,
            id: ProposalId,
            approver_issuer: &str,
            approver_external_id: &str,
            comment: Option<&str>,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            self.backing
                .reject(id, approver_issuer, approver_external_id, comment, at)
        }

        fn claim_applying(&self, id: ProposalId) -> Result<bool, StoreError> {
            self.backing.claim_applying(id)
        }

        fn reconcile_applying_to_pending(&self) -> Result<i32, StoreError> {
            self.backing.reconcile_applying_to_pending()
        }

        fn mark_applied(
            &self,
            id: ProposalId,
            applied_commit: Option<&str>,
            status_reason: Option<&str>,
            approver_issuer: Option<&str>,
            approver_external_id: Option<&str>,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            match &self.fault {
                Fault::LoseMarkApplied => Ok(false),
                Fault::FailMarkApplied(message) => Err(StoreError::new(message.clone())),
                Fault::LoseFailConflicted => self.backing.mark_applied(
                    id,
                    applied_commit,
                    status_reason,
                    approver_issuer,
                    approver_external_id,
                    at,
                ),
            }
        }

        fn mark_conflicted(
            &self,
            id: ProposalId,
            status_reason: Option<&str>,
            approver_issuer: Option<&str>,
            approver_external_id: Option<&str>,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            self.backing.mark_conflicted(
                id,
                status_reason,
                approver_issuer,
                approver_external_id,
                at,
            )
        }

        fn mark_failed(
            &self,
            id: ProposalId,
            status_reason: &str,
            approver_issuer: Option<&str>,
            approver_external_id: Option<&str>,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            self.backing
                .mark_failed(id, status_reason, approver_issuer, approver_external_id, at)
        }

        fn fail_conflicted(
            &self,
            id: ProposalId,
            status_reason: &str,
            at: OffsetDateTime,
        ) -> Result<bool, StoreError> {
            match self.fault {
                Fault::LoseFailConflicted => Ok(false),
                _ => self.backing.fail_conflicted(id, status_reason, at),
            }
        }

        fn rebase_to_pending(
            &self,
            id: ProposalId,
            base_hash: &str,
            diff_artifact: &str,
            target_path: &TreePath,
        ) -> Result<bool, StoreError> {
            self.backing
                .rebase_to_pending(id, base_hash, diff_artifact, target_path)
        }

        fn mark_pending_from_applying(&self, id: ProposalId) -> Result<bool, StoreError> {
            self.backing.mark_pending_from_applying(id)
        }

        fn all_applying(&self) -> Result<Vec<ProposalRow>, StoreError> {
            self.backing.all_applying()
        }
    }

    fn service_with(
        reader: Arc<FakeReader>,
        repository: Arc<dyn ProposalRepository>,
        root_status: RootStatus,
        proposal_eligibility: ProposalEligibility,
    ) -> ProposalService {
        ProposalService::new(
            repository,
            CitationFactory,
            reader,
            test_proposal_id_provider(),
            Arc::new(FixedClock),
            Box::new(move |_| root_status),
            proposal_eligibility,
        )
    }

    /// `ProposalService(repo, citations, reader, TestProposalIdProvider(), clock)`: every root serves and every row is
    /// eligible, the Kotlin defaults.
    fn service(reader: &Arc<FakeReader>, repo: &Arc<MemRepo>) -> ProposalService {
        service_with(
            reader.clone(),
            repo.clone(),
            RootStatus::Available,
            Box::new(|_| Ok(true)),
        )
    }

    /// Kotlin's `editService()`: the edit reader over `# Old` and an empty repository.
    fn edit_service() -> (ProposalService, Arc<FakeReader>, Arc<MemRepo>) {
        let reader = edit_reader(OLD);
        let repo = Arc::new(MemRepo::default());
        (service(&reader, &repo), reader, repo)
    }

    fn all(_: &ProposalGuard) -> Result<bool, ServiceError> {
        Ok(true)
    }

    fn created_id(outcome: ProposeOutcome) -> ProposalId {
        match outcome {
            ProposeOutcome::Created { id, .. } => id,
            other => panic!("expected Created, got {other:?}"),
        }
    }

    fn failure<T>(result: Result<T, ServiceError>) -> ServiceError {
        match result {
            Ok(_) => panic!("expected an Err"),
            Err(failure) => failure,
        }
    }

    fn pending_edit(svc: &ProposalService) -> ProposalId {
        created_id(
            svc.propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &hash(OLD),
                None,
                change(PROPOSED),
            )
            .unwrap(),
        )
    }

    fn drift_conflict() -> WriteOutcome {
        WriteOutcome::Conflict(Conflict {
            reason: "content_changed".to_owned(),
            current_content: Some("x".to_owned()),
            current_hash: Some(format!("sha256:{}", "b".repeat(64))),
            current_path: Some(path()),
        })
    }

    /// A counting fake writer that returns a fixed outcome and records every invocation.
    struct FakeWriter {
        outcome: WriteOutcome,
        calls: AtomicUsize,
    }

    impl FakeWriter {
        fn new(outcome: WriteOutcome) -> FakeWriter {
            FakeWriter {
                outcome,
                calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl ProposalContentWriter for FakeWriter {
        fn write(
            &self,
            _: &ProposalRow,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<WriteOutcome, ServiceError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.outcome.clone())
        }
    }

    fn written(new_hash: &str, commit: &str) -> WriteOutcome {
        WriteOutcome::Written {
            new_hash: new_hash.to_owned(),
            commit: Some(commit.to_owned()),
        }
    }

    /// A writer that FAILS: the abnormal path (an audit, store or index failure), NOT a normal `WriteOutcome`. Kotlin's
    /// throws `error("boom: ...")`; the facade binding's failures are `ServiceError`s here, so this returns one.
    struct ThrowingWriter {
        calls: AtomicUsize,
    }

    impl ProposalContentWriter for ThrowingWriter {
        fn write(
            &self,
            _: &ProposalRow,
            _: &CommitIdentity,
            _: &CommitIdentity,
        ) -> Result<WriteOutcome, ServiceError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(ServiceError::Internal(
                "boom: the write path threw post-claim".into(),
            ))
        }
    }

    fn internal_text(failure: ServiceError) -> String {
        match failure {
            ServiceError::Internal(cause) => cause.to_string(),
            other => panic!("expected Internal, got {other:?}"),
        }
    }

    #[test]
    fn reject_returns_internal_when_the_rejected_row_is_deleted() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        *repo.delete_after_status.lock().unwrap() = Some(ProposalStatus::Rejected);
        assert_eq!(
            internal_text(failure(svc.reject(
                &approve_grant_for_tests(),
                id,
                &approver(),
                None
            ))),
            format!("rejected proposal {id} vanished")
        );
        assert!(repo.find_by_id(id).unwrap().is_none());
    }

    #[test]
    fn apply_returns_internal_when_the_claimed_row_is_deleted() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        *repo.delete_after_status.lock().unwrap() = Some(ProposalStatus::Applying);
        assert_eq!(
            internal_text(failure(svc.apply(
                &approve_grant_for_tests(),
                id,
                &approver(),
                &FakeWriter::new(written("hash", "abc"))
            ))),
            format!("claimed proposal {id} vanished")
        );
        assert!(repo.find_by_id(id).unwrap().is_none());
    }

    #[test]
    fn apply_returns_internal_when_the_applied_row_is_deleted() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        *repo.delete_after_status.lock().unwrap() = Some(ProposalStatus::Applied);
        assert_eq!(
            internal_text(failure(svc.apply(
                &approve_grant_for_tests(),
                id,
                &approver(),
                &FakeWriter::new(written("hash", "abc"))
            ))),
            format!("applied proposal {id} vanished")
        );
        assert!(repo.find_by_id(id).unwrap().is_none());
    }

    #[test]
    fn rebase_returns_internal_when_the_rebased_row_is_deleted() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(drift_conflict()),
        )
        .unwrap();
        *repo.delete_after_status.lock().unwrap() = Some(ProposalStatus::Pending);
        assert_eq!(
            internal_text(failure(svc.rebase(&approve_grant_for_tests(), id))),
            format!("rebased proposal {id} vanished")
        );
        assert!(repo.find_by_id(id).unwrap().is_none());
    }

    #[test]
    fn rebase_returns_internal_when_the_stored_page_id_is_missing() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        {
            let mut rows = repo.rows.lock().unwrap();
            rows[0].status = ProposalStatus::Conflicted;
            rows[0].page_id = None;
        }
        assert_eq!(
            internal_text(failure(svc.rebase(&approve_grant_for_tests(), id))),
            format!("CONFLICTED proposal {id} must be an edit with a non-null page_id")
        );
        assert_eq!(repo.row(id).status, ProposalStatus::Conflicted);
    }

    #[test]
    fn reconcile_returns_internal_when_the_stored_page_id_is_missing() {
        let (svc, _, repo) = edit_service();
        let id = insert_applying(&repo, PROPOSED);
        repo.rows.lock().unwrap()[0].page_id = None;
        assert_eq!(
            internal_text(failure(svc.reconcile_applying())),
            format!("APPLYING edit {id} must carry a page_id")
        );
        assert_eq!(repo.row(id).status, ProposalStatus::Applying);
    }

    /// Inserts a fresh PENDING edit row, then claims it APPLYING (a crash mid-apply, no terminal stamp).
    fn insert_applying(repo: &MemRepo, content: &[u8]) -> ProposalId {
        let id = test_proposal_id_provider().next();
        repo.insert(ProposalRow {
            id,
            operation: ProposalOperation::Edit,
            page_id: Some(page_id()),
            root: RootName::PRIMARY,
            base_hash: Some(format!("sha256:{}", "0".repeat(64))),
            target_path: path(),
            proposed_content: content.to_vec(),
            rationale: "r".to_owned(),
            diff_artifact: String::new(),
            status: ProposalStatus::Pending,
            author_issuer: "agent".to_owned(),
            author_external_id: "pb_a".to_owned(),
            author_label: "ci".to_owned(),
            approver_issuer: None,
            approver_external_id: None,
            decision_comment: None,
            created_at: kt::Clock::now(&FixedClock),
            decided_at: None,
            applied_commit: None,
            status_reason: None,
        })
        .unwrap();
        assert!(repo.claim_applying(id).unwrap());
        id
    }

    fn insert_applying_create(repo: &MemRepo, target_path: TreePath, content: &[u8]) -> ProposalId {
        let id = test_proposal_id_provider().next();
        repo.insert(ProposalRow {
            // A CREATE APPLYING row carries a page_id (minted at propose time) but NO base_hash.
            id,
            operation: ProposalOperation::Create,
            page_id: Some(create_page_id()),
            root: RootName::PRIMARY,
            base_hash: None,
            target_path,
            proposed_content: content.to_vec(),
            rationale: "r".to_owned(),
            diff_artifact: String::new(),
            status: ProposalStatus::Pending,
            author_issuer: "agent".to_owned(),
            author_external_id: "pb_a".to_owned(),
            author_label: "ci".to_owned(),
            approver_issuer: None,
            approver_external_id: None,
            decision_comment: None,
            created_at: kt::Clock::now(&FixedClock),
            decided_at: None,
            applied_commit: None,
            status_reason: None,
        })
        .unwrap();
        assert!(repo.claim_applying(id).unwrap());
        id
    }

    // Not in the Kotlin suite. The template has no branch: an empty part stays empty, and non-ASCII text is copied
    // unchanged.
    #[test]
    fn synthetic_email_is_the_pinned_template_for_empty_and_non_ascii_parts() {
        assert_eq!(synthetic_email("", ""), "@.plainbase.local");
        assert_eq!(
            synthetic_email("builtin", "\u{00E9}"),
            "\u{00E9}@builtin.plainbase.local"
        );
    }

    #[test]
    fn propose_edit_resolves_target_path_from_page_id_and_stores_a_pending_row_with_a_computed_diff()
     {
        let current = OLD;
        let reader = edit_reader(current);
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let outcome = svc
            .propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &hash(current),
                None,
                change(b"# New\n"),
            )
            .unwrap();
        let ProposeOutcome::Created { unified_diff, .. } = outcome else {
            panic!("expected Created, got {outcome:?}");
        };
        let rows = repo.rows.lock().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.status, ProposalStatus::Pending);
        // resolved from page_id, not a client value
        assert_eq!(row.target_path, path());
        assert_eq!(row.operation, ProposalOperation::Edit);
        assert!(!unified_diff.is_empty());
    }

    #[test]
    fn an_edit_base_hash_mismatch_is_stale_base_and_persists_nothing_hole_2_mismatch_branch() {
        let reader = edit_reader(OLD);
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let outcome = svc
            .propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &format!("sha256:{}", "0".repeat(64)),
                None,
                change(b"# New\n"),
            )
            .unwrap();
        assert_eq!(outcome, ProposeOutcome::StaleBase);
        assert_eq!(repo.len(), 0);
    }

    #[test]
    fn an_edit_whose_page_id_resolves_to_no_published_page_is_stale_base_nothing_inserted_target_missing_branch()
     {
        let reader = Arc::new(FakeReader::default());
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        assert_eq!(
            svc.propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &format!("sha256:{}", "0".repeat(64)),
                None,
                change(b"x"),
            )
            .unwrap(),
            ProposeOutcome::StaleBase
        );
        assert_eq!(repo.len(), 0);
    }

    #[test]
    fn an_edit_whose_current_bytes_is_null_target_deleted_is_stale_base_nothing_inserted() {
        let reader = Arc::new(FakeReader::default());
        reader.update(|state| {
            state.path_by_id.insert(page_id(), path());
        });
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        assert_eq!(
            svc.propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &format!("sha256:{}", "0".repeat(64)),
                None,
                change(b"x"),
            )
            .unwrap(),
            ProposeOutcome::StaleBase
        );
        assert_eq!(repo.len(), 0);
    }

    #[test]
    fn a_client_target_path_disagreeing_with_the_resolved_path_is_invalid_request_c3() {
        let reader = edit_reader(OLD);
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let other = tree("other.md");
        let outcome = svc
            .propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &hash(OLD),
                Some(&other),
                change(b"# New\n"),
            )
            .unwrap();
        assert_eq!(
            outcome,
            ProposeOutcome::InvalidRequest {
                message: "target_path disagrees with the page_id-resolved path; the server resolves the path from page_id."
                    .to_owned(),
            }
        );
        assert_eq!(repo.len(), 0);
    }

    #[test]
    fn propose_create_stores_the_passed_page_id_the_given_blob_on_the_row_over_an_empty_base_a_pure_store_no_mint_patch()
     {
        let reader = Arc::new(FakeReader::default());
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let target = tree("guides/new.md");
        let blob: &[u8] = b"# Brand New\n";
        let outcome = svc
            .propose_create(
                &create_grant_for_tests(),
                create_page_id(),
                rooted(target.clone()),
                change(blob),
            )
            .unwrap();
        assert!(matches!(outcome, ProposeOutcome::Created { .. }));
        let rows = repo.rows.lock().unwrap();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.operation, ProposalOperation::Create);
        // the pre-minted id is stored verbatim
        assert_eq!(row.page_id, Some(create_page_id()));
        assert_eq!(row.base_hash, None);
        assert_eq!(row.target_path, target);
        // the bytes are stored exactly as given (no patch here)
        assert_eq!(row.proposed_content, blob);
    }

    #[test]
    fn the_stored_diff_survives_the_live_page_converging_on_the_proposed_content_0_13_i_freeze() {
        let reader = edit_reader(OLD);
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let outcome = svc
            .propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &hash(OLD),
                None,
                change(PROPOSED),
            )
            .unwrap();
        let ProposeOutcome::Created { id, unified_diff } = outcome else {
            panic!("expected Created, got {outcome:?}");
        };
        // The live content now EQUALS the proposed content.
        reader.update(|state| state.bytes_by_path = IndexMap::from([(path(), PROPOSED.to_vec())]));
        let view = svc.get(id, &all).unwrap().unwrap();
        // The STORED diff is still the non-empty base->proposed diff, NOT recomputed-empty.
        assert!(!view.row.diff_artifact.is_empty());
        assert_eq!(view.row.diff_artifact, unified_diff);
    }

    #[test]
    fn base_drifted_a_create_flips_to_true_when_a_content_file_occupies_the_target_hole_1() {
        let target = tree("guides/new.md");
        let reader = Arc::new(FakeReader::default());
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let id = created_id(
            svc.propose_create(
                &create_grant_for_tests(),
                create_page_id(),
                rooted(target.clone()),
                change(b"# X\n"),
            )
            .unwrap(),
        );
        assert!(!svc.get(id, &all).unwrap().unwrap().base_drifted);
        reader.update(|state| state.occupied_paths = IndexSet::from([target]));
        assert!(svc.get(id, &all).unwrap().unwrap().base_drifted);
    }

    #[test]
    fn base_drifted_an_edit_is_true_when_the_live_hash_no_longer_matches_the_stored_base_hash() {
        let (svc, reader, _) = edit_service();
        let id = created_id(
            svc.propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &hash(OLD),
                None,
                change(b"# New\n"),
            )
            .unwrap(),
        );
        assert!(!svc.get(id, &all).unwrap().unwrap().base_drifted);
        reader.update(|state| {
            state.bytes_by_path = IndexMap::from([(path(), b"# Changed underneath\n".to_vec())])
        });
        assert!(svc.get(id, &all).unwrap().unwrap().base_drifted);
    }

    #[test]
    fn reject_of_a_pending_returns_rejected_a_second_reject_is_not_pending_an_unknown_id_is_not_found()
     {
        let (svc, _, _) = edit_service();
        let id = created_id(
            svc.propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &hash(OLD),
                None,
                change(b"# New\n"),
            )
            .unwrap(),
        );
        let rejected = svc
            .reject(&approve_grant_for_tests(), id, &approver(), Some("nope"))
            .unwrap();
        let RejectOutcome::Rejected { view } = rejected else {
            panic!("expected Rejected");
        };
        assert_eq!(view.row.status, ProposalStatus::Rejected);
        assert!(matches!(
            svc.reject(&approve_grant_for_tests(), id, &approver(), None)
                .unwrap(),
            RejectOutcome::NotPending
        ));
        assert!(matches!(
            svc.reject(
                &approve_grant_for_tests(),
                ProposalId::require("01900000-0000-7000-9000-000000000099").unwrap(),
                &approver(),
                None,
            )
            .unwrap(),
            RejectOutcome::NotFound
        ));
    }

    // ---- apply ----

    #[test]
    fn apply_written_applied_the_row_is_applied_with_the_commit() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = FakeWriter::new(written(&format!("sha256:{}", "a".repeat(64)), "abc"));
        let outcome = svc
            .apply(&approve_grant_for_tests(), id, &approver(), &writer)
            .unwrap();
        let ApplyOutcome::Applied { commit, .. } = outcome else {
            panic!("expected Applied");
        };
        assert_eq!(commit.as_deref(), Some("abc"));
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.applied_commit.as_deref(), Some("abc"));
        assert_eq!(row.status_reason, None);
    }

    #[test]
    fn apply_written_but_unindexed_applied_reindex_deferred_applied_commit_null_status_reason_reindex_deferred()
     {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = FakeWriter::new(WriteOutcome::WrittenButUnindexed {
            new_hash: format!("sha256:{}", "a".repeat(64)),
            cause: "fts boom".to_owned(),
        });
        let outcome = svc
            .apply(&approve_grant_for_tests(), id, &approver(), &writer)
            .unwrap();
        let ApplyOutcome::Applied {
            reindex_deferred, ..
        } = outcome
        else {
            panic!("expected Applied");
        };
        assert!(reindex_deferred);
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.applied_commit, None);
        assert_eq!(row.status_reason.as_deref(), Some("reindex_deferred"));
    }

    #[test]
    fn apply_conflict_drift_conflicted_rebasable() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = FakeWriter::new(drift_conflict());
        assert!(matches!(
            svc.apply(&approve_grant_for_tests(), id, &approver(), &writer)
                .unwrap(),
            ApplyOutcome::Conflicted { .. }
        ));
        assert_eq!(repo.row(id).status, ProposalStatus::Conflicted);
    }

    #[test]
    fn apply_idempotent_replay_conflict_current_hash_hash_proposed_applied_not_conflicted() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = FakeWriter::new(WriteOutcome::Conflict(Conflict {
            reason: "content_changed".to_owned(),
            current_content: Some("x".to_owned()),
            current_hash: Some(hash(PROPOSED)),
            current_path: Some(path()),
        }));
        assert!(matches!(
            svc.apply(&approve_grant_for_tests(), id, &approver(), &writer)
                .unwrap(),
            ApplyOutcome::Applied { .. }
        ));
        assert_eq!(repo.row(id).status, ProposalStatus::Applied);
    }

    #[test]
    fn apply_unreadable_failed_with_the_stable_status_reason_unreadable_no_raw_cause() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = FakeWriter::new(WriteOutcome::Unreadable {
            cause: "/secret/path: permission denied".to_owned(),
        });
        let outcome = svc
            .apply(&approve_grant_for_tests(), id, &approver(), &writer)
            .unwrap();
        let ApplyOutcome::Failed { reason, .. } = outcome else {
            panic!("expected Failed");
        };
        assert_eq!(reason, "unreadable");
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Failed);
        assert_eq!(row.status_reason.as_deref(), Some("unreadable"));
    }

    #[test]
    fn apply_unsupported_edit_failed() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = FakeWriter::new(WriteOutcome::UnsupportedEdit {
            field: "id".to_owned(),
        });
        let outcome = svc
            .apply(&approve_grant_for_tests(), id, &approver(), &writer)
            .unwrap();
        let ApplyOutcome::Failed { reason, .. } = outcome else {
            panic!("expected Failed");
        };
        assert!(reason.contains("unsupported_edit"), "{reason}");
        assert_eq!(repo.row(id).status, ProposalStatus::Failed);
    }

    #[test]
    fn apply_of_a_create_claims_applying_drives_the_writer_each_create_reachable_write_outcome_maps_to_its_terminal()
     {
        // The create twin of the edit-apply outcome table: a create hits Written, WrittenButUnindexed, AlreadyExists,
        // SlugConflict, InvalidLocation and Unreadable, NEVER Conflict (no base_hash).
        fn apply_create(outcome: WriteOutcome) -> (ApplyOutcome, ProposalRow) {
            let reader = Arc::new(FakeReader::default());
            let repo = Arc::new(MemRepo::default());
            let svc = service(&reader, &repo);
            let create_id = created_id(
                svc.propose_create(
                    &create_grant_for_tests(),
                    create_page_id(),
                    rooted(tree("guides/new.md")),
                    change(b"# X\n"),
                )
                .unwrap(),
            );
            let writer = FakeWriter::new(outcome);
            let result = svc
                .apply(&approve_grant_for_tests(), create_id, &approver(), &writer)
                .unwrap();
            // the writer IS driven now (no short-circuit)
            assert_eq!(writer.calls(), 1);
            (result, repo.row(create_id))
        }
        fn failed_reason(outcome: ApplyOutcome) -> String {
            match outcome {
                ApplyOutcome::Failed { reason, .. } => reason,
                _ => panic!("expected Failed"),
            }
        }

        let (outcome, row) = apply_create(written(&format!("sha256:{}", "a".repeat(64)), "c1"));
        assert!(matches!(outcome, ApplyOutcome::Applied { .. }));
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.status_reason, None);

        let (outcome, row) = apply_create(WriteOutcome::WrittenButUnindexed {
            new_hash: format!("sha256:{}", "b".repeat(64)),
            cause: "x".to_owned(),
        });
        assert!(matches!(
            outcome,
            ApplyOutcome::Applied {
                reindex_deferred: true,
                ..
            }
        ));
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.status_reason.as_deref(), Some("reindex_deferred"));

        let (outcome, row) = apply_create(WriteOutcome::AlreadyExists {
            path: tree("guides/new.md"),
        });
        assert_eq!(failed_reason(outcome), "create_path_taken");
        assert_eq!(row.status, ProposalStatus::Failed);
        assert_eq!(row.status_reason.as_deref(), Some("create_path_taken"));

        let (outcome, row) = apply_create(WriteOutcome::SlugConflict {
            url_path: "docs/x".to_owned(),
        });
        assert_eq!(failed_reason(outcome), "create_slug_conflict");
        assert_eq!(row.status_reason.as_deref(), Some("create_slug_conflict"));

        let (outcome, row) = apply_create(WriteOutcome::InvalidLocation {
            reason: "ignored segment".to_owned(),
        });
        assert_eq!(failed_reason(outcome), "create_invalid_location");
        assert_eq!(
            row.status_reason.as_deref(),
            Some("create_invalid_location")
        );

        let (outcome, row) = apply_create(WriteOutcome::Unreadable {
            cause: "/secret: denied".to_owned(),
        });
        assert_eq!(failed_reason(outcome), "unreadable");
        assert_eq!(row.status_reason.as_deref(), Some("unreadable"));
    }

    #[test]
    fn apply_a_double_claim_loser_returns_not_pending_and_the_writer_is_never_invoked() {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        // first wins -> APPLIED
        svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(written("h", "c")),
        )
        .unwrap();
        let loser_writer = FakeWriter::new(written("h2", "c2"));
        assert!(matches!(
            svc.apply(&approve_grant_for_tests(), id, &approver(), &loser_writer)
                .unwrap(),
            ApplyOutcome::NotPending
        ));
        assert_eq!(loser_writer.calls(), 0);
        // not overwritten
        assert_eq!(repo.row(id).applied_commit.as_deref(), Some("c"));
    }

    #[test]
    fn apply_of_an_unknown_id_not_found_of_a_non_pending_row_not_pending() {
        let (svc, _, _) = edit_service();
        assert!(matches!(
            svc.apply(
                &approve_grant_for_tests(),
                ProposalId::require("01900000-0000-7000-9000-000000000099").unwrap(),
                &approver(),
                &FakeWriter::new(written("h", "c")),
            )
            .unwrap(),
            ApplyOutcome::NotFound
        ));
        let id = pending_edit(&svc);
        // -> APPLIED
        svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(written("h", "c")),
        )
        .unwrap();
        assert!(matches!(
            svc.apply(
                &approve_grant_for_tests(),
                id,
                &approver(),
                &FakeWriter::new(written("h", "c")),
            )
            .unwrap(),
            ApplyOutcome::NotPending
        ));
    }

    #[test]
    fn apply_a_thrown_write_bytes_did_not_land_rethrows_and_un_wedges_the_row_to_pending_decidable_again()
     {
        // The live disk still holds the ORIGINAL bytes (the failure happened before any disk change).
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = ThrowingWriter {
            calls: AtomicUsize::new(0),
        };
        let thrown = failure(svc.apply(&approve_grant_for_tests(), id, &approver(), &writer));
        let message = internal_text(thrown);
        assert!(message.contains("boom"), "{message}");
        assert_eq!(writer.calls.load(Ordering::SeqCst), 1);
        // NOT left APPLYING: recovery saw disk != proposed, so back to PENDING, and a later approve or rebase can
        // decide it.
        assert_eq!(repo.row(id).status, ProposalStatus::Pending);
    }

    #[test]
    fn apply_a_thrown_write_after_the_bytes_landed_rethrows_and_stamps_applied_recovered_not_stuck_applying()
     {
        // The write reached disk (live bytes == proposed) but a later step (audit or index) failed before the stamp.
        let (svc, reader, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = |_: &ProposalRow,
                      _: &CommitIdentity,
                      _: &CommitIdentity|
         -> Result<WriteOutcome, ServiceError> {
            // the bytes landed...
            reader.update(|state| {
                state.bytes_by_path = IndexMap::from([(path(), PROPOSED.to_vec())])
            });
            // ...then a later step failed before the stamp.
            Err(ServiceError::Internal(
                "boom: a post-write step threw".into(),
            ))
        };
        // Kotlin's `shouldThrow<IllegalStateException>`: the writer's own failure, not another one, comes back.
        let message = internal_text(failure(svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &writer,
        )));
        assert!(message.contains("boom"), "{message}");
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.status_reason.as_deref(), Some("recovered"));
        assert_eq!(row.applied_commit, None);
    }

    // ---- rebase ----

    #[test]
    fn rebase_of_a_conflicted_edit_re_pins_base_diff_over_the_intervening_bytes_proposed_content_unchanged_status_pending()
     {
        let (svc, reader, repo) = edit_service();
        let id = pending_edit(&svc);
        svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(drift_conflict()),
        )
        .unwrap();
        // The CONFLICTED row carries the decision metadata mark_conflicted stamped at apply time.
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Conflicted);
        assert_eq!(
            row.approver_issuer.as_deref(),
            Some(approver().issuer.as_str())
        );
        assert_eq!(
            row.approver_external_id.as_deref(),
            Some(approver().external_id.as_str())
        );
        assert!(row.decided_at.is_some());
        // The page also MOVED since propose; the live intervening edit lives at the NEW path. rebase recomputes base =
        // those bytes (showing the clobber) AND re-pins target_path to the current path (not the stale propose-time
        // path): a fresh base_hash and diff must not pair with a stale target_path.
        let moved_path = tree("guides/relocated.md");
        let intervening: &[u8] = b"# Intervening edit\n";
        reader.update(|state| {
            state.path_by_id = IndexMap::from([(page_id(), moved_path.clone())]);
            state.bytes_by_path = IndexMap::from([(moved_path.clone(), intervening.to_vec())]);
        });
        assert!(matches!(
            svc.rebase(&approve_grant_for_tests(), id).unwrap(),
            RebaseOutcome::Rebased { .. }
        ));
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Pending);
        assert_eq!(row.base_hash, Some(hash(intervening)));
        assert_eq!(row.diff_artifact, unified_diff(intervening, PROPOSED));
        assert_eq!(row.proposed_content, PROPOSED);
        // re-pinned to the CURRENT path, NOT the stale propose-time `path`
        assert_eq!(row.target_path, moved_path);
        // A rebased-back-to-PENDING row is contract-identical to a fresh PENDING row: the stale decision metadata
        // (approver, decided_at, status_reason) is CLEARED, so get_change shows it cleanly pending, not decided.
        assert_eq!(row.approver_issuer, None);
        assert_eq!(row.approver_external_id, None);
        assert_eq!(row.decided_at, None);
        assert_eq!(row.status_reason, None);
    }

    #[test]
    fn rebase_of_a_non_conflicted_row_not_conflicted() {
        let (svc, _, _) = edit_service();
        let id = pending_edit(&svc);
        assert!(matches!(
            svc.rebase(&approve_grant_for_tests(), id).unwrap(),
            RebaseOutcome::NotConflicted
        ));
    }

    // The three ProposalService tests where an UNVERIFIED absence must not become a fact. `rebase_target_gone` and
    // `StaleBase` are both assertions that the page is GONE, and they are both DURABLE (the first stamps the row
    // terminally FAILED, foreclosing the recovery that restoring the page would otherwise give). A page whose binding is
    // still live and whose bytes we cannot read has established neither.
    #[test]
    fn rebase_against_an_unverified_absence_throws_503_it_does_not_stamp_the_row_terminally_rebase_target_gone()
     {
        let (svc, reader, repo) = edit_service();
        let id = pending_edit(&svc);
        svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(drift_conflict()),
        )
        .unwrap();
        assert_eq!(repo.row(id).status, ProposalStatus::Conflicted);

        // The page's bytes are unreadable while the index still binds it - limbo, not deletion.
        reader.update(|state| {
            state.bytes_by_path = IndexMap::new();
            state.unverified_paths = IndexSet::from([path()]);
        });

        assert!(matches!(
            failure(svc.rebase(&approve_grant_for_tests(), id)),
            ServiceError::AbsenceUnverified(_)
        ));
        // the row stays CONFLICTED and REBASABLE: restoring the page restores the decision, which a FAILED stamp would
        // have foreclosed
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Conflicted);
        assert_ne!(row.status_reason.as_deref(), Some("rebase_target_gone"));
    }

    #[test]
    fn propose_edit_against_an_unverified_absence_throws_503_never_stale_base_your_base_moved_is_a_lie_here()
     {
        let reader = Arc::new(FakeReader::default());
        reader.update(|state| {
            state.path_by_id.insert(page_id(), path());
            state.unverified_paths.insert(path());
        });
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);

        assert!(matches!(
            svc.propose_edit(
                &grant_for_tests(),
                page_id(),
                rooted(path()),
                &hash(OLD),
                None,
                change(PROPOSED),
            ),
            Err(ServiceError::AbsenceUnverified(_))
        ));
        // and nothing was persisted - a 503 files no proposal
        assert!(repo.all().unwrap().is_empty());
    }

    #[test]
    fn the_review_queue_still_renders_over_an_unverified_absence_base_drifted_true_and_it_does_not_throw()
     {
        // The one place a 503 would be the wrong answer: `list` and `get` render the queue, and the rows an operator most
        // needs to see during an outage are exactly the ones a failure would take the whole page down for. An unreadable
        // base IS drift - "not applyable right now" - and it is an explicitly NON-AUTHORITATIVE triage flag.
        let (svc, reader, _) = edit_service();
        let id = pending_edit(&svc);

        reader.update(|state| {
            state.bytes_by_path = IndexMap::new();
            state.unverified_paths = IndexSet::from([path()]);
        });

        assert!(svc.get(id, &all).unwrap().expect("the row").base_drifted);
        let listed = svc.list(&all).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].base_drifted);
    }

    #[test]
    fn rebase_whose_path_of_returns_null_gone_and_the_row_is_failed_with_status_reason_rebase_target_gone()
     {
        let (svc, reader, repo) = edit_service();
        let id = pending_edit(&svc);
        svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(drift_conflict()),
        )
        .unwrap();
        // The page vanishes: path_of now returns None.
        reader.update(|state| state.path_by_id = IndexMap::new());
        assert!(matches!(
            svc.rebase(&approve_grant_for_tests(), id).unwrap(),
            RebaseOutcome::Gone
        ));
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Failed);
        assert_eq!(row.status_reason.as_deref(), Some("rebase_target_gone"));
    }

    #[test]
    fn rebase_gone_race_a_lost_fail_conflicted_cas_a_concurrent_transition_won_the_row_returns_not_conflicted_not_gone()
     {
        let reader = edit_reader(OLD);
        let backing = Arc::new(MemRepo::default());
        // A repository whose fail_conflicted ALWAYS loses the CONFLICTED to FAILED CAS, modeling a concurrent rebase or
        // terminal transition that won this row between the rebase's initial CONFLICTED read and the Gone arm.
        let repo = Arc::new(ScriptedRepo {
            backing: backing.clone(),
            fault: Fault::LoseFailConflicted,
        });
        let svc = service_with(
            reader.clone(),
            repo,
            RootStatus::Available,
            Box::new(|_| Ok(true)),
        );
        let id = pending_edit(&svc);
        svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(drift_conflict()),
        )
        .unwrap();
        assert_eq!(backing.row(id).status, ProposalStatus::Conflicted);
        // The page vanishes (path_of None), so the Gone arm - but the loser's fail_conflicted CAS returns false, so the
        // row already left CONFLICTED under a winner: report NotConflicted, NEVER an unrecorded Gone.
        reader.update(|state| state.path_by_id = IndexMap::new());
        assert!(matches!(
            svc.rebase(&approve_grant_for_tests(), id).unwrap(),
            RebaseOutcome::NotConflicted
        ));
    }

    // ---- reconcile_applying ----

    #[test]
    fn reconcile_applying_disk_proposed_at_the_current_page_id_path_applied_with_null_approver_recovered_null_commit()
     {
        // The disk bytes at the page's CURRENT path already equal the proposed bytes (the apply's write landed).
        let reader = edit_reader(PROPOSED);
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let id = insert_applying(&repo, PROPOSED);
        svc.reconcile_applying().unwrap();
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.approver_issuer, None);
        assert_eq!(row.approver_external_id, None);
        assert_eq!(row.status_reason.as_deref(), Some("recovered"));
        assert_eq!(row.applied_commit, None);
    }

    #[test]
    fn reconcile_applying_disk_does_not_match_write_did_not_land_pending_a_non_applying_row_is_untouched()
     {
        let reader = edit_reader(b"# Different\n");
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let applying_id = insert_applying(&repo, PROPOSED);
        // A separate PENDING row that must be left untouched.
        let pending_id = created_id(
            svc.propose_create(
                &create_grant_for_tests(),
                create_page_id(),
                rooted(tree("guides/new.md")),
                change(b"# X\n"),
            )
            .unwrap(),
        );
        svc.reconcile_applying().unwrap();
        assert_eq!(repo.row(applying_id).status, ProposalStatus::Pending);
        assert_eq!(repo.row(pending_id).status, ProposalStatus::Pending);
    }

    #[test]
    fn reconcile_applying_create_disk_at_target_path_proposed_applied_recovered_null_approver_null_commit()
     {
        // A fresh create's page is NOT resolvable by path_of(page_id) after a crash; recovery keys on the immutable
        // target_path. The disk bytes there already equal the proposed bytes (the apply's create write landed).
        let create_path = tree("guides/new.md");
        // path_by_id is EMPTY (no index entry yet)
        let reader = Arc::new(FakeReader::default());
        reader.update(|state| {
            state
                .bytes_by_path
                .insert(create_path.clone(), PROPOSED.to_vec());
        });
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let id = insert_applying_create(&repo, create_path, PROPOSED);
        svc.reconcile_applying().unwrap();
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.approver_issuer, None);
        assert_eq!(row.status_reason.as_deref(), Some("recovered"));
        assert_eq!(row.applied_commit, None);
    }

    #[test]
    fn reconcile_applying_create_no_mismatched_disk_file_at_target_path_pending_re_drivable_never_wedged()
     {
        let create_path = tree("guides/new.md");
        // nothing on disk at target_path
        let reader = Arc::new(FakeReader::default());
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        let id = insert_applying_create(&repo, create_path, PROPOSED);
        svc.reconcile_applying().unwrap();
        assert_eq!(repo.row(id).status, ProposalStatus::Pending);
    }

    #[test]
    fn reconcile_applying_moved_page_disk_landed_at_the_new_page_id_path_applied_not_mis_reconciled_to_pending()
     {
        // The page MOVED: its page_id now resolves to a NEW path where the proposed bytes landed.
        let new_path = tree("guides/moved.md");
        let reader = Arc::new(FakeReader::default());
        reader.update(|state| {
            state.path_by_id.insert(page_id(), new_path.clone());
            state.bytes_by_path.insert(new_path, PROPOSED.to_vec());
        });
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        // its stored target_path is the STALE `path`, never read here
        let id = insert_applying(&repo, PROPOSED);
        svc.reconcile_applying().unwrap();
        assert_eq!(repo.row(id).status, ProposalStatus::Applied);
    }

    #[test]
    fn reconcile_applying_never_rewrites_a_durable_row_when_its_root_cannot_supply_trustworthy_evidence()
     {
        let cases = [
            (
                "the row names a detached root",
                RootStatus::Detached,
                false,
                false,
            ),
            (
                "the row names an unavailable root",
                RootStatus::Unavailable,
                false,
                false,
            ),
            (
                "the root disappears after the status check",
                RootStatus::Available,
                true,
                false,
            ),
            (
                "the page remains bound but its bytes are missing",
                RootStatus::Available,
                false,
                true,
            ),
        ];
        for (clue, status, root_down, absence_unverified) in cases {
            let reader = edit_reader(PROPOSED);
            reader.update(|state| {
                if root_down {
                    state.root_down_paths.insert(path());
                }
                if absence_unverified {
                    state.unverified_paths.insert(path());
                }
            });
            let repo = Arc::new(MemRepo::default());
            let svc = service_with(reader, repo.clone(), status, Box::new(|_| Ok(true)));
            let id = insert_applying(&repo, PROPOSED);

            svc.reconcile_applying().unwrap();

            assert_eq!(repo.row(id).status, ProposalStatus::Applying, "{clue}");
        }
    }

    // ---- Rust-only: the apply containment site and every Err path ----

    // Not in the Kotlin suite. ProposalService.kt:213-262 catches every Throwable; a panic is the Rust form of a Kotlin
    // bug-class throw, so it must run the same recovery: the bytes did not land, so the row goes back to PENDING, and
    // the panic resumes.
    #[test]
    fn a_panic_inside_the_apply_before_the_bytes_land_returns_the_applying_row_to_pending_and_resumes_the_panic()
     {
        let (svc, _, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = |_: &ProposalRow,
                      _: &CommitIdentity,
                      _: &CommitIdentity|
         -> Result<WriteOutcome, ServiceError> {
            panic!("boom: the write path panicked post-claim")
        };
        let payload = panic::catch_unwind(AssertUnwindSafe(|| {
            svc.apply(&approve_grant_for_tests(), id, &approver(), &writer)
        }))
        .expect_err("the panic resumes");
        assert_eq!(
            panic_text(payload.as_ref()),
            "boom: the write path panicked post-claim"
        );
        assert_eq!(repo.row(id).status, ProposalStatus::Pending);
    }

    // Not in the Kotlin suite. The landed twin: the panic comes after the bytes reached disk, so the recovery stamps
    // APPLIED "recovered" with no approver, and the panic still resumes.
    #[test]
    fn a_panic_inside_the_apply_after_the_bytes_landed_stamps_the_row_applied_recovered_and_resumes_the_panic()
     {
        let (svc, reader, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = |_: &ProposalRow,
                      _: &CommitIdentity,
                      _: &CommitIdentity|
         -> Result<WriteOutcome, ServiceError> {
            // The guard drops at the end of this statement, so the recovery read finds the lock unpoisoned.
            reader.update(|state| {
                state.bytes_by_path = IndexMap::from([(path(), PROPOSED.to_vec())])
            });
            panic!("boom: a post-write step panicked")
        };
        let payload = panic::catch_unwind(AssertUnwindSafe(|| {
            svc.apply(&approve_grant_for_tests(), id, &approver(), &writer)
        }))
        .expect_err("the panic resumes");
        assert_eq!(
            panic_text(payload.as_ref()),
            "boom: a post-write step panicked"
        );
        let row = repo.row(id);
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.status_reason.as_deref(), Some("recovered"));
        assert_eq!(row.approver_issuer, None);
    }

    // Not in the Kotlin suite. ProposalService.kt:249-254: a terminal stamp that affects no row is the invariant breach,
    // an `Err` with Kotlin's `error()` text, and it runs the recovery like any other failure in the block.
    #[test]
    fn a_lost_terminal_stamp_is_an_internal_error_with_the_kotlin_message_and_the_row_is_recovered()
    {
        let reader = edit_reader(OLD);
        let backing = Arc::new(MemRepo::default());
        let repo = Arc::new(ScriptedRepo {
            backing: backing.clone(),
            fault: Fault::LoseMarkApplied,
        });
        let svc = service_with(reader, repo, RootStatus::Available, Box::new(|_| Ok(true)));
        let id = pending_edit(&svc);
        let thrown = failure(svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(written("h", "c")),
        ));
        assert_eq!(
            internal_text(thrown),
            format!(
                "apply {id}: terminal stamp CAS affected != 1 row (the APPLYING claim was lost \u{2014} broken \
                 single-writer invariant)"
            )
        );
        // The disk still holds the old bytes, so the recovery returns the row to PENDING.
        assert_eq!(backing.row(id).status, ProposalStatus::Pending);
    }

    // Not in the Kotlin suite. A store failure of the terminal stamp leaves the block as the store's own error, and the
    // recovery still runs.
    #[test]
    fn a_failing_terminal_stamp_returns_the_store_error_and_the_row_is_recovered() {
        let reader = edit_reader(OLD);
        let backing = Arc::new(MemRepo::default());
        let repo = Arc::new(ScriptedRepo {
            backing: backing.clone(),
            fault: Fault::FailMarkApplied("database is locked".to_owned()),
        });
        let svc = service_with(reader, repo, RootStatus::Available, Box::new(|_| Ok(true)));
        let id = pending_edit(&svc);
        let thrown = failure(svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(written("h", "c")),
        ));
        assert_eq!(internal_text(thrown), "database is locked");
        assert_eq!(backing.row(id).status, ProposalStatus::Pending);
    }

    // Not in the Kotlin suite. ProposalService.kt:260-261: a recovery that fails throws before the rethrow, so its
    // failure is the one the caller sees, and the row stays APPLYING.
    #[test]
    fn a_failing_recovery_replaces_the_apply_failure_and_leaves_the_row_applying() {
        let (svc, reader, repo) = edit_service();
        let id = pending_edit(&svc);
        let writer = |_: &ProposalRow,
                      _: &CommitIdentity,
                      _: &CommitIdentity|
         -> Result<WriteOutcome, ServiceError> {
            reader.update(|state| state.failing_reads = Some("EIO".to_owned()));
            Err(ServiceError::Internal("boom".into()))
        };
        let thrown = failure(svc.apply(&approve_grant_for_tests(), id, &approver(), &writer));
        assert_eq!(internal_text(thrown), "EIO");
        assert_eq!(repo.row(id).status, ProposalStatus::Applying);
    }

    // Not in the Kotlin suite. ProposalService.kt:100: a downed root is `RootUnavailable` (VANISHED) for the row's root,
    // never StaleBase, and nothing is persisted.
    #[test]
    fn propose_edit_against_a_downed_root_is_root_unavailable_and_persists_nothing() {
        let reader = edit_reader(OLD);
        reader.update(|state| {
            state.root_down_paths.insert(path());
        });
        let repo = Arc::new(MemRepo::default());
        let svc = service(&reader, &repo);
        match svc.propose_edit(
            &grant_for_tests(),
            page_id(),
            rooted(path()),
            &hash(OLD),
            None,
            change(PROPOSED),
        ) {
            Err(ServiceError::RootUnavailable(unavailable)) => {
                assert_eq!(unavailable.root, RootName::PRIMARY);
                assert_eq!(unavailable.reason, UnavailableCause::Vanished);
            }
            other => panic!("expected RootUnavailable, got {other:?}"),
        }
        assert_eq!(repo.len(), 0);
    }

    // Not in the Kotlin suite. ProposalService.kt:302: a root that goes down under the rebase read is `RootUnavailable`
    // and leaves the row CONFLICTED.
    #[test]
    fn rebase_against_a_downed_root_is_root_unavailable_and_leaves_the_row_conflicted() {
        let (svc, reader, repo) = edit_service();
        let id = pending_edit(&svc);
        svc.apply(
            &approve_grant_for_tests(),
            id,
            &approver(),
            &FakeWriter::new(drift_conflict()),
        )
        .unwrap();
        reader.update(|state| {
            state.root_down_paths.insert(path());
        });
        assert!(matches!(
            failure(svc.rebase(&approve_grant_for_tests(), id)),
            ServiceError::RootUnavailable(RootUnavailable {
                reason: UnavailableCause::Vanished,
                ..
            })
        ));
        assert_eq!(repo.row(id).status, ProposalStatus::Conflicted);
    }

    // Not in the Kotlin suite. ProposalService.kt:395-401: a row the eligibility boundary hides stays APPLYING, before
    // any read, and an eligibility failure leaves the reconcile as Kotlin's throw would.
    #[test]
    fn reconcile_applying_leaves_a_row_outside_the_content_scope_applying_and_passes_an_eligibility_failure_on()
     {
        let reader = edit_reader(PROPOSED);
        let repo = Arc::new(MemRepo::default());
        let hidden = service_with(
            reader.clone(),
            repo.clone(),
            RootStatus::Available,
            Box::new(|_| Ok(false)),
        );
        let id = insert_applying(&repo, PROPOSED);
        hidden.reconcile_applying().unwrap();
        assert_eq!(repo.row(id).status, ProposalStatus::Applying);

        let failing = service_with(
            reader,
            repo.clone(),
            RootStatus::Available,
            Box::new(|_| Err(ServiceError::Internal("database is locked".into()))),
        );
        assert_eq!(
            internal_text(failure(failing.reconcile_applying())),
            "database is locked"
        );
        assert_eq!(repo.row(id).status, ProposalStatus::Applying);
    }

    // Not in the Kotlin suite. ProposalService.kt:460-474: `list` and `get` show only the rows `eligible` admits.
    #[test]
    fn list_and_get_show_only_the_rows_the_eligibility_predicate_admits() {
        let (svc, _, _) = edit_service();
        let edit = pending_edit(&svc);
        let create = created_id(
            svc.propose_create(
                &create_grant_for_tests(),
                create_page_id(),
                rooted(tree("guides/new.md")),
                change(b"# X\n"),
            )
            .unwrap(),
        );
        let creates_only = |guard: &ProposalGuard| Ok(guard.operation == ProposalOperation::Create);
        assert!(svc.get(edit, &creates_only).unwrap().is_none());
        assert!(svc.get(create, &creates_only).unwrap().is_some());
        let listed = svc.list(&creates_only).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].row.id, create);
    }

    // Not in the Kotlin suite. ProposalService.kt:351: the guard carries the stored row facts, and an unknown id has none.
    #[test]
    fn guard_of_carries_the_stored_row_facts() {
        let (svc, _, _) = edit_service();
        let id = pending_edit(&svc);
        assert_eq!(
            svc.guard_of(id).unwrap(),
            Some(ProposalGuard {
                root: RootName::PRIMARY,
                status: ProposalStatus::Pending,
                target_path: path(),
                operation: ProposalOperation::Edit,
                page_id: Some(page_id()),
            })
        );
        assert_eq!(
            svc.guard_of(ProposalId::require("01900000-0000-7000-9000-000000000099").unwrap())
                .unwrap(),
            None
        );
    }
}
