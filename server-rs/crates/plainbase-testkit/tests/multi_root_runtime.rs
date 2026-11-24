//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/MultiRootRuntimeTest.kt`, the tests that drive the index
//! directly.
//!
//! A root that is not serving never destroys durable state on the way: a vanished, unmounted or detached root keeps its
//! bindings, checkpoints, search rows and recovery records. Only an unbroken observation of a tree can prove one of its
//! pages deleted.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::kt::SystemClock;
use plainbase_domain::page::{IndexedPage, PageId};
use plainbase_domain::repository::{BindOutcome, DirtyPageRepository, Stage, Supersession};
use plainbase_domain::root::{
    BreakCause, Root, RootAvailability, RootName, RootRegistry, RootedPageId, RootedPath,
    UnavailableCause,
};
use plainbase_domain::search::SearchProvider;
use plainbase_domain::service::IndexBuilderSource;
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, local_root, write_page};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

/// Two real roots, `docs` and `extra`, over the real index, after the server's boot sequence.
struct TwoRoots {
    harness: IndexHarness,
    extra: RootName,
    extra_dir: PathBuf,
    // Holds both trees, so a test that moves a root aside still cleans it up.
    _parent: TempDir,
}

impl TwoRoots {
    /// Seeds one page in each root, declares every serving root under observation, as the server does when it installs
    /// the watchers, and then runs the first rebuild. Both roots exist, so the boot gate would mark neither unavailable.
    fn boot() -> TestResult<Self> {
        let parent = tempfile::Builder::new().prefix("pb-mr").tempdir()?;
        let main_dir = parent.path().join("main-root");
        let extra_dir = parent.path().join("extra-root");
        fs::create_dir(&main_dir)?;
        fs::create_dir(&extra_dir)?;
        seed_page(&main_dir, "guides/deploy.md", "Deploy")?;
        seed_page(&extra_dir, "notes/rollback.md", "Rollback")?;

        let registry = Arc::new(RootRegistry::of(vec![
            local_root("docs", &main_dir, true)?,
            local_root("extra", &extra_dir, true)?,
        ])?);
        let availability = Arc::new(RootAvailability::new(Arc::new(SystemClock)));
        let sources = registry
            .roots()
            .iter()
            .map(|root| source(root, &availability))
            .collect::<TestResult<Vec<_>>>()?;
        let harness = IndexHarness::with_options(
            &main_dir,
            IndexHarnessOptions {
                root_registry: Some(registry.clone()),
                sources: Some(sources),
                availability: Some(availability),
                ..IndexHarnessOptions::default()
            },
        )?;
        for root in registry.roots() {
            harness.observe(&root.name)?;
        }
        harness.builder.rebuild()?;
        Ok(Self {
            harness,
            extra: RootName::require("extra")?,
            extra_dir,
            _parent: parent,
        })
    }

    /// The extra root's seeded page as the last rebuild published it.
    fn rollback(&self) -> TestResult<Arc<IndexedPage>> {
        let rooted = RootedPath {
            root: self.extra.clone(),
            path: TreePath::require("notes/rollback.md")?,
        };
        Ok(self
            .harness
            .builder
            .current()
            .by_path()
            .get(&rooted)
            .cloned()
            .ok_or("the extra root's page is published")?)
    }

    fn rooted(&self, id: PageId) -> RootedPageId {
        RootedPageId {
            root: self.extra.clone(),
            id,
        }
    }

    fn extra_available(&self) -> bool {
        self.harness
            .availability
            .current()
            .is_available(&self.extra)
    }

    fn in_snapshot(&self, id: PageId) -> bool {
        self.harness
            .builder
            .current()
            .by_rooted_id()
            .contains_key(&self.rooted(id))
    }

    fn indexed(&self) -> TestResult<IndexSet<RootedPageId>> {
        Ok(self
            .harness
            .search_provider
            .indexed_state()?
            .into_keys()
            .collect())
    }

    /// Whether the search engine holds `id` under any root.
    fn indexes(&self, id: PageId) -> TestResult<bool> {
        Ok(self.indexed()?.iter().any(|rooted| rooted.id == id))
    }

    /// The live path of `id` when exactly one root binds it.
    fn live_path_of(&self, id: PageId) -> TestResult<Option<RootedPath>> {
        let id_map = &self.harness.id_map;
        let roots = id_map.roots_holding_id(id)?;
        let [root] = roots.as_slice() else {
            return Ok(None);
        };
        Ok(id_map
            .binding_in_root(root, id)?
            .map(|binding| binding.path))
    }

    /// Journals an interrupted save of `page` at its current bytes.
    fn mark_dirty(&self, page: &IndexedPage) -> TestResult {
        let path = RootedPath {
            root: self.extra.clone(),
            path: page.path.clone(),
        };
        Ok(self
            .harness
            .dirty_pages
            .mark(page.id, &path, &page.content_hash, Stage::Writing)?)
    }

    fn dirty_ids(&self) -> TestResult<Vec<PageId>> {
        Ok(self
            .harness
            .dirty_pages
            .all()?
            .into_iter()
            .map(|page| page.page_id)
            .collect())
    }

    /// Persists a binding and a checkpoint under a root the registry does not know. A restart after an edited roots
    /// table leaves exactly this: the app database outlives the configuration that named the root.
    fn detached_root(&self, root: &RootName, path: &str, id: PageId) -> TestResult {
        assert!(
            self.harness.root_registry.by_name(root).is_none(),
            "'{root}' must not be in the registry; that is what makes it detached"
        );
        let rooted = RootedPath {
            root: root.clone(),
            path: TreePath::require(path)?,
        };
        assert_eq!(
            self.harness
                .id_map
                .bind(&rooted, id, false, &Supersession::none())?,
            BindOutcome::Bound
        );
        let mut rows = self.harness.checkpoints.load();
        rows.insert(
            RootedPageId {
                root: root.clone(),
                id,
            },
            Some(TreePath::require(path.strip_suffix(".md").unwrap_or(path))?),
        );
        Ok(self.harness.checkpoints.replace(&rows)?)
    }

    fn rebuild(&self) -> TestResult {
        self.harness.builder.rebuild()?;
        Ok(())
    }

    fn close(self) -> TestResult {
        self.harness.close()
    }
}

/// A root's store reports a read that finds its root gone by marking the root vanished, as the server wires it. No test
/// here moves a populated tree in at a serving root's path, so the identity-rebind revocation is not wired.
fn source(root: &Root, availability: &Arc<RootAvailability>) -> TestResult<IndexBuilderSource> {
    let path = root
        .local_path()
        .ok_or("the fixture requires a local root")?;
    let name = root.name.clone();
    let availability = availability.clone();
    let store = LocalContentStore::new(path.to_owned())?
        .with_root_name(name.clone())
        .with_on_root_unavailable(move || {
            availability.mark_unavailable(&name, UnavailableCause::Vanished);
            Ok(())
        });
    Ok(IndexBuilderSource::new(
        root.clone(),
        Arc::new(store),
        Arc::new(NoOpHistoryProvider),
    ))
}

fn seed_page(root: &Path, relative_path: &str, title: &str) -> TestResult {
    Ok(write_page(
        root,
        relative_path,
        &format!("---\ntitle: {title}\n---\n\n# {title}\n\nbody.\n"),
    )?)
}

#[test]
fn an_extra_root_vanishing_mid_run_is_marked_its_section_is_carried_and_no_durable_row_is_deleted_for_it()
-> TestResult {
    let world = TwoRoots::boot()?;
    let page = world.rollback()?;
    let bindings_before = world.harness.id_map.bindings()?.len();
    let checkpoints_before = world.harness.checkpoints.load().len();
    let engine_before = world.indexed()?;
    assert!(engine_before.contains(&world.rooted(page.id)));

    fs::remove_dir_all(&world.extra_dir)?;
    world.rebuild()?;

    assert!(
        !world.extra_available(),
        "the probe marked it: detection is never silent"
    );
    assert!(
        world.in_snapshot(page.id),
        "the section is carried, so the page is still in the snapshot, which is what stops the delete"
    );
    // The publication listeners may only delete what the pass scanned.
    assert_eq!(world.harness.id_map.bindings()?.len(), bindings_before);
    assert_eq!(world.harness.checkpoints.load().len(), checkpoints_before);
    assert_eq!(world.indexed()?, engine_before);
    world.close()
}

#[test]
fn unavailability_is_sticky_restoring_the_path_does_not_bring_the_root_back_without_a_restart()
-> TestResult {
    let world = TwoRoots::boot()?;
    fs::remove_dir_all(&world.extra_dir)?;
    world.rebuild()?;

    fs::create_dir_all(&world.extra_dir)?;
    seed_page(&world.extra_dir, "notes/rollback.md", "Rollback")?;
    world.rebuild()?;

    assert!(
        !world.extra_available(),
        "a vanished root's scan and identity state cannot be trusted afterwards; restart is the remedy"
    );
    world.close()
}

// The next three tests reach the same observation, an available root with no files in it, from opposite causes.
// The content does not separate them, since both are empty. The tree does: an operator's `rm` leaves the same directory
// behind, and an unmount leaves a different one, the mount point, at the same path. An epoch that read the pages and
// never lost sight of the tree can say they were deleted; an epoch with a hole in it cannot.

#[test]
fn an_existing_root_drained_under_an_unbroken_epoch_reaps_this_is_the_online_delete_converging_again()
-> TestResult {
    let world = TwoRoots::boot()?;
    let page = world.rollback()?;
    assert!(world.indexes(page.id)?);

    // The boot rebuild witnessed this page, and the root has been under observation ever since, so an operator's
    // ordinary `rm` converges with no ceremony.
    fs::remove_dir_all(world.extra_dir.join("notes"))?;
    world.rebuild()?;

    assert!(
        !world.in_snapshot(page.id),
        "it leaves the snapshot at once: the pass serves only what it can read"
    );
    // The durable state follows, because the epoch proved the page gone.
    assert!(!world.indexes(page.id)?);
    assert_eq!(world.live_path_of(page.id)?, None);
    assert!(
        world
            .harness
            .id_map
            .retired_at(&world.extra, page.id)?
            .is_some(),
        "a tombstone, so the permalink answers gone rather than never existed"
    );
    assert!(
        world.extra_available(),
        "a corpus we watched drain is an ordinary edit, not a lost volume"
    );
    world.close()
}

#[test]
fn the_same_drain_past_a_break_reaps_nothing_and_lands_in_limbo_past_the_overflow_bound_rm_rf_is_an_unmount()
-> TestResult {
    let world = TwoRoots::boot()?;
    let page = world.rollback()?;

    // The same deletion as the previous test. The only difference is that the watcher first admits it dropped events,
    // which is what a large `rm -rf` does to the event queue. Past that bound a mass delete and an unmounted volume are
    // the same observation, and the epoch refuses to guess.
    world
        .harness
        .epochs
        .broke(&world.extra, BreakCause::Overflow)?;
    fs::remove_dir_all(world.extra_dir.join("notes"))?;
    world.rebuild()?;

    // Nothing durable dies: the tail of a storm waits for real evidence.
    assert!(world.indexes(page.id)?);
    assert!(world.live_path_of(page.id)?.is_some());
    assert!(world.harness.id_map.retired_bindings()?.is_empty());
    assert!(
        world.harness.limbo.holds(&world.extra, page.id),
        "neither present nor proven gone, so it is in limbo and heals itself when read again"
    );
    world.close()
}

#[test]
fn an_unmounted_root_looks_empty_and_is_not_it_is_marked_carried_and_nothing_is_deleted_for_it()
-> TestResult {
    let world = TwoRoots::boot()?;
    let page = world.rollback()?;
    let checkpoints_before = world.harness.checkpoints.load().len();
    let engine_before = world.indexed()?;
    assert!(engine_before.contains(&world.rooted(page.id)));

    // Unmounting a volume at the root leaves the mount point behind: present, empty, readable, and a different tree at
    // the same path. Moving the tree away and creating a fresh directory in its place reproduces it. Read as merely
    // empty, the pass would take delete authority over a disk that is not there and purge the root on an unplug.
    // The moved tree stays alive, so the new directory cannot reuse its inode. The target name is new in this private
    // parent, so the rename replaces nothing.
    fs::rename(
        &world.extra_dir,
        world.extra_dir.with_file_name("unmounted-volume"),
    )?;
    fs::create_dir(&world.extra_dir)?;
    world.rebuild()?;

    assert!(
        !world.extra_available(),
        "a different tree at the root's path is a lost root, not an emptied one"
    );
    assert!(world.in_snapshot(page.id), "carried, not dropped");
    // An unmounted root grants no retirement authority: live checkpoints and search rows survive.
    assert_eq!(world.harness.checkpoints.load().len(), checkpoints_before);
    assert_eq!(world.indexed()?, engine_before);
    world.close()
}

#[test]
fn the_first_publish_after_a_root_is_detached_does_not_delete_its_page_checkpoint_rows()
-> TestResult {
    let world = TwoRoots::boot()?;
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5d")?;
    let archive = RootName::require("archive")?;
    world.detached_root(&archive, "old/thing.md", id)?;
    let before = world.harness.checkpoints.load().len();

    world.rebuild()?;

    // Checkpoints are durable state. Pruning a detached root's rows is a deliberate, backup-first operator act, never
    // something a routine rebuild does behind the operator's back.
    let after = world.harness.checkpoints.load();
    assert_eq!(after.len(), before);
    assert!(after.contains_key(&RootedPageId { root: archive, id }));
    world.close()
}

#[test]
fn a_dirty_page_journal_row_under_a_root_that_is_not_serving_is_skipped_never_cleared() -> TestResult
{
    let world = TwoRoots::boot()?;
    let page = world.rollback()?;
    world.mark_dirty(&page)?;
    fs::remove_dir_all(&world.extra_dir)?;
    world.rebuild()?;
    // The rebuild marks the root, so reconcile reaches the not-serving arm rather than reading.
    assert!(!world.extra_available());

    world
        .harness
        .write_pipeline(None, None, None)
        .reconcile_dirty_pages()?;

    assert_eq!(
        world.dirty_ids()?,
        vec![page.id],
        "the journal row is an interrupted save's only recovery record; forgetting it because the whole disk is \
         missing destroys the one thing that could still recover the write"
    );
    world.close()
}

// A dirty-page row is an interrupted save's only recovery record and holds user content, so a failed read never clears
// it. It is cleared in exactly one place, the proof-apply transaction, alongside the retirement of the binding it
// belongs to. The next two tests exercise both arms of that rule.

#[test]
fn a_dirty_row_whose_file_is_gone_with_no_proof_is_kept_an_unproven_absence_never_destroys_a_recovery_record()
-> TestResult {
    let world = TwoRoots::boot()?;
    let page = world.rollback()?;
    world.mark_dirty(&page)?;
    // The watcher admits a gap, so this absence is unproven: a failed submount or a partial restore looks the same.
    world
        .harness
        .epochs
        .broke(&world.extra, BreakCause::Overflow)?;
    fs::remove_file(world.extra_dir.join("notes/rollback.md"))?;
    world.rebuild()?;
    // The root still serves, so the row reaches the absence arm and not a root-status arm.
    assert!(world.extra_available());

    world
        .harness
        .write_pipeline(None, None, None)
        .reconcile_dirty_pages()?;

    assert_eq!(world.dirty_ids()?, vec![page.id]);
    world.close()
}

#[test]
fn and_a_dirty_row_whose_page_an_epoch_proved_gone_is_cleared_inside_the_proof_apply_transaction_with_its_binding()
-> TestResult {
    let world = TwoRoots::boot()?;
    let page = world.rollback()?;
    world.mark_dirty(&page)?;
    // No break: the epoch witnessed this page and has watched the tree without a gap since. The page really is deleted,
    // so there is nothing left for the record to recover into, and the transaction that retires the binding clears it.
    fs::remove_file(world.extra_dir.join("notes/rollback.md"))?;
    world.rebuild()?;

    assert!(world.dirty_ids()?.is_empty());
    assert!(
        world
            .harness
            .id_map
            .retired_at(&world.extra, page.id)?
            .is_some()
    );
    world.close()
}
