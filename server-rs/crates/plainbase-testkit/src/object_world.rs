//! Object store fixtures.

use std::error::Error;
use std::fmt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_domain::compat::SystemClock;
use plainbase_domain::content::{ContentStore, TreePath, TreePathError};
use plainbase_domain::history::HistoryProvider;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{
    IdMapRepository, PageCheckpointRepository, RetirementRepository, StoreError,
};
use plainbase_domain::root::{
    BindingLatch, BindingRef, BindingStatus, HistoryMode, Root, RootAvailability, RootBackend,
    RootBinding, RootLimbo, RootName, RowsAtStart,
};
use plainbase_domain::service::{IndexBuilder, IndexBuilderSource};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_objectstore::{
    MirrorState, ObjectContentStore, ObjectContentStoreOptions, ObjectIo, ObjectStoreClient,
};
use plainbase_store::sqldelight::{
    SqlDelightIdMapRepository, SqlDelightRetirementRepository, SqlDelightRootTopologyRepository,
};
use tempfile::TempDir;

use crate::{AbsenceBuilderOptions, AbsenceWorld};

type FixtureResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// One object-backed installation across repeated process boots.
///
/// The database, mirror and ETags survive a boot. The store, LIST generation, observation
/// epoch and builder start fresh. An unchanged binding can still be unresolved after a restart,
/// so each fresh builder checks the same durable latch before applying a LIST's evidence.
#[derive(Debug)]
pub struct ObjectAbsenceWorld {
    store: Option<Arc<ObjectContentStore<dyn ObjectStoreClient>>>,
    absence: AbsenceWorld,
    mirror_root: PathBuf,
    data_dir: TempDir,
}

#[derive(Debug)]
pub struct ObjectWorldNotBooted;

impl fmt::Display for ObjectWorldNotBooted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("object absence world has not booted")
    }
}

impl Error for ObjectWorldNotBooted {}

impl ObjectAbsenceWorld {
    pub fn new() -> FixtureResult<Self> {
        let mut temp = tempfile::Builder::new();
        // Match the JVM's owner-only temporary directory on POSIX filesystems.
        #[cfg(unix)]
        temp.permissions(std::fs::Permissions::from_mode(0o700));
        let data_dir = temp.prefix("pb-object-absence").tempdir()?;
        let mirror_root = data_dir.path().join("mirror");
        let root = Root::new(
            RootName::PRIMARY,
            RootBackend::Object {
                bucket: "docs".to_owned(),
                prefix: String::new(),
            },
            true,
            HistoryMode::Off,
        );
        Ok(Self {
            store: None,
            absence: AbsenceWorld::single_root(root)?,
            mirror_root,
            data_dir,
        })
    }

    pub fn mirror_root(&self) -> &Path {
        &self.mirror_root
    }

    pub fn id_map(&self) -> &Arc<SqlDelightIdMapRepository> {
        &self.absence.id_map
    }

    pub fn retirements(&self) -> &Arc<SqlDelightRetirementRepository> {
        &self.absence.retirements
    }

    pub fn topology(&self) -> Arc<SqlDelightRootTopologyRepository> {
        self.absence.topology()
    }

    pub fn checkpoints(&self) -> &Arc<dyn PageCheckpointRepository> {
        &self.absence.checkpoints
    }

    /// Object absence tests read the limbo count and current set through this accessor.
    pub fn limbo(&self) -> &Arc<RootLimbo> {
        &self.absence.limbo
    }

    /// The real hybrid from the most recent boot, available for explicit polling between rebuilds.
    pub fn store(
        &self,
    ) -> Result<&Arc<ObjectContentStore<dyn ObjectStoreClient>>, ObjectWorldNotBooted> {
        self.store.as_ref().ok_or(ObjectWorldNotBooted)
    }

    /// The client and configured binding are independent so tests can supply a healthy wrong bucket.
    pub fn boot(
        &mut self,
        bucket: Arc<dyn ObjectStoreClient>,
        binding: RootBinding,
        hydrate: bool,
    ) -> FixtureResult<IndexBuilder> {
        let mut options = ObjectContentStoreOptions::new(
            self.mirror_root.clone(),
            binding.clone(),
            String::new(),
            Duration::from_secs(3600),
            Arc::new(|_| Ok(false)),
        );
        let id_map = self.id_map().clone();
        let retirements = self.retirements().clone();
        options.rows_at_start = Arc::new(move || rows_of_main(&id_map, &retirements));

        let mirror = LocalContentStore::new(self.mirror_root.clone())?;
        let state = MirrorState::new(self.data_dir.path().join("mirror-state"));
        let store = Arc::new(ObjectContentStore::new(
            bucket,
            Arc::new(ObjectIo::new()?),
            Arc::new(mirror),
            Arc::new(state),
            options,
        )?);
        self.absence.restart();
        self.store = Some(store.clone());
        // Record the binding before the first LIST. Untrusted bindings must fetch their own
        // witness bytes even if another bucket happened to use the same opaque ETags.
        if BindingLatch::new(self.topology()).observe(&RootName::PRIMARY, &binding)?
            != BindingStatus::Trusted
        {
            store.rebind();
        }
        if hydrate {
            store.hydrate(false, || Ok(IndexSet::new()))?;
        }
        self.builder()
    }

    /// A fresh builder in the current process, with the real hybrid and fail-closed no-op history.
    pub fn builder(&self) -> FixtureResult<IndexBuilder> {
        self.builder_with(Arc::new(NoOpHistoryProvider), None)
    }

    /// A scan/read wrapper never replaces the real hybrid's generation authority. Supplying
    /// history lets a test verify that the object backend never uses Git as its absence oracle.
    pub fn builder_with(
        &self,
        history: Arc<dyn HistoryProvider>,
        content_store: Option<Arc<dyn ContentStore>>,
    ) -> FixtureResult<IndexBuilder> {
        let store = self.store()?;
        let source = IndexBuilderSource {
            root: self.absence.primary().clone(),
            store: content_store.unwrap_or_else(|| store.clone()),
            history,
            manifests: Some(store.clone()),
        };
        Ok(self.absence.builder(
            vec![source],
            AbsenceBuilderOptions {
                durable_topology: true,
                // A root marked unavailable by a previous builder must be probed anew.
                availability: Some(Arc::new(RootAvailability::new(Arc::new(SystemClock)))),
                ..AbsenceBuilderOptions::default()
            },
        )?)
    }

    /// The primary root's durable rows and the epoch for the LIST boundary.
    pub fn rows_of_main(&self) -> Result<RowsAtStart, StoreError> {
        rows_of_main(self.id_map(), self.retirements())
    }

    /// Closes the app database before removing the mirror and its persisted ETags.
    pub fn close(self) -> FixtureResult<()> {
        drop(self.store);
        self.absence.close()?;
        // The JVM fixture attempts directory removal and ignores a false deletion result.
        let _ = self.data_dir.close();
        Ok(())
    }
}

fn rows_of_main(
    id_map: &SqlDelightIdMapRepository,
    retirements: &SqlDelightRetirementRepository,
) -> Result<RowsAtStart, StoreError> {
    // Read the epoch first so a bind between the reads invalidates this stamp at proof apply.
    let binding_epoch = retirements.binding_epoch(&RootName::PRIMARY)?;
    // Keep repository iteration order because it determines the proof's retirement order.
    let rows = id_map
        .bindings()?
        .into_iter()
        .filter(|binding| binding.path.root == RootName::PRIMARY)
        .map(|binding| BindingRef {
            path: binding.path.path,
            id: binding.id,
        })
        .collect();
    Ok(RowsAtStart {
        rows,
        binding_epoch,
    })
}

/// UTF-8 fixture bytes that carry their own identity, so a LIST-less mirror can witness it.
pub fn materialized_page(id: PageId, title: &str) -> Vec<u8> {
    format!("---\nid: {id}\n---\n\n# {title}\n\nbody\n").into_bytes()
}

/// Seeds a fake bucket through its test-only seeding hook and returns the page's identity.
pub fn seed_page(
    path: &str,
    id: PageId,
    title: Option<&str>,
    seed: impl FnOnce(&str, &[u8]),
) -> PageId {
    seed(path, &materialized_page(id, title.unwrap_or(path)));
    id
}

pub fn page(path: &str) -> Result<TreePath, TreePathError> {
    TreePath::require(path)
}
