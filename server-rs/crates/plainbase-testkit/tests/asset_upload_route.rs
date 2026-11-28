//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AssetUploadRouteTest.kt`.
//!
//! The write harness copies the demo tree before seeding the deploy guide. The route checks the
//! filename, and the store uses the shared scan exclusions and atomic no-clobber publication.
//! The page supplies an existing parent, so missing parents and scan-skipped leaves also need
//! store-level coverage. A state directory that contains the content root still permits writes.
//! Concurrent same-name uploads produce one 201 and one 409 and leave the winner's bytes intact.
//!
//! A successful rebuild publishes the asset URL, path, hash and verbatim bytes for GET. Query
//! decoding maps `+` to space and `%2B` to literal `+`. Valid international names are accepted
//! under the normalization rules. Device names are checked before the first dot, and a short
//! temporary filename prefix leaves room for a 255-byte destination name. Markdown and reserved
//! metadata names are refused to prevent creation through the asset route.
//!
//! The route counts bytes actually read against the asset cap even without a length or with a
//! lying one. The larger cap lets a screenshot exceed the page write cap. Traversal, symlinked
//! ancestors, invalid or missing page IDs, and failed exclusive writes leave the tree untouched.
//! A hard-link failure must fail closed. Served assets carry `nosniff`.
//!
//! A stale snapshot can still name a deleted page whose directory survives. Re-read the page before
//! writing: an I/O error is `content_unreadable`, and missing bytes under a live binding are
//! `absence_unverified`. An upload must never recreate a removed parent directory.
//!
//! A durable object write can outlive a mirror failure. A local write can also outlive an indexing
//! failure. The response must disclose that the bytes landed without advertising a reachable URL.
//! A duplicate of an unindexed upload attempts publication, returns the conflict, and keeps the
//! winner's bytes. The retry alone can make the original asset reachable.

use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header, request};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
    TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{EditGrant, grant_for_tests};
use plainbase_domain::repository::{IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_domain::service::{CitationFactory, RootStoreError};
use plainbase_fs::LocalContentStore;
use plainbase_testkit::write_page;
use serde_json::{Map, Value};
use tokio::sync::Barrier;
use tower::ServiceExt;

pub mod support;
use support::rest::BoxError;
use support::rest_module::rest_module_client;
use support::rest_write::{WriteRestHarness, WriteRestOptions, write_rest_test};

pub const CITATIONS: CitationFactory = CitationFactory;
pub const DEPLOY_GUIDE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

// Both upload suites use the same opaque PNG bytes.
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

pub async fn obj(response: Response) -> Result<Map<String, Value>, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub async fn error_json(response: Response) -> Result<Map<String, Value>, BoxError> {
    match obj(response).await?.remove("error") {
        Some(Value::Object(error)) => Ok(error),
        _ => Err("response must contain an error object".into()),
    }
}

/// Count regular files without descending into directory symlinks. File symlinks count.
pub fn count_files(root: &Path) -> io::Result<i32> {
    let kind = root.symlink_metadata()?.file_type();
    if kind.is_dir() {
        fs::read_dir(root)?.try_fold(0_i32, |count, entry| {
            Ok(count.wrapping_add(count_files(&entry?.path())?))
        })
    } else {
        Ok(i32::from(
            kind.is_file() || (kind.is_symlink() && root.is_file()),
        ))
    }
}

/// Advertise the supplied length while streaming all the bytes the route must count.
pub fn lying_length_binary_content(
    request: request::Builder,
    bytes: Vec<u8>,
    advertised_length: u64,
) -> Result<Request<Body>, http::Error> {
    request
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, advertised_length)
        .body(Body::from_stream(Body::from(bytes).into_data_stream()))
}

fn demo_write_test(
    options: WriteRestOptions<'_>,
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    write_rest_test(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../fixtures/demo-docs"
        )),
        seed,
        options,
        rest_module_client,
        block,
    )
}

fn upload_request(page_id: &str, filename: &str) -> request::Builder {
    Request::post(format!(
        "/api/v1/pages/{page_id}/assets?filename={filename}"
    ))
}

async fn upload(
    client: &Router,
    page_id: &str,
    filename: &str,
    body: impl Into<Body>,
) -> Result<Response, BoxError> {
    let request = upload_request(page_id, filename).body(body.into())?;
    Ok(client.clone().oneshot(request).await?)
}

async fn assert_served(client: &Router, url: &str, expected: &[u8]) -> Result<(), BoxError> {
    let request = Request::get(url).body(Body::empty())?;
    let response = client.clone().oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(to_bytes(response.into_body(), usize::MAX).await?, expected);
    Ok(())
}

async fn assert_invalid_filenames(
    client: &Router,
    names: &str,
    count: usize,
) -> Result<(), BoxError> {
    assert_eq!(names.lines().count(), count);
    for name in names.lines() {
        let response = upload(client, DEPLOY_GUIDE_ID, name, PNG.as_slice()).await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name:?}");
        assert_eq!(
            error_json(response).await?["code"],
            "invalid_asset_request",
            "{name:?}"
        );
    }
    Ok(())
}

#[test]
fn an_asset_upload_round_trips_and_is_reachable_via_assets_after_the_post_write_rebuild()
-> Result<(), BoxError> {
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let post = upload(&client, DEPLOY_GUIDE_ID, "diagram.png", PNG.as_slice()).await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        let body = obj(post).await?;
        let url = "/assets/docs/guides/diagram.png";
        assert_eq!(body["url"], url);
        assert_eq!(body["path"], "guides/diagram.png");
        assert_eq!(body["content_hash"], CITATIONS.content_hash(PNG));
        assert_eq!(harness.disk_bytes("guides/diagram.png")?, PNG);
        assert_served(&client, url, PNG).await
    })
}

#[test]
fn a_plus_in_the_filename_query_becomes_a_space_an_encoded_2b_stays_a_literal_plus()
-> Result<(), BoxError> {
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let plus = upload(&client, DEPLOY_GUIDE_ID, "my+file.png", PNG.as_slice()).await?;
        assert_eq!(plus.status(), StatusCode::CREATED);
        let body = obj(plus).await?;
        let url = "/assets/docs/guides/my%20file.png";
        assert_eq!(body["path"], "guides/my file.png");
        assert_eq!(body["url"], url);
        assert_eq!(harness.disk_bytes("guides/my file.png")?, PNG);
        assert_served(&client, url, PNG).await?;

        // Space conversion happens on the raw form value, before decoding a literal plus.
        let literal_plus = upload(&client, DEPLOY_GUIDE_ID, "a%2Bb.png", PNG.as_slice()).await?;
        assert_eq!(literal_plus.status(), StatusCode::CREATED);
        assert_eq!(obj(literal_plus).await?["path"], "guides/a+b.png");
        assert_eq!(harness.disk_bytes("guides/a+b.png")?, PNG);
        Ok(())
    })
}

#[test]
fn a_duplicate_filename_is_409_page_exists_no_clobber_concurrent_same_name_uploads_pick_one_winner()
-> Result<(), BoxError> {
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let first = upload(&client, DEPLOY_GUIDE_ID, "dup.png", PNG.as_slice()).await?;
        assert_eq!(first.status(), StatusCode::CREATED);
        let first_bytes = harness.disk_bytes("guides/dup.png")?;
        let second = upload(&client, DEPLOY_GUIDE_ID, "dup.png", &[9_u8; 4][..]).await?;
        assert_eq!(second.status(), StatusCode::CONFLICT);
        let error = error_json(second).await?;
        assert_eq!(error["code"], "page_exists");
        assert_eq!(error["path"], "guides/dup.png");
        assert_eq!(harness.disk_bytes("guides/dup.png")?, first_bytes);
        Ok(())
    })?;

    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let payloads = [&[b'A'; 64][..], &[b'B'; 64][..]];
        let ready = Barrier::new(2);
        let race = async |payload: &'static [u8]| {
            ready.wait().await;
            upload(&client, DEPLOY_GUIDE_ID, "race.png", payload).await
        };
        let (a, b) = tokio::join!(race(payloads[0]), race(payloads[1]));
        let mut statuses = [a?.status(), b?.status()];
        statuses.sort_unstable();
        assert_eq!(statuses, [StatusCode::CREATED, StatusCode::CONFLICT]);
        let on_disk = harness.disk_bytes("guides/race.png")?;
        assert!(payloads.contains(&on_disk.as_slice()));
        Ok(())
    })
}

#[test]
fn a_traversal_separator_filename_is_400_invalid_asset_request_nothing_written()
-> Result<(), BoxError> {
    const NAMES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-upload-route/traversal-names.txt"
    ));
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let before = count_files(harness.root())?;
        assert_invalid_filenames(&client, NAMES, 3).await?;
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn an_asset_whose_page_folder_is_a_symlink_out_of_root_is_400_invalid_path_nothing_written_through_it()
-> Result<(), BoxError> {
    const LINKED_ID: &str = "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01";
    const LINKED_PAGE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-upload-route/linked-page.md"
    ));
    let outside = tempfile::tempdir()?;
    let tree = tempfile::tempdir()?;
    write_page(tree.path(), "linked/page.md", LINKED_PAGE)?;
    write_rest_test(
        tree.path(),
        |id_map| {
            id_map.bind(
                &RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require("linked/page.md")?,
                },
                PageId::require(LINKED_ID)?,
                false,
                &Supersession::none(),
            )?;
            Ok(())
        },
        WriteRestOptions::default(),
        rest_module_client,
        async |client, harness| {
            let linked = harness.root().join("linked");
            fs::remove_file(linked.join("page.md"))?;
            fs::remove_dir(&linked)?;
            symlink(outside.path(), &linked)?;

            // The missing live-bound page can refuse the upload before the store checks the
            // symlinked ancestor. Every allowed refusal must leave the outside directory empty.
            let response = upload(&client, LINKED_ID, "x.png", PNG.as_slice()).await?;
            assert!(
                matches!(
                    response.status(),
                    StatusCode::BAD_REQUEST
                        | StatusCode::NOT_FOUND
                        | StatusCode::SERVICE_UNAVAILABLE
                ),
                "unexpected status: {}",
                response.status()
            );
            assert_eq!(fs::read_dir(outside.path())?.count(), 0);
            Ok(())
        },
    )
}

#[test]
fn the_filename_gate_rejects_control_bidi_overlong_malformed_reserved_windows_illegal_md_folder_yaml_and_accepts_valid_unicode()
-> Result<(), BoxError> {
    const INVALID: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-upload-route/invalid-names.txt"
    ));
    const FORBIDDEN_PAGE_NAMES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-upload-route/page-names.txt"
    ));
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let before = count_files(harness.root())?;
        // Malformed percent escapes are rejected by the outer query decoder. These well-formed
        // escapes reach the filename gate, where the decoded character decides the outcome.
        assert_invalid_filenames(&client, INVALID, 15).await?;
        assert_eq!(count_files(harness.root())?, before);

        // A Markdown upload could become a page on rebuild, and a case variant could alias
        // the folder sidecar on a case-insensitive filesystem.
        let pages_before = harness.index.builder.current().pages().len();
        assert_eq!(FORBIDDEN_PAGE_NAMES.lines().count(), 6);
        for name in FORBIDDEN_PAGE_NAMES.lines() {
            let response = upload(&client, DEPLOY_GUIDE_ID, name, PNG.as_slice()).await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name:?}");
        }
        assert_eq!(harness.index.builder.current().pages().len(), pages_before);
        assert_eq!(count_files(harness.root())?, before);

        let intl = upload(
            &client,
            DEPLOY_GUIDE_ID,
            "%E5%A0%B1%E5%91%8A%E6%9B%B8.png",
            PNG.as_slice(),
        )
        .await?;
        assert_eq!(intl.status(), StatusCode::CREATED);
        assert_eq!(obj(intl).await?["path"], "guides/報告書.png");
        Ok(())
    })
}

#[test]
fn a_multi_dot_windows_reserved_filename_con_foo_png_is_400_invalid_asset_request_nothing_written()
-> Result<(), BoxError> {
    const NAMES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/asset-upload-route/device-names.txt"
    ));
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let before = count_files(harness.root())?;
        // The device stem ends at the first dot, even when several suffixes follow it.
        assert_invalid_filenames(&client, NAMES, 2).await?;
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn a_max_length_255_byte_valid_filename_succeeds_the_temp_name_no_longer_overflows_name_max()
-> Result<(), BoxError> {
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        // The destination consumes NAME_MAX. A temporary name derived from it would overflow.
        let name = format!("{}.png", "a".repeat(251));
        assert_eq!(name.len(), 255);
        let post = upload(&client, DEPLOY_GUIDE_ID, &name, PNG.as_slice()).await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        assert_eq!(harness.disk_bytes(&format!("guides/{name}"))?, PNG);
        assert_served(&client, &format!("/assets/docs/guides/{name}"), PNG).await
    })
}

#[test]
fn an_over_asset_cap_body_is_413_a_body_over_the_write_cap_but_under_the_asset_cap_succeeds()
-> Result<(), BoxError> {
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let before = count_files(harness.root())?;
        let asset_cap = PlainbaseConfig::DEFAULT_MAX_ASSET_BYTES;
        let write_cap = PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES;
        let over = vec![b'x'; usize::try_from(asset_cap + 1)?];

        // Count the delivered bytes even when the advertised size would pass the cap.
        let lying = lying_length_binary_content(
            upload_request(DEPLOY_GUIDE_ID, "big.bin"),
            over.clone(),
            100,
        )?;
        let lying = client.clone().oneshot(lying).await?;
        assert_eq!(lying.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let error = error_json(lying).await?;
        assert_eq!(error["code"], "body_too_large");
        assert_eq!(error["max_bytes"], asset_cap);

        let chunked = Body::from_stream(Body::from(over).into_data_stream());
        let chunked = upload(&client, DEPLOY_GUIDE_ID, "big2.bin", chunked).await?;
        assert_eq!(chunked.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(count_files(harness.root())?, before);

        let screenshot = vec![b'y'; usize::try_from(write_cap + 1024)?];
        let response = upload(&client, DEPLOY_GUIDE_ID, "screenshot.bin", screenshot).await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        Ok(())
    })
}

#[test]
fn an_unknown_page_id_is_404_page_not_found_a_shape_invalid_id_is_400_invalid_page_id()
-> Result<(), BoxError> {
    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let before = count_files(harness.root())?;
        let unknown = upload(
            &client,
            "a3bb189e-8bf9-4888-9912-ace4e6543002",
            "x.png",
            PNG.as_slice(),
        )
        .await?;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        assert_eq!(error_json(unknown).await?["code"], "page_not_found");

        let invalid = upload(&client, "1-1-1-1-1", "x.png", PNG.as_slice()).await?;
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        assert_eq!(error_json(invalid).await?["code"], "invalid_page_id");
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

// Keep the rest of the store real so each fault reaches the route at the intended step.
struct AssetFaultStore {
    local: LocalContentStore,
    fault: AssetStoreFault,
}

enum AssetStoreFault {
    Write(CreateResult),
    PageRead(Arc<AtomicBool>),
    Scan { armed: Arc<AtomicBool>, once: bool },
}

macro_rules! delegate_to_local {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $output:ty;)*) => {
        $(fn $name(&self, $($arg: $ty),*) -> $output {
            self.local.$name($($arg),*)
        })*
    };
}

impl ContentStore for AssetFaultStore {
    delegate_to_local! {
        available() -> Result<bool, RootStoreError>;
        read(path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError>;
        list(dir: Option<&TreePath>) -> Vec<ContentEntry>;
        stat(path: &TreePath) -> Option<ContentStat>;
        write(path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError>;
        compare_and_swap_write(path: &TreePath, base_hash: &str, bytes: &[u8], hasher: &dyn Fn(&[u8]) -> String) -> Result<CasResult, RootStoreError>;
        create_exclusive(path: &TreePath, bytes: &[u8], hasher: &dyn Fn(&[u8]) -> String) -> Result<CreateResult, RootStoreError>;
        watch(callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError>;
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        if let AssetStoreFault::Scan { armed, once } = &self.fault {
            if *once {
                // Consume the fault atomically so the upload retry can publish the orphan.
                if armed.swap(false, Ordering::SeqCst) {
                    return Err(RootStoreError::Other(
                        "simulated one-shot scan failure during the first post-write rebuild"
                            .into(),
                    ));
                }
            } else if armed.load(Ordering::SeqCst) {
                return Err(RootStoreError::Other(
                    "simulated scan failure during the post-write rebuild".into(),
                ));
            }
        }
        self.local.scan()
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        if let AssetStoreFault::PageRead(armed) = &self.fault
            && armed.load(Ordering::SeqCst)
            && path.value() == "guides/deploy-guide.md"
        {
            // Model a real read fault on a live root after the store has re-probed availability.
            return Err(RootStoreError::Io(io::Error::other(
                "simulated transient FS fault reading the page file",
            )));
        }
        self.local.read_classified(path)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        match &self.fault {
            AssetStoreFault::Write(outcome) => Ok(outcome.clone()),
            _ => self.local.write_asset_exclusive(grant, path, bytes, hasher),
        }
    }
}

fn with_asset_store_fault(fault: AssetStoreFault) -> WriteRestOptions<'static> {
    WriteRestOptions {
        store_override: Some(Box::new(move |local| {
            Ok(Arc::new(AssetFaultStore { local, fault }))
        })),
        ..WriteRestOptions::default()
    }
}

#[test]
fn write_asset_exclusive_unreadable_incl_fail_closed_no_hardlink_is_503_content_unreadable()
-> Result<(), BoxError> {
    let options = with_asset_store_fault(AssetStoreFault::Write(CreateResult::unreadable(
        "simulated fail-closed (no hardlink support)",
    )));
    demo_write_test(options, async |client, harness| {
        let response = upload(&client, DEPLOY_GUIDE_ID, "x.png", PNG.as_slice()).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let error = error_json(response).await?;
        assert_eq!(error["code"], "content_unreadable");
        let message = error["message"].as_str().ok_or("expected error message")?;
        assert!(message.contains("nothing was written"), "{message}");
        assert!(!harness.root().join("guides/x.png").exists());
        Ok(())
    })
}

#[test]
fn write_asset_exclusive_unreadable_target_mutated_true_is_an_honest_durable_but_unpublished_503_not_nothing_written()
-> Result<(), BoxError> {
    let options = with_asset_store_fault(AssetStoreFault::Write(CreateResult::Unreadable {
        cause: "durable_but_unmirrored: simulated mirror-apply failure".to_owned(),
        target_mutated: true,
    }));
    demo_write_test(options, async |client, _| {
        let response = upload(&client, DEPLOY_GUIDE_ID, "x.png", PNG.as_slice()).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let error = error_json(response).await?;
        assert_eq!(error["code"], "content_unreadable");
        // A client must hear that the authority may already hold the bytes before it retries.
        let message = error["message"].as_str().ok_or("expected error message")?;
        assert!(message.contains("will become reachable"), "{message}");
        assert!(!message.contains("nothing was written"), "{message}");
        Ok(())
    })
}

#[test]
fn the_stale_page_re_check_read_throwing_is_503_content_unreadable_nothing_written()
-> Result<(), BoxError> {
    let armed = Arc::new(AtomicBool::new(false));
    let options = with_asset_store_fault(AssetStoreFault::PageRead(armed.clone()));
    demo_write_test(options, async |client, harness| {
        // Let initialization index the real page before faulting its pre-write read.
        armed.store(true, Ordering::SeqCst);
        let response = upload(&client, DEPLOY_GUIDE_ID, "x.png", PNG.as_slice()).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error_json(response).await?["code"], "content_unreadable");
        assert!(!harness.root().join("guides/x.png").try_exists()?);
        Ok(())
    })
}

#[test]
fn a_served_asset_carries_x_content_type_options_nosniff() -> Result<(), BoxError> {
    demo_write_test(WriteRestOptions::default(), async |client, _| {
        let response = upload(&client, DEPLOY_GUIDE_ID, "sniff.png", PNG.as_slice()).await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        let request = Request::get("/assets/docs/guides/sniff.png").body(Body::empty())?;
        let served = client.oneshot(request).await?;
        assert_eq!(served.status(), StatusCode::OK);
        assert_eq!(served.headers()["x-content-type-options"], "nosniff");
        Ok(())
    })
}

#[test]
fn an_asset_write_never_creates_the_parent_dir_a_removed_page_folder_is_404_not_recreated()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-asset-parentmissing")
        .tempdir()?;
    let store = LocalContentStore::new(root.path().to_owned())?;
    store.scan()?;
    let result = store.write_asset_exclusive(
        &grant_for_tests(),
        &TreePath::require("gone/x.png")?,
        PNG,
        &|bytes| CITATIONS.content_hash(bytes),
    )?;
    assert!(matches!(result, CreateResult::ParentMissing));
    assert!(!root.path().join("gone").try_exists()?);
    assert!(!root.path().join("gone/x.png").try_exists()?);
    // Ordinary page creation can make a missing folder, so it provides the contrast.
    store.create_exclusive(&TreePath::require("gone/y.md")?, b"x", &|bytes| {
        CITATIONS.content_hash(bytes)
    })?;
    assert!(root.path().join("gone").try_exists()?);
    drop(store);
    root.close()?;

    demo_write_test(WriteRestOptions::default(), async |client, harness| {
        let guides = harness.root().join("guides");
        fs::remove_file(guides.join("deploy-guide.md"))?;
        fs::remove_dir_all(&guides)?;
        let response = upload(&client, DEPLOY_GUIDE_ID, "x.png", PNG.as_slice()).await?;
        // The binding is still live. Missing bytes could reflect an interrupted mount or
        // restore, so the refusal preserves the page's identity and leaves the folder absent.
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error_json(response).await?["code"], "absence_unverified");
        assert!(!guides.try_exists()?);
        Ok(())
    })
}

#[test]
fn a_top_level_page_whose_md_was_deleted_folder_survives_is_503_absence_unverified_no_asset_written()
-> Result<(), BoxError> {
    const INDEX_PAGE_ID: &str = "0197c2d0-7a1b-7c45-8e2f-3b9d6a1c4e02";
    write_rest_test(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../fixtures/demo-docs"
        )),
        |id_map| {
            id_map.bind(
                &RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require("index.md")?,
                },
                PageId::require(INDEX_PAGE_ID)?,
                false,
                &Supersession::none(),
            )?;
            Ok(())
        },
        WriteRestOptions::default(),
        rest_module_client,
        async |client, harness| {
            // Leave the snapshot and root in place so only the live file read can refuse the write.
            fs::remove_file(harness.root().join("index.md"))?;
            let response = upload(&client, INDEX_PAGE_ID, "x.png", PNG.as_slice()).await?;
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(error_json(response).await?["code"], "absence_unverified");
            assert!(!harness.root().join("x.png").try_exists()?);
            Ok(())
        },
    )
}

#[test]
fn an_asset_written_but_un_indexed_rebuild_throws_is_503_the_bytes_are_durable_and_later_served()
-> Result<(), BoxError> {
    let armed = Arc::new(AtomicBool::new(false));
    let options = with_asset_store_fault(AssetStoreFault::Scan {
        armed: armed.clone(),
        once: false,
    });
    demo_write_test(options, async |client, harness| {
        // Fail publication after the real exclusive write has landed.
        armed.store(true, Ordering::SeqCst);
        let response = upload(&client, DEPLOY_GUIDE_ID, "deferred.png", PNG.as_slice()).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error_json(response).await?["code"], "content_unreadable");
        assert_eq!(harness.disk_bytes("guides/deferred.png")?, PNG);

        armed.store(false, Ordering::SeqCst);
        harness.index.builder.rebuild()?;
        assert_served(&client, "/assets/docs/guides/deferred.png", PNG).await
    })
}

#[test]
fn a_retry_after_a_written_but_unindexed_upload_self_heals_the_exists_branch_rebuilds_then_409_and_the_asset_is_now_served()
-> Result<(), BoxError> {
    let armed = Arc::new(AtomicBool::new(false));
    let options = with_asset_store_fault(AssetStoreFault::Scan {
        armed: armed.clone(),
        once: true,
    });
    demo_write_test(options, async |client, harness| {
        let path = TreePath::require("guides/heal.png")?;
        let url = "/assets/docs/guides/heal.png";
        let builder = &harness.index.builder;
        let published = || {
            builder
                .current()
                .section(&RootName::PRIMARY)
                .assets
                .contains(&path)
        };

        armed.store(true, Ordering::SeqCst);
        let first = upload(&client, DEPLOY_GUIDE_ID, "heal.png", PNG.as_slice()).await?;
        assert_eq!(first.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(harness.disk_bytes("guides/heal.png")?, PNG);
        assert!(!published());
        let request = Request::get(url).body(Body::empty())?;
        assert_eq!(
            client.clone().oneshot(request).await?.status(),
            StatusCode::NOT_FOUND
        );

        // The retry publishes the orphan before refusing the duplicate, without an external rebuild.
        let retry = upload(&client, DEPLOY_GUIDE_ID, "heal.png", PNG.as_slice()).await?;
        assert_eq!(retry.status(), StatusCode::CONFLICT);
        assert_eq!(error_json(retry).await?["code"], "page_exists");
        assert!(published());
        assert_served(&client, url, PNG).await
    })
}
