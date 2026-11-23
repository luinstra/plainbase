//! Integration tests for discussion boot over the real store and derived database.

use std::error::Error;
use std::fs::{self, FileTimes};
use std::io;
use std::ops::ControlFlow;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::discussion::{
    AnchorMatch, ApplicableUpdate, BootTombstone, COLLECTION_DIR, CachedMatch, CollectionVisit,
    Comment, DiscussionId, DiscussionRow, DiscussionRowData, DiscussionRows, DiscussionStore,
    EntriesRead, EntryListing, EntryName, EntryPath, EntryPut, EntryRow, EntryVersion,
    RESERVED_COLLECTION_ROOT, RowUpdate, Stamp, StoreWrite, Tombstone, Upsert,
};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryCommandException,
    HistoryError, HistoryProvider, HistoryProviders,
};
use plainbase_domain::kt::Clock;
use plainbase_domain::principal::discussion_grant_for_tests;
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::{
    HistoryMode, Root, RootBackend, RootName, RootRegistry, UnavailableCause,
};
use plainbase_domain::service::{
    ContentWriteMonitor, DiscussionAction, DiscussionFacts, DiscussionFullReads, DiscussionReads,
    DiscussionReparser, DiscussionSyncState, DiscussionWriteOutcome, ReliedOn, RootStoreError,
    RootSync, ServiceError,
};
use plainbase_fs::LocalDiscussionStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_store::discussion::{
    DiscussionBoot, DiscussionBootError, DiscussionBootInputs, DiscussionDb, JdbcDiscussionRows,
};
use plainbase_testkit::DiscussionWorld;
use rusqlite::Connection;
use time::OffsetDateTime;

type Histories = IndexMap<RootName, Arc<dyn HistoryProvider>>;

struct BootWorld<'a> {
    world: &'a DiscussionWorld,
    roots: Vec<Root>,
    db: Arc<DiscussionDb>,
    rows: Arc<JdbcDiscussionRows>,
    store: Arc<LocalDiscussionStore>,
    sync: Arc<DiscussionSyncState>,
    monitor: Arc<ContentWriteMonitor>,
}

impl<'a> BootWorld<'a> {
    fn new(world: &'a DiscussionWorld) -> Self {
        let root = Root::new(
            world.root.clone(),
            RootBackend::Local {
                path: world.root_path.clone(),
            },
            true,
            HistoryMode::Off,
        );
        Self {
            world,
            roots: vec![root],
            db: world.db.clone(),
            rows: world.rows.clone(),
            store: world.store.clone(),
            sync: world.sync.clone(),
            monitor: Arc::new(ContentWriteMonitor::default()),
        }
    }

    fn add_root(&mut self, name: &str) -> (RootName, PathBuf) {
        let name = RootName::require(name).unwrap();
        let path = self.world.base().join(name.value());
        fs::create_dir(&path).unwrap();
        self.roots.push(Root::new(
            name.clone(),
            RootBackend::Local { path: path.clone() },
            true,
            HistoryMode::Off,
        ));
        self.store = Arc::new(
            LocalDiscussionStore::new(
                self.roots
                    .iter()
                    .map(|root| (root.name.clone(), root.local_path().unwrap().to_owned()))
                    .collect(),
            )
            .unwrap(),
        );
        self.sync = Arc::new(DiscussionSyncState::new(
            self.roots.iter().map(|root| root.name.clone()),
        ));
        (name, path)
    }

    fn history_map(&self) -> Histories {
        self.roots
            .iter()
            .map(|root| {
                (
                    root.name.clone(),
                    Arc::new(NoOpHistoryProvider) as Arc<dyn HistoryProvider>,
                )
            })
            .collect()
    }

    fn histories(&self) -> HistoryProviders {
        HistoryProviders::new(self.history_map())
    }

    fn run(&self) {
        self.run_with(self.store.clone(), &self.histories())
            .unwrap();
    }

    fn run_with_history(&self, history: Arc<RecordingHistory>) {
        let mut histories = self.history_map();
        histories.insert(self.world.root.clone(), history);
        self.run_with(self.store.clone(), &HistoryProviders::new(histories))
            .unwrap();
    }

    fn run_with(
        &self,
        store: Arc<dyn DiscussionStore>,
        histories: &HistoryProviders,
    ) -> Result<(), DiscussionBootError> {
        let full_reads = Arc::new(DiscussionFullReads::new(store.clone()));
        let reparser = DiscussionReparser::new(
            self.roots
                .iter()
                .filter(|root| root.supports_discussions())
                .map(|root| root.name.clone())
                .collect(),
            self.rows.clone(),
            store.clone(),
            full_reads.clone(),
        );
        let boot = DiscussionBoot::new(store, full_reads, self.monitor.clone());
        boot.run(&DiscussionBootInputs {
            rows: self.rows.as_ref(),
            reparser: &reparser,
            sync: &self.sync,
            availability: &self.world.availability,
            registry: &RootRegistry::of(self.roots.clone()).unwrap(),
            clock: &BootClock,
            histories,
        })
    }

    fn reads(&self) -> DiscussionReads {
        let store: Arc<dyn DiscussionStore> = self.world.store.clone();
        DiscussionReads::new(
            self.rows.clone(),
            store.clone(),
            Arc::new(DiscussionFullReads::new(store)),
            self.sync.clone(),
            self.world.availability.clone(),
        )
    }

    fn delete_database_and_reopen(&mut self) {
        self.db.close().unwrap();
        fs::remove_file(&self.world.database_path).unwrap();
        for extension in ["db-wal", "db-shm"] {
            match fs::remove_file(self.world.database_path.with_extension(extension)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("{error}"),
            }
        }
        self.db = Arc::new(DiscussionDb::new(&self.world.database_path).unwrap());
        self.rows = Arc::new(JdbcDiscussionRows::new(self.db.clone()));
    }
}

impl Drop for BootWorld<'_> {
    fn drop(&mut self) {
        let _ = self.db.close();
    }
}

struct BootClock;

impl Clock for BootClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap()
    }
}

fn discussion_id(number: u32) -> DiscussionId {
    DiscussionWorld::discussion_id(number).unwrap()
}

fn directory(root: &Path, id: &DiscussionId) -> PathBuf {
    root.join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR)
        .join(id.value())
}

fn path(id: &DiscussionId, name: &EntryName) -> TreePath {
    TreePath::require(&format!(
        "{RESERVED_COLLECTION_ROOT}/{COLLECTION_DIR}/{}/{}",
        id.value(),
        name.file_name()
    ))
    .unwrap()
}

fn write_entry(root: &Path, id: &DiscussionId, name: &EntryName, bytes: &[u8]) -> PathBuf {
    let dir = directory(root, id);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join(name.file_name());
    fs::write(&file, bytes).unwrap();
    file
}

fn start(world: &DiscussionWorld, body: &str) -> DiscussionId {
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Start,
        ReliedOn::default(),
    );
    world.start_discussion(&grant, Some(body), None).unwrap()
}

fn age_entries(path: &Path, time: SystemTime) {
    if path.is_dir() {
        for child in fs::read_dir(path).unwrap() {
            age_entries(&child.unwrap().path(), time);
        }
    }
    fs::File::open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    rows: Vec<DiscussionRow>,
    entries: Vec<(DiscussionId, EntryRow)>,
    matches: Vec<(DiscussionId, CachedMatch)>,
}

fn snapshot(boot: &BootWorld<'_>) -> Snapshot {
    let root = &boot.world.root;
    let rows = boot.rows.rows_after(root, None, 200).unwrap();
    let mut entries = Vec::new();
    let mut matches = Vec::new();
    for row in &rows {
        let id = &row.id;
        if let EntriesRead::Present { entries: raw, .. } = boot.store.read(root, id, None).unwrap()
        {
            for entry in raw {
                if let Some(row) = boot.rows.entry(root, id, &entry.name).unwrap() {
                    entries.push((id.clone(), row));
                }
            }
        }
        if let Some(cached) = boot.rows.cached(root, id).unwrap() {
            matches.push((id.clone(), cached));
        }
    }
    Snapshot {
        rows,
        entries,
        matches,
    }
}

fn seed(rows: &dyn DiscussionRows, root: &RootName, id: &DiscussionId, cache: bool) {
    rows.writing(|writer| {
        let update = RowUpdate::Upsert(Box::new(Upsert {
            row: DiscussionRowData::new("ok"),
            entries: Vec::new(),
        }));
        writer.apply(
            root,
            id,
            ApplicableUpdate::try_from(&update).unwrap(),
            Some(&Stamp::new("old-root")),
            false,
        )?;
        if cache {
            writer.store_match(
                root,
                id,
                "anchor-hash",
                "page-hash",
                &AnchorMatch::PageLevel,
            )?;
        }
        Ok::<_, plainbase_domain::discussion::DiscussionPersistenceFailure>(())
    })
    .unwrap();
}

#[test]
fn deleting_discussions_db_loses_nothing() {
    let world = DiscussionWorld::new().unwrap();
    let mut boot = BootWorld::new(&world);
    let first = start(&world, "first runtime discussion");
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Comment,
        ReliedOn::default(),
    );
    assert!(matches!(
        world
            .add_comment(&grant, &first, "a distinct runtime reply", None)
            .unwrap(),
        DiscussionWriteOutcome::Done { .. }
    ));
    start(&world, "second runtime discussion");
    let incomplete = discussion_id(0x59);
    let comment = EntryName::Comment(Comment {
        id: DiscussionWorld::comment_id(0x159).unwrap(),
    });
    write_entry(
        &world.root_path,
        &incomplete,
        &comment,
        b"incomplete fixture entry\n",
    );
    age_entries(
        &world.root_path,
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
    );
    boot.run();
    let before = snapshot(&boot);
    assert_eq!(before.rows.len(), 3);
    assert_eq!(
        before
            .rows
            .iter()
            .find(|row| row.id == incomplete)
            .unwrap()
            .state,
        "incomplete"
    );
    assert!(
        !before
            .rows
            .iter()
            .find(|row| row.id == first)
            .unwrap()
            .stamp
            .as_ref()
            .unwrap()
            .racy
    );
    boot.delete_database_and_reopen();
    boot.run();
    assert_eq!(snapshot(&boot), before);
}

#[test]
fn a_removed_roots_rows_are_dropped_by_the_boot_truncate() {
    let world = DiscussionWorld::new().unwrap();
    let mut boot = BootWorld::new(&world);
    let removed = RootName::require("archive").unwrap();
    let id = discussion_id(0x58);
    seed(boot.rows.as_ref(), &removed, &id, false);
    assert!(boot.rows.row(&removed, &id).unwrap().is_some());
    boot.roots[0].editable = false;
    boot.run();
    assert_eq!(boot.rows.row(&removed, &id).unwrap(), None);
}

#[test]
fn a_complete_entry_converges_when_its_sibling_is_incomplete() {
    let world = DiscussionWorld::new().unwrap();
    let id = discussion_id(0x41);
    let marker = b"complete marker bytes\n";
    write_entry(&world.root_path, &id, &EntryName::Marker, marker);
    let comment = EntryName::Comment(Comment {
        id: DiscussionWorld::comment_id(0x141).unwrap(),
    });
    write_entry(
        &world.root_path,
        &id,
        &comment,
        &vec![b'A'; comment.cap() + 1],
    );
    let history = Arc::new(RecordingHistory::empty_head());
    BootWorld::new(&world).run_with_history(history.clone());
    assert_eq!(
        *history.attempts.lock().unwrap(),
        vec![Attempt {
            changes: vec![HistoryChange::Put {
                path: path(&id, &EntryName::Marker),
                bytes: marker.to_vec()
            }],
            message: format!("discussion: reconcile {}", id.value()),
            outcome: RecordedOutcome::Committed {
                sha: Some("recorded".into()),
                commit: None,
            },
        }]
    );
}

#[test]
fn a_symlinked_collection_is_unsynced_across_delete_and_restart() {
    let world = DiscussionWorld::new().unwrap();
    let mut boot = BootWorld::new(&world);
    let collection = world
        .root_path
        .join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR);
    fs::create_dir(collection.parent().unwrap()).unwrap();
    let target = world.base().join("symlink-target");
    fs::create_dir(&target).unwrap();
    symlink(&target, &collection).unwrap();
    for restart in 0..2 {
        boot.run();
        assert_unsynced(&boot, &world.root, "symlink");
        let reads = boot.reads();
        assert!(matches!(
            reads.root_discussions(&world.root, None, 50, &mut |_| Ok(true)),
            Err(ServiceError::DiscussionReadFailed(_))
        ));
        assert_eq!(
            reads.facts(&world.root, &discussion_id(0x40), None),
            DiscussionFacts::Unknown
        );
        if restart == 0 {
            boot.delete_database_and_reopen();
        }
    }
}

#[test]
fn an_unreadable_discussion_at_boot_is_failed_and_the_root_is_synced() {
    let world = DiscussionWorld::new().unwrap();
    let id = discussion_id(0x42);
    write_entry(
        &world.root_path,
        &id,
        &EntryName::Marker,
        b"a valid marker whose read fails",
    );
    let store = LocalDiscussionStore::new(IndexMap::from([(
        world.root.clone(),
        world.root_path.clone(),
    )]))
    .unwrap()
    .with_read_entry_bytes(|path, _| {
        if path.file_name().unwrap() == EntryName::Marker.file_name().as_str() {
            return Err(io::Error::other("fixture marker read failed"));
        }
        fs::read(path)
    });
    let boot = BootWorld::new(&world);
    boot.run_with(Arc::new(store), &boot.histories()).unwrap();
    assert_eq!(
        boot.rows.row(&world.root, &id).unwrap().unwrap().state,
        "failed"
    );
    assert_synced(&boot, &world.root);
    assert_eq!(
        boot.reads().facts(&world.root, &id, None),
        DiscussionFacts::Unknown
    );
}

#[test]
fn a_database_that_cannot_open_refuses_to_serve() {
    let temp = tempfile::tempdir().unwrap();
    let failed = DiscussionDb::with_connection_opener(&temp.path().join("discussions.db"), |_| {
        Err(Arc::new(StoreError::caused_by(
            "fixture opener failed",
            io::Error::other("database open denied"),
        )))
    })
    .unwrap_err();
    let failure: &(dyn Error + 'static) = &failed;
    assert!(
        std::iter::successors(Some(failure), |error| (*error).source()).any(|error| error
            .downcast_ref::<io::Error>()
            .is_some_and(|e| e.to_string() == "database open denied"))
    );

    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "must survive a failed boot transaction");
    let boot = BootWorld::new(&world);
    let connection = Connection::open(&world.database_path).unwrap();
    for table in ["discussion", "discussion_entry", "anchor_match"] {
        for operation in ["INSERT", "UPDATE", "DELETE"] {
            connection
                .execute_batch(&format!(
                    "CREATE TRIGGER fault_{table}_{operation} BEFORE {operation} ON {table}
                 BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END;"
                ))
                .unwrap();
        }
    }
    assert!(matches!(
        boot.run_with(boot.store.clone(), &boot.histories()),
        Err(DiscussionBootError::Persistence(_))
    ));
    assert!(boot.rows.row(&world.root, &id).unwrap().is_some());
}

#[test]
fn boot_removes_only_empty_discussion_directories() {
    let world = DiscussionWorld::new().unwrap();
    let empty = directory(&world.root_path, &discussion_id(0x46));
    fs::create_dir_all(&empty).unwrap();
    let markerless = discussion_id(0x47);
    let dir = directory(&world.root_path, &markerless);
    fs::create_dir_all(&dir).unwrap();
    let note = dir.join("operator-note.txt");
    fs::write(&note, "kept markerless data").unwrap();
    let boot = BootWorld::new(&world);
    boot.run();
    assert_eq!(
        empty.symlink_metadata().unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(fs::read_to_string(note).unwrap(), "kept markerless data");
    assert_eq!(
        boot.rows
            .row(&world.root, &markerless)
            .unwrap()
            .unwrap()
            .state,
        "incomplete"
    );
}

#[test]
fn boot_sweeps_only_aged_temps() {
    let world = DiscussionWorld::new().unwrap();
    let dir = directory(&world.root_path, &discussion_id(0x48));
    fs::create_dir_all(&dir).unwrap();
    let aged = dir.join(".pbtmp.0123456789abcdef.tmp");
    let recent = dir.join(".pbtmp.fedcba9876543210.tmp");
    fs::write(&aged, [1]).unwrap();
    fs::write(&recent, [2]).unwrap();
    let now = SystemTime::from(BootClock.now());
    age_entries(&aged, now - Duration::from_secs(48 * 60 * 60));
    age_entries(&recent, now);
    BootWorld::new(&world).run();
    assert_eq!(
        aged.symlink_metadata().unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(recent.symlink_metadata().is_ok());
}

fn assert_unavailable_reads(boot: &BootWorld<'_>, id: &DiscussionId) {
    let reads = boot.reads();
    let root = &boot.world.root;
    assert!(matches!(
        reads.root_discussions(root, None, 50, &mut |_| Ok(true)),
        Err(ServiceError::RootUnavailable(_))
    ));
    assert!(matches!(
        reads.detail(root, id, None, 50),
        Err(ServiceError::RootUnavailable(_))
    ));
    assert_eq!(reads.facts(root, id, None), DiscussionFacts::Unknown);
}

#[test]
fn an_unavailable_root_at_boot_is_unsynced_and_never_an_empty_listing() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "must not look like an empty unavailable root");
    world
        .availability
        .mark_unavailable(&world.root, UnavailableCause::MissingAtBoot);
    let boot = BootWorld::new(&world);
    boot.run();
    assert_unsynced(&boot, &world.root, "not available at boot");
    assert_unavailable_reads(&boot, &id);
}

#[test]
fn a_root_found_corpus_missing_after_boot_never_serves_an_empty_listing() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "the configured root had real discussion files");
    let boot = BootWorld::new(&world);
    boot.run();
    assert!(boot.rows.row(&world.root, &id).unwrap().is_some());
    assert_synced(&boot, &world.root);
    world
        .availability
        .mark_unavailable(&world.root, UnavailableCause::CorpusMissing);
    assert_unavailable_reads(&boot, &id);
}

#[test]
fn a_root_lost_during_boot_is_unavailable_before_it_is_unsynced() {
    let world = DiscussionWorld::new().unwrap();
    let root = &world.root;
    let store =
        LocalDiscussionStore::new(IndexMap::from([(root.clone(), world.root_path.clone())]))
            .unwrap()
            .with_on_root_unavailable({
                let availability = world.availability.clone();
                move |root| availability.mark_unavailable(root, UnavailableCause::Vanished)
            });
    fs::remove_dir(&world.root_path).unwrap();
    assert!(world.availability.current().is_available(root));

    let availability_at_unsync = Arc::new(Mutex::new(Vec::new()));
    world.sync.attach({
        let availability = world.availability.clone();
        let observed = availability_at_unsync.clone();
        move |root| {
            observed
                .lock()
                .unwrap()
                .push(availability.current().is_available(root))
        }
    });
    let boot = BootWorld::new(&world);
    boot.run_with(Arc::new(store), &boot.histories()).unwrap();
    assert_eq!(*availability_at_unsync.lock().unwrap(), [false]);
    assert!(matches!(
        boot.sync.current(root).unwrap(),
        RootSync::Unsynced { .. }
    ));
    assert_unavailable_reads(&boot, &discussion_id(0x40));
}

fn assert_synced(boot: &BootWorld<'_>, root: &RootName) {
    assert_eq!(
        boot.sync.current(root).unwrap(),
        RootSync::Synced { generation: 0 }
    );
}

fn assert_unsynced(boot: &BootWorld<'_>, root: &RootName, expected: &str) {
    assert!(matches!(
        boot.sync.current(root).unwrap(),
        RootSync::Unsynced { cause, .. } if cause == expected
    ));
}

#[derive(Clone, Default)]
struct Warnings(Arc<Mutex<Vec<Warning>>>);

#[derive(Default)]
struct Warning {
    message: String,
    error: String,
}

impl tracing::field::Visit for Warning {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        match field.name() {
            "message" => self.message = format!("{value:?}"),
            "error" => self.error = format!("{value:?}"),
            _ => {}
        }
    }
}

impl tracing::Subscriber for Warnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::WARN
    }

    // A parallel test can reach the same callsite without a subscriber.
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut warning = Warning::default();
        event.record(&mut warning);
        self.0.lock().unwrap().push(warning);
    }
}

#[test]
fn a_failing_commit_at_boot_skips_only_that_discussion() {
    let world = DiscussionWorld::new().unwrap();
    let boot = BootWorld::new(&world);
    let failed = discussion_id(0x43);
    let unknown = discussion_id(0x44);
    let success = discussion_id(0x45);
    write_entry(
        &world.root_path,
        &failed,
        &EntryName::Marker,
        b"fail this commit\n",
    );
    write_entry(
        &world.root_path,
        &unknown,
        &EntryName::Marker,
        b"unknown commit outcome\n",
    );
    write_entry(
        &world.root_path,
        &success,
        &EntryName::Marker,
        b"commit this discussion\n",
    );
    let failed_path = path(&failed, &EntryName::Marker);
    let unknown_path = path(&unknown, &EntryName::Marker);
    let history = Arc::new(RecordingHistory {
        commit_result: Box::new({
            let failed_path = failed_path.clone();
            let unknown_path = unknown_path.clone();
            move |_, changes| {
                let [change] = changes else {
                    panic!("expected one marker change");
                };
                Ok(if change.path() == &failed_path {
                    CommitOutcome::NotCommitted {
                        cause: io::Error::other("refused").into(),
                    }
                } else if change.path() == &unknown_path {
                    CommitOutcome::Unknown {
                        cause: io::Error::other("uncertain").into(),
                    }
                } else {
                    committed()
                })
            }
        }),
        ..RecordingHistory::empty_head()
    });
    let warnings = Warnings::default();
    tracing::subscriber::with_default(warnings.clone(), || boot.run_with_history(history.clone()));
    let attempts = history.attempts.lock().unwrap();
    assert_eq!(attempts.len(), 3);
    let paths_with_outcome = |include: fn(&RecordedOutcome) -> bool| {
        attempts
            .iter()
            .filter(|attempt| include(&attempt.outcome))
            .flat_map(|attempt| attempt.changes.iter().map(HistoryChange::path))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        paths_with_outcome(|outcome| matches!(outcome, RecordedOutcome::Committed { .. })),
        [&path(&success, &EntryName::Marker)]
    );
    assert_eq!(
        paths_with_outcome(|outcome| matches!(outcome, RecordedOutcome::NotCommitted)),
        [&failed_path]
    );
    assert_eq!(
        paths_with_outcome(|outcome| matches!(outcome, RecordedOutcome::Unknown)),
        [&unknown_path]
    );
    let warnings = warnings.0.lock().unwrap();
    let failed_id = failed.value();
    let unknown_id = unknown.value();
    assert!(
        warnings
            .iter()
            .any(|warning| warning.message.contains(&failed_id))
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.message.contains(&unknown_id))
    );
    assert_synced(&boot, &world.root);
}

type Sweep = dyn Fn(&RootName) -> io::Result<()> + Send + Sync;

struct StoreProbe {
    delegate: Arc<LocalDiscussionStore>,
    before_sweep: Box<Sweep>,
    visits: Mutex<Vec<(RootName, CollectionVisit)>>,
}

impl StoreProbe {
    fn new(delegate: Arc<LocalDiscussionStore>, before_sweep: Box<Sweep>) -> Self {
        Self {
            delegate,
            before_sweep,
            visits: Mutex::default(),
        }
    }
}

impl DiscussionStore for StoreProbe {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        let result = self.delegate.visit(root, visitor)?;
        self.visits
            .lock()
            .unwrap()
            .push((root.clone(), result.clone()));
        Ok(result)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        (self.before_sweep)(root).map_err(RootStoreError::Io)?;
        self.delegate.sweep_boot_residue(root, now, min_age)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        self.delegate.stamp(root, id)
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        self.delegate.read(root, id, only)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        self.delegate.list_entries(root, id)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        self.delegate.create_files(root, id, puts)
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.delegate.replace(root, entry, version, bytes)
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        self.delegate.purge(root, entry, version)
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.tombstone_bytes(root, tombstone)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.delegate.restore(root, tombstone)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.delegate.discard(root, tombstone)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Attempt {
    changes: Vec<HistoryChange>,
    message: String,
    outcome: RecordedOutcome,
}

#[derive(Debug, PartialEq, Eq)]
enum RecordedOutcome {
    Committed {
        sha: Option<String>,
        commit: Option<Commit>,
    },
    NotCommitted,
    Unknown,
}

type CommitResult =
    dyn Fn(usize, &[HistoryChange]) -> Result<CommitOutcome, HistoryError> + Send + Sync;

struct RecordingHistory {
    enabled: bool,
    head: Option<IndexMap<TreePath, String>>,
    blob: &'static str,
    enabled_calls: AtomicUsize,
    head_calls: AtomicUsize,
    commit_calls: AtomicUsize,
    attempts: Mutex<Vec<Attempt>>,
    commit_result: Box<CommitResult>,
}

impl RecordingHistory {
    fn new(head: Option<IndexMap<TreePath, String>>) -> Self {
        Self {
            enabled: true,
            head,
            blob: "recorded-blob",
            enabled_calls: AtomicUsize::default(),
            head_calls: AtomicUsize::default(),
            commit_calls: AtomicUsize::default(),
            attempts: Mutex::default(),
            commit_result: Box::new(|_, _| Ok(committed())),
        }
    }

    fn empty_head() -> Self {
        Self::new(Some(IndexMap::new()))
    }
}

fn committed() -> CommitOutcome {
    CommitOutcome::Committed {
        sha: Some("recorded".into()),
        commit: None,
    }
}

impl HistoryProvider for RecordingHistory {
    fn enabled(&self) -> bool {
        self.enabled_calls.fetch_add(1, Relaxed);
        self.enabled
    }

    fn head_blobs(&self, _: &[TreePath]) -> Option<IndexMap<TreePath, String>> {
        self.head_calls.fetch_add(1, Relaxed);
        self.head.clone()
    }

    fn blob_id(&self, _: &[u8]) -> Option<String> {
        Some(self.blob.to_owned())
    }

    fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        _: &CommitIdentity,
        _: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        let call = self.commit_calls.fetch_add(1, Relaxed);
        let outcome = (self.commit_result)(call, changes)?;
        self.attempts.lock().unwrap().push(Attempt {
            changes: changes.to_vec(),
            message: message.to_owned(),
            outcome: match &outcome {
                CommitOutcome::Committed { sha, commit } => RecordedOutcome::Committed {
                    sha: sha.clone(),
                    commit: commit.clone(),
                },
                CommitOutcome::NotCommitted { .. } => RecordedOutcome::NotCommitted,
                CommitOutcome::Unknown { .. } => RecordedOutcome::Unknown,
            },
        });
        Ok(outcome)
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

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        NoOpHistoryProvider.last_commits(paths)
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        NoOpHistoryProvider.log(path, limit)
    }

    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        NoOpHistoryProvider.diff(from, to, path)
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.prepare()
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.gate_check()
    }

    fn current_head(&self) -> Option<String> {
        NoOpHistoryProvider.current_head()
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        NoOpHistoryProvider.is_ancestor(ancestor, descendant)
    }

    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
        NoOpHistoryProvider.deleted_in(from, to)
    }
}

#[test]
fn a_boot_step_failure_unsyncs_only_that_root() {
    check_root_failure(
        |_| Err(io::Error::other("residue scan failed")),
        "residue scan failed",
    );
}

#[test]
fn a_boot_panic_unsyncs_the_root_and_continues_with_the_next() {
    check_root_failure(|_| panic!("boot sweep panicked"), "boot sweep panicked");
}

fn check_root_failure(failure: fn(&RootName) -> io::Result<()>, cause: &str) {
    let world = DiscussionWorld::new().unwrap();
    let mut boot = BootWorld::new(&world);
    let (next, next_path) = boot.add_root("notes");
    let id = discussion_id(0x40);
    write_entry(&next_path, &id, &EntryName::Marker, b"marker bytes\n");
    let observed = Arc::new(Mutex::new(Vec::new()));
    let probe = Arc::new(StoreProbe::new(
        boot.store.clone(),
        Box::new({
            let sweeps = observed.clone();
            let primary = world.root.clone();
            move |root| {
                sweeps.lock().unwrap().push(root.clone());
                if root == &primary {
                    failure(root)
                } else {
                    Ok(())
                }
            }
        }),
    ));
    boot.run_with(probe, &boot.histories()).unwrap();
    assert_unsynced(&boot, &world.root, cause);
    assert_synced(&boot, &next);
    assert!(boot.rows.row(&next, &id).unwrap().is_some());
    assert_eq!(*observed.lock().unwrap(), [world.root.clone(), next]);
}

#[test]
fn a_noop_history_root_is_not_swept() {
    let world = DiscussionWorld::new().unwrap();
    let id = discussion_id(0x54);
    write_entry(
        &world.root_path,
        &id,
        &EntryName::Marker,
        b"no history root marker\n",
    );
    let history = Arc::new(RecordingHistory {
        enabled: false,
        ..RecordingHistory::new(None)
    });
    BootWorld::new(&world).run_with_history(history.clone());
    assert_eq!(history.head_calls.load(Relaxed), 0);
    assert!(history.attempts.lock().unwrap().is_empty());
}

fn purge_marker(world: &DiscussionWorld, id: &DiscussionId, bytes: &[u8]) -> (PathBuf, PathBuf) {
    let marker = write_entry(&world.root_path, id, &EntryName::Marker, bytes);
    let EntriesRead::Present { entries, .. } = world.store.read(&world.root, id, None).unwrap()
    else {
        panic!("expected the marker bytes");
    };
    let [entry] = entries.as_slice() else {
        panic!("expected exactly one marker");
    };
    let entry_path = EntryPath {
        id: id.clone(),
        name: entry.name.clone(),
    };
    let StoreWrite::Written(write) = world
        .store
        .purge(&world.root, &entry_path, &entry.version)
        .unwrap()
    else {
        panic!("expected a tombstone");
    };
    let tombstone = directory(&world.root_path, id).join(write.tombstone.unwrap().file_name);
    (marker, tombstone)
}

#[test]
fn an_unknown_git_answer_keeps_the_tombstone() {
    let world = DiscussionWorld::new().unwrap();
    let (marker, tombstone) = purge_marker(&world, &discussion_id(0x56), b"unknown head target\n");
    let history = Arc::new(RecordingHistory::new(None));
    BootWorld::new(&world).run_with_history(history.clone());
    assert_eq!(history.head_calls.load(Relaxed), 2);
    assert_eq!(
        marker.symlink_metadata().unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(tombstone.symlink_metadata().is_ok());
}

#[test]
fn an_unverifiable_head_skips_the_sweep() {
    let world = DiscussionWorld::new().unwrap();
    let id = discussion_id(0x33);
    write_entry(
        &world.root_path,
        &id,
        &EntryName::Marker,
        b"uncommitted marker content\n",
    );
    let history = Arc::new(RecordingHistory {
        blob: "blob-33",
        ..RecordingHistory::new(None)
    });
    let boot = BootWorld::new(&world);
    boot.run_with_history(history.clone());
    assert_eq!(history.head_calls.load(Relaxed), 1);
    assert!(history.attempts.lock().unwrap().is_empty());
    assert_synced(&boot, &world.root);
}

#[test]
fn a_tombstone_is_kept_when_head_has_a_different_blob_for_its_path() {
    let world = DiscussionWorld::new().unwrap();
    let id = discussion_id(0x57);
    let (marker, tombstone) = purge_marker(&world, &id, b"older tombstoned marker bytes\n");
    let head = IndexMap::from([(path(&id, &EntryName::Marker), "newer-head-blob".to_owned())]);
    let history = Arc::new(RecordingHistory {
        blob: "older-tombstone-blob",
        ..RecordingHistory::new(Some(head))
    });
    BootWorld::new(&world).run_with_history(history.clone());
    assert_eq!(
        marker.symlink_metadata().unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(tombstone.symlink_metadata().is_ok());
    assert!(history.attempts.lock().unwrap().is_empty());
}

fn authoritative_files(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            files.extend(authoritative_files(&entry.path()));
        } else if entry.file_type().unwrap().is_file() {
            files.insert(entry.path(), fs::read(entry.path()).unwrap());
        }
    }
    files
}

#[test]
fn disabled_and_all_disabled_boot_skip_per_root_stores_and_history_while_global_rows_truncate() {
    let world = DiscussionWorld::new().unwrap();
    let mut boot = BootWorld::new(&world);
    let (extra, _) = boot.add_root("extra");
    let id = start(&world, "keep authoritative thread");
    let before = authoritative_files(&world.root_path);
    let history = Arc::new(RecordingHistory::empty_head());
    let mut histories = boot.history_map();
    histories.insert(world.root.clone(), history.clone());

    let sweeps = Arc::new(Mutex::new(Vec::new()));
    let at_sweep = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::new(StoreProbe::new(
        boot.store.clone(),
        Box::new({
            let sweeps = sweeps.clone();
            let at_sweep = at_sweep.clone();
            let rows = boot.rows.clone();
            let root = world.root.clone();
            let id = id.clone();
            move |visited| {
                sweeps.lock().unwrap().push(visited.clone());
                at_sweep
                    .lock()
                    .unwrap()
                    .push(present_rows(rows.as_ref(), &root, &id));
                Ok(())
            }
        }),
    ));

    boot.roots[0].discussions_enabled = false;
    seed(boot.rows.as_ref(), &world.root, &id, true);
    assert_eq!(
        present_rows(boot.rows.as_ref(), &world.root, &id),
        (true, true)
    );
    boot.run_with(store.clone(), &HistoryProviders::new(histories.clone()))
        .unwrap();
    assert_eq!(
        sweeps.lock().unwrap().as_slice(),
        std::slice::from_ref(&extra)
    );
    assert_eq!(*at_sweep.lock().unwrap(), [(false, false)]);
    {
        let visits = store.visits.lock().unwrap();
        assert!(!visits.is_empty());
        assert!(visits.iter().all(|(root, _)| root == &extra));
    }
    assert_eq!(history.enabled_calls.load(Relaxed), 0);
    assert_eq!(history.head_calls.load(Relaxed), 0);
    assert!(history.attempts.lock().unwrap().is_empty());
    assert!(
        boot.rows
            .rows_after(&world.root, None, 50)
            .unwrap()
            .is_empty()
    );
    assert_eq!(authoritative_files(&world.root_path), before);

    sweeps.lock().unwrap().clear();
    store.visits.lock().unwrap().clear();
    boot.roots[1].discussions_enabled = false;
    histories.insert(extra, history.clone());
    seed(boot.rows.as_ref(), &world.root, &id, true);
    assert_eq!(
        present_rows(boot.rows.as_ref(), &world.root, &id),
        (true, true)
    );
    boot.run_with(store.clone(), &HistoryProviders::new(histories))
        .unwrap();
    assert_eq!(
        present_rows(boot.rows.as_ref(), &world.root, &id),
        (false, false)
    );
    assert!(sweeps.lock().unwrap().is_empty());
    assert!(store.visits.lock().unwrap().is_empty());
    assert_eq!(history.enabled_calls.load(Relaxed), 0);
    assert_eq!(authoritative_files(&world.root_path), before);
}

fn present_rows(rows: &dyn DiscussionRows, root: &RootName, id: &DiscussionId) -> (bool, bool) {
    (
        rows.row(root, id).unwrap().is_some(),
        rows.cached(root, id).unwrap().is_some(),
    )
}

#[test]
fn a_retained_visitor_break_skips_the_trailing_batch() {
    check_visitor_stop(false);
}

#[test]
fn visitor_io_returns_failed_runs_the_trailing_batch_then_marks_unsynced() {
    check_visitor_stop(true);
}

fn check_visitor_stop(io_failure: bool) {
    let world = DiscussionWorld::new().unwrap();
    let boot = BootWorld::new(&world);
    for number in 1..=65 {
        write_entry(
            &world.root_path,
            &discussion_id(number),
            &EntryName::Marker,
            b"offline marker",
        );
    }
    let cause = "fixture visitor failure";
    let history = Arc::new(RecordingHistory {
        commit_result: Box::new(move |call, _| {
            if call == 0 {
                return Err(if io_failure {
                    HistoryError::Io(io::Error::other(cause))
                } else {
                    HistoryError::Command(HistoryCommandException::with_source(
                        cause,
                        io::Error::other("nested fixture failure"),
                    ))
                });
            }
            Ok(committed())
        }),
        ..RecordingHistory::empty_head()
    });
    let mut histories = boot.history_map();
    histories.insert(world.root.clone(), history.clone());
    let histories = HistoryProviders::new(histories);
    let commits_at_unsync = Arc::new(Mutex::new(Vec::new()));
    boot.sync.attach({
        let recorded = commits_at_unsync.clone();
        let history = history.clone();
        move |_| {
            recorded
                .lock()
                .unwrap()
                .push(history.attempts.lock().unwrap().len())
        }
    });
    let store = Arc::new(StoreProbe::new(boot.store.clone(), Box::new(|_| Ok(()))));
    let warnings = Warnings::default();
    tracing::subscriber::with_default(warnings.clone(), || {
        boot.run_with(store.clone(), &histories).unwrap();
    });
    let visits = store.visits.lock().unwrap();
    if io_failure {
        assert_eq!(
            visits.as_slice(),
            [
                (
                    world.root.clone(),
                    CollectionVisit::Failed {
                        cause: cause.into()
                    }
                ),
                (world.root.clone(), CollectionVisit::Visited { count: 65 }),
            ]
        );
        assert_eq!(history.head_calls.load(Relaxed), 2);
        assert_eq!(history.commit_calls.load(Relaxed), 65);
        assert_eq!(*commits_at_unsync.lock().unwrap(), [64]);
        assert_eq!(
            boot.rows.rows_after(&world.root, None, 100).unwrap().len(),
            65
        );
    } else {
        assert_eq!(
            visits.as_slice(),
            [(world.root.clone(), CollectionVisit::Visited { count: 64 })]
        );
        assert_eq!(history.head_calls.load(Relaxed), 1);
        assert_eq!(history.commit_calls.load(Relaxed), 1);
        assert_eq!(*commits_at_unsync.lock().unwrap(), [0]);
        assert!(
            boot.rows
                .rows_after(&world.root, None, 100)
                .unwrap()
                .is_empty()
        );
        assert!(warnings.0.lock().unwrap().iter().any(|warning| {
            warning.message
                == format!(
                    "discussion boot reconciliation failed for root {}",
                    world.root
                )
                && warning.error == "fixture visitor failure: nested fixture failure"
        }));
    }
    assert_unsynced(&boot, &world.root, cause);
}
