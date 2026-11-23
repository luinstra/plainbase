//! Port of `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectOutageTest.kt`.

pub mod support;

use std::io;
use std::sync::atomic::Ordering;

use plainbase_domain::content::{CreateResult, TreePath};
use plainbase_domain::service::{CitationFactory, RootStoreError};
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

#[test]
fn outage_create_exclusive_on_an_outage_unreadable_target_mutated_false() {
    let hybrid = HybridFixture::default();
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);
    let result =
        hybrid
            .store
            .create_exclusive(&TreePath::require("new.md").unwrap(), b"x", &|bytes| {
                CitationFactory.content_hash(bytes)
            });
    assert!(matches!(
        result,
        CreateResult::Unreadable {
            target_mutated: false,
            ..
        }
    ));
    assert_eq!(hybrid.fake.put_count(), 1);
    assert_eq!(hybrid.fake.get_count(), 0);
}

#[test]
fn outage_write_retries_once_then_throws_the_port_contract_never_silently_swallowing_the_failure() {
    let hybrid = HybridFixture::default();
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);
    let error = hybrid
        .store
        .write(&TreePath::require("audit.md").unwrap(), b"x")
        .unwrap_err();
    assert!(matches!(
        error,
        RootStoreError::Io(error) if error.kind() == io::ErrorKind::ConnectionRefused
    ));
    assert_eq!(hybrid.fake.put_count(), 2);
}

#[test]
fn outage_the_poll_logs_and_mutates_nothing_retrying_next_cycle() {
    let hybrid = HybridFixture::default();
    let path = TreePath::require("poll-outage.md").unwrap();
    hybrid.seed_existing(&path, b"v1").unwrap();
    hybrid.fake.connect_refusal.store(true, Ordering::SeqCst);

    let mut events = Vec::new();
    hybrid
        .poll_once(|path| {
            events.push(path.clone());
            Ok(())
        })
        .unwrap();

    assert!(events.is_empty());
    assert_eq!(
        hybrid.store.read(&path).unwrap().as_deref(),
        Some(&b"v1"[..])
    );
}
