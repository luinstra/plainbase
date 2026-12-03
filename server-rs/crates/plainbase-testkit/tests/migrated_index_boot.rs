use std::error::Error;
use std::fs;
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat::SystemClock;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::page::{PageId, PageIndexView};
use plainbase_domain::render::MarkdownRenderer;
use plainbase_domain::repository::{
    IdMapRepository, NoRetirements, NoTopology, RetirementRepository,
};
use plainbase_domain::root::{
    BindingLatch, ObservationEpoch, RootAvailability, RootConvergence, RootLimbo, RootName,
    RootRegistry, RootedPath,
};
use plainbase_domain::service::{
    CitationFactory, FrontmatterPatcher, IndexBuilder, IndexBuilderPorts, IndexBuilderSource,
    PageIdentityService, UrlAliasRegistry, UuidV7IdProvider,
};
use plainbase_fs::LocalContentStore;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_store::sqldelight::{
    DatabaseFactory, SqlDelightIdMapRepository, SqlDelightPageCheckpointRepository,
    SqlDelightRetirementRepository, SqlDelightUrlAliasRepository,
};
use plainbase_testkit::{allow_all_policies, local_root, write_page};
use rusqlite::Connection;

const BASELINE_HEAD: &str = "baseline-head";

#[test]
fn a_healthy_install_upgrades_to_v14_with_an_empty_limbo_set_22_the_boot_boundary_the_schema_rows_cannot_prove()
-> Result<(), Box<dyn Error + Send + Sync>> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("plainbase.db");
    let content = dir.path().join("content");
    let id = PageId::require("07070707-0707-0707-0707-070707070707")?;
    let relative_path = "guides/deploy.md";
    let path = TreePath::require(relative_path)?;
    let root = RootName::PRIMARY;

    // The index harness opens its own fresh current-schema database, leaving no v13
    // schema to migrate. The first pass witnesses every page, so nothing is reaped.
    fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/main/sqldelight/schema/13.db"
        ),
        &db_path,
    )?;
    {
        let raw = Connection::open(&db_path)?;
        raw.pragma_update(None, "user_version", 13)?;
        raw.execute(
            "INSERT INTO id_map(root, path, id, materialized) VALUES ('main', ?1, ?2, 1)",
            rusqlite::params![relative_path, id.to_byte_array().as_slice()],
        )?;
    }
    write_page(
        &content,
        relative_path,
        &format!("---\nid: {id}\ntitle: Deploy\n---\n\n# Deploy\n"),
    )?;

    let db = Arc::new(DatabaseFactory::create_driver(&db_path)?);
    let registry = RootRegistry::of(vec![local_root(root.value(), &content, true)?])?;
    let id_map = Arc::new(SqlDelightIdMapRepository::new(db.clone()));
    let retirements = Arc::new(SqlDelightRetirementRepository::new(db.clone()));
    let limbo = Arc::new(RootLimbo::default());
    let source = IndexBuilderSource::new(
        registry.primary().clone(),
        Arc::new(LocalContentStore::new(content)?),
        Arc::new(BaselineHistory),
    );
    let builder = IndexBuilder::new(
        vec![source],
        &|root| {
            registry
                .rank(root)
                .map_or(-1, |rank| i32::try_from(rank).unwrap_or(i32::MAX))
        },
        IndexBuilderPorts {
            frontmatter_parser: Arc::new(FrontmatterReader),
            renderer_factory: Arc::new(render),
            identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
            patcher: Arc::new(FrontmatterPatcher::default()),
            id_map: id_map.clone(),
            alias_registry: Arc::new(UrlAliasRegistry::new(Arc::new(
                SqlDelightUrlAliasRepository::new(db.clone()),
            ))?),
            checkpoint: Arc::new(SqlDelightPageCheckpointRepository::new(db)),
            citations: CitationFactory,
            registered_roots: [root.clone()].into(),
            listeners: Vec::new(),
            page_listeners: Vec::new(),
            search_indexer: None,
            availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
            retirements: retirements.clone(),
            limbo: limbo.clone(),
            epochs: Arc::new(ObservationEpoch::new(
                Arc::new(NoRetirements),
                Arc::new(RootConvergence::new()),
            )),
            bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
            policies: allow_all_policies([root.clone()]),
        },
    )?;

    let snapshot = builder.rebuild()?;
    let rooted_path = RootedPath {
        root: root.clone(),
        path,
    };
    // The witnessed page keeps its original identity.
    assert_eq!(snapshot.by_path()[&rooted_path].id, id);
    // A healthy upgrade mints no retirement proofs.
    assert!(id_map.retired_bindings()?.is_empty());
    // Every page is present, so limbo stays empty.
    assert_eq!(limbo.count(&root), 0);
    // The checkpoint records a baseline for later scans.
    assert_eq!(retirements.git_head(&root)?.as_deref(), Some(BASELINE_HEAD));
    Ok(())
}

fn render(view: &dyn PageIndexView) -> Box<dyn MarkdownRenderer + '_> {
    Box::new(PulldownRenderer::new(view))
}

// One stable HEAD lets the first pass establish a checkpoint without any deletion evidence.
struct BaselineHistory;

impl HistoryProvider for BaselineHistory {
    fn enabled(&self) -> bool {
        true
    }

    fn current_head(&self) -> Option<String> {
        Some(BASELINE_HEAD.to_owned())
    }

    fn is_ancestor(&self, _: &str, _: &str) -> bool {
        true
    }

    fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
        Some(IndexSet::new())
    }

    fn commit(
        &self,
        _: &TreePath,
        _: &[u8],
        _: Option<&CommitIdentity>,
        _: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        Ok(None)
    }

    fn commit_changes(
        &self,
        _: &[HistoryChange],
        _: &str,
        _: &CommitIdentity,
        _: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        panic!("rebuilding the index does not commit changes")
    }

    fn last_commits(&self, _: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        Ok(IndexMap::new())
    }

    fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        Ok(Vec::new())
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        Ok(FileDiff {
            from: from.to_owned(),
            to: to.to_owned(),
            path: path.clone(),
            unified_diff: String::new(),
        })
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        Ok(())
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        Ok(())
    }
}
