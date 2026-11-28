//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AdminUserCrudTest.kt`.
//!
//! Cookie sessions carry CSRF proof on each mutation, so the user routes reach the
//! guarded admin facade's manage decision with the logged-in user's actual role.

use axum::Router;
use axum::body::{Body, to_bytes};
use http::{Request, StatusCode, header};
use plainbase_domain::repository::Role;
use plainbase_http::CSRF_HEADER;

pub mod support;
use support::rest_module::rest_module_client;

use support::rest::BoxError;
use support::rest_auth::{
    AuthRouteHarness, AuthRouteOptions, CookieClient, auth_route_test, cookie_client,
    primitive_content,
};

const REQUESTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/admin-user-crud/requests.tsv"
));
const USERS: &str = "/api/v1/admin/users";

fn enforced_builtin() -> AuthRouteOptions {
    AuthRouteOptions {
        enforced: Some(true),
        ..AuthRouteOptions::default()
    }
}

fn json_post(path: &str, case: &str, csrf: Option<&str>) -> Result<Request<Body>, http::Error> {
    assert_eq!(REQUESTS.lines().count(), 6);
    let json = REQUESTS
        .lines()
        .filter_map(|row| row.split_once('\t'))
        .find_map(|(name, json)| (name == case).then_some(json))
        .expect("fixture body for the named case");
    let mut request = Request::post(path).header(header::CONTENT_TYPE, "application/json");
    if let Some(csrf) = csrf {
        request = request.header(CSRF_HEADER, csrf);
    }
    request.body(Body::from(json))
}

async fn login_as(
    router: Router,
    harness: &AuthRouteHarness,
    username: &str,
    role: Role,
) -> Result<(CookieClient, String), BoxError> {
    harness.seed_user(username, "pw", role, false)?;
    let mut client = cookie_client(router);
    let login = client
        .request(json_post("/api/v1/login", username, None)?)
        .await?;
    let body = to_bytes(login.into_body(), usize::MAX).await?;
    let csrf = primitive_content(&body, &[], "csrf_token")?;
    Ok((client, csrf))
}

#[test]
fn an_admin_creates_a_user_with_a_role_a_one_time_reset_token_lists_disables_and_resets()
-> Result<(), BoxError> {
    auth_route_test(
        enforced_builtin(),
        rest_module_client,
        async |router, harness| {
            let (mut admin, csrf) = login_as(router, harness, "boss", Role::Admin).await?;
            let create = json_post(USERS, "create", Some(&csrf))?;
            let created = admin.request(create).await?;
            assert_eq!(created.status(), StatusCode::CREATED);
            let body = to_bytes(created.into_body(), usize::MAX).await?;
            let new_id = primitive_content(&body, &[], "id")?;
            assert!(!primitive_content(&body, &[], "reset_token")?.is_empty());

            let list = admin
                .request(Request::get(USERS).body(Body::empty())?)
                .await?;
            assert_eq!(list.status(), StatusCode::OK);
            let list_body = to_bytes(list.into_body(), usize::MAX).await?;
            let list_body = std::str::from_utf8(&list_body)?;
            assert!(!list_body.contains("password"));
            assert!(!list_body.contains("hash"));

            let disable = Request::post(format!("{USERS}/{new_id}//disable"))
                .header(CSRF_HEADER, &csrf)
                .body(Body::empty())?;
            assert_eq!(
                admin.request(disable).await?.status(),
                StatusCode::NO_CONTENT
            );
            let reset = Request::post(format!("{USERS}/{new_id}/reset"))
                .header(CSRF_HEADER, &csrf)
                .body(Body::empty())?;
            assert_eq!(admin.request(reset).await?.status(), StatusCode::OK);
            Ok(())
        },
    )
}

#[test]
fn a_non_admin_editor_403_on_admin_user_crud() -> Result<(), BoxError> {
    auth_route_test(
        enforced_builtin(),
        rest_module_client,
        async |router, harness| {
            let (mut editor, csrf) = login_as(router, harness, "ed", Role::Editor).await?;
            let create = json_post(USERS, "editor-create", Some(&csrf))?;
            assert_eq!(
                editor.request(create).await?.status(),
                StatusCode::FORBIDDEN
            );
            Ok(())
        },
    )
}

#[test]
fn creating_a_user_with_a_taken_username_409_username_exists() -> Result<(), BoxError> {
    auth_route_test(
        enforced_builtin(),
        rest_module_client,
        async |router, harness| {
            let (mut admin, csrf) = login_as(router, harness, "boss", Role::Admin).await?;
            harness.seed_user("taken", "pw", Role::Viewer, false)?;
            let create = json_post(USERS, "taken", Some(&csrf))?;
            let response = admin.request(create).await?;
            assert_eq!(response.status(), StatusCode::CONFLICT);
            Ok(())
        },
    )
}

#[test]
fn an_unknown_role_is_rejected_without_creating_the_user() -> Result<(), BoxError> {
    auth_route_test(
        enforced_builtin(),
        rest_module_client,
        async |router, harness| {
            let (mut admin, csrf) = login_as(router, harness, "boss", Role::Admin).await?;
            let create = json_post(USERS, "unknown-role", Some(&csrf))?;
            let response = admin.request(create).await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert_eq!(
                primitive_content(&body, &["error"], "code")?,
                "invalid_auth_request"
            );

            let list = admin
                .request(Request::get(USERS).body(Body::empty())?)
                .await?;
            let body = to_bytes(list.into_body(), usize::MAX).await?;
            assert!(!std::str::from_utf8(&body)?.contains("newbie"));
            Ok(())
        },
    )
}

#[test]
fn disabling_or_resetting_a_nonexistent_user_returns_404() -> Result<(), BoxError> {
    auth_route_test(
        enforced_builtin(),
        rest_module_client,
        async |router, harness| {
            let (mut admin, csrf) = login_as(router, harness, "boss", Role::Admin).await?;
            let missing_id = "01900000-0000-7000-9000-000000000099";
            for action in ["disable", "reset"] {
                let request = Request::post(format!("{USERS}/{missing_id}/{action}"))
                    .header(CSRF_HEADER, &csrf)
                    .body(Body::empty())?;
                assert_eq!(
                    admin.request(request).await?.status(),
                    StatusCode::NOT_FOUND,
                    "{action}"
                );
            }
            Ok(())
        },
    )
}
