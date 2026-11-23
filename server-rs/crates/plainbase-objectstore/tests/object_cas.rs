pub mod support;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use plainbase_domain::content::{CasResult, TreePath};
use plainbase_domain::service::CitationFactory;
use plainbase_fs::LocalContentStore;
use plainbase_objectstore::MirrorState;
use support::hybrid_fixture::{HybridFixture, HybridFixtureOptions};

fn hash(bytes: &[u8]) -> String {
    CitationFactory.content_hash(bytes)
}

fn path(name: &str) -> TreePath {
    TreePath::require(name).unwrap()
}

fn written(bytes: &[u8]) -> CasResult {
    CasResult::Written {
        new_hash: hash(bytes),
    }
}

fn mismatch(bytes: &[u8]) -> CasResult {
    CasResult::Mismatch {
        current_bytes: Some(bytes.to_vec()),
        current_hash: Some(hash(bytes)),
    }
}

fn assert_unreadable(result: CasResult, expected_cause: &str, expected_mutation: bool) {
    let CasResult::Unreadable {
        cause,
        target_mutated,
    } = result
    else {
        panic!("expected Unreadable, got {result:?}");
    };
    assert_eq!(target_mutated, expected_mutation, "{cause}");
    assert!(cause.contains(expected_cause), "{cause}");
}

#[test]
fn conflict_status_compare_and_swap_write_a_never_indexed_path_deleted_on_both() {
    for conflict_status in [409, 412] {
        let hybrid = HybridFixture::with_options(HybridFixtureOptions {
            conflict_status,
            ..HybridFixtureOptions::default()
        });
        let root = tempfile::tempdir().unwrap();
        let oracle = LocalContentStore::new(root.path().to_path_buf()).unwrap();
        let path = path("never-existed.md");

        let observed = hybrid
            .store
            .compare_and_swap_write(&path, "any", b"x", &hash);
        let expected = oracle
            .compare_and_swap_write(&path, "any", b"x", &hash)
            .unwrap();

        assert_eq!(observed, expected, "provider {conflict_status}");
        assert_eq!(observed, CasResult::Deleted);
        assert_eq!(hybrid.fake.get_count(), 1);
        assert_eq!(hybrid.fake.put_count(), 0);
    }
}

#[test]
fn q8a_cas_the_put_threw_ambiguously_but_did_not_land_etag_prior_unreadable_false() {
    let hybrid = HybridFixture::default();
    let path = path("q8a-not-landed.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.fake.fail_put_before_apply(&key);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_unreadable(result, "simulated ambiguous PUT failure", false);
    assert_eq!(
        hybrid.fake.current_bytes(&key).as_deref(),
        Some(b"v1".as_slice())
    );
    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(hybrid.fake.head_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 0);
}

#[test]
fn q8a_cas_the_put_threw_ambiguously_but_did_land_our_own_bytes_written_apply_completes() {
    let hybrid = HybridFixture::default();
    let path = path("q8a-landed.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.fake.fail_put_after_apply(&key);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_eq!(result, written(b"v2"));
    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(b"v2".as_slice())
    );
    assert_eq!(hybrid.state.etag_of(&path), hybrid.fake.current_etag(&key));
    assert_eq!(hybrid.fake.head_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 1);
}

#[test]
fn q8a_cas_the_put_threw_ambiguously_and_an_external_writers_bytes_are_what_the_bucket_now_holds_mismatch_the_external_bytes_healing_the_mirror()
 {
    let hybrid = HybridFixture::default();
    let path = path("q8a-external-winner.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let external = b"external wins";
    // Leave the original ETag in the mirror so HEAD sees that the bucket changed.
    hybrid.fake.seed(&key, external);
    hybrid.fake.fail_put_before_apply(&key);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"our bytes", &hash);

    assert_eq!(result, mismatch(external));
    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(external.as_slice())
    );
    assert_eq!(hybrid.fake.head_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 1);
}

#[test]
fn q8a_cas_the_disambiguating_read_back_itself_fails_outcome_unknown_mark_retained_target_mutated_true()
 {
    let hybrid = HybridFixture::default();
    let path = path("q8a-unknown.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.fake.fail_put_before_apply(&key);
    hybrid.fake.fail_next_head.store(true, Ordering::SeqCst);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_unreadable(result, "outcome_unknown: simulated HEAD-only failure", true);
    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(hybrid.fake.head_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 0);
}

#[test]
fn ambiguous_put_followed_by_failed_get_keeps_the_target_possibly_mutated() {
    let hybrid = HybridFixture::default();
    let path = path("get-failed.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let prior_etag = hybrid.state.etag_of(&path);
    hybrid.fake.fail_put_after_apply(&key);
    hybrid.fake.fail_next_get_for(&key);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(hybrid.fake.head_calls(&key), 1);
    assert_eq!(hybrid.fake.get_count(), 1);
    assert_eq!(
        hybrid.fake.current_bytes(&key).as_deref(),
        Some(b"v2".as_slice())
    );
    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(b"v1".as_slice())
    );
    assert_eq!(hybrid.state.etag_of(&path), prior_etag);
    assert_unreadable(
        result,
        "outcome_unknown: simulated one-shot GET failure",
        true,
    );
}

#[test]
fn map_absent_cas_a_a_cache_miss_read_back_agrees_with_base_hash_and_the_put_succeeds_written() {
    let hybrid = HybridFixture::default();
    let path = path("map-absent-written.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    hybrid.state.invalidate(&path);
    let key = hybrid.mirror.resolve_repo_relative_path(&path);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_eq!(result, written(b"v2"));
    assert!(hybrid.state.etag_of(&path).is_some());
    assert_eq!(hybrid.state.etag_of(&path), hybrid.fake.current_etag(&key));
    assert_eq!(hybrid.fake.get_count(), 1);
    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(
        hybrid.fake.put_options(),
        [(Some("text/markdown".to_owned()), None)]
    );
}

#[test]
fn map_absent_cas_b_a_concurrent_writer_lands_strictly_between_our_read_back_and_our_conditional_put_a_genuine_precondition_failed_not_just_a_pre_put_base_hash_mismatch_mismatch_bucket_bytes()
 {
    for conflict_status in [409, 412] {
        let hybrid = HybridFixture::with_options(HybridFixtureOptions {
            conflict_status,
            ..HybridFixtureOptions::default()
        });
        let path = path("map-absent-precondition.md");
        hybrid.seed_existing(&path, b"v1").unwrap();
        hybrid.state.invalidate(&path);
        let key = hybrid.mirror.resolve_repo_relative_path(&path);
        let external = b"concurrent write";
        let bucket = Arc::downgrade(&hybrid.fake);
        let calls = AtomicUsize::new(0);
        hybrid.fake.set_on_network_op(move || {
            // Let the original GET and base comparison succeed, then race the conditional PUT.
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                bucket.upgrade().unwrap().seed(&key, external);
            }
        });

        let result = hybrid
            .store
            .compare_and_swap_write(&path, &hash(b"v1"), b"our bytes", &hash);

        assert_eq!(result, mismatch(external), "provider {conflict_status}");
        assert_eq!(
            hybrid.store.read(&path).unwrap().as_deref(),
            Some(external.as_slice())
        );
        assert_eq!(hybrid.fake.put_count(), 1);
        assert_eq!(hybrid.fake.get_count(), 2);
    }
}

#[test]
fn map_absent_cas_c_the_cache_miss_read_back_get_itself_throws_unreadable_target_mutated_false_never_npe()
 {
    let hybrid = HybridFixture::default();
    let path = path("map-absent-unreadable.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    hybrid.state.invalidate(&path);
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_unreadable(result, "simulated connection refusal", false);
    assert_eq!(hybrid.fake.get_count(), 1);
    assert_eq!(hybrid.fake.put_count(), 0);
}

#[test]
fn q8b_post_stored_mirror_write_failure_entry_absent_mark_retained_unreadable_true_tagged_immediate_reconcile_heals_and_a_subsequent_honest_re_save_precondition_fails_never_a_lost_update()
 {
    let hybrid = HybridFixture::default();
    let path = path("q8b-cas.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    hybrid.mirror_atomics.fail_first(2);
    let state = Arc::clone(&hybrid.state);
    let state_file = hybrid.state_file.clone();
    let reconcile_path = path.clone();
    hybrid.fake.set_on_get_key(move |_| {
        assert_eq!(state.etag_of(&reconcile_path), None);
        assert_eq!(
            MirrorState::new(state_file.clone()).etag_of(&reconcile_path),
            None
        );
    });

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_unreadable(result, "durable_but_unmirrored:", true);
    assert!(hybrid.state.etag_of(&path).is_some());
    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(b"v2".as_slice())
    );
    assert_eq!(hybrid.fake.get_count(), 1);

    let retry = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"yet another", &hash);
    assert_eq!(retry, mismatch(b"v2"));
    assert_eq!(
        hybrid.fake.put_count(),
        1,
        "stale bytes must fail before PUT"
    );
}

#[test]
fn q8b_retry_honesty_end_to_end_a_client_retry_with_the_same_base_hash_after_a_mirror_apply_failure_heals_via_get_fails_the_base_compare_and_resolves_mismatch_current_bytes_the_clients_own_submitted_bytes_then_a_rebased_follow_up_save_no_ops_to_success()
 {
    let hybrid = HybridFixture::default();
    let path = path("q8b-retry-honesty.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let submitted = b"the client's own bytes";
    hybrid.mirror_atomics.fail_first(2);

    let first = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), submitted, &hash);
    assert_unreadable(first, "durable_but_unmirrored:", true);
    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(submitted.as_slice())
    );

    let retry = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), submitted, &hash);
    assert_eq!(retry, mismatch(submitted));

    let rebased = hybrid
        .store
        .compare_and_swap_write(&path, &hash(submitted), submitted, &hash);
    assert_eq!(rebased, written(submitted));
}

#[test]
fn blocking_3_a_mirror_read_io_exception_on_the_cas_state_hit_path_is_handled_typed_it_recovers_via_the_bucket_authority_instead_of_escaping_untyped_after_write_pipelines_write_ahead_dirty_mark()
 {
    use std::os::unix::fs::PermissionsExt;

    let hybrid = HybridFixture::default();
    let path = path("readfault.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let on_disk = hybrid.mirror_root.join(key);
    fs::set_permissions(&on_disk, fs::Permissions::from_mode(0o000)).unwrap();
    match fs::read(&on_disk) {
        // A privileged process can read mode 000. The fault requires ordinary access checks.
        Ok(_) => return,
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied),
    }
    assert!(hybrid.mirror.read(&path).is_err());

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_eq!(result, written(b"v2"));
    assert_eq!(hybrid.fake.get_count(), 1);
}

#[test]
fn blocking_q8b_where_both_the_mirror_write_and_the_subsequent_mirror_state_persist_fault_a_full_disk_still_returns_a_typed_unreadable_durable_but_unmirrored_target_mutated_true_never_an_escaped_500()
 {
    let hybrid = HybridFixture::default();
    let path = path("q8b-persist.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let persisted_before = fs::read(&hybrid.state_file).unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.mirror_atomics.fail_always();
    hybrid.state_atomics.fail_always();

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_unreadable(result, "durable_but_unmirrored:", true);
    assert_eq!(hybrid.state.etag_of(&path), None);
    assert_eq!(fs::read(&hybrid.state_file).unwrap(), persisted_before);
    assert_eq!(
        hybrid.fake.current_bytes(&key).as_deref(),
        Some(b"v2".as_slice())
    );
}

#[test]
fn outage_cas_on_an_outage_unreadable_target_mutated_false_the_frozen_retryable_503() {
    let hybrid = HybridFixture::default();
    let path = path("cas-outage.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_unreadable(result, "simulated connection refusal", false);
    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(hybrid.fake.head_count(), 0);
    assert_eq!(hybrid.fake.get_count(), 0);
}

#[test]
fn get_heal_apply_failure_map_absent_cas_whose_read_back_heal_write_throws_still_resolves_correctly_no_npe()
 {
    let hybrid = HybridFixture::default();
    let path = path("map-absent-heal-fails.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.fake.seed(&key, b"v1");
    hybrid.mirror.write_mirror(&path, b"v1").unwrap();
    hybrid.mirror.scan().unwrap();
    assert_eq!(hybrid.state.etag_of(&path), None);
    // Only the GET heal fails. The conditional PUT and its guarded apply can still succeed.
    hybrid.mirror_atomics.fail_first(2);

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"v2", &hash);

    assert_eq!(result, written(b"v2"));
    assert_eq!(
        hybrid.mirror.read(&path).unwrap().as_deref(),
        Some(b"v2".as_slice())
    );
    assert_eq!(hybrid.state.etag_of(&path), hybrid.fake.current_etag(&key));
}

#[test]
fn precondition_read_back_heal_failure_mismatch_still_serves_the_authoritative_bucket_bytes_entry_stays_absent()
 {
    let hybrid = HybridFixture::default();
    let path = path("precondition-heal-fails.md");
    hybrid.seed_existing(&path, b"v1").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let external = b"external write";
    hybrid.fake.seed(&key, external);
    hybrid.mirror_atomics.fail_always();

    let result = hybrid
        .store
        .compare_and_swap_write(&path, &hash(b"v1"), b"our bytes", &hash);

    assert_eq!(result, mismatch(external));
    assert_eq!(hybrid.state.etag_of(&path), None);
    assert_eq!(
        MirrorState::new(hybrid.state_file.clone()).etag_of(&path),
        None
    );
    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 1);
}
