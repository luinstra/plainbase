pub mod support;

use std::io::{self, Write};
use std::path::Path;
use std::pin::Pin;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::task::{Context, Poll};
use std::thread;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::repository::{AgentMode, StoreError};
use plainbase_domain::root::RootedPageId;
use plainbase_domain::search::{
    PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
    SearchResults,
};
use plainbase_http::mcp::MCP_PATH;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{EngineFailureOwner, HttpServer, HttpServerControl};
use plainbase_lifecycle::ServerResources;
use plainbase_testkit::IndexHarness;
use serde_json::Value;
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream, ReadBuf,
};
use tokio_util::sync::CancellationToken;

use support::rest::{BoxError, TestRouteOptions, test_route_context};

const DEADLINE: Duration = Duration::from_secs(5);

fn lint_fixture(deps: &Path, tokio: &Path, lint: &str, source: &str) -> io::Result<Output> {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut external = std::ffi::OsString::from("tokio=");
    external.push(tokio);
    let mut child = Command::new("clippy-driver")
        .env("CLIPPY_CONF_DIR", workspace)
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=metadata",
            "-o",
            "-",
        ])
        .arg("-L")
        .arg(deps)
        .arg("--extern")
        .arg(external)
        .args([lint, "--error-format=json", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(source.as_bytes())?;
    child.wait_with_output()
}

#[test]
fn blocking_pool_clippy_rejects_each_disallowed_method() -> Result<(), BoxError> {
    let fixtures = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/http-server/disallowed-methods.tsv"
    ));
    let cases: Vec<_> = fixtures
        .lines()
        .map(|line| line.split_once('\t').unwrap())
        .collect();
    assert_eq!(cases.len(), 7);

    let executable = std::env::current_exe()?;
    let deps = executable.parent().unwrap();
    let control_source = cases
        .iter()
        .enumerate()
        .map(|(index, (_, source))| format!("mod case_{index} {{ {source} }}\n"))
        .collect::<String>();
    let mut tokio = None;
    for entry in deps.read_dir()? {
        let path = entry?.path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("libtokio-") && name.ends_with(".rlib"))
        {
            continue;
        }
        // The target may contain artifacts for several feature sets. Resolve every callable
        // before attributing a compile failure to the policy.
        let control = lint_fixture(deps, &path, "-Aclippy::disallowed_methods", &control_source)?;
        if control.status.success() {
            tokio = Some(path);
            break;
        }
    }
    let tokio = tokio.expect("no built Tokio artifact resolves all fixture methods");

    for (name, source) in cases {
        let result = lint_fixture(deps, &tokio, "-Dclippy::disallowed_methods", source)?;
        let stderr = std::str::from_utf8(&result.stderr)?;
        let diagnostics: Vec<Value> = stderr
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        let errors: Vec<_> = diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic["level"] == "error"
                    && !diagnostic["spans"].as_array().unwrap().is_empty()
            })
            .collect();
        assert_eq!(result.status.code(), Some(1), "{name}: {stderr}");
        assert_eq!(errors.len(), 1, "{name}: {stderr}");
        assert_eq!(
            errors[0]["code"]["code"], "clippy::disallowed_methods",
            "{name}: {stderr}"
        );
    }
    Ok(())
}

struct HeldSearch {
    delegate: Arc<dyn SearchProvider>,
    entered: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl SearchProvider for HeldSearch {
    fn search(&self, query: &SearchQuery) -> Result<SearchResults, StoreError> {
        self.entered
            .send(())
            .map_err(|error| StoreError::caused_by("search entrant lost", error))?;
        self.release
            .lock()
            .map_err(|_| StoreError::new("search release lock poisoned"))?
            .recv_timeout(DEADLINE)
            .map_err(|error| StoreError::caused_by("search was not released", error))?;
        self.delegate.search(query)
    }

    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
        self.delegate.index(pages)
    }

    fn delete(&self, ids: &[RootedPageId]) -> Result<(), StoreError> {
        self.delegate.delete(ids)
    }

    fn rebuild(
        &self,
        pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        retired: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError> {
        self.delegate.rebuild(pages, retired)
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        self.delegate.indexed_state()
    }
}

struct ObservedConnection {
    wire: DuplexStream,
    mcp: CancellationToken,
    dropped: mpsc::Sender<(bool, CancellationToken)>,
}

impl Drop for ObservedConnection {
    fn drop(&mut self) {
        let _ = self
            .dropped
            .send((self.mcp.is_cancelled(), self.mcp.clone()));
    }
}

impl AsyncRead for ObservedConnection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.wire).poll_read(cx, buf)
    }
}

impl AsyncWrite for ObservedConnection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.wire).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.wire).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.wire).poll_shutdown(cx)
    }
}

#[test]
fn forced_close_joins_the_negotiated_mcp_connection_before_cancelling_the_service()
-> Result<(), BoxError> {
    let root = tempfile::tempdir()?;
    let index = IndexHarness::new(root.path())?;
    let bearer = index.api_tokens.mint("search", AgentMode::ReadOnly, None)?;
    let (entered, searching) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let state = test_route_context(
        &index,
        Arc::new(HeldSearch {
            delegate: index.search_provider.clone(),
            entered,
            release: Mutex::new(released),
        }),
        TestRouteOptions {
            enforced: true,
            ..Default::default()
        },
    )?
    .seal();
    // On one async worker an abort issued without joining leaves the transport alive until
    // the supervisor yields. The blocking search still runs independently on the blocking pool.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let owner = ServerResources::new();
    let server = HttpServer::new(
        state,
        EmbeddedFrontend::embedded(),
        None,
        owner.failure_sink(),
        Arc::default(),
        HttpServerControl {
            stop_grace: Duration::from_millis(100),
            ..Default::default()
        },
    )?;
    server.arm(|| {})?;
    let (client, wire) = tokio::io::duplex(4096);
    let (dropped, drop_observation) = mpsc::channel();
    let mut incoming = Some((wire, dropped));
    let peer = "127.0.0.1:8888".parse()?;
    let local = "127.0.0.1:8080".parse()?;
    server.start_with_test_acceptor(runtime.handle(), EngineFailureOwner::Stop, move |mcp| {
        let mcp = mcp.clone();
        let incoming = incoming.take();
        async move {
            match incoming {
                Some((wire, dropped)) => {
                    Ok((ObservedConnection { wire, mcp, dropped }, peer, local))
                }
                None => std::future::pending().await,
            }
        }
    })?;

    let mut client = BufReader::new(client);
    let body = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/http-server/negotiated-search.json"
    ));
    let request: Value = serde_json::from_str(body)?;
    assert!(request.is_object(), "one negotiated call");
    let headers = format!(
        "POST {MCP_PATH} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\n\
         Accept: application/json, text/event-stream\r\nContent-Type: application/json\r\n\
         MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nMcp-Name: search\r\n\
         Content-Length: {}\r\n\r\n",
        bearer.plaintext,
        body.len(),
    );
    runtime.block_on(async {
        tokio::time::timeout(DEADLINE, async {
            client.write_all(headers.as_bytes()).await?;
            client.write_all(body.as_bytes()).await
        })
        .await?
    })?;
    searching.recv_timeout(DEADLINE)?;
    assert_eq!(server.admission().admitted_count(), 1);

    thread::scope(|scope| -> Result<(), BoxError> {
        let stopped = scope.spawn(|| server.stop(&mut || {}));
        let (cancelled_at_drop, mcp) = drop_observation.recv_timeout(DEADLINE)?;
        assert!(
            !cancelled_at_drop,
            "MCP cancelled before the connection task dropped its transport"
        );
        let mut status_line = String::new();
        runtime.block_on(async {
            tokio::time::timeout(DEADLINE, mcp.cancelled()).await?;
            assert_eq!(
                tokio::time::timeout(DEADLINE, client.read_line(&mut status_line)).await??,
                0,
                "{status_line}"
            );
            Ok::<_, BoxError>(())
        })?;
        assert!(server.admission().is_forced());
        assert_eq!(server.admission().admitted_count(), 1);
        release.send(())?;
        stopped.join().unwrap()
    })?;
    assert_eq!(server.admission().admitted_count(), 0);
    assert!(owner.shutdown().is_clean());
    drop(server);
    drop(runtime);
    index.close()
}
