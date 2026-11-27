//! Port of `server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionReadsTest.kt` and
//! `server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionReadPermitLifetimeTest.kt`.
//! Also ports `server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionHeapProbeTest.kt`.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{ContentPathPolicy, TreePath};
use plainbase_domain::discussion::{
    Anchor, AnchorSelection, ApplicableUpdate, BootTombstone, COLLECTION_DIR, CachedMatch,
    CollectionVisit, Comment, CommentId, CommentRecord, Decoded, DiscussionCodec, DiscussionId,
    DiscussionIndex, DiscussionPersistenceFailure, DiscussionRead, DiscussionReadUnreadable,
    DiscussionRecord, DiscussionRecordFields, DiscussionRow, DiscussionRowData, DiscussionRows,
    DiscussionStatus, DiscussionStore, EntriesRead, Entry as HeadingPathEntry, EntryListing,
    EntryName, EntryPath, EntryPut, EntryRow, EntryVersion, FrontmatterExtras, HeadingPath,
    MAX_COMMENT_BYTES, MAX_COMMENT_ENTRIES, MAX_MARKER_BYTES, PageBytes, Quote, QuoteCapture,
    QuoteCaptureFields, RESERVED_COLLECTION_ROOT, Retraction, RowReadError, RowUpdate,
    RowWriterBody, Stamp, StoreWrite, Tombstone, UnreadableReason, Upsert,
};
use plainbase_domain::page::{Frontmatter, Heading, IndexedPage, PageId, PageIndex, RootSection};
use plainbase_domain::principal::discussion_grant_for_tests;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{
    AbsenceClassifier, AnchorMatches, AnchorPrecompute, AnchorPrecomputePorts, CitationFactory,
    Content, DetailPage, DiscussionAction, DiscussionFacts, DiscussionFullReads, DiscussionReads,
    DiscussionReparser, DiscussionWriteOutcome, PagedDiscussionSummaries, ReliedOn, ReparseOutcome,
    RootStoreError, ServiceError,
};
use plainbase_fs::{LocalContentStore, LocalDiscussionStore, close_file};
use plainbase_store::discussion::JdbcDiscussionRows;
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use plainbase_testkit::{DiscussionWorld, DiscussionWorldOptions};
use rusqlite::Connection;
use time::{Date, Month, OffsetDateTime};

#[test]
fn a_detail_read_waits_while_the_reparser_holds_raw_entries_through_its_final_stamp() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    let (stamp_reached, reached) = mpsc::channel();
    let (release, release_stamp) = mpsc::channel();
    let (listing_entered, entered) = mpsc::channel();
    let stamp_calls = AtomicUsize::new(0);
    let release_stamp = Mutex::new(release_stamp);
    let mut store = StoreProbe::new(&world);
    store.before_stamp = Some(Box::new(move || {
        if stamp_calls.fetch_add(1, Ordering::Relaxed) == 1 {
            stamp_reached.send(()).unwrap();
            release_stamp
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
    }));
    store.listing_entered = Some(listing_entered);
    let store = Arc::new(store);
    let permits = Arc::new(DiscussionFullReads::new(store.clone()));
    let reparser = DiscussionReparser::new(
        IndexSet::from([world.root.clone()]),
        world.rows.clone(),
        store.clone(),
        permits.clone(),
    );
    let reads = reads_with(&world, world.rows.clone(), store.clone(), permits);

    thread::scope(|scope| {
        // Dropping this sender also unblocks the stamp if an assertion fails before release.
        let release = release;
        let reparse = scope.spawn(|| reparser.reparse_one(&world.root, &id));
        reached.recv_timeout(Duration::from_secs(5)).unwrap();
        let (request_started, requested) = mpsc::channel();
        let (root, id, reads) = (&world.root, &id, &reads);
        let detail = scope.spawn(move || {
            request_started.send(()).unwrap();
            reads.detail(root, id, None, DiscussionReads::DETAIL_LIMIT)
        });
        requested.recv_timeout(Duration::from_secs(5)).unwrap();
        let entered_while_held = entered.recv_timeout(Duration::from_millis(200));
        let listings_while_held = store.listings.load(Ordering::Relaxed);
        release.send(()).unwrap();

        assert_eq!(
            entered_while_held,
            Err(RecvTimeoutError::Timeout),
            "detail reached the store while the reparser was still stamping"
        );
        assert_eq!(listings_while_held, 0);
        assert!(matches!(
            reparse.join().unwrap().unwrap(),
            ReparseOutcome::Applied { state, .. } if state == "ok"
        ));
        content(detail.join().unwrap().unwrap());
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    world.close().unwrap();
}

#[test]
fn a_ninth_narrowed_facts_read_waits_until_a_raw_marker_is_consumed() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    world.sync.enter(&world.root, "read from files").unwrap();
    let (entered, entries) = mpsc::channel();
    let mut store = StoreProbe::new(&world);
    store.after_marker_read = Some(Box::new(move |call| {
        let (release, released) = mpsc::channel();
        entered.send(release).unwrap();
        if call <= 8 {
            released.recv_timeout(Duration::from_secs(10)).unwrap();
        }
    }));
    let store = Arc::new(store);
    let reads = probed_reads(&world, &store);
    let start = Barrier::new(9);
    let (requesting, requested) = mpsc::channel();

    thread::scope(|scope| {
        let (root, id, reads, start) = (&world.root, &id, &reads, &start);
        let tasks: Vec<_> = (0..9)
            .map(|_| {
                let requesting = requesting.clone();
                scope.spawn(move || {
                    start.wait();
                    requesting.send(()).unwrap();
                    reads.facts(root, id, None)
                })
            })
            .collect();
        for _ in 0..9 {
            requested.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        let held: Vec<_> = (0..8)
            .map(|_| entries.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();
        let ninth_while_held = entries.recv_timeout(Duration::from_millis(200));
        let calls_while_held = store.reads.load(Ordering::Relaxed);
        for release in held {
            release.send(()).unwrap();
        }

        assert!(matches!(ninth_while_held, Err(RecvTimeoutError::Timeout)));
        assert_eq!(calls_while_held, 8);
        for task in tasks {
            assert!(matches!(
                task.join().unwrap().unwrap(),
                DiscussionFacts::Known { state, .. } if state == "ok"
            ));
        }
        assert_eq!(store.reads.load(Ordering::Relaxed), 9);
    });
    world.close().unwrap();
}

#[test]
fn indexed_incomplete_detail_uses_current_files_names_and_count() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    seed_rows(&world, [id.clone()], "incomplete");
    let folder = discussion_folder(&world, &id);
    let marker = folder.join(EntryName::Marker.file_name());
    let detail = || {
        world
            .reads
            .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
            .unwrap()
    };

    let healed = content(detail());
    assert!(matches!(healed.read, DiscussionRead::Ok { .. }));
    assert_eq!(healed.summary.comment_count, 1);

    fs::remove_file(&marker).unwrap();
    let missing_marker = content(detail());
    assert!(matches!(
        missing_marker.read,
        DiscussionRead::Incomplete { .. }
    ));
    assert_eq!(missing_marker.summary.comment_count, 1);

    symlink(folder.join("absent.md"), marker).unwrap();
    assert!(matches!(
        content(detail()).read,
        DiscussionRead::Unreadable(value) if value.reason == UnreadableReason::Symlink
    ));

    fs::remove_dir_all(folder).unwrap();
    assert_eq!(detail(), DetailPage::Absent);
    world.close().unwrap();
}

#[test]
fn detail_rejects_too_many_present_comments_before_reading_selected_bodies() {
    let bodies_read = Arc::new(AtomicUsize::new(0));
    let observed = bodies_read.clone();
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        read_entry_bytes: Some(Box::new(move |path, _| {
            observed.fetch_add(1, Ordering::Relaxed);
            fs::read(path)
        })),
        ..DiscussionWorldOptions::default()
    })
    .unwrap();
    let id = start_discussion(&world);
    let folder = discussion_folder(&world, &id);
    for index in 1000..2000 {
        let path = folder.join(comment_name(index).file_name());
        let mut file = File::create(path).unwrap();
        let written = file.write_all(&[1]);
        let closed = close_file(file);
        written.and(closed).unwrap();
    }
    bodies_read.store(0, Ordering::Relaxed);

    let detail = content(world.reads.detail(&world.root, &id, None, 1).unwrap());
    assert!(matches!(
        detail.read,
        DiscussionRead::Unreadable(value) if value.reason == UnreadableReason::TooManyComments
    ));
    assert_eq!(detail.summary.comment_count, 1001);
    assert_eq!(bodies_read.load(Ordering::Relaxed), 0);
    world.close().unwrap();
}

#[test]
fn a_synced_detail_reads_only_marker_and_selected_body_while_fallback_validates_each_body() {
    let names = Arc::new(Mutex::new(Vec::new()));
    let observed = names.clone();
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        read_entry_bytes: Some(Box::new(move |path, _| {
            observed
                .lock()
                .unwrap()
                .push(path.file_name().unwrap().to_owned());
            fs::read(path)
        })),
        ..DiscussionWorldOptions::default()
    })
    .unwrap();
    let id = start_discussion(&world);
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Comment,
        ReliedOn::default(),
    );
    for index in 0..7 {
        let added = world
            .add_comment(&grant, &id, &format!("reply {index}"), None)
            .unwrap();
        assert!(matches!(added, DiscussionWriteOutcome::Done { .. }));
    }

    names.lock().unwrap().clear();
    let after = DiscussionWorld::comment_id(107).unwrap();
    let last = DiscussionWorld::comment_id(108).unwrap();
    let selected = || {
        content(
            world
                .reads
                .detail(&world.root, &id, Some(&after), 1)
                .unwrap(),
        )
    };
    let synced = selected();
    assert_eq!(comment_ids(synced.read), std::slice::from_ref(&last));
    assert_eq!(synced.summary.comment_count, 8);
    {
        let mut names = names.lock().unwrap();
        // Filesystem iteration has no stable order. Both expected names are ASCII.
        names.sort_unstable();
        assert_eq!(
            *names,
            [
                comment_name(108).file_name().into(),
                std::ffi::OsString::from("discussion.md"),
            ]
        );
        names.clear();
    }

    let first_seven = content(world.reads.detail(&world.root, &id, None, 7).unwrap());
    assert_eq!(comment_ids(first_seven.read).len(), 7);
    assert_eq!(first_seven.next_comment.as_ref(), Some(&after));
    assert_eq!(names.lock().unwrap().len(), 8);

    world
        .sync
        .enter(&world.root, "force file fallback")
        .unwrap();
    names.lock().unwrap().clear();
    let fallback = selected();
    assert_eq!(comment_ids(fallback.read), [last]);
    assert_eq!(fallback.summary.comment_count, 8);
    assert_eq!(names.lock().unwrap().len(), 9);
    world.close().unwrap();
}

#[test]
fn root_filter_uses_200_inspected_rows_and_advances_without_skipping_later_matches() {
    let world = DiscussionWorld::new().unwrap();
    seed_rows(&world, (1..=250).map(discussion_id), "ok");
    let mut inspected = 0;
    let empty = world
        .reads
        .root_discussions(&world.root, None, 50, &mut |_| {
            inspected += 1;
            Ok(false)
        })
        .unwrap();
    assert_eq!(inspected, 200);
    assert!(empty.discussions.is_empty());
    assert_eq!(empty.next, Some(discussion_id(200)));

    let last = discussion_id(250);
    let tail = world
        .reads
        .root_discussions(&world.root, empty.next.as_ref(), 50, &mut |row| {
            Ok(row.id == last)
        })
        .unwrap();
    assert_eq!(tail.next, None);
    assert_eq!(summary_ids(tail), [last]);

    let all = walk_root(&world, 50, |_| true);
    assert_eq!(all, (1..=250).map(discussion_id).collect::<Vec<_>>());

    let wanted: IndexSet<_> = (3..=250).step_by(3).map(discussion_id).collect();
    let mixed = walk_root(&world, 7, |id| wanted.contains(id));
    assert_eq!(mixed, wanted.into_iter().collect::<Vec<_>>());
    world.close().unwrap();
}

#[test]
fn degraded_root_listing_stops_file_reads_as_soon_as_output_limit_is_reached() {
    let world = DiscussionWorld::new().unwrap();
    for _ in 0..5 {
        start_discussion(&world);
    }
    world
        .sync
        .enter(&world.root, "force file fallback")
        .unwrap();
    let store = Arc::new(StoreProbe::new(&world));
    let permits = Arc::new(DiscussionFullReads::new(store.clone()));
    let reads = reads_with(&world, world.rows.clone(), store.clone(), permits);

    let page = reads
        .root_discussions(&world.root, None, 1, &mut |_| Ok(true))
        .unwrap();
    assert_eq!(page.discussions.len(), 1);
    assert_eq!(store.full_reads.load(Ordering::Relaxed), 1);
    world.close().unwrap();
}

#[test]
fn degraded_root_filter_advances_after_200_nonmatching_files_without_skipping_a_later_hit() {
    let world = DiscussionWorld::new().unwrap();
    let first = start_discussion(&world);
    let marker = world
        .store
        .read(
            &world.root,
            &first,
            Some(&IndexSet::from([EntryName::Marker])),
        )
        .unwrap();
    let EntriesRead::Present { mut entries, .. } = marker else {
        panic!("expected a marker, got {marker:?}");
    };
    assert_eq!(entries.len(), 1);
    let Decoded::Ok(template) = DiscussionCodec::decode_discussion(&entries[0].take().unwrap())
    else {
        panic!("the real writer should produce a decodable marker");
    };
    for number in 2..=250 {
        let id = discussion_id(number);
        let mut fields = template.fields().clone();
        fields.id = id.clone();
        let marker = DiscussionRecord::new(fields).unwrap();
        let written = world
            .store
            .create_files(
                &world.root,
                &id,
                vec![EntryPut {
                    name: EntryName::Marker,
                    bytes: DiscussionCodec::encode_discussion(&marker).unwrap(),
                }],
            )
            .unwrap();
        assert!(matches!(written, StoreWrite::Written(_)));
    }
    world
        .sync
        .enter(&world.root, "force file fallback")
        .unwrap();
    let mut inspected = 0;

    let empty = world
        .reads
        .root_discussions(&world.root, None, 50, &mut |_| {
            inspected += 1;
            Ok(false)
        })
        .unwrap();
    assert_eq!(inspected, 200);
    assert!(empty.discussions.is_empty());
    assert_eq!(empty.next, Some(discussion_id(200)));

    let last = discussion_id(250);
    let remaining = world
        .reads
        .root_discussions(&world.root, empty.next.as_ref(), 50, &mut |row| {
            Ok(row.id == last)
        })
        .unwrap();
    assert_eq!(remaining.next, None);
    assert_eq!(summary_ids(remaining), [last]);
    world.close().unwrap();
}

#[test]
fn projection_callback_failures_do_not_mark_a_synced_root_unsynced_or_retry_file_reads() {
    let world = DiscussionWorld::new().unwrap();
    start_discussion(&world);
    let store = Arc::new(StoreProbe::new(&world));
    let permits = Arc::new(DiscussionFullReads::new(store.clone()));
    let reads = reads_with(&world, world.rows.clone(), store.clone(), permits);

    let failure = reads
        .root_discussions(&world.root, None, 1, &mut |_| {
            Err(ServiceError::Internal("projection failed".into()))
        })
        .unwrap_err();

    assert!(matches!(
        failure,
        ServiceError::Internal(cause) if cause.to_string() == "projection failed"
    ));
    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(store.reads.load(Ordering::Relaxed), 0);
    world.close().unwrap();
}

#[test]
fn a_rows_query_failure_still_enters_file_fallback() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    // Break the actual SQLite query without making the authoritative files unreadable.
    Connection::open(&world.database_path)
        .unwrap()
        .execute_batch("ALTER TABLE discussion RENAME TO discussion_faulted")
        .unwrap();

    let page = world
        .reads
        .root_discussions(&world.root, None, 1, &mut |_| Ok(true))
        .unwrap();
    assert_eq!(summary_ids(page), [id]);
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    world.close().unwrap();
}

#[test]
fn synced_root_listing_fetches_only_inspected_rows_and_one_id_lookahead() {
    let world = DiscussionWorld::new().unwrap();
    seed_rows(&world, (1..=250).map(discussion_id), "ok");
    let rows = Arc::new(CountingRows {
        delegate: world.rows.clone(),
        fetched_rows: AtomicUsize::new(0),
        lookahead_ids: AtomicUsize::new(0),
    });
    let reads = reads_with(
        &world,
        rows.clone(),
        world.store.clone(),
        world.full_reads.clone(),
    );

    let page = reads
        .root_discussions(&world.root, None, 50, &mut |_| Ok(true))
        .unwrap();
    assert_eq!(page.discussions.len(), 50);
    assert_eq!(page.next, Some(discussion_id(50)));
    assert_eq!(rows.fetched_rows.load(Ordering::Relaxed), 50);
    assert_eq!(rows.lookahead_ids.load(Ordering::Relaxed), 1);
    world.close().unwrap();
}

#[test]
fn detail_retries_a_selected_read_change_once_and_never_returns_a_partial_window() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    let mut store = StoreProbe::new(&world);
    store.selected_changes = 1;
    let store = Arc::new(store);
    let reads = probed_reads(&world, &store);

    let detail = content(reads.detail(&world.root, &id, None, 1).unwrap());
    assert_eq!(comment_ids(detail.read).len(), 1);
    assert_eq!(store.selected_reads.load(Ordering::Relaxed), 2);
    world.close().unwrap();
}

#[test]
fn detail_refuses_a_second_selected_read_change() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    let mut store = StoreProbe::new(&world);
    store.selected_changes = 2;
    let store = Arc::new(store);
    let reads = probed_reads(&world, &store);

    assert!(matches!(
        reads.detail(&world.root, &id, None, 1),
        Err(ServiceError::DiscussionReadFailed(_))
    ));
    assert_eq!(store.selected_reads.load(Ordering::Relaxed), 2);
    world.close().unwrap();
}

#[test]
fn detail_retries_a_changed_membership_snapshot() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    let mut store = StoreProbe::new(&world);
    store.change_second_listing = true;
    let store = Arc::new(store);
    let reads = probed_reads(&world, &store);

    let detail = content(reads.detail(&world.root, &id, None, 1).unwrap());
    assert_eq!(comment_ids(detail.read).len(), 1);
    assert_eq!(store.listings.load(Ordering::Relaxed), 4);
    world.close().unwrap();
}

#[test]
fn an_unselected_recognized_symlink_is_visible_to_detail() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    let folder = discussion_folder(&world, &id);
    symlink(
        folder.join("absent.md"),
        folder.join(comment_name(999).file_name()),
    )
    .unwrap();

    let detail = content(world.reads.detail(&world.root, &id, None, 1).unwrap());
    assert_eq!(unreadable(detail.read).reason, UnreadableReason::Symlink);
    world.close().unwrap();
}

#[test]
fn indexed_detail_trusts_prior_unselected_validity_until_reparse_but_detects_selected_corruption() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    add_second_reply(&world, &id);
    let folder = discussion_folder(&world, &id);
    write_fixture(&folder.join(comment_name(102).file_name()), b"\xc3(");
    let detail = || content(world.reads.detail(&world.root, &id, None, 1).unwrap());

    assert_eq!(comment_ids(detail().read).len(), 1);

    world.reparse_changed(&id).unwrap();
    let after_reparse = detail();
    unreadable(after_reparse.read);
    assert_eq!(after_reparse.summary.state, "unreadable");

    write_fixture(&folder.join(comment_name(101).file_name()), b"\xc3(");
    // Even a clean index row cannot hide corruption in a selected file.
    let rows: &dyn DiscussionRows = world.rows.as_ref();
    rows.writing(|writer| {
        let update = RowUpdate::Upsert(Box::new(Upsert {
            row: DiscussionRowData {
                page_id: Some(world.page.page_id),
                page_path: Some(world.page.path.clone()),
                comment_count: 2,
                ..DiscussionRowData::new("ok")
            },
            entries: Vec::new(),
        }));
        writer.apply(
            &world.root,
            &id,
            ApplicableUpdate::try_from(&update).unwrap(),
            None,
            false,
        )
    })
    .unwrap();
    let selected = detail();
    unreadable(selected.read);
    assert_eq!(selected.summary.state, "unreadable");
    world.close().unwrap();
}

#[test]
fn synced_detail_updated_time_includes_fresh_selected_comment_timestamps() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    let name = comment_name(101);
    let file = discussion_folder(&world, &id).join(name.file_name());
    let mut comment = read_comment(&world, &id, name);
    let assert_updated = |fresh: &CommentRecord, expected: OffsetDateTime| {
        write_fixture(&file, &DiscussionCodec::encode_comment(fresh).unwrap());
        let detail = content(world.reads.detail(&world.root, &id, None, 1).unwrap());
        assert_eq!(
            detail.summary.updated,
            Some(expected.unix_timestamp() * 1000)
        );
    };

    comment.created = september_2026_at_ten(27);
    assert_updated(&comment, comment.created);
    let edited = september_2026_at_ten(28);
    comment.edited_at = Some(edited);
    assert_updated(&comment, edited);
    let retracted = september_2026_at_ten(29);
    comment.retraction = Some(Retraction {
        by: world.actor.actor.clone(),
        at: retracted,
    });
    assert_updated(&comment, retracted);
    world.close().unwrap();
}

#[test]
fn streamed_fallback_scans_directory_names_twice_while_validating_1000_bodies() {
    let names = Arc::new(AtomicUsize::new(0));
    let scanned = names.clone();
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        on_entry_name_scanned: Some(Box::new(move |_| {
            scanned.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })),
        ..DiscussionWorldOptions::default()
    })
    .unwrap();
    let id = start_discussion(&world);
    let mut comment = read_comment(&world, &id, comment_name(101));
    let folder = discussion_folder(&world, &id);
    for number in 1000..1999 {
        comment.id = DiscussionWorld::comment_id(number).unwrap();
        write_fixture(
            &folder.join(comment_name(number).file_name()),
            &DiscussionCodec::encode_comment(&comment).unwrap(),
        );
    }
    world
        .sync
        .enter(&world.root, "force file fallback")
        .unwrap();
    names.store(0, Ordering::Relaxed);

    let detail = content(world.reads.detail(&world.root, &id, None, 1).unwrap());
    assert_eq!(comment_ids(detail.read).len(), 1);
    assert_eq!(detail.summary.comment_count, 1000);
    assert_eq!(names.load(Ordering::Relaxed), 2002);
    world.close().unwrap();
}

#[test]
fn streamed_detail_prefers_a_malformed_comment_over_a_marker_identity_mismatch() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    let Decoded::Ok(marker) =
        DiscussionCodec::decode_discussion(&read_entry(&world, &id, EntryName::Marker))
    else {
        panic!("expected a readable marker from the writer");
    };
    let marker = DiscussionRecord::new(DiscussionRecordFields {
        id: discussion_id(99),
        ..marker.fields().clone()
    })
    .unwrap();
    let folder = discussion_folder(&world, &id);
    write_fixture(
        &folder.join(EntryName::Marker.file_name()),
        &DiscussionCodec::encode_discussion(&marker).unwrap(),
    );
    let comment = comment_name(101).file_name();
    write_fixture(&folder.join(&comment), b"\xff");
    world
        .sync
        .enter(&world.root, "force file fallback")
        .unwrap();

    let detail = content(
        world
            .reads
            .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
            .unwrap(),
    );
    assert_eq!(unreadable(detail.read).entry, comment);
    world.close().unwrap();
}

#[test]
fn streamed_detail_prefers_a_later_decode_failure_over_an_earlier_comment_mismatch() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world);
    add_second_reply(&world, &id);
    let first = comment_name(101);
    let folder = discussion_folder(&world, &id);
    let first_path = folder.join(first.file_name());
    let mut comment = read_comment(&world, &id, first);
    comment.discussion_id = discussion_id(99);
    write_fixture(
        &first_path,
        &DiscussionCodec::encode_comment(&comment).unwrap(),
    );
    let second = comment_name(102).file_name();
    write_fixture(&folder.join(&second), b"\xff");
    world
        .sync
        .enter(&world.root, "force file fallback")
        .unwrap();

    let detail = content(
        world
            .reads
            .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
            .unwrap(),
    );
    assert_eq!(unreadable(detail.read).entry, second);
    world.close().unwrap();
}

#[test]
fn maximum_size_indexed_detail_retains_one_selected_comment() {
    if !heap_probe_enabled() {
        return;
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let observed = reads.clone();
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        read_entry_bytes: Some(Box::new(move |path, _| {
            observed.fetch_add(1, Ordering::Relaxed);
            fs::read(path)
        })),
        ..DiscussionWorldOptions::default()
    })
    .unwrap();
    let id = discussion_id(950);
    seed_derivation_corpus(&world, &id, 0, true);
    assert!(matches!(
        world.reparse_changed(&id).unwrap(),
        ReparseOutcome::Applied { .. }
    ));
    reads.store(0, Ordering::Relaxed);

    let cursor = DiscussionWorld::comment_id(20_998).unwrap();
    let detail = content(
        world
            .reads
            .detail(&world.root, &id, Some(&cursor), 1)
            .unwrap(),
    );
    assert_eq!(
        comment_ids(detail.read),
        vec![DiscussionWorld::comment_id(20_999).unwrap()]
    );
    assert_eq!(
        detail.summary.comment_count,
        i32::try_from(MAX_COMMENT_ENTRIES).unwrap()
    );
    assert_eq!(reads.load(Ordering::Relaxed), 2);
    world.close().unwrap();
}

#[test]
fn local_profile_heap_probe() {
    if !heap_probe_enabled() {
        return;
    }
    let (page_bytes, headings) = heap_probe_page();
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        page_bytes,
        ..DiscussionWorldOptions::default()
    })
    .unwrap();
    let page_file = world.root_path.join(world.page.path.value());
    fs::create_dir_all(page_file.parent().unwrap()).unwrap();
    write_fixture(&page_file, &world.page_bytes);
    let indexed_page = Arc::new(IndexedPage {
        id: world.page.page_id,
        root: world.root.clone(),
        path: world.page.path.clone(),
        slug: "discussion".to_owned(),
        url_path: Some(world.page.path.clone()),
        title: "Discussion page".to_owned(),
        frontmatter: Frontmatter::empty(),
        materialized: true,
        markdown: String::from_utf8(world.page_bytes.to_vec()).unwrap(),
        content_hash: CitationFactory.content_hash(&world.page_bytes),
        commit: None,
        html: String::new(),
        headings,
        links: Vec::new(),
        sections: Vec::new(),
    });
    let snapshot = Arc::new(
        PageIndex::new(vec![RootSection {
            root: world.root.clone(),
            pages: vec![indexed_page.clone()],
            folders: Vec::new(),
            assets: IndexSet::new(),
        }])
        .unwrap(),
    );
    let content_store = Arc::new(LocalContentStore::new(world.root_path.clone()).unwrap());
    content_store.scan().unwrap();
    let app_db = Arc::new(DatabaseFactory::create_in_memory_driver().unwrap());
    let absence = Arc::new(AbsenceClassifier::new(
        Arc::new(SqlDelightIdMapRepository::new(app_db.clone())),
        IndexMap::from([(world.root.clone(), ContentPathPolicy::all())]),
    ));
    const SEEDED_DISCUSSIONS: usize = 200;
    for index in 0..SEEDED_DISCUSSIONS {
        let id = discussion_id(100 + u32::try_from(index).unwrap());
        let marker = heap_probe_marker(&world, &id, index);
        let write = world
            .store
            .create_files(
                &world.root,
                &id,
                vec![EntryPut {
                    name: EntryName::Marker,
                    bytes: DiscussionCodec::encode_discussion(&marker).unwrap(),
                }],
            )
            .unwrap();
        assert!(matches!(write, StoreWrite::Written { .. }));
        world
            .index
            .publish(&world.root, &id, false, &mut || {
                world.store.read(&world.root, &id, None)
            })
            .unwrap();
    }
    let full_read_id = discussion_id(800);
    seed_adversarial_full_read(&world, &full_read_id);
    let reparse_ids: Vec<_> = (0..2)
        .map(|corpus| {
            let id = discussion_id(900 + u32::try_from(corpus).unwrap());
            seed_derivation_corpus(&world, &id, corpus, false);
            id
        })
        .collect();
    let reparser = world.reparser(None);
    let anchor_matches = AnchorMatches::new(
        world.rows.clone(),
        world.store.clone(),
        world.full_reads.clone(),
        world.sync.clone(),
    );
    let current = snapshot.clone();
    let precompute = AnchorPrecompute::new(AnchorPrecomputePorts {
        rows: world.rows.clone(),
        discussions: world.store.clone(),
        contents: Arc::new(move |_| Ok(content_store.clone())),
        full_reads: world.full_reads.clone(),
        absence,
        sync: world.sync.clone(),
        availability: world.availability.clone(),
        current: Box::new(move || current.clone()),
        alarm: world.alarm.clone(),
    });
    let start = Barrier::new(6);
    let (release_reparses, rows_captured): (Vec<_>, Vec<_>) =
        reparse_ids.iter().map(|_| mpsc::channel()).unzip();
    let results = thread::scope(|scope| {
        let mut tasks = vec![
            scope.spawn(|| {
                start.wait();
                let grant = discussion_grant_for_tests(
                    world.root.clone(),
                    DiscussionAction::Start,
                    ReliedOn::default(),
                );
                world
                    .start_discussion_on(
                        &grant,
                        &world.other_page,
                        &world.other_page_anchor,
                        "heap probe writer start\n",
                        None,
                    )
                    .unwrap();
            }),
            scope.spawn(|| {
                start.wait();
                let summaries = world
                    .reads
                    .page_discussions(&world.root, &indexed_page, &snapshot, None, 200)
                    .unwrap();
                assert_eq!(summaries.discussions.len(), SEEDED_DISCUSSIONS);
                let rows = world
                    .rows
                    .on_page_raw(&world.root, world.page.page_id, &world.page.path, None, 400)
                    .unwrap();
                // Capture the seeded rows before the reparses attach two more, then let matching overlap the reparses.
                for release in &release_reparses {
                    release.send(()).unwrap();
                }
                let matches = anchor_matches
                    .for_page(
                        &world.root,
                        world.page.page_id,
                        &indexed_page.content_hash,
                        &rows,
                        || {
                            Ok(PageBytes::of(
                                world.page_bytes.to_vec(),
                                indexed_page.headings.clone(),
                            ))
                        },
                    )
                    .unwrap();
                assert_eq!(matches.len(), SEEDED_DISCUSSIONS);
            }),
            scope.spawn(|| {
                start.wait();
                precompute.reindexed(&world.root, &indexed_page);
                world.alarm.run_all(None);
            }),
            scope.spawn(|| {
                start.wait();
                content(
                    world
                        .reads
                        .detail(
                            &world.root,
                            &full_read_id,
                            None,
                            DiscussionReads::DETAIL_LIMIT,
                        )
                        .unwrap(),
                );
            }),
        ];
        tasks.extend(reparse_ids.iter().zip(rows_captured).map(|(id, captured)| {
            let (world, start, reparser) = (&world, &start, &reparser);
            scope.spawn(move || {
                start.wait();
                captured.recv_timeout(Duration::from_secs(5)).unwrap();
                assert!(matches!(reparser.reparse_one(&world.root, id).unwrap(), ReparseOutcome::Applied { state, .. } if state == "ok"));
                assert_eq!(world.rows.row(&world.root, id).unwrap().unwrap().comment_count, i32::try_from(MAX_COMMENT_ENTRIES).unwrap());
            })
        }));
        tasks
            .into_iter()
            .map(thread::ScopedJoinHandle::join)
            .collect::<Vec<_>>()
    });
    precompute.close().unwrap();
    app_db.close().unwrap();
    for result in results {
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }
    world.close().unwrap();
}

fn heap_probe_enabled() -> bool {
    std::env::var("PLAINBASE_DISCUSSION_HEAP_PROBE").as_deref() == Ok("1")
}

fn heap_probe_page() -> (Vec<u8>, Vec<Heading>) {
    const PAGE_SIZE: usize = 8_388_608;
    const HEADING_COUNT: usize = 10_000;
    let mut markdown = String::new();
    let headings = (0..HEADING_COUNT)
        .map(|index| {
            let text = format!("Current section {index}");
            write!(markdown, "## {text}\n\n").unwrap();
            Heading {
                id: format!("current-{index}"),
                level: 2,
                text,
                byte_start: None,
                byte_end: None,
            }
        })
        .collect();
    assert!(markdown.len() < PAGE_SIZE);
    let mut raw = markdown.into_bytes();
    raw.resize(PAGE_SIZE, b'x');
    (raw, headings)
}

fn seed_derivation_corpus(
    world: &DiscussionWorld,
    id: &DiscussionId,
    corpus: usize,
    exact_maximum: bool,
) {
    let directory = discussion_folder(world, id);
    fs::create_dir_all(&directory).unwrap();
    let marker = heap_probe_marker(world, id, corpus);
    write_fixture(
        &directory.join(EntryName::Marker.file_name()),
        &DiscussionCodec::encode_discussion(&marker).unwrap(),
    );
    let mut record = CommentRecord {
        id: DiscussionWorld::comment_id(20_000).unwrap(),
        discussion_id: id.clone(),
        author: world.actor.clone(),
        created: september_2026_at_ten(26),
        edited_at: None,
        retraction: None,
        body: String::new(),
        extras: FrontmatterExtras::NONE,
    };
    let body_tail = "x".repeat(64 * 1024);
    for index in 0..MAX_COMMENT_ENTRIES {
        let number = u32::try_from(20_000 + corpus * MAX_COMMENT_ENTRIES + index).unwrap();
        record.id = DiscussionWorld::comment_id(number).unwrap();
        record.body.clear();
        record.body = if exact_maximum {
            "x".repeat(MAX_COMMENT_BYTES - DiscussionCodec::encode_comment(&record).unwrap().len())
        } else {
            format!("corpus-{corpus}-comment-{index}\n{body_tail}")
        };
        let encoded = DiscussionCodec::encode_comment(&record).unwrap();
        if exact_maximum {
            assert_eq!(encoded.len(), MAX_COMMENT_BYTES);
        }
        assert!(encoded.len() <= MAX_COMMENT_BYTES);
        write_fixture(&directory.join(comment_name(number).file_name()), &encoded);
    }
}

fn heap_probe_marker(world: &DiscussionWorld, id: &DiscussionId, index: usize) -> DiscussionRecord {
    let quote = format!("retired quote {index}");
    let capture = QuoteCapture::new(QuoteCaptureFields {
        byte_end: i64::try_from(quote.len()).unwrap(),
        quote,
        prefix: String::new(),
        suffix: String::new(),
        byte_start: 0,
        body_start: 0,
        line: 1,
        selection: AnchorSelection::Narrowed,
        heading_path: HeadingPath {
            entries: vec![HeadingPathEntry::new(1, format!("Old section {index}")).unwrap()],
        },
    })
    .unwrap();
    DiscussionRecord::new(DiscussionRecordFields {
        id: id.clone(),
        page: world.page.clone(),
        status: DiscussionStatus::Open,
        created: september_2026_at_ten(26),
        started_by: world.actor.clone(),
        status_change: None,
        anchor: Anchor::Quote(Quote {
            content_hash: format!("sha256:{}", "0".repeat(64)),
            commit: None,
            capture,
        }),
        reattachment: None,
        extras: FrontmatterExtras::NONE,
    })
    .unwrap()
}

fn seed_adversarial_full_read(world: &DiscussionWorld, id: &DiscussionId) {
    let directory = discussion_folder(world, id);
    fs::create_dir_all(&directory).unwrap();
    write_fixture(
        &directory.join(EntryName::Marker.file_name()),
        &vec![0; MAX_MARKER_BYTES + 1],
    );
    let comment_bytes = vec![0; MAX_COMMENT_BYTES + 1];
    for index in 0..MAX_COMMENT_ENTRIES {
        let name = comment_name(10_000 + u32::try_from(index).unwrap());
        write_fixture(&directory.join(name.file_name()), &comment_bytes);
    }
    let bytes_on_disk: u64 = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().metadata().unwrap().len())
        .sum();
    let expected = MAX_MARKER_BYTES + 1 + (MAX_COMMENT_BYTES + 1) * MAX_COMMENT_ENTRIES;
    assert_eq!(bytes_on_disk, u64::try_from(expected).unwrap());
}

fn start_discussion(world: &DiscussionWorld) -> DiscussionId {
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Start,
        ReliedOn::default(),
    );
    world.start_discussion(&grant, None, None).unwrap()
}

fn add_second_reply(world: &DiscussionWorld, id: &DiscussionId) {
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Comment,
        ReliedOn::default(),
    );
    assert!(matches!(
        world.add_comment(&grant, id, "second reply", None).unwrap(),
        DiscussionWriteOutcome::Done { .. }
    ));
}

fn write_fixture(path: &Path, bytes: &[u8]) {
    let mut file = File::create(path).unwrap();
    let written = file.write_all(bytes);
    let closed = close_file(file);
    written.and(closed).unwrap();
}

fn read_entry(world: &DiscussionWorld, id: &DiscussionId, name: EntryName) -> Vec<u8> {
    let read = world
        .store
        .read(&world.root, id, Some(&IndexSet::from([name])))
        .unwrap();
    let EntriesRead::Present { mut entries, .. } = read else {
        panic!("expected the stored entry, got {read:?}");
    };
    assert_eq!(entries.len(), 1);
    entries[0].take().unwrap()
}

fn read_comment(world: &DiscussionWorld, id: &DiscussionId, name: EntryName) -> CommentRecord {
    let Decoded::Ok(comment) = DiscussionCodec::decode_comment(&read_entry(world, id, name)) else {
        panic!("expected a readable comment from the writer");
    };
    comment
}

fn september_2026_at_ten(day: u8) -> OffsetDateTime {
    Date::from_calendar_date(2026, Month::September, day)
        .unwrap()
        .with_hms(10, 0, 0)
        .unwrap()
        .assume_utc()
}

fn discussion_id(number: u32) -> DiscussionId {
    DiscussionWorld::discussion_id(number).unwrap()
}

fn discussion_folder(world: &DiscussionWorld, id: &DiscussionId) -> PathBuf {
    world
        .root_path
        .join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR)
        .join(id.value())
}

fn comment_name(number: u32) -> EntryName {
    EntryName::Comment(Comment {
        id: DiscussionWorld::comment_id(number).unwrap(),
    })
}

fn content(detail: DetailPage) -> Content {
    let DetailPage::Content(content) = detail else {
        panic!("expected a discussion detail, got {detail:?}");
    };
    *content
}

fn unreadable(read: DiscussionRead) -> DiscussionReadUnreadable {
    let DiscussionRead::Unreadable(value) = read else {
        panic!("expected unreadable detail, got {read:?}");
    };
    value
}

fn comment_ids(read: DiscussionRead) -> Vec<CommentId> {
    let DiscussionRead::Ok { files } = read else {
        panic!("expected readable comments, got {read:?}");
    };
    files
        .comments
        .into_iter()
        .map(|comment| comment.value.id)
        .collect()
}

fn summary_ids(page: PagedDiscussionSummaries) -> Vec<DiscussionId> {
    page.discussions.into_iter().map(|row| row.id).collect()
}

fn walk_root(
    world: &DiscussionWorld,
    limit: i32,
    accepts: impl Fn(&DiscussionId) -> bool,
) -> Vec<DiscussionId> {
    let mut all = Vec::new();
    let mut cursor = None;
    loop {
        let page = world
            .reads
            .root_discussions(&world.root, cursor.as_ref(), limit, &mut |row| {
                Ok(accepts(&row.id))
            })
            .unwrap();
        if let Some(next) = &page.next {
            assert!(
                cursor
                    .as_ref()
                    .is_none_or(|cursor: &DiscussionId| cursor.value() < next.value())
            );
        }
        cursor = page.next.clone();
        all.extend(summary_ids(page));
        if cursor.is_none() {
            return all;
        }
    }
}

fn seed_rows(world: &DiscussionWorld, ids: impl IntoIterator<Item = DiscussionId>, state: &str) {
    let rows: &dyn DiscussionRows = world.rows.as_ref();
    rows.writing(|writer| {
        let update = RowUpdate::Upsert(Box::new(Upsert {
            row: DiscussionRowData::new(state),
            entries: Vec::new(),
        }));
        for id in ids {
            writer.apply(
                &world.root,
                &id,
                ApplicableUpdate::try_from(&update).unwrap(),
                None,
                false,
            )?;
        }
        Ok::<_, DiscussionPersistenceFailure>(())
    })
    .unwrap();
}

fn reads_with(
    world: &DiscussionWorld,
    rows: Arc<dyn DiscussionRows>,
    store: Arc<dyn DiscussionStore>,
    permits: Arc<DiscussionFullReads>,
) -> DiscussionReads {
    DiscussionReads::new(
        rows,
        store,
        permits,
        world.sync.clone(),
        world.availability.clone(),
    )
}

fn probed_reads(world: &DiscussionWorld, store: &Arc<StoreProbe>) -> DiscussionReads {
    reads_with(
        world,
        world.rows.clone(),
        store.clone(),
        Arc::new(DiscussionFullReads::new(store.clone())),
    )
}

struct StoreProbe {
    delegate: Arc<LocalDiscussionStore>,
    before_stamp: Option<Box<dyn Fn() + Send + Sync>>,
    after_marker_read: Option<Box<dyn Fn(usize) + Send + Sync>>,
    listing_entered: Option<Sender<()>>,
    change_second_listing: bool,
    selected_changes: usize,
    listings: AtomicUsize,
    reads: AtomicUsize,
    selected_reads: AtomicUsize,
    full_reads: AtomicUsize,
}

impl StoreProbe {
    fn new(world: &DiscussionWorld) -> Self {
        Self {
            delegate: world.store.clone(),
            before_stamp: None,
            after_marker_read: None,
            listing_entered: None,
            change_second_listing: false,
            selected_changes: 0,
            listings: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
            selected_reads: AtomicUsize::new(0),
            full_reads: AtomicUsize::new(0),
        }
    }
}

impl DiscussionStore for StoreProbe {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        self.delegate.visit(root, visitor)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        if let Some(before_stamp) = &self.before_stamp {
            before_stamp();
        }
        self.delegate.stamp(root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.delegate.sweep_boot_residue(root, now, min_age)
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.tombstone_bytes(root, tombstone)
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        let call = self.reads.fetch_add(1, Ordering::Relaxed) + 1;
        if only.is_none() {
            self.full_reads.fetch_add(1, Ordering::Relaxed);
        }
        if only.is_some_and(|names| names.len() > 1)
            && self.selected_reads.fetch_add(1, Ordering::Relaxed) < self.selected_changes
        {
            return Ok(EntriesRead::Present {
                entries: Vec::new(),
                comment_count: 1,
            });
        }
        let read = self.delegate.read(root, id, only)?;
        if let Some(after_marker_read) = &self.after_marker_read
            && only.is_some_and(|names| names.len() == 1 && names.contains(&EntryName::Marker))
        {
            // The caller consumes these owned entries in the same permit closure, so wait here before returning them.
            after_marker_read(call);
        }
        Ok(read)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        let call = self.listings.fetch_add(1, Ordering::Relaxed) + 1;
        if call == 1
            && let Some(entered) = &self.listing_entered
        {
            entered.send(()).unwrap();
        }
        let mut listing = self.delegate.list_entries(root, id)?;
        if self.change_second_listing && call == 2 {
            let EntryListing::Present(present) = &mut listing else {
                panic!("expected a present discussion listing, got {listing:?}");
            };
            present.comment_count += 1;
        }
        Ok(listing)
    }

    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.delegate.read_known_entry(root, id, name)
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

struct CountingRows {
    delegate: Arc<JdbcDiscussionRows>,
    fetched_rows: AtomicUsize,
    lookahead_ids: AtomicUsize,
}

impl DiscussionRows for CountingRows {
    fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
        self.delegate.write(body)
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
        let ids = self.delegate.ids(root, after, limit)?;
        self.lookahead_ids.fetch_add(ids.len(), Ordering::Relaxed);
        Ok(ids)
    }

    fn rows_after(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        let rows = self.delegate.rows_after(root, after, limit)?;
        self.fetched_rows.fetch_add(rows.len(), Ordering::Relaxed);
        Ok(rows)
    }

    fn cached(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
        self.delegate.cached(root, id)
    }
}
