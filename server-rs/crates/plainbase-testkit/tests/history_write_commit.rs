//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/HistoryWriteCommitTest.kt`.
//!
//! The response reports the commit created by the save. The Git oracle reads HEAD
//! independently because the repository owns the exact SHA.

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
#[path = "../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;
#[path = "../../plainbase-git/tests/support/provider.rs"]
pub mod provider;

use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_domain::service::CitationFactory;
use plainbase_git::GitExecutor;
use regex::Regex;
use serde_json::Value;
use tower::ServiceExt;

use git_oracle::GitOracle;
use provider::provider_over;
pub mod support;
use support::rest::BoxError;
use support::rest_module::rest_module_client;
use support::rest_write::{WriteRestHarness, WriteRestOptions, write_rest_test};

const DEPLOY_GUIDE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const DEPLOY_GUIDE_PATH: &str = "guides/deploy-guide.md";
const EDITED_SUFFIX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/history-write-commit/edit.md"
));
const CREATE_BODY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/history-write-commit/create.json"
));

fn seed(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(DEPLOY_GUIDE_PATH)?,
        },
        PageId::require(DEPLOY_GUIDE_ID)?,
        false,
        &Supersession::none(),
    )?;
    Ok(())
}

fn git_write_test(
    test: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let home = tempfile::Builder::new()
        .prefix("plainbase-write-commit-home")
        .tempdir()?;
    write_rest_test(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../fixtures/demo-docs"
        )),
        seed,
        WriteRestOptions {
            // Writes and citation reads share this provider over the private content tree.
            history_factory: Some(Box::new(|root| {
                let exec = GitExecutor::new(root, home.path());
                Ok(Arc::new(provider_over(exec, root, home.path())))
            })),
            ..WriteRestOptions::default()
        },
        rest_module_client,
        test,
    )
}

async fn assert_commit_matches_head(response: Response, root: &Path) -> Result<(), BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    let body: Value = serde_json::from_slice(&bytes)?;
    let commit = body["commit"].as_str().ok_or("expected a commit SHA")?;
    let sha = Regex::new(r"\A[0-9a-f]{40}(?:[0-9a-f]{24})?\z")?;
    assert!(sha.is_match(commit), "{commit:?}");
    assert_eq!(commit, GitOracle::open(root).commit("HEAD").id);
    Ok(())
}

#[test]
fn a_put_edit_in_git_mode_reports_the_saves_real_commit_sha_equal_to_the_new_head()
-> Result<(), BoxError> {
    git_write_test(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        // Seed HEAD through the same history provider so the edit must advance it.
        harness.history.commit(
            &TreePath::require(DEPLOY_GUIDE_PATH)?,
            &original,
            None,
            None,
        )?;
        let mut edited = original.clone();
        assert_eq!(EDITED_SUFFIX.lines().count(), 2);
        edited.extend_from_slice(EDITED_SUFFIX.as_bytes());
        let request = Request::put(format!("/api/v1/pages/{DEPLOY_GUIDE_ID}"))
            .header(
                header::IF_MATCH,
                format!("\"{}\"", CitationFactory.content_hash(&original)),
            )
            .header(header::CONTENT_TYPE, "text/markdown")
            .body(Body::from(edited))?;
        let response = client.oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_commit_matches_head(response, harness.root()).await
    })
}

#[test]
fn a_post_create_in_git_mode_reports_the_creates_real_commit_sha_equal_to_the_new_head()
-> Result<(), BoxError> {
    git_write_test(async |client, harness| {
        assert_eq!(CREATE_BODY.lines().count(), 1);
        let body = CREATE_BODY
            .strip_suffix('\n')
            .ok_or("expected a JSON fixture line")?;
        let request = Request::post("/api/v1/pages")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))?;
        let response = client.oneshot(request).await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        assert_commit_matches_head(response, harness.root()).await
    })
}
