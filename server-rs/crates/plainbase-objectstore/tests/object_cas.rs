pub mod support;

use std::fs;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use plainbase_domain::content::{CasResult, ContentEntry, CreateResult, TreePath};
use plainbase_domain::principal::grant_for_tests;
use plainbase_domain::service::CitationFactory;
use plainbase_fs::{LocalContentStore, close_file};
use plainbase_objectstore::MirrorState;
use support::hybrid_fixture::{HybridFixture, HybridFixtureOptions, folds_nfc_names, sorted_names};

fn hash(bytes: &[u8]) -> String {
    CitationFactory.content_hash(bytes)
}

fn path(name: &str) -> TreePath {
    TreePath::require(name).unwrap()
}

fn created(bytes: &[u8]) -> CreateResult {
    CreateResult::Created {
        new_hash: hash(bytes),
    }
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

fn oracle_pair(conflict_status: i32) -> (HybridFixture, tempfile::TempDir, LocalContentStore) {
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        conflict_status,
        ..HybridFixtureOptions::default()
    });
    let root = tempfile::tempdir().unwrap();
    let oracle = LocalContentStore::new(root.path().to_path_buf()).unwrap();
    (hybrid, root, oracle)
}

#[test]
fn conflict_status_scan_read_list_membership_hybrid_a_bare_local_content_store_over_the_same_bytes()
{
    for conflict_status in [409, 412] {
        let (hybrid, _root, oracle) = oracle_pair(conflict_status);
        let path = path("guide.md");
        let bytes = b"# Hello\n\nbody.\n";
        assert_eq!(
            hybrid.store.create_exclusive(&path, bytes, &hash),
            created(bytes)
        );
        assert_eq!(
            oracle.create_exclusive(&path, bytes, &hash).unwrap(),
            created(bytes)
        );

        let hybrid_paths: Vec<_> = hybrid
            .store
            .scan()
            .unwrap()
            .files
            .into_iter()
            .map(|file| file.path)
            .collect();
        let oracle_paths: Vec<_> = oracle
            .scan()
            .unwrap()
            .files
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert_eq!(
            hybrid_paths, oracle_paths,
            "scan membership for provider {conflict_status}"
        );
        assert_eq!(oracle_paths.as_slice(), std::slice::from_ref(&path));
        let observed = hybrid.store.read(&path).unwrap();
        let expected = oracle.read(&path).unwrap();
        assert_eq!(
            observed, expected,
            "read bytes for provider {conflict_status}"
        );
        assert_eq!(expected.as_deref(), Some(bytes.as_slice()));
        let hybrid_entries = hybrid.store.list(None);
        let oracle_entries = oracle.list(None);
        let hybrid_paths: Vec<_> = hybrid_entries.iter().map(ContentEntry::path).collect();
        let oracle_paths: Vec<_> = oracle_entries.iter().map(ContentEntry::path).collect();
        assert_eq!(
            hybrid_paths, oracle_paths,
            "list membership for provider {conflict_status}"
        );
        assert_eq!(oracle_paths, [&path]);
    }
}

#[test]
fn conflict_status_create_exclusive_fresh_create_created_on_both_a_second_create_exists_path_on_both()
 {
    for conflict_status in [409, 412] {
        let (hybrid, _root, oracle) = oracle_pair(conflict_status);
        let path = path("fresh.md");
        let bytes = b"# fresh\n";

        let observed = hybrid.store.create_exclusive(&path, bytes, &hash);
        let expected = oracle.create_exclusive(&path, bytes, &hash).unwrap();
        assert_eq!(
            observed, expected,
            "fresh create for provider {conflict_status}"
        );
        assert_eq!(observed, created(bytes));

        let observed = hybrid.store.create_exclusive(&path, b"different", &hash);
        let expected = oracle.create_exclusive(&path, b"different", &hash).unwrap();
        assert_eq!(
            observed, expected,
            "second create for provider {conflict_status}"
        );
        assert_eq!(observed, CreateResult::Exists { path });
    }
}

#[test]
fn conflict_status_create_exclusive_a_dot_prefixed_segment_is_rejected_identically_on_both() {
    for conflict_status in [409, 412] {
        let (hybrid, _root, oracle) = oracle_pair(conflict_status);
        let path = path(".hidden/page.md");

        let observed = hybrid.store.create_exclusive(&path, b"x", &hash);
        let expected = oracle.create_exclusive(&path, b"x", &hash).unwrap();

        assert_eq!(observed, expected, "provider {conflict_status}");
        assert!(
            matches!(observed, CreateResult::Rejected { .. }),
            "{observed:?}"
        );
    }
}

#[test]
fn conflict_status_create_exclusive_an_nfc_equivalent_sibling_already_reconciled_into_the_mirror_the_externally_minted_nfd_key_shape_is_exists_the_requested_path_on_both()
 {
    for conflict_status in [409, 412] {
        let (hybrid, root, oracle) = oracle_pair(conflict_status);
        for dir in [hybrid.mirror_root.as_path(), root.path()] {
            // Write the raw name directly to reproduce a decomposed file left by reconciliation.
            let mut file = fs::File::create(dir.join("cafe\u{0301}.md")).unwrap();
            file.write_all(b"nfd body").unwrap();
            close_file(file).unwrap();
        }
        hybrid.mirror.scan().unwrap();
        oracle.scan().unwrap();
        let path = path("caf\u{00e9}.md");

        let observed = hybrid.store.create_exclusive(&path, b"new", &hash);
        let expected = oracle.create_exclusive(&path, b"new", &hash).unwrap();

        assert_eq!(observed, expected, "provider {conflict_status}");
        assert_eq!(observed, CreateResult::Exists { path });
    }
}

fn seed_cas_base(
    hybrid: &HybridFixture,
    oracle: &LocalContentStore,
    path: &TreePath,
    original: &[u8],
) {
    hybrid.seed_existing(path, original).unwrap();
    assert_eq!(
        oracle.create_exclusive(path, original, &hash).unwrap(),
        created(original)
    );
    // CAS reads against the indexed snapshot, which the local create does not refresh.
    oracle.scan().unwrap();
}

#[test]
fn conflict_status_compare_and_swap_write_matching_base_hash_written_on_both_the_mirror_gains_the_new_bytes()
 {
    for conflict_status in [409, 412] {
        let (hybrid, _root, oracle) = oracle_pair(conflict_status);
        let path = path("cas.md");
        let original = b"v1";
        let updated = b"v2";
        seed_cas_base(&hybrid, &oracle, &path, original);
        let base_hash = hash(original);

        let observed = hybrid
            .store
            .compare_and_swap_write(&path, &base_hash, updated, &hash);
        let expected = oracle
            .compare_and_swap_write(&path, &base_hash, updated, &hash)
            .unwrap();

        assert_eq!(observed, expected, "provider {conflict_status}");
        assert_eq!(observed, written(updated));
        let observed = hybrid.store.read(&path).unwrap();
        assert_eq!(observed, oracle.read(&path).unwrap());
        assert_eq!(observed.as_deref(), Some(updated.as_slice()));
    }
}

#[test]
fn conflict_status_compare_and_swap_write_a_stale_base_hash_mismatch_current_bytes_current_hash_on_both()
 {
    for conflict_status in [409, 412] {
        let (hybrid, _root, oracle) = oracle_pair(conflict_status);
        let path = path("stale.md");
        let original = b"v1";
        seed_cas_base(&hybrid, &oracle, &path, original);

        let observed =
            hybrid
                .store
                .compare_and_swap_write(&path, "not-the-real-hash", b"v2", &hash);
        let expected = oracle
            .compare_and_swap_write(&path, "not-the-real-hash", b"v2", &hash)
            .unwrap();

        assert_eq!(observed, expected, "provider {conflict_status}");
        assert_eq!(observed, mismatch(original));
    }
}

#[test]
fn conflict_status_compare_and_swap_write_a_never_indexed_path_deleted_on_both() {
    for conflict_status in [409, 412] {
        let (hybrid, _root, oracle) = oracle_pair(conflict_status);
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
fn conflict_status_compare_and_swap_write_over_a_mirror_state_cache_miss_invalidated_entry_still_resolves_the_oracle_via_the_map_absent_read_back_seam()
 {
    for conflict_status in [409, 412] {
        let (hybrid, _root, oracle) = oracle_pair(conflict_status);
        let path = path("healed.md");
        let original = b"v1";
        let updated = b"v2";
        seed_cas_base(&hybrid, &oracle, &path, original);
        assert!(hybrid.state.etag_of(&path).is_some());
        hybrid.state.invalidate(&path);
        let base_hash = hash(original);

        let observed = hybrid
            .store
            .compare_and_swap_write(&path, &base_hash, updated, &hash);
        let expected = oracle
            .compare_and_swap_write(&path, &base_hash, updated, &hash)
            .unwrap();

        assert_eq!(observed, expected, "provider {conflict_status}");
        assert_eq!(observed, written(updated));
        assert_eq!(hybrid.fake.get_count(), 1);
    }
}

fn asset_oracle(check: impl FnOnce(&HybridFixture, &LocalContentStore)) {
    let (hybrid, _root, oracle) = oracle_pair(412);
    let page = path("guides/index.md");
    let body = b"# Guides\n";
    // Asset writes require the parent directory to exist before the call.
    hybrid.seed_existing(&page, body).unwrap();
    assert_eq!(
        oracle.create_exclusive(&page, body, &hash).unwrap(),
        created(body)
    );
    oracle.scan().unwrap();
    check(&hybrid, &oracle);
}

#[test]
fn write_asset_exclusive_created_a_valid_asset_into_an_existing_folder_the_oracle_created_same_hash()
 {
    asset_oracle(|hybrid, oracle| {
        let asset = path("guides/diagram.png");
        let bytes = b"PNGDATA";
        let grant = grant_for_tests();

        let observed = hybrid
            .store
            .write_asset_exclusive(&grant, &asset, bytes, &hash);
        let expected = oracle
            .write_asset_exclusive(&grant, &asset, bytes, &hash)
            .unwrap();

        assert_eq!(observed, expected);
        assert_eq!(observed, created(bytes));
    });
}

#[test]
fn write_asset_exclusive_exists_a_second_write_of_the_same_asset_the_oracle_exists_no_clobber() {
    asset_oracle(|hybrid, oracle| {
        let asset = path("guides/diagram.png");
        let grant = grant_for_tests();
        let first = b"first";
        assert_eq!(
            hybrid
                .store
                .write_asset_exclusive(&grant, &asset, first, &hash),
            created(first)
        );
        assert_eq!(
            oracle
                .write_asset_exclusive(&grant, &asset, first, &hash)
                .unwrap(),
            created(first)
        );

        let observed = hybrid
            .store
            .write_asset_exclusive(&grant, &asset, b"second", &hash);
        let expected = oracle
            .write_asset_exclusive(&grant, &asset, b"second", &hash)
            .unwrap();

        assert_eq!(observed, expected);
        assert_eq!(
            observed,
            CreateResult::Exists {
                path: asset.clone()
            }
        );
        hybrid.store.scan().unwrap();
        oracle.scan().unwrap();
        let key = hybrid.mirror.resolve_repo_relative_path(&asset);
        assert_eq!(
            hybrid.fake.current_bytes(&key).as_deref(),
            Some(first.as_slice())
        );
        assert_eq!(
            hybrid.store.read(&asset).unwrap().as_deref(),
            Some(first.as_slice())
        );
        assert_eq!(
            oracle.read(&asset).unwrap().as_deref(),
            Some(first.as_slice())
        );
    });
}

#[test]
fn write_asset_exclusive_parent_missing_an_asset_into_a_non_existent_folder_the_oracle_parent_missing()
 {
    asset_oracle(|hybrid, oracle| {
        let asset = path("nope/orphan.png");
        let grant = grant_for_tests();

        let observed = hybrid
            .store
            .write_asset_exclusive(&grant, &asset, b"x", &hash);
        let expected = oracle
            .write_asset_exclusive(&grant, &asset, b"x", &hash)
            .unwrap();

        assert_eq!(observed, expected);
        assert_eq!(observed, CreateResult::ParentMissing);
    });
}

#[test]
fn write_asset_exclusive_rejected_a_scan_skipped_dot_prefixed_asset_name_the_oracle_rejected() {
    asset_oracle(|hybrid, oracle| {
        let asset = path("guides/.hidden.png");
        let grant = grant_for_tests();

        let observed = hybrid
            .store
            .write_asset_exclusive(&grant, &asset, b"x", &hash);
        let expected = oracle
            .write_asset_exclusive(&grant, &asset, b"x", &hash)
            .unwrap();

        assert!(
            matches!(observed, CreateResult::Rejected { .. }),
            "{observed:?}"
        );
        assert!(
            matches!(expected, CreateResult::Rejected { .. }),
            "{expected:?}"
        );
    });
}

#[test]
fn cas_the_put_threw_ambiguously_but_did_not_land_etag_prior_unreadable_false() {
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
fn cas_the_put_threw_ambiguously_but_did_land_our_own_bytes_written_apply_completes() {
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
fn cas_the_put_threw_ambiguously_and_an_external_writers_bytes_are_what_the_bucket_now_holds_mismatch_the_external_bytes_healing_the_mirror()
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
fn cas_the_disambiguating_read_back_itself_fails_outcome_unknown_mark_retained_target_mutated_true()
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
fn post_stored_mirror_write_failure_entry_absent_mark_retained_unreadable_true_tagged_immediate_reconcile_heals_and_a_subsequent_honest_re_save_precondition_fails_never_a_lost_update()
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
fn retry_honesty_a_same_base_hash_retry_after_a_mirror_apply_failure_reads_the_durable_bytes_gets_a_mismatch_carrying_the_clients_own_bytes_and_a_rebased_save_succeeds()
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
fn a_mirror_read_io_exception_on_the_cas_state_hit_path_is_handled_typed_it_recovers_via_the_bucket_authority_instead_of_escaping_untyped_after_write_pipelines_write_ahead_dirty_mark()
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
fn where_both_the_mirror_write_and_the_subsequent_mirror_state_persist_fault_a_full_disk_still_returns_a_typed_unreadable_durable_but_unmirrored_target_mutated_true_never_an_escaped_500()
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

#[test]
fn a_save_after_the_bucket_respells_a_folder_never_writes_the_old_key() {
    let hybrid = HybridFixture::default();
    let folds = folds_nfc_names(hybrid.temp.path());
    hybrid.fake.seed("cafe\u{301}/a.md", b"v1");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.remove("cafe\u{301}/a.md");
    hybrid.fake.seed("caf\u{e9}/a.md", b"v1");
    hybrid.poll_once(|_| Ok(())).unwrap();
    let puts = hybrid.fake.put_count();

    let result =
        hybrid
            .store
            .compare_and_swap_write(&path("caf\u{e9}/a.md"), &hash(b"v1"), b"v2", &hash);

    assert_eq!(hybrid.fake.current_bytes("cafe\u{301}/a.md"), None);
    if folds {
        assert_eq!(result, written(b"v2"));
        assert_eq!(
            hybrid.fake.current_bytes("caf\u{e9}/a.md").as_deref(),
            Some(b"v2".as_slice())
        );
        assert_eq!(
            hybrid
                .store
                .read(&path("caf\u{e9}/a.md"))
                .unwrap()
                .as_deref(),
            Some(b"v2".as_slice())
        );
    } else {
        assert!(
            matches!(
                result,
                CasResult::Unreadable {
                    target_mutated: false,
                    ..
                }
            ),
            "{result:?}"
        );
        assert_eq!(hybrid.fake.put_count(), puts);
        assert_eq!(
            hybrid.fake.current_bytes("caf\u{e9}/a.md").as_deref(),
            Some(b"v1".as_slice())
        );
    }
}

#[test]
fn a_save_after_a_respell_compares_the_bucket_bytes_not_the_old_spellings_mirror_copy() {
    let hybrid = HybridFixture::default();
    let folds = folds_nfc_names(hybrid.temp.path());
    let etag = hybrid.fake.seed("cafe\u{301}/a.md", b"v1");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.remove("cafe\u{301}/a.md");
    // The fixed ETag makes the stale record match the new key, so only the spelling check keeps
    // the old mirror bytes out of the comparison.
    hybrid.fake.seed_with_etag("caf\u{e9}/a.md", b"v2", &etag);
    hybrid.poll_once(|_| Ok(())).unwrap();

    let result =
        hybrid
            .store
            .compare_and_swap_write(&path("caf\u{e9}/a.md"), &hash(b"v1"), b"v3", &hash);

    assert!(!matches!(result, CasResult::Written { .. }), "{result:?}");
    assert_eq!(
        hybrid.fake.current_bytes("caf\u{e9}/a.md").as_deref(),
        Some(b"v2".as_slice())
    );
    if folds {
        assert!(
            matches!(&result, CasResult::Mismatch { current_hash: Some(current), .. } if *current == hash(b"v2")),
            "{result:?}"
        );
    } else {
        assert!(
            matches!(
                result,
                CasResult::Unreadable {
                    target_mutated: false,
                    ..
                }
            ),
            "{result:?}"
        );
    }
}

const NFC_PAGE: &str = "caf\u{e9}.md";
const NFD_PAGE: &str = "cafe\u{301}.md";

/// Hydrates `café.md` under its composed key, then respells that key decomposed. True where the
/// filesystem folds the two spellings into one entry.
fn respell_a_hydrated_page() -> (HybridFixture, bool) {
    let hybrid = HybridFixture::default();
    let folds = folds_nfc_names(hybrid.temp.path());
    hybrid.fake.seed(NFC_PAGE, b"v1");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.remove(NFC_PAGE);
    hybrid.fake.seed(NFD_PAGE, b"v1");
    (hybrid, folds)
}

fn assert_refused_before_any_request(hybrid: &HybridFixture, result: &CasResult, gets: i32) {
    assert!(
        matches!(
            result,
            CasResult::Unreadable {
                target_mutated: false,
                ..
            }
        ),
        "{result:?}"
    );
    assert_eq!(hybrid.fake.put_count(), 0);
    assert_eq!(hybrid.fake.get_count(), gets);
}

#[test]
fn a_save_of_a_file_the_bucket_respelled_waits_until_the_poll_fetches_the_new_spelling() {
    let (hybrid, folds) = respell_a_hydrated_page();
    hybrid.fake.fail_next_get_for(NFD_PAGE);
    hybrid.poll_once(|_| Ok(())).unwrap();
    let page = path(NFC_PAGE);
    let gets = hybrid.fake.get_count();

    let result = hybrid
        .store
        .compare_and_swap_write(&page, &hash(b"v1"), b"v2", &hash);
    let overwrite = hybrid.store.write(&page, b"v3");

    if folds {
        assert_eq!(result, written(b"v2"));
        assert!(overwrite.is_ok(), "{overwrite:?}");
        assert_eq!(
            hybrid.store.read(&page).unwrap().as_deref(),
            Some(b"v3".as_slice())
        );
        return;
    }
    assert_refused_before_any_request(&hybrid, &result, gets);
    assert!(overwrite.is_err());
    assert_eq!(sorted_names(&hybrid.mirror_root), [NFC_PAGE]);
    assert_eq!(
        hybrid.store.read(&page).unwrap().as_deref(),
        Some(b"v1".as_slice())
    );
    assert_eq!(hybrid.store.repo_relative_path(&page), NFC_PAGE);

    hybrid.poll_once(|_| Ok(())).unwrap();
    let result = hybrid
        .store
        .compare_and_swap_write(&page, &hash(b"v1"), b"v2", &hash);

    assert_eq!(result, written(b"v2"));
    assert_eq!(sorted_names(&hybrid.mirror_root), [NFD_PAGE]);
    assert_eq!(
        hybrid.store.read(&page).unwrap().as_deref(),
        Some(b"v2".as_slice())
    );
    assert_eq!(hybrid.store.repo_relative_path(&page), NFD_PAGE);
    assert_eq!(
        hybrid.fake.current_bytes(NFD_PAGE).as_deref(),
        Some(b"v2".as_slice())
    );
}

#[test]
fn a_save_after_the_poll_applied_a_respelled_file_but_before_its_scan_is_refused() {
    let (hybrid, folds) = respell_a_hydrated_page();
    let page = path(NFC_PAGE);
    // The state a poll leaves between its apply and its scan: the new listing published, the new
    // spelling on disk and recorded, while the scan snapshot still names the old one.
    hybrid.fake.fail_next_get_for(NFD_PAGE);
    hybrid.poll_once(|_| Ok(())).unwrap();
    fs::rename(
        hybrid.mirror_root.join(NFC_PAGE),
        hybrid.mirror_root.join(NFD_PAGE),
    )
    .unwrap();
    hybrid
        .state
        .record_confirmed(page.clone(), hybrid.fake.current_etag(NFD_PAGE).unwrap());
    let gets = hybrid.fake.get_count();

    let result = hybrid
        .store
        .compare_and_swap_write(&page, &hash(b"v1"), b"v2", &hash);

    if folds {
        assert_eq!(result, written(b"v2"));
        return;
    }
    assert_refused_before_any_request(&hybrid, &result, gets);
    assert_eq!(hybrid.store.repo_relative_path(&page), NFC_PAGE);
    assert_eq!(fs::read(hybrid.mirror_root.join(NFD_PAGE)).unwrap(), b"v1");
}

#[test]
fn a_save_of_a_page_missing_under_a_respelled_folder_heals_where_both_spellings_reach_it() {
    for composed_folder in [false, true] {
        let hybrid = HybridFixture::default();
        let folds = folds_nfc_names(hybrid.temp.path());
        if composed_folder && folds {
            continue;
        }
        hybrid.fake.seed("cafe\u{301}/a.md", b"v1");
        hybrid.hydrate(false).unwrap();
        hybrid.fake.remove("cafe\u{301}/a.md");
        hybrid.fake.seed("caf\u{e9}/a.md", b"v1");
        hybrid.fake.fail_next_get_for("caf\u{e9}/a.md");
        hybrid.poll_once(|_| Ok(())).unwrap();
        // Removed after the poll's scan, which still names the decomposed folder.
        fs::remove_file(hybrid.mirror_root.join("cafe\u{301}/a.md")).unwrap();
        if composed_folder {
            // Both spellings then end in 'a.md', below two different folders.
            fs::create_dir(hybrid.mirror_root.join("caf\u{e9}")).unwrap();
        }
        let page = path("caf\u{e9}/a.md");
        let gets = hybrid.fake.get_count();

        let result = hybrid
            .store
            .compare_and_swap_write(&page, &hash(b"v1"), b"v2", &hash);
        let overwrite = hybrid.store.write(&page, b"v3");

        if folds {
            assert_eq!(result, written(b"v2"));
            assert!(overwrite.is_ok(), "{overwrite:?}");
            assert_eq!(
                hybrid.store.read(&page).unwrap().as_deref(),
                Some(b"v3".as_slice())
            );
            continue;
        }
        assert_refused_before_any_request(&hybrid, &result, gets);
        assert!(overwrite.is_err());
        let mut expected = vec!["cafe\u{301}"];
        if composed_folder {
            expected.push("caf\u{e9}");
        }
        assert_eq!(sorted_names(&hybrid.mirror_root), expected);
    }
}

#[test]
fn a_save_of_a_respelled_page_missing_from_the_mirror_is_refused_where_the_spellings_differ() {
    let (hybrid, folds) = respell_a_hydrated_page();
    hybrid.fake.fail_next_get_for(NFD_PAGE);
    hybrid.poll_once(|_| Ok(())).unwrap();
    fs::remove_file(hybrid.mirror_root.join(NFC_PAGE)).unwrap();
    let gets = hybrid.fake.get_count();
    if folds {
        return;
    }

    let result = hybrid
        .store
        .compare_and_swap_write(&path(NFC_PAGE), &hash(b"v1"), b"v2", &hash);

    assert_refused_before_any_request(&hybrid, &result, gets);
    assert!(sorted_names(&hybrid.mirror_root).is_empty());
}
