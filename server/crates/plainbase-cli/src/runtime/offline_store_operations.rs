//! Store construction and mirror hydration shared by the offline commands.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use indexmap::IndexSet;
use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::{ContentPathPolicy, TreePath};
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::Root;
use plainbase_fs::IgnoreRules;
use plainbase_objectstore::{ObjectContentStore, ObjectHydrateError, ObjectStoreClient};
use plainbase_store::app_db::DatabaseFactory;

use crate::lifecycle::CloseObject;
use crate::runtime::{
    LocalStoreInputs, OpenDriver, OpenLocal, OpenObject, OpenSearch, ServerOpeners,
};

/// Reads the dirty-journal paths when hydration is about to delete bucket-absent mirror files.
pub type ObjectDirtyPaths<'a> = dyn Fn() -> Result<IndexSet<TreePath>, StoreError> + 'a;

/// Hydrates an object store's mirror, protecting the paths the live dirty journal still marks.
pub type HydrateObject = dyn Fn(
        &ObjectContentStore<dyn ObjectStoreClient>,
        &ObjectDirtyPaths<'_>,
    ) -> Result<(), ObjectHydrateError>
    + Send
    + Sync;

/// Builds local-store inputs for offline commands with inert callbacks.
pub fn offline_local_store_inputs(
    config: &PlainbaseConfig,
    root: &Root,
    ignore_rules: IgnoreRules,
    policy: Arc<ContentPathPolicy>,
    path: PathBuf,
) -> LocalStoreInputs {
    LocalStoreInputs {
        root: path,
        ignore_rules,
        // DATA_DIR is state, not corpus.
        exclusions: vec![config.data_dir.clone()],
        root_name: root.name.clone(),
        on_root_unavailable: Arc::new(|| {}),
        on_identity_rebind: Arc::new(|| Ok(())),
        policy,
        data_dir: config.data_dir.clone(),
        watch_backend: None,
    }
}

/// Typed constructor operations shared by the two offline commands and their resource-observing fixtures.
pub struct OfflineStoreOperations {
    pub open_driver: Arc<OpenDriver>,
    pub open_read_only_driver: Arc<OpenDriver>,
    pub open_search: Arc<OpenSearch>,
    pub open_local: Arc<OpenLocal>,
    pub open_object: Arc<OpenObject>,
    pub hydrate_object: Arc<HydrateObject>,
    pub close_object: Arc<CloseObject>,
}

impl fmt::Debug for OfflineStoreOperations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfflineStoreOperations")
            .finish_non_exhaustive()
    }
}

impl Default for OfflineStoreOperations {
    fn default() -> Self {
        Self::new()
    }
}

impl OfflineStoreOperations {
    /// The production constructors, the same ones a serving run uses. A test replaces one field to observe that
    /// seam.
    pub fn new() -> Self {
        let ServerOpeners {
            open_driver,
            open_local,
            open_object,
            open_search,
            ..
        } = ServerOpeners::new();
        Self {
            open_driver,
            open_read_only_driver: Arc::new(DatabaseFactory::create_read_only_driver),
            open_search,
            open_local,
            open_object,
            hydrate_object: Arc::new(|store, dirty_paths| store.hydrate(false, dirty_paths)),
            close_object: Arc::new(|store| {
                store.close();
                Ok(())
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Read as _, Write as _};
    use std::net::{Ipv4Addr, TcpListener};
    use std::path::Path;
    use std::thread::{self, JoinHandle};

    use plainbase_config::{StorageBackend, StorageConfig};
    use plainbase_domain::page::PageId;
    use plainbase_domain::repository::Stage;
    use plainbase_domain::root::{
        BindingEpoch, HistoryMode, RootBackend, RootName, RootedPath, RowsAtStart,
    };
    use plainbase_objectstore::{ObjectDirtyCheck, RowsAtStartProvider};

    use super::*;
    use crate::runtime::ContentRepositories;

    /// Answers exactly one request with a complete, empty bucket listing and returns its request line.
    fn empty_bucket() -> (String, JoinHandle<String>) {
        let listing = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/offline_store_operations/empty-list.xml"
        ));
        assert_eq!(listing.matches("<Contents>").count(), 0);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let peer = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{listing}",
                listing.len()
            )
            .unwrap();
            let request = String::from_utf8(request).unwrap();
            request.split("\r\n").next().unwrap().to_owned()
        });
        (endpoint, peer)
    }

    fn object_config(data_dir: &Path, endpoint: String) -> PlainbaseConfig {
        let mut config = PlainbaseConfig::new(
            data_dir.join("unused-content"),
            data_dir.to_path_buf(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.storage = StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some(endpoint),
            bucket: Some("docs".to_owned()),
            access_key_id: Some("k".to_owned()),
            secret_access_key: Some("s".to_owned()),
            ..StorageConfig::default()
        };
        config
    }

    /// An object store over an empty bucket whose mirror holds two files the bucket does not list.
    fn opened_over_empty_bucket(
        operations: &OfflineStoreOperations,
        data_dir: &Path,
    ) -> (
        Arc<ObjectContentStore<dyn ObjectStoreClient>>,
        JoinHandle<String>,
    ) {
        let mirror = data_dir.join("mirror");
        fs::create_dir_all(&mirror).unwrap();
        fs::write(mirror.join("dirty.md"), "# Saved, not yet listed\n").unwrap();
        fs::write(mirror.join("stale.md"), "# Deleted from the bucket\n").unwrap();
        let (endpoint, peer) = empty_bucket();
        let not_dirty: Arc<ObjectDirtyCheck> = Arc::new(|_| Ok(false));
        let no_rows: Arc<RowsAtStartProvider> = Arc::new(|| {
            Ok(RowsAtStart {
                rows: IndexSet::new(),
                binding_epoch: BindingEpoch::new(0),
            })
        });
        let store = (operations.open_object)(
            &object_config(data_dir, endpoint),
            IgnoreRules::default(),
            not_dirty,
            no_rows,
        )
        .unwrap();
        (store, peer)
    }

    #[test]
    fn offline_local_inputs_reuse_the_callers_ignore_rules() {
        let content_dir = PathBuf::from("/content");
        let ignore_rules = IgnoreRules::new(vec!["drafts/**".to_owned()]).unwrap();
        let root = Root::new(
            RootName::PRIMARY,
            RootBackend::Local {
                path: content_dir.clone(),
            },
            true,
            HistoryMode::Off,
        );

        let inputs = offline_local_store_inputs(
            &PlainbaseConfig::new(
                content_dir.clone(),
                PathBuf::from("/data"),
                "127.0.0.1".to_owned(),
                8080,
            ),
            &root,
            ignore_rules,
            ContentPathPolicy::all(),
            content_dir,
        );

        // A moved value has no identity to compare: the caller's glob, absent from fresh default rules,
        // shows the inputs carry the caller's rules.
        assert!(
            inputs
                .ignore_rules
                .is_ignored("page.md", "drafts/page.md")
                .unwrap()
        );
        assert!(
            !IgnoreRules::default()
                .is_ignored("page.md", "drafts/page.md")
                .unwrap()
        );
    }

    #[test]
    fn a_dirty_mark_set_after_construction_protects_its_file_at_hydration() {
        let data_dir = tempfile::tempdir().unwrap();
        let operations = OfflineStoreOperations::new();
        let repositories = ContentRepositories::new(Arc::new(
            DatabaseFactory::create_in_memory_driver().unwrap(),
        ));
        let (store, peer) = opened_over_empty_bucket(&operations, data_dir.path());

        repositories
            .dirty_pages
            .mark(
                PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b").unwrap(),
                &RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require("dirty.md").unwrap(),
                },
                "hash-a",
                Stage::Writing,
            )
            .unwrap();
        let dirty_paths = || {
            Ok(repositories
                .dirty_pages
                .all()?
                .into_iter()
                .map(|page| page.path.path)
                .collect())
        };
        (operations.hydrate_object)(&store, &dirty_paths).unwrap();
        (operations.close_object)(&store).unwrap();

        assert!(peer.join().unwrap().starts_with("GET /docs?"));
        let mirror = data_dir.path().join("mirror");
        assert!(mirror.join("dirty.md").exists());
        // The unmarked bucket-absent file shows this hydration does delete.
        assert!(!mirror.join("stale.md").exists());
    }

    #[test]
    fn a_dirty_journal_read_failure_fails_hydration() {
        let data_dir = tempfile::tempdir().unwrap();
        let operations = OfflineStoreOperations::new();
        let (store, peer) = opened_over_empty_bucket(&operations, data_dir.path());

        let failed = (operations.hydrate_object)(&store, &|| {
            Err(StoreError::new("dirty journal unreadable"))
        })
        .unwrap_err();
        (operations.close_object)(&store).unwrap();

        assert!(
            matches!(&failed, ObjectHydrateError::DirtyPaths(error) if error.to_string() == "dirty journal unreadable")
        );
        assert!(peer.join().unwrap().starts_with("GET /docs?"));
        let mirror = data_dir.path().join("mirror");
        assert!(mirror.join("dirty.md").exists());
        assert!(mirror.join("stale.md").exists());
    }
}
