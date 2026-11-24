//! Port of `server/src/main/kotlin/com/plainbase/frameworks/lifecycle/OfflineStoreResources.kt`.

use std::error::Error;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;

use plainbase_objectstore::{ObjectContentStore, ObjectStoreClient};

type BoxError = Box<dyn Error + Send + Sync>;

/// Closes the object store an offline command acquired.
pub type CloseObject =
    dyn Fn(&ObjectContentStore<dyn ObjectStoreClient>) -> Result<(), BoxError> + Send + Sync;

/// A second object store was offered to a command that already owns one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectStoreAlreadyOwned;

impl fmt::Display for ObjectStoreAlreadyOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("offline command already owns an object store")
    }
}

impl Error for ObjectStoreAlreadyOwned {}

/// Owns the one raw OBJECT transport acquired by an offline command.
pub struct OfflineStoreResources {
    close_object: Arc<CloseObject>,
    owned_object: Option<Arc<ObjectContentStore<dyn ObjectStoreClient>>>,
}

impl fmt::Debug for OfflineStoreResources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfflineStoreResources")
            .field("owns_object", &self.owned_object.is_some())
            .finish_non_exhaustive()
    }
}

impl OfflineStoreResources {
    pub fn new(close_object: Arc<CloseObject>) -> Self {
        Self {
            close_object,
            owned_object: None,
        }
    }

    pub fn own_object(
        &mut self,
        store: Arc<ObjectContentStore<dyn ObjectStoreClient>>,
    ) -> Result<Arc<ObjectContentStore<dyn ObjectStoreClient>>, ObjectStoreAlreadyOwned> {
        if self.owned_object.is_some() {
            return Err(ObjectStoreAlreadyOwned);
        }
        self.owned_object = Some(Arc::clone(&store));
        Ok(store)
    }

    /// Ownership clears before the close runs, so a failed close is returned once and never retried.
    pub fn close(&mut self) -> Result<(), BoxError> {
        let Some(store) = self.owned_object.take() else {
            return Ok(());
        };
        (self.close_object)(&store)
    }
}

impl Drop for OfflineStoreResources {
    // The command's explicit close reports a failure. This backstop only keeps an early return from
    // leaking the transport, so its failure, or a panicking closer, is dropped here.
    fn drop(&mut self) {
        if let Some(store) = self.owned_object.take() {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| (self.close_object)(&store)));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use indexmap::IndexSet;
    use plainbase_config::{PlainbaseConfig, StorageBackend, StorageConfig};
    use plainbase_domain::root::{BindingEpoch, RowsAtStart};
    use plainbase_fs::IgnoreRules;
    use plainbase_objectstore::{ObjectDirtyCheck, RowsAtStartProvider};

    use super::*;
    use crate::runtime::RootStoreFactory;

    // Construction never contacts the endpoint, so a closed port is enough.
    fn object_store(data_dir: &Path) -> Arc<ObjectContentStore<dyn ObjectStoreClient>> {
        let mut config = PlainbaseConfig::new(
            data_dir.join("unused-content"),
            data_dir.to_path_buf(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.storage = StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some("http://127.0.0.1:1".to_owned()),
            bucket: Some("docs".to_owned()),
            access_key_id: Some("k".to_owned()),
            secret_access_key: Some("s".to_owned()),
            ..StorageConfig::default()
        };
        let not_dirty: Arc<ObjectDirtyCheck> = Arc::new(|_| Ok(false));
        let no_rows: Arc<RowsAtStartProvider> = Arc::new(|| {
            Ok(RowsAtStart {
                rows: IndexSet::new(),
                binding_epoch: BindingEpoch::new(0),
            })
        });
        Arc::new(
            RootStoreFactory::object_store(&config, IgnoreRules::default(), not_dirty, no_rows)
                .unwrap(),
        )
    }

    // The closer returns a clone of one shared sentinel, so pointer equality shows `close` hands back that same value,
    // not a wrapper or a copy.
    #[test]
    fn offline_object_ownership_clears_before_close_and_cannot_close_the_same_store_twice() {
        let base = tempfile::tempdir().unwrap();
        let store = object_store(base.path());
        let close_failure = Arc::new(io::Error::other("close failed"));
        let close_count = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&close_count);
        let thrown = Arc::clone(&close_failure);
        let mut resources = OfflineStoreResources::new(Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(Box::new(Arc::clone(&thrown)))
        }));

        let owned = resources.own_object(Arc::clone(&store)).unwrap();
        assert!(Arc::ptr_eq(&owned, &store));
        let actual = resources.close().unwrap_err();

        assert!(Arc::ptr_eq(
            actual.downcast_ref::<Arc<io::Error>>().unwrap(),
            &close_failure
        ));
        resources.close().unwrap();
        drop(resources);
        assert_eq!(close_count.load(Ordering::SeqCst), 1);
    }
}
