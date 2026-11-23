//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectBindingLatchTest.kt`.

use std::collections::HashSet;
use std::error::Error;
use std::future::ready;
use std::io;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::repository::{
    BindOutcome, IdMapRepository, RootTopologyRepository, Supersession,
};
use plainbase_domain::root::{BindingStatus, RootBinding, RootName, RootedPath};
use plainbase_git::NoOpHistoryProvider;
use plainbase_objectstore::ClientError;
use plainbase_testkit::{ObjectAbsenceWorld, page, seed_page};

#[path = "support/object.rs"]
pub mod object;
use object::fake_object_store::FakeObjectStore;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

const REAL: &str = "https://r2.example|handbook|";
// A single mistyped letter can still route configuration to a healthy bucket.
const TYPO: &str = "https://r2.example|handbok|";
const DEPLOY: &str = "guides/deploy.md";
const RUNBOOK: &str = "guides/runbook.md";
const ONBOARDING: &str = "onboarding.md";
const RENAMED_DEPLOY: &str = "guides/deploy-v2.md";

#[derive(Debug)]
struct HandbookIds {
    deploy: PageId,
    runbook: PageId,
    onboarding: PageId,
}

fn handbook() -> TestResult<(Arc<FakeObjectStore>, HandbookIds)> {
    let bucket = Arc::new(FakeObjectStore::default());
    // Trust needs witnesses that carry their own IDs in their bytes.
    let ids = HandbookIds {
        deploy: seed(&bucket, DEPLOY, "01900000-0000-7000-9000-0000000000d1")?,
        runbook: seed(&bucket, RUNBOOK, "01900000-0000-7000-9000-0000000000d2")?,
        onboarding: seed(&bucket, ONBOARDING, "01900000-0000-7000-9000-0000000000d3")?,
    };
    Ok((bucket, ids))
}

fn seed(bucket: &FakeObjectStore, key: &str, id: &str) -> TestResult<PageId> {
    Ok(seed_page(key, PageId::require(id)?, None, |key, bytes| {
        bucket.seed(key, bytes);
    }))
}

fn assert_paths(snapshot: &PageIndex, paths: &[&str]) -> TestResult {
    let expected = paths
        .iter()
        .map(|path| page(path))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(snapshot.pages().len(), expected.len());
    assert_eq!(
        snapshot
            .pages()
            .iter()
            .map(|page| &page.path)
            .collect::<HashSet<_>>(),
        expected.iter().collect()
    );
    Ok(())
}

fn assert_live_ids(world: &ObjectAbsenceWorld, ids: &[PageId]) -> TestResult {
    let bindings = world.id_map().bindings()?;
    assert_eq!(bindings.len(), ids.len());
    assert_eq!(
        bindings
            .into_iter()
            .map(|row| row.id)
            .collect::<HashSet<_>>(),
        ids.iter().copied().collect()
    );
    Ok(())
}

fn assert_retired_ids(world: &ObjectAbsenceWorld, ids: &[PageId]) -> TestResult {
    let retired = world.id_map().retired_bindings()?;
    assert_eq!(retired.len(), ids.len());
    assert_eq!(
        retired
            .into_iter()
            .map(|row| row.id)
            .collect::<HashSet<_>>(),
        ids.iter().copied().collect()
    );
    Ok(())
}

fn assert_binding_status(world: &ObjectAbsenceWorld, status: BindingStatus) -> TestResult {
    assert_eq!(
        world
            .topology()
            .topology(&RootName::PRIMARY)?
            .map(|row| row.status),
        Some(status)
    );
    Ok(())
}

#[test]
fn a_fresh_install_nothing_at_risk_trusts_its_binding_and_serves_the_safe_case_and_not_the_same_as_the_others()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, ids) = handbook()?;
    let snapshot = world
        .boot(bucket, RootBinding::new(REAL), true)?
        .rebuild()?;

    // An empty at-risk set is safe to trust because the proof has no durable rows to retire.
    assert_binding_status(&world, BindingStatus::Trusted)?;
    assert_paths(&snapshot, &[DEPLOY, RUNBOOK, ONBOARDING])?;
    assert_live_ids(&world, &[ids.deploy, ids.runbook, ids.onboarding])?;
    world.close()
}

#[test]
fn a_wrong_empty_bucket_reaps_nothing_not_on_first_sight_not_on_the_second_poll_and_not_after_a_restart()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, ids) = handbook()?;
    world
        .boot(bucket, RootBinding::new(REAL), true)?
        .rebuild()?;
    let live = [ids.deploy, ids.runbook, ids.onboarding];

    // A successful empty LIST can describe a different bucket, so completeness alone is unsafe.
    let wrong = Arc::new(FakeObjectStore::default());
    world
        .boot(wrong.clone(), RootBinding::new(TYPO), true)?
        .rebuild()?;
    assert_live_ids(&world, &live)?;
    assert_retired_ids(&world, &[])?;
    assert_eq!(world.limbo().count(&RootName::PRIMARY), 3);

    // The second poll must honor the status even though the configured binding is now familiar.
    world.store()?.poll_once(|_| Ok(()))?;
    world.builder()?.rebuild()?;
    assert_retired_ids(&world, &[])?;
    assert_eq!(world.id_map().bindings()?.len(), 3);

    // Restart clears the in-memory generation. The unresolved status has to survive on disk.
    world.boot(wrong, RootBinding::new(TYPO), true)?.rebuild()?;
    assert_binding_status(&world, BindingStatus::Unresolved)?;
    assert_retired_ids(&world, &[])?;
    assert_live_ids(&world, &live)?;
    // Limbo means the pages' absence is unverified; the read boundary treats that as 503.
    assert_eq!(world.limbo().count(&RootName::PRIMARY), 3);
    world.close()
}

#[test]
fn a_wrong_bucket_with_identical_paths_but_different_content_does_not_become_trusted_and_displaces_nothing()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, ids) = handbook()?;
    world
        .boot(bucket, RootBinding::new(REAL), true)?
        .rebuild()?;

    // A stale copy can have the same LIST keys and ETags. Trust depends on the IDs in the bytes.
    let decoy = Arc::new(FakeObjectStore::default());
    seed(&decoy, DEPLOY, "01900000-0000-7000-9000-0000000000c1")?;
    seed(&decoy, RUNBOOK, "01900000-0000-7000-9000-0000000000c2")?;
    seed(&decoy, ONBOARDING, "01900000-0000-7000-9000-0000000000c3")?;
    world.boot(decoy, RootBinding::new(TYPO), true)?.rebuild()?;

    assert_binding_status(&world, BindingStatus::Unresolved)?;
    // A read can normally displace a binding without an absence proof. Protect incumbents here too.
    assert_retired_ids(&world, &[])?;
    assert_live_ids(&world, &[ids.deploy, ids.runbook, ids.onboarding])?;
    world.close()
}

#[test]
fn a_drained_bucket_under_a_trusted_binding_does_reap_an_ordinary_delete_has_to_converge()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, ids) = handbook()?;
    world
        .boot(bucket.clone(), RootBinding::new(REAL), true)?
        .rebuild()?;

    // A complete LIST of the same trusted bucket can attest to an ordinary operator deletion.
    bucket.remove(DEPLOY);
    bucket.remove(ONBOARDING);
    world.store()?.poll_once(|_| Ok(()))?;
    let snapshot = world.builder()?.rebuild()?;

    assert_paths(&snapshot, &[RUNBOOK])?;
    assert_live_ids(&world, &[ids.runbook])?;
    // The tombstones let a previously valid permalink report 410 and retain its provenance.
    assert_retired_ids(&world, &[ids.deploy, ids.onboarding])?;
    assert_eq!(world.limbo().count(&RootName::PRIMARY), 0);
    world.close()
}

#[test]
fn an_object_root_move_preserves_the_id_the_list_proves_absence_by_key_and_a_rename_is_what_changes_the_key()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, ids) = handbook()?;
    world
        .boot(bucket.clone(), RootBinding::new(REAL), true)?
        .rebuild()?;

    // A rename makes the old key absent, just as in a local scan. The same absence pass must
    // refute the proposed retirement when it reads the page's identity at the new key.
    bucket.remove(DEPLOY);
    seed_page(RENAMED_DEPLOY, ids.deploy, None, |key, bytes| {
        bucket.seed(key, bytes);
    });
    world.store()?.poll_once(|_| Ok(()))?;
    let snapshot = world.builder()?.rebuild()?;

    assert_paths(&snapshot, &[RENAMED_DEPLOY, RUNBOOK, ONBOARDING])?;
    assert_live_ids(&world, &[ids.deploy, ids.runbook, ids.onboarding])?;
    assert_retired_ids(&world, &[])?;
    assert_eq!(world.limbo().count(&RootName::PRIMARY), 0);
    world.close()
}

#[test]
fn an_object_rename_whose_get_fails_reaps_nothing_we_cannot_refute_what_we_did_not_read()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, ids) = handbook()?;
    world
        .boot(bucket.clone(), RootBinding::new(REAL), true)?
        .rebuild()?;
    assert_binding_status(&world, BindingStatus::Trusted)?;

    bucket.remove(DEPLOY);
    seed_page(RENAMED_DEPLOY, ids.deploy, None, |key, bytes| {
        bucket.seed(key, bytes);
    });
    // LIST succeeds, but only GET can supply the ID that would refute the old key's absence.
    // A transient failure leaves that witness out of the mirror until the next poll.
    bucket.set_before_get(|key| {
        let result = if key == RENAMED_DEPLOY {
            Err(ClientError::Transport(io::Error::other(
                "transient GET failure",
            )))
        } else {
            Ok(())
        };
        Box::pin(ready(result))
    });
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;
    let manifest = store
        .latest_manifest()
        .expect("the complete LIST was published");
    let renamed = page(RENAMED_DEPLOY)?;
    assert!(manifest.listed.contains(&renamed));
    assert!(!manifest.listed.contains(&page(DEPLOY)?));
    assert!(store.read(&renamed)?.is_none());
    assert!(!store.scan()?.complete);
    world.builder()?.rebuild()?;

    assert_retired_ids(&world, &[])?;
    assert!(
        world
            .id_map()
            .binding_in_root(&RootName::PRIMARY, ids.deploy)?
            .is_some()
    );
    // An unread page waits in limbo because the mirror cannot say it has gone.
    assert_eq!(world.limbo().count(&RootName::PRIMARY), 1);
    world.close()
}

#[test]
fn a_create_racing_a_paginated_list_is_never_reaped_the_boundary_is_the_rows_before_the_first_page()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, _) = handbook()?;
    bucket.set_page_size(Some(1));
    world
        .boot(bucket.clone(), RootBinding::new(REAL), true)?
        .rebuild()?;

    let racing = RootedPath {
        root: RootName::PRIMARY,
        path: page("guides/fresh.md")?,
    };
    let racing_id = PageId::require("01900000-0000-7000-9000-0000000000fa")?;
    let id_map = world.id_map().clone();
    let hook_path = racing.clone();
    // A new binding can arrive as LIST begins and be absent from all its pages. Reading rows
    // after pagination would let a listing cover a binding that it had no chance to see.
    bucket.set_on_network_op(move || {
        if id_map.find(&hook_path).unwrap().is_none() {
            assert_eq!(
                id_map
                    .bind(&hook_path, racing_id, true, &Supersession::none())
                    .unwrap(),
                BindOutcome::Bound
            );
        }
    });

    let calls = bucket.list_count();
    let store = world.store()?;
    store.poll_once(|_| Ok(()))?;
    assert_eq!(bucket.list_count(), calls + 3);
    let manifest = store
        .latest_manifest()
        .expect("the paginated LIST completed");
    assert_eq!(manifest.rows_at_start.len(), 3);
    assert!(
        !manifest
            .rows_at_start
            .iter()
            .any(|row| row.path == racing.path)
    );
    world.builder()?.rebuild()?;

    assert_retired_ids(&world, &[])?;
    assert_eq!(
        world.id_map().find(&racing)?.map(|row| row.id),
        Some(racing_id)
    );
    world.close()
}

#[test]
fn an_errored_list_page_publishes_no_generation_and_mints_no_proof_a_partial_manifest_is_not_a_smaller_corpus()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, ids) = handbook()?;
    bucket.set_page_size(Some(1));
    world
        .boot(bucket.clone(), RootBinding::new(REAL), true)?
        .rebuild()?;

    let store = world.store()?;
    let previous = store
        .latest_manifest()
        .expect("hydration published a complete LIST");
    bucket.remove(ONBOARDING);
    bucket.fail_list_call(bucket.list_count() + 2);

    // The first page cannot establish what the rest of the bucket holds.
    store.poll_once(|_| Ok(()))?;
    assert_eq!(store.latest_manifest(), Some(previous));
    world.builder()?.rebuild()?;
    assert_retired_ids(&world, &[])?;
    assert_eq!(world.id_map().bindings()?.len(), 3);

    // The same deletion converges once LIST reaches its end.
    store.poll_once(|_| Ok(()))?;
    world.builder()?.rebuild()?;
    assert_retired_ids(&world, &[ids.onboarding])?;
    world.close()
}

#[test]
fn an_object_roots_enabled_mirror_git_provider_is_never_asked_for_the_c4_absence_oracle_members_the_backend_gate()
-> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let (bucket, _) = handbook()?;
    world.boot(bucket, RootBinding::new(REAL), true)?;

    // Git history over a derived mirror can annotate pages. Its commits do not record
    // operator intent about bucket deletions, so it must never act as the absence oracle.
    let snapshot = world
        .builder_with(Arc::new(ThrowingGitOracleSpy), None)?
        .rebuild()?;
    assert_paths(&snapshot, &[DEPLOY, RUNBOOK, ONBOARDING])?;
    world.close()
}

/// Permits ordinary history reads and fails the test if the rebuild asks Git for absence evidence.
#[derive(Debug)]
struct ThrowingGitOracleSpy;

impl HistoryProvider for ThrowingGitOracleSpy {
    fn enabled(&self) -> bool {
        true
    }

    fn current_head(&self) -> Option<String> {
        panic!("an object root must never ask Git for current_head")
    }

    fn is_ancestor(&self, _: &str, _: &str) -> bool {
        panic!("an object root must never ask Git for is_ancestor")
    }

    fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
        panic!("an object root must never ask Git for deleted_in")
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
