//! Tracks the real write-ahead journal across failures at the object client boundary.

use std::error::Error;
use std::future::ready;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_domain::model::WriteOutcome;
use plainbase_domain::page::PageId;
use plainbase_domain::principal::grant_for_tests;
use plainbase_domain::repository::{DirtyPage, DirtyPageRepository, Stage};
use plainbase_domain::root::{
    HistoryMode, Root, RootBackend, RootBinding, RootName, RootRegistry, RootedPath,
};
use plainbase_domain::service::{CitationFactory, IndexBuilderSource, WriteIntent};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_objectstore::{
    ClientError, FetchedObject, Listing, MirrorState, ObjectContentStore,
    ObjectContentStoreOptions, ObjectFuture, ObjectIo, ObjectStat, ObjectStoreClient, Phase,
    PutCondition, PutOutcome,
};
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, materialized_page};

#[path = "support/object.rs"]
pub mod object;
use object::fake_object_store::FakeObjectStore;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

#[test]
fn ambiguous_transport_timeout_retains_the_write_ahead_dirty_mark() -> TestResult {
    exercise_save(Failure::Timeout)
}

#[test]
fn definitive_connect_failure_clears_the_write_ahead_dirty_mark() -> TestResult {
    exercise_save(Failure::Connect)
}

fn exercise_save(failure: Failure) -> TestResult {
    let data = tempfile::tempdir()?;
    let mirror_root = data.path().join("mirror");
    let root = Root::new(
        RootName::PRIMARY,
        RootBackend::Object {
            bucket: "docs".into(),
            prefix: String::new(),
        },
        true,
        HistoryMode::Off,
    );
    let page_id = PageId::require("01900000-0000-7000-8000-000000000001")?;
    let original = materialized_page(page_id, "original");
    let replacement = materialized_page(page_id, "replacement");
    let bucket = FakeObjectStore::default();
    let etag = bucket.seed("page.md", &original);
    let client = Arc::new(FailingTransport {
        bucket,
        failure,
        requests: Mutex::default(),
    });
    let store = Arc::new(ObjectContentStore::new(
        client.clone(),
        Arc::new(ObjectIo::new()?),
        Arc::new(LocalContentStore::new(mirror_root.clone())?),
        Arc::new(MirrorState::new(data.path().join("mirror-state"))),
        ObjectContentStoreOptions::new(
            mirror_root.clone(),
            RootBinding::new("https://r2.example|docs|"),
            String::new(),
            Duration::from_secs(3600),
            Arc::new(|_| Ok(false)),
        ),
    )?);
    // Hydration fills the mirror and the confirmed ETag. A cache miss would fail at GET and
    // never reach the conditional PUT whose send status controls journal retention.
    store.hydrate(false, || Ok(IndexSet::new()))?;
    let harness = IndexHarness::with_options(
        &mirror_root,
        IndexHarnessOptions {
            root_registry: Some(Arc::new(RootRegistry::of(vec![root.clone()])?)),
            sources: Some(vec![IndexBuilderSource {
                root,
                store: store.clone(),
                history: Arc::new(NoOpHistoryProvider),
                manifests: Some(store.clone()),
            }]),
            ..IndexHarnessOptions::default()
        },
    )?;
    let snapshot = harness.builder.rebuild()?;
    let [page] = snapshot.pages() else {
        panic!("expected the hydrated page");
    };
    assert_eq!(page.id, page_id);
    let rooted_id = page.rooted();
    let target = RootedPath {
        root: page.root.clone(),
        path: page.path.clone(),
    };
    assert!(harness.dirty_pages.get(&rooted_id)?.is_none());

    let intent = WriteIntent {
        page_id,
        root: target.root.clone(),
        path: target.path.clone(),
        base_hash: page.content_hash.clone(),
        bytes: replacement,
        author: None,
        committer: None,
    };
    let pipeline = harness.write_pipeline(None, None, None);
    let get_count = client.bucket.get_count();
    let outcome = pipeline.write(&grant_for_tests(), &intent)?;
    let mark = harness.dirty_pages.get(&rooted_id)?;
    let expected_mark = match failure {
        Failure::Timeout => Some(DirtyPage {
            page_id,
            path: target,
            expected_hash: CitationFactory.content_hash(&intent.bytes),
            stage: Stage::Writing,
        }),
        Failure::Connect => None,
    };
    assert_eq!(
        mark, expected_mark,
        "dirty journal after {failure:?}: {outcome:?}"
    );

    let WriteOutcome::Unreadable { cause } = outcome else {
        panic!("expected an unreadable write, got {outcome:?}");
    };
    let mut expected_requests = vec![Request::Put {
        key: "page.md".into(),
        condition: PutCondition::IfMatch { etag },
        bytes: intent.bytes,
    }];
    match failure {
        Failure::Timeout => {
            assert_eq!(
                cause,
                "outcome_unknown: object request timed out during Exchange"
            );
            expected_requests.push(Request::Head("page.md".into()));
        }
        Failure::Connect => assert_eq!(cause, "Connection refused"),
    }
    assert_eq!(*client.requests.lock().unwrap(), expected_requests);
    assert_eq!(client.bucket.get_count(), get_count);
    assert_eq!(
        store.read(&intent.path)?.as_deref(),
        Some(original.as_slice())
    );
    assert!(store.available()?);

    drop(pipeline);
    store.close();
    harness.close()
}

#[derive(Clone, Copy, Debug)]
enum Failure {
    Timeout,
    Connect,
}

impl Failure {
    fn client_error(self) -> ClientError {
        match self {
            Self::Timeout => ClientError::Timeout(Phase::Exchange),
            Self::Connect => ClientError::Connect(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "Connection refused",
            )),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Put {
        key: String,
        condition: PutCondition,
        bytes: Vec<u8>,
    },
    Head(String),
}

#[derive(Debug)]
struct FailingTransport {
    bucket: FakeObjectStore,
    failure: Failure,
    requests: Mutex<Vec<Request>>,
}

impl ObjectStoreClient for FailingTransport {
    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: &'a [u8],
        condition: PutCondition,
        _: Option<&'a str>,
        _: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        self.requests.lock().unwrap().push(Request::Put {
            key: key.into(),
            condition,
            bytes: bytes.to_vec(),
        });
        Box::pin(ready(Err(self.failure.client_error())))
    }

    fn head<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, Option<ObjectStat>> {
        self.requests
            .lock()
            .unwrap()
            .push(Request::Head(key.into()));
        // An unanswered read-back cannot establish whether the PUT changed the bucket.
        Box::pin(ready(Err(self.failure.client_error())))
    }

    fn get<'a>(
        &'a self,
        key: &'a str,
        max_bytes: Option<i64>,
    ) -> ObjectFuture<'a, Option<FetchedObject>> {
        self.bucket.get(key, max_bytes)
    }

    fn list<'a>(
        &'a self,
        prefix: &'a str,
        token: Option<&'a str>,
        max_keys: Option<i32>,
    ) -> ObjectFuture<'a, Listing> {
        self.bucket.list(prefix, token, max_keys)
    }

    fn get_to_file<'a>(
        &'a self,
        key: &'a str,
        target: &'a Path,
        timeout: Option<u64>,
    ) -> ObjectFuture<'a, bool> {
        self.bucket.get_to_file(key, target, timeout)
    }

    fn put_from_file<'a>(
        &'a self,
        key: &'a str,
        source: &'a Path,
        content_type: Option<&'a str>,
        timeout: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        self.bucket
            .put_from_file(key, source, content_type, timeout)
    }

    fn delete<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, ()> {
        self.bucket.delete(key)
    }

    fn close(&self) {
        self.bucket.close();
    }
}
