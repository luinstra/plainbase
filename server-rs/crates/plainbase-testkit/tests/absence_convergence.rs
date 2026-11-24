//! Port of `server/src/test/kotlin/com/plainbase/domain/service/GitAbsenceConvergenceTest.kt`.
//! Also ports `server/src/test/kotlin/com/plainbase/domain/service/OnlineMoveIdentityTest.kt`,
//! `server/src/test/kotlin/com/plainbase/domain/service/ObservationEpochConvergenceTest.kt`,
//! `server/src/test/kotlin/com/plainbase/domain/service/AbsenceInterleavingHarnessTest.kt`,
//! `server/src/test/kotlin/com/plainbase/domain/service/EpochMintRestoreRaceTest.kt` and the symlink test of
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/filesystem/FileAtomicsRealNativeTest.kt`.
//!
//! Offline delete convergence, end to end. An unbroken observation epoch witnesses an online delete go; a delete an
//! operator commits while the server is down has one oracle that survives a shutdown, recorded human intent: a commit
//! range that deleted the path, on a HEAD that descends from the recorded checkpoint, confirmed by a complete scan.
//!
//! These tests drive the decision logic against a fake `HistoryProvider` (a deterministic range, no git binary). Like
//! the epoch tests they come in pairs: every test that reaps or advances has a twin that refuses, differing in exactly
//! one fact (a moved head, an unread path, a rewritten history, a revoked view).
//!
//! Most roots here are not observed: a git offline delete converges with no epoch at all, which is the whole point.
//! But production's boot is the other way round, since the server installs the watcher before the first rebuild, so
//! the watched tests are the ones that decide whether the feature does its job at all.

use std::collections::{HashMap, HashSet, VecDeque};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentPathPolicy, ContentStat, ContentStore, CreateResult,
    ScanResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::model::IdentityIssue;
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::repository::{
    BindOutcome, ClaimantState, DirtyPage, DirtyPageRepository, IdBinding, IdMapRepository,
    RetirementRepository, Stage, StoreError, Supersession,
};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingEpoch, BindingRef, BreakCause, GitCheckpointAdvance,
    ObservationId, ProofSource, RetiredBinding, RootName, RootedPageId, RootedPath,
    UnavailableCause,
};
use plainbase_domain::search::{PageSearchState, SearchProvider, SearchQuery, SearchResults};
use plainbase_domain::service::{
    AbsenceClassifier, IdProvider, IndexBuilder, PassStamps, RootStoreError, ServiceError,
    UuidV7IdProvider,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_testkit::{AbsenceBuilderOptions, AbsenceWorld, write_page};
use support::LogCapture;
use tracing::span::{Attributes, Record};
use tracing::subscriber::Interest;
use tracing::{Id, Level, Metadata, Subscriber};

pub mod support;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;
type Admitted = Arc<Mutex<HashSet<&'static str>>>;
type Policies = IndexMap<RootName, Arc<ContentPathPolicy>>;

const ROLLBACK: &str = "notes/rollback.md";
const ROLLBACK_PAGE: (&str, &str) = (ROLLBACK, "# Rollback\n\nbody\n");
const KEEP_PAGE: (&str, &str) = ("notes/keep.md", "# Keep\n\nbody\n");

#[test]
fn a_git_committed_offline_delete_converges_on_the_next_boot_the_range_proves_it_no_epoch_required()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let mut world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;
    // A baseline is recorded on first sight.
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));

    // The operator `git rm`s it while the server is down. On the reboot the walk never sees the page and no epoch
    // ever witnessed it, so only the committed range A..B can prove it gone.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    world.restart();
    git.move_head("B", &rollback.path);
    builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?.rebuild()?;

    // The binding is retired, not hard-deleted: /p/{root}/{id} answers 410, never a 404.
    assert_eq!(live_path_of(&*world.id_map, id)?, None);
    assert_eq!(retired_path(&world, &extra, id)?, Some(rollback));
    assert_eq!(world.limbo.count(&extra), 0);
    // The checkpoint advances with the deletion it proved.
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));
    world.close()
}

#[test]
fn a_hidden_git_deletion_retains_its_binding_and_checkpoint_warns_once_then_retires_when_re_included()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let admitted: Admitted = Arc::new(Mutex::new(HashSet::from(["notes"])));
    let (store, policies) = hiding(extra_dir.path(), &extra, &admitted)?;
    let git = FakeHistory::at("A");
    let builder = builder(&world, store, Some(&git), with_policies(policies))?;
    let id = builder.rebuild()?.by_path()[&rollback].id;

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    admitted.lock().unwrap().clear();
    git.move_head("B", &rollback.path);
    let warnings = LogCapture::new(Level::WARN, None);
    let debugs = LogCapture::new(Level::DEBUG, None);
    tracing::subscriber::with_default(Levels(warnings.clone(), debugs.clone()), || {
        builder.rebuild()?;
        builder.rebuild()
    })?;

    assert_eq!(
        world
            .id_map
            .binding_in_root(&extra, id)?
            .map(|binding| binding.path),
        Some(rollback.clone())
    );
    assert_eq!(retired_path(&world, &extra, id)?, None);
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    assert_eq!(stalls(&warnings), 1);
    assert_eq!(stalls(&debugs), 1);

    admitted.lock().unwrap().insert("notes");
    builder.rebuild()?;

    assert_eq!(world.id_map.binding_in_root(&extra, id)?, None);
    assert_eq!(retired_path(&world, &extra, id)?, Some(rollback));
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));
    drop(builder);
    world.close()
}

#[test]
fn force_retiring_a_hidden_git_deletion_lets_the_retained_checkpoint_advance() -> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let admitted: Admitted = Arc::new(Mutex::new(HashSet::from(["notes"])));
    let (store, policies) = hiding(extra_dir.path(), &extra, &admitted)?;
    let git = FakeHistory::at("A");
    let builder = builder(&world, store, Some(&git), with_policies(policies))?;
    let id = builder.rebuild()?.by_path()[&rollback].id;

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    admitted.lock().unwrap().clear();
    git.move_head("B", &rollback.path);
    builder.rebuild()?;
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));

    let binding = world
        .id_map
        .binding_in_root(&extra, id)?
        .expect("the hidden page keeps its binding");
    let proof = AbsenceProof::accepted(
        extra.clone(),
        AcceptedSource::Operator,
        world.retirements.observation(&extra)?,
        world.retirements.binding_epoch(&extra)?,
        IndexSet::from([BindingRef {
            path: binding.path.path,
            id,
        }]),
    )?;
    assert_eq!(
        world
            .retirements
            .apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?,
        IndexSet::from([RootedPageId {
            root: extra.clone(),
            id
        }])
    );

    builder.rebuild()?;

    assert!(world.id_map.retired_at(&extra, id)?.is_some());
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));
    drop(builder);
    world.close()
}

#[test]
fn a_deletion_without_an_ancestral_checkpoint_or_epoch_remains_limbo_after_re_inclusion()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let admitted: Admitted = Arc::new(Mutex::new(HashSet::from(["notes"])));
    let (store, policies) = hiding(extra_dir.path(), &extra, &admitted)?;
    let id = builder(&world, store.clone(), None, with_policies(policies.clone()))?
        .rebuild()?
        .by_path()[&rollback]
        .id;

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    admitted.lock().unwrap().clear();
    builder(&world, store.clone(), None, with_policies(policies.clone()))?.rebuild()?;
    assert_eq!(git_head(&world, &extra)?, None);

    admitted.lock().unwrap().insert("notes");
    let git = FakeHistory::at("B");
    let snapshot =
        builder(&world, store, Some(&git), with_policies(policies.clone()))?.rebuild()?;

    assert!(world.id_map.binding_in_root(&extra, id)?.is_some());
    assert_eq!(retired_path(&world, &extra, id)?, None);
    assert!(world.limbo.holds(&extra, id));
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));
    assert!(matches!(
        AbsenceClassifier::new(world.id_map.clone(), policies)
            .require_verified_absence(&extra, id, &snapshot),
        Err(ServiceError::AbsenceUnverified(_))
    ));
    world.close()
}

#[test]
fn git_mv_does_not_split_the_permalink_the_d_side_proof_is_refuted_by_the_witness_that_read_the_new_path()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
    let page = format!(
        "---\nid: {}\ntitle: Rollback\n---\n\n# Rollback\n",
        id.value()
    );
    let (main, extra_dir) = trees(&[])?;
    write_page(extra_dir.path(), "notes/old.md", &page)?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    let git = FakeHistory::at("A");
    builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?.rebuild()?;

    // `git mv old.md new.md`: the range deletes old.md (a `D old`, because renames are deliberately not resolved),
    // and the same id is now at new.md, which this pass reads. The refutation drops the D-side cover, the id travels
    // with the file, and the checkpoint still advances, symmetric with the empty-reap test.
    fs::remove_file(extra_dir.path().join("notes/old.md"))?;
    write_page(extra_dir.path(), "notes/new.md", &page)?;
    git.move_head("B", &TreePath::require("notes/old.md")?);
    let healed =
        builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?.rebuild()?;

    let moved = RootedPath {
        root: extra.clone(),
        path: TreePath::require("notes/new.md")?,
    };
    assert_eq!(
        healed.by_path()[&moved].id,
        id,
        "same id at the new path: the permalink did not split"
    );
    // A refuted cover is resolution by presence: nothing died.
    assert!(world.id_map.retired_bindings()?.is_empty());
    // And the range is consumed, so it never re-diffs.
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));
    world.close()
}

#[test]
fn a_non_descendant_head_mints_nothing_and_advances_nothing_a_rewritten_history_idles_the_oracle()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE, KEEP_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;

    // A force-push or `pull --rebase` rewrote history: the new head is not a descendant of the checkpoint, so the
    // oracle cannot trust the range at all. It idles (no proof, no advance) until a reconcile re-baselines it.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    git.move_head("C", &rollback.path);
    git.ancestry.store(false, Ordering::SeqCst);
    builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?.rebuild()?;

    assert_eq!(retired_path(&world, &extra, id)?, None);
    assert!(world.limbo.holds(&extra, id));
    // Pinned until a reconcile: a stated residue.
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    world.close()
}

#[test]
fn a_range_deleted_path_in_unread_mints_no_cover_and_withholds_the_advance_an_unknown_is_not_a_fact()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE, KEEP_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let store = Arc::new(Interposed::unreadable_after_arming(
        local(extra_dir.path())?,
        rollback.path.clone(),
    ));
    let builder = builder(&world, store.clone(), Some(&git), no_overrides())?;
    let id = builder.rebuild()?.by_path()[&rollback].id;

    // The file is on disk but this pass cannot read it, and the range deleted it: neither witnessed nor proven gone.
    // The cover is withheld (no reap) and the whole root's advance is withheld too.
    store.armed.store(true, Ordering::SeqCst);
    git.move_head("B", &rollback.path);
    builder.rebuild()?;

    assert_eq!(retired_path(&world, &extra, id)?, None);
    assert!(world.limbo.holds(&extra, id));
    // An unknown absence may not advance a checkpoint.
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    drop(builder);
    world.close()
}

#[test]
fn an_empty_effective_reap_set_still_advances_the_checkpoint_a_restored_file_must_not_pin_the_range()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let builder = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?;
    builder.rebuild()?;

    // The range deleted the page, but it is present on disk (restored, or within the bracket's residual window): the
    // file this pass read resolves the range by presence, so nothing is reaped, and yet the checkpoint must advance,
    // or the range re-diffs an ever-growing history forever.
    git.move_head("B", &rollback.path);
    builder.rebuild()?;

    assert!(world.id_map.retired_bindings()?.is_empty());
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));
    drop(builder);
    world.close()
}

#[test]
fn a_head_that_moves_during_the_pass_yields_no_proof_and_no_advance_the_bracket() -> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE, KEEP_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let builder = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?;
    let id = builder.rebuild()?.by_path()[&rollback].id;

    // A `git rm && commit` lands during the walk: the pre-scan head is A, but by the mint the head is Z. The bracket
    // sees the move and refuses the root this pass; the next pass re-derives from the unmoved A.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    *git.deleted.lock().unwrap() = IndexSet::from([rollback.path.clone()]);
    git.move_mid_pass("A", "Z");
    builder.rebuild()?;

    assert_eq!(retired_path(&world, &extra, id)?, None);
    assert!(world.limbo.holds(&extra, id));
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    drop(builder);
    world.close()
}

#[test]
fn a_revoke_from_outside_the_pass_drops_the_git_proof_and_its_advance_in_the_same_transaction()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE, KEEP_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));

    // The tree is swapped out from under the pass after the mint and before the apply: a watcher break arriving on
    // another thread, which is the only kind of revoke that means "what you just derived was about a tree that is no
    // longer there". The proof and its advance are both discarded by the freshness compare: one token, one
    // transaction, no window.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    git.move_head("B", &rollback.path);
    let (epochs, root) = (world.epochs(), extra.clone());
    let broken = before_apply(&world, move |_, _| {
        epochs.broke(&root, BreakCause::IdentityRebind)
    });
    builder(&world, local(extra_dir.path())?, Some(&git), broken)?.rebuild()?;

    // The token moved under it, so it authorized nothing.
    assert_eq!(retired_path(&world, &extra, id)?, None);
    // And the advance rode the identical discarded token.
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    world.close()
}

#[test]
fn a_break_landing_between_the_scan_and_the_mint_drops_the_git_proof_and_its_advance_the_stamp_precedes_the_evidence()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE, KEEP_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    git.move_head("B", &rollback.path);
    // The window one layer earlier than the apply-time revoke: the break lands after the scan has fixed this pass's
    // evidence and before the mint. A stamp read at the mint would be the post-break token, so the apply would compare
    // it against itself, match, and the stale proof would reap the binding while its advance consumed the range for
    // good: a break swallowed by the very source it must kill. Captured before the evidence, the stamp falls behind
    // the break's revoke and both are discarded.
    let (epochs, root) = (world.epochs(), extra.clone());
    let broke = Arc::new(Mutex::new(None));
    let outcome = broke.clone();
    let breaking = Interposed::at_scan_end(local(extra_dir.path())?, move || {
        *outcome.lock().unwrap() = Some(epochs.broke(&root, BreakCause::IdentityRebind));
    });
    builder(&world, Arc::new(breaking), Some(&git), no_overrides())?.rebuild()?;
    assert!(
        matches!(broke.lock().unwrap().take(), Some(Ok(()))),
        "the break must land inside the pass"
    );

    assert_eq!(
        retired_path(&world, &extra, id)?,
        None,
        "the binding survives: evidence gathered before a break authorizes nothing after it"
    );
    assert_eq!(
        git_head(&world, &extra)?.as_deref(),
        Some("A"),
        "and the advance rode the identical discarded token, so the range is still unconsumed"
    );
    world.close()
}

#[test]
fn a_root_marked_unavailable_after_the_scan_drops_the_git_proof_and_withholds_its_advance_a_lost_root_has_no_standing()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE, KEEP_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    git.move_head("B", &rollback.path);
    // The root vanishes after the scan fixed this pass's evidence, and is restored before the apply. Neither stamp can
    // see that: a bindless restore moves no binding epoch, and publishing an availability mark deliberately does not
    // revoke. The late standing read inside the apply is the safety gate: the mark is evidence that can land after the
    // scan, so the apply reads it as late as it can and refuses to cash a proof about a tree it has lost standing on.
    let (availability, root) = (world.availability.clone(), extra.clone());
    let vanishing = Interposed::at_scan_end(local(extra_dir.path())?, move || {
        availability.mark_unavailable(&root, UnavailableCause::Vanished);
    });
    builder(&world, Arc::new(vanishing), Some(&git), no_overrides())?.rebuild()?;
    assert!(
        !world.availability.current().is_available(&extra),
        "the loss must land inside the pass"
    );

    assert_eq!(
        retired_path(&world, &extra, id)?,
        None,
        "the binding survives: evidence gathered before the loss proves nothing about the tree now there"
    );
    assert_eq!(
        git_head(&world, &extra)?.as_deref(),
        Some("A"),
        "and the range is unconsumed: a consumed range is never re-examined, so a lost root withholds it"
    );
    world.close()
}

#[test]
fn a_mark_landing_between_the_call_and_the_apply_transaction_still_drops_the_proof_standing_is_read_inside_the_boundary()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE, KEEP_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    git.move_head("B", &rollback.path);
    // The narrowest window of the whole class: the loss is discovered after `rebuild` handed its standing argument
    // over and before the store opened its transaction. Handed a set, the caller would already have evaluated it and
    // the mark would be invisible; handed a function the deleter calls inside its own transaction, the mark is seen.
    // Microseconds wide, and the same bug as stamping a proof too late.
    let (availability, root) = (world.availability.clone(), extra.clone());
    let marking = before_apply(&world, move |_, _| {
        availability.mark_unavailable(&root, UnavailableCause::Vanished);
        Ok(())
    });
    builder(&world, local(extra_dir.path())?, Some(&git), marking)?.rebuild()?;
    assert!(
        !world.availability.current().is_available(&extra),
        "the mark must land before the apply"
    );

    assert_eq!(
        retired_path(&world, &extra, id)?,
        None,
        "the binding survives: standing is judged at the boundary, not at the call site"
    );
    assert_eq!(
        git_head(&world, &extra)?.as_deref(),
        Some("A"),
        "and the range is unconsumed: the advance rides the identical standing check"
    );
    world.close()
}

#[test]
fn an_observed_roots_first_pass_still_baselines_the_epoch_it_opens_is_this_passs_own_observation()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    let git = FakeHistory::at("A");
    // Production's own order: the server installs the watcher before the first rebuild, so on every watched root the
    // epoch opens, and revokes, on the very pass that must record the baseline. That revoke is not a break; it is this
    // pass's observation being born, and a proof derived by this same pass rides it legitimately. Mint git under the
    // pre-open token instead and the boot silently baselines nothing.
    world.observe(std::slice::from_ref(&extra))?;
    builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?.rebuild()?;

    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    world.close()
}

#[test]
fn a_watched_root_converges_an_offline_git_rm_the_production_boot_end_to_end() -> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let mut world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    world.observe(std::slice::from_ref(&extra))?;
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));

    // Down it goes, the operator `git rm`s the page, and back it comes, watcher first as always. The new epoch opens
    // over a tree the page is already missing from, so it never witnessed the page and proves nothing about it (an
    // epoch speaks only for what it saw). Git is the only oracle left, and this is the headline case.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    world.restart();
    world.observe(std::slice::from_ref(&extra))?;
    git.move_head("B", &rollback.path);
    builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?.rebuild()?;

    assert_eq!(retired_path(&world, &extra, id)?, Some(rollback));
    assert_eq!(world.limbo.count(&extra), 0);
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));
    world.close()
}

#[test]
fn a_baseline_is_recorded_on_first_sight_and_proves_nothing_pre_upgrade_offline_deletes_stay_in_limbo()
-> TestResult {
    let (main, extra_dir) = trees(&[])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    // Durable rows from a prior install, but the tree is empty now and there is no checkpoint yet: the first sight has
    // no range start to diff, so it records a baseline and reaps nothing.
    let stranded = UuidV7IdProvider.next();
    let gone = RootedPath {
        root: extra.clone(),
        path: TreePath::require("notes/gone.md")?,
    };
    assert!(matches!(
        world
            .id_map
            .bind(&gone, stranded, false, &Supersession::none())?,
        BindOutcome::Bound
    ));
    assert_eq!(git_head(&world, &extra)?, None);

    let git = FakeHistory::at("A");
    builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?.rebuild()?;

    assert_eq!(retired_path(&world, &extra, stranded)?, None);
    assert!(live_path_of(&*world.id_map, stranded)?.is_some());
    assert!(world.limbo.holds(&extra, stranded));
    // The baseline is recorded; the range starts here.
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    world.close()
}

#[test]
fn a_baseline_is_not_recorded_from_an_incomplete_scan_g3_is_uniform_the_baseline_included()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    let git = FakeHistory::at("A");
    // The walk comes back short: a view with holes is not a corpus, so it grants no advance of any kind.
    let short = Interposed::incomplete_walk(local(extra_dir.path())?);
    builder(&world, Arc::new(short), Some(&git), no_overrides())?.rebuild()?;

    assert_eq!(git_head(&world, &extra)?, None);
    world.close()
}

#[test]
fn old_head_post_head_mints_nothing_and_advances_nothing_a_checkpoint_already_at_head_is_idle()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    let git = FakeHistory::at("A");
    let builder = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?;
    // Baseline A, then the head is still A: nothing new.
    builder.rebuild()?;
    builder.rebuild()?;

    assert!(world.id_map.retired_bindings()?.is_empty());
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    drop(builder);
    world.close()
}

#[test]
fn crash_before_the_apply_commits_re_derives_an_equivalent_proof_from_the_unmoved_checkpoint()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let mut world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    // Baseline A, page bound.
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    git.move_head("B", &rollback.path);

    // The pre-commit crash: the recording runs before the crash, so it captures the arguments. Nothing reaches the
    // transaction, so the checkpoint stays A and the binding is untouched.
    let (crashing, crashed) = recording(&world, true);
    let failure = builder(&world, local(extra_dir.path())?, Some(&git), crashing)?
        .rebuild()
        .expect_err("the crash must fail the pass");
    assert!(
        format!("{failure:?}").contains("crash before the apply commits"),
        "{failure:?}"
    );
    assert_eq!(retired_path(&world, &extra, id)?, None);
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("A"));
    let crashed = crashed.lock().unwrap();
    let [crashed_proof] = crashed.git_proofs(&extra)[..] else {
        panic!("the crashed pass minted exactly one git proof");
    };

    // The reboot re-diffs the identical range from the unmoved checkpoint and re-derives an equivalent proof (same
    // root, same source, same covers), which now applies and advances.
    world.restart();
    let (recording, recovery) = recording(&world, false);
    builder(&world, local(extra_dir.path())?, Some(&git), recording)?.rebuild()?;

    let recovery = recovery.lock().unwrap();
    let [re_derived] = recovery.git_proofs(&extra)[..] else {
        panic!("the reboot re-derived exactly one git proof");
    };
    assert_eq!(re_derived.covers(), crashed_proof.covers());
    assert!(world.id_map.retired_at(&extra, id)?.is_some());
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));
    drop((crashed, recovery));
    world.close()
}

#[test]
fn crash_after_the_apply_commits_does_not_re_derive_the_range_is_consumed() -> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let mut world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let git = FakeHistory::at("A");
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    git.move_head("B", &rollback.path);
    // The commit lands.
    builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?.rebuild()?;
    assert!(world.id_map.retired_at(&extra, id)?.is_some());
    assert_eq!(git_head(&world, &extra)?.as_deref(), Some("B"));

    // The reboot: the checkpoint moved with the deletions it proved, so the range from the old head to the post-scan
    // head is now empty (both are B). No git proof and no advance are re-derived.
    world.restart();
    let (recording, recovery) = recording(&world, false);
    builder(&world, local(extra_dir.path())?, Some(&git), recording)?.rebuild()?;

    let recovery = recovery.lock().unwrap();
    assert!(recovery.git_proofs(&extra).is_empty());
    assert_eq!(
        recovery
            .advances
            .iter()
            .filter(|advance| advance.root == extra)
            .count(),
        0
    );
    drop(recovery);
    world.close()
}

#[test]
fn a_history_off_no_op_local_root_is_never_asked_for_current_head_is_ancestor_deleted_in_the_enabled_gate()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    // A spy that reports Git off: the gate excludes it, so a `history = off` root mints nothing and its HEAD,
    // ancestry and deletion reads are never made.
    let off = FakeHistory::switched_off();
    builder(&world, local(extra_dir.path())?, Some(&off), no_overrides())?.rebuild()?;

    assert_eq!(off.oracle_reads.load(Ordering::SeqCst), 0);
    assert_eq!(git_head(&world, &extra)?, None);
    world.close()
}

// An online delete converges again, and it is bought back with evidence: the event never carries authority; the
// unbroken observation does, and the scan confirms. These come in pairs too, because a proof source is only as good as
// the cases it refuses: every test that reaps has a twin that does not, differing in exactly one fact, whether the
// observation had a hole in it.

#[test]
fn an_online_delete_inside_an_unbroken_epoch_reaps_the_binding_retires_the_checkpoint_and_the_search_row_go_with_it()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let builder = builder(&world, local(extra_dir.path())?, None, no_overrides())?;
    // The opening scan: it witnesses the page.
    let id = builder.rebuild()?.by_path()[&rollback].id;

    // The operator deletes it, under a running server that has been watching this tree the whole time. Nothing here
    // is inferred from an empty directory: the epoch read this page, it has had an unbroken view of the tree ever
    // since, and now the page is gone.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    // The confirmation scan.
    builder.rebuild()?;

    // The binding is retired, not hard-deleted: /p/{root}/{id} answers 410, never the 404 that kills a citation.
    assert_eq!(live_path_of(&*world.id_map, id)?, None);
    assert_eq!(retired_path(&world, &extra, id)?, Some(rollback));
    // And the sinks act on the proof the apply transaction cashed; they never re-derive it.
    assert!(!world.checkpoints.load().contains_key(&RootedPageId {
        root: extra.clone(),
        id
    }));
    assert!(!world.engine.indexed_state()?.keys().any(|key| key.id == id));
    // Limbo is empty: the row is not unknown any more, it is settled.
    assert_eq!(world.limbo.count(&extra), 0);
    drop(builder);
    world.close()
}

#[test]
fn restart_into_a_decoy_tree_the_opening_scan_mints_no_proofs_and_looking_twice_does_not_promote_it()
-> TestResult {
    let (main, extra_dir) = trees(&[])?;
    write_corpus(extra_dir.path())?;
    let mut world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let store = Arc::new(world.extra_store(extra_dir.path())?);
    let corpus: Vec<PageId> = builder(&world, store, None, no_overrides())?
        .rebuild()?
        .section(&extra)
        .pages
        .iter()
        .map(|page| page.id)
        .collect();

    // The volume goes and three files turn up at the mount point, and the server restarts into that. A restart is a
    // revocation: the in-memory epoch is gone, so the first scan is an opening one, and an opening scan proves
    // nothing. Retroactive authority here would reap 20 rows on the strength of a tree this process has never laid
    // eyes on, which is precisely the decoy hole.
    fs::remove_dir_all(extra_dir.path())?;
    fs::create_dir_all(extra_dir.path())?;
    for i in 0..3 {
        write_page(
            extra_dir.path(),
            &format!("decoy-{i}.md"),
            &format!("# Decoy {i}\n\nbody\n"),
        )?;
    }
    world.restart();
    world.observe(&[RootName::PRIMARY, extra.clone()])?;

    let store = Arc::new(world.extra_store(extra_dir.path())?);
    let cold = builder(&world, store, None, no_overrides())?;
    cold.rebuild()?;
    // An epoch must witness a page before it may say the page is gone, and it has witnessed none of these.
    assert!(world.id_map.retired_bindings()?.is_empty());
    assert_eq!(world.limbo.count(&extra), 20);

    // And it does not earn the authority by looking again, either. The second scan is a confirmation scan, but of the
    // decoy, whose witness set holds three files and not one page of the corpus.
    cold.rebuild()?;
    assert!(world.id_map.retired_bindings()?.is_empty());
    let checkpointed: HashSet<PageId> = world.checkpoints.load().keys().map(|key| key.id).collect();
    assert!(corpus.iter().all(|id| checkpointed.contains(id)));
    drop(cold);
    world.close()
}

#[test]
fn running_server_tree_swapped_under_it_the_stores_own_probe_rebinds_the_epoch_dies_and_20_rows_survive()
-> TestResult {
    let (main, _) = trees(&[])?;
    let parent = tempfile::tempdir()?;
    let extra_dir = parent.path().join("extra");
    write_corpus(&extra_dir)?;
    let world = AbsenceWorld::new(main.path(), &extra_dir)?;
    let (extra, _) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    // One store for the process's life, exactly as production holds it, which is what lets the liveness probe compare
    // the tree it bound to against the tree that is there now. Nothing is faked here: the break comes out of the
    // liveness probe's own rebind arm, through the store's rebind callback.
    let store = Arc::new(world.extra_store(&extra_dir)?);
    let builder = builder(&world, store, None, no_overrides())?;
    // The epoch witnesses all 20.
    builder.rebuild()?;

    // A rename-in swap (`mv site.new site`), which is what an atomic content release actually does, and the one swap
    // the store's own probe can see, because the new tree brings its own inode. It deliberately is not
    // `rm -rf site && mkdir site`: on ext4 that reuses the directory's inode, so the file key is unchanged and no
    // rebind fires. The store's identity probe is a hint, not a detector; the same-inode swap is caught by the
    // watcher's key cancellation instead.
    let fresh = parent.path().join("extra.new");
    for i in 0..3 {
        write_page(
            &fresh,
            &format!("decoy-{i}.md"),
            &format!("# Decoy {i}\n\nbody\n"),
        )?;
    }
    fs::remove_dir_all(&extra_dir)?;
    fs::rename(&fresh, &extra_dir)?;
    builder.rebuild()?;

    assert!(
        world
            .reported_breaks()
            .contains(&BreakCause::IdentityRebind),
        "the rebind is what saved it, not some other break that happened to fire on the way past"
    );
    // A populated replacement tree is a healthy root and a new universe: it serves, and it proves nothing.
    assert!(world.availability.current().is_available(&extra));
    assert!(world.id_map.retired_bindings()?.is_empty());
    assert_eq!(world.limbo.count(&extra), 20);
    drop(builder);
    world.close()
}

#[test]
fn a_delete_storm_that_overflows_the_queue_does_not_reap_past_the_overflow_bound_rm_rf_and_an_unmount_are_the_same()
-> TestResult {
    let (main, extra_dir) = trees(&[])?;
    write_corpus(extra_dir.path())?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let builder = builder(&world, local(extra_dir.path())?, None, no_overrides())?;
    // The epoch witnesses all 20.
    builder.rebuild()?;

    // The storm. The watcher's event queue overflows and an unknown set of events is dropped, so this observation now
    // has a hole of unknown size. `broke` is the exact call the watcher makes on an overflow; a real queue overflow
    // cannot be forced deterministically, so the test drives the watcher's own reporting call rather than a flaky flood.
    world.broke(&extra, BreakCause::Overflow)?;
    fs::remove_dir_all(extra_dir.path().join("h"))?;
    builder.rebuild()?;

    // Nothing is reaped, and that is correct: an unmount produces this exact pair of scans.
    assert!(world.id_map.retired_bindings()?.is_empty());
    assert_eq!(
        world
            .id_map
            .bindings()?
            .iter()
            .filter(|binding| binding.path.root == extra)
            .count(),
        20
    );
    // The tail of the storm lands in limbo: carried, answerable with a 503, and waiting for real evidence.
    assert_eq!(world.limbo.count(&extra), 20);
    drop(builder);
    world.close()
}

#[test]
fn a_small_delete_inside_the_epoch_reaps_even_while_its_neighbours_were_never_witnessed_authority_is_per_binding()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let builder = builder(&world, local(extra_dir.path())?, None, no_overrides())?;
    let id = builder.rebuild()?.by_path()[&rollback].id;

    // A row this epoch has never seen: a page on a submount that was down when the epoch opened. An epoch speaks only
    // for what it witnessed, and this row must survive a pass that legitimately reaps its neighbour.
    let stranded = UuidV7IdProvider.next();
    let never_seen = RootedPath {
        root: extra.clone(),
        path: TreePath::require("notes/never-seen.md")?,
    };
    assert!(matches!(
        world
            .id_map
            .bind(&never_seen, stranded, false, &Supersession::none())?,
        BindOutcome::Bound
    ));

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    builder.rebuild()?;

    assert!(world.id_map.retired_at(&extra, id)?.is_some());
    // The unwitnessed row is untouched: a healthy epoch grants no authority over what it never read.
    assert!(live_path_of(&*world.id_map, stranded)?.is_some());
    assert!(world.limbo.holds(&extra, stranded));
    drop(builder);
    world.close()
}

#[test]
fn an_incomplete_scan_a_subtree_the_walk_could_not_see_mints_no_proofs_a_view_with_holes_is_not_a_corpus()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let real = local(extra_dir.path())?;
    // The epoch witnesses the page, honestly.
    builder(&world, real.clone(), None, no_overrides())?.rebuild()?;

    // The page goes and the walk goes short, which is the pairing that matters: a scan that cannot see the whole tree
    // cannot tell "the page was deleted" from "the page is in the part I could not read". Both look like this one.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    let short = Interposed::incomplete_walk(real);
    builder(&world, Arc::new(short), None, no_overrides())?.rebuild()?;

    assert!(world.id_map.retired_bindings()?.is_empty());
    assert_eq!(world.limbo.count(&extra), 1);
    world.close()
}

#[test]
fn a_materialized_page_the_epoch_reaped_and_the_operator_restores_reclaims_its_own_id_the_permalink_round_trips()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
    let page = format!(
        "---\nid: {}\ntitle: Rollback\n---\n\n# Rollback\n",
        id.value()
    );
    let (main, extra_dir) = trees(&[(ROLLBACK, &page)])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let store = Arc::new(world.extra_store(extra_dir.path())?);
    let builder = builder(&world, store, None, no_overrides())?;
    builder.rebuild()?;

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    builder.rebuild()?;
    assert!(world.id_map.retired_at(&extra, id)?.is_some());

    // It comes home: same root, same path, same id in the file, the one return that carries its own evidence. A reap
    // is a tombstone, never a hard delete, and that is exactly what makes an epoch's mistake recoverable rather than
    // final.
    write_page(extra_dir.path(), ROLLBACK, &page)?;
    assert_eq!(builder.rebuild()?.by_path()[&rollback].id, id);
    assert_eq!(world.id_map.retired_at(&extra, id)?, None);
    drop(builder);
    world.close()
}

#[test]
fn an_unmaterialized_page_the_epoch_reaped_comes_back_as_a_new_page_and_its_old_permalink_is_a_410_never_a_404()
-> TestResult {
    // No `id:`: the id lives only in the id map.
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let store = Arc::new(world.extra_store(extra_dir.path())?);
    let builder = builder(&world, store, None, no_overrides())?;
    let id = builder.rebuild()?.by_path()[&rollback].id;

    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    builder.rebuild()?;

    // The honest cost of reaping an unmaterialized page, stated rather than hidden: the file carried no id, so a file
    // reappearing at that path is observationally identical to a brand new page there, and we do not guess. It mints
    // fresh. What the design does promise is that the old permalink announces itself: the tombstone stands,
    // /p/{root}/{oldId} is 410 Gone, and no agent is told its citation was never real. A hard delete would have made it
    // a 404, which is the whole reason retirement is soft.
    write_page(extra_dir.path(), ROLLBACK, ROLLBACK_PAGE.1)?;
    let healed = builder.rebuild()?;

    assert_ne!(healed.by_path()[&rollback].id, id);
    assert_eq!(retired_path(&world, &extra, id)?, Some(rollback));
    assert_eq!(live_path_of(&*world.id_map, id)?, None);
    drop(builder);
    world.close()
}

// Revoke-before-stamp, the mid-mint interleave: a restore's re-bind landing between the moment the EPOCH mint reads
// its negative evidence and the moment a late stamp would be captured. A pass reads its negative evidence in stages
// (the scan's witnessed and unread first, then the durable id map rows the proof is about), and every stage a stamp is
// taken after is a window: a re-bind of the covered key there advances the binding epoch, a late stamp captures the
// new value too, the apply's two-token compare matches, and the pass reaps the freshly re-created binding plus its
// dirty_page user-content recovery row. The stamp is captured at the very top of the rebuild, above the scan, the Git
// HEAD bracket and the durable read alike, so any re-bind lands strictly after it and the compare mismatches. The
// observation token never moves here (no break, no restart), so only the binding-epoch half can catch the re-bind.

#[test]
fn a_restores_re_bind_at_the_epoch_mints_durable_read_does_not_reap_the_re_created_binding_or_its_dirty_page()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    // The opening scan witnesses it.
    let id = builder(&world, local(extra_dir.path())?, None, no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;

    // An interrupted save left a dirty_page recovery row (user content) belonging to this page.
    world
        .dirty_pages
        .mark(id, &rollback, "sha256:recovery", Stage::Writing)?;

    // The page is deleted under the running server, so the next confirmation scan mints an EPOCH proof over it.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;

    // The race: a concurrent restore re-binds (extra, rollback, id) as the EPOCH mint snapshots its durable evidence,
    // advancing the binding epoch. The pass froze its stamp before any evidence, so the proof loses the two-token
    // compare to this later re-bind.
    let (rebound, rebind) = rebinder(&world, &rollback, id);
    let racing = HookedIdMap {
        delegate: world.id_map.clone(),
        after_first_bindings: Once::new(rebind),
    };
    let options = AbsenceBuilderOptions {
        id_map: Some(Arc::new(racing)),
        ..no_overrides()
    };
    builder(&world, local(extra_dir.path())?, None, options)?.rebuild()?;
    assert!(
        matches!(rebound.lock().unwrap().take(), Some(Ok(BindOutcome::Bound))),
        "the re-bind must land inside the pass"
    );

    // The re-created binding survives: a proof minted before the restore's re-bind cannot reap it.
    assert!(live_path_of(&*world.id_map, id)?.is_some());
    assert_eq!(world.id_map.retired_at(&extra, id)?, None);
    // Its dirty_page recovery row (user content) survives: a stale reap would have destroyed it.
    assert!(
        world
            .dirty_pages
            .get(&RootedPageId { root: extra, id })?
            .is_some()
    );
    world.close()
}

#[test]
fn a_restores_re_bind_in_the_scan_end_stamp_window_does_not_reap_the_re_created_binding_or_its_dirty_page()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    // The opening scan witnesses it.
    let id = builder(&world, local(extra_dir.path())?, None, no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;

    // An interrupted save left a dirty_page recovery row (user content) belonging to this page.
    world
        .dirty_pages
        .mark(id, &rollback, "sha256:recovery", Stage::Writing)?;

    // The page is deleted under the running server, so the next confirmation scan mints an EPOCH proof over it.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;

    // The race, one layer up from the durable-read test: a concurrent restore re-binds (extra, rollback, id) as the scan
    // hands back, strictly after the scan's witnessed and unread are fixed (the file is already gone from disk). The
    // stamp was frozen at E before the scan; this re-bind advances the binding epoch to E+1, so the apply's two-token
    // compare rejects the proof and preserves the re-created binding plus its dirty_page row. A post-scan capture
    // would instead fold E+1 into the proof and permit the reap.
    let (rebound, rebind) = rebinder(&world, &rollback, id);
    let racing = Interposed::at_scan_end(local(extra_dir.path())?, rebind);
    builder(&world, Arc::new(racing), None, no_overrides())?.rebuild()?;
    assert!(
        matches!(rebound.lock().unwrap().take(), Some(Ok(BindOutcome::Bound))),
        "the re-bind must land inside the pass"
    );

    // The re-created binding survives: a proof stamped before the scan cannot reap a bind that landed after it.
    assert!(live_path_of(&*world.id_map, id)?.is_some());
    assert_eq!(world.id_map.retired_at(&extra, id)?, None);
    // Its dirty_page recovery row (user content) survives: a stale reap would have destroyed it.
    assert!(
        world
            .dirty_pages
            .get(&RootedPageId { root: extra, id })?
            .is_some()
    );
    world.close()
}

/// The guard every containment check relies on: a symlink's resolved real path is not inside the root's real path.
#[test]
fn a_symlinks_real_path_escapes_the_content_root_under_native_image() -> TestResult {
    let root = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    let escape = root.path().join("escape");
    std::os::unix::fs::symlink(outside.path(), &escape)?;
    // Both sides canonicalized: the system temp directory itself can sit behind a symlink (macOS `/var`).
    assert!(
        !fs::canonicalize(&escape)?.starts_with(fs::canonicalize(root.path())?),
        "canonicalize failed to detect the out-of-root escape"
    );
    Ok(())
}

// The interleaving matrix. A pass gathers negative evidence, stamps a proof and reaps a binding; if an invalidating
// event lands between the evidence and the apply and the stamp was taken too late to catch it, the reap is wrong, and
// that failure is fail-open in a narrow interleaving, so a targeted test pins only one window. This matrix enumerates
// the pass's evidence boundaries and the events that can stale evidence, and asserts one property over the whole
// cross-product: if an invalidating event lands anywhere between the pass's earliest evidence read and its apply, the
// reap does not happen, so the binding survives and so does its dirty_page user-content recovery row.
//
// The mechanism that saves each cell differs (a binding-epoch mismatch, an observation-token mismatch, a standing
// refusal, or no proof being minted at all), and that is deliberately not asserted: a cell rescued by a different
// mechanism than expected is still safe, and pinning the mechanism makes such tests brittle. The control test is the
// point of the whole matrix: without it every cell would also pass if the pass simply never reaped anything. A new
// proof source or event kind means a new `Authority`, `Boundary` or `Event` here.
//
// OBJECT_LIST is not exercised here: its boundary is a poll-time pagination read outside the rebuild, so it cannot be
// driven from a cell. The object-store tests pin that read on their own.

#[test]
fn c5_1_confirmation_advances_freshness_before_stale_proof_apply_with_a_positive_reap_control()
-> TestResult {
    let confirmed = confirmation_scenario(true)?;
    assert!(confirmed.confirmed);
    assert_eq!(
        confirmed.after_epoch.value(),
        confirmed.before_epoch.value() + 2
    );
    assert_eq!(confirmed.actual_observation, confirmed.observation);
    assert!(confirmed.retired.is_empty());
    assert_eq!(
        confirmed.bindings.len(),
        2,
        "live bindings survive confirmation"
    );
    assert!(confirmed.tombstones.is_empty());
    assert_eq!(
        confirmed.dirty.len(),
        2,
        "dirty recovery survives confirmation"
    );
    assert_eq!(confirmed.checkpoints, confirmed.before_checkpoint);
    assert_eq!(confirmed.search_total, confirmed.before_search_total);

    let control = confirmation_scenario(false)?;
    assert!(!control.confirmed);
    assert_eq!(control.after_epoch, control.before_epoch);
    assert_eq!(control.retired.len(), 2);
    assert!(control.bindings.is_empty());
    assert_eq!(control.tombstones.len(), 2);
    assert!(control.dirty.is_empty());
    assert!(control.checkpoints.is_empty());
    assert_eq!(control.search_total, 0);
    Ok(())
}

// Deliberately outside the matrix: this repeats one cell only to pin the EPOCH source label in the discard line.
#[test]
fn epoch_provenance_the_stale_discard_line_names_epoch() -> TestResult {
    let warnings = LogCapture::new(Level::WARN, Some("::sql_delight_retirement_repository"));
    let (survival, fired) = tracing::subscriber::with_default(warnings.clone(), || {
        run_pass(
            Authority::Epoch,
            Some((Boundary::OnApplyEntry, Event::WatcherBreak)),
        )
    })?;
    assert!(matches!(fired, Some(Ok(()))));
    assert!(survival.binding);
    assert!(survival.recovery_row);
    let messages: Vec<String> = warnings
        .events()
        .iter()
        .map(|event| event.message.clone())
        .collect();
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.contains("a EPOCH proof"))
            .count(),
        1,
        "captured stale-discard lines: {messages:?}"
    );
    Ok(())
}

// Not a matrix cell: the matrix asks whether stale evidence can reap a live binding, and this asks the other question
// the rebuild answers at its carry site, whether a section that is carried rather than rescanned keeps all of its
// pages. Retention alone would also hold if the pass did nothing, so two changes land between the passes: main gains a
// page (a pass that never rebuilt fails), and the extra root loses notes/keep.md from disk (a pass that rescanned it
// cannot publish it). Only a genuine carry satisfies both, and a dropped section fails them outright.
#[test]
fn carry_a_root_skipped_this_pass_keeps_every_page_of_its_last_good_section_by_count_and_by_identity()
-> TestResult {
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE, KEEP_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    // One builder across both passes: a carry is the builder's own last-published section coming forward, so a second
    // builder would carry nothing and the test would pass on an empty section.
    let builder = builder(&world, local(extra_dir.path())?, None, no_overrides())?;
    let published = builder.rebuild()?;
    let keep = RootedPath {
        root: extra.clone(),
        path: TreePath::require(KEEP_PAGE.0)?,
    };
    let kept_id = published.by_path()[&keep].rooted();
    let before = section_ids(&published, &extra);
    assert_eq!(before.len(), 2);

    world
        .availability
        .mark_unavailable(&extra, UnavailableCause::Vanished);
    fs::remove_file(extra_dir.path().join(KEEP_PAGE.0))?;
    write_page(main.path(), "guides/rollout.md", "# Rollout\n\nbody\n")?;

    let snapshot = builder.rebuild()?;
    let after = section_ids(&snapshot, &extra);

    let rollout = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require("guides/rollout.md")?,
    };
    assert!(
        snapshot.by_path().contains_key(&rollout),
        "this pass never rebuilt anything, so nothing below tells a carry from a no-op"
    );
    assert_eq!(
        snapshot.page_at(&kept_id).map(|page| page.path.clone()),
        Some(keep.path),
        "'extra' was not carried: only a carry can publish notes/keep.md, whose file is gone from disk"
    );
    assert_eq!(
        after.len(),
        before.len(),
        "the carried section lost page(s): had {}, carried {}",
        before.len(),
        after.len()
    );
    assert_eq!(
        after, before,
        "the carried section holds different pages than it did: a swap or a partial drop"
    );
    drop(builder);
    world.close()
}

#[test]
fn control_source_with_no_event_injected_the_pass_does_reap_without_this_the_matrix_passes_vacuously()
-> TestResult {
    let mut failures = Vec::new();
    for source in Authority::ALL {
        let (survival, fired) = run_pass(source, None)?;
        assert!(fired.is_none());
        // Each source must actually reap here, and the reap takes the recovery row with it (the loss the matrix
        // exists to forbid), or every cell of that source proves nothing.
        let failed = survival.spared();
        if !failed.is_empty() {
            failures.push(format!(
                "{source:?} did not reap: {failed:?}\n{survival:#?}"
            ));
        }
    }
    assert_eq!(Authority::ALL.len(), 2);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn source_event_at_boundary_reaps_nothing_evidence_gathered_before_it_authorizes_nothing_after()
-> TestResult {
    let mut cells = 0;
    let mut failures = Vec::new();
    for source in Authority::ALL {
        for boundary in Boundary::ALL {
            for event in Event::ALL {
                cells += 1;
                let (survival, fired) = run_pass(source, Some((boundary, event)))?;
                let mut failed = survival.reaped_anyway();
                if !matches!(fired, Some(Ok(()))) {
                    failed.push("the event did not land");
                }
                if !failed.is_empty() {
                    failures.push(format!("{source:?}: {event:?} at {boundary:?}: {failed:?}"));
                }
            }
        }
    }
    assert_eq!(cells, 30);
    assert!(
        failures.is_empty(),
        "evidence gathered before an event authorized a reap after it, in {} cell(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
    Ok(())
}

// A move is not an absence. An absence proof covers a binding whose path a complete scan did not see, and a renamed
// page's old path is exactly that, so every proof source will mint a proof over a page that is sitting right there
// under a different name, and the apply transaction would tombstone its id. A witness is positive evidence of
// presence, and proving a page we are looking at to be absent is a contradiction, not a proof. The catch is that the
// binding latch enforces that by path, and a moved page's evidence arrives under a different one. Identity is the only
// key that survives a rename.

#[test]
fn an_online_move_under_an_unbroken_epoch_preserves_the_pages_id_the_id_travels_with_its_frontmatter()
-> TestResult {
    let pinned = PageId::require("018f4c1e-8b7a-7c3d-9e2f-1a2b3c4d5e6f")?;
    let (main, extra_dir) = trees(&[])?;
    // Materialized: the id is in the file, which is the only thing that can carry it across a rename.
    write_page(extra_dir.path(), ROLLBACK, &identified(pinned))?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let archived = archived(&extra)?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let builder = builder(
        &world,
        Arc::new(world.extra_store(extra_dir.path())?),
        None,
        no_overrides(),
    )?;

    // The opening scan: the epoch witnesses the page at its original path.
    assert_eq!(builder.rebuild()?.by_path()[&rollback].id, pinned);

    // The operator renames it, under a running server that has been watching this tree the whole time.
    archive(extra_dir.path())?;

    // The confirmation scan. The old path is gone, and the file at the new path carries the id, in plain sight, in its
    // own frontmatter.
    let moved = builder.rebuild()?;

    assert_eq!(
        moved.by_path()[&archived].id,
        pinned,
        "the page keeps its permalink: we are looking at it, and it says which page it is"
    );
    assert_eq!(
        retired_path(&world, &extra, pinned)?,
        None,
        "and it is not tombstoned: /p/{{root}}/{{id}} must not answer 410 because somebody renamed a file"
    );
    drop(builder);
    world.close()
}

#[test]
fn an_unmaterialized_page_still_splits_on_a_move_and_soft_retires_the_honest_residue_pinned_on_purpose()
-> TestResult {
    // No frontmatter id. This page's id lives nowhere but the id map, keyed by its path, so its bytes cannot testify
    // to which page they are, and a move is genuinely indistinguishable from a delete-and-recreate. We do not guess.
    // What we do promise is that the loss is a soft one.
    let (main, extra_dir) = trees(&[ROLLBACK_PAGE])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    let archived = archived(&extra)?;
    world.observe(&[RootName::PRIMARY, extra.clone()])?;
    let builder = builder(
        &world,
        Arc::new(world.extra_store(extra_dir.path())?),
        None,
        no_overrides(),
    )?;
    let before = builder.rebuild()?.by_path()[&rollback].id;

    archive(extra_dir.path())?;
    let moved = builder.rebuild()?;

    assert_ne!(
        moved.by_path()[&archived].id,
        before,
        "nothing in the file carries the id, so the epoch's proof stands and a fresh id is minted"
    );
    assert_eq!(
        retired_path(&world, &extra, before)?,
        Some(rollback),
        "but the old id is tombstoned, not destroyed: /p/{{root}}/{{oldId}} is a 410 that names the page, never a 404"
    );
    drop(builder);
    world.close()
}

fn identified(id: PageId) -> String {
    format!(
        "---\nid: {}\ntitle: Rollback\n---\n\n# Rollback\n\nbody\n",
        id.value()
    )
}

fn archived(extra: &RootName) -> TestResult<RootedPath> {
    Ok(RootedPath {
        root: extra.clone(),
        path: TreePath::require("notes/archive/rollback.md")?,
    })
}

/// Renames the rollback page into `notes/archive`.
fn archive(extra_dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(extra_dir.join("notes/archive"))?;
    fs::rename(
        extra_dir.join(ROLLBACK),
        extra_dir.join("notes/archive/rollback.md"),
    )
}

/// Twenty pages under `h/`, a corpus big enough that a wrong reap is visible.
fn write_corpus(extra_dir: &Path) -> std::io::Result<()> {
    for i in 0..20 {
        write_page(
            extra_dir,
            &format!("h/page-{i}.md"),
            &format!("# Page {i}\n\nbody\n"),
        )?;
    }
    Ok(())
}

type Rebound = Arc<Mutex<Option<Result<BindOutcome, StoreError>>>>;

/// A concurrent restore's re-bind of `path` to `id` (materialized), recording its outcome so a test can prove it ran.
fn rebinder(
    world: &AbsenceWorld,
    path: &RootedPath,
    id: PageId,
) -> (Rebound, impl FnOnce() + Send + 'static) {
    let rebound: Rebound = Arc::default();
    let (outcome, id_map, path) = (rebound.clone(), world.id_map.clone(), path.clone());
    let rebind = move || {
        *outcome.lock().unwrap() = Some(id_map.bind(&path, id, true, &Supersession::none()));
    };
    (rebound, rebind)
}

/// Which proof source's authority is under test. They fail differently and both are needed: an early break stops
/// EPOCH from minting at all (so its observation stamp is only load-bearing between mint and apply), while GIT mints
/// with no epoch whatsoever and its stamp is the only thing that can catch a break at any earlier boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Authority {
    Epoch,
    Git,
}

impl Authority {
    const ALL: [Authority; 2] = [Authority::Epoch, Authority::Git];
}

/// Where in a pass the event lands. Each is a real read the pass makes, in roughly the order it makes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Boundary {
    /// Just after the freshness stamps are captured, before any evidence at all.
    AfterStamps,
    /// Just after the Git HEAD bracket is opened: the first negative-evidence read of the pass.
    AfterGitBracket,
    /// As the scan hands back: the witnessed and unread sets for this root are now fixed.
    AtScanEnd,
    /// At the durable snapshot the mint takes: the id map rows the proof will be about.
    AtDurableRead,
    /// As `apply_proofs` is entered, after the caller's arguments are evaluated and before its transaction opens.
    OnApplyEntry,
}

impl Boundary {
    const ALL: [Boundary; 5] = [
        Boundary::AfterStamps,
        Boundary::AfterGitBracket,
        Boundary::AtScanEnd,
        Boundary::AtDurableRead,
        Boundary::OnApplyEntry,
    ];
}

/// What lands. Each stales the pass's evidence, and each is caught by a different half of the machinery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Event {
    /// A restore re-binds the covered key: advances the binding epoch, deliberately not the observation token.
    Rebind,
    /// A watcher break: revokes the observation token, so the epoch's continuity is gone.
    WatcherBreak,
    /// The root is discovered lost: moves no stamp at all, which is why standing is its own required input.
    AvailabilityMark,
}

impl Event {
    const ALL: [Event; 3] = [Event::Rebind, Event::WatcherBreak, Event::AvailabilityMark];
}

/// What survived one pass, against the state captured before the page was deleted.
#[derive(Debug)]
struct Survival {
    /// No tombstone holds the id.
    binding: bool,
    recovery_row: bool,
    current_retired: bool,
    live_binding: bool,
    raw_present: bool,
    term_total: i64,
    term_hits_present: bool,
    checkpoint_present: bool,
    expected_raw: PageSearchState,
    actual_raw: Option<PageSearchState>,
    expected_checkpoint: TreePath,
    actual_checkpoint: Option<TreePath>,
    expected_dirty: DirtyPage,
    actual_dirty: Option<DirtyPage>,
    expected_binding: IdBinding,
    actual_binding: Option<IdBinding>,
}

impl Survival {
    /// The checks a pass with invalidated evidence failed, which is to say how it reaped anyway.
    fn reaped_anyway(&self) -> Vec<&'static str> {
        failed([
            ("no tombstone", self.binding),
            ("recovery row kept", self.recovery_row),
            ("not currently retired", !self.current_retired),
            ("live binding kept", self.live_binding),
            ("search row kept", self.raw_present),
            ("one term hit counted", self.term_total == 1),
            ("term hits listed", self.term_hits_present),
            ("checkpoint kept", self.checkpoint_present),
            (
                "search row unchanged",
                self.actual_raw.as_ref() == Some(&self.expected_raw),
            ),
            (
                "checkpoint unchanged",
                self.actual_checkpoint.as_ref() == Some(&self.expected_checkpoint),
            ),
            (
                "recovery row unchanged",
                self.actual_dirty.as_ref() == Some(&self.expected_dirty),
            ),
            (
                "binding unchanged",
                self.actual_binding.as_ref() == Some(&self.expected_binding),
            ),
        ])
    }

    /// The checks a pass with no event failed, which is to say how it spared the page.
    fn spared(&self) -> Vec<&'static str> {
        failed([
            ("tombstoned", !self.binding),
            ("recovery row gone", !self.recovery_row),
            ("currently retired", self.current_retired),
            ("live binding gone", !self.live_binding),
            ("search row gone", !self.raw_present),
            ("no term hit counted", self.term_total == 0),
            ("no term hits listed", !self.term_hits_present),
            ("checkpoint gone", !self.checkpoint_present),
            ("no search state", self.actual_raw.is_none()),
            ("no checkpoint path", self.actual_checkpoint.is_none()),
            ("no recovery row", self.actual_dirty.is_none()),
            ("no binding", self.actual_binding.is_none()),
        ])
    }
}

fn failed<const N: usize>(checks: [(&'static str, bool); N]) -> Vec<&'static str> {
    checks
        .into_iter()
        .filter(|(_, held)| !held)
        .map(|(name, _)| name)
        .collect()
}

type Landed = Arc<Mutex<Option<Result<(), StoreError>>>>;

/// Drives one pass to the point of reaping (extra, notes/rollback.md) under `source`'s authority, firing the event at
/// its boundary, or nothing at all for the control. Returns what survived and the event's outcome, once it landed.
fn run_pass(
    source: Authority,
    cell: Option<(Boundary, Event)>,
) -> TestResult<(Survival, Option<Result<(), StoreError>>)> {
    let (main, extra_dir) = trees(&[
        (ROLLBACK, "# Rollback\n\nrollback-unique-term\n"),
        KEEP_PAGE,
    ])?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, rollback) = names()?;
    // EPOCH needs a watched root; GIT deliberately needs no epoch at all, and that difference is why both are here: an
    // early break stops EPOCH from minting, so only GIT can exercise the windows where the observation stamp, rather
    // than the absent epoch, is the only thing standing in the way. With EPOCH the history proves nothing and only
    // makes the HEAD bracket a real read.
    let git = FakeHistory::at("A");
    if source == Authority::Epoch {
        world.observe(&[RootName::PRIMARY, extra.clone()])?;
    }
    let id = builder(&world, local(extra_dir.path())?, Some(&git), no_overrides())?
        .rebuild()?
        .by_path()[&rollback]
        .id;

    // An interrupted save left a recovery row: user content, and the thing a wrong reap destroys.
    world
        .dirty_pages
        .mark(id, &rollback, "sha256:recovery", Stage::Writing)?;

    let rooted = RootedPageId {
        root: extra.clone(),
        id,
    };
    let expected_raw = world
        .engine
        .indexed_state()?
        .get(&rooted)
        .cloned()
        .ok_or("the page is indexed")?;
    let expected_checkpoint = world
        .checkpoints
        .load()
        .get(&rooted)
        .cloned()
        .flatten()
        .ok_or("the page is checkpointed")?;
    let expected_dirty = world
        .dirty_pages
        .get(&rooted)?
        .ok_or("the recovery row is recorded")?;
    let expected_binding = world
        .id_map
        .binding_in_root(&extra, id)?
        .ok_or("the page is bound")?;

    let before = term_search(&world)?;
    assert_eq!(before.total, 1);
    assert_eq!(
        before
            .hits
            .iter()
            .map(|hit| RootedPageId {
                root: hit.root.clone(),
                id: hit.page_id
            })
            .collect::<Vec<_>>(),
        std::slice::from_ref(&rooted)
    );

    // The page is deleted under the running server, so the confirmation pass below mints a proof over it. For GIT that
    // deletion is also committed: the head moves, and the range is what proves it gone.
    fs::remove_file(extra_dir.path().join(ROLLBACK))?;
    if source == Authority::Git {
        git.move_head("B", &rollback.path);
    } else {
        *git.head.lock().unwrap() = "B".to_owned();
    }

    let landed: Landed = Arc::default();
    let (after_stamps, at_scan_end, at_durable_read, on_apply_entry) = (
        Once::default(),
        Once::default(),
        Once::default(),
        Once::default(),
    );
    if let Some((boundary, event)) = cell {
        let action = event_action(&world, &rollback, id, event, landed.clone());
        match boundary {
            Boundary::AfterStamps => after_stamps.arm(action),
            Boundary::AfterGitBracket => git.after_first_head.arm(action),
            Boundary::AtScanEnd => at_scan_end.arm(action),
            Boundary::AtDurableRead => at_durable_read.arm(action),
            Boundary::OnApplyEntry => on_apply_entry.arm(action),
        }
    }
    let store = Interposed {
        after_first_scan: at_scan_end,
        ..Interposed::over(local(extra_dir.path())?)
    };
    let options = AbsenceBuilderOptions {
        retirements: Some(Arc::new(HookedRetirements {
            delegate: world.retirements.clone(),
            before_apply: Box::new(move |_, _| {
                on_apply_entry.fire();
                Ok(())
            }),
            after_stamp: Some((extra.clone(), after_stamps)),
        })),
        id_map: Some(Arc::new(HookedIdMap {
            delegate: world.id_map.clone(),
            after_first_bindings: at_durable_read,
        })),
        ..no_overrides()
    };
    builder(&world, Arc::new(store), Some(&git), options)?.rebuild()?;

    let search = term_search(&world)?;
    let rebound = matches!(cell, Some((_, Event::Rebind)));
    let survival = Survival {
        binding: world.id_map.retired_at(&extra, id)?.is_none(),
        recovery_row: world.dirty_pages.get(&rooted)?.is_some(),
        current_retired: world.id_map.retired_unbound_ids()?.contains(&rooted),
        live_binding: world
            .id_map
            .binding_in_root(&extra, id)?
            .is_some_and(|binding| binding.path == rollback),
        raw_present: world.engine.indexed_state()?.contains_key(&rooted),
        term_total: search.total,
        term_hits_present: !search.hits.is_empty(),
        checkpoint_present: world.checkpoints.load().contains_key(&rooted),
        expected_raw,
        actual_raw: world.engine.indexed_state()?.get(&rooted).cloned(),
        expected_checkpoint,
        actual_checkpoint: world.checkpoints.load().get(&rooted).cloned().flatten(),
        expected_dirty,
        actual_dirty: world.dirty_pages.get(&rooted)?,
        expected_binding: IdBinding {
            materialized: expected_binding.materialized || rebound,
            ..expected_binding
        },
        actual_binding: world.id_map.binding_in_root(&extra, id)?,
    };
    let landed = landed.lock().unwrap().take();
    world.close()?;
    Ok((survival, landed))
}

/// The event as an action that records its outcome in `landed` when it runs.
fn event_action(
    world: &AbsenceWorld,
    rollback: &RootedPath,
    id: PageId,
    event: Event,
    landed: Landed,
) -> Box<dyn FnOnce() + Send> {
    let root = rollback.root.clone();
    match event {
        Event::Rebind => {
            let (id_map, path) = (world.id_map.clone(), rollback.clone());
            Box::new(move || {
                let outcome = id_map.bind(&path, id, true, &Supersession::none());
                *landed.lock().unwrap() = Some(outcome.map(drop));
            })
        }
        Event::WatcherBreak => {
            let epochs = world.epochs();
            Box::new(move || {
                *landed.lock().unwrap() = Some(epochs.broke(&root, BreakCause::Overflow));
            })
        }
        Event::AvailabilityMark => {
            let availability = world.availability.clone();
            Box::new(move || {
                availability.mark_unavailable(&root, UnavailableCause::Vanished);
                *landed.lock().unwrap() = Some(Ok(()));
            })
        }
    }
}

fn term_search(world: &AbsenceWorld) -> Result<SearchResults, StoreError> {
    world
        .engine
        .search(&SearchQuery::new("rollback-unique-term".to_owned(), 20, 0))
}

fn section_ids(snapshot: &PageIndex, root: &RootName) -> Vec<RootedPageId> {
    snapshot
        .section(root)
        .pages
        .iter()
        .map(|page| page.rooted())
        .collect()
}

#[derive(Debug)]
struct ConfirmationScenario {
    confirmed: bool,
    before_epoch: BindingEpoch,
    after_epoch: BindingEpoch,
    observation: ObservationId,
    actual_observation: ObservationId,
    retired: IndexSet<RootedPageId>,
    bindings: Vec<IdBinding>,
    tombstones: Vec<RetiredBinding>,
    dirty: Vec<DirtyPage>,
    checkpoints: IndexMap<RootedPageId, Option<TreePath>>,
    search_total: i64,
    before_checkpoint: IndexMap<RootedPageId, Option<TreePath>>,
    before_search_total: i64,
}

/// A stale EPOCH proof over both extra pages, applied after an unchanged-binding confirmation (or without one, the
/// control that shows the proof would otherwise reap).
fn confirmation_scenario(confirm: bool) -> TestResult<ConfirmationScenario> {
    let (main, extra_dir) = trees(&[
        (
            ROLLBACK,
            "---\nid: 02020202-0202-0202-0202-020202020202\ntitle: Rollback\n---\n\n# Rollback\n\nrollback-unique-term\n",
        ),
        (
            KEEP_PAGE.0,
            "---\nid: 03030303-0303-0303-0303-030303030303\ntitle: Keep\n---\n\n# Keep\n\nkeep\n",
        ),
    ])?;
    write_page(
        main.path(),
        "guides/deploy.md",
        "---\nid: 01010101-0101-0101-0101-010101010101\ntitle: Deploy\n---\n\n# Deploy\n\nbody\n",
    )?;
    let world = AbsenceWorld::new(main.path(), extra_dir.path())?;
    let (extra, _) = names()?;
    world.observe(std::slice::from_ref(&extra))?;
    let store = Arc::new(world.extra_store(extra_dir.path())?);
    let snapshot = builder(&world, store, None, no_overrides())?.rebuild()?;
    let expected: Vec<IdBinding> = snapshot
        .section(&extra)
        .pages
        .iter()
        .map(|page| IdBinding {
            path: RootedPath {
                root: extra.clone(),
                path: page.path.clone(),
            },
            id: page.id,
            materialized: true,
        })
        .collect();
    let durable = rooted_in(world.id_map.bindings()?, &extra, |binding| &binding.path);
    assert_eq!(expected.len(), durable.len());
    assert_eq!(
        expected.iter().collect::<HashSet<_>>(),
        durable.iter().collect::<HashSet<_>>()
    );
    for binding in &expected {
        world
            .dirty_pages
            .mark(binding.id, &binding.path, "sha256:recovery", Stage::Writing)?;
    }
    let before_epoch = world.retirements.binding_epoch(&extra)?;
    let observation = world.retirements.observation(&extra)?;
    let proof = epoch_proof(&world, &extra, before_epoch, &expected)?;
    assert_eq!(proof.observation_id(), observation);
    assert_eq!(proof.binding_epoch(), before_epoch);
    // The covers are both expected bindings, exactly the set the proof is meant to be minted over.
    let covers: IndexSet<BindingRef> = expected
        .iter()
        .map(|binding| BindingRef {
            path: binding.path.path.clone(),
            id: binding.id,
        })
        .collect();
    assert_eq!(covers.len(), 2);
    assert_eq!(proof.covers(), &covers);
    let before_checkpoint = checkpoints_in(&world, &extra);
    let before_search = term_search(&world)?;

    let confirmed = confirm && world.id_map.confirm_unchanged_bindings(&expected)?;
    let retired = world
        .retirements
        .apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?;
    if !confirm {
        world.indexer.sync(&snapshot)?;
    }

    let scenario = ConfirmationScenario {
        confirmed,
        before_epoch,
        after_epoch: world.retirements.binding_epoch(&extra)?,
        observation,
        actual_observation: world.retirements.observation(&extra)?,
        retired,
        bindings: rooted_in(world.id_map.bindings()?, &extra, |binding| &binding.path),
        tombstones: rooted_in(world.id_map.retired_bindings()?, &extra, |retired| {
            &retired.path
        }),
        dirty: rooted_in(world.dirty_pages.all()?, &extra, |dirty| &dirty.path),
        checkpoints: checkpoints_in(&world, &extra),
        search_total: term_search(&world)?.total,
        before_checkpoint,
        before_search_total: before_search.total,
    };
    world.close()?;
    Ok(scenario)
}

/// An EPOCH proof over `covers`, minted the only way one can be: a confirmation scan of the world's open epoch that
/// witnessed none of them, stamped with `epoch`.
fn epoch_proof(
    world: &AbsenceWorld,
    root: &RootName,
    epoch: BindingEpoch,
    covers: &[IdBinding],
) -> TestResult<AbsenceProof> {
    let stamps = PassStamps::for_tests(HashMap::new(), HashMap::from([(root.clone(), epoch)]));
    let durable: IndexSet<BindingRef> = covers
        .iter()
        .map(|binding| BindingRef {
            path: binding.path.path.clone(),
            id: binding.id,
        })
        .collect();
    let confirmation = world
        .epochs()
        .scanned(&stamps, root, &HashSet::new(), &HashSet::new(), &durable)?
        .ok_or("the open epoch confirms the pages it witnessed and this scan did not")?;
    Ok(AbsenceProof::epoch(&stamps, root.clone(), confirmation))
}

fn rooted_in<T>(rows: Vec<T>, root: &RootName, path: impl Fn(&T) -> &RootedPath) -> Vec<T> {
    rows.into_iter()
        .filter(|row| path(row).root == *root)
        .collect()
}

fn checkpoints_in(
    world: &AbsenceWorld,
    root: &RootName,
) -> IndexMap<RootedPageId, Option<TreePath>> {
    world
        .checkpoints
        .load()
        .into_iter()
        .filter(|(rooted, _)| rooted.root == *root)
        .collect()
}

/// Seeds the main tree's page and the given extra pages in two fresh trees.
fn trees(extra_pages: &[(&str, &str)]) -> TestResult<(tempfile::TempDir, tempfile::TempDir)> {
    let main = tempfile::tempdir()?;
    let extra = tempfile::tempdir()?;
    write_page(main.path(), "guides/deploy.md", "# Deploy\n\nbody\n")?;
    for (path, content) in extra_pages {
        write_page(extra.path(), path, content)?;
    }
    Ok((main, extra))
}

fn names() -> TestResult<(RootName, RootedPath)> {
    let extra = RootName::require("extra")?;
    let rollback = RootedPath {
        root: extra.clone(),
        path: TreePath::require(ROLLBACK)?,
    };
    Ok((extra, rollback))
}

fn local(dir: &Path) -> TestResult<Arc<dyn ContentStore>> {
    Ok(Arc::new(LocalContentStore::new(dir.to_owned())?))
}

fn no_overrides() -> AbsenceBuilderOptions {
    AbsenceBuilderOptions::default()
}

fn with_policies(policies: Policies) -> AbsenceBuilderOptions {
    AbsenceBuilderOptions {
        policies: Some(policies),
        ..no_overrides()
    }
}

/// A builder over the world's main tree and `store` as the extra root, with `history` for the extra root (Git off
/// when `None`) and the world's search indexer.
fn builder(
    world: &AbsenceWorld,
    store: Arc<dyn ContentStore>,
    history: Option<&Arc<FakeHistory>>,
    options: AbsenceBuilderOptions,
) -> TestResult<IndexBuilder> {
    let mut sources = world.local_sources(store)?;
    if let Some(history) = history {
        sources[1].history = history.clone();
    }
    Ok(world.builder(
        sources,
        AbsenceBuilderOptions {
            search_indexer: Some(world.indexer.clone()),
            ..options
        },
    )?)
}

/// The extra tree behind a policy that admits only the first segments in `admitted`, and the per-root policies that
/// tell the builder the same thing.
fn hiding(
    dir: &Path,
    extra: &RootName,
    admitted: &Admitted,
) -> TestResult<(Arc<dyn ContentStore>, Policies)> {
    let policy = first_segment_policy(admitted.clone());
    let store =
        LocalContentStore::with_options(dir.to_owned(), Default::default(), &[], policy.clone())?;
    let policies = IndexMap::from([
        (RootName::PRIMARY, ContentPathPolicy::all()),
        (extra.clone(), policy),
    ]);
    Ok((Arc::new(store), policies))
}

/// Reads `admitted` at each decision, so a test can hide a folder and re-include it between passes.
fn first_segment_policy(admitted: Admitted) -> Arc<ContentPathPolicy> {
    let eligible = move |path: &TreePath| {
        path.segments()
            .first()
            .is_some_and(|segment| admitted.lock().unwrap().contains(segment.as_str()))
    };
    let traversal = eligible.clone();
    Arc::new(ContentPathPolicy::create(
        eligible.clone(),
        move |path| path.is_none_or(&traversal),
        eligible,
    ))
}

fn git_head(world: &AbsenceWorld, root: &RootName) -> Result<Option<String>, StoreError> {
    world.retirements.git_head(root)
}

fn retired_path(
    world: &AbsenceWorld,
    root: &RootName,
    id: PageId,
) -> Result<Option<RootedPath>, StoreError> {
    Ok(world
        .id_map
        .retired_at(root, id)?
        .map(|retired| retired.path))
}

/// The rooted path holding `id` when exactly one root holds it live.
fn live_path_of(
    id_map: &dyn IdMapRepository,
    id: PageId,
) -> Result<Option<RootedPath>, StoreError> {
    let roots = id_map.roots_holding_id(id)?;
    let [root] = roots.as_slice() else {
        return Ok(None);
    };
    Ok(id_map
        .binding_in_root(root, id)?
        .map(|binding| binding.path))
}

fn stalls(capture: &LogCapture) -> usize {
    capture
        .events()
        .iter()
        .filter(|event| event.message.contains("retained its git checkpoint"))
        .count()
}

/// Builder options whose retirement repository runs `before` as `apply_proofs` is entered.
fn before_apply(
    world: &AbsenceWorld,
    before: impl Fn(&[AbsenceProof], &[GitCheckpointAdvance]) -> Result<(), StoreError>
    + Send
    + Sync
    + 'static,
) -> AbsenceBuilderOptions {
    AbsenceBuilderOptions {
        retirements: Some(Arc::new(HookedRetirements {
            delegate: world.retirements.clone(),
            before_apply: Box::new(before),
            after_stamp: None,
        })),
        ..no_overrides()
    }
}

/// The proofs and advances a pass forwarded to `apply_proofs`.
#[derive(Default)]
struct Forwarded {
    proofs: Vec<AbsenceProof>,
    advances: Vec<GitCheckpointAdvance>,
}

impl Forwarded {
    fn git_proofs(&self, root: &RootName) -> Vec<&AbsenceProof> {
        self.proofs
            .iter()
            .filter(|proof| proof.source() == ProofSource::Git && proof.root() == root)
            .collect()
    }
}

/// Builder options that record what the pass forwards to `apply_proofs` before delegating, so a crashed pass's mint is
/// still captured. With `crash_once`, the first call then fails before anything reaches the transaction.
fn recording(
    world: &AbsenceWorld,
    crash_once: bool,
) -> (AbsenceBuilderOptions, Arc<Mutex<Forwarded>>) {
    let forwarded = Arc::new(Mutex::new(Forwarded::default()));
    let (sink, crashed) = (forwarded.clone(), AtomicBool::new(!crash_once));
    let options = before_apply(world, move |proofs, advances| {
        let mut sink = sink.lock().unwrap();
        sink.proofs.extend_from_slice(proofs);
        sink.advances.extend_from_slice(advances);
        if crashed.swap(true, Ordering::SeqCst) {
            Ok(())
        } else {
            Err(StoreError::new("crash before the apply commits"))
        }
    });
    (options, forwarded)
}

/// The hidden-stall test counts WARN and DEBUG lines from the same passes. The shared capture keeps a single level,
/// so this feeds each event to the capture that keeps its level.
struct Levels(LogCapture, LogCapture);

impl Subscriber for Levels {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.0.enabled(metadata) || self.1.enabled(metadata)
    }

    // Other tests may reach the same callsite without this subscriber.
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        for capture in [&self.0, &self.1] {
            if capture.enabled(event.metadata()) {
                capture.event(event);
            }
        }
    }
}

/// A deterministic history over a fake range: `head` is the current HEAD (read twice per pass, before the scan and
/// after it), `ancestry` answers `is_ancestor`, and `deleted` answers `deleted_in`. `move_mid_pass` makes the two
/// reads of one pass disagree. `oracle_reads` counts those three reads, which a history reporting Git off must never
/// receive. `after_first_head` fires once, after the first HEAD read it is armed for: the pre-scan read that opens the
/// HEAD bracket, the first negative evidence a pass reads. Commits and history reads are inert, as with Git off.
struct FakeHistory {
    enabled: bool,
    oracle_reads: AtomicUsize,
    after_first_head: Once,
    head: Mutex<String>,
    ancestry: AtomicBool,
    deleted: Mutex<IndexSet<TreePath>>,
    moving: Mutex<VecDeque<String>>,
}

impl FakeHistory {
    fn new(head: &str, enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            enabled,
            oracle_reads: AtomicUsize::new(0),
            after_first_head: Once::default(),
            head: Mutex::new(head.to_owned()),
            ancestry: AtomicBool::new(true),
            deleted: Mutex::new(IndexSet::new()),
            moving: Mutex::new(VecDeque::new()),
        })
    }

    fn at(head: &str) -> Arc<Self> {
        Self::new(head, true)
    }

    /// Reports Git off. Its HEAD is still A, so a read that slipped past the gate would also record a baseline.
    fn switched_off() -> Arc<Self> {
        Self::new("A", false)
    }

    /// Moves HEAD to `head` over a range that deleted `deleted`.
    fn move_head(&self, head: &str, deleted: &TreePath) {
        *self.head.lock().unwrap() = head.to_owned();
        *self.deleted.lock().unwrap() = IndexSet::from([deleted.clone()]);
    }

    /// The next pass's two head reads return `pre` then `post`: a head that moved mid-pass.
    fn move_mid_pass(&self, pre: &str, post: &str) {
        self.moving
            .lock()
            .unwrap()
            .extend([pre.to_owned(), post.to_owned()]);
    }
}

impl HistoryProvider for FakeHistory {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn current_head(&self) -> Option<String> {
        self.oracle_reads.fetch_add(1, Ordering::SeqCst);
        let moved = self.moving.lock().unwrap().pop_front();
        let head = moved.unwrap_or_else(|| self.head.lock().unwrap().clone());
        self.after_first_head.fire();
        Some(head)
    }

    fn is_ancestor(&self, _: &str, _: &str) -> bool {
        self.oracle_reads.fetch_add(1, Ordering::SeqCst);
        self.ancestry.load(Ordering::SeqCst)
    }

    fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
        self.oracle_reads.fetch_add(1, Ordering::SeqCst);
        Some(self.deleted.lock().unwrap().clone())
    }

    fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        NoOpHistoryProvider.commit(path, bytes, author, committer)
    }

    fn commit_changes(
        &self,
        _: &[HistoryChange],
        _: &str,
        _: &CommitIdentity,
        _: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        panic!("a rebuild must never commit changes")
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        NoOpHistoryProvider.last_commits(paths)
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        NoOpHistoryProvider.log(path, limit)
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        NoOpHistoryProvider.diff(from, to, path)
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.prepare()
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.gate_check()
    }
}

/// A local store with three seams. Once `armed`, the read of the `unreadable` path produces no bytes although the walk
/// enumerates it: the unread third answer. An `incomplete` walk comes back short, a view with holes, which grants no
/// delete authority. `after_first_scan` fires the first time a scan hands back, the instant this pass's witnessed and
/// unread evidence for the root is fixed: a watcher break arriving on another thread inside the window between the scan
/// and the mint, or a root loss neither freshness stamp can see.
struct Interposed {
    delegate: Arc<dyn ContentStore>,
    unreadable: Option<TreePath>,
    armed: AtomicBool,
    incomplete: bool,
    after_first_scan: Once,
}

impl Interposed {
    fn over(delegate: Arc<dyn ContentStore>) -> Self {
        Self {
            delegate,
            unreadable: None,
            armed: AtomicBool::new(false),
            incomplete: false,
            after_first_scan: Once::default(),
        }
    }

    fn unreadable_after_arming(delegate: Arc<dyn ContentStore>, unreadable: TreePath) -> Self {
        Self {
            unreadable: Some(unreadable),
            ..Self::over(delegate)
        }
    }

    fn at_scan_end(delegate: Arc<dyn ContentStore>, hook: impl FnOnce() + Send + 'static) -> Self {
        Self {
            after_first_scan: Once::new(hook),
            ..Self::over(delegate)
        }
    }

    fn incomplete_walk(delegate: Arc<dyn ContentStore>) -> Self {
        Self {
            incomplete: true,
            ..Self::over(delegate)
        }
    }
}

impl ContentStore for Interposed {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        let mut result = self.delegate.scan()?;
        result.complete &= !self.incomplete;
        self.after_first_scan.fire();
        Ok(result)
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        if self.armed.load(Ordering::SeqCst) && self.unreadable.as_ref() == Some(path) {
            return Ok(StoreRead::NoBytes);
        }
        self.delegate.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.delegate.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.delegate.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.delegate.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.delegate
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate
            .write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.delegate.watch(callbacks)
    }
}

type ApplyHook =
    Box<dyn Fn(&[AbsenceProof], &[GitCheckpointAdvance]) -> Result<(), StoreError> + Send + Sync>;

/// Runs `before_apply` as `apply_proofs` is entered: after the pass has evaluated every argument and before the store
/// opens its transaction. That is the window in which a watcher on another thread reports a break, or a root loss is
/// discovered, after everything this pass derived; an `Err` from it is a crash before the apply commits. `after_stamp`
/// fires after the first binding-epoch read for its root, so that root's stamp is definitely taken before the event and
/// no evidence has been read yet.
struct HookedRetirements {
    delegate: Arc<dyn RetirementRepository>,
    before_apply: ApplyHook,
    after_stamp: Option<(RootName, Once)>,
}

impl RetirementRepository for HookedRetirements {
    fn apply_proofs(
        &self,
        proofs: &[AbsenceProof],
        witnessed: &HashSet<RootedPageId>,
        unavailable_now: &dyn Fn() -> HashSet<RootName>,
        advances: &[GitCheckpointAdvance],
    ) -> Result<IndexSet<RootedPageId>, StoreError> {
        (self.before_apply)(proofs, advances)?;
        self.delegate
            .apply_proofs(proofs, witnessed, unavailable_now, advances)
    }

    fn git_head(&self, root: &RootName) -> Result<Option<String>, StoreError> {
        self.delegate.git_head(root)
    }

    fn observation(&self, root: &RootName) -> Result<ObservationId, StoreError> {
        self.delegate.observation(root)
    }

    fn binding_epoch(&self, root: &RootName) -> Result<BindingEpoch, StoreError> {
        let epoch = self.delegate.binding_epoch(root)?;
        if let Some((stamped, hook)) = &self.after_stamp
            && stamped == root
        {
            hook.fire();
        }
        Ok(epoch)
    }

    fn observations(&self) -> Result<IndexMap<RootName, ObservationId>, StoreError> {
        self.delegate.observations()
    }

    fn revoke(&self, root: &RootName) -> Result<ObservationId, StoreError> {
        self.delegate.revoke(root)
    }
}

/// Runs its action at most once, so a seam the pass reads several times yields one event, at the earliest read. An
/// unarmed one does nothing.
#[derive(Default)]
struct Once(Mutex<Option<Box<dyn FnOnce() + Send>>>);

impl Once {
    fn new(action: impl FnOnce() + Send + 'static) -> Self {
        Self(Mutex::new(Some(Box::new(action))))
    }

    fn arm(&self, action: impl FnOnce() + Send + 'static) {
        *self.0.lock().unwrap() = Some(Box::new(action));
    }

    fn fire(&self) {
        let action = self.0.lock().unwrap().take();
        if let Some(action) = action {
            action();
        }
    }
}

/// Fires `after_first_bindings` once, after the first `bindings` read has returned: the durable snapshot the EPOCH mint
/// takes its negative evidence from. The snapshot the mint sees is unchanged, but whatever the hook does lands in the
/// window between that evidence and the apply.
struct HookedIdMap {
    delegate: Arc<dyn IdMapRepository>,
    after_first_bindings: Once,
}

impl IdMapRepository for HookedIdMap {
    fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
        self.delegate.find(path)
    }

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.delegate.roots_holding_id(id)
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        self.delegate.retired_roots_holding_id(id)
    }

    fn retired_at(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RetiredBinding>, StoreError> {
        self.delegate.retired_at(root, id)
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        self.delegate.binding_in_root(root, id)
    }

    fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
        self.delegate.retired_unbound_ids()
    }

    fn is_retired_unbound(&self, rooted: &RootedPageId) -> Result<bool, StoreError> {
        self.delegate.is_retired_unbound(rooted)
    }

    fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
        self.delegate.retired_bindings()
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        self.delegate.claimant_state(id)
    }

    fn bind(
        &self,
        path: &RootedPath,
        id: PageId,
        materialized: bool,
        supersession: &Supersession,
    ) -> Result<BindOutcome, StoreError> {
        self.delegate.bind(path, id, materialized, supersession)
    }

    fn confirm_unchanged_bindings(&self, expected: &[IdBinding]) -> Result<bool, StoreError> {
        self.delegate.confirm_unchanged_bindings(expected)
    }

    fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
        self.delegate.mark_materialized(path)
    }

    fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
        let snapshot = self.delegate.bindings()?;
        self.after_first_bindings.fire();
        Ok(snapshot)
    }

    fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
        self.delegate.roots()
    }

    fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
        self.delegate.record(issue)
    }

    fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
        self.delegate.issues()
    }
}
