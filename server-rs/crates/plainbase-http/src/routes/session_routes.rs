//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/SessionRoutes.kt`.

use axum::{Router, extract::State, response::Response, routing::get};
use http::{HeaderValue, Method, StatusCode, header};
use plainbase_domain::principal::{Principal, encode_token_secret};
use plainbase_domain::root::ServerTopLevel;
use plainbase_protocol::rest::SessionResponse;

use super::auth_routes::{AuthCall, AuthResult};
use super::{api_not_found, resolve_or_refuse, respond_rest};
use crate::RouteState;

/// Register the public session probe for builtin and proxy mode. It can report anonymous
/// state even when authentication is enforced, and supplies the SPA's CSRF token.
pub fn session_routes() -> Router<RouteState> {
    let api = ServerTopLevel::API;
    Router::new().route(
        &format!("/{api}/v1/session"),
        get(session).head(api_not_found).fallback(api_not_found),
    )
}

async fn session(State(state): State<RouteState>, mut call: AuthCall) -> AuthResult<Response> {
    let headers = call.headers().clone();
    let peer = call.socket_peer();
    let builtin = state.inputs().builtin_auth_enabled();
    let proxy = state.inputs().proxy_auth_enabled();
    let secure = state.inputs().transport.secure_cookie;
    call.run(&state, move |services| {
        let resolved = resolve_or_refuse(services, &headers, &peer)?;
        let username = match resolved.principal {
            Principal::Human(human) => Some(human.external_id),
            _ => None,
        };
        let (csrf_token, cookie) = if proxy {
            if username.is_some() {
                // The trusted proxy reasserts identity on every request. The server key signs a
                // fresh double-submit proof without storing a session. The SPA must read the cookie.
                let token = services.proxy_csrf().issue()?;
                let secure = if secure { "; Secure" } else { "" };
                let mut cookie = HeaderValue::from_str(&format!(
                    "pb_proxy_csrf={token}; Path=/{secure}; SameSite=Lax; $x-enc=RAW",
                ))?;
                cookie.set_sensitive(true);
                (Some(token), Some(cookie))
            } else {
                (None, None)
            }
        } else {
            (
                resolved.csrf_token.as_deref().map(encode_token_secret),
                None,
            )
        };
        let auth_mode = if builtin {
            "builtin"
        } else if proxy {
            "proxy"
        } else {
            "off"
        };
        let mut response = respond_rest(
            &Method::GET,
            StatusCode::OK,
            &SessionResponse {
                authenticated: username.is_some(),
                username,
                csrf_token,
                auth_mode: auth_mode.to_owned(),
            },
        )?;
        if let Some(cookie) = cookie {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }
        Ok(response)
    })
    .await
}
