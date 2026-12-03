//! Write, search and retirement tests over real app and search databases.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::runtime::ContentRepositories;
use plainbase_domain::compat::Clock;
use plainbase_domain::content::{ContentPathPolicy, CreateResult, TreePath};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{
    Agent, Principal, TokenSecretHasher, grant_for_tests, parse_token,
};
use plainbase_domain::repository::{
    AgentMode, ApiTokenMeta, ApiTokenRepository, ApiTokenRow, BindOutcome, DirtyPage,
    DirtyPageRepository, IdBinding, IdMapRepository, PageCheckpointRepository,
    RetirementRepository, RootTopologyRepository, Stage, StoreError, Supersession,
};
use plainbase_domain::root::{
    AbsenceProof, AtRisk, BindingEpoch, BindingRef, BindingStatus, ObservationEpoch, ObservationId,
    RootBinding, RootConvergence, RootName, RootTopology, RootedPageId, RootedPath,
};
use plainbase_domain::service::{ApiTokenService, CitationFactory, PassStamps};
use plainbase_fs::{IgnoreRules, LocalContentStore};
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::sqldelight::{
    AppDb, DatabaseFactory, PageIdColumnAdapter, RootNameColumnAdapter,
    SqlDelightApiTokenRepository, SqlDelightDirtyPageRepository, SqlDelightIdMapRepository,
    SqlDelightPageCheckpointRepository, SqlDelightRetirementRepository,
    SqlDelightRootTopologyRepository, TreePathColumnAdapter, query,
};
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use rusqlite::{Connection, ErrorCode, TransactionBehavior, named_params};
use time::OffsetDateTime;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};

type BoxError = Box<dyn Error + Send + Sync>;
type TestResult = Result<(), BoxError>;

// Write-lock hold probe. Each holder transaction runs on the real BEGIN IMMEDIATE app database over a seeded corpus,
// while a contender on its own connection issues its transaction inside the hold. The holder's statement count is
// pinned against the repositories, so a hold that skipped its work cannot pass. Hold durations, sample quotas and
// corpus-size sweeps are measurements and are not asserted here.

const BUSY_BUDGET_MS: i64 = 3_000;
/// The smallest corpus of the measurement run.
const N: usize = 1_000;
const CORPUS_ROOT_COUNT: usize = 4;
/// Every barrier and loop below is bounded, so a broken driver fails the trial instead of hanging the test.
const BARRIER_TIMEOUT: Duration = Duration::from_secs(30);
const JOIN_TIMEOUT: Duration = Duration::from_secs(60);
/// The apply transaction's per-proof freshness read (RootObservation `selectObservationAndEpoch`).
const FRESHNESS_SQL_FRAGMENT: &str = "SELECT observation_id, binding_epoch";
const PROBE_HOLDER_THREAD: &str = "write-lock-probe-holder";
const PROBE_CONTENDER_THREAD: &str = "write-lock-probe-contender";
const CALIBRATION_ID_PREFIX: &str = "b000";
const CONTENDER_ID_PREFIX: &str = "a000";

#[test]
fn cal_long_hold_busy_observability() -> TestResult {
    let seed = Seed::new(N)?;
    let trial = write_trial(&seed, Cell::new(Holder::CalLongHold, Some(Contender::C1)))?;
    assert!(
        trial.reasons.is_empty(),
        "CAL-LONG-HOLD was excluded: {:?}",
        trial.reasons
    );
    assert_eq!(
        trial.contender_outcome, "busy",
        "CAL-LONG-HOLD did not observe SQLITE_BUSY"
    );
    Ok(())
}

#[test]
fn h1_control_pair() -> TestResult {
    let seed = Seed::new(N)?;
    let deferred = write_trial(
        &seed,
        Cell {
            driver: DriverMode::Deferred,
            ..Cell::new(Holder::H1, None)
        },
    )?;
    let immediate = write_trial(&seed, Cell::new(Holder::H1, None))?;
    let failures: Vec<String> = [("H1-DEFERRED", &deferred), ("H1-IMMEDIATE-CTL", &immediate)]
        .into_iter()
        .filter(|(_, trial)| !trial.reasons.is_empty())
        .map(|(label, trial)| format!("{label} n={N}: {:?}", trial.reasons))
        .collect();
    assert!(failures.is_empty(), "{failures:#?}");
    // The reference arm is an oracle for the deferred driver only if its BEGIN left the write lock free, and the control
    // stands for the shipped driver only if its BEGIN took the lock before any statement ran.
    assert_eq!(deferred.write_lock_free_at_hold, Some(true));
    assert_eq!(immediate.write_lock_free_at_hold, Some(false));
    // Both arms run the same statements and leave the same checkpoint.
    assert_eq!(deferred.statements_in_hold, immediate.statements_in_hold);
    assert_eq!(deferred.final_checkpoint, immediate.final_checkpoint);
    assert_eq!(immediate.final_checkpoint, seed.checkpoint);
    Ok(())
}

#[test]
fn h1_replace_write_lock_hold() -> TestResult {
    holder_row("H1", Holder::H1)
}

#[test]
fn h2_surviving_apply_proofs_write_lock_hold() -> TestResult {
    holder_row("H2", Holder::H2)
}

#[test]
fn h2_full_covers_full_apply_proofs_write_lock_hold() -> TestResult {
    holder_row("H2-full", Holder::H2Full)
}

#[test]
fn h3a_stale_apply_proofs_write_lock_hold() -> TestResult {
    holder_row("H3a", Holder::H3a)
}

#[test]
fn h3b_stale_apply_proofs_write_lock_hold() -> TestResult {
    holder_row("H3b", Holder::H3b)
}

#[test]
fn h4_witnessed_apply_proofs_write_lock_hold() -> TestResult {
    holder_row("H4", Holder::H4)
}

#[test]
fn c2_tombstone_refused_spot_check() -> TestResult {
    let seed = Seed::new(N)?;
    // The refused bind contends with a surviving batch (H2) and with a batch of stale per-cover proofs (H3a).
    let mut failures = Vec::new();
    for core in [Holder::H2, Holder::H3a] {
        let trial = write_trial(&seed, Cell::new(core, Some(Contender::Spotcheck)))?;
        if !trial.reasons.is_empty() {
            failures.push(format!(
                "spot-check core={core:?} n={N}: {:?}",
                trial.reasons
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}

fn holder_row(label: &'static str, core: Holder) -> TestResult {
    let seed = Seed::new(N)?;
    // H4's witnessed shape retires nothing and H2-full is the most expensive row, so both pair with the writing
    // contender alone.
    let contenders: &[Contender] = match core {
        Holder::H4 | Holder::H2Full => &[Contender::C1],
        _ => &[Contender::C1, Contender::C2],
    };
    // Every cell runs before the assertion, so a failure reports each cell that broke.
    let mut failures = Vec::new();
    for &contender in contenders {
        let trial = write_trial(&seed, Cell::new(core, Some(contender)))?;
        if !trial.reasons.is_empty() {
            failures.push(format!(
                "{label} n={N} contender={contender:?}: {:?}",
                trial.reasons
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holder {
    /// Checkpoint replacement: one delete and one insert per page.
    H1,
    /// One surviving proof over a tenth of one root.
    H2,
    /// Surviving proofs over every durable binding of every root: what a whole-tree deletion plus a scan legally mints.
    H2Full,
    /// One proof per cover, all stale after a revoke.
    H3a,
    /// One proof per root, all stale after revoking every root.
    H3b,
    /// One proof per root, every cover witnessed, so nothing survives.
    H4,
    /// A write transaction held until the contender's busy budget runs out.
    CalLongHold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Contender {
    /// A fresh bind in the scratch root.
    C1,
    /// An unchanged scratch topology observation.
    C2,
    /// A bind the scratch tombstone refuses.
    Spotcheck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriverMode {
    Immediate,
    /// The reference arm: the same statements on a stock connection whose transactions begin DEFERRED.
    Deferred,
}

#[derive(Clone, Copy, Debug)]
struct Cell {
    core: Holder,
    contender: Option<Contender>,
    driver: DriverMode,
}

impl Cell {
    fn new(core: Holder, contender: Option<Contender>) -> Cell {
        Cell {
            core,
            contender,
            driver: DriverMode::Immediate,
        }
    }
}

/// A corpus database written once through the production factory and copied for every trial.
struct Seed {
    n: usize,
    path: PathBuf,
    bindings_by_root: IndexMap<RootName, Vec<BindingRef>>,
    checkpoint: IndexMap<RootedPageId, Option<TreePath>>,
    _dir: tempfile::TempDir,
}

impl Seed {
    fn new(n: usize) -> Result<Seed, BoxError> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(format!("seed-{n}.db"));
        let db = Arc::new(DatabaseFactory::create_driver(&path)?);
        let repos = Repos::new(&db);
        let mut bindings_by_root = IndexMap::new();
        let mut checkpoint = IndexMap::new();
        let mut ordinal = 0_u64;
        // The app database refuses a nested transaction on one thread, so each bind commits on its own instead of
        // joining one outer seeding transaction.
        for corpus_root in corpus_roots() {
            let refs: &mut Vec<BindingRef> =
                bindings_by_root.entry(corpus_root.clone()).or_default();
            for index in 0..n / CORPUS_ROOT_COUNT {
                let page = tree_path(&format!(
                    "section-{:03}/page-{:03}.md",
                    index / 1_000,
                    index % 1_000
                ));
                let id = page_id(&format!("00000000-0000-4000-8000-{ordinal:012x}"));
                let rooted = RootedPath {
                    root: corpus_root.clone(),
                    path: page.clone(),
                };
                assert_eq!(
                    repos
                        .id_map
                        .bind(&rooted, id, true, &Supersession::none())?,
                    BindOutcome::Bound
                );
                refs.push(BindingRef {
                    path: page.clone(),
                    id,
                });
                checkpoint.insert(
                    RootedPageId {
                        root: corpus_root.clone(),
                        id,
                    },
                    Some(page),
                );
                ordinal += 1;
            }
        }
        // X is displaced by Y at the first path, so X's tombstone refuses any other path.
        assert_eq!(
            repos.id_map.bind(
                &tombstone_path(),
                tombstone_x(),
                true,
                &Supersession::none()
            )?,
            BindOutcome::Bound
        );
        assert_eq!(
            repos.id_map.bind(
                &tombstone_path(),
                tombstone_y(),
                true,
                &Supersession::none()
            )?,
            BindOutcome::Bound
        );
        assert_eq!(
            repos.id_map.bind(
                &tombstone_path_2(),
                tombstone_x(),
                true,
                &Supersession::none()
            )?,
            expected_tombstone_refusal()
        );
        repos.checkpoints.replace(&checkpoint)?;
        assert_eq!(repos.checkpoints.load(), checkpoint);
        for (root_name, binding) in root_bindings() {
            repos.topology.observe_binding(&root_name, &binding)?;
        }
        for root_name in corpus_roots().into_iter().chain([scratch()]) {
            repos.retirements.observation(&root_name)?;
            repos.retirements.binding_epoch(&root_name)?;
        }
        // The production factory's busy budget, which every trial driver is built with.
        assert_eq!(
            db.autocommit(|c| busy_timeout_ms(c).map_err(sql_error))?,
            BUSY_BUDGET_MS
        );
        db.close()?;
        for suffix in ["-journal", "-wal", "-shm"] {
            let sidecar = sidecar(&path, suffix);
            assert!(
                !sidecar.exists(),
                "seed sidecar remains: {}",
                sidecar.display()
            );
        }
        Ok(Seed {
            n,
            path,
            bindings_by_root,
            checkpoint,
            _dir: dir,
        })
    }

    fn bindings(&self, root: &RootName) -> &[BindingRef] {
        self.bindings_by_root.get(root).map_or(&[], Vec::as_slice)
    }
}

#[derive(Clone)]
struct Repos {
    db: Arc<AppDb>,
    id_map: Arc<SqlDelightIdMapRepository>,
    checkpoints: Arc<SqlDelightPageCheckpointRepository>,
    retirements: Arc<SqlDelightRetirementRepository>,
    topology: Arc<SqlDelightRootTopologyRepository>,
}

impl Repos {
    fn new(db: &Arc<AppDb>) -> Repos {
        Repos {
            db: Arc::clone(db),
            id_map: Arc::new(SqlDelightIdMapRepository::new(Arc::clone(db))),
            checkpoints: Arc::new(SqlDelightPageCheckpointRepository::new(Arc::clone(db))),
            retirements: Arc::new(SqlDelightRetirementRepository::new(Arc::clone(db))),
            topology: Arc::new(SqlDelightRootTopologyRepository::new(Arc::clone(db))),
        }
    }
}

struct HolderPlan {
    proofs: Vec<AbsenceProof>,
    witnessed: HashSet<RootedPageId>,
    /// Bindings the proofs cover.
    k: usize,
    /// Proofs in the batch.
    p: usize,
}

enum ContenderReturn {
    Bind(BindOutcome),
    Topology(RootTopology),
}

struct Trial {
    /// Every reason the holder or contender side of this trial is invalid; empty for a valid trial.
    reasons: Vec<String>,
    contender_outcome: &'static str,
    /// Whether an independent zero-timeout BEGIN IMMEDIATE succeeded while the holder sat just past its BEGIN.
    write_lock_free_at_hold: Option<bool>,
    statements_in_hold: usize,
    final_checkpoint: IndexMap<RootedPageId, Option<TreePath>>,
}

/// Rows counted after a trial, outside every role.
struct Counts {
    corpus: usize,
    scratch: usize,
    page_checkpoints: usize,
}

/// What one trial's traced connections report, ordered by one shared sequence. A role is told apart by its thread's
/// name; statements on any other thread (setup and final reads) are not counted.
#[derive(Default)]
struct Probe {
    sequence: AtomicU64,
    /// Set only around the holder's call, so its connection setup and the trial's own reads stay uncounted.
    armed: AtomicBool,
    holder: Role,
    contender: Role,
    gate: Mutex<Gate>,
    changed: Condvar,
}

/// Sequence numbers of one role's transaction boundaries (0 = not seen) and the statements it ran inside one.
#[derive(Default)]
struct Role {
    begin_issued: AtomicU64,
    begin_returned: AtomicU64,
    end_issued: AtomicU64,
    open: AtomicBool,
    statements: AtomicUsize,
    freshness_reads: AtomicUsize,
}

#[derive(Default)]
struct Gate {
    holder_ready: bool,
    released: bool,
    failures: Vec<String>,
}

impl Probe {
    fn tick(&self) -> u64 {
        self.sequence.fetch_add(1, SeqCst) + 1
    }

    fn observe(&self, event: TraceEvent<'_>) {
        let holder = match thread::current().name() {
            Some(PROBE_HOLDER_THREAD) if self.armed.load(SeqCst) => true,
            Some(PROBE_CONTENDER_THREAD) => false,
            _ => return,
        };
        let role = if holder {
            &self.holder
        } else {
            &self.contender
        };
        match event {
            // A statement trace fires when the statement starts, before BEGIN waits on the busy handler.
            TraceEvent::Stmt(_, sql) if sql.starts_with("BEGIN") => {
                role.begin_issued.store(self.tick(), SeqCst);
                if !holder {
                    self.release();
                }
            }
            TraceEvent::Stmt(_, sql)
                if ["END", "COMMIT", "ROLLBACK"]
                    .iter()
                    .any(|end| sql.starts_with(end)) =>
            {
                role.open.store(false, SeqCst);
                role.end_issued.store(self.tick(), SeqCst);
            }
            TraceEvent::Stmt(_, sql) if role.open.load(SeqCst) => {
                role.statements.fetch_add(1, SeqCst);
                if holder && sql.contains(FRESHNESS_SQL_FRAGMENT) {
                    role.freshness_reads.fetch_add(1, SeqCst);
                }
            }
            // A profile trace fires when the statement finishes, so after BEGIN it marks the return, busy or not. A
            // contender whose BEGIN came back busy runs nothing more on that lease.
            TraceEvent::Profile(statement, _) if statement.sql().starts_with("BEGIN") => {
                role.begin_returned.store(self.tick(), SeqCst);
                role.open.store(true, SeqCst);
                if holder {
                    self.hold();
                }
            }
            _ => {}
        }
    }

    fn lock(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Parks the holder just past its BEGIN until the contender has issued its own, or the lock probe has run.
    fn hold(&self) {
        let mut gate = self.lock();
        gate.holder_ready = true;
        self.changed.notify_all();
        let (mut gate, wait) = self
            .changed
            .wait_timeout_while(gate, BARRIER_TIMEOUT, |gate| !gate.released)
            .unwrap_or_else(PoisonError::into_inner);
        if wait.timed_out() {
            gate.failures
                .push("barrier:holder was not released".to_owned());
        }
    }

    fn release(&self) {
        self.lock().released = true;
        self.changed.notify_all();
    }

    /// Lets a waiter go on even when the holder failed before its BEGIN.
    fn holder_finished(&self) {
        self.lock().holder_ready = true;
        self.changed.notify_all();
    }

    #[must_use]
    fn await_holder(&self) -> bool {
        let gate = self.lock();
        let (mut gate, wait) = self
            .changed
            .wait_timeout_while(gate, BARRIER_TIMEOUT, |gate| !gate.holder_ready)
            .unwrap_or_else(PoisonError::into_inner);
        if wait.timed_out() {
            gate.failures.push("barrier:holder did not arm".to_owned());
        }
        !wait.timed_out()
    }
}

fn traced(mut connection: Connection, probe: &Arc<Probe>) -> rusqlite::Result<Connection> {
    let probe = Arc::clone(probe);
    connection.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_PROFILE,
        Some(move |event: TraceEvent<'_>| probe.observe(event)),
    )?;
    Ok(connection)
}

/// The production driver as `DatabaseFactory::create_driver` builds it (the 3000 ms budget, then migration), over a
/// caller's opener so a test can trace every pooled connection.
fn production_driver(
    opener: impl Fn() -> rusqlite::Result<Connection> + Send + Sync + 'static,
) -> Result<Arc<AppDb>, BoxError> {
    Ok(Arc::new(DatabaseFactory::migrate_or_close(AppDb::new(
        opener,
        Duration::from_millis(BUSY_BUDGET_MS.unsigned_abs()),
    ))?))
}

fn write_trial(seed: &Seed, cell: Cell) -> Result<Trial, BoxError> {
    let dir = tempfile::tempdir()?;
    let live = dir.path().join("live.db");
    fs::copy(&seed.path, &live)?;
    let probe = Arc::new(Probe::default());
    let open_path = live.clone();
    let open_probe = Arc::clone(&probe);
    let db = production_driver(move || traced(Connection::open(&open_path)?, &open_probe))?;
    let oracle = match cell.driver {
        DriverMode::Immediate => None,
        DriverMode::Deferred => {
            let connection = traced(Connection::open(&live)?, &probe)?;
            connection.busy_timeout(Duration::from_millis(BUSY_BUDGET_MS.unsigned_abs()))?;
            Some(connection)
        }
    };
    let precondition = match &oracle {
        Some(connection) => busy_timeout_ms(connection)?,
        None => db.autocommit(|c| busy_timeout_ms(c).map_err(sql_error))?,
    } == BUSY_BUDGET_MS;
    let repos = Repos::new(&db);
    let baseline_scratch = count_root(&db, &scratch())?;
    let plan = Arc::new(prepare_holder_plan(cell.core, seed, &repos.retirements)?);

    let contender = cell
        .contender
        .map(|contender| spawn_contender(contender, Arc::clone(&probe), repos.clone()))
        .transpose()?;
    let holder = spawn_holder(
        cell.core,
        Arc::clone(&plan),
        repos.clone(),
        oracle,
        seed.checkpoint.clone(),
        Arc::clone(&probe),
    )?;
    let mut lock_probe = Ok(None);
    if cell.contender.is_none() {
        lock_probe = (probe.await_holder() && probe.holder.begin_returned.load(SeqCst) != 0)
            .then(|| write_lock_free(&live))
            .transpose();
        probe.release();
    }
    let joined = join(holder, "holder").and_then(|holder| {
        contender
            .map(|contender| join(contender, "contender"))
            .transpose()
            .map(|contender| (holder, contender))
    });
    let (holder_result, contender_result) = match joined {
        Ok(results) => results,
        Err(failure) => {
            // A surviving thread may still hold a lease, so neither close the database nor remove its directory.
            let _ = dir.keep();
            return Err(failure);
        }
    };
    let write_lock_free_at_hold = lock_probe?;

    let counts = Counts {
        corpus: corpus_roots()
            .iter()
            .map(|root| count_root(&db, root))
            .sum::<Result<usize, StoreError>>()?,
        scratch: count_root(&db, &scratch())?,
        page_checkpoints: count(&db, "SELECT COUNT(*) FROM page_checkpoint", [])?,
    };
    let final_checkpoint = repos.checkpoints.load();
    db.close()?;

    let mut reasons = std::mem::take(&mut probe.lock().failures);
    reasons.extend(match &holder_result {
        Err(failure) => Some(format!("holder:failure:{failure}")),
        Ok(_) if !precondition => {
            Some(format!("holder:precondition_busy_timeout:{BUSY_BUDGET_MS}"))
        }
        Ok(retired) => check_holder(cell.core, seed.n, &plan, retired.as_ref(), &probe, &counts),
    });
    let contender_outcome = contender_outcome(contender_result.as_ref());
    if let Some(contender) = cell.contender {
        reasons.extend(check_contender(
            contender,
            contender_outcome,
            &probe,
            baseline_scratch,
            counts.scratch,
            contender_result.as_ref(),
        ));
    } else if counts.scratch != baseline_scratch {
        reasons.push("contender:scratch_delta".to_owned());
    }
    Ok(Trial {
        reasons,
        contender_outcome,
        write_lock_free_at_hold,
        statements_in_hold: probe.holder.statements.load(SeqCst),
        final_checkpoint,
    })
}

/// A role's thread and the channel its single result arrives on.
type Worker<T> = (JoinHandle<()>, mpsc::Receiver<T>);

fn spawn_contender(
    contender: Contender,
    probe: Arc<Probe>,
    repos: Repos,
) -> std::io::Result<Worker<Result<ContenderReturn, StoreError>>> {
    let (sender, receiver) = mpsc::channel();
    let handle = thread::Builder::new()
        .name(PROBE_CONTENDER_THREAD.to_owned())
        .spawn(move || {
            let result = if probe.await_holder() {
                match contender {
                    Contender::C1 => repos
                        .id_map
                        .bind(
                            &contender_path(),
                            contender_id(),
                            true,
                            &Supersession::none(),
                        )
                        .map(ContenderReturn::Bind),
                    Contender::C2 => repos
                        .topology
                        .observe_binding(&scratch(), &scratch_binding())
                        .map(ContenderReturn::Topology),
                    Contender::Spotcheck => repos
                        .id_map
                        .bind(
                            &tombstone_path_2(),
                            tombstone_x(),
                            true,
                            &Supersession::none(),
                        )
                        .map(ContenderReturn::Bind),
                }
            } else {
                Err(StoreError::new("holder did not arm"))
            };
            let _ = sender.send(result);
        })?;
    Ok((handle, receiver))
}

type Retired = Option<IndexSet<RootedPageId>>;

fn spawn_holder(
    core: Holder,
    plan: Arc<HolderPlan>,
    repos: Repos,
    oracle: Option<Connection>,
    replacement: IndexMap<RootedPageId, Option<TreePath>>,
    probe: Arc<Probe>,
) -> std::io::Result<Worker<Result<Retired, BoxError>>> {
    let (sender, receiver) = mpsc::channel();
    let handle = thread::Builder::new()
        .name(PROBE_HOLDER_THREAD.to_owned())
        .spawn(move || {
            probe.armed.store(true, SeqCst);
            let result = run_holder(core, &plan, &repos, oracle, &replacement, &probe);
            probe.armed.store(false, SeqCst);
            probe.holder_finished();
            let _ = sender.send(result);
        })?;
    Ok((handle, receiver))
}

fn run_holder(
    core: Holder,
    plan: &HolderPlan,
    repos: &Repos,
    oracle: Option<Connection>,
    replacement: &IndexMap<RootedPageId, Option<TreePath>>,
    probe: &Probe,
) -> Result<Retired, BoxError> {
    match core {
        Holder::H1 => {
            match oracle {
                Some(connection) => deferred_replace(connection, replacement)?,
                None => repos.checkpoints.replace(replacement)?,
            }
            Ok(None)
        }
        Holder::H2 | Holder::H2Full | Holder::H3a | Holder::H3b | Holder::H4 => Ok(Some(
            repos
                .retirements
                .apply_proofs(&plan.proofs, &plan.witnessed, &HashSet::new, &[])?,
        )),
        Holder::CalLongHold => {
            calibration_hold(&repos.db, probe)?;
            Ok(None)
        }
    }
}

fn join<T>((handle, receiver): Worker<T>, name: &str) -> Result<T, BoxError> {
    let result = receiver.recv_timeout(JOIN_TIMEOUT).map_err(|_| {
        format!(
            "{name} thread did not finish within {} ms",
            JOIN_TIMEOUT.as_millis()
        )
    })?;
    handle
        .join()
        .map_err(|_| format!("{name} thread panicked"))?;
    Ok(result)
}

/// The checkpoint replacement's own statements on a stock connection whose transaction begins DEFERRED, so the write
/// lock is taken at the first write rather than at BEGIN.
fn deferred_replace(
    mut connection: Connection,
    replacement: &IndexMap<RootedPageId, Option<TreePath>>,
) -> Result<(), BoxError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
    transaction.execute(query("PageCheckpoint", "deleteAll")?, [])?;
    let insert = query("PageCheckpoint", "insertRow")?;
    for (rooted, url_path) in replacement {
        transaction.execute(
            insert,
            named_params! {
                ":id": PageIdColumnAdapter::encode(rooted.id),
                ":root": RootNameColumnAdapter::encode(&rooted.root),
                ":urlPath": url_path.as_ref().map(TreePathColumnAdapter::encode),
            },
        )?;
    }
    transaction.commit()?;
    Ok(())
}

/// Keeps writing scratch checkpoint rows until the contender's BEGIN comes back, so the hold outlasts its busy budget.
fn calibration_hold(db: &AppDb, probe: &Probe) -> Result<(), StoreError> {
    db.write(|c| {
        let deadline = Instant::now() + BARRIER_TIMEOUT;
        let insert = query("PageCheckpoint", "insertRow")?;
        let mut index = 0_u64;
        while probe.contender.begin_returned.load(SeqCst) == 0 {
            if Instant::now() >= deadline {
                return Err(StoreError::new(
                    "the contender's BEGIN did not return within the barrier timeout",
                ));
            }
            let id = page_id(&format!(
                "00000000-0000-{CALIBRATION_ID_PREFIX}-8000-{index:012x}"
            ));
            let url_path = tree_path(&format!("cal/page-{index:06}.md"));
            c.execute(
                insert,
                named_params! {
                    ":id": PageIdColumnAdapter::encode(id),
                    ":root": RootNameColumnAdapter::encode(&scratch()),
                    ":urlPath": TreePathColumnAdapter::encode(&url_path),
                },
            )
            .map_err(sql_error)?;
            index += 1;
            // Paced, since the row volume is not what is measured; the lock stays held across the pause.
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    })
}

fn prepare_holder_plan(
    core: Holder,
    seed: &Seed,
    retirements: &SqlDelightRetirementRepository,
) -> Result<HolderPlan, BoxError> {
    let k = seed.n / 10;
    let guides = guides();
    let plan = match core {
        Holder::H1 => HolderPlan {
            proofs: Vec::new(),
            witnessed: HashSet::new(),
            k: seed.n,
            p: 0,
        },
        Holder::CalLongHold => HolderPlan {
            proofs: Vec::new(),
            witnessed: HashSet::new(),
            k: 0,
            p: 0,
        },
        Holder::H2 => {
            let observation = retirements.observation(&guides)?;
            let epoch = retirements.binding_epoch(&guides)?;
            let covers = seed.bindings(&guides).iter().take(k).cloned().collect();
            HolderPlan {
                proofs: vec![epoch_proof(&guides, observation, epoch, covers)?],
                witnessed: HashSet::new(),
                k,
                p: 1,
            }
        }
        Holder::H2Full => {
            let proofs = corpus_roots()
                .iter()
                .map(|root| {
                    let covers = seed.bindings(root).iter().cloned().collect();
                    epoch_proof(
                        root,
                        retirements.observation(root)?,
                        retirements.binding_epoch(root)?,
                        covers,
                    )
                })
                .collect::<Result<Vec<_>, BoxError>>()?;
            // Summed from the actual cover sets rather than assumed to be n, so an uneven seed shows as a pin failure.
            let k = proofs.iter().map(|proof| proof.covers().len()).sum();
            HolderPlan {
                proofs,
                witnessed: HashSet::new(),
                k,
                p: CORPUS_ROOT_COUNT,
            }
        }
        Holder::H3a => {
            let observation = retirements.observation(&guides)?;
            let epoch = retirements.binding_epoch(&guides)?;
            let proofs = seed
                .bindings(&guides)
                .iter()
                .take(k)
                .map(|binding| {
                    epoch_proof(
                        &guides,
                        observation,
                        epoch,
                        IndexSet::from([binding.clone()]),
                    )
                })
                .collect::<Result<Vec<_>, BoxError>>()?;
            retirements.revoke(&guides)?;
            assert_ne!(
                retirements.observation(&guides)?,
                observation,
                "H3a refutation precondition did not change observation"
            );
            HolderPlan {
                proofs,
                witnessed: HashSet::new(),
                k,
                p: k,
            }
        }
        Holder::H3b | Holder::H4 => {
            let mut observations = Vec::new();
            let mut proofs = Vec::new();
            for root in corpus_roots() {
                let observation = retirements.observation(&root)?;
                let covers = seed
                    .bindings(&root)
                    .iter()
                    .take(k / CORPUS_ROOT_COUNT)
                    .cloned()
                    .collect();
                proofs.push(epoch_proof(
                    &root,
                    observation,
                    retirements.binding_epoch(&root)?,
                    covers,
                )?);
                observations.push((root, observation));
            }
            if core == Holder::H3b {
                for (root, _) in &observations {
                    retirements.revoke(root)?;
                }
                for (root, observation) in &observations {
                    assert_ne!(
                        retirements.observation(root)?,
                        *observation,
                        "H3b refutation precondition did not change observation"
                    );
                }
                HolderPlan {
                    proofs,
                    witnessed: HashSet::new(),
                    k,
                    p: CORPUS_ROOT_COUNT,
                }
            } else {
                let witnessed = proofs
                    .iter()
                    .flat_map(|proof| {
                        proof.covers().iter().map(|binding| RootedPageId {
                            root: proof.root().clone(),
                            id: binding.id,
                        })
                    })
                    .collect();
                assert!(
                    proofs.iter().all(|proof| proof.source().inferred()),
                    "H4 source is not inferred"
                );
                HolderPlan {
                    proofs,
                    witnessed,
                    k,
                    p: CORPUS_ROOT_COUNT,
                }
            }
        }
    };
    Ok(plan)
}

/// An EPOCH proof over exactly `covers`, stamped with `observation` and `epoch`.
// Only the absence pass can stamp an inferred proof. The confirmation is earned through the public epoch API on an
// independent token store, so the trial database's tokens stay untouched.
fn epoch_proof(
    root: &RootName,
    observation: ObservationId,
    epoch: BindingEpoch,
    covers: IndexSet<BindingRef>,
) -> Result<AbsenceProof, BoxError> {
    let tokens = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    // Watching and opening the epoch each revoke once, landing on `observation`.
    tokens.write(|c| {
        c.execute(
            query("RootObservation", "upsertObservation")?,
            named_params! { ":root": root.value(), ":observationId": observation.value().wrapping_sub(2) },
        )
        .map_err(sql_error)
    })?;
    let epochs = ObservationEpoch::new(
        Arc::new(SqlDelightRetirementRepository::new(tokens)),
        Arc::new(RootConvergence::new()),
    );
    epochs.observing(root)?;
    assert_eq!(epochs.establish(root)?, Some(observation));
    let stamps = PassStamps::for_tests(HashMap::new(), HashMap::from([(root.clone(), epoch)]));
    let paths = covers.iter().map(|binding| binding.path.clone()).collect();
    assert!(
        epochs
            .scanned(&stamps, root, &paths, &HashSet::new(), &covers)?
            .is_none()
    );
    let confirmation = epochs
        .scanned(&stamps, root, &HashSet::new(), &HashSet::new(), &covers)?
        .ok_or("the confirming scan proved nothing gone")?;
    Ok(AbsenceProof::epoch(&stamps, root.clone(), confirmation))
}

fn check_holder(
    core: Holder,
    n: usize,
    plan: &HolderPlan,
    retired: Option<&IndexSet<RootedPageId>>,
    probe: &Probe,
    counts: &Counts,
) -> Option<String> {
    let holder = &probe.holder;
    let end = holder.end_issued.load(SeqCst);
    if holder.begin_returned.load(SeqCst) == 0 || end == 0 {
        return Some("holder:no_hold".to_owned());
    }
    let freshness = holder.freshness_reads.load(SeqCst);
    let retired_shape =
        |expected_freshness: usize, expected_retired: usize, expected_corpus: usize| {
            let Some(retired) = retired else {
                return Some("holder:no_returned_set".to_owned());
            };
            if freshness != expected_freshness {
                Some(format!(
                    "holder:freshness_reads:{freshness}!={expected_freshness}"
                ))
            } else if retired.len() != expected_retired {
                Some(format!(
                    "holder:retired_count:{}!={expected_retired}",
                    retired.len()
                ))
            } else if counts.corpus != expected_corpus {
                Some(format!(
                    "holder:corpus_count:{}!={expected_corpus}",
                    counts.corpus
                ))
            } else {
                None
            }
        };
    let (expected_statements, shape) = match core {
        Holder::H1 => (
            n + 1,
            (counts.page_checkpoints != n).then(|| "holder:page_checkpoint_count".to_owned()),
        ),
        // Five statements per retired cover (select, retire, delete binding, delete checkpoint, delete dirty row) plus
        // one freshness read per proof.
        Holder::H2 | Holder::H2Full => (
            5 * plan.k + plan.p,
            retired_shape(plan.p, plan.k, n - plan.k),
        ),
        Holder::H3a => (plan.k, retired_shape(plan.k, 0, n)),
        Holder::H3b => (CORPUS_ROOT_COUNT, retired_shape(CORPUS_ROOT_COUNT, 0, n)),
        Holder::H4 => (0, retired_shape(0, 0, n)),
        Holder::CalLongHold => {
            // The contender's busy reply must arrive while the hold is still open.
            let reply = probe.contender.begin_returned.load(SeqCst);
            return (reply == 0 || reply >= end).then(|| "holder:calibration_hold".to_owned());
        }
    };
    let statements = holder.statements.load(SeqCst);
    if statements != expected_statements {
        return Some(format!(
            "holder:statements:{statements}!={expected_statements}"
        ));
    }
    shape
}

fn contender_outcome(result: Option<&Result<ContenderReturn, StoreError>>) -> &'static str {
    match result {
        None => "none",
        Some(Err(failure)) if is_busy(failure) => "busy",
        Some(Err(_)) => "error",
        Some(Ok(ContenderReturn::Bind(BindOutcome::Bound))) => "bound",
        Some(Ok(ContenderReturn::Bind(BindOutcome::Refused { .. }))) => "refused",
        Some(Ok(ContenderReturn::Topology(_))) => "returned",
    }
}

fn check_contender(
    contender: Contender,
    outcome: &str,
    probe: &Probe,
    baseline_scratch: usize,
    scratch: usize,
    result: Option<&Result<ContenderReturn, StoreError>>,
) -> Vec<String> {
    let statements = probe.contender.statements.load(SeqCst);
    let mut reasons = Vec::new();
    let mut fail = |condition: bool, reason: String| {
        if condition {
            reasons.push(reason);
        }
    };
    if outcome == "busy" {
        fail(
            statements != 0,
            format!("contender:busy_statements:{statements}!=0"),
        );
        fail(
            scratch != baseline_scratch,
            "contender:busy_scratch_delta".to_owned(),
        );
    } else {
        match contender {
            Contender::C1 => {
                fail(outcome != "bound", format!("contender:outcome:{outcome}"));
                fail(
                    statements != 6,
                    format!("contender:statements:{statements}!=6"),
                );
                fail(
                    scratch != baseline_scratch + 1,
                    "contender:scratch_delta".to_owned(),
                );
            }
            Contender::C2 => {
                let topology = match result {
                    Some(Ok(ContenderReturn::Topology(topology))) => Some(topology),
                    _ => None,
                };
                fail(
                    outcome != "returned",
                    format!("contender:outcome:{outcome}"),
                );
                fail(
                    statements != 1,
                    format!("contender:statements:{statements}!=1"),
                );
                fail(
                    topology.is_none_or(|topology| {
                        topology.binding != scratch_binding()
                            || topology.status != BindingStatus::Unresolved
                            || topology.at_risk != scratch_at_risk()
                    }),
                    "contender:topology_value".to_owned(),
                );
                fail(
                    scratch != baseline_scratch,
                    "contender:scratch_delta".to_owned(),
                );
            }
            Contender::Spotcheck => {
                let refused = match result {
                    Some(Ok(ContenderReturn::Bind(bound))) => Some(bound),
                    _ => None,
                };
                fail(outcome != "refused", format!("contender:outcome:{outcome}"));
                fail(
                    refused != Some(&expected_tombstone_refusal()),
                    format!("contender:refused_value:{refused:?}"),
                );
                fail(
                    statements != 1,
                    format!("contender:statements:{statements}!=1"),
                );
                fail(
                    scratch != baseline_scratch,
                    "contender:scratch_delta".to_owned(),
                );
            }
        }
    }
    let issued = probe.contender.begin_issued.load(SeqCst);
    let returned = probe.contender.begin_returned.load(SeqCst);
    let hold_start = probe.holder.begin_returned.load(SeqCst);
    let hold_end = probe.holder.end_issued.load(SeqCst);
    fail(issued <= hold_start, "contender:pre-hold-issue".to_owned());
    // The contention witness. The contender issued its BEGIN inside the hold, so with a BEGIN IMMEDIATE driver it can
    // return only with a busy reply while the hold is open, or after the holder has started its commit.
    if outcome == "busy" {
        fail(
            returned == 0 || returned >= hold_end,
            "contender:busy_after_hold".to_owned(),
        );
    } else {
        fail(
            returned <= hold_end,
            "contender:begin_returned_inside_hold".to_owned(),
        );
    }
    reasons
}

fn is_busy(failure: &StoreError) -> bool {
    std::iter::successors(Some(failure as &(dyn Error + 'static)), |&error| {
        error.source()
    })
    .any(|error| {
        error
            .downcast_ref::<rusqlite::Error>()
            .and_then(rusqlite::Error::sqlite_error_code)
            == Some(ErrorCode::DatabaseBusy)
    })
}

/// Whether an independent connection can take the write lock right now, without waiting.
fn write_lock_free(path: &Path) -> rusqlite::Result<bool> {
    let probe = Connection::open(path)?;
    probe.busy_timeout(Duration::ZERO)?;
    match probe.execute_batch("BEGIN IMMEDIATE") {
        Ok(()) => {
            probe.execute_batch("ROLLBACK")?;
            Ok(true)
        }
        Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => Ok(false),
        Err(error) => Err(error),
    }
}

fn busy_timeout_ms(connection: &Connection) -> rusqlite::Result<i64> {
    connection.query_row("PRAGMA busy_timeout", [], |row| row.get(0))
}

fn count(db: &AppDb, sql: &str, params: impl rusqlite::Params) -> Result<usize, StoreError> {
    let rows: i64 = db.autocommit(|c| {
        c.query_row(sql, params, |row| row.get(0))
            .map_err(sql_error)
    })?;
    usize::try_from(rows).map_err(|error| StoreError::caused_by(error.to_string(), error))
}

fn count_root(db: &AppDb, root: &RootName) -> Result<usize, StoreError> {
    count(
        db,
        "SELECT COUNT(*) FROM id_map WHERE root = ?1",
        [root.value()],
    )
}

fn sql_error(error: rusqlite::Error) -> StoreError {
    StoreError::caused_by(error.to_string(), error)
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn root(raw: &str) -> RootName {
    RootName::require(raw).expect("valid root name")
}

fn tree_path(raw: &str) -> TreePath {
    TreePath::require(raw).expect("valid tree path")
}

fn page_id(raw: &str) -> PageId {
    PageId::require(raw).expect("valid page id")
}

fn guides() -> RootName {
    root("guides")
}

fn scratch() -> RootName {
    root("scratch")
}

fn corpus_roots() -> [RootName; CORPUS_ROOT_COUNT] {
    [
        RootName::PRIMARY,
        guides(),
        root("runbooks"),
        root("archive"),
    ]
}

fn root_bindings() -> [(RootName, RootBinding); 5] {
    let [docs, guides, runbooks, archive] = corpus_roots();
    [
        (docs, RootBinding::new("/probe/docs")),
        (guides, RootBinding::new("/probe/guides")),
        (runbooks, RootBinding::new("/probe/runbooks")),
        (archive, RootBinding::new("/probe/archive")),
        (scratch(), scratch_binding()),
    ]
}

fn scratch_binding() -> RootBinding {
    RootBinding::new("/probe/scratch")
}

fn contender_path() -> RootedPath {
    RootedPath {
        root: scratch(),
        path: tree_path("contender/page-000.md"),
    }
}

fn contender_id() -> PageId {
    page_id(&format!(
        "00000000-0000-{CONTENDER_ID_PREFIX}-8000-000000000000"
    ))
}

fn tombstone_x() -> PageId {
    page_id("00000000-0000-9000-8000-000000000000")
}

fn tombstone_y() -> PageId {
    page_id("00000000-0000-9000-8000-000000000001")
}

fn tombstone_path() -> RootedPath {
    RootedPath {
        root: scratch(),
        path: tree_path("tomb-p1.md"),
    }
}

fn tombstone_path_2() -> RootedPath {
    RootedPath {
        root: scratch(),
        path: tree_path("tomb-p2.md"),
    }
}

fn scratch_at_risk() -> AtRisk {
    AtRisk::Bindings {
        refs: IndexSet::from([BindingRef {
            path: tombstone_path().path,
            id: tombstone_y(),
        }]),
    }
}

fn expected_tombstone_refusal() -> BindOutcome {
    BindOutcome::Refused {
        id: tombstone_x(),
        held_by: tombstone_path(),
        retired: true,
    }
}

// Repository, service and store tests that observe the statements a call executes, the locks it holds and the rows it
// leaves. A recorder traces every pooled connection, so a write that changes no row still shows up.

const BEGIN: &str = "BEGIN IMMEDIATE";
const END: &str = "END TRANSACTION";
const ROLLBACK: &str = "ROLLBACK TRANSACTION";
const EPOCH_READ: &str = "RootObservation.selectConfirmationEpoch";
const BINDINGS_READ: &str = "IdMap.selectRootBindingsForConfirmation";
const EPOCH_ADVANCE: &str = "RootObservation.advanceBindingEpochIfCurrent";
const DIRTY_MARK: &str = "DirtyPage.upsert";
const DIRTY_READ: &str = "DirtyPage.selectByRootId";
/// The labeled queries these tests name in a recorded sequence.
const LABELS: [(&str, &str); 5] = [
    ("RootObservation", "selectConfirmationEpoch"),
    ("IdMap", "selectRootBindingsForConfirmation"),
    ("RootObservation", "advanceBindingEpochIfCurrent"),
    ("DirtyPage", "upsert"),
    ("DirtyPage", "selectByRootId"),
];
const LOG_TIMEOUT: Duration = Duration::from_secs(10);
const HOUR: Duration = Duration::from_secs(3_600);

#[test]
fn unchanged_confirmation_advances_only_the_root_binding_epoch_once_with_no_per_page_writes()
-> TestResult {
    let world = ConfirmationWorld::new()?;
    let expected = world.pair(41)?;
    let bindings = world.ids.bindings()?;
    let tombstones = world.ids.retired_bindings()?;
    let observation = world.observation()?;
    let epoch = world.epoch()?;
    world.audit_writes()?;
    world.recorder.take();

    assert!(world.ids.confirm_unchanged_bindings(&expected)?);

    // One transaction whose only write is the guarded root epoch update; no per-page statement runs, not even one
    // that changes no row.
    assert_eq!(
        world.recorder.take(),
        [
            BEGIN,
            EPOCH_READ,
            BINDINGS_READ,
            EPOCH_ADVANCE,
            "trigger epoch_update",
            "trigger step INSERT INTO writes VALUES('epoch')",
            END
        ]
    );
    assert_eq!(world.audited("id_map")?, 0);
    assert_eq!(world.audited("epoch")?, 1);
    assert_eq!(world.observation()?, observation);
    assert_eq!(world.epoch()?, epoch + 2);
    assert_same_bindings(world.ids.bindings()?, bindings);
    assert_eq!(world.ids.retired_bindings()?, tombstones);
    Ok(())
}

#[test]
fn a_missing_root_observation_returns_false_without_touching_its_live_bindings() -> TestResult {
    let world = ConfirmationWorld::new()?;
    world.bind(&path_a(), id_x())?;
    let bindings = world.ids.bindings()?;
    world.recorder.take();

    assert!(
        !world
            .ids
            .confirm_unchanged_bindings(&[binding(path_a(), id_x())])?
    );

    // The missing observation row is read inside the one transaction, and nothing else runs.
    assert_eq!(world.recorder.take(), [BEGIN, EPOCH_READ, END]);
    assert_eq!(world.ids.bindings()?, bindings);
    Ok(())
}

#[test]
fn set_mismatches_an_extra_row_and_a_matching_tombstone_fail_closed_without_changing_state()
-> TestResult {
    for mismatch in Mismatch::ALL {
        let world = ConfirmationWorld::new()?;
        let expected = world.mismatched(73, mismatch, 99)?;
        let bindings = world.ids.bindings()?;
        let tombstones = world.ids.retired_bindings()?;
        let observation = world.observation()?;
        let epoch = world.epoch()?;
        world.recorder.take();

        assert!(
            !world.ids.confirm_unchanged_bindings(&expected)?,
            "{mismatch:?}"
        );

        // Final rows alone cannot exclude a write that changed nothing; the trace shows none was attempted.
        assert_eq!(
            world.recorder.take(),
            [BEGIN, EPOCH_READ, BINDINGS_READ, END],
            "{mismatch:?}"
        );
        assert_same_bindings(world.ids.bindings()?, bindings);
        assert_eq!(world.ids.retired_bindings()?, tombstones);
        assert_eq!(world.observation()?, observation);
        assert_eq!(world.epoch()?, epoch);
    }
    Ok(())
}

#[test]
fn real_negative_and_exhausted_epochs_fail_before_every_binding_mismatch_or_matching_tombstone()
-> TestResult {
    let bad_epochs = [
        ("real", "1.5", 0),
        ("integer", "-1", -1),
        ("integer", "9223372036854775807", i64::MAX),
    ];
    for mismatch in [
        Mismatch::Swapped,
        Mismatch::Missing,
        Mismatch::Unmaterialized,
        Mismatch::Tombstone,
    ] {
        let world = ConfirmationWorld::new()?;
        let expected = world.mismatched(74, mismatch, 100)?;
        let bindings = world.ids.bindings()?;
        let tombstones = world.ids.retired_bindings()?;
        world.audit_writes()?;
        for (storage, literal, sentinel) in bad_epochs {
            world.batch(&format!(
                "UPDATE root_observation SET binding_epoch = {literal} WHERE root = 'docs'; DELETE FROM writes;"
            ))?;
            world.recorder.take();

            let failure = world
                .ids
                .confirm_unchanged_bindings(&expected)
                .expect_err("a bad binding epoch refuses the confirmation");

            assert!(
                failure
                    .to_string()
                    .contains("cannot confirm unchanged bindings")
            );
            // The epoch is refused before any binding is read, and nothing is written.
            assert_eq!(
                world.recorder.take(),
                [BEGIN, EPOCH_READ, ROLLBACK],
                "{mismatch:?} {literal}"
            );
            assert_eq!(world.number("SELECT count(*) FROM writes")?, 0);
            assert_same_bindings(world.ids.bindings()?, bindings.clone());
            assert_eq!(world.ids.retired_bindings()?, tombstones);
            assert_eq!(world.confirmation_epoch()?, (storage.to_owned(), sentinel));
        }
    }
    Ok(())
}

#[test]
fn a_post_update_confirmation_failure_leaves_file_backed_bindings_and_epoch_unchanged_after_reopen()
-> TestResult {
    let world = ConfirmationWorld::new()?;
    world.observe(24)?;
    world.bind(&path_a(), id_x())?;
    let bindings = world.ids.bindings()?;
    let epoch = world.epoch()?;
    // RAISE(FAIL) keeps the update's change until the app database rolls the transaction back.
    world.batch(
        "CREATE TRIGGER fail_epoch AFTER UPDATE OF binding_epoch ON root_observation
         BEGIN SELECT RAISE(FAIL, 'injected confirmation epoch failure after update'); END;",
    )?;
    world.recorder.take();

    let failure = world
        .ids
        .confirm_unchanged_bindings(&[binding(path_a(), id_x())])
        .expect_err("the injected failure refuses the confirmation");
    let trace = world.recorder.take();

    assert!(
        failure
            .to_string()
            .contains("injected confirmation epoch failure after update")
    );
    // The same session already sees the rolled-back state.
    assert_eq!(world.ids.bindings()?, bindings);
    assert_eq!(world.epoch()?, epoch);
    // The guarded update ran and failed inside the transaction.
    assert_eq!(
        trace,
        [
            BEGIN,
            EPOCH_READ,
            BINDINGS_READ,
            EPOCH_ADVANCE,
            "trigger fail_epoch",
            "trigger step SELECT RAISE(FAIL, 'injected confirmation epoch failure after update')",
            ROLLBACK
        ]
    );
    world.db.close()?;
    let reopened = Arc::new(DatabaseFactory::create_driver(&world.path)?);
    assert_eq!(
        SqlDelightIdMapRepository::new(Arc::clone(&reopened)).bindings()?,
        [binding(path_a(), id_x())]
    );
    assert_eq!(
        reopened.autocommit(|c| {
            c.query_row(
                "SELECT binding_epoch FROM root_observation WHERE root = 'docs'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(sql_error)
        })?,
        epoch
    );
    reopened.close()?;
    Ok(())
}

#[test]
fn the_list_metadata_type_exposes_no_secret_hash_property_a_future_leak_the_return_type_forbids()
-> TestResult {
    let db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
    let tokens = SqlDelightApiTokenRepository::new(db);
    let created = OffsetDateTime::from_unix_timestamp(1_700_000_000)?;
    tokens.insert(ApiTokenRow {
        id: "a".to_owned(),
        secret_hash: (0..32).collect(),
        agent_label: "ci-bot".to_owned(),
        issuer: "agent".to_owned(),
        external_id: "a".to_owned(),
        mode: AgentMode::ReadOnly,
        created_at: created,
        last_used_at: None,
        expires_at: None,
        revoked_at: None,
    })?;
    // The field names the exhaustive pattern below binds, in declaration order.
    const FIELDS: [&str; 9] = [
        "id",
        "agent_label",
        "issuer",
        "external_id",
        "mode",
        "created_at",
        "last_used_at",
        "expires_at",
        "revoked_at",
    ];
    assert!(
        FIELDS
            .iter()
            .all(|name| !name.contains("secret") && !name.contains("hash"))
    );
    let listed = tokens.all()?;
    assert_eq!(listed.len(), 1);
    for meta in listed {
        // The derived Debug names the same fields, so a renamed field cannot slip past the list.
        assert_eq!(debug_field_names(&format!("{meta:#?}")), FIELDS);
        // No `..`: any field added to the list type, secret-bearing or not and whatever its Debug prints, stops
        // this from compiling until it is reviewed here.
        let ApiTokenMeta {
            id,
            agent_label,
            issuer,
            external_id,
            mode,
            created_at,
            last_used_at,
            expires_at,
            revoked_at,
        } = meta;
        assert_eq!(
            (
                id.as_str(),
                agent_label.as_str(),
                issuer.as_str(),
                external_id.as_str()
            ),
            ("a", "ci-bot", "agent", "a")
        );
        assert_eq!((mode, created_at), (AgentMode::ReadOnly, created));
        assert_eq!((last_used_at, expires_at, revoked_at), (None, None, None));
    }
    Ok(())
}

#[test]
fn mint_then_authenticate_resolves_to_agent_and_stamps_last_used_to_the_clock() -> TestResult {
    let t0 = OffsetDateTime::from_unix_timestamp(1_700_000_000)?;
    let tokens = Arc::new(SqlDelightApiTokenRepository::new(Arc::new(
        DatabaseFactory::create_in_memory_driver()?,
    )));
    let clock = Arc::new(MovableClock(Mutex::new(t0)));
    let service = ApiTokenService::new(
        Arc::new(ApiTokenMinter::default()),
        Arc::new(TokenHasher),
        Arc::clone(&tokens) as Arc<dyn ApiTokenRepository>,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );

    let minted = service.mint("ci-bot", AgentMode::ReadOnly, None)?;
    // The stored hash is the production hash of the secret bytes the plaintext carries.
    let parsed = parse_token(&minted.plaintext).ok_or("the minted token does not parse")?;
    assert_eq!(parsed.id, minted.id);
    let stored = tokens
        .find_by_id(&minted.id)?
        .ok_or("the minted token was not stored")?;
    assert_eq!(stored.secret_hash, TokenHasher.hash(&parsed.secret));
    assert_eq!(stored.secret_hash, minted.secret_hash);
    let expected = ApiTokenMeta {
        id: minted.id.clone(),
        agent_label: "ci-bot".to_owned(),
        issuer: "agent".to_owned(),
        external_id: minted.id.clone(),
        mode: AgentMode::ReadOnly,
        created_at: t0,
        last_used_at: None,
        expires_at: None,
        revoked_at: None,
    };
    assert_eq!(meta_of(&stored), expected);

    *clock.0.lock().unwrap_or_else(PoisonError::into_inner) = t0 + HOUR;
    assert_eq!(
        service.authenticate(&minted.plaintext)?,
        Principal::Agent(Agent {
            token_id: minted.id.clone()
        })
    );

    // Authentication stamps only last-used, at the clock's instant.
    let stamped = ApiTokenMeta {
        last_used_at: Some(t0 + HOUR),
        ..expected
    };
    let after = tokens
        .find_by_id(&minted.id)?
        .ok_or("the token row vanished")?;
    assert_eq!(after.secret_hash, stored.secret_hash);
    assert_eq!(meta_of(&after), stamped);
    assert_eq!(service.list()?, [stamped]);
    Ok(())
}

#[test]
fn a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_corrupt_at_risk_snapshot()
-> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("plainbase.db");
    let db = Arc::new(DatabaseFactory::create_driver(&path)?);
    let topologies = Arc::new(SqlDelightRootTopologyRepository::new(Arc::clone(&db)));
    let root = root("decode-row");
    let binding = RootBinding::new("/only");
    topologies.observe_binding(&root, &binding)?;
    // A version mismatch reaches the refusal without depending on a JSON parser's malformed-input diagnostic.
    rewrite_at_risk(&db, &root, "version")?;
    let log = log_phase(&path, Level::ERROR, {
        let (topologies, root, binding) = (Arc::clone(&topologies), root.clone(), binding.clone());
        move || topologies.observe_binding(&root, &binding).map(drop)
    });
    assert_eq!(log.messages(), [expected_log("version")]);

    // The invalid-binding refusal is rendered after the commit too, so its blocked consumer leaves the lock free.
    rewrite_at_risk(&db, &root, "invalid")?;
    let log = log_phase(&path, Level::ERROR, {
        let (topologies, root, binding) = (Arc::clone(&topologies), root.clone(), binding.clone());
        move || topologies.observe_binding(&root, &binding).map(drop)
    });
    assert_eq!(log.messages(), [expected_log("invalid")]);
    db.close()?;
    Ok(())
}

#[test]
fn content_repositories_are_stable_and_usable_over_the_supplied_driver() -> TestResult {
    let dir = tempfile::tempdir()?;
    let recorder = Arc::new(Recorder::default());
    // Creating the schema opens the pool's connection and leaves it idle, so the group borrows a live one.
    let db = production_driver(recorder.opener(dir.path().join("plainbase.db")))?;
    assert_eq!(recorder.opens.load(SeqCst), 1);
    recorder.take();

    // The six repositories are plain fields, so each access returns the same instance by construction.
    let repositories = ContentRepositories::new(Arc::clone(&db));
    // Construction ran no statement on the live connection, opened none and closed none.
    assert_eq!(recorder.take(), Vec::<String>::new());
    assert_eq!(recorder.opens.load(SeqCst), 1);
    assert_eq!(recorder.closes.load(SeqCst), 0);
    assert_eq!(Arc::strong_count(&db), 7);

    let page_id = page_id("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a");
    let rooted_id = RootedPageId {
        root: RootName::PRIMARY,
        id: page_id,
    };
    let expected = DirtyPage {
        page_id,
        path: RootedPath {
            root: RootName::PRIMARY,
            path: tree_path("guides/a.md"),
        },
        expected_hash: "sha256:abc".to_owned(),
        stage: Stage::Writing,
    };
    repositories.dirty_pages.mark(
        page_id,
        &expected.path,
        &expected.expected_hash,
        expected.stage,
    )?;
    let through_group = repositories.dirty_pages.get(&rooted_id)?;
    let adapter = SqlDelightDirtyPageRepository::new(Arc::clone(&db));
    assert_eq!(adapter.get(&rooted_id)?, Some(expected.clone()));
    assert_eq!(through_group, Some(expected.clone()));
    assert_eq!(recorder.take(), [DIRTY_MARK, DIRTY_READ, DIRTY_READ]);
    assert_eq!(recorder.closes.load(SeqCst), 0);

    // Dropping the group releases only its references: the caller's live connection stays open and usable.
    drop(adapter);
    drop(repositories);
    assert_eq!(Arc::strong_count(&db), 1);
    assert_eq!(recorder.closes.load(SeqCst), 0);
    assert_eq!(
        SqlDelightDirtyPageRepository::new(Arc::clone(&db)).get(&rooted_id)?,
        Some(expected)
    );
    assert_eq!(recorder.take(), [DIRTY_READ]);
    assert_eq!(recorder.opens.load(SeqCst), 1);
    assert_eq!(recorder.closes.load(SeqCst), 0);
    // Only the owner's close closes it.
    db.close()?;
    assert_eq!(recorder.closes.load(SeqCst), 1);
    Ok(())
}

#[test]
fn write_asset_exclusive_rejects_a_scan_skipped_excluded_leaf_and_allows_a_normal_asset_unit_level()
-> TestResult {
    // A PNG header and a few body bytes; the store writes them verbatim.
    const PNG: [u8; 13] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4, 5,
    ];
    let hasher = |bytes: &[u8]| CitationFactory.content_hash(bytes);
    let created = CreateResult::Created {
        new_hash: CitationFactory.content_hash(&PNG),
    };

    let root = tempfile::tempdir()?;
    let guides = root.path().join("guides");
    fs::create_dir(&guides)?;
    let store = LocalContentStore::new(root.path().to_owned())?;
    store.scan()?;
    // A scan-skipped folder file and an ignored dotfile can never become content, so nothing is written for either.
    for leaf in ["guides/_folder.yaml", "guides/.secret.png"] {
        let outcome =
            store.write_asset_exclusive(&grant_for_tests(), &tree_path(leaf), &PNG, &hasher)?;
        assert!(
            matches!(outcome, CreateResult::Rejected { .. }),
            "{leaf}: {outcome:?}"
        );
    }
    assert_eq!(entry_names(&guides)?, Vec::<String>::new());
    assert_eq!(
        store.write_asset_exclusive(
            &grant_for_tests(),
            &tree_path("guides/ok.png"),
            &PNG,
            &hasher
        )?,
        created
    );
    assert_eq!(entry_names(&guides)?, ["ok.png"]);
    assert_eq!(fs::read(guides.join("ok.png"))?, PNG);

    // A DATA_DIR that strictly contains the content root excludes nothing inside it.
    let parent = tempfile::tempdir()?;
    let content = parent.path().join("content");
    fs::create_dir_all(content.join("guides"))?;
    let store = LocalContentStore::with_options(
        content.clone(),
        IgnoreRules::default(),
        &[parent.path().to_owned()],
        Arc::new(ContentPathPolicy::legacy()),
    )?;
    store.scan()?;
    assert_eq!(
        store.write_asset_exclusive(
            &grant_for_tests(),
            &tree_path("guides/fine.png"),
            &PNG,
            &hasher
        )?,
        created
    );
    assert_eq!(fs::read(content.join("guides/fine.png"))?, PNG);
    Ok(())
}

/// Every statement and connection close a database's traced connections report, in order.
#[derive(Default)]
struct Recorder {
    statements: Mutex<Vec<String>>,
    opens: AtomicUsize,
    closes: AtomicUsize,
}

impl Recorder {
    /// An opener for `path` whose connections report here.
    fn opener(
        self: &Arc<Self>,
        path: PathBuf,
    ) -> impl Fn() -> rusqlite::Result<Connection> + Send + Sync + 'static {
        let recorder = Arc::clone(self);
        move || {
            recorder.opens.fetch_add(1, SeqCst);
            let mut connection = Connection::open(&path)?;
            let events = Arc::clone(&recorder);
            connection.trace_v2(
                TraceEventCodes::SQLITE_TRACE_STMT | TraceEventCodes::SQLITE_TRACE_CLOSE,
                Some(move |event: TraceEvent<'_>| match event {
                    TraceEvent::Stmt(_, sql) => events.lock().push(sql.to_owned()),
                    TraceEvent::Close(_) => {
                        events.closes.fetch_add(1, SeqCst);
                    }
                    _ => {}
                }),
            )?;
            Ok(connection)
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<String>> {
        self.statements
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The statements recorded since the last call, named by the labeled queries they are.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.lock())
            .iter()
            .map(|sql| label(sql))
            .collect()
    }
}

/// Transaction control as itself, a trigger subprogram by its name and each of its steps by its text, and a labeled
/// query by its label. Any other text stays visible as unknown, so an assertion over the sequence fails on it.
fn label(sql: &str) -> String {
    if let Some(trigger) = sql.strip_prefix("-- TRIGGER ") {
        return format!("trigger {trigger}");
    }
    // SQLite traces each statement of a trigger body as a comment holding its text.
    if let Some(step) = sql.strip_prefix("-- ") {
        return format!("trigger step {step}");
    }
    if [BEGIN, END, ROLLBACK].contains(&sql) {
        return sql.to_owned();
    }
    LABELS
        .iter()
        .find(|(source, name)| query(source, name).is_ok_and(|text| text == sql))
        .map_or_else(
            || format!("unknown: {sql}"),
            |(source, name)| format!("{source}.{name}"),
        )
}

/// How an expected binding set differs from the durable one in the confirmation refusal tests.
#[derive(Clone, Copy, Debug)]
enum Mismatch {
    /// The two ids are swapped between the paths.
    Swapped,
    /// B's row is deleted.
    Missing,
    /// B's row is no longer materialized.
    Unmaterialized,
    /// A third binding exists in the root.
    Extra,
    /// A's id also has a tombstone at A's path.
    Tombstone,
}

impl Mismatch {
    const ALL: [Mismatch; 5] = [
        Mismatch::Swapped,
        Mismatch::Missing,
        Mismatch::Unmaterialized,
        Mismatch::Extra,
        Mismatch::Tombstone,
    ];
}

/// A traced, file-backed production database with the id-map repository the confirmation tests drive.
struct ConfirmationWorld {
    db: Arc<AppDb>,
    ids: SqlDelightIdMapRepository,
    recorder: Arc<Recorder>,
    path: PathBuf,
    _dir: tempfile::TempDir,
}

impl ConfirmationWorld {
    fn new() -> Result<ConfirmationWorld, BoxError> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("plainbase.db");
        let recorder = Arc::new(Recorder::default());
        let db = production_driver(recorder.opener(path.clone()))?;
        Ok(ConfirmationWorld {
            ids: SqlDelightIdMapRepository::new(Arc::clone(&db)),
            db,
            recorder,
            path,
            _dir: dir,
        })
    }

    fn batch(&self, sql: &str) -> Result<(), StoreError> {
        self.db
            .autocommit(|c| c.execute_batch(sql).map_err(sql_error))
    }

    fn number(&self, sql: &str) -> Result<i64, StoreError> {
        self.db
            .autocommit(|c| c.query_row(sql, [], |row| row.get(0)).map_err(sql_error))
    }

    fn epoch(&self) -> Result<i64, StoreError> {
        self.number("SELECT binding_epoch FROM root_observation WHERE root = 'docs'")
    }

    fn observation(&self) -> Result<i64, StoreError> {
        self.number("SELECT observation_id FROM root_observation WHERE root = 'docs'")
    }

    /// The labeled confirmation read's storage class and sentinel-coerced value.
    fn confirmation_epoch(&self) -> Result<(String, i64), StoreError> {
        self.db.autocommit(|c| {
            c.query_row(
                query("RootObservation", "selectConfirmationEpoch")?,
                named_params! { ":root": RootName::PRIMARY.value() },
                |row| Ok((row.get("binding_epoch_type")?, row.get("binding_epoch")?)),
            )
            .map_err(sql_error)
        })
    }

    fn observe(&self, observation: i64) -> Result<(), StoreError> {
        self.db.autocommit(|c| {
            c.execute(
                query("RootObservation", "upsertObservation")?,
                named_params! { ":root": RootName::PRIMARY.value(), ":observationId": observation },
            )
            .map(drop)
            .map_err(sql_error)
        })
    }

    fn bind(&self, path: &RootedPath, id: PageId) -> TestResult {
        assert_eq!(
            self.ids.bind(path, id, true, &Supersession::none())?,
            BindOutcome::Bound
        );
        Ok(())
    }

    /// A and B bound under `observation`, then changed by `mismatch`; returns the expected set the test confirms.
    fn mismatched(
        &self,
        observation: i64,
        mismatch: Mismatch,
        tombstone_stamp: i64,
    ) -> Result<Vec<IdBinding>, BoxError> {
        let complete = self.pair(observation)?;
        let b = path_b().path.value();
        match mismatch {
            Mismatch::Swapped => {
                return Ok(vec![binding(path_a(), id_y()), binding(path_b(), id_x())]);
            }
            Mismatch::Missing => {
                self.db.autocommit(|c| {
                    c.execute("DELETE FROM id_map WHERE root = 'docs' AND path = ?1", [&b])
                        .map_err(sql_error)
                })?;
            }
            Mismatch::Unmaterialized => {
                self.db.autocommit(|c| {
                    c.execute(
                        "UPDATE id_map SET materialized = 0 WHERE root = 'docs' AND path = ?1",
                        [&b],
                    )
                    .map_err(sql_error)
                })?;
            }
            Mismatch::Extra => self.bind(&path_c(), id_z())?,
            Mismatch::Tombstone => {
                self.db.autocommit(|c| {
                    c.execute(
                        "INSERT INTO retired_binding(id, root, path, materialized, retired_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                        (
                            PageIdColumnAdapter::encode(id_x()),
                            RootName::PRIMARY.value(),
                            path_a().path.value(),
                            1,
                            tombstone_stamp,
                        ),
                    )
                    .map_err(sql_error)
                })?;
            }
        }
        Ok(complete)
    }

    /// Row-change triggers that count real writes below the adapter, beside the statement trace.
    fn audit_writes(&self) -> Result<(), StoreError> {
        self.batch(
            "CREATE TABLE writes(name TEXT);
             CREATE TRIGGER binding_insert AFTER INSERT ON id_map BEGIN INSERT INTO writes VALUES('id_map'); END;
             CREATE TRIGGER binding_update AFTER UPDATE ON id_map BEGIN INSERT INTO writes VALUES('id_map'); END;
             CREATE TRIGGER binding_delete AFTER DELETE ON id_map BEGIN INSERT INTO writes VALUES('id_map'); END;
             CREATE TRIGGER epoch_update AFTER UPDATE ON root_observation BEGIN INSERT INTO writes VALUES('epoch'); END;",
        )
    }

    fn audited(&self, name: &str) -> Result<i64, StoreError> {
        self.db.autocommit(|c| {
            c.query_row(
                "SELECT count(*) FROM writes WHERE name = ?1",
                [name],
                |row| row.get(0),
            )
            .map_err(sql_error)
        })
    }

    /// A and B bound under `observation`; returns the complete set.
    fn pair(&self, observation: i64) -> Result<Vec<IdBinding>, BoxError> {
        self.observe(observation)?;
        self.bind(&path_a(), id_x())?;
        self.bind(&path_b(), id_y())?;
        Ok(vec![binding(path_a(), id_x()), binding(path_b(), id_y())])
    }
}

/// The bindings as a set: `bindings` has no ORDER BY.
fn assert_same_bindings(actual: Vec<IdBinding>, expected: Vec<IdBinding>) {
    assert_eq!(actual.len(), expected.len());
    assert_eq!(
        actual.into_iter().collect::<HashSet<_>>(),
        expected.into_iter().collect::<HashSet<_>>()
    );
}

fn binding(path: RootedPath, id: PageId) -> IdBinding {
    IdBinding {
        path,
        id,
        materialized: true,
    }
}

fn path_a() -> RootedPath {
    RootedPath {
        root: RootName::PRIMARY,
        path: tree_path("guides/a.md"),
    }
}

fn path_b() -> RootedPath {
    RootedPath {
        root: RootName::PRIMARY,
        path: tree_path("notes/réunion.md"),
    }
}

fn path_c() -> RootedPath {
    RootedPath {
        root: RootName::PRIMARY,
        path: tree_path("archive/c.md"),
    }
}

fn id_x() -> PageId {
    page_id("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")
}

fn id_y() -> PageId {
    page_id("f47ac10b-58cc-4372-a567-0e02b2c3d479")
}

fn id_z() -> PageId {
    page_id("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5c")
}

/// The top-level field names of a pretty-printed derived Debug, which indents each field by four spaces.
fn debug_field_names(pretty: &str) -> Vec<&str> {
    pretty
        .lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter(|field| !field.starts_with(' '))
        .filter_map(|field| field.split_once(':').map(|(name, _)| name))
        .collect()
}

/// A token row's metadata, which is every column but the secret hash.
fn meta_of(row: &ApiTokenRow) -> ApiTokenMeta {
    ApiTokenMeta {
        id: row.id.clone(),
        agent_label: row.agent_label.clone(),
        issuer: row.issuer.clone(),
        external_id: row.external_id.clone(),
        mode: row.mode,
        created_at: row.created_at,
        last_used_at: row.last_used_at,
        expires_at: row.expires_at,
        revoked_at: row.revoked_at,
    }
}

/// A clock the test moves forward, so expiry and last-used are deterministic.
struct MovableClock(Mutex<OffsetDateTime>);

impl Clock for MovableClock {
    fn now(&self) -> OffsetDateTime {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn entry_names(dir: &Path) -> Result<Vec<String>, BoxError> {
    let mut names = fs::read_dir(dir)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect::<Result<Vec<_>, std::io::Error>>()?;
    names.sort();
    Ok(names)
}

fn fixture_value(corpus: &'static str, key: &str, count: usize) -> &'static str {
    assert_eq!(corpus.lines().count(), count);
    corpus
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find(|(name, _)| *name == key)
        .map(|(_, value)| value)
        .expect("fixture key present")
}

fn expected_log(key: &str) -> &'static str {
    fixture_value(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/index_write_db/logs.tsv"
        )),
        key,
        2,
    )
}

fn rewrite_at_risk(db: &AppDb, root: &RootName, key: &str) -> TestResult {
    let snapshot = fixture_value(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/index_write_db/snapshots.tsv"
        )),
        key,
        2,
    );
    let rows = db.autocommit(|c| {
        c.execute(
            "UPDATE root_topology SET at_risk = ?1 WHERE root = ?2",
            (snapshot, root.value()),
        )
        .map_err(sql_error)
    })?;
    assert_eq!(rows, 1, "the at-risk rewrite matched no row");
    Ok(())
}

/// Records every event's message and blocks on the first one only: a one-shot block, so the emission that follows
/// the commit cannot wedge the test a second time.
struct BlockingLog {
    level: Level,
    messages: Mutex<Vec<String>>,
    blocked: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
    taken: AtomicBool,
    // The wait stays bounded so a red cannot hang the run, but a timeout also unblocks the consumer without a
    // release; the phase fails on it rather than letting a worker that finished on its own pass.
    timed_out: AtomicBool,
}

impl BlockingLog {
    fn capture<T>(self: &Arc<Self>, body: impl FnOnce() -> T) -> T {
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let _interest_guard = tracing::Dispatch::new(Arc::clone(self));
        tracing::subscriber::with_default(Arc::clone(self), body)
    }

    fn messages(&self) -> Vec<String> {
        self.messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[derive(Default)]
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for BlockingLog {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= self.level
    }

    // Other tests reach the same callsites without this subscriber; never cache their disabled interest.
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut message = Message::default();
        event.record(&mut message);
        self.messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(message.0);
        if !self.taken.swap(true, SeqCst) {
            let _ = self.blocked.send(());
            let released = self
                .release
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .recv_timeout(LOG_TIMEOUT);
            if released.is_err() {
                self.timed_out.store(true, SeqCst);
            }
        }
    }
}

/// Releases a blocked consumer even when a contender assertion unwinds.
struct Release(mpsc::Sender<()>);

impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

/// Runs `trigger` on a worker under a consumer that blocks on its first event at `level`, and proves a second
/// connection can take the write lock while that consumer is blocked.
fn log_phase(
    path: &Path,
    level: Level,
    trigger: impl FnOnce() -> Result<(), StoreError> + Send + 'static,
) -> Arc<BlockingLog> {
    let (blocked, entered) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let release = Release(release);
    let log = Arc::new(BlockingLog {
        level,
        messages: Mutex::default(),
        blocked,
        release: Mutex::new(released),
        taken: AtomicBool::new(false),
        timed_out: AtomicBool::new(false),
    });
    let worker_log = Arc::clone(&log);
    let (done, finished) = mpsc::channel();
    let worker = thread::spawn(move || {
        let _ = done.send(worker_log.capture(trigger));
    });
    let seeded = entered.recv_timeout(LOG_TIMEOUT);
    // A file-backed second connection with no busy budget, so a held lock fails at once instead of after a wait.
    // The insert is rolled back, so the table choice cannot perturb the row's own state.
    let contender = seeded.is_ok().then(|| {
        let c = Connection::open(path)?;
        c.busy_timeout(Duration::ZERO)?;
        assert_eq!(
            c.query_row("PRAGMA busy_timeout", [], |row| row.get::<_, i64>(0))?,
            0
        );
        c.execute_batch(
            "BEGIN IMMEDIATE; INSERT INTO root_topology(root, binding, status, at_risk) VALUES ('__contender__', 'x', 'UNRESOLVED', '{\"version\":1,\"bindings\":[]}'); ROLLBACK",
        )
    });
    // Always release before asserting: a failure must not strand the worker in its consumer.
    drop(release);
    let outcome = finished.recv_timeout(LOG_TIMEOUT);
    let joined = worker.join();
    assert!(seeded.is_ok(), "the expected event never fired");
    assert!(
        !log.timed_out.load(SeqCst),
        "the consumer timed out instead of being released"
    );
    assert!(
        matches!(outcome, Ok(Ok(()))) && joined.is_ok(),
        "the worker did not finish cleanly after release: {outcome:?}"
    );
    assert!(
        matches!(contender, Some(Ok(()))),
        "a second connection could not take the write lock: {contender:?}"
    );
    log
}
