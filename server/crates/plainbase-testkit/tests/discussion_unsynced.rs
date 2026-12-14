//! An unsynced discussion index triggers file fallback for lists and details and refuses page counts.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::discussion::{
    Actor, Anchor, AnchorMatch, ApplicableUpdate, Author, AuthorKind, BootTombstone,
    COLLECTION_DIR, CachedMatch, CollectionVisit, Comment, CommentId, CommentRecord,
    DiscussionCodec, DiscussionCountError, DiscussionId, DiscussionIndex,
    DiscussionPersistenceFailure, DiscussionRead, DiscussionRecord, DiscussionRecordFields,
    DiscussionRow, DiscussionRowData, DiscussionRowWriter, DiscussionRows, DiscussionStatus,
    DiscussionStore, EntriesRead, EntryListing, EntryName, EntryPath, EntryPut, EntryRow,
    EntryVersion, FrontmatterExtras, IdentityDigest, PageRef, RESERVED_COLLECTION_ROOT,
    RowReadError, RowUpdate, RowWriterBody, Stamp, StoreWrite, Tombstone, Upsert,
};
use plainbase_domain::page::{Frontmatter, IndexedPage, PageId, PageIndex, RootSection};
use plainbase_domain::principal::{SubjectKey, discussion_grant_for_tests};
use plainbase_domain::root::{RootName, UnavailableCause};
use plainbase_domain::service::{
    DetailPage, DiscussionAction, DiscussionClaim, DiscussionFacts, DiscussionFullReads,
    DiscussionReads, DiscussionSummary, DiscussionSyncStateError, DiscussionWriteOutcome,
    PagedDiscussionSummaries, ReliedOn, RootStoreError, RootUnavailable, ServiceError,
    SyncedDiscussionIndex,
};
use plainbase_fs::{LocalDiscussionStore, close_file};
use plainbase_store::discussion::SqliteDiscussionRows;
use plainbase_testkit::{DiscussionExecutorOptions, DiscussionWorld};
use rusqlite::Connection;
use time::{Date, Month, OffsetDateTime};

#[test]
fn an_unsynced_page_discussion_count_is_refused_before_reading_marker_files() {
    let world = DiscussionWorld::new().unwrap();
    let store = Arc::new(StoreProbe::new(&world));
    let rows = Arc::new(RowsProbe::new(&world));
    world
        .sync
        .enter(&world.root, "previous write failed")
        .unwrap();
    let index = index_with_store(&world, rows.clone(), store.clone());

    let failure = index
        .page_discussion_count(&world.root, world.page.page_id)
        .unwrap_err();

    assert!(matches!(failure, DiscussionCountError::Read(failure) if failure.reason == "unsynced"));
    assert_eq!(store.full_reads.load(Ordering::Relaxed), 0);
    assert_eq!(store.selected_reads.load(Ordering::Relaxed), 0);
    assert_eq!(rows.page_counts.load(Ordering::Relaxed), 0);
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert!(!collection_dir(&world).exists());
}

#[test]
fn a_direct_publish_of_a_failed_read_throws_without_publish_failed() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let store = Arc::new(StoreProbe {
        failed_read: Some((id.clone(), "read failed")),
        ..StoreProbe::new(&world)
    });
    let rows = Arc::new(RowsProbe::new(&world));
    let index = index_with_store(&world, rows.clone(), store.clone());

    let failure = index
        .publish(&world.root, &id, false, &mut || {
            store.read(&world.root, &id, None)
        })
        .unwrap_err();

    assert!(
        matches!(failure, RootStoreError::Other(ref cause) if cause.to_string() == "read failed")
    );
    assert_eq!(rows.applies.load(Ordering::Relaxed), 0);
    assert!(world.rows.row(&world.root, &id).unwrap().is_none());
    assert!(!world.sync.is_unsynced(&world.root).unwrap());
}

#[test]
fn a_page_count_database_failure_enters_unsynced_and_surfaces_as_a_discussion_read_failure() {
    let world = DiscussionWorld::new().unwrap();
    fail_discussion_reads(&world);
    assert!(!world.sync.is_unsynced(&world.root).unwrap());

    let failure = world
        .index
        .page_discussion_count(&world.root, world.page.page_id)
        .unwrap_err();
    let DiscussionCountError::Read(failure) = failure else {
        panic!("expected a discussion read failure, got {failure:?}");
    };

    assert_eq!(failure.root, world.root);
    let persistence = failure
        .source()
        .and_then(|cause| cause.downcast_ref::<DiscussionPersistenceFailure>())
        .unwrap();
    assert!(
        persistence
            .source()
            .unwrap()
            .to_string()
            .contains("no such table: discussion")
    );
    assert!(world.sync.is_unsynced(&world.root).unwrap());
}

#[test]
fn a_non_scope_root_is_refused_by_the_discussion_index() {
    let world = DiscussionWorld::new().unwrap();
    let outside = RootName::require("archive").unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();

    let failure = world
        .index
        .publish(&outside, &id, false, &mut || Ok(EntriesRead::Absent))
        .unwrap_err();

    let RootStoreError::Other(cause) = failure else {
        panic!("expected a scope refusal, got {failure:?}");
    };
    assert!(cause.is::<DiscussionSyncStateError>());
    assert_eq!(cause.to_string(), "not a discussion root: archive");
    assert!(world.rows.row(&outside, &id).unwrap().is_none());
}

#[test]
fn publishing_reads_under_the_writer_lock() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let mut read_called = false;

    world
        .index
        .publish(&world.root, &id, false, &mut || {
            // Observe the real writer's ownership on the same thread that reads the files.
            assert!(world.db.is_write_locked_by_current_thread());
            read_called = true;
            Ok(EntriesRead::Absent)
        })
        .unwrap();

    assert!(read_called);
    assert!(world.rows.row(&world.root, &id).unwrap().is_none());
}

#[test]
fn publishing_reads_the_files_once() {
    let world = DiscussionWorld::new().unwrap();
    let (id, _) = write_readable_discussion(&world);
    let store = Arc::new(StoreProbe::new(&world));
    let index = index_with_store(&world, world.rows.clone(), store.clone());
    let mut thunk_calls = 0;

    index
        .publish(&world.root, &id, false, &mut || {
            thunk_calls += 1;
            store.read(&world.root, &id, None)
        })
        .unwrap();

    assert_eq!(thunk_calls, 1);
    assert_eq!(store.full_reads.load(Ordering::Relaxed), 1);
}

#[test]
fn post_then_an_immediate_list_and_detail_are_served_from_the_files() {
    let world = DiscussionWorld::new().unwrap();
    let (id, _) = write_readable_discussion(&world);
    world.sync.enter(&world.root, "write failed").unwrap();
    assert!(world.rows.row(&world.root, &id).unwrap().is_none());

    let listed = root_listing(&world);
    let page_listed = page_listing(&world);
    let detail = world
        .reads
        .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
        .unwrap();

    assert_eq!(listed.id, id);
    assert_eq!(listed.comment_count, 1);
    assert_eq!(page_listed.id, id);
    assert_eq!(page_listed.comment_count, 1);
    assert_eq!(readable_detail(detail).0, 1);
}

#[test]
fn detail_reads_the_files_on_a_synced_root_even_when_the_index_says_incomplete() {
    let world = DiscussionWorld::new().unwrap();
    let (id, _) = write_readable_discussion(&world);
    let incomplete = RowUpdate::Upsert(Box::new(Upsert {
        row: DiscussionRowData::new("incomplete"),
        entries: Vec::new(),
    }));
    world
        .observed_rows()
        .writing(|writer| {
            writer.apply(
                &world.root,
                &id,
                ApplicableUpdate::try_from(&incomplete).unwrap(),
                None,
                false,
            )
        })
        .unwrap();
    assert!(!world.sync.is_unsynced(&world.root).unwrap());

    let detail = world
        .reads
        .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
        .unwrap();

    assert_eq!(readable_detail(detail), (1, 1));
}

#[test]
fn an_unreadable_database_serves_facts_and_lists_from_the_files()
-> Result<(), plainbase_domain::discussion::IdentityDigestError> {
    let world = DiscussionWorld::new().unwrap();
    let (id, comment) = write_readable_discussion(&world);
    fail_discussion_reads(&world);
    assert!(!world.sync.is_unsynced(&world.root).unwrap());

    let facts = world.reads.facts(&world.root, &id, Some(&comment)).unwrap();
    let listed = root_listing(&world);
    let page_listed = page_listing(&world);

    let DiscussionFacts::Known {
        starter_key,
        author_key,
        ..
    } = facts
    else {
        panic!("expected known facts, got {facts:?}");
    };
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(
        starter_key,
        Some(IdentityDigest::of(&starter().actor.subject)?)
    );
    assert_eq!(
        author_key,
        Some(IdentityDigest::of(&commenter().actor.subject)?)
    );
    assert_eq!(listed.comment_count, 1);
    assert_eq!(page_listed.id, id);
    Ok(())
}

#[test]
fn facts_keep_known_degraded_states_and_reserve_unknown_for_failed_or_symlinked_reads() {
    let world = DiscussionWorld::new().unwrap();
    let incomplete_id = DiscussionWorld::discussion_id(2_001).unwrap();
    let unreadable_id = DiscussionWorld::discussion_id(2_002).unwrap();
    let failed_id = DiscussionWorld::discussion_id(2_003).unwrap();
    let symlinked_id = DiscussionWorld::discussion_id(2_004).unwrap();
    fs::create_dir_all(collection_dir(&world).join(incomplete_id.value())).unwrap();
    let unreadable = marker_path(&world, &unreadable_id);
    fs::create_dir_all(unreadable.parent().unwrap()).unwrap();
    // Invalid UTF-8 makes a real marker unreadable even when the test runs as a privileged user.
    write_fixture_bytes(&unreadable, b"\xff");
    symlink_marker(&world, &symlinked_id, b"\x01");
    let store = Arc::new(StoreProbe {
        failed_read: Some((failed_id.clone(), "disk failed")),
        ..StoreProbe::new(&world)
    });
    world.sync.enter(&world.root, "force file facts").unwrap();
    let reads = reads_with_store(&world, store);

    let incomplete = reads.facts(&world.root, &incomplete_id, None).unwrap();
    let unreadable = reads.facts(&world.root, &unreadable_id, None).unwrap();

    assert_eq!(
        reads.claim(&world.root, &incomplete_id, None).unwrap(),
        DiscussionClaim::Present(incomplete.clone())
    );
    assert!(matches!(
        incomplete,
        DiscussionFacts::Known { state, page_id: None, status: None, .. } if state == "incomplete"
    ));
    assert_eq!(
        reads.claim(&world.root, &unreadable_id, None).unwrap(),
        DiscussionClaim::Present(unreadable.clone())
    );
    assert!(matches!(
        unreadable,
        DiscussionFacts::Known { state, page_id: None, .. } if state == "unreadable"
    ));
    for id in [failed_id, symlinked_id] {
        assert_eq!(
            reads.facts(&world.root, &id, None).unwrap(),
            DiscussionFacts::Unknown
        );
        assert_eq!(
            reads.claim(&world.root, &id, None).unwrap(),
            DiscussionClaim::Unknown
        );
    }
}

#[test]
fn facts_return_the_same_digests_synced_and_unsynced() {
    let world = DiscussionWorld::new().unwrap();
    let (id, comment) = write_readable_discussion(&world);
    world
        .index
        .publish(&world.root, &id, false, &mut || {
            world.store.read(&world.root, &id, None)
        })
        .unwrap();
    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    let synced = world.reads.facts(&world.root, &id, Some(&comment)).unwrap();
    world.sync.enter(&world.root, "force files arm").unwrap();

    let unsynced = world.reads.facts(&world.root, &id, Some(&comment)).unwrap();

    assert!(matches!(synced, DiscussionFacts::Known { .. }));
    assert_eq!(synced, unsynced);
    assert_eq!(
        world.reads.claim(&world.root, &id, Some(&comment)).unwrap(),
        DiscussionClaim::Present(synced)
    );
}

#[test]
fn a_synced_symlink_row_retains_known_presence_while_file_fallback_cannot_establish_it() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(2_005).unwrap();
    symlink_marker(&world, &id, b"\x01");
    world
        .index
        .publish(&world.root, &id, true, &mut || {
            world.store.read(&world.root, &id, None)
        })
        .unwrap();

    let known = world.reads.claim(&world.root, &id, None).unwrap();
    assert!(matches!(
        known,
        DiscussionClaim::Present(DiscussionFacts::Known { state, .. }) if state == "unreadable"
    ));
    world.sync.enter(&world.root, "force fallback").unwrap();
    assert_eq!(
        world.reads.claim(&world.root, &id, None).unwrap(),
        DiscussionClaim::Unknown
    );
}

#[test]
fn a_failed_detail_read_throws() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let store = Arc::new(StoreProbe {
        failed_listing: Some("disk failed"),
        ..StoreProbe::new(&world)
    });
    let reads = reads_with_store(&world, store);

    let failure = reads
        .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
        .unwrap_err();

    let ServiceError::DiscussionReadFailed(failure) = failure else {
        panic!("expected a discussion read failure, got {failure:?}");
    };
    assert_eq!(failure.reason, "disk failed");
}

#[test]
fn a_root_lost_mid_read_propagates() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let store = Arc::new(StoreProbe {
        lost_listing: true,
        ..StoreProbe::new(&world)
    });
    let reads = reads_with_store(&world, store);

    let failure = reads
        .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
        .unwrap_err();

    assert_vanished(&world, failure);
}

#[test]
fn a_failed_or_partial_visit_is_never_served() {
    let world = DiscussionWorld::new().unwrap();
    let store = Arc::new(StoreProbe {
        visit_id: Some(DiscussionWorld::discussion_id(1).unwrap()),
        visit_failure: Some("visit failed"),
        ..StoreProbe::new(&world)
    });
    world.sync.enter(&world.root, "rows failed").unwrap();
    let reads = reads_with_store(&world, store.clone());

    let failure = list_root(&world, &reads).unwrap_err();

    assert!(
        matches!(failure, ServiceError::DiscussionReadFailed(failure) if failure.reason == "visit failed")
    );
    assert_eq!(store.full_reads.load(Ordering::Relaxed), 0);
}

#[test]
fn a_degraded_root_listing_shows_a_failed_id_as_failed() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let store = Arc::new(StoreProbe {
        visit_id: Some(id.clone()),
        failed_read: Some((id.clone(), "disk failed")),
        ..StoreProbe::new(&world)
    });
    world.sync.enter(&world.root, "rows failed").unwrap();
    let reads = reads_with_store(&world, store);

    let [listed]: [DiscussionSummary; 1] = list_root(&world, &reads)
        .unwrap()
        .discussions
        .try_into()
        .expect("one failed discussion");

    assert_eq!(listed.id, id);
    assert_eq!(listed.state, "failed");
    assert_eq!(listed.reason.as_deref(), Some("disk failed"));
}

#[test]
fn a_symlinked_marker_is_rejected_during_a_page_listing() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(2_101).unwrap();
    let page = Arc::new(indexed_page(&world, world.page.page_id));
    write_readable_discussion_on(&world, &id, page.id, &page.path);
    let marker = marker_path(&world, &id);
    let bytes = fs::read(&marker).unwrap();
    fs::remove_file(marker).unwrap();
    symlink_marker(&world, &id, &bytes);
    world.sync.enter(&world.root, "rows failed").unwrap();
    let snapshot = page_snapshot(&world, vec![page.clone()]);

    let failure = world
        .reads
        .page_discussions(
            &world.root,
            &page,
            &snapshot,
            None,
            DiscussionReads::PAGE_LIMIT,
        )
        .unwrap_err();

    assert!(
        matches!(failure, ServiceError::DiscussionReadFailed(failure) if failure.reason == "symlink")
    );
}

#[test]
fn a_degraded_page_list_is_bounded_and_keeps_the_keep_rule() {
    let world = DiscussionWorld::new().unwrap();
    let page = Arc::new(indexed_page(&world, world.page.page_id));
    let other = Arc::new(IndexedPage {
        path: TreePath::require("archive.md").unwrap(),
        url_path: Some(TreePath::require("archive").unwrap()),
        ..indexed_page(&world, world.other_page.page_id)
    });
    for number in 1..=300 {
        let id = DiscussionWorld::discussion_id(number).unwrap();
        write_readable_discussion_on(&world, &id, other.id, &page.path);
    }
    for number in 1_000..1_250 {
        let id = DiscussionWorld::discussion_id(number).unwrap();
        write_readable_discussion_on(&world, &id, page.id, &page.path);
    }
    let incomplete = DiscussionWorld::discussion_id(2_000).unwrap();
    fs::create_dir_all(collection_dir(&world).join(incomplete.value())).unwrap();
    world.sync.enter(&world.root, "rows failed").unwrap();
    let snapshot = page_snapshot(&world, vec![page.clone(), other]);

    let first = world
        .reads
        .page_discussions(
            &world.root,
            &page,
            &snapshot,
            None,
            DiscussionReads::PAGE_LIMIT,
        )
        .unwrap();
    let second = world
        .reads
        .page_discussions(
            &world.root,
            &page,
            &snapshot,
            first.next.as_ref(),
            DiscussionReads::PAGE_LIMIT,
        )
        .unwrap();

    assert_eq!(first.discussions.len(), 200);
    // Canonical UUID text is ASCII, so byte order here matches UTF-16 order.
    let first_matching = DiscussionWorld::discussion_id(1_000).unwrap();
    assert!(
        first
            .discussions
            .iter()
            .all(|summary| summary.id.value() >= first_matching.value())
    );
    assert_eq!(second.discussions.len(), 50);
    assert_eq!(second.next, None);
    let ids: IndexSet<_> = first
        .discussions
        .iter()
        .chain(&second.discussions)
        .map(|summary| &summary.id)
        .collect();
    assert_eq!(ids.len(), 250);
    // Owned entry buffers expose no release hook to count how many bodies stay live.
}

#[test]
fn a_marker_read_failure_does_not_hide_an_unknown_page() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let store = Arc::new(StoreProbe {
        visit_id: Some(id.clone()),
        failed_read: Some((id, "marker failed")),
        ..StoreProbe::new(&world)
    });
    world.sync.enter(&world.root, "rows failed").unwrap();
    let reads = reads_with_store(&world, store);
    let page = Arc::new(indexed_page(&world, world.page.page_id));
    let snapshot = page_snapshot(&world, vec![page.clone()]);

    let failure = reads
        .page_discussions(
            &world.root,
            &page,
            &snapshot,
            None,
            DiscussionReads::PAGE_LIMIT,
        )
        .unwrap_err();

    assert!(matches!(failure, ServiceError::DiscussionReadFailed(_)));
    assert_eq!(
        failure.to_string(),
        "discussion read failed for root docs: marker failed"
    );
}

#[test]
fn an_unreadable_marker_without_a_page_is_omitted_from_degraded_page_results() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(2_500).unwrap();
    let marker = marker_path(&world, &id);
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    write_fixture_bytes(&marker, b"\xff");
    world.sync.enter(&world.root, "rows failed").unwrap();
    let page = Arc::new(indexed_page(&world, world.page.page_id));
    let snapshot = page_snapshot(&world, vec![page.clone()]);

    let listed = world
        .reads
        .page_discussions(
            &world.root,
            &page,
            &snapshot,
            None,
            DiscussionReads::PAGE_LIMIT,
        )
        .unwrap();

    assert!(listed.discussions.is_empty());
}

#[test]
fn a_disappeared_full_read_is_omitted_from_degraded_lists() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(2_501).unwrap();
    let page = Arc::new(indexed_page(&world, world.page.page_id));
    write_readable_discussion_on(&world, &id, page.id, &page.path);
    let store = Arc::new(StoreProbe {
        absent_full_read: Some(id),
        ..StoreProbe::new(&world)
    });
    world.sync.enter(&world.root, "rows failed").unwrap();
    let reads = reads_with_store(&world, store.clone());
    let snapshot = page_snapshot(&world, vec![page.clone()]);

    assert!(list_root(&world, &reads).unwrap().discussions.is_empty());
    let listed = reads
        .page_discussions(
            &world.root,
            &page,
            &snapshot,
            None,
            DiscussionReads::PAGE_LIMIT,
        )
        .unwrap();
    assert!(listed.discussions.is_empty());
    assert_eq!(store.selected_reads.load(Ordering::Relaxed), 1);
    assert_eq!(store.full_reads.load(Ordering::Relaxed), 2);
}

#[test]
fn an_unavailable_root_returns_unknown_facts_and_refuses_lists() {
    let world = DiscussionWorld::new().unwrap();
    let id = DiscussionWorld::discussion_id(1).unwrap();
    world
        .availability
        .mark_unavailable(&world.root, UnavailableCause::Vanished);

    assert_eq!(
        world.reads.facts(&world.root, &id, None).unwrap(),
        DiscussionFacts::Unknown
    );
    assert_vanished(&world, list_root(&world, &world.reads).unwrap_err());
    let failure = world
        .reads
        .detail(&world.root, &id, None, DiscussionReads::DETAIL_LIMIT)
        .unwrap_err();
    assert_vanished(&world, failure);
}

#[test]
fn a_comment_write_failure_during_running_recovery_keeps_the_root_unsynced() {
    let world = Arc::new(DiscussionWorld::new().unwrap());
    let id = start_discussion(&world, "recovery generation body\n");
    let before_clear_calls = Arc::new(AtomicUsize::new(0));
    let comment_outcome = Arc::new(OnceLock::new());
    let before_clear = {
        let world = world.clone();
        let id = id.clone();
        let calls = before_clear_calls.clone();
        let outcome = comment_outcome.clone();
        Box::new(move |root: &RootName| {
            if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                let grant = discussion_grant_for_tests(
                    root.clone(),
                    DiscussionAction::Comment,
                    ReliedOn::default(),
                );
                let db = Connection::open(&world.database_path).unwrap();
                set_discussion_write_fault(&db, true);
                // The file write succeeds, but publishing the row fails and enters a newer generation.
                let written = world.add_comment(&grant, &id, "comment failure body\n", None);
                set_discussion_write_fault(&db, false);
                outcome.set(written).unwrap();
            }
        })
    };
    let executor = world.executor(DiscussionExecutorOptions {
        recovery_base_millis: 50,
        before_clear,
        ..DiscussionExecutorOptions::default()
    });
    executor.start();
    world.sync.enter(&world.root, "recovery required").unwrap();
    let recovering_generation = world.sync.current(&world.root).unwrap().generation();
    world.alarm.run_next(Some(50)).unwrap();

    assert!(
        matches!(comment_outcome.get(), Some(Ok(DiscussionWriteOutcome::Done { id: written, .. })) if written == &id)
    );
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(
        world.sync.current(&world.root).unwrap().generation(),
        recovering_generation + 1,
    );
    assert_eq!(world.alarm.delays(), [50, 100]);
    assert_eq!(
        world
            .rows
            .row(&world.root, &id)
            .unwrap()
            .unwrap()
            .comment_count,
        1
    );

    world.alarm.run_next(Some(100)).unwrap();

    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    assert_eq!(
        world
            .rows
            .row(&world.root, &id)
            .unwrap()
            .unwrap()
            .comment_count,
        2
    );
    assert_eq!(before_clear_calls.load(Ordering::Relaxed), 2);
    executor.close();
    drop(executor);
    Arc::into_inner(world).unwrap().close().unwrap();
}

#[test]
fn enters_during_a_pending_timer_start_one_recovery() {
    let world = DiscussionWorld::new().unwrap();
    let store = Arc::new(StoreProbe::new(&world));
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(store.clone()),
        recovery_base_millis: 50,
        ..DiscussionExecutorOptions::default()
    });
    executor.start();
    world.sync.enter(&world.root, "first failure").unwrap();
    world
        .sync
        .enter(&world.root, "second failure while timer pending")
        .unwrap();

    assert_eq!(world.alarm.delays(), [50]);
    world.alarm.run_next(Some(50)).unwrap();

    assert_eq!(store.visits.load(Ordering::Relaxed), 1);
    assert!(!world.sync.is_unsynced(&world.root).unwrap());
    executor.close();
    world.close().unwrap();
}

#[test]
fn a_successful_apply_resets_the_recovery_backoff() {
    let world = DiscussionWorld::new().unwrap();
    let id = start_discussion(&world, "backoff reset body\n");
    let store = Arc::new(StoreProbe {
        visit_failure: Some("temporary visit failure"),
        ..StoreProbe::new(&world)
    });
    let executor = world.executor(DiscussionExecutorOptions {
        store: Some(store.clone()),
        recovery_base_millis: 50,
        ..DiscussionExecutorOptions::default()
    });
    executor.start();
    world
        .sync
        .enter(&world.root, "initial recovery failure")
        .unwrap();
    world.alarm.run_next(None).unwrap();
    world.alarm.run_next(None).unwrap();
    assert_eq!(world.alarm.delays(), [50, 100, 200]);

    world.row_observer.clear();
    executor.discussion_changed(&world.root, &id).unwrap();
    world.alarm.run_next(Some(0)).unwrap();
    world.alarm.run_next(Some(50)).unwrap();
    assert_eq!(store.full_reads.load(Ordering::Relaxed), 1);
    let applies = world.row_observer.applies();
    let [apply] = applies.as_slice() else {
        panic!("expected one apply, got {applies:?}");
    };
    assert_eq!(apply.id, id);
    assert_eq!(apply.update.state(), Some("ok"));
    assert_eq!(
        world.rows.row(&world.root, &id).unwrap().unwrap().state,
        "ok"
    );

    world.alarm.run_next(Some(200)).unwrap();

    assert_eq!(store.visits.load(Ordering::Relaxed), 3);
    assert_eq!(world.alarm.delays().last(), Some(&100));
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    executor.close();
    world.close().unwrap();
}

fn start_discussion(world: &DiscussionWorld, body: &str) -> DiscussionId {
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Start,
        ReliedOn::default(),
    );
    world.start_discussion(&grant, Some(body), None).unwrap()
}

fn set_discussion_write_fault(db: &Connection, enabled: bool) {
    // Triggers fail statements on the writer's connection without blocking readers or holding a lock.
    for table in ["discussion", "discussion_entry", "anchor_match"] {
        for operation in ["INSERT", "UPDATE", "DELETE"] {
            let trigger = format!("db_fault_{table}_{operation}");
            let sql = if enabled {
                format!(
                    "CREATE TRIGGER {trigger} BEFORE {operation} ON {table} \
                     BEGIN SELECT RAISE(ABORT, 'fixture write failure'); END"
                )
            } else {
                format!("DROP TRIGGER IF EXISTS {trigger}")
            };
            db.execute_batch(&sql).unwrap();
        }
    }
}

fn assert_vanished(world: &DiscussionWorld, failure: ServiceError) {
    assert!(
        matches!(
            failure,
            ServiceError::RootUnavailable(RootUnavailable { ref root, reason: UnavailableCause::Vanished })
                if root == &world.root
        ),
        "expected the vanished root, got {failure:?}"
    );
}

fn fail_discussion_reads(world: &DiscussionWorld) {
    // A separate SQLite connection breaks real queries while leaving the store and its files readable.
    Connection::open(&world.database_path)
        .unwrap()
        .execute_batch("ALTER TABLE discussion RENAME TO discussion_faulted")
        .unwrap();
}

fn collection_dir(world: &DiscussionWorld) -> PathBuf {
    world
        .root_path
        .join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR)
}

fn marker_path(world: &DiscussionWorld, id: &DiscussionId) -> PathBuf {
    collection_dir(world)
        .join(id.value())
        .join(EntryName::Marker.file_name())
}

fn write_fixture_bytes(path: &Path, bytes: &[u8]) {
    let mut file = File::create(path).unwrap();
    let written = file.write_all(bytes);
    let closed = close_file(file);
    written.and(closed).unwrap();
}

fn symlink_marker(world: &DiscussionWorld, id: &DiscussionId, bytes: &[u8]) {
    let marker = marker_path(world, id);
    fs::create_dir_all(marker.parent().unwrap()).unwrap();
    let outside = world.base().join("outside");
    fs::create_dir(&outside).unwrap();
    let target = outside.join(EntryName::Marker.file_name());
    write_fixture_bytes(&target, bytes);
    symlink(target, marker).unwrap();
}

fn starter() -> Author {
    Author {
        actor: Actor {
            subject: SubjectKey::new("issuer-a", "starter-a").unwrap(),
            label: "Starter".to_owned(),
        },
        kind: AuthorKind::Human,
    }
}

fn commenter() -> Author {
    Author {
        actor: Actor {
            subject: SubjectKey::new("issuer-b", "commenter-b").unwrap(),
            label: "Commenter".to_owned(),
        },
        kind: AuthorKind::Human,
    }
}

fn write_readable_discussion(world: &DiscussionWorld) -> (DiscussionId, CommentId) {
    let id = DiscussionWorld::discussion_id(1).unwrap();
    let comment = write_readable_discussion_on(
        world,
        &id,
        world.page.page_id,
        &TreePath::require("guide.md").unwrap(),
    );
    (id, comment)
}

fn write_readable_discussion_on(
    world: &DiscussionWorld,
    id: &DiscussionId,
    page_id: PageId,
    path: &TreePath,
) -> CommentId {
    let comment_id = DiscussionWorld::comment_id(2).unwrap();
    let date = Date::from_calendar_date(2026, Month::September, 26).unwrap();
    let marker = DiscussionRecord::new(DiscussionRecordFields {
        id: id.clone(),
        page: PageRef {
            page_id,
            path: path.clone(),
        },
        status: DiscussionStatus::Open,
        created: date.with_hms(10, 0, 0).unwrap().assume_utc(),
        started_by: starter(),
        status_change: None,
        anchor: Anchor::Page {
            content_hash: format!("sha256:{}", "a".repeat(64)),
            commit: None,
        },
        reattachment: None,
        extras: FrontmatterExtras::NONE,
    })
    .unwrap();
    let comment = CommentRecord {
        id: comment_id.clone(),
        discussion_id: id.clone(),
        author: commenter(),
        created: date.with_hms(10, 1, 0).unwrap().assume_utc(),
        edited_at: None,
        retraction: None,
        body: "Comment body\n".to_owned(),
        extras: FrontmatterExtras::NONE,
    };
    let written = DiscussionStore::create_files(
        world.store.as_ref(),
        &world.root,
        id,
        vec![
            EntryPut {
                name: EntryName::Comment(Comment {
                    id: comment_id.clone(),
                }),
                bytes: DiscussionCodec::encode_comment(&comment).unwrap(),
            },
            EntryPut {
                name: EntryName::Marker,
                bytes: DiscussionCodec::encode_discussion(&marker).unwrap(),
            },
        ],
    )
    .unwrap();
    assert!(matches!(written, StoreWrite::Written(_)));
    comment_id
}

fn list_root(
    world: &DiscussionWorld,
    reads: &DiscussionReads,
) -> Result<PagedDiscussionSummaries, ServiceError> {
    reads.root_discussions(&world.root, None, DiscussionReads::ROOT_LIMIT, &mut |_| {
        Ok(true)
    })
}

fn root_listing(world: &DiscussionWorld) -> DiscussionSummary {
    let result = list_root(world, &world.reads).unwrap();
    let [discussion] = result.discussions.try_into().expect("one root discussion");
    discussion
}

fn indexed_page(world: &DiscussionWorld, id: PageId) -> IndexedPage {
    IndexedPage {
        id,
        root: world.root.clone(),
        path: TreePath::require("guide.md").unwrap(),
        slug: "guide".to_owned(),
        url_path: Some(TreePath::require("guide").unwrap()),
        title: "Guide".to_owned(),
        frontmatter: Frontmatter::empty(),
        materialized: true,
        markdown: "body".to_owned(),
        content_hash: format!("sha256:{}", "b".repeat(64)),
        commit: None,
        headings: Vec::new(),
        links: Vec::new(),
        render: plainbase_domain::page::IndexedRender::Prepared {
            html: "<p>body</p>".to_owned(),
            sections: Vec::new(),
        },
    }
}

fn page_snapshot(world: &DiscussionWorld, pages: Vec<Arc<IndexedPage>>) -> PageIndex {
    PageIndex::new(vec![RootSection {
        root: world.root.clone(),
        pages,
        folders: Vec::new(),
        assets: IndexSet::new(),
    }])
    .unwrap()
}

fn page_listing(world: &DiscussionWorld) -> DiscussionSummary {
    let page = Arc::new(indexed_page(world, world.page.page_id));
    let snapshot = page_snapshot(world, vec![page.clone()]);
    let result = world
        .reads
        .page_discussions(
            &world.root,
            &page,
            &snapshot,
            None,
            DiscussionReads::PAGE_LIMIT,
        )
        .unwrap();
    let [discussion] = result.discussions.try_into().expect("one page discussion");
    discussion
}

fn readable_detail(detail: DetailPage) -> (usize, i32) {
    let DetailPage::Content(content) = detail else {
        panic!("expected detail content, got {detail:?}");
    };
    let DiscussionRead::Ok { files } = content.read else {
        panic!("expected readable files, got {:?}", content.read);
    };
    (files.comments.len(), content.summary.comment_count)
}

fn index_with_store(
    world: &DiscussionWorld,
    rows: Arc<dyn DiscussionRows>,
    store: Arc<StoreProbe>,
) -> SyncedDiscussionIndex {
    SyncedDiscussionIndex::new(
        rows,
        store.clone(),
        Arc::new(DiscussionFullReads::new(store)),
        world.sync.clone(),
    )
}

fn reads_with_store(world: &DiscussionWorld, store: Arc<StoreProbe>) -> DiscussionReads {
    DiscussionReads::new(
        world.rows.clone(),
        store.clone(),
        Arc::new(DiscussionFullReads::new(store)),
        world.sync.clone(),
        world.availability.clone(),
    )
}

#[derive(Debug)]
struct StoreProbe {
    local: Arc<LocalDiscussionStore>,
    visits: AtomicUsize,
    full_reads: AtomicUsize,
    selected_reads: AtomicUsize,
    visit_id: Option<DiscussionId>,
    visit_failure: Option<&'static str>,
    absent_full_read: Option<DiscussionId>,
    failed_read: Option<(DiscussionId, &'static str)>,
    failed_listing: Option<&'static str>,
    lost_listing: bool,
}

impl StoreProbe {
    fn new(world: &DiscussionWorld) -> Self {
        Self {
            local: world.store.clone(),
            visits: AtomicUsize::new(0),
            full_reads: AtomicUsize::new(0),
            selected_reads: AtomicUsize::new(0),
            visit_id: None,
            visit_failure: None,
            absent_full_read: None,
            failed_read: None,
            failed_listing: None,
            lost_listing: false,
        }
    }
}

impl DiscussionStore for StoreProbe {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        self.visits.fetch_add(1, Ordering::Relaxed);
        if let Some(id) = &self.visit_id {
            let _ = visitor(id, false).map_err(RootStoreError::Io)?;
        }
        if let Some(cause) = self.visit_failure {
            return Ok(CollectionVisit::Failed {
                cause: cause.to_owned(),
            });
        }
        if self.visit_id.is_some() {
            return Ok(CollectionVisit::Visited { count: 1 });
        }
        self.local.visit(root, visitor)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        self.local.stamp(root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.local.sweep_boot_residue(root, now, min_age)
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.local.tombstone_bytes(root, tombstone)
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        if only.is_some() {
            self.selected_reads.fetch_add(1, Ordering::Relaxed);
        } else {
            self.full_reads.fetch_add(1, Ordering::Relaxed);
            if self.absent_full_read.as_ref() == Some(id) {
                return Ok(EntriesRead::Absent);
            }
        }
        if let Some((failed_id, cause)) = &self.failed_read
            && id == failed_id
        {
            return Ok(EntriesRead::Failed {
                cause: (*cause).to_owned(),
            });
        }
        self.local.read(root, id, only)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        if self.lost_listing {
            return Err(RootUnavailable {
                root: root.clone(),
                reason: UnavailableCause::Vanished,
            }
            .into());
        }
        if let Some(cause) = self.failed_listing {
            return Ok(EntryListing::Failed {
                cause: cause.to_owned(),
            });
        }
        self.local.list_entries(root, id)
    }

    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        self.local.read_known_entry(root, id, name)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        DiscussionStore::create_files(self.local.as_ref(), root, id, puts)
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.replace(root, entry, version, bytes)
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.purge(root, entry, version)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.restore(root, tombstone)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.discard(root, tombstone)
    }
}

#[derive(Debug)]
struct RowsProbe {
    local: Arc<SqliteDiscussionRows>,
    page_counts: AtomicUsize,
    applies: AtomicUsize,
}

impl RowsProbe {
    fn new(world: &DiscussionWorld) -> Self {
        Self {
            local: world.rows.clone(),
            page_counts: AtomicUsize::new(0),
            applies: AtomicUsize::new(0),
        }
    }

    fn observe_applies<'a>(&'a self, body: RowWriterBody<'a>) -> RowWriterBody<'a> {
        Box::new(|local| {
            body(&mut WriterProbe {
                local,
                applies: &self.applies,
            })
        })
    }
}

impl DiscussionRows for RowsProbe {
    fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
        self.local.write(self.observe_applies(body))
    }

    fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
        self.local.try_write(self.observe_applies(body))
    }

    fn page_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionPersistenceFailure> {
        self.page_counts.fetch_add(1, Ordering::Relaxed);
        self.local.page_count(root, page_id)
    }

    fn row(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<DiscussionRow>, RowReadError> {
        self.local.row(root, id)
    }

    fn entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<Option<EntryRow>, RowReadError> {
        self.local.entry(root, id, name)
    }

    fn on_page_raw(
        &self,
        root: &RootName,
        page_id: PageId,
        path: &TreePath,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.local.on_page_raw(root, page_id, path, after, limit)
    }

    fn ids(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionId>, RowReadError> {
        self.local.ids(root, after, limit)
    }

    fn rows_after(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.local.rows_after(root, after, limit)
    }

    fn cached(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
        self.local.cached(root, id)
    }
}

struct WriterProbe<'a> {
    local: &'a mut dyn DiscussionRowWriter,
    applies: &'a AtomicUsize,
}

impl DiscussionRowWriter for WriterProbe<'_> {
    fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure> {
        self.local.truncate()
    }

    fn apply(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        update: ApplicableUpdate<'_>,
        stamp: Option<&Stamp>,
        drop_match: bool,
    ) -> Result<(), DiscussionPersistenceFailure> {
        self.applies.fetch_add(1, Ordering::Relaxed);
        self.local.apply(root, id, update, stamp, drop_match)
    }

    fn store_match(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        anchor_hash: &str,
        page_hash: &str,
        matched: &AnchorMatch,
    ) -> Result<(), DiscussionPersistenceFailure> {
        self.local
            .store_match(root, id, anchor_hash, page_hash, matched)
    }
}
