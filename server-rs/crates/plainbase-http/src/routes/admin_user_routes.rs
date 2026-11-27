//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/AdminUserRoutes.kt`.

use axum::{Router, extract::State, middleware, response::Response, routing::any};
use http::{Method, StatusCode, Uri};
use plainbase_domain::root::ServerTopLevel;
use plainbase_domain::service::CreateUserOutcome;
use plainbase_protocol::ErrorCodes;
use plainbase_protocol::rest::{
    CreateUserRequest, CreatedUserResponse, SessionRevokeRequest, UserListResponse, UserResponse,
};

use super::admin_route::{admin_id, guarded_admin, mutation_principal, restore_admin_uri};
use super::admin_token_routes::role_argument;
use super::auth_routes::{AuthCall, AuthResult, credential_text, require_non_blank};
use super::{api_not_found, principal_or_refuse, respond_error, respond_no_content, respond_rest};
use crate::RouteState;

/// Register builtin-only user and session management. The admin facade checks and audits every
/// manage action, and user creation uses the same role grant storage as the admin CLI.
pub fn admin_user_routes() -> Router<RouteState> {
    let api = ServerTopLevel::API;
    Router::new()
        .route(
            &format!("/{api}/v1/admin/users"),
            any(api_not_found)
                .get(list_users)
                .head(api_not_found)
                .post(create_user),
        )
        .route(
            &format!("/{api}/v1/admin/users/{{id}}/disable"),
            any(api_not_found).post(disable_user),
        )
        .route(
            &format!("/{api}/v1/admin/users/{{id}}/reset"),
            any(api_not_found).post(reset_user),
        )
        .route(
            &format!("/{api}/v1/admin/sessions/revoke"),
            any(api_not_found).post(revoke_sessions),
        )
        .route_layer(middleware::from_fn(restore_admin_uri))
}

async fn create_user(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let principal = mutation_principal(&mut call, &state).await?;
    let CreateUserRequest {
        username,
        display_name,
        role,
    } = call.receive().await?;
    call.run(&state, move |services| {
        require_non_blank(&[("username", &username.0)])?;
        let role = role_argument(&role)?;
        let display_name = display_name.map(|name| credential_text(&name.0));
        let result = services.admin().create_user(
            &principal,
            &credential_text(&username.0),
            display_name.as_deref(),
            role,
        );
        Ok(match guarded_admin(&Method::POST, &uri, result)? {
            CreateUserOutcome::Created {
                id,
                username,
                reset_token,
            } => respond_rest(
                &Method::POST,
                StatusCode::CREATED,
                &CreatedUserResponse {
                    id,
                    username,
                    reset_token,
                },
            )?,
            CreateUserOutcome::UsernameExists => respond_error(
                &Method::POST,
                StatusCode::CONFLICT,
                ErrorCodes::USERNAME_EXISTS,
                "A user with that username already exists",
            ),
        })
    })
    .await
}

async fn list_users(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let headers = call.headers().clone();
    let peer = call.socket_peer();
    call.run(&state, move |services| {
        let principal = principal_or_refuse(services, &headers, &peer)?;
        let result = services.admin().list_users(&principal);
        let users = guarded_admin(&Method::GET, &uri, result)?;
        let users = users
            .into_iter()
            .map(|user| UserResponse {
                id: user.id,
                username: user.username,
                display_name: user.display_name,
                disabled: user.disabled,
            })
            .collect();
        Ok(respond_rest(
            &Method::GET,
            StatusCode::OK,
            &UserListResponse { users },
        )?)
    })
    .await
}

async fn disable_user(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let origin = call.origin_inputs(&state);
    call.run(&state, move |services| {
        let principal = origin.resolve_mutation(services)?.principal;
        let id = admin_id(&uri)?;
        let result = services.admin().disable_user(&principal, &id);
        Ok(if guarded_admin(&Method::POST, &uri, result)? {
            respond_no_content()
        } else {
            no_such_user()
        })
    })
    .await
}

async fn reset_user(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let origin = call.origin_inputs(&state);
    call.run(&state, move |services| {
        let principal = origin.resolve_mutation(services)?.principal;
        let id = admin_id(&uri)?;
        let result = services.admin().reset_user(&principal, &id);
        Ok(match guarded_admin(&Method::POST, &uri, result)? {
            // The caller already knows the target by ID.
            Some(reset_token) => respond_rest(
                &Method::POST,
                StatusCode::OK,
                &CreatedUserResponse {
                    id,
                    username: String::new(),
                    reset_token,
                },
            )?,
            None => no_such_user(),
        })
    })
    .await
}

async fn revoke_sessions(
    State(state): State<RouteState>,
    uri: Uri,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let principal = mutation_principal(&mut call, &state).await?;
    let SessionRevokeRequest { user_id } = call.receive().await?;
    call.run(&state, move |services| {
        let result = services
            .admin()
            .revoke_sessions(&principal, &credential_text(&user_id.0));
        guarded_admin(&Method::POST, &uri, result)?;
        Ok(respond_no_content())
    })
    .await
}

fn no_such_user() -> Response {
    respond_error(
        &Method::POST,
        StatusCode::NOT_FOUND,
        ErrorCodes::NOT_FOUND,
        "No such user",
    )
}
