//! Managed HTTP admission refuses invalid requests before they reach application services.

use std::fs::{self, File};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use plainbase_config::AuthMode;
use plainbase_domain::{compat, search::SearchProvider};
use plainbase_fs::close_file;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{
    EngineFailureOwner, HttpServer, HttpServerControl, ManagedHttpPolicy, RouteState,
};
use plainbase_lifecycle::ServerResources;
use tokio::runtime::Runtime;

pub mod support;

use support::raw_http::desktop_http;
use support::rest::{BoxError, RestHarness, TestRouteOptions};
use support::rest_auth::primitive_content;
use support::rest_multiroot::finish_rest_fixture;

const UPLOAD_PATH: &str =
    "/api/v1/pages/01900000-0000-7000-8000-000000005001/assets?filename=upload.png";
const HOST: &str = "127.0.0.1";
const RESCAN: &str = "/api/v1/admin/rescan";
const WITHHELD: &str = "Content-Length: 1000";
const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/managed_admission/readme.md"
));

#[test]
fn managed_refusal_precedes_collaborators_body_entry_and_all_index_or_filesystem_effects()
-> Result<(), BoxError> {
    with_rest_state(|root, harness, state, runtime| {
        let policy = Arc::new(ManagedHttpPolicy::new("test-instance".into()));
        let body_entries = Arc::new(AtomicUsize::new(0));
        let control = HttpServerControl {
            body_entry_observer: Some(Arc::new({
                let body_entries = body_entries.clone();
                move || {
                    body_entries.fetch_add(1, Ordering::SeqCst);
                }
            })),
            ..HttpServerControl::default()
        };
        with_server(runtime, state.clone(), None, Default::default(), |other| {
            with_server(runtime, state, Some(policy.clone()), control, |address| {
                let port = address.port();
                assert!(desktop_http(port, "GET", "/healthz", None, b"", false)?.contains("421"));
                let origin = policy.bind(&address.ip().to_string(), i32::from(port))?;
                let snapshot = harness.index.builder.current();
                let checkpoints = harness.index.checkpoints.load();
                let search = harness.search_provider().indexed_state()?;
                let readme = root.join("readme.md");
                let upload = root.join("upload.png");
                let original = fs::read(&readme)?;
                assert_refusals(address, other, &origin)?;
                assert_eq!(body_entries.load(Ordering::SeqCst), 0);
                assert!(Arc::ptr_eq(&harness.index.builder.current(), &snapshot));
                assert_eq!(harness.index.checkpoints.load(), checkpoints);
                assert_eq!(harness.search_provider().indexed_state()?, search);
                assert_eq!(fs::read(&readme)?, original);
                assert!(!upload.exists());

                // The actual bound Origin lets the same upload reach the handler and disk.
                let bytes: [u8; 3] = serde_json::from_str(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/managed_admission/upload.json"
                )))?;
                let headers = [
                    format!("Host: {address}"),
                    format!("Origin: {origin}"),
                    format!("Content-Length: {}", bytes.len()),
                ];
                assert!(
                    desktop_http(
                        port,
                        "POST",
                        UPLOAD_PATH,
                        Some(&headers.each_ref().map(String::as_str)),
                        &bytes,
                        false,
                    )?
                    .contains("201 Created")
                );
                assert_eq!(body_entries.load(Ordering::SeqCst), 1);
                assert_eq!(fs::read(&upload)?, bytes);
                Ok(())
            })
        })
    })
}

fn assert_refusals(address: SocketAddr, other: SocketAddr, origin: &str) -> Result<(), BoxError> {
    let port = address.port();
    let host = format!("Host: {address}");
    let allowed_origin = format!("Origin: {origin}");
    let other_origin = format!("Origin: http://{other}");
    let combined_origin = format!("Origin: {origin}, {origin}");
    let unsafe_origins: [&[&str]; 5] = [
        &[],
        &["Origin: null"],
        &[&other_origin],
        &[&allowed_origin, &allowed_origin],
        &[&combined_origin],
    ];
    for route in [RESCAN, "/api/v1/admin/reindex", UPLOAD_PATH] {
        let hostile = ["Host: hostile.invalid", WITHHELD];
        assert!(desktop_http(port, "POST", route, Some(&hostile), b"", false)?.contains("421"));
        for origins in unsafe_origins {
            let mut headers = vec![host.as_str(), WITHHELD];
            headers.extend(origins);
            let response = desktop_http(port, "POST", route, Some(&headers), b"", false)?;
            let status = response.split("\r\n").next().unwrap_or_default();
            assert!(status.contains("403"), "{route} with {origins:?}: {status}");
        }
    }

    let trailing_dot = format!("Host: {HOST}.:{port}");
    let localhost = format!("Host: localhost:{port}");
    let unsafe_hosts: [(&str, &[&str]); 4] = [
        ("trailing dot", &[&trailing_dot]),
        ("missing port", &["Host: 127.0.0.1"]),
        ("localhost", &[&localhost]),
        ("duplicate", &[&host, &host]),
    ];
    for (label, hosts) in unsafe_hosts {
        let mut headers = hosts.to_vec();
        headers.extend([allowed_origin.as_str(), WITHHELD]);
        let response = desktop_http(port, "POST", RESCAN, Some(&headers), b"", false)?;
        let line = response.split("\r\n").next().unwrap_or_default();
        let status = line.split(' ').nth(1).ok_or("missing status")?;
        assert!(matches!(status, "421" | "400"), "{label}: {line}");
    }

    // The complete envelope must arrive even while the client withholds the entire body.
    for (authority, status, code) in [
        ("Host: hostile.invalid", "421", "managed_host_refused"),
        (host.as_str(), "403", "cross_origin"),
    ] {
        let headers = [authority, WITHHELD];
        let refusal = desktop_http(port, "POST", RESCAN, Some(&headers), b"", true)?;
        let (head, body) = refusal
            .split_once("\r\n\r\n")
            .ok_or("missing response head")?;
        assert!(
            head.split("\r\n")
                .next()
                .unwrap_or_default()
                .contains(status)
        );
        assert!(compat::lowercase(head).contains("content-type: application/json"));
        assert_eq!(
            primitive_content(body.as_bytes(), &["error"], "code")?,
            code
        );
        assert!(!compat::is_blank(&primitive_content(
            body.as_bytes(),
            &["error"],
            "message"
        )?));
    }
    Ok(())
}

#[test]
fn normal_assembly_preserves_host_origin_and_mcp_behavior_and_has_no_managed_instance_header()
-> Result<(), BoxError> {
    with_rest_state(|_, _, state, runtime| {
        with_server(runtime, state, None, Default::default(), |address| {
            let port = address.port();
            let headers = ["Host: arbitrary.invalid"];
            let health = desktop_http(port, "GET", "/healthz", Some(&headers), b"", false)?;
            assert!(health.contains("200 OK"));
            assert!(
                !compat::lowercase(&health)
                    .contains(&compat::lowercase(ManagedHttpPolicy::INSTANCE_HEADER))
            );
            assert!(
                desktop_http(port, "POST", RESCAN, Some(&headers), b"", false)?.contains("200 OK")
            );
            assert!(desktop_http(port, "GET", "/api/v1/mcp", None, b"", false)?.contains("401"));
            Ok(())
        })
    })
}

mod rust_only {
    use std::sync::mpsc;
    use std::time::Duration;

    use plainbase_http::{Blocking, HttpAdmission};

    use super::*;

    #[test]
    fn managed_refusals_complete_while_the_only_blocking_worker_is_held() -> Result<(), BoxError> {
        with_rest_state(|_, _, state, runtime| {
            let policy = Arc::new(ManagedHttpPolicy::new("test-instance".into()));
            with_server(runtime, state.clone(), None, Default::default(), |other| {
                with_server(
                    runtime,
                    state,
                    Some(policy.clone()),
                    Default::default(),
                    |address| {
                        let origin =
                            policy.bind(&address.ip().to_string(), i32::from(address.port()))?;
                        let admission = Arc::new(HttpAdmission::new());
                        let _ = admission.arm()?;
                        let ticket = admission.try_admit().map_err(|refusal| refusal.message())?;
                        let (entered, entry) = mpsc::channel();
                        let (release, released) = mpsc::channel();
                        let held = runtime.spawn(async move {
                            Blocking::new(())
                                .run(&ticket, move |_| -> Result<(), BoxError> {
                                    entered.send(())?;
                                    released.recv()?;
                                    Ok(())
                                })
                                .await
                        });
                        entry.recv_timeout(Duration::from_secs(5))?;
                        let refusals = assert_refusals(address, other, &origin);
                        release.send(())?;
                        runtime.block_on(held)???;
                        refusals
                    },
                )
            })
        })
    }
}

fn with_rest_state(
    test: impl FnOnce(&std::path::Path, &RestHarness, RouteState, &Runtime) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().canonicalize()?;
    let mut file = File::create(root.join("readme.md"))?;
    file.write_all(README.as_bytes()).and(close_file(file))?;
    let (harness, parts) = RestHarness::new(
        &root,
        |_| Ok(()),
        TestRouteOptions {
            auth_mode: AuthMode::Off,
            ..TestRouteOptions::default()
        },
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(1)
            .enable_all()
            .build()?;
        test(&root, &harness, parts.seal(), &runtime)
    }));
    finish_rest_fixture(outcome, [harness.close()])
}

fn with_server(
    runtime: &Runtime,
    state: RouteState,
    managed: Option<Arc<ManagedHttpPolicy>>,
    control: HttpServerControl,
    test: impl FnOnce(SocketAddr) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let resources = ServerResources::new();
    let server = HttpServer::new(
        state,
        EmbeddedFrontend::embedded(),
        managed,
        resources.failure_sink(),
        Arc::default(),
        control,
    )?;
    server.arm(|| {})?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let address = server.start(
            runtime.handle(),
            (Ipv4Addr::LOCALHOST, 0).into(),
            HOST,
            EngineFailureOwner::Stop,
        )?;
        test(address)
    }));
    finish_rest_fixture(outcome, [server.stop(&mut || {})])
}
