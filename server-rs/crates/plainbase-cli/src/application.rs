//! Port of `server/src/main/kotlin/com/plainbase/Application.kt`.

use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use plainbase_config::{PlainbaseConfig, StorageBackend};
use plainbase_domain::history::HistoryProvider;
use plainbase_domain::root::{RootName, RootRegistry};
use plainbase_domain::service::RootStoreError;

use crate::runtime::RootBootProbe;

/// One root's boot-gate verdict: serve's own per-root loop, made callable.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RootGateVerdict {
    /// A root whose store is not there: missing at boot, its gate check skipped, and it serves 503.
    Unavailable {
        root: RootName,
        path: Option<PathBuf>,
    },
    /// The gate check failed: serve exits 1 with this message.
    Refused {
        root: RootName,
        message: String,
    },
    Ready {
        root: RootName,
    },
}

impl RootGateVerdict {
    pub fn root(&self) -> &RootName {
        match self {
            Self::Unavailable { root, .. } | Self::Refused { root, .. } | Self::Ready { root } => {
                root
            }
        }
    }
}

/// Why the per-root loop stopped before it reached a verdict for every root. It is never a verdict: serve and the root
/// commands' boot gate fail with it as they fail on any other boot preparation error.
#[derive(Debug)]
pub enum RootGateError {
    /// A probe could not answer whether its store is there, such as when announcing an identity rebind failed.
    Availability(RootStoreError),
    /// The probes were not built from this registry: this root has none.
    MissingProbe(RootName),
}

impl fmt::Display for RootGateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Availability(failure) => fmt::Display::fmt(failure, f),
            Self::MissingProbe(root) => write!(f, "Key {root} is missing in the map."),
        }
    }
}

impl Error for RootGateError {
    // The probe's failure is shown as itself, so its own cause comes next in a chain and its text never repeats.
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Availability(failure) => failure.source(),
            Self::MissingProbe(_) => None,
        }
    }
}

/// The per-root half of the boot gate, in registry (rank) order.
///
/// Probe first. A root that is not there is marked unavailable and its gate check is skipped: a `history = native` root
/// sitting on an unmounted disk must degrade to 503 like any other unavailable root, not take the whole server down, and
/// the guard re-arms on the next restart, when the disk is back and it can actually judge the repository. So a CLI that
/// ran the git guard unconditionally would be stricter than the server: it would refuse
/// `root add x /not-yet-mounted --history native`, which serve accepts by design. Enumerating the checks instead of
/// running them is leaky in both directions, and running the server's own loop gets the ordering right for free.
///
/// Separate from the rest of the boot gate so that callers with the wiring but no config, such as a multi-root test
/// harness that seeds boot availability, call the real loop instead of re-implementing its probe half. A test-only copy
/// cannot break production, but it can make a multi-root test pass while serve diverges.
///
/// The loop only decides: serve marks an unavailable root and logs its warning itself, so this function, which the
/// root commands also call, never changes runtime state.
pub fn root_gate_verdicts(
    registry: &RootRegistry,
    probes: &IndexMap<RootName, Box<dyn RootBootProbe>>,
) -> Result<Vec<RootGateVerdict>, RootGateError> {
    // Every root, the primary included. The primary used to be exempt from the probe and refused the boot outright from
    // the topology checks instead: two behaviors for one condition, decided by which root it happened to be. A server
    // that will not start because one volume is late cannot survive a reboot ordering race, and it takes every other
    // root down with it over a directory that is usually seconds away. So the primary degrades exactly as an extra does:
    // 503 for its pages (never 404, which reads as deleted), its own warning, and the same restart to recover once the
    // mount is back (root availability is sticky by design; a vanished root's identity state is not trustworthy
    // afterwards).
    registry
        .roots()
        .iter()
        .map(|root| {
            let probe = probes
                .get(&root.name)
                .ok_or_else(|| RootGateError::MissingProbe(root.name.clone()))?;
            if !probe.available().map_err(RootGateError::Availability)? {
                return Ok(RootGateVerdict::Unavailable {
                    root: root.name.clone(),
                    path: root.local_path().map(Path::to_path_buf),
                });
            }
            // Only a returned failure is a refusal. A panicking gate check is a bug and is not caught here.
            Ok(match probe.gate_check() {
                Ok(()) => RootGateVerdict::Ready {
                    root: root.name.clone(),
                },
                Err(failure) => RootGateVerdict::Refused {
                    root: root.name.clone(),
                    message: failure.to_string(),
                },
            })
        })
        .collect()
}

/// The single backup-guidance warning: present exactly when an object-mode boot runs without git history, that is when
/// point-in-time content recovery is entirely the operator's backup schedule. Serve logs it once. There is no snapshot
/// or manifest writer, because backups are operator-owned by decision.
pub fn object_mode_git_disabled_warning(
    config: &PlainbaseConfig,
    history: &dyn HistoryProvider,
) -> Option<&'static str> {
    (config.storage.backend == StorageBackend::Object && !history.enabled()).then_some(
        "object mode with git disabled: no commit-grained history; content point-in-time recovery is your backup \
         schedule (see the backup guidance)",
    )
}

#[cfg(test)]
#[path = "../../plainbase-testkit/tests/support/log_capture.rs"]
mod log_capture;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    use indexmap::{IndexMap, IndexSet};
    use plainbase_config::{ConfigLoader, RootsConfig, RootsOrigin, StorageConfig};
    use plainbase_domain::content::TreePath;
    use plainbase_domain::history::{
        Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError,
    };
    use plainbase_domain::kt;
    use plainbase_domain::root::{HistoryMode, Root, RootBackend};
    use plainbase_git::NoOpHistoryProvider;
    use tracing::Level;

    use super::log_capture::{LogCapture, captured};
    use super::*;
    use crate::lifecycle::GitMaintenanceTasks;
    use crate::runtime::git_repo::{raw_git, raw_git_with_home};
    use crate::runtime::{ObjectHistoryCallbacks, ServerOpeners, prepare_root_boot_inputs};

    type Calls = Arc<Mutex<Vec<String>>>;
    type GateCheck = Box<dyn Fn(&Calls) -> Result<(), HistoryError> + Send + Sync>;

    const WARNING: &str = "object mode with git disabled: no commit-grained history; content point-in-time recovery \
                           is your backup schedule (see the backup guidance)";

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn temp_dir(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(prefix).tempdir().unwrap()
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn inert() -> Arc<GitMaintenanceTasks> {
        Arc::new(GitMaintenanceTasks::inert())
    }

    fn local_root(name: RootName, path: &Path, history: HistoryMode) -> Root {
        Root::new(
            name,
            RootBackend::Local {
                path: path.to_owned(),
            },
            true,
            history,
        )
    }

    fn record(calls: &Calls, call: String) {
        lock(calls).push(call);
    }

    /// Records `<name>:available` on every availability check, and runs `gate_check` for the history gate.
    struct RecordingProbe {
        available: bool,
        calls: Calls,
        name: &'static str,
        gate_check: GateCheck,
    }

    impl RootBootProbe for RecordingProbe {
        fn available(&self) -> Result<bool, RootStoreError> {
            record(&self.calls, format!("{}:available", self.name));
            Ok(self.available)
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            (self.gate_check)(&self.calls)
        }
    }

    /// A probe whose gate check records `<name>:gate` and passes.
    fn recording_probe(
        available: bool,
        calls: &Calls,
        name: &'static str,
    ) -> Box<dyn RootBootProbe> {
        recording_probe_with(available, calls, name, move |calls| {
            record(calls, format!("{name}:gate"));
            Ok(())
        })
    }

    fn recording_probe_with(
        available: bool,
        calls: &Calls,
        name: &'static str,
        gate_check: impl Fn(&Calls) -> Result<(), HistoryError> + Send + Sync + 'static,
    ) -> Box<dyn RootBootProbe> {
        Box::new(RecordingProbe {
            available,
            calls: Arc::clone(calls),
            name,
            gate_check: Box::new(gate_check),
        })
    }

    fn gate_failure(message: &str) -> HistoryError {
        HistoryError::Other(Box::new(io::Error::other(message.to_owned())))
    }

    #[test]
    fn availability_is_checked_before_history_and_all_ranked_roots_are_evaluated() {
        let extra_dir = temp_dir("plainbase-probe-extra");
        let primary_dir = temp_dir("plainbase-probe-primary");
        let registry = RootRegistry::of(vec![
            local_root(extra(), extra_dir.path(), HistoryMode::Auto),
            local_root(RootName::PRIMARY, primary_dir.path(), HistoryMode::Auto),
        ])
        .unwrap();
        let calls = Calls::default();
        let probes = IndexMap::from([
            (extra(), recording_probe(false, &calls, "extra")),
            (
                RootName::PRIMARY,
                recording_probe_with(true, &calls, "docs", |_| {
                    Err(gate_failure("git gate failed"))
                }),
            ),
        ]);

        let verdicts = root_gate_verdicts(&registry, &probes).unwrap();

        assert_eq!(
            verdicts
                .iter()
                .map(RootGateVerdict::root)
                .collect::<Vec<_>>(),
            [&extra(), &RootName::PRIMARY]
        );
        assert_eq!(
            verdicts[0],
            RootGateVerdict::Unavailable {
                root: extra(),
                path: registry
                    .by_name(&extra())
                    .and_then(Root::local_path)
                    .map(Path::to_path_buf),
            }
        );
        assert_eq!(
            verdicts[1],
            RootGateVerdict::Refused {
                root: RootName::PRIMARY,
                message: "git gate failed".to_owned(),
            }
        );
        assert_eq!(*lock(&calls), ["extra:available", "docs:available"]);
    }

    #[test]
    fn a_refused_earlier_root_does_not_prevent_evaluation_of_a_later_root() {
        let registry = RootRegistry::of(vec![
            local_root(
                RootName::PRIMARY,
                Path::new("/roots/docs"),
                HistoryMode::Auto,
            ),
            local_root(extra(), Path::new("/roots/extra"), HistoryMode::Auto),
        ])
        .unwrap();
        let calls = Calls::default();
        let probes = IndexMap::from([
            (
                RootName::PRIMARY,
                recording_probe_with(true, &calls, "docs", |calls| {
                    record(calls, "docs:refused".to_owned());
                    Err(gate_failure("docs refused"))
                }),
            ),
            (
                extra(),
                recording_probe_with(true, &calls, "extra", |calls| {
                    record(calls, "extra:gate".to_owned());
                    Ok(())
                }),
            ),
        ]);

        let verdicts = root_gate_verdicts(&registry, &probes).unwrap();

        assert_eq!(
            verdicts,
            [
                RootGateVerdict::Refused {
                    root: RootName::PRIMARY,
                    message: "docs refused".to_owned(),
                },
                RootGateVerdict::Ready { root: extra() },
            ]
        );
        assert_eq!(
            *lock(&calls),
            [
                "docs:available",
                "docs:refused",
                "extra:available",
                "extra:gate"
            ]
        );
    }

    /// The environment of an object-backed server over the `docs` bucket, with `data` as DATA_DIR.
    fn object_env(data: &Path) -> IndexMap<String, String> {
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/root_boot_preparation/object-env.tsv"
        ));
        let storage: Vec<(&str, &str)> = kt::lines(fixture)
            .filter_map(|line| line.split_once('\t'))
            .collect();
        assert_eq!(storage.len(), 5);
        let mut env = IndexMap::from([("DATA_DIR".to_owned(), data.to_str().unwrap().to_owned())]);
        env.extend(
            storage
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value.to_owned())),
        );
        env
    }

    #[test]
    fn object_gate_evaluation_does_not_call_deferred_history_callbacks() {
        let data_dir = temp_dir("plainbase-object-gate-deferred");
        let mut env = object_env(data_dir.path());
        env.insert("PLAINBASE_GIT_ENABLED".to_owned(), "true".to_owned());
        let config = ConfigLoader::from_env(&env, data_dir.path()).unwrap();
        let ready = [RootGateVerdict::Ready {
            root: RootName::PRIMARY,
        }];

        let unarmed_inputs =
            prepare_root_boot_inputs(&config, &*ServerOpeners::new().open_local, inert()).unwrap();
        assert_eq!(
            root_gate_verdicts(&unarmed_inputs.registry, &unarmed_inputs.probes).unwrap(),
            ready
        );

        let inputs =
            prepare_root_boot_inputs(&config, &*ServerOpeners::new().open_local, inert()).unwrap();
        let path_calls = Arc::new(AtomicUsize::new(0));
        let ship_calls = Arc::new(AtomicUsize::new(0));
        let paths = Arc::clone(&path_calls);
        let ships = Arc::clone(&ship_calls);
        inputs
            .history
            .object_history
            .arm(ObjectHistoryCallbacks {
                repo_path: Arc::new(move |_| {
                    paths.fetch_add(1, Ordering::SeqCst);
                    Ok("unused".to_owned())
                }),
                on_commit: Arc::new(move || {
                    ships.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }),
            })
            .unwrap();

        assert_eq!(
            root_gate_verdicts(&inputs.registry, &inputs.probes).unwrap(),
            ready
        );
        assert_eq!(path_calls.load(Ordering::SeqCst), 0);
        assert_eq!(ship_calls.load(Ordering::SeqCst), 0);
    }

    // Not in the Kotlin suite: the loop's two failures that are not verdicts.

    #[test]
    fn a_failed_availability_check_stops_the_loop_as_an_error_and_never_becomes_a_verdict() {
        struct FailingAvailability(Calls);
        impl RootBootProbe for FailingAvailability {
            fn available(&self) -> Result<bool, RootStoreError> {
                record(&self.0, "docs:available".to_owned());
                Err(RootStoreError::Other(Box::new(io::Error::other(
                    "rebind publication failed",
                ))))
            }

            fn gate_check(&self) -> Result<(), HistoryError> {
                record(&self.0, "docs:gate".to_owned());
                Ok(())
            }
        }

        let registry = RootRegistry::of(vec![
            local_root(
                RootName::PRIMARY,
                Path::new("/roots/docs"),
                HistoryMode::Auto,
            ),
            local_root(extra(), Path::new("/roots/extra"), HistoryMode::Auto),
        ])
        .unwrap();
        let calls = Calls::default();
        let probes: IndexMap<RootName, Box<dyn RootBootProbe>> = IndexMap::from([
            (
                RootName::PRIMARY,
                Box::new(FailingAvailability(Arc::clone(&calls))) as Box<dyn RootBootProbe>,
            ),
            (extra(), recording_probe(true, &calls, "extra")),
        ]);

        let failure = root_gate_verdicts(&registry, &probes).unwrap_err();

        let RootGateError::Availability(RootStoreError::Other(cause)) = &failure else {
            panic!("the availability failure must be returned as it is, not as {failure:?}");
        };
        assert_eq!(cause.to_string(), "rebind publication failed");
        assert_eq!(failure.to_string(), "rebind publication failed");
        assert_eq!(*lock(&calls), ["docs:available"]);
    }

    #[test]
    fn a_root_without_a_probe_stops_the_loop_with_the_missing_key_message() {
        let registry = RootRegistry::of(vec![
            local_root(
                RootName::PRIMARY,
                Path::new("/roots/docs"),
                HistoryMode::Auto,
            ),
            local_root(extra(), Path::new("/roots/extra"), HistoryMode::Auto),
        ])
        .unwrap();
        let calls = Calls::default();
        let probes = IndexMap::from([(RootName::PRIMARY, recording_probe(true, &calls, "docs"))]);

        let failure = root_gate_verdicts(&registry, &probes).unwrap_err();

        assert!(matches!(&failure, RootGateError::MissingProbe(root) if *root == extra()));
        assert_eq!(failure.to_string(), "Key extra is missing in the map.");
        assert_eq!(*lock(&calls), ["docs:available", "docs:gate"]);
    }

    // ObjectGitDisabledWarnTest: the warning is present exactly when object mode boots with git disabled. Git enabled
    // in object mode wires a real Git provider over the mirror, so it does not fire on every object boot.

    /// A configuration from the environment alone, over a DATA_DIR it never opens.
    fn local_config() -> PlainbaseConfig {
        let env = IndexMap::from([(
            "DATA_DIR".to_owned(),
            "/plainbase-config-test-unused".to_owned(),
        )]);
        ConfigLoader::from_env(&env, &std::env::current_dir().unwrap()).unwrap()
    }

    fn object_config() -> PlainbaseConfig {
        let mut config = local_config();
        config.storage = StorageConfig {
            backend: StorageBackend::Object,
            endpoint: Some("https://acct.example.com".to_owned()),
            bucket: Some("docs".to_owned()),
            access_key_id: Some("k".to_owned()),
            secret_access_key: Some("s".to_owned()),
            ..StorageConfig::default()
        };
        config
    }

    /// Reports an enabled history and otherwise answers as the no-op adapter.
    struct EnabledHistoryStub;

    impl HistoryProvider for EnabledHistoryStub {
        fn enabled(&self) -> bool {
            true
        }

        fn commit(
            &self,
            path: &TreePath,
            bytes: &[u8],
            author: Option<&CommitIdentity>,
            committer: Option<&CommitIdentity>,
        ) -> Result<Option<Commit>, HistoryError> {
            NoOpHistoryProvider.commit(path, bytes, author, committer)
        }

        fn commit_changes(
            &self,
            changes: &[HistoryChange],
            message: &str,
            author: &CommitIdentity,
            committer: &CommitIdentity,
        ) -> Result<CommitOutcome, HistoryError> {
            NoOpHistoryProvider.commit_changes(changes, message, author, committer)
        }

        fn last_commits(
            &self,
            paths: &[TreePath],
        ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
            NoOpHistoryProvider.last_commits(paths)
        }

        fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
            NoOpHistoryProvider.log(path, limit)
        }

        fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
            NoOpHistoryProvider.diff(from, to, path)
        }

        fn prepare(&self) -> Result<(), HistoryError> {
            Ok(())
        }

        fn gate_check(&self) -> Result<(), HistoryError> {
            Ok(())
        }

        fn current_head(&self) -> Option<String> {
            None
        }

        fn is_ancestor(&self, _: &str, _: &str) -> bool {
            false
        }

        fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
            None
        }
    }

    #[test]
    fn object_mode_no_op_history_every_c4_era_object_boot_the_warn_fires_naming_the_exposure() {
        let warning =
            object_mode_git_disabled_warning(&object_config(), &NoOpHistoryProvider).unwrap();

        assert!(warning.contains("object mode"));
        assert!(warning.contains("git disabled"));
        assert!(warning.contains("backup"));
        assert_eq!(warning, WARNING);
    }

    #[test]
    fn object_mode_an_enabled_history_provider_no_warn_git_over_the_mirror_once_it_exists() {
        assert_eq!(
            object_mode_git_disabled_warning(&object_config(), &EnabledHistoryStub),
            None
        );
    }

    #[test]
    fn local_mode_never_warns_git_enabled_or_not() {
        assert_eq!(
            object_mode_git_disabled_warning(&local_config(), &NoOpHistoryProvider),
            None
        );
        assert_eq!(
            object_mode_git_disabled_warning(&local_config(), &EnabledHistoryStub),
            None
        );
    }

    #[test]
    fn the_accessor_result_fed_through_the_facade_exactly_as_serve_does_logs_exactly_one_backup_warn()
     {
        // Serve logs the accessor's result as one WARN; this reproduces that single emit step, not a whole boot.
        let capture = LogCapture::new(Level::WARN, None);
        tracing::subscriber::with_default(capture.clone(), || {
            if let Some(warning) =
                object_mode_git_disabled_warning(&object_config(), &NoOpHistoryProvider)
            {
                tracing::warn!("{warning}");
            }
        });

        let warns = captured(&capture)
            .into_iter()
            .filter(|(message, _)| message.contains("backup"))
            .count();
        assert_eq!(warns, 1);
    }

    // The boot-gate halves of the retired local migrate and provision commands: each prepares the boot inputs through
    // the production opener and runs the real loop, then requires that nothing on disk changed.

    /// A canonical temp directory holding the content directory `content_name`. `data_dir` is the candidate's DATA_DIR
    /// and is never created.
    struct GateFixture {
        _temp: tempfile::TempDir,
        base: PathBuf,
        content: PathBuf,
        data_dir: PathBuf,
    }

    fn gate_fixture(prefix: &str, content_name: &str, data_dir_name: &str) -> GateFixture {
        let temp = temp_dir(prefix);
        let base = fs::canonicalize(temp.path()).unwrap();
        let content = base.join(content_name);
        fs::create_dir(&content).unwrap();
        GateFixture {
            _temp: temp,
            content,
            data_dir: base.join(data_dir_name),
            base,
        }
    }

    /// A local configuration whose only root is `docs` at `content` with `history`, and `git.enabled` unset.
    fn single_root_config(
        content: &Path,
        data_dir: &Path,
        history: HistoryMode,
    ) -> PlainbaseConfig {
        let mut config = PlainbaseConfig::new(
            content.to_owned(),
            data_dir.to_owned(),
            "127.0.0.1".to_owned(),
            8080,
        );
        config.roots = Arc::new(
            RootsConfig::of(
                vec![local_root(RootName::PRIMARY, content, history)],
                RootsOrigin::Explicit,
                true,
                IndexSet::new(),
            )
            .unwrap(),
        );
        config
    }

    fn boot_gate(config: &PlainbaseConfig) -> Vec<RootGateVerdict> {
        let inputs =
            prepare_root_boot_inputs(config, &*ServerOpeners::new().open_local, inert()).unwrap();
        root_gate_verdicts(&inputs.registry, &inputs.probes).unwrap()
    }

    /// One entry's identity, mode, link count, size and modification time, with its link target or file bytes.
    type Entry = ((u64, u64, u32, u64, u64, i64, i64), Option<Vec<u8>>);

    /// `base` and every entry under it, by path relative to `base` (`base` itself is the empty path), without following
    /// links. `base`'s own entry shows an entry created and removed directly under it, through its modification time.
    fn tree(base: &Path) -> BTreeMap<PathBuf, Entry> {
        let mut entries = BTreeMap::new();
        let mut pending = vec![base.to_owned()];
        while let Some(path) = pending.pop() {
            let metadata = fs::symlink_metadata(&path).unwrap();
            let content = if metadata.is_symlink() {
                Some(
                    fs::read_link(&path)
                        .unwrap()
                        .into_os_string()
                        .into_encoded_bytes(),
                )
            } else if metadata.is_file() {
                Some(fs::read(&path).unwrap())
            } else {
                pending.extend(
                    fs::read_dir(&path)
                        .unwrap()
                        .map(|entry| entry.unwrap().path()),
                );
                None
            };
            let attributes = (
                metadata.dev(),
                metadata.ino(),
                metadata.mode(),
                metadata.nlink(),
                metadata.size(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            );
            entries.insert(
                path.strip_prefix(base).unwrap().to_owned(),
                (attributes, content),
            );
        }
        entries
    }

    fn ready() -> Vec<RootGateVerdict> {
        vec![RootGateVerdict::Ready {
            root: RootName::PRIMARY,
        }]
    }

    #[test]
    fn valid_auto_and_native_real_repositories_pass_public_proposal_without_source_content_git_or_destination_writes()
     {
        for history in [HistoryMode::Auto, HistoryMode::Native] {
            let fixture = gate_fixture("plainbase-migration-owned-", "content", "destination");
            raw_git(&fixture.content, &["init", "-q"]);
            let config = single_root_config(&fixture.content, &fixture.data_dir, history);
            let before = tree(&fixture.base);
            // The snapshot reaches into the repository, so a write anywhere under the base would show.
            assert!(before.contains_key(Path::new("content/.git/HEAD")));

            assert_eq!(boot_gate(&config), ready(), "{history:?}");

            assert_eq!(tree(&fixture.base), before, "{history:?}");
            assert!(!fixture.data_dir.exists(), "{history:?}");
        }
    }

    #[test]
    fn equivalent_invalid_native_history_is_refused_by_real_local_boot_with_no_filesystem_writes() {
        let fixture = gate_fixture("plainbase-migration-owned-", "content", "destination");
        let config = single_root_config(&fixture.content, &fixture.data_dir, HistoryMode::Native);
        let before = tree(&fixture.base);

        let verdicts = boot_gate(&config);

        let [RootGateVerdict::Refused { root, message }] = verdicts.as_slice() else {
            panic!("the native root must be refused, not {verdicts:?}");
        };
        assert_eq!(*root, RootName::PRIMARY);
        assert!(
            message.starts_with(&format!(
                "the root at {} declares `history = native`, but it has no `.git` DIRECTORY of its own (check 1).",
                fixture.content.display()
            )),
            "{message}"
        );
        assert_eq!(tree(&fixture.base), before);
        assert!(!fixture.content.join(".git").exists());
        assert!(!fixture.data_dir.join("git-home").exists());
    }

    #[test]
    fn shared_auto_history_gate_inspects_non_git_and_valid_repositories_unchanged_and_refuses_corrupt_git()
     {
        let fixture = gate_fixture("pb-preview", "content ü", "state");
        // The candidate names only CONTENT_DIR, so its `docs` root is synthesized with `history = auto`.
        let config = PlainbaseConfig::new(
            fixture.content.clone(),
            fixture.data_dir.clone(),
            "127.0.0.1".to_owned(),
            8080,
        );

        let before = tree(&fixture.base);
        assert_eq!(boot_gate(&config), ready());
        assert_eq!(tree(&fixture.base), before);

        raw_git_with_home(&fixture.content, Some(&fixture.base), &["init", "--quiet"]);
        let initialized = tree(&fixture.base);
        assert_eq!(boot_gate(&config), ready());
        assert_eq!(tree(&fixture.base), initialized);

        fs::remove_dir_all(fixture.content.join(".git")).unwrap();
        fs::create_dir(fixture.content.join(".git")).unwrap();
        fs::write(fixture.content.join(".git/HEAD"), "corrupt-sentinel").unwrap();
        let corrupt = tree(&fixture.base);
        let verdicts = boot_gate(&config);
        let [RootGateVerdict::Refused { root, message }] = verdicts.as_slice() else {
            panic!("the corrupt repository must be refused, not {verdicts:?}");
        };
        assert_eq!(*root, RootName::PRIMARY);
        assert!(
            message.starts_with(&format!(
                "Git mode is on but the repository at {} is not accessible (",
                fixture.content.display()
            )),
            "{message}"
        );
        assert_eq!(tree(&fixture.base), corrupt);
    }

    #[test]
    fn public_proposal_captures_canonical_authority_and_runs_real_local_native_history_gate_without_writes()
     {
        let fixture = gate_fixture("pb-migration-native-owned-", "content ü", "destination");
        fs::write(
            fixture.content.join("owner.md"),
            "preserve content and Git authority\n",
        )
        .unwrap();
        raw_git(&fixture.content, &["init", "-q"]);
        std::os::unix::fs::symlink(&fixture.content, fixture.base.join("content-alias")).unwrap();
        let config = single_root_config(&fixture.content, &fixture.data_dir, HistoryMode::Native);
        let before = tree(&fixture.base);

        assert_eq!(boot_gate(&config), ready());

        assert_eq!(tree(&fixture.base), before);
        assert!(!fixture.data_dir.exists());
    }
}
