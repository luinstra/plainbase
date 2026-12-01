use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use bytes::Bytes;
use http::{Request, Response};
use http_body_util::{BodyExt, Empty};
use hyper::body::Incoming;
use plainbase_objectstore::{Cancelled, ClientError, ObjectIo, ObjectTimeouts, Phase};
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
struct Peer {
    port: u16,
    requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Peer {
    fn start() -> Self {
        Self::with_listener(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap())
    }

    fn with_listener(listener: TcpListener) -> Self {
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let recorded = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(2)))
                            .unwrap();
                        let mut header = Vec::new();
                        let mut byte = [0];
                        while !header.ends_with(b"\r\n\r\n") {
                            stream.read_exact(&mut byte).unwrap();
                            header.push(byte[0]);
                        }
                        recorded.fetch_add(1, Ordering::Relaxed);
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        );
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(error) => panic!("test listener: {error}"),
                }
            }
        });
        Self {
            port,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    fn request(&self) -> Request<Empty<Bytes>> {
        Request::builder()
            .uri(format!("http://localhost:{}/", self.port))
            .body(Empty::new())
            .unwrap()
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

async fn body(response: Response<Incoming>) -> Result<Bytes, ClientError> {
    Ok(response.into_body().collect().await?.to_bytes())
}

#[test]
fn dual_family_localhost_prefers_the_ipv4_listener() {
    let ipv6 = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    let port = ipv6.local_addr().unwrap().port();
    let ipv4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    let ipv6 = Peer::with_listener(ipv6);
    let ipv4 = Peer::with_listener(ipv4);
    let io = ObjectIo::new().unwrap();
    let addresses: Vec<_> =
        io.run(async { ("localhost", port).to_socket_addrs().unwrap().collect() });
    assert_eq!(addresses.len(), 2);
    assert!(
        addresses[0].is_ipv6(),
        "the resolver must expose the order regression: {addresses:?}"
    );
    assert!(addresses[1].is_ipv4());
    assert_eq!(
        io.run(io.send(ipv4.request(), ObjectTimeouts::default(), body))
            .unwrap(),
        "ok"
    );
    assert_eq!(ipv4.requests.load(Ordering::Relaxed), 1);
    assert_eq!(ipv6.requests.load(Ordering::Relaxed), 0);
}

#[test]
fn dual_family_localhost_connects_to_an_ipv6_only_listener() {
    let listener = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let io = ObjectIo::new().unwrap();
    let addresses: Vec<_> =
        io.run(async { ("localhost", port).to_socket_addrs().unwrap().collect() });
    assert!(
        addresses.iter().any(|address| address.is_ipv4()),
        "{addresses:?}"
    );
    assert!(
        addresses.iter().any(|address| address.is_ipv6()),
        "{addresses:?}"
    );
    let peer = Peer::with_listener(listener);
    assert_eq!(
        io.run(io.send(peer.request(), ObjectTimeouts::default(), body))
            .unwrap()
            .as_ref(),
        b"ok"
    );
    assert_eq!(peer.requests.load(Ordering::Relaxed), 1);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "Exercises the bridge from a foreign runtime's blocking thread"
)]
fn concurrent_os_threads_and_a_foreign_blocking_thread_can_drive_the_private_runtime() {
    let io = Arc::new(ObjectIo::new().unwrap());
    let barrier = Arc::new(Barrier::new(4));
    let (done, completed) = mpsc::channel();
    let mut threads = Vec::new();
    for value in 0..4 {
        let io = io.clone();
        let barrier = barrier.clone();
        let done = done.clone();
        threads.push(thread::spawn(move || {
            barrier.wait();
            let result = io.run(async {
                tokio::time::sleep(Duration::from_millis(10)).await;
                value
            });
            done.send(result).unwrap();
        }));
    }
    let mut values = Vec::new();
    for _ in 0..4 {
        values.push(completed.recv_timeout(Duration::from_secs(5)).unwrap());
    }
    values.sort_unstable();
    assert_eq!(values, (0..4).collect::<Vec<_>>());
    for worker in threads {
        worker.join().unwrap();
    }

    let foreign = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    foreign.spawn_blocking(move || {
        let value = io.run(async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            9
        });
        done.send(value).unwrap();
    });
    assert_eq!(completed.recv_timeout(Duration::from_secs(5)).unwrap(), 9);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "Saturates the foreign blocking pool and proves the DNS starvation control"
)]
fn localhost_resolution_uses_the_private_pool_and_the_main_pool_control_trips_the_watchdog() {
    let peer = Peer::start();
    let io = Arc::new(ObjectIo::new().unwrap());
    let foreign = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (done, completed) = mpsc::channel();
    let transport = io.clone();
    let request = peer.request();
    foreign.spawn_blocking(move || {
        done.send(transport.run(transport.send(request, ObjectTimeouts::default(), body)))
            .unwrap();
    });
    assert_eq!(
        completed
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
            .as_ref(),
        b"ok"
    );
    assert_eq!(peer.requests.load(Ordering::Relaxed), 1);

    let main = foreign.handle().clone();
    let request = peer.request();
    let (done, completed) = mpsc::channel();
    foreign.spawn_blocking(move || {
        // Deliberately run this exchange on the foreign runtime. Its DNS resolution queues behind
        // this sole blocking worker, which is waiting for the exchange to complete.
        let mut wrong_pool =
            main.spawn(async move { io.send(request, ObjectTimeouts::default(), body).await });
        let timer = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let timed_out = timer.block_on(async {
            tokio::time::timeout(Duration::from_millis(200), &mut wrong_pool)
                .await
                .is_err()
        });
        wrong_pool.abort();
        done.send(timed_out).unwrap();
    });
    assert!(
        completed.recv_timeout(Duration::from_secs(5)).unwrap(),
        "the starvation control must hit its watchdog"
    );
    assert_eq!(peer.requests.load(Ordering::Relaxed), 1);
}

fn stalled_peer(
    response: &'static [u8],
) -> (
    Request<Empty<Bytes>>,
    mpsc::Receiver<()>,
    mpsc::Receiver<bool>,
    JoinHandle<()>,
) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (started, ready) = mpsc::channel();
    let (closed, observed) = mpsc::channel();
    let worker = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut header = Vec::new();
        let mut byte = [0];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
        }
        stream.write_all(response).unwrap();
        started.send(()).unwrap();
        // Neither a timeout nor cancellation may leave a detached connection driver alive.
        closed
            .send(matches!(stream.read(&mut byte), Ok(0)))
            .unwrap();
    });
    let request = Request::builder()
        .uri(format!("http://localhost:{port}/"))
        .body(Empty::new())
        .unwrap();
    (request, ready, observed, worker)
}

#[test]
fn stalled_response_body_hits_the_socket_gap_bound_and_closes_the_socket() {
    let io = ObjectIo::new().unwrap();
    let (request, ready, closed, worker) =
        stalled_peer(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\na");
    let bounds = ObjectTimeouts {
        request: Duration::from_secs(2),
        socket_gap: Duration::from_millis(100),
        ..ObjectTimeouts::default()
    };
    let result = io.run(io.send(request, bounds, body));
    ready.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(
        matches!(result, Err(ClientError::Timeout(Phase::Body))),
        "{result:?}"
    );
    assert!(closed.recv_timeout(Duration::from_secs(1)).unwrap());
    worker.join().unwrap();
}

#[test]
fn cancelling_a_stalled_exchange_closes_the_socket_and_a_later_run_still_succeeds() {
    let io = ObjectIo::new().unwrap();
    let (request, ready, closed, worker) = stalled_peer(b"");
    let token = CancellationToken::new();
    let cancel = token.clone();
    let canceller = thread::spawn(move || {
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        cancel.cancel();
    });
    let result = io.run_cancellable(&token, io.send(request, ObjectTimeouts::default(), body));
    assert!(matches!(result, Err(Cancelled)));
    assert!(closed.recv_timeout(Duration::from_secs(1)).unwrap());
    canceller.join().unwrap();
    worker.join().unwrap();
    let peer = Peer::start();
    assert_eq!(
        io.run(io.send(peer.request(), ObjectTimeouts::default(), body))
            .unwrap()
            .as_ref(),
        b"ok"
    );
}
