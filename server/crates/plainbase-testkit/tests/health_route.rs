//! Health, redirects and route registrations are exercised across auth modes.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::{Extension, Router};
use http::{Method, Request, StatusCode, header};
use plainbase_config::{AuthMode, PlainbaseConfig};
use plainbase_domain::{
    compat::SystemClock,
    root::{RootName, ServerTopLevel},
    theming::{ThemeName, ThemeSelection},
};
use plainbase_fs::LocalThemeStylesheets;
use plainbase_http::mcp::MCP_PATH;
use plainbase_http::routes::{
    EmbeddedFrontend, FrontendBundle, SpaTopLevel, embedded_theme_builtins,
};
use plainbase_http::{
    HttpAdmission, HttpModule, READ_TIMEOUT, mounted_top_level_segments, plainbase_module,
};
use regex::Regex;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use support::mcp::McpDiscussionFixture;
use support::rest::{
    BoxError, NativeRestOptions, RestHarness, TestRouteOptions, rest_test, with_rest_services,
};
use support::rest_module::{assert_shell_cache_policy, bundle_top_level, rest_module_client};
use support::rest_multiroot::finish_rest_fixture;

pub mod support;

#[test]
fn healthz_returns_ok_with_version() -> Result<(), BoxError> {
    with_rest_services(NativeRestOptions::default(), |parts| {
        let client = rest_module_client(parts)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let response = client
                    .oneshot(Request::get("/healthz").body(Body::empty())?)
                    .await?;
                assert_eq!(response.status(), StatusCode::OK);
                let media_type = response.headers()[header::CONTENT_TYPE]
                    .to_str()?
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim();
                assert!(
                    media_type.eq_ignore_ascii_case("application/json"),
                    "{media_type}"
                );

                let bytes = to_bytes(response.into_body(), usize::MAX).await?;
                let body: Map<String, Value> = serde_json::from_slice(&bytes)?;
                assert_eq!(body["status"], "ok");
                // Use the reported build version so the assertion also holds for development builds.
                assert_eq!(body["version"], PlainbaseConfig::VERSION);
                Ok(())
            })
    })
}

#[test]
fn registrations_are_reached_in_off_mode() -> Result<(), BoxError> {
    verify_registrations(AuthMode::Off)
}

#[test]
fn registrations_are_reached_in_enforced_builtin_mode() -> Result<(), BoxError> {
    verify_registrations(AuthMode::Builtin)
}

#[test]
fn registrations_are_reached_in_enforced_proxy_mode() -> Result<(), BoxError> {
    verify_registrations(AuthMode::Proxy)
}

#[test]
fn registrations_are_reached_in_public_mode() -> Result<(), BoxError> {
    let off_routes = with_registration_module(AuthMode::Off, false, |module| {
        let routes = registered_api_methods(module.registered_routes())?;
        assert_non_public_anchors(&routes);
        Ok(routes)
    })?;
    with_registration_module(AuthMode::Off, true, |module| {
        let routes = registered_api_methods(module.registered_routes())?;
        let reads = [Method::GET, Method::HEAD];
        let expected: BTreeMap<_, _> = [
            ("/api", [].as_slice()),
            ("/api/", [].as_slice()),
            ("/api/{*tail}", [].as_slice()),
            ("/api/v1/pages/by-path", reads.as_slice()),
            ("/api/v1/pages/by-path/", reads.as_slice()),
            ("/api/v1/pages/by-path/{*path}", reads.as_slice()),
            ("/api/v1/pages/{id}", reads.as_slice()),
            ("/api/v1/pages/{id}/html", reads.as_slice()),
            ("/api/v1/pages/{id}/metadata", reads.as_slice()),
            ("/api/v1/search", reads.as_slice()),
            ("/api/v1/tree", reads.as_slice()),
        ]
        .into_iter()
        .map(|(path, methods)| (path.to_owned(), methods.to_vec()))
        .collect();
        let router = registration_router(module)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let auth = verify_auth_surface(&router, AuthMode::Off, true).await;
                let closed = verify_closed_api_routes(&router, &off_routes, &expected).await;
                assert!(
                    routes == expected && auth.is_ok() && closed.is_ok(),
                    "Public API routes: {routes:?}\nExpected: {expected:?}\nAuth surface: {auth:?}\nClosed probes: {closed:?}"
                );
                verify_api_routes(&router, &routes).await
            })
    })
}

#[test]
fn root_redirects_to_the_primary_root() -> Result<(), BoxError> {
    assert_root_redirect("/", "/docs")
}

#[test]
fn primary_root_redirect_preserves_the_query() -> Result<(), BoxError> {
    assert_root_redirect("/?mode=edit", "/docs?mode=edit")
}

#[test]
fn mounted_top_level_inventory_reaches_handlers_in_every_auth_mode() -> Result<(), BoxError> {
    const OUTSIDE_INVENTORY: &str = "absent-root";
    for (auth_mode, public) in [
        (AuthMode::Off, false),
        (AuthMode::Builtin, false),
        (AuthMode::Proxy, false),
        (AuthMode::Off, true),
    ] {
        let inventory = mounted_top_level_segments(auth_mode, public);
        assert!(!inventory.contains(OUTSIDE_INVENTORY));
        with_rest_services(
            NativeRestOptions {
                auth_mode,
                public,
                ..NativeRestOptions::default()
            },
            |parts| {
                let router = rest_module_client(parts)?;
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(async {
                        for &segment in &inventory {
                            let (tail, expected) = match segment {
                                ServerTopLevel::API => (
                                    "/v1/tree",
                                    if auth_mode == AuthMode::Proxy {
                                        StatusCode::UNAUTHORIZED
                                    } else {
                                        StatusCode::OK
                                    },
                                ),
                                ServerTopLevel::ASSETS
                                | ServerTopLevel::BROWSE
                                | ServerTopLevel::PERMALINK => ("", StatusCode::BAD_REQUEST),
                                ServerTopLevel::PLAINBASE => ("/theme-light.css", StatusCode::OK),
                                directory if FrontendBundle::DIRECTORIES.contains(&directory) => {
                                    ("/ibm-plex-sans-400.woff2", StatusCode::OK)
                                }
                                _ => ("", StatusCode::OK),
                            };
                            let path = format!("/{segment}{tail}");
                            let response = router
                                .clone()
                                .oneshot(Request::get(&path).body(Body::empty())?)
                                .await?;
                            assert_eq!(response.status(), expected, "{auth_mode:?} {path}");
                            if expected == StatusCode::OK {
                                // A configured root can also answer 200 through the fallback.
                                assert_ne!(
                                    response.headers().get(header::VARY),
                                    Some(&http::HeaderValue::from_static("Accept")),
                                    "{auth_mode:?} {path} reached the root-content fallback"
                                );
                            }
                        }
                        let missing = router
                            .clone()
                            .oneshot(
                                Request::get(format!("/{OUTSIDE_INVENTORY}")).body(Body::empty())?,
                            )
                            .await?;
                        assert_eq!(missing.status(), StatusCode::NOT_FOUND, "{auth_mode:?}");
                        // The root-content fallback negotiates a representation even for a miss.
                        assert_eq!(missing.headers()[header::VARY], "Accept");
                        if public {
                            let mut shells = Vec::new();
                            for segment in SpaTopLevel::SEGMENTS {
                                let path = format!("/{segment}");
                                let (status, media_type) = shell_response(&router, &path).await?;
                                shells.push((path, status, media_type));
                            }
                            assert!(
                                shells.iter().all(|(_, status, media_type)| {
                                    (*status, media_type.as_str()) == NOT_FOUND_SHELL
                                }),
                                "Public SPA paths: {shells:?}"
                            );
                        }
                        Ok(())
                    })
            },
        )?;
    }
    Ok(())
}

#[test]
fn public_mode_serves_content_assets_and_permalinks() -> Result<(), BoxError> {
    const PAGE_ID: &str = "01900000-0000-7000-8000-00000000a001";
    const PIXEL: &[u8] = b"\x89PNG\r\n\x1a\npublic-pixel";
    let page = format!("---\nid: {PAGE_ID}\ntitle: Public\n---\n\n# Public\n");
    with_rest_services(
        NativeRestOptions {
            auth_mode: AuthMode::Off,
            public: true,
            pages: [("guides/public.md", page.as_str())].into_iter().collect(),
            raw_pages: [("guides/pixel.png", PIXEL)].into_iter().collect(),
            ..NativeRestOptions::default()
        },
        |parts| {
            let router = rest_module_client(parts)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    let asset = router
                        .clone()
                        .oneshot(Request::get("/assets/docs/guides/pixel.png").body(Body::empty())?)
                        .await?;
                    assert_eq!(asset.status(), StatusCode::OK);
                    assert_eq!(to_bytes(asset.into_body(), usize::MAX).await?, PIXEL);

                    for path in [format!("/p/{PAGE_ID}"), format!("/p/docs/{PAGE_ID}")] {
                        let permalink = router
                            .clone()
                            .oneshot(Request::get(&path).body(Body::empty())?)
                            .await?;
                        assert_eq!(permalink.status(), StatusCode::FOUND, "{path}");
                        assert_eq!(
                            permalink.headers()[header::LOCATION],
                            "/docs/guides/public",
                            "{path}"
                        );
                    }
                    Ok(())
                })
        },
    )
}

#[test]
fn the_tree_carries_public_true_only_in_public_mode() -> Result<(), BoxError> {
    for public in [true, false] {
        let tree = with_rest_services(
            NativeRestOptions {
                auth_mode: AuthMode::Off,
                public,
                ..NativeRestOptions::default()
            },
            |parts| {
                let router = rest_module_client(parts)?;
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(async {
                        let response = router
                            .oneshot(Request::get("/api/v1/tree").body(Body::empty())?)
                            .await?;
                        assert_eq!(response.status(), StatusCode::OK, "public={public}");
                        let bytes = to_bytes(response.into_body(), usize::MAX).await?;
                        Ok(serde_json::from_slice::<Map<String, Value>>(&bytes)?)
                    })
            },
        )?;
        if public {
            assert_eq!(tree.get("public"), Some(&Value::Bool(true)), "{tree:?}");
        } else {
            assert!(!tree.contains_key("public"), "{tree:?}");
        }
    }
    Ok(())
}

#[test]
fn the_tree_carries_the_configured_theme_pairs_and_the_root_assignment() -> Result<(), BoxError> {
    let ink = ThemeName::of("ink").ok_or("invalid theme fixture name")?;
    let themes = LocalThemeStylesheets::new(
        "/unused".into(),
        ThemeSelection::BUNDLED,
        embedded_theme_builtins(&EmbeddedFrontend::embedded())?,
    )
    .with_named(
        vec![(ink.clone(), ThemeSelection::BUNDLED)],
        vec![(RootName::PRIMARY, ink)],
    );
    let content = tempfile::tempdir()?;
    let tree = rest_test(
        content.path(),
        |_| Ok(()),
        TestRouteOptions {
            themes: Some(Arc::new(themes)),
            ..TestRouteOptions::default()
        },
        rest_module_client,
        async |router, _| {
            let response = router
                .oneshot(Request::get("/api/v1/tree").body(Body::empty())?)
                .await?;
            assert_eq!(response.status(), StatusCode::OK);
            let bytes = to_bytes(response.into_body(), usize::MAX).await?;
            Ok(serde_json::from_slice::<Value>(&bytes)?)
        },
    )?;
    content.close()?;
    // Spelled out so removing a shipped pair fails here: readers' stored choices name them.
    assert_eq!(
        tree["themes"],
        json!([
            "ink",
            "plainbase",
            "catppuccin",
            "da-one",
            "github",
            "sepia",
            "slate"
        ]),
        "{tree}"
    );
    assert_eq!(tree["roots"][0]["theme"], "ink", "{tree}");
    Ok(())
}

fn assert_root_redirect(path: &str, location: &str) -> Result<(), BoxError> {
    with_rest_services(NativeRestOptions::default(), |parts| {
        let router = rest_module_client(parts)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let response = router
                    .oneshot(Request::get(path).body(Body::empty())?)
                    .await?;
                assert_eq!(response.status(), StatusCode::FOUND);
                assert_eq!(response.headers()[header::LOCATION], location);
                Ok(())
            })
    })
}

const HOST: &str = "127.0.0.1";

fn verify_registrations(auth_mode: AuthMode) -> Result<(), BoxError> {
    with_registration_module(auth_mode, false, |module| {
        let routes = registered_api_methods(module.registered_routes())?;
        assert_non_public_anchors(&routes);
        let router = registration_router(module)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                verify_auth_surface(&router, auth_mode, false).await?;
                verify_api_routes(&router, &routes).await
            })
    })
}

fn with_registration_module<T>(
    auth_mode: AuthMode,
    public: bool,
    check: impl FnOnce(HttpModule) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let content = tempfile::tempdir()?;
    let enforced = auth_mode != AuthMode::Off;
    let (harness, parts) = RestHarness::new(
        content.path(),
        |_| Ok(()),
        TestRouteOptions {
            auth_mode,
            enforced,
            public,
            ..TestRouteOptions::default()
        },
    )?;
    let discussions = McpDiscussionFixture::new(
        &harness.index,
        [(RootName::PRIMARY, content.path().to_owned())]
            .into_iter()
            .collect(),
        harness.index.resolver.clone(),
        harness.index.absence.clone(),
        enforced,
        Arc::new(SystemClock),
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let module = plainbase_module(
            parts
                .with_discussions(Some(discussions.transport.clone()))
                .seal(),
            EmbeddedFrontend::embedded(),
            CancellationToken::new(),
        )?;
        check(module)
    }));
    finish_rest_fixture(
        outcome,
        [
            discussions.close(),
            harness.close(),
            content.close().map_err(Into::into),
        ],
    )
}

fn registration_router(module: HttpModule) -> Result<Router, BoxError> {
    let admission = Arc::new(HttpAdmission::new());
    assert!(admission.arm()?);
    Ok(module
        .into_router(admission, READ_TIMEOUT)
        .layer(Extension(IpAddr::V4(Ipv4Addr::LOCALHOST))))
}

fn registered_api_methods(
    router: impl std::fmt::Debug,
) -> Result<BTreeMap<String, Vec<Method>>, BoxError> {
    // The pinned Axum version exposes paths and method endpoints by the same route ID.
    let debug = format!("{router:?}");
    let (path_router, _) = debug
        .split_once(", fallback_router:")
        .expect("Axum route tree format");
    let paths = Regex::new(r#"RouteId\((\d+)\): "(/api(?:/[^"]*)?)""#)?;
    let endpoints =
        Regex::new(r"RouteId\((\d+)\): MethodRouter\(MethodRouter \{ (.*?), fallback:")?;
    let endpoints: BTreeMap<_, _> = endpoints
        .captures_iter(path_router)
        .map(|entry| {
            let [id, methods] = entry.extract().1;
            (id, methods)
        })
        .collect();
    let mut routes = BTreeMap::new();
    for entry in paths.captures_iter(path_router) {
        let [id, path] = entry.extract().1;
        let methods = endpoints[id]
            .split(", ")
            .filter_map(|field| field.split_once(": "))
            .filter(|&(_, handler)| handler != "None")
            .map(|(method, _)| Method::from_bytes(method.to_ascii_uppercase().as_bytes()))
            .collect::<Result<Vec<_>, _>>()?;
        routes.insert(path.to_owned(), methods);
    }
    Ok(routes)
}

fn assert_non_public_anchors(routes: &BTreeMap<String, Vec<Method>>) {
    for anchor in [
        "/api",
        "/api/",
        "/api/{*tail}",
        "/api/v1/pages/by-path",
        "/api/v1/pages/{id}",
        "/api/v1/discussions",
        MCP_PATH,
    ] {
        assert!(
            routes.contains_key(anchor),
            "missing {anchor} in {routes:?}"
        );
    }
    // The ID path serves both PUT saves and GET reads, so verify both handlers survive route composition.
    let page_methods = &routes["/api/v1/pages/{id}"];
    for method in [Method::GET, Method::PUT] {
        assert!(
            page_methods.contains(&method),
            "/api/v1/pages/{{id}} lost {method} in {page_methods:?}"
        );
    }
}

async fn verify_auth_surface(
    router: &Router,
    mode: AuthMode,
    public: bool,
) -> Result<(), BoxError> {
    const BY_PATH: &str = "/api/v1/pages/by-path";
    const BY_PATH_PUT: &str = "/api/v1/pages/by-path?ID=11111111-1111-4111-8111-111111111111";
    let builtin = mode == AuthMode::Builtin;
    let enforced = mode != AuthMode::Off;
    for (method, path, status) in [
        (Method::GET, "/healthz", 200),
        (
            Method::POST,
            "/api/v1/login",
            if builtin { 415 } else { 404 },
        ),
        (
            Method::POST,
            "/api/v1/setup/consume",
            if builtin { 415 } else { 404 },
        ),
        (
            Method::GET,
            "/api/v1/admin/users",
            if builtin { 401 } else { 404 },
        ),
        (
            Method::GET,
            "/api/v1/session",
            if enforced { 200 } else { 404 },
        ),
        (
            Method::GET,
            "/api/v1/admin/tokens",
            if enforced { 401 } else { 404 },
        ),
        (
            Method::GET,
            "/api/v1/tree",
            if enforced { 401 } else { 200 },
        ),
        (Method::GET, MCP_PATH, 401),
        (Method::GET, "/assets", 400),
        (Method::GET, "/p", 400),
        (Method::GET, "/browse", 400),
        (Method::GET, "/_plainbase/theme-light.css", 200),
        (Method::GET, "/favicon.svg", 200),
        (Method::GET, "/fonts/ibm-plex-sans-400.woff2", 200),
        (Method::GET, "/docs", 200),
        (Method::GET, "/admin", 200),
    ]
    .into_iter()
    .filter(|(_, path, _)| !public || !matches!(*path, MCP_PATH | "/admin"))
    {
        let response = request(router, method.clone(), path, HOST).await?;
        assert_eq!(
            response.status, status,
            "{mode:?} {method} {path}: {response:?}"
        );
        if status == 404 && path.starts_with("/api/") {
            assert_api_fallback(&response, path);
        }
    }
    if mode == AuthMode::Off && !public {
        let response = request(router, Method::PUT, BY_PATH_PUT, HOST).await?;
        assert_eq!(
            response.status,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "{response:?}"
        );
        assert_eq!(response.code.as_deref(), Some("unsupported_media_type"));
    }
    assert!(bundle_top_level()?.contains("index.html"));
    let shell = router
        .clone()
        .oneshot(Request::get("/index.html").body(Body::empty())?)
        .await?;
    assert_eq!(shell.status(), StatusCode::OK);
    assert_shell_cache_policy(&shell);
    if public {
        let mcp = request(router, Method::GET, MCP_PATH, HOST).await?;
        let put = request(router, Method::PUT, BY_PATH_PUT, HOST).await?;
        let (status, media_type) = shell_response(router, "/admin").await?;
        if !mcp.is_api_fallback()
            || !put.is_api_fallback()
            || (status, media_type.as_str()) != NOT_FOUND_SHELL
        {
            return Err(format!(
                "GET {MCP_PATH}: {mcp:?}, GET /admin: {status} {media_type}, PUT {BY_PATH}: {put:?}"
            )
            .into());
        }
        assert_api_fallback(&mcp, MCP_PATH);
        assert_api_fallback(&put, BY_PATH);
    }
    Ok(())
}

const NOT_FOUND_SHELL: (StatusCode, &str) = (StatusCode::NOT_FOUND, "text/html");

async fn shell_response(router: &Router, path: &str) -> Result<(StatusCode, String), BoxError> {
    let response = router
        .clone()
        .oneshot(Request::get(path).body(Body::empty())?)
        .await?;
    let media_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|value| value.to_str())
        .transpose()?
        .and_then(|value| value.split(';').next())
        .unwrap_or_default();
    Ok((response.status(), media_type.to_owned()))
}

async fn verify_closed_api_routes(
    router: &Router,
    off: &BTreeMap<String, Vec<Method>>,
    public: &BTreeMap<String, Vec<Method>>,
) -> Result<(), BoxError> {
    let mut reached = Vec::new();
    for (pattern, methods) in off {
        let path = probe_path(pattern);
        let public_methods = public.get(pattern).map_or(&[][..], Vec::as_slice);
        let methods = if pattern == MCP_PATH {
            &[Method::GET, Method::POST, Method::DELETE]
        } else {
            methods.as_slice()
        };
        for method in methods
            .iter()
            .filter(|method| !public_methods.contains(method))
        {
            let response = request(router, method.clone(), &path, HOST).await?;
            if method == Method::HEAD {
                assert_eq!(
                    response.status,
                    StatusCode::NOT_FOUND,
                    "HEAD {path}: {response:?}"
                );
                assert!(!response.allow, "HEAD {path}: {response:?}");
            } else if response.is_api_fallback() {
                assert_api_fallback(&response, &path);
            } else {
                reached.push(format!(
                    "{method} {path}: {} {:?}",
                    response.status, response.code
                ));
            }
        }
    }
    if !reached.is_empty() {
        return Err(format!("Expected API fallback for {reached:?}").into());
    }
    Ok(())
}

async fn verify_api_routes(
    router: &Router,
    routes: &BTreeMap<String, Vec<Method>>,
) -> Result<(), BoxError> {
    for (pattern, methods) in routes {
        let path = probe_path(pattern);
        let variants = path_variants(pattern, &path);
        if pattern == MCP_PATH {
            // MCP has its own all-method credentials gate and authenticated method contract.
            for method in [Method::GET, Method::POST, Method::DELETE, Method::TRACE] {
                for target in std::iter::once(&path).chain(&variants) {
                    let response = request(router, method.clone(), target, HOST).await?;
                    assert_eq!(response.status, 401, "{method} {target}: {response:?}");
                }
            }
            assert!(methods.is_empty(), "{pattern}: {methods:?}");
            continue;
        }
        let wrong = request(router, Method::TRACE, &path, HOST).await?;
        assert_api_fallback(&wrong, &path);
        if matches!(pattern.as_str(), "/api" | "/api/" | "/api/{*tail}") {
            assert!(methods.is_empty(), "{pattern}: {methods:?}");
            for variant in variants {
                assert_api_fallback(
                    &request(router, Method::GET, &variant, HOST).await?,
                    &variant,
                );
            }
            continue;
        }

        assert!(!methods.is_empty(), "{pattern} has no registered methods");
        for method in methods {
            let direct = request(router, method.clone(), &path, HOST).await?;
            if method == Method::HEAD {
                // REST registers HEAD explicitly to suppress Axum's automatic GET dispatch.
                assert_eq!(
                    direct.status,
                    StatusCode::NOT_FOUND,
                    "{method} {path}: {direct:?}"
                );
                assert!(!direct.allow, "{method} {path}: {direct:?}");
                continue;
            }
            assert!(
                direct.status != StatusCode::METHOD_NOT_ALLOWED && !direct.is_api_fallback(),
                "{method} {path} did not reach {pattern}: {direct:?}",
            );
            for variant in &variants {
                let response = request(router, method.clone(), variant, HOST).await?;
                // The by-path route matches decoded literals, then deliberately reads the raw
                // target and refuses a prefix that was not spelled literally on the wire.
                if pattern.starts_with("/api/v1/pages/by-path") && method == Method::GET {
                    assert_eq!(response.status, 400, "{method} {variant}: {response:?}");
                    assert_eq!(response.code.as_deref(), Some("invalid_path"));
                    assert_eq!(
                        response.message.as_deref(),
                        Some("Expected a page path: /api/v1/pages/by-path/{path}"),
                    );
                    continue;
                }
                assert_eq!(
                    (response.status, &response.code),
                    (direct.status, &direct.code),
                    "{method} {variant} did not reach {pattern}: {response:?}",
                );
                assert!(!response.is_api_fallback(), "{method} {variant}");
            }
        }
    }
    Ok(())
}

fn probe_path(pattern: &str) -> String {
    const ID: &str = "0197c4f0-3d2e-7a18-9b6c-5e4f3a2b1c0d";
    pattern
        .split('/')
        .map(|segment| match segment {
            "{*tail}" => "unregistered-endpoint",
            "{*path}" => "docs/guide",
            param if param.starts_with('{') => ID,
            literal => literal,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn path_variants(pattern: &str, path: &str) -> Vec<String> {
    let mut offset = 0;
    let mut variants = Vec::new();
    for segment in pattern.split('/') {
        if let Some(first) = segment.bytes().next().filter(|first| *first != b'{') {
            let before = &path[..offset];
            let after = &path[offset + 1..];
            variants.push(format!("{before}%{first:02X}{after}"));
        }
        if segment.starts_with("{*") {
            break;
        }
        offset += if segment.starts_with('{') {
            36
        } else {
            segment.len()
        } + 1;
    }
    variants.reverse();
    if let Some((prefix, tail)) = path.split_once("/v1/") {
        variants.push(format!("{prefix}/v1//{tail}"));
    } else if let Some((mount, tail)) = path[1..].split_once('/')
        && !tail.is_empty()
    {
        variants.push(format!("/{mount}//{tail}"));
    }
    variants
}

#[derive(Debug)]
struct ApiResponse {
    status: StatusCode,
    code: Option<String>,
    message: Option<String>,
    allow: bool,
}

impl ApiResponse {
    fn is_api_fallback(&self) -> bool {
        self.status == StatusCode::NOT_FOUND
            && self.code.as_deref() == Some("not_found")
            && self
                .message
                .as_deref()
                .is_some_and(|message| message.starts_with("No such API endpoint: "))
    }
}

async fn request(
    router: &Router,
    method: Method,
    path: &str,
    authority: &str,
) -> Result<ApiResponse, BoxError> {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, authority)
                .body(Body::empty())?,
        )
        .await?;
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 1024 * 1024).await?;
    let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Ok(ApiResponse {
        status: parts.status,
        code: body["error"]["code"].as_str().map(str::to_owned),
        message: body["error"]["message"].as_str().map(str::to_owned),
        allow: parts.headers.contains_key(header::ALLOW),
    })
}

fn assert_api_fallback(response: &ApiResponse, path: &str) {
    assert!(response.is_api_fallback(), "{path}: {response:?}");
    assert_eq!(
        response.message.as_deref(),
        Some(format!("No such API endpoint: {path}").as_str()),
    );
    assert!(!response.allow, "{path}: {response:?}");
}
