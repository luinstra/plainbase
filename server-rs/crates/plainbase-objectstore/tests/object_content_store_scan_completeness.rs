//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectContentStoreScanCompletenessTest.kt`.

pub mod support;

use support::hybrid_fixture::HybridFixture;

#[test]
fn a_store_that_has_never_listed_vouches_for_nothing_not_even_that_its_mirror_is_a_whole_corpus() {
    let hybrid = HybridFixture::default();

    assert!(!hybrid.store.scan().unwrap().complete);
}
