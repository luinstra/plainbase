//! A scan proves the pages it read. It does not prove that the pages it did not read are deleted.
//!
//! Each test reproduces a case that once destroyed durable state and now destroys nothing. An absence proof is the
//! only thing that can authorize a deletion, and the absence world's roots start unobserved, so no scan here earns
//! one unless a test declares a watcher: the other tests that retire anything mint a proof by hand.
//!
//! The cost is pinned too: a legitimate delete on a root nobody is watching does not converge. Safety comes from
//! refusing to guess, and convergence comes back only with evidence.
//!
//! An unknown absence is never a fact either, including one that arrives through the read rather than the walk: a
//! page whose bytes a store cannot produce while the durable index still binds it ends every path in "come back
//! later", never in "it's gone".

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use indexmap::IndexSet;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentRead, ContentStat, ContentStore, CreateResult, ScanResult,
    StoreRead, TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::EditGrant;
use plainbase_domain::repository::{
    BindOutcome, DirtyPageRepository, IdMapRepository, RetirementRepository, Stage, StoreError,
    Supersession,
};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingRef, GitCheckpointAdvance, ObservationEpoch,
    ObservationId, RootConvergence, RootName, RootedPageId, RootedPath,
};
use plainbase_domain::search::SearchProvider;
use plainbase_domain::service::{
    AbsenceClassifier, AdoptionPass, AdoptionPassError, AdoptionPassPorts, AdoptionPassSource,
    CitationFactory, FrontmatterPatcher, IndexBuilder, Mode, PageIdentityService, PassStamps,
    RootLossClassifier, RootStoreError, SearchIndexer, UuidV7IdProvider,
};
use plainbase_fs::LocalContentStore;
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightRetirementRepository, query};
use plainbase_testkit::{
    AbsenceBuilderOptions, AbsenceWorld, IndexHarness, IndexHarnessOptions, allow_all_policies,
    write_page,
};
use rusqlite::named_params;

type FixtureResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
type TestResult = FixtureResult<()>;

/// Runs `block` over fresh main and extra trees, removed on every exit.
fn with_absence_trees(block: impl FnOnce(&Path, &Path) -> TestResult) -> TestResult {
    let main = tempfile::Builder::new()
        .prefix("plainbase-absence-main")
        .tempdir()?;
    let extra = tempfile::Builder::new()
        .prefix("plainbase-absence-extra")
        .tempdir()?;
    block(main.path(), extra.path())
}

/// A builder whose extra root is a plain store over `extra_dir`, constructed now, so it binds to the tree as it
/// stands at this call.
fn new_builder(
    world: &AbsenceWorld,
    extra_dir: &Path,
    search_indexer: Option<Arc<SearchIndexer>>,
) -> FixtureResult<IndexBuilder> {
    let extra_store = LocalContentStore::new(extra_dir.to_owned())?;
    builder_over(world, Arc::new(extra_store), search_indexer)
}

/// A builder whose extra root is `extra_store`.
fn builder_over(
    world: &AbsenceWorld,
    extra_store: Arc<dyn ContentStore>,
    search_indexer: Option<Arc<SearchIndexer>>,
) -> FixtureResult<IndexBuilder> {
    Ok(world.builder(
        world.local_sources(extra_store)?,
        AbsenceBuilderOptions {
            search_indexer,
            ..AbsenceBuilderOptions::default()
        },
    )?)
}

/// The live path of `id` when exactly one root holds it, else `None`.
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

/// Retires `id` at `path` in the primary root with an operator proof.
// A retirement manufactured for setup: no scan ran, so this observation saw nothing. An operator proof is not an
// inference from not seeing, so no witness could refute it anyway.
fn retire_by_operator(
    world: &AbsenceWorld,
    path: &str,
    id: PageId,
) -> FixtureResult<IndexSet<RootedPageId>> {
    apply(world, operator_proof(world, path, id)?, &HashSet::new())
}

/// An operator proof for `id` at `path` in the primary root, stamped with the root's current tokens.
fn operator_proof(world: &AbsenceWorld, path: &str, id: PageId) -> FixtureResult<AbsenceProof> {
    let root = RootName::PRIMARY;
    Ok(AbsenceProof::accepted(
        root.clone(),
        AcceptedSource::Operator,
        world.retirements.observation(&root)?,
        world.retirements.binding_epoch(&root)?,
        IndexSet::from([BindingRef {
            path: TreePath::require(path)?,
            id,
        }]),
    )?)
}

/// An inferred EPOCH proof for `id` at `path` in the primary root, stamped with that root's current tokens.
// Only an observation epoch can produce an EPOCH confirmation, so one is earned on a separate, disposable token store
// whose token is set so that observing and establishing (each revokes once) land on the stamped observation. The
// world's own tokens stay untouched, and the proof carries exactly the stamps and covers chosen here.
fn epoch_proof(world: &AbsenceWorld, path: &str, id: PageId) -> FixtureResult<AbsenceProof> {
    let root = &RootName::PRIMARY;
    let observation = world.retirements.observation(root)?;
    let binding_epoch = world.retirements.binding_epoch(root)?;
    let covers = IndexSet::from([BindingRef {
        path: TreePath::require(path)?,
        id,
    }]);
    let tokens = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    tokens.autocommit(|c| {
        c.execute(
            query("RootObservation", "upsertObservation")?,
            named_params! {
                ":root": root.value(),
                ":observationId": observation.value().wrapping_sub(2),
            },
        )
        .map_err(|error| StoreError::caused_by(error.to_string(), error))
    })?;
    let epochs = ObservationEpoch::new(
        Arc::new(SqlDelightRetirementRepository::new(tokens.clone())),
        Arc::new(RootConvergence::new()),
    );
    epochs.observing(root)?;
    if epochs.establish(root)? != Some(observation) {
        return Err("the disposable epoch did not open under the stamped observation".into());
    }
    let stamps = PassStamps::for_tests(
        HashMap::new(),
        HashMap::from([(root.clone(), binding_epoch)]),
    );
    let paths: HashSet<TreePath> = covers.iter().map(|binding| binding.path.clone()).collect();
    // The first scan witnesses the covered paths; the second does not see them, which the unbroken epoch confirms.
    if epochs
        .scanned(&stamps, root, &paths, &HashSet::new(), &covers)?
        .is_some()
    {
        return Err("a scan that witnessed the covered paths confirmed them gone".into());
    }
    let confirmation = epochs
        .scanned(&stamps, root, &HashSet::new(), &HashSet::new(), &covers)?
        .ok_or("the unbroken epoch did not confirm the unseen paths")?;
    drop(epochs);
    tokens.close()?;
    Ok(AbsenceProof::epoch(&stamps, root.clone(), confirmation))
}

/// Applies `proof` through the world's real retirement store, with no checkpoint advance and no root unavailable.
fn apply(
    world: &AbsenceWorld,
    proof: AbsenceProof,
    witnessed: &HashSet<RootedPageId>,
) -> FixtureResult<IndexSet<RootedPageId>> {
    Ok(world
        .retirements
        .apply_proofs(&[proof], witnessed, &HashSet::new, &[])?)
}

/// Applies a checkpoint advance alone, with no proofs, through the world's real retirement store.
fn apply_advance(
    world: &AbsenceWorld,
    observation_id: ObservationId,
    head: &str,
) -> FixtureResult<IndexSet<RootedPageId>> {
    let advance = GitCheckpointAdvance {
        root: RootName::PRIMARY,
        observation_id,
        binding_epoch: world.retirements.binding_epoch(&RootName::PRIMARY)?,
        head: head.to_owned(),
    };
    Ok(world
        .retirements
        .apply_proofs(&[], &HashSet::new(), &HashSet::new, &[advance])?)
}

fn extra_root() -> FixtureResult<RootName> {
    Ok(RootName::require("extra")?)
}

fn rooted_path(root: &RootName, path: &str) -> FixtureResult<RootedPath> {
    Ok(RootedPath {
        root: root.clone(),
        path: TreePath::require(path)?,
    })
}

fn primary(id: PageId) -> RootedPageId {
    RootedPageId {
        root: RootName::PRIMARY,
        id,
    }
}

/// Root names in sorted order, for comparisons where the store's row order is not a contract.
fn sorted_names(roots: &[RootName]) -> Vec<&str> {
    let mut names: Vec<&str> = roots.iter().map(RootName::value).collect();
    names.sort_unstable();
    names
}

// The handbook decoy, and its blast radius.

#[test]
fn the_handbook_decoy_a_3_page_scan_of_a_different_tree_reaps_nothing_from_the_497_rows_it_cannot_see()
-> TestResult {
    with_absence_trees(|main_dir, handbook_dir| {
        // The real corpus: 500 pages, indexed, durable rows written for every one of them.
        for i in 0..500 {
            write_page(
                handbook_dir,
                &format!("h/page-{i}.md"),
                &format!("# Page {i}\n\nbody\n"),
            )?;
        }
        write_page(main_dir, "guides/deploy.md", "# Deploy\n\nbody\n")?;
        let world = AbsenceWorld::new(main_dir, handbook_dir)?;
        let extra = extra_root()?;
        let warm = new_builder(&world, handbook_dir, Some(world.indexer.clone()))?.rebuild()?;
        let corpus: Vec<PageId> = warm
            .section(&extra)
            .pages
            .iter()
            .map(|page| page.id)
            .collect();
        assert_eq!(corpus.len(), 500);

        // The decoy. The volume is gone, and a container runtime (or a restore that has not finished, or an
        // operator) has left three files at the mount point. Every path predicate passes, the scan is complete and
        // the tree is readable, and it is not the corpus. A rule that trusted any non-empty complete scan would give
        // those three files delete authority over every row they do not name.
        fs::remove_dir_all(handbook_dir)?;
        fs::create_dir_all(handbook_dir)?;
        for i in 0..3 {
            write_page(
                handbook_dir,
                &format!("decoy-{i}.md"),
                &format!("# Decoy {i}\n\nbody\n"),
            )?;
        }

        let cold = new_builder(&world, handbook_dir, Some(world.indexer.clone()))?;
        let snapshot = cold.rebuild()?;

        assert_eq!(
            snapshot.section(&extra).pages.len(),
            3,
            "the three files it can read are served: a broken view still serves what it holds"
        );
        let extra_bindings = world
            .id_map
            .bindings()?
            .iter()
            .filter(|binding| binding.path.root == extra)
            .count();
        // The 500 corpus pages plus the 3 decoys.
        assert_eq!(
            extra_bindings, 503,
            "the id_map bindings are the permalinks: pages that still exist must keep theirs"
        );
        assert!(
            world.id_map.retired_bindings()?.is_empty(),
            "the id_map bindings are the permalinks: pages that still exist must keep theirs"
        );
        let checkpointed: HashSet<PageId> = world
            .checkpoints
            .load()
            .keys()
            .map(|rooted| rooted.id)
            .collect();
        assert!(
            corpus.iter().all(|id| checkpointed.contains(id)),
            "the checkpoint rows, the down-time-move alias fact, survive a view they were not in"
        );
        let indexed: HashSet<PageId> = world
            .engine
            .indexed_state()?
            .keys()
            .map(|rooted| rooted.id)
            .collect();
        assert!(
            corpus.iter().all(|id| indexed.contains(id)),
            "and the search rows, which the sync listener deletes off the very same authority"
        );
        assert_eq!(
            world.limbo.count(&extra),
            500,
            "every unaccounted row is in limbo: carried, not destroyed, and self-healing on return"
        );
        drop(cold);
        world.close()
    })
}

#[test]
fn partial_restore_40_pages_of_1000_come_back_and_the_other_960_rows_survive_it() -> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        for i in 0..1000 {
            write_page(
                extra_dir,
                &format!("p/page-{i}.md"),
                &format!("# Page {i}\n\nbody\n"),
            )?;
        }
        write_page(main_dir, "guides/deploy.md", "# Deploy\n\nbody\n")?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let extra = extra_root()?;
        new_builder(&world, extra_dir, Some(world.indexer.clone()))?.rebuild()?;

        // The restore is still running and 40 files are back. A pass that reads "960 pages deleted" here deletes
        // them for real, and the restore then finishes into an index that has forgotten them.
        fs::remove_dir_all(extra_dir)?;
        fs::create_dir_all(extra_dir)?;
        for i in 0..40 {
            write_page(
                extra_dir,
                &format!("p/page-{i}.md"),
                &format!("# Page {i}\n\nbody\n"),
            )?;
        }

        new_builder(&world, extra_dir, Some(world.indexer.clone()))?.rebuild()?;

        let extra_bindings = world
            .id_map
            .bindings()?
            .iter()
            .filter(|binding| binding.path.root == extra)
            .count();
        assert_eq!(extra_bindings, 1000);
        assert!(world.id_map.retired_bindings()?.is_empty());
        // The 1000 extra pages plus main's page.
        assert_eq!(world.checkpoints.load().len(), 1001);
        assert_eq!(world.limbo.count(&extra), 960);
        world.close()
    })
}

#[test]
fn limbo_self_heals_on_reappearance_the_restore_finishes_and_no_code_runs() -> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        for i in 0..10 {
            write_page(
                extra_dir,
                &format!("p/page-{i}.md"),
                &format!("# Page {i}\n\nbody\n"),
            )?;
        }
        write_page(main_dir, "guides/deploy.md", "# Deploy\n\nbody\n")?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let extra = extra_root()?;
        // One builder: a running server watching the tree go and come back. A restart into the outage is the
        // decoy case above.
        let builder = new_builder(&world, extra_dir, Some(world.indexer.clone()))?;
        builder.rebuild()?;
        let ids: Vec<PageId> = world
            .id_map
            .bindings()?
            .into_iter()
            .filter(|binding| binding.path.root == extra)
            .map(|binding| binding.id)
            .collect();

        // The contents go and the mount point stays, its inode unchanged, so this is a root that is demonstrably
        // still there and simply cannot show us its pages. A half-finished restore, a failed submount and an
        // emptied tree all arrive in this shape, and the pass cannot tell them apart.
        fs::remove_dir_all(extra_dir.join("p"))?;
        builder.rebuild()?;
        assert_eq!(world.limbo.count(&extra), 10);

        // The mount comes back, byte for byte. No operator ceremony, no reconcile, no restart.
        for i in 0..10 {
            write_page(
                extra_dir,
                &format!("p/page-{i}.md"),
                &format!("# Page {i}\n\nbody\n"),
            )?;
        }
        let healed = builder.rebuild()?;

        assert_eq!(world.limbo.count(&extra), 0);
        let healed_ids: HashSet<PageId> = healed
            .section(&extra)
            .pages
            .iter()
            .map(|page| page.id)
            .collect();
        assert!(
            ids.iter().all(|id| healed_ids.contains(id)),
            "the pages come back with the ids they left with: path-keyed identity, unbroken"
        );
        drop(builder);
        world.close()
    })
}

// Inode reuse, and the zero-page scan.

#[test]
fn inode_reuse_a_zero_page_scan_reaps_nothing_and_this_process_saw_the_corpus_once_is_not_evidence()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        write_page(main_dir, "guides/deploy.md", "# Deploy\n\nbody\n")?;
        write_page(extra_dir, "notes/rollback.md", "# Rollback\n\nbody\n")?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let rollback_path = rooted_path(&extra_root()?, "notes/rollback.md")?;
        // The pass sees the corpus with its own eyes. That must not admit the root to delete authority for good:
        // it is a snapshot from one moment cashed at a later one, and a later zero-page scan of a replaced tree
        // (ext4 reuses a directory inode on delete and recreate) would inherit it.
        let builder = new_builder(&world, extra_dir, Some(world.indexer.clone()))?;
        let rollback = builder.rebuild()?.by_path()[&rollback_path].id;

        // Same process, same builder, same inode, and now an empty tree.
        fs::remove_file(extra_dir.join("notes/rollback.md"))?;
        fs::remove_dir(extra_dir.join("notes"))?;
        builder.rebuild()?;

        let clue = "having once seen a corpus is not a licence to believe it is gone now";
        assert_eq!(
            live_path_of(world.id_map.as_ref(), rollback)?,
            Some(rollback_path),
            "{clue}"
        );
        assert!(
            world
                .checkpoints
                .load()
                .keys()
                .any(|rooted| rooted.id == rollback),
            "{clue}"
        );
        assert!(
            world
                .engine
                .indexed_state()?
                .keys()
                .any(|rooted| rooted.id == rollback),
            "{clue}"
        );
        drop(builder);
        world.close()
    })
}

// The honest cost, said out loud.

#[test]
fn a_legitimate_delete_on_a_root_nobody_is_watching_does_not_converge_it_lands_in_limbo_and_only_evidence_buys_it_back()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        write_page(main_dir, "guides/deploy.md", "# Deploy\n\nbody\n")?;
        write_page(extra_dir, "notes/rollback.md", "# Rollback\n\nbody\n")?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let extra = extra_root()?;
        // No `world.observe`, and that is the subject: with no watcher there is no observation, so two scans with an
        // `rm` between them are just two scans, the same pair a failed submount produces. An operator's delete
        // converges through an unbroken observation epoch, and an unwatched root has none to converge through.
        let builder = new_builder(&world, extra_dir, Some(world.indexer.clone()))?;
        let rollback = builder.rebuild()?.by_path()[&rooted_path(&extra, "notes/rollback.md")?].id;

        fs::remove_file(extra_dir.join("notes/rollback.md"))?;
        let snapshot = builder.rebuild()?;

        assert!(
            snapshot.section(&extra).pages.is_empty(),
            "the page leaves the snapshot immediately: what does not happen is the durable reap"
        );
        assert!(live_path_of(world.id_map.as_ref(), rollback)?.is_some());
        assert!(world.limbo.holds(&extra, rollback));
        drop(builder);
        world.close()
    })
}

// The supersession gate on a bind.

#[test]
fn a_copied_id_in_another_root_does_not_steal_an_unwitnessed_unmaterialized_incumbent_root_scoping_protects_it()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        write_page(main_dir, "placeholder.md", "# P\n")?;
        // The incumbent carries no id in its file, so its id_map row is the sole record that it ever had one.
        write_page(extra_dir, "notes/rollback.md", "# Rollback\n\nbody\n")?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let extra = extra_root()?;
        let rollback_path = rooted_path(&extra, "notes/rollback.md")?;
        let stolen = new_builder(&world, extra_dir, None)?.rebuild()?.by_path()[&rollback_path].id;
        assert_eq!(
            world
                .id_map
                .find(&rollback_path)?
                .map(|binding| binding.materialized),
            Some(false)
        );

        // Extra's disk is a broken view (an empty mount point). Someone pastes a copy of the page, with the id in its
        // frontmatter, into main. A key-complete bind that crossed roots would hard-delete extra's row, a cross-root
        // steal. The bind is root-scoped and cannot touch another root's binding, so extra's sole record survives
        // untouched, and main simply holds its own copy of the id.
        fs::remove_file(extra_dir.join("notes/rollback.md"))?;
        write_page(
            main_dir,
            "pasted.md",
            &format!(
                "---\nid: {}\ntitle: Pasted\n---\n\n# Pasted\n",
                stolen.value()
            ),
        )?;

        let snapshot = new_builder(&world, extra_dir, None)?.rebuild()?;

        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra, stolen)?
                .map(|binding| binding.path),
            Some(rollback_path),
            "the unobservable incumbent keeps its binding: a bind in another root never removes it"
        );
        let clue =
            "main's copy simply holds the id in its own root: a legal per-root duplicate, no steal";
        let pasted = snapshot.page_at(&primary(stolen)).expect(clue);
        assert_eq!(pasted.path.value(), "pasted.md", "{clue}");
        assert_eq!(
            sorted_names(&world.id_map.roots_holding_id(stolen)?),
            ["docs", "extra"],
            "{clue}"
        );
        world.close()
    })
}

// The other side of the gate under per-root identity. A materialized incumbent's id lives in its file, so a file
// elsewhere carrying that id may well be this page, moved. A bind is root-scoped: it never removes another root's
// binding, so a copy cannot steal at all. The id becomes a legal per-root duplicate (main holds its copy, extra keeps
// its own binding), and when the root returns both pages are present and both witnessed, with no contest to settle
// because nothing was ever stolen.
#[test]
fn a_materialized_copy_in_another_root_does_not_steal_the_id_the_bind_is_root_scoped_so_both_roots_keep_it()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let page = format!(
            "---\nid: {}\ntitle: Rollback\n---\n\n# Rollback\n",
            id.value()
        );
        write_page(main_dir, "placeholder.md", "# P\n")?;
        // Materialized: the id is in the file.
        write_page(extra_dir, "notes/rollback.md", &page)?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let extra = extra_root()?;
        let home = rooted_path(&extra, "notes/rollback.md")?;
        assert_eq!(
            new_builder(&world, extra_dir, None)?.rebuild()?.by_path()[&home].id,
            id
        );

        // Extra's file goes, and a copy carrying the id lands in main. The root-scoped bind gives main the id in its
        // own root and leaves extra's binding untouched.
        fs::remove_file(extra_dir.join("notes/rollback.md"))?;
        write_page(main_dir, "pasted.md", &page)?;
        let snapshot = new_builder(&world, extra_dir, None)?.rebuild()?;

        // Main's own id.
        let pasted = snapshot
            .page_at(&primary(id))
            .expect("main holds its own copy of the id");
        assert_eq!(pasted.path.value(), "pasted.md");
        // Extra's binding was never stolen.
        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra, id)?
                .map(|binding| binding.path),
            Some(home)
        );
        // Both roots hold the id in the map: a legal per-root duplicate, no steal.
        assert_eq!(
            sorted_names(&world.id_map.roots_holding_id(id)?),
            ["docs", "extra"]
        );
        world.close()
    })
}

// Tombstones.

#[test]
fn an_external_id_change_tombstones_the_displaced_id_p_root_old_id_is_410_able_not_a_404()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let old = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let new = PageId::require("0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01")?;
        write_page(
            main_dir,
            "guides/deploy.md",
            &format!("---\nid: {}\ntitle: Deploy\n---\n\n# Deploy\n", old.value()),
        )?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let builder = new_builder(&world, extra_dir, None)?;
        let first = builder.rebuild()?;
        let deployed = first
            .page_at(&primary(old))
            .expect("the old id is published");
        assert_eq!(deployed.path.value(), "guides/deploy.md");

        // The user edits the frontmatter. This is a displacement, not an absence: we are looking at the file, and it
        // no longer carries the old id. No proof is needed, but the old id must not simply vanish, or every citation
        // to it degrades to "that page never existed".
        write_page(
            main_dir,
            "guides/deploy.md",
            &format!("---\nid: {}\ntitle: Deploy\n---\n\n# Deploy\n", new.value()),
        )?;
        let second = builder.rebuild()?;
        let redeployed = second
            .page_at(&primary(new))
            .expect("the new id is published");
        assert_eq!(redeployed.path.value(), "guides/deploy.md");

        assert_eq!(live_path_of(world.id_map.as_ref(), old)?, None);
        let tombstone = world
            .id_map
            .retired_at(&RootName::PRIMARY, old)?
            .expect("the displaced id is tombstoned");
        assert_eq!(
            tombstone.path,
            rooted_path(&RootName::PRIMARY, "guides/deploy.md")?
        );
        drop(builder);
        world.close()
    })
}

#[test]
fn path_reuse_preserves_the_old_permalink_a_different_page_at_the_same_path_takes_a_fresh_id_the_tombstone_stands()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let old = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        write_page(
            main_dir,
            "guides/deploy.md",
            &format!("---\nid: {}\ntitle: Deploy\n---\n\n# Deploy\n", old.value()),
        )?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let builder = new_builder(&world, extra_dir, None)?;
        builder.rebuild()?;

        // A page is deleted and a different one is later created at the same path. A `retired_at` flag on id_map
        // would collide with its own tombstone and destroy it, so /p/{root}/{oldId} would answer 404, which is
        // exactly the harm soft retirement exists to prevent. Tombstones live outside the live key space, keyed by
        // id, so path reuse is a non-event.
        assert_eq!(
            retire_by_operator(&world, "guides/deploy.md", old)?,
            IndexSet::from([primary(old)])
        );

        write_page(
            main_dir,
            "guides/deploy.md",
            "# A totally different page\n\nbody\n",
        )?;
        let snapshot = builder.rebuild()?;

        let deploy = rooted_path(&RootName::PRIMARY, "guides/deploy.md")?;
        assert_ne!(snapshot.by_path()[&deploy].id, old);
        assert_eq!(
            world
                .id_map
                .retired_at(&RootName::PRIMARY, old)?
                .map(|tombstone| tombstone.path),
            Some(deploy),
            "/p/{{root}}/{{oldId}} must still answer 410 GONE, naming where the page used to live"
        );
        drop(builder);
        world.close()
    })
}

#[test]
fn a_copied_file_carrying_a_retired_id_does_not_steal_it_a_tombstoned_id_is_reserved_forever()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let retired_id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        write_page(
            main_dir,
            "guides/deploy.md",
            &format!(
                "---\nid: {}\ntitle: Deploy\n---\n\n# Deploy\n",
                retired_id.value()
            ),
        )?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let builder = new_builder(&world, extra_dir, None)?;
        builder.rebuild()?;
        retire_by_operator(&world, "guides/deploy.md", retired_id)?;
        fs::remove_file(main_dir.join("guides/deploy.md"))?;

        // A restore from an old backup, or a paste, carrying the retired id in its frontmatter. If it took the id,
        // /p/{root}/{id} would silently redirect to the wrong document: strictly worse than the 404 the tombstone
        // prevents, because a dead link announces itself and a live wrong one does not.
        write_page(
            main_dir,
            "restored/copy.md",
            &format!(
                "---\nid: {}\ntitle: Copy\n---\n\n# Copy\n",
                retired_id.value()
            ),
        )?;
        let snapshot = builder.rebuild()?;

        let copy = rooted_path(&RootName::PRIMARY, "restored/copy.md")?;
        assert_ne!(snapshot.by_path()[&copy].id, retired_id);
        assert_eq!(live_path_of(world.id_map.as_ref(), retired_id)?, None);
        assert!(
            world
                .id_map
                .retired_at(&RootName::PRIMARY, retired_id)?
                .is_some()
        );
        drop(builder);
        world.close()
    })
}

#[test]
fn a_page_returning_to_its_own_root_path_reclaims_its_retired_id_the_one_return_that_carries_its_own_evidence()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let page = format!("---\nid: {}\ntitle: Deploy\n---\n\n# Deploy\n", id.value());
        write_page(main_dir, "guides/deploy.md", &page)?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let builder = new_builder(&world, extra_dir, None)?;
        builder.rebuild()?;
        retire_by_operator(&world, "guides/deploy.md", id)?;
        assert!(world.id_map.retired_at(&RootName::PRIMARY, id)?.is_some());

        // It came home: same root, same path, same id in the file. That is the one case a return can be told from a
        // paste, so it is the only case that un-retires.
        write_page(main_dir, "guides/deploy.md", &page)?;
        let snapshot = builder.rebuild()?;
        let home = snapshot
            .page_at(&primary(id))
            .expect("the returning page is published under its id");
        assert_eq!(home.path.value(), "guides/deploy.md");

        assert!(world.id_map.retired_at(&RootName::PRIMARY, id)?.is_none());
        assert_eq!(
            live_path_of(world.id_map.as_ref(), id)?,
            Some(rooted_path(&RootName::PRIMARY, "guides/deploy.md")?)
        );
        drop(builder);
        world.close()
    })
}

#[test]
fn an_unmaterialized_binding_survives_a_wrong_reap_the_case_where_a_hard_delete_would_have_been_forever()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        write_page(main_dir, "placeholder.md", "# P\n")?;
        write_page(
            extra_dir,
            "notes/loose.md",
            "# Loose\n\nno id in the file at all\n",
        )?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let loose = rooted_path(&extra_root()?, "notes/loose.md")?;
        let id = new_builder(&world, extra_dir, None)?.rebuild()?.by_path()[&loose].id;
        assert_eq!(
            world
                .id_map
                .find(&loose)?
                .map(|binding| binding.materialized),
            Some(false)
        );

        fs::remove_dir_all(extra_dir)?;
        fs::create_dir_all(extra_dir)?;
        new_builder(&world, extra_dir, None)?.rebuild()?;

        assert_eq!(
            live_path_of(world.id_map.as_ref(), id)?,
            Some(loose),
            "this row is the only record the path ever had this id: hard-delete it and the permalink dies with it"
        );
        world.close()
    })
}

// Freshness, and the one transaction boundary.

#[test]
fn a_revocation_committed_before_the_reap_transaction_yields_zero_deletes() -> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        write_page(
            main_dir,
            "guides/deploy.md",
            &format!("---\nid: {}\ntitle: Deploy\n---\n\n# Deploy\n", id.value()),
        )?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        new_builder(&world, extra_dir, None)?.rebuild()?;

        // A proof is minted from an observation, and then the observation is revoked (a restart, a watcher break, a
        // rebind: all the same fact, we are no longer looking at what we were looking at). Revocation is a write to
        // the same app database the reap re-reads inside its own transaction, so the compare fails and the licence is
        // worth nothing.
        let proof = epoch_proof(&world, "guides/deploy.md", id)?;
        world.retirements.revoke(&RootName::PRIMARY)?;

        assert!(apply(&world, proof, &HashSet::new())?.is_empty());
        assert_eq!(
            live_path_of(world.id_map.as_ref(), id)?,
            Some(rooted_path(&RootName::PRIMARY, "guides/deploy.md")?)
        );
        assert!(world.id_map.retired_at(&RootName::PRIMARY, id)?.is_none());
        world.close()
    })
}

#[test]
fn a_proof_minted_for_root_a_cannot_retire_anything_in_root_b_no_cross_root_replay() -> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        // The same relative path and the same id can live in both roots, so the replay this guards against is a proof
        // for one root whose (path, id) pair names a binding that lives in another. A binding reference carries no
        // root; the proof's root is the only thing standing between it and root B's row.
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        write_page(main_dir, "placeholder.md", "# P\n")?;
        write_page(
            extra_dir,
            "notes/rollback.md",
            &format!(
                "---\nid: {}\ntitle: Rollback\n---\n\n# Rollback\n",
                id.value()
            ),
        )?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        new_builder(&world, extra_dir, None)?.rebuild()?;

        // Minted for main, but naming extra's binding.
        let for_root_a = epoch_proof(&world, "notes/rollback.md", id)?;

        assert!(apply(&world, for_root_a, &HashSet::new())?.is_empty());
        assert_eq!(
            live_path_of(world.id_map.as_ref(), id)?,
            Some(rooted_path(&extra_root()?, "notes/rollback.md")?)
        );
        world.close()
    })
}

// A live X in root B must not refute root A's legitimate retirement of X. A witness keyed by the bare id let B holding
// X live wedge (A, X) in limbo for good, with its git range consumed. The witness is keyed by (root, id), so only
// (A, X) refutes the retirement of (A, X), and (B, X) never does.
#[test]
fn a_live_x_in_root_b_does_not_refute_root_as_retirement_of_x_the_per_root_witness_r11_wedge_fix()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let x = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let page = format!("---\nid: {}\ntitle: X\n---\n\n# X\n", x.value());
        // Root A (main) holds X live.
        write_page(main_dir, "guides/a.md", &page)?;
        // Root B (extra) holds the same X live, which is legal per root.
        write_page(extra_dir, "notes/b.md", &page)?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let extra = extra_root()?;
        new_builder(&world, extra_dir, None)?.rebuild()?;

        // A legitimate inferred absence for A's copy, applied with a witness that carries B's live observation of X,
        // (extra, X) and not (main, X). A global witness would let B's live X refute it and nothing would reap; the
        // per-root witness does not match (main, X), so A's retirement lands.
        let proof = epoch_proof(&world, "guides/a.md", x)?;
        let witnessed = HashSet::from([RootedPageId {
            root: extra.clone(),
            id: x,
        }]);
        assert_eq!(
            apply(&world, proof, &witnessed)?,
            IndexSet::from([primary(x)])
        );

        // A is tombstoned, and B is still live.
        assert!(world.id_map.retired_at(&RootName::PRIMARY, x)?.is_some());
        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra, x)?
                .map(|binding| binding.path),
            Some(rooted_path(&extra, "notes/b.md")?)
        );
        world.close()
    })
}

#[test]
fn seeing_the_page_refutes_an_inferred_absence_and_refutes_a_caused_one_not_at_all_the_fault_line_is_the_source()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let id = PageId::require("0197c4d5-1a2b-7c3d-8e4f-5a6b7c8d9e01")?;
        write_page(
            main_dir,
            "guides/deploy.md",
            &format!("---\nid: {}\ntitle: Deploy\n---\n\n# Deploy\n", id.value()),
        )?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        new_builder(&world, extra_dir, None)?.rebuild()?;
        let witnessed = HashSet::from([primary(id)]);

        // The witness says we read this id. For an EPOCH proof that is a contradiction: the absence was inferred from
        // a gap in what we observed, and the page turns out to be one of the things we observed.
        let clue = "an inferred absence is a conclusion from not seeing, so seeing refutes it";
        let inferred = epoch_proof(&world, "guides/deploy.md", id)?;
        assert!(apply(&world, inferred, &witnessed)?.is_empty(), "{clue}");
        assert!(
            world.id_map.retired_at(&RootName::PRIMARY, id)?.is_none(),
            "{clue}"
        );

        // For an operator proof it is not a contradiction, because that proof never claimed to have inferred anything:
        // a human read the exact reap set and signed it. If a witness could veto this, a stale copy of a page an
        // operator deliberately deleted would block the delete forever, and `reconcile` would be refused by the very
        // copy it was run to resolve. The same holds for an API delete: "we caused this" is not an observation, so no
        // observation can refute it.
        let clue = "a caused or accepted absence is not an inference, so no amount of looking can refute it";
        let accepted = operator_proof(&world, "guides/deploy.md", id)?;
        assert_eq!(
            apply(&world, accepted, &witnessed)?,
            IndexSet::from([primary(id)]),
            "{clue}"
        );
        assert!(
            world.id_map.retired_at(&RootName::PRIMARY, id)?.is_some(),
            "{clue}"
        );
        world.close()
    })
}

#[test]
fn a_proof_whose_binding_no_longer_carries_that_id_retires_nothing_the_page_at_that_path_is_someone_elses_now()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let other = PageId::require("0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01")?;
        write_page(
            main_dir,
            "guides/deploy.md",
            &format!("---\nid: {}\ntitle: Deploy\n---\n\n# Deploy\n", id.value()),
        )?;
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        new_builder(&world, extra_dir, None)?.rebuild()?;
        // A stale (path, id) pair.
        let proof = epoch_proof(&world, "guides/deploy.md", other)?;

        assert!(apply(&world, proof, &HashSet::new())?.is_empty());
        assert_eq!(
            live_path_of(world.id_map.as_ref(), id)?,
            Some(rooted_path(&RootName::PRIMARY, "guides/deploy.md")?)
        );
        world.close()
    })
}

// The bind gate, at the repository boundary.

#[test]
fn bind_refuses_a_retired_id_for_another_page_of_the_same_root_the_tombstone_reservation_is_per_root_c5()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let extra = extra_root()?;
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let home = rooted_path(&RootName::PRIMARY, "guides/deploy.md")?;
        let none = Supersession::none();
        assert_eq!(
            world.id_map.bind(&home, id, true, &none)?,
            BindOutcome::Bound
        );
        retire_by_operator(&world, "guides/deploy.md", id)?;

        // A thief in the same root (main) is refused: main's tombstone reserves the id for the page that earned it.
        let thief = rooted_path(&RootName::PRIMARY, "copy.md")?;
        assert_eq!(
            world.id_map.bind(&thief, id, true, &none)?,
            BindOutcome::Refused {
                id,
                held_by: home.clone(),
                retired: true
            }
        );
        let clue = "a refused bind writes nothing: the claimant is left to mint fresh, and nothing is destroyed";
        assert!(world.id_map.find(&thief)?.is_none(), "{clue}");
        assert!(
            world.id_map.retired_at(&RootName::PRIMARY, id)?.is_some(),
            "{clue}"
        );
        // A page in another root is not refused: the tombstone is root-scoped and reserves the id for main only, since
        // the same id is legal in a different root. Extra's own claim stands.
        let foreign = rooted_path(&extra, "copy.md")?;
        assert_eq!(
            world.id_map.bind(&foreign, id, true, &none)?,
            BindOutcome::Bound
        );
        assert_eq!(
            world
                .id_map
                .binding_in_root(&extra, id)?
                .map(|binding| binding.path),
            Some(foreign)
        );

        // And main's page may come home.
        assert_eq!(
            world.id_map.bind(&home, id, true, &none)?,
            BindOutcome::Bound
        );
        assert!(world.id_map.retired_at(&RootName::PRIMARY, id)?.is_none());
        world.close()
    })
}

// The git checkpoint advance rides the same transaction, behind the same compare.

#[test]
fn an_advances_only_call_no_proofs_still_runs_the_transaction_and_lands_the_checkpoint_the_widened_early_return()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let token = world.retirements.observation(&RootName::PRIMARY)?;
        assert_eq!(world.retirements.git_head(&RootName::PRIMARY)?, None);

        // A baseline advance carries no proofs by construction. An early return on "no proofs" alone would skip the
        // transaction and silently drop it, so the store returns early only when there are no proofs and no advances.
        assert!(apply_advance(&world, token, "deadbeef")?.is_empty());

        assert_eq!(
            world.retirements.git_head(&RootName::PRIMARY)?.as_deref(),
            Some("deadbeef")
        );
        world.close()
    })
}

#[test]
fn an_advance_whose_token_matches_lands_one_whose_token_was_revoked_does_not_the_same_compare_a_proof_rides()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let minted = world.retirements.observation(&RootName::PRIMARY)?;
        apply_advance(&world, minted, "aaaa")?;
        assert_eq!(
            world.retirements.git_head(&RootName::PRIMARY)?.as_deref(),
            Some("aaaa")
        );

        // Revoke, then present an advance minted under the stale token: it is discarded and the checkpoint holds.
        world.retirements.revoke(&RootName::PRIMARY)?;
        apply_advance(&world, minted, "bbbb")?;
        assert_eq!(
            world.retirements.git_head(&RootName::PRIMARY)?.as_deref(),
            Some("aaaa")
        );

        // And an advance under the fresh token lands.
        let fresh = world.retirements.observation(&RootName::PRIMARY)?;
        apply_advance(&world, fresh, "cccc")?;
        assert_eq!(
            world.retirements.git_head(&RootName::PRIMARY)?.as_deref(),
            Some("cccc")
        );
        world.close()
    })
}

#[test]
fn git_head_round_trips_through_upsert_a_later_advance_overwrites_the_recorded_head() -> TestResult
{
    with_absence_trees(|main_dir, extra_dir| {
        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        assert_eq!(world.retirements.git_head(&RootName::PRIMARY)?, None);
        let token = world.retirements.observation(&RootName::PRIMARY)?;
        apply_advance(&world, token, "1111")?;
        assert_eq!(
            world.retirements.git_head(&RootName::PRIMARY)?.as_deref(),
            Some("1111")
        );
        apply_advance(&world, token, "2222")?;
        assert_eq!(
            world.retirements.git_head(&RootName::PRIMARY)?.as_deref(),
            Some("2222")
        );
        world.close()
    })
}

// An unread page is not an absent one. A scan is a walk followed by a read of each thing it walked, and a complete scan
// describes only the walk, so a page the walk enumerated and the read could not produce is missing from the witness of
// a scan that still calls itself complete. The observation epoch mints its proof from what it witnessed before and does
// not witness now, so without the unread set that page would read as gone.

#[test]
fn a_page_the_walk_saw_and_the_read_could_not_produce_is_limbo_never_a_reap_an_unknown_is_not_a_fact()
-> TestResult {
    with_absence_trees(|main_dir, extra_dir| {
        let pinned =
            PageId::of("018f4c1e-8b7a-7c3d-9e2f-0a0b0c0d0e0f").ok_or("the pinned id is a UUID")?;
        let rollback = TreePath::require("notes/rollback.md")?;
        write_page(main_dir, "guides/deploy.md", "# Deploy\n\nbody\n")?;
        write_page(
            extra_dir,
            "notes/rollback.md",
            &format!("---\nid: {}\n---\n\n# Rollback\n\nbody\n", pinned.value()),
        )?;

        let world = AbsenceWorld::new(main_dir, extra_dir)?;
        let extra = extra_root()?;
        world.observe(&[RootName::PRIMARY, extra.clone()])?;
        let store = Arc::new(NoBytesStore::page(
            Arc::new(world.extra_store(extra_dir)?),
            rollback.clone(),
        ));
        let builder = builder_over(&world, store.clone(), Some(world.indexer.clone()))?;
        let rollback_path = RootedPath {
            root: extra.clone(),
            path: rollback,
        };

        // The opening scan reads it normally: the epoch witnesses the page.
        assert_eq!(builder.rebuild()?.by_path()[&rollback_path].id, pinned);

        // Now the read of that one page comes back with no bytes while the walk still enumerates it: the shape of an
        // ordinary mid-pass race (an `rm`, a `git checkout` of another branch, a sync tool's delete-then-write) landing
        // between the walk and the read. The scan is still complete, because completeness is a property of the walk
        // and the walk saw the whole tree. The file is still on disk: nothing about this page is gone, we simply
        // failed to read it.
        store.armed.store(true, Ordering::SeqCst);
        builder.rebuild()?;

        let clue = "the classifier calls this AbsenceUnknown, and an AbsenceUnknown must never become a deletion";
        assert!(world.id_map.retired_at(&extra, pinned)?.is_none(), "{clue}");
        assert_eq!(
            live_path_of(world.id_map.as_ref(), pinned)?,
            Some(rollback_path),
            "{clue}"
        );
        assert_eq!(
            world.limbo.count(&extra),
            1,
            "limbo is where it goes: 503, self-healing, exactly what the log line promises"
        );
        drop(builder);
        world.close()
    })
}

/// Delegates everything but classified reads. Once armed, a read of `vanished`, or of every path when `vanished` is
/// `None`, answers `NoBytes` while the walk still lists it.
// Not a fault injected into the store: it is the ordinary race the store already classifies, arriving
// deterministically, because the walk's file list is a snapshot and a page can leave between the snapshot and the read.
struct NoBytesStore {
    delegate: Arc<dyn ContentStore>,
    vanished: Option<TreePath>,
    armed: AtomicBool,
}

impl NoBytesStore {
    /// Answers `NoBytes` for `vanished` once armed.
    fn page(delegate: Arc<dyn ContentStore>, vanished: TreePath) -> Self {
        Self {
            delegate,
            vanished: Some(vanished),
            armed: AtomicBool::new(false),
        }
    }

    /// Answers `NoBytes` for every path from the start.
    fn every_page(delegate: Arc<dyn ContentStore>) -> Self {
        Self {
            delegate,
            vanished: None,
            armed: AtomicBool::new(true),
        }
    }
}

impl ContentStore for NoBytesStore {
    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        let vanished = self
            .vanished
            .as_ref()
            .is_none_or(|vanished| vanished == path);
        if vanished && self.armed.load(Ordering::SeqCst) {
            Ok(StoreRead::NoBytes)
        } else {
            self.delegate.read_classified(path)
        }
    }

    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        self.delegate.scan()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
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

// The classifier and the consumers with no wire to answer on: the ones that would otherwise destroy something (a
// recovery record, a corpus's identity) or improvise against a view they could not verify.

/// Runs `block` over a real tree and one real app database. The classifier's verdict is a function of exactly these
/// two, so the pipeline, the builder and the classifier must all read the same id map, or the test proves nothing
/// about the rule they share.
fn with_classifier_world(
    block: impl FnOnce(&Path, &Arc<LocalContentStore>, &IndexHarness) -> TestResult,
) -> TestResult {
    let tree = tempfile::Builder::new()
        .prefix("plainbase-absence-classifier")
        .tempdir()?;
    let store = Arc::new(LocalContentStore::new(tree.path().to_owned())?);
    let harness = IndexHarness::with_options(
        tree.path(),
        IndexHarnessOptions {
            content_store: Some(store.clone()),
            ..IndexHarnessOptions::default()
        },
    )?;
    block(tree.path(), &store, &harness)?;
    harness.close()
}

#[test]
fn the_classifier_decides_on_the_index_and_on_nothing_else_bound_absence_unknown_unbound_confirmed_absent()
-> TestResult {
    with_classifier_world(|_, _, world| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let bound = rooted_path(&RootName::PRIMARY, "doc.md")?;
        let absence = AbsenceClassifier::new(
            world.id_map.clone(),
            allow_all_policies([RootName::PRIMARY]),
        );

        assert_eq!(
            absence.classify(&bound, StoreRead::NoBytes)?,
            ContentRead::ConfirmedAbsent,
            "no bytes, and the index has never heard of this page: nothing is in doubt, the honest 404"
        );

        world
            .id_map
            .bind(&bound, id, false, &Supersession::none())?;

        let clue = "the same observation, and now the index binds it: 503. The store's answer did not change, ours did";
        assert_eq!(
            absence.classify(&bound, StoreRead::NoBytes)?,
            ContentRead::AbsenceUnknown,
            "{clue}"
        );
        assert_eq!(
            absence.absence_at(&bound)?,
            ContentRead::AbsenceUnknown,
            "{clue}"
        );
        assert_eq!(
            absence.classify(&bound, StoreRead::RootDown)?,
            ContentRead::RootDown,
            "a downed root outranks both: nothing may be concluded about a tree we cannot look at"
        );
        assert_eq!(
            absence.classify(&bound, StoreRead::Bytes(b"x".to_vec()))?,
            ContentRead::Bytes(b"x".to_vec()),
            "and bytes are bytes"
        );
        Ok(())
    })
}

#[test]
fn reconcile_keeps_an_interrupted_saves_recovery_row_on_an_unverified_absence_it_is_user_content()
-> TestResult {
    with_classifier_world(|tree, _, world| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let bound = rooted_path(&RootName::PRIMARY, "doc.md")?;
        write_page(tree, "doc.md", "---\ntitle: Doc\n---\n\n# Doc\n")?;
        world.builder.rebuild()?;
        let pipeline = world.write_pipeline(None, None, None);

        // A save was interrupted: the journal holds the only record of what the user was writing. Then the page's file
        // is not there. A rule that cleared the row on that absence would destroy user content, because a dirty row is
        // not derived state and does not come back.
        world
            .dirty_pages
            .mark(id, &bound, "deadbeef", Stage::Writing)?;
        fs::remove_file(tree.join("doc.md"))?;

        pipeline.reconcile_dirty_pages()?;

        assert!(
            world.dirty_pages.get(&primary(id))?.is_some(),
            "nothing but an absence proof may destroy it, and nothing here mints one"
        );
        Ok(())
    })
}

#[test]
fn adopt_aborts_on_an_unverified_absence_it_writes_ids_into_the_operators_own_files_and_it_will_not_guess()
-> TestResult {
    with_classifier_world(|tree, store, world| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        let bound = rooted_path(&RootName::PRIMARY, "doc.md")?;
        write_page(tree, "doc.md", "---\ntitle: Doc\n---\n\n# Doc\n")?;
        world
            .id_map
            .bind(&bound, id, false, &Supersession::none())?;

        // The store lists the page (the walk saw it) and then cannot produce its bytes: a tree falling apart under the
        // scan. Adopt resolves identity across every root at once and then materializes ids into files, so a corpus
        // that is not the corpus is not something it may improvise over.
        let vanishing = Arc::new(NoBytesStore::every_page(store.clone()));
        let pass = AdoptionPass::new(
            vec![AdoptionPassSource {
                root: RootName::PRIMARY,
                store: vanishing,
            }],
            &|_| 0,
            AdoptionPassPorts {
                id_map: world.id_map.clone(),
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                root_loss: Arc::new(RootLossClassifier::new(world.availability.clone())),
                citations: CitationFactory,
                registered_roots: HashSet::from([RootName::PRIMARY]),
                policies: allow_all_policies([RootName::PRIMARY]),
            },
        )?;

        let abort = match pass.run(Mode::Record, &mut |_, _| Ok(())) {
            Err(AdoptionPassError::AbsenceUnverified(abort)) => abort,
            other => return Err(format!("expected AbsenceUnverified, got {other:?}").into()),
        };
        assert_eq!(abort.root, RootName::PRIMARY);
        assert_eq!(
            live_path_of(world.id_map.as_ref(), id)?,
            Some(bound),
            "and it destroyed nothing on the way out: the binding it could not read is exactly as it was"
        );
        Ok(())
    })
}
