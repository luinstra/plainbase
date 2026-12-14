use std::error::Error;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use indexmap::IndexSet;
use plainbase_domain::content::{ContentStore, TreePath};
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::model::{IdentityIssue, WriteOutcome};
use plainbase_domain::page::{Frontmatter, FrontmatterParser, PageId, PageIndex};
use plainbase_domain::repository::{
    BindOutcome, ClaimantState, DirtyPageRepository, IdBinding, IdMapRepository,
    PageCheckpointRepository, Stage, StoreError, Supersession,
};
use plainbase_domain::root::{RetiredBinding, RootName, RootRegistry, RootedPageId, RootedPath};
use plainbase_domain::service::{
    CreateIntent, IdProvider, IndexBuilderSource, Outcome, PublicationListener, WriteHistoryHook,
    WriteIntent,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_testkit::{
    IndexHarness, IndexHarnessOptions, local_root, page_content, with_temp_tree, write_page,
};

pub mod support;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

struct BindingAtCommit {
    id_map: Arc<dyn IdMapRepository>,
    dirty_pages: Arc<dyn DirtyPageRepository>,
    id: PageId,
}

impl WriteHistoryHook for BindingAtCommit {
    fn commit(
        &self,
        root: &RootName,
        path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        // The create's bind must already be visible here, before its rebuild can repair a split binding.
        let target = RootedPath {
            root: root.clone(),
            path: path.clone(),
        };
        let binding = self
            .id_map
            .find(&target)
            .map_err(|error| HistoryError::Other(Box::new(error)))?;
        if !binding.is_some_and(|binding| binding.id == self.id && binding.materialized) {
            return Err(HistoryError::Other(
                "create's binding is missing from the fixture app database".into(),
            ));
        }
        let dirty_page = self
            .dirty_pages
            .get(&RootedPageId {
                root: root.clone(),
                id: self.id,
            })
            .map_err(|error| HistoryError::Other(Box::new(error)))?;
        if !dirty_page.is_some_and(|page| page.path == target && page.stage == Stage::Writing) {
            return Err(HistoryError::Other(
                "create's write-ahead mark is missing from the fixture journal at commit time"
                    .into(),
            ));
        }
        Ok(Some("checked create binding and journal".into()))
    }
}

#[test]
fn rebuild_and_write_share_persistent_bindings() -> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "page-010.md", &page_content(10))?),
        |root| {
            let harness = IndexHarness::new(root)?;
            let data_dir = harness.data_dir().to_owned();
            let docs = RootName::PRIMARY;
            assert!(data_dir.join("plainbase.db").is_file());
            assert!(data_dir.join("search.db").is_file());
            assert!(!harness.epochs.is_open(&docs)?);
            let first = harness.builder.rebuild()?;
            let original = &first.pages()[0];
            let original_target = RootedPath {
                root: docs.clone(),
                path: original.path.clone(),
            };
            let original_binding = harness
                .id_map
                .find(&original_target)?
                .expect("initial binding");
            assert_eq!(original_binding.id, original.id);
            assert!(!original_binding.materialized);
            assert_eq!(
                harness.checkpoints.load().get(&original.rooted()),
                Some(&original.url_path)
            );
            assert!(first.render_html(original).contains("<h2"));
            let Outcome::Results(hits) =
                harness.search.search(Some("sibling"), None, None, None)?
            else {
                panic!("expected an FTS result after full publication");
            };
            assert!(hits.hits.iter().any(|hit| hit.page_id == original.id));

            let created_id = harness.identity_provider.next();
            let new_page = CreateIntent {
                page_id: created_id,
                root: docs.clone(),
                path: TreePath::require("new.md")?,
                bytes: format!("---\nid: {created_id}\n---\n\n# New page\n").into_bytes(),
                author: None,
                committer: None,
            };
            let hook = Arc::new(BindingAtCommit {
                id_map: harness.id_map.clone(),
                dirty_pages: harness.dirty_pages.clone(),
                id: created_id,
            });
            let create = harness.write_pipeline(Some(hook), None, None);
            let outcome = create.create(&support::create_grant_for_tests(), &new_page)?;
            assert!(
                matches!(
                    &outcome,
                    WriteOutcome::Written { commit, .. }
                        if commit.as_deref() == Some("checked create binding and journal")
                ),
                "{outcome:?}"
            );
            assert_eq!(fs::read(root.join("new.md"))?, new_page.bytes);
            assert!(
                harness
                    .dirty_pages
                    .get(&RootedPageId {
                        root: docs.clone(),
                        id: created_id,
                    })?
                    .is_none()
            );

            let rebuilt = harness.builder.rebuild()?;
            let edited = rebuilt
                .page_at(&original.rooted())
                .expect("unmaterialized ID survives rebuild");
            let bytes = format!("{}\nquartzriver\n", edited.markdown).into_bytes();
            let edit = WriteIntent {
                page_id: edited.id,
                root: docs.clone(),
                path: edited.path.clone(),
                base_hash: edited.content_hash.clone(),
                bytes,
                author: None,
                committer: None,
            };
            let save = harness.write_pipeline(None, None, None);
            let outcome = save.write(&support::grant_for_tests(), &edit)?;
            assert!(
                matches!(outcome, WriteOutcome::Written { .. }),
                "{outcome:?}"
            );
            assert_eq!(fs::read(root.join("page-010.md"))?, edit.bytes);
            assert_eq!(
                harness.id_map.find(&original_target)?,
                Some(original_binding)
            );
            assert!(harness.dirty_pages.get(&original.rooted())?.is_none());
            let Outcome::Results(hits) =
                harness
                    .search
                    .search(Some("quartzriver"), None, None, Some(docs))?
            else {
                panic!("expected an FTS result after targeted write");
            };
            assert_eq!(hits.hits.first().map(|hit| hit.page_id), Some(original.id));
            assert_eq!(harness.session_count_for_test()?, 0);

            let app_db = harness.app_db.clone();
            let search_db = harness.search_db.clone();
            harness.close()?;
            assert!(
                app_db
                    .autocommit::<_, plainbase_domain::repository::StoreError>(|_| Ok(()))
                    .is_err()
            );
            assert!(
                search_db
                    .read::<_, plainbase_domain::repository::StoreError>(|_| Ok(()))
                    .is_err()
            );
            assert!(!data_dir.exists());
            Ok(())
        },
    )
}

struct CountingIdMap {
    inner: Arc<dyn IdMapRepository>,
    binds: AtomicUsize,
}

impl IdMapRepository for CountingIdMap {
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
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RetiredBinding>, StoreError> {
        self.inner.retired_at(root, id)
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
        self.binds.fetch_add(1, Ordering::Relaxed);
        self.inner.bind(path, id, materialized, supersession)
    }

    fn confirm_unchanged_bindings(&self, expected: &[IdBinding]) -> Result<bool, StoreError> {
        self.inner.confirm_unchanged_bindings(expected)
    }

    fn mark_materialized(&self, path: &RootedPath) -> Result<(), StoreError> {
        self.inner.mark_materialized(path)
    }

    fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
        self.inner.bindings()
    }

    fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
        self.inner.roots()
    }

    fn record(&self, issue: &IdentityIssue) -> Result<(), StoreError> {
        self.inner.record(issue)
    }

    fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
        self.inner.issues()
    }
}

#[derive(Default)]
struct CountingParser(AtomicUsize);

impl FrontmatterParser for CountingParser {
    fn parse(&self, source: &[u8]) -> Frontmatter {
        self.0.fetch_add(1, Ordering::Relaxed);
        FrontmatterReader.parse(source)
    }
}

struct ParserAtCommit {
    parser: Arc<CountingParser>,
    before_create: usize,
}

impl WriteHistoryHook for ParserAtCommit {
    fn commit(
        &self,
        _root: &RootName,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        let actual = self.parser.0.load(Ordering::Relaxed);
        let expected = self.before_create + 1;
        if actual != expected {
            return Err(HistoryError::Other(
                format!("create's URL-collision check should use the injected parser: expected {expected} calls at commit, got {actual}")
                    .into(),
            ));
        }
        Ok(Some("checked create parser".into()))
    }
}

#[derive(Default)]
struct CheckpointAtPublication {
    checkpoints: OnceLock<Arc<dyn PageCheckpointRepository>>,
    calls: AtomicUsize,
}

impl PublicationListener for CheckpointAtPublication {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        _retired: &IndexSet<RootedPageId>,
    ) -> TestResult {
        let Some(checkpoints) = self.checkpoints.get() else {
            return Err("checkpoint probe was never connected".into());
        };
        let paths = checkpoints.load();
        if let Some(page) = snapshot.pages().first()
            && paths.get(&page.rooted()) == Some(&page.url_path)
        {
            self.calls.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[test]
fn injected_ports_use_the_real_tree_and_follow_checkpoint_publication() -> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "wrapped/page.md", &page_content(18))?),
        |root| {
            let store = Arc::new(LocalContentStore::new(root.join("wrapped"))?);
            let parser = Arc::new(CountingParser::default());
            let checkpoint_probe = Arc::new(CheckpointAtPublication::default());
            let decorated_repository = Arc::new(OnceLock::new());
            let capture_wrapper = decorated_repository.clone();
            let renderer_calls = Arc::new(AtomicUsize::new(0));
            let calls = renderer_calls.clone();
            let harness = IndexHarness::with_options(
                root,
                IndexHarnessOptions {
                    content_store: Some(store.clone()),
                    frontmatter_parser: Some(parser.clone()),
                    renderer_factory: Some(Arc::new(move |view| {
                        calls.fetch_add(1, Ordering::Relaxed);
                        Box::new(PulldownRenderer::new(view))
                    })),
                    decorate_id_map: Some(Box::new(move |repo| {
                        let wrapper = Arc::new(CountingIdMap {
                            inner: repo,
                            binds: AtomicUsize::new(0),
                        });
                        assert!(capture_wrapper.set(wrapper.clone()).is_ok());
                        wrapper
                    })),
                    listeners: vec![checkpoint_probe.clone()],
                    ..IndexHarnessOptions::default()
                },
            )?;
            assert!(
                checkpoint_probe
                    .checkpoints
                    .set(harness.checkpoints.clone())
                    .is_ok()
            );
            let store: Arc<dyn ContentStore> = store;
            assert!(Arc::ptr_eq(&harness.stores(&RootName::PRIMARY)?, &store));
            let wrapper = decorated_repository.get().expect("decorator called");
            let wrapped_id_map: Arc<dyn IdMapRepository> = wrapper.clone();
            assert!(Arc::ptr_eq(&harness.id_map, &wrapped_id_map));
            let snapshot = harness.builder.rebuild()?;
            assert!(
                wrapper.binds.load(Ordering::Relaxed) > 0,
                "rebuild did not bind through the decorated repository"
            );
            assert_eq!(snapshot.pages().len(), 1);
            assert_eq!(snapshot.pages()[0].path, TreePath::require("page.md")?);
            assert_eq!(snapshot.pages()[0].title, "Page 018");
            assert!(snapshot.render_html(&snapshot.pages()[0]).contains("<h2"));
            assert_eq!(parser.0.load(Ordering::Relaxed), 1);
            assert!(renderer_calls.load(Ordering::Relaxed) > 0);
            assert_eq!(checkpoint_probe.calls.load(Ordering::Relaxed), 1);

            let created_id = harness.identity_provider.next();
            let new_page = CreateIntent {
                page_id: created_id,
                root: RootName::PRIMARY,
                path: TreePath::require("new.md")?,
                bytes: format!("---\nid: {created_id}\n---\n\n# New page\n").into_bytes(),
                author: None,
                committer: None,
            };
            let hook = Arc::new(ParserAtCommit {
                before_create: parser.0.load(Ordering::Relaxed),
                parser,
            });
            let pipeline = harness.write_pipeline(Some(hook), None, None);
            let outcome = pipeline.create(&support::create_grant_for_tests(), &new_page)?;
            assert!(
                matches!(
                    &outcome,
                    WriteOutcome::Written { commit, .. }
                        if commit.as_deref() == Some("checked create parser")
                ),
                "{outcome:?}"
            );
            harness.close()
        },
    )
}

#[test]
fn explicit_sources_keep_registry_rank_and_primary_write_overrides_stay_rooted() -> TestResult {
    with_temp_tree(
        |root| {
            for dir in ["docs", "notes", "unscanned", "override"] {
                write_page(root, &format!("{dir}/page.md"), &page_content(17))?;
            }
            Ok(())
        },
        |root| {
            let docs = local_root("docs", &root.join("docs"), true)?;
            let notes = local_root("notes", &root.join("notes"), true)?;
            let unscanned = local_root("unscanned", &root.join("unscanned"), true)?;
            let registry = RootRegistry::of(vec![notes.clone(), docs.clone(), unscanned.clone()])?;
            let sources = [docs, notes]
                .into_iter()
                .map(|configured| {
                    let store = LocalContentStore::new(root.join(configured.name.value()))?
                        .with_root_name(configured.name.clone());
                    Ok(IndexBuilderSource::new(
                        configured,
                        Arc::new(store),
                        Arc::new(NoOpHistoryProvider),
                    ))
                })
                .collect::<std::io::Result<Vec<_>>>()?;
            let harness = IndexHarness::with_options(
                root,
                IndexHarnessOptions {
                    root_registry: Some(Arc::new(registry)),
                    sources: Some(sources),
                    ..IndexHarnessOptions::default()
                },
            )?;
            assert_eq!(harness.actual_sources()[0].root.name, RootName::PRIMARY);
            assert!(harness.policies.contains_key(&unscanned.name));
            assert_eq!(
                harness
                    .stores(&unscanned.name)
                    .err()
                    .expect("root without a source")
                    .to_string(),
                "no store for root 'unscanned' in this harness"
            );
            let snapshot = harness.builder.rebuild()?;
            assert_eq!(snapshot.pages().len(), 2);
            assert_eq!(snapshot.pages()[0].root.value(), "notes");
            assert_eq!(snapshot.pages()[1].root, RootName::PRIMARY);

            let override_store = Arc::new(LocalContentStore::new(root.join("override"))?);
            override_store.scan()?;
            let pipeline = harness.write_pipeline(None, Some(override_store), None);
            for (page, expected_dir) in snapshot.pages().iter().zip(["notes", "override"]) {
                let edit = WriteIntent {
                    page_id: page.id,
                    root: page.root.clone(),
                    path: page.path.clone(),
                    base_hash: page.content_hash.clone(),
                    bytes: format!("{}\nEdited under {}.\n", page.markdown, page.root).into_bytes(),
                    author: None,
                    committer: None,
                };
                let outcome = pipeline.write(&support::grant_for_tests(), &edit)?;
                assert!(
                    matches!(outcome, WriteOutcome::Written { .. }),
                    "{outcome:?}"
                );
                assert_eq!(
                    fs::read(root.join(expected_dir).join("page.md"))?,
                    edit.bytes
                );
            }
            assert_eq!(
                fs::read_to_string(root.join("docs/page.md"))?,
                page_content(17)
            );
            harness.close()
        },
    )
}
