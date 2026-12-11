//! Malformed targets must be refused at the boundary, unknown API paths must stay in the
//! API envelope, and bare mounts should tell callers what form is expected.

use std::error::Error;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::pin::Pin;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use http::{Method, StatusCode, Uri, header};
use hyper::body::{Body as HttpBody, Frame};
use plainbase_config::AuthMode;
use plainbase_domain::compat;
use plainbase_http::routes::{
    AuthRequestError, EmbeddedFrontend, RequestBodyError, read_body_capped, take_media_range,
};
use plainbase_http::{EngineFailureOwner, HttpServer, RouteParts, http_runtime};
use plainbase_lifecycle::ServerResources;
use serde_json::{Map, Value};
use tower::ServiceExt;
use tracing::Level;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use read_assertions::{body_as_text, primitive_content};
use support::LogCapture;
use support::rest::{BoxError, RestHarness, TestRouteOptions, rest_client, rest_test};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

const MALFORMED_TARGETS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/rest-error-contract/malformed-targets.txt"
));
const UNKNOWN_GET_TARGETS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/rest-error-contract/unknown-get-targets.txt"
));
const BARE_MOUNTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/rest-error-contract/bare-mounts.tsv"
));
const REQUEST_BODIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/rest-error-contract/request-bodies.json"
));
const BOOM_PROBE: &str = "/__boom-probe";
const BOOM: &str = "a genuine fault";

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

async fn request(router: &Router, method: Method, path: &str) -> Result<Response, BoxError> {
    Ok(router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())?,
        )
        .await?)
}

async fn error_body(response: Response) -> Result<(String, String), BoxError> {
    let mut content_type = response.headers()[header::CONTENT_TYPE].to_str()?;
    let media = take_media_range(&mut content_type, |_, _| {});
    let (kind, subtype) = media.split_once('/').ok_or("expected a media type")?;
    assert!(
        content_type.is_empty()
            && compat::trim(kind).eq_ignore_ascii_case("application")
            && compat::trim(subtype).eq_ignore_ascii_case("json"),
        "expected an application/json error, got {:?}",
        response.headers()[header::CONTENT_TYPE]
    );
    let mut envelope: Map<String, Value> = serde_json::from_str(&body_as_text(response).await?)?;
    let Some(Value::Object(error)) = envelope.remove("error") else {
        return Err("expected an error object".into());
    };
    Ok((
        primitive_content(&error["code"]).into_owned(),
        primitive_content(&error["message"]).into_owned(),
    ))
}

fn request_bodies() -> [&'static str; 5] {
    serde_json::from_str(REQUEST_BODIES).expect("five request body cases")
}

fn malformed_session_cookie(method: Method, path: &str) -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions {
            enforced: true,
            ..TestRouteOptions::default()
        },
        rest_module_client,
        async |router, _| {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "localhost")
                .header(header::COOKIE, "pb_session=%zz")
                .body(Body::empty())?;
            let response = router.oneshot(request).await?;
            let status = response.status();
            let (code, message) = error_body(response).await?;
            assert_eq!(
                (status, code.as_str(), message.as_str()),
                (
                    StatusCode::BAD_REQUEST,
                    "invalid_query",
                    "query string contains malformed percent-encoding",
                )
            );
            Ok(())
        },
    )
}

#[test]
fn malformed_session_cookie_on_tree_answers_invalid_query() -> Result<(), BoxError> {
    malformed_session_cookie(Method::GET, "/api/v1/tree")
}

#[test]
fn malformed_session_cookie_on_logout_answers_invalid_query() -> Result<(), BoxError> {
    malformed_session_cookie(Method::POST, "/api/v1/logout")
}

#[test]
fn public_tree_ignores_a_malformed_session_cookie() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions {
            public: true,
            auth_mode: AuthMode::Off,
            ..TestRouteOptions::default()
        },
        rest_module_client,
        async |router, _| {
            let request = Request::get("/api/v1/tree")
                .header(header::HOST, "localhost")
                .header(header::COOKIE, "pb_session=%zz")
                .body(Body::empty())?;
            let response = router.oneshot(request).await?;
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "{}",
                body_as_text(response).await?
            );
            Ok(())
        },
    )
}

struct FailedRequestStream {
    prefix: Option<Bytes>,
    failure: Option<io::Error>,
    prefix_consumed: Option<Arc<AtomicBool>>,
}

impl HttpBody for FailedRequestStream {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        if let Some(prefix) = self.prefix.take() {
            return Poll::Ready(Some(Ok(Frame::data(prefix))));
        }
        let failure = self.failure.take().map(|error| {
            // The next poll happens after the real capped reader consumes the prefix.
            if let Some(consumed) = &self.prefix_consumed {
                consumed.store(true, Ordering::Relaxed);
            }
            Err(error)
        });
        Poll::Ready(failure)
    }
}

async fn failed_body_stream(partial: bool) -> Result<(), BoxError> {
    let [prefix, clean, ..] = request_bodies();
    let failure = "controlled failed request stream";
    let prefix_consumed = Arc::new(AtomicBool::new(false));
    let mut body = Body::new(FailedRequestStream {
        prefix: partial.then(|| Bytes::from_static(prefix.as_bytes())),
        failure: Some(io::Error::other(failure)),
        prefix_consumed: partial.then(|| Arc::clone(&prefix_consumed)),
    });
    let mut downstream_writes = 0;
    let propagated = read_body_capped(&mut body, 64, None)
        .await
        .inspect(|_| downstream_writes += 1)
        .unwrap_err();
    let RequestBodyError::Read(propagated) = propagated else {
        panic!("expected the stream failure, got {propagated}");
    };
    assert_eq!(propagated.to_string(), failure);
    assert!(
        std::iter::successors(propagated.source(), |&error| error.source()).any(|error| {
            error
                .downcast_ref::<io::Error>()
                .is_some_and(|cause| cause.to_string() == failure)
        })
    );
    assert_eq!(downstream_writes, 0);
    assert_eq!(prefix_consumed.load(Ordering::Relaxed), partial);
    let clean = read_body_capped(&mut Body::from(clean), 5, None).await?;
    assert_eq!(
        clean.as_deref().map(compat::decode_to_string).as_deref(),
        Some("clean")
    );
    Ok(())
}

#[tokio::test]
async fn failed_body_stream_propagates_failure_without_declared_length_partial_false()
-> Result<(), BoxError> {
    failed_body_stream(false).await
}

#[tokio::test]
async fn failed_body_stream_propagates_failure_without_declared_length_partial_true()
-> Result<(), BoxError> {
    failed_body_stream(true).await
}

#[test]
fn a_malformed_percent_escape_answers_400_invalid_path_in_the_envelope_never_a_500()
-> Result<(), BoxError> {
    let (harness, parts) = RestHarness::new(demo_docs(), |_| Ok(()), TestRouteOptions::default())?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let runtime = http_runtime()?;
        let resources = ServerResources::new();
        let server = HttpServer::new(
            parts.seal(),
            EmbeddedFrontend::embedded(),
            None,
            resources.failure_sink(),
            Arc::default(),
            Default::default(),
        )?;
        server.arm(|| {})?;
        let address = server.start(
            runtime.handle(),
            "127.0.0.1:0".parse()?,
            "127.0.0.1",
            EngineFailureOwner::Join,
        )?;
        let requests = catch_unwind(AssertUnwindSafe(|| {
            assert_eq!(MALFORMED_TARGETS.lines().count(), 3);
            for target in MALFORMED_TARGETS.lines() {
                // Deliver the invalid escapes to the production engine without a client URL builder.
                let timeout = Duration::from_secs(5);
                let mut socket = TcpStream::connect_timeout(&address, timeout)?;
                socket.set_read_timeout(Some(timeout))?;
                socket.set_write_timeout(Some(timeout))?;
                write!(
                    socket,
                    "GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
                )?;
                let mut bytes = Vec::new();
                socket.read_to_end(&mut bytes)?;
                let response = compat::decode_to_string(&bytes);
                assert!(
                    compat::lines(&response)
                        .next()
                        .unwrap_or_default()
                        .contains(" 400 "),
                    "{target}: {response}"
                );
                assert!(
                    response.contains(r#""code":"invalid_path""#),
                    "{target}: {response}"
                );
                assert!(!response.contains("internal_error"), "{target}: {response}");
            }
            Ok(())
        }));
        finish_rest_fixture(requests, [server.stop(&mut || {})])
    }));
    finish_rest_fixture(outcome, [harness.close()])
}

#[test]
fn unknown_api_paths_answer_404_not_found_in_the_envelope_never_200_the_spa_shell()
-> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |router, _| {
            assert_eq!(UNKNOWN_GET_TARGETS.lines().count(), 3);
            for path in UNKNOWN_GET_TARGETS.lines() {
                let response = request(&router, Method::GET, path).await?;
                assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
                assert_eq!(error_body(response).await?.0, "not_found", "{path}");
            }
            // The API fallback applies to non-GET methods as well.
            let head = request(&router, Method::HEAD, "/api/v1/page/anything").await?;
            assert_eq!(head.status(), StatusCode::NOT_FOUND);
            Ok(())
        },
    )
}

async fn boom_probe() -> StatusCode {
    panic!("{BOOM}");
}

fn mount_boom_probe(parts: RouteParts) -> Result<Router, BoxError> {
    let probe = Router::new().route(BOOM_PROBE, get(boom_probe));
    rest_client(rest_module_client(parts)?.merge(probe))
}

#[test]
fn a_thrown_cancellation_exception_is_classified_by_the_frozen_envelope_catch_all()
-> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions::default(),
        mount_boom_probe,
        async |router, _| {
            // A dropped future has no response to render. An unwinding handler still must be contained.
            let response = request(&router, Method::GET, BOOM_PROBE).await?;
            assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
            let body = body_as_text(response).await?;
            assert!(body.contains(r#""code":"internal_error""#));
            assert!(!body.contains(BOOM));
            let diagnostic = body.to_ascii_lowercase();
            assert!(!diagnostic.contains("stack trace") && !diagnostic.contains("backtrace"));
            Ok(())
        },
    )
}

#[test]
fn a_cancelled_call_logs_no_operator_error_while_a_genuine_failure_still_does()
-> Result<(), BoxError> {
    let capture = LogCapture::new(Level::ERROR, None);
    tracing::subscriber::with_default(capture.clone(), || {
        rest_test(
            demo_docs(),
            |_| Ok(()),
            TestRouteOptions::default(),
            mount_boom_probe,
            async |router, _| {
                request(&router, Method::GET, BOOM_PROBE).await?;
                // A positive observation also proves the subscriber is attached to the request.
                assert!(
                    capture
                        .events()
                        .iter()
                        .any(|event| { event.message == "unhandled error serving /__boom-probe" })
                );
                Ok(())
            },
        )
    })
}

fn body_probe(
    body: &'static str,
    limit: i64,
    declared: Option<i64>,
    after_read: impl FnOnce(Option<Vec<u8>>) -> Response + Clone + Send + Sync + 'static,
) -> MethodRouter {
    post(move |uri: Uri| async move {
        match read_body_capped(&mut Body::from(body), limit, declared).await {
            Ok(body) => after_read(body),
            Err(error) => AuthRequestError::from(error).respond(&Method::POST, &uri),
        }
    })
}

#[test]
fn a_locally_detected_short_body_answers_400_without_invoking_downstream_work()
-> Result<(), BoxError> {
    let downstream_calls = Arc::new(AtomicUsize::new(0));
    let capture = LogCapture::new(Level::ERROR, None);
    tracing::subscriber::with_default(capture.clone(), || {
        rest_test(
            demo_docs(),
            |_| Ok(()),
            TestRouteOptions::default(),
            |parts| {
                let calls = Arc::clone(&downstream_calls);
                let [_, _, short, exact, capped] = request_bodies();
                let probes = Router::new()
                    .route(
                        "/__short-body-probe",
                        body_probe(short, 64, Some(10), move |_| {
                            calls.fetch_add(1, Ordering::Relaxed);
                            StatusCode::OK.into_response()
                        }),
                    )
                    .route(
                        "/__exact-body-probe",
                        body_probe(exact, 64, Some(5), |body| {
                            compat::decode_to_string(&body.expect("exact body")).into_response()
                        }),
                    )
                    .route(
                        "/__capped-body-probe",
                        body_probe(capped, 4, None, |body| {
                            body.map_or_else(|| "capped".to_owned(), |body| body.len().to_string())
                                .into_response()
                        }),
                    );
                rest_client(rest_module_client(parts)?.merge(probes))
            },
            async |router, _| {
                let short = request(&router, Method::POST, "/__short-body-probe").await?;
                assert_eq!(short.status(), StatusCode::BAD_REQUEST);
                let (code, message) = error_body(short).await?;
                assert_eq!(code, "invalid_request_body");
                assert_eq!(
                    message,
                    "Request body is shorter than declared Content-Length"
                );
                assert_eq!(downstream_calls.load(Ordering::Relaxed), 0);
                assert!(
                    !capture
                        .events()
                        .iter()
                        .any(|event| event.message.contains("/__short-body-probe"))
                );

                let exact = request(&router, Method::POST, "/__exact-body-probe").await?;
                assert_eq!(exact.status(), StatusCode::OK);
                assert_eq!(body_as_text(exact).await?, "exact");

                let capped = request(&router, Method::POST, "/__capped-body-probe").await?;
                assert_eq!(capped.status(), StatusCode::OK);
                assert_eq!(body_as_text(capped).await?, "capped");
                Ok(())
            },
        )
    })
}

#[test]
fn a_bare_path_mount_point_answers_a_clean_400_naming_the_expected_form_not_the_uri()
-> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |router, _| {
            assert_eq!(BARE_MOUNTS.lines().count(), 4);
            for row in BARE_MOUNTS.lines() {
                let (path, expected_message) = row.split_once('\t').expect("path and message");
                let response = request(&router, Method::GET, path).await?;
                assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{path}");
                let (code, message) = error_body(response).await?;
                assert_eq!(code, "invalid_path", "{path}");
                // Quoting the bare mount would imply that the client supplied a candidate path.
                assert_eq!(message, expected_message, "{path}");
                assert!(!message.contains(&format!("'{path}'")), "{path}");
            }
            Ok(())
        },
    )
}
