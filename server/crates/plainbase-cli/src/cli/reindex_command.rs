//! The offline `reindex` command: rebuilds search with an atomic generation swap.

use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Parser;
use indexmap::{IndexMap, IndexSet};
use plainbase_config::{
    ConfigBootInspector, ConfigLoader, InvocationInputs, PlainbaseConfig, StorageBackend,
};
use plainbase_domain::compat::error_chain;
use plainbase_domain::content::{ContentPathPolicy, ContentStore};
use plainbase_domain::page::PageIndex;
use plainbase_domain::root::{
    BindingEpoch, Root, RootName, RootRegistry, RootStores, RootedPath, RowsAtStart,
};
use plainbase_domain::service::{SearchIndexer, SectionSplitter};
use plainbase_fs::{DataDirLock, IgnoreRules, Marker, content_policies};
use plainbase_store::search::{Fts5SearchProvider, SearchDb, SearchDbCleanupFailure};

use crate::cli::{CommandOutput, CommandOutputError, TailKind, parse_tail};
use crate::index_support;
use crate::lifecycle::OfflineStoreResources;
use crate::runtime::{
    ContentRepositories, IndexRuntimeFactory, IndexRuntimeInputs, OfflineStoreOperations,
    RootStoreFactory, offline_local_store_inputs,
};

type BoxError = Box<dyn Error + Send + Sync>;
type RunResult<T> = Result<T, RunFailure>;

const USAGE: &str = "usage: plainbase reindex";

#[derive(Parser)]
#[command(
    name = "plainbase reindex",
    about = "Rebuild the search index while the server is stopped."
)]
struct ReindexArgs;

/// Wraps each root's freshly opened store on the way into the page pass.
/// A root can answer the preflight probe and then disappear during the scan.
pub type StoreDecorator<'a> =
    dyn Fn(&RootName, Arc<dyn ContentStore>) -> Arc<dyn ContentStore> + 'a;

/// Rebuilds search offline using the same atomic generation swap as the live reindex endpoint.
/// The page pass keeps checkpoint publication for aliases across downtime moves. Search publishes
/// only after that pass produces a section for every configured root.
/// A running server owns the state-directory lock. Its endpoint serializes reindex with live updates.
#[derive(Debug)]
pub struct ReindexCommand;

impl ReindexCommand {
    pub(super) fn help_command() -> clap::Command {
        <ReindexArgs as clap::CommandFactory>::command()
    }

    /// Loads the same operator config as `serve` before parsing the tail, so a file-only object
    /// backend reindexes its hydrated mirror. Unexpected config-loading errors reach the caller.
    pub fn run_as_main(args: &[OsString], output: &dyn CommandOutput) -> Result<i32, BoxError> {
        let inputs = InvocationInputs::capture()?;
        let mut delivered = Ok(());
        let config = ConfigLoader::load_for_command(
            "reindex",
            |line| delivered = output.error(&line),
            || inputs.load(),
        )?;
        delivered?;
        let Some(config) = config else {
            return Ok(1);
        };
        Ok(Self::run(args, &config, output)?)
    }

    /// Returns 0 on success, 1 on an operational failure and 2 for an invalid tail.
    ///
    /// # Errors
    ///
    /// Returns the output error if the invalid-tail usage message could not be written.
    pub fn run(
        args: &[OsString],
        config: &PlainbaseConfig,
        output: &dyn CommandOutput,
    ) -> Result<i32, CommandOutputError> {
        Self::run_with_decorator(args, config, &|_, store| store, output)
    }

    #[doc(hidden)]
    pub fn run_with_decorator(
        args: &[OsString],
        config: &PlainbaseConfig,
        decorate: &StoreDecorator<'_>,
        output: &dyn CommandOutput,
    ) -> Result<i32, CommandOutputError> {
        Self::run_with_operations(
            args,
            config,
            decorate,
            output,
            &OfflineStoreOperations::new(),
        )
    }

    #[doc(hidden)]
    pub fn run_with_operations(
        args: &[OsString],
        config: &PlainbaseConfig,
        decorate: &StoreDecorator<'_>,
        output: &dyn CommandOutput,
        operations: &OfflineStoreOperations,
    ) -> Result<i32, CommandOutputError> {
        if let Err(error) = parse_tail::<ReindexArgs>(None, args, TailKind::Empty) {
            if error.kind() == clap::error::ErrorKind::DisplayHelp {
                output.result(error.to_string().trim_end_matches('\n'), true)?;
                return Ok(0);
            }
            output.error(USAGE)?;
            return Ok(2);
        }
        let result = contain(|| {
            ConfigBootInspector::require_content_dir(config)?;
            OfflineReindex {
                config,
                decorate,
                output,
                operations,
            }
            .reindex()
        });
        Ok(match result {
            Ok(()) => 0,
            Err(failure) => log_failure(failure),
        })
    }
}

struct OfflineReindex<'a> {
    config: &'a PlainbaseConfig,
    decorate: &'a StoreDecorator<'a>,
    output: &'a dyn CommandOutput,
    operations: &'a OfflineStoreOperations,
}

impl OfflineReindex<'_> {
    fn reindex(&self) -> RunResult<()> {
        let config = self.config;
        let operations = self.operations;
        // SQLite locking alone would let this process publish an older generation over a live server's.
        let Some(lock) = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)? else {
            self.output.error(&format!(
                "reindex: a Plainbase server is holding {} - stop it, or use POST /api/v1/admin/reindex on the running server unless it is in public mode",
                config.data_dir.display(),
            ))?;
            return Err(Refusal::Locked(config.data_dir.clone()).into());
        };
        with_close(
            lock,
            |_| {
                let driver = Arc::new((operations.open_driver)(&config.app_database_path())?);
                with_close(
                    driver,
                    |driver| {
                        let search =
                            Arc::new((operations.open_search)(&config.search_database_path())?);
                        with_close(
                            search,
                            |search| {
                                let resources = OfflineStoreResources::new(Arc::clone(
                                    &operations.close_object,
                                ));
                                let snapshot = with_close(
                                    resources,
                                    |resources| {
                                        self.rebuild_search_index(
                                            ContentRepositories::new(Arc::clone(driver)),
                                            search,
                                            resources,
                                        )
                                        .map_err(Into::into)
                                    },
                                    |mut resources| resources.close(),
                                )?;
                                self.output.result(&summary(&snapshot, config), true)?;
                                Ok(())
                            },
                            |search| search.close(),
                        )
                    },
                    |driver| driver.close(),
                )
            },
            DataDirLock::release,
        )
    }

    fn rebuild_search_index(
        &self,
        repositories: ContentRepositories,
        search: &Arc<SearchDb>,
        resources: &mut OfflineStoreResources,
    ) -> Result<Arc<PageIndex>, BoxError> {
        let config = self.config;
        let registry = Arc::new(RootRegistry::of(config.roots.list().to_vec())?);
        let ignore_rules = IgnoreRules::default();
        let policies = content_policies(
            &registry,
            config.main_content_root(),
            &config.data_dir,
            &ignore_rules,
        )?;
        let stores = self.open_stores(
            &registry,
            &repositories,
            &policies,
            &ignore_rules,
            resources,
        )?;
        require_every_root_available(&registry, &stores, self.output)?;

        let support = index_support(&repositories)?;
        let retired_ids = Arc::clone(&repositories.id_map);
        let search_indexer = Arc::new(SearchIndexer::new(
            Arc::new(Fts5SearchProvider::new(Arc::clone(search))),
            SectionSplitter,
            move || retired_ids.retired_unbound_ids(),
            move |id| repositories.id_map.is_retired_unbound(id),
            policies.clone(),
        ));
        let builder = IndexRuntimeFactory::offline_reindex(
            IndexRuntimeInputs {
                registry: Arc::clone(&registry),
                policies,
                stores,
                support,
                retirements: repositories.retirements,
                search_indexer: Some(search_indexer),
            },
            None,
        )?;
        // The offline page pass publishes checkpoints without incremental search sync. The explicit
        // generation swap follows the coverage check, so an incomplete pass leaves search intact.
        let snapshot = builder.rebuild()?;
        require_complete_generation(&registry, &snapshot, self.output)?;
        builder.rebuild_search_index()?;
        Ok(snapshot)
    }

    fn open_stores(
        &self,
        registry: &RootRegistry,
        repositories: &ContentRepositories,
        policies: &IndexMap<RootName, Arc<ContentPathPolicy>>,
        ignore_rules: &IgnoreRules,
        resources: &mut OfflineStoreResources,
    ) -> Result<RootStores, BoxError> {
        let config = self.config;
        let operations = self.operations;
        let open_local = |root: &Root, path: &Path| {
            let policy = policies
                .get(&root.name)
                .ok_or_else(|| Refusal::MissingPolicy(root.name.clone()))?;
            Ok::<_, BoxError>((operations.open_local)(offline_local_store_inputs(
                config,
                root,
                ignore_rules.clone(),
                Arc::clone(policy),
                path.to_owned(),
            ))?)
        };
        let primary_root = registry.primary();
        let mut primary = RootStoreFactory::primary(
            config.storage.backend,
            || open_local(primary_root, config.main_content_root()),
            || {
                let dirty_check = Arc::clone(&repositories.dirty_pages);
                let store = resources.own_object((operations.open_object)(
                    config,
                    ignore_rules.clone(),
                    Arc::new(move |path| {
                        dirty_check.is_dirty(&RootedPath {
                            root: RootName::PRIMARY,
                            path: path.clone(),
                        })
                    }),
                    // The offline pass has no observation source that could prove absence.
                    Arc::new(|| {
                        Ok(RowsAtStart {
                            rows: IndexSet::new(),
                            binding_epoch: BindingEpoch::new(0),
                        })
                    }),
                )?)?;
                // Own the raw client before hydration or decoration, either of which can fail.
                (operations.hydrate_object)(&store, &|| {
                    Ok(repositories
                        .dirty_pages
                        .all()?
                        .into_iter()
                        .map(|entry| entry.path.path)
                        .collect())
                })?;
                Ok(store)
            },
        )?;
        primary.store = (self.decorate)(&primary_root.name, primary.store);
        // Construction opens the primary first. The builder uses registry order for indexing.
        RootStoreFactory::roots(registry, primary, |root| {
            let path = root
                .local_path()
                .ok_or_else(|| Refusal::ExtraMustBeLocal(root.name.clone()))?;
            Ok((self.decorate)(&root.name, open_local(root, path)?))
        })
    }
}

fn require_every_root_available(
    registry: &RootRegistry,
    stores: &RootStores,
    output: &dyn CommandOutput,
) -> Result<(), BoxError> {
    // Collect every result before printing, so the refusal lists the unavailable roots in config order.
    let mut missing = Vec::new();
    for root in registry.roots() {
        if !stores.get(&root.name)?.available()? {
            missing.push(root);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    for root in &missing {
        output.error(&format!(
            "reindex: root '{}' is not available ({})",
            root.name,
            root_location(root)
        ))?;
    }
    output.error("reindex: refusing to rebuild - offline reindex requires every configured root to be available. Restore the path(s), or remove the root(s) from the roots {} block if they are gone for good.")?;
    Err(Refusal::Unavailable(root_names(&missing)).into())
}

fn require_complete_generation(
    registry: &RootRegistry,
    snapshot: &PageIndex,
    output: &dyn CommandOutput,
) -> Result<(), BoxError> {
    // Preflight cannot see a root disappear during the pass. A fresh command has no previous
    // in-memory section to carry, even though unretired rows could survive a search rebuild.
    let indexed: IndexSet<_> = snapshot
        .sections()
        .iter()
        .map(|section| &section.root)
        .collect();
    let missing: Vec<_> = registry
        .roots()
        .iter()
        .filter(|root| !indexed.contains(&root.name))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    for root in &missing {
        output.error(&format!(
            "reindex: root '{}' went away while it was being indexed ({})",
            root.name,
            root_location(root)
        ))?;
    }
    output.error(&format!(
        "reindex: refusing to rebuild - the page pass covers {} of {} configured root(s). The previous search generation is unchanged; the page pass may already have updated content or application metadata. Restore the path(s) and run it again.",
        indexed.len(), registry.roots().len(),
    ))?;
    Err(Refusal::Incomplete(root_names(&missing)).into())
}

fn root_location(root: &Root) -> std::borrow::Cow<'_, str> {
    root.local_path()
        .map_or("object backend".into(), Path::to_string_lossy)
}

fn root_names(roots: &[&Root]) -> String {
    roots
        .iter()
        .map(|root| root.name.value())
        .collect::<Vec<_>>()
        .join(", ")
}

fn summary(snapshot: &PageIndex, config: &PlainbaseConfig) -> String {
    let pages = snapshot.pages().len();
    let sections = snapshot.sections();
    // Existing single-root scripts get the original line. A multi-root result reports the whole swap.
    if sections.len() <= 1 {
        let path = match config.storage.backend {
            StorageBackend::Local => config.main_content_root().to_owned(),
            StorageBackend::Object => config.data_dir.join("mirror"),
        };
        return format!(
            "reindex: rebuilt the search index for {pages} page(s) under {}",
            path.display()
        );
    }
    let breakdown = sections
        .iter()
        .map(|section| format!("{} ({})", section.root, section.pages.len()))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "reindex: rebuilt the search index for {pages} page(s) across {} roots: {breakdown}",
        sections.len()
    )
}

#[derive(Debug)]
enum Refusal {
    Locked(PathBuf),
    MissingPolicy(RootName),
    ExtraMustBeLocal(RootName),
    Unavailable(String),
    Incomplete(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked(dir) => write!(
                f,
                "DATA_DIR {} is locked by a running server",
                dir.display()
            ),
            Self::MissingPolicy(root) => write!(f, "no content path policy for root '{root}'"),
            Self::ExtraMustBeLocal(root) => write!(f, "extra root '{root}' must be local-backed"),
            Self::Unavailable(roots) => write!(f, "configured root(s) not available: {roots}"),
            Self::Incomplete(roots) => write!(f, "root(s) missing from the rebuilt index: {roots}"),
        }
    }
}

impl Error for Refusal {}

struct RunFailure {
    primary: BoxError,
    suppressed: Vec<BoxError>,
}

impl<E: Into<BoxError>> From<E> for RunFailure {
    fn from(error: E) -> Self {
        Self {
            primary: error.into(),
            suppressed: Vec::new(),
        }
    }
}

fn contain<T>(body: impl FnOnce() -> RunResult<T>) -> RunResult<T> {
    match panic::catch_unwind(AssertUnwindSafe(body)) {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("reindex panicked");
            Err(message.to_owned().into())
        }
    }
}

fn with_close<R, T, E: Into<BoxError>>(
    mut resource: R,
    body: impl FnOnce(&mut R) -> RunResult<T>,
    close: impl FnOnce(R) -> Result<(), E>,
) -> RunResult<T> {
    // Close at each scope boundary even during unwinding. A close failure follows an existing
    // failure in the diagnostic, and replaces a successful result if it is the first failure.
    let result = contain(|| body(&mut resource));
    let close_result = contain(|| close(resource).map_err(RunFailure::from));
    match (result, close_result) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(close)) => Err(close),
        (Err(failure), Ok(())) => Err(failure),
        (Err(mut failure), Err(close)) => {
            failure.suppressed.push(close.primary);
            Err(failure)
        }
    }
}

fn log_failure(failure: RunFailure) -> i32 {
    log_failure_entry(failure.primary.as_ref(), "reindex failed");
    for suppressed in failure.suppressed {
        log_failure_entry(suppressed.as_ref(), "reindex cleanup failed");
    }
    1
}

fn log_failure_entry(error: &(dyn Error + 'static), message: &str) {
    tracing::error!(error = %error_chain(error), "{message}");
    for cause in std::iter::successors(Some(error), |&cause| cause.source()) {
        if let Some(cleanup) = cause.downcast_ref::<SearchDbCleanupFailure>() {
            for suppressed in &cleanup.suppressed {
                log_failure_entry(suppressed.as_ref(), "reindex cleanup failed");
            }
        }
    }
}
