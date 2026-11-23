pub mod support;

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use plainbase_domain::discussion::{
    ApplicableUpdate, COLLECTION_DIR, Comment, CommentRecord, DiscussionCodec, DiscussionId,
    DiscussionPersistenceFailure, DiscussionRead, DiscussionRows, EntryName, FrontmatterExtras,
    RESERVED_COLLECTION_ROOT, RowUpdate, Stamp,
};
use plainbase_domain::root::UnavailableCause;
use plainbase_domain::service::{
    Alarm, CitationFactory, DetailPage, DiscussionAction, DiscussionReads, DiscussionWriteOutcome,
    ReliedOn, ReparseOutcome, RootSync,
};
use plainbase_fs::{LocalDiscussionStore, close_file};
use plainbase_testkit::{
    DiscussionExecutorOptions, DiscussionWorld, DiscussionWorldOptions, DiscussionWorldWriteError,
    ManualAlarm,
};
use support::discussion_grant_for_tests;
use time::OffsetDateTime;

fn discussion_path(world: &DiscussionWorld, id: &DiscussionId) -> PathBuf {
    world
        .root_path
        .join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR)
        .join(id.value())
}

fn start(world: &DiscussionWorld) -> DiscussionId {
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Start,
        ReliedOn::default(),
    );
    world.start_discussion(&grant, None, None).unwrap()
}

#[test]
fn direct_reparse_publishes_an_external_comment_to_the_real_rows() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world);
    let before = world.rows.row(&world.root, &id).unwrap().unwrap();
    assert_eq!(before.comment_count, 1);
    world.row_observer.clear();

    let external = DiscussionWorld::comment_id(501).unwrap();
    let name = EntryName::Comment(Comment {
        id: external.clone(),
    });
    let bytes = DiscussionCodec::encode_comment(&CommentRecord {
        id: external,
        discussion_id: id.clone(),
        author: world.actor.clone(),
        created: OffsetDateTime::from_unix_timestamp(1_790_416_801).unwrap(),
        edited_at: None,
        retraction: None,
        body: "Added directly on disk.\n".to_owned(),
        extras: FrontmatterExtras::NONE,
    })
    .unwrap();
    let mut file = File::create(discussion_path(&world, &id).join(name.file_name())).unwrap();
    file.write_all(&bytes).unwrap();
    close_file(file).unwrap();
    assert!(world.rows.entry(&world.root, &id, &name).unwrap().is_none());

    let outcome = world.reparse_changed(&id).unwrap();

    let row = world.rows.row(&world.root, &id).unwrap().unwrap();
    assert_eq!(
        row.comment_count, 2,
        "direct reparse must publish the new comment"
    );
    assert!(world.rows.entry(&world.root, &id, &name).unwrap().is_some());
    let ReparseOutcome::Applied { state, stamp } = outcome else {
        panic!("disk reparse failed: {outcome:?}");
    };
    assert_eq!(state, "ok");
    // Fresh files can yield a racy stamp, which the observer sees and SQLite deliberately omits.
    assert_eq!(
        row.stamp.as_ref(),
        stamp.as_ref().filter(|stamp| !stamp.racy)
    );
    let applies = world.row_observer.applies();
    assert_eq!(applies.len(), 1);
    assert_eq!(applies[0].id, id);
    assert_eq!(applies[0].update.state(), Some("ok"));
    assert_eq!(applies[0].stamp, stamp);
    world.close().unwrap();
}

#[test]
fn reparser_shares_the_full_read_permit_only_for_the_world_store() {
    let world = DiscussionWorld::new().unwrap();
    let owners = Arc::strong_count(&world.full_reads);

    let default = world.reparser(None);
    assert_eq!(
        Arc::strong_count(&world.full_reads),
        owners + 1,
        "the default reparser must share the world's full-read permit"
    );
    let same_store = world.reparser(Some(world.store.clone()));
    assert_eq!(
        Arc::strong_count(&world.full_reads),
        owners + 2,
        "an explicit reference to the world's store must share its full-read permit"
    );

    let alternate = LocalDiscussionStore::new(IndexMap::from([(
        world.root.clone(),
        world.root_path.clone(),
    )]))
    .unwrap();
    let different_store = world.reparser(Some(Arc::new(alternate)));
    assert_eq!(
        Arc::strong_count(&world.full_reads),
        owners + 2,
        "a different store instance must use its own full-read permit"
    );

    drop((default, same_store, different_store));
    world.close().unwrap();
}

#[test]
fn writer_uses_fixed_page_bytes_ids_clock_and_real_store_hooks() {
    let reads = Arc::new(Mutex::new(Vec::new()));
    let scans = Arc::new(Mutex::new(Vec::new()));
    let read_events = reads.clone();
    let scan_events = scans.clone();
    let mut page_bytes = b"# Another revision\n".to_vec();
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        page_bytes: page_bytes.clone(),
        read_entry_bytes: Some(Box::new(move |path, cap| {
            read_events.lock().unwrap().push((path.to_owned(), cap));
            let mut bytes = Vec::new();
            File::open(path)?.take(cap as u64).read_to_end(&mut bytes)?;
            Ok(bytes)
        })),
        on_entry_name_scanned: Some(Box::new(move |name| {
            scan_events.lock().unwrap().push(name.clone());
            Ok(())
        })),
    })
    .unwrap();
    page_bytes.clear();
    let id = start(&world);
    assert_eq!(id, DiscussionWorld::discussion_id(1).unwrap());
    assert!(
        world.row_observer.applies().iter().any(|apply| {
            apply.root == world.root && apply.id == id && apply.update.state() == Some("ok")
        }),
        "the writer's start publish must reach the row observer"
    );
    let first = EntryName::Comment(Comment {
        id: DiscussionWorld::comment_id(101).unwrap(),
    });
    assert!(
        discussion_path(&world, &id)
            .join(first.file_name())
            .is_file()
    );
    let initial = world.rows.row(&world.root, &id).unwrap().unwrap();
    assert_eq!(initial.page_id, Some(world.page.page_id));
    assert_eq!(initial.created, Some(1_790_416_800_000));
    let detail = world
        .reads
        .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
        .unwrap();
    let DetailPage::Content(content) = detail else {
        panic!("the newly started discussion has no detail");
    };
    let DiscussionRead::Ok { files } = content.read else {
        panic!("the newly started discussion is unreadable");
    };
    assert_eq!(
        files.marker.value.fields().anchor.content_hash(),
        CitationFactory.content_hash(b"# Another revision\n")
    );

    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Comment,
        ReliedOn::default(),
    );
    let outcome = world
        .add_comment(&grant, &id, "A second comment.\n", None)
        .unwrap();
    assert_eq!(
        outcome,
        DiscussionWriteOutcome::Done {
            id: id.clone(),
            comment_id: Some(DiscussionWorld::comment_id(102).unwrap()),
            commit: None,
        }
    );
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Start,
        ReliedOn::default(),
    );
    assert!(matches!(
        world.add_comment(&grant, &id, "Wrong grant.\n", None),
        Err(DiscussionWorldWriteError::GrantMismatch)
    ));
    let other = world
        .start_discussion_on(
            &grant,
            &world.other_page,
            &world.other_page_anchor,
            "Other page.\n",
            None,
        )
        .unwrap();
    assert_eq!(other, DiscussionWorld::discussion_id(2).unwrap());
    assert_eq!(
        world
            .rows
            .row(&world.root, &other)
            .unwrap()
            .unwrap()
            .page_id,
        Some(world.other_page.page_id)
    );
    assert!(scans.lock().unwrap().contains(&first));
    assert!(reads.lock().unwrap().contains(&(
        discussion_path(&world, &id).join(first.file_name()),
        first.cap() + 1
    )));
    world
        .availability
        .mark_unavailable(&world.root, UnavailableCause::Vanished);
    assert_eq!(
        world.availability.current().unavailable()[&world.root]
            .since
            .unix_timestamp(),
        1_790_416_800
    );
    world.close().unwrap();
}

#[test]
fn row_observer_records_only_successful_blocking_and_try_applies() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(77).unwrap();
    let update = RowUpdate::Failed {
        reason: "fixture control".to_owned(),
    };
    let stamp = Stamp {
        value: "racy control".to_owned(),
        racy: true,
    };
    let apply = |writer: &mut dyn plainbase_domain::discussion::DiscussionRowWriter| {
        assert!(world.db.is_write_locked_by_current_thread());
        writer.apply(
            &world.root,
            &id,
            ApplicableUpdate::try_from(&update).unwrap(),
            Some(&stamp),
            true,
        )
    };
    let rows = world.observed_rows();
    rows.writing(apply).unwrap();
    assert_eq!(rows.try_writing(apply).unwrap(), Some(()));
    let events = world.row_observer.applies();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], events[1]);
    assert_eq!(events[0].root, world.root);
    assert_eq!(events[0].update, update);
    assert_eq!(events[0].stamp, Some(stamp.clone()));
    assert!(events[0].drop_match);
    assert!(rows.row(&world.root, &id).unwrap().unwrap().stamp.is_none());

    world.row_observer.clear();
    // Keep the real writer busy while a different thread attempts the nonblocking path.
    std::thread::scope(|scope| {
        let (send, receive) = std::sync::mpsc::channel();
        let result = world.db.writing(|_| {
            scope.spawn(move || {
                let _ = send.send(rows.try_writing(apply));
            });
            Ok::<_, DiscussionPersistenceFailure>(receive.recv_timeout(Duration::from_secs(5)))
        });
        assert_eq!(result.unwrap().unwrap().unwrap(), None);
    });
    assert!(world.row_observer.applies().is_empty());

    world
        .db
        .writing(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER refuse_failed_update BEFORE UPDATE ON discussion
            BEGIN SELECT RAISE(ABORT, 'fixture refusal'); END;",
            )
            .map_err(DiscussionPersistenceFailure::new)
        })
        .unwrap();
    assert!(rows.writing(apply).is_err());
    assert!(rows.try_writing(apply).is_err());
    assert!(world.row_observer.applies().is_empty());
    world.close().unwrap();
}

#[test]
fn executor_drives_its_override_store_and_recovery_hooks_with_manual_time() {
    let world = DiscussionWorld::new().unwrap();
    let id = start(&world);
    let scanned = Arc::new(Mutex::new(Vec::new()));
    let names = scanned.clone();
    let alternate = LocalDiscussionStore::new(IndexMap::from([(
        world.root.clone(),
        world.root_path.clone(),
    )]))
    .unwrap()
    .with_on_entry_name_scanned(move |name| {
        names.lock().unwrap().push(name.clone());
        Ok(())
    });
    let clear = Arc::new(Mutex::new(Vec::new()));
    let before = clear.clone();
    let after = clear.clone();
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(Arc::new(alternate)),
        recovery_base_millis: 70,
        before_clear: Box::new(move |root| before.lock().unwrap().push((root.clone(), "before"))),
        after_clear: Box::new(move |root| after.lock().unwrap().push((root.clone(), "after"))),
    });
    executor.start();
    executor.discussion_changed(&world.root, &id).unwrap();
    assert_eq!(world.alarm.delays(), vec![0, 50]);
    assert_eq!(world.alarm.pending_immediate_count(), 1);
    world.alarm.run_next(Some(0)).unwrap();
    world.alarm.run_next(Some(50)).unwrap();
    assert!(scanned.lock().unwrap().contains(&EntryName::Marker));
    assert_eq!(
        world.alarm.run_next(None).unwrap_err().to_string(),
        "no scheduled task for delay null"
    );

    world.sync.enter(&world.root, "fixture recovery").unwrap();
    assert_eq!(world.alarm.delays(), vec![0, 50, 70]);
    world.alarm.run_all(Some(70));
    assert!(matches!(
        world.sync.current(&world.root).unwrap(),
        RootSync::Synced { .. }
    ));
    assert_eq!(
        *clear.lock().unwrap(),
        vec![
            (world.root.clone(), "before"),
            (world.root.clone(), "after")
        ]
    );
    world.close().unwrap();
}

#[test]
fn manual_alarm_keeps_order_and_allows_a_callback_to_rearm() {
    let alarm = Arc::new(ManualAlarm::default());
    let events = Arc::new(Mutex::new(Vec::new()));
    let outer = events.clone();
    let rearm = alarm.clone();
    alarm
        .after(
            5,
            Box::new(move || {
                outer.lock().unwrap().push(1);
                rearm
                    .after(5, Box::new(move || outer.lock().unwrap().push(3)))
                    .unwrap();
            }),
        )
        .unwrap();
    let middle = events.clone();
    alarm
        .after(0, Box::new(move || middle.lock().unwrap().push(2)))
        .unwrap();
    assert_eq!(
        alarm.run_next(Some(9)).unwrap_err().to_string(),
        "no scheduled task for delay 9"
    );
    alarm.run_next(None).unwrap();
    alarm.run_all(Some(0));
    alarm.run_all(None);
    assert_eq!(*events.lock().unwrap(), vec![1, 2, 3]);
    assert_eq!(alarm.delays(), vec![5, 0, 5]);
}

#[test]
fn teardown_closes_the_database_and_clears_queued_work_before_removing_the_tree() {
    let world = DiscussionWorld::new().unwrap();
    let other_world = DiscussionWorld::new().unwrap();
    let id = start(&world);
    let base = world.base().to_owned();
    let other_base = other_world.base().to_owned();
    let db_path = world.database_path.clone();
    assert_ne!(base, other_base);
    assert!(db_path.is_file());
    let rows = world.rows.clone();
    let alarm = world.alarm.clone();
    let executor = world.executor(DiscussionExecutorOptions::default());
    executor.discussion_changed(&world.root, &id).unwrap();
    let root = world.root.clone();
    assert_eq!(alarm.pending_immediate_count(), 1);

    world.close().unwrap();

    assert!(rows.row(&root, &id).is_err());
    assert_eq!(alarm.pending_immediate_count(), 0);
    executor.discussion_changed(&root, &id).unwrap();
    assert_eq!(alarm.delays(), vec![0, 50]);
    assert!(!base.exists());
    assert!(fs::metadata(&other_base).unwrap().is_dir());
    let other_rows = other_world.rows.clone();
    drop(other_world);
    assert!(other_rows.row(&root, &id).is_err());
    assert!(!other_base.exists());
}
