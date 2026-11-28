//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/HistoryCitationTest.kt`.
//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/HistoryRoutesTest.kt`.
//!
//! Git mode uses a real repository over the content tree indexed by the REST harness.
//! Git off uses the harness's no-op history so clients can distinguish a disabled
//! history from an enabled repository with no commits.

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
#[path = "../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;
#[path = "../../plainbase-git/tests/support/provider.rs"]
pub mod provider;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode};
use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_git::{GitCliHistoryProvider, GitError, GitExecutor};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::value::RawValue;
use tower::ServiceExt;

use git_oracle::GitOracle;
use provider::provider_over;
use read_assertions::{RawObject, raw_primitive_content};
use support::rest::{BoxError, TestRouteOptions, rest_test};
use support::rest_module::rest_module_client;

const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const PAGE_PATH: &str = "notes/page.md";
const CITATION_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/history-routes/citation.md"
));
pub const HISTORY_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/history-routes/page.md"
));
const SEARCH: &str = "/api/v1/search?q=quagga";

fn history_versions() -> [&'static str; 5] {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/history-routes/versions.txt"
    ))
    .split_inclusive('\n')
    .collect::<Vec<_>>()
    .try_into()
    .expect("five commit bodies, including their final newlines")
}

fn seed_page(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(PAGE_PATH)?,
        },
        PageId::require(PAGE_ID)?,
        false,
        &Supersession::none(),
    )?;
    Ok(())
}

fn with_tree<T>(
    content: &str,
    block: impl FnOnce(&Path) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_temp_tree(|root| Ok(write_page(root, PAGE_PATH, content)?), block)
}

fn with_citation_history(
    block: impl FnOnce(&Path, GitCliHistoryProvider) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_tree(CITATION_PAGE, |root| {
        let home = tempfile::Builder::new()
            .prefix("plainbase-history-citation-home")
            .tempdir()?;
        let history = provider_over(GitExecutor::new(root, home.path()), root, home.path());
        let bytes = fs::read(root.join(PAGE_PATH))?;
        history.commit(&TreePath::require(PAGE_PATH)?, &bytes, None, None)?;
        block(root, history)
    })
}

async fn get(client: &Router, uri: &str) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(Request::get(uri).body(Body::empty())?)
        .await?)
}

async fn json_body(response: Response) -> Result<RawObject, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

async fn get_history(client: &Router) -> Result<Response, BoxError> {
    get(client, &format!("/api/v1/pages/{PAGE_ID}/history")).await
}

async fn get_diff(client: &Router, from: &str, to: &str) -> Result<Response, BoxError> {
    get(
        client,
        &format!("/api/v1/pages/{PAGE_ID}/diff?from={from}&to={to}"),
    )
    .await
}

fn normalize_commit(object: &mut RawObject, key: &str) {
    let value = object.get_mut(key).expect("commit field is present");
    let sha = raw_primitive_content(value);
    assert!(
        matches!(sha.len(), 40 | 64)
            && sha
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
        "expected a full lowercase Git object id, got {sha:?}"
    );
    // Git owns the object encoding, so the expected JSON value uses a placeholder.
    *value = RawValue::from_string(r#""{{commit}}""#.to_owned()).expect("JSON string");
}

#[test]
fn get_pages_id_carries_a_normalized_non_null_commit_in_git_mode() -> Result<(), BoxError> {
    with_citation_history(|root, history| {
        rest_test(
            root,
            seed_page,
            TestRouteOptions {
                history: Arc::new(history),
                ..TestRouteOptions::default()
            },
            rest_module_client,
            async |client, _| {
                let mut body =
                    json_body(get(&client, &format!("/api/v1/pages/{PAGE_ID}")).await?).await?;
                normalize_commit(&mut body, "commit");
                assert_eq!(body["commit"].get(), r#""{{commit}}""#);
                let mut citation: RawObject = serde_json::from_str(body["citation"].get())?;
                normalize_commit(&mut citation, "commit");
                assert_eq!(citation["commit"].get(), r#""{{commit}}""#);
                Ok(())
            },
        )
    })
}

#[test]
fn a_search_hit_carries_a_normalized_non_null_commit_in_git_mode() -> Result<(), BoxError> {
    with_citation_history(|root, history| {
        rest_test(
            root,
            seed_page,
            TestRouteOptions {
                history: Arc::new(history),
                ..TestRouteOptions::default()
            },
            rest_module_client,
            async |client, _| {
                let body = json_body(get(&client, SEARCH).await?).await?;
                let hits: Vec<RawObject> = serde_json::from_str(body["hits"].get())?;
                assert!(!hits.is_empty());
                for hit in hits {
                    let mut citation: RawObject = serde_json::from_str(hit["citation"].get())?;
                    normalize_commit(&mut citation, "commit");
                    assert_eq!(citation["commit"].get(), r#""{{commit}}""#);
                }
                Ok(())
            },
        )
    })
}

#[test]
fn the_read_path_makes_no_git_call_a_spy_provider_records_zero_log_diff_last_commits_during_get_search()
-> Result<(), BoxError> {
    with_citation_history(|root, history| {
        let spy = Arc::new(CountingHistoryDecorator::new(history));
        rest_test(
            root,
            seed_page,
            TestRouteOptions {
                history: spy.clone(),
                ..TestRouteOptions::default()
            },
            rest_module_client,
            async |client, _| {
                spy.reset();
                let page = format!("/api/v1/pages/{PAGE_ID}");
                let html = format!("{page}/html");
                for _ in 0..3 {
                    assert_eq!(get(&client, &page).await?.status(), StatusCode::OK);
                    assert_eq!(get(&client, &html).await?.status(), StatusCode::OK);
                    assert_eq!(get(&client, SEARCH).await?.status(), StatusCode::OK);
                }
                assert_eq!(spy.last_commits_calls.load(Ordering::Relaxed), 0);
                assert_eq!(spy.log_calls.load(Ordering::Relaxed), 0);
                assert_eq!(spy.diff_calls.load(Ordering::Relaxed), 0);
                Ok(())
            },
        )
    })
}

/// Counts the three history reads while leaving the real adapter in charge of the repository.
#[derive(Debug)]
struct CountingHistoryDecorator {
    delegate: GitCliHistoryProvider,
    // A blocking request worker can call the provider while the test owns the counters.
    last_commits_calls: AtomicUsize,
    log_calls: AtomicUsize,
    diff_calls: AtomicUsize,
    log_limit: Mutex<Option<i32>>,
    fail_diff: bool,
}

impl CountingHistoryDecorator {
    fn new(delegate: GitCliHistoryProvider) -> Self {
        Self {
            delegate,
            last_commits_calls: AtomicUsize::new(0),
            log_calls: AtomicUsize::new(0),
            diff_calls: AtomicUsize::new(0),
            // A missing limit means an unbounded read. The sentinel means no call arrived.
            log_limit: Mutex::new(Some(-1)),
            fail_diff: false,
        }
    }

    fn reset(&self) {
        self.last_commits_calls.store(0, Ordering::Relaxed);
        self.log_calls.store(0, Ordering::Relaxed);
        self.diff_calls.store(0, Ordering::Relaxed);
    }
}

impl HistoryProvider for CountingHistoryDecorator {
    fn enabled(&self) -> bool {
        self.delegate.enabled()
    }

    fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        HistoryProvider::commit(&self.delegate, path, bytes, author, committer)
    }

    fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        HistoryProvider::commit_changes(&self.delegate, changes, message, author, committer)
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        self.last_commits_calls.fetch_add(1, Ordering::Relaxed);
        self.delegate.last_commits(paths)
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        self.log_calls.fetch_add(1, Ordering::Relaxed);
        *self.log_limit.lock().unwrap_or_else(|err| err.into_inner()) = limit;
        self.delegate.log(path, limit)
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        self.diff_calls.fetch_add(1, Ordering::Relaxed);
        if self.fail_diff {
            return Err(GitError::Command {
                step: format!("diff {from}..{to}"),
                exit_code: 128,
                stderr: "fatal: unable to read tree object".to_owned(),
            }
            .into());
        }
        self.delegate.diff(from, to, path)
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        self.delegate.prepare()
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        self.delegate.gate_check()
    }

    fn current_head(&self) -> Option<String> {
        self.delegate.current_head()
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        self.delegate.is_ancestor(ancestor, descendant)
    }

    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
        self.delegate.deleted_in(from, to)
    }

    fn head_blobs(&self, dirs: &[TreePath]) -> Option<IndexMap<TreePath, String>> {
        self.delegate.head_blobs(dirs)
    }

    fn blob_id(&self, bytes: &[u8]) -> Option<String> {
        self.delegate.blob_id(bytes)
    }
}

fn with_git_history(
    versions: &[&str],
    block: impl FnOnce(&Path, GitCliHistoryProvider) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_tree(HISTORY_PAGE, |root| {
        let home = tempfile::Builder::new()
            .prefix("plainbase-history-home")
            .tempdir()?;
        let exec = GitExecutor::new(root, home.path());
        if versions.is_empty() {
            assert!(exec.run(&["init"], &[], None, None).ok());
        }
        let history = provider_over(exec, root, home.path());
        let path = TreePath::require(PAGE_PATH)?;
        for version in versions {
            history.commit(&path, version.as_bytes(), None, None)?;
        }
        block(root, history)
    })
}

fn history_rest_test(
    root: &Path,
    history: Arc<dyn HistoryProvider>,
    block: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    rest_test(
        root,
        seed_page,
        TestRouteOptions {
            history,
            ..TestRouteOptions::default()
        },
        rest_module_client,
        async |client, _| block(client).await,
    )
}

fn without_git(block: impl AsyncFnOnce(Router) -> Result<(), BoxError>) -> Result<(), BoxError> {
    with_tree(HISTORY_PAGE, |root| {
        rest_test(
            root,
            seed_page,
            TestRouteOptions::default(),
            rest_module_client,
            async |client, _| block(client).await,
        )
    })
}

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

#[test]
fn get_history_returns_commits_newest_first_with_git_enabled_true_in_git_mode()
-> Result<(), BoxError> {
    let [v1, v2, ..] = history_versions();
    with_git_history(&[v1, v2], |root, history| {
        let newest = GitOracle::open(root).commit("HEAD").id;
        history_rest_test(root, Arc::new(history), async |client| {
            let body = json_body(get_history(&client).await?).await?;
            assert_eq!(raw_primitive_content(&body["git_enabled"]), "true");
            let commits: Vec<Box<RawValue>> = serde_json::from_str(body["commits"].get())?;
            assert_eq!(commits.len(), 2);
            let first: RawObject = serde_json::from_str(commits[0].get())?;
            assert_eq!(raw_primitive_content(&first["sha"]), newest);
            Ok(())
        })
    })
}

#[test]
fn get_history_bounds_the_read_with_a_default_max_count_never_an_unbounded_list()
-> Result<(), BoxError> {
    let [v1, v2, ..] = history_versions();
    with_git_history(&[v1, v2], |root, history| {
        // Record the cap passed to real Git so the test needs only two commits.
        let recording = Arc::new(CountingHistoryDecorator::new(history));
        history_rest_test(root, recording.clone(), async |client| {
            let body = json_body(get_history(&client).await?).await?;
            let commits: Vec<Box<RawValue>> = serde_json::from_str(body["commits"].get())?;
            assert_eq!(commits.len(), 2);
            Ok(())
        })?;
        let limit = *recording
            .log_limit
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        assert!(
            limit.is_some_and(|value| value > 0),
            "history limit: {limit:?}"
        );
        Ok(())
    })
}

#[test]
fn get_history_is_empty_200_with_git_enabled_false_when_git_is_off() -> Result<(), BoxError> {
    without_git(async |client| {
        let response = get_history(&client).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await?;
        assert_eq!(raw_primitive_content(&body["git_enabled"]), "false");
        let commits: Vec<Box<RawValue>> = serde_json::from_str(body["commits"].get())?;
        assert!(commits.is_empty());
        Ok(())
    })
}

#[test]
fn get_history_with_git_on_but_no_commits_is_empty_200_with_git_enabled_true_the_disambiguation()
-> Result<(), BoxError> {
    with_git_history(&[], |root, history| {
        history_rest_test(root, Arc::new(history), async |client| {
            let body = json_body(get_history(&client).await?).await?;
            assert_eq!(raw_primitive_content(&body["git_enabled"]), "true");
            let commits: Vec<Box<RawValue>> = serde_json::from_str(body["commits"].get())?;
            assert!(commits.is_empty());
            Ok(())
        })
    })
}

#[test]
fn get_history_404s_for_an_unknown_page_id_page_existence_distinct_from_the_git_flag()
-> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            let uri = "/api/v1/pages/00000000-0000-0000-0000-000000000000/history";
            assert_eq!(get(&client, uri).await?.status(), StatusCode::NOT_FOUND);
            Ok(())
        },
    )
}

#[test]
fn get_history_400s_for_a_non_canonical_page_id() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            let uri = "/api/v1/pages/not-a-uuid/history";
            assert_eq!(get(&client, uri).await?.status(), StatusCode::BAD_REQUEST);
            Ok(())
        },
    )
}

#[test]
fn get_diff_returns_a_unified_diff_with_git_enabled_true_between_two_shas() -> Result<(), BoxError>
{
    let [_, _, first, second, _] = history_versions();
    with_git_history(&[first, second], |root, history| {
        let oracle = GitOracle::open(root);
        let from = oracle.commit("HEAD~1").id;
        let to = oracle.commit("HEAD").id;
        history_rest_test(root, Arc::new(history), async |client| {
            let response = get_diff(&client, &from, &to).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = json_body(response).await?;
            assert_eq!(raw_primitive_content(&body["git_enabled"]), "true");
            let diff = raw_primitive_content(&body["unified_diff"]);
            assert!(diff.contains("-first line"), "{diff}");
            assert!(diff.contains("+second line"), "{diff}");
            Ok(())
        })
    })
}

#[test]
fn get_diff_is_empty_200_with_git_enabled_false_when_git_is_off() -> Result<(), BoxError> {
    without_git(async |client| {
        let from = "a".repeat(40);
        let to = "b".repeat(40);
        let response = get_diff(&client, &from, &to).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await?;
        assert_eq!(raw_primitive_content(&body["git_enabled"]), "false");
        assert_eq!(raw_primitive_content(&body["unified_diff"]), "");
        Ok(())
    })
}

#[test]
fn get_diff_404s_for_an_unknown_sha_not_found_never_a_500() -> Result<(), BoxError> {
    let [.., content] = history_versions();
    with_git_history(&[content], |root, history| {
        let real = GitOracle::open(root).commit("HEAD").id;
        history_rest_test(root, Arc::new(history), async |client| {
            let response =
                get_diff(&client, "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef", &real).await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            Ok(())
        })
    })
}

#[test]
fn get_diff_400s_for_a_malformed_non_hex_sha() -> Result<(), BoxError> {
    without_git(async |client| {
        let response = get_diff(&client, "zzz", "HEAD").await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        Ok(())
    })
}

// An operational diff failure, such as a timeout or corrupt repository, should surface
// as 500. Delegate rebuild reads and fail only diff to exercise the
// distinction from an unknown revision, which answers 404.
#[test]
fn get_diff_surfaces_an_operational_failure_as_500_not_404() -> Result<(), BoxError> {
    let [.., content] = history_versions();
    with_git_history(&[content], |root, history| {
        let sha = GitOracle::open(root).commit("HEAD").id;
        let mut operational_diff = CountingHistoryDecorator::new(history);
        operational_diff.fail_diff = true;
        history_rest_test(root, Arc::new(operational_diff), async |client| {
            let response = get_diff(&client, &sha, &sha).await?;
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            Ok(())
        })
    })
}
