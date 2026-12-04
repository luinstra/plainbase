//! The REST authorization matrix covers anonymous clients, human roles and agent tokens.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::response::Response;
use http::request::Builder;
use http::{HeaderValue, Request, StatusCode, header};
use plainbase_domain::compat::{Clock, SystemClock};
use plainbase_domain::principal::{Human, MintedToken, Principal};
use plainbase_domain::repository::{AgentMode, AuditRepository, Role, RoleRepository};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_testkit::{IndexHarness, write_page};
use tower::ServiceExt;

use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use crate::support::rest::{BoxError, TestRouteOptions, fixed_principal, test_route_context};
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::finish_rest_fixture;

// The role claim in the content cannot elevate anyone. The policy reads the role and token tables.
const DOC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/auth-matrix/doc.md"
));
const AUDIT_DOC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/auth-matrix/audit-doc.md"
));
const AGENT_DOC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/auth-matrix/agent-doc.md"
));
const EDITED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/auth-matrix/edited.md"
));
const VIEWER_CREATE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/auth-matrix/viewer-create.json"
));
const EDITOR_CREATE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/auth-matrix/editor-create.json"
));
const DENIED_CREATE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/auth-matrix/denied-create.json"
));
const DOC_ROUTE: &str = "/api/v1/pages/by-path/docs/doc";
const RESCAN: &str = "/api/v1/admin/rescan";

fn seed_principal(index: &IndexHarness, role: Option<Role>) -> Result<Principal, BoxError> {
    Ok(match role {
        None => Principal::Anonymous,
        Some(role) => {
            index
                .role_repository
                .upsert("builtin", "subject", role, SystemClock.now())?;
            Principal::Human(Human {
                issuer: "builtin".to_owned(),
                external_id: "subject".to_owned(),
            })
        }
    })
}

fn fts(search_dir: &Path) -> Result<Arc<SearchDb>, BoxError> {
    Ok(Arc::new(SearchDb::new(&search_dir.join("search.db"))?))
}

fn with_fixture<S>(
    prefix: &str,
    doc: &str,
    setup: impl FnOnce(&IndexHarness) -> Result<(Option<Principal>, S), BoxError>,
    block: impl AsyncFnOnce(Router, &IndexHarness, S) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let root = tempfile::Builder::new().prefix(prefix).tempdir()?;
    write_page(root.path(), "doc.md", doc)?;
    let index = IndexHarness::new(root.path())?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        index.builder.rebuild()?;
        let (principal, state) = setup(&index)?;
        let search_dir = tempfile::Builder::new()
            .prefix("authmatrix-search")
            .tempdir()?;
        let search_db = fts(search_dir.path())?;
        let served = catch_unwind(AssertUnwindSafe(|| {
            let parts = test_route_context(
                &index,
                Arc::new(Fts5SearchProvider::new(search_db.clone())),
                TestRouteOptions {
                    enforced: true,
                    extract: principal.map(|principal| Box::new(fixed_principal(principal)) as _),
                    ..TestRouteOptions::default()
                },
            )?;
            let client = rest_module_client(parts)?;
            runtime().block_on(block(client, &index, state))
        }));
        // Join request work before closing either SQLite owner or removing its temporary files.
        finish_rest_fixture(served, [search_db.close().map_err(Into::into)])
    }));
    finish_rest_fixture(outcome, [index.close()])
}

fn with_app(
    role: Option<Role>,
    block: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_fixture(
        "plainbase-authmatrix",
        DOC,
        |index| Ok((Some(seed_principal(index, role)?), ())),
        async |client, _, ()| block(client).await,
    )
}

fn with_agent(
    prefix: &str,
    label: &str,
    block: impl AsyncFnOnce(Router, &IndexHarness, MintedToken) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_fixture(
        prefix,
        AGENT_DOC,
        |index| {
            Ok((
                None,
                index.api_tokens.mint(label, AgentMode::ReadOnly, None)?,
            ))
        },
        block,
    )
}

async fn request(client: &Router, request: Builder, body: Body) -> Result<Response, BoxError> {
    let request = request.body(body)?;
    Ok(request_watchdog(client.clone().oneshot(request), REQUEST_DEADLINE).await??)
}

async fn body_as_bytes(response: Response) -> Result<Bytes, BoxError> {
    Ok(request_watchdog(to_bytes(response.into_body(), usize::MAX), REQUEST_DEADLINE).await??)
}

async fn expect_status(
    client: &Router,
    builder: Builder,
    body: Body,
    expected: StatusCode,
) -> Result<(), BoxError> {
    let method = builder.method_ref().cloned();
    let uri = builder.uri_ref().cloned();
    assert_eq!(
        request(client, builder, body).await?.status(),
        expected,
        "{method:?} {uri:?}"
    );
    Ok(())
}

fn create() -> Builder {
    Request::post("/api/v1/pages").header(header::CONTENT_TYPE, "application/json")
}

fn bearer(token: &MintedToken) -> Result<HeaderValue, BoxError> {
    let mut value = HeaderValue::from_str(&format!("Bearer {}", token.plaintext))?;
    value.set_sensitive(true);
    Ok(value)
}

#[test]
fn discussion_deep_links_use_the_normal_shell_under_enforced_auth() -> Result<(), BoxError> {
    let links: [&str; 3] = [
        "/discussions",
        "/discussions/docs",
        "/discussions/docs/0197c4d5-1234-7abc-8def-0123456789ab",
    ];
    for role in [None, Some(Role::Viewer)] {
        with_app(role, async |client| {
            let shell =
                body_as_bytes(request(&client, Request::get("/docs"), Body::empty()).await?)
                    .await?;
            for path in links {
                let response = request(&client, Request::get(path), Body::empty()).await?;
                assert_eq!(response.status(), StatusCode::OK, "{path}");
                assert_eq!(body_as_bytes(response).await?, shell, "{path}");
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn anonymous_is_401_on_every_gated_route_no_existence_oracle_a_read_redirect_not_a_404()
-> Result<(), BoxError> {
    with_app(None, async |client| {
        let routes: [Builder; 6] = [
            Request::get(DOC_ROUTE),
            Request::get("/api/v1/tree"),
            Request::get("/api/v1/search?q=body"),
            Request::get("/browse/docs/doc.md"),
            Request::get("/assets/docs/x.bin"),
            Request::post(RESCAN),
        ];
        for route in routes {
            expect_status(&client, route, Body::empty(), StatusCode::UNAUTHORIZED).await?;
        }
        Ok(())
    })
}

#[test]
fn viewer_200_on_reads_403_on_writes_and_manage() -> Result<(), BoxError> {
    with_app(Some(Role::Viewer), async |client| {
        expect_status(
            &client,
            Request::get(DOC_ROUTE),
            Body::empty(),
            StatusCode::OK,
        )
        .await?;
        expect_status(
            &client,
            Request::get("/api/v1/tree"),
            Body::empty(),
            StatusCode::OK,
        )
        .await?;
        expect_status(
            &client,
            Request::post(RESCAN),
            Body::empty(),
            StatusCode::FORBIDDEN,
        )
        .await?;
        expect_status(
            &client,
            create(),
            Body::from(VIEWER_CREATE),
            StatusCode::FORBIDDEN,
        )
        .await
    })
}

#[test]
fn editor_200_on_reads_create_403_on_manage() -> Result<(), BoxError> {
    with_app(Some(Role::Editor), async |client| {
        expect_status(
            &client,
            Request::get(DOC_ROUTE),
            Body::empty(),
            StatusCode::OK,
        )
        .await?;
        expect_status(
            &client,
            create(),
            Body::from(EDITOR_CREATE),
            StatusCode::CREATED,
        )
        .await?;
        expect_status(
            &client,
            Request::post(RESCAN),
            Body::empty(),
            StatusCode::FORBIDDEN,
        )
        .await
    })
}

#[test]
fn admin_200_everywhere_incl_manage() -> Result<(), BoxError> {
    with_app(Some(Role::Admin), async |client| {
        expect_status(
            &client,
            Request::get(DOC_ROUTE),
            Body::empty(),
            StatusCode::OK,
        )
        .await?;
        expect_status(
            &client,
            Request::post(RESCAN),
            Body::empty(),
            StatusCode::OK,
        )
        .await
    })
}

#[test]
fn a_denied_mutating_request_audits_the_mutating_action_not_a_swallowed_read_put_create_asset_admin()
-> Result<(), BoxError> {
    with_fixture(
        "plainbase-authmatrix-audit",
        AUDIT_DOC,
        |index| Ok((Some(seed_principal(index, Some(Role::Viewer))?), ())),
        async |client, index, ()| {
            let snapshot = index.builder.current();
            let [page] = snapshot.pages() else {
                return Err("expected exactly one indexed page".into());
            };
            let page_id = page.id.value();
            // A shape-valid If-Match lets the request reach the audited edit decision.
            let if_match = format!("\"sha256:{}\"", "0".repeat(64));
            expect_status(
                &client,
                Request::put(format!("/api/v1/pages/{page_id}"))
                    .header(header::CONTENT_TYPE, "text/markdown; charset=UTF-8")
                    .header(header::IF_MATCH, if_match),
                Body::from(EDITED.replace("{id}", &page_id)),
                StatusCode::FORBIDDEN,
            )
            .await?;
            expect_status(
                &client,
                create(),
                Body::from(DENIED_CREATE),
                StatusCode::FORBIDDEN,
            )
            .await?;
            expect_status(
                &client,
                Request::post(format!("/api/v1/pages/{page_id}/assets?filename=x.bin"))
                    .header(header::CONTENT_TYPE, "text/plain; charset=UTF-8"),
                Body::from("bytes"),
                StatusCode::FORBIDDEN,
            )
            .await?;
            expect_status(
                &client,
                Request::post(RESCAN),
                Body::empty(),
                StatusCode::FORBIDDEN,
            )
            .await?;

            // Each denial must reach the audited edit, create or manage decision as its first gate.
            let denied = index.audit_repository.recent(50)?;
            let decisions: BTreeSet<_> =
                denied.iter().map(|entry| entry.decision.as_str()).collect();
            assert_eq!(decisions, BTreeSet::from(["denied"]));
            let mut actions: Vec<_> = denied.iter().map(|entry| entry.action.as_str()).collect();
            actions.sort_unstable();
            assert_eq!(actions, ["CREATE", "EDIT", "EDIT", "MANAGE"]);
            Ok(())
        },
    )
}

#[test]
fn an_agent_bearer_resolves_through_check_read_only_agent_reads_200_but_cannot_manage_403()
-> Result<(), BoxError> {
    with_agent(
        "plainbase-authmatrix-agent",
        "ci",
        async |client, _, token| {
            // Loopback permits the genuine bearer extractor to resolve the minted READ_ONLY token.
            let bearer = bearer(&token)?;
            expect_status(
                &client,
                Request::get(DOC_ROUTE).header(header::AUTHORIZATION, bearer.clone()),
                Body::empty(),
                StatusCode::OK,
            )
            .await?;
            expect_status(
                &client,
                Request::post(RESCAN).header(header::AUTHORIZATION, bearer),
                Body::empty(),
                StatusCode::FORBIDDEN,
            )
            .await
        },
    )
}

#[test]
fn a_revoked_agent_bearer_is_401_at_the_route_layer_the_same_token_that_just_read_200_reads_401_after_revoke()
-> Result<(), BoxError> {
    with_agent(
        "plainbase-authmatrix-revoked",
        "ci-revoked",
        async |client, index, token| {
            let bearer = bearer(&token)?;
            expect_status(
                &client,
                Request::get(DOC_ROUTE).header(header::AUTHORIZATION, bearer.clone()),
                Body::empty(),
                StatusCode::OK,
            )
            .await?;
            // Revoke against the same token store while the routes remain mounted.
            index.api_tokens.revoke(&token.id)?;
            expect_status(
                &client,
                Request::get(DOC_ROUTE).header(header::AUTHORIZATION, bearer),
                Body::empty(),
                StatusCode::UNAUTHORIZED,
            )
            .await
        },
    )
}
