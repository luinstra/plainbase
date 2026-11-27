//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/DiscussionRoutesTest.kt`.

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use std::{fmt, fs};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use http::{HeaderMap, Method, Request, StatusCode, header};
use hyper::server::conn::http1;
use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{ContentRead, TreePath};
use plainbase_domain::discussion::{
    BootTombstone, CollectionVisit, CommentId, DiscussionId, DiscussionIndex, DiscussionRows,
    DiscussionStore, EntriesRead, EntryListing, EntryName, EntryPath, EntryPut, EntryVersion,
    PageRef, RowUpdate, Stamp, StoreWrite, Tombstone,
};
use plainbase_domain::kt::Clock;
use plainbase_domain::page::IndexedPage;
use plainbase_domain::principal::{Human, Principal};
use plainbase_domain::repository::AuditRepository;
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName, RootedPageId, RootedPath};
use plainbase_domain::service::{
    AnchorMatches, ContentWriteMonitor, DiscussionFullReads, DiscussionIdProvider,
    DiscussionPageResolver, DiscussionReadMethod, DiscussionReads, DiscussionSyncState,
    DiscussionWriter, DiscussionWriterPorts, PolicyService, ProposalAuthorLabeler, RootStoreError,
    ServiceError, SyncedDiscussionIndex, UuidV7IdProvider,
};
use plainbase_fs::LocalDiscussionStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::{
    DiscussionReadProjection, GuardedDiscussionFacade, GuardedDiscussionFacadePorts,
};
use plainbase_http::{
    CSRF_HEADER, LocalAuthority, PrincipalExtraction, Resolved, Source,
    routes::{discussion_routes, with_discussion_route_matching},
    serve_http1,
};
use plainbase_store::discussion::{DiscussionDb, JdbcDiscussionRows};
use serde_json::Value;
use tempfile::TempDir;
use time::{Date, Month, OffsetDateTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

pub mod support;

use support::discussion_seed::seed_transport_discussion;
use support::rest::{BoxError, PrincipalOverride, fixed_principal, rest_client};
use support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, seed_page, test_root,
};

/// Wires the real discussion backend over the same roots and app database as the REST harness.
pub struct DiscussionHttpFixture<'a> {
    pub harness: &'a MultiRootRestHarness,
    pub facade: Arc<GuardedDiscussionFacade>,
    read_entries: Arc<[AtomicUsize; 4]>,
    index: Arc<SyncedDiscussionIndex>,
    rows: Arc<dyn DiscussionRows>,
    store: Arc<ObservedStore>,
    db: Arc<DiscussionDb>,
    _data_dir: TempDir,
}

impl fmt::Debug for DiscussionHttpFixture<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscussionHttpFixture")
            .finish_non_exhaustive()
    }
}

impl<'a> DiscussionHttpFixture<'a> {
    pub fn new(
        harness: &'a MultiRootRestHarness,
        root_path: &Path,
        enforced: bool,
    ) -> Result<Self, BoxError> {
        let data_dir = tempfile::Builder::new()
            .prefix("plainbase-c4-http")
            .tempdir()?;
        let db = Arc::new(DiscussionDb::new(&data_dir.path().join("discussions.db"))?);
        let rows: Arc<dyn DiscussionRows> = Arc::new(JdbcDiscussionRows::new(db.clone()));
        let registry = harness.registry();
        let roots: IndexMap<_, _> = registry
            .roots()
            .iter()
            .filter(|root| root.supports_discussions())
            .map(|root| {
                (
                    root.name.clone(),
                    root.local_path().unwrap_or(root_path).to_owned(),
                )
            })
            .collect();
        let sync = Arc::new(DiscussionSyncState::new(roots.keys().cloned()));
        let store = Arc::new(ObservedStore {
            local: LocalDiscussionStore::new(roots)?,
            calls: AtomicUsize::new(0),
            failed_listing: Mutex::new(None),
        });
        let full_reads = Arc::new(DiscussionFullReads::new(store.clone()));
        let index = Arc::new(SyncedDiscussionIndex::new(
            rows.clone(),
            store.clone(),
            full_reads.clone(),
            sync.clone(),
        ));
        let availability = harness.availability();
        let read_entries = Arc::new([const { AtomicUsize::new(0) }; 4]);
        let entries = read_entries.clone();
        let reads = Arc::new(
            DiscussionReads::new(
                rows.clone(),
                store.clone(),
                full_reads.clone(),
                sync.clone(),
                availability.clone(),
            )
            .with_entry_observer(move |method| {
                entries[method as usize].fetch_add(1, Ordering::Relaxed);
            }),
        );
        let stores = harness.stores();
        let builder = harness.builder();
        let app = harness.index();
        let absence = &app.absence;
        let (page_builder, page_stores, page_absence) =
            (builder.clone(), stores.clone(), absence.clone());
        let pages = move |root: &RootName, page: &PageRef| -> Result<ContentRead, ServiceError> {
            let snapshot = page_builder.current();
            let Some(indexed) = snapshot.page_at(&RootedPageId {
                root: root.clone(),
                id: page.page_id,
            }) else {
                return Ok(ContentRead::ConfirmedAbsent);
            };
            // A discussion's stored path can predate a move. The live rooted page chooses the bytes.
            let target = RootedPath {
                root: root.clone(),
                path: indexed.path.clone(),
            };
            Ok(page_absence.read(page_stores.get(root)?.as_ref(), &target)?)
        };
        let clock = Arc::new(FixedClock(
            Date::from_calendar_date(2026, Month::September, 28)?
                .with_hms(12, 0, 0)?
                .assume_utc(),
        ));
        let writer = Arc::new(DiscussionWriter::new(DiscussionWriterPorts {
            monitor: Arc::new(ContentWriteMonitor::default()),
            store: store.clone(),
            pages: Arc::new(pages),
            histories: Arc::new(|_| Arc::new(NoOpHistoryProvider)),
            index: index.clone(),
            ids: Arc::new(FixtureIds {
                discussion: AtomicU32::new(1),
                comment: AtomicU32::new(101),
            }),
            clock: clock.clone(),
        }));
        let (enabled, editable, object) = (registry.clone(), registry.clone(), registry.clone());
        let policy = PolicyService::new(
            app.role_repository.clone(),
            app.api_token_repository.clone(),
            harness.audit().clone(),
            Arc::new(UuidV7IdProvider),
            clock,
            enforced,
            move |root| {
                enabled
                    .by_name(root)
                    .is_some_and(|root| root.discussions_enabled)
            },
        )
        .with_editable_of(move |root| editable.by_name(root).is_some_and(|root| root.editable))
        .with_object_backend_of(move |root| {
            object
                .by_name(root)
                .is_some_and(|root| matches!(root.backend, RootBackend::Object { .. }))
        });
        let projection = DiscussionReadProjection::new(
            reads.clone(),
            Arc::new(DiscussionPageResolver::new(
                sync.clone(),
                availability.clone(),
                absence.clone(),
            )),
            Arc::new(AnchorMatches::new(
                rows.clone(),
                store.clone(),
                full_reads,
                sync,
            )),
            absence.clone(),
            stores.clone(),
        );
        let facade = Arc::new(GuardedDiscussionFacade::new(GuardedDiscussionFacadePorts {
            policy: Arc::new(policy),
            writer,
            reads: reads.clone(),
            registry: registry.clone(),
            availability: availability.clone(),
            resolver: app.resolver.clone(),
            absence: absence.clone(),
            index_builder: builder.clone(),
            stores,
            labeler: Arc::new(ProposalAuthorLabeler::new(
                app.api_token_repository.clone(),
                app.user_repository.clone(),
            )),
            projection: Arc::new(projection),
        }));
        Ok(Self {
            harness,
            facade,
            read_entries,
            index,
            rows,
            store,
            db,
            _data_dir: data_dir,
        })
    }

    pub fn store_calls(&self) -> usize {
        self.store.calls.load(Ordering::Relaxed)
    }

    pub fn set_failed_listing(&self, id: Option<DiscussionId>) {
        *self
            .store
            .failed_listing
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = id;
    }

    pub fn publish(&self, root: &RootName, id: &DiscussionId) -> Result<(), RootStoreError> {
        self.index
            .publish(root, id, true, &mut || self.store.read(root, id, None))
    }

    pub fn fail_facts(&self, root: &RootName, id: &DiscussionId) -> Result<(), BoxError> {
        let update = RowUpdate::Failed {
            reason: "private facts failure".to_owned(),
        };
        let applicable = (&update)
            .try_into()
            .map_err(|cause: &str| io::Error::other(cause.to_owned()))?;
        Ok(self
            .rows
            .writing(|writer| writer.apply(root, id, applicable, None, false))?)
    }

    /// Call after joining the request runtime. The database closes before the temp directory drops.
    pub fn close(self) -> Result<(), BoxError> {
        Ok(self.db.close()?)
    }
}

#[derive(Debug)]
struct ObservedStore {
    local: LocalDiscussionStore,
    calls: AtomicUsize,
    failed_listing: Mutex<Option<DiscussionId>>,
}

impl DiscussionStore for ObservedStore {
    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        let result = self.local.read(root, id, only)?;
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        let failed = self
            .failed_listing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            == Some(id);
        let result = if failed {
            EntryListing::Failed {
                cause: "private filesystem detail".to_owned(),
            }
        } else {
            self.local.list_entries(root, id)?
        };
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }

    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        let result = self.local.visit(root, visitor)?;
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(result)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        self.local.stamp(root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.local.sweep_boot_residue(root, now, min_age)
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.local.tombstone_bytes(root, tombstone)
    }

    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        // A known-entry read already has its membership check and is outside the observed reads.
        self.local.read_known_entry(root, id, name)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.create_files(root, id, puts)
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.replace(root, entry, version, bytes)
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.purge(root, entry, version)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.restore(root, tombstone)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.discard(root, tombstone)
    }
}

#[derive(Debug)]
struct FixedClock(OffsetDateTime);

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        self.0
    }
}

#[derive(Debug)]
struct FixtureIds {
    discussion: AtomicU32,
    comment: AtomicU32,
}

impl DiscussionIdProvider for FixtureIds {
    fn next_discussion(&self) -> DiscussionId {
        DiscussionId::require(&fixture_uuid(&self.discussion)).expect("fixed UUIDv7 format")
    }

    fn next_comment(&self) -> CommentId {
        CommentId::require(&fixture_uuid(&self.comment)).expect("fixed UUIDv7 format")
    }
}

fn fixture_uuid(counter: &AtomicU32) -> String {
    // Any u32 fits inside the fixed-width hex suffix of this canonical UUIDv7.
    let number = counter.fetch_add(1, Ordering::Relaxed);
    format!("01900000-0000-7000-8000-{number:012x}")
}

#[derive(Debug)]
pub struct DiscussionRouteCases {
    pub nested_values: [(&'static str, String); 2],
    pub comment_actions: [&'static str; 3],
}

type NestedValue<'a> = (&'a str, String, &'a str, &'a str);

pub fn discussion_route_cases() -> Result<DiscussionRouteCases, serde_json::Error> {
    let (depth, cases, comment_actions): (usize, [NestedValue<'_>; 2], [&str; 3]) =
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion_routes/cases.json"
        )))?;
    let nested_values = cases.map(|(kind, open, inner, close)| {
        (
            kind,
            format!("{}{inner}{}", open.repeat(depth), close.repeat(depth)),
        )
    });
    Ok(DiscussionRouteCases {
        nested_values,
        comment_actions,
    })
}

pub fn discussion_files(root: &Path) -> io::Result<IndexMap<PathBuf, String>> {
    let directory = root.join(".plainbase/discussions");
    let mut files = IndexMap::new();
    if directory.try_exists()? {
        snapshot_files(&directory, Path::new(""), &mut files)?;
    }
    Ok(files)
}

fn snapshot_files(
    directory: &Path,
    relative: &Path,
    files: &mut IndexMap<PathBuf, String>,
) -> io::Result<()> {
    let path = directory.join(relative);
    let kind = fs::symlink_metadata(&path)?.file_type();
    // Walk real directories only. A symlink to a regular file still passes the file filter.
    if kind.is_dir() {
        for entry in fs::read_dir(path)? {
            snapshot_files(directory, &relative.join(entry?.file_name()), files)?;
        }
    } else if kind.is_file()
        || (kind.is_symlink() && fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()))
    {
        files.insert(relative.to_owned(), STANDARD.encode(fs::read(path)?));
    }
    Ok(())
}

pub fn error_code(body: &[u8]) -> Result<String, BoxError> {
    let response: Value = serde_json::from_slice(body)?;
    Ok(primitive_content(
        response.pointer("/error/code"),
        "error.code",
    )?)
}

pub fn list_discussion_ids(body: &[u8]) -> Result<Vec<String>, BoxError> {
    let response: Value = serde_json::from_slice(body)?;
    let discussions = response
        .get("discussions")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "expected a discussions array")
        })?;
    discussions
        .iter()
        .map(|item| Ok(primitive_content(item.get("id"), "discussion id")?))
        .collect()
}

fn primitive_content(value: Option<&Value>, field: &str) -> io::Result<String> {
    match value {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(value @ (Value::Null | Value::Bool(_) | Value::Number(_))) => Ok(value.to_string()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected a JSON primitive for {field}"),
        )),
    }
}

fn with_discussion_routes(
    root: &Path,
    roots: Vec<Root>,
    enforced: bool,
    test: impl AsyncFnOnce(Router, &DiscussionHttpFixture<'_>) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_discussion_setup(
        root,
        roots,
        MultiRootRestOptions {
            enforced,
            extract: (!enforced)
                .then(|| Box::new(fixed_principal(Principal::Anonymous)) as PrincipalOverride),
            ..Default::default()
        },
        |_| Ok(()),
        async |router, discussion, ()| test(router, discussion).await,
    )
}

fn with_discussion_setup<T>(
    root: &Path,
    roots: Vec<Root>,
    options: MultiRootRestOptions,
    prepare: impl FnOnce(&MultiRootRestHarness) -> Result<T, BoxError>,
    test: impl AsyncFnOnce(Router, &DiscussionHttpFixture<'_>, T) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let mut harness = MultiRootRestHarness::new(roots)?;
    let enforced = options.enforced;
    // A setup failure stays primary, with the harness close failure attached instead of lost in Drop.
    let setup = catch_unwind(AssertUnwindSafe(|| -> Result<_, BoxError> {
        let parts = harness.boot(options)?;
        let prepared = prepare(&harness)?;
        let discussion = DiscussionHttpFixture::new(&harness, root, enforced)?;
        Ok((parts, prepared, discussion))
    }));
    let (parts, prepared, discussion) = match setup {
        Ok(Ok(ready)) => ready,
        Ok(Err(error)) => return finish_rest_fixture(Ok(Err(error)), [harness.close()]),
        Err(panic) => return finish_rest_fixture(Err(panic), [harness.close()]),
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let state = parts
            .with_discussions(Some(discussion.facade.clone()))
            .seal();
        let routes = discussion_routes(&state).with_state(state.clone());
        let router = rest_client(with_discussion_route_matching(routes, &state))?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(test(router, &discussion, prepared))
    }));
    // The router and its blocking work finish before either database closes, including on unwind.
    finish_rest_fixture(outcome, [discussion.close(), harness.close()])
}

fn example_fixture(
    prefix: &str,
    test: impl AsyncFnOnce(Router, &DiscussionHttpFixture<'_>, &Path) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let root = tempfile::Builder::new().prefix(prefix).tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    with_discussion_routes(
        root.path(),
        vec![configured],
        false,
        async |router, discussion| test(router, discussion, root.path()).await,
    )
}

fn indexed_page(
    discussion: &DiscussionHttpFixture<'_>,
    path: &str,
) -> Result<Arc<IndexedPage>, BoxError> {
    let path = RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require(path)?,
    };
    Ok(discussion.harness.builder().current().by_path()[&path].clone())
}

async fn request(
    router: &Router,
    method: Method,
    uri: &str,
    json_body: &str,
    expected: StatusCode,
) -> Result<Bytes, BoxError> {
    Ok(
        request_with_headers(router, method, uri, json_body, expected)
            .await?
            .1,
    )
}

async fn request_with_headers(
    router: &Router,
    method: Method,
    uri: &str,
    json_body: &str,
    expected: StatusCode,
) -> Result<(HeaderMap, Bytes), BoxError> {
    let mut request = Request::builder().method(method.clone()).uri(uri);
    if method == Method::POST {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::from(json_body.to_owned()))?)
        .await?;
    let (parts, body) = response.into_parts();
    let body = to_bytes(body, usize::MAX).await?;
    assert_eq!(
        parts.status,
        expected,
        "{method} {uri}: {}",
        String::from_utf8_lossy(&body)
    );
    Ok((parts.headers, body))
}

fn page_discussions_url(page: &IndexedPage) -> String {
    format!("/api/v1/pages/{}/discussions", page.id)
}

fn start_body(page: &IndexedPage, body_value: &str) -> String {
    format!(
        r#"{{"anchor":{{"kind":"page","content_hash":"{}"}},"body":{body_value}}}"#,
        page.content_hash,
    )
}

async fn start_discussion(
    router: &Router,
    uri: &str,
    page: &IndexedPage,
    comment: &str,
) -> Result<Value, BoxError> {
    let body = start_body(page, &serde_json::to_string(comment)?);
    let created = request(router, Method::POST, uri, &body, StatusCode::CREATED).await?;
    Ok(serde_json::from_slice(&created)?)
}

#[test]
fn read_only_plus_configured_false_preserves_http_topology_precedence_without_discussion_i_o()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-discussions-readonly-disabled-rest")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let mut configured = test_root("docs", root.path(), false, HistoryMode::Off)?;
    configured.discussions_enabled = false;
    let id = DiscussionId::require("01900000-0000-7000-8000-000000000099")?;
    let comment = CommentId::require("01900000-0000-7000-8000-000000000098")?;
    with_discussion_setup(
        root.path(),
        vec![configured],
        MultiRootRestOptions {
            extract: Some(Box::new(fixed_principal(Principal::Anonymous))),
            ..Default::default()
        },
        |harness| {
            let snapshot = harness.builder().current();
            let [page] = snapshot.pages() else {
                panic!("expected exactly one seeded page");
            };
            seed_transport_discussion(root.path(), page, id.clone(), comment.clone())?;
            Ok((page.clone(), discussion_files(root.path())?))
        },
        async |router, discussion, (page, before)| {
            let page_url = page_discussions_url(&page);
            let detail_url = format!("/api/v1/discussions/{id}?root=docs");
            for url in [
                "/api/v1/discussions?root=docs".to_owned(),
                format!("{page_url}?root=docs"),
                detail_url.clone(),
            ] {
                let body = request(&router, Method::GET, &url, "", StatusCode::OK).await?;
                let envelope: Value = serde_json::from_slice(&body)?;
                assert_eq!(envelope["reason"], "read_only_root");
                assert_eq!(
                    primitive_content(
                        envelope.get("discussions_available"),
                        "discussions_available"
                    )?,
                    "false"
                );
                assert_eq!(primitive_content(envelope.get("next"), "next")?, "null");
                if url == detail_url {
                    assert_eq!(
                        primitive_content(envelope.get("discussion"), "discussion")?,
                        "null"
                    );
                    assert_eq!(envelope["comments"], serde_json::json!([]));
                } else {
                    assert_eq!(envelope["discussions"], serde_json::json!([]));
                }
            }
            let quote = format!(
                r#"{{"kind":"quote","content_hash":"{}","selected_text":"Example"}}"#,
                page.content_hash,
            );
            let preview = request(
                &router,
                Method::POST,
                &format!("{page_url}/anchor-preview?root=docs"),
                &quote,
                StatusCode::FORBIDDEN,
            )
            .await?;
            assert_eq!(error_code(&preview)?, "root_not_editable");
            let audit = discussion.harness.audit();
            assert!(audit.recent(10)?.is_empty());
            let purge = request(
                &router,
                Method::POST,
                &format!("/api/v1/discussions/{id}/comments/{comment}/purge?root=docs"),
                "{}",
                StatusCode::FORBIDDEN,
            )
            .await?;
            assert_eq!(error_code(&purge)?, "root_not_editable");
            let decisions = audit.recent(10)?;
            assert_eq!(decisions.len(), 1);
            assert_eq!(decisions[0].decision, "denied");
            assert_eq!(discussion.store_calls(), 0);
            for method in [
                DiscussionReadMethod::Claim,
                DiscussionReadMethod::Detail,
                DiscussionReadMethod::RootDiscussions,
                DiscussionReadMethod::PageDiscussions,
            ] {
                assert_eq!(
                    discussion.read_entries[method as usize].load(Ordering::Relaxed),
                    0,
                    "unexpected entry into {method:?}"
                );
            }
            assert_eq!(discussion_files(root.path())?, before);
            Ok(())
        },
    )
}

#[test]
fn deep_arrays_return_invalid_request_body_before_audit_or_files() -> Result<(), BoxError> {
    let [arrays, _] = discussion_route_cases()?.nested_values;
    assert_eq!(arrays.0, "arrays");
    assert_deep_json_refusal(&arrays.1)
}

#[test]
fn deep_objects_return_invalid_request_body_before_audit_or_files() -> Result<(), BoxError> {
    let [_, objects] = discussion_route_cases()?.nested_values;
    assert_eq!(objects.0, "objects");
    assert_deep_json_refusal(&objects.1)
}

fn assert_deep_json_refusal(nested: &str) -> Result<(), BoxError> {
    example_fixture(
        "plainbase-c4-deep-json",
        async |router, discussion, root| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let body = start_body(&page, nested);
            assert!(body.len() < 524_288);
            let response = request(
                &router,
                Method::POST,
                &page_discussions_url(&page),
                &body,
                StatusCode::BAD_REQUEST,
            )
            .await?;
            assert_eq!(error_code(&response)?, "invalid_request_body");
            assert!(discussion.harness.audit().recent(10)?.is_empty());
            assert!(discussion_files(root)?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn json_delimiters_escapes_and_duplicate_body_fields_retain_the_final_string()
-> Result<(), BoxError> {
    example_fixture("plainbase-c4-json-string", async |router, discussion, _| {
        let page = indexed_page(discussion, "guide/example.md")?;
        let template = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion_routes/duplicate-body.json.in"
        ));
        assert_eq!(template.lines().count(), 1);
        let delimiters = "{}[]".repeat(100);
        // Build the wire body as text so both keys and the escaped bracket reach the parser.
        let body = template
            .trim_end_matches('\n')
            .replace("@CONTENT_HASH@", &page.content_hash)
            .replace("@DELIMITERS@", &delimiters);
        let started = request(
            &router,
            Method::POST,
            &page_discussions_url(&page),
            &body,
            StatusCode::CREATED,
        )
        .await?;
        let started: Value = serde_json::from_slice(&started)?;
        let id = primitive_content(started.get("id"), "id")?;
        let detail = request(
            &router,
            Method::GET,
            &format!("/api/v1/discussions/{id}?root=docs"),
            "",
            StatusCode::OK,
        )
        .await?;
        let detail: Value = serde_json::from_slice(&detail)?;
        let Some([comment]) = detail["comments"].as_array().map(Vec::as_slice) else {
            panic!("expected exactly one comment in {detail}");
        };
        assert_eq!(comment["markdown"], format!("{delimiters} \" \\ ["));
        assert_eq!(discussion.harness.audit().recent(10)?.len(), 1);
        Ok(())
    })
}

#[test]
fn page_path_id_wins_over_a_valid_query_id_for_list_and_start() -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-page-path")
        .tempdir()?;
    seed_page(root.path(), "guide/one.md", "One", "body.")?;
    seed_page(root.path(), "guide/two.md", "Two", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    with_discussion_routes(
        root.path(),
        vec![configured],
        false,
        async |router, discussion| {
            let first = indexed_page(discussion, "guide/one.md")?;
            let other = indexed_page(discussion, "guide/two.md")?;
            let first_url = page_discussions_url(&first);
            let other_url = page_discussions_url(&other);
            let conflicting_url = format!("{first_url}?id={}", other.id);
            let created = start_discussion(&router, &first_url, &first, "first").await?;
            let id = primitive_content(created.get("id"), "id")?;
            let list = request(&router, Method::GET, &conflicting_url, "", StatusCode::OK).await?;
            assert_eq!(list_discussion_ids(&list)?, [id]);
            let another = Request::post(conflicting_url.as_str())
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(start_body(&first, r#""second""#)))?;
            assert_eq!(
                router.clone().oneshot(another).await?.status(),
                StatusCode::CREATED
            );
            let list_body = async |url: &str| -> Result<Bytes, BoxError> {
                let response = router
                    .clone()
                    .oneshot(Request::get(url).body(Body::empty())?)
                    .await?;
                Ok(to_bytes(response.into_body(), usize::MAX).await?)
            };
            let first_list = list_body(&first_url).await?;
            assert_eq!(list_discussion_ids(&first_list)?.len(), 2);
            let other_list = list_body(&other_url).await?;
            assert!(list_discussion_ids(&other_list)?.is_empty());
            assert_eq!(
                discussion.harness.audit().recent(10)?[0].resource,
                format!("docs:{}/discussions", first.id),
            );
            Ok(())
        },
    )
}

#[test]
fn discussion_detail_path_id_wins_over_a_valid_query_id() -> Result<(), BoxError> {
    example_fixture("plainbase-c4-detail-path", async |router, discussion, _| {
        let page = indexed_page(discussion, "guide/example.md")?;
        let url = page_discussions_url(&page);
        let first = start_discussion(&router, &url, &page, "first").await?;
        let first = primitive_content(first.get("id"), "id")?;
        let other = start_discussion(&router, &url, &page, "other").await?;
        let other = primitive_content(other.get("id"), "id")?;
        let detail = request(
            &router,
            Method::GET,
            &format!("/api/v1/discussions/{first}?id={other}"),
            "",
            StatusCode::OK,
        )
        .await?;
        let detail: Value = serde_json::from_slice(&detail)?;
        assert_eq!(detail["discussion"]["id"], first);
        assert_eq!(discussion.harness.audit().recent(10)?.len(), 2);
        Ok(())
    })
}

#[test]
fn comment_edit_uses_the_path_comment_id_despite_a_valid_query_id() -> Result<(), BoxError> {
    let [edit, _, _] = discussion_route_cases()?.comment_actions;
    assert_eq!(edit, "edit");
    assert_comment_action_targets_path(edit, r#"{"body":"changed"}"#, "DISCUSS")
}

#[test]
fn comment_retract_uses_the_path_comment_id_despite_a_valid_query_id() -> Result<(), BoxError> {
    let [_, retract, _] = discussion_route_cases()?.comment_actions;
    assert_eq!(retract, "retract");
    assert_comment_action_targets_path(retract, "", "DISCUSS")
}

#[test]
fn comment_purge_uses_the_path_comment_id_despite_a_valid_query_id() -> Result<(), BoxError> {
    let [_, _, purge] = discussion_route_cases()?.comment_actions;
    assert_eq!(purge, "purge");
    assert_comment_action_targets_path(purge, "", "PURGE")
}

fn assert_comment_action_targets_path(
    action: &str,
    body: &str,
    audit_action: &str,
) -> Result<(), BoxError> {
    example_fixture(
        "plainbase-c4-comment-path",
        async |router, discussion, root| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let created =
                start_discussion(&router, &page_discussions_url(&page), &page, "first").await?;
            let id = primitive_content(created.get("id"), "id")?;
            let target = primitive_content(created.get("comment_id"), "comment_id")?;
            let comments_url = format!("/api/v1/discussions/{id}/comments");
            let added = request(
                &router,
                Method::POST,
                &comments_url,
                r#"{"body":"other"}"#,
                StatusCode::CREATED,
            )
            .await?;
            let added: Value = serde_json::from_slice(&added)?;
            let other = primitive_content(added.get("comment_id"), "comment_id")?;
            let comment_files = |comment: &str| -> io::Result<IndexMap<PathBuf, String>> {
                Ok(discussion_files(root)?
                    .into_iter()
                    // The fixture uses ASCII paths and canonical UUIDs as filename tokens.
                    .filter(|(path, _)| path.to_str().is_some_and(|path| path.contains(comment)))
                    .collect())
            };
            let target_bytes = comment_files(&target)?;
            let other_bytes = comment_files(&other)?;
            assert!(!target_bytes.is_empty());
            assert!(!other_bytes.is_empty());
            let response = request(
                &router,
                Method::POST,
                &format!("{comments_url}/{target}/{action}?commentId={other}"),
                body,
                StatusCode::OK,
            )
            .await?;
            let result: Value = serde_json::from_slice(&response)?;
            assert_eq!(result["id"], id);
            assert_eq!(result.get("comment_id"), Some(&Value::Null));
            assert_ne!(comment_files(&target)?, target_bytes);
            assert_eq!(comment_files(&other)?, other_bytes);
            let audit = discussion.harness.audit().recent(10)?;
            assert_eq!(audit.len(), 3);
            assert_eq!(
                audit[0].resource,
                format!("docs:discussion/{id}/comment/{target}")
            );
            assert_eq!(audit[0].action, audit_action);
            Ok(())
        },
    )
}

#[test]
fn discussion_path_id_wins_over_query_id_for_comment_and_malformed_paths_remain_invalid()
-> Result<(), BoxError> {
    example_fixture(
        "plainbase-c4-discussion-path",
        async |router, discussion, root| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let url = page_discussions_url(&page);
            let first = start_discussion(&router, &url, &page, "first").await?;
            let first = primitive_content(first.get("id"), "id")?;
            let other = start_discussion(&router, &url, &page, "other").await?;
            let other = primitive_content(other.get("id"), "id")?;
            let other_files = || -> io::Result<IndexMap<PathBuf, String>> {
                Ok(discussion_files(root)?
                    .into_iter()
                    .filter(|(path, _)| path.to_string_lossy().starts_with(other.as_str()))
                    .collect())
            };
            let other_bytes = other_files()?;
            assert!(!other_bytes.is_empty());
            let added = request(
                &router,
                Method::POST,
                &format!("/api/v1/discussions/{first}/comments?id={other}"),
                r#"{"body":"new"}"#,
                StatusCode::CREATED,
            )
            .await?;
            let added: Value = serde_json::from_slice(&added)?;
            assert_eq!(added["id"], first);
            let audit = discussion.harness.audit();
            assert_eq!(
                audit.recent(10)?[0].resource,
                format!("docs:discussion/{first}/comment")
            );
            assert_eq!(other_files()?, other_bytes);
            let before_invalid = discussion_files(root)?;
            let audit_count = audit.recent(10)?.len();
            let invalid = request(
                &router,
                Method::POST,
                &format!("/api/v1/discussions/not-a-uuid/resolve?id={first}"),
                "",
                StatusCode::BAD_REQUEST,
            )
            .await?;
            assert_eq!(error_code(&invalid)?, "invalid_request_body");
            assert_eq!(discussion_files(root)?, before_invalid);
            assert_eq!(audit.recent(10)?.len(), audit_count);
            Ok(())
        },
    )
}

#[test]
fn malformed_content_type_is_a_json_415_before_audit() -> Result<(), BoxError> {
    example_fixture("plainbase-c4-media", async |router, discussion, root| {
        let page = indexed_page(discussion, "guide/example.md")?;
        let template = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/discussion_routes/malformed-content-type.http"
        ));
        assert_eq!(template.lines().count(), 5);
        let head = template
            .replace("@URL@", &page_discussions_url(&page))
            .replace('\n', "\r\n");
        let wire = format!("{head}\r\n");
        // A raw HTTP/1 connection delivers a malformed media type without client-side parsing.
        let (mut client, server) = tokio::io::duplex(4096);
        let builder = http1::Builder::new();
        let connection = serve_http1(&builder, server, |request| {
            router.clone().oneshot(request.map(Body::new))
        });
        let response = tokio::time::timeout(Duration::from_secs(10), async {
            let (_, response) =
                tokio::try_join!(async { Ok::<(), BoxError>(connection.await?) }, async {
                    client.write_all(wire.as_bytes()).await?;
                    let mut response = String::new();
                    client.read_to_string(&mut response).await?;
                    Ok(response)
                },)?;
            Ok::<_, BoxError>(response)
        })
        .await??;
        assert!(
            response
                .lines()
                .next()
                .is_some_and(|line| line.contains(" 415 ")),
            "{response}"
        );
        assert!(
            response.contains(r#""code":"unsupported_media_type""#),
            "{response}"
        );
        assert!(discussion.harness.audit().recent(10)?.is_empty());
        assert!(discussion_files(root)?.is_empty());
        Ok(())
    })
}

#[test]
fn unknown_discussion_and_comment_targets_refuse_with_precise_codes_before_mutation()
-> Result<(), BoxError> {
    example_fixture("plainbase-c4-missing", async |router, discussion, root| {
        let page = indexed_page(discussion, "guide/example.md")?;
        let missing = "01900000-0000-7000-8000-000000000999";
        let absent_detail = request(
            &router,
            Method::GET,
            &format!("/api/v1/discussions/{missing}?root=docs"),
            "",
            StatusCode::NOT_FOUND,
        )
        .await?;
        assert_eq!(error_code(&absent_detail)?, "discussion_not_found");
        let absent_comment = request(
            &router,
            Method::POST,
            &format!("/api/v1/discussions/{missing}/comments?root=docs"),
            r#"{"body":"missing"}"#,
            StatusCode::NOT_FOUND,
        )
        .await?;
        assert_eq!(error_code(&absent_comment)?, "discussion_not_found");
        let url = format!("{}?root=docs", page_discussions_url(&page));
        let started = start_discussion(&router, &url, &page, "first").await?;
        let id = primitive_content(started.get("id"), "id")?;
        let before = discussion_files(root)?;
        let absent_edit = request(
            &router,
            Method::POST,
            &format!("/api/v1/discussions/{id}/comments/{missing}/edit?root=docs"),
            r#"{"body":"changed"}"#,
            StatusCode::NOT_FOUND,
        )
        .await?;
        assert_eq!(error_code(&absent_edit)?, "comment_not_found");
        let audit = discussion.harness.audit();
        let audit_count = audit.recent(10)?.len();
        let malformed_purge = request(
            &router,
            Method::POST,
            &format!("/api/v1/discussions/{id}/comments/malformed/purge?root=docs"),
            "",
            StatusCode::BAD_REQUEST,
        )
        .await?;
        assert_eq!(error_code(&malformed_purge)?, "invalid_request_body");
        assert_eq!(audit.recent(10)?.len(), audit_count);
        assert_eq!(discussion_files(root)?, before);
        Ok(())
    })
}

fn comment_attempt_bodies() -> Result<[String; 2], serde_json::Error> {
    let bodies: [Value; 2] = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/discussion_routes/comment_attempts.json"
    )))?;
    Ok(bodies.map(|body| body.to_string()))
}

#[test]
fn known_duplicate_discussion_ids_across_roots_are_ambiguous_until_pinned() -> Result<(), BoxError>
{
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-duplicate-docs")
        .tempdir()?;
    let other = tempfile::Builder::new()
        .prefix("plainbase-c4-duplicate-draft")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let roots = vec![
        test_root("docs", root.path(), true, HistoryMode::Off)?,
        test_root("draft", other.path(), true, HistoryMode::Off)?,
    ];
    let [no_target, _] = comment_attempt_bodies()?;
    with_discussion_routes(root.path(), roots, false, async |router, discussion| {
        let page = indexed_page(discussion, "guide/example.md")?;
        let start_url = format!("{}?root=docs", page_discussions_url(&page));
        let started = start_discussion(&router, &start_url, &page, "first").await?;
        let id = DiscussionId::require(&primitive_content(started.get("id"), "id")?)?;
        let directory = format!(".plainbase/discussions/{id}");
        let source = root.path().join(&directory);
        let target = other.path().join(&directory);
        fs::create_dir_all(&target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            let destination = target.join(entry.file_name());
            fs::copy(entry.path(), &destination)?;
            // The duplicate should carry the same file stamps as the original.
            fs::File::open(destination)?.set_times(
                fs::FileTimes::new()
                    .set_accessed(metadata.accessed()?)
                    .set_modified(metadata.modified()?),
            )?;
        }
        discussion.publish(&RootName::require("draft")?, &id)?;
        let before_docs = discussion_files(root.path())?;
        let before_draft = discussion_files(other.path())?;
        let detail_url = format!("/api/v1/discussions/{id}");
        let detail = request(&router, Method::GET, &detail_url, "", StatusCode::CONFLICT).await?;
        assert_eq!(error_code(&detail)?, "ambiguous_discussion_id");
        let comment = request(
            &router,
            Method::POST,
            &format!("{detail_url}/comments"),
            &no_target,
            StatusCode::CONFLICT,
        )
        .await?;
        assert_eq!(error_code(&comment)?, "ambiguous_discussion_id");
        assert_eq!(
            discussion.harness.audit().recent(10)?[0].resource,
            format!("discussion/{id}/comment"),
        );
        assert_eq!(discussion_files(root.path())?, before_docs);
        assert_eq!(discussion_files(other.path())?, before_draft);
        request(
            &router,
            Method::GET,
            &format!("{detail_url}?root=docs"),
            "",
            StatusCode::OK,
        )
        .await?;
        Ok(())
    })
}

#[test]
fn failed_detail_read_and_failed_indexed_facts_map_to_content_unreadable_with_a_short_retry()
-> Result<(), BoxError> {
    let [_, blocked] = comment_attempt_bodies()?;
    example_fixture(
        "plainbase-c4-failed-read",
        async |router, discussion, root| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let start_url = format!("{}?root=docs", page_discussions_url(&page));
            let started = start_discussion(&router, &start_url, &page, "first").await?;
            let id = DiscussionId::require(&primitive_content(started.get("id"), "id")?)?;
            let before = discussion_files(root)?;
            discussion.set_failed_listing(Some(id.clone()));
            let (headers, detail) = request_with_headers(
                &router,
                Method::GET,
                &format!("/api/v1/discussions/{id}?root=docs"),
                "",
                StatusCode::SERVICE_UNAVAILABLE,
            )
            .await?;
            assert_eq!(error_code(&detail)?, "content_unreadable");
            assert_eq!(headers[header::RETRY_AFTER], "30");
            discussion.set_failed_listing(None);
            discussion.fail_facts(&RootName::PRIMARY, &id)?;
            let (headers, comment) = request_with_headers(
                &router,
                Method::POST,
                &format!("/api/v1/discussions/{id}/comments?root=docs"),
                &blocked,
                StatusCode::SERVICE_UNAVAILABLE,
            )
            .await?;
            assert_eq!(error_code(&comment)?, "content_unreadable");
            assert_eq!(headers[header::RETRY_AFTER], "30");
            assert_eq!(
                discussion.harness.audit().recent(10)?[0].resource,
                format!("docs:discussion/{id}/comment"),
            );
            assert_eq!(discussion_files(root)?, before);
            Ok(())
        },
    )
}

#[test]
fn fixture_teardown_keeps_callback_failure_and_ordered_close_failures() {
    let closes = || {
        ["discussion close", "harness close"].map(|message| Err(io::Error::other(message).into()))
    };
    for (outcome, primary) in [
        (
            Ok(Err(io::Error::other("callback error").into())),
            "callback error",
        ),
        (
            Err(Box::new("callback panic") as Box<dyn std::any::Any + Send>),
            "REST fixture callback panicked: callback panic",
        ),
    ] {
        let failure = finish_rest_fixture::<()>(outcome, closes()).expect_err("fixture failed");
        assert_eq!(
            failure.source().map(ToString::to_string).as_deref(),
            Some(primary)
        );
        assert_eq!(
            failure.to_string(),
            format!(
                "{primary}\nSuppressed during REST fixture close: discussion close\nSuppressed during REST fixture close: harness close"
            ),
        );
    }
}

#[test]
fn same_origin_discussion_write_uses_local_authority_without_host() -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-discussion-local-authority")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    let csrf_token = b"fixture-csrf-token";
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 8080));
    with_discussion_setup(
        root.path(),
        vec![configured],
        MultiRootRestOptions {
            extract: Some(Box::new(move |_, _| {
                Ok(PrincipalExtraction::Resolved(Resolved {
                    principal: Principal::Human(Human {
                        issuer: "builtin".to_owned(),
                        external_id: "fixture-user".to_owned(),
                    }),
                    csrf_token: Some(csrf_token.to_vec()),
                    source: Some(Source::Cookie),
                }))
            })),
            ..Default::default()
        },
        |_| Ok(()),
        async |router, discussion, ()| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let request = Request::post(page_discussions_url(&page))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, format!("http://{address}"))
                .header(CSRF_HEADER, URL_SAFE_NO_PAD.encode(csrf_token))
                .extension(LocalAuthority(address))
                .body(Body::from(start_body(&page, r#""first""#)))?;
            let response = router.oneshot(request).await?;
            let (parts, body) = response.into_parts();
            let body = to_bytes(body, usize::MAX).await?;
            assert_eq!(
                parts.status,
                StatusCode::CREATED,
                "{}",
                String::from_utf8_lossy(&body)
            );
            Ok(())
        },
    )
}

#[test]
fn enforced_anonymous_discussion_write_returns_401() -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-discussion-anonymous-write")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    with_discussion_routes(
        root.path(),
        vec![configured],
        true,
        async |router, discussion| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let url = format!("{}?root=docs", page_discussions_url(&page));
            let response = request(
                &router,
                Method::POST,
                &url,
                &start_body(&page, r#""first""#),
                StatusCode::UNAUTHORIZED,
            )
            .await?;
            assert_eq!(error_code(&response)?, "unauthorized");
            let decisions = discussion.harness.audit().recent(10)?;
            assert_eq!(decisions.len(), 1);
            assert_eq!(decisions[0].decision, "denied");
            assert_eq!(
                decisions[0].resource,
                format!("docs:{}/discussions", page.id)
            );
            assert!(discussion_files(root.path())?.is_empty());
            Ok(())
        },
    )
}
