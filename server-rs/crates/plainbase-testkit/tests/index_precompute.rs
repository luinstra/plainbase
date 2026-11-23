//! Port of `server/src/test/kotlin/com/plainbase/domain/service/AnchorPrecomputeTest.kt`.

use std::error::Error;
use std::io;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
    TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::discussion::{
    AnchorMatch, BootTombstone, CachedMatch, CollectionVisit, Decoded, DiscussionCodec,
    DiscussionId, DiscussionIndex, DiscussionPersistenceFailure, DiscussionRecord, DiscussionRow,
    DiscussionRows, DiscussionStore, EntriesRead, EntryListing, EntryName, EntryPath, EntryPut,
    EntryRow, EntryVersion, FrontmatterExtras, MatchRange, PageRef, RawEntry, RowReadError,
    RowWriterBody, Stamp, StoreWrite, Tombstone, TooMany,
};
use plainbase_domain::page::{IndexedPage, PageId};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::root::{RootName, RootedPath, UnavailableCause};
use plainbase_domain::service::{
    Alarm, AlarmAction, AnchorMatches, AnchorPrecompute, AnchorPrecomputePorts, CitationFactory,
    DiscussionPublicationSignal, DiscussionSyncState, PageReindexListener, PublicationListener,
    RootStoreError, RootSync, RootUnavailable,
};
use plainbase_fs::LocalDiscussionStore;
use plainbase_store::discussion::JdbcDiscussionRows;
use plainbase_testkit::{ManualAlarm, PrecomputeWorld, write_page};
use time::OffsetDateTime;

const TIMEOUT: Duration = Duration::from_secs(5);

fn guide(markdown: &str) -> PrecomputeWorld {
    PrecomputeWorld::new(|root| write_page(root, "guide.md", markdown)).unwrap()
}

fn page(world: &PrecomputeWorld) -> &Arc<IndexedPage> {
    let [page] = world.snapshot.pages() else {
        panic!("expected one indexed page");
    };
    page
}

fn marker(world: &PrecomputeWorld, id: &DiscussionId) -> RawEntry {
    let read = world.discussions.read(&world.root, id, None).unwrap();
    let EntriesRead::Present { entries, .. } = read else {
        panic!("expected a present discussion, got {read:?}");
    };
    let mut markers = entries
        .into_iter()
        .filter(|entry| entry.name == EntryName::Marker);
    let marker = markers.next().expect("expected a marker");
    assert!(markers.next().is_none());
    marker
}

fn cached(world: &PrecomputeWorld, id: &DiscussionId) -> Option<CachedMatch> {
    world.rows.cached(&world.root, id).unwrap()
}

fn assert_cached_page_hash(world: &PrecomputeWorld, id: &DiscussionId, hash: &str) {
    assert_eq!(
        cached(world, id)
            .as_ref()
            .map(|entry| entry.page_hash.as_str()),
        Some(hash)
    );
}

#[test]
fn a_precompute_stores_the_hash_of_the_marker_it_matched() {
    let world = guide("# Guide\n\nfirst distinct quote.\n");
    let page = page(&world);
    let id = world
        .add_quote(101, page, "first distinct quote", None)
        .unwrap();
    let mut old_marker = marker(&world, &id);
    let decoded = DiscussionCodec::decode_discussion(&old_marker.take().unwrap());
    let Decoded::Ok(record) = decoded else {
        panic!("expected a decoded marker, got {decoded:?}");
    };
    let mut fields = record.fields().clone();
    fields.extras = FrontmatterExtras::from_parts(None, &["note: marker revision B"]);
    let replacement =
        DiscussionCodec::encode_discussion(&DiscussionRecord::new(fields).unwrap()).unwrap();
    let write = world
        .discussions
        .replace(
            &world.root,
            &EntryPath {
                id: id.clone(),
                name: EntryName::Marker,
            },
            &old_marker.version,
            &replacement,
        )
        .unwrap();
    assert!(matches!(write, StoreWrite::Written(_)), "{write:?}");
    world
        .synced
        .publish(&world.root, &id, true, &mut || {
            world.discussions.read(&world.root, &id, None)
        })
        .unwrap();
    let latest_marker = marker(&world, &id);
    assert_ne!(latest_marker.version, old_marker.version);

    let alarm = Arc::new(ManualAlarm::default());
    let scheduled = world.precompute(alarm.clone(), None, None, None);
    scheduled.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();

    let row = world.rows.row(&world.root, &id).unwrap().unwrap();
    let cached = cached(&world, &id).unwrap();
    assert_eq!(cached.anchor_hash, latest_marker.version.token);
    assert_eq!(
        Some(cached.anchor_hash.as_str()),
        row.anchor_hash.as_deref()
    );
    assert_eq!(cached.page_hash, page.content_hash);
    let matches = AnchorMatches::new(
        world.rows.clone(),
        world.discussions.clone(),
        world.full_reads.clone(),
        world.sync.clone(),
    )
    .for_page(&world.root, page.id, &page.content_hash, &[row], || {
        panic!("the precomputed cache entry should serve the match");
    })
    .unwrap();
    let [matched] = matches.as_slice() else {
        panic!("expected exactly one cached match, got {matches:?}");
    };
    assert_eq!(
        matched.r#match,
        AnchorMatch::Exact {
            range: MatchRange {
                byte_start: 9,
                byte_end: 29
            },
        }
    );
    world.close().unwrap();
}

#[test]
fn a_superseded_snapshot_is_pre_computed_on_the_next_signal() {
    let (entered, content_read) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let gate = Arc::new(Mutex::new(None));
    let world = PrecomputeWorld::with_content(
        |root| write_page(root, "guide.md", "# Guide\n\ninitial quote value.\n"),
        |delegate| {
            Arc::new(ClassifiedReadStore {
                delegate,
                read: Box::new({
                    let gate = gate.clone();
                    move |delegate, path| {
                        // Release the lock before waiting so later reads can proceed.
                        let gated_read = gate.lock().unwrap().take();
                        if let Some(ReadGate { entered, released }) = gated_read {
                            entered
                                .send(())
                                .map_err(|error| RootStoreError::Io(io::Error::other(error)))?;
                            released
                                .recv_timeout(TIMEOUT)
                                .map_err(|error| RootStoreError::Io(io::Error::other(error)))?;
                        }
                        delegate.read_classified(path)
                    }
                }),
            })
        },
    )
    .unwrap();
    let page = page(&world);
    let id = world
        .add_quote(102, page, "initial quote value", None)
        .unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let signal = DiscussionPublicationSignal::default();
    signal.attach(world.precompute(alarm.clone(), None, None, None));
    *gate.lock().unwrap() = Some(ReadGate { entered, released });
    signal.published(&world.snapshot, &IndexSet::new()).unwrap();

    let new_markdown = "# Guide\n\nnew superseding quote value.\n";
    thread::scope(|scope| {
        let worker = scope.spawn(|| alarm.run_next(Some(0)).unwrap());
        content_read.recv_timeout(TIMEOUT).unwrap();
        write_page(&world.root_path, &page.path.value(), new_markdown).unwrap();
        release.send(()).unwrap();
        worker.join().unwrap();
    });
    assert!(cached(&world, &id).is_none());

    let current = world
        .harness()
        .builder
        .reindex(&RootedPath {
            root: world.root.clone(),
            path: page.path.clone(),
        })
        .unwrap();
    let [current_page] = current.pages() else {
        panic!("expected one reindexed page");
    };
    signal.reindexed(&world.root, current_page);
    alarm.run_next(Some(0)).unwrap();

    assert_cached_page_hash(
        &world,
        &id,
        &CitationFactory.content_hash(new_markdown.as_bytes()),
    );
    world.close().unwrap();
}

#[test]
fn a_failed_pre_compute_page_is_retried_with_backoff() {
    let world = guide("# Guide\n\nretry marker quote.\n");
    let page = page(&world);
    let id = world
        .add_quote(103, page, "retry marker quote", None)
        .unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = with_marker_read(
        &world,
        alarm.clone(),
        fail_one_marker_read("transient marker read"),
    );

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();

    assert!(cached(&world, &id).is_none());
    assert_eq!(alarm.delays(), [0, 1_000]);
    alarm.run_next(Some(1_000)).unwrap();
    alarm.run_next(Some(0)).unwrap();
    assert_cached_page_hash(&world, &id, &page.content_hash);
    world.close().unwrap();
}

#[test]
fn absent_incomplete_and_unreadable_markers_do_not_block_later_rows_on_the_page() {
    let world = guide("# Guide\n\nmarker status quote.\n");
    let page = page(&world);
    let quote = "marker status quote";
    let absent = world.add_quote(140, page, quote, None).unwrap();
    let incomplete = world.add_quote(141, page, quote, None).unwrap();
    let unreadable = world.add_quote(142, page, quote, None).unwrap();
    let good = world.add_quote(143, page, quote, None).unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let affected = (absent.clone(), incomplete.clone(), unreadable.clone());
    let precompute = with_marker_read(&world, alarm.clone(), move |_, id| {
        let outcome = if *id == affected.0 {
            EntriesRead::Absent
        } else if *id == affected.1 {
            EntriesRead::Present {
                entries: Vec::new(),
                comment_count: 0,
            }
        } else if *id == affected.2 {
            EntriesRead::TooMany(TooMany {
                count: 301,
                marker: None,
            })
        } else {
            return None;
        };
        Some(Ok(outcome))
    });

    precompute.reindexed(&world.root, page);
    alarm.run_next(Some(0)).unwrap();

    assert!(cached(&world, &absent).is_none());
    assert!(cached(&world, &incomplete).is_none());
    assert!(cached(&world, &unreadable).is_none());
    assert_cached_page_hash(&world, &good, &page.content_hash);
    assert_eq!(alarm.delays(), [0]);
    world.close().unwrap();
}

#[test]
fn a_discussions_db_match_cache_write_unsyncs_its_root() {
    let world = guide("# Guide\n\ndatabase cache quote.\n");
    let page = page(&world);
    let id = world
        .add_quote(144, page, "database cache quote", None)
        .unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let rows = Arc::new(FailingWrite(world.rows.clone()));
    let precompute = world.precompute(alarm.clone(), None, None, Some(rows));

    precompute.reindexed(&world.root, page);
    alarm.run_next(Some(0)).unwrap();

    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert!(cached(&world, &id).is_none());
    assert_eq!(alarm.delays(), [0]);
    world.close().unwrap();
}

#[test]
fn a_failed_retry_alarm_leaves_the_page_eligible_again() {
    let world = guide("# Guide\n\nretry alarm quote.\n");
    let page = page(&world);
    let id = world
        .add_quote(126, page, "retry alarm quote", None)
        .unwrap();
    let alarm = Arc::new(FailFirstDelayed {
        delegate: ManualAlarm::default(),
        fail_delayed: AtomicBool::new(true),
    });
    let precompute = with_marker_read(
        &world,
        alarm.clone(),
        fail_one_marker_read("temporary marker read fault"),
    );

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.delegate.run_next(Some(0)).unwrap();
    assert!(!alarm.fail_delayed.load(Ordering::Relaxed));
    alarm.delegate.run_next(Some(0)).unwrap();

    assert_cached_page_hash(&world, &id, &page.content_hash);
    world.close().unwrap();
}

#[test]
fn a_root_unavailable_during_pre_compute_is_not_retried() {
    let world = guide("# Guide\n\nroot loss quote.\n");
    let page = page(&world);
    let id = world.add_quote(113, page, "root loss quote", None).unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = with_marker_read(&world, alarm.clone(), |root, _| {
        Some(Err(RootUnavailable {
            root: root.clone(),
            reason: UnavailableCause::Vanished,
        }
        .into()))
    });

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();

    assert_eq!(alarm.delays(), [0]);
    assert!(cached(&world, &id).is_none());
    world.close().unwrap();
}

#[test]
fn a_precompute_stores_matches_with_the_blocking_row_writer() {
    let world = guide("# Guide\n\nblocking writer quote.\n");
    let page = page(&world);
    let id = world
        .add_quote(114, page, "blocking writer quote", None)
        .unwrap();
    let rows = Arc::new(GuardedRows {
        delegate: world.rows.clone(),
        writes: AtomicUsize::new(0),
        try_writes: AtomicUsize::new(0),
    });
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = world.precompute(alarm.clone(), None, None, Some(rows.clone()));

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();

    assert_eq!(rows.writes.load(Ordering::Relaxed), 1);
    assert_eq!(rows.try_writes.load(Ordering::Relaxed), 0);
    assert_cached_page_hash(&world, &id, &page.content_hash);
    world.close().unwrap();
}

#[test]
fn a_page_change_precomputes_every_quote_discussion_on_it() {
    let world = guide("# Guide\n\nfirst quote value.\nsecond quote value.\n");
    let page = page(&world);
    let first = world
        .add_quote(104, page, "first quote value", None)
        .unwrap();
    let second = world
        .add_quote(105, page, "second quote value", None)
        .unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let signal = DiscussionPublicationSignal::default();
    signal.attach(world.precompute(alarm.clone(), None, None, None));

    signal.published(&world.snapshot, &IndexSet::new()).unwrap();
    alarm.run_next(Some(0)).unwrap();

    assert_cached_page_hash(&world, &first, &page.content_hash);
    assert_cached_page_hash(&world, &second, &page.content_hash);
    world.close().unwrap();
}

#[test]
fn a_publication_revisits_an_unchanged_page() {
    let world = guide("# Guide\n\nfirst full pass quote.\nsecond full pass quote.\n");
    let page = page(&world);
    let alarm = Arc::new(ManualAlarm::default());
    let signal = DiscussionPublicationSignal::default();
    signal.attach(world.precompute(alarm.clone(), None, None, None));

    signal.published(&world.snapshot, &IndexSet::new()).unwrap();
    alarm.run_next(Some(0)).unwrap();
    let first = world
        .add_quote(108, page, "first full pass quote", None)
        .unwrap();
    let second = world
        .add_quote(109, page, "second full pass quote", None)
        .unwrap();
    signal.published(&world.snapshot, &IndexSet::new()).unwrap();

    assert_eq!(alarm.delays(), [0, 0]);
    alarm.run_next(Some(0)).unwrap();
    assert_cached_page_hash(&world, &first, &page.content_hash);
    assert_cached_page_hash(&world, &second, &page.content_hash);
    world.close().unwrap();
}

#[test]
fn a_precompute_drains_reindexed_pages_before_its_publication_full_pass() {
    let world = PrecomputeWorld::new(|root| {
        write_page(root, "first.md", "# First\n\nfirst drain quote.\n")?;
        write_page(root, "second.md", "# Second\n\nsecond drain quote.\n")
    })
    .unwrap();
    let first_page = page_at(&world, "first.md");
    let second_page = page_at(&world, "second.md");
    let reads = Arc::new(Mutex::new(Vec::new()));
    let content = record_reads(&world, reads.clone());
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = world.precompute(alarm.clone(), None, Some(content), None);

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();
    alarm.run_next(Some(0)).unwrap();
    let first = world
        .add_quote(110, first_page, "first drain quote", None)
        .unwrap();
    let second = world
        .add_quote(111, second_page, "second drain quote", None)
        .unwrap();

    precompute.reindexed(&world.root, second_page);
    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();
    alarm.run_next(Some(0)).unwrap();

    assert_eq!(*reads.lock().unwrap(), ["second.md", "first.md"]);
    assert_cached_page_hash(&world, &first, &first_page.content_hash);
    assert_cached_page_hash(&world, &second, &second_page.content_hash);
    world.close().unwrap();
}

#[test]
fn a_page_reindexed_during_a_full_pass_runs_before_the_remaining_full_pass_pages() {
    let world = PrecomputeWorld::new(|root| {
        write_page(root, "alpha.md", "# Alpha\n\nalpha quote.\n")?;
        write_page(root, "beta.md", "# Beta\n\nbeta quote.\n")?;
        write_page(root, "gamma.md", "# Gamma\n\ngamma quote.\n")
    })
    .unwrap();
    let gamma = page_at(&world, "gamma.md");
    world
        .add_quote(120, page_at(&world, "alpha.md"), "alpha quote", None)
        .unwrap();
    world
        .add_quote(121, page_at(&world, "beta.md"), "beta quote", None)
        .unwrap();
    world.add_quote(122, gamma, "gamma quote", None).unwrap();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let content = record_reads(&world, reads.clone());
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = world.precompute(alarm.clone(), None, Some(content), None);

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();
    precompute.reindexed(&world.root, gamma);
    alarm.run_next(Some(0)).unwrap();

    assert_eq!(*reads.lock().unwrap(), ["alpha.md", "gamma.md"]);
    world.close().unwrap();
}

#[test]
fn a_failing_page_backs_off_while_other_pages_and_the_next_full_pass_run_immediately() {
    let world = PrecomputeWorld::new(|root| {
        write_page(root, "alpha.md", "# Alpha\n\nalpha retry quote.\n")?;
        write_page(
            root,
            "beta.md",
            "# Beta\n\nbeta retry quote.\nbeta second pass quote.\n",
        )
    })
    .unwrap();
    let beta = page_at(&world, "beta.md");
    let failed_id = world
        .add_quote(123, page_at(&world, "alpha.md"), "alpha retry quote", None)
        .unwrap();
    world
        .add_quote(124, beta, "beta retry quote", None)
        .unwrap();
    let store = Arc::new(MarkerReadStore {
        delegate: world.discussions.clone(),
        read: Box::new(move |_, id| {
            (*id == failed_id).then(|| {
                Ok(EntriesRead::Failed {
                    cause: "persistent marker failure".to_owned(),
                })
            })
        }),
    });
    let reads = Arc::new(Mutex::new(Vec::new()));
    let content = record_reads(&world, reads.clone());
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = world.precompute(alarm.clone(), Some(store), Some(content), None);

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();
    // The immediate page takes priority over the older, delayed retry.
    alarm.run_next(Some(0)).unwrap();

    assert_eq!(*reads.lock().unwrap(), ["alpha.md", "beta.md"]);
    assert_eq!(
        alarm.delays().into_iter().skip(1).collect::<IndexSet<_>>(),
        IndexSet::from([1_000, 0])
    );

    world
        .add_quote(125, beta, "beta second pass quote", None)
        .unwrap();
    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_all(Some(0));

    assert_eq!(
        reads
            .lock()
            .unwrap()
            .iter()
            .filter(|path| *path == "beta.md")
            .count(),
        2
    );
    world.close().unwrap();
}

#[test]
fn a_page_deferred_by_an_unsynced_root_is_retried_after_recovery() {
    let world = guide("# Guide\n\nunsynced quote.\n");
    let page = page(&world);
    let id = world.add_quote(126, page, "unsynced quote", None).unwrap();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let content = record_reads(&world, reads.clone());
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = world.precompute(alarm.clone(), None, Some(content), None);
    world.sync.enter(&world.root, "fixture unsynced").unwrap();

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();

    assert!(reads.lock().unwrap().is_empty());
    assert!(cached(&world, &id).is_none());

    clear_unsynced_generation(&world);
    precompute.root_synced(&world.root);
    alarm.run_next(Some(0)).unwrap();

    assert_eq!(reads.lock().unwrap().len(), 1);
    assert_cached_page_hash(&world, &id, &page.content_hash);
    world.close().unwrap();
}

#[test]
fn recovery_uses_the_current_page_snapshot_after_an_unsynced_full_pass() {
    let world = guide("# Guide\n\nrecovery quote.\n");
    let old_page = page(&world);
    let id = world
        .add_quote(145, old_page, "recovery quote", None)
        .unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = world.precompute(alarm.clone(), None, None, None);
    world
        .sync
        .enter(&world.root, "temporary index failure")
        .unwrap();
    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();

    write_page(
        &world.root_path,
        &old_page.path.value(),
        "# Revised guide\n\nrecovery quote.\n",
    )
    .unwrap();
    let current = world
        .harness()
        .builder
        .reindex(&RootedPath {
            root: world.root.clone(),
            path: old_page.path.clone(),
        })
        .unwrap();
    let [current_page] = current.pages() else {
        panic!("expected one reindexed page");
    };
    assert_ne!(current_page.content_hash, old_page.content_hash);
    clear_unsynced_generation(&world);
    precompute.root_synced(&world.root);
    alarm.run_next(Some(0)).unwrap();

    assert_cached_page_hash(&world, &id, &current_page.content_hash);
    world.close().unwrap();
}

#[test]
fn a_full_pass_skips_an_unavailable_scope_root() {
    let world = guide("# Guide\n\nunavailable root quote.\n");
    let id = world
        .add_quote(112, page(&world), "unavailable root quote", None)
        .unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let reads = Arc::new(Mutex::new(Vec::new()));
    let content = record_reads(&world, reads.clone());
    let precompute = world.precompute(alarm.clone(), None, Some(content), None);
    world
        .harness()
        .availability
        .mark_unavailable(&world.root, UnavailableCause::Vanished);

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();

    assert!(cached(&world, &id).is_none());
    assert!(reads.lock().unwrap().is_empty());
    world.close().unwrap();
}

#[test]
fn the_precompute_never_skips_a_large_page() {
    let world = PrecomputeWorld::new(|root| {
        let markdown = format!("# Large\n\n{} needle-target\n", "x".repeat(1_100_000));
        write_page(root, "large.md", &markdown)
    })
    .unwrap();
    let page = page(&world);
    let id = world.add_quote(106, page, "needle-target", None).unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let precompute = world.precompute(alarm.clone(), None, None, None);

    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();

    assert_cached_page_hash(&world, &id, &page.content_hash);
    world.close().unwrap();
}

#[test]
fn the_precompute_only_touches_discussions_attached_to_the_page() {
    let world = PrecomputeWorld::new(|root| {
        write_page(root, "first.md", "# First\n\nfirst page content.\n")?;
        write_page(root, "second.md", "# Second\n\nsecond page quote.\n")
    })
    .unwrap();
    let first = page_at(&world, "first.md");
    let second = page_at(&world, "second.md");
    let id = world
        .add_quote(
            107,
            second,
            "second page quote",
            Some(PageRef {
                page_id: second.id,
                path: first.path.clone(),
            }),
        )
        .unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let reads = Arc::new(Mutex::new(Vec::new()));
    let content = record_reads(&world, reads.clone());
    let precompute = world.precompute(alarm.clone(), None, Some(content), None);

    precompute.reindexed(&world.root, first);
    alarm.run_next(Some(0)).unwrap();
    assert!(cached(&world, &id).is_none());
    assert!(reads.lock().unwrap().is_empty());

    precompute.reindexed(&world.root, second);
    alarm.run_next(Some(0)).unwrap();
    assert_cached_page_hash(&world, &id, &second.content_hash);
    assert_eq!(reads.lock().unwrap().len(), 1);
    world.close().unwrap();
}

#[test]
fn publication_and_reindex_exclude_disabled_scope_even_with_seeded_derived_rows() {
    let world = guide("# Guide\n\nseeded quote.\n");
    let page = page(&world);
    let id = world.add_quote(199, page, "seeded quote", None).unwrap();
    let alarm = Arc::new(ManualAlarm::default());
    let excluded = Arc::new(DiscussionSyncState::new([]));
    let snapshot = world.snapshot.clone();
    let content_requests = Arc::new(AtomicUsize::new(0));
    let precompute = AnchorPrecompute::new(AnchorPrecomputePorts {
        rows: world.rows.clone(),
        discussions: world.discussions.clone(),
        contents: Box::new({
            let content_requests = content_requests.clone();
            move |_| {
                content_requests.fetch_add(1, Ordering::Relaxed);
                Err(io::Error::other("excluded roots must not request a content store").into())
            }
        }),
        full_reads: world.full_reads.clone(),
        absence: world.harness().absence.clone(),
        sync: excluded.clone(),
        availability: world.harness().availability.clone(),
        current: Box::new(move || snapshot.clone()),
        alarm: alarm.clone(),
    });

    precompute.reindexed(&world.root, page);
    assert!(alarm.delays().is_empty());
    precompute.published(&world.snapshot, &IndexSet::new());
    alarm.run_next(Some(0)).unwrap();
    assert!(cached(&world, &id).is_none());
    assert!(excluded.scope_roots().is_empty());
    assert_eq!(content_requests.load(Ordering::Relaxed), 0);
    precompute.close().unwrap();
    world.close().unwrap();
}

fn page_at<'a>(world: &'a PrecomputeWorld, path: &str) -> &'a Arc<IndexedPage> {
    &world.snapshot.by_path()[&RootedPath {
        root: world.root.clone(),
        path: TreePath::require(path).unwrap(),
    }]
}

fn record_reads(world: &PrecomputeWorld, reads: Arc<Mutex<Vec<String>>>) -> Arc<dyn ContentStore> {
    Arc::new(ClassifiedReadStore {
        delegate: world.content.clone(),
        read: Box::new(move |delegate, path| {
            let read = delegate.read_classified(path)?;
            reads.lock().unwrap().push(path.value());
            Ok(read)
        }),
    })
}

fn clear_unsynced_generation(world: &PrecomputeWorld) {
    let RootSync::Unsynced { generation, .. } = world.sync.current(&world.root).unwrap() else {
        panic!("expected an unsynced root");
    };
    let rows: &dyn DiscussionRows = world.rows.as_ref();
    let cleared = rows
        .writing::<_, Box<dyn Error + Send + Sync>>(|_| {
            Ok(world.sync.clear_if(&world.root, generation)?)
        })
        .unwrap();
    assert!(cleared);
}

type MarkerRead =
    dyn Fn(&RootName, &DiscussionId) -> Option<Result<EntriesRead, RootStoreError>> + Send + Sync;

fn fail_one_marker_read(
    cause: &'static str,
) -> impl Fn(&RootName, &DiscussionId) -> Option<Result<EntriesRead, RootStoreError>> {
    let fail_read = AtomicBool::new(true);
    move |_, _| {
        fail_read.swap(false, Ordering::Relaxed).then(|| {
            Ok(EntriesRead::Failed {
                cause: cause.to_owned(),
            })
        })
    }
}

fn with_marker_read(
    world: &PrecomputeWorld,
    alarm: Arc<dyn Alarm>,
    read: impl Fn(&RootName, &DiscussionId) -> Option<Result<EntriesRead, RootStoreError>>
    + Send
    + Sync
    + 'static,
) -> Arc<AnchorPrecompute> {
    let store = Arc::new(MarkerReadStore {
        delegate: world.discussions.clone(),
        read: Box::new(read),
    });
    world.precompute(alarm, Some(store), None, None)
}

struct MarkerReadStore {
    delegate: Arc<LocalDiscussionStore>,
    read: Box<MarkerRead>,
}

impl DiscussionStore for MarkerReadStore {
    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        if only.is_some_and(|names| names.len() == 1 && names.contains(&EntryName::Marker))
            && let Some(outcome) = (self.read)(root, id)
        {
            return outcome;
        }
        self.delegate.read(root, id, only)
    }

    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        self.delegate.visit(root, visitor)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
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

struct FailFirstDelayed {
    delegate: ManualAlarm,
    fail_delayed: AtomicBool,
}

impl Alarm for FailFirstDelayed {
    fn after(
        &self,
        delay_millis: i64,
        action: AlarmAction,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        if delay_millis > 0 && self.fail_delayed.swap(false, Ordering::Relaxed) {
            return Err(io::Error::other("fixture retry alarm failure").into());
        }
        self.delegate.after(delay_millis, action)
    }
}

struct ReadGate {
    entered: Sender<()>,
    released: Receiver<()>,
}

type ClassifiedRead =
    dyn Fn(&dyn ContentStore, &TreePath) -> Result<StoreRead, RootStoreError> + Send + Sync;

struct ClassifiedReadStore {
    delegate: Arc<dyn ContentStore>,
    read: Box<ClassifiedRead>,
}

impl ContentStore for ClassifiedReadStore {
    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        (self.read)(&*self.delegate, path)
    }

    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        self.delegate.scan()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.delegate.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.delegate.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.delegate.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.delegate
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate
            .write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.delegate.watch(callbacks)
    }
}

struct GuardedRows {
    delegate: Arc<JdbcDiscussionRows>,
    writes: AtomicUsize,
    try_writes: AtomicUsize,
}

impl DiscussionRows for GuardedRows {
    fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        self.delegate.write(body)
    }

    fn try_write(&self, _body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
        self.try_writes.fetch_add(1, Ordering::Relaxed);
        Ok(false)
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

struct FailingWrite(Arc<JdbcDiscussionRows>);

impl DiscussionRows for FailingWrite {
    fn write(&self, _body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
        Err(DiscussionPersistenceFailure::new(io::Error::other(
            "fixture anchor cache failure",
        )))
    }

    fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
        self.0.try_write(body)
    }

    fn page_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionPersistenceFailure> {
        self.0.page_count(root, page_id)
    }

    fn row(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<DiscussionRow>, RowReadError> {
        self.0.row(root, id)
    }

    fn entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<Option<EntryRow>, RowReadError> {
        self.0.entry(root, id, name)
    }

    fn on_page_raw(
        &self,
        root: &RootName,
        page_id: PageId,
        path: &TreePath,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.0.on_page_raw(root, page_id, path, after, limit)
    }

    fn ids(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionId>, RowReadError> {
        self.0.ids(root, after, limit)
    }

    fn rows_after(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.0.rows_after(root, after, limit)
    }

    fn cached(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
        self.0.cached(root, id)
    }
}
