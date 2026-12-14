pub mod support;

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use indexmap::IndexSet;
use plainbase_domain::content::{StoreRead, TreePath};
use plainbase_domain::service::{CitationFactory, RootStoreError};
use plainbase_fs::IgnoreRules;
use plainbase_objectstore::{
    ClientError, FETCH_PARALLELISM, MirrorState, ObjectHydrateError, ObjectListError,
    ObjectMirrorFiles,
};
use support::hybrid_fixture::{
    CAFE_COMPOSED, CAFE_DECOMPOSED, HybridFixture, HybridFixtureOptions, RestorePermissions,
    keeps_nfc_twins_apart, sorted_names, twin_refusal,
};

fn path(value: &str) -> TreePath {
    TreePath::require(value).unwrap()
}

/// The mirror walk the strict orphan sweep uses, which requires a complete scan.
fn strict_walk(hybrid: &HybridFixture) -> Result<IndexSet<TreePath>, RootStoreError> {
    let rules = IgnoreRules::default();
    ObjectMirrorFiles::new(
        &hybrid.mirror_root,
        &hybrid.mirror,
        &rules,
        &*hybrid.mirror_atomics,
    )
    .paths(hybrid.store.scan()?, true)
}

#[test]
fn hydrate_before_reconcile_commits_a_retained_dirty_mark_whose_expected_hash_matches_bucket_bytes_not_yet_in_the_mirror_the_inverted_order_reconcile_against_the_stale_pre_hydrate_mirror_drift_skips()
 {
    let hybrid = HybridFixture::default();
    let recovering = path("recovering.md");
    let old = b"old (crash-time mirror)";
    let new = b"new (durable at the bucket, not yet mirrored)";
    hybrid.write_mirror_file(&recovering, old).unwrap();
    hybrid.mirror.scan().unwrap();
    hybrid
        .fake
        .seed(&hybrid.mirror.resolve_repo_relative_path(&recovering), new);
    let retained_hash = CitationFactory.content_hash(new);

    let before = hybrid.store.read(&recovering).unwrap().unwrap();
    assert_ne!(CitationFactory.content_hash(&before), retained_hash);
    hybrid.hydrate(false).unwrap();
    let after = hybrid.store.read(&recovering).unwrap().unwrap();
    assert_eq!(CitationFactory.content_hash(&after), retained_hash);
    assert_eq!(after, new);
}

#[test]
fn hydrates_delete_absent_step_excludes_dirty_paths_an_unpushed_dirty_edit_survives_a_boot_where_its_key_is_list_absent_from_the_bucket_mark_precedes_cas_makes_this_safe_not_lucky()
 {
    let hybrid = HybridFixture::default();
    let unpushed = path("unpushed.md");
    let bytes = b"written locally, not yet confirmed at the bucket";
    hybrid.write_mirror_file(&unpushed, bytes).unwrap();
    hybrid.mirror.scan().unwrap();
    hybrid.dirty_paths.lock().unwrap().insert(unpushed.clone());

    hybrid.hydrate(false).unwrap();

    assert_eq!(hybrid.mirror.read(&unpushed).unwrap().unwrap(), bytes);
}

#[test]
fn hydrates_delete_absent_step_does_remove_a_mirror_file_absent_from_list_and_not_dirty_journaled()
{
    let hybrid = HybridFixture::default();
    let stale = path("stale-mirror-only.md");
    hybrid.write_mirror_file(&stale, b"orphaned").unwrap();
    hybrid.mirror.scan().unwrap();

    hybrid.hydrate(false).unwrap();

    assert!(!hybrid.mirror.on_disk_target(&stale).exists());
}

#[test]
fn hydrate_re_fetches_a_mirror_file_deleted_while_its_mirror_state_entry_survived_data_dir_mirror_is_deletable_derived_state_it_must_self_heal_on_boot_not_vanish_from_the_index()
 {
    let hybrid = HybridFixture::default();
    let deletable = path("deletable.md");
    let bytes = b"important content";
    hybrid.seed_existing(&deletable, bytes).unwrap();
    fs::remove_file(hybrid.mirror.on_disk_target(&deletable)).unwrap();
    hybrid.mirror.scan().unwrap();
    assert_eq!(hybrid.store.read(&deletable).unwrap(), None);

    hybrid.hydrate(false).unwrap();

    hybrid.mirror.scan().unwrap();
    assert_eq!(hybrid.store.read(&deletable).unwrap().unwrap(), bytes);
}

#[test]
fn applying_a_new_raw_key_removes_the_stale_nfc_equivalent_mirror_sibling_so_exactly_one_raw_file_backs_each_tree_path_no_collision_serving_a_stale_generation()
 {
    let hybrid = HybridFixture::default();
    fs::write(
        hybrid.mirror_root.join("cafe\u{301}.md"),
        b"old NFD generation",
    )
    .unwrap();
    hybrid.fake.seed("caf\u{e9}.md", b"new NFC generation");

    hybrid.hydrate(false).unwrap();

    let files = fs::read_dir(&hybrid.mirror_root)
        .unwrap()
        .map(Result::unwrap)
        .filter(|entry| entry.path().is_file())
        .count();
    assert_eq!(files, 1);
    hybrid.mirror.scan().unwrap();
    assert_eq!(
        hybrid.store.read(&path("caf\u{e9}.md")).unwrap().unwrap(),
        b"new NFC generation"
    );
}

#[test]
fn a_hydrate_get_that_fails_for_a_mirror_file_missing_key_invalidates_its_state_entry_so_a_later_hydrate_re_detects_and_heals_never_wedged_absent_by_the_retained_old_etag()
 {
    let hybrid = HybridFixture::default();
    let flaky = path("flaky.md");
    let bytes = b"authoritative";
    hybrid.seed_existing(&flaky, bytes).unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&flaky);
    let target = hybrid.mirror_root.join(&key);
    fs::remove_file(&target).unwrap();
    hybrid.mirror.scan().unwrap();
    hybrid.fake.fail_next_get_for(key);

    hybrid.hydrate(false).unwrap();
    assert_eq!(hybrid.state.etag_of(&flaky), None);
    assert!(!target.exists());

    hybrid.hydrate(false).unwrap();
    assert!(target.is_file());
    assert!(hybrid.state.etag_of(&flaky).is_some());
    hybrid.mirror.scan().unwrap();
    assert_eq!(hybrid.store.read(&flaky).unwrap().unwrap(), bytes);
}

#[test]
fn hydrates_delete_absent_phase_sweeps_an_orphaned_folder_yaml_sidecar_even_with_empty_mirror_state_mirror_file_paths_enumerates_sidecars_which_scan_files_excludes()
 {
    let hybrid = HybridFixture::default();
    let guides = hybrid.mirror_root.join("guides");
    fs::create_dir(&guides).unwrap();
    fs::write(guides.join("intro.md"), b"# Intro\n").unwrap();
    fs::write(guides.join("_folder.yaml"), b"title: Stale Title\n").unwrap();
    hybrid.fake.seed("guides/intro.md", b"# Intro\n");
    hybrid.mirror.scan().unwrap();
    assert!(hybrid.state.snapshot().is_empty());

    hybrid.hydrate(false).unwrap();

    assert!(!guides.join("_folder.yaml").exists());
    assert!(guides.join("intro.md").is_file());
}

#[test]
fn mirror_walk_includes_a_hydrated_root_sidecar() {
    let hybrid = HybridFixture::default();
    let bytes = b"title: Root\n";
    hybrid.fake.seed("_folder.yaml", bytes);

    hybrid.hydrate(false).unwrap();

    assert_eq!(
        fs::read(hybrid.mirror_root.join("_folder.yaml")).unwrap(),
        bytes
    );
    assert_eq!(
        strict_walk(&hybrid).unwrap(),
        IndexSet::from([path("_folder.yaml")])
    );
}

#[test]
fn mirror_walk_rejects_an_uninspectable_sidecar() {
    let hybrid = HybridFixture::default();
    let folder = hybrid.mirror_root.join("blocked");
    let sidecar = folder.join("_folder.yaml");
    fs::create_dir(&folder).unwrap();
    fs::write(&sidecar, b"title: Blocked\n").unwrap();

    let restore = RestorePermissions(&folder, fs::metadata(&folder).unwrap().permissions());
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o444)).unwrap();
    let Err(error) = sidecar.symlink_metadata() else {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    };
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    hybrid
        .hydrate(false)
        .expect("warm hydrate can skip an uninspectable sidecar");
    let result = strict_walk(&hybrid);
    drop(restore);

    assert!(sidecar.is_file());
    assert!(
        matches!(result, Err(RootStoreError::IncompleteScan)),
        "{result:?}"
    );
}

#[test]
fn mirror_walk_does_not_invent_a_lowercase_sidecar() {
    let hybrid = HybridFixture::default();
    hybrid.hydrate(false).unwrap();

    let upper = "guides/_FOLDER.YAML";
    let bytes = b"title: Not a sidecar\n";
    let file = hybrid.mirror_root.join(upper);
    fs::create_dir(hybrid.mirror_root.join("guides")).unwrap();
    fs::write(&file, bytes).unwrap();

    assert_eq!(strict_walk(&hybrid).unwrap(), IndexSet::from([path(upper)]));
    hybrid.fake.seed(upper, bytes);
    hybrid.hydrate(false).unwrap();
    assert_eq!(fs::read(file).unwrap(), bytes);
}

#[test]
fn security_a_hostile_bucket_key_that_could_escape_data_dir_mirror_on_windows_backslash_drive_letter_traversal_is_funnel_rejected_on_any_platform_hydrate_writes_nothing_outside_the_mirror_root_and_legit_keys_in_the_same_batch_still_hydrate()
 {
    let hybrid = HybridFixture::default();
    let legit = "guides/intro.md";
    hybrid.fake.seed(legit, b"# Intro\n");
    for hostile in ["..\\evil.md", "C:/evil.md", "../evil.md", "../../evil.md"] {
        hybrid.fake.seed(hostile, b"PWNED");
    }

    hybrid.hydrate(false).unwrap();

    assert_eq!(
        fs::read(hybrid.mirror_root.join(legit)).unwrap(),
        b"# Intro\n"
    );
    assert!(!hybrid.temp.path().join("evil.md").exists());
    assert!(
        !hybrid
            .temp
            .path()
            .parent()
            .unwrap()
            .join("evil.md")
            .exists()
    );
    assert!(!hybrid.mirror_root.join("..\\evil.md").exists());
    assert_eq!(fs::read_dir(&hybrid.mirror_root).unwrap().count(), 1);
    assert_eq!(
        fs::read_dir(hybrid.mirror_root.join("guides"))
            .unwrap()
            .count(),
        1
    );
    assert_eq!(
        hybrid.state.snapshot().into_keys().collect::<Vec<_>>(),
        vec![path(legit)]
    );
    assert_eq!(hybrid.fake.get_count(), 1);
}

#[test]
fn hydrate_does_not_re_queue_a_failed_get_into_the_worklist() {
    let hybrid = HybridFixture::default();
    for key in ["a.md", "b.md", "c.md"] {
        hybrid.fake.seed(key, &[b'x'; 100]);
    }
    hybrid.fake.fail_next_get_for("b.md");

    hybrid.hydrate(false).unwrap();

    assert_eq!(hybrid.fake.get_count(), 3);
    assert_eq!(hybrid.state.etag_of(&path("b.md")), None);
    assert!(hybrid.state.etag_of(&path("a.md")).is_some());
    assert!(hybrid.state.etag_of(&path("c.md")).is_some());
}

fn misdeclared_fixture(byte_budget: i64, parallelism: usize) -> HybridFixture {
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        fetch_byte_budget: byte_budget,
        fetch_parallelism: parallelism,
        ..HybridFixtureOptions::default()
    });
    hybrid.fake.set_declared_size_of(|_, _| Some(0));
    hybrid
}

fn three_misdeclared_bodies() -> HybridFixture {
    let hybrid = misdeclared_fixture(150, 1);
    for key in ["a.md", "b.md", "c.md"] {
        hybrid.fake.seed(key, &[0; 100]);
    }
    let first = hybrid.mirror_root.join("a.md");
    hybrid.fake.set_on_get_key(move |key| {
        // Two 100-byte bodies exhaust the budget. The third GET must see the first pass's apply.
        if key == "c.md" {
            assert!(first.is_file());
        }
    });
    hybrid
}

fn assert_applied(hybrid: &HybridFixture, key: &str) {
    assert!(hybrid.mirror_root.join(key).is_file());
    assert!(hybrid.state.etag_of(&path(key)).is_some());
}

#[test]
fn an_all_zero_misdeclaring_provider_still_heals_every_key_over_multiple_passes_with_applies_in_between()
 {
    let hybrid = three_misdeclared_bodies();

    hybrid.hydrate(false).unwrap();

    for key in ["a.md", "b.md", "c.md"] {
        assert_applied(&hybrid, key);
    }
    assert_eq!(hybrid.fake.get_count(), 3);
}

fn hydrate_with_timeout(hybrid: HybridFixture) -> HybridFixture {
    let (sender, receiver) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let result = hybrid.hydrate(false);
        let _ = sender.send((hybrid, result));
    });
    let (hybrid, result) = receiver
        .recv_timeout(Duration::from_secs(30))
        .expect("hydrate must finish within 30 seconds");
    worker.join().unwrap();
    result.unwrap();
    hybrid
}

#[test]
fn hydrate_terminates_when_every_entry_after_the_first_defers_pass_after_pass() {
    let hybrid = misdeclared_fixture(1, 1);
    for n in 1..=5 {
        hybrid.fake.seed(&format!("p{n}.md"), &[0; 100]);
    }
    let hybrid = hydrate_with_timeout(hybrid);

    for n in 1..=5 {
        assert_applied(&hybrid, &format!("p{n}.md"));
    }
}

#[test]
fn deferral_is_structural_at_production_parallelism_with_more_entries_than_permits() {
    let hybrid = misdeclared_fixture(150, FETCH_PARALLELISM);
    let keys: Vec<_> = (1..=66).map(|n| format!("p{n:02}.md")).collect();
    for key in &keys {
        hybrid.fake.seed(key, &[0; 100]);
    }
    let mirror_files: Vec<_> = keys
        .iter()
        .map(|key| hybrid.mirror_root.join(key))
        .collect();
    let saw_applied_mirror = Arc::new(AtomicBool::new(false));
    let saw_apply = Arc::clone(&saw_applied_mirror);
    hybrid.fake.set_on_get_key(move |_| {
        // All keys pack into one chunk. A GET can observe an applied file only on a later pass.
        if mirror_files.iter().any(|file| file.is_file()) {
            saw_apply.store(true, Ordering::SeqCst);
        }
    });

    let hybrid = hydrate_with_timeout(hybrid);

    assert!(saw_applied_mirror.load(Ordering::SeqCst));
    for key in &keys {
        assert_applied(&hybrid, key);
    }
}

#[test]
fn a_hydrate_that_deferred_an_object_scans_incomplete_and_retains_hydrated_files_in_the_scan() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("hydrated.md", b"# Hydrated\n");
    hybrid.fake.seed("deferred.md", b"# Deferred\n");
    hybrid.fake.fail_next_get_for("deferred.md");

    hybrid.hydrate(false).unwrap();

    let scan = hybrid.store.scan().unwrap();
    assert!(!scan.complete);
    assert!(
        scan.files
            .iter()
            .any(|file| file.path == path("hydrated.md"))
    );
}

#[test]
fn a_mirror_write_failure_defers_the_object_too_the_same_incomplete_view_from_the_other_site() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("deferred.md", b"# Deferred\n");
    hybrid.mirror_atomics.fail_always();

    hybrid.hydrate(false).unwrap();

    assert!(!hybrid.store.scan().unwrap().complete);
}

#[test]
fn a_clean_hydrate_is_complete_and_a_later_clean_hydrate_clears_a_previous_deferral() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("deferred.md", b"# Deferred\n");
    hybrid.fake.fail_next_get_for("deferred.md");

    hybrid.hydrate(false).unwrap();
    assert!(!hybrid.store.scan().unwrap().complete);

    hybrid.hydrate(false).unwrap();
    let scan = hybrid.store.scan().unwrap();
    assert!(scan.complete);
    assert!(
        scan.files
            .iter()
            .any(|file| file.path == path("deferred.md"))
    );
}

#[test]
fn a_directory_where_a_file_should_be_makes_the_generation_incomplete_a_directory_exists_and_serves_no_bytes()
 {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("hydrated.md", b"# Hydrated\n");
    hybrid.hydrate(false).unwrap();
    assert!(hybrid.store.scan().unwrap().complete);

    let target = hybrid.mirror.on_disk_target(&path("hydrated.md"));
    fs::remove_file(&target).unwrap();
    fs::create_dir(&target).unwrap();

    assert!(!hybrid.store.scan().unwrap().complete);
}

fn strict_refusal(hybrid: &HybridFixture) -> String {
    let ObjectHydrateError::Strict(refusal) = hybrid.hydrate(true).unwrap_err() else {
        panic!("expected strict restore refusal");
    };
    refusal.to_string()
}

#[test]
fn a_strict_hydrate_a_get_failure_for_a_bucket_only_key_aborts_the_boot() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("bucket-only.md", b"v1");
    hybrid.fake.fail_next_get_for("bucket-only.md");

    assert_eq!(
        strict_refusal(&hybrid),
        "strict hydrate (restore path): GET of 'bucket-only.md' failed or 404'd while listed; the mirror would be incomplete for the boot reconcile"
    );
}

#[test]
fn strict_hydrate_a_mirror_write_failure_after_a_successful_get_aborts_the_boot() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("write-fails.md", b"v1");
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&attempts);
    hybrid.mirror_atomics.set_should_fail(move || {
        count.fetch_add(1, Ordering::SeqCst);
        true
    });

    assert!(
        strict_refusal(&hybrid)
            .contains("mirror write of 'write-fails.md' failed after a successful GET")
    );
    assert_eq!(hybrid.fake.get_count(), 1);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[test]
fn strict_hydrate_a_delete_phase_failure_bucket_absent_mirror_file_that_cannot_be_deleted_aborts_the_boot()
 {
    let hybrid = HybridFixture::default();
    let stale = path("stale.md");
    let target = hybrid.mirror_root.join("stale.md");
    fs::create_dir(&target).unwrap();
    // The ignored child keeps deletion failing even when the suite runs with elevated permissions.
    fs::write(target.join(".hidden"), b"x").unwrap();
    hybrid
        .state
        .record_confirmed(stale.clone(), "\"stale-etag\"".into());
    hybrid.state.persist();

    assert_eq!(
        strict_refusal(&hybrid),
        "strict hydrate (restore path): deleting bucket-absent mirror file 'stale.md' failed; the mirror would be incomplete for the boot reconcile"
    );
    assert_eq!(
        hybrid.state.etag_of(&stale).as_deref(),
        Some("\"stale-etag\"")
    );
    assert!(target.join(".hidden").is_file());
}

#[test]
fn strict_hydrate_refuses_an_incomplete_orphan_walk_that_warm_hydrate_tolerates() {
    let hybrid = HybridFixture::default();
    let blocked = hybrid.mirror_root.join("blocked");
    let orphan = blocked.join("orphan.md");
    fs::create_dir(&blocked).unwrap();
    fs::write(&orphan, b"orphan").unwrap();
    let restore = RestorePermissions(&blocked, fs::metadata(&blocked).unwrap().permissions());
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o444)).unwrap();
    let Err(error) = orphan.symlink_metadata() else {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    };
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!hybrid.mirror.scan().unwrap().complete);
    hybrid
        .hydrate(false)
        .expect("warm hydrate can skip unreadable orphan candidates");
    assert_eq!(
        strict_refusal(&hybrid),
        "strict hydrate (restore path): the orphan sweep requires a complete mirror scan"
    );
    drop(restore);

    assert!(orphan.is_file());
}

// A dirty file the walk could not reach would otherwise drop out of the restore commit as a deletion.
#[test]
fn reconcile_files_refuse_an_incomplete_walk_that_could_hide_a_dirty_file() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("listed.md", b"listed");
    let blocked = hybrid.mirror_root.join("blocked");
    let draft = blocked.join("draft.md");
    fs::create_dir(&blocked).unwrap();
    fs::write(&draft, b"draft").unwrap();
    hybrid
        .dirty_paths
        .lock()
        .unwrap()
        .insert(path("blocked/draft.md"));
    hybrid.hydrate(true).unwrap();
    assert!(draft.is_file());
    let restore = RestorePermissions(&blocked, fs::metadata(&blocked).unwrap().permissions());
    fs::set_permissions(&blocked, fs::Permissions::from_mode(0o444)).unwrap();
    let Err(error) = draft.symlink_metadata() else {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    };
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);

    let result = hybrid.store.reconcile_files();
    drop(restore);

    assert!(
        matches!(result, Err(RootStoreError::IncompleteScan)),
        "{result:?}"
    );
}

#[test]
fn a_budget_deferral_is_not_one_of_the_three_sites_strict_hydrate_completes_and_heals_every_key() {
    let hybrid = three_misdeclared_bodies();

    hybrid.hydrate(true).unwrap();

    for key in ["a.md", "b.md", "c.md"] {
        assert_applied(&hybrid, key);
    }
}

#[test]
fn the_default_strict_false_warm_boot_still_tolerates_a_get_failure_behavior_unchanged() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("bucket-only.md", b"v1");
    hybrid.fake.fail_next_get_for("bucket-only.md");

    hybrid.hydrate(false).unwrap();

    assert_eq!(hybrid.fake.get_count(), 1);
    assert!(!hybrid.mirror_root.join("bucket-only.md").exists());
}

fn hydrated_deploy() -> HybridFixture {
    let hybrid = HybridFixture::default();
    hybrid
        .seed_existing(&path("guides/deploy.md"), b"# Deploy\n\nbody\n")
        .unwrap();
    hybrid.hydrate(false).unwrap();
    hybrid
}

#[test]
fn a_hydrated_mirror_that_is_deleted_makes_the_store_unavailable_and_its_reads_answer_root_down_never_no_bytes()
 {
    let hybrid = hydrated_deploy();
    assert!(hybrid.store.available().unwrap());

    fs::remove_dir_all(&hybrid.mirror_root).unwrap();

    assert!(!hybrid.store.available().unwrap());
    assert!(matches!(hybrid.store.scan(), Err(RootStoreError::Io(_))));
    assert_eq!(
        hybrid
            .store
            .read_classified(&path("guides/deploy.md"))
            .unwrap(),
        StoreRead::RootDown
    );
}

#[test]
fn a_mirror_emptied_in_place_is_unavailable_an_inode_is_reusable_so_the_trees_identity_cannot_see_this()
 {
    let hybrid = hydrated_deploy();
    fs::remove_dir_all(hybrid.mirror_root.join("guides")).unwrap();

    assert!(!hybrid.store.available().unwrap());
    assert_eq!(
        hybrid
            .store
            .read_classified(&path("guides/deploy.md"))
            .unwrap(),
        StoreRead::RootDown
    );
}

#[test]
fn an_empty_bucket_hydrates_to_an_empty_mirror_and_stays_available_only_a_mirror_that_lost_pages_is_lost()
 {
    let hybrid = HybridFixture::default();

    hybrid.hydrate(false).unwrap();

    assert!(hybrid.mirror_root.is_dir());
    assert!(hybrid.store.available().unwrap());
    let scan = hybrid.store.scan().unwrap();
    assert!(scan.complete);
    assert!(scan.files.is_empty());
}

#[test]
fn a_mirror_replaced_by_a_different_directory_is_unavailable_too_liveness_is_the_trees_identity_not_the_paths()
 {
    let hybrid = hydrated_deploy();
    // Move the old tree aside so the filesystem cannot reuse its inode for the replacement.
    fs::rename(&hybrid.mirror_root, hybrid.temp.path().join("old-mirror")).unwrap();
    fs::create_dir(&hybrid.mirror_root).unwrap();

    assert!(!hybrid.store.available().unwrap());
}

#[test]
fn outage_object_mode_boot_hydrate_against_a_connect_refusing_bucket_fails_fast_actionably() {
    let hybrid = HybridFixture::default();
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);

    let ObjectHydrateError::List(refusal) = hybrid.hydrate(false).unwrap_err() else {
        panic!("expected a LIST refusal");
    };
    assert_eq!(
        refusal.message(),
        "object storage endpoint is unreachable: simulated connection refusal. Check storage.object.endpoint and network reachability; object-mode boot requires the bucket."
    );
    assert!(matches!(
        refusal.source().unwrap().downcast_ref::<ObjectListError>(),
        Some(ObjectListError::Client(ClientError::Connect(_)))
    ));
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn boot_refusal_omits_the_connect_os_error_suffix() {
    let hybrid = HybridFixture::default();
    // ECONNREFUSED and EHOSTUNREACH exercise the OS suffix without opening a socket.
    let (connection_refused, host_unreachable) = if cfg!(target_os = "macos") {
        (61, 65)
    } else {
        (111, 113)
    };
    for (errno, kind, reason) in [
        (
            connection_refused,
            std::io::ErrorKind::ConnectionRefused,
            "Connection refused",
        ),
        (
            host_unreachable,
            std::io::ErrorKind::HostUnreachable,
            "No route to host",
        ),
    ] {
        let error = std::io::Error::from_raw_os_error(errno);
        assert_eq!(error.kind(), kind);

        let refusal = hybrid
            .store
            .boot_refusal(ObjectListError::Client(ClientError::Connect(error)));
        assert_eq!(
            refusal.message(),
            format!(
                "object storage endpoint is unreachable: {reason}. \
                 Check storage.object.endpoint and network reachability; object-mode boot requires the bucket."
            )
        );
    }
}

#[test]
fn object_mode_boot_against_a_tls_signature_rejecting_bucket_refuses_operator_actionably_naming_the_tls_cause_specifically_never_disable_certificate_validation()
 {
    let hybrid = HybridFixture::default();
    hybrid.fake.tls_rejection.store(true, Ordering::SeqCst);

    let ObjectHydrateError::List(refusal) = hybrid.hydrate(false).unwrap_err() else {
        panic!("expected a LIST refusal");
    };
    assert!(
        refusal
            .message()
            .starts_with("object storage TLS self-check failed against the configured endpoint: ")
    );
    assert!(refusal.message().contains("simulated CA/TLS rejection"));
    assert!(
        refusal
            .message()
            .ends_with("never disable certificate validation to fix this.")
    );
    assert!(matches!(
        refusal.source().unwrap().downcast_ref::<ObjectListError>(),
        Some(ObjectListError::Client(ClientError::Tls(_)))
    ));
}

#[test]
fn hydrate_apply_failure_boot_does_not_fail_on_a_single_key_mirror_write_error_the_key_stays_absent()
 {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("hydrate-failing.md", b"bytes");
    hybrid.mirror_atomics.fail_always();

    hybrid.hydrate(false).unwrap();

    assert_eq!(hybrid.state.etag_of(&path("hydrate-failing.md")), None);
}

#[test]
fn hydrate_refuses_a_file_at_the_mirror_root_before_listing() {
    let hybrid = HybridFixture::default();
    fs::remove_dir(&hybrid.mirror_root).unwrap();
    fs::write(&hybrid.mirror_root, b"occupied").unwrap();

    let failure = hybrid.hydrate(false).unwrap_err();
    assert!(
        matches!(&failure, ObjectHydrateError::CreateMirror { source, .. }
        if source.kind() == std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(
        failure.to_string(),
        hybrid.mirror_root.display().to_string()
    );
    assert_eq!(fs::read(&hybrid.mirror_root).unwrap(), b"occupied");
    assert_eq!(hybrid.fake.list_count(), 0);
}

#[test]
fn a_later_list_page_failure_preserves_the_prior_manifest() {
    let hybrid = HybridFixture::default();
    let old = path("old.md");
    hybrid.fake.seed("old.md", b"old");
    hybrid.hydrate(false).unwrap();
    let prior = hybrid.store.latest_manifest().unwrap();
    assert_eq!(prior.listed, HashSet::from([old.clone()]));
    let gets = hybrid.fake.get_count();

    hybrid.fake.remove("old.md");
    hybrid.fake.seed("a-new.md", b"a");
    hybrid.fake.seed("b-new.md", b"b");
    hybrid.fake.set_page_size(Some(1));
    hybrid.fake.fail_list_call(3);

    let failure = hybrid.hydrate(false).unwrap_err();
    assert_eq!(hybrid.fake.list_count(), 3);
    assert_eq!(hybrid.store.latest_manifest(), Some(prior));
    assert_eq!(hybrid.fake.get_count(), gets);
    assert_eq!(hybrid.store.read(&old).unwrap().unwrap(), b"old");
    assert_eq!(
        failure.to_string(),
        "object storage self-check failed: simulated LIST page failure (page 3). Check the endpoint, bucket, credentials, and this host's clock (SigV4); never disable certificate validation to fix this."
    );
}

#[test]
fn every_list_page_is_visible_in_the_manifest_before_any_get() {
    let hybrid = HybridFixture::default();
    hybrid.fake.set_page_size(Some(1));
    hybrid.fake.seed("a.md", b"a");
    hybrid.fake.seed("b.md", b"b");

    let store = Arc::new(hybrid.store);
    let weak_store = Arc::downgrade(&store);
    let mirror_root = hybrid.mirror_root.clone();
    hybrid.fake.set_on_get_key(move |_| {
        let manifest = weak_store.upgrade().unwrap().latest_manifest().unwrap();
        assert_eq!(manifest.listed, HashSet::from([path("a.md"), path("b.md")]));
        // Fetches finish as a chunk before any mirror writes from it.
        assert!(!mirror_root.join("a.md").exists());
        assert!(!mirror_root.join("b.md").exists());
    });

    store.hydrate(true, || Ok(IndexSet::new())).unwrap();

    assert_eq!(hybrid.fake.list_count(), 2);
    assert_eq!(hybrid.fake.get_count(), 2);
    assert!(store.scan().unwrap().complete);
}

#[test]
fn a_failed_get_keeps_the_new_manifest_published_and_the_scan_incomplete() {
    let hybrid = HybridFixture::default();
    let key = path("kept.md");
    hybrid.fake.seed("kept.md", b"old bytes");
    hybrid.hydrate(true).unwrap();
    let prior = hybrid.store.latest_manifest().unwrap();
    assert!(hybrid.store.scan().unwrap().complete);

    hybrid.fake.seed("kept.md", b"new bytes");
    hybrid.fake.seed("new.md", b"another page");
    hybrid.fake.fail_next_get_for("kept.md");

    assert!(matches!(
        hybrid.hydrate(true),
        Err(ObjectHydrateError::Strict(_))
    ));

    let current = hybrid.store.latest_manifest().unwrap();
    assert_ne!(current, prior);
    assert_eq!(current.listed, HashSet::from([key.clone(), path("new.md")]));
    assert_eq!(hybrid.store.read(&key).unwrap().unwrap(), b"old bytes");
    assert!(!hybrid.store.scan().unwrap().complete);
}

#[test]
fn a_partial_collapse_leaves_no_trusted_etag_behind() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    let page = path("caf\u{e9}/a.md");
    let etag = hybrid.fake.seed("caf\u{e9}/a.md", b"v2");
    let composed = hybrid.mirror_root.join(CAFE_COMPOSED);
    let decomposed = hybrid.mirror_root.join(CAFE_DECOMPOSED);
    fs::create_dir(&composed).unwrap();
    fs::create_dir(&decomposed).unwrap();
    fs::write(composed.join("a.md"), b"v1").unwrap();
    fs::write(decomposed.join("a.md"), b"v2").unwrap();
    hybrid.state.record_confirmed(page.clone(), etag);
    hybrid.state.persist();
    let restore = RestorePermissions(
        &decomposed,
        fs::metadata(&decomposed).unwrap().permissions(),
    );
    fs::set_permissions(&decomposed, fs::Permissions::from_mode(0o555)).unwrap();
    if fs::write(decomposed.join("probe"), b"").is_ok() {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    }

    let message = twin_refusal(
        hybrid
            .hydrate(false)
            .expect_err("a failed removal must refuse"),
    );
    drop(restore);

    assert!(message.contains("'cafe\u{301}'"), "{message}");
    assert_eq!(fs::read(decomposed.join("a.md")).unwrap(), b"v2");
    assert_eq!(fs::read(composed.join("a.md")).unwrap(), b"v1");
    assert_eq!(hybrid.state.etag_of(&page), None);
    assert_eq!(
        MirrorState::new(hybrid.state_file.clone()).etag_of(&page),
        None
    );

    let gets = hybrid.fake.get_count();
    hybrid.hydrate(false).unwrap();

    let scan = hybrid.store.scan().unwrap();
    assert!(scan.issues.is_empty(), "{:?}", scan.issues);
    assert_eq!(
        hybrid.store.read(&page).unwrap().as_deref(),
        Some(b"v2".as_slice())
    );
    assert_eq!(hybrid.fake.get_count(), gets + 1);
    assert_eq!(sorted_names(&hybrid.mirror_root), [CAFE_COMPOSED]);
}

#[test]
fn hydrate_refuses_a_twin_its_walk_finds_after_the_check_could_not_read_it() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    let dir = hybrid.mirror_root.join("d");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("caf\u{e9}.md"), b"nfc").unwrap();
    fs::write(dir.join("cafe\u{301}.md"), b"nfd").unwrap();
    hybrid.fake.seed("added.md", b"added");
    let restore = RestorePermissions(&dir, fs::metadata(&dir).unwrap().permissions());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&dir).is_ok() {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    }
    let reopened = dir.clone();
    hybrid.fake.set_on_get_key(move |key| {
        if key == "added.md" {
            fs::set_permissions(&reopened, fs::Permissions::from_mode(0o755)).unwrap();
        }
    });

    let message = twin_refusal(hybrid.hydrate(false).expect_err("a late twin must refuse"));
    drop(restore);

    assert!(message.contains("'d/caf\u{e9}.md'"), "{message}");
    assert_eq!(fs::read(dir.join("caf\u{e9}.md")).unwrap(), b"nfc");
    assert_eq!(fs::read(dir.join("cafe\u{301}.md")).unwrap(), b"nfd");
}

#[test]
fn hydrate_refuses_a_lone_stale_spelling_in_a_folder_the_check_could_not_read() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    let dir = hybrid.mirror_root.join("p");
    fs::create_dir_all(dir.join(CAFE_DECOMPOSED)).unwrap();
    fs::write(dir.join(CAFE_DECOMPOSED).join("x.md"), b"stale").unwrap();
    hybrid.fake.seed("p/caf\u{e9}/x.md", b"fresh");
    let restore = RestorePermissions(&dir, fs::metadata(&dir).unwrap().permissions());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&dir).is_ok() {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    }
    let reopened = dir.clone();
    hybrid.fake.set_on_get_key(move |key| {
        if key == "p/caf\u{e9}/x.md" {
            fs::set_permissions(&reopened, fs::Permissions::from_mode(0o755)).unwrap();
        }
    });

    let message = twin_refusal(
        hybrid
            .hydrate(false)
            .expect_err("a late stale spelling must refuse"),
    );
    drop(restore);

    assert!(message.contains("'p/caf\u{e9}'"), "{message}");
    assert_eq!(sorted_names(&dir), [CAFE_DECOMPOSED]);
    assert_eq!(
        fs::read(dir.join(CAFE_DECOMPOSED).join("x.md")).unwrap(),
        b"stale"
    );
}

#[test]
fn hydrate_refuses_a_stale_file_in_a_folder_the_check_could_not_read() {
    let hybrid = HybridFixture::default();
    let dir = hybrid.mirror_root.join("p");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("img.png"), b"stale").unwrap();
    hybrid.fake.seed("p/img.png/x.md", b"fresh");
    let restore = RestorePermissions(&dir, fs::metadata(&dir).unwrap().permissions());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&dir).is_ok() {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    }
    let reopened = dir.clone();
    hybrid.fake.set_on_get_key(move |key| {
        if key == "p/img.png/x.md" {
            fs::set_permissions(&reopened, fs::Permissions::from_mode(0o755)).unwrap();
        }
    });

    let message = twin_refusal(
        hybrid
            .hydrate(false)
            .expect_err("a late stale file must refuse"),
    );
    drop(restore);

    assert!(message.contains("'p/img.png'"), "{message}");
    assert_eq!(fs::read(dir.join("img.png")).unwrap(), b"stale");
}
