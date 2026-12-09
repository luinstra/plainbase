//! Exclusive create and unconditional write coverage.

pub mod support;

use std::fs;
use std::io;
use std::sync::atomic::Ordering;

use plainbase_domain::content::{CreateResult, TreePath};
use plainbase_domain::principal::grant_for_tests;
use plainbase_domain::service::{CitationFactory, RootStoreError};
use plainbase_objectstore::ObjectStoreException;
use support::hybrid_fixture::{HybridFixture, folds_nfc_names, sorted_names};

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

fn assert_unreadable(result: CreateResult, expected_mutation: bool, expected_cause: &str) {
    let CreateResult::Unreadable {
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
fn create_the_put_threw_ambiguously_before_applying_and_get_confirms_absence_unreadable_false() {
    let hybrid = HybridFixture::default();
    let path = path("q8a-create-not-landed.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.fake.fail_put_before_apply(&key);

    let result = hybrid.store.create_exclusive(&path, b"fresh", &hash);

    assert_unreadable(result, false, "simulated ambiguous PUT failure");
    assert_eq!(hybrid.fake.current_bytes(&key), None);
    assert_eq!(hybrid.store.read(&path).unwrap(), None);
}

#[test]
fn create_the_put_and_disambiguating_get_both_fail_outcome_unknown_with_mutation_retained() {
    let hybrid = HybridFixture::default();
    let path = path("q8a-create-unknown.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.fake.fail_put_before_apply(&key);
    hybrid.fake.fail_next_get_with(
        &key,
        ObjectStoreException::new("simulated create disambiguation failure"),
    );

    let result = hybrid.store.create_exclusive(&path, b"fresh", &hash);

    assert_unreadable(
        result,
        true,
        "outcome_unknown: simulated create disambiguation failure",
    );
    assert_eq!(hybrid.fake.current_bytes(&key), None);
    assert_eq!(hybrid.store.read(&path).unwrap(), None);
}

#[test]
fn create_the_put_lands_before_its_ambiguous_failure_created_and_mirror_apply_completes() {
    let hybrid = HybridFixture::default();
    let path = path("q8a-create-landed.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let bytes = b"our generation";
    hybrid.fake.fail_put_after_apply(&key);

    let result = hybrid.store.create_exclusive(&path, bytes, &hash);

    assert_eq!(result, created(bytes));
    assert_eq!(
        hybrid.fake.current_bytes(&key).as_deref(),
        Some(bytes.as_slice())
    );
    assert_eq!(fs::read(hybrid.mirror_root.join(&key)).unwrap(), bytes);
    assert!(hybrid.state.etag_of(&path).is_some());
    assert_eq!(hybrid.fake.put_count(), 1);
}

#[test]
fn create_another_generation_wins_after_the_ambiguous_failure_exists_and_mirror_heals_to_authority()
{
    let hybrid = HybridFixture::default();
    let path = path("q8a-create-external-winner.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let external = b"external generation";
    hybrid.fake.seed(&key, external);
    hybrid.fake.fail_put_before_apply(&key);

    let result = hybrid
        .store
        .create_exclusive(&path, b"our generation", &hash);

    assert_eq!(result, CreateResult::Exists { path: path.clone() });
    assert_eq!(
        hybrid.fake.current_bytes(&key).as_deref(),
        Some(external.as_slice())
    );
    assert_eq!(fs::read(hybrid.mirror_root.join(&key)).unwrap(), external);
    assert!(hybrid.state.etag_of(&path).is_some());
}

#[test]
fn unconditional_write_two_definitive_failures_exhaust_the_single_retry_and_leave_both_stores_unchanged()
 {
    let hybrid = HybridFixture::default();
    let path = path("q8c-retry-exhausted.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);

    let error = hybrid.store.write(&path, b"never lands").unwrap_err();

    assert!(matches!(
        error,
        RootStoreError::Io(error) if error.kind() == io::ErrorKind::ConnectionRefused
    ));
    assert_eq!(hybrid.fake.put_count(), 2);
    assert_eq!(hybrid.fake.current_bytes(&key), None);
    assert_eq!(hybrid.store.read(&path).unwrap(), None);
    assert_eq!(hybrid.state.etag_of(&path), None);
}

#[test]
fn a_create_whose_mirror_write_fails_is_unreadable_mutated_durable_but_unmirrored_with_no_etag() {
    let hybrid = HybridFixture::default();
    let path = path("q8b-create.md");
    hybrid.mirror_atomics.fail_always();

    let result = hybrid.store.create_exclusive(&path, b"fresh", &hash);

    assert_unreadable(result, true, "durable_but_unmirrored");
    assert_eq!(hybrid.state.etag_of(&path), None);
}

#[test]
fn the_audit_head_runs_exactly_once_per_write_call_drift_logs_a_warn_and_never_gates_a_null_or_a_throwing_head_still_lets_the_unconditional_put_land()
 {
    let hybrid = HybridFixture::default();
    let target = path("q8c-write.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&target);
    hybrid.mirror.write_mirror(&target, b"seed").unwrap();
    hybrid.mirror.scan().unwrap();

    hybrid.store.write(&target, b"unconditional").unwrap();
    assert_eq!(hybrid.fake.head_calls(&key), 1);
    assert_eq!(hybrid.fake.head_count(), 1);
    assert_eq!(
        hybrid.store.read(&target).unwrap().unwrap(),
        b"unconditional"
    );

    hybrid.fake.fail_next_head.store(true, Ordering::SeqCst);
    hybrid.store.write(&target, b"unconditional-2").unwrap();
    assert_eq!(hybrid.fake.head_count(), 2);
    assert_eq!(
        hybrid.store.read(&target).unwrap().unwrap(),
        b"unconditional-2"
    );

    let drift = path("q8c-drift.md");
    hybrid.seed_existing(&drift, b"v1").unwrap();
    let drift_key = hybrid.mirror.resolve_repo_relative_path(&drift);
    hybrid.fake.seed(&drift_key, b"an external drift");
    hybrid.store.write(&drift, b"overwritten anyway").unwrap();
    assert_eq!(hybrid.fake.head_count(), 3);
    assert_eq!(
        hybrid.store.read(&drift).unwrap().unwrap(),
        b"overwritten anyway"
    );
}

#[test]
fn create_family_nfc_collision_close_durable_but_unmirrored_create_resolves_to_exists_on_retry_via_the_exact_key_if_absent_put_412_get_heal_keeping_exactly_one_bucket_key_and_healing_the_mirror_no_dirty_paths_pre_heal_needed()
 {
    let hybrid = HybridFixture::default();
    let path = path("collide.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let durable = b"durable but unmirrored";
    hybrid.mirror_atomics.fail_always();

    let first = hybrid.store.create_exclusive(&path, durable, &hash);

    assert!(matches!(first, CreateResult::Unreadable { .. }));
    assert_eq!(hybrid.mirror.read(&path).unwrap(), None);
    assert_eq!(hybrid.fake.key_count(), 1);

    hybrid.mirror_atomics.set_should_fail(|| false);
    let second = hybrid
        .store
        .create_exclusive(&path, b"a different generation", &hash);

    assert_eq!(second, CreateResult::Exists { path });
    assert_eq!(hybrid.fake.key_count(), 1);
    // The live directory was healed before a scan refreshed the read snapshot.
    assert_eq!(fs::read(hybrid.mirror_root.join(&key)).unwrap(), durable);
    assert_eq!(hybrid.fake.put_count(), 2);
}

#[test]
fn create_family_nfc_collision_close_write_asset_exclusive_twin_a_durable_but_unmirrored_asset_resolves_to_exists_on_retry_one_bucket_key_via_the_same_if_absent_412_get_heal_path()
 {
    let hybrid = HybridFixture::default();
    fs::create_dir_all(hybrid.mirror_root.join("folder")).unwrap();
    hybrid.mirror.scan().unwrap();
    let path = path("folder/pic.png");
    let grant = grant_for_tests();
    hybrid.mirror_atomics.fail_always();

    let first = hybrid
        .store
        .write_asset_exclusive(&grant, &path, b"binary v1", &hash);

    assert!(matches!(first, CreateResult::Unreadable { .. }));
    assert_eq!(hybrid.fake.key_count(), 1);

    hybrid.mirror_atomics.set_should_fail(|| false);
    let second = hybrid
        .store
        .write_asset_exclusive(&grant, &path, b"binary v2", &hash);

    assert_eq!(second, CreateResult::Exists { path });
    assert_eq!(hybrid.fake.key_count(), 1);
    assert_eq!(
        fs::read(hybrid.mirror_root.join("folder/pic.png")).unwrap(),
        b"binary v1"
    );
    assert_eq!(hybrid.fake.put_options(), [(None, None), (None, None)]);
}

#[test]
fn clean_create_is_network_light_a_fresh_create_exclusive_with_the_path_already_write_ahead_marked_dirty_exactly_as_write_pipeline_create_does_before_calling_it_issues_exactly_one_put_and_zero_get_head_list_locks_out_any_dirty_paths_gated_read_back_regression()
 {
    let hybrid = HybridFixture::default();
    let path = path("fresh.md");
    hybrid.dirty_paths.lock().unwrap().insert(path.clone());

    let result = hybrid.store.create_exclusive(&path, b"brand new", &hash);

    assert_eq!(result, created(b"brand new"));
    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 0);
    assert_eq!(hybrid.fake.head_count(), 0);
    assert_eq!(hybrid.fake.list_count(), 0);
    assert_eq!(
        hybrid.fake.put_options(),
        [(Some("text/markdown".into()), None)]
    );
}

#[test]
fn recovery_on_create_a_create_over_a_path_whose_mirror_file_was_deleted_but_whose_mirror_state_entry_survived_eagerly_heals_from_the_bucket_first_then_returns_exists_one_key()
 {
    let hybrid = HybridFixture::default();
    let path = path("recovered.md");
    hybrid.seed_existing(&path, b"on the bucket").unwrap();
    let target = hybrid.mirror.on_disk_target(&path);
    fs::remove_file(&target).unwrap();
    hybrid.mirror.scan().unwrap();
    assert_eq!(hybrid.store.read(&path).unwrap(), None);
    assert!(hybrid.state.etag_of(&path).is_some());

    let result = hybrid
        .store
        .create_exclusive(&path, b"a fresh attempt", &hash);

    assert_eq!(result, CreateResult::Exists { path });
    assert_eq!(hybrid.fake.key_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 1);
    assert_eq!(hybrid.fake.put_count(), 0);
    assert_eq!(fs::read(target).unwrap(), b"on the bucket");
}

#[test]
fn an_ambiguous_create_keeps_the_authoritative_bytes_it_read_back() {
    let hybrid = HybridFixture::default();
    let path = path("read-back.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    let external = b"authoritative bytes";
    let etag = hybrid.fake.seed(&key, external);
    hybrid.fake.fail_put_before_apply(&key);

    let result = hybrid
        .store
        .create_exclusive(&path, b"our bytes", &|bytes| {
            if bytes == external {
                // Simulate an external deletion just after the GET so a blind resend could land.
                hybrid.fake.remove(&key);
            }
            hash(bytes)
        });

    assert_eq!(fs::read(hybrid.mirror_root.join(&key)).unwrap(), external);
    assert_eq!(result, CreateResult::Exists { path: path.clone() });
    assert_eq!(hybrid.state.etag_of(&path), Some(etag));
    assert_eq!(hybrid.fake.current_bytes(&key), None);
    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 1);
}

#[test]
fn an_unconditional_retry_can_overwrite_an_existing_generation() {
    let hybrid = HybridFixture::default();
    let path = path("retry.md");
    let key = hybrid.mirror.resolve_repo_relative_path(&path);
    hybrid.seed_existing(&path, b"prior").unwrap();
    hybrid.fake.fail_put_before_apply(&key);

    hybrid.store.write(&path, b"replacement").unwrap();

    assert_eq!(hybrid.fake.current_bytes(&key).unwrap(), b"replacement");
    assert_eq!(hybrid.store.read(&path).unwrap().unwrap(), b"replacement");
    assert_eq!(hybrid.state.etag_of(&path), hybrid.fake.current_etag(&key));
    assert_eq!(hybrid.fake.head_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 0);
    assert_eq!(
        hybrid.fake.put_options(),
        [
            (Some("text/markdown".into()), None),
            (Some("text/markdown".into()), None)
        ]
    );
}

fn assert_refused_before_put(result: CreateResult, puts: i32, hybrid: &HybridFixture) {
    assert!(
        matches!(
            result,
            CreateResult::Unreadable {
                target_mutated: false,
                ..
            }
        ),
        "{result:?}"
    );
    assert_eq!(hybrid.fake.put_count(), puts);
}

fn respelled_folder_fixture() -> HybridFixture {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("cafe\u{301}/a.md", b"v1");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.remove("cafe\u{301}/a.md");
    hybrid.fake.seed("caf\u{e9}/a.md", b"v1");
    hybrid.poll_once(|_| Ok(())).unwrap();
    hybrid
}

#[test]
fn a_create_after_the_bucket_respells_a_folder_never_adds_the_old_spelling() {
    // An asset passes its parent check only through the surviving old folder.
    let hybrid = respelled_folder_fixture();
    let asset = "caf\u{e9}/img.png";
    let puts = hybrid.fake.put_count();
    let result =
        hybrid
            .store
            .write_asset_exclusive(&grant_for_tests(), &path(asset), b"png", &hash);
    if folds_nfc_names(hybrid.temp.path()) {
        assert_eq!(result, created(b"png"), "{asset}");
    } else {
        assert_refused_before_put(result, puts, &hybrid);
    }

    for name in ["caf\u{e9}/new.md", "caf\u{e9}/sub/new.md"] {
        let hybrid = respelled_folder_fixture();
        let folds = folds_nfc_names(hybrid.temp.path());
        let puts = hybrid.fake.put_count();

        let result = hybrid.store.create_exclusive(&path(name), b"new", &hash);

        let decomposed_key = format!("cafe\u{301}/{}", name.split_once('/').unwrap().1);
        assert_eq!(hybrid.fake.current_bytes(&decomposed_key), None, "{name}");
        if folds {
            assert_eq!(result, created(b"new"), "{name}");
            assert_eq!(
                hybrid.fake.current_bytes(name).as_deref(),
                Some(b"new".as_slice())
            );
            hybrid.store.scan().unwrap();
            assert_eq!(
                hybrid.store.read(&path(name)).unwrap().as_deref(),
                Some(b"new".as_slice())
            );
        } else {
            assert_refused_before_put(result, puts, &hybrid);
        }
    }
}

#[test]
fn a_create_under_any_folder_the_bucket_spells_two_ways_refuses_before_its_put() {
    let hybrid = HybridFixture::default();
    for key in [
        "caf\u{e9}/b.md",
        "cafe\u{301}/b.md",
        "r\u{e9}sum\u{e9}/a.md",
        "re\u{301}sume\u{301}/c.md",
    ] {
        hybrid.fake.seed(key, key.as_bytes());
    }
    hybrid.poll_once(|_| Ok(())).unwrap();
    let puts = hybrid.fake.put_count();

    for name in ["caf\u{e9}/new.md", "r\u{e9}sum\u{e9}/new.md"] {
        let result = hybrid.store.create_exclusive(&path(name), b"new", &hash);
        let CreateResult::Rejected { reason } = result else {
            panic!("expected Rejected, got {result:?}");
        };
        assert!(reason.contains("two ways"), "{reason}");
        assert_eq!(hybrid.fake.put_count(), puts);
    }
}

#[test]
fn a_create_that_conflicts_with_a_listed_file_or_folder_refuses_before_its_put() {
    for (listed, created_name) in [
        ("cafe\u{301}.md/x.md", "caf\u{e9}.md"),
        ("cafe\u{301}.md", "caf\u{e9}.md/x.md"),
    ] {
        let hybrid = HybridFixture::default();
        hybrid.fake.seed(listed, b"listed");
        hybrid.fake.fail_next_get_for(listed);
        hybrid.hydrate(false).unwrap();
        assert!(!hybrid.mirror_root.join("cafe\u{301}.md").exists());
        let puts = hybrid.fake.put_count();

        let result = hybrid
            .store
            .create_exclusive(&path(created_name), b"new", &hash);

        if created_name.ends_with("/x.md") {
            let CreateResult::Rejected { reason } = result else {
                panic!("expected Rejected, got {result:?}");
            };
            assert!(reason.contains("as a file"), "{reason}");
        } else {
            assert_eq!(
                result,
                CreateResult::Exists {
                    path: path(created_name)
                }
            );
        }
        assert_eq!(hybrid.fake.put_count(), puts);
        assert_eq!(hybrid.fake.key_count(), 1, "{created_name}");
    }
}

#[test]
fn a_create_the_mirror_write_would_refuse_never_reaches_the_bucket() {
    for name in ["a\\b/new.md", "C:/new.md"] {
        let hybrid = HybridFixture::default();

        let result = hybrid.store.create_exclusive(&path(name), b"new", &hash);

        // No retry changes a lexical refusal, so it must not read as retryable.
        let CreateResult::Rejected { reason } = result else {
            panic!("expected Rejected, got {result:?}");
        };
        assert!(reason.contains("outside the mirror root"), "{reason}");
        assert_eq!(hybrid.fake.put_count(), 0, "{name}");
        assert_eq!(hybrid.fake.key_count(), 0, "{name}");
    }
}

#[test]
fn a_write_the_mirror_write_would_refuse_never_reaches_the_bucket() {
    for name in ["a\\b/new.md", "C:/new.md"] {
        let hybrid = HybridFixture::default();

        let failure = hybrid.store.write(&path(name), b"new").unwrap_err();

        assert!(
            failure.to_string().contains("outside the mirror root"),
            "{failure}"
        );
        assert_eq!(hybrid.fake.put_count(), 0, "{name}");
        assert_eq!(hybrid.fake.head_count(), 0, "{name}");
        assert_eq!(hybrid.fake.key_count(), 0, "{name}");
    }
}

#[test]
fn a_create_under_a_listed_folder_the_scan_has_not_seen_stages_the_spelling_it_wrote() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("cafe\u{301}/a.md", b"a");
    // A failed GET leaves the listed folder out of the mirror and the scan, as a create racing a
    // poll apply before that cycle's scan would find it.
    hybrid.fake.fail_next_get_for("cafe\u{301}/a.md");
    hybrid.hydrate(false).unwrap();

    let result = hybrid
        .store
        .create_exclusive(&path("caf\u{e9}/new.md"), b"new", &hash);

    assert_eq!(result, created(b"new"));
    assert_eq!(
        hybrid.fake.current_bytes("cafe\u{301}/new.md").as_deref(),
        Some(b"new".as_slice())
    );
    assert_eq!(
        hybrid.store.repo_relative_path(&path("caf\u{e9}/new.md")),
        "cafe\u{301}/new.md"
    );
}

#[test]
fn a_create_after_the_poll_pruned_a_folder_the_scan_still_names_is_refused_before_its_put() {
    let hybrid = HybridFixture::default();
    let folds = folds_nfc_names(hybrid.temp.path());
    hybrid.fake.seed("cafe\u{301}/a.md", b"a");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.remove("cafe\u{301}/a.md");
    hybrid.fake.seed("caf\u{e9}/b.md", b"b");
    hybrid.poll_once(|_| Ok(())).unwrap();
    let page = path("caf\u{e9}/new.md");
    let puts = hybrid.fake.put_count();
    if !folds {
        // The poll removed the old folder's last file after its scan, which still names the folder.
        assert!(sorted_names(&hybrid.mirror_root).is_empty());
        assert_eq!(hybrid.store.repo_relative_path(&page), "cafe\u{301}/new.md");
    }

    let result = hybrid.store.create_exclusive(&page, b"new", &hash);

    if folds {
        assert_eq!(result, created(b"new"));
        return;
    }
    assert_refused_before_put(result, puts, &hybrid);
    assert_eq!(hybrid.fake.current_bytes("caf\u{e9}/new.md"), None);
    assert!(sorted_names(&hybrid.mirror_root).is_empty());
}

#[test]
fn a_create_never_overwrites_a_file_in_a_listed_folder_the_scan_has_not_seen() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("cafe\u{301}/a.md", b"a");
    hybrid.fake.fail_next_get_for("cafe\u{301}/a.md");
    hybrid.hydrate(false).unwrap();
    fs::create_dir(hybrid.mirror_root.join("cafe\u{301}")).unwrap();
    fs::write(hybrid.mirror_root.join("cafe\u{301}/draft.md"), b"local").unwrap();
    let puts = hybrid.fake.put_count();

    let result = hybrid
        .store
        .create_exclusive(&path("caf\u{e9}/draft.md"), b"new", &hash);

    assert_eq!(
        result,
        CreateResult::Exists {
            path: path("caf\u{e9}/draft.md")
        }
    );
    assert_eq!(hybrid.fake.put_count(), puts);
    assert_eq!(
        fs::read(hybrid.mirror_root.join("cafe\u{301}/draft.md")).unwrap(),
        b"local"
    );
}

#[test]
fn a_create_never_overwrites_an_equivalent_file_name_in_a_listed_folder_the_scan_has_not_seen() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("cafe\u{301}/a.md", b"a");
    hybrid.fake.fail_next_get_for("cafe\u{301}/a.md");
    hybrid.hydrate(false).unwrap();
    let local = hybrid
        .mirror_root
        .join("cafe\u{301}/re\u{301}sume\u{301}.md");
    fs::create_dir(hybrid.mirror_root.join("cafe\u{301}")).unwrap();
    fs::write(&local, b"local").unwrap();
    let page = path("caf\u{e9}/r\u{e9}sum\u{e9}.md");
    let puts = hybrid.fake.put_count();

    let result = hybrid.store.create_exclusive(&page, b"new", &hash);

    assert_eq!(result, CreateResult::Exists { path: page });
    assert_eq!(hybrid.fake.put_count(), puts);
    assert_eq!(
        hybrid.fake.current_bytes("cafe\u{301}/r\u{e9}sum\u{e9}.md"),
        None
    );
    assert_eq!(fs::read(local).unwrap(), b"local");
}

#[test]
fn a_path_the_scan_has_seen_stages_the_scanned_spelling_even_where_the_listing_differs() {
    let hybrid = HybridFixture::default();
    fs::create_dir(hybrid.mirror_root.join("cafe\u{301}")).unwrap();
    fs::write(hybrid.mirror_root.join("cafe\u{301}/old.md"), b"old").unwrap();
    hybrid.fake.seed("caf\u{e9}/old.md", b"old");

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_eq!(
        hybrid.store.repo_relative_path(&path("caf\u{e9}/old.md")),
        "cafe\u{301}/old.md"
    );
}
