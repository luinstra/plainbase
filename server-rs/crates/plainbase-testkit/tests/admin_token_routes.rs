//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AdminTokenRoutesTest.kt`.
//!
//! Fixed principals have no ambient credential, so the same route slice can exercise manage
//! policy in builtin and proxy mode. The proxy CSRF suite uses actual proxy credentials.

use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::principal::{Human, Principal};
use plainbase_domain::repository::Role;
use serde_json::Value;
use tower::ServiceExt;

pub mod support;
use support::rest;
use support::rest_module::rest_module_client;

use support::rest::BoxError;
use support::rest_auth::{AuthRouteOptions, auth_route_test, primitive_content};

const REQUESTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/admin-token-routes/requests.tsv"
));
const TOKENS: &str = "/api/v1/admin/tokens";
const ROLES: &str = "/api/v1/admin/roles";

pub fn admin() -> rest::PrincipalOverride {
    fixed_builtin("admin-id")
}

pub fn viewer() -> rest::PrincipalOverride {
    fixed_builtin("viewer-id")
}

fn fixed_builtin(external_id: &str) -> rest::PrincipalOverride {
    Box::new(rest::fixed_principal(Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: external_id.to_owned(),
    })))
}

fn enforced(extract: rest::PrincipalOverride) -> AuthRouteOptions {
    AuthRouteOptions {
        enforced: Some(true),
        extract: Some(extract),
        ..AuthRouteOptions::default()
    }
}

fn json_post(path: &str, case: &str) -> Result<Request<Body>, http::Error> {
    assert_eq!(REQUESTS.lines().count(), 8);
    let json = REQUESTS
        .lines()
        .filter_map(|row| row.split_once('\t'))
        .find_map(|(name, json)| (name == case).then_some(json))
        .expect("fixture body for the named case");
    Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json))
}

async fn body_text(response: Response) -> Result<String, BoxError> {
    Ok(String::from_utf8(
        to_bytes(response.into_body(), usize::MAX).await?.to_vec(),
    )?)
}

async fn assert_invalid_auth_request(response: Response, case: &str) -> Result<(), BoxError> {
    assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{case}");
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    assert_eq!(
        primitive_content(&body, &["error"], "code")?,
        "invalid_auth_request",
        "{case}"
    );
    Ok(())
}

#[test]
fn encoded_tokens_segment_matches_once_without_splitting_segments() -> Result<(), BoxError> {
    auth_route_test(
        enforced(admin()),
        rest_module_client,
        async |router, harness| {
            harness.grant_role("builtin", "admin-id", Role::Admin)?;
            for path in ["/api/v1/admin/%74okens", "/api/v1/admin//%74okens"] {
                let request = Request::get(path).body(Body::empty())?;
                let list = router.clone().oneshot(request).await?;
                assert_eq!(list.status(), StatusCode::OK, "{path}");
                let body: Value = serde_json::from_str(&body_text(list).await?)?;
                assert_eq!(body["tokens"], serde_json::json!([]), "{path}");
            }

            for path in [
                "/api/v1/admin/%2574okens",
                "/api/v1/admin%2Ftokens",
                "/api/v1/admin//%74okens/",
            ] {
                let request = Request::get(path).body(Body::empty())?;
                assert_eq!(
                    router.clone().oneshot(request).await?.status(),
                    StatusCode::NOT_FOUND,
                    "{path}"
                );
            }
            Ok(())
        },
    )
}

#[test]
fn admin_rescan_wrong_method_omits_allow_and_reports_original_path() -> Result<(), BoxError> {
    auth_route_test(enforced(admin()), rest_module_client, async |router, _| {
        for path in [
            "/api/v1/admin/rescan",
            "/api/v1/admin/%72escan",
            "/api/v1/admin//%72escan",
        ] {
            let request = Request::get(path).body(Body::empty())?;
            let response = router.clone().oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(!response.headers().contains_key(header::ALLOW));
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert_eq!(primitive_content(&body, &["error"], "code")?, "not_found");
            assert_eq!(
                primitive_content(&body, &["error"], "message")?,
                format!("No such API endpoint: {path}")
            );
        }
        Ok(())
    })
}

#[test]
fn mint_list_no_secret_in_the_list_revoke() -> Result<(), BoxError> {
    auth_route_test(
        enforced(admin()),
        rest_module_client,
        async |router, harness| {
            harness.grant_role("builtin", "admin-id", Role::Admin)?;
            let mint = router.clone().oneshot(json_post(TOKENS, "mint")?).await?;
            assert_eq!(mint.status(), StatusCode::CREATED);
            let created = to_bytes(mint.into_body(), usize::MAX).await?;
            let id = primitive_content(&created, &[], "id")?;
            let plaintext = primitive_content(&created, &[], "plaintext")?;
            assert!(plaintext.starts_with("pb_"));

            let list = router
                .clone()
                .oneshot(Request::get(TOKENS).body(Body::empty())?)
                .await?;
            assert_eq!(list.status(), StatusCode::OK);
            let list_body = body_text(list).await?;
            assert!(list_body.contains(&id));
            // The one-time plaintext is returned only when minting.
            assert!(!list_body.contains(&plaintext));
            assert!(!list_body.contains("secret"));

            let revoke = Request::post(format!("{TOKENS}/{id}/revoke")).body(Body::empty())?;
            assert_eq!(
                router.oneshot(revoke).await?.status(),
                StatusCode::NO_CONTENT
            );
            Ok(())
        },
    )
}

#[test]
fn a_non_admin_viewer_403_on_mint() -> Result<(), BoxError> {
    auth_route_test(
        enforced(viewer()),
        rest_module_client,
        async |router, harness| {
            harness.grant_role("builtin", "viewer-id", Role::Viewer)?;
            let mint = router.oneshot(json_post(TOKENS, "mint")?).await?;
            assert_eq!(mint.status(), StatusCode::FORBIDDEN);
            Ok(())
        },
    )
}

#[test]
fn mint_rejects_a_blank_label_and_unknown_mode() -> Result<(), BoxError> {
    auth_route_test(
        enforced(admin()),
        rest_module_client,
        async |router, harness| {
            harness.grant_role("builtin", "admin-id", Role::Admin)?;
            for case in ["blank-label", "unknown-mode"] {
                let response = router.clone().oneshot(json_post(TOKENS, case)?).await?;
                assert_invalid_auth_request(response, case).await?;
            }

            let list = router
                .oneshot(Request::get(TOKENS).body(Body::empty())?)
                .await?;
            let body: Value = serde_json::from_str(&body_text(list).await?)?;
            assert_eq!(body["tokens"].as_array().expect("token list").len(), 0);
            Ok(())
        },
    )
}

#[test]
fn role_grant_rejects_blank_subject_fields_and_an_unknown_role() -> Result<(), BoxError> {
    auth_route_test(
        enforced(admin()),
        rest_module_client,
        async |router, harness| {
            harness.grant_role("builtin", "admin-id", Role::Admin)?;
            for case in ["blank-issuer", "blank-external-id", "unknown-role"] {
                let response = router.clone().oneshot(json_post(ROLES, case)?).await?;
                assert_invalid_auth_request(response, case).await?;
            }

            let roles = router
                .clone()
                .oneshot(Request::get(ROLES).body(Body::empty())?)
                .await?;
            assert!(body_text(roles).await?.contains("admin-id"));
            let roles = router
                .oneshot(Request::get(ROLES).body(Body::empty())?)
                .await?;
            assert!(!body_text(roles).await?.contains("carol"));
            Ok(())
        },
    )
}

#[test]
fn the_audit_read_returns_recent_decision_rows() -> Result<(), BoxError> {
    auth_route_test(
        enforced(admin()),
        rest_module_client,
        async |router, harness| {
            harness.grant_role("builtin", "admin-id", Role::Admin)?;
            // A mint records a MANAGE decision that the audit route can read.
            router
                .clone()
                .oneshot(json_post(TOKENS, "read-only")?)
                .await?;
            let audit = router
                .oneshot(Request::get("/api/v1/admin/audit?limit=10").body(Body::empty())?)
                .await?;
            assert_eq!(audit.status(), StatusCode::OK);
            let body: Value = serde_json::from_str(&body_text(audit).await?)?;
            assert!(
                !body["entries"]
                    .as_array()
                    .expect("audit entries")
                    .is_empty()
            );
            Ok(())
        },
    )
}

#[test]
fn role_list_grant() -> Result<(), BoxError> {
    auth_route_test(
        enforced(admin()),
        rest_module_client,
        async |router, harness| {
            harness.grant_role("builtin", "admin-id", Role::Admin)?;
            let grant = router.clone().oneshot(json_post(ROLES, "grant")?).await?;
            assert_eq!(grant.status(), StatusCode::NO_CONTENT);

            let roles = router
                .oneshot(Request::get(ROLES).body(Body::empty())?)
                .await?;
            assert_eq!(roles.status(), StatusCode::OK);
            assert!(body_text(roles).await?.contains("carol"));
            Ok(())
        },
    )
}

#[test]
fn the_token_surface_is_reachable_under_a_proxy_harness_too_mode_independent()
-> Result<(), BoxError> {
    let options = AuthRouteOptions {
        auth_mode: AuthMode::Proxy,
        proxy_secret: Some("s".to_owned()),
        ..enforced(admin())
    };
    auth_route_test(options, rest_module_client, async |router, harness| {
        harness.grant_role("builtin", "admin-id", Role::Admin)?;
        let list = router
            .oneshot(Request::get(TOKENS).body(Body::empty())?)
            .await?;
        assert_eq!(list.status(), StatusCode::OK);
        Ok(())
    })
}
