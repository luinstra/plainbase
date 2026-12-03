use std::{error::Error, sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::Request,
    response::Response,
    routing::{get, put},
};
use http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use hyper::server::conn::http1;
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::{
    compat::{Clock, SystemClock},
    history::HistoryProviders,
    principal::Principal,
    repository::{UserRepository, UserRow},
    root::{RootStoreEntry, RootStores},
    service::{
        CitationFactory, LoginService, PageService, PolicyService, ProposalAuthorLabeler,
        ProposalService, SaveRequest, SearchService, SessionService, SetupService,
        SetupServicePorts, UuidV7ProposalIdProvider,
    },
    theming::{BundledThemeStylesheets, ThemeBuiltins},
};
use plainbase_guard::{
    GuardedAdminFacade, GuardedAdminFacadePorts, IndexProposalBaseReader, ObservedIndexRuntime,
    ServingRuntime,
};
use plainbase_http::{
    Admitted, AuthServices, HttpAdmission, HttpReadDeadline, OriginRequest, READ_TIMEOUT,
    RouteState, SESSION_COOKIE_NAME, apply_layers, build_guarded_application,
    routes::{AmbiguityRemedy, guarded_failure, mutating_principal_or_refuse},
    security_assembly, transport_settings,
};
use plainbase_security::{
    ApiTokenMinter, Argon2PasswordHasher, ProxyCsrf, SessionTokenMinter, SetupTokenMinter,
    TokenHasher, dummy_password_hash,
};
use plainbase_testkit::{IndexHarness, write_page};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tower::Service;

type TestError = Box<dyn Error + Send + Sync>;

#[tokio::test]
async fn builtin_cookie_mutation_without_csrf_is_forbidden() -> Result<(), TestError> {
    assert_put_refusal(true, 403, "csrf_failed", "Missing or invalid X-CSRF-Token").await
}

#[tokio::test]
async fn builtin_anonymous_mutation_passes_csrf_to_facade_unauthorized() -> Result<(), TestError> {
    assert_put_refusal(false, 401, "unauthorized", "Authentication required").await
}

#[tokio::test]
async fn cookie_mutation_without_csrf_is_refused_then_the_connection_serves_again_fixed()
-> Result<(), TestError> {
    assert_wire_refusal("Content-Length: 131072\r\n\r\n", b"").await
}

#[tokio::test]
async fn cookie_mutation_without_csrf_is_refused_then_the_connection_serves_again_chunked()
-> Result<(), TestError> {
    assert_wire_refusal(
        "Transfer-Encoding: chunked\r\n\r\n20000\r\n",
        b"\r\n0\r\n\r\n",
    )
    .await
}

/// The production mutation gate refuses before the body is read. The refusal reaches the wire
/// while the body is withheld, and the same socket then answers a second request.
async fn assert_wire_refusal(framing: &str, trailer: &[u8]) -> Result<(), TestError> {
    let root = tempfile::tempdir()?;
    write_page(root.path(), "doc.md", "# Doc\n")?;
    let harness = IndexHarness::new(root.path())?;
    harness.builder.rebuild()?;
    let (state, session) = builtin_state(&harness, root.path())?;
    let now = SystemClock.now();
    harness.user_repository.insert(UserRow {
        id: "fixture-user".into(),
        username: "editor".into(),
        password_hash: "unused by session authentication".into(),
        display_name: None,
        disabled: false,
        created_at: now,
        updated_at: now,
    })?;
    let cookie = format!(
        "{SESSION_COOKIE_NAME}={}",
        session.create("fixture-user")?.plaintext
    );

    let state = Arc::new(state);
    let gate = Arc::clone(&state);
    let routes = Router::new()
        .route(
            "/mutate",
            put(move |request: Request| async move {
                let admitted = request
                    .extensions()
                    .get::<Admitted>()
                    .cloned()
                    .expect("admission wraps every route");
                let (method, uri, headers) = (
                    request.method().clone(),
                    request.uri().clone(),
                    request.headers().clone(),
                );
                gate.blocking()
                    .run(&admitted, move |services| {
                        let request = OriginRequest {
                            headers: &headers,
                            socket_peer: "127.0.0.1",
                            request_host: "plainbase",
                            request_port: 80,
                            trusted_proxy_cidrs: &[],
                        };
                        mutating_principal_or_refuse(services, &request)
                            .expect_err("a cookie mutation without its token must be refused")
                            .respond(&method, &uri)
                    })
                    .await
                    .expect("the gate hop completes")
            }),
        )
        .route("/probe", get(|| async { StatusCode::OK }));
    let admission = Arc::new(HttpAdmission::new());
    assert!(admission.arm()?);
    let service = apply_layers(routes, None, admission, None, READ_TIMEOUT);
    let (client, server) = tokio::io::duplex(4096);
    let deadline = HttpReadDeadline::default();
    tokio::spawn(async move {
        let builder = http1::Builder::new();
        let connection = plainbase_http::serve_http1(
            &builder,
            server,
            |mut request: http::Request<hyper::body::Incoming>| {
                request.extensions_mut().insert(deadline.clone());
                service.clone().call(request.map(Body::new))
            },
        );
        let _ = connection.await;
    });
    let mut wire = BufReader::new(client);

    tokio::time::timeout(Duration::from_secs(10), async {
        let head = format!("PUT /mutate HTTP/1.1\r\nHost: plainbase\r\nCookie: {cookie}\r\n{framing}");
        wire.write_all(head.as_bytes()).await?;
        let (status, body) = read_response(&mut wire).await?;
        assert_eq!(status, 403);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body)?,
            serde_json::json!({"error": {"code": "csrf_failed", "message": "Missing or invalid X-CSRF-Token"}}),
        );
        wire.write_all(&vec![b'x'; 128 * 1024]).await?;
        wire.write_all(trailer).await?;
        wire.write_all(b"GET /probe HTTP/1.1\r\nHost: plainbase\r\n\r\n")
            .await?;
        assert_eq!(read_response(&mut wire).await?.0, 200);
        Ok::<(), TestError>(())
    })
    .await??;
    drop((state, session));
    harness.close()
}

async fn read_line(wire: &mut BufReader<DuplexStream>, line: &mut String) -> Result<(), TestError> {
    if wire.read_line(line).await? == 0 {
        return Err("connection closed before the response was complete".into());
    }
    Ok(())
}

async fn read_response(wire: &mut BufReader<DuplexStream>) -> Result<(u16, Vec<u8>), TestError> {
    let mut line = String::new();
    read_line(wire, &mut line).await?;
    let status = line
        .split_ascii_whitespace()
        .nth(1)
        .expect("status code")
        .parse()?;
    let mut length = 0;
    loop {
        line.clear();
        read_line(wire, &mut line).await?;
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse()?;
        }
    }
    let mut body = vec![0; length];
    wire.read_exact(&mut body).await?;
    Ok((status, body))
}

async fn assert_put_refusal(
    with_cookie: bool,
    status: u16,
    code: &str,
    message: &str,
) -> Result<(), TestError> {
    let root = tempfile::tempdir()?;
    let markdown = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/route-support/edit.md"
    ));
    assert_eq!(markdown.lines().count(), 1);
    write_page(root.path(), "doc.md", markdown)?;
    let harness = IndexHarness::new(root.path())?;
    harness.builder.rebuild()?;
    let snapshot = harness.builder.current();
    let [page] = snapshot.pages() else {
        panic!("expected one indexed fixture page");
    };
    let id = page.id;
    let (state, session) = builtin_state(&harness, root.path())?;
    assert!(state.inputs().builtin_auth_enabled());
    let mut headers = HeaderMap::new();
    if with_cookie {
        let now = SystemClock.now();
        harness.user_repository.insert(UserRow {
            id: "fixture-user".into(),
            username: "editor".into(),
            password_hash: "unused by session authentication".into(),
            display_name: None,
            disabled: false,
            created_at: now,
            updated_at: now,
        })?;
        let session = session.create("fixture-user")?;
        headers.insert(
            header::COOKIE,
            HeaderValue::try_from(format!("{SESSION_COOKIE_NAME}={}", session.plaintext))?,
        );
    }

    let uri: Uri = format!("/api/v1/pages/{}", id.value()).parse()?;
    let admission = Arc::new(HttpAdmission::new());
    assert!(admission.arm()?);
    let ticket = admission.try_admit().expect("the fixture armed admission");
    let response = state
        .blocking()
        .run(&ticket, move |services| -> Response {
            let request = OriginRequest {
                headers: &headers,
                socket_peer: "127.0.0.1",
                request_host: "localhost",
                request_port: 80,
                trusted_proxy_cidrs: &[],
            };
            let result = mutating_principal_or_refuse(services, &request);
            if with_cookie {
                return result
                    .expect_err("an authenticated cookie must be refused before save")
                    .respond(&Method::PUT, &uri);
            }
            let principal = result.expect("an anonymous request must pass CSRF");
            assert_eq!(principal, Principal::Anonymous);
            let save = SaveRequest::new(
                id,
                CitationFactory.content_hash(markdown.as_bytes()),
                markdown.as_bytes().to_vec(),
                None,
            );
            let error = services.mutate().save(&principal, save).unwrap_err();
            guarded_failure(&Method::PUT, &uri, AmbiguityRemedy::QueryPin, error)
        })
        .await?;
    assert_eq!(response.status(), status);
    let body = to_bytes(response.into_body(), 1024).await?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body)?,
        serde_json::json!({"error": {"code": code, "message": message}}),
    );
    drop((state, session));
    harness.close()
}

fn builtin_state(
    harness: &IndexHarness,
    content: &std::path::Path,
) -> Result<(RouteState, Arc<SessionService>), TestError> {
    let mut config = PlainbaseConfig::new(
        content.to_owned(),
        harness.data_dir().to_owned(),
        PlainbaseConfig::DEFAULT_HOST.into(),
        PlainbaseConfig::DEFAULT_PORT,
    );
    config.auth.mode = AuthMode::Builtin;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let token_hasher = Arc::new(TokenHasher);
    let tokens = Arc::new(plainbase_domain::service::ApiTokenService::new(
        Arc::new(ApiTokenMinter::default()),
        token_hasher.clone(),
        harness.api_token_repository.clone(),
        clock.clone(),
    ));
    let session = Arc::new(SessionService::new(
        Arc::new(SessionTokenMinter::default()),
        token_hasher.clone(),
        harness.session_repository.clone(),
        clock.clone(),
    ));
    let password_hasher = Arc::new(Argon2PasswordHasher::default());
    let setup = Arc::new(SetupService::new(SetupServicePorts {
        minter: Arc::new(SetupTokenMinter::default()),
        hasher: token_hasher,
        setup_tokens: harness.setup_token_repository.clone(),
        users: harness.user_repository.clone(),
        sessions: session.clone(),
        password_hasher: password_hasher.clone(),
        id_provider: harness.identity_provider.clone(),
        transactions: harness.transaction_runner.clone(),
        clock: clock.clone(),
    }));
    let login = Arc::new(LoginService::new(
        harness.user_repository.clone(),
        password_hasher.clone(),
        session.clone(),
        harness.transaction_runner.clone(),
        dummy_password_hash(password_hasher.as_ref())?,
    ));
    let policy = Arc::new(PolicyService::new(
        harness.role_repository.clone(),
        harness.api_token_repository.clone(),
        harness.audit_repository.clone(),
        harness.identity_provider.clone(),
        clock.clone(),
        true,
        |_| true,
    ));
    let admin = Arc::new(GuardedAdminFacade::new(GuardedAdminFacadePorts {
        policy: policy.clone(),
        users: harness.user_repository.clone(),
        roles: harness.role_repository.clone(),
        setup: setup.clone(),
        sessions: session.clone(),
        password_hasher,
        id_provider: harness.identity_provider.clone(),
        transactions: harness.transaction_runner.clone(),
        clock: clock.clone(),
        tokens: tokens.clone(),
        audit: harness.audit_repository.clone(),
    }));
    let security = security_assembly(
        &config,
        policy,
        tokens,
        AuthServices {
            session: session.clone(),
            login,
            setup,
            admin,
            rate_limiter: Arc::default(),
        },
        ProxyCsrf::new(vec![0; 32])?,
    );

    let stores = RootStores::new(
        harness
            .actual_sources()
            .iter()
            .map(|source| {
                (
                    source.root.name.clone(),
                    RootStoreEntry {
                        store: source.store.clone(),
                        manifests: source.manifests.clone(),
                    },
                )
            })
            .collect(),
    );
    let histories = HistoryProviders::new(
        harness
            .actual_sources()
            .iter()
            .map(|source| (source.root.name.clone(), source.history.clone()))
            .collect(),
    );
    let builder = harness.builder.clone();
    let resolver = harness.resolver.clone();
    let availability = harness.availability.clone();
    let eligibility = harness.resolver.clone();
    let proposals = ProposalService::new(
        harness.proposal_repository.clone(),
        CitationFactory,
        Arc::new(IndexProposalBaseReader::new(
            Box::new(move || builder.current()),
            Arc::new(stores.clone()),
            harness.absence.clone(),
            harness.policies.clone(),
        )),
        Arc::new(UuidV7ProposalIdProvider),
        clock,
        Box::new(move |root| resolver.status_of(root, &availability.current())),
        Box::new(move |row| eligibility.proposal_eligible(row)),
    );
    let serving = ServingRuntime {
        index: ObservedIndexRuntime {
            builder: harness.builder.clone(),
            registry: harness.root_registry.clone(),
            stores,
            histories,
            availability: harness.availability.clone(),
            convergence: harness.convergence.clone(),
            limbo: harness.limbo.clone(),
            epochs: harness.epochs.clone(),
            bindings: harness.bindings.clone(),
            identity: harness.identity.clone(),
            id_provider: harness.identity_provider.clone(),
            alias_registry: harness.registry.clone(),
            policies: harness.policies.clone(),
        },
        page_service: Arc::new(PageService::new(
            harness.builder.clone(),
            harness.registry.clone(),
            CitationFactory,
        )),
        search_service: Arc::new(SearchService::with_availability(
            harness.search_provider.clone(),
            harness.builder.clone(),
            harness.availability.clone(),
            harness.policies.clone(),
        )),
        write_pipeline: Arc::new(harness.write_pipeline(None, None, None)),
        resolver: harness.resolver.clone(),
        absence: harness.absence.clone(),
        proposal_service: Arc::new(proposals),
        proposal_labeler: Arc::new(ProposalAuthorLabeler::new(
            harness.api_token_repository.clone(),
            harness.user_repository.clone(),
        )),
        agent_direct_commit_globs: Vec::new(),
        discussion_facade: None,
    };
    let themes = Arc::new(BundledThemeStylesheets::new(ThemeBuiltins {
        light: Vec::new(),
        dark: Vec::new(),
    }));
    let state =
        build_guarded_application(&serving, security, transport_settings(&config), themes).seal();
    Ok((state, session))
}
