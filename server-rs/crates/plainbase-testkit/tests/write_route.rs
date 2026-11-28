//! Port of `WriteRouteTest.kt`.
//!
//! Check the GET validator against the raw bytes, including a BOM and invalid UTF-8. A stale
//! validator must protect another editor's changes while letting an identical retry succeed.
//! A missing file can look like a detached root. Only proof-backed retirement permits the
//! deleted-page response, which otherwise invites the editor to create a second permalink.
//!
//! The ID guard uses lenient decoding and the identity grammar for quoted values. For a duplicate
//! whose claim was refused, compare the ID in the current file so a body edit can keep that claim
//! verbatim. A title edit stays at the original path. Slug and redirect edits are rejected.
//! An unreadable CAS writes nothing, while a history-hook failure after the write leaves the new
//! bytes on disk and defers reindexing. GET and PUT share the canonical page-ID gate. PUT also
//! checks the media type and validator shape and caps the bytes actually received.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{HeaderValue, Method, Request, StatusCode, header, request};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
    TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::kt::{Clock, SystemClock, decode_to_string, to_long_or_null};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{EditGrant, encode_token_secret};
use plainbase_domain::repository::{
    DirtyPageRepository, IdMapRepository, RetirementRepository, Role, RoleRepository, Supersession,
    UserRepository, UserRow,
};
use plainbase_domain::root::{AbsenceProof, AcceptedSource, BindingRef, RootName, RootedPath};
use plainbase_domain::service::{
    CitationFactory, RootStoreError, SessionService, WriteHistoryHook,
};
use plainbase_fs::{LocalContentStore, close_file};
use plainbase_http::{CSRF_HEADER, LocalAuthority, RouteParts, SESSION_COOKIE_NAME};
use plainbase_security::{SessionTokenMinter, TokenHasher};
use plainbase_testkit::with_temp_tree;
use serde_json::{Map, Value};
use tokio_util::codec::{BytesCodec, FramedRead};
use tower::ServiceExt;

use support::rest::{BoxError, live_path_of};
use support::rest_auth::primitive_content;
use support::rest_write::{WriteRestHarness, WriteRestOptions, write_rest_test};

pub mod support;
use support::rest_module::rest_module_client;

pub const CITATIONS: CitationFactory = CitationFactory;
pub const DEPLOY_GUIDE_ID: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-route/deploy-guide-id.txt"
))
.trim_ascii_end();
pub const WELCOME_ID: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-route/welcome-id.txt"
))
.trim_ascii_end();
pub const DEPLOY_GUIDE_PATH: &str = "guides/deploy-guide.md";

pub fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

pub fn seed_demo_bindings(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    bind_primary(id_map, DEPLOY_GUIDE_PATH, DEPLOY_GUIDE_ID, false)?;
    bind_primary(id_map, "index.md", WELCOME_ID, false)
}

pub fn bind_primary(
    id_map: &dyn IdMapRepository,
    path: &str,
    id: &str,
    materialized: bool,
) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(path)?,
        },
        PageId::require(id)?,
        materialized,
        &Supersession::none(),
    )?;
    Ok(())
}

pub fn markdown() -> HeaderValue {
    HeaderValue::from_static("text/markdown")
}

pub fn etag(hash: &str) -> String {
    format!("\"{hash}\"")
}

pub async fn json(response: Response) -> Result<Map<String, Value>, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub async fn error_json(response: Response) -> Result<Map<String, Value>, BoxError> {
    match json(response).await?.remove("error") {
        Some(Value::Object(error)) => Ok(error),
        _ => Err("response must contain an error object".into()),
    }
}

/// Advertise a length independently of what the route actually reads from the body stream.
pub fn lying_length_content(
    request: request::Builder,
    bytes: Vec<u8>,
    advertised_length: u64,
) -> Result<Request<Body>, http::Error> {
    request
        .header(header::CONTENT_TYPE, markdown())
        .header(header::CONTENT_LENGTH, advertised_length)
        .body(streamed_bytes(bytes))
}

/// Walk without descending through directory symlinks. A symlink to a regular file still counts.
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

/// Give the first rebuild a fresh tree containing exactly the supplied bytes. Keep the shared
/// demo fixture untouched even when a case needs a BOM or bytes that cannot be stored as text.
pub fn write_with_files<T>(
    seed: impl FnOnce(&dyn IdMapRepository) -> Result<(), BoxError>,
    files: &[(&str, &[u8])],
    mount: impl FnOnce(RouteParts) -> Result<Router, BoxError>,
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_temp_tree(
        |tree| {
            for (relative, bytes) in files {
                let target = tree.join(relative);
                fs::create_dir_all(target.parent().unwrap_or(tree))?;
                let mut file = File::create(target)?;
                let written = file.write_all(bytes);
                written.and(close_file(file))?;
            }
            Ok(())
        },
        |tree| write_rest_test(tree, seed, WriteRestOptions::default(), mount, block),
    )
}

fn demo_write(
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    write_rest_test(
        demo_docs(),
        seed_demo_bindings,
        WriteRestOptions::default(),
        rest_module_client,
        block,
    )
}

fn page_request(method: Method, id: &str) -> request::Builder {
    Request::builder()
        .method(method)
        .uri(format!("/api/v1/pages/{id}"))
}

fn put(id: &str, hash: &str) -> request::Builder {
    page_request(Method::PUT, id)
        .header(header::CONTENT_TYPE, markdown())
        .header(header::IF_MATCH, etag(hash))
}

async fn save(client: &Router, id: &str, hash: &str, bytes: Vec<u8>) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(put(id, hash).body(Body::from(bytes))?)
        .await?)
}

async fn get_etag(client: &Router, id: &str, bytes: &[u8]) -> Result<String, BoxError> {
    let response = client
        .clone()
        .oneshot(page_request(Method::GET, id).body(Body::empty())?)
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let tag = response.headers()[header::ETAG].to_str()?.to_owned();
    assert_eq!(tag, etag(&CITATIONS.content_hash(bytes)));
    Ok(tag)
}

fn fixture_pages() -> [&'static str; 7] {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/write-route/pages.txt"
    ));
    fixture
        .split("===\n")
        .collect::<Vec<_>>()
        .try_into()
        .expect("seven write fixture pages")
}

#[test]
fn a_get_etag_round_trips_byte_for_byte_through_put_200_on_disk_identical_hash_etag()
-> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let tag = get_etag(&client, DEPLOY_GUIDE_ID, &original).await?;
        let response = client
            .oneshot(
                page_request(Method::PUT, DEPLOY_GUIDE_ID)
                    .header(header::CONTENT_TYPE, markdown())
                    .header(header::IF_MATCH, tag)
                    .body(Body::from(original.clone()))?,
            )
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = json(response).await?;
        assert_eq!(body["content_hash"], CITATIONS.content_hash(&original));
        assert_eq!(body["commit"], Value::Null);
        assert!(!body.contains_key("warning"));
        assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, original);
        Ok(())
    })
}

#[test]
fn a_bom_file_and_an_invalid_utf_8_file_each_round_trip_byte_identically_raw_proves_fidelity()
-> Result<(), BoxError> {
    let [bom, bad, ..] = fixture_pages();
    let bom_id = "0190aaaa-bbbb-7ccc-8ddd-000000000001";
    let bad_id = "0190aaaa-bbbb-7ccc-8ddd-000000000002";
    let bom = [b"\xef\xbb\xbf", bom.as_bytes()].concat();
    let (before, after) = bad
        .split_once("{bad bytes}")
        .expect("invalid byte placeholder");
    let bad = [before.as_bytes(), b"\xff\xfe", after.as_bytes()].concat();
    write_with_files(
        |repo| {
            bind_primary(repo, "bom.md", bom_id, true)?;
            bind_primary(repo, "bad.md", bad_id, true)
        },
        &[("bom.md", &bom), ("bad.md", &bad)],
        rest_module_client,
        async |client, harness| {
            for (id, path, bytes) in [(bom_id, "bom.md", &bom), (bad_id, "bad.md", &bad)] {
                let tag = get_etag(&client, id, bytes).await?;
                let response = client
                    .clone()
                    .oneshot(
                        page_request(Method::PUT, id)
                            .header(header::CONTENT_TYPE, markdown())
                            .header(header::IF_MATCH, tag)
                            .body(Body::from(bytes.clone()))?,
                    )
                    .await?;
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(
                    json(response).await?["content_hash"],
                    CITATIONS.content_hash(bytes)
                );
                assert_eq!(&harness.disk_bytes(path)?, bytes);
            }
            Ok(())
        },
    )
}

#[test]
fn a_stale_if_match_after_another_save_is_409_content_changed_with_current_and_no_clobber()
-> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let base = CITATIONS.content_hash(&original);
        let a = [original.as_slice(), b"\nA's edit.\n"].concat();
        let b = [original.as_slice(), b"\nB's edit.\n"].concat();
        assert_eq!(
            save(&client, DEPLOY_GUIDE_ID, &base, a.clone())
                .await?
                .status(),
            StatusCode::OK
        );
        let response = save(&client, DEPLOY_GUIDE_ID, &base, b).await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let error = error_json(response).await?;
        assert_eq!(error["code"], "conflict");
        assert_eq!(error["reason"], "content_changed");
        assert_eq!(error["current_hash"], CITATIONS.content_hash(&a));
        assert_eq!(error["current_content"], std::str::from_utf8(&a)?);
        assert_eq!(error["current_path"], DEPLOY_GUIDE_PATH);
        assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, a);
        Ok(())
    })
}

#[test]
fn a_cas_write_against_a_page_whose_absence_is_unverified_is_503_absence_unverified_never_page_deleted_a4()
-> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let base = CITATIONS.content_hash(&original);
        fs::remove_file(harness.root().join(DEPLOY_GUIDE_PATH))?;
        let response = save(&client, DEPLOY_GUIDE_ID, &base, original).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[header::RETRY_AFTER], "30");
        assert_eq!(error_json(response).await?["code"], "absence_unverified");
        let id = PageId::require(DEPLOY_GUIDE_ID)?;
        assert!(live_path_of(harness.index.id_map.as_ref(), id)?.is_some());
        Ok(())
    })
}

#[test]
fn a_cas_write_against_a_proven_absence_its_binding_retired_is_the_frozen_409_page_deleted_current_null()
-> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let base = CITATIONS.content_hash(&original);
        fs::remove_file(harness.root().join(DEPLOY_GUIDE_PATH))?;
        let retirements = &harness.index.retirements;
        let root = RootName::PRIMARY;
        let proof = AbsenceProof::accepted(
            root.clone(),
            AcceptedSource::Operator,
            retirements.observation(&root)?,
            retirements.binding_epoch(&root)?,
            [BindingRef {
                path: TreePath::require(DEPLOY_GUIDE_PATH)?,
                id: PageId::require(DEPLOY_GUIDE_ID)?,
            }]
            .into_iter()
            .collect(),
        )?;
        retirements.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?;
        let response = save(&client, DEPLOY_GUIDE_ID, &base, original).await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let error = error_json(response).await?;
        assert_eq!(error["reason"], "page_deleted");
        for field in ["current_content", "current_hash", "current_path"] {
            assert_eq!(error[field], Value::Null);
        }
        Ok(())
    })
}

#[test]
fn a_retried_put_with_a_stale_if_match_but_identical_on_disk_bytes_is_a_200_no_op_not_409()
-> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let base = CITATIONS.content_hash(&original);
        let edited = [original.as_slice(), b"\nlanded once.\n"].concat();
        assert_eq!(
            save(&client, DEPLOY_GUIDE_ID, &base, edited.clone())
                .await?
                .status(),
            StatusCode::OK
        );
        let response = save(&client, DEPLOY_GUIDE_ID, &base, edited.clone()).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = json(response).await?;
        assert_eq!(body["content_hash"], CITATIONS.content_hash(&edited));
        assert!(!body.contains_key("warning"));
        assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, edited);
        Ok(())
    })
}

#[test]
fn a_buffer_whose_frontmatter_id_differs_from_or_removes_the_path_param_id_is_422_id_change_unsupported()
-> Result<(), BoxError> {
    let [_, _, original, ..] = fixture_pages();
    let id = "0190aaaa-bbbb-7ccc-8ddd-000000000010";
    write_with_files(
        |repo| bind_primary(repo, "stable.md", id, true),
        &[("stable.md", original.as_bytes())],
        rest_module_client,
        async |client, _| {
            let base = CITATIONS.content_hash(original.as_bytes());
            let changed = original.replace(id, "0190ffff-bbbb-7ccc-8ddd-000000000010");
            let response = save(&client, id, &base, changed.into_bytes()).await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            let error = error_json(response).await?;
            assert_eq!(error["code"], "id_change_unsupported");
            assert_eq!(error["field"], "id");
            assert!(!error.contains_key("reason"));

            let removed = original.replace(&format!("id: {id}\n"), "");
            assert_eq!(
                save(&client, id, &base, removed.into_bytes())
                    .await?
                    .status(),
                StatusCode::UNPROCESSABLE_ENTITY
            );
            let (before, after) = original
                .split_once("title: Stable")
                .expect("stable fixture title");
            let invalid_byte = [
                before.as_bytes(),
                b"desc: \xff\ntitle: Stable",
                after.as_bytes(),
            ]
            .concat();
            let hash = CITATIONS.content_hash(&invalid_byte);
            let response = save(&client, id, &base, invalid_byte).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(json(response).await?["content_hash"], hash);
            Ok(())
        },
    )
}

#[test]
fn a_byte_identical_put_of_a_page_whose_on_disk_id_is_quoted_is_200_not_a_false_422()
-> Result<(), BoxError> {
    let [_, _, _, original, ..] = fixture_pages();
    let id = "0190aaaa-bbbb-7ccc-8ddd-000000000030";
    write_with_files(
        |repo| bind_primary(repo, "quoted.md", id, false),
        &[("quoted.md", original.as_bytes())],
        rest_module_client,
        async |client, harness| {
            let base = CITATIONS.content_hash(original.as_bytes());
            let response = save(&client, id, &base, original.as_bytes().to_vec()).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(json(response).await?["content_hash"], base);
            assert_eq!(harness.disk_bytes("quoted.md")?, original.as_bytes());

            let tampered =
                original.replace(&format!("\"{id}\""), "0190ffff-bbbb-7ccc-8ddd-000000000030");
            let response = save(&client, id, &base, tampered.into_bytes()).await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(error_json(response).await?["code"], "id_change_unsupported");
            Ok(())
        },
    )
}

#[test]
fn a_pure_body_edit_to_a_non_materialized_duplicate_page_on_disk_id_preserved_is_200_changing_it_is_422()
-> Result<(), BoxError> {
    let [_, _, _, _, owner, duplicate, _] = fixture_pages();
    write_with_files(
        |_| Ok(()),
        &[
            ("a-owner.md", owner.as_bytes()),
            ("z-dup.md", duplicate.as_bytes()),
        ],
        rest_module_client,
        async |client, harness| {
            let path = RootedPath {
                root: RootName::PRIMARY,
                path: TreePath::require("z-dup.md")?,
            };
            let snapshot = harness.index.builder.current();
            let page = &snapshot.by_path()[&path];
            assert!(!page.materialized);
            let id = page.id.value();
            let base = CITATIONS.content_hash(duplicate.as_bytes());
            let edited = duplicate.replace("\nbody.\n", "\nedited body.\n");
            assert_eq!(
                save(&client, &id, &base, edited.as_bytes().to_vec())
                    .await?
                    .status(),
                StatusCode::OK
            );
            assert_eq!(harness.disk_bytes("z-dup.md")?, edited.as_bytes());

            let base = CITATIONS.content_hash(edited.as_bytes());
            let tampered = edited.replace(
                "0190aaaa-bbbb-7ccc-8ddd-000000000040",
                "0190ffff-bbbb-7ccc-8ddd-000000000040",
            );
            let response = save(&client, &id, &base, tampered.into_bytes()).await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(error_json(response).await?["code"], "id_change_unsupported");
            Ok(())
        },
    )
}

#[test]
fn a_slug_change_is_422_slug_change_unsupported_a_redirect_from_change_is_422_redirect_from_change_unsupported()
-> Result<(), BoxError> {
    let [.., original] = fixture_pages();
    let id = "0190aaaa-bbbb-7ccc-8ddd-000000000020";
    write_with_files(
        |repo| bind_primary(repo, "slugged.md", id, true),
        &[("slugged.md", original.as_bytes())],
        rest_module_client,
        async |client, _| {
            let base = CITATIONS.content_hash(original.as_bytes());
            let reslug = original.replace("slug: original-slug", "slug: new-slug");
            let response = save(&client, id, &base, reslug.into_bytes()).await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            let error = error_json(response).await?;
            assert_eq!(error["code"], "slug_change_unsupported");
            assert_eq!(error["field"], "slug");
            assert!(!error.contains_key("reason"));

            let redirect = original.replace("- old/path", "- other/path");
            let response = save(&client, id, &base, redirect.into_bytes()).await?;
            assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
            let error = error_json(response).await?;
            assert_eq!(error["code"], "redirect_from_change_unsupported");
            assert_eq!(error["field"], "redirect_from");
            Ok(())
        },
    )
}

#[test]
fn a_legal_title_edit_is_200_at_the_same_path_no_new_file_appears() -> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let base = CITATIONS.content_hash(&original);
        let edited = std::str::from_utf8(&original)?
            .replace("title: Deploy Guide", "title: Deploy Guide v2")
            .into_bytes();
        let before = count_files(harness.root())?;
        assert_eq!(
            save(&client, DEPLOY_GUIDE_ID, &base, edited.clone())
                .await?
                .status(),
            StatusCode::OK
        );
        assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, edited);
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn a_post_write_hook_failure_is_200_with_warning_reindex_deferred_the_bytes_are_on_disk()
-> Result<(), BoxError> {
    let options = WriteRestOptions {
        history_hook: Some(Arc::new(ThrowingHook)),
        ..WriteRestOptions::default()
    };
    write_rest_test(
        demo_docs(),
        seed_demo_bindings,
        options,
        rest_module_client,
        async |client, harness| {
            let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
            let base = CITATIONS.content_hash(&original);
            let edited = [original.as_slice(), b"\ndeferred reindex.\n"].concat();
            let response = save(&client, DEPLOY_GUIDE_ID, &base, edited.clone()).await?;
            assert_eq!(response.status(), StatusCode::OK);
            let body = json(response).await?;
            assert_eq!(body["content_hash"], CITATIONS.content_hash(&edited));
            assert_eq!(body["warning"]["code"], "reindex_deferred");
            assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, edited);
            assert!(!harness.index.dirty_pages.all()?.is_empty());
            Ok(())
        },
    )
}

struct ThrowingHook;

impl WriteHistoryHook for ThrowingHook {
    fn commit(
        &self,
        _: &RootName,
        _: &TreePath,
        _: &[u8],
        _: Option<&CommitIdentity>,
        _: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Err(HistoryError::Other(io::Error::other("history boom").into()))
    }
}

// Delegate every other operation so a real scan and read reach the injected CAS outcome.
struct UnreadableCasStore(LocalContentStore);

impl ContentStore for UnreadableCasStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.0.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        self.0.scan()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.0.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.0.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.0.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.0.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.0.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        _: &TreePath,
        _: &str,
        _: &[u8],
        _: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        Ok(CasResult::unreadable("simulated permission denied"))
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.0.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.0.write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.0.watch(callbacks)
    }
}

async fn assert_write_error(
    response: Response,
    status: StatusCode,
    code: &str,
) -> Result<(), BoxError> {
    assert_eq!(response.status(), status);
    let body = decode_to_string(&to_bytes(response.into_body(), usize::MAX).await?);
    assert_eq!(
        primitive_content(body.as_bytes(), &["error"], "code")?,
        code
    );
    Ok(())
}

#[test]
fn a_cas_unreadable_is_503_content_unreadable_nothing_written() -> Result<(), BoxError> {
    let options = WriteRestOptions {
        store_override: Some(Box::new(|local| Ok(Arc::new(UnreadableCasStore(local))))),
        ..WriteRestOptions::default()
    };
    write_rest_test(
        demo_docs(),
        seed_demo_bindings,
        options,
        rest_module_client,
        async |client, harness| {
            let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
            let base = CITATIONS.content_hash(&original);
            let edited = [original.as_slice(), b"x"].concat();
            let response = save(&client, DEPLOY_GUIDE_ID, &base, edited).await?;
            assert_write_error(
                response,
                StatusCode::SERVICE_UNAVAILABLE,
                "content_unreadable",
            )
            .await?;
            assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, original);
            Ok(())
        },
    )
}

#[test]
fn an_unknown_shape_valid_id_is_404_page_not_found_a_shape_invalid_id_is_400_invalid_page_id()
-> Result<(), BoxError> {
    demo_write(async |client, _| {
        let base = CITATIONS.content_hash(b"x");
        let unknown = save(
            &client,
            "a3bb189e-8bf9-4888-9912-ace4e6543002",
            &base,
            b"x".to_vec(),
        )
        .await?;
        assert_write_error(unknown, StatusCode::NOT_FOUND, "page_not_found").await?;

        let invalid = save(&client, "1-1-1-1-1", &base, b"x".to_vec()).await?;
        assert_write_error(invalid, StatusCode::BAD_REQUEST, "invalid_page_id").await
    })
}

#[test]
fn a_hex_32_no_hyphen_id_is_400_invalid_page_id_on_put_and_on_get_the_shared_canonical_gate()
-> Result<(), BoxError> {
    demo_write(async |client, _| {
        // A compact UUID parses in the domain, but the HTTP gate requires the canonical shape.
        let hex32 = DEPLOY_GUIDE_ID.replace('-', "");
        let base = CITATIONS.content_hash(b"x");
        let put = save(&client, &hex32, &base, b"x".to_vec()).await?;
        assert_write_error(put, StatusCode::BAD_REQUEST, "invalid_page_id").await?;

        let get = client
            .oneshot(page_request(Method::GET, &hex32).body(Body::empty())?)
            .await?;
        assert_write_error(get, StatusCode::BAD_REQUEST, "invalid_page_id").await
    })
}

#[test]
fn a_missing_garbage_or_short_if_match_is_400_invalid_base_hash_a_shape_valid_non_matching_hash_is_not_400()
-> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let request =
            || page_request(Method::PUT, DEPLOY_GUIDE_ID).header(header::CONTENT_TYPE, markdown());
        let missing = client
            .clone()
            .oneshot(request().body(Body::from(original.clone()))?)
            .await?;
        assert_write_error(missing, StatusCode::BAD_REQUEST, "invalid_base_hash").await?;

        let base = CITATIONS.content_hash(&original);
        for tag in ["garbage", "\"sha256:short\"", base.as_str()] {
            let response = client
                .clone()
                .oneshot(
                    request()
                        .header(header::IF_MATCH, tag)
                        .body(Body::from(original.clone()))?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "If-Match {tag}");
        }

        // A correctly shaped tag reaches the drift check even when its hash is wrong.
        let wrong = format!("sha256:{}", "0".repeat(64));
        let drift = save(
            &client,
            DEPLOY_GUIDE_ID,
            &wrong,
            [original.as_slice(), b"z"].concat(),
        )
        .await?;
        assert_eq!(drift.status(), StatusCode::CONFLICT);
        Ok(())
    })
}

#[test]
fn an_over_cap_body_is_413_body_too_large_with_the_configured_max_bytes_nothing_written()
-> Result<(), BoxError> {
    oversized_put(|request, bytes| {
        request
            .header(header::CONTENT_TYPE, markdown())
            .header(header::CONTENT_LENGTH, bytes.len())
            .body(streamed_bytes(bytes))
    })
}

#[test]
fn an_over_cap_body_with_no_content_length_is_413_body_too_large_with_the_configured_max_bytes()
-> Result<(), BoxError> {
    oversized_put(|request, bytes| {
        // Without a length header or a size hint, the route learns the size by reading the body.
        request
            .header(header::CONTENT_TYPE, markdown())
            .body(streamed_bytes(bytes))
    })
}

#[test]
fn a_lying_content_length_under_the_cap_with_an_actual_over_cap_body_is_still_413_body_too_large()
-> Result<(), BoxError> {
    // The in-process request lets the advertised length and delivered bytes vary independently.
    oversized_put(|request, bytes| lying_length_content(request, bytes, 100))
}

fn streamed_bytes(bytes: Vec<u8>) -> Body {
    // Deliver multiple frames so the cap must count bytes across reads.
    Body::from_stream(FramedRead::new(io::Cursor::new(bytes), BytesCodec::new()))
}

fn oversized_put(
    request: impl FnOnce(request::Builder, Vec<u8>) -> Result<Request<Body>, http::Error>,
) -> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let base = CITATIONS.content_hash(&original);
        let cap = PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES;
        let bytes = vec![b'a'; usize::try_from(cap)? + 1];
        let put = page_request(Method::PUT, DEPLOY_GUIDE_ID).header(header::IF_MATCH, etag(&base));
        let response = client.oneshot(request(put, bytes)?).await?;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let body = decode_to_string(&to_bytes(response.into_body(), usize::MAX).await?);
        let error = &["error"];
        assert_eq!(
            primitive_content(body.as_bytes(), error, "code")?,
            "body_too_large"
        );
        let max_bytes = primitive_content(body.as_bytes(), error, "max_bytes")?;
        assert_eq!(to_long_or_null(&max_bytes), Some(cap));
        assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, original);
        Ok(())
    })
}

#[test]
fn a_put_without_text_markdown_is_415_unsupported_media_type() -> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let base = CITATIONS.content_hash(&original);
        let response = client
            .oneshot(
                page_request(Method::PUT, DEPLOY_GUIDE_ID)
                    .header(header::IF_MATCH, etag(&base))
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(Body::from(original))?,
            )
            .await?;
        assert_write_error(
            response,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
        )
        .await
    })
}

#[test]
fn anonymous_put_with_valid_input_is_401() -> Result<(), BoxError> {
    anonymous_put(
        "text/markdown",
        true,
        false,
        StatusCode::UNAUTHORIZED,
        "unauthorized",
    )
}

#[test]
fn anonymous_put_with_wrong_media_type_is_415_before_if_match() -> Result<(), BoxError> {
    anonymous_put(
        "application/octet-stream",
        false,
        true,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "unsupported_media_type",
    )
}

#[test]
fn put_and_preview_refuse_a_non_ascii_markdown_subtype() -> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
        let content_type = HeaderValue::from_bytes("text/mar\u{212A}down".as_bytes())?;
        let put = page_request(Method::PUT, DEPLOY_GUIDE_ID)
            .header(header::IF_MATCH, etag(&CITATIONS.content_hash(&original)));
        let preview = Request::post("/api/v1/preview");
        for request in [put, preview] {
            let request = request
                .header(header::CONTENT_TYPE, &content_type)
                .body(Body::from(original.clone()))?;
            let response = client.clone().oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
            assert_eq!(
                error_json(response).await?["code"],
                "unsupported_media_type"
            );
        }
        Ok(())
    })
}

#[test]
fn anonymous_put_with_malformed_if_match_is_400_before_body_cap() -> Result<(), BoxError> {
    anonymous_put(
        "text/markdown",
        false,
        true,
        StatusCode::BAD_REQUEST,
        "invalid_base_hash",
    )
}

#[test]
fn anonymous_put_with_an_oversized_body_is_413_before_authorization() -> Result<(), BoxError> {
    anonymous_put(
        "text/markdown",
        true,
        true,
        StatusCode::PAYLOAD_TOO_LARGE,
        "body_too_large",
    )
}

fn anonymous_put(
    media: &str,
    strong_tag: bool,
    over_cap: bool,
    status: StatusCode,
    code: &str,
) -> Result<(), BoxError> {
    let options = WriteRestOptions {
        enforced: true,
        ..WriteRestOptions::default()
    };
    let original_len = i64::try_from(fs::metadata(demo_docs().join(DEPLOY_GUIDE_PATH))?.len())?;
    write_rest_test(
        demo_docs(),
        seed_demo_bindings,
        options,
        |parts| rest_module_client(parts.with_write_body_cap(original_len)),
        async |client, harness| {
            let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
            let base = etag(&CITATIONS.content_hash(&original));
            let tag = if strong_tag {
                base
            } else {
                format!("W/{base}")
            };
            let mut bytes = original.clone();
            if over_cap {
                bytes.push(b'\n');
            }
            let request = page_request(Method::PUT, DEPLOY_GUIDE_ID)
                .header(header::CONTENT_TYPE, media)
                .header(header::IF_MATCH, tag)
                .body(Body::from_stream(Body::from(bytes).into_data_stream()))?;
            let response = client.oneshot(request).await?;
            assert_eq!(response.status(), status);
            let error = error_json(response).await?;
            assert_eq!(error["code"], code);
            if status == StatusCode::PAYLOAD_TOO_LARGE {
                assert_eq!(error["max_bytes"], original_len);
            }
            assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, original);
            Ok(())
        },
    )
}

#[test]
fn same_origin_cookie_put_without_host_uses_the_local_authority() -> Result<(), BoxError> {
    let options = WriteRestOptions {
        enforced: true,
        ..WriteRestOptions::default()
    };
    write_rest_test(
        demo_docs(),
        seed_demo_bindings,
        options,
        rest_module_client,
        async |client, harness| {
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 8765));
            let now = SystemClock.now();
            let user_id = "fixture-editor";
            harness.index.user_repository.insert(UserRow {
                id: user_id.into(),
                username: "editor".into(),
                password_hash: "unused by session authentication".into(),
                display_name: None,
                disabled: false,
                created_at: now,
                updated_at: now,
            })?;
            harness.index.role_repository.upsert(
                SessionService::BUILTIN_ISSUER,
                user_id,
                Role::Editor,
                now,
            )?;
            let session = SessionService::new(
                Arc::new(SessionTokenMinter::default()),
                Arc::new(TokenHasher),
                harness.index.session_repository.clone(),
                Arc::new(SystemClock),
            )
            .create(user_id)?;
            let original = harness.disk_bytes(DEPLOY_GUIDE_PATH)?;
            let base = CITATIONS.content_hash(&original);
            let edited = [original.as_slice(), b"\nsame-origin save.\n"].concat();
            for (origin, expected) in [
                ("http://127.0.0.1:8766", StatusCode::FORBIDDEN),
                ("http://127.0.0.1:8765", StatusCode::OK),
            ] {
                let request = put(DEPLOY_GUIDE_ID, &base)
                    .header(
                        header::COOKIE,
                        format!("{SESSION_COOKIE_NAME}={}", session.plaintext),
                    )
                    .header(CSRF_HEADER, encode_token_secret(&session.csrf_token))
                    .header(header::ORIGIN, origin)
                    .extension(LocalAuthority(address))
                    .body(Body::from(edited.clone()))?;
                assert!(!request.headers().contains_key(header::HOST));
                let response = client.clone().oneshot(request).await?;
                assert_eq!(response.status(), expected);
                if expected == StatusCode::FORBIDDEN {
                    assert_eq!(error_json(response).await?["code"], "cross_origin");
                    assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, original);
                }
            }
            assert_eq!(harness.disk_bytes(DEPLOY_GUIDE_PATH)?, edited);
            Ok(())
        },
    )
}
