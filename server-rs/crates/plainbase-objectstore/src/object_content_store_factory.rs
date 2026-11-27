//! Port of `server/src/main/kotlin/com/plainbase/frameworks/objectstore/ObjectContentStoreFactory.kt`.

use std::any::Any;
use std::error::Error;
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::ContentPathPolicy;
use plainbase_domain::root::RootBinding;
use plainbase_fs::{IgnoreRules, LocalContentStore};

use crate::{
    ClientError, MirrorState, ObjectContentStore, ObjectContentStoreOptions, ObjectDirtyCheck,
    ObjectIo, ObjectStoreClient, RowsAtStartProvider, S3Addressing, S3ClientConfig, S3ObjectClient,
};

type BoxError = Box<dyn Error + Send + Sync>;

/// Assembles the configured object client, mirror, and mirror state.
#[derive(Debug, Clone, Copy)]
pub struct ObjectContentStoreFactory;

/// Why an object-backed store could not be built. None of these is logged here; the caller reports it.
#[derive(Debug, thiserror::Error)]
pub enum ObjectStoreBuildError {
    #[error("storage.object.endpoint is required when storage.backend=object")]
    MissingEndpoint,
    #[error("storage.object.bucket is required when storage.backend=object")]
    MissingBucket,
    #[error("PLAINBASE_S3_ACCESS_KEY_ID is required when storage.backend=object")]
    MissingAccessKeyId,
    #[error("PLAINBASE_S3_SECRET_ACCESS_KEY is required when storage.backend=object")]
    MissingSecretAccessKey,
    /// Transport or client construction failed. Any acquired transport has been joined.
    #[error(transparent)]
    Client(#[from] ClientError),
    /// Assembly failed after the client was acquired. The factory closes the client and joins the transport.
    #[error(transparent)]
    Assembly(#[from] ObjectStoreAssemblyError),
}

/// A failed store assembly. It reads as its primary failure, as the JVM server rethrew the original
/// exception, and keeps any client close failure as a secondary in the order it happened.
#[derive(Debug)]
pub struct ObjectStoreAssemblyError {
    primary: BoxError,
    secondaries: Vec<BoxError>,
}

impl ObjectStoreAssemblyError {
    /// The assembly failure, or the text of a panic caught during assembly.
    pub fn primary(&self) -> &(dyn Error + Send + Sync + 'static) {
        &*self.primary
    }

    /// Failures from closing the acquired client after the primary.
    pub fn secondaries(&self) -> &[BoxError] {
        &self.secondaries
    }
}

impl fmt::Display for ObjectStoreAssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.primary, f)
    }
}

impl Error for ObjectStoreAssemblyError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.primary.source()
    }
}

/// A panic caught at the client-to-store boundary, kept as its payload text.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct CaughtPanic(String);

impl CaughtPanic {
    fn of(payload: &(dyn Any + Send)) -> Self {
        let text = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("panic with a non-text payload");
        Self(text.to_owned())
    }
}

impl ObjectContentStoreFactory {
    /// Builds the store over the S3 client. Hydration takes the live dirty-journal reader as its
    /// own argument and reads it once, so construction takes only the per-path check polling uses.
    pub fn build(
        config: &PlainbaseConfig,
        ignore_rules: IgnoreRules,
        is_dirty: Arc<ObjectDirtyCheck>,
        rows_at_start: Arc<RowsAtStartProvider>,
    ) -> Result<ObjectContentStore<dyn ObjectStoreClient>, ObjectStoreBuildError> {
        Self::build_with_client(
            config,
            |client_config, io| {
                let client: Arc<dyn ObjectStoreClient> =
                    Arc::new(S3ObjectClient::new(client_config, io)?);
                Ok(client)
            },
            |client, io| {
                Self::build_store(client, io, config, ignore_rules, is_dirty, rows_at_start)
                    .map_err(Into::into)
            },
        )
    }

    /// Acquires the client before the mirror/store boundary so partial assembly can close it locally.
    /// The transport is created here, only in object mode, and shared by the client and the store.
    pub fn build_with_client<C: ObjectStoreClient + ?Sized>(
        config: &PlainbaseConfig,
        client_factory: impl FnOnce(S3ClientConfig, Arc<ObjectIo>) -> Result<Arc<C>, ClientError>,
        store_factory: impl FnOnce(Arc<C>, Arc<ObjectIo>) -> Result<ObjectContentStore<C>, BoxError>,
    ) -> Result<ObjectContentStore<C>, ObjectStoreBuildError> {
        let storage = &config.storage;
        let endpoint = storage
            .endpoint
            .clone()
            .ok_or(ObjectStoreBuildError::MissingEndpoint)?;
        let bucket = storage
            .bucket
            .clone()
            .ok_or(ObjectStoreBuildError::MissingBucket)?;
        let access_key_id = storage
            .access_key_id
            .clone()
            .ok_or(ObjectStoreBuildError::MissingAccessKeyId)?;
        let secret_access_key = storage
            .secret_access_key
            .clone()
            .ok_or(ObjectStoreBuildError::MissingSecretAccessKey)?;
        let mut client_config = S3ClientConfig::new(
            endpoint,
            storage.region.clone(),
            bucket,
            access_key_id,
            secret_access_key,
        );
        client_config.addressing = if storage.path_style {
            S3Addressing::PathStyle
        } else {
            S3Addressing::VirtualHost
        };
        client_config.max_response_bytes =
            S3ObjectClient::derive_max_response_bytes(config.max_asset_bytes);
        let io = Arc::new(ObjectIo::new()?);
        let client =
            client_factory(client_config, Arc::clone(&io)).inspect_err(|_| io.shutdown())?;
        Ok(Self::assemble_with_client(&*client, || {
            store_factory(Arc::clone(&client), Arc::clone(&io))
        })
        .inspect_err(|_| io.shutdown())?)
    }

    /// The default mirror/store recipe; partial client ownership remains with
    /// [`Self::build_with_client`] until it returns.
    pub fn build_store<C: ObjectStoreClient + ?Sized>(
        client: Arc<C>,
        io: Arc<ObjectIo>,
        config: &PlainbaseConfig,
        ignore_rules: IgnoreRules,
        is_dirty: Arc<ObjectDirtyCheck>,
        rows_at_start: Arc<RowsAtStartProvider>,
    ) -> io::Result<ObjectContentStore<C>> {
        let storage = &config.storage;
        let mirror_root = config.data_dir.join("mirror");
        let mirror = LocalContentStore::with_options(
            mirror_root.clone(),
            ignore_rules.clone(),
            &[],
            Arc::new(ContentPathPolicy::legacy()),
        )?;
        let state = MirrorState::new(config.data_dir.join("mirror-state"));
        let key_prefix = if storage.prefix.is_empty() {
            String::new()
        } else {
            format!("{}/", storage.prefix)
        };
        // Decoding keeps the interval positive. A non-positive one polls without waiting, as the
        // JVM server's timed wait returned at once.
        let poll_interval = Duration::from_secs(u64::try_from(storage.poll_seconds).unwrap_or(0));
        let mut options = ObjectContentStoreOptions::new(
            mirror_root,
            Self::binding_of(config),
            key_prefix,
            poll_interval,
            is_dirty,
        );
        // Hydration and polling admit bucket keys by the same rules as the mirror's scan.
        options.ignore_rules = ignore_rules;
        options.rows_at_start = rows_at_start;
        ObjectContentStore::new(client, io, Arc::new(mirror), Arc::new(state), options)
    }

    /// Typed seam for the client-to-store boundary: a failed store assembly still closes the acquired client.
    pub fn assemble_with_client<C: ObjectStoreClient + ?Sized, T>(
        client: &C,
        build: impl FnOnce() -> Result<T, BoxError>,
    ) -> Result<T, ObjectStoreAssemblyError> {
        // A panic fails assembly like an error does: the client is still closed and the panic is
        // reported, not resumed. The client holds a live transport, so it must not leak.
        let primary = match catch_unwind(AssertUnwindSafe(build)) {
            Ok(Ok(built)) => return Ok(built),
            Ok(Err(failure)) => failure,
            Err(payload) => Box::new(CaughtPanic::of(&*payload)),
        };
        let mut failure = ObjectStoreAssemblyError {
            primary,
            secondaries: Vec::new(),
        };
        // Closing returns nothing, so only a panic can fail it. Its payload is always a fresh value,
        // so it can never be the primary failure attached to itself.
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| client.close())) {
            failure
                .secondaries
                .push(Box::new(CaughtPanic::of(&*payload)));
        }
        Err(failure)
    }

    /// WHICH BUCKET this configuration names: all three of endpoint, bucket and prefix, because changing ANY
    /// of them points the root at a different universe. Derived HERE, in the one place that builds the client from
    /// them, so the string the latch compares and the bucket the client talks to cannot drift apart.
    ///
    /// Residual, documented rather than pretended away: the same config string can be made to point at a different
    /// backend (a DNS or gateway swap). No string can see that.
    pub fn binding_of(config: &PlainbaseConfig) -> RootBinding {
        let storage = &config.storage;
        // The value is stored and compared at the next start, so an absent setting keeps the JVM
        // server's `null` spelling. Object mode refuses such a configuration before this runs.
        RootBinding::new(format!(
            "{}|{}|{}",
            storage.endpoint.as_deref().unwrap_or("null"),
            storage.bucket.as_deref().unwrap_or("null"),
            storage.prefix
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::fs;
    use std::path::Path;
    use std::sync::Weak;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use indexmap::{IndexMap, IndexSet};
    use plainbase_config::{ConfigLoader, StorageBackend, StorageConfig};
    use plainbase_domain::content::TreePath;
    use plainbase_domain::root::{BindingEpoch, RowsAtStart};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Metadata, Subscriber};

    use super::*;
    use crate::object_io::test_server::WireServer;
    use crate::{FetchedObject, Listing, ObjectFuture, ObjectStat, PutCondition, PutOutcome};

    fn object_config(data_dir: &Path) -> PlainbaseConfig {
        let env = IndexMap::from([("DATA_DIR".to_owned(), data_dir.display().to_string())]);
        let mut config = ConfigLoader::from_env(&env, data_dir).unwrap();
        config.data_dir = data_dir.to_path_buf();
        config.storage = StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some("http://127.0.0.1:1".to_owned()),
            bucket: Some("docs".to_owned()),
            access_key_id: Some("k".to_owned()),
            secret_access_key: Some("s".to_owned()),
            ..StorageConfig::default()
        };
        config
    }

    fn not_dirty() -> Arc<ObjectDirtyCheck> {
        Arc::new(|_| Ok(false))
    }

    fn no_rows() -> Arc<RowsAtStartProvider> {
        Arc::new(|| {
            Ok(RowsAtStart {
                rows: IndexSet::new(),
                binding_epoch: BindingEpoch::new(0),
            })
        })
    }

    fn recipe<C: ObjectStoreClient + ?Sized>(
        client: Arc<C>,
        io: Arc<ObjectIo>,
        config: &PlainbaseConfig,
    ) -> io::Result<ObjectContentStore<C>> {
        ObjectContentStoreFactory::build_store(
            client,
            io,
            config,
            IgnoreRules::default(),
            not_dirty(),
            no_rows(),
        )
    }

    fn temp_dir(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
    }

    fn worker_lifetime(io: &ObjectIo) -> Weak<()> {
        thread_local! {
            static LIFETIME: Arc<()> = Arc::new(());
        }
        io.run(async {
            tokio::spawn(async { LIFETIME.with(Arc::downgrade) })
                .await
                .unwrap()
        })
    }

    /// Counts closes on a real client. Its only way to fail a close is a panic, as `close` returns nothing.
    #[derive(Debug)]
    struct TrackingRealClient {
        delegate: S3ObjectClient,
        close_failure: Option<&'static str>,
        close_count: AtomicUsize,
    }

    impl TrackingRealClient {
        fn acquire(
            config: S3ClientConfig,
            io: Arc<ObjectIo>,
            close_failure: Option<&'static str>,
        ) -> Result<Arc<Self>, ClientError> {
            Ok(Arc::new(Self {
                delegate: S3ObjectClient::new(config, io)?,
                close_failure,
                close_count: AtomicUsize::new(0),
            }))
        }

        fn close_count(&self) -> usize {
            self.close_count.load(Ordering::SeqCst)
        }
    }

    impl ObjectStoreClient for TrackingRealClient {
        fn head<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, Option<ObjectStat>> {
            self.delegate.head(key)
        }

        fn get<'a>(
            &'a self,
            key: &'a str,
            max_bytes: Option<i64>,
        ) -> ObjectFuture<'a, Option<FetchedObject>> {
            self.delegate.get(key, max_bytes)
        }

        fn get_to_file<'a>(
            &'a self,
            key: &'a str,
            target: &'a Path,
            request_timeout_millis: Option<u64>,
        ) -> ObjectFuture<'a, bool> {
            self.delegate
                .get_to_file(key, target, request_timeout_millis)
        }

        fn put<'a>(
            &'a self,
            key: &'a str,
            bytes: &'a [u8],
            condition: PutCondition,
            content_type: Option<&'a str>,
            request_timeout_millis: Option<u64>,
        ) -> ObjectFuture<'a, PutOutcome> {
            self.delegate
                .put(key, bytes, condition, content_type, request_timeout_millis)
        }

        fn put_from_file<'a>(
            &'a self,
            key: &'a str,
            source: &'a Path,
            content_type: Option<&'a str>,
            request_timeout_millis: Option<u64>,
        ) -> ObjectFuture<'a, PutOutcome> {
            self.delegate
                .put_from_file(key, source, content_type, request_timeout_millis)
        }

        fn delete<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, ()> {
            self.delegate.delete(key)
        }

        fn list<'a>(
            &'a self,
            prefix: &'a str,
            continuation_token: Option<&'a str>,
            max_keys: Option<i32>,
        ) -> ObjectFuture<'a, Listing> {
            self.delegate.list(prefix, continuation_token, max_keys)
        }

        fn close(&self) {
            self.close_count.fetch_add(1, Ordering::SeqCst);
            self.delegate.close();
            if let Some(failure) = self.close_failure {
                panic!("{failure}");
            }
        }
    }

    #[derive(Debug, thiserror::Error)]
    #[error("{0}")]
    struct NamedFailure(&'static str);

    /// Counts tracing events of every level on the capturing thread, except the transport's own.
    #[derive(Clone, Default)]
    struct Events(Arc<AtomicUsize>);

    impl Events {
        fn capture<T>(&self, operation: impl FnOnce() -> T) -> T {
            // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
            let _interest_guard = tracing::Dispatch::new(self.clone());
            tracing::subscriber::with_default(self.clone(), operation)
        }

        fn count(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl Subscriber for Events {
        fn register_callsite(
            &self,
            _: &'static Metadata<'static>,
        ) -> tracing::subscriber::Interest {
            // Thread-local subscribers must not cache another thread's interest globally.
            tracing::subscriber::Interest::sometimes()
        }
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            // Creating the transport can warn about an unparsable trust root on some hosts, before
            // any client is acquired; that is not the assembly path under test.
            metadata.target() != "plainbase_objectstore::object_io"
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, _: &Event<'_>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    // The real client reports no in-flight exchange while open and idle, so open versus closed is
    // observed through its closed flag.
    #[test]
    fn the_successful_real_mirror_store_recipe_transfers_and_closes_its_client_once() {
        let data_dir = temp_dir("plainbase-object-factory-success");
        let config = object_config(data_dir.path());
        let mut acquired = None;
        let store = ObjectContentStoreFactory::build_with_client(
            &config,
            |client_config, io| {
                let client = TrackingRealClient::acquire(client_config, io, None)?;
                acquired = Some(Arc::clone(&client));
                Ok(client)
            },
            |client, io| recipe(client, io, &config).map_err(Into::into),
        )
        .unwrap();
        let client = acquired.unwrap();
        assert!(!client.delegate.is_closed_for_test());

        store.close();

        assert_eq!(client.close_count(), 1);
        assert!(client.delegate.is_closed_for_test());
        assert!(!client.delegate.transport_active_for_test());
    }

    #[test]
    fn a_rejected_endpoint_joins_the_private_worker_before_returning() {
        let data_dir = temp_dir("plainbase-object-factory-endpoint");
        let mut config = object_config(data_dir.path());
        config.storage.endpoint = Some("ftp://example.invalid".to_owned());
        let mut observed = None;
        let error = ObjectContentStoreFactory::build_with_client(
            &config,
            |config, io| {
                let worker = worker_lifetime(&io);
                assert!(worker.upgrade().is_some());
                observed = Some((Arc::clone(&io), worker));
                TrackingRealClient::acquire(config, io, None)
            },
            |_, _| panic!("a rejected client must not reach store assembly"),
        )
        .unwrap_err();

        assert!(matches!(
            error,
            ObjectStoreBuildError::Client(ClientError::Protocol(_))
        ));
        let (_retained_io, worker) = observed.unwrap();
        assert!(
            worker.upgrade().is_none(),
            "endpoint rejection left the worker alive"
        );
    }

    #[test]
    fn a_named_failure_after_the_real_mirror_store_recipe_closes_the_acquired_client() {
        let data_dir = temp_dir("plainbase-object-factory-failure");
        let config = object_config(data_dir.path());
        let mut acquired = None;
        let mut open_during_assembly = None;
        let mut worker = None;
        let actual = ObjectContentStoreFactory::build_with_client(
            &config,
            |client_config, io| {
                let client =
                    TrackingRealClient::acquire(client_config, io, Some("client close failed"))?;
                acquired = Some(Arc::clone(&client));
                Ok(client)
            },
            |client, io| {
                open_during_assembly = Some(!client.delegate.is_closed_for_test());
                let lifetime = worker_lifetime(&io);
                assert!(lifetime.upgrade().is_some());
                worker = Some(lifetime);
                recipe(client, io, &config)?;
                Err(Box::new(NamedFailure("store assembly failed")))
            },
        )
        .unwrap_err();

        assert_eq!(actual.to_string(), "store assembly failed");
        let ObjectStoreBuildError::Assembly(actual) = actual else {
            panic!("expected an assembly failure, got {actual:?}");
        };
        assert_eq!(
            actual
                .primary()
                .downcast_ref::<NamedFailure>()
                .map(|failure| failure.0),
            Some("store assembly failed")
        );
        assert_eq!(actual.to_string(), "store assembly failed");
        let client = acquired.unwrap();
        assert_eq!(open_during_assembly, Some(true));
        assert_eq!(client.close_count(), 1);
        assert!(client.delegate.is_closed_for_test());
        assert!(!client.delegate.transport_active_for_test());
        assert!(
            worker.unwrap().upgrade().is_none(),
            "assembly failure left the worker alive"
        );
        let [cleanup] = actual.secondaries() else {
            panic!("expected one secondary, got {:?}", actual.secondaries());
        };
        assert!(cleanup.is::<CaughtPanic>());
        assert_eq!(cleanup.to_string(), "client close failed");
    }

    #[test]
    fn an_assembly_unwind_becomes_the_typed_primary_with_the_same_cleanup_and_no_log_line() {
        let data_dir = temp_dir("plainbase-object-factory-unwind");
        let config = object_config(data_dir.path());
        let mut acquired = None;
        let events = Events::default();
        let actual = events.capture(|| {
            ObjectContentStoreFactory::build_with_client(
                &config,
                |client_config, io| {
                    let client = TrackingRealClient::acquire(client_config, io, None)?;
                    acquired = Some(Arc::clone(&client));
                    Ok(client)
                },
                |client, io| {
                    let _store = recipe(client, io, &config)?;
                    panic!("store assembly panicked")
                },
            )
        });

        assert_eq!(
            actual.as_ref().err().map(ToString::to_string).as_deref(),
            Some("store assembly panicked")
        );
        let Err(ObjectStoreBuildError::Assembly(actual)) = actual else {
            panic!("expected an assembly failure, got {actual:?}");
        };
        assert!(actual.primary().is::<CaughtPanic>());
        assert_eq!(actual.primary().to_string(), "store assembly panicked");
        assert!(actual.secondaries().is_empty());
        let client = acquired.unwrap();
        assert_eq!(client.close_count(), 1);
        assert!(client.delegate.is_closed_for_test());
        assert_eq!(events.count(), 0, "the factory logs nothing on failure");
        let control = Events::default();
        control.capture(|| tracing::trace!("control"));
        assert_eq!(control.count(), 1, "the capture sees a lowest-level event");
    }

    #[test]
    fn a_missing_object_setting_refuses_with_its_message_before_any_client_is_acquired() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/object_content_store_factory/missing-settings.tsv"
        ));
        let mut count = 0;
        for line in cases.lines().filter(|line| !line.starts_with('#')) {
            count += 1;
            let (cleared, expected) = line.split_once('\t').unwrap();
            let data_dir = temp_dir("plainbase-object-factory-settings");
            let mut config = object_config(data_dir.path());
            for setting in cleared.split(',') {
                match setting {
                    "endpoint" => config.storage.endpoint = None,
                    "bucket" => config.storage.bucket = None,
                    "access_key_id" => config.storage.access_key_id = None,
                    "secret_access_key" => config.storage.secret_access_key = None,
                    other => panic!("unknown setting {other}"),
                }
            }
            let mut acquired = false;
            let refused = ObjectContentStoreFactory::build_with_client(
                &config,
                |client_config, io| {
                    acquired = true;
                    TrackingRealClient::acquire(client_config, io, None)
                },
                |client, io| recipe(client, io, &config).map_err(Into::into),
            )
            .unwrap_err();
            assert_eq!(refused.to_string(), expected, "{cleared}");
            assert!(!acquired, "{cleared}");
        }
        assert_eq!(count, 8);
    }

    #[test]
    fn the_binding_names_endpoint_bucket_and_prefix_and_spells_an_absent_setting_null() {
        let data_dir = temp_dir("plainbase-object-factory-binding");
        let mut config = object_config(data_dir.path());
        config.storage.prefix = "team".to_owned();
        assert_eq!(
            ObjectContentStoreFactory::binding_of(&config).value(),
            "http://127.0.0.1:1|docs|team"
        );
        config.storage.endpoint = None;
        config.storage.bucket = None;
        assert_eq!(
            ObjectContentStoreFactory::binding_of(&config).value(),
            "null|null|team"
        );
    }

    #[test]
    fn the_callers_ignore_rules_hide_a_matching_mirror_file_from_the_built_stores_scan() {
        let data_dir = temp_dir("plainbase-object-factory-scan");
        let config = object_config(data_dir.path());
        let mirror = data_dir.path().join("mirror");
        fs::create_dir(&mirror).unwrap();
        fs::write(mirror.join("keep.md"), "keep").unwrap();
        fs::write(mirror.join("ignored.md"), "ignored").unwrap();
        let store = ObjectContentStoreFactory::build(
            &config,
            IgnoreRules::new(vec!["ignored.md".to_owned()]).unwrap(),
            not_dirty(),
            no_rows(),
        )
        .unwrap();

        let scanned: Vec<_> = store
            .scan()
            .unwrap()
            .files
            .into_iter()
            .map(|file| file.path.value().to_owned())
            .collect();
        assert_eq!(scanned, ["keep.md"]);
    }

    #[test]
    fn the_callers_ignore_rules_keep_a_matching_bucket_key_out_of_hydration() {
        let listing = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/object_content_store_factory/list.xml"
        ));
        assert_eq!(listing.matches("<Contents>").count(), 2);
        let peer = WireServer::start(move |request| {
            let (etag, body) = if request.target.starts_with("/docs?") {
                ("\"list\"", listing.as_bytes())
            } else if request.target.ends_with("/keep.md") {
                ("\"keep\"", b"keep".as_slice())
            } else {
                ("\"ignored\"", b"ignored".as_slice())
            };
            let mut response = format!(
                "HTTP/1.1 200 OK\r\nETag: {etag}\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .into_bytes();
            response.extend_from_slice(body);
            response
        });
        let data_dir = temp_dir("plainbase-object-factory-hydrate");
        let mut config = object_config(data_dir.path());
        config.storage.endpoint = Some(peer.url(""));
        config.storage.prefix = "team".to_owned();
        let store = ObjectContentStoreFactory::build(
            &config,
            IgnoreRules::new(vec!["ignored.md".to_owned()]).unwrap(),
            not_dirty(),
            no_rows(),
        )
        .unwrap();

        store.hydrate(false, || Ok(IndexSet::new())).unwrap();

        let manifest = store.latest_manifest().unwrap();
        assert_eq!(
            manifest.binding.value(),
            format!("{}|docs|team", peer.url(""))
        );
        assert_eq!(
            manifest.listed,
            HashSet::from([TreePath::of("keep.md").unwrap()])
        );
        assert_eq!(
            fs::read(data_dir.path().join("mirror/keep.md")).unwrap(),
            b"keep"
        );
        assert!(!data_dir.path().join("mirror/ignored.md").exists());
        let targets: Vec<_> = peer
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.target.clone())
            .collect();
        let [list, get] = targets.as_slice() else {
            panic!("expected one LIST and one GET, got {targets:?}");
        };
        assert!(
            list.starts_with("/docs?") && list.contains("prefix=team%2F"),
            "{list}"
        );
        assert_eq!(get, "/docs/team/keep.md");
    }
}
