//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AssetUploadNoHistoryTest.kt`.
//!
//! Assets are unversioned. Their exclusive write bypasses the write-history hook used for pages.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use axum::body::Body;
use http::{Request, StatusCode};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_domain::service::WriteHistoryHook;
use tower::ServiceExt;

pub mod support;
use support::rest::BoxError;
use support::rest_module::rest_module_client;
use support::rest_write::{WriteRestOptions, write_rest_test};

pub const DEPLOY_GUIDE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
pub const PNG: &[u8; 13] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/asset-upload-no-history/diagram.png"
));

pub fn seed(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require("guides/deploy-guide.md")?,
        },
        PageId::require(DEPLOY_GUIDE_ID)?,
        false,
        &Supersession::none(),
    )?;
    Ok(())
}

#[derive(Debug, Default)]
struct CountingHistoryHook(AtomicI32);

impl WriteHistoryHook for CountingHistoryHook {
    fn commit(
        &self,
        _root: &RootName,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }
}

#[test]
fn an_asset_upload_fires_no_history_commit_assets_are_unversioned_in_phase_3()
-> Result<(), BoxError> {
    let commits = Arc::new(CountingHistoryHook::default());
    write_rest_test(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../fixtures/demo-docs"
        )),
        seed,
        WriteRestOptions {
            history_hook: Some(commits.clone()),
            ..WriteRestOptions::default()
        },
        rest_module_client,
        async |client, _| {
            let post = Request::post(format!(
                "/api/v1/pages/{DEPLOY_GUIDE_ID}/assets?filename=diagram.png"
            ))
            .body(Body::from(PNG.as_slice()))?;
            let uploaded = client.oneshot(post).await?;
            assert_eq!(uploaded.status(), StatusCode::CREATED);
            assert_eq!(commits.0.load(Ordering::SeqCst), 0);
            Ok(())
        },
    )
}
