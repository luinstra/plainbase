//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectOutageTest.kt`.

pub mod support;

use std::sync::atomic::Ordering;

use plainbase_domain::content::TreePath;
use support::hybrid_fixture::HybridFixture;

#[test]
fn outage_reads_keep_serving_mirror_bytes_delegation_is_local_no_network_involved() {
    let hybrid = HybridFixture::default();
    let path = TreePath::require("readable.md").unwrap();
    let bytes = b"still here";
    hybrid.seed_existing(&path, bytes).unwrap();
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);
    hybrid
        .fake
        .set_on_network_op(|| panic!("mirror reads must not use the network"));

    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    assert_eq!(
        hybrid
            .store
            .scan()
            .unwrap()
            .files
            .iter()
            .map(|file| &file.path)
            .collect::<Vec<_>>(),
        [&path]
    );
    assert_eq!(
        hybrid
            .store
            .list(None)
            .iter()
            .map(|entry| entry.path())
            .collect::<Vec<_>>(),
        [&path]
    );
}
