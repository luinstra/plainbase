//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectMirrorLossTest.kt`.
//! Also ports `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectMirrorNfcSweepTest.kt`.

pub mod support;

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::Path;

use plainbase_domain::content::TreePath;
use plainbase_fs::close_file;
use support::hybrid_fixture::HybridFixture;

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
fn a_confirmed_poll_apply_sweeps_the_stale_nfc_equivalent_sibling_no_stale_sibling_wins_a_later_read()
 {
    let hybrid = HybridFixture::default();
    if !preserves_normalization(hybrid.temp.path()) {
        return;
    }
    write_raw(&hybrid.mirror_root.join(NFD), b"stale");
    hybrid.fake.seed(NFC, b"fresh");

    hybrid.poll_once(|_| Ok(())).unwrap();

    assert_swept(&hybrid, &TreePath::require(NFC).unwrap());
}

#[test]
fn a_replace_in_place_apply_still_sweeps_the_stale_sibling_o2_no_replacing_in_place_skip() {
    let hybrid = HybridFixture::default();
    if !preserves_normalization(hybrid.temp.path()) {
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
    if !preserves_normalization(hybrid.temp.path()) {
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

fn preserves_normalization(dir: &Path) -> bool {
    // A folding filesystem exposes both spellings as one file, so no sibling can coexist.
    close_file(fs::File::create(dir.join(NFD)).unwrap()).unwrap();
    !dir.join(NFC).try_exists().unwrap()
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
