//! Discussion HTTP routes exercise authorization, list and detail reads, and the discussion write lifecycle.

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
use plainbase_domain::compat::Clock;
use plainbase_domain::content::{ContentRead, TreePath};
use plainbase_domain::discussion::{
    BootTombstone, CollectionVisit, CommentId, DiscussionId, DiscussionIndex, DiscussionRows,
    DiscussionStore, EntriesRead, EntryListing, EntryName, EntryPath, EntryPut, EntryVersion,
    IdentityDigest, PageRef, RowUpdate, Stamp, StoreWrite, Tombstone,
};
use plainbase_domain::page::IndexedPage;
use plainbase_domain::principal::{Agent, Human, Principal, SubjectKey};
use plainbase_domain::repository::{AgentMode, AuditRepository, Role, RoleRepository};
use plainbase_domain::root::{
    HistoryMode, Root, RootBackend, RootName, RootedPageId, RootedPath, UnavailableCause,
};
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
    CSRF_HEADER, LocalAuthority, PrincipalExtraction, Resolved, Source, serve_http1,
};
use plainbase_store::discussion::{DiscussionDb, SqliteDiscussionRows};
use serde_json::Value;
use tempfile::TempDir;
use time::{Date, Month, OffsetDateTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

pub mod support;

use support::discussion_seed::seed_transport_discussion;
use support::golden::RestGolden;
use support::rest::{BoxError, PrincipalOverride, fixed_principal};
use support::rest_module::rest_module_client;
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
        let rows: Arc<dyn DiscussionRows> = Arc::new(SqliteDiscussionRows::new(db.clone()));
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
        None,
        |_| Ok(()),
        async |router, discussion, ()| test(router, discussion).await,
    )
}

fn with_discussion_setup<T>(
    root: &Path,
    roots: Vec<Root>,
    options: MultiRootRestOptions,
    write_body_cap: Option<i64>,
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
        let parts = parts.with_discussions(Some(discussion.facade.clone()));
        let parts = match write_body_cap {
            Some(cap) => parts.with_write_body_cap(cap),
            None => parts,
        };
        let router = rest_module_client(parts)?;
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
    send_request(
        router,
        method.clone(),
        uri,
        (method == Method::POST).then_some("application/json"),
        Body::from(json_body.to_owned()),
        expected,
    )
    .await
}

async fn send_request(
    router: &Router,
    method: Method,
    uri: &str,
    content_type: Option<&str>,
    body: Body,
    expected: StatusCode,
) -> Result<(HeaderMap, Bytes), BoxError> {
    let mut request = Request::builder().method(method.clone()).uri(uri);
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    let response = router.clone().oneshot(request.body(body)?).await?;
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

async fn post(
    router: &Router,
    uri: &str,
    json_body: &str,
    expected: StatusCode,
) -> Result<Bytes, BoxError> {
    request(router, Method::POST, uri, json_body, expected).await
}

fn switchable_extraction(
    enforced: bool,
    principal: Principal,
) -> (MultiRootRestOptions, Arc<Mutex<PrincipalExtraction>>) {
    let active = Arc::new(Mutex::new(PrincipalExtraction::Resolved(
        Resolved::without_source(principal),
    )));
    let extraction = active.clone();
    let options = MultiRootRestOptions {
        enforced,
        extract: Some(Box::new(move |_, _| Ok(extraction.lock().unwrap().clone()))),
        ..Default::default()
    };
    (options, active)
}

fn fixture_text(template: &str, substitutions: &[(&str, &str)]) -> String {
    // Every substitution is a canonical ID or digest, which needs no JSON escaping.
    let mut text = template.to_owned();
    for (key, value) in substitutions {
        text = text.replace(&format!("{{{{{key}}}}}"), value);
    }
    text
}

fn assert_golden(
    body: &[u8],
    golden: &str,
    substitutions: &[(&str, &str)],
) -> Result<(), BoxError> {
    let actual: Value = serde_json::from_slice(body)?;
    let expected: Value = serde_json::from_str(&fixture_text(golden, substitutions))?;
    assert_eq!(actual, expected);
    Ok(())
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
        None,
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
fn disabled_rest_reads_preview_and_eight_writes_preserve_files_and_the_missing_id_audit_gate()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-discussions-disabled-rest")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let mut configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    configured.discussions_enabled = false;
    let id = DiscussionId::require("01900000-0000-7000-8000-000000000099")?;
    let comment = CommentId::require("01900000-0000-7000-8000-000000000098")?;
    let (options, active) = switchable_extraction(false, Principal::Anonymous);
    with_discussion_setup(
        root.path(),
        vec![configured],
        options,
        None,
        |harness| {
            let snapshot = harness.builder().current();
            let [page] = snapshot.pages() else {
                panic!("expected exactly one seeded page");
            };
            seed_transport_discussion(root.path(), page, id.clone(), comment.clone())?;
            Ok((page.clone(), discussion_files(root.path())?))
        },
        async |router, discussion, (page, before)| {
            let base = page_discussions_url(&page);
            let detail = format!("/api/v1/discussions/{id}");
            for url in [
                "/api/v1/discussions?root=docs".to_owned(),
                format!("{base}?root=docs"),
                format!("{detail}?root=docs"),
            ] {
                let body = request(&router, Method::GET, &url, "", StatusCode::OK).await?;
                let body = std::str::from_utf8(&body)?;
                assert!(body.contains("disabled_by_config"), "{url}: {body}");
                assert!(!body.contains("Preserved comment"), "{url}: {body}");
            }
            request(&router, Method::GET, &detail, "", StatusCode::NOT_FOUND).await?;
            let quote = format!(
                r#"{{"kind":"quote","content_hash":"{}","selected_text":"Example"}}"#,
                page.content_hash,
            );
            let preview = post(
                &router,
                &format!("{base}/anchor-preview?root=docs"),
                &quote,
                StatusCode::FORBIDDEN,
            )
            .await?;
            assert_eq!(error_code(&preview)?, "discussions_disabled");
            let audit = discussion.harness.audit();
            assert!(audit.recent(100)?.is_empty());

            let writes: [(String, String); 8] = serde_json::from_str(&fixture_text(
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/discussion_routes/disabled-writes.json"
                )),
                &[
                    ("page_id", &page.id.to_string()),
                    ("discussion_id", &id.to_string()),
                    ("comment_id", &comment.to_string()),
                    ("content_hash", &page.content_hash),
                ],
            ))?;
            for (index, (path, body)) in writes.iter().enumerate() {
                let response = post(
                    &router,
                    &format!("/api/v1{path}?root=docs"),
                    body,
                    StatusCode::FORBIDDEN,
                )
                .await?;
                assert_eq!(error_code(&response)?, "discussions_disabled");
                assert_eq!(audit.recent(100)?.len(), index + 1);
                assert_eq!(audit.recent(1)?[0].decision, "denied");
            }
            for (path, body) in &writes[1..] {
                let response = post(
                    &router,
                    &format!("/api/v1{path}"),
                    body,
                    StatusCode::NOT_FOUND,
                )
                .await?;
                assert_eq!(error_code(&response)?, "discussion_not_found");
                let rows = audit.recent(1)?;
                assert_eq!(rows[0].decision, "allowed");
                assert!(!rows[0].resource.starts_with("docs:"));
            }
            let token =
                discussion
                    .harness
                    .index()
                    .api_tokens
                    .mint("read", AgentMode::ReadOnly, None)?;
            *active.lock().unwrap() =
                PrincipalExtraction::Resolved(Resolved::without_source(Principal::Agent(Agent {
                    token_id: token.id,
                })));
            for (path, body) in &writes[1..] {
                post(
                    &router,
                    &format!("/api/v1{path}"),
                    body,
                    StatusCode::FORBIDDEN,
                )
                .await?;
                assert_eq!(audit.recent(1)?[0].decision, "denied");
            }
            assert_eq!(discussion.store_calls(), 0);
            assert_eq!(discussion_files(root.path())?, before);
            Ok(())
        },
    )
}

#[test]
fn resolved_discussion_rejects_a_new_comment_but_permits_the_authors_edit_and_retract()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-resolved")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    let alice = Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: "alice".to_owned(),
    });
    let (options, active) = switchable_extraction(true, alice.clone());
    with_discussion_setup(
        root.path(),
        vec![configured],
        options,
        None,
        |harness| {
            let index = harness.index();
            let token = index
                .api_tokens
                .mint("proposer", AgentMode::Propose, None)?;
            index.role_repository.upsert(
                "builtin",
                "alice",
                Role::Viewer,
                OffsetDateTime::now_utc(),
            )?;
            Ok(Principal::Agent(Agent { token_id: token.id }))
        },
        async |router, discussion, proposer| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let base = format!("{}?root=docs", page_discussions_url(&page));
            let started = start_discussion(&router, &base, &page, "first").await?;
            let id = primitive_content(started.get("id"), "id")?;
            let comment_id = primitive_content(started.get("comment_id"), "comment_id")?;
            let thread = format!("/api/v1/discussions/{id}");

            *active.lock().unwrap() =
                PrincipalExtraction::Resolved(Resolved::without_source(proposer));
            post(
                &router,
                &format!("{thread}/resolve?root=docs"),
                "",
                StatusCode::OK,
            )
            .await?;
            *active.lock().unwrap() =
                PrincipalExtraction::Resolved(Resolved::without_source(alice));
            let refused = post(
                &router,
                &format!("{thread}/comments?root=docs"),
                r#"{"body":"later"}"#,
                StatusCode::CONFLICT,
            )
            .await?;
            assert_eq!(error_code(&refused)?, "discussion_resolved");
            let comment = format!("{thread}/comments/{comment_id}");
            post(
                &router,
                &format!("{comment}/edit?root=docs"),
                r#"{"body":"edited"}"#,
                StatusCode::OK,
            )
            .await?;
            post(
                &router,
                &format!("{comment}/retract?root=docs"),
                "",
                StatusCode::OK,
            )
            .await?;

            let audits = discussion.harness.audit().recent(10)?;
            assert_eq!(audits.len(), 5);
            let comment_resource = format!("docs:discussion/{id}/comment/{comment_id}");
            // Preserve the audit repository's newest-first order, including the allowed conflict.
            assert_eq!(
                audits.iter().map(|row| &row.resource).collect::<Vec<_>>(),
                [
                    &comment_resource,
                    &comment_resource,
                    &format!("docs:discussion/{id}/comment"),
                    &format!("docs:discussion/{id}"),
                    &format!("docs:{}/discussions", page.id),
                ],
            );
            assert!(audits.iter().all(|row| row.decision == "allowed"));
            Ok(())
        },
    )
}

#[test]
fn real_http_writes_publish_immediately_and_preserve_mutation_nulls() -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-routes")
        .tempdir()?;
    seed_page(
        root.path(),
        "guide/example.md",
        "Example",
        "A target sentence.",
    )?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    with_discussion_routes(
        root.path(),
        vec![configured],
        false,
        async |router, discussion| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let base = page_discussions_url(&page);
            // Send the duplicate keys as written so the parser has to retain the final body.
            let start = start_body(&page, r#""old","body":"first""#);
            let started = post(&router, &base, &start, StatusCode::CREATED).await?;
            let mutation: Value = serde_json::from_slice(&started)?;
            let id = primitive_content(mutation.get("id"), "id")?;
            let starter = primitive_content(mutation.get("comment_id"), "comment_id")?;
            assert_eq!(starter.encode_utf16().count(), 36);
            assert_eq!(mutation.get("commit"), Some(&Value::Null));
            assert_golden(
                &started,
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/discussion_routes/discussion-mutation.json"
                )),
                &[("discussion_id", &id), ("comment_id", &starter)],
            )?;

            let list = request(&router, Method::GET, &base, "", StatusCode::OK).await?;
            let content_hash = RestGolden::content_hash_of(&root.path().join("guide/example.md"))?;
            assert_eq!(content_hash, page.content_hash);
            let page_id = page.id.to_string();
            let author_key = IdentityDigest::of(&SubjectKey::of(&Principal::Anonymous)?)?;
            let substitutions = [
                ("discussion_id", id.as_str()),
                ("comment_id", starter.as_str()),
                ("page_id", page_id.as_str()),
                ("content_hash", content_hash.as_str()),
                ("author_key", author_key.as_str()),
            ];
            let list_golden = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/discussion_routes/discussion-list-page.json"
            ));
            assert_golden(&list, list_golden, &substitutions)?;
            let root_list = request(
                &router,
                Method::GET,
                "/api/v1/discussions?root=docs",
                "",
                StatusCode::OK,
            )
            .await?;
            assert_golden(&root_list, list_golden, &substitutions)?;

            let thread = format!("/api/v1/discussions/{id}");
            let detail = request(
                &router,
                Method::GET,
                &format!("{thread}?limit=1"),
                "",
                StatusCode::OK,
            )
            .await?;
            assert_golden(
                &detail,
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/discussion_routes/discussion-detail-page.json"
                )),
                &substitutions,
            )?;
            let first: Value = serde_json::from_slice(&detail)?;
            let comments = first["comments"].as_array().expect("comments array");
            assert_eq!(comments.len(), 1);
            assert_eq!(comments[0]["markdown"], "first");

            let reply = post(
                &router,
                &format!("{thread}/comments"),
                r#"{"body":"second"}"#,
                StatusCode::CREATED,
            )
            .await?;
            let reply: Value = serde_json::from_slice(&reply)?;
            let comment_id = primitive_content(reply.get("comment_id"), "comment_id")?;
            let comment = format!("{thread}/comments/{comment_id}");
            let edit = post(
                &router,
                &format!("{comment}/edit"),
                r#"{"body":"changed"}"#,
                StatusCode::OK,
            )
            .await?;
            let edited: Value = serde_json::from_slice(&edit)?;
            assert_eq!(edited.get("comment_id"), Some(&Value::Null));
            for (url, body) in [
                (format!("{comment}/retract"), ""),
                (format!("{comment}/purge"), "{}"),
                (format!("{thread}/resolve"), ""),
                (format!("{thread}/reopen"), "{}"),
            ] {
                post(&router, &url, body, StatusCode::OK).await?;
            }

            let quote = format!(
                r#"{{"kind":"quote","content_hash":"{}","selected_text":"A target sentence."}}"#,
                page.content_hash,
            );
            let preview = post(
                &router,
                &format!("{base}/anchor-preview"),
                &quote,
                StatusCode::OK,
            )
            .await?;
            assert_golden(
                &preview,
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/discussion_routes/discussion-preview.json"
                )),
                &substitutions,
            )?;
            let quoted = post(
                &router,
                &base,
                &format!(r#"{{"anchor":{quote},"body":"quote thread"}}"#),
                StatusCode::CREATED,
            )
            .await?;
            let quoted: Value = serde_json::from_slice(&quoted)?;
            let quote_id = primitive_content(quoted.get("id"), "id")?;
            let reattach = format!(r#"{{"anchor":{quote}}}"#);
            post(
                &router,
                &format!("/api/v1/discussions/{quote_id}/reattach"),
                &reattach,
                StatusCode::OK,
            )
            .await?;
            post(
                &router,
                &format!("{thread}/reattach"),
                &reattach,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await?;
            request(
                &router,
                Method::GET,
                "/api/v1/discussions?root=docs&state=page_level",
                "",
                StatusCode::OK,
            )
            .await?;
            let rows = discussion.harness.audit().recent(50)?;
            assert_eq!(rows.iter().filter(|row| row.action == "DISCUSS").count(), 9);
            assert_eq!(rows.iter().filter(|row| row.action == "PURGE").count(), 1);
            Ok(())
        },
    )
}

#[test]
fn body_cap_and_malformed_json_stop_before_the_audited_facade() -> Result<(), BoxError> {
    example_fixture("plainbase-c4-preflight", async |router, discussion, _| {
        let page = indexed_page(discussion, "guide/example.md")?;
        let base = page_discussions_url(&page);
        // The body cap is evaluated before the malformed root pin.
        post(
            &router,
            &format!("{base}?root=bad+root"),
            &"x".repeat(524_289),
            StatusCode::PAYLOAD_TOO_LARGE,
        )
        .await?;
        post(&router, &base, "{", StatusCode::BAD_REQUEST).await?;
        let audit = discussion.harness.audit();
        assert_eq!(
            audit
                .recent(50)?
                .iter()
                .filter(|row| row.action == "DISCUSS")
                .count(),
            0
        );

        let unregistered = post(
            &router,
            &format!("{base}?root=other"),
            &start_body(&page, r#""hello""#),
            StatusCode::BAD_REQUEST,
        )
        .await?;
        assert_golden(
            &unregistered,
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/discussion_routes/discussion-invalid-root.json"
            )),
            &[],
        )?;
        let rows: Vec<_> = audit
            .recent(50)?
            .into_iter()
            .filter(|row| row.action == "DISCUSS")
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].resource, format!("{}/discussions", page.id));
        assert_eq!(rows[0].decision, "allowed");
        Ok(())
    })
}

#[test]
fn post_extraction_and_preflight_refuse_before_gate_or_file_access() -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-preflight-matrix")
        .tempdir()?;
    seed_page(
        root.path(),
        "guide/example.md",
        "Example",
        "A target sentence.",
    )?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    let viewer = Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: "viewer".to_owned(),
    });
    let (options, extraction) = switchable_extraction(true, viewer.clone());
    with_discussion_setup(
        root.path(),
        vec![configured],
        options,
        None,
        |harness| {
            harness.index().role_repository.upsert(
                "builtin",
                "viewer",
                Role::Viewer,
                OffsetDateTime::now_utc(),
            )?;
            Ok(())
        },
        async |router, discussion, ()| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let base = page_discussions_url(&page);
            let valid = start_body(&page, r#""hello""#);
            *extraction.lock().unwrap() = PrincipalExtraction::InsecureTransportRefused;
            send_request(
                &router,
                Method::POST,
                &format!("{base}?root=bad+root"),
                Some("text/plain"),
                Body::from("not json"),
                StatusCode::MISDIRECTED_REQUEST,
            )
            .await?;
            *extraction.lock().unwrap() = PrincipalExtraction::Resolved(Resolved {
                principal: viewer.clone(),
                csrf_token: Some(vec![7; 32]),
                source: Some(Source::Cookie),
            });
            let (_, csrf) = send_request(
                &router,
                Method::POST,
                &base,
                Some("text/plain"),
                Body::from("not json"),
                StatusCode::FORBIDDEN,
            )
            .await?;
            assert_eq!(error_code(&csrf)?, "csrf_failed");
            *extraction.lock().unwrap() =
                PrincipalExtraction::Resolved(Resolved::without_source(viewer));
            // Send the string body as text/plain to exercise the unsupported-media-type response.
            let (_, media) = send_request(
                &router,
                Method::POST,
                &base,
                Some("text/plain; charset=UTF-8"),
                Body::from(valid.clone()),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
            )
            .await?;
            assert_eq!(error_code(&media)?, "unsupported_media_type");

            // Keep the malformed bodies as text so the route sees the escaped lone surrogate.
            let invalid_cases: [(String, String); 4] = serde_json::from_str(&fixture_text(
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/discussion_routes/invalid-request-bodies.json"
                )),
                &[("content_hash", &page.content_hash)],
            ))?;
            for (body, expected) in invalid_cases {
                let response = post(&router, &base, &body, StatusCode::BAD_REQUEST).await?;
                assert_eq!(error_code(&response)?, expected);
            }
            let (_, invalid_bytes) = send_request(
                &router,
                Method::POST,
                &base,
                Some("application/json"),
                Body::from(&[0xC3, 0x28][..]),
                StatusCode::BAD_REQUEST,
            )
            .await?;
            assert_eq!(error_code(&invalid_bytes)?, "invalid_utf8");
            let quote = format!(
                r#"{{"kind":"quote","content_hash":"{}","selected_text":"{}"}}"#,
                page.content_hash,
                "q".repeat(16_385),
            );
            let selection = post(
                &router,
                &format!("{base}/anchor-preview"),
                &quote,
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await?;
            assert_eq!(error_code(&selection)?, "anchor_too_large");
            let comment = post(
                &router,
                &base,
                &valid.replace("hello", &"q".repeat(65_537)),
                StatusCode::UNPROCESSABLE_ENTITY,
            )
            .await?;
            assert_eq!(error_code(&comment)?, "comment_too_large");
            let oversized = post(
                &router,
                &format!("{base}?root=bad+root"),
                &"x".repeat(524_289),
                StatusCode::PAYLOAD_TOO_LARGE,
            )
            .await?;
            assert_eq!(error_code(&oversized)?, "body_too_large");
            assert!(discussion.harness.audit().recent(100)?.is_empty());
            assert!(discussion_files(root.path())?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn read_only_topology_returns_unavailable_reads_without_consulting_discussion_files()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-readonly")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), false, HistoryMode::Off)?;
    with_discussion_routes(
        root.path(),
        vec![configured],
        false,
        async |router, discussion| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let base = page_discussions_url(&page);
            for url in [
                base.clone(),
                format!("{base}?root=docs"),
                "/api/v1/discussions?root=docs".to_owned(),
            ] {
                let body = request(&router, Method::GET, &url, "", StatusCode::OK).await?;
                let envelope: Value = serde_json::from_slice(&body)?;
                assert_eq!(
                    primitive_content(
                        envelope.get("discussions_available"),
                        "discussions_available"
                    )?,
                    "false"
                );
                assert_eq!(envelope["reason"], "read_only_root");
            }
            let detail = request(
                &router,
                Method::GET,
                "/api/v1/discussions/01900000-0000-7000-8000-000000000001?root=docs",
                "",
                StatusCode::OK,
            )
            .await?;
            let detail: Value = serde_json::from_slice(&detail)?;
            assert_eq!(
                primitive_content(detail.get("discussions_available"), "discussions_available")?,
                "false"
            );
            let quote = format!(
                r#"{{"kind":"quote","content_hash":"{}","selected_text":"body."}}"#,
                page.content_hash
            );
            post(
                &router,
                &format!("{base}/anchor-preview"),
                &quote,
                StatusCode::FORBIDDEN,
            )
            .await?;
            post(
                &router,
                &base,
                &start_body(&page, r#""hello""#),
                StatusCode::FORBIDDEN,
            )
            .await?;
            assert_eq!(discussion.store_calls(), 0);
            let rows = discussion.harness.audit().recent(100)?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].decision, "denied");
            assert_eq!(rows[0].resource, format!("docs:{}/discussions", page.id));
            Ok(())
        },
    )
}

#[test]
fn revoked_and_expired_bearer_credentials_refuse_before_discussion_facade() -> Result<(), BoxError>
{
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-bearer")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    with_discussion_routes(
        root.path(),
        vec![configured],
        true,
        async |router, discussion| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let tokens = &discussion.harness.index().api_tokens;
            let token = tokens.mint("revoked", AgentMode::Propose, None)?;
            let expired = tokens.mint("expired", AgentMode::Propose, Some(Duration::ZERO))?;
            let url = format!("{}?root=docs", page_discussions_url(&page));
            let bearer = format!("Bearer {}", token.plaintext);
            let read = |authorization: &str| {
                Request::get(&url)
                    .header(header::AUTHORIZATION, authorization)
                    .body(Body::empty())
            };
            let response = router.clone().oneshot(read(&bearer)?).await?;
            assert_eq!(response.status(), StatusCode::OK);
            tokens.revoke(&token.id)?;
            for authorization in [bearer, format!("bEaReR  {}", expired.plaintext)] {
                let response = router
                    .clone()
                    .oneshot(
                        Request::post(&url)
                            .header(header::AUTHORIZATION, &authorization)
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(start_body(&page, r#""hello""#)))?,
                    )
                    .await?;
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                let response = router.clone().oneshot(read(&authorization)?).await?;
                assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            }
            assert!(discussion.harness.audit().recent(100)?.is_empty());
            assert!(discussion_files(root.path())?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn configured_body_cap_wins_over_valid_comment_size() -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-small-cap")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    with_discussion_setup(
        root.path(),
        vec![configured],
        MultiRootRestOptions {
            extract: Some(Box::new(fixed_principal(Principal::Anonymous))),
            ..Default::default()
        },
        Some(32),
        |_| Ok(()),
        async |router, discussion, ()| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let body = post(
                &router,
                &page_discussions_url(&page),
                &start_body(&page, r#""hi""#),
                StatusCode::PAYLOAD_TOO_LARGE,
            )
            .await?;
            let refusal: Value = serde_json::from_slice(&body)?;
            assert_eq!(refusal["error"]["code"], "body_too_large");
            assert_eq!(refusal["error"]["max_bytes"], 32);
            assert!(discussion.harness.audit().recent(100)?.is_empty());
            assert!(discussion_files(root.path())?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn page_root_and_detail_cursors_preserve_immediate_visibility_and_preview_ranges()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-pagination")
        .tempdir()?;
    seed_page(
        root.path(),
        "guide/example.md",
        "Example",
        "A target sentence.",
    )?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    with_discussion_routes(
        root.path(),
        vec![configured],
        false,
        async |router, discussion| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let base = page_discussions_url(&page);
            let quote = format!(
                r#"{{"kind":"quote","content_hash":"{}","selected_text":"A target sentence."}}"#,
                page.content_hash
            );
            let preview = post(
                &router,
                &format!("{base}/anchor-preview"),
                &quote,
                StatusCode::OK,
            )
            .await?;
            let preview: Value = serde_json::from_slice(&preview)?;
            let first = start_discussion(&router, &base, &page, "first").await?;
            let first = primitive_content(first.get("id"), "id")?;
            start_discussion(&router, &base, &page, "first").await?;
            let quoted = post(
                &router,
                &base,
                &format!(r#"{{"anchor":{quote},"body":"first"}}"#),
                StatusCode::CREATED,
            )
            .await?;
            let quoted: Value = serde_json::from_slice(&quoted)?;
            let quoted = primitive_content(quoted.get("id"), "id")?;
            let get = async |url: &str| -> Result<Value, BoxError> {
                let body = request(&router, Method::GET, url, "", StatusCode::OK).await?;
                Ok(serde_json::from_slice(&body)?)
            };
            let first_page = get(&format!("{base}?limit=1")).await?;
            assert_eq!(
                first_page["discussions"]
                    .as_array()
                    .expect("discussions")
                    .len(),
                1
            );
            let cursor = primitive_content(first_page.get("next"), "next")?;
            let second_page = get(&format!("{base}?limit=1&cursor={cursor}")).await?;
            assert_eq!(
                second_page["discussions"]
                    .as_array()
                    .expect("discussions")
                    .len(),
                1
            );
            let root_page = get("/api/v1/discussions?root=docs&limit=1").await?;
            assert_eq!(primitive_content(root_page.get("next"), "next")?, cursor);
            let page_level = get("/api/v1/discussions?root=docs&state=page_level").await?;
            let page_level = page_level["discussions"].as_array().expect("discussions");
            assert_eq!(page_level.len(), 2);
            let exact = get("/api/v1/discussions?root=docs&state=exact").await?;
            let exact = exact["discussions"].as_array().expect("discussions");
            assert_eq!(exact.len(), 1);
            assert_eq!(exact[0]["id"], quoted);
            assert_eq!(exact[0]["range_content_hash"], page.content_hash);
            for row in page_level {
                assert_eq!(row.get("range_content_hash"), Some(&Value::Null));
            }
            let quoted_detail = get(&format!("/api/v1/discussions/{quoted}")).await?;
            assert_eq!(
                quoted_detail["discussion"]["range_content_hash"],
                page.content_hash
            );
            for field in ["byte_start", "byte_end"] {
                let bound = preview.get(field).expect("preview byte bound");
                assert_eq!(exact[0]["range"].get(field), Some(bound));
            }

            let thread = format!("/api/v1/discussions/{first}");
            for number in 0..7 {
                post(
                    &router,
                    &format!("{thread}/comments"),
                    &format!(r#"{{"body":"comment {number}"}}"#),
                    StatusCode::CREATED,
                )
                .await?;
            }
            let detail_one = get(&format!("{thread}?limit=1")).await?;
            assert_eq!(
                detail_one["comments"].as_array().expect("comments").len(),
                1
            );
            let comment_cursor = primitive_content(detail_one.get("next"), "next")?;
            let detail_seven = get(&format!("{thread}?limit=7&cursor={comment_cursor}")).await?;
            assert_eq!(
                detail_seven["comments"].as_array().expect("comments").len(),
                7
            );
            assert_eq!(detail_seven.get("next"), Some(&Value::Null));
            let before_stale = discussion_files(root.path())?;
            let stale = format!(
                r#"{{"anchor":{{"kind":"page","content_hash":"sha256:{}"}},"body":"stale"}}"#,
                "0".repeat(64)
            );
            let refusal = post(&router, &base, &stale, StatusCode::CONFLICT).await?;
            assert_eq!(error_code(&refusal)?, "page_changed");
            assert_eq!(discussion_files(root.path())?, before_stale);
            let rows = discussion.harness.audit().recent(100)?;
            let audits: Vec<_> = rows.iter().filter(|row| row.action == "DISCUSS").collect();
            assert_eq!(audits.len(), 11);
            assert_eq!(audits[0].decision, "allowed");
            Ok(())
        },
    )
}

#[test]
fn unknown_claimant_outranks_a_known_holder_until_a_root_pin_resolves_it() -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-known")
        .tempdir()?;
    let other = tempfile::Builder::new()
        .prefix("plainbase-c4-unknown")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let roots = vec![
        test_root("docs", root.path(), true, HistoryMode::Off)?,
        test_root("draft", other.path(), true, HistoryMode::Off)?,
    ];
    with_discussion_routes(root.path(), roots, false, async |router, discussion| {
        let page = indexed_page(discussion, "guide/example.md")?;
        let base = format!("{}?root=docs", page_discussions_url(&page));
        let started = start_discussion(&router, &base, &page, "first").await?;
        let id = primitive_content(started.get("id"), "id")?;
        let before = discussion_files(root.path())?;
        let availability = discussion.harness.availability();
        let audit = discussion.harness.audit();
        let comments = format!("/api/v1/discussions/{id}/comments");
        availability.mark_unavailable(&RootName::require("draft")?, UnavailableCause::Vanished);
        let (headers, refusal) = request_with_headers(
            &router,
            Method::POST,
            &comments,
            r#"{"body":"ambiguous ownership"}"#,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await?;
        assert_eq!(error_code(&refusal)?, "root_unavailable");
        assert_eq!(headers[header::RETRY_AFTER], "300");
        assert_eq!(discussion_files(root.path())?, before);
        let rows = audit.recent(100)?;
        assert_eq!(rows[0].resource, format!("discussion/{id}/comment"));
        assert_eq!(rows[0].decision, "allowed");

        let pinned = format!("{comments}?root=docs");
        let rooted_resource = format!("docs:discussion/{id}/comment");
        post(
            &router,
            &pinned,
            r#"{"body":"known holder"}"#,
            StatusCode::CREATED,
        )
        .await?;
        assert_eq!(audit.recent(100)?[0].resource, rooted_resource);
        availability.mark_unavailable(&RootName::PRIMARY, UnavailableCause::Vanished);
        let (headers, refusal) = request_with_headers(
            &router,
            Method::POST,
            &pinned,
            r#"{"body":"root lost"}"#,
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .await?;
        assert_eq!(error_code(&refusal)?, "root_unavailable");
        assert_eq!(headers[header::RETRY_AFTER], "300");
        assert_eq!(audit.recent(100)?[0].resource, rooted_resource);
        Ok(())
    })
}

#[test]
fn enforced_anonymous_and_read_only_agent_writes_audit_one_denial_without_touching_files()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-authz")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    let (options, active) = switchable_extraction(true, Principal::Anonymous);
    with_discussion_setup(
        root.path(),
        vec![configured],
        options,
        None,
        |harness| {
            let token = harness
                .index()
                .api_tokens
                .mint("read", AgentMode::ReadOnly, None)?;
            Ok(Principal::Agent(Agent { token_id: token.id }))
        },
        async |router, discussion, readonly| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let url = format!("{}?root=docs", page_discussions_url(&page));
            let body = start_body(&page, r#""hello""#);
            for (principal, write_status, read_status) in [
                (
                    Principal::Anonymous,
                    StatusCode::UNAUTHORIZED,
                    StatusCode::UNAUTHORIZED,
                ),
                (readonly, StatusCode::FORBIDDEN, StatusCode::OK),
            ] {
                *active.lock().unwrap() =
                    PrincipalExtraction::Resolved(Resolved::without_source(principal));
                post(&router, &url, &body, write_status).await?;
                request(&router, Method::GET, &url, "", read_status).await?;
            }
            let rows = discussion.harness.audit().recent(50)?;
            let rows: Vec<_> = rows.iter().filter(|row| row.action == "DISCUSS").collect();
            assert_eq!(rows.len(), 2);
            let resource = format!("docs:{}/discussions", page.id);
            for row in rows {
                assert_eq!(row.decision, "denied");
                assert_eq!(row.resource, resource);
            }
            assert!(!root.path().join(".plainbase/discussions").try_exists()?);
            Ok(())
        },
    )
}

#[test]
fn enforced_role_and_agent_decisions_use_one_rooted_audit_row_and_preserve_denied_files()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-authz-matrix")
        .tempdir()?;
    seed_page(
        root.path(),
        "guide/example.md",
        "Example",
        "A target sentence.",
    )?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    let alice = Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: "alice".to_owned(),
    });
    let (options, active) = switchable_extraction(true, alice);
    with_discussion_setup(
        root.path(),
        vec![configured],
        options,
        None,
        |harness| {
            let index = harness.index();
            let mut principals = IndexMap::new();
            for (name, role) in [
                ("alice", Role::Viewer),
                ("bob", Role::Viewer),
                ("admin", Role::Admin),
            ] {
                index
                    .role_repository
                    .upsert("builtin", name, role, OffsetDateTime::now_utc())?;
                principals.insert(
                    name,
                    Principal::Human(Human {
                        issuer: "builtin".to_owned(),
                        external_id: name.to_owned(),
                    }),
                );
            }
            for (name, mode) in [
                ("read", AgentMode::ReadOnly),
                ("propose", AgentMode::Propose),
                ("commit", AgentMode::Commit),
            ] {
                let token = index.api_tokens.mint(name, mode, None)?;
                principals.insert(name, Principal::Agent(Agent { token_id: token.id }));
            }
            Ok(principals)
        },
        async |router, discussion, principals| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let base = format!("{}?root=docs", page_discussions_url(&page));
            let audit = discussion.harness.audit();
            let post_as = async |actor: &str,
                                 url: &str,
                                 body: &str,
                                 expected: StatusCode|
                   -> Result<Bytes, BoxError> {
                *active.lock().unwrap() = PrincipalExtraction::Resolved(Resolved::without_source(
                    principals[actor].clone(),
                ));
                let before = audit.recent(100)?.len();
                let files = discussion_files(root.path())?;
                let response = post(&router, url, body, expected).await?;
                let rows = audit.recent(100)?;
                assert_eq!(rows.len(), before + 1, "{actor} POST {url}");
                let denied = matches!(expected, StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED);
                assert_eq!(
                    rows[0].decision,
                    if denied { "denied" } else { "allowed" },
                    "{actor} POST {url}"
                );
                let path = url.split_once('?').map_or(url, |(path, _)| path);
                assert_eq!(
                    rows[0].action,
                    if path.ends_with("/purge") {
                        "PURGE"
                    } else {
                        "DISCUSS"
                    },
                    "{actor} POST {url}"
                );
                if denied {
                    assert_eq!(discussion_files(root.path())?, files, "{actor} POST {url}");
                }
                Ok(response)
            };
            let started = post_as(
                "alice",
                &base,
                &start_body(&page, r#""first""#),
                StatusCode::CREATED,
            )
            .await?;
            let started: Value = serde_json::from_slice(&started)?;
            let id = primitive_content(started.get("id"), "id")?;
            let discussion_url = format!("/api/v1/discussions/{id}?root=docs");
            assert_eq!(
                audit.recent(100)?[0].resource,
                format!("docs:{}/discussions", page.id)
            );
            let comments = format!("/api/v1/discussions/{id}/comments?root=docs");
            post_as("read", &comments, r#"{"body":"no"}"#, StatusCode::FORBIDDEN).await?;
            let before_reads = audit.recent(100)?.len();
            request(&router, Method::GET, &base, "", StatusCode::OK).await?;
            assert_eq!(audit.recent(100)?.len(), before_reads);

            let commented =
                post_as("bob", &comments, r#"{"body":"bob's"}"#, StatusCode::CREATED).await?;
            let commented: Value = serde_json::from_slice(&commented)?;
            let comment_id = primitive_content(commented.get("comment_id"), "comment_id")?;
            assert_eq!(
                audit.recent(100)?[0].resource,
                format!("docs:discussion/{id}/comment")
            );
            type Case<'a> = (&'a str, &'a str, Value, u16, Option<&'a str>);
            let cases = fixture_text(
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/discussion_routes/discussion-authz-matrix.json"
                )),
                &[
                    ("id", &id),
                    ("comment_id", &comment_id),
                    ("content_hash", &page.content_hash),
                ],
            );
            let cases: [Case<'_>; 9] = serde_json::from_str(&cases)?;
            for (actor, path, body, status, resource) in cases {
                let url = format!("/api/v1/discussions/{path}?root=docs");
                post_as(
                    actor,
                    &url,
                    &body.to_string(),
                    StatusCode::from_u16(status)?,
                )
                .await?;
                if let Some(resource) = resource {
                    assert_eq!(audit.recent(100)?[0].resource, resource);
                }
            }
            let quote = format!(
                r#"{{"kind":"quote","content_hash":"{}","selected_text":"A target sentence."}}"#,
                page.content_hash
            );
            *active.lock().unwrap() = PrincipalExtraction::Resolved(Resolved::without_source(
                principals["alice"].clone(),
            ));
            let before_preview = audit.recent(100)?.len();
            post(
                &router,
                &format!("{}/anchor-preview?root=docs", page_discussions_url(&page)),
                &quote,
                StatusCode::OK,
            )
            .await?;
            request(&router, Method::GET, &discussion_url, "", StatusCode::OK).await?;
            assert_eq!(audit.recent(100)?.len(), before_preview);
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
fn off_mode_permits_anonymous_purge_but_still_restricts_agents() -> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-c4-authz-off")
        .tempdir()?;
    seed_page(root.path(), "guide/example.md", "Example", "body.")?;
    let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
    let (options, active) = switchable_extraction(false, Principal::Anonymous);
    with_discussion_setup(
        root.path(),
        vec![configured],
        options,
        None,
        |_| Ok(()),
        async |router, discussion, ()| {
            let page = indexed_page(discussion, "guide/example.md")?;
            let started = post(
                &router,
                &format!("{}?root=docs", page_discussions_url(&page)),
                &start_body(&page, r#""hello""#),
                StatusCode::CREATED,
            )
            .await?;
            let created: Value = serde_json::from_slice(&started)?;
            let id = primitive_content(created.get("id"), "id")?;
            let comment_id = primitive_content(created.get("comment_id"), "comment_id")?;
            let uri = format!("/api/v1/discussions/{id}/comments/{comment_id}/purge?root=docs");
            let purge_request = || {
                Request::post(&uri)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::empty())
            };
            let set_principal = |principal| -> Result<(), BoxError> {
                *active
                    .lock()
                    .map_err(|_| io::Error::other("fixture principal lock poisoned"))? =
                    PrincipalExtraction::Resolved(Resolved::without_source(principal));
                Ok(())
            };
            let agent =
                discussion
                    .harness
                    .index()
                    .api_tokens
                    .mint("agent", AgentMode::Commit, None)?;
            set_principal(Principal::Agent(Agent { token_id: agent.id }))?;
            let audit = discussion.harness.audit();
            let before = audit.recent(100)?.len();
            let denied = router.clone().oneshot(purge_request()?).await?;
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);
            let rows = audit.recent(100)?;
            assert_eq!(rows.len(), before + 1);
            assert_eq!(rows[0].action, "PURGE");
            assert_eq!(rows[0].decision, "denied");

            set_principal(Principal::Anonymous)?;
            let allowed = router.oneshot(purge_request()?).await?;
            assert_eq!(allowed.status(), StatusCode::OK);
            let rows = audit.recent(100)?;
            let latest = rows.first().ok_or("expected a purge audit row")?;
            assert_eq!(latest.decision, "allowed");
            assert_eq!(
                latest.resource,
                format!("docs:discussion/{id}/comment/{comment_id}")
            );
            Ok(())
        },
    )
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
        None,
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

mod rust_only {
    use super::*;

    #[test]
    fn enforced_discussion_read_requires_credentials_and_accepts_a_read_only_token()
    -> Result<(), BoxError> {
        let root = TempDir::new()?;
        seed_page(root.path(), "guide/example.md", "Example", "body.")?;
        let configured = test_root("docs", root.path(), true, HistoryMode::Off)?;
        with_discussion_routes(
            root.path(),
            vec![configured],
            true,
            async |router, discussion| {
                let page = indexed_page(discussion, "guide/example.md")?;
                let id = DiscussionId::require("01900000-0000-7000-8000-000000000099")?;
                let comment = CommentId::require("01900000-0000-7000-8000-000000000098")?;
                seed_transport_discussion(root.path(), &page, id.clone(), comment.clone())?;
                discussion.publish(&RootName::PRIMARY, &id)?;

                let url = format!("/api/v1/discussions/{id}?root=docs");
                let refusal =
                    request(&router, Method::GET, &url, "", StatusCode::UNAUTHORIZED).await?;
                assert_eq!(error_code(&refusal)?, "unauthorized");

                let token = discussion.harness.index().api_tokens.mint(
                    "reader",
                    AgentMode::ReadOnly,
                    None,
                )?;
                let response = router
                    .oneshot(
                        Request::get(url)
                            .header(header::AUTHORIZATION, format!("Bearer {}", token.plaintext))
                            .body(Body::empty())?,
                    )
                    .await?;
                assert_eq!(response.status(), StatusCode::OK);
                let detail: Value =
                    serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
                assert_eq!(detail["discussion"]["id"], id.value());
                assert_eq!(detail["comments"][0]["id"], comment.value());
                assert!(discussion.harness.audit().recent(10)?.is_empty());
                Ok(())
            },
        )
    }
}
