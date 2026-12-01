pub mod support;

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use plainbase_domain::content::TreePath;
use plainbase_objectstore::{ChunkFetchError, ChunkFetchOutcome, MirrorListedEntry};

use support::hybrid_fixture::{HybridFixture, HybridFixtureOptions};

fn entries(
    keys: impl IntoIterator<Item = char>,
    declared_size: i64,
) -> Vec<(char, MirrorListedEntry)> {
    keys.into_iter()
        .map(|key| {
            (
                key,
                MirrorListedEntry {
                    raw_relative: key.to_string(),
                    etag: format!("\"e-{key}\""),
                    declared_size: Some(declared_size),
                },
            )
        })
        .collect()
}

fn tag(outcome: &ChunkFetchOutcome<char>) -> &'static str {
    match outcome {
        ChunkFetchOutcome::Fetched { .. } => "fetched",
        ChunkFetchOutcome::Absent { .. } => "absent",
        ChunkFetchOutcome::Failed { .. } => "failed",
        ChunkFetchOutcome::Deferred { .. } => "deferred",
    }
}

#[test]
fn f1_the_counter_closes_a_chunk_at_exactly_the_budget_over_fetched_bytes_and_not_declared_ones() {
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        key_prefix: "root/".into(),
        ..HybridFixtureOptions::default()
    });
    for key in 'a'..='c' {
        hybrid.fake.seed(&format!("root/{key}"), &[0; 100]);
    }

    // At 200 bytes only `>=` defers the third GET. At 150 bytes both `>` and `>=` defer it.
    let outcomes = hybrid
        .store
        .fetch_chunk_bounded(entries('a'..='c', 0), 1, 200, None, |_, _| {
            panic!("GET should succeed");
        })
        .unwrap();
    assert_eq!(
        outcomes.iter().map(tag).collect::<Vec<_>>(),
        ["fetched", "fetched", "deferred"]
    );
    assert_eq!(hybrid.fake.get_count(), 2);
}

#[test]
fn f2_a_404_and_a_failure_count_nothing_toward_the_budget_and_neither_is_deferred() {
    let hybrid = HybridFixture::default();
    hybrid.fake.fail_next_get_for("b");
    hybrid.fake.seed("c", &[0; 100]);
    let failures = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&failures);

    let outcomes = hybrid
        .store
        .fetch_chunk_bounded(entries('a'..='c', 100), 1, 150, None, move |key, error| {
            observed.lock().unwrap().push((*key, error));
        })
        .unwrap();
    // The counter is still 0 when "c" fetches because the 404 and the error retained no bytes.
    assert_eq!(
        outcomes.iter().map(tag).collect::<Vec<_>>(),
        ["absent", "failed", "fetched"]
    );
    let failures = failures.lock().unwrap();
    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].0, 'b');
    assert!(matches!(
        &failures[0].1,
        plainbase_objectstore::ClientError::ObjectStore(error)
            if error.message() == "simulated one-shot GET failure: b"
    ));
}

#[test]
fn f3_no_entry_is_lost_or_duplicated_across_the_fetch_defer_split() {
    let hybrid = HybridFixture::default();
    for key in ('a'..='h').filter(|&key| key != 'b') {
        hybrid.fake.seed(&key.to_string(), &[0; 100]);
    }
    hybrid.fake.fail_next_get_for("d");

    let outcomes = hybrid
        .store
        .fetch_chunk_bounded(entries('a'..='h', 0), 1, 250, None, |_, _| {})
        .unwrap();
    let keys: String = outcomes
        .iter()
        .map(|outcome| match outcome {
            ChunkFetchOutcome::Fetched { entry, .. } | ChunkFetchOutcome::Deferred { entry } => {
                entry.0
            }
            ChunkFetchOutcome::Absent { key } | ChunkFetchOutcome::Failed { key } => *key,
        })
        .collect();
    assert_eq!(keys, "abcdefgh");
}

#[test]
fn f6_poll_once_under_the_same_misdeclaring_provider_converges_within_one_cycle() {
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        fetch_byte_budget: 150,
        ..HybridFixtureOptions::default()
    });
    let paths = ["a.md", "b.md", "c.md"].map(|key| TreePath::require(key).unwrap());
    for path in &paths {
        hybrid
            .fake
            .seed(&hybrid.mirror.resolve_repo_relative_path(path), &[0; 100]);
    }
    hybrid.fake.set_declared_size_of(|_, _| Some(0));
    let first_file = hybrid.mirror_root.join("a.md");
    let saw_prior_apply = Arc::new(AtomicBool::new(false));
    hybrid.fake.set_on_get_key({
        let saw_prior_apply = Arc::clone(&saw_prior_apply);
        move |key| {
            if key == "c.md" {
                saw_prior_apply.store(first_file.exists(), Ordering::SeqCst);
            }
        }
    });
    let mut events = Vec::new();

    hybrid
        .poll_once(|path| {
            events.push(path.clone());
            Ok(())
        })
        .unwrap();

    assert!(saw_prior_apply.load(Ordering::SeqCst));
    for path in &paths {
        assert!(
            hybrid
                .mirror_root
                .join(hybrid.mirror.resolve_repo_relative_path(path))
                .is_file()
        );
        assert!(hybrid.state.etag_of(path).is_some());
    }
    assert_eq!(events, paths);
}

#[test]
fn f6b_the_polls_404_silent_drop_survives_the_shared_helper_and_the_next_cycle_reconciles_it() {
    let hybrid = HybridFixture::default();
    let path = TreePath::require("moves.md").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let file = hybrid.mirror_root.join(&key);
    hybrid.seed_existing(&path, b"v1").unwrap();
    let v1_etag = hybrid.state.etag_of(&path);
    hybrid.fake.seed(&key, b"v2");
    hybrid.fake.set_on_get_key({
        let fake = Arc::downgrade(&hybrid.fake);
        move |candidate| {
            if candidate == key {
                fake.upgrade().unwrap().remove(&key);
            }
        }
    });
    let mut events = Vec::new();
    hybrid
        .poll_once(|path| {
            events.push(path.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(hybrid.state.etag_of(&path), v1_etag);
    assert_eq!(fs::read(&file).unwrap(), b"v1");
    assert!(events.is_empty());

    hybrid.fake.set_on_get_key(|_| {});
    hybrid
        .poll_once(|path| {
            events.push(path.clone());
            Ok(())
        })
        .unwrap();
    assert!(!file.try_exists().unwrap());
    assert_eq!(hybrid.state.etag_of(&path), None);
    assert_eq!(events, [path]);
}

#[test]
fn invalid_fetch_limits_refuse_before_any_get() {
    let hybrid = HybridFixture::default();
    for budget in [-1, 0] {
        let error = hybrid
            .store
            .fetch_chunk_bounded(entries('a'..='a', 0), 1, budget, None, |_, _| {})
            .unwrap_err();
        assert!(matches!(error, ChunkFetchError::InvalidByteBudget(value) if value == budget));
        assert_eq!(
            error.to_string(),
            format!("fetch byte budget must be at least 1 byte, was {budget}")
        );
    }
    let error = hybrid
        .store
        .fetch_chunk_bounded(entries('a'..='a', 0), 0, 1, None, |_, _| {})
        .unwrap_err();
    assert!(matches!(error, ChunkFetchError::InvalidParallelism(0)));
    assert_eq!(
        error.to_string(),
        "Semaphore should have at least 1 permit, but had 0"
    );
    assert_eq!(hybrid.fake.get_count(), 0);
}
