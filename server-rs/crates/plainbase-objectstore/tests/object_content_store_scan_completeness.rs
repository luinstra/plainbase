//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectContentStoreScanCompletenessTest.kt`.

pub mod support;

use plainbase_domain::content::TreePath;
use support::hybrid_fixture::HybridFixture;

#[test]
fn a_store_that_has_never_listed_vouches_for_nothing_not_even_that_its_mirror_is_a_whole_corpus() {
    let hybrid = HybridFixture::default();

    assert!(!hybrid.store.scan().unwrap().complete);
}

#[test]
fn stale_same_path_bytes_make_the_generation_incomplete_the_etag_is_the_point_not_the_file_name() {
    let hybrid = HybridFixture::default();
    let hydrated = TreePath::require("hydrated.md").unwrap();
    let key = hybrid.mirror.resolve_repo_relative_path(&hydrated);
    hybrid.fake.seed(&key, b"# Hydrated\n");
    hybrid.hydrate(false).unwrap();
    assert!(hybrid.store.scan().unwrap().complete);

    hybrid.fake.seed(&key, b"# Hydrated, rewritten\n");
    hybrid.fake.fail_next_get_for(key);
    hybrid.poll_once(|_| Ok(())).unwrap();

    assert!(!hybrid.store.scan().unwrap().complete);
    assert_eq!(
        hybrid.store.read(&hydrated).unwrap().as_deref(),
        Some(b"# Hydrated\n".as_slice())
    );
}
