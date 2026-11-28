//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ObjectHybridRouteParityTest.kt`.
//!
//! Run the frozen local write contracts over the same REST harness with a real object store
//! backed by a fake bucket. Its starting bytes match the local fixture.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
    TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::kt::decode_to_string;
use plainbase_domain::page::PageId;
use plainbase_domain::principal::EditGrant;
use plainbase_domain::repository::{DirtyPageRepository, IdMapRepository, Supersession};
use plainbase_domain::root::{RootBinding, RootName, RootedPath};
use plainbase_domain::service::{CitationFactory, RootStoreError, WriteHistoryHook};
use plainbase_fs::LocalContentStore;
use plainbase_objectstore::{
    MirrorState, ObjectContentStore, ObjectContentStoreOptions, ObjectIo, ObjectStoreClient,
    PutCondition,
};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::{Map, Value};
use tower::ServiceExt;

use crate::support::ids::TestIdProvider;
use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use crate::support::rest::BoxError;
use crate::support::rest_auth::primitive_content;
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::finish_rest_fixture;
use crate::support::rest_write::{WriteRestHarness, WriteRestOptions};

#[path = "../../../plainbase-objectstore/tests/support/fake_object_store.rs"]
pub mod fake_object_store;
use fake_object_store::FakeObjectStore;

const CITATIONS: CitationFactory = CitationFactory;
const DEPLOY_GUIDE: &str = "guides/deploy-guide.md";
const DEPLOY_GUIDE_ID: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-route/deploy-guide-id.txt"
))
.trim_ascii_end();
const SLUG_CONFLICT_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/object-hybrid-route-parity/slug-conflict.md"
));

struct Inputs {
    written: String,
    edit_a: String,
    edit_b: String,
    first_durable: String,
    different_retry: String,
    unreadable: String,
    deferred: String,
    golden: String,
    create_requests: [String; 4],
}

static INPUTS: LazyLock<Inputs> = LazyLock::new(|| {
    let (
        [
            written,
            edit_a,
            edit_b,
            first_durable,
            different_retry,
            unreadable,
            deferred,
            golden,
        ],
        create_requests,
    ): ([String; 8], [String; 4]) = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/object-hybrid-route-parity/inputs.json"
    )))
    .expect("object hybrid fixture contains eight edit suffixes and four create requests");
    Inputs {
        written,
        edit_a,
        edit_b,
        first_durable,
        different_retry,
        unreadable,
        deferred,
        golden,
        create_requests,
    }
});

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

fn seed(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(DEPLOY_GUIDE)?,
        },
        PageId::require(DEPLOY_GUIDE_ID)?,
        false,
        &Supersession::none(),
    )?;
    Ok(())
}

fn etag(hash: &str) -> String {
    format!("\"{hash}\"")
}

async fn put(client: &Router, base: &str, bytes: Vec<u8>) -> Result<Response, BoxError> {
    let request = Request::put(format!("/api/v1/pages/{DEPLOY_GUIDE_ID}"))
        .header(header::IF_MATCH, etag(base))
        .header(header::CONTENT_TYPE, "text/markdown")
        .body(Body::from(bytes))?;
    Ok(request_watchdog(client.clone().oneshot(request), REQUEST_DEADLINE).await??)
}

async fn post(client: &Router, body: &'static str) -> Result<Response, BoxError> {
    let request = Request::post("/api/v1/pages")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))?;
    Ok(request_watchdog(client.clone().oneshot(request), REQUEST_DEADLINE).await??)
}

async fn body_text(response: Response) -> Result<String, BoxError> {
    let bytes =
        request_watchdog(to_bytes(response.into_body(), usize::MAX), REQUEST_DEADLINE).await??;
    Ok(decode_to_string(&bytes))
}

async fn assert_error_code(response: Response, code: &str) -> Result<(), BoxError> {
    assert_eq!(
        primitive_content(body_text(response).await?.as_bytes(), &["error"], "code")?,
        code
    );
    Ok(())
}

fn edit_test(
    block: impl AsyncFnOnce(Router, &WriteRestHarness, &FakeObjectStore) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    hybrid_test(demo_docs(), seed, WriteRestOptions::default(), None, block)
}

fn create_test(
    fixture: &Path,
    block: impl AsyncFnOnce(Router, &WriteRestHarness, &FakeObjectStore) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    hybrid_test(
        fixture,
        |_| Ok(()),
        WriteRestOptions {
            id_provider: Some(Arc::new(TestIdProvider::default())),
            ..WriteRestOptions::default()
        },
        None,
        block,
    )
}

fn hybrid_test(
    fixture: &Path,
    seed: impl FnOnce(&dyn IdMapRepository) -> Result<(), BoxError>,
    mut options: WriteRestOptions<'_>,
    cas_failure: Option<&'static str>,
    block: impl AsyncFnOnce(Router, &WriteRestHarness, &FakeObjectStore) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let state = tempfile::tempdir()?;
    let state_file = state.path().join("mirror-state.json");
    let bucket = Arc::new(FakeObjectStore::default());
    let fixture_bucket = bucket.clone();
    options.store_override = Some(Box::new(move |mirror| {
        hybrid_override(mirror, fixture_bucket, state_file, cas_failure)
    }));
    let (harness, parts) = WriteRestHarness::new(fixture, seed, options)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let client = rest_module_client(parts)?;
        runtime().block_on(block(client, &harness, &bucket))
    }));
    // Join the request runtime before closing the index and the mirror's private fixture tree.
    finish_rest_fixture(
        outcome,
        [harness.close(), state.close().map_err(Into::into)],
    )
}

#[test]
fn edit_written_200_content_hash_on_disk_identical_byte_identical_to_the_local_suite()
-> Result<(), BoxError> {
    edit_test(async |client, harness, _| {
        let original = harness.disk_bytes(DEPLOY_GUIDE)?;
        let edited = [original.as_slice(), INPUTS.written.as_bytes()].concat();
        let response = put(&client, &CITATIONS.content_hash(&original), edited.clone()).await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            primitive_content(body_text(response).await?.as_bytes(), &[], "content_hash")?,
            CITATIONS.content_hash(&edited)
        );
        assert_eq!(harness.disk_bytes(DEPLOY_GUIDE)?, edited);
        // A fully indexed write clears the recovery mark on either backend.
        assert!(harness.index.dirty_pages.all()?.is_empty());
        Ok(())
    })
}

#[test]
fn edit_conflict_a_stale_if_match_is_409_content_changed_with_current_byte_identical_to_the_local_suite()
-> Result<(), BoxError> {
    edit_test(async |client, harness, _| {
        let original = harness.disk_bytes(DEPLOY_GUIDE)?;
        let base = CITATIONS.content_hash(&original);
        let edit_a = [original.as_slice(), INPUTS.edit_a.as_bytes()].concat();
        assert_eq!(
            put(&client, &base, edit_a.clone()).await?.status(),
            StatusCode::OK
        );
        let edit_b = [original.as_slice(), INPUTS.edit_b.as_bytes()].concat();
        let response = put(&client, &base, edit_b).await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = body_text(response).await?;
        assert_eq!(
            primitive_content(body.as_bytes(), &["error"], "reason")?,
            "content_changed"
        );
        assert_eq!(
            primitive_content(body.as_bytes(), &["error"], "current_hash")?,
            CITATIONS.content_hash(&edit_a)
        );
        Ok(())
    })
}

#[test]
fn retry_honesty_composed_rest_object_backend_after_the_clients_own_write_is_durable_at_the_bucket_but_the_mirror_is_behind_the_post_q8b_state_a_stale_base_hash_retry_surfaces_a_409_whose_current_content_the_clients_own_durable_submission_not_the_stale_mirror_bytes()
-> Result<(), BoxError> {
    edit_test(async |client, harness, bucket| {
        let original = harness.disk_bytes(DEPLOY_GUIDE)?;
        let first_durable = [original.as_slice(), INPUTS.first_durable.as_bytes()].concat();
        // The store tests exercise the mirror failure itself. Inject its aftermath here: the
        // client could have received a 503 and needs the bucket's bytes to reconcile its edit.
        bucket.seed(DEPLOY_GUIDE, &first_durable);

        // A different retry with the original validator exposes the conflict. An identical
        // submission would succeed as a no-op and would skip the current-content response.
        let edited = [original.as_slice(), INPUTS.different_retry.as_bytes()].concat();
        let response = put(&client, &CITATIONS.content_hash(&original), edited).await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = body_text(response).await?;
        assert_eq!(
            primitive_content(body.as_bytes(), &["error"], "reason")?,
            "content_changed"
        );
        assert_eq!(
            primitive_content(body.as_bytes(), &["error"], "current_content")?,
            decode_to_string(&first_durable)
        );
        assert_eq!(
            primitive_content(body.as_bytes(), &["error"], "current_hash")?,
            CITATIONS.content_hash(&first_durable)
        );
        Ok(())
    })
}

#[test]
fn edit_deleted_the_object_is_gone_at_the_bucket_and_an_unproven_absence_is_503_the_local_parity()
-> Result<(), BoxError> {
    edit_test(async |client, harness, bucket| {
        let original = harness.disk_bytes(DEPLOY_GUIDE)?;
        // Removing only the mirror would let the bucket heal it. A wrong bucket or prefix can
        // also look empty, so a live binding needs a complete listing from the trusted bucket.
        fs::remove_file(harness.root().join(DEPLOY_GUIDE))?;
        bucket.delete(DEPLOY_GUIDE).await?;
        let response = put(&client, &CITATIONS.content_hash(&original), original).await?;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_error_code(response, "absence_unverified").await
    })
}

#[test]
fn edit_unreadable_a_cas_failing_store_is_503_content_unreadable_nothing_written_same_as_local()
-> Result<(), BoxError> {
    hybrid_test(
        demo_docs(),
        seed,
        WriteRestOptions::default(),
        Some("simulated hybrid outage"),
        async |client, harness, _| {
            let original = harness.disk_bytes(DEPLOY_GUIDE)?;
            let edited = [original.as_slice(), INPUTS.unreadable.as_bytes()].concat();
            let response = put(&client, &CITATIONS.content_hash(&original), edited).await?;
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            assert_error_code(response, "content_unreadable").await
        },
    )
}

#[test]
fn create_created_201_content_hash_etag_composed_frontmatter_on_disk_byte_identical_to_the_local_suite()
-> Result<(), BoxError> {
    create_test(demo_docs(), async |client, harness, _| {
        let response = post(&client, &INPUTS.create_requests[0]).await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        let tag = response.headers().get(header::ETAG).cloned();
        let hash = primitive_content(body_text(response).await?.as_bytes(), &[], "content_hash")?;
        assert_eq!(tag.ok_or("missing ETag")?, etag(&hash));
        let on_disk = harness.disk_bytes("guides/hybrid-page.md")?;
        assert_eq!(CITATIONS.content_hash(&on_disk), hash);
        // A fully indexed create clears the recovery mark on either backend.
        assert!(harness.index.dirty_pages.all()?.is_empty());
        Ok(())
    })
}

#[test]
fn create_already_exists_a_post_onto_an_existing_fixture_path_is_409_page_exists_no_clobber_same_as_local()
-> Result<(), BoxError> {
    create_test(demo_docs(), async |client, harness, _| {
        let before = harness.disk_bytes(DEPLOY_GUIDE)?;
        let response = post(&client, &INPUTS.create_requests[1]).await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_error_code(response, "page_exists").await?;
        assert_eq!(harness.disk_bytes(DEPLOY_GUIDE)?, before);
        Ok(())
    })
}

#[test]
fn create_invalid_location_a_traversal_folder_is_400_invalid_create_request_same_as_local()
-> Result<(), BoxError> {
    create_test(demo_docs(), async |client, _, _| {
        let response = post(&client, &INPUTS.create_requests[2]).await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_error_code(response, "invalid_create_request").await
    })
}

#[test]
fn create_slug_conflict_a_canonical_slug_collision_is_409_slug_conflict_writes_nothing_same_as_local()
-> Result<(), BoxError> {
    with_temp_tree(
        |tree| Ok(write_page(tree, "old.md", SLUG_CONFLICT_PAGE)?),
        |tree| {
            create_test(tree, async |client, harness, _| {
                let response = post(&client, &INPUTS.create_requests[3]).await?;
                assert_eq!(response.status(), StatusCode::CONFLICT);
                assert_error_code(response, "slug_conflict").await?;
                assert!(!harness.root().join("foo.md").exists());
                Ok(())
            })
        },
    )
}

#[test]
fn written_but_unindexed_a_post_write_hook_failure_is_200_with_warning_reindex_deferred_bytes_on_disk()
-> Result<(), BoxError> {
    hybrid_test(
        demo_docs(),
        seed,
        WriteRestOptions {
            history_hook: Some(Arc::new(ThrowingHook)),
            ..WriteRestOptions::default()
        },
        None,
        async |client, harness, _| {
            let original = harness.disk_bytes(DEPLOY_GUIDE)?;
            let edited = [original.as_slice(), INPUTS.deferred.as_bytes()].concat();
            let response = put(&client, &CITATIONS.content_hash(&original), edited.clone()).await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                primitive_content(body_text(response).await?.as_bytes(), &["warning"], "code")?,
                "reindex_deferred"
            );
            assert_eq!(harness.disk_bytes(DEPLOY_GUIDE)?, edited);
            // Reconciliation replays the retained write-ahead row using the hash of the edited bytes.
            let dirty = harness.index.dirty_pages.all()?;
            let [mark] = dirty.as_slice() else {
                return Err("expected exactly one dirty-page record".into());
            };
            assert_eq!(mark.expected_hash, CITATIONS.content_hash(&edited));
            Ok(())
        },
    )
}

#[test]
fn byte_exact_wire_golden_write_put_ok_shape_holds_identically_over_the_hybrid()
-> Result<(), BoxError> {
    edit_test(async |client, harness, _| {
        let original = harness.disk_bytes(DEPLOY_GUIDE)?;
        let edited = [original.as_slice(), INPUTS.golden.as_bytes()].concat();
        let response = put(&client, &CITATIONS.content_hash(&original), edited.clone()).await?;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_text(response).await?;
        let tree: Map<String, Value> = serde_json::from_str(&body)?;
        assert_eq!(
            tree.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            BTreeSet::from(["content_hash", "commit"])
        );
        assert_eq!(
            primitive_content(body.as_bytes(), &[], "content_hash")?,
            CITATIONS.content_hash(&edited)
        );
        assert_eq!(tree["commit"], Value::Null);
        Ok(())
    })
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
        Err(HistoryError::Other(io::Error::other("boom").into()))
    }
}

fn hybrid_override(
    mirror: LocalContentStore,
    bucket: Arc<FakeObjectStore>,
    state_file: PathBuf,
    cas_failure: Option<&'static str>,
) -> Result<Arc<dyn ContentStore>, BoxError> {
    // Any hydrate or poll must target the same tree the harness reads and writes.
    let probe = mirror.on_disk_target(&TreePath::require("pb-root-probe")?);
    let mirror_root = probe
        .parent()
        .ok_or("fixture mirror has no root directory")?;
    let io = Arc::new(ObjectIo::new()?);
    let real = ObjectContentStore::new(
        bucket.clone(),
        io.clone(),
        Arc::new(mirror),
        Arc::new(MirrorState::new(state_file)),
        ObjectContentStoreOptions::new(
            mirror_root.to_owned(),
            RootBinding::new("https://fake|bucket|"),
            String::new(),
            Duration::from_secs(3_600),
            Arc::new(|_| Ok(false)),
        ),
    )?;
    Ok(Arc::new(HybridStore {
        real,
        bucket,
        io,
        seeded: Mutex::new(false),
        cas_failure,
    }))
}

struct HybridStore {
    real: ObjectContentStore<FakeObjectStore>,
    bucket: Arc<FakeObjectStore>,
    io: Arc<ObjectIo>,
    seeded: Mutex<bool>,
    cas_failure: Option<&'static str>,
}

impl ContentStore for HybridStore {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.real.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        // The harness calls the override before copying the fixture. The first rebuild sees
        // the copied tree and seeds the bucket before any route uses it for CAS or creation.
        let mut seeded = self.seeded.lock().unwrap_or_else(PoisonError::into_inner);
        if !*seeded {
            *seeded = true;
            let mirror = self.real.mirror();
            for file in mirror.scan()?.files {
                if let Some(bytes) = mirror.read(&file.path)? {
                    let key = mirror.resolve_repo_relative_path(&file.path);
                    self.io
                        .run(
                            self.bucket
                                .put(&key, &bytes, PutCondition::None, None, None),
                        )
                        .map_err(|error| RootStoreError::Other(error.into()))?;
                }
            }
        }
        self.real.scan()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.real.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.real.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.real.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.real.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.real.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        Ok(match self.cas_failure {
            Some(cause) => CasResult::unreadable(cause),
            None => self
                .real
                .compare_and_swap_write(path, base_hash, bytes, hasher),
        })
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        Ok(self.real.create_exclusive(path, bytes, hasher))
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        Ok(self.real.write_asset_exclusive(grant, path, bytes, hasher))
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        ContentStore::watch(&self.real, callbacks)
    }
}
