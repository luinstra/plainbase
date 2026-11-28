//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/RootedPermalinkMatrixTest.kt`.
//!
//! A sole tombstone under a detached root is missing from the public permalink view.
//! A tombstone under a registered root stays retired even when that root goes down.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use axum::{Router, response::Response};
use http::StatusCode;
use plainbase_domain::page::PageId;
use plainbase_domain::root::{HistoryMode, Root};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::Value;

#[path = "rest_routing/client.rs"]
pub mod browser_client;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use browser_client::{body_as_text, get, get_following_redirects_with_accept, get_with_accept};
use read_assertions::primitive_content;
use support::rest::BoxError;
use support::rest_module::rest_module_client;
use support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, test_root,
};

const PRESENT_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const RETIRED_MAIN_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b";
const RETIRED_DETACHED_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c";
const ABSENT_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5d";
const MARKDOWN: Option<&str> = Some("text/markdown");

fn one_root(block: impl FnOnce(&Path) -> Result<(), BoxError>) -> Result<(), BoxError> {
    with_temp_tree(
        |parent| {
            fs::create_dir(parent.join("main-root"))?;
            write_page(
                &parent.join("main-root"),
                "guides/a.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/rooted-permalink-matrix/a.md"
                )),
            )?;
            Ok(())
        },
        |parent| block(&parent.join("main-root")),
    )
}

fn permalink_test(
    roots: Vec<Root>,
    before_boot: impl FnOnce(&MultiRootRestHarness) -> Result<(), BoxError>,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let mut harness = MultiRootRestHarness::new(roots)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        before_boot(&harness)?;
        let client = rest_module_client(harness.boot(MultiRootRestOptions::default())?)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(block(client, &harness))
    }));
    finish_rest_fixture(outcome, [harness.close()])
}

async fn code(response: Response) -> Result<String, BoxError> {
    let json: Value = serde_json::from_str(&body_as_text(response).await?)?;
    let value = json
        .get("error")
        .and_then(|error| error.get("code"))
        .ok_or("expected an error code in the response envelope")?;
    Ok(primitive_content(value).into_owned())
}

#[test]
fn the_permalink_read_matrix_present_retired_detached_absent_malformed_on_rooted_and_bare_p()
-> Result<(), BoxError> {
    one_root(|main_dir| {
        permalink_test(
            vec![test_root("docs", main_dir, true, HistoryMode::Off)?],
            |_| Ok(()),
            async |client, harness| {
                // Displace a registered ID after boot and also create a detached tombstone.
                harness.id_map_only("docs", "gone.md", PageId::require(RETIRED_MAIN_ID)?)?;
                harness.id_map_only(
                    "docs",
                    "gone.md",
                    PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b60")?,
                )?;
                harness.detached_tombstone(
                    "extra",
                    "notes/x.md",
                    PageId::require(RETIRED_DETACHED_ID)?,
                )?;

                let bare = format!("/p/{PRESENT_ID}");
                let rooted = format!("/p/docs/{PRESENT_ID}");
                assert_eq!(get(&client, &rooted).await?.status(), StatusCode::FOUND);
                assert_eq!(get(&client, &bare).await?.status(), StatusCode::FOUND);

                for path in [&bare, &rooted] {
                    assert_eq!(
                        get_with_accept(&client, path, MARKDOWN).await?.status(),
                        StatusCode::FOUND,
                        "{path}"
                    );
                }
                for path in [&bare, &format!("{rooted}?mode=read")] {
                    let followed =
                        get_following_redirects_with_accept(&client, path, MARKDOWN).await?;
                    assert_eq!(followed.status(), StatusCode::OK, "{path}");
                    assert!(body_as_text(followed).await?.contains("# A"), "{path}");
                }

                assert_eq!(
                    get(&client, &format!("/p/ghost/{PRESENT_ID}"))
                        .await?
                        .status(),
                    StatusCode::NOT_FOUND
                );
                // A malformed root slug is rejected before the facade checks read permission.
                let bad_root = get(&client, &format!("/p/BadRoot/{PRESENT_ID}")).await?;
                assert_eq!(bad_root.status(), StatusCode::BAD_REQUEST);
                assert_eq!(code(bad_root).await?, "invalid_root");
                assert_eq!(
                    get(&client, &format!("/p/docs/{ABSENT_ID}"))
                        .await?
                        .status(),
                    StatusCode::NOT_FOUND
                );

                let retired_rooted = format!("/p/docs/{RETIRED_MAIN_ID}");
                let retired_bare = format!("/p/{RETIRED_MAIN_ID}");
                assert_eq!(
                    get(&client, &retired_rooted).await?.status(),
                    StatusCode::GONE
                );
                assert_eq!(
                    get(&client, &retired_bare).await?.status(),
                    StatusCode::GONE
                );
                for path in [&retired_rooted, &retired_bare] {
                    assert_eq!(
                        get_with_accept(&client, path, MARKDOWN).await?.status(),
                        StatusCode::GONE,
                        "{path}"
                    );
                }
                assert_eq!(
                    get(&client, &format!("/p/{RETIRED_DETACHED_ID}"))
                        .await?
                        .status(),
                    StatusCode::NOT_FOUND
                );

                let hyphenless =
                    get(&client, &format!("/p/docs/{}", PRESENT_ID.replace('-', ""))).await?;
                assert_eq!(hyphenless.status(), StatusCode::BAD_REQUEST);
                assert_eq!(code(hyphenless).await?, "invalid_page_id");
                // The rooted spelling requires the canonical shape but permits uppercase ASCII hex.
                assert_eq!(
                    get(
                        &client,
                        &format!("/p/docs/{}", PRESENT_ID.to_ascii_uppercase())
                    )
                    .await?
                    .status(),
                    StatusCode::FOUND
                );
                for path in [
                    format!("/p/docs//{PRESENT_ID}"),
                    format!("/p//{PRESENT_ID}"),
                ] {
                    let malformed = get(&client, &path).await?;
                    assert_eq!(malformed.status(), StatusCode::BAD_REQUEST, "{path}");
                    assert_eq!(code(malformed).await?, "invalid_page_id", "{path}");
                }
                Ok(())
            },
        )
    })
}

#[test]
fn the_down_root_rooted_column_live_bound_503_root_unavailable_tombstone_only_410_absent_404_limbo_under_up_main_503()
-> Result<(), BoxError> {
    const LIVE_DOWN_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b61";
    const RETIRED_DOWN_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b62";
    const LIMBO_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b63";

    one_root(|main_dir| {
        let missing = main_dir.with_file_name("extra-root-gone");
        permalink_test(
            vec![
                test_root("docs", main_dir, true, HistoryMode::Off)?,
                test_root("extra", &missing, true, HistoryMode::Off)?,
            ],
            |harness| {
                // This binding predates boot so the unavailable root exercises the boot arm.
                harness.id_map_only("extra", "notes/live.md", PageId::require(LIVE_DOWN_ID)?)
            },
            async |client, harness| {
                harness.id_map_only("extra", "notes/gone.md", PageId::require(RETIRED_DOWN_ID)?)?;
                harness.id_map_only(
                    "extra",
                    "notes/gone.md",
                    PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b64")?,
                )?;
                // This live binding is absent from the already-published main snapshot.
                harness.id_map_only("docs", "limbo.md", PageId::require(LIMBO_ID)?)?;

                let down = get(&client, &format!("/p/extra/{LIVE_DOWN_ID}")).await?;
                assert_eq!(down.status(), StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(code(down).await?, "root_unavailable");
                // Availability gates live serving. Retirement is a settled durable fact.
                assert_eq!(
                    get(&client, &format!("/p/extra/{RETIRED_DOWN_ID}"))
                        .await?
                        .status(),
                    StatusCode::GONE
                );
                assert_eq!(
                    get(&client, &format!("/p/extra/{ABSENT_ID}"))
                        .await?
                        .status(),
                    StatusCode::NOT_FOUND
                );

                let limbo = get(&client, &format!("/p/docs/{LIMBO_ID}")).await?;
                assert_eq!(limbo.status(), StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(code(limbo).await?, "absence_unverified");
                Ok(())
            },
        )
    })
}
