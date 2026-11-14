//! Cross-adapter tests over the public app-database and repository APIs.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, ThreadId};
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{
    BindOutcome, DirtyPageRepository, IdBinding, IdMapRepository, PageCheckpointRepository,
    RetirementRepository, RootTopologyRepository, Stage, StoreError, Supersession,
};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingRef, ObservationEpoch, RootBinding, RootConvergence,
    RootName, RootedPageId, RootedPath,
};
use plainbase_domain::service::PassStamps;
use plainbase_store::sqldelight::{
    AppDb, PageIdColumnAdapter, SQL_SOURCES, SqlDelightDirtyPageRepository,
    SqlDelightIdMapRepository, SqlDelightPageCheckpointRepository, SqlDelightRetirementRepository,
    SqlDelightRootTopologyRepository, query,
};
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use rusqlite::{Connection, ErrorCode, named_params};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};

const TIMEOUT: Duration = Duration::from_secs(10);
static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
type Statements = Arc<Mutex<Vec<(ThreadId, String)>>>;

#[derive(Debug)]
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct Fixture {
    db: Arc<AppDb>,
    statements: Statements,
    path: PathBuf,
    // Pooled connections close before their directory is removed.
    _dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir(std::env::temp_dir().join(format!(
            "plainbase-cross-adapter-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir(&dir.0).unwrap();
        let path = dir.0.join("plainbase.db");
        let statements: Statements = Arc::default();
        let trace = Arc::clone(&statements);
        let open_path = path.clone();
        let db = Arc::new(AppDb::new(
            move || {
                let mut c = Connection::open(&open_path)?;
                c.pragma_update(None, "foreign_keys", false)?;
                let trace = Arc::clone(&trace);
                c.trace_v2(
                    TraceEventCodes::SQLITE_TRACE_STMT,
                    Some(move |event: TraceEvent<'_>| {
                        if let TraceEvent::Stmt(_, sql) = event {
                            trace
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .push((thread::current().id(), sql.to_owned()));
                        }
                    }),
                )?;
                Ok(c)
            },
            Duration::from_millis(3000),
        ));
        // The opener runs for each pooled connection; CREATE TABLE must run only once on the shared file.
        db.autocommit::<_, StoreError>(|c| {
            for (name, first_label) in [
                ("IdMap", "selectBinding"),
                ("DirtyPage", "upsert"),
                ("PageCheckpoint", "selectAll"),
                ("RootObservation", "selectObservation"),
                ("RootTopology", "selectTopology"),
                ("GitCheckpoint", "selectHead"),
            ] {
                let source = SQL_SOURCES.iter().find(|(n, _)| *n == name).unwrap().1;
                let ddl = source.split_once(&format!("\n{first_label}:")).unwrap().0;
                // SQLDelight's import and column adapter annotations are not SQLite syntax.
                let ddl = ddl
                    .split_inclusive('\n')
                    .filter(|line| !line.starts_with("import "))
                    .collect::<String>()
                    .replace(" AS RootName", "")
                    .replace(" AS TreePath", "")
                    .replace(" AS PageId", "")
                    .replace(" AS Boolean", "");
                c.execute_batch(&ddl).map_err(sql_error)?;
            }
            Ok(())
        })
        .unwrap();
        Self {
            db,
            statements,
            path,
            _dir: dir,
        }
    }

    fn ids(&self) -> SqlDelightIdMapRepository {
        SqlDelightIdMapRepository::new(Arc::clone(&self.db))
    }
    fn retirements(&self) -> SqlDelightRetirementRepository {
        SqlDelightRetirementRepository::new(Arc::clone(&self.db))
    }
    fn dirty(&self) -> SqlDelightDirtyPageRepository {
        SqlDelightDirtyPageRepository::new(Arc::clone(&self.db))
    }
    fn checkpoints(&self) -> SqlDelightPageCheckpointRepository {
        SqlDelightPageCheckpointRepository::new(Arc::clone(&self.db))
    }
    fn topologies(&self) -> SqlDelightRootTopologyRepository {
        SqlDelightRootTopologyRepository::new(Arc::clone(&self.db))
    }
    fn statements_on(&self, worker: ThreadId) -> Vec<String> {
        self.statements
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|(id, _)| *id == worker)
            .map(|(_, sql)| sql.clone())
            .collect()
    }
    fn clear_trace(&self) {
        self.statements
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
}

fn sql_error(error: rusqlite::Error) -> StoreError {
    StoreError::caused_by(error.to_string(), error)
}
fn path(root: &RootName, path: &str) -> RootedPath {
    RootedPath {
        root: root.clone(),
        path: TreePath::require(path).unwrap(),
    }
}
fn rooted(root: &RootName, id: PageId) -> RootedPageId {
    RootedPageId {
        root: root.clone(),
        id,
    }
}
fn page(text: &str) -> PageId {
    PageId::require(text).unwrap()
}
fn bind(f: &Fixture, path: &RootedPath, id: PageId, materialized: bool) {
    assert_eq!(
        f.ids()
            .bind(path, id, materialized, &Supersession::none())
            .unwrap(),
        BindOutcome::Bound
    );
}
fn apply(f: &Fixture, proof: AbsenceProof) -> IndexSet<RootedPageId> {
    // An empty witness set cannot refute the proof, and no checkpoint advance rides along.
    f.retirements()
        .apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])
        .unwrap()
}
fn accepted(f: &Fixture, path: &RootedPath, id: PageId) -> AbsenceProof {
    let r = f.retirements();
    AbsenceProof::accepted(
        path.root.clone(),
        AcceptedSource::Operator,
        r.observation(&path.root).unwrap(),
        r.binding_epoch(&path.root).unwrap(),
        IndexSet::from([BindingRef {
            path: path.path.clone(),
            id,
        }]),
    )
    .unwrap()
}
fn retire(f: &Fixture, path: &RootedPath, id: PageId) {
    f.retirements().observation(&path.root).unwrap();
    bind(f, path, id, true);
    assert_eq!(
        apply(f, accepted(f, path, id)),
        IndexSet::from([rooted(&path.root, id)])
    );
}

fn epoch_proof(f: &Fixture, path: &RootedPath, id: PageId) -> AbsenceProof {
    let r = f.retirements();
    let observation = r.observation(&path.root).unwrap();
    let epoch = r.binding_epoch(&path.root).unwrap();
    // Earn the confirmation on an independent token store so minting does not revoke the tested database's view.
    let tokens = Fixture::new();
    tokens
        .db
        .autocommit::<_, StoreError>(|c| {
            // Observing and establishing each revoke once; recover the observation before both revocations.
            c.execute(query("RootObservation", "upsertObservation")?, named_params! {
            ":root": path.root.value(), ":observationId": observation.value().wrapping_sub(2)
        }).map_err(sql_error)?;
            Ok(())
        })
        .unwrap();
    let epochs = ObservationEpoch::new(
        Arc::new(tokens.retirements()),
        Arc::new(RootConvergence::new()),
    );
    epochs.observing(&path.root).unwrap();
    assert_eq!(epochs.establish(&path.root).unwrap(), Some(observation));
    let stamps = PassStamps::for_tests(HashMap::new(), HashMap::from([(path.root.clone(), epoch)]));
    let covers = IndexSet::from([BindingRef {
        path: path.path.clone(),
        id,
    }]);
    assert!(
        epochs
            .scanned(
                &stamps,
                &path.root,
                &HashSet::from([path.path.clone()]),
                &HashSet::new(),
                &covers
            )
            .unwrap()
            .is_none()
    );
    let confirmation = epochs
        .scanned(
            &stamps,
            &path.root,
            &HashSet::new(),
            &HashSet::new(),
            &covers,
        )
        .unwrap()
        .unwrap();
    AbsenceProof::epoch(&stamps, path.root.clone(), confirmation)
}

// Two rows that share an id under different roots must not die together: the proof-apply deletes are scoped by
// (root, id), not by id alone, so retiring main's binding leaves extra's same-id recovery rows in place.
#[test]
fn retiring_main_x_reaps_only_mains_dirty_page_page_checkpoint_rows_extras_same_id_rows_survive() {
    let f = Fixture::new();
    let main = RootName::PRIMARY;
    let extra = RootName::require("extra").unwrap();
    let x = page("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a");
    let main_path = path(&main, "notes/x.md");
    let extra_path = path(&extra, "archive/x.md");
    bind(&f, &main_path, x, false);
    f.dirty()
        .mark(x, &main_path, "sha256:main", Stage::Writing)
        .unwrap();
    f.dirty()
        .mark(x, &extra_path, "sha256:extra", Stage::Writing)
        .unwrap();
    // replace truncates the entire table, so both roots must be seeded in one call.
    f.checkpoints()
        .replace(&IndexMap::from([
            (
                rooted(&main, x),
                Some(TreePath::require("notes/x").unwrap()),
            ),
            (
                rooted(&extra, x),
                Some(TreePath::require("archive/x").unwrap()),
            ),
        ]))
        .unwrap();
    assert_eq!(
        apply(&f, epoch_proof(&f, &main_path, x)),
        IndexSet::from([rooted(&main, x)])
    );
    assert!(f.dirty().get(&rooted(&main, x)).unwrap().is_none());
    assert!(f.dirty().get(&rooted(&extra, x)).unwrap().is_some());
    assert!(!f.checkpoints().load().contains_key(&rooted(&main, x)));
    assert!(f.checkpoints().load().contains_key(&rooted(&extra, x)));
}

#[test]
fn unchanged_confirmation_revokes_an_epoch_proof_without_changing_observation_or_recovery_state() {
    let f = Fixture::new();
    let root = RootName::PRIMARY;
    let path = path(&root, "guides/unchanged.md");
    let id = page("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5d");
    bind(&f, &path, id, true);
    f.dirty()
        .mark(id, &path, "sha256:recovery", Stage::Writing)
        .unwrap();
    let proof = epoch_proof(&f, &path, id);
    let observation = proof.observation_id();
    assert!(
        f.ids()
            .confirm_unchanged_bindings(&[IdBinding {
                path: path.clone(),
                id,
                materialized: true
            }])
            .unwrap()
    );
    // A confirmation revokes dated absence without destroying the interrupted save's only recovery record.
    assert!(apply(&f, proof).is_empty());
    assert_eq!(f.retirements().observation(&root).unwrap(), observation);
    assert_eq!(f.retirements().binding_epoch(&root).unwrap().value(), 1);
    assert!(f.ids().binding_in_root(&root, id).unwrap().is_some());
    assert!(f.dirty().get(&rooted(&root, id)).unwrap().is_some());
}

#[test]
fn a_re_bind_revokes_a_proof_minted_before_it_the_re_created_binding_and_its_dirty_page_recovery_row_survive()
 {
    let f = Fixture::new();
    let root = RootName::PRIMARY;
    let path = path(&root, "guides/deploy.md");
    let id = page("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a");
    bind(&f, &path, id, true);
    f.dirty()
        .mark(id, &path, "sha256:recovery", Stage::Writing)
        .unwrap();
    let proof = epoch_proof(&f, &path, id);
    let observation = proof.observation_id();
    // The restore re-binds the same page at the same (root, path, id): an idempotent re-create that advances the
    // binding epoch, which is the revocation the stale proof must lose to.
    bind(&f, &path, id, true);
    // The observation did not break: only the binding epoch can protect the freshly restored recovery row.
    assert_eq!(f.retirements().observation(&root).unwrap(), observation);
    assert!(apply(&f, proof).is_empty());
    assert!(f.ids().binding_in_root(&root, id).unwrap().is_some());
    assert!(f.dirty().get(&rooted(&root, id)).unwrap().is_some());
}

fn authority_metadata(
    f: &Fixture,
    main: &RootName,
    extra: &RootName,
) -> impl PartialEq + std::fmt::Debug {
    (
        f.ids().bindings().unwrap(),
        f.ids().retired_bindings().unwrap(),
        f.checkpoints().load(),
        f.dirty().all().unwrap(),
        f.retirements().observations().unwrap(),
        f.retirements().binding_epoch(main).unwrap(),
        f.retirements().binding_epoch(extra).unwrap(),
    )
}

// Pin the actual repository statement count, not a separate query that could conceal extra reads or a transaction.
fn assert_read(f: &Fixture, label: &str, body: impl FnOnce()) -> String {
    f.clear_trace();
    body();
    let statements = f.statements_on(thread::current().id());
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert_eq!(statements[0].trim(), query("IdMap", label).unwrap().trim());
    statements.into_iter().next().unwrap()
}
fn assert_whole(f: &Fixture, expected: IndexSet<RootedPageId>) -> String {
    assert_read(f, "selectRetiredUnboundIds", || {
        assert_eq!(f.ids().retired_unbound_ids().unwrap(), expected)
    })
}
fn assert_point(f: &Fixture, rooted: &RootedPageId, expected: bool) -> String {
    assert_read(f, "selectRetiredUnboundByRootId", || {
        assert_eq!(f.ids().is_retired_unbound(rooted).unwrap(), expected)
    })
}

#[test]
fn a_real_accepted_proof_retires_the_rooted_binding_deletes_recovery_state_and_leaves_authority_reads_read_only()
 {
    let f = Fixture::new();
    let main = RootName::PRIMARY;
    let extra = RootName::require("extra").unwrap();
    let x = page("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a");
    let y = page("f47ac10b-58cc-4372-a567-0e02b2c3d479");
    let path_a = path(&main, "guides/a.md");
    let survivor_path = path(&extra, "survivor.md");
    f.retirements().observation(&main).unwrap();
    f.retirements().observation(&extra).unwrap();
    bind(&f, &path_a, x, true);
    bind(&f, &survivor_path, y, true);
    f.checkpoints()
        .replace(&IndexMap::from([
            (rooted(&main, x), Some(TreePath::require("guide").unwrap())),
            (rooted(&extra, y), Some(survivor_path.path.clone())),
        ]))
        .unwrap();
    f.dirty()
        .mark(
            x,
            &path_a,
            &format!("sha256:{}", "a".repeat(64)),
            Stage::Writing,
        )
        .unwrap();
    f.dirty()
        .mark(
            y,
            &survivor_path,
            &format!("sha256:{}", "b".repeat(64)),
            Stage::Writing,
        )
        .unwrap();
    assert_eq!(
        apply(&f, accepted(&f, &path_a, x)),
        IndexSet::from([rooted(&main, x)])
    );
    assert!(f.ids().binding_in_root(&main, x).unwrap().is_none());
    assert!(f.ids().retired_at(&main, x).unwrap().is_some());
    assert_eq!(
        f.checkpoints().load(),
        IndexMap::from([(rooted(&extra, y), Some(survivor_path.path))])
    );
    assert_eq!(
        f.dirty()
            .all()
            .unwrap()
            .iter()
            .map(|row| row.page_id)
            .collect::<Vec<_>>(),
        vec![y]
    );
    let before = authority_metadata(&f, &main, &extra);
    assert_whole(&f, IndexSet::from([rooted(&main, x)]));
    assert_point(&f, &rooted(&main, x), true);
    assert_point(&f, &rooted(&extra, y), false);
    assert_point(&f, &rooted(&main, y), false);
    assert_eq!(authority_metadata(&f, &main, &extra), before);
}

#[test]
fn whole_and_point_reads_agree_across_roots_reclaim_and_tombstone_cardinality_in_image() {
    let f = Fixture::new();
    let main = RootName::PRIMARY;
    let extra = RootName::require("extra").unwrap();
    let x = page("01010101-0101-0101-0101-010101010101");
    let y = page("02020202-0202-0202-0202-020202020202");
    let z = page("03030303-0303-0303-0303-030303030303");
    let path_x = path(&main, "x.md");
    assert_whole(&f, IndexSet::new());
    assert_point(&f, &rooted(&main, x), false);
    bind(&f, &path(&extra, "x.md"), x, true);
    retire(&f, &path_x, x);
    retire(&f, &path(&main, "y.md"), y);
    retire(&f, &path(&main, "z.md"), z);
    f.retirements().observation(&extra).unwrap();
    let survivor = page("05050505-0505-0505-0505-050505050505");
    let survivor_path = path(&extra, "survivor.md");
    bind(&f, &survivor_path, survivor, true);
    f.checkpoints()
        .replace(&IndexMap::from([(
            rooted(&extra, survivor),
            Some(survivor_path.path.clone()),
        )]))
        .unwrap();
    f.dirty()
        .mark(
            survivor,
            &survivor_path,
            &format!("sha256:{}", "s".repeat(64)),
            Stage::Writing,
        )
        .unwrap();
    let before = authority_metadata(&f, &main, &extra);
    let whole = assert_whole(
        &f,
        IndexSet::from([rooted(&main, x), rooted(&main, y), rooted(&main, z)]),
    );
    let point = assert_point(&f, &rooted(&main, x), true);
    assert_point(&f, &rooted(&extra, x), false);
    assert_eq!(authority_metadata(&f, &main, &extra), before);
    f.db.autocommit::<_, StoreError>(|c| {
        assert_eq!(c.prepare_cached(&whole).unwrap().parameter_count(), 0);
        let point_statement = c.prepare_cached(&point).unwrap();
        assert_eq!(point_statement.parameter_count(), 2);
        assert!(point_statement.parameter_index(":root").unwrap().is_some());
        assert!(point_statement.parameter_index(":id").unwrap().is_some());
        let explain = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
            c.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(params, |r| {
                    Ok((r.get::<_, i64>(1)?, r.get::<_, String>(3)?))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap()
        };
        let whole_plan = explain(&whole, &[]);
        assert!(
            whole_plan
                .iter()
                .any(|(parent, detail)| *parent != 0 && detail.starts_with("SEARCH")),
            "{whole_plan:?}"
        );
        assert!(
            !whole_plan
                .iter()
                .any(|(parent, detail)| *parent != 0 && detail.starts_with("SCAN")),
            "{whole_plan:?}"
        );
        let bytes = PageIdColumnAdapter::encode(x);
        let point_plan = explain(&point, &[&main.value(), &bytes]);
        assert!(
            point_plan
                .iter()
                .any(|(_, detail)| detail.starts_with("SEARCH")),
            "{point_plan:?}"
        );
        assert!(
            !point_plan
                .iter()
                .any(|(_, detail)| detail.starts_with("SCAN")),
            "{point_plan:?}"
        );
        Ok(())
    })
    .unwrap();
    assert_eq!(tombstone_count(&f, &main, x), 1);
    bind(&f, &path_x, x, true);
    assert!(f.ids().retired_at(&main, x).unwrap().is_none());
    assert_eq!(tombstone_count(&f, &main, x), 0);
    assert_whole(&f, IndexSet::from([rooted(&main, y), rooted(&main, z)]));
    assert_point(&f, &rooted(&main, x), false);
    assert_point(&f, &rooted(&extra, x), false);
}

fn tombstone_count(f: &Fixture, root: &RootName, id: PageId) -> i64 {
    f.db.autocommit::<_, StoreError>(|c| {
        c.query_row(
            "SELECT count(*) FROM retired_binding WHERE root = ?1 AND id = ?2",
            (root.value(), PageIdColumnAdapter::encode(id)),
            |r| r.get(0),
        )
        .map_err(sql_error)
    })
    .unwrap()
}

#[test]
fn same_root_live_and_retired_imported_state_fails_closed_for_whole_and_point_reads() {
    let f = Fixture::new();
    let main = RootName::PRIMARY;
    let x = page("04040404-0404-0404-0404-040404040404");
    let original = path(&main, "original.md");
    let imported = path(&main, "imported.md");
    retire(&f, &original, x);
    // Imports can contain inconsistent live and retired claims; authority reads must fail closed without repairing them.
    f.db.autocommit::<_, StoreError>(|c| {
        c.execute(
            query("IdMap", "upsertBinding")?,
            named_params! {
                ":root": main.value(), ":path": imported.path.value(),
                ":id": PageIdColumnAdapter::encode(x), ":materialized": true
            },
        )
        .map_err(sql_error)?;
        Ok(())
    })
    .unwrap();
    let before = (
        f.ids().bindings().unwrap(),
        f.ids().retired_bindings().unwrap(),
    );
    assert_eq!(f.ids().binding_in_root(&main, x).unwrap().unwrap().id, x);
    assert_whole(&f, IndexSet::new());
    assert_point(&f, &rooted(&main, x), false);
    assert_eq!(
        (
            f.ids().bindings().unwrap(),
            f.ids().retired_bindings().unwrap()
        ),
        before
    );
    assert_eq!(
        f.ids().binding_in_root(&main, x).unwrap().unwrap().path,
        imported
    );
    assert_eq!(
        f.ids().retired_at(&main, x).unwrap().unwrap().path,
        original
    );
}

// Records every event's message and blocks on the first one only: a one-shot block, so the emission that follows
// the commit cannot wedge the test a second time.
#[derive(Debug)]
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
    fn capture(self: &Arc<Self>, body: impl FnOnce()) {
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let _interest_guard = tracing::Dispatch::new(Arc::clone(self));
        tracing::subscriber::with_default(Arc::clone(self), body);
    }
}

#[derive(Debug, Default)]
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
    // Other tests use the same callsites without this subscriber; never cache their disabled interest.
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
            .unwrap_or_else(|p| p.into_inner())
            .push(message.0);
        if !self.taken.swap(true, Ordering::SeqCst) {
            let _ = self.blocked.send(());
            if self
                .release
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .recv_timeout(TIMEOUT)
                .is_err()
            {
                self.timed_out.store(true, Ordering::SeqCst);
            }
        }
    }
}

fn fixture_value(corpus: &'static str, key: &str, count: usize) -> &'static str {
    assert_eq!(corpus.split_terminator('\n').count(), count);
    corpus
        .split_terminator('\n')
        .map(|line| line.split_once('\t').unwrap())
        .find(|(name, _)| *name == key)
        .unwrap()
        .1
}
fn expected_log(key: &str) -> &'static str {
    fixture_value(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/cross_adapter/logs.tsv"
        )),
        key,
        5,
    )
}
fn rewrite_snapshot(f: &Fixture, root: &RootName, key: &str) {
    let snapshot = fixture_value(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/cross_adapter/snapshots.tsv"
        )),
        key,
        2,
    );
    f.db.autocommit::<_, StoreError>(|c| {
        assert_eq!(
            c.execute(
                "UPDATE root_topology SET at_risk = ?1 WHERE root = ?2",
                (snapshot, root.value())
            )
            .map_err(sql_error)?,
            1
        );
        Ok(())
    })
    .unwrap();
}

// Release a blocked consumer even when setup or a contender assertion unwinds.
struct Release(mpsc::Sender<()>);
impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

#[test]
fn a_release_guard_sends_on_setup_unwind() {
    let (release, released) = mpsc::channel();
    let panic = std::panic::catch_unwind(|| {
        let _release = Release(release);
        panic!("setup failed");
    });
    assert!(panic.is_err());
    assert_eq!(released.recv_timeout(TIMEOUT), Ok(()));
}

fn log_phase(
    f: &Fixture,
    level: Level,
    trigger: impl FnOnce() + Send + 'static,
) -> Arc<BlockingLog> {
    let (blocked, entered) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let release = Release(release);
    let subscriber = Arc::new(BlockingLog {
        level,
        messages: Mutex::default(),
        blocked,
        release: Mutex::new(released),
        taken: AtomicBool::new(false),
        timed_out: AtomicBool::new(false),
    });
    let log = Arc::clone(&subscriber);
    let (done, finished) = mpsc::channel();
    let worker = thread::spawn(move || {
        log.capture(trigger);
        let _ = done.send(());
    });
    let seeded = entered.recv_timeout(TIMEOUT);
    // A blocked consumer must not keep the write lock. Memory databases share a connection and cannot prove this.
    let contender = if seeded.is_ok() {
        // No busy budget, so a held lock fails at once instead of after a wait. The insert is rolled back, so the
        // table choice cannot perturb the row's own state.
        let c = Connection::open(&f.path).unwrap();
        c.busy_timeout(Duration::ZERO).unwrap();
        assert_eq!(
            c.query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        c.execute_batch("BEGIN IMMEDIATE; INSERT INTO root_topology(root, binding, status, at_risk) VALUES ('__contender__', 'x', 'UNRESOLVED', '{\"version\":1,\"bindings\":[]}'); ROLLBACK")
    } else {
        Ok(())
    };
    // Always release before asserting: a failure must not strand the worker in its consumer.
    drop(release);
    assert!(
        finished.recv_timeout(TIMEOUT).is_ok(),
        "worker did not finish after release"
    );
    worker.join().unwrap();
    assert!(seeded.is_ok(), "the expected event never fired");
    assert!(
        !subscriber.timed_out.load(Ordering::SeqCst),
        "consumer timed out instead of being released"
    );
    assert!(
        contender.is_ok(),
        "second connection could not take the write lock: {contender:?}"
    );
    subscriber
}
fn assert_messages(log: &BlockingLog, expected: &[&str]) {
    assert_eq!(
        *log.messages.lock().unwrap_or_else(|p| p.into_inner()),
        expected
    );
}

#[test]
fn a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_stale_proof() {
    let f = Fixture::new();
    let root = RootName::require("stale-row").unwrap();
    // The observation row must exist with mismatched tokens: a root with no row renders null tokens, which are
    // dropped when the note accumulates, so that seed would look broken against a correct implementation.
    let proof = epoch_proof(
        &f,
        &path(&root, "a.md"),
        page("01900000-0000-7000-8000-0000000000a1"),
    );
    f.retirements().revoke(&root).unwrap();
    let repo = f.retirements();
    let log = log_phase(&f, Level::WARN, move || {
        assert!(
            repo.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])
                .unwrap()
                .is_empty()
        );
    });
    assert_messages(&log, &[expected_log("stale")]);
}

#[test]
fn a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_revoke() {
    let f = Fixture::new();
    let root = RootName::require("revoke-row").unwrap();
    let repo = f.retirements();
    let log = log_phase(&f, Level::INFO, move || {
        repo.revoke(&root).unwrap();
    });
    assert_messages(&log, &[expected_log("revoke")]);
}

#[test]
fn a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_binding_change() {
    let f = Fixture::new();
    let root = RootName::require("change-row").unwrap();
    let repo = f.topologies();
    repo.observe_binding(&root, &RootBinding::new("/a"))
        .unwrap();
    // Two durable bindings make the at-risk snapshot non-empty, so the expected line carries a varying count rather
    // than a constant.
    bind(
        &f,
        &path(&root, "one.md"),
        page("01900000-0000-7000-8000-0000000000b1"),
        true,
    );
    bind(
        &f,
        &path(&root, "two.md"),
        page("01900000-0000-7000-8000-0000000000b2"),
        true,
    );
    let log = log_phase(&f, Level::WARN, move || {
        repo.observe_binding(&root, &RootBinding::new("/b"))
            .unwrap();
    });
    assert_messages(&log, &[expected_log("change")]);
}

#[test]
fn a_blocked_log_consumer_does_not_hold_the_write_lock_through_a_corrupt_at_risk_snapshot() {
    let f = Fixture::new();
    let root = RootName::require("decode-row").unwrap();
    let binding = RootBinding::new("/only");
    f.topologies().observe_binding(&root, &binding).unwrap();
    // A version mismatch reaches the refusal without depending on a JSON parser's malformed-input diagnostic.
    rewrite_snapshot(&f, &root, "version");
    let repo = f.topologies();
    let worker_root = root.clone();
    let worker_binding = binding.clone();
    let log = log_phase(&f, Level::ERROR, move || {
        repo.observe_binding(&worker_root, &worker_binding).unwrap();
    });
    assert_messages(&log, &[expected_log("version")]);
    // This second emission pins text only; it makes no additional lock claim.
    rewrite_snapshot(&f, &root, "invalid");
    log.capture(|| {
        f.topologies().observe_binding(&root, &binding).unwrap();
    });
    assert_messages(&log, &[expected_log("version"), expected_log("invalid")]);
}

#[test]
fn a_file_backed_bind_waits_for_a_real_writer_in_the_native_image() {
    let f = Fixture::new();
    let root = RootName::PRIMARY;
    let holder_path = path(&root, "holder.md");
    let contender_path = path(&root, "contender.md");
    let holder_id = page("01900000-0000-7000-8000-0000000000f1");
    let contender_id = page("01900000-0000-7000-8000-0000000000f2");
    let holder = Connection::open(&f.path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    assert!(
        holder
            .prepare_cached(query("IdMap", "selectAllBindings").unwrap())
            .unwrap()
            .query([])
            .unwrap()
            .next()
            .unwrap()
            .is_none()
    );
    holder
        .execute(
            query("IdMap", "upsertBinding").unwrap(),
            named_params! {
                ":root": root.value(), ":path": holder_path.path.value(),
                ":id": PageIdColumnAdapter::encode(holder_id), ":materialized": true
            },
        )
        .unwrap();
    f.clear_trace();
    let repo = f.ids();
    let (started, entered) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let worker = thread::spawn(move || {
        let _ = started.send(thread::current().id());
        let result = repo.bind(&contender_path, contender_id, true, &Supersession::none());
        let _ = done.send(result);
    });
    let id = entered.recv_timeout(TIMEOUT).unwrap();
    let deadline = std::time::Instant::now() + TIMEOUT;
    while f.statements_on(id).is_empty() && std::time::Instant::now() < deadline {
        thread::yield_now();
    }
    let reached_begin = !f.statements_on(id).is_empty();
    let before_release = finished.recv_timeout(Duration::from_millis(200));
    let held_statements = f.statements_on(id);
    holder.execute_batch("END TRANSACTION").unwrap();
    let result = match before_release {
        Ok(result) => result,
        Err(_) => finished.recv_timeout(TIMEOUT).unwrap(),
    };
    worker.join().unwrap();
    assert!(reached_begin, "binder never reached BEGIN");
    assert_eq!(
        held_statements,
        ["BEGIN IMMEDIATE"],
        "BEGIN returned while the writer was held"
    );
    assert_eq!(result.unwrap(), BindOutcome::Bound);
    assert!(f.ids().binding_in_root(&root, holder_id).unwrap().is_some());
    assert!(
        f.ids()
            .binding_in_root(&root, contender_id)
            .unwrap()
            .is_some()
    );
}

#[test]
fn deferred_read_to_write_promotion_reports_busy_without_waiting_for_the_holder() {
    let f = Fixture::new();
    let holder = Connection::open(&f.path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    holder.execute(query("IdMap", "upsertBinding").unwrap(), named_params! {
        ":root": RootName::PRIMARY.value(), ":path": "holder.md",
        ":id": PageIdColumnAdapter::encode(page("01900000-0000-7000-8000-0000000000f1")), ":materialized": true
    }).unwrap();
    let mut c = Connection::open(&f.path).unwrap();
    c.busy_timeout(Duration::from_secs(3)).unwrap();
    // The JVM stock driver's DEFERRED transaction has no Rust adapter; pin SQLite's underlying promotion defect.
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)
        .unwrap();
    assert!(
        tx.prepare_cached(query("IdMap", "selectAllBindings").unwrap())
            .unwrap()
            .query([])
            .unwrap()
            .next()
            .unwrap()
            .is_none()
    );
    let start = std::time::Instant::now();
    let error = tx.execute(query("IdMap", "upsertBinding").unwrap(), named_params! {
        ":root": RootName::PRIMARY.value(), ":path": "contender.md",
        ":id": PageIdColumnAdapter::encode(page("01900000-0000-7000-8000-0000000000f2")), ":materialized": true
    }).unwrap_err();
    assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    assert!(
        start.elapsed() < Duration::from_millis(200),
        "promotion consumed the busy budget"
    );
    tx.rollback().unwrap();
    holder.execute_batch("ROLLBACK").unwrap();
}
