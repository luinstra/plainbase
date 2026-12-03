//! Port of `server/src/main/kotlin/com/plainbase/frameworks/cli/AdoptCommand.kt`.

use std::any::Any;
use std::error::Error;
use std::ffi::OsString;
use std::fmt::{self, Write};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::Parser;
use indexmap::IndexSet;
use plainbase_config::{ConfigLoader, InvocationInputs, PlainbaseConfig, StorageBackend};
use plainbase_domain::compat::{SystemClock, error_chain};
use plainbase_domain::content::ContentStore;
use plainbase_domain::model::IdentityIssue;
use plainbase_domain::root::{
    BindingEpoch, Root, RootAvailability, RootName, RootRegistry, RootStores, RootedPath,
    RowsAtStart,
};
use plainbase_domain::service::{
    AdoptionPass, AdoptionPassError, AdoptionPassPorts, AdoptionPassSource, CitationFactory,
    Disposition, FrontmatterPatcher, Mode, PageIdentityService, Plan, Report, RootLossClassifier,
    RootStoreError, UuidV7IdProvider,
};
use plainbase_fs::{DataDirLock, IgnoreRules, Marker, content_policies};
use plainbase_objectstore::{ObjectContentStore, ObjectStoreClient};
use plainbase_store::sqldelight::AppDb;

use crate::cli::argv::{TailKind, parse_tail};
use crate::cli::{CommandOutput, CommandOutputError, WriteIntent};
use crate::lifecycle::OfflineStoreResources;
use crate::runtime::{
    ContentRepositories, ObjectDirtyPaths, OfflineStoreOperations, RootStoreFactory,
    offline_local_store_inputs,
};

type BoxError = Box<dyn Error + Send + Sync>;

/// Adopt requires every configured extra root to use local storage.
#[derive(Debug, PartialEq, Eq)]
pub struct ExtraRootNotLocal {
    pub root: RootName,
}

impl fmt::Display for ExtraRootNotLocal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "extra root '{}' must be local-backed", self.root)
    }
}

impl Error for ExtraRootNotLocal {}

/// Every configured root must be available. A skipped root would leave its identities in the
/// database alone and lose its permalinks and citations if that database were lost.
///
/// A single read-only plan sees all roots before any write, so each within-root duplicate is
/// resolved against the whole tree. Writes compare against the exact planned bytes. If a root
/// disappears or a page changes, adoption stops without recreating or overwriting that page.
/// An id may already be recorded in the database. Restore the root or let the tree settle and
/// run again to repair the file. Adoption is idempotent and deletes no pages.
///
/// Results and refusals have separate channels. Each checked intent is flushed before its write,
/// so an interrupted run can be reconciled against the transcript.
#[derive(Debug)]
pub struct AdoptCommand;

#[derive(Debug, Parser)]
#[command(
    name = "plainbase adopt",
    about = "Record stable identities for existing pages."
)]
struct AdoptArgs {
    /// Write missing page IDs into the Markdown files.
    #[arg(long)]
    write_ids: bool,
    /// Preview the page ID writes without changing files or state.
    #[arg(long, requires = "write_ids")]
    dry_run: bool,
}

impl AdoptCommand {
    pub(super) fn help_command() -> clap::Command {
        <AdoptArgs as clap::CommandFactory>::command()
    }

    /// Loads the same operator configuration as serve before interpreting arguments. The configured
    /// object backend must take precedence over any local content directory.
    pub fn run_as_main(args: &[OsString], output: &dyn CommandOutput) -> Result<i32, BoxError> {
        let inputs = InvocationInputs::capture()?;
        let mut publication = Ok(());
        let config = ConfigLoader::load_for_command(
            "adopt",
            |message| publication = output.error(&message),
            || inputs.load(),
        )?;
        publication?;
        let Some(config) = config else {
            return Ok(1);
        };
        Self::run(args, &config, output)
    }

    pub fn run(
        args: &[OsString],
        config: &PlainbaseConfig,
        output: &dyn CommandOutput,
    ) -> Result<i32, BoxError> {
        Self::run_with(
            args,
            config,
            |_, store| store,
            output,
            &OfflineStoreOperations::new(),
        )
    }

    /// Runs with supplied store operations and a decorator for each configured root.
    pub fn run_with(
        args: &[OsString],
        config: &PlainbaseConfig,
        decorate: impl Fn(&RootName, Arc<dyn ContentStore>) -> Arc<dyn ContentStore>,
        output: &dyn CommandOutput,
        operations: &OfflineStoreOperations,
    ) -> Result<i32, BoxError> {
        let mode = match Self::parse_mode(args) {
            Ok(mode) => mode,
            Err(error) if error.kind() == clap::error::ErrorKind::DisplayHelp => {
                output.result(error.to_string().trim_end_matches('\n'), true)?;
                return Ok(0);
            }
            Err(error) => {
                output.error(error.to_string().trim_end_matches('\n'))?;
                return Ok(2);
            }
        };

        let run = |driver| {
            with_cleanup(
                Arc::new(driver),
                "app database",
                output,
                |driver| {
                    with_cleanup(
                        OfflineStoreResources::new(Arc::clone(&operations.close_object)),
                        "object store transport",
                        output,
                        |resources| {
                            Self::adopt(
                                mode, config, driver, output, &decorate, operations, resources,
                            )
                        },
                        |mut resources| resources.close(),
                    )
                },
                |driver| driver.close().map_err(Into::into),
            )
        };

        // Preview reads any usable identity state without creating or migrating the database.
        // Since it writes nothing, it can run alongside a live server.
        if mode == Mode::Preview {
            return run((operations.open_read_only_driver)(
                &config.app_database_path(),
            )?);
        }

        // The writable opener itself can migrate the database. Keep authority until both the raw
        // object store and the database have closed.
        let Some(lock) = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)? else {
            output.error(&format!(
                "adopt: a Plainbase server is holding {}; stop it before running this command",
                config.data_dir.display()
            ))?;
            return Ok(1);
        };
        with_cleanup(
            lock,
            "DATA_DIR lock",
            output,
            |_| run((operations.open_driver)(&config.app_database_path())?),
            |lock| lock.release().map_err(Into::into),
        )
    }

    fn adopt(
        mode: Mode,
        config: &PlainbaseConfig,
        driver: &Arc<AppDb>,
        output: &dyn CommandOutput,
        decorate: &impl Fn(&RootName, Arc<dyn ContentStore>) -> Arc<dyn ContentStore>,
        operations: &OfflineStoreOperations,
        resources: &mut OfflineStoreResources,
    ) -> Result<i32, BoxError> {
        let registry = RootRegistry::of(config.roots.list().to_vec())?;
        let ignore_rules = IgnoreRules::default();
        let policies = content_policies(
            &registry,
            config.main_content_root(),
            &config.data_dir,
            &ignore_rules,
        )?;
        let repositories = ContentRepositories::new(Arc::clone(driver));
        let open_local = |root: &Root, path: &Path| {
            let policy = policies
                .get(&root.name)
                .cloned()
                .ok_or_else(|| format!("missing content policy for root '{}'", root.name))?;
            let inputs = offline_local_store_inputs(
                config,
                root,
                ignore_rules.clone(),
                policy,
                path.to_owned(),
            );
            (operations.open_local)(inputs).map_err(BoxError::from)
        };
        let primary_root = registry.primary();
        let mut object_store = None;
        let mut primary = RootStoreFactory::primary(
            config.storage.backend,
            || open_local(primary_root, config.main_content_root()),
            || {
                let dirty = Arc::clone(&repositories.dirty_pages);
                let store = resources.own_object((operations.open_object)(
                    config,
                    ignore_rules.clone(),
                    Arc::new(move |path| {
                        dirty.is_dirty(&RootedPath {
                            root: RootName::PRIMARY,
                            path: path.clone(),
                        })
                    }),
                    // Offline adoption has no witness that could authorize absence.
                    Arc::new(|| {
                        Ok(RowsAtStart {
                            rows: IndexSet::new(),
                            binding_epoch: BindingEpoch::new(0),
                        })
                    }),
                )?)?;
                object_store = Some(Arc::clone(&store));
                Ok(store)
            },
        )?;

        // Own the concrete object transport before decorating the view. A decorator may hide the
        // transport or unwind, and the owner still has to close it.
        primary.store = decorate(&primary_root.name, primary.store);
        let stores = RootStoreFactory::roots(&registry, primary, |root| {
            let path = root.local_path().ok_or_else(|| ExtraRootNotLocal {
                root: root.name.clone(),
            })?;
            Ok::<_, BoxError>(decorate(&root.name, open_local(root, path)?))
        })?;
        if mode != Mode::Preview
            && let Some(store) = object_store.as_deref()
        {
            // Hydration can mutate the mirror, so it runs only under the writer lock. The dirty
            // paths are read when hydration is ready to prune, not captured at store construction.
            let dirty_paths = || {
                Ok(repositories
                    .dirty_pages
                    .all()?
                    .into_iter()
                    .map(|row| row.path.path)
                    .collect())
            };
            if !Self::hydrate(store, output, operations, &dirty_paths)? {
                return Ok(1);
            }
        }
        if Self::refuse_unavailable_roots(&registry, &stores, output)? {
            return Ok(1);
        }
        let sources = registry
            .roots()
            .iter()
            .map(|root| {
                Ok(AdoptionPassSource {
                    root: root.name.clone(),
                    store: Arc::clone(stores.get(&root.name)?),
                })
            })
            .collect::<Result<_, RootStoreError>>()?;
        let rank = |root: &RootName| {
            registry
                .rank(root)
                .and_then(|rank| i32::try_from(rank).ok())
                .unwrap_or(-1)
        };
        let pass = AdoptionPass::new(
            sources,
            &rank,
            AdoptionPassPorts {
                id_map: repositories.id_map,
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                // Re-probe possible root loss, keeping faults from a live root as errors. The
                // availability snapshot is private to this offline invocation.
                root_loss: Arc::new(RootLossClassifier::new(Arc::new(RootAvailability::new(
                    Arc::new(SystemClock),
                )))),
                citations: CitationFactory,
                registered_roots: registry
                    .roots()
                    .iter()
                    .map(|root| root.name.clone())
                    .collect(),
                policies,
            },
        )?;
        let qualified = registry.roots().len() > 1;
        let Some(plan) = Self::execute_plan(&pass, mode, qualified, output)? else {
            return Ok(1);
        };
        for root in registry.roots() {
            let tree = Self::adopted_tree(config, &registry, &root.name)?;
            output.result(
                &Self::render(&plan.report(&root.name), &root.name, &tree, qualified),
                false,
            )?;
        }
        if mode != Mode::Record {
            output.result(Self::NETWORK_FS_CAVEAT, true)?;
        }
        Ok(0)
    }

    fn hydrate(
        store: &ObjectContentStore<dyn ObjectStoreClient>,
        output: &dyn CommandOutput,
        operations: &OfflineStoreOperations,
        dirty_paths: &ObjectDirtyPaths<'_>,
    ) -> Result<bool, CommandOutputError> {
        // Stop before planning when the mirror could only be partially hydrated.
        match catch_unwind(AssertUnwindSafe(|| {
            (operations.hydrate_object)(store, dirty_paths)
        })) {
            Ok(Ok(())) => Ok(true),
            Ok(Err(failure)) => Self::report_hydration_failure(&failure, output),
            Err(payload) => Self::report_hydration_failure(
                &io::Error::other(panic_message(payload.as_ref())),
                output,
            ),
        }
    }

    fn report_hydration_failure(
        failure: &dyn Error,
        output: &dyn CommandOutput,
    ) -> Result<bool, CommandOutputError> {
        tracing::error!(error = %error_chain(failure), "adopt hydrate failed");
        output.error(&format!("adopt: {failure}"))?;
        Ok(false)
    }

    fn execute_plan(
        pass: &AdoptionPass,
        mode: Mode,
        qualified: bool,
        output: &dyn CommandOutput,
    ) -> Result<Option<Plan>, BoxError> {
        let mut wrote = false;
        let execution = pass.run(mode, &mut |page, id| {
            let event = WriteIntent {
                page_id: id.to_string(),
                page: page.clone(),
                qualify_root: qualified,
            };
            // The file write must never follow an intent whose publication failed or unwound.
            match catch_unwind(AssertUnwindSafe(|| output.intent(&event))) {
                Ok(result) => result?,
                Err(payload) => {
                    return Err(io::Error::other(panic_message(payload.as_ref())).into());
                }
            }
            wrote = true;
            Ok(())
        });

        match execution {
            Ok(plan) => return Ok(Some(plan)),
            Err(AdoptionPassError::RootUnavailable(failure)) => {
                Self::abort(&failure.root, wrote, output)?
            }
            Err(AdoptionPassError::PlanStale(failure)) => {
                Self::abort_stale(&failure.page, qualified, &failure.reason, wrote, output)?
            }
            Err(AdoptionPassError::AdoptWriteFailed(failure)) => {
                let landed = if failure.target_mutated {
                    " (the bytes may already be durable at the authority)"
                } else {
                    ""
                };
                let reason = format!("could not be written: {}{landed}", failure.reason);
                Self::abort_stale(&failure.page, qualified, &reason, wrote, output)?
            }
            Err(AdoptionPassError::IntentFailed(failure)) => {
                tracing::error!(
                    error = %error_chain(failure.as_ref()),
                    "adopt command event publication failed"
                );
                output.error(
                    "adopt: the pre-write intent could not be published; nothing was written for that intent",
                )?;
            }
            Err(failure) => return Err(failure.into()),
        }
        Ok(None)
    }

    // The pass rechecks all roots before applying. A published intent identifies an attempted
    // write even when the file write itself never landed.
    fn abort(
        root: &RootName,
        wrote: bool,
        output: &dyn CommandOutput,
    ) -> Result<(), CommandOutputError> {
        output.error(&format!(
            "adopt: root '{root}' became unavailable mid-run; the run was ABORTED, not half-applied"
        ))?;
        output.error(if wrote {
            "adopt: the 'intent:' lines above name every write that was attempted - adopt is idempotent, so \
             restore the path and re-run to reconcile them."
        } else {
            "adopt: nothing was written - no file, no id_map row. Restore the path and re-run."
        })
    }

    // A stale plan cannot recreate deleted pages or overwrite intervening edits. A fresh run
    // can reconcile the recorded identities against whatever now exists.
    fn abort_stale(
        page: &RootedPath,
        qualified: bool,
        reason: &str,
        wrote: bool,
        output: &dyn CommandOutput,
    ) -> Result<(), CommandOutputError> {
        let label = if qualified {
            format!("{}:{}", page.root, page.path)
        } else {
            page.path.to_string()
        };
        output.error(&format!(
            "adopt: {label} {reason}; the run was ABORTED, not half-applied"
        ))?;
        output.error(if wrote {
            "adopt: the 'intent:' lines above name every write that was attempted - adopt is idempotent, so \
             re-run to reconcile them against the tree as it stands now."
        } else {
            "adopt: no file was written. Re-run once the tree has settled (adopt is idempotent)."
        })
    }

    fn refuse_unavailable_roots(
        registry: &RootRegistry,
        stores: &RootStores,
        output: &dyn CommandOutput,
    ) -> Result<bool, BoxError> {
        let mut missing = Vec::new();
        for root in registry.roots() {
            if !stores.get(&root.name)?.available()? {
                missing.push(root);
            }
        }
        if missing.is_empty() {
            return Ok(false);
        }

        // Skipping a root would leave its permalinks and citations dependent on DATA_DIR.
        for root in missing {
            let location = root
                .local_path()
                .map_or_else(|| "object backend".into(), Path::to_string_lossy);
            output.error(&format!(
                "adopt: root '{}' is not available ({location})",
                root.name
            ))?;
        }
        output.error(
            "adopt: refusing to run - the ids of a root it cannot walk would stay in DATA_DIR only, and losing \
             DATA_DIR would then cost that root every permalink and citation. Restore the path(s) and re-run \
             (adopt is idempotent), or remove the root(s) from the `[roots]` table if they are gone for good.",
        )?;
        Ok(true)
    }

    fn adopted_tree(
        config: &PlainbaseConfig,
        registry: &RootRegistry,
        root: &RootName,
    ) -> Result<PathBuf, BoxError> {
        match config.storage.backend {
            StorageBackend::Object => Ok(config.data_dir.join("mirror")),
            StorageBackend::Local if root == &registry.primary().name => {
                Ok(config.main_content_root().to_owned())
            }
            StorageBackend::Local => registry
                .by_name(root)
                .and_then(Root::local_path)
                .map(Path::to_owned)
                .ok_or_else(|| ExtraRootNotLocal { root: root.clone() }.into()),
        }
    }

    fn parse_mode(args: &[OsString]) -> Result<Mode, clap::Error> {
        let args = parse_tail::<AdoptArgs>(None, args, TailKind::Flagged { native_path: None })?;
        Ok(if args.dry_run {
            Mode::Preview
        } else if args.write_ids {
            Mode::Materialize
        } else {
            Mode::Record
        })
    }

    // Keep the single-root transcript and qualify summaries only when paths can appear in two roots.
    fn render(report: &Report, root: &RootName, tree: &Path, qualified: bool) -> String {
        let mut text = if qualified {
            format!(
                "adopt: root '{root}': {} page(s) under {}\n",
                report.pages.len(),
                tree.display()
            )
        } else {
            format!(
                "adopt: {} page(s) under {}\n",
                report.pages.len(),
                tree.display()
            )
        };
        match report.mode {
            Mode::Record => Self::render_record(&mut text, report),
            Mode::Preview => Self::render_preview(&mut text, report),
            Mode::Materialize => Self::render_materialize(&mut text, report),
        }
        let issues = report.issues();
        if !issues.is_empty() {
            let _ = writeln!(text, "issues ({}):", issues.len());
            for issue in issues {
                let _ = writeln!(text, "  {}", Self::describe(&issue));
            }
        }
        text
    }

    fn render_record(text: &mut String, report: &Report) {
        let mapped = report.pages(Disposition::Mapped).len();
        let in_file = report.pages(Disposition::AlreadyMaterialized).len();
        let _ = writeln!(
            text,
            "recorded {mapped} id_map-only identity(ies); {in_file} page(s) already carry their id"
        );
    }

    fn render_preview(text: &mut String, report: &Report) {
        text.push_str("dry run: nothing was written\n");
        let would = report.pages(Disposition::WouldMaterialize);
        let _ = writeln!(text, "would materialize {} page(s):", would.len());
        for page in would {
            let _ = writeln!(text, "  {}", page.path);
        }
        let refused = report.pages(Disposition::Refused);
        if !refused.is_empty() {
            let _ = writeln!(text, "would refuse {} page(s):", refused.len());
            for page in refused {
                let reason = page
                    .issues
                    .iter()
                    .filter_map(|issue| match issue {
                        IdentityIssue::PatchRefused(issue) => Some(issue.message.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(text, "  {}: {reason}", page.path);
            }
        }
    }

    fn render_materialize(text: &mut String, report: &Report) {
        let written = report.pages(Disposition::Materialized).len();
        let in_file = report.pages(Disposition::AlreadyMaterialized).len();
        let refused = report.pages(Disposition::Refused).len();
        let _ = writeln!(
            text,
            "materialized {written} page(s); {in_file} already carried their id; {refused} refused"
        );
    }

    fn describe(issue: &IdentityIssue) -> String {
        match issue {
            IdentityIssue::DuplicateId(issue) => format!(
                "duplicate_id {}: kept by {}; {} reassigned a fresh id",
                issue.id, issue.kept_path, issue.reassigned_path
            ),
            IdentityIssue::PatchRefused(issue) => {
                format!("patch_refused {}: {}", issue.path, issue.message)
            }
            IdentityIssue::RedirectConflict(issue) => {
                format!("redirect_conflict {}: {}", issue.path, issue.message)
            }
            IdentityIssue::PathCollision(issue) => format!(
                "path_collision: {} kept; on-disk sibling '{}' excluded",
                issue.kept_path, issue.loser_raw_name
            ),
            IdentityIssue::PathSlugCollision(issue) => format!(
                "path_slug_collision: {} owns the URL; {} reachable by id only",
                issue.kept_path, issue.loser_path
            ),
        }
    }

    /// Network filesystems lose crash atomicity. Intent logs let the operator reconcile a partial run.
    const NETWORK_FS_CAVEAT: &str = "note: on network filesystems (NFS/SMB) atomic rename is unsupported and writes fall back to \
         copy+delete, which is not crash-atomic; every write is intent-logged (path + id) before it \
         is performed, and adopt is idempotent - re-run after an interruption to reconcile.";
}

fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("unexpected failure")
}

fn with_cleanup<R, T>(
    mut resource: R,
    name: &str,
    output: &dyn CommandOutput,
    body: impl FnOnce(&mut R) -> Result<T, BoxError>,
    close: impl FnOnce(R) -> Result<(), BoxError>,
) -> Result<T, BoxError> {
    // Close even when the body unwinds. A secondary close failure must never replace a primary
    // error or change a decorator's panic payload.
    let result = catch_unwind(AssertUnwindSafe(|| body(&mut resource)));
    let cleanup = catch_unwind(AssertUnwindSafe(|| close(resource)));
    if matches!(result, Ok(Ok(_))) {
        cleanup.unwrap_or_else(|payload| resume_unwind(payload))?;
    } else {
        // Report before unwinding to the next closer. Diagnostic failures cannot replace the primary.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let render_error = |failure: &dyn Error| {
                catch_unwind(AssertUnwindSafe(|| error_chain(failure)))
                    .unwrap_or_else(|_| "could not render cleanup failure".to_owned())
            };
            let cause = match cleanup {
                Ok(Ok(())) => return,
                Ok(Err(failure)) => render_error(failure.as_ref()),
                Err(payload) => match payload.downcast_ref::<BoxError>() {
                    Some(failure) => format!("panic: {}", render_error(failure.as_ref())),
                    None => format!("panic: {}", panic_message(payload.as_ref())),
                },
            };
            let entry = format!("adopt: cleanup failed for {name}: {cause}");
            if !matches!(
                catch_unwind(AssertUnwindSafe(|| output.error(&entry))),
                Ok(Ok(()))
            ) {
                tracing::error!(resource = name, error = %cause, "adopt cleanup failed");
            }
        }));
    }
    result.unwrap_or_else(|payload| resume_unwind(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{CommandStream, StreamCommandOutput};
    use plainbase_domain::repository::StoreError;

    #[test]
    fn cleanup_reports_failures_once_in_close_order_and_preserves_the_primary_error() {
        let stderr = tempfile::NamedTempFile::new().unwrap();
        let output = StreamCommandOutput::new(
            CommandStream::new(io::sink()),
            CommandStream::new(stderr.reopen().unwrap()),
            |_: &WriteIntent| Ok(()),
        );
        let primary = Arc::new(io::Error::other("body failed"));
        let error = with_cleanup::<_, ()>(
            (),
            "outer",
            &output,
            |()| {
                with_cleanup(
                    (),
                    "inner",
                    &output,
                    |()| Err(Box::new(Arc::clone(&primary))),
                    |()| {
                        Err(StoreError::caused_by("close failed", io::Error::other("cause")).into())
                    },
                )
            },
            |()| panic!("close panicked"),
        )
        .unwrap_err();

        assert!(Arc::ptr_eq(error.downcast_ref().unwrap(), &primary));
        assert_eq!(
            std::fs::read_to_string(stderr.path()).unwrap(),
            "adopt: cleanup failed for inner: close failed: cause\nadopt: cleanup failed for outer: panic: close panicked\n"
        );
    }
}
