//! Shared fixture for the Plainbase HTTP engine lifecycle tests.

#[path = "support/rest.rs"]
pub mod rest;
#[path = "support/rest_auth.rs"]
pub mod rest_auth;

#[path = "server_lifecycle/application_failure_handoff.rs"]
mod application_failure_handoff;
#[path = "server_lifecycle/companion_readiness.rs"]
mod companion_readiness;
#[path = "server_lifecycle/rest_callback.rs"]
mod rest_callback;
#[path = "server_lifecycle/start_stop_ordering.rs"]
mod start_stop_ordering;

use std::error::Error;
use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use plainbase_config::AuthMode;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{
    EngineFailureOwner, HttpServer, HttpServerControl, HttpStartError, ManagedHttpPolicy,
    RouteState,
};
use plainbase_lifecycle::{CleanupReport, ServerResources, StopLatch};
use tokio::io::DuplexStream;
use tokio::runtime::{Builder, Runtime};

use rest::{BoxError, NativeRestOptions, with_rest_services};

const HOST: &str = "127.0.0.1";
const ENTER: Duration = Duration::from_secs(5);
const RELEASE: Duration = Duration::from_secs(10);
const FINISH: Duration = Duration::from_secs(15);
const HELD: Duration = Duration::from_millis(200);
const HEALTH_OK: &str = "HTTP/1.1 200 OK\r\n";

struct Engine {
    server: Arc<HttpServer>,
    runtime: Runtime,
    latch: Arc<StopLatch>,
    report: CleanupReport,
}

impl Engine {
    fn new(
        state: RouteState,
        managed: Option<Arc<ManagedHttpPolicy>>,
        control: HttpServerControl,
    ) -> Result<Self, BoxError> {
        let owner = ServerResources::new();
        let latch = Arc::new(StopLatch::default());
        let server = Arc::new(HttpServer::new(
            state,
            EmbeddedFrontend::embedded(),
            managed,
            owner.failure_sink(),
            latch.clone(),
            control,
        )?);
        server.arm(|| {})?;
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        // The report shares the sink and can be read after the engine has joined.
        let report = owner.shutdown();
        Ok(Self {
            server,
            runtime,
            latch,
            report,
        })
    }

    fn start(&self, port: u16, owner: EngineFailureOwner) -> Result<SocketAddr, HttpStartError> {
        self.server
            .start(self.runtime.handle(), endpoint(port), HOST, owner)
    }

    fn start_with_test_wire(&self, owner: EngineFailureOwner) -> Result<DuplexStream, BoxError> {
        let (client, server) = tokio::io::duplex(4096);
        let mut connection = Some(server);
        self.server
            .start_with_test_acceptor(self.runtime.handle(), owner, move |_| {
                let connection = connection.take();
                async move {
                    match connection {
                        Some(wire) => Ok((wire, endpoint(8888), endpoint(8080))),
                        None => std::future::pending().await,
                    }
                }
            })?;
        Ok(client)
    }

    fn wait<T>(&self, operation: impl Future<Output = T>) -> Result<T, BoxError> {
        Ok(self
            .runtime
            .block_on(async { tokio::time::timeout(ENTER, operation).await })?)
    }
}

fn endpoint(port: u16) -> SocketAddr {
    (Ipv4Addr::LOCALHOST, port).into()
}

fn health_request(address: SocketAddr) -> String {
    format!("GET /healthz HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n")
}

fn with_ordinary_services(
    test: impl FnOnce(RouteState) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_rest_services(
        NativeRestOptions {
            auth_mode: AuthMode::Off,
            ..Default::default()
        },
        |parts| test(parts.seal()),
    )
}

fn caller<T: Send + 'static>(
    engine: &Engine,
    operation: impl FnOnce(&HttpServer) -> T + Send + 'static,
) -> io::Result<mpsc::Receiver<T>> {
    let (finished, result) = mpsc::channel();
    let server = engine.server.clone();
    let dispatch = tracing::dispatcher::get_default(Clone::clone);
    thread::Builder::new().spawn(move || {
        let outcome = tracing::dispatcher::with_default(&dispatch, || operation(&server));
        let _ = finished.send(outcome);
    })?;
    Ok(result)
}

fn assert_uncoupled(error: &dyn Error, message: &str) {
    assert_eq!(error.to_string(), message);
    assert!(error.source().is_none());
}
