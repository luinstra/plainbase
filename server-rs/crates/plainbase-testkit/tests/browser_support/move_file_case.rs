//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/MoveFileIntegrationTest.kt`.
//!
//! A path-keyed identity can change on a move until adoption writes it into frontmatter.

use std::ffi::OsString;
use std::fs;

use axum::body::Body;
use axum::extract::Request;
use http::{StatusCode, header};
use plainbase_cli::cli::AdoptCommand;
use plainbase_config::PlainbaseConfig;
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::{Map, Value};
use tower::ServiceExt;

use crate::read_assertions::{body_as_text, primitive_content};
use crate::support::command::CommandOutputFixture;
use crate::support::rest::{BoxError, TestRouteOptions, rest_test};
use crate::support::rest_module::rest_module_client;

const PAGES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/move-file-integration/pages.json"
));

pub fn master_criterion_a_materialized_id_survives_a_file_move_across_a_rescan()
-> Result<(), BoxError> {
    with_temp_tree(
        |root| {
            let pages: Vec<(String, String)> = serde_json::from_str(PAGES)?;
            assert_eq!(pages.len(), 2);
            for (path, content) in pages {
                write_page(root, &path, &content)?;
            }
            Ok(())
        },
        |root| {
            let data = tempfile::Builder::new().prefix("pb-move-data").tempdir()?;
            let config = PlainbaseConfig::new(
                root.to_path_buf(),
                data.path().to_path_buf(),
                "127.0.0.1".into(),
                0,
            );
            let output = CommandOutputFixture::default();
            assert_eq!(
                AdoptCommand::run(&[OsString::from("--write-ids")], &config, &output.output)?,
                0
            );

            // A fresh identity map must recover the adopted identity from the file itself.
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                rest_module_client,
                async |router, _| {
                    let get = |path: &str| {
                        let request = Request::get(path).body(Body::empty());
                        let router = router.clone();
                        async move { Ok::<_, BoxError>(router.oneshot(request?).await?) }
                    };
                    let before: Map<String, Value> = serde_json::from_str(
                        &body_as_text(get("/api/v1/pages/by-path/docs/guides/portable").await?)
                            .await?,
                    )?;
                    let id = primitive_content(&before["id"]);
                    let markdown_before = primitive_content(&before["markdown"]);
                    let permalink = format!("/p/{id}");
                    assert_eq!(
                        get(&permalink).await?.headers()[header::LOCATION],
                        "/docs/guides/portable"
                    );

                    // The new, private directory guarantees the move has no destination to replace.
                    fs::create_dir(root.join("manuals"))?;
                    fs::rename(
                        root.join("guides/portable.md"),
                        root.join("manuals/portable.md"),
                    )?;
                    let rescan = router
                        .clone()
                        .oneshot(Request::post("/api/v1/admin/rescan").body(Body::empty())?)
                        .await?;
                    assert_eq!(rescan.status(), StatusCode::OK);

                    let redirect = get(&permalink).await?;
                    assert_eq!(redirect.status(), StatusCode::FOUND);
                    assert_eq!(
                        redirect.headers()[header::LOCATION],
                        "/docs/manuals/portable"
                    );
                    let landing = get("/docs/manuals/portable").await?;
                    assert_eq!(landing.status(), StatusCode::OK);
                    assert!(body_as_text(landing).await?.contains(r#"<div id="root">"#));
                    let after: Map<String, Value> = serde_json::from_str(
                        &body_as_text(get("/api/v1/pages/by-path/docs/manuals/portable").await?)
                            .await?,
                    )?;
                    assert_eq!(primitive_content(&after["id"]), id);
                    assert_eq!(primitive_content(&after["markdown"]), markdown_before);

                    let old = get("/docs/guides/portable").await?;
                    assert_eq!(old.status(), StatusCode::MOVED_PERMANENTLY);
                    assert_eq!(old.headers()[header::LOCATION], "/docs/manuals/portable");
                    Ok(())
                },
            )
        },
    )
}
