use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use plainbase_config::{PlainbaseConfig, StorageBackend};
use plainbase_fs::IgnoreRules;
use plainbase_store::search::SearchDb;

#[path = "support/command.rs"]
pub mod command;
use command::{
    CommandFixtureError, IdentitySafeFailureAccumulator, OfflineStoreFixture, Stage0cOwnedChild,
    Stage0cParentDeadline, Stage0cProbeFailure, Stage0cReadiness, resume_with_cleanup,
    with_list_refusal_endpoint,
};

fn object_config(data: &Path) -> PlainbaseConfig {
    let mut config = PlainbaseConfig::new(
        data.join("content"),
        data.to_owned(),
        "127.0.0.1".to_owned(),
        0,
    );
    config.storage.backend = StorageBackend::Object;
    config.storage.endpoint = Some("http://127.0.0.1:1".into());
    config.storage.bucket = Some("docs".into());
    config.storage.access_key_id = Some("test".into());
    config.storage.secret_access_key = Some("test".into());
    config
}

#[test]
fn offline_fixture_observes_the_factory_close_before_rescue() -> Result<(), CommandFixtureError> {
    let data = tempfile::tempdir()?;
    let config = object_config(data.path());

    let mut fixture = OfflineStoreFixture::default();
    let search = (fixture.operations().open_search)(&data.path().join("search.db"))?;
    search.close()?;
    let connections = fixture.connections();
    assert_eq!(connections.len(), SearchDb::READER_POOL_SIZE + 1);
    for connection in connections {
        assert_eq!(connection.close_count(), 1);
        assert!(connection.is_closed());
    }
    let observed = Arc::new(AtomicUsize::new(0));
    fixture.on_client_close({
        let observed = Arc::clone(&observed);
        move || {
            observed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    });
    let open = fixture.open_object_then_fail(|| io::Error::other("assembly refused").into());
    let error = open(
        &config,
        IgnoreRules::default(),
        Arc::new(|_| Ok(false)),
        Arc::new(|| panic!("rows are unused during construction")),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "assembly refused");
    assert_eq!(fixture.stores().len(), 1);
    let clients = fixture.clients();
    let [client] = clients.as_slice() else {
        panic!("expected one client, got {clients:?}");
    };
    assert_eq!(observed.load(Ordering::SeqCst), 1);
    assert_eq!(client.close_count(), 1);
    client.assert_transport_closed();
    fixture.close()?;
    assert_eq!(client.close_count(), 1);
    Ok(())
}

#[test]
fn counted_close_with_open_idle_delegate_fails_until_rescue() -> Result<(), CommandFixtureError> {
    let data = tempfile::tempdir()?;
    let mut fixture = OfflineStoreFixture::default();
    let _store = fixture.open_real_object()(
        &object_config(data.path()),
        IgnoreRules::default(),
        Arc::new(|_| Ok(false)),
        Arc::new(|| panic!("rows are unused during construction")),
    )?;
    let clients = fixture.clients();
    let [client] = clients.as_slice() else {
        panic!("expected one client, got {clients:?}");
    };

    // Model a wrapper that records close and omits the call to its delegate.
    client.record_close();
    assert_eq!(client.close_count(), 1);
    assert!(!client.transport_active());
    assert!(panic::catch_unwind(AssertUnwindSafe(|| client.assert_transport_closed())).is_err());

    fixture.close()?;
    client.assert_transport_closed();
    assert_eq!(client.close_count(), 1);
    Ok(())
}

#[test]
fn list_endpoint_replies_after_split_headers() -> Result<(), CommandFixtureError> {
    with_list_refusal_endpoint(|endpoint, requests| {
        let mut stream = TcpStream::connect(endpoint.strip_prefix("http://").unwrap())?;
        stream.set_read_timeout(Some(Duration::from_millis(250)))?;
        stream.write_all(b"GET /docs?list-type=2 HTTP/1.1\r\nHost: localhost\r\n")?;
        let early_read = stream.read(&mut [0]);
        assert!(
            early_read.is_err_and(|error| matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            )),
            "endpoint responded or closed before the final header"
        );

        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.write_all(b"\r\n")?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        assert!(response.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));
        assert!(response.ends_with("\r\n\r\nLIST refused"));
        assert_eq!(requests.load(Ordering::SeqCst), 1);
        Ok(())
    })
}

#[test]
fn probe_cleanup_reports_secondaries_in_order_and_resumes_the_original_panic() {
    let mut diagnostics = Vec::new();
    let mut failures = IdentitySafeFailureAccumulator::default();
    failures.add(Some(Arc::new(io::Error::other("termination failed"))));
    failures.add(Some(Arc::new(io::Error::other("drain failed"))));
    let cleanup = Stage0cProbeFailure::finish(failures).unwrap_err();
    let primary = Arc::new("tracking panic");
    let caught = panic::catch_unwind(AssertUnwindSafe(|| {
        resume_with_cleanup(
            Box::new(Arc::clone(&primary)),
            Some(&cleanup),
            &mut diagnostics,
        )
    }))
    .unwrap_err();
    assert!(Arc::ptr_eq(
        &primary,
        &caught.downcast::<Arc<&str>>().unwrap()
    ));
    assert_eq!(
        diagnostics,
        b"cleanup: termination failed\ncleanup: drain failed\n"
    );
}

#[test]
fn probe_close_gives_the_child_time_to_handle_sigterm() -> Result<(), CommandFixtureError> {
    let data = tempfile::tempdir()?;
    let ready = data.path().join("ready");
    let parent = Stage0cParentDeadline::new(Duration::from_secs(5))?;
    let mut command = Command::new("sh");
    command
        .args([
            "-c",
            "trap 'exit 42' TERM\n: > \"$1\"\nwhile true\ndo\n  sleep 0.01\ndone",
            "probe",
        ])
        .arg(&ready);
    let child = Stage0cOwnedChild::spawn(command, parent, "graceful probe")?;
    while !ready.try_exists()? {
        parent.check("SIGTERM handler setup")?;
        thread::sleep(Duration::from_millis(1));
    }
    child.close()?;
    assert_eq!(child.status()?.and_then(|status| status.code()), Some(42));
    Ok(())
}

#[test]
fn readiness_stays_signalled_after_the_first_wait() -> io::Result<()> {
    let parent = Stage0cParentDeadline::new(Duration::from_secs(1))?;
    let readiness = Stage0cReadiness::default();
    readiness.signal();
    for _ in 0..2 {
        assert!(parent.await_latch(&readiness, "fixture readiness", Duration::from_millis(50))?);
    }
    Ok(())
}
