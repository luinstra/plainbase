//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectMirrorLossTest.kt`.

pub mod support;

use std::fs;

use support::hybrid_fixture::HybridFixture;

#[test]
fn a_never_hydrated_store_with_no_mirror_is_available_and_scans_empty_the_preview_fresh_install_seam()
 {
    let hybrid = HybridFixture::default();
    fs::remove_dir_all(&hybrid.mirror_root).unwrap();

    assert!(hybrid.store.available().unwrap());
    assert!(hybrid.store.scan().unwrap().files.is_empty());
}
