//! The constructor seams a serving run uses to open its databases and stores.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::ContentPathPolicy;
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::RootName;
use plainbase_domain::service::RootStoreError;
use plainbase_fs::{IgnoreRules, LocalContentStore, WatchBackendFactory};
use plainbase_objectstore::{
    ObjectContentStore, ObjectDirtyCheck, ObjectStoreBuildError, ObjectStoreClient,
    RowsAtStartProvider,
};
use plainbase_store::app_db::{AppDb, DatabaseFactory};
use plainbase_store::search::SearchDb;

use crate::runtime::RootStoreFactory;

/// Opens the app database at a path.
pub type OpenDriver = dyn Fn(&Path) -> Result<AppDb, StoreError> + Send + Sync;

/// Builds one root's local store from its prepared inputs.
pub type OpenLocal = dyn Fn(LocalStoreInputs) -> io::Result<Arc<LocalContentStore>> + Send + Sync;

/// Builds the object-backed primary. Hydration takes the live dirty-journal reader as its own argument, so
/// construction takes only the per-path check polling uses.
pub type OpenObject = dyn Fn(
        &PlainbaseConfig,
        IgnoreRules,
        Arc<ObjectDirtyCheck>,
        Arc<RowsAtStartProvider>,
    ) -> Result<Arc<ObjectContentStore<dyn ObjectStoreClient>>, ObjectStoreBuildError>
    + Send
    + Sync;

/// Opens the search database at a path.
pub type OpenSearch = dyn Fn(&Path) -> Result<SearchDb, StoreError> + Send + Sync;

/// Publishes that a store's own probe found its root gone, before the store answers root loss.
pub type RootUnavailableCallback = dyn Fn() + Send + Sync;

/// Announces a populated replacement tree at the root's path. A failure is returned by the probe that rebound.
pub type IdentityRebindCallback = dyn Fn() -> Result<(), RootStoreError> + Send + Sync;

/// Inputs kept typed at the LOCAL constructor boundary so later lifecycle tests can observe a real store.
#[derive(Clone)]
pub struct LocalStoreInputs {
    pub root: PathBuf,
    pub ignore_rules: IgnoreRules,
    pub exclusions: Vec<PathBuf>,
    pub root_name: RootName,
    pub on_root_unavailable: Arc<RootUnavailableCallback>,
    pub on_identity_rebind: Arc<IdentityRebindCallback>,
    pub policy: Arc<ContentPathPolicy>,
    /// The application state directory, where the store keeps its private watch sentinels.
    pub data_dir: PathBuf,
    /// Opens the store's watches in place of the native backend.
    pub watch_backend: Option<Arc<WatchBackendFactory>>,
}

impl fmt::Debug for LocalStoreInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalStoreInputs")
            .field("root", &self.root)
            .field("exclusions", &self.exclusions)
            .field("root_name", &self.root_name)
            .field("data_dir", &self.data_dir)
            .finish_non_exhaustive()
    }
}

/// The finite set of real constructor seams used by one serving run.
pub struct ServerOpeners {
    pub open_driver: Arc<OpenDriver>,
    pub open_local: Arc<OpenLocal>,
    pub open_object: Arc<OpenObject>,
    pub open_search: Arc<OpenSearch>,
    pub open_discussion_backend: Arc<WatchBackendFactory>,
}

impl fmt::Debug for ServerOpeners {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerOpeners").finish_non_exhaustive()
    }
}

impl Default for ServerOpeners {
    fn default() -> Self {
        Self::new()
    }
}

impl ServerOpeners {
    /// The production constructors. A test replaces one field to observe that seam.
    pub fn new() -> Self {
        Self {
            open_driver: Arc::new(DatabaseFactory::create_driver),
            open_local: Arc::new(|inputs| RootStoreFactory::local(inputs).map(Arc::new)),
            open_object: Arc::new(|config, ignore_rules, is_dirty, rows_at_start| {
                RootStoreFactory::object_store(config, ignore_rules, is_dirty, rows_at_start)
                    .map(Arc::new)
            }),
            open_search: Arc::new(SearchDb::new),
            open_discussion_backend: Arc::new(plainbase_fs::native_watch_backend),
        }
    }
}
