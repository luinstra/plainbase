//! Object-store polling, concurrent writes, and mirror filesystem faults.

pub mod support;

use std::fmt;
use std::fs;
use std::future::{poll_fn, ready};
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

use plainbase_domain::content::{
    CasResult, ContentStore, CreateResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::root::ObjectManifestProvider;
use plainbase_domain::service::CitationFactory;
use plainbase_objectstore::{FETCH_BYTE_BUDGET, ObjectFuture, ObjectIo, ObjectWatchHandle};
use support::fake_object_store::Latch;
use support::hybrid_fixture::{
    CAFE_DECOMPOSED, HybridFixture, HybridFixtureOptions, keeps_nfc_twins_apart, sorted_names,
};

const SECOND: Duration = Duration::from_secs(1);
const FIVE_SECONDS: Duration = Duration::from_secs(5);
const TEN_SECONDS: Duration = Duration::from_secs(10);

fn path(name: &str) -> TreePath {
    TreePath::require(name).unwrap()
}

fn hash(bytes: &[u8]) -> String {
    CitationFactory.content_hash(bytes)
}

fn watching() -> HybridFixture {
    HybridFixture::with_options(HybridFixtureOptions {
        poll_interval: SECOND,
        ..HybridFixtureOptions::default()
    })
}

#[test]
fn hybrid_content_store_trait_uses_the_configured_poll_and_shared_manifest() {
    let hybrid = watching();
    let store: Arc<dyn ContentStore> = hybrid.store.clone();
    let manifests: Arc<dyn ObjectManifestProvider> = hybrid.store.clone();
    assert!(manifests.latest_manifest().is_none());
    let clean = path("clean.md");
    let dirty = path("dirty.md");
    hybrid.dirty_paths.lock().unwrap().insert(dirty.clone());
    hybrid.fake.seed(&clean.value(), b"bucket");
    hybrid.fake.seed(&dirty.value(), b"pending");

    let (callback, events) = mpsc::channel();
    let watch = store
        .watch(WatchCallbacks::new(move |path| {
            callback.send(path.clone())?;
            Ok(())
        }))
        .unwrap();
    let changed = events.recv_timeout(FIVE_SECONDS);
    let restored = events.recv_timeout(FIVE_SECONDS);
    watch.close().unwrap();
    assert_eq!(changed.unwrap(), clean);
    // A dirty page with no mirror file has no local bytes to protect, so the poll restores it.
    assert_eq!(restored.unwrap(), dirty);
    assert!(events.try_recv().is_err());

    let manifest = manifests.latest_manifest().unwrap();
    assert_eq!(manifest.listed, [clean.clone(), dirty.clone()].into());
    assert!(store.scan().unwrap().complete);
    assert_eq!(
        store.read_classified(&clean).unwrap(),
        StoreRead::Bytes(b"bucket".to_vec())
    );
    assert_eq!(
        store.read_classified(&dirty).unwrap(),
        StoreRead::Bytes(b"pending".to_vec())
    );
    assert_eq!(
        store
            .compare_and_swap_write(&clean, &hash(b"bucket"), b"edited", &hash)
            .unwrap(),
        CasResult::Written {
            new_hash: hash(b"edited")
        }
    );
    assert_eq!(
        hybrid.fake.current_bytes(&clean.value()).as_deref(),
        Some(b"edited".as_slice())
    );
}

#[test]
fn a_poll_falls_back_to_copy_and_delete_when_the_mirror_filesystem_cannot_atomically_rename() {
    let hybrid = HybridFixture::default();
    let guide = path("guide.md");
    let bytes = b"authoritative bucket bytes";
    let etag = hybrid.fake.seed(&guide.value(), bytes);
    hybrid
        .mirror_atomics
        .atomic_move_unsupported
        .store(true, Ordering::SeqCst);
    let mut changes = Vec::new();

    hybrid
        .poll_once(|path| {
            changes.push(path.clone());
            Ok(())
        })
        .unwrap();
    hybrid.mirror.scan().unwrap();

    assert_eq!(
        hybrid
            .mirror_atomics
            .copy_replace_calls
            .load(Ordering::SeqCst),
        1
    );
    assert_eq!(
        hybrid.store.read(&guide).unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    assert_eq!(hybrid.state.etag_of(&guide), Some(etag));
    assert_eq!(changes, [guide]);
}

#[test]
fn a_racing_poll_apply_never_clobbers_a_just_in_flight_writes_etag_and_no_spurious_precondition_failure_follows_the_write()
 {
    let hybrid = HybridFixture::default();
    let path = path("race.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    hybrid.fake.arm_interleave.store(true, Ordering::SeqCst);

    thread::scope(|scope| {
        let writer = scope.spawn(|| {
            hybrid
                .store
                .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash)
        });
        let entered = hybrid.fake.poll_cycle_reached.wait(FIVE_SECONDS);
        let polled = hybrid.poll_once(|_| Ok(()));
        hybrid.fake.put_may_complete.release();
        assert!(entered);
        polled.unwrap();
        assert_eq!(
            writer.join().unwrap(),
            CasResult::Written {
                new_hash: hash(b"v2")
            }
        );
    });

    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(&b"v2"[..])
    );
    assert_eq!(
        hybrid.state.etag_of(&path),
        hybrid.fake.current_etag(&path.value())
    );
    assert_eq!(
        hybrid
            .store
            .compare_and_swap_write(&path, &hash(b"v2"), b"v3", &hash),
        CasResult::Written {
            new_hash: hash(b"v3")
        }
    );
}

#[test]
fn a_failed_mirror_write_leaves_the_key_unconfirmed_and_polling_applies_other_keys() {
    let hybrid = HybridFixture::default();
    let ok = path("poll-ok.md");
    let failing = path("poll-failing.md");
    hybrid.mirror.write_mirror(&ok, b"ok-old").unwrap();
    hybrid
        .mirror
        .write_mirror(&failing, b"failing-old")
        .unwrap();
    hybrid.mirror.scan().unwrap();
    hybrid.fake.seed(&ok.value(), b"ok-new");
    hybrid.fake.seed(&failing.value(), b"failing-new");
    hybrid.mirror_atomics.set_should_fail_for_target(|target| {
        target
            .file_name()
            .is_some_and(|name| name == "poll-failing.md")
    });

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_eq!(
        hybrid.mirror.read(&ok).unwrap().as_deref(),
        Some(&b"ok-new"[..])
    );
    assert_eq!(
        hybrid.state.etag_of(&ok),
        hybrid.fake.current_etag(&ok.value())
    );
    assert_eq!(hybrid.state.etag_of(&failing), None);
    assert_eq!(
        hybrid.mirror.read(&failing).unwrap().as_deref(),
        Some(&b"failing-old"[..])
    );
}

#[test]
fn poll_delete_exclusion_a_dirty_journaled_key_survives_even_when_its_bucket_object_is_genuinely_gone()
 {
    let hybrid = HybridFixture::default();
    let path = path("dirty-survivor.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    hybrid.fake.remove(&path.value());
    hybrid.dirty_paths.lock().unwrap().insert(path.clone());

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert!(hybrid.mirror.read(&path).unwrap().is_some());
}

#[test]
fn monitor_scope_no_network_op_ever_runs_while_apply_lock_for_tests_is_held_across_every_mutator_the_poll()
 {
    let hybrid = HybridFixture::default();
    let path = path("monitor.md");
    let operations = Arc::new(AtomicUsize::new(0));
    hybrid.fake.set_on_network_op({
        let operations = Arc::clone(&operations);
        move || {
            operations.fetch_add(1, Ordering::SeqCst);
        }
    });

    // The synchronous bridge detects acquisition of the real apply guard on its caller's thread.
    assert!(matches!(
        hybrid.store.create_exclusive(&path, b"v1", &hash),
        CreateResult::Created { .. }
    ));
    assert!(matches!(
        hybrid
            .store
            .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash),
        CasResult::Written { .. }
    ));
    hybrid.store.write(&path, b"v3").unwrap();
    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_eq!(hybrid.fake.put_count(), 3);
    assert_eq!(hybrid.fake.list_count(), 1);
    assert!(operations.load(Ordering::SeqCst) >= 4);
}

#[test]
fn watch_close_interrupts_and_joins_an_in_flight_poll_before_returning_no_use_after_close_on_the_transport()
 {
    let hybrid = watching();
    hybrid.seed_existing(&path("x.md"), b"v").unwrap();
    let held = Arc::new(HeldRequest::default());
    hybrid.fake.set_before_list({
        let held = Arc::clone(&held);
        move |_| held.future()
    });
    let watch = hybrid.watch(WatchCallbacks::new(|_| Ok(()))).unwrap();
    assert!(held.entered.wait(FIVE_SECONDS));

    assert!(close_while_held(&watch, &held) < Duration::from_secs(2));
    assert!(held.disposed.wait(Duration::ZERO));
    assert!(watch.worker_has_exited());
}

#[test]
fn a_poll_cycle_fault_a_throwing_on_change_scheduler_fault_does_not_permanently_kill_the_poll_thread_the_watch_loop_warns_and_the_next_cycle_still_runs_retry_next_cycle_promise()
 {
    let hybrid = watching();
    let path = path("evt.md");
    hybrid.fake.seed(&path.value(), b"v1");
    let (delivered, events) = mpsc::channel();
    let deliveries = AtomicUsize::new(0);
    let watch = hybrid
        .watch(WatchCallbacks::new(move |path| {
            delivered.send(path.clone())?;
            if deliveries.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(
                    io::Error::other("simulated scheduler fault on the first delivery").into(),
                );
            }
            Ok(())
        }))
        .unwrap();

    let first = events.recv_timeout(TEN_SECONDS);
    hybrid.fake.seed(&path.value(), b"v2");
    let second = events.recv_timeout(TEN_SECONDS);
    watch.close().unwrap();
    assert_eq!(first.unwrap(), path);
    assert_eq!(second.unwrap(), path);
}

#[test]
fn a_mirror_state_persist_fault_during_a_poll_cycle_is_best_effort_swallowed_the_cycle_still_applies_the_change_to_the_authoritative_in_memory_map_and_never_throws()
 {
    let hybrid = HybridFixture::default();
    let path = path("persistfault.md");
    hybrid.fake.seed(&path.value(), b"v1");
    hybrid.state_atomics.fail_always();

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert!(hybrid.state.etag_of(&path).is_some());
    hybrid.mirror.scan().unwrap();
    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(&b"v1"[..])
    );
}

#[test]
fn cancelling_a_later_list_page_retains_the_old_manifest() {
    let hybrid = watching();
    let stale = path("stale.md");
    hybrid.fake.seed(&stale.value(), b"old");
    hybrid.hydrate(false).unwrap();
    let old_manifest = hybrid.store.latest_manifest().unwrap();
    let old_state = fs::read(&hybrid.state_file).unwrap();
    hybrid.fake.remove(&stale.value());
    hybrid.fake.seed("new-a.md", b"a");
    hybrid.fake.seed("new-b.md", b"b");
    hybrid.fake.set_page_size(Some(1));

    let held = Arc::new(HeldRequest::default());
    hybrid.fake.set_before_list({
        let held = Arc::clone(&held);
        move |page| {
            if page.is_some() {
                held.future()
            } else {
                Box::pin(ready(Ok(())))
            }
        }
    });
    let (callback, events) = mpsc::channel();
    let watch = hybrid
        .watch(WatchCallbacks::new(move |path| {
            callback.send(path.clone())?;
            Ok(())
        }))
        .unwrap();
    assert!(held.entered.wait(FIVE_SECONDS));
    assert!(close_while_held(&watch, &held) < Duration::from_secs(2));

    assert_eq!(hybrid.store.latest_manifest().unwrap(), old_manifest);
    assert_eq!(
        hybrid.fake.get_count(),
        1,
        "only boot hydration fetched a body"
    );
    assert_eq!(
        hybrid.store.read(&stale).unwrap().as_deref(),
        Some(&b"old"[..])
    );
    assert_eq!(fs::read(&hybrid.state_file).unwrap(), old_state);
    assert!(events.try_recv().is_err());
}

#[test]
fn cancelling_the_second_get_chunk_keeps_the_new_manifest_and_first_apply_without_completion() {
    let hybrid = watching();
    let stale = path("z-stale.md");
    hybrid.fake.seed(&stale.value(), b"old");
    hybrid.hydrate(false).unwrap();
    let old_manifest = hybrid.store.latest_manifest().unwrap();
    let old_state = fs::read(&hybrid.state_file).unwrap();
    let stale_etag = hybrid.state.etag_of(&stale);
    hybrid.fake.remove(&stale.value());

    let first = path("a-first.md");
    let second = path("b-held.md");
    let tail = path("c-tail.md");
    let first_etag = hybrid.fake.seed(&first.value(), b"first");
    hybrid.fake.seed(&second.value(), b"second");
    hybrid.fake.seed(&tail.value(), b"tail");
    // Force three chunks with small bodies. The second GET stalls after the first apply.
    hybrid
        .fake
        .set_declared_size_of(|_, _| Some(FETCH_BYTE_BUDGET));
    let held = Arc::new(HeldRequest::default());
    hybrid.fake.set_before_get({
        let held = Arc::clone(&held);
        let second = second.clone();
        move |key| {
            if key == second.value() {
                held.future()
            } else {
                Box::pin(ready(Ok(())))
            }
        }
    });
    let (callback, events) = mpsc::channel();
    let watch = hybrid
        .watch(WatchCallbacks::new(move |path| {
            callback.send(path.clone())?;
            Ok(())
        }))
        .unwrap();
    assert!(held.entered.wait(FIVE_SECONDS));
    assert!(close_while_held(&watch, &held) < Duration::from_secs(2));

    let manifest = hybrid.store.latest_manifest().unwrap();
    assert_ne!(manifest, old_manifest);
    assert_eq!(
        manifest.listed,
        [first.clone(), second.clone(), tail.clone()].into()
    );
    assert_eq!(
        hybrid.state.etag_of(&first).as_deref(),
        Some(first_etag.as_str())
    );
    assert_eq!(
        fs::read(hybrid.mirror_root.join(first.value())).unwrap(),
        b"first"
    );
    assert_eq!(
        fs::read(hybrid.mirror_root.join(stale.value()))
            .ok()
            .as_deref(),
        Some(&b"old"[..]),
        "cancel must skip deletes"
    );
    assert_eq!(hybrid.state.etag_of(&stale), stale_etag);
    assert_eq!(
        fs::read(&hybrid.state_file).unwrap(),
        old_state,
        "cancel must skip persistence"
    );
    assert!(events.try_recv().is_err(), "cancel must skip notification");
    assert_eq!(
        hybrid.fake.get_count(),
        3,
        "boot plus the first and held GETs"
    );
    assert!(!hybrid.mirror_root.join(second.value()).exists());
    assert!(!hybrid.mirror_root.join(tail.value()).exists());
    assert!(held.disposed.wait(Duration::ZERO));
}

#[test]
fn closing_the_client_during_a_watch_get_warns_without_completing_the_poll() {
    const WARNING: &str =
        "object poll cycle failed (object operation cancelled); retrying next cycle";

    struct PollWarnings(mpsc::Sender<Option<String>>);

    impl tracing::Subscriber for PollWarnings {
        fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
            *metadata.level() == tracing::Level::WARN
                && metadata.target() == "plainbase_objectstore::object_content_store"
        }

        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }

        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}

        fn event(&self, event: &tracing::Event<'_>) {
            event.record(
                &mut |field: &tracing::field::Field, value: &dyn fmt::Debug| {
                    if field.name() == "message" && format!("{value:?}") == WARNING {
                        let _ = self.0.send(thread::current().name().map(str::to_owned));
                    }
                },
            );
        }
    }

    let hybrid = watching();
    let stale = path("stale.md");
    hybrid.seed_existing(&stale, b"old").unwrap();
    let stale_etag = hybrid.state.etag_of(&stale);
    hybrid.fake.remove(&stale.value());
    hybrid.fake.seed("new.md", b"new");

    let persist_attempts = Arc::new(AtomicUsize::new(0));
    hybrid.state_atomics.set_should_fail({
        let persist_attempts = Arc::clone(&persist_attempts);
        move || {
            persist_attempts.fetch_add(1, Ordering::SeqCst);
            false
        }
    });
    let held = Arc::new(HeldRequest::default());
    hybrid.fake.set_before_get({
        let held = Arc::clone(&held);
        move |_| held.future()
    });
    let (warning, warnings) = mpsc::channel();
    tracing::subscriber::set_global_default(PollWarnings(warning)).unwrap();
    let (callback, events) = mpsc::channel();
    let watch = hybrid
        .watch(WatchCallbacks::new(move |path| {
            callback.send(path.clone())?;
            Ok(())
        }))
        .unwrap();
    assert!(held.entered.wait(FIVE_SECONDS));

    hybrid.store.close();
    assert!(held.disposed.wait(FIVE_SECONDS));
    let warning = warnings.recv_timeout(FIVE_SECONDS);
    watch.close().unwrap();

    assert_eq!(
        fs::read(hybrid.mirror_root.join(stale.value())).unwrap(),
        b"old"
    );
    assert_eq!(hybrid.state.etag_of(&stale), stale_etag);
    assert_eq!(persist_attempts.load(Ordering::SeqCst), 0);
    assert!(events.try_recv().is_err());
    assert_eq!(
        warning.expect("client close must warn").as_deref(),
        Some("plainbase-object-poll")
    );
}

#[test]
fn poll_checks_dirty_at_apply_after_get_and_before_delete() {
    let hybrid = HybridFixture::default();
    let protect_update = path("a-update.md");
    let protect_delete = path("b-delete.md");
    hybrid.seed_existing(&protect_update, b"v1").unwrap();
    hybrid.seed_existing(&protect_delete, b"v1").unwrap();
    let old_state = hybrid.state.snapshot();
    hybrid.fake.seed(&protect_update.value(), b"v2");
    hybrid.fake.remove(&protect_delete.value());
    hybrid.fake.set_on_get_key({
        let journal = Arc::clone(&hybrid.dirty_paths);
        let update = protect_update.clone();
        let delete = protect_delete.clone();
        move |key| {
            if key == update.value() {
                journal
                    .lock()
                    .unwrap()
                    .extend([update.clone(), delete.clone()]);
            }
        }
    });

    hybrid
        .poll_once(|_| panic!("dirty paths must not produce events"))
        .unwrap();

    assert_eq!(hybrid.state.snapshot(), old_state);
    assert_eq!(
        hybrid.store.read(&protect_update).unwrap().as_deref(),
        Some(&b"v1"[..])
    );
    assert_eq!(
        hybrid.store.read(&protect_delete).unwrap().as_deref(),
        Some(&b"v1"[..])
    );
}

#[test]
fn poll_skips_update_and_delete_candidates_whose_etags_moved_after_list() {
    let hybrid = HybridFixture::default();
    let changed = path("a-changed.md");
    let missing = path("b-missing.md");
    hybrid.seed_existing(&changed, b"v1").unwrap();
    hybrid.seed_existing(&missing, b"v1").unwrap();
    hybrid.fake.seed(&changed.value(), b"v2");
    hybrid.fake.remove(&missing.value());

    let held = Arc::new(HeldRequest::default());
    hybrid.fake.set_before_get({
        let held = Arc::clone(&held);
        move |_| held.future()
    });
    thread::scope(|scope| {
        let poll = scope.spawn(|| {
            let mut events = Vec::new();
            hybrid
                .poll_once(|path| {
                    events.push(path.clone());
                    Ok(())
                })
                .unwrap();
            events
        });
        let entered = held.entered.wait(FIVE_SECONDS);
        let updated = hybrid.store.write(&changed, b"saved update");
        let restored = hybrid.store.write(&missing, b"saved replacement");
        held.release();
        assert!(entered);
        updated.unwrap();
        restored.unwrap();
        assert!(poll.join().unwrap().is_empty());
    });

    for path in [&changed, &missing] {
        assert_eq!(
            hybrid.state.etag_of(path),
            hybrid.fake.current_etag(&path.value())
        );
    }
    assert_eq!(
        hybrid.store.read(&missing).unwrap().as_deref(),
        Some(&b"saved replacement"[..])
    );
}

#[test]
fn poll_delivers_applies_then_deletes_after_persisting_once() {
    let hybrid = HybridFixture::default();
    let stale = path("a-stale.md");
    let added = path("b-added.md");
    hybrid.seed_existing(&stale, b"stale").unwrap();
    hybrid.fake.remove(&stale.value());
    let etag = hybrid.fake.seed(&added.value(), b"new");
    let flushes = Arc::new(AtomicUsize::new(0));
    hybrid.state_atomics.set_should_fail({
        let flushes = Arc::clone(&flushes);
        move || {
            flushes.fetch_add(1, Ordering::SeqCst);
            false
        }
    });

    let mut events = Vec::new();
    let io = ObjectIo::new().unwrap();
    hybrid
        .poll_once(|path| {
            // The bridge trips in debug if a callback is delivered under the apply lock.
            io.run(ready(()));
            let persisted = plainbase_objectstore::MirrorState::new(hybrid.state_file.clone());
            assert_eq!(persisted.etag_of(&added).as_deref(), Some(etag.as_str()));
            assert_eq!(persisted.etag_of(&stale), None);
            assert!(!hybrid.mirror_root.join(stale.value()).exists());
            events.push(path.clone());
            Ok(())
        })
        .unwrap();

    assert_eq!(events, [added, stale]);
    assert_eq!(flushes.load(Ordering::SeqCst), 1);
}

#[test]
fn sixteen_changes_fold_to_one_overflow_callback() {
    let hybrid = HybridFixture::default();
    for index in 0..15 {
        hybrid.fake.seed(&format!("page-{index:02}.md"), b"before");
    }
    let mut events = Vec::new();
    hybrid
        .poll_once(|path| {
            events.push(path.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(events.len(), 15);

    for index in 0..16 {
        hybrid.fake.seed(&format!("page-{index:02}.md"), b"after");
    }
    events.clear();
    hybrid
        .poll_once(|path| {
            events.push(path.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(events, [<dyn ContentStore>::overflow()]);
}

#[test]
fn a_save_between_a_poll_apply_and_its_scan_leaves_one_spelling_and_no_stale_base() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    hybrid.hydrate(false).unwrap();
    // A full-budget declaration gives the folder's key a chunk of its own, applied before z.md.
    hybrid.fake.set_declared_size_of(|key, size| {
        Some(if key == "cafe\u{301}/a.md" {
            FETCH_BYTE_BUDGET
        } else {
            size
        })
    });
    hybrid.fake.seed("cafe\u{301}/a.md", b"v1");
    hybrid.fake.seed("z.md", b"z");
    let held = Arc::new(HeldRequest::default());
    hybrid.fake.set_before_get({
        let held = Arc::clone(&held);
        move |key| {
            if key == "z.md" {
                held.future()
            } else {
                Box::pin(ready(Ok(())))
            }
        }
    });
    let page = path("caf\u{e9}/a.md");

    thread::scope(|scope| {
        let poll = scope.spawn(|| hybrid.poll_once(|_| Ok(())).unwrap());
        let entered = held.entered.wait(FIVE_SECONDS);
        let first = hybrid
            .store
            .compare_and_swap_write(&page, &hash(b"v1"), b"v2", &hash);
        held.release();
        assert!(entered);
        poll.join().unwrap();
        assert_eq!(
            first,
            CasResult::Written {
                new_hash: hash(b"v2")
            }
        );
    });

    assert_eq!(sorted_names(&hybrid.mirror_root), [CAFE_DECOMPOSED, "z.md"]);
    let scan = hybrid.store.scan().unwrap();
    assert!(scan.issues.is_empty(), "{:?}", scan.issues);
    let second = hybrid
        .store
        .compare_and_swap_write(&page, &hash(b"v1"), b"v3", &hash);
    assert!(
        matches!(&second, CasResult::Mismatch { current_hash: Some(current), .. } if *current == hash(b"v2")),
        "{second:?}"
    );
    assert_eq!(
        hybrid.fake.current_bytes("cafe\u{301}/a.md").as_deref(),
        Some(b"v2".as_slice())
    );
}

#[derive(Default)]
struct HeldRequest {
    entered: Latch,
    disposed: Latch,
    release: Mutex<(bool, Option<Waker>)>,
}

impl HeldRequest {
    fn future(self: &Arc<Self>) -> ObjectFuture<'static, ()> {
        struct Disposed(Arc<HeldRequest>);
        impl Drop for Disposed {
            fn drop(&mut self) {
                self.0.disposed.release();
            }
        }

        let disposed = Disposed(Arc::clone(self));
        Box::pin(async move {
            poll_fn(|cx| {
                let mut state = disposed.0.release.lock().unwrap();
                if state.0 {
                    return Poll::Ready(Ok(()));
                }
                state.1 = Some(cx.waker().clone());
                disposed.0.entered.release();
                Poll::Pending
            })
            .await
        })
    }

    fn release(&self) {
        let mut state = self.release.lock().unwrap();
        state.0 = true;
        if let Some(waker) = state.1.take() {
            waker.wake();
        }
    }
}

fn close_while_held(watch: &ObjectWatchHandle, held: &HeldRequest) -> Duration {
    thread::scope(|scope| {
        let (done, result) = mpsc::channel();
        let started = Instant::now();
        scope.spawn(move || {
            let _ = done.send(watch.close());
        });
        let closed = result.recv_timeout(Duration::from_secs(2));
        let elapsed = started.elapsed();
        // Release even on a regression so the scoped closer can finish during test teardown.
        held.release();
        closed.unwrap().unwrap();
        elapsed
    })
}
