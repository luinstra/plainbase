//! Port of `server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionReparseInterleavingTest.kt`.

use std::error::Error;
use std::fs::{self, File, FileTimes};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::TreePath;
use plainbase_domain::discussion::{
    ApplicableUpdate, BootTombstone, COLLECTION_DIR, CachedMatch, CollectionVisit, Comment,
    CommentRecord, DiscussionCodec, DiscussionCountError, DiscussionId, DiscussionIndex,
    DiscussionPersistenceFailure, DiscussionRecord, DiscussionRecordFields, DiscussionRow,
    DiscussionRowData, DiscussionRows, DiscussionStatus, DiscussionStore, EntriesRead,
    EntryListing, EntryName, EntryPath, EntryPut, EntryRow, EntryVersion, FrontmatterExtras,
    RESERVED_COLLECTION_ROOT, RowReadError, RowUpdate, RowWriterBody, Stamp, StoreWrite, Tombstone,
    Upsert,
};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::discussion_grant_for_tests;
use plainbase_domain::repository::RetirementRepository;
use plainbase_domain::root::{
    BreakCause, ObservationEpoch, RootConvergence, RootName, UnavailableCause,
};
use plainbase_domain::service::{
    Alarm, AlarmAction, DiscussionAction, DiscussionFacts, DiscussionFullReads,
    DiscussionReparseExecutor, DiscussionReparseExecutorPorts, DiscussionReparser,
    DiscussionWriteOutcome, ReliedOn, ReparseOutcome, ReparseRootResult, RootStoreError, RootSync,
    RootUnavailable,
};
use plainbase_fs::{LocalContentStore, LocalDiscussionStore, close_file, root_liveness_probe};
use plainbase_git::NoOpHistoryProvider;
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightRetirementRepository};
use plainbase_testkit::{
    DiscussionExecutorOptions, DiscussionWorld, DiscussionWorldOptions, ManualAlarm,
};
use rusqlite::Connection;
use support::LogCapture;
use time::OffsetDateTime;
use tracing::Level;

pub mod support;

const WAIT: Duration = Duration::from_secs(5);

fn grant(
    world: &DiscussionWorld,
    action: DiscussionAction,
) -> plainbase_domain::principal::DiscussionGrant {
    discussion_grant_for_tests(world.root.clone(), action, ReliedOn::default())
}

fn start(
    world: &DiscussionWorld,
    body: &str,
    history: Option<Arc<dyn HistoryProvider>>,
) -> DiscussionId {
    world
        .start_discussion(&grant(world, DiscussionAction::Start), Some(body), history)
        .unwrap()
}

fn add_comment(
    world: &DiscussionWorld,
    id: &DiscussionId,
    body: &str,
    history: Option<Arc<dyn HistoryProvider>>,
) -> DiscussionWriteOutcome {
    world
        .add_comment(&grant(world, DiscussionAction::Comment), id, body, history)
        .unwrap()
}

fn row(world: &DiscussionWorld, id: &DiscussionId) -> DiscussionRow {
    world.rows.row(&world.root, id).unwrap().unwrap()
}

fn assert_comment_count_on_disk(world: &DiscussionWorld, id: &DiscussionId, expected: i32) {
    let read = world.store.read(&world.root, id, None).unwrap();
    assert!(
        matches!(read, EntriesRead::Present { comment_count, .. } if comment_count == expected),
        "{read:?}"
    );
}

fn collection(root: &Path) -> PathBuf {
    root.join(RESERVED_COLLECTION_ROOT).join(COLLECTION_DIR)
}

fn directory(world: &DiscussionWorld, id: &DiscussionId) -> PathBuf {
    collection(&world.root_path).join(id.value())
}

fn write_file(path: &Path, bytes: &[u8]) {
    let mut file = File::create(path).unwrap();
    let written = file.write_all(bytes);
    let closed = close_file(file);
    written.and(closed).unwrap();
}

fn set_modified(path: &Path, modified: SystemTime) -> io::Result<()> {
    File::open(path)?.set_times(FileTimes::new().set_modified(modified))
}

fn set_entry_times(directory: &Path, modified: SystemTime) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        set_modified(&entry?.path(), modified)?;
    }
    Ok(())
}

// The deadline is only a deadlock safeguard. Channels establish the order of the operations.
struct Pause {
    entered: Sender<()>,
    release: Mutex<Receiver<()>>,
}

impl Pause {
    fn new() -> (Self, Receiver<()>, Sender<()>) {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        (
            Self {
                entered: entered_tx,
                release: Mutex::new(release_rx),
            },
            entered_rx,
            release_tx,
        )
    }

    fn wait(&self) {
        self.entered.send(()).unwrap();
        self.release.lock().unwrap().recv_timeout(WAIT).unwrap();
    }
}

#[test]
fn a_re_parse_racing_a_comment_write_never_outlives_the_write() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "initial body\n", None);
    let (read_pause, read_entered, release_read) = Pause::new();
    let (commit_pause, commit_entered, release_commit) = Pause::new();
    let first = AtomicBool::new(true);
    let store = Arc::new(StoreProbe::with_read(world.store.clone(), {
        let target = id.clone();
        move |disk, root, id, only| {
            let read = disk.read(root, id, only)?;
            if id == &target && only.is_none() && first.swap(false, Relaxed) {
                read_pause.wait();
            }
            Ok(read)
        }
    }));
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(store),
        ..Default::default()
    });
    executor.discussion_changed(&world.root, &id).unwrap();

    thread::scope(|scope| {
        let alarm = &world.alarm;
        let reparse = scope.spawn(move || alarm.run_next(Some(0)).unwrap());
        read_entered.recv_timeout(WAIT).unwrap();

        let world = &world;
        let id = &id;
        let (writer_done, writer_outcome) = mpsc::channel();
        let writer = scope.spawn(move || {
            let history = CommitHook::new(move || {
                commit_pause.wait();
                Ok(committed())
            });
            let outcome = add_comment(world, id, "second body\n", Some(history));
            writer_done.send(outcome).unwrap();
        });

        commit_entered.recv_timeout(WAIT).unwrap();
        release_commit.send(()).unwrap();
        // The writer can finish the commit, but publication must wait for the older reparse.
        let while_read_held = writer_outcome.recv_timeout(Duration::from_millis(100));
        release_read.send(()).unwrap();
        reparse.join().unwrap();
        writer.join().unwrap();
        assert_eq!(while_read_held, Err(RecvTimeoutError::Timeout));
        let outcome = writer_outcome.recv_timeout(WAIT).unwrap();
        assert!(
            matches!(outcome, DiscussionWriteOutcome::Done { id: written, .. } if written == *id)
        );
    });

    executor.close();
    assert_eq!(row(&world, &id).comment_count, 2);
    assert_comment_count_on_disk(&world, &id, 2);
    world.close().unwrap();
}

#[test]
fn one_unreadable_discussion_is_isolated_as_failed() {
    let target = Arc::new(OnceLock::new());
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        read_entry_bytes: Some(Box::new({
            let target = target.clone();
            move |path, _| {
                if target
                    .get()
                    .is_some_and(|id: &DiscussionId| is_entry_of(path, id))
                {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "permission denied",
                    ));
                }
                fs::read(path)
            }
        })),
        ..Default::default()
    })
    .unwrap();
    let id = start(&world, "unreadable body\n", None);
    let other = world
        .start_discussion_on(
            &grant(&world, DiscussionAction::Start),
            &world.other_page,
            &world.other_page_anchor,
            "healthy body on another page\n",
            None,
        )
        .unwrap();
    target.set(id.clone()).unwrap();

    let executor = world.executor(DiscussionExecutorOptions::default());
    let logs = LogCapture::new(Level::ERROR, Some("::discussion_reparser"));
    // Keep parallel tests from caching callsite interest for their thread alone.
    let _interest_guard = tracing::Dispatch::new(logs.clone());
    tracing::subscriber::with_default(logs.clone(), || {
        executor.discussion_changed(&world.root, &id).unwrap();
        world.alarm.run_next(Some(0)).unwrap();
    });

    assert_eq!(
        world.reads.facts(&world.root, &id, None).unwrap(),
        DiscussionFacts::Unknown
    );
    let listed: IndexMap<_, _> = world
        .reads
        .root_discussions(&world.root, None, 20, &mut |_| Ok(true))
        .unwrap()
        .discussions
        .into_iter()
        .map(|summary| (summary.id, summary.state))
        .collect();
    assert_eq!(listed[&id], "failed");
    assert_eq!(listed[&other], "ok");
    assert_eq!(row(&world, &id).page_id, Some(world.page.page_id));
    assert_eq!(
        world
            .rows
            .page_count(&world.root, world.page.page_id)
            .unwrap(),
        1
    );
    assert_eq!(
        world
            .rows
            .page_count(&world.root, world.other_page.page_id)
            .unwrap(),
        1
    );
    assert_eq!(
        world.sync.current(&world.root).unwrap(),
        RootSync::Synced { generation: 0 }
    );
    let events = logs.events();
    let failures: Vec<_> = events
        .iter()
        .map(|event| &event.message)
        .filter(|message| message.contains(id.value().as_str()))
        .collect();
    assert_eq!(failures.len(), 1);
    assert!(failures[0].contains(world.root.value()));

    executor.close();
    world.close().unwrap();
}

#[test]
fn a_concurrent_comment_write_between_failed_reads_wins_before_failure_publish() {
    let world = Arc::new(DiscussionWorld::new().unwrap());
    let id = start(&world, "first body\n", None);
    let failed_reads = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(StoreProbe::with_read(world.store.clone(), {
        let target = id.clone();
        let failed_reads = failed_reads.clone();
        move |disk, root, id, only| {
            if id == &target && only.is_none() && failed_reads.fetch_add(1, Relaxed) < 2 {
                return Ok(EntriesRead::Failed {
                    cause: "retry read failed".into(),
                });
            }
            disk.read(root, id, only)
        }
    }));
    let outcome = Arc::new(OnceLock::new());
    let rows = Arc::new(AfterWrite {
        delegate: world.observed_rows().clone(),
        hook: Box::new({
            let world = world.clone();
            let id = id.clone();
            let outcome = outcome.clone();
            move || {
                if failed_reads.load(Relaxed) == 2 && outcome.get().is_none() {
                    // The delegated writer has released the lock after the second failed read.
                    // Publish the concurrent comment before settle returns to its caller.
                    let written = add_comment(&world, &id, "concurrent comment body\n", None);
                    outcome.set(written).unwrap();
                }
            }
        }),
    });
    let reparser = DiscussionReparser::new(
        IndexSet::from([world.root.clone()]),
        rows,
        store.clone(),
        Arc::new(DiscussionFullReads::new(store)),
    );

    assert!(matches!(
        reparser.settle(&world.root, &id).unwrap(),
        ReparseOutcome::Applied { .. }
    ));
    assert!(
        matches!(outcome.get().unwrap(), DiscussionWriteOutcome::Done { id: written, .. } if *written == id)
    );
    let persisted = row(&world, &id);
    assert_eq!(persisted.state, "ok");
    assert_eq!(persisted.comment_count, 2);
    drop(reparser);
    Arc::into_inner(world).unwrap().close().unwrap();
}

#[test]
fn strict_recovery_re_reads_every_id_and_never_trusts_stamps() {
    let target = Arc::new(OnceLock::new());
    let full_reads = Arc::new(AtomicUsize::new(0));
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        read_entry_bytes: Some(Box::new({
            let target = target.clone();
            let full_reads = full_reads.clone();
            move |path, _| {
                if target
                    .get()
                    .is_some_and(|id: &DiscussionId| is_entry_of(path, id))
                {
                    full_reads.fetch_add(1, Relaxed);
                    return Err(io::Error::other("strict read failed"));
                }
                fs::read(path)
            }
        })),
        ..Default::default()
    })
    .unwrap();
    let id = start(&world, "strict recovery body\n", None);
    let directory = directory(&world, &id);
    let older = SystemTime::now() - Duration::from_secs(10);
    set_entry_times(&directory, older).unwrap();
    set_modified(&directory, older).unwrap();
    world.reparse_changed(&id).unwrap();
    let stamp = world.store.stamp(&world.root, &id).unwrap().unwrap();
    assert!(!stamp.value.is_empty());
    assert_eq!(row(&world, &id).stamp, Some(stamp));
    target.set(id.clone()).unwrap();

    let executor = world.executor(DiscussionExecutorOptions::default());
    executor.start();
    world
        .sync
        .enter(&world.root, "strict recovery probe")
        .unwrap();
    world.alarm.run_next(Some(50)).unwrap();

    assert_eq!(full_reads.load(Relaxed), 2);
    assert_eq!(row(&world, &id).state, "failed");
    assert_eq!(
        world.reads.facts(&world.root, &id, None).unwrap(),
        DiscussionFacts::Unknown
    );
    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    executor.close();
    world.close().unwrap();
}

fn is_entry_of(path: &Path, id: &DiscussionId) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == id.value().as_str())
}

#[test]
fn a_discussions_entry_insert_failure_keeps_recovery_unsynced() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "entry insert recovery\n", None);
    let executor = world.executor(DiscussionExecutorOptions::default());
    executor.start();

    let connection = Connection::open(&world.database_path).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER db_fault_discussion_entry_insert BEFORE INSERT ON discussion_entry
         BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END",
        )
        .unwrap();
    let _ = add_comment(&world, &id, "trigger discussion entry insert failure", None);
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    world.alarm.run_next(Some(50)).unwrap();

    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(row(&world, &id).state, "ok");
    assert_eq!(world.alarm.delays().last(), Some(&100));
    connection
        .execute_batch("DROP TRIGGER db_fault_discussion_entry_insert")
        .unwrap();
    connection.close().unwrap();
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_comment_added_during_the_read_invalidates_the_row_stamp_before_it_is_deleted() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "stable starter\n", None);
    let comment_id = DiscussionWorld::comment_id(102).unwrap();
    let name = EntryName::Comment(Comment {
        id: comment_id.clone(),
    });
    let path = directory(&world, &id).join(name.file_name());
    let bytes = DiscussionCodec::encode_comment(&CommentRecord {
        id: comment_id,
        discussion_id: id.clone(),
        author: world.actor.clone(),
        created: OffsetDateTime::from_unix_timestamp(1_790_416_800).unwrap(),
        edited_at: None,
        retraction: None,
        body: "temporary comment during the read\n".into(),
        extras: FrontmatterExtras::NONE,
    })
    .unwrap();
    let injected = AtomicBool::new(false);
    let post_read = Arc::new(AtomicBool::new(false));
    let store = Arc::new(StoreProbe {
        disk: world.store.clone(),
        visit: Box::new(LocalDiscussionStore::visit),
        read: Box::new({
            let target = id.clone();
            let post_read = post_read.clone();
            move |disk, root, id, only| {
                if id == &target && only.is_none() && !injected.swap(true, Relaxed) {
                    // Publish the file at the store boundary while the reparser owns the row lock.
                    // A nested writer would also try to acquire that lock.
                    assert!(matches!(
                        disk.create_files(
                            root,
                            id,
                            vec![EntryPut {
                                name: name.clone(),
                                bytes: bytes.clone()
                            }]
                        )?,
                        StoreWrite::Written(_)
                    ));
                    let read = disk.read(root, id, only)?;
                    post_read.store(true, Relaxed);
                    return Ok(read);
                }
                disk.read(root, id, only)
            }
        }),
        stamp: Box::new(move |_, _, _| {
            Ok(Some(Stamp::new(if post_read.swap(false, Relaxed) {
                "read-included-temporary-comment"
            } else {
                "stable-before-and-after"
            })))
        }),
    });
    let reparser = world.reparser(Some(store));

    assert!(matches!(
        reparser.reparse_one(&world.root, &id).unwrap(),
        ReparseOutcome::Applied { stamp: None, .. }
    ));
    let persisted = row(&world, &id);
    assert_eq!(persisted.comment_count, 2);
    assert!(persisted.stamp.is_none());
    fs::remove_file(path).unwrap();

    reparser.reparse_root(&world.root, false).unwrap();
    assert_eq!(row(&world, &id).comment_count, 1);
    world.close().unwrap();
}

fn seed_last_page_row(world: &DiscussionWorld, id: &DiscussionId) {
    seed_row(world, id, "guide/last-page.md", Some(&Stamp::new("old")));
}

fn seed_row(world: &DiscussionWorld, id: &DiscussionId, page_path: &str, stamp: Option<&Stamp>) {
    let mut seeded = DiscussionRowData::new("ok");
    seeded.page_id = Some(world.page.page_id);
    seeded.page_path = Some(TreePath::require(page_path).unwrap());
    seeded.status = Some("open".into());
    seeded.anchor_kind = Some("quote".into());
    seeded.anchor_hash = Some("anchor".into());
    seeded.starter_key = Some("sha256:starter".into());
    seeded.created = Some(1);
    seeded.updated = Some(2);
    seeded.comment_count = 1;
    let update = RowUpdate::Upsert(Box::new(Upsert {
        row: seeded,
        entries: Vec::new(),
    }));
    world
        .observed_rows()
        .writing(|writer| {
            writer.apply(
                &world.root,
                id,
                ApplicableUpdate::try_from(&update).unwrap(),
                stamp,
                false,
            )
        })
        .unwrap();
}

#[test]
fn a_stamp_failure_in_a_rescan_settles_the_id() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    fs::create_dir_all(directory(&world, &id)).unwrap();
    seed_last_page_row(&world, &id);

    let stamp_calls = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(StoreProbe {
        disk: world.store.clone(),
        visit: Box::new(LocalDiscussionStore::visit),
        stamp: Box::new({
            let stamp_calls = stamp_calls.clone();
            move |_, _, _| {
                stamp_calls.fetch_add(1, Relaxed);
                Err(RootStoreError::Io(io::Error::other("stat failed")))
            }
        }),
        read: Box::new(|disk, root, id, only| {
            if only.is_some_and(IndexSet::is_empty) {
                disk.read(root, id, only)
            } else {
                Ok(EntriesRead::Failed {
                    cause: "read failed".into(),
                })
            }
        }),
    });

    assert_eq!(
        world
            .reparser(Some(store))
            .reparse_root(&world.root, false)
            .unwrap(),
        ReparseRootResult::Complete { applied: false }
    );
    assert_eq!(stamp_calls.load(Relaxed), 3);
    let saved = row(&world, &id);
    assert_eq!(saved.state, "failed");
    assert_eq!(saved.reason.as_deref(), Some("stat failed"));
    assert_eq!(saved.page_id, Some(world.page.page_id));
    world.close().unwrap();
}

#[test]
fn a_root_lost_during_a_re_parse_changes_no_row() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "root loss body\n", None);
    let before = row(&world, &id);
    let store = Arc::new(StoreProbe::with_read(
        world.store.clone(),
        |_, root, _, _| {
            // Inject the read failure so only the executor's error routing can unsync the root.
            Err(RootStoreError::Unavailable(RootUnavailable {
                root: root.clone(),
                reason: UnavailableCause::Vanished,
            }))
        },
    ));
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(store),
        ..Default::default()
    });
    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_next(Some(0)).unwrap();

    assert_eq!(row(&world, &id), before);
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_tree_replaced_by_a_blank_directory_at_runtime_is_root_unavailable() {
    let world = DiscussionWorld::new().unwrap();
    let store = LocalDiscussionStore::new(IndexMap::from([(
        world.root.clone(),
        world.root_path.clone(),
    )]))
    .unwrap()
    .with_probe_root(root_liveness_probe(&world.root_path, || {}))
    .with_on_root_unavailable({
        let availability = world.availability.clone();
        move |root| {
            availability.mark_unavailable(root, UnavailableCause::Vanished);
        }
    });
    write_file(&world.root_path.join("guide.md"), b"a populated tree");
    let id = DiscussionWorld::discussion_id(801).unwrap();
    assert!(matches!(
        store
            .create_files(
                &world.root,
                &id,
                vec![EntryPut {
                    name: EntryName::Marker,
                    bytes: b"marker".to_vec(),
                }]
            )
            .unwrap(),
        StoreWrite::Written(_)
    ));
    fs::rename(&world.root_path, world.base().join("moved-root")).unwrap();
    fs::create_dir(&world.root_path).unwrap();

    let result = store.visit(&world.root, &mut |_, _| panic!("must not list empty"));
    assert!(
        matches!(result, Err(RootStoreError::Unavailable(RootUnavailable { root, reason: UnavailableCause::Vanished })) if root == world.root)
    );
    assert!(!world.availability.current().is_available(&world.root));
    world.close().unwrap();
}

#[test]
fn discussion_probes_never_break_the_observation_epoch() {
    let world = DiscussionWorld::new().unwrap();
    let replacement = world.base().join("replacement");
    fs::create_dir(&replacement).unwrap();
    write_file(&world.root_path.join("before.md"), b"old tree");
    let app = Arc::new(DatabaseFactory::create_in_memory_driver().unwrap());
    let retirements = Arc::new(SqlDelightRetirementRepository::new(app.clone()));
    let epoch = Arc::new(ObservationEpoch::new(
        retirements.clone(),
        Arc::new(RootConvergence::default()),
    ));
    epoch.observing(&world.root).unwrap();
    let before = retirements.observation(&world.root).unwrap();
    let content = LocalContentStore::new(world.root_path.clone())
        .unwrap()
        .with_root_name(world.root.clone())
        .with_on_identity_rebind({
            let root = world.root.clone();
            move || epoch.broke(&root, BreakCause::IdentityRebind).unwrap()
        });
    // Discussion probes have their own identity and do not revoke the content watcher's epoch.
    let store = LocalDiscussionStore::new(IndexMap::from([(
        world.root.clone(),
        world.root_path.clone(),
    )]))
    .unwrap()
    .with_probe_root(root_liveness_probe(&world.root_path, || {}));
    let id = DiscussionWorld::discussion_id(802).unwrap();
    write_file(&replacement.join("after.md"), b"replacement corpus");
    fs::create_dir_all(collection(&replacement).join(id.value())).unwrap();
    fs::rename(&world.root_path, world.base().join("moved-root")).unwrap();
    fs::rename(replacement, &world.root_path).unwrap();

    let mut seen = Vec::new();
    let visit = store
        .visit(&world.root, &mut |id, _| {
            seen.push(id.clone());
            Ok(ControlFlow::Continue(()))
        })
        .unwrap();
    assert_eq!(visit, CollectionVisit::Visited { count: 1 });
    assert_eq!(seen, [id]);
    assert_eq!(retirements.observation(&world.root).unwrap(), before);

    // A content probe on the same replacement does revoke the token.
    assert!(content.available().unwrap());
    assert_ne!(retirements.observation(&world.root).unwrap(), before);
    app.close().unwrap();
    world.close().unwrap();
}

#[test]
fn a_page_count_database_error_marks_the_root_unsynced_until_reparse_recovers() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "page count recovery\n", None);
    let executor = world.executor(DiscussionExecutorOptions::default());
    executor.start();
    assert_eq!(
        world
            .index
            .page_discussion_count(&world.root, world.page.page_id)
            .unwrap(),
        1
    );

    let connection = Connection::open(&world.database_path).unwrap();
    connection
        .execute_batch("ALTER TABLE discussion RENAME TO discussion_faulted")
        .unwrap();
    let failure = world
        .index
        .page_discussion_count(&world.root, world.page.page_id)
        .unwrap_err();
    let DiscussionCountError::Read(failure) = failure else {
        panic!("expected a discussion read failure, got {failure:?}");
    };
    assert_eq!(failure.root, world.root);
    assert!(failure.source().is_some());
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(world.alarm.delays(), [50]);

    connection
        .execute_batch("ALTER TABLE discussion_faulted RENAME TO discussion")
        .unwrap();
    connection.close().unwrap();
    world.alarm.run_next(Some(50)).unwrap();
    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(
        world
            .index
            .page_discussion_count(&world.root, world.page.page_id)
            .unwrap(),
        1
    );
    assert_eq!(row(&world, &id).state, "ok");
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_racy_stamp_is_stored_null_and_re_parsed_on_the_next_rescan() {
    let world = DiscussionWorld::new().unwrap();
    let offset_history = |future| {
        let directory = collection(&world.root_path);
        CommitHook::new(move || {
            let now = SystemTime::now();
            let offset = Duration::from_millis(1_500);
            let modified = if future { now + offset } else { now - offset };
            for entry in fs::read_dir(&directory).map_err(HistoryError::Io)? {
                let entry = entry.map_err(HistoryError::Io)?;
                set_entry_times(&entry.path(), modified).map_err(HistoryError::Io)?;
            }
            Ok(committed())
        })
    };
    let first = start(&world, "past racy body\n", Some(offset_history(false)));
    let second = start(&world, "future racy body\n", Some(offset_history(true)));
    for id in [&first, &second] {
        assert!(world.store.stamp(&world.root, id).unwrap().unwrap().racy);
        assert!(row(&world, id).stamp.is_none());
    }

    let (store, counts) = counting_store(&world);
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(Arc::new(store)),
        ..Default::default()
    });
    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_next(Some(0)).unwrap();

    assert_eq!(
        *counts.lock().unwrap(),
        IndexMap::from([(first.clone(), 1), (second.clone(), 1)])
    );
    assert!(row(&world, &first).stamp.is_none());
    assert!(row(&world, &second).stamp.is_none());
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_symlinked_discussion_stamps_stably_and_reparses_once_across_two_rescans() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "symlink body\n", None);
    let path = directory(&world, &id);
    let older = SystemTime::now() - Duration::from_secs(10);
    set_modified(&path.join(EntryName::Marker.file_name()), older).unwrap();
    let entry = path.join(
        EntryName::Comment(Comment {
            id: DiscussionWorld::comment_id(101).unwrap(),
        })
        .file_name(),
    );
    let target = tempfile::NamedTempFile::new_in(world.base()).unwrap();
    fs::remove_file(&entry).unwrap();
    symlink(target.path(), &entry).unwrap();
    set_modified(&path, older).unwrap();
    let stamp = world.store.stamp(&world.root, &id).unwrap().unwrap();
    assert!(stamp.value.starts_with("sha256:"));
    assert!(row(&world, &id).stamp.is_none());

    let (store, counts) = counting_store(&world);
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(Arc::new(store)),
        ..Default::default()
    });
    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    let saved = row(&world, &id);
    assert_eq!(
        saved.stamp.as_ref().map(|stamp| &stamp.value),
        Some(&stamp.value)
    );
    assert_eq!(saved.state, "unreadable");

    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    assert_eq!(world.store.stamp(&world.root, &id).unwrap(), Some(stamp));
    assert_eq!(counts.lock().unwrap().get(&id), Some(&1));
    executor.close();
    fs::remove_file(entry).unwrap();
    target.close().unwrap();
    world.close().unwrap();
}

#[test]
fn a_mid_create_read_writes_incomplete_then_ends_ok() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(701).unwrap();
    let path = directory(&world, &id);
    fs::create_dir_all(&path).unwrap();
    let reparser = world.reparser(None);

    let result = reparser.reparse_one(&world.root, &id).unwrap();
    assert!(matches!(result, ReparseOutcome::Applied { state, .. } if state == "incomplete"));
    assert_eq!(row(&world, &id).state, "incomplete");

    let marker = DiscussionRecord::new(DiscussionRecordFields {
        id: id.clone(),
        page: world.page.clone(),
        status: DiscussionStatus::Open,
        created: OffsetDateTime::from_unix_timestamp(1_790_416_860).unwrap(),
        started_by: world.actor.clone(),
        status_change: None,
        anchor: world.page_anchor.clone(),
        reattachment: None,
        extras: FrontmatterExtras::NONE,
    })
    .unwrap();
    write_file(
        &path.join(EntryName::Marker.file_name()),
        &DiscussionCodec::encode_discussion(&marker).unwrap(),
    );

    let result = reparser.reparse_one(&world.root, &id).unwrap();
    assert!(matches!(result, ReparseOutcome::Applied { state, .. } if state == "ok"));
    assert_eq!(row(&world, &id).state, "ok");
    world.close().unwrap();
}

#[test]
fn a_re_parse_during_a_refused_commit_is_corrected_by_the_concurrent_write() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "committed body\n", None);
    let (pause, commit_entered, release_commit) = Pause::new();
    world.row_observer.clear();

    let outcome = thread::scope(|scope| {
        let world = &world;
        let id = &id;
        let writer = scope.spawn(move || {
            let history = CommitHook::new(move || {
                pause.wait();
                Ok(CommitOutcome::NotCommitted {
                    cause: io::Error::other("fixture refused the commit").into(),
                })
            });
            add_comment(world, id, "refused body\n", Some(history))
        });
        commit_entered.recv_timeout(WAIT).unwrap();
        let executor = world.executor(DiscussionExecutorOptions::default());
        executor.collection_changed(&world.root).unwrap();
        world.alarm.run_next(Some(0)).unwrap();
        let during_commit = row(world, id).comment_count;
        executor.close();

        release_commit.send(()).unwrap();
        let outcome = writer.join().unwrap();
        assert_eq!(during_commit, 2);
        outcome
    });

    assert!(
        matches!(outcome, DiscussionWriteOutcome::Refused(refusal) if refusal.code == "discussion_commit_failed")
    );
    assert_eq!(row(&world, &id).comment_count, 1);
    assert_comment_count_on_disk(&world, &id, 1);
    let comment = EntryName::Comment(Comment {
        id: DiscussionWorld::comment_id(102).unwrap(),
    });
    assert!(
        world
            .rows
            .entry(&world.root, &id, &comment)
            .unwrap()
            .is_none()
    );
    assert!(!directory(&world, &id).join(comment.file_name()).exists());
    let counts: Vec<_> = world
        .row_observer
        .applies()
        .into_iter()
        .filter_map(|apply| match apply.update {
            RowUpdate::Upsert(update) if apply.root == world.root && apply.id == id => {
                Some(update.row.comment_count)
            }
            _ => None,
        })
        .collect();
    assert_eq!(counts, [2, 1]);
    world.close().unwrap();
}

#[test]
fn a_failed_row_heals_on_the_next_tick() {
    let failure_target = Arc::new(Mutex::new(None));
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        read_entry_bytes: Some(Box::new({
            let failure_target = failure_target.clone();
            move |path, _| {
                if failure_target
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|id| is_entry_of(path, id))
                {
                    return Err(io::Error::other("temporary read failure"));
                }
                fs::read(path)
            }
        })),
        ..Default::default()
    })
    .unwrap();
    let id = start(&world, "healing body\n", None);
    *failure_target.lock().unwrap() = Some(id.clone());
    let executor = world.executor(DiscussionExecutorOptions::default());
    executor.discussion_changed(&world.root, &id).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    let failed = row(&world, &id);
    assert_eq!(failed.state, "failed");
    assert!(failed.stamp.is_none());

    *failure_target.lock().unwrap() = None;
    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    assert_eq!(row(&world, &id).state, "ok");
    assert!(matches!(
        world.reads.facts(&world.root, &id, None).unwrap(),
        DiscussionFacts::Known { state, .. } if state == "ok"
    ));
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_rescan_reparses_only_discussions_whose_stamp_changed() {
    let world = DiscussionWorld::new().unwrap();
    let changed = start(&world, "changed discussion\n", None);
    let unchanged = start(&world, "unchanged discussion\n", None);
    let now = SystemTime::now();
    for id in [&changed, &unchanged] {
        age_entries_for_stable_stamp(&world, id, now);
        world.reparse_changed(id).unwrap();
        let saved = row(&world, id).stamp.unwrap();
        assert!(!saved.value.is_empty());
        assert_eq!(world.store.stamp(&world.root, id).unwrap(), Some(saved));
    }
    let changed_stamp = row(&world, &changed).stamp.unwrap();
    set_modified(
        &directory(&world, &changed).join(EntryName::Marker.file_name()),
        now - Duration::from_secs(9),
    )
    .unwrap();
    assert_ne!(
        world
            .store
            .stamp(&world.root, &changed)
            .unwrap()
            .unwrap()
            .value,
        changed_stamp.value
    );

    let (store, counts) = counting_store(&world);
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(Arc::new(store)),
        ..Default::default()
    });
    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    assert_eq!(*counts.lock().unwrap(), IndexMap::from([(changed, 1)]));
    executor.close();
    world.close().unwrap();
}

fn age_entries_for_stable_stamp(world: &DiscussionWorld, id: &DiscussionId, now: SystemTime) {
    let path = directory(world, id);
    // Age the directory and its entries past the racy-stamp window.
    let age = now - Duration::from_secs(10);
    set_entry_times(&path, age).unwrap();
    set_modified(&path, age).unwrap();
}

#[test]
fn a_stamp_taken_before_the_read_never_hides_a_later_change() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "pre-read stamp body\n", None);
    let now = SystemTime::now();
    age_entries_for_stable_stamp(&world, &id, now);
    world.reparse_changed(&id).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let marker = directory(&world, &id).join(EntryName::Marker.file_name());
    let store = Arc::new(StoreProbe::with_read(world.store.clone(), {
        let count = count.clone();
        move |disk, root, id, only| {
            let result = disk.read(root, id, only)?;
            if only.is_none() && count.fetch_add(1, Relaxed) == 0 {
                set_modified(&marker, now - Duration::from_secs(9)).map_err(RootStoreError::Io)?;
            }
            Ok(result)
        }
    }));
    let reparser = world.reparser(Some(store));
    reparser.reparse_one(&world.root, &id).unwrap();
    let on_disk = world.store.stamp(&world.root, &id).unwrap().unwrap();
    assert_ne!(
        row(&world, &id).stamp.as_ref().map(|stamp| &stamp.value),
        Some(&on_disk.value)
    );
    assert_eq!(count.load(Relaxed), 1);
    assert_eq!(
        reparser.reparse_root(&world.root, false).unwrap(),
        ReparseRootResult::Complete { applied: true }
    );
    assert_eq!(count.load(Relaxed), 2);
    world.close().unwrap();
}

#[test]
fn a_directory_recreated_before_the_lock_is_never_deleted() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "directory recreation body\n", None);
    let path = directory(&world, &id);
    fs::remove_dir_all(&path).unwrap();
    let store = Arc::new(StoreProbe::with_read(world.store.clone(), {
        let path = path.clone();
        let recreated = AtomicBool::new(false);
        move |disk, root, id, only| {
            let result = disk.read(root, id, only)?;
            if only.is_some_and(IndexSet::is_empty)
                && matches!(result, EntriesRead::Absent)
                && !recreated.swap(true, Relaxed)
            {
                // The row pass still sees Absent, but its locked re-read must see the new directory.
                fs::create_dir_all(&path).map_err(RootStoreError::Io)?;
            }
            Ok(result)
        }
    }));
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(store),
        ..Default::default()
    });
    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    assert!(path.is_dir());
    assert_eq!(row(&world, &id).state, "incomplete");
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_symlinked_collection_enters_cause_symlink_at_runtime() {
    let world = DiscussionWorld::new().unwrap();
    let target = world.base().join("symlink-target");
    fs::create_dir(&target).unwrap();
    let collection = collection(&world.root_path);
    fs::create_dir_all(collection.parent().unwrap()).unwrap();
    symlink(&target, &collection).unwrap();

    let executor = world.executor(DiscussionExecutorOptions::default());
    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    let sync = world.sync.current(&world.root).unwrap();
    assert!(
        matches!(sync, RootSync::Unsynced { ref cause, .. } if cause == "symlink"),
        "{sync:?}"
    );
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_re_parse_reads_under_the_row_lock() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    fs::create_dir_all(directory(&world, &id)).unwrap();
    let db = world.db.clone();
    let full_reads = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(StoreProbe::with_read(world.store.clone(), {
        let full_reads = full_reads.clone();
        move |_, _, _, only| {
            if only.is_none() {
                full_reads.fetch_add(1, Relaxed);
                assert!(db.is_write_locked_by_current_thread());
            }
            Ok(EntriesRead::Present {
                entries: Vec::new(),
                comment_count: 0,
            })
        }
    }));
    let result = world
        .reparser(Some(store))
        .reparse_one(&world.root, &id)
        .unwrap();
    assert!(full_reads.load(Relaxed) > 0, "expected a full read");
    assert!(matches!(result, ReparseOutcome::Applied { state, .. } if state == "incomplete"));
    world.close().unwrap();
}

#[test]
fn a_present_pass_two_probe_is_never_a_delete() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    seed_last_page_row(&world, &id);
    let full_reads = Arc::new(AtomicUsize::new(0));
    let probes = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(StoreProbe::with_read(world.store.clone(), {
        let full_reads = full_reads.clone();
        let probes = probes.clone();
        move |_, _, _, only| {
            match only {
                None => {
                    full_reads.fetch_add(1, Relaxed);
                }
                Some(names) if names.is_empty() => {
                    probes.fetch_add(1, Relaxed);
                }
                Some(_) => {}
            }
            Ok(EntriesRead::Present {
                entries: Vec::new(),
                comment_count: 0,
            })
        }
    }));
    assert_eq!(
        world
            .reparser(Some(store))
            .reparse_root(&world.root, true)
            .unwrap(),
        ReparseRootResult::Complete { applied: false }
    );
    assert_eq!(row(&world, &id).state, "ok");
    assert_eq!(full_reads.load(Relaxed), 0);
    assert_eq!(probes.load(Relaxed), 1);
    world.close().unwrap();
}

#[test]
fn root_rescans_are_single_flight_with_one_dirty_rerun() {
    let world = DiscussionWorld::new().unwrap();
    fs::create_dir_all(collection(&world.root_path)).unwrap();
    let (pause, entered, release) = Pause::new();
    let visits = Arc::new(AtomicUsize::new(0));
    let mut store = StoreProbe::with_read(world.store.clone(), |disk, root, id, only| {
        disk.read(root, id, only)
    });
    store.visit = Box::new({
        let visits = visits.clone();
        move |disk, root, visitor| {
            if visits.fetch_add(1, Relaxed) == 0 {
                pause.wait();
            }
            disk.visit(root, visitor)
        }
    });
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(Arc::new(store)),
        ..Default::default()
    });
    executor.collection_changed(&world.root).unwrap();
    thread::scope(|scope| {
        let runner = scope.spawn(|| world.alarm.run_next(Some(0)).unwrap());
        entered.recv_timeout(WAIT).unwrap();
        let changes = (
            executor.collection_changed(&world.root),
            executor.collection_changed(&world.root),
        );
        release.send(()).unwrap();
        runner.join().unwrap();
        changes.0.unwrap();
        changes.1.unwrap();
    });
    world.alarm.run_next(Some(0)).unwrap();
    assert_eq!(visits.load(Relaxed), 2);
    assert_eq!(world.alarm.pending_immediate_count(), 0);
    executor.close();
    world.close().unwrap();
}

#[test]
fn events_past_the_id_bound_leave_a_bounded_alarm_queue_while_the_worker_is_blocked() {
    let world = DiscussionWorld::new().unwrap();
    let target = start(&world, "blocked drain target\n", None);
    let (pause, entered, release) = Pause::new();
    let store = Arc::new(StoreProbe::with_read(world.store.clone(), {
        let target = target.clone();
        let first = AtomicBool::new(true);
        move |disk, root, id, only| {
            if id == &target && only.is_none() && first.swap(false, Relaxed) {
                pause.wait();
            }
            disk.read(root, id, only)
        }
    }));
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(store),
        ..Default::default()
    });
    executor.discussion_changed(&world.root, &target).unwrap();
    thread::scope(|scope| {
        let worker = scope.spawn(|| world.alarm.run_next(Some(0)).unwrap());
        entered.recv_timeout(WAIT).unwrap();
        let changes = (0..DiscussionReparseExecutor::MAX_PENDING_ONES * 3)
            .map(burst_id)
            .try_for_each(|id| executor.discussion_changed(&world.root, &id));
        let pending = world.alarm.pending_immediate_count();
        release.send(()).unwrap();
        worker.join().unwrap();
        changes.unwrap();
        assert!(pending < 4, "{pending}");
    });
    executor.close();
    world.close().unwrap();
}

fn burst_id(index: usize) -> DiscussionId {
    DiscussionWorld::discussion_id(u32::try_from(index).unwrap() + 10_000).unwrap()
}

#[test]
fn pending_delayed_checks_past_the_bound_collapse_to_one_root_check() {
    let world = DiscussionWorld::new().unwrap();
    let reads = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(StoreProbe::with_read(world.store.clone(), {
        let reads = reads.clone();
        move |disk, root, id, only| {
            reads.fetch_add(1, Relaxed);
            disk.read(root, id, only)
        }
    }));
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(store),
        ..Default::default()
    });
    for index in 0..=DiscussionReparseExecutor::MAX_PENDING_ONES {
        executor
            .discussion_changed(&world.root, &burst_id(index))
            .unwrap();
    }
    assert_eq!(
        world
            .alarm
            .delays()
            .iter()
            .filter(|&&delay| delay == 50)
            .count(),
        1
    );
    world.alarm.run_all(None);
    assert!(reads.load(Relaxed) < DiscussionReparseExecutor::MAX_PENDING_ONES);
    executor.close();
    world.close().unwrap();
}

#[test]
fn an_id_added_late_waits_for_its_own_delayed_check() {
    let world = DiscussionWorld::new().unwrap();
    let first = DiscussionWorld::discussion_id(1).unwrap();
    let late = DiscussionWorld::discussion_id(902).unwrap();
    let (store, reads) = counting_store(&world);
    let now_nanos = Arc::new(AtomicI64::new(0));
    let executor = delayed_check_executor(&world, store, now_nanos.clone(), 200);
    executor.discussion_changed(&world.root, &first).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    now_nanos.store(100_000_000, Relaxed);
    executor.discussion_changed(&world.root, &late).unwrap();
    world.alarm.run_next(Some(0)).unwrap();

    now_nanos.store(200_000_000, Relaxed);
    world.alarm.run_next(Some(200)).unwrap();
    assert_eq!(reads.lock().unwrap().get(&late), Some(&1));
    now_nanos.store(300_000_000, Relaxed);
    world.alarm.run_next(None).unwrap();
    assert_eq!(reads.lock().unwrap().get(&late), Some(&2));
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_repeat_event_moves_that_ids_delayed_check() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let (store, reads) = counting_store(&world);
    let now_nanos = Arc::new(AtomicI64::new(0));
    let executor = delayed_check_executor(&world, store, now_nanos.clone(), 200);
    executor.discussion_changed(&world.root, &id).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    now_nanos.store(100_000_000, Relaxed);
    executor.discussion_changed(&world.root, &id).unwrap();
    world.alarm.run_next(Some(0)).unwrap();

    now_nanos.store(200_000_000, Relaxed);
    world.alarm.run_next(Some(200)).unwrap();
    assert_eq!(reads.lock().unwrap().get(&id), Some(&2));
    now_nanos.store(300_000_000, Relaxed);
    world.alarm.run_next(None).unwrap();
    assert_eq!(reads.lock().unwrap().get(&id), Some(&3));
    executor.close();
    world.close().unwrap();
}

fn delayed_check_executor(
    world: &DiscussionWorld,
    store: StoreProbe,
    now_nanos: Arc<AtomicI64>,
    check_delay_millis: i64,
) -> Arc<DiscussionReparseExecutor> {
    let mut ports = executor_ports(world, Some(Arc::new(store)), world.alarm.clone());
    ports.check_delay_millis = check_delay_millis;
    // Advance the same deadlines as the live alarm without relying on host wakeup precision.
    ports.nano_time = Box::new(move || now_nanos.load(Relaxed));
    DiscussionReparseExecutor::new(ports)
}

fn executor_ports(
    world: &DiscussionWorld,
    store: Option<Arc<dyn DiscussionStore>>,
    alarm: Arc<dyn Alarm>,
) -> DiscussionReparseExecutorPorts {
    DiscussionReparseExecutorPorts::new(
        Arc::new(world.reparser(store)),
        world.sync.clone(),
        world.availability.clone(),
        alarm,
    )
}

#[test]
fn a_failed_recovery_schedule_can_be_armed_by_a_later_enter() {
    let world = DiscussionWorld::new().unwrap();
    let alarm = Arc::new(FailFirstAlarm::new("fixture scheduling failure"));
    let executor = DiscussionReparseExecutor::new(executor_ports(&world, None, alarm.clone()));
    executor.start();

    world.sync.enter(&world.root, "first failure").unwrap();
    assert!(alarm.queued.delays().is_empty());
    world.sync.enter(&world.root, "second failure").unwrap();
    assert_eq!(alarm.queued.delays(), [1_000]);
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_failed_immediate_schedule_can_be_retried_for_one_id_and_a_root() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "schedule retry\n", None);
    let one_alarm = Arc::new(FailFirstAlarm::new("first id schedule refused"));
    let mut ports = executor_ports(&world, None, one_alarm.clone());
    ports.check_delay_millis = 50;
    let one = DiscussionReparseExecutor::new(ports);
    one.discussion_changed(&world.root, &id).unwrap();
    assert_eq!(one_alarm.queued.pending_immediate_count(), 0);
    one.discussion_changed(&world.root, &id).unwrap();
    assert_eq!(one_alarm.queued.pending_immediate_count(), 1);
    one.close();

    let root_alarm = Arc::new(FailFirstAlarm::new("first root schedule refused"));
    let root = DiscussionReparseExecutor::new(executor_ports(&world, None, root_alarm.clone()));
    root.collection_changed(&world.root).unwrap();
    assert_eq!(root_alarm.queued.pending_immediate_count(), 0);
    root.collection_changed(&world.root).unwrap();
    assert_eq!(root_alarm.queued.pending_immediate_count(), 1);
    root.close();
    world.close().unwrap();
}

#[test]
fn a_recovery_timer_that_fires_during_scheduling_is_re_posted() {
    let world = DiscussionWorld::new().unwrap();
    let alarm = Arc::new(EarlyRecoveryAlarm::default());
    let mut ports = executor_ports(&world, None, alarm.clone());
    ports.recovery_base_millis = 50;
    let executor = DiscussionReparseExecutor::new(ports);
    executor.start();
    world
        .sync
        .enter(&world.root, "recovery schedule race")
        .unwrap();

    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(alarm.queued.delays(), [0]);
    alarm.queued.run_next(Some(0)).unwrap();
    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    executor.close();
    world.close().unwrap();
}

#[derive(Default)]
struct EarlyRecoveryAlarm {
    queued: ManualAlarm,
}

impl Alarm for EarlyRecoveryAlarm {
    fn after(&self, delay: i64, action: AlarmAction) -> Result<(), Box<dyn Error + Send + Sync>> {
        if delay == 50 {
            // The worker must finish before scheduling returns, which requires the executor lock to be free.
            let (finished, completion) = mpsc::channel();
            let worker = thread::spawn(move || {
                action();
                let _ = finished.send(());
            });
            completion
                .recv_timeout(WAIT)
                .expect("early recovery action did not complete");
            worker.join().unwrap();
            Ok(())
        } else {
            self.queued.after(delay, action)
        }
    }
}

#[test]
fn a_recorded_failed_row_does_not_reset_recovery_backoff() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "recovery backoff marker\n", None);
    let full_reads = Arc::new(AtomicUsize::new(0));
    let mut store = StoreProbe::with_read(world.store.clone(), {
        let full_reads = full_reads.clone();
        move |disk, root, id, only| {
            if only.is_none() {
                full_reads.fetch_add(1, Relaxed);
                return Ok(EntriesRead::Failed {
                    cause: "per id read still unavailable".into(),
                });
            }
            disk.read(root, id, only)
        }
    });
    store.visit = Box::new(|_, _, _| {
        Ok(CollectionVisit::Failed {
            cause: "collection still unavailable".into(),
        })
    });
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(Arc::new(store)),
        ..Default::default()
    });
    executor.start();
    world
        .sync
        .enter(&world.root, "initial recovery failure")
        .unwrap();
    world.alarm.run_next(Some(50)).unwrap();

    executor.discussion_changed(&world.root, &id).unwrap();
    world.alarm.run_next(Some(50)).unwrap();
    assert_eq!(full_reads.load(Relaxed), 2);
    assert_eq!(row(&world, &id).state, "failed");
    world.alarm.run_next(Some(100)).unwrap();

    assert_eq!(world.alarm.delays().last(), Some(&200));
    executor.close();
    world.close().unwrap();
}

#[test]
fn folder_events_schedule_delayed_checks_for_each_discussion_id() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let other = DiscussionWorld::discussion_id(903).unwrap();
    fs::create_dir_all(directory(&world, &id)).unwrap();
    fs::create_dir_all(directory(&world, &other)).unwrap();
    let visits = Arc::new(AtomicUsize::new(0));
    let (mut store, reads) = counting_store(&world);
    store.visit = Box::new({
        let visits = visits.clone();
        move |disk, root, visitor| {
            visits.fetch_add(1, Relaxed);
            disk.visit(root, visitor)
        }
    });
    let now_nanos = Arc::new(AtomicI64::new(0));
    let executor = delayed_check_executor(&world, store, now_nanos.clone(), 50);
    executor.discussion_changed(&world.root, &id).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    now_nanos.store(25_000_000, Relaxed);
    executor.discussion_changed(&world.root, &id).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    now_nanos.store(50_000_000, Relaxed);
    executor.discussion_changed(&world.root, &other).unwrap();
    world.alarm.run_next(Some(0)).unwrap();

    world.alarm.run_next(Some(50)).unwrap();
    now_nanos.store(75_000_000, Relaxed);
    world.alarm.run_next(Some(25)).unwrap();
    now_nanos.store(100_000_000, Relaxed);
    world.alarm.run_next(Some(25)).unwrap();
    assert!(world.alarm.run_next(None).is_err());

    assert_eq!(
        *reads.lock().unwrap(),
        IndexMap::from([(id, 3), (other, 2)])
    );
    assert_eq!(visits.load(Relaxed), 0);
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_comment_created_and_deleted_within_one_directory_timestamp_tick_is_corrected_by_the_next_rescan()
 {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world, "surviving comment\n", None);
    let path = directory(&world, &id);
    let written = add_comment(&world, &id, "transient comment\n", None);
    let DiscussionWriteOutcome::Done {
        comment_id: Some(comment_id),
        ..
    } = written
    else {
        panic!("expected a new comment, got {written:?}");
    };
    let transient = path.join(EntryName::Comment(Comment { id: comment_id }).file_name());
    let bytes = fs::read(&transient).unwrap();
    fs::remove_file(&transient).unwrap();

    let now = SystemTime::now();
    age_entries_for_stable_stamp(&world, &id, now);
    let initial = world.reparse_changed(&id).unwrap();
    assert!(matches!(initial, ReparseOutcome::Applied { state, .. } if state == "ok"));
    let saved = row(&world, &id);
    assert_eq!(saved.comment_count, 1);
    assert_eq!(saved.stamp, world.store.stamp(&world.root, &id).unwrap());
    assert!(saved.stamp.is_some());

    let aged = now - Duration::from_secs(10);
    let coarse = SystemTime::now() - Duration::from_millis(500);
    set_modified(&path, coarse).unwrap();
    let before_read_stamp = world.store.stamp(&world.root, &id).unwrap().unwrap();
    assert!(before_read_stamp.racy);

    let inject = Arc::new(AtomicBool::new(true));
    let store = StoreProbe::with_read(world.store.clone(), {
        let inject = inject.clone();
        let target = id.clone();
        let target_root = world.root.clone();
        move |disk, root, id, only| {
            if root == &target_root
                && id == &target
                && only.is_none()
                && inject.swap(false, Relaxed)
            {
                // Hold the directory mtime constant to model a create and delete in one clock tick.
                write_file(&transient, &bytes);
                set_modified(&transient, aged).map_err(RootStoreError::Io)?;
                set_modified(&path, coarse).map_err(RootStoreError::Io)?;
                let read = disk.read(root, id, only);
                fs::remove_file(&transient).map_err(RootStoreError::Io)?;
                set_modified(&path, coarse).map_err(RootStoreError::Io)?;
                return read;
            }
            disk.read(root, id, only)
        }
    });
    let reparser = world.reparser(Some(Arc::new(store)));
    assert_eq!(
        reparser.reparse_one(&world.root, &id).unwrap(),
        ReparseOutcome::Applied {
            state: "ok".into(),
            stamp: Some(before_read_stamp.clone()),
        }
    );
    assert_eq!(
        world.store.stamp(&world.root, &id).unwrap(),
        Some(before_read_stamp)
    );
    let saved = row(&world, &id);
    assert_eq!(saved.comment_count, 2);
    assert!(saved.stamp.is_none());

    assert_eq!(
        reparser.reparse_root(&world.root, false).unwrap(),
        ReparseRootResult::Complete { applied: true }
    );
    assert_eq!(row(&world, &id).comment_count, 1);
    assert!(!inject.load(Relaxed));
    world.close().unwrap();
}

#[test]
fn a_failed_recovery_retries_with_backoff_then_clears() {
    let world = DiscussionWorld::new().unwrap();
    fs::create_dir_all(collection(&world.root_path)).unwrap();
    let mut store = StoreProbe::with_read(world.store.clone(), LocalDiscussionStore::read);
    let visits = AtomicUsize::new(0);
    store.visit = Box::new(move |disk, root, visitor| {
        if visits.fetch_add(1, Relaxed) < 2 {
            return Ok(CollectionVisit::Failed {
                cause: "temporary".into(),
            });
        }
        disk.visit(root, visitor)
    });
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(Arc::new(store)),
        ..Default::default()
    });
    executor.start();
    world.sync.enter(&world.root, "test failure").unwrap();

    for _ in 0..3 {
        world.alarm.run_next(None).unwrap();
    }

    assert_eq!(world.alarm.delays(), [50, 100, 200]);
    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    executor.close();
    world.close().unwrap();
}

#[test]
fn an_enter_after_a_successful_clear_is_never_lost() {
    let world = DiscussionWorld::new().unwrap();
    let after_calls = Arc::new(AtomicUsize::new(0));
    let executor = world.executor(DiscussionExecutorOptions {
        after_clear: Box::new({
            let after_calls = after_calls.clone();
            let sync = world.sync.clone();
            move |root| {
                if after_calls.fetch_add(1, Relaxed) == 0 {
                    sync.enter(root, "arrived after clear").unwrap();
                }
            }
        }),
        ..Default::default()
    });
    executor.start();
    world.sync.enter(&world.root, "test failure").unwrap();

    world.alarm.run_next(None).unwrap();
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    world.alarm.run_next(None).unwrap();

    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(after_calls.load(Relaxed), 2);
    executor.close();
    world.close().unwrap();
}

#[test]
fn after_recovery_clears_then_becomes_unsynced_the_next_delay_is_the_base_delay() {
    let world = DiscussionWorld::new().unwrap();
    let first_clear = AtomicBool::new(true);
    let executor = world.executor(DiscussionExecutorOptions {
        after_clear: Box::new({
            let sync = world.sync.clone();
            move |root| {
                if first_clear.swap(false, Relaxed) {
                    sync.enter(root, "comment write remains failing").unwrap();
                }
            }
        }),
        ..Default::default()
    });
    executor.start();
    world.sync.enter(&world.root, "test failure").unwrap();

    world.alarm.run_next(None).unwrap();

    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(world.alarm.delays(), [50, 50]);
    executor.close();
    world.close().unwrap();
}

#[test]
fn after_clear_is_skipped_when_a_newer_generation_prevents_clear() {
    let world = DiscussionWorld::new().unwrap();
    let after_calls = Arc::new(AtomicUsize::new(0));
    let executor = world.executor(DiscussionExecutorOptions {
        before_clear: Box::new({
            let sync = world.sync.clone();
            move |root| sync.enter(root, "newer recovery generation").unwrap()
        }),
        after_clear: Box::new({
            let after_calls = after_calls.clone();
            move |_| {
                after_calls.fetch_add(1, Relaxed);
            }
        }),
        ..Default::default()
    });
    executor.start();
    world.sync.enter(&world.root, "initial failure").unwrap();

    world.alarm.run_next(None).unwrap();

    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(after_calls.load(Relaxed), 0);
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_run_that_finds_the_root_already_synced_resets_the_backoff() {
    let world = DiscussionWorld::new().unwrap();
    let executor =
        DiscussionReparseExecutor::new(executor_ports(&world, None, world.alarm.clone()));
    executor.start();
    world.sync.enter(&world.root, "test failure").unwrap();
    let cleared = world
        .observed_rows()
        .writing(|_| Ok::<_, DiscussionPersistenceFailure>(world.sync.clear_if(&world.root, 1)))
        .unwrap()
        .unwrap();
    assert!(cleared);

    world.alarm.run_next(None).unwrap();
    assert_eq!(
        world.sync.current(&world.root).unwrap(),
        RootSync::Synced { generation: 1 }
    );
    world.sync.enter(&world.root, "new failure").unwrap();

    assert_eq!(world.alarm.delays(), [1_000, 1_000]);
    executor.close();
    world.close().unwrap();
}

#[test]
fn an_apply_during_a_root_rescan_resets_the_backoff() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    fs::create_dir_all(directory(&world, &id)).unwrap();
    let mut store = StoreProbe::with_read(world.store.clone(), LocalDiscussionStore::read);
    store.visit = fail_first_and_third_visits(Box::new(LocalDiscussionStore::visit));
    assert_rescan_recovery_backoff(world, &id, store, "incomplete", 100);
}

#[test]
fn a_failed_row_found_during_the_root_visit_keeps_recovery_backoff() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    fs::create_dir_all(directory(&world, &id)).unwrap();
    let mut store = StoreProbe::with_read(world.store.clone(), {
        let target = id.clone();
        move |disk, root, id, only| {
            if id == &target && only.is_none() {
                return Ok(EntriesRead::Failed {
                    cause: "discussion read failed".into(),
                });
            }
            disk.read(root, id, only)
        }
    });
    store.visit = fail_first_and_third_visits(Box::new(LocalDiscussionStore::visit));
    assert_rescan_recovery_backoff(world, &id, store, "failed", 200);
}

#[test]
fn a_failed_row_found_in_the_saved_row_pass_keeps_recovery_backoff() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    fs::create_dir_all(directory(&world, &id)).unwrap();
    seed_row(&world, &id, "guide/failed-root-row.md", None);
    let mut store = StoreProbe::with_read(world.store.clone(), {
        let target = id.clone();
        move |disk, root, id, only| {
            if id == &target {
                return Ok(EntriesRead::Failed {
                    cause: "discussion read failed".into(),
                });
            }
            disk.read(root, id, only)
        }
    });
    // Withhold the id from the visit so only the saved-row pass can discover it.
    store.visit = fail_first_and_third_visits(Box::new(|_, _, _| {
        Ok(CollectionVisit::Visited { count: 0 })
    }));
    assert_rescan_recovery_backoff(world, &id, store, "failed", 200);
}

fn fail_first_and_third_visits(visit: Box<VisitProbe>) -> Box<VisitProbe> {
    let visits = AtomicUsize::new(0);
    Box::new(move |disk, root, visitor| {
        if matches!(visits.fetch_add(1, Relaxed), 0 | 2) {
            return Ok(CollectionVisit::Failed {
                cause: "temporary".into(),
            });
        }
        visit(disk, root, visitor)
    })
}

fn assert_rescan_recovery_backoff(
    world: DiscussionWorld,
    id: &DiscussionId,
    store: StoreProbe,
    expected_state: &str,
    expected_delay: i64,
) {
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(Arc::new(store)),
        ..Default::default()
    });
    executor.start();
    world.sync.enter(&world.root, "test failure").unwrap();
    world.alarm.run_next(Some(50)).unwrap();

    executor.collection_changed(&world.root).unwrap();
    world.alarm.run_all(Some(0));
    assert_eq!(row(&world, id).state, expected_state);
    world.alarm.run_next(Some(100)).unwrap();

    assert_eq!(world.alarm.delays().last(), Some(&expected_delay));
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_sticky_unavailable_root_is_not_polled() {
    let world = DiscussionWorld::new().unwrap();
    world
        .availability
        .mark_unavailable(&world.root, UnavailableCause::Vanished);
    let executor =
        DiscussionReparseExecutor::new(executor_ports(&world, None, world.alarm.clone()));
    executor.start();
    world.sync.enter(&world.root, "root lost").unwrap();

    assert!(world.alarm.delays().is_empty());
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    executor.close();
    world.close().unwrap();
}

struct FailFirstAlarm {
    failure: Mutex<Option<&'static str>>,
    queued: ManualAlarm,
}

impl FailFirstAlarm {
    fn new(failure: &'static str) -> Self {
        Self {
            failure: Mutex::new(Some(failure)),
            queued: ManualAlarm::default(),
        }
    }
}

impl Alarm for FailFirstAlarm {
    fn after(&self, delay: i64, action: AlarmAction) -> Result<(), Box<dyn Error + Send + Sync>> {
        if let Some(failure) = self.failure.lock().unwrap().take() {
            return Err(io::Error::other(failure).into());
        }
        self.queued.after(delay, action)
    }
}

type ReadProbe = dyn Fn(
        &LocalDiscussionStore,
        &RootName,
        &DiscussionId,
        Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError>
    + Send
    + Sync;

type StampProbe = dyn Fn(&LocalDiscussionStore, &RootName, &DiscussionId) -> Result<Option<Stamp>, RootStoreError>
    + Send
    + Sync;

type VisitProbe = dyn Fn(
        &LocalDiscussionStore,
        &RootName,
        &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError>
    + Send
    + Sync;

struct StoreProbe {
    disk: Arc<LocalDiscussionStore>,
    visit: Box<VisitProbe>,
    read: Box<ReadProbe>,
    stamp: Box<StampProbe>,
}

impl StoreProbe {
    fn with_read(
        disk: Arc<LocalDiscussionStore>,
        read: impl Fn(
            &LocalDiscussionStore,
            &RootName,
            &DiscussionId,
            Option<&IndexSet<EntryName>>,
        ) -> Result<EntriesRead, RootStoreError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            disk,
            visit: Box::new(LocalDiscussionStore::visit),
            read: Box::new(read),
            stamp: Box::new(LocalDiscussionStore::stamp),
        }
    }
}

impl DiscussionStore for StoreProbe {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        (self.visit)(&self.disk, root, visitor)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        (self.stamp)(&self.disk, root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.disk.sweep_boot_residue(root, now, min_age)
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.disk.tombstone_bytes(root, tombstone)
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        (self.read)(&self.disk, root, id, only)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        self.disk.list_entries(root, id)
    }

    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        self.disk.read_known_entry(root, id, name)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        self.disk.create_files(root, id, puts)
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.disk.replace(root, entry, version, bytes)
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        self.disk.purge(root, entry, version)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.disk.restore(root, tombstone)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.disk.discard(root, tombstone)
    }
}

type ReadCounts = Arc<Mutex<IndexMap<DiscussionId, usize>>>;

fn counting_store(world: &DiscussionWorld) -> (StoreProbe, ReadCounts) {
    let counts: ReadCounts = Arc::default();
    let store = StoreProbe::with_read(world.store.clone(), {
        let counts = counts.clone();
        move |disk, root, id, only| {
            if only.is_none() {
                *counts.lock().unwrap().entry(id.clone()).or_default() += 1;
            }
            disk.read(root, id, only)
        }
    });
    (store, counts)
}

struct AfterWrite {
    delegate: Arc<dyn DiscussionRows>,
    hook: Box<dyn Fn() + Send + Sync>,
}

impl DiscussionRows for AfterWrite {
    fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
        self.delegate.write(body)?;
        (self.hook)();
        Ok(())
    }

    fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
        self.delegate.try_write(body)
    }

    fn page_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionPersistenceFailure> {
        self.delegate.page_count(root, page_id)
    }

    fn row(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<DiscussionRow>, RowReadError> {
        self.delegate.row(root, id)
    }

    fn entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<Option<EntryRow>, RowReadError> {
        self.delegate.entry(root, id, name)
    }

    fn on_page_raw(
        &self,
        root: &RootName,
        page_id: PageId,
        path: &TreePath,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.delegate.on_page_raw(root, page_id, path, after, limit)
    }

    fn ids(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionId>, RowReadError> {
        self.delegate.ids(root, after, limit)
    }

    fn rows_after(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.delegate.rows_after(root, after, limit)
    }

    fn cached(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
        self.delegate.cached(root, id)
    }
}

struct CommitHook(Box<dyn Fn() -> Result<CommitOutcome, HistoryError> + Send + Sync>);

impl CommitHook {
    fn new(
        hook: impl Fn() -> Result<CommitOutcome, HistoryError> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self(Box::new(hook)))
    }
}

fn committed() -> CommitOutcome {
    CommitOutcome::Committed {
        sha: None,
        commit: None,
    }
}

impl HistoryProvider for CommitHook {
    fn enabled(&self) -> bool {
        NoOpHistoryProvider.enabled()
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
        _: &[HistoryChange],
        _: &str,
        _: &CommitIdentity,
        _: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        self.0()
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
