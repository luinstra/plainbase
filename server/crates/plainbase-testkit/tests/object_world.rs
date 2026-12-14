use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::future::ready;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat::SystemClock;
use plainbase_domain::content::PercentCoding;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{
    IdMapRepository, RetirementRepository, RootTopologyRepository, Supersession,
};
use plainbase_domain::root::{
    BindingRef, BindingStatus, HistoryMode, ObjectManifest, ObjectManifestProvider, Root,
    RootAvailability, RootBackend, RootBinding, RootName, RootedPageId, RootedPath,
    UnavailableCause,
};
use plainbase_domain::service::{IndexBuilderSource, ServiceError};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_objectstore::{
    ClientError, Entry, FetchedObject, Listing, ObjectFuture, ObjectStat, ObjectStoreClient,
    PutCondition, PutOutcome,
};
use plainbase_testkit::{
    AbsenceBuilderOptions, AbsenceWorld, ObjectAbsenceWorld, materialized_page, page, seed_page,
};

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;
const GONE: &str = "gone.md";

#[test]
fn trusted_list_retires_a_binding_present_when_the_list_began() -> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    let bucket = Arc::new(ReadBucket::default());
    let id = seed_page(
        GONE,
        PageId::from_byte_array(&[1; 16])?,
        None,
        |key, bytes| {
            bucket.seed(key, bytes);
        },
    );
    let binding = RootBinding::new("https://example.invalid|docs|");
    let builder = world.boot(bucket.clone(), binding, true)?;
    let rooted = RootedPageId {
        root: RootName::PRIMARY,
        id,
    };
    let path = RootedPath {
        root: rooted.root.clone(),
        path: page(GONE)?,
    };
    assert_eq!(builder.rebuild()?.pages().len(), 1);
    assert_eq!(world.id_map().find(&path)?.map(|row| row.id), Some(id));
    assert!(world.checkpoints().load().contains_key(&rooted));
    assert_eq!(
        world
            .topology()
            .topology(&rooted.root)?
            .map(|row| row.status),
        Some(BindingStatus::Trusted)
    );

    bucket.remove(GONE);
    world.store()?.poll_once(|_| Ok(()))?;
    let rebuilt = world.builder()?;
    assert!(rebuilt.rebuild()?.pages().is_empty());
    assert_eq!(
        world.id_map().find(&path)?,
        None,
        "the complete trusted LIST must retire the durable binding"
    );
    assert!(world.id_map().is_retired_unbound(&rooted)?);
    assert!(!world.checkpoints().load().contains_key(&rooted));
    drop((builder, rebuilt));
    world.close()
}

#[test]
fn boot_recreates_the_generation_and_refetches_equal_etags_after_a_rebind() -> TestResult {
    let mut world = ObjectAbsenceWorld::new()?;
    assert!(world.store().is_err());
    assert!(world.builder().is_err());
    let old_bucket = Arc::new(ReadBucket::default());
    let path = page("welcome.md")?;
    let id = PageId::from_byte_array(&[2; 16])?;
    let original = materialized_page(id, "Original");
    old_bucket.seed("welcome.md", &original);
    let binding = RootBinding::new("https://example.invalid|docs|");
    let builder = world.boot(old_bucket.clone(), binding.clone(), true)?;
    assert_eq!(builder.rebuild()?.pages().len(), 1);
    // Keep the original inode alive so only the current availability of the same tree changes.
    let held_mirror = world.mirror_root().with_file_name("held-mirror");
    fs::rename(world.mirror_root(), &held_mirror)?;
    builder.rebuild()?;
    fs::rename(held_mirror, world.mirror_root())?;
    assert!(world.store()?.available()?);
    // With the mirror readable again, reindex can observe the earlier builder's sticky mark.
    assert!(matches!(
        builder.reindex(&RootedPath {
            root: RootName::PRIMARY,
            path: path.clone(),
        }),
        Err(ServiceError::RootUnavailable(down))
            if down.root == RootName::PRIMARY && down.reason == UnavailableCause::Vanished
    ));
    assert_eq!(world.builder()?.rebuild()?.pages().len(), 1);
    drop(builder);
    let rows = world.rows_of_main()?;
    assert_eq!(
        rows.rows,
        IndexSet::from([BindingRef {
            path: path.clone(),
            id
        }])
    );
    let published = world.checkpoints().load();

    let builder = world.boot(old_bucket.clone(), binding.clone(), false)?;
    assert!(world.store()?.latest_manifest().is_none());
    assert_eq!(world.rows_of_main()?, rows);
    assert_eq!(world.checkpoints().load(), published);
    assert_eq!(fs::read(world.mirror_root().join("welcome.md"))?, original);
    drop(builder);

    let get_calls = old_bucket.get_calls.load(Ordering::Relaxed);
    drop(world.boot(old_bucket.clone(), binding, true)?);
    assert_eq!(
        old_bucket.get_calls.load(Ordering::Relaxed),
        get_calls,
        "a trusted reboot must hydrate without refetching unchanged objects"
    );

    let replacement_bucket = Arc::new(ReadBucket::default());
    let replacement = materialized_page(id, "Replacement");
    replacement_bucket.seed("welcome.md", &replacement);
    let changed = RootBinding::new("https://example.invalid|replacement|");
    let builder = world.boot(replacement_bucket, changed.clone(), true)?;
    assert_eq!(
        fs::read(world.mirror_root().join("welcome.md"))?,
        replacement
    );
    let manifest = world
        .store()?
        .latest_manifest()
        .expect("hydrated generation");
    assert_eq!(manifest.binding, changed);
    assert_eq!(manifest.rows_at_start, rows.rows);
    assert_eq!(manifest.binding_epoch, rows.binding_epoch);
    let mirror_root = world.mirror_root().to_owned();
    drop(builder);
    world.close()?;
    assert!(!mirror_root.exists());
    Ok(())
}

#[test]
fn absence_builder_defaults_to_no_object_absence_authority() -> TestResult {
    let mirror = tempfile::tempdir()?;
    let root = Root::new(
        RootName::PRIMARY,
        RootBackend::Object {
            bucket: "docs".to_owned(),
            prefix: String::new(),
        },
        true,
        HistoryMode::Off,
    );
    let world = AbsenceWorld::single_root(root.clone())?;
    let binding = RootBinding::new("https://example.invalid|docs|");
    world.topology().observe_binding(&root.name, &binding)?;
    world.topology().trust(&root.name)?;
    let id = PageId::from_byte_array(&[3; 16])?;
    let path = RootedPath {
        root: root.name.clone(),
        path: page(GONE)?,
    };
    world.id_map.bind(&path, id, true, &Supersession::none())?;
    let source = IndexBuilderSource {
        root,
        store: Arc::new(LocalContentStore::new(mirror.path().to_owned())?),
        history: Arc::new(NoOpHistoryProvider),
        manifests: Some(Arc::new(FixedManifest(ObjectManifest {
            binding,
            listed: HashSet::new(),
            rows_at_start: IndexSet::from([BindingRef {
                path: path.path.clone(),
                id,
            }]),
            binding_epoch: world.retirements.binding_epoch(&path.root)?,
        }))),
    };
    let default_builder = world.builder(vec![source.clone()], AbsenceBuilderOptions::default())?;
    default_builder.rebuild()?;
    assert_eq!(world.id_map.find(&path)?.map(|row| row.id), Some(id));
    let durable_builder = world.builder(
        vec![source],
        AbsenceBuilderOptions {
            durable_topology: true,
            availability: Some(Arc::new(RootAvailability::new(Arc::new(SystemClock)))),
            ..AbsenceBuilderOptions::default()
        },
    )?;
    durable_builder.rebuild()?;
    assert_eq!(world.id_map.find(&path)?, None);
    drop((default_builder, durable_builder));
    world.close()
}

struct FixedManifest(ObjectManifest);

impl ObjectManifestProvider for FixedManifest {
    fn latest_manifest(&self) -> Option<ObjectManifest> {
        Some(self.0.clone())
    }
}

/// Independent buckets for fixture wiring tests. Only the LIST and GET paths are exercised.
#[derive(Default)]
struct ReadBucket {
    objects: Mutex<IndexMap<String, FetchedObject>>,
    get_calls: AtomicUsize,
}

impl ReadBucket {
    fn seed(&self, key: &str, bytes: &[u8]) {
        // Independent fake buckets can return the same opaque ETag for different bytes.
        self.objects.lock().unwrap().insert(
            key.to_owned(),
            FetchedObject {
                bytes: bytes.to_vec(),
                etag: format!("\"{key}\""),
            },
        );
    }

    fn remove(&self, key: &str) {
        self.objects.lock().unwrap().shift_remove(key);
    }
}

impl ObjectStoreClient for ReadBucket {
    fn list<'a>(
        &'a self,
        prefix: &'a str,
        continuation_token: Option<&'a str>,
        max_keys: Option<i32>,
    ) -> ObjectFuture<'a, Listing> {
        assert!(continuation_token.is_none() && max_keys.is_none());
        let contents = self
            .objects
            .lock()
            .unwrap()
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .map(|(key, object)| Entry {
                key: PercentCoding::encode_path(key),
                etag: object.etag.clone(),
                size: Some(i64::try_from(object.bytes.len()).unwrap()),
            })
            .collect();
        Box::pin(ready(Ok(Listing {
            contents,
            is_truncated: false,
            next_continuation_token: None,
        })))
    }

    fn get<'a>(&'a self, key: &'a str, _: Option<i64>) -> ObjectFuture<'a, Option<FetchedObject>> {
        self.get_calls.fetch_add(1, Ordering::Relaxed);
        let object = self
            .objects
            .lock()
            .unwrap()
            .get(key)
            .map(|object| FetchedObject {
                bytes: object.bytes.clone(),
                etag: object.etag.clone(),
            });
        Box::pin(ready(Ok(object)))
    }

    fn head<'a>(&'a self, _: &'a str) -> ObjectFuture<'a, Option<ObjectStat>> {
        unexpected("HEAD")
    }

    fn get_to_file<'a>(
        &'a self,
        _: &'a str,
        _: &'a Path,
        _: Option<u64>,
    ) -> ObjectFuture<'a, bool> {
        unexpected("streaming GET")
    }

    fn put<'a>(
        &'a self,
        _: &'a str,
        _: &'a [u8],
        _: PutCondition,
        _: Option<&'a str>,
        _: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        unexpected("PUT")
    }

    fn put_from_file<'a>(
        &'a self,
        _: &'a str,
        _: &'a Path,
        _: Option<&'a str>,
        _: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome> {
        unexpected("streaming PUT")
    }

    fn delete<'a>(&'a self, _: &'a str) -> ObjectFuture<'a, ()> {
        unexpected("DELETE")
    }

    fn close(&self) {}
}

fn unexpected<T: Send + 'static>(op: &str) -> ObjectFuture<'static, T> {
    Box::pin(ready(Err(ClientError::Protocol(format!(
        "unexpected bucket operation: {op}"
    )))))
}
