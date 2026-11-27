//! Port of `WriteRestHarness.kt`.

use std::fmt;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use plainbase_domain::content::{ContentStore, TreePath};
use plainbase_domain::history::{CommitIdentity, HistoryError, HistoryProvider};
use plainbase_domain::kt;
use plainbase_domain::repository::IdMapRepository;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{IdProvider, WriteHistoryHook};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_http::RouteParts;
use plainbase_store::search::Fts5SearchProvider;
use plainbase_testkit::{IndexHarness, IndexHarnessOptions};
use tempfile::TempDir;

use super::rest::{BoxError, TestRouteOptions, rest_client, test_route_context};

pub type WriteStoreOverride<'a> =
    Box<dyn FnOnce(LocalContentStore) -> Result<Arc<dyn ContentStore>, BoxError> + 'a>;
pub type WriteHistoryFactory<'a> =
    Box<dyn FnOnce(&Path) -> Result<Arc<dyn HistoryProvider>, BoxError> + 'a>;

#[derive(Default)]
pub struct WriteRestOptions<'a> {
    pub enforced: bool,
    pub history_hook: Option<Arc<dyn WriteHistoryHook>>,
    pub id_provider: Option<Arc<dyn IdProvider>>,
    pub store_override: Option<WriteStoreOverride<'a>>,
    pub history_factory: Option<WriteHistoryFactory<'a>>,
}

impl fmt::Debug for WriteRestOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteRestOptions").finish_non_exhaustive()
    }
}

/// Owns a private fixture copy so mutating requests never write into the source fixture.
pub struct WriteRestHarness {
    pub index: IndexHarness,
    pub history: Arc<dyn HistoryProvider>,
    root: TempDir,
}

impl fmt::Debug for WriteRestHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteRestHarness")
            .field("root", &self.root.path())
            .finish_non_exhaustive()
    }
}

impl WriteRestHarness {
    /// Seed durable bindings before rebuilding. The route parts are returned separately so the
    /// mounted router can be dropped before the fixture closes its databases.
    pub fn new(
        fixture_root: &Path,
        seed: impl FnOnce(&dyn IdMapRepository) -> Result<(), BoxError>,
        options: WriteRestOptions<'_>,
    ) -> Result<(Self, RouteParts), BoxError> {
        let root = tempfile::Builder::new()
            .prefix("plainbase-write-root")
            .tempdir()?;
        let history = match options.history_factory {
            Some(factory) => factory(root.path())?,
            None => Arc::new(NoOpHistoryProvider) as Arc<dyn HistoryProvider>,
        };
        let local = LocalContentStore::new(root.path().to_owned())?;
        let store = match options.store_override {
            Some(wrap) => wrap(local)?,
            None => Arc::new(local) as Arc<dyn ContentStore>,
        };
        // One store instance backs the scan, route and pipeline. A wrapper can inject a write
        // or rebuild failure while keeping real reads and the real published snapshot.
        let index = IndexHarness::with_options(
            root.path(),
            IndexHarnessOptions {
                content_store: Some(store),
                history: Some(history.clone()),
                ..IndexHarnessOptions::default()
            },
        )?;
        let harness = Self {
            index,
            history,
            root,
        };
        let initialized = catch_unwind(AssertUnwindSafe(|| {
            copy_tree(fixture_root, harness.root())?;
            seed(harness.index.id_map.as_ref())?;
            // Prepare the fixture's own repository before the first rebuild reads last commits.
            harness.history.prepare()?;
            harness.index.builder.rebuild()?;
            let hook = options
                .history_hook
                .unwrap_or_else(|| Arc::new(CommitToHistory(harness.history.clone())));
            let write_pipeline = harness.index.write_pipeline(Some(hook), None, None);
            test_route_context(
                &harness.index,
                harness.search_provider().clone(),
                TestRouteOptions {
                    enforced: options.enforced,
                    write_pipeline: Some(write_pipeline),
                    history: harness.history.clone(),
                    id_provider: options.id_provider,
                    ..TestRouteOptions::default()
                },
            )
        }));
        let failure = match initialized {
            Ok(Ok(services)) => return Ok((harness, services)),
            Ok(Err(error)) => Ok(Err(error)),
            Err(payload) => Err(payload),
        };
        finish_write_test(failure, harness.close())
    }

    pub fn root(&self) -> &Path {
        self.root.path()
    }

    pub fn search_provider(&self) -> &Arc<Fts5SearchProvider> {
        &self.index.search_provider
    }

    /// Read on-disk bytes for fidelity assertions, without going back through the route.
    pub fn disk_bytes(&self, relative_path: &str) -> io::Result<Vec<u8>> {
        fs::read(self.root().join(relative_path))
    }

    pub fn close(self) -> Result<(), BoxError> {
        let closed = self.index.close();
        let removed = self.root.close();
        closed?;
        Ok(removed?)
    }
}

struct CommitToHistory(Arc<dyn HistoryProvider>);

impl WriteHistoryHook for CommitToHistory {
    fn commit(
        &self,
        _root: &RootName,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Ok(self
            .0
            .commit(path, bytes, author, committer)?
            .map(|commit| commit.sha))
    }
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        let file_type = entry.file_type()?;
        let is_dir = file_type.is_dir()
            || (file_type.is_symlink()
                && fs::metadata(&source).is_ok_and(|metadata| metadata.is_dir()));
        if is_dir {
            match fs::create_dir(&target) {
                Ok(()) => {}
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && fs::symlink_metadata(&target)?.is_dir() => {}
                Err(error) => return Err(error),
            }
            // The fixture walk never follows directory links, even though the directory check does.
            if file_type.is_dir() {
                copy_tree(&source, &target)?;
            }
        } else {
            let mut source = fs::File::open(&source)?;
            // fs::copy refused a non-regular source (a link to /dev/zero would never end); keep that.
            if !source.metadata()?.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "the source path is not a file",
                ));
            }
            let mut target = fs::File::create_new(&target)?;
            io::copy(&mut source, &mut target)?;
            target.set_permissions(source.metadata()?.permissions())?;
        }
    }
    Ok(())
}

/// Runs the selected route slice over a freshly copied write fixture.
pub fn write_rest_test<T>(
    fixture_root: &Path,
    seed: impl FnOnce(&dyn IdMapRepository) -> Result<(), BoxError>,
    options: WriteRestOptions<'_>,
    mount: impl FnOnce(RouteParts) -> Router,
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let (harness, services) = WriteRestHarness::new(fixture_root, seed, options)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let router = write_client(mount(services))?;
        runtime.block_on(block(router, &harness))
    }));
    // The runtime joins admitted work before the databases and the private content tree close.
    finish_write_test(outcome, harness.close())
}

fn finish_write_test<T>(
    outcome: std::thread::Result<Result<T, BoxError>>,
    closed: Result<(), BoxError>,
) -> Result<T, BoxError> {
    match (outcome, closed) {
        (Ok(Ok(value)), closed) => closed.map(|()| value),
        (Ok(Err(error)), Ok(())) => Err(error),
        (Ok(Err(error)), Err(close)) => Err(format!(
            "{}\nclosing write REST fixture also failed: {}",
            kt::error_chain(error.as_ref()),
            kt::error_chain(close.as_ref()),
        )
        .into()),
        (Err(payload), Ok(())) => resume_unwind(payload),
        (Err(payload), Err(close)) => {
            let close = kt::error_chain(close.as_ref());
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied());
            match message {
                Some(message) => {
                    panic!("{message}\nclosing write REST fixture also failed: {close}")
                }
                // A non-text payload resumes unchanged; the close failure goes to the captured test output.
                None => {
                    eprintln!("closing write REST fixture also failed: {close}");
                    resume_unwind(payload)
                }
            }
        }
    }
}

/// Exposes raw responses, including redirects, through the common in-process REST layers.
pub fn write_client(router: Router) -> Result<Router, BoxError> {
    rest_client(router)
}
