//! Mirror recovery after file loss and cleanup of normalization-equivalent siblings.

pub mod support;

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use plainbase_domain::content::TreePath;
use plainbase_fs::{IgnoreRules, close_file};
use plainbase_objectstore::{MirrorState, ObjectHydrateError};
use support::hybrid_fixture::{
    CAFE_COMPOSED, CAFE_DECOMPOSED, HybridFixture, HybridFixtureOptions, RESUME_COMPOSED,
    RESUME_DECOMPOSED, RestorePermissions, keeps_nfc_twins_apart, sorted_names, twin_refusal,
};

const NFC: &str = "caf\u{e9}.md";
const NFD: &str = "cafe\u{301}.md";

#[test]
fn a_never_hydrated_store_with_no_mirror_is_available_and_scans_empty_the_preview_fresh_install_seam()
 {
    let hybrid = HybridFixture::default();
    fs::remove_dir_all(&hybrid.mirror_root).unwrap();

    assert!(hybrid.store.available().unwrap());
    assert!(hybrid.store.scan().unwrap().files.is_empty());
}

#[test]
fn the_poll_re_derives_a_mirror_file_deleted_at_runtime_a_missing_file_is_a_diff_not_just_a_stale_etag()
 {
    let hybrid = HybridFixture::default();
    let deploy = TreePath::require("guides/deploy.md").unwrap();
    let bytes = b"# Deploy\n\nbody\n";
    hybrid.seed_existing(&deploy, bytes).unwrap();
    hybrid.hydrate(false).unwrap();
    fs::remove_file(hybrid.mirror_root.join("guides/deploy.md")).unwrap();

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert!(hybrid.store.available().unwrap());
    let scan = hybrid.store.scan().unwrap();
    assert_eq!(scan.files.len(), 1);
    assert_eq!(scan.files[0].path, deploy);
    assert_eq!(
        hybrid.store.read(&deploy).unwrap().as_deref(),
        Some(bytes.as_slice())
    );
}

#[test]
fn the_poll_rebuilds_a_mirror_whose_root_was_deleted_at_runtime() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("guides/deploy.md", b"deploy");
    hybrid.fake.seed("top.md", b"top");
    hybrid.hydrate(false).unwrap();
    fs::remove_dir_all(&hybrid.mirror_root).unwrap();
    let gets = hybrid.fake.get_count();

    let polled = hybrid.poll_once(|_| Ok(()));

    assert_eq!(hybrid.fake.get_count(), gets + 2, "{polled:?}");
    polled.unwrap();
    assert_eq!(
        fs::read(hybrid.mirror_root.join("guides/deploy.md")).unwrap(),
        b"deploy"
    );
    assert_eq!(fs::read(hybrid.mirror_root.join("top.md")).unwrap(), b"top");
    assert!(hybrid.state.etag_of(&path("top.md")).is_some());
}

#[test]
fn a_confirmed_poll_apply_sweeps_the_stale_nfc_equivalent_sibling_no_stale_sibling_wins_a_later_read()
 {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    write_raw(&hybrid.mirror_root.join(NFD), b"stale");
    hybrid.fake.seed(NFC, b"fresh");

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_swept(&hybrid, &TreePath::require(NFC).unwrap());
}

#[test]
fn a_replace_in_place_apply_still_sweeps_the_stale_sibling_no_replacing_in_place_skip() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    write_raw(&hybrid.mirror_root.join(NFC), b"old");
    write_raw(&hybrid.mirror_root.join(NFD), b"stale");
    hybrid.fake.seed(NFC, b"fresh");

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_swept(&hybrid, &TreePath::require(NFC).unwrap());
}

#[test]
fn a_sweep_failure_leaves_state_unrecorded_and_rolls_back_then_a_later_poll_re_adds_re_sweeps() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    let path = TreePath::require(NFC).unwrap();
    let sibling = hybrid.mirror_root.join(NFD);
    // Comparing the sibling's file identity fails when its symlink target is missing.
    symlink(hybrid.mirror_root.join("no-such-target"), &sibling).unwrap();
    hybrid.fake.seed(NFC, b"fresh");

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_eq!(hybrid.state.etag_of(&path), None);
    assert!(!hybrid.mirror_root.join(NFC).try_exists().unwrap());

    fs::remove_file(&sibling).unwrap();
    write_raw(&sibling, b"stale");
    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_swept(&hybrid, &path);
}

#[test]
fn hydrate_refuses_a_bucket_that_spells_one_folder_two_ways_on_every_boot() {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        hybrid.fake.seed("caf\u{e9}/a.md", b"a");
        hybrid.fake.seed("cafe\u{301}/b.md", b"b");

        let failure = hybrid
            .hydrate(strict)
            .expect_err("a split bucket must refuse");

        let ObjectHydrateError::Twins(refusal) = &failure else {
            panic!("expected a twin refusal, got {failure:?}");
        };
        let message = refusal.to_string();
        assert!(
            message.contains("'cafe\u{301}/b.md'") && message.contains("'caf\u{e9}/a.md'"),
            "{message}"
        );
        assert_eq!(hybrid.fake.get_count(), 0);
        assert!(sorted_names(&hybrid.mirror_root).is_empty());
    }
}

fn write_raw(path: &Path, bytes: &[u8]) {
    let mut file = fs::File::create(path).unwrap();
    let result: io::Result<()> = file.write_all(bytes);
    result.and(close_file(file)).unwrap();
}

fn assert_swept(hybrid: &HybridFixture, path: &TreePath) {
    assert!(hybrid.state.etag_of(path).is_some());
    assert!(!hybrid.mirror_root.join(NFD).try_exists().unwrap());
    assert_eq!(
        hybrid.mirror.read(path).unwrap().as_deref(),
        Some(b"fresh".as_slice())
    );
}

fn path(value: &str) -> TreePath {
    TreePath::require(value).unwrap()
}

/// Writes a raw mirror file at `relative`, creating its parents.
fn put(hybrid: &HybridFixture, relative: &str, bytes: &[u8]) {
    let target = hybrid.mirror_root.join(relative);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    write_raw(&target, bytes);
}

fn read(hybrid: &HybridFixture, value: &str) -> Option<Vec<u8>> {
    hybrid.store.read(&path(value)).unwrap()
}

fn assert_no_issues(hybrid: &HybridFixture) {
    let scan = hybrid.store.scan().unwrap();
    assert!(scan.issues.is_empty(), "{:?}", scan.issues);
}

fn mark_dirty(hybrid: &HybridFixture, value: &str) {
    hybrid.dirty_paths.lock().unwrap().insert(path(value));
}

#[test]
fn hydrate_drops_a_lone_spelling_the_listing_disagrees_with_and_refetches_it() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    put(&hybrid, "docs/cafe\u{301}/b.md", b"stale");
    hybrid.fake.seed("docs/caf\u{e9}/b.md", b"fresh");

    hybrid.hydrate(false).unwrap();

    assert_eq!(
        sorted_names(&hybrid.mirror_root.join("docs")),
        [CAFE_COMPOSED]
    );
    assert_no_issues(&hybrid);
    assert_eq!(
        read(&hybrid, "docs/caf\u{e9}/b.md").as_deref(),
        Some(b"fresh".as_slice())
    );
}

#[test]
fn hydrate_refetches_every_twin_spelling_even_when_the_recorded_etag_matches() {
    for dirty in [false, true] {
        let hybrid = HybridFixture::default();
        if !keeps_nfc_twins_apart(hybrid.temp.path()) {
            return;
        }
        let etag = hybrid.fake.seed("caf\u{e9}/a.md", b"v2");
        put(&hybrid, "caf\u{e9}/a.md", b"v1");
        put(&hybrid, "cafe\u{301}/a.md", b"v2");
        hybrid.state.record_confirmed(path("caf\u{e9}/a.md"), etag);
        if dirty {
            mark_dirty(&hybrid, "caf\u{e9}/a.md");
        }

        hybrid.hydrate(false).unwrap();

        assert_eq!(
            sorted_names(&hybrid.mirror_root),
            [CAFE_COMPOSED],
            "dirty {dirty}"
        );
        assert_no_issues(&hybrid);
        assert_eq!(
            read(&hybrid, "caf\u{e9}/a.md").as_deref(),
            Some(b"v2".as_slice())
        );
        assert_eq!(hybrid.fake.get_count(), 1);
    }
}

#[test]
fn hydrate_drops_both_spellings_of_a_bucket_absent_twin_folder() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    put(&hybrid, "caf\u{e9}/x.md", b"orphan");
    put(&hybrid, "cafe\u{301}/x.md", b"orphan");
    hybrid.fake.seed("added.md", b"added");

    hybrid.hydrate(false).unwrap();

    assert_eq!(sorted_names(&hybrid.mirror_root), ["added.md"]);
    assert_no_issues(&hybrid);
    assert_eq!(read(&hybrid, "caf\u{e9}/x.md"), None);
}

#[test]
fn hydrate_refuses_a_twin_holding_a_dirty_unlisted_file_and_deletes_nothing() {
    for folder_arm in [true, false] {
        let hybrid = HybridFixture::default();
        if !keeps_nfc_twins_apart(hybrid.temp.path()) {
            return;
        }
        // A clean twin group that sorts before the dirty one.
        put(&hybrid, "caf\u{e9}/x.md", b"clean nfc");
        put(&hybrid, "cafe\u{301}/x.md", b"clean nfd");
        hybrid.fake.seed("added.md", b"added");
        let mut files = vec![
            ("caf\u{e9}/x.md".to_owned(), b"clean nfc".to_vec()),
            ("cafe\u{301}/x.md".to_owned(), b"clean nfd".to_vec()),
        ];
        let (dirty_raw, expected_names) = if folder_arm {
            let draft = format!("{RESUME_DECOMPOSED}/draft.md");
            put(&hybrid, &draft, b"draft");
            files.push((draft.clone(), b"draft".to_vec()));
            mark_dirty(&hybrid, "r\u{e9}sum\u{e9}/draft.md");
            for folder in [RESUME_COMPOSED, RESUME_DECOMPOSED] {
                for name in ["one.md", "two.md", "three.md"] {
                    let file = format!("{folder}/{name}");
                    put(&hybrid, &file, name.as_bytes());
                    files.push((file, name.as_bytes().to_vec()));
                }
            }
            (
                draft,
                vec![
                    CAFE_DECOMPOSED,
                    CAFE_COMPOSED,
                    RESUME_DECOMPOSED,
                    RESUME_COMPOSED,
                ],
            )
        } else {
            for name in ["r\u{e9}sum\u{e9}.md", "re\u{301}sume\u{301}.md"] {
                put(&hybrid, name, name.as_bytes());
                files.push((name.to_owned(), name.as_bytes().to_vec()));
            }
            mark_dirty(&hybrid, "r\u{e9}sum\u{e9}.md");
            // Both members are spellings of the dirty path, so either may be named.
            (
                String::new(),
                vec![
                    CAFE_DECOMPOSED,
                    CAFE_COMPOSED,
                    "re\u{301}sume\u{301}.md",
                    "r\u{e9}sum\u{e9}.md",
                ],
            )
        };

        let message = twin_refusal(hybrid.hydrate(false).expect_err("a dirty twin must refuse"));

        if folder_arm {
            assert!(message.contains(&format!("'{dirty_raw}'")), "{message}");
        } else {
            assert!(
                message.contains("'re\u{301}sume\u{301}.md'")
                    || message.contains("'r\u{e9}sum\u{e9}.md'"),
                "{message}"
            );
        }
        assert_eq!(sorted_names(&hybrid.mirror_root), expected_names);
        for (file, bytes) in files {
            assert_eq!(
                fs::read(hybrid.mirror_root.join(&file)).unwrap(),
                bytes,
                "{file}"
            );
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum LinkArm {
    Member,
    Inner,
    Socket,
}

#[test]
fn hydrate_refuses_a_link_in_a_twin_and_unlinks_its_sockets() {
    for arm in [LinkArm::Member, LinkArm::Inner, LinkArm::Socket] {
        let hybrid = HybridFixture::default();
        if !keeps_nfc_twins_apart(hybrid.temp.path()) {
            return;
        }
        let outside = hybrid.temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        write_raw(&outside.join("keep.md"), b"keep");
        hybrid.fake.seed("caf\u{e9}/a.md", b"fresh");
        put(&hybrid, "caf\u{e9}/a.md", b"stale");
        let decomposed = hybrid.mirror_root.join(CAFE_DECOMPOSED);
        match arm {
            LinkArm::Member => symlink(&outside, &decomposed).unwrap(),
            LinkArm::Inner => {
                put(&hybrid, &format!("{CAFE_DECOMPOSED}/old.md"), b"old");
                symlink(&outside, decomposed.join("link")).unwrap();
            }
            LinkArm::Socket => {
                put(&hybrid, &format!("{CAFE_DECOMPOSED}/old.md"), b"old");
                drop(UnixListener::bind(decomposed.join("sock")).unwrap());
            }
        }

        let result = hybrid.hydrate(false);

        if let LinkArm::Socket = arm {
            result.unwrap();
            assert_eq!(sorted_names(&hybrid.mirror_root), [CAFE_COMPOSED]);
            assert_eq!(
                sorted_names(&hybrid.mirror_root.join(CAFE_COMPOSED)),
                ["a.md"]
            );
            assert_no_issues(&hybrid);
            assert_eq!(
                read(&hybrid, "caf\u{e9}/a.md").as_deref(),
                Some(b"fresh".as_slice())
            );
            continue;
        }
        let message = twin_refusal(result.expect_err("a link in a twin must refuse"));
        let link = match arm {
            LinkArm::Member => decomposed.clone(),
            _ => decomposed.join("link"),
        };
        let named = link
            .strip_prefix(&hybrid.mirror_root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            message.contains(&format!("'{named}'")),
            "{arm:?}: {message}"
        );
        assert_eq!(
            sorted_names(&hybrid.mirror_root),
            [CAFE_DECOMPOSED, CAFE_COMPOSED]
        );
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert_eq!(
            fs::read(hybrid.mirror_root.join("caf\u{e9}/a.md")).unwrap(),
            b"stale"
        );
        if let LinkArm::Inner = arm {
            assert_eq!(fs::read(decomposed.join("old.md")).unwrap(), b"old");
        }
        assert_eq!(fs::read(outside.join("keep.md")).unwrap(), b"keep");
    }
}

#[test]
fn hydrate_drops_a_twin_nested_in_a_folder_that_is_not_a_twin() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    hybrid
        .seed_existing(&path("caf\u{e9}/r\u{e9}sum\u{e9}.md"), b"fresh")
        .unwrap();
    put(&hybrid, "caf\u{e9}/re\u{301}sume\u{301}.md", b"stale");

    hybrid.hydrate(false).unwrap();

    assert_eq!(
        sorted_names(&hybrid.mirror_root.join(CAFE_COMPOSED)),
        ["r\u{e9}sum\u{e9}.md"]
    );
    assert_no_issues(&hybrid);
    assert_eq!(
        read(&hybrid, "caf\u{e9}/r\u{e9}sum\u{e9}.md").as_deref(),
        Some(b"fresh".as_slice())
    );
    assert_eq!(hybrid.fake.get_count(), 1);
}

#[test]
fn hydrate_drops_ignored_twins_and_refuses_one_that_hides_a_dirty_file() {
    for dirty in [false, true] {
        let rules = IgnoreRules::new(vec!["*.draft".to_owned()]).unwrap();
        assert!(rules.is_glob_ignored("caf\u{e9}.draft").unwrap());
        let hybrid = HybridFixture::with_options(HybridFixtureOptions {
            ignore_rules: Some(rules),
            ..HybridFixtureOptions::default()
        });
        if !keeps_nfc_twins_apart(hybrid.temp.path()) {
            return;
        }
        put(&hybrid, "caf\u{e9}.draft", b"nfc draft");
        put(&hybrid, "cafe\u{301}.draft", b"nfd draft");
        hybrid.fake.seed("added.md", b"added");
        if dirty {
            mark_dirty(&hybrid, "caf\u{e9}.draft");
        }

        let result = hybrid.hydrate(false);

        if dirty {
            twin_refusal(result.expect_err("a dirty ignored twin must refuse"));
            assert_eq!(
                fs::read(hybrid.mirror_root.join("caf\u{e9}.draft")).unwrap(),
                b"nfc draft"
            );
            assert_eq!(
                fs::read(hybrid.mirror_root.join("cafe\u{301}.draft")).unwrap(),
                b"nfd draft"
            );
        } else {
            result.unwrap();
            assert_eq!(sorted_names(&hybrid.mirror_root), ["added.md"]);
        }
    }
}

/// Writes `bytes` at a raw byte name in the mirror root, or reports false where the host refuses it.
fn put_undecodable(hybrid: &HybridFixture, name: &[u8], bytes: &[u8]) -> bool {
    let target = hybrid.mirror_root.join(OsStr::from_bytes(name));
    match fs::File::create(&target) {
        Ok(file) => {
            close_file(file).unwrap();
            fs::write(&target, bytes).unwrap();
            true
        }
        Err(_) => false,
    }
}

#[test]
fn hydrate_groups_undecodable_names_by_the_walk_key_and_removes_each_by_its_raw_name() {
    let hybrid = HybridFixture::default();
    if !put_undecodable(&hybrid, b"\x80.md", b"stale") {
        eprintln!("skipping undecodable names: this host rejects them");
        return;
    }
    hybrid
        .seed_existing(&path("\u{FFFD}.md"), b"fresh")
        .unwrap();

    hybrid.hydrate(false).unwrap();

    let names: Vec<_> = fs::read_dir(&hybrid.mirror_root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["\u{FFFD}.md"]);
    assert_no_issues(&hybrid);
    assert_eq!(
        read(&hybrid, "\u{FFFD}.md").as_deref(),
        Some(b"fresh".as_slice())
    );
    assert_eq!(hybrid.fake.get_count(), 1);

    let hybrid = HybridFixture::default();
    assert!(put_undecodable(&hybrid, b"\xfe.md", b"fe"));
    assert!(put_undecodable(&hybrid, b"\xff.md", b"ff"));
    hybrid.fake.seed("added.md", b"added");

    hybrid.hydrate(false).unwrap();

    assert_eq!(sorted_names(&hybrid.mirror_root), ["added.md"]);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum RefetchArm {
    Ordinary,
    Strict,
    Dirty,
}

/// What a boot whose refetch failed leaves observable for one page, and after a poll when dirty.
#[derive(Debug, PartialEq)]
struct RefetchOutcome {
    root_names: Vec<String>,
    read: Option<Vec<u8>>,
    etag: Option<String>,
    issues: String,
    after_poll: Option<(Option<Vec<u8>>, bool, Vec<TreePath>)>,
}

#[test]
fn a_failed_refetch_leaves_a_twin_page_as_it_leaves_one_at_the_listed_spelling() {
    for (page, top) in [("caf\u{e9}/a.md", CAFE_COMPOSED), ("caf\u{e9}.md", NFC)] {
        let other = page.replacen(CAFE_COMPOSED, CAFE_DECOMPOSED, 1);
        for arm in [RefetchArm::Ordinary, RefetchArm::Strict, RefetchArm::Dirty] {
            let mut outcomes = Vec::new();
            for twin in [false, true] {
                let hybrid = HybridFixture::default();
                if !keeps_nfc_twins_apart(hybrid.temp.path()) {
                    return;
                }
                put(&hybrid, page, b"stale");
                if twin {
                    put(&hybrid, &other, b"other");
                }
                hybrid.fake.seed(page, b"fresh");
                hybrid.fake.fail_next_get_for(page);
                let tree_path = path(page);
                if arm == RefetchArm::Dirty {
                    mark_dirty(&hybrid, page);
                }

                if arm == RefetchArm::Strict {
                    let failure = hybrid.hydrate(true).expect_err("a strict boot must refuse");
                    assert!(
                        matches!(failure, ObjectHydrateError::Strict(_)),
                        "{failure:?}"
                    );
                    assert_eq!(
                        failure.to_string(),
                        format!(
                            "strict hydrate (restore path): GET of '{page}' failed or 404'd while listed; the mirror would be incomplete for the boot reconcile"
                        )
                    );
                    continue;
                }
                hybrid.hydrate(false).unwrap();

                let mut outcome = RefetchOutcome {
                    root_names: sorted_names(&hybrid.mirror_root),
                    read: read(&hybrid, page),
                    etag: hybrid.state.etag_of(&tree_path),
                    issues: format!("{:?}", hybrid.store.scan().unwrap().issues),
                    after_poll: None,
                };
                if arm == RefetchArm::Dirty {
                    let mut delivered = Vec::new();
                    hybrid
                        .poll_once(|changed| {
                            delivered.push(changed.clone());
                            Ok(())
                        })
                        .unwrap();
                    outcome.after_poll = Some((
                        read(&hybrid, page),
                        hybrid.dirty_paths.lock().unwrap().contains(&tree_path),
                        delivered,
                    ));
                }
                outcomes.push(outcome);
            }
            if arm == RefetchArm::Strict {
                continue;
            }
            let listed = RefetchOutcome {
                root_names: vec![top.to_owned()],
                read: Some(b"stale".to_vec()),
                etag: None,
                issues: "[]".to_owned(),
                after_poll: (arm == RefetchArm::Dirty)
                    .then(|| (Some(b"stale".to_vec()), true, vec![])),
            };
            assert_eq!(outcomes[0], listed, "{page} {arm:?} listed");
            assert_eq!(outcomes[1], listed, "{page} {arm:?} twin");
        }
    }
}

#[test]
fn hydrate_keeps_an_unconfirmed_change_in_the_listed_spelling_of_a_twin() {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        if !keeps_nfc_twins_apart(hybrid.temp.path()) {
            return;
        }
        let files: [(&str, &[u8]); 4] = [
            ("caf\u{e9}/a.md", b"stale"),
            ("caf\u{e9}/draft.md", b"draft"),
            ("caf\u{e9}/gone.md", b"gone"),
            ("cafe\u{301}/a.md", b"other"),
        ];
        for (file, bytes) in files {
            put(&hybrid, file, bytes);
        }
        mark_dirty(&hybrid, "caf\u{e9}/draft.md");
        hybrid
            .state
            .record_confirmed(path("caf\u{e9}/gone.md"), "\"gone\"".into());
        hybrid.state.persist();
        hybrid.fake.seed("caf\u{e9}/a.md", b"fresh");

        if strict {
            let message = twin_refusal(
                hybrid
                    .hydrate(true)
                    .expect_err("a strict boot must refuse a change the bucket may not have"),
            );
            assert!(message.contains("'caf\u{e9}/draft.md'"), "{message}");
            assert_eq!(
                sorted_names(&hybrid.mirror_root),
                [CAFE_DECOMPOSED, CAFE_COMPOSED]
            );
            for (file, bytes) in files {
                assert_eq!(
                    fs::read(hybrid.mirror_root.join(file)).unwrap(),
                    bytes,
                    "{file}"
                );
            }
            continue;
        }
        hybrid.hydrate(false).unwrap();

        assert_eq!(sorted_names(&hybrid.mirror_root), [CAFE_COMPOSED]);
        assert_eq!(
            fs::read(hybrid.mirror_root.join("caf\u{e9}/draft.md")).unwrap(),
            b"draft"
        );
        assert!(!hybrid.mirror_root.join("caf\u{e9}/gone.md").exists());
        assert_eq!(
            read(&hybrid, "caf\u{e9}/a.md").as_deref(),
            Some(b"fresh".as_slice())
        );
    }
}

#[test]
fn hydrate_drops_a_twin_folder_nested_in_the_kept_spelling_of_a_twin() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    put(
        &hybrid,
        &format!("{CAFE_COMPOSED}/{RESUME_COMPOSED}/a.md"),
        b"stale",
    );
    put(
        &hybrid,
        &format!("{CAFE_COMPOSED}/{RESUME_DECOMPOSED}/a.md"),
        b"other",
    );
    put(&hybrid, &format!("{CAFE_DECOMPOSED}/x.md"), b"x");
    let page = format!("{CAFE_COMPOSED}/{RESUME_COMPOSED}/a.md");
    hybrid.fake.seed(&page, b"fresh");

    hybrid.hydrate(false).unwrap();

    assert_eq!(
        sorted_names(&hybrid.mirror_root.join(CAFE_COMPOSED)),
        [RESUME_COMPOSED]
    );
    assert_no_issues(&hybrid);
    assert_eq!(read(&hybrid, &page).as_deref(), Some(b"fresh".as_slice()));
}

#[test]
fn a_record_for_a_file_the_collapse_removed_does_not_block_a_strict_boot() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    put(&hybrid, "caf\u{e9}.md", b"old");
    hybrid
        .state
        .record_confirmed(path("caf\u{e9}.md"), "\"old\"".to_owned());
    put(&hybrid, "cafe\u{301}.md/x.md", b"stale");
    hybrid.fake.seed("cafe\u{301}.md/x.md", b"fresh");

    hybrid.hydrate(true).unwrap();

    assert_eq!(sorted_names(&hybrid.mirror_root), ["cafe\u{301}.md"]);
    assert_no_issues(&hybrid);
    assert_eq!(
        read(&hybrid, "caf\u{e9}.md/x.md").as_deref(),
        Some(b"fresh".as_slice())
    );
    assert_eq!(hybrid.state.etag_of(&path("caf\u{e9}.md")), None);
}

#[test]
fn hydrate_deletes_no_twin_spelling_when_it_cannot_record_the_retired_etags() {
    for (failure, cause) in [
        ("move", "atomicMove"),
        ("sync temp", "fsync"),
        ("sync directory", "fsync"),
        ("sync copy", "fsync"),
    ] {
        let hybrid = HybridFixture::default();
        if !keeps_nfc_twins_apart(hybrid.temp.path()) {
            return;
        }
        hybrid.fake.seed("caf\u{e9}/a.md", b"fresh");
        put(&hybrid, "caf\u{e9}/a.md", b"nfc");
        put(&hybrid, "cafe\u{301}/a.md", b"nfd");
        let state_dir = hybrid.state_file.parent().unwrap().to_owned();
        match failure {
            "move" => hybrid.state_atomics.fail_always(),
            "sync temp" => hybrid.state_atomics.fail_fsync_of(|synced| {
                synced
                    .file_name()
                    .is_some_and(|name| name.as_bytes().starts_with(b".mirror-state."))
            }),
            "sync directory" => hybrid
                .state_atomics
                .fail_fsync_of(move |synced| synced == state_dir),
            _ => {
                // Without an atomic rename the state file is copied over, then synced itself.
                hybrid
                    .state_atomics
                    .atomic_move_unsupported
                    .store(true, Ordering::SeqCst);
                let state_file = hybrid.state_file.clone();
                hybrid
                    .state_atomics
                    .fail_fsync_of(move |synced| synced == state_file);
            }
        }

        let message = twin_refusal(
            hybrid
                .hydrate(false)
                .expect_err("an unrecorded retirement must refuse"),
        );

        assert!(message.contains("'caf\u{e9}'"), "{failure}: {message}");
        assert!(message.contains(cause), "{failure}: {message}");
        if failure == "sync copy" {
            assert!(
                hybrid
                    .state_atomics
                    .copy_replace_calls
                    .load(Ordering::SeqCst)
                    > 0
            );
        }
        assert_eq!(
            fs::read(hybrid.mirror_root.join("caf\u{e9}/a.md")).unwrap(),
            b"nfc"
        );
        assert_eq!(
            fs::read(hybrid.mirror_root.join("cafe\u{301}/a.md")).unwrap(),
            b"nfd"
        );
        assert_eq!(hybrid.fake.get_count(), 0);
    }
}

#[test]
fn hydrate_refuses_a_twin_it_cannot_read_and_deletes_nothing() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    put(&hybrid, "caf\u{e9}/x.md", b"orphan");
    put(&hybrid, "cafe\u{301}/x.md", b"orphan");
    put(&hybrid, "caf\u{e9}/sub/y.md", b"y");
    hybrid.fake.seed("added.md", b"added");
    let sub = hybrid.mirror_root.join("caf\u{e9}/sub");
    let restore = RestorePermissions(&sub, fs::metadata(&sub).unwrap().permissions());
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&sub).is_ok() {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    }

    let result = hybrid.hydrate(false);
    drop(restore);

    let message = twin_refusal(result.expect_err("an unreadable twin must refuse"));
    assert!(message.contains("'caf\u{e9}/sub'"), "{message}");
    assert_eq!(
        sorted_names(&hybrid.mirror_root),
        [CAFE_DECOMPOSED, CAFE_COMPOSED]
    );
    assert_eq!(
        fs::read(hybrid.mirror_root.join("caf\u{e9}/x.md")).unwrap(),
        b"orphan"
    );
    assert_eq!(
        fs::read(hybrid.mirror_root.join("cafe\u{301}/x.md")).unwrap(),
        b"orphan"
    );
    assert_eq!(fs::read(sub.join("y.md")).unwrap(), b"y");
}

#[test]
fn a_poll_never_adds_a_second_spelling_beside_a_mirror_entry() {
    for folder_arm in [true, false] {
        let hybrid = HybridFixture::default();
        if !keeps_nfc_twins_apart(hybrid.temp.path()) {
            return;
        }
        let new_key = if folder_arm {
            hybrid.fake.seed("cafe\u{301}/a.md", b"a");
            hybrid.hydrate(false).unwrap();
            "caf\u{e9}/b.md"
        } else {
            put(&hybrid, "cafe\u{301}.md/draft.md", b"draft");
            mark_dirty(&hybrid, "caf\u{e9}.md/draft.md");
            hybrid.fake.seed("added.md", b"added");
            hybrid.hydrate(false).unwrap();
            "caf\u{e9}.md"
        };
        let gets = hybrid.fake.get_count();
        hybrid.fake.seed(new_key, b"new");

        hybrid.poll_once(|_| Ok(())).unwrap();

        if folder_arm {
            assert_eq!(sorted_names(&hybrid.mirror_root), [CAFE_DECOMPOSED]);
        } else {
            assert_eq!(
                sorted_names(&hybrid.mirror_root),
                ["added.md", "cafe\u{301}.md"]
            );
        }
        assert_no_issues(&hybrid);
        if folder_arm {
            assert_eq!(
                read(&hybrid, "caf\u{e9}/a.md").as_deref(),
                Some(b"a".as_slice())
            );
        } else {
            assert_eq!(
                fs::read(hybrid.mirror_root.join("cafe\u{301}.md/draft.md")).unwrap(),
                b"draft"
            );
        }
        assert_eq!(hybrid.state.etag_of(&path(new_key)), None);
        assert_eq!(hybrid.fake.get_count(), gets);
    }
}

#[test]
fn a_poll_keeps_a_dirty_page_whose_key_the_bucket_respelled() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    hybrid.fake.seed(NFC, b"v1");
    hybrid.hydrate(false).unwrap();
    write_raw(&hybrid.mirror_root.join(NFC), b"draft");
    mark_dirty(&hybrid, NFC);
    hybrid.fake.remove(NFC);
    hybrid.fake.seed(NFD, b"v2");

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_eq!(sorted_names(&hybrid.mirror_root), [NFC]);
    assert_eq!(fs::read(hybrid.mirror_root.join(NFC)).unwrap(), b"draft");
    assert_ne!(
        hybrid.state.etag_of(&path(NFC)),
        hybrid.fake.current_etag(NFD)
    );
}

#[test]
fn a_poll_apply_sweeps_every_nfc_equivalent_stale_leaf_spelling() {
    for (stale, listed) in [
        ("\u{e9}a\u{301}.md", "\u{e9}\u{e1}.md"),
        ("\u{212B}.md", "\u{C5}.md"),
    ] {
        let hybrid = HybridFixture::default();
        if !keeps_nfc_twins_apart(hybrid.temp.path()) {
            return;
        }
        put(&hybrid, stale, b"stale");
        hybrid.fake.seed(listed, b"fresh");

        hybrid.poll_once(|_| Ok(())).unwrap();

        assert_eq!(sorted_names(&hybrid.mirror_root), [listed]);
        assert_no_issues(&hybrid);
        assert_eq!(read(&hybrid, listed).as_deref(), Some(b"fresh".as_slice()));
    }
}

#[test]
fn a_poll_skips_the_get_of_a_key_whose_mirror_spelling_it_cannot_check() {
    let hybrid = HybridFixture::default();
    put(&hybrid, "a.md", b"file");
    hybrid.fake.seed("a.md", b"file");
    hybrid.fake.seed("a.md/x.md", b"x");
    let fetched = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&fetched);
    hybrid
        .fake
        .set_on_get_key(move |key| log.lock().unwrap().push(key.to_owned()));

    hybrid.poll_once(|_| Ok(())).unwrap();

    // The file `a.md` makes the check of `a.md/x.md` fail with ENOTDIR.
    assert_eq!(*fetched.lock().unwrap(), ["a.md"]);
    assert_eq!(hybrid.state.etag_of(&path("a.md/x.md")), None);
    assert_eq!(fs::read(hybrid.mirror_root.join("a.md")).unwrap(), b"file");
}

#[test]
fn a_poll_keeps_a_dirty_page_whose_folder_it_cannot_inspect() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("d/a.md", b"v1");
    hybrid.hydrate(false).unwrap();
    let recorded = hybrid.state.etag_of(&path("d/a.md"));
    assert!(recorded.is_some());
    mark_dirty(&hybrid, "d/a.md");
    hybrid.fake.seed("d/a.md", b"v2");
    let dir = hybrid.mirror_root.join("d");
    let restore = RestorePermissions(&dir, fs::metadata(&dir).unwrap().permissions());
    // Readable but not searchable, so the page cannot be checked. Lock it during the GET, after
    // the pre-GET filter has checked the key.
    let locked = dir.clone();
    hybrid.fake.set_on_get_key(move |key| {
        if key == "d/a.md" {
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o600)).unwrap();
        }
    });

    hybrid.poll_once(|_| Ok(())).unwrap();
    let bypassed = fs::symlink_metadata(dir.join("a.md")).is_ok();
    drop(restore);

    if bypassed {
        eprintln!("skipping permission assertion: this user bypasses directory search permissions");
        return;
    }
    assert_eq!(hybrid.state.etag_of(&path("d/a.md")), recorded);
    assert_eq!(fs::read(dir.join("a.md")).unwrap(), b"v1");
}

#[test]
fn a_poll_keeps_a_dirty_page_beside_a_link_at_the_listed_spelling() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    put(&hybrid, NFD, b"draft");
    symlink("elsewhere", hybrid.mirror_root.join(NFC)).unwrap();
    mark_dirty(&hybrid, NFC);
    hybrid.fake.seed(NFC, b"v2");

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_eq!(
        fs::read(hybrid.mirror_root.join(NFD)).ok().as_deref(),
        Some(b"draft".as_slice())
    );
}

#[test]
fn a_poll_skips_the_get_of_a_key_under_a_linked_folder() {
    let hybrid = HybridFixture::default();
    let outside = hybrid.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, hybrid.mirror_root.join("linked")).unwrap();
    hybrid.fake.seed("linked/x.md", b"x");
    let fetched = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&fetched);
    hybrid
        .fake
        .set_on_get_key(move |key| log.lock().unwrap().push(key.to_owned()));

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert!(fetched.lock().unwrap().is_empty());
    assert!(sorted_names(&outside).is_empty());
}

/// Collects the messages of warnings emitted on this thread.
#[derive(Clone, Default)]
struct Warnings(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for Warnings {
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        // A thread-local subscriber must not let another thread's interest be cached.
        tracing::subscriber::Interest::sometimes()
    }
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| {
                if field.name() == "message" {
                    self.0.lock().unwrap().push(format!("{value:?}"));
                }
            },
        );
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[test]
fn a_poll_warns_once_for_every_key_one_respelled_folder_blocks() {
    let hybrid = HybridFixture::default();
    if !keeps_nfc_twins_apart(hybrid.temp.path()) {
        return;
    }
    hybrid.fake.seed("cafe\u{301}/a.md", b"a");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.remove("cafe\u{301}/a.md");
    for name in ["a.md", "b.md", "c.md"] {
        hybrid.fake.seed(&format!("caf\u{e9}/{name}"), b"new");
    }

    let warnings = Warnings::default();
    // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
    let _interest = tracing::Dispatch::new(warnings.clone());
    tracing::subscriber::with_default(warnings.clone(), || {
        hybrid.poll_once(|_| Ok(())).unwrap();
    });

    assert_eq!(
        *warnings.0.lock().unwrap(),
        [
            "poll skipped 3 key(s), starting with 'caf\u{e9}/a.md': the mirror spells it 'cafe\u{301}'; retrying next cycle"
        ]
    );
}

#[test]
fn a_poll_warns_once_per_linked_folder_and_once_per_folder_it_cannot_check() {
    let hybrid = HybridFixture::default();
    let outside = hybrid.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    symlink(&outside, hybrid.mirror_root.join("linked")).unwrap();
    for key in ["linked/x.md", "linked/sub/y.md"] {
        hybrid.fake.seed(key, b"x");
    }
    // A file where the key needs a folder makes its spelling check fail with ENOTDIR.
    for (file, below) in [("a.md", "a.md/x.md"), ("b.md", "b.md/y.md")] {
        put(&hybrid, file, b"file");
        hybrid.fake.seed(file, b"file");
        hybrid.fake.seed(below, b"x");
    }
    hybrid.fake.seed("a.md/z.md", b"z");

    let warnings = Warnings::default();
    let _interest = tracing::Dispatch::new(warnings.clone());
    tracing::subscriber::with_default(warnings.clone(), || {
        hybrid.poll_once(|_| Ok(())).unwrap();
    });

    let mut warnings = warnings.0.lock().unwrap().clone();
    // The scan also warns about the link itself.
    warnings.retain(|warning| warning.starts_with("poll skipped"));
    warnings.sort();
    assert_eq!(warnings.len(), 3, "{warnings:#?}");
    assert!(warnings[0].starts_with("poll skipped 1 key(s), starting with 'b.md/y.md': "));
    assert!(
        warnings[1].starts_with("poll skipped 2 key(s), starting with 'a.md/x.md': "),
        "{}",
        warnings[1]
    );
    assert!(
        warnings[2].starts_with("poll skipped 2 key(s), starting with 'linked/"),
        "{}",
        warnings[2]
    );
}

/// Hydrates `old_key` and an unrelated `keep.md`, leaving the mirror file and its state record as
/// a prior boot would, then lists `new_key` in place of `old_key`.
fn replace_in_bucket(hybrid: &HybridFixture, old_key: &str, new_key: &str) {
    hybrid.fake.seed("keep.md", b"keep");
    hybrid.fake.seed(old_key, b"old");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.remove(old_key);
    hybrid.fake.seed(new_key, b"fresh");
}

/// Records a confirmed ETag for `value` in the state file, as a prior boot would have.
fn seed_record(hybrid: &HybridFixture, value: &str) {
    hybrid
        .state
        .record_confirmed(path(value), "\"old\"".to_owned());
    hybrid.state.persist();
}

fn outside_with_keep(hybrid: &HybridFixture) -> PathBuf {
    let outside = hybrid.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    write_raw(&outside.join("keep.md"), b"keep");
    outside
}

fn assert_replaces_a_mirror_file_with_a_listed_folder(old_key: &str, new_key: &str, socket: bool) {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        replace_in_bucket(&hybrid, old_key, new_key);
        let arm = format!("socket {socket}, strict {strict}");
        if socket {
            let stale = hybrid.mirror_root.join(old_key);
            fs::remove_file(&stale).unwrap();
            drop(UnixListener::bind(&stale).unwrap());
        }

        hybrid
            .hydrate(strict)
            .unwrap_or_else(|failure| panic!("{arm}: {failure}"));

        assert!(hybrid.store.scan().unwrap().complete, "{arm}");
        assert_eq!(
            read(&hybrid, new_key).as_deref(),
            Some(b"fresh".as_slice()),
            "{arm}"
        );
        assert!(
            hybrid
                .mirror_root
                .join(old_key)
                .symlink_metadata()
                .unwrap()
                .is_dir(),
            "{arm}"
        );
        assert_eq!(hybrid.state.etag_of(&path(old_key)), None, "{arm}");
    }
}

#[test]
fn hydrate_replaces_a_mirror_file_where_the_bucket_now_lists_a_folder() {
    for socket in [false, true] {
        assert_replaces_a_mirror_file_with_a_listed_folder("img.png", "img.png/x.md", socket);
    }
}

#[test]
fn hydrate_replaces_a_mirror_file_where_the_bucket_now_lists_a_deeper_folder() {
    assert_replaces_a_mirror_file_with_a_listed_folder("a", "a/b/c.md", false);
}

#[test]
fn hydrate_replaces_a_mirror_folder_where_the_bucket_now_lists_a_file() {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        replace_in_bucket(&hybrid, "docs/x.md", "docs");
        put(&hybrid, "docs/.hidden", b"hidden");

        hybrid
            .hydrate(strict)
            .unwrap_or_else(|failure| panic!("strict {strict}: {failure}"));

        assert!(hybrid.store.scan().unwrap().complete, "strict {strict}");
        assert_eq!(
            read(&hybrid, "docs").as_deref(),
            Some(b"fresh".as_slice()),
            "strict {strict}"
        );
        assert!(
            hybrid
                .mirror_root
                .join("docs")
                .symlink_metadata()
                .unwrap()
                .is_file(),
            "strict {strict}"
        );
        assert_eq!(
            hybrid.state.etag_of(&path("docs/x.md")),
            None,
            "strict {strict}"
        );
    }
}

#[test]
fn hydrate_replaces_an_equivalent_spelling_of_a_mirror_file_where_the_bucket_lists_a_folder() {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        replace_in_bucket(&hybrid, "cafe\u{301}.png", "caf\u{e9}.png/x.md");

        hybrid
            .hydrate(strict)
            .unwrap_or_else(|failure| panic!("strict {strict}: {failure}"));

        assert!(hybrid.store.scan().unwrap().complete, "strict {strict}");
        assert_eq!(
            read(&hybrid, "caf\u{e9}.png/x.md").as_deref(),
            Some(b"fresh".as_slice()),
            "strict {strict}"
        );
        assert_eq!(
            sorted_names(&hybrid.mirror_root),
            ["caf\u{e9}.png", "keep.md"],
            "strict {strict}"
        );
    }
}

#[test]
fn hydrate_refuses_to_replace_a_mirror_file_with_an_unconfirmed_change() {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        replace_in_bucket(&hybrid, "img.png", "img.png/x.md");
        mark_dirty(&hybrid, "img.png");
        let gets = hybrid.fake.get_count();

        let message = twin_refusal(
            hybrid
                .hydrate(strict)
                .expect_err(&format!("strict {strict}: a dirty stale file must refuse")),
        );

        assert!(message.contains("'img.png'"), "strict {strict}: {message}");
        assert_eq!(
            fs::read(hybrid.mirror_root.join("img.png")).unwrap(),
            b"old",
            "strict {strict}"
        );
        assert_eq!(hybrid.fake.get_count(), gets, "strict {strict}");
    }
}

#[test]
fn hydrate_refuses_to_replace_a_mirror_folder_holding_an_unconfirmed_change() {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        replace_in_bucket(&hybrid, "docs/x.md", "docs");
        put(&hybrid, "docs/draft.md", b"draft");
        mark_dirty(&hybrid, "docs/draft.md");
        let gets = hybrid.fake.get_count();

        let message = twin_refusal(hybrid.hydrate(strict).expect_err(&format!(
            "strict {strict}: a dirty stale folder must refuse"
        )));

        assert!(
            message.contains("'docs/draft.md'"),
            "strict {strict}: {message}"
        );
        assert_eq!(
            fs::read(hybrid.mirror_root.join("docs/x.md")).unwrap(),
            b"old",
            "strict {strict}"
        );
        assert_eq!(
            fs::read(hybrid.mirror_root.join("docs/draft.md")).unwrap(),
            b"draft",
            "strict {strict}"
        );
        assert_eq!(hybrid.fake.get_count(), gets, "strict {strict}");
    }
}

#[test]
fn hydrate_refuses_to_replace_a_mirror_folder_holding_a_link() {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        replace_in_bucket(&hybrid, "docs/x.md", "docs");
        let outside = outside_with_keep(&hybrid);
        let link = hybrid.mirror_root.join("docs/link");
        symlink(&outside, &link).unwrap();
        let gets = hybrid.fake.get_count();

        let message = twin_refusal(hybrid.hydrate(strict).expect_err(&format!(
            "strict {strict}: a stale folder holding a link must refuse"
        )));

        assert!(
            message.contains("'docs/link'"),
            "strict {strict}: {message}"
        );
        assert!(
            link.symlink_metadata().unwrap().is_symlink(),
            "strict {strict}"
        );
        assert_eq!(
            fs::read(hybrid.mirror_root.join("docs/x.md")).unwrap(),
            b"old",
            "strict {strict}"
        );
        assert_eq!(sorted_names(&outside), ["keep.md"], "strict {strict}");
        assert_eq!(hybrid.fake.get_count(), gets, "strict {strict}");
    }
}

#[test]
fn hydrate_replaces_no_mirror_entry_when_it_cannot_record_the_retired_etags() {
    for strict in [false, true] {
        let hybrid = HybridFixture::default();
        replace_in_bucket(&hybrid, "img.png", "img.png/x.md");
        hybrid.state_atomics.fail_always();
        let gets = hybrid.fake.get_count();

        let message = twin_refusal(hybrid.hydrate(strict).expect_err(&format!(
            "strict {strict}: an unrecorded retirement must refuse"
        )));

        assert!(message.contains("'img.png'"), "strict {strict}: {message}");
        assert!(message.contains("atomicMove"), "strict {strict}: {message}");
        assert_eq!(
            fs::read(hybrid.mirror_root.join("img.png")).unwrap(),
            b"old",
            "strict {strict}"
        );
        assert_eq!(hybrid.fake.get_count(), gets, "strict {strict}");
    }
}

/// Two strict boots both serve `page`, and the first leaves no record for `record` in the state file.
fn assert_strict_boots_forget(hybrid: &HybridFixture, record: &str, page: &str) {
    hybrid
        .hydrate(true)
        .unwrap_or_else(|failure| panic!("{failure}"));
    hybrid.store.scan().unwrap();
    assert_eq!(read(hybrid, page).as_deref(), Some(b"fresh".as_slice()));
    assert_eq!(
        MirrorState::new(hybrid.state_file.clone()).etag_of(&path(record)),
        None
    );

    hybrid
        .hydrate(true)
        .unwrap_or_else(|failure| panic!("second boot: {failure}"));
    hybrid.store.scan().unwrap();
    assert_eq!(read(hybrid, page).as_deref(), Some(b"fresh".as_slice()));
}

#[test]
fn strict_hydrate_forgets_a_former_file_record_above_a_dropped_stale_file() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("keep.md", b"keep");
    hybrid.fake.seed("a/b", b"old");
    hybrid.hydrate(false).unwrap();
    seed_record(&hybrid, "a");
    hybrid.fake.remove("a/b");
    hybrid.fake.seed("a/b/x.md", b"fresh");

    assert_strict_boots_forget(&hybrid, "a", "a/b/x.md");
}

#[test]
fn strict_hydrate_forgets_a_former_file_record_at_a_held_folder() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("keep.md", b"keep");
    hybrid.fake.seed("a/x.md", b"fresh");
    hybrid.hydrate(false).unwrap();
    seed_record(&hybrid, "a");

    assert_strict_boots_forget(&hybrid, "a", "a/x.md");
}

#[test]
fn strict_hydrate_forgets_a_former_file_record_when_the_mirror_was_lost() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("keep.md", b"keep");
    hybrid.fake.seed("a/x.md", b"fresh");
    seed_record(&hybrid, "a");

    assert_strict_boots_forget(&hybrid, "a", "a/x.md");
}

#[test]
fn strict_hydrate_forgets_a_record_under_a_listed_file_when_the_mirror_was_lost() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("keep.md", b"keep");
    hybrid.fake.seed("docs", b"fresh");
    seed_record(&hybrid, "docs/x.md");

    assert_strict_boots_forget(&hybrid, "docs/x.md", "docs");
}

#[test]
fn hydrate_never_classifies_or_follows_a_link() {
    for folder_position in [true, false] {
        for strict in [false, true] {
            let hybrid = HybridFixture::default();
            let outside = outside_with_keep(&hybrid);
            let (link, key) = if folder_position {
                ("img.png", "img.png/x.md")
            } else {
                ("docs", "docs")
            };
            symlink(&outside, hybrid.mirror_root.join(link)).unwrap();
            hybrid.fake.seed("keep.md", b"keep");
            hybrid.fake.seed(key, b"listed");
            let arm = format!("folder position {folder_position}, strict {strict}");

            let result = hybrid.hydrate(strict);

            if folder_position && strict {
                let failure = result.expect_err(&arm);
                assert!(
                    matches!(failure, ObjectHydrateError::Strict(_))
                        && failure
                            .to_string()
                            .contains("mirror write of 'img.png/x.md'"),
                    "{arm}: {failure:?}"
                );
            } else {
                result.unwrap_or_else(|failure| panic!("{arm}: {failure}"));
            }
            let entry = hybrid.mirror_root.join(link);
            if folder_position {
                assert!(entry.symlink_metadata().unwrap().is_symlink(), "{arm}");
            } else {
                assert!(entry.symlink_metadata().unwrap().is_file(), "{arm}");
                assert_eq!(fs::read(&entry).unwrap(), b"listed", "{arm}");
            }
            assert_eq!(sorted_names(&outside), ["keep.md"], "{arm}");
        }
    }
}

#[test]
fn hydrate_keeps_a_listed_entry_where_the_bucket_lists_both_kinds() {
    // A folder the bucket also lists as a file.
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("docs/a/x.md", b"x");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.seed("docs", b"file");
    let gets = hybrid.fake.get_count();

    hybrid.hydrate(false).unwrap();

    assert_eq!(hybrid.fake.get_count(), gets + 1);
    hybrid.store.scan().unwrap();
    assert_eq!(
        read(&hybrid, "docs/a/x.md").as_deref(),
        Some(b"x".as_slice())
    );
    assert!(
        hybrid
            .mirror_root
            .join("docs")
            .symlink_metadata()
            .unwrap()
            .is_dir()
    );

    // A file the bucket also lists as a folder.
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("img.png", b"image");
    hybrid.hydrate(false).unwrap();
    hybrid.fake.seed("img.png/x.md", b"x");
    let gets = hybrid.fake.get_count();

    hybrid.hydrate(false).unwrap();

    assert_eq!(hybrid.fake.get_count(), gets + 1);
    hybrid.store.scan().unwrap();
    assert_eq!(
        read(&hybrid, "img.png").as_deref(),
        Some(b"image".as_slice())
    );
}

#[test]
fn warm_hydrate_unlinks_a_recorded_link_where_the_bucket_lists_a_folder() {
    let hybrid = HybridFixture::default();
    let outside = outside_with_keep(&hybrid);
    let link = hybrid.mirror_root.join("img.png");
    symlink(&outside, &link).unwrap();
    seed_record(&hybrid, "img.png");
    hybrid.fake.seed("keep.md", b"keep");
    hybrid.fake.seed("img.png/x.md", b"fresh");

    hybrid.hydrate(false).unwrap();

    assert_eq!(
        link.symlink_metadata().map(|_| ()).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(sorted_names(&outside), ["keep.md"]);
    assert_eq!(hybrid.state.etag_of(&path("img.png")), None);

    hybrid.poll_once(|_| Ok(())).unwrap();
    hybrid.store.scan().unwrap();
    assert_eq!(
        read(&hybrid, "img.png/x.md").as_deref(),
        Some(b"fresh".as_slice())
    );
}

#[test]
fn warm_hydrate_keeps_a_record_under_a_linked_folder() {
    let hybrid = HybridFixture::default();
    let outside = hybrid.temp.path().join("outside");
    fs::create_dir_all(outside.join("b")).unwrap();
    let link = hybrid.mirror_root.join("a");
    symlink(&outside, &link).unwrap();
    seed_record(&hybrid, "a/b");
    hybrid.fake.seed("keep.md", b"keep");
    hybrid.fake.seed("a/b/x.md", b"fresh");

    hybrid.hydrate(false).unwrap();

    assert_eq!(
        MirrorState::new(hybrid.state_file.clone())
            .etag_of(&path("a/b"))
            .as_deref(),
        Some("\"old\"")
    );
    assert!(link.symlink_metadata().unwrap().is_symlink());
    assert_eq!(sorted_names(&outside), ["b"]);
    assert!(sorted_names(&outside.join("b")).is_empty());
}

#[test]
fn hydrate_warns_when_the_mirror_volume_folds_case() {
    let hybrid = HybridFixture::default();
    hybrid.fake.seed("keep.md", b"keep");
    // Decide independently of the probe whether this volume folds case.
    write_raw(&hybrid.temp.path().join("Case-Oracle"), b"");
    let folds = hybrid.temp.path().join("case-oracle").try_exists().unwrap();
    println!("mirror volume folds case: {folds}");

    let warnings = Warnings::default();
    let _interest = tracing::Dispatch::new(warnings.clone());
    tracing::subscriber::with_default(warnings.clone(), || {
        hybrid.hydrate(false).unwrap();
    });

    let warnings = warnings.0.lock().unwrap().clone();
    if folds {
        assert_eq!(warnings.len(), 1, "{warnings:#?}");
        assert!(
            warnings[0].contains("case-insensitive") && warnings[0].contains("DATA_DIR"),
            "{}",
            warnings[0]
        );
    } else {
        assert!(warnings.is_empty(), "{warnings:#?}");
    }
}
