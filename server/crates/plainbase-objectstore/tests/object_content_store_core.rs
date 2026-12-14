pub mod support;

use std::fs;
use std::sync::atomic::Ordering;

use plainbase_domain::content::{StoreRead, TreePath};
use plainbase_objectstore::{ClientError, MirrorState};
use support::hybrid_fixture::{HybridFixture, HybridFixtureOptions};
use tokio_util::sync::CancellationToken;

#[test]
fn a_preview_read_miss_reports_no_bytes_even_when_the_mirror_is_absent() {
    let hybrid = HybridFixture::default();
    fs::remove_dir(&hybrid.mirror_root).unwrap();
    let path = TreePath::require("missing.md").unwrap();

    let scan = hybrid.store.scan().unwrap();
    assert!(scan.files.is_empty());
    assert!(scan.folders.is_empty());
    assert!(scan.issues.is_empty());
    assert!(!scan.complete);
    assert_eq!(hybrid.store.latest_manifest(), None);
    assert_eq!(
        hybrid.store.read_classified(&path).unwrap(),
        StoreRead::NoBytes
    );
}

#[test]
fn rebind_forgets_old_etags_on_disk_without_changing_served_bytes() {
    let hybrid = HybridFixture::default();
    let path = TreePath::require("readable.md").unwrap();
    let bytes = b"still here";
    hybrid.seed_existing(&path, bytes).unwrap();
    assert!(
        MirrorState::new(hybrid.state_file.clone())
            .etag_of(&path)
            .is_some()
    );
    assert_eq!(hybrid.store.stat(&path).unwrap().size_bytes, 10);
    hybrid
        .fake
        .set_on_network_op(|| panic!("rebind must only invalidate local state"));

    hybrid.store.rebind();

    assert_eq!(hybrid.state.etag_of(&path), None);
    assert_eq!(
        MirrorState::new(hybrid.state_file.clone()).etag_of(&path),
        None
    );
    assert_eq!(
        hybrid.store.read_classified(&path).unwrap(),
        StoreRead::Bytes(bytes.to_vec())
    );
    let scan = hybrid.store.scan().unwrap();
    assert!(!scan.complete);
    assert_eq!(
        scan.files
            .into_iter()
            .map(|file| file.path)
            .collect::<Vec<_>>(),
        [path]
    );
}

#[test]
fn history_bundle_transfers_use_the_reserved_key_and_preserve_absence_and_errors() {
    let hybrid = HybridFixture::with_options(HybridFixtureOptions {
        key_prefix: "docs/".into(),
        ..HybridFixtureOptions::default()
    });
    let source = hybrid.temp.path().join("source.bundle");
    let target = hybrid.temp.path().join("target.bundle");
    let key = "docs/.plainbase/history.bundle";
    let bytes = b"history bundle";

    assert!(!hybrid.store.fetch_history_bundle_to(&source).unwrap());
    assert!(!source.exists());
    hybrid.store.put_history_bundle(bytes).unwrap();
    assert!(hybrid.store.fetch_history_bundle_to(&source).unwrap());
    assert_eq!(fs::read(&source).unwrap(), bytes);

    // File upload replaces the existing bundle unconditionally at the same key.
    hybrid.fake.seed(key, b"previous upload");
    hybrid.store.put_history_bundle_from(&source).unwrap();
    assert_eq!(hybrid.fake.key_count(), 1);
    assert_eq!(
        hybrid.fake.current_bytes(key).as_deref(),
        Some(bytes.as_slice())
    );
    assert!(hybrid.store.fetch_history_bundle_to(&target).unwrap());
    assert_eq!(fs::read(&target).unwrap(), bytes);

    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        hybrid
            .store
            .put_history_bundle_from_cancellable(&source, &cancel),
        Err(ClientError::Cancelled)
    ));
    assert_eq!(hybrid.fake.put_count(), 2);

    hybrid
        .store
        .put_history_bundle_from_cancellable(&source, &CancellationToken::new())
        .unwrap();
    assert_eq!(hybrid.fake.put_options(), vec![(None, Some(600_000)); 3]);

    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);
    assert!(matches!(
        hybrid.store.fetch_history_bundle_to(&target),
        Err(ClientError::Connect(_))
    ));
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert_eq!(hybrid.fake.file_get_timeouts(), [Some(600_000); 4]);
    assert_eq!(hybrid.fake.file_put_timeouts(), [Some(600_000); 2]);
    hybrid.store.close();
    assert_eq!(hybrid.fake.close_count(), 1);
}
