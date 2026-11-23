pub mod support;

use std::sync::{Arc, Mutex};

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
