use std::error::Error;
use std::future::{pending, poll_fn};
use std::io;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{
    Arc,
    mpsc::{self, RecvTimeoutError},
};
use std::task::Poll;
use std::time::{Duration, Instant};

use plainbase_domain::content::{CasResult, TreePath};
use plainbase_domain::service::CitationFactory;
use tokio::runtime::Builder;
use tokio_util::future::FutureExt;
use tokio_util::sync::CancellationToken;

use crate::object_content_store::tests::{s3_mirror_store, seed_cas_cache};
use crate::object_io::test_server::WireServer;
use crate::{
    ClientError, ObjectContentStore, ObjectHydrateError, ObjectIo, ObjectListError, Phase,
    S3ClientConfig, S3ObjectClient,
};

const REQUEST: Duration = Duration::from_secs(1);
const CONNECT: Duration = REQUEST;
const ORIGINAL: &[u8] = b"original";
const REPLACEMENT: &[u8] = b"replacement";
const OLD_ETAG: &str = "\"old\"";

fn config(endpoint: String, connect: Duration, request: Duration) -> S3ClientConfig {
    let mut config = S3ClientConfig::new(
        endpoint,
        "us-east-1".into(),
        "bucket".into(),
        "test".into(),
        "test".into(),
    );
    config.connect_timeout_millis = connect.as_millis().try_into().unwrap();
    config.request_timeout_millis = request.as_millis().try_into().unwrap();
    config
}

fn cas(store: &ObjectContentStore<S3ObjectClient>, path: &TreePath) -> CasResult {
    store.compare_and_swap_write(
        path,
        &CitationFactory.content_hash(ORIGINAL),
        REPLACEMENT,
        &|bytes| CitationFactory.content_hash(bytes),
    )
}

fn refused_then_pending() -> (Arc<ObjectIo>, Arc<AtomicUsize>) {
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&attempts);
    let io = ObjectIo::with_test_connector(Box::new(move |host, port| {
        assert_eq!((host, port), ("localhost", 80));
        let attempt = calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            if attempt == 0 {
                Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    "Connection refused",
                ))
            } else {
                pending().await
            }
        })
    }))
    .unwrap();
    (Arc::new(io), attempts)
}

fn untrusted_client() -> Arc<ObjectIo> {
    // Trust no certificates so the result is independent of the host's trust store.
    Arc::new(ObjectIo::without_trust_roots_for_test().unwrap())
}

#[test]
fn cache_hit_cas_times_out_on_one_put_and_one_head() {
    let peer = WireServer::start_silent(REQUEST * 3);
    let (_temp, store) =
        s3_mirror_store(untrusted_client(), config(peer.url(""), CONNECT, REQUEST));
    let path = TreePath::require("page.md").unwrap();
    seed_cas_cache(&store, &path, ORIGINAL, OLD_ETAG);

    let start = Instant::now();
    let result = cas(&store, &path);
    let elapsed = start.elapsed();

    assert_eq!(
        result,
        CasResult::Unreadable {
            cause: "outcome_unknown: object request timed out during Exchange".into(),
            target_mutated: true,
        }
    );
    assert!(
        (REQUEST * 2..=REQUEST * 5 / 2).contains(&elapsed),
        "CAS took {elapsed:?}"
    );
    let requests = peer.requests.lock().unwrap();
    let [put, head] = requests.as_slice() else {
        panic!("expected exactly one PUT and one HEAD, saw {requests:?}");
    };
    assert_eq!(
        (put.method.as_str(), put.target.as_str()),
        ("PUT", "/bucket/page.md")
    );
    assert_eq!(put.header("if-match"), Some(OLD_ETAG));
    assert_eq!(put.body, REPLACEMENT);
    assert_eq!(
        (head.method.as_str(), head.target.as_str()),
        ("HEAD", "/bucket/page.md")
    );
    assert!(store.transport_idle_for_test());
}

#[test]
fn cache_hit_cas_stops_after_one_refused_connection() {
    let (io, attempts) = refused_then_pending();
    let (_temp, store) =
        s3_mirror_store(io, config("http://localhost".into(), CONNECT, REQUEST * 2));
    let path = TreePath::require("page.md").unwrap();
    seed_cas_cache(&store, &path, ORIGINAL, OLD_ETAG);

    assert_eq!(
        cas(&store, &path),
        CasResult::unreadable("Connection refused")
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn cache_hit_cas_attempts_readback_after_an_untrusted_tls_handshake() {
    let peer = WireServer::start_untrusted_tls(REQUEST * 3);
    let endpoint = format!("https://localhost:{}", peer.port);
    let (_temp, store) = s3_mirror_store(untrusted_client(), config(endpoint, CONNECT, REQUEST));
    let path = TreePath::require("page.md").unwrap();
    seed_cas_cache(&store, &path, ORIGINAL, OLD_ETAG);

    assert_eq!(
        cas(&store, &path),
        CasResult::Unreadable {
            cause: "outcome_unknown: invalid peer certificate: UnknownIssuer".into(),
            target_mutated: true,
        }
    );
    // The cache hit bypasses GET, and both the PUT and its read-back must start TLS.
    assert_eq!(peer.connection_count(), 2);
    assert!(store.transport_idle_for_test());
}

fn hydrate_refusal(
    store: &ObjectContentStore<S3ObjectClient>,
    expected: &str,
    check_cause: impl FnOnce(&ClientError),
) {
    let error = store
        .hydrate(true, || {
            panic!("a failed LIST cannot reach dirty-path reconciliation")
        })
        .unwrap_err();
    assert_eq!(error.to_string(), expected);
    let ObjectHydrateError::List(refusal) = error else {
        panic!("expected a LIST refusal, saw {error:?}");
    };
    let Some(ObjectListError::Client(cause)) = refusal
        .source()
        .and_then(|source| source.downcast_ref::<ObjectListError>())
    else {
        panic!("the LIST refusal lost its typed transport cause: {refusal:?}");
    };
    check_cause(cause);
    assert!(store.transport_idle_for_test());
}

#[test]
fn hydrate_reports_the_self_check_refusal_when_the_peer_never_answers() {
    let peer = WireServer::start_silent(REQUEST * 3);
    let (_temp, store) =
        s3_mirror_store(untrusted_client(), config(peer.url(""), CONNECT, REQUEST));

    hydrate_refusal(
        &store,
        "object storage self-check failed: object request timed out during Exchange. \
         Check the endpoint, bucket, credentials, and this host's clock (SigV4); \
         never disable certificate validation to fix this.",
        |cause| {
            assert!(
                matches!(cause, ClientError::Timeout(Phase::Exchange)),
                "{cause:?}"
            )
        },
    );
    let requests = peer.requests.lock().unwrap();
    let [list] = requests.as_slice() else {
        panic!("expected exactly one LIST, saw {requests:?}");
    };
    assert_eq!(list.method, "GET");
    assert!(list.target.starts_with("/bucket?list-type=2"), "{list:?}");
}

#[test]
fn hydrate_reports_the_unreachable_refusal_for_refused_and_pending_connects() {
    let (io, attempts) = refused_then_pending();
    let (_temp, store) =
        s3_mirror_store(io, config("http://localhost".into(), CONNECT, REQUEST * 2));

    hydrate_refusal(
        &store,
        "object storage endpoint is unreachable: Connection refused. \
         Check storage.object.endpoint and network reachability; object-mode boot requires the bucket.",
        |cause| {
            assert!(
                matches!(cause, ClientError::Connect(error)
            if error.kind() == io::ErrorKind::ConnectionRefused),
                "{cause:?}"
            )
        },
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    hydrate_refusal(
        &store,
        "object storage endpoint is unreachable: object connect timed out. \
         Check storage.object.endpoint and network reachability; object-mode boot requires the bucket.",
        |cause| {
            assert!(
                matches!(cause, ClientError::Connect(error)
            if error.kind() == io::ErrorKind::TimedOut),
                "{cause:?}"
            )
        },
    );
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

#[test]
fn hydrate_reports_the_tls_refusal_for_an_untrusted_certificate() {
    let peer = WireServer::start_untrusted_tls(REQUEST * 3);
    let endpoint = format!("https://localhost:{}", peer.port);
    let (_temp, store) = s3_mirror_store(untrusted_client(), config(endpoint, CONNECT, REQUEST));

    hydrate_refusal(
        &store,
        "object storage TLS self-check failed against the configured endpoint: \
         invalid peer certificate: UnknownIssuer. \
         Fix the endpoint or the CA trust of this host; never disable certificate validation to fix this.",
        |cause| {
            assert!(
                matches!(
                    cause,
                    ClientError::Tls(rustls::Error::InvalidCertificate(
                        rustls::CertificateError::UnknownIssuer
                    ))
                ),
                "{cause:?}"
            )
        },
    );
    assert_eq!(peer.connection_count(), 1);
}

#[expect(
    clippy::disallowed_methods,
    reason = "Exercise the object bridge from the sole blocking worker of a simulated server runtime"
)]
fn run_blocking_with_watchdog<T: Send + 'static>(
    watchdog: Duration,
    resolve_on_main: bool,
    run: impl FnOnce(Arc<ObjectIo>) -> T + Send + 'static,
) -> Result<T, RecvTimeoutError> {
    let main = Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (resolving, resolution_started) = mpsc::channel();
    let cancel = CancellationToken::new();
    let io = if resolve_on_main {
        let main = main.handle().clone();
        let cancel = cancel.clone();
        ObjectIo::with_test_connector(Box::new(move |host, port| {
            let host = host.to_owned();
            let resolving = resolving.clone();
            // The CAS holds the only blocking slot, so this lookup must wait in the queue.
            let mut resolution = main.spawn(async move {
                let mut lookup = pin!(tokio::net::lookup_host((host.as_str(), port)));
                let _ = match poll_fn(|cx| Poll::Ready(lookup.as_mut().poll(cx))).await {
                    Poll::Pending => {
                        let _ = resolving.send(());
                        lookup.await
                    }
                    Poll::Ready(result) => result,
                }?;
                Err(io::Error::other(
                    "borrowed resolution unexpectedly completed",
                ))
            });
            let cancel = cancel.clone();
            Box::pin(async move {
                if let Some(result) = (&mut resolution).with_cancellation_token(&cancel).await {
                    result.map_err(io::Error::other)?
                } else {
                    resolution.abort();
                    Err(io::Error::other("watchdog cancelled borrowed resolution"))
                }
            })
        }))
    } else {
        ObjectIo::without_trust_roots_for_test()
    }
    .unwrap();
    let (done, completed) = mpsc::channel();
    main.spawn_blocking(move || {
        let _ = done.send(run(Arc::new(io)));
    });
    let started = resolve_on_main.then(|| resolution_started.recv_timeout(watchdog));
    let outcome = completed.recv_timeout(watchdog);
    cancel.cancel();
    let released = (resolve_on_main && matches!(outcome, Err(RecvTimeoutError::Timeout)))
        .then(|| completed.recv_timeout(watchdog));
    main.shutdown_timeout(watchdog);
    if let Some(started) = started {
        started.expect("the cache-miss CAS must queue the borrowed lookup");
    }
    if let Some(released) = released {
        released.expect("the control must release the blocking worker after the watchdog");
    }
    outcome
}

fn cache_miss_cas_on_only_blocking_worker(
    endpoint: String,
    request: Duration,
    resolve_on_main: bool,
) -> Result<CasResult, RecvTimeoutError> {
    // A connect deadline must outlast the independent watchdog, so it cannot hide starvation.
    let watchdog = request / 4;
    let config = config(endpoint, request, request);
    run_blocking_with_watchdog(watchdog, resolve_on_main, move |io| {
        let (_temp, store) = s3_mirror_store(io, config);
        let path = TreePath::require("page.md").unwrap();
        let result = cas(&store, &path);
        if matches!(result, CasResult::Written { .. }) {
            store.scan().unwrap();
            assert_eq!(store.read(&path).unwrap().as_deref(), Some(REPLACEMENT));
        }
        result
    })
}

#[test]
fn cache_miss_cas_completes_on_the_only_server_blocking_worker() {
    let request = REQUEST * 10;
    let peer = WireServer::start_with_timeout(request, |wire| match wire.method.as_str() {
        "GET" => b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nETag: \"old\"\r\n\r\noriginal".to_vec(),
        "PUT" => b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nETag: \"new\"\r\n\r\n".to_vec(),
        method => panic!("unexpected {method}: {wire:?}"),
    });
    let result = match cache_miss_cas_on_only_blocking_worker(peer.url(""), request, false) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => panic!("cache-miss CAS tripped the watchdog: Timeout"),
        Err(RecvTimeoutError::Disconnected) => panic!("cache-miss CAS hop closure panicked"),
    };
    assert_eq!(
        result,
        CasResult::Written {
            new_hash: CitationFactory.content_hash(REPLACEMENT)
        }
    );
    let requests = peer.requests.lock().unwrap();
    let [get, put] = requests.as_slice() else {
        panic!("expected an authority GET followed by a conditional PUT, saw {requests:?}");
    };
    assert_eq!(
        (get.method.as_str(), get.target.as_str()),
        ("GET", "/bucket/page.md")
    );
    assert_eq!(
        (put.method.as_str(), put.target.as_str()),
        ("PUT", "/bucket/page.md")
    );
    assert_eq!(put.header("if-match"), Some(OLD_ETAG));
    assert_eq!(put.body, REPLACEMENT);
}

#[test]
fn cache_miss_cas_with_borrowed_resolution_trips_the_watchdog() {
    let result =
        cache_miss_cas_on_only_blocking_worker("http://localhost".into(), REQUEST * 10, true);
    assert_eq!(result, Err(RecvTimeoutError::Timeout));
}
