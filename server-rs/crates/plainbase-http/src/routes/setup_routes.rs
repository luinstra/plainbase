//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/SetupRoutes.kt`.

use axum::{Router, extract::State, response::Response, routing::post};
use http::{Method, StatusCode};
use plainbase_domain::principal::Principal;
use plainbase_domain::root::ServerTopLevel;
use plainbase_domain::service::{BootstrapOutcome, ChangeOutcome, ResetOutcome};
use plainbase_protocol::ErrorCodes;
use plainbase_protocol::rest::{ChangePasswordRequest, ResetConsumeRequest, SetupConsumeRequest};
use zeroize::Zeroizing;

use super::auth_routes::{
    AuthCall, AuthResult, AuthRouteError, credential_text, require_non_blank, respond_with_session,
};
use super::{api_not_found, respond_error, respond_no_content};
use crate::RouteState;

/// Register builtin setup and password routes. The single-use setup and reset tokens are read
/// only from the body. Password change uses the current human identity and its CSRF proof.
pub fn setup_routes() -> Router<RouteState> {
    let api = ServerTopLevel::API;
    Router::new()
        .route(
            &format!("/{api}/v1/setup/consume"),
            post(consume_setup).fallback(api_not_found),
        )
        .route(
            &format!("/{api}/v1/password/reset/consume"),
            post(consume_reset).fallback(api_not_found),
        )
        .route(
            &format!("/{api}/v1/password/change"),
            post(change_password).fallback(api_not_found),
        )
}

async fn consume_setup(
    State(state): State<RouteState>,
    mut call: AuthCall,
) -> AuthResult<Response> {
    call.credential_preflight(
        &state,
        "Account setup requires Content-Type: application/json",
    )
    .await?;
    let SetupConsumeRequest {
        token,
        username,
        password,
    } = call.receive().await?;
    let password = Zeroizing::new(password.0);
    let secure = state.inputs().transport.secure_cookie;
    call.run(&state, move |services| {
        require_non_blank(&[
            ("token", &token.0),
            ("username", &username.0),
            ("password", &password),
        ])?;
        let outcome = services.setup().consume_bootstrap(
            &credential_text(&token.0),
            &credential_text(&username.0),
            &password,
        )?;
        drop(password);
        match outcome {
            BootstrapOutcome::Created { user_id } => {
                // Finish logging the new administrator in even if the client has disconnected.
                let session = services.session().create(&user_id)?;
                respond_with_session(StatusCode::CREATED, &session, secure)
            }
            BootstrapOutcome::UsernameExists => Ok(respond_error(
                &Method::POST,
                StatusCode::CONFLICT,
                ErrorCodes::USERNAME_EXISTS,
                "A user with that username already exists",
            )),
            BootstrapOutcome::TokenInvalid => Ok(respond_error(
                &Method::POST,
                StatusCode::BAD_REQUEST,
                ErrorCodes::SETUP_TOKEN_INVALID,
                "Setup token is invalid, used, or expired",
            )),
        }
    })
    .await
}

async fn consume_reset(
    State(state): State<RouteState>,
    mut call: AuthCall,
) -> AuthResult<Response> {
    call.credential_preflight(
        &state,
        "Password reset requires Content-Type: application/json",
    )
    .await?;
    let ResetConsumeRequest {
        token,
        new_password,
    } = call.receive().await?;
    let new_password = Zeroizing::new(new_password.0);
    call.run(&state, move |services| {
        require_non_blank(&[("token", &token.0), ("new_password", &new_password)])?;
        let outcome = services
            .setup()
            .consume_reset(&credential_text(&token.0), &new_password)?;
        drop(new_password);
        Ok(match outcome {
            ResetOutcome::Reset { .. } => respond_no_content(),
            ResetOutcome::TokenInvalid => respond_error(
                &Method::POST,
                StatusCode::BAD_REQUEST,
                ErrorCodes::SETUP_TOKEN_INVALID,
                "Reset token is invalid, used, or expired",
            ),
        })
    })
    .await
}

async fn change_password(
    State(state): State<RouteState>,
    mut call: AuthCall,
) -> AuthResult<Response> {
    let authority = call.origin_inputs(&state);
    let user_id = call
        .run(&state, move |services| {
            let resolved = authority.resolve_mutation(services)?;
            match resolved.principal {
                Principal::Human(human) => Ok(human.external_id),
                _ => Err(AuthRouteError::Unauthorized),
            }
        })
        .await?;
    let ChangePasswordRequest {
        current_password,
        new_password,
    } = call.receive().await?;
    let current_password = Zeroizing::new(current_password.0);
    let new_password = Zeroizing::new(new_password.0);
    call.run(&state, move |services| {
        require_non_blank(&[
            ("current_password", &current_password),
            ("new_password", &new_password),
        ])?;
        let outcome =
            services
                .setup()
                .change_password(&user_id, &current_password, &new_password)?;
        drop((current_password, new_password));
        match outcome {
            // The change revokes every session, including the one that authorized it.
            ChangeOutcome::Changed => Ok(respond_no_content()),
            ChangeOutcome::WrongCurrentPassword => Ok(respond_error(
                &Method::POST,
                StatusCode::UNAUTHORIZED,
                ErrorCodes::INVALID_CREDENTIALS,
                "Current password is incorrect",
            )),
            ChangeOutcome::UserNotFound => Err(AuthRouteError::Unauthorized),
        }
    })
    .await
}
