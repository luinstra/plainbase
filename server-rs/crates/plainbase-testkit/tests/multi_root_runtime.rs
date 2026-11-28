//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/MultiRootRuntimeTest.kt`, the tests that drive the index
//! directly or go through the composed HTTP module.
//!
//! A root that is not serving never destroys durable state on the way: a vanished, unmounted or detached root keeps its
//! bindings, checkpoints, search rows and recovery records. Only an unbroken observation of a tree can prove one of its
//! pages deleted.
//! A vanished root must answer with a retryable error. A 404 tells an agent to discard citations for content that
//! can come back. Write errors must also distinguish root loss from a file fault or a confirmed deletion.

use std::collections::BTreeSet;
use std::error::Error;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode, header};
use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::kt::{SystemClock, decode_to_string};
use plainbase_domain::page::{IndexedPage, PageId};
use plainbase_domain::repository::{
    BindOutcome, DirtyPage, DirtyPageRepository, Stage, Supersession,
};
use plainbase_domain::root::{
    BreakCause, Root, RootAvailability, RootName, RootRegistry, RootedPageId, RootedPath,
    UnavailableCause,
};
use plainbase_domain::search::SearchProvider;
use plainbase_domain::service::IndexBuilderSource;
use plainbase_fs::LocalContentStore;
use plainbase_git::{GitError, NoOpHistoryProvider};
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, local_root, write_page};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

pub mod support;

use support::rest::live_path_of;
use support::rest_auth::primitive_content as body_primitive_content;
use support::rest_module::rest_module_client;
use support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, seed_page as seed_rest_page,
};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

struct TwoRootDirs {
    main: PathBuf,
    extra: PathBuf,
    parent: TempDir,
}

impl TwoRootDirs {
    fn new(seed_extra: bool) -> TestResult<Self> {
        let parent = tempfile::Builder::new().prefix("pb-mr").tempdir()?;
        let main = parent.path().join("main-root");
        let extra = parent.path().join("extra-root");
        fs::create_dir(&main)?;
        fs::create_dir(&extra)?;
        seed_page(&main, "guides/deploy.md", "Deploy")?;
        if seed_extra {
            seed_page(&extra, "notes/rollback.md", "Rollback")?;
        }
        Ok(Self {
            main,
            extra,
            parent,
        })
    }
}

/// Keep both trees under one owner so a fixture that renames a root aside still cleans it up.
pub fn two_roots<T>(
    seed_extra: bool,
    block: impl FnOnce(&Path, &Path) -> TestResult<T>,
) -> TestResult<T> {
    let dirs = TwoRootDirs::new(seed_extra)?;
    block(&dirs.main, &dirs.extra)
}

pub async fn tree_roots(router: &Router) -> TestResult<Vec<Value>> {
    response_array(router, "/api/v1/tree", "roots").await
}

pub async fn health_roots(router: &Router) -> TestResult<Vec<Value>> {
    response_array(router, "/healthz", "roots").await
}

async fn get(router: &Router, uri: &str) -> TestResult<Response> {
    Ok(router
        .clone()
        .oneshot(Request::get(uri).body(Body::empty())?)
        .await?)
}

async fn response_json(router: &Router, uri: &str) -> TestResult<Value> {
    read_json(get(router, uri).await?).await
}

async fn read_json(response: Response) -> TestResult<Value> {
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_str(&decode_to_string(&body))?)
}

async fn post_json(router: &Router, uri: &str, body: String) -> TestResult<Response> {
    Ok(router
        .clone()
        .oneshot(
            Request::post(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))?,
        )
        .await?)
}

async fn post_empty(router: &Router, uri: &str) -> TestResult<Response> {
    Ok(router
        .clone()
        .oneshot(Request::post(uri).body(Body::empty())?)
        .await?)
}

async fn response_array(router: &Router, uri: &str, field: &str) -> TestResult<Vec<Value>> {
    let mut payload = response_json(router, uri).await?;
    let array = payload
        .get_mut(field)
        .ok_or_else(|| io::Error::other(format!("missing {field}")))?;
    Ok(serde_json::from_value(array.take())?)
}

fn primitive_content(entry: &Value, field: &str) -> TestResult<String> {
    match entry.get(field) {
        Some(Value::String(value)) => Ok(value.clone()),
        Some(value @ (Value::Bool(_) | Value::Number(_) | Value::Null)) => Ok(value.to_string()),
        _ => Err(io::Error::other(format!("expected a JSON primitive for {field}")).into()),
    }
}

fn primitive_column(entries: &[Value], field: &str) -> TestResult<Vec<String>> {
    entries
        .iter()
        .map(|entry| primitive_content(entry, field))
        .collect()
}

fn root_entry<'a>(entries: &'a [Value], name: &str) -> TestResult<&'a Value> {
    let mut found = None;
    for entry in entries {
        if primitive_content(entry, "root")? == name && found.replace(entry).is_some() {
            return Err(io::Error::other(format!("more than one entry for root {name}")).into());
        }
    }
    found.ok_or_else(|| io::Error::other(format!("missing entry for root {name}")).into())
}

fn with_runtime<T>(
    roots: Vec<Root>,
    options: MultiRootRestOptions,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> TestResult<T>,
) -> TestResult<T> {
    with_harness(roots, |harness| {
        let parts = harness.boot(options)?;
        with_mounted_routes(harness, parts, block)
    })
}

fn with_harness<T>(
    roots: Vec<Root>,
    block: impl FnOnce(&mut MultiRootRestHarness) -> TestResult<T>,
) -> TestResult<T> {
    let mut harness = MultiRootRestHarness::new(roots)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| block(&mut harness)));
    // The request runtime joins its blocking work before the fixture closes its databases.
    finish_rest_fixture(outcome, [harness.close()])
}

fn with_mounted_routes<T>(
    harness: &MultiRootRestHarness,
    parts: plainbase_http::RouteParts,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> TestResult<T>,
) -> TestResult<T> {
    let router = rest_module_client(parts)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(block(router, harness))
}

fn with_boot_missing_extra(
    block: impl FnOnce(&mut MultiRootRestHarness) -> TestResult,
) -> TestResult {
    two_roots(false, |main, extra| {
        let roots = vec![
            local_root("docs", main, true)?,
            local_root("extra", &extra.join("gone-forever"), true)?,
        ];
        with_harness(roots, block)
    })
}

fn with_two_root_runtime(
    options: MultiRootRestOptions,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness, &Path) -> TestResult,
) -> TestResult {
    two_roots(true, |main, extra| {
        let roots = vec![
            local_root("docs", main, true)?,
            local_root("extra", extra, true)?,
        ];
        with_runtime(roots, options, async move |router, harness| {
            block(router, harness, extra).await
        })
    })
}

pub fn page_id_in(harness: &MultiRootRestHarness, root: &str, path: &str) -> TestResult<PageId> {
    let rooted = RootedPath {
        root: RootName::require(root)?,
        path: TreePath::require(path)?,
    };
    Ok(harness
        .builder()
        .current()
        .by_path()
        .get(&rooted)
        .ok_or_else(|| io::Error::other(format!("missing indexed page {root}/{path}")))?
        .id)
}

pub fn error_code(body: &[u8]) -> TestResult<String> {
    Ok(body_primitive_content(
        decode_to_string(body).as_bytes(),
        &["error"],
        "code",
    )?)
}

/// Bound the idle-root case generously. The watcher must detect a rename without requests or a
/// manual rebuild, because moving the tree aside can leave its children and watch handles intact.
/// Deleting the children would schedule a rebuild that could mask a broken liveness probe.
pub fn await_until(message: &str, mut condition: impl FnMut() -> bool) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !condition() {
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, message).into());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

#[derive(Debug)]
pub enum StubHistory {
    /// Exercise the per-root capability flag without creating a repository.
    Enabled,
    /// The same read failure can mean a missing work tree or broken Git. Only a store probe can
    /// distinguish them. The opening rebuild's batched history lookup still succeeds.
    FailingReads,
}

impl StubHistory {
    fn check_read(&self, step: &str) -> Result<(), HistoryError> {
        match self {
            Self::Enabled => Ok(()),
            Self::FailingReads => Err(GitError::Command {
                step: step.to_owned(),
                exit_code: 128,
                stderr: "fatal: cannot change to '/gone': No such file or directory".to_owned(),
            }
            .into()),
        }
    }
}

impl HistoryProvider for StubHistory {
    fn enabled(&self) -> bool {
        true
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
        _changes: &[HistoryChange],
        _message: &str,
        _author: &CommitIdentity,
        _committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        Err(HistoryError::Other(
            io::Error::other("unused in this test").into(),
        ))
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        NoOpHistoryProvider.last_commits(paths)
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        self.check_read("log")?;
        NoOpHistoryProvider.log(path, limit)
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        self.check_read("diff")?;
        NoOpHistoryProvider.diff(from, to, path)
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

    fn is_ancestor(&self, _ancestor: &str, _descendant: &str) -> bool {
        false
    }

    fn deleted_in(&self, _from: &str, _to: &str) -> Option<IndexSet<TreePath>> {
        None
    }
}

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
        let TwoRootDirs {
            main: main_dir,
            extra: extra_dir,
            parent,
        } = TwoRootDirs::new(true)?;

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

    fn live_path_of(&self, id: PageId) -> TestResult<Option<RootedPath>> {
        Ok(live_path_of(self.harness.id_map.as_ref(), id)?)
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
    Ok(seed_rest_page(root, relative_path, title, "body.")?)
}

#[test]
fn both_roots_serve_pages_tree_entries_in_d7_order_and_cross_root_search_hits() -> TestResult {
    with_two_root_runtime(Default::default(), async |router, _, _| {
        assert_eq!(
            get(&router, "/api/v1/pages/by-path/docs/guides/deploy")
                .await?
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            get(&router, "/api/v1/pages/by-path/extra/notes/rollback")
                .await?
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            primitive_column(&tree_roots(&router).await?, "root")?,
            ["docs", "extra"]
        );
        for entry in tree_roots(&router).await? {
            assert_eq!(primitive_content(&entry, "available")?, "true");
        }
        let hits = response_array(&router, "/api/v1/search?q=body", "hits").await?;
        assert_eq!(
            primitive_column(&hits, "root")?
                .into_iter()
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["docs".to_owned(), "extra".to_owned()])
        );
        Ok(())
    })
}

#[test]
fn the_trees_primary_flag_is_the_registrys_primary_never_the_lists_first_entry() -> TestResult {
    two_roots(true, |main, extra| {
        // Putting the extra first distinguishes the configured order from primary-root identity.
        let roots = vec![
            local_root("extra", extra, true)?,
            local_root("docs", main, true)?,
        ];
        with_runtime(roots, Default::default(), async |router, _| {
            assert_eq!(
                primitive_column(&tree_roots(&router).await?, "root")?,
                ["extra", "docs"]
            );
            assert_eq!(
                primitive_column(&tree_roots(&router).await?, "primary")?,
                ["false", "true"]
            );
            Ok(())
        })
    })
}

#[test]
fn tree_display_names_are_optional_labels_and_never_replace_root_url_segments() -> TestResult {
    two_roots(true, |main, extra| {
        let mut labeled_extra = local_root("extra", extra, true)?;
        labeled_extra.display_name = Some("Team Notes".to_owned());
        with_runtime(
            vec![local_root("docs", main, true)?, labeled_extra],
            Default::default(),
            async |router, _| {
                let roots = tree_roots(&router).await?;
                let docs = root_entry(&roots, "docs")?;
                let notes = root_entry(&roots, "extra")?;
                assert!(docs.get("displayName").is_none());
                assert_eq!(primitive_content(notes, "displayName")?, "Team Notes");
                assert_eq!(primitive_content(&notes["tree"], "url")?, "/extra");
                Ok(())
            },
        )
    })
}

#[test]
fn an_extra_root_vanishing_mid_run_is_marked_its_section_is_carried_and_no_durable_row_is_deleted_for_it()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, extra| {
        let id = page_id_in(harness, "extra", "notes/rollback.md")?;
        let root = RootName::require("extra")?;
        let bindings_before = harness.id_map().bindings()?.len();
        let checkpoints_before = harness.checkpoints().load().len();
        let engine_before: IndexSet<_> = harness
            .search_provider()
            .indexed_state()?
            .into_keys()
            .collect();

        fs::remove_dir_all(extra)?;
        harness.builder().rebuild()?;

        assert!(!harness.availability().current().is_available(&root));
        assert!(
            harness
                .builder()
                .current()
                .by_rooted_id()
                .contains_key(&RootedPageId { root, id })
        );
        // The publication listeners may only delete what the pass scanned.
        assert_eq!(harness.id_map().bindings()?.len(), bindings_before);
        assert_eq!(harness.checkpoints().load().len(), checkpoints_before);
        assert_eq!(
            harness
                .search_provider()
                .indexed_state()?
                .into_keys()
                .collect::<IndexSet<_>>(),
            engine_before
        );
        assert_eq!(
            get(&router, "/api/v1/pages/by-path/docs/guides/deploy")
                .await?
                .status(),
            StatusCode::OK
        );
        Ok(())
    })
}

#[test]
fn a_read_of_a_vanished_root_answers_503_root_unavailable_with_retry_after_never_a_404()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, extra| {
        let id = page_id_in(harness, "extra", "notes/rollback.md")?;
        fs::remove_dir_all(extra)?;
        harness.builder().rebuild()?;

        let response = get(&router, &format!("/api/v1/pages/{id}")).await?;
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, usize::MAX).await?;
        assert_eq!(parts.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error_code(&body)?, "root_unavailable");
        assert_eq!(parts.headers[header::RETRY_AFTER], "300");
        assert!(
            String::from_utf8_lossy(&body).contains("The page still exists - do not discard it")
        );
        Ok(())
    })
}

fn failing_git_reads() -> MultiRootRestOptions {
    MultiRootRestOptions {
        histories: Some(Box::new(|_| Arc::new(StubHistory::FailingReads))),
        ..Default::default()
    }
}

#[test]
fn a_root_that_vanishes_during_history_is_503_root_unavailable_and_gets_marked_never_a_500_off_a_raw_git_failure()
-> TestResult {
    with_two_root_runtime(failing_git_reads(), async |router, harness, extra| {
        let id = page_id_in(harness, "extra", "notes/rollback.md")?;
        // No rebuild or watcher has marked this root, so the Git command's exit must trigger the store probe.
        fs::remove_dir_all(extra)?;
        let response = get(&router, &format!("/api/v1/pages/{id}/history")).await?;

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            error_code(&to_bytes(response.into_body(), usize::MAX).await?)?,
            "root_unavailable"
        );
        assert!(
            !harness
                .availability()
                .current()
                .is_available(&RootName::require("extra")?)
        );
        Ok(())
    })
}

#[test]
fn a_root_that_vanishes_during_diff_takes_the_same_exit_boundary_as_history() -> TestResult {
    with_two_root_runtime(failing_git_reads(), async |router, harness, extra| {
        let id = page_id_in(harness, "extra", "notes/rollback.md")?;
        fs::remove_dir_all(extra)?;
        let response = get(
            &router,
            &format!("/api/v1/pages/{id}/diff?from=aaaaaaa&to=bbbbbbb"),
        )
        .await?;

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            error_code(&to_bytes(response.into_body(), usize::MAX).await?)?,
            "root_unavailable"
        );
        assert!(
            !harness
                .availability()
                .current()
                .is_available(&RootName::require("extra")?)
        );
        Ok(())
    })
}

#[test]
fn a_genuine_git_failure_on_a_live_root_still_surfaces_as_itself_a_real_fault_is_never_laundered_into_root_down()
-> TestResult {
    with_two_root_runtime(failing_git_reads(), async |router, harness, _| {
        let id = page_id_in(harness, "extra", "notes/rollback.md")?;
        let response = get(&router, &format!("/api/v1/pages/{id}/history")).await?;

        // The same Git failure can occur on a live tree, which must keep serving.
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(
            harness
                .availability()
                .current()
                .is_available(&RootName::require("extra")?)
        );
        Ok(())
    })
}

#[test]
fn the_tree_flips_its_entry_to_available_false_with_an_empty_subtree_never_the_stale_carried_listing()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, extra| {
        fs::remove_dir_all(extra)?;
        harness.builder().rebuild()?;

        let roots = tree_roots(&router).await?;
        let entry = root_entry(&roots, "extra")?;
        assert_eq!(primitive_content(entry, "available")?, "false");
        let children = entry["tree"]["children"]
            .as_array()
            .ok_or("missing tree children")?;
        assert_eq!(children.len(), 0);
        Ok(())
    })
}

#[test]
fn health_lists_the_root_as_unavailable_with_its_cause_token_and_the_top_level_status_stays_ok()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, extra| {
        fs::remove_dir_all(extra)?;
        harness.builder().rebuild()?;

        // Losing an extra root must not make a liveness probe restart the whole server.
        assert_eq!(
            primitive_content(&response_json(&router, "/healthz").await?, "status")?,
            "ok"
        );
        let roots = health_roots(&router).await?;
        let entry = root_entry(&roots, "extra")?;
        assert_eq!(primitive_content(entry, "available")?, "false");
        assert_eq!(primitive_content(entry, "reason")?, "vanished");
        Ok(())
    })
}

#[test]
fn an_idle_root_that_vanishes_is_marked_503s_and_reports_unavailable_with_no_write_no_rescan_and_no_manual_rebuild()
-> TestResult {
    let options = MultiRootRestOptions {
        live_watchers: true,
        ..Default::default()
    };
    with_two_root_runtime(options, async |router, harness, extra| {
        let id = page_id_in(harness, "extra", "notes/rollback.md")?;
        let root = RootName::require("extra")?;

        // Renaming the tree leaves its children intact, so their delete events cannot trigger a rebuild.
        fs::rename(extra, extra.with_file_name("extra-root-unmounted"))?;
        await_until(
            "an idle root's loss was never detected: it would keep serving carried bytes as available",
            || !harness.availability().current().is_available(&root),
        )?;

        let response = get(&router, &format!("/api/v1/pages/{id}")).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            error_code(&to_bytes(response.into_body(), usize::MAX).await?)?,
            "root_unavailable"
        );
        let roots = health_roots(&router).await?;
        let entry = root_entry(&roots, "extra")?;
        assert_eq!(primitive_content(entry, "available")?, "false");
        assert_eq!(primitive_content(entry, "reason")?, "vanished");
        assert_eq!(
            get(&router, "/api/v1/pages/by-path/docs/guides/deploy")
                .await?
                .status(),
            StatusCode::OK
        );
        Ok(())
    })
}

#[test]
fn search_drops_hits_from_a_root_that_is_not_serving_a_live_search_must_never_surface_stale_content()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, extra| {
        fs::remove_dir_all(extra)?;
        harness.builder().rebuild()?;

        let hits = response_array(&router, "/api/v1/search?q=body", "hits").await?;
        assert!(!hits.is_empty());
        assert_eq!(
            primitive_column(&hits, "root")?
                .into_iter()
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["docs".to_owned()])
        );
        Ok(())
    })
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

#[test]
fn a_root_whose_watcher_cannot_see_its_whole_tree_is_available_and_honest_coverage_partial_pages_still_200()
-> TestResult {
    let options = MultiRootRestOptions {
        live_watchers: true,
        ..Default::default()
    };
    with_two_root_runtime(options, async |router, harness, _| {
        let root = RootName::require("extra")?;
        // Inject through the same holder as a watcher registration failure. Changing permissions could also
        // break the scan, which would exercise a different reason for degraded convergence.
        harness.convergence().record(&root, false);

        let roots = health_roots(&router).await?;
        let entry = root_entry(&roots, "extra")?;
        assert_eq!(primitive_content(entry, "available")?, "true");
        assert!(entry.get("reason").is_none());
        assert_eq!(
            get(&router, "/api/v1/pages/by-path/extra/notes/rollback")
                .await?
                .status(),
            StatusCode::OK
        );
        assert!(harness.availability().current().is_available(&root));
        assert_eq!(primitive_content(entry, "coverage")?, "partial");
        assert!(
            root_entry(&health_roots(&router).await?, "docs")?
                .get("coverage")
                .is_none()
        );

        // A successful watcher retry can clear partial coverage while the server keeps running.
        harness.convergence().record(&root, true);
        assert!(
            root_entry(&health_roots(&router).await?, "extra")?
                .get("coverage")
                .is_none()
        );
        Ok(())
    })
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
fn a_root_unavailable_since_boot_no_watcher_health_names_it_and_its_persisted_binding_answers_503_not_404()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
    with_boot_missing_extra(|harness| {
        harness.id_map_only("extra", "notes/rollback.md", id)?;
        let parts = harness.boot(Default::default())?;
        let root = RootName::require("extra")?;
        assert_eq!(harness.watched, [RootName::PRIMARY]);
        let availability = harness.availability().current();
        let unavailable = availability
            .unavailable()
            .get(&root)
            .ok_or("missing boot availability entry for extra")?;
        assert_eq!(unavailable.cause, UnavailableCause::MissingAtBoot);
        with_mounted_routes(harness, parts, async move |router, harness| {
            // With no scanned page, only the durable binding can distinguish retryable loss from a miss.
            assert!(
                !harness
                    .builder()
                    .current()
                    .by_rooted_id()
                    .contains_key(&RootedPageId { root, id })
            );
            let response = get(&router, &format!("/api/v1/pages/{id}")).await?;
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                error_code(&to_bytes(response.into_body(), usize::MAX).await?)?,
                "root_unavailable"
            );
            assert_eq!(
                get(&router, &format!("/p/{id}")).await?.status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
            let health = health_roots(&router).await?;
            assert_eq!(
                primitive_content(root_entry(&health, "extra")?, "reason")?,
                "missing_at_boot"
            );
            Ok(())
        })
    })
}

#[test]
fn the_first_publish_under_a_boot_unavailable_root_preserves_checkpoints_and_the_live_binding()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b")?;
    let target = RootedPageId {
        root: RootName::require("extra")?,
        id,
    };
    with_boot_missing_extra(|harness| {
        harness.id_map_only("extra", "notes/rollback.md", id)?;
        let mut checkpoints = harness.checkpoints().load();
        checkpoints.insert(target.clone(), Some(TreePath::require("rollback")?));
        harness.checkpoints().replace(&checkpoints)?;
        let _parts = harness.boot(Default::default())?;

        // The first publication has no section for the missing root and must carry its durable state.
        assert!(harness.checkpoints().load().contains_key(&target));
        let path = live_path_of(harness.id_map().as_ref(), id)?.ok_or("missing live binding")?;
        assert_eq!(path.root, target.root);
        Ok(())
    })
}

fn register_cross_root_alias(
    harness: &MultiRootRestHarness,
    old_path: &str,
    id: PageId,
) -> TestResult {
    Ok(harness.index().registry.register(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(old_path)?,
        },
        &RootedPageId {
            root: RootName::require("extra")?,
            id,
        },
    )?)
}

#[test]
fn a_dangling_alias_target_id_unbound_whose_stored_root_is_down_by_path_404_and_docs_serves_the_shell_never_a_503_redirect()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b70")?;
    with_boot_missing_extra(|harness| {
        let parts = harness.boot(Default::default())?;
        // The alias can outlive its target. Only a durable binding gives its stored root claim weight.
        register_cross_root_alias(harness, "old/dead", id)?;
        with_mounted_routes(harness, parts, async |router, _| {
            assert_eq!(
                get(&router, "/api/v1/pages/by-path/docs/old/dead")
                    .await?
                    .status(),
                StatusCode::NOT_FOUND
            );
            assert_eq!(
                get(&router, "/docs/old/dead").await?.status(),
                StatusCode::OK
            );
            Ok(())
        })
    })
}

#[test]
fn a_live_cross_root_alias_whose_target_root_is_down_keeps_the_promise_by_path_503_docs_redirects_then_the_permalink_503s()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b71")?;
    with_boot_missing_extra(|harness| {
        // The binding proves the alias's target belongs to the unavailable root, making the loss retryable.
        harness.id_map_only("extra", "notes/live.md", id)?;
        let parts = harness.boot(Default::default())?;
        register_cross_root_alias(harness, "old/live", id)?;
        with_mounted_routes(harness, parts, async move |router, _| {
            let response = get(&router, "/api/v1/pages/by-path/docs/old/live").await?;
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                error_code(&to_bytes(response.into_body(), usize::MAX).await?)?,
                "root_unavailable"
            );

            // The in-process client exposes the redirect so both steps can be observed separately.
            let redirect = get(&router, "/docs/old/live").await?;
            let permalink = format!("/p/extra/{id}");
            assert_eq!(redirect.status(), StatusCode::MOVED_PERMANENTLY);
            assert_eq!(redirect.headers()[header::LOCATION], permalink);
            assert_eq!(
                get(&router, &permalink).await?.status(),
                StatusCode::SERVICE_UNAVAILABLE
            );
            Ok(())
        })
    })
}

#[test]
fn a_live_cross_root_alias_whose_target_root_is_up_but_whose_page_is_unwitnessed_by_path_503_absence_unverified()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, _| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b72")?;
        // Binding after publication leaves a live target the scan never witnessed, so its absence is unverified.
        harness.id_map_only("extra", "notes/limbo.md", id)?;
        register_cross_root_alias(harness, "old/limbo", id)?;
        let response = get(&router, "/api/v1/pages/by-path/docs/old/limbo").await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            error_code(&to_bytes(response.into_body(), usize::MAX).await?)?,
            "absence_unverified"
        );
        Ok(())
    })
}

#[test]
fn a_detached_root_rows_in_the_db_name_gone_from_roots_serves_404_on_its_permalink_and_boots_cleanly()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, _| {
        let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c")?;
        harness.detached_root("archive", "old/thing.md", id)?;

        // Durable rows can name a root the configuration no longer serves or reports in health.
        assert_eq!(
            get(&router, &format!("/p/{id}")).await?.status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            primitive_column(&health_roots(&router).await?, "root")?,
            ["docs", "extra"]
        );
        Ok(())
    })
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
fn a_create_into_a_vanished_root_is_503_root_unavailable_not_content_unreadable_and_the_dir_is_not_recreated()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, extra| {
        // With no rebuild or watcher to mark the root, only the failing store call can detect the loss.
        fs::remove_dir_all(extra)?;
        let response = post_json(
            &router,
            "/api/v1/pages",
            r#"{"root":"extra","folder":"notes","title":"New"}"#.to_owned(),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            error_code(&to_bytes(response.into_body(), usize::MAX).await?)?,
            "root_unavailable"
        );
        assert!(!extra.exists());
        assert!(
            !harness
                .availability()
                .current()
                .is_available(&RootName::require("extra")?)
        );
        // The write-ahead mark preceded the failed call. No bytes exist for reconciliation to recover.
        assert!(harness.dirty_pages().all()?.is_empty());
        Ok(())
    })
}

#[test]
fn an_edit_into_a_vanished_root_is_503_root_unavailable_never_409_page_deleted_and_the_journal_is_untouched()
-> TestResult {
    with_two_root_runtime(Default::default(), async |router, harness, extra| {
        let path = RootedPath {
            root: RootName::require("extra")?,
            path: TreePath::require("notes/rollback.md")?,
        };
        let snapshot = harness.builder().current();
        let page = snapshot
            .by_path()
            .get(&path)
            .ok_or("missing rollback page")?;
        let prior = DirtyPage {
            page_id: page.id,
            path: RootedPath {
                root: path.root,
                path: page.path.clone(),
            },
            expected_hash: "prior-attempt-hash".to_owned(),
            stage: Stage::Writing,
        };
        harness.dirty_pages().mark(
            prior.page_id,
            &prior.path,
            &prior.expected_hash,
            prior.stage,
        )?;
        fs::remove_dir_all(extra)?;

        let edit = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/multi_root_runtime/rollback-edit.md"
        ));
        let response = router
            .oneshot(
                Request::put(format!("/api/v1/pages/{}", page.id))
                    .header(header::CONTENT_TYPE, "text/markdown")
                    .header(header::IF_MATCH, format!("\"{}\"", page.content_hash))
                    .body(Body::from(edit))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            error_code(&to_bytes(response.into_body(), usize::MAX).await?)?,
            "root_unavailable"
        );
        // The failed CAS must restore the only recovery record from the earlier save.
        assert_eq!(harness.dirty_pages().all()?, [prior]);
        Ok(())
    })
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

#[test]
fn git_enabled_answers_for_the_pages_root_an_extra_root_with_history_on_is_not_hidden_by_a_main_with_it_off()
-> TestResult {
    let options = MultiRootRestOptions {
        histories: Some(Box::new(|root| {
            if *root == RootName::PRIMARY {
                Arc::new(NoOpHistoryProvider)
            } else {
                Arc::new(StubHistory::Enabled)
            }
        })),
        ..Default::default()
    };
    with_two_root_runtime(options, async |router, harness, _| {
        let extra_id = page_id_in(harness, "extra", "notes/rollback.md")?;
        let main_id = page_id_in(harness, "docs", "guides/deploy.md")?;

        // A single server-wide flag would misreport one history provider either way.
        let extra = response_json(&router, &format!("/api/v1/pages/{extra_id}/history")).await?;
        assert_eq!(primitive_content(&extra, "git_enabled")?, "true");
        let main = response_json(&router, &format!("/api/v1/pages/{main_id}/history")).await?;
        assert_eq!(primitive_content(&main, "git_enabled")?, "false");
        Ok(())
    })
}

const ROLLBACK_PATH: &str = "notes/rollback.md";
const ROLLBACK_PROPOSAL_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/multi_root_runtime/rollback-proposal.md"
));

fn with_rollback_proposal_runtime(
    page_id: PageId,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness, &Path, &Path, &str) -> TestResult,
) -> TestResult {
    two_roots(false, |main, extra| {
        let body = ROLLBACK_PROPOSAL_PAGE.replace("{{id}}", &page_id.to_string());
        write_page(extra, ROLLBACK_PATH, &body)?;
        let roots = vec![
            local_root("docs", main, true)?,
            local_root("extra", extra, true)?,
        ];
        with_runtime(roots, Default::default(), async move |router, harness| {
            block(router, harness, main, extra, &body).await
        })
    })
}

async fn post_rollback_proposal(
    router: &Router,
    harness: &MultiRootRestHarness,
    target: &RootedPageId,
    body: &str,
) -> TestResult<Response> {
    let snapshot = harness.builder().current();
    let page = snapshot.page_at(target).ok_or("missing proposal base")?;
    let revised = serde_json::to_string(&body.replace("body.", "revised."))?;
    let request = format!(
        r#"{{"operation":"edit","page_id":"{}","base_hash":"{}","proposed_content":{},"rationale":"tighten it"}}"#,
        target.id, page.content_hash, revised
    );
    post_json(router, "/api/v1/changes", request).await
}

#[test]
fn an_approve_of_an_edit_stays_inside_the_proposals_own_root_even_when_another_root_holds_the_same_id()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b60")?;
    with_rollback_proposal_runtime(id, async |router, harness, main, extra, body| {
        let target = RootedPageId {
            root: RootName::require("extra")?,
            id,
        };
        assert!(harness.builder().current().page_at(&target).is_some());
        let proposal = post_rollback_proposal(&router, harness, &target, body).await?;
        assert_eq!(proposal.status(), StatusCode::CREATED);
        let proposal_id = primitive_content(&read_json(proposal).await?, "id")?;

        // The second checkout outranks extra and has identical bytes, so the CAS hash cannot detect a wrong root.
        write_page(main, ROLLBACK_PATH, body)?;
        harness.builder().rebuild()?;
        let snapshot = harness.builder().current();
        assert!(
            snapshot
                .page_at(&RootedPageId {
                    root: RootName::PRIMARY,
                    id,
                })
                .is_some()
        );
        assert!(snapshot.page_at(&target).is_some());

        let approve = format!("/api/v1/changes/{proposal_id}/approve");
        assert_eq!(
            post_empty(&router, &approve).await?.status(),
            StatusCode::OK
        );
        assert!(fs::read_to_string(main.join(ROLLBACK_PATH))?.contains("body."));
        assert!(fs::read_to_string(extra.join(ROLLBACK_PATH))?.contains("revised."));
        Ok(())
    })
}

#[test]
fn an_approve_whose_stored_root_is_not_serving_is_a_503_never_silently_retargeted_at_whoever_holds_the_id_now()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b61")?;
    with_rollback_proposal_runtime(id, async |router, harness, main, extra, body| {
        let target = RootedPageId {
            root: RootName::require("extra")?,
            id,
        };
        let proposal = post_rollback_proposal(&router, harness, &target, body).await?;
        let proposal_id = primitive_content(&read_json(proposal).await?, "id")?;

        // Main gains its own copy before the proposal's stored root vanishes. The review remains bound to extra.
        write_page(main, ROLLBACK_PATH, body)?;
        harness.builder().rebuild()?;
        fs::remove_dir_all(extra)?;
        harness.builder().rebuild()?;
        assert!(!harness.availability().current().is_available(&target.root));

        let approve = format!("/api/v1/changes/{proposal_id}/approve");
        assert_eq!(
            post_empty(&router, &approve).await?.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(fs::read_to_string(main.join(ROLLBACK_PATH))?.contains("body."));
        Ok(())
    })
}

#[test]
fn an_already_decided_proposal_on_a_downed_root_answers_409_not_503_reporting_a_decided_row_reads_nothing_off_its_disk()
-> TestResult {
    let id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b62")?;
    with_rollback_proposal_runtime(id, async |router, harness, _, extra, body| {
        let target = RootedPageId {
            root: RootName::require("extra")?,
            id,
        };
        let proposal = post_rollback_proposal(&router, harness, &target, body).await?;
        let proposal_id = primitive_content(&read_json(proposal).await?, "id")?;
        let path = format!("/api/v1/changes/{proposal_id}");
        let rejected = post_json(&router, &format!("{path}/reject"), "{}".to_owned()).await?;
        assert_eq!(rejected.status(), StatusCode::OK);

        fs::remove_dir_all(extra)?;
        harness.builder().rebuild()?;
        assert!(!harness.availability().current().is_available(&target.root));

        // A rejected proposal stays terminal even after the disk returns. Its row already answers both requests.
        assert_eq!(
            post_empty(&router, &format!("{path}/approve"))
                .await?
                .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            post_empty(&router, &format!("{path}/rebase"))
                .await?
                .status(),
            StatusCode::CONFLICT
        );
        Ok(())
    })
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
