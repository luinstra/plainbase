//! Port of `server/src/test/kotlin/com/plainbase/domain/service/IndexBuilderMultiRootTest.kt`.
//!
//! Root rank decides source precedence only and never takes an ID from either root.
//! The would-be contests seat extra ahead of main to show that order never decides identity.

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::sync::Arc;

use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::model::{DuplicateId, IdentityIssue};
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::repository::{BindOutcome, PageCheckpointRepository, Supersession};
use plainbase_domain::root::{Root, RootName, RootRegistry, RootedPageId, RootedPath};
use plainbase_domain::service::{
    CitationFactory, FrontmatterPatcher, IndexBuilder, IndexBuilderPorts, IndexBuilderSource,
    LinkChecker, PublicationListener,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_testkit::{
    IndexHarness, IndexHarnessOptions, allow_all_policies, local_root, write_page,
};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

const CONTESTED: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const MAPPED: &str = "0197b555-1111-7222-8333-444455556666";

struct Trees {
    docs: TempDir,
    extra: TempDir,
}

impl Trees {
    fn new() -> TestResult<Self> {
        Ok(Self {
            docs: tempfile::tempdir()?,
            extra: tempfile::tempdir()?,
        })
    }
}

/// One persistent app database lets several builder configurations exercise the same identity state.
struct World {
    harness: IndexHarness,
    extra: RootName,
}

impl World {
    fn new(trees: &Trees, extra_first: bool) -> TestResult<Self> {
        let docs = local_root("docs", trees.docs.path(), true)?;
        let extra = local_root("extra", trees.extra.path(), true)?;
        let roots = if extra_first {
            vec![extra, docs]
        } else {
            vec![docs, extra]
        };
        Self::with_registry(RootRegistry::of(roots)?)
    }

    fn with_registry(registry: RootRegistry) -> TestResult<Self> {
        // Start with the primary source even when the registry ranks it after extra.
        let sources = std::iter::once(registry.primary())
            .chain(registry.extras())
            .map(local_source)
            .collect::<TestResult<Vec<_>>>()?;
        let extra = RootName::require("extra")?;
        let registry = Arc::new(registry);
        let harness = IndexHarness::with_options(
            registry
                .primary()
                .local_path()
                .ok_or("the fixture requires a local root")?,
            IndexHarnessOptions {
                root_registry: Some(registry.clone()),
                sources: Some(sources),
                ..IndexHarnessOptions::default()
            },
        )?;
        Ok(Self { harness, extra })
    }

    fn fresh_builder(
        &self,
        sources: Vec<IndexBuilderSource>,
        registry: &RootRegistry,
    ) -> TestResult<IndexBuilder> {
        let harness = &self.harness;
        // A fresh publication holder still sees the same bindings and persisted checkpoint.
        Ok(IndexBuilder::new(
            sources,
            &|root| {
                registry
                    .rank(root)
                    .map_or(-1, |rank| i32::try_from(rank).unwrap_or(i32::MAX))
            },
            IndexBuilderPorts {
                frontmatter_parser: Arc::new(FrontmatterReader),
                renderer_factory: Arc::new(|view| Box::new(PulldownRenderer::new(view))),
                identity: harness.identity.clone(),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: harness.id_map.clone(),
                alias_registry: harness.registry.clone(),
                checkpoint: harness.checkpoints.clone(),
                citations: CitationFactory,
                registered_roots: registry
                    .roots()
                    .iter()
                    .map(|root| root.name.clone())
                    .collect(),
                listeners: vec![Arc::new(CheckpointPublication(harness.checkpoints.clone()))],
                page_listeners: Vec::new(),
                search_indexer: None,
                // Share availability so a root marked unavailable by one pass stays marked for the next.
                availability: harness.availability.clone(),
                retirements: harness.retirements.clone(),
                limbo: harness.limbo.clone(),
                epochs: harness.epochs.clone(),
                bindings: harness.bindings.clone(),
                policies: allow_all_policies(registry.roots().iter().map(|root| root.name.clone())),
            },
        )?)
    }

    fn main_only_builder(&self) -> TestResult<IndexBuilder> {
        let registry = &self.harness.root_registry;
        self.fresh_builder(vec![local_source(registry.primary())?], registry)
    }

    fn fresh_full_builder(&self) -> TestResult<IndexBuilder> {
        let sources = self
            .harness
            .actual_sources()
            .iter()
            .map(|source| local_source(&source.root))
            .collect::<TestResult<Vec<_>>>()?;
        self.fresh_builder(sources, &self.harness.root_registry)
    }

    fn seed_binding(&self, path: &RootedPath, id: PageId, materialized: bool) -> TestResult {
        assert_eq!(
            self.harness
                .id_map
                .bind(path, id, materialized, &Supersession::none())?,
            BindOutcome::Bound
        );
        Ok(())
    }

    fn assert_binding(&self, id: PageId, expected: &RootedPath) -> TestResult {
        assert_eq!(
            self.harness
                .id_map
                .binding_in_root(&expected.root, id)?
                .map(|binding| binding.path)
                .as_ref(),
            Some(expected)
        );
        Ok(())
    }

    fn close(self) -> TestResult {
        self.harness.close()
    }
}

struct CheckpointPublication(Arc<dyn PageCheckpointRepository>);

impl PublicationListener for CheckpointPublication {
    fn published(&self, snapshot: &Arc<PageIndex>, retired: &IndexSet<RootedPageId>) -> TestResult {
        Ok(self.0.replace_from(snapshot, retired)?)
    }
}

fn local_source(root: &Root) -> TestResult<IndexBuilderSource> {
    let path = root
        .local_path()
        .ok_or("the fixture requires a local root")?;
    let store = LocalContentStore::new(path.to_owned())?.with_root_name(root.name.clone());
    Ok(IndexBuilderSource::new(
        root.clone(),
        Arc::new(store),
        Arc::new(NoOpHistoryProvider),
    ))
}

fn identified(id: PageId) -> String {
    identified_with_title(id, "T")
}

fn identified_with_title(id: PageId, title: &str) -> String {
    format!("---\nid: {id}\ntitle: {title}\n---\n\n# {title}\n\nbody\n")
}

fn rooted_path(root: &RootName, path: &str) -> TestResult<RootedPath> {
    Ok(RootedPath {
        root: root.clone(),
        path: TreePath::require(path)?,
    })
}

fn assert_page(snapshot: &PageIndex, root: &RootName, id: PageId, path: &str) -> TestResult {
    let rooted = RootedPageId {
        root: root.clone(),
        id,
    };
    assert_eq!(
        snapshot.page_at(&rooted).map(|page| &page.path),
        Some(&TreePath::require(path)?),
        "published path for {root}/{id}"
    );
    Ok(())
}

fn assert_unique_rooted_ids(snapshot: &PageIndex) {
    let rooted_ids: HashSet<_> = snapshot.pages().iter().map(|page| page.rooted()).collect();
    assert_eq!(rooted_ids.len(), snapshot.pages().len());
}

#[test]
fn the_same_id_at_the_same_relative_path_in_two_roots_is_legal_per_root_both_keep_it_no_contest_no_crash()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let path = "guides/page.md";
    let trees = Trees::new()?;
    write_page(trees.docs.path(), path, &identified(id))?;
    write_page(trees.extra.path(), path, &identified(id))?;
    let world = World::new(&trees, false)?;

    // Root-scoped bindings let both pages keep the ID without a `UNIQUE(id)` failure or reassignment.
    let snapshot = world.harness.builder.rebuild()?;
    assert_page(&snapshot, &RootName::PRIMARY, id, path)?;
    assert_page(&snapshot, &world.extra, id, path)?;

    // Both roots keep their ids when a fresh builder rescans the same durable state.
    let again = world.fresh_full_builder()?.rebuild()?;
    assert_page(&again, &RootName::PRIMARY, id, path)?;
    assert_page(&again, &world.extra, id, path)?;
    world.close()
}

#[test]
fn different_path_cross_root_duplicate_both_roots_keep_the_id_and_registry_order_never_takes_it_from_either()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "a/main-copy.md", &identified(id))?;
    write_page(trees.extra.path(), "b/extra-copy.md", &identified(id))?;
    for extra_first in [false, true] {
        // Per-root identity lets both pages keep the ID whichever root comes first.
        // Each rank order starts with a fresh database so neither inherits prior bindings.
        let world = World::new(&trees, extra_first)?;

        let snapshot = world.harness.builder.rebuild()?;
        assert_page(&snapshot, &RootName::PRIMARY, id, "a/main-copy.md")?;
        assert_page(&snapshot, &world.extra, id, "b/extra-copy.md")?;
        world.close()?;
    }
    Ok(())
}

#[test]
fn r29_stop_4_arm_2_a_full_pass_over_two_roots_sharing_an_id_binds_both_and_never_refuses_a_foreign_root_path()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "guides/doc.md", &identified(id))?;
    write_page(trees.extra.path(), "notes/copy.md", &identified(id))?;
    let world = World::new(&trees, false)?;

    // Refusing either bind would fail the rebuild even though both pages were scanned.
    let snapshot = world.harness.builder.rebuild()?;
    assert_page(&snapshot, &RootName::PRIMARY, id, "guides/doc.md")?;
    assert_page(&snapshot, &world.extra, id, "notes/copy.md")?;
    world.assert_binding(id, &rooted_path(&RootName::PRIMARY, "guides/doc.md")?)?;
    world.assert_binding(id, &rooted_path(&world.extra, "notes/copy.md")?)?;
    world.close()
}

#[test]
fn the_prior_owner_case_two_checkouts_of_one_repo_each_root_keeps_the_id_under_its_own_binding_no_reassign()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let path = "guides/doc.md";
    let trees = Trees::new()?;
    write_page(trees.docs.path(), path, &identified(id))?;
    write_page(trees.extra.path(), path, &identified(id))?;
    let world = World::new(&trees, false)?;
    let extra_path = rooted_path(&world.extra, path)?;
    // A lower-ranked root can already own this id when the primary root first presents it.
    world.seed_binding(&extra_path, id, true)?;

    let snapshot = world.harness.builder.rebuild()?;
    assert_page(&snapshot, &RootName::PRIMARY, id, path)?;
    assert_page(&snapshot, &world.extra, id, path)?;
    world.assert_binding(id, &rooted_path(&RootName::PRIMARY, path)?)?;
    world.assert_binding(id, &extra_path)?;
    world.close()
}

#[test]
fn an_id_map_only_page_in_one_root_keeps_its_permalink_when_another_roots_file_carries_the_same_id()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "guides/doc.md", &identified(id))?;
    write_page(
        trees.extra.path(),
        "guides/orphan.md",
        "---\ntitle: Orphan\n---\n\n# Orphan\n\nbody\n",
    )?;
    let world = World::new(&trees, false)?;
    let orphan = rooted_path(&world.extra, "guides/orphan.md")?;
    // The orphan's database row is the only record of its permalink.
    world.seed_binding(&orphan, id, false)?;

    let snapshot = world.harness.builder.rebuild()?;
    assert_page(&snapshot, &RootName::PRIMARY, id, "guides/doc.md")?;
    assert_page(&snapshot, &world.extra, id, "guides/orphan.md")?;
    world.assert_binding(id, &orphan)?;
    world.close()
}

#[test]
fn registry_order_does_not_decide_identity_with_the_registry_flipped_both_roots_still_keep_the_shared_id()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let path = "guides/doc.md";
    let trees = Trees::new()?;
    write_page(trees.docs.path(), path, &identified(id))?;
    write_page(trees.extra.path(), path, &identified(id))?;
    let world = World::new(&trees, true)?;
    world.seed_binding(&rooted_path(&world.extra, path)?, id, true)?;

    let snapshot = world.harness.builder.rebuild()?;
    assert_page(&snapshot, &RootName::PRIMARY, id, path)?;
    assert_page(&snapshot, &world.extra, id, path)?;
    world.close()
}

#[test]
fn within_root_loser_reuses_its_own_id_map_binding_even_when_the_named_id_lives_in_another_root_no_crash()
-> TestResult {
    let contested = PageId::require(CONTESTED)?;
    let mapped = PageId::require(MAPPED)?;
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "guides/a.md", &identified(contested))?;
    write_page(trees.docs.path(), "guides/b.md", &identified(contested))?;
    write_page(trees.extra.path(), "mirror/holder.md", &identified(mapped))?;
    let world = World::new(&trees, true)?;
    let loser = rooted_path(&RootName::PRIMARY, "guides/b.md")?;
    // The copied id loses to the earlier path in the same root. Its own binding is still
    // reusable even when the root scanned first already holds that id.
    world.seed_binding(&loser, mapped, false)?;

    let snapshot = world.harness.builder.rebuild()?;
    assert_page(&snapshot, &RootName::PRIMARY, contested, "guides/a.md")?;
    // `mapped` can live at its own path in each root because the binding is root-scoped.
    assert_page(&snapshot, &RootName::PRIMARY, mapped, "guides/b.md")?;
    assert_page(&snapshot, &world.extra, mapped, "mirror/holder.md")?;
    assert_unique_rooted_ids(&snapshot);
    // The copied frontmatter ID in the same root is what caused the reassignment.
    let duplicates: Vec<_> = world
        .harness
        .id_map
        .issues()?
        .into_iter()
        .filter_map(|issue| match issue {
            IdentityIssue::DuplicateId(duplicate) => Some(duplicate),
            _ => None,
        })
        .collect();
    assert_eq!(
        duplicates,
        [DuplicateId {
            id: contested,
            root: RootName::PRIMARY,
            kept_path: TreePath::require("guides/a.md")?,
            reassigned_path: loser.path,
        }]
    );
    world.close()
}

#[test]
fn a_page_keeps_its_frontmatter_id_even_when_its_stale_id_map_row_names_an_id_another_root_just_claimed()
-> TestResult {
    let contested = PageId::require(CONTESTED)?;
    let mapped = PageId::require(MAPPED)?;
    let trees = Trees::new()?;
    write_page(trees.extra.path(), "mirror/holder.md", &identified(mapped))?;
    write_page(
        trees.extra.path(),
        "mirror/winner.md",
        &identified(contested),
    )?;
    write_page(
        trees.docs.path(),
        "guides/claimant.md",
        &identified(contested),
    )?;
    let world = World::new(&trees, true)?;
    // Frontmatter takes precedence over the stale binding in the primary root.
    world.seed_binding(
        &rooted_path(&RootName::PRIMARY, "guides/claimant.md")?,
        mapped,
        false,
    )?;

    let snapshot = world.harness.builder.rebuild()?;
    assert_page(
        &snapshot,
        &RootName::PRIMARY,
        contested,
        "guides/claimant.md",
    )?;
    assert_page(&snapshot, &world.extra, contested, "mirror/winner.md")?;
    assert_page(&snapshot, &world.extra, mapped, "mirror/holder.md")?;
    assert_unique_rooted_ids(&snapshot);
    world.close()
}

#[test]
fn a_main_only_pass_leaves_an_unscanned_roots_identical_id_binding_untouched_and_both_roots_keep_the_id()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "guides/claimant.md", &identified(id))?;
    let world = World::new(&trees, true)?;
    let foreign = rooted_path(&world.extra, "mirror/page.md")?;
    world.seed_binding(&foreign, id, true)?;

    // Absence from a pass that never scanned extra cannot remove its durable binding.
    let snapshot = world.main_only_builder()?.rebuild()?;
    assert_page(&snapshot, &RootName::PRIMARY, id, "guides/claimant.md")?;
    world.assert_binding(id, &foreign)?;
    world.close()
}

#[test]
fn both_roots_on_disk_with_the_same_id_a_full_pass_keeps_each_roots_page_under_its_own_binding()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "guides/claimant.md", &identified(id))?;
    write_page(trees.extra.path(), "mirror/page.md", &identified(id))?;
    let world = World::new(&trees, false)?;
    let foreign = rooted_path(&world.extra, "mirror/page.md")?;
    world.seed_binding(&foreign, id, true)?;

    world.main_only_builder()?.rebuild()?;
    world.assert_binding(id, &foreign)?;

    // A fresh full builder sees the partial pass's durable state in the same database.
    // The shared ID is legal across roots, so both keep their own bindings without reassignment.
    let full = world.fresh_full_builder()?.rebuild()?;
    assert_page(&full, &RootName::PRIMARY, id, "guides/claimant.md")?;
    assert_page(&full, &world.extra, id, "mirror/page.md")?;
    world.assert_binding(id, &rooted_path(&RootName::PRIMARY, "guides/claimant.md")?)?;
    world.assert_binding(id, &foreign)?;
    world.close()
}

#[test]
fn d_c4_10_an_unavailable_roots_page_is_carried_with_its_id_even_when_a_scanned_root_now_holds_the_same_id()
-> TestResult {
    // The carried and live pages have distinct rooted IDs, so the uniqueness check lets
    // the rebuild finish even though the pages share a bare ID.
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.extra.path(), "mirror/page.md", &identified(id))?;
    write_page(trees.docs.path(), "placeholder.md", "# P\n")?;
    let world = World::new(&trees, false)?;
    let foreign = rooted_path(&world.extra, "mirror/page.md")?;
    // Carry-forward uses this builder's own last published snapshot, as during a live outage.
    let builder = world.fresh_full_builder()?;
    builder.rebuild()?;
    world.assert_binding(id, &foreign)?;

    // Model a copy or unfinished move into main while extra is down.
    fs::remove_dir_all(trees.extra.path())?;
    write_page(trees.docs.path(), "guides/claimant.md", &identified(id))?;
    let snapshot = builder.rebuild()?;

    assert!(
        !world
            .harness
            .availability
            .current()
            .is_available(&world.extra)
    );
    // The outage leaves extra's durable binding intact.
    world.assert_binding(id, &foreign)?;
    assert_page(&snapshot, &world.extra, id, "mirror/page.md")?;
    assert_page(&snapshot, &RootName::PRIMARY, id, "guides/claimant.md")?;

    // The outage stays recorded on the next rebuild, which must still publish both identities.
    let again = builder.rebuild()?;
    assert_page(&again, &RootName::PRIMARY, id, "guides/claimant.md")?;
    assert_page(&again, &world.extra, id, "mirror/page.md")?;
    world.close()
}

#[test]
fn r17_a_carried_down_root_page_whose_bare_id_a_scanned_root_now_holds_survives_the_snapshot_nothing_filters_a_carry()
-> TestResult {
    // A shared bare ID must never filter a carried section. This regression guard checks
    // that both rooted pages survive in the published snapshot.
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.extra.path(), "mirror/page.md", &identified(id))?;
    write_page(trees.extra.path(), "mirror/keep.md", "# Keep\n")?;
    write_page(trees.docs.path(), "placeholder.md", "# P\n")?;
    let world = World::new(&trees, false)?;
    let builder = world.fresh_full_builder()?;
    builder.rebuild()?;

    fs::remove_dir_all(trees.extra.path())?;
    write_page(trees.docs.path(), "guides/claimant.md", &identified(id))?;
    let snapshot = builder.rebuild()?;

    assert_page(&snapshot, &RootName::PRIMARY, id, "guides/claimant.md")?;
    assert_page(&snapshot, &world.extra, id, "mirror/page.md")?;
    // The entire previous section survives, including the page outside the shared-id case.
    let section = snapshot.section(&world.extra);
    let keep = rooted_path(&world.extra, "mirror/keep.md")?;
    let shared = TreePath::require("mirror/page.md")?;
    assert_eq!(section.pages.len(), 2);
    assert!(section.pages.iter().any(|page| page.path == keep.path));
    assert!(section.pages.iter().any(|page| page.path == shared));
    // The outage also leaves the down root's durable bindings intact, including the other page.
    assert!(world.harness.id_map.find(&keep)?.is_some());
    world.close()
}

#[test]
fn a_live_main_claim_coexists_with_an_unregistered_roots_identical_id_binding_no_supersede_no_issue_d2()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "guides/claimant.md", &identified(id))?;
    let registry = RootRegistry::of(vec![local_root("docs", trees.docs.path(), true)?])?;
    let world = World::with_registry(registry)?;
    let ghost = rooted_path(&RootName::require("ghost")?, "mirror/page.md")?;
    // Durable bindings can outlive configuration. A live claim in docs leaves the ghost row alone.
    world.seed_binding(&ghost, id, true)?;

    world.main_only_builder()?.rebuild()?;

    world.assert_binding(id, &rooted_path(&RootName::PRIMARY, "guides/claimant.md")?)?;
    world.assert_binding(id, &ghost)?;
    // Coexisting bindings should raise no identity issue of any kind.
    assert!(world.harness.id_map.issues()?.is_empty());
    world.close()
}

#[test]
fn detached_re_add_is_per_root_a_re_added_roots_page_keeps_its_own_id_whatever_a_live_claimant_elsewhere_holds()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "guides/claimant.md", &identified(id))?;
    write_page(trees.extra.path(), "mirror/page.md", &identified(id))?;
    let world = World::new(&trees, false)?;
    world.seed_binding(&rooted_path(&world.extra, "mirror/page.md")?, id, true)?;
    let main_only = RootRegistry::of(vec![local_root("docs", trees.docs.path(), true)?])?;
    // Detach extra from the registry while docs claims the same id in the same database.
    world
        .fresh_builder(vec![local_source(main_only.primary())?], &main_only)?
        .rebuild()?;
    world.assert_binding(id, &rooted_path(&RootName::PRIMARY, "guides/claimant.md")?)?;

    // Re-adding extra restores its page under its own root because identity is root-scoped.
    let snapshot = world.fresh_full_builder()?.rebuild()?;
    assert_page(&snapshot, &RootName::PRIMARY, id, "guides/claimant.md")?;
    assert_page(&snapshot, &world.extra, id, "mirror/page.md")?;
    world.close()
}

#[test]
fn per_root_url_space_identical_slugs_in_two_roots_both_keep_their_url_path_and_emit_distinct_root_qualified_urls_c3()
-> TestResult {
    let trees = Trees::new()?;
    write_page(
        trees.docs.path(),
        "guides/setup.md",
        "# Setup\n\nmain body\n",
    )?;
    write_page(
        trees.extra.path(),
        "guides/setup.md",
        "# Setup\n\nextra body\n",
    )?;
    write_page(
        trees.docs.path(),
        "guides/zz-clash.md",
        "---\nslug: setup\n---\n\n# Clash\n",
    )?;
    let world = World::new(&trees, false)?;
    let snapshot = world.fresh_full_builder()?.rebuild()?;

    let main = &snapshot.by_path()[&rooted_path(&RootName::PRIMARY, "guides/setup.md")?];
    let extra = &snapshot.by_path()[&rooted_path(&world.extra, "guides/setup.md")?];
    // The root segment gives the pages distinct wire URLs even though their relative paths match.
    assert!(main.url_path.is_some());
    assert_eq!(main.url_path, extra.url_path);
    assert_eq!(main.url().as_deref(), Some("/docs/guides/setup"));
    assert_eq!(extra.url().as_deref(), Some("/extra/guides/setup"));

    // The collision is within docs, where setup.md sorts ahead of zz-clash.md by raw path bytes.
    let clash = &snapshot.by_path()[&rooted_path(&RootName::PRIMARY, "guides/zz-clash.md")?];
    assert_eq!(clash.url_path, None);
    let collision_roots: Vec<_> = world
        .harness
        .id_map
        .issues()?
        .into_iter()
        .filter_map(|issue| match issue {
            IdentityIssue::PathSlugCollision(collision) => Some(collision.root),
            _ => None,
        })
        .collect();
    assert_eq!(collision_roots, [RootName::PRIMARY]);
    world.close()
}

#[test]
fn lowercase_rescue_is_scoped_per_root_a_case_variant_in_one_root_never_rescues_in_the_other()
-> TestResult {
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "Docs/Page.md", "# Main\n")?;
    write_page(trees.extra.path(), "other.md", "# Extra\n")?;
    let world = World::new(&trees, false)?;
    let snapshot = world.fresh_full_builder()?.rebuild()?;
    let probe = TreePath::require("docs/page.md")?;

    assert_eq!(
        snapshot
            .view(&RootName::PRIMARY)
            .case_insensitive_matches(&probe),
        [TreePath::require("Docs/Page.md")?]
    );
    assert!(
        snapshot
            .view(&world.extra)
            .case_insensitive_matches(&probe)
            .is_empty()
    );
    world.close()
}

#[test]
fn r19_a_cross_root_move_records_no_alias_a_bare_id_cross_root_move_is_undecidable_per_root_identity_c5()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let content = identified_with_title(id, "Origin");
    let trees = Trees::new()?;
    write_page(trees.extra.path(), "notes/origin.md", &content)?;
    let world = World::new(&trees, false)?;
    // Keep main populated, as it is in practice.
    write_page(trees.docs.path(), "placeholder.md", "# P\n")?;
    let builder = world.fresh_full_builder()?;
    builder.rebuild()?;

    // Either root can legally hold this id, so a deletion and a new claim cannot establish a move.
    fs::remove_file(trees.extra.path().join("notes/origin.md"))?;
    write_page(trees.docs.path(), "notes/arrived.md", &content)?;
    builder.rebuild()?;

    let aliases = &world.harness.registry;
    assert_eq!(
        aliases.find(&rooted_path(&world.extra, "notes/origin")?),
        None
    );
    assert_eq!(
        aliases.find(&rooted_path(&RootName::PRIMARY, "notes/origin")?),
        None
    );
    world.close()
}

#[test]
fn r19_a_same_root_move_still_records_its_alias_in_that_roots_namespace() -> TestResult {
    let id = PageId::require(CONTESTED)?;
    let content = identified_with_title(id, "Origin");
    let trees = Trees::new()?;
    write_page(trees.extra.path(), "notes/origin.md", &content)?;
    write_page(trees.docs.path(), "placeholder.md", "# P\n")?;
    let world = World::new(&trees, false)?;
    let builder = world.fresh_full_builder()?;
    builder.rebuild()?;

    // A new URL for the same rooted id is a move within extra.
    fs::remove_file(trees.extra.path().join("notes/origin.md"))?;
    write_page(trees.extra.path(), "notes/arrived.md", &content)?;
    builder.rebuild()?;

    assert_eq!(
        world
            .harness
            .registry
            .find(&rooted_path(&world.extra, "notes/origin")?),
        Some(RootedPageId {
            root: world.extra.clone(),
            id
        })
    );
    world.close()
}

#[test]
fn the_rooted_checkpoint_closes_a_down_time_same_root_move_the_first_rebuild_aliases_from_the_persisted_root_url()
-> TestResult {
    let id = PageId::require(CONTESTED)?;
    let content = identified_with_title(id, "Origin");
    let trees = Trees::new()?;
    write_page(trees.extra.path(), "notes/origin.md", &content)?;
    write_page(trees.docs.path(), "placeholder.md", "# P\n")?;
    let world = World::new(&trees, false)?;
    world.fresh_full_builder()?.rebuild()?;

    // The first builder is gone. Startup has only the durable checkpoint for the old URL.
    fs::remove_file(trees.extra.path().join("notes/origin.md"))?;
    write_page(trees.extra.path(), "notes/arrived.md", &content)?;
    world.fresh_full_builder()?.rebuild()?;

    assert_eq!(
        world
            .harness
            .registry
            .find(&rooted_path(&world.extra, "notes/origin")?),
        Some(RootedPageId {
            root: world.extra.clone(),
            id
        })
    );
    world.close()
}

#[test]
fn link_reports_are_rooted_identical_relative_paths_in_two_roots_never_merge_their_failures_the_codex_confirm_round_pin()
-> TestResult {
    let trees = Trees::new()?;
    write_page(trees.docs.path(), "guides/g.md", "# G\n\n[broken](#nope)\n")?;
    write_page(trees.extra.path(), "guides/g.md", "# G\n\nno links here\n")?;
    let world = World::new(&trees, false)?;
    let snapshot = world.fresh_full_builder()?.rebuild()?;

    // The renderer's broken fragment belongs only to the docs copy of the shared path.
    let broken = LinkChecker.check(&snapshot)?.broken;
    let [only] = broken.as_slice() else {
        panic!("expected one broken link, got {broken:?}");
    };
    assert_eq!(only.page, rooted_path(&RootName::PRIMARY, "guides/g.md")?);
    world.close()
}
